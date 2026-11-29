//! A simulated power supply that speaks the wire protocol.
//!
//! It stands in for hardware in tests and demos. It models the register map, the session
//! rule (a closed session answers nothing), a no-load output and the brightness and volume
//! round trip of the IPS3608 ([`Model::reported_brightness`]). It does not model protection trips,
//! other rounding or timing quirks of a real unit.

use std::collections::VecDeque;
use std::thread;
use std::time::{Duration, Instant};

use fnirsi_protocol::{Command, Decoder, Direction, Frame, MAX_FRAME, Register, Snapshot};

use crate::model::Model;
use crate::transport::{Transport, TransportError};

/// How long an idle [`Transport::read`] blocks, so that callers do not spin.
const IDLE_READ: Duration = Duration::from_millis(2);

/// Offset of the measured voltage in the register image.
const MEASURED_VOLTAGE: usize = 12;

/// Ways to make the simulated device misbehave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Faults {
    /// Ignore every write, as a device does when frames follow each other too fast.
    pub drop_writes: bool,
    /// Answer nothing at all.
    pub silent: bool,
    /// Send a telemetry frame in front of every reply.
    pub telemetry_before_reply: bool,
    /// Hand out at most this many bytes per read. Zero means no limit.
    pub max_read: usize,
}

/// A simulated IPS3608 or DPS-150 behind the [`Transport`] trait.
#[derive(Debug, Clone)]
pub struct Simulator {
    /// The register image, laid out like the snapshot payload.
    image: [u8; Snapshot::LEN],
    /// Content of the model register.
    model: String,
    /// Whether the host has opened the session.
    session: bool,
    /// Reassembles the host's frames.
    decoder: Decoder,
    /// Bytes waiting to be read by the host.
    outbox: VecDeque<u8>,
    /// Every write the host sent, as register id and payload, oldest first.
    writes: Vec<(u8, Vec<u8>)>,
    /// Interval of pushed telemetry, if any.
    telemetry_period: Option<Duration>,
    /// When telemetry was last pushed.
    last_push: Instant,
    /// Whether a latched trip survives switching the output on, as an over-temperature
    /// trip does while the device is still hot.
    sticky_trips: bool,
    /// Whether every frame from the host comes back before the answer.
    echo_requests: bool,
    /// Injected misbehaviour.
    pub faults: Faults,
}

impl Default for Simulator {
    fn default() -> Self {
        Self::new("IPS3608")
    }
}

impl Simulator {
    /// Creates a device that reports `model`, with the output off at 5 V and 1 A.
    ///
    /// It reports a current ceiling of 8.2 A, as some real IPS3608 units do.
    #[must_use]
    pub fn new(model: &str) -> Self {
        let mut simulator = Self {
            image: [0; Snapshot::LEN],
            model: model.to_owned(),
            session: false,
            decoder: Decoder::new(),
            outbox: VecDeque::new(),
            writes: Vec::new(),
            telemetry_period: None,
            last_push: Instant::now(),
            sticky_trips: false,
            echo_requests: false,
            faults: Faults::default(),
        };
        let floats: [(Register, f32); 20] = [
            (Register::InputVoltage, 40.0),
            (Register::SetVoltage, 5.0),
            (Register::SetCurrent, 1.0),
            (Register::Temperature, 30.0),
            (Register::Preset1Voltage, 3.3),
            (Register::Preset1Current, 1.0),
            (Register::Preset2Voltage, 5.0),
            (Register::Preset2Current, 2.0),
            (Register::OverVoltage, 36.1),
            (Register::OverCurrent, 8.2),
            (Register::OverPower, 295.0),
            (Register::OverTemperature, 85.0),
            (Register::UnderVoltage, 9.0),
            (Register::MaxVoltage, 36.0),
            (Register::MaxCurrent, 8.2),
            (Register::MaxOverVoltage, 37.0),
            (Register::MaxOverCurrent, 8.3),
            (Register::MaxOverPower, 300.0),
            (Register::MaxOverTemperature, 99.0),
            (Register::MaxUnderVoltage, 48.0),
        ];

        for (register, value) in floats {
            simulator.store(register.into(), &value.to_le_bytes());
        }

        simulator.store(Register::Brightness.into(), &[10]);
        simulator.store(Register::Mode.into(), &[1]);

        simulator
    }

    /// Makes the device push telemetry every `period` while a session is open.
    #[must_use]
    pub const fn with_telemetry(mut self, period: Duration) -> Self {
        self.telemetry_period = Some(period);
        self
    }

