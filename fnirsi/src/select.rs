//! Which devices a command talks to, and how they are found.
//!
//! A device is selected by port, by USB serial number, or by name through a workbench
//! file. A serial number is matched exactly and never falls back to "whatever is
//! attached": a pinned device that is missing is an error.

use std::time::Duration;

use fnirsi_psu::serial::{self, PortInfo, SerialTransport};
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Config, ControlPolicy, Model, Psu, Timing};

use crate::bench::{Bench, Entry, Limits, Setpoints};
use crate::cli::Cli;
use crate::{Link, Result};

/// Value of `--port` that selects a simulated IPS3608.
pub const SIMULATOR_PORT: &str = "sim";

/// Prefix of a serial number that selects a simulated IPS3608, for example `sim:a`.
///
/// The colon keeps it apart from real serial numbers, which are hexadecimal.
pub const SIMULATOR_SERIAL: &str = "sim:";

/// One selected device and how to reach it.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Name shown to the operator and used by MCP clients.
    pub name: String,
    /// USB serial number the device is pinned to. `None` if it was selected by port.
    pub serial: Option<String>,
    /// Port to open. `None` while a pinned device is not attached.
    pub port: Option<String>,
    /// Expected content of the model register. `None` accepts any model.
    pub model: Option<String>,
    /// Limits from the workbench file.
    pub limits: Limits,
    /// Setpoints from the workbench file.
    pub setpoints: Setpoints,
}

impl Target {
    /// Selects a device by port alone.
    fn by_port(port: &str) -> Self {
        Self {
            name: port.to_owned(),
            serial: None,
            port: Some(port.to_owned()),
            model: None,
            limits: Limits::default(),
            setpoints: Setpoints::default(),
        }
    }

    /// Selects a device by serial number and looks up its port in `ports`.
    fn by_serial(name: &str, serial: &str, ports: &[PortInfo]) -> Result<Self> {
        Ok(Self {
            name: name.to_owned(),
            serial: Some(serial.to_owned()),
            port: pin(serial, ports)?,
            model: None,
            limits: Limits::default(),
            setpoints: Setpoints::default(),
        })
    }

    /// Selects the device of a workbench entry and looks up its port in `ports`.
    fn from_entry(entry: &Entry, ports: &[PortInfo]) -> Result<Self> {
        Ok(Self {
            model: entry.model.clone(),
            limits: entry.limits,
            setpoints: entry.setpoints,
            ..Self::by_serial(&entry.name, &entry.serial, ports)?
        })
    }

    /// Looks the port up again by serial number.
    ///
    /// A device that was unplugged and plugged back in may come back under another port
    /// name; its serial number stays. Does nothing for a device selected by port.
    ///
    /// # Errors
    ///
    /// Fails if the ports cannot be listed or several ports report the serial number.
    #[cfg(any(feature = "tui", feature = "mcp"))]
    pub fn refresh(&mut self) -> Result<()> {
        if let Some(serial) = &self.serial {
            self.port = pin(serial, &serial::list_ports()?)?;
        }

        Ok(())
    }

    /// Narrows `policy` by the limits of the workbench file. The stricter limit wins.
    #[must_use]
    pub fn policy(&self, policy: ControlPolicy) -> ControlPolicy {
        let stricter = |limit: f32, own: Option<f32>| own.map_or(limit, |own| limit.min(own));

        ControlPolicy {
            max_voltage: stricter(policy.max_voltage, self.limits.max_voltage),
            max_current: stricter(policy.max_current, self.limits.max_current),
            max_power: stricter(policy.max_power, self.limits.max_power),
            allow_output_on: policy.allow_output_on,
        }
    }

    /// Opens the transport without sending anything.
    ///
    /// # Errors
    ///
    /// Fails if the device is not attached or its port cannot be opened.
    pub fn open(&self) -> Result<Link> {
        let Some(port) = &self.port else {
            let serial = self.serial.as_deref().unwrap_or("?");
            return Err(format!("{}: serial {serial} is not attached", self.name).into());
        };

        if port == SIMULATOR_PORT {
            let simulator = Simulator::default().with_telemetry(Duration::from_millis(600));
            return Ok(Box::new(simulator));
        }

        let transport = SerialTransport::open(port)
            .map_err(|error| format!("{}: cannot open {port}: {error}", self.name))?;

        Ok(Box::new(transport))
    }

