# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.2.4...fnirsi-psu-v0.3.0) - 2026-11-30

### Added

- Add a DPS-150P capture as a test fixture

### Changed

- Pick up hot-plugged supplies and show µA on the DPS-150P in the TUI ([#32](https://github.com/sunsided/fnirsi/pull/32))
- Wait for the release even if the on write fails
- Record the DPS-150P load and link findings
- Hold the clear pulse until the trip releases
- Record the DPS-150P findings and invite other devices
- Show microamperes on the DPS-150P in the TUI

## [0.2.4](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.2.3...fnirsi-psu-v0.2.4) - 2026-11-30

### Changed

- Move the power supply commands under a psu subcommand

## [0.2.3](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.2.2...fnirsi-psu-v0.2.3) - 2026-11-29

### Changed

- Turn request echoes on through a simulator builder
- Prove the policy checks with Kani and close the library's mutation gaps
- Close the gaps found by the safety audit

## [0.2.2](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.2.1...fnirsi-psu-v0.2.2) - 2026-11-29

### Changed

- Handle the IPS3608 preset, input voltage and LVP quirks
- Document the IPS3608 firmware behaviour found by static analysis

## [0.2.1](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.2.0...fnirsi-psu-v0.2.1) - 2026-11-29

### Added

- Add Psu::clear_protection to clear a latched trip with the output off

### Changed

- Make clearing a trip safe when the off write fails

## [0.2.0](https://github.com/sunsided/fnirsi/compare/fnirsi-psu-v0.1.0...fnirsi-psu-v0.2.0) - 2026-11-28

### Added

- Add volume control
- Add badges to the READMEs
- Add property tests for the frame round trip and the safety policy

### Changed

- Mark the growing fnirsi-psu types as non-exhaustive
- Clarify the IPS3608 docs and test silent volume
- Document the IPS3608 register quirks found in issue #5
- Document what the brightness tests and the simulator cover
- Give each crate its own version
- Render the fnirsi-psu diagrams on docs.rs
- State the example license and the contribution terms in the READMEs
- Link the license texts absolutely in the crate READMEs

### Fixed

- Fix the brightness read-back on the IPS3608
