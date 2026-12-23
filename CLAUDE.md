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

**Status (2026-12-23):** v0.3.1 is prepared (tag pending): reload on file change,
a PDF DPI setting, fuzz fixes and the Windows shortcut icon. v0.3.0 was released
2026-11-23. Next is v0.4.0, a small opening window and faster loading. Comparing
KiCad and Altium designs directly is planned for v0.5.0.

## Decisions that constrain the work (from `docs/PRODUCT_DISCOVERY.md`)

- **Audience:** open-source community. **Core job:** fast "what changed?".
- **Surfaces:** CLI/CI-first; native **egui** GUI second (both in M1).
- **Diff:** per-layer polygon boolean (`added=B−A`, `removed=A−B`) → SVG overlay +
  heatmap + magnitudes (area, region count) from ONE computation.
- **Same-board revisions only** — fixed-point absolute coords, no auto-align; fail
  loud on mismatch.
- **Trust bar is top-tier: no silent misses.** Golden corpus + property + fuzz
  tests; fail-loud over wrong-but-quiet.
- **Inputs:** Gerber RS-274X/X2, Excellon, schematic PDF (pixel). Planned for 0.5.0:
  KiCad schematics and Altium projects compared as circuits (parts, values, nets),
  and KiCad boards, by running the KiCad or altium_monkey the user has installed —
  see `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`. The
  built-in KiCad board reader (`docs/design/native-cad-ingestion/`) comes later.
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
| `etchy-kicad` | bounded `.kicad_pcb` S-expression parser (for the later built-in board reader). |
| `etchy-circuit` | parts and nets: model, comparison, rebuild check, reports (0.5.0 work in progress). **Pure logic**: no files, processes or printing. |
| `etchy-convert` | finds and runs the user's KiCad, and checks what it returns (0.5.0 work in progress). Native only, never in the web build. |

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
Current front: the opening window and faster loading (0.4.0, #389); then comparing KiCad schematics
(0.5.0, `docs/superpowers/plans/2026-12-23-kicad-schematic-compare.md`); WSLg clicks (#203).
v0.3.1 is prepared and v0.3.0 is released (2026-11-23); the container is on ghcr and the repo is public.
