//! Two schematics compared as circuits: the list that fills the viewer instead
//! of a canvas. Native only, because it needs KiCad or altium_monkey.
//!
//! The rows come from the report the command line prints, so both always say the
//! same. What is shown for a search or filter is plain code, tested below.

use std::sync::Arc;

use etchy_circuit::{clean, BoardLines, CircuitReport, PartChange, Pin, Row, RowDetail, Section};
use etchy_convert::Schematic;

use super::*;
use crate::sheetview::{Halves, SheetView};

/// The comparison on screen, with what the user is looking for in it.
pub(crate) struct CircuitView {
    pub report: CircuitReport,
    sections: [Section; 5],
    /// What the boards say, before the lists if a change may be missing from them.
    boards: BoardLines,
    /// The lines under the lists: totals, what was read, warnings.
    notes: Vec<String>,
    old: Arc<Schematic>,
    new: Arc<Schematic>,
    /// The text of each row in lower case, for the search.
    texts: Vec<Vec<String>>,
    pub looks: Looks,
    /// The sheet beside the list, and the row that it shows.
    pub pane: SheetView,
    shown: Option<Chosen>,
}

/// A row: its section, its name and what it is about. After the files are read again it is
/// found by the first two.
type Chosen = (usize, String, RowDetail);

/// What the user chose to see. It is kept when the files are read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Looks {
    pub search: String,
    /// Which sections are open, in the report's order.
    pub show: [bool; 5],
    /// The name on the row that shows its pins.
    pub open_net: Option<String>,
    /// The row that is shown on its sheet.
    pub chosen: Option<Chosen>,
    /// Which revisions the sheet shows, and whether in full colour.
    pub halves: Halves,
    pub full_colour: bool,
}

impl Default for Looks {
    fn default() -> Self {
        Self {
            search: String::new(),
            show: [true; 5],
            open_net: None,
            chosen: None,
            halves: Halves::default(),
            full_colour: false,
        }
    }
}

/// One pin, or one renamed net, under an opened row. `-` is only in the old
/// revision and `+` only in the new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub sign: char,
    pub text: String,
}

/// What an opened row shows: a heading and lines for each revision.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Opened {
    pub old: (String, Vec<Line>),
    pub new: (String, Vec<Line>),
}

/// A section as it is on screen now.
pub(crate) struct Shown<'a> {
    pub index: usize,
    /// `Nets (12)`, or `Nets (3 of 12)` while a search hides some.
    pub heading: String,
    pub rows: Vec<&'a Row>,
}

impl CircuitView {
    pub fn new(old: &Arc<Schematic>, new: &Arc<Schematic>) -> anyhow::Result<Self> {
        let report = etchy_convert::compare_schematics(old, new)?;
        let sections = report.sections();
        let notes = report.closing(&sections);
        let boards = report.board_lines();
        let text = |row: &Row| {
            let mut words = vec![row.name.clone()];
            words.extend(row.main.iter().chain(&row.other).cloned());
            // One row stands for these nets, so a search for any of them finds it.
            if let Some(RowDetail::SheetRename(i)) = row.detail {
                words.extend(
                    report
                        .renamed_by_sheet(i)
                        .into_iter()
                        .flat_map(|(o, n)| [o, n]),
                );
            }
            words.join("\n").to_lowercase()
        };
        let texts = sections
            .iter()
            .map(|s| s.rows.iter().map(text).collect())
            .collect();
        Ok(Self {
            report,
            sections,
            boards,
            notes,
            old: old.clone(),
            new: new.clone(),
            texts,
            looks: Looks::default(),
            pane: SheetView::default(),
            shown: None,
        })
    }

    /// Whether the sheets of both revisions can be drawn.
    fn can_draw(&self) -> bool {
        let known = |s: &Schematic| !matches!(s.source, etchy_convert::Source::None);
        known(&self.old) && known(&self.new)
    }

    /// Every row on screen that can be shown on a sheet, from top to bottom.
    fn choices(&self) -> Vec<Chosen> {
        let rows = self.rows().into_iter();
        let rows = rows.flat_map(|part| part.rows.into_iter().map(move |row| (part.index, row)));
        rows.filter_map(|(index, row)| Some((index, row.name.clone(), row.detail?)))
            .collect()
    }

