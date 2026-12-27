# Board from a panel implementation plan

**Goal:** Compare a single board with the same board on a panel, with proof, and say what was not compared.

**Architecture:** A new pure module `etchy-core/src/panel.rs` finds the board by its holes, cuts it out and compares it.
The viewer calls it when no two sets of two releases fit, and shows its evidence and warnings in the existing line and box.

**Tech stack:** Rust, the geometry library that is there. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-27-board-from-panel-design.md`

## Global constraints

- At least 20 holes of 2 sizes; 95 % found; 5 points ahead of any overlapping or turned place; 5 um; turns 0, 90, 180, 270.
- Found twice, or once on a set that is named a panel. Two single boards are never moved.
- Rounding goes by width, 2 to 5 um, never by area.
- No override. No name or content of a private design in the repository.

## Review focus

- A changed pad or track that touches a rim of rounding must stay.
- A board that grew, shrank or got a notch must be said.
- A symmetric board or a grid of vias must be refused, not guessed.
- One odd board on the panel must not be the one that is compared.
- Slots, holes on the edge, negative layers.

## Tasks

### Task 1: Find
`find(single, panel) -> Result<Places, String>` with `Place { turn, dx, dy, holes }`. Holes come from the drill layers' geometry.
- [ ] Tests: 1 to 25 boards, each turn, 5 % missing, via grid, symmetric board, 19 holes, one size.

### Task 2: Cut and compare
`edge_of(board)`, `cut(board, place, edge)`, a diff that leaves out rims by width, drills with different splits as one layer.
- [ ] Tests: comes back without a difference, a missing 0.1 mm pad on each layer, rim with a pad on it, hole by its middle, no outline.

### Task 3: Edge, surroundings, sameness, check
- [ ] Tests: grown, shrunk, notch, tracks in the part that grew, one odd board of three, two kinds, check that fails.

### Task 4: Viewer
`ReleaseView` gets the evidence and warnings; `Change`, reload, swap and view keep working. Box "How".
- [ ] Tests end to end with zips; look at it on screen.

### Task 5: Finish
- [ ] The two real releases, locally, under 20 s. Docs, fresh review, pull request.
