//! What each row of the list marks on the sheets of the two revisions.

use std::collections::BTreeMap;

use crate::parts::PartChange;
use crate::report::{CircuitReport, RowDetail};
use crate::variants::VariantChange;
use crate::Pin;

/// Drawn as `-`, `+` or `~`, next to the colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sign {
    Lost,
    Gained,
    Changed,
}

/// What one row marks. Names are those of each revision itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowMarks {
    pub old: SideMarks,
    pub new: SideMarks,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SideMarks {
    pub pins: Vec<PinMark>,
    /// Parts to put a box around.
    pub parts: Vec<(String, Sign)>,
    /// Nets whose wires are tinted.
    pub nets: Vec<String>,
    /// Sheet symbols to put a box around, by the path that the names of their nets have,
    /// such as `/Power/`.
    pub sheets: Vec<String>,
    /// Why there is nothing to mark in this revision.
    pub note: Option<String>,
}

/// A pin that left or joined a net.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinMark {
    pub pin: Pin,
    pub sign: Sign,
    pub net: String,
}

impl SideMarks {
    fn note(text: &str) -> Self {
        Self {
            note: Some(text.into()),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pins.is_empty()
            && self.parts.is_empty()
            && self.nets.is_empty()
            && self.sheets.is_empty()
    }
}

const NOT_IN_OLD: &str = "Not in the old revision";
const NOT_IN_NEW: &str = "Not in the new revision";

impl CircuitReport {
    /// What a row marks. Each side has something marked or a note that says why not.
    pub fn marks(&self, detail: RowDetail) -> RowMarks {
        match detail {
            RowDetail::Net(index) => self.net_marks(index),
            RowDetail::SheetRename(index) => self.sheet_marks(index),
            RowDetail::Part(index) => self.part_marks(index),
            RowDetail::Renumbered(index) => match self.parts.get(index) {
                Some(PartChange::Renumbered { old, new }) => boxes([(old.clone(), new.clone())]),
                _ => RowMarks::default(),
            },
            RowDetail::Variant(index) => self.variant_marks(index),
        }
    }

    /// The old designator of each renumbered part, by the new one.
    fn old_names(&self) -> BTreeMap<&str, &str> {
        let parts = self.parts.iter();
        parts
            .filter_map(|p| match p {
                PartChange::Renumbered { old, new } => Some((new.as_str(), old.as_str())),
                _ => None,
            })
            .collect()
    }

    fn net_marks(&self, index: usize) -> RowMarks {
        let Some(change) = self.nets.changes.get(index) else {
            return RowMarks::default();
        };
        let old_names = self.old_names();
        // The list names pins as in the new revision, but a pin of a removed part as it was.
        // One name can stand for both.
        let mut removed = change.from_removed_parts.clone();
        let old_pin = |pin: &Pin| {
            if let Some(at) = removed.iter().position(|gone| gone == pin) {
                return removed.swap_remove(at);
            }
            let part = old_names.get(pin.part.as_str()).copied();
            Pin::new(part.unwrap_or(&pin.part), &pin.number)
        };
        let old = match &change.old {
            Some(net) => SideMarks {
                pins: pin_marks(change.lost.iter().map(old_pin), Sign::Lost, net),
                nets: vec![net.clone()],
                ..SideMarks::default()
            },
            None => SideMarks::note(NOT_IN_OLD),
        };
        let new = match &change.new {
            Some(net) => SideMarks {
                pins: pin_marks(change.gained.iter().cloned(), Sign::Gained, net),
                nets: vec![net.clone()],
                ..SideMarks::default()
            },
            None => SideMarks::note(NOT_IN_NEW),
        };
        RowMarks { old, new }
    }

    fn sheet_marks(&self, index: usize) -> RowMarks {
        let Some(sheet) = self.nets.sheet_renames.get(index) else {
            return RowMarks::default();
        };
        let (old, new) = self.nets_of_sheet(sheet).unzip();
        let side = |nets, sheet: &String| SideMarks {
            nets,
            sheets: vec![sheet.clone()],
            ..SideMarks::default()
        };
        RowMarks {
            old: side(old, &sheet.old),
            new: side(new, &sheet.new),
        }
    }

    fn part_marks(&self, index: usize) -> RowMarks {
        let one = |part: &str, sign| SideMarks {
            parts: vec![(part.into(), sign)],
            ..SideMarks::default()
        };
        match self.parts.get(index) {
            Some(PartChange::Added(part)) => RowMarks {
                old: SideMarks::note(NOT_IN_OLD),
                new: one(&part.designator, Sign::Gained),
            },
            Some(PartChange::Removed(part)) => RowMarks {
                old: one(&part.designator, Sign::Lost),
                new: SideMarks::note(NOT_IN_NEW),
            },
            Some(
                PartChange::Field { designator, .. }
                | PartChange::Pin { designator, .. }
                | PartChange::Replaced { designator },
            ) => boxes([self.both_names(designator)]),
            Some(PartChange::Renumbered { old, new }) => boxes([(old.clone(), new.clone())]),
            None => RowMarks::default(),
        }
    }

