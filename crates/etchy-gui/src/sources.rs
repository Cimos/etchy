//! Reading fab packs, PDFs and designs, from paths, drops and the command line.

use super::*;

/// One loaded revision, retained so either side can be swapped and re-diffed
/// without re-reading the other (#120). Geometry is `Arc`-shared, so keeping the
/// source board alongside the diff is cheap.
#[derive(Clone)]
pub(crate) struct LoadedBoard {
    pub(crate) label: String,
    pub(crate) board: etchy_core::Board,
    pub(crate) fmt: Option<etchy_core::GerberFormat>,
    /// Load notices for this revision (an assumed drill format, a skipped demo
    /// layer), shown in the warnings chip with the diff warnings (#449).
    pub(crate) warnings: Vec<String>,
    /// What only a KiCad board has, whatever read it.
    pub(crate) kicad: Option<std::sync::Arc<KicadBoard>>,
    /// Set for a KiCad board that was opened directly.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) native: Option<std::sync::Arc<NativeInfo>>,
}

pub(crate) struct KicadBoard {
    /// Footprints, pads, tracks, vias and zones, or why they can't be listed.
    pub(crate) objects: Result<Vec<etchy_kicad::Object>, String>,
    /// Whether etchy drew the board, and no KiCad plotted it.
    pub(crate) is_own: bool,
    /// Whether it has zones with a fill, which can be out of date.
    pub(crate) has_fills: bool,
    pub(crate) rules: Rules,
    pub(crate) left_out: Vec<String>,
}

/// The design rules that belong to a KiCad board, in a file beside it.
pub(crate) enum Rules {
    /// Their text, or none if there is no such file.
    Known(Option<String>),
    /// Only the board was opened, so nobody knows.
    NotGiven,
}

/// Reads a KiCad board without KiCad.
pub(crate) fn board_from_kicad_file(
    label: String,
    bytes: &[u8],
    allow_unfilled_zones: bool,
    rules: Rules,
) -> Result<LoadedBoard, etchy_kicad::LoadError> {
    let loaded = etchy_kicad::load(bytes, allow_unfilled_zones)?;
    Ok(LoadedBoard {
        label,
        board: loaded.board,
        fmt: None,
        warnings: loaded.warnings,
        kicad: Some(std::sync::Arc::new(KicadBoard {
            objects: loaded.objects.map_err(|e| e.to_string()),
            is_own: true,
            has_fills: loaded.has_fills,
            rules,
            left_out: loaded.left_out,
        })),
        #[cfg(not(target_arch = "wasm32"))]
        native: None,
    })
}

/// Reads a zip in memory: Gerbers, or a KiCad project with one board.
fn board_from_zip(
    label: String,
    bytes: Vec<u8>,
    allow_unfilled_zones: bool,
) -> anyhow::Result<LoadedBoard> {
    if let Some(own) = loader::board_in_zip(&bytes)? {
        let board = board_from_kicad_file(
            label,
            &own.bytes,
            allow_unfilled_zones,
            Rules::Known(own.rules),
        );
        return Ok(board?);
    }
    let (board, fmt, warnings) = loader::load_zip(bytes)?;
    Ok(LoadedBoard {
        kicad: None,
        label,
        board,
        fmt,
        warnings,
        #[cfg(not(target_arch = "wasm32"))]
        native: None,
    })
}

/// How the user's KiCad read a board.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct NativeInfo {
    pub(crate) read_with: String,
    /// Layers with something on them that are not shown.
    pub(crate) left_out: Vec<String>,
    /// The folders of the design. No program in them is to be run.
    pub(crate) folders: Vec<std::path::PathBuf>,
    pub(crate) fill: etchy_convert::FillCheck,
    /// What is compared besides the plots.
    pub(crate) design: std::sync::Arc<etchy_convert::DesignFacts>,
    pub(crate) file: std::path::PathBuf,
}

/// One loaded schematic PDF revision (#63): the raw bytes, rasterized when both
/// sides are present (the diff needs both, and DPI/pairing are pair-level).
#[derive(Clone)]
pub(crate) struct LoadedPdf {
    pub(crate) label: String,
    pub(crate) bytes: Vec<u8>,
}

/// One loaded input revision: a Gerber board or a schematic PDF (#63). The two
/// kinds never mix — `compute_diff` fails loud on a PDF-vs-Gerber pair.
#[derive(Clone)]
pub(crate) enum LoadedSource {
    Board(LoadedBoard),
    Pdf(LoadedPdf),
    #[cfg(not(target_arch = "wasm32"))]
    Schematic(LoadedSchematic),
    /// A zip, with one set of Gerbers or several.
    #[cfg(not(target_arch = "wasm32"))]
    Release(LoadedRelease),
}

/// A zip with every set of Gerbers in it read.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct LoadedRelease {
    pub(crate) label: String,
    pub(crate) zip: std::sync::Arc<loader::ReadZip>,
}

#[cfg(not(target_arch = "wasm32"))]
impl LoadedRelease {
    /// One of its sets as a board of its own.
    pub(crate) fn board(&self, at: usize) -> anyhow::Result<LoadedBoard> {
        let (board, fmt, warnings) = match &self.zip.sets[at].board {
            Ok(board) => board.clone(),
            Err(e) => anyhow::bail!("{}: {e}", self.label),
        };
        Ok(LoadedBoard {
            kicad: None,
            label: self.label.clone(),
            board,
            fmt,
            warnings,
            native: None,
        })
    }
}

/// One schematic revision, read and checked by the user's KiCad or altium_monkey.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct LoadedSchematic {
    pub(crate) label: String,
    pub(crate) schematic: std::sync::Arc<etchy_convert::Schematic>,
}

impl LoadedSource {
    pub(crate) fn label(&self) -> &str {
        match self {
            LoadedSource::Board(b) => &b.label,
            LoadedSource::Pdf(p) => &p.label,
            #[cfg(not(target_arch = "wasm32"))]
            LoadedSource::Schematic(s) => &s.label,
            #[cfg(not(target_arch = "wasm32"))]
            LoadedSource::Release(r) => &r.label,
        }
    }
}

/// What one drop or file pick resolved to (#325). Usually a single source for
/// the side the gesture targeted; exactly two fab packs dropped together fill
/// both sides at once (old = first by name, new = second) instead of one of them
/// silently winning.
pub(crate) enum DroppedSources {
    One(LoadedSource),
    // Native loads a pair through its two origins and only ever refuses this.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    Pair {
        old: LoadedSource,
        new: LoadedSource,
    },
}

/// The one message for every ambiguous multi-pack drop (#325): shown verbatim
/// so the user learns the accepted shapes instead of guessing why nothing loaded.
pub(crate) const DROP_SHAPE_HINT: &str =
    "drop one fab pack per side: either one zip, or two zips for old and new, or loose layer files";