    /// Goes to the next or the previous row, and stays at the ends.
    fn step(&mut self, by: isize) {
        let rows = self.choices();
        let at = rows
            .iter()
            .position(|row| Some(row) == self.looks.chosen.as_ref());
        let next = match at {
            Some(at) => at
                .saturating_add_signed(by)
                .min(rows.len().saturating_sub(1)),
            None => 0,
        };
        if let Some(row) = rows.into_iter().nth(next) {
            self.looks.chosen = Some(row);
        }
    }

    /// Has the pane show the chosen row. After a reload the same row is looked for in the
    /// new list.
    fn follow(&mut self) {
        if self.looks.chosen == self.shown {
            return;
        }
        if let Some((index, name, detail)) = self.looks.chosen.take() {
            let rows = self.sections.get(index).map_or(&[][..], |s| &s.rows);
            let same: Vec<RowDetail> = (rows.iter().filter(|row| row.name == name))
                .filter_map(|row| row.detail)
                .collect();
            let found = same.iter().find(|d| **d == detail).or(same.first());
            self.looks.chosen = found.map(|detail| (index, name, *detail));
        }
        match &self.looks.chosen {
            Some((_, _, detail)) => self.pane.show(self.report.marks(*detail)),
            None => self.pane.open = false,
        }
        self.shown.clone_from(&self.looks.chosen);
    }

    /// The totals, for the title row.
    pub fn headline(&self) -> &str {
        self.notes.first().map_or("", String::as_str)
    }

    /// Every section that has changes, with the rows that are on screen. A
    /// section that is closed or has no match keeps its heading and its count, so
    /// nothing is hidden without a sign.
    pub fn rows(&self) -> Vec<Shown<'_>> {
        let wanted = self.looks.search.trim().to_lowercase();
        let sections = self.sections.iter().enumerate();
        sections
            .filter(|(_, section)| section.count > 0)
            .map(|(index, section)| {
                let found: Vec<&Row> = section
                    .rows
                    .iter()
                    .zip(&self.texts[index])
                    .filter(|(_, text)| text.contains(&wanted))
                    .map(|(row, _)| row)
                    .collect();
                let heading = if found.len() == section.rows.len() {
                    format!("{} ({})", section.title, section.count)
                } else {
                    format!(
                        "{} ({} of {} rows)",
                        section.title,
                        found.len(),
                        section.rows.len()
                    )
                };
                Shown {
                    index,
                    heading,
                    rows: if self.looks.show[index] {
                        found
                    } else {
                        vec![]
                    },
                }
            })
            .collect()
    }

    /// Every pin of a changed net in both revisions, or the nets behind a sheet
    /// rename.
    pub fn opened(&self, detail: RowDetail) -> Opened {
        let index = match detail {
            RowDetail::Net(index) => index,
            RowDetail::Part(_) | RowDetail::Renumbered(_) | RowDetail::Variant(_) => {
                return Opened::default();
            }
            RowDetail::SheetRename(index) => {
                let names = self.report.renamed_by_sheet(index);
                let line = |text| Line { sign: ' ', text };
                return Opened {
                    old: (
                        "Old names".into(),
                        names.iter().map(|n| line(n.0.clone())).collect(),
                    ),
                    new: (
                        "New names".into(),
                        names.iter().map(|n| line(n.1.clone())).collect(),
                    ),
                };
            }
        };
        let Some(change) = self.report.nets.changes.get(index) else {
            return Opened::default();
        };
        let removed = |part: &str| {
            let mut parts = self.report.parts.iter();
            parts.any(|p| matches!(p, PartChange::Removed(p) if p.designator == part))
        };
        let new_name = |part: &str| {
            let mut parts = self.report.parts.iter();
            parts.find_map(|p| match p {
                PartChange::Renumbered { old, new } if old == part => Some(new.clone()),
                _ => None,
            })
        };
        let count = |pins: &[Pin], pin: &Pin| pins.iter().filter(|p| *p == pin).count();

        let mut opened = Opened::default();
        if let Some(net) = change
            .old
            .as_ref()
            .and_then(|n| self.old.circuit.nets().get(n))
        {
            let lines = net.pins.iter().map(|pin| {
                let renumbered = new_name(&pin.part);
                let now = Pin::new(renumbered.as_ref().unwrap_or(&pin.part), &pin.number);
                // The list names pins as in the new revision, so a removed part
                // and one that took its number can both be meant.
                let lost = removed(&pin.part)
                    || count(&change.lost, &now) > count(&change.from_removed_parts, &now);
                let note = renumbered.map_or(String::new(), |_| format!(" (now {now})"));
                Line {
                    sign: if lost { '-' } else { ' ' },
                    text: clean(&format!("{pin}{note}")),
                }
            });
            opened.old = (heading("Old", &net.name, net.pins.len()), lines.collect());
        } else {
            opened.old.0 = "Not in the old revision".into();
        }
        if let Some(net) = change
            .new
            .as_ref()
            .and_then(|n| self.new.circuit.nets().get(n))
        {
            let lines = net.pins.iter().map(|pin| Line {
                sign: if change.gained.contains(pin) {
                    '+'
                } else {
                    ' '
                },
                text: clean(&pin.to_string()),
            });
            opened.new = (heading("New", &net.name, net.pins.len()), lines.collect());
        } else {
            opened.new.0 = "Not in the new revision".into();
        }
        opened
    }
}

