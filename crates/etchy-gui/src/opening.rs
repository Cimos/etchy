//! The opening window (#389): pick the old and new revision, then compare.
//!
//! The rules (which slot a drop fills, how a dropped pair is ordered, which
//! neighbouring packs to offer, the recent list, the window size) are plain
//! functions at the top, unit-tested below. The drawing is the `ViewApp` block
//! after them. The two slots are the app's own `src_old` and `src_new`; while no
//! comparison is on screen they are held without being diffed.

use std::cmp::Ordering;

use super::*;

/// The window size when there is only the picker to show.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const COMPACT_SIZE: [f32; 2] = [720.0, 400.0];
/// The viewer's size until the user has picked their own.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const VIEWER_SIZE: [f32; 2] = [1100.0, 760.0];
/// Recent pairs kept in the settings.
pub(crate) const RECENT_MAX: usize = 8;
/// Recent pairs shown in the opening window; the Open menu lists them all.
#[cfg(not(target_arch = "wasm32"))]
const RECENT_SHOWN: usize = 4;
/// Neighbouring packs offered for the empty slot.
#[cfg(not(target_arch = "wasm32"))]
const SIBLINGS_MAX: usize = 3;
/// Entries looked at per folder when looking for neighbouring packs, so a huge
/// or slow folder can't hold up the load it runs beside.
#[cfg(not(target_arch = "wasm32"))]
const SCAN_MAX: usize = 200;

/// The picker's own state; the slots themselves live in `src_old`/`src_new`.
#[derive(Default)]
pub(crate) struct Picker {
    /// The slot the user clicked, until something loads into it.
    pub target: Option<RevSide>,
    /// Packs found beside the loaded side, offered for the side named here.
    #[cfg(not(target_arch = "wasm32"))]
    pub siblings: Option<(RevSide, Vec<std::path::PathBuf>)>,
    /// The folder of the KiCad board last picked for a side, if it has Gerbers too.
    #[cfg(not(target_arch = "wasm32"))]
    pub gerbers: Option<(RevSide, std::path::PathBuf)>,
}

/// The slot the next single drop goes to: the one the user clicked, else the
/// first empty one, else New. The slot is always highlighted, so a drop never
/// lands somewhere the window did not say.
pub(crate) fn next_slot(target: Option<RevSide>, old_filled: bool, new_filled: bool) -> RevSide {
    target.unwrap_or(match (old_filled, new_filled) {
        (false, _) => RevSide::Old,
        _ => RevSide::New,
    })
}

/// Compare names the way people number revisions: runs of digits by value, so
/// `rev9` comes before `rev10`, and letters without regard to case. Names that
/// only differ in case or leading zeros still get a fixed order.
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (m, n) = (take_number(&mut x), take_number(&mut y));
                // No leading zeros, so the longer number is the bigger one.
                match m.len().cmp(&n.len()).then_with(|| m.cmp(&n)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(c), Some(d)) => {
                match c.to_lowercase().cmp(d.to_lowercase()) {
                    Ordering::Equal => {}
                    other => return other,
                }
                x.next();
                y.next();
            }
        }
    }
}

/// The digits at the front of `chars`, without leading zeros.
fn take_number(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        if !(out.is_empty() && c == '0') {
            out.push(c);
        }
    }
    out
}

/// Which of two packs handed over together is the older one. A name that says
/// so wins (`old`/`new`, `before`/`after`): plain name order puts `new` first.
/// Otherwise it is [`natural_cmp`] order.
pub(crate) fn revision_cmp(a: &str, b: &str) -> Ordering {
    let age = |name: &str| {
        let lower = name.to_lowercase();
        let has = |words: &[&str]| {
            lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| words.contains(&w))
        };
        let old = has(&["old", "before", "prev", "previous"]);
        let new = has(&["new", "after", "curr", "current"]);
        match (old, new) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        }
    };
    age(a).cmp(&age(b)).then_with(|| natural_cmp(a, b))
}

/// Two paths compared, newest first in the recent list. Text, not `PathBuf`: a
/// path that isn't UTF-8 can't be saved, and would lose every setting with it.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq, Debug)]
pub(crate) struct RecentPair {
    pub old: String,
    pub new: String,
}

/// Put `pair` at the front of the list, once, and keep the newest
/// [`RECENT_MAX`].
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn remember_pair(list: &mut Vec<RecentPair>, pair: RecentPair) {
    list.retain(|p| *p != pair);
    list.insert(0, pair);
    list.truncate(RECENT_MAX);
}

/// Why a recent pair can't be opened, naming each path that is gone; `None` if
/// both are there.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn missing_note(pair: &RecentPair, exists: impl Fn(&str) -> bool) -> Option<String> {
    let gone: Vec<&str> = [pair.old.as_str(), pair.new.as_str()]
        .into_iter()
        .filter(|p| !exists(p))
        .collect();
    if gone.is_empty() {
        None
    } else {
        Some(format!("can't find {}", gone.join(" or ")))
    }
}

