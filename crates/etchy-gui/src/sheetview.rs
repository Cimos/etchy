//! The schematic sheet beside the list of changes, with the marks of the chosen row.
//!
//! KiCad draws the sheets in the background, after the list is on screen. What is marked and
//! where is worked out by plain functions at the top; the drawing is below them. A mark is
//! only drawn where `etchy_circuit::trace` has shown the place to be right, and otherwise a
//! line says why not.

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use etchy_circuit::{clean, trace, Place, RowMarks, Sheet, SideMarks, Sign, Traced};
use etchy_convert::{draw_sheets, Cancel, Schematic};

use super::*;
use crate::drawing::Page;

/// A place on a sheet in mm, from its upper left corner.
type Mm = (f64, f64);

/// One revision, drawn and followed.
#[derive(Default)]
pub(crate) struct Side {
    pub sheets: Vec<Sheet>,
    /// Why nothing on a sheet may be marked, if that is so.
    traced: Vec<Result<Traced, String>>,
    drawings: Vec<Result<Arc<Vec<u8>>, String>>,
    /// Why there are no sheets at all.
    error: Option<String>,
}

/// The same sheet in both revisions, as places in [`Side::sheets`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    pub old: Option<usize>,
    pub new: Option<usize>,
}

pub(crate) struct Drawn {
    old: Side,
    new: Side,
    pairs: Vec<Pair>,
}

impl Side {
    /// Reads the places and has KiCad draw every sheet. An error is kept with what it is
    /// about, so that the other revision can still be shown.
    fn load(schematic: &Schematic, forbidden: &[std::path::PathBuf], cancel: &Cancel) -> Self {
        let sheets = match schematic.sheets() {
            Ok(sheets) => sheets,
            Err(e) => {
                return Self {
                    error: Some(e.to_string()),
                    ..Self::default()
                }
            }
        };
        let traced = trace(&sheets, &schematic.circuit);
        let drawings = match draw_sheets(schematic, &sheets, forbidden, cancel) {
            Ok(drawings) => drawings.into_iter().map(|d| d.svg).collect(),
            Err(e) => vec![Err(e.to_string()); sheets.len()],
        };
        Self {
            sheets,
            traced,
            drawings,
            error: None,
        }
    }
}

impl Drawn {
    fn load(old: &Schematic, new: &Schematic, cancel: &Cancel) -> Self {
        let (old, new) = std::thread::scope(|scope| {
            // KiCad finds no program in a folder of either design.
            let other = scope.spawn(|| Side::load(old, &new.folders, cancel));
            let new = Side::load(new, &old.folders, cancel);
            (other.join().unwrap_or_default(), new)
        });
        let pairs = pair_sheets(&old.sheets, &new.sheets);
        Self { old, new, pairs }
    }
}

/// Which old sheet is which new one: by the id that the design tool stores, then by name and
/// place among the others, then by the most parts in common. In the order of the new design,
/// with those that are only in the old one last.
pub(crate) fn pair_sheets(old: &[Sheet], new: &[Sheet]) -> Vec<Pair> {
    let mut of_new: Vec<Option<usize>> = vec![None; new.len()];
    let mut used = BTreeSet::new();
    let same_id = |o: &Sheet, n: &Sheet| o.id == n.id;
    let same_path = |o: &Sheet, n: &Sheet| (&o.prefix, &o.name) == (&n.prefix, &n.name);
    for same in [&same_id as &dyn Fn(&Sheet, &Sheet) -> bool, &same_path] {
        for (n, sheet) in new.iter().enumerate() {
            if of_new[n].is_none() {
                let found = (0..old.len()).find(|o| !used.contains(o) && same(&old[*o], sheet));
                used.extend(found);
                of_new[n] = found;
            }
        }
    }
    let parts = |sheet: &Sheet| -> BTreeSet<String> {
        sheet.symbols.iter().map(|s| s.part.clone()).collect()
    };
    let old_parts: Vec<_> = old.iter().map(&parts).collect();
    let mut shared = Vec::new();
    for (n, sheet) in new.iter().enumerate().filter(|(n, _)| of_new[*n].is_none()) {
        let own = parts(sheet);
        for o in (0..old.len()).filter(|o| !used.contains(o)) {
            let count = own.intersection(&old_parts[o]).count();
            if count > 0 {
                shared.push((std::cmp::Reverse(count), n, o));
            }
        }
    }
    shared.sort_unstable();
    for (_, n, o) in shared {
        if of_new[n].is_none() && used.insert(o) {
            of_new[n] = Some(o);
        }
    }
    let both = of_new.iter().enumerate().map(|(n, o)| Pair {
        old: *o,
        new: Some(n),
    });
    let gone = (0..old.len()).filter(|o| !used.contains(o)).map(|o| Pair {
        old: Some(o),
        new: None,
    });
    both.chain(gone).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Ring {
    at: Mm,
    sign: Sign,
    hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    min: Mm,
    max: Mm,
    sign: Sign,
}

/// What the chosen row marks on one sheet of one revision.
#[derive(Clone, Debug, Default, PartialEq)]
struct OnSheet {
    rings: Vec<Ring>,
    frames: Vec<Frame>,
    wires: Vec<Vec<Mm>>,
    /// What could not be marked, and why.
    lines: Vec<String>,
}

impl OnSheet {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The sheet that shows most of the change is shown first. Lost and gained pins count
    /// before parts, and those before a wire.
    fn weight(&self) -> (usize, usize, usize, usize) {
        let (rings, frames) = (self.rings.len(), self.frames.len());
        (rings, frames, self.lines.len(), self.wires.len())
    }

    /// The changed pins and parts.
    fn changes(&self) -> impl Iterator<Item = Mm> + '_ {
        let rings = self.rings.iter().map(|ring| ring.at);
        rings.chain(self.frames.iter().flat_map(|f| [f.min, f.max]))
    }
}

/// What to bring into view, the same for both revisions. Wires only count if nothing else is
/// marked in either, since a net can go all over the sheet.
fn points(old: &OnSheet, new: &OnSheet) -> Vec<Mm> {
    let changes: Vec<Mm> = old.changes().chain(new.changes()).collect();
    if changes.is_empty() {
        let wires = old.wires.iter().chain(&new.wires);
        return wires.flatten().copied().collect();
    }
    changes
}

