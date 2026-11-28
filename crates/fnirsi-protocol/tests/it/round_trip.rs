//! Property: encoding frames and decoding the bytes returns the same frames.

use fnirsi_protocol::{Command, DecodeError, Decoder, Direction, Frame, MAX_PAYLOAD};
use proptest::collection::vec;
use proptest::prelude::*;

/// A frame with an owned payload, as the strategies generate it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owned {
    /// Who sends the frame.
    direction: Direction,
    /// Raw command byte; unknown commands pass through the decoder too.
    command: u8,
    /// Raw register id; unknown registers pass through too.
    register: u8,
    /// The payload, at most [`MAX_PAYLOAD`] bytes.
    payload: Vec<u8>,
}

impl Owned {
    /// Borrows the frame.
    fn frame(&self) -> Frame<'_> {
        Frame {
            direction: self.direction,
            command: Command::from(self.command),
            register: self.register,
            payload: &self.payload,
        }
    }
}

/// Generates any frame the protocol can carry.
fn frame() -> impl Strategy<Value = Owned> {
    (
        prop_oneof![Just(Direction::HostToDevice), Just(Direction::DeviceToHost)],
        any::<u8>(),
        any::<u8>(),
        vec(any::<u8>(), 0..=MAX_PAYLOAD),
    )
        .prop_map(|(direction, command, register, payload)| Owned {
            direction,
            command,
            register,
            payload,
        })
}

/// Encodes `frames` back to back into one byte stream.
fn encode_all(frames: &[Owned]) -> Vec<u8> {
    let mut stream = Vec::new();

    for owned in frames {
        let frame = owned.frame();
        let mut bytes = vec![0; frame.encoded_len()];
        frame.encode(&mut bytes).expect("payload fits a frame");
        stream.extend_from_slice(&bytes);
    }

    stream
}

/// Decodes `stream` in reads of the given sizes, cycling through them.
fn decode(stream: &[u8], reads: &[usize]) -> (Vec<Owned>, Vec<DecodeError>) {
    let mut decoder = Decoder::new();
    let mut frames = Vec::new();
    let mut errors = Vec::new();
    let mut rest = stream;

    for &size in reads.iter().cycle() {
        if rest.is_empty() {
            break;
        }

        let (read, tail) = rest.split_at(size.min(rest.len()));
        rest = tail;
        decoder.push(read, |result| match result {
            Ok(frame) => frames.push(Owned {
                direction: frame.direction,
                command: frame.command.into(),
                register: frame.register,
                payload: frame.payload.to_vec(),
            }),
            Err(error) => errors.push(error),
        });
    }

    (frames, errors)
}

proptest! {
    /// A clean stream of frames decodes to exactly those frames, without any problem
    /// reported, however the stream is split into reads.
    ///
    /// Only clean streams: after line noise the decoder may need up to a frame's length to
    /// resynchronise, which the fuzz target covers instead.
    #[test]
    fn frames_survive_encoding_and_decoding(
        frames in vec(frame(), 1..5),
        reads in vec(1usize..300, 1..8),
    ) {
        let (decoded, errors) = decode(&encode_all(&frames), &reads);

        prop_assert_eq!(errors, []);
        prop_assert_eq!(decoded, frames);
    }
}
