# Trust model & limitations

etchy's core promise: **a missed change is the worst possible outcome.** A tool
that quietly shows the wrong diff is worse than no tool. So etchy is built to
**fail loud** — if it can't render something faithfully, it says so and stops,
rather than emitting a wrong-but-quiet result.

This page states what that guarantee rests on, and — just as importantly — what
etchy deliberately does **not** do.

## What backs the guarantee

- **Fail-loud, never wrong-but-quiet.** Every feature the engine can't render
  faithfully becomes a typed error, not a silent drop: unsupported Gerber
  constructs, ambiguous Excellon headers, parse failures. The third-party Gerber
  parser runs inside a `catch_unwind` boundary, so even a panic on hostile input
  becomes a clean typed error, never a crash mid-batch.
- **Same-board guard.** etchy diffs *revisions of one board* using absolute
  coordinates — it does **not** auto-align. If the two inputs' extents differ by
  more than a small tolerance (1 mm, or 2 % of span), it refuses with a "not the
  same board" error instead of producing a garbage overlay. The guard compares
  **physical board layers only** — documentation drawings (whose legend tables
  legitimately move/grow between revisions) and placement markers are excluded,
  so a regenerated drawing template doesn't read as a different board.
- **Deterministic integer geometry.** All geometry is quantized to a 1 nm
  fixed-point grid and diffed with a validated integer polygon-boolean engine, so
  a given input pair always yields byte-identical results.
- **A golden corpus + property + fuzz tests, in CI.** Synthetic board pairs with
  exact known deltas are checked against ground truth; property tests assert the
  invariants that make a diff trustworthy — `diff(A, A) = ∅`, add/remove symmetry
  (`removed(A,B) = added(B,A)`), non-negative finite areas, and determinism; and a
  fuzz-lite pass asserts the parser never panics on arbitrary bytes.
- **Aperture macros are resolved as images.** A macro primitive with exposure
  off erases only from that aperture's own image, and the hole it leaves is
  transparent when flashed (RS-274X §4.5.1.2) — a track running under a ring
  pad's hole stays unbroken, in dark and clear polarity alike, whatever the draw
  order. It is never applied as a layer-wide clear. The boolean passes that
  resolve such a macro image count against the same per-layer span ceiling as
  polarity spans, so a crafted macro cannot turn one flash into hours of work.
- **Negative images keep their meaning.** A layer declaring
  `%TF.FilePolarity,Negative` draws clearances, so its `added`/`removed` are
  swapped to keep speaking in material, and the CLI says so. A negative layer
  paired with a positive re-export of the same layer is refused (their images
  are complements), never diffed.
- **Amplification limits.** Per-layer ceilings on emitted contours, total points,
  and polarity spans mean a tiny crafted file fails loud instead of exhausting a
  CI runner's CPU/RAM. Schematic-PDF inputs are bounded the same way — a per-page
  pixel cap (50 MP), a page-count cap (1024 per document), and a whole-run raster
  budget across both documents (`MAX_TOTAL_PIXELS`, 400 MP ≈ 1.6 GB RGBA) — all
  checked from the page sizes before a single page is rendered.

## Limitations (by design or not-yet)

- **Same-board revisions only.** No registration/auto-alignment. Diffing two
  genuinely different boards is out of scope and is rejected, not attempted.
