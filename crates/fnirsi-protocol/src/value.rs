//! Typed register payloads and the reader they are parsed with.

use core::fmt;

/// A payload was shorter than its register's layout requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayloadError {
    /// Bytes the layout needs.
    pub expected: usize,
    /// Bytes the payload holds.
    pub actual: usize,
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "payload too short: expected {} bytes, got {}",
            self.expected, self.actual
        )
    }
}

impl core::error::Error for PayloadError {}

/// Sequential little-endian reader over a payload of known minimum length.
pub(crate) struct Reader<'a> {
    /// Bytes not yet read.
    rest: &'a [u8],
    /// Error to return when the payload runs out.
    short: PayloadError,
}

impl<'a> Reader<'a> {
    /// Creates a reader over `payload`, whose layout needs `expected` bytes.
    pub(crate) const fn new(payload: &'a [u8], expected: usize) -> Self {
        Self {
            rest: payload,
            short: PayloadError {
                expected,
                actual: payload.len(),
            },
        }
    }

    /// Reads the next little-endian `f32`.
    pub(crate) fn f32(&mut self) -> Result<f32, PayloadError> {
        let (chunk, rest) = self.rest.split_first_chunk::<4>().ok_or(self.short)?;
        self.rest = rest;

        Ok(f32::from_le_bytes(*chunk))
    }

    /// Reads the next byte.
    pub(crate) fn u8(&mut self) -> Result<u8, PayloadError> {
        let (&byte, rest) = self.rest.split_first().ok_or(self.short)?;
        self.rest = rest;

        Ok(byte)
    }
}

/// Parses a single-float register payload.
///
/// # Errors
///
/// Returns [`PayloadError`] if `payload` holds fewer than 4 bytes.
pub fn parse_f32(payload: &[u8]) -> Result<f32, PayloadError> {
    Reader::new(payload, 4).f32()
}

/// Parses a single-byte register payload.
///
/// # Errors
///
/// Returns [`PayloadError`] if `payload` is empty.
pub fn parse_u8(payload: &[u8]) -> Result<u8, PayloadError> {
    Reader::new(payload, 1).u8()
}

/// Measured output values, the payload of [`Register::Measurements`](crate::Register).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Measurements {
    /// Output voltage in volts.
    pub voltage: f32,
    /// Output current in amperes.
    pub current: f32,
    /// Output power in watts, as computed by the device.
    pub power: f32,
}

impl Measurements {
    /// Payload length in bytes.
    pub const LEN: usize = 12;

    /// Parses the 12-byte payload: voltage, current, power.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadError`] if `payload` holds fewer than [`Measurements::LEN`] bytes.
    pub fn parse(payload: &[u8]) -> Result<Self, PayloadError> {
        Self::read(&mut Reader::new(payload, Self::LEN))
    }

    /// Reads the three values from `reader`.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, PayloadError> {
        Ok(Self {
            voltage: reader.f32()?,
            current: reader.f32()?,
            power: reader.f32()?,
        })
    }
}

/// One stored voltage and current pair.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Preset {
    /// Stored voltage setpoint in volts.
    pub voltage: f32,
    /// Stored current setpoint in amperes.
    pub current: f32,
}

impl Preset {
    /// Reads voltage, then current, from `reader`.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, PayloadError> {
        Ok(Self {
            voltage: reader.f32()?,
            current: reader.f32()?,
        })
    }
}

/// The five protection thresholds, or the upper bounds of those thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProtectionLimits {
    /// Over-voltage threshold in volts.
    pub over_voltage: f32,
    /// Over-current threshold in amperes.
    pub over_current: f32,
    /// Over-power threshold in watts.
    pub over_power: f32,
    /// Over-temperature threshold in degrees Celsius.
    pub over_temperature: f32,
    /// Input under-voltage threshold in volts.
    pub under_voltage: f32,
}

