//! The one-shot subcommands: read or change something, print the result, disconnect.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fnirsi_psu::policy::{self, Action};
use fnirsi_psu::{ControlPolicy, ProtectionUpdate, Psu, Timing, emergency};
use serde_json::json;

use crate::bench::Setpoints;
use crate::cli::{PresetCommand, ProtectArgs, SetArgs, Switch};
use crate::select::Target;
use crate::{Link, Result, output};

/// Longest single listen while waiting for the next sample, so Ctrl-C is noticed quickly.
const WATCH_SLICE: Duration = Duration::from_millis(100);

/// Prints the device identity, limits and policy.
///
/// # Errors
///
/// Fails if stdout cannot be written to.
pub fn info(psu: &Psu<Link>, json: bool) -> Result<()> {
    output::print(
        json,
        &output::info_json(psu.info(), psu.capabilities(), psu.policy()),
        &output::info_text(psu.info(), psu.capabilities()),
    )?;

    Ok(())
}

/// Reads and prints the complete state.
///
/// # Errors
///
/// Fails if the state cannot be read.
pub fn status(psu: &mut Psu<Link>, json: bool) -> Result<()> {
    let state = psu.state()?;
    output::print(
        json,
        &output::status_json(psu.info(), &state),
        &output::status_text(psu.info(), &state),
    )?;

    Ok(())
}

/// Prints a measurement sample every `interval` seconds until `stop` is set.
///
/// # Errors
///
/// Fails if `interval` is not a valid duration or the device stops answering.
pub fn watch(psu: &mut Psu<Link>, json: bool, interval: f32, stop: &AtomicBool) -> Result<()> {
    let interval = Duration::try_from_secs_f32(interval)?;

    while !stop.load(Ordering::Relaxed) {
        let sample = psu.telemetry()?;
        output::print(
            json,
            &output::telemetry_json(&sample),
            &output::telemetry_text(&sample),
        )?;
        let next = Instant::now() + interval;

        while Instant::now() < next && !stop.load(Ordering::Relaxed) {
            let remaining = next.saturating_duration_since(Instant::now());
            psu.poll(remaining.min(WATCH_SLICE))?;
        }
    }

    Ok(())
}

/// Applies the setpoints and prints the resulting state.
///
/// # Errors
///
/// Fails if the policy refuses the values or the device does not take them over.
pub fn set(psu: &mut Psu<Link>, json: bool, args: &SetArgs) -> Result<()> {
    psu.set_setpoints(args.voltage, args.current)?;

    status(psu, json)
}

/// Switches the output and prints the resulting state.
///
/// # Errors
///
/// Fails if the policy refuses switching on or the device does not follow.
pub fn output(psu: &mut Psu<Link>, json: bool, state: Switch) -> Result<()> {
    psu.set_output(state == Switch::On)?;

    status(psu, json)
}

/// Changes the given protection thresholds and prints the resulting state.
///
/// # Errors
///
/// Fails if a threshold is out of range or the device does not take it over.
pub fn protect(psu: &mut Psu<Link>, json: bool, args: &ProtectArgs) -> Result<()> {
    if args.lvp.is_some() && psu.info().model.ignores_under_voltage_threshold() {
        eprintln!(
            "note: the {} firmware stores the under-voltage threshold but never trips on it",
            psu.info().model
        );
    }

    psu.set_protection(ProtectionUpdate {
        over_voltage: args.ovp,
        over_current: args.ocp,
        over_power: args.opp,
        over_temperature: args.otp,
        under_voltage: args.lvp,
    })?;

    status(psu, json)
}

/// Lists the presets, after storing one if asked to.
///
/// # Errors
///
/// Fails if the preset is refused or the state cannot be read.
pub fn preset(psu: &mut Psu<Link>, json: bool, command: &PresetCommand) -> Result<()> {
    if let PresetCommand::Set {
        slot,
        voltage,
        current,
    } = *command
    {
        psu.set_preset(slot, voltage, current)?;
    }

    let state = psu.state()?;
    output::print(
        json,
        &output::presets_json(&state),
        &output::presets_text(&state),
    )?;

    Ok(())
}

/// Clears a latched protection trip and prints the resulting state. The output stays off.
///
/// # Errors
///
/// Fails if the model is unknown, the device does not follow, or the trip is still
/// latched afterwards.
pub fn clear(psu: &mut Psu<Link>, json: bool) -> Result<()> {
    psu.clear_protection()?;

    status(psu, json)
}

