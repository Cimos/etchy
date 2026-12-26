//! Where everything is that connects pins on an Altium sheet.
//!
//! etchy read all of this before, to check altium_monkey's nets. Buses and harnesses are
//! left out: a pin that leads only to one of them has no proof of its place.

use std::collections::{BTreeSet, HashMap};

use etchy_circuit::{NameKind, PlacedName, PlacedPin, PlacedSheet, PlacedSymbol, Point, Sheet};

use crate::altium_sheet::{What, GRAPHICAL, KIND};
use crate::altium_tree::{NewIds, Tree};
use crate::work::Work;
use crate::{Cancel, ConvertError};

/// Altium's unit is 10 mil, and etchy has it in hundred-thousandths.
const PER_UNIT: i64 = 100_000;
const MM_PER_UNIT: f64 = 0.254;

/// All sheets together, each counted once for every use.
const MAX_ITEMS: usize = 5_000_000;

/// A project as it was read, to show changes on its sheets.
#[derive(Debug)]
pub struct AltiumSource {
    pub(crate) tree: Tree,
    pub(crate) ids: NewIds,
    /// The part that each symbol belongs to, by the use of its sheet and its number there.
    pub(crate) parts: HashMap<(usize, usize), String>,
}

/// The identity of a use of a sheet. Only the name of its file, since the two revisions are
/// in two folders.
pub(crate) fn id_of(tree: &Tree, at: usize) -> String {
    let used = &tree.uses[at];
    let file = tree.file(used.sheet).file_name().unwrap_or_default();
    format!("{}{}", file.to_string_lossy(), used.path)
}

pub(crate) fn altium_places(source: &AltiumSource) -> Result<Vec<Sheet>, ConvertError> {
    places_within(source, &Work::new(&Cancel::default()))
}

