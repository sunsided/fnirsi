//! The power supply as a device: operations instead of registers.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fnirsi_protocol::{Measurements, ProtectionLimits, ProtectionState, Register, Snapshot};

use crate::capabilities::Capabilities;
use crate::error::{Error, Parameter, ProtocolError};
use crate::model::Model;
use crate::policy::{self, Action, ControlPolicy, protection_values};
use crate::session::{Incoming, Session, Timing};

use crate::state::{self, DeviceInfo, Event};
use crate::transport::Transport;

/// Most events kept while nobody calls [`Psu::poll`]. Older ones are dropped.
const EVENT_LIMIT: usize = 256;

/// Pause between two state reads while a clear pulse waits for the trip to release.
const RELEASE_POLL: Duration = Duration::from_millis(50);

/// How a connection behaves: what it may do and how patient it is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Config {
    /// Limits every write is checked against.
    pub policy: ControlPolicy,
    /// Delays to respect on the wire.
    pub timing: Timing,
}

/// Protection thresholds to change with [`Psu::set_protection`]. `None` keeps one as it is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProtectionUpdate {
    /// New over-voltage threshold in volts.
    pub over_voltage: Option<f32>,
    /// New over-current threshold in amperes.
    pub over_current: Option<f32>,
    /// New over-power threshold in watts.
    pub over_power: Option<f32>,
    /// New over-temperature threshold in degrees Celsius.
    pub over_temperature: Option<f32>,
    /// New input under-voltage threshold in volts.
    pub under_voltage: Option<f32>,
}

impl ProtectionUpdate {
    /// Returns `current` with the thresholds of this update put in.
    #[must_use]
    pub fn applied_to(&self, current: &ProtectionLimits) -> ProtectionLimits {
        ProtectionLimits {
            over_voltage: self.over_voltage.unwrap_or(current.over_voltage),
            over_current: self.over_current.unwrap_or(current.over_current),
            over_power: self.over_power.unwrap_or(current.over_power),
            over_temperature: self.over_temperature.unwrap_or(current.over_temperature),
            under_voltage: self.under_voltage.unwrap_or(current.under_voltage),
        }
    }
}

/// A connected power supply.
///
/// Connecting opens a remote session, which locks the device's front panel. Dropping the
/// value closes the session and unlocks the panel. Neither changes the output state.
///
/// Every write is checked by [`policy::validate`] first, and confirmed by reading the
/// value back afterwards, because the device does not acknowledge writes.
///
/// ```mermaid
/// flowchart LR
///     call[set_*] --> fresh[read state]
///     fresh --> check{policy::validate}
///     check -- refused --> err[Error]
///     check -- ok --> write[write register, settle]
///     write --> back[read state]
///     back --> same{matches?}
///     same -- no --> mismatch[ReadbackMismatch]
///     same -- yes --> done[Ok]
/// ```
pub struct Psu<T: Transport> {
    /// The open session.
    session: Session<T>,
    /// Identity read at connect time.
    info: DeviceInfo,
    /// Limits derived from the model and the latest snapshot.
    capabilities: Capabilities,
    /// Limits the next write is checked against.
    policy: ControlPolicy,
    /// Last known state, kept current by snapshots and pushed telemetry.
    snapshot: Snapshot,
    /// Events not yet handed out by [`Psu::poll`]. At most [`EVENT_LIMIT`] long.
    events: VecDeque<Event>,
}

impl<T: Transport> Psu<T> {
    /// Opens a session on `transport` and reads the device's identity and state.
    ///
    /// An unrecognised model connects too, but accepts no writes except output off.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] if the pipe fails, [`Error::Timeout`] if the device
    /// stays silent, and [`Error::Protocol`] if its state cannot be parsed.
    pub fn connect(transport: T, config: Config) -> Result<Self, Error> {
        let mut session = Session::open(transport, config.timing)?;
        let info = read_info(&mut session)?;
        let snapshot = read_state(&mut session, &info.model)?;

        Ok(Self {
            capabilities: Capabilities::new(&info.model, &snapshot),
            session,
            info,
            policy: config.policy,
            snapshot,
            events: VecDeque::new(),
        })
    }

