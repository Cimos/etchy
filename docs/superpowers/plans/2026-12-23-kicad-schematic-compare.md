# KiCad Schematic Compare Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `etchy old.kicad_sch new.kicad_sch` lists changed parts, values and nets, in the command line and the viewer, and never leaves out a net change.

**Architecture:** A pure crate, `etchy-circuit`, holds the parts-and-nets model, the comparison and an independent rebuild check. A native-only crate, `etchy-convert`, finds and runs `kicad-cli`, follows the sheet files, and turns KiCad's XML netlist into that model. The CLI and viewer recognise the files and show the result.

**Tech Stack:** Rust, `quick-xml` 0.41 (already in the lockfile, MIT), `tempfile`, `proptest`, `kicad-cli` 9 or 10.

**Spec:** `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`. This plan is stage 1 only. Stages 2 to 4 get their own plans.

## Global Constraints

- Permissive dependencies only; `cargo deny check` passes after every new one.
- `etchy-circuit` has no file, process or print code. `etchy-core` is not changed.
- `etchy-convert` is never compiled for wasm. `etchy-gui` must still build for `wasm32-unknown-unknown`.
- Exit codes: 0 no difference, 1 a difference, 2 an error.
- Both sides use the same tool and version. Reports always name it.
- Tool time limit: two minutes per file. No shell. A tool is never taken from the design folder or the current folder.
- Output goes to a private temporary folder, removed even on failure. The design folder is byte-for-byte the same afterwards.
- KiCad netlists are read as `kicadxml`, never the default format.
- Tested versions: KiCad 9 and 10. Others run with a warning, or stop if the output can't be understood.
- Same input gives the same output, whatever the read order.
- Commits: author and committer Cimos, titles of 8 words or fewer, no attribution lines. Never use the word the owner has banned for "standard".
- Before each commit: `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Review Focus

1. A sheet is renamed, so every net on it changes from `/a/X` to `/b/X`: one line saying so, not hundreds of renames. (Task 3)
2. Parts with no pins or no nets, such as mounting holes and logos: counted, compared by field, no error. (Task 6)
3. Folder and sheet names with spaces, accents, `../` or a KiCad `${VAR}`: the first three work; a variable etchy can't resolve is an error naming it. (Task 7)
4. The design is in a read-only folder: it still compares. (Task 9)
5. Old and new are saved by different KiCad versions: they compare, using one installed KiCad; if it is too old for either file, the error says which file and which version is needed. (Task 9)

## File Structure

| File | Responsibility |
|---|---|
| `crates/etchy-circuit/src/model.rs` | `Circuit`, `Part`, `Net`, validation |
| `crates/etchy-circuit/src/parts.rs` | Matching parts, part and field changes |
| `crates/etchy-circuit/src/nets.rs` | Pairing nets, net changes |
| `crates/etchy-circuit/src/rebuild.rs` | The guarantee: rebuild new from old plus the list |
| `crates/etchy-circuit/src/report.rs` | `CircuitReport`, JSON, summary, Markdown, HTML |
| `crates/etchy-convert/src/tool.rs` | Finding and running a program |
| `crates/etchy-convert/src/netlist.rs` | KiCad XML netlist to `Circuit` |
| `crates/etchy-convert/src/sheets.rs` | Following sheet references |
| `crates/etchy-convert/src/kicad.rs` | One schematic file to a checked `Circuit` |
| `crates/etchy-cli/src/circuit.rs` | CLI route |
| `crates/etchy-gui/src/circuitview.rs` | Viewer list |
| `corpus/native/kicad/schematics/<case>/{old,new}/` | One-edit fixtures made for this |

---

### Task 1: Scope and the circuit model

**Files:** Create `crates/etchy-circuit/{Cargo.toml,src/lib.rs,src/model.rs}`. Modify `Cargo.toml`, `docs/REQUIREMENTS.md` (SCOPE-2, 4, 5), `docs/design/native-cad-ingestion/{spec,plan}.md` (NCAD-SCOPE-1, NCAD-SCOPE-2, the rule that no option accepts a KiCad program), `docs/ROADMAP.md`, `CLAUDE.md`, `README.md`, `site/docs.html`, `site/index.html`.

**Interfaces, produces:**

```rust
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Pin { pub part: String, pub number: String }        // Display: "U4.8"
pub struct Part {
    pub designator: String,
    pub ids: BTreeSet<String>,             // sheet path + symbol id, one per unit
    pub fields: BTreeMap<String, String>,  // FIELD_* keys below, then the tool's own names
    pub pins: BTreeMap<String, String>,    // number -> pin name
}
pub struct Net { pub name: String, pub auto_named: bool, pub pins: BTreeSet<Pin> }
pub struct Circuit { /* private */ }
impl Circuit {
    pub fn new(parts: Vec<Part>, nets: Vec<Net>) -> Result<Self, CircuitError>;
    pub fn parts(&self) -> &BTreeMap<String, Part>;
    pub fn nets(&self) -> &BTreeMap<String, Net>;
}
pub enum CircuitError { DuplicateDesignator(String), Unnumbered(Vec<String>), DuplicateNet(String), UnknownPart(Pin), Empty }
pub const FIELD_VALUE: &str = "value"; pub const FIELD_FOOTPRINT: &str = "footprint";
pub const FIELD_FITTED: &str = "fitted"; pub const FIELD_ON_BOARD: &str = "on board"; pub const FIELD_SYMBOL: &str = "symbol";
```

A pin may be in several nets (a number used twice in one symbol). A pin in a net but missing from its part is `UnknownPart`. `Unnumbered` is any designator ending in `?`.

- [ ] **Step 1: Write failing tests** in `model.rs`: `duplicate_designator_is_an_error` (two `R1` give `DuplicateDesignator("R1")`), `unnumbered_parts_are_named` (`R?`, `C?` give both names, sorted), `a_pin_may_hold_two_nets` (is `Ok`), `a_pin_of_an_unknown_part_is_an_error`, `no_parts_is_empty`, `read_order_does_not_matter` (shuffled input gives an equal `Circuit`).
- [ ] **Step 2:** Run `cargo test -p etchy-circuit`. Expected: does not compile.
- [ ] **Step 3:** Implement the types above.
- [ ] **Step 4:** Run `cargo test -p etchy-circuit`. Expected: 6 passed.
- [ ] **Step 5:** Update the listed documents: schematics and part and net comparison are in scope; tools are run if installed; 0.5.0 is this work, the built-in KiCad reader is later. Run `python3 scripts/check-landing.py`. Expected: `LANDING CHECK: PASS`.
- [ ] **Step 6:** Commit `Add the circuit model and new scope`.

### Task 2: Matching parts

**Files:** Create `crates/etchy-circuit/src/parts.rs`.

**Interfaces:** Consumes Task 1. Produces:

```rust
pub struct PartMatch { pub pairs: Vec<(String, String)>, pub added: Vec<String>, pub removed: Vec<String>, pub by_designator_only: bool }
pub fn match_parts(old: &Circuit, new: &Circuit) -> PartMatch;
pub enum PartChange {
    Added(Part), Removed(Part),
    Renumbered { old: String, new: String },
    Replaced { designator: String },                       // same designator, no shared id; information only
    Field { designator: String, field: String, old: Option<String>, new: Option<String>, same_value: bool },
    Pin { designator: String, number: String, old: Option<String>, new: Option<String> },  // names; None = no such pin
}
pub fn part_changes(old: &Circuit, new: &Circuit, m: &PartMatch) -> Vec<PartChange>;
pub fn same_value(a: &str, b: &str) -> bool;
```

Match by shared id first, then by designator among the rest. If pairs by id are fewer than half of the smaller side's parts, discard them, match by designator alone and set `by_designator_only`. `designator` in every change is the new one, except in `Removed`. Matched parts with different ids give `Replaced` only when `by_designator_only` is false.

- [ ] **Step 1: Write failing tests**: `renumbered_part_is_one_change` (`R12` to `R15`, same id: exactly `[Renumbered]`), `swapped_designators_follow_identity` (R1 and R2 swap: two `Renumbered`, no `Field`), `re_created_project_falls_back_to_designators`, `replaced_part_is_noted`, `value_change` (`10k` to `100k`: `Field` with `same_value: false`), `symbol_swap_in_place` (`FIELD_SYMBOL` and pin name change both listed), `field_added_and_removed`, and `same_value` over: `100n`/`0.1uF`, `4k7`/`4.7k`, `1M`/`1000k`, `10µF`/`10uF` true; `1m`/`1M`, `10k`/`100k`, `LM358`/`LM358A`, `""`/`0` false.
- [ ] **Step 2:** Run `cargo test -p etchy-circuit parts`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again. Expected: all pass.
- [ ] **Step 5:** Commit `Match parts by identity, then designator`.

### Task 3: Comparing nets

**Files:** Create `crates/etchy-circuit/src/nets.rs`.

**Interfaces:** Consumes `PartMatch`. Produces:

```rust
pub enum NetKind { Added, Removed, Connections, Renamed, AutoRenamed }
pub struct NetChange {
    pub kind: NetKind,
    pub old: Option<String>, pub new: Option<String>,
    pub lost: Vec<Pin>, pub gained: Vec<Pin>,          // designators as in the new revision; removed parts keep theirs
    pub joined_from: Vec<String>, pub split_into: Vec<String>,
}
pub struct SheetRename { pub old: String, pub new: String, pub nets: usize }
pub struct NetChanges { pub changes: Vec<NetChange>, pub sheet_renames: Vec<SheetRename> }
pub fn net_changes(old: &Circuit, new: &Circuit, m: &PartMatch) -> NetChanges;
```

Translate old pins to new designators through `m`. A removed part's designator reused by an unrelated new part must not collide: keep the translated pin tagged by side until the change is written. Pair nets greedily by shared pin count, then equal name, then name order; each net pairs once. A pair whose pins and name both match gives nothing. A pair whose pins changed is `Connections` even if the name changed too. `joined_from` lists other old nets that gave this net two or more pins, or one pin that was their only one; `split_into` is the reverse. `AutoRenamed` is a rename where both names are auto-named. A `SheetRename` replaces three or more `Renamed` whose names differ only in the same leading `/path/`; those renames stay in `changes` with nothing lost, so the rebuild check still sees them, and are shown as one line.

- [ ] **Step 1: Write failing tests**: `moved_pin_is_lost_and_gained` (U4.8 from `3V3` to `GND`), `rename_with_same_pins`, `rename_does_not_hide_a_moved_pin` (`SPI1_CK` to `SPI1_SCK` and one pin moved: `Connections`, both names set), `merge_names_the_other_net`, `split_names_both`, `new_link_part_shows_its_nets` (0R `R9` added across `A` and `B`: both gain an R9 pin), `replaced_part_under_new_number` (U4 removed, U9 added with one pin on a different net: the net U9 is wrongly on gains U9's pin, the right one only loses), `reused_designator_does_not_collide`, `renumbering_alone_changes_no_net`, `auto_name_change_is_auto_renamed`, `pin_on_two_nets_is_compared_on_both`, `sheet_rename_is_one_line`, `order_does_not_matter`.
- [ ] **Step 2:** Run `cargo test -p etchy-circuit nets`. Expected: does not compile.
- [ ] **Step 3:** Implement. Count shared pins with a map from pin to nets, not by comparing every pair of nets.
- [ ] **Step 4:** Run it again. Expected: all pass.
- [ ] **Step 5:** Commit `Compare nets by the pins on them`.

### Task 4: The rebuild check

**Files:** Create `crates/etchy-circuit/src/rebuild.rs`, `crates/etchy-circuit/src/report.rs`, `crates/etchy-circuit/tests/guarantee.rs`.

**Interfaces, produces:**

```rust
pub struct Comparison { pub parts: Vec<PartChange>, pub nets: NetChanges, pub by_designator_only: bool }
pub enum CompareError { ListIncomplete(String) }           // says which part, pin or net did not match
pub fn compare(old: &Circuit, new: &Circuit) -> Result<Comparison, CompareError>;   // the only public way to compare
pub(crate) fn check(old: &Circuit, new: &Circuit, c: &Comparison) -> Result<(), CompareError>;
```

`check` must not call `match_parts`, `part_changes` or `net_changes`. It copies the old parts and nets, applies the list (renumber all at once, remove, add, fields, pins, then nets), and compares every designator, field, pin, net name and pin set with `new`. Ids and `auto_named` are not compared.

- [ ] **Step 1: Write failing tests** in `tests/guarantee.rs` with `proptest`. Generate circuits of 1 to 40 parts, 1 to 8 pins, up to 30 nets. Apply 0 to 10 random edits: move pin, swap two pins, split, merge, add part, delete part, replace part under a new number, rename net, renumber, re-annotate all, change field, drop all ids.
  - `every_edit_rebuilds`: `compare` is `Ok`.
  - `connection_changes_are_listed`: computed directly from the edited data, any two pins whose shared-net status differs means `nets.changes` is not empty.
  - `no_edit_is_no_change`: `compare(&a, &a)` is empty.
  - `removing_any_entry_fails`: dropping any one entry other than `Replaced` makes `check` fail. (Test-only access through a `#[doc(hidden)]` function.)
