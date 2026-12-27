# Comparing a board with one on a panel

Status: draft, waiting for approval by the owner. Date: 2026-12-27.
Second step after `2026-12-27-release-zips-design.md`.

## Why

The owner wants the main differences between two releases, and what is missing. One release can have the
single board and a panel, and the next only a panel with its boards further apart. The panels can't be compared, since
nothing lines up after the first row. In 0.7.0 etchy says so and asks for an export. The board is on that panel, though, and
etchy can find it.

## What the user gets

```
Comparing: Single board, 65 x 30 mm, with one of 25 on the panel  [How]     8 missing in new  [Show]
[!] The new board may be larger: beside each board there is outline 13 mm further up, 2 holes, copper. Not compared.
```

`How` opens a box with the evidence:

- "All 178 holes of the old board are on the panel, 25 times. The next best place has 144."
- "The 25 boards are the same." Or which ones differ from the others.
- "Check: the same cut on the old panel gives back the old board."

## What was tried first

A throwaway version ran on two real releases on the owner's computer.

- **Finding it.** With the holes of the single board as a pattern, all of them lay on the panel at 25 places, in both
  releases. The next best place had 81 % of them, and the board upside down 85 %, since vias stand in rows.
- **Cutting it.** The cut on the old release's own panel gave back its single board: 0.03 of 1,309 mm2 of copper
  differed, all from rounding. On the new panel, three of the boards gave the same differences to 0.01 mm2.
- **What went wrong on the way**, and is now part of the design:
  - A rectangular cut took in copper of the panel's frame. The cut has to follow the outline of the board.
  - A position rounded to 0.02 mm put thin rims on every pad. The position has to be exact.
  - The new board had grown. A cut along the old outline shows nothing of that.
  - The moved board still had rims of rounding, 0.03 mm2 in all, that would mark every layer as changed.

## Rules

etchy never moved a board until now, and `CLAUDE.md` says "no auto-align". This is an exception with limits, not
the end of that rule. **Two single boards are still never moved.** It starts only if no two sets fit, and a set is taken for a
panel only if the board is found on it at least twice, or once if its folder or files are named a panel. The names alone decide nothing else.

| Rule | Value | Why |
|---|---|---|
| Holes in the pattern | at least 20, of at least 2 sizes | Fewer could fit by chance |
| Holes that have to be there, same size | at least 95 % | The next best place had 85 % |
| Lead over any place that overlaps it, or is there turned | at least 5 points | So that a row of vias is never taken for the board |
| A hole is there if it is within | 2 grid steps of the file, at most 5 um | Real ones were within 0.1 um |
| Turns that are tried | 0, 90, 180 and 270 degrees | Panels often turn boards |

A **whole board** is a place that meets all of these. Two whole boards never overlap: if two places do, nothing is compared. A place with
80 to 95 % that overlaps no whole board is named as "a board that differs" and not compared.

If a rule is not met, nothing is compared. The box says how far it came, such as "the best place has 84 % of the holes",
and asks for an export as today. The user can't override this.

## How it works

1. **Which sets.** The pair from folders with one name, or else etchy asks, as in 0.7.0. `Change` offers the others. Variants with the same
   holes can't be told apart by the search, so the line names the folders.
2. **Pattern.** The holes of the single board, by size. Slots are not used.
3. **Places.** Every place on the panel that has them. The position is the median of the differences, in nanometres.
4. **Which one.** All whole boards are compared with each other. The one nearest the lower left of the largest group that is the same is
   used. The line says "24 of 25 are the same", and the box names the others by row and column. If no group is more than half, etchy asks.
5. **Cut.** Both sides, along the outer edge of the single board's outline layer. Without a closed outline, nothing is compared. A
   hole or slot is in if its middle is. What the single board has outside its edge, such as silkscreen past it, is not compared, and a warning names the layers.
6. **The edge.** The outline on the panel is looked at around the place. Tabs and routed gaps leave holes in it, so it is not used to cut, but it
   has to agree: where the panel has a line inside the old edge, or none within 0.05 mm of the edge for more than 10 mm, the edge
   may have changed. The line says for how many mm, and that part is marked on the canvas. Copper there can be the panel's.
7. **Beside the board.** This is what repeats with every board outside the edge, halfway to the next board and at most 20 mm. It is looked for on
   *every* layer. If the old release has a panel, what is beside each board there too is taken off. The rest is said by layer: "outline 13 mm
   further up, 2 holes, copper on both sides". It is not compared, and the line says so. If only one board is found nothing repeats, and the line
   says that the surroundings were not judged.
8. **Rounding.** Differences that are nowhere wider than 2 um, or 4 grid steps if that is more and at most 5 um, come from moving the board. They
   are left out, on every layer. The measure is the width and never the area, so a missing pad can't be lost in it. The box says how many were left out.
9. **Drill files.** One release can have one file for all round holes, and the other one for plated and one for others. Holes of the cut are compared
   as one layer if the two sides split them differently, and a warning says so.
10. **Not compared:** outline and mechanical layers, beyond what 6 and 7 say, and placement files, since one for a panel can be for one board or for all. A warning names them.
11. **Check.** If a release has the single board and a panel, the same cut is made on that panel. More than 1 % of a layer's area, or any hole, and
    nothing is compared, as the panel is not of this board. Anything else that is left after rounding is said in the line, with the layer and its area.

It works in both directions: the panel can be on the old side. An unreadable single board counts as none, and the line says that it is there.

## On screen

- The canvas shows the board where the single one is. The panel is not shown.
- The line, the box and the exported report all say that one side was cut from a panel.
- A reload does the same again and has to meet the rules again.
- It starts by itself when no two sets fit. The missing list is the same as in 0.7.0.

## Not in this step

- Several different boards on one panel. The one that is found is compared, and the box says that there is more on the panel.
- Panel with panel, if neither release has a single board.
- Folders in the command line tool, and the browser build.
- Boards turned by other angles, or mirrored.

**It would be a failure if** etchy showed a difference that comes from the cut, or left out a change of the board without saying so.

## Approaches

- **Cut along the old outline and list what repeats beside it.** Chosen here: it shows small changes exactly, and says when the board has grown.
- **Find the new outline on the panel and cut along that.** Would show the grown part too. But panels join boards with tabs and routed gaps,
  so the outline is often open, and a wrong guess would hide changes.
- **Compare panel with panel, board by board.** Needs no single board. More work, and it does not say which copper is the board's.

## Limits

The search has to take under 2 seconds and the whole comparison under 20 on the largest of the real releases. A pattern of more
than 20,000 holes, or a panel with more than 500,000, uses the rarest sizes only. The limits for memory and points stay.

## How it is checked

- Made-up panels in tests: 1 to 25 boards, each turn, a hole moved, one board that differs, two kinds of board, a board that grew, shrank or got a notch, tracks in
  the part that grew, a grid of vias that fits almost everywhere, a board that looks the same upside down, no outline, 19 holes, a panel that is not named one. Each has to be found exactly, said or refused.
- A pad of 0.1 mm that is missing has to show on every layer.
- A property test: a random board put on a random panel comes back without any difference.
- The two real releases, on the owner's computer only. Nothing of them goes into the repository.

## Left to the builder

The exact words, where the box sits, and how the search is made fast.