    /// Connects under `policy` and checks the expected model.
    ///
    /// # Errors
    ///
    /// Fails if the device cannot be opened or does not answer, or if it reports another
    /// model than the workbench file expects. Nothing is written in either case.
    pub fn connect(&self, policy: ControlPolicy) -> Result<Psu<Link>> {
        let config = Config {
            policy,
            timing: Timing::default(),
        };
        let psu = Psu::connect(self.open()?, config)
            .map_err(|error| format!("{}: {error}", self.name))?;

        if let Some(expected) = &self.model {
            let actual = &psu.info().model;

            if Model::from_name(expected) != *actual {
                return Err(
                    format!("{}: expected model {expected}, found {actual}", self.name).into(),
                );
            }
        }

        Ok(psu)
    }
}

/// Finds the port that reports `serial`.
///
/// Returns `None` if no port does. A serial with the [`SIMULATOR_SERIAL`] prefix maps to
/// the simulator.
///
/// # Errors
///
/// Fails if several ports report `serial`: the pin would not be deterministic.
fn pin(serial: &str, ports: &[PortInfo]) -> Result<Option<String>> {
    if serial.starts_with(SIMULATOR_SERIAL) {
        return Ok(Some(SIMULATOR_PORT.to_owned()));
    }

    let mut matches = ports
        .iter()
        .filter(|port| port.serial_number.as_deref() == Some(serial));
    let first = matches.next();

    if matches.next().is_some() {
        return Err(format!("several ports report serial {serial}; cannot pin a device").into());
    }

    Ok(first.map(|port| port.name.clone()))
}

/// Lists the attached candidate ports, unless the selection needs none.
fn attached(cli: &Cli) -> Result<Vec<PortInfo>> {
    if cli.port.is_some() {
        return Ok(Vec::new());
    }

    Ok(serial::list_ports()?)
}

/// Returns every device the command line selects.
///
/// # Errors
///
/// Fails if the workbench file is invalid, a name is unknown, a serial number is
/// ambiguous, or nothing is selected and nothing is attached.
pub fn all(cli: &Cli) -> Result<Vec<Target>> {
    select(cli, &attached(cli)?)
}

/// Returns the one device the command line selects.
///
/// # Errors
///
/// As [`all`], and fails if the selection covers several devices.
pub fn one(cli: &Cli) -> Result<Target> {
    let mut targets = all(cli)?;

    if targets.len() > 1 {
        let names: Vec<&str> = targets.iter().map(|target| target.name.as_str()).collect();
        return Err(format!(
            "several devices, pass --device, --serial or --port: {}",
            names.join(", ")
        )
        .into());
    }

    Ok(targets.remove(0))
}

/// Applies the selection rules to the attached `ports`. Never returns an empty list.
fn select(cli: &Cli, ports: &[PortInfo]) -> Result<Vec<Target>> {
    if cli.device.is_some() && cli.bench.is_none() {
        return Err("--device needs a workbench file; pass --bench".into());
    }

    if let Some(path) = &cli.bench {
        let bench = Bench::load(path)?;
        return from_bench(&bench, cli.device.as_deref(), ports);
    }

    if let Some(port) = &cli.port {
        return Ok(vec![Target::by_port(port)]);
    }

    if let Some(serial) = &cli.serial {
        return Ok(vec![Target::by_serial(serial, serial, ports)?]);
    }

    if ports.is_empty() {
        return Err("no power supply found; pass --port".into());
    }

    Ok(ports.iter().map(from_port).collect())
}

/// Selects one entry of the bench by name, or all of them.
///
/// # Errors
///
/// Fails if the name is unknown or a serial number is reported by several ports.
pub fn from_bench(bench: &Bench, device: Option<&str>, ports: &[PortInfo]) -> Result<Vec<Target>> {
    match device {
        Some(name) => Ok(vec![Target::from_entry(bench.entry(name)?, ports)?]),
        None => bench
            .devices
            .iter()
            .map(|entry| Target::from_entry(entry, ports))
            .collect(),
    }
}

