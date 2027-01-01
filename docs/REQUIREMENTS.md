# etchy — Software Requirements

The single consolidated requirements document for etchy: everything decided in
product discovery, design reviews, and the 2026-06/07 feedback rounds, stated as
numbered requirements with their source and current status.

- **Companions:** [`PRODUCT_DISCOVERY.md`](PRODUCT_DISCOVERY.md) (why these
  decisions), [`design/GUI_SPEC.md`](design/GUI_SPEC.md) (the full viewer
  behaviour spec), [`TRUST.md`](TRUST.md) (trust model), [`ROADMAP.md`](ROADMAP.md)
  (sequencing), [`DEVELOPER_GUIDE.md`](DEVELOPER_GUIDE.md) (architecture).
- **Status legend:** ✅ shipped on `main` · 🔶 built, in an open PR · 🔜 accepted,
  not built · 📋 future (post-1.0) · ↔ superseded by a later decision.
- **Source** is the GitHub issue, PR, or the decision record that produced the
  requirement. "Owner" decisions were made by the owner in review sessions.

---

## 1. Product scope

| ID | Requirement | Source | Status |
|---|---|---|---|
| SCOPE-1 | etchy compares two revisions of the **same board's** fab output and shows + measures exactly what changed. | discovery | ✅ |
| SCOPE-2 | Inputs are **Gerber RS-274X/X2**, **Excellon** drill, **pick-and-place** centroid files, and **schematic PDF** (pixel page-diff, CLI + GUI on both platforms). From 0.5.0: KiCad schematics (`.kicad_sch`, `.kicad_pro`), Altium projects (`.PrjPcb`) and KiCad boards (`.kicad_pcb`), read with the KiCad or altium_monkey the user has installed; desktop and CLI only. | discovery, #115, #63; owner 2026-12-23 | ✅ |
| SCOPE-3 | Surfaces are **CLI/CI first**, native **egui** GUI second; both ship. The GUI also builds to wasm for the web demo. | discovery | ✅ |
| SCOPE-4 | **In scope from 0.5.0:** comparing two revisions of a schematic as a circuit: parts, values, other part fields and nets. A net change is never left out without saying so. **Non-goals** (hold the line): IPC-2581/ODB++ ingestion, DRC and electrical rule checks, judging whether a change is correct, prices or stock, comparing a KiCad design with an Altium one. A board comparison still reports geometry only; it does not infer connections from copper. Spec: [`superpowers/specs/2026-12-23-kicad-altium-compare-design.md`](superpowers/specs/2026-12-23-kicad-altium-compare-design.md). | discovery; owner 2026-10-03, changed 2026-12-23 | ✅ |
| SCOPE-5 | Native files are read by **running the user's own KiCad or altium_monkey**, if installed (from 0.5.0). etchy does not include, link or copy either one, and Gerber and PDF comparison never needs them. Reports name the tool and its version. etchy also has a KiCad board reader of its own (CLI-20); its design is [`design/native-cad-ingestion/spec.md`](design/native-cad-ingestion/spec.md). | #122; owner 2026-10-03, changed 2026-12-23 | ✅ |
| SCOPE-6 | Distribution is per-OS **static CLI binaries**, a **distroless container** (ghcr), and **desktop viewer installers** (.msi, .dmg, .AppImage, .deb) with a Homebrew tap and a winget listing. Never pip. | discovery, #135; owner 2026-10-03 | ✅ binaries, installers, container, tap · ✅ winget (0.5.1 listed 2026-12-25) |
| SCOPE-7 | Licensing stays permissive (`MIT OR Apache-2.0`); `cargo deny` blocks copyleft deps. | discovery | ✅ |

## 2. Diff engine (etchy-core)

| ID | Requirement | Source | Status |
|---|---|---|---|
| CORE-1 | Per-layer **polygon boolean** diff: `added = new − old`, `removed = old − new`. One computation feeds every output (overlay, magnitudes, exports). | discovery | ✅ |
| CORE-2 | Geometry is **fixed-point (nm)** for deterministic, reproducible diffs. | discovery | ✅ |
| CORE-3 | `etchy-core` stays **pure**: no I/O policy, no `println!`, no `process::exit`. | CLAUDE.md | standing |
| CORE-4 | **Same-board guard:** mismatched extents (>1 mm / 2%) fail loud with a clear error — never a garbage diff. No auto-registration. | discovery, #92/#127 | ✅ |
| CORE-5 | Layer pairing is rename-tolerant, keyed by classified layer type; both revisions must resolve to comparable layer sets. | M1 | ✅ |
| CORE-6 | Magnitudes per layer: changed **area (mm²)** split into added/removed, and **region count**, from the same boolean result. | discovery | ✅ |
| CORE-7 | Per-layer input **DoS ceilings** (points/spans caps) so hostile files can't exhaust memory. | #83/#128 | ✅ |

