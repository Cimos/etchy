# Changes on the sheet: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Click a changed net or part in the viewer's list and see it marked on the schematic sheet, drawn by the user's own KiCad or altium_monkey.

**Architecture:** `etchy-convert` reads where pins, wires and labels are and has the tool draw each sheet as SVG. `etchy-circuit` follows the wires, checks them against the nets in the list and decides what may be marked; it is pure. `etchy-gui` turns the SVG into pixels and draws the marks over it.

**Tech stack:** Rust, egui/eframe 0.34, `resvg` 0.50.0 (viewer only), KiCad 9/10 `kicad-cli`, altium_monkey 2026.11.26.

**Spec:** `docs/superpowers/specs/2026-12-26-changes-on-the-sheet-design.md`

## Global constraints

- Rust 1.88 for `etchy-circuit` and `etchy-convert`, 1.92 for `etchy-gui`. Permissive licences only; `cargo deny check` passes.
- `etchy-circuit` stays pure: no files, processes or printing.
- The list's result and speed do not change. Drawing starts after the list is on screen.
- A ring is drawn only on a proven pin. No proof: box the part and say "pin 1 of R7 could not be placed for certain".
- Signs always go with colours: red `-`, green `+`, amber `~`.
- The tool gets only files etchy has read, in a private folder. Nothing in the design folder is written.
- The web build has none of this and still builds.
- Each task is one pull request, merged when CI is green. Commit titles are at most eight words.

## Review focus

1. A mirrored **and** rotated symbol: rings are on its pins (task 3, KiCad confirms each position).
2. A design edited and saved while its sheet is being drawn: the drawing belongs to the old list and is dropped (task 6).
3. A sheet used several times: the ring is on the drawing with that use's part numbers (task 4).
4. A net such as GND with hundreds of pins on many sheets: only changed pins are ringed, and stepping sheets stays quick (task 6).
5. A design whose tool can't draw (KiCad fails, times out or is cancelled): the list stays, with one line that says why (tasks 4 and 6).

## Files

| File | Role |
|---|---|
| `crates/etchy-circuit/src/sheet.rs` (new) | Placed pins, wires and names; following wires; the checks |
| `crates/etchy-circuit/src/marks.rs` (new) | What each row of the list marks, per revision and sheet |
| `crates/etchy-convert/src/kicad_places.rs` (new) | Places from a KiCad sheet file |
| `crates/etchy-convert/src/draw.rs` (new) | The plain copy, running the tool, matching drawings to sheets |
| `crates/etchy-convert/src/altium_places.rs` (new) | Places from an Altium sheet, from what `altium_sheet.rs` reads |
| `crates/etchy-gui/src/drawing.rs` (new) | SVG to pixels, with limits |
| `crates/etchy-gui/src/sheetview.rs` (new) | The sheet beside the list |

`sheet.rs` is in `etchy-circuit`, not in `etchy-convert` as the spec's table has it, because the checks are pure and
KiCad and Altium share them.

---

### Task 0: Split the viewer's main file (#332)

**Files:** Modify `crates/etchy-gui/src/main.rs` (12,090 lines). Create in the same folder: `keys.rs` (input presets, key
bindings, keymap), `theme.rs` (colours, `Theme`, `chrome`, `brand_visuals`), `settings.rs`, `layers.rs` (groups, visibility, focus),
`sources.rs` (loading, drops, labels, command line), `camera.rs` (camera, split and swipe, screen and board coordinates, framing),
`measure.rs`, `tess.rs` (caches), `widgets.rs` (buttons, icons, chips), `panels.rs` (the panel half of `ViewApp`), `tests.rs`.

**Interfaces:** Produces the same items, `pub(crate)`, brought back into scope in `main.rs` with `use`. No signature changes.

- [ ] Record the test names: `cargo test -p etchy-gui --all-features -- --list | sed 's/.*:://' | sort > before.txt`
- [ ] Move the code. Only visibility, `use` lines and `mod` lines may differ.
- [ ] Prove that nothing else changed: the sorted lines of all files, without `pub(crate)`, `use`, `mod` and blank lines, equal those of the old `main.rs`.
- [ ] The test list is the same as `before.txt`, all pass, clippy and the web build are clean.
- [ ] Commit "Split the viewer's main file into modules".

### Task 1: Follow wires and prove pins

**Files:** Create `crates/etchy-circuit/src/sheet.rs`. Modify `crates/etchy-circuit/src/lib.rs`.