    /// Returns the identity read when connecting.
    #[must_use]
    pub const fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Returns the device limits as of the latest state read.
    #[must_use]
    pub const fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Returns the policy this connection enforces.
    #[must_use]
    pub const fn policy(&self) -> &ControlPolicy {
        &self.policy
    }

    /// Replaces the policy for the writes that follow.
    ///
    /// For a connection shared by callers with different trust, such as an operator and
    /// an automated client: the owner sets the caller's policy before each operation.
    pub const fn set_policy(&mut self, policy: ControlPolicy) {
        self.policy = policy;
    }

    /// Returns the last known state without talking to the device.
    #[must_use]
    pub const fn cached(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Reads the complete state from the device.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Timeout`] if the device does not answer, [`Error::Protocol`] if
    /// the answer cannot be parsed, and [`Error::Transport`] if the pipe fails.
    pub fn state(&mut self) -> Result<Snapshot, Error> {
        let fresh = read_state(&mut self.session, &self.info.model)?;
        // Queued frames are older than the snapshot and must not overwrite it.
        self.absorb();

        if fresh.protection_state != self.snapshot.protection_state {
            self.push_event(Event::Protection(fresh.protection_state));
        }

        self.snapshot = fresh;
        self.capabilities = Capabilities::new(&self.info.model, &fresh);

        Ok(fresh)
    }

    /// Reads the measured output voltage, current and power.
    ///
    /// # Errors
    ///
    /// Same as [`Psu::state`].
    pub fn telemetry(&mut self) -> Result<Measurements, Error> {
        let register = u8::from(Register::Measurements);
        let payload = self.session.request(register)?;
        let measurements = Measurements::parse(&payload)
            .map_err(|source| ProtocolError::Payload { register, source })?;
        self.snapshot.measurements = measurements;

        Ok(measurements)
    }

    /// Listens for `window` and returns everything that happened since the last call.
    ///
    /// Pushed telemetry also updates the cached state.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] if the pipe fails.
    pub fn poll(&mut self, window: Duration) -> Result<Vec<Event>, Error> {
        self.session.listen(window)?;
        self.absorb();

        Ok(self.events.drain(..).collect())
    }

    /// Sets the voltage setpoint in volts.
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`].
    pub fn set_voltage(&mut self, volts: f32) -> Result<(), Error> {
        self.set_setpoints(Some(volts), None)
    }

