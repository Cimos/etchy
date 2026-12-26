//! The guarantee: the list of changes is always enough to rebuild the new
//! circuit from the old one. Random circuits get random edits, and the edited
//! data, not the comparison, says what should have been found.

use std::collections::{BTreeMap, BTreeSet};

use etchy_circuit::{
    check_for_tests, compare, Circuit, CircuitReport, Comparison, Net, NetKind, Part, PartChange,
    Pin, SideInfo, SideMarks, Sign, FIELD_FOOTPRINT, FIELD_VALUE,
};
use proptest::collection::vec;
use proptest::prelude::*;

/// A design that can be edited. `key` says which part is which whatever the
/// designator and the stored ids say.
#[derive(Clone, Debug)]
struct Design {
    parts: Vec<DesignPart>,
    nets: Vec<DesignNet>,
    /// Name, then part key, then field.
    variants: BTreeMap<String, BTreeMap<usize, BTreeMap<String, String>>>,
    /// Source of numbers that were never used before.
    next: usize,
    ids_dropped: bool,
}

#[derive(Clone, Debug)]
struct DesignPart {
    key: usize,
    designator: String,
    ids: BTreeSet<String>,
    fields: BTreeMap<String, String>,
    pins: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct DesignNet {
    name: String,
    auto_named: bool,
    pins: BTreeSet<(usize, String)>,
}

/// The numbers pick a part, pin or net, wrapping round if they are too big.
#[derive(Clone, Debug)]
enum Edit {
    MovePin(usize, usize),
    Disconnect(usize),
    AlsoConnect(usize, usize),
    SwapPins(usize, usize),
    Split(usize, u64),
    Merge(usize, usize),
    AddPart(Vec<usize>),
    DeletePart(usize),
    ReplaceUnderNewNumber(usize),
    ReplaceInPlace(usize),
    DeleteAndReuseNumber(usize, usize),
    RenameNet(usize, bool),
    SwapNetNames(usize, usize),
    RenameSheet(bool),
    Renumber(usize),
    ReannotateAll(usize),
    ChangeField(usize, usize, u8),
    ChangePinName(usize),
    DropPinNumber(usize),
    DropAllIds(bool),
    SetInVariant(u8, usize, usize, u8),
    ResetInVariant(u8, usize),
    AddVariant(u8),
    RemoveVariant(u8),
}

impl Design {
    fn fresh(&mut self) -> usize {
        self.next += 1;
        self.next
    }

    /// Every pin of every part, connected or not.
    fn pin(&self, pick: usize) -> Option<(usize, String)> {
        let all: Vec<_> = self
            .parts
            .iter()
            .flat_map(|p| p.pins.keys().map(|n| (p.key, n.clone())))
            .collect();
        (!all.is_empty()).then(|| all[pick % all.len()].clone())
    }

    fn net(&self, pick: usize) -> Option<usize> {
        (!self.nets.is_empty()).then(|| pick % self.nets.len())
    }

    fn disconnect(&mut self, pin: &(usize, String)) {
        for net in &mut self.nets {
            net.pins.remove(pin);
        }
    }

    fn add_part(&mut self, pins: usize) -> usize {
        let n = self.fresh();
        self.parts.push(DesignPart {
            key: n,
            designator: format!("N{n}"),
            ids: [format!("id{n}")].into(),
            fields: [(FIELD_VALUE.to_string(), "1k".to_string())].into(),
            pins: (1..=pins).map(|p| (p.to_string(), String::new())).collect(),
        });
        n
    }

    fn delete_part(&mut self, i: usize) {
        let gone = self.parts.remove(i);
        for net in &mut self.nets {
            net.pins.retain(|(key, _)| *key != gone.key);
        }
    }