/// Pick the packs to offer for the empty slot from the `names` in the loaded
/// pack's folder: its nearest neighbours in name order. For an empty New slot
/// the next one up wins a tie, for an empty Old slot the one before.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn nearest_names(
    loaded: &str,
    mut names: Vec<String>,
    for_side: RevSide,
    max: usize,
) -> Vec<String> {
    names.retain(|n| n != loaded);
    names.sort_by(|a, b| natural_cmp(a, b));
    let at = names.partition_point(|n| natural_cmp(n, loaded) == Ordering::Less);
    let (mut before, mut after) = (names[..at].iter().rev(), names[at..].iter());
    let mut out = Vec::new();
    while out.len() < max {
        let (first, second) = match for_side {
            RevSide::New => (after.next(), before.next()),
            RevSide::Old => (before.next(), after.next()),
        };
        if first.is_none() && second.is_none() {
            break;
        }
        out.extend(first.into_iter().chain(second).cloned());
    }
    out.truncate(max);
    out
}

/// Other revisions of a KiCad design. A project keeps its folder, so these are first
/// the files with the same name in the folders beside this one, then other
/// projects in the same folder. Sub-sheets are never offered: a schematic counts
/// only with its project file beside it.
#[cfg(not(target_arch = "wasm32"))]
fn design_siblings(loaded: &std::path::Path, for_side: RevSide) -> Vec<std::path::PathBuf> {
    let folders = |path: &std::path::Path| -> Option<(std::path::PathBuf, String)> {
        let name = path.file_name()?.to_str()?.to_string();
        Some((path.parent()?.to_path_buf(), name))
    };
    let Ok(loaded) = std::path::absolute(loaded) else {
        return Vec::new();
    };
    let Some((folder, file)) = folders(&loaded) else {
        return Vec::new();
    };
    // A link in the folder can lead to another computer, so look at it first.
    let is_file = |p: &std::path::Path| etchy_convert::stays_here(p, &loaded) && p.is_file();
    let names = |dir: &std::path::Path, want: &dyn Fn(&std::path::Path) -> bool| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().take(SCAN_MAX);
        let paths = entries.filter_map(|e| Some(e.ok()?.path()));
        paths
            .filter(|p| want(p))
            .filter_map(|p| Some(p.file_name()?.to_str()?.to_string()))
            .filter(|n| !n.starts_with('.'))
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    if let Some((above, folder_name)) = folders(&folder) {
        let found = names(&above, &|p| is_file(&p.join(&file)));
        let near = nearest_names(&folder_name, found, for_side, SIBLINGS_MAX);
        out.extend(near.into_iter().map(|n| above.join(n).join(&file)));
    }
    let own = loaded.extension();
    let project = |p: &std::path::Path| {
        let is_root = match etchy_convert::is_altium(p) || etchy_convert::is_board(p) {
            true => is_file(p),
            false => {
                is_file(&p.with_extension("kicad_pro")) && is_file(&p.with_extension("kicad_sch"))
            }
        };
        p.extension() == own && p.with_extension("") != loaded.with_extension("") && is_root
    };
    let near = nearest_names(&file, names(&folder, &project), for_side, SIBLINGS_MAX);
    out.extend(near.into_iter().map(|n| folder.join(n)));
    out.truncate(SIBLINGS_MAX);
    out
}

/// Packs of the same sort (folder, zip or PDF) next to `loaded` on disk, for
/// the `for_side` slot. A folder counts only if it holds a file named like a
/// fab layer. Reads the disk, so it runs on the loading thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn find_siblings(
    loaded: &std::path::Path,
    for_side: RevSide,
) -> Vec<std::path::PathBuf> {
    if is_design(loaded) {
        return design_siblings(loaded, for_side);
    }
    let (Some(parent), Some(name)) = (loaded.parent(), loaded.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    let want_dir = loaded.is_dir();
    let ext = |p: &std::path::Path| {
        p.extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
    };
    let want_ext = ext(loaded);
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let names: Vec<String> = entries
        .take(SCAN_MAX)
        .filter_map(|e| {
            let path = e.ok()?.path();
            let name = path.file_name()?.to_str()?.to_string();
            let same_sort = if want_dir {
                path.is_dir() && holds_layers(&path)
            } else {
                path.is_file() && ext(&path) == want_ext
            };
            (!name.starts_with('.') && same_sort).then_some(name)
        })
        .collect();
    nearest_names(name, names, for_side, SIBLINGS_MAX)
        .into_iter()
        .map(|n| parent.join(n))
        .collect()
}

/// Whether a folder has a file whose name reads as a board layer.
#[cfg(not(target_arch = "wasm32"))]
fn holds_layers(dir: &std::path::Path) -> bool {
    use etchy_core::LayerKind;
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.take(SCAN_MAX).flatten().any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (stem, ext) = name.rsplit_once('.').unwrap_or((name.as_str(), ""));
            // KiCad's own files can have a word like "outline" in their names.
            !ext.starts_with("kicad_")
                && !matches!(
                    etchy_core::classify(stem, ext),
                    LayerKind::Other | LayerKind::Documentation
                )
        })
    })
}

/// The folder of a KiCad board, if there are Gerbers in it as well.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn gerbers_beside(origin: &SourceOrigin) -> Option<std::path::PathBuf> {
    let SourceOrigin::Path(path) = origin else {
        return None;
    };
    let folder = path.parent().filter(|_| is_board(path))?;
    holds_layers(folder).then(|| folder.to_path_buf())
}

