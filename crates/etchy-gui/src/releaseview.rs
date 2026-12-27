//! Two releases on screen: the line that says which Gerbers are compared, the list of what one
//! release has and the other does not, and the box to choose other Gerbers.

use super::*;
use crate::loader::ReadZip;
use crate::release::{differences, match_sets, Difference, Match, Of, SetFacts};

/// The folders of the sets that were picked, for the old and the new side.
pub(crate) type Pick = (String, String);

/// A set as the box shows it.
#[derive(Clone, Debug)]
pub(crate) struct SetLine {
    pub folders: Vec<String>,
    /// `Single board, 65 x 25 mm`
    pub title: String,
    /// The part of its folder that tells it from another set with this title.
    pub variant: Option<String>,
    /// `12 Gerbers, 3 drill files, in 5 folders`
    pub about: String,
    pub is_panel: bool,
    /// Why it could not be read.
    pub error: Option<String>,
}

impl SetLine {
    /// With its variant, if another set has the same title.
    fn named(&self) -> String {
        match &self.variant {
            Some(variant) => format!("{} ({variant})", self.title),
            None => self.title.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SideView {
    pub name: String,
    pub sets: Vec<SetLine>,
}

/// What two sources come to if at least one of them is a zip.
#[derive(Clone, Debug)]
pub(crate) struct ReleaseView {
    pub old: SideView,
    pub new: SideView,
    /// The pairs that pass the check for the same board.
    pub fits: Vec<(usize, usize)>,
    /// What is compared, or offered if `why` is there.
    pub picked: Option<(usize, usize)>,
    /// Why nothing was compared.
    pub why: Option<String>,
    /// Sets that could not be read.
    pub notes: Vec<String>,
    /// `None` if one side is no zip, so that there is nothing to look through.
    pub missing: Option<Vec<Difference>>,
    /// The layers that only one of the two compared sets has.
    pub layers: [Vec<String>; 2],
    /// One zip, to view one of its sets without a comparison. Both sides are that zip.
    pub alone: bool,
    /// One side was cut out of a panel.
    pub panel: Option<PanelNotes>,
}

/// What there is to know if a board was cut out of a panel.
#[derive(Clone, Debug)]
pub(crate) struct PanelNotes {
    pub line: String,
    pub evidence: Vec<String>,
    pub warnings: Vec<String>,
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn size_text(size: Option<(i64, i64)>) -> String {
    let mm = |nm: i64| (nm as f64 / 1e6).round() as i64;
    size.map_or("size not known".into(), |(w, h)| {
        format!("{} x {} mm", mm(w), mm(h))
    })
}

/// The sets of a zip that could not be read.
pub(crate) fn unread(source: &LoadedSource) -> Vec<String> {
    match source {
        LoadedSource::Release(r) => Side::of_zip(&r.label, &r.zip).unread(""),
        _ => vec![],
    }
}

/// What a slot of the opening window says about a zip.
pub(crate) fn slot_text(zip: &ReadZip) -> String {
    if let [one] = &zip.sets[..] {
        let layers = one.board.as_ref().map_or(0, |b| b.0.layers.len());
        return count(layers, "layer");
    }
    let sizes: Vec<String> = zip
        .sets
        .iter()
        .map(|s| match &s.board {
            Ok(_) => size_text(s.size),
            Err(_) => "one that can't be read".into(),
        })
        .collect();
    format!("{} sets of Gerbers: {}", zip.sets.len(), sizes.join(", "))
}

/// Whether both of these could be read and have a size.
fn both_read(old: &Side, new: &Side, (a, b): (usize, usize)) -> bool {
    old.facts[a].size.is_some() && new.facts[b].size.is_some()
}

/// One side: its sets, or the one board that it is.
struct Side<'a> {
    label: &'a str,
    zip: Option<&'a ReadZip>,
    boards: Vec<Option<&'a etchy_core::Board>>,
    formats: Vec<Option<&'a etchy_core::GerberFormat>>,
    facts: Vec<SetFacts>,
    lines: Vec<SetLine>,
}

impl<'a> Side<'a> {
    fn of(source: &'a LoadedSource) -> Option<Self> {
        match source {
            LoadedSource::Release(r) => Some(Self::of_zip(&r.label, &r.zip)),
            LoadedSource::Board(b) if b.native.is_none() => {
                let size = etchy_core::board_extent(&b.board);
                let size = size.map(|e| (e[2] - e[0], e[3] - e[1]));
                let line = SetLine {
                    folders: vec![],
                    variant: None,
                    title: format!("Gerbers, {}", size_text(size)),
                    about: count(b.board.layers.len(), "layer"),
                    is_panel: false,
                    error: None,
                };
                Some(Self {
                    label: &b.label,
                    zip: None,
                    boards: vec![Some(&b.board)],
                    formats: vec![b.fmt.as_ref()],
                    facts: vec![SetFacts {
                        size,
                        ..SetFacts::default()
                    }],
                    lines: vec![line],
                })
            }
            _ => None,
        }
    }

    fn of_zip(label: &'a str, zip: &'a ReadZip) -> Self {
        let mut side = Self {
            label,
            zip: Some(zip),
            boards: vec![],
            formats: vec![],
            facts: vec![],
            lines: vec![],
        };
        for own in &zip.sets {
            let set = &own.set;
            let folders: Vec<String> = [&set.folder]
                .into_iter()
                .chain(&set.also)
                .cloned()
                .collect();
            let kind = match own.of() {
                Of::Panel => "Panel",
                Of::Single => "Single board",
                Of::Nothing => "Gerbers without a board",
            };
            let mut about = count(set.gerbers, "Gerber");
            about += &format!(", {}", count(set.drills, "drill file"));
            if folders.len() > 1 {
                about += &format!(", same in {} folders", folders.len());
            }
            side.lines.push(SetLine {
                title: match &own.board {
                    Ok(_) if own.size.is_none() => kind.to_string(),
                    Ok(_) => format!("{kind}, {}", size_text(own.size)),
                    Err(_) => format!("{kind}, could not be read"),
                },
                folders: folders.clone(),
                variant: None,
                about,
                is_panel: own.is_panel,
                error: own.board.as_ref().err().cloned(),
            });
            side.facts.push(SetFacts {
                folders,
                size: own.size.filter(|_| own.board.is_ok()),
                is_panel: own.is_panel,
            });
            side.boards.push(own.board.as_ref().ok().map(|b| &b.0));
            side.formats
                .push(own.board.as_ref().ok().and_then(|b| b.1.as_ref()));
        }
        // Sets that look the same say where they are.
        let own: Vec<(String, Vec<String>)> = (side.lines.iter())
            .map(|l| {
                (
                    l.title.clone(),
                    l.folders[0].split('/').map(str::to_string).collect(),
                )
            })
            .collect();
        for (at, line) in side.lines.iter_mut().enumerate() {
            let same = own
                .iter()
                .enumerate()
                .filter(|(n, o)| *n != at && o.0 == line.title);
            let others: Vec<&Vec<String>> = same.map(|(_, o)| &o.1).collect();
            if others.is_empty() {
                continue;
            }
            // The first folder on the way that is not that of all the others.
            let parts = &own[at].1;
            let differs = |n: &usize| others.iter().any(|o| o.get(*n) != parts.get(*n));
            let at = (0..parts.len()).find(differs).unwrap_or(parts.len() - 1);
            line.about = format!("{}: {}", parts[at], line.about);
            line.variant = Some(parts[at].clone());
        }
        side
    }

    /// The step of the grid that the files of a set are written on, in nm.
    fn grid(&self, at: usize) -> i64 {
        let Some(format) = self.formats[at] else {
            return 0;
        };
        let unit = match format.units {
            etchy_core::gerber::Units::Inches => 25_400_000,
            etchy_core::gerber::Units::Millimeters => 1_000_000,
        };
        unit / 10_i64.pow(u32::from(format.dec_digits).min(9))
    }

    fn sizes(&self) -> String {
        let lower = |s: &String| s[..1].to_lowercase() + &s[1..];
        let titles: Vec<String> = self
            .lines
            .iter()
            .map(|l| format!("a {}", lower(&l.title)))
            .collect();
        // Two variants of one size are one thing here.
        let mut once: Vec<String> = Vec::new();
        for title in titles {
            if !once.contains(&title) {
                once.push(title);
            }
        }
        once.join(" and ")
    }

    /// The sets that could not be read, with the reason.
    fn unread(&self, word: &str) -> Vec<String> {
        let note = |line: &SetLine| {
            let error = line.error.as_ref()?;
            let kind = if line.is_panel {
                "panel"
            } else {
                "single board"
            };
            let folder = line.folders.first().map_or("", String::as_str);
            Some(format!(
                "The {kind} in {folder} of the {word}release could not be read: {error}"
            ))
        };
        self.lines.iter().filter_map(note).collect()
    }

    fn has_single(&self) -> bool {
        self.facts.iter().any(|f| !f.is_panel && f.size.is_some())
    }
}

impl ReleaseView {
    /// `None` if neither side is a zip, or one is something else than Gerbers.
    pub fn new(old: &LoadedSource, new: &LoadedSource, pick: Option<&Pick>) -> Option<Self> {
        let (o, n) = (Side::of(old)?, Side::of(new)?);
        if o.zip.is_none() && n.zip.is_none() {
            return None;
        }
        let is_only = o.boards.len() == 1 && n.boards.len() == 1;
        let no_size = |a: usize, b: usize| o.facts[a].size.is_none() || n.facts[b].size.is_none();
        let fit = |a: usize, b: usize| match (o.boards[a], n.boards[b]) {
            // Nothing to check, so only if there is no choice.
            (Some(_), Some(_)) if no_size(a, b) => is_only,
            (Some(a), Some(b)) => etchy_core::same_board_guard(a, b).is_ok(),
            _ => false,
        };
        let all = (0..o.boards.len()).flat_map(|a| (0..n.boards.len()).map(move |b| (a, b)));
        let fits: Vec<(usize, usize)> = all.filter(|(a, b)| fit(*a, *b)).collect();
        // A set that has gone since is matched again.
        let place = |side: &Side, folder: &String| match side.zip {
            Some(zip) => zip.sets.iter().position(|s| s.set.is_in(folder)),
            None => Some(0),
        };
        let chosen = pick.and_then(|(a, b)| Some((place(&o, a)?, place(&n, b)?)));
        let found = match chosen.filter(|pair| fits.contains(pair)) {
            Some((a, b)) => Match::Pair(a, b),
            None => match_sets(&o.facts, &n.facts, |a, b| fits.contains(&(a, b))),
        };
        let (picked, why) = match found {
            Match::Pair(a, b) => (Some((a, b)), None),
            Match::Ask => (
                None,
                Some("Several Gerbers fit each other. Which ones do you want to compare?".into()),
            ),
            Match::OnlyPanels(a, b) => {
                let single = |side: &Side| {
                    let own = side.lines.iter().find(|l| !l.is_panel && l.error.is_none());
                    own.map_or(String::new(), |l| l.title.replace("Single board, ", ""))
                };
                let text = format!(
                    "The single boards can't be compared: {} in old and {} in new. The panels can.",
                    single(&o),
                    single(&n)
                );
                (Some((a, b)), Some(text))
            }
            Match::Nothing => (None, Some(Self::no_pair(&o, &n))),
        };
        let mut notes = Vec::new();
        for (word, side) in [("old ", &o), ("new ", &n)] {
            notes.extend(side.unread(word));
        }
        let missing = match (o.zip, n.zip) {
            (Some(a), Some(b)) => Some(differences(&a.inventory, &b.inventory)),
            _ => None,
        };
        let view = |side: Side| SideView {
            name: side.label.to_string(),
            sets: side.lines,
        };
        Some(Self {
            old: view(o),
            new: view(n),
            fits,
            picked,
            why,
            notes,
            missing,
            layers: Default::default(),
            alone: false,
            panel: None,
        })
    }

    /// Looks for a single board of one side on a panel of the other, if no two sets fit. Gives
    /// the comparison, or leaves the reason in `why`.
    pub fn compare_on_panel(
        &mut self,
        old: &LoadedSource,
        new: &LoadedSource,
        pick: Option<&Pick>,
    ) -> anyhow::Result<Option<BoardDiff>> {
        if !self.fits.is_empty() {
            return Ok(None);
        }
        let (Some(o), Some(n)) = (Side::of(old), Side::of(new)) else {
            return Ok(None);
        };
        let area = |f: &SetFacts| f.size.map_or(0, |(w, h)| i128::from(w) * i128::from(h));
        let say = |side: &Side, at: usize| side.zip.map_or(at as u64, |z| z.sets[at].layers);
        // Sets that differ in their placement files only are one here.
        let mut seen = std::collections::HashSet::new();
        let mut pairs = Vec::new();
        for a in 0..o.facts.len() {
            for b in 0..n.facts.len() {
                let (x, y) = (area(&o.facts[a]), area(&n.facts[b]));
                // A panel is larger than its board.
                let is_larger = x > 0 && y > 0 && x.max(y) * 2 >= x.min(y) * 3;
                let smaller = if x < y { &o.facts[a] } else { &n.facts[b] };
                let can_be = is_larger && !smaller.is_panel;
                if can_be && seen.insert((say(&o, a), say(&n, b))) {
                    pairs.push((a, b));
                }
            }
        }
        let at = |side: &Side, folder: &String| match side.zip {
            Some(zip) => zip.sets.iter().position(|s| s.set.is_in(folder)),
            None => Some(0),
        };
        let chosen = pick.and_then(|(a, b)| Some((at(&o, a)?, at(&n, b)?)));
        let same_folder = |(a, b): &&(usize, usize)| {
            let own = &o.facts[*a].folders;
            n.facts[*b].folders.iter().any(|f| own.contains(f))
        };
        let named: Vec<(usize, usize)> = pairs.iter().filter(same_folder).copied().collect();
        let pair = match (chosen, &pairs[..], &named[..]) {
            (Some(pair), _, _) if both_read(&o, &n, pair) => pair,
            (_, [one], _) | (_, _, [one]) => *one,
            (_, [], _) => return Ok(None),
            _ => {
                self.fits = pairs;
                self.why = Some(
                    "No two of these are the same board, but one can be on a panel of the other \
                     release. Which ones do you want to compare?"
                        .into(),
                );
                return Ok(None);
            }
        };
        let (a, b) = pair;
        let single_is_old = area(&o.facts[a]) < area(&n.facts[b]);
        let (Some(left), Some(right)) = (o.boards[a], n.boards[b]) else {
            return Ok(None);
        };
        let (single, panel, of_single) = match single_is_old {
            true => (left, right, (&o, a)),
            false => (right, left, (&n, b)),
        };
        let is_named = match single_is_old {
            true => n.facts[b].is_panel,
            false => o.facts[a].is_panel,
        };
        // The cut is tried on a panel of the single board's own release.
        let (side, own) = of_single;
        let check: Vec<&etchy_core::Board> = (0..side.facts.len())
            .filter(|at| *at != own && side.facts[*at].is_panel)
            .filter_map(|at| side.boards[at])
            .collect();
        let request = etchy_core::panel::Request {
            single,
            panel,
            single_is_old,
            is_named,
            check: &check,
            grid_nm: o.grid(a).max(n.grid(b)),
        };
        // A comparison that fails is one more reason. What is missing can still be read.
        let got = match etchy_core::panel::compare_on_panel(&request) {
            Ok(got) => got,
            Err(e) => Err(e.to_string()),
        };
        let got = match got {
            Ok(got) => got,
            Err(why) => {
                // Another pair can still be picked.
                if pairs.iter().any(|p| *p != pair) {
                    self.fits = pairs;
                }
                let before = self.why.take().unwrap_or_default();
                self.why = Some(format!(
                    "{before} etchy also looked for the single board on the panel, but {why}."
                ));
                return Ok(None);
            }
        };
        let (single, panel) = match single_is_old {
            true => (&self.old.sets[a], &self.new.sets[b]),
            false => (&self.new.sets[b], &self.old.sets[a]),
        };
        let of = match got.boards {
            1 => "the board".to_string(),
            boards => format!("one of {boards}"),
        };
        let on = format!("{of} on the panel ({})", panel.title.replace("Panel, ", ""));
        let single = single.named();
        let line = match single_is_old {
            true => format!("Comparing: {single} with {on}"),
            false => format!("Comparing: {on} with {single}"),
        };
        let mut diff = got.diff;
        // The report that is exported has to say it too.
        let said = std::iter::once(format!("{line}, cut out of the panel. {}", got.evidence[0]));
        diff.report
            .warnings
            .extend(said.chain(got.warnings.iter().cloned()));
        self.fits = pairs;
        if !self.fits.contains(&pair) {
            self.fits.push(pair);
        }
        self.picked = Some(pair);
        self.why = None;
        self.panel = Some(PanelNotes {
            line,
            evidence: got.evidence,
            warnings: got.warnings,
        });
        Ok(Some(diff))
    }

    /// The question which set of one zip to view. `None` if there is only one to view.
    pub fn alone(source: &LoadedSource) -> Option<Self> {
        let LoadedSource::Release(r) = source else {
            return None;
        };
        let side = Side::of_zip(&r.label, &r.zip);
        let notes = side.unread("");
        let readable = |at: &usize| side.boards[*at].is_some();
        let fits: Vec<(usize, usize)> = (0..side.lines.len())
            .filter(readable)
            .map(|at| (at, at))
            .collect();
        if fits.len() < 2 {
            return None;
        }
        let own = SideView {
            name: side.label.to_string(),
            sets: side.lines,
        };
        Some(Self {
            picked: fits.iter().find(|(at, _)| !own.sets[*at].is_panel).copied(),
            old: own.clone(),
            new: own,
            fits,
            why: Some("There are several boards in this zip, or a board and its panel.".into()),
            notes,
            missing: None,
            layers: Default::default(),
            alone: true,
            panel: None,
        })
    }

    fn no_pair(old: &Side, new: &Side) -> String {
        if let Some(text) = Self::moved(old, new) {
            return text;
        }
        let mut text = format!(
            "These releases have no Gerbers that can be compared. Old has {}. New has {}.",
            old.sizes(),
            new.sizes()
        );
        let lacks = match (old.has_single(), new.has_single()) {
            (true, false) => "new",
            (false, true) => "old",
            _ => return text,
        };
        text += &format!(" Export the single board of the {lacks} one to compare.");
        text
    }

    /// The same size at another place, which is no different board to a reader.
    fn moved(old: &Side, new: &Side) -> Option<String> {
        let near = |a: i64, b: i64| (a - b).abs() <= 1_000_000.max(a.max(b) / 50);
        let pairs = (0..old.facts.len()).flat_map(|o| (0..new.facts.len()).map(move |n| (o, n)));
        let mut same = pairs.filter(|(o, n)| {
            let (a, b) = (&old.facts[*o], &new.facts[*n]);
            let sizes = a.size.zip(b.size);
            a.is_panel == b.is_panel && sizes.is_some_and(|(a, b)| near(a.0, b.0) && near(a.1, b.1))
        });
        let (o, n) = same.next()?;
        let corner = |side: &Side, at: usize| {
            etchy_core::board_extent(side.boards[at]?).map(|e| (e[0], e[1]))
        };
        let (a, b) = (corner(old, o)?, corner(new, n)?);
        let mm = |nm: i64| (nm as f64 / 1e6).round() as i64;
        let lower = |s: &str| s[..1].to_lowercase() + &s[1..];
        Some(format!(
            "Both releases have a {}, but not at the same place: the new one is {} mm to the right \
             and {} mm up. etchy does not move boards. Export both with the same origin to compare.",
            lower(&new.lines[n].title),
            mm(b.0 - a.0),
            mm(b.1 - a.1)
        ))
    }

    /// The folders of what is compared, to find it again.
    pub fn pick(&self) -> Option<Pick> {
        let (o, n) = self.picked?;
        let folder = |side: &SideView, at: usize| side.sets[at].folders.first().cloned();
        Some((
            folder(&self.old, o).unwrap_or_default(),
            folder(&self.new, n).unwrap_or_default(),
        ))
    }

    /// What the line says about the Gerbers.
    pub fn line(&self) -> String {
        let Some((o, n)) = self.picked else {
            return String::new();
        };
        let (old, new) = (&self.old.sets[o], &self.new.sets[n]);
        if let Some(panel) = &self.panel {
            return panel.line.clone();
        }
        let (old, new) = (old.named(), new.named());
        match old == new {
            true => format!("Comparing: {new}"),
            false => format!("Comparing: {old} with {new}"),
        }
    }

    /// How many things only one of the two has, or has less of.
    pub fn numbers(&self) -> Option<String> {
        let missing = self.missing.as_ref()?;
        let fewer = |old: bool| {
            let is_fewer = |d: &&Difference| (d.old.len() < d.new.len()) == old;
            missing.iter().filter(is_fewer).count()
        };
        let (in_old, in_new) = (
            fewer(true) + self.layers[1].len(),
            fewer(false) + self.layers[0].len(),
        );
        Some(match (in_new, in_old) {
            (0, 0) => "Same kinds and numbers of files".into(),
            (new, 0) => format!("{new} missing in new"),
            (0, old) => format!("{old} missing in old"),
            (new, old) => format!("{new} missing in new, {old} in old"),
        })
    }

    /// Whether there is anything else to compare.
    fn has_choice(&self) -> bool {
        self.fits.len() > 1
    }

    /// The other half of a pair for a set that is clicked: the one that is picked if it fits,
    /// or else the first that does.
    fn pair_for(&self, side: RevSide, at: usize) -> Option<(usize, usize)> {
        let of = |pair: &(usize, usize)| match side {
            RevSide::Old => pair.0,
            RevSide::New => pair.1,
        };
        let other = |pair: &(usize, usize)| match side {
            RevSide::Old => pair.1,
            RevSide::New => pair.0,
        };
        let mut own = self.fits.iter().filter(|pair| of(pair) == at);
        let kept = self.picked.as_ref().map(other);
        let same = own.clone().find(|pair| Some(other(pair)) == kept);
        same.or(own.next()).copied()
    }
}

/// What the box is open for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoxFor {
    /// The user wants other Gerbers, or to see what is missing.
    Look,
    /// Nothing could be compared without asking.
    Ask,
}

/// The box and what is picked in it.
pub(crate) struct ReleaseBox {
    pub why: BoxFor,
    pub view: ReleaseView,
    /// It is there because a file on disk has changed.
    pub reload: bool,
}

enum Act {
    Compare(Pick),
    Close,
}

impl ReleaseBox {
    fn ui(&mut self, ui: &mut egui::Ui, room: egui::Vec2) -> Option<Act> {
        let mut act = None;
        ui.set_width(room.x.clamp(260.0, 680.0));
        let nothing_fits = self.view.fits.is_empty();
        ui.heading(match self.why {
            BoxFor::Look => "The two releases",
            BoxFor::Ask if nothing_fits => "Nothing to compare",
            BoxFor::Ask => "Which Gerbers?",
        });
        if let Some(why) = &self.view.why {
            ui.add(egui::Label::new(why).wrap());
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height((room.y - 90.0).max(80.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(panel) = &self.view.panel {
                    for (title, lines) in [
                        ("Why this is the board", &panel.evidence),
                        ("What to look out for", &panel.warnings),
                    ] {
                        if lines.is_empty() {
                            continue;
                        }
                        ui.label(egui::RichText::new(title).strong());
                        for line in lines {
                            let text = etchy_circuit::clean(&format!("- {line}"));
                            ui.add(egui::Label::new(text).wrap());
                        }
                        ui.add_space(6.0);
                    }
                    ui.separator();
                }
                // What there is to know comes first.
                if nothing_fits {
                    missing_ui(ui, &self.view);
                    ui.add_space(8.0);
                    ui.separator();
                }
                self.sets_ui(ui);
                for note in &self.view.notes {
                    ui.add_space(4.0);
                    let text = egui::RichText::new(etchy_circuit::clean(note)).color(C_COPPER);
                    ui.add(egui::Label::new(text).wrap());
                }
                if !nothing_fits {
                    ui.add_space(8.0);
                    ui.separator();
                    missing_ui(ui, &self.view);
                }
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if !self.view.fits.is_empty() {
                let is_panel = |(o, _): (usize, usize)| self.view.old.sets[o].is_panel;
                let text = match (self.view.alone, self.view.picked.is_some_and(is_panel)) {
                    (true, _) => "Open",
                    (_, true) => "Compare the panels",
                    (_, false) => "Compare",
                };
                let button = egui::Button::new(text);
                if ui.add_enabled(self.view.picked.is_some(), button).clicked() {
                    act = self.view.pick().map(Act::Compare);
                }
            }
            if ui.button("Close").clicked() {
                act = Some(Act::Close);
            }
        });
        act
    }

    /// The sets of both sides. One that fits nothing can't be picked.
    fn sets_ui(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        let view = &self.view;
        let sides = if view.alone { 1 } else { 2 };
        ui.columns(sides, |columns| {
            for (ui, side) in columns.iter_mut().zip([RevSide::Old, RevSide::New]) {
                let (own, picked) = match side {
                    RevSide::Old => (&view.old, view.picked.map(|p| p.0)),
                    RevSide::New => (&view.new, view.picked.map(|p| p.1)),
                };
                if !view.alone {
                    let title = side.word().to_uppercase();
                    ui.label(egui::RichText::new(title).small().strong().weak());
                }
                let name = egui::RichText::new(etchy_circuit::clean(&own.name)).strong();
                ui.add(egui::Label::new(name).truncate());
                for (at, set) in own.sets.iter().enumerate() {
                    let pair = view.pair_for(side, at);
                    let mut tip = set.folders.join("\n");
                    if let Some(error) = &set.error {
                        tip += &format!("\n{error}");
                    } else if pair.is_none() {
                        tip += "\nNo Gerbers of the other side have this size and place";
                    }
                    let is_picked = picked == Some(at);
                    let button = egui::Button::selectable(is_picked, &set.title).truncate();
                    let tip = etchy_circuit::clean(tip.trim());
                    let row = ui.add_enabled(pair.is_some(), button);
                    let row = row.on_hover_text(&tip).on_disabled_hover_text(&tip);
                    if row.clicked() {
                        clicked = pair;
                    }
                    ui.label(egui::RichText::new(&set.about).small().weak());
                }
            }
        });
        if clicked.is_some() {
            self.view.picked = clicked;
        }
    }
}

/// What only one of the releases has, or has more of, side by side.
fn missing_ui(ui: &mut egui::Ui, view: &ReleaseView) {
    let Some(missing) = &view.missing else {
        return;
    };
    if missing.is_empty() && view.layers.iter().all(Vec::is_empty) {
        ui.label(
            "Both have the same kinds and numbers of files. What is in them was not compared.",
        );
        return;
    }
    ui.columns(2, |columns| {
        let titles = ["Missing in new", "Extra in new"];
        for (side, ui) in columns.iter_mut().enumerate() {
            ui.label(egui::RichText::new(titles[side]).strong());
            let own = missing
                .iter()
                .filter(|d| (d.old.len() < d.new.len()) == (side == 1));
            let mut is_empty = true;
            let (sign, color) = [("-", C_REMOVED), ("+", C_ADDED)][side];
            let mut row = |text: String, files: &[String]| {
                is_empty = false;
                let text = etchy_circuit::clean(&format!("{sign} {text}"));
                let label = egui::Label::new(egui::RichText::new(text).color(color)).wrap();
                const MOST: usize = 30;
                let mut tip = files
                    .iter()
                    .take(MOST)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                if files.len() > MOST {
                    tip += &format!("\nand {} more", files.len() - MOST);
                }
                let label = ui.add(label);
                if !tip.is_empty() {
                    label.on_hover_text(etchy_circuit::clean(&tip));
                }
            };
            for d in own {
                row(d.text(), if side == 1 { &d.new } else { &d.old });
            }
            for layer in &view.layers[side] {
                row(format!("Layer {layer}"), &[]);
            }
            if is_empty {
                ui.label(egui::RichText::new("Nothing").weak());
            }
        }
    });
}

impl ViewApp {
    /// The line under the title. It is there whenever a zip is compared.
    pub(crate) fn release_line_ui(&mut self, ui: &mut egui::Ui) {
        let Some(view) = &self.release else { return };
        let mut open = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(etchy_circuit::clean(&view.line())).color(C_CREAM));
            open |= view.panel.is_some() && ui.small_button("How").clicked();
            open |= view.has_choice() && ui.small_button("Change").clicked();
            if !view.notes.is_empty() {
                let text = match view.notes.len() {
                    1 => "1 set could not be read".to_string(),
                    n => format!("{n} sets could not be read"),
                };
                let label = ui.label(egui::RichText::new(text).color(C_COPPER));
                label.on_hover_text(etchy_circuit::clean(&view.notes.join("\n")));
            }
            if let Some(numbers) = view.numbers() {
                ui.separator();
                ui.label(numbers);
                open |= ui.small_button("Show").clicked();
            }
        });
        // The first is the most important, and the others are in the box.
        if let Some(first) = view.panel.as_ref().and_then(|p| p.warnings.first()) {
            let text = egui::RichText::new(etchy_circuit::clean(first)).color(C_COPPER);
            ui.add(egui::Label::new(text).truncate());
        }
        if open {
            self.release_box = Some(ReleaseBox {
                why: BoxFor::Look,
                view: view.clone(),
                reload: false,
            });
        }
    }

    /// The box over everything else, if it is open.
    pub(crate) fn release_box_ui(&mut self, ctx: &egui::Context) {
        let Some(open) = &mut self.release_box else {
            return;
        };
        let room = ctx.content_rect().size() - egui::vec2(40.0, 50.0);
        let modal = egui::Modal::new(egui::Id::new("release_box"));
        let modal = modal.show(ctx, |ui| open.ui(ui, room));
        let close = modal.should_close();
        match modal.inner {
            Some(Act::Compare(pick)) => self.compare_picked(pick, ctx),
            Some(Act::Close) => self.close_release_box(),
            None if close => self.close_release_box(),
            None => {}
        }
    }
}
