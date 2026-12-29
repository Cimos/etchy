//! Loading in the background (#389), native only.
//!
//! A [`Request`] says what to read and whether to compare it. [`run`] does all of
//! it on its own thread and touches no app state. The app takes the result on
//! the UI thread ([`ViewApp::finish`]) and only then stores anything, so a load
//! that fails or is cancelled leaves the sources and the view as they were
//! (#330).

use std::sync::mpsc::{Receiver, TryRecvError};

use anyhow::Context as _;

use super::*;

/// What a job is to do.
pub(crate) struct Request {
    /// The sides to read. A side left out keeps what it has.
    pub old: Option<SourceOrigin>,
    pub new: Option<SourceOrigin>,
    /// Put the result on screen; without it the sides are only held.
    pub show: Option<Show>,
    /// How to run KiCad, for a KiCad design.
    pub how: ReadHow,
    /// The files changed on disk (#423): keep the user's place, and say so.
    pub reload: bool,
    /// Sides that were read before, while the user was asked which Gerbers to compare.
    pub held: Held,
}

/// The old and the new side, read but not yet stored.
type Held = (Option<Fetched>, Option<Fetched>);

/// What a request that ends in a comparison needs from the app.
pub(crate) struct Show {
    /// The loaded sources for the sides that are not being read.
    pub keep_old: Option<LoadedSource>,
    pub keep_new: Option<LoadedSource>,
    pub pdf_dpi: f32,
    /// The app's own sides are to be swapped along with the result.
    pub swap: bool,
    /// The Gerbers to compare, if the user chose them.
    pub pick: Option<releaseview::Pick>,
}

/// One side read from disk, with the state of its files just before the read:
/// a change after that must still trigger a reload (#423).
pub(crate) struct Fetched {
    src: LoadedSource,
    origin: SourceOrigin,
    baseline: watch::Snapshot,
}

/// What a request that ends in a comparison puts on screen.
enum Shown {
    Diff(ComputedDiff),
    /// One set on its own (#466).
    Single(BoardDiff),
    /// The user has to say first which Gerbers.
    Ask(Box<releaseview::ReleaseView>),
}

/// Everything a finished job hands back.
pub(crate) struct Done {
    old: Option<Fetched>,
    new: Option<Fetched>,
    shown: Option<Shown>,
    swap: bool,
    reload: bool,
    siblings: Option<(RevSide, Vec<std::path::PathBuf>)>,
    /// The set that was chosen to be viewed alone.
    pick: Option<releaseview::Pick>,
}

/// The sides that are read, and whether they are then compared.
#[derive(Clone)]
struct Sides {
    old: Option<SourceOrigin>,
    new: Option<SourceOrigin>,
    show: bool,
}

/// A load that stopped at a zone without copper, offered again under its error.
pub(crate) struct OpenAnyway {
    sides: Sides,
    error: String,
}

/// A job on its thread.
pub(crate) struct Job {
    old: bool,
    new: bool,
    /// It ends in a comparison on screen, so nothing else may load beside it.
    pub show: bool,
    /// What it is doing, for the progress line.
    pub text: String,
    started: std::time::Instant,
    rx: Receiver<anyhow::Result<Done>>,
    /// The KiCad designs it reads.
    designs: Vec<std::path::PathBuf>,
    /// What it reads, to do it again.
    sides: Sides,
    cancel: etchy_convert::Cancel,
}

/// A job is dropped when it is cancelled or replaced, and then KiCad has to stop
/// too. After it has finished this does nothing.
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Job {
    /// Whether this job is filling `side`.
    pub fn covers(&self, side: RevSide) -> bool {
        match side {
            RevSide::Old => self.old,
            RevSide::New => self.new,
        }
    }
}

/// How long a load runs in the viewer before its progress shows, so a quick
/// one doesn't flash a box on screen.
const PROGRESS_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// Read one side.
fn fetch(origin: SourceOrigin, side: RevSide, how: &ReadHow) -> anyhow::Result<Fetched> {
    let files = origin.files();
    let mut baseline = watch::take(&files);
    let src = origin
        .reload(how)
        .with_context(|| format!("loading the {} revision", side.word()))?;
    // The sheets are read again for the load, so a sheet added just then is not
    // in the first list.
    if let LoadedSource::Schematic(s) = &src {
        if s.schematic.files != files {
            baseline = watch::take(&s.schematic.files);
        }
    }
    Ok(Fetched {
        src,
        origin,
        baseline,
    })
}

/// The path of a KiCad design, if that is what `origin` is.
fn design_path(origin: &SourceOrigin) -> Option<&std::path::Path> {
    match origin {
        SourceOrigin::Path(p) if is_design(p) => Some(p),
        _ => None,
    }
}

/// Do what `req` asks. Runs on a job's thread; the tests call it directly.
pub(crate) fn run(req: Request) -> anyhow::Result<Done> {
    if req.reload {
        let req = Request {
            reload: false,
            ..req
        };
        return match run(req) {
            Ok(done) => Ok(Done {
                reload: true,
                ..done
            }),
            Err(e) => Err(anyhow::anyhow!(
                "reload after a file change: {e:#} (the previous result is still shown)"
            )),
        };
    }
    let mut how = req.how;
    // Every design is read before any program is run, even to ask its version: it
    // could have come with one of them. Old first, as below.
    for (origin, side) in [(&req.old, RevSide::Old), (&req.new, RevSide::New)] {
        if let Some(design) = origin.as_ref().and_then(design_path) {
            let folders = design_folders(design)
                .with_context(|| format!("loading the {} revision", side.word()))?;
            how.find.forbidden.extend(folders);
        }
    }
    for design in &how.other_designs {
        how.find.forbidden.extend(design_folders(design)?);
    }
    let how = &how;
    // Both sides at once. Old is checked first, so when both fail the same
    // error shows every time.
    let (old, new) = std::thread::scope(|s| {
        let old = s.spawn(|| req.old.map(|o| fetch(o, RevSide::Old, how)).transpose());
        let new = req.new.map(|n| fetch(n, RevSide::New, how)).transpose();
        let old = old
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("loading the old revision crashed")));
        (old, new)
    });
    let (old, new) = (old?.or(req.held.0), new?.or(req.held.1));

    let siblings = match (&old, &new, &req.show) {
        (Some(f), None, None) => neighbours(f, RevSide::New),
        (None, Some(f), None) => neighbours(f, RevSide::Old),
        _ => None,
    };
    let (mut shown, mut swap) = (None, false);
    let pick = req.show.as_ref().and_then(|show| show.pick.clone());
    if let Some(show) = req.show {
        swap = show.swap;
        let o = old.as_ref().map(|f| &f.src).or(show.keep_old.as_ref());
        let n = new.as_ref().map(|f| &f.src).or(show.keep_new.as_ref());
        shown = Some(match (o, n) {
            (Some(o), Some(n)) => match compute_diff(o, n, show.pdf_dpi, show.pick.as_ref())? {
                ComputedDiff::Release(view, None) => Shown::Ask(view),
                diff => Shown::Diff(diff),
            },
            (None, Some(one)) => match single_of(one, show.pick.as_ref())? {
                Ok(view) => Shown::Single(view),
                Err(ask) => Shown::Ask(ask),
            },
            _ => anyhow::bail!("there is nothing to compare with"),
        });
    }
    Ok(Done {
        old,
        new,
        shown,
        swap,
        reload: false,
        siblings,
        pick,
    })
}

/// One set to view on its own, or the question which one.
type Single = Result<BoardDiff, Box<releaseview::ReleaseView>>;

pub(crate) fn single_of(
    source: &LoadedSource,
    pick: Option<&releaseview::Pick>,
) -> anyhow::Result<Single> {
    if let LoadedSource::Release(r) = source {
        let unread = releaseview::unread(source);
        let view = |at: usize| -> anyhow::Result<Single> {
            let mut view = single_from_source(&LoadedSource::Board(r.board(at)?))?;
            view.report.warnings.splice(0..0, unread);
            Ok(Ok(view))
        };
        let picked = pick.and_then(|p| r.zip.sets.iter().position(|s| s.set.is_in(&p.1)));
        if let Some(at) = picked {
            return view(at);
        }
        if let Some(ask) = releaseview::ReleaseView::alone(source) {
            return Ok(Err(Box::new(ask)));
        }
        let first = r.zip.sets.iter().position(|s| s.board.is_ok());
        return view(first.unwrap_or(0));
    }
    single_from_source(source).map(Ok)
}

/// Packs beside a side just read, for the other side's slot.
fn neighbours(f: &Fetched, for_side: RevSide) -> Option<(RevSide, Vec<std::path::PathBuf>)> {
    match &f.origin {
        SourceOrigin::Path(p) => Some((for_side, opening::find_siblings(p, for_side))),
        SourceOrigin::Files(_) => None,
    }
}

impl ViewApp {
    /// A job that will change what is on screen is running.
    pub(crate) fn showing(&self) -> bool {
        self.jobs.iter().any(|j| j.show)
    }