**Produces:**

```rust
pub type Point = (i64, i64);              // the design tool's own smallest unit, y down
pub struct Sheet {
    pub id: String,                       // KiCad: sheet path as in SheetTree::paths. Altium: file and channel
    pub name: String,
    pub page: Option<(f64, f64)>,         // mm
    pub units_per_mm: f64,
    pub symbols: Vec<PlacedSymbol>,
    pub wires: Vec<Vec<Point>>,
    pub junctions: Vec<Point>,
    pub names: Vec<PlacedName>,
    pub sub_sheets: Vec<PlacedSheet>,
}
pub struct PlacedSymbol { pub part: String, pub min: Point, pub max: Point, pub pins: Vec<PlacedPin> }
pub struct PlacedPin { pub number: String, pub at: Point, pub hidden: bool, pub joins_by_name: bool }
pub struct PlacedName { pub text: String, pub at: Point, pub kind: NameKind }
pub enum NameKind { Local, Global, Port }   // Global also for power symbols; Port for hierarchical labels, sheet pins, Altium ports
pub struct PlacedSheet { pub id: String, pub name: String, pub min: Point, pub max: Point }

pub struct Traced { /* private */ }
pub enum Place { Proven { at: Point, hidden: bool }, Unproven { symbol: usize }, Absent }
pub fn trace(sheet: &Sheet, circuit: &Circuit) -> Result<Traced, String>;   // Err: why the sheet has no marks
impl Traced {
    pub fn place(&self, pin: &Pin, net: &str) -> Place;
    pub fn wires(&self, net: &str) -> Vec<usize>;       // places in Sheet::wires
}
```

**Rules that the tests don't fix alone:**

- Points join when equal. A wire joins its own points, whatever ends on one of its segments, and another wire at a shared
  end. Two wires that only cross join if a junction is there. Names of the same kind and text on one sheet join.
- `trace` fails if one joined group has pins of two nets ("D17.1 and D18.1 meet on the sheet and are on two nets"), or a
  visible pin whose net has other pins touches nothing ("R7.1 touches nothing at the place etchy has for it").
- Proof: the group has another pin of the net, or a fitting name. `Global` fits if it equals the net. `Local` and `Port`
  fit if they equal the net or its last `/` part.
- A pin number at several places is proven only if exactly one of them has proof. A hidden pin that joins by name is proven if all
  other pins of its symbol are.

- [ ] Write failing tests, one design each: `a_wire_in_a_t_joins`, `crossing_wires_do_not_join_without_a_junction`,
  `same_labels_join`, `a_turned_symbol_is_not_proven` (two-pin part, each pin on its own label, pins swapped: both `Unproven`),
  `pins_of_two_nets_stop_the_sheet`, `a_floating_pin_stops_the_sheet`, `a_hidden_power_pin_does_not_float`,
  `one_number_in_two_places_needs_one_proof`, `a_local_label_in_a_sub_sheet_fits_the_long_name` (`Row0` fits `/Keys/Row0`, not `/Keys/Row01`),
  `a_lone_pin_on_no_net_is_fine`.
- [ ] Run `cargo test -p etchy-circuit sheet`: they fail to compile.
- [ ] Implement with union-find; segments sorted so that a sheet of 20,000 wires takes under 100 ms (test `a_large_sheet_is_quick`, debug limit 2 s).
- [ ] Property test `a_wrong_place_is_never_proven`: a random proven sheet, one symbol turned, mirrored or moved by a grid step. No pin of
  it is `Proven` at a place other than its right one.
- [ ] Tests pass. Commit "Follow wires on a sheet".

### Task 2: What each row marks

**Files:** Create `crates/etchy-circuit/src/marks.rs`. Modify `lib.rs`, `report.rs` (`RowDetail`).

**Consumes:** task 1. **Produces:**

```rust
pub enum Sign { Lost, Gained, Changed }                       // '-', '+', '~'
pub struct RowMarks { pub old: SideMarks, pub new: SideMarks }
pub struct SideMarks {
    pub pins: Vec<(Pin, Sign, String)>,                       // in this side's own designators, with its net
    pub parts: Vec<(String, Sign)>,
    pub nets: Vec<String>,                                    // tinted
    pub sub_sheets: Vec<String>,                              // boxed, by name
    pub note: Option<String>,                                 // why there is nothing to mark
}
impl CircuitReport { pub fn marks(&self, detail: RowDetail) -> RowMarks; }
```

