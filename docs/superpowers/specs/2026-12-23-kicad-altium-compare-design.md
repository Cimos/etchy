# Comparing KiCad and Altium designs directly

Target: v0.5.0. Follows v0.4.0 (opening window and faster loading).
Status: approved by the owner on 2026-12-23, including how altium_monkey is used.

Items marked **(owner)** were decided by the owner on 2026-12-23. Everything
else is the author's call and can be corrected.

## Why

A reviewer comparing two revisions of a schematic needs to know which parts,
values and nets changed. **(owner)** The failure that matters most is a net
change that etchy misses. **(owner)** Today etchy compares schematics only as
PDF pictures, where a moved part looks like a change and a swapped connection
is a few pixels.

Boards need a fab export before etchy can read them. Opening the board file
itself removes that step.

## Goals

1. Compare two revisions of a KiCad or Altium schematic as a circuit: parts,
   values and nets. **(owner)**
2. Open two KiCad boards directly and compare them layer by layer.
3. Never miss a connection change without saying so.
4. Use the KiCad and altium_monkey the user already has installed. **(owner)**
5. Work in the command line and the desktop viewer, with the same result.

## Non-goals

- Electrical rule checks, or judging whether a change is correct.
- Buying data, prices or stock. Part fields are compared as text only.
- Comparing a KiCad design with an Altium one.
- The web viewer. A browser can't run the tools. It stays Gerber and PDF.
- Git revision mode (`etchy refA refB`) and `etchy log` for native files. Later.
- A built-in KiCad board reader. Agreed for later **(owner)**; the existing
  plan in `docs/design/native-cad-ingestion/` stays as its design.

## Would be a failure even if it runs

- A net change absent from the list with no warning.
- A result that looks complete when a sheet, a part or a layer was not read.
- A long list of false changes after a re-annotation or a net rename, so the
  real one is lost.
- Writing to the user's design folder.

## Scope change

This replaces two standing decisions from October 2026: native schematics and
net or part comparison were non-goals (SCOPE-4), and etchy was never to run
KiCad or altium_monkey (SCOPE-5, NCAD-SCOPE-1). The first commit updates
`docs/REQUIREMENTS.md`, `CLAUDE.md`, `docs/ROADMAP.md`, the native design folder
(including NCAD-SCOPE-2 and its rule against naming a KiCad program) and the site
text to match.

## Approaches considered

| Approach | For | Against |
|---|---|---|
| **1. Circuit list plus the page. Chosen, list first (owner)** | Answers the reviewer's question and shows where it is on the sheet | Most work of the two that use installed tools |
| 2. Circuit list only | Ready sooner | The reviewer has to find each change on the sheet |
| 3. etchy reads schematics itself | Nothing to install | etchy would repeat KiCad's and Altium's wiring rules, and a mistake becomes a missed net |

## What was tried

- KiCad 10.0.5 exported a netlist from a multi-sheet demo with parts, values,
  fields, sheets and pins per net. It exits 3 when the file is missing.
- altium_monkey 2026.11.26 read parts and nets from seven example projects in
  0.1 to 9.5 seconds each.
- On six of those, its nets were checked against the nets stored in the
  project's own board: 2,555 of 2,584 pins had the same net name. Of the other
  29, 25 differ only in the spelling of the name (`+12V_FILT`, `+12v_Filt`).
  Four are unexplained: two pins have a net in the schematic and none on the
  board, and two sit on a net the board names differently. Explaining those four
  is part of stage 3.
- KiCad 7 wrote no Gerbers for a KiCad 9 board, with only a console message.
- KiCad 10 reported success in each of these cases, tested on edited demos:
  a sub-sheet file was missing (no warning at all); two parts had the same
  designator (one part vanished from the netlist); a symbol had two pins with the
  same number (the pin appeared on two nets, no warning).
- KiCad's default netlist format leaves out parts marked "exclude from board". Its
  XML format keeps them.
- KiCad's Altium import skips internal plane layers and rebuilds copper pours.

## Order of work

| Stage | Delivers | Release |
|---|---|---|
| 1 | Running tools safely; circuit list for KiCad schematics | 0.5.0 |
| 2 | KiCad boards, layer by layer | 0.5.0 |
| 3 | Circuit list for Altium projects | 0.5.0 |
| 4 | Check of a schematic's nets against its board | 0.5.0 |
| 5 | Changes shown on the sheet | 0.6.0, own design |
| 6 | Altium boards | own design, blocked on internal planes and pours |

Each stage can ship by itself. If a later one is late, 0.5.0 ships without it.

## Behaviour

### What can be opened

| Input | Read as |
|---|---|
| `.kicad_sch` | The root sheet of a schematic, with all its sub-sheets |
| `.kicad_pro` | Its schematic, `<name>.kicad_sch` beside it |
| `.PrjPcb` | An Altium project: all the schematic sheets it lists |
| `.kicad_pcb` | A board |

- Both sides must be the same kind: two schematics or two boards. A native board
  against a Gerber pack is refused, because the two exports differ everywhere.
