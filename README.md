# fnirsi

[![crates.io](https://img.shields.io/crates/v/fnirsi.svg)](https://crates.io/crates/fnirsi)
[![CI](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml/badge.svg)](https://github.com/sunsided/fnirsi/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sunsided/fnirsi/graph/badge.svg)](https://codecov.io/gh/sunsided/fnirsi)
[![MSRV](https://img.shields.io/crates/msrv/fnirsi)](https://crates.io/crates/fnirsi)
[![License](https://img.shields.io/crates/l/fnirsi)](https://github.com/sunsided/fnirsi#license)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

Rust control software for FNIRSI programmable bench power supplies that speak the
IPS3608 / DPS-150 serial protocol over USB.

Unofficial: not affiliated with or endorsed by FNIRSI. See [Disclaimer](#disclaimer).

![The fnirsi terminal UI with two simulated supplies, one output on](https://raw.githubusercontent.com/sunsided/fnirsi/main/docs/tui.png)

| Package | Version | What it is |
|---|---|---|
| [`fnirsi-protocol`](https://github.com/sunsided/fnirsi/tree/main/crates/fnirsi-protocol) | [![crates.io](https://img.shields.io/crates/v/fnirsi-protocol.svg)](https://crates.io/crates/fnirsi-protocol) | `no_std`, allocation-free wire format: frames, streaming decoder, registers, snapshot layout |
| [`fnirsi-psu`](https://github.com/sunsided/fnirsi/tree/main/crates/fnirsi-psu) | [![crates.io](https://img.shields.io/crates/v/fnirsi-psu.svg)](https://crates.io/crates/fnirsi-psu) | Device API: serial transport, detection, checked writes with read-back, simulator |
| [`fnirsi`](https://github.com/sunsided/fnirsi/tree/main/fnirsi) | [![crates.io](https://img.shields.io/crates/v/fnirsi.svg)](https://crates.io/crates/fnirsi) | One binary with a command line, a terminal UI and an MCP server |

Other FNIRSI devices are welcome. A supply that speaks this protocol needs a model entry
and its quirks; other device families (for example the FNB USB testers) use different
protocols and would get a crate and a subcommand of their own. See
[Adding a device](https://github.com/sunsided/fnirsi/blob/main/CONTRIBUTING.md#adding-a-device).

<!-- START doctoc generated TOC please keep comment here to allow auto update -->
<!-- DON'T EDIT THIS SECTION, INSTEAD RE-RUN doctoc TO UPDATE -->

- [Support status](#support-status)
- [Usage](#usage)
  - [Selecting devices](#selecting-devices)
  - [Workbench file](#workbench-file)
  - [Terminal UI](#terminal-ui)
  - [Linux: access to the serial port](#linux-access-to-the-serial-port)
- [Safety](#safety)
  - [MCP](#mcp)
- [Development](#development)
- [Disclaimer](#disclaimer)
- [License](#license)

<!-- END doctoc -->

## Support status

| | IPS3608 (hardware V1.1, firmware V1.3) | DPS-150 / DPS-150P |
|---|---|---|
| Frame format, checksum, session | verified on hardware | verified on a DPS-150P (hardware V1.0, firmware V1.6) |
| Identity and 139-byte snapshot | verified on hardware | verified on a DPS-150P |
| Setpoints, output on/off | verified on hardware, no load | verified on a DPS-150P, no load and 10 Ω |
| Brightness, volume | verified on hardware | verified on a DPS-150P |
| Protection thresholds, presets | verified on hardware | verified on a DPS-150P |
| Protection trips without load (OVP, OTP), clearing | verified on hardware | not verified |
| Behaviour under load (OCP, OPP, CC), clearing | verified with 10 Ω on firmware V1.9, 1.1 W | verified on a DPS-150P with 10 Ω, up to 2.5 W |
| Capacity and energy counters | verified with 10 Ω on firmware V1.9 | not verified |

On firmware V1.9 the same unit was checked with reads, a full register dump and the
hardware test (`tests/hardware.rs`); it behaves like V1.3 there.

The protocol facts come from the hardware-verified notes of
[mmgalushka/dps150](https://github.com/mmgalushka/dps150) (DPS-150, firmware V1.2) and
[brandonjank/ips3608-control](https://github.com/brandonjank/ips3608-control) (IPS3608,
hardware V1.1, firmware V1.3). No code was taken from either. The IPS3608 column was then
checked against a real unit; a recording of it is a test fixture in
`crates/fnirsi-psu/tests/fixtures`. A DPS-150P has been read and its brightness and volume
written; everything else on the DPS-150 line is tested against a simulator only.

Observed on the IPS3608:

- It pushes measurements and temperature about twice per second while a session is open.
- Brightness and volume are stored as percentages: writing level 10 stores 71 % and the
  snapshot reports level 9. Only levels 7 and 14 round-trip exactly; the tools expect it.
- Single-register reads disagree with the snapshot. They return percentages, the measured
  input minus 0.2 V instead of the 36 V ceiling, and the protection thresholds of the
  wrong preset, an off-by-one in the firmware. The device API therefore reads state from
  the snapshot only.
- The snapshot's input voltage is a constant 48.0 V, not a measurement. The tools read the
  measured input separately and show that instead (about 45 to 46 V on the tested unit).
- OVP and OTP trips latch: waiting, switching off or restoring the threshold does not
  clear them. OTP trips even with the output off. LVP is not enforced by firmware V1.3:
  its threshold is stored and reported, but never compared; `fnirsi psu protect --lvp` says so.
- Each of the six presets (M1 to M6) has its own protection thresholds. The snapshot shows
  those of the active preset, `fnirsi psu protect` changes only those, and which preset is
  active is not reported. Storing a preset (`fnirsi psu preset set`) makes that preset the
  active one for protection, so the tools refuse it while the output is on.
- The fan switches on at 35 °C and off below 30 °C, at full speed.
- The display style (light or dark) cannot be read or set over serial.
- It ships with an over-power threshold of 295.2 W but reports an upper bound of 288 W.
- Under load (firmware V1.9, 10 Ω at 3.3 V): CV holds 3.300 V / 0.329 A, and a 0.1 A limit
  gives CC at 0.100 A / 0.985 V. A multimeter at the resistor read 3.277 V, 23 mV below
  the reported 3.300 V, about what 70 mΩ of leads and banana plugs drop at 0.33 A.
- OCP and OPP trips switch the output off and latch as states 2 and 3. Switching the
  output on releases them within about 100 ms, so `fnirsi psu clear` works.
- The capacity (Ah) and energy (Wh) counters run only while the output is on and energy
  metering is switched on at the panel (`0xD8` = 1); they keep their value afterwards.
  59 s at 0.329 A / 1.087 W counted 5.41 mAh and 17.80 mWh.

Observed on the DPS-150P (hardware V1.0, firmware V1.6):

- Brightness and volume are stored as levels: all 16 values (0 to 15) read back exactly as
  written.
- Single reads of the protection thresholds (`0xD1`–`0xD4`) agree with the snapshot. This
  does not prove the IPS3608's off-by-one absent: the thresholds may be global rather than
  kept per preset. The device API reads the snapshot either way.
- The measured current arrives with sub-milliampere digits. The terminal UI shows it in
  µA and mA on the DPS-150P; on the other models those digits are noise and it shows
  amperes to 1 mA.
- A request right after the session open is answered: the 500 ms settle is not needed on
  this firmware. DTR and RTS make no difference.
- Into 10 Ω it holds 3.00 V / 0.297 A in CV, and 1.98 V / 0.197 A in CC at a 0.2 A limit.
  OCP and OPP trips switch the output off and latch as states 2 and 3.
- Switching the output on releases a latched trip only after 60 to 360 ms. Switched off
  sooner, the trip stays latched, and writing setpoints back then turns state 2 into 10,
  which only the panel's output key cleared. `fnirsi psu clear` therefore keeps the output
  on at 0 V / 0 A until the trip reads released, at most 1.5 s.

The firmware analysis behind several of these points is in
[`docs/ips3608-firmware.md`](https://github.com/sunsided/fnirsi/blob/main/docs/ips3608-firmware.md).

## Usage

```text
fnirsi devices                              list candidate serial ports
fnirsi psu info                             model, versions, limits
fnirsi psu status [--json]                  setpoints, measurements, protection
fnirsi psu set --voltage 3.3 --current 0.2  change setpoints
fnirsi psu output on|off                    switch the output
fnirsi psu protect --ocp 0.5                change protection thresholds
fnirsi psu preset list | set 1 -v 5 -c 1    presets M1..M6
fnirsi psu brightness 10                    display brightness
fnirsi psu volume 4                         beeper volume (0 is silent)
fnirsi psu clear                            clear a tripped protection (pulses the output at 0 V)
fnirsi psu watch [--interval 0.5] [--json]  measurements until Ctrl-C
fnirsi psu sniff [--record FILE]            log raw frames (reads only)
fnirsi psu off                              switch every selected output off
fnirsi bench check | apply                  check or apply a workbench file
fnirsi tui [--mcp 127.0.0.1:8808]           terminal UI for all selected devices
fnirsi mcp [--listen 127.0.0.1:8808]        MCP server on stdio or HTTP
fnirsi completions bash                     shell completion script (bash, zsh, fish, ...)
```

### Selecting devices

| Option | Selects |
| --- | --- |
| none | the attached candidate; `tui`, `mcp` and `psu off` take all of them |
| `--port /dev/ttyACM0` (`FNIRSI_PORT`) | the device on that port; `sim` is a simulated IPS3608 |
| `--serial 0123456789AB` | the device with that USB serial number, on whatever port |
| `--bench FILE` (`FNIRSI_BENCH`) | the devices of a workbench file |
| `--bench FILE --device NAME` | one device of the file |

An option on the command line wins over the environment variables, and `FNIRSI_BENCH`
over `FNIRSI_PORT`.

`fnirsi devices` prints port and serial number of every candidate. A command for one
device (`psu status`, `psu set`, ...) refuses to guess between several.

A serial number is matched exactly. A pinned device that is not attached is an error;
no other device is taken in its place. Two ports that report the same serial number
are refused. The serial number is the one of the USB interface: the register protocol
has no serial number of its own (all 256 register ids were probed on an IPS3608). It
stayed the same across sessions, a move to another USB port and a power cycle on the
one unit tested; that identical units report
different serial numbers is expected of the USB controller but not yet verified with
two units.

### Workbench file

A workbench file names the supplies of a bench in [NOVA](https://crates.io/crates/novafile)
text and pins each to a USB serial number, a device address, or both. It is checked
against
[`fnirsi/schema/workbench.novs`](https://github.com/sunsided/fnirsi/blob/main/fnirsi/schema/workbench.novs), which is built into the
binary. See [`fnirsi/examples/workbench.nova`](https://github.com/sunsided/fnirsi/blob/main/fnirsi/examples/workbench.nova).

```text
@schema fnirsi-workbench@1.0.0

devices:
  - name: logic
    serial: "0123456789AB"      # quote it: digits alone would be a number
    address: 1                  # optional with a serial; checked after connecting
    model: IPS3608              # optional; another model is refused before any write
    limits:                     # optional operator limits
      max_voltage: 5.5
      max_current: 1.0
    setpoints:                  # optional; written by `bench apply`
      voltage: 3.3
      current: 0.2
  - name: motor
    address: 2                  # pinned by the front-panel device address only
  - name: usb
    serial: "0123456789CD"
    model: DPS-150P
    limits:
      max_voltage: 5.25
      max_current: 2.0
```

Each entry needs a `serial`, an `address` (System settings, Device Address on the front
panel), or both:

- **Serial** is read from the USB descriptors, without talking to the device.
- **Address** is part of the device state. An entry with an address but no serial is
  found by opening a session on every attached supply and reading its address. A port
  that another program holds cannot be asked; if the address is then not found, the
  error names that port. Two supplies with the same address are refused.
- **Both**: the serial finds the port, and a different address is refused before
  anything is written.

Serial numbers come from the factory. An address is a setting that anyone can change on
the panel, so give every supply on the bench its own.

- `fnirsi --bench FILE bench check` validates the file and shows which devices are
  attached.
- `fnirsi --bench FILE bench apply` writes the setpoints. It first connects to every
  device; if one is missing, reports another model, has its output on or would break a
  limit, nothing is written to any device. It never switches an output.
- Limits of the file and `--max-*` options both apply; the stricter one wins.
- A serial `sim:<name>` is a simulated device, for trying a bench without hardware.

### Terminal UI

`fnirsi tui` shows one tab per device with large voltage, current and power readouts,
setpoints, supply data, protection thresholds, presets and a history graph. The layout
is in the style of a bench supply front panel; it is not a copy of the device screen.
The panel title shows the device name, its front-panel address (`#N`) and its model.

Without `--bench`, `--port` or `--serial`, the UI takes every attached supply, and a
supply plugged in while it runs gets a tab of its own; under `--mcp` it is offered to
MCP clients too. Only ports that report a USB serial number are added this way.

| Key | Action |
| --- | --- |
| `Tab`, `←` `→`, `1`..`9` | select a device |
| `v`, `c` | edit the voltage or current setpoint: starts from the current value; `↑` `↓` and `PgUp` `PgDn` step it, typing replaces it, `Enter` applies |
| `o` | switch the output; switching on shows what would be switched on and asks for `Enter` or `y`, and asks a second time if a protection tripped since the output was last on |
| `r` | clear a tripped protection: the output is pulsed at 0 V and left off |
| `m` | choose a preset with `↑` `↓` or `1`..`6`, `Enter` loads it into the setpoints |
| `Esc` | cancel a dialog |
| `Space` or `x` | **all off**: switch every output off, in any mode |
| `q`, `Ctrl-C` | quit; outputs stay as they are |

Each device has its own worker, so one that stops answering does not block the keys or
the other devices. A lost device is retried, by serial number or address where it is
pinned.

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
- `output off` is never refused. `fnirsi psu off` and the UI's all-off send the off frame
  to every device before waiting on any, do not read the model first, and report each
  device that did not confirm.
- A serial port has one owner. While `fnirsi tui` or `fnirsi mcp` runs, a second
  `fnirsi psu off` cannot open the same port and fails for that device: use the all-off of
  the running program (`Space`, or the `psu_all_off` tool).
- `output on` is refused while a protection has tripped. `fnirsi psu clear` (or `r` in the
  terminal UI) clears the trip and leaves the output off. It sets 0 V / 0 A, switches the
  output on and off again (that switch is what clears the latch), and restores the
  setpoints. The output is only switched once the setpoints read back as exactly zero, and
  the setpoints are only restored once the output reads off. With a load connected, the
  load sees the output on at 0 V for a fraction of a second. If the cause persists, as
  with a supply that is still too hot, the trip latches again and the command fails.
- On the IPS3608 front panel (hardware V1.1, firmware V1.3), RUN/STOP clears a trip and
  switches the output on in the same press. Selecting another preset on the panel also
  clears it and leaves the output off. That is the panel's preset selection; `fnirsi`'s
  preset recall (`m`) writes the preset's values as setpoints instead.
- An unrecognised model is read only.
- There is no raw register write, and the firmware and baud commands are never sent.

### MCP

`fnirsi mcp` serves the selected devices on stdio; `fnirsi mcp --listen 127.0.0.1:8808`
and `fnirsi tui --mcp 127.0.0.1:8808` serve streamable HTTP at `/mcp`, the latter next
to the terminal UI on the same devices.

Tools: `psu_list_devices`, `psu_get_info`, `psu_get_state`, `psu_set_voltage`,
`psu_set_current`, `psu_set_output`, `psu_set_protection`, `psu_watch` and
`psu_all_off`. With several devices the tools take the device name.

- A limit set with `--max-*` or in the workbench file applies to MCP clients as well.
  Where the operator set none, the server allows 5.5 V, 0.5 A and 2.5 W.
- No frontend raises the OVP, OCP or OPP threshold above the voltage, current or power
  limit in force; lowering a threshold is always allowed.
- The client can switch an output on only with `--allow-output-on`
  (`--mcp-allow-output-on` for the UI). Switching off always works.
- The HTTP server has no authentication. It binds to loopback addresses only and
  rejects requests with a foreign `Host` header or with any `Origin` header, so web
  pages cannot call it. Every local process can.
- All-off does not latch: a client that may switch outputs on can do so again
  afterwards.

```json
{ "mcpServers": { "psu": { "command": "fnirsi", "args": ["mcp", "--max-voltage", "5.5"] } } }
```

## Development

```text
cargo nextest run --workspace
cargo clippy --workspace --all-targets -- -D warnings
FNIRSI_PORT=/dev/ttyACM0 cargo test -p fnirsi-psu --test hardware -- --ignored
```

The library crates build with Rust 1.88; the `fnirsi` binary needs 1.95 because of the
workbench file parser. The hardware test is ignored by default. It never switches the output on and restores
the setpoints it changes.

## Disclaimer

This is an independent, unofficial project. It is not affiliated with, endorsed by or
supported by FNIRSI. FNIRSI, IPS3608 and DPS-150 are names of their respective owner
and are used only to say which devices the software talks to.

The protocol was worked out from public community notes and from observing a device;
there is no vendor documentation behind it. Firmware revisions other than the ones in
the support table may behave differently.

The software switches real power. It comes without any warranty, as stated in the
licenses. You are responsible for what is connected to the output and for the limits
you set; do not rely on it as the only protection of a circuit, a battery or a person.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/sunsided/fnirsi/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/sunsided/fnirsi/blob/main/LICENSE-MIT) at your option.

The example workbench file
[`fnirsi/examples/workbench.nova`](https://github.com/sunsided/fnirsi/blob/main/fnirsi/examples/workbench.nova)
is released under [CC0-1.0](https://github.com/sunsided/fnirsi/blob/main/LICENSES/CC0-1.0.txt):
copy it into your own setup without attribution.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