/// Sets the beeper volume and prints the resulting state.
///
/// # Errors
///
/// Fails if the value is outside the model's range or the device does not take it over.
pub fn volume(psu: &mut Psu<Link>, json: bool, value: u8) -> Result<()> {
    psu.set_volume(value)?;

    status(psu, json)
}

/// Sets the display brightness and prints the resulting state.
///
/// # Errors
///
/// Fails if the value is outside the model's range or the device does not take it over.
pub fn brightness(psu: &mut Psu<Link>, json: bool, value: u8) -> Result<()> {
    psu.set_brightness(value)?;

    status(psu, json)
}

/// Switches off the output of every target and prints one line per device.
///
/// The off frame goes to all devices that can be opened before any is waited on.
///
/// # Errors
///
/// Fails if any device could not be opened or did not confirm that its output is off.
/// The other devices are switched off regardless.
pub fn off(targets: &[Target], json: bool) -> Result<()> {
    let mut failures: Vec<Option<String>> = vec![None; targets.len()];
    let mut links = Vec::new();
    let mut opened = Vec::new();

    for (index, target) in targets.iter().enumerate() {
        match target.open() {
            Ok(link) => {
                links.push(link);
                opened.push(index);
            }
            Err(error) => failures[index] = Some(error.to_string()),
        }
    }

    for (index, outcome) in opened
        .into_iter()
        .zip(emergency::all_off(links, Timing::default()))
    {
        failures[index] = outcome.err().map(|error| error.to_string());
    }

    report_off(targets, &failures, json)
}

/// Prints the outcome of [`off`] and turns any failure into an error.
fn report_off(targets: &[Target], failures: &[Option<String>], json: bool) -> Result<()> {
    let mut text = String::new();
    let mut entries = Vec::new();

    for (target, failure) in targets.iter().zip(failures) {
        let outcome = failure
            .as_deref()
            .map_or_else(|| "off".to_owned(), |f| format!("FAILED: {f}"));
        let _ = writeln!(text, "{}\t{outcome}", target.name);
        entries.push(json!({ "device": target.name, "off": failure.is_none(), "error": failure }));
    }

    output::print(json, &json!({ "devices": entries }), text.trim_end())?;
    let failed = failures.iter().flatten().count();

    if failed > 0 {
        return Err(format!(
            "{failed} of {} devices did not confirm output off",
            targets.len()
        )
        .into());
    }

    Ok(())
}

/// Prints which devices of the workbench file are attached.
///
/// # Errors
///
/// Fails if a device of the file is not attached.
pub fn bench_check(targets: &[Target], json: bool) -> Result<()> {
    let mut text = String::new();
    let mut entries = Vec::new();

    for target in targets {
        let serial = target.serial.as_deref().unwrap_or("-");
        let address = target
            .address
            .map_or_else(|| "-".to_owned(), |a| a.to_string());
        let port = target.port.as_deref().unwrap_or("MISSING");
        let _ = writeln!(text, "{}\t{serial}\t{address}\t{port}", target.name);
        entries.push(json!({
            "device": target.name,
            "serial": target.serial,
            "address": target.address,
            "port": target.port,
        }));
    }

    output::print(json, &json!({ "devices": entries }), text.trim_end())?;
    let missing = targets
        .iter()
        .filter(|target| target.port.is_none())
        .count();

    if missing > 0 {
        return Err(format!("{missing} of {} devices are not attached", targets.len()).into());
    }

    Ok(())
}

/// Writes the setpoints of the workbench file to its devices.
///
/// All devices are connected and checked before the first write: each must be attached,
/// report the expected model, have its output off and accept the values under `limits`
/// narrowed by its own limits. The outputs are never switched.
///
/// # Errors
///
/// Fails without writing anything if a check fails, and fails if a write is not taken
/// over.
pub fn bench_apply(targets: &[Target], limits: ControlPolicy, json: bool) -> Result<()> {
    let mut connected = Vec::new();

    for target in targets {
        let mut psu = target.connect(target.policy(limits))?;
        preflight(target, &mut psu)?;
        connected.push((target, psu));
    }

    apply(&mut connected, json)
}

