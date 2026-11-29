# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.3](https://github.com/sunsided/fnirsi/compare/fnirsi-protocol-v0.1.2...fnirsi-protocol-v0.1.3) - 2026-11-29

### Changed

- Prove the policy checks with Kani and close the library's mutation gaps

## [0.1.2](https://github.com/sunsided/fnirsi/compare/fnirsi-protocol-v0.1.1...fnirsi-protocol-v0.1.2) - 2026-11-29

### Changed

- Document the IPS3608 firmware behaviour found by static analysis

## [0.1.1](https://github.com/sunsided/fnirsi/compare/fnirsi-protocol-v0.1.0...fnirsi-protocol-v0.1.1) - 2026-11-28

### Added

- Add badges to the READMEs
- Add property tests for the frame round trip and the safety policy

### Changed

- Clarify the IPS3608 docs and test silent volume
- Document the IPS3608 register quirks found in issue #5
- Forbid unsafe code in fnirsi-protocol and split its snapshot test
- Give each crate its own version
- State the example license and the contribution terms in the READMEs
- Link the license texts absolutely in the crate READMEs

### Fixed

- Fix the brightness read-back on the IPS3608
