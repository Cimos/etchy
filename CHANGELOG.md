# Changelog

All notable changes to etchy are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the project aims to
follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Cut a new section here as part of tagging a release — see "Cutting a release" in
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## [Unreleased]

### Changed
- Viewer: less clutter. Export says how many files it writes, and names them when you point at it. The board says "419 tiny changes
  hidden", and that there are no X2 labels is only said when you point at the list of changes.

## [0.9.7] - 2027-01-01

### Changed
- The HTML report starts with an overview: what the colours mean, and each changed layer with a link to its picture. Lists of
  coordinates and objects are folded, it fits on a phone, and it is about a third smaller.

### Fixed
- **The HTML report, and the Markdown for schematics, had the full path of both inputs in it,** with the name of the user,
  although they are made to be passed on. They only have the part in which the inputs differ now.
- **A folder without Gerbers is an error on the command line.** Compared with a board, it looked as if everything was removed.
  etchy also names the folder below it that has some.
- Clearer errors: for a path that is not there, a single layer, a file that etchy can't read, a git ref that does not exist, and
  boards of different sizes, which are now given in millimetres.

## [0.9.6] - 2026-12-31

### Added
- The command line compares zips: `etchy old.zip new.zip`. They can have Gerbers and drill files in them, or a KiCad project. A
  zip can also be compared with a folder.
- `--quiet` (or `-q`) prints nothing but errors, for scripts that go by the exit code. `etchy log` has it too.

### Changed
- `etchy -h` fits on a screen: one line for each option, in groups, with examples and the exit codes. `--help` has the details.
  `etchy` alone shows it too.
- The summary has a row only for layers that changed. The others are named in one line.

### Fixed
- Web viewer: a file that you open is no longer compared with the example board. The example says that it is one, with a button to
  the start window, which has a place for each side.
- Viewer: the buttons at the top are all on one line.

## [0.9.5] - 2026-12-30

### Added
- Viewer: a zipped KiCad project opens, also one downloaded from GitHub. If there are Gerbers in the zip, those are compared.

### Fixed
- **If a zip or a folder has a KiCad board and Gerbers, only the Gerbers are compared, and that is said now.** Gerbers
  from before the last change of the board could look like "no change".
- Viewer: a zipped project with a large model opens, and dropping a KiCad board together with other files says what to do.
- Viewer: an empty folder is refused, instead of being taken for an empty board.
- Without KiCad, openings in the mask and paste are right for boards of the first development versions of KiCad 9.
- Web viewer: a browser without WebGL gets a message instead of an empty page.

## [0.9.4] - 2026-12-30

### Added
- The web viewer is online: https://cimos.github.io/etchy/online.html. It compares two boards in the browser, and the files stay
  on the computer.

### Changed
- A warning about both boards is given once, as "old and new", instead of twice. Without KiCad, there is no warning any more
  about dimensions on layers that are not compared.

### Fixed
- Without KiCad, boards saved by the development versions before KiCad 9 and 10 are read too, with a warning. Some of the demo
  boards of KiCad 10 are such boards.
- Without KiCad, boards with a lot on layers like F.Fab are read up to five times as fast. Those layers are not compared.
- Web viewer: Open also offers KiCad boards, drill files and inner layers.
- Web viewer: it can be used on a phone. The board is visible at first, nothing overlaps, and two fingers zoom.
- Viewer: a file or zip with nothing in it that etchy can compare is refused with a clear message, instead of being taken for an
  empty board.

## [0.9.3] - 2026-12-30

### Added
- `etchy log v1.0..HEAD hardware/board.kicad_pcb` lists what each commit changed on a KiCad board: its layers, footprints, pads,
  tracks, vias and zones.

### Fixed
- A small file with thousands of lines across each other could take all the memory. Such a file is refused now, for Gerber,
  drill and KiCad files. Boards that people draw are far from the limit.
- **The GitHub Action with `path` could compare the wrong commits.** It showed no change with `pull_request_target` and the
  usual checkout, only looked at the last commit of a new branch, and could include changes that were already on the main
  branch. It now compares with the right commit, or fails and says what to do. A branch or tag as `old` works with the usual
  checkout, and a board that is new or gone is reported as a change.
- Gerber and drill files in Git LFS were left out without a word when comparing git commits. They are compared now, and it is
  an error if Git LFS is not set up. Comparing git commits from a folder inside the repository works too.
- Without KiCad, these are drawn as KiCad does: pads that only have copper on the layers that use them, if they overlap
  another pad or touch something of another net; openings in the mask over such pads, if the board has a least width for the
  mask; text of unusual thickness; and text with a space between lines.
- A KiCad 9 board with a trapezoid pad that has no slant was refused.

## [0.9.2] - 2026-12-30

### Added
- KiCad boards can be compared between two git commits: `etchy main HEAD hardware/board.kicad_pcb`. No checkout and no KiCad
  are needed, and boards in Git LFS work too.
- The GitHub Action has a `path`: with only the path of a board or a Gerber folder, it compares a pull request with the
  branch it goes into.
- Without KiCad, etchy now draws pads and vias that only have copper on the layers that use them, by the rule of KiCad 7 to 10.

### Fixed
- Without KiCad, a hole without plating had copper around it if its pad is smaller than the hole. KiCad leaves that out.

## [0.9.1] - 2026-12-29

### Added
- Boards saved by KiCad 6 and KiCad 8 are compared without KiCad too.
- Without KiCad, etchy now draws text that is cut out of an area, and text in other fonts by the letters that KiCad saves in
  the board. The font is not needed.

