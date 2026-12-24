//! Random Altium designs with buses, harnesses and single nets, and which of their pins
//! belong together. That is worked out from what was meant when it was drawn, not from the
//! drawing, so it is a check on both etchy's rule and altium_monkey.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::joins::{Draw, Project, Way};

/// The same numbers on every computer.
struct Dice(u64);

impl Dice {
    fn below(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % count
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    One,
    Bus(u32),
    Harness(&'static str),
}

/// The entries of each harness type, with the type of a harness in it.
fn entries_of(harness: &str) -> &'static [(&'static str, &'static str)] {
    match harness {
        "HA" => &[("E0", ""), ("E1", "")],
        "HB" => &[("E0", ""), ("E1", ""), ("E2", "")],
        _ => &[("E0", ""), ("IN", "HA")],
    }
}

impl Load {
    fn line(self) -> u16 {
        match self {
            Self::One => 27,
            Self::Bus(_) => 26,
            Self::Harness(_) => 218,
        }
    }

    fn harness(self) -> &'static str {
        match self {
            Self::Harness(name) => name,
            _ => "",
        }
    }

    /// The nets in it.
    fn nets(self) -> Vec<String> {
        match self {
            Self::One => vec![String::new()],
            Self::Bus(width) => (0..width).map(|n| n.to_string()).collect(),
            Self::Harness(name) => {
                let own = entries_of(name).iter().map(|(entry, inner)| match *inner {
                    "" => vec![entry.to_string()],
                    inner => {
                        let nets = Self::Harness(inner).nets().into_iter();
                        nets.map(|net| format!("{entry}.{net}")).collect()
                    }
                });
                own.flatten().collect()
            }
        }
    }
}

/// The name of a port, an entry or a label. That of a bus has a range.
#[derive(Clone, Debug)]
struct Name {
    base: String,
    load: Load,
    range: [u32; 2],
}

impl Name {
    fn new(dice: &mut Dice, base: String, load: Load) -> Self {
        let mut range = [0, 0];
        if let Load::Bus(width) = load {
            let first = dice.below(3) as u32;
            range = [first, first + width - 1];
            if dice.chance(30) {
                range.reverse();
            }
        }
        Self { base, load, range }
    }

    fn text(&self) -> String {
        match self.load {
            Load::Bus(_) => format!("{}[{}..{}]", self.base, self.range[0], self.range[1]),
            _ => self.base.clone(),
        }
    }

    /// The name of the net at this place of a bus.
    fn net(&self, at: u32) -> String {
        let [first, last] = self.range;
        let number = if first <= last {
            first + at
        } else {
            first - at
        };
        format!("{}{number}", self.base)
    }
}

/// Something of one sheet that is on one net in every use of the sheet: a net of a line,
/// or a name.
type Net = String;

#[derive(Default)]
struct SheetNets {
    /// The parts, each with one pin.
    pins: Vec<(Net, String)>,
    /// By name in lower case and by net: labels, ports, power ports.
    labels: Vec<(String, Net)>,
    ports: Vec<(String, Net)>,
    powers: Vec<(String, Net)>,
    /// With the number of the sheet symbol.
    entries: Vec<(usize, String, Net)>,
}

impl SheetNets {
    /// Whether a power port is on a net that has a port as well. In a hierarchical project
    /// Altium then takes that power net for one of this sheet only.
    fn has_local_power(&self) -> bool {
        let mut reached: BTreeSet<&Net> = self.ports.iter().map(|(_, net)| net).collect();
        loop {
            let named = self.labels.iter().filter(|(_, net)| reached.contains(net));
            let names: BTreeSet<&String> = named.map(|(name, _)| name).collect();
            let before = reached.len();
            let same = self.labels.iter().filter(|(name, _)| names.contains(name));
            reached.extend(same.map(|(_, net)| net));
            if reached.len() == before {
                break;
            }
        }
        self.powers.iter().any(|(_, net)| reached.contains(net))
    }
}

struct Symbol {
    child: usize,
    channels: usize,
    id: String,
    names: Vec<Name>,
}

/// What a line has to lead to.
#[derive(Clone)]
enum End {
    Port(Name),
    Entry(usize, Name),
}

impl End {
    fn name(&self) -> &Name {
        match self {
            Self::Port(name) | Self::Entry(_, name) => name,
        }
    }
}

