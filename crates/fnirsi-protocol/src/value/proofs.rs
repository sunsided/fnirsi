//! Bounded proofs of the payload readers, checked by `cargo kani` (`task kani`).

use super::*;
use crate::Snapshot;

/// A float payload parses exactly when it holds at least 4 bytes, and never panics.
#[kani::proof]
fn parse_f32_accepts_exactly_long_enough_payloads() {
    let bytes: [u8; 5] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());

    assert_eq!(parse_f32(&bytes[..len]).is_ok(), len >= 4);
}

/// A snapshot payload parses exactly when it holds [`Snapshot::LEN`] bytes or more,
/// and a short one never panics.
#[kani::proof]
#[kani::solver(cadical)]
fn snapshot_parse_accepts_exactly_long_enough_payloads() {
    let bytes: [u8; Snapshot::LEN + 1] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());

    assert_eq!(Snapshot::parse(&bytes[..len]).is_ok(), len >= Snapshot::LEN);
}
