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
    /// Whether labels of different kinds with one text are joined on this sheet.
    pub kinds_join: bool,
    pub symbols: Vec<PlacedSymbol>,
    pub wires: Vec<Vec<Point>>,
    pub junctions: Vec<Point>,
    pub names: Vec<PlacedName>,
    pub sub_sheets: Vec<PlacedSheet>,
    /// What the reader should know about the drawing.
    pub note: Option<String>,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedName {
    pub text: String,
    pub at: Point,
    pub kind: NameKind,
    /// For a [`NameKind::SheetPin`], the [`Sheet::id`] of the sheet below.
    pub leads_to: String,
    /// It is one line of a bus that leads to another sheet, where the net may be named.
    pub in_bus: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NameKind {
    /// Joins what has the same label on this sheet.
    #[default]
    Local,
    /// Joins the whole design, as a power symbol does.
    Global,
    /// Leads to the sheet above, and joins what has the same one on this sheet.
    Port,
    /// On the symbol of a sheet below, whose name it is. Here it joins only what touches it.
    SheetPin,
}

/// The symbol of a sheet below this one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedSheet {
    /// Its [`Sheet::id`].
    pub id: String,
    pub name: String,
    pub min: Point,
    pub max: Point,
}

/// Where a pin may be marked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Where wires lead to the pin's own net. A pin that belongs to every unit of a part is
    /// drawn with each of them.
    Proven(Vec<Spot>),
    /// The symbol is on this sheet, in [`Sheet::symbols`], but nothing shows which of its
    /// places is this pin.
    Unproven {
        symbol: usize,
    },
    Absent,
}

/// One place of a pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub at: Point,
    pub hidden: bool,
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
    /// What is joined on the sheet, and which of it each wire is in.
    joined: Vec<Joined>,
    wire_in: Vec<Option<usize>>,
    /// Pins that join by their name, with their symbol, place and nets.
    hidden: Vec<(usize, Pin, Point, Nets)>,
}

/// Everything on one sheet that is joined.
#[derive(Clone, Debug, Default)]
struct Joined {
    pins: BTreeSet<Pin>,
    /// The nets that all its pins are on.
    nets: Nets,
    /// The nets that have the name of something in it.
    named: Nets,
    /// The names by which the sheet above knows it.
    ports: BTreeSet<String>,
    /// The names that join it to every sheet. A net can have several of them.
    globals: BTreeSet<String>,
    /// The sheets below that it leads to, and the names they have for it.
    sheet_pins: BTreeSet<(String, String)>,
}

type Nets = BTreeSet<String>;

/// One place of one pin.
#[derive(Clone, Debug)]
struct Seen {
    symbol: usize,
    at: Point,
    hidden: bool,
    /// It should touch something here and does not.
    is_loose: bool,
    /// Its net has other pins.
    connected: bool,
    /// What it is joined to, in [`Traced::joined`], if something ends where it is.
    joined: Option<usize>,
    /// The nets that something other than this pin shows it to be on.
    proof: Nets,
}

/// Follows the wires of every sheet of a design, and from sheet to sheet. An error says why
/// nothing on that sheet may be marked.
pub fn trace(sheets: &[Sheet], circuit: &Circuit) -> Vec<Result<Traced, String>> {
    let nets = nets_by_pin(circuit);
    let mut all: Vec<_> = (sheets.iter())
        .map(|sheet| trace_one(sheet, circuit, &nets))
        .collect();
    refuse_loose(&mut all);
    follow_ports(sheets, &mut all);
    all
}