/// Shown when a folder is dropped on the web viewer (#331). A browser can't
/// hand over a folder's files, so the drop is refused out loud instead of
/// loading nothing (or only the loose files beside it).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const WEB_FOLDER_DROP_ERROR: &str =
    "folders can't be dropped in the browser — zip the fab pack or select the files";

/// Set by the web drop listener when a drop held a folder; drained once per
/// frame into `load_error` (#331).
#[cfg(target_arch = "wasm32")]
pub(crate) static WEB_FOLDER_DROPPED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Set by the web drop listener to the number of files a drop handed over;
/// drained once per frame into the drop batch (#453).
#[cfg(target_arch = "wasm32")]
pub(crate) static WEB_DROP_FILE_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The page's canvas that eframe runs in (and listens for drops on).
#[cfg(target_arch = "wasm32")]
pub(crate) const WEB_CANVAS_ID: &str = "the_canvas_id";

/// The Open menu's drag-and-drop hint, per surface (#331).
pub(crate) fn open_menu_drop_hint(web: bool) -> &'static str {
    if web {
        "…or drop a KiCad board, a .zip, Gerbers or a PDF on the page\n\
         (a folder can't be dropped in the browser)"
    } else {
        "…or drop a board, a folder or a zip on the window\n\
         (if the file dialog doesn't open)"
    }
}

/// Web: watch drops for folders (#331). eframe reads only `DataTransfer.files`,
/// and a folder there fails to read and is skipped, so a folder drop loaded
/// nothing with no message. This listener runs in the capture phase, before
/// eframe's own, and refuses any drop holding a folder: it stops the event so
/// no partial set of loose files loads either, and flags the error for the
/// next frame.
///
/// For any other drop it records how many files the browser handed over, so
/// the frame loop can wait until eframe has read them all (#453).
#[cfg(target_arch = "wasm32")]
pub(crate) fn install_web_folder_drop_guard(ctx: egui::Context) {
    use eframe::wasm_bindgen::closure::Closure;
    use eframe::wasm_bindgen::JsCast as _;
    let Some(win) = web_sys::window() else {
        return;
    };
    let on_drop = Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |ev: web_sys::DragEvent| {
        let Some(dt) = ev.data_transfer() else {
            return;
        };
        let items = dt.items();
        let has_folder = (0..items.length()).any(|i| {
            items
                .get(i)
                .filter(|item| item.kind() == "file")
                .and_then(|item| item.webkit_get_as_entry().ok().flatten())
                .is_some_and(|entry| entry.is_directory())
        });
        if has_folder {
            ev.prevent_default();
            ev.stop_propagation();
            WEB_FOLDER_DROPPED.store(true, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
            return;
        }
        // eframe reads drops only on its canvas; a drop elsewhere loads
        // nothing, so counting it would leave the batch waiting for files
        // that never come.
        let on_canvas = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|el| el.id() == WEB_CANVAS_ID);
        let count = dt.files().map_or(0, |f| f.length() as usize);
        if on_canvas && count > 0 {
            WEB_DROP_FILE_COUNT.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
        }
    });
    let _ = win.add_event_listener_with_callback_and_bool(
        "drop",
        on_drop.as_ref().unchecked_ref(),
        true,
    );
    // The listener lives as long as the page.
    on_drop.forget();
}

/// The computed comparison of two sources: a geometric board diff, or a per-page
/// PDF pixel diff (#63).
pub(crate) enum ComputedDiff {
    /// With the changed objects if both are KiCad boards.
    Board(BoardDiff, Option<Box<objects::ObjectList>>),
    Pdf(PdfView),
    #[cfg(not(target_arch = "wasm32"))]
    Circuit(Box<circuitview::CircuitView>),
    /// Two sides of which one is a zip. Without a diff the user has to choose first.
    #[cfg(not(target_arch = "wasm32"))]
    Release(Box<releaseview::ReleaseView>, Option<BoardDiff>),
}

/// Diff two loaded sources. Both Gerber → the geometry diff; both PDF → the
/// per-page pixel diff at `pdf_dpi` (a loud error when this build lacks the
/// `pdf` feature); mixed → a loud error, never a guess.
pub(crate) fn compute_diff(
    old: &LoadedSource,
    new: &LoadedSource,
    pdf_dpi: f32,
    #[cfg(not(target_arch = "wasm32"))] pick: Option<&releaseview::Pick>,
) -> anyhow::Result<ComputedDiff> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(mut view) = releaseview::ReleaseView::new(old, new, pick) {
        let board = |source: &LoadedSource, at: usize| match source {
            LoadedSource::Release(r) => r.board(at),
            LoadedSource::Board(b) => Ok(b.clone()),
            _ => unreachable!("only these two have sets of Gerbers"),
        };
        let mut diff = None;
        if let (None, Some((o, n))) = (&view.why, view.picked) {
            diff = Some(diff_from_sources(&board(old, o)?, &board(new, n)?)?);
        } else if let Some(mut found) = view.compare_on_panel(old, new, pick)? {
            if let Some((o, n)) = view.picked {
                add_load_warnings(&mut found, &board(old, o)?, &board(new, n)?);
            }
            for warning in &mut found.report.warnings {
                *warning = etchy_circuit::clean(warning);
            }
            diff = Some(found);
        }
        for layer in diff.iter().flat_map(|d| &d.report.layers) {
            use etchy_core::LayerStatus::{AddedLayer, RemovedLayer};
            match (&layer.status, &layer.label_old, &layer.label_new) {
                (RemovedLayer, Some(label), _) => view.layers[0].push(label.clone()),
                (AddedLayer, _, Some(label)) => view.layers[1].push(label.clone()),
                _ => {}
            }
        }
        return Ok(ComputedDiff::Release(Box::new(view), diff));
    }
    match (old, new) {
        (LoadedSource::Board(o), LoadedSource::Board(n)) => {
            #[cfg(not(target_arch = "wasm32"))]
            let (o, n) = &with_one_reader(o, n)?;
            check_same_kind(o, n)?;
            let list = objects::ObjectList::new(o, n).map(Box::new);
            Ok(ComputedDiff::Board(diff_from_sources(o, n)?, list))
        }
        (LoadedSource::Pdf(o), LoadedSource::Pdf(n)) => Ok(ComputedDiff::Pdf(
            pdfview::build_pdf_view_fitted(&o.bytes, &n.bytes, pdf_dpi)?,
        )),
        #[cfg(not(target_arch = "wasm32"))]
        (LoadedSource::Schematic(o), LoadedSource::Schematic(n)) => {
            let view = circuitview::CircuitView::new(&o.schematic, &n.schematic)?;
            Ok(ComputedDiff::Circuit(Box::new(view)))
        }
        #[cfg(not(target_arch = "wasm32"))]
        (LoadedSource::Schematic(s), other) | (other, LoadedSource::Schematic(s)) => {
            anyhow::bail!(
                "a schematic can only be compared with another schematic, but {} is one and {} \
                 is not",
                s.label,
                other.label()
            )
        }
        #[cfg(not(target_arch = "wasm32"))]
        (LoadedSource::Board(b), LoadedSource::Release(r)) => {
            check_same_kind(b, &r.board(0)?)?;
            anyhow::bail!("{} can't be compared with {}", b.label, r.label)
        }
        #[cfg(not(target_arch = "wasm32"))]
        (LoadedSource::Release(r), LoadedSource::Board(b)) => {
            check_same_kind(&r.board(0)?, b)?;
            anyhow::bail!("{} can't be compared with {}", r.label, b.label)
        }
        _ => anyhow::bail!(
            "cannot compare a PDF with Gerber input — load two schematic PDFs \
             or two board revisions"
        ),
    }
}

