//! What a connected device can do right now.

use std::ops::RangeInclusive;

use fnirsi_protocol::{ProtectionLimits, Register, Snapshot};

use crate::model::Model;

/// The limits of a connected device, derived from its model and its own report.
///
/// Setpoint limits are the lower of the model's product rating and what the device
/// reports. A unit may report slightly more than its rating, and the DPS-150 reports a
/// voltage ceiling that follows its input voltage, so these values can change over time.
///
/// New fields may be added in minor releases, so the struct cannot be built with a
/// literal outside this crate; use [`Capabilities::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Capabilities {
    /// Highest voltage setpoint in volts.
    pub max_voltage: f32,
    /// Highest current setpoint in amperes.
    pub max_current: f32,
    /// Highest output power in watts. `None` for an unknown model.
    pub max_power: Option<f32>,
    /// Number of preset slots.
    pub presets: u8,
    /// Upper bounds of the protection thresholds. A bound the device does not report is
    /// infinite.
    pub protection_max: ProtectionLimits,
    /// Accepted brightness values. `None` for an unknown model.
    pub brightness: Option<RangeInclusive<u8>>,
    /// Accepted volume values. `None` for an unknown model.
    pub volume: Option<RangeInclusive<u8>>,
    /// Whether the model is recognised and may therefore be written to.
    pub writable: bool,
    /// Whether storing a preset changes the enforced protection thresholds, which is why
    /// it is refused while the output is on.
    pub preset_selects_protection: bool,
}

impl Capabilities {
    /// Derives the capabilities of `model` from the device's `snapshot`.
    #[must_use]
    pub fn new(model: &Model, snapshot: &Snapshot) -> Self {
        let rating = model.rating();
        let cap = |reported: f32, rated: Option<f32>| match rated {
            Some(rated) if reported > 0.0 => reported.min(rated),
            Some(rated) => rated,
            None => reported,
        };

        Self {
            max_voltage: cap(snapshot.max_voltage, rating.map(|r| r.max_voltage)),
            max_current: cap(snapshot.max_current, rating.map(|r| r.max_current)),
            max_power: rating.map(|r| r.max_power),
            presets: Register::PRESETS,
            protection_max: protection_bounds(model, &snapshot.protection_max),
            brightness: model.brightness_range(),
            volume: model.volume_range(),
            writable: rating.is_some(),
            preset_selects_protection: model.preset_write_selects_protection(),
        }
    }
}

/// Derives the protection bounds from what the device reports.
///
/// A bound the device left at zero becomes infinite. The over-power bound is raised to the
/// model's factory threshold where the device reports less than it ships with.
fn protection_bounds(model: &Model, reported: &ProtectionLimits) -> ProtectionLimits {
    let bound = |value: f32| if value > 0.0 { value } else { f32::INFINITY };
    let factory_over_power = model.factory_over_power().unwrap_or(0.0);

    ProtectionLimits {
        over_voltage: bound(reported.over_voltage),
        over_current: bound(reported.over_current),
        over_power: bound(reported.over_power).max(factory_over_power),
        over_temperature: bound(reported.over_temperature),
        under_voltage: bound(reported.under_voltage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bound reported as zero is no bound; the IPS3608 over-power bound is raised to its
    /// factory threshold.
    #[test]
    fn zero_bounds_are_infinite_and_over_power_is_raised() {
        let reported = ProtectionLimits {
            over_voltage: 0.0,
            over_current: 8.3,
            over_power: 288.0,
            over_temperature: 0.0,
            under_voltage: 48.0,
        };
        let ips = protection_bounds(&Model::Ips3608, &reported);
        let dps = protection_bounds(&Model::Dps150, &reported);

        assert_eq!(ips.over_voltage, f32::INFINITY);
        assert_eq!(ips.over_temperature, f32::INFINITY);
        assert_eq!(ips.over_current, 8.3);
        assert_eq!(ips.over_power, 295.2);
        assert_eq!(dps.over_power, 288.0);
    }
}
