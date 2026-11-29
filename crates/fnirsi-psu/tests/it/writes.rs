//! Writes, their order, and their confirmation by read-back.

use fnirsi_psu::protocol::Register;
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Error, Parameter, ProtectionState, ProtectionUpdate};

use crate::{assert_close, connect};

/// Returns the register ids the simulator received writes for, in order.
fn written(simulator: &Simulator) -> Vec<u8> {
    simulator.writes().iter().map(|(id, _)| *id).collect()
}

/// Setpoints reach the device.
#[test]
fn sets_setpoints() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_setpoints(Some(3.3), Some(0.2))
        .expect("setpoints are accepted");
    let state = simulator.snapshot();

    assert_close(state.set_voltage, 3.3);
    assert_close(state.set_current, 0.2);
}

/// A lower current is written before the voltage.
#[test]
fn lowers_current_before_voltage() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_setpoints(Some(12.0), Some(0.5))
        .expect("setpoints are accepted");

    assert_eq!(written(&simulator), [0xC2, 0xC1]);
}

/// A higher current is written after the voltage.
#[test]
fn raises_current_after_voltage() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_setpoints(Some(3.3), Some(2.0))
        .expect("setpoints are accepted");

    assert_eq!(written(&simulator), [0xC1, 0xC2]);
}

/// Setting one setpoint leaves the other untouched.
#[test]
fn single_setpoint_writes_one_register() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_voltage(9.0)
        .expect("voltage is accepted");

    assert_eq!(written(&simulator), [0xC1]);
    assert_close(simulator.snapshot().set_current, 1.0);
}

/// A write the device swallowed is noticed.
#[test]
fn detects_lost_write() {
    let mut simulator = Simulator::default();
    simulator.faults.drop_writes = true;
    let result = connect(&mut simulator).set_voltage(9.0);

    assert!(matches!(
        result,
        Err(Error::ReadbackMismatch {
            parameter: Parameter::Voltage,
            ..
        })
    ));
}

/// The output follows on and off.
#[test]
fn switches_output() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.set_output(true).expect("output switches on");
    let on = psu.state().expect("state is read");
    psu.set_output(false).expect("output switches off");
    let off = psu.state().expect("state is read");

    assert!(on.output);
    assert_close(on.measurements.voltage, 5.0);
    assert!(!off.output);
    assert_close(off.measurements.voltage, 0.0);
}

/// Only thresholds that differ are written.
#[test]
fn writes_changed_protection_thresholds_only() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    let thresholds = ProtectionUpdate {
        over_current: Some(2.5),
        ..ProtectionUpdate::default()
    };
    psu.set_protection(thresholds)
        .expect("thresholds are accepted");
    drop(psu);

    assert_eq!(written(&simulator), [u8::from(Register::OverCurrent)]);
    assert_close(simulator.snapshot().protection.over_current, 2.5);
}

/// A preset is stored in its slot.
#[test]
fn stores_preset() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_preset(3, 12.0, 1.5)
        .expect("preset is accepted");
    let preset = simulator.snapshot().presets[2];

    assert_close(preset.voltage, 12.0);
    assert_close(preset.current, 1.5);
}

/// Brightness is written as a raw value.
#[test]
fn sets_brightness() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_brightness(14)
        .expect("brightness is accepted");

    assert_eq!(simulator.snapshot().brightness, 14);
}

/// Volume uses the same round trip: level 7 reads back as 7, level 10 as 9.
#[test]
fn sets_volume_with_the_ips3608_round_trip() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.set_volume(7).expect("level 7 survives the round trip");
    psu.set_volume(10)
        .expect("level 10 reads back as 9 and is accepted");
    drop(psu);

    assert_eq!(simulator.snapshot().volume, 9);
}

/// Volume 0 is silent, not invalid: unlike brightness, the range starts at 0.
#[test]
fn accepts_silent_volume() {
    let mut simulator = Simulator::default();
    let mut psu = connect(&mut simulator);
    psu.set_volume(7).expect("level 7 is in range");
    psu.set_volume(0).expect("level 0 is in range");
    drop(psu);

    assert_eq!(simulator.snapshot().volume, 0);
}

/// On the IPS3608 most levels read back one step lower; that is not a mismatch.
#[test]
fn accepts_the_ips3608_brightness_round_trip() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .set_brightness(10)
        .expect("level 10 reads back as 9 and is accepted");

    assert_eq!(simulator.snapshot().brightness, 9);
}

/// Returns a simulator with a latched over-voltage trip and setpoints of 5 V / 0.1 A.
fn tripped() -> Simulator {
    let mut simulator = Simulator::default();
    simulator.poke(Register::SetVoltage, &5.0f32.to_le_bytes());
    simulator.poke(Register::SetCurrent, &0.1f32.to_le_bytes());
    simulator.poke(Register::ProtectionState, &[1]);

    simulator
}