    fn both_names(&self, new: &str) -> (String, String) {
        let old = self.old_names().get(new).copied().unwrap_or(new);
        (old.into(), new.into())
    }

    fn variant_marks(&self, index: usize) -> RowMarks {
        let (variant, only) = match self.variants.get(index) {
            Some(VariantChange::Added { variant }) => (variant, None),
            Some(VariantChange::Removed { .. }) => {
                let note = "The variant is gone, with all that it changed";
                return RowMarks {
                    old: SideMarks::note(note),
                    new: SideMarks::note(note),
                };
            }
            Some(VariantChange::Field {
                variant,
                designator,
                ..
            }) => (variant, Some(designator)),
            None => return RowMarks::default(),
        };
        let mut names: Vec<(String, String)> = (self.variants.iter())
            .filter_map(|change| match change {
                VariantChange::Field {
                    variant: v,
                    designator,
                    ..
                } if v == variant && only.is_none_or(|only| only == designator) => {
                    Some(self.both_names(designator))
                }
                _ => None,
            })
            .collect();
        names.dedup();
        if names.is_empty() {
            let note = "The variant changes no part";
            return RowMarks {
                old: SideMarks::note(NOT_IN_OLD),
                new: SideMarks::note(note),
            };
        }
        let mut marks = boxes(names);
        // A part that is new has no place in the old revision.
        let is_new = |name: &String| {
            let mut parts = self.parts.iter();
            parts.any(|p| matches!(p, PartChange::Added(p) if p.designator == *name))
        };
        let new_parts: Vec<bool> = marks.new.parts.iter().map(|(p, _)| is_new(p)).collect();
        let mut keep = new_parts.iter().map(|is_new| !is_new);
        marks.old.parts.retain(|_| keep.next().unwrap_or(true));
        if marks.old.is_empty() {
            marks.old = SideMarks::note(NOT_IN_OLD);
        }
        marks
    }
}

fn pin_marks(pins: impl Iterator<Item = Pin>, sign: Sign, net: &str) -> Vec<PinMark> {
    let net = net.to_string();
    pins.map(|pin| PinMark {
        pin,
        sign,
        net: net.clone(),
    })
    .collect()
}

/// Boxes around the same parts in both revisions, by their old and new names.
fn boxes(names: impl IntoIterator<Item = (String, String)>) -> RowMarks {
    let (old, new) = names
        .into_iter()
        .map(|(old, new)| ((old, Sign::Changed), (new, Sign::Changed)))
        .unzip();
    let side = |parts| SideMarks {
        parts,
        ..SideMarks::default()
    };
    RowMarks {
        old: side(old),
        new: side(new),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part, pins};
    use crate::{compare, Circuit, SideInfo};

    fn report(old: &Circuit, new: &Circuit) -> CircuitReport {
        let side = || SideInfo {
            label: String::new(),
            parts: 0,
            nets: 0,
            variants: 0,
            warnings: vec![],
            boards: vec![],
        };
        CircuitReport::new(compare(old, new).unwrap(), side(), side(), String::new())
    }

    /// The marks of the row that has this name.
    fn marks(report: &CircuitReport, name: &str) -> RowMarks {
        let sections = report.sections();
        let mut rows = sections.iter().flat_map(|s| &s.rows);
        let row = rows.find(|row| row.name == name).expect("there is a row");
        report.marks(row.detail.expect("every row has a detail"))
    }

    fn shown(side: &SideMarks) -> Vec<String> {
        let sign = |sign| match sign {
            Sign::Lost => '-',
            Sign::Gained => '+',
            Sign::Changed => '~',
        };
        let pins = side.pins.iter();
        let pins = pins.map(|p| format!("{}{} {}", sign(p.sign), p.pin, p.net));
        let parts = side.parts.iter().map(|(p, s)| format!("{}{p}", sign(*s)));
        pins.chain(parts).collect()
    }

    #[test]
    fn a_moved_pin_is_lost_on_the_old_side_and_gained_on_the_new() {
        let parts = || vec![part("R1", "a", "1k", 2), part("R2", "b", "1k", 2)];
        let more = || [parts(), vec![part("U1", "c", "x", 3)]].concat();
        let old = circuit(more(), &[("A", "R1.1 R2.1 U1.1"), ("B", "R1.2 U1.2")]);
        let new = circuit(more(), &[("A", "R2.1 U1.1"), ("B", "R1.1 R1.2 U1.2")]);
        let report = report(&old, &new);
        let a = marks(&report, "A");
        assert_eq!(shown(&a.old), ["-R1.1 A"]);
        assert_eq!(shown(&a.new), [""; 0]);
        assert_eq!(
            (a.old.nets, a.new.nets),
            (vec!["A".into()], vec!["A".into()])
        );
        let b = marks(&report, "B");
        assert_eq!(shown(&b.old), [""; 0]);
        assert_eq!(shown(&b.new), ["+R1.1 B"]);
    }

    #[test]
    fn a_renumbered_part_has_its_own_name_on_each_side() {
        let parts = |name| vec![part(name, "a", "1k", 2), part("U1", "c", "x", 3)];
        let old = circuit(parts("R1"), &[("A", "R1.1 U1.1 U1.2"), ("B", "R1.2 U1.3")]);
        let new = circuit(parts("R7"), &[("A", "U1.1 U1.2"), ("B", "R7.1 R7.2 U1.3")]);
        let report = report(&old, &new);
        assert_eq!(shown(&marks(&report, "A").old), ["-R1.1 A"]);
        assert_eq!(shown(&marks(&report, "B").new), ["+R7.1 B"]);
        let row = marks(&report, "R7");
        assert_eq!(shown(&row.old), ["~R1"]);
        assert_eq!(shown(&row.new), ["~R7"]);
    }

    #[test]
    fn a_removed_part_whose_number_was_reused() {
        let u = || part("U1", "c", "x", 3);
        // R1 is removed, and R2 takes its number. Both leave the net.
        let old = circuit(
            vec![part("R1", "a", "1k", 2), part("R2", "b", "2k", 2), u()],
            &[("A", "R1.1 R2.1 U1.1 U1.2"), ("B", "R2.2 U1.3")],
        );
        let new = circuit(
            vec![part("R1", "b", "2k", 2), u()],
            &[("A", "U1.1 U1.2"), ("B", "R1.2 U1.3")],
        );
        let mut found = shown(&marks(&report(&old, &new), "A").old);
        found.sort();
        assert_eq!(found, ["-R1.1 A", "-R2.1 A"]);
    }

    #[test]
    fn added_and_removed_parts_are_on_one_side() {
        let u = || part("U1", "c", "x", 3);
        let old = circuit(vec![part("R1", "a", "1k", 2), u()], &[("A", "R1.1 U1.1")]);
        let new = circuit(vec![part("C1", "b", "1u", 2), u()], &[("A", "C1.1 U1.1")]);
        let report = report(&old, &new);
        let added = marks(&report, "C1");
        assert_eq!(added.old.note.as_deref(), Some(NOT_IN_OLD));
        assert_eq!(shown(&added.new), ["+C1"]);
        let removed = marks(&report, "R1");
        assert_eq!(shown(&removed.old), ["-R1"]);
        assert_eq!(removed.new.note.as_deref(), Some(NOT_IN_NEW));
    }

    #[test]
    fn a_renamed_net_has_no_pins_and_a_name_on_each_side() {
        let parts = || vec![part("R1", "a", "1k", 2), part("R2", "b", "1k", 2)];
        let old = circuit(parts(), &[("CLK", "R1.1 R2.1")]);
        let new = circuit(parts(), &[("SCK", "R1.1 R2.1")]);
        let row = marks(&report(&old, &new), "CLK");
        assert!(row.old.pins.is_empty() && row.new.pins.is_empty());
        assert_eq!(row.old.nets, ["CLK"]);
        assert_eq!(row.new.nets, ["SCK"]);
    }

    #[test]
    fn a_renamed_sheet_marks_its_symbol_and_every_net() {
        let parts = || vec![part("R1", "a", "1k", 4), part("R2", "b", "1k", 4)];
        let nets = |sheet: &str| -> Vec<(String, String)> {
            let one = |n| (format!("/{sheet}/N{n}"), format!("R1.{n} R2.{n}"));
            (1..=4).map(one).collect()
        };
        let make = |sheet| {
            let nets = nets(sheet);
            let nets: Vec<(&str, &str)> = nets.iter().map(|(a, b)| (&**a, &**b)).collect();
            circuit(parts(), &nets)
        };
        let row = marks(&report(&make("Power"), &make("Supply")), "/Power/");
        assert_eq!(row.old.sheets, ["/Power/"]);
        assert_eq!(row.new.sheets, ["/Supply/"]);
        assert_eq!(row.old.nets.len(), 4);
        assert_eq!(row.new.nets[0], "/Supply/N1");
        assert_eq!(pins("R1.1")[0].number, "1");
    }
}