/// Where the window goes when it grows into the viewer: the wanted size, no
/// more than 90% of the screen, around the same centre. The title bar is kept
/// on the screen when it was on it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn grown_window(
    now: Option<Rect>,
    screen: Option<egui::Vec2>,
    want: egui::Vec2,
) -> (egui::Vec2, Option<Pos2>) {
    let size = match screen {
        Some(s) if s.x > 0.0 && s.y > 0.0 => want.min(s * 0.9),
        _ => want,
    };
    let pos = now.map(|r| {
        let p = r.center() - size / 2.0;
        // A window left of or above the main screen has a negative corner of
        // its own; only pull back one that growing would push off the edge.
        let keep = |grown: f32, was: f32| if was >= 0.0 { grown.max(0.0) } else { grown };
        egui::pos2(keep(p.x, r.min.x), keep(p.y, r.min.y))
    });
    (size, pos)
}

/// A name cut to `max` characters for a button, with the full one on hover.
#[cfg(not(target_arch = "wasm32"))]
fn short_name(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        return name.to_string();
    }
    let head: String = name.chars().take(max.saturating_sub(3)).collect();
    format!("{head}...")
}

/// What a slot shows under its title.
enum SlotState {
    Empty,
    #[cfg(not(target_arch = "wasm32"))]
    Loading(String),
    Loaded {
        label: String,
        detail: String,
    },
}

#[cfg(not(target_arch = "wasm32"))]
impl RevSide {
    pub(crate) fn other(self) -> RevSide {
        match self {
            RevSide::Old => RevSide::New,
            RevSide::New => RevSide::Old,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            RevSide::Old => "old",
            RevSide::New => "new",
        }
    }
}

impl ViewApp {
    /// No comparison or single set on screen: the picker shows, and loads fill
    /// its slots without being diffed.
    pub(crate) fn picking(&self) -> bool {
        self.diff.layers.is_empty() && self.pdf.is_none() && !self.circuit_shown()
    }

    pub(crate) fn side(&self, side: RevSide) -> &Option<LoadedSource> {
        match side {
            RevSide::Old => &self.src_old,
            RevSide::New => &self.src_new,
        }
    }

