# Proposal: pin the Rust toolchain in CI, with a monthly bump routine

Status: **proposal only (task A3). Nothing in this document has been applied.**
No workflow, manifest or code was changed. The owner decides (see the end).

## 1. Why

Main went red when Rust 1.100 shipped: its clippy changed `map_unwrap_or`, and
CI runs `cargo clippy ... ` with `RUSTFLAGS=-D warnings`, so any new or changed
lint fails every PR at once, with no change to voXY itself (A1 fixes the 13
sites). It will happen again at every Rust release (every 6 weeks), and not only
for clippy: `RUSTFLAGS: -D warnings` turns every new *rustc* warning into an
error too.

## 2. Current state (verified on `origin/main` at `1d7fddb`)

| Item | Finding |
|---|---|
| `rust-toolchain` / `rust-toolchain.toml` | **None.** Local toolchain is whatever `rustup` has (this checkout: stable 1.100.1). |
| Workflows | One file, `.github/workflows/ci.yml` (no release, scheduled or dependabot workflows). |
| Toolchain step | **Every** Rust job uses `dtolnay/rust-toolchain@stable`, which installs *whatever stable is current on the day*. Five sites: `fmt`, `build-test` (matrix), `determinism-release` (matrix), `ofx-bindings`, `licenses`. |
| Matrix | `build-test` and `determinism-release` both run Linux x64 (`ubuntu-22.04`), Windows x64 (`windows-latest`), macOS arm64 (`macos-latest`), macOS x64 (`macos-15-intel`). All four get the same floating `stable`; there is no per-platform toolchain logic. `fmt`, `licenses` (Linux 22.04) and `ofx-bindings` (24.04) are Linux only. |
| Clippy | Only in `build-test`: `cargo clippy --workspace --all-targets --locked`, gated by the global `RUSTFLAGS: -D warnings`. Lint levels live in `[workspace.lints]` in the root `Cargo.toml` (`clippy::pedantic` = warn, with a curated allow list), so every new pedantic lint in a release is on by default. |
| `rust-version` | `Cargo.toml` `[workspace.package] rust-version = "1.99"`, inherited by every crate and xtask. Nothing tests that floor: CI never builds with 1.99. README says "stable, 1.99 or newer". `docs/progress.md` ("Toolchain") says "CI uses the current stable". |
| `clippy.toml` | Only `allow-unwrap-in-tests`, `allow-expect-in-tests`, `doc-valid-idents`. **No `msrv` key**, so clippy takes the MSRV from `rust-version`. |
| `rustfmt.toml` | `edition = "2024"`, `max_width = 100`, `use_field_init_shorthand` (all stable options). rustfmt output can also change between releases; `fmt --check` is a blocking job. |
| `deny.toml` | Independent of the Rust version. `cargo-deny` is already pinned (`cargo-deny@0.20.2` via `taiki-e/install-action@v2`). Its `licenses` job also compiles and runs `xtask`, so it does use the toolchain. |
| `.cargo/config.toml` | Only the `xtask` alias. |
| Cache | `Swatinem/rust-cache@v2`; its key includes the rustc version, so a bump rebuilds caches once. |
| `fuzz/` | Excluded from the workspace, nightly only (`cargo +nightly fuzz`), not built by CI. A root `rust-toolchain.toml` would not interfere (`+nightly` overrides it). |
| Other floating inputs | Runner images `windows-latest` and `macos-latest` float (Linux and macOS Intel are pinned). Not part of this proposal, but they can break CI the same way. |

Related evidence in the repo: `docs/design-graphs.md` states that the
bit-identical determinism result holds "for the Rust version CI used (1.99)".
With a floating toolchain that claim silently expires at each release.

## 3. Options

### 3.1 Where the pin lives

