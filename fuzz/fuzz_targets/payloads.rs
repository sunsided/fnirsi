//! Fuzzes every payload parser with arbitrary bytes.
//!
//! A payload comes from the device and is untrusted. Parsers must return an error for
//! short input and never panic; bytes beyond the expected length are ignored.
#![no_main]

use fnirsi_protocol::value::{parse_f32, parse_u8};
use fnirsi_protocol::{Measurements, Mode, ProtectionState, Register, Snapshot};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    assert_eq!(Snapshot::parse(data).is_ok(), data.len() >= Snapshot::LEN);
    assert_eq!(
        Measurements::parse(data).is_ok(),
        data.len() >= Measurements::LEN
    );
    assert_eq!(parse_f32(data).is_ok(), data.len() >= 4);
    assert_eq!(parse_u8(data).is_ok(), !data.is_empty());

    if let Some(&byte) = data.first() {
        let _ = Register::try_from(byte);
        let _ = ProtectionState::from(byte);
        let _ = Mode::from(byte);
    }
});
