//! Which devices a command talks to, and how they are found.
//!
//! A device is selected by port, by USB serial number, or by name through a workbench
//! file, whose entries are pinned by serial number, device address or both. A pin is
//! matched exactly and never falls back to "whatever is attached": a pinned device that
//! is missing is an error, and so are two devices that match the same pin.
//!
//! A serial number is read from the USB descriptors without talking to the device. An
//! address is part of the device state, so finding a device by address opens a session
//! on every candidate port; a port that another program holds cannot be asked.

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
    /// USB serial number the device is pinned to. `None` if it was selected by port or
    /// is pinned by address only.
    pub serial: Option<String>,
    /// Device address the device must report. `None` accepts any address.
    pub address: Option<u8>,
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
            address: None,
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
            address: None,
            port: pin(serial, ports)?,
            model: None,
            limits: Limits::default(),
            setpoints: Setpoints::default(),
        })
    }

    /// Selects the device of a workbench entry and, if it has a serial number, looks up
    /// its port in `ports`. An entry pinned by address only gets its port from
    /// [`resolve_addresses`].
    fn from_entry(entry: &Entry, ports: &[PortInfo]) -> Result<Self> {
        let pinned = match &entry.serial {
            Some(serial) => Self::by_serial(&entry.name, serial, ports)?,
            None => Self {
                name: entry.name.clone(),
                port: None,
                ..Self::by_port("")
            },
        };

        Ok(Self {
            address: entry.address,
            model: entry.model.clone(),
            limits: entry.limits,
            setpoints: entry.setpoints,
            ..pinned
        })
    }

    /// Tells whether the device can only be found by asking every port for its address.
    const fn needs_probe(&self) -> bool {
        self.serial.is_none() && self.address.is_some()
    }

    /// Looks the port up again by serial number or address.
    ///
    /// A device that was unplugged and plugged back in may come back under another port
    /// name; its serial number and address stay. Does nothing for a device selected by
    /// port.
    ///
    /// # Errors
    ///
    /// Fails if the ports cannot be listed, or several ports report the serial number or
    /// the address.
    #[cfg(any(feature = "tui", feature = "mcp"))]
    pub fn refresh(&mut self) -> Result<()> {
        if let Some(serial) = &self.serial {
            self.port = pin(serial, &serial::list_ports()?)?;
        } else if self.needs_probe() {
            let ports = serial::list_ports()?;
            resolve_addresses(std::slice::from_mut(self), &ports, &probe_address)?;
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
            let reason = match (&self.serial, self.address) {
                (None, Some(address)) => format!("no attached supply reports address {address}"),
                _ => format!("{} is not attached", self.pin_text()),
            };
            return Err(format!("{}: {reason}", self.name).into());
        };

        if port == SIMULATOR_PORT {
            let simulator = Simulator::default().with_telemetry(Duration::from_millis(600));
            return Ok(Box::new(simulator));
        }

        let transport = SerialTransport::open(port)
            .map_err(|error| format!("{}: cannot open {port}: {error}", self.name))?;

        Ok(Box::new(transport))
    }

    /// Describes how the device is pinned, for messages.
    fn pin_text(&self) -> String {
        match (&self.serial, self.address) {
            (Some(serial), _) => format!("serial {serial}"),
            (None, Some(address)) => format!("address {address}"),
            (None, None) => "the device".to_owned(),
        }
    }

    /// Connects under `policy` and checks the expected model and address.
    ///
    /// # Errors
    ///
    /// Fails if the device cannot be opened or does not answer, or if it reports another
    /// model or address than the workbench file expects. Nothing is written in either
    /// case.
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

        if let Some(expected) = self.address {
            let actual = psu.cached().address;

            if actual != expected {
                return Err(
                    format!("{}: expected address {expected}, found {actual}", self.name).into(),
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

/// Reads the device address of the supply on `port`, opening and closing a session.
///
/// # Errors
///
/// Fails if the port cannot be opened, for example because another program holds it, or
/// if the device does not answer.
fn probe_address(port: &str) -> Result<u8> {
    let psu = Target::by_port(port).connect(ControlPolicy::default())?;

    Ok(psu.cached().address)
}

/// Gives every target pinned by address only the port whose device reports that address.
///
/// Ports already pinned by a serial number of another target are not asked. A target whose
/// address no port reports keeps no port, so opening it fails with "not attached"; ports
/// that could not be asked are named in that case through the returned error.
///
/// # Errors
///
/// Fails if two ports report an address that a target is pinned to: the pin would not be
/// deterministic. Also fails if an address is not found while some ports could not be
/// asked, since the device may be behind one of them.
fn resolve_addresses(
    targets: &mut [Target],
    ports: &[PortInfo],
    probe: &dyn Fn(&str) -> Result<u8>,
) -> Result<()> {
    if !targets.iter().any(Target::needs_probe) {
        return Ok(());
    }

    let taken: Vec<String> = targets
        .iter()
        .filter(|target| target.serial.is_some())
        .filter_map(|target| target.port.clone())
        .collect();
    let mut found: Vec<(String, u8)> = Vec::new();
    let mut unreachable = Vec::new();

    for port in ports.iter().filter(|port| !taken.contains(&port.name)) {
        match probe(&port.name) {
            Ok(address) => found.push((port.name.clone(), address)),
            Err(error) => unreachable.push(format!("{} ({error})", port.name)),
        }
    }

    for target in targets.iter_mut().filter(|target| target.needs_probe()) {
        target.port = port_with_address(target, &found, &unreachable)?;
    }

    Ok(())
}

/// Picks the one port in `found` that reports the address `target` is pinned to.
fn port_with_address(
    target: &Target,
    found: &[(String, u8)],
    unreachable: &[String],
) -> Result<Option<String>> {
    let wanted = target.address;
    let matches: Vec<&str> = found
        .iter()
        .filter(|(_, address)| Some(*address) == wanted)
        .map(|(port, _)| port.as_str())
        .collect();

    match matches.as_slice() {
        [port] => Ok(Some((*port).to_owned())),
        [] if unreachable.is_empty() => Ok(None),
        [] => Err(format!(
            "{}: {} not found; could not ask {}",
            target.name,
            target.pin_text(),
            unreachable.join(", ")
        )
        .into()),
        several => Err(format!(
            "{}: {} is reported by several devices ({}); cannot pin a device",
            target.name,
            target.pin_text(),
            several.join(", ")
        )
        .into()),
    }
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
    from_bench_with(bench, device, ports, &probe_address)
}

/// Like [`from_bench`], asking ports for their address through `probe`.
fn from_bench_with(
    bench: &Bench,
    device: Option<&str>,
    ports: &[PortInfo],
    probe: &dyn Fn(&str) -> Result<u8>,
) -> Result<Vec<Target>> {
    let mut targets = match device {
        Some(name) => vec![Target::from_entry(bench.entry(name)?, ports)?],
        None => bench
            .devices
            .iter()
            .map(|entry| Target::from_entry(entry, ports))
            .collect::<Result<_>>()?,
    };
    resolve_addresses(&mut targets, ports, probe)?;

    Ok(targets)
}

/// Tells whether the selection takes every attached supply, so that a supply attached
/// later belongs to it too. A workbench file, a port or a serial number fix the set.
#[cfg(feature = "tui")]
#[must_use]
pub fn takes_all(cli: &Cli) -> bool {
    cli.bench.is_none() && cli.port.is_none() && cli.serial.is_none()
}

/// Selects the attached `ports` whose serial number is not among `known`.
///
/// A port without a serial number is skipped: it would be known by its port name only,
/// and a device that re-enumerates under another name would show up twice.
#[cfg(feature = "tui")]
pub fn new_ports(ports: &[PortInfo], known: &[&str]) -> Vec<Target> {
    ports
        .iter()
        .filter(|port| {
            port.serial_number
                .as_deref()
                .is_some_and(|serial| !known.contains(&serial))
        })
        .map(from_port)
        .collect()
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

    /// Only attached ports with a serial number not seen before are new.
    #[cfg(feature = "tui")]
    #[test]
    fn new_ports_skip_known_and_unnamed_ports() {
        let ports = [
            port("/dev/ttyACM0", "AAA"),
            port("/dev/ttyACM1", "BBB"),
            PortInfo {
                name: "/dev/ttyACM2".to_owned(),
                serial_number: None,
            },
        ];
        let new = new_ports(&ports, &["AAA"]);

        assert_eq!(new.len(), 1);
        assert_eq!(new[0].serial.as_deref(), Some("BBB"));
        assert_eq!(new[0].port.as_deref(), Some("/dev/ttyACM1"));
    }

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

    /// A probe that answers with a fixed address per port, and fails for unlisted ports.
    fn probe(known: &'static [(&'static str, u8)]) -> impl Fn(&str) -> Result<u8> {
        move |port| {
            known
                .iter()
                .find(|(name, _)| *name == port)
                .map(|(_, address)| *address)
                .ok_or_else(|| "port is busy".into())
        }
    }

    /// Parses a bench of the given device lines.
    fn bench_of(devices: &str) -> Bench {
        Bench::parse(&format!("devices:\n{devices}")).expect("valid bench")
    }

    /// A device pinned by address gets the port whose device reports that address, and
    /// ports pinned by serial are not asked.
    #[test]
    fn pins_by_address() {
        let bench = bench_of("  - name: a\n    serial: \"AAAA\"\n  - name: b\n    address: 5\n");
        let ports = [port("/dev/ttyACM0", "AAAA"), port("/dev/ttyACM1", "BBBB")];
        // ACM0 is not in the probe: asking it would fail the test.
        let targets = from_bench_with(&bench, None, &ports, &probe(&[("/dev/ttyACM1", 5)]))
            .expect("resolves");

        assert_eq!(targets[0].port.as_deref(), Some("/dev/ttyACM0"));
        assert_eq!(targets[1].port.as_deref(), Some("/dev/ttyACM1"));
    }

    /// Two devices with the same address cannot be told apart.
    #[test]
    fn duplicate_address_is_refused() {
        let bench = bench_of("  - name: b\n    address: 5\n");
        let ports = [port("/dev/ttyACM0", "AAAA"), port("/dev/ttyACM1", "BBBB")];
        let both = probe(&[("/dev/ttyACM0", 5), ("/dev/ttyACM1", 5)]);
        let error = from_bench_with(&bench, None, &ports, &both).expect_err("ambiguous");

        assert!(error.to_string().contains("several devices"), "{error}");
    }

    /// A missing address is not an error by itself, but becomes one when a port could not
    /// be asked, because the device may be behind it.
    #[test]
    fn missing_address_names_unreachable_ports() {
        let bench = bench_of("  - name: b\n    address: 5\n");
        let ports = [port("/dev/ttyACM0", "AAAA"), port("/dev/ttyACM1", "BBBB")];
        let other = probe(&[("/dev/ttyACM0", 1), ("/dev/ttyACM1", 2)]);
        let busy = probe(&[("/dev/ttyACM0", 1)]);
        let absent = from_bench_with(&bench, None, &ports, &other).expect("resolves");
        let error = from_bench_with(&bench, None, &ports, &busy).expect_err("unreachable");

        assert_eq!(absent[0].port, None);
        assert!(
            absent[0]
                .open()
                .map(drop)
                .expect_err("absent")
                .to_string()
                .contains("no attached supply reports address 5")
        );
        assert!(
            error.to_string().contains("could not ask /dev/ttyACM1"),
            "{error}"
        );
    }

    /// With serial and address, the address is checked after connecting.
    #[test]
    fn address_mismatch_is_refused() {
        let mut target = Target::by_port(SIMULATOR_PORT);
        target.address = Some(5);
        let error = target
            .connect(ControlPolicy::default())
            .map(drop)
            .expect_err("mismatch");
        let reported = Simulator::default().snapshot().address;

        assert!(
            error
                .to_string()
                .contains(&format!("expected address 5, found {reported}")),
            "{error}"
        );

        target.address = Some(reported);
        assert!(target.connect(ControlPolicy::default()).is_ok());
    }

    /// Attached ports are named by serial number when nothing else is selected.
    #[test]
    fn attached_ports_are_named_by_serial() {
        let target = from_port(&port("/dev/ttyACM0", "AAAA"));

        assert_eq!(target.name, "AAAA");
        assert_eq!(target.serial.as_deref(), Some("AAAA"));
    }

    /// Parses a command line for a selection test.
    fn cli(args: &[&str]) -> Cli {
        use clap::Parser as _;

        Cli::try_parse_from(args).expect("valid command line")
    }

    /// `--port` selects exactly that port, and one device is one device.
    #[test]
    fn port_selects_one_device() {
        let targets = all(&cli(&["fnirsi", "--port", "sim", "psu", "status"])).expect("selects");

        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].port.as_deref(), Some("sim"));
        assert_eq!(
            one(&cli(&["fnirsi", "--port", "sim", "psu", "status"]))
                .expect("one")
                .name,
            "sim"
        );
    }

    /// A command for one device refuses a selection of several.
    #[test]
    fn one_refuses_several_devices() {
        let path = std::env::temp_dir().join(format!("fnirsi-two-{}.nova", std::process::id()));
        std::fs::write(
            &path,
            "@schema fnirsi-workbench@1.0.0\n\ndevices:\n  - name: a\n    serial: \"sim:a\"\n  - name: b\n    serial: \"sim:b\"\n",
        )
        .expect("temp file is written");
        let bench = path.to_str().expect("UTF-8 temp path");
        let result = one(&cli(&["fnirsi", "--bench", bench, "psu", "status"]));
        std::fs::remove_file(&path).expect("temp file is removed");

        assert!(
            result
                .expect_err("two devices")
                .to_string()
                .contains("several devices"),
        );
    }

    /// `--serial` without a workbench file pins that serial number.
    #[test]
    fn serial_selects_by_serial() {
        let ports = [port("/dev/ttyACM0", "A1")];
        let targets =
            select(&cli(&["fnirsi", "--serial", "A1", "psu", "status"]), &ports).expect("ok");

        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].port.as_deref(), Some("/dev/ttyACM0"));
    }

    /// Only an entry with an address and no serial number needs asking every port.
    #[test]
    fn only_address_only_pins_need_a_probe() {
        let serial = Target {
            address: Some(1),
            ..Target::by_serial("s", "A1", &[]).expect("pins")
        };
        let address_only = Target {
            serial: None,
            address: Some(2),
            ..Target::by_port("x")
        };

        assert!(!serial.needs_probe());
        assert!(address_only.needs_probe());
    }

    /// An entry pinned by address only keeps its name and has no port until found.
    #[test]
    fn address_only_entry_starts_without_port() {
        let entry = &bench_of("  - name: logic\n    address: 3\n").devices[0];
        let target = Target::from_entry(entry, &[]).expect("resolves");

        assert_eq!(target.name, "logic");
        assert_eq!(target.port, None);
        assert_eq!(target.address, Some(3));
    }

    /// Errors for a device that is not attached say how it is pinned.
    #[test]
    fn missing_device_errors_name_the_pin() {
        let by_serial = Target::by_serial("psu", "FFFF", &[]).expect("pins");
        let by_address = Target {
            serial: None,
            address: Some(3),
            port: None,
            ..Target::by_port("x")
        };
        let message = |target: &Target| target.open().err().expect("not attached").to_string();

        assert!(
            message(&by_serial).contains("serial FFFF"),
            "{}",
            message(&by_serial)
        );
        assert!(
            message(&by_address).contains("address 3"),
            "{}",
            message(&by_address)
        );
        assert_eq!(Target::by_port("x").pin_text(), "the device");
    }

    /// A refresh finds a simulated device by its serial number again.
    #[cfg(any(feature = "tui", feature = "mcp"))]
    #[test]
    fn refresh_finds_the_port_again() {
        let mut target = Target::by_serial("a", "sim:a", &[]).expect("pins");
        target.port = None;
        target.refresh().expect("refreshes");

        assert_eq!(target.port.as_deref(), Some(SIMULATOR_PORT));
    }
}
