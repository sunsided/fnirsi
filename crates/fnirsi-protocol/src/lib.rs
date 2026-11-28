//! Wire format of the FNIRSI programmable power supply serial protocol.
//!
//! This crate covers the USB CDC protocol spoken by the IPS3608 and the DPS-150 family. It
//! does not cover other FNIRSI devices, which use different transports and framings.
//!
//! The crate is `no_std`, allocation free and does no I/O. It turns bytes into [`Frame`]s
//! with a streaming [`Decoder`], turns requests into bytes with the functions in
//! [`encode`], and gives names and payload layouts to the known registers.
//!
//! # Frame layout
//!
//! ```text
//! +0  header     F1 host -> device, F0 device -> host
//! +1  command    A1 get, B1 set, C1 session, B0 baud, C0 firmware
//! +2  register   parameter id
//! +3  length     payload length, 0..=255
//! +4  payload
//! +n  checksum   (register + length + sum(payload)) & 0xFF
//! ```
//!
//! # Examples
//!
//! ```
//! use fnirsi_protocol::{Command, Decoder, Register, encode};
//!
//! let mut request = [0u8; 8];
//! let len = encode::get(Register::Model, &mut request)?;
//! assert_eq!(&request[..len], [0xF1, 0xA1, 0xDE, 0x01, 0x00, 0xDF]);
//!
//! // The reply may arrive in pieces and between telemetry frames.
//! let mut decoder = Decoder::new();
//! let mut model = None;
//! for chunk in [&[0xF0, 0xA1, 0xDE][..], &[0x03, b'I', b'P', b'S', 0xCD][..]] {
//!     decoder.push(chunk, |frame| {
//!         let frame = frame.expect("valid frame");
//!         assert_eq!(frame.command, Command::Get);
//!         model = core::str::from_utf8(frame.payload).ok().map(str::len);
//!     });
//! }
//! assert_eq!(model, Some(3));
//! # Ok::<(), fnirsi_protocol::EncodeError>(())
//! ```
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod decoder;
pub mod encode;
pub mod frame;
pub mod register;
pub mod snapshot;
pub mod value;

pub use decoder::{DecodeError, Decoder};
pub use encode::EncodeError;
pub use frame::{Command, Direction, Frame, MAX_FRAME, MAX_PAYLOAD};
pub use register::{Register, UnknownRegister};
pub use snapshot::Snapshot;
pub use value::{Measurements, Mode, PayloadError, Preset, ProtectionLimits, ProtectionState};

/// Compiles the examples of the crate's README as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