`RowDetail` gains `Part(usize)`, `Variant(usize)` and `Renumbered(usize)`; every row then has a detail. The list opens a pin table only for
`Net` and `SheetRename`, as now.

- [ ] Failing tests: `a_moved_pin_is_lost_on_the_old_side_and_gained_on_the_new`, `a_renumbered_part_has_its_old_name_on_the_old_side`,
  `a_removed_part_whose_number_was_reused`, `a_renamed_net_has_no_pins_and_two_nets`, `a_variant_with_no_parts_has_a_note`,
  `every_row_marks_something_or_says_why` (property test over the random circuits that `testing.rs` makes).
- [ ] Implement, tests pass, the JSON, Markdown, HTML and text reports are byte for byte the same. Commit "Say what each change marks".

### Task 3: Places from KiCad files

**Files:** Create `crates/etchy-convert/src/kicad_places.rs`. Modify `sheets.rs` (`parse_file` keeps places; `SheetTree` gets
`pub sheets: Vec<etchy_circuit::Sheet>`, one for each use), `kicad.rs` (`Schematic` gets `pub sheets: Arc<Vec<Sheet>>`).

**Rules:** coordinates are read as decimal text to whole nanometres, never through `f64`. A pin's place is its library place with y
negated, turned by the symbol's angle, then mirrored (`x`: y negated, `y`: x negated), then moved by the symbol's place. A pin
counts if its library unit is 0 or the symbol's and its body style is 0 or the symbol's (`body_style`, in older files `convert`, else 1). Library
entries that `extends` another take its pins. Labels have text variables filled in as for the netlist. Power symbols are `Global` names, not parts.

- [ ] Failing tests in `kicad_places.rs`: the diode of Mad_RP2040 (two body styles, pins at ±3.81 and ±2.54): at 0, 90, 180, 270 degrees, plain and with
  each mirror, twelve cases with their expected places written out; units; `extends`; a hidden power pin; a repeated sheet has two `Sheet`s with their own numbers.
- [ ] Implement. All public fixtures under `corpus/native/kicad/schematics` trace without an error (test `every_fixture_can_be_marked`).
- [ ] In `tests/real_kicad.rs`: `kicad_agrees_with_every_place`. For the twelve cases, several units, both body styles and `extends`,
  write a sheet with a label of its own at each place etchy has for a pin, export the netlist with the real KiCad, and require each
  pin on the net of its label. This is KiCad's answer, not etchy's arithmetic.
- [ ] Time and result of the list on Mad_RP2040 unchanged. Commit "Read where KiCad pins and wires are".

### Task 4: Have KiCad draw the sheets

**Files:** Create `crates/etchy-convert/src/draw.rs`. Modify `kicad.rs`, `lib.rs`; `Schematic` keeps `pub(crate) source: Arc<Source>`, the bytes that were read.

**Produces:**

```rust
pub struct Drawing { pub sheet: String, pub svg: Vec<u8> }     // Sheet::id
pub const MAX_SVG_BYTES: usize = 64 * 1024 * 1024;
pub fn draw_sheets(s: &Schematic, tool: &Tool, sheets: &[String], cancel: &Cancel) -> Result<Vec<Drawing>, ConvertError>;
```

**Rules:** command `sch export svg --exclude-drawing-sheet --no-background-color --output <private folder>`. The copy is made as `copy_design` does, with two
differences: sheet names and other texts stay as written, and sheet properties keep their places. Files keep etchy's own names. A drawing is matched
to its sheet by page number, one export per page with `--pages`; if two sheets share a page number, the private copy gets page numbers of etchy's own.
The page size of the SVG must equal `Sheet::page` within 0.01 mm. `ETCHY_KICAD_CLI` and the forbidden-folder rules apply as for the list.

- [ ] Failing tests with the stand-in tool (`src/bin`): writes nothing, writes too much, wrong page size, hangs and is cancelled, fails; each gives an error with the tool's name and no drawing.
- [ ] Real KiCad: `each_use_of_a_sheet_has_its_own_numbers`, `the_design_folder_is_untouched`, `names_of_etchys_copy_are_not_in_a_drawing`.
- [ ] Implement, tests pass with KiCad 9 and 10. Commit "Have KiCad draw the sheets".

### Task 5: SVG to pixels

**Files:** Create `crates/etchy-gui/src/drawing.rs`. Modify `crates/etchy-gui/Cargo.toml` (`resvg = { version = "0.50.0", default-features = false, features = ["text", "raster-images"] }`,
not for wasm32), `deny.toml` if a new licence needs review, `THIRD-PARTY-LICENSES.md`.

