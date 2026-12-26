//! Where everything is that connects pins on an Altium sheet.
//!
//! etchy read all of this before, to check altium_monkey's nets. Buses and harnesses are
//! left out: a pin that leads only to one of them has no proof of its place.

use std::collections::{BTreeSet, HashMap};

use etchy_circuit::{NameKind, PlacedName, PlacedPin, PlacedSheet, PlacedSymbol, Point, Sheet};

use crate::altium_sheet::{What, GRAPHICAL, KIND};
use crate::altium_tree::{NewIds, Tree};
use crate::ConvertError;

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
    let mut left = MAX_ITEMS;
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for (at, used) in tree.uses.iter().enumerate() {
        let own = &tree.sheets[used.sheet];
        let pins: usize = own.symbols.iter().map(|s| s.pins.len() + 1).sum();
        let points: usize = own.wires.iter().map(Vec::len).sum();
        let entries = own.things.iter().map(|thing| match thing.what {
            What::SheetEntry(sub) => below.get(&(at, sub)).map_or(0, Vec::len),
            _ => 2,
        });
        let items = 1 + pins + points + entries.sum::<usize>();
        left = left.checked_sub(items).ok_or_else(|| {
            ConvertError::Design(format!(
                "the sheets have over {MAX_ITEMS} pins and wires, more than etchy marks"
            ))
        })?;

        // Altium counts up from the bottom, and a drawing down from the top.
        let height = own.page.map_or(0, |(_, height)| height * PER_UNIT);
        let place = |(x, y): Point| (x, height - y);
        let mut names = Vec::new();
        for thing in &own.things {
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
                    uses.map(|at| id_of(tree, *at)).collect()
                }
                _ => vec![String::new()],
            };
            for leads_to in leads_to {
                names.extend(thing.at.iter().map(|p| PlacedName {
                    text: thing.name.clone(),
                    at: place(*p),
                    kind,
                    leads_to: leads_to.clone(),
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
        let sub_sheets = own.subs.iter().enumerate().flat_map(|(n, sub)| {
            let uses = below.get(&(at, n)).into_iter().flatten();
            uses.map(move |child| PlacedSheet {
                id: id_of(tree, *child),
                name: sub.name.clone(),
                min: place((sub.location.0, sub.location.1)),
                max: place((sub.location.0 + sub.size.0, sub.location.1 - sub.size.1)),
            })
        });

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
            id: id_of(tree, at),
            name,
            prefix: String::new(),
            page: own
                .page
                .map(|(w, h)| (w as f64 * MM_PER_UNIT, h as f64 * MM_PER_UNIT)),
            units_per_mm: PER_UNIT as f64 / MM_PER_UNIT,
            ends_join_lines: true,
            symbols,
            wires: wires
                .map(|w| w.iter().map(|p| place(*p)).collect())
                .collect(),
            junctions: junctions.flat_map(|j| &j.at).map(|p| place(*p)).collect(),
            names,
            sub_sheets: sub_sheets.collect(),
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
