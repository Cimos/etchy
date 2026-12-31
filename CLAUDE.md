# CLAUDE.md — etchy

Project context for Claude Code sessions (incl. WSL). Before substantive work
read **`docs/REQUIREMENTS.md`** (the consolidated numbered requirements with
status) and, for viewer work, **`docs/design/GUI_SPEC.md`** (the locked UI
behaviour spec). `docs/PRODUCT_DISCOVERY.md` / `docs/ROADMAP.md` /
`docs/DEVELOPER_GUIDE.md` carry the why, the sequencing, and the architecture.

## What etchy is

A fast, trustworthy, open-source **PCB visual + geometric diff** tool, written
ground-up in **Rust**. Successor to the Python tool gerber-diff (frozen at
`Cimos/Gerber-Diff-Tool` v0.11). `etchy old/ new/` → crisp SVG overlay + change
heatmap + JSON magnitudes, on any Gerber/Excellon fab pack.

**Status (2027-01-01):** v0.9.7 is released: KiCad and Altium schematics
compared by parts, values and nets, through installed tools, with changes shown on the drawn
schematic sheet, and KiCad boards with or without KiCad.

## Decisions that constrain the work (from `docs/PRODUCT_DISCOVERY.md`)

- **Audience:** open-source community. **Core job:** fast "what changed?".
- **Surfaces:** CLI/CI-first; native **egui** GUI second (both in M1).
- **Diff:** per-layer polygon boolean (`added=B−A`, `removed=A−B`) → SVG overlay +
  heatmap + magnitudes (area, region count) from ONE computation.
- **Same-board revisions only** — fixed-point absolute coords, no auto-align (one exception: a single board on a panel, see `docs/TRUST.md`); fail
  loud on mismatch.
- **Trust bar is top-tier: no silent misses.** Golden corpus + property + fuzz
  tests; fail-loud over wrong-but-quiet.
- **Inputs:** Gerber RS-274X/X2, Excellon, schematic PDF (pixel), and from 0.5.0
  KiCad schematics and Altium projects compared as circuits (parts, values, nets),
  and KiCad boards, by running the KiCad or altium_monkey the user has installed —
  see `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`. The
  built-in KiCad board reader (`docs/design/native-cad-ingestion/`) is used if there is no suitable KiCad.
  **Non-goals:** IPC-2581/ODB++, DRC, judging whether a change is correct, prices
  or stock, KiCad against Altium. Hold this line — don't drift into an
  ECAD-review tool.
- **Distribution:** static CLI binaries + distroless container; desktop viewer as
  .msi / .dmg / .AppImage / .deb, plus a Homebrew tap and winget. Not pip.

## Layout

| Crate | Role |
|---|---|
| `etchy-core` | engine: parse → resolve → polygonize → diff → measure → render. **Pure logic** (no I/O policy). |
| `etchy-cli` | binary `etchy` — primary CLI/CI surface. Exit codes: 0 no diff · 1 diff · 2 error. |
| `etchy-gui` | native egui viewer (separate binary; never compiled headless). |
| `etchy-pdf` | schematic-PDF pixel diff (feature-gated; uses pure-Rust `hayro`). |
| `etchy-kicad` | reads and draws `.kicad_pcb` files without KiCad, and lists the objects that changed. |
| `etchy-circuit` | parts and nets: model, comparison, rebuild check, reports. **Pure logic**: no files, processes or printing. |
| `etchy-pack` | reads boards from zips and from files in memory, for the CLI and the viewer (also web). |
| `etchy-convert` | finds and runs the user's KiCad or altium_monkey, and checks what it returns. Native only, never in the web build. |

## Conventions

- `etchy-core` stays pure: no `println!`, no `process::exit`, no path policy.
- Geometry is fixed-point (deterministic diffs).
- Permissive deps only — `deny.toml` blocks copyleft; `cargo deny check` before adding one.
- The crate stack used by this workspace (`i_overlay`, `gerber_parser`, `eframe`,
  `hayro`, `serde_json`, `i_triangle`, `rayon`, and `proptest`) is recorded in
  `Cargo.lock`; see `docs/DEVELOPER_GUIDE.md` for the current architecture.
- Build/test/run + WSL setup: `CONTRIBUTING.md`.

## Next work

See `docs/ROADMAP.md` "Where we are" and `docs/REQUIREMENTS.md` for statuses.
KiCad and Altium designs shipped in 0.5.0 (
`docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`). 0.6.0 shows
changes on the schematic sheet, 0.7.0 compares release zips, 0.8.0 a single board
with one on a panel, and 0.9.0 KiCad boards without KiCad. Open: WSLg clicks (#203).
v0.9.7 is released (2027-01-01); the container is on ghcr and the repo is public.
