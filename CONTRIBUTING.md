# Contributing to fnirsi

Thanks for helping out. This file explains how the repository is set up and what a change
needs before it can be merged.

## Setup

1. Install Rust via [rustup](https://rustup.rs/). The MSRV is declared per crate in
   `Cargo.toml` (`rust-version`): 1.88 for the libraries, 1.95 for the binary. On Linux,
   install `libudev-dev` and `pkg-config` (serialport reads USB serial numbers through
   libudev).
2. Install [Task](https://taskfile.dev/installation/). All commands below go through it. Run
   `task` to list them.
3. Optional tools: the tasks tell you when one is missing.
   - [cargo-nextest](https://nexte.st/) for faster tests;
   - [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and
     [cargo-hack](https://github.com/taiki-e/cargo-hack);
   - [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) for coverage;
   - [typos](https://github.com/crate-ci/typos);
   - [mermaid-cli](https://github.com/mermaid-js/mermaid-cli) when changing diagrams;
   - [actionlint](https://github.com/rhysd/actionlint) and [zizmor](https://docs.zizmor.sh/);
   - nightly Rust plus [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) for fuzzing.
   - [Kani](https://model-checking.github.io/kani/) for the proofs (`cargo install --locked
     kani-verifier && cargo kani setup`);
   - [cargo-mutants](https://mutants.rs/) for mutation testing.
4. Install the git hooks with [prek](https://prek.j178.dev/) (`prek install`), or with
   `pre-commit install`. Fast checks run on commit; clippy and tests run on push.

## Everyday commands

| Command | What it does |
|---|---|
| `task test` | Tests (nextest if installed) and doctests |
| `task lint` | clippy (pedantic), separator ban, README link check, typos, workflow lints |
| `task fmt` | Format the code |
| `task doc` | Build the docs, private items included, with warnings as errors |
| `task ci` | Everything CI runs. Run it before you open a PR |
| `task lint:features` | clippy on every feature combination of the binary |
| `task build:no-std` | Build `fnirsi-protocol` for `thumbv7em-none-eabihf` |
| `task fuzz:smoke` | Run every fuzz target briefly (needs nightly) |
| `task kani` | Run the Kani proofs of the policy and the payload readers (about a minute) |
| `task mutants:diff` | Mutation testing of the lines changed against `origin/main`, as in CI |
| `task mutants` | Mutation testing of the whole workspace (slow; `task mutants -- -j 4`) |
| `task clean` | Remove build output (fuzz corpora and crash artifacts are kept) |

## Code style

- Every item has a doc comment, private items included.
- No `mod.rs`: use `foo.rs` plus `foo/`.
- No `// ----` separator comments. Split the file into modules instead.
- Keep functions small, and extract helpers with descriptive names.
- `clippy::pedantic` must pass. If a lint is wrong in one place, use
  `#[expect(lint, reason = "...")]` on that item. Never `#[allow]`.
- Unsafe code is forbidden in every crate.
- Every write to a device passes `policy::validate`, and switching an output off is never
  refused. Changes to the write path come with a simulator test.
- README and doc links use absolute URLs (crates.io renders READMEs outside GitHub).
  Mermaid diagrams are welcome.

Review rules by area are listed in
[docs/review/README.md](https://github.com/sunsided/fnirsi/blob/main/docs/review/README.md).

## Branches

This repository uses **GitHub Flow**:

- `main` is always releasable.
- Work happens on `feature/<topic>` branches. Bug fixes are feature branches too.
- Open a PR into `main`.

No other prefixes (`fix/`, `chore/`, `deps/`, ...). `task lint:branch`, the pre-push hook and
CI check the branch name. Bot branches (`release/*` from release-plz, `dependabot/*`) are the
only exceptions. Copilot's `copilot/*` branches are renamed to `feature/*` before anyone
works on them.

## Hardware

Tests run against the built-in simulator. `crates/fnirsi-psu/tests/hardware.rs` talks to a
real device and is ignored by default; run it only with nothing connected to the output:
`FNIRSI_PORT=/dev/ttyACM0 cargo test -p fnirsi-psu --test hardware -- --ignored`.

## Adding a device

The project is open to other FNIRSI devices; a PR or an issue with a register dump is
welcome.

- **A supply that speaks the IPS3608 / DPS-150 protocol** (a new model, or a new firmware
  version of a known one) needs:
  - a `Model` variant in `crates/fnirsi-psu/src/model.rs` with its rating and quirks
    (level round trip, current resolution, per-preset protection, ...);
  - what was checked on the real unit, with hardware and firmware version, in the support
    table and the observations of the README;
  - ideally a recording (`fnirsi psu sniff --record FILE`) as a test fixture in
    `crates/fnirsi-psu/tests/fixtures`, and simulator tests (`Simulator::new("<model>")`) for
    anything that writes.
- **Another device family** (USB testers, oscilloscopes, soldering stations, ...) uses a
  different protocol. Give it its own crates, like `fnirsi-protocol` and `fnirsi-psu`, and
  a subcommand of its own next to `fnirsi psu`. Open an issue first to agree on the shape.

Never trust a single register read for a limit until it is compared with the snapshot on
the real device; see
[`docs/ips3608-firmware.md`](https://github.com/sunsided/fnirsi/blob/main/docs/ips3608-firmware.md)
for how the firmware can disagree with itself.

## Commits and pull requests

- Commit subjects use the **imperative mood**, like Git itself: "Add parser for pair lists",
  "Fix overflow in tile index". Do not write "Added ...", "Adds ..." or `feat: ...`.
- Keep the subject to 72 characters or fewer, capitalized, with no trailing period. Then add
  a blank line and a body that explains *why*. The `commit-msg` hook checks the subject.
- The changelog groups commits by their leading verb (Add, Fix, Remove, Deprecate, ...).
  Write a `BREAKING CHANGE:` line in the body for incompatible changes.
- PRs are merged with a merge commit, or squashed using the PR title and description. Write
  both with care. Head branches are deleted after the merge.
- Keep PRs focused. CI must be green.
- Do not bump versions or edit `CHANGELOG.md` by hand. Releases are automated (see below).

## Releases

Versions follow [Semantic Versioning 2.0](https://semver.org/spec/v2.0.0.html), as Cargo
implements it (in `0.x`, a minor bump is breaking).

Releases are handled by [release-plz](https://release-plz.dev/). Every merge to
`main` updates a release PR. Merging that PR tags the changed crates and creates the
GitHub Releases. Each tag (`fnirsi-protocol-vX.Y.Z`, `fnirsi-psu-vX.Y.Z`, `fnirsi-vX.Y.Z`) then triggers `publish-crates-io.yml`, which
publishes that crate to crates.io via trusted publishing from the protected `crates-io`
environment. A `fnirsi-v*` tag also builds the release binaries (`release-binaries.yml`).

The release jobs need a GitHub App that may write contents and pull requests: its Client ID
in the repository variable `RELEASE_APP_CLIENT_ID` and its private key in the secret
`RELEASE_APP_PRIVATE_KEY`. Without them the release-plz jobs are skipped. Tags and PRs
created with the default `GITHUB_TOKEN` would not trigger the publish and CI workflows.

## License

By contributing, you agree that your contributions are licensed under MIT OR Apache-2.0 (examples under `fnirsi/examples/` are CC0-1.0), the same
terms as the project. See the License section of the README.
