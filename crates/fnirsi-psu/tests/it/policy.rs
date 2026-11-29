//! The safety rules, checked through the device API.

use fnirsi_psu::protocol::Register;
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{ControlPolicy, Error, Parameter, ProtectionState, ProtectionUpdate, Psu};

use crate::{connect, fast};

/// A policy as an automated caller would get it: 5.5 V, 0.5 A, 2.5 W.
const BENCH: ControlPolicy = ControlPolicy {
    max_voltage: 5.5,
    max_current: 0.5,
    max_power: 2.5,
    allow_output_on: true,
};

/// Connects to `simulator` under `policy`.
fn connect_with(simulator: &mut Simulator, policy: ControlPolicy) -> Psu<&mut Simulator> {
    Psu::connect(simulator, fast(policy)).expect("simulator connects")
}

/// A voltage above the policy limit is refused before anything is written.
#[test]
fn refuses_voltage_above_policy() {
    let mut simulator = Simulator::default();
    let result = connect_with(&mut simulator, BENCH).set_voltage(6.0);

    assert!(matches!(
        result,
        Err(Error::OutOfRange {
            parameter: Parameter::Voltage,
            ..
        })
    ));
    assert_eq!(simulator.writes(), []);
}

/// A current above the product rating is refused even without a policy.
#[test]
fn refuses_current_above_rating() {
    let mut simulator = Simulator::default();
    let result = connect(&mut simulator).set_current(8.1);

    assert!(matches!(
        result,
        Err(Error::OutOfRange {
            parameter: Parameter::Current,
            ..
        })
    ));
    assert_eq!(simulator.writes(), []);
}

/// Negative and non-finite values are refused, not clamped.
#[test]
fn refuses_meaningless_values() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);

    for value in [-1.0, f32::NAN, f32::INFINITY] {
        assert!(matches!(psu.set_voltage(value), Err(Error::Invalid { .. })));
    }

    drop(psu);
    assert_eq!(simulator.writes(), []);
}

/// Setpoints left out of range by someone else block switching on, and can be fixed one
/// at a time while the output is off.
#[test]
fn output_on_requires_setpoints_within_policy() {
    let mut simulator = Simulator::default();
    let mut psu = connect_with(&mut simulator, BENCH);

    // The simulator starts at 5 V and 1 A, above the 0.5 A limit.
    assert!(matches!(
        psu.set_output(true),
        Err(Error::OutOfRange {
            parameter: Parameter::Current,
            ..
        })
    ));

    psu.set_current(0.5).expect("current within policy");
    psu.set_output(true).expect("5 V at 0.5 A is 2.5 W");
    drop(psu);

    assert!(simulator.snapshot().output);
}

/// A setpoint that is out of range but not being changed does not block the other one.
#[test]
fn unchanged_setpoint_does_not_block_the_other() {
    let mut simulator = Simulator::default();
    let mut psu = connect_with(&mut simulator, BENCH);

    // The current setpoint of 1 A is above the 0.5 A limit and stays untouched.
    psu.set_voltage(3.3).expect("voltage within policy");
    drop(psu);

    assert_eq!(simulator.writes().len(), 1);
}

/// With the output on, the product of the setpoints is limited too.
#[test]
fn limits_power_while_output_is_on() {
    let mut simulator = Simulator::default();
    let policy = ControlPolicy {
        max_power: 2.0,
        ..BENCH
    };
    let mut psu = connect_with(&mut simulator, policy);
    psu.set_setpoints(Some(3.0), Some(0.5))
        .expect("1.5 W is fine");
    psu.set_output(true).expect("output switches on");

    assert!(matches!(
        psu.set_voltage(5.0),
        Err(Error::OutOfRange {
            parameter: Parameter::Power,
            ..
        })
    ));
}