## 3. Inputs & layer classification

| ID | Requirement | Source | Status |
|---|---|---|---|
| IN-1 | Gerber RS-274X and X2 parse on real fab output (Altium + KiCad exports validated; real-board fixes in the corpus). | Spike 2, #145 | ✅ |
| IN-2 | Excellon drill parse, including headerless files, inline formats, R codes; phantom-hole and tool-line traps covered by tests; a tool definition with an unreadable diameter fails loud; decimal-less `LZ` coordinates with no declared digit format fail loud, and `TZ` ones use the 2:4 / 3:3 default with a warning. | #62, #144, #319, #428, #429 | ✅ |
| IN-3 | Pick-and-place centroid diff: moved/rotated/added/removed parts as geometry (`LayerKind::Placement`). | #115/#141 | ✅ |
| IN-4 | Filename classification types every copper layer as **Copper** — including KiCad `.gl<n>` inner copper, mapped **ordinally** (`.gl2`→Inner 1) so cross-scheme pairing (`.gl2` ≡ `In1_Cu` ≡ `.g1`) works. Genuinely unknown files fall to Other. | #176 | ✅ |
| IN-5 | Loaders accept folders, zips, and drag-and-drop (GUI); the same classification path serves CLI and GUI. On the web a dropped folder is refused with a message, since a browser can't deliver its files; a drop's files load as one set once all have been read, and a drop with an unreadable file fails loud. | #120/#93, #331, #453 | ✅ |
| IN-6 | Gerber dialect coverage spans **X1 (legacy RS-274X) and X2 (attributes)**, and filename/naming schemes from the major EDA tools: Altium, KiCad, Protel, Eagle (legacy CAM and Eagle 9 templates), OrCAD Layout, Allegro artwork and EasyEDA. Each scheme lands with corpus samples (`corpus/naming/`) and classification tests; a name that could mean two layers (`.drd`, plane `.gp<n>`, Eagle `.ly<n>`) stays Other, never guessed. | owner 2026-07-07, #426 | ✅ |
| IN-7 | Drill files are classified by plating — `drill-pth` / `drill-npth` / generic `drill` — from whole filename tokens (`PTH`, `NPTH`, `Plated`, `NonPlated`, `Unplated`; KiCad, Altium, EasyEDA naming), plus a `PTH` / `NPTH` prefix or suffix inside an all-caps word (`BOARDNPTH`), so pairing only matches like with like and a PTH file never pairs against an NPTH file. | #237, #430 | ✅ |
| IN-8 | Gerber identity-valued deprecated image commands and layer names are accepted; parameterised aperture macros evaluate arithmetic and assignments for supported primitives. Non-identity transforms and unknown primitives fail loud. | #316 | ✅ |

## 4. Trust (top-tier requirement — gates everything)

| ID | Requirement | Source | Status |
|---|---|---|---|
| TRUST-1 | **No silent misses.** A change the tool saw must never be invisible without an on-screen accounting. | discovery | standing |
| TRUST-2 | Real-but-tiny diff regions render as fixed-size **marker dots** when too small to draw to scale — they fade only into markers, never into nothing (covers the mid-zoom dropout band). | #14, #156/#162 | ✅ |
| TRUST-3 | The noise filter (min-area threshold) always **surfaces its hidden-region count** in the viewer; suppression is visible ("N tiny changes hidden", or "N changes under X mm² hidden" above 0.01 mm²), never quiet. | G9, #178 review | ✅ |
| TRUST-4 | Fail-loud beats wrong-but-quiet: unprocessable layers/files produce clear errors, not partial silent output. | discovery | standing |
| TRUST-5 | A **golden corpus** (synthetic known-answer boards + real boards) plus property tests (`diff(A,A)=∅`, add/remove symmetry) and fuzzing gate correctness in CI. | Phase 0 | ✅ |
| TRUST-6 | Green `#46d18a` / red `#ff5d73` are **reserved for added/removed diff geometry** — never used for decoration in any surface. | brand theme | standing |
| TRUST-7 | Fast-built parsers get an **adversarial review pass** before release (the 2026-07-01 pass found 10 real trust defects). | #144 lesson | standing |

## 5. CLI & CI surface