    /// Run `req` on its own thread. A job for the same side is replaced, and a
    /// comparison replaces every other job.
    fn start(&mut self, req: Request, text: String, ctx: &egui::Context) {
        let (old, new, show) = (req.old.is_some(), req.new.is_some(), req.show.is_some());
        self.jobs
            .retain(|j| !show && !(old && j.old) && !(new && j.new));
        self.load_error = None;
        self.open_anyway = None;
        // A question about another pair has no more meaning.
        self.release_box = None;
        self.held = (None, None);
        let sides = Sides {
            old: req.old.clone(),
            new: req.new.clone(),
            show,
        };
        let beside = |side, origin: &Option<SourceOrigin>| {
            Some((side, opening::gerbers_beside(origin.as_ref()?)?))
        };
        let found = beside(RevSide::Old, &sides.old).or_else(|| beside(RevSide::New, &sides.new));
        let is_read = |side: RevSide| if side == RevSide::Old { old } else { new };
        let kept = self.picker.gerbers.take().filter(|(s, _)| !is_read(*s));
        self.picker.gerbers = found.or(kept);
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = req.how.cancel.clone();
        let designs = [&req.old, &req.new].into_iter().flatten();
        let designs = designs.filter_map(design_path).map(Into::into).collect();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Nobody listening means the job was cancelled.
            let _ = tx.send(run(req));
            ctx.request_repaint();
        });
        self.jobs.push(Job {
            old,
            new,
            show,
            text,
            started: std::time::Instant::now(),
            rx,
            designs,
            sides,
            cancel,
        });
    }

    /// Take the results of finished jobs.
    pub(crate) fn poll_jobs(&mut self) {
        let mut i = 0;
        while i < self.jobs.len() {
            let result = match self.jobs[i].rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("the load stopped unexpectedly"))
                }
            };
            let job = self.jobs.remove(i);
            self.finish_load(result, job.sides.clone());
        }
    }

    /// [`Self::finish`], and an offer to go on if only a zone without copper is in the
    /// way.
    fn finish_load(&mut self, result: anyhow::Result<Done>, sides: Sides) {
        use etchy_convert::ConvertError::UnfilledZones;
        let unfilled = result.as_ref().err().is_some_and(|e| {
            let zones = |e: &etchy_convert::ConvertError| matches!(e, UnfilledZones(_));
            e.downcast_ref().is_some_and(zones)
        });
        self.finish(result);
        let error = self.load_error.clone().filter(|_| unfilled);
        self.open_anyway = error.map(|error| OpenAnyway { sides, error });
    }

    /// The error on screen is the one that can be passed over.
    pub(crate) fn can_open_anyway(&self) -> bool {
        let offered = self.open_anyway.as_ref().map(|again| &again.error);
        offered.is_some() && offered == self.load_error.as_ref() && !self.showing()
    }

    /// The same load again, without the copper that is missing. Only this once.
    fn anyway_request(&mut self) -> Option<Request> {
        let Sides { old, new, show } = self.open_anyway.take()?.sides;
        let show = show.then(|| self.show_kept(&old, &new));
        let mut req = self.request(old, new, show);
        req.how.allow_unfilled_zones = true;
        Some(req)
    }

    pub(crate) fn load_anyway(&mut self, ctx: &egui::Context) {
        if let Some(req) = self.anyway_request() {
            let sides = [&req.old, &req.new].into_iter().flatten();
            let names: Vec<String> = sides.map(SourceOrigin::label).collect();
            self.start(req, format!("Loading {}", names.join(" and ")), ctx);
        }
    }

    /// Store a job's result, or show why it failed and change nothing.
    pub(crate) fn finish(&mut self, result: anyhow::Result<Done>) {
        let done = match result {
            Ok(done) => done,
            Err(e) => {
                // Paths from a terminal: say it there too.
                if self.from_command_line && self.picking() {
                    eprintln!("etchy-gui: error: {e:#}");
                }
                self.load_error = Some(format!("{e:#}"));
                return;
            }
        };
        if let Some(Shown::Ask(view)) = done.shown {
            // The comparison on screen stays until there is another, with its sides.
            if self.picking() {
                self.store(done.old, done.new);
            } else {
                self.held = (done.old, done.new);
            }
            self.release_box = Some(releaseview::ReleaseBox {
                why: releaseview::BoxFor::Ask,
                view: *view,
                reload: done.reload,
            });
            return;
        }
        if done.swap {
            self.swap_slots();
        }
        let reloaded = [(&done.old, RevSide::Old), (&done.new, RevSide::New)];
        let reloaded: Vec<String> = reloaded
            .into_iter()
            .filter_map(|(f, _)| Some(f.as_ref()?.src.label().to_string()))
            .collect();
        self.store(done.old, done.new);
        if done.siblings.is_some() {
            self.picker.siblings = done.siblings;
        }
        let label = |src: &Option<LoadedSource>| {
            src.as_ref()
                .map(|s| s.label().to_string())
                .unwrap_or_default()
        };
        if done.reload {
            let text = format!("reloaded {} after a file change", reloaded.join(" and "));
            self.reload_note = Some((text, self.clock));
        }
        match done.shown {
            None | Some(Shown::Ask(_)) => return,
            Some(Shown::Diff(diff)) => {
                let (ol, nl) = (label(&self.src_old), label(&self.src_new));
                // Swapping compares the same layers the other way round, so the
                // user keeps their place.
                let kept = (done.swap || done.reload).then(|| self.keep_view());
                match diff {
                    ComputedDiff::Board(d, list) => self.adopt_board(d, list, ol, nl),
                    ComputedDiff::Pdf(v) => self.adopt_pdf(v, ol, nl),
                    ComputedDiff::Circuit(v) => self.adopt_circuit(v, ol, nl),
                    ComputedDiff::Release(v, d) => self.adopt_release(*v, d, ol, nl),
                }
                if let Some(kept) = kept {
                    self.restore_view(kept);
                }
                self.remember_shown_pair();
            }
            Some(Shown::Single(view)) => {
                if let Some(src) = self.src_new.take() {
                    let kept = done.reload.then(|| self.keep_view());
                    self.adopt_single(view, src);
                    if let Some(kept) = kept {
                        self.restore_view(kept);
                    }
                    self.pick = done.pick;
                }
            }
        }
        self.restore_saved_view();
    }

    fn store(&mut self, old: Option<Fetched>, new: Option<Fetched>) {
        for (side, fetched) in [(RevSide::Old, old), (RevSide::New, new)] {
            let Some(f) = fetched else { continue };
            match side {
                RevSide::Old => self.src_old = Some(f.src),
                RevSide::New => self.src_new = Some(f.src),
            }
            self.set_origin(side, f.origin, f.baseline);
            if self.picker.target == Some(side) {
                self.picker.target = None;
            }
        }
    }

    /// Two sides of which one is a zip: the diff of the Gerbers that were matched or chosen.
    pub(crate) fn adopt_release(
        &mut self,
        view: releaseview::ReleaseView,
        diff: Option<BoardDiff>,
        old_label: String,
        new_label: String,
    ) {
        let Some(diff) = diff else {
            self.load_error = view.why;
            return;
        };
        self.adopt_diff(diff, old_label, new_label);
        self.pick = view.pick();
        self.release = Some(view);
    }

    /// Compare the Gerbers that were chosen in the box.
    pub(crate) fn compare_picked(&mut self, pick: releaseview::Pick, ctx: &egui::Context) {
        let Some(open) = self.release_box.take() else {
            return;
        };
        if open.view.alone && self.picking() {
            self.pick = Some(pick);
            self.view_alone();
            return;
        }
        if let Some(req) = self.picked_request(pick) {
            let text = format!(
                "Comparing {} with {}",
                open.view.old.name, open.view.new.name
            );
            self.start(req, text, ctx);
        }
    }

    fn picked_request(&mut self, pick: releaseview::Pick) -> Option<Request> {
        let held = std::mem::take(&mut self.held);
        let src = |held: &Option<Fetched>, own: &Option<LoadedSource>| {
            held.as_ref().map(|f| f.src.clone()).or_else(|| own.clone())
        };
        let mut show = self.show_kept(&None, &None);
        show.keep_old = src(&held.0, &self.src_old);
        show.keep_new = src(&held.1, &self.src_new);
        show.keep_new.as_ref()?;
        show.pick = Some(pick);
        let mut req = self.request(None, None, Some(show));
        req.held = held;
        Some(req)
    }

    pub(crate) fn close_release_box(&mut self) {
        self.held = (None, None);
        // The file has changed and will not be read again by itself.
        if self.release_box.take().is_some_and(|open| open.reload) {
            self.load_error = Some(
                "a zip has changed on disk and its Gerbers no longer fit (the previous result is \
                 still shown)"
                    .into(),
            );
        }
    }

    /// Add the pair on screen to the recent list, if both sides are one path.
    fn remember_shown_pair(&mut self) {
        let text = |o: &Option<SourceOrigin>| match o {
            Some(SourceOrigin::Path(p)) => Some(std::path::absolute(p).ok()?.to_str()?.to_string()),
            _ => None,
        };
        if let (Some(old), Some(new)) = (text(&self.origin_old), text(&self.origin_new)) {
            opening::remember_pair(&mut self.recent, opening::RecentPair { old, new });
        }
    }

    /// Read `old` and/or `new`: into the picker's slots, or into the comparison
    /// on screen.
    pub(crate) fn load_request(
        &self,
        old: Option<SourceOrigin>,
        new: Option<SourceOrigin>,
    ) -> Request {
        let show = (!self.picking()).then(|| self.show_kept(&old, &new));
        self.request(old, new, show)
    }

    fn request(
        &self,
        old: Option<SourceOrigin>,
        new: Option<SourceOrigin>,
        show: Option<Show>,
    ) -> Request {
        // Neither design may bring its own program, whichever side is loading. The
        // folders of a loaded one are known, whatever is on disk by now.
        let loaded = [&self.src_old, &self.src_new].into_iter().flatten();
        let forbidden = loaded.flat_map(|src| match src {
            LoadedSource::Schematic(s) => s.schematic.folders.clone(),
            LoadedSource::Board(b) => match &b.native {
                Some(native) => native.folders.clone(),
                None => vec![],
            },
            _ => vec![],
        });
        let loading = self.jobs.iter().flat_map(|j| j.designs.iter().cloned());
        let typed = |path: &str| Some(path.trim()).filter(|p| !p.is_empty()).map(Into::into);
        let cancel = etchy_convert::Cancel::default();
        let how = ReadHow {
            find: etchy_convert::FindOptions {
                explicit: typed(&self.kicad_path),
                // The job adds those of the designs it reads.
                forbidden: forbidden.collect(),
                cancel: cancel.clone(),
            },
            altium_python: typed(&self.altium_python),
            other_designs: loading.collect(),
            allow_unfilled_zones: false,
            cancel,
        };
        Request {
            old,
            new,
            show,
            how,
            reload: false,
            held: (None, None),
        }
    }

    /// Read the changed sides again on a thread, for a side that takes long.
    pub(crate) fn reload_in_background(&mut self, old: bool, new: bool, ctx: &egui::Context) {
        let origin = |want: bool, o: &Option<SourceOrigin>| o.clone().filter(|_| want);
        let old = origin(old, &self.origin_old);
        let new = origin(new, &self.origin_new);
        let names: Vec<String> = [&old, &new]
            .into_iter()
            .flatten()
            .map(|o| o.label())
            .collect();
        if names.is_empty() {
            return;
        }
        let mut req = self.load_request(old, new);
        req.reload = true;
        if let Some(show) = &mut req.show {
            show.pick.clone_from(&self.pick);
        }
        self.start(req, format!("Reloading {}", names.join(" and ")), ctx);
    }

    /// Compare what is read with what the other side already holds.
    fn show_kept(&self, old: &Option<SourceOrigin>, new: &Option<SourceOrigin>) -> Show {
        let keep = |fetched: bool, src: &Option<LoadedSource>| match fetched {
            true => None,
            false => src.clone(),
        };
        Show {
            keep_old: keep(old.is_some(), &self.src_old),
            keep_new: keep(new.is_some(), &self.src_new),
            pdf_dpi: self.pdf_dpi,
            swap: false,
            pick: None,
        }
    }

    pub(crate) fn compare_request(&self) -> Request {
        self.request(None, None, Some(self.show_kept(&None, &None)))
    }

    pub(crate) fn swap_request(&self) -> Request {
        let show = Show {
            keep_old: self.src_new.clone(),
            keep_new: self.src_old.clone(),
            pdf_dpi: self.pdf_dpi,
            swap: true,
            pick: self.pick.clone().map(|(old, new)| (new, old)),
        };
        self.request(None, None, Some(show))
    }

    /// Load `origin` into one side.
    pub(crate) fn load_side(&mut self, side: RevSide, origin: SourceOrigin, ctx: &egui::Context) {
        if self.showing() {
            self.load_error = Some(BUSY.to_string());
            return;
        }
        // The next dialog starts from this board's parent, so opening the other
        // revision lands on its sibling (#120 polish).
        if let SourceOrigin::Path(p) = &origin {
            if let Some(parent) = p.parent() {
                self.last_dir = Some(parent.to_path_buf());
            }
        }
        let text = format!("Loading {}", origin.label());
        let req = match side {
            RevSide::Old => self.load_request(Some(origin), None),
            RevSide::New => self.load_request(None, Some(origin)),
        };
        self.start(req, text, ctx);
    }

    /// Load two packs dropped together into both sides.
    pub(crate) fn load_both(&mut self, old: SourceOrigin, new: SourceOrigin, ctx: &egui::Context) {
        if self.showing() {
            self.load_error = Some(BUSY.to_string());
            return;
        }
        let text = pair_text(&old, &new);
        let req = self.load_request(Some(old), Some(new));
        self.start(req, text, ctx);
    }

    /// Load two paths and put the comparison on screen, whatever is there now.
    pub(crate) fn open_pair(
        &mut self,
        old: std::path::PathBuf,
        new: std::path::PathBuf,
        ctx: &egui::Context,
    ) {
        let (old, new) = (Some(SourceOrigin::Path(old)), Some(SourceOrigin::Path(new)));
        let text = pair_text(old.as_ref().unwrap(), new.as_ref().unwrap());
        let show = Some(self.show_kept(&old, &new));
        self.start(self.request(old, new, show), text, ctx);
    }

    /// Load one path and show it on its own (#466).
    pub(crate) fn open_single(&mut self, path: std::path::PathBuf, ctx: &egui::Context) {
        let origin = SourceOrigin::Path(path);
        let text = format!("Loading {}", origin.label());
        let new = Some(origin);
        let show = Some(self.show_kept(&None, &new));
        self.start(self.request(None, new, show), text, ctx);
    }

    pub(crate) fn open_recent(&mut self, index: usize, ctx: &egui::Context) {
        let Some(pair) = self.recent.get(index).cloned() else {
            return;
        };
        if let Some(note) = opening::missing_note(&pair, |p| std::path::Path::new(p).exists()) {
            self.load_error = Some(note);
            return;
        }
        self.open_pair(pair.old.into(), pair.new.into(), ctx);
    }

    pub(crate) fn compare(&mut self, ctx: &egui::Context) {
        if let (Some(o), Some(n)) = (&self.src_old, &self.src_new) {
            let text = format!("Comparing {} with {}", o.label(), n.label());
            self.start(self.compare_request(), text, ctx);
        }
    }

    /// Swap old and new in the viewer and compare again.
    pub(crate) fn swap_shown(&mut self, ctx: &egui::Context) {
        if self.src_old.is_some() && self.src_new.is_some() {
            let text = "Swapping old and new".to_string();
            self.start(self.swap_request(), text, ctx);
        }
    }

    /// Progress of a load started from the viewer, over the comparison it will
    /// replace. It blocks the viewer: another load meanwhile would compare
    /// against a side about to change.
    pub(crate) fn progress_ui(&mut self, ctx: &egui::Context) {
        let Some(job) = self.jobs.iter().find(|j| j.show) else {
            return;
        };
        let ran = job.started.elapsed();
        if ran < PROGRESS_DELAY {
            ctx.request_repaint_after(PROGRESS_DELAY - ran);
            return;
        }
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("load_progress")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&job.text);
            });
            ui.add_space(8.0);
            cancel = ui.button("Cancel").clicked();
        });
        // Not `should_close`: a stray click outside must not throw a load away.
        if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.jobs.clear();
        }
        let _ = modal;
    }
}

