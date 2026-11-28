//! Streaming frame decoder on a fixed buffer.

use core::fmt;

use crate::frame::{Command, Direction, Frame, MAX_FRAME, OVERHEAD, checksum};

/// Bytes needed before the payload length is known: header, command, register, length.
const PREFIX: usize = 4;

/// A problem found in the byte stream. Decoding continues after every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// Bytes that belong to no frame were dropped.
    Garbage {
        /// Number of bytes dropped in this run.
        skipped: usize,
    },
    /// A candidate frame failed its checksum. One byte was dropped and the scan resumed.
    Checksum {
        /// Register id of the candidate frame.
        register: u8,
        /// Checksum computed from the received bytes.
        expected: u8,
        /// Checksum byte found on the wire.
        actual: u8,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Garbage { skipped } => write!(f, "skipped {skipped} bytes outside any frame"),
            Self::Checksum {
                register,
                expected,
                actual,
            } => write!(
                f,
                "checksum mismatch on register {register:#04X}: computed {expected:#04X}, received {actual:#04X}"
            ),
        }
    }
}

impl core::error::Error for DecodeError {}

/// Reassembles frames from a byte stream.
///
/// Frames may arrive fragmented, several per read, or behind line noise. Feed every
/// received chunk to [`Decoder::push`]; it calls the sink once per frame or problem.
///
/// Frames of both directions are accepted, so a capture of transmitted bytes decodes too.
/// Frames with an unknown command or register are passed through unchanged.
///
/// # Resynchronisation
///
/// A frame is trusted only if its checksum matches. On a mismatch the decoder drops one
/// byte and rescans, because header bytes also occur inside float payloads. A false header
/// claims the length byte that follows it, so the decoder may wait for up to
/// [`MAX_FRAME`] bytes before it can reject the candidate and move on.
#[derive(Debug, Clone)]
pub struct Decoder {
    /// Received bytes not yet consumed. Only `buf[..len]` is meaningful.
    buf: [u8; MAX_FRAME],
    /// Number of valid bytes at the start of `buf`. Below [`MAX_FRAME`] between calls.
    len: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Creates an empty decoder.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_FRAME],
            len: 0,
        }
    }

    /// Discards any partially received frame.
    pub const fn reset(&mut self) {
        self.len = 0;
    }

    /// Feeds received bytes and reports every completed frame and every problem to `sink`.
    ///
    /// `bytes` may have any length, including zero. Frames handed to `sink` borrow the
    /// decoder's buffer and are valid only during the call.
    pub fn push(&mut self, mut bytes: &[u8], mut sink: impl FnMut(Result<Frame<'_>, DecodeError>)) {
        loop {
            let taken = self.fill(bytes);
            bytes = &bytes[taken..];
            self.drain(&mut sink);

            if bytes.is_empty() {
                break;
            }
        }
    }

    /// Copies as many of `bytes` as fit into the buffer and returns how many were taken.
    fn fill(&mut self, bytes: &[u8]) -> usize {
        let taken = bytes.len().min(MAX_FRAME - self.len);
        self.buf[self.len..self.len + taken].copy_from_slice(&bytes[..taken]);
        self.len += taken;

        taken
    }

    /// Emits every complete frame in the buffer and keeps the unfinished tail.
    ///
    /// Always leaves room in the buffer: a full buffer starts with a header and therefore
    /// holds a complete candidate, which is either emitted or rejected.
    fn drain(&mut self, sink: &mut impl FnMut(Result<Frame<'_>, DecodeError>)) {
        let mut pos = 0;

        while let Some(total) = self.next_candidate(&mut pos, sink) {
            match parse(&self.buf[pos..pos + total]) {
                Ok(frame) => {
                    sink(Ok(frame));
                    pos += total;
                }
                Err(error) => {
                    sink(Err(error));
                    pos += 1;
                }
            }
        }

        self.buf.copy_within(pos..self.len, 0);
        self.len -= pos;
    }

    /// Advances `pos` to the next header and returns the candidate's total length.
    ///
    /// Skipped bytes are reported as [`DecodeError::Garbage`]. Returns `None` when the
    /// buffer holds no complete candidate; `pos` then marks the bytes to keep.
    fn next_candidate(
        &self,
        pos: &mut usize,
        sink: &mut impl FnMut(Result<Frame<'_>, DecodeError>),
    ) -> Option<usize> {
        let window = &self.buf[*pos..self.len];
        let header = window
            .iter()
            .position(|&byte| Direction::from_header(byte).is_some());
        let skipped = header.unwrap_or(window.len());

        if skipped > 0 {
            sink(Err(DecodeError::Garbage { skipped }));
        }

        *pos += skipped;
        let available = self.len - *pos;

        if available < PREFIX {
            return None;
        }

        let total = usize::from(self.buf[*pos + PREFIX - 1]) + OVERHEAD;

        (available >= total).then_some(total)
    }
}

/// Parses exactly one candidate frame and checks its checksum.
///
/// `bytes` must start with a header byte and be `length + OVERHEAD` bytes long.
fn parse(bytes: &[u8]) -> Result<Frame<'_>, DecodeError> {
    let (&actual, body) = bytes
        .split_last()
        .expect("candidate holds at least OVERHEAD bytes");
    let frame = Frame {
        direction: Direction::from_header(body[0]).expect("candidate starts with a header byte"),
        command: Command::from(body[1]),
        register: body[2],
        payload: &body[PREFIX..],
    };
    let expected = checksum(frame.register, frame.payload);

    if expected == actual {
        Ok(frame)
    } else {
        Err(DecodeError::Checksum {
            register: frame.register,
            expected,
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode;

    /// An owned copy of a decoded frame: direction, command, register, payload.
    type Owned = (Direction, Command, u8, Vec<u8>);

    /// Feeds `chunks` to a fresh decoder and collects everything the sink receives.
    fn decode(chunks: &[&[u8]]) -> Vec<Result<Owned, DecodeError>> {
        let mut decoder = Decoder::new();
        let mut seen = Vec::new();

        for chunk in chunks {
            decoder.push(chunk, |result| {
                seen.push(result.map(|f| (f.direction, f.command, f.register, f.payload.to_vec())));
            });
        }

        seen
    }

    /// Builds a device-to-host data frame for `register` with `payload`.
    fn device_frame(register: u8, payload: &[u8]) -> Vec<u8> {
        let frame = Frame {
            direction: Direction::DeviceToHost,
            command: Command::Get,
            register,
            payload,
        };
        let mut out = vec![0u8; frame.encoded_len()];
        frame.encode(&mut out).expect("frame fits");

        out
    }

    /// The owned form of a frame built by [`device_frame`].
    #[expect(
        clippy::unnecessary_wraps,
        reason = "call sites compare against the sink's results"
    )]
    fn device_owned(register: u8, payload: &[u8]) -> Result<Owned, DecodeError> {
        Ok((
            Direction::DeviceToHost,
            Command::Get,
            register,
            payload.to_vec(),
        ))
    }

    /// Host frames decode too, which the sniffer relies on.
    #[test]
    fn decodes_documented_session_frames() {
        let seen = decode(&[&[0xF1, 0xC1, 0x00, 0x01, 0x01, 0x02]]);

        assert_eq!(
            seen,
            [Ok((
                Direction::HostToDevice,
                Command::Session,
                0x00,
                vec![0x01]
            ))]
        );
    }

    /// Everything the encoder writes decodes to the same frame.
    #[test]
    fn round_trips_encoder_output() {
        let mut out = [0u8; 16];
        let len = encode::set_f32(crate::Register::SetVoltage, 3.3, &mut out).expect("fits");
        let seen = decode(&[&out[..len]]);

        assert_eq!(
            seen,
            [Ok((
                Direction::HostToDevice,
                Command::Set,
                0xC1,
                3.3f32.to_le_bytes().to_vec()
            ))]
        );
    }

    /// A frame split at any byte boundary decodes once, after the last byte.
    #[test]
    fn reassembles_fragmented_frames() {
        let bytes = device_frame(0xC3, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);

        for split in 0..=bytes.len() {
            let (head, tail) = bytes.split_at(split);
            let seen = decode(&[head, tail]);

            assert_eq!(seen, [device_owned(0xC3, &bytes[4..16])], "split {split}");
        }
    }

    /// A frame fed one byte at a time decodes once.
    #[test]
    fn reassembles_single_bytes() {
        let bytes = device_frame(0xC0, &12.0f32.to_le_bytes());
        let chunks: Vec<&[u8]> = bytes.chunks(1).collect();

        assert_eq!(decode(&chunks), [device_owned(0xC0, &bytes[4..8])]);
    }

    /// Several frames in one read all come out, in order.
    #[test]
    fn decodes_several_frames_per_push() {
        let mut bytes = device_frame(0xC0, &[1, 2, 3, 4]);
        bytes.extend(device_frame(0xDB, &[1]));
        bytes.extend(device_frame(0xC4, &[5, 6, 7, 8]));

        assert_eq!(
            decode(&[&bytes]),
            [
                device_owned(0xC0, &[1, 2, 3, 4]),
                device_owned(0xDB, &[1]),
                device_owned(0xC4, &[5, 6, 7, 8]),
            ]
        );
    }

    /// Bytes before the first header are reported once and skipped.
    #[test]
    fn skips_leading_garbage() {
        let mut bytes = vec![0x00, 0x12, 0x34];
        bytes.extend(device_frame(0xDB, &[0]));

        assert_eq!(
            decode(&[&bytes]),
            [
                Err(DecodeError::Garbage { skipped: 3 }),
                device_owned(0xDB, &[0])
            ]
        );
    }

    /// A stream without any header is dropped completely.
    #[test]
    fn drops_headerless_stream() {
        let seen = decode(&[&[0x01; 600]]);
        let skipped: usize = seen
            .iter()
            .map(|result| match result {
                Err(DecodeError::Garbage { skipped }) => *skipped,
                other => panic!("unexpected {other:?}"),
            })
            .sum();

        assert_eq!(skipped, 600);
    }

    /// A corrupted frame is reported and the following frame still decodes.
    #[test]
    fn reports_bad_checksum_and_recovers() {
        let mut bytes = device_frame(0xDB, &[1]);
        bytes[5] ^= 0xFF;
        bytes.extend(device_frame(0xDD, &[1]));
        let seen = decode(&[&bytes]);

        assert_eq!(
            seen.first(),
            Some(&Err(DecodeError::Checksum {
                register: 0xDB,
                expected: 0xDD,
                actual: 0x22
            }))
        );
        assert_eq!(seen.last(), Some(&device_owned(0xDD, &[1])));
    }

    /// Header bytes inside a payload do not split a valid frame.
    #[test]
    fn header_bytes_inside_payload_are_data() {
        let payload = [0xF0, 0xF1, 0xF0, 0xF1];
        let bytes = device_frame(0xC1, &payload);
        let chunks: Vec<&[u8]> = bytes.chunks(1).collect();

        assert_eq!(decode(&chunks), [device_owned(0xC1, &payload)]);
    }

    /// After a corrupted frame whose payload holds header bytes, decoding resumes once
    /// enough bytes have arrived to reject the false candidates.
    #[test]
    fn resyncs_past_false_headers() {
        let mut bytes = device_frame(0xC1, &[0xF0, 0xF1, 0x00, 0x40]);
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;

        for _ in 0..40 {
            bytes.extend(device_frame(0xC4, &25.0f32.to_le_bytes()));
        }

        let seen = decode(&[&bytes]);
        let good = seen.iter().filter(|result| result.is_ok()).count();

        assert!(good >= 20, "only {good} frames recovered");
        assert_eq!(
            seen.last(),
            Some(&device_owned(0xC4, &25.0f32.to_le_bytes()))
        );
    }

    /// Unknown commands and registers pass through untouched.
    #[test]
    fn passes_unknown_command_and_register() {
        let frame = Frame {
            direction: Direction::DeviceToHost,
            command: Command::Unknown(0x77),
            register: 0x42,
            payload: &[9, 9],
        };
        let mut out = [0u8; 16];
        let len = frame.encode(&mut out).expect("fits");

        assert_eq!(
            decode(&[&out[..len]]),
            [Ok((
                Direction::DeviceToHost,
                Command::Unknown(0x77),
                0x42,
                vec![9, 9]
            ))]
        );
    }

    /// The shortest and the longest possible frames both decode.
    #[test]
    fn decodes_empty_and_maximum_payloads() {
        let longest: Vec<u8> = (0..=254).collect();
        let mut bytes = device_frame(0xE1, &[]);
        bytes.extend(device_frame(0xFF, &longest));
        bytes.extend(device_frame(0xE1, &[]));

        assert_eq!(bytes.len(), 5 + MAX_FRAME + 5);
        assert_eq!(
            decode(&[&bytes]),
            [
                device_owned(0xE1, &[]),
                device_owned(0xFF, &longest),
                device_owned(0xE1, &[]),
            ]
        );
    }

    /// A reset drops the partial frame, so its remainder counts as garbage.
    #[test]
    fn reset_discards_partial_frame() {
        let bytes = device_frame(0xDB, &[1]);
        let mut decoder = Decoder::new();
        let mut frames = 0;
        decoder.push(&bytes[..3], |_| frames += 1);
        decoder.reset();
        decoder.push(&bytes[3..], |result| {
            assert!(matches!(result, Err(DecodeError::Garbage { .. })));
        });

        assert_eq!(frames, 0);
    }
}
