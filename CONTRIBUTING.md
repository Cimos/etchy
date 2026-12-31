# Contributing / Development setup

etchy is Rust. The recommended dev environment is **Linux or WSL2** (Rust builds
are fastest there and the CI Linux target is the distribution target).

## WSL2 setup (recommended)

1. **Clone inside the WSL filesystem — NOT `/mnt/c`.** Building on the mounted
   Windows drive is slow (cross-filesystem I/O) and causes permission + line-ending
   problems.
   ```bash
   mkdir -p ~/git && cd ~/git
   git clone git@github.com:Cimos/etchy.git   # or https://github.com/Cimos/etchy.git
   cd etchy
   ```
2. **Install Rust** via rustup (the repo pins `stable` + rustfmt + clippy in
   `rust-toolchain.toml`, so the right toolchain is selected automatically).
   **MSRV:** Rust 1.88 for `etchy-core` / `etchy-cli` / `etchy-kicad` /
   `etchy-circuit` / `etchy-pack` / `etchy-convert`; 1.92 for `etchy-gui`, `etchy-pdf` and any
   `--features pdf` build. The CI `msrv` job checks both against the `rust-version` in the
   manifests — bump them together if a dependency raises the floor:
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   source "$HOME/.cargo/env"
   ```
3. **Build + test:**
   ```bash
   cargo build --workspace
   cargo test  --workspace
   cargo run -p etchy-cli -- --version
   ```

## System packages (Linux/WSL), by milestone

The core and PDF crates use pure Rust dependencies. The desktop GUI needs system
display and graphics libraries on Linux:

- **GUI (`etchy-gui`, eframe/egui — M1):** X11/Wayland + GPU libs, e.g. on
  Debian/Ubuntu: `libxkbcommon-dev libwayland-dev libxcb1-dev libgl1-mesa-dev`.
  Under WSL2 on Windows 11, **WSLg** provides the display — the native viewer runs
  in WSL with no extra X server.
- **Test boards (Spike 1 / corpus):** `kicad-cli` to plot public KiCad demo boards
  to Gerbers, e.g. `sudo apt install kicad`, then
  `kicad-cli pcb export gerbers -o out/ board.kicad_pcb`.
- **PDF path (`etchy-pdf`, hayro):** **pure Rust — no system packages, no C++
  toolchain, no `libpdfium`.** Build it with `--features pdf` (release binaries
  and the container ship it on). It raises that crate's MSRV to 1.92; it's
  feature-gated, so the core build is unaffected.

## Conventions

- `etchy-core` is pure logic — no `println!`, no `process::exit`, no file-path
  policy. CLI/GUI own I/O and presentation.
- Geometry is **fixed-point** (deterministic diffs). See DEVELOPER_GUIDE.
- **No silent misses:** parsers/engine fail loud rather than emit a wrong-but-quiet
  diff. Add property tests (`diff(A,A)=∅`, symmetry) + fuzz the parsers.
- **Permissive-only deps** — `deny.toml` blocks GPL/AGPL/LGPL. Run `cargo deny check`
  before adding a dependency.
- Dual-licensed `MIT OR Apache-2.0`; contributions are under the same.

## Before pushing

```bash
cargo fmt --all
FEATURES=etchy-convert/test-tools,etchy-cli/test-tools
cargo clippy --workspace --all-targets --features $FEATURES -- -D warnings
cargo test  --workspace --features $FEATURES
```

`test-tools` builds a stand-in for `kicad-cli` that fails in chosen ways, and one for
altium_monkey, which needs Python 3 with its `venv` module. Tests that use them are left
out without the feature.

Changes to schematics or KiCad boards also need a run against real KiCad. This one runs KiCad 9 and 10 in
their own container images, as CI does:

```bash
rustup target add x86_64-unknown-linux-musl
scripts/test-real-kicad.sh
```

With a KiCad on your computer, `ETCHY_TEST_KICAD=1 cargo test -p etchy-convert --test
real_kicad --test real_kicad_boards` uses that one, and fails if it finds none. `ETCHY_KICAD_CLI` picks the
program, and `ETCHY_KICAD_DEMOS` may name KiCad's demo folder to read every schematic
and board in it too. `ETCHY_KICAD_TEMPLATES` names its templates if they are not in
`/usr/share/kicad/template`. The cases are described in
[`corpus/native/kicad/schematics/README.md`](corpus/native/kicad/schematics/README.md).

Altium changes need a run against the real altium_monkey, on the example projects of a
checkout of it. That does not run in CI, and nothing from it may be added here (it is
AGPL):

```bash
ETCHY_ALTIUM_PYTHON=~/altium-monkey/bin/python ETCHY_TEST_ALTIUM=~/altium_monkey \
  cargo test -p etchy-convert --features test-tools --test real_altium