/// Marks on one sheet, only at places that are known to be right.
fn on_sheet(side: &Side, n: usize, marks: &SideMarks) -> OnSheet {
    let sheet = &side.sheets[n];
    let mm = |p: (i64, i64)| {
        (
            p.0 as f64 / sheet.units_per_mm,
            p.1 as f64 / sheet.units_per_mm,
        )
    };
    let mut out = OnSheet::default();
    let has = |part: &str| sheet.symbols.iter().any(|s| s.part == part);
    let traced = match &side.traced[n] {
        Ok(traced) => traced,
        Err(why) => {
            let pins = marks.pins.iter().map(|m| m.pin.part.as_str());
            let parts = marks.parts.iter().map(|(part, _)| part.as_str());
            if pins.chain(parts).any(has) {
                out.lines
                    .push(clean(&format!("Nothing is marked on this sheet: {why}")));
            }
            return out;
        }
    };
    let frame = |n: usize, sign| {
        let symbol = &sheet.symbols[n];
        Frame {
            min: mm(symbol.min),
            max: mm(symbol.max),
            sign,
        }
    };
    for mark in &marks.pins {
        match traced.place(&mark.pin, &mark.net) {
            Place::Proven(spots) => out.rings.extend(spots.iter().map(|spot| Ring {
                at: mm(spot.at),
                sign: mark.sign,
                hidden: spot.hidden,
            })),
            Place::Unproven { symbol } => {
                let frame = frame(symbol, mark.sign);
                if !out.frames.contains(&frame) {
                    out.frames.push(frame);
                }
                let (part, number) = (&mark.pin.part, &mark.pin.number);
                let line = format!("Pin {number} of {part} could not be placed for certain");
                out.lines.push(clean(&line));
            }
            Place::Absent => {}
        }
    }
    for (part, sign) in &marks.parts {
        let symbols = sheet.symbols.iter().enumerate();
        let own = symbols.filter(|(_, s)| s.part == *part);
        out.frames.extend(own.map(|(n, _)| frame(n, *sign)));
    }
    for net in &marks.nets {
        let wires = traced.wires(net).into_iter();
        out.wires
            .extend(wires.map(|w| sheet.wires[w].iter().map(|p| mm(*p)).collect()));
    }
    for below in &sheet.sub_sheets {
        let path = format!("{}{}/", sheet.prefix, below.name);
        if marks.sheets.contains(&path) {
            out.frames.push(Frame {
                min: mm(below.min),
                max: mm(below.max),
                sign: Sign::Changed,
            });
        }
    }
    out
}

/// The parts of a row that are on no sheet of this revision, in words.
fn missing(side: &Side, marks: &SideMarks) -> Vec<String> {
    let pins = marks.pins.iter().map(|m| m.pin.part.as_str());
    let parts: BTreeSet<&str> = pins
        .chain(marks.parts.iter().map(|(p, _)| p.as_str()))
        .collect();
    let symbols = side.sheets.iter().flat_map(|sheet| &sheet.symbols);
    let drawn: BTreeSet<&str> = symbols.map(|s| s.part.as_str()).collect();
    let gone = parts.difference(&drawn);
    gone.map(|part| clean(&format!("{part} is on no sheet that etchy can show")))
        .collect()
}

/// The sheets that have something of this row, as places in [`Drawn::pairs`], and which of
/// them to show first.
fn sheets_with_marks(drawn: &Drawn, marks: &RowMarks) -> (Vec<usize>, usize) {
    let mut found = Vec::new();
    for (n, pair) in drawn.pairs.iter().enumerate() {
        let of = |side, sheet: Option<usize>, marks| {
            sheet.map(|s| on_sheet(side, s, marks)).unwrap_or_default()
        };
        let old = of(&drawn.old, pair.old, &marks.old);
        let new = of(&drawn.new, pair.new, &marks.new);
        if !old.is_empty() || !new.is_empty() {
            let (o, n2) = (old.weight(), new.weight());
            let weight = (o.0 + n2.0, o.1 + n2.1, o.2 + n2.2, o.3 + n2.3);
            found.push((n, weight));
        }
    }
    let mut first = 0;
    for (at, (_, weight)) in found.iter().enumerate() {
        if *weight > found[first].1 {
            first = at;
        }
    }
    (found.into_iter().map(|(n, _)| n).collect(), first)
}

/// The least that is shown of a sheet, so that one pin is seen with what is around it.
const LEAST_MM: f64 = 60.0;
const MARGIN_MM: f64 = 15.0;

/// The part of a sheet with these points and some space around them.
fn frame_of(points: &[Mm]) -> Option<(Mm, Mm)> {
    let first = *points.first()?;
    let (min, max) = points.iter().fold((first, first), |(min, max), p| {
        (
            (min.0.min(p.0), min.1.min(p.1)),
            (max.0.max(p.0), max.1.max(p.1)),
        )
    });
    let side = |min: f64, max: f64| {
        let half = ((max - min) / 2.0 + MARGIN_MM).max(LEAST_MM / 2.0);
        let middle = (min + max) / 2.0;
        (middle - half, middle + half)
    };
    let (x, y) = (side(min.0, max.0), side(min.1, max.1));
    Some(((x.0, y.0), (x.1, y.1)))
}

/// A part of a sheet to be drawn at a size.
struct Want {
    key: (bool, usize),
    /// All of the sheet, to be under the part on screen.
    is_whole: bool,
    min: Mm,
    max: Mm,
    pixels: [u32; 2],
}

struct Got {
    key: (bool, usize),
    is_whole: bool,
    min: Mm,
    max: Mm,
    image: Result<egui::ColorImage, String>,
}

/// The colour of the sheet, as in KiCad's own light theme. Its lines are made for it, so it
/// stays light in the dark theme.
const PAPER: Color32 = Color32::from_rgb(245, 244, 239);

/// Sheets kept ready to be drawn. One of the largest takes some 100 MB.
const PAGES_KEPT: usize = 4;

/// Pictures of sheets that are kept: those on screen, and the last few before them. Each is
/// some 10 MB, and a design can have hundreds of sheets.
const PICTURES_KEPT: usize = 8;