    /// Sets the current setpoint in amperes.
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`].
    pub fn set_current(&mut self, amps: f32) -> Result<(), Error> {
        self.set_setpoints(None, Some(amps))
    }

    /// Sets the voltage setpoint, the current setpoint, or both.
    ///
    /// When both change, a lower current is written before the voltage and a higher one
    /// after it, so that the power never exceeds both the old and the new operating point.
    ///
    /// # Errors
    ///
    /// Returns the policy errors of [`policy::validate`] before anything is written,
    /// [`Error::ReadbackMismatch`] if the device did not take a value over, and the
    /// errors of [`Psu::state`].
    pub fn set_setpoints(
        &mut self,
        voltage: Option<f32>,
        current: Option<f32>,
    ) -> Result<(), Error> {
        let before = self.state()?;
        let action = Action::Setpoints { voltage, current };
        policy::validate(&action, &self.capabilities, &self.policy, &before)?;

        let voltage_write = (Register::SetVoltage, voltage);
        let current_write = (Register::SetCurrent, current);
        let lowers_current = current.is_some_and(|amps| amps < before.set_current);
        let writes = if lowers_current {
            [current_write, voltage_write]
        } else {
            [voltage_write, current_write]
        };

        for (register, value) in writes {
            if let Some(value) = value {
                self.session.write_f32(register.into(), value)?;
            }
        }

        let after = self.state()?;
        verify(Parameter::Voltage, voltage, after.set_voltage)?;
        verify(Parameter::Current, current, after.set_current)
    }

    /// Switches the output on or off.
    ///
    /// Switching off is never refused and skips the state read, so it works as an
    /// emergency stop.
    ///
    /// # Errors
    ///
    /// For switching on: the policy errors of [`policy::validate`]. For both:
    /// [`Error::ReadbackMismatch`] if the device did not follow, for example because a
    /// protection tripped at once, and the errors of [`Psu::state`].
    pub fn set_output(&mut self, on: bool) -> Result<(), Error> {
        if on {
            let before = self.state()?;
            policy::validate(&Action::OutputOn, &self.capabilities, &self.policy, &before)?;
        }

        self.session
            .write_u8(Register::Output.into(), u8::from(on))?;
        let after = self.state()?;
        let as_number = |state: bool| f32::from(u8::from(state));

        verify(
            Parameter::Output,
            Some(as_number(on)),
            as_number(after.output),
        )
    }

    /// Clears a latched protection trip and leaves the output off.
    ///
    /// The devices clear a trip only when the output is switched on; that is what the
    /// RUN/STOP key does, and it powers the output in the same press. This method makes
    /// that switch harmless:
    ///
    /// ```mermaid
    /// flowchart LR
    ///     save[save setpoints] --> zero[set 0 V / 0 A, read back]
    ///     zero --> pulse[output on until released, then off]
    ///     pulse --> restore[restore setpoints]
    ///     restore --> check{tripped? output on?}
    /// ```
    ///
    /// The output is never switched on unless the read-back shows exactly 0 V and 0 A. It
    /// stays on until the trip reads released, at most [`Timing::release_wait`]: a
    /// DPS-150P keeps the trip latched if the output goes off within about 100 ms. The
    /// state reads of that wait update the cached state and can queue events, such as the
    /// protection returning to normal, like any other [`Psu::state`] call.
    /// The saved setpoints are written back only once the output reads off, and without
    /// the operator policy, because they are the device's own values. If the output does
    /// not read off, the setpoints stay at 0 V. Does nothing if no protection has
    /// tripped.
    ///
    /// # Errors
    ///
    /// - [`Error::ReadOnly`] for an unknown model.
    /// - [`Error::ReadbackMismatch`] if the setpoints did not go to zero (then nothing
    ///   was switched), if the output is still on (then the setpoints stay at 0 V), or if
    ///   the setpoints were not restored.
    /// - [`Error::DeviceProtection`] if a protection is still active afterwards: still
    ///   latched, for example because the temperature is still above the over-temperature
    ///   threshold, or because its condition persists, such as input under-voltage.
    /// - The errors of [`Psu::state`].
    pub fn clear_protection(&mut self) -> Result<(), Error> {
        let before = self.state()?;
        policy::validate(
            &Action::ClearProtection,
            &self.capabilities,
            &self.policy,
            &before,
        )?;

        if before.protection_state == ProtectionState::Normal {
            return Ok(());
        }

        let pulsed = self.pulse_at_zero_volts();

        if pulsed.is_err() {
            // The off write may be what failed; try once more before looking.
            let _ = self.session.write_u8(Register::Output.into(), 0);
        }

        let settled = self.state()?;
        verify(
            Parameter::Output,
            Some(0.0),
            f32::from(u8::from(settled.output)),
        )?;
        let restored = self.restore_setpoints(before.set_voltage, before.set_current);
        pulsed?;
        restored?;

        let after = self.state()?;

        match after.protection_state {
            ProtectionState::Normal => Ok(()),
            still => Err(Error::DeviceProtection(still)),
        }
    }