const BUSY: &str = "still loading the last one: wait for it, or cancel it first";

fn pair_text(old: &SourceOrigin, new: &SourceOrigin) -> String {
    format!("Loading {} and {}", old.label(), new.label())
}

/// Run a request here and now, for tests that care about the result and not the
/// thread. Same code as the real thing on both ends.
#[cfg(test)]
impl ViewApp {
    pub(crate) fn run_now(&mut self, req: Request) {
        self.load_error = None;
        let sides = Sides {
            old: req.old.clone(),
            new: req.new.clone(),
            show: req.show.is_some(),
        };
        let result = run(req);
        self.finish_load(result, sides);
    }

    /// Load one side from a path; in the picker, compare once both are there.
    pub(crate) fn load_side_path(&mut self, side: RevSide, path: &std::path::Path) {
        let origin = Some(SourceOrigin::Path(path.to_path_buf()));
        let req = match side {
            RevSide::Old => self.load_request(origin, None),
            RevSide::New => self.load_request(None, origin),
        };
        self.run_now(req);
        if self.load_error.is_none()
            && self.picking()
            && self.src_old.is_some()
            && self.src_new.is_some()
        {
            self.run_now(self.compare_request());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const GERBER: &[u8] = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";

    /// A folder holding one fab folder per name, removed when it goes.
    struct Packs(PathBuf);

    impl Packs {
        fn new(tag: &str, names: &[&str]) -> Self {
            let root =
                std::env::temp_dir().join(format!("etchy-jobs-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for n in names {
                std::fs::create_dir_all(root.join(n)).unwrap();
                std::fs::write(root.join(n).join("board-F_Cu.gtl"), GERBER).unwrap();
            }
            Self(root)
        }
        fn origin(&self, name: &str) -> SourceOrigin {
            SourceOrigin::Path(self.0.join(name))
        }
    }

    impl Drop for Packs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn app() -> ViewApp {
        ViewApp::new(empty_diff(), String::new(), String::new())
    }

    /// Wait for the running jobs the way the frame loop does.
    fn settle(app: &mut ViewApp) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !app.jobs.is_empty() {
            assert!(std::time::Instant::now() < end, "a job never finished");
            app.poll_jobs();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn the_picker_holds_both_sides_until_compare() {
        let p = Packs::new("hold", &["rev1", "rev2", "rev3"]);
        let ctx = egui::Context::default();
        let mut app = app();
        app.load_side(RevSide::Old, p.origin("rev1"), &ctx);
        assert!(app.picker_slot() == RevSide::New, "a loading slot is taken");
        settle(&mut app);
        let (side, found) = app.picker.siblings.clone().unwrap();
        assert!(side == RevSide::New);
        assert_eq!(found, [p.0.join("rev2"), p.0.join("rev3")]);

        app.load_side(RevSide::New, p.origin("rev2"), &ctx);
        settle(&mut app);
        assert!(app.src_old.is_some() && app.src_new.is_some());
        assert!(app.picking(), "filling both slots does not compare");
        assert!(app.recent.is_empty());

        app.compare(&ctx);
        settle(&mut app);
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert!(!app.picking());
        assert_eq!(
            (app.old_label.as_str(), app.new_label.as_str()),
            ("rev1", "rev2")
        );
        assert_eq!(app.recent.len(), 1);
        assert!(app.recent[0].old.ends_with("rev1"));
    }

    #[test]
    fn a_bad_path_shows_its_error_and_changes_nothing() {
        let p = Packs::new("bad", &["rev1", "rev2"]);
        let ctx = egui::Context::default();
        let mut app = app();
        // Straight from the command line, with nothing open.
        app.open_pair(p.0.join("rev1"), p.0.join("gone"), &ctx);
        settle(&mut app);
        let err = app.load_error.clone().expect("shown in the window");
        assert!(
            err.contains("new revision") && err.contains("gone"),
            "{err}"
        );
        assert!(app.picking() && app.src_old.is_none() && app.src_new.is_none());

        // Over a comparison, which stays.
        app.open_pair(p.0.join("rev1"), p.0.join("rev2"), &ctx);
        settle(&mut app);
        app.load_side(RevSide::New, p.origin("gone"), &ctx);
        settle(&mut app);
        assert!(app.load_error.is_some());
        assert_eq!(app.new_label, "rev2");
        assert_eq!(app.origin_new, Some(p.origin("rev2")));
        assert_eq!(app.recent.len(), 1);
    }

    /// The corners of a board of this size in mm, with one more flash at `x`.
    fn gerber(w: i64, h: i64, x: i64) -> String {
        let at = |x: i64, y: i64| format!("X{}Y{}D03*\n", x * 1_000_000, y * 1_000_000);
        format!(
            "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\n{}{}{}M02*\n",
            at(0, 0),
            at(w, h),
            at(x, 1)
        )
    }

    fn write_zip(path: &Path, files: &[(&str, String)]) {
        use std::io::Write;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, text) in files {
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            w.start_file(*name, opts).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    /// Two zips loaded into the opening window, and then compared.
    fn compared(p: &Packs, old: &[(&str, String)], new: &[(&str, String)]) -> ViewApp {
        write_zip(&p.0.join("board-a.zip"), old);
        write_zip(&p.0.join("board-b.zip"), new);
        let mut app = app();
        let (a, b) = (p.origin("board-a.zip"), p.origin("board-b.zip"));
        app.run_now(app.load_request(Some(a), Some(b)));
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert!(app.picking());
        app.run_now(app.compare_request());
        app
    }

    #[test]
    fn two_releases_are_matched_and_say_what_is_missing() {
        let p = Packs::new("release-pair", &[]);
        let (board, panel) = (gerber(65, 25, 5), gerber(366, 191, 5));
        let old = [
            ("Red/Board/Gerber/b.GTL", board.clone()),
            ("Red/Board/Gerber/b.GBL", board.clone()),
            ("Blue/Board/Gerber/b.GTL", format!("G04 later*\n{board}")),
            ("Blue/Board/Gerber/b.GBL", board.clone()),
            ("Red/Gerber/b_Panel.GTL", panel.clone()),
            ("Red/BOM/BOM.csv", "Name,Quantity\n".into()),
        ];
        let new = [
            ("Red/Board/Gerber/b.GTL", gerber(65, 25, 6)),
            ("Red/Gerber/b_Panel.GTL", gerber(366, 275, 5)),
        ];
        let mut app = compared(&p, &old, &new);
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert!(app.release_box.is_none());
        let view = app.release.as_ref().unwrap();
        assert_eq!(view.line(), "Comparing: Single board, 66 x 26 mm");
        assert_eq!(view.old.sets.len(), 2);
        assert_eq!(
            view.old.sets[0].about,
            "2 Gerbers, 0 drill files, same in 2 folders"
        );
        assert_eq!(view.layers, [vec!["b.GBL".to_string()], vec![]]);
        let missing: Vec<String> = view.missing.iter().flatten().map(|d| d.text()).collect();
        assert_eq!(
            missing,
            [
                "Single-board Gerbers: 4 in old, 1 in new",
                "Folder \"Blue/Board\"",
                "BOM"
            ]
        );
        assert_eq!(view.numbers().unwrap(), "4 missing in new");
        assert_eq!(app.diff.report.totals.layers_changed, 2);
        draw(&mut app);

        // The same pair the other way round, and after a file change.
        app.run_now(app.swap_request());
        let view = app.release.as_ref().unwrap();
        assert_eq!(view.numbers().unwrap(), "4 missing in old");
        assert_eq!(app.old_label, "board-b");
    }

    #[test]
    fn single_boards_that_differ_are_never_swapped_for_panels_quietly() {
        let p = Packs::new("release-singles", &[]);
        let panel = gerber(366, 191, 5);
        let old = [
            ("a/b.GTL", gerber(65, 25, 5)),
            ("p/b_Panel.GTL", panel.clone()),
        ];
        let new = [
            ("a/b.GTL", gerber(80, 25, 5)),
            ("p/b_Panel.GTL", gerber(366, 191, 9)),
        ];
        let mut app = compared(&p, &old, &new);
        assert!(app.picking() && app.release.is_none());
        let open = app.release_box.as_ref().unwrap();
        assert_eq!(
            open.view.why.as_deref().unwrap(),
            "The single boards can't be compared: 66 x 26 mm in old and 81 x 26 mm in new. The panels can."
        );
        draw(&mut app);
        let pick = app.release_box.as_ref().unwrap().view.pick().unwrap();
        assert_eq!(pick, ("p".into(), "p".into()));
        let req = app.picked_request(pick.clone()).unwrap();
        app.run_now(req);
        assert_eq!(
            app.release.as_ref().unwrap().line(),
            "Comparing: Panel, 367 x 192 mm"
        );
        // The choice is kept when the files are read again.
        assert_eq!(app.pick, Some(pick.clone()));
        let mut req = app.load_request(app.origin_old.clone(), None);
        req.show.as_mut().unwrap().pick = app.pick.clone();
        app.run_now(req);
        assert_eq!(app.pick, Some(pick));
    }

    #[test]
    fn releases_that_do_not_fit_say_what_to_export() {
        let p = Packs::new("release-none", &["folder"]);
        let old = [
            ("a/b.GTL", gerber(65, 25, 5)),
            ("p/b_Panel.GTL", gerber(366, 191, 5)),
        ];
        let new = [
            ("p/b_Panel.GTL", gerber(366, 275, 5)),
            ("p/x.pdf", "%PDF".into()),
        ];
        let mut app = compared(&p, &old, &new);
        let open = app.release_box.as_ref().unwrap();
        assert_eq!(
            open.view.why.as_deref().unwrap(),
            "These releases have no Gerbers that can be compared. Old has a single board, 66 x 26 mm \
             and a panel, 367 x 192 mm. New has a panel, 367 x 276 mm. Export the single board of the \
             new one to compare. etchy also looked for the single board on the panel, but the \
             single board has no closed outline to cut along."
        );
        // What is missing is there all the same.
        assert!(open
            .view
            .missing
            .iter()
            .flatten()
            .any(|d| d.text() == "Single-board Gerbers"));
        assert!(open.view.pick().is_none());
        draw(&mut app);
        app.close_release_box();
        assert!(app.src_old.is_some() && app.src_new.is_some());
    }

    #[test]
    fn sets_of_one_size_are_asked_for() {
        let p = Packs::new("release-ask", &[]);
        let two = |x: i64| {
            [
                ("Red/b.GTL", gerber(65, 25, x)),
                ("Blue/b.GTL", gerber(65, 25, x + 1)),
            ]
        };
        let mut app = compared(&p, &two(5), &two(8));
        assert!(app.release_box.as_ref().unwrap().view.picked.is_none());
        let pick = ("Red".to_string(), "Blue".to_string());
        let req = app.picked_request(pick.clone()).unwrap();
        app.run_now(req);
        assert_eq!(app.pick, Some(pick));
        // With a comparison on screen a question leaves it there until it is answered.
        let shown = app.new_label.clone();
        write_zip(&p.0.join("board-c.zip"), &two(20));
        app.run_now(app.load_request(None, Some(p.origin("board-c.zip"))));
        assert!(app.release_box.is_some() && app.release.is_some());
        assert_eq!(app.new_label, shown);
        assert!(app.held.1.is_some());
        app.close_release_box();
        assert_eq!(app.src_new.as_ref().unwrap().label(), shown);
    }

    #[test]
    fn a_set_that_can_not_be_read_is_named_and_stops_nothing() {
        let p = Packs::new("release-bad", &[]);
        let bad = "%FSLAX46Y46*%\n%MOMM*%\nD99*\nX0Y0D03*\nM02*\n".to_string();
        let old = [
            ("a/b.GTL", gerber(65, 25, 5)),
            ("p/b_Panel.GTL", bad.clone()),
        ];
        let new = [("a/b.GTL", gerber(65, 25, 6))];
        let mut app = compared(&p, &old, &new);
        let view = app.release.as_ref().unwrap();
        assert_eq!(view.notes.len(), 1);
        assert!(view.notes[0].starts_with("The panel in p of the old release could not be read: "));
        draw(&mut app);
        // A zip without anything to read says why.
        write_zip(
            &p.0.join("bad.zip"),
            &[("a/b.GTL", bad.clone()), ("c/b.GTL", bad + "G04*\n")],
        );
        app.run_now(app.load_request(Some(p.origin("bad.zip")), None));
        assert!(app.load_error.as_ref().unwrap().contains("b.GTL"));
    }

    #[test]
    fn a_release_is_compared_with_a_folder_and_viewed_alone() {
        let p = Packs::new("release-folder", &["folder"]);
        std::fs::write(p.0.join("folder/board-F_Cu.gtl"), gerber(65, 25, 9)).unwrap();
        let zip = p.0.join("board-a.zip");
        write_zip(
            &zip,
            &[
                ("a/b.GTL", gerber(65, 25, 5)),
                ("p/b.GTL", gerber(366, 191, 5)),
            ],
        );
        let mut app = app();
        app.run_now(app.load_request(Some(p.origin("board-a.zip")), Some(p.origin("folder"))));
        app.run_now(app.compare_request());
        let view = app.release.as_ref().unwrap();
        assert_eq!(
            view.line(),
            "Comparing: Single board, 66 x 26 mm with Gerbers, 66 x 26 mm"
        );
        assert!(view.missing.is_none() && view.numbers().is_none());

        let mut app = super::tests::app();
        app.run_now(app.load_request(None, Some(p.origin("board-a.zip"))));
        app.view_alone();
        let open = app.release_box.as_ref().unwrap();
        // The panel has the same file names and is much larger.
        assert!(open.view.alone && open.view.new.sets[1].is_panel);
        app.compare_picked(("p".into(), "p".into()), &egui::Context::default());
        assert!(app.single_set, "{:?}", app.load_error);
        assert_eq!(app.diff.layers.len(), 1);
        draw(&mut app);
    }

    #[test]
    fn drawings_do_not_stand_in_for_boards_and_variants_are_named() {
        let p = Packs::new("release-drawings", &[]);
        let zip = |x: i64| {
            [
                ("rel/Red/Gerber/b.GTL", gerber(65, 25, x)),
                ("rel/Blue/Gerber/b.GTL", gerber(65, 25, x + 1)),
                ("rel/Drawings/b.GD1", gerber(300, 200, 5)),
            ]
        };
        let mut app = compared(&p, &zip(5), &zip(8));
        let view = &app.release_box.as_ref().unwrap().view;
        assert_eq!(view.new.sets[2].title, "Gerbers without a board");
        let about: Vec<&str> = view.new.sets.iter().map(|s| s.about.as_str()).collect();
        assert!(
            about[0].starts_with("Blue: ") && about[1].starts_with("Red: "),
            "{about:?}"
        );
        let pick = ("rel/Red/Gerber".to_string(), "rel/Blue/Gerber".to_string());
        let req = app.picked_request(pick).unwrap();
        app.run_now(req);
        assert_eq!(
            app.release.as_ref().unwrap().line(),
            "Comparing: Single board, 66 x 26 mm (Red) with Single board, 66 x 26 mm (Blue)"
        );
    }

    #[test]
    fn a_question_that_was_left_open_changes_nothing_later() {
        let p = Packs::new("release-held", &[]);
        let two = |x: i64| {
            [
                ("Red/b.GTL", gerber(65, 25, x)),
                ("Blue/b.GTL", gerber(65, 25, x + 1)),
            ]
        };
        let mut app = compared(&p, &two(5), &two(8));
        let pick = ("Red".to_string(), "Red".to_string());
        let req = app.picked_request(pick.clone()).unwrap();
        app.run_now(req);
        write_zip(&p.0.join("board-c.zip"), &two(20));
        write_zip(
            &p.0.join("board-d.zip"),
            &[("Red/b.GTL", gerber(65, 25, 30))],
        );
        app.run_now(app.load_request(None, Some(p.origin("board-c.zip"))));
        assert!(app.held.1.is_some());
        // Another pair is opened with the question still there.
        app.run_now(app.load_request(None, Some(p.origin("board-d.zip"))));
        assert_eq!(app.new_label, "board-d");
        assert!(app.held.1.is_none() && app.release_box.is_none());
        let req = app.picked_request(pick).unwrap();
        app.run_now(req);
        assert_eq!(app.new_label, "board-d");
    }

    #[test]
    fn a_file_change_keeps_the_choice_or_says_why_not() {
        let p = Packs::new("release-reload", &[]);
        let zip = p.0.join("board-b.zip");
        let one = [("a/b.GTL", gerber(65, 25, 5))];
        let mut app = compared(&p, &one, &one);
        write_zip(&zip, &[("a/b.GTL", gerber(90, 25, 5))]);
        let mut req = app.load_request(None, app.origin_new.clone());
        req.reload = true;
        app.run_now(req);
        assert!(app.release_box.is_some() && app.release.is_some());
        app.close_release_box();
        assert!(app
            .load_error
            .as_ref()
            .unwrap()
            .contains("the previous result is still shown"));

        // One set of a zip on its own stays the one that was chosen, more than once.
        write_zip(
            &zip,
            &[
                ("a/b.GTL", gerber(65, 25, 5)),
                ("p/b_Panel.GTL", gerber(366, 191, 5)),
            ],
        );
        let mut app = super::tests::app();
        app.run_now(app.load_request(None, Some(p.origin("board-b.zip"))));
        app.view_alone();
        let pick = ("p".to_string(), "p".to_string());
        app.compare_picked(pick.clone(), &egui::Context::default());
        for _ in 0..2 {
            let mut req = app.load_request(None, app.origin_new.clone());
            req.reload = true;
            req.show.as_mut().unwrap().pick = app.pick.clone();
            app.run_now(req);
            assert!(app.single_set && app.release_box.is_none());
            assert_eq!(app.pick, Some(pick.clone()));
        }
    }

    #[test]
    fn a_board_that_has_moved_says_how_far() {
        let p = Packs::new("release-moved", &[]);
        let at = |x: i64| gerber(65, 25, 5).replace("X0Y0", &format!("X{x}Y0"));
        let moved = gerber(65, 25, 5)
            .replace("X65000000", "X165000000")
            .replace("X5000000", "X105000000")
            .replace("X0Y0", "X100000000Y0");
        let app = compared(&p, &[("a/b.GTL", at(0))], &[("a/b.GTL", moved)]);
        let why = app.release_box.as_ref().unwrap().view.why.clone().unwrap();
        assert!(
            why.contains("the new one is 100 mm to the right and 0 mm up"),
            "{why}"
        );
    }

    #[test]
    fn what_could_be_two_boards_or_is_not_read_is_said() {
        let p = Packs::new("release-warnings", &[]);
        let one = [
            ("a/b.GTL", gerber(65, 25, 5)),
            ("a/b_Panel.GTL", gerber(366, 191, 5)),
        ];
        let app = compared(&p, &one, &one);
        let warnings = app.diff.report.warnings.join("\n");
        assert!(
            warnings.contains("b.GTL and b_Panel.GTL are for the same layer"),
            "{warnings}"
        );
        // Viewed alone, the set that can't be read is named too.
        let bad = "%FSLAX46Y46*%\n%MOMM*%\nD99*\nX0Y0D03*\nM02*\n".to_string();
        write_zip(
            &p.0.join("c.zip"),
            &[("a/b.GTL", bad), ("p/b_Panel.GTL", gerber(366, 191, 5))],
        );
        let mut app = super::tests::app();
        app.run_now(app.load_request(None, Some(p.origin("c.zip"))));
        app.view_alone();
        assert!(app.single_set);
        assert!(app.diff.report.warnings[0].contains("could not be read"));
    }

    #[test]
    fn a_gerber_that_sounds_like_a_placement_file_stays_in_every_variant() {
        let p = Packs::new("release-pnp", &[]);
        let table = |x: u32| format!("Designator,Center-X(mm),Center-Y(mm),Rotation\nR1,{x},2,0\n");
        let mut files = Vec::new();
        for (n, v) in [(1, "Red"), (2, "Blue")] {
            files.push((format!("{v}/b.GTL"), gerber(65, 25, 5)));
            files.push((format!("{v}/b-pnp_top.gbr"), gerber(65, 25, 5)));
            files.push((format!("{v}/b.csv"), table(n)));
        }
        let files: Vec<(&str, String)> =
            files.iter().map(|(n, t)| (n.as_str(), t.clone())).collect();
        write_zip(&p.0.join("z.zip"), &files);
        let zip = loader::read_release(&p.0.join("z.zip")).unwrap();
        let counts: Vec<usize> = zip
            .sets
            .iter()
            .map(|s| s.board.as_ref().unwrap().0.layers.len())
            .collect();
        assert_eq!(counts, [3, 3]);
    }

    /// Copper, outline and drill file of 40 x 20 mm boards at these places, in mm. `pad` is one
    /// more flash on each board.
    fn on_places(
        name: &str,
        places: &[(i64, i64)],
        pad: Option<(i64, i64)>,
    ) -> Vec<(String, String)> {
        // Places that repeat nowhere, in tenths of a millimetre.
        let holes: Vec<(i64, i64)> = (0..30_i64)
            .map(|n| {
                (
                    20 + (n % 10) * 36 + (n * n * 7) % 11,
                    20 + (n / 10) * 60 + (n * n * 5) % 13,
                )
            })
            .collect();
        let head = "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.8*%\n%ADD11C,0.05*%\nG01*\n";
        let (mut copper, mut edge) = (format!("{head}D10*\n"), format!("{head}D11*\n"));
        let mut drill = String::from("M48\nMETRIC,TZ\nT1C0.300\nT2C0.900\n%\n");
        for (x, y) in places {
            for (h, v) in holes.iter().chain(&pad) {
                let at = |mm: i64, tenth: i64| mm * 1_000_000 + tenth * 100_000;
                copper += &format!("X{}Y{}D03*\n", at(*x, *h), at(*y, *v));
            }
            let corner =
                |a: i64, b: i64| format!("X{}Y{}", (x + a) * 1_000_000, (y + b) * 1_000_000);
            edge += &format!("{}D02*\n", corner(0, 0));
            for (a, b) in [(40, 0), (40, 20), (0, 20), (0, 0)] {
                edge += &format!("{}D01*\n", corner(a, b));
            }
        }
        for (tool, big) in [("T1", false), ("T2", true)] {
            drill += &format!("{tool}\n");
            for (x, y) in places {
                for (_, (h, v)) in holes
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| (n % 5 == 0) == big)
                {
                    // No decimal point, so the format is assumed, with a warning.
                    let at = |mm: i64, tenth: i64| (mm * 10 + tenth) * 100;
                    drill += &format!("X{}Y{}\n", at(*x, *h), at(*y, *v));
                }
            }
        }
        copper += "M02*\n";
        edge += "M02*\n";
        drill += "M30\n";
        [("GTL", copper), ("GKO", edge), ("TXT", drill)]
            .map(|(end, text)| (format!("{name}.{end}"), text))
            .into()
    }

    fn files(all: &[(String, String)]) -> Vec<(&str, String)> {
        all.iter()
            .map(|(name, text)| (name.as_str(), text.clone()))
            .collect()
    }

    #[test]
    fn a_single_board_is_compared_with_one_on_a_panel() {
        let p = Packs::new("release-on-panel", &[]);
        let near = [(5, 5), (50, 5), (5, 30), (50, 30)];
        let far = [(5, 5), (50, 5), (5, 45), (50, 45)];
        let mut old = on_places("a/b", &[(0, 0)], None);
        old.extend(on_places("p/b_Panel", &near, None));
        let new = on_places("p/b_Panel", &far, Some((390, 190)));
        let mut app = compared(&p, &files(&old), &files(&new));
        assert!(
            app.release_box.is_none(),
            "{:?}",
            app.release_box.as_ref().unwrap().view.why
        );
        let view = app.release.as_ref().unwrap();
        assert_eq!(
            view.line(),
            "Comparing: Single board, 40 x 20 mm with one of 4 on the panel (85 x 60 mm)"
        );
        let notes = view.panel.as_ref().unwrap();
        assert!(
            notes.evidence.iter().any(|e| e.starts_with("Check: ")),
            "{:?}",
            notes.evidence
        );
        let totals = &app.diff.report.totals;
        assert_eq!((totals.layers_changed, totals.added_regions), (1, 1));
        // What was said when the files were read is still there.
        let warnings = &app.diff.report.warnings;
        assert!(
            warnings[0].starts_with("old b.TXT: no digit format"),
            "{warnings:?}"
        );
        // An exported report says it too.
        assert!(app
            .diff
            .report
            .warnings
            .iter()
            .any(|w| w.contains("cut out of the panel")));
        draw(&mut app);
        app.release_box = Some(releaseview::ReleaseBox {
            why: releaseview::BoxFor::Look,
            view: app.release.clone().unwrap(),
            reload: false,
        });
        draw(&mut app);
        app.release_box = None;

        // The other way round, and with the files read again.
        app.run_now(app.swap_request());
        let line = app.release.as_ref().unwrap().line();
        assert!(
            line.starts_with("Comparing: one of 4 on the panel (85 x 60 mm) with Single"),
            "{line}"
        );
        assert_eq!(app.diff.report.totals.removed_regions, 1);
        let mut req = app.load_request(app.origin_old.clone(), None);
        req.reload = true;
        req.show.as_mut().unwrap().pick = app.pick.clone();
        app.run_now(req);
        assert!(
            app.release.as_ref().unwrap().panel.is_some(),
            "{:?}",
            app.load_error
        );
    }

    #[test]
    fn a_board_that_is_not_on_the_panel_says_so() {
        let p = Packs::new("release-not-on-panel", &[]);
        let old = on_places("a/b", &[(0, 0)], None);
        let mut new = on_places("p/b_Panel", &[(5, 5), (50, 5)], None);
        // Every hole somewhere else.
        new[2].1 = new[2].1.replace('Y', "Y1");
        let mut app = compared(&p, &files(&old), &files(&new));
        let why = app.release_box.as_ref().unwrap().view.why.clone().unwrap();
        assert!(
            why.contains("Export the single board of the new one"),
            "{why}"
        );
        assert!(
            why.contains(
                "looked for the single board on the panel, but the single board is not on"
            ),
            "{why}"
        );
        draw(&mut app);
    }

    #[test]
    fn a_panel_is_not_taken_for_the_single_board() {
        let p = Packs::new("release-larger-panel", &[]);
        let grid = |columns: i64, rows: i64| -> Vec<(i64, i64)> {
            (0..rows)
                .flat_map(|y| (0..columns).map(move |x| (5 + 45 * x, 5 + 25 * y)))
                .collect()
        };
        let mut old = on_places("a/b", &[(0, 0)], None);
        old.extend(on_places("p/b_Panel", &grid(2, 2), None));
        let new = on_places("p/b_Panel", &grid(3, 3), Some((390, 190)));
        let app = compared(&p, &files(&old), &files(&new));
        let line = app.release.as_ref().unwrap().line();
        assert!(line.contains("with one of 9 on the panel"), "{line}");
        assert_eq!(app.diff.report.totals.layers_changed, 1);
    }

    #[test]
    fn another_pair_can_be_picked_after_one_that_does_not_fit() {
        let p = Packs::new("release-other-pair", &[]);
        let mut old = on_places("Red/b", &[(0, 0)], None);
        let mut other = on_places("Blue/b", &[(0, 0)], None);
        // The large holes have another size.
        other[2].1 = other[2].1.replace("T2C0.900", "T2C0.800");
        old.extend(other);
        let new = on_places("p/b_Panel", &[(5, 5), (50, 5)], None);
        let mut app = compared(&p, &files(&old), &files(&new));
        let pick = |app: &mut ViewApp, name: &str| {
            let req = app.picked_request((name.into(), "p".into())).unwrap();
            app.run_now(req);
        };
        pick(&mut app, "Blue");
        let view = &app.release_box.as_ref().unwrap().view;
        assert_eq!(view.fits.len(), 2);
        assert!(view.why.as_ref().unwrap().contains("is not on the panel"));
        draw(&mut app);
        pick(&mut app, "Red");
        assert!(app
            .release
            .as_ref()
            .unwrap()
            .line()
            .contains("one of 2 on the panel"));
    }

    #[test]
    fn two_boards_that_can_be_on_the_panel_are_asked_for() {
        let p = Packs::new("release-two-on-panel", &[]);
        let mut old = on_places("Red/b", &[(0, 0)], None);
        old.extend(on_places("Blue/b", &[(0, 0)], Some((390, 190))));
        let new = on_places("p/b_Panel", &[(5, 5), (50, 5)], Some((390, 190)));
        let mut app = compared(&p, &files(&old), &files(&new));
        let view = &app.release_box.as_ref().unwrap().view;
        assert_eq!((view.fits.len(), view.picked), (2, None));
        draw(&mut app);
        for (name, changes) in [("Red", 1), ("Blue", 0)] {
            let pick = (name.to_string(), "p".to_string());
            let req = app.picked_request(pick.clone()).unwrap();
            app.run_now(req);
            assert_eq!(app.pick, Some(pick));
            assert_eq!(app.diff.report.totals.layers_changed, changes);
            assert!(app.release.as_ref().unwrap().line().contains(name));
        }
    }

    #[test]
    fn a_cancelled_load_is_thrown_away() {
        let p = Packs::new("cancel", &["rev1", "rev2"]);
        let ctx = egui::Context::default();
        let mut app = app();
        app.open_pair(p.0.join("rev1"), p.0.join("rev2"), &ctx);
        assert!(app.showing());
        app.jobs.clear(); // what both Cancel buttons do
        std::thread::sleep(std::time::Duration::from_millis(200));
        app.poll_jobs();
        assert!(app.picking() && app.src_old.is_none() && app.load_error.is_none());
    }

    #[test]
    fn a_single_path_opens_the_single_set_view() {
        let p = Packs::new("single", &["rev1"]);
        let ctx = egui::Context::default();
        let mut app = app();
        app.open_single(p.0.join("rev1"), &ctx);
        settle(&mut app);
        assert!(app.single_set, "{:?}", app.load_error);
        assert_eq!(app.origin_new, Some(p.origin("rev1")));
        // A second pack goes to the empty old side and makes it a diff.
        assert!(app.drop_side() == Some(RevSide::Old));

        app = self::app();
        app.open_single(p.0.join("gone"), &ctx);
        settle(&mut app);
        assert!(app.load_error.unwrap().contains("gone"));
    }

    #[test]
    fn swapping_turns_the_comparison_round_and_keeps_the_place() {
        let p = Packs::new("swap", &["rev1", "rev2"]);
        let big = String::from_utf8(GERBER.to_vec())
            .unwrap()
            .replace("1.0*", "1.2*");
        std::fs::write(p.0.join("rev2/board-F_Cu.gtl"), big).unwrap();
        let ctx = egui::Context::default();
        let mut app = app();
        app.open_pair(p.0.join("rev1"), p.0.join("rev2"), &ctx);
        settle(&mut app);
        assert!(app.diff.report.totals.added_area_mm2 > 0.0);
        assert!(app.drop_side().is_none(), "a single drop has to ask");
        app.cam.fitted = true;
        app.cam.center = [5.0, 6.0];

        app.swap_shown(&ctx);
        settle(&mut app);
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert_eq!(
            (app.old_label.as_str(), app.new_label.as_str()),
            ("rev2", "rev1")
        );
        assert_eq!(app.origin_old, Some(p.origin("rev2")));
        assert!(app.diff.report.totals.added_area_mm2 < 1e-9);
        assert!(app.diff.report.totals.removed_area_mm2 > 0.0);
        assert_eq!(app.cam.center, [5.0, 6.0]);
    }

    #[test]
    fn a_file_change_in_the_picker_reloads_without_comparing() {
        let p = Packs::new("held", &["rev1", "rev2"]);
        let ctx = egui::Context::default();
        let mut app = app();
        app.load_both(p.origin("rev1"), p.origin("rev2"), &ctx);
        settle(&mut app);
        std::fs::write(p.0.join("rev2/board-B_Cu.gbl"), GERBER).unwrap();
        app.reload_sides(false, true, 1.0);
        assert!(app.picking());
        assert!(matches!(&app.src_new, Some(LoadedSource::Board(b)) if b.board.layers.len() == 2));
        assert!(app.reload_note.unwrap().0.contains("rev2"));
    }

    #[test]
    fn a_recent_pair_that_is_gone_says_so_and_stays_listed() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.recent = vec![opening::RecentPair {
            old: "/no/such/etchy/a".into(),
            new: "/no/such/etchy/b".into(),
        }];
        app.open_recent(0, &ctx);
        assert!(app.jobs.is_empty());
        assert!(app.load_error.unwrap().contains("/no/such/etchy/a"));
        assert_eq!(app.recent.len(), 1);
    }

    #[test]
    fn saved_layer_choices_wait_for_their_board() {
        // #327, now that a board loads after the settings: they apply to the
        // board they were saved on, and closing the picker does not lose them.
        let p = Packs::new("saved", &["rev1", "rev2"]);
        std::fs::write(p.0.join("rev1/board-B_Cu.gbl"), GERBER).unwrap();
        std::fs::write(p.0.join("rev2/board-B_Cu.gbl"), GERBER).unwrap();
        let ctx = egui::Context::default();
        let open = |app: &mut ViewApp| {
            app.open_pair(p.0.join("rev1"), p.0.join("rev2"), &ctx);
            settle(app);
        };
        let mut first = app();
        open(&mut first);
        first.visible_layers = vec![false, true];
        first.base_overrides = vec![(1, Color32::from_rgb(1, 2, 3))];
        let saved = first.to_settings();

        let mut again = app();
        again.apply_settings(saved.clone());
        assert_eq!(again.to_settings(), saved, "closed from the picker");
        open(&mut again);
        assert_eq!(again.visible_layers, [false, true]);
        assert_eq!(again.base_overrides, first.base_overrides);
    }

    #[test]
    fn two_packs_dropped_together_are_ordered_like_revisions() {
        let p = Packs::new("order", &["rev10", "rev9", "new", "old"]);
        let pair = |a: &str, b: &str| {
            let paths = [p.0.join(a), p.0.join(b)];
            match drop_origins(&paths) {
                DroppedOrigins::Pair { old, new } => (old, new),
                DroppedOrigins::One(_) => panic!("two folders are a pair"),
            }
        };
        assert_eq!(pair("rev10", "rev9"), (p.origin("rev9"), p.origin("rev10")));
        assert_eq!(pair("new", "old"), (p.origin("old"), p.origin("new")));
        assert!(Path::new(&p.0).exists());
    }

    /// A KiCad board as it is after loading, with this one layer.
    fn native(label: &str, read_with: &str, layers: &[(&str, &[u8])]) -> LoadedSource {
        let files = layers.iter().map(|(n, b)| (n.to_string(), b.to_vec()));
        let (board, fmt, warnings) = etchy_core::board_from_bytes(files).unwrap();
        LoadedSource::Board(LoadedBoard {
            kicad: None,
            label: label.into(),
            board,
            fmt,
            warnings,
            native: Some(std::sync::Arc::new(NativeInfo {
                file: Default::default(),
                read_with: read_with.into(),
                left_out: vec!["F.Fab".into()],
                folders: vec![std::path::PathBuf::from("/b").join(label)],
                fill: Default::default(),
                design: Default::default(),
            })),
        })
    }

    const TOP: (&str, &[u8]) = ("board-F_Cu.gtl", GERBER);

    #[test]
    fn native_against_gerbers_is_refused() {
        let p = Packs::new("native-mixed", &["rev1"]);
        let mut app = app();
        app.load_side_path(RevSide::New, &p.0.join("rev1"));
        app.src_old = Some(native("rev1/main.kicad_pcb", "KiCad 10.0.9", &[TOP]));
        app.run_now(app.compare_request());
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("another KiCad board") && error.contains("main.kicad_pcb is one"),
            "{error}"
        );
        assert!(app.picking());
        // And two that were read with different versions.
        app.src_new = Some(native("rev2/main.kicad_pcb", "KiCad 9.0.9", &[TOP]));
        app.run_now(app.compare_request());
        assert!(app.load_error.clone().unwrap().contains("9.0.9"));
        // No design may bring its own KiCad.
        assert_eq!(app.load_request(None, None).how.find.forbidden.len(), 2);
    }

    #[test]
    fn native_boards_say_how_they_were_read() {
        let drill =
            |name| -> (&str, &[u8]) { (name, b"M48\nMETRIC\nT1C0.3\n%\nT1\nX1.0Y1.0\nM30\n") };
        let mut app = app();
        app.src_old = Some(native(
            "a",
            "KiCad 10.0.9",
            &[TOP, drill("board-PTH-front-in1.drl")],
        ));
        app.src_new = Some(native(
            "b",
            "KiCad 10.0.9",
            &[TOP, drill("board-PTH-in1-in2.drl")],
        ));
        app.run_now(app.compare_request());
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        let report = &app.diff.report;
        assert_eq!(
            report.warnings[0],
            "Read with KiCad 10.0.9. Layers left out: F.Fab."
        );
        // The same hole between other layers is a change on both.
        assert_eq!(report.layers.len(), 3);
        assert_eq!(report.totals.layers_changed, 2);
        draw(&mut app);
    }

    /// Nothing on the canvas shows that a track lies in old copper, so the bar does.
    #[test]
    fn a_stale_fill_is_said_beside_the_result() {
        let mut app = app();
        app.src_old = Some(native("a", "KiCad 10.0.9", &[TOP]));
        app.src_new = Some(native("b", "KiCad 10.0.9", &[TOP]));
        app.run_now(app.compare_request());
        assert!(app.beside_result().is_empty());
        let warnings = app.diff.report.warnings.len();

        if let Some(LoadedSource::Board(b)) = &mut app.src_new {
            let info = NativeInfo {
                file: Default::default(),
                read_with: "KiCad 10.0.9".into(),
                left_out: vec![],
                folders: vec![],
                fill: etchy_convert::FillCheck::Stale("x".into()),
                design: Default::default(),
            };
            b.native = Some(std::sync::Arc::new(info));
        }
        app.run_now(app.compare_request());
        assert!(!app.beside_result().is_empty());
        assert_eq!(app.diff.report.warnings.len(), warnings + 1);
        assert!(app.diff.report.warnings[0].starts_with("in the new board, the copper fill"));
        draw(&mut app);
        app.run_now(app.swap_request());
        assert!(!app.beside_result().is_empty());
        assert!(app.diff.report.warnings[0].starts_with("in the old board"));

        // The same words in a fab pack are only a file's name.
        let p = Packs::new("not-stale", &["rev1", "rev2"]);
        app.open_pair(
            p.0.join("rev1"),
            p.0.join("rev2"),
            &egui::Context::default(),
        );
        settle(&mut app);
        assert!(app.beside_result().is_empty());
    }

    #[test]
    fn reload_watches_board_and_project() {
        let p = Packs::new("board-files", &["design"]);
        let board = p.0.join("design/main.kicad_pcb");
        std::fs::write(&board, "x").unwrap();
        let mut app = app();
        app.src_old = Some(native("a", "KiCad 10.0.9", &[TOP]));
        app.origin_old = Some(SourceOrigin::Path(board.clone()));
        app.sync_watchers(&egui::Context::default());
        // Also when there is no project yet.
        let files = ["kicad_pcb", "kicad_pro", "kicad_dru"].map(|e| board.with_extension(e));
        assert_eq!(app.watch_old.as_ref().unwrap().roots(), files);
    }

    #[test]
    fn dropped_boards_are_ordered_by_folder() {
        let paths = ["/b/new/m.kicad_pcb".into(), "/b/old/m.kicad_pcb".into()];
        match drop_origins(&paths) {
            DroppedOrigins::Pair { old, new } => {
                assert_eq!(old.label(), "old/m.kicad_pcb");
                assert_eq!(new.label(), "new/m.kicad_pcb");
            }
            DroppedOrigins::One(_) => panic!("two boards are a pair"),
        }
        let one = drop_origins(&paths[..1]);
        assert!(matches!(one, DroppedOrigins::One(SourceOrigin::Path(_))));
    }

    /// With a script as KiCad, which writes files that etchy's check accepts.
    #[cfg(unix)]
    #[test]
    fn open_anyway_applies_to_one_load() {
        use std::os::unix::fs::PermissionsExt;
        let p = Packs::new("anyway", &["design", "bin"]);
        let board = p.0.join("design/main.kicad_pcb");
        let zone =
            r#"(zone (net "GND") (layer "F.Cu") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))"#;
        let text = r#"(kicad_pcb (version 20241229) (layers (0 "F.Cu" signal) (2 "B.Cu" signal))"#;
        std::fs::write(&board, format!("{text} {zone})")).unwrap();
        let script = r#"#!/bin/sh
[ "$1" = version ] && echo 10.0.9 && exit
kind=$3
while [ "$1" != --output ]; do shift; done
plot() {
  printf '%%TF.FileFunction,%s*%%\n%%FSLAX46Y46*%%\n%%MOMM*%%\n' "$2" > "$1"
  printf '%%ADD10C,1.0*%%\nD10*\nX0Y0D03*\nM02*\n' >> "$1"
}
if [ "$kind" = gerbers ]; then
  plot "$2/board-F_Cu.gtl" Copper,L1,Top
  plot "$2/board-B_Cu.gbl" Copper,L2,Bot
else
  for n in PTH NPTH; do printf 'M48\nMETRIC\n%%\nM30\n' > "$2/board-$n.drl"; done
fi
"#;
        let kicad = p.0.join("bin/kicad-cli");
        std::fs::write(&kicad, script).unwrap();
        std::fs::set_permissions(&kicad, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = egui::Context::default();
        let mut app = app();
        app.kicad_path = kicad.display().to_string();
        let origin = SourceOrigin::Path(board);
        app.load_side(RevSide::Old, origin.clone(), &ctx);
        settle(&mut app);
        let error = app.load_error.clone().unwrap();
        assert!(error.contains("GND on F.Cu"), "{error}");
        assert!(app.can_open_anyway() && app.src_old.is_none());
        draw(&mut app);

        app.load_anyway(&ctx);
        settle(&mut app);
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert!(!app.can_open_anyway());
        match &app.src_old {
            Some(LoadedSource::Board(b)) => {
                assert!(b.warnings[0].contains("GND on F.Cu"), "{:?}", b.warnings);
                assert_eq!(b.board.layers.len(), 4);
            }
            _ => panic!("a board is loaded"),
        }
        // The next load of the same board asks again.
        app.load_side(RevSide::New, origin, &ctx);
        settle(&mut app);
        assert!(app.can_open_anyway() && app.src_new.is_none());
        // Another error takes the offer away.
        app.load_error = Some("something else".into());
        assert!(!app.can_open_anyway());
    }

    use crate::circuitview::testing;

    fn schematic(label: &str, s: &std::sync::Arc<etchy_convert::Schematic>) -> LoadedSource {
        LoadedSource::Schematic(LoadedSchematic {
            label: label.into(),
            schematic: s.clone(),
        })
    }

    /// A comparison of two schematics on screen, with no files behind it.
    fn circuit_app() -> ViewApp {
        let (old, new) = testing::pair();
        let mut app = app();
        app.src_old = Some(schematic("rev1/main.kicad_sch", &old));
        app.src_new = Some(schematic("rev2/main.kicad_sch", &new));
        app.run_now(app.compare_request());
        assert!(app.load_error.is_none(), "{:?}", app.load_error);
        assert!(app.circuit_shown() && !app.picking());
        app
    }

    /// Draw the whole window once, without a screen.
    fn draw(app: &mut ViewApp) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1100.0, 760.0))),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
    }

    #[test]
    fn a_circuit_draws_and_a_board_replaces_it() {
        let mut app = circuit_app();
        draw(&mut app);
        let view = app.circuit.as_mut().unwrap();
        view.looks.open_net = Some("3V3".into());
        draw(&mut app);
        app.active_panel = Some(PanelTab::Settings);
        draw(&mut app);

        let p = Packs::new("after-circuit", &["rev1", "rev2"]);
        app.open_pair(
            p.0.join("rev1"),
            p.0.join("rev2"),
            &egui::Context::default(),
        );
        settle(&mut app);
        assert!(
            !app.circuit_shown() && !app.diff.layers.is_empty(),
            "{:?}",
            app.load_error
        );
    }

    #[test]
    fn swapping_schematics_keeps_the_search() {
        let mut app = circuit_app();
        app.circuit.as_mut().unwrap().looks.search = "u4".into();
        app.run_now(app.swap_request());
        assert_eq!(app.old_label, "rev2/main.kicad_sch");
        let view = app.circuit.as_ref().unwrap();
        assert_eq!(view.looks.search, "u4");
        assert_eq!(view.headline(), "2 net changes, 1 rename, 2 part changes.");
    }

    #[test]
    fn a_failed_schematic_keeps_the_old_view() {
        let ctx = egui::Context::default();
        let mut app = circuit_app();
        app.kicad_path = "/no/such/etchy/kicad-cli".into();
        let gone = SourceOrigin::Path("/no/such/etchy/main.kicad_sch".into());
        app.load_side(RevSide::New, gone, &ctx);
        settle(&mut app);
        // The design's own problem, and not that KiCad is missing as well.
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("new revision") && error.contains("main.kicad_sch"),
            "{error}"
        );
        assert!(!error.contains("kicad-cli"), "{error}");
        assert!(app.circuit_shown());
        assert_eq!(app.new_label, "rev2/main.kicad_sch");
        assert!(app.src_new.as_ref().unwrap().label() == "rev2/main.kicad_sch");

        // A design that can be read needs KiCad.
        let p = Packs::new("needs-kicad", &["rev3"]);
        let design = p.0.join("rev3/main.kicad_sch");
        std::fs::write(&design, r#"(kicad_sch (version 20250114) (uuid "x"))"#).unwrap();
        app.load_side(RevSide::New, SourceOrigin::Path(design), &ctx);
        settle(&mut app);
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("settings") && error.contains("kicad-cli"),
            "{error}"
        );
        assert!(app.circuit_shown());

        // And an Altium project needs a Python with altium_monkey, from its own setting.
        app.altium_python = "/no/such/etchy/python".into();
        let folder = p.0.join("rev3");
        let mut sheet = etchy_convert::testing::Drawing::new();
        sheet.part("R1", "ID", "1k", (0, 0));
        let project = folder.join("main.PrjPcb");
        etchy_convert::testing::write_project(&project, &[("main.SchDoc", &sheet)], "");
        app.load_side(RevSide::New, SourceOrigin::Path(project), &ctx);
        settle(&mut app);
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("Python for Altium in etchy's settings"),
            "{error}"
        );
        assert!(app.circuit_shown());

        // The same when a file on disk changed.
        app.origin_new = Some(SourceOrigin::Path("/no/such/etchy/main.kicad_sch".into()));
        app.reload_in_background(false, true, &ctx);
        settle(&mut app);
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("reload") && error.contains("still shown"),
            "{error}"
        );
        assert!(app.circuit_shown());
    }

    #[test]
    fn watches_every_sheet() {
        let p = Packs::new("sheets", &["design"]);
        let sheet = p.0.join("design/psu.kicad_sch");
        std::fs::write(&sheet, "x").unwrap();
        let (old, _) = testing::pair();
        let mut old = std::sync::Arc::into_inner(old).unwrap();
        old.files = vec![p.0.join("design/main.kicad_sch"), sheet];
        let old = std::sync::Arc::new(old);
        let mut app = app();
        app.src_old = Some(schematic("a", &old));
        app.origin_old = Some(SourceOrigin::Path(old.files[0].clone()));
        app.sync_watchers(&egui::Context::default());
        assert_eq!(app.watch_old.as_ref().unwrap().roots(), old.files);
    }

    #[test]
    fn schematic_against_board_is_refused() {
        let p = Packs::new("mixed", &["rev1"]);
        let (old, _) = testing::pair();
        let mut app = app();
        app.load_side_path(RevSide::New, &p.0.join("rev1"));
        app.src_old = Some(schematic("rev1/main.kicad_sch", &old));
        app.run_now(app.compare_request());
        let error = app.load_error.clone().unwrap();
        assert!(
            error.contains("another schematic") && error.contains("main.kicad_sch"),
            "{error}"
        );
        assert!(app.picking());
        // One on its own asks for a second.
        app.src_new = app.src_old.take();
        let error = single_from_source(app.src_new.as_ref().unwrap()).unwrap_err();
        assert!(error.to_string().contains("open two of them"), "{error}");
    }

    #[test]
    fn dropped_schematics_are_ordered_by_folder() {
        let pair = |a: &str, b: &str| match drop_origins(&[a.into(), b.into()]) {
            DroppedOrigins::Pair { old, new } => (old.label(), new.label()),
            DroppedOrigins::One(_) => panic!("two schematics are a pair"),
        };
        let expected = ("old/m.kicad_sch".to_string(), "new/m.kicad_sch".to_string());
        assert_eq!(pair("/b/new/m.kicad_sch", "/b/old/m.kicad_sch"), expected);
        assert_eq!(pair("/b/old/m.kicad_sch", "/b/new/m.kicad_sch"), expected);
        let one = drop_origins(&["/b/m.kicad_pro".into(), "/b/m.kicad_sch".into()]);
        assert!(matches!(one, DroppedOrigins::One(SourceOrigin::Path(_))));
        let expected = ("old/m.PrjPcb".to_string(), "new/m.PrjPcb".to_string());
        assert_eq!(pair("/b/new/m.PrjPcb", "/b/old/m.PrjPcb"), expected);
        // Of a project and its sheet, the project.
        for files in [
            ["/b/m.SchDoc", "/b/m.PrjPcb"],
            ["/b/m.PrjPcb", "/b/m.SchDoc"],
        ] {
            match drop_origins(&files.map(Into::into)) {
                DroppedOrigins::One(one) => assert_eq!(one.label(), "b/m.PrjPcb"),
                DroppedOrigins::Pair { .. } => panic!("one design"),
            }
        }
    }

    #[test]
    fn dropping_a_job_stops_kicad() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.load_side(
            RevSide::Old,
            SourceOrigin::Path("/no/such/etchy".into()),
            &ctx,
        );
        let cancel = app.jobs[0].cancel.clone();
        assert!(!cancel.is_cancelled());
        app.jobs.clear();
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn a_kicad_inside_either_design_is_refused() {
        let ctx = egui::Context::default();
        // A design that is loaded, and one that another job is still reading.
        let (old, _) = testing::pair();
        let mut old = std::sync::Arc::into_inner(old).unwrap();
        old.folders = vec!["/b/old".into(), "/b/shared".into()];
        let mut app = app();
        app.src_old = Some(schematic("a", &std::sync::Arc::new(old)));
        app.kicad_path = " /opt/kicad-cli ".into();
        app.altium_python = " /opt/python ".into();
        app.load_side(
            RevSide::New,
            SourceOrigin::Path("/b/new/main.kicad_sch".into()),
            &ctx,
        );
        let how = app.load_request(None, None).how;
        assert_eq!(how.find.explicit, Some("/opt/kicad-cli".into()));
        assert_eq!(how.altium_python, Some("/opt/python".into()));
        assert_eq!(
            how.find.forbidden,
            ["/b/old", "/b/shared"].map(std::path::PathBuf::from)
        );
        assert_eq!(
            how.other_designs,
            [std::path::PathBuf::from("/b/new/main.kicad_sch")]
        );
    }
}
