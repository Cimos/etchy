//! Where the pins of a circuit are on a drawn sheet, and whether that can be trusted.
//!
//! The nets come from the design tool. The places come from etchy's own reading of the
//! file. A place that is wrong by one turn of a symbol looks right on screen, so nothing
//! is marked until the wires drawn on the sheet agree with the nets. This never changes
//! what is listed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{Circuit, Pin};

/// Across and down, in the design tool's smallest unit.
pub type Point = (i64, i64);

/// One use of a sheet, with everything that connects pins on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    /// The identity the design tool stores for this use.
    pub id: String,
    pub name: String,
    /// What the tool writes before the name of a local label in the name of its net,
    /// such as `/Keys/`.
    pub prefix: String,
    /// Width and height in mm, if the file says.
    pub page: Option<(f64, f64)>,
    pub units_per_mm: f64,
    /// Whether a wire or a pin that ends on the middle of a wire is joined to it without
    /// a junction.
    pub ends_join_lines: bool,
    pub symbols: Vec<PlacedSymbol>,
    pub wires: Vec<Vec<Point>>,
    pub junctions: Vec<Point>,
    pub names: Vec<PlacedName>,
    pub sub_sheets: Vec<PlacedSheet>,
}

/// One symbol of a part, with the box around it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedSymbol {
    pub part: String,
    pub min: Point,
    pub max: Point,
    pub pins: Vec<PlacedPin>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedPin {
    pub number: String,
    /// Where a wire connects to it.
    pub at: Point,
    pub hidden: bool,
    /// It is on its net by the name of the pin, with nothing drawn to it.
    pub joins_by_name: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedName {
    pub text: String,
    pub at: Point,
    pub kind: NameKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NameKind {
    /// Joins what has the same label on this sheet.
    Local,
    /// Joins the whole design, as a power symbol does.
    Global,
    /// Leads to another sheet.
    Port,
}

/// The symbol of a sheet below this one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedSheet {
    pub id: String,
    pub name: String,
    pub min: Point,
    pub max: Point,
}

/// Where a pin may be marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The wires there lead to the pin's own net.
    Proven {
        at: Point,
        hidden: bool,
    },
    /// The symbol is on this sheet, in [`Sheet::symbols`], but nothing shows which of its
    /// places is this pin.
    Unproven {
        symbol: usize,
    },
    Absent,
}

/// More work than any real sheet takes.
const MAX_STEPS: usize = 50_000_000;

/// A sheet whose wires agree with the nets of its circuit.
#[derive(Clone, Debug)]
pub struct Traced {
    /// The places of each pin, by part and number.
    pins: BTreeMap<Pin, Vec<Seen>>,
    /// The nets that each wire can be.
    wires: Vec<Nets>,
}

type Nets = BTreeSet<String>;

/// One place of one pin.
#[derive(Clone, Debug)]
struct Seen {
    symbol: usize,
    at: Point,
    hidden: bool,
    /// The nets that something other than this pin shows it to be on.
    proof: Nets,
}

