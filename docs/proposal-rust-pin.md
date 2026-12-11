# Rust toolchain pin (A3, applied)

Why: CI used floating `dtolnay/rust-toolchain@stable` with `RUSTFLAGS=-D warnings`,
so every Rust release (new clippy lints, e.g. `map_unwrap_or` in 1.100) could turn
main red with no code change.

## What was applied

- `rust-toolchain.toml`: channel `1.100.1`, profile minimal, components rustfmt +
  clippy. Local rustup honours it automatically (run `rustup toolchain install`
  once if it asks).
- `.github/actions/setup-rust/action.yml`: a small composite action that installs
  exactly the channel named in that file. All five Rust jobs in `ci.yml` (fmt,
  build-test, determinism-release, ofx-bindings, licenses) use it, so the file is
  the single source of truth.
- `Cargo.toml`: `rust-version = "1.100"` (moves together with the pin).
- Not done on purpose: weekly canary, monthly bump workflow, runner-image pins.
- Merge this AFTER the A1 clippy PR: main stays red on 1.100 until then.

## How to bump by hand (about monthly; Rust releases every 6 weeks)

1. Edit `channel` in `rust-toolchain.toml` and `rust-version` (major.minor) in
   `Cargo.toml`; update the version mentions in README and `docs/design-graphs.md`.
2. Run `cargo fmt --all --check`, `RUSTFLAGS="-D warnings" cargo clippy --workspace
   --all-targets --locked`, and `cargo test --workspace --locked`.
3. Open a PR and check CI on all four platforms: clippy, tests (Linux golden
   images), determinism-release, cargo-deny + xtask checks, ofx-bindings. Fix new
   lints minimally; do not regenerate goldens just to go green. If it will not go
   green quickly, close the PR: the old pin keeps working.

## Notes

- The cargo-deny CI job runs `check licenses bans sources`, so advisories are
  never checked, despite its name and `deny.toml`.
- `fuzz/` (nightly only) is not built by CI.
