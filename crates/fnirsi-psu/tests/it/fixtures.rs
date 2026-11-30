//! Decoding of bytes recorded from real hardware.

use fnirsi_psu::protocol::{Decoder, Register, Snapshot};
use fnirsi_psu::{Model, ProtectionState};

use crate::assert_close;

/// Everything an IPS3608 (hardware V1.1, firmware V1.3) sent during one `fnirsi psu sniff`:
/// identity, snapshot, single registers and pushed telemetry. Output off, no load.
const IPS3608_CAPTURE: &[u8] = include_bytes!("../fixtures/ips3608-hw1.1-fw1.3/capture.bin");

/// Everything a DPS-150P (hardware V1.0, firmware V1.6) sent during one `fnirsi psu sniff`,
/// from a 20 V DC input. Output off, no load.
const DPS150P_CAPTURE: &[u8] = include_bytes!("../fixtures/dps150p-hw1.0-fw1.6/capture.bin");

/// Decodes `capture` in chunks of `chunk` bytes into register and payload pairs.
fn decode(capture: &[u8], chunk: usize) -> Vec<(u8, Vec<u8>)> {
    let mut decoder = Decoder::new();
    let mut frames = Vec::new();

    for bytes in capture.chunks(chunk) {
        decoder.push(bytes, |result| {
            let frame = result.expect("the capture holds no garbage and no bad checksum");
            frames.push((frame.register, frame.payload.to_vec()));
        });
    }

    frames
}

/// Decodes the IPS3608 capture in chunks of `chunk` bytes.
fn frames(chunk: usize) -> Vec<(u8, Vec<u8>)> {
    decode(IPS3608_CAPTURE, chunk)
}

/// Returns the payload of the first frame for `register`.
fn payload(frames: &[(u8, Vec<u8>)], register: Register) -> &[u8] {
    let id = u8::from(register);

    &frames
        .iter()
        .find(|(frame_register, _)| *frame_register == id)
        .unwrap_or_else(|| panic!("capture holds {register}"))
        .1
}

/// The capture decodes without a single error, however it is fragmented.
#[test]
fn real_capture_decodes_cleanly_at_any_fragmentation() {
    let whole = frames(IPS3608_CAPTURE.len());

    assert_eq!(whole.len(), 35);

    for chunk in [1, 7, 64] {
        assert_eq!(frames(chunk), whole, "chunk size {chunk}");
    }
}

/// The identity registers hold plain ASCII.
#[test]
fn real_identity_is_recognised() {
    let frames = frames(64);

    assert_eq!(
        Model::from_name(&String::from_utf8_lossy(payload(&frames, Register::Model))),
        Model::Ips3608
    );
    assert_eq!(payload(&frames, Register::HardwareVersion), b"V1.1");
    assert_eq!(payload(&frames, Register::FirmwareVersion), b"V1.3");
}

/// The snapshot has the documented length and layout.
#[test]
fn real_snapshot_parses() {
    let frames = frames(64);
    let bytes = payload(&frames, Register::Snapshot);
    let snapshot = Snapshot::parse(bytes).expect("snapshot parses");

    assert_eq!(bytes.len(), Snapshot::LEN);
    assert_close(snapshot.input_voltage, 48.0);
    assert_close(snapshot.set_voltage, 10.0);
    assert_close(snapshot.set_current, 5.0);
    assert_close(snapshot.presets[5].voltage, 5.0);
    assert_close(snapshot.protection.over_power, 295.2);
    assert_close(snapshot.protection_max.over_power, 288.0);
    assert_close(snapshot.max_voltage, 36.0);
    assert_close(snapshot.max_current, 8.2);
    assert_eq!(snapshot.brightness, 14);
    assert!(!snapshot.output);
    assert_eq!(snapshot.protection_state, ProtectionState::Normal);
}

/// Some single-register replies disagree with the snapshot on this firmware, which is
/// why the device API reads state from the snapshot only: brightness reads as a
/// percentage (100 here, level 14 in the snapshot) and the voltage ceiling as a live value
/// near 46 V (36 V in the snapshot). See [`fnirsi_psu::Psu::query_raw`].
#[test]
fn real_single_registers_disagree_with_snapshot() {
    let frames = frames(64);
    let max_voltage =
        fnirsi_psu::protocol::value::parse_f32(payload(&frames, Register::MaxVoltage))
            .expect("four bytes");

    assert_eq!(payload(&frames, Register::Brightness), [100]);
    assert!(max_voltage > 46.0, "single register reports {max_voltage}");
}

/// Reads the `f32` payload of the first frame for `register`.
fn float(frames: &[(u8, Vec<u8>)], register: Register) -> f32 {
    fnirsi_psu::protocol::value::parse_f32(payload(frames, register)).expect("four bytes")
}

/// The DPS-150P capture decodes without a single error, however it is fragmented.
#[test]
fn dps150p_capture_decodes_cleanly_at_any_fragmentation() {
    let whole = decode(DPS150P_CAPTURE, DPS150P_CAPTURE.len());

    assert_eq!(whole.len(), 34);

    for chunk in [1, 7, 64] {
        assert_eq!(decode(DPS150P_CAPTURE, chunk), whole, "chunk size {chunk}");
    }
}

/// The DPS-150P names itself and its versions in plain ASCII.
#[test]
fn dps150p_identity_is_recognised() {
    let frames = decode(DPS150P_CAPTURE, 64);

    assert_eq!(
        Model::from_name(&String::from_utf8_lossy(payload(&frames, Register::Model))),
        Model::Dps150P
    );
    assert_eq!(payload(&frames, Register::HardwareVersion), b"V1.0");
    assert_eq!(payload(&frames, Register::FirmwareVersion), b"V1.6");
}

/// The DPS-150P snapshot has the documented layout, and unlike the IPS3608 it reports the
/// measured input voltage and brightness levels.
#[test]
fn dps150p_snapshot_parses() {
    let frames = decode(DPS150P_CAPTURE, 64);
    let bytes = payload(&frames, Register::Snapshot);
    let snapshot = Snapshot::parse(bytes).expect("snapshot parses");

    assert_eq!(bytes.len(), Snapshot::LEN);
    assert!(
        (snapshot.input_voltage - 20.02).abs() < 0.05,
        "{}",
        snapshot.input_voltage
    );
    assert_close(snapshot.set_voltage, 5.0);
    assert_close(snapshot.set_current, 1.0);
    assert_close(snapshot.protection.over_voltage, 30.0);
    assert_close(snapshot.protection.over_current, 5.1);
    assert_close(snapshot.protection.over_power, 150.0);
    assert_close(snapshot.protection.over_temperature, 80.0);
    assert_eq!(snapshot.brightness, 10);
    assert_eq!(
        payload(&frames, Register::Brightness),
        [snapshot.brightness]
    );
    assert!(!snapshot.output);
    assert_eq!(snapshot.protection_state, ProtectionState::Normal);
}

/// The DPS-150P reports its voltage ceiling as the input voltage minus 0.2 V.
#[test]
fn dps150p_ceiling_follows_the_input() {
    let frames = decode(DPS150P_CAPTURE, 64);
    let margin = float(&frames, Register::InputVoltage) - float(&frames, Register::MaxVoltage);

    assert!((margin - 0.2).abs() < 0.01, "margin {margin}");
}