/// Follows the wires of a sheet. An error says why nothing on it may be marked.
pub fn trace(sheet: &Sheet, circuit: &Circuit) -> Result<Traced, String> {
    let nets = nets_by_pin(circuit);
    let mut groups = Groups::default();
    let lines = Lines::new(&sheet.wires);
    let mut steps = 0;
    let mut on = |at: Point| {
        let found = lines.through(at, &mut steps);
        if steps > MAX_STEPS {
            return Err("the sheet has more wires on one line than etchy follows".to_string());
        }
        Ok(found)
    };

    for wire in &sheet.wires {
        for ends in wire.windows(2) {
            groups.join(ends[0], ends[1]);
        }
    }
    let first = |wire: usize| sheet.wires[wire][0];
    let names = sheet.names.iter().map(|name| name.at);
    let mut joining: BTreeSet<Point> = sheet.junctions.iter().copied().chain(names).collect();
    if sheet.ends_join_lines {
        let ends = sheet.wires.iter();
        joining.extend(ends.flat_map(|wire| wire.first().into_iter().chain(wire.last())));
    }
    for at in joining {
        for wire in on(at)? {
            groups.join(at, first(wire));
        }
    }
    let mut named: HashMap<(NameKind, &str), Point> = HashMap::new();
    for name in &sheet.names {
        let same = *named.entry((name.kind, &name.text)).or_insert(name.at);
        groups.join(name.at, same);
    }

    // Parts that the tool left out of the circuit are drawn too, and mean nothing here.
    let symbols = sheet.symbols.iter().enumerate();
    let known = symbols.filter(|(_, symbol)| circuit.parts().contains_key(&symbol.part));
    let mut placed = Vec::new();
    for (symbol, s) in known {
        for pin in s.pins.iter().filter(|pin| !pin.joins_by_name) {
            let mut touches = false;
            for wire in on(pin.at)? {
                touches = true;
                if sheet.ends_join_lines {
                    groups.join(pin.at, first(wire));
                }
            }
            placed.push((symbol, Pin::new(&s.part, &pin.number), pin, touches));
        }
    }
    // Where something ends. A pin on the middle of a wire could be a step away from its
    // right place and look the same, so that is no proof.
    let ends = sheet.wires.iter().flatten().chain(&sheet.junctions);
    let mut ends: BTreeSet<Point> = ends.copied().collect();
    ends.extend(sheet.names.iter().map(|name| name.at));
    let mut pins_at: HashMap<Point, BTreeSet<&Pin>> = HashMap::new();
    for (_, name, pin, _) in &placed {
        pins_at.entry(pin.at).or_default().insert(name);
    }

    // What is joined on the sheet.
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (n, (_, _, pin, _)) in placed.iter().enumerate() {
        members.entry(groups.of(pin.at)).or_default().push(n);
    }
    let mut group_names: HashMap<usize, BTreeSet<(NameKind, &str)>> = HashMap::new();
    for name in &sheet.names {
        let list = group_names.entry(groups.of(name.at)).or_default();
        list.insert((name.kind, name.text.as_str()));
    }
    let none = Nets::new();
    let nets_of = |pin: &Pin| nets.get(pin).unwrap_or(&none);

    let mut shared: HashMap<usize, Nets> = HashMap::new();
    for (group, pins) in &members {
        let first = &placed[pins[0]].1;
        let mut all = nets_of(first).clone();
        for n in &pins[1..] {
            let pin = &placed[*n].1;
            let own = nets_of(pin);
            let left: Nets = all.intersection(own).cloned().collect();
            if left.is_empty() && !(all.is_empty() && own.is_empty()) {
                return Err(format!(
                    "{first} and {pin} meet on the sheet but are not on one net in the list"
                ));
            }
            all = left;
        }
        shared.insert(*group, all);
    }

    let mut pins: BTreeMap<Pin, Vec<Seen>> = BTreeMap::new();
    for (symbol, pin, at, touches) in &placed {
        let group = groups.of(at.at);
        let own = nets_of(pin);
        let others = members[&group].iter().any(|n| placed[*n].1 != *pin);
        let names = group_names.get(&group);
        let connects = ends.contains(&at.at) || pins_at[&at.at].len() > 1;
        let has_others = |net: &String| circuit.nets()[net].pins.len() > 1;
        if !connects && !touches && !at.hidden && !own.is_empty() && own.iter().all(has_others) {
            return Err(format!(
                "{pin} is on a net with other pins but touches nothing where etchy has it"
            ));
        }
        let fits = |net: &&String| {
            let named = |(kind, text): &(NameKind, &str)| fits(sheet, *kind, text, net);
            others || names.is_some_and(|names| names.iter().any(named))
        };
        let proof = if connects {
            shared[&group].iter().filter(fits).cloned().collect()
        } else {
            Nets::new()
        };
        pins.entry(pin.clone()).or_default().push(Seen {
            symbol: *symbol,
            at: at.at,
            hidden: at.hidden,
            proof,
        });
    }

    // Nothing leads to a pin that joins by its name. Its place is right if the places of
    // the pins beside it are.
    for (symbol, s) in sheet.symbols.iter().enumerate() {
        let beside: Vec<Pin> = (s.pins.iter())
            .filter(|pin| !pin.joins_by_name)
            .map(|pin| Pin::new(&s.part, &pin.number))
            .collect();
        let right = !beside.is_empty()
            && beside.iter().all(|pin| {
                let seen = pins.get(pin).into_iter().flatten();
                let mut here = seen.filter(|seen| seen.symbol == symbol);
                here.any(|seen| !seen.proof.is_empty())
            });
        for pin in s.pins.iter().filter(|pin| pin.joins_by_name) {
            let name = Pin::new(&s.part, &pin.number);
            let proof = if right {
                nets_of(&name).clone()
            } else {
                Nets::new()
            };
            pins.entry(name).or_default().push(Seen {
                symbol,
                at: pin.at,
                hidden: true,
                proof,
            });
        }
    }

    let wires = sheet.wires.iter().map(|wire| {
        let Some(at) = wire.first() else {
            return Nets::new();
        };
        let group = groups.of(*at);
        if let Some(nets) = shared.get(&group) {
            return nets.clone();
        }
        // Only names say what this wire is.
        let names = group_names.get(&group).into_iter().flatten();
        names
            .filter_map(|(kind, text)| match kind {
                NameKind::Global => Some(text.to_string()),
                NameKind::Local => Some(format!("{}{text}", sheet.prefix)),
                NameKind::Port => None,
            })
            .filter(|net| circuit.nets().contains_key(net))
            .collect()
    });
    let wires = wires.collect();
    Ok(Traced { pins, wires })
}