struct Sheet<'a> {
    draw: &'a mut Draw,
    dice: &'a mut Dice,
    page: String,
    is_off: bool,
    nets: SheetNets,
    lines: usize,
    /// The next free height.
    y: i32,
    /// The entries that are drawn, with their heights.
    drawn: Vec<(usize, Name, i32)>,
}

const TOP: i32 = 0;

impl Sheet<'_> {
    fn line(&mut self, load: Load, points: &[(i32, i32)]) {
        self.draw.line(&self.page, load.line(), points);
    }

    fn pin(&mut self, at: (i32, i32), net: Net) {
        let id = self.draw.next_id();
        let name = format!("U{}", id[1..].trim_start_matches('0'));
        self.draw.pin(&self.page, at, Way::Right, &name);
        self.nets.pins.push((net, id));
    }

    fn label(&mut self, at: (i32, i32), text: &str) {
        self.draw.label(&self.page, at, text);
    }

    /// Draws a port or an entry of a line with this number, and says where it leads.
    fn end(&mut self, end: &End, at: (i32, i32), way_from: i32, number: usize) {
        let name = end.name().clone();
        match end {
            End::Port(_) => {
                let kind = name.load.harness();
                let to = (way_from, at.1);
                self.draw
                    .port(&self.page, to, Way::Right, &name.text(), kind);
            }
            End::Entry(sub, _) => self.drawn.push((*sub, name.clone(), at.1)),
        }
        for net in name.load.nets() {
            let own = format!("{number}/{net}");
            let there = format!("{}/{net}", name.text().to_lowercase());
            match end {
                End::Port(_) => self.nets.ports.push((there, own)),
                End::Entry(sub, _) => self.nets.entries.push((*sub, there, own)),
            }
        }
    }

    fn entry_x(sub: usize) -> i32 {
        6000 + 400 * sub as i32
    }

    /// A line with everything on it, from the free height down.
    fn draw_line(&mut self, load: Load, ends: &[End]) {
        self.lines += 1;
        let number = self.lines;
        let net = |of: &str| format!("{number}/{of}");
        let top = self.y;
        let mut heights = Vec::new();
        // A label counts for a bus if there is one. Else its one other name does.
        let label = self.dice.chance(40).then(|| {
            let base = match load {
                Load::Bus(_) => self.dice.one(&["D", "E", "F"]),
                Load::One => self.dice.one(&["L0", "L1", "L2", "D1", "E2"]),
                Load::Harness(_) => self.dice.one(&["K0", "K1", "K2"]),
            };
            // Mostly not one name for two harness types, which is no good design.
            let of = if self.dice.chance(97) {
                load.harness()
            } else {
                ""
            };
            Name::new(self.dice, format!("{base}{of}"), load)
        });
        if let Some(name) = &label {
            heights.push(self.y);
            self.label((0, self.y), &name.text());
            self.y -= 40;
            for (n, of) in (0..).zip(load.nets()) {
                let name = match load {
                    Load::Bus(_) => format!("{}/", name.net(n)),
                    _ => format!("{}/{of}", name.base),
                };
                self.nets.labels.push((name.to_lowercase(), net(&of)));
            }
        }
        let mut leads: Vec<&End> = ends.iter().collect();
        if self.dice.chance(50) {
            leads.reverse();
        }
        for end in leads {
            heights.push(self.y);
            let x = match end {
                End::Port(_) => self.dice.one(&[0, 100]),
                End::Entry(sub, _) => Self::entry_x(*sub),
            };
            if x > 0 {
                self.line(load, &[(0, self.y), (x, self.y)]);
            }
            self.end(end, (x, self.y), x, number);
            self.y -= 60;
        }
        match load {
            Load::One => {
                for _ in 0..1 + self.dice.below(2) {
                    heights.push(self.y);
                    let x = self.dice.one(&[0, 60]);
                    if x > 0 {
                        self.line(load, &[(0, self.y), (x, self.y)]);
                    }
                    self.pin((x, self.y), net(""));
                    self.y -= 40;
                }
                if self.dice.chance(15) {
                    heights.push(self.y);
                    let name = self.dice.one(&["VCC", "GND"]);
                    self.draw.power(&self.page, (0, self.y), name);
                    self.nets.powers.push((name.to_lowercase(), net("")));
                    self.y -= 40;
                }
            }
            Load::Bus(width) => {
                let mut named: Vec<&Name> = ends.iter().map(End::name).collect();
                if let Some(label) = &label {
                    named = vec![label];
                }
                let names: BTreeSet<String> = named.iter().map(|n| n.text()).collect();
                if names.len() == 1 {
                    for at in 0..width {
                        if !self.dice.chance(75) {
                            continue;
                        }
                        heights.push(self.y);
                        let name = named[0].net(at);
                        let mut from = (0, self.y);
                        if self.dice.chance(80) {
                            from = (10, self.y - 10);
                            self.draw.bus_entry(&self.page, (0, self.y), from);
                        }
                        self.line(Load::One, &[from, (100, from.1)]);
                        self.label((50, from.1), &name);
                        self.pin((100, from.1), net(&at.to_string()));
                        // The label joins it to the others of that name on the sheet.
                        let of = net(&at.to_string());
                        self.nets
                            .labels
                            .push((format!("{}/", name.to_lowercase()), of));
                        self.y -= 40;
                    }
                }
            }
            Load::Harness(name) => {
                let count = self.dice.one(&[0, 0, 1, 1, 1, 2]);
                for _ in 0..count.max(usize::from(ends.is_empty())) {
                    heights.push(self.y);
                    self.line(load, &[(0, self.y), (100, self.y)]);
                    self.connector(name, (100, self.y), &format!("{number}/"));
                    self.y -= 160;
                }
            }
        }
        let bottom = heights.last().copied().unwrap_or(top);
        if bottom != top {
            self.line(load, &[(0, top), (0, bottom)]);
        }
        self.y -= 100;
    }

    /// A harness connector with some of its entries, and what those go to.
    fn connector(&mut self, harness: &'static str, main: (i32, i32), net: &str) {
        let mut entries = entries_of(harness).to_vec();
        if self.dice.chance(25) {
            entries.remove(self.dice.below(entries.len()));
        }
        let points = self
            .draw
            .connector(&self.page, main, Way::Right, &entries, harness);
        for ((name, inner), at) in entries.into_iter().zip(points) {
            let net = format!("{net}{name}");
            if !inner.is_empty() {
                match self.dice.below(10) {
                    0 => {}
                    _ => {
                        let to = (at.0 + 100, at.1);
                        self.line(Load::Harness(inner), &[at, to]);
                        self.connector(inner, to, &format!("{net}."));
                    }
                }
                continue;
            }
            // Not joined without a wire where the sheet is off the grid.
            let kinds: &[usize] = match self.is_off && !self.dice.chance(5) {
                true => &[0, 4, 5, 5],
                false => &[0, 1, 1, 3, 4, 5],
            };
            match self.dice.one(kinds) {
                0 => {}
                1 => self.pin(at, net),
                3 => {
                    let name = self.dice.one(&["VCC", "GND"]);
                    self.draw.power(&self.page, at, name);
                    self.nets.powers.push((name.to_lowercase(), net));
                }
                4 => {
                    let to = (at.0 + 60, at.1);
                    self.line(Load::One, &[at, to]);
                    let name = self.dice.one(&["L0", "L1", "L2", "L3"]);
                    self.label((at.0 + 30, at.1), name);
                    self.nets
                        .labels
                        .push((format!("{}/", name.to_lowercase()), net.clone()));
                    self.pin(to, net);
                }
                _ => {
                    let to = (at.0 + 60, at.1);
                    self.line(Load::One, &[at, to]);
                    self.pin(to, net);
                }
            }
        }
    }

    fn symbols(&mut self, symbols: &mut [Symbol], file_of: impl Fn(usize) -> String) {
        for (n, symbol) in symbols.iter_mut().enumerate() {
            let own = self.drawn.iter().filter(|(sub, ..)| *sub == n);
            let entries: Vec<(String, &str, i32)> = own
                .map(|(_, name, y)| (name.text(), name.load.harness(), *y))
                .collect();
            let name = match symbol.channels {
                1 => format!("U_{n}"),
                count => format!("Repeat(CH{n},1,{count})"),
            };
            symbol.id = self.draw.next_id();
            self.draw.box_with(
                &self.page,
                (Self::entry_x(n), TOP + 100, self.y - 100),
                &entries,
                &name,
                &file_of(symbol.child),
            );
        }
    }
}

