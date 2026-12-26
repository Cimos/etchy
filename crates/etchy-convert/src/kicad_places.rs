//! Where everything is that connects pins on a KiCad sheet.
//!
//! KiCad's netlist has no places, so they are read from the sheet files. Nothing here
//! changes the netlist: `etchy_circuit::trace` compares these places with it, and a sheet
//! that does not agree gets no marks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use etchy_circuit::{
    Circuit, NameKind, PlacedName, PlacedPin, PlacedSheet, PlacedSymbol, Point, Sheet,
};
use etchy_kicad::{parse_tree, Limits, Node};

use crate::sheets::{
    head, is_power_symbol, lists, number, properties, property, value, Scope, SheetTree,
    SHEET_NAMES,
};
use crate::variables::Variables;
use crate::ConvertError;

/// KiCad keeps schematics in steps of 100 nm and rounds what a file says to that.
const UNITS_PER_MM: i64 = 10_000;

/// All sheets together, each counted once for every use.
const MAX_ITEMS: usize = 5_000_000;

/// One use of a sheet, as far as its file does not say it.
#[derive(Debug)]
pub(crate) struct Use {
    /// The ids of the root and of every sheet on the way.
    pub id_path: String,
    pub file: PathBuf,
    /// Made of sheet names. KiCad writes it before the names of local nets.
    pub shown: String,
    /// Designator and unit of each symbol, by the symbol's id.
    pub symbols: BTreeMap<String, (String, u64)>,
    pub scope: Arc<Scope>,
}

/// Every use of every sheet with what is on it.
pub(crate) fn places(
    tree: &SheetTree,
    circuit: &Circuit,
    trims_names: bool,
) -> Result<Vec<Sheet>, ConvertError> {
    let mut numbers: Numbers = HashMap::new();
    for pin in circuit.nets().values().flat_map(|net| &net.pins) {
        numbers.entry(&pin.part).or_default().insert(&pin.number);
    }
    let variables = Variables::new(&tree.variables);
    let mut files: HashMap<&PathBuf, Drawn> = HashMap::new();
    let mut left = MAX_ITEMS;
    let mut bus_text = MAX_BUS_TEXT;
    let mut out = Vec::new();
    // KiCad 10 has the names for bus lines in the project, and those before it in any of
    // the sheets. They hold for all of them.
    let project = tree.project.as_ref();
    let listed = project.and_then(|p| p.pointer("/schematic/bus_aliases")?.as_object());
    let mut aliases: Aliases = (listed.into_iter().flatten())
        .map(|(name, lines)| {
            let lines = lines.as_array().into_iter().flatten();
            let lines = lines.filter_map(|line| Some(line.as_str()?.to_string()));
            (name.clone(), lines.collect())
        })
        .collect();
    for used in &tree.uses {
        if !files.contains_key(&used.file) {
            let bytes = tree.contents.get(&used.file);
            let root = bytes.and_then(|bytes| parse_tree(bytes, Limits::default()).ok());
            // It was read before, so this can't be.
            let missing = || ConvertError::Design(format!("{} was not read", used.file.display()));
            let drawn = Drawn::read(&root.ok_or_else(missing)?);
            aliases.extend(drawn.aliases.clone());
            files.insert(&used.file, drawn);
        }
    }
    for used in &tree.uses {
        let drawn = &files[&used.file];
        left = left.checked_sub(drawn.items).ok_or_else(|| {
            ConvertError::Design(format!(
                "the sheets have over {MAX_ITEMS} pins and wires, more than etchy marks"
            ))
        })?;
        let mut sheet = drawn.at(used, &variables, &aliases, &mut bus_text)?;
        for symbol in &mut sheet.symbols {
            if let Some(own) = numbers.get(symbol.part.as_str()) {
                let pins = std::mem::take(&mut symbol.pins).into_iter();
                symbol.pins = pins.flat_map(|pin| as_in_netlist(pin, own)).collect();
            }
        }
        // As the names of nets have them. A slash in a name is spelled out until here.
        let name = |name: &str| match trims_names {
            true => plain(name.trim()),
            false => plain(name),
        };
        let parts: Vec<String> = used.shown.split('/').map(name).collect();
        sheet.prefix = parts.join("/");
        if let Some(own) = parts.iter().rfind(|part| !part.is_empty()) {
            sheet.name.clone_from(own);
        }
        for below in &mut sheet.sub_sheets {
            below.name = name(&below.name);
        }
        out.push(sheet);
    }
    Ok(out)
}