### Fixed
- Without KiCad, boards of KiCad 7 have openings in the mask over vias if the board's plot settings say so. A change of that
  setting was not shown.
- Without KiCad, plot settings in a board that change what a maker gets are named in a warning, as they are with KiCad.

## [0.9.0] - 2026-12-29

### Added
- KiCad boards are compared without KiCad, if it is not installed: etchy now has its own reader for boards that KiCad 7, 9
  or 10 has saved. It draws copper, mask, paste, silkscreen, outline and holes as KiCad plots them. What it can't draw yet
  is named in a warning: dimensions, fonts of their own, text that is cut out of an area, and pads or vias with copper only on
  the layers that use it. `--board-reader kicad` and `built-in` choose one (#122).
- A list of what changed on a KiCad board: footprints, pads, tracks, vias, zones, keepouts and what the board says about vias,
  with what is different about each. `--no-objects` leaves it out.
- The GitHub Action compares two `.kicad_pcb` files, with no KiCad on the runner.
- Viewer: KiCad boards open without KiCad too, also in the web viewer. A new Objects panel lists what changed. Click a row to
  mark it on the board, or double-click to go there.

### Changed
- **Checks of KiCad boards can fail now where they passed before.** A change in that list is a difference (exit 1) even if no
  layer looks different, such as a pad on another net or a net with another name. Locking something is not. Use
  `--no-objects` to go by the layers only, as before. Gates like `--fail-on-area` still do that, and the new
  `--fail-on-objects N` adds the list to them.

## [0.8.0] - 2026-12-28

### Added
- Viewer: if one release has a single board and the other only a panel, etchy finds the board on the panel by its
  holes, cuts it out along the board's edge and compares the two. It shows why that is the board, and refuses if it is not sure.
  It says if the boards on the panel differ, and if the board seems to have grown, shrunk or changed its edge.

## [0.7.0] - 2026-12-27

### Added
- Viewer: open two release zips, such as those Altium writes with every variant, the board and its panel. etchy
  reads each different set of Gerbers once, compares the two that belong together and says which they are.
  Before, all of them were put into one board, or the zip failed to open.
- Viewer: a list of what one release has and the other does not: Gerbers, drill files, BOM, schematic, drawings,
  3D models, variants. It looks at which files are there, not at what is in them.

### Changed
- The viewer always starts in a small window, also with files to open, and grows when there is something to show.

### Fixed
- Altium placement reports with a title above the header, or with the layer after the position, are read.
- Altium's `.PCBDwf` drawing is no longer taken for a placement file.
- Arcs from JLC's tool, which cuts digits off instead of rounding them, are read.

## [0.6.0] - 2026-12-27

### Added
- Viewer: click a change in a KiCad or Altium schematic to see it on the sheet, old beside new.
  Your own KiCad or altium_monkey draws the sheet, and etchy rings the pins that a net lost or
  gained and frames changed parts. A pin is only ringed if its place is proven, and otherwise the viewer says so.
  On public designs that is about 99 % of the connected pins with KiCad and 99.6 % with Altium.
  [`docs/TRUST.md`](docs/TRUST.md#marks-on-the-sheet) has the figures and what the marks can't tell.

## [0.5.2] - 2026-12-27

### Fixed
- The viewer started with two designs opens in the middle of the screen. On a small one
  part of it could be off the edge.
- Windows: the icon of etchy on the taskbar no longer goes blank after an upgrade. A pin made
  with an older version has to be unpinned and pinned once more.

### Changed
- Newer versions of the geometry libraries, one of which had a security advisory for a part
  etchy never used. Results are the same: on test boards areas differ by less than
  0.00001 mm².

## [0.5.1] - 2026-12-25

### Fixed
- The desktop viewer opens on Windows without a graphics driver, as in a virtual machine
  or some remote sessions. It draws with Direct3D there. Before, starting it did nothing
  and showed no error. If no way of drawing works, a message now says so.

## [0.5.0] - 2026-12-25

### Added
- Compare two KiCad schematics (`.kicad_sch` or `.kicad_pro`) as circuits:
  changed parts, values, other fields and nets, with JSON, Markdown and HTML
  reports. Needs KiCad 9 or 10 installed; set `ETCHY_KICAD_CLI` if it isn't
  found. Every list is checked by rebuilding the new circuit from it. Units of
  one part that disagree are compared one by one, with a warning.
- KiCad 10 design variants are compared by name.
- Compare two KiCad boards (`.kicad_pcb`) layer by layer without exporting Gerbers.
  KiCad plots both, and etchy checks that every track, via, pad, filled area and
  hole of the file is in the plots. All outputs, gates and waivers work. JSON gets a
  `native` object with the KiCad version and the layers left out. A copper area that
  was never filled is an error, unless `--allow-unfilled-zones` is given. With
  KiCad 10 etchy also says when filling the zones again would change the copper, on which
  layers and by how much, since a change can be hidden under an old fill.
  `--fail-on-stale-fill` makes that exit 1.
- Compare two Altium projects (`.PrjPcb`) the same way, variants included. Needs
  Python 3 with the package altium_monkey; set `ETCHY_ALTIUM_PYTHON` if it isn't
  found. etchy reads the sheets itself as well, and stops if altium_monkey left
  out a sheet, a part, a pin or a plain connection.
  Buses and signal harnesses are compared where altium_monkey is known to join
  them, and refused by name and place where it is not; `docs/TRUST.md` has the
  list.
- A schematic is checked against its own board, if there is one: the `.kicad_pcb`
  beside it, or the `.PcbDoc` files of the Altium project. The report says how many
  pins are joined alike and names those that are not. It is a warning only.
- The desktop viewer shows the same schematic comparison as a list with search,
  folding, and a net's pins on both sides. It reloads when any sheet changes.
  Settings has fields for the `kicad-cli` and the Python to use.
- The desktop viewer opens KiCad boards directly, with every tool working on them. If
  there are Gerbers in the board's folder, it offers those too. Picking a `.kicad_pcb` in
  Browse used to open its folder.

### Changed
- Altium boards given as input now say that etchy can't open them yet, instead of
  "not a directory".

## [0.4.0] - 2026-12-24

### Added
- The viewer opens as a small window that asks for the old and new revision:
  drop them, browse, pick a pack next to the one already loaded, or reopen a
  recent pair. Compare then opens the full viewer in the same window (#389).
- Open menu: Swap old and new, and Recent pairs (#389).
- One Browse button for folders, zips and PDFs. Pick a zip or PDF to open it, or
  any file in a Gerber folder to open the whole folder (#389).

### Changed
- The viewer window appears at once and loads in the background, with progress
  and Cancel. A failed or cancelled load leaves the comparison as it was (#389).
- `etchy-gui` with a bad path now shows the error in its window. Before, it
  printed to the terminal and exited with code 2, so on Windows nothing seemed
  to happen (#389).
- Two packs dropped together are ordered like revisions: `rev9` before `rev10`,
  and `old` before `new`. Before, plain name order got both wrong (#389).
- A single pack dropped on a full comparison asks which side it replaces.
  Before, it silently replaced the old side (#389).
- The startup splash is gone (#389).
- Boards load faster: the files of a fab pack are parsed in parallel, and the
  command line loads both revisions at the same time. Results, warnings and
  errors are the same as before.

## [0.3.1] - 2026-12-23

### Added
- Desktop viewer reloads and re-diffs when the opened files change on disk,
  for example after a re-export, so it no longer has to be reopened. It waits
  for half a second of quiet so a half-written fab pack is not read, and
  briefly says it reloaded. If the layers are the same as before, the camera,
  selected layer and visibility are kept; if a layer was added or removed, the
  view is reset and the notice says so. A failed reload keeps the previous
  result on screen with the error. Toggle in
  Settings > Input, on by default (#423).
- Viewer: Settings › Diff has a PDF render DPI setting. Changing it re-renders
  the open PDF pair and keeps the page, zoom, position and rulers (#223).

### Changed
- Viewer: a schematic PDF pair too big for the raster caps at the chosen DPI
  now renders at the highest DPI that fits instead of refusing to load. A
  warning in the warnings chip and the Pages panel names the DPI used, the
  page and the cap; Settings › Diff shows the lower DPI next to the chips. A
  pair that does not fit even at 72 DPI still fails loud (#223).

### Fixed
- A G75 arc whose start and end points are not the same distance from its
  centre now fails with an error naming both radii. Before, etchy drew a shape
  the file never defined, without a warning. Rounding to the file's coordinate
  grid is allowed for (#491).
- Windows installer: the desktop shortcut now carries the etchy icon, like the
  Start menu shortcut. Before, it borrowed the exe's icon through Windows' icon
  cache, so upgrading over an old build kept a blank desktop icon. The release
  build now fails if any installer shortcut has no icon.
- A pick-and-place file with a line holding only a quoted field (such as
  `""`) now fails with a parse error instead of crashing.
- A Gerber `%FS` format with more than six decimal digits now fails with a
  parse error instead of crashing the parser.
- A Gerber coordinate with more digits than any format allows (over 12
  significant digits) now fails with a parse error instead of overflowing.
- A Gerber command holding a non-ASCII byte now fails with a parse error
  instead of crashing the parser. Comments and attribute values may still
  hold UTF-8. Lines inside a multi-line `%` block are read as part of that
  block, not as commands of their own.
- A Gerber file attribute (`%TF`, or a `G04 #@! TF` comment) with too few
  values no longer crashes the parser. File attributes and comments carry no
  geometry and are skipped when resolving a layer.
- A Gerber `%TO.P` pin attribute without both a component and a pin now
  fails with a parse error instead of crashing the parser.
- A stroked Gerber arc whose radius is smaller than the stroke's half-width
  is now drawn with only the segments its curve needs. A 50 nm arc under a
  0.5 mm stroke took about a minute to resolve; it now takes milliseconds.
- Drill layers and layer diffs with many separate objects resolve much faster
  and with less memory: objects that cannot touch are merged in small groups
  instead of one pass. A drill file whose repeat code laid 50,000 holes in one
  column took over five minutes and 13 GB; it now takes seconds.
- An Excellon hit, slot end or tool size more than 10 m from the origin now
  fails with a parse error. A repeat code with a huge count and step walked
  53,000 holes 3.5 km down one column and took over a minute to load.

## [0.3.0] - 2026-11-23

### Added
- `etchy log <range> [subdir]` lists, per commit in a git range that touches the
  fab pack, which layers changed and by how much (area, regions), in summary,
  Markdown and JSON. Each commit is diffed against its first parent, no checkout.
  `--max-commits` (default 200) fails loud instead of truncating. A commit with
  files but no fab layers on either side (say a first commit holding only a
  README) is listed with pack `absent`, not an error (#424).
- Waivers: `--waivers FILE` accepts known changes, such as a bumped date code,
  so CI gates still pass. Each waiver is a per-layer box in board mm with a
  required reason. Only regions wholly inside a box are waived; partial overlaps
  stay unwaived and are named. The gates count only unwaived changes, while the
  summary, JSON, Markdown and HTML outputs list every waived region with its
  count, area and reason. Stale waivers are reported, and
  `--fail-on-stale-waivers` makes them exit 1. A bad waiver file exits 2 (#425).
- Drill table diffs cover drill layers exported as Gerber: each circle flash
  counts as a hole of its aperture diameter, so an Excellon revision and a
  Gerber revision compare by size. A Gerber drill layer with slots, regions or
  other apertures gets no table and a warning saying what it could not count
  (#457).
- Viewer change navigator: per-layer lists of changed regions with X2 labels,
  framing and highlight, stepped through with rebindable N/P keys (#419).
- Viewer single-set view: `etchy-gui <dir|zip>` opens one Gerber/Excellon set
  on its own, labelled as a single set and not a diff, with the layer list,
  visibility, pan/zoom and drill layers but no added/removed colouring.
  Diff-only controls are hidden or disabled. Opening or dropping an old
  revision turns it into a normal diff, and the welcome screen can show one
  loaded set alone, including in the web viewer (#466).
- Filename classification covers the default output names of Eagle, OrCAD
  Layout, Allegro and EasyEDA, with Protel pinned alongside Altium. Each scheme
  has a corpus list under `corpus/naming/`; ambiguous names stay `other` (#426).
- Linux ARM64 CLI archive (`etchy-cli-<tag>-linux-aarch64.tar.gz`, static musl)
  for ARM CI runners and 64-bit Raspberry Pi OS. The GitHub Action installs it
  on `linux/arm64` runners (#455).
- Release assets and the ghcr container image get a signed build provenance
  attestation, checked with `gh attestation verify <file> --repo Cimos/etchy`.
  Each release also ships CycloneDX SBOMs for the CLI and the viewer (#348).

### Changed
- **Behaviour change:** a drill-table count change is now a diff (#456). When a
  drill layer's hole or slot count changes for any tool size, the layer is
  `changed` and the CLI exits 1, even if the geometry is identical (a hole
  drilled twice at one spot). Renumbering tools of one size with the same
  counts is not a change. The summary, Markdown and HTML say the change is in
  the drill table only. JSON adds `drill_counts_changed` on the layer and
  `gate.drill_count_layers`. A count change on a gated layer fails the CI gate
  whatever `--fail-on-area`/`--fail-on-regions` say. This applies to tables
  built from Excellon and from Gerber drill layers.
- An Allegro `DRILL.art` film is classified as documentation (a drill drawing)
  instead of the drill layer (#426).
- Gerber X2 layers use less memory. Labelled objects are stored once in a
  compact form, not cloned beside the diff geometry. Region labels are
  unchanged (#443).
- Site download links and release status point to the published v0.2.0
  release (#458).

### Fixed
- A drill or placement file that fails to parse is no longer reported as
  "gerber parse failed". The message now reads "parse failed", after the
  file name and layer kind (#448).
- Viewer: load warnings now show in the warnings chip. A TZ drill file with no
  declared format (#429) warns there as it does in the CLI, and a web demo layer
  that fails to parse is named in a warning instead of silently missing from
  the diff (#449).
- Web viewer: the files of one drag-and-drop now load as one set. The browser
  reads each file on its own, so they could arrive over several frames and load
  as a partial board or split across sides. If a file can't be read, the drop
  now fails with a message instead of loading the rest (#453).

## [0.2.0] — 2026-10-26

### Added
- Changed-region lists include area, bounds and centroid in JSON, Markdown and HTML reports (#419, #442).
- Gerber X2 reference designators, pins and nets label the changed regions they touch (#420, #442).
- Drill table diffs report hole and slot counts by tool size and layer in all report formats (#422, #451).
- The GitHub Action links report artifacts from its PR comment and step summary (#421, #450).

### Changed
- The GitHub Action downloads and verifies release binaries, with source-build and local-binary options (#421, #450).
- Minimum supported Rust versions now match locked dependencies: 1.88 for core, CLI and KiCad; 1.92 for GUI and PDF (#350, #414).

### Fixed
- Sticky GitHub Action comments now retain their text when refreshed (#421, #450).
- Viewer labels use input names consistently, and web folder drops show an explanation (#329, #331, #447).
- Different non-UTF-8 filenames no longer count as an exact layer-name match (#431, #446).
- Excellon inline tool definitions select the new tool and apply only to later hits (#310, #400).
- Drill plating recognizes whole filename words and all-caps PTH/NPTH stems (#237, #430, #404, #446).
- Unreadable Excellon tool diameters fail with a line number (#428, #446).
- Unsupported Excellon body G-codes, including incremental coordinates, fail loud (#309, #400).
- Decimal-less Excellon LZ files without a declared digit format fail loud; TZ defaults show a warning (#319, #429, #406, #446).
- Unreadable pick-and-place rows fail loud, and quoted CSV fields parse correctly (#320, #401).
- Windows release builds check that the viewer executable contains an icon (#390, #440).
- The web demo isolates feedback collection from the default viewer and omits User-Agent (#337, #412, #432).
- KiCad and Eagle fab packs accept supported aperture macros and identity image commands (#316, #434).
- Non-UTF-8 layer filenames retain readable labels, while non-UTF-8 git subdirectories fail loud (#299, #407).
- Viewer base opacity affects Overlay only, leaving Old, New, Split and Swipe visible (#324, #408).
- Layer gate names use exact matches and reject unknown fragments (#304, #402).
- Open Gerber regions count toward the point ceiling while they are buffered (#315, #403).
- Coincident-endpoint single-quadrant Gerber arcs fail loud (#321, #405).

### Documentation
- Added a GitLab CI recipe for a verified release binary, merge-request gate, report artifact and note (#427, #450).
- Updated dependency, corpus, web-demo and site examples to match the code and shared demo output (#345, #342, #433).
- Release preparation now cuts the changelog before the tag and keeps an empty Unreleased section (#269).

## [0.1.2] — 2026-10-25

### Fixed
- Windows: `etchy.exe` and `etchy-gui.exe` link the C runtime statically, so
  they run on a clean install without the Visual C++ redistributable. 0.1.1
  failed winget validation with STATUS_DLL_NOT_FOUND (#415).

## [0.1.1] — 2026-10-03

### Added
- **Desktop viewer installers:** each release now ships `etchy-viewer-…` as a
  Windows `.msi`, a macOS `.dmg` (Apple Silicon) and a Linux `.AppImage` and
  `.deb`, built by cargo-packager in the release workflow. A Homebrew cask is
  available from the `cimos/etchy` tap. The `.msi`, `.deb` and Homebrew
  installs also put the `etchy` command-line tool on PATH.
- The Windows viewer carries the etchy app icon (#390).
- `README-CLI.txt` in every command-line archive, explaining that it is a
  terminal tool and how to run it.

### Changed
- Command-line archives are renamed `etchy-cli-<version>-<os>` so they are not
  mistaken for the viewer.
- The Windows viewer no longer opens a console window behind it.
- The release workflow can be run by hand to build every asset without
  publishing.

### Fixed
- The viewer resolves relative folder arguments correctly when launched from
  an AppImage.

## [0.1.0] — 2026-10-02

### Added
- **Schematic-PDF diff, end to end (#63):** `etchy old.pdf new.pdf` runs a
  page-by-page pixel diff in the CLI (summary / JSON / Markdown, `--dpi`,
  `--out` overlay PNGs, a per-page pixel cap) and the viewer opens the same pair
  with the full mode set on native and web. Pages pair by content, so an
  inserted sheet is one extra row instead of a desynced document.
- **Raster page-diff engine** (`etchy_core::imagediff`) — the pure-Rust foundation
  for schematic-PDF diff (#63). Diffs two same-size RGBA pages into added / removed
  / changed pixel tallies, a connected-region count (4-connectivity, with a
  noise-size filter), and a brand-coloured overlay (green added / red removed /
  amber changed on a ghosted page). Fails loud on a page-size or buffer mismatch —
  etchy never rescales or realigns a raster.
- **Schematic-PDF page diff** (`etchy-pdf`, behind the `pdf` feature) — a pure-Rust
  rasterizer (hayro, no C++/PDFium) renders each page and feeds the raster engine.
  `diff_pdfs` returns per-page tallies + a PNG-encodable overlay; `available()`
  reports whether the backend was compiled in. The heavy PDF stack (and its higher
  MSRV) only builds with `--features pdf`, so a default build stays lean.
- **Viewer shell redesign** (#167 → #175 → #182 → #202, plus #210/#214/#226/#229/
  #232/#233): a VS Code-style activity rail — flippable to either side — opening
  **Layers** and **Export** panels, with **Measure** as a plain tool toggle
  between them (no panel) and **Settings** as a gear pinned at the bottom. The
  top bar keeps only the board labels, the Overlay / Old / New / Split / Swipe
  segment, and Help / Fit / Open. Settings gained a hotkey editor where every
  action rebinds, and the build's git short sha is baked in and shown in Help so
  a browser tab can prove which build it runs.
- **Eyes-only layer visibility with a Focus slider (#224):** the old
  single/highlight/all/none view segment is gone. Eyes are the only visibility
  control, selection no longer hides anything, and a Focus slider renders every
  non-selected visible layer at `1 − focus` — base and diff geometry alike — so a
  busy board can be buried without hiding it. Hiding every eye now leaves a
  genuinely blank canvas.
- **Five-line CI adoption (#241):** adding the GitHub Action to a repo takes a
  five-line `uses:` block. The Action supplies its own token and posts a sticky
  per-layer table on the pull request, editing it in place on each push.
- **Help menu (viewer):** a toolbar **Help** menu with links to the GitHub repo,
  the website, "report an issue", and **Sponsor / fund etchy** (GitHub Sponsors),
  plus the version. Opens links in the browser on native and web. A repo
  `.github/FUNDING.yml` adds the Sponsor button too.
- **Pick-and-place input (#115):** centroid files (KiCad `.pos`, and Altium/JLC/
  generic centroid CSVs) are parsed and each component rendered as a rotated
  marker at its position, so **moved / rotated / added / removed parts diff** in
  the overlay, HTML, magnitudes, and CI gate — as geometry, not a BOM list. New
  `LayerKind::Placement`; routed by all loaders (CLI + GUI + web).
- **HTML report (M1):** `--html <file>` writes a single self-contained HTML report
  — totals, warnings, and each changed layer's overlay (the per-layer SVG, inlined)
  with its magnitudes. No external assets; shareable and printable.
- **Git-refs invocation (M2):** `etchy <refA> <refB> [subdir]` diffs two committed
  revisions of a repo's Gerbers with no checkout (reads the blobs via `git`).
  Auto-detected when the OLD argument isn't a directory, or forced with `--git`.
- **CI gate thresholds (M2):** `--fail-on-area <mm²>` and `--fail-on-regions <n>`
  gate the exit code on the *magnitude* of change, and `--gate-layers <spec>`
  (e.g. `copper`) scopes the gate to specific layers — so a pipeline can fail on
  copper changes and ignore silkscreen churn. With no flags the exit contract is
  unchanged (any change ⇒ exit 1). The verdict prints to stderr.
- **Settable PDF resolution in the viewer (#223):** 150 / 200 / 300 DPI chips in
  Settings › Diff, default 200. Changing it re-rasterizes the loaded pair from the
  retained source bytes; a DPI that breaches the raster caps fails loud and the
  setting reverts.

### Changed
- **Release binaries and the container ship the PDF feature (#252):** both are
  built with `--features pdf`, so a downloaded etchy diffs schematic PDFs without
  a rebuild. hayro is pure Rust and links static on musl.
- **Supply-chain hardening of CI (#278):** third-party actions are pinned by
  commit SHA, the release token is scoped to the job that publishes, wasm
  tarballs are checksummed, `cargo-deny` is pinned, and the golden-corpus gate
  and demo-asset guard were repaired.
- **Export always lands somewhere findable (#222):** native writes an
  `etchy-export/` folder next to the last opened input and reports the absolute
  path; the web build downloads a single file directly and bundles a multi-file
  set into one zip, because browsers block the second and later automatic
  downloads from one click.

### Fixed
- **The demo server no longer serves the feedback log or tester screenshots over
  GET** (#334). The block compared the raw request string, so `/feedback%2Ejsonl`,
  `/./feedback.jsonl` and `//feedback.jsonl` fetched the file, and the
  `screenshots/` dir beside it was never blocked at all — anyone on the LAN could
  list and pull every tester's IP, name, text and screenshots. The decision is now
  made on the resolved real path (feedback file, script, anything under
  `screenshots/`), directory listings return 404, and an offline unittest covers
  the bypasses (`deploy/demo/test_etchy_server.py`).
- **A schematic page whose paper size changed is now a diff, not an error**
  (#262). A resized sheet used to fail the whole run with `ImageSizeMismatch` and
  exit 2 — which CI treats as infrastructure failure to retry, not a review gate
  to block. A resized sheet is a legitimate revision diff, so it is now reported
  as a fully-changed page and the run exits 1; exit 2 is reserved for input etchy
  cannot render at all. The rest of the document still diffs normally. Both pixel
  sizes are named in the summary, the Markdown, the JSON (`size_change`), and the
  viewer, so a 100%-changed page with zero changed pixels never looks like a tool
  bug. Two rasters of different sizes have no pixel correspondence, so such a page
  has no diff overlay: the viewer shows both sheets side by side at their true
  scale (etchy still never rescales a raster) and the Export tab names the page
  and the reason instead of quietly omitting its PNG.
  Sizes are compared with a **2 px per-axis tolerance**: flooring
  `points × dpi / 72` puts two exports of the same paper a pixel apart (an A4
  landscape `MediaBox [0 0 842 595]` gives 1754×1239 px at 150 DPI, the exact
  `[0 0 841.89 595.276]` gives 1753×1240), and calling that a resize would throw
  the sheet's whole pixel diff away. Within the tolerance it is the same sheet:
  both rasters are cropped to the region they share, the pair is diffed in full,
  and the crop is reported (`rounding_crop` in the JSON, a "page size rounding"
  line in the summary/Markdown, a chip in the viewer).
- **A PDF sheet inserted mid-document no longer desyncs every later page**
  (#249). Pages used to pair strictly by index, so inserting one sheet made every
  following pair compare the wrong sheets — all of them reported as heavily
  changed, drowning the real edit. Pages now pair by **content**: each rasterized
  page is fingerprinted (a 16×16 grid of per-cell ink coverage, taken off the
  raster already rendered) and the two revisions' page sequences are aligned, so an
  inserted or removed sheet becomes an explicit `new-only` / `old-only` row and the
  sheets around it keep pairing with themselves. The alignment is always stated —
  in the summary, the Markdown table, the JSON (`alignment`), and the viewer —
  except when it is the plain index pairing, which says nothing extra. The
  fingerprint only decides *which* pages pair: every paired sheet still gets the
  full pixel diff (a lossy digest must never stand in for one), and every page of
  both revisions appears exactly once. Per-page rows now carry `old_page` /
  `new_page` so the sheet each row compares is explicit.
  Each cell's value is the fraction of it darker than a **fixed absolute**
  luminance, quantized on a log ladder, and two digests are compared by L1 distance
  over those per-cell values. That keeps the digest local: ink added anywhere moves
  only the cells it touches, which is what sparse schematic line art needs. Two
  ceilings sit on top of it. A re-pairing is adopted only when it beats plain index
  pairing by a clear margin *and* every pair it chooses is more alike than chance;
  otherwise the alignment keeps index pairing and says "page alignment was
  ambiguous, paired by index" (the JSON gains `alignment.basis`). And the page
  count is capped at **1024 per side** before the alignment matrix is allocated —
  it is quadratic in the page count, so two 10 000-page PDFs (small files, under
  every other cap) would otherwise ask for 800 MB and abort the process with no
  message; over the cap etchy exits 2 naming the input, the count and the limit.
- **The PDF noise floor can no longer hide a change silently** (#276): regions
  under `--min-region-px` are kept out of the overlay but still counted, still
  reported, and still make the run a difference. The default is 1, which hides
  nothing.
- **Real-board (Altium) validation fixes** — found by running a full production
  fab pack end-to-end: tool definitions with feed/speed *before* the diameter
  (`T1F00S00C0.00787`) now parse (the whole pack was rejected); Altium's columned
  pick-and-place format (trailing quoted multi-word descriptions) now parses
  every row (rows with spaces in the description were silently skipped — a
  partial placement diff); and the same-board guard now compares **physical
  layers only**, so a drill drawing regenerated with a legend table no longer
  false-positives as "not the same board".
- **Ten trust defects from an adversarial code review** (all reproduced by
  failing tests first): Excellon headerless files no longer resolve to an empty
  drill layer; inline digit formats (`METRIC,LZ,0000.00`) now scale coordinates
  correctly; `R` repeat codes emit the repeated hits instead of one phantom hole;
  `G00`/`G01` tool-up moves no longer paint phantom holes; tool lines with
  feed/speed fields (`T1C0.5F200S65`, `T01F200S65`) parse instead of rejecting
  the file or being ignored. A misnamed drill file (e.g. Altium `Board.TXT`) now
  lands on the Drill layer by content, so `--gate-layers drill` sees it; unknown
  `--gate-layers` tokens are a loud exit 2 instead of a silently disarmed gate;
  git mode is explicit (`--git`/`[SUBDIR]`) so a typo'd folder can't be
  reinterpreted as a ref, and whole-repo git diffs print a scoping note.
- **Engine correctness on real exports:** `G74`/`G75` arc quadrant mode is
  honoured and tiny-arc tessellation is floored (#274); drill files are classified
  by plating (PTH / NPTH) so they pair like with like (#275); positional layer
  pairing is guarded against matching unrelated files (#273); and X2
  `.FileFunction` attributes are cross-checked against the filename, with the
  core's test-coverage gaps closed (#239, #240).
- **Viewer trust and fidelity:** four trust bugs in the diff canvas (#277),
  export colour fidelity and input size guards (#244, #246, #247), and the app
  icon now sets the native window icon (#282). MSAA is dropped under software
  rendering so the viewer doesn't peg a WSL machine (#216).
- **CLI robustness (#279):** a broken pipe (piping into `head`) exits quietly
  instead of panicking, the gate verdict wording is unambiguous, and a PDF
  mismatch reports properly.

## [0.1.0-rc1] — 2026-07-01

First tagged pre-release: the engine, CLI and native viewer diffing real
production fab packs, with the release pipeline proven across four platforms.

### Added
- **Distribution (1.0 track):** a **distroless container** (`Dockerfile` — a
  static musl `etchy` CLI in `gcr.io/distroless/static`, ~11 MB, no shell/libc)
  and a lean, tag-triggered **release workflow** (`.github/workflows/release.yml`)
  that builds per-OS CLI binaries (Linux musl static, macOS x86_64 + arm64,
  Windows) and attaches the archives + `SHA256SUMS` to the GitHub Release.
- Phase-0 scaffold: Cargo workspace (`etchy-core`, `etchy-cli`, `etchy-gui`,
  `etchy-pdf`), dual MIT/Apache-2.0 license, CI (build + test matrix on
  Linux/macOS/Windows), and the planning docs (roadmap, developer guide,
  product discovery).
- Core IR types: `geo::{Pt, Aperture, Primitive}`, `model::{Layer, LayerKind}`,
  `diff::LayerChange`, `report::DiffReport` (+ `SCHEMA_VERSION`).
- `etchy` CLI exit-code contract (0 = no diff, 1 = diff found, 2 = error).
- Phase-0 de-risking spikes (throwaway, dev-deps only):
  - **Spike 1** (`examples/spike1.rs`): proves the `i_overlay` 7.0 polygon-diff
    engine — correctness vs synthetic ground truth, ~2.1 s / ~373 MB on a dense
    16-layer board, deterministic. **GO.** See `docs/SPIKE_1.md`.
  - **Spike 2** (`examples/spike2.rs`): validates `gerber-parser` 0.5 + scopes the
    hand-rolled Excellon parser over a 520-file multi-vendor corpus (0 panics;
    full modern-feature coverage; gaps catalogued). **GO.** See `docs/SPIKE_2.md`.
- **Golden-corpus harness** (the trust backbone, `crates/etchy-core/tests/`):
  self-contained synthetic golden tests vs exact ground truth, `proptest`
  invariants (`diff(A,A)=∅`, add/remove symmetry, area bounds, determinism),
  and fuzz-lite "never panics on arbitrary input" — wired into CI via `cargo test`.
- **Milestone 1 — engine + CLI (first vertical slice).** The spike-proven
  pipeline promoted into a real `etchy-core` library and a working `etchy` CLI
  (design: `docs/M1_ENGINE_DESIGN.md`):
  - Engine: Gerber bytes → `parse_gerber` (graphics-state resolve, **flash of
    circle/rect apertures**) → `polygonize` → `diff_layer` (i_overlay **i64
    integer** engine; `added = B−A`, `removed = A−B`) → measure (exact `i128` nm²
    + region count) → `compare` (same-board guard, pair-by-kind, `DiffReport`).
    Coordinates quantized mm → i64 nm via a guarded `quantize_mm`. Core stays
    pure (no I/O / path / `println!` / `exit`).
  - **Fail-loud trust bar:** every unrendered feature (traces/regions/arcs/macros/
    obround/polarity/drilled apertures, compact multi-command-per-line Gerber,
    non-positive apertures, parse errors) is a typed `EngineError`, never a
    silent or wrong-but-quiet diff.
  - CLI `etchy <old> <new>`: dir walk + content-sniff + filename→`LayerKind`
    classify (I/O lives in the CLI), terminal summary, `--json` report
    (`schema_version = 1`, exact nm² as strings), exit codes 0/1/2.
  - The Phase-0 golden/property harness retargeted onto the shipping library;
    new `etchy-cli/tests/cli.rs` pins the exit-code + JSON contract.
  - Hardened against an adversarial review pass (overflow cap, duplicate-layer-kind
    rejection, compact-line detection, sniff robustness, empty-layer status).
  - Scope deferred to later increments: line/region/arc/macro polygonization, the
    Gerber `*`-tokenization shim, Excellon, SVG/HTML/heatmap render, the egui GUI.
- **Full Gerber polygonizer + native GUI — diffs real production boards.** The
  engine grew from flash-only to a complete RS-274X graphics-state machine:
  - **Normalization shim** (`gerber::normalize`): splits compact/`*`-packed and
    combined `Gnn…Dnn` blocks into one command per line (recovering geometry the
    line-oriented parser would drop), drops deprecated `G70/G71/G90/G54`, fails
    loud on `G91`.
  - **Geometry** (`geom`): stroked `D01` lines and `G02/G03` arcs (capsule
    Minkowski stroke; sagitta-bounded tessellation), `G36/G37` region fills
    (even-odd normalized), circle/rect/**obround**/polygon flashes, and an
    **aperture-macro evaluator** (circle/center-line/outline/vector-line/polygon
    primitives, rotation, per-primitive exposure).
  - **Polarity:** `LPD/LPC` resolved as `dark − clear` in one boolean pass per
    layer (`boolean` module, shared with the diff). i_overlay's types no longer
    leak past it.
  - Layer **pairing is now by filename** (exact for same-board revisions; never
    collapses multiple same-kind layers); the same-board guard tolerance is
    generous (catches gross mismatches, allows revision edge changes).
  - **Native egui GUI** (`etchy-gui <old> <new>`): changed-first layer list +
    pan/zoom canvas (added green / removed red, base toggle, Overlay/Before/After),
    with a WSL software-GL/X11 fallback so it launches out-of-the-box.
  - Validated end-to-end on a second real **Altium** board (revs A↔B):
    16 layers, all features exercised; `diff(A,A)=∅`; A↔B yields a full diff.
- **Excellon / NC drill input** — hits and slots parsed into a drill layer, routed
  through the same front-end in the CLI and the viewer, so drilled features diff
  alongside copper.
- **Exports:** per-layer SVG overlays of the diff, plus a copper-area CSV.
- **The viewer grew into a usable tool:** a multi-layer view with highlight/dim
  and group show/hide, a **swipe/curtain** compare and a side-by-side split, a
  measure tool with a grid overlay, an Open revision A / B loader (folder, `.zip`
  or drag-and-drop, remembering the last directory), per-layer change percentages,
  a unified Settings panel with persisted settings and configurable canvas and
  grid colours, per-ECAD input presets, mode hotkeys, and a brand splash on
  startup.
- **Trust in the render:** zoom-stable diff level-of-detail with marker dots so a
  real change never fades to nothing, tessellation-robust region counts, and
  edge-stroked compact regions so adjacent added and removed geometry reads apart.

### Changed
- **Same-board guard tightened to spec** — 1 mm / 2 % of span rather than 10 %, so
  a genuinely different board is caught while a revision's edge changes still pass.
- **Layer classification** types Altium fab-documentation Gerbers as their own kind
  instead of lumping them in with the rest.
- **Performance:** the per-layer diff runs in parallel (rayon), layer geometry is
  shared by `Arc` instead of deep-cloned, render-only base-mesh simplification and
  pre-reserved per-frame buffers cut all-layers pan cost, and the renderer moved
  from wgpu to glow with a release profile to shrink the binary.

### Security
- **Resource caps** on total input size, per-layer object count, and per-layer
  point and polarity-span counts, so a hostile or malformed file fails loud
  instead of exhausting memory.
- `cargo-deny` runs in CI, with a fuzz target and a parser panic boundary.

### Notes
- Crates are std-only at Phase 0 so the workspace builds without a local
  toolchain; the verified real dependencies (clap, i_overlay, eframe,
  pdfium-render, askama, …) are added per-module starting in Milestone 1.

[Unreleased]: https://github.com/Cimos/etchy/compare/v0.9.7...HEAD
[0.9.7]: https://github.com/Cimos/etchy/compare/v0.9.6...v0.9.7
[0.9.6]: https://github.com/Cimos/etchy/compare/v0.9.5...v0.9.6
[0.9.5]: https://github.com/Cimos/etchy/compare/v0.9.4...v0.9.5
[0.9.4]: https://github.com/Cimos/etchy/compare/v0.9.3...v0.9.4
[0.9.3]: https://github.com/Cimos/etchy/compare/v0.9.2...v0.9.3
[0.9.2]: https://github.com/Cimos/etchy/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/Cimos/etchy/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/Cimos/etchy/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/Cimos/etchy/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/Cimos/etchy/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Cimos/etchy/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/Cimos/etchy/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/Cimos/etchy/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/Cimos/etchy/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/Cimos/etchy/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/Cimos/etchy/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Cimos/etchy/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Cimos/etchy/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/Cimos/etchy/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Cimos/etchy/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Cimos/etchy/compare/v0.1.0-rc1...v0.1.0
[0.1.0-rc1]: https://github.com/Cimos/etchy/releases/tag/v0.1.0-rc1