/// A design, and which of its pins belong together, by the ids on the way to each part.
pub struct Design {
    pub project: Project,
    pub nets: BTreeSet<BTreeSet<String>>,
}

/// The names on a line can only be of one kind.
fn random_load(dice: &mut Dice) -> Load {
    match dice.below(10) {
        0..=2 => Load::One,
        3..=5 => Load::Bus(2 + dice.below(2) as u32),
        n => Load::Harness(["HA", "HB", "HC", "HA"][n - 6]),
    }
}

fn random_names(dice: &mut Dice) -> Vec<Name> {
    let mut out: Vec<Name> = Vec::new();
    for _ in 0..1 + dice.below(3) {
        let load = random_load(dice);
        // A port and an entry on a sheet often have one name.
        let base = match load {
            Load::Bus(_) => dice.one(&["P", "Q"]),
            _ => dice.one(&["N0", "N1", "N2", "N3"]),
        };
        if out.iter().all(|name| name.base != base) {
            out.push(Name::new(dice, base.into(), load));
        }
    }
    out
}

/// The design of this number. A few would mean something that is not certain, and those are
/// drawn again.
pub fn design(seed: u64) -> Design {
    let mut again = (0..).map(|n| try_design(seed + n * 1_000_000));
    again.find_map(|design| design).unwrap()
}