/// The pins of each part that are on a net, by their numbers.
type Numbers<'a> = HashMap<&'a str, BTreeSet<&'a str>>;

/// The pin under the numbers that the netlist has for it. KiCad 10 makes several pins of one
/// with the number `[1-3,5]`, and older files have `~` for no number.
fn as_in_netlist(pin: PlacedPin, own: &BTreeSet<&str>) -> Vec<PlacedPin> {
    let number = pin.number.as_str();
    if own.contains(number) {
        return vec![pin];
    }
    let mut numbers = match number {
        "~" => vec![String::new()],
        _ => stacked(number),
    };
    numbers.retain(|number| own.contains(number.as_str()));
    if numbers.is_empty() {
        return vec![pin];
    }
    let with = |number| PlacedPin {
        number,
        ..pin.clone()
    };
    numbers.into_iter().map(with).collect()
}

/// `[1,A3-A5]` is 1, A3, A4 and A5. Anything else is one number and gives nothing.
fn stacked(text: &str) -> Vec<String> {
    /// More pins than any part has.
    const MOST: u64 = 10_000;
    let mut out = BTreeSet::new();
    let inner = text.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
    let mut left = MOST;
    for piece in inner.unwrap_or_default().split(',').map(str::trim) {
        let split = |end: &str| {
            let end = end.trim();
            let letters = end.trim_end_matches(|c: char| c.is_ascii_digit());
            let number: u64 = end[letters.len()..].parse().ok()?;
            Some((letters.to_string(), number))
        };
        let range = piece.split_once('-');
        match range.and_then(|(a, b)| Some((split(a)?, split(b)?))) {
            Some(((letters, from), (same, to))) if letters == same && from <= to => {
                let Some(rest) = left.checked_sub(to - from) else {
                    return vec![];
                };
                left = rest;
                out.extend((from..=to).map(|n| format!("{letters}{n}")));
            }
            _ if piece.is_empty() => {}
            _ => {
                out.insert(piece.to_string());
            }
        }
    }
    out.into_iter().collect()
}

/// Names for several bus lines, with what they stand for.
type Aliases = BTreeMap<String, Vec<String>>;

/// What is on one sheet file, the same for every use.
struct Drawn {
    page: Option<(f64, f64)>,
    wires: Vec<Vec<Point>>,
    junctions: Vec<Point>,
    names: Vec<PlacedName>,
    symbols: Vec<DrawnSymbol>,
    sub_sheets: Vec<PlacedSheet>,
    aliases: Aliases,
    items: usize,
}

struct DrawnSymbol {
    uuid: String,
    place: Placing,
    /// The name of a power symbol, which is no part.
    power: Option<(String, NameKind)>,
    library: Option<Arc<Library>>,
    body: u64,
    /// Where the file has no record for this use.
    unit: u64,
}

/// A symbol as its library has it.
#[derive(Default)]
struct Library {
    bodies: Vec<Body>,
}

/// One drawing of a library symbol. Unit 0 belongs to every unit, and style 0 to both.
struct Body {
    unit: u64,
    style: u64,
    pins: Vec<PlacedPin>,
    /// Where a power symbol names the net. A flag such as `PWR_FLAG` only gives power and
    /// names nothing, though it is a power symbol too.
    takes_power: Vec<Point>,
    /// Every point that its lines and shapes have.
    outline: Vec<Point>,
}

/// How a symbol is put on its sheet.
#[derive(Clone, Copy)]
struct Placing {
    at: Point,
    /// In quarter turns.
    turns: i64,
    /// `(mirror x)` turns it upside down and `(mirror y)` left to right.
    mirror_x: bool,
    mirror_y: bool,
}

impl Placing {
    fn read(node: &Node) -> Option<Self> {
        let at = point(node, "at")?;
        let angle = lists(node, "at").next()?.as_list()?.get(3);
        let angle: f64 = angle.map_or(Some(0.0), |a| a.text()?.parse().ok())?;
        let turns = (angle / 90.0).round();
        // KiCad has no other angles for a symbol.
        if (turns * 90.0 - angle).abs() > 1e-6 {
            return None;
        }
        let mirror = value(node, "mirror").unwrap_or_default();
        Some(Self {
            at,
            turns: (turns as i64).rem_euclid(4),
            mirror_x: mirror.contains('x'),
            mirror_y: mirror.contains('y'),
        })
    }