| ID | Requirement | Source | Status |
|---|---|---|---|
| CLI-1 | `etchy old/ new/` runs the whole pipeline; exit codes **0 = no diff, 1 = diff, 2 = error** (the CI contract). A diff is a geometry change or a drill-table hole/slot count change (CLI-12, #456). | discovery | ✅ |
| CLI-2 | Outputs: SVG overlays, versioned **JSON v1** magnitudes, Markdown summary, self-contained **HTML report** (`--html`). | M1/M2, #139 | ✅ |
| CLI-3 | Threshold gates: `--fail-on-area`, `--fail-on-regions`, `--gate-layers` (validated tokens; misnamed layers must not silently skip the gate). | #137, #144 | ✅ |
| CLI-4 | **Git-refs invocation**: `etchy refA refB [subdir]` diffs committed fab packs without a checkout; ref names are never guessed from typos. | #138, #144 | ✅ |
| CLI-5 | GitHub Action (composite) posts the Markdown summary on PRs; runs fully offline/self-hosted. It runs the **release binary** for the runner (pinned to the Action's tag or a `version` input, checked against the release's `SHA256SUMS`, failing loud on a mismatch), with `build-from-source` and `etchy-path` (a binary already on the runner) as the offline routes. | M2, #421, #450 | ✅ |
| CLI-6 | PDF inputs: `.pdf` old/new → page-by-page pixel diff summary + overlay PNGs (`--out`), same exit-code contract. Behind the `pdf` feature; `--dpi` sets resolution. | #63 | ✅ (verified end-to-end on the corpus pair; release binaries ship the feature on) |
| CLI-7 | **Report generation** is first-class: one run produces a shareable, self-contained **HTML report** plus SVG overlays, JSON v1, and a Markdown summary — no separate tooling. | owner 2026-07-07, #139 | ✅ |
| CLI-8 | **Five-line CI adoption:** adding the GitHub Action to a repo takes ≤ 5 workflow lines, and every PR that touches Gerbers gets a **layer-by-layer diff posted in its comments**. | owner 2026-07-07, #450 | ✅ 5-line `uses:` block (recipe in `docs/ci-recipes/`); the Action supplies its own token and posts a sticky per-layer `--format md` table with links to the per-layer overlay SVGs and HTML report in a workflow artifact. |
| CLI-9 | **PDF pages pair by content, not by index**: each rasterized page is fingerprinted (a 16×16 grid of per-cell **ink coverage** against a fixed absolute luminance, compared by L1 distance) and the two revisions' page sequences are aligned, so an inserted or removed sheet becomes an explicit `new-only` / `old-only` row instead of desynchronising every later pair. The digest must be **local**: ink added anywhere may move only the cells it touches, so a small edit never makes a sheet look like a different document. The alignment is **always reported** (summary, Markdown, JSON `alignment`, and the viewer) unless it is the plain index pairing, which says nothing extra. The fingerprint decides *which* pages pair and nothing else: every paired sheet still gets the full pixel diff, and no page may be dropped. | #249 | ✅ |
| CLI-9a | **Content alignment must never do worse than index pairing**: a re-pairing is adopted only when it beats index pairing by a clear margin *and* every pair it chooses is more alike than chance; otherwise index pairing is kept and the ambiguity is stated ("page alignment was ambiguous, paired by index", JSON `alignment.basis`). The page count is capped at 1024 per side, checked and failed loud **before** the quadratic alignment matrix is allocated. | #249 | ✅ |
| CLI-10 | **A PDF page-size change is a diff, not an error**: a paired sheet whose two sides rasterize to genuinely different pixel sizes is reported as a fully-changed page (`changed_fraction` 1.0) with both sizes named in every format, and the run **exits 1**. Exit 2 stays reserved for input etchy cannot render at all (a CI gate treats exit 2 as infrastructure failure, not a review block). The pair is never pixel-diffed or rescaled, so it has no overlay: the viewer shows both sheets at true scale and the Export tab names the page and the reason. Sizes within 2 px per axis are rasterization rounding, **not** a resize: both rasters are cropped to the region they share and the pair is diffed in full, with the crop reported — discarding a sheet's pixel diff over a rounding artefact is not acceptable. | #262 | ✅ |
| CLI-11 | **GitLab CI recipe**: one `.gitlab-ci.yml` job downloads and checks the release binary, gates the merge request on the exit code, keeps the HTML report and layer SVGs as a job artifact, and posts the Markdown summary as a sticky MR note ([`docs/ci-recipes/gitlab.md`](ci-recipes/gitlab.md)). | #427, #450 | ✅ |
| CLI-12 | **Drill table diff**: for each drill layer, hole and slot counts per tool size, old vs new, with added / removed / changed sizes and a per-layer total, in the summary, Markdown, HTML and JSON (`drill_table`, additive). Sizes compare as whole micrometres after unit conversion, so inch and metric tools of one size match. Excellon layers count hits and slots per tool; a Gerber-format drill layer counts each dark circle flash as a hole of the aperture diameter, so an Excellon and a Gerber revision compare (#457). A Gerber drill layer that also draws, fills regions, flashes other apertures or flashes clear gets no table and a warning naming what could not be counted. A table of counts from the drill file, not a BOM. A count change is a diff (#456): any size added, removed or with a different hole or slot count marks the layer changed (`drill_counts_changed`) and exits 1 even when the geometry is identical, and every output says the change is in the drill table only; renumbering tools of one size with the same counts is not a change. A count change on a gated layer fails the CI gate whatever the area/region thresholds. Not shown in the viewer. | #422, #451, #457, #456 | ✅ |
| CLI-13 | Changed layers list their changed regions with area, bounding box and centroid in JSON, with the largest regions in Markdown and HTML reports. Gerber X2 object attributes label touched regions with reference designators, pins and nets when present. | #419, #420, #442 | ✅ |
| CLI-14 | Waivers: `--waivers FILE` (TOML, explicit, never auto-discovered) accepts known changes as per-layer mm boxes with a required reason. Only a region wholly inside a box is waived; partial overlaps stay unwaived and are named. Gates count only unwaived changes, and every output lists waived regions with count, area and reason (TRUST-3: nothing dropped quietly). Stale waivers are reported, and `--fail-on-stale-waivers` makes them exit 1. A malformed file, unknown key or unknown layer exits 2. | #418, #425 | ✅ |
| CLI-15 | **`etchy log <range> [subdir]`**: walks the first-parent commits in a git range that touch the fab pack and diffs each against its first parent (merges included) through the same git reader, board loader and diff as CLI-4, no checkout. Per commit: which layers changed, added/removed mm² and regions, in summary, Markdown and JSON. A pack that appears or disappears is reported as added/removed, an unparseable commit is a named exit 2, and more commits than `--max-commits` (default 200) is an error, never a truncation. Exit 0/1/2 as CLI-1 (1 = any commit changed a layer). For a KiCad board it also lists the changed objects of each commit, and a commit that changes the size of the board says so instead of its layers. | #424 | ✅ |
| CLI-16 | **KiCad schematics**: two `.kicad_sch` or `.kicad_pro` files are compared as circuits (parts, fields, nets, variants) with the user's own KiCad 9 or 10, run on a copy. `etchy-circuit` rebuilds the new circuit from the list before showing it; `etchy-convert` checks KiCad's answer against the sheet files. Same exit codes; made-up net names alone exit 0. JSON has `kind: "circuit"` and its own schema version. Copper, PDF and git options are refused. Net classes and no-connect marks are not compared. | owner 2026-12-23 | ✅ |
| CLI-17 | **Altium projects**: two `.PrjPcb` files are compared like KiCad schematics (CLI-16), with altium_monkey in the user's own Python. etchy's script runs isolated on a copy that etchy writes, and altium_monkey gives the nets and the numbers of parts in channels. etchy reads every sheet itself: each sheet, part and pin has to be in the answer, pins joined by a plain wire have to be on one net, and fields and variants come from the files. A `.SchDoc` alone is refused with the name of its project, and so is KiCad against Altium. | owner 2026-12-23 | ✅ |
| CLI-18 | **A schematic is checked against its board**: the `.kicad_pcb` beside it, or the `.PcbDoc` files an Altium project lists. Only which pins are joined is compared, never names. The result is a warning on one revision with the number of pins compared and not compared; it never changes the list or the exit code. If the boards disagree in different ways and some of those pins are in no listed net change, or if the list has no net change and a board does not agree, it comes first. No board, or one that can't be read, is said and stops nothing. | owner 2026-12-23 | ✅ |
| CLI-19 | **KiCad boards**: two `.kicad_pcb` files are plotted by the user's own KiCad 9 or 10, run on a copy, and compared as Gerbers, with every output, gate and waiver. `etchy-convert` works out from the board file what has to be plotted and refuses plots that lack a track, via, pad, filled area or hole. A zone with no saved copper exits 2 unless `--allow-unfilled-zones` is given. KiCad 10 refills a second copy, and a fill that is out of date is said beside the result with layers and areas; `--fail-on-stale-fill` makes it exit 1. JSON gets a `native` object with the tool and the layers left out; Gerber output does not change. A board against Gerbers, a schematic, a PDF or a git ref is refused. | owner 2026-12-23 | ✅ |
| CLI-20 | **KiCad boards without KiCad**: if there is no KiCad, or it is older than the board, etchy draws boards of KiCad 6 to 10 with its own reader (`etchy-kicad`). `--board-reader auto\|kicad\|built-in` chooses. What it can't draw is a warning, a zone that was never filled is exit 2 unless `--allow-unfilled-zones` is given, and every output says what read the boards. If a fill is out of date can't be checked, and is said. It also reads a board from two git refs, which the Action uses for pull requests. | #122 | ✅ |
| CLI-21 | **List of changed objects** of KiCad boards, whatever read them: footprints, pads, tracks, vias, zones, keepouts and teardrops, paired only by reference, by ID or by the same shape in the same place. A change in it is exit 1, except a lock. `--no-objects` leaves it out, and `--fail-on-objects N` adds it to a gate. | #122; owner 2026-12-29 | ✅ |
| CLI-22 | **Zips**: OLD and NEW can each be a `.zip` with one set of Gerbers and drill files, or with a KiCad project (its board, read by `etchy-kicad`). Read by `etchy-pack`, as in the viewer, with the same limits. Several sets or several boards in a zip exit 2 and name them. A KiCad board beside Gerbers is a warning. | — | ✅ |

## 6. GUI — shell (the locked 2026-07 redesign)

The full behaviour spec is [`design/GUI_SPEC.md`](design/GUI_SPEC.md). Everything
below is owner-locked; the shell merged to `main` 2026-07-07 (PR chain
#167→#175→#182→#202).

| ID | Requirement | Source | Status |
|---|---|---|---|
| GUI-1 | **VS Code-style shell**: a slim activity rail of painter-drawn icons opens docked side panels (tabs); clicking the active tab collapses its panel. | #11/#57, owner | ✅ |
| GUI-2 | Rail side is **flippable left/right** in Settings; the choice persists. | owner | ✅ |
| GUI-3 | Rail: **Layers and Export tabs** with the **Measure ruler as a plain tool toggle between them** (arms/disarms, no panel — see MEAS-1) and **Settings as a gear pinned at the bottom**. No monogram on the rail. | owner, #190, #211 | ✅ |
| GUI-4 | The top bar holds only: brand icon + board label, the **mode segment** (Overlay/Old/New/Split/Swipe), and segmented **Help/Fit/Open**. Everything else lives in the rail. | #6/#200 | ✅ |
| GUI-5 | Branding uses the real **etchy pad-built E** (`assets/brand/etchy-icon`) — never a hand-drawn substitute. The Windows viewer executable and installer shortcut use the app icon. Rail/panel icons are painter-drawn, never font glyphs. | #191, #16/#30, #390 | ✅ (Windows executable icon checked in release CI) |
| GUI-6 | **Settings is a rail panel** (not a floating window) with stacked collapsible sections: Display, Diff, Grid, Measure, Input, Colours, Layers, Hotkeys. **Resizable like the other panels, and its width holds steady** when sections open/close. | #199, #212, owner | ✅ |
| GUI-7 | Web and native present the **same old→new labels**, derived consistently from meaningful path parts — CLI args, Open, drops and web picks alike. | #177, #329 | ✅ |
| GUI-8 | Old/new naming everywhere (never A/B or before/after). | #160, owner | ✅ |
| GUI-9 | Settings rows make the selectable value chips visually distinct from the setting label. | #205, #210 | ✅ |
| GUI-10 | The build's **git short sha is baked in at compile time** and shown subtly — a `build <sha>` line in the Help menu and the brand icon's hover tooltip — identically on native and wasm, so a user can prove which build a browser tab runs. | #213 | ✅ |
| GUI-11 | With nothing loaded, etchy opens a **small window that only picks the two revisions**: Old and New slots filled by drop, browse, a neighbouring pack or a recent pair, with Swap and an explicit Compare. It grows into the viewer after that. No splash. | #389 | ✅ |
| GUI-12 | **The window comes first**: loads run in the background with progress and Cancel, and an error (a bad path on the command line included) shows in the window. A failed or cancelled load changes nothing. The web viewer has no threads and loads in place. | #389, #330 | ✅ |
| GUI-13 | **No side is filled by surprise**: the slot the next drop goes to is always marked, and a single pack dropped on a full comparison asks which side it is for. | #389 | ✅ |
| GUI-14 | **Two KiCad schematics or Altium projects show as a list** instead of a canvas (native only): net changes, renamed nets, parts, variants, renumbered parts, each with a count that folds it, and a search box. A search or a fold never hides a count. Clicking a net shows its pins on both sides, marked by sign as well as colour. Every sheet is watched for changes, Cancel stops the design tool, and controls that need a canvas are hidden. | owner 2026-12-23 | ✅ |
| GUI-15 | **Two KiCad boards open on the canvas**, read by the user's KiCad, or by etchy without one and on the web, with KiCad's version and the layers left out in the warnings chip. A zone with no saved copper stops the load, with "Open anyway" for that load only. A board with Gerbers beside it offers those. The board, its project and its design rules are watched for changes. | owner 2026-12-23 | ✅ |
| GUI-16 | **A change is shown on its sheet** (native only): clicking a row of a KiCad or Altium schematic opens the sheet beside the list, old beside new, drawn by the user's own KiCad or altium_monkey. Pins that a net lost or gained get a ring, but only where wires and names prove their place; otherwise the part gets a frame and a line says so. A sheet that does not agree with the nets has no marks. | owner 2026-12-26 | ✅ |
| GUI-17 | **Release zips are matched** (native only): sets of Gerbers in one zip are never put together. The two that pass the same-board check are compared, single boards before panels, and the viewer always says which. It lists what one release has and the other does not, by kind and number of files. | owner 2026-12-27 | ✅ |
| GUI-18 | **Objects panel** for two KiCad boards: the list of CLI-21 by kind, with a search that never changes the totals. A click marks the object where it was and is, and selects its layer; only a double click or a button moves the view. | #122 | ✅ |
| GUI-19 | **The web viewer is online** at `online.html` of the site, built from the same commit. Nothing is loaded before the user opens it, the files are read in the browser, and the page's security policy only lets it connect to its own server. | #122 | ✅ |
| GUI-18 | **A single board is compared with one on a panel** (native only) if no two sets of two releases fit. It is found by its holes, with proof or not at all, and cut out along its edge. What the cut can't show is said. Two single boards are never moved. | owner 2026-12-27 | ✅ |

## 7. GUI — viewer behaviour

| ID | Requirement | Source | Status |
|---|---|---|---|
| VIEW-1 | **Selecting a layer never moves the camera.** Fit, a change-row click, and Next/Previous Change (N/P by default) explicitly reframe. | #169, #419 | ✅ |
| VIEW-2 | **Fit frames the whole board** (union of every layer's extent), not the changed region or one layer. | #170 | ✅ |
| VIEW-3 | **Left-drag pans** in every input preset (right/middle per preset still work). | #172/#18 | ✅ |
| VIEW-4 | **Swipe is a curtain over one board**: the divider bisects a single board (left = old, right = new), travels the full canvas width, and dragging it never pans the board. | #171/#183, owner | ✅ |
| VIEW-5 | Base copper (unchanged geometry) renders at a user-set **opacity slider** (0–100% with typed entry), in **Settings › Diff** (moved out of the Layers panel — the Focus slider took its spot, #224); the S key cycles the familiar off/faint/strong stops. | #12, owner; #224 | ✅ |
| VIEW-6 | **Eyes are the only visibility control** (per-row + group-header toggles); selection stays separate from visibility. The view segment (single/highlight/all/none) is **deleted**. A **Focus slider** (0–100%, top of the Layers panel, persisted, default 25%) renders every non-selected VISIBLE layer at `1 − focus` — base and diff geometry alike; 100% shows only the selected layer. Panel rows ghost to mirror the canvas. Hiding every eye leaves a **truly blank canvas**; Split/Swipe still force the selected layer visible. | #224 owner-locked (variant B); supersedes #59/#173/#207/#210 | ✅ |
| VIEW-7 | The **board edge is a normal layer** (Mechanical › outline): plain eye toggle, visible by default; no special row, control, or legend entry. | #3/#157, owner clarified | ✅ |
| VIEW-8 | **Always-on crosshair + grid-snapped cursor** with a live coordinate readout, independent of measure mode (toggles live in Settings › Measure; snap defaults on and the readout says "· grid" so precision is honest). | #16/#17/#179, owner | ✅ |
| VIEW-9 | The **drawn grid adapts to zoom** (1-2-5 pitch selection) so a grid is visible at any zoom; **snapping stays at the configured pitch** — the display never changes what snap does. | #195 | ✅ |
| VIEW-10 | All trust/status chips (coordinate readout, hidden count, "1 / N layers" hint, measure hint) form one **bottom-left stack**, clear of the Split/Swipe identity labels. No status caption clutters the canvas top. | #10/#193/#194, #48 | ✅ |
| VIEW-11 | Layer rows: small **square** colour swatches, **copper-coloured Δ%**, no "changed first" caption; mm² detail on hover. | #5/#20/#7, #114 | ✅ |
| VIEW-12 | Colour/theme presets selectable in Settings; per-layer colours editable; dark/light themes with readable contrast in both. | #155, 2026-06-21 feedback | ✅ |
| VIEW-13 | Wheel semantics: plain wheel zooms at the cursor; Ctrl+wheel pans Y; Shift+wheel pans X; a physical notch feels the same on web and native. | 2026-06-20 feedback, #56 | ✅ |
| VIEW-14 | Warnings are named, concise, auto-fade to an icon, and never shift the layout on hover. | 2026-06-21 feedback | ✅ |
| VIEW-15 | **PDF rasterization DPI is user-settable** in Settings › Diff (chips 150/200/300, default **200** — deliberately higher than the CLI's 150 default, which keeps its `--dpi` flag). Changing it **re-rasterizes the loaded pair** from the retained source bytes; a pair that breaches the raster caps (50 MP/page, 8192 px/side, 250 MP/doc) at the chosen DPI renders at the highest whole DPI that fits, with a warning naming the DPI used, the page and the cap; below 72 DPI it fails loud and the setting reverts. Persisted. | #223 | ✅ |
| VIEW-16 | **Export always produces findable output**: native writes `etchy-export/` next to the last opened input (absolute path in the toast); web downloads a single file directly and bundles a multi-file set into one zip (browsers block the 2nd+ automatic download). PDF mode exports the changed pages' overlay PNGs. | #222 | ✅ |
| VIEW-17 | The Layers panel has a collapsible **Changes** list for the selected layer, largest first, with added/removed marker, area and available X2 labels. It shows the total count, caps visible rows at 200 with a `+N more` note, and says on hover when X2 labels are unavailable. Clicking a row or using rebindable N/P frames and outlines the region; navigation wraps, and a bottom-left `change k / N` chip shows the position. Layer selection resets the cursor without moving the camera. PDF mode has no region list. | #419 | ✅ |
| VIEW-18 | **Single-set view**: `etchy-gui <dir|zip>` opens one Gerber/Excellon set through the same loader as either side of a diff, failing loud on a bad path and surfacing load warnings the same way. It shows the layer list, visibility, pan/zoom and drill layers with no added/removed colouring, and is labelled as a single set, not a diff (title, canvas note, mode chip). Diff-only controls are replaced or disabled with a tooltip: the mode picker, N/P and the Changes list, and Export. Opening or dropping an old revision turns it into a normal diff; the opening window offers "View this set alone" when one set is loaded (web too). A lone PDF fails loud. Usage: `etchy-gui [<dir|zip> \| <old-dir> <new-dir>]`. | #466 | ✅ |
| VIEW-19 | **Reload on change** (native only): the folders, zips, PDFs or dropped files behind each loaded side are watched by polling file sizes and modification times (a folder one level deep, like the loader). Once a side has changed and then stayed unchanged for 500 ms, it is re-read and re-diffed. The camera, selected layer or page, visibility, per-layer colours and rulers are kept when the layer stack (or page counts) is the same; otherwise the view resets and the notice says so. A brief "reloaded … after a file change" notice shows on success. A failed read or re-diff keeps the previous result and sources on screen with the error in the load banner (the #330 path). Toggle in Settings › Input, on by default, persisted. The web viewer has nothing to watch and shows no toggle. | #423 | ✅ |

## 8. Measure system

| ID | Requirement | Source | Status |
|---|---|---|---|
| MEAS-1 | The rail's ruler icon is a **plain tool toggle**: click arms measure mode (icon highlighted while armed), click again disarms — it opens **no panel**. **Ctrl+M** toggles it too. No "Armed" widget — the bottom-left measure chip names the keys while armed. | #197, #211, owner | ✅ |
| MEAS-2 | Two clicks make a measurement; completed measurements **persist drawn on the board** (ruler + labels) until cleared by key per MEAS-4. **No measurements list UI** — the canvas is their only home. | owner spitball, #211 | ✅ |
| MEAS-3 | Units **mm / mil / inch** ("keep what we have"), selectable in **Settings › Measure** (with snap and crosshair — the tool's one home). The **units-cycle hotkey is preset-aware**: Altium **Q**, KiCad **Ctrl+U** (each tool's own units key); an explicit rebind overrides. | owner, #211 | ✅ |
| MEAS-4 | **Clear-measurements follows the input preset**: Altium → exact **Shift+C**, KiCad → **Esc** (after the in-progress point clears). A custom rebind stands the preset defaults down. Esc aimed at an open popup never clears the rulers. | #198, owner | ✅ |
| MEAS-5 | Measure clicks snap to the grid when snap is on; placement follows the visible snapped cursor. | #51 | ✅ |
| MEAS-6 | A measurement reports **ΔX, ΔY, and its angle** as well as the straight-line distance. | #208, #210 | ✅ |

## 9. Hotkeys

| ID | Requirement | Source | Status |
|---|---|---|---|
| KEY-1 | A **Settings › Hotkeys editor** lists every rebindable action with its binding; rebinding is press-to-capture, Esc cancels, with **reset to defaults**. Bindings persist. | #201, owner | ✅ |
| KEY-2 | A capture **refuses a key another action owns** (including fixed aliases and the preset clear/units keys) — one press must never dispatch two actions. Bindings match their **exact modifier set**. | #201 review | ✅ |
| KEY-3 | A capture armed while its editor is hidden cancels; a focused text field keeps its keystrokes. | #201 review | ✅ |
| KEY-4 | Defaults: Ctrl+M measure · F fit · N/P next/previous change · S base cycle · preset units per MEAS-3 (Altium Q / KiCad Ctrl+U) · G grid · 1–5 modes (O/B/A legacy aliases) · J/K/arrows step layers · preset clear per MEAS-4. | as built, #211, #419 | ✅ |

## 10. Rendering & performance

| ID | Requirement | Source | Status |
|---|---|---|---|
| PERF-1 | Smooth pan/zoom on a dense 16-layer board: tessellate once (cached by geometry key), transform per frame, cull off-screen, one merged mesh. | discovery, G6 | ✅ |
| PERF-2 | ~~In **all-layers** view, non-selected layers draw diff-only (base copper dropped).~~ **Superseded by #224:** the view segment is gone and the Focus model always draws every visible layer's base (dimmed by `1 − focus`); the #158 diff-only trick is retired — GPU-era surfaces carry the cost, and PERF-1's caching remains the perf backbone. | #158 → #224 | ↔ superseded |
| PERF-3 | The optional GPU transform path stays **off by default**: it draws true-scale with no marker LOD, which violates TRUST-2 for tiny diffs. Do not enable it as a perf fix. | #106/#117 decision | standing |
| PERF-4 | Per-layer parallel diff (rayon); render never re-triangulates on camera or colour changes. | M3 | ✅ |
| PERF-5 | Adaptive flash tessellation (fewer segments for tiny pads) is accepted future work. | #94 | 📋 |
| PERF-6 | The polarity-span accumulation stays O(spans·N) — the known-safe form. The proposed batch rewrite reintroduced the real-board trace-voids bug; quadratic is inherent here. Post-1.0 design task. | #79 | 📋 |

## 11. Known open defects

| ID | Requirement | Source | Status |
|---|---|---|---|
| BUG-1 | Native (WSLg): buttons must respond to clicks — currently suspected fractional-scale pointer offset (drag works, absolute hit-testing misses). Diagnostic: `WINIT_X11_SCALE_FACTOR=1`. | #203 | 🔜 |

## 12. Process requirements (how this repo works)

| ID | Requirement | Source | Status |
|---|---|---|---|
| PROC-1 | Every piece of incoming feedback is categorised and gets a tracking issue; fixing PRs use **Refs #N, never Closes** — the owner reviews and closes issues himself. | working agreement | standing |
| PROC-2 | CI is the merge gate. Local verification remains good practice before pushing: `cargo test`, `clippy --all-targets` warning-clean, `fmt --check`, and the wasm build for GUI changes. | working agreement | standing |
| PROC-3 | Feedback screenshots may show confidential boards: reference local paths in issues; never commit `deploy/feedback/`. | working agreement | standing |
| PROC-4 | Every feedback widget ships **Ctrl+Enter to send** and **Ctrl+V screenshot paste** with removable thumbnails. | working agreement | ✅ |
| PROC-5 | The default web viewer shell has no feedback widget or collection. The demo shell alone loads the feedback widget; its payload omits client IP and User-Agent. | #337, #412 | ✅ |

---

*Sources of record: `docs/PRODUCT_DISCOVERY.md` for the founding decisions; issue
tracker for every numbered feedback item; `docs/design/GUI_SPEC.md` for the full
viewer behaviour this document summarises.*