- [ ] **Step 2:** Run `cargo test -p etchy-circuit --test guarantee`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run with `PROPTEST_CASES=5000`. Expected: 4 passed.
- [ ] **Step 5:** Commit `Check every comparison by rebuilding it`.

### Task 5: Reports

**Files:** Modify `crates/etchy-circuit/src/report.rs`; create `crates/etchy-circuit/tests/expected/circuit-v1.json`.

**Interfaces, produces:**

```rust
pub struct SideInfo { pub label: String, pub parts: usize, pub nets: usize, pub warnings: Vec<String> }
pub struct CircuitReport { /* schema_version: 1, kind: "circuit", tool_version, read_with, any_changes, old, new, parts, nets */ }
impl CircuitReport {
    pub fn new(c: Comparison, old: SideInfo, new: SideInfo, read_with: String) -> Self;
    pub fn any_changes(&self) -> bool;   // false when the only entries are AutoRenamed or Replaced
    pub fn summary(&self) -> String; pub fn markdown(&self) -> String; pub fn html(&self) -> String; pub fn json(&self) -> String;
}
```

Order: net connection changes, renamed nets, parts. Added and removed parts list each pin's net. A part with pins gained on two or more nets that existed before says `joins A and B` when it has exactly two pins. Value, footprint and fitted come before other fields. The text form is the example in the spec.

