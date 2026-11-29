//! Rendering of device data as JSON and as text.
//!
//! JSON goes to stdout without colour or decoration, so that scripts can parse it.
//! Diagnostics go to stderr elsewhere.

use std::fmt::Write as _;
use std::io::{self, Write as _};

use fnirsi_psu::{
    Capabilities, ControlPolicy, DeviceInfo, Measurements, Mode, ProtectionState, Snapshot,
};
use serde_json::{Value, json};

/// Converts a float to a JSON number rounded to four decimals.
///
/// Rounding hides the noise of widening `f32` to `f64`. Values that are not finite, such
/// as an absent limit, become `null`.
fn number(value: f32) -> Value {
    if value.is_finite() {
        json!((f64::from(value) * 1e4).round() / 1e4)
    } else {
        Value::Null
    }
}

/// Returns the short name of a regulation mode.
const fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::ConstantVoltage => "cv",
        Mode::ConstantCurrent => "cc",
        Mode::Unknown(_) => "unknown",
    }
}

/// Returns the short name of a protection state.
const fn protection_name(state: ProtectionState) -> &'static str {
    match state {
        ProtectionState::Normal => "normal",
        ProtectionState::OverVoltage => "ovp",
        ProtectionState::OverCurrent => "ocp",
        ProtectionState::OverPower => "opp",
        ProtectionState::OverTemperature => "otp",
        ProtectionState::UnderVoltage => "lvp",
        ProtectionState::ReverseConnection => "reverse",
        ProtectionState::Unknown(_) => "unknown",
    }
}

/// Builds the `device` object shared by several outputs.
fn device_json(info: &DeviceInfo) -> Value {
    json!({
        "model": info.model.name(),
        "hardware": info.hardware,
        "firmware": info.firmware,
    })
}

/// Builds the JSON form of the device identity, its limits and the active policy.
pub fn info_json(info: &DeviceInfo, capabilities: &Capabilities, policy: &ControlPolicy) -> Value {
    json!({
        "device": device_json(info),
        "limits": {
            "max_voltage_v": number(capabilities.max_voltage),
            "max_current_a": number(capabilities.max_current),
            "max_power_w": capabilities.max_power.map(number),
            "writable": capabilities.writable,
        },
        "policy": {
            "max_voltage_v": number(policy.max_voltage),
            "max_current_a": number(policy.max_current),
            "max_power_w": number(policy.max_power),
            "allow_output_on": policy.allow_output_on,
        },
    })
}

/// Builds the text form of the device identity and its limits.
pub fn info_text(info: &DeviceInfo, capabilities: &Capabilities) -> String {
    let power = capabilities
        .max_power
        .map_or_else(|| "unknown".to_owned(), |watts| format!("{watts:.0} W"));
    let access = if capabilities.writable {
        "read and write"
    } else {
        "read only (unrecognised model)"
    };

    format!(
        "Model     {}\nHardware  {}\nFirmware  {}\nLimits    {:.2} V, {:.3} A, {power}\nAccess    {access}",
        info.model,
        info.hardware,
        info.firmware,
        capabilities.max_voltage,
        capabilities.max_current,
    )
}

/// Builds the JSON form of the complete device state.
pub fn status_json(info: &DeviceInfo, state: &Snapshot) -> Value {
    json!({
        "device": device_json(info),
        "output": {
            "enabled": state.output,
            "mode": mode_name(state.mode),
            "set_voltage_v": number(state.set_voltage),
            "set_current_a": number(state.set_current),
            "voltage_v": number(state.measurements.voltage),
            "current_a": number(state.measurements.current),
            "power_w": number(state.measurements.power),
        },
        "input_voltage_v": number(state.input_voltage),
        "temperature_c": number(state.temperature),
        "capacity_ah": number(state.capacity_ah),
        "energy_wh": number(state.energy_wh),
        "protection": {
            "state": protection_name(state.protection_state),
            "ovp_v": number(state.protection.over_voltage),
            "ocp_a": number(state.protection.over_current),
            "opp_w": number(state.protection.over_power),
            "otp_c": number(state.protection.over_temperature),
            "lvp_v": number(state.protection.under_voltage),
        },
        "brightness": state.brightness,
        "volume": state.volume,
    })
}

/// Builds the text form of the complete device state.
pub fn status_text(info: &DeviceInfo, state: &Snapshot) -> String {
    let switch = if state.output { "on" } else { "off" };
    let measured = state.measurements;
    let limits = state.protection;

    format!(
        "{} (hardware {}, firmware {})\n\
         Output      {switch}, {}\n\
         Setpoint    {:.2} V  {:.3} A\n\
         Measured    {:.2} V  {:.3} A  {:.2} W\n\
         Input       {:.2} V\n\
         Temperature {:.1} °C\n\
         Protection  {} (OVP {:.2} V, OCP {:.3} A, OPP {:.1} W, OTP {:.0} °C, LVP {:.2} V)",
        info.model,
        info.hardware,
        info.firmware,
        mode_name(state.mode),
        state.set_voltage,
        state.set_current,
        measured.voltage,
        measured.current,
        measured.power,
        state.input_voltage,
        state.temperature,
        protection_name(state.protection_state),
        limits.over_voltage,
        limits.over_current,
        limits.over_power,
        limits.over_temperature,
        limits.under_voltage,
    )
}

