//! Known device models and their ratings.

use std::fmt;
use std::ops::RangeInclusive;

/// The product ratings of a model, which cap every setpoint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rating {
    /// Highest output voltage in volts.
    pub max_voltage: f32,
    /// Highest output current in amperes.
    pub max_current: f32,
    /// Highest output power in watts.
    pub max_power: f32,
}

/// The device model, as told by its model register.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Model {
    /// FNIRSI IPS3608: 36 V, 8 A, 285 W, mains powered.
    Ips3608,
    /// FNIRSI DPS-150: 30 V, 5 A, 150 W, powered from a DC input.
    Dps150,
    /// FNIRSI DPS-150P: a DPS-150 with a microampere display.
    Dps150P,
    /// A model this crate does not know. Holds the reported name. Read only.
    Unknown(String),
}

impl Model {
    /// Recognises a model from the content of the model register.
    ///
    /// Case, surrounding whitespace and NUL padding are ignored.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        let name = name.trim_matches(|c: char| c.is_whitespace() || c == '\0');

        match name.to_ascii_uppercase().as_str() {
            "IPS3608" => Self::Ips3608,
            "DPS-150" => Self::Dps150,
            "DPS-150P" => Self::Dps150P,
            _ => Self::Unknown(name.to_owned()),
        }
    }

    /// Returns the model name as the device reports it.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Ips3608 => "IPS3608",
            Self::Dps150 => "DPS-150",
            Self::Dps150P => "DPS-150P",
            Self::Unknown(name) => name,
        }
    }

    /// Returns the product rating, or `None` for an unknown model.
    #[must_use]
    pub const fn rating(&self) -> Option<Rating> {
        match self {
            Self::Ips3608 => Some(Rating {
                max_voltage: 36.0,
                max_current: 8.0,
                max_power: 285.0,
            }),
            Self::Dps150 | Self::Dps150P => Some(Rating {
                max_voltage: 30.0,
                max_current: 5.0,
                max_power: 150.0,
            }),
            Self::Unknown(_) => None,
        }
    }

    /// Returns the factory over-power threshold in watts where it exceeds the bound the
    /// device reports.
    ///
    /// An IPS3608 (hardware V1.1, firmware V1.3) ships with 295.2 W but reports a bound of
    /// 288 W. Without this the factory value could not be written back.
    #[must_use]
    pub const fn factory_over_power(&self) -> Option<f32> {
        match self {
            Self::Ips3608 => Some(295.2),
            _ => None,
        }
    }

    /// Returns the smallest step of the measured current, in amperes.
    ///
    /// The DPS-150P measures in microamperes. The other models measure in milliamperes;
    /// the digits they send below that are noise. Setpoints resolve 1 mA on every model.
    #[must_use]
    pub const fn current_resolution(&self) -> f32 {
        match self {
            Self::Dps150P => 1e-6,
            _ => 1e-3,
        }
    }

    /// Returns the accepted brightness register values, or `None` for an unknown model.
    #[must_use]
    pub const fn brightness_range(&self) -> Option<RangeInclusive<u8>> {
        match self {
            Self::Ips3608 => Some(1..=14),
            Self::Dps150 | Self::Dps150P => Some(0..=15),
            Self::Unknown(_) => None,
        }
    }
}

impl Model {
    /// Returns the brightness the snapshot reports after `value` was written.
    ///
    /// The IPS3608 (hardware V1.1, firmware V1.3) stores brightness as a whole percentage,
    /// `floor(value × 100 / 14)`, and reports `floor(percent × 14 / 100)` in the snapshot.
    /// The round trip loses one step for every level except 7 and 14: writing 10 stores
    /// 71 % and reads back as 9. Measured for all 14 levels; see issue #5.
    ///
    /// Other models report what was written. Measured for all 16 levels (0 to 15) on a
    /// DPS-150P (hardware V1.0, firmware V1.6); the DPS-150 is unverified.
    #[must_use]
    pub fn reported_brightness(&self, value: u8) -> u8 {
        self.reported_level(value)
    }

    /// Returns the volume the snapshot reports after `value` was written.
    ///
    /// The IPS3608 stores volume as a percentage exactly like brightness, so the same
    /// round trip applies ([`Model::reported_brightness`]). Other models report what was
    /// written, measured for all 16 levels on a DPS-150P (hardware V1.0, firmware V1.6).
    #[must_use]
    pub fn reported_volume(&self, value: u8) -> u8 {
        self.reported_level(value)
    }

    /// Tells whether storing a preset also makes it the preset whose protection thresholds
    /// the device enforces.
    ///
    /// True for the IPS3608 (firmware V1.3 and V1.9, see the [firmware notes](https://github.com/sunsided/fnirsi/blob/main/docs/ips3608-firmware.md)).
    /// Such a write swaps the enforced limits without any visible change to the setpoints.
    #[must_use]
    pub const fn preset_write_selects_protection(&self) -> bool {
        matches!(self, Self::Ips3608)
    }

