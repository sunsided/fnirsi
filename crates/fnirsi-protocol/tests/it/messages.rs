//! Error and register names read as the documented messages.

use fnirsi_protocol::{DecodeError, EncodeError, PayloadError, Register, UnknownRegister};

/// Every error type names its numbers in its message.
#[test]
fn errors_name_their_numbers() {
    let messages = [
        (
            DecodeError::Garbage { skipped: 3 }.to_string(),
            "skipped 3 bytes",
        ),
        (
            DecodeError::Checksum {
                register: 0xC3,
                expected: 0x01,
                actual: 0x02,
            }
            .to_string(),
            "register 0xC3",
        ),
        (
            EncodeError::PayloadTooLong { len: 300 }.to_string(),
            "300 bytes",
        ),
        (
            EncodeError::BufferTooSmall {
                needed: 9,
                available: 4,
            }
            .to_string(),
            "4 bytes cannot hold a 9 byte frame",
        ),
        (
            PayloadError {
                expected: 4,
                actual: 1,
            }
            .to_string(),
            "expected 4 bytes, got 1",
        ),
        (UnknownRegister(0x07).to_string(), "unknown register 0x07"),
    ];

    for (message, part) in messages {
        assert!(message.contains(part), "{message:?} lacks {part:?}");
    }
}

/// A register displays as its name.
#[test]
fn registers_display_their_name() {
    assert_eq!(Register::Snapshot.to_string(), "Snapshot");
    assert_eq!(Register::SetVoltage.to_string(), "SetVoltage");
}