    /// From the library, where up is positive, to the sheet, where down is.
    fn place(&self, (x, y): Point) -> Point {
        let (x, y) = (x, -y);
        let (x, y) = match self.turns {
            0 => (x, y),
            1 => (y, -x),
            2 => (-x, -y),
            _ => (-y, x),
        };
        let x = if self.mirror_y { -x } else { x };
        let y = if self.mirror_x { -y } else { y };
        (self.at.0 + x, self.at.1 + y)
    }
}

impl Drawn {
    fn read(root: &Node) -> Self {
        let mut drawn = Self {
            page: page(root),
            wires: vec![],
            junctions: vec![],
            names: vec![],
            symbols: vec![],
            sub_sheets: vec![],
            aliases: BTreeMap::new(),
            items: 0,
        };
        let mut libraries: HashMap<&str, (Arc<Library>, Option<NameKind>)> = HashMap::new();
        for node in lists(root, "lib_symbols").flat_map(|n| lists(n, "symbol")) {
            let Some(name) = node.as_list().and_then(|n| n.get(1)?.text()) else {
                continue;
            };
            let power = is_power_symbol(node).then(|| {
                let local = value(node, "power") == Some("local");
                [NameKind::Global, NameKind::Local][usize::from(local)]
            });
            libraries.insert(name, (Arc::new(Library::read(node)), power));
        }
        for node in root.as_list().unwrap_or_default() {
            match head(node) {
                Some("wire") => {
                    let points = lists(node, "pts").flat_map(|n| lists(n, "xy"));
                    let points: Option<Vec<Point>> = points.map(|xy| pair(xy, 1)).collect();
                    drawn.wires.extend(points.filter(|p| p.len() > 1));
                }
                Some("junction") => drawn.junctions.extend(point(node, "at")),
                Some(label @ ("label" | "global_label" | "hierarchical_label")) => {
                    let text = node.as_list().and_then(|n| n.get(1)?.text());
                    if let (Some(text), Some(at)) = (text, point(node, "at")) {
                        let kind = match label {
                            "label" => NameKind::Local,
                            "global_label" => NameKind::Global,
                            _ => NameKind::Port,
                        };
                        drawn.name(text, at, kind, "");
                    }
                }
                Some("sheet") => drawn.sheet(node),
                Some("bus_alias") => {
                    let name = node.as_list().and_then(|n| n.get(1)?.text());
                    let members = lists(node, "members").filter_map(Node::as_list);
                    let members = members.flat_map(|m| m.iter().skip(1).filter_map(Node::text));
                    let members = members.map(String::from).collect();
                    drawn.aliases.extend(name.map(|n| (n.into(), members)));
                }
                Some("symbol") => {
                    let Some(place) = Placing::read(node) else {
                        continue;
                    };
                    let entry = value(node, "lib_name").or(value(node, "lib_id"));
                    let found = entry.and_then(|name| libraries.get(name));
                    let kind = found.and_then(|(_, power)| *power);
                    let name = || property(node, "Value").unwrap_or_default().to_string();
                    let style = number(node, "body_style").or(number(node, "convert"));
                    drawn.symbols.push(DrawnSymbol {
                        uuid: value(node, "uuid").unwrap_or_default().into(),
                        place,
                        power: kind.map(|kind| (name(), kind)),
                        library: found.map(|(library, _)| library.clone()),
                        body: style.unwrap_or(1),
                        unit: number(node, "unit").unwrap_or(1),
                    });
                }
                _ => {}
            }
        }
        let on_symbols = drawn.symbols.iter().filter_map(|s| s.library.as_ref());
        let on_symbols = on_symbols
            .flat_map(|l| &l.bodies)
            .map(|b| b.pins.len() + b.outline.len() + 1);
        drawn.items = 1
            + drawn.wires.iter().map(Vec::len).sum::<usize>()
            + drawn.junctions.len()
            + drawn.names.len()
            + drawn.sub_sheets.len()
            + on_symbols.sum::<usize>();
        drawn
    }