/// Draws parts of sheets until nobody asks any more. Only the last part of each sheet that
/// was asked for counts, so that a quick zoom doesn't queue up.
fn draw_parts(drawn: &Drawn, wants: &Receiver<Want>, got: &Sender<Got>, ctx: &egui::Context) {
    let mut pages: Vec<((bool, usize), Result<Page, String>)> = Vec::new();
    while let Ok(first) = wants.recv() {
        let mut waiting = vec![first];
        while let Ok(next) = wants.try_recv() {
            waiting.retain(|want| (want.key, want.is_whole) != (next.key, next.is_whole));
            waiting.push(next);
        }
        // First what is on screen.
        waiting.sort_by_key(|want| want.is_whole);
        for want in waiting {
            let at = pages.iter().position(|(key, _)| *key == want.key);
            let page = match at {
                Some(at) => pages.remove(at),
                None => {
                    let (is_new, n) = want.key;
                    let side = if is_new { &drawn.new } else { &drawn.old };
                    let page = side.drawings[n].clone().and_then(|svg| {
                        Page::parse(&svg, side.sheets[n].page).map_err(|e| format!("{e:#}"))
                    });
                    (want.key, page)
                }
            };
            let image = match &page.1 {
                Ok(page) => page
                    .render(want.min, want.max, want.pixels, PAPER)
                    .map_err(|e| format!("{e:#}")),
                Err(e) => Err(e.clone()),
            };
            pages.push(page);
            if pages.len() > PAGES_KEPT {
                drop(pages.remove(0));
            }
            let Want {
                key,
                is_whole,
                min,
                max,
                ..
            } = want;
            if got
                .send(Got {
                    key,
                    is_whole,
                    min,
                    max,
                    image,
                })
                .is_err()
            {
                return;
            }
            ctx.request_repaint();
        }
    }
}

/// A picture on the graphics card and the part of the sheet it has.
struct Picture {
    texture: egui::TextureHandle,
    min: Mm,
    max: Mm,
}

/// The pictures of one sheet: all of it, and the part on screen in full detail.
#[derive(Default)]
struct Pictures {
    whole: Option<Picture>,
    part: Option<Picture>,
    error: Option<String>,
    asked_whole: bool,
    /// The part last asked for.
    asked: Option<(Mm, Mm, [u32; 2])>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    middle: Mm,
    /// Points on screen for each mm.
    scale: f64,
}

impl View {
    fn on_screen(&self, at: Mm, rect: Rect) -> Pos2 {
        let middle = rect.center();
        Pos2::new(
            middle.x + ((at.0 - self.middle.0) * self.scale) as f32,
            middle.y + ((at.1 - self.middle.1) * self.scale) as f32,
        )
    }

    fn on_sheet(&self, at: Pos2, rect: Rect) -> Mm {
        let from = at - rect.center();
        (
            self.middle.0 + f64::from(from.x) / self.scale,
            self.middle.1 + f64::from(from.y) / self.scale,
        )
    }

    /// Shows all of an area.
    fn of((min, max): (Mm, Mm), size: egui::Vec2) -> Self {
        let scale = |pixels: f32, mm: f64| f64::from(pixels.max(1.0)) / mm.max(1e-3);
        let (x, y) = (scale(size.x, max.0 - min.0), scale(size.y, max.1 - min.1));
        Self {
            middle: ((min.0 + max.0) / 2.0, (min.1 + max.1) / 2.0),
            scale: x.min(y).clamp(SCALES.0, SCALES.1),
        }
    }

    /// The same place stays under the pointer.
    fn zoom(&mut self, by: f64, at: Pos2, rect: Rect) {
        let before = self.on_sheet(at, rect);
        self.scale = (self.scale * by).clamp(SCALES.0, SCALES.1);
        let after = self.on_sheet(at, rect);
        self.middle.0 += before.0 - after.0;
        self.middle.1 += before.1 - after.1;
    }
}

