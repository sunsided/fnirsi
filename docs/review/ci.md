---
title: CI, Taskfile and hooks
applyTo: ".github/workflows/**,Taskfile.dist.yaml,**/Taskfile.dist.yaml,.pre-commit-config.yaml,scripts/**"
summary: Keep task ci, ci.yml and hooks in sync; pinned, least-privilege workflows; libudev on Linux.
---

# CI, Taskfile and hooks stay in sync

- The `ci` task in `Taskfile.dist.yaml` mirrors the jobs in `.github/workflows/ci.yml`. A
  change that adds, removes or renames a CI job, or changes its flags, makes the same change
  to `task ci` and the task it calls, and the other way round. Mapping: `rustfmt` to
  `fmt:check`, `clippy` to `lint:clippy` plus `lint:features`, `style` to the other `lint:*`
  tasks, `rustdoc` to `doc`, `test` to `test`, `cargo-deny` to `deny`, `MSRV` to `msrv`,
  `no_std build` to `build:no-std`, `fuzz targets build` to `fuzz:build` plus `fuzz:lint`.
  `coverage` and `semver` stay out of `task ci`.
- Every job that compiles `fnirsi-psu` on Linux installs `libudev-dev` and `pkg-config` first;
  serialport links libudev to read USB serial numbers. A new such job without that step fails.
- The `clippy` job also checks the `fnirsi` binary with no default features, with `tui` only
  and with `mcp` only. A new feature gets its own line there and in `lint:features`.
- MSRV differs per crate (1.88 for the libraries, 1.95 for the binary). `cargo hack
  --rust-version` reads each crate's `rust-version`; do not hard-code a toolchain in the job.
- Local hooks in `.pre-commit-config.yaml` call Taskfile tasks. They must not duplicate
  commands.
- Every `uses:` is pinned to a full 40-character commit SHA with a `# vX.Y.Z` comment.
  Reject tag or branch refs.
- Each workflow sets `permissions: {}` at the top, and each job the least privilege it needs.
  Every `actions/checkout` sets `persist-credentials: false`.
- No `pull_request_target`. No `${{ github.event.* }}` or other untrusted expressions
  directly in `run:`. Pass them through `env:`.
- Do not rename `publish-crates-io.yml` or its `crates-io` environment. crates.io trusted
  publishing is bound to both. The publish job `needs:` the `verify` job.
- `scripts/check-branch.sh` is the single definition of allowed branch names. It is used by
  the Taskfile, the hook and the CI `branch name` job.
- Security jobs (`security.yml`) report and never gate merges. New jobs that should gate
  merges are added to the ruleset; say so in the PR.
