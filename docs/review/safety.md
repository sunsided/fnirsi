---
title: Device safety
applyTo: "crates/fnirsi-psu/src/**,crates/fnirsi-protocol/src/encode.rs,crates/fnirsi-protocol/src/register.rs,fnirsi/src/**"
summary: Every write passes policy::validate; off is never refused; refuse, never clamp; trips clear at 0 V only; no raw writes, no firmware or baud frames.
---

# Device safety

The supplies drive real loads. A review of these files checks the write path first.

- Every write to the device goes through `policy::validate` before it is sent. Flag any new
  path that encodes a SET frame (`encode::set_f32`, `encode::set_u8`) without it.
- Switching the output off is never refused, by the policy, a frontend, a timeout or a
  confirmation prompt. `emergency::all_off` sends the off frame to every device before it
  waits on any of them; keep it that way.
- Values outside the limits are refused with an error, never clamped or rounded into range.
  NaN, infinite and negative values are invalid.
- OVP, OCP and OPP are the backstop behind the voltage, current and power limits: they may
  be lowered, but not raised above the policy limit (`policy::check_protection`).
- Only setpoints that change are checked against the limits. The power product is checked
  while the output is on and when it is switched on, never with the output off.
- Switching on is refused when a protection has tripped or the policy forbids it. Frontends
  that switch on ask for confirmation (TUI) or need an explicit flag (`--allow-output-on`,
  `--mcp-allow-output-on`). The TUI asks once, or twice if a protection tripped since the
  output was last on above 0 V: the usual `ConfirmOn`, then `ConfirmOnAfterTrip` naming the
  trip. A 0 V clear pulse does not count as the output having been on (`Panel::update`).
- `Psu::clear_protection` is the only write that switches the output on without the
  output-on checks. It pulses only after the setpoints read back as exactly 0 V / 0 A,
  restores them only once the output reads off, and is not offered over MCP. Flag any change
  that weakens one of these three conditions.
- Model quirks live in `Model` methods, not in frontends: `preset_write_selects_protection`,
  `snapshot_input_is_nominal`, `ignores_under_voltage_threshold`, `reported_brightness` and
  `reported_volume`. Where `Model::preset_write_selects_protection` holds (the IPS3608),
  storing a preset stays refused while the output is on (`policy::check_preset_output`).
- An unrecognised model is read only.
- There is no raw register write in the public API (`query_raw` reads only). The firmware
  (`0xC0`) and baud (`0xB0`) commands are never sent.
- Connecting and disconnecting never change the output state, and every exit path closes the
  session (Ctrl-C, SIGTERM, errors), so the front panel unlocks.
- Writes are confirmed by read-back from the state snapshot, not from single-register reads,
  which disagree with the snapshot on the IPS3608 (issue #5).
- The MCP HTTP server binds loopback only and refuses foreign `Host` and any `Origin`
  header. MCP clients get the conservative default limits unless the operator set limits.
- A single output off from a frontend goes through `Device::off`, not a queued job, so it
  is sent while the device is marked offline and runs before jobs queued ahead of it.
- A NaN policy limit allows nothing (`policy::lower`); `f32::min` alone would ignore it.
- A device pinned by serial number or device address is never replaced by another attached
  device, and two devices matching the same pin are refused rather than guessed.
- Behaviour changes here come with a simulator test in `crates/fnirsi-psu/tests/it/` or the
  binary's unit tests; the property tests in `policy_properties.rs` must keep passing.