/// From a large sheet in a small window to a pin that fills it.
const SCALES: (f64, f64) = (0.2, 200.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Halves {
    Old,
    New,
    #[default]
    Both,
}

/// The sheets of one comparison. It goes when the list goes, and what is still being drawn
/// for it then goes too.
#[derive(Default)]
pub(crate) struct SheetView {
    pub open: bool,
    pub halves: Halves,
    /// The drawing is shown a little paler than the marks.
    pub plain: bool,
    loading: Option<Receiver<Drawn>>,
    cancel: Cancel,
    stopped: Option<String>,
    drawn: Option<Arc<Drawn>>,
    wants: Option<Sender<Want>>,
    got: Option<Receiver<Got>>,
    marks: RowMarks,
    /// The sheets to step through, and which one is shown.
    sheets: Vec<usize>,
    at: usize,
    /// `None` until the size of the pane is known, and then it shows the marks.
    view: Option<View>,
    moved: Option<Instant>,
    pictures: HashMap<(bool, usize), Pictures>,
    /// The keys of `pictures`, with the one shown last at the end.
    recent: Vec<(bool, usize)>,
    /// Keys are typed somewhere else, so F is not for the sheet.
    pub typing: bool,
}

impl Drop for SheetView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl SheetView {
    /// Starts to have the sheets drawn, once.
    pub fn start(&mut self, old: &Arc<Schematic>, new: &Arc<Schematic>, ctx: &egui::Context) {
        if self.loading.is_some() || self.drawn.is_some() || self.stopped.is_some() {
            return;
        }
        let (send, receive) = channel();
        self.cancel = Cancel::default();
        let (old, new, cancel) = (old.clone(), new.clone(), self.cancel.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Nobody listens if the list is gone by then.
            let _ = send.send(Drawn::load(&old, &new, &cancel));
            ctx.request_repaint();
        });
        self.loading = Some(receive);
    }

    /// Stops the drawing, and waits until its programs and their folders are gone. The
    /// program ends after this, and would leave them behind.
    pub fn stop(&mut self, limit: Duration) {
        self.cancel.cancel();
        if let Some(loading) = self.loading.take() {
            let _ = loading.recv_timeout(limit);
        }
    }

    /// Shows what a row marks.
    pub fn show(&mut self, marks: RowMarks) {
        self.open = true;
        self.marks = marks;
        self.find_sheets();
    }

    fn find_sheets(&mut self) {
        (self.sheets, self.at) = match &self.drawn {
            Some(drawn) => sheets_with_marks(drawn, &self.marks),
            None => (vec![], 0),
        };
        self.view = None;
    }

    /// Takes what the threads have finished.
    fn receive(&mut self, ctx: &egui::Context) {
        match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok(drawn)) => self.take(drawn, ctx),
            Some(Err(TryRecvError::Disconnected)) => {
                self.loading = None;
                self.stopped = Some("The sheets could not be drawn".into());
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let Some(got) = &self.got else { return };
        while let Ok(Got {
            key,
            is_whole,
            min,
            max,
            image,
        }) = got.try_recv()
        {
            // Its sheet can have been left long ago.
            let Some(pictures) = self.pictures.get_mut(&key) else {
                continue;
            };
            match image {
                Ok(image) => {
                    let name = format!("sheet {key:?}");
                    let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
                    let picture = Picture { texture, min, max };
                    let is_asked = pictures.asked.is_some_and(|(a, b, _)| (a, b) == (min, max));
                    match (is_whole, is_asked) {
                        (true, _) => pictures.whole = Some(picture),
                        (false, true) => pictures.part = Some(picture),
                        // An older wish that has been overtaken.
                        (false, false) => {}
                    }
                }
                Err(e) => pictures.error = Some(e),
            }
        }
    }

    fn take(&mut self, drawn: Drawn, ctx: &egui::Context) {
        self.loading = None;
        let drawn = Arc::new(drawn);
        let (want, wants) = channel();
        let (send, got) = channel();
        let (for_thread, ctx) = (drawn.clone(), ctx.clone());
        std::thread::spawn(move || draw_parts(&for_thread, &wants, &send, &ctx));
        (self.wants, self.got) = (Some(want), Some(got));
        self.drawn = Some(drawn);
        self.find_sheets();
    }

    /// The pane. Returns whether it is still open.
    pub fn ui(&mut self, ui: &mut egui::Ui, (added, removed): (Color32, Color32)) {
        self.receive(ui.ctx());
        let mut step = 0;
        ui.horizontal(|ui| {
            for (halves, name) in [
                (Halves::Old, "Old"),
                (Halves::New, "New"),
                (Halves::Both, "Side by side"),
            ] {
                if ui.selectable_label(self.halves == halves, name).clicked() {
                    self.halves = halves;
                    self.view = None;
                }
            }
            ui.separator();
            if let Some(pair) = self.pair() {
                ui.label(egui::RichText::new(self.title(pair)).strong());
            }
            if self.sheets.len() > 1 {
                let back = ui.add_enabled(self.at > 0, egui::Button::new("<"));
                ui.label(format!("{} of {}", self.at + 1, self.sheets.len()));
                let on = self.at + 1 < self.sheets.len();
                let on = ui.add_enabled(on, egui::Button::new(">"));
                step = i32::from(on.on_hover_text("Next sheet with marks").clicked())
                    - i32::from(back.on_hover_text("Previous sheet with marks").clicked());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Esc").clicked() {
                    self.open = false;
                }
                ui.toggle_value(&mut self.plain, "Full colour")
                    .on_hover_text("Draw the sheet as strong as the marks");
            });
        });
        if step != 0 {
            self.at = self.at.saturating_add_signed(step as isize);
            self.view = None;
        }
        if let Some(why) = &self.stopped {
            ui.label(why);
            return;
        }
        if self.drawn.is_none() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Drawing the sheets...");
                if ui.button("Cancel").clicked() {
                    self.cancel.cancel();
                    self.loading = None;
                    self.stopped = Some("The sheets were not drawn: cancelled".into());
                }
            });
            return;
        }
        let shown = match self.halves {
            Halves::Old => &[RevSide::Old][..],
            Halves::New => &[RevSide::New],
            Halves::Both => &[RevSide::Old, RevSide::New],
        };
        let gap = 6.0;
        let count = shown.len() as f32;
        let width = (ui.available_width() - gap * (count - 1.0)) / count;
        let size = egui::vec2(width.max(50.0), ui.available_height().max(50.0));
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for side in shown {
                ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_min_size(size);
                    self.half(ui, *side, (added, removed));
                });
            }
        });
    }

    fn pair(&self) -> Option<Pair> {
        let drawn = self.drawn.as_ref()?;
        drawn.pairs.get(*self.sheets.get(self.at)?).copied()
    }

    /// The larger width and height of the sheets on screen, since both halves have one view.
    fn page_of_both(&self, drawn: &Drawn) -> Option<Mm> {
        let pair = self.pair()?;
        let old = pair.old.filter(|_| self.halves != Halves::New);
        let new = pair.new.filter(|_| self.halves != Halves::Old);
        let old = old.and_then(|n| drawn.old.sheets[n].page);
        let new = new.and_then(|n| drawn.new.sheets[n].page);
        let larger = |a: Mm, b: Mm| (a.0.max(b.0), a.1.max(b.1));
        old.into_iter().chain(new).reduce(larger)
    }

    /// The name of the sheet, and the old one too if it had another.
    fn title(&self, pair: Pair) -> String {
        let Some(drawn) = &self.drawn else {
            return String::new();
        };
        let old = pair.old.map(|n| clean(&drawn.old.sheets[n].name));
        let new = pair.new.map(|n| clean(&drawn.new.sheets[n].name));
        match (old, new) {
            (Some(old), Some(new)) if old != new => format!("{new} (was {old})"),
            (old, new) => new.or(old).unwrap_or_default(),
        }
    }

    /// One revision of the sheet that is shown.
    fn half(&mut self, ui: &mut egui::Ui, which: RevSide, colors: (Color32, Color32)) {
        let Some(drawn) = self.drawn.clone() else {
            return;
        };
        let is_new = which == RevSide::New;
        let (side, marks) = match which {
            RevSide::Old => (&drawn.old, &self.marks.old),
            RevSide::New => (&drawn.new, &self.marks.new),
        };
        let sheet = self
            .pair()
            .and_then(|pair| if is_new { pair.new } else { pair.old });
        let on = sheet.map(|n| on_sheet(side, n, marks));

        let word = if is_new { "NEW" } else { "OLD" };
        ui.label(egui::RichText::new(word).small().strong().weak());
        let mut lines = Vec::new();
        lines.extend(side.error.clone().map(|e| clean(&e)));
        lines.extend(marks.note.clone());
        if side.error.is_none() {
            lines.extend(missing(side, marks));
        }
        lines.extend(sheet.and_then(|n| side.sheets[n].note.clone()));
        lines.extend(on.iter().flat_map(|on| on.lines.iter().cloned()));
        // Without any sheets the reason is there already.
        if sheet.is_none() && side.error.is_none() && self.pair().is_some() {
            lines.push("This sheet is not in this revision".into());
        }
        // A row can stand for hundreds of pins.
        const MOST_LINES: usize = 4;
        let more = lines.len().saturating_sub(MOST_LINES);
        for line in lines.iter().take(MOST_LINES) {
            ui.add(egui::Label::new(line).wrap());
        }
        if more > 0 {
            let rest = lines[MOST_LINES..]
                .iter()
                .take(30)
                .cloned()
                .collect::<Vec<_>>();
            ui.label(format!("and {more} more"))
                .on_hover_text(rest.join("\n"));
        }
        let (Some(n), Some(on)) = (sheet, on) else {
            return;
        };

        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if rect.width() < 10.0 || rect.height() < 10.0 {
            return;
        }
        let page = side.sheets[n].page.unwrap_or((297.0, 210.0));
        let all = ((0.0, 0.0), page);
        let whole = ((0.0, 0.0), self.page_of_both(&drawn).unwrap_or(page));
        let mut view = match self.view {
            Some(view) => view,
            None => {
                // Both halves show the same place, with the marks of both.
                let pair = self.pair();
                let of = |side: &Side, n: Option<usize>, marks: &SideMarks| {
                    n.map(|n| on_sheet(side, n, marks)).unwrap_or_default()
                };
                let old = of(&drawn.old, pair.and_then(|p| p.old), &self.marks.old);
                let new = of(&drawn.new, pair.and_then(|p| p.new), &self.marks.new);
                let points = points(&old, &new);
                View::of(frame_of(&points).unwrap_or(whole), rect.size())
            }
        };
        let before = view;
        if response.dragged() {
            let by = response.drag_delta();
            view.middle.0 -= f64::from(by.x) / view.scale;
            view.middle.1 -= f64::from(by.y) / view.scale;
        }
        if let Some(at) = response.hover_pos() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let by = f64::from(pinch) * (f64::from(scroll) / 400.0).exp();
            if (by - 1.0).abs() > 1e-4 {
                view.zoom(by, at, rect);
            }
        }
        let fit = !self.typing && ui.input(|i| i.key_pressed(egui::Key::F));
        if fit || response.double_clicked() {
            view = View::of(whole, rect.size());
        }
        if self.view.is_none() || before != view {
            self.moved = Some(Instant::now());
        }
        self.view = Some(view);

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
        let sheet_rect =
            Rect::from_two_pos(view.on_screen(all.0, rect), view.on_screen(all.1, rect));
        painter.rect_filled(sheet_rect, 0.0, PAPER);
        self.pictures_ui(ui, &painter, (is_new, n), rect, page);
        if !self.plain {
            painter.rect_filled(sheet_rect, 0.0, PAPER.gamma_multiply(0.3));
        }
        draw_marks(&painter, &view, rect, &on, colors);
        painter.rect_stroke(rect, 0.0, ui.visuals().window_stroke, StrokeKind::Inside);
    }

    /// Draws what is there of a sheet and asks for what is not.
    fn pictures_ui(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        key: (bool, usize),
        rect: Rect,
        page: Mm,
    ) {
        /// How long the sheet has to stand still before it is drawn again.
        const SETTLE: Duration = Duration::from_millis(150);
        const WHOLE: f64 = 1400.0;
        let (Some(view), Some(wants)) = (self.view, &self.wants) else {
            return;
        };
        self.recent.retain(|other| *other != key);
        self.recent.push(key);
        if self.recent.len() > PICTURES_KEPT {
            self.pictures.remove(&self.recent.remove(0));
        }
        let pictures = self.pictures.entry(key).or_default();
        if !pictures.asked_whole {
            pictures.asked_whole = true;
            let scale = WHOLE / page.0.max(page.1).max(1.0);
            let pixels = [page.0, page.1].map(|side| (side * scale).ceil() as u32);
            let (min, max) = ((0.0, 0.0), page);
            let _ = wants.send(Want {
                key,
                is_whole: true,
                min,
                max,
                pixels,
            });
        }
        if let Some(error) = &pictures.error {
            let text = format!("This sheet can't be shown: {error}");
            let ink = Color32::from_rgb(90, 20, 20);
            let font = egui::FontId::proportional(14.0);
            let shown = painter.layout(clean(&text), font, ink, rect.width() - 24.0);
            painter.galley(rect.min + egui::vec2(12.0, 12.0), shown, ink);
            return;
        }

        // The part of the sheet that is on screen, on whole pixels.
        let (a, b) = (view.on_sheet(rect.min, rect), view.on_sheet(rect.max, rect));
        let min = (a.0.max(0.0), a.1.max(0.0));
        let max = (b.0.min(page.0), b.1.min(page.1));
        if max.0 > min.0 && max.1 > min.1 {
            let per_mm = view.scale * f64::from(ui.ctx().pixels_per_point());
            let side = |from: f64, to: f64| ((to - from) * per_mm).round().max(1.0) as u32;
            let pixels = [side(min.0, max.0), side(min.1, max.1)];
            let wish = (min, max, pixels);
            if pictures.asked != Some(wish) {
                let still = self.moved.map_or(SETTLE, |moved| moved.elapsed());
                // The first look at a sheet need not wait.
                if still >= SETTLE || pictures.asked.is_none() {
                    pictures.asked = Some(wish);
                    let _ = wants.send(Want {
                        key,
                        is_whole: false,
                        min,
                        max,
                        pixels,
                    });
                } else {
                    ui.ctx().request_repaint_after(SETTLE - still);
                }
            }
        }
        for picture in [&pictures.whole, &pictures.part].into_iter().flatten() {
            let at = Rect::from_two_pos(
                view.on_screen(picture.min, rect),
                view.on_screen(picture.max, rect),
            );
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(picture.texture.id(), at, uv, Color32::WHITE);
        }
    }
}

