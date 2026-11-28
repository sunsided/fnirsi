# fnirsi

Rust control software for FNIRSI programmable bench power supplies that speak the
IPS3608 / DPS-150 serial protocol over USB.

| Package | What it is |
|---|---|
| [`fnirsi-protocol`](crates/fnirsi-protocol) | `no_std`, allocation-free wire format: frames, streaming decoder, registers, snapshot layout |
| [`fnirsi-psu`](crates/fnirsi-psu) | Device API: serial transport, detection, checked writes with read-back, simulator |
| [`fnirsi`](fnirsi) | One binary with a command line, a terminal UI and an MCP server |

FNIRSI devices of other families (for example the FNB USB testers) use different
protocols and are not covered.

## Support status

| | IPS3608 (hardware V1.1, firmware V1.3) | DPS-150 / DPS-150P |
|---|---|---|
| Frame format, checksum, session | verified on hardware | from third-party documentation |
| Identity and 139-byte snapshot | verified on hardware | from third-party documentation |
| Setpoints, output on/off | verified on hardware, no load | not verified |
| Protection thresholds, presets, brightness | verified on hardware | not verified |
| Behaviour under load, protection trips | not verified | not verified |

The protocol facts come from the hardware-verified notes of
[mmgalushka/dps150](https://github.com/mmgalushka/dps150) (DPS-150, firmware V1.2) and
[brandonjank/ips3608-control](https://github.com/brandonjank/ips3608-control) (IPS3608,
hardware V1.1, firmware V1.3). No code was taken from either. The IPS3608 column was then
checked against a real unit; a recording of it is a test fixture in
`crates/fnirsi-psu/tests/fixtures`. DPS-150 support is tested against a simulator only.

Observed on the IPS3608:

- It pushes measurements and temperature about twice per second while a session is open.
- Some single-register reads disagree with the snapshot (brightness reads 100 instead of
  14, the voltage ceiling 46 V instead of 36 V). The device API therefore reads state
  from the snapshot only.
- It ships with an over-power threshold of 295.2 W but reports an upper bound of 288 W.

## Usage

```text
fnirsi devices                          list candidate serial ports
fnirsi info                             model, versions, limits
fnirsi status [--json]                  setpoints, measurements, protection
fnirsi set --voltage 3.3 --current 0.2  change setpoints
fnirsi output on|off                    switch the output
fnirsi protect --ocp 0.5                change protection thresholds
fnirsi preset list | set 1 -v 5 -c 1    presets M1..M6
fnirsi brightness 10                    display brightness
fnirsi watch [--interval 0.5] [--json]  measurements until Ctrl-C
fnirsi sniff [--record FILE]            log raw frames (reads only)
fnirsi tui                              terminal UI
fnirsi mcp [--allow-output-on]          MCP server on stdio
```

The port is detected if exactly one candidate is attached. Otherwise pass `--port` or
set `FNIRSI_PORT`. `--port sim` uses a built-in simulated IPS3608.

`--json` prints one JSON object on stdout (one per line for `watch`). Diagnostics go to
stderr.

### Linux: access to the serial port

The device enumerates as `/dev/ttyACM*`, which belongs to root and the `dialout` group.
Without access every command fails with `Permission denied`. Install a udev rule once,
in a terminal, to give the logged-in user access:

```sh
echo 'SUBSYSTEM=="tty", ATTRS{idVendor}=="2e3c", ATTRS{idProduct}=="5740", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/70-fnirsi.rules
sudo udevadm control --reload
sudo udevadm trigger
```

Alternatively add yourself to the group with `sudo usermod -aG dialout "$USER"` and log
in again. The USB ids are those of the microcontroller's generic serial stack, so the
rule also matches other devices built on it.

## Safety

- While a command runs, the remote session locks the device's front panel. The session
  is closed on exit, including Ctrl-C and SIGTERM. If the program is killed hard, the
  panel stays locked until the next `fnirsi` command finishes or USB is unplugged.
- Connecting and disconnecting never change the output state. An output that is on
  stays on.
- Every write is checked first and read back afterwards. Values are refused, never
  clamped.
- `--max-voltage`, `--max-current` and `--max-power` add operator limits on top of the
  device limits.
- `output off` is never refused.
- `output on` is refused while a protection has tripped. Clear the trip on the device.
- An unrecognised model is read only.
- There is no raw register write, and the firmware and baud commands are never sent.

### MCP

`fnirsi mcp` serves the tools `psu_get_info`, `psu_get_state`, `psu_set_voltage`,
`psu_set_current`, `psu_set_output`, `psu_set_protection` and `psu_watch`. Its limits
are fixed at start and default to 5.5 V, 0.5 A and 2.5 W. The client can switch the
output on only if the server was started with `--allow-output-on`.

```json
{ "mcpServers": { "psu": { "command": "fnirsi", "args": ["mcp", "--max-voltage", "5.5"] } } }
```

## Development

```text
cargo nextest run --workspace
cargo clippy --workspace --all-targets -- -D warnings
FNIRSI_PORT=/dev/ttyACM0 cargo test -p fnirsi-psu --test hardware -- --ignored
```

The hardware test is ignored by default. It never switches the output on and restores
the setpoints it changes.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