/// Writes the setpoints of each checked target to its device and prints the state.
fn apply(connected: &mut [(&Target, Psu<Link>)], json: bool) -> Result<()> {
    for (target, psu) in connected {
        if target.setpoints != Setpoints::default() {
            psu.set_setpoints(target.setpoints.voltage, target.setpoints.current)
                .map_err(|error| format!("{}: {error}", target.name))?;
        }

        status(psu, json)?;
    }

    Ok(())
}

/// Checks that the setpoints of `target` may be written to `psu` right now.
fn preflight(target: &Target, psu: &mut Psu<Link>) -> Result<()> {
    let state = psu.state()?;
    let setpoints = target.setpoints;

    if setpoints == Setpoints::default() {
        return Ok(());
    }

    if state.output {
        return Err(format!(
            "{}: output is on; switch it off before applying",
            target.name
        )
        .into());
    }

    let action = Action::Setpoints {
        voltage: setpoints.voltage,
        current: setpoints.current,
    };
    policy::validate(&action, psu.capabilities(), psu.policy(), &state)
        .map_err(|error| format!("{}: {error}", target.name))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use fnirsi_psu::protocol::Register;
    use fnirsi_psu::sim::Simulator;
    use fnirsi_psu::{Config, Snapshot, Transport, TransportError};

    use super::*;
    use crate::bench::Bench;
    use crate::cli::{PresetCommand, ProtectArgs, SetArgs};
    use crate::select;

    /// A simulator the test keeps a handle on while a command owns the connection.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Simulator>>);

    impl Shared {
        /// Returns the state the simulated device holds now.
        fn snapshot(&self) -> Snapshot {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .snapshot()
        }

        /// Connects to the simulator without delays and without limits.
        fn connect(&self) -> Psu<Link> {
            let timing = Timing {
                session_settle: Duration::ZERO,
                set_settle: Duration::ZERO,
                response_timeout: Duration::from_millis(50),
                release_wait: Duration::ZERO,
            };
            let config = Config {
                policy: ControlPolicy::UNRESTRICTED,
                timing,
            };

            let link: Link = Box::new(self.clone());

            Psu::connect(link, config).expect("simulator connects")
        }
    }

    impl Transport for Shared {
        fn write_all(&mut self, data: &[u8]) -> std::result::Result<(), TransportError> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write_all(data)
        }

        fn read(&mut self, buf: &mut [u8]) -> std::result::Result<usize, TransportError> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .read(buf)
        }
    }

    /// Resolves the devices of a bench text without any attached port.
    fn targets(text: &str) -> Vec<Target> {
        select::from_bench(&Bench::parse(text).expect("valid bench"), None, &[]).expect("resolves")
    }

    /// Each one-shot command changes the device as its name says.
    #[test]
    fn commands_change_the_device() {
        let sim = Shared::default();
        let mut psu = sim.connect();
        let set = SetArgs {
            voltage: Some(3.3),
            current: Some(0.2),
        };
        let protect = ProtectArgs {
            ovp: None,
            ocp: Some(2.5),
            opp: None,
            otp: None,
            lvp: None,
        };
        let preset = PresetCommand::Set {
            slot: 3,
            voltage: 12.0,
            current: 0.5,
        };

        super::set(&mut psu, true, &set).expect("set");
        super::protect(&mut psu, true, &protect).expect("protect");
        super::preset(&mut psu, true, &preset).expect("preset");
        super::brightness(&mut psu, true, 14).expect("brightness");
        super::volume(&mut psu, true, 7).expect("volume");
        let state = sim.snapshot();

        assert!((state.set_voltage - 3.3).abs() < 0.01);
        assert!((state.set_current - 0.2).abs() < 0.001);
        assert!((state.protection.over_current - 2.5).abs() < 0.001);
        assert!((state.presets[2].voltage - 12.0).abs() < 0.01);
        assert_eq!((state.brightness, state.volume), (14, 7));
    }

    /// `output on` switches on and `output off` switches off.
    #[test]
    fn output_follows_the_switch() {
        let sim = Shared::default();
        let mut psu = sim.connect();

        output(&mut psu, true, Switch::On).expect("on");
        assert!(sim.snapshot().output);
        output(&mut psu, true, Switch::Off).expect("off");
        assert!(!sim.snapshot().output);
    }

    /// `clear` clears a latched trip and leaves the output off.
    #[test]
    fn clear_clears_the_trip() {
        let sim = Shared::default();
        sim.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .poke(Register::ProtectionState, &[1]);
        let mut psu = sim.connect();
        clear(&mut psu, true).expect("cleared");
        let state = sim.snapshot();

        assert_eq!(state.protection_state, fnirsi_psu::ProtectionState::Normal);
        assert!(!state.output);
    }

    /// Preflight refuses setpoints for a device whose output is on, and lets a device
    /// without setpoints pass whatever its state.
    #[test]
    fn preflight_refuses_a_live_output() {
        let with_setpoints = &targets(
            "devices:\n  - name: a\n    serial: \"sim:a\"\n    setpoints:\n      voltage: 3.3\n",
        )[0];
        let without = &targets("devices:\n  - name: b\n    serial: \"sim:b\"\n")[0];
        let sim = Shared::default();
        let mut psu = sim.connect();

        assert!(preflight(with_setpoints, &mut psu).is_ok());
        psu.set_output(true).expect("on");
        assert!(
            preflight(with_setpoints, &mut psu)
                .expect_err("output on")
                .to_string()
                .contains("output is on")
        );
        assert!(preflight(without, &mut psu).is_ok());
    }

    /// Apply writes the setpoints of the file and leaves a device without any alone.
    #[test]
    fn apply_writes_the_file_setpoints() {
        let bench = targets(
            "devices:\n  - name: a\n    serial: \"sim:a\"\n    setpoints:\n      voltage: 3.3\n      current: 0.2\n  - name: b\n    serial: \"sim:b\"\n",
        );
        let (a, b) = (Shared::default(), Shared::default());
        let mut connected = vec![(&bench[0], a.connect()), (&bench[1], b.connect())];
        apply(&mut connected, true).expect("applied");

        assert!((a.snapshot().set_voltage - 3.3).abs() < 0.01);
        assert!((b.snapshot().set_voltage - 5.0).abs() < 0.01, "b keeps 5 V");
    }

    /// The bench check fails when a device of the file is missing, and passes otherwise.
    #[test]
    fn bench_check_reports_missing_devices() {
        let attached = targets("devices:\n  - name: a\n    serial: \"sim:a\"\n");
        let missing = targets(
            "devices:\n  - name: a\n    serial: \"sim:a\"\n  - name: gone\n    serial: \"FFFF\"\n",
        );

        assert!(bench_check(&attached, true).is_ok());
        assert!(
            bench_check(&missing, true)
                .expect_err("one missing")
                .to_string()
                .contains("1 of 2")
        );
    }

    /// Simulated devices are switched off; a missing one fails the command.
    #[test]
    fn off_reports_missing_devices() {
        let simulated = targets("devices:\n  - name: a\n    serial: \"sim:a\"\n");
        let mixed = targets(
            "devices:\n  - name: a\n    serial: \"sim:a\"\n  - name: gone\n    serial: \"FFFF\"\n",
        );

        assert!(off(&simulated, true).is_ok());
        assert!(
            off(&mixed, true)
                .expect_err("one missing")
                .to_string()
                .contains("1 of 2")
        );
    }

    /// Apply refuses the whole bench if one value breaks a limit or a device is missing.
    #[test]
    fn apply_preflights_every_device() {
        let good = "devices:\n  - name: a\n    serial: \"sim:a\"\n    setpoints:\n      voltage: 3.3\n      current: 0.2\n";
        let over = format!(
            "{good}  - name: b\n    serial: \"sim:b\"\n    limits:\n      max_voltage: 5.0\n    setpoints:\n      voltage: 9.0\n"
        );
        let missing = format!("{good}  - name: b\n    serial: \"FFFF\"\n");
        let limits = ControlPolicy::default();

        let bare = format!("{good}  - name: b\n    serial: \"sim:b\"\n");

        assert!(bench_apply(&targets(good), limits, true).is_ok());
        assert!(bench_apply(&targets(&bare), limits, true).is_ok());
        assert!(
            bench_apply(
                &targets(include_str!("../examples/workbench.nova")),
                limits,
                true
            )
            .expect_err("example devices are not attached")
            .to_string()
            .contains("not attached")
        );
        assert!(
            bench_apply(&targets(&over), limits, true)
                .expect_err("over")
                .to_string()
                .starts_with("b:")
        );
        assert!(bench_apply(&targets(&missing), limits, true).is_err());
    }
}