    /// Sends every frame from the host back before the answer, as a loopback adapter does.
    #[must_use]
    pub const fn with_echoed_requests(mut self) -> Self {
        self.echo_requests = true;
        self
    }

    /// Keeps a latched protection trip when the output is switched on, as if its cause
    /// persisted. By default, switching on clears a trip, as on the real devices.
    #[must_use]
    pub const fn with_sticky_trips(mut self) -> Self {
        self.sticky_trips = true;
        self
    }

    /// Returns the device's current state.
    ///
    /// # Panics
    ///
    /// Never; the register image always has the snapshot length.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot::parse(&self.image).expect("image has the snapshot length")
    }

    /// Returns whether the host currently holds a session, which locks the front panel.
    #[must_use]
    pub const fn session_open(&self) -> bool {
        self.session
    }

    /// Returns every write received so far, as register id and payload, oldest first.
    #[must_use]
    pub fn writes(&self) -> &[(u8, Vec<u8>)] {
        &self.writes
    }

    /// Overwrites a register, as if changed on the front panel or by a fault.
    pub fn poke(&mut self, register: Register, payload: &[u8]) {
        self.store(register.into(), payload);
    }

    /// Queues raw bytes for the host to read, for example line noise.
    pub fn inject(&mut self, bytes: &[u8]) {
        self.outbox.extend(bytes);
    }

    /// Reacts to one frame from the host.
    fn handle(&mut self, frame: &Frame<'_>) {
        if frame.direction != Direction::HostToDevice {
            return;
        }

        match frame.command {
            Command::Session => self.session = frame.payload.first() == Some(&1),
            Command::Get if self.session && !self.faults.silent => self.reply(frame.register),
            Command::Set if self.session => self.write(frame.register, frame.payload),
            _ => {}
        }
    }

    /// Returns the snapshot payload as the device sends it.
    ///
    /// Like the real IPS3608, its snapshot reports a nominal 48 V input; the input voltage
    /// register holds the measured value.
    fn snapshot_payload(&self) -> Vec<u8> {
        let mut payload = self.image[..Snapshot::LEN].to_vec();

        if Model::from_name(&self.model).snapshot_input_is_nominal() {
            payload[..4].copy_from_slice(&48.0f32.to_le_bytes());
        }

        payload
    }

    /// Queues the value of `register`, behind a telemetry frame if that fault is set.
    fn reply(&mut self, register: u8) {
        if self.faults.telemetry_before_reply {
            self.send_register(Register::Measurements.into());
        }

        self.send_register(register);
    }

    /// Queues a value frame for `register`. Unknown registers are not answered.
    fn send_register(&mut self, register: u8) {
        let payload = match Register::try_from(register) {
            Ok(Register::Model) => self.model.clone().into_bytes(),
            Ok(Register::HardwareVersion) => b"V1.1".to_vec(),
            Ok(Register::FirmwareVersion) => b"V1.3".to_vec(),
            Ok(Register::Snapshot) => self.snapshot_payload(),
            _ => match span(register) {
                Some((offset, len)) => self.image[offset..offset + len].to_vec(),
                None => return,
            },
        };
        let frame = Frame {
            direction: Direction::DeviceToHost,
            command: Command::Get,
            register,
            payload: &payload,
        };
        let mut encoded = [0u8; MAX_FRAME];
        let len = frame
            .encode(&mut encoded)
            .expect("register payloads fit a frame");
        self.outbox.extend(&encoded[..len]);
    }

    /// Records a write and applies it, unless the register is read only or a fault
    /// swallows it.
    fn write(&mut self, register: u8, payload: &[u8]) {
        self.writes.push((register, payload.to_vec()));

        if self.faults.drop_writes || !is_writable(register) {
            return;
        }

        if register == u8::from(Register::Output) && payload == [1] && !self.sticky_trips {
            // Like the real devices: switching on is what clears a latched trip.
            self.store(Register::ProtectionState.into(), &[0]);
        }

        if let [value] = payload
            && let Some(reported) = self.reported_level(register, *value)
        {
            self.store(register, &[reported]);
        } else {
            self.store(register, payload);
        }

        self.update_output();
    }

    /// Returns the level the image keeps for a brightness or volume write, or `None` for
    /// other registers.
    ///
    /// Like the real device, which keeps both settings as percentages.
    fn reported_level(&self, register: u8, value: u8) -> Option<u8> {
        let model = Model::from_name(&self.model);

        match Register::try_from(register) {
            Ok(Register::Brightness) => Some(model.reported_brightness(value)),
            Ok(Register::Volume) => Some(model.reported_volume(value)),
            _ => None,
        }
    }

    /// Copies `payload` into the image if it has the register's length.
    fn store(&mut self, register: u8, payload: &[u8]) {
        if let Some((offset, len)) = span(register)
            && payload.len() == len
        {
            self.image[offset..offset + len].copy_from_slice(payload);
        }
    }

    /// Recomputes the measured values for an output without load.
    fn update_output(&mut self) {
        let state = self.snapshot();
        let voltage = if state.output { state.set_voltage } else { 0.0 };
        self.image[MEASURED_VOLTAGE..MEASURED_VOLTAGE + 4].copy_from_slice(&voltage.to_le_bytes());
    }

    /// Queues the pushed registers if a session is open and the period has passed.
    fn push_telemetry(&mut self) {
        let due = self
            .telemetry_period
            .is_some_and(|period| self.last_push.elapsed() >= period);

        if !due || !self.session || self.faults.silent {
            return;
        }

        self.last_push = Instant::now();

        for register in [
            Register::Measurements,
            Register::InputVoltage,
            Register::Temperature,
        ] {
            self.send_register(register.into());
        }
    }
}