/// If etchy had to read one of two KiCad boards by itself, it reads the other one too.
#[cfg(not(target_arch = "wasm32"))]
fn with_one_reader(
    old: &LoadedBoard,
    new: &LoadedBoard,
) -> anyhow::Result<(LoadedBoard, LoadedBoard)> {
    let is_own = |b: &LoadedBoard| b.kicad.as_ref().map(|k| k.is_own);
    let again = |b: &LoadedBoard| -> anyhow::Result<LoadedBoard> {
        let Some(native) = &b.native else {
            return Ok(b.clone());
        };
        let bytes = std::fs::read(&native.file)?;
        // KiCad read it, so zones without copper are allowed or there are none.
        let mut board =
            board_from_kicad_file(b.label.clone(), &bytes, true, rules_beside(&native.file))?;
        board.native = Some(std::sync::Arc::new(NativeInfo {
            read_with: etchy_kicad::READER.into(),
            left_out: Vec::new(),
            folders: native.folders.clone(),
            fill: etchy_convert::FillCheck::default(),
            design: Default::default(),
            file: native.file.clone(),
        }));
        Ok(board)
    };
    Ok(match (is_own(old), is_own(new)) {
        (Some(true), Some(false)) => (old.clone(), again(new)?),
        (Some(false), Some(true)) => (again(old)?, new.clone()),
        _ => (old.clone(), new.clone()),
    })
}

/// Two boards have to be plotted by the same KiCad, or both be Gerbers that were
/// exported before. Otherwise they differ everywhere.
pub(crate) fn check_same_kind(old: &LoadedBoard, new: &LoadedBoard) -> anyhow::Result<()> {
    let is_kicad = |board: &LoadedBoard| {
        #[cfg(not(target_arch = "wasm32"))]
        if board.native.is_some() {
            return true;
        }
        board.kicad.is_some()
    };
    let (native, other) = match (is_kicad(old), is_kicad(new)) {
        (true, false) => (old, new),
        (false, true) => (new, old),
        _ => {
            #[cfg(not(target_arch = "wasm32"))]
            if let (Some(o), Some(n)) = (&old.native, &new.native) {
                if o.read_with != n.read_with {
                    anyhow::bail!(
                        "{} was read with {} and {} with {}; open both again to read them with \
                         the same one",
                        old.label,
                        o.read_with,
                        new.label,
                        n.read_with
                    );
                }
            }
            return Ok(());
        }
    };
    anyhow::bail!(
        "a KiCad board can only be compared with another KiCad board, but {} is one and {} is \
         not. Gerbers that were exported before differ from what etchy has KiCad plot",
        native.label,
        other.label
    )
}

/// Which revision a load targets: the old (A) or new (B) side. (Distinct from
/// `Side` above, which is the split-view Left/Right.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RevSide {
    Old,
    New,
}

/// A pack dropped on a full comparison. Native still has to read it; a web drop
/// arrives with its bytes, so it is already loaded.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type DroppedPack = SourceOrigin;

#[cfg(target_arch = "wasm32")]
pub(crate) type DroppedPack = LoadedSource;

/// The per-layer choices in the saved settings and the board they were made on
/// (#327), held until that board is opened.
#[derive(Clone)]
pub(crate) struct SavedView {
    pub(crate) board_key: String,
    pub(crate) visible_layers: Vec<usize>,
    pub(crate) base_overrides: Vec<(usize, [u8; 4])>,
}

/// Result of a web async file pick, delivered back to the UI thread over a
/// channel (the browser file dialog is async; native uses a blocking dialog).
#[cfg(target_arch = "wasm32")]
pub(crate) struct FilePick {
    pub(crate) side: RevSide,
    pub(crate) result: anyhow::Result<DroppedSources>,
}

/// The initial empty diff shown before any board is loaded (the opening window),
/// and the board-state blank underneath PDF mode (#63, both surfaces).
pub(crate) fn empty_diff() -> BoardDiff {
    BoardDiff {
        report: etchy_core::DiffReport::new(Vec::new(), Vec::new()),
        layers: Vec::new(),
    }
}

/// New-revision copper area (mm²) per layer, computed once at load — the
/// denominator for the sidebar's per-layer %-change (#114).
pub(crate) fn layer_new_areas(diff: &BoardDiff) -> Vec<f64> {
    diff.layers.iter().map(|l| l.new.area_mm2()).collect()
}

/// Build a `BoardDiff` from two loaded source boards, carrying the coordinate
/// mismatch warning if the formats disagree (same as the CLI startup path).
fn add_load_warnings(d: &mut BoardDiff, old: &LoadedBoard, new: &LoadedBoard) {
    // Load notices first, old then new, prefixed like the CLI does (#449).
    let loaded = etchy_core::warnings_of_both(&old.warnings, &new.warnings);
    d.report.warnings.splice(0..0, loaded);
    if let (Some(o), Some(n)) = (old.fmt.as_ref(), new.fmt.as_ref()) {
        if let Some(w) = etchy_core::coordinate_mismatch_warning(o, n) {
            d.report.warnings.push(w);
        }
    }
}

