# Comparing KiCad and Altium designs directly

Target: v0.5.0. Follows v0.4.0 (opening window and faster loading).
Status: draft for the owner's approval. Nothing is built.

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
and the site text to match.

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
! 3V3_IMU    lost U4.8, gained U7.3
= SPI1_CK    renamed SPI1_SCK
PARTS (2)
~ R12        value 10k -> 100k
+ C41        100nF, 0402

2 net changes, 2 part changes. 412 parts and 268 nets read per side.
Read with KiCad 10.0.5
```

- Connection changes come first, then parts. Renames are listed apart from
  connection changes.
- In the viewer the same list fills the window, with a search box and a filter
  per kind. Clicking a net shows all its pins on both sides.
- Unchanged counts are always shown, so an empty result is distinct from
  nothing read.

### Matching rules

**Parts.** Match first by the identity the tool stores (KiCad's symbol UUID with
its sheet path, Altium's unique id with its sheet and channel), then the rest by
designator. If fewer than half the parts match by identity, the project was
probably re-created: match by designator only, and say so.

- Same identity, different designator: renumbered, not removed and added.
- Same designator, different identity: one part, with a note that it was
  replaced on the sheet.
- One match per part. Anything left is added or removed.

**Nets.** A net is the set of its pins, a pin being a matched part plus its pin
number. Names never decide whether a connection changed.

1. For each pair of matched pins, compare the pins each one is connected to.
2. Pair old and new nets by most shared pins; ties go to the same name, then name
   order, so the result never depends on read order.
3. Report pins lost and gained for each pair, nets split or merged, nets with no
   pair as added or removed, and pins that became connected or unconnected.
4. Same pins with a different name is a rename. A tool-generated name (`Net-(R1-Pad1)`,
   `NetR3_1`) changing is not listed, only counted.

**The guarantee.** If any two pins common to both revisions are connected on one
side and not on the other, the list has at least one connection change naming
one of them. This is checked after every comparison, by a separate and simpler
routine. If it fails, etchy exits with an error and shows no result.

**Fields.** Compared: value, footprint, fitted or not, and every other text field.
Value, footprint and fitted are shown first; other fields are grouped below.
Values are compared as written: `100n` to `0.1uF` is a change, marked "same
value, written differently" when the two parse to the same number.

**Variants.** The default variant only. If a project has variants, etchy says
which one it read.

### Results

- Exit codes as today: 0 no difference, 1 a difference, 2 an error. Renames,
  renumbering and field changes count as differences.
- `--format json` gives a circuit report with its own schema and version, separate
  from the board report. `md` works for PR comments. `--html` works too.
- Options that only make sense for copper (`--fail-on-area`, `--gate-layers`,
  waivers) are refused with a message, as they are for PDFs.

### KiCad boards

- etchy asks KiCad for the outline, all copper, mask, paste and silkscreen
  layers, with plated and non-plated drills in separate files. User, courtyard and
  fabrication drawing layers are left out, and the report lists what was left out.
- Copper fill is used as saved. etchy does not refill it. A zone with no saved
  fill is an error, as decided for the built-in reader; the existing
  `etchy-kicad` parser can find these before KiCad runs.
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
- **Trusting them.** An exit code is not enough. etchy checks that the expected
  files exist, that every sheet named in the design was read, and that parts and
  nets are not empty. Anything missing is an error that names the tool, its
  version and the fix.
- **Versions.** Both sides use the same tool and version. Reports always name it.
  Tested versions: KiCad 9 and 10, altium_monkey 2026.11.26. Others run with a
  warning, or stop if the output can't be understood. KiCad 7 and 8 are used only
  if they can open the file.
- **WSL.** A Linux etchy uses a Linux KiCad. It does not call a Windows one.
- **Messages.** Tool warnings appear with etchy's own.

### altium_monkey and its licence

altium_monkey is AGPL and etchy allows permissive licences only. etchy does not
include, link or copy it. etchy carries a small script of its own that runs in the
user's Python, reads the project and prints JSON in etchy's own format. This keeps
the two apart, but it is not legal advice; the owner accepts it by approving this
document. If he does not, stages 3 and the Altium half of 4 stop.

## Structure

| Piece | Role |
|---|---|
| `etchy-circuit` (new) | Pure: parts and nets model, matching, the guarantee check, report. No files, no processes |
| `etchy-convert` (new, native only) | Finds and runs tools, reads KiCad's netlist and the Altium script's JSON, plots boards |
| `etchy-cli`, `etchy-gui` | Recognise the inputs, show the result |
| `etchy-core` | Unchanged |

New dependencies must pass `cargo deny`.

## Testing

- **The guarantee.** Random circuits with random edits (move, swap, split, merge,
  rename, renumber, delete), checked against the known edit list. Fuzzed inputs for
  both readers.
- **Known answers.** Small KiCad schematics made for this, one edit each: value
  change, pin moved to another net, rename, rename that hides a moved pin,
  re-annotation, sub-sheet change, repeated sheet, not fitted, moved only (no
  change).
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
