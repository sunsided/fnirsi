# fnirsi-psu

[![crates.io](https://img.shields.io/crates/v/fnirsi-psu.svg)](https://crates.io/crates/fnirsi-psu)
[![docs.rs](https://img.shields.io/docsrs/fnirsi-psu)](https://docs.rs/fnirsi-psu)
[![CI](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml/badge.svg)](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sunsided/fnirsi/graph/badge.svg)](https://codecov.io/gh/sunsided/fnirsi)
[![MSRV](https://img.shields.io/crates/msrv/fnirsi-psu)](https://crates.io/crates/fnirsi-psu)
[![License](https://img.shields.io/crates/l/fnirsi-psu)](https://github.com/sunsided/fnirsi#license)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

Device API for FNIRSI IPS3608 and DPS-150 programmable power supplies over USB serial.

- Connects, identifies the model and reads the complete state.
- Every write is checked against the device limits and an operator policy first, and
  confirmed by reading back afterwards. Values are refused, never clamped.
- Switching the output off is never refused; `emergency::all_off` does it for several
  devices at once.
- An unrecognised model is read only. There is no raw register write.
- A built-in simulator stands in for the hardware in tests.

```rust
use fnirsi_psu::sim::Simulator;
use fnirsi_psu::{Config, Psu};

fn main() -> Result<(), fnirsi_psu::Error> {
    // With hardware: fnirsi_psu::serial::SerialTransport::open("/dev/ttyACM0")
    let mut psu = Psu::connect(Simulator::default(), Config::default())?;

    psu.set_setpoints(Some(3.3), Some(0.2))?;
    psu.set_output(true)?;
    assert!(psu.state()?.output);

    psu.set_output(false)
}
```

The wire format lives in [`fnirsi-protocol`](https://crates.io/crates/fnirsi-protocol);
a command line, terminal UI and MCP server in [`fnirsi`](https://crates.io/crates/fnirsi).

Unofficial: not affiliated with or endorsed by FNIRSI. The software comes without
warranty; see the [disclaimer](https://github.com/sunsided/fnirsi#disclaimer).

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/sunsided/fnirsi/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/sunsided/fnirsi/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