```

One of these tests draws every two things that a bus or harness can meet and compares what
altium_monkey joins with `crates/etchy-convert/src/altium_joins.txt`, which is the list that
etchy goes by. For a new version of altium_monkey, or a new drawing in
`src/testing/joins.rs`, set `ETCHY_WRITE_JOINS=1` to write the list anew, and then once more
with `cargo test -p etchy-convert --lib altium_joins` to write the table in `docs/TRUST.md`.
Look at every line that changes.

Another one draws random designs, works out which pins belong together from how each was
made, and compares that with altium_monkey for every design that etchy accepts. After a
change to `src/altium_rule.rs`, run more of them, such as
`ETCHY_RANDOM_DESIGNS=1000..6000`. A design is drawn from its number, so one that fails can
be drawn again.

`committed_corpus_matches_ground_truth` skips unless the gitignored golden
corpus is generated; CI generates it and sets `ETCHY_REQUIRE_CORPUS=1` so it
fails instead. To run it locally the same way, see
[`corpus/README.md`](corpus/README.md#harness).

## Cutting a release

A release *is* a pushed tag: `.github/workflows/release.yml` fires on `v*`, builds
the CLI for five targets (Linux x86_64 and aarch64, macOS x86_64 and aarch64,
Windows x86_64) and the viewer installers with `--features pdf`, and attaches the assets, two CycloneDX SBOMs and `SHA256SUMS` to the GitHub Release,
with a signed build provenance attestation over all of them
(`.github/workflows/container.yml` attests the ghcr image). A tag with a `-` in
it (`v0.1.0-rc1`) publishes as a pre-release. Before pushing the tag:

1. **Cut the CHANGELOG section.** Move everything under `## [Unreleased]` in
   [`CHANGELOG.md`](CHANGELOG.md) into a new `## [X.Y.Z] - YYYY-MM-DD` heading,
   leave `[Unreleased]` empty for the next cycle, and update the compare links at
   the bottom of the file. A tag with no changelog section of its own is an
   unfinished release — this step is what keeps the two from drifting.
2. Bump `version` under `[workspace.package]` in the root `Cargo.toml` and commit
   the refreshed `Cargo.lock`.
3. Refresh the README, CI recipes and versioned report snapshots in the same
   release PR, but not the site: it deploys on merge, before the files exist. Then run `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets -- -D warnings`, and
   `cargo test --workspace`.
4. Review and merge the release PR. Then `git tag vX.Y.Z && git push origin vX.Y.Z`
   and check the workflow attached the archives, installers, SBOMs and
   `SHA256SUMS`. Download one asset and run
   `gh attestation verify <file> --repo Cimos/etchy`, then
   `gh attestation verify oci://ghcr.io/cimos/etchy:vX.Y.Z --repo Cimos/etchy`.
5. After the assets are published, open a PR with the site's install commands and
   release notes, update the Homebrew tap and submit the winget manifest PR. If
   GitHub cancels the macOS job for lack of a machine, rerun the failed jobs.

See [`docs/ROADMAP.md`](docs/ROADMAP.md) for what to build next and
[`docs/DEVELOPER_GUIDE.md`](docs/DEVELOPER_GUIDE.md) for the architecture and
current crate stack.
