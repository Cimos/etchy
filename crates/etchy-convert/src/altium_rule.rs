//! Refuses connections that altium_monkey is not known to make.
//!
//! It leaves some buses and harnesses unconnected and says nothing, so a change to them
//! would look like no change. `altium_joins.rs` has the list of what it does join. Here
//! every bus, harness line, bus entry and harness entry, and every port, sheet entry and
//! off-sheet connector for a range or a harness, may only meet what that list has. All
//! else ends the comparison, with the name and the place.
//!
//! Single nets are not looked at here, except where they meet one of those.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::altium_joins::{are_joined, Kind, Place, Scope};
use crate::altium_project::Section;
use crate::altium_sheet::{Groups, Lines, Node, Point, Sheet, Thing, What};
use crate::altium_tree::Tree;
use crate::work::Work;
use crate::ConvertError;

/// About the bytes for one thing in a set.
const KEPT: usize = 48;

/// The nets that one range can stand for. Real buses have far fewer.
const MOST_IN_A_RANGE: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Line {
    Bus,
    Harness,
    Wire,
}

/// `D[0..7]`
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Range {
    /// In small letters.
    base: String,
    first: u32,
    last: u32,
}

impl Range {
    fn count(&self) -> u32 {
        self.first.abs_diff(self.last).saturating_add(1)
    }

    fn has(&self, number: u32) -> bool {
        (self.first.min(self.last)..=self.first.max(self.last)).contains(&number)
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.has(other.first) || self.has(other.last) || other.has(self.first)
    }

    /// Whether this is the name of one of its nets.
    fn has_name(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let number = name.strip_prefix(&self.base).and_then(plain_number);
        number.is_some_and(|n| self.has(n))
    }
}

fn plain_number(text: &str) -> Option<u32> {
    let number = text.parse::<u32>().ok()?;
    (number.to_string() == text).then_some(number)
}

/// The range that a name is, if it is one. The error is for what could be one but is not
/// written as in the drawings that were tried.
fn range_of(name: &str) -> Result<Option<Range>, ()> {
    if !name.contains("..") || !name.contains(['[', ']']) {
        return Ok(None);
    }
    let (base, rest) = name.split_once('[').ok_or(())?;
    let inner = rest.strip_suffix(']').ok_or(())?;
    let (first, last) = inner.split_once("..").ok_or(())?;
    let is_odd = |c: char| !c.is_ascii_graphic() || r"\[](),=*".contains(c);
    if base.is_empty() || base.contains(is_odd) {
        return Err(());
    }
    let (Some(first), Some(last)) = (plain_number(first), plain_number(last)) else {
        return Err(());
    };
    let range = Range {
        base: base.to_lowercase(),
        first,
        last,
    };
    match range.count() <= MOST_IN_A_RANGE {
        true => Ok(Some(range)),
        false => Err(()),
    }
}

/// How the sheets are joined, or nothing if the project does not say it plainly.
fn scope_of(sections: &[Section], sheets: &[Sheet]) -> Option<(Scope, bool)> {
    let own = |s: &&Section| s.name.trim().eq_ignore_ascii_case("design");
    let entries = sections.iter().filter(own).flat_map(|s| &s.entries);
    let modes = entries.filter(|(key, _)| key.trim().eq_ignore_ascii_case("HierarchyMode"));
    let modes: BTreeSet<&str> = modes.map(|(_, mode)| mode.trim()).collect();
    if modes.len() > 1 {
        return None;
    }
    let has =
        |what: fn(&What) -> bool| sheets.iter().flat_map(|s| &s.things).any(|t| what(&t.what));
    let has_entries = has(|what| matches!(what, What::SheetEntry(_)));
    let has_ports = has(|what| *what == What::Port);
    // The second is whether labels count for the whole project.
    match modes.first().copied().unwrap_or("0") {
        "0" if has_entries => Some((Scope::Entries, false)),
        "0" => Some((Scope::Ports, !has_ports)),
        "1" => Some((Scope::Ports, false)),
        "3" => Some((Scope::Ports, true)),
        "2" | "4" => Some((Scope::Entries, false)),
        _ => None,
    }
}

/// A place on Altium's grid, which is 10 mil.
fn is_on_grid(at: Point) -> bool {
    at.0 % 100_000 == 0 && at.1 % 100_000 == 0
}

/// A thing with what its name and type make of it.
struct Read<'a> {
    /// Its number among all things of the sheet.
    number: usize,
    thing: &'a Thing,
    kind: Kind,
    range: Option<Range>,
}

impl Read<'_> {
    /// For a range, a harness or one net of them.
    fn is_special(&self) -> bool {
        is_special(self.kind)
    }

    fn text(&self) -> String {
        let name = &self.thing.name;
        match self.kind {
            Kind::Connector if self.thing.harness.is_empty() => "a harness connector".into(),
            Kind::Connector => format!("the harness connector {}", self.thing.harness),
            Kind::BusEntry | Kind::Junction => format!("a {}", self.kind.text()),
            _ => {
                let what = match self.thing.what {
                    What::Label => "net label",
                    What::PowerPort => "power port",
                    What::OffSheet => "off-sheet connector",
                    What::Port => "port",
                    What::SheetEntry(_) => "sheet entry",
                    _ => "harness entry",
                };
                format!("the {what} {name}")
            }
        }
    }
}

fn is_special(kind: Kind) -> bool {
    use Kind::*;
    !matches!(
        kind,
        NamedWire
            | NamedWireMiddle
            | Wire
            | WireMiddle
            | Pin
            | Label
            | PowerPort
            | OffSheet
            | Port
            | SheetEntry
            | Junction
    )
}

/// What is at one point of a sheet.
#[derive(Default)]
struct Spot {
    /// Lines, and whether one ends here.
    lines: Vec<(usize, bool)>,
    things: Vec<usize>,
    pins: usize,
}

/// Lines of one kind that are joined on a sheet, with what is on them.
#[derive(Default)]
struct Group {
    things: BTreeSet<usize>,
    /// Other lines that it meets, by what they are there.
    others: BTreeSet<(Kind, usize)>,
    pins: usize,
    at: Point,
}

/// A net of a bus by its name.
struct BusNet<'a> {
    sheet: usize,
    name: String,
    /// The line on that sheet, or nothing for a wire somewhere else.
    line: Option<usize>,
    /// The port or sheet entry that the bus has its name from.
    from: Option<&'a str>,
    /// The names of the ports and sheet entries on that line.
    ends: Rc<BTreeSet<&'a str>>,
    /// Whether a net label says the name. Else only the port or sheet entry does.
    is_labelled: bool,
    at: Point,
}

/// What is on a harness line, with its type, which sheet entries for a range have no bus on
/// them, and the nets of buses.
type OnSheet<'a> = (BTreeMap<usize, &'a str>, BTreeSet<usize>, Vec<BusNet<'a>>);

/// The entries of each harness connector by name, with the harness line that each is on and
/// whether anything is on it.
type Entries = HashMap<usize, HashMap<String, (Option<usize>, bool)>>;

/// What is at an end of bus entries.
struct End<'a> {
    bus: Option<usize>,
    is_alone: bool,
    /// The one net label of what is there.
    name: Option<&'a str>,
}

struct Rule<'a> {
    tree: &'a Tree,
    work: &'a Work<'a>,
    scope: Scope,
    /// How often each sheet is used.
    uses: Vec<usize>,
    /// The things of each sheet, without those under a mask.
    read: Vec<Vec<Read<'a>>>,
    /// Which of them are on a harness line, with its harness type.
    on_harness: Vec<BTreeMap<usize, &'a str>>,
    /// Which sheet entries for a range have no bus on them.
    bare: Vec<BTreeSet<usize>>,
    /// Whether labels count for the whole project.
    labels_everywhere: bool,
    /// How often each net label is there, by sheet if it counts only for that.
    labels: HashMap<(Option<usize>, String), usize>,
    /// The nets of buses by name.
    bus_nets: Vec<BusNet<'a>>,
    /// The entries that each harness type has anywhere, with the type of a harness in it.
    types: HashMap<&'a str, BTreeMap<String, &'a str>>,
    /// The work to look up all entries of each type.
    type_sizes: HashMap<&'a str, usize>,
}

/// Refuses the project if it has a connection that is not on the list.
pub(crate) fn check_joins(tree: &Tree, work: &Work<'_>) -> Result<(), ConvertError> {
    let mut uses = vec![0; tree.sheets.len()];
    for at in &tree.uses {
        uses[at.sheet] += 1;
    }
    let mut rule = Rule {
        tree,
        work,
        scope: Scope::Entries,
        uses,
        read: Vec::new(),
        on_harness: Vec::new(),
        bare: Vec::new(),
        labels_everywhere: false,
        labels: HashMap::new(),
        bus_nets: Vec::new(),
        types: HashMap::new(),
        type_sizes: HashMap::new(),
    };
    let mut is_needed = false;
    for (sheet, own) in tree.sheets.iter().enumerate() {
        let read = rule.read_things(sheet)?;
        is_needed |= !own.buses.is_empty()
            || !own.harness_lines.is_empty()
            || read.iter().any(Read::is_special);
        rule.read.push(read);
    }
    // Most designs have only single nets.
    if !is_needed {
        return Ok(());
    }
    let Some((scope, labels_everywhere)) = scope_of(&tree.project.sections, &tree.sheets) else {
        return Err(ConvertError::Design(format!(
            "{} has buses or harnesses and a HierarchyMode that etchy does not know, so it is \
             not certain which nets are joined",
            tree.project.root.display()
        )));
    };
    rule.scope = scope;
    rule.labels_everywhere = labels_everywhere;
    rule.count_labels()?;
    rule.harness_entries()?;
    for sheet in 0..tree.sheets.len() {
        let (on_harness, bare, bus_nets) = rule.on_one_sheet(sheet)?;
        rule.bus_nets.extend(bus_nets);
        rule.on_harness.push(on_harness);
        rule.bare.push(bare);
    }
    rule.names_of_bus_nets()?;
    rule.by_name()?;
    rule.below()
}

