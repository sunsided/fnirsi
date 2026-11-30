//! The remote session: framing, timing and matching replies to requests.

use std::collections::VecDeque;
use std::thread;
use std::time::{Duration, Instant};

use fnirsi_protocol::{Command, DecodeError, Decoder, Direction, MAX_FRAME, encode};

use crate::error::Error;
use crate::transport::Transport;

/// Most unsolicited items kept while nobody collects them. Older ones are dropped.
const INBOX_LIMIT: usize = 256;

/// Delays the devices need. The defaults were measured on real hardware by others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Pause after the session open and close frames. Third-party notes on the DPS-150
    /// (firmware V1.2) report a request sent sooner than about half a second being
    /// dropped; a DPS-150P on firmware V1.6 answered one sent at once.
    pub session_settle: Duration,
    /// Pause after every write. Writes are not acknowledged, and a frame sent sooner than
    /// about 50 ms can be lost.
    pub set_settle: Duration,
    /// How long to wait for the reply to a read request.
    pub response_timeout: Duration,
    /// How long [`Psu::clear_protection`](crate::Psu::clear_protection) keeps the output
    /// on at 0 V / 0 A for the device to release a latched trip. The output goes off as
    /// soon as the trip reads released. A DPS-150P (firmware V1.6) took 60 to 360 ms;
    /// switched off sooner, the trip stays latched.
    pub release_wait: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            session_settle: Duration::from_millis(500),
            set_settle: Duration::from_millis(100),
            response_timeout: Duration::from_secs(1),
            release_wait: Duration::from_millis(1500),
        }
    }
}

/// Something the device sent that no request was waiting for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    /// A register value: pushed telemetry, or a reply nobody waits for any more.
    Value {
        /// Raw register id.
        register: u8,
        /// The register's payload.
        payload: Vec<u8>,
    },
    /// A problem in the byte stream.
    Warning(DecodeError),
}

/// An open remote session on a transport.
///
/// Opening a session makes the device push telemetry and locks its front panel. The
/// session is closed when this value is dropped, which unlocks the panel.
pub(crate) struct Session<T: Transport> {
    /// The byte pipe to the device.
    transport: T,
    /// Reassembles frames across reads.
    decoder: Decoder,
    /// Delays to respect.
    timing: Timing,
    /// Unsolicited items, oldest first. At most [`INBOX_LIMIT`] long.
    inbox: VecDeque<Incoming>,
    /// Whether the close frame still has to be sent.
    open: bool,
}

impl<T: Transport> Session<T> {
    /// Returns the delays this session respects.
    pub(crate) const fn timing(&self) -> &Timing {
        &self.timing
    }

    /// Sends the session open frame and waits for the device to settle.
    pub(crate) fn open(transport: T, timing: Timing) -> Result<Self, Error> {
        let mut session = Self::begin(transport, timing)?;
        session.listen(timing.session_settle)?;

        Ok(session)
    }

    /// Sends the session open frame and returns at once.
    ///
    /// The device may drop requests for [`Timing::session_settle`] afterwards. The caller
    /// waits that out, which lets several sessions settle at the same time.
    pub(crate) fn begin(transport: T, timing: Timing) -> Result<Self, Error> {
        let mut session = Self {
            transport,
            decoder: Decoder::new(),
            timing,
            inbox: VecDeque::new(),
            open: true,
        };
        session.send(|out| encode::session(true, out))?;

        Ok(session)
    }

    /// Writes a byte register and returns at once, without the settle pause.
    ///
    /// The caller must send nothing else for [`Timing::set_settle`].
    pub(crate) fn fire_u8(&mut self, register: u8, value: u8) -> Result<(), Error> {
        self.send(|out| encode::set_u8(register, value, out))
    }

    /// Sends the session close frame, once. Later calls do nothing.
    pub(crate) fn close(&mut self) -> Result<(), Error> {
        if !self.open {
            return Ok(());
        }

        self.open = false;
        self.send(|out| encode::session(false, out))?;
        thread::sleep(self.timing.session_settle.min(Duration::from_millis(100)));

        Ok(())
    }