| | A. `rust-toolchain.toml` in the repo root (+ CI reads it) | B. Pin only in the workflow (`dtolnay/rust-toolchain@1.100.1`, or `with: toolchain:`) |
|---|---|---|
| Local dev matches CI | **Yes**: rustup picks it up automatically in the checkout (same clippy locally as in CI, which is exactly what broke). | No: local stays floating, local clippy disagrees with CI after every release. |
| Single source of truth | Yes, if CI reads the same file (composite action below). | Five copies in `ci.yml` (or one env var that actions cannot feed into the `uses:` ref). |
| Cost | Contributors need rustup; with rustup 1.28+ they run `rustup toolchain install` once (the error says so). One extra file. | None. |
| Risk | A stale pin on a dev machine means a one-time download. | Drift between local and CI. |

### 3.2 MSRV versus pinned toolchain

They answer different questions and are not alternatives. `rust-version` is
the oldest compiler that may build the code (matters for libraries and
distro packagers); the pin is the exact compiler whose lints and formatting are
the project's definition of "clean". voXY is an application, not a library, so
a separate MSRV has no consumers and today it is untested (nothing builds with
1.99). Options: (i) keep `rust-version` as a hand-maintained floor (cheap but
unverified, and it is the *clippy MSRV*, so a stale low value also silences
newer-API lints); (ii) **set `rust-version` to the pinned `major.minor` and move
it together with the pin** (honest, always tested); (iii) add an MSRV CI job
(`cargo check` on the floor): more CI for no consumer. Recommend (ii).

### 3.3 Canary on latest stable

A blocking job on floating stable brings back the original problem. A
**non-blocking** canary does not: a separate scheduled workflow (weekly) runs
fmt + clippy on `stable` and `beta` (Linux only, no tests), and files one issue
if either fails. This gives a heads-up on new lints days or weeks before the
pin is bumped, and the monthly bump then is routine. Cost: about 10 Linux
minutes per week. Optional but recommended; beta is optional within it (it
warns one release cycle earlier, 6 weeks).

### 3.4 Which version to pin

Pin **1.100.1** (what A1 is making clippy-clean; it is what `stable` is today
and what this checkout uses). Order: **merge A1 first, then the pin PR**; pinning
1.100.1 before A1 lands would just make the red state permanent. (A quicker
unblocking alternative is to pin the last known-good 1.99.x, but A1 already
exists, and a downgrade throws away the work done on 1.100.)

## 4. Recommendation