/// A pin on a net with others has to touch something. One that belongs to every unit, or that
/// a symbol has twice, is drawn in several places, and any of them will do.
fn refuse_loose(all: &mut [Result<Traced, String>]) {
    let traced = all.iter().flatten().flat_map(|t| &t.pins);
    let wired = traced.filter(|(_, seen)| seen.iter().any(|seen| !seen.is_loose));
    let wired: BTreeSet<Pin> = wired.map(|(pin, _)| pin.clone()).collect();
    for sheet in all {
        let Ok(traced) = sheet else { continue };
        let mut loose = traced
            .pins
            .iter()
            .filter(|(pin, seen)| seen.iter().any(|seen| seen.is_loose) && !wired.contains(pin));
        if let Some((pin, _)) = loose.next() {
            *sheet = Err(format!(
                "{pin} is on a net with other pins but touches nothing where etchy has it"
            ));
        }
    }
}

/// A pin that leaves its sheet alone, under another name than its net has, is proven by
/// what it leads to on the other sheet.
fn follow_ports(sheets: &[Sheet], all: &mut [Result<Traced, String>]) {
    let mut first = Vec::with_capacity(all.len());
    let mut count = 0;
    for traced in all.iter() {
        first.push(count);
        count += traced.as_ref().map_or(0, |t| t.joined.len());
    }
    let mut ports: HashMap<(&str, &str), usize> = HashMap::new();
    let mut links = Vec::new();
    let mut globals: HashMap<&str, usize> = HashMap::new();
    let mut same = Vec::new();
    for ((sheet, traced), first) in sheets.iter().zip(all.iter()).zip(&first) {
        for (n, joined) in traced.iter().flat_map(|t| t.joined.iter().enumerate()) {
            let here = joined.ports.iter().map(|text| (sheet.id.as_str(), &**text));
            ports.extend(here.map(|port| (port, first + n)));
            let below = joined.sheet_pins.iter();
            links.extend(below.map(|(id, text)| (first + n, (id.as_str(), &**text))));
            for name in &joined.globals {
                same.push((first + n, *globals.entry(name).or_insert(first + n)));
            }
        }
    }
    let mut above: Vec<usize> = (0..count).collect();
    let links = links.into_iter();
    let links = links.filter_map(|(here, port)| Some((here, *ports.get(&port)?)));
    for (here, there) in links.chain(same) {
        let (a, b) = (root(&mut above, here), root(&mut above, there));
        above[a] = b;
    }

    // What all sheets together say of each.
    #[derive(Default)]
    struct Whole {
        pins: BTreeSet<Pin>,
        nets: Option<Nets>,
        named: Nets,
    }
    let mut whole: HashMap<usize, Whole> = HashMap::new();
    let joined = all.iter().flatten().flat_map(|t| &t.joined);
    for (n, joined) in joined.enumerate() {
        let whole = whole.entry(root(&mut above, n)).or_default();
        whole.pins.extend(joined.pins.iter().cloned());
        whole.named.extend(joined.named.iter().cloned());
        if !joined.pins.is_empty() {
            whole.nets = Some(match &whole.nets {
                Some(nets) => nets.intersection(&joined.nets).cloned().collect(),
                None => joined.nets.clone(),
            });
        }
    }
    let proof = |whole: &Whole| -> Nets {
        let nets = whole.nets.iter().flatten();
        let shown = nets.filter(|net| whole.pins.len() > 1 || whole.named.contains(*net));
        shown.cloned().collect()
    };
    for (traced, first) in all.iter_mut().zip(first) {
        let Ok(traced) = traced else { continue };
        for seen in traced.pins.values_mut().flatten() {
            if let (true, Some(n)) = (seen.proof.is_empty(), seen.joined) {
                seen.proof = proof(&whole[&root(&mut above, first + n)]);
            }
        }
        for (nets, joined) in traced.wires.iter_mut().zip(&traced.wire_in) {
            if let (true, Some(n)) = (nets.is_empty(), joined) {
                *nets = proof(&whole[&root(&mut above, first + n)]);
            }
        }
        traced.prove_hidden();
    }
}

fn root(above: &mut [usize], mut n: usize) -> usize {
    while above[n] != n {
        above[n] = above[above[n]];
        n = above[n];
    }
    n
}

