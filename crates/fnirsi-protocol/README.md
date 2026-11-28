# fnirsi-protocol

[![crates.io](https://img.shields.io/crates/v/fnirsi-protocol.svg)](https://crates.io/crates/fnirsi-protocol)
[![docs.rs](https://img.shields.io/docsrs/fnirsi-protocol)](https://docs.rs/fnirsi-protocol)
[![CI](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml/badge.svg)](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sunsided/fnirsi/graph/badge.svg)](https://codecov.io/gh/sunsided/fnirsi)
[![MSRV](https://img.shields.io/crates/msrv/fnirsi-protocol)](https://crates.io/crates/fnirsi-protocol)
[![License](https://img.shields.io/crates/l/fnirsi-protocol)](https://github.com/sunsided/fnirsi#license)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

`no_std`, allocation-free wire format of the serial protocol spoken by FNIRSI IPS3608
and DPS-150 programmable power supplies: frames with checksum, a streaming decoder that
resynchronises after garbage, the register map, and the layout of the 139-byte state
snapshot.

This crate does no I/O. For a device API with serial transport, safety checks and a
simulator see [`fnirsi-psu`](https://crates.io/crates/fnirsi-psu); for a command line,
terminal UI and MCP server see [`fnirsi`](https://crates.io/crates/fnirsi).

```rust
use fnirsi_protocol::{Decoder, Register, encode};

// Ask for the measured voltage, current and power.
let mut request = [0u8; fnirsi_protocol::MAX_FRAME];
let len = encode::get(Register::Measurements, &mut request).expect("buffer is large enough");
assert_eq!(&request[..len], [0xF1, 0xA1, 0xC3, 0x01, 0x00, 0xC4]);

// Feed received bytes in any chunking; complete frames come out.
let mut decoder = Decoder::new();
decoder.push(&[0xF0, 0xA1, 0xDB, 0x01, 0x01, 0xDD], |frame| {
    let frame = frame.expect("valid frame");
    assert_eq!(frame.register, u8::from(Register::Output));
    assert_eq!(frame.payload, [1]);
});
```

Unofficial: not affiliated with or endorsed by FNIRSI. The software comes without
warranty; see the [disclaimer](https://github.com/sunsided/fnirsi#disclaimer).

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/sunsided/fnirsi/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/sunsided/fnirsi/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
