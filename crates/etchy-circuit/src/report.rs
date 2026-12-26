//! The result of a comparison as text, Markdown, HTML and JSON.
//!
//! The three readable formats are drawn from the same rows, so they always say
//! the same thing.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::board_report::{board_lines, BoardLines, BoardResult, Listed, HEADING};
use crate::nets::{sheet_paths_changed, NetChange, NetChanges, NetKind, SheetRename};
use crate::parts::same_value;
use crate::variants::VariantChange;
use crate::warnings::{grouped, Warning};
use crate::{
    Comparison, Part, PartChange, Pin, FIELD_FITTED, FIELD_FOOTPRINT, FIELD_ON_BOARD, FIELD_VALUE,
};

/// What was read for one revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SideInfo {
    pub label: String,
    pub parts: usize,
    pub nets: usize,
    pub variants: usize,
    /// Every warning in full. The readable formats group repeated ones.
    pub warnings: Vec<Warning>,
    /// How the schematic agrees with its boards, or why that was not checked. Empty if the
    /// caller has nothing to say about it.
    pub boards: Vec<BoardResult>,
}

/// The whole result. Its JSON form has its own schema, apart from the board
/// report's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CircuitReport {
    pub schema_version: u32,
    /// Always `circuit`.
    pub kind: &'static str,
    pub tool_version: &'static str,
    /// The design tool that read the files, with its version.
    pub read_with: String,
    any_changes: bool,
    pub by_designator_only: bool,
    pub old: SideInfo,
    pub new: SideInfo,
    pub parts: Vec<PartChange>,
    pub nets: NetChanges,
    pub variants: Vec<VariantChange>,
}

const COMPARED_BY_DESIGNATOR: &str =
    "Fewer than half the parts kept their identity, so parts were matched by designator only.";

impl CircuitReport {
    pub fn new(c: Comparison, old: SideInfo, new: SideInfo, read_with: String) -> Self {
        let part_changed = |p: &PartChange| !matches!(p, PartChange::Replaced { .. });
        let any_changes = c.parts.iter().any(part_changed)
            || !c.variants.is_empty()
            || c.nets
                .changes
                .iter()
                .any(|n| n.kind != NetKind::AutoRenamed);
        Self {
            schema_version: 1,
            kind: "circuit",
            tool_version: env!("CARGO_PKG_VERSION"),
            read_with,
            any_changes,
            by_designator_only: c.by_designator_only,
            old,
            new,
            parts: c.parts,
            nets: c.nets,
            variants: c.variants,
        }
    }

    /// Whether the revisions differ. Net names the design tool made up, and
    /// parts placed again with nothing different, do not count.
    pub fn any_changes(&self) -> bool {
        self.any_changes
    }

