//! The one-shot subcommands: read or change something, print the result, disconnect.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fnirsi_psu::{ProtectionLimits, Psu};

use crate::cli::{PresetCommand, ProtectArgs, SetArgs, Switch};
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

/// Sets the display brightness and prints the resulting state.
///
/// # Errors
///
/// Fails if the value is outside the model's range or the device does not take it over.
pub fn brightness(psu: &mut Psu<Link>, json: bool, value: u8) -> Result<()> {
    psu.set_brightness(value)?;

    status(psu, json)
}
