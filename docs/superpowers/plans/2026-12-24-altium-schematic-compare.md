# Altium Schematic Compare Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `etchy old.PrjPcb new.PrjPcb` lists changed parts, values, nets and variants of an Altium project, in the command line and the viewer, with the same guarantee as KiCad schematics.

**Architecture:** etchy runs a small script of its own in the user's Python. The script uses the installed altium_monkey to read the project and prints JSON in etchy's own format. etchy checks that JSON against what it reads from the project file itself, then uses the existing `etchy-circuit` comparison.

**Tech Stack:** Rust, `etchy-convert`, `etchy-circuit`; Python 3 with altium_monkey 2026.11.26, both the user's own.

**Spec:** `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`, stage 3.

## Global Constraints

- The Global Constraints of `2026-12-23-kicad-schematic-compare.md` apply.
- altium_monkey is AGPL. etchy never includes, links, copies or downloads it, and its code is not read to write etchy code beyond its public documentation and API. Its example projects are not added to this repository.
- The script is etchy's own, small, and holds no comparison logic.
- `ETCHY_ALTIUM_PYTHON` or the viewer setting names the Python. Otherwise etchy tries `python3` and `python` on `PATH`. Never one from a design folder.
- Python runs isolated (`-I`), with the script passed by etchy, so nothing in a design folder or the current folder can be imported.
- A project is a `.PrjPcb`. A `.SchDoc` alone is refused, with the name of its project if one beside it lists it.

## What was tried

- altium_monkey read seven example projects in 0.1 to 9.5 s. On six, its nets were checked against the nets stored in the project's own board. Every difference was explained: spelling of net names, pads that share a number, and one real mistake in an example, where two nets are joined on the schematic but separate on the board.
- Rendering or variant selection is not needed for the list.

## Review Focus

1. Altium's unique ids are per sheet, and copied sheets or projects can repeat them: identity includes the sheet and channel path, and repeats fall back to designators with a warning. (Task 2)
2. Net names repeat on different sheets when a project's net scope keeps them local: they are different nets and must not be merged or lost. (Task 2)
3. The project lists a sheet that is missing, or lists it by a network path or `..\`: an error before Python runs. (Task 1)
4. A net name altium_monkey made up is not always marked as such (`NetR3_1` was reported as a typed name): etchy works out made-up names itself. (Task 2)
5. Files still open in Altium, or saved by a newer Altium: either read correctly or an error naming the file. (Task 3)

---

### Task 1: Reading the project file

**Files:** Create `crates/etchy-convert/src/altium_project.rs`.

```rust
pub struct AltiumProject { pub root: PathBuf, pub sheets: Vec<PathBuf>, pub boards: Vec<PathBuf>, pub others: Vec<PathBuf>, pub variants: Vec<String> }
pub fn read_project(path: &Path) -> Result<AltiumProject, ConvertError>;
```

Reads the `.PrjPcb` text itself (UTF-8, UTF-16 or the Windows code page), with the size, link and network path rules the KiCad reader uses. Sheets are the listed `.SchDoc` documents.

- [ ] Tests first: `lists_sheets_in_order`, `backslash_paths`, `missing_sheet_is_named`, `network_path_is_refused_before_access`, `sheet_outside_the_project_folder`, `odd_encodings`, `variants_are_listed`, `a_schdoc_names_its_project`, `not_a_project_is_an_error`, `huge_or_repeated_entries_are_limited`.
- [ ] Implement. Run `cargo test -p etchy-convert altium_project`. Expected: all pass.
- [ ] Commit `Read an Altium project file`.

### Task 2: The script and its output

**Files:** Create `crates/etchy-convert/src/altium_read.py`, `crates/etchy-convert/src/altium.rs`.

The script takes a project path and prints one JSON object: `format` (1), altium_monkey's version, the sheets it read, parts (designator, logical designator, unique id with sheet and channel path, value, footprint, library reference, every parameter, pins with names and electrical types), nets (name, aliases, sheets, pins), each variant's differences, and altium_monkey's own errors and warnings.

```rust
pub fn read_altium_json(json: &[u8]) -> Result<AltiumNetlist, ConvertError>;
```

- Two nets with one name are both kept, told apart by sheet.
- A part or pin the JSON mentions twice, or a pin of an unknown part, follows the rules the KiCad reader has.
- A made-up name is `Net<designator>_<pin>` where that pin is on the net and no label, port or power port gives the name.
- Alternate parts in a variant are compared as text and marked as such.

- [ ] Tests first, with hand-written JSON: one per rule above, plus `unknown_format_is_an_error`, `truncated_json_is_an_error`, `sizes_are_limited`. Add a fuzz target.
- [ ] Implement. Run the tests and 60 s of fuzzing. Expected: all pass, no crash.
- [ ] Commit `Read Altium circuits through altium_monkey`.

### Task 3: One project to a checked circuit

**Files:** Modify `crates/etchy-convert/src/{altium.rs,tool.rs,lib.rs}`. Create `crates/etchy-convert/tests/{altium.rs,real_altium.rs}`.

```rust
pub fn find_altium_python(o: &FindOptions) -> Result<Tool, ConvertError>;
pub fn load_altium(path: &Path, tool: &Tool, cancel: &Cancel) -> Result<Schematic, ConvertError>;
```

Copies the project and its sheets to a temporary folder under etchy's own names, as for KiCad. After the run: every listed sheet was read; parts per sheet match a count etchy makes from each `.SchDoc` if that is possible with a permissive reader (the `cfb` crate), and otherwise the limit is stated in `docs/TRUST.md`; altium_monkey reported no errors. No Python or no altium_monkey gives an error with the install command and the variable to set. A version other than the tested one gives a warning.

- [ ] Tests first with a fake Python: missing sheet, empty result, errors reported, hang, cancel, design folder untouched, a module named `altium_monkey.py` in the design folder is not imported.
- [ ] `real_altium.rs` runs when `ETCHY_TEST_ALTIUM` names a checkout of altium_monkey. For each example project: it loads; against itself there is no change; its nets agree with its board except for the known, listed cases. It also edits copies through altium_monkey's API (value, moved wire, renamed label, deleted part, added part, moved only) and checks the list.
- [ ] Implement. Commit `Load Altium projects and check them`.

### Task 4: Command line and viewer

**Files:** Modify `crates/etchy-cli/src/circuit.rs`, `crates/etchy-gui/src/{opening.rs,jobs.rs,main.rs,circuitview.rs}`, `README.md`, `docs/{REQUIREMENTS.md,TRUST.md}`, `docs/design/GUI_SPEC.md`, `CHANGELOG.md`.

A `.PrjPcb` works everywhere a `.kicad_sch` does. KiCad against Altium is refused. The viewer setting for the Python path sits beside the KiCad one.

- [ ] Tests first: the KiCad cases of `circuit_cli.rs` and `circuitview.rs` repeated for Altium, `kicad_against_altium_is_refused`, `missing_altium_monkey_says_how_to_install_it`.
- [ ] Implement, look at the viewer in a virtual screen, commit `Compare Altium projects`.
