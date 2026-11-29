//! The safety check every write passes through.

use std::ops::RangeInclusive;

use fnirsi_protocol::{ProtectionLimits, ProtectionState, Register, Snapshot};

use crate::capabilities::Capabilities;
use crate::error::{Error, Parameter};

/// Limits set by the operator, on top of what the device itself can do.
///
/// A frontend fixes the policy when it connects. This is what keeps an automated caller
/// from commanding 30 V just because the supply can deliver it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlPolicy {
    /// Highest voltage setpoint in volts.
    pub max_voltage: f32,
    /// Highest current setpoint in amperes.
    pub max_current: f32,
    /// Highest product of the setpoints in watts while the output is on.
    pub max_power: f32,
    /// Whether the output may be switched on at all. Switching off is always allowed.
    pub allow_output_on: bool,
}

impl ControlPolicy {
    /// A policy that adds nothing to the device's own limits.
    pub const UNRESTRICTED: Self = Self {
        max_voltage: f32::INFINITY,
        max_current: f32::INFINITY,
        max_power: f32::INFINITY,
        allow_output_on: true,
    };
}

impl Default for ControlPolicy {
    fn default() -> Self {
        Self::UNRESTRICTED
    }
}

/// A write that is about to be sent to the device.
///
/// New variants may be added in minor releases; match with a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Action {
    /// Set one or both setpoints. `None` leaves a setpoint as it is.
    Setpoints {
        /// New voltage setpoint in volts.
        voltage: Option<f32>,
        /// New current setpoint in amperes.
        current: Option<f32>,
    },
    /// Switch the output on.
    OutputOn,
    /// Switch the output off.
    OutputOff,
    /// Set the protection thresholds.
    Protection(ProtectionLimits),
    /// Store a preset.
    Preset {
        /// Slot number, 1 to 6.
        slot: u8,
        /// Voltage to store in volts.
        voltage: f32,
        /// Current to store in amperes.
        current: f32,
    },
    /// Set the display brightness.
    Brightness(u8),
    /// Set the beeper volume.
    Volume(u8),
    /// Clear a latched protection trip, leaving the output off.
    ClearProtection,
}

/// Decides whether `action` may be sent, given the device's limits and state.
///
/// Rules:
///
/// - Switching the output off is always allowed.
/// - An unrecognised model accepts nothing else.
/// - Values must be finite and not negative. They are rejected, never clamped.
/// - New setpoints and presets stay within the lower of the device limit and the policy
///   limit. A setpoint that is not being changed is not checked, so that values left out
///   of range by someone else can be brought into range one at a time.
/// - While the output is on, and when it is switched on, the product of the setpoints
///   stays within the power limit. With the output off the product is not checked.
/// - Protection thresholds that change stay within the bounds the device reports. The
///   over-voltage, over-current and over-power thresholds are not raised above the policy
///   limit on voltage, current and power; lowering them is always allowed.
/// - The output is switched on only if the policy allows it and no protection has tripped.
/// - Storing a preset is refused while the output is on if, on this model, it changes the
///   enforced protection thresholds.
/// - Clearing a latched trip is allowed for any recognised model: it never puts more than
///   0 V on the output.
///
/// `state` must be a fresh snapshot of the device.
///
/// # Errors
///
/// Returns the [`Error`] that names the violated rule: [`Error::ReadOnly`],
/// [`Error::Invalid`], [`Error::OutOfRange`], [`Error::OutputOnForbidden`] or
/// [`Error::DeviceProtection`].
pub fn validate(
    action: &Action,
    capabilities: &Capabilities,
    policy: &ControlPolicy,
    state: &Snapshot,
) -> Result<(), Error> {
    if matches!(action, Action::OutputOff) {
        return Ok(());
    }

    if !capabilities.writable {
        return Err(Error::ReadOnly);
    }

    let limits = Limits::new(capabilities, policy);

    match *action {
        // Clearing pulses the output at 0 V only, so no setpoint or power limit applies.
        Action::OutputOff | Action::ClearProtection => Ok(()),
        Action::Setpoints { voltage, current } => limits.check_change(voltage, current, state),
        Action::OutputOn => check_output_on(&limits, policy, state),
        Action::Protection(thresholds) => check_protection(
            &thresholds,
            &state.protection,
            &capabilities.protection_max,
            policy,
        ),
        Action::Preset {
            slot,
            voltage,
            current,
        } => {
            check_slot(slot)?;
            check(Parameter::Voltage, voltage, limits.voltage)?;
            check(Parameter::Current, current, limits.current)?;
            check_preset_output(capabilities, state)
        }
        Action::Brightness(value) => check_level(
            Parameter::Brightness,
            value,
            capabilities.brightness.as_ref(),
        ),
        Action::Volume(value) => {
            check_level(Parameter::Volume, value, capabilities.volume.as_ref())
        }
    }
}