    fn slot_filled(&self, side: RevSide) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.jobs.iter().any(|j| j.covers(side)) {
            return true;
        }
        self.side(side).is_some()
    }

    /// The highlighted slot.
    pub(crate) fn picker_slot(&self) -> RevSide {
        next_slot(
            self.picker.target,
            self.slot_filled(RevSide::Old),
            self.slot_filled(RevSide::New),
        )
    }

    fn slot_state(&self, side: RevSide) -> SlotState {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(job) = self.jobs.iter().find(|j| !j.show && j.covers(side)) {
            return SlotState::Loading(job.text.clone());
        }
        match self.side(side) {
            None => SlotState::Empty,
            Some(src) => SlotState::Loaded {
                label: src.label().to_string(),
                detail: match src {
                    #[cfg(not(target_arch = "wasm32"))]
                    LoadedSource::Board(b) if b.native.is_some() => {
                        format!("KiCad board, {} layers", b.board.layers.len())
                    }
                    LoadedSource::Board(b) => match b.board.layers.len() {
                        1 => "1 layer".to_string(),
                        n => format!("{n} layers"),
                    },
                    LoadedSource::Pdf(_) => "schematic PDF".to_string(),
                    #[cfg(not(target_arch = "wasm32"))]
                    LoadedSource::Release(r) => releaseview::slot_text(&r.zip),
                    #[cfg(not(target_arch = "wasm32"))]
                    LoadedSource::Schematic(s) => {
                        let circuit = &s.schematic.circuit;
                        let (parts, nets) = (circuit.parts().len(), circuit.nets().len());
                        format!("schematic, {parts} parts, {nets} nets")
                    }
                },
            },
        }
    }

    /// Swap the two slots and everything recorded about them. Nothing is
    /// diffed here.
    pub(crate) fn swap_slots(&mut self) {
        std::mem::swap(&mut self.src_old, &mut self.src_new);
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::mem::swap(&mut self.origin_old, &mut self.origin_new);
            std::mem::swap(&mut self.baseline_old, &mut self.baseline_new);
            std::mem::swap(&mut self.watch_old, &mut self.watch_new);
            if let Some((side, _)) = &mut self.picker.siblings {
                *side = side.other();
            }
            if let Some((side, _)) = &mut self.picker.gerbers {
                *side = side.other();
            }
        }
    }

    /// The opening window's content.
    pub(crate) fn picker_ui(&mut self, ui: &mut egui::Ui) {
        // Anything that can be done in the window is collected here and done
        // after drawing.
        let mut act = PickerAction::None;
        egui::CentralPanel::default().show_inside(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // Clicks on a slot's text should select the slot, not the text.
                ui.style_mut().interaction.selectable_labels = false;
                let full = ui.available_width();
                let width = (full - 24.0).clamp(200.0, 560.0);
                ui.horizontal(|ui| {
                    ui.add_space(((full - width) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        self.picker_card(ui, width, &mut act);
                    });
                });
            });
        });
        // Enter compares, unless a button has the keyboard: then Enter is that
        // button's.
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter))
            && ui.ctx().memory(|m| m.focused().is_none());
        if enter && matches!(act, PickerAction::None) && self.can_compare() {
            act = PickerAction::Compare;
        }
        self.picker_act(act, ui.ctx());
    }

    /// Both slots are loaded and nothing is still loading.
    fn can_compare(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.jobs.is_empty() {
            return false;
        }
        self.src_old.is_some() && self.src_new.is_some()
    }

    fn picker_card(&mut self, ui: &mut egui::Ui, width: f32, act: &mut PickerAction) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let icon = self.brand_texture(ui.ctx()).id();
            ui.add(egui::Image::new(egui::load::SizedTexture::new(
                icon,
                egui::vec2(34.0, 34.0),
            )));
            ui.label(
                egui::RichText::new("etchy")
                    .size(28.0)
                    .strong()
                    .color(C_COPPER),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).weak())
                    .on_hover_text(format!("build {BUILD_SHA}"));
            });
        });
        ui.add_space(4.0);
        ui.label("Pick two revisions of a board or schematic to compare.");
        ui.add_space(8.0);

        const GAP: f32 = 44.0;
        const SLOT_H: f32 = 138.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let slot = egui::vec2((width - GAP) / 2.0, SLOT_H);
            self.slot_ui(ui, RevSide::Old, slot, act);
            ui.allocate_ui_with_layout(
                egui::vec2(GAP, SLOT_H),
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
                |ui| {
                    let can = self.can_swap();
                    let swap = egui::Button::new("<>").frame(false);
                    if ui
                        .add_enabled(can, swap)
                        .on_hover_text("Swap old and new")
                        .clicked()
                    {
                        *act = PickerAction::Swap;
                    }
                },
            );
            self.slot_ui(ui, RevSide::New, slot, act);
        });
        ui.add_space(10.0);
        self.compare_row(ui, width, act);

        if let Some(err) = &self.load_error {
            ui.add_space(8.0);
            ui.colored_label(C_REMOVED, format!("[!] {err}"));
            #[cfg(not(target_arch = "wasm32"))]
            self.after_error_buttons(ui, act);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((note, _)) = &self.reload_note {
            ui.add_space(8.0);
            ui.colored_label(C_COPPER, note);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.recent_rows(ui, act);

        ui.add_space(10.0);
        if self.lone_board_source().is_some()
            && ui
                .button("View this set alone")
                .on_hover_text(
                    "Show the loaded Gerber set on its own, without a diff. \
                     Loading a second set later turns it into a diff.",
                )
                .clicked()
        {
            *act = PickerAction::ViewAlone;
        }
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(picker_drop_hint(cfg!(target_arch = "wasm32")))
                .weak()
                .small(),
        );
    }

    fn can_swap(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.jobs.is_empty() {
            return false;
        }
        self.src_old.is_some() || self.src_new.is_some()
    }

    /// One slot: its title, what is in it, and the buttons that fill it.
    fn slot_ui(
        &mut self,
        ui: &mut egui::Ui,
        side: RevSide,
        size: egui::Vec2,
        act: &mut PickerAction,
    ) {
        let next = self.picker_slot() == side;
        let state = self.slot_state(side);
        let title = match side {
            RevSide::Old => "OLD",
            RevSide::New => "NEW",
        };
        // The slot is a button behind its own contents: a click anywhere but on
        // one of them makes it the next drop's slot.
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        if resp
            .on_hover_text("Click to send the next drop here")
            .clicked()
        {
            self.picker.target = Some(side);
        }
        let dragging = ui.input(|i| !i.raw.hovered_files.is_empty());
        let stroke = match (next, matches!(state, SlotState::Loaded { .. })) {
            (true, _) => Stroke::new(if dragging { 3.0_f32 } else { 1.5 }, C_COPPER),
            (false, true) => Stroke::new(1.0_f32, C_ADDED),
            (false, false) => ui.visuals().widgets.noninteractive.bg_stroke,
        };
        ui.painter().rect(
            rect,
            8.0,
            ui.visuals().faint_bg_color,
            stroke,
            StrokeKind::Inside,
        );
        let inner = egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(12.0, 9.0)))
            .layout(egui::Layout::top_down(egui::Align::Min));
        // A child of its own, so the contents don't move the row's next slot.
        let mut child = ui.new_child(inner);
        let ui = &mut child;
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        ui.label(egui::RichText::new(title).small().strong().weak());
        match state {
            SlotState::Empty => {
                ui.label(if next {
                    egui::RichText::new("Next drop goes here").color(C_COPPER)
                } else {
                    egui::RichText::new("Not chosen").weak()
                });
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.sibling_buttons(ui, side, act);
                    self.gerbers_button(ui, side, act);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            SlotState::Loading(text) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add(egui::Label::new(text).truncate());
                });
                if ui.button("Cancel").clicked() {
                    *act = PickerAction::CancelSide(side);
                }
            }
            SlotState::Loaded { label, detail } => {
                ui.add(
                    egui::Label::new(egui::RichText::new(&label).size(16.0).strong()).truncate(),
                );
                ui.label(egui::RichText::new(detail).weak());
                #[cfg(not(target_arch = "wasm32"))]
                self.gerbers_button(ui, side, act);
                if next {
                    ui.label(
                        egui::RichText::new("Next drop replaces this")
                            .small()
                            .color(C_COPPER),
                    );
                }
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                #[cfg(not(target_arch = "wasm32"))]
                let idle = !self.showing();
                #[cfg(target_arch = "wasm32")]
                let idle = true;
                if ui
                    .add_enabled(idle, egui::Button::new("Browse..."))
                    .on_hover_text(BROWSE_HINT)
                    .clicked()
                {
                    *act = PickerAction::Browse(side);
                }
            });
        });
    }

    /// The Gerbers beside a KiCad board that was picked, in place of the board.
    #[cfg(not(target_arch = "wasm32"))]
    fn gerbers_button(&self, ui: &mut egui::Ui, side: RevSide, act: &mut PickerAction) {
        let Some((_, folder)) = self.picker.gerbers.as_ref().filter(|(s, _)| *s == side) else {
            return;
        };
        let button =
            egui::Button::new(egui::RichText::new("Use the Gerbers in this folder").small());
        if ui
            .add_enabled(!self.showing(), button.small())
            .on_hover_text(folder.display().to_string())
            .clicked()
        {
            *act = PickerAction::Load(side, folder.clone());
        }
    }

    /// What can be done about the error on screen.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn after_error_buttons(&self, ui: &mut egui::Ui, act: &mut PickerAction) {
        ui.horizontal(|ui| {
            if self.can_open_anyway()
                && ui
                    .button("Open anyway")
                    .on_hover_text("Compare without the copper of these zones, this time only")
                    .clicked()
            {
                *act = PickerAction::OpenAnyway;
            }
            // In the opening window the slot has this button.
            if let (false, Some((side, _))) = (self.picking(), &self.picker.gerbers) {
                self.gerbers_button(ui, *side, act);
            }
        });
    }

    /// Packs beside the loaded one, as one-click choices for an empty slot.
    #[cfg(not(target_arch = "wasm32"))]
    fn sibling_buttons(&self, ui: &mut egui::Ui, side: RevSide, act: &mut PickerAction) {
        let Some((for_side, found)) = &self.picker.siblings else {
            return;
        };
        if *for_side != side || found.is_empty() || self.side(side.other()).is_none() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("or").weak());
            for path in found {
                let name = match is_design(path) {
                    true => input_label(path),
                    false => path_label(path),
                };
                if ui
                    .add_enabled(
                        !self.showing(),
                        egui::Button::new(egui::RichText::new(short_name(&name, 20)).small())
                            .small(),
                    )
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    *act = PickerAction::Load(side, path.clone());
                }
            }
        });
    }

    /// The Compare button, or the progress of the comparison it started.
    fn compare_row(&mut self, ui: &mut egui::Ui, width: f32, act: &mut PickerAction) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(job) = self.jobs.iter().find(|j| j.show) {
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.spinner();
                let room = (width - 110.0).max(40.0);
                ui.add_sized(
                    [room, 20.0],
                    egui::Label::new(job.text.as_str())
                        .truncate()
                        .halign(egui::Align::Min),
                );
                if ui.button("Cancel").clicked() {
                    *act = PickerAction::CancelAll;
                }
            });
            return;
        }
        let ready = self.can_compare();
        let text = egui::RichText::new("Compare").size(16.0).strong();
        let button = if ready {
            egui::Button::new(text.color(C_CANVAS)).fill(C_COPPER)
        } else {
            egui::Button::new(text)
        };
        if ui
            .add_enabled_ui(ready, |ui| ui.add_sized([width, 36.0], button))
            .inner
            .on_hover_text("Enter")
            .on_disabled_hover_text("Pick both revisions first")
            .clicked()
        {
            *act = PickerAction::Compare;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn recent_rows(&self, ui: &mut egui::Ui, act: &mut PickerAction) {
        if self.recent.is_empty() {
            return;
        }
        ui.add_space(10.0);
        ui.label(egui::RichText::new("RECENT").small().strong().weak());
        for (i, pair) in self.recent.iter().take(RECENT_SHOWN).enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.jobs.is_empty(),
                        egui::Button::new(recent_label(pair)).frame(false),
                    )
                    .on_hover_text(format!("{}\n{}", pair.old, pair.new))
                    .clicked()
                {
                    *act = PickerAction::OpenRecent(i);
                }
                if ui
                    .add(egui::Button::new(egui::RichText::new("x").weak().small()).frame(false))
                    .on_hover_text("Remove from this list")
                    .clicked()
                {
                    *act = PickerAction::ForgetRecent(i);
                }
            });
        }
    }

    pub(crate) fn picker_act(&mut self, act: PickerAction, ctx: &egui::Context) {
        match act {
            PickerAction::None => {}
            PickerAction::Swap => self.swap_slots(),
            PickerAction::ViewAlone => self.view_alone(),
            PickerAction::Compare => self.compare(ctx),
            PickerAction::Browse(side) => self.open_primary(side, ctx),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::Load(side, path) => self.load_side(side, SourceOrigin::Path(path), ctx),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::OpenAnyway => self.load_anyway(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::CancelSide(side) => self.jobs.retain(|j| !j.covers(side)),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::CancelAll => self.jobs.clear(),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::OpenRecent(i) => self.open_recent(i, ctx),
            #[cfg(not(target_arch = "wasm32"))]
            PickerAction::ForgetRecent(i) => {
                self.recent.remove(i);
            }
        }
    }

    /// Ask which side a pack dropped on a full comparison is for.
    pub(crate) fn drop_question_ui(&mut self, ctx: &egui::Context) {
        let Some(item) = &self.pending_drop else {
            return;
        };
        let name = item.label();
        let mut answer = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("drop_side")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.label(
                egui::RichText::new(format!("Which side is {name}?"))
                    .size(16.0)
                    .strong(),
            );
            ui.add_space(6.0);
            ui.label(format!(
                "Comparing {} with {}.",
                self.old_label, self.new_label
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Replace old").clicked() {
                    answer = Some(RevSide::Old);
                }
                if ui.button("Replace new").clicked() {
                    answer = Some(RevSide::New);
                }
                close = ui.button("Cancel").clicked();
            });
        });
        if let Some(side) = answer {
            if let Some(item) = self.pending_drop.take() {
                #[cfg(not(target_arch = "wasm32"))]
                self.load_side(side, item, ctx);
                #[cfg(target_arch = "wasm32")]
                self.set_side(side, item);
            }
        } else if close || modal.should_close() {
            self.pending_drop = None;
        }
    }

    /// Give the viewer its size the first time it is on screen, then keep note
    /// of the size the user gives it, for next time. The picker's small size is
    /// never remembered.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn size_viewer_window(&mut self, ctx: &egui::Context) {
        use egui::ViewportCommand as Cmd;
        let vp = ctx.input(|i| i.viewport().clone());
        if !self.window_sized {
            self.window_sized = true;
            if self.viewer_maximized {
                ctx.send_viewport_cmd(Cmd::Maximized(true));
                return;
            }
            let want = egui::Vec2::from(self.viewer_size.unwrap_or(VIEWER_SIZE));
            let (size, pos) = grown_window(vp.outer_rect, vp.monitor_size, want);
            ctx.send_viewport_cmd(Cmd::InnerSize(size));
            if let Some(pos) = pos {
                ctx.send_viewport_cmd(Cmd::OuterPosition(pos));
            }
            return;
        }
        if vp.maximized == Some(true) {
            self.viewer_maximized = true;
        } else if let Some(r) = vp.inner_rect {
            if r.width() > COMPACT_SIZE[0] || r.height() > COMPACT_SIZE[1] {
                self.viewer_maximized = false;
                self.viewer_size = Some(r.size().into());
            }
        }
    }
}

