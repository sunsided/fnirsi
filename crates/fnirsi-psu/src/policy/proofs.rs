//! Bounded proofs of the safety rules, checked by `cargo kani` (`task kani`).

use super::*;

/// Returns the highest value a limit allows: a NaN limit allows nothing above zero.
fn ceiling(limit: f32) -> f32 {
    if limit.is_nan() { 0.0 } else { limit }
}

/// `check` accepts a value only if it is finite, not negative and within the maximum.
#[kani::proof]
fn check_accepts_only_meaningful_values_within_the_maximum() {
    let requested: f32 = kani::any();
    let maximum: f32 = kani::any();

    if check(Parameter::Voltage, requested, maximum).is_ok() {
        assert!(requested.is_finite());
        assert!(requested >= 0.0);
        assert!(requested <= maximum);
    }
}

/// The effective limit never exceeds either limit; a NaN limit allows nothing above
/// zero.
#[kani::proof]
fn lower_never_exceeds_either_limit() {
    let device: f32 = kani::any();
    let policy: f32 = kani::any();
    let limit = lower(device, policy);

    assert!(!limit.is_nan());
    assert!(limit <= ceiling(device));
    assert!(limit <= ceiling(policy));
}

/// An accepted setpoint change stays within the voltage and current limits, and with
/// the output on the resulting power stays within the power limit.
#[kani::proof]
fn accepted_setpoints_stay_within_the_limits() {
    let limits = Limits {
        voltage: lower(kani::any(), kani::any()),
        current: lower(kani::any(), kani::any()),
        power: lower(kani::any(), kani::any()),
    };
    let mut state =
        Snapshot::parse(&[0; Snapshot::LEN]).expect("a zeroed payload has the full length");
    state.set_voltage = kani::any();
    state.set_current = kani::any();
    state.output = kani::any();
    // An infinite device setpoint gives a NaN product, which `check` refuses; the unit
    // tests cover that path.
    kani::assume(state.set_voltage.is_finite() && state.set_current.is_finite());
    let voltage: Option<f32> = kani::any();
    let current: Option<f32> = kani::any();

    if limits.check_change(voltage, current, &state).is_ok() {
        if let Some(volts) = voltage {
            assert!(volts.is_finite() && volts >= 0.0 && volts <= limits.voltage);
        }

        if let Some(amps) = current {
            assert!(amps.is_finite() && amps >= 0.0 && amps <= limits.current);
        }

        if state.output {
            let product =
                voltage.unwrap_or(state.set_voltage) * current.unwrap_or(state.set_current);
            assert!(product <= limits.power);
        }
    }
}

/// A threshold that rises is never accepted above its policy backstop.
#[kani::proof]
fn raised_threshold_stays_within_the_backstop() {
    let requested: f32 = kani::any();
    let existing: f32 = kani::any();
    let bound: f32 = kani::any();
    let backstop: f32 = kani::any();
    let wanted = ProtectionLimits {
        over_current: requested,
        ..ProtectionLimits::default()
    };
    let current = ProtectionLimits {
        over_current: existing,
        ..ProtectionLimits::default()
    };
    let bounds = ProtectionLimits {
        over_current: bound,
        ..ProtectionLimits::default()
    };
    let policy = ControlPolicy {
        max_current: backstop,
        ..ControlPolicy::UNRESTRICTED
    };

    let accepted = check_protection(&wanted, &current, &bounds, &policy).is_ok();

    if accepted && Parameter::OverCurrent.differs(requested, existing) {
        assert!(requested.is_finite() && requested >= 0.0);
        assert!(requested <= ceiling(bound));

        if requested > existing {
            assert!(requested <= ceiling(backstop));
        }
    }
}