    /// Reads `register` and returns its payload.
    ///
    /// Frames for other registers that arrive meanwhile go to the inbox. A pushed frame
    /// for the same register counts as the reply; it carries the same data.
    pub(crate) fn request(&mut self, register: u8) -> Result<Vec<u8>, Error> {
        self.send(|out| encode::get(register, out))?;
        let deadline = Instant::now() + self.timing.response_timeout;

        loop {
            if let Some(payload) = self.pump(Some(register))? {
                return Ok(payload);
            }

            if Instant::now() >= deadline {
                return Err(Error::Timeout { register });
            }
        }
    }

    /// Writes a float register and waits out the settle time.
    pub(crate) fn write_f32(&mut self, register: u8, value: f32) -> Result<(), Error> {
        self.send(|out| encode::set_f32(register, value, out))?;
        thread::sleep(self.timing.set_settle);

        Ok(())
    }

    /// Writes a byte register and waits out the settle time.
    pub(crate) fn write_u8(&mut self, register: u8, value: u8) -> Result<(), Error> {
        self.fire_u8(register, value)?;
        thread::sleep(self.timing.set_settle);

        Ok(())
    }

    /// Collects unsolicited frames for `window`. Reads at least once.
    pub(crate) fn listen(&mut self, window: Duration) -> Result<(), Error> {
        let deadline = Instant::now() + window;

        loop {
            self.pump(None)?;

            if Instant::now() >= deadline {
                return Ok(());
            }
        }
    }

    /// Removes and returns everything in the inbox, oldest first.
    pub(crate) fn drain_inbox(&mut self) -> impl Iterator<Item = Incoming> + '_ {
        self.inbox.drain(..)
    }

    /// Encodes a request with `encoder` and writes it.
    fn send(
        &mut self,
        encoder: impl FnOnce(&mut [u8]) -> Result<usize, encode::EncodeError>,
    ) -> Result<(), Error> {
        let mut request = [0u8; MAX_FRAME];
        let len = encoder(&mut request)?;
        self.transport.write_all(&request[..len])?;

        Ok(())
    }

    /// Reads once and sorts the decoded frames.
    ///
    /// Returns the payload of the first value frame for `wanted`, if one arrived.
    /// Everything else goes to the inbox.
    fn pump(&mut self, wanted: Option<u8>) -> Result<Option<Vec<u8>>, Error> {
        let mut buf = [0u8; 512];
        let read = self.transport.read(&mut buf)?;
        let mut found = None;
        let inbox = &mut self.inbox;

        self.decoder.push(&buf[..read], |result| {
            let incoming = match result {
                Ok(frame) if is_value(&frame) => {
                    if found.is_none() && wanted == Some(frame.register) {
                        found = Some(frame.payload.to_vec());
                        return;
                    }

                    Incoming::Value {
                        register: frame.register,
                        payload: frame.payload.to_vec(),
                    }
                }
                Ok(_) => return,
                Err(error) => Incoming::Warning(error),
            };

            if inbox.len() == INBOX_LIMIT {
                inbox.pop_front();
            }

            inbox.push_back(incoming);
        });

        Ok(found)
    }
}

impl<T: Transport> Drop for Session<T> {
    fn drop(&mut self) {
        // Nothing useful can be done with a failure here; the port is going away.
        let _ = self.close();
    }
}

/// Tells whether a frame carries a register value from the device.
fn is_value(frame: &fnirsi_protocol::Frame<'_>) -> bool {
    frame.direction == Direction::DeviceToHost && frame.command == Command::Get
}

#[cfg(test)]
mod tests {
    use fnirsi_protocol::Frame;

    use super::*;

    /// Builds a frame for register 0xFF without payload.
    const fn frame(direction: Direction, command: Command) -> Frame<'static> {
        Frame {
            direction,
            command,
            register: 0xFF,
            payload: &[],
        }
    }

    /// Only a GET frame from the device carries a register value: echoes of host frames and
    /// other commands do not.
    #[test]
    fn only_device_get_frames_are_values() {
        assert!(is_value(&frame(Direction::DeviceToHost, Command::Get)));
        assert!(!is_value(&frame(Direction::HostToDevice, Command::Get)));
        assert!(!is_value(&frame(Direction::DeviceToHost, Command::Set)));
    }
}