    /// Sets 0 V / 0 A, checks the read-back, then switches the output on, waits for the
    /// trip to release, and switches it off again.
    ///
    /// The off write is sent even if the on write or the wait failed.
    fn pulse_at_zero_volts(&mut self) -> Result<(), Error> {
        self.session.write_f32(Register::SetCurrent.into(), 0.0)?;
        self.session.write_f32(Register::SetVoltage.into(), 0.0)?;
        let zeroed = self.state()?;
        require_zero(Parameter::Voltage, zeroed.set_voltage)?;
        require_zero(Parameter::Current, zeroed.set_current)?;

        // Wait even if the on write reported an error: the frame may have arrived, and an
        // output switched off too soon leaves the trip latched. At 0 V / 0 A waiting is
        // harmless, and a broken link ends the wait at the first failed read.
        let on = self.session.write_u8(Register::Output.into(), 1);
        self.wait_for_release();
        let off = self.session.write_u8(Register::Output.into(), 0);
        on?;

        off
    }

    /// Reads the state every [`RELEASE_POLL`] until no protection is reported or
    /// [`Timing::release_wait`] has passed. Reads at least once; a failed read ends the
    /// wait, since the output must go off either way.
    fn wait_for_release(&mut self) {
        let deadline = Instant::now() + self.session.timing().release_wait;

        loop {
            match self.state() {
                Ok(state) if state.protection_state == ProtectionState::Normal => return,
                Ok(_) if Instant::now() < deadline => std::thread::sleep(RELEASE_POLL),
                _ => return,
            }
        }
    }

    /// Writes the setpoints back and checks the read-back. Used with the output off.
    fn restore_setpoints(&mut self, voltage: f32, current: f32) -> Result<(), Error> {
        self.session
            .write_f32(Register::SetVoltage.into(), voltage)?;
        self.session
            .write_f32(Register::SetCurrent.into(), current)?;
        let restored = self.state()?;
        verify(Parameter::Voltage, Some(voltage), restored.set_voltage)?;

        verify(Parameter::Current, Some(current), restored.set_current)
    }

