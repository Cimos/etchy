# Release zips implementation plan

**Goal:** Two release zips open as one sensible comparison, with a list of what one has and the other does not.

**Architecture:** Finding sets, matching them and listing what is missing are plain functions over names, sizes
and prints, in two files without I/O. The loader reads a zip into a release. The comparison picks the pair and
hands the viewer the board diff and a `ReleaseView` for the line, the list and the box.

**Tech stack:** Rust, egui, the `zip` crate that is there already. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-27-release-zips-design.md`

## Global constraints

- The window is 720 x 400 in every case. Arc limit 4.25 grid steps. A file with over 1 % control characters is no placement file.
- Never compare without saying which sets, never put two sets together, never say more than was checked:
  "Same kinds and numbers of files".
- Native viewer only. The browser build must still compile and names the sets in its error.
- No name or content of a private design in the repository.

## Review focus

- A zip with one set opens exactly as before (test: existing loader tests stay unchanged).
- One unreadable set must not hide the others, nor be hidden itself.
- Single boards that differ in size must not turn into a silent panel comparison.
- A reload or swap keeps the chosen pair.
- A release against a plain folder.

## Tasks

### Task 1: Reading fixes
Files: `etchy-core/src/{geom,placement}.rs`.
- [x] Tests: position columns before the layer, title above a CSV header, a row that is not lined up fails, a binary file is no placement file, an arc 4 steps off is read and one 5 steps off is refused.
- [x] Fix, run `cargo test -p etchy-core`, commit.

### Task 2: Sets
File: `etchy-gui/src/packsets.rs`. Produces `Sort`, `Entry { index, path, sort, print }`,
`PackSet { folder, also, gerbers, drills, files }`, `sets_of(&[Entry]) -> Vec<PackSet>` (empty for one board),
`print_of(&[u8], Sort) -> u64`, `left_out`.
- [x] Tests: one board, variants and panel, split folders, top folder, same set twice, placements that differ, prints without date and `TF.SameCoordinates`.
- [x] Implement, commit.

### Task 3: Matching and missing
File: `etchy-gui/src/release.rs`. Produces
`SetFacts { folder, also, size: Option<[i64; 4]>, is_panel }`,
`match_sets(old, new, fits) -> Match { Pair(usize, usize), Ask, SinglesDiffer(usize, usize), Nothing }`,
`Group`, `group_of(path, sort)`, `Inventory`, `missing(&Inventory, &Inventory) -> Vec<Difference { group, old, new, files }>`.
- [x] Tests: every row of the design's table, each group, 5 against 4 BOMs, a variant that is gone.
- [x] Implement, commit.

### Task 4: Loading and comparing
Files: `loader.rs`, `sources.rs`, `jobs.rs`. A zip with several sets becomes `LoadedSource::Release`; one with a
single set stays a board and has its inventory with it. `compute_diff` takes the picked pair and returns the `ReleaseView`.
- [x] Tests: pair found, asked, singles differ, nothing fits, unreadable set, release against a folder, pick kept over reload and swap.
- [x] Implement, commit.

### Task 5: On screen
Files: `releaseview.rs` (new: line, list, box), `opening.rs`, `main.rs`. Small window always; slot shows the sets.
- [x] Tests: the words on the line and in the list; box offers only what fits. Look at it on screen with one and with ten sets.
- [x] Implement, commit.

### Task 6: Finish
- [x] The six real zips, locally: each opens in under 15 seconds, and the pair of releases says what is missing.
- [x] GUI_SPEC, REQUIREMENTS, TRUST, CHANGELOG. All checks, web build included. Fresh review. Pull request.