/// A policy without permission never switches on, but always switches off.
#[test]
fn output_on_needs_permission_but_off_does_not() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::Output, &[1]);
    let policy = ControlPolicy {
        allow_output_on: false,
        ..BENCH
    };
    let mut psu = connect_with(&mut simulator, policy);
    psu.set_output(false).expect("off is always allowed");

    assert!(matches!(
        psu.set_output(true),
        Err(Error::OutputOnForbidden)
    ));
    drop(psu);
    assert!(!simulator.snapshot().output);
}

/// A tripped protection blocks switching on.
#[test]
fn tripped_protection_blocks_output_on() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::ProtectionState, &[2]);
    let mut psu = connect(&mut simulator);

    assert!(matches!(
        psu.set_output(true),
        Err(Error::DeviceProtection(ProtectionState::OverCurrent))
    ));
    psu.set_output(false).expect("off is always allowed");
}

/// Protection thresholds are bounded by what the device reports.
#[test]
fn refuses_threshold_above_device_bound() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    let thresholds = ProtectionUpdate {
        over_voltage: Some(40.0),
        ..ProtectionUpdate::default()
    };

    assert!(matches!(
        psu.set_protection(thresholds),
        Err(Error::OutOfRange {
            parameter: Parameter::OverVoltage,
            ..
        })
    ));
}

/// OVP, OCP and OPP may be lowered below the policy limits, but not raised above them.
#[test]
fn protection_cannot_be_raised_past_the_policy() {
    let mut simulator = Simulator::default();
    let mut psu = connect_with(&mut simulator, BENCH);
    let current = |amps| ProtectionUpdate {
        over_current: Some(amps),
        ..ProtectionUpdate::default()
    };

    psu.set_protection(current(0.1))
        .expect("lowering is allowed");
    psu.set_protection(current(0.4))
        .expect("raising within the policy is allowed");
    assert!(matches!(
        psu.set_protection(current(2.0)),
        Err(Error::OutOfRange {
            parameter: Parameter::OverCurrent,
            ..
        })
    ));
}

/// A NaN threshold is refused, not taken as unchanged and reported as success.
#[test]
fn refuses_nan_threshold() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    let thresholds = ProtectionUpdate {
        over_current: Some(f32::NAN),
        ..ProtectionUpdate::default()
    };

    assert!(matches!(
        psu.set_protection(thresholds),
        Err(Error::Invalid {
            parameter: Parameter::OverCurrent,
            ..
        })
    ));
    drop(psu);
    assert_eq!(simulator.writes(), []);
}

/// A NaN policy limit allows nothing; it is not read as "no limit".
#[test]
fn nan_policy_limit_refuses_writes() {
    let mut simulator = Simulator::default();
    let policy = ControlPolicy {
        max_voltage: f32::NAN,
        ..ControlPolicy::UNRESTRICTED
    };
    let result = connect_with(&mut simulator, policy).set_voltage(30.0);

    assert!(matches!(
        result,
        Err(Error::OutOfRange {
            parameter: Parameter::Voltage,
            ..
        })
    ));
    assert_eq!(simulator.writes(), []);
}

/// A threshold already above the device's bound does not block changing another one.
#[test]
fn existing_threshold_above_bound_is_tolerated() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::OverPower, &310.0f32.to_le_bytes());
    let mut psu = connect(&mut simulator);
    let thresholds = ProtectionUpdate {
        over_current: Some(1.0),
        ..ProtectionUpdate::default()
    };
    psu.set_protection(thresholds)
        .expect("only the changed threshold is checked");
}

/// Preset slots and brightness values outside their ranges are refused.
#[test]
fn refuses_bad_slot_and_brightness() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);

    assert!(psu.set_preset(0, 1.0, 1.0).is_err());
    assert!(psu.set_preset(7, 1.0, 1.0).is_err());
    assert!(matches!(
        psu.set_brightness(15),
        Err(Error::OutOfRange { .. })
    ));
    assert!(matches!(psu.set_brightness(0), Err(Error::Invalid { .. })));
    assert!(matches!(
        psu.set_volume(15),
        Err(Error::OutOfRange {
            parameter: Parameter::Volume,
            ..
        })
    ));
    drop(psu);
    assert_eq!(simulator.writes(), []);
}