fn trace_one(
    sheet: &Sheet,
    circuit: &Circuit,
    nets: &BTreeMap<Pin, Nets>,
) -> Result<Traced, String> {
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
        if name.kind == NameKind::SheetPin {
            continue;
        }
        let kind = match sheet.kinds_join {
            true => NameKind::Local,
            false => name.kind,
        };
        let same = *named.entry((kind, &name.text)).or_insert(name.at);
        groups.join(name.at, same);
    }

    // Parts that the tool left out of the circuit are drawn too, and mean nothing here.
    // Where something ends. A pin on the middle of a wire could be a step away from its
    // right place and look the same, so that is no proof.
    let ends = sheet.wires.iter().flatten().chain(&sheet.junctions);
    let mut ends: BTreeSet<Point> = ends.copied().collect();
    ends.extend(sheet.names.iter().map(|name| name.at));
    let pins_drawn = sheet.symbols.iter().flat_map(|symbol| &symbol.pins);
    let pins_drawn = pins_drawn.filter(|pin| !pin.joins_by_name);
    let drawn_to: BTreeSet<Point> = pins_drawn
        .map(|pin| pin.at)
        .chain(ends.iter().copied())
        .collect();
    // A pin that would join by its name can have a wire all the same.
    let by_name = |pin: &PlacedPin| pin.joins_by_name && !drawn_to.contains(&pin.at);

    let symbols = sheet.symbols.iter().enumerate();
    let known = symbols.filter(|(_, symbol)| circuit.parts().contains_key(&symbol.part));
    let mut placed = Vec::new();
    for (symbol, s) in known {
        for pin in s.pins.iter().filter(|pin| !by_name(pin)) {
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
    let mut pins_at: HashMap<Point, BTreeSet<(usize, &Pin)>> = HashMap::new();
    for (symbol, name, pin, _) in &placed {
        pins_at.entry(pin.at).or_default().insert((*symbol, name));
    }

    // What is joined on the sheet.
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (n, (_, _, pin, _)) in placed.iter().enumerate() {
        members.entry(groups.of(pin.at)).or_default().push(n);
    }
    let mut group_names: BTreeMap<usize, Vec<&PlacedName>> = BTreeMap::new();
    for name in &sheet.names {
        let list = group_names.entry(groups.of(name.at)).or_default();
        list.push(name);
    }
    let none = Nets::new();
    let nets_of = |pin: &Pin| nets.get(pin).unwrap_or(&none);

    let mut joined: Vec<Joined> = Vec::new();
    let mut number: HashMap<usize, usize> = HashMap::new();
    for (group, names) in &group_names {
        number.insert(*group, joined.len());
        let mut here = Joined::default();
        for name in names {
            match name.kind {
                NameKind::Port => {
                    here.ports.insert(name.text.clone());
                }
                NameKind::SheetPin => {
                    let below = (name.leads_to.clone(), name.text.clone());
                    here.sheet_pins.insert(below);
                }
                NameKind::Global => {
                    here.globals.insert(name.text.clone());
                }
                NameKind::Local => {}
            }
            let net = match name.kind {
                NameKind::Global => name.text.clone(),
                // A port is known by this name here if no better one is found.
                _ => format!("{}{}", sheet.prefix, name.text),
            };
            if name.kind != NameKind::SheetPin && circuit.nets().contains_key(&net) {
                here.named.insert(net);
            }
        }
        joined.push(here);
    }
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
        let n = *number.entry(*group).or_insert(joined.len());
        if n == joined.len() {
            joined.push(Joined::default());
        }
        joined[n].pins = pins.iter().map(|n| placed[*n].1.clone()).collect();
        joined[n].nets = all;
    }

    let mut hidden = Vec::new();
    let mut pins: BTreeMap<Pin, Vec<Seen>> = BTreeMap::new();
    for (symbol, pin, at, touches) in &placed {
        let group = groups.of(at.at);
        let own = nets_of(pin);
        let others = members[&group].iter().any(|n| placed[*n].1 != *pin);
        let names = group_names.get(&group);
        // Two pins of one symbol can be drawn on one point. They are together wherever the
        // symbol is, so neither says anything about the other.
        let here = &pins_at[&at.at];
        let connects = ends.contains(&at.at) || here.iter().any(|(s, _)| s != symbol);
        let has_others = |net: &String| {
            let mut pins = circuit.nets()[net].pins.iter();
            pins.any(|pin| !here.contains(&(*symbol, pin)))
        };
        let is_wanted = !at.hidden && !own.is_empty() && own.iter().all(has_others);
        let is_loose = !connects && !touches && is_wanted;
        let fits = |net: &&String| {
            let named = |name: &&PlacedName| fits(sheet, name, net);
            others || names.is_some_and(|names| names.iter().any(named))
        };
        let proof = if connects {
            joined[number[&group]]
                .nets
                .iter()
                .filter(fits)
                .cloned()
                .collect()
        } else {
            Nets::new()
        };
        pins.entry(pin.clone()).or_default().push(Seen {
            symbol: *symbol,
            at: at.at,
            hidden: at.hidden,
            is_loose,
            connected: own.iter().any(has_others),
            joined: connects.then(|| number[&group]),
            proof,
        });
    }

    for (symbol, s) in sheet.symbols.iter().enumerate() {
        for pin in s.pins.iter().filter(|pin| by_name(pin)) {
            let name = Pin::new(&s.part, &pin.number);
            if !circuit.parts().contains_key(&s.part) {
                continue;
            }
            hidden.push((symbol, name, pin.at));
        }
    }
    let hidden = hidden
        .into_iter()
        .map(|(symbol, pin, at)| {
            let nets = nets_of(&pin).clone();
            (symbol, pin, at, nets)
        })
        .collect();
    let mut wires = Vec::with_capacity(sheet.wires.len());
    let mut wire_in = Vec::with_capacity(sheet.wires.len());
    for wire in &sheet.wires {
        let group = wire.first().and_then(|at| number.get(&groups.of(*at)));
        let here = group.map(|n| &joined[*n]);
        // Without a pin only its names say what a wire is.
        wires.push(match here {
            Some(here) if here.pins.is_empty() => here.named.clone(),
            Some(here) => here.nets.clone(),
            None => Nets::new(),
        });
        wire_in.push(group.copied());
    }
    Ok(Traced {
        pins,
        wires,
        joined,
        wire_in,
        hidden,
    })
}