- A `.kicad_sch` that is a sub-sheet is refused with the name of its root, when a
  `.kicad_pro` beside it shows it is not the root.
- A `.SchDoc` is refused, asking for the `.PrjPcb`: one sheet can't show nets
  that cross sheets. If exactly one project beside it lists the sheet, the
  message names it.
- A `.PcbDoc` is refused until stage 6, saying why.
- Folders behave exactly as today. A Gerber folder that also holds a
  `.kicad_pcb` is still a Gerber folder.
- The opening window, Browse, drops, recent pairs and reload on change all accept
  these files. Reload watches every sheet that was read.

### The circuit list

```
etchy old/main.kicad_sch new/main.kicad_sch

NETS (2)
! 3V3_IMU    lost U4.8, gained U7.3, gained C41.1 (new part)
! GND        gained C41.2 (new part)
RENAMED NETS (1)
= SPI1_CK    now SPI1_SCK
PARTS (2)
~ R12        value 10k -> 100k
+ C41        100nF, 0402: 1 on 3V3_IMU, 2 on GND

2 net changes, 1 rename, 2 part changes.
Read 412 parts and 268 nets, then 413 parts and 268 nets.
Read with KiCad 10.0.5
```

- Connection changes come first, then parts. Renames are listed apart from
  connection changes.
- In the viewer the same list fills the window, with a search box and a filter
  per kind. Clicking a net shows all its pins on both sides.
- An added or removed part always shows the net of each of its pins. If a new part
  joins nets that were separate, such as a 0R link, that is said on its line.
- The counts read are always shown, so "no changes" is distinct from "nothing read".

### Matching rules