impl ProtectionLimits {
    /// Reads the five thresholds from `reader` in register order.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, PayloadError> {
        Ok(Self {
            over_voltage: reader.f32()?,
            over_current: reader.f32()?,
            over_power: reader.f32()?,
            over_temperature: reader.f32()?,
            under_voltage: reader.f32()?,
        })
    }
}

/// Which protection has tripped, the payload of
/// [`Register::ProtectionState`](crate::Register).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProtectionState {
    /// No protection is active.
    #[default]
    Normal,
    /// Over-voltage protection tripped.
    OverVoltage,
    /// Over-current protection tripped.
    OverCurrent,
    /// Over-power protection tripped.
    OverPower,
    /// Over-temperature protection tripped.
    OverTemperature,
    /// Input voltage is below the under-voltage threshold. Not latched.
    UnderVoltage,
    /// Reverse connection at the output. Reported for the IPS3608 only.
    ReverseConnection,
    /// A value this crate has no name for.
    Unknown(u8),
}

impl From<u8> for ProtectionState {
    fn from(byte: u8) -> Self {
        match byte {
            0 => Self::Normal,
            1 => Self::OverVoltage,
            2 => Self::OverCurrent,
            3 => Self::OverPower,
            4 => Self::OverTemperature,
            5 => Self::UnderVoltage,
            6 => Self::ReverseConnection,
            other => Self::Unknown(other),
        }
    }
}

/// Regulation mode, the payload of [`Register::Mode`](crate::Register).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Constant current: the load draws the current limit.
    ConstantCurrent,
    /// Constant voltage: the output holds the voltage setpoint.
    ConstantVoltage,
    /// A value this crate has no name for.
    Unknown(u8),
}

impl From<u8> for Mode {
    fn from(byte: u8) -> Self {
        match byte {
            0 => Self::ConstantCurrent,
            1 => Self::ConstantVoltage,
            other => Self::Unknown(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Floats are read little endian and extra bytes are ignored.
    #[test]
    fn parses_f32() {
        assert_eq!(parse_f32(&[0x00, 0x00, 0xA0, 0x40, 0xFF]), Ok(5.0));
        assert_eq!(
            parse_f32(&[0x00, 0x00, 0xA0]),
            Err(PayloadError {
                expected: 4,
                actual: 3
            })
        );
    }

    /// Single bytes need one byte.
    #[test]
    fn parses_u8() {
        assert_eq!(parse_u8(&[7]), Ok(7));
        assert_eq!(
            parse_u8(&[]),
            Err(PayloadError {
                expected: 1,
                actual: 0
            })
        );
    }

    /// Measurements come as voltage, current, power.
    #[test]
    fn parses_measurements() {
        let mut payload = Vec::new();
        for value in [3.3f32, 0.25, 0.825] {
            payload.extend(value.to_le_bytes());
        }

        assert_eq!(
            Measurements::parse(&payload),
            Ok(Measurements {
                voltage: 3.3,
                current: 0.25,
                power: 0.825
            })
        );
        assert_eq!(
            Measurements::parse(&payload[..11]),
            Err(PayloadError {
                expected: 12,
                actual: 11
            })
        );
    }

    /// The enum values match the documented register values.
    #[test]
    fn maps_state_and_mode_bytes() {
        assert_eq!(ProtectionState::from(0), ProtectionState::Normal);
        assert_eq!(ProtectionState::from(2), ProtectionState::OverCurrent);
        assert_eq!(ProtectionState::from(5), ProtectionState::UnderVoltage);
        assert_eq!(ProtectionState::from(9), ProtectionState::Unknown(9));
        assert_eq!(Mode::from(0), Mode::ConstantCurrent);
        assert_eq!(Mode::from(1), Mode::ConstantVoltage);
        assert_eq!(Mode::from(2), Mode::Unknown(2));
    }
}

/// Bounded proofs of the payload readers, checked by `cargo kani` (`task kani`).
#[cfg(kani)]
mod proofs;