/// The effective setpoint limits: the lower of device and policy.
struct Limits {
    /// Highest voltage setpoint in volts.
    voltage: f32,
    /// Highest current setpoint in amperes.
    current: f32,
    /// Highest product of the setpoints in watts.
    power: f32,
}

impl Limits {
    /// Combines the device's capabilities with the operator's policy.
    fn new(capabilities: &Capabilities, policy: &ControlPolicy) -> Self {
        Self {
            voltage: lower(capabilities.max_voltage, policy.max_voltage),
            current: lower(capabilities.max_current, policy.max_current),
            power: lower(
                capabilities.max_power.unwrap_or(f32::INFINITY),
                policy.max_power,
            ),
        }
    }

    /// Checks the setpoints being changed, and the resulting power if the output is on.
    fn check_change(
        &self,
        voltage: Option<f32>,
        current: Option<f32>,
        state: &Snapshot,
    ) -> Result<(), Error> {
        if let Some(voltage) = voltage {
            check(Parameter::Voltage, voltage, self.voltage)?;
        }

        if let Some(current) = current {
            check(Parameter::Current, current, self.current)?;
        }

        if state.output {
            let voltage = voltage.unwrap_or(state.set_voltage);
            let current = current.unwrap_or(state.set_current);
            check(Parameter::Power, voltage * current, self.power)?;
        }

        Ok(())
    }

    /// Checks the setpoints the output is about to be switched on with.
    fn check_operating_point(&self, state: &Snapshot) -> Result<(), Error> {
        check(Parameter::Voltage, state.set_voltage, self.voltage)?;
        check(Parameter::Current, state.set_current, self.current)?;

        check(
            Parameter::Power,
            state.set_voltage * state.set_current,
            self.power,
        )
    }
}

/// Returns the lower of a device limit and a policy limit.
///
/// A NaN limit is no limit anyone can have meant, so it allows nothing above zero.
/// `f32::min` alone would ignore it and leave only the other limit.
fn lower(device: f32, policy: f32) -> f32 {
    let number = |limit: f32| if limit.is_nan() { 0.0 } else { limit };

    number(device).min(number(policy))
}

/// Checks that `requested` is a meaningful value no greater than `maximum`.
fn check(parameter: Parameter, requested: f32, maximum: f32) -> Result<(), Error> {
    if !requested.is_finite() || requested < 0.0 {
        return Err(Error::Invalid {
            parameter,
            requested,
        });
    }

    // A NaN maximum compares false with everything; it must refuse, not allow.
    if requested > maximum || maximum.is_nan() {
        return Err(Error::OutOfRange {
            parameter,
            requested,
            maximum,
        });
    }

    Ok(())
}

/// Refuses storing a preset on a live output where that swaps the enforced protection.
fn check_preset_output(capabilities: &Capabilities, state: &Snapshot) -> Result<(), Error> {
    if capabilities.preset_selects_protection && state.output {
        return Err(Error::PresetWhileOutputOn);
    }

    Ok(())
}

/// Checks the conditions for switching the output on.
fn check_output_on(limits: &Limits, policy: &ControlPolicy, state: &Snapshot) -> Result<(), Error> {
    if !policy.allow_output_on {
        return Err(Error::OutputOnForbidden);
    }

    if state.protection_state != ProtectionState::Normal {
        return Err(Error::DeviceProtection(state.protection_state));
    }

    limits.check_operating_point(state)
}

/// Checks each protection threshold that changes against the bound the device reports.
///
/// A threshold equal to the one already on the device passes. Real units ship with
/// values above their own reported bound, for example 295.2 W against 288 W.
///
/// The over-voltage, over-current and over-power thresholds are the backstop behind the
/// policy limits on voltage, current and power: they may be lowered, but not raised above
/// the policy limit.
fn check_protection(
    thresholds: &ProtectionLimits,
    current: &ProtectionLimits,
    bounds: &ProtectionLimits,
    policy: &ControlPolicy,
) -> Result<(), Error> {
    let backstops = [
        policy.max_voltage,
        policy.max_current,
        policy.max_power,
        f32::INFINITY,
        f32::INFINITY,
    ];
    let checks = protection_values(thresholds)
        .into_iter()
        .zip(protection_values(current))
        .zip(protection_values(bounds))
        .zip(backstops);

    for ((((_, parameter, requested), (_, _, existing)), (_, _, bound)), backstop) in checks {
        if parameter.differs(requested, existing) {
            let maximum = if requested > existing {
                lower(bound, backstop)
            } else {
                bound
            };
            check(parameter, requested, maximum)?;
        }
    }

    Ok(())
}

