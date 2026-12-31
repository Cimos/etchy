# etchy — Roadmap

> Planning artifact for **etchy**, the Rust successor to gerber-diff. Lives here
> temporarily; seeds the fresh `Cimos/etchy` repo. Decisions are grounded in
> [`PRODUCT_DISCOVERY.md`](PRODUCT_DISCOVERY.md) (the assume-nothing interview).
> Companion: [`DEVELOPER_GUIDE.md`](DEVELOPER_GUIDE.md) (architecture + stack).

## What etchy is

A fast, trustworthy, open-source **PCB visual + geometric diff** tool. Point it at
two revisions of a board's fab output and it shows — and measures — exactly what
changed. CLI/CI-first, with a native desktop viewer; built ground-up in Rust for
small static binaries and dense-board speed.

**One-liner:** `etchy old/ new/` → a crisp overlay, a "where to look" heatmap,
and machine-readable magnitudes — on any Gerber/Excellon fab pack.

## Guiding principles (from the interview)

1. **Trustworthy over clever.** A *missed* change is the worst outcome. Validated
   polygon ops, a golden corpus, property/fuzz tests, and **fail-loud** ("couldn't
   process this layer") rather than wrong-but-quiet. This gates every milestone.
2. **Fast "what changed?"** Low ceremony; instant cold-start; smooth on dense
   8–16+ layer boards.
3. **CLI/CI-first, GUI second** — but the GUI ships in the MVP.
4. **One computation, three views.** A single per-layer polygon diff yields the
   overlay, the heatmap, and the magnitudes; humans see visuals, machines get numbers.
5. **Same-board revisions only.** Absolute coordinates, no registration; detect and
   clearly error on genuinely different boards — never emit a garbage diff.
6. **Self-contained distribution.** Per-OS static binaries + a distroless container.
   No runtime to install.

## Scope

**In:** Gerber RS-274X/X2, Excellon drill, schematic-PDF (pixel page-diff, kept), and
from 0.5.0 KiCad schematics and boards and Altium projects.
**Out (explicit non-goals):** DRC/rule-checking, IPC-2581 / ODB++ ingestion,
comparing a KiCad design with an Altium one.
**New in 0.5.0:** compare KiCad schematics and Altium projects as circuits (changed
parts, values and nets), and KiCad boards layer by layer, by running the KiCad or
altium_monkey the user has installed. Design in
[`superpowers/specs/2026-12-23-kicad-altium-compare-design.md`](superpowers/specs/2026-12-23-kicad-altium-compare-design.md).
A schematic is also checked against its board. All of it works in the command line and
the viewer.
**New in 0.9.0:** a KiCad board reader that needs no other program (#122,
[`design/native-cad-ingestion/`](design/native-cad-ingestion/plan.md)). It can't draw everything
yet, and says what is missing. **Later:** Altium `.PcbDoc` boards.

---

## Phases & milestones

Time estimates are deliberately omitted (solo, open-source cadence); milestones
are ordered by dependency and each is independently shippable.

### Where we are — 2026-12-29

Phase 0, M1, M2, and **M3 are all done**, and the **GUI shell redesign has
merged** (requirements in [`REQUIREMENTS.md`](REQUIREMENTS.md) §6–§9, spec in
[`design/GUI_SPEC.md`](design/GUI_SPEC.md)) — the VS Code-style shell, the
eyes-only Focus visibility model (#224), the PDF diff end-to-end (CLI + GUI,
#63), and the five-line CI Action (CLI-8) are on `main`; release binaries and
the container now build with the `pdf` feature on. CI on `main` has been green
since 2026-08-01, and `v0.1.0-rc1` was published as a pre-release on 2026-07-01
with four archives plus `SHA256SUMS`. **M4 is done: `v0.1.0` was released on
2026-10-02 with the container on ghcr, and the repository is public.** The remaining tracked
non-blockers are the WSLg native-click defect (#203, a fractional-scale pointer offset — the Windows
cross-build sidesteps it) and post-1.0 "accepted future" work (more EDA
filename schemes, a built-in KiCad reader, the perf design tasks). `v0.2.0` was
released on 2026-10-26. `v0.3.0` was released on 2026-11-23 with `etchy log`
(#424), waivers (#425), Gerber drill tables and drill count diffs (#457, #456),
the viewer change navigator (#419) and single-set view (#466), a Linux ARM64 CLI,
and build provenance plus SBOMs (#348, #455). `v0.3.1` was released on 2026-12-24: the
viewer reloads when files change (#423), PDF DPI is a setting (#223), G75 arcs with
mismatched radii fail loud (#491), 13 fuzz fixes, and the Windows shortcut icon.

| Milestone | Status | Notes |
|---|---|---|
| Phase 0 — foundations | ✅ done | Cargo workspace + fmt/clippy/test/build matrix (fmt+clippy gate); engine + Gerber/Excellon parse spikes; golden-corpus + property + fuzz tests wired into CI |
| M1 — MVP (engine / CLI / GUI) | ✅ done | Gerber, Excellon **and pick-and-place** parse → per-layer boolean diff → magnitudes → SVG/JSON/Markdown **and self-contained HTML** (`--html`); native + web egui viewer |
| M2 — CI surface | ✅ done | Composite GitHub Action, Markdown PR summary, versioned JSON v1, exit codes 0/1/2, input caps, **threshold gates** (`--fail-on-area/-regions`, `--gate-layers`) and **git-refs invocation** (`etchy refA refB [subdir]`) |
| M3 — PDF + dense-board hardening | ✅ done | rayon per-layer diff, per-layer DoS ceilings, robust region counts, **pure-Rust PDF page-diff engine** (`etchy_core::imagediff` + `etchy-pdf`/hayro), and the `.pdf` **CLI + GUI** paths (#63): `etchy old.pdf new.pdf` behind `--features pdf` (summary/JSON/md, `--dpi`, `--out` overlay PNGs, per-page pixel cap); release binaries + container ship `pdf` on |
| GUI shell redesign | ✅ done | VS Code-style shell (activity rail, Layers + Export tabs, Measure as a plain tool toggle with no panel, Settings rail panel, hotkey editor, trust chips) and the eyes-only **Focus** visibility model (#224) — merged via #167→#175→#182→#202 plus the follow-up polish (#226/#229/#232/#233) |
| M4 — 1.0 (distribution / docs) | ✅ done | `v0.1.0` released 2026-10-02 (4 archives + `SHA256SUMS`), container on `ghcr.io/cimos/etchy`, landing/docs site live, repository public |
| 0.2.0 — reports and CI | ✅ done | Changed-region lists with X2 labels (#442), drill table diff (#451), release-binary Action and GitLab recipe (#450), and fixes; released 2026-10-26 |
| 0.3.0 — CI gates and history | ✅ done | `etchy log` lists layer changes per commit in a git range (#424); waivers accept known changes in CI gates (#425); drill tables for Gerber drill layers (#457) and hole-count changes count as a diff (#456); single-set viewer (#466); Eagle, OrCAD/Allegro, EasyEDA and Protel filenames (#426); compact X2 label storage (#443); web drops load as one set (#453); viewer change navigator (#419); Linux ARM64 CLI (#455); build provenance attestations and SBOMs (#348); released 2026-11-23 |
| 0.3.1 — fixes | ✅ done | Reload on file change (#423), PDF DPI setting (#223), G75 radius check (#491), 13 fuzz fixes, Windows shortcut icon; released 2026-12-24 |
| 0.4.0 — opening and speed | ✅ done | Small opening window with Old and New slots, swap and recent pairs (#389); background loading; fab pack files parsed in parallel; released 2026-12-24 |
| 0.5.0 — KiCad and Altium designs | ✅ done | Schematics compared by parts, values and nets; KiCad boards opened directly, with a check for out-of-date copper fills; a schematic checked against its board; released 2026-12-25 |
| 0.5.1 — fix | ✅ done | The viewer opens on Windows without a graphics driver, as in a virtual machine; released 2026-12-25 |
| 0.5.2 — fix | ✅ done | The icon on the Windows taskbar stays after an upgrade; released 2026-12-27 |
| 0.6.0 — changes on the sheet | ✅ done | Changed parts and nets shown on the drawn schematic sheet, beside the list, for KiCad and Altium; released 2026-12-27 |
| 0.7.0 — release zips | ✅ done | Two release zips are matched, compared and checked for what is missing; the viewer starts small; released 2026-12-27 |
| 0.8.0 — one board out of a panel | ✅ done | A single board is found on a panel by its holes, cut out and compared, with the evidence for it; released 2026-12-28 |
| 0.9.0 — KiCad boards without KiCad | ✅ done | etchy reads and draws boards of KiCad 7, 9 and 10 by itself, on the command line, in the viewer and on the web, and lists the changed footprints, pads, tracks, vias and zones (#122); released 2026-12-29 |
| 0.9.1 — KiCad 6 and 8 | ✅ done | Boards of KiCad 6 and 8 are read too, cut-out text and other fonts are drawn, and openings over vias in older boards are compared; released 2026-12-29 |
| 0.9.2 — KiCad boards in pull requests | ✅ done | A KiCad board is compared between two git commits, the GitHub Action needs only its path, and pads and vias without unused layers are drawn; released 2026-12-30 |
| 0.9.3 — Right commits in pull requests | ✅ done | The GitHub Action always compares the right commits or says what to do, files in Git LFS are never left out, `etchy log` lists the history of a KiCad board, and more pads and texts are drawn as KiCad does. |
| 0.9.4 — In the browser | ✅ done | Two boards can be compared on the website, also on a phone, with nothing to install and nothing uploaded. More KiCad boards open, many of them faster, and each warning is given once. |
| 0.9.5 — Zipped projects | ✅ done | The viewer opens a zipped KiCad project, and etchy always says so if a board beside Gerbers is not compared. |
| 0.9.6 — Easier to use | ✅ done | The command line compares zips, has a short help and `--quiet` for scripts, and the web viewer leads from its example to your own boards. |
| 0.9.7 — Reports to pass on | ✅ done | The HTML report starts with an overview and works on a phone, no report names the folders of the user, and typical mistakes get a clear error. |

### Phase 0 — Foundations & de-risking ✅
The big-bang rewrite's main risk is time-to-first-value; Phase 0 buys down the
highest-uncertainty pieces before committing to the full build.

- **Repo scaffold:** `Cimos/etchy`, Cargo workspace, dual `MIT OR Apache-2.0`,
  CI (fmt/clippy/test/build matrix), `CHANGELOG`, contributor docs.
- **Spike 1 — polygon engine:** prove the chosen boolean-ops crate on a real dense
  board (16-layer pour): correctness + performance + memory. This is the
  technical crux; if it fails, the whole approach changes. (See DEVELOPER_GUIDE
  "Polygon booleans".)
- **Spike 2 — Gerber/Excellon parsing:** confirm a Rust parser covers real fab
  output (or scope the hand-rolled parser). Validate against gerbonara output on
  the same files.
- **Golden-corpus harness:** the trust backbone, built first so every later
  feature is validated against ground truth. Sources: synthesized known-delta
  board pairs (exact ground truth) + public KiCad demo boards + the owner's
  non-confidential boards. Property tests (`diff(A,A)=∅`, symmetry of add/remove)
  + fuzzing wired into CI.

**Exit:** the engine spike diffs a real dense board correctly and fast enough; the
corpus harness runs in CI.

### Milestone 1 — MVP (engine + CLI + GUI) ✅
The first genuinely useful etchy. A user can diff two Gerber/Excellon revisions
and *see* + *export* the result.

- **Engine:** parse → per-layer polygons (stroke/flash/fill) → boolean diff
  (`added`, `removed`) → magnitudes (changed area mm², region count) → render.
- **Layer pairing** (rename-tolerant, by type) + **same-board guard** (clear error
  on mismatched extents).
- **CLI:** `etchy <old> <new>` → writes outputs; rich terminal summary; `--json`.
- **Outputs (all first-class):** self-contained **HTML** report, standalone
  **SVG** overlays, machine-readable **JSON**.
- **Native GUI (egui):** the single-window viewer — layer list (changed-first),
  modes (overlay / before / after / split / swipe / onion) + **heatmap**,
  pan/zoom/fit, keyboard-driven. (Carries forward the v0.11 UX, natively.)
- Validated end-to-end against the golden corpus.

**Exit:** "drop two fab packs, see and export the diff" works on real boards,
trustworthy on the corpus.

### Milestone 2 — CI surface ✅
Make etchy a first-class pipeline gate (the primary surface).

- **Thresholds + exit codes:** gate on changed-area / region-count, **scopable per
  layer** (e.g. fail on copper, ignore silkscreen).
- **Git-refs invocation:** `etchy <refA> <refB> [subdir]` over a repo of committed
  Gerbers (no checkout).
- **PR comments with visuals:** GitHub Action (and GitLab CI) that posts the
  summary + an image/heatmap inline; fully offline/self-hosted.
- **Stable, versioned JSON schema** published as the integration contract.

**Exit:** a PR that changes a board shows an inline visual diff and can fail CI on
a threshold.

### Milestone 3 — Schematic PDF + dense-board hardening ✅
- **Schematic-PDF pixel diff** ported (page-by-page), as a supported secondary mode.
- **Performance pass** for dense/many-layer boards: parallelism across layers,
  memory ceilings, adaptive work; benchmarked against targets.
- **Heatmap polish:** region ranking, "jump to biggest change", thresholded views.

**Exit:** smooth on a 16-layer dense board; PDF diff usable.

### Milestone 4 — 1.0 (distribution, docs, trust complete) 🔜
- **Distribution:** per-OS static binaries (incl. Linux musl) + **distroless
  container**; reproducible release pipeline.
- **Docs site:** install, CLI reference, CI recipes, JSON schema, "how the diff
  works", trust/limitations statement.
- **Trust corpus complete** + coverage/fuzz gates green; limitations documented.
- **Polish:** error messages, `--help`, examples, sample boards.

**Exit:** a stranger can install etchy, diff a board, and gate a PR in minutes —
and trust the result.

---

## Beyond 1.0 (parked, not forgotten)
Revisit only if demand appears; each was explicitly deferred in discovery:
- Native KiCad and Altium files, and comparing parts and nets, have moved out of
  this list: see 0.5.0 and later above.
- IPC-2581 / ODB++ ingestion (carry net + component data).
- DRC remains out — different tool.

## Risks & mitigations
| Risk | Mitigation |
|---|---|
| Big-bang rewrite → long gap with no usable tool | Phase 0 spikes de-risk the crux early; v0.11 Python stays available (frozen); M1 is scoped to "usable", not "complete". |
| Polygon booleans slow/incorrect on dense pours | Spike 1 proves the crate before committing; fail-loud fallback; benchmark gates. |
| Gerber parser gaps on real-world fab quirks | Validate against gerbonara on a wide corpus; hand-roll only what's needed. |
| PDF rendering licensing (mupdf = AGPL) | Use a permissively-licensed path (pdfium BSD bundling or pure-Rust); decided in DEVELOPER_GUIDE. |
| "Trustworthy" is hard to prove | Golden corpus + property/fuzz from Phase 0; fail-loud; documented limitations. |
| Solo maintenance load | Keep scope tight (non-goals enforced); permissive license + good docs to invite contributors. |

## Success metrics (1.0)
- Correctly diffs the full golden corpus with zero silent misses.
- Smooth (interactive) on a 16-layer dense board.
- `cargo install`-free: a colleague installs a binary / runs the container and gets
  a diff in < 2 minutes.
- Adopted in at least one real CI pipeline (dogfooded on a private board repo).
