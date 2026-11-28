//! Properties of [`policy::validate`] over random limits, states and requests.
//!
//! The example-based tests in `policy.rs` pin single cases; these check that the rules
//! hold for every value.

use fnirsi_psu::policy::{self, Action};
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Capabilities, ControlPolicy, Error, Model, Snapshot};
use proptest::prelude::*;

/// Capabilities of a recognised model, derived as the device API does.
fn capabilities() -> Capabilities {
    Capabilities::new(&Model::Ips3608, &Simulator::default().snapshot())
}

/// Generates an operator policy with finite limits.
fn any_policy() -> impl Strategy<Value = ControlPolicy> {
    (0.0f32..40.0, 0.0f32..10.0, 0.0f32..300.0, any::<bool>()).prop_map(
        |(max_voltage, max_current, max_power, allow_output_on)| ControlPolicy {
            max_voltage,
            max_current,
            max_power,
            allow_output_on,
        },
    )
}

/// Generates a device state with arbitrary setpoints and output state.
fn any_state() -> impl Strategy<Value = Snapshot> {
    (0.0f32..40.0, 0.0f32..10.0, any::<bool>()).prop_map(|(voltage, current, output)| {
        let mut state = Simulator::default().snapshot();
        state.set_voltage = voltage;
        state.set_current = current;
        state.output = output;
        state
    })
}

/// Generates any action except switching off, including invalid values.
fn any_write() -> impl Strategy<Value = Action> {
    prop_oneof![
        (any::<Option<f32>>(), any::<Option<f32>>())
            .prop_map(|(voltage, current)| Action::Setpoints { voltage, current }),
        Just(Action::OutputOn),
        any::<u8>().prop_map(Action::Brightness),
        any::<u8>().prop_map(Action::Volume),
    ]
}

proptest! {
    /// Switching the output off is never refused, not even for an unknown model.
    #[test]
    fn output_off_is_always_allowed(
        policy in any_policy(),
        state in any_state(),
        writable in any::<bool>(),
    ) {
        let mut capabilities = capabilities();
        capabilities.writable = writable;

        prop_assert!(policy::validate(&Action::OutputOff, &capabilities, &policy, &state).is_ok());
    }

    /// An unknown model refuses everything but switching off.
    #[test]
    fn unknown_model_is_read_only(
        action in any_write(),
        policy in any_policy(),
        state in any_state(),
    ) {
        let mut capabilities = capabilities();
        capabilities.writable = false;
        let result = policy::validate(&action, &capabilities, &policy, &state);

        prop_assert!(matches!(result, Err(Error::ReadOnly)), "{result:?}");
    }

    /// A voltage above the lower of device and policy limit is refused, never clamped.
    #[test]
    fn voltage_above_the_limit_is_refused(
        policy in any_policy(),
        state in any_state(),
        excess in 0.001f32..100.0,
    ) {
        let capabilities = capabilities();
        let limit = capabilities.max_voltage.min(policy.max_voltage);
        let action = Action::Setpoints { voltage: Some(limit + excess), current: None };
        let result = policy::validate(&action, &capabilities, &policy, &state);

        prop_assert!(matches!(result, Err(Error::OutOfRange { .. })), "{result:?}");
    }

    /// A negative or non-finite setpoint is invalid, whatever the limits.
    #[test]
    fn invalid_values_are_refused(
        policy in any_policy(),
        state in any_state(),
        value in prop_oneof![Just(f32::NAN), Just(f32::INFINITY), -1000.0f32..-0.001],
    ) {
        let action = Action::Setpoints { voltage: None, current: Some(value) };
        let result = policy::validate(&action, &capabilities(), &policy, &state);

        prop_assert!(matches!(result, Err(Error::Invalid { .. })), "{result:?}");
    }

    /// With the output off, a setpoint within its limit is accepted even if the other
    /// setpoint on the device is out of range: only changed values are checked.
    #[test]
    fn unchanged_setpoint_is_not_checked(
        policy in any_policy(),
        state in any_state(),
        fraction in 0.0f32..=1.0,
    ) {
        let mut state = state;
        state.output = false;
        let capabilities = capabilities();
        let voltage = capabilities.max_voltage.min(policy.max_voltage) * fraction;
        let action = Action::Setpoints { voltage: Some(voltage), current: None };

        prop_assert!(policy::validate(&action, &capabilities, &policy, &state).is_ok());
    }

    /// Switching on is refused when the policy forbids it.
    #[test]
    fn output_on_needs_permission(policy in any_policy(), state in any_state()) {
        let policy = ControlPolicy { allow_output_on: false, ..policy };
        let result = policy::validate(&Action::OutputOn, &capabilities(), &policy, &state);

        prop_assert!(matches!(result, Err(Error::OutputOnForbidden)), "{result:?}");
    }

    /// While the output is on, new setpoints whose product exceeds the power limit are
    /// refused, even if each setpoint is within its own limit.
    #[test]
    fn power_is_checked_while_the_output_is_on(
        state in any_state(),
        voltage in 0.1f32..36.0,
        current in 0.01f32..8.0,
        power_fraction in 0.0f32..0.99,
    ) {
        let mut state = state;
        state.output = true;
        let policy = ControlPolicy {
            max_power: voltage * current * power_fraction,
            ..ControlPolicy::UNRESTRICTED
        };
        let action = Action::Setpoints { voltage: Some(voltage), current: Some(current) };
        let result = policy::validate(&action, &capabilities(), &policy, &state);

        prop_assert!(matches!(result, Err(Error::OutOfRange { .. })), "{result:?}");
    }

    /// With the output off, the product of the setpoints is not checked.
    #[test]
    fn power_is_not_checked_while_the_output_is_off(
        state in any_state(),
        voltage in 0.0f32..36.0,
        current in 0.0f32..8.0,
    ) {
        let mut state = state;
        state.output = false;
        let policy = ControlPolicy { max_power: 0.0, ..ControlPolicy::UNRESTRICTED };
        let action = Action::Setpoints { voltage: Some(voltage), current: Some(current) };

        prop_assert!(policy::validate(&action, &capabilities(), &policy, &state).is_ok());
    }
}
