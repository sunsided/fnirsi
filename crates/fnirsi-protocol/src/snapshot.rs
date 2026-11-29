//! The full-state payload of the snapshot register.

use crate::value::{
    Measurements, Mode, PayloadError, Preset, ProtectionLimits, ProtectionState, Reader,
};

/// The whole device state, the payload of [`Register::Snapshot`](crate::Register).
///
/// The model, hardware and firmware strings are not part of it.
///
/// # Layout
///
/// 139 bytes, floats little endian:
///
/// ```text
///   0  input voltage          96  brightness (u8)      111  max voltage
///   4  voltage setpoint       97  volume (u8)          115  max current
///   8  current setpoint       98  metering (u8)        119  protection bounds (5 x f32)
///  12  measured V, A, W       99  capacity Ah
///  24  temperature           103  energy Wh
///  28  presets (6 x V, A)    107  output (u8)
///  76  protection (5 x f32)  108  protection state (u8)
///                            109  mode (u8)
///                            110  address (u8)
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    /// Input (supply) voltage in volts. The IPS3608 (firmware V1.3 and V1.9) reports a
    /// constant 48.0 here, not a measurement; a single read of
    /// [`Register::InputVoltage`](crate::Register) returns the measured value.
    pub input_voltage: f32,
    /// Voltage setpoint in volts.
    pub set_voltage: f32,
    /// Current setpoint in amperes.
    pub set_current: f32,
    /// Measured output values.
    pub measurements: Measurements,
    /// Internal temperature in degrees Celsius.
    pub temperature: f32,
    /// The six presets; index 0 is preset 1. Voltage and current only: the IPS3608 keeps
    /// protection thresholds per preset as well, but does not report them.
    pub presets: [Preset; 6],
    /// Protection thresholds of the active preset. Selecting another preset on the device
    /// changes them; which preset is active is not reported.
    pub protection: ProtectionLimits,
    /// Display brightness level. The IPS3608 keeps a percentage internally and reports
    /// `floor(percent × 14 / 100)` here: 75 % set on the front panel shows as 10, and
    /// writing level 10 stores 71 % and shows as 9.
    pub brightness: u8,
    /// Beeper volume level, reported like [`Snapshot::brightness`]: 63 % set on the front
    /// panel of an IPS3608 shows as 8.
    pub volume: u8,
    /// Metering flag, raw register value.
    pub metering: u8,
    /// Accumulated charge in ampere hours.
    pub capacity_ah: f32,
    /// Accumulated energy in watt hours.
    pub energy_wh: f32,
    /// Whether the output is switched on.
    pub output: bool,
    /// Which protection has tripped.
    pub protection_state: ProtectionState,
    /// Regulation mode.
    pub mode: Mode,
    /// Device address, raw register value. Purpose not verified.
    pub address: u8,
    /// Highest voltage setpoint the device accepts right now, in volts. On the IPS3608 this
    /// is the 36 V setting ceiling; the single read of the same register returns a live
    /// value near 46 V instead.
    pub max_voltage: f32,
    /// Highest current setpoint the device accepts, in amperes.
    pub max_current: f32,
    /// Upper bounds of the protection thresholds.
    pub protection_max: ProtectionLimits,
}

impl Snapshot {
    /// Payload length in bytes.
    pub const LEN: usize = 139;

    /// Parses the snapshot payload. Bytes beyond [`Snapshot::LEN`] are ignored.
    ///
    /// # Errors
    ///
    /// Returns [`PayloadError`] if `payload` holds fewer than [`Snapshot::LEN`] bytes.
    pub fn parse(payload: &[u8]) -> Result<Self, PayloadError> {
        let mut reader = Reader::new(payload, Self::LEN);

        // Field order is wire order: struct literal fields are evaluated top to bottom.
        Ok(Self {
            input_voltage: reader.f32()?,
            set_voltage: reader.f32()?,
            set_current: reader.f32()?,
            measurements: Measurements::read(&mut reader)?,
            temperature: reader.f32()?,
            presets: read_presets(&mut reader)?,
            protection: ProtectionLimits::read(&mut reader)?,
            brightness: reader.u8()?,
            volume: reader.u8()?,
            metering: reader.u8()?,
            capacity_ah: reader.f32()?,
            energy_wh: reader.f32()?,
            output: reader.u8()? != 0,
            protection_state: reader.u8()?.into(),
            mode: reader.u8()?.into(),
            address: reader.u8()?,
            max_voltage: reader.f32()?,
            max_current: reader.f32()?,
            protection_max: ProtectionLimits::read(&mut reader)?,
        })
    }
}