    /// `below` is the id of the sheet that a sheet pin leads to.
    fn name(&mut self, text: &str, at: Point, kind: NameKind, below: &str) {
        self.names.push(PlacedName {
            text: text.into(),
            at,
            kind,
            leads_to: below.into(),
            in_bus: false,
        });
    }

    fn sheet(&mut self, node: &Node) {
        let (Some(min), Some(size)) = (point(node, "at"), point(node, "size")) else {
            return;
        };
        let mut names = properties(node);
        let name = names.find(|(n, _)| SHEET_NAMES.iter().any(|s| n.eq_ignore_ascii_case(s)));
        let id = value(node, "uuid").unwrap_or_default();
        self.sub_sheets.push(PlacedSheet {
            id: id.into(),
            name: name.map(|(_, name)| name).unwrap_or_default().into(),
            min,
            max: (min.0 + size.0, min.1 + size.1),
        });
        for pin in lists(node, "pin") {
            let text = pin.as_list().and_then(|n| n.get(1)?.text());
            if let (Some(text), Some(at)) = (text, point(pin, "at")) {
                self.name(text, at, NameKind::SheetPin, id);
            }
        }
    }

    /// This sheet as one of its uses has it.
    fn at(
        &self,
        used: &Use,
        variables: &Variables<'_>,
        aliases: &Aliases,
        bus_text: &mut usize,
    ) -> Result<Sheet, ConvertError> {
        let below = |id: &String| format!("{}/{id}", used.id_path);
        let none = BTreeMap::new();
        let mut names = Vec::with_capacity(self.names.len());
        for name in &self.names {
            names.push(PlacedName {
                text: plain(&variables.fill(&name.text, &none, &used.scope)?.text),
                leads_to: match name.kind {
                    NameKind::SheetPin => below(&name.leads_to),
                    _ => String::new(),
                },
                ..name.clone()
            });
        }
        let buses = names.iter().filter(|name| name.kind != NameKind::Local);
        let buses: BTreeSet<&str> = buses.map(|name| name.text.as_str()).collect();
        let lines: BTreeSet<String> = (buses.into_iter())
            .flat_map(|bus| lines_of(bus, aliases, bus_text))
            .collect();
        for name in &mut names {
            name.in_bus = name.kind == NameKind::Local && lines.contains(&name.text);
        }
        let mut symbols = Vec::new();
        for symbol in &self.symbols {
            let known = used.symbols.get(&symbol.uuid);
            let unit = known.map_or(symbol.unit, |(_, unit)| *unit);
            let library = symbol.library.iter();
            let bodies = library.flat_map(|l| &l.bodies).filter(|body| {
                [0, unit].contains(&body.unit) && [0, symbol.body].contains(&body.style)
            });
            let place = |at: &Point| symbol.place.place(*at);
            let pins = bodies.clone().flat_map(|body| &body.pins);
            let pins = pins.map(|pin| PlacedPin {
                at: place(&pin.at),
                ..pin.clone()
            });
            if let Some((name, kind)) = &symbol.power {
                let text = plain(&variables.fill(name, &none, &used.scope)?.text);
                let points = bodies.flat_map(|body| &body.takes_power);
                names.extend(points.map(|at| PlacedName {
                    text: text.clone(),
                    at: place(at),
                    kind: *kind,
                    ..PlacedName::default()
                }));
                continue;
            }
            // A part that the netlist does not have, such as one with a `#` number.
            let Some((part, _)) = known else { continue };
            let pins: Vec<PlacedPin> = pins.collect();
            let outline = bodies.flat_map(|body| &body.outline).map(place);
            let (min, max) = around(outline.chain(pins.iter().map(|pin| pin.at)));
            symbols.push(PlacedSymbol {
                part: part.clone(),
                min: min.unwrap_or(symbol.place.at),
                max: max.unwrap_or(symbol.place.at),
                pins,
            });
        }
        let stem = used.file.file_stem().unwrap_or_default().to_string_lossy();
        let last = used.shown.trim_matches('/').rsplit('/').next();
        Ok(Sheet {
            id: used.id_path.clone(),
            name: match last {
                None | Some("") => stem.into_owned(),
                Some(name) => name.into(),
            },
            prefix: used.shown.clone(),
            page: self.page,
            units_per_mm: UNITS_PER_MM as f64,
            // KiCad puts a junction wherever a wire ends on another.
            ends_join_lines: false,
            kinds_join: true,
            symbols,
            wires: self.wires.clone(),
            junctions: self.junctions.clone(),
            names,
            sub_sheets: (self.sub_sheets.iter())
                .map(|sheet| PlacedSheet {
                    id: below(&sheet.id),
                    ..sheet.clone()
                })
                .collect(),
            note: None,
        })
    }
}

