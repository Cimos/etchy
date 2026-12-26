# Showing changes on the schematic sheet

Target: v0.6.0. Stage 5 of
[`2026-12-23-kicad-altium-compare-design.md`](2026-12-23-kicad-altium-compare-design.md).
Status: draft, waiting for the owner's approval.

Items marked **(owner)** were decided by the owner. Everything else is the author's
call and can be corrected.

## Why

The list says that `/Row0` gained `D17.1`. The reviewer then has to open the design and
search for D17. etchy should show the place. **(owner: circuit list plus the page, list
first)** Missing a net change is still the failure that matters most **(owner)**, and the
drawing adds a second one: a mark in the wrong place, which sends the reviewer to the
wrong pin.

## Goals

1. Click a changed net or part in the list and see it marked on the drawn sheet.
2. See the old and the new sheet, side by side or one at a time.
3. Never show a mark that etchy has not checked. Without a safe place, say so.
4. Work for KiCad and Altium, with the drawing made by the user's own tool.

## Non-goals

- Marking what only moved or was redrawn. The list ignores it, and so does the sheet.
- Laying old over new. A moved symbol would look like a change.
- The sheet in the HTML report, the command line or the web viewer. A later release can add
  the report; it needs its own answer on file size.
- Clicking the drawing to find its row in the list. Later.
- Editing, printing or exporting the sheet.

## Would be a failure even if it runs

- A mark on the wrong pin, wire or part.
- A change in the list with no mark and no reason given.
- The list arriving later than it does today because a sheet is being drawn.
- A sheet that belongs to other files than the ones that were compared.

## What was tried (26 December 2026, throwaway code)

- **KiCad 10.0.5** drew the three sheets of the public Mad_RP2040 board in 0.6 s. Its SVG
  uses the same millimetres as the schematic file, so no fitting is needed.