    pub fn summary(&self) -> String {
        let sections = self.sections();
        let names = sections
            .iter()
            .flat_map(|s| &s.rows)
            .map(|r| r.name.chars().count());
        // One very long name should not push every other row to the right.
        let width = names.filter(|n| *n <= 30).max().unwrap_or(0).max(10);
        let boards = self.board_lines();
        let mut about_boards = String::new();
        if !boards.lines.is_empty() {
            about_boards = format!("{}\n", HEADING.to_uppercase());
            for (mark, line) in &boards.lines {
                about_boards += &format!("{mark} {line}\n");
            }
        }
        let mut out = String::new();
        if boards.first {
            out += &about_boards;
        }
        for section in sections.iter().filter(|s| s.count > 0) {
            out += &format!("{} ({})\n", section.title.to_uppercase(), section.count);
            for row in &section.rows {
                out += &format!(
                    "{} {:<width$} {}\n",
                    row.mark,
                    row.name,
                    row.main.join(", ")
                );
                if !row.other.is_empty() {
                    out += &format!("{:width$}   {}\n", "", row.other.join(", "));
                }
            }
        }
        if !boards.first {
            out += &about_boards;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        for line in self.closing(&sections) {
            out += &line;
            out.push('\n');
        }
        out
    }

    pub fn markdown(&self) -> String {
        let sections = self.sections();
        let mut out = format!(
            "### Circuit changes: {} → {}\n",
            md(&clean(&self.old.label)),
            md(&clean(&self.new.label))
        );
        let boards = self.board_lines();
        let mut about_boards = String::new();
        if !boards.lines.is_empty() {
            about_boards = format!("\n**{HEADING}**\n\n");
            for (mark, line) in &boards.lines {
                let mark = if *mark == '!' { "`!` " } else { "" };
                about_boards += &format!("- {mark}{}\n", md(line));
            }
        }
        if boards.first {
            out += &about_boards;
        }
        for section in sections.iter().filter(|s| s.count > 0) {
            out += &format!(
                "\n**{} ({})**\n\n| | Name | Change |\n|---|---|---|\n",
                section.title, section.count
            );
            for row in &section.rows {
                let mut change = md(&row.main.join(", "));
                if !row.other.is_empty() {
                    change += "<br>";
                    change += &md(&row.other.join(", "));
                }
                out += &format!("| `{}` | {} | {change} |\n", row.mark, md(&row.name));
            }
        }
        if !boards.first {
            out += &about_boards;
        }
        for line in self.closing(&sections) {
            out += &format!("\n{}\n", md(&line));
        }
        out
    }

    pub fn html(&self) -> String {
        let sections = self.sections();
        let (old, new) = (html(&clean(&self.old.label)), html(&clean(&self.new.label)));
        let mut out = format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>etchy circuit changes: {old} → {new}</title>\n{STYLE}</head><body>\n\
             <h1>Circuit changes</h1>\n<p>{old} → {new}</p>\n"
        );
        let boards = self.board_lines();
        let mut about_boards = String::new();
        if !boards.lines.is_empty() {
            about_boards = format!("<h2>{HEADING}</h2>\n<table>\n");
            for (mark, line) in &boards.lines {
                about_boards += &format!("<tr><td>{mark}</td><td>{}</td></tr>\n", html(line));
            }
            about_boards += "</table>\n";
        }
        if boards.first {
            out += &about_boards;
        }
        for section in sections.iter().filter(|s| s.count > 0) {
            out += &format!("<h2>{} ({})</h2>\n<table>\n", section.title, section.count);
            for row in &section.rows {
                let mut change = html(&row.main.join(", "));
                if !row.other.is_empty() {
                    change += "<br>";
                    change += &html(&row.other.join(", "));
                }
                out += &format!(
                    "<tr><td>{}</td><th scope=\"row\">{}</th><td>{change}</td></tr>\n",
                    row.mark,
                    html(&row.name)
                );
            }
            out += "</table>\n";
        }
        if !boards.first {
            out += &about_boards;
        }
        for line in self.closing(&sections) {
            out += &format!("<p>{}</p>\n", html(&line));
        }
        out + "</body></html>\n"
    }

    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("the report has only text keys")
    }

    /// What to say about the boards, under [`Self::BOARD_HEADING`].
    pub fn board_lines(&self) -> BoardLines {
        let listed = Listed::new(&self.parts, &self.nets.changes);
        board_lines(&self.old.boards, &self.new.boards, &listed)
    }

    pub const BOARD_HEADING: &'static str = HEADING;

    /// The rows behind every readable format, for a viewer that draws its own.
    pub fn sections(&self) -> [Section; 5] {
        let facts = Facts::new(self);
        let net_rows: Vec<Row> = self
            .nets
            .changes
            .iter()
            .enumerate()
            .filter(|(_, c)| !matches!(c.kind, NetKind::Renamed | NetKind::AutoRenamed))
            .map(|(i, c)| facts.net_row(c).with(RowDetail::Net(i)))
            .collect();
        let (renames, rename_rows) = self.renames();
        let part_rows = facts.part_rows(&self.parts);
        let variant_rows = variant_rows(&self.variants);
        let renumbered: Vec<Row> = self
            .parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p {
                PartChange::Renumbered { old, new } => {
                    let row = Row::new('=', new, vec![format!("was {}", shown_name(old))]);
                    Some(row.with(RowDetail::Renumbered(i)))
                }
                _ => None,
            })
            .collect();
        [
            Section::new(SectionKind::Nets, "Nets", net_rows.len(), net_rows),
            Section::new(
                SectionKind::RenamedNets,
                "Renamed nets",
                renames,
                rename_rows,
            ),
            Section::new(SectionKind::Parts, "Parts", part_rows.len(), part_rows),
            Section::new(
                SectionKind::Variants,
                "Variants",
                variant_rows.len(),
                variant_rows,
            ),
            Section::new(
                SectionKind::RenumberedParts,
                "Renumbered parts",
                renumbered.len(),
                renumbered,
            ),
        ]
    }

    /// The number of renamed nets, and a row for each. Nets renamed only by a
    /// sheet rename share one row.
    fn renames(&self) -> (usize, Vec<Row>) {
        let sheets = &self.nets.sheet_renames;
        let mut rows: Vec<Row> = sheets
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let text = format!(
                    "now {} in the names of {}",
                    clean(&s.new),
                    count(s.nets, "net")
                );
                Row::new('=', &s.old, vec![text]).with(RowDetail::SheetRename(i))
            })
            .collect();
        let mut total = 0;
        for (i, change) in self.nets.changes.iter().enumerate() {
            let (NetKind::Renamed, Some(old), Some(new)) = (change.kind, &change.old, &change.new)
            else {
                continue;
            };
            total += 1;
            if !sheets.iter().any(|s| is_part_of(s, old, new)) {
                let row = Row::new('=', old, vec![format!("now {}", shown_name(new))]);
                rows.push(row.with(RowDetail::Net(i)));
            }
        }
        (total, rows)
    }

    /// The old and new names of the nets that one sheet rename stands for.
    pub fn renamed_by_sheet(&self, sheet: usize) -> Vec<(String, String)> {
        let Some(sheet) = self.nets.sheet_renames.get(sheet) else {
            return vec![];
        };
        self.nets_of_sheet(sheet)
            .map(|(old, new)| (clean(&old), clean(&new)))
            .collect()
    }

    /// The same names as the design has them.
    pub(crate) fn nets_of_sheet<'a>(
        &'a self,
        sheet: &'a SheetRename,
    ) -> impl Iterator<Item = (String, String)> + 'a {
        let renamed = self.nets.changes.iter();
        renamed
            .filter(|c| c.kind == NetKind::Renamed)
            .filter_map(|c| Some((c.old.as_ref()?, c.new.as_ref()?)))
            .filter(|(old, new)| is_part_of(sheet, old, new))
            .map(|(old, new)| (old.clone(), new.clone()))
    }

    /// The lines after the lists: totals, what was read, and anything the reader
    /// should know about how.
    pub fn closing(&self, sections: &[Section; 5]) -> Vec<String> {
        let [nets, renames, parts, variants, renumbered] = sections;
        let mut lines = Vec::new();
        if self.any_changes {
            let mut totals = format!(
                "{}, {}, {}",
                count(nets.count, "net change"),
                count(renames.count, "rename"),
                count(parts.count, "part change")
            );
            if variants.count > 0 {
                totals += &format!(", {}", count(variants.count, "variant change"));
            }
            if renumbered.count > 0 {
                totals += &format!(", {} renumbered", count(renumbered.count, "part"));
            }
            lines.push(totals + ".");
        } else {
            lines.push("No changes.".into());
        }

        let auto = self.nets.changes.iter();
        let auto = auto.filter(|c| c.kind == NetKind::AutoRenamed).count();
        if auto > 0 {
            lines.push(format!("{} changed.", count(auto, "made-up net name")));
        }
        let replaced: Vec<String> = self
            .parts
            .iter()
            .filter_map(|p| match p {
                PartChange::Replaced { designator } => Some(clean(designator)),
                _ => None,
            })
            .collect();
        if !replaced.is_empty() {
            lines.push(format!(
                "Placed again on the sheet: {}",
                replaced.join(", ")
            ));
        }

        let any_variants = self.old.variants + self.new.variants > 0;
        let read = |s: &SideInfo| {
            let (parts, nets) = (count(s.parts, "part"), count(s.nets, "net"));
            if any_variants {
                format!("{parts}, {nets} and {}", count(s.variants, "variant"))
            } else {
                format!("{parts} and {nets}")
            }
        };
        lines.push(format!(
            "Read {}, then {}.",
            read(&self.old),
            read(&self.new)
        ));
        lines.push(format!("Read with {}", clean(&self.read_with)));
        lines.extend(self.board_lines().notes);
        if self.by_designator_only {
            lines.push(COMPARED_BY_DESIGNATOR.into());
        }
        for (side, info) in [("old", &self.old), ("new", &self.new)] {
            for warning in grouped(&info.warnings) {
                lines.push(format!("Warning, {side} revision: {}", clean(&warning)));
            }
        }
        lines
    }
}

fn is_part_of(sheet: &SheetRename, old: &str, new: &str) -> bool {
    sheet_paths_changed(old, new).is_some_and(|(o, n)| sheet.old == o && sheet.new == n)
}

/// A row for each part a variant changed on, and for each new or removed variant.
fn variant_rows(changes: &[VariantChange]) -> Vec<Row> {
    let base = |text: &Option<String>| match text {
        None => "(as in the base design)".to_string(),
        text => shown(text),
    };
    let mut rows: Vec<Row> = Vec::new();
    let mut last: Option<(&str, &str)> = None;
    for (i, change) in changes.iter().enumerate() {
        let detail = RowDetail::Variant(i);
        match change {
            VariantChange::Added { variant } => {
                rows.push(Row::new('+', variant, vec!["new variant".into()]).with(detail));
            }
            VariantChange::Removed { variant } => {
                rows.push(Row::new('-', variant, vec!["removed".into()]).with(detail));
            }
            VariantChange::Field {
                variant,
                designator,
                field,
                old,
                new,
            } => {
                let base = |text: &Option<String>| match text {
                    None if field.contains(" (unit ") => "(as the part)".to_string(),
                    text => base(text),
                };
                let text = format!("{} {} -> {}", clean(field), base(old), base(new));
                match rows.last_mut() {
                    Some(row) if last == Some((variant, designator)) => row.main.push(text),
                    _ => {
                        let text = format!("{}: {text}", clean(designator));
                        rows.push(Row::new('~', variant, vec![text]).with(detail));
                    }
                }
                last = Some((variant, designator));
            }
        }
    }
    rows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Nets,
    RenamedNets,
    Parts,
    Variants,
    RenumberedParts,
}

