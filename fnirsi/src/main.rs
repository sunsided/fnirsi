//! Command line, terminal UI and MCP server for FNIRSI power supplies.
//!
//! All three frontends drive the same [`Psu`], so every write passes the same policy
//! check in `fnirsi-psu`. Exactly one `Psu` owns the serial port at any time.
#![forbid(unsafe_code)]

mod cli;
mod commands;
#[cfg(feature = "mcp")]
mod mcp;
mod output;
mod sniff;
#[cfg(feature = "tui")]
mod tui;

use std::io::{self, Write as _};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;
use fnirsi_psu::serial::{self, SerialTransport};
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Config, ControlPolicy, Psu, Timing, Transport};

use crate::cli::{Cli, Command};

/// Error type of the binary: any error, shown to the user as a message.
type Error = Box<dyn std::error::Error + Send + Sync>;

/// Result type of the binary.
type Result<T> = std::result::Result<T, Error>;

/// The transport every frontend uses: a serial port or the simulator.
type Link = Box<dyn Transport + Send>;

/// Value of `--port` that selects the simulated device.
const SIMULATOR_PORT: &str = "sim";

/// Limits of the MCP server when the operator gives none: enough for logic-level work.
#[cfg(feature = "mcp")]
const MCP_DEFAULT_LIMITS: (f32, f32, f32) = (5.5, 0.5, 2.5);

/// Parses the command line, runs the command and reports a failure on stderr.
fn main() -> ExitCode {
    let cli = Cli::parse();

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
    let json = cli.json;
    // Installed for every command, so that Ctrl-C never skips closing the session.
    let stop = stop_flag()?;

    match &cli.command {
        Command::Devices => devices(),
        Command::Sniff(args) => sniff::run(open_link(cli)?, args, &stop),
        Command::Info => commands::info(&connect(cli, policy(cli))?, json),
        Command::Status => commands::status(&mut connect(cli, policy(cli))?, json),
        Command::Watch { interval } => {
            commands::watch(&mut connect(cli, policy(cli))?, json, *interval, &stop)
        }
        Command::Set(args) => commands::set(&mut connect(cli, policy(cli))?, json, args),
        Command::Output { state } => {
            commands::output(&mut connect(cli, policy(cli))?, json, *state)
        }
        Command::Protect(args) => commands::protect(&mut connect(cli, policy(cli))?, json, args),
        Command::Preset(command) => {
            commands::preset(&mut connect(cli, policy(cli))?, json, command)
        }
        Command::Brightness { value } => {
            commands::brightness(&mut connect(cli, policy(cli))?, json, *value)
        }
        #[cfg(feature = "tui")]
        Command::Tui => tui::run(connect(cli, policy(cli))?, &stop),
        #[cfg(feature = "mcp")]
        Command::Mcp { allow_output_on } => {
            mcp::run(connect(cli, mcp_policy(cli, *allow_output_on))?, &stop)
        }
    }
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

/// Builds the policy for the MCP server: conservative limits unless given otherwise.
#[cfg(feature = "mcp")]
fn mcp_policy(cli: &Cli, allow_output_on: bool) -> ControlPolicy {
    let (voltage, current, power) = MCP_DEFAULT_LIMITS;

    ControlPolicy {
        max_voltage: cli.max_voltage.unwrap_or(voltage),
        max_current: cli.max_current.unwrap_or(current),
        max_power: cli.max_power.unwrap_or(power),
        allow_output_on,
    }
}

/// Opens the transport selected on the command line without sending anything.
fn open_link(cli: &Cli) -> Result<Link> {
    let port = resolve_port(cli)?;

    if port == SIMULATOR_PORT {
        let simulator = Simulator::default().with_telemetry(Duration::from_millis(600));
        return Ok(Box::new(simulator));
    }

    let transport =
        SerialTransport::open(&port).map_err(|error| format!("cannot open {port}: {error}"))?;

    Ok(Box::new(transport))
}

/// Connects to the device selected on the command line under `policy`.
fn connect(cli: &Cli, policy: ControlPolicy) -> Result<Psu<Link>> {
    let config = Config {
        policy,
        timing: Timing::default(),
    };

    Ok(Psu::connect(open_link(cli)?, config)?)
}

/// Returns the port given on the command line, or the only candidate port.
fn resolve_port(cli: &Cli) -> Result<String> {
    if let Some(port) = &cli.port {
        return Ok(port.clone());
    }

    let mut ports = serial::list_ports()?;

    match ports.len() {
        0 => Err("no power supply found; pass --port".into()),
        1 => Ok(ports.remove(0).name),
        _ => {
            let names: Vec<String> = ports.into_iter().map(|port| port.name).collect();
            Err(format!("several candidates, pass --port: {}", names.join(", ")).into())
        }
    }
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