impl<'a> Rule<'a> {
    fn refuse<T>(&self, sheet: usize, at: Point, what: &str) -> Result<T, ConvertError> {
        let help = "single wires with net labels in its place";
        self.refuse_with(sheet, at, what, help)
    }

    /// `help` is what to do about it.
    fn refuse_with<T>(
        &self,
        sheet: usize,
        at: Point,
        what: &str,
        help: &str,
    ) -> Result<T, ConvertError> {
        let mil = |place: i64| place as f64 / 10_000.0;
        Err(ConvertError::Design(format!(
            "etchy can't compare this design. That does not mean that anything is wrong with \
             it: altium_monkey, which works out the nets, can't be relied on for {what}. This \
             is on {} at {}, {} mil, and a change there could be missed. What helps: {help}",
            self.tree.file(sheet).display(),
            mil(at.0),
            mil(at.1)
        )))
    }

    fn joined(&self, place: Place, a: Kind, b: Kind) -> bool {
        are_joined(place, a, b, self.scope)
    }

    fn read_things(&self, sheet: usize) -> Result<Vec<Read<'a>>, ConvertError> {
        let own = &self.tree.sheets[sheet];
        self.work
            .steps(&[own.things.len() + 1, own.masks.len() + 1])?;
        let mut out = Vec::new();
        for (number, thing) in own.things.iter().enumerate() {
            let hidden = thing.at.iter().filter(|at| own.is_masked(**at)).count();
            if hidden == thing.at.len() {
                continue;
            }
            let Ok(range) = range_of(&thing.name) else {
                let what = format!(
                    "the name {}, which is a range in a form that is not \
                     supported; D[0..7] is",
                    thing.name
                );
                return self.refuse(sheet, thing.at[0], &what);
            };
            if let Some(range) = &range {
                // Every net of it gets a name, for every use of the sheet.
                let size = thing.name.len() + 20;
                self.work
                    .text(&[range.count() as usize, size, self.uses[sheet]])?;
            }
            let is_range = range.is_some();
            let is_typed = !thing.harness.is_empty();
            let kind = match (thing.what, is_range, is_typed) {
                (What::Label, false, _) => Kind::Label,
                (What::Label, true, _) => Kind::RangeLabel,
                (What::PowerPort, false, _) => Kind::PowerPort,
                (What::OffSheet, false, _) => Kind::OffSheet,
                (What::OffSheet, true, _) => Kind::RangeOffSheet,
                (What::Port, false, false) => Kind::Port,
                (What::Port, true, false) => Kind::RangePort,
                (What::Port, false, true) => Kind::HarnessPort,
                (What::SheetEntry(_), false, false) => Kind::SheetEntry,
                (What::SheetEntry(_), true, false) => Kind::RangeEntry,
                (What::SheetEntry(_), false, true) => Kind::HarnessSheetEntry,
                (What::HarnessEntry(_), false, false) => Kind::HarnessEntry,
                (What::HarnessEntry(_), true, false) => Kind::RangeHarnessEntry,
                (What::HarnessEntry(_), false, true) => Kind::NestedHarnessEntry,
                (What::Connector, _, _) => Kind::Connector,
                (What::BusEntry, _, _) => Kind::BusEntry,
                (What::Junction, _, _) => Kind::Junction,
                (What::PowerPort, true, _) => {
                    let what = format!("the power port {} for a range", thing.name);
                    return self.refuse(sheet, thing.at[0], &what);
                }
                (_, true, true) => {
                    let what = format!("{} for a range and a harness", thing.name);
                    return self.refuse(sheet, thing.at[0], &what);
                }
            };
            let read = Read {
                number,
                thing,
                kind,
                range,
            };
            if let (true, Some(how)) = (read.is_special(), thing.unusual) {
                return self.refuse(sheet, thing.at[0], &format!("{} drawn {how}", read.text()));
            }
            if read.is_special() && hidden > 0 {
                let what = format!("{} partly under a compile mask", read.text());
                return self.refuse(sheet, thing.at[0], &what);
            }
            out.push(read);
        }
        Ok(out)
    }

    /// Checks everything that is met on a sheet. Returns what is on a harness line,
    /// and which sheet entries for a range have no bus on them.
    fn on_one_sheet(&self, sheet: usize) -> Result<OnSheet<'a>, ConvertError> {
        let own = &self.tree.sheets[sheet];
        let read = &self.read[sheet];
        let mut on_harness = BTreeMap::new();
        if own.buses.is_empty()
            && own.harness_lines.is_empty()
            && !read.iter().any(Read::is_special)
        {
            return Ok((on_harness, BTreeSet::new(), Vec::new()));
        }

        // All lines, and all points where something could be met.
        let mut lines: Vec<(Line, &[Point])> = Vec::new();
        let all = [
            (Line::Bus, &own.buses),
            (Line::Harness, &own.harness_lines),
            (Line::Wire, &own.wires),
        ];
        let points: usize = all.iter().flat_map(|(_, l)| l.iter()).map(Vec::len).sum();
        let pins: usize = own.symbols.iter().map(|s| s.pins.len()).sum();
        self.work.steps(&[points + pins + 1, own.masks.len() + 1])?;
        for (kind, own_lines) in all {
            for line in own_lines {
                let hidden = line.iter().filter(|at| own.is_masked(**at)).count();
                if line.len() < 2 || hidden == line.len() {
                    continue;
                }
                if hidden > 0 && kind != Line::Wire {
                    let what = "a bus or harness line partly under a compile mask";
                    return self.refuse(sheet, line[0], what);
                }
                lines.push((kind, line));
            }
        }
        let mut on = [Lines::default(), Lines::default(), Lines::default()];
        let mut slanted: Vec<(Point, Point, usize)> = Vec::new();
        let mut spots: BTreeMap<Point, Spot> = BTreeMap::new();
        for (n, (kind, line)) in lines.iter().enumerate() {
            for ends in line.windows(2) {
                let (a, b) = (ends[0], ends[1]);
                match a.0 == b.0 || a.1 == b.1 {
                    true => on[*kind as usize].add(a, b, n),
                    false => slanted.push((a, b, n)),
                }
            }
            for end in [line[0], line[line.len() - 1]] {
                spots.entry(end).or_default();
            }
        }
        for (n, read) in read.iter().enumerate() {
            for at in &read.thing.at {
                spots.entry(*at).or_default().things.push(n);
            }
        }
        for pin in own.symbols.iter().flat_map(|s| &s.pins) {
            if !own.is_masked(pin.end) {
                spots.entry(pin.end).or_default().pins += 1;
            }
        }
        self.work.steps(&[spots.len(), slanted.len() + 1])?;
        let mut groups = Groups::default();
        for (at, spot) in &mut spots {
            let mut through = BTreeSet::new();
            for on in &on {
                through.extend(on.through(*at, self.work)?);
            }
            let is_on = |(a, b, _): &&(Point, Point, usize)| is_between(*at, *a, *b);
            through.extend(slanted.iter().filter(is_on).map(|(_, _, n)| *n));
            let ends = |n: usize| {
                let line = lines[n].1;
                line[0] == *at || line[line.len() - 1] == *at
            };
            // Lines on top of each other are there for each of their ends.
            let (count, all) = (through.len(), through.len() + spot.things.len());
            self.work.steps(&[count + 1, all + 1])?;
            self.work
                .text(&[count, std::mem::size_of::<(usize, bool)>()])?;
            spot.lines = through.into_iter().map(|n| (n, ends(n))).collect();
            let has_junction = spot.things.iter().any(|t| read[*t].kind == Kind::Junction);
            for kind in [Line::Bus, Line::Harness, Line::Wire] {
                let own = || spot.lines.iter().filter(|(n, _)| lines[*n].0 == kind);
                if own().any(|(_, ends)| *ends) || has_junction {
                    for ((a, _), (b, _)) in own().zip(own().skip(1)) {
                        groups.join(Node::Wire(*a), Node::Wire(*b));
                    }
                } else if kind != Line::Wire && own().count() > 1 && !spot.things.is_empty() {
                    let what = "something where two buses or harness lines cross";
                    return self.refuse(sheet, *at, what);
                }
            }
        }
        let group_of: Vec<usize> = (0..lines.len()).map(|n| groups.of(Node::Wire(n))).collect();

        // The names on each group of wires. A label for a range counts as well.
        let mut names: HashMap<usize, BTreeSet<&str>> = HashMap::new();
        for spot in spots.values() {
            // Everything at a spot is kept for each group of lines there.
            let groups: BTreeSet<usize> = spot.lines.iter().map(|(n, _)| group_of[*n]).collect();
            let texts = spot.things.iter().map(|t| read[*t].thing.name.len() + 10);
            self.work.steps(&[
                groups.len() + 1,
                texts.sum::<usize>() + spot.lines.len() + 1,
            ])?;
            let entries = 2 * spot.things.len() + spot.lines.len();
            self.work.text(&[groups.len(), entries, KEPT])?;
            // Where a bus is as well, a label for a range is its name.
            let has_bus = spot.lines.iter().any(|(n, _)| lines[*n].0 == Line::Bus);
            for group in groups {
                let labels = spot.things.iter().map(|t| &read[*t]);
                let labels = labels.filter(|r| r.thing.what == What::Label);
                let labels = labels.filter(|r| r.kind == Kind::Label || !has_bus);
                let own = names.entry(group).or_default();
                own.extend(labels.map(|r| r.thing.name.as_str()));
            }
        }
        // The one plain name of a group of wires.
        let names: HashMap<usize, &str> = names
            .into_iter()
            .filter(|(_, own)| own.len() == 1)
            .filter_map(|(group, own)| Some((group, *own.first()?)))
            .filter(|(_, name)| !name.is_empty() && matches!(range_of(name), Ok(None)))
            .collect();
        let name_of = |line: usize| names.get(&group_of[line]).copied();

        let mut all: BTreeMap<usize, Group> = BTreeMap::new();
        let mut members: Vec<(usize, &str, Point)> = Vec::new();
        for (at, spot) in &spots {
            self.at_one_point(sheet, *at, spot, &lines, &name_of)?;
            let bus = spot.lines.iter().find(|(n, _)| lines[*n].0 == Line::Bus);
            let has_other_line = spot.lines.iter().any(|(n, _)| lines[*n].0 != Line::Wire);
            let mut seen: BTreeSet<usize> = BTreeSet::new();
            for (n, _) in &spot.lines {
                if !seen.insert(group_of[*n]) {
                    continue;
                }
                if let (Some((bus, _)), Line::Wire, Some(name)) = (bus, lines[*n].0, name_of(*n)) {
                    members.push((group_of[*bus], name, *at));
                }
                let group = all.entry(group_of[*n]).or_insert_with(|| Group {
                    at: *at,
                    ..Group::default()
                });
                // Where a wire meets one of the others, all else is at that and not at the wire.
                if lines[*n].0 == Line::Wire && has_other_line {
                    continue;
                }
                group.things.extend(&spot.things);
                group.pins += spot.pins;
                for (other, ends) in &spot.lines {
                    if lines[*other].0 != lines[*n].0 {
                        let kind = kind_of_line(lines[*other].0, *ends, name_of(*other).is_some());
                        group.others.insert((kind, group_of[*other]));
                    }
                }
            }
        }
        members.extend(self.bus_entries(sheet, &spots, &lines, &group_of, &name_of)?);
        let mut kind_of_group: BTreeMap<usize, Line> = BTreeMap::new();
        for (n, group) in group_of.iter().enumerate() {
            kind_of_group.insert(*group, lines[n].0);
        }
        for (_, group) in all
            .iter()
            .filter(|(n, _)| kind_of_group[n] == Line::Harness)
        {
            let mut types = group.things.iter().map(|t| read[*t].thing.harness.as_str());
            let harness = types
                .find(|harness| !harness.is_empty())
                .unwrap_or_default();
            on_harness.extend(group.things.iter().map(|t| (*t, harness)));
        }
        // The entries of each connector, and the harness line that each of them is on.
        let mut entries: Entries = HashMap::new();
        self.work.steps(&[read.len() + 1, 10])?;
        for own in read {
            let What::HarnessEntry(connector) = own.thing.what else {
                continue;
            };
            let spot = &spots[&own.thing.at[0]];
            let is_met = spot.lines.len() + spot.things.len() + spot.pins > 1;
            let mut inner = spot.lines.iter();
            let inner = inner.find(|(n, _)| lines[*n].0 == Line::Harness);
            let inner = inner.map(|(n, _)| group_of[*n]);
            let name = own.thing.name.to_lowercase();
            entries
                .entry(connector)
                .or_default()
                .insert(name, (inner, is_met));
        }
        // The lines whose connectors have something on every entry.
        let has_nets = self.whole_harnesses(sheet, &all, &kind_of_group, &entries, true)?;
        for (n, group) in &all {
            self.on_one_line(sheet, kind_of_group[n], group, has_nets.contains(n))?;
        }
        let mut bus_nets: Vec<BusNet<'a>> = Vec::new();
        let mut taken: BTreeSet<(usize, String)> = BTreeSet::new();
        for (group, name, _) in &members {
            self.work.text(&[name.len() + KEPT])?;
            taken.insert((*group, name.to_lowercase()));
        }
        let of_members: BTreeSet<&String> = taken.iter().map(|(_, name)| name).collect();
        for own in read.iter().filter(|r| r.kind == Kind::Label) {
            self.work.text(&[own.thing.name.len() + KEPT])?;
            let name = own.thing.name.to_lowercase();
            if !of_members.contains(&name) {
                bus_nets.push(BusNet {
                    sheet,
                    name,
                    line: None,
                    from: None,
                    ends: Rc::default(),
                    is_labelled: true,
                    at: own.thing.at[0],
                });
            }
        }
        for (n, group) in all.iter().filter(|(n, _)| kind_of_group[n] == Line::Bus) {
            let on = || group.things.iter().map(|t| &read[*t]);
            let is_labelled = on().any(|r| r.kind == Kind::RangeLabel);
            // A label and a port that say the same are for the same nets.
            let ends = on().filter(|r| r.kind != Kind::RangeLabel && r.range.is_some());
            let ends: Rc<BTreeSet<&str>> = Rc::new(ends.map(|r| r.thing.name.as_str()).collect());
            let mut seen: BTreeSet<&str> = BTreeSet::new();
            for own in on() {
                let Some(range) = &own.range else { continue };
                if is_labelled != (own.kind == Kind::RangeLabel) || !seen.insert(&own.thing.name) {
                    continue;
                }
                self.work
                    .text(&[range.count() as usize, range.base.len() + 2 * KEPT])?;
                let (first, last) = (range.first.min(range.last), range.first.max(range.last));
                for number in first..=last {
                    let name = format!("{}{number}", range.base);
                    bus_nets.push(BusNet {
                        sheet,
                        line: Some(*n),
                        from: ends.get(own.thing.name.as_str()).copied(),
                        ends: Rc::clone(&ends),
                        is_labelled: is_labelled || taken.contains(&(*n, name.clone())),
                        name,
                        at: own.thing.at[0],
                    });
                }
            }
        }
        let mut names_of: HashMap<usize, BTreeSet<&Range>> = HashMap::new();
        self.harnesses_that_go_on(
            sheet,
            &all,
            &kind_of_group,
            &spots,
            &lines,
            &group_of,
            &entries,
            &has_nets,
        )?;
        for (group, name, at) in members {
            self.work.steps(&[name.len() + 10])?;
            let names = names_of
                .entry(group)
                .or_insert_with(|| self.names_of_bus(sheet, &all[&group]));
            self.member(sheet, names, name, at)?;
        }
        for (n, own) in read.iter().enumerate() {
            let is_carrying = own.is_special() || on_harness.contains_key(&n);
            if own.thing.what != What::Port || !is_carrying {
                continue;
            }
            let is_met = |at: &Point| {
                let spot = &spots[at];
                spot.pins + spot.lines.len() + spot.things.len() > 1
            };
            if own.thing.at.iter().all(is_met) && !self.joined(Place::Through, own.kind, own.kind) {
                let what = format!("{} with something at both of its ends", own.text());
                return self.refuse(sheet, own.thing.at[0], &what);
            }
        }
        let is_bare = |(_, own): &(usize, &Read<'_>)| {
            own.kind == Kind::RangeEntry
                && !spots[&own.thing.at[0]]
                    .lines
                    .iter()
                    .any(|(n, _)| lines[*n].0 == Line::Bus)
        };
        let bare = read
            .iter()
            .enumerate()
            .filter(is_bare)
            .map(|(n, _)| n)
            .collect();
        Ok((on_harness, bare, bus_nets))
    }

    fn count_labels(&mut self) -> Result<(), ConvertError> {
        for (sheet, read) in self.read.iter().enumerate() {
            for own in read.iter().filter(|r| r.thing.what == What::Label) {
                self.work.text(&[own.thing.name.len() + KEPT])?;
                let reach = (!self.labels_everywhere).then_some(sheet);
                let name = own.thing.name.to_lowercase();
                *self.labels.entry((reach, name)).or_default() += 1;
            }
        }
        Ok(())
    }

    /// Whether the net labels on a line are nowhere else, so that they only give it a name.
    fn has_own_labels(&self, sheet: usize, group: &Group) -> bool {
        let reach = (!self.labels_everywhere).then_some(sheet);
        let on = group.things.iter().map(|t| &self.read[sheet][*t]);
        let mut here: BTreeMap<String, usize> = BTreeMap::new();
        for own in on.filter(|r| r.thing.what == What::Label) {
            *here.entry(own.thing.name.to_lowercase()).or_default() += 1;
        }
        here.into_iter()
            .all(|(name, count)| self.labels.get(&(reach, name)) == Some(&count))
    }

    /// A bus without a net label has its nets named by a port or sheet entry. altium_monkey
    /// also joins those to nets with that name elsewhere, which is not certain to be right.
    fn names_of_bus_nets(&self) -> Result<(), ConvertError> {
        type Reach<'r> = (Option<usize>, &'r str);
        let reach = |net: &BusNet<'a>| (!self.labels_everywhere).then_some(net.sheet);
        let mut by_name: HashMap<Reach<'_>, Vec<&BusNet<'a>>> = HashMap::new();
        for net in &self.bus_nets {
            by_name
                .entry((reach(net), &net.name))
                .or_default()
                .push(net);
        }
        for net in self.bus_nets.iter().filter(|net| !net.is_labelled) {
            let same = &by_name[&(reach(net), net.name.as_str())];
            self.work.steps(&[same.len(), 10])?;
            // Ports of one name join their nets anyway.
            let joined = |other: &BusNet<'a>| {
                self.scope == Scope::Ports && other.from.is_some() && other.from == net.from
            };
            if same.iter().any(|other| joined(other) && other.is_labelled) {
                continue;
            }
            let is_other =
                |other: &&&BusNet<'a>| (other.sheet, other.line) != (net.sheet, net.line);
            // Two of the same range, as for a sheet that is used twice, are kept apart if
            // each goes on to something with a name that the other does not have.
            let differs = |other: &&&BusNet<'a>| {
                let goes_on = |a: &BusNet<'a>, b: &BusNet<'a>| !a.ends.is_subset(&b.ends);
                let goes_on = goes_on(net, other) && goes_on(other, net);
                (other.is_labelled || other.from != net.from || !goes_on) && !joined(other)
            };
            if let Some(other) = same.iter().filter(is_other).find(differs) {
                let from = net.from.unwrap_or_default();
                let base = from.split('[').next().unwrap_or_default();
                let number = net
                    .name
                    .strip_prefix(&base.to_lowercase())
                    .unwrap_or_default();
                let what = format!(
                    "the net {base}{number} of the bus {from}, which has no net label, where a net at {}, {} \
                     mil has the same name",
                    other.at.0 / 10_000,
                    other.at.1 / 10_000
                );
                let help = format!(
                    "a net label on that bus, {from} to join the two or another name to keep \
                     them apart"
                );
                return self.refuse_with(net.sheet, net.at, &what, &help);
            }
        }
        Ok(())
    }

    /// Whether a sheet has no connector for a harness and the harnesses in it, or has every
    /// entry of all of them.
    fn has_whole_type(
        &self,
        harness: &str,
        on_sheet: &HashMap<&str, BTreeSet<&String>>,
    ) -> Result<bool, ConvertError> {
        let mut types: BTreeSet<&str> = BTreeSet::new();
        let mut next = vec![harness];
        while let Some(harness) = next.pop() {
            if let (true, Some(own)) = (types.insert(harness), self.types.get(harness)) {
                // The entries are gone through here and compared below.
                let size = self.type_sizes.get(harness).copied().unwrap_or(0);
                self.work.steps(&[2, size + 1])?;
                next.extend(own.values().copied().filter(|inner| !inner.is_empty()));
            }
        }
        let is_whole = |harness: &&str| {
            let wanted = self.types.get(harness).into_iter().flatten();
            let own = on_sheet.get(harness);
            own.is_some_and(|own| wanted.into_iter().all(|(name, _)| own.contains(name)))
        };
        let has_none = types.iter().all(|harness| !on_sheet.contains_key(harness));
        Ok(has_none || types.iter().all(is_whole))
    }

    /// The harness lines whose connectors have every entry of the harness, also those of the
    /// harnesses in it. With `met`, something has to be on each of them.
    fn whole_harnesses(
        &self,
        sheet: usize,
        all: &BTreeMap<usize, Group>,
        kinds: &BTreeMap<usize, Line>,
        entries: &Entries,
        met: bool,
    ) -> Result<BTreeSet<usize>, ConvertError> {
        let read = &self.read[sheet];
        let mut whole: BTreeSet<usize> = BTreeSet::new();
        // As often as there are harnesses in each other, and then no more changes.
        loop {
            let mut found = Vec::new();
            self.work.steps(&[all.len() + 1])?;
            for (n, group) in all.iter().filter(|(n, _)| kinds[n] == Line::Harness) {
                if whole.contains(n) {
                    continue;
                }
                let on = group.things.iter().map(|t| &read[*t]);
                let connectors: Vec<&Read<'_>> = on.filter(|r| r.kind == Kind::Connector).collect();
                let harness = connectors.first().map(|c| c.thing.harness.as_str());
                let wanted = harness.and_then(|h| self.types.get(h));
                // Every entry can be looked up on every connector.
                let size = harness.and_then(|h| self.type_sizes.get(h)).copied();
                self.work
                    .steps(&[connectors.len() + 1, size.unwrap_or(0) + 1])?;
                self.work.steps(&[group.things.len() + 1])?;
                let has = |name: &String, inner: &str| {
                    let own = connectors.iter().filter_map(|c| entries.get(&c.number));
                    let mut own = own.filter_map(|own| own.get(name));
                    own.any(|(line, is_met)| match inner {
                        "" => *is_met || !met,
                        _ => line.is_some_and(|line| whole.contains(&line)),
                    })
                };
                if !connectors.is_empty()
                    && wanted.is_none_or(|all| all.iter().all(|(name, inner)| has(name, inner)))
                {
                    found.push(*n);
                }
            }
            if found.is_empty() {
                return Ok(whole);
            }
            whole.extend(found);
        }
    }

    /// A harness line that leads from one sheet on to others needs every net of the harness
    /// on its connectors, if it has any. What they lack is not joined.
    #[allow(clippy::too_many_arguments)]
    fn harnesses_that_go_on(
        &self,
        sheet: usize,
        all: &BTreeMap<usize, Group>,
        kinds: &BTreeMap<usize, Line>,
        spots: &BTreeMap<Point, Spot>,
        lines: &[(Line, &[Point])],
        group_of: &[usize],
        entries: &Entries,
        has_nets: &BTreeSet<usize>,
    ) -> Result<(), ConvertError> {
        let read = &self.read[sheet];
        // The lines whose connectors have everything.
        let has_all = self.whole_harnesses(sheet, all, kinds, entries, false)?;
        // The entries that the connectors on this sheet have, by harness type.
        let mut on_sheet: HashMap<&str, BTreeSet<&String>> = HashMap::new();
        for own in read.iter().filter(|r| r.kind == Kind::Connector) {
            let names = on_sheet.entry(own.thing.harness.as_str()).or_default();
            names.extend(
                entries
                    .get(&own.number)
                    .into_iter()
                    .flatten()
                    .map(|(name, _)| name),
            );
        }
        let mut whole_types: HashMap<&str, bool> = HashMap::new();
        for (n, group) in all.iter().filter(|(n, _)| kinds[n] == Line::Harness) {
            let on: Vec<&Read<'_>> = group.things.iter().map(|t| &read[*t]).collect();
            let ports = on.iter().filter(|r| r.thing.what == What::Port).count();
            let is_entry = |r: &&&Read<'_>| matches!(r.thing.what, What::SheetEntry(_));
            let subs = on.iter().filter(is_entry).count();
            let connector = on.iter().find(|r| r.kind == Kind::Connector);
            // Or a port and a name that is somewhere else as well.
            let labels = on.iter().filter(|r| r.thing.what == What::Label).count();
            let by_label =
                self.scope == Scope::Ports && labels > 0 && !self.has_own_labels(sheet, group);
            let goes_on = ports > 0 && (ports + subs > 1 || by_label);
            let port = on.iter().find(|r| r.kind == Kind::HarnessPort);
            if let (Some(port), true) = (port, goes_on) {
                // It takes the nets of a harness from the connectors on the sheet, also where
                // those are on other lines.
                let harness = port.thing.harness.as_str();
                let is_whole = match whole_types.get(harness) {
                    Some(is_whole) => *is_whole,
                    None => {
                        let is_whole = self.has_whole_type(harness, &on_sheet)?;
                        whole_types.insert(harness, is_whole);
                        is_whole
                    }
                };
                if !is_whole {
                    let what = format!(
                        "a harness that goes on to another sheet at {}, on a sheet with a \
                         connector for the harness {} that lacks an entry it has elsewhere",
                        port.text(),
                        port.thing.harness
                    );
                    let help = "every entry on the connectors for that harness on the sheet, or \
                                no connector for it there";
                    return self.refuse_with(sheet, port.thing.at[0], &what, help);
                }
            }
            if let (Some(connector), true) = (connector, goes_on) {
                if !has_all.contains(n) || (by_label && !has_nets.contains(n)) {
                    let what = format!(
                        "a harness that goes on to another sheet from {}, which does not have \
                         every entry that this harness has elsewhere, or has nothing on one",
                        connector.text()
                    );
                    let help = "every entry on that connector, also of the harnesses in it, or \
                                no connector on that line";
                    return self.refuse_with(sheet, connector.thing.at[0], &what, help);
                }
            }
        }
        // Sheet entries or ports of one name on two lines, as for a sheet that is used twice:
        // what one of them lacks is joined to the other.
        let mut same: BTreeMap<String, Vec<(&Read<'_>, Option<usize>)>> = BTreeMap::new();
        let is_end = |r: &&Read<'_>| matches!(r.kind, Kind::HarnessSheetEntry | Kind::HarnessPort);
        for own in read.iter().filter(is_end) {
            // A port can be met at either end.
            let mut line = own.thing.at.iter().flat_map(|at| &spots[at].lines);
            let line = line.find(|(n, _)| lines[*n].0 == Line::Harness);
            let line = line.map(|(n, _)| group_of[*n]);
            let all = same.entry(own.thing.name.to_lowercase()).or_default();
            all.push((own, line));
        }
        for all in same.values() {
            let is_one =
                |(_, line): &(&Read<'_>, Option<usize>)| line.is_some() && *line == all[0].1;
            if all.len() < 2 || all.iter().all(is_one) {
                continue;
            }
            let lacks = |(_, line): &&(&Read<'_>, Option<usize>)| {
                line.is_none_or(|line| !has_nets.contains(&line))
            };
            if let Some((entry, _)) = all.iter().find(lacks) {
                let what = format!(
                    "{}, which is there on several harness lines, where this one does not have \
                     every net of the harness on a connector",
                    entry.text()
                );
                let help = "every entry of the harness on a connector on each of those lines";
                return self.refuse_with(sheet, entry.thing.at[0], &what, help);
            }
        }
        Ok(())
    }

    /// What is met at one point, two by two.
    fn at_one_point(
        &self,
        sheet: usize,
        at: Point,
        spot: &Spot,
        lines: &[(Line, &[Point])],
        name_of: &dyn Fn(usize) -> Option<&'a str>,
    ) -> Result<(), ConvertError> {
        let read = &self.read[sheet];
        // What is here, how many of it, and one of them for the message.
        let mut here: BTreeMap<Kind, (usize, String)> = BTreeMap::new();
        let mut has = |kind: Kind, text: &dyn Fn() -> String| {
            here.entry(kind).or_insert_with(|| (0, text())).0 += 1;
        };
        for (n, ends) in &spot.lines {
            let kind = kind_of_line(lines[*n].0, *ends, name_of(*n).is_some());
            let text = match lines[*n].0 {
                Line::Bus => "a bus",
                Line::Harness => "a harness line",
                Line::Wire => "a wire",
            };
            has(kind, &|| text.into());
        }
        let mut types: BTreeSet<&str> = BTreeSet::new();
        // Where a plain one is met is only certain for the usual ones.
        let is_at_special = spot.lines.iter().any(|(n, _)| lines[*n].0 != Line::Wire)
            || spot.things.iter().any(|t| read[*t].is_special());
        for thing in &spot.things {
            let own = &read[*thing];
            has(own.kind, &|| own.text());
            if has_type(own.kind) {
                types.insert(&own.thing.harness);
            }
            if let (Some(how), true) = (own.thing.unusual, is_at_special) {
                let what = format!("{} drawn {how} at a bus or harness", own.text());
                return self.refuse(sheet, at, &what);
            }
        }
        if spot.pins > 0 {
            here.insert(Kind::Pin, (spot.pins, "a pin".into()));
        }
        if types.len() > 1 {
            return self.refuse(sheet, at, &two_types(&types));
        }
        let is_line = |kind: Kind| {
            use Kind::*;
            matches!(
                kind,
                BusEnd
                    | BusMiddle
                    | HarnessEnd
                    | HarnessMiddle
                    | NamedWire
                    | NamedWireMiddle
                    | Wire
                    | WireMiddle
            )
        };
        let has_line = here.keys().any(|kind| is_line(*kind));
        let all: Vec<(Kind, usize, &str)> = here
            .iter()
            .map(|(k, (n, text))| (*k, *n, text.as_str()))
            .collect();
        for (n, (a, count, first)) in all.iter().enumerate() {
            for (m, (b, _, second)) in all.iter().enumerate().skip(n) {
                if (n == m && *count < 2) || !(is_special(*a) || is_special(*b)) {
                    continue;
                }
                // Lines that only cross are not joined, by Altium either.
                let crosses = |kind: Kind| {
                    use Kind::*;
                    matches!(
                        kind,
                        BusMiddle | HarnessMiddle | WireMiddle | NamedWireMiddle
                    )
                };
                if crosses(*a) && crosses(*b) {
                    continue;
                }
                // Two things on a line are looked at with everything on that line.
                if has_line && !is_line(*a) && !is_line(*b) && *b != Kind::Junction {
                    continue;
                }
                let on_end = |end, place| here.contains_key(&end) && self.joined(place, *a, *b);
                let place = match is_on_grid(at) {
                    true => Place::Touch,
                    false => Place::OffGrid,
                };
                let known = self.joined(place, *a, *b)
                    || on_end(Kind::BusEnd, Place::OnBus)
                    || on_end(Kind::HarnessEnd, Place::OnHarness);
                if !known {
                    let off = match self.joined(Place::Touch, *a, *b) {
                        true => " without a wire at a place off the 10 mil grid",
                        false => "",
                    };
                    let what = format!("{first} that meets {second}{off}");
                    let help = "a short wire between the two, or both of them on the grid";
                    return match off {
                        "" => self.refuse(sheet, at, &what),
                        _ => self.refuse_with(sheet, at, &what, help),
                    };
                }
            }
        }
        Ok(())
    }

    /// The nets that bus entries take from a bus: its group and the name of the net.
    #[allow(clippy::type_complexity)]
    fn bus_entries<'s>(
        &'s self,
        sheet: usize,
        spots: &BTreeMap<Point, Spot>,
        lines: &[(Line, &[Point])],
        group_of: &[usize],
        name_of: &dyn Fn(usize) -> Option<&'s str>,
    ) -> Result<Vec<(usize, &'s str, Point)>, ConvertError>
    where
        'a: 's,
    {
        let read = &self.read[sheet];
        let mut out = Vec::new();
        // Many entries can end at one point, so what is there is worked out once.
        let mut ends: HashMap<Point, End<'s>> = HashMap::new();
        for at in read
            .iter()
            .filter(|r| r.kind == Kind::BusEntry)
            .flat_map(|r| &r.thing.at)
        {
            if ends.contains_key(at) {
                continue;
            }
            let spot = &spots[at];
            let mut own = spot.lines.iter();
            let bus = own.find(|(n, _)| lines[*n].0 == Line::Bus);
            let labels = spot.things.iter().map(|t| &read[*t]);
            let labels = labels.filter(|r| r.kind == Kind::Label);
            let mut names: BTreeSet<&'s str> = labels.map(|r| r.thing.name.as_str()).collect();
            names.extend(spot.lines.iter().filter_map(|(n, _)| name_of(*n)));
            let end = End {
                bus: bus.map(|(n, _)| *n),
                is_alone: spot.lines.len() + spot.things.len() + spot.pins <= 1,
                name: names.first().filter(|_| names.len() == 1).copied(),
            };
            ends.insert(*at, end);
        }
        for entry in read.iter().filter(|r| r.kind == Kind::BusEntry) {
            let [a, b] = entry.thing.at[..] else { continue };
            let (bus, other) = match (ends[&a].bus, ends[&b].bus) {
                (Some(bus), None) => (bus, b),
                (None, Some(bus)) => (bus, a),
                (Some(_), Some(_)) => {
                    return self.refuse(sheet, a, "a bus entry with a bus at both ends")
                }
                (None, None) => {
                    if ends[&a].is_alone && ends[&b].is_alone {
                        continue;
                    }
                    return self.refuse(sheet, a, "a bus entry with no bus at its ends");
                }
            };
            if ends[&other].is_alone {
                continue;
            }
            let Some(name) = ends[&other].name else {
                return self.refuse(sheet, other, "a bus entry to a net without one net label");
            };
            out.push((group_of[bus], name, other));
        }
        Ok(out)
    }

    /// A bus has the names of its label, or else those of its ports and entries.
    fn names_of_bus(&self, sheet: usize, bus: &Group) -> BTreeSet<&Range> {
        let read = &self.read[sheet];
        let ranges = |is: fn(&Read<'_>) -> bool| -> BTreeSet<&Range> {
            let own = bus.things.iter().map(|t| &read[*t]).filter(|r| is(r));
            own.filter_map(|r| r.range.as_ref()).collect()
        };
        let labels = ranges(|r| r.kind == Kind::RangeLabel);
        let others = ranges(|r| r.kind != Kind::RangeLabel);
        if labels.is_empty() {
            others
        } else {
            labels
        }
    }

    /// Whether the net that leaves a bus here is one of the bus, which has these names.
    fn member(
        &self,
        sheet: usize,
        names: &BTreeSet<&Range>,
        name: &str,
        at: Point,
    ) -> Result<(), ConvertError> {
        match names.len() {
            // Without a range the net labels alone join the nets.
            0 => Ok(()),
            1 if names.iter().all(|range| range.has_name(name)) => Ok(()),
            1 => {
                let what = format!("the net {name} at a bus that has no net of that name");
                self.refuse(sheet, at, &what)
            }
            _ => {
                let what = format!(
                    "the net {name} at a bus without a net label, between ports or sheet \
                     entries of different names"
                );
                self.refuse(sheet, at, &what)
            }
        }
    }

    /// Everything on one line, two by two. Some are only joined where a connector is on it
    /// as well, with something on every entry.
    fn on_one_line(
        &self,
        sheet: usize,
        line: Line,
        group: &Group,
        has_connector: bool,
    ) -> Result<(), ConvertError> {
        let read = &self.read[sheet];
        let place = match line {
            Line::Bus => Place::OnBus,
            Line::Harness => Place::OnHarness,
            Line::Wire => Place::OnWire,
        };
        let mut all: BTreeMap<Kind, (usize, String)> = BTreeMap::new();
        let mut names: BTreeMap<Kind, BTreeSet<&str>> = BTreeMap::new();
        let mut types: BTreeSet<&str> = BTreeSet::new();
        let mut counts: BTreeMap<u32, &str> = BTreeMap::new();
        for thing in &group.things {
            let own = &read[*thing];
            if own.kind == Kind::Junction {
                continue;
            }
            all.entry(own.kind).or_insert_with(|| (0, own.text())).0 += 1;
            names.entry(own.kind).or_default().insert(&own.thing.name);
            if line == Line::Harness && has_type(own.kind) {
                types.insert(&own.thing.harness);
            }
            if let (Line::Bus, Some(range)) = (line, &own.range) {
                counts.insert(range.count(), &own.thing.name);
            }
        }
        if line == Line::Wire {
            // The rest is about single nets.
            if !all.keys().any(|kind| is_special(*kind)) {
                return Ok(());
            }
        } else {
            for (kind, _) in &group.others {
                all.entry(*kind).or_insert((0, "a wire".into())).0 += 1;
            }
        }
        if group.pins > 0 {
            all.insert(Kind::Pin, (group.pins, "a pin".into()));
        }
        if types.len() > 1 {
            return self.refuse(sheet, group.at, &two_types(&types));
        }
        if counts.len() > 1 {
            let names: Vec<&str> = counts.into_values().collect();
            let what = format!(
                "{} and {} on one bus, of different sizes",
                names[0], names[1]
            );
            return self.refuse(sheet, group.at, &what);
        }
        let on = place.text();
        for (n, (a, (count, first))) in all.iter().enumerate() {
            for (m, (b, (_, second))) in all.iter().enumerate().skip(n) {
                if n == m && *count < 2 {
                    continue;
                }
                if line == Line::Wire && !(is_special(*a) || is_special(*b)) {
                    continue;
                }
                let is_label = matches!(a, Kind::Label | Kind::RangeLabel);
                if n == m && is_label && line != Line::Wire {
                    let texts = &names[a];
                    let place = match texts.len() {
                        1 => Place::Twice,
                        _ => Place::OneLine,
                    };
                    if !self.joined(place, *a, *a) {
                        let texts: Vec<&str> = texts.iter().copied().collect();
                        let what = format!("the names {} {on}", texts.join(" and "));
                        return self.refuse(sheet, group.at, &what);
                    }
                } else if !self.joined(place, *a, *b)
                    && !(has_connector && self.joined(Place::OnTapped, *a, *b))
                    && !(self.joined(Place::OnlyThere, *a, *b) && self.has_own_labels(sheet, group))
                {
                    let second = if n == m { "another" } else { second };
                    return self.refuse(sheet, group.at, &format!("{first} and {second} {on}"));
                }
            }
        }
        // A bus has the names of its label, or of the only port or entry.
        for (kind, (_, text)) in &all {
            let taken = [Kind::BusEntry, Kind::NamedWire, Kind::NamedWireMiddle];
            let has_nets = taken.iter().any(|kind| all.contains_key(kind));
            let unnamed = line == Line::Bus && has_nets && !all.contains_key(&Kind::RangeLabel);
            let is_end = matches!(kind, Kind::RangePort | Kind::RangeEntry);
            if unnamed && is_end && !self.joined(Place::Unnamed, Kind::BusEnd, *kind) {
                return self.refuse(sheet, group.at, &format!("{text} on a bus without a label"));
            }
        }
        Ok(())
    }
}

/// Ports and so on of one name, which do not have to touch.
struct Named<'a> {
    kind: Kind,
    sheet: usize,
    name: &'a str,
    harness: &'a str,
    range: Option<&'a Range>,
    on_harness: bool,
    at: Point,
}

