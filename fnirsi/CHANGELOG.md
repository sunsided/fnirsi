# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.9](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.8...fnirsi-v0.1.9) - 2026-12-27

### Changed

- update Cargo.lock dependencies

## [0.1.8](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.7...fnirsi-v0.1.8) - 2026-12-19

### Changed

- update Cargo.lock dependencies

## [0.1.7](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.6...fnirsi-v0.1.7) - 2026-11-30

### Added

- Add supplies plugged in while the TUI runs
- Add a DPS-150P to the example workbench

### Changed

- Pick up hot-plugged supplies and show µA on the DPS-150P in the TUI ([#32](https://github.com/sunsided/fnirsi/pull/32))
- Record the IPS3608 load findings
- Record the DPS-150P load and link findings
- Hold the clear pulse until the trip releases
- Sample the TUI history only once the model is known
- Record the DPS-150P findings and invite other devices
- Show microamperes on the DPS-150P in the TUI
- Show the device address in the TUI panel title

## [0.1.6](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.5...fnirsi-v0.1.6) - 2026-11-30

### Changed

- Print shell completion scripts
- Point moved power supply commands to psu
- Move the power supply commands under a psu subcommand

## [0.1.5](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.4...fnirsi-v0.1.5) - 2026-11-29

### Changed

- Make the new tests check what their names claim
- Cover the binary's commands, selection, MCP tools and TUI with tests
- Close the gaps found by the safety audit

## [0.1.4](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.3...fnirsi-v0.1.4) - 2026-11-29

### Changed

- Record the IPS3608 checks on firmware V1.9

## [0.1.3](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.2...fnirsi-v0.1.3) - 2026-11-29

### Changed

- Describe the handled IPS3608 quirks in the README
- Handle the IPS3608 preset, input voltage and LVP quirks
- Document the IPS3608 firmware behaviour found by static analysis

## [0.1.2](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.1...fnirsi-v0.1.2) - 2026-11-29

### Added

- Allow pinning workbench devices by their device address

### Changed

- Show a screenshot of the terminal UI in the README
- Make clearing a trip safe when the off write fails
- Clear trips from the CLI and TUI and confirm switching on after one
- Explain the limits of address pinning and name a missing address

## [0.1.1](https://github.com/sunsided/fnirsi/compare/fnirsi-v0.1.0...fnirsi-v0.1.1) - 2026-11-28

### Added

- Add volume control
- Add a table of contents to the README
- Add badges to the READMEs

### Changed

- Clarify the IPS3608 docs and test silent volume
- Give each crate its own version
- State the example license and the contribution terms in the READMEs