fn heading(side: &str, net: &str, pins: usize) -> String {
    let s = if pins == 1 { "" } else { "s" };
    format!("{side}: {}, {pins} pin{s}", clean(net))
}

/// The colour that goes with a sign or a mark. The sign is always drawn too, so
/// nothing depends on seeing the colour.
fn sign_color(sign: char, added: Color32, removed: Color32, plain: Color32) -> Color32 {
    match sign {
        '+' => added,
        '-' => removed,
        '!' | '~' => C_COPPER,
        _ => plain,
    }
}

impl ViewApp {
    /// The list of changes, with its search box and a toggle for each kind.
    pub(crate) fn circuit_ui(&mut self, ui: &mut egui::Ui) {
        let (added, removed) = (self.col_added, self.col_removed);
        let taking_key = self.capture_action.is_some();
        let Some(view) = &mut self.circuit else {
            return;
        };
        let find = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Search");
            let hint = "a part, net or value";
            let field = egui::TextEdit::singleline(&mut view.looks.search)
                .hint_text(hint)
                .desired_width(260.0);
            let field = ui.add(field).on_hover_text("Ctrl+F");
            if find {
                field.request_focus();
            }
            if !view.looks.search.is_empty() && ui.button("Clear").clicked() {
                view.looks.search.clear();
            }
        });
        ui.add_space(4.0);

        let can_draw = view.can_draw();
        let mut moved = false;
        // Also in the settings, which are beside the list.
        let typing = taking_key || ui.ctx().egui_wants_keyboard_input();
        view.pane.typing = typing;
        if can_draw {
            if view.sections.iter().any(|section| section.count > 0) {
                view.pane.start(&view.old, &view.new, ui.ctx());
            }
            if view.pane.open && !typing {
                let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
                for (key, by) in [(egui::Key::ArrowDown, 1), (egui::Key::ArrowUp, -1)] {
                    if pressed(key) {
                        view.step(by);
                        moved = true;
                    }
                }
                if pressed(egui::Key::Escape) {
                    view.looks.chosen = None;
                }
            }
            view.follow();
        }
        if view.pane.open {
            (view.pane.halves, view.pane.plain) = (view.looks.halves, view.looks.full_colour);
            let width = ui.available_width();
            egui::Panel::right("sheet")
                .resizable(true)
                .default_size(width * 0.62)
                .size_range(240.0..=(width - 220.0).max(240.0))
                .show_inside(ui, |ui| view.pane.ui(ui, (added, removed)));
            (view.looks.halves, view.looks.full_colour) = (view.pane.halves, view.pane.plain);
            if !view.pane.open {
                view.looks.chosen = None;
                view.shown = None;
            }
        }

        let mut toggled = None;
        let mut clicked: Option<Option<String>> = None;
        let mut chosen = None;
        let shown = view.rows();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Clear of the scroll bar.
                ui.set_max_width(ui.available_width() - 10.0);
                if view.boards.first {
                    board_lines(ui, &view.boards);
                }
                for part in &shown {
                    let open = view.looks.show[part.index];
                    let fold = if open { "[-]" } else { "[+]" };
                    let title = format!("{fold} {}", part.heading);
                    let title = egui::RichText::new(title).size(15.0).strong();
                    let tip = if open { "Hide these" } else { "Show these" };
                    if ui
                        .add(egui::Button::new(title).frame(false))
                        .on_hover_text(tip)
                        .clicked()
                    {
                        toggled = Some(part.index);
                    }
                    for (i, row) in part.rows.iter().enumerate() {
                        let is_open = row.detail.is_some_and(RowDetail::has_nets)
                            && view.looks.open_net.as_deref() == Some(row.name.as_str());
                        let id = (part.index, i);
                        let name = row.name.clone();
                        let this = row.detail.map(|detail| (part.index, name, detail));
                        let is_chosen = this.is_some() && this == view.looks.chosen;
                        let state = RowState {
                            is_open: is_open || is_chosen,
                            can_draw,
                            scroll_to: is_chosen && moved,
                        };
                        if circuit_row(ui, id, row, state, (added, removed)) {
                            if row.detail.is_some_and(RowDetail::has_nets) {
                                clicked = Some((!is_open).then(|| row.name.clone()));
                            }
                            if can_draw {
                                chosen = this;
                            }
                        }
                        if let (true, Some(detail)) = (is_open, row.detail) {
                            opened_row(ui, id, &view.opened(detail), (added, removed));
                        }
                    }
                    ui.add_space(10.0);
                }
                if !view.boards.first {
                    board_lines(ui, &view.boards);
                }
                for note in &view.notes {
                    ui.label(note);
                }
            });
        if let Some(index) = toggled {
            view.looks.show[index] ^= true;
        }
        if let Some(open) = clicked {
            view.looks.open_net = open;
        }
        if chosen.is_some() {
            view.looks.chosen = chosen;
            // The pane opens with the next picture.
            ui.ctx().request_repaint();
        }
    }
}