1. **A + (ii):** add `rust-toolchain.toml` (channel `1.100.1`, profile
   minimal, components rustfmt + clippy). Replace the five
   `dtolnay/rust-toolchain@stable` steps with one small composite action that
   installs exactly the channel written in that file (one source of truth; no
   dependency on a third-party action's moving ref). Set `rust-version = "1.100"` and update the
   README.
2. **Add the non-blocking weekly canary** (stable + beta, Linux, clippy + fmt)
   that opens an issue on failure.
3. **Add the monthly bump workflow** that opens a PR (never merges) moving the
   pin to the latest stable, with the checklist in section 6. Existing CI on
   that PR is the verification on all four platforms. Agents and the owner
   fix any new lints on the PR branch before the owner merges.

Why not the lighter option B: the break was visible locally *and* in CI, and
only a repo-level pin makes the two agree. Why not just "stay on stable and
fix lints when they appear": that is the status quo, and it stops all PRs on a
schedule the project does not control.

## 5. Exact diffs (NOT applied)

### 5.1 New `rust-toolchain.toml`

```toml
# The one place the Rust version is chosen. CI reads this file
# (.github/actions/setup-rust), local rustup honours it automatically.
# Bumped monthly by .github/workflows/rust-bump.yml; see docs/proposal-rust-pin.md.
[toolchain]
channel = "1.100.1"
profile = "minimal"
components = ["rustfmt", "clippy"]
```

### 5.2 New composite action `.github/actions/setup-rust/action.yml`

```yaml
name: Set up Rust (pinned)
description: Install exactly the toolchain named in rust-toolchain.toml.
runs:
  using: composite
  steps:
    - name: Install pinned toolchain
      shell: bash
      run: |
        channel=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)
        test -n "$channel"
        rustup toolchain install "$channel" --profile minimal \
          --component rustfmt --component clippy --no-self-update
        rustup default "$channel"
        rustc --version --verbose
        cargo --version
```

(The `rustup default` makes the install robust on runners with a rustup that
does not auto-install from the file; `rustc --version` in the log shows the
exact version for each job and platform.)

### 5.3 `.github/workflows/ci.yml`: replace the five toolchain steps

`fmt`:

```diff
       - uses: actions/checkout@v4
-      - uses: dtolnay/rust-toolchain@stable
-        with:
-          components: rustfmt
+      - uses: ./.github/actions/setup-rust
       - run: cargo fmt --all --check
```

`build-test`:

```diff
       - uses: actions/checkout@v4
-      - uses: dtolnay/rust-toolchain@stable
-        with:
-          components: clippy
+      - uses: ./.github/actions/setup-rust
       - uses: Swatinem/rust-cache@v2
```

`determinism-release`:

```diff
       - uses: actions/checkout@v4
-      - uses: dtolnay/rust-toolchain@stable
+      - uses: ./.github/actions/setup-rust
       - uses: Swatinem/rust-cache@v2
```

`ofx-bindings`:

```diff
       - uses: actions/checkout@v4
-      - uses: dtolnay/rust-toolchain@stable
-        with:
-          components: rustfmt
+      - uses: ./.github/actions/setup-rust
       - uses: Swatinem/rust-cache@v2
```

`licenses`:

```diff
       - uses: actions/checkout@v4
-      - uses: dtolnay/rust-toolchain@stable
+      - uses: ./.github/actions/setup-rust
       # A prebuilt cargo-deny binary, not EmbarkStudios/cargo-deny-action: ...
```

(The local `uses: ./...` needs `actions/checkout` to run first, which it does
in every job. The step order above is unchanged otherwise.)

### 5.4 `Cargo.toml`

```diff
-rust-version = "1.99"
+rust-version = "1.100"
```

### 5.5 `README.md` (Building section)

```diff
-You need a Rust **stable** toolchain, 1.99 or newer, from <https://rustup.rs>,
+You need Rust from <https://rustup.rs>. The repository pins its toolchain in
+`rust-toolchain.toml`; rustup installs it for you (run `rustup toolchain
+install` once if it asks). Clippy and rustfmt are only guaranteed clean on
+that version,
```

(The sentence continues "plus **FFmpeg development libraries ...**" as today.)
`docs/progress.md` "Toolchain" and `docs/design-graphs.md` ("the Rust version
CI used (1.99)") get one-line updates in the same PR.

### 5.6 New `.github/workflows/rust-canary.yml` (non-blocking)

```yaml
name: Rust canary (latest stable and beta)

# Not a PR check: it never blocks a merge. It tells us about new lints before
# the monthly bump does. See docs/proposal-rust-pin.md.
on:
  schedule:
    - cron: '41 4 * * 1'   # Mondays 04:41 UTC
  workflow_dispatch:

permissions:
  contents: read
  issues: write

env:
  CARGO_TERM_COLOR: always
  RUSTFLAGS: -D warnings

jobs:
  canary:
    name: clippy + fmt on ${{ matrix.toolchain }}
    runs-on: ubuntu-22.04
    strategy:
      fail-fast: false
      matrix:
        toolchain: [stable, beta]
    steps:
      - uses: actions/checkout@v4
      - name: Install ${{ matrix.toolchain }}
        run: |
          rustup toolchain install ${{ matrix.toolchain }} --profile minimal \
            --component rustfmt --component clippy --no-self-update
          rustup override set ${{ matrix.toolchain }}
          rustc --version
      - uses: Swatinem/rust-cache@v2
      - name: Install Linux packages
        run: |
          sudo apt-get update
          sudo apt-get install -y --no-install-recommends \
            mesa-vulkan-drivers libvulkan1 libxkbcommon-x11-0 libwayland-client0 \
            pkg-config clang libavcodec-dev libavformat-dev libavutil-dev \
            libswscale-dev libswresample-dev libavfilter-dev libavdevice-dev \
            libasound2-dev libgl-dev
      - run: cargo fmt --all --check
      - run: cargo clippy --workspace --all-targets --locked
      - name: Open or update an issue on failure
        if: failure()
        env:
          GH_TOKEN: ${{ github.token }}
        run: |
          title="Rust canary failed on ${{ matrix.toolchain }}"
          url="$GITHUB_SERVER_URL/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID"
          rv=$(rustc --version)
          existing=$(gh issue list --state open --search "\"$title\" in:title" \
            --json number --jq '.[0].number')
          if [ -n "$existing" ]; then
            gh issue comment "$existing" --body "Still failing on $rv: $url"
          else
            gh issue create --title "$title" \
              --body "New lints or warnings on $rv. Not blocking; fix before the next monthly bump. Run: $url"
          fi
```

(The apt list is a copy of the one in `ci.yml`; if the owner prefers, move it
into a second composite action in the same PR.)

### 5.7 New `.github/workflows/rust-bump.yml` (monthly, opens a PR, never merges)

```yaml
name: Rust toolchain bump

on:
  schedule:
    - cron: '23 5 3 * *'   # the 3rd of each month, 05:23 UTC
  workflow_dispatch:

permissions:
  contents: write
  pull-requests: write

jobs:
  bump:
    runs-on: ubuntu-22.04
    steps:
      - uses: actions/checkout@v4
      - name: Compare pin with latest stable
        id: v
        run: |
          curl -fsSL https://static.rust-lang.org/dist/channel-rust-stable.toml -o stable.toml
          latest=$(awk '/^\[pkg.rust\]/{f=1} f&&/^version = /{gsub(/"/,"",$3); print $3; exit}' stable.toml)
          current=$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)
          echo "latest=$latest current=$current"
          echo "latest=$latest"   >> "$GITHUB_OUTPUT"
          echo "current=$current" >> "$GITHUB_OUTPUT"
          echo "minor=${latest%.*}" >> "$GITHUB_OUTPUT"
          [ "$latest" != "$current" ] && echo "bump=true" >> "$GITHUB_OUTPUT" || true
      - name: Open the bump PR
        if: steps.v.outputs.bump == 'true'
        env:
          # A PR made with the default GITHUB_TOKEN does NOT start CI. Store a
          # fine-grained PAT (contents + pull requests, this repo only) as
          # BUMP_TOKEN, or close and reopen the PR by hand to start CI.
          GH_TOKEN: ${{ secrets.BUMP_TOKEN || github.token }}
        run: |
          latest=${{ steps.v.outputs.latest }}
          minor=${{ steps.v.outputs.minor }}
          branch="chore/rust-$latest"
          git config user.name  "github-actions[bot]"
          git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
          git switch -c "$branch"
          sed -i "s/^channel = .*/channel = \"$latest\"/" rust-toolchain.toml
          sed -i "s/^rust-version = .*/rust-version = \"$minor\"/" Cargo.toml
          git commit -am "Bump pinned Rust to $latest"
          git push origin "$branch"
          gh pr create --base main --head "$branch" \
            --title "Bump pinned Rust to $latest" \
            --body-file .github/rust-bump-checklist.md
```

with `.github/rust-bump-checklist.md` (the PR body) being the checklist from
section 6. Agents never merge this PR; CI on all four platforms is the gate.

## 6. Monthly bump routine and checklist

Cadence: Rust releases every six weeks (Thursdays), point releases in between,
so most months the bump is either "1.N.x to 1.N.y" or a no-op (the workflow
exits quietly). Run it on a weekday after the release has settled for at least a
few days (the cron above is the 3rd). Manual run: Actions, "Rust toolchain
bump", "Run workflow".

If the automatic route is not wanted, the manual routine is the same: edit
`rust-toolchain.toml` and `rust-version`, then do the checklist on a branch.

On every bump PR, all of these must be green before the owner merges:

- [ ] `cargo fmt --all --check` (job `rustfmt`; rustfmt output can change).
- [ ] `cargo clippy --workspace --all-targets --locked` with `-D warnings` on
      **all four** `build-test` platforms (new lints often fire on one OS
      only, e.g. `cfg(windows)` code). Fix lints with the minimal mechanical
      change; do not add blanket `allow`s. If a new pedantic lint is truly
      noise, allow it in `[workspace.lints.clippy]` with a one-line reason.
- [ ] `cargo test --workspace --locked` on all four platforms, including the
      **Linux golden-image tests** (lavapipe, `VOXY_REQUIRE_GPU=1`). A pixel
      diff here after a bump means codegen or a dependency's float behaviour
      changed: investigate, do not regenerate goldens just to go green.
- [ ] **determinism-release** on all four platforms: the pinned easing and
      legacy tables must stay bit-identical (a rustc/LLVM change can reorder
      float work). `docs/design-graphs.md` quotes the Rust version this was
      verified on: update that line in the PR.
- [ ] `cargo-deny` job (licenses, bans, sources) plus `cargo xtask licenses
      --check` and `cargo xtask credits --check` (xtask is compiled by the new
      toolchain). Note the job runs `check licenses bans sources`, so it does
      not check advisories, although its name and `deny.toml` say it does (see
      `docs/progress.md`, Found along the way).
- [ ] `ofx-bindings` job (`cargo xtask bindgen --check`): checked-in bindings
      must be unchanged.
- [ ] The known macOS Intel audio flake is not a bump failure: read the log and
      say which it is (per `docs/ORCHESTRATION.md`). Never re-run blindly.
- [ ] Reviewer reads the Rust release notes and the clippy changelog for the
      new version (lints moved to `pedantic`, renamed, or newly msrv-aware).
- [ ] The PR touches only: `rust-toolchain.toml`, `Cargo.toml`
      (`rust-version`), `README.md`/`docs` version mentions, and the lint fixes.
      Dependency upgrades go in their own PR.
- [ ] Optional once a quarter: `cargo deny check advisories` locally (CI does
      not run it today) and a look at open `rust-canary` issues.

If the bump PR cannot be made green quickly, close it; the pin stays and
nothing is broken. That is the point of pinning.

## 7. Risks and costs

- Contributors without rustup 1.28 or newer get a one-time install step.
- `rust-version = "1.100"` raises the floor for anyone building from source on
  an older compiler (acceptable: the README told them to use current stable).
- A monthly PR to review; the canary may open issues. Both are cheap.
- The bump workflow needs a PAT secret (`BUMP_TOKEN`) for CI to start
  automatically on its PR; without it a human closes and reopens the PR.
- The first run on each runner image should be inspected: the composite
  action uses `bash` and `rustup` as preinstalled on GitHub-hosted runners
  (verify on Windows and macOS arm64 once; nothing here was run in CI).
- Pinning does not cover floating runner images (`windows-latest`,
  `macos-latest`); pin those separately if they ever break CI.

## 8. Owner decisions needed

1. Approve pinning at all (rust-toolchain.toml + composite action, option A)?
2. Version to pin: 1.100.1 after A1 merges (recommended), or a 1.99.x pin now?
3. `rust-version`: move with the pin (recommended) or keep a hand-kept floor?
4. Add the weekly non-blocking canary (stable + beta)? Add beta?
5. Monthly bump: automatic PR workflow (needs a `BUMP_TOKEN` secret to start
   CI) or manual checklist only?
6. Pin runner images too (separate follow-up)?