impl<'a> Rule<'a> {
    /// The nets of a harness are joined by the names of its entries. Each may be there once
    /// on a connector, and is written alike everywhere.
    fn harness_entries(&mut self) -> Result<(), ConvertError> {
        let mut written: HashMap<(&str, String), &str> = HashMap::new();
        let mut types: HashMap<&str, BTreeMap<String, &str>> = HashMap::new();
        for (n, read) in self.read.iter().enumerate() {
            self.work.steps(&[read.len() + 1, 10])?;
            let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
            for own in read {
                let What::HarnessEntry(connector) = own.thing.what else {
                    continue;
                };
                let name = own.thing.name.to_lowercase();
                let of = self.tree.sheets[n].things[connector].harness.as_str();
                let inner = types.entry(of).or_default();
                let inner = *inner.entry(name.clone()).or_insert(&own.thing.harness);
                let why = if !seen.insert((connector, name.clone())) {
                    "twice on one harness connector"
                } else if *written.entry((of, name)).or_insert(&own.thing.name) != own.thing.name {
                    "in large and small letters"
                } else if inner != own.thing.harness {
                    "with another harness type elsewhere"
                } else {
                    continue;
                };
                return self.refuse(n, own.thing.at[0], &format!("{} {why}", own.text()));
            }
        }
        let size = |own: &BTreeMap<String, &str>| own.keys().map(|name| name.len() + 10).sum();
        self.type_sizes = types.iter().map(|(of, own)| (*of, size(own))).collect();
        self.types = types;
        Ok(())
    }

