//! Fuzzes the streaming decoder with arbitrary bytes in arbitrary chunking.
//!
//! The first input byte picks the chunk size, the rest is the stream. Checked invariants:
//!
//! - decoding never panics;
//! - every emitted frame is consistent: its payload fits a frame and re-encoding it yields
//!   bytes that decode back to the same frame;
//! - the frames do not depend on how the stream was split into reads.
#![no_main]

use fnirsi_protocol::{Decoder, Direction, Frame, MAX_FRAME, MAX_PAYLOAD};
use libfuzzer_sys::fuzz_target;

/// An owned copy of a decoded frame, so it outlives the decoder call that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owned {
    /// Who sent the frame.
    direction: Direction,
    /// Raw command byte.
    command: u8,
    /// Raw register id.
    register: u8,
    /// The payload.
    payload: Vec<u8>,
}

impl Owned {
    /// Copies a borrowed frame.
    fn new(frame: &Frame<'_>) -> Self {
        Self {
            direction: frame.direction,
            command: frame.command.into(),
            register: frame.register,
            payload: frame.payload.to_vec(),
        }
    }

    /// Borrows the copy as a frame again.
    fn frame(&self) -> Frame<'_> {
        Frame {
            direction: self.direction,
            command: self.command.into(),
            register: self.register,
            payload: &self.payload,
        }
    }
}

/// Decodes `stream` in chunks of `chunk` bytes and returns the frames, in order.
fn decode(stream: &[u8], chunk: usize) -> Vec<Owned> {
    let mut decoder = Decoder::new();
    let mut frames = Vec::new();

    for piece in stream.chunks(chunk) {
        decoder.push(piece, |result| {
            if let Ok(frame) = result {
                frames.push(Owned::new(&frame));
            }
        });
    }

    frames
}

/// Checks that a decoded frame encodes back to bytes that decode to the same frame.
fn assert_round_trip(frame: &Owned) {
    assert!(frame.payload.len() <= MAX_PAYLOAD);

    let mut bytes = [0u8; MAX_FRAME];
    let len = frame
        .frame()
        .encode(&mut bytes)
        .expect("a decoded frame encodes");

    assert_eq!(decode(&bytes[..len], len), std::slice::from_ref(frame));
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, stream)) = data.split_first() else {
        return;
    };
    let chunk = usize::from(first).max(1);
    let whole = decode(stream, stream.len().max(1));

    assert_eq!(
        decode(stream, chunk),
        whole,
        "frames depend on the read size"
    );

    for frame in &whole {
        assert_round_trip(frame);
    }
});
