# Schematic Against Board Check Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** when a schematic has its board beside it, etchy checks that both join the same pins, and warns by name where they don't.

**Why:** etchy relies on KiCad and altium_monkey to say what is connected. The board file stores its own nets, so it is an independent answer. The Altium review found connections that altium_monkey leaves out without an error; this check catches those when the project has a board.

**Spec:** `docs/superpowers/specs/2026-12-23-kicad-altium-compare-design.md`, stage 4. Starts after the KiCad board and Altium schematic work is merged.

## Global Constraints

- The Global Constraints of `2026-12-23-kicad-schematic-compare.md` apply, and the copying and limits the KiCad board and Altium readers use.
- The result is a warning on one revision. It is never a difference between revisions and never changes the exit code.
- Net names are not compared. Only which pins are joined.
- A schematic with no board, or a board that can't be read, still compares. The report says the check was not done and why.

## Review Focus

1. A board that is behind the schematic (parts not placed yet, changes not sent over) gives many differences: they are grouped into one line with counts and the first few, not a wall of text. (Task 3)
2. The same mismatch on both revisions is still shown, once, marked as on both sides. (Task 3)
3. The list has no net change but the check differs between revisions: this may be a missed change, so it is shown first and marked. (Task 3)
4. Pads that share a number, pins with no pad, pads with no pin (mounting holes, thermal pads), net ties and jumpers must not give false warnings. (Task 2)
5. Several boards in one Altium project, or a multi-board design: only boards whose parts match the schematic are used; otherwise it says which board it skipped. (Task 1)

---

### Task 1: Pins and nets from a board

**Files:** Create `crates/etchy-convert/src/board_nets.rs`. Modify `crates/etchy-convert/src/altium_read.py`.

```rust
pub struct BoardNets { pub file: PathBuf, pub pins: BTreeMap<Pin, BTreeSet<String>>, pub unconnected: BTreeSet<Pin>, pub warnings: Vec<String> }
pub fn kicad_board_nets(path: &Path) -> Result<BoardNets, ConvertError>;
pub fn altium_board_nets(/* as load_altium */) -> Result<Vec<BoardNets>, ConvertError>;
```

KiCad: read by etchy itself from the `.kicad_pcb` named like the schematic. No program is run. Altium: the boards the project lists, through the same Python step, using only the board's stored parts, pads and nets.

- [ ] Tests first: pads and nets of a small board, repeated pad numbers, a pad with no net, a part with no number, old and new KiCad net formats (net number with name, and name only), several boards, a board that can't be read, size limits.
- [ ] Commit `Read which pins a board joins`.

### Task 2: Comparing the two

**Files:** Create `crates/etchy-circuit/src/board_check.rs`.

```rust
pub struct BoardCheck { pub split: Vec<Mismatch>, pub joined: Vec<Mismatch>, pub parts_missing: Vec<String>, pub parts_extra: Vec<String>, pub pins_checked: usize }
pub struct Mismatch { pub schematic_nets: Vec<String>, pub board_nets: Vec<String>, pub pins: Vec<Pin> }
pub fn check_board(schematic: &Circuit, board: &BTreeMap<Pin, BTreeSet<String>>) -> BoardCheck;
```

Only pins on both sides are compared. `split`: joined on the schematic, apart on the board. `joined`: the reverse. A pin whose pads sit on several nets counts as on all of them. Parts not on the board by their own setting are left out.

- [ ] Tests first: one per Review Focus 4 item, a renamed net gives nothing, order does not matter, and a property test: any single pin moved on one side is reported and names that pin.
- [ ] Commit `Compare a schematic's nets with its board`.

### Task 3: Showing it

**Files:** Modify `crates/etchy-circuit/src/report.rs`, `crates/etchy-convert/src/{kicad.rs,altium_load.rs}`, `crates/etchy-gui/src/circuitview.rs`, `docs/TRUST.md`, `README.md`, `CHANGELOG.md`, `docs/{REQUIREMENTS.md,design/GUI_SPEC.md}`.

```
CHECKED AGAINST THE BOARD
  old: 532 pins agree
! new: 528 of 532 pins agree. Joined on the schematic, apart on the board: SPIFI_IO0, SPIFI_IO1 (U3.38, U5.5 / U3.40, U5.2)
```

- [ ] Tests first: each Review Focus 1 to 3 case, JSON, Markdown and HTML, no board, unreadable board, exit code unchanged.
- [ ] Real files: KiCad's demos and Mad_RP2040 on KiCad 9 and 10; altium_monkey's examples, where the only expected mismatch is Hydroscope's `SPIFI_IO0` and `SPIFI_IO1`. Then break one connection in a copy of each schematic and confirm it is named.
- [ ] Commit `Warn where a schematic and board disagree`.
