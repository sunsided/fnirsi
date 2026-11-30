# IPS3608 firmware: static analysis

Static analysis of the FNIRSI IPS3608 application firmware, to explain behaviour seen over
the serial protocol (issue #5) and to answer issue #13. Nothing was flashed or sent to a
device for this; the device measurements it explains are in issues #1, #3 and #5.

Unofficial and unaffiliated with FNIRSI. Addresses and names below come from a decompiler
and are this project's interpretation; no vendor binary or decompiled code is part of this
repository.

## Source and method

| | V1.3 (the tested unit) | V1.9 (cross-check) |
|---|---|---|
| Archive | `IPS3608_V1.3.zip` | `IPS3608_V1.9.zip` |
| Image | `APP_IPS3608_V1.3_250724.bin`, 152 512 bytes | `APP_IPS3608_V1.9_260429.bin`, 156 472 bytes |
| SHA-256 | `df8e50e5c9d0c7c84cba655022af18653a63e802dfdcad7c3da4e82bf18d941e` | `7a6e87a7661c5a0afe537b2b7865826106638fb2fa49a7a76268389e8013669d` |
| Load address | `0x08006800` (reset vector `0x08006985`) | `0x08006800` |

The archives are listed by FNIRSI's download page, whose file list comes from
`https://fnirsi-product-data-feishu-api.fnirsi001.workers.dev/api/download`. The V1.9
hash matches the one in
[brandonjank/ips3608-control](https://github.com/brandonjank/ips3608-control/blob/main/docs/firmware-investigation.md).

Analysis: Ghidra 12.2 headless, raw import as `ARM:LE:32:Cortex` at `0x08006800`, with
uninitialised SRAM (`0x20000000`), peripheral (`0x40000000`) and system (`0xE0000000`)
blocks and the aggressive ARM instruction finder enabled. Ghidra found 433 functions in
V1.3 and 445 in V1.9. A post-script decompiled every function, and the findings below come
from reading those listings. "Not found" statements are bounded by that coverage.

```mermaid
flowchart LR
  rx[serial frame F1] --> parse{command}
  parse -- A1 get --> get[read dispatch<br/>V1.3 0x08011D54]
  parse -- B1 set --> set[write dispatch<br/>V1.3 0x080121B0]
  get -- 0xFF --> snap[snapshot builder<br/>V1.3 0x08011168]
  get & snap --> tx[serial frame F0]
```

## Findings

All addresses are V1.3 unless noted. Three points were compared in V1.9 and are the same
there, at other addresses: the off-by-one in `0xD1`–`0xD4` reads, the −0.2 V offset of
`0xE2`, and the 35 / 30 °C fan thresholds. The rest was read in V1.3 only.

The tested unit was later updated to V1.9 and kept its settings. On it, a single read of
`0xD1` with M1 active returned 30.0 V, which is M2's OVP (M1's is 33 V), and `0xE2` read
46.10 V against 46.30 V from `0xC0`. That confirms the off-by-one and the offset on the
hardware. The snapshot still reports a 48.0 V input, and the library's hardware test
passes.

### Register reads

- **Snapshot input voltage is a constant.** The snapshot builder writes the float 48.0
  into the input-voltage field, and also into the input-voltage variable
  (`0x2000132C`), which the ADC task overwrites with the measurement again shortly after.
  A single read of `0xC0` returns that variable, so it is the measured input (about
  46.3 V on the tested unit).
- **`0xE2` is the measured input minus 0.2 V.** The read handler adds the double −0.2 to
  the input-voltage variable. It is not 96 % of 48 V; that ratio was a coincidence of one
  sample. The snapshot's voltage ceiling (offset 111) is a constant 36.0.
  - Interpretation, not confirmed by the firmware:
    - The margin looks like the headroom of a step-down converter. A buck converter
      cannot put its full input on the output: the high-side switch cannot stay on all
      the time, and the switch, inductor and shunt drop some voltage. "Input minus a
      fixed margin" is then the highest setpoint the device can hold. This matches the
      DPS-150, which runs from a DC input and reports a voltage ceiling that follows it.
    - On the IPS3608 the value has no physical meaning. Its internal rail is about 48 V
      and its output is rated 36 V, so the snapshot's 36 V ceiling is the real limit. The
      read handler most likely comes from the DPS-150 firmware line.
  - The measurements in #5 agree: a fixed −0.200 V offset, and a correlation of only 0.10
    between paired `0xC0` and `0xE2` reads. Each read takes the input variable at its own
    moment, and the ADC task updates that variable in between.
- **`0xD1`–`0xD4` single reads are off by one.** The device keeps six presets in RAM,
  each as six floats: voltage, current, OVP, OCP, OPP, OTP (24 bytes, preset 1 at
  `0x2000149C`). A preset index `k` (`0x2000156C`, 1 to 6) selects the active one.
  - Writes (`B1 0xD1`–`0xD4`), the snapshot and the protection check use preset `k`.
  - Reads (`A1 0xD1`–`0xD4`) use a base 24 bytes higher, so they return preset `k + 1`.
    With M2 active they show M3's thresholds; with M6 active they read past the table
    into the settings bytes at `0x20001534`.
  - V1.9: reads at `0x200018B0`, writes at `0x20001898`; the same 24-byte offset.
- **The settings bytes** behind a read of `0xD1` with M6 active are:

  | Address | Meaning | Also read as |
  |---|---|---|
  | `0x20001534` | pending front-panel key event; set by the key scan, consumed and reset to 0 by the page handlers | byte 0 of `0xD1` |
  | `0x20001535` | volume, percent | `0xD7`, byte 1 of `0xD1` |
  | `0x20001536` | brightness, percent | `0xD6`, byte 2 of `0xD1` |
  | `0x20001537` | language index; selects every UI string table | byte 3 of `0xD1` |
  | `0x20001539` | metering switch | `0xD8`, byte 1 of `0xD2` |

- **Bounds `0xE3`–`0xE8`** and the snapshot's bounds are constants: 8.2 A, then OVP 36,
  OCP 8.2, OPP 288, OTP 100 (single read) or 99 (snapshot), LVP 36 (single read) or 48
  (snapshot).

### Register writes

- **Setpoints are bounded by the firmware**: a voltage write is accepted only if it is at
  most 36 V, a current write only if at most 8.2 A. Protection and preset writes are not
  checked at all; the library's policy is the only guard.
- **Writing a preset selects it.** A write to `0xC5`–`0xD0` sets the preset index `k` to
  that preset's number. From then on, the device enforces and reports that preset's
  protection thresholds, and `B1 0xD1`–`0xD4` change that preset, while the setpoints
  stay as they are.
  Confirmed on the tested unit: with M1 active (OVP 33 V), writing M6 with its unchanged
  values switched the reported and enforced OVP to M6's 36 V, and writing M1 back
  restored 33 V.
- **Brightness and volume** (`0xD6`, `0xD7`): the written level is stored as
  `percent = (u8)(level × 100.0 / 14.0)`, and the snapshot reports
  `percent × 14 / 100` (integer division). This is the round trip measured in issue #5.
  A volume write also sounds the beeper for 200 ms.
- **Output** (`0xDB`): writing 0 calls the output-off routine, writing 1 the output-on
  routine with the voltage and current setpoints.

### Protection

- The protection check (`0x0800930C`) compares, for the active preset:
  - the measured voltage with OVP + 0.009 V;
  - the measured current with OCP + 0.0009 A;
  - the measured power with OPP + 0.009 W;
  - the temperature with OTP (trips when strictly greater).
- A trip sets the protection state to 1 (OVP), 2 (OCP), 3 (OPP) or 4 (OTP) and switches the
  output off. State 6 is set from a separate flag (`0x20000774`), most likely the reverse
  connection detection.
- The OTP comparison does not depend on the output state, which is why OTP trips with the
  output off (issue #1).
- **LVP is not enforced.** The input under-voltage threshold (`0x20001498`, default 40 V)
  is only stored, reported and written; no decompiled function compares it, and nothing
  sets state 5. This explains why LVP 48 V never tripped although the measured input is
  about 46.3 V.

### Fan

- The fan is on timer TMR4 channel 3 (`0x40000800`, compare register `+0x3C`). TMR4 also
  drives the beeper (channel 1) and the display backlight (channel 4, compare
  `percent × 0.01 × 300`).
- Control (`0x0800D03C`) is two-point with hysteresis on the temperature variable
  (`0x2000133C`, also `0xC4`):
  - while off, the fan switches on at **35.0 °C or more**;
  - while on, it switches off **below 30.0 °C**.
- The on value is a compare of 1500 against a timer period of 380, so the pin is fully on:
  there is no speed control. Output power is not an input to this function. A load can
  still start the fan sooner only by heating the sensor.
- V1.9 uses the same 35 / 30 °C thresholds.

## Comparison with a DPS-150P

Checked on a DPS-150P, hardware V1.0, firmware V1.6, with reads only except for brightness
and volume:

- Single reads of `0xD1`–`0xD4` agree with the snapshot (30 V, 5.1 A, 150 W, 80 °C), while
  the IPS3608 next to it read OVP 30 V against 33 V in its snapshot. This does not prove the
  DPS-150P free of the off-by-one: if its thresholds are global rather than kept per preset,
  there is no neighbouring preset to read.
- Brightness and volume are stored as levels: all 16 values (0 to 15) read back as written,
  without the percentage round trip.
- The measured current in `0xC3` arrives at full `f32` precision, with sub-milliampere
  digits (about 0.1 µA of noise with the output off).

## Open

- Whether the off-by-one in `0xD1`–`0xD4` reads ever showed up in the vendor's own PC
  software; this project reads the snapshot only.
- What exactly sets protection state 6.
- Whether any function compares a setpoint with the `0xE2` value. If none does, the value is
  only reported on the IPS3608.
- Whether `0xE2` on a DPS-150 follows the DC input minus 0.2 V and caps the voltage
  setpoint there. A DPS-150P with a fixed input voltage can settle it.
- The output-on routine's internals, for example how it clears a latched trip.