impl Traced {
    /// Where `pin` is, as a pin of `net`.
    pub fn place(&self, pin: &Pin, net: &str) -> Place {
        let Some(seen) = self.pins.get(pin) else {
            return Place::Absent;
        };
        let mut proven = seen.iter().filter(|seen| seen.proof.contains(net));
        match (proven.next(), proven.next()) {
            (Some(only), None) => Place::Proven {
                at: only.at,
                hidden: only.hidden,
            },
            _ => Place::Unproven {
                symbol: seen[0].symbol,
            },
        }
    }

    /// The wires of a net, as places in [`Sheet::wires`].
    pub fn wires(&self, net: &str) -> Vec<usize> {
        let wires = self.wires.iter().enumerate();
        // Pins on several nets leave open which one a wire is.
        let only = wires.filter(|(_, nets)| nets.len() == 1 && nets.contains(net));
        only.map(|(n, _)| n).collect()
    }
}

/// Whether something with this name can be on the net.
fn fits(sheet: &Sheet, kind: NameKind, text: &str, net: &str) -> bool {
    match kind {
        NameKind::Global => net == text,
        NameKind::Local => net.strip_prefix(sheet.prefix.as_str()) == Some(text),
        // The net has the name that it has on one of the two sheets.
        NameKind::Port => net.rsplit('/').next() == Some(text),
    }
}

fn nets_by_pin(circuit: &Circuit) -> BTreeMap<Pin, Nets> {
    let mut out: BTreeMap<Pin, Nets> = BTreeMap::new();
    for net in circuit.nets().values() {
        for pin in &net.pins {
            out.entry(pin.clone()).or_default().insert(net.name.clone());
        }
    }
    out
}

/// The pieces of all wires, to find those that go through a point.
struct Lines {
    /// By height, sorted by where they start, with the furthest end so far.
    level: HashMap<i64, Vec<Piece>>,
    upright: HashMap<i64, Vec<Piece>>,
    slanted: Vec<(Point, Point, usize)>,
}

struct Piece {
    from: i64,
    to: i64,
    /// The furthest end of this piece and all before it.
    reach: i64,
    wire: usize,
}

impl Lines {
    fn new(wires: &[Vec<Point>]) -> Self {
        let mut lines = Self {
            level: HashMap::new(),
            upright: HashMap::new(),
            slanted: Vec::new(),
        };
        for (n, wire) in wires.iter().enumerate() {
            for ends in wire.windows(2) {
                let (a, b) = (ends[0], ends[1]);
                let (list, from, to) = if a.1 == b.1 {
                    (lines.level.entry(a.1), a.0, b.0)
                } else if a.0 == b.0 {
                    (lines.upright.entry(a.0), a.1, b.1)
                } else {
                    lines.slanted.push((a, b, n));
                    continue;
                };
                list.or_default().push(Piece {
                    from: from.min(to),
                    to: from.max(to),
                    reach: 0,
                    wire: n,
                });
            }
        }
        for list in lines.level.values_mut().chain(lines.upright.values_mut()) {
            list.sort_by_key(|piece| piece.from);
            let mut reach = i64::MIN;
            for piece in list {
                reach = reach.max(piece.to);
                piece.reach = reach;
            }
        }
        lines
    }

