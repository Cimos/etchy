![etchy — fast, trustworthy PCB visual + geometric diff](assets/brand/png/etchy-banner-1280x320.png)

# etchy

**See what changed between two revisions of a PCB, before you order it.** Give etchy the old and the new Gerbers, or
two KiCad or Altium designs. It shows what was added and removed on every layer, and measures it.

![Two revisions of a board in the etchy viewer, with added copper in green and removed copper in red](site/assets/example/etchy-mad-rp2040-overview.png)

- **Gerber, drill and placement files** from KiCad, Altium, Eagle and others, as folders or zips
- **KiCad** boards and schematics, and **Altium** projects and release zips
- **Desktop viewer**, command line, and a **GitHub Action** that comments on pull requests
- Runs on your own computer: no account, no upload, no usage data
- Free and open source (MIT or Apache-2.0)

```sh
winget install Cimos.etchy                  # Windows
brew install --cask cimos/etchy/etchy       # macOS, Apple Silicon
```

Linux packages, command-line archives and a container are on the
[release page](https://github.com/Cimos/etchy/releases/latest). Guides:
[compare Gerber files](https://cimos.github.io/etchy/compare-gerber-files.html) ·
[compare KiCad files](https://cimos.github.io/etchy/kicad-pcb-diff.html) ·
[compare Altium releases](https://cimos.github.io/etchy/altium-compare.html) ·
[docs](https://cimos.github.io/etchy/docs.html)

> **Status: v0.9.7.** etchy would rather stop with an error than miss a change. What it can't do is
> written down in [`docs/TRUST.md`](docs/TRUST.md). It is the successor of
> [gerber-diff](https://github.com/Cimos/Gerber-Diff-Tool), which is frozen at v0.11.

## Quickstart

```sh
etchy old/ new/                       # terminal summary; exit 0 = no diff, 1 = diff, 2 = error
etchy old.zip new.zip                 # zips of Gerbers or of a KiCad project
etchy old/ new/ --html diff.html      # a single self-contained HTML report
etchy old/ new/ --svg out/            # one SVG overlay per changed layer
etchy old/ new/ --format json         # machine-readable magnitudes (schema v1)
etchy old/ new/ --quiet               # no text, only the exit code
```

**Try it right now** — the repo ships two revisions of a real board (the open
[Mad_RP2040](https://github.com/Cimos/Mad_RP2040), Gerbers + Excellon drills):

```sh
etchy crates/etchy-gui/assets/demo/old crates/etchy-gui/assets/demo/new --html diff.html
# 10 of 13 layers changed; +213.29638 / -448.70036 mm² (967+/863- regions)
# Open diff.html to see every overlay
```

Diff two committed revisions straight from git, no checkout:

```sh
etchy v0.11 HEAD fab/                 # <refA> <refB> [subdir]
etchy main HEAD hw/board.kicad_pcb    # a KiCad board, without KiCad
```

Gate CI on the **magnitude** and **location** of change:

```sh
# exit 1 only if copper changed by more than 0.5 mm²; silkscreen churn is ignored
etchy old/ new/ --gate-layers copper --fail-on-area 0.5
```

A change in a drill layer's hole or slot counts per tool size is a diff too
(exit 1), even when the drilled geometry is identical — say a hole drilled
twice at one spot. It fails any gate that includes that drill layer, whatever
the thresholds.

**Waivers** accept a known change, such as a bumped date code, so the gate still
passes. A waiver is a box in board mm on one layer, with a required reason:

```toml
# waivers.toml — pass with: etchy old/ new/ --waivers waivers.toml
[[waiver]]
layer = "top-silk"
box = [10.0, 5.0, 30.0, 9.0]   # x_min, y_min, x_max, y_max in mm, the board's own coordinates
reason = "date code bumped each revision"
```

A changed region is waived only if it lies **entirely** inside a box; a partial
overlap stays a failure and is named as one. The gates and the exit code count only
unwaived changes, but every output still lists the waived regions with their
count, area and reason. A waiver that matches nothing is reported as stale;
`--fail-on-stale-waivers` makes that exit 1. Waivers cover changed geometry
only; a drill hole-count change still fails the gate.

**Every pull request gets a comment with what changed on the board.** The runner needs no KiCad. Recipe:
[`docs/ci-recipes/etchy-pr-diff.yml`](docs/ci-recipes/etchy-pr-diff.yml).

```yaml
      - uses: actions/checkout@v4
      - uses: Cimos/etchy@v0.9.7
        with:
          path: hardware/board.kicad_pcb   # or a folder with Gerbers
          comment: true
          fail-on-diff: "false"
```

The job grants `pull-requests: write`; etchy supplies its own token and posts a
sticky per-layer table (added / removed mm² and region counts). Two folders or files are compared with
`old` and `new` instead of `path`.

**History over a git range** — `etchy log` walks the commits that touch the fab
pack and prints, per commit, which layers changed and by how much (no checkout;
`--format md|json` too; exit 1 if any commit changed a layer):

```sh
etchy log v0.1.0..HEAD fab/   # newest first, each commit vs its first parent
etchy log v0.1.0..HEAD hw/board.kicad_pcb   # a KiCad board, with the parts and tracks that changed
```

**PDF diff** — schematic PDFs get a page-by-page pixel diff (builds with
`--features pdf`; release binaries ship it on):

```sh
etchy old.pdf new.pdf --out overlays/   # per-page table + one overlay PNG per page
etchy old.pdf new.pdf --dpi 300         # crisper rasterization (default 150 DPI)
```

**KiCad schematics** — compared as a circuit, not as a picture: which parts,
values and nets changed. Moving a symbol is not a change; a pin on another net
always is (needs KiCad 9 or 10 installed):

```sh
etchy old/main.kicad_sch new/main.kicad_sch   # or the .kicad_pro
```

```text
NETS (2)
! 3V3_IMU    lost U4.8, gained U7.3, gained C41.1 (new part)
! GND        gained C41.2 (new part)
RENAMED NETS (1)
= SPI1_CK    now SPI1_SCK
PARTS (2)
~ R12        value 10k -> 100k
+ C41        100nF, 0402: 1 on 3V3_IMU, 2 on GND
```

etchy runs your own `kicad-cli` on a copy, so the design folder is not touched. Set
`ETCHY_KICAD_CLI` to its full path if it isn't found. `--format json|md` and `--html`
work here too.

**KiCad boards** — compared layer by layer with no Gerber export first, with a list of the changed footprints, pads, tracks,
vias and zones. Every output, gate and waiver works as for Gerbers:

```sh
etchy old/main.kicad_pcb new/main.kicad_pcb
```

You don't need KiCad for this: etchy reads boards of KiCad 6 to 10 by itself, and names what it can't draw. If KiCad 9
or 10 is installed, that plots the outline, all copper, mask, paste, silkscreen and the drills instead. Then etchy
checks that every track, via, pad, filled area and hole of the file is there, and
stops if one is missing. Copper areas are used as saved: one that was never filled is
an error, unless you give `--allow-unfilled-zones`. KiCad 10 also fills the zones of a copy
again, and if that changes the copper, the result says that the fill is out of date, on which
layers and by how much. `--fail-on-stale-fill` makes that exit 1.
Without KiCad 10 this can't be checked, also in a GitHub Action, and etchy warns about it: fill all zones
(press B in KiCad) before you save a board.
Keep the `.kicad_pro` beside the board: this check needs its design rules. Drawing layers are left out, and the
report names them. A board can't be compared with a folder of Gerbers.

**Altium projects** — the same comparison for two `.PrjPcb` files:

```sh
etchy old/board.PrjPcb new/board.PrjPcb
```

This needs no Altium. It needs Python 3 with
[altium_monkey](https://pypi.org/project/altium-monkey/), a separate package under the
AGPL that etchy does not include:

```sh
python3 -m venv ~/altium-monkey
~/altium-monkey/bin/pip install altium-monkey
export ETCHY_ALTIUM_PYTHON=~/altium-monkey/bin/python
```

If the design has its board beside it, etchy also checks that schematic and board join the
same pins, and names those that they don't. That is a warning and no change.

**On the sheet** — in the desktop viewer, click a change in a schematic to see it on the
sheet, old beside new. Your own KiCad or altium_monkey draws the sheet, and etchy rings the
pins that a net lost or gained.

**Release zips** — in the desktop viewer, open two zips as Altium releases them, with every variant, the
board and its panel. etchy compares the Gerbers that belong together, says which they are, and lists
what one release has and the other does not. If one release has only a panel, etchy finds the
single board on it, cuts it out and compares that. It says why that is the board and what the cut can't show.

What a schematic comparison can and can't see is in [`docs/TRUST.md`](docs/TRUST.md#schematics).

## Install

- **From source** — `cargo install --path crates/etchy-cli` (needs a Rust toolchain).
- **Container** (headless CLI, distroless, ~11 MB):

  ```sh
  docker pull ghcr.io/cimos/etchy:v0.9.7
  docker run --rm -v "$PWD:/work" ghcr.io/cimos/etchy:v0.9.7 --format summary /work/old /work/new
  ```

  Or build it yourself with `docker build -t etchy .`.

- **Prebuilt binaries** — `etchy-cli-…` archives for Linux (x86_64 and ARM64,
  from v0.3.0), macOS (Apple Silicon and Intel) and Windows,
  plus a `SHA256SUMS` file, are on the [Releases](../../releases) page.
  From v0.3.0, releases also have signed build provenance for every asset and
  the container image, plus CycloneDX SBOMs (`etchy-{cli,viewer}-<tag>.cdx.json`).
  `SHA256SUMS` only shows a download is intact; to check it came from etchy's
  release workflow, run `gh attestation verify <file> --repo Cimos/etchy`
  (`oci://ghcr.io/cimos/etchy:<tag>` for the image).

The **desktop viewer** is a separate binary — `etchy-gui <old> <new>` — with a
changed-first layer list, Overlay / Old / New / Split / Swipe modes, pan /
zoom / fit, a settings panel, an Open-A / Open-B loader (folder, `.zip`, or
drag-and-drop), and a Help menu. `etchy-gui <dir|zip>` opens one Gerber set on
its own, with no diff, for a first look at fresh fab output; opening or dropping
an old revision onto it turns it into a normal diff. The [web viewer](https://cimos.github.io/etchy/online.html) does the same in a browser, and your files stay on your computer.

**Install the viewer** from the [Releases](../../releases) page: `etchy-viewer-…`
as a Windows `.msi`, a macOS `.dmg` (Apple Silicon), or a Linux `.AppImage` /
`.deb`. The installers also put the `etchy` command-line tool on your PATH
(not the AppImage). On Windows, `winget install Cimos.etchy` also works, and
on macOS `brew install --cask cimos/etchy/etchy`. The
installers are not code-signed yet, so Windows SmartScreen and macOS Gatekeeper
ask once before the first run.

## What it does

- **Visual + geometric diff** of Gerber (RS-274X/X2), Excellon drill, and
  pick-and-place (centroid) revisions: a per-layer polygon boolean diff
  (`added = B − A`, `removed = A − B`) yields a resolution-independent **SVG
  overlay**, a self-contained **HTML report**, and **magnitudes** (changed area
  mm², region count) — all from one computation. Moved / rotated / added / removed
  **components** diff as placement markers.
- **CLI / CI-first:** exit codes, per-layer thresholds, git-refs, JSON (schema v1),
  a GitHub Action + Markdown PR summary; the egui viewer is the second surface.
- **Same-board revisions only** — fails loud on mismatched boards, never a garbage
  diff. **Trustworthy:** a golden corpus plus property and fuzz tests, and no
  silent misses — see [`docs/TRUST.md`](docs/TRUST.md).
- Ships as small **static binaries** and a **distroless container**.

**Non-goals:** DRC and IPC-2581 / ODB++ ingestion. (Pick-and-place is diffed as
*placement geometry* — where parts sit — not a parts list.)

**Planned:** a built-in KiCad board reader ([#122](../../issues/122)).

## Using etchy?

etchy sends no usage data, so the only way to know who uses it is to be told. Say hello or ask a question in
[Discussions](https://github.com/Cimos/etchy/discussions), and report bugs in
[Issues](https://github.com/Cimos/etchy/issues). Please don't attach confidential boards.

## Documentation

- [`docs/TRUST.md`](docs/TRUST.md) — the trust model + limitations: what etchy guarantees, and what it deliberately doesn't do.
- [`docs/ci-recipes/etchy-pr-diff.yml`](docs/ci-recipes/etchy-pr-diff.yml) — drop-in GitHub Action recipe for gating a PR on a board diff.
- [`docs/ci-recipes/gitlab.md`](docs/ci-recipes/gitlab.md) — the same for GitLab CI: a `.gitlab-ci.yml` job that gates a merge request and posts the summary as an MR note.
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — phased plan to 1.0.
- [`docs/DEVELOPER_GUIDE.md`](docs/DEVELOPER_GUIDE.md) — architecture + the verified Rust crate stack.
- [`docs/PRODUCT_DISCOVERY.md`](docs/PRODUCT_DISCOVERY.md) — the requirements interview behind every decision.
- [`deploy/SETUP.md`](deploy/SETUP.md) — stand up the hosted web demo + feedback widget on a new machine.

## Workspace

| Crate | Role |
|---|---|
| `etchy-core` | the engine: parse → resolve → polygonize → diff → measure → render |
| `etchy-cli` | binary `etchy` — the primary CLI/CI surface |
| `etchy-gui` | native egui viewer (separate binary; never compiled in headless builds) |
| `etchy-pdf` | schematic-PDF pixel diff (feature-gated; keeps the pure-Rust hayro PDF stack out of the core) |
| `etchy-circuit` | compares parts and nets |
| `etchy-pack` | reads zips |
| `etchy-convert` | reads schematics and boards by running the user's KiCad or altium_monkey |

## License

Dual-licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE)
at your option.