    /// Changes the given protection thresholds of the active preset. Thresholds left out
    /// stay as the fresh state reports them; only thresholds that differ are written.
    ///
    /// The IPS3608 keeps protection thresholds per preset (M1 to M6); a write changes the
    /// active one and leaves the others alone. The others cannot be read.
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`].
    pub fn set_protection(&mut self, update: ProtectionUpdate) -> Result<(), Error> {
        let before = self.state()?;
        let thresholds = update.applied_to(&before.protection);
        let action = Action::Protection(thresholds);
        policy::validate(&action, &self.capabilities, &self.policy, &before)?;
        let wanted = protection_values(&thresholds);

        for ((register, parameter, value), (_, _, old)) in wanted
            .into_iter()
            .zip(protection_values(&before.protection))
        {
            if parameter.differs(value, old) {
                self.session.write_f32(register.into(), value)?;
            }
        }

        let after = self.state()?;

        for ((_, parameter, value), (_, _, actual)) in
            wanted.into_iter().zip(protection_values(&after.protection))
        {
            verify(parameter, Some(value), actual)?;
        }

        Ok(())
    }

    /// Stores a voltage and current pair in preset `slot`, counted from 1.
    ///
    /// On the IPS3608 (firmware V1.3 and V1.9) writing a preset also makes it the preset
    /// whose protection thresholds the device enforces and reports. The setpoints stay as
    /// they are, but [`Snapshot::protection`] and later [`Psu::set_protection`] calls then
    /// refer to preset `slot`. Read the state afterwards to see the thresholds in force.
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`]; a slot outside `1..=6` is [`Error::OutOfRange`].
    pub fn set_preset(&mut self, slot: u8, voltage: f32, current: f32) -> Result<(), Error> {
        let before = self.state()?;
        let action = Action::Preset {
            slot,
            voltage,
            current,
        };
        policy::validate(&action, &self.capabilities, &self.policy, &before)?;
        let (voltage_register, current_register) =
            Register::preset(slot).ok_or(Error::Invalid {
                parameter: Parameter::PresetSlot,
                requested: f32::from(slot),
            })?;
        self.session.write_f32(voltage_register.into(), voltage)?;
        self.session.write_f32(current_register.into(), current)?;

        let stored = self.state()?.presets[usize::from(slot - 1)];
        verify(Parameter::Voltage, Some(voltage), stored.voltage)?;
        verify(Parameter::Current, Some(current), stored.current)
    }

    /// Sets the display brightness to a raw register value in the model's range.
    ///
    /// The read-back expects what the model reports for that value, which on the IPS3608
    /// is often one step lower ([`Model::reported_brightness`](crate::Model::reported_brightness)).
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`].
    pub fn set_brightness(&mut self, value: u8) -> Result<(), Error> {
        let before = self.state()?;
        let action = Action::Brightness(value);
        policy::validate(&action, &self.capabilities, &self.policy, &before)?;
        self.session.write_u8(Register::Brightness.into(), value)?;
        let after = self.state()?;

        let expected = self.info.model.reported_brightness(value);

        verify(
            Parameter::Brightness,
            Some(f32::from(expected)),
            f32::from(after.brightness),
        )
    }

    /// Sets the beeper volume to a raw register value in the model's range.
    ///
    /// The read-back expects what the model reports for that value; on the IPS3608 the
    /// same percentage round trip as for brightness applies
    /// ([`Model::reported_volume`](crate::Model::reported_volume)).
    ///
    /// # Errors
    ///
    /// Same as [`Psu::set_setpoints`].
    pub fn set_volume(&mut self, value: u8) -> Result<(), Error> {
        let before = self.state()?;
        let action = Action::Volume(value);
        policy::validate(&action, &self.capabilities, &self.policy, &before)?;
        self.session.write_u8(Register::Volume.into(), value)?;
        let after = self.state()?;
        let expected = self.info.model.reported_volume(value);

        verify(
            Parameter::Volume,
            Some(f32::from(expected)),
            f32::from(after.volume),
        )
    }

    /// Reads any register and returns its raw payload.
    ///
    /// Meant for diagnostics and reverse engineering. There is no raw write on purpose.
    ///
    /// A single-register read is not equivalent to the same field in the snapshot
    /// ([`Psu::state`]). On the IPS3608 (hardware V1.1, firmware V1.3):
    ///
    /// - brightness and volume read back as percentages, while the snapshot holds levels;
    /// - [`Register::InputVoltage`] returns the measured input; the snapshot reports a
    ///   constant 48 V instead.
    /// - [`Register::MaxVoltage`] returns the measured input minus 0.2 V, not the 36 V
    ///   ceiling the snapshot reports.
    /// - [`Register::OverVoltage`] to [`Register::OverTemperature`] read the thresholds of
    ///   the preset *after* the active one, an off-by-one in the firmware. With preset 6
    ///   active they read past the preset table into the settings bytes instead: key event,
    ///   volume, brightness and language.
    ///
    /// On a DPS-150P (hardware V1.0, firmware V1.6) the reads of
    /// [`Register::OverVoltage`] to [`Register::OverTemperature`] agree with the snapshot.
    /// That does not rule the off-by-one out: its thresholds may not be kept per preset.
    ///
    /// Never use a single read as an authoritative setting or safety limit; the snapshot is
    /// the reference. The firmware analysis behind this is in
    /// [`docs/ips3608-firmware.md`](https://github.com/sunsided/fnirsi/blob/main/docs/ips3608-firmware.md).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Timeout`] if the device does not answer and [`Error::Transport`]
    /// if the pipe fails.
    pub fn query_raw(&mut self, register: u8) -> Result<Vec<u8>, Error> {
        self.session.request(register)
    }

    /// Closes the session, which unlocks the front panel. The output state is kept.
    ///
    /// The device answers nothing afterwards, so every later request times out. Dropping
    /// the value closes the session too, but cannot report a failure.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Transport`] if the close frame could not be written.
    pub fn close(&mut self) -> Result<(), Error> {
        self.session.close()
    }

    /// Moves everything from the session's inbox into the cache and the event queue.
    fn absorb(&mut self) {
        let incoming: Vec<Incoming> = self.session.drain_inbox().collect();

        for item in incoming {
            let event = match item {
                Incoming::Warning(error) => Some(Event::Warning(error.into())),
                Incoming::Value { register, payload } => {
                    state::apply(&mut self.snapshot, register, &payload).unwrap_or_else(|source| {
                        Some(Event::Warning(ProtocolError::Payload { register, source }))
                    })
                }
            };

            if let Some(event) = event {
                self.push_event(event);
            }
        }
    }

    /// Queues an event, dropping the oldest one if the queue is full.
    fn push_event(&mut self, event: Event) {
        if self.events.len() == EVENT_LIMIT {
            self.events.pop_front();
        }

        self.events.push_back(event);
    }
}

