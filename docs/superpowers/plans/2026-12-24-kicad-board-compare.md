# KiCad Board Compare Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `etchy old.kicad_pcb new.kicad_pcb` compares two KiCad boards layer by layer without a Gerber export, in the command line and the viewer.

**Architecture:** `etchy-convert` checks the board file with the existing `etchy-kicad` parser, has the installed KiCad plot a fixed list of layers and drills into a temporary folder, checks that nothing is missing, and hands the files to the existing board loader. The comparison in `etchy-core` is not changed.

**Tech Stack:** Rust, `etchy-kicad`, `kicad-cli` 9 or 10.

**Spec:** `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`, stage 2. Starts after stage 1 (#497) is merged.

## Global Constraints

- Everything in stage 1's Global Constraints still applies: `docs/superpowers/plans/2026-12-23-kicad-schematic-compare.md`.
- Layers plotted: the outline, every copper layer in the file, mask, paste and silkscreen. Plated and non-plated drills in separate files. User, courtyard, fabrication, adhesive, margin, drawing and comment layers are left out, and the report lists the ones that held something.
- Copper fill is used as saved. Never pass `--check-zones`.
- A copper zone with no saved fill is an error naming the zone, unless `--allow-unfilled-zones` is given. Keepouts are exempt.
- Both sides use the same KiCad and the same options.
- A native board against a Gerber pack, a schematic or a PDF is refused.
- A Gerber folder that also holds a `.kicad_pcb` is read exactly as before.

## What was tried

On KiCad 10.0.9 the two Mad_RP2040 boards plotted with a fixed layer list gave 13 layers, all named correctly, 10 of them changed. `unfilled_zone.kicad_pcb` plotted with exit 0 and no warning, with the zone's copper missing, so the zone check has to be etchy's own.

## Review Focus

1. Blind, buried and micro vias: KiCad writes one drill file per layer span. Each is compared under its own span, not merged or dropped. (Task 1)
2. The two revisions have different layer counts: the extra layers show as added or removed, not as an error. (Task 1)
3. A board outline in the file is open or missing: same behaviour as the Gerber pack KiCad would produce, with KiCad's warning shown. (Task 2)
4. Text using a font this computer doesn't have: KiCad substitutes it. The warning is shown, because silkscreen or copper text could differ from the real board. (Task 2)
5. Text variables such as `${REVISION}` come from the `.kicad_pro`: it is copied with the board, so they expand. (Task 2)

---

### Task 1: What a board should plot

**Files:** Create `crates/etchy-convert/src/board_plan.rs`. Modify `crates/etchy-kicad/src/lib.rs` only if a needed value is not public.

**Interfaces:** Consumes `etchy_kicad::{parse_with_limits, decode_tables, version_profile}`. Produces:

```rust
pub struct BoardPlan {
    pub layers: Vec<String>,            // KiCad's own names (F.Cu), in stack order, to plot
    pub left_out: Vec<String>,          // layers with content that are not plotted
    pub drill_spans: BTreeSet<(String, String)>, pub plated: bool, pub non_plated: bool,
    pub unfilled: Vec<UnfilledZone>,
}
pub struct UnfilledZone { pub net: String, pub name: String, pub layers: Vec<String> }
pub fn plan_board(bytes: &[u8]) -> Result<BoardPlan, ConvertError>;
```

A zone is unfilled when one of its copper layers has no `filled_polygon` and it is not a rule area. `left_out` lists a layer only if a graphic, text, footprint item or zone uses it.

- [ ] **Step 1: Write failing tests**: `lists_every_copper_layer_in_order` (Mad_RP2040: `F.Cu, In1.Cu, In2.Cu, B.Cu`), `renamed_layer_uses_kicads_own_name` (`fixtures/kicad7/renamed_layer.kicad_pcb`), `unfilled_zone_is_found` and `filled_zone_is_not` (the two fixtures), `keepout_is_exempt`, `zone_filled_on_one_of_two_layers_names_the_other`, `via_spans_are_listed` (`fixtures/kicad7/via_spans.kicad_pcb`), `left_out_layers_need_content`, `unknown_file_version_is_an_error`.
- [ ] **Step 2:** Run `cargo test -p etchy-convert board_plan`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again. Expected: all pass.
- [ ] **Step 5:** Commit `Work out what a KiCad board plots`.

### Task 2: Plotting and checking a board

**Files:** Create `crates/etchy-convert/src/board.rs`, `crates/etchy-convert/tests/board.rs`. Modify `crates/etchy-convert/tests/real_kicad.rs`, `crates/etchy-convert/src/bin/fake-kicad.rs`, `crates/etchy-convert/src/lib.rs`.

**Interfaces:** Consumes Task 1 and stage 1's `Tool`, `run`, `Cancel`, folder rules and temporary copy. Produces:

```rust
pub struct BoardOptions { pub allow_unfilled_zones: bool }
pub struct NativeBoard {
    pub files: Vec<(String, Vec<u8>)>,   // for etchy_core::board_from_bytes
    pub label: String, pub read_with: String,
    pub sources: Vec<PathBuf>, pub left_out: Vec<String>, pub warnings: Vec<String>,
}
pub fn load_board(path: &Path, tool: &Tool, options: &BoardOptions, cancel: &Cancel) -> Result<NativeBoard, ConvertError>;
```

Copy the board as `board.kicad_pcb`, with its `.kicad_pro` as `board.kicad_pro`, so both sides give the same file names. Run `pcb export gerbers --layers <plan> --output <dir>` and `pcb export drill --excellon-separate-th --output <dir>`. Then check: one non-empty file per planned layer; a drill file for each span and plating the plan expects; nothing unexpected apart from the `.gbrjob`. Anything missing is an error naming the layer. Apply the loaders' 100 MiB per file and 500 MiB total limits.

- [ ] **Step 1: Write failing tests** with the fake tool: `a_missing_layer_is_an_error` (names `In1.Cu`), `a_missing_drill_file_is_an_error`, `unfilled_zone_stops_before_kicad_runs`, `allowing_unfilled_zones_warns_and_names_them`, `design_folder_is_untouched`, `project_file_is_copied`, `tool_warnings_are_kept`, `never_refills` (no call contains `--check-zones`), `too_big_is_an_error`.
- [ ] **Step 2: Write real tests** in `real_kicad.rs`: `mad_rp2040_boards` (13 layers, 10 changed, `drill-pth` 0.25 mm from 208 to 222 holes, `drill-npth` 2.2 mm from 6 to 0 and 3.2 mm from 0 to 6), `board_against_itself_is_clean`, `via_spans_keep_their_layers`, `different_layer_counts`, and one for each fixture in `corpus/native/kicad/fixtures/`.
- [ ] **Step 3:** Run `cargo test -p etchy-convert --features test-tools --test board`. Expected: does not compile.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run it again, then `scripts/test-real-kicad.sh` for KiCad 9 and 10. Expected: all pass.
- [ ] **Step 6:** Commit `Plot KiCad boards and check the files`.

### Task 3: Command line

**Files:** Modify `crates/etchy-cli/src/{main.rs,circuit.rs}`, `README.md`, `docs/TRUST.md`, `CHANGELOG.md`. Create `crates/etchy-cli/tests/board_cli.rs`.

**Interfaces:** Consumes `load_board`. Adds the option `--allow-unfilled-zones`, refused for any other input.

Board files go through the normal board path, so every format, `--svg`, `--html`, the gates and waivers work. The tool's name and version, left-out layers and warnings are added to the report the way the `gate` result is; existing JSON fields keep their meaning and Gerber output does not change by a byte.

- [ ] **Step 1: Write failing tests** with the fake tool: `a_changed_board_exits_1`, `gates_work_on_native_boards`, `json_names_the_tool_and_left_out_layers`, `board_against_a_gerber_folder_is_refused`, `board_against_a_schematic_is_refused`, `unfilled_zone_exits_2_and_names_the_option`, `gerber_json_is_unchanged` (compare with the existing snapshot), `folder_with_a_board_file_reads_the_gerbers`.
- [ ] **Step 2:** Run `cargo test -p etchy-cli --test board_cli`. Expected: fails.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p etchy-cli`. Expected: all pass.
- [ ] **Step 5:** Commit `Compare KiCad boards from the command line`.

### Task 4: Viewer

**Files:** Modify `crates/etchy-gui/src/{main.rs,opening.rs,jobs.rs}`, `docs/design/GUI_SPEC.md`, `docs/REQUIREMENTS.md`, `CHANGELOG.md`.

A board opens as `LoadedSource::Board` with its KiCad warnings, so the canvas and every tool work unchanged. The warnings chip shows the KiCad version and the layers left out. An unfilled zone gives the error with an `Open anyway` button for that load only. Picking a `.kicad_pcb` in Browse opens the board. If its folder also holds Gerbers, a `Use the Gerbers in this folder` button is offered.

- [ ] **Step 1: Write failing tests**: `picked_board_opens_itself`, `board_beside_gerbers_offers_them`, `siblings_offer_boards_only`, `open_anyway_applies_to_one_load`, `reload_watches_board_and_project`, `native_against_gerbers_is_refused`.
- [ ] **Step 2:** Run `cargo test -p etchy-gui`. Expected: the new tests fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again, with the wasm and Windows checks. Expected: all pass.
- [ ] **Step 5:** Open the Mad_RP2040 pair in the viewer and look at a screenshot. Expected: 13 layers with the right names.
- [ ] **Step 6:** Commit `Open KiCad boards in the viewer`.