    /// The wires through a point, their ends included.
    fn through(&self, at: Point, steps: &mut usize) -> Vec<usize> {
        let level = self.level.get(&at.1).map(|list| (at.0, list));
        let upright = self.upright.get(&at.0).map(|list| (at.1, list));
        let mut out = Vec::new();
        for (along, list) in level.into_iter().chain(upright) {
            let started = list.partition_point(|piece| piece.from <= along);
            for piece in list[..started].iter().rev() {
                *steps += 1;
                if piece.reach < along {
                    break;
                }
                if piece.to >= along {
                    out.push(piece.wire);
                }
            }
        }
        *steps += self.slanted.len();
        out.extend(self.slanted.iter().filter_map(|(a, b, wire)| {
            let within = |a: i64, b: i64, p: i64| (a.min(b)..=a.max(b)).contains(&p);
            let far = |a: i64, b: i64| i128::from(b) - i128::from(a);
            let cross = far(a.0, b.0) * far(a.1, at.1) - far(a.1, b.1) * far(a.0, at.0);
            (cross == 0 && within(a.0, b.0, at.0) && within(a.1, b.1, at.1)).then_some(*wire)
        }));
        out
    }
}

/// Which points are joined.
#[derive(Default)]
struct Groups {
    numbers: HashMap<Point, usize>,
    above: Vec<usize>,
}

impl Groups {
    fn of(&mut self, at: Point) -> usize {
        let next = self.above.len();
        let mut group = *self.numbers.entry(at).or_insert(next);
        if group == next {
            self.above.push(next);
        }
        while self.above[group] != group {
            self.above[group] = self.above[self.above[group]];
            group = self.above[group];
        }
        group
    }

    fn join(&mut self, a: Point, b: Point) {
        let (a, b) = (self.of(a), self.of(b));
        self.above[a] = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part, pins};
    use proptest::prelude::*;

    fn symbol(part: &str, places: &[Point]) -> PlacedSymbol {
        let pins = places.iter().enumerate().map(|(n, at)| PlacedPin {
            number: (n + 1).to_string(),
            at: *at,
            ..PlacedPin::default()
        });
        PlacedSymbol {
            part: part.into(),
            pins: pins.collect(),
            ..PlacedSymbol::default()
        }
    }

    fn name(kind: NameKind, text: &str, at: Point) -> PlacedName {
        PlacedName {
            text: text.into(),
            at,
            kind,
        }
    }

    /// Two-pin parts at the places given, and nets as in [`circuit`].
    fn design(places: &[(&str, Point, Point)], nets: &[(&str, &str)]) -> (Sheet, Circuit) {
        let parts = places.iter().map(|(name, ..)| part(name, name, "", 2));
        let sheet = Sheet {
            prefix: "/".into(),
            symbols: places
                .iter()
                .map(|(p, a, b)| symbol(p, &[*a, *b]))
                .collect(),
            ..Sheet::default()
        };
        (sheet, circuit(parts.collect(), nets))
    }

    fn place(sheet: &Sheet, circuit: &Circuit, pin: &str, net: &str) -> Place {
        trace(sheet, circuit).unwrap().place(&pins(pin)[0], net)
    }

    fn at(at: Point) -> Place {
        Place::Proven { at, hidden: false }
    }

    const R1: (&str, Point, Point) = ("R1", (0, 0), (0, 10));
    const R2: (&str, Point, Point) = ("R2", (50, 0), (50, 10));