**Produces:**

```rust
pub(crate) struct Page { pub size_mm: (f64, f64) /* and the parsed tree */ }
impl Page {
    pub fn parse(svg: &[u8]) -> anyhow::Result<Page>;                  // over 2,000,000 elements or a page over 5 m: an error
    pub fn render(&self, area_mm: [f64; 4], pixels: [u32; 2]) -> egui::ColorImage;   // at most 4096 x 4096
}
```

Links in an SVG are never followed: usvg's `image_href_resolver` returns `None` for text links and accepts only embedded PNG and JPEG.

- [ ] Failing tests: `a_line_is_where_it_should_be` (a 10 mm line at 4 px/mm covers the expected pixels), `an_outside_file_is_not_read` (an SVG that names an image in a
  temporary folder draws nothing there), `nested_use_elements_do_not_explode`, `broken_svg_is_an_error`, `a_huge_page_is_an_error`.
- [ ] Implement. Add fuzz target `fuzz/fuzz_targets/sheet_svg.rs`. Commit "Draw SVG sheets in the viewer".

### Task 6: The sheet beside the list

**Files:** Create `crates/etchy-gui/src/sheetview.rs`. Modify `circuitview.rs` (row click, divider), `jobs.rs` (a drawing job that does not block a
load), `docs/design/GUI_SPEC.md`, `scripts/check-viewer-opens.ps1`.

**Produces:** `struct SheetView` with plain, tested functions: `sheets_with_marks(&RowMarks, old: &[Sheet], new: &[Sheet]) -> Vec<SheetPair>`,
`pair_sheets(old, new) -> Vec<(Option<usize>, Option<usize>)>` (by id, then name, then most parts in common), `frame(&[Point]) -> area` (marks with 15 mm around them, at least 60 mm wide).

**Behaviour:** as "What the reviewer sees" in the spec. Default is side by side; Old and New are buttons. Esc closes. Sheets of clicked rows are drawn first. While
one is being drawn the pane says "Drawing Switches..." with Cancel. Pixels are made again 150 ms after the zoom settles, off the UI thread, and the old ones are stretched
until then. A job's result is dropped if its list is no longer on screen.

- [ ] Failing tests for the three functions and for: `a_late_drawing_of_an_old_list_is_dropped`, `a_failed_drawing_keeps_the_list`, `one_side_that_can_not_be_marked_says_so`,
  `a_net_with_500_pins_rings_only_the_changed_ones`, `up_and_down_move_through_rows`.
- [ ] Implement. Look at the Mad_RP2040 pair on a virtual screen: every changed pin is ringed and every ring is on its pin. Keep the picture for the site.
- [ ] CI on Windows opens the pair with real KiCad and takes a screenshot. Commit "Show changes on the KiCad sheet".

### Task 7: Altium

**Files:** Create `altium_places.rs`. Modify `altium_load.rs`, `altium_read.py`, `draw.rs`.

**Rules:** places come from `altium_sheet::Sheet`, y negated. Buses and harnesses give no proof, and a pin that reaches only those is `Unproven`. Drawing: a new command of
`altium_read.py`, `draw <copy> <out>`, `SchPaintSvgOptions(text_mode="paths")`, one SVG per sheet file. The copy keeps labels, notes and frames
and still drops templates and links to other files. One drawing serves every channel; the heading names the channel and says "drawn numbers may differ".

- [ ] Failing tests on JSON and sheets made for the purpose, as `tests/altium.rs` has them: places for the four orientations, a channel, a masked wire.
- [ ] Locally, all example projects that etchy can compare: every sheet traces or is listed in `docs/TRUST.md` with the reason, and at least 95 % of pins on multi-pin nets are proven. If not,
  Altium sheets are shown without marks and a note, as the spec allows.
- [ ] Commit "Show changes on the Altium sheet".

### Task 8: Release 0.6.0

- [ ] Measure proven pins on Mad_RP2040 (every changed pin) and on all public designs (at least 95 %). Put the figures in `docs/TRUST.md` and the changelog.
- [ ] A fresh review of the whole change, then fixes.
- [ ] README, site, `GUI_SPEC.md`, `REQUIREMENTS.md`, `ROADMAP.md`. Look once at every marked sheet of the public designs.
- [ ] Release as `CONTRIBUTING.md` says. The Homebrew and winget texts go to the owner first.
