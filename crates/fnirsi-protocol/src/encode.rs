//! Allocation-free encoding of frames into caller-provided buffers.

use core::fmt;

use crate::frame::{Command, Direction, Frame};

/// Register id used by session frames.
const SESSION_REGISTER: u8 = 0x00;

/// Why a frame could not be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    /// The payload does not fit the one-byte length field.
    PayloadTooLong {
        /// Length of the rejected payload in bytes.
        len: usize,
    },
    /// The output buffer cannot hold the encoded frame.
    BufferTooSmall {
        /// Bytes the frame needs.
        needed: usize,
        /// Bytes the buffer offers.
        available: usize,
    },
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooLong { len } => {
                write!(f, "payload of {len} bytes exceeds the 255 byte limit")
            }
            Self::BufferTooSmall { needed, available } => {
                write!(
                    f,
                    "buffer of {available} bytes cannot hold a {needed} byte frame"
                )
            }
        }
    }
}

impl core::error::Error for EncodeError {}

impl Frame<'_> {
    /// Writes the frame to the start of `out` and returns the number of bytes written.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError::PayloadTooLong`] if the payload exceeds
    /// [`MAX_PAYLOAD`](crate::MAX_PAYLOAD) bytes, and [`EncodeError::BufferTooSmall`] if
    /// `out` is shorter than [`Frame::encoded_len`]. Nothing is written in either case.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, EncodeError> {
        let len = self.payload.len();
        let length = u8::try_from(len).map_err(|_| EncodeError::PayloadTooLong { len })?;
        let needed = self.encoded_len();
        let available = out.len();
        let out = out
            .get_mut(..needed)
            .ok_or(EncodeError::BufferTooSmall { needed, available })?;

        out[0] = self.direction.header();
        out[1] = self.command.into();
        out[2] = self.register;
        out[3] = length;
        out[4..needed - 1].copy_from_slice(self.payload);
        out[needed - 1] = self.checksum();

        Ok(needed)
    }
}

/// Encodes a host request with the given command, register and payload.
fn request(
    command: Command,
    register: u8,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, EncodeError> {
    let frame = Frame {
        direction: Direction::HostToDevice,
        command,
        register,
        payload,
    };

    frame.encode(out)
}

/// Encodes a read request for `register`.
///
/// `register` is a [`Register`](crate::Register) or a raw byte. The frame is 6 bytes long.
///
/// # Errors
///
/// Returns [`EncodeError::BufferTooSmall`] if `out` is shorter than 6 bytes.
pub fn get(register: impl Into<u8>, out: &mut [u8]) -> Result<usize, EncodeError> {
    request(Command::Get, register.into(), &[0x00], out)
}

/// Encodes a write of a little-endian `f32` to `register`. The frame is 9 bytes long.
///
/// # Errors
///
/// Returns [`EncodeError::BufferTooSmall`] if `out` is shorter than 9 bytes.
pub fn set_f32(register: impl Into<u8>, value: f32, out: &mut [u8]) -> Result<usize, EncodeError> {
    request(Command::Set, register.into(), &value.to_le_bytes(), out)
}

/// Encodes a write of a single byte to `register`. The frame is 6 bytes long.
///
/// # Errors
///
/// Returns [`EncodeError::BufferTooSmall`] if `out` is shorter than 6 bytes.
pub fn set_u8(register: impl Into<u8>, value: u8, out: &mut [u8]) -> Result<usize, EncodeError> {
    request(Command::Set, register.into(), &[value], out)
}

/// Encodes the frame that opens (`true`) or closes (`false`) the remote session.
///
/// An open session makes the device push telemetry and locks its front panel. Only the
/// close frame releases the lock; closing the serial port does not.
///
/// # Errors
///
/// Returns [`EncodeError::BufferTooSmall`] if `out` is shorter than 6 bytes.
pub fn session(open: bool, out: &mut [u8]) -> Result<usize, EncodeError> {
    request(Command::Session, SESSION_REGISTER, &[u8::from(open)], out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Register;

    /// Encodes with `encoder` into a scratch buffer and returns the written bytes.
    fn encoded(encoder: impl FnOnce(&mut [u8]) -> Result<usize, EncodeError>) -> Vec<u8> {
        let mut out = [0u8; crate::MAX_FRAME];
        let len = encoder(&mut out).expect("encoding succeeds");

        out[..len].to_vec()
    }

    /// The session frames match the bytes documented for real hardware.
    #[test]
    fn session_frames_match_documented_bytes() {
        assert_eq!(
            encoded(|out| session(true, out)),
            [0xF1, 0xC1, 0x00, 0x01, 0x01, 0x02]
        );
        assert_eq!(
            encoded(|out| session(false, out)),
            [0xF1, 0xC1, 0x00, 0x01, 0x00, 0x01]
        );
    }

    /// Read requests carry one zero payload byte.
    #[test]
    fn get_frames_match_documented_bytes() {
        assert_eq!(
            encoded(|out| get(Register::Snapshot, out)),
            [0xF1, 0xA1, 0xFF, 0x01, 0x00, 0x00]
        );
        assert_eq!(
            encoded(|out| get(Register::Model, out)),
            [0xF1, 0xA1, 0xDE, 0x01, 0x00, 0xDF]
        );
    }

    /// Output on and off match the bytes documented for real hardware.
    #[test]
    fn output_frames_match_documented_bytes() {
        assert_eq!(
            encoded(|out| set_u8(Register::Output, 1, out)),
            [0xF1, 0xB1, 0xDB, 0x01, 0x01, 0xDD]
        );
        assert_eq!(
            encoded(|out| set_u8(Register::Output, 0, out)),
            [0xF1, 0xB1, 0xDB, 0x01, 0x00, 0xDC]
        );
    }

    /// Float writes are little endian.
    #[test]
    fn set_f32_is_little_endian() {
        let bytes = encoded(|out| set_f32(Register::SetVoltage, 5.0, out));

        assert_eq!(bytes[..4], [0xF1, 0xB1, 0xC1, 0x04]);
        assert_eq!(bytes[4..8], [0x00, 0x00, 0xA0, 0x40]);
        assert_eq!(bytes[8], 0xC1u8.wrapping_add(0x04 + 0xA0 + 0x40));
    }

    /// A short buffer is rejected and left untouched.
    #[test]
    fn short_buffer_is_rejected() {
        let mut out = [0xEEu8; 5];

        assert_eq!(
            get(Register::Model, &mut out),
            Err(EncodeError::BufferTooSmall {
                needed: 6,
                available: 5
            })
        );
        assert_eq!(out, [0xEE; 5]);
    }

    /// A payload longer than the length byte allows is rejected.
    #[test]
    fn long_payload_is_rejected() {
        let payload = [0u8; 256];
        let mut out = [0u8; 300];

        assert_eq!(
            request(Command::Set, 0xC1, &payload, &mut out),
            Err(EncodeError::PayloadTooLong { len: 256 })
        );
    }
}
