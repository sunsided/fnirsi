//! Device identity, events, and keeping the cached state current.

use fnirsi_protocol::value::{parse_f32, parse_u8};
use fnirsi_protocol::{Measurements, PayloadError, ProtectionState, Register, Snapshot};

use crate::error::ProtocolError;
use crate::model::Model;

/// Who the device says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The recognised model.
    pub model: Model,
    /// Hardware version as reported, for example `V1.1`.
    pub hardware: String,
    /// Firmware version as reported, for example `V1.3`.
    pub firmware: String,
}

/// Something that happened on the device without being asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The device pushed fresh measurements.
    Telemetry(Measurements),
    /// The protection state changed.
    Protection(ProtectionState),
    /// The device sent something that could not be understood. The link stays usable.
    Warning(ProtocolError),
}

/// Applies one register value to the cached `snapshot`.
///
/// Returns the event the value gives rise to, if any. Registers that are not part of the
/// cache are ignored.
///
/// # Errors
///
/// Returns [`PayloadError`] if the payload is shorter than the register's layout.
pub(crate) fn apply(
    snapshot: &mut Snapshot,
    register: u8,
    payload: &[u8],
) -> Result<Option<Event>, PayloadError> {
    let Ok(register) = Register::try_from(register) else {
        return Ok(None);
    };

    match register {
        Register::Measurements => {
            snapshot.measurements = Measurements::parse(payload)?;
            return Ok(Some(Event::Telemetry(snapshot.measurements)));
        }
        Register::ProtectionState => {
            let state = ProtectionState::from(parse_u8(payload)?);
            let changed = state != snapshot.protection_state;
            snapshot.protection_state = state;
            return Ok(changed.then_some(Event::Protection(state)));
        }
        Register::InputVoltage => snapshot.input_voltage = parse_f32(payload)?,
        Register::SetVoltage => snapshot.set_voltage = parse_f32(payload)?,
        Register::SetCurrent => snapshot.set_current = parse_f32(payload)?,
        Register::Temperature => snapshot.temperature = parse_f32(payload)?,
        Register::MaxVoltage => snapshot.max_voltage = parse_f32(payload)?,
        Register::MaxCurrent => snapshot.max_current = parse_f32(payload)?,
        Register::Output => snapshot.output = parse_u8(payload)? != 0,
        Register::Mode => snapshot.mode = parse_u8(payload)?.into(),
        _ => {}
    }

    Ok(None)
}

/// Decodes an identity register: ASCII without terminator, possibly padded.
pub(crate) fn text(payload: &[u8]) -> String {
    String::from_utf8_lossy(payload)
        .trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use fnirsi_protocol::Mode;

    use super::*;

    /// Returns a snapshot with every value zero.
    fn zeroed() -> Snapshot {
        Snapshot::parse(&[0; Snapshot::LEN]).expect("a zeroed payload has the full length")
    }

    /// Every cached register lands in its snapshot field.
    #[test]
    fn applies_each_cached_register() {
        let mut snapshot = zeroed();
        let float = |value: f32| value.to_le_bytes();
        let floats = [
            (Register::InputVoltage, 45.5),
            (Register::SetVoltage, 3.3),
            (Register::SetCurrent, 0.25),
            (Register::Temperature, 31.0),
            (Register::MaxVoltage, 36.0),
            (Register::MaxCurrent, 8.2),
        ];

        for (register, value) in floats {
            let event = apply(&mut snapshot, register.into(), &float(value));
            assert_eq!(event, Ok(None), "{register:?}");
        }

        assert_eq!(
            apply(&mut snapshot, Register::Output.into(), &[1]),
            Ok(None)
        );
        assert_eq!(apply(&mut snapshot, Register::Mode.into(), &[1]), Ok(None));

        assert_eq!(snapshot.input_voltage, 45.5);
        assert_eq!(snapshot.set_voltage, 3.3);
        assert_eq!(snapshot.set_current, 0.25);
        assert_eq!(snapshot.temperature, 31.0);
        assert_eq!(snapshot.max_voltage, 36.0);
        assert_eq!(snapshot.max_current, 8.2);
        assert!(snapshot.output);
        assert_eq!(snapshot.mode, Mode::ConstantVoltage);
    }

    /// Output byte 0 means off.
    #[test]
    fn output_zero_is_off() {
        let mut snapshot = zeroed();
        snapshot.output = true;

        apply(&mut snapshot, Register::Output.into(), &[0]).expect("one byte is enough");

        assert!(!snapshot.output);
    }

    /// A protection state is an event only when it changes.
    #[test]
    fn protection_state_is_an_event_only_on_change() {
        let mut snapshot = zeroed();
        let register = u8::from(Register::ProtectionState);
        let tripped = Some(Event::Protection(ProtectionState::OverCurrent));

        assert_eq!(apply(&mut snapshot, register, &[2]), Ok(tripped));
        assert_eq!(snapshot.protection_state, ProtectionState::OverCurrent);
        assert_eq!(apply(&mut snapshot, register, &[2]), Ok(None));
    }

    /// Identity text loses surrounding whitespace and NUL padding, in any mix.
    #[test]
    fn text_trims_whitespace_and_nul_padding() {
        assert_eq!(text(b" IPS3608\0 \0"), "IPS3608");
        assert_eq!(text(b"\0V1.3\n"), "V1.3");
    }
}
