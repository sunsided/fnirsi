//! Command line definition.

#[cfg(feature = "mcp")]
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

/// Control FNIRSI IPS3608 and DPS-150 programmable power supplies.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// Serial port of the power supply, or `sim` for a simulated IPS3608. Detected if
    /// exactly one candidate is attached. Falls back to the
    /// `FNIRSI_PORT` environment variable.
    #[arg(long, global = true)]
    pub port: Option<String>,

    /// USB serial number of the power supply, as printed by `fnirsi devices`. Selects the
    /// device whatever port it is on; `sim:<name>` selects a simulated one.
    #[arg(long, global = true, conflicts_with = "port")]
    pub serial: Option<String>,

    /// Workbench file that names the devices and pins each to a serial number.
    /// Falls back to the `FNIRSI_BENCH` environment variable.
    #[arg(long, global = true, value_name = "FILE", conflicts_with_all = ["port", "serial"])]
    pub bench: Option<PathBuf>,

    /// Name of one device in the workbench file.
    #[arg(long, global = true, value_name = "NAME")]
    pub device: Option<String>,

    /// Print machine-readable JSON on stdout instead of text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Refuse voltage setpoints above this many volts.
    #[arg(long, global = true, value_name = "VOLTS", value_parser = limit)]
    pub max_voltage: Option<f32>,

    /// Refuse current setpoints above this many amperes.
    #[arg(long, global = true, value_name = "AMPS", value_parser = limit)]
    pub max_current: Option<f32>,

    /// Refuse an output power (voltage times current setpoint) above this many watts.
    #[arg(long, global = true, value_name = "WATTS", value_parser = limit)]
    pub max_power: Option<f32>,

    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    /// Points a power supply command given at the top level to its place under `psu`.
    ///
    /// Clap suggests only subcommands of the same level, so `fnirsi status` would
    /// otherwise get no tip at all.
    #[must_use]
    pub fn suggest_psu(mut error: clap::Error) -> clap::Error {
        if error.kind() == ErrorKind::InvalidSubcommand
            && let Some(ContextValue::String(name)) = error.get(ContextKind::InvalidSubcommand)
            && Self::command()
                .find_subcommand("psu")
                .is_some_and(|psu| psu.find_subcommand(name).is_some())
        {
            let suggestion = ContextValue::String(format!("psu {name}"));
            error.insert(ContextKind::SuggestedSubcommand, suggestion);
        }

        error
    }

    /// Fills the device selection from the environment if the command line has none.
    ///
    /// `FNIRSI_BENCH` is used before `FNIRSI_PORT`. A selection on the command line
    /// always wins, so an exported variable never conflicts with an explicit option.
    #[must_use]
    pub fn with_environment(mut self, variable: impl Fn(&str) -> Option<String>) -> Self {
        if self.port.is_none() && self.serial.is_none() && self.bench.is_none() {
            self.bench = variable("FNIRSI_BENCH").map(PathBuf::from);

            if self.bench.is_none() {
                self.port = variable("FNIRSI_PORT");
            }
        }

        self
    }
}

/// The subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List serial ports that look like a supported device.
    Devices,
    /// Read or change a power supply.
    #[command(subcommand)]
    Psu(PsuCommand),
    /// Check or apply a workbench file. Needs `--bench`.
    #[command(subcommand)]
    Bench(BenchCommand),
    /// Interactive terminal UI for all selected devices.
    #[cfg(feature = "tui")]
    Tui(TuiArgs),
    /// Serve the Model Context Protocol for all selected devices, on stdio or HTTP.
    ///
    /// For a device without limits from the command line or the workbench file, the
    /// server allows at most 5.5 V, 0.5 A and 2.5 W.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
    /// Print a shell completion script, for example `fnirsi completions bash`.
    Completions {
        /// The shell to complete for.
        shell: Shell,
    },
}