pub(crate) fn diff_from_sources(old: &LoadedBoard, new: &LoadedBoard) -> anyhow::Result<BoardDiff> {
    #[cfg(not(target_arch = "wasm32"))]
    let (old, new) = &with_matching_drills(old, new)?;
    let own = [old, new].map(|side| side.kicad.as_deref().filter(|k| k.is_own));
    let mut d = if let [Some(_), Some(_)] = own {
        let (mut a, mut b) = (old.board.clone(), new.board.clone());
        etchy_kicad::match_layers(&mut a, &mut b);
        etchy_core::compare_detailed(&a, &b)?
    } else {
        etchy_core::compare_detailed(&old.board, &new.board)?
    };
    add_load_warnings(&mut d, old, new);
    if let [Some(o), Some(n)] = own {
        let notes = own_reader_notes(o, n);
        d.report.warnings.splice(0..0, notes);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let (Some(o), Some(n), [None, None]) = (&old.native, &new.native, own) {
        // What can hide a change comes first.
        let (mut first, unchecked) = etchy_convert::fill_warnings(&o.fill, &n.fill);
        first.extend(unchecked);
        first.push(etchy_convert::how_read(
            &o.read_with,
            &o.left_out,
            &n.left_out,
        ));
        first.extend(etchy_convert::compare_designs(&o.design, &n.design));
        d.report.warnings.splice(0..0, first);
    }
    for warning in &mut d.report.warnings {
        *warning = etchy_circuit::clean(warning);
    }
    Ok(d)
}

/// What there is to know about boards that etchy read by itself.
fn own_reader_notes(old: &KicadBoard, new: &KicadBoard) -> Vec<String> {
    let list = |layers: &[String]| match layers {
        [] => "none".to_string(),
        layers => layers.join(", "),
    };
    let (old_out, new_out) = (&old.left_out, &new.left_out);
    let left_out = match old_out == new_out {
        true => list(old_out),
        false => format!("old {}; new {}", list(old_out), list(new_out)),
    };
    let mut notes = Vec::new();
    if old.has_fills || new.has_fills {
        notes.push(etchy_kicad::FILL_NOT_CHECKED.into());
    }
    let rules = |of: &KicadBoard| match &of.rules {
        Rules::Known(text) => Some(text.clone()),
        Rules::NotGiven => None,
    };
    // Those that nobody has seen are no difference.
    let (o, n) = (rules(old), rules(new));
    let (o, n) = (o.clone().or(n.clone()).flatten(), n.or(o).flatten());
    notes.extend(etchy_kicad::rules_warning(o.as_deref(), n.as_deref()));
    notes.push(format!(
        "Read with {}. Layers left out: {left_out}.",
        etchy_kicad::READER
    ));
    notes
}

/// The design rules in the file beside a board.
#[cfg(not(target_arch = "wasm32"))]
fn rules_beside(board: &std::path::Path) -> Rules {
    let rules = std::fs::read(board.with_extension("kicad_dru")).ok();
    Rules::Known(rules.map(|text| String::from_utf8_lossy(&text).into_owned()))
}

/// Two KiCad boards with the same drill files, some of them empty, so that holes are only
/// compared with holes through the same layers.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_matching_drills(
    old: &LoadedBoard,
    new: &LoadedBoard,
) -> anyhow::Result<(LoadedBoard, LoadedBoard)> {
    let (mut old, mut new) = (old.clone(), new.clone());
    if old.native.is_some() && new.native.is_some() {
        let names = |b: &LoadedBoard| -> Vec<String> {
            b.board.layers.iter().map(|l| l.label.clone()).collect()
        };
        let (of_old, of_new) = (names(&old), names(&new));
        for (side, own, others) in [(&mut old, &of_old, &of_new), (&mut new, &of_new, &of_old)] {
            let files = etchy_convert::missing_drills(own, others);
            side.board
                .layers
                .extend(etchy_core::board_from_bytes(files)?.0.layers);
        }
    }
    Ok((old, new))
}

/// The single-set view of one loaded source (#466): every layer unchanged,
/// nothing added or removed, with the set's load notices in the report so the
/// warning banner surfaces them exactly as it does for either side of a diff.
/// A schematic PDF has no single view; it fails loud and asks for a pair.
pub(crate) fn single_from_source(src: &LoadedSource) -> anyhow::Result<BoardDiff> {
    match src {
        LoadedSource::Board(b) => {
            let mut d = etchy_core::view_single(&b.board)?;
            d.report.warnings.splice(0..0, b.warnings.iter().cloned());
            if let Some(own) = b.kicad.as_ref().filter(|k| k.is_own) {
                let notes = own_reader_notes(own, own);
                d.report.warnings.splice(0..0, notes);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(native) = b
                .native
                .as_ref()
                .filter(|_| b.kicad.as_ref().is_none_or(|k| !k.is_own))
            {
                let left_out = &native.left_out;
                let line = etchy_convert::how_read(&native.read_with, left_out, left_out);
                let (stale, unchecked) = etchy_convert::fill_warnings(&native.fill, &native.fill);
                let first = stale.into_iter().chain(unchecked).chain([line]);
                d.report.warnings.splice(0..0, first);
            }
            Ok(d)
        }
        #[cfg(not(target_arch = "wasm32"))]
        LoadedSource::Schematic(s) => anyhow::bail!(
            "{} is a schematic; a schematic can only be compared, so open two of them",
            s.label
        ),
        #[cfg(not(target_arch = "wasm32"))]
        LoadedSource::Release(r) => {
            // Which one is asked before this.
            let first = r.zip.sets.iter().position(|s| s.board.is_ok());
            single_from_source(&LoadedSource::Board(r.board(first.unwrap_or(0))?))
        }
        LoadedSource::Pdf(p) => anyhow::bail!(
            "{} is a schematic PDF; a PDF can only be compared, so open two of them",
            p.label
        ),
    }
}

/// What the command line asks the native viewer to open (#466).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CliArgs {
    /// No arguments: the opening window.
    Picker,
    /// One Gerber directory or `.zip`, shown on its own.
    Single(String),
    /// Two revisions, diffed.
    Pair(String, String),
    /// Anything else: print [`CLI_USAGE`] and exit 2.
    Usage,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) const CLI_USAGE: &str = "usage: etchy-gui [<dir|zip> | <old> <new>]\n\
       <old> and <new> are Gerber folders, .zip packs, PDFs, KiCad boards or
       schematics, or Altium projects (.PrjPcb)";

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn parse_cli_args(args: &[String]) -> CliArgs {
    match args {
        [] => CliArgs::Picker,
        [one] if one.starts_with('-') => CliArgs::Usage,
        [one] => CliArgs::Single(one.clone()),
        [old, new] => CliArgs::Pair(old.clone(), new.clone()),
        _ => CliArgs::Usage,
    }
}

/// the native (dir args / drops) and web (demo) surfaces so both present the same
/// old->new text. A bare basename is often generic — "old"/"new"/"a" or a plain
/// version like "v0.0.1" — and carries no board identity; when it is, prefix the
/// parent directory name (".../Mad_RP2040/old" -> "Mad_RP2040 old",
/// "Mad_RP2040/v0.0.0" -> "Mad_RP2040 v0.0.0"). Otherwise the basename stands.
/// A `.zip` fab pack drops its extension first, so "boards/RevB.zip" reads
/// "RevB" on every surface (#329).
pub(crate) fn derive_label(path: &std::path::Path) -> String {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let base = strip_zip_ext(base.trim());
    if base.is_empty() {
        return "?".to_string();
    }
    if is_generic_rev_name(base) {
        if let Some(parent) = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy())
        {
            let parent = parent.trim();
            if !parent.is_empty() && !is_generic_rev_name(parent) {
                return format!("{parent} {base}");
            }
        }
    }
    base.to_string()
}