/// Selects an attached port, named and pinned by its serial number where it has one.
fn from_port(port: &PortInfo) -> Target {
    Target {
        name: port
            .serial_number
            .clone()
            .unwrap_or_else(|| port.name.clone()),
        serial: port.serial_number.clone(),
        ..Target::by_port(&port.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an attached port.
    fn port(name: &str, serial: &str) -> PortInfo {
        PortInfo {
            name: name.to_owned(),
            serial_number: Some(serial.to_owned()),
        }
    }

    /// A bench with two real devices and one simulated one.
    fn bench() -> Bench {
        Bench::parse(
            "devices:\n  - name: a\n    serial: \"AAAA\"\n    limits:\n      max_voltage: 5.0\n  - name: b\n    serial: \"BBBB\"\n  - name: s\n    serial: \"sim:1\"\n",
        )
        .expect("valid bench")
    }

    /// A name follows its serial number, whatever the port order.
    #[test]
    fn pins_by_serial_regardless_of_port_order() {
        let swapped = [port("/dev/ttyACM0", "BBBB"), port("/dev/ttyACM1", "AAAA")];
        let targets = from_bench(&bench(), None, &swapped).expect("resolves");

        assert_eq!(targets[0].name, "a");
        assert_eq!(targets[0].port.as_deref(), Some("/dev/ttyACM1"));
        assert_eq!(targets[1].port.as_deref(), Some("/dev/ttyACM0"));
        assert_eq!(targets[2].port.as_deref(), Some(SIMULATOR_PORT));
    }

    /// A pinned device that is not attached has no port and cannot be opened; another
    /// attached device is never taken in its place.
    #[test]
    fn missing_pinned_device_is_not_replaced() {
        let other = [port("/dev/ttyACM0", "CCCC")];
        let target = from_bench(&bench(), Some("a"), &other)
            .expect("resolves")
            .remove(0);

        assert_eq!(target.port, None);
        assert!(target.open().is_err());
    }

    /// Two ports with one serial number cannot be told apart.
    #[test]
    fn duplicate_serial_is_refused() {
        let twins = [port("/dev/ttyACM0", "AAAA"), port("/dev/ttyACM1", "AAAA")];

        assert!(from_bench(&bench(), None, &twins).is_err());
    }

    /// The stricter of the file limit and the command line limit wins.
    #[test]
    fn stricter_limit_wins() {
        let target = from_bench(&bench(), Some("a"), &[])
            .expect("resolves")
            .remove(0);
        let loose = ControlPolicy {
            max_voltage: 12.0,
            max_current: 1.0,
            ..ControlPolicy::default()
        };
        let tight = ControlPolicy {
            max_voltage: 3.3,
            ..loose
        };

        assert_eq!(target.policy(loose).max_voltage, 5.0);
        assert_eq!(target.policy(loose).max_current, 1.0);
        assert_eq!(target.policy(tight).max_voltage, 3.3);
    }

    /// A model that differs from the expected one is refused after connecting.
    #[test]
    fn model_mismatch_is_refused() {
        let mut target = Target::by_port(SIMULATOR_PORT);
        target.model = Some("DPS-150".to_owned());
        let error = target
            .connect(ControlPolicy::default())
            .map(drop)
            .expect_err("mismatch");

        assert!(
            error
                .to_string()
                .contains("expected model DPS-150, found IPS3608")
        );

        target.model = Some("ips3608".to_owned());
        assert!(target.connect(ControlPolicy::default()).is_ok());
    }

    /// Attached ports are named by serial number when nothing else is selected.
    #[test]
    fn attached_ports_are_named_by_serial() {
        let target = from_port(&port("/dev/ttyACM0", "AAAA"));

        assert_eq!(target.name, "AAAA");
        assert_eq!(target.serial.as_deref(), Some("AAAA"));
    }
}