/// Reads the model, hardware and firmware registers.
fn read_info<T: Transport>(session: &mut Session<T>) -> Result<DeviceInfo, Error> {
    let mut read = |register: Register| session.request(register.into()).map(|p| state::text(&p));
    let model = read(Register::Model)?;

    Ok(DeviceInfo {
        model: crate::model::Model::from_name(&model),
        hardware: read(Register::HardwareVersion)?,
        firmware: read(Register::FirmwareVersion)?,
    })
}

/// Reads the snapshot and, where the model's snapshot reports a nominal input voltage,
/// replaces it with the measured one from the input voltage register.
fn read_state<T: Transport>(session: &mut Session<T>, model: &Model) -> Result<Snapshot, Error> {
    let mut snapshot = read_snapshot(session)?;

    if model.snapshot_input_is_nominal() {
        let register = u8::from(Register::InputVoltage);
        let payload = session.request(register)?;
        snapshot.input_voltage = fnirsi_protocol::value::parse_f32(&payload)
            .map_err(|source| ProtocolError::Payload { register, source })?;
    }

    Ok(snapshot)
}

/// Reads and parses the snapshot register.
pub(crate) fn read_snapshot<T: Transport>(session: &mut Session<T>) -> Result<Snapshot, Error> {
    let register = u8::from(Register::Snapshot);
    let payload = session.request(register)?;
    let snapshot =
        Snapshot::parse(&payload).map_err(|source| ProtocolError::Payload { register, source })?;

    Ok(snapshot)
}

/// Checks that the device reports exactly zero, without the usual read-back tolerance.
/// NaN is not zero.
fn require_zero(parameter: Parameter, actual: f32) -> Result<(), Error> {
    if actual.abs() > 0.0 || actual.is_nan() {
        return Err(Error::ReadbackMismatch {
            parameter,
            expected: 0.0,
            actual,
        });
    }

    Ok(())
}

/// Compares a written value with what the device reports. `None` means nothing was
/// written, which always passes. A NaN read-back never matches.
fn verify(parameter: Parameter, expected: Option<f32>, actual: f32) -> Result<(), Error> {
    match expected {
        Some(expected) if parameter.differs(expected, actual) => Err(Error::ReadbackMismatch {
            parameter,
            expected,
            actual,
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NaN read-back is a mismatch, not a confirmation.
    #[test]
    fn verify_refuses_nan_read_back() {
        assert!(verify(Parameter::Voltage, Some(5.0), 5.0).is_ok());
        assert!(verify(Parameter::Voltage, None, f32::NAN).is_ok());
        assert!(matches!(
            verify(Parameter::Voltage, Some(5.0), f32::NAN),
            Err(Error::ReadbackMismatch { .. })
        ));
    }
}