/// Lists the protection thresholds with their registers, in register order.
pub(crate) fn protection_values(limits: &ProtectionLimits) -> [(Register, Parameter, f32); 5] {
    [
        (
            Register::OverVoltage,
            Parameter::OverVoltage,
            limits.over_voltage,
        ),
        (
            Register::OverCurrent,
            Parameter::OverCurrent,
            limits.over_current,
        ),
        (Register::OverPower, Parameter::OverPower, limits.over_power),
        (
            Register::OverTemperature,
            Parameter::OverTemperature,
            limits.over_temperature,
        ),
        (
            Register::UnderVoltage,
            Parameter::UnderVoltage,
            limits.under_voltage,
        ),
    ]
}

/// Checks that `slot` names one of the preset slots.
fn check_slot(slot: u8) -> Result<(), Error> {
    if Register::preset(slot).is_some() {
        Ok(())
    } else {
        Err(Error::OutOfRange {
            parameter: Parameter::PresetSlot,
            requested: f32::from(slot),
            maximum: f32::from(Register::PRESETS),
        })
    }
}

/// Checks a brightness or volume value against the model's accepted range.
///
/// A model without a range is read only for that setting.
fn check_level(
    parameter: Parameter,
    value: u8,
    range: Option<&RangeInclusive<u8>>,
) -> Result<(), Error> {
    let range = range.ok_or(Error::ReadOnly)?;

    if range.contains(&value) {
        Ok(())
    } else if value > *range.end() {
        Err(Error::OutOfRange {
            parameter,
            requested: f32::from(value),
            maximum: f32::from(*range.end()),
        })
    } else {
        Err(Error::Invalid {
            parameter,
            requested: f32::from(value),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thresholds as a supply might hold them.
    const THRESHOLDS: ProtectionLimits = ProtectionLimits {
        over_voltage: 0.0,
        over_current: 1.0,
        over_power: 10.0,
        over_temperature: 60.0,
        under_voltage: 9.0,
    };

    /// With the output on, an infinite setpoint on the device makes the power product
    /// meaningless, so a change is refused rather than let through.
    #[test]
    fn infinite_device_setpoint_blocks_changes_on_a_live_output() {
        let limits = Limits {
            voltage: 36.0,
            current: 8.0,
            power: 285.0,
        };
        let mut state =
            Snapshot::parse(&[0; Snapshot::LEN]).expect("a zeroed payload has the full length");
        state.output = true;
        state.set_current = f32::INFINITY;

        assert!(matches!(
            limits.check_change(Some(0.0), None, &state),
            Err(Error::Invalid {
                parameter: Parameter::Power,
                ..
            })
        ));
    }

    /// A NaN maximum allows nothing, not everything.
    #[test]
    fn nan_maximum_refuses() {
        assert!(matches!(
            check(Parameter::Voltage, 1.0, f32::NAN),
            Err(Error::OutOfRange { .. })
        ));
    }

    /// Zero is a valid setpoint; only values below it are invalid.
    #[test]
    fn zero_is_a_valid_value() {
        assert!(check(Parameter::Voltage, 0.0, 5.0).is_ok());
        assert!(matches!(
            check(Parameter::Voltage, -0.001, 5.0),
            Err(Error::Invalid { .. })
        ));
    }

    /// A change within the read-back tolerance counts as unchanged, so it is not checked
    /// against the bound.
    #[test]
    fn change_within_tolerance_is_unchanged() {
        let tolerance = Parameter::OverVoltage.tolerance();
        let wanted = ProtectionLimits {
            over_voltage: tolerance,
            ..THRESHOLDS
        };
        let bounds = ProtectionLimits {
            over_voltage: tolerance / 2.0,
            ..THRESHOLDS
        };

        assert!(
            check_protection(&wanted, &THRESHOLDS, &bounds, &ControlPolicy::UNRESTRICTED).is_ok()
        );
    }

    /// Slots outside 1 to 6 are refused by the policy itself, before any register lookup.
    #[test]
    fn slot_outside_the_presets_is_refused() {
        assert!(check_slot(1).is_ok());
        assert!(check_slot(6).is_ok());

        for slot in [0, 7] {
            assert!(
                matches!(
                    check_slot(slot),
                    Err(Error::OutOfRange {
                        parameter: Parameter::PresetSlot,
                        ..
                    })
                ),
                "{slot}"
            );
        }
    }
}

/// Bounded proofs of the safety rules, checked by `cargo kani` (`task kani`).
#[cfg(kani)]
mod proofs;