/// The `psu` subcommands.
#[derive(Debug, Subcommand)]
pub enum PsuCommand {
    /// Show model, versions and limits.
    Info,
    /// Show setpoints, measurements and protection state.
    Status,
    /// Print measurements repeatedly until interrupted.
    Watch {
        /// Seconds between samples.
        #[arg(long, default_value_t = 1.0)]
        interval: f32,
    },
    /// Set the voltage setpoint, the current setpoint, or both.
    Set(SetArgs),
    /// Switch the output on or off.
    Output {
        /// The wanted output state.
        state: Switch,
    },
    /// Set protection thresholds. Thresholds left out stay as they are.
    Protect(ProtectArgs),
    /// Show or store presets.
    #[command(subcommand)]
    Preset(PresetCommand),
    /// Set the display brightness (1 to 14 on the IPS3608, 0 to 15 on the DPS-150).
    Brightness {
        /// Raw brightness value.
        value: u8,
    },
    /// Clear a latched protection trip. The output stays off.
    ///
    /// The setpoints are set to 0 V / 0 A for a moment, the output is switched on and off
    /// to clear the latch, and the setpoints are restored. Fails if the cause persists,
    /// for example a temperature still above the over-temperature threshold.
    Clear,
    /// Set the beeper volume (0 to 14 on the IPS3608, 0 to 15 on the DPS-150).
    Volume {
        /// Raw volume value; 0 is silent.
        value: u8,
    },
    /// Log every frame exchanged with the device. Sends read requests only.
    Sniff(SniffArgs),
    /// Switch off the output of every selected power supply, without waiting on any one.
    ///
    /// Selects all attached devices unless a port, a serial number or a workbench file
    /// narrows it down. Exits with an error if a device did not confirm.
    Off,
}

/// The `bench` subcommands.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum BenchCommand {
    /// Validate the file and show which of its devices are attached.
    Check,
    /// Write the setpoints of the file. Never switches an output.
    ///
    /// Every device must be attached, report the expected model and have its output
    /// off; otherwise nothing is written to any device.
    Apply,
}

/// Options of the `tui` subcommand.
#[cfg(feature = "tui")]
#[derive(Debug, Args)]
pub struct TuiArgs {
    /// Also serve MCP over streamable HTTP on this loopback address, for example
    /// `127.0.0.1:8808`. The endpoint is `/mcp`.
    #[cfg(feature = "mcp")]
    #[arg(long, value_name = "ADDR")]
    pub mcp: Option<SocketAddr>,

    /// Let MCP clients switch outputs on. Switching off is always possible.
    #[cfg(feature = "mcp")]
    #[arg(long, requires = "mcp")]
    pub mcp_allow_output_on: bool,
}

/// Options of the `mcp` subcommand.
#[cfg(feature = "mcp")]
#[derive(Debug, Args)]
pub struct McpArgs {
    /// Let the client switch outputs on. Switching off is always possible.
    #[arg(long)]
    pub allow_output_on: bool,

    /// Serve streamable HTTP on this loopback address instead of stdio, for example
    /// `127.0.0.1:8808`. The endpoint is `/mcp`.
    #[arg(long, value_name = "ADDR")]
    pub listen: Option<SocketAddr>,
}

/// An output state on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    /// Output enabled.
    On,
    /// Output disabled.
    Off,
}

/// Options of the `set` subcommand. At least one is required.
#[derive(Debug, Args)]
#[group(required = true, multiple = true)]
pub struct SetArgs {
    /// Voltage setpoint in volts.
    #[arg(long, short)]
    pub voltage: Option<f32>,

    /// Current setpoint in amperes.
    #[arg(long, short)]
    pub current: Option<f32>,
}

/// Options of the `protect` subcommand. At least one is required.
#[derive(Debug, Args)]
#[group(required = true, multiple = true)]
pub struct ProtectArgs {
    /// Over-voltage threshold in volts.
    #[arg(long)]
    pub ovp: Option<f32>,

    /// Over-current threshold in amperes.
    #[arg(long)]
    pub ocp: Option<f32>,

    /// Over-power threshold in watts.
    #[arg(long)]
    pub opp: Option<f32>,

    /// Over-temperature threshold in degrees Celsius.
    #[arg(long)]
    pub otp: Option<f32>,

    /// Input under-voltage threshold in volts. Stored but not enforced by the IPS3608.
    #[arg(long)]
    pub lvp: Option<f32>,
}