    /// Checks what is joined by its name alone.
    fn by_name(&self) -> Result<(), ConvertError> {
        // What can be joined by name: its kind, and the sheet if it stays on that.
        type Reach = (u8, Option<usize>);
        let mut special: BTreeMap<(Reach, String), Vec<Named<'_>>> = BTreeMap::new();
        let mut plain: Vec<(Reach, Named<'_>)> = Vec::new();
        for (sheet, read) in self.read.iter().enumerate() {
            self.work.steps(&[read.len() + 1])?;
            for (n, own) in read.iter().enumerate() {
                let everywhere = match own.thing.what {
                    What::Label => self.labels_everywhere,
                    What::Port => self.scope == Scope::Ports,
                    What::OffSheet | What::PowerPort => true,
                    _ => continue,
                };
                let family = match own.thing.what {
                    What::Label => 0,
                    What::Port => 1,
                    What::OffSheet => 2,
                    _ => 3,
                };
                let named = Named {
                    kind: own.kind,
                    sheet,
                    name: &own.thing.name,
                    harness: match own.thing.what {
                        // It says nothing of its own, but the line does.
                        What::Port => &own.thing.harness,
                        _ => self.on_harness[sheet].get(&n).copied().unwrap_or_default(),
                    },
                    range: own.range.as_ref(),
                    on_harness: self.on_harness[sheet].contains_key(&n),
                    at: own.thing.at[0],
                };
                let reach = (family, (!everywhere).then_some(sheet));
                if named.name.is_empty() {
                    continue;
                }
                if (own.is_special() || named.on_harness) && named.name.trim() != named.name {
                    let what = format!("{} with a blank at an end of its name", own.text());
                    return self.refuse(sheet, named.at, &what);
                }
                match own.is_special() || named.on_harness {
                    true => {
                        let key = match named.range {
                            Some(range) => format!("{}[", range.base),
                            None => named.name.to_lowercase(),
                        };
                        special.entry((reach, key)).or_default().push(named);
                    }
                    false => plain.push((reach, named)),
                }
            }
        }
        for same in special.values() {
            // Most are alike, so only one of each kind on a sheet is compared.
            let mut different: Vec<(&Named<'_>, bool)> = Vec::new();
            for named in same {
                self.work
                    .steps(&[different.len() + 1, named.name.len() + 10])?;
                let alike = different.iter_mut().find(|(d, _)| {
                    (d.sheet, d.kind, d.name, d.harness, d.on_harness)
                        == (
                            named.sheet,
                            named.kind,
                            named.name,
                            named.harness,
                            named.on_harness,
                        )
                });
                match alike {
                    Some((_, twice)) => *twice = true,
                    None => different.push((named, false)),
                }
            }
            let longest = different.iter().map(|(d, _)| d.name.len()).max();
            let count = different.len();
            self.work
                .steps(&[count, count, longest.unwrap_or(0) + 10])?;
            for (n, (a, twice)) in different.iter().enumerate() {
                if *twice {
                    self.one_name(a, a)?;
                }
                for (b, _) in &different[n + 1..] {
                    self.one_name(a, b)?;
                }
            }
        }
        // And single nets, which can have such a name or be one net of a range.
        let mut ranges: BTreeMap<Reach, Vec<&Named<'_>>> = BTreeMap::new();
        for ((reach, _), named) in &special {
            let own = ranges.entry(*reach).or_default();
            own.extend(named.iter().filter(|n| n.range.is_some()));
        }
        for (reach, single) in &plain {
            let key = (*reach, single.name.to_lowercase());
            for other in special.get(&key).into_iter().flatten().take(1) {
                self.one_name(other, single)?;
            }
            let ranges = ranges.get(reach).map_or(&[][..], Vec::as_slice);
            self.work
                .steps(&[ranges.len() + 1, single.name.len() + 10])?;
            let is_in = |n: &&&Named<'_>| n.range.is_some_and(|r| r.has_name(single.name));
            if let Some(range) = ranges.iter().find(is_in) {
                if !self.joined(Place::Member, range.kind, single.kind) {
                    let what = format!("{} for one net of {}", single.name, range.name);
                    return self.refuse(single.sheet, single.at, &what);
                }
            }
        }
        Ok(())
    }

    /// Two things of one name, of which one is for a range or a harness.
    fn one_name(&self, a: &Named<'_>, b: &Named<'_>) -> Result<(), ConvertError> {
        let why = if let (Some(first), Some(second)) = (a.range, b.range) {
            if first == second {
                None
            } else if !first.overlaps(second) || self.joined(Place::PartOfRange, a.kind, b.kind) {
                return Ok(());
            } else {
                Some("for ranges that overlap")
            }
        } else if a.on_harness != b.on_harness && !is_special(a.kind) && a.kind == b.kind {
            Some("for a harness and for a single net")
        } else {
            None
        };
        let place = if a.sheet == b.sheet {
            Place::SameSheet
        } else {
            Place::Across
        };
        let why = if why.is_some() {
            why
        } else if a.harness != b.harness
            && (is_special(a.kind) || !(a.harness.is_empty() || b.harness.is_empty()))
        {
            Some("of different harness types")
        } else if a.name != b.name {
            Some("in large and small letters")
        } else if !self.joined(place, a.kind, b.kind) {
            Some("that are only joined by their name")
        } else {
            None
        };
        let Some(why) = why else { return Ok(()) };
        let kind = |named: &Named<'_>| format!("the {} {}", named.kind.text(), named.name);
        let other = match a.sheet == b.sheet {
            true => String::new(),
            false => format!(" on {}", self.tree.file(a.sheet).display()),
        };
        let what = format!("{} and {}{other}, {why}", kind(b), kind(a));
        self.refuse(b.sheet, b.at, &what)
    }

    /// Checks sheet entries against the ports of the sheet below.
    fn below(&self) -> Result<(), ConvertError> {
        // The ports of each sheet by name, and those for a range.
        let ports: Vec<Vec<usize>> = self
            .read
            .iter()
            .map(|read| {
                let ports = read.iter().enumerate();
                ports
                    .filter(|(_, r)| r.thing.what == What::Port)
                    .map(|(n, _)| n)
                    .collect()
            })
            .collect();
        for (sheet, read) in self.read.iter().enumerate() {
            let mut entries: BTreeMap<usize, Vec<(usize, &Read<'_>)>> = BTreeMap::new();
            let mut harnesses: BTreeSet<String> = BTreeSet::new();
            for (n, own) in read.iter().enumerate() {
                if let What::SheetEntry(sub) = own.thing.what {
                    entries.entry(sub).or_default().push((n, own));
                }
                if own.kind == Kind::HarnessSheetEntry {
                    harnesses.insert(own.thing.name.to_lowercase());
                }
            }
            for port in ports[sheet].iter().map(|n| &read[*n]) {
                let name = port.thing.name.trim().to_lowercase();
                if port.kind == Kind::Port && harnesses.contains(&name) {
                    let what = format!(
                        "{} for a single net, on a sheet where a sheet entry for a harness has \
                         the same name",
                        port.text()
                    );
                    let help = "another name for one of the two";
                    return self.refuse_with(sheet, port.thing.at[0], &what, help);
                }
            }
            for (sub, entries) in entries {
                let child = self.tree.links[sheet][sub];
                let ports = &ports[child];
                let names = entries.iter().map(|(_, e)| e.thing.name.len() + 10);
                self.work.steps(&[names.sum(), ports.len() + 1])?;
                let names = ports
                    .iter()
                    .map(|p| self.read[child][*p].thing.name.len() + 10);
                self.work.steps(&[names.sum(), entries.len()])?;
                let mut seen: BTreeMap<String, bool> = BTreeMap::new();
                for (n, entry) in entries {
                    let name = entry.thing.name.trim();
                    let before = seen.insert(name.to_lowercase(), entry.is_special());
                    let is_special = entry.is_special() || before == Some(true);
                    if is_special && name != entry.thing.name {
                        let what = format!("{} with a blank at an end of its name", entry.text());
                        return self.refuse(sheet, entry.thing.at[0], &what);
                    }
                    if is_special && before.is_some() {
                        let what = format!("{} twice on one sheet symbol", entry.text());
                        return self.refuse(sheet, entry.thing.at[0], &what);
                    }
                    for port in ports {
                        let port = (
                            &self.read[child][*port],
                            self.on_harness[child].contains_key(port),
                        );
                        self.entry_and_port(sheet, sub, (n, entry), port)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn entry_and_port(
        &self,
        sheet: usize,
        sub: usize,
        (n, entry): (usize, &Read<'_>),
        (port, on_harness): (&Read<'_>, bool),
    ) -> Result<(), ConvertError> {
        if !entry.is_special() && !port.is_special() && !on_harness {
            return Ok(());
        }
        let (above, below) = (&entry.thing.name, &port.thing.name);
        let why = if above.eq_ignore_ascii_case(below)
            || above.to_lowercase() == below.to_lowercase()
        {
            let name = &self.tree.sheets[sheet].subs[sub].name;
            let channels = self.tree.channels(sheet, sub)?;
            let is_repeated = channels.is_some();
            let place = match (self.scope, is_repeated) {
                (Scope::Ports, _) => Place::BelowFlat,
                (Scope::Entries, true) => Place::BelowRepeat,
                (Scope::Entries, false) => Place::Below,
            };
            // The flat drawings also have entries, so they are in that column.
            if above != below {
                Some("in large and small letters".to_string())
            } else if !port.thing.harness.is_empty() && port.thing.harness != entry.thing.harness {
                Some("of another harness type".into())
            } else if !are_joined(place, entry.kind, port.kind, Scope::Entries) {
                Some(match place {
                    Place::BelowRepeat => format!("under the repeated sheet symbol {name}"),
                    Place::BelowFlat => "in a project that joins its sheets by ports".into(),
                    _ => format!("as {}", port.kind.text()),
                })
            } else if channels > Some(1) && self.bare[sheet].contains(&n) {
                let what = format!(
                    "{} on the repeated sheet symbol {name}, which joins its channels with \
                     nothing on it",
                    entry.text()
                );
                let help = "a short piece of bus on that entry";
                return self.refuse_with(sheet, entry.thing.at[0], &what, help);
            } else {
                None
            }
        } else {
            let part = match (&entry.range, &port.range) {
                (Some(a), Some(b)) => a.base == b.base && a.overlaps(b),
                (Some(range), None) => range.has_name(below),
                (None, Some(range)) => range.has_name(above),
                _ => false,
            };
            part.then(|| "for only some of the same nets".into())
        };
        let Some(why) = why else { return Ok(()) };
        let what = format!(
            "{} to the port {below} on the sheet below, {why}",
            entry.text()
        );
        self.refuse(sheet, entry.thing.at[0], &what)
    }
}

fn kind_of_line(line: Line, ends: bool, named: bool) -> Kind {
    match (line, ends, named) {
        (Line::Bus, true, _) => Kind::BusEnd,
        (Line::Bus, false, _) => Kind::BusMiddle,
        (Line::Harness, true, _) => Kind::HarnessEnd,
        (Line::Harness, false, _) => Kind::HarnessMiddle,
        (Line::Wire, true, true) => Kind::NamedWire,
        (Line::Wire, false, true) => Kind::NamedWireMiddle,
        (Line::Wire, true, false) => Kind::Wire,
        (Line::Wire, false, false) => Kind::WireMiddle,
    }
}

/// Whether all of these at one harness have to say the same type.
fn has_type(kind: Kind) -> bool {
    use Kind::*;
    matches!(
        kind,
        Connector | HarnessPort | HarnessSheetEntry | NestedHarnessEntry
    )
}

fn two_types(types: &BTreeSet<&str>) -> String {
    let shown = |t: &&str| if t.is_empty() { "none" } else { *t }.to_string();
    let types: Vec<String> = types.iter().map(shown).collect();
    format!("a harness with different types: {}", types.join(", "))
}

/// Whether a point is on the slanted line between two others.
fn is_between(at: Point, a: Point, b: Point) -> bool {
    let inside = |v: i64, a: i64, b: i64| (a.min(b)..=a.max(b)).contains(&v);
    let cross = i128::from(b.0 - a.0) * i128::from(at.1 - a.1)
        - i128::from(b.1 - a.1) * i128::from(at.0 - a.0);
    cross == 0 && inside(at.0, a.0, b.0) && inside(at.1, a.1, b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::altium_joins::table;
    use crate::testing::joins::{accepts, cases, forms, Case};
    use crate::testing::{with_harness, with_later, Drawing};

    fn wrong_in(case: &Case) -> Vec<String> {
        let key = (case.place, case.a.min(case.b), case.a.max(case.b));
        let row = table()
            .get(&key)
            .unwrap_or_else(|| panic!("no row for {key:?}"));
        let mut wrong = Vec::new();
        for project in &case.projects {
            let folder = tempfile::tempdir().unwrap();
            project.write(folder.path());
            let is_joined = row[usize::from(project.by_ports)] == Some(true);
            match accepts(&folder.path().join("main.PrjPcb")) {
                Ok(()) if is_joined => {}
                Err(e) if !is_joined => {
                    assert!(e.contains("can't be relied on for"), "{e}");
                }
                other => wrong.push(format!(
                    "{} | {} | {} mode {}: {is_joined}, {other:?}",
                    case.place.text(),
                    case.a.text(),
                    case.b.text(),
                    project.mode
                )),
            }
        }
        wrong
    }

    /// Every drawing that altium_monkey was tried with is accepted if it joined that pair
    /// in projects of this kind, and refused if it did not.
    #[test]
    fn only_what_is_in_the_table_as_joined_is_accepted() {
        let cases = cases();
        let count = std::thread::available_parallelism().map_or(4, usize::from);
        let wrong: Vec<String> = std::thread::scope(|scope| {
            let chunks = cases.chunks(cases.len().div_ceil(count));
            let all: Vec<_> = chunks
                .map(|own| scope.spawn(move || own.iter().flat_map(wrong_in).collect()))
                .collect();
            let all = all.into_iter().map(|one| one.join().unwrap());
            all.collect::<Vec<Vec<String>>>().concat()
        });
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn ranges_are_read_strictly() {
        let range = range_of("Data_[7..0]").unwrap().unwrap();
        assert_eq!((range.first, range.last, range.count()), (7, 0, 8));
        assert!(range.has_name("DATA_3") && !range.has_name("DATA_8"));
        assert!(!range.has_name("DATA_03") && !range.has_name("DATA_"));
        for plain in ["D7", "ADC[3]", "D[0,1]", "1..2", "A..B", ""] {
            assert_eq!(range_of(plain), Ok(None), "{plain}");
        }
        for odd in [
            "D[0..x]",
            "D[00..1]",
            "D[0..1]A",
            "[0..1]",
            "D [0..1]",
            "D[0..1][0..1]",
            "D[0...1]",
            "D[0..1024]",
            "D[0..4294967295]",
            "D]0..1[",
            r"D\[0..1]",
            "D[-1..1]",
            "D[0..1",
        ] {
            assert_eq!(range_of(odd), Err(()), "{odd}");
        }
    }

    #[test]
    fn a_slanted_line_is_met_between_its_ends() {
        assert!(is_between((5, 5), (0, 0), (10, 10)));
        assert!(!is_between((5, 6), (0, 0), (10, 10)));
        assert!(!is_between((11, 11), (0, 0), (10, 10)));
        let far = i64::from(i32::MAX) * 100_000;
        assert!(!is_between((0, 1), (-far, -far), (far, far)));
    }

    fn check(sheets: &[(&str, Vec<u8>)], work: &Work<'_>) -> Result<(), String> {
        let folder = tempfile::tempdir().unwrap();
        let mut text = "[Design]\nHierarchyMode=2\n".to_string();
        for (n, (name, bytes)) in (1..).zip(sheets) {
            std::fs::write(folder.path().join(name), bytes).unwrap();
            text += &format!("[Document{n}]\nDocumentPath={name}\n");
        }
        let project = folder.path().join("a.PrjPcb");
        std::fs::write(&project, text).unwrap();
        let read = crate::altium_tree::read_tree(&project, work);
        read.map(|_| ()).map_err(|e| e.to_string())
    }

    #[test]
    fn what_needs_more_than_two_things_is_refused_too() {
        for form in forms() {
            let folder = tempfile::tempdir().unwrap();
            form.project.write(folder.path());
            let got = accepts(&folder.path().join("main.PrjPcb"));
            assert_eq!(got.is_ok(), form.right, "{}: {got:?}", form.name);
        }
    }

    /// A bus over a harness connector's box is only drawn there.
    #[test]
    fn a_bus_across_a_harness_connector_meets_nothing() {
        let with = |points: &str| {
            let mut d = Drawing::new();
            d.add(format!("RECORD=26|LocationCount=2|{points}"));
            // The box goes from 900, 840 to 960, 900, with the entry at 900, 890.
            let sheet = with_harness(&d, "CLK|DistanceFromTop=1");
            check(
                &[("a.SchDoc", sheet)],
                &Work::new(&crate::Cancel::default()),
            )
        };
        assert_eq!(with("X1=850|Y1=870|X2=1000|Y2=870"), Ok(()));
        let e = with("X1=850|Y1=890|X2=1000|Y2=890").unwrap_err();
        assert!(e.contains("a bus that meets the harness entry CLK"), "{e}");
        let e = with("X1=850|Y1=840|X2=950|Y2=940").unwrap_err();
        assert!(
            e.contains("a bus that meets the harness entry CLK"),
            "slanted: {e}"
        );
    }

    #[test]
    fn names_that_only_look_alike_are_refused() {
        let cancel = crate::Cancel::default();
        let work = &Work::new(&cancel);
        let port = |name: &str| format!("RECORD=18|Name={name}|Width=10");
        let below = |entry: &str, name: &str| {
            let (mut top, mut low) = (Drawing::new(), Drawing::new());
            let at = top.sub("U_LOW", "LOWA", "low.SchDoc");
            top.add(format!("RECORD=16|OwnerIndex={at}|Name={entry}"));
            low.add(port(name));
            check(
                &[("top.SchDoc", top.bytes()), ("low.SchDoc", low.bytes())],
                work,
            )
        };
        assert_eq!(below("D[0..1]", "D[0..1]"), Ok(()));
        assert_eq!(below("D[0..1]", "E[0..1]"), Ok(()));
        for (entry, name, why) in [
            ("D[0..1]", "d[0..1]", "large and small letters"),
            ("D[0..1]", "D[1..0]", "some of the same nets"),
            ("D[0..1]", "D1", "some of the same nets"),
            ("D1", "D[0..1]", "some of the same nets"),
            ("U|HarnessType=A", "U|HarnessType=B", "another harness type"),
            ("U |HarnessType=A", "U|HarnessType=A", "a blank at an end"),
        ] {
            let e = below(entry, name).unwrap_err();
            assert!(
                e.contains(why) && e.contains("the sheet entry") && e.contains("top.SchDoc at"),
                "{e}"
            );
        }
    }

    /// Few lines can meet very often.
    #[test]
    fn what_can_meet_is_limited() {
        let cancel = crate::Cancel::default();
        let mut d = Drawing::new();
        for n in 0..1500 {
            d.add(format!("RECORD=26|LocationCount=2|X1={n}|X2=9000"));
        }
        let sheets = [("a.SchDoc", d.bytes())];
        // Neither the time nor the memory for it.
        for (steps, text, why) in [
            (1_000_000, 1_000_000_000, "far too much"),
            (1_000_000_000, 10_000, "too much text"),
        ] {
            let e = check(&sheets, &Work::with(&cancel, steps, text)).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        // Many things and many lines at one point, where each of the lines has all of them.
        for things in ["RECORD=25|Text=D", "RECORD=37|Corner.X=-9999|Corner.Y="] {
            let mut d = Drawing::new();
            for n in 1..=300 {
                d.add(format!(
                    "RECORD=27|LocationCount=2|X1=-{n}|Y1=-9000|X2={n}|Y2=9000"
                ));
                d.add(format!("{things}{n}"));
            }
            d.add("RECORD=26|LocationCount=2|X1=5000|X2=9000");
            let sheets = [("a.SchDoc", d.bytes())];
            let e = check(&sheets, &Work::with(&cancel, 1_000_000_000, 1_000_000)).unwrap_err();
            assert!(e.contains("too much text"), "{e}");
        }
        // Every entry of a harness against every connector on a line, and against every line.
        let mut later: Vec<String> = Vec::new();
        for _ in 0..500 {
            later.push("RECORD=215|XSize=60|YSize=60".into());
            later.push(format!("RECORD=217|OwnerIndex={}|Text=U", later.len() - 1));
        }
        let owner = later.len();
        later.push("RECORD=215|XSize=60|YSize=60|Location.X=500".into());
        later.push(format!("RECORD=217|OwnerIndex={owner}|Text=U"));
        for n in 0..500 {
            later.push(format!(
                "RECORD=216|OwnerIndex={owner}|Name=E{n}|DistanceFromTop={}",
                n + 1
            ));
        }
        later.push("RECORD=218|LocationCount=2|X1=-500".into());
        let sheets = [("a.SchDoc", with_later(&Drawing::new(), &later))];
        let e = check(&sheets, &Work::with(&cancel, 1_000_000, 1_000_000)).unwrap_err();
        assert!(e.contains("far too much"), "{e}");
        let mut d = Drawing::new();
        for n in 0..100 {
            d.add(format!("RECORD=25|Text=D{n}X[0..1023]|Location.X={n}"));
        }
        let sheets = [("a.SchDoc", d.bytes())];
        let e = check(&sheets, &Work::with(&cancel, 1_000_000, 100_000)).unwrap_err();
        assert!(e.contains("too much text"), "{e}");
    }
}