    fn apply(&mut self, edit: &Edit) {
        let parts = self.parts.len();
        match edit {
            Edit::MovePin(p, n) => {
                if let (Some(pin), Some(n)) = (self.pin(*p), self.net(*n)) {
                    self.disconnect(&pin);
                    self.nets[n].pins.insert(pin);
                }
            }
            Edit::Disconnect(p) => {
                if let Some(pin) = self.pin(*p) {
                    self.disconnect(&pin);
                }
            }
            Edit::AlsoConnect(p, n) => {
                if let (Some(pin), Some(n)) = (self.pin(*p), self.net(*n)) {
                    self.nets[n].pins.insert(pin);
                }
            }
            Edit::SwapPins(a, b) => {
                if let (Some(a), Some(b)) = (self.pin(*a), self.pin(*b)) {
                    for net in &mut self.nets {
                        let (had_a, had_b) = (net.pins.remove(&a), net.pins.remove(&b));
                        if had_a {
                            net.pins.insert(b.clone());
                        }
                        if had_b {
                            net.pins.insert(a.clone());
                        }
                    }
                }
            }
            Edit::Split(n, mask) => {
                if let Some(n) = self.net(*n) {
                    let id = self.fresh();
                    let (mut stay, mut go) = (BTreeSet::new(), BTreeSet::new());
                    for (i, pin) in self.nets[n].pins.iter().enumerate() {
                        let side = if mask >> (i % 64) & 1 == 1 {
                            &mut go
                        } else {
                            &mut stay
                        };
                        side.insert(pin.clone());
                    }
                    self.nets[n].pins = stay;
                    self.nets.push(DesignNet {
                        name: format!("/main/SPLIT{id}"),
                        auto_named: false,
                        pins: go,
                    });
                }
            }
            Edit::Merge(a, b) => {
                if let (Some(a), Some(b)) = (self.net(*a), self.net(*b)) {
                    if a != b {
                        let pins = std::mem::take(&mut self.nets[b].pins);
                        self.nets[a].pins.extend(pins);
                        self.nets.remove(b);
                    }
                }
            }
            Edit::AddPart(nets) => {
                let key = self.add_part(nets.len());
                for (i, n) in nets.iter().enumerate() {
                    if let Some(n) = self.net(*n) {
                        self.nets[n].pins.insert((key, (i + 1).to_string()));
                    }
                }
            }
            Edit::DeletePart(i) => {
                if parts > 1 {
                    self.delete_part(i % parts);
                }
            }
            Edit::ReplaceUnderNewNumber(i) | Edit::ReplaceInPlace(i) => {
                let i = i % parts;
                let n = self.fresh();
                let old = self.parts[i].key;
                self.parts[i].key = n;
                self.parts[i].ids = [format!("id{n}")].into();
                if matches!(edit, Edit::ReplaceUnderNewNumber(_)) {
                    self.parts[i].designator = format!("N{n}");
                }
                for variant in self.variants.values_mut() {
                    if let Some(fields) = variant.remove(&old) {
                        variant.insert(n, fields);
                    }
                }
                for net in &mut self.nets {
                    net.pins = std::mem::take(&mut net.pins)
                        .into_iter()
                        .map(|(key, pin)| (if key == old { n } else { key }, pin))
                        .collect();
                }
            }
            Edit::DeleteAndReuseNumber(gone, takes) => {
                if parts > 1 {
                    let gone = gone % parts;
                    let name = self.parts[gone].designator.clone();
                    self.delete_part(gone);
                    let takes = takes % self.parts.len();
                    self.parts[takes].designator = name;
                }
            }
            Edit::RenameNet(n, auto) => {
                if let Some(n) = self.net(*n) {
                    let id = self.fresh();
                    self.nets[n].auto_named = *auto;
                    self.nets[n].name = if *auto {
                        format!("Net-(N{id})")
                    } else {
                        format!("RENAMED{id}")
                    };
                }
            }
            Edit::SwapNetNames(a, b) => {
                if let (Some(a), Some(b)) = (self.net(*a), self.net(*b)) {
                    if a == b {
                        return;
                    }
                    // Whether a name is made up goes with the name.
                    let pins = std::mem::take(&mut self.nets[a].pins);
                    let pins = std::mem::replace(&mut self.nets[b].pins, pins);
                    self.nets[a].pins = pins;
                }
            }
            Edit::RenameSheet(deeper) => {
                let id = self.fresh();
                let to = if *deeper {
                    format!("/s{id}/main/")
                } else {
                    format!("/s{id}/")
                };
                for net in &mut self.nets {
                    if let Some(tail) = net.name.strip_prefix("/main/") {
                        net.name = format!("{to}{tail}");
                    }
                }
            }
            Edit::Renumber(i) => {
                let n = self.fresh();
                self.parts[i % parts].designator = format!("N{n}");
            }
            Edit::ReannotateAll(by) => {
                // The same designators, handed round to other parts.
                let names: Vec<_> = self.parts.iter().map(|p| p.designator.clone()).collect();
                for (i, part) in self.parts.iter_mut().enumerate() {
                    part.designator = names[(i + by) % parts].clone();
                }
            }
            Edit::ChangeField(i, which, to) => {
                let fields = &mut self.parts[i % parts].fields;
                let key = [FIELD_VALUE, FIELD_FOOTPRINT, "MPN"][which % 3].to_string();
                match to {
                    0 => fields.remove(&key),
                    1 => fields.insert(key, String::new()),
                    n => fields.insert(key, format!("{n}k")),
                };
            }
            Edit::ChangePinName(p) => {
                if let Some((key, number)) = self.pin(*p) {
                    let n = self.fresh();
                    let part = self.parts.iter_mut().find(|p| p.key == key).unwrap();
                    part.pins.insert(number, format!("NAME{n}"));
                }
            }
            Edit::DropPinNumber(p) => {
                if let Some(pin) = self.pin(*p) {
                    self.disconnect(&pin);
                    let part = self.parts.iter_mut().find(|p| p.key == pin.0).unwrap();
                    part.pins.remove(&pin.1);
                }
            }
            Edit::SetInVariant(name, i, which, to) => {
                let key = self.parts[i % parts].key;
                let field = [FIELD_VALUE, FIELD_FOOTPRINT, "MPN"][which % 3];
                let variant = self.variants.entry(format!("V{name}")).or_default();
                let fields = variant.entry(key).or_default();
                fields.insert(field.into(), format!("{to}k"));
            }
            Edit::ResetInVariant(name, i) => {
                let key = self.parts[i % parts].key;
                if let Some(variant) = self.variants.get_mut(&format!("V{name}")) {
                    variant.remove(&key);
                }
            }
            Edit::AddVariant(name) => {
                self.variants.entry(format!("V{name}")).or_default();
            }
            Edit::RemoveVariant(name) => {
                self.variants.remove(&format!("V{name}"));
            }
            Edit::DropAllIds(leave_empty) => {
                self.ids_dropped = true;
                for i in 0..parts {
                    let n = self.fresh();
                    self.parts[i].ids = if *leave_empty {
                        BTreeSet::new()
                    } else {
                        [format!("id{n}")].into()
                    };
                }
            }
        }
    }