/// Reads the six presets from `reader`.
fn read_presets(reader: &mut Reader<'_>) -> Result<[Preset; 6], PayloadError> {
    let mut presets = [Preset::default(); 6];

    for preset in &mut presets {
        *preset = Preset::read(reader)?;
    }

    Ok(presets)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `value` as a little-endian float at `offset`.
    fn put(payload: &mut [u8], offset: usize, value: f32) {
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Builds a payload with a distinct value at every documented offset.
    fn sample() -> [u8; Snapshot::LEN] {
        let mut payload = [0u8; Snapshot::LEN];
        let floats = [
            (0, 20.0),
            (4, 3.3),
            (8, 0.2),
            (12, 3.29),
            (16, 0.04),
            (20, 0.13),
            (24, 31.5),
            (28, 5.0),
            (32, 1.0),
            (68, 24.0),
            (72, 2.0),
            (76, 36.1),
            (80, 8.2),
            (84, 295.0),
            (88, 99.0),
            (92, 9.0),
            (99, 0.5),
            (103, 1.5),
            (111, 36.0),
            (115, 8.2),
            (119, 37.0),
            (135, 48.0),
        ];

        for (offset, value) in floats {
            put(&mut payload, offset, value);
        }

        payload[96] = 10;
        payload[97] = 3;
        payload[98] = 1;
        payload[107] = 1;
        payload[108] = 2;
        payload[109] = 1;
        payload[110] = 1;

        payload
    }

    /// Parses [`sample`].
    fn parsed() -> Snapshot {
        Snapshot::parse(&sample()).expect("payload is long enough")
    }

    /// Setpoints, measurements and temperature land at their documented offsets.
    #[test]
    fn parses_operating_values() {
        let snapshot = parsed();

        assert_eq!(snapshot.input_voltage, 20.0);
        assert_eq!(snapshot.set_voltage, 3.3);
        assert_eq!(snapshot.set_current, 0.2);
        assert_eq!(snapshot.measurements.voltage, 3.29);
        assert_eq!(snapshot.measurements.current, 0.04);
        assert_eq!(snapshot.measurements.power, 0.13);
        assert_eq!(snapshot.temperature, 31.5);
        assert_eq!(snapshot.capacity_ah, 0.5);
        assert_eq!(snapshot.energy_wh, 1.5);
    }

    /// The first and the last preset land at their documented offsets.
    #[test]
    fn parses_presets() {
        let snapshot = parsed();

        assert_eq!(snapshot.presets[0].voltage, 5.0);
        assert_eq!(snapshot.presets[0].current, 1.0);
        assert_eq!(snapshot.presets[5].voltage, 24.0);
        assert_eq!(snapshot.presets[5].current, 2.0);
    }

    /// Protection thresholds and their bounds land at their documented offsets.
    #[test]
    fn parses_protection() {
        let snapshot = parsed();

        assert_eq!(snapshot.protection.over_voltage, 36.1);
        assert_eq!(snapshot.protection.over_current, 8.2);
        assert_eq!(snapshot.protection.over_power, 295.0);
        assert_eq!(snapshot.protection.over_temperature, 99.0);
        assert_eq!(snapshot.protection.under_voltage, 9.0);
        assert_eq!(snapshot.protection_max.over_voltage, 37.0);
        assert_eq!(snapshot.protection_max.under_voltage, 48.0);
    }

    /// The byte-sized fields and the device limits land at their documented offsets.
    #[test]
    fn parses_flags_and_limits() {
        let snapshot = parsed();

        assert_eq!(snapshot.brightness, 10);
        assert_eq!(snapshot.volume, 3);
        assert_eq!(snapshot.metering, 1);
        assert!(snapshot.output);
        assert_eq!(snapshot.protection_state, ProtectionState::OverCurrent);
        assert_eq!(snapshot.mode, Mode::ConstantVoltage);
        assert_eq!(snapshot.address, 1);
        assert_eq!(snapshot.max_voltage, 36.0);
        assert_eq!(snapshot.max_current, 8.2);
    }

    /// One missing byte is an error, extra bytes are not.
    #[test]
    fn checks_payload_length() {
        let payload = sample();
        let mut longer = payload.to_vec();
        longer.push(0xAA);

        assert_eq!(
            Snapshot::parse(&payload[..Snapshot::LEN - 1]),
            Err(PayloadError {
                expected: 139,
                actual: 138
            })
        );
        assert_eq!(Snapshot::parse(&longer), Snapshot::parse(&payload));
    }
}