/// A name without a trailing `.zip` (any case). A bare ".zip" is left alone
/// rather than becoming an empty label.
pub(crate) fn strip_zip_ext(name: &str) -> &str {
    let cut = name.len().saturating_sub(4);
    match (name.get(..cut), name.get(cut..)) {
        (Some(stem), Some(ext)) if !stem.trim().is_empty() && ext.eq_ignore_ascii_case(".zip") => {
            stem.trim_end()
        }
        _ => name,
    }
}

/// Label for loose layer files, which have no folder or zip name to go on
/// (#329): the filename prefix they all share ("Mad_RP2040-F_Cu.gtl" +
/// "Mad_RP2040-B_Cu.gbl" -> "Mad_RP2040"), else the first stem in name order.
/// Two different packs dropped or picked as loose files get different labels.
pub(crate) fn loose_files_label<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut stems: Vec<&str> = names
        .into_iter()
        .map(|n| {
            let n = n.trim();
            match n.rsplit_once('.') {
                Some((stem, _)) if !stem.trim().is_empty() => stem.trim(),
                _ => n,
            }
        })
        .collect();
    stems.sort_unstable();
    let Some(&first) = stems.first() else {
        return "?".to_string();
    };
    let mut prefix = first;
    for s in &stems[1..] {
        let common: usize = prefix
            .chars()
            .zip(s.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        prefix = &prefix[..common];
    }
    let prefix = prefix.trim_end_matches(['-', '_', '.', ' ']);
    if prefix.chars().count() >= 2 {
        prefix.to_string()
    } else if first.is_empty() {
        "?".to_string()
    } else {
        first.to_string()
    }
}

/// Whether a directory-name segment is a generic revision marker that carries no
/// board identity on its own — a bare rev word or a plain version string — so the
/// label derivation knows to borrow the parent directory name instead (#177).
pub(crate) fn is_generic_rev_name(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    matches!(
        n.as_str(),
        "old" | "new" | "a" | "b" | "before" | "after" | "prev" | "previous" | "current" | "curr"
    ) || is_version_like(&n)
}