/// "old  ->  new" for a recent pair, named the way the viewer names them.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn recent_label(pair: &RecentPair) -> String {
    let name = |p: &str| short_name(&input_label(std::path::Path::new(p)), 34);
    format!("{}  ->  {}", name(&pair.old), name(&pair.new))
}

/// One thing the user asked for in the picker.
pub(crate) enum PickerAction {
    None,
    Swap,
    ViewAlone,
    Compare,
    Browse(RevSide),
    #[cfg(not(target_arch = "wasm32"))]
    Load(RevSide, std::path::PathBuf),
    #[cfg(not(target_arch = "wasm32"))]
    OpenAnyway,
    #[cfg(not(target_arch = "wasm32"))]
    CancelSide(RevSide),
    #[cfg(not(target_arch = "wasm32"))]
    CancelAll,
    #[cfg(not(target_arch = "wasm32"))]
    OpenRecent(usize),
    #[cfg(not(target_arch = "wasm32"))]
    ForgetRecent(usize),
}

/// What the file dialog accepts, in its title and on the Browse button.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BROWSE_HINT: &str =
    "pick a .zip, a PDF, a KiCad board or schematic, an Altium project, or any file in the \
     Gerber folder";
#[cfg(target_arch = "wasm32")]
pub(crate) const BROWSE_HINT: &str = "pick a .zip, a PDF, or all the layer files";