/// The changes of one kind.
#[derive(Clone, Debug)]
pub struct Section {
    pub kind: SectionKind,
    pub title: &'static str,
    /// May be more than the number of rows, if one row stands for several nets.
    pub count: usize,
    pub rows: Vec<Row>,
}

impl Section {
    fn new(kind: SectionKind, title: &'static str, count: usize, rows: Vec<Row>) -> Self {
        Self {
            kind,
            title,
            count,
            rows,
        }
    }
}

/// Shown first, in this order. Everything else goes on the second line.
const MAIN_FIELDS: [&str; 3] = [FIELD_VALUE, FIELD_FOOTPRINT, FIELD_FITTED];

/// What a row can say more about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowDetail {
    /// A place in [`NetChanges::changes`].
    Net(usize),
    /// A place in [`NetChanges::sheet_renames`].
    SheetRename(usize),
    /// The first change of the part, as a place in [`CircuitReport::parts`].
    Part(usize),
    /// A place in [`CircuitReport::parts`].
    Renumbered(usize),
    /// The first change of the row, as a place in [`CircuitReport::variants`].
    Variant(usize),
}

impl RowDetail {
    /// Whether the row can show the nets behind it, with their pins or names.
    pub fn has_nets(self) -> bool {
        matches!(self, Self::Net(_) | Self::SheetRename(_))
    }
}

/// One line of a list. Characters that could hide or forge text are spelled out,
/// but nothing is escaped for HTML or Markdown.
#[derive(Clone, Debug)]
pub struct Row {
    /// `!` a net changed, `=` only a name changed, `~` changed, `+` added, `-`
    /// removed.
    pub mark: char,
    pub name: String,
    pub main: Vec<String>,
    /// Less important changes, on a second line.
    pub other: Vec<String>,
    pub detail: Option<RowDetail>,
}

impl Row {
    fn new(mark: char, name: &str, main: Vec<String>) -> Self {
        Self {
            mark,
            name: shown_name(name),
            main,
            other: vec![],
            detail: None,
        }
    }

    fn with(mut self, detail: RowDetail) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// What the rows need to know about the rest of the report.
struct Facts<'a> {
    added_parts: BTreeSet<&'a str>,
    /// For the pins of added parts, the nets they are on now, and whether each
    /// net was there before.
    gained_on: BTreeMap<&'a Pin, Vec<(&'a str, bool)>>,
    /// For the pins of removed parts, the old nets they were on.
    lost_from: BTreeMap<&'a Pin, Vec<&'a str>>,
    added_nets: BTreeSet<&'a str>,
    removed_nets: BTreeSet<&'a str>,
}

impl<'a> Facts<'a> {
    fn new(report: &'a CircuitReport) -> Self {
        let mut facts = Self {
            added_parts: report
                .parts
                .iter()
                .filter_map(|p| match p {
                    PartChange::Added(part) => Some(part.designator.as_str()),
                    _ => None,
                })
                .collect(),
            gained_on: BTreeMap::new(),
            lost_from: BTreeMap::new(),
            added_nets: BTreeSet::new(),
            removed_nets: BTreeSet::new(),
        };
        for change in &report.nets.changes {
            if let Some(new) = &change.new {
                for pin in &change.gained {
                    let nets = facts.gained_on.entry(pin).or_default();
                    nets.push((new, change.old.is_some()));
                }
                if change.old.is_none() {
                    facts.added_nets.insert(new);
                }
            }
            if let Some(old) = &change.old {
                for pin in &change.from_removed_parts {
                    facts.lost_from.entry(pin).or_default().push(old);
                }
                if change.new.is_none() {
                    facts.removed_nets.insert(old);
                }
            }
        }
        facts
    }

    fn net_row(&self, change: &NetChange) -> Row {
        let mut items = Vec::new();
        match (&change.old, &change.new) {
            (None, _) => items.push("new net".to_string()),
            (_, None) => items.push("removed".to_string()),
            (Some(old), Some(new)) if old != new => items.push(format!("was {}", shown_name(old))),
            _ => {}
        }
        for old in &change.joined_from {
            let how = if change.old.is_none() {
                "split from"
            } else if self.removed_nets.contains(old.as_str()) {
                "joined with"
            } else {
                "took pins from"
            };
            items.push(format!("{how} {}", clean(old)));
        }
        for new in &change.split_into {
            let how = if change.new.is_none() {
                "now part of"
            } else if self.added_nets.contains(new.as_str()) {
                "split off"
            } else {
                "gave pins to"
            };
            items.push(format!("{how} {}", clean(new)));
        }

        let mut removed = change.from_removed_parts.clone();
        let mut last = Vec::new();
        for pin in &change.lost {
            let text = format!("lost {}", clean(&pin.to_string()));
            // A pin listed twice belongs once to a removed part.
            match removed.iter().position(|p| p == pin) {
                Some(i) => {
                    removed.remove(i);
                    last.push(text + " (removed part)");
                }
                None => items.push(text),
            }
        }
        items.append(&mut last);
        for pin in &change.gained {
            let text = format!("gained {}", clean(&pin.to_string()));
            if self.added_parts.contains(pin.part.as_str()) {
                last.push(text + " (new part)");
            } else {
                items.push(text);
            }
        }
        items.append(&mut last);
        let name = change.new.as_ref().or(change.old.as_ref());
        Row::new('!', name.map_or("", String::as_str), items)
    }

    /// Changed parts, then added, then removed.
    fn part_rows(&self, changes: &[PartChange]) -> Vec<Row> {
        let mut changed: BTreeMap<&str, Vec<(usize, String)>> = BTreeMap::new();
        let mut first: BTreeMap<&str, usize> = BTreeMap::new();
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        for (i, change) in changes.iter().enumerate() {
            let detail = RowDetail::Part(i);
            match change {
                PartChange::Added(part) => added.push(self.added_row(part).with(detail)),
                PartChange::Removed(part) => removed.push(self.removed_row(part).with(detail)),
                PartChange::Field {
                    designator,
                    field,
                    old,
                    new,
                    same_value,
                } => {
                    // `value (unit B)` belongs with the value.
                    let (own, unit) = field.split_once(" (unit ").unwrap_or((field, ""));
                    let shown = |text: &Option<String>| match text {
                        None if !unit.is_empty() => "(as the part)".into(),
                        text => shown(text),
                    };
                    let rank = MAIN_FIELDS
                        .iter()
                        .position(|f| *f == own)
                        .unwrap_or(MAIN_FIELDS.len());
                    let mut text = format!("{} {} -> {}", clean(field), shown(old), shown(new));
                    if *same_value {
                        text += " (same value, written differently)";
                    }
                    first.entry(designator).or_insert(i);
                    changed.entry(designator).or_default().push((rank, text));
                }
                PartChange::Pin {
                    designator,
                    number,
                    old,
                    new,
                } => {
                    let number = clean(number);
                    let text = match (old, new) {
                        (None, _) => format!("pin {number} added ({})", shown(new)),
                        (_, None) => format!("pin {number} removed ({})", shown(old)),
                        _ => format!("pin {number} name {} -> {}", shown(old), shown(new)),
                    };
                    first.entry(designator).or_insert(i);
                    changed
                        .entry(designator)
                        .or_default()
                        .push((MAIN_FIELDS.len() + 1, text));
                }
                PartChange::Renumbered { .. } | PartChange::Replaced { .. } => {}
            }
        }
        let mut rows: Vec<Row> = changed
            .into_iter()
            .map(|(designator, mut items)| {
                items.sort_by_key(|(rank, _)| *rank);
                let (main, other): (Vec<_>, Vec<_>) =
                    items.into_iter().partition(|(r, _)| *r < MAIN_FIELDS.len());
                let texts = |v: Vec<(usize, String)>| v.into_iter().map(|(_, t)| t).collect();
                let detail = RowDetail::Part(first[designator]);
                let mut row = Row::new('~', designator, texts(main)).with(detail);
                row.other = texts(other);
                if row.main.is_empty() {
                    row.main = std::mem::take(&mut row.other);
                }
                row
            })
            .collect();
        rows.append(&mut added);
        rows.append(&mut removed);
        rows
    }