**Parts.** Match first by the identity the tool stores (KiCad's symbol UUID with
its sheet path, Altium's unique id with its sheet and channel), then the rest by
designator. If fewer than half the parts match by identity, the project was
probably re-created: match by designator only, and say so.

- Same identity, different designator: renumbered, not removed and added.
- Same designator, different identity: one part, with a note that it was
  replaced on the sheet.
- One match per part. Anything left is added or removed.
- Two parts with the same designator, or a part not yet numbered (`R?`), is an
  error naming them. Tools drop parts in that state, so the list can't be trusted.
  A multi-unit part is one part.
- A pin number used twice in one symbol is allowed. That pin holds every net it is
  on, with a warning.

**Nets.** A net is the set of its pins, a pin being a matched part plus its pin
number. Names never decide whether a connection changed.

1. Compare all pins, including those of added and removed parts.
2. Pair old and new nets by most shared pins; ties go to the same name, then name
   order, so the result never depends on read order.
3. Report pins lost and gained for each pair, nets split or merged with the pins
   that moved, nets with no pair as added or removed, and pins that became
   connected or unconnected.
4. Same pins with a different name is a rename. A name the tool made up
   (`Net-(R1-Pad1)`, `NetR3_1`) replaced by another made-up name is only counted.

**The guarantee.** The list must be complete enough to rebuild the new circuit.
After every comparison, a separate routine takes the old circuit, applies only the
changes in the list, and checks the result against the new circuit: every part,
every pin and every net name, the made-up ones included. Any difference is an error, and etchy shows no
result. It covers added and removed parts, merges and splits, and wrong matches,
because a wrong match still has to rebuild the right circuit. It can't catch a tool
misreading a file; the board check and the sheet check below are for that.

**Fields.** Compared: value, footprint, fitted or not, on the board or not, library
symbol, pin names, and every other text field.
Value, footprint and fitted are shown first; other fields are grouped below.
Values are compared as written: `100n` to `0.1uF` is a change, marked "same
value, written differently" when the two parse to the same number.

**Variants.** The circuit compared is the base design with every part. On top of
that, etchy compares each variant by name: parts not fitted and values overridden.
Nothing depends on which variant was last selected in the tool. For KiCad 10, a
variant's differences come from the ordinary XML netlist, which lists them for
each part. The export's `--variant` option is not used: in 10.0.5 and 10.0.9 it
changes nothing in a netlist, even for a name that doesn't exist. Variant names,
and parts a variant takes off the board, which the netlist leaves out, are read
from the sheet and project files. etchy checks that the netlist has every variant
the files change. KiCad 9 has no variants. Alternate parts
that altium_monkey only passes through as text are compared as text, marked as such.

**Units.** The symbols of one part can disagree on fields, settings and variants, and
KiCad's netlist gives one answer. Each symbol is read from the files, and a unit that
differs is listed by its letter, as in `value (unit B)`, with a warning.

**Not compared.** The full list is in `docs/TRUST.md`. Net classes, no-connect marks on pins that stay unconnected, and
the title block. None of them changes a connection.

### Results

- Exit codes as today: 0 no difference, 1 a difference, 2 an error. Everything
  listed counts as a difference, including renames and renumbering. Made-up names
  that changed do not: they are counted on screen and the exit code stays 0.
- `--format json` gives a circuit report with its own schema and version, separate
  from the board report. `md` works for PR comments. `--html` works too.
- Options that only make sense for copper (`--fail-on-area`, `--gate-layers`,
  waivers) are refused with a message, as they are for PDFs.

### KiCad boards

- etchy asks KiCad for the outline, all copper, mask, paste and silkscreen
  layers, with plated and non-plated drills in separate files. User, courtyard and
  fabrication drawing layers are left out, and the report lists what was left out.
- Copper fill is used as saved. etchy does not refill it. A copper zone with no
  saved fill is an error naming the zone, unless `--allow-unfilled-zones` is given,
  as decided for the built-in reader. Keepouts have no fill and are exempt. The
  existing `etchy-kicad` parser finds these before KiCad runs.
- Both sides are plotted by the same KiCad with the same settings, then compared
  by the existing Gerber engine, unchanged.

### Checking a schematic against its board

When the project has a board beside its schematic, etchy groups the pins by net
in both and reports pins grouped differently. Spelling of names is ignored. It is
a warning on that revision, not a change between revisions, and does not affect
the exit code. It guards against the tool misreading the schematic.

## Running the tools

- **Finding them.** `ETCHY_KICAD_CLI` and `ETCHY_ALTIUM_PYTHON`, or the same two in
  viewer settings, then `PATH`, then standard install folders, newest first. A
  tool is never taken from the design folder or the current folder.
- **Running them.** Direct start with an argument list, no shell. Default limit
  two minutes per file. Cancel in the viewer stops the tool.
- **Files.** Output goes to a private temporary folder, removed afterwards even on
  failure. If a tool writes beside its input, etchy gives it a copy of the design
  files. A test checks the design folder is byte-for-byte the same afterwards.
- **Trusting them.** An exit code is not enough. etchy follows the sheet references
  in the design files itself, using the KiCad text reader it already has, and stops
  if any sheet file is missing. It then checks that the tool returned every one of
  those sheets, that the expected output exists, and that parts and nets are not
  empty. The number of parts on each sheet is compared with the file, so a dropped
  part is caught. Errors name the tool, its version and the fix.
- **Format.** KiCad netlists are read as XML, which keeps parts that are not on the
  board.
- **Versions.** Both sides use the same tool and version. Reports always name it.
  Tested versions: KiCad 9 and 10, altium_monkey 2026.11.26. Others run with a
  warning, or stop if the output can't be understood. KiCad 7 and 8 are used only
  if they can open the file.
- **WSL.** A Linux etchy uses a Linux KiCad. It does not call a Windows one.
- **Messages.** Tool warnings appear with etchy's own. Repeated warnings of one
  kind share a line with their number and the first few names. The JSON report has
  every one in full.

### altium_monkey and its licence

altium_monkey is AGPL and etchy allows permissive licences only. etchy does not
include, link or copy it. etchy carries a small script of its own that runs in the
user's Python, reads the project and prints JSON in etchy's own format. This keeps
the two apart, but it is not legal advice; the owner accepts it by approving this
document. If he does not, stage 3 and the Altium half of stage 4 stop.

## Structure

| Piece | Role |
|---|---|
| `etchy-circuit` (new) | Pure: parts and nets model, matching, the guarantee check, report. No files, no processes |
| `etchy-convert` (new, native only) | Finds and runs tools, reads KiCad's netlist and the Altium script's JSON, plots boards |
| `etchy-cli`, `etchy-gui` | Recognise the inputs, show the result |
| `etchy-kicad` | Its text reader is reused to follow schematic sheets |
| `etchy-core` | Comparison unchanged. Tool name, version, warnings and left-out layers are added around its report, the way the CI gate result already is |

New dependencies must pass `cargo deny`.

## Testing

- **The guarantee.** Random circuits with random edits (move, swap, split, merge,
  add, delete, replace, rename, renumber), checked against the known edit list. The
  check itself is tested by removing entries from correct lists: it must fail every
  time. Fuzzed inputs for both readers.
- **Known answers.** Small KiCad schematics made for this, one edit each: value
  change, pin moved to another net, rename, rename that hides a moved pin,
  re-annotation, new 0R link joining two nets, part replaced under a new number with
  one wrong pin, sub-sheet change, missing sub-sheet, repeated sheet, duplicate
  designator, duplicate pin number, not on board, not fitted, symbol swapped in
  place, variant change, moved only (no change).
- **Tool failures.** Stand-in tools that fail, hang, print rubbish, write nothing,
  drop a sheet, or sit in the design folder with a real tool's name.
- **Real tools.** KiCad tests run in CI with KiCad installed. altium_monkey's
  example projects are not copied into etchy; those tests run locally from a
  checkout, and CI uses JSON written for the purpose.
- **Before 0.5.0.** A real pair of revisions, one KiCad and one Altium, compared by
  hand against the list. No confidential board data is committed.

## Left to the builder

Crate layout inside these boundaries, the shape of the JSON, viewer spacing and
wording, how nets are paired efficiently, and how the copy of the design files is
made.
