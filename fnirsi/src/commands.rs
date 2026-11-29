//! The one-shot subcommands: read or change something, print the result, disconnect.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fnirsi_psu::policy::{self, Action};
use fnirsi_psu::{ControlPolicy, ProtectionLimits, Psu, Timing, emergency};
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

    let current = psu.state()?.protection;
    let thresholds = ProtectionLimits {
        over_voltage: args.ovp.unwrap_or(current.over_voltage),
        over_current: args.ocp.unwrap_or(current.over_current),
        over_power: args.opp.unwrap_or(current.over_power),
        over_temperature: args.otp.unwrap_or(current.over_temperature),
        under_voltage: args.lvp.unwrap_or(current.under_voltage),
    };
    psu.set_protection(thresholds)?;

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

    for (target, psu) in &mut connected {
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
    use super::*;
    use crate::bench::Bench;
    use crate::select;

    /// Resolves the devices of a bench text without any attached port.
    fn targets(text: &str) -> Vec<Target> {
        select::from_bench(&Bench::parse(text).expect("valid bench"), None, &[]).expect("resolves")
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
