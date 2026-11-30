//! Command line, terminal UI and MCP server for FNIRSI power supplies.
//!
//! All three frontends drive [`Psu`], so every write passes the same policy check in
//! `fnirsi-psu`. Each serial port has exactly one owner at any time: the command itself,
//! or a worker of the `hub` module when several devices are driven at once.
#![forbid(unsafe_code)]

mod bench;
mod cli;
mod commands;
#[cfg(any(feature = "tui", feature = "mcp"))]
mod hub;
#[cfg(feature = "mcp")]
mod mcp;
mod output;
mod select;
mod sniff;
#[cfg(feature = "tui")]
mod tui;

use std::io::{self, Write as _};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::{CommandFactory as _, Parser as _};
use fnirsi_psu::serial;
use fnirsi_psu::{ControlPolicy, Psu, Transport};

use crate::cli::{BenchCommand, Cli, Command, PsuCommand};
#[cfg(any(feature = "tui", feature = "mcp"))]
use crate::hub::Hub;

/// Error type of the binary: any error, shown to the user as a message.
type Error = Box<dyn std::error::Error + Send + Sync>;

/// Result type of the binary.
type Result<T> = std::result::Result<T, Error>;

/// The transport every frontend uses: a serial port or the simulator.
type Link = Box<dyn Transport + Send>;

/// Parses the command line, runs the command and reports a failure on stderr.
fn main() -> ExitCode {
    let cli = Cli::try_parse()
        .unwrap_or_else(|error| Cli::suggest_psu(error).exit())
        .with_environment(|name| std::env::var(name).ok());

    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Dispatches to the subcommand.
fn run(cli: &Cli) -> Result<()> {
    // Installed for every command, so that Ctrl-C never skips closing the session.
    let stop = stop_flag()?;

    match &cli.command {
        Command::Devices => devices(),
        Command::Completions { shell } => {
            clap_complete::generate(*shell, &mut Cli::command(), "fnirsi", &mut io::stdout());

            Ok(())
        }
        Command::Psu(command) => psu(cli, command, &stop),
        Command::Bench(command) => bench(cli, *command),
        #[cfg(feature = "tui")]
        Command::Tui(args) => tui(cli, args, &stop),
        #[cfg(feature = "mcp")]
        Command::Mcp(args) => {
            let hub = hub(cli)?;
            let server = mcp::Server::new(Arc::clone(&hub), args.allow_output_on);
            let outcome = match args.listen {
                Some(address) => mcp::Http::start(server, address).map(|http| http.wait(&stop)),
                None => mcp::serve_stdio(server, &stop),
            };
            hub.shutdown();

            outcome
        }
    }
}

/// Runs a `psu` subcommand.
fn psu(cli: &Cli, command: &PsuCommand, stop: &AtomicBool) -> Result<()> {
    let json = cli.json;

    match command {
        PsuCommand::Off => commands::off(&select::all(cli)?, json),
        PsuCommand::Sniff(args) => sniff::run(select::one(cli)?.open()?, args, stop),
        PsuCommand::Info => commands::info(&connect(cli)?, json),
        PsuCommand::Status => commands::status(&mut connect(cli)?, json),
        PsuCommand::Watch { interval } => {
            commands::watch(&mut connect(cli)?, json, *interval, stop)
        }
        PsuCommand::Set(args) => commands::set(&mut connect(cli)?, json, args),
        PsuCommand::Output { state } => commands::output(&mut connect(cli)?, json, *state),
        PsuCommand::Protect(args) => commands::protect(&mut connect(cli)?, json, args),
        PsuCommand::Preset(command) => commands::preset(&mut connect(cli)?, json, command),
        PsuCommand::Brightness { value } => commands::brightness(&mut connect(cli)?, json, *value),
        PsuCommand::Volume { value } => commands::volume(&mut connect(cli)?, json, *value),
        PsuCommand::Clear => commands::clear(&mut connect(cli)?, json),
    }
}

/// Runs a `bench` subcommand on the devices of the workbench file.
fn bench(cli: &Cli, command: BenchCommand) -> Result<()> {
    if cli.bench.is_none() {
        return Err("pass --bench with the workbench file".into());
    }

    let targets = select::all(cli)?;

    match command {
        BenchCommand::Check => commands::bench_check(&targets, cli.json),
        BenchCommand::Apply => commands::bench_apply(&targets, policy(cli), cli.json),
    }
}

/// Starts the workers for every selected device.
#[cfg(any(feature = "tui", feature = "mcp"))]
fn hub(cli: &Cli) -> Result<Arc<Hub>> {
    let limits = policy(cli);
    let targets = select::all(cli)?
        .into_iter()
        .map(|target| {
            let policy = target.policy(limits);
            (target, policy)
        })
        .collect();

    Ok(Arc::new(Hub::start(targets)))
}

/// Runs the terminal UI, with the MCP server next to it if asked for.
#[cfg(feature = "tui")]
fn tui(cli: &Cli, args: &cli::TuiArgs, stop: &AtomicBool) -> Result<()> {
    let hub = hub(cli)?;
    #[cfg(feature = "mcp")]
    let http = args
        .mcp
        .map(|address| {
            mcp::Http::start(
                mcp::Server::new(Arc::clone(&hub), args.mcp_allow_output_on),
                address,
            )
        })
        .transpose()?;
    #[cfg(feature = "mcp")]
    let endpoint = http.as_ref().map(mcp::Http::url);
    #[cfg(not(feature = "mcp"))]
    let endpoint = {
        let _ = args;
        None
    };

    let discover = select::takes_all(cli).then(|| policy(cli));
    let outcome = tui::run(&hub, endpoint, discover, stop);
    #[cfg(feature = "mcp")]
    drop(http);
    hub.shutdown();

    outcome
}

/// Prints the candidate serial ports, one per line.
fn devices() -> Result<()> {
    for port in serial::list_ports()? {
        let serial_number = port.serial_number.as_deref().unwrap_or("-");
        writeln!(io::stdout(), "{}\t{serial_number}", port.name)?;
    }

    Ok(())
}

/// Builds the policy for interactive use: only the limits given on the command line.
fn policy(cli: &Cli) -> ControlPolicy {
    ControlPolicy {
        max_voltage: cli.max_voltage.unwrap_or(f32::INFINITY),
        max_current: cli.max_current.unwrap_or(f32::INFINITY),
        max_power: cli.max_power.unwrap_or(f32::INFINITY),
        allow_output_on: true,
    }
}

/// Connects to the one device selected on the command line.
fn connect(cli: &Cli) -> Result<Psu<Link>> {
    let target = select::one(cli)?;

    target.connect(target.policy(policy(cli)))
}

/// Installs a handler for Ctrl-C and termination signals and returns the flag it sets.
///
/// Commands poll the flag and leave through their normal path. That drops the [`Psu`],
/// which closes the session and so unlocks the device's front panel.
fn stop_flag() -> Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    let handler_flag = Arc::clone(&stop);
    ctrlc::set_handler(move || handler_flag.store(true, Ordering::Relaxed))?;

    Ok(stop)
}