impl Library {
    /// `(symbol "R_0_1" ...)` in `(symbol "Device:R" ...)` is style 1 of every unit.
    fn read(node: &Node) -> Self {
        let mut library = Self::default();
        for body in lists(node, "symbol") {
            let name = body.as_list().and_then(|n| n.get(1)?.text());
            let mut ends = name.unwrap_or_default().rsplitn(3, '_');
            let mut next = || ends.next().and_then(|n| n.parse().ok());
            let (Some(style), Some(unit)) = (next(), next()) else {
                continue;
            };
            library.bodies.push(Body {
                unit,
                style,
                pins: lists(body, "pin").filter_map(pin).collect(),
                takes_power: lists(body, "pin")
                    .filter(|pin| kind_of(pin) == Some("power_in"))
                    .filter_map(|pin| point(pin, "at"))
                    .collect(),
                outline: outline(body),
            });
        }
        library
    }
}

/// `passive`, `power_in` and so on.
fn kind_of(pin: &Node) -> Option<&str> {
    pin.as_list()?.get(1)?.as_atom()
}

fn pin(node: &Node) -> Option<PlacedPin> {
    let items = node.as_list()?;
    // `(hide yes)` since KiCad 8, and the word alone before that.
    let hidden = value(node, "hide") == Some("yes")
        || items.iter().any(|item| item.as_atom() == Some("hide"));
    Some(PlacedPin {
        number: value(node, "number")?.into(),
        at: point(node, "at")?,
        hidden,
        // KiCad puts such a pin on the net that has the name of the pin.
        joins_by_name: hidden && kind_of(node) == Some("power_in"),
    })
}

/// The corners of a symbol's lines and shapes.
fn outline(body: &Node) -> Vec<Point> {
    let mut points = Vec::new();
    for shape in body.as_list().unwrap_or_default() {
        match head(shape) {
            Some("rectangle" | "arc") => {
                let corners = ["start", "mid", "end"];
                points.extend(corners.iter().filter_map(|name| point(shape, name)));
            }
            Some("polyline" | "bezier") => {
                let all = lists(shape, "pts").flat_map(|n| lists(n, "xy"));
                points.extend(all.filter_map(|xy| pair(xy, 1)));
            }
            Some("circle") => {
                let radius = value(shape, "radius").and_then(units);
                if let (Some((x, y)), Some(r)) = (point(shape, "center"), radius) {
                    points.extend([(x - r, y - r), (x + r, y + r)]);
                }
            }
            _ => {}
        }
    }
    points
}

fn around(points: impl Iterator<Item = Point>) -> (Option<Point>, Option<Point>) {
    points.fold((None, None), |(min, max), at| {
        let (low, high) = (min.unwrap_or(at), max.unwrap_or(at));
        (
            Some((low.0.min(at.0), low.1.min(at.1))),
            Some((high.0.max(at.0), high.1.max(at.1))),
        )
    })
}

/// `(name x y)` directly inside `node`.
fn point(node: &Node, name: &str) -> Option<Point> {
    pair(lists(node, name).next()?, 1)
}

fn pair(node: &Node, first: usize) -> Option<Point> {
    let items = node.as_list()?;
    let get = |n: usize| items.get(n)?.text().and_then(units);
    Some((get(first)?, get(first + 1)?))
}

/// Millimetres as KiCad rounds them. The digits are read as they are, since two places
/// have to be equal and not nearly so.
fn units(text: &str) -> Option<i64> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, text),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if !plain(whole) || !plain(part) || digits.len() > 40 || (whole.len() + part.len() == 0) {
        // KiCad writes no other form, but reads one.
        let mm: f64 = text.parse().ok()?;
        let at = (mm * UNITS_PER_MM as f64).round();
        return (at.abs() < 1e15).then_some(at as i64);
    }
    let whole: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let digit = |n: usize| part.as_bytes().get(n).map_or(0, |b| i64::from(b - b'0'));
    let part = (0..4).fold(0, |sum, n| sum * 10 + digit(n)) + i64::from(digit(4) >= 5);
    Some(
        sign * whole
            .checked_mul(UNITS_PER_MM)
            .filter(|w| *w < 1_000_000_000_000_000)?
            .checked_add(part)?,
    )
}