/// The `preset` subcommands.
#[derive(Debug, Subcommand)]
pub enum PresetCommand {
    /// List the six presets.
    List,
    /// Store a voltage and current pair in a preset.
    Set {
        /// Preset slot, 1 to 6.
        slot: u8,

        /// Voltage to store in volts.
        #[arg(long, short)]
        voltage: f32,

        /// Current to store in amperes.
        #[arg(long, short)]
        current: f32,
    },
}

/// Options of the `sniff` subcommand.
#[derive(Debug, Args)]
pub struct SniffArgs {
    /// Seconds to keep listening after the initial queries.
    #[arg(long, default_value_t = 5.0)]
    pub duration: f32,

    /// Write the raw received bytes to this file.
    #[arg(long)]
    pub record: Option<PathBuf>,
}

/// Parses an operator limit: a finite number, zero or more.
fn limit(text: &str) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(value) if value.is_finite() && value >= 0.0 => Ok(value),
        Ok(_) => Err("must be a finite number, zero or more".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    /// The command line definition is internally consistent.
    #[test]
    fn definition_is_valid() {
        Cli::command().debug_assert();
    }

    /// The device selectors exclude each other, and `--device` needs a bench.
    #[test]
    fn selectors_are_exclusive() {
        assert!(
            Cli::try_parse_from(["fnirsi", "--port", "sim", "--serial", "A", "psu", "off"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["fnirsi", "--bench", "b", "--serial", "A", "psu", "off"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["fnirsi", "--bench", "b", "--device", "a", "psu", "off"]).is_ok()
        );
    }

    /// The environment selects a device only if the command line does not.
    #[test]
    fn command_line_beats_environment() {
        let environment = |name: &str| Some(format!("from-{name}"));
        let parse = |args: &[&str]| {
            Cli::try_parse_from(args)
                .expect("parses")
                .with_environment(environment)
        };
        let explicit = parse(&["fnirsi", "--serial", "A", "psu", "off"]);
        let implicit = parse(&["fnirsi", "psu", "off"]);
        let port_only = Cli::try_parse_from(["fnirsi", "psu", "off"])
            .expect("parses")
            .with_environment(|name| (name == "FNIRSI_PORT").then(|| "sim".to_owned()));

        assert_eq!((explicit.port, explicit.bench), (None, None));
        assert_eq!(implicit.bench, Some(PathBuf::from("from-FNIRSI_BENCH")));
        assert_eq!(implicit.port, None);
        assert_eq!(port_only.port.as_deref(), Some("sim"));
    }

    /// A limit that is not a finite number, zero or more, is refused.
    #[test]
    fn limits_must_be_meaningful() {
        for bad in ["nan", "inf", "-1"] {
            assert!(
                Cli::try_parse_from(["fnirsi", "--max-voltage", bad, "psu", "status"]).is_err()
            );
        }

        let cli =
            Cli::try_parse_from(["fnirsi", "--max-current", "0.5", "psu", "status"]).expect("ok");
        assert_eq!(cli.max_current, Some(0.5));
    }

    /// A power supply command at the top level is pointed to `psu`.
    #[test]
    fn top_level_psu_command_suggests_psu() {
        let error = Cli::try_parse_from(["fnirsi", "status"]).expect_err("moved");
        let error = Cli::suggest_psu(error);

        assert!(error.to_string().contains("'psu status'"), "{error}");

        let error = Cli::try_parse_from(["fnirsi", "nonsense"]).expect_err("unknown");
        assert!(!Cli::suggest_psu(error).to_string().contains("psu"));
    }

    /// `psu set` needs at least one setpoint.
    #[test]
    fn set_requires_a_setpoint() {
        assert!(Cli::try_parse_from(["fnirsi", "psu", "set"]).is_err());
        assert!(Cli::try_parse_from(["fnirsi", "psu", "set", "-v", "3.3"]).is_ok());
        assert!(Cli::try_parse_from(["fnirsi", "psu", "set", "-v", "3.3", "-c", "0.2"]).is_ok());
    }
}
