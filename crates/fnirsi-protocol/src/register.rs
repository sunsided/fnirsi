//! Names of the known registers.

use core::fmt;

/// A register byte that this crate has no name for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownRegister(pub u8);

impl fmt::Display for UnknownRegister {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown register {:#04X}", self.0)
    }
}

impl core::error::Error for UnknownRegister {}

/// Defines [`Register`] together with its name table and byte conversion, so that the
/// three cannot drift apart.
macro_rules! registers {
    ($($(#[$meta:meta])* $name:ident = $value:literal,)*) => {
        /// A register of the power supply, shared by the IPS3608 and the DPS-150 family.
        ///
        /// Floats are IEEE-754 `f32`, little endian. Frames carry the register as a raw
        /// byte, so registers missing here still decode.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Register {
            $($(#[$meta])* $name = $value,)*
        }

        impl Register {
            /// Every known register, in ascending order of its id.
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            /// Returns the variant name, for logs and diagnostics.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$name => stringify!($name),)*
                }
            }
        }

        impl TryFrom<u8> for Register {
            type Error = UnknownRegister;

            fn try_from(value: u8) -> Result<Self, Self::Error> {
                match value {
                    $($value => Ok(Self::$name),)*
                    other => Err(UnknownRegister(other)),
                }
            }
        }
    };
}

registers! {
    /// Input (supply) voltage in volts. `f32`, read only, pushed by the DPS-150. On the
    /// IPS3608 a single read is the measured input, while the snapshot reports 48.0.
    InputVoltage = 0xC0,
    /// Voltage setpoint in volts. `f32`.
    SetVoltage = 0xC1,
    /// Current setpoint in amperes. `f32`.
    SetCurrent = 0xC2,
    /// Measured output voltage, current and power. Three `f32`, read only, pushed.
    Measurements = 0xC3,
    /// Internal temperature in degrees Celsius. `f32`, read only.
    Temperature = 0xC4,
    /// Preset 1 voltage in volts. `f32`.
    Preset1Voltage = 0xC5,
    /// Preset 1 current in amperes. `f32`.
    Preset1Current = 0xC6,
    /// Preset 2 voltage in volts. `f32`.
    Preset2Voltage = 0xC7,
    /// Preset 2 current in amperes. `f32`.
    Preset2Current = 0xC8,
    /// Preset 3 voltage in volts. `f32`.
    Preset3Voltage = 0xC9,
    /// Preset 3 current in amperes. `f32`.
    Preset3Current = 0xCA,
    /// Preset 4 voltage in volts. `f32`.
    Preset4Voltage = 0xCB,
    /// Preset 4 current in amperes. `f32`.
    Preset4Current = 0xCC,
    /// Preset 5 voltage in volts. `f32`.
    Preset5Voltage = 0xCD,
    /// Preset 5 current in amperes. `f32`.
    Preset5Current = 0xCE,
    /// Preset 6 voltage in volts. `f32`.
    Preset6Voltage = 0xCF,
    /// Preset 6 current in amperes. `f32`.
    Preset6Current = 0xD0,
    /// Over-voltage protection threshold in volts. `f32`. Writes go to the active
    /// preset. On the IPS3608, single reads of this and the next three registers return
    /// a context-dependent settings buffer; read the thresholds from the snapshot.
    OverVoltage = 0xD1,
    /// Over-current protection threshold in amperes. `f32`.
    OverCurrent = 0xD2,
    /// Over-power protection threshold in watts. `f32`.
    OverPower = 0xD3,
    /// Over-temperature protection threshold in degrees Celsius. `f32`.
    OverTemperature = 0xD4,
    /// Input under-voltage protection threshold in volts. `f32`.
    UnderVoltage = 0xD5,
    /// Display brightness. `u8`; 1..=14 on the IPS3608, 0..=15 on the DPS-150. The IPS3608
    /// takes a level and reads back a percentage; the snapshot reports the level.
    Brightness = 0xD6,
    /// Beeper volume. `u8`; 0..=14 on the IPS3608, 0..=15 on the DPS-150. The IPS3608
    /// takes a level and reads back a percentage; the snapshot reports the level.
    Volume = 0xD7,
    /// Energy metering flag. `u8`, 0 or 1. Meaning verified on the IPS3608 only.
    Metering = 0xD8,
    /// Accumulated charge in ampere hours. `f32`, read only.
    Capacity = 0xD9,
    /// Accumulated energy in watt hours. `f32`, read only.
    Energy = 0xDA,
    /// Output switch. `u8`, 0 off, 1 on.
    Output = 0xDB,
    /// Tripped protection, see [`ProtectionState`](crate::ProtectionState). `u8`, read only.
    ProtectionState = 0xDC,
    /// Regulation mode, see [`Mode`](crate::Mode). `u8`, read only.
    Mode = 0xDD,
    /// Model name. ASCII without terminator, read only.
    Model = 0xDE,
    /// Hardware version. ASCII, read only.
    HardwareVersion = 0xDF,
    /// Firmware version. ASCII, read only.
    FirmwareVersion = 0xE0,
    /// Device address. `u8`, read only. Purpose not verified.
    Address = 0xE1,
    /// Highest voltage setpoint the device accepts right now, in volts. `f32`, read only.
    /// Read it from the snapshot: a single read on the IPS3608 returns the measured input
    /// minus 0.2 V instead of the 36 V ceiling.
    MaxVoltage = 0xE2,
    /// Highest current setpoint the device accepts, in amperes. `f32`, read only.
    MaxCurrent = 0xE3,
    /// Upper bound of [`Register::OverVoltage`] in volts. `f32`, read only.
    MaxOverVoltage = 0xE4,
    /// Upper bound of [`Register::OverCurrent`] in amperes. `f32`, read only.
    MaxOverCurrent = 0xE5,
    /// Upper bound of [`Register::OverPower`] in watts. `f32`, read only.
    MaxOverPower = 0xE6,
    /// Upper bound of [`Register::OverTemperature`] in degrees Celsius. `f32`, read only.
    MaxOverTemperature = 0xE7,
    /// Upper bound of [`Register::UnderVoltage`] in volts. `f32`, read only.
    MaxUnderVoltage = 0xE8,
    /// The whole device state in one payload, see [`Snapshot`](crate::Snapshot). Read only.
    Snapshot = 0xFF,
}

impl Register {
    /// Number of preset slots.
    pub const PRESETS: u8 = 6;

    /// Returns the voltage and current registers of preset `slot`, counted from 1.
    ///
    /// Returns `None` if `slot` is not in `1..=6`.
    #[must_use]
    pub fn preset(slot: u8) -> Option<(Self, Self)> {
        if !(1..=Self::PRESETS).contains(&slot) {
            return None;
        }

        let voltage = Self::Preset1Voltage as u8 + 2 * (slot - 1);

        Some((
            Self::try_from(voltage).ok()?,
            Self::try_from(voltage + 1).ok()?,
        ))
    }
}

impl From<Register> for u8 {
    fn from(register: Register) -> Self {
        register as Self
    }
}

impl fmt::Display for Register {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every listed register converts to its byte and back.
    #[test]
    fn known_registers_round_trip() {
        for &register in Register::ALL {
            assert_eq!(Register::try_from(u8::from(register)), Ok(register));
        }
    }

    /// The list is sorted and free of duplicates.
    #[test]
    fn all_is_strictly_ascending() {
        assert!(
            Register::ALL
                .windows(2)
                .all(|pair| u8::from(pair[0]) < u8::from(pair[1]))
        );
    }

    /// Bytes outside the map are reported, not guessed.
    #[test]
    fn unknown_bytes_are_rejected() {
        assert_eq!(Register::try_from(0x00), Err(UnknownRegister(0x00)));
        assert_eq!(Register::try_from(0xE9), Err(UnknownRegister(0xE9)));
    }

    /// Preset slots map to consecutive voltage and current registers.
    #[test]
    fn preset_slots_map_to_register_pairs() {
        assert_eq!(
            Register::preset(1),
            Some((Register::Preset1Voltage, Register::Preset1Current))
        );
        assert_eq!(
            Register::preset(6),
            Some((Register::Preset6Voltage, Register::Preset6Current))
        );
        assert_eq!(Register::preset(0), None);
        assert_eq!(Register::preset(7), None);
    }
}