/// A name as KiCad's netlist has it. In a file some characters are spelled out.
fn plain(text: &str) -> String {
    if !text.contains('{') {
        return text.into();
    }
    let spelled = [
        ("{slash}", "/"),
        ("{backslash}", "\\"),
        ("{space}", " "),
        ("{lt}", "<"),
        ("{gt}", ">"),
        ("{colon}", ":"),
        ("{dblquote}", "\""),
    ];
    let mut out = text.to_string();
    for (from, to) in spelled {
        out = out.replace(from, to);
    }
    out
}

/// The names of all bus lines of a design together. A few characters can stand for many
/// long names. Past this the rest are left out, and then fewer pins can be marked.
const MAX_BUS_TEXT: usize = 20_000_000;

/// The names of the lines of a bus: `D[0..2]` is `D0`, `D1` and `D2`, and `USB{DP DM}` is
/// `USB.DP` and `USB.DM`. Anything else is no bus and has none. `left` is how much text may
/// still be made.
fn lines_of(text: &str, aliases: &Aliases, left: &mut usize) -> Vec<String> {
    /// What every line costs besides its name.
    const LINE: usize = 32;
    let mut out = Vec::new();
    // Every line of `member`, each after `before`.
    let mut add = |before: &str, member: &str| {
        let range = member.split_once('[').and_then(|(start, rest)| {
            let (range, end) = rest.split_once(']')?;
            let (a, b) = range.split_once("..")?;
            let (a, b): (usize, usize) = (a.parse().ok()?, b.parse().ok()?);
            Some((start, a.min(b)..=a.max(b), end))
        });
        let count = range
            .as_ref()
            .map_or(1, |(_, r, _)| (r.end() - r.start()).saturating_add(1));
        let each = before.len() + member.len() + LINE;
        let Some(rest) = left.checked_sub(count.saturating_mul(each)) else {
            return;
        };
        *left = rest;
        match range {
            Some((start, range, end)) => {
                out.extend(range.map(|n| format!("{before}{start}{n}{end}")));
            }
            None => out.push(format!("{before}{member}")),
        }
    };
    // `~{RST}` is a name with a line over it.
    let group = text.strip_suffix('}').and_then(|t| t.split_once('{'));
    match group {
        Some((name, members)) if !name.ends_with(['~', '^', '_']) => {
            let dot = if name.is_empty() { "" } else { "." };
            let before = format!("{name}{dot}");
            for member in members.split_whitespace() {
                match aliases.get(member) {
                    Some(lines) => lines.iter().for_each(|line| add(&before, line)),
                    None => add(&before, member),
                }
            }
        }
        _ if text.contains("..") => add("", text),
        _ => {}
    }
    out
}