impl Traced {
    /// Nothing leads to a pin that joins by its name. Its place is right if the places of
    /// all the pins beside it are, and they show which way round the symbol is. Pins on one
    /// line do not: the symbol could be turned over that line. Pins that nothing should
    /// lead to do not count.
    fn prove_hidden(&mut self) {
        let mut beside: BTreeMap<usize, BTreeMap<&Nets, BTreeSet<Point>>> = BTreeMap::new();
        let mut unproven = BTreeSet::new();
        for seen in self.pins.values().flatten().filter(|seen| seen.connected) {
            if seen.proof.is_empty() {
                unproven.insert(seen.symbol);
            }
            let nets = beside.entry(seen.symbol).or_default();
            nets.entry(&seen.proof).or_default().insert(seen.at);
        }
        let right: BTreeSet<usize> = beside
            .into_iter()
            .filter(|(symbol, nets)| {
                // Two pins on one net could be taken for each other.
                let alone = nets.values().filter(|places| places.len() == 1);
                let places: Vec<Point> = alone.flatten().copied().collect();
                !unproven.contains(symbol) && !on_one_line(&places)
            })
            .map(|(symbol, _)| symbol)
            .collect();
        for (symbol, pin, at, nets) in std::mem::take(&mut self.hidden) {
            let right = right.contains(&symbol);
            self.pins.entry(pin).or_default().push(Seen {
                symbol,
                at,
                hidden: true,
                is_loose: false,
                connected: true,
                joined: None,
                proof: if right { nets } else { Nets::new() },
            });
        }
    }

