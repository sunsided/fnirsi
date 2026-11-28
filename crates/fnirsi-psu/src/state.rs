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