/// Rings, frames and tinted wires. Each has its sign too, so nothing depends on seeing a
/// colour.
fn draw_marks(
    painter: &egui::Painter,
    view: &View,
    rect: Rect,
    on: &OnSheet,
    (added, removed): (Color32, Color32),
) {
    // The paper is light in both themes, and the colours of the list are made for dark.
    let on_paper = |c: Color32| {
        let darker = |v: u8| (f32::from(v) * 0.72) as u8;
        Color32::from_rgb(darker(c.r()), darker(c.g()), darker(c.b()))
    };
    let color = |sign| {
        on_paper(match sign {
            Sign::Lost => removed,
            Sign::Gained => added,
            Sign::Changed => C_COPPER,
        })
    };
    let glyph = |sign| match sign {
        Sign::Lost => "-",
        Sign::Gained => "+",
        Sign::Changed => "~",
    };
    let wire = Stroke::new((view.scale * 0.9).clamp(3.0, 12.0) as f32, {
        on_paper(C_COPPER).gamma_multiply(0.45)
    });
    for points in &on.wires {
        let points: Vec<Pos2> = points.iter().map(|p| view.on_screen(*p, rect)).collect();
        painter.add(Shape::line(points, wire));
    }
    let badge = |at: Pos2, sign, more: &str| {
        let text = format!("{}{more}", glyph(sign));
        let font = egui::FontId::monospace(15.0);
        let shown = painter.layout_no_wrap(text, font, Color32::WHITE);
        let area = Rect::from_center_size(at, shown.size() + egui::vec2(8.0, 2.0));
        painter.rect_filled(area, 4.0, color(sign));
        painter.galley(area.center() - shown.size() / 2.0, shown, Color32::WHITE);
    };
    for frame in &on.frames {
        let area = Rect::from_two_pos(
            view.on_screen(frame.min, rect),
            view.on_screen(frame.max, rect),
        );
        let area = area.expand((view.scale * 1.5).clamp(4.0, 14.0) as f32);
        painter.rect_stroke(
            area,
            4.0,
            Stroke::new(2.5_f32, color(frame.sign)),
            StrokeKind::Outside,
        );
        badge(area.left_top(), frame.sign, "");
    }
    for ring in &on.rings {
        let at = view.on_screen(ring.at, rect);
        let radius = (view.scale * 1.4).clamp(8.0, 22.0) as f32;
        painter.circle_stroke(at, radius, Stroke::new(3.0_f32, color(ring.sign)));
        let more = if ring.hidden { " hidden pin" } else { "" };
        badge(at + egui::vec2(radius, -radius), ring.sign, more);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use etchy_circuit::{
        Circuit, NameKind, Net, Part, Pin, PinMark, PlacedName, PlacedPin, PlacedSheet,
        PlacedSymbol,
    };

    /// A sheet with two-pin parts one above the other, 10 mm apart, and a label on each pin.
    /// Parts are `("R1", "A", "B")` with the nets of their pins.
    fn sheet(id: &str, name: &str, parts: &[(&str, &str, &str)]) -> Sheet {
        let mut sheet = Sheet {
            id: id.into(),
            name: name.into(),
            page: Some((297.0, 210.0)),
            units_per_mm: 10.0,
            ..Sheet::default()
        };
        for ((part, a, b), y) in parts.iter().zip((100..).step_by(100)) {
            let places = [(a, (1000, y)), (b, (1100, y))];
            sheet.symbols.push(PlacedSymbol {
                part: part.to_string(),
                min: (1000, y - 10),
                max: (1100, y + 10),
                pins: (places.iter().zip(["1", "2"]))
                    .map(|((_, at), number)| PlacedPin {
                        number: number.into(),
                        at: *at,
                        ..PlacedPin::default()
                    })
                    .collect(),
            });
            for (net, at) in places {
                sheet.wires.push(vec![at, (at.0, y + 30)]);
                sheet.names.push(PlacedName {
                    text: net.to_string(),
                    at: (at.0, y + 30),
                    kind: NameKind::Global,
                    ..PlacedName::default()
                });
            }
        }
        sheet
    }

    fn side(sheets: Vec<Sheet>) -> Side {
        let mut nets: std::collections::BTreeMap<String, Net> = Default::default();
        let mut parts = Vec::new();
        for symbol in sheets.iter().flat_map(|sheet| &sheet.symbols) {
            parts.push(Part {
                designator: symbol.part.clone(),
                pins: [("1".into(), String::new()), ("2".into(), String::new())].into(),
                ..Part::default()
            });
        }
        for sheet in &sheets {
            for (symbol, names) in sheet.symbols.iter().zip(sheet.names.chunks(2)) {
                for (pin, name) in symbol.pins.iter().zip(names) {
                    let net = nets.entry(name.text.clone()).or_insert_with(|| Net {
                        name: name.text.clone(),
                        auto_named: false,
                        pins: BTreeSet::new(),
                    });
                    net.pins
                        .insert(Pin::new(symbol.part.as_str(), pin.number.as_str()));
                }
            }
        }
        let circuit = Circuit::new(parts, nets.into_values().collect()).unwrap();
        let traced = trace(&sheets, &circuit);
        let drawings = vec![Err("not drawn".to_string()); sheets.len()];
        Side {
            sheets,
            traced,
            drawings,
            error: None,
        }
    }

    fn drawn(old: Vec<Sheet>, new: Vec<Sheet>) -> Drawn {
        let pairs = pair_sheets(&old, &new);
        Drawn {
            old: side(old),
            new: side(new),
            pairs,
        }
    }

    fn pins(sign: Sign, net: &str, pins: &[(&str, &str)]) -> SideMarks {
        let pins = pins.iter().map(|(part, number)| PinMark {
            pin: Pin::new(*part, *number),
            sign,
            net: net.into(),
        });
        SideMarks {
            pins: pins.collect(),
            nets: vec![net.into()],
            ..SideMarks::default()
        }
    }

    fn pair(old: Option<usize>, new: Option<usize>) -> Pair {
        Pair { old, new }
    }

    #[test]
    fn sheets_pair_by_id_then_name_then_parts() {
        let r = |names: &[&'static str]| -> Vec<(&'static str, &'static str, &'static str)> {
            names.iter().map(|n| (*n, "A", "B")).collect()
        };
        let old = [
            sheet("1", "Power", &r(&["R1"])),
            sheet("2", "MCU", &r(&["R2"])),
            sheet("3", "Sensors", &r(&["R3", "R4", "R5"])),
            sheet("4", "Gone", &r(&["R6"])),
        ];
        let new = [
            sheet("9", "Radio", &r(&["R9"])),
            // Its id is that of the old MCU sheet, whatever it is called now.
            sheet("2", "Power", &r(&["R2"])),
            sheet("7", "Inputs", &r(&["R4", "R5", "R1"])),
        ];
        let found = pair_sheets(&old, &new);
        assert_eq!(
            found,
            [
                pair(None, Some(0)),
                pair(Some(1), Some(1)),
                pair(Some(2), Some(2)),
                pair(Some(0), None),
                pair(Some(3), None),
            ]
        );
        // The same name with a new id, as after a sheet was made again.
        let again = [sheet("8", "MCU", &r(&["R9"]))];
        assert_eq!(pair_sheets(&old, &again)[0], pair(Some(1), Some(0)));
        assert_eq!(pair_sheets(&[], &[]), []);
    }

    #[test]
    fn a_moved_pin_is_ringed_where_it_is() {
        let drawn = drawn(
            vec![sheet("1", "", &[("R1", "A", "B"), ("R2", "A", "B")])],
            vec![sheet("1", "", &[("R1", "A", "C"), ("R2", "A", "B")])],
        );
        let on = on_sheet(&drawn.old, 0, &pins(Sign::Lost, "B", &[("R1", "2")]));
        assert_eq!(on.rings.len(), 1);
        assert_eq!(on.rings[0].at, (110.0, 10.0));
        assert_eq!(on.wires.len(), 2);
        assert!(on.frames.is_empty() && on.lines.is_empty());
    }

    #[test]
    fn a_pin_without_proof_gets_a_frame_and_a_line() {
        let mut side = side(vec![sheet("1", "", &[("R1", "A", "B"), ("R2", "A", "B")])]);
        // The label of the other net at its place.
        let on = on_sheet(
            &side,
            0,
            &pins(Sign::Gained, "C", &[("R1", "1"), ("R1", "2")]),
        );
        assert!(on.rings.is_empty());
        assert_eq!(on.frames.len(), 1);
        assert_eq!(on.lines[0], "Pin 1 of R1 could not be placed for certain");
        assert_eq!(on.lines.len(), 2);
        // A sheet that does not agree with the nets has no marks, and says so.
        side.traced[0] = Err("R1.1 and R2.2 meet".into());
        let on = on_sheet(&side, 0, &pins(Sign::Lost, "A", &[("R1", "1")]));
        assert!(on.rings.is_empty() && on.frames.is_empty() && on.wires.is_empty());
        assert_eq!(
            on.lines,
            ["Nothing is marked on this sheet: R1.1 and R2.2 meet"]
        );
        // Nor does it say anything about a part that is elsewhere.
        assert!(on_sheet(&side, 0, &pins(Sign::Lost, "A", &[("R7", "1")])).is_empty());
    }

    #[test]
    fn the_sheet_with_most_of_the_change_comes_first() {
        let make = || {
            vec![
                sheet("1", "One", &[("R1", "A", "B")]),
                sheet("2", "Two", &[("R2", "A", "B"), ("R3", "A", "B")]),
                sheet("3", "Three", &[("R4", "X", "Y")]),
            ]
        };
        let drawn = drawn(make(), make());
        let marks = RowMarks {
            old: pins(Sign::Lost, "A", &[("R1", "1"), ("R2", "1"), ("R3", "1")]),
            new: SideMarks::default(),
        };
        assert_eq!(sheets_with_marks(&drawn, &marks), (vec![0, 1], 1));
        assert_eq!(sheets_with_marks(&drawn, &RowMarks::default()), (vec![], 0));
        let gone = SideMarks {
            parts: vec![("R9".into(), Sign::Lost)],
            ..SideMarks::default()
        };
        assert_eq!(
            missing(&drawn.old, &gone),
            ["R9 is on no sheet that etchy can show"]
        );
    }

    #[test]
    fn a_net_with_500_pins_rings_only_the_changed_ones() {
        let names: Vec<String> = (0..500).map(|n| format!("R{n}")).collect();
        let parts: Vec<_> = names.iter().map(|n| (n.as_str(), "GND", "B")).collect();
        let side = side(vec![sheet("1", "", &parts)]);
        let on = on_sheet(
            &side,
            0,
            &pins(Sign::Gained, "GND", &[("R7", "1"), ("R400", "1")]),
        );
        assert_eq!(on.rings.len(), 2);
        // The view goes to them, also if the other revision has only the wires.
        let wires = OnSheet {
            wires: on.wires.clone(),
            ..OnSheet::default()
        };
        assert_eq!(points(&wires, &on).len(), 2);
        assert_eq!(points(&wires, &OnSheet::default()).len(), 1000);
        assert_eq!(on.wires.len(), 500);
    }

    #[test]
    fn a_renamed_sheet_is_framed_on_the_one_above() {
        let mut top = sheet("1", "", &[("R1", "A", "B")]);
        top.prefix = "/".into();
        top.sub_sheets.push(PlacedSheet {
            id: "2".into(),
            name: "Power".into(),
            min: (100, 200),
            max: (300, 400),
        });
        let marks = SideMarks {
            sheets: vec!["/Power/".into()],
            ..SideMarks::default()
        };
        let on = on_sheet(&side(vec![top]), 0, &marks);
        assert_eq!(on.frames[0].min, (10.0, 20.0));
        assert_eq!(on.frames[0].sign, Sign::Changed);
    }

    #[test]
    fn the_marks_are_framed_with_space_around_them() {
        assert_eq!(frame_of(&[]), None);
        assert_eq!(
            frame_of(&[(50.0, 80.0)]),
            Some(((20.0, 50.0), (80.0, 110.0)))
        );
        let wide = frame_of(&[(0.0, 10.0), (100.0, 10.0)]);
        assert_eq!(wide, Some(((-15.0, -20.0), (115.0, 40.0))));
    }

    #[test]
    fn zooming_keeps_the_place_under_the_pointer() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(400.0, 300.0));
        let mut view = View::of(((0.0, 0.0), (297.0, 210.0)), rect.size());
        assert!((view.scale - 400.0 / 297.0).abs() < 1e-6);
        let pointer = Pos2::new(180.0, 300.0);
        let before = view.on_sheet(pointer, rect);
        view.zoom(7.0, pointer, rect);
        let after = view.on_sheet(pointer, rect);
        assert!((before.0 - after.0).abs() < 1e-6 && (before.1 - after.1).abs() < 1e-6);
        assert!((view.on_screen(before, rect) - pointer).length() < 0.01);
        view.zoom(1e9, pointer, rect);
        assert_eq!(view.scale, SCALES.1);
    }

    /// Draws the pane once, without a screen.
    fn paint(view: &mut SheetView) -> Vec<String> {
        let ctx = egui::Context::default();
        let size = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 700.0));
        let input = egui::RawInput {
            screen_rect: Some(size),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| view.ui(ui, (C_ADDED, C_REMOVED)));
        let mut words = Vec::new();
        fn collect(shape: &Shape, words: &mut Vec<String>) {
            match shape {
                Shape::Text(text) => words.push(text.galley.text().to_string()),
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, words)),
                _ => {}
            }
        }
        output
            .shapes
            .iter()
            .for_each(|s| collect(&s.shape, &mut words));
        words
    }

    #[test]
    fn a_failed_drawing_says_why_and_keeps_the_marks_of_the_other_side() {
        let mut drawn = drawn(
            vec![sheet("1", "Keys", &[("R1", "A", "B"), ("R2", "A", "B")])],
            vec![sheet("1", "Buttons", &[("R1", "A", "C"), ("R2", "A", "B")])],
        );
        drawn.new = Side {
            error: Some("KiCad could not draw the sheets".into()),
            ..Side::default()
        };
        drawn.pairs = vec![pair(Some(0), None)];
        let mut view = SheetView::default();
        view.show(RowMarks {
            old: pins(Sign::Lost, "B", &[("R1", "2")]),
            new: SideMarks::default(),
        });
        let words = paint(&mut view);
        assert!(
            words.iter().any(|w| w == "Drawing the sheets..."),
            "{words:?}"
        );
        view.take(drawn, &egui::Context::default());
        let words = paint(&mut view);
        // That it is not in this revision is not known.
        assert!(!words.iter().any(|w| w.contains("not in this revision")));
        for expected in ["Keys", "-", "KiCad could not draw the sheets"] {
            assert!(
                words.iter().any(|w| w == expected),
                "{expected} in {words:?}"
            );
        }
        // What the drawing thread found comes with a later picture.
        std::thread::sleep(Duration::from_millis(200));
        let words = paint(&mut view).join("\n");
        assert!(
            words.contains("This sheet can't be shown: not drawn"),
            "{words}"
        );
    }

    #[test]
    fn a_late_drawing_of_an_old_list_is_dropped() {
        let mut view = SheetView::default();
        let (send, receive) = channel();
        view.loading = Some(receive);
        let cancel = view.cancel.clone();
        drop(view);
        assert!(cancel.is_cancelled());
        let nothing = Drawn {
            old: Side::default(),
            new: Side::default(),
            pairs: vec![],
        };
        assert!(send.send(nothing).is_err());
    }

    /// A drawn pair of sheets with these sizes in mm, on screen.
    fn on_view(old: Mm, new: Mm) -> SheetView {
        let make = |page: Mm| {
            let mut sheet = sheet("1", "", &[("R1", "A", "B"), ("R2", "A", "B")]);
            sheet.page = Some(page);
            vec![sheet]
        };
        let mut drawn = drawn(make(old), make(new));
        for (side, page) in [(&mut drawn.old, old), (&mut drawn.new, new)] {
            let (w, h) = page;
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}mm\" height=\"{h}mm\" \
                 viewBox=\"0 0 {w} {h}\"><rect width=\"9\" height=\"9\"/></svg>"
            );
            side.drawings = vec![Ok(Arc::new(svg.into_bytes()))];
        }
        let mut view = SheetView::default();
        view.show(RowMarks {
            old: pins(Sign::Lost, "B", &[("R1", "2")]),
            new: SideMarks::default(),
        });
        view.take(drawn, &egui::Context::default());
        view
    }

    #[test]
    fn the_whole_sheet_and_the_part_on_screen_are_both_drawn() {
        let mut view = on_view((297.0, 210.0), (297.0, 210.0));
        let start = Instant::now();
        let is_done = |view: &SheetView| {
            let both = view.pictures.values();
            both.filter(|p| p.whole.is_some() && p.part.is_some())
                .count()
                == 2
        };
        while !is_done(&view) && start.elapsed() < Duration::from_secs(20) {
            paint(&mut view);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(is_done(&view));
        let pictures = &view.pictures[&(true, 0)];
        assert_eq!(pictures.whole.as_ref().unwrap().max, (297.0, 210.0));
        assert_ne!(pictures.part.as_ref().unwrap().max, (297.0, 210.0));
    }

    #[test]
    fn a_large_and_a_small_sheet_both_fit() {
        let mut view = on_view((420.0, 297.0), (297.0, 210.0));
        let drawn = view.drawn.clone().unwrap();
        assert_eq!(view.page_of_both(&drawn), Some((420.0, 297.0)));
        view.halves = Halves::New;
        assert_eq!(view.page_of_both(&drawn), Some((297.0, 210.0)));
    }

    #[test]
    fn only_the_last_pictures_are_kept() {
        let mut view = on_view((297.0, 210.0), (297.0, 210.0));
        for n in 100..200 {
            view.recent.push((false, n));
            view.pictures.insert((false, n), Pictures::default());
        }
        view.recent.drain(..100 - PICTURES_KEPT);
        view.pictures.retain(|key, _| view.recent.contains(key));
        paint(&mut view);
        assert_eq!(view.pictures.len(), PICTURES_KEPT);
        assert!(view.pictures.contains_key(&(true, 0)) && view.pictures.contains_key(&(false, 0)));
    }

    #[test]
    fn the_end_of_the_program_waits_for_the_drawing_to_stop() {
        let mut view = SheetView::default();
        let (send, receive) = channel();
        view.loading = Some(receive);
        let cancel = view.cancel.clone();
        let thread = std::thread::spawn(move || {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            drop(send);
            Instant::now()
        });
        view.stop(Duration::from_secs(10));
        let stopped = Instant::now();
        assert!(stopped >= thread.join().unwrap() - Duration::from_millis(5));
    }
}