- Marking the twelve moved diode pins and their nets put every mark on the right pin
  and wire.

  ![KiCad's own drawing of Mad_RP2040 with the twelve changed pins ringed and their nets tinted](images/2026-12-26-marked-pins.png)

- **The first attempt did not.** The diode has a second drawing style, and the test took that
  style's pins. The marks were 2 to 3 mm off and looked believable. A simple check would have caught
  it: 47 of the sheet's 210 pins touched no wire, label or other pin. With the right style
  it was 0 of 210, on both revisions and all four files.
- **altium_monkey 2026.11.26** drew 12 public sheets in 0.3 to 3.1 s each. The test did not
  mark any Altium pins. It can write text as outlines, so the reader's fonts don't matter.
  Default output needs Arial and Times New Roman.
- etchy already reads the end of every Altium pin, wire and label for its net check. For
  KiCad it does not read positions yet.

## Approaches considered

| Approach | For | Against |
|---|---|---|
| **1. The tool draws, etchy places the marks. Recommended** | The sheet looks as the designer knows it. etchy can check its marks against the nets it already has | etchy has to work out KiCad pin positions |
| 2. etchy draws the sheet itself | One drawing engine, works in the browser later | Repeats two programs' drawing rules. Text, fonts and graphics would never look quite right |
| 3. Find the marks from text in the drawing | Little to build | Text is not a pin. Repeated names put marks in wrong places, with nothing to check against |

altium_monkey can also say which drawn items belong to a net. The nets in the list for Altium
are already altium_monkey's, so its marks would only agree with itself. etchy places them from
its own reading of the file, and then the list and the marks check each other.

## What the reviewer sees

```text
+--------------------------+--------------------------------------------------+
| Search [            ]    | [Old] [New] [Side by side]   Switches  < 1 of 2 > |
| [-] Nets (7)             |  OLD                     |  NEW                  |
|  ! /Col0  lost D17.1 ... |     Col0                 |     Col0              |
| >! /Row0  gained D17.1.. |      |                   |      |                |
|  ! /Row1  gained D18.1.. |  D17-+                   |  D17 |                |
| [-] Parts (7)            |                          | (+)--+==== Row0       |
|  ~ H10    footprint ...  |                          |                       |
+--------------------------+--------------------------------------------------+
```

- **The list stays first.** It looks and works as in 0.5. The sheet opens to its right when a
  row is clicked, and closes with a button or Esc. The divider can be dragged.
- **Clicking a net** goes to the sheet with most of its changed pins and zooms to them. Lost pins
  have a red ring with `-` on the old sheet, gained pins a green ring with `+` on the new one. The
  net's wires are tinted on both. Its other pins are not ringed.
- **Clicking a part** puts a box round the symbol: red with `-` if removed, green with `+` if added,
  amber with `~` if a value or field changed. A renumbered part has the amber box.
- **Several sheets:** the arrows step through every sheet that has something marked, with
  its name and the count. In side by side, both halves show the same sheet and share pan and zoom.
  Sheets are paired by the id the design tool stores, then by name, then by the most parts in common.
  If the names differ, both are shown. If nothing pairs, the other half says so.
- **Every kind of row has an answer.** A renamed net: its wires and labels are tinted amber on both sides.
  A renamed sheet, one row for many nets: the sheet symbol is boxed, and the arrows step through its nets. A
  variant: the parts it changes are boxed, or a line says that it names none.
- **Up and Down** move through the rows. The wheel zooms at the cursor, left-drag pans, and F fits, as
  on boards.
- **The drawing is faded** a little so that marks stand out. A setting turns that off.

## Keeping the marks honest

Each revision is checked by itself. If one side can't be marked, that side says why, and it
never looks as if nothing changed there.

**For a whole sheet.** If one of these fails, the sheet is shown without marks:

1. **The positions agree with the nets.** etchy follows the wires from each pin. Pins it finds joined must be on
   one net in the list's circuit. This never changes the list.
2. **No pin floats.** A pin that has others on its net touches a wire, label, power symbol,
   sheet pin or another pin. Hidden pins that join by name are left out of this rule.
3. **The drawing is the right size.** Its page matches the page in the file.
4. **Same files.** The sheet is drawn from the bytes that were compared. If the files change, the
   old drawing goes when the new list arrives.

**For each pin.** A ring needs proof that this is the pin the list means: the wires from it reach
another pin of the same net, or a label, power symbol, port or sheet pin whose name fits the net. Without proof
the part is boxed in place of the ring, and a line says "pin 1 of R7 could not be placed for certain". This
catches a two-pin part read the wrong way round when each side has its own label, which the sheet
rules alone would pass.

- **Names:** a local label, power symbol or global label fits if the net has its name. A sheet pin or
  hierarchical label fits if the name is the last part of a joined net's name. A bus is no proof. Text with
  variables is filled in first, as for the list.
- **Hidden pins** that join by name are ringed only if the other pins of the same symbol are proven. The ring says "hidden pin".
- **One pin number in several places:** only the place whose wires fit the change is ringed. If
  that is not clear, the part is boxed and the line says so.

**Repeated sheets:** KiCad draws each use with its own part numbers, and etchy matches a drawing to
its sheet by the page, not by a name that two sheets may share. Altium stores one drawing for all
channels, so the heading names the channel and says that the drawn numbers may differ.

## How it works

- **Drawing happens after the list.** In the background the sheets with changes are drawn
  first, then the rest when asked for. The same limits, cancel button and rules for finding tools
  apply as today. A failure leaves the list as it is.
- **KiCad:** `kicad-cli sch export svg`, KiCad 9 or 10. **Altium:** one more job for etchy's own
  script, one SVG per sheet with text as outlines.
- **The same safety rules as now.** The tool gets only files that etchy has read, in a private folder. The
  copies used for reading have changed names and lack some text, to protect the net check. The drawing uses a second
  copy that keeps the sheet's own text and names but still nothing that points to another file.
- **No title block or company template.** Those are separate files that etchy does not read. The sheet is drawn
  without its frame, and etchy's heading gives the sheet's name and file.
- **From SVG to screen:** `resvg` 0.50 (MIT or Apache-2.0, Rust 1.85). It draws the visible part again
  when the zoom changes, so text stays sharp. Links to other files in an SVG are never followed,
  and size, element count and memory have limits, since the design may come from anyone.
- **Memory:** SVG text is kept for the sheets seen, pixels only for what is on screen.

| Piece | Change |
|---|---|
| `etchy-circuit` | Marks for every kind of row: which pins, parts and nets, with which sign. Pure |
| `etchy-convert` | Pin, wire, label and symbol positions; the checks above; running the drawing |
| `etchy-gui` | New `sheetview.rs`; the list next to it. `main.rs` gets only the call |

## Order of work

| Stage | Delivers |
|---|---|
| 0 | `main.rs` (12,090 lines) split into modules, no change in behaviour (#332) |
| 1 | KiCad positions and the checks, tested without any drawing |
| 2 | The sheet view with KiCad drawings |
| 3 | Altium drawings and marks. Pins, wires and labels are already read. Buses and harnesses are drawn but give no proof |
| 4 | Docs, site and release 0.6.0 |

If Altium marks can't be made to pass the checks, 0.6.0 ships with KiCad marks, and Altium sheets
without marks and a note.

## Testing

- **Positions:** KiCad fixtures with every rotation and mirror, several units, both drawing styles, hidden and
  stacked pins, repeated and nested sheets, in KiCad 9 and 10. Expected pin places come from a source other
  than etchy's own arithmetic: wires drawn to each pin in KiCad.
- **The checks are tested by breaking them:** a wrong rotation, mirror, unit or style in etchy's
  positions must never leave a ring on a wrong pin.
- **How often it works:** on the Mad_RP2040 pair every changed pin must be ringed. On all public test
  designs at least 95 % of pins on multi-pin nets must have proof. The release notes give the measured figure.
- **Real designs:** the public Mad_RP2040 pair, and altium_monkey's example projects run locally. Every
  marked sheet is looked at once by eye before release.
- **Drawings from outside:** broken, huge and hostile SVG files, fuzzed.
- **The list:** its result and time are the same with and without the sheet view.

## Left to the builder

Spacing, exact colours within the current palette, how SVG tiles are cached, and the wording of short
messages.
