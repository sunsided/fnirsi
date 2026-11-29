---
title: Rust code
applyTo: "**/*.rs"
summary: House style: docs on every item, no mod.rs, no separators, blank lines, helper extraction, pedantic clippy, no unsafe, no_std protocol crate.
---

# Rust code

- Every module (`//!`), type, field, variant, function, constant and macro has a doc
  comment, private and `pub(crate)` items included. Docs state intent, invariants, units
  (volts, amperes, watts, °C, milliseconds) and error or panic conditions (`# Errors`,
  `# Panics`). They do not restate the name.
- No `mod.rs`: modules with children are `foo.rs` plus `foo/`. Integration tests live under
  `tests/it/`.
- No separator comments (`// -----`, `// =====`). If a file needs sections, split it into
  submodules.
- Leave a blank line after the closing `}` of a block statement when another statement
  follows, and between logical phases of a function.
- One level of abstraction per function. Loops such as the hub workers and the TUI event loop
  are short drivers that call documented step functions. If a block needs a "what" comment,
  extract it into a function named after that comment.
- `clippy::pedantic` clean. Suppression only with a scoped
  `#[expect(lint, reason = "...")]`. Never `#[allow]`, and never crate-level suppression.
- No `unsafe`: every crate root has `#![forbid(unsafe_code)]`.
- `fnirsi-protocol` stays `no_std` without `alloc`: no `Vec`, `String`, `Box` or `std::`
  paths outside `#[cfg(test)]`. The `no_std build` CI job builds it for
  `thumbv7em-none-eabihf`.
- Parsers of device data (`Decoder`, `Snapshot::parse`, `Measurements::parse`) never panic
  on any input. A change to them keeps the fuzz targets in `fuzz/` building, and a crash
  found by fuzzing becomes a regression test in the crate.
- The safety checks in `policy.rs` keep their Kani proofs (`#[cfg(kani)] mod proofs`)
  passing, and a new check that compares floats gets one: NaN must refuse, never allow.
- A change leaves no surviving mutant on its lines (CI `mutants`). Kill a survivor with a
  test; exclude it in `.cargo/mutants.toml` only if it is equivalent or unobservable, and
  say why next to the pattern.
- Mermaid diagrams in doc comments must match the code they describe. Update them when the
  structure changes.
