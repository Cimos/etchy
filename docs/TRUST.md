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
- **Built-in board reader (planned, after 0.5.0):** KiCad `.kicad_pcb`, then Altium
  `.PcbDoc`, parsed directly. The result describes the board file under etchy's published
  rules, not a fab pack: plot and export settings are not applied. Every record
  is drawn, deliberately skipped and counted, or an error; see
  [`design/native-cad-ingestion/spec.md`](design/native-cad-ingestion/spec.md).

## Schematics

From 0.5.0, two KiCad schematics are compared as circuits: parts, fields, nets and
design variants. A net change that is missing from the list is the failure this is built
against.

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
  said. Comparing a schematic with its own board is planned as a check on this.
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
  makes no difference in the plots. etchy says that the fill may be out of date, first of
  all warnings and beside the result in every output, when:
  - copper of another net, a hole, the board's edge or a keepout is in a zone's copper, or
    closer to it than the zone's clearance;
  - a zone's copper is outside of its outline;
  - a zone's net, outline, priority or fill settings changed, or the clearances in the design
    rules or net classes did, and its copper is the same as before;
  - the board's edge changed at a zone, or something that copper went around is gone, and the
    copper is the same, or a pad of the zone's own net is new or changed and its copper is not.

  The check has a limit on its work, so that a made-up board can't keep etchy busy for ever.
  KiCad's largest demos need less than a fifth of it. If it is reached, the same places say
  that the check was not done to its end.

  The exit code does not change for this, as for any warning. On KiCad's demos it speaks up
  for 2 of 18 boards, and filling those again in KiCad does change that copper. It was also
  measured with 250 random edits of Mad_RP2040, each filled again by KiCad 10 to see what is
  true: 193 of the 200 that made the copper out of date were reported. In the other 7 a track
  or via was deleted, which is listed as a change itself, and up to 0.65 mm² of copper that
  would grow into its place was not mentioned. There was no warning without a cause: in 5 more
  a zone's clearance had changed, and filling it again gave the same copper.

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
- **Zones as drawn.** A zone's saved copper is compared. etchy never fills zones, and says
  when the copper may be out of date, as above. It can't tell every case: rules that ask for
  more than the zone's own clearance are not looked at, and neither are custom pads, and pads
  and vias whose rings are left out where nothing connects. With clearances in the design
  rules, only copper that touches is found.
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

KiCad can make a variable out of text that it has just filled in. So text with a variable in
the name of another, such as `${${A}}`, or with a variable whose value has a `$`, `@`, `{` or
`}` in it, is drawn as it is written, with a number: `$($(A)) #1a2b3c4d`. The number stands for
everything the text uses, looked up where the text is: in its own footprint, in the one it
names, in the title block and the project. If a value changes, so does the number, and that is
a change of the layer like any other, listed with the old and the new value. If a name leads
nowhere, everything counts that it could stand for, and etchy says that it can't be sure. If
the number is covered by something else on the layer, etchy stops with an error. Text with
KiCad's signs for brackets (`{dollar}`, `{brace}`) written twice over is refused.

A zone that was filled and has no copper on a layer, as where another zone covers it, is a
warning. One that was never filled is an error. An item on a layer that is switched off is
an error only if it would have been plotted.

Files from before KiCad 6 are refused, and so are formats newer than KiCad 10. A large board
takes much memory: KiCad's largest demo, of 85 MB, 2.4 GB when it is compared with itself.

## Found a silent miss?

That's the bug etchy most wants to hear about. Please open an issue with the two
fab packs (or a minimal reproduction) and what you expected — a change that etchy
shows as unchanged is treated as a correctness defect, not a feature request.