- **Coordinate-format mismatch is flagged, not reconciled.** If the two revisions
  were exported with different `%FS`/unit settings, identical geometry quantizes
  onto different grids and produces spurious sub-µm "rim" differences; etchy
  **warns** about this rather than silently massaging it. Incremental notation
  (`%FS…I…`, or the deprecated `G91`) is not rendered at all — it fails loud
  rather than being read as absolute (#305).
- **Gerber arcs need a declared quadrant mode.** An arc (`G02`/`G03` draw)
  before any `G74`/`G75` fails loud: pre-2012 RS-274X made single-quadrant the
  implicit default while every modern exporter emits `G75`, so guessing either
  way risks a wrong centre with no error. Add `G75*` to the file.
- **Excellon scope.** Drill hits (circles), `G85` canned slots, routed
  (`M15`…`M16` / `G01`) slots, `R` repeat codes, headerless files, inline digit
  formats, and feed/speed tool fields are supported. **Arc routing** (`G02`/`G03`
  rout) and **incremental coordinates** fail loud. Coordinates with
  zero-suppression but no declared `LZ`/`TZ` mode fail loud rather than guess
  hole positions, as do decimal-less `LZ` coordinates with no declared digit
  format. Decimal-less `TZ` coordinates with no declared format use the
  conventional 2:4 inch / 3:3 metric split, and the report carries a warning
  naming the file and the assumed split.
- **Pick-and-place is placement geometry, not a BOM.** Each component is rendered
  as a marker at its centroid + rotation and diffed geometrically (moved / rotated
  / added / removed parts show up); etchy does **not** compare values, footprints,
  or nets. Coordinates are converted to millimetres from the unit the file
  declares (Altium `Center-X(mil)` / `(in)` column brackets, KiCad
  `## Unit = inches`); an unrecognised unit, or X and Y in different units,
  fails loud, and a file that declares no unit is assumed millimetres. All parts
  land on one `placement` layer (top/bottom sides aren't split yet).
- **Region counts use a small noise floor** so sub-nanometre tessellation slivers
  aren't counted as changes; the changed *area* is always exact.
- **Explicit non-goals:** DRC and IPC-2581 / ODB++ ingestion.
- **Schematics and KiCad boards (from 0.5.0):** see [Schematics](#schematics) and
  [KiCad boards](#kicad-boards).
- **etchy's own board reader:** draws boards of KiCad 6 to 10 without KiCad. See
  [Without KiCad](#without-kicad). Boards of other versions, and Altium `.PcbDoc`, are refused.

## Release zips

- Sets of Gerbers that differ in anything but the date, the program, comments and Altium's export ID are kept apart.
- Two boards in one folder are not told apart. They load together, as a folder does, with a warning that names two files for one layer.
- A drill file beside a board and its panel goes with the one whose name it starts with. If that is not clear it is left out, with a warning.
- The list of what is missing counts files by their kind, which it takes from their names. It does not say that a BOM or a drawing is right,
  and a file with an unusual name is listed by its ending.
- Two panels are compared as a whole. If the boards on them are laid out differently, etchy refuses the pair.

### A single board against a panel

This is the only case where etchy moves a board. It does so with proof, or not at all:

- At least 20 round holes of 2 sizes, 95 % of them on the panel within 5 um and with the same size, and at least 5 points more than any
  place that overlaps it. No two places with 95 % can overlap. A board that looks the same upside down is refused. So is one that is there only once, unless the files say panel.
- All boards on the panel are compared with each other, and one of the largest group that is the same is used. The others are named.
- If the single board's release has a panel with that board as well, the same cut is tried on that. A hole or 1 % of a layer that differs is a reason to stop.

What it leaves out, and says:

- Differences nowhere wider than 2 to 5 um, and holes that moved or changed their size by 5 um or less, which come from moving the board.
  This goes by width, so a small pad is never among them.
- What is past the edge of the single board. If the board has grown, etchy says what is beside every board, and does not compare it.
- Outline, mechanical layers and placement files. etchy checks the edge and the cutouts against the outline on the
  panel, by the middle of the drawn line to 0.05 mm, and warns. Less than 5 mm of edge or 0.3 mm of other lines is not said.
- Copper under a wide outline, and plating or depth if the two releases split their drill files differently.
- Another board beside each one can look like the board has grown. The warning names both.
- Turns other than quarters, mirrored boards, and a panel with several kinds of board.

## Schematics

From 0.5.0, two KiCad schematics are compared as circuits: parts, fields, nets and
design variants. A net change that is missing from the list is the failure this is built
against. What is different for Altium projects is [below](#altium-projects).

What backs it:

- **Every list is rebuilt.** Before anything is shown, separate code takes the old
  circuit, applies only the changes in the list, and compares the result with the new
  circuit: every part, field, pin, net and variant. If anything differs, etchy gives an
  error and no list. Random edits to random circuits test this, and removing any one
  entry from a correct list has to make it fail.
- **KiCad's word is not enough.** KiCad reports success when a sheet file is missing,
  and when two parts share a number and one is dropped. etchy reads the sheet files
  itself and stops unless KiCad returned every sheet, every part and every symbol of it.
  So a project with several top-level sheets gives an error with a KiCad that leaves them
  out, as 9.0.9 and 10.0.5 do. 10.0.9 reads them.
- **Every unit of a part is compared.** The symbols of one part can have different
  fields and settings, and KiCad's netlist gives one answer for all. etchy reads each
  symbol from the files, lists a difference as, for example, `value (unit B)`, and warns
  that the units do not agree. Adding a unit is listed, also when its pins connect to
  nothing. Several fields with one name are each compared, with a warning. From the files
  too come the things KiCad's netlist leaves out: "exclude from simulation", private
  fields, and part of what a variant changes.
- **Text variables count.** Text from the files is compared with the project's text
  variables filled in. Where it isn't certain what KiCad would write, as with a variable
  inside another or a reference to another part, the text is compared as written together
  with what it uses, and a warning names it.
- **Nothing is assumed to be covered.** A test changes every field and every setting of
  every symbol in the cases, and every text variable of the projects, one at a time, on
  real KiCad 9 and 10. Each change has to be listed on the right part.
- **Real KiCad 9 and 10 in CI,** on small schematics with one known edit each. The
  expected lists are written by hand.
- **The design is not touched.** KiCad runs on a temporary copy.

A design can come from anyone, so opening one is limited:

- **No program is run until both designs have been read,** and none from a folder of
  either design, also not through a link.
- **A name in a design can't lead to another computer.** On Windows, even asking whether
  `\\server\share\x` exists connects to that server and can send it your login. Such a sheet
  name, or a link to one, is refused before it is touched, on every system. The exception
  is the share the design itself was opened from.
- **KiCad's `PATH` leads to neither design,** and the settings for Python (`PYTHON...`) are
  not passed on. KiCad gets the rest of the environment, where it finds its own settings.
- **KiCad gets only what etchy has read.** The temporary copy is written from the bytes
  etchy checked, as plain files in one folder with names that etchy makes up. No name from
  the design is used for a file or left where KiCad takes a sheet's file from. Library
  tables and settings that name files are left out. Tests try this on real KiCad 9 and 10.
- **The names in the copy don't get into the result.** They have a random part that is new
  on each run and is nowhere in the design, so etchy can tell them from the design's own
  text and put the real names back. KiCad 10 can calculate with text, and etchy can't undo
  that. A design with a calculation (`@{...}`) that also uses a file's or the project's
  name in text, such as `${FILENAME}`, gives an error with KiCad 10.
- **A sheet's file has to be the one KiCad opens.** etchy refuses a name that KiCad reads
  as something else than it says: with `${...}` in it, a home folder (`~/`), an address, or
  spaces at its ends. `\` is a folder, as in KiCad, also on Linux and macOS. A file there
  with `\` in its own name is refused if a sheet uses that name.
- **Files from before KiCad 6 are refused,** and so are files with comments or other
  writing that KiCad does not produce, because KiCad could read those in another way than
  etchy. Save them in KiCad 9 or 10 first. Files in the formats of KiCad 6, 7 and 8 are
  read and tested with cases rewritten to them. KiCad's demos have a few files saved by
  7 and 8, which were read too, but no file saved by KiCad 6 has been tried.
- **A few small files can't stand for millions of parts.** Reading stops at 20,000 sheets,
  200,000 symbols or 200 MB of text, with every sheet counted each time it is used, before
  any of it is built. All files of a design together may be 200 MB.

What it can't catch:

- **KiCad misreading a connection.** The nets are KiCad's. If it joined two wires that
  the drawing keeps apart, in both revisions or in one, etchy would compare what KiCad
  said. The [check against the board](#checking-a-schematic-against-its-board) can show
  this, if the design has a board.
- **Parts that swap everything at once.** If the stored ids are lost, and two identical
  parts swap both their numbers and their connections, the new files say the same as the
  old ones.

What is not compared:

- **Parts whose number starts with `#`,** if they are not power symbols. KiCad leaves
  them out of its netlist, usually on purpose, as with logos. etchy warns and names them,
  on each side that has them. A symbol counts as a power symbol if its library entry says
  so or if it has a single power pin.
- **A unit near a rule area, on another sheet than the rest of its part.** A KiCad 10
  rule area can leave out what is inside it. For such a unit KiCad does not say, so etchy
  warns and names it. "Exclude from simulation" on a rule area is never in the netlist.
- Net classes, no-connect marks on pins that stay unconnected, and the KiCad 10 setting
  that joins pins with the same number (jumpers).
- A project text variable that nothing uses.
- The title block, and anything only drawn: text, graphics, positions, and the copy of a
  part's number that KiCad keeps beside the one it uses.
- Net names that KiCad made up are counted when they change, not listed. A label that a
  person typed is always a name, even if it looks like `Net-(R1-Pad1)`.
- `~`, KiCad's old sign for an empty field, may or may not count as empty, depending on
  the KiCad version. Both sides are always read with the same one.

Pin types, such as input or power, are compared. Spaces at the end of a value are too,
though KiCad 10 drops them.

A schematic that is a sheet of a project up to four folders above can be opened by
itself, with a warning that it is only a part.

### Checking a schematic against its board

A board file stores its own parts, pads and nets. If the design has a board, etchy checks
that both join the same pins. This is a second answer, apart from what KiCad or
altium_monkey says about the schematic: no net of the schematic goes into it. Only the
numbers that name parts and pins are used to find the same pin on both sides.

- For KiCad it is the `.kicad_pcb` of the same name beside the schematic, which etchy reads
  itself. For Altium it is each `.PcbDoc` that the project lists. altium_monkey reads it from
  a copy that has only the parts, pads, nets and texts of the board, and etchy checks that no
  part, pad or net is left out.
- **It is only a warning.** The board does not decide what is in the list of changes, and
  never changes the exit code. A design that is refused stays refused.
- **It comes first if it has to.** If the two boards do not agree with their schematics in the
  same way, and some of those pins are in no net change of the list, the check is shown above
  the list. It names the pins and says that a net change may be missing. It is also above the
  list if that has no net change and a board does not agree.
- **It says how much was compared:** the number of pins that agree, and how many could not be
  compared. Those have no pad, are on a part that the board does not have or that is marked as
  not on the board, or are only joined with pins that the other side does not have. Without a
  board, or with one that can't be read, it says that nothing was checked, and why.
- Names of nets do not matter, only which pins are together. Two nets of one name in an
  Altium board are still two.
- **A pin can have several pads,** with one number or, in Altium, as the symbol says. If they
  are not all on one net, the pin is named and does not count as agreeing. It does not join
  the nets of its pads either: a net that is whole only through such a pin is reported as cut.
  In a KiCad board an opening for paste that has no net is not counted as a pad.

What it does not show:

- Which of the two is right. A board that is behind its schematic differs as well. etchy says
  how many parts are missing on it.
- A connection that both have wrong, or a pin that has no pad. The copper itself is not
  looked at, only the net that each pad says.
- Of several boards in one Altium project, one on which fewer than half of the parts are
  known on the schematic. It is named as not checked.

It was tried on KiCad's own demos with KiCad 9 and 10 and on the examples of altium_monkey. A
connection that is broken there on purpose is named, with its pins.

### Altium projects

Two `.PrjPcb` files are compared in the same way, and the list is rebuilt in the same way.
The nets come from altium_monkey, a separate Python package that is not made by Altium.
It works out what Altium would do, so it can be wrong where Altium is not.

What etchy checks, because altium_monkey reports success without them:

- **Every sheet, part, unit and pin.** etchy reads each `.SchDoc` itself and stops if
  one is not in the answer. altium_monkey leaves out a sheet that it can't read, a second
  top sheet of a project with sheet symbols, and everything after the number of records
  that a file states.
- **Plain connections.** Which kinds of connection etchy checks is in the table below.
- **Fields and variants come from the files.** For each unit of a part, etchy takes the
  parameters, footprint, its map of pins to pads and the symbol from the sheet, and what a
  variant changes from the project file. Where altium_monkey has the same text, the two
  have to agree, apart from blanks at the ends, which it leaves out.
- **Text made from other text,** such as `=Value`, is filled in if it is a single name that
  can mean only one thing: a parameter of the part, or one that all sheets, sheet symbols
  and the project above it agree on. Otherwise it is compared as written with all that it
  uses, and a warning names it.
- **Names that nobody typed.** altium_monkey marks these unreliably. etchy takes
  `NetR3_1` as made up only if R3.1 is on the net and no label or port says so.
- **Several nets of one name** that are not connected are all kept, and shown with their
  sheets.
- **The project's own numbers for parts in channels** come from the `.Annotation` file. An
  entry that has no effect in altium_monkey, or that does not clearly say which part it is
  for, gives a warning and is compared as text on the parts it could be for. The number on
  the board can then be another one than etchy shows.

Who answers for each kind of connection:

| Connection | etchy |
|---|---|
| Pins that touch, and wires that meet at an end or in a T | checks that they are one net |
| A junction dot where two wires cross | relies on altium_monkey |
| Net labels, power ports and off-sheet connectors | relies on altium_monkey; a name that is on no net in the answer gives a warning; one that starts with `=` is refused |
| Ports and sheet entries | relies on altium_monkey; one that leads nowhere gives a warning, and an error if the files have both sides |
| Buses, bus entries and signal harnesses | accepts only what altium_monkey was seen to join, as listed below, and refuses all else |
| `Repeat(...)` sheet entries, one net of a bus for each channel | refuses, for the same reason |
| A hidden pin joined to a net by name | refuses if the file says the net and altium_monkey does not have it there; if the file does not say it, a warning |
| Pins that are not connected | checks that every pin is in the answer |

"Relies" means that a mistake of altium_monkey is not seen. Each of these was tried on small
designs made for it, and the example projects use most of them.

altium_monkey leaves some buses and harnesses unconnected and says nothing, so etchy goes by
a list of what is known to work. Every bus, bus entry, harness line, harness connector and
harness entry, and every port, sheet entry, label and off-sheet connector for a range or a
harness, may only meet what the list has as joined. Anything else ends with an error that
says which it is and where. Single wires and net labels work instead.

For the list, every two kinds of thing were drawn where they can meet: about 7,000 small
projects, most with the sides both ways round, in each kind of project, below a repeated
sheet symbol, and on and off the grid. A pair is joined only if altium_monkey put the pins of
both sides on one net in all of them. A pair that is not on the list was not drawn, and is
refused as well.

More than two things together were tried with drawings that have three on one line, and with
random designs: for each of those the nets are worked out from what was meant when it was
drawn. In over 12,000 of them that etchy accepted, altium_monkey had every net as meant. A
test draws a part of them, and the whole list, again. Another one checks that etchy accepts
the drawings of the list that are joined and no others.

Found that way, and refused:

- A harness that goes on through a sheet, where a connector for it on that sheet lacks an
  entry which the harness has elsewhere, also if that connector is on another line. No
  connector for it on that sheet is fine, and so are complete ones.
- Sheet entries or ports of one name for a harness on several lines of a sheet, as for a
  sheet that is used twice, unless each line has something on every net. A net that one lacks
  is joined to the other.
- A port for a single net on a sheet where a sheet entry for a harness has the same name.
- A sheet entry for a bus on a repeated sheet symbol with nothing on it. With a piece of bus
  on it the channels are joined.
- A bus that has its name only from a port or sheet entry, if one of its nets has the same
  name as a net elsewhere on the sheet: one with a net label, or of another such bus.
  Two buses of a sheet that is used twice are fine if each goes on to a port or sheet entry
  with another name. A net label on the bus makes it certain.
- A pin, port, sheet entry or power port right at a harness entry, without a wire, at a place
  off the 10 mil grid.

These have to be written as in the drawings, or they are refused:

- A range is `D[0..7]`, up or down, with up to 1,024 nets. All ranges on one bus have as many
  nets, and a bus has one name. A net that leaves it has the name of one of its nets.
- All that is on one harness has the same harness type, and so have a sheet entry and its
  port. The entries of a harness connector have different names.
- The same name is written alike everywhere, also in large and small letters.
- Ports are level, and entries are at the left or right of their box.

(H) is for projects that join their sheets through sheet entries: hierarchical ones, and
automatic ones that have sheet entries. (F) is for flat and global ones, and automatic ones
without entries. Without either it holds for all in which it can be drawn. A label, port,
power port or off-sheet connector that is only called that is for a single net, or for a
harness where the row is about harness lines or about one name.

<details>
<summary>What altium_monkey 2026.11.26 joins of buses and harnesses</summary>

<!-- joins: written by a test, see CONTRIBUTING.md -->

| Where | One | Joined with | Not joined with, so refused |
|---|---|---|---|
| touching, off the grid | end of a bus | end of a bus, middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label, junction | harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry |
| touching | end of a bus | end of a bus, middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label, junction | harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry |
| on one bus | end of a bus | end of a bus, middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range, off-sheet connector of a range |
| touching, off the grid | middle of a bus | middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | middle of a bus | middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one bus | middle of a bus | middle of a bus, label of a range, port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label, junction | harness entry of a range, off-sheet connector of a range |
| touching, off the grid | label of a range | - | label of a range, port of a range, sheet entry of a range, harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | label of a range | - | label of a range, port of a range, sheet entry of a range, harness entry of a range, off-sheet connector of a range, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one bus | label of a range | port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range, off-sheet connector of a range |
| touching, off the grid | port of a range | - | port of a range, sheet entry of a range, harness entry of a range, off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | port of a range | - | port of a range, sheet entry of a range, harness entry of a range, off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one bus | port of a range | port of a range, sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range, off-sheet connector of a range |
| touching, off the grid | sheet entry of a range | - | sheet entry of a range, harness entry of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, port, sheet entry, harness entry, junction |
| touching | sheet entry of a range | - | sheet entry of a range, harness entry of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, port, sheet entry, harness entry, junction |
| on one bus | sheet entry of a range | sheet entry of a range, bus entry, end of a wire with a label, middle of a wire with a label | harness entry of a range |
| touching, off the grid | harness entry of a range | - | harness entry of a range, off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | harness entry of a range | - | harness entry of a range, off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one bus | harness entry of a range | - | harness entry of a range, off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label |
| touching, off the grid | off-sheet connector of a range | - | off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, harness entry, junction |
| touching | off-sheet connector of a range | - | off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, harness entry, junction |
| on one bus | off-sheet connector of a range | - | off-sheet connector of a range, bus entry, end of a wire with a label, middle of a wire with a label |
| touching, off the grid | end of a harness line | end of a harness line, middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry, junction | end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, power port (H), off-sheet connector, port (H), sheet entry |
| touching | end of a harness line | end of a harness line, middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry, junction | end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, power port (H), off-sheet connector, port (H), sheet entry |
| on one harness line | end of a harness line | end of a harness line, middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| on one harness line with a connector | end of a harness line | end of a harness line, middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| touching, off the grid | middle of a harness line | middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, power port (H), off-sheet connector, port (H), sheet entry, junction |
| touching | middle of a harness line | middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, power port (H), off-sheet connector, port (H), sheet entry, junction |
| on one harness line | middle of a harness line | middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry, junction | power port (H), off-sheet connector, port (H), sheet entry |
| on one harness line with a connector | middle of a harness line | middle of a harness line, harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| touching, off the grid | harness connector | port with a harness type, sheet entry with a harness type | harness connector, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | harness connector | port with a harness type, sheet entry with a harness type | harness connector, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one harness line | harness connector | harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| on one harness line with a connector | harness connector | harness connector, port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| touching, off the grid | port with a harness type | - | port with a harness type, sheet entry with a harness type, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | port with a harness type | - | port with a harness type, sheet entry with a harness type, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one harness line | port with a harness type | port with a harness type, sheet entry with a harness type, harness entry with a harness type (H), label (H), port (F), harness entry (H) | harness entry with a harness type (F), label (F), power port, off-sheet connector, port (H), sheet entry, harness entry (F) |
| on one harness line with a connector | port with a harness type | port with a harness type, sheet entry with a harness type, harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| touching, off the grid | sheet entry with a harness type | - | sheet entry with a harness type, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, port, sheet entry, harness entry, junction |
| touching | sheet entry with a harness type | - | sheet entry with a harness type, harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, port, sheet entry, harness entry, junction |
| on one harness line | sheet entry with a harness type | sheet entry with a harness type, harness entry with a harness type, label, harness entry | power port, port, sheet entry |
| on one harness line with a connector | sheet entry with a harness type | sheet entry with a harness type, harness entry with a harness type, label, harness entry | power port, port, sheet entry |
| touching, off the grid | harness entry with a harness type | - | harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| touching | harness entry with a harness type | - | harness entry with a harness type, end of a wire with a label, middle of a wire with a label, end of a wire, middle of a wire, pin, label, power port, off-sheet connector, port, sheet entry, harness entry, junction |
| on one harness line | harness entry with a harness type | - | harness entry with a harness type, label, power port, off-sheet connector, port, sheet entry, harness entry |
| on one harness line with a connector | harness entry with a harness type | harness entry with a harness type, label, power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| on one bus | bus entry | bus entry, end of a wire with a label, middle of a wire with a label | - |
| on one wire | bus entry | bus entry, pin, label, power port, off-sheet connector, port, sheet entry, harness entry | end of a wire, middle of a wire |
| touching, off the grid | bus entry | end of a wire with a label, middle of a wire with a label, pin, label, power port, off-sheet connector, port, sheet entry | end of a wire, middle of a wire, harness entry |
| touching | bus entry | end of a wire with a label, middle of a wire with a label, pin, label, power port, off-sheet connector, port, sheet entry | end of a wire, middle of a wire, harness entry |
| on one bus | end of a wire with a label | end of a wire with a label, middle of a wire with a label | - |
| touching, off the grid | end of a wire with a label | harness entry | - |
| touching | end of a wire with a label | harness entry | - |
| on one bus | middle of a wire with a label | middle of a wire with a label | - |
| touching, off the grid | middle of a wire with a label | harness entry | - |
| touching | middle of a wire with a label | harness entry | - |
| touching, off the grid | end of a wire | harness entry | - |
| touching | end of a wire | harness entry | - |
| on one wire | end of a wire | harness entry | - |
| touching, off the grid | middle of a wire | harness entry | - |
| touching | middle of a wire | harness entry | - |
| on one wire | middle of a wire | harness entry | - |
| touching, off the grid | pin | - | harness entry |
| touching | pin | harness entry | - |
| on one wire | pin | harness entry | - |
| on one harness line | label | - | power port, off-sheet connector, port, sheet entry, harness entry |
| on one harness line with a connector | label | power port (F), port (F), harness entry | power port (H), off-sheet connector, port (H), sheet entry |
| touching, off the grid | label | - | harness entry |
| touching | label | - | harness entry |
| on one wire | label | harness entry | - |
| on one harness line | power port | - | power port, off-sheet connector, port, sheet entry, harness entry |
| on one harness line with a connector | power port | power port (F), port (F), harness entry (F) | power port (H), off-sheet connector, port (H), sheet entry, harness entry (H) |
| touching, off the grid | power port | - | harness entry |
| touching | power port | harness entry | - |
| on one wire | power port | harness entry | - |
| on one harness line | off-sheet connector | - | off-sheet connector, port, harness entry |
| on one harness line with a connector | off-sheet connector | - | off-sheet connector, port, harness entry |
| touching, off the grid | off-sheet connector | - | harness entry |
| touching | off-sheet connector | - | harness entry |
| on one wire | off-sheet connector | harness entry | - |
| on one harness line | port | - | port, sheet entry, harness entry |
| on one harness line with a connector | port | port (F), harness entry (F) | port (H), sheet entry, harness entry (H) |
| touching, off the grid | port | - | harness entry |
| touching | port | harness entry | - |
| on one wire | port | harness entry | - |
| on one harness line | sheet entry | - | sheet entry, harness entry |
| on one harness line with a connector | sheet entry | - | sheet entry, harness entry |
| touching, off the grid | sheet entry | - | harness entry |
| touching | sheet entry | harness entry | - |
| on one wire | sheet entry | harness entry | - |
| touching, off the grid | harness entry | - | harness entry, junction |
| touching | harness entry | - | harness entry, junction |
| on one harness line | harness entry | - | harness entry |
| on one wire | harness entry | harness entry | - |
| on one harness line with a connector | harness entry | harness entry | - |
| sheet entry and port below | sheet entry of a range | port of a range | - |
| sheet entry and port below, flat or global | sheet entry of a range | - | port of a range |
| sheet entry and port below, repeated | sheet entry of a range | port of a range | - |
| sheet entry and port below | sheet entry with a harness type | port with a harness type | - |
| sheet entry and port below, flat or global | sheet entry with a harness type | - | port with a harness type |
| sheet entry and port below, repeated | sheet entry with a harness type | - | port with a harness type |
| sheet entry and port below | sheet entry | - | port with a harness type |
| sheet entry and port below, flat or global | sheet entry | - | port with a harness type |
| sheet entry and port below, repeated | sheet entry | - | port with a harness type |
| same name on one sheet | port of a range | port of a range (F) | port of a range (H) |
| same name on two sheets | port of a range | port of a range | - |
| same name on one sheet | port with a harness type | port with a harness type (F) | port with a harness type (H) |
| same name on two sheets | port with a harness type | port with a harness type | - |
| same name on one sheet | label of a range | label of a range | - |
| same name on two sheets | label of a range | label of a range | - |
| same name on one sheet | label | label | - |
| same name on two sheets | label | label | - |
| same name on one sheet | off-sheet connector of a range | - | off-sheet connector of a range |
| same name on two sheets | off-sheet connector of a range | - | off-sheet connector of a range |
| same name on one sheet | off-sheet connector | - | off-sheet connector |
| same name on two sheets | off-sheet connector | - | off-sheet connector |
| same name on one sheet | port | port (F) | port (H) |
| same name on two sheets | port | port | - |
| same name on one sheet | power port | power port (F) | power port (H) |
| same name on two sheets | power port | power port | - |
| both ends of a port | port of a range | - | port of a range |
| both ends of a port | port with a harness type | port with a harness type | - |
| several names on one line | label of a range | - | label of a range |
| several names on one line | label | - | label |
| one name twice on one line | label of a range | label of a range | - |
| one name twice on one line | label | label | - |
| ranges that overlap | label of a range | label of a range | - |
| bus entries on a bus without a label | end of a bus | port of a range, sheet entry of a range | - |
| range and the name of one member | label of a range | label | - |
| harness connectors with other entries | harness connector | harness connector | - |
| on one harness line, and the label nowhere else | port with a harness type | label | - |

<!-- end of joins -->

</details>

On the six example projects of altium_monkey 2026.11.26 that come with a board, 2,847 of
2,851 pins are joined as on the board. The other four are on two nets that one schematic
joins and its board does not. That is the only version tested. Another one gives a warning.

A project can come from anyone, so all that is said above about opening a design holds
here too, and:

- **Python gets a project that etchy writes.** It has the settings for naming nets, the
  parameters and the variants, and lists only the sheets that etchy has read, in one folder
  under etchy's own names. Every record of a sheet is written anew. File names, libraries,
  templates, pictures and drawn text are left out, and the copy is read again to see that
  this is so. The `.Annotation` file of a project, which numbers parts in channels, goes
  along in the same way.
- **What belongs to a design is told by the folder itself** and not by how its path is
  written, at every link on the way. What can't be told counts as belonging to it.
- **What etchy does not know, it refuses:** a record of an unknown kind, or one written in
  another way than Altium writes it. The same goes for a project file with an odd character
  in a line, where another program could see a new line and so a sheet that etchy does not.
- **Nothing is loaded from either design.** Python runs isolated (`-I -S`). etchy's script
  adds the packages of that Python itself, without running the code that a `.pth` file can
  hold, and refuses a Python that is in a design's folder or leads into one. Python gets
  only the few environment variables it needs, and a `PATH` without either design's folders
  and without entries that depend on the current folder. A package may start a program only
  while it is imported, by its whole path, and not from a design. While a
  project is read, the script also refuses to write files, start programs or use the
  network. That is only a second line of defence: Python does not report everything that a
  package does.
- Reading stops at 5,000 sheets, 100,000 parts or 60 MB of records, with every sheet
  counted each time it is used. altium_monkey can take a few gigabytes of memory near that
  limit. It is stopped after two minutes, or later for a large project, up to 15 minutes. Work that a few
  lines could multiply, such as every wire against every compile mask, has a limit too, and
  ends with an error and never with a part of the result.

These give an error, because altium_monkey 2026.11.26 gets them wrong or can't say, and a
change could be missed:

- A sheet entry such as `Repeat(IN)`, which gives each channel its own net of a bus.
  Channels without such entries work.
- A bus or a signal harness that meets something in a way that is not joined in the list
  above. Among them are a bus in a harness, a harness into a repeated sheet symbol, a bus or
  harness on an off-sheet connector, one drawn with an ordinary wire, and two sheet entries
  that touch without a line between them.
- A name with a raised digit such as `10m²`, a net name that starts with `//`, and a compile
  mask over only some of a part.
- A hidden pin that Altium joins to a net by name.
- A net label or port that starts with `=`.
- A sheet symbol whose sheet is not in the project, and anything else that altium_monkey
  itself calls an error.

What etchy can't catch:

- **What the first table above leaves to altium_monkey,** and any connection that it adds.
  The list for buses and harnesses is about two things at a time, and the rest was found
  with random designs. A mistake that shows up in neither is not seen.
  The [check against the board](#checking-a-schematic-against-its-board) can show it, if
  the project has a board.
- **How Altium itself reads the file.** etchy has not been compared with Altium.

What is not compared:

- Parts and sheet symbols under a compile mask, and graphical symbols, which are in no
  netlist. A warning names each. A mask that is folded up does nothing.
- Net classes, differential pairs and other directives, no-ERC marks, parameters of pins,
  footprints other than the current one, and names that the `.Annotation` file gives nets.
- What a variant says of a part that is gone, and what an alternate part is: its entry in
  the project file is compared as text.
- Sheets that are in the project and have no parts, if altium_monkey leaves them out.
- What Altium keeps beside the project, such as the `.PrjPcbStructure` and `.Harness`
  files. The nets are worked out from the sheets.

### Marks on the sheet

The viewer shows a change on the sheet that KiCad or altium_monkey draws. etchy places the
marks from its own reading of the files, and never changes the list for them.

- **A ring needs proof.** etchy follows the wires, junctions, labels, ports and power names from each
  pin. It rings a pin only where that leads to the pin's own net. Otherwise the part gets a
  frame and a line says that the pin could not be placed for certain.
- **A sheet that does not agree has no marks.** If two pins meet on the sheet and are not on one net in the
  list, or a pin that should be connected touches nothing, the sheet is shown without marks and says why.
- **The drawing is checked too:** it must have the size of the sheet, and for KiCad the part numbers of that use of it.

How well this works, measured on public designs for 0.6.0:

| | Pins on a net with others that are ringed | Symbols read wrongly on purpose | Rings on a wrong net |
|---|---|---|---|
| KiCad 10, its own demos | 16,958 of 17,165 | 4,569 | 0 |
| KiCad 9, its own demos | 12,133 of 12,233 | 3,693 | 0 |
| altium_monkey, its examples | 2,669 of 2,680 | 1,044 | 0 |

What it can't tell:

- Two pins of one part on the same net can be taken for each other if etchy reads a symbol wrongly. The ring is then
  on the right part and net.
- Lines of a bus are followed by name only, and harnesses not at all, so more of those pins have a frame.
- A part's frame goes around its pins and lines as etchy reads them. There is no second source to check it against.

## KiCad boards

From 0.5.0, etchy can open two `.kicad_pcb` files. KiCad plots them to Gerber and drill
files, and those go through the same comparison as any fab pack.

What backs it:

- **KiCad's word is not enough.** KiCad reports success for a zone that was never filled
  and for a track on a layer that the board does not have, and plots neither. etchy reads
  the board file itself first. Then it looks in the plots for every track, via, pad,
  filled area and straight line of the file, at its place and on each of its layers, and
  counts every hole by size and by the layers it goes through. One that is missing is an
  error. So is an empty, unfinished or unexpected file, and one that says it is of another
  layer. Of the 19 boards in KiCad 10's demos, 18 can be compared from the command line.
  The other, RoyalBlue54L-Feather, has 183 vias with a drill of 0.00001 mm, which KiCad
  writes as 0; etchy names them and stops. Of KiCad's 19 board templates, 18 open. The
  other has a zone that was never filled, and opens with `--allow-unfilled-zones`.
- **The plots were checked against a second plot.** A test draws the pads, tracks, vias,
  filled areas and holes of both Mad_RP2040 boards straight from the file, with nothing of
  KiCad. On the inner layers the two are the same. On the outer ones KiCad draws the round
  ends of a few pads with corners, up to 5 microns inside the curve. Holes are at the same
  places to the micron, which is all KiCad writes.
- **Single edits are listed on their layers and on no other:** a track, a via, a hole, a
  pad, a filled area, text, the outline, and the mask and paste settings, on real KiCad 9
  and 10 in CI.
- **etchy's copy plots the same as the design.** A test has KiCad plot the design itself as
  well, and the files are the same but for the date. That holds for all of KiCad's demos
  and templates that can be opened.
- **Copper that is out of date is said, not hidden.** KiCad saves a board with whatever
  copper its zones had, and plots that. So a track moved into a zone and not filled again
  makes no difference in the plots. etchy does not judge that itself: it has KiCad 10
  fill the zones of a second copy, and compares the copper layers
  with those of the saved board. If they differ, every output says so beside the result and
  first of all warnings, for each side and layer: "B.Cu: refilling adds 84.0 mm² and removes
  3.0 mm²". The exit code stays as it is, unless you give `--fail-on-stale-fill`, which exits 1.
  - A difference counts if it is over 50 microns thick somewhere. The same KiCad fills a board
    in exactly the same way each time: that was measured on 17 of its demos and both Mad_RP2040
    boards. A board filled by KiCad 9 and again by 10 differs by slivers, up to 40 microns
    thick in places where nothing else had changed.
  - `kicad-cli --check-zones` gives the same copper as the filler in KiCad's editor. The
    copy has no copper in its zones before, so if KiCad did not fill them, that is seen in the
    same plot. Teardrops are
    taken as they were saved: up to 0.1 mm² on a layer that differs inside them is only a
    warning. A test
    changes everything that decides a fill, from text on copper and the gap of a pad to the
    net class of a net, and each has to be found.
  - Measured with 250 random edits of Mad_RP2040, each filled again by the filler of KiCad
    10's editor to see what is true: all 204 that made the copper out of date were reported,
    and none of the other 46.
  - Where it could not be checked, that is said in the same places, and `--fail-on-stale-fill`
    exits 2: KiCad 9 can't fill zones from the command line, the clearances are missing when
    the `.kicad_pro` file is not beside the board, and KiCad gets five minutes for it.
  - Many boards are out of date. Of the 18 demos of KiCad 10 that etchy opens, KiCad changes
    the copper of 8 when it fills them again, 9 fit, and 1 has no project file.

As with schematics, both designs are read before any program is run, no program is run from
their folders, and KiCad gets only a copy with etchy's own file names:

- The copy has the board, the project's text variables, net classes and board settings, and
  the design rules. KiCad 10 rules can change the mask and paste. Names of 3D models,
  drawing sheets, libraries and output folders are left out, and so are the names you gave
  to layers, because KiCad names its files after them.
- Files inside the board are left out, except fonts, which text is drawn with. A font has
  to be plain data with a proper checksum, and gets a name that etchy makes up. KiCad
  unpacks it into a folder that etchy removes.
- The finished copy is read again. If it has anything in it that etchy did not mean to
  write, or any other name of a file, etchy stops.
- What KiCad opens and writes for a board made to mislead it was looked at with `strace`:
  only the copy, the output folder, and KiCad's own settings and program files.
- A small file can't stand for a huge board: layers, items, text with variables filled in,
  fonts and what KiCad writes all have limits. etchy does not limit KiCad's memory.

What is not compared:

- **Copper that makes no difference.** The result is about the board that is made, not
  about objects. A track under a filled area of its own net can be moved or removed with
  nothing listed, because the copper is the same.
- **Zones as saved.** A zone's saved copper is compared, and not what KiCad would fill in now.
  etchy says when the two differ, as above.
- **The plot settings saved in the board.** Every board is plotted the same way. If a board
  has settings that would give the maker other files, such as silkscreen cut away at the
  mask, layers drawn on all others, or another origin, etchy lists them, and lists where the
  two boards differ.
- User, courtyard, fabrication, adhesive, margin, drawing and comment layers. The report
  names those with something on them.
- Pictures on the board, which KiCad does not plot. etchy warns if one is on a plotted
  layer.
- Design variants, counterbores and countersinks, back-drilled pads, and the filling,
  capping, plugging and covering of vias. etchy warns if a board has them. KiCad puts them
  in none of these files.
- The stackup, net names, part values, and everything else that is not drawn.
- **Text that isn't in the design.** Where text uses the date, the time, git or the path of
  the file, its name is drawn in its place, with a warning. Otherwise two runs would differ.
  `${FILENAME}` and `${PROJECTNAME}` are drawn with the real name, also with a warning.
- **Text in a font you don't have.** KiCad takes another one and etchy shows its message.
  Both sides are drawn the same way, but not as on a computer with the font.

KiCad fills in the variables of texts itself, and the plots show what it made of them. Only
what comes from outside the design is taken out before: in a plain text, the date, the time,
the path and git's state are drawn as their names, and the name of the file is that of the
design. Where these are in a text in a harder way, such as `${${A}}` or behind KiCad's signs
for brackets, KiCad draws the date, or the name and place of etchy's copy. etchy warns that a
difference there may not be real. A text with variables, or the value of one, of more than
10,000 characters or with more than 10 brackets in brackets is refused, and so is a board
whose text could come to more than 200 MB in KiCad. A board made for it can still make KiCad
slow or large on your own computer, until the time limit or Cancel stops it.

A zone that was filled and has no copper on a layer, as where another zone covers it, is a
warning. One that was never filled is an error. An item on a layer that is switched off is
an error only if it would have been plotted.

Files from before KiCad 6 are refused, and so are formats newer than KiCad 10. A large board
takes much memory: KiCad's largest demo, of 85 MB, 2.4 GB when it is compared with itself,
and KiCad up to 3 GB beside that.

### Without KiCad

If there is no KiCad, or it is older than the board, etchy draws the board itself.

- **It is compared with KiCad.** Tests draw made-up boards with every shape, pad, text and letter, and the two revisions of a
  real board, and compare each layer with what KiCad 6, 7, 8, 9 and 10 plot. Differences are a few um, where KiCad draws round
  shapes with corners, and a little more at the corners of mask openings if the board has a least width for the mask. 25 demo boards of KiCad were compared once by hand.
- **Nothing is left out without a word.** A record that etchy does not know is an error. One that it knows and can't draw is a
  warning: dimensions, text boxes, text in a font whose letters KiCad has not saved in the board, some marks and tabs in texts of KiCad 6, zones in a footprint, pads or vias
  with another shape on each layer, and in boards of KiCad 6 those with copper only on the layers that use it.
- **Settings of an export don't count,** such as silkscreen that is cut at the mask. So a board file and Gerbers of the same
  board can differ, and etchy does not compare one with the other. Those that change what a maker gets are named in a warning.
  One is followed: up to KiCad 8 it says if the mask is open over vias, and KiCad 9 takes it into the board.
- **It can't see if the fill of a zone is out of date.** The result says so, unless no board has such a zone.
- **It does not follow design rules beside the board.** Those of KiCad 10 can change the openings in the mask and paste.
  If there are such rules, a warning says so, and if they differ between the two boards.
- **Vias that are capped, filled, plugged or covered** are compared in the list of objects, by what the via or the board says.
- **Part values, the board's thickness and its stackup are not compared,** as with KiCad.
- **An area that crosses itself more than 200,000 times is refused,** as it would take minutes and all the memory.
- **A layer whose lines cross each other more than 2 million times, and twice more for each line, is refused** for the same
  reason, in all kinds of files. The largest board that was tried has a quarter of that.

## Found a silent miss?

That's the bug etchy most wants to hear about. Please open an issue with the two
fab packs (or a minimal reproduction) and what you expected — a change that etchy
shows as unchanged is treated as a correctness defect, not a feature request.