fn try_design(seed: u64) -> Option<Design> {
    let dice = &mut Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for _ in 0..8 {
        dice.below(2);
    }
    let mode = dice.one(&[2, 2, 2, 0, 1, 3]);
    let count = 2 + dice.below(3);
    let by_ports = matches!(mode, 1 | 3) || (mode == 0 && dice.chance(30));
    let mut ports: Vec<Vec<Name>> = vec![Vec::new(); count];
    let mut symbols: Vec<Vec<Symbol>> = (0..count).map(|_| Vec::new()).collect();
    if by_ports {
        // The same few names on all sheets.
        let mut names = random_names(dice);
        names.extend(random_names(dice));
        let mut seen = BTreeSet::new();
        names.retain(|name| seen.insert(name.base.clone()));
        for own in &mut ports {
            own.extend(names.iter().filter(|_| dice.chance(75)).cloned());
        }
    } else {
        for (sheet, own) in ports.iter_mut().enumerate().skip(1) {
            *own = random_names(dice);
            let mut channels = dice.one(&[1, 1, 2]);
            for _ in 0..dice.one(&[1, 1, 1, 2]) {
                let above = dice.below(sheet);
                symbols[above].push(Symbol {
                    child: sheet,
                    // Only one of the symbols for a sheet is repeated.
                    channels: std::mem::replace(&mut channels, 1),
                    id: String::new(),
                    names: own.clone(),
                });
            }
        }
    }

    let file_of = |n: usize| format!("sheet{n}");
    let mut draw = Draw::new(&[]);
    draw.flat = by_ports;
    let mut sheets = Vec::new();
    for n in 0..count {
        let off = dice.one(&[0, 0, 0, 10_000, 25_000, 50_000, 84_000]);
        draw.page(&file_of(n)).off = off;
        let mut ends: Vec<End> = ports[n].iter().cloned().map(End::Port).collect();
        for (sub, symbol) in symbols[n].iter().enumerate() {
            ends.extend(
                symbol
                    .names
                    .iter()
                    .map(|name| End::Entry(sub, name.clone())),
            );
        }
        ends.retain(|_| dice.chance(95));
        let mut sheet = Sheet {
            draw: &mut draw,
            dice,
            page: file_of(n),
            is_off: off > 0,
            nets: SheetNets::default(),
            lines: 0,
            y: TOP,
            drawn: Vec::new(),
        };
        // Each line takes some of the ends that fit to it.
        while !ends.is_empty() {
            let load = ends[0].name().load;
            let mut own = vec![ends.remove(0)];
            while own.len() < 4 && sheet.dice.chance(60) {
                let Some(at) = ends.iter().position(|end| end.name().load == load) else {
                    break;
                };
                own.push(ends.remove(at));
            }
            // One that nothing touches.
            if own.len() == 1 && matches!(own[0], End::Entry(..)) && sheet.dice.chance(10) {
                sheet.lines += 1;
                let End::Entry(sub, _) = own[0] else { continue };
                let at = (Sheet::entry_x(sub), sheet.y);
                sheet.end(&own[0], at, 0, sheet.lines);
                sheet.y -= 100;
                continue;
            }
            sheet.draw_line(load, &own);
        }
        for _ in 0..1 + sheet.dice.below(3) {
            let load = random_load(sheet.dice);
            sheet.draw_line(load, &[]);
        }
        sheet.symbols(&mut symbols[n], file_of);
        sheets.push(sheet.nets);
    }
    if !by_ports && sheets.iter().any(SheetNets::has_local_power) {
        return None;
    }
    // Without sheet entries an automatic project is another kind of project.
    let has_entries = sheets.iter().any(|s| !s.entries.is_empty());
    let mode = if mode == 0 && !by_ports && !has_entries {
        2
    } else {
        mode
    };
    let nets = work_out(&sheets, &symbols, mode, by_ports);
    Some(Design {
        project: Project {
            mode,
            by_ports,
            pages: draw.pages,
            pins: Default::default(),
        },
        nets,
    })
}

