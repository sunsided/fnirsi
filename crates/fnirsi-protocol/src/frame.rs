//! Frame layout, direction and command bytes, and the checksum.

/// Largest payload a frame can carry. The length field is a single byte.
pub const MAX_PAYLOAD: usize = 255;

/// Bytes that surround the payload: header, command, register, length and checksum.
pub const OVERHEAD: usize = 5;

/// Largest encoded frame in bytes.
pub const MAX_FRAME: usize = MAX_PAYLOAD + OVERHEAD;

/// Who sent a frame, as told by its header byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Sent by the host. Header byte `0xF1`.
    HostToDevice,
    /// Sent by the power supply. Header byte `0xF0`.
    DeviceToHost,
}

impl Direction {
    /// Returns the header byte that starts a frame travelling in this direction.
    #[must_use]
    pub const fn header(self) -> u8 {
        match self {
            Self::HostToDevice => 0xF1,
            Self::DeviceToHost => 0xF0,
        }
    }

    /// Returns the direction for a header byte, or `None` if the byte starts no frame.
    #[must_use]
    pub const fn from_header(byte: u8) -> Option<Self> {
        match byte {
            0xF1 => Some(Self::HostToDevice),
            0xF0 => Some(Self::DeviceToHost),
            _ => None,
        }
    }
}

/// The command byte of a frame.
///
/// Replies and pushed telemetry from the device use [`Command::Get`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    /// `0xA1`: read a register, or a register value sent by the device.
    Get,
    /// `0xB1`: write a register. The device does not acknowledge it.
    Set,
    /// `0xB0`: baud rate configuration. Not exercised by this project.
    Baud,
    /// `0xC1`: open or close the remote session.
    Session,
    /// `0xC0`: firmware upgrade. Never send this.
    Firmware,
    /// Any other command byte, kept so that unknown frames are not lost.
    Unknown(u8),
}

impl From<u8> for Command {
    fn from(byte: u8) -> Self {
        match byte {
            0xA1 => Self::Get,
            0xB1 => Self::Set,
            0xB0 => Self::Baud,
            0xC1 => Self::Session,
            0xC0 => Self::Firmware,
            other => Self::Unknown(other),
        }
    }
}

impl From<Command> for u8 {
    fn from(command: Command) -> Self {
        match command {
            Command::Get => 0xA1,
            Command::Set => 0xB1,
            Command::Baud => 0xB0,
            Command::Session => 0xC1,
            Command::Firmware => 0xC0,
            Command::Unknown(other) => other,
        }
    }
}

/// One protocol frame that borrows its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    /// Who sent the frame.
    pub direction: Direction,
    /// The command byte.
    pub command: Command,
    /// The raw register id. Kept as a byte so that unknown registers pass through; convert
    /// with [`Register::try_from`](crate::Register).
    pub register: u8,
    /// The payload. At most [`MAX_PAYLOAD`] bytes in a frame that came off the wire.
    pub payload: &'a [u8],
}

impl Frame<'_> {
    /// Returns the checksum byte this frame carries on the wire.
    #[must_use]
    pub fn checksum(&self) -> u8 {
        checksum(self.register, self.payload)
    }

    /// Returns the number of bytes this frame occupies on the wire.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        self.payload.len() + OVERHEAD
    }
}

/// Computes the frame checksum: `(register + length + sum(payload)) & 0xFF`.
///
/// The header and command bytes are not part of it.
#[must_use]
pub fn checksum(register: u8, payload: &[u8]) -> u8 {
    let payload_sum: usize = payload.iter().map(|&byte| usize::from(byte)).sum();
    let total = usize::from(register) + payload.len() + payload_sum;

    total.to_le_bytes()[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented session frames carry the checksums the formula predicts.
    #[test]
    fn checksum_matches_session_frames() {
        assert_eq!(checksum(0x00, &[0x01]), 0x02);
        assert_eq!(checksum(0x00, &[0x00]), 0x01);
    }

    /// The sum wraps at eight bits.
    #[test]
    fn checksum_wraps() {
        assert_eq!(checksum(0xFF, &[0x00]), 0x00);
        assert_eq!(checksum(0xDB, &[0x01]), 0xDD);
    }

    /// Every command byte survives a round trip, known or not.
    #[test]
    fn command_round_trips() {
        for byte in 0..=u8::MAX {
            assert_eq!(u8::from(Command::from(byte)), byte);
        }
    }

    /// Only the two header bytes map to a direction.
    #[test]
    fn direction_round_trips() {
        for direction in [Direction::HostToDevice, Direction::DeviceToHost] {
            assert_eq!(Direction::from_header(direction.header()), Some(direction));
        }

        assert_eq!(Direction::from_header(0xA1), None);
    }
}