- [ ] **Step 1: Write failing tests**: `summary_matches_the_spec_example` (build the spec's circuit; compare the whole text except the counts lines), `json_matches_the_snapshot`, `auto_renames_are_counted_not_listed` (`any_changes()` is false; text contains `1 made-up net name changed`), `html_and_markdown_escape_names` (a net called `<b>|x` appears escaped in both), `no_changes_still_shows_counts`, `link_part_says_joins`.
- [ ] **Step 2:** Run `cargo test -p etchy-circuit report`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again. Expected: all pass.
- [ ] **Step 5:** Commit `Report circuit changes in four formats`.

### Task 6: Reading KiCad's netlist

**Files:** Create `crates/etchy-convert/{Cargo.toml,src/lib.rs,src/netlist.rs}`, `fuzz/fuzz_targets/kicad_netlist.rs`, `corpus/native/kicad/schematics/netlists/*.xml`.

**Interfaces:** Consumes Task 1. Produces:

```rust
pub struct Netlist { pub circuit: Circuit, pub tool: String, pub sheets: Vec<String>, pub parts_per_sheet: BTreeMap<String, BTreeSet<String>>, pub warnings: Vec<String> }
pub fn read_kicad_netlist(xml: &[u8]) -> Result<Netlist, ConvertError>;
```

From each `comp`: `ref`, `value`, `footprint`, every `field`, `libsource lib:part` as `FIELD_SYMBOL`, `dnp` property as `FIELD_FITTED` = `no` (else `yes`), `exclude_from_board` as `FIELD_ON_BOARD` = `no` (else `yes`), pins from `units`, pin names from the matching `libpart`. Ids are `<sheetpath tstamps><uuid>` for each uuid in `tstamps`. Skip properties named `Sheetname`, `Sheetfile` or starting `ki_`. `sheets` holds sheet `tstamps` paths. A net is auto-named if it starts `Net-(` or `unconnected-(`, after any leading `/sheet/`. Limits: 200 MB input, 200,000 parts, 2,000,000 pins; past a limit is an error.

- [ ] **Step 1: Write failing tests**: `reads_parts_fields_pins_and_nets`, `multi_unit_part_is_one_part_with_two_ids`, `not_fitted_and_not_on_board`, `part_with_no_pins_is_kept` (`H1`, no nets), `auto_names`, `pin_number_on_two_nets_warns` (warning names `P1.1`), `net_with_an_unknown_part_is_an_error`, `truncated_xml_is_an_error`, `not_a_netlist_is_an_error`, `external_entities_are_not_read`.
- [ ] **Step 2:** Run `cargo test -p etchy-convert netlist`. Expected: does not compile.
- [ ] **Step 3:** Implement with `quick-xml`'s event reader.
- [ ] **Step 4:** Run it again, `cargo deny check`, then `cargo +nightly fuzz run kicad_netlist -- -max_total_time=60`. Expected: all pass, no crash.
- [ ] **Step 5:** Commit `Read KiCad's XML netlist`.

### Task 7: Following the sheets

**Files:** Modify `crates/etchy-kicad/src/lib.rs`; create `crates/etchy-convert/src/sheets.rs`.

**Interfaces, produces:**

```rust
// etchy-kicad
pub fn parse_tree(input: &[u8], limits: Limits) -> Result<Node, Error>;   // any root; `parse` keeps its behaviour
// etchy-convert
pub struct SheetTree { pub files: Vec<PathBuf>, pub paths: BTreeMap<String, PathBuf>, pub designators: BTreeMap<String, BTreeSet<String>>, pub format_version: u64 }
pub fn read_sheets(root: &Path) -> Result<SheetTree, ConvertError>;
pub fn schematic_root(path: &Path) -> Result<PathBuf, ConvertError>;      // .kicad_pro to its .kicad_sch; refuses a sub-sheet
```

`paths` keys are sheet paths made of sheet uuids, without the root's own uuid, in the netlist's `tstamps` form (`/`, `/<uuid>/`). Designators come from each symbol's `instances` for that path; skip those starting `#`. `format_version` is the highest in the set.

- [ ] **Step 1: Write failing tests**: `repeated_sheet_has_two_paths_and_one_file`, `missing_sheet_names_file_and_parent`, `a_sheet_that_contains_itself_is_an_error`, `sheet_in_a_parent_folder` (`../shared/psu.kicad_sch`), `names_with_spaces_and_accents`, `unresolved_variable_is_named` (`${LIB}/x.kicad_sch`), `sub_sheet_is_refused_with_its_root`, `project_file_opens_its_schematic`, `duplicate_designators_are_named_with_their_sheets`, `too_deep_is_an_error` (over 64 levels).
- [ ] **Step 2:** Run `cargo test -p etchy-convert sheets`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p etchy-convert -p etchy-kicad`. Expected: all pass.
- [ ] **Step 5:** Commit `Follow a KiCad schematic's sheet files`.

### Task 8: Finding and running a tool

**Files:** Create `crates/etchy-convert/src/tool.rs`, `crates/etchy-convert/tests/fake_tool.rs`, `crates/etchy-convert/src/bin/fake-kicad.rs` (test helper, behind the `test-tools` feature, never shipped).

**Interfaces, produces:**

```rust
pub struct Tool { pub path: PathBuf, pub name: String, pub version: String }
pub struct FindOptions { pub explicit: Option<PathBuf>, pub forbidden: Vec<PathBuf> }  // design folders
pub fn find_kicad(o: &FindOptions) -> Result<Tool, ConvertError>;
pub struct Cancel(/* Arc<AtomicBool> */);
pub fn run(tool: &Tool, args: &[&OsStr], limit: Duration, cancel: &Cancel) -> Result<Output, ConvertError>;
pub struct Output { pub ok: bool, pub stdout: String, pub stderr: String }     // each capped at 1 MB
```

Search order: `explicit` (the viewer setting), `ETCHY_KICAD_CLI`, `PATH`, then `/usr/bin`, `/Applications/KiCad/KiCad.app/Contents/MacOS`, `C:\Program Files\KiCad\<n>\bin` and `%LOCALAPPDATA%\Programs\KiCad\<n>\bin`, highest `<n>` first. Walk `PATH` in etchy's code, skipping relative entries, the current folder and `forbidden`; start the program by absolute path. Run with a temporary folder as current directory. On timeout or cancel, stop the process and wait for it. If nothing is found, the error lists where it looked and names `ETCHY_KICAD_CLI`. An explicit path that doesn't work is an error, never a fall-through.

- [ ] **Step 1: Write failing tests** using the fake tool: `explicit_beats_path`, `bad_explicit_path_is_an_error`, `tool_in_the_design_folder_is_ignored`, `relative_path_entries_are_ignored`, `newest_install_wins` (10.0 over 9.0), `a_hang_is_stopped` (limit 1 s, returns within 5 s, process gone), `cancel_stops_it`, `huge_output_is_capped`, `not_found_says_where_it_looked`.
- [ ] **Step 2:** Run `cargo test -p etchy-convert --features test-tools --test fake_tool`. Expected: does not compile.
- [ ] **Step 3:** Implement. Read both output pipes on their own threads so a full pipe can't block the tool.
- [ ] **Step 4:** Run it again, and `cargo check -p etchy-convert --target x86_64-pc-windows-gnu`. Expected: pass.
- [ ] **Step 5:** Commit `Find and run KiCad safely`.

### Before Task 9: Variants

`Circuit` holds, for each variant by name, only what differs from the base design: designator, then field, then value. The comparison lists variants added and removed and each part's differences, and the rebuild check covers them. KiCad 10's XML netlist lists the differences under each part, so the plain export is read once. `--variant` makes no difference to a netlist and is not used. Variant names are in the symbol and sheet records of the `.kicad_sch` files and in `schematic.variants` of the `.kicad_pro`. A part that a variant takes off the board is missing from the netlist and is read from the files. Files with variants and a KiCad before 10 are an error.

- [ ] Commit `Compare design variants by name`.

### Task 9: One schematic to a checked circuit

**Files:** Create `crates/etchy-convert/src/kicad.rs`, `crates/etchy-convert/tests/{schematic.rs,real_kicad.rs}`, the fixtures in `corpus/native/kicad/schematics/`.

**Interfaces, produces:**

```rust
pub struct Schematic { pub circuit: Circuit, pub label: String, pub read_with: String, pub files: Vec<PathBuf>, pub warnings: Vec<String> }
pub fn load_schematic(path: &Path, tool: &Tool, cancel: &Cancel) -> Result<Schematic, ConvertError>;
pub fn compare_schematics(old: Schematic, new: Schematic) -> Result<CircuitReport, ConvertError>;
```

Copy every file in `SheetTree::files`, plus the root's `.kicad_pro` and any `.kicad_sym` and `sym-lib-table` beside it, into the temporary folder, keeping relative places; run `sch export netlist --format kicadxml --output <file> <root>` on the copy. Then check: the output exists and is newer than the start; the netlist's sheets equal the tree's paths; and each sheet's designators equal the tree's. Any mismatch is an error naming the sheet and parts. Before running, compare the file's format version with the tool: if KiCad reports a file from a newer version, the error names the file and says a newer KiCad is needed. Warn on a KiCad major version other than 9 or 10.

- [ ] **Step 1: Write failing tests** in `schematic.rs` with the fake tool: `exit_0_with_no_file_is_an_error`, `a_dropped_sheet_is_an_error`, `a_dropped_part_is_an_error` (names `R2`), `an_empty_netlist_is_an_error`, `design_folder_is_untouched` (hash every file and list the folder before and after), `read_only_folder_works`, `temp_folder_is_removed_after_an_error`, `newer_file_says_which_kicad_is_needed`, `different_tool_versions_are_refused`.
- [ ] **Step 2: Make the fixtures**, one folder per case, each a small hand-made schematic with one edit: `value`, `pin-moved`, `rename`, `rename-hides-move`, `re-annotated`, `link-added`, `replaced-one-pin-wrong`, `sub-sheet`, `missing-sheet`, `repeated-sheet`, `duplicate-designator`, `duplicate-pin`, `not-on-board`, `not-fitted`, `symbol-swapped`, `moved-only`, `pin-connected`, `units-on-two-sheets`, `variant` (KiCad 10 only), and the sixteen added after review, described in `make_fixtures.py`. Each has `expected.txt`, written by hand from the edit, not copied from etchy's output.
- [ ] **Step 3: Write `real_kicad.rs`**: for each fixture, compare and check the summary against `expected.txt`. It runs when `ETCHY_TEST_KICAD` is set, and fails if that is set but no KiCad is found.
- [ ] **Step 4:** Run `cargo test -p etchy-convert --features test-tools`. Expected: does not compile.
- [ ] **Step 5:** Implement.
- [ ] **Step 6:** Run it again, then with `ETCHY_TEST_KICAD=1` and KiCad 10. Expected: all pass, 35 fixtures.
- [ ] **Step 7:** Commit `Load KiCad schematics and check them`.

### Task 10: Command line

**Files:** Create `crates/etchy-cli/src/circuit.rs`, `crates/etchy-cli/tests/circuit_cli.rs`. Modify `crates/etchy-cli/src/main.rs` (`run`, before the PDF check; `RunOutcome` gets `Circuit { any_changes: bool }`), `README.md`, `site/docs.html`, `CHANGELOG.md`.

**Interfaces:** Consumes `find_kicad`, `load_schematic`, `compare_schematics`. Produces `pub(crate) fn is_schematic(p: &Path) -> bool` (`.kicad_sch`, `.kicad_pro`, any case) and `pub(crate) fn run_circuit(cli: &Cli) -> Result<bool>`.

Loads both sides at once, old's error first. `--html`, `--format` and `--json` work. Refused with a message: a schematic against anything else, `--git` or a subfolder, `--svg`, `--waivers`, `--fail-on-area`, `--fail-on-regions`, `--gate-layers`, `--dpi`, `--out`, `--min-region-px`. `.SchDoc`, `.PrjPcb`, `.PcbDoc` and `.kicad_pcb` say that this version can't open them yet, instead of "not a directory".

- [ ] **Step 1: Write failing tests** with the fake tool: `a_change_exits_1`, `no_change_exits_0`, `only_made_up_names_exit_0`, `missing_kicad_exits_2_and_names_the_variable`, `schematic_against_a_folder_exits_2`, `copper_options_are_refused` (one case per option), `json_is_a_circuit_report` (`kind` is `circuit`), `kicad_pro_works`, `altium_files_say_not_yet`.
- [ ] **Step 2:** Run `cargo test -p etchy-cli --test circuit_cli`. Expected: fails.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p etchy-cli`. Expected: all pass, including the existing tests unchanged.
- [ ] **Step 5:** Commit `Compare KiCad schematics from the command line`.

### Task 11: Viewer

**Files:** Create `crates/etchy-gui/src/circuitview.rs`. Modify `crates/etchy-gui/src/{main.rs,opening.rs,jobs.rs}`, `crates/etchy-gui/Cargo.toml` (convert crate for non-wasm targets only), `docs/design/GUI_SPEC.md`, `docs/REQUIREMENTS.md`, `CHANGELOG.md`.

**Interfaces:** `LoadedSource` gets `Schematic(Arc<Schematic>)` and `ComputedDiff` gets `Circuit(CircuitView)`, both `#[cfg(not(target_arch = "wasm32"))]`. `CircuitView { report: CircuitReport, search: String, show: [bool; 3], open_net: Option<String> }` with a pure `fn rows(&self) -> Vec<Row>` for tests.

The list fills the canvas area: net changes, renamed nets, parts, each with a count that toggles it, and a search box that matches designators, nets and values. Clicking a net shows its pins on both sides, with lost and gained marked by sign as well as colour. Browse, drops, sibling suggestions, recent pairs and Swap accept schematics. Reload watches `Schematic::files`. Cancel stops KiCad. Settings gets a KiCad path. Controls that only make sense for copper are hidden. One schematic alone gives a message asking for a second.

- [ ] **Step 1: Write failing tests**: `rows_put_connections_first`, `search_finds_a_pin_by_designator`, `filters_never_hide_the_counts`, `picked_schematic_opens_itself`, `siblings_offer_schematics_only`, `a_failed_schematic_keeps_the_old_view`, `watches_every_sheet`, `schematic_against_board_is_refused`.
- [ ] **Step 2:** Run `cargo test -p etchy-gui circuit`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p etchy-gui`, `cargo check -p etchy-gui --target wasm32-unknown-unknown` and `cargo check -p etchy-gui --target x86_64-pc-windows-gnu`. Expected: all pass.
- [ ] **Step 5:** Open the `rename-hides-move` and `link-added` fixtures in the viewer and take a screenshot of each. Expected: the moved pin and the joined nets are visible without scrolling.
- [ ] **Step 6:** Commit `Show circuit changes in the viewer`.

### Task 12: Real KiCad in CI

**Files:** Modify `.github/workflows/ci.yml`, `CONTRIBUTING.md`, `docs/TRUST.md`, `THIRD-PARTY-LICENSES.md`.

- [ ] **Step 1:** Add a `kicad` job that runs `cargo test -p etchy-convert --features test-tools` with `ETCHY_TEST_KICAD=1` for KiCad 9 and 10, using KiCad's official container images pinned by digest.
- [ ] **Step 2:** Run the same command locally with KiCad 10. Expected: 35 fixtures pass.
- [ ] **Step 3:** Document the test, the variable, the rebuild check and what it can't catch (a tool misreading a file).
- [ ] **Step 4:** Compare one real pair of schematic revisions by hand against the list. Record the result without naming the board or committing any of its data.
- [ ] **Step 5:** Commit `Test against real KiCad in CI`.