/// Clearing a trip leaves the output off and the setpoints as they were, and the output
/// is switched on only after the setpoints read back as zero.
#[test]
fn clears_a_trip_with_the_output_off() {
    let mut simulator = tripped();
    connect(&mut simulator)
        .clear_protection()
        .expect("the trip clears");
    let state = simulator.snapshot();

    assert_eq!(state.protection_state, ProtectionState::Normal);
    assert!(!state.output);
    assert_close(state.set_voltage, 5.0);
    assert_close(state.set_current, 0.1);

    let output = u8::from(Register::Output);
    let voltage = u8::from(Register::SetVoltage);
    let writes = simulator.writes();
    let on = writes
        .iter()
        .position(|(register, payload)| *register == output && payload == &[1])
        .expect("the output was pulsed");
    let zeroed_before_on = writes[..on]
        .iter()
        .any(|(register, payload)| *register == voltage && payload == &0.0f32.to_le_bytes());

    assert!(zeroed_before_on, "the voltage is zeroed before the pulse");
    assert_eq!(writes.get(on + 1), Some(&(output, vec![0])));
}

/// A trip whose cause persists is reported, with the output off and the setpoints back.
#[test]
fn reports_a_trip_that_persists() {
    let mut simulator = tripped().with_sticky_trips();
    let result = connect(&mut simulator).clear_protection();
    let state = simulator.snapshot();

    assert!(
        matches!(
            result,
            Err(Error::DeviceProtection(ProtectionState::OverVoltage))
        ),
        "{result:?}"
    );
    assert!(!state.output);
    assert_close(state.set_voltage, 5.0);
    assert_close(state.set_current, 0.1);
}

/// Without a trip there is nothing to do and nothing is written.
#[test]
fn clearing_without_a_trip_writes_nothing() {
    let mut simulator = Simulator::default();
    connect(&mut simulator)
        .clear_protection()
        .expect("nothing to clear");

    assert_eq!(simulator.writes(), []);
}

/// If the setpoints do not go to zero, the output is never switched on.
#[test]
fn never_pulses_unless_the_setpoints_are_zero() {
    let mut simulator = tripped();
    simulator.faults.drop_writes = true;
    let result = connect(&mut simulator).clear_protection();

    assert!(
        matches!(result, Err(Error::ReadbackMismatch { .. })),
        "{result:?}"
    );
    assert!(
        !simulator
            .writes()
            .iter()
            .any(|(register, payload)| *register == u8::from(Register::Output) && payload == &[1])
    );
}

/// On the IPS3608 storing a preset swaps the enforced protection, so it is refused while
/// the output is on and allowed with the output off.
#[test]
fn refuses_storing_a_preset_on_a_live_ips3608_output() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::Output, &[1]);
    let mut psu = connect(&mut simulator);

    assert!(
        matches!(psu.set_preset(2, 3.3, 0.5), Err(Error::PresetWhileOutputOn)),
        "refused while on"
    );

    psu.set_output(false).expect("switches off");
    psu.set_preset(2, 3.3, 0.5).expect("allowed while off");
}

/// Models without that quirk store presets regardless of the output.
#[test]
fn stores_a_preset_on_a_live_output_of_other_models() {
    let mut simulator = Simulator::new("DPS-150");
    simulator.poke(Register::Output, &[1]);

    connect(&mut simulator)
        .set_preset(2, 3.3, 0.5)
        .expect("no protection swap on this model");
}

/// The IPS3608 snapshot reports a nominal 48 V input; the state carries the measured value.
#[test]
fn reports_the_measured_input_voltage() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::InputVoltage, &46.3f32.to_le_bytes());
    let mut psu = connect(&mut simulator);
    let raw = fnirsi_psu::Snapshot::parse(&psu.query_raw(0xFF).expect("snapshot reads"))
        .expect("snapshot parses");

    assert_close(raw.input_voltage, 48.0);
    assert_close(psu.state().expect("state reads").input_voltage, 46.3);
    assert_close(psu.cached().input_voltage, 46.3);
}

/// A threshold that differs by no more than the read-back tolerance is not written.
#[test]
fn threshold_within_tolerance_is_not_written() {
    let mut simulator = Simulator::default();
    simulator.poke(Register::OverVoltage, &0.0f32.to_le_bytes());
    let mut psu = connect(&mut simulator);
    psu.set_protection(ProtectionUpdate {
        over_voltage: Some(0.011),
        ..ProtectionUpdate::default()
    })
    .expect("a change within tolerance is accepted");
    drop(psu);

    assert_eq!(written(&simulator), []);
}