    /// Tells whether the snapshot reports a nominal input voltage instead of a measurement.
    ///
    /// The IPS3608 reports a constant 48 V in the snapshot; a single read of the input
    /// voltage register returns the measured value.
    #[must_use]
    pub const fn snapshot_input_is_nominal(&self) -> bool {
        matches!(self, Self::Ips3608)
    }

    /// Tells whether the device is known to ignore its input under-voltage threshold.
    ///
    /// The IPS3608 firmware (V1.3 and V1.9) stores and reports the threshold but never
    /// compares it, so it never trips. Unknown for the other models.
    #[must_use]
    pub const fn ignores_under_voltage_threshold(&self) -> bool {
        matches!(self, Self::Ips3608)
    }

    /// Returns the accepted volume register values, or `None` for an unknown model.
    ///
    /// The IPS3608 accepts 0 (silent) to 14. The DPS-150 range is taken from the protocol
    /// notes of other projects and is unverified.
    #[must_use]
    pub const fn volume_range(&self) -> Option<RangeInclusive<u8>> {
        match self {
            Self::Ips3608 => Some(0..=14),
            Self::Dps150 | Self::Dps150P => Some(0..=15),
            Self::Unknown(_) => None,
        }
    }

    /// Applies the IPS3608's percentage round trip to a level; other models keep it.
    fn reported_level(&self, value: u8) -> u8 {
        match self {
            Self::Ips3608 => {
                let percent = u16::from(value) * 100 / 14;
                // Never above `value`, so it always fits.
                u8::try_from(percent * 14 / 100).unwrap_or(value)
            }
            _ => value,
        }
    }
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names match regardless of case and padding.
    #[test]
    fn recognises_known_names() {
        assert_eq!(Model::from_name("IPS3608"), Model::Ips3608);
        assert_eq!(Model::from_name(" dps-150\0\0"), Model::Dps150);
        assert_eq!(Model::from_name("DPS-150P"), Model::Dps150P);
        assert!(Model::Dps150P.current_resolution() < Model::Dps150.current_resolution());
        assert!((Model::Ips3608.current_resolution() - 1e-3).abs() < f32::EPSILON);
    }

    /// The IPS3608 brightness round trip matches the levels measured on a real unit.
    #[test]
    fn ips3608_brightness_round_trip_matches_the_device() {
        // Snapshot level (0xFF, offset 96) after writing levels 1..=14 to 0xD6, measured
        // on an IPS3608 with hardware V1.1 and firmware V1.3 (issue #5).
        let measured = [0, 1, 2, 3, 4, 5, 7, 7, 8, 9, 10, 11, 12, 14];
        let reported: Vec<u8> = (1..=14)
            .map(|v| Model::Ips3608.reported_brightness(v))
            .collect();

        assert_eq!(reported, measured);
        assert_eq!(Model::Dps150.reported_brightness(10), 10);
    }

    /// Volume follows the same round trip as brightness; levels set from the panel
    /// (25 % shows as 3, 63 % as 8) agree with it.
    #[test]
    fn ips3608_volume_uses_the_brightness_round_trip() {
        for value in 0..=14 {
            assert_eq!(
                Model::Ips3608.reported_volume(value),
                Model::Ips3608.reported_brightness(value)
            );
        }
    }

    /// The reported brightness is never above the written value, for every byte: the
    /// fallback in [`Model::reported_brightness`] is unreachable.
    #[test]
    fn reported_brightness_never_exceeds_the_written_value() {
        for value in u8::MIN..=u8::MAX {
            assert!(
                Model::Ips3608.reported_brightness(value) <= value,
                "{value}"
            );
        }
    }

    /// The firmware quirks hold for the IPS3608 only; the other models report plainly.
    #[test]
    fn quirks_belong_to_the_ips3608() {
        let others = [
            Model::Dps150,
            Model::Dps150P,
            Model::Unknown("X".to_owned()),
        ];

        assert!(Model::Ips3608.snapshot_input_is_nominal());
        assert!(Model::Ips3608.ignores_under_voltage_threshold());
        assert!(Model::Ips3608.preset_write_selects_protection());
        assert_eq!(Model::Ips3608.factory_over_power(), Some(295.2));

        for model in others {
            assert!(!model.snapshot_input_is_nominal(), "{model}");
            assert!(!model.ignores_under_voltage_threshold(), "{model}");
            assert!(!model.preset_write_selects_protection(), "{model}");
            assert_eq!(model.factory_over_power(), None, "{model}");
        }
    }

    /// Unknown names are kept and carry no rating.
    #[test]
    fn keeps_unknown_names() {
        let model = Model::from_name("IPS9999 ");

        assert_eq!(model, Model::Unknown("IPS9999".to_owned()));
        assert_eq!(model.name(), "IPS9999");
        assert_eq!(model.rating(), None);
        assert_eq!(model.brightness_range(), None);
        assert_eq!(model.volume_range(), None);
    }
}
