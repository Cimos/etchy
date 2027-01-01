# etchy viewer — GUI specification

The locked, as-built specification of the etchy viewer (native egui + wasm),
consolidating the 2026-06/07 design reviews. Requirement IDs refer to
[`../REQUIREMENTS.md`](../REQUIREMENTS.md); the implementation-planning history
is `shell-implementation-plan.md` (PR #181).

As of writing, the shell described here lives in **PR #202** (stacked on
#167 → #175 → #182); the pre-shell layout is what `main` still shows.

## 1. Shell layout

```
┌───┬──────────────────────────────────────────────────────────────┐
│ E │ Mad_RP2040 v0.0.0 → v0.0.1   [Overlay|Old|New|Split|Swipe]    │
├───┼───────────────┬──────────────────────────────────────────────┤
│ ▤ │ Layers        │                                    ┌────────┐│
│ ⌖ │ focus ───●─── │                                    │ added  ││
│ ⤓ │  ▸ Copper     │                                    │ removed││
│   │  ▸ Soldermask │            board canvas            └────────┘│
│   │  ▸ Mechanical │                                              │
│   │      …        │  ┌────────────────────┐                      │
│ ⚙ │               │  │ x 62.50 y 41.00 ·grid│  ← bottom-left stack│
└───┴───────────────┴──┴────────────────────┴──────────────────────┘
```

- **Activity rail** (VS Code style): slim vertical strip of painter-drawn icons
  (GUI-1). Panel tabs top-down: **Layers, Export**; between them sits the
  **Measure ruler — a plain tool toggle, not a tab** (it arms/disarms the tool,
  highlights while armed, and opens no panel — #211); a **Settings gear pinned
  at the bottom** (GUI-3). Clicking an inactive tab opens its panel; clicking
  the active tab collapses the panel to the rail. No brand mark on the rail.
- **Rail side** flips left/right via Settings › Display and persists (GUI-2).
  The docked panel follows the rail.
- **Top bar** (GUI-4): the real etchy brand icon (the pad-built E from
  `assets/brand/`) + `old → new` board labels; the centre-left **mode segment**
  Overlay / Old / New / Split / Swipe; right-aligned segmented **Help · Fit ·
  Open** styled to match the mode segment. Nothing else.
- Labels derive identically on web and native (GUI-7): when a folder's basename
  is a generic rev marker (`old`, `new`, `a`, `b`, a bare version), the parent
  directory name is borrowed — e.g. `boards/Mad_RP2040/old` → "Mad_RP2040 old".
  A `.zip` drops its extension (`RevB.zip` → "RevB"). Loose layer files take
  the filename prefix they share (`RevB-F_Cu.gtl` + `RevB-B_Cu.gbl` → "RevB"),
  else the first file's stem. CLI args, Open, drops and web picks all use this
  rule (#329).

## 2. Panels

### Layers
- **Focus slider** at the top (VIEW-6, #224 owner-locked): 0–100%, percent
  readout that accepts typed values. Every non-selected VISIBLE layer renders
  at `1 − focus` — its whole render, base AND diff geometry; 0% = all visible
  layers equal, 100% = only the selected layer visible. The selected layer is
  always full strength; the outline orientation reference never dims. Default
  25%; persisted. (The base-opacity slider that used to sit here moved to
  Settings › Diff, VIEW-5.)
- **Eyes are the ONLY visibility control** (VIEW-6): per-row eye toggles plus a
  group-header eye per family. There is **no view segment** (the old
  single/highlight/all/none is deleted, and with it the #158 diff-only "all
  view" trick — PERF-2 superseded) and **no show/hide-all buttons**. Selection
  stays separate from visibility: clicking a row highlights it, only its eye
  shows/hides it. Hiding every eye leaves a **truly blank canvas** ("no
  geometry in this view"); Split/Swipe still force the selected layer visible.
- **Layer rows**, grouped by family (Copper, Soldermask, Silkscreen, Paste,
  Drill, Mechanical, Other), changed-first within groups: eye toggle · small
  **square** colour swatch · name · **copper Δ%** (changed area as share of the
  layer's new-rev area; mm² split on hover) (VIEW-11). Visible non-selected
  rows **ghost** — name and Δ% fade with the canvas focus dim (floored so rows
  stay legible) — so the panel mirrors what's drawn.
- **The board edge is just the Mechanical › outline row** (VIEW-7): a normal
  eye toggle, on by default. No special row anywhere, no legend entry. In
  Split/Swipe the outline still draws into both halves for orientation.
- Selecting a row highlights it and **never moves the camera** (VIEW-1).
- A collapsible **Changes (N)** section below the layer rows lists the selected
  layer's regions largest first (VIEW-17). Each row has an added/removed colour
  marker, area in mm² and any X2 labels. When attributes are absent, the
  header says so on hover. The first 200 rows are shown, followed by a
  `+N more` note; N/P can navigate all regions. A row click frames the region.
  Selection resets the change cursor without moving the camera. PDF pages have
  no Changes section.

### Measure (a tool, not a panel — #211)
- The rail ruler icon is a **plain tool toggle**: click arms measure mode
  (icon highlights), click again disarms — it opens **no panel** (MEAS-1).
  **Ctrl+M** toggles it too. While armed, the bottom-left measure chip is the
  how-to: the click gesture plus the live units / clear / exit keys.
- Two clicks make a measurement. Completed measurements **persist drawn on the
  board** (ruler + distance with ΔX/ΔY/angle beneath, MEAS-6) until cleared by
  key — there is **no measurements list UI** (MEAS-2). The in-progress point
  shows only while armed; disarming drops it but keeps completed rulers.
- The tool's options — snap-to-grid, crosshair, units **mm / mil / inch** —
  live in **Settings › Measure** (MEAS-3), one home, no duplicates.
- **Clearing by key follows the input preset** (MEAS-4): Altium → exact
  **Shift+C** (no Ctrl/Alt supersets); KiCad → **Esc**, in the cascade
  *in-progress point → completed rulers → exit tool*. An Esc aimed at an open
  menu/popup never reaches the cascade. An explicit Clear rebind (Hotkeys)
  replaces the preset defaults.

### Export
- Surfaces the existing exporter — one code path with the CLI. Two actions:
  **Export current layer** and **Export all changed layers**, each preceded by
  how many files it writes, with their names on hover (index-prefixed SVG per
  layer + `areas.csv`).
  No format prose, no nested scroll box (#196). In PDF mode the tab offers the
  changed pages' **diff-overlay PNGs** instead (`page-N.png`; unpaired pages
  are named as having nothing to diff against).
- **Where it lands** (#222, VIEW-16): native writes `etchy-export/` next to
  the last opened input (falling back to the cwd) and the toast reports the
  **absolute** path. Web downloads one file directly; a multi-file set ships
  as a single `etchy-export.zip` — browsers block the 2nd+ automatic download
  from one click, so a per-file loop would silently drop most of the set.

### Settings (a rail panel — no floating window)
Stacked collapsible sections, Display open by default (GUI-6). The panel is
**resizable like the others and holds its width** — opening/closing a section
never re-sizes it (#212):
- **Display** — theme dark/light · **activity rail left/right**.
- **Diff** — **base copper opacity** (0–100% slider with typed entry, moved
  here from the Layers panel by #224; `S` still cycles 0/40/80%, VIEW-5).
  **Overlay-only** (#324): Old/New/Split/Swipe show the base board itself, so
  they always draw it at full visibility regardless of this setting ·
  min-area noise filter (suppression always surfaced, TRUST-3) · **PDF
  resolution** (DPI chips 150/200/300, default 200, VIEW-15): changing it
  re-rasterizes a loaded PDF pair from the retained bytes. A pair over the
  raster caps at the chosen DPI renders at the highest whole DPI that fits,
  with a warning (warnings chip + Pages panel) naming the DPI used, the page
  and the cap, and a copper line under the chips; the setting keeps the chosen
  DPI. Below 72 DPI it fails loud into the load error and the setting reverts. The CLI
  default stays 150 (`--dpi` covers it) — a deliberate divergence: on-screen
  zooming wants more pixels than a 1:1 overlay PNG.
- **Grid** — spacing, colours (display pitch adapts per VIEW-9; snap uses this).
- **Measure** — units **mm / mil / inch** · snap-to-grid · crosshair + readout
  (the measure tool's one home, #211).
- **Input** — preset **Altium / KiCad** (pan buttons + clear/units keys) ·
  **Reload when files change** (#423, VIEW-19; native only, on by default).
  Each loaded side's folder, zip, PDF or dropped files are polled for size and
  modification-time changes; after 500 ms with no further change the side is
  re-read and re-diffed. Camera, selected layer or page, visibility, layer
  colours and rulers are kept when the layer stack (or page counts) matches,
  else the view resets. A copper "reloaded … after a file change" line shows
  under the top bar for 4 s (it adds "the view was reset" when it did). A
  failed read or re-diff keeps the previous result and sources, with the error
  in the load banner. The web viewer has no toggle.
- **Colours** — canvas/added/removed/per-layer colours, theme presets.
- **Layers** — per-layer colour rows (square swatches).
- **Hotkeys** — see §4.

## 3. Canvas

- **Colour semantics** (TRUST-6): green = added, red = removed, reserved for
  diff geometry only. Unchanged base copper renders as the layer colour blended
  toward canvas at the base-opacity setting in Overlay; in Old/New/Split/Swipe
  the board is the content and draws at full layer colour (#324). Copper/cream chrome; board-dark
  canvas.
- **Camera** (VIEW-1..4, VIEW-17): Fit (`F`/button) frames the whole board — the union
  of every layer's extent. Clicking a change row or pressing N/P frames its
  padded bounds, clamped to the camera scale limit. The active region has a
  copper-coloured outline and a `change k / N` bottom-left chip. Wheel zooms at
  the cursor; Ctrl+wheel pans Y, Shift+wheel pans X. Drag-to-pan: left in every
  preset, plus middle/right per preset (Altium: right; KiCad: middle or right).
- **Swipe** (VIEW-4): a curtain over one board. Both halves project through the
  same full-canvas camera; only the clip differs, so the divider bisects a
  single board — left old, right new. The divider travels edge-to-edge, has a
  16 px grab band + visible handle, and dragging it never pans (the grab
  latches at press for the whole gesture). Split (contrast) shows the two
  whole boards side by side.
- **Grid** (VIEW-9): drawn pitch = the configured spacing scaled by a 1-2-5
  sequence until lines are ≥ ~24 px apart, so a grid is visible at any zoom;
  zoomed in, the true pitch draws. **Snap always uses the configured pitch.**
- **Crosshair + readout** (VIEW-8): always-on (toggleable), grid-snapped
  cursor cross with a live coordinate chip; the readout appends "· grid" while
  snapping so displayed precision is honest.
- **Bottom-left chip stack** (VIEW-10), bottom-up: coordinate readout → hidden
  count → layer hint → change position → measure hint. Chips appear only when meaningful:
  - `N tiny changes hidden` — the noise filter's suppression count, or `N changes
    under X mm² hidden` if it hides more than 0.01 mm² (Overlay mode;
    TRUST-3). Nothing hidden → no chip.
  - `1 / N layers` — only when exactly one of several layers is visible (the
    board-edge outline doesn't count toward the tally).
  - In Split/Swipe the stack starts above the old/new identity labels.
- **LOD / markers** (TRUST-2): to-scale geometry fades with on-screen size;
  below the opacity floor a real diff renders as a fixed marker dot. Genuine
  noise (below the min-area filter) is culled *and counted* in the hidden chip.

### Single-set view (#466, VIEW-18)

`etchy-gui <dir|zip>` shows one Gerber/Excellon set with no diff. Everything
above applies unchanged except:

- **Title** reads `<label>  (single set, not a diff)`; the right side shows the
  layer count instead of the `+/− mm²` and `n/m layers changed` totals.
- **Mode picker** is replaced by one selected `Single set` chip whose tooltip
  says Overlay/Old/Split/Swipe need two revisions. The canvas draws the set as
  the New view (full-opacity layer colours, no added/removed colour, no legend)
  with a top-right `single set, not a diff` note.
- **Diff-only controls stand down**: the mode keys other than New and N/P do
  nothing; the Changes list becomes a one-line note; Export's buttons are
  disabled with a "needs two revisions" tooltip.
- **Becoming a diff**: opening or dropping an old revision diffs it against the
  set and returns to Overlay; a second set that can't be diffed fails loud and
  leaves the single set on screen. Opening a new revision replaces the set.
- **Opening window**: with exactly one set loaded, a `View this set alone`
  button opens it as a single set (native and web). A lone PDF fails loud.

## 3b. Opening window (#389)

With nothing loaded, the whole window is the picker: no rail, bars or canvas,
and no splash. The logo and version sit at the top.

- **Size**: 720 x 400, centred, also with paths on the command line. Once a comparison or single set is on screen the
  window grows around its centre to 1100 x 760, or to the size (or maximized
  state) the viewer last had, never over 90% of the screen.
- **Slots**: Old and New, each with one `Browse...` button. System dialogs pick
  either files or folders, never both, so it picks a file: a `.zip` or `.pdf`
  opens itself, any other file opens the folder it is in. The dialog title says
  so. The viewer's Open menu works the same way. One slot is always outlined in copper and says the next drop goes
  there: the one last clicked, else the first empty one, else New. `<>` between
  them swaps the two.
- **Two packs dropped together** fill both slots. A name with the word `old` or
  `before` goes before one with `new` or `after`; otherwise names sort with
  numbers by value (`rev9` before `rev10`).
- **Neighbours** (native): with one side loaded from a folder, zip or PDF, up to
  three of the same sort from the same place are offered for the empty side,
  nearest in name order first. A folder is offered only if it holds a file named
  like a board layer.
- **Release zips** (native): a zip with several sets of Gerbers shows how many and their sizes. All different sets are
  read, and one that can't be read is named and stops nothing. Compare takes the two that pass the check for the
  same board, single boards before panels. A line under the title says which they are, with `Change` for others and `Show` for what
  one release has and the other does not. etchy asks only if several pairs are as good, if the single boards
  differ but the panels fit, or if nothing fits. "Same kinds and numbers of files" is all that is checked for
  other files. The web build refuses such a zip and names its sets.
- **A board on a panel** (native): if no two sets fit, a single board of one release is looked for on a panel of the other. The
  line says `one of 25 on the panel`, `How` opens the evidence and what to look out for, and the most important warning is
  under the line. Rules and limits are in `docs/TRUST.md`. There is no way to compare against a refusal.
- **Compare** (or Enter) starts the diff. Filling both slots does not.
- **Recent** (native): pairs compared before, newest first, eight kept and four
  shown. A click loads and compares. If a path is gone, the message names it and
  the entry stays until removed with its `x`.
- **Loading** (native) runs off the UI thread. A slot shows its own progress and
  Cancel. In the viewer a load shows a box with Cancel after 0.2 s and blocks
  other input. Cancel, or any failure, leaves the sources and the view as they
  were; the error shows under Compare, or in the banner in the viewer.
- **Drops in the viewer**: a pair replaces both sides, and a single pack beside a
  single set becomes its old side. A single pack on a full comparison asks
  `Replace old` or `Replace new`.
- **Open menu**: also has `Swap old and new` (keeps the camera and layer choices)
  and `Recent`.

## 4. Hotkeys

Defaults (KEY-4); all rebindable in Settings › Hotkeys except the fixed aliases:

| Action | Default | Notes |
|---|---|---|
| Toggle measure | **Ctrl+M** | also the rail ruler toggle |
| Clear measurements | *preset:* Altium **Shift+C** / KiCad **Esc** | rebind overrides preset |
| Fit view | F | frames the whole board |
| Next / previous change | N / P | wraps through the selected layer, largest first |
| Cycle base opacity | S | 0 → 40 → 80% (Overlay only) |
| Cycle measure units | *preset:* Altium **Q** / KiCad **Ctrl+U** | each tool's own units key (#211); rebind overrides preset; cycles mm → inch → mil |
| Toggle grid | G | |
| Modes | 1–5 | fixed aliases: O=Overlay, B=Old, A=New (bare key only) |
| Step layer | J/K or ↓/↑ | fixed |
| Escape | Esc | cascade: point → (KiCad) list → exit tool |

Editor rules (KEY-1..3): press-to-capture with Esc cancel; a capture **refuses
a taken key** (any other action, the fixed aliases, or the active preset clear
and units keys) with an inline "taken by …" note; captures cancel when the
editor leaves the screen; focused text fields keep their keystrokes;
exact-modifier matching everywhere; Reset restores every default. Preset-driven
defaults display as e.g. "Q (preset)" until explicitly rebound.

## 5. Branding

- The **pad-built E icon** (`assets/brand/etchy-icon*`) is the product mark —
  top bar and window/app icons. Never a substitute drawing (GUI-5).
- Palette: copper-gold `#e8a33d` on board-dark `#0b0f0e`, paper-cream text;
  green/red reserved per TRUST-6.
- All rail/panel icons are painter-drawn (fonts lack the glyphs on target
  platforms).

## 6. Platform notes

- The GUI compiles for native and `wasm32-unknown-unknown`; every GUI change
  must keep both building (PROC-2).
- **Build stamp** (GUI-10, #213): the git short sha is baked in at compile time
  and shown subtly — a `build <sha>` line in the Help menu and the brand icon's
  hover tooltip — identical on native and wasm, so a browser tab can prove
  which build it runs (the stale-wasm case).
- Native on WSLg: Help links open via `explorer.exe`; file dialogs need
  `xdg-desktop-portal`. Known open defect #203 (pointer offset suspected —
  clicks miss widgets while drags work).
- The web demo embeds the Mad_RP2040 demo pair and serves the feedback widget
  (Ctrl+Enter send, Ctrl+V screenshot paste — PROC-4).

## Schematics (native, 0.5.0)

Two `.kicad_sch` or `.kicad_pro` files are read with the user's own KiCad, or two
`.PrjPcb` files with the user's own altium_monkey, and shown as a list of circuit changes in place of the canvas.

- **Order:** nets, renamed nets, parts, variants, renumbered parts, then the
  totals, what was read, the tool's version and any warnings. The rows are the
  command line's, so both always say the same.
- **Checked against the board:** how both schematics agree with their boards, below the
  lists and above the totals. It has no count and does not fold, since it is not a list of
  changes. If a net change may be missing from the lists, it is above them.
- **Folding and search:** each heading has its count and folds its rows. The
  search matches part numbers, nets and values, and a heading then says how many
  rows it shows ("1 of 5 rows"). Nothing is hidden without a sign. Ctrl+F goes to
  the search box.
- **A net's pins:** clicking a net opens all its pins, old beside new, with `-`
  for lost and `+` for gained as well as the colour. A sheet rename opens the nets
  it stands for.
- **On the sheet (0.6.0):** clicking any row opens the sheet beside the list, drawn by
  the user's own KiCad or altium_monkey, and shows the place of the change. Up and Down go through the rows, Esc
  or Close closes it, and the divider can be dragged.
  - **Side by side** is the default, with one shared place and zoom. **Old** and **New** show one.
    Sheets are paired by the id KiCad stores, then by name, then by the most parts in common.
  - **Marks:** a ring with `-` on a lost pin (old sheet) and with `+` on a gained one (new sheet), a
    frame with `-`, `+` or `~` around a removed, added or changed part, the net's wires in
    copper, and a frame around a renamed sheet. The arrows go to the next sheet that has any.
  - **Only what is certain:** a ring needs proof that the pin is there. Without it the part gets a
    frame and a line says so. A sheet whose wires do not agree with the nets has no marks and says why.
  - **Paper:** always light, as KiCad's colours are made for it, and a little paler than the marks.
    **Full colour** turns that off. The wheel zooms at the pointer, a drag moves, and F or a
    double click shows the whole sheet. It is drawn again in full detail when it stands still.
  - **In the background:** the list never waits for it. While KiCad draws, the pane says so and can
    cancel. If it fails, the list stays and the pane says why.
  - KiCad's frame and title block are not drawn, nor an Altium template. The name of the sheet is above it.
  - **Altium channels:** a sheet that is used several times has one drawing. The marks are those of each
    use, and a line says that the part numbers on the drawing may differ.
- **Hidden:** the mode picker, Fit, Layers, Measure, Export, the canvas settings
  and every canvas hotkey.
- **Opening:** Browse, drops, recent pairs and Swap work as for boards. Two
  schematics dropped together are ordered by folder and name. The neighbours
  offered are the same file in the folders beside this one, then other projects in
  the same folder, never a sub-sheet. One schematic alone asks for a second.
- **KiCad:** Settings has the full path of `kicad-cli`; empty means etchy looks for
  it. A program inside a folder of either design is refused, also through a link. Cancel stops KiCad.
- **Altium:** beside that, Settings has the full path of a Python that has altium_monkey;
  empty means etchy looks for one. The same rules hold for it. A project dropped with its
  own sheet is one side, and a sheet alone is refused with the name of its project.
- **Reload:** every sheet and the project file are watched. The tool runs in the
  background, and the search, folds and open net are kept. If it fails, the old
  list stays with the error above it.
- **Web:** a dropped schematic says that it needs the desktop viewer or the
  command line.

## KiCad boards (native, 0.5.0)

Two `.kicad_pcb` files are plotted by the user's own KiCad and shown on the canvas like
any fab pack, so every tool works on them. Without KiCad, or if it is older than the board,
etchy reads them by itself. If it had to do that for one, it does so for both. A KiCad that
was chosen in the settings or with `ETCHY_KICAD_CLI` is used, or the load fails.

- **Opening:** Browse, drops, recent pairs, Swap and "View this set alone" work as for a
  fab pack. A picked board opens itself and not its folder. If there are Gerbers in the
  folder too, the slot offers "Use the Gerbers in this folder". The neighbours offered are
  the same file in the folders beside this one, then other boards in the same folder.
- **Warnings chip:** its first line has KiCad's version and the layers left out. What KiCad
  said and what etchy can't compare come after it.
- **Copper out of date:** if filling the zones again would change a board, or that could not
  be checked, the top bar says so in red beside the number of changed layers. The layers and
  areas are first in the warnings chip.
- **Zones without copper:** the load stops with an error that names them and an "Open
  anyway" button. It goes for that load only: a reload or the next load asks again.
- **Refused:** a KiCad board against a fab pack, and two boards that were read with
  different KiCad versions.
- **Reload:** the board, its project and its design rules are watched, also if one of them
  is not there yet. KiCad runs in the background, and Cancel stops it.
- **Objects:** a panel of the rail that is only there for two KiCad boards. It lists the
  footprints, pads, tracks, vias and zones that changed, by kind, with new, gone and changed
  ones in the colours of the diff. Search finds a part, a net or an ID and never changes the
  totals. A click marks the object where it was and where it is, and selects its layer. The
  view only moves with a double click or "Show on the board".
- **Web:** boards are read by etchy itself. One or two can be dropped.