/// A plain version string like "v1", "v0.0.1", "1.0", "2" — an optional leading
/// 'v' then only digits and dots. Such a name names a revision, not the board.
pub(crate) fn is_version_like(name: &str) -> bool {
    let s = name.strip_prefix('v').unwrap_or(name);
    !s.is_empty()
        && s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Basename of a filename string (handles `/` and `\`). Used by the web loaders
/// (native uses `path_label`) and the shared in-memory classifier below.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn basename(name: &str) -> String {
    name.rsplit(['/', '\\']).next().unwrap_or(name).to_string()
}

/// Classify a set of in-memory `(filename, bytes)` files into loaded sources
/// (#63, #325): a single schematic PDF (by `.pdf` name or `%PDF` magic) → PDF
/// mode; one `.zip` → the fab-pack loader; exactly two `.zip`s and nothing else →
/// a pair, old = first by name; anything else → loose Gerber layers. A PDF mixed
/// with other files, more than two zips, or a zip beside loose layers is a loud
/// error — never a guess about which pack the user meant. Labels come from the
/// file names, the same way on every surface (#329): a PDF or zip by
/// [`derive_label`], loose layers by [`loose_files_label`]. Shared by the web
/// drop and web file-pick paths and native loose-file drops; pure over bytes,
/// so it's unit-tested on native too.
pub(crate) fn files_to_sources(files: Vec<(String, Vec<u8>)>) -> anyhow::Result<DroppedSources> {
    // Beside Gerbers a board is only one more file of the folder.
    if matches!(files.len(), 1 | 2) && files.iter().all(|(name, _)| is_board_name(name)) {
        let mut files = files;
        files.sort_by(|a, b| opening::revision_cmp(&a.0, &b.0));
        let read = |(name, bytes): &(String, Vec<u8>)| -> anyhow::Result<LoadedSource> {
            let label = derive_label(std::path::Path::new(name));
            let board = board_from_kicad_file(label, bytes, false, Rules::NotGiven);
            Ok(LoadedSource::Board(
                board.map_err(|e| anyhow::anyhow!("{name}: {e}"))?,
            ))
        };
        return Ok(match &files[..] {
            [old, new] => DroppedSources::Pair {
                old: read(old)?,
                new: read(new)?,
            },
            _ => DroppedSources::One(read(&files[0])?),
        });
    }
    let schematic = |name: &str| {
        let name = name.to_ascii_lowercase();
        let ends = |endings: [&str; 2]| endings.iter().any(|e| name.ends_with(e));
        if ends([".kicad_sch", ".kicad_pro"]) {
            Some("a KiCad schematic, which needs KiCad to read it")
        } else if ends([".prjpcb", ".schdoc"]) {
            Some("an Altium design, which needs altium_monkey to read it")
        } else {
            None
        }
    };
    let found = files.iter().find_map(|(n, _)| Some((n, schematic(n)?)));
    if let Some((name, what)) = found {
        if cfg!(target_arch = "wasm32") {
            anyhow::bail!("{name} is {what}; use the desktop viewer or the command line");
        }
        anyhow::bail!(
            "{name} was dropped with other files; drop one schematic for each side, \
             and etchy finds its sub-sheets"
        );
    }
    let name_label = |name: &str| derive_label(std::path::Path::new(name));
    let pdf_count = files
        .iter()
        .filter(|(name, bytes)| {
            name.to_ascii_lowercase().ends_with(".pdf") || pdfview::looks_like_pdf(bytes)
        })
        .count();
    if pdf_count > 0 {
        if files.len() > 1 {
            anyhow::bail!(
                "load one schematic PDF per side — a PDF cannot mix with other layer files"
            );
        }
        let (name, bytes) = files.into_iter().next().expect("len checked above");
        if !pdfview::looks_like_pdf(&bytes) {
            anyhow::bail!("{name} has a .pdf name but no PDF content (%PDF magic missing)");
        }
        return Ok(DroppedSources::One(LoadedSource::Pdf(LoadedPdf {
            label: name_label(&name),
            bytes,
        })));
    }
    let mut byte_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut zips: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, bytes) in files {
        if name.to_ascii_lowercase().ends_with(".zip") {
            zips.push((name, bytes));
        } else {
            byte_files.push((name, bytes));
        }
    }
    let board_source = |(board, fmt, warnings), label: String| {
        LoadedSource::Board(LoadedBoard {
            kicad: None,
            label,
            board,
            fmt,
            warnings,
            #[cfg(not(target_arch = "wasm32"))]
            native: None,
        })
    };
    if let (Some((board, _)), false) = (
        byte_files.iter().find(|(n, _)| is_board_name(n)),
        zips.is_empty(),
    ) {
        anyhow::bail!("{board} is a KiCad board, which can't be compared with Gerbers");
    }
    match (zips.len(), byte_files.is_empty()) {
        (0, _) => {
            let label = loose_files_label(byte_files.iter().map(|(n, _)| n.as_str()));
            let first = byte_files.first().map_or("this", |(n, _)| n).to_owned();
            let names: Vec<String> = byte_files.iter().map(|(n, _)| n.clone()).collect();
            let has_gerbers = (byte_files.iter()).any(|(_, b)| etchy_core::looks_like_gerber(b));
            let note = etchy_kicad::boards_note(&names);
            if note.is_some() && !has_gerbers {
                anyhow::bail!("drop one KiCad board for each side, without other files");
            }
            let mut loaded = loader::board_from_bytes(byte_files)?;
            // Compared with a board, nothing would look as if all of it was new or gone.
            if loaded.0.layers.is_empty() {
                anyhow::bail!("{first} is nothing that etchy can compare; {CAN_COMPARE}");
            }
            loaded.2.extend(note);
            Ok(DroppedSources::One(board_source(loaded, label)))
        }
        (1, true) => {
            let (name, bytes) = zips.pop().expect("len checked above");
            let board = board_from_zip(name_label(&name), bytes, false)?;
            Ok(DroppedSources::One(LoadedSource::Board(board)))
        }
        (2, true) => {
            // Two packs at once fill both sides (#325); name order decides
            // which is old so the same drop always lands the same way.
            zips.sort_by(|a, b| opening::revision_cmp(&a.0, &b.0));
            let (new_name, new_bytes) = zips.pop().expect("len checked above");
            let (old_name, old_bytes) = zips.pop().expect("len checked above");
            let read = |name: &str, bytes| {
                let board = board_from_zip(name_label(name), bytes, false);
                board.map_err(|e| anyhow::anyhow!("{name}: {e}"))
            };
            Ok(DroppedSources::Pair {
                old: LoadedSource::Board(read(&old_name, old_bytes)?),
                new: LoadedSource::Board(read(&new_name, new_bytes)?),
            })
        }
        (n, true) => anyhow::bail!("{n} zip files dropped together — {DROP_SHAPE_HINT}"),
        (_, false) => anyhow::bail!(
            "a zip was dropped beside {} loose layer file(s) — {DROP_SHAPE_HINT}",
            byte_files.len()
        ),
    }
}

const CAN_COMPARE: &str = "drop KiCad boards (.kicad_pcb), Gerber and drill files, a zip of \
                           them, or schematic PDFs";

pub(crate) fn is_board_name(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".kicad_pcb")
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn path_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "?".to_string())
}

/// Native: is this path a schematic PDF? Both signals must agree — `.pdf`
/// extension AND the `%PDF` magic — so a stray directory named `x.pdf` or a
/// mislabelled Gerber never silently reroutes into the pixel-diff path (#63;
/// same rule as the CLI's `is_pdf_input`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_pdf_input(path: &std::path::Path) -> bool {
    let ext_is_pdf = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !ext_is_pdf || !path.is_file() {
        return false;
    }
    let mut magic = [0u8; 4];
    match std::fs::File::open(path) {
        Ok(mut f) => {
            use std::io::Read;
            f.read_exact(&mut magic).is_ok() && &magic == b"%PDF"
        }
        Err(_) => false,
    }
}

/// Native: read one schematic PDF, enforcing the shared per-file byte cap before
/// it hits RAM (#63; same guard as the layer loaders).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_pdf_bytes(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    use anyhow::Context as _;
    let len = path
        .metadata()
        .with_context(|| format!("reading metadata for {}", path.display()))?
        .len();
    if len > loader::MAX_LAYER_FILE_BYTES {
        anyhow::bail!(
            "{} is {len} bytes, over the {}-byte per-file limit",
            path.display(),
            loader::MAX_LAYER_FILE_BYTES
        );
    }
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// A field in the settings for the path of a program, with Browse and Clear.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn program_field(ui: &mut egui::Ui, path: &mut String, hint: &str, title: &str) {
    ui.add(
        egui::TextEdit::singleline(path)
            .hint_text("found automatically")
            .desired_width(f32::INFINITY),
    )
    .on_hover_text(hint);
    ui.horizontal(|ui| {
        if ui.button("Browse...").clicked() {
            if let Some(file) = rfd::FileDialog::new().set_title(title).pick_file() {
                *path = file.display().to_string();
            }
        }
        if !path.is_empty() && ui.button("Clear").clicked() {
            path.clear();
        }
    });
}

/// How to read a side that needs KiCad or altium_monkey.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
pub(crate) struct ReadHow {
    /// `explicit` is the program for KiCad.
    pub(crate) find: etchy_convert::FindOptions,
    /// The Python for Altium that the user chose in the settings.
    pub(crate) altium_python: Option<std::path::PathBuf>,
    /// Designs that other jobs are reading for the same comparison. A program in one
    /// of their folders is refused too.
    pub(crate) other_designs: Vec<std::path::PathBuf>,
    /// Read boards although a zone has no saved copper.
    pub(crate) allow_unfilled_zones: bool,
    /// Set when the load is cancelled, which stops the program.
    pub(crate) cancel: etchy_convert::Cancel,
}

/// Whether a path is a KiCad board. A folder with such a name is a folder.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_board(path: &std::path::Path) -> bool {
    etchy_convert::is_board(path) && !path.is_dir()
}

/// Whether KiCad is needed to read a path.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_design(path: &std::path::Path) -> bool {
    etchy_convert::is_schematic(path) || is_board(path)
}

/// The folders of a design, after reading all of it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn design_folders(path: &std::path::Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    Ok(match is_board(path) {
        true => etchy_convert::board_folders(path)?,
        false => etchy_convert::design_folders(path)?,
    })
}

/// The name shown for a path: its folder and file for a KiCad design, since both
/// revisions usually have the same file name; [`derive_label`] for the rest.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn input_label(path: &std::path::Path) -> String {
    if !is_design(path) {
        return derive_label(path);
    }
    let full = std::path::absolute(path).unwrap_or_else(|_| path.into());
    match full.parent().and_then(|p| p.file_name()) {
        Some(folder) => format!("{}/{}", folder.to_string_lossy(), path_label(&full)),
        None => path_label(&full),
    }
}

/// The oldest KiCad that etchy can have boards plotted by.
#[cfg(not(target_arch = "wasm32"))]
const OLDEST_KICAD: u8 = 9;

#[cfg(not(target_arch = "wasm32"))]
fn own_reader(
    path: &std::path::Path,
    label: String,
    how: &ReadHow,
    why: &str,
) -> anyhow::Result<LoadedSource> {
    use etchy_convert::ConvertError::UnfilledZones;
    let bytes = std::fs::read(path)?;
    match board_from_kicad_file(label, &bytes, how.allow_unfilled_zones, rules_beside(path)) {
        Ok(mut board) => {
            board.native = Some(std::sync::Arc::new(NativeInfo {
                read_with: etchy_kicad::READER.into(),
                left_out: Vec::new(),
                folders: etchy_convert::board_folders(path)?,
                fill: etchy_convert::FillCheck::default(),
                design: Default::default(),
                file: path.into(),
            }));
            board
                .warnings
                .insert(0, format!("KiCad was not used: {why}"));
            Ok(LoadedSource::Board(board))
        }
        // With this one the viewer offers to go on.
        Err(e @ etchy_kicad::LoadError::Unfilled(_)) => Err(UnfilledZones(e.to_string()).into()),
        Err(e) => Err(e.into()),
    }
}

/// Native: load one revision from a filesystem path — a schematic `.pdf` (#63),
/// or a Gerber directory / `.zip` fab pack. Shared by the CLI-args seed and the
/// Open file dialog so both route PDFs identically.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_source_any(
    path: &std::path::Path,
    label: String,
    how: &ReadHow,
) -> anyhow::Result<LoadedSource> {
    if etchy_convert::is_schematic(path) {
        let mut find = how.find.clone();
        if etchy_convert::is_altium(path) {
            find.explicit.clone_from(&how.altium_python);
        }
        let tool = etchy_convert::find_tool(path, &find)?;
        let schematic = etchy_convert::load_design(path, &tool, &find.forbidden, &how.cancel)?;
        return Ok(LoadedSource::Schematic(LoadedSchematic {
            label,
            schematic: std::sync::Arc::new(schematic),
        }));
    }
    if is_board(path) {
        // One that was chosen has to work.
        let is_chosen =
            how.find.explicit.is_some() || std::env::var_os("ETCHY_KICAD_CLI").is_some();
        let kicad = match etchy_convert::find_kicad(&how.find) {
            Err(e) if is_chosen || how.cancel.is_cancelled() => return Err(e.into()),
            Err(e) => return own_reader(path, label, how, &e.to_string()),
            Ok(kicad) => kicad,
        };
        let has = kicad
            .version
            .split('.')
            .next()
            .and_then(|v| v.parse::<u8>().ok());
        // An older one can't open the board.
        let needs = std::fs::read(path)
            .ok()
            .and_then(|bytes| etchy_kicad::parse(&bytes).ok())
            .and_then(|board| etchy_kicad::version_profile(&board).ok())
            .map_or(OLDEST_KICAD, |v| v.producer_major.max(OLDEST_KICAD));
        if !is_chosen && has.is_some_and(|has| has < needs) {
            let why = format!(
                "version {} is too old, KiCad {needs} is needed",
                kicad.version
            );
            return own_reader(path, label, how, &why);
        }
        let options = etchy_convert::BoardOptions {
            forbidden: how.find.forbidden.clone(),
            allow_unfilled_zones: how.allow_unfilled_zones,
        };
        let plotted = etchy_convert::load_board(path, &kicad, &options, &how.cancel)?;
        let (board, fmt, more) = etchy_core::board_from_bytes(plotted.files)?;
        let warnings = plotted.warnings.into_iter().chain(more).collect();
        let objects = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| etchy_kicad::parse(&bytes).map_err(|e| e.to_string()))
            .and_then(|board| etchy_kicad::objects(&board).map_err(|e| e.to_string()));
        return Ok(LoadedSource::Board(LoadedBoard {
            kicad: Some(std::sync::Arc::new(KicadBoard {
                objects,
                is_own: false,
                has_fills: false,
                rules: Rules::NotGiven,
                left_out: Vec::new(),
            })),
            label,
            board,
            fmt,
            warnings,
            native: Some(std::sync::Arc::new(NativeInfo {
                read_with: plotted.read_with,
                left_out: plotted.left_out,
                folders: plotted.folders,
                fill: plotted.fill,
                design: plotted.design,
                file: path.into(),
            })),
        }));
    }
    if let Some(why) = etchy_convert::not_supported_yet(path).filter(|_| !path.is_dir()) {
        anyhow::bail!(why);
    }
    if is_pdf_input(path) {
        let bytes = read_pdf_bytes(path)?;
        return Ok(LoadedSource::Pdf(LoadedPdf { label, bytes }));
    }
    if path.is_file()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        // A zipped KiCad project has no files that KiCad could plot, so etchy reads the board.
        let bytes = loader::read_zip_file(path)?;
        if let Some(own) = loader::board_in_zip(&bytes)? {
            let allowed = how.allow_unfilled_zones;
            return match board_from_kicad_file(label, &own.bytes, allowed, Rules::Known(own.rules))
            {
                Ok(board) => Ok(LoadedSource::Board(board)),
                Err(e @ etchy_kicad::LoadError::Unfilled(_)) => {
                    Err(etchy_convert::ConvertError::UnfilledZones(e.to_string()).into())
                }
                Err(e) => Err(e.into()),
            };
        }
        let zip = std::sync::Arc::new(loader::read_release(path)?);
        if zip.sets.iter().all(|s| s.board.is_err()) {
            let error = zip.sets.iter().find_map(|s| s.board.as_ref().err());
            anyhow::bail!(
                "{}",
                error.map_or("there are no Gerbers in it", String::as_str)
            );
        }
        return Ok(LoadedSource::Release(LoadedRelease { label, zip }));
    }
    let (board, fmt, warnings) = loader::load_source(path)?;
    if board.layers.is_empty() {
        anyhow::bail!("{} has nothing that etchy can compare", path.display());
    }
    Ok(LoadedSource::Board(LoadedBoard {
        kicad: None,
        label,
        board,
        fmt,
        warnings,
        native: None,
    }))
}

/// Native: is this path a whole fab pack — a Gerber folder or a `.zip`?
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_fab_pack(p: &std::path::Path) -> bool {
    p.is_dir()
        || p.extension()
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false)
}

/// Native: turn dropped paths into loaded sources. A single dropped folder,
/// `.zip`, or schematic `.pdf` (#63) loads directly; exactly two folders or
/// `.zip`s fill both sides, old = first by name (#325); any other multi-path
/// drop is read as individual layers (a PDF or a fab pack among them is a loud
/// error via `files_to_sources` — one PDF per side, one pack per side).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_dropped_paths(
    paths: &[std::path::PathBuf],
    how: &ReadHow,
) -> anyhow::Result<DroppedSources> {
    use anyhow::Context as _;
    match drop_shape(paths) {
        DropShape::Single(p) => {
            return load_source_any(p, input_label(p), how).map(DroppedSources::One)
        }
        DropShape::Pair(o, n) => {
            let old = load_source_any(o, input_label(o), how)?;
            let new = load_source_any(n, input_label(n), how)?;
            return Ok(DroppedSources::Pair { old, new });
        }
        DropShape::Loose => {}
    }
    if paths.iter().any(|p| p.is_dir()) {
        anyhow::bail!("a folder was dropped beside other files — {DROP_SHAPE_HINT}");
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(paths.len());
    let mut total: u64 = 0;
    for p in paths {
        // Check the size from metadata BEFORE reading, so an oversized drop is
        // rejected without ever buffering it into RAM (#247; same pre-read guard
        // as `read_pdf_bytes` and the folder loader) — per file, and in
        // aggregate across the drop (#326).
        let len = p
            .metadata()
            .with_context(|| format!("reading metadata for {}", p.display()))?
            .len();
        if len > loader::MAX_LAYER_FILE_BYTES {
            anyhow::bail!(
                "{} is {len} bytes, over the {}-byte per-file limit",
                p.display(),
                loader::MAX_LAYER_FILE_BYTES
            );
        }
        total += len;
        loader::check_total(total, loader::MAX_TOTAL_BYTES, &path_label(p))?;
        let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
        files.push((path_label(p), bytes));
    }
    files_to_sources(files)
}

/// How a native drop is read (#325): one folder, `.zip` or `.pdf` on its own;
/// two folders or `.zip`s as old and new, ordered by name; anything else as
/// loose layer files. Shared by the loader and the reload origins (#423) so
/// the two can never disagree about what a drop was.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum DropShape<'a> {
    Single(&'a std::path::PathBuf),
    Pair(&'a std::path::PathBuf, &'a std::path::PathBuf),
    Loose,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn drop_shape(paths: &[std::path::PathBuf]) -> DropShape<'_> {
    if paths.len() == 1 {
        let p = &paths[0];
        let design = is_design(p) || etchy_convert::not_supported_yet(p).is_some();
        if design || is_fab_pack(p) || is_pdf_input(p) {
            return DropShape::Single(p);
        }
    }
    let two_of =
        |kind: fn(&std::path::Path) -> bool| paths.len() == 2 && paths.iter().all(|p| kind(p));
    if two_of(etchy_convert::is_schematic) || two_of(is_board) {
        let [a, b] = [&paths[0], &paths[1]];
        // A project file and its own schematic are one side. Altium needs the project.
        if a.with_extension("") == b.with_extension("") {
            let is_project = |p: &std::path::Path| {
                let ext = p.extension();
                ext.is_some_and(|e| e.eq_ignore_ascii_case("PrjPcb"))
            };
            return DropShape::Single(if is_project(b) { b } else { a });
        }
        // Compared with their folders, because the files often share a name.
        let order = opening::revision_cmp(&input_label(a), &input_label(b));
        return match order.then_with(|| a.cmp(b)) {
            std::cmp::Ordering::Greater => DropShape::Pair(b, a),
            _ => DropShape::Pair(a, b),
        };
    }
    if paths.len() == 2 && paths.iter().all(|p| is_fab_pack(p)) {
        // Order by file name (#325); label the same way Open does (#329).
        let mut pair: Vec<(String, &std::path::PathBuf)> =
            paths.iter().map(|p| (path_label(p), p)).collect();
        pair.sort_by(|a, b| opening::revision_cmp(&a.0, &b.0).then_with(|| a.1.cmp(b.1)));
        return DropShape::Pair(pair[0].1, pair[1].1);
    }
    DropShape::Loose
}

/// Where one side was loaded from on disk (#423), kept so a change there can
/// be re-read through the same loader.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceOrigin {
    /// A folder, `.zip` fab pack, schematic `.pdf`, KiCad board or schematic, or Altium
    /// project.
    Path(std::path::PathBuf),
    /// Loose layer files dropped together as one set.
    Files(Vec<std::path::PathBuf>),
}

#[cfg(not(target_arch = "wasm32"))]
impl SourceOrigin {
    /// The name shown for it before it is loaded.
    pub(crate) fn label(&self) -> String {
        match self {
            SourceOrigin::Path(p) => input_label(p),
            SourceOrigin::Files(ps) => {
                let names: Vec<String> = ps.iter().map(|p| path_label(p)).collect();
                loose_files_label(names.iter().map(String::as_str))
            }
        }
    }

    /// The paths to watch for this side.
    pub(crate) fn roots(&self) -> Vec<std::path::PathBuf> {
        match self {
            SourceOrigin::Path(p) => vec![p.clone()],
            SourceOrigin::Files(ps) => ps.clone(),
        }
    }

    /// The files to be read, as far as is known before reading them. For a
    /// schematic that is every sheet, and for a board the settings beside it, also
    /// those that are not there yet.
    pub(crate) fn files(&self) -> Vec<std::path::PathBuf> {
        match self {
            SourceOrigin::Path(p) if etchy_convert::is_schematic(p) => {
                etchy_convert::design_files(p).unwrap_or_else(|_| self.roots())
            }
            SourceOrigin::Path(p) if is_board(p) => etchy_convert::board_and_settings(p),
            _ => self.roots(),
        }
    }

    /// Read this side again, the same way it was first loaded.
    pub(crate) fn reload(&self, how: &ReadHow) -> anyhow::Result<LoadedSource> {
        match self {
            SourceOrigin::Path(p) => load_source_any(p, input_label(p), how),
            SourceOrigin::Files(ps) => match load_dropped_paths(ps, how)? {
                DroppedSources::One(src) => Ok(src),
                DroppedSources::Pair { .. } => {
                    anyhow::bail!("the reloaded files now read as two revisions, not one")
                }
            },
        }
    }
}

/// The origins a native drop resolved to (#423), mirroring [`DroppedSources`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum DroppedOrigins {
    One(SourceOrigin),
    Pair {
        old: SourceOrigin,
        new: SourceOrigin,
    },
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn drop_origins(paths: &[std::path::PathBuf]) -> DroppedOrigins {
    match drop_shape(paths) {
        DropShape::Single(p) => DroppedOrigins::One(SourceOrigin::Path(p.clone())),
        DropShape::Pair(o, n) => DroppedOrigins::Pair {
            old: SourceOrigin::Path(o.clone()),
            new: SourceOrigin::Path(n.clone()),
        },
        DropShape::Loose => DroppedOrigins::One(SourceOrigin::Files(paths.to_vec())),
    }
}