    fn circuit(&self) -> Circuit {
        let names: BTreeMap<usize, &str> = self
            .parts
            .iter()
            .map(|p| (p.key, p.designator.as_str()))
            .collect();
        let parts = self
            .parts
            .iter()
            .map(|p| Part {
                designator: p.designator.clone(),
                ids: p.ids.clone(),
                fields: p.fields.clone(),
                pins: p.pins.clone(),
            })
            .collect();
        let nets = self
            .nets
            .iter()
            .map(|n| Net {
                name: n.name.clone(),
                auto_named: n.auto_named,
                pins: n
                    .pins
                    .iter()
                    .map(|(key, number)| Pin::new(names[key], number))
                    .collect(),
            })
            .collect();
        let variants = self.variants.iter().map(|(name, changes)| {
            // Changes to a part that was deleted are left behind in `variants`.
            let of_parts = changes
                .iter()
                .filter_map(|(key, fields)| Some((names.get(key)?.to_string(), fields.clone())));
            (name.clone(), of_parts.collect())
        });
        Circuit::new(parts, nets)
            .and_then(|c| c.with_variants(variants.collect()))
            .expect("edits keep the design valid")
    }

    /// Which nets each pin is on, as bits, with the pin's own name in this
    /// revision. Parts are known by `key`, or by designator if ids are no use.
    fn connections(&self, by_designator: bool) -> BTreeMap<(String, String), (Pin, u128)> {
        assert!(self.nets.len() <= 128);
        let mut map = BTreeMap::new();
        for part in &self.parts {
            for number in part.pins.keys() {
                let on = (self.nets.iter().enumerate())
                    .filter(|(_, n)| n.pins.contains(&(part.key, number.clone())))
                    .fold(0u128, |bits, (i, _)| bits | 1 << i);
                let who = if by_designator {
                    part.designator.clone()
                } else {
                    part.key.to_string()
                };
                let pin = Pin::new(&part.designator, number);
                map.insert((who, number.clone()), (pin, on));
            }
        }
        map
    }
}

fn design() -> impl Strategy<Value = Design> {
    let part = (
        vec(any::<prop::sample::Index>(), 1..=8),
        0..4u8,
        any::<bool>(),
    );
    let variant = (0..4u8, any::<prop::sample::Index>(), 0..4u8);
    (vec(part, 1..=40), 0..=30usize, vec(variant, 0..6)).prop_map(|(raw, net_count, changed)| {
        let mut variants: BTreeMap<_, BTreeMap<_, BTreeMap<_, _>>> = BTreeMap::new();
        for (name, part, value) in changed {
            let variant = variants.entry(format!("V{name}")).or_default();
            let fields = variant.entry(part.index(raw.len())).or_default();
            fields.insert(FIELD_VALUE.to_string(), format!("{value}k"));
        }
        let mut nets: Vec<DesignNet> = (0..net_count)
            .map(|i| DesignNet {
                name: match i % 4 {
                    0 => format!("NET{i}"),
                    1 => format!("Net-(X{i})"),
                    _ => format!("/main/NET{i}"),
                },
                auto_named: i % 4 == 1,
                pins: BTreeSet::new(),
            })
            .collect();
        let mut parts = Vec::new();
        for (key, (pins, value, two_units)) in raw.into_iter().enumerate() {
            for (i, pick) in pins.iter().enumerate() {
                // One choice in the range leaves the pin unconnected.
                let n = pick.index(net_count + 1);
                if n < net_count {
                    nets[n].pins.insert((key, (i + 1).to_string()));
                }
            }
            let mut ids = BTreeSet::from([format!("a{key}")]);
            if two_units {
                ids.insert(format!("b{key}"));
            }
            parts.push(DesignPart {
                key,
                designator: format!("R{key}"),
                ids,
                fields: [(FIELD_VALUE.to_string(), format!("{value}k"))].into(),
                pins: (1..=pins.len())
                    .map(|p| (p.to_string(), format!("P{p}")))
                    .collect(),
            });
        }
        Design {
            parts,
            nets,
            variants,
            next: 1000,
            ids_dropped: false,
        }
    })
}

fn edit() -> impl Strategy<Value = Edit> {
    let n = || 0..1000usize;
    prop_oneof![
        4 => (n(), n()).prop_map(|(a, b)| Edit::MovePin(a, b)),
        1 => n().prop_map(Edit::Disconnect),
        2 => (n(), n()).prop_map(|(a, b)| Edit::AlsoConnect(a, b)),
        2 => (n(), n()).prop_map(|(a, b)| Edit::SwapPins(a, b)),
        2 => (n(), any::<u64>()).prop_map(|(a, b)| Edit::Split(a, b)),
        2 => (n(), n()).prop_map(|(a, b)| Edit::Merge(a, b)),
        2 => vec(n(), 0..4).prop_map(Edit::AddPart),
        2 => n().prop_map(Edit::DeletePart),
        2 => n().prop_map(Edit::ReplaceUnderNewNumber),
        1 => n().prop_map(Edit::ReplaceInPlace),
        2 => (n(), n()).prop_map(|(a, b)| Edit::DeleteAndReuseNumber(a, b)),
        2 => (n(), any::<bool>()).prop_map(|(a, b)| Edit::RenameNet(a, b)),
        1 => (n(), n()).prop_map(|(a, b)| Edit::SwapNetNames(a, b)),
        1 => any::<bool>().prop_map(Edit::RenameSheet),
        2 => n().prop_map(Edit::Renumber),
        1 => n().prop_map(Edit::ReannotateAll),
        2 => (n(), n(), 0..6u8).prop_map(|(a, b, c)| Edit::ChangeField(a, b, c)),
        1 => n().prop_map(Edit::ChangePinName),
        1 => n().prop_map(Edit::DropPinNumber),
        1 => any::<bool>().prop_map(Edit::DropAllIds),
        2 => (0..4u8, n(), n(), 0..4u8).prop_map(|(a, b, c, d)| Edit::SetInVariant(a, b, c, d)),
        1 => (0..4u8, n()).prop_map(|(a, b)| Edit::ResetInVariant(a, b)),
        1 => (0..4u8).prop_map(Edit::AddVariant),
        1 => (0..4u8).prop_map(Edit::RemoveVariant),
    ]
}

fn edited() -> impl Strategy<Value = (Design, Design)> {
    (design(), vec(edit(), 0..=10)).prop_map(|(old, edits)| {
        let mut new = old.clone();
        for edit in &edits {
            new.apply(edit);
        }
        (old, new)
    })
}

/// Whether any net change mentions the pin, under its old or new name.
fn is_listed(c: &Comparison, old: &Pin, new: &Pin) -> bool {
    c.nets
        .changes
        .iter()
        .flat_map(|n| n.lost.iter().chain(&n.gained))
        .any(|p| p == new || p == old)
}

proptest! {
    #[test]
    fn every_edit_rebuilds((old, new) in edited()) {
        let got = compare(&old.circuit(), &new.circuit());
        prop_assert!(got.is_ok(), "{}", got.unwrap_err());
        // Undoing the edits has to work too.
        let back = compare(&new.circuit(), &old.circuit());
        prop_assert!(back.is_ok(), "{}", back.unwrap_err());
    }

    /// Any two pins that were connected and now are not, or the other way
    /// round, leave a net change that names at least one of them.
    #[test]
    fn connection_changes_are_listed((old, new) in edited()) {
        let c = compare(&old.circuit(), &new.circuit()).unwrap();
        prop_assert!(!new.ids_dropped || c.by_designator_only);
        let before = old.connections(c.by_designator_only);
        let after = new.connections(c.by_designator_only);
        let pins: Vec<_> = before
            .iter()
            .filter_map(|(who, (old_pin, old_on))| {
                let (new_pin, new_on) = after.get(who)?;
                Some((old_pin, new_pin, *old_on, *new_on, is_listed(&c, old_pin, new_pin)))
            })
            .collect();
        for (i, a) in pins.iter().enumerate() {
            for b in &pins[i + 1..] {
                let was = a.2 & b.2 != 0;
                let is = a.3 & b.3 != 0;
                if was != is {
                    prop_assert!(!c.nets.changes.is_empty());
                    prop_assert!(
                        a.4 || b.4,
                        "{} and {} changed from {was} to {is} and neither is listed",
                        a.1, b.1
                    );
                }
            }
        }
    }

    #[test]
    fn no_edit_is_no_change(design in design()) {
        let c = compare(&design.circuit(), &design.circuit()).unwrap();
        prop_assert!(c.parts.is_empty());
        prop_assert!(c.nets.changes.is_empty());
        prop_assert!(c.nets.sheet_renames.is_empty());
        prop_assert!(c.variants.is_empty());
        prop_assert!(!c.by_designator_only);
    }

    /// The check has to notice a list with anything missing: a whole entry, or
    /// one pin of an entry.
    #[test]
    fn removing_any_entry_fails((old, new) in edited()) {
        let (old, new) = (old.circuit(), new.circuit());
        let full = compare(&old, &new).unwrap();
        for i in 0..full.parts.len() {
            if matches!(full.parts[i], PartChange::Replaced { .. }) {
                continue;
            }
            let mut c = full.clone();
            let gone = c.parts.remove(i);
            prop_assert!(check_for_tests(&old, &new, &c).is_err(), "without {gone:?}");
        }
        for i in 0..full.variants.len() {
            let mut c = full.clone();
            let gone = c.variants.remove(i);
            prop_assert!(check_for_tests(&old, &new, &c).is_err(), "without {gone:?}");
        }
        for i in 0..full.nets.changes.len() {
            let mut c = full.clone();
            let gone = c.nets.changes.remove(i);
            prop_assert!(check_for_tests(&old, &new, &c).is_err(), "without {gone:?}");
            for p in 0..gone.lost.len() {
                let mut c = full.clone();
                let pin = c.nets.changes[i].lost.remove(p);
                prop_assert!(check_for_tests(&old, &new, &c).is_err(), "without lost {pin}");
            }
            for p in 0..gone.gained.len() {
                let mut c = full.clone();
                let pin = c.nets.changes[i].gained.remove(p);
                prop_assert!(check_for_tests(&old, &new, &c).is_err(), "without gained {pin}");
            }
        }
    }

    /// The text form shows every pin that moved, and "no changes" is only said
    /// when nothing but made-up net names differs.
    #[test]
    fn the_report_leaves_nothing_out((old, new) in edited()) {
        let (old, new) = (old.circuit(), new.circuit());
        let c = compare(&old, &new).unwrap();
        let side = |c: &Circuit| SideInfo {
            label: String::new(),
            parts: c.parts().len(),
            nets: c.nets().len(),
            variants: c.variants().len(),
            warnings: vec![],
            boards: vec![],
        };
        let report = CircuitReport::new(c.clone(), side(&old), side(&new), "test".into());
        let text = report.summary();
        for change in &c.nets.changes {
            let name = change.new.as_ref().or(change.old.as_ref()).unwrap();
            if matches!(change.kind, NetKind::Renamed | NetKind::AutoRenamed) {
                continue;
            }
            let row = text.lines().find(|l| l.split_whitespace().take(2).eq(["!", name]));
            prop_assert!(row.is_some(), "{name} is not in\n{text}");
        }
        let words: Vec<&str> = text.split([',', '\n']).map(str::trim).collect();
        for (verb, pins) in [
            ("lost", c.nets.changes.iter().flat_map(|n| &n.lost).collect::<Vec<_>>()),
            ("gained", c.nets.changes.iter().flat_map(|n| &n.gained).collect()),
        ] {
            let shown = words.iter().filter(|w| w.contains(&format!("{verb} "))).count();
            prop_assert_eq!(shown, pins.len(), "{} in\n{}", verb, text);
        }

        if !report.any_changes() {
            prop_assert!(text.starts_with("No changes."));
            let parts = |c: &Circuit| -> Vec<_> {
                c.parts().values().map(|p| (p.designator.clone(), p.fields.clone(), p.pins.clone())).collect()
            };
            let nets = |c: &Circuit| -> BTreeSet<_> {
                c.nets().values().map(|n| ((!n.auto_named).then(|| n.name.clone()), n.pins.clone())).collect()
            };
            prop_assert_eq!(parts(&old), parts(&new));
            prop_assert_eq!(nets(&old), nets(&new));
            prop_assert_eq!(old.variants(), new.variants());
        }
    }

    /// Every row marks something in each revision or says why not, and what it marks is
    /// there: the pin is on that net and the part exists, under that side's own names.
    #[test]
    fn every_row_marks_what_is_there((old, new) in edited()) {
        let (old, new) = (old.circuit(), new.circuit());
        let c = compare(&old, &new).unwrap();
        let side = || SideInfo {
            label: String::new(),
            parts: 0,
            nets: 0,
            variants: 0,
            warnings: vec![],
            boards: vec![],
        };
        let report = CircuitReport::new(c, side(), side(), "test".into());
        let (mut lost, mut gained) = (BTreeSet::new(), BTreeSet::new());
        for section in report.sections() {
            for row in &section.rows {
                let detail = row.detail;
                prop_assert!(detail.is_some(), "{:?} has no detail", row);
                let marks = report.marks(detail.unwrap());
                for (marks, circuit, own) in [
                    (&marks.old, &old, Sign::Lost),
                    (&marks.new, &new, Sign::Gained),
                ] {
                    let SideMarks { pins, parts, nets, note, .. } = marks;
                    prop_assert_eq!(marks.is_empty(), note.is_some(), "{:?} of {:?}", marks, row);
                    for mark in pins {
                        prop_assert_eq!(mark.sign, own);
                        let on = circuit.nets().get(&mark.net);
                        prop_assert!(
                            on.is_some_and(|net| net.pins.contains(&mark.pin)),
                            "{:?} of {:?}", mark, row
                        );
                        let seen = if own == Sign::Lost { &mut lost } else { &mut gained };
                        let once = seen.insert((mark.pin.clone(), mark.net.clone()));
                        prop_assert!(once, "{:?} twice", mark);
                    }
                    for net in nets {
                        prop_assert!(circuit.nets().contains_key(net), "{} of {:?}", net, row);
                    }
                    for (part, _) in parts {
                        prop_assert!(circuit.parts().contains_key(part), "{} of {:?}", part, row);
                    }
                }
            }
        }
        // And nothing that the list calls lost or gained is left without a mark.
        let changes = &report.nets.changes;
        prop_assert_eq!(lost.len(), changes.iter().map(|c| c.lost.len()).sum::<usize>());
        prop_assert_eq!(gained.len(), changes.iter().map(|c| c.gained.len()).sum::<usize>());
    }
}