    fn added_row(&self, part: &Part) -> Row {
        let mut items = Vec::new();
        let mut joined = BTreeSet::new();
        for number in part.pins.keys() {
            let nets = self.gained_on.get(&Pin::new(&part.designator, number));
            let nets = nets.map_or(&[][..], Vec::as_slice);
            joined.extend(
                nets.iter()
                    .filter(|(_, before)| *before)
                    .map(|(net, _)| *net),
            );
            items.push(format!(
                "{} on {}",
                clean(number),
                on_nets(nets.iter().map(|n| n.0))
            ));
        }
        if part.pins.len() == 2 && joined.len() > 1 && !is_capacitor(part) {
            items.push(format!("joins {}", on_nets(joined.into_iter())));
        }
        part_row('+', part, items)
    }

    fn removed_row(&self, part: &Part) -> Row {
        let items = part
            .pins
            .keys()
            .map(|number| {
                let nets = self.lost_from.get(&Pin::new(&part.designator, number));
                let nets = nets.into_iter().flatten().copied();
                format!("{} was on {}", clean(number), on_nets(nets))
            })
            .collect();
        part_row('-', part, items)
    }
}

/// `100nF, 0402: 1 on 3V3, 2 on GND`
fn part_row(mark: char, part: &Part, mut items: Vec<String>) -> Row {
    let field = |f: &str| part.fields.get(f).filter(|v| !v.is_empty());
    let mut about: Vec<String> = [FIELD_VALUE, FIELD_FOOTPRINT]
        .iter()
        .filter_map(|f| field(f).map(|v| clean(v)))
        .collect();
    for (f, text) in [
        (FIELD_FITTED, "not fitted"),
        (FIELD_ON_BOARD, "not on the board"),
    ] {
        if field(f).is_some_and(|v| v == "no") {
            about.push(text.into());
        }
    }
    if items.is_empty() {
        items.push("no pins".into());
    }
    if !about.is_empty() {
        items[0] = format!("{}: {}", about.join(", "), items[0]);
    }
    Row::new(mark, &part.designator, items)
}

fn on_nets<'a>(nets: impl Iterator<Item = &'a str>) -> String {
    let nets: Vec<String> = nets.map(clean).collect();
    if nets.is_empty() {
        "no net".into()
    } else {
        nets.join(" and ")
    }
}

/// A capacitor sits between two nets without connecting them. Any part this is
/// not sure about is treated as a link, including a `C` of zero ohms.
fn is_capacitor(part: &Part) -> bool {
    let number = part.designator.strip_prefix('C');
    let zero = |v: &String| same_value(v, "0R");
    number.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        && !part.fields.get(FIELD_VALUE).is_some_and(zero)
}

pub(crate) fn count(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {what}{s}")
}

fn shown(text: &Option<String>) -> String {
    match text {
        None => "(none)".into(),
        Some(t) if t.is_empty() => "(empty)".into(),
        Some(t) => shown_name(t),
    }
}

/// Without quotes a space at either end would look like no change at all.
fn shown_name(text: &str) -> String {
    if text.trim() == text {
        clean(text)
    } else {
        format!("\"{}\"", clean(text))
    }
}

/// Spells out characters that would start a new line, move the cursor, reorder
/// the text or not show at all, so a name can't disguise a change.
pub fn clean(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().fold(String::new(), |mut out, c| {
        if hidden(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
        out
    })
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Escapes Markdown and HTML. `@` is escaped too, so a net name in a pull
/// request comment can't notify someone.
fn md(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '@' => out += "&#64;",
            '\\' | '`' | '*' | '_' | '[' | ']' | '|' | '~' => out.extend(['\\', c]),
            _ => out.push(c),
        }
        out
    })
}