/// How the schematics agree with their boards. It is not a list of changes, so it has no
/// count and can't be closed.
fn board_lines(ui: &mut egui::Ui, boards: &BoardLines) {
    if boards.lines.is_empty() {
        return;
    }
    let title = egui::RichText::new(CircuitReport::BOARD_HEADING);
    ui.label(title.size(15.0).strong());
    let plain = ui.visuals().text_color();
    for (mark, text) in &boards.lines {
        ui.horizontal_top(|ui| {
            let sign = egui::RichText::new(*mark).monospace().strong();
            ui.label(sign.color(sign_color(*mark, plain, plain, plain)));
            ui.add(egui::Label::new(text).wrap());
        });
    }
    ui.add_space(10.0);
}

/// How a row is drawn.
#[derive(Clone, Copy)]
struct RowState {
    is_open: bool,
    can_draw: bool,
    /// It was reached with the keyboard and may be out of sight.
    scroll_to: bool,
}

/// Draws one row and says whether it was clicked.
fn circuit_row(
    ui: &mut egui::Ui,
    id: (usize, usize),
    row: &Row,
    state: RowState,
    (added, removed): (Color32, Color32),
) -> bool {
    // Less beside a sheet, where the list is narrow.
    let name_width = (ui.available_width() * 0.3).clamp(90.0, 190.0);
    let plain = ui.visuals().text_color();
    let mut clicked = false;
    ui.push_id(id, |ui| {
        ui.horizontal_top(|ui| {
            let mark = egui::RichText::new(row.mark).monospace().strong();
            ui.label(mark.color(sign_color(row.mark, added, removed, plain)));
            let name = egui::RichText::new(&row.name).monospace().strong();
            ui.allocate_ui_with_layout(
                egui::vec2(name_width, 18.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(name_width);
                    let has_nets = row.detail.is_some_and(RowDetail::has_nets);
                    if has_nets || (state.can_draw && row.detail.is_some()) {
                        let button = egui::Button::selectable(state.is_open, name).wrap();
                        let tip = match (state.can_draw, has_nets) {
                            (true, true) => "Show it on the sheet, with every pin",
                            (true, false) => "Show it on the sheet",
                            (false, _) => "Show every pin",
                        };
                        let button = ui.add(button).on_hover_text(tip);
                        if state.scroll_to {
                            button.scroll_to_me(None);
                        }
                        clicked = button.clicked();
                        if clicked {
                            // The arrow keys go to the next row, not to the next button.
                            button.surrender_focus();
                        }
                    } else {
                        // As far in as the text of a button above or below.
                        let indent = ui.spacing().button_padding.x;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(indent);
                            ui.add(egui::Label::new(name).wrap());
                        });
                    }
                },
            );
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, item) in row.main.iter().enumerate() {
                        let color = match item.split(' ').next() {
                            Some("lost") => removed,
                            Some("gained") => added,
                            // A part that links two nets is easy to overlook.
                            Some("joins" | "joined") => C_COPPER,
                            _ => plain,
                        };
                        let comma = if i + 1 < row.main.len() { ",  " } else { "" };
                        ui.label(egui::RichText::new(format!("{item}{comma}")).color(color));
                    }
                });
                if !row.other.is_empty() {
                    ui.add(
                        egui::Label::new(egui::RichText::new(row.other.join(", ")).weak()).wrap(),
                    );
                }
            });
        });
    });
    clicked
}

