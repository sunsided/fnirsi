//! Command line definition.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

/// Control FNIRSI IPS3608 and DPS-150 programmable power supplies.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// Serial port of the power supply, or `sim` for a simulated IPS3608. Detected if
    /// exactly one candidate is attached.
    #[arg(long, global = true, env = "FNIRSI_PORT")]
    pub port: Option<String>,

    /// Print machine-readable JSON on stdout instead of text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Refuse voltage setpoints above this many volts.
    #[arg(long, global = true, value_name = "VOLTS")]
    pub max_voltage: Option<f32>,

    /// Refuse current setpoints above this many amperes.
    #[arg(long, global = true, value_name = "AMPS")]
    pub max_current: Option<f32>,

    /// Refuse an output power (voltage times current setpoint) above this many watts.
    #[arg(long, global = true, value_name = "WATTS")]
    pub max_power: Option<f32>,

    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// The subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List serial ports that look like a supported power supply.
    Devices,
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
    /// Log every frame exchanged with the device. Sends read requests only.
    Sniff(SniffArgs),
    /// Interactive terminal UI.
    #[cfg(feature = "tui")]
    Tui,
    /// Serve the Model Context Protocol on stdio.
    ///
    /// Without limit options the server allows at most 5.5 V, 0.5 A and 2.5 W.
    #[cfg(feature = "mcp")]
    Mcp {
        /// Let the client switch the output on. Switching off is always possible.
        #[arg(long)]
        allow_output_on: bool,
    },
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

    /// Input under-voltage threshold in volts.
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

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    /// The command line definition is internally consistent.
    #[test]
    fn definition_is_valid() {
        Cli::command().debug_assert();
    }

    /// `set` needs at least one setpoint.
    #[test]
    fn set_requires_a_setpoint() {
        assert!(Cli::try_parse_from(["fnirsi", "set"]).is_err());
        assert!(Cli::try_parse_from(["fnirsi", "set", "-v", "3.3"]).is_ok());
        assert!(Cli::try_parse_from(["fnirsi", "set", "-v", "3.3", "-c", "0.2"]).is_ok());
    }
}