/// Builds the JSON form of one measurement sample.
pub fn telemetry_json(sample: &Measurements) -> Value {
    json!({
        "voltage_v": number(sample.voltage),
        "current_a": number(sample.current),
        "power_w": number(sample.power),
    })
}

/// Builds the text form of one measurement sample.
pub fn telemetry_text(sample: &Measurements) -> String {
    format!(
        "{:7.2} V  {:6.3} A  {:7.2} W",
        sample.voltage, sample.current, sample.power
    )
}

/// Builds the JSON form of the six presets.
pub fn presets_json(state: &Snapshot) -> Value {
    let presets: Vec<Value> = (1..)
        .zip(&state.presets)
        .map(|(slot, preset)| {
            json!({
                "slot": slot,
                "voltage_v": number(preset.voltage),
                "current_a": number(preset.current),
            })
        })
        .collect();

    json!({ "presets": presets })
}

/// Builds the text form of the six presets, one per line.
pub fn presets_text(state: &Snapshot) -> String {
    let mut text = String::new();

    for (slot, preset) in (1..).zip(&state.presets) {
        // Writing to a String cannot fail.
        let _ = writeln!(
            text,
            "M{slot}  {:6.2} V  {:6.3} A",
            preset.voltage, preset.current
        );
    }

    text.trim_end().to_owned()
}

/// Prints `value` in JSON mode and `text` otherwise.
///
/// # Errors
///
/// Fails if stdout cannot be written to, for example because the reader of a pipe left.
pub fn print(json: bool, value: &Value, text: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();

    if json {
        writeln!(stdout, "{value}")
    } else {
        writeln!(stdout, "{text}")
    }
}

#[cfg(test)]
mod tests {
    use fnirsi_psu::sim::Simulator;
    use fnirsi_psu::{Config, Psu};

    use super::*;

    /// Floats are rounded and absent limits become null.
    #[test]
    fn numbers_are_rounded_or_null() {
        assert_eq!(number(3.3), json!(3.3));
        assert_eq!(number(0.041), json!(0.041));
        assert_eq!(number(f32::INFINITY), Value::Null);
        assert_eq!(number(f32::NAN), Value::Null);
    }

    /// The status object has the documented shape.
    #[test]
    fn status_has_documented_shape() {
        let mut psu =
            Psu::connect(Simulator::default(), Config::default()).expect("simulator connects");
        let state = psu.state().expect("state is read");
        let status = status_json(psu.info(), &state);

        assert_eq!(status["device"]["model"], "IPS3608");
        assert_eq!(status["device"]["firmware"], "V1.3");
        assert_eq!(status["output"]["enabled"], false);
        assert_eq!(status["output"]["mode"], "cv");
        assert_eq!(status["output"]["set_voltage_v"], 5.0);
        assert_eq!(status["protection"]["state"], "normal");
        assert!(!status.to_string().contains('\u{1b}'), "no ANSI in JSON");
    }

    /// The preset list numbers its slots from one.
    #[test]
    fn presets_are_numbered_from_one() {
        let simulator = Simulator::default();
        let presets = presets_json(&simulator.snapshot());

        assert_eq!(presets["presets"][0]["slot"], 1);
        assert_eq!(presets["presets"][1]["voltage_v"], 5.0);
        assert_eq!(presets_text(&simulator.snapshot()).lines().count(), 6);
    }

    /// Connects to a default simulator for the rendering tests.
    fn simulated() -> Psu<Simulator> {
        Psu::connect(Simulator::default(), Config::default()).expect("simulator connects")
    }

    /// The info forms name the model, the limits and the policy.
    #[test]
    fn info_names_model_limits_and_policy() {
        let psu = simulated();
        let json = info_json(psu.info(), psu.capabilities(), &ControlPolicy::default());
        let text = info_text(psu.info(), psu.capabilities());

        assert_eq!(json["device"]["model"], "IPS3608");
        assert_eq!(json["limits"]["max_voltage_v"], 36.0);
        assert_eq!(json["policy"]["allow_output_on"], true);
        assert!(text.contains("Model     IPS3608"), "{text}");
        assert!(text.contains("36.00 V, 8.000 A, 285 W"), "{text}");
        assert!(text.contains("read and write"), "{text}");
    }

    /// The status text shows output, setpoints and protection on their own lines.
    #[test]
    fn status_text_shows_the_state() {
        let mut psu = simulated();
        let state = psu.state().expect("state is read");
        let text = status_text(psu.info(), &state);

        assert!(
            text.starts_with("IPS3608 (hardware V1.1, firmware V1.3)"),
            "{text}"
        );
        assert!(text.contains("Output      off, cv"), "{text}");
        assert!(text.contains("Setpoint    5.00 V  1.000 A"), "{text}");
        assert!(text.contains("Protection  normal (OVP 36.10 V"), "{text}");
    }

    /// A telemetry sample renders with units in both forms.
    #[test]
    fn telemetry_renders_with_units() {
        let sample = Measurements {
            voltage: 12.0,
            current: 0.5,
            power: 6.0,
        };

        assert_eq!(
            telemetry_json(&sample),
            json!({ "voltage_v": 12.0, "current_a": 0.5, "power_w": 6.0 })
        );
        assert_eq!(telemetry_text(&sample), "  12.00 V   0.500 A     6.00 W");
    }
}
