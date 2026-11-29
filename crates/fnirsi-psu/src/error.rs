//! Error types of the device API, one variant per layer.

use std::fmt;

use fnirsi_protocol::{DecodeError, EncodeError, PayloadError, ProtectionState};

use crate::transport::TransportError;

/// The device sent or was to be sent something that violates the wire protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    /// The byte stream held garbage or a frame with a bad checksum.
    #[error(transparent)]
    Decode(#[from] DecodeError),
    /// A request could not be encoded.
    #[error(transparent)]
    Encode(#[from] EncodeError),
    /// A register's payload was shorter than its layout.
    #[error("register {register:#04X}: {source}")]
    Payload {
        /// Raw id of the register the payload belongs to.
        register: u8,
        /// What was wrong with the payload.
        source: PayloadError,
    },
}

/// A quantity that a request sets or that a check compares.
///
/// New variants may be added in minor releases; match with a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Parameter {
    /// Voltage setpoint in volts.
    Voltage,
    /// Current setpoint in amperes.
    Current,
    /// Product of the voltage and current setpoints in watts.
    Power,
    /// Over-voltage protection threshold in volts.
    OverVoltage,
    /// Over-current protection threshold in amperes.
    OverCurrent,
    /// Over-power protection threshold in watts.
    OverPower,
    /// Over-temperature protection threshold in degrees Celsius.
    OverTemperature,
    /// Input under-voltage protection threshold in volts.
    UnderVoltage,
    /// Preset slot number, 1 to 6.
    PresetSlot,
    /// Display brightness, raw register value.
    Brightness,
    /// Beeper volume, raw register value.
    Volume,
    /// Output switch, 0 or 1.
    Output,
}

impl Parameter {
    /// Returns how far a read-back value may differ from the written one.
    ///
    /// The device rounds to its display resolution: 10 mV and 1 mA.
    pub(crate) const fn tolerance(self) -> f32 {
        match self {
            Self::Current | Self::OverCurrent => 0.0011,
            Self::PresetSlot | Self::Brightness | Self::Volume | Self::Output => 0.0,
            _ => 0.011,
        }
    }

    /// Tells whether `wanted` and `actual` differ by more than [`Parameter::tolerance`].
    ///
    /// NaN differs from every value, itself included, so a NaN is never taken as equal.
    /// An infinity differs from everything but the same infinity.
    pub(crate) fn differs(self, wanted: f32, actual: f32) -> bool {
        if wanted.is_nan() || actual.is_nan() {
            return true;
        }

        if wanted.is_infinite() || actual.is_infinite() {
            return wanted.total_cmp(&actual).is_ne();
        }

        (wanted - actual).abs() > self.tolerance()
    }
}

impl fmt::Display for Parameter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Voltage => "voltage",
            Self::Current => "current",
            Self::Power => "power",
            Self::OverVoltage => "over-voltage threshold",
            Self::OverCurrent => "over-current threshold",
            Self::OverPower => "over-power threshold",
            Self::OverTemperature => "over-temperature threshold",
            Self::UnderVoltage => "under-voltage threshold",
            Self::PresetSlot => "preset slot",
            Self::Brightness => "brightness",
            Self::Volume => "volume",
            Self::Output => "output state",
        })
    }
}

/// Anything that can go wrong while talking to a power supply.
///
/// New variants may be added in minor releases; match with a `_` arm.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The byte pipe failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The device or the request violated the wire protocol.
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    /// The device did not answer a read request in time.
    #[error("no reply for register {register:#04X}")]
    Timeout {
        /// Raw id of the register that was requested.
        register: u8,
    },
    /// The model is not recognised, so only reading and switching off are allowed.
    #[error("unrecognised model: only reading and output off are allowed")]
    ReadOnly,
    /// A requested value is negative, not finite, or otherwise meaningless.
    #[error("{requested} is not a valid {parameter}")]
    Invalid {
        /// What the value was meant for.
        parameter: Parameter,
        /// The rejected value.
        requested: f32,
    },
    /// A requested value exceeds the device's capabilities or the control policy.
    #[error("{parameter} {requested} exceeds the limit of {maximum}")]
    OutOfRange {
        /// What the value was meant for.
        parameter: Parameter,
        /// The rejected value.
        requested: f32,
        /// The highest value allowed right now.
        maximum: f32,
    },
    /// The control policy forbids switching the output on.
    #[error("the control policy does not allow switching the output on")]
    OutputOnForbidden,
    /// Storing a preset would change the enforced protection thresholds of a live output.
    #[error(
        "storing a preset makes it the active preset for protection on this model; switch the output off first"
    )]
    PresetWhileOutputOn,
    /// A protection has tripped, so the output cannot be switched on.
    #[error("protection tripped: {0:?}")]
    DeviceProtection(ProtectionState),
    /// The device did not take over a written value.
    #[error("{parameter} read back as {actual}, expected {expected}")]
    ReadbackMismatch {
        /// What was written.
        parameter: Parameter,
        /// The value that was written.
        expected: f32,
        /// The value the device reported afterwards.
        actual: f32,
    },
}

impl From<EncodeError> for Error {
    fn from(error: EncodeError) -> Self {
        Self::Protocol(error.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The read-back tolerances follow the display resolution: 10 mV, 1 mA, exact levels.
    #[test]
    fn tolerances_follow_the_display_resolution() {
        assert_eq!(Parameter::Voltage.tolerance(), 0.011);
        assert_eq!(Parameter::OverPower.tolerance(), 0.011);
        assert_eq!(Parameter::Current.tolerance(), 0.0011);
        assert_eq!(Parameter::OverCurrent.tolerance(), 0.0011);

        for exact in [
            Parameter::PresetSlot,
            Parameter::Brightness,
            Parameter::Volume,
            Parameter::Output,
        ] {
            assert_eq!(exact.tolerance(), 0.0, "{exact:?}");
        }
    }

    /// A difference up to the tolerance is no difference; NaN always differs.
    #[test]
    fn differs_beyond_the_tolerance_only() {
        let voltage = Parameter::Voltage;

        assert!(!voltage.differs(0.011, 0.0));
        assert!(voltage.differs(0.012, 0.0));
        assert!(voltage.differs(f32::NAN, 0.0));
        assert!(voltage.differs(0.0, f32::NAN));
        assert!(!voltage.differs(f32::INFINITY, f32::INFINITY));
        assert!(voltage.differs(f32::INFINITY, f32::NEG_INFINITY));
        assert!(voltage.differs(f32::INFINITY, 36.0));
    }

    /// Parameters read as words in messages.
    #[test]
    fn parameters_display_as_words() {
        assert_eq!(Parameter::Voltage.to_string(), "voltage");
        assert_eq!(Parameter::OverCurrent.to_string(), "over-current threshold");
    }
}