    /// Where `pin` is, as a pin of `net`.
    pub fn place(&self, pin: &Pin, net: &str) -> Place {
        let Some(seen) = self.pins.get(pin) else {
            return Place::Absent;
        };
        let proven = seen.iter().filter(|seen| seen.proof.contains(net));
        let spots: BTreeSet<Spot> = proven
            .map(|seen| Spot {
                at: seen.at,
                hidden: seen.hidden,
            })
            .collect();
        if spots.is_empty() {
            return Place::Unproven {
                symbol: seen[0].symbol,
            };
        }
        Place::Proven(spots.into_iter().collect())
    }

    /// The wires of a net, as places in [`Sheet::wires`].
    pub fn wires(&self, net: &str) -> Vec<usize> {
        let wires = self.wires.iter().enumerate();
        // Pins on several nets leave open which one a wire is.
        let only = wires.filter(|(_, nets)| nets.len() == 1 && nets.contains(net));
        only.map(|(n, _)| n).collect()
    }
}

fn on_one_line(places: &[Point]) -> bool {
    let [a, rest @ ..] = places else { return true };
    let from = |p: &Point| (i128::from(p.0 - a.0), i128::from(p.1 - a.1));
    let Some(b) = rest.iter().map(from).find(|b| *b != (0, 0)) else {
        return true;
    };
    rest.iter().map(from).all(|c| b.0 * c.1 == b.1 * c.0)
}

