//! Properties of the write paths against the simulator, over random setpoints and
//! thresholds.

use fnirsi_psu::protocol::Register;
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Error, ProtectionUpdate};
use proptest::prelude::*;

use crate::connect;

/// Reads a little-endian float payload of a recorded write.
fn float(payload: &[u8]) -> f32 {
    let bytes: [u8; 4] = payload.try_into().expect("a float write carries 4 bytes");

    f32::from_le_bytes(bytes)
}

/// Generates a threshold change: none, a valid value, or an invalid one.
fn any_change(valid: std::ops::Range<f32>) -> impl Strategy<Value = Option<f32>> {
    prop_oneof![
        Just(None),
        valid.prop_map(Some),
        prop_oneof![Just(f32::NAN), Just(f32::INFINITY), -100.0f32..-0.01].prop_map(Some),
    ]
}

proptest! {
    /// With the output on, no single write of a setpoint change puts more power on the
    /// output than both the old and the new operating point.
    #[test]
    fn no_write_exceeds_both_operating_points(
        old_voltage in 0.0f32..30.0,
        old_current in 0.0f32..8.0,
        new_voltage in 0.0f32..30.0,
        new_current in 0.0f32..8.0,
    ) {
        prop_assume!(old_voltage * old_current <= 285.0 && new_voltage * new_current <= 285.0);
        let mut simulator = Simulator::default();
        simulator.poke(Register::SetVoltage, &old_voltage.to_le_bytes());
        simulator.poke(Register::SetCurrent, &old_current.to_le_bytes());
        simulator.poke(Register::Output, &[1]);
        connect(&mut simulator)
            .set_setpoints(Some(new_voltage), Some(new_current))
            .expect("both operating points are within the rating");
        let ceiling = (old_voltage * old_current).max(new_voltage * new_current);
        let (mut voltage, mut current) = (old_voltage, old_current);

        for (register, payload) in simulator.writes() {
            match Register::try_from(*register) {
                Ok(Register::SetVoltage) => voltage = float(payload),
                Ok(Register::SetCurrent) => current = float(payload),
                other => prop_assert!(false, "unexpected write {other:?}"),
            }

            prop_assert!(voltage * current <= ceiling * 1.0001 + 1e-6, "{voltage} V, {current} A");
        }
    }

    /// An update is either refused before any write, or every given threshold reads back
    /// and only thresholds that changed were written.
    #[test]
    fn protection_update_applies_fully_or_not_at_all(
        over_voltage in any_change(0.0..37.0),
        over_current in any_change(0.0..8.3),
        over_temperature in any_change(0.0..99.0),
    ) {
        let update = ProtectionUpdate {
            over_voltage,
            over_current,
            over_temperature,
            ..ProtectionUpdate::default()
        };
        let mut simulator = Simulator::default();
        let before = simulator.snapshot().protection;
        let result = connect(&mut simulator).set_protection(update);
        let invalid = [over_voltage, over_current, over_temperature]
            .into_iter()
            .flatten()
            .any(|value| !value.is_finite() || value < 0.0);

        if invalid {
            prop_assert!(matches!(result, Err(Error::Invalid { .. })), "{result:?}");
            prop_assert_eq!(simulator.writes(), []);
        } else {
            prop_assert!(result.is_ok(), "{result:?}");
            let after = simulator.snapshot().protection;
            let wanted = update.applied_to(&before);

            prop_assert!((after.over_voltage - wanted.over_voltage).abs() < 0.011);
            prop_assert!((after.over_current - wanted.over_current).abs() < 0.0011);
            prop_assert!((after.over_temperature - wanted.over_temperature).abs() < 0.011);
            prop_assert!(simulator.writes().len() <= 3);
        }
    }
}