    #[test]
    fn a_wire_proves_both_its_ends() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1")]);
        sheet.wires = vec![vec![(0, 0), (20, 0)], vec![(20, 0), (50, 0)]];
        assert_eq!(place(&sheet, &c, "R1.1", "A"), at((0, 0)));
        assert_eq!(place(&sheet, &c, "R2.1", "A"), at((50, 0)));
        assert_eq!(
            place(&sheet, &c, "R1.2", "A"),
            Place::Unproven { symbol: 0 }
        );
        assert_eq!(place(&sheet, &c, "R9.1", "A"), Place::Absent);
        assert_eq!(trace(&sheet, &c).unwrap().wires("A"), [0, 1]);
    }

    #[test]
    fn a_wire_in_a_t_joins_where_the_tool_says_so() {
        let r3 = ("R3", (20, 30), (20, 40));
        let nets = [("A", "R1.1 R2.1 R3.1")];
        let (mut sheet, c) = design(&[R1, R2, r3], &nets);
        sheet.wires = vec![vec![(0, 0), (50, 0)], vec![(20, 30), (20, 0)]];
        let alone = Place::Unproven { symbol: 2 };
        assert_eq!(place(&sheet, &c, "R3.1", "A"), alone);
        sheet.ends_join_lines = true;
        assert_eq!(place(&sheet, &c, "R3.1", "A"), at((20, 30)));
        sheet.ends_join_lines = false;
        sheet.junctions = vec![(20, 0)];
        assert_eq!(place(&sheet, &c, "R3.1", "A"), at((20, 30)));
    }

    #[test]
    fn crossing_wires_do_not_join_without_a_junction() {
        let (r3, r4) = (("R3", (20, -30), (0, -90)), ("R4", (20, 30), (0, 90)));
        let nets = [("A", "R1.1 R2.1"), ("B", "R3.1 R4.1")];
        let (mut sheet, c) = design(&[R1, R2, r3, r4], &nets);
        sheet.ends_join_lines = true;
        sheet.wires = vec![vec![(0, 0), (50, 0)], vec![(20, -30), (20, 30)]];
        assert_eq!(place(&sheet, &c, "R3.1", "B"), at((20, -30)));
        assert_eq!(trace(&sheet, &c).unwrap().wires("B"), [1]);
        sheet.junctions = vec![(20, 0)];
        assert!(trace(&sheet, &c).is_err());
    }

    #[test]
    fn slanted_wires_are_followed() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.2")]);
        sheet.wires = vec![vec![(0, 0), (40, 8)], vec![(20, 4), (50, 10)]];
        sheet.junctions = vec![(20, 4)];
        assert_eq!(place(&sheet, &c, "R1.1", "A"), at((0, 0)));
    }

    #[test]
    fn every_wire_through_a_point_is_found() {
        let wires = [
            vec![(0, 0), (100, 0)],
            vec![(10, 0), (20, 0)],
            vec![(30, 0), (40, 0)],
            vec![(50, -50), (50, 50)],
            vec![(0, 50), (100, -50)],
        ];
        let lines = Lines::new(&wires);
        let through = |at| {
            let mut found = lines.through(at, &mut 0);
            found.sort_unstable();
            found
        };
        // A long wire is found behind shorter ones that start later.
        assert_eq!(through((45, 0)), [0]);
        assert_eq!(through((50, 0)), [0, 3, 4]);
        assert_eq!(through((20, 0)), [0, 1]);
        assert_eq!(through((25, 25)), [4]);
        assert_eq!(through((25, 24)), [0; 0]);
        assert_eq!(through((101, 0)), [0; 0]);
    }

    #[test]
    fn same_labels_join() {
        let (mut sheet, c) = design(&[R1, R2], &[("/A", "R1.1 R2.1")]);
        sheet.wires = vec![vec![(0, 0), (9, 0)], vec![(50, 0), (41, 0)]];
        sheet.names = vec![
            name(NameKind::Local, "A", (5, 0)),
            name(NameKind::Local, "A", (41, 0)),
        ];
        assert_eq!(place(&sheet, &c, "R1.1", "/A"), at((0, 0)));
        // A power symbol of the same name is another net.
        sheet.names[1].kind = NameKind::Global;
        assert_eq!(
            place(&sheet, &c, "R2.1", "/A"),
            Place::Unproven { symbol: 1 }
        );
    }

    #[test]
    fn a_turned_symbol_is_not_proven() {
        // Each pin has a label to itself, so no two pins are joined wrongly.
        let (mut sheet, c) = design(&[R1], &[("/A", "R1.1"), ("/B", "R1.2")]);
        sheet.names = vec![
            name(NameKind::Local, "A", (0, 0)),
            name(NameKind::Local, "B", (0, 10)),
        ];
        assert_eq!(place(&sheet, &c, "R1.1", "/A"), at((0, 0)));
        assert_eq!(place(&sheet, &c, "R1.2", "/B"), at((0, 10)));
        sheet.symbols[0] = symbol("R1", &[(0, 10), (0, 0)]);
        assert_eq!(
            place(&sheet, &c, "R1.1", "/A"),
            Place::Unproven { symbol: 0 }
        );
        assert_eq!(
            place(&sheet, &c, "R1.2", "/B"),
            Place::Unproven { symbol: 0 }
        );
    }

    #[test]
    fn pins_of_two_nets_stop_the_sheet() {
        let nets = [("A", "R1.1 R2.2"), ("B", "R1.2 R2.1")];
        let (mut sheet, c) = design(&[R1, R2], &nets);
        sheet.wires = vec![vec![(0, 0), (50, 0)], vec![(0, 10), (50, 10)]];
        let why = trace(&sheet, &c).unwrap_err();
        assert!(why.contains("R1.1 and R2.1 meet") || why.contains("R1.2 and R2.2 meet"));
        // One of the two on no net at all is as wrong.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1 R1.2")]);
        assert!(trace(&sheet, &c).is_err());
    }

    #[test]
    fn a_floating_pin_stops_the_sheet() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1")]);
        sheet.wires = vec![vec![(1, 0), (50, 0)]];
        let why = trace(&sheet, &c).unwrap_err();
        assert!(why.starts_with("R1.1 "), "{why}");
    }

    #[test]
    fn a_pin_on_the_middle_of_a_wire_is_not_proven() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1")]);
        sheet.wires = vec![vec![(-9, 0), (50, 0)]];
        assert_eq!(
            place(&sheet, &c, "R1.1", "A"),
            Place::Unproven { symbol: 0 }
        );
        // Nor where the tool joins it: one step along the wire would look the same.
        sheet.ends_join_lines = true;
        assert_eq!(
            place(&sheet, &c, "R1.1", "A"),
            Place::Unproven { symbol: 0 }
        );
    }

    #[test]
    fn a_hidden_power_pin_does_not_float() {
        let nets = [("A", "R1.1 R2.1"), ("VCC", "R1.2 R2.2")];
        let (mut sheet, c) = design(&[R1, R2], &nets);
        sheet.wires = vec![vec![(0, 0), (50, 0)]];
        for symbol in &mut sheet.symbols {
            symbol.pins[1].hidden = true;
            symbol.pins[1].joins_by_name = true;
        }
        let hidden = Place::Proven {
            at: (0, 10),
            hidden: true,
        };
        assert_eq!(place(&sheet, &c, "R1.2", "VCC"), hidden);
        // Without proof for the pin beside it there is none for this one.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1"), ("VCC", "R1.2 R2.2")]);
        sheet.wires.clear();
        assert_eq!(
            place(&sheet, &c, "R1.2", "VCC"),
            Place::Unproven { symbol: 0 }
        );
    }

    #[test]
    fn one_number_in_two_places_needs_one_proof() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1"), ("B", "R1.1 R2.2")]);
        sheet.symbols[0].pins[1].number = "1".into();
        sheet.wires = vec![vec![(0, 0), (50, 0)], vec![(0, 10), (50, 10)]];
        assert_eq!(place(&sheet, &c, "R1.1", "A"), at((0, 0)));
        assert_eq!(place(&sheet, &c, "R1.1", "B"), at((0, 10)));
        // Both places on one net: either could be the one that changed.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1 R2.1 R2.2")]);
        assert_eq!(
            place(&sheet, &c, "R1.1", "A"),
            Place::Unproven { symbol: 0 }
        );
    }

    #[test]
    fn names_fit_only_their_own_net() {
        let sheet = Sheet {
            prefix: "/Keys/".into(),
            ..Sheet::default()
        };
        let fits = |kind, text, net| super::fits(&sheet, kind, text, net);
        assert!(fits(NameKind::Local, "Row0", "/Keys/Row0"));
        assert!(!fits(NameKind::Local, "Row0", "/Keys/Row01"));
        assert!(!fits(NameKind::Local, "Row0", "/Other/Row0"));
        assert!(!fits(NameKind::Local, "Row0", "Row0"));
        assert!(fits(NameKind::Global, "+5V", "+5V"));
        assert!(!fits(NameKind::Global, "+5V", "/+5V"));
        assert!(fits(NameKind::Port, "SCL", "/Other/SCL"));
        assert!(!fits(NameKind::Port, "SCL", "/Other/MCL"));
    }

    #[test]
    fn a_lone_pin_on_no_net_is_fine() {
        let (sheet, c) = design(&[R1], &[("A", "R1.1")]);
        assert_eq!(
            place(&sheet, &c, "R1.1", "A"),
            Place::Unproven { symbol: 0 }
        );
    }

    #[test]
    fn a_part_the_tool_left_out_is_passed_over() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1")]);
        sheet.symbols.push(symbol("#FLG1", &[(0, 0)]));
        sheet.wires = vec![vec![(0, 0), (50, 0)]];
        assert_eq!(place(&sheet, &c, "R1.1", "A"), at((0, 0)));
    }

    #[test]
    fn a_large_sheet_is_quick() {
        // Every wire on one line, and each with a pin at both ends.
        let count = 20_000;
        let names: Vec<String> = (0..count).map(|n| format!("R{n}")).collect();
        let nets: Vec<(String, String)> = (names.iter())
            .map(|n| (format!("N{n}"), format!("{n}.1 {n}.2")))
            .collect();
        let nets: Vec<(&str, &str)> = nets.iter().map(|(a, b)| (&**a, &**b)).collect();
        let places = names.iter().zip(0..);
        let places: Vec<_> = places
            .map(|(name, n)| (name.as_str(), (n * 10, 0), (n * 10 + 5, 0)))
            .collect();
        let (mut sheet, c) = design(&places, &nets);
        sheet.wires = places.iter().map(|(_, a, b)| vec![*a, *b]).collect();
        let start = std::time::Instant::now();
        assert_eq!(place(&sheet, &c, "R7.1", "NR7"), at((70, 0)));
        assert!(start.elapsed().as_secs() < 2, "{:?}", start.elapsed());
    }

    proptest! {
        /// Parts in rows, each pin on a wire to a label. One symbol is then read turned,
        /// mirrored or moved. No pin of it may be proven in a wrong place.
        #[test]
        fn a_wrong_place_is_never_proven(
            nets in prop::collection::vec(0..6usize, 16),
            which in 0..8usize,
            how in 0..6usize,
        ) {
            let names: Vec<String> = (0..8).map(|n| format!("R{n}")).collect();
            let mut listed: BTreeMap<usize, Vec<String>> = BTreeMap::new();
            for (n, net) in nets.iter().enumerate() {
                listed.entry(*net).or_default().push(format!("R{}.{}", n / 2, n % 2 + 1));
            }
            let listed: Vec<(String, String)> = listed
                .into_iter()
                .map(|(net, pins)| (format!("/N{net}"), pins.join(" ")))
                .collect();
            let listed: Vec<(&str, &str)> = listed.iter().map(|(a, b)| (&**a, &**b)).collect();
            let places: Vec<(&str, Point, Point)> = (names.iter().zip(0..))
                .map(|(name, n)| (name.as_str(), (n * 40, 0), (n * 40 + 10, 0)))
                .collect();
            let (mut sheet, c) = design(&places, &listed);
            for (n, net) in nets.iter().enumerate() {
                let (_, a, b) = places[n / 2];
                let from = if n % 2 == 0 { a } else { b };
                let to = (from.0, 20);
                sheet.wires.push(vec![from, to]);
                sheet.names.push(name(NameKind::Local, &format!("N{net}"), to));
            }
            let right = [places[which].1, places[which].2];
            for (n, at) in right.iter().enumerate() {
                let pin = Pin::new(names[which].as_str(), (n + 1).to_string());
                let net = format!("/N{}", nets[which * 2 + n]);
                let place = trace(&sheet, &c).unwrap().place(&pin, &net);
                prop_assert_eq!(place, Place::Proven { at: *at, hidden: false });
            }

            let [a, b] = right;
            let wrong = match how {
                0 | 1 => [b, a],
                2 => [(a.0 + 5, -5), (a.0 + 5, 5)],
                3 => [(a.0 + 5, 5), (a.0 + 5, -5)],
                4 => [(a.0 + 10, a.1), (b.0 + 10, b.1)],
                _ => [(a.0, a.1 + 10), (b.0, b.1 + 10)],
            };
            sheet.symbols[which] = symbol(&names[which], &wrong);
            if let Ok(traced) = trace(&sheet, &c) {
                for n in 0..2 {
                    let pin = Pin::new(names[which].as_str(), (n + 1).to_string());
                    let net = format!("/N{}", nets[which * 2 + n]);
                    let same_net = nets[which * 2] == nets[which * 2 + 1];
                    if let Place::Proven { at, .. } = traced.place(&pin, &net) {
                        // Both pins on one net can't be told apart, and the ring is then
                        // on the net that the list names.
                        prop_assert!(same_net, "{pin} proven at {at:?}");
                    }
                }
            }
        }
    }
}