/// Width and height in mm.
fn page(root: &Node) -> Option<(f64, f64)> {
    let paper = lists(root, "paper").next()?.as_list()?;
    let name = paper.get(1)?.text()?;
    let (w, h) = match name {
        "A5" => (210.0, 148.0),
        "A4" => (297.0, 210.0),
        "A3" => (420.0, 297.0),
        "A2" => (594.0, 420.0),
        "A1" => (841.0, 594.0),
        "A0" => (1189.0, 841.0),
        "A" | "USLetter" => (279.4, 215.9),
        "B" | "USLedger" => (431.8, 279.4),
        "C" => (558.8, 431.8),
        "D" => (863.6, 558.8),
        "E" => (1117.6, 863.6),
        "USLegal" => (355.6, 215.9),
        "User" => {
            let mm = |n: usize| paper.get(n)?.text()?.parse::<f64>().ok();
            return Some((mm(2)?, mm(3)?));
        }
        _ => return None,
    };
    let portrait = paper.iter().any(|n| n.as_atom() == Some("portrait"));
    Some(if portrait { (h, w) } else { (w, h) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KiCad's own netlist confirms these, in `tests/real_kicad.rs`.
    #[test]
    fn stacked_numbers_are_the_pins_of_the_netlist() {
        assert_eq!(stacked("[1-3]"), ["1", "2", "3"]);
        assert_eq!(stacked("[1, 15,A3-A5]"), ["1", "15", "A3", "A4", "A5"]);
        for other in ["1-3", "[1", "[]", "[1-99999999999]", "[1-9000,1-9000]", ""] {
            assert!(stacked(other).is_empty(), "{other}");
        }
        assert_eq!(stacked("[A1-B3]"), ["A1-B3"]);
        let get = |number: &str, own: &[&str]| -> Vec<String> {
            let pin = PlacedPin {
                number: number.into(),
                ..PlacedPin::default()
            };
            let own = own.iter().copied().collect();
            as_in_netlist(pin, &own)
                .into_iter()
                .map(|p| p.number)
                .collect()
        };
        assert_eq!(get("[1-3]", &["1", "2", "3", "4"]), ["1", "2", "3"]);
        // KiCad 9 has it as one pin.
        assert_eq!(get("[1-3]", &["[1-3]", "4"]), ["[1-3]"]);
        assert_eq!(get("~", &["", "1"]), [""]);
        assert_eq!(get("~", &["~"]), ["~"]);
        assert_eq!(get("7", &["1"]), ["7"]);
    }

    #[test]
    fn a_symbol_is_turned_and_then_mirrored() {
        let place = |turns, mirror: &str| {
            let placing = Placing {
                at: (100, 200),
                turns,
                mirror_x: mirror == "x",
                mirror_y: mirror == "y",
            };
            placing.place((-30, 7))
        };
        // Up is positive in the library and negative on the sheet.
        assert_eq!(place(0, ""), (70, 193));
        assert_eq!(place(1, ""), (93, 230));
        assert_eq!(place(2, ""), (130, 207));
        assert_eq!(place(3, ""), (107, 170));
        assert_eq!(place(0, "x"), (70, 207));
        assert_eq!(place(1, "x"), (93, 170));
        assert_eq!(place(0, "y"), (130, 193));
        assert_eq!(place(1, "y"), (107, 230));
    }

    #[test]
    fn lengths_are_rounded_as_kicad_does() {
        for (text, expected) in [
            ("0", Some(0)),
            ("1.27", Some(12_700)),
            ("-1.27", Some(-12_700)),
            ("88.90001", Some(889_000)),
            ("88.90005", Some(889_001)),
            ("-0.00005", Some(-1)),
            (".5", Some(5_000)),
            ("1e1", Some(100_000)),
            ("", None),
            ("-", None),
            ("x", None),
            ("1e300", None),
            ("99999999999999999999", None),
        ] {
            assert_eq!(units(text), expected, "{text}");
        }
    }

    #[test]
    fn a_bus_has_its_lines() {
        let aliases = BTreeMap::from([("SPI".to_string(), vec!["CK".into(), "D[0..1]".into()])]);
        let lines = |text| lines_of(text, &aliases, &mut 10_000).join(" ");
        assert_eq!(lines("AN[0..2]"), "AN0 AN1 AN2");
        assert_eq!(lines("AN[2..1]"), "AN1 AN2");
        assert_eq!(lines("USB{DP DM}"), "USB.DP USB.DM");
        assert_eq!(lines("{SPI}"), "CK D0 D1");
        assert_eq!(lines("X{SPI}"), "X.CK X.D0 X.D1");
        // These are plain names.
        for text in ["CLK", "~{RST}", "V_{REF}", "A[1]", "D[0..99999999999]"] {
            assert_eq!(lines(text), "", "{text}");
        }
    }

    #[test]
    fn a_few_names_can_not_stand_for_endless_text() {
        // An alias can be used many times, and each use costs.
        let long = "x".repeat(1000);
        let aliases = BTreeMap::from([("A".to_string(), vec![format!("{long}[0..99]")])]);
        let bus = format!("{{{}}}", "A ".repeat(1000));
        let mut left = 1_000_000;
        let lines = lines_of(&bus, &aliases, &mut left);
        assert!(lines.iter().map(String::len).sum::<usize>() < 1_000_000);
        assert!(!lines.is_empty() && left < 200_000);
        // The next bus of the design gets only what is left.
        assert!(lines_of(&bus, &aliases, &mut left).is_empty());
    }

    #[test]
    fn spelled_out_characters_are_put_back() {
        assert_eq!(plain("VPP{slash}MCLR"), "VPP/MCLR");
        assert_eq!(plain("~{RST}"), "~{RST}");
    }
}