/// Every use of a sheet has its own copy of all names on it, so a long name on a sheet that
/// is used often comes to very much. `work` counts them before they are copied.
fn places_within(source: &AltiumSource, work: &Work) -> Result<Vec<Sheet>, ConvertError> {
    let tree = &source.tree;
    let mut times: HashMap<usize, usize> = HashMap::new();
    for used in &tree.uses {
        *times.entry(used.sheet).or_default() += 1;
    }
    // The uses that each sheet symbol of a use leads to. A channel has several.
    let mut below: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (at, used) in tree.uses.iter().enumerate() {
        if let Some(above) = used.above {
            below.entry(above).or_default().push(at);
        }
    }
    let mut ids = Vec::new();
    for (at, used) in tree.uses.iter().enumerate() {
        work.text(&[used.path.len()])?;
        ids.push(id_of(tree, at));
    }
    let mut left = MAX_ITEMS;
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for (at, used) in tree.uses.iter().enumerate() {
        let own = &tree.sheets[used.sheet];
        let pins: usize = own.symbols.iter().map(|s| s.pins.len() + 1).sum();
        let points: usize = own.wires.iter().map(Vec::len).sum();
        let entries = own.things.iter().map(|thing| match thing.what {
            What::SheetEntry(sub) => below.get(&(at, sub)).map_or(0, Vec::len),
            _ => thing.at.len(),
        });
        let items = 1 + pins + points + entries.sum::<usize>();
        left = left.checked_sub(items).ok_or_else(|| {
            ConvertError::Design(format!(
                "the sheets have over {MAX_ITEMS} pins and wires, more than etchy marks"
            ))
        })?;

        let looked_at = own.things.iter().map(|thing| thing.at.len()).sum::<usize>();
        work.steps(&[looked_at + points, own.masks.len()])?;

        // Altium counts up from the bottom, and a drawing down from the top.
        let height = own.page.map_or(0, |(_, height)| height * PER_UNIT);
        let place = |(x, y): Point| (x, height - y);
        let mut names = Vec::new();
        for thing in &own.things {
            // A pin right on one of these is joined to it, so it does touch something. What
            // it leads to is not followed.
            if matches!(thing.what, What::HarnessEntry(_) | What::BusEntry) {
                names.extend(thing.at.iter().map(|p| PlacedName {
                    at: place(*p),
                    kind: NameKind::SheetPin,
                    ..PlacedName::default()
                }));
                continue;
            }
            // Several nets in one are followed by altium_monkey only.
            let is_many = !thing.harness.is_empty() || thing.name.contains("..");
            if is_many || thing.unusual.is_some() || thing.at.iter().any(|p| own.is_masked(*p)) {
                continue;
            }
            let kind = match thing.what {
                What::Label => NameKind::Local,
                What::PowerPort | What::OffSheet => NameKind::Global,
                What::Port => NameKind::Port,
                What::SheetEntry(_) => NameKind::SheetPin,
                What::HarnessEntry(_) | What::Connector | What::BusEntry | What::Junction => {
                    continue
                }
            };
            let leads_to = match thing.what {
                What::SheetEntry(sub) => {
                    let uses = below.get(&(at, sub)).into_iter().flatten();
                    uses.map(|at| ids[*at].as_str()).collect()
                }
                _ => vec![""],
            };
            for leads_to in leads_to {
                work.text(&[thing.at.len(), thing.name.len() + leads_to.len()])?;
                names.extend(thing.at.iter().map(|p| PlacedName {
                    text: thing.name.clone(),
                    at: place(*p),
                    kind,
                    leads_to: leads_to.to_string(),
                    ..PlacedName::default()
                }));
            }
        }
        let is_wire =
            |wire: &&Vec<Point>| wire.len() > 1 && !wire.iter().any(|p| own.is_masked(*p));
        let wires = own.wires.iter().filter(is_wire);
        let junctions = own
            .things
            .iter()
            .filter(|thing| thing.what == What::Junction);

        let mut symbols = Vec::new();
        for (n, symbol) in own.symbols.iter().enumerate() {
            let part = source.parts.get(&(at, n));
            let Some(part) = part.filter(|_| symbol.fields[KIND] != GRAPHICAL) else {
                continue;
            };
            let numbers = symbol.pins.iter().map(|pin| pin.number.len());
            work.text(&[part.len() + numbers.sum::<usize>()])?;
            let pins: Vec<PlacedPin> = (symbol.pins.iter())
                .map(|pin| PlacedPin {
                    number: pin.number.clone(),
                    at: place(pin.end),
                    hidden: pin.hidden,
                    joins_by_name: pin.hidden && pin.hidden_net.is_some(),
                })
                .collect();
            let ends = pins
                .iter()
                .map(|pin| pin.at)
                .chain([place(symbol.location)]);
            let low = ends
                .clone()
                .fold((i64::MAX, i64::MAX), |a, b| (a.0.min(b.0), a.1.min(b.1)));
            let high = ends.fold((i64::MIN, i64::MIN), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            symbols.push(PlacedSymbol {
                part: part.clone(),
                min: low,
                max: high,
                pins,
            });
        }

        // The box of a sheet symbol, by where its entries and its corner are.
        let mut sub_sheets = Vec::new();
        for (n, sub) in own.subs.iter().enumerate() {
            for child in below.get(&(at, n)).into_iter().flatten() {
                work.text(&[ids[*child].len() + sub.name.len()])?;
                sub_sheets.push(PlacedSheet {
                    id: ids[*child].clone(),
                    name: sub.name.clone(),
                    min: place((sub.location.0, sub.location.1)),
                    max: place((sub.location.0 + sub.size.0, sub.location.1 - sub.size.1)),
                });
            }
        }

        let stem = tree.file(used.sheet).file_stem().unwrap_or_default();
        let mut name = stem.to_string_lossy().into_owned();
        let count = times[&used.sheet];
        let mut note = None;
        if count > 1 {
            let number = seen.entry(used.sheet).or_default();
            *number += 1;
            name = format!("{name}, use {number} of {count}");
            let one =
                "Altium has one drawing for every use of this sheet, so the part numbers on it";
            note = Some(format!("{one} may differ"));
        }
        out.push(Sheet {
            id: ids[at].clone(),
            name,
            prefix: String::new(),
            page: own
                .page
                .map(|(w, h)| (w as f64 * MM_PER_UNIT, h as f64 * MM_PER_UNIT)),
            units_per_mm: PER_UNIT as f64 / MM_PER_UNIT,
            ends_join_lines: true,
            kinds_join: false,
            symbols,
            wires: wires
                .map(|w| w.iter().map(|p| place(*p)).collect())
                .collect(),
            junctions: junctions.flat_map(|j| &j.at).map(|p| place(*p)).collect(),
            names,
            sub_sheets,
            note,
        });
    }
    // A sheet that is there twice under one id could be taken for the other.
    let ids: BTreeSet<&str> = out.iter().map(|sheet| sheet.id.as_str()).collect();
    if ids.len() < out.len() {
        for (n, sheet) in out.iter_mut().enumerate() {
            sheet.names.retain(|name| name.kind != NameKind::SheetPin);
            sheet.id = format!("{}#{n}", sheet.id);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::altium_tree::read_tree;
    use crate::testing::{write_project, Drawing};

    #[test]
    fn long_names_on_a_sheet_that_is_used_often_are_counted() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("p.PrjPcb");
        let (mut top, mut io) = (Drawing::new(), Drawing::new());
        top.sub("Repeat(CH,1,20)", "SUB", "io.SchDoc");
        io.label(&"x".repeat(1000), (0, 0));
        write_project(&path, &[("top.SchDoc", &top), ("io.SchDoc", &io)], "");
        let cancel = Cancel::default();
        let (tree, _) = read_tree(&path, &Work::new(&cancel)).unwrap();
        let ids = NewIds::new(&tree.sheets);
        let parts = HashMap::new();
        let source = AltiumSource { tree, ids, parts };
        // 20 names of 1000 letters, and the ids.
        let sheets = places_within(&source, &Work::with(&cancel, 1000, 25_000)).unwrap();
        assert_eq!(sheets.len(), 21);
        let error = places_within(&source, &Work::with(&cancel, 1000, 15_000)).unwrap_err();
        assert!(error.to_string().contains("too much text"), "{error}");
    }

    /// A pin can be right on the end of a bus entry, and then it does touch something.
    #[test]
    fn a_bus_entry_is_something_to_touch() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("p.PrjPcb");
        let mut d = Drawing::new();
        d.0[0] += "|SheetStyle=6";
        d.add("RECORD=37|Location.X=10|Location.Y=20|Corner.X=20|Corner.Y=30");
        write_project(&path, &[("main.SchDoc", &d)], "");
        let cancel = Cancel::default();
        let (tree, _) = read_tree(&path, &Work::new(&cancel)).unwrap();
        let ids = NewIds::new(&tree.sheets);
        let parts = HashMap::new();
        let sheets = altium_places(&AltiumSource { tree, ids, parts }).unwrap();
        let names = sheets[0].names.iter();
        let at: Vec<Point> = names.map(|name| name.at).collect();
        assert_eq!(at, [(1_000_000, 93_000_000), (2_000_000, 92_000_000)]);
        assert!(sheets[0]
            .names
            .iter()
            .all(|n| n.kind == NameKind::SheetPin && n.text.is_empty()));
    }
}