/// What a file picked in the dialog opens: a `.zip`, `.pdf` or design file
/// itself, anything else the folder it is in.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn picked_input(file: &std::path::Path) -> std::path::PathBuf {
    let whole = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("pdf"))
        || is_design(file)
        // Opened itself, it says why it can't be opened yet.
        || etchy_convert::not_supported_yet(file).is_some();
    match file.parent() {
        Some(dir) if !whole => dir.to_path_buf(),
        _ => file.to_path_buf(),
    }
}

/// The picker's drag-and-drop hint. The web copy never offers a folder, since a
/// browser can't deliver one (#331).
pub(crate) fn picker_drop_hint(web: bool) -> &'static str {
    if web {
        "Drop a KiCad board, a .zip, a PDF or layer files. Drop two to fill both sides."
    } else {
        "Drop a folder, a .zip, a PDF, a KiCad board or schematic, or an Altium project. Drop \
         two to fill both sides."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn picked_schematic_opens_itself() {
        for name in ["main.kicad_sch", "main.KICAD_PRO", "a.SchDoc", "a.PrjPcb"] {
            let path = std::path::Path::new("/b/revA").join(name);
            assert_eq!(picked_input(&path), path);
        }
        let label = |p: &str| input_label(std::path::Path::new(p));
        assert_eq!(label("/b/revA/main.kicad_sch"), "revA/main.kicad_sch");
        assert_eq!(label("/b/revA"), "revA");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn picked_board_opens_itself() {
        for name in ["main.kicad_pcb", "main.KICAD_PCB"] {
            let path = std::path::Path::new("/b/revA").join(name);
            assert_eq!(picked_input(&path), path);
            assert_eq!(input_label(&path), format!("revA/{name}"));
        }
    }

    /// Files with these names in a new folder.
    #[cfg(not(target_arch = "wasm32"))]
    fn folder(tag: &str, files: &[&str]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("etchy-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        root
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn board_beside_gerbers_offers_them() {
        let root = folder(
            "beside",
            &["a/outline.kicad_pcb", "a/top.gtl", "b/outline.kicad_pcb"],
        );
        let beside = |f: &str| gerbers_beside(&SourceOrigin::Path(root.join(f)));
        assert_eq!(beside("a/outline.kicad_pcb"), Some(root.join("a")));
        assert_eq!(beside("b/outline.kicad_pcb"), None);
        assert_eq!(beside("a/top.gtl"), None);

        // Offered as soon as the board is picked, also if it can't be read.
        let ctx = egui::Context::default();
        let mut app = ViewApp::new(empty_diff(), String::new(), String::new());
        let board = SourceOrigin::Path(root.join("a/outline.kicad_pcb"));
        app.load_side(RevSide::New, board, &ctx);
        assert_eq!(app.picker.gerbers, Some((RevSide::New, root.join("a"))));
        frame(&mut app, &ctx, vec![]);
        app.load_side(RevSide::New, SourceOrigin::Path(root.join("a")), &ctx);
        assert_eq!(app.picker.gerbers, None);
        app.jobs.clear();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn siblings_offer_boards_only() {
        let root = folder(
            "pcb-near",
            &[
                "rev1/main.kicad_pcb",
                "rev1/main.kicad_sch",
                "rev1/main.kicad_pro",
                "rev1/panel.kicad_pcb",
                "rev1/top.gtl",
                "rev2/main.kicad_pcb",
                "rev3/main.kicad_sch",
                "gerbers/top.gtl",
            ],
        );
        let found = find_siblings(&root.join("rev1/main.kicad_pcb"), RevSide::New);
        let expected = ["rev2/main.kicad_pcb", "rev1/panel.kicad_pcb"];
        assert_eq!(found, expected.map(|p| root.join(p)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn siblings_offer_altium_projects() {
        let root = folder(
            "prj-near",
            &[
                "rev1/main.PrjPcb",
                "rev1/main.SchDoc",
                "rev1/other.PrjPcb",
                "rev2/main.PrjPcb",
                "rev3/other.PrjPcb",
            ],
        );
        let found = find_siblings(&root.join("rev1/main.PrjPcb"), RevSide::New);
        let expected = ["rev2/main.PrjPcb", "rev1/other.PrjPcb"];
        assert_eq!(found, expected.map(|p| root.join(p)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn siblings_offer_schematics_only() {
        let root = std::env::temp_dir().join(format!("etchy-sch-near-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in [
            "rev1/main.kicad_sch",
            "rev1/main.kicad_pro",
            "rev1/psu.kicad_sch",
            "rev1/other.kicad_sch",
            "rev1/other.kicad_pro",
            "rev1/top.gtl",
            "rev2/main.kicad_sch",
            "rev10/main.kicad_sch",
            "gerbers/top.gtl",
            "rev3/psu.kicad_sch",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("//server/share", root.join("rev4")).unwrap();
        let found = find_siblings(&root.join("rev1/main.kicad_sch"), RevSide::New);
        let expected = [
            "rev2/main.kicad_sch",
            "rev10/main.kicad_sch",
            "rev1/other.kicad_sch",
        ];
        assert_eq!(found, expected.map(|p| root.join(p)));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_picked_layer_opens_its_folder_but_a_zip_or_pdf_opens_itself() {
        let picked = |p: &str| picked_input(std::path::Path::new(p));
        assert_eq!(picked("/b/revA/top.gtl"), std::path::Path::new("/b/revA"));
        assert_eq!(picked("/b/revA/README"), std::path::Path::new("/b/revA"));
        assert_eq!(picked("/b/revA.ZIP"), std::path::Path::new("/b/revA.ZIP"));
        assert_eq!(picked("/b/sch.pdf"), std::path::Path::new("/b/sch.pdf"));
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_drop_goes_to_the_clicked_slot_then_the_first_empty_one() {
        use RevSide::{New, Old};
        assert!(next_slot(None, false, false) == Old);
        assert!(next_slot(None, false, true) == Old);
        assert!(next_slot(None, true, false) == New);
        assert!(next_slot(None, true, true) == New);
        assert!(next_slot(Some(New), false, false) == New);
        assert!(next_slot(Some(Old), true, false) == Old);
    }

    #[test]
    fn names_sort_by_number_value() {
        for (a, b) in [
            ("rev9", "rev10"),
            ("rev-A", "rev-B"),
            ("v0.9.1", "v0.10.0"),
            ("v0.0.9.zip", "v0.0.10.zip"),
            ("board", "board2"),
            ("Rev2", "rev10"),
            ("99999999999999999999998", "99999999999999999999999"),
        ] {
            assert_eq!(natural_cmp(a, b), Ordering::Less, "{a} before {b}");
            assert_eq!(natural_cmp(b, a), Ordering::Greater, "{b} after {a}");
        }
        assert_eq!(natural_cmp("rev1", "rev1"), Ordering::Equal);
        // Equal by value still has one fixed order.
        assert_ne!(natural_cmp("rev01", "rev1"), Ordering::Equal);
        assert_ne!(natural_cmp("Rev1", "rev1"), Ordering::Equal);
    }

    #[test]
    fn a_name_that_says_old_or_new_decides_the_order() {
        assert_eq!(revision_cmp("old", "new"), Ordering::Less);
        assert_eq!(
            revision_cmp("board_new.zip", "board_old.zip"),
            Ordering::Greater
        );
        assert_eq!(revision_cmp("before", "after"), Ordering::Less);
        // Whole words only, and a name with both says nothing.
        assert_eq!(revision_cmp("newport2", "newport10"), Ordering::Less);
        assert_eq!(revision_cmp("old-new-2", "old-new-10"), Ordering::Less);
    }

    #[test]
    fn recent_pairs_are_unique_newest_first_and_capped() {
        let pair = |n: usize| RecentPair {
            old: format!("/b/rev{n}"),
            new: format!("/b/rev{}", n + 1),
        };
        let mut list = Vec::new();
        for n in 0..RECENT_MAX + 3 {
            remember_pair(&mut list, pair(n));
        }
        assert_eq!(list.len(), RECENT_MAX);
        assert_eq!(list[0], pair(RECENT_MAX + 2));
        remember_pair(&mut list, pair(RECENT_MAX));
        assert_eq!(list.len(), RECENT_MAX, "seen before: moved, not added");
        assert_eq!(list[0], pair(RECENT_MAX));
    }

    #[test]
    fn a_recent_pair_names_the_paths_that_are_gone() {
        let pair = RecentPair {
            old: "/a".into(),
            new: "/b".into(),
        };
        assert_eq!(missing_note(&pair, |_| true), None);
        assert_eq!(missing_note(&pair, |p| p == "/a").unwrap(), "can't find /b");
        assert_eq!(
            missing_note(&pair, |_| false).unwrap(),
            "can't find /a or /b"
        );
    }

    #[test]
    fn neighbours_come_nearest_first() {
        let all = names(&["rev1", "rev10", "rev8", "rev9", "rev11"]);
        assert_eq!(
            nearest_names("rev9", all.clone(), RevSide::New, 3),
            ["rev10", "rev8", "rev11"]
        );
        assert_eq!(
            nearest_names("rev9", all, RevSide::Old, 3),
            ["rev8", "rev10", "rev1"]
        );
        assert!(nearest_names("a", names(&["a"]), RevSide::New, 3).is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn siblings_are_fab_folders_beside_the_loaded_one() {
        let root = std::env::temp_dir().join(format!("etchy-siblings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["revA", "revB", "notes", ".hidden"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for d in ["revA", "revB", ".hidden"] {
            std::fs::write(root.join(d).join("board-F_Cu.gtl"), b"x").unwrap();
        }
        std::fs::write(root.join("notes/readme.md"), b"x").unwrap();
        std::fs::write(root.join("revC.zip"), b"x").unwrap();
        std::fs::write(root.join("revD.ZIP"), b"x").unwrap();
        let dirs = find_siblings(&root.join("revA"), RevSide::New);
        let zips = find_siblings(&root.join("revC.zip"), RevSide::New);
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(dirs, [root.join("revB")]);
        assert_eq!(zips, [root.join("revD.ZIP")]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_window_grows_around_its_centre_and_stays_on_screen() {
        let rect = |x, y| Rect::from_min_size(egui::pos2(x, y), egui::vec2(600.0, 460.0));
        let want = egui::vec2(1100.0, 760.0);
        let hd = Some(egui::vec2(1920.0, 1080.0));
        let (size, pos) = grown_window(Some(rect(660.0, 310.0)), hd, want);
        assert_eq!(size, want);
        assert_eq!(pos, Some(egui::pos2(410.0, 160.0)));
        // Near the corner, the title bar must not leave the screen.
        assert_eq!(
            grown_window(Some(rect(0.0, 0.0)), hd, want).1,
            Some(Pos2::ZERO)
        );
        // On a screen to the left, the window stays there.
        let left = grown_window(Some(rect(-1300.0, 300.0)), hd, want)
            .1
            .unwrap();
        assert!(left.x < -1300.0);
        // A small screen caps the size; no window position means no move.
        let (size, pos) = grown_window(None, Some(egui::vec2(1000.0, 700.0)), want);
        assert_eq!(size, egui::vec2(900.0, 630.0));
        assert!(pos.is_none());
    }

    #[test]
    fn drop_hint_only_offers_folders_where_they_work() {
        assert!(picker_drop_hint(false).contains("folder"));
        assert!(!picker_drop_hint(true).to_lowercase().contains("folder"));
    }

    /// Draw the picker once, without a window, with `events` as its input.
    #[cfg(not(target_arch = "wasm32"))]
    fn frame(app: &mut ViewApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, COMPACT_SIZE.into())),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.picker_ui(ui));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_click_picks_the_slot_and_enter_compares() {
        let set = |label: &str| {
            let gerber = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";
            let files = vec![("board-F_Cu.gtl".to_string(), gerber.to_vec())];
            let (board, fmt, warnings) = loader::board_from_bytes(files).unwrap();
            Some(LoadedSource::Board(LoadedBoard {
                kicad: None,
                label: label.into(),
                board,
                fmt,
                warnings,
                native: None,
            }))
        };
        let ctx = egui::Context::default();
        let mut app = ViewApp::new(empty_diff(), String::new(), String::new());
        frame(&mut app, &ctx, vec![]);
        assert!(app.picker_slot() == RevSide::Old);

        // An empty part of the New slot, between its text and its buttons.
        let at = egui::pos2(520.0, 170.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, &ctx, vec![button(true)]);
        frame(&mut app, &ctx, vec![button(false)]);
        assert!(app.picker_slot() == RevSide::New);

        let enter = || {
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]
        };
        app.src_old = set("a");
        frame(&mut app, &ctx, enter());
        assert!(app.jobs.is_empty(), "one side is not enough to compare");
        app.src_new = set("b");
        frame(&mut app, &ctx, enter());
        assert!(app.showing(), "Enter starts the comparison");
    }
}