/// The pins of both revisions side by side.
fn opened_row(
    ui: &mut egui::Ui,
    id: (usize, usize),
    opened: &Opened,
    (added, removed): (Color32, Color32),
) {
    let plain = ui.visuals().text_color();
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.push_id(("opened", id), |ui| {
            ui.columns(2, |columns| {
                for (ui, (title, lines)) in columns.iter_mut().zip([&opened.old, &opened.new]) {
                    ui.label(egui::RichText::new(title).strong());
                    ui.horizontal_wrapped(|ui| {
                        for line in lines {
                            let text = format!("{}{}", line.sign, line.text);
                            let color = sign_color(line.sign, added, removed, plain);
                            ui.label(egui::RichText::new(text).monospace().color(color));
                        }
                    });
                }
            });
        });
    });
}

/// Two small schematics for tests, without KiCad.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use etchy_circuit::{Circuit, Net, Part, FIELD_VALUE};

    /// Parts are `("R1", "10k", 2)` with their pin count, nets `("GND", "R1.2")`.
    pub(crate) fn schematic(
        parts: &[(&str, &str, usize)],
        nets: &[(&str, &str)],
    ) -> Arc<Schematic> {
        let parts = parts.iter().map(|(designator, value, pins)| Part {
            designator: designator.to_string(),
            ids: [format!("id {designator}")].into(),
            fields: [(FIELD_VALUE.to_string(), value.to_string())].into(),
            pins: (1..=*pins)
                .map(|p| (p.to_string(), String::new()))
                .collect(),
        });
        let nets = nets.iter().map(|(name, pins)| Net {
            name: name.to_string(),
            auto_named: false,
            pins: pins
                .split_whitespace()
                .map(|p| p.split_once('.').unwrap())
                .map(|(part, number)| Pin::new(part, number))
                .collect(),
        });
        Arc::new(Schematic {
            circuit: Circuit::new(parts.collect(), nets.collect()).unwrap(),
            label: "test".into(),
            read_with: "KiCad 10.0.5".into(),
            files: vec![],
            folders: vec![],
            warnings: vec![],
            boards: vec![],
            source: Default::default(),
        })
    }

    /// A pin moved from 3V3 to GND, a renamed net, a new value and a new part.
    pub(crate) fn pair() -> (Arc<Schematic>, Arc<Schematic>) {
        let old = schematic(
            &[("R1", "10k", 2), ("R2", "1k", 2), ("U4", "IMU", 4)],
            &[
                ("3V3", "U4.1 R1.1 U4.4"),
                ("GND", "U4.2 R2.2"),
                ("SCK", "U4.3 R1.2"),
            ],
        );
        let new = schematic(
            &[
                ("R1", "22k", 2),
                ("R2", "1k", 2),
                ("U4", "IMU", 4),
                ("C9", "1u", 2),
            ],
            &[
                ("3V3", "U4.1 R1.1 C9.1"),
                ("GND", "U4.2 R2.2 U4.4 C9.2"),
                ("SPI_SCK", "U4.3 R1.2"),
            ],
        );
        (old, new)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{pair, schematic};
    use super::*;

    fn view() -> CircuitView {
        let (old, new) = pair();
        CircuitView::new(&old, &new).unwrap()
    }

    /// Heading, then the names of the rows on screen.
    fn on_screen(view: &CircuitView) -> Vec<(String, Vec<String>)> {
        let rows = view.rows();
        rows.iter()
            .map(|s| {
                (
                    s.heading.clone(),
                    s.rows.iter().map(|r| r.name.clone()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn rows_put_connections_first() {
        let expected = [
            ("Nets (2)", vec!["3V3", "GND"]),
            ("Renamed nets (1)", vec!["SCK"]),
            ("Parts (2)", vec!["R1", "C9"]),
        ];
        let got = on_screen(&view());
        assert_eq!(got.len(), 3);
        for ((title, names), (want_title, want)) in got.iter().zip(&expected) {
            assert_eq!(title, want_title);
            assert_eq!(names, want);
        }
        assert_eq!(
            view().headline(),
            "2 net changes, 1 rename, 2 part changes."
        );
    }

    #[test]
    fn search_finds_a_pin_by_designator() {
        let mut v = view();
        v.looks.search = " u4.4 ".into();
        let got = on_screen(&v);
        assert_eq!(got[0].1, ["3V3", "GND"]);
        assert!(got[1].1.is_empty() && got[2].1.is_empty());
        for (search, section, name) in [("spi", 1, "SCK"), ("22K", 2, "R1"), ("gnd", 2, "C9")] {
            v.looks.search = search.into();
            assert_eq!(on_screen(&v)[section].1, [name], "{search}");
        }
    }

    #[test]
    fn filters_never_hide_the_counts() {
        let mut v = view();
        v.looks.show = [false; 5];
        let got = on_screen(&v);
        let titles: Vec<_> = got.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(titles, ["Nets (2)", "Renamed nets (1)", "Parts (2)"]);
        assert!(got.iter().all(|s| s.1.is_empty()));
        // A search says how many rows it left out, in open and closed sections.
        v.looks.search = "C9".into();
        assert_eq!(on_screen(&v)[2].0, "Parts (1 of 2 rows)");
        v.looks.search = "nothing like this".into();
        assert_eq!(on_screen(&v)[0].0, "Nets (0 of 2 rows)");
    }

    #[test]
    fn a_net_folded_into_a_sheet_rename_is_found() {
        let parts = [("U1", "X", 3)];
        let old = schematic(
            &parts,
            &[("/a/X", "U1.1"), ("/a/Y", "U1.2"), ("/a/Z", "U1.3")],
        );
        let new = schematic(
            &parts,
            &[("/b/X", "U1.1"), ("/b/Y", "U1.2"), ("/b/Z", "U1.3")],
        );
        let mut v = CircuitView::new(&old, &new).unwrap();
        v.looks.search = "/b/y".into();
        assert_eq!(
            on_screen(&v),
            [("Renamed nets (3)".to_string(), vec!["/a/".to_string()])]
        );
        let row = v.rows()[0].rows[0].detail.unwrap();
        let opened = v.opened(row);
        assert_eq!(opened.old.1[1].text, "/a/Y");
        assert_eq!(opened.new.1[1].text, "/b/Y");
    }

    fn signed(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| format!("{}{}", l.sign, l.text))
            .collect()
    }

    #[test]
    fn an_open_net_shows_all_its_pins_on_both_sides() {
        let v = view();
        let opened = v.opened(v.rows()[0].rows[0].detail.unwrap());
        assert_eq!(opened.old.0, "Old: 3V3, 3 pins");
        assert_eq!(signed(&opened.old.1), [" R1.1", " U4.1", "-U4.4"]);
        assert_eq!(opened.new.0, "New: 3V3, 3 pins");
        assert_eq!(signed(&opened.new.1), ["+C9.1", " R1.1", " U4.1"]);
    }

    #[test]
    fn an_open_net_tells_a_removed_part_from_its_successor() {
        // R2 is removed, and R1 takes its number and stays on the net.
        let old = schematic(
            &[("R1", "1k", 1), ("R2", "1k", 1), ("U1", "X", 1)],
            &[("A", "R1.1 R2.1 U1.1")],
        );
        let new = schematic(&[("R1", "1k", 1), ("U1", "X", 1)], &[("A", "R1.1 U1.1")]);
        let mut renumbered = new.circuit.parts()["R1"].clone();
        renumbered.designator = "R2".into();
        let nets = vec![etchy_circuit::Net {
            name: "A".into(),
            auto_named: false,
            pins: [Pin::new("R2", "1"), Pin::new("U1", "1")].into(),
        }];
        let parts = vec![renumbered, new.circuit.parts()["U1"].clone()];
        let new = Arc::new(Schematic {
            circuit: etchy_circuit::Circuit::new(parts, nets).unwrap(),
            label: String::new(),
            read_with: new.read_with.clone(),
            files: vec![],
            folders: vec![],
            warnings: vec![],
            boards: vec![],
            source: Default::default(),
        });
        let v = CircuitView::new(&old, &new).unwrap();
        let opened = v.opened(RowDetail::Net(0));
        assert_eq!(
            signed(&opened.old.1),
            [" R1.1 (now R2.1)", "-R2.1", " U1.1"]
        );
        assert_eq!(signed(&opened.new.1), [" R2.1", " U1.1"]);
    }

    #[test]
    fn a_board_that_does_not_agree_comes_before_the_lists() {
        use etchy_circuit::{check_board, BoardResult};
        let with = |apart: bool| {
            let mut s = schematic(&[("R1", "1k", 2)], &[("A", "R1.1 R1.2")]);
            let net = |n: u8| {
                [Some(
                    format!("N{}", if apart { n } else { 0 }).as_str().into(),
                )]
                .into()
            };
            let pins = [1, 2].map(|n| (Pin::new("R1", n.to_string()), net(n)));
            let no_limit = |_| Ok::<_, ()>(());
            let check =
                check_board(&s.circuit, &pins.into(), &Default::default(), no_limit).unwrap();
            Arc::get_mut(&mut s).unwrap().boards = vec![BoardResult::Checked {
                board: "main.kicad_pcb".into(),
                check: check.into(),
                notes: vec![],
            }];
            s
        };
        let same = CircuitView::new(&with(false), &with(false)).unwrap();
        assert!(!same.boards.first && same.boards.lines.len() == 1);
        let v = CircuitView::new(&with(false), &with(true)).unwrap();
        assert!(v.boards.first && v.boards.lines[0].1.contains("may be missing"));
        assert_eq!(v.headline(), "No changes.");
        // Both ways draw every line.
        for view in [same, v] {
            let texts: Vec<String> = view.boards.lines.iter().map(|(_, t)| t.clone()).collect();
            let ctx = egui::Context::default();
            let out = ctx.run_ui(Default::default(), |ui| board_lines(ui, &view.boards));
            let drawn = format!("{:?}", out.shapes);
            for text in texts {
                let start: String = text.chars().take(20).collect();
                assert!(drawn.contains(&start), "{start}");
            }
        }
    }

    #[test]
    fn different_kicad_versions_are_not_compared() {
        let (old, new) = pair();
        let mut other = schematic(&[("R1", "1k", 1)], &[]);
        Arc::get_mut(&mut other).unwrap().read_with = "KiCad 9.0.9".into();
        assert!(CircuitView::new(&old, &other).is_err());
        assert!(CircuitView::new(&old, &new).is_ok());
    }

    #[test]
    fn up_and_down_move_through_the_rows_on_screen() {
        let mut v = view();
        let name = |v: &CircuitView| v.looks.chosen.as_ref().map(|c| c.1.clone());
        let all: Vec<String> = v.choices().into_iter().map(|c| c.1).collect();
        let every: usize = v.sections.iter().map(|s| s.rows.len()).sum();
        // Every row has something to show on a sheet, or a reason why not.
        assert_eq!(all.len(), every);
        v.step(1);
        assert_eq!(name(&v), Some(all[0].clone()));
        v.step(1);
        assert_eq!(name(&v), Some(all[1].clone()));
        v.step(-5);
        assert_eq!(name(&v), Some(all[0].clone()));
        v.step(500);
        assert_eq!(name(&v), all.last().cloned());
        // Rows that a search hides are passed over.
        v.looks.search = "u4".into();
        let found: Vec<String> = v.choices().into_iter().map(|c| c.1).collect();
        assert!(found.len() < all.len() && !found.is_empty());
        v.looks.chosen = None;
        v.step(1);
        assert_eq!(name(&v), Some(found[0].clone()));
        v.looks.search = "nothing has this".into();
        v.looks.chosen = None;
        v.step(1);
        assert_eq!(name(&v), None);
    }

    #[test]
    fn the_chosen_row_is_found_again_after_a_reload() {
        let mut v = view();
        v.step(1);
        v.follow();
        assert!(v.pane.open);
        let chosen = v.looks.chosen.clone();
        // The same files read again, with the row at another place in the list.
        let mut again = view();
        again.looks = v.looks.clone();
        if let Some((_, _, detail)) = &mut again.looks.chosen {
            *detail = RowDetail::Net(99);
        }
        again.follow();
        assert_eq!(again.looks.chosen, chosen);
        assert!(again.pane.open);
        // The change is gone, so there is nothing to show.
        let (old, _) = pair();
        let mut same = CircuitView::new(&old, &old).unwrap();
        same.looks = v.looks.clone();
        same.follow();
        assert_eq!(same.looks.chosen, None);
        assert!(!same.pane.open);
    }
}