const STYLE: &str = "<style>\n\
:root{color-scheme:light dark}\n\
body{font:15px/1.5 system-ui,sans-serif;max-width:70rem;margin:2rem auto;padding:0 1rem}\n\
h2{font-size:1.1rem;margin:1.5rem 0 .5rem}\n\
table{border-collapse:collapse;width:100%}\n\
td,th{border-bottom:1px solid #8886;padding:.3rem .6rem;text-align:left;vertical-align:top;overflow-wrap:anywhere}\n\
td:first-child,th{font-family:ui-monospace,monospace}\n\
td:first-child{width:1rem}\n\
th{width:14rem}\n\
</style>\n";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part};
    use crate::{compare, Circuit, WarningKind, FIELD_FITTED};

    fn side(label: &str, parts: usize, nets: usize) -> SideInfo {
        SideInfo {
            label: label.into(),
            parts,
            nets,
            variants: 0,
            warnings: vec![],
            boards: vec![],
        }
    }

    fn report(old: &Circuit, new: &Circuit) -> CircuitReport {
        CircuitReport::new(
            compare(old, new).unwrap(),
            side("old", old.parts().len(), old.nets().len()),
            side("new", new.parts().len(), new.nets().len()),
            "KiCad 10.0.5".into(),
        )
    }

    fn with(mut part: Part, field: &str, value: &str) -> Part {
        part.fields.insert(field.into(), value.into());
        part
    }

    fn spec_example() -> CircuitReport {
        let parts = |r12: &str| {
            vec![
                part("C1", "c1", "100nF", 2),
                part("R12", "r12", r12, 2),
                part("U4", "u4", "IMU", 8),
                part("U7", "u7", "LDO", 3),
            ]
        };
        let old = circuit(
            parts("10k"),
            &[
                ("3V3_IMU", "U4.8 C1.1"),
                ("GND", "C1.2 U4.1"),
                ("SPI1_CK", "U4.2 R12.1"),
            ],
        );
        let mut new_parts = parts("100k");
        new_parts.push(with(
            part("C41", "c41", "100nF", 2),
            FIELD_FOOTPRINT,
            "0402",
        ));
        let new = circuit(
            new_parts,
            &[
                ("3V3_IMU", "U7.3 C1.1 C41.1"),
                ("GND", "C1.2 U4.1 C41.2"),
                ("SPI1_SCK", "U4.2 R12.1"),
            ],
        );
        CircuitReport::new(
            compare(&old, &new).unwrap(),
            side("old/main.kicad_sch", 412, 268),
            side("new/main.kicad_sch", 413, 268),
            "KiCad 10.0.5".into(),
        )
    }

    #[test]
    fn summary_matches_the_spec_example() {
        let want = "\
NETS (2)
! 3V3_IMU    lost U4.8, gained U7.3, gained C41.1 (new part)
! GND        gained C41.2 (new part)
RENAMED NETS (1)
= SPI1_CK    now SPI1_SCK
PARTS (2)
~ R12        value 10k -> 100k
+ C41        100nF, 0402: 1 on 3V3_IMU, 2 on GND

2 net changes, 1 rename, 2 part changes.
Read 412 parts and 268 nets, then 413 parts and 268 nets.
Read with KiCad 10.0.5
";
        let report = spec_example();
        assert_eq!(report.summary(), want);
        assert!(report.any_changes());
    }

    #[test]
    fn json_matches_the_snapshot() {
        let got = spec_example()
            .json()
            .replace(env!("CARGO_PKG_VERSION"), "VERSION");
        assert_eq!(
            got.trim(),
            include_str!("../tests/expected/circuit-v1.json").trim(),
            "\n{got}"
        );
    }

    #[test]
    fn auto_renames_are_counted_not_listed() {
        let parts = || vec![part("R1", "a", "1k", 2)];
        let old = circuit(parts(), &[("Net-(R1-Pad1)", "R1.1")]);
        let new = circuit(parts(), &[("Net-(R1-A)", "R1.1")]);
        let r = report(&old, &new);
        assert!(!r.any_changes());
        for text in [r.summary(), r.markdown(), r.html()] {
            assert!(text.contains("1 made-up net name changed"), "{text}");
            assert!(!text.contains("R1-A"), "{text}");
        }
        assert!(r.summary().starts_with("No changes.\n"));
    }

    #[test]
    fn html_and_markdown_escape_names() {
        let parts = |v: &str| vec![part("R1", "a", v, 2), part("R2", "b", "1k", 2)];
        let old = circuit(parts("1k"), &[("<b>|x", "R1.1 R2.1")]);
        let new = circuit(parts("`@me` & [a](b)"), &[("<b>|x", "R1.1")]);
        let r = report(&old, &new);
        let html = r.html();
        assert!(
            html.contains("&lt;b&gt;|x") && !html.contains("<b>|x"),
            "{html}"
        );
        assert!(html.contains("&amp; [a]"));
        let md = r.markdown();
        assert!(md.contains("&lt;b&gt;\\|x") && !md.contains("<b>"), "{md}");
        assert!(md.contains("\\`&#64;me\\` &amp; \\[a\\](b)"), "{md}");
    }

    #[test]
    fn labels_and_warnings_are_escaped() {
        let c = circuit(vec![part("R1", "a", "1k", 1)], &[]);
        let mut old = side("<i>old", 1, 0);
        let text = "pin <u>P1.1";
        old.warnings
            .push(Warning::new(WarningKind::PinOnSeveralNets, "P1.1", text));
        let r = CircuitReport::new(
            compare(&c, &c).unwrap(),
            old,
            side("new", 1, 0),
            "<s>KiCad".into(),
        );
        for text in [r.markdown(), r.html()] {
            for tag in ["<i>", "<u>", "<s>"] {
                assert!(!text.contains(tag), "{tag} in {text}");
            }
            assert!(text.contains("pin &lt;u&gt;P1.1"));
        }
        assert!(r.summary().contains("Warning, old revision: pin <u>P1.1"));
    }

    #[test]
    fn a_name_can_not_forge_a_line() {
        let parts = || vec![part("R1", "a", "1k", 2)];
        let old = circuit(parts(), &[("A", "R1.1")]);
        let new = circuit(parts(), &[("B\nNo changes.\u{1b}[2J\u{202e}", "R1.1")]);
        let text = report(&old, &new).summary();
        assert!(
            text.contains("B\\nNo changes.\\u{1b}[2J\\u{202e}"),
            "{text}"
        );
    }

    #[test]
    fn no_changes_still_shows_counts() {
        let c = circuit(vec![part("R1", "a", "1k", 2)], &[("A", "R1.1")]);
        let r = report(&c, &c);
        assert!(!r.any_changes());
        assert_eq!(
            r.summary(),
            "No changes.\nRead 1 part and 1 net, then 1 part and 1 net.\nRead with KiCad 10.0.5\n"
        );
        for text in [r.markdown(), r.html()] {
            assert!(text.contains("No changes."));
            assert!(text.contains("Read 1 part and 1 net, then 1 part and 1 net."));
        }
    }

    /// One part added between the nets A and B.
    fn added_between(new_part: Part, new_nets: &[(&str, &str)]) -> String {
        let old_nets = [("A", "U1.1 U1.2"), ("B", "U1.3 U1.4")];
        let u1 = || part("U1", "u", "X", 4);
        let old = circuit(vec![u1()], &old_nets);
        report(&old, &circuit(vec![u1(), new_part], new_nets)).summary()
    }

    #[test]
    fn link_part_says_joins() {
        let nets = |p: &str| {
            [
                ("A", format!("U1.1 U1.2 {p}.1")),
                ("B", format!("U1.3 U1.4 {p}.2")),
            ]
        };
        let text = |p: Part| {
            let nets = nets(&p.designator);
            added_between(p, &[(nets[0].0, &nets[0].1), (nets[1].0, &nets[1].1)])
        };
        assert!(text(part("R9", "r", "0R", 2)).contains("0R: 1 on A, 2 on B, joins A and B\n"));
        assert!(text(part("FB1", "r", "600R", 2)).contains("joins A and B"));
        // A capacitor does not connect its nets, unless it stands in for a link.
        assert!(!text(part("C9", "r", "100n", 2)).contains("joins"));
        assert!(text(part("C9", "r", "0R", 2)).contains("joins A and B"));
        // Anything not clearly a capacitor counts as a link.
        assert!(text(part("CN9", "r", "X", 2)).contains("joins A and B"));
        // With three pins it is not known which are connected inside.
        assert!(!text(part("U9", "r", "X", 3)).contains("joins"));
        // A net that is itself new was not separate before.
        let new_net = added_between(
            part("R9", "r", "0R", 2),
            &[("A", "U1.1 U1.2 R9.1"), ("B", "U1.3 U1.4"), ("C", "R9.2")],
        );
        assert!(new_net.contains("1 on A, 2 on C\n"), "{new_net}");
    }

    #[test]
    fn pins_on_no_net_are_said() {
        let text = added_between(
            part("U9", "r", "X", 2),
            &[("A", "U1.1 U1.2 U9.1"), ("B", "U1.3 U1.4")],
        );
        assert!(
            text.contains("+ U9         X: 1 on A, 2 on no net\n"),
            "{text}"
        );
    }

    #[test]
    fn removed_part_shows_its_nets() {
        // R2 goes and R1 takes its number; the two must not be confused.
        let old = circuit(
            vec![
                part("R1", "a", "1k", 1),
                part("R2", "b", "2k", 1),
                part("U1", "c", "X", 2),
            ],
            &[("A", "R2.1 U1.1"), ("B", "R1.1 U1.2")],
        );
        let new = circuit(
            vec![part("R2", "a", "1k", 1), part("U1", "c", "X", 2)],
            &[("A", "R2.1 U1.1"), ("B", "U1.2")],
        );
        let text = report(&old, &new).summary();
        assert!(text.contains("- R2         2k: 1 was on A\n"), "{text}");
        assert!(
            text.contains("RENUMBERED PARTS (1)\n= R2         was R1\n"),
            "{text}"
        );
        assert!(text.contains("lost R2.1 (removed part)"), "{text}");
        assert!(text.contains("! B          lost R2.1\n"), "{text}");
        assert!(text.contains("1 part change, 1 part renumbered."), "{text}");
    }

    #[test]
    fn main_fields_come_first() {
        let old = part("R1", "a", "100n", 1);
        let mut new = part("R1", "a", "0.1uF", 1);
        for (field, value) in [("Alpha", "x"), (FIELD_FITTED, "no"), (FIELD_FOOTPRINT, "")] {
            new = with(new, field, value);
        }
        new.pins.insert("1".into(), "IN".into());
        new.pins.insert("2".into(), "EN".into());
        let text = report(&circuit(vec![old], &[]), &circuit(vec![new], &[])).summary();
        assert!(
            text.contains(
                "~ R1         value 100n -> 0.1uF (same value, written differently), \
                 footprint (none) -> (empty), fitted (none) -> no\n             \
                 Alpha (none) -> x, pin 1 name (empty) -> IN, pin 2 added (EN)\n"
            ),
            "{text}"
        );
        assert!(text.contains("1 part change."), "{text}");
    }

    #[test]
    fn a_space_at_the_end_of_a_name_is_seen() {
        let old = circuit(vec![part("R1", "a", "X", 1)], &[("A", "R1.1")]);
        let mut parts = vec![part("R1 ", "a", "X", 1)];
        parts[0].designator = "R1 ".into();
        let net = crate::Net {
            name: "A ".into(),
            auto_named: false,
            pins: [Pin::new("R1 ", "1")].into(),
        };
        let new = Circuit::new(parts, vec![net]).unwrap();
        let text = report(&old, &new).summary();
        assert!(text.contains("= \"R1 \"      was R1\n"), "{text}");
        assert!(text.contains("= A          now \"A \"\n"), "{text}");
    }

    #[test]
    fn a_field_of_one_unit_says_so() {
        let old = part("U1", "a", "X", 1);
        let new = with(old.clone(), "value (unit B)", "Y");
        let new = with(new, "MPN (unit B)", "");
        let text = report(&circuit(vec![old], &[]), &circuit(vec![new], &[])).summary();
        let expected = "~ U1         value (unit B) (as the part) -> Y\n             \
                        MPN (unit B) (as the part) -> (empty)\n";
        assert!(text.contains(expected), "{text}");
    }

    #[test]
    fn merges_and_splits_are_said() {
        let u1 = || vec![part("U1", "u", "X", 6)];
        let apart = circuit(u1(), &[("A", "U1.1 U1.2 U1.3"), ("B", "U1.4 U1.5")]);
        let joined = circuit(u1(), &[("A", "U1.1 U1.2 U1.3 U1.4 U1.5")]);
        let merge = report(&apart, &joined).summary();
        assert!(
            merge.contains("! A          joined with B, gained U1.4, gained U1.5\n"),
            "{merge}"
        );
        assert!(
            merge.contains("! B          removed, now part of A, lost U1.4, lost U1.5\n"),
            "{merge}"
        );
        let split = report(&joined, &apart).summary();
        assert!(
            split.contains("! A          split off B, lost U1.4, lost U1.5\n"),
            "{split}"
        );
        assert!(
            split.contains("! B          new net, split from A, gained U1.4, gained U1.5\n"),
            "{split}"
        );
        // Two pins moving between nets that both stay is neither.
        let moved = circuit(u1(), &[("A", "U1.1"), ("B", "U1.4 U1.5 U1.2 U1.3")]);
        let text = report(
            &circuit(u1(), &[("A", "U1.1 U1.2 U1.3 U1.6"), ("B", "U1.4 U1.5")]),
            &moved,
        )
        .summary();
        assert!(
            !text.contains("joined") && !text.contains("split"),
            "{text}"
        );
    }

    #[test]
    fn a_net_that_changed_and_was_renamed_shows_both() {
        let parts = || vec![part("U1", "u", "X", 4)];
        let old = circuit(parts(), &[("CK", "U1.1 U1.2 U1.3")]);
        let new = circuit(parts(), &[("SCK", "U1.1 U1.2")]);
        let text = report(&old, &new).summary();
        assert!(text.contains("! SCK        was CK, lost U1.3\n"), "{text}");
    }

    #[test]
    fn sheet_rename_is_one_row() {
        let parts = || vec![part("U1", "u", "X", 4)];
        let old = circuit(
            parts(),
            &[
                ("/a/X", "U1.1"),
                ("/a/Y", "U1.2"),
                ("/a/Z", "U1.3"),
                ("P", "U1.4"),
            ],
        );
        let new = circuit(
            parts(),
            &[
                ("/b/X", "U1.1"),
                ("/b/Y", "U1.2"),
                ("/b/Z", "U1.3"),
                ("Q", "U1.4"),
            ],
        );
        let text = report(&old, &new).summary();
        assert!(
            text.contains("RENAMED NETS (4)\n= /a/        now /b/ in the names of 3 nets\n= P          now Q\n"),
            "{text}"
        );
        assert!(
            text.contains("0 net changes, 4 renames, 0 part changes."),
            "{text}"
        );
    }

    #[test]
    fn replaced_part_with_no_difference_is_a_note() {
        let old = circuit(vec![part("R1", "a", "1k", 1), part("U1", "b", "X", 1)], &[]);
        let new = circuit(vec![part("R1", "a", "1k", 1), part("U1", "c", "X", 1)], &[]);
        let r = report(&old, &new);
        assert!(!r.any_changes());
        assert!(r.summary().starts_with("No changes.\n"));
        assert!(r.summary().contains("Placed again on the sheet: U1\n"));
    }

    #[test]
    fn variants_have_their_own_section() {
        let variants = |r1: &str, name: &str| {
            let fields = |f: &str, v: &str| [(f.to_string(), v.to_string())].into();
            let lite = [("R1".to_string(), fields(FIELD_VALUE, r1))].into();
            let other = [("R1".to_string(), fields(FIELD_FITTED, "no"))].into();
            let c = circuit(vec![part("R1", "a", "1k", 1)], &[]);
            c.with_variants([("Lite".to_string(), lite), (name.to_string(), other)].into())
                .unwrap()
        };
        let mut r = report(&variants("2k", "Old"), &variants("3k", "Pro"));
        r.old.variants = 2;
        r.new.variants = 2;
        assert!(r.any_changes());
        let want = "\
VARIANTS (4)
~ Lite       R1: value 2k -> 3k
- Old        removed
+ Pro        new variant
~ Pro        R1: fitted (as in the base design) -> no

0 net changes, 0 renames, 0 part changes, 4 variant changes.
Read 1 part, 0 nets and 2 variants, then 1 part, 0 nets and 2 variants.
Read with KiCad 10.0.5
";
        assert_eq!(r.summary(), want);
    }

    #[test]
    fn matching_by_designator_is_said() {
        let old = circuit(vec![part("R1", "a", "1k", 1), part("U1", "b", "X", 1)], &[]);
        let new = circuit(vec![part("R1", "y", "1k", 1), part("U1", "z", "X", 1)], &[]);
        let r = report(&old, &new);
        for text in [r.summary(), r.markdown(), r.html()] {
            assert!(text.contains("matched by designator only"), "{text}");
        }
    }

    fn checked(schematic: &Circuit, board: &[(&str, &str)]) -> BoardResult {
        let mut pins = crate::BoardPins::new();
        for (name, own) in board {
            for pin in crate::testing::pins(own) {
                pins.entry(pin).or_default().insert(Some((*name).into()));
            }
        }
        BoardResult::Checked {
            board: "main.kicad_pcb".into(),
            check: crate::check_board(schematic, &pins, &BTreeSet::new(), |_| Ok::<_, ()>(()))
                .unwrap()
                .into(),
            notes: vec![],
        }
    }

    const NETS: [(&str, &str); 2] = [("A", "R1.1 R2.1 R3.1"), ("B", "R1.2 R2.2 R3.2")];

    fn three(nets: &[(&str, &str)]) -> Circuit {
        let parts = ["R1", "R2", "R3"].map(|r| part(r, r, "1k", 2));
        circuit(parts.into(), nets)
    }

    fn with_boards(
        (old, new): (&Circuit, &Circuit),
        old_boards: Vec<BoardResult>,
        new_boards: Vec<BoardResult>,
    ) -> CircuitReport {
        let mut report = report(old, new);
        (report.old.boards, report.new.boards) = (old_boards, new_boards);
        report
    }

    #[test]
    fn a_board_that_agrees_is_one_line_at_the_end() {
        let c = three(&NETS);
        let own = || vec![checked(&c, &NETS)];
        let r = with_boards((&c, &c), own(), own());
        let want = "\
CHECKED AGAINST THE BOARD
  both: 6 pins agree with main.kicad_pcb.

No changes.
";
        assert!(r.summary().starts_with(want), "{}", r.summary());
        assert!(!r.any_changes() && !r.board_lines().first);
    }

    #[test]
    fn a_mismatch_on_both_sides_is_shown_once() {
        let c = three(&NETS);
        let board = [("A", "R1.1 R2.1"), ("A2", "R3.1"), NETS[1]];
        let own = || vec![checked(&c, &board)];
        let r = with_boards((&c, &c), own(), own());
        let want = "\
CHECKED AGAINST THE BOARD
! both: 5 of 6 pins agree with main.kicad_pcb.
! both: joined on the schematic, apart on the board: A is A, A2 there (R3.1 / R1.1, R2.1)

No changes.
";
        assert!(r.summary().starts_with(want), "{}", r.summary());
        // It is no difference between the revisions.
        assert!(!r.any_changes() && r.board_lines().first);
        let md = r.markdown();
        assert!(
            md.contains("**Checked against the board**\n\n- `!` both: 5 of 6"),
            "{md}"
        );
        assert!(r.html().contains("<h2>Checked against the board</h2>"));
        let json: serde_json::Value = serde_json::from_str(&r.json()).unwrap();
        let board = &json["new"]["boards"][0];
        assert_eq!(
            (&board["result"], &board["board"]),
            (&"checked".into(), &"main.kicad_pcb".into())
        );
        assert_eq!(
            board["check"]["split"][0]["groups"][0]["pins"][0]["part"],
            "R3"
        );
        assert_eq!(json["any_changes"], false);
    }

    #[test]
    fn a_change_that_only_the_boards_show_comes_first() {
        // R3.1 went to B, and the schematic was read as if it had not.
        let c = three(&NETS);
        let moved = [("A", "R1.1 R2.1"), ("B", "R1.2 R2.2 R3.2 R3.1")];
        let r = with_boards(
            (&c, &c),
            vec![checked(&c, &NETS)],
            vec![checked(&c, &moved)],
        );
        let lines: Vec<String> = r.summary().lines().map(String::from).collect();
        assert_eq!(lines[0], "CHECKED AGAINST THE BOARD");
        assert!(
            lines[1].contains("same way, and no net change in the list has R3.1. A net change"),
            "{lines:?}"
        );
        assert_eq!(lines[2], "  old: 6 pins agree with main.kicad_pcb.");
        assert_eq!(lines[3], "! new: 5 of 6 pins agree with main.kicad_pcb.");
        // First what the tool may have lost on the schematic.
        assert!(lines[4].starts_with("! new: apart on the schematic, joined on the board: A, B"));
        assert!(lines[5].starts_with("! new: joined on") && lines[5].contains("(R3.1 / "));

        // With that net change in the list it is at the end, without that line.
        let other = three(&[("A", "R1.1 R2.1"), ("B", "R1.2 R2.2 R3.2")]);
        let own = vec![checked(&other, &NETS)];
        let r = with_boards((&c, &other), vec![checked(&c, &NETS)], own);
        let text = r.summary();
        assert!(
            text.starts_with("NETS (") && !r.board_lines().first,
            "{text}"
        );
        assert!(!text.contains("may be missing"), "{text}");

        // Another net change in the list does not hide it.
        let nets = [("A", "R1.1 R2.1 R3.1"), ("B", "R1.2 R3.2")];
        let other = three(&nets);
        let r = with_boards(
            (&c, &other),
            vec![checked(&c, &NETS)],
            vec![checked(
                &other,
                &[moved[0], ("B", "R1.2 R3.2 R3.1"), ("-", "R2.2")],
            )],
        );
        let lines = r.board_lines();
        assert!(
            lines.first && lines.lines[0].1.contains("the list has R3.1. A net"),
            "{lines:?}"
        );

        // A board that was not changed with the schematic is explained by the list.
        let other = three(&[("A", "R1.1 R2.1"), ("B", "R1.2 R2.2 R3.2 R3.1")]);
        let r = with_boards(
            (&c, &other),
            vec![checked(&c, &NETS)],
            vec![checked(&other, &NETS)],
        );
        let lines = r.board_lines();
        assert!(!lines.first && lines.lines.iter().any(|(mark, _)| *mark == '!'));
        assert!(!r.summary().contains("may be missing"));

        // A rename is no net change, and does not make it another mismatch.
        let renamed = three(&[("AA", NETS[0].1), NETS[1]]);
        let own = |c: &Circuit| vec![checked(c, &moved)];
        let r = with_boards((&c, &renamed), own(&c), own(&renamed));
        let lines = r.board_lines();
        assert!(
            lines.first && lines.lines.iter().all(|(_, l)| l.starts_with("both: ")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_board_behind_the_schematic_is_not_a_wall_of_text() {
        let parts = (1..=40).map(|n| part(&format!("R{n}"), &n.to_string(), "", 2));
        let nets: Vec<(String, String)> = (1..=20)
            .map(|n| (format!("N{n:02}"), format!("R{n}.1 R{}.2", n + 20)))
            .collect();
        let nets: Vec<(&str, &str)> = nets.iter().map(|(n, p)| (n.as_str(), p.as_str())).collect();
        let c = circuit(parts.collect(), &nets);
        // On the board 30 of the parts, each pin on a net of its own.
        let alone: Vec<(String, String)> = (1..=30)
            .flat_map(|n| [1, 2].map(|p| (format!("X{n}{p}"), format!("R{n}.{p}"))))
            .collect();
        let alone: Vec<(&str, &str)> = alone
            .iter()
            .map(|(n, p)| (n.as_str(), p.as_str()))
            .collect();
        let r = with_boards(
            (&c, &c),
            vec![checked(&c, &alone)],
            vec![checked(&c, &alone)],
        );
        let lines = r.board_lines().lines;
        assert_eq!(lines.len(), 1 + 5 + 1, "{lines:?}");
        assert!(lines[0]
            .1
            .contains("30 pins could not be compared: 10 parts are not on the board"));
        assert!(
            lines[0].1.contains("(R31, R32, R33, R34 and 6 more)"),
            "{lines:?}"
        );
        assert!(lines[0].1.contains("may be behind the schematic"));
        assert!(
            lines[6].1.contains("and 5 more, which the JSON report has"),
            "{lines:?}"
        );
    }

    /// The same pin is apart in both, and the list says what else is new on that net.
    #[test]
    fn a_net_that_grows_does_not_make_its_mismatch_another_one() {
        let nets = |to: usize| {
            let mut own = all_pins(1, to);
            own.push_str("U1.400");
            own
        };
        let c = |to| circuit(vec![part("U1", "u", "", 400)], &[("A", &nets(to))]);
        let on_board =
            |c: &Circuit, to| vec![checked(c, &[("A", &all_pins(1, to)), ("X", "U1.400")])];
        let (old, new) = (c(300), c(350));
        let r = with_boards((&old, &new), on_board(&old, 300), on_board(&new, 350));
        assert!(!r.board_lines().first, "{}", r.summary());
        // Not so if another pin is apart as well.
        let mut wrong = all_pins(1, 350).replace("U1.7 ", "");
        wrong.push_str("U1.400");
        let own = vec![checked(&new, &[("A", &wrong), ("X", "U1.7")])];
        let r = with_boards((&old, &new), on_board(&old, 300), own);
        assert!(
            r.board_lines().lines[0]
                .1
                .contains("has U1.400, U1.7. A net"),
            "{}",
            r.summary()
        );
    }

    #[test]
    fn what_a_board_can_not_answer_is_counted_with_the_reason() {
        let mut parts: Vec<_> = three(&NETS).parts().values().cloned().collect();
        parts[2].fields.insert(FIELD_ON_BOARD.into(), "no".into());
        let c = circuit(
            parts,
            &[("A", "R1.1 R2.1"), ("B", "R1.2 R3.2"), ("C", "R2.2 R3.1")],
        );
        let own = || {
            vec![checked(
                &c,
                &[
                    ("A", "R1.1 R2.1"),
                    ("A2", "R2.1"),
                    ("B", "R1.2"),
                    ("C", "R2.2"),
                ],
            )]
        };
        let text = with_boards((&c, &c), own(), own()).summary();
        let want = "  both: 1 of 2 pins agree with main.kicad_pcb. 1 pin has pads that are not \
                    all on one net (R2.1). 4 pins could not be compared: 1 part is marked as not \
                    on the board (R3), and 2 pins are only joined with pins that the other side \
                    does not have (R1.2, R2.2).\n";
        assert!(text.contains(want), "{text}");
    }

    /// Two revisions whose mismatches only differ in what is not kept.
    #[test]
    fn a_difference_beyond_what_is_kept_still_counts() {
        let c = circuit(vec![part("U1", "u", "", 400)], &[("A", &all_pins(1, 400))]);
        // The last pins of the large group are on another net on one side.
        let with = |odd: usize| {
            let (one, two) = (all_pins(1, 200), all_pins(201, 400));
            let two = two.replace(&format!("U1.{odd} "), "");
            checked(
                &c,
                &[("A", &one), ("B", &two), ("C", &format!("U1.{odd} "))],
            )
        };
        let r = with_boards((&c, &c), vec![with(399)], vec![with(399)]);
        assert!(!r.summary().contains("may be missing"));
        // The odd pin itself is kept, so only the hash knows of a pin that has no pad.
        let (mut old, mut new) = (with(399), with(399));
        for (board, all) in [(&mut old, 1), (&mut new, 2)] {
            let BoardResult::Checked { check, .. } = board else {
                panic!()
            };
            assert!(!check.split[0].is_whole());
            check.split[0].all = all;
        }
        let r = with_boards((&c, &c), vec![old], vec![new]);
        assert!(r.summary().contains("may be missing"), "{}", r.summary());
        assert!(r.summary().contains(" and 195 more"), "{}", r.summary());

        let (mut old, mut new) = (with(399), with(399));
        for (board, all) in [(&mut old, 1), (&mut new, 2)] {
            let BoardResult::Checked { check, .. } = board else {
                panic!()
            };
            (check.split_count, check.all) = (1500, all);
        }
        let text = with_boards((&c, &c), vec![old], vec![new]).summary();
        assert!(text.contains("may be missing"), "{text}");
        assert!(
            text.contains("! old: and 1499 more, which are only counted."),
            "{text}"
        );
    }

    fn all_pins(from: usize, to: usize) -> String {
        (from..=to).map(|n| format!("U1.{n} ")).collect()
    }

    #[test]
    fn what_was_not_checked_says_why() {
        let c = three(&NETS);
        let no = |board: Option<&str>, why: &str| {
            let board = board.map(String::from);
            vec![BoardResult::NotChecked {
                board,
                why: why.into(),
            }]
        };
        let none = || no(None, "there is no board beside the schematic");
        let r = with_boards((&c, &c), none(), none());
        let end = "Board not checked: there is no board beside the schematic\n";
        assert!(r.summary().starts_with("No changes.") && r.summary().ends_with(end));
        let damaged = || no(Some("x.PcbDoc"), "it is damaged");
        let text = with_boards((&c, &c), none(), damaged()).summary();
        assert!(
            text.contains("\nBoard of the old revision not checked: there"),
            "{text}"
        );
        assert!(text.contains("\nBoard of the new revision x.PcbDoc not checked: it is damaged\n"));
        // With a board on one side it is said there.
        let r = with_boards((&c, &c), damaged(), vec![checked(&c, &NETS)]);
        let text = r.summary();
        assert!(text.contains("  old: x.PcbDoc not checked: it is damaged\n  new: 6 pins agree"));
        assert!(!r.board_lines().first);
        let r = with_boards((&c, &c), vec![checked(&c, &[("A", "X1.1")])], vec![]);
        assert!(r
            .summary()
            .contains("no pin could be compared with main.kicad_pcb"));
        // Text from a board can't forge a line.
        let r = with_boards((&c, &c), no(Some("a\nb"), "<b>"), vec![]);
        assert!(!r.summary().contains("a\nb") && !r.html().contains("<b>"));
    }
}