/// Whether something with this name can be on the net.
fn fits(sheet: &Sheet, name: &PlacedName, net: &str) -> bool {
    let text = name.text.as_str();
    match name.kind {
        NameKind::Global => net == text,
        // A net that has another name on the sheet above is found by [`follow_ports`].
        NameKind::Local | NameKind::Port => {
            // Buses are not followed, but the line has the same name at both ends.
            let last = net.rsplit('/').next().unwrap_or(net);
            let line = last
                .strip_suffix(text)
                .map(|start| start.is_empty() || start.ends_with('.'));
            net.strip_prefix(sheet.prefix.as_str()) == Some(text)
                || (name.in_bus && line == Some(true))
        }
        NameKind::SheetPin => false,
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
            ..PlacedName::default()
        }
    }

    /// A design of one sheet.
    fn alone(sheet: &Sheet, circuit: &Circuit) -> Result<Traced, String> {
        trace(std::slice::from_ref(sheet), circuit).remove(0)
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
        alone(sheet, circuit).unwrap().place(&pins(pin)[0], net)
    }

    fn at(at: Point) -> Place {
        Place::Proven(vec![Spot { at, hidden: false }])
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
        assert_eq!(alone(&sheet, &c).unwrap().wires("A"), [0, 1]);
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
        assert_eq!(alone(&sheet, &c).unwrap().wires("B"), [1]);
        sheet.junctions = vec![(20, 0)];
        assert!(alone(&sheet, &c).is_err());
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
    fn a_sheet_pin_does_not_join_a_port_of_the_same_name() {
        // R1 is between the port of this sheet and the pin of the sheet below.
        let nets = [("/D", "R1.1 R2.1"), ("/Below/D", "R1.2 R2.2")];
        let (mut sheet, c) = design(&[R1, R2], &nets);
        sheet.names = vec![
            name(NameKind::Port, "D", (0, 0)),
            name(NameKind::SheetPin, "D", (0, 10)),
            name(NameKind::SheetPin, "D", (50, 0)),
            name(NameKind::SheetPin, "D", (50, 10)),
        ];
        assert_eq!(place(&sheet, &c, "R1.1", "/D"), at((0, 0)));
        sheet.names[1].kind = NameKind::Port;
        assert!(alone(&sheet, &c).is_err());
    }

    #[test]
    fn a_net_with_two_global_names_is_followed() {
        // R1 has only the name `VCC`. On the other sheet `VCC` and `+5V` are tied.
        let (top, c) = design(&[R1, R2], &[("+5V", "R1.1 R2.1")]);
        let sheet = |id: &str, symbol: usize, names: &[(&str, Point)]| Sheet {
            id: id.into(),
            symbols: vec![top.symbols[symbol].clone()],
            names: (names.iter())
                .map(|(text, at)| name(NameKind::Global, text, *at))
                .collect(),
            ..Sheet::default()
        };
        let one = sheet("/a", 0, &[("VCC", (0, 0))]);
        let two = sheet("/a/b", 1, &[("VCC", (50, 0)), ("+5V", (50, 0))]);
        let find = |sheets: &[Sheet]| {
            let traced = trace(sheets, &c);
            traced[0].as_ref().unwrap().place(&pins("R1.1")[0], "+5V")
        };
        assert_eq!(
            find(std::slice::from_ref(&one)),
            Place::Unproven { symbol: 0 }
        );
        assert_eq!(find(&[one, two]), at((0, 0)));
    }

    #[test]
    fn a_port_is_followed_to_the_other_sheet() {
        // R1 is alone on its sheet, on a port that is `GPIO4` there and `Row0` above.
        let (top, c) = design(&[R1, R2], &[("/Row0", "R1.1 R2.1"), ("/Row1", "R1.2 R2.2")]);
        let sheet = |id: &str, prefix: &str, symbol| Sheet {
            id: id.into(),
            prefix: prefix.into(),
            symbols: vec![symbol],
            ..Sheet::default()
        };
        let mut below = sheet("/a/b", "/MCU/", top.symbols[0].clone());
        below.names = vec![
            name(NameKind::Port, "GPIO4", (0, 0)),
            name(NameKind::Port, "GPIO5", (0, 10)),
        ];
        let mut above = sheet("/a", "/", top.symbols[1].clone());
        let pin = |text, at| PlacedName {
            leads_to: "/a/b".into(),
            ..name(NameKind::SheetPin, text, at)
        };
        above.names = vec![pin("GPIO4", (50, 0)), pin("GPIO5", (50, 10))];
        let find = |sheets: &[Sheet], pin: &str, net: &str| {
            let traced = trace(sheets, &c);
            traced[0].as_ref().unwrap().place(&pins(pin)[0], net)
        };
        let unproven = Place::Unproven { symbol: 0 };
        assert_eq!(find(&[below.clone()], "R1.1", "/Row0"), unproven);
        let both = [below.clone(), above.clone()];
        assert_eq!(find(&both, "R1.1", "/Row0"), at((0, 0)));
        assert_eq!(find(&both, "R1.2", "/Row1"), at((0, 10)));
        // Read the wrong way round, each port leads to a pin of the other net.
        below.symbols[0] = symbol("R1", &[(0, 10), (0, 0)]);
        let both = [below.clone(), above.clone()];
        assert_eq!(find(&both, "R1.1", "/Row0"), unproven);
        assert_eq!(find(&both, "R1.2", "/Row1"), unproven);
        // Another use of the same file is another sheet.
        below.symbols[0] = symbol("R1", &[(0, 0), (0, 10)]);
        below.id = "/a/c".into();
        assert_eq!(find(&[below, above], "R1.1", "/Row0"), unproven);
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
        let why = alone(&sheet, &c).unwrap_err();
        assert!(why.contains("R1.1 and R2.1 meet") || why.contains("R1.2 and R2.2 meet"));
        // One of the two on no net at all is as wrong.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1 R1.2")]);
        assert!(alone(&sheet, &c).is_err());
    }

    #[test]
    fn a_floating_pin_stops_the_sheet() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1")]);
        sheet.wires = vec![vec![(1, 0), (50, 0)]];
        let why = alone(&sheet, &c).unwrap_err();
        assert!(why.starts_with("R1.1 "), "{why}");
    }

    #[test]
    fn two_pins_on_one_point_do_not_prove_each_other() {
        // As in a part that a signal goes straight through.
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R1.2 R2.1")]);
        sheet.symbols[0] = symbol("R1", &[(0, 0), (0, 0)]);
        sheet.wires = vec![vec![(0, 0), (50, 0)]];
        assert_eq!(place(&sheet, &c, "R1.2", "A"), at((0, 0)));
        sheet.symbols[0] = symbol("R1", &[(9, 9), (9, 9)]);
        assert!(alone(&sheet, &c).is_err());
        // On a net of their own they need nothing else, and nothing shows where they are.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1 R1.2")]);
        assert_eq!(
            place(&sheet, &c, "R1.1", "A"),
            Place::Unproven { symbol: 0 }
        );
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
        // U1 has three pins with wires, and pin 4 that joins `VCC` by its name.
        let parts = || vec![part("U1", "u", "", 4), part("J1", "j", "", 4)];
        let nets = [
            ("A", "U1.1 J1.1"),
            ("B", "U1.2 J1.2"),
            ("C", "U1.3 J1.3"),
            ("VCC", "U1.4 J1.4"),
        ];
        let c = circuit(parts(), &nets);
        let sheet = |third: Point| {
            let mut sheet = Sheet {
                symbols: vec![
                    symbol("U1", &[(0, 0), (10, 0), third, (5, 20)]),
                    symbol("J1", &[(0, 90), (10, 90), (third.0, 90), (40, 90)]),
                ],
                ..Sheet::default()
            };
            for n in 0..3 {
                let [a, b] = [0, 1].map(|s| sheet.symbols[s].pins[n].at);
                sheet.wires.push(vec![a, b]);
            }
            for symbol in &mut sheet.symbols {
                symbol.pins[3].hidden = true;
                symbol.pins[3].joins_by_name = true;
            }
            sheet
        };
        let hidden = Place::Proven(vec![Spot {
            at: (5, 20),
            hidden: true,
        }]);
        let unproven = Place::Unproven { symbol: 0 };
        assert_eq!(place(&sheet((20, 5)), &c, "U1.4", "VCC"), hidden);
        // Turned over the line that these pins are on, the symbol would look the same.
        assert_eq!(place(&sheet((20, 0)), &c, "U1.4", "VCC"), unproven);
        // With a wire to it, it is a pin like any other.
        let mut wired = sheet((20, 0));
        wired.wires.push(vec![(5, 20), (40, 90)]);
        assert_eq!(place(&wired, &c, "U1.4", "VCC"), hidden);
        // Without proof for a pin beside it there is none for this one.
        let mut short = sheet((20, 5));
        short.wires[2] = vec![(20, 5), (20, 50)];
        short.wires.push(vec![(20, 60), (20, 90)]);
        assert_eq!(place(&short, &c, "U1.4", "VCC"), unproven);
    }

    #[test]
    fn one_number_in_two_places_is_marked_where_the_net_is() {
        let (mut sheet, c) = design(&[R1, R2], &[("A", "R1.1 R2.1"), ("B", "R1.1 R2.2")]);
        sheet.symbols[0].pins[1].number = "1".into();
        sheet.wires = vec![vec![(0, 0), (50, 0)], vec![(0, 10), (50, 10)]];
        assert_eq!(place(&sheet, &c, "R1.1", "A"), at((0, 0)));
        assert_eq!(place(&sheet, &c, "R1.1", "B"), at((0, 10)));
        // Both on one net, as a power pin that every unit has.
        let (_, c) = design(&[R1, R2], &[("A", "R1.1 R2.1 R2.2")]);
        let spot = |at| Spot { at, hidden: false };
        let both = Place::Proven(vec![spot((0, 0)), spot((0, 10))]);
        assert_eq!(place(&sheet, &c, "R1.1", "A"), both);
    }

    #[test]
    fn names_fit_only_their_own_net() {
        let sheet = Sheet {
            prefix: "/Keys/".into(),
            ..Sheet::default()
        };
        let fits = |kind, text, net| super::fits(&sheet, &name(kind, text, (0, 0)), net);
        assert!(fits(NameKind::Local, "Row0", "/Keys/Row0"));
        assert!(!fits(NameKind::Local, "Row0", "/Keys/Row01"));
        assert!(!fits(NameKind::Local, "Row0", "/Other/Row0"));
        assert!(!fits(NameKind::Local, "Row0", "Row0"));
        assert!(fits(NameKind::Global, "+5V", "+5V"));
        assert!(!fits(NameKind::Global, "+5V", "/+5V"));
        assert!(fits(NameKind::Port, "SCL", "/Keys/SCL"));
        assert!(!fits(NameKind::Port, "SCL", "/Other/SCL"));
        assert!(!fits(NameKind::SheetPin, "SCL", "/Keys/SCL"));
        let line = PlacedName {
            in_bus: true,
            ..name(NameKind::Local, "A1", (0, 0))
        };
        for (net, right) in [
            ("/RAM/A1", true),
            ("/RAM/DDR.A1", true),
            ("/RAM/BA1", false),
            ("/RAM/A11", false),
            ("/A1/CS", false),
        ] {
            assert_eq!(super::fits(&sheet, &line, net), right, "{net}");
        }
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
        // Every wire against every other would take minutes. A busy computer takes some seconds.
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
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
                let place = alone(&sheet, &c).unwrap().place(&pin, &net);
                prop_assert_eq!(place, self::at(*at));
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
            if let Ok(traced) = alone(&sheet, &c) {
                for n in 0..2 {
                    let pin = Pin::new(names[which].as_str(), (n + 1).to_string());
                    let net = format!("/N{}", nets[which * 2 + n]);
                    let same_net = nets[which * 2] == nets[which * 2 + 1];
                    if let Place::Proven(spots) = traced.place(&pin, &net) {
                        // Both pins on one net can't be told apart, and the ring is then
                        // on the net that the list names.
                        prop_assert!(same_net, "{pin} proven at {spots:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_pin_drawn_twice_needs_a_wire_at_only_one_place() {
        // R1 has its pin 1 at two places, and only the first is wired.
        let (mut sheet, circuit) = design(
            &[("R1", (0, 0), (100, 0)), ("R2", (0, 50), (100, 50))],
            &[("A", "R1.1 R2.1")],
        );
        sheet.wires.push(vec![(0, 0), (0, 50)]);
        let again = PlacedPin {
            number: "1".into(),
            at: (0, 900),
            ..PlacedPin::default()
        };
        sheet.symbols[0].pins.push(again);
        let place = |sheet: &Sheet| {
            Some(
                alone(sheet, &circuit)
                    .ok()?
                    .place(&Pin::new("R1", "1"), "A"),
            )
        };
        let spot = Spot {
            at: (0, 0),
            hidden: false,
        };
        assert_eq!(place(&sheet), Some(Place::Proven(vec![spot])));
        // With neither of them wired one was read wrongly.
        sheet.symbols[0].pins[0].at = (0, 800);
        assert_eq!(place(&sheet), None);
        // The wired one can be on another sheet.
        let mut other = sheet.clone();
        other.symbols[0].pins[0].at = (0, 0);
        sheet.symbols.truncate(1);
        sheet.wires.clear();
        assert!(trace(&[sheet, other], &circuit).iter().all(Result::is_ok));
    }

    #[test]
    fn labels_of_two_kinds_join_only_where_the_tool_does_it() {
        let (mut sheet, circuit) = design(
            &[("R1", (0, 0), (100, 0)), ("R2", (0, 50), (100, 50))],
            &[("/I2C", "R1.1 R2.1")],
        );
        sheet.names = vec![
            name(NameKind::Local, "SDA", (0, 0)),
            name(NameKind::Port, "SDA", (0, 50)),
        ];
        let is_proven = |sheet: &Sheet| {
            let place = alone(sheet, &circuit)
                .unwrap()
                .place(&Pin::new("R1", "1"), "/I2C");
            matches!(place, Place::Proven(_))
        };
        assert!(!is_proven(&sheet));
        sheet.kinds_join = true;
        assert!(is_proven(&sheet));
    }
}