impl Transport for Simulator {
    fn write_all(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if self.echo_requests {
            self.outbox.extend(data);
        }

        let mut decoder = std::mem::take(&mut self.decoder);
        decoder.push(data, |result| {
            if let Ok(frame) = result {
                self.handle(&frame);
            }
        });
        self.decoder = decoder;

        Ok(())
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TransportError> {
        self.push_telemetry();

        if self.outbox.is_empty() {
            thread::sleep(IDLE_READ);
            return Ok(0);
        }

        let limit = match self.faults.max_read {
            0 => buf.len(),
            max => max.min(buf.len()),
        };
        let count = limit.min(self.outbox.len());

        for (slot, byte) in buf.iter_mut().zip(self.outbox.drain(..count)) {
            *slot = byte;
        }

        Ok(count)
    }
}

/// Returns the offset and length of `register` in the register image.
///
/// The image is laid out like the snapshot payload, so the snapshot register spans all
/// of it. Returns `None` for registers that are not part of the image.
fn span(register: u8) -> Option<(usize, usize)> {
    let float = |base: usize, first: u8| Some((base + 4 * usize::from(register - first), 4));

    match register {
        0xC0..=0xC2 => float(0, 0xC0),
        0xC3 => Some((MEASURED_VOLTAGE, 12)),
        0xC4 => Some((24, 4)),
        0xC5..=0xD0 => float(28, 0xC5),
        0xD1..=0xD5 => float(76, 0xD1),
        0xD6..=0xD8 => Some((96 + usize::from(register - 0xD6), 1)),
        0xD9..=0xDA => float(99, 0xD9),
        0xDB..=0xDD => Some((107 + usize::from(register - 0xDB), 1)),
        0xE1 => Some((110, 1)),
        0xE2..=0xE8 => float(111, 0xE2),
        0xFF => Some((0, Snapshot::LEN)),
        _ => None,
    }
}

/// Tells whether the device accepts writes to `register`.
const fn is_writable(register: u8) -> bool {
    matches!(register, 0xC1..=0xC2 | 0xC5..=0xD8 | 0xDB)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The image layout agrees with the snapshot parser for every float register.
    #[test]
    fn image_layout_matches_snapshot() {
        let state = Simulator::default().snapshot();

        assert!((state.set_voltage - 5.0).abs() < f32::EPSILON);
        assert!((state.presets[1].current - 2.0).abs() < f32::EPSILON);
        assert!((state.protection.under_voltage - 9.0).abs() < f32::EPSILON);
        assert!((state.max_current - 8.2).abs() < f32::EPSILON);
        assert!((state.protection_max.under_voltage - 48.0).abs() < f32::EPSILON);
        assert_eq!(state.brightness, 10);
    }

    /// Every span lies inside the image and the last one ends at its end.
    #[test]
    fn spans_stay_inside_image() {
        for register in 0..=u8::MAX {
            if let Some((offset, len)) = span(register) {
                assert!(offset + len <= Snapshot::LEN, "register {register:#04X}");
            }
        }

        assert_eq!(span(0xE8), Some((135, 4)));
    }
}