/// A sheet, the ids that lead to it, and the use above with the number of its symbol.
type Use = (usize, String, Option<(usize, usize)>);

/// Every net with at least one pin.
fn work_out(
    sheets: &[SheetNets],
    symbols: &[Vec<Symbol>],
    mode: u8,
    by_ports: bool,
) -> BTreeSet<BTreeSet<String>> {
    // Every use of a sheet, with the ids that lead there, and the one above.
    let mut uses: Vec<Use> = Vec::new();
    let mut queue: Vec<Use> = match by_ports {
        true => (0..sheets.len())
            .map(|n| (n, String::new(), None))
            .collect(),
        false => vec![(0, String::new(), None)],
    };
    while let Some(at) = queue.pop() {
        for (n, symbol) in symbols[at.0].iter().enumerate() {
            for channel in 1..=symbol.channels {
                let channel = if symbol.channels == 1 {
                    String::new()
                } else {
                    channel.to_string()
                };
                let path = format!("{}\\{channel}{}", at.1, symbol.id);
                queue.push((symbol.child, path, Some((uses.len(), n))));
            }
        }
        uses.push(at);
    }
    let has_entry = |above: usize, sub: usize, name: &String| {
        let mut own = sheets[uses[above].0].entries.iter();
        own.any(|(n, entry, _)| *n == sub && entry == name)
    };
    let has_ports = sheets.iter().any(|s| !s.ports.is_empty());
    let global_labels = mode == 3 || (mode == 0 && by_ports && !has_ports);

    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut above: Vec<usize> = Vec::new();
    let mut find = |above: &mut Vec<usize>, name: String| {
        let next = above.len();
        let mut at = *numbers.entry(name).or_insert(next);
        if at == next {
            above.push(next);
        }
        while above[at] != at {
            at = above[at];
        }
        at
    };
    let mut pins: Vec<(usize, String)> = Vec::new();
    for (n, (sheet, path, parent)) in uses.iter().enumerate() {
        let own = &sheets[*sheet];
        let here = |net: &str| format!("{n}:{net}");
        let mut join = |a: String, b: String| {
            let (a, b) = (find(&mut above, a), find(&mut above, b));
            above[a] = b;
        };
        for (name, net) in &own.labels {
            let scope = if global_labels {
                "all".into()
            } else {
                n.to_string()
            };
            join(here(net), format!("{scope}:label:{name}"));
        }
        for (name, net) in &own.powers {
            join(here(net), format!("power:{name}"));
        }
        for (name, net) in &own.ports {
            let to = match (by_ports, parent) {
                (true, _) => format!("port:{name}"),
                (_, Some((use_above, sub))) if has_entry(*use_above, *sub, name) => {
                    format!("{use_above}:{sub}:{name}")
                }
                (false, _) => format!("{n}:port:{name}"),
            };
            join(here(net), to);
        }
        for (sub, name, net) in &own.entries {
            join(here(net), format!("{n}:{sub}:{name}"));
        }
        for (net, id) in &own.pins {
            pins.push((find(&mut above, here(net)), format!("{path}\\{id}")));
        }
    }
    let mut out: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (mut at, pin) in pins {
        while above[at] != at {
            at = above[at];
        }
        out.entry(at).or_default().insert(pin);
    }
    out.into_values().collect()
}
