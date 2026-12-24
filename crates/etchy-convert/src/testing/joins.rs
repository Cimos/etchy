//! Drawings of every two things that can meet in an Altium schematic, to see which of them
//! altium_monkey joins.
//!
//! Each side of a meeting leads to pins of its own, by a way that has nothing else in
//! common with the other side: other names, on other sheets where that is possible. So
//! if the pins of both sides are on one net, it is because of the meeting.

use super::{stream, MAIN};
use crate::altium_joins::{Kind, Place, TABLE};

/// What is carried from one side to the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    One,
    Bus,
    Harness,
}

/// What a side carries if the other side leaves it open.
fn own_load(kind: Kind) -> Option<Load> {
    use Kind::*;
    match kind {
        BusEnd | BusMiddle | RangeLabel | RangePort | RangeEntry | RangeHarnessEntry
        | RangeOffSheet => Some(Load::Bus),
        HarnessEnd | HarnessMiddle | Connector | HarnessPort | HarnessSheetEntry
        | NestedHarnessEntry => Some(Load::Harness),
        BusEntry | NamedWire | NamedWireMiddle | Wire | WireMiddle | Pin | Label | PowerPort
        | OffSheet | Port | SheetEntry | HarnessEntry | Junction => None,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    main: Vec<String>,
    later: Vec<String>,
    /// How many things are placed at the side, to keep them apart.
    placed: i32,
    /// How far everything on it is off the grid, in hundred-thousandths of it.
    pub(super) off: u32,
}

/// One small project.
#[derive(Clone, Debug)]
pub struct Case {
    pub place: Place,
    pub a: Kind,
    pub b: Kind,
    /// Both ways round, and in each of the scopes it is for.
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub mode: u8,
    /// Whether ports of one name join its sheets, and not sheet entries.
    pub by_ports: bool,
    pub pages: Vec<(String, Page)>,
    /// The pins of each side. The first of one belongs to the first of the other. A `*` is
    /// for what the tool adds to the name of a part in a channel.
    pub pins: [Vec<String>; 2],
}

type Point = (i32, i32);

fn harness_type(name: &str) -> String {
    match name.is_empty() {
        true => String::new(),
        false => format!("|HarnessType={name}"),
    }
}

/// The harness type of a kind that has one.
fn type_of(kind: Kind) -> &'static str {
    match kind {
        Kind::HarnessPort | Kind::HarnessSheetEntry | Kind::NestedHarnessEntry => "U",
        _ => "",
    }
}

/// Draws one project. Every record gets an id of its own.
#[derive(Clone)]
pub(super) struct Draw {
    pub pages: Vec<(String, Page)>,
    ids: usize,
    /// The range that side `B` has. Side `A` always has `[0..1]`.
    range: [i32; 2],
    /// Whether ports of one name join sheets here, and not sheet entries.
    pub flat: bool,
}

/// Which way a side goes from the meeting: to the left or to the right.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Left,
    Right,
}

impl Way {
    fn x(self) -> i32 {
        match self {
            Self::Left => -1,
            Self::Right => 1,
        }
    }
    fn back(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

impl Draw {
    /// One page to start with, in a project of this scope.
    fn on(flat: bool) -> Self {
        let mut draw = Self::new(&["mid"]);
        draw.flat = flat;
        draw
    }

    pub fn new(pages: &[&str]) -> Self {
        let page = |name: &&str| {
            let mut page = Page::default();
            page.main.push("RECORD=31|UniqueID=SHEETAAA".into());
            (format!("{name}.SchDoc"), page)
        };
        Self {
            pages: pages.iter().map(page).collect(),
            ids: 0,
            range: [0, 1],
            flat: false,
        }
    }

    fn range_of(&self, names: &str) -> [i32; 2] {
        match names {
            "A" => [0, 1],
            _ => self.range,
        }
    }

    fn range(&self, names: &str) -> String {
        let [first, last] = self.range_of(names);
        format!("{names}[{first}..{last}]")
    }

    /// Entries are at a full distance from the top of a box or at half of one. Both are
    /// drawn, in turns.
    fn half(&self) -> (i32, &'static str) {
        match self.ids % 2 {
            0 => (0, ""),
            _ => (5, "|DistanceFromTop_Frac1=500000"),
        }
    }

    fn id(&mut self) -> String {
        self.ids += 1;
        format!("Z{:07}", self.ids)
    }

    pub fn page(&mut self, name: &str) -> &mut Page {
        let file = format!("{name}.SchDoc");
        if !self.pages.iter().any(|(n, _)| *n == file) {
            let mut page = Page::default();
            page.main.push("RECORD=31|UniqueID=SHEETAAA".into());
            self.pages.push((file.clone(), page));
        }
        let found = self.pages.iter_mut().find(|(n, _)| *n == file);
        &mut found.unwrap().1
    }

    fn add(&mut self, page: &str, record: String) -> usize {
        let record = format!("{record}|UniqueID={}", self.id());
        let page = self.page(page);
        page.main.push(record);
        page.main.len() - 1
    }

    fn later(&mut self, page: &str, record: String) -> usize {
        let record = format!("{record}|UniqueID={}", self.id());
        let page = self.page(page);
        page.later.push(record);
        page.later.len() - 1
    }

    /// The id that the next record gets.
    pub fn next_id(&self) -> String {
        format!("Z{:07}", self.ids + 1)
    }

    pub fn power(&mut self, page: &str, at: Point, text: &str) {
        self.at(page, 17, at, &format!("Style=2|ShowNetName=T|Text={text}"));
    }

    /// A sheet symbol from its left side, top and bottom, with entries on the left by name,
    /// harness type and height.
    pub fn box_with(
        &mut self,
        page: &str,
        (left, top, bottom): (i32, i32, i32),
        entries: &[(String, &str, i32)],
        symbol: &str,
        child: &str,
    ) {
        let height = top - bottom;
        let own = self.add(
            page,
            format!(
                "RECORD=15|Location.X={left}|Location.Y={top}|XSize=100|YSize={height}|IsSolid=T|\
                 SymbolType=Normal"
            ),
        );
        for (name, harness, y) in entries {
            let kind = harness_type(harness);
            let far = (top - y) / 10;
            self.add(
                page,
                format!(
                    "RECORD=16|OwnerIndex={own}|OwnerPartId=-1|DistanceFromTop={far}|IOType=3|\
                     Name={name}{kind}"
                ),
            );
        }
        self.add(page, format!("RECORD=32|OwnerIndex={own}|Text={symbol}"));
        self.add(
            page,
            format!("RECORD=33|OwnerIndex={own}|Text={child}.SchDoc"),
        );
    }

    /// A free place on a page, far from everything else.
    fn free(&mut self, page: &str) -> Point {
        let page = self.page(page);
        page.placed += 1;
        (3000, -page.placed * 400)
    }

    pub fn line(&mut self, page: &str, kind: u16, points: &[Point]) {
        let mut record = format!("RECORD={kind}|LineWidth=1|LocationCount={}", points.len());
        for (n, (x, y)) in (1..).zip(points) {
            record += &format!("|X{n}={x}|Y{n}={y}");
        }
        match kind {
            218 => self.later(page, record),
            _ => self.add(page, record),
        };
    }

    fn at(&mut self, page: &str, kind: u16, (x, y): Point, more: &str) {
        self.add(
            page,
            format!("RECORD={kind}|Location.X={x}|Location.Y={y}|{more}"),
        );
    }

    pub fn label(&mut self, page: &str, at: Point, text: &str) {
        self.at(page, 25, at, &format!("Text={text}"));
    }

    /// A part whose pin 1 is at this point.
    pub fn pin(&mut self, page: &str, at: Point, way: Way, name: &str) -> String {
        let (x, y) = at;
        let part = self.add(
            page,
            format!(
                "RECORD=1|LibReference=R|PartCount=2|DisplayModeCount=1|CurrentPartId=1|\
                 Location.X={x}|Location.Y={y}"
            ),
        );
        self.add(
            page,
            format!("RECORD=34|OwnerIndex={part}|Text={name}|Name=Designator"),
        );
        // The pin points back to where it is met.
        let bits = if way == Way::Right { 34 } else { 32 };
        let from = x + 10 * way.x();
        self.add(
            page,
            format!(
                "RECORD=2|OwnerIndex={part}|OwnerPartId=1|FormalType=1|Electrical=4|\
                 PinConglomerate={bits}|PinLength=10|Location.X={from}|Location.Y={y}|Name=1|\
                 Designator=1"
            ),
        );
        format!("{name}.1")
    }

    pub fn port(&mut self, page: &str, at: Point, way: Way, name: &str, harness: &str) {
        let left = if way == Way::Left { at.0 - 50 } else { at.0 };
        let kind = harness_type(harness);
        let more = format!("IOType=3|Width=50|Height=10|Name={name}{kind}");
        self.at(page, 18, (left, at.1), &more);
    }

    /// A sheet symbol for `child` with one entry at this point.
    fn entry(&mut self, page: &str, at: Point, way: Way, name: &str, harness: &str, child: &str) {
        if self.flat {
            return self.port(page, at, way, name, harness);
        }
        self.entry_of(page, at, way, name, harness, child, &format!("U_{child}"));
    }

    #[allow(clippy::too_many_arguments)]
    fn entry_of(
        &mut self,
        page: &str,
        at: Point,
        way: Way,
        name: &str,
        harness: &str,
        child: &str,
        symbol: &str,
    ) {
        let left = if way == Way::Left { at.0 - 100 } else { at.0 };
        let (half, half_text) = self.half();
        let record = format!(
            "RECORD=15|Location.X={left}|Location.Y={}|XSize=100|YSize=40|IsSolid=T|\
             SymbolType=Normal",
            at.1 + 20 + half
        );
        let own = self.add(page, record);
        let side = if way == Way::Left { "|Side=1" } else { "" };
        let kind = harness_type(harness);
        self.add(
            page,
            format!(
                "RECORD=16|OwnerIndex={own}|OwnerPartId=-1{side}|DistanceFromTop=2{half_text}|IOType=3|\
                 Name={name}{kind}"
            ),
        );
        self.add(page, format!("RECORD=32|OwnerIndex={own}|Text={symbol}"));
        self.add(
            page,
            format!("RECORD=33|OwnerIndex={own}|Text={child}.SchDoc"),
        );
    }

    /// A harness connector. `main` is where the harness goes on, and the entries are 60 to
    /// the other side of it, from `main` down. Returns the points of the entries.
    pub fn connector(
        &mut self,
        page: &str,
        main: Point,
        way: Way,
        entries: &[(&str, &str)],
        own_type: &str,
    ) -> Vec<Point> {
        // `way` is where the entries are from the main point.
        let left = if way == Way::Left {
            main.0 - 60
        } else {
            main.0
        };
        let (half, half_text) = self.half();
        let top = main.1 + 10 + half;
        let height = 20 * entries.len() as i32 + 20;
        let side = if way == Way::Left {
            "|HarnessConnectorSide=1"
        } else {
            ""
        };
        let own = self.later(
            page,
            format!(
                "RECORD=215|OwnerPartId=-1|Location.X={left}|Location.Y={top}|XSize=60|\
                 YSize={height}|LineWidth=1|PrimaryConnectionPosition={}{side}",
                10 + half
            ),
        );
        let mut points = Vec::new();
        for (n, (name, kind)) in (0..).zip(entries) {
            let down = 1 + 2 * n;
            let side = if way == Way::Right { "|Side=1" } else { "" };
            let kind = harness_type(kind);
            self.later(
                page,
                format!(
                    "RECORD=216|OwnerIndex={own}|OwnerIndexAdditionalList=T|OwnerPartId=-1{side}|\
                     DistanceFromTop={down}{half_text}|Name={name}{kind}"
                ),
            );
            points.push((main.0 + 60 * way.x(), top - half - 10 * down));
        }
        self.later(
            page,
            format!(
                "RECORD=217|OwnerIndex={own}|OwnerIndexAdditionalList=T|OwnerPartId=-1|\
                 Location.X={left}|Location.Y={top}|Text={own_type}"
            ),
        );
        points
    }

    /// The pins of a load, from this point on. It starts with a line of the load's own kind.
    fn source(&mut self, page: &str, at: Point, way: Way, load: Load, names: &str) -> Vec<String> {
        let far = |x: i32, y: i32| (at.0 + x * way.x(), at.1 + y);
        match load {
            Load::One => {
                self.line(page, 27, &[at, far(60, 0)]);
                vec![self.pin(page, far(60, 0), way, &format!("{names}0"))]
            }
            // A bus has one name at most, so where the two sides meet it has none of its own.
            Load::Bus if page == "mid" => {
                self.line(page, 26, &[at, far(200, 0)]);
                let (below, range) = (format!("{names}bus"), self.range(names));
                self.entry(page, far(200, 0), way, &range, "", &below);
                self.port(&below, (500, 500), Way::Left, &range, "");
                self.source(&below, (500, 500), Way::Right, load, names)
            }
            Load::Bus => {
                self.line(page, 26, &[at, far(100, 0), far(100, -80)]);
                self.label(page, far(50, 0), &self.range(names));
                self.members(page, far(100, -30), way, names)
            }
            Load::Harness => {
                self.line(page, 218, &[at, far(60, 0)]);
                self.harness(page, far(60, 0), way, names)
            }
        }
    }

    /// Two wires with their labels, at a bus that goes down from above this point.
    fn members(&mut self, page: &str, at: Point, way: Way, names: &str) -> Vec<String> {
        let mut pins = Vec::new();
        for (n, member) in (0..).zip(self.range_of(names)) {
            let y = at.1 - 30 * n;
            let from = (at.0, y);
            let to = (at.0 + 10 * way.x(), y - 10);
            let end = (to.0 + 60 * way.x(), to.1);
            self.bus_entry(page, from, to);
            self.line(page, 27, &[to, end]);
            self.label(
                page,
                (to.0 + 30 * way.x(), to.1),
                &format!("{names}{member}"),
            );
            pins.push(self.pin(page, end, way, &format!("{names}{n}")));
        }
        pins
    }

    /// Gives the parts of these pins, the last ones drawn on the page, another name.
    fn rename_pins(&mut self, page: &str, pins: &[String], names: &str) -> Vec<String> {
        let page = self.page(page);
        let mut out = Vec::new();
        for (n, pin) in pins.iter().enumerate() {
            let name = pin.strip_suffix(".1").unwrap();
            let from = format!("Text={name}|Name=Designator");
            let mut records = page.main.iter_mut().rev();
            let record = records.find(|r| r.contains(&from)).unwrap();
            *record = record.replace(&from, &format!("Text={names}{n}|Name=Designator"));
            out.push(format!("{names}{n}.1"));
        }
        out
    }

    pub fn bus_entry(&mut self, page: &str, a: Point, b: Point) {
        self.at(
            page,
            37,
            a,
            &format!("Corner.X={}|Corner.Y={}|LineWidth=1", b.0, b.1),
        );
    }

    /// A connector with its main point here, and a pin on each of two entries.
    fn harness(&mut self, page: &str, at: Point, way: Way, names: &str) -> Vec<String> {
        let ends = self.connector(page, at, way, &[("X", ""), ("Y", "")], "U");
        let mut pins = Vec::new();
        for (n, end) in ends.into_iter().enumerate() {
            let far = (end.0 + 40 * way.x(), end.1);
            self.line(page, 27, &[end, far]);
            pins.push(self.pin(page, far, way, &format!("{names}{n}")));
        }
        pins
    }

    /// One side of a meeting at a point: a thing of this kind, and behind it the pins.
    fn side(
        &mut self,
        page: &str,
        at: Point,
        way: Way,
        kind: Kind,
        load: Load,
        names: &str,
    ) -> Vec<String> {
        use Kind::*;
        let far = |x: i32, y: i32| (at.0 + x * way.x(), at.1 + y);
        let range = self.range(names);
        let one = format!("{names}N");
        match kind {
            Pin => vec![self.pin(page, at, way, &format!("{names}0"))],
            Wire if load == Load::One => self.source(page, at, way, load, names),
            Wire | NamedWire | WireMiddle | NamedWireMiddle => {
                if matches!(kind, NamedWire | NamedWireMiddle) {
                    self.label(page, far(30, 0), &one);
                }
                if matches!(kind, WireMiddle | NamedWireMiddle) {
                    self.line(page, 27, &[(at.0, at.1 - 40), (at.0, at.1 + 40)]);
                }
                self.line(page, 27, &[at, far(60, 0)]);
                match load {
                    Load::One => vec![self.pin(page, far(60, 0), way, &format!("{names}0"))],
                    _ => self.source(page, far(60, 0), way, load, names),
                }
            }
            BusEnd | HarnessEnd => self.source(page, at, way, load, names),
            BusMiddle | HarnessMiddle => {
                let line = if kind == BusMiddle { 26 } else { 218 };
                self.line(page, line, &[(at.0, at.1 - 60), (at.0, at.1 + 60)]);
                self.source(page, (at.0, at.1 + 60), way, load, names)
            }
            Connector => self.harness(page, at, way, names),
            Label | RangeLabel | PowerPort => {
                let text = if kind == RangeLabel { &range } else { &one };
                let other = self.free(page);
                for point in [at, other] {
                    match kind {
                        PowerPort => self.at(
                            page,
                            17,
                            point,
                            &format!("Style=2|ShowNetName=T|Text={text}"),
                        ),
                        _ => self.label(page, point, text),
                    }
                }
                self.source(page, other, Way::Right, load, names)
            }
            OffSheet | RangeOffSheet => {
                let text = if kind == RangeOffSheet { &range } else { &one };
                let more = format!("Style=2|ShowNetName=T|Text={text}|IsCrossSheetConnector=T");
                let below = format!("{names}off");
                self.at(page, 17, at, &more);
                self.at(&below, 17, (500, 500), &more);
                self.source(&below, (500, 500), Way::Right, load, names)
            }
            Port | RangePort | HarnessPort => {
                let text = if kind == RangePort { &range } else { &one };
                let typed = type_of(kind);
                self.port(page, at, way, text, typed);
                let other = self.free("top");
                self.port_above(page, other, text, typed);
                self.source("top", other, Way::Right, load, names)
            }
            SheetEntry | RangeEntry | HarnessSheetEntry => {
                let text = if kind == RangeEntry { &range } else { &one };
                let typed = type_of(kind);
                let below = format!("{names}low");
                self.entry(page, at, way, text, typed, &below);
                self.port(&below, (500, 500), Way::Left, text, typed);
                self.source(&below, (500, 500), Way::Right, load, names)
            }
            HarnessEntry | RangeHarnessEntry | NestedHarnessEntry => {
                let text = if kind == RangeHarnessEntry {
                    &range
                } else {
                    &one
                };
                let typed = type_of(kind);
                // The entry is at the meeting, so the main point is on the far side.
                let main = far(60, 0);
                let below = format!("{names}low");
                self.connector(page, main, way.back(), &[(text, typed)], "W");
                self.line(page, 218, &[main, far(120, 0)]);
                self.entry(page, far(120, 0), way, &one, "W", &below);
                self.port(&below, (500, 500), Way::Left, &one, "W");
                self.line(&below, 218, &[(500, 500), (560, 500)]);
                let ends = self.connector(&below, (560, 500), Way::Right, &[(text, typed)], "W");
                self.source(&below, ends[0], Way::Right, load, names)
            }
            BusEntry | Junction => Vec::new(),
        }
    }

    /// The entry on the top sheet for a port of `page`. All its entries are on one symbol
    /// each, which would be several uses of the page, so there is only one of them.
    fn port_above(&mut self, page: &str, at: Point, name: &str, typed: &str) {
        if self.flat {
            return self.port("top", at, Way::Left, name, typed);
        }
        let file = format!("Text={page}.SchDoc");
        let top = self.page("top");
        let symbol = top.main.iter().position(|r| r.contains(&file));
        let kind = harness_type(typed);
        match symbol {
            None => self.entry("top", at, Way::Left, name, typed, page),
            Some(file) => {
                // The symbol is three records before its file: itself, an entry, its name.
                let own = file - 3;
                // As far below the first entry as the places are apart.
                let frac = "|DistanceFromTop_Frac1=500000";
                let page = self.page("top");
                let is_half = page.main[own + 1].contains(frac);
                let (_, y) = page.main[own].split_once("|Location.Y=").unwrap();
                let top: i32 = y.split('|').next().unwrap().parse().unwrap();
                let distance = format!("{}{}", (top - at.1) / 10, if is_half { frac } else { "" });
                page.main[own] = page.main[own].replace("YSize=40", "YSize=1600");
                self.add(
                    "top",
                    format!(
                        "RECORD=16|OwnerIndex={own}|OwnerPartId=-1|Side=1|DistanceFromTop={distance}|\
                         IOType=3|Name={name}{kind}"
                    ),
                );
            }
        }
    }
}

/// The record with every place moved by a part of the grid.
fn off_grid(record: &str, off: u32) -> String {
    if off == 0 {
        return record.into();
    }
    let is_place = |key: &str| {
        let point = key.strip_prefix(['X', 'Y']).unwrap_or_default();
        let is_point = !point.is_empty() && point.bytes().all(|b| b.is_ascii_digit());
        is_point || ["Location.X", "Location.Y", "Corner.X", "Corner.Y"].contains(&key)
    };
    let piece = |piece: &str| match piece.split_once('=') {
        Some((key, _)) if is_place(key) => format!("{piece}|{key}_Frac={off}"),
        _ => piece.to_string(),
    };
    record.split('|').map(piece).collect::<Vec<_>>().join("|")
}

impl Page {
    pub fn bytes(&self) -> Vec<u8> {
        let moved = |records: &[String]| -> Vec<String> {
            records.iter().map(|r| off_grid(r, self.off)).collect()
        };
        let (main, later) = (moved(&self.main), moved(&self.later));
        let main = stream(&main, main.len());
        let later = stream(&later, later.len());
        super::file(&[(MAIN, main), ("Additional", later)])
    }
}

/// Every kind that can be at a point on a sheet.
const ALL: [Kind; 26] = Kind::ALL;

fn project(mode: u8, draw: Draw, pins: [Vec<String>; 2]) -> Project {
    Project {
        mode,
        by_ports: draw.flat,
        pages: draw.pages,
        pins,
    }
}

/// The scopes of a project, and whether ports join its sheets there: automatic without
/// sheet entries, flat, global, hierarchical and strictly hierarchical.
const MODES: [(u8, bool); 5] = [(0, true), (1, true), (3, true), (2, false), (4, false)];

/// Those that two things can be in. Off-sheet connectors are for projects without sheet
/// entries.
fn modes(a: Kind, b: Kind) -> Vec<(u8, bool)> {
    use Kind::*;
    let has = |kinds: &[Kind]| kinds.contains(&a) || kinds.contains(&b);
    let mut out = MODES.to_vec();
    if has(&[OffSheet, RangeOffSheet]) {
        out.truncate(3);
    }
    if has(&[SheetEntry, RangeEntry, HarnessSheetEntry]) {
        out.retain(|(_, flat)| !flat);
    }
    out
}

/// The same drawing in every scope.
fn in_all(draw: impl Fn(Draw) -> (Draw, [Vec<String>; 2])) -> Vec<Project> {
    let one = |(mode, flat)| {
        let (done, pins) = draw(Draw::on(flat));
        project(mode, done, pins)
    };
    MODES.into_iter().map(one).collect()
}

/// The same at places that are not on the grid, by 1, 2.5, 5 and 8.4 mil.
fn moved(case: &Case) -> Option<Case> {
    let mut projects = Vec::new();
    let all = [10_000, 25_000, 50_000, 84_000];
    for (n, project) in case.projects.iter().enumerate() {
        for off in [all[n % 4], all[(n + 2) % 4]] {
            let mut project = project.clone();
            let (_, page) = project.pages.iter_mut().find(|(n, _)| n == "mid.SchDoc")?;
            page.off = off;
            projects.push(project);
        }
    }
    Some(Case {
        place: Place::OffGrid,
        projects,
        ..*case
    })
}

/// Whether this takes one net from a bus by its name.
fn is_tap(kind: Kind) -> bool {
    use Kind::*;
    matches!(kind, BusEntry | NamedWire | NamedWireMiddle)
}

/// Two things at one point.
fn touch(a: Kind, b: Kind) -> Option<Case> {
    let load = match (own_load(a), own_load(b)) {
        (Some(a), Some(b)) if a != b => return None,
        (Some(load), None) | (None, Some(load)) | (Some(load), Some(_)) => load,
        // A single net of a harness or of a bus.
        (None, None)
            if [a, b]
                .iter()
                .any(|k| matches!(k, Kind::HarnessEntry | Kind::BusEntry)) =>
        {
            Load::One
        }
        (None, None) => return None,
    };
    let is = |kind| a == kind || b == kind;
    // A bus entry is met by a bus and by what has the name of one net. A label for a range
    // needs a bus, and then both of them are on that.
    if (is(Kind::BusEntry) && (load == Load::Harness || a == b || is(Kind::Junction)))
        || (is(Kind::RangeLabel) && (is_tap(a) || is_tap(b)))
    {
        return None;
    }
    let off = is(Kind::OffSheet) || is(Kind::RangeOffSheet);
    let ranges: &[[i32; 2]] = match load {
        Load::Bus => &[[0, 1], [5, 4]],
        _ => &[[0, 1]],
    };
    let mut projects = Vec::new();
    for (mode, flat) in modes(a, b) {
        for &range in ranges {
            for turned in [false, true] {
                // The other modes only change how sheets are joined.
                if !off && mode != 2 && (turned || range != [0, 1]) {
                    continue;
                }
                let mut draw = Draw::new(&["mid"]);
                (draw.range, draw.flat) = (range, flat);
                let at = (1000, 1000);
                let sides = if turned { [b, a] } else { [a, b] };
                // A thing that is a member of the other side's bus needs its name.
                let special = sides
                    .iter()
                    .position(|k| is_tap(*k))
                    .filter(|_| load == Load::Bus);
                let tap = sides.iter().position(|k| *k == Kind::BusEntry);
                // Altium puts a dot by itself where one line ends at another.
                let ends_there = (is(Kind::BusEnd) && is(Kind::BusMiddle))
                    || (is(Kind::HarnessEnd) && is(Kind::HarnessMiddle));
                if ends_there && range == [0, 1] {
                    let mut draw = draw.clone();
                    draw.at("mid", 29, at, "Size=1");
                    let first = draw.side("mid", at, Way::Left, sides[0], load, "A");
                    let second = draw.side("mid", at, Way::Right, sides[1], load, "B");
                    projects.push(project(mode, draw, [first, second]));
                }
                let pins = if is(Kind::Junction) {
                    crossing(&mut draw, at, if a == Kind::Junction { b } else { a }, load)
                } else if let (Some(n), Load::One) = (tap, load) {
                    let ways = [Way::Left, Way::Right];
                    tapped(&mut draw, at, sides[1 - n], ways[n])
                } else if let Some(n) = special {
                    let ways = [Way::Left, Way::Right];
                    member(&mut draw, at, sides[n], sides[1 - n], ways[n], load)
                } else {
                    let first = draw.side("mid", at, Way::Left, sides[0], load, "A");
                    [first, draw.side("mid", at, Way::Right, sides[1], load, "B")]
                };
                projects.push(project(mode, draw, pins));
            }
        }
    }
    Some(Case {
        place: Place::Touch,
        a,
        b,
        projects,
    })
}

/// Two things at one point where a line ends too, which could join them where they do not
/// join each other.
///
/// For a harness line, `tapped` is with a connector for the whole harness on it as well.
fn on_a_line(line: Kind, a: Kind, b: Kind, tapped_too: bool) -> Option<Case> {
    use Kind::*;
    if tapped_too && (line != HarnessEnd || b == Junction) {
        return None;
    }
    let load = match line {
        BusEnd => Load::Bus,
        HarnessEnd => Load::Harness,
        _ => Load::One,
    };
    let others = |kind| is_tap(kind) || kind == Junction;
    if [a, b]
        .iter()
        .any(|k| own_load(*k).is_some_and(|own| own != load))
    {
        return None;
    }
    let place = match line {
        BusEnd => Place::OnBus,
        HarnessEnd if tapped_too => Place::OnTapped,
        HarnessEnd => Place::OnHarness,
        _ => Place::OnWire,
    };
    // Where one line ends at another, a junction can be drawn as well.
    if b == Junction && matches!(a, BusMiddle | HarnessMiddle) {
        let projects = [Way::Left, Way::Right].map(|way| {
            in_all(|mut draw| {
                let at = (1000, 1000);
                draw.at("mid", 29, at, "Size=1");
                let first = draw.side("mid", at, way.back(), a, load, "A");
                let second = draw.source("mid", at, way, load, "B");
                (draw, [first, second])
            })
        });
        return Some(Case {
            place,
            a,
            b,
            projects: projects.concat(),
        });
    }
    // Each has to be able to be on such a line, and names have drawings of their own.
    let fits = |kind| match load {
        Load::Bus => own_load(kind).is_some() || is_tap(kind),
        Load::Harness => !is_tap(kind) && !matches!(kind, Wire | WireMiddle | Pin),
        Load::One => true,
    };
    let names = a == b && matches!(a, RangeLabel | Label);
    if !fits(a) || !fits(b) || names {
        return None;
    }
    if load == Load::One && ![a, b].iter().any(|k| matches!(k, HarnessEntry | BusEntry)) {
        return None;
    }
    let mut projects = Vec::new();
    let both = |(mode, flat)| [(mode, flat, false), (mode, flat, true)];
    for (mode, flat, turned) in modes(a, b).into_iter().flat_map(both) {
        if turned && mode != 2 {
            continue;
        }
        let mut draw = Draw::new(&["mid"]);
        draw.flat = flat;
        let at = (1000, 1000);
        let sides = if turned { [b, a] } else { [a, b] };
        let kind = match line {
            BusEnd => 26,
            HarnessEnd => 218,
            _ => 27,
        };
        let special = sides.iter().position(|k| others(*k));
        let pins = match special {
            Some(_) if sides.contains(&Junction) => return None,
            Some(_) if sides.iter().all(|k| others(*k)) => match load {
                Load::Bus => two_members(&mut draw, at, sides),
                Load::One if sides == [BusEntry; 2] => between_buses(&mut draw, at),
                _ => return None,
            },
            Some(n) if load == Load::Bus && sides[n] != Junction => {
                let ways = [Way::Left, Way::Right];
                draw.line("mid", kind, &[at, (1000, 940)]);
                member(&mut draw, at, sides[n], sides[1 - n], ways[n], load)
            }
            Some(n) if load == Load::One && sides[n] == BusEntry => {
                let ways = [Way::Left, Way::Right];
                draw.line("mid", kind, &[at, (1000, 940)]);
                tapped(&mut draw, at, sides[1 - n], ways[n])
            }
            Some(_) => return None,
            None => {
                draw.line("mid", kind, &[at, (1000, 940)]);
                if tapped_too {
                    draw.line("mid", kind, &[(1000, 940), (1000, 700)]);
                    let entries = [("X", ""), ("Y", "")];
                    let ends = draw.connector("mid", (1000, 700), Way::Right, &entries, "U");
                    for (n, end) in ends.into_iter().enumerate() {
                        draw.pin("mid", end, Way::Right, &format!("T{n}"));
                    }
                }
                let first = draw.side("mid", at, Way::Left, sides[0], load, "A");
                [first, draw.side("mid", at, Way::Right, sides[1], load, "B")]
            }
        };
        projects.push(project(mode, draw, pins));
    }
    Some(Case {
        place,
        a,
        b,
        projects,
    })
}

/// Two wires for one member, at one place on a bus that has a label.
fn two_members(draw: &mut Draw, at: Point, kinds: [Kind; 2]) -> [Vec<String>; 2] {
    draw.line("mid", 26, &[at, (1000, 940), (2000, 940)]);
    draw.label("mid", (1500, 940), "A[0..1]");
    let mut pins = Vec::new();
    for (kind, way, name) in [(kinds[0], Way::Left, "A0"), (kinds[1], Way::Right, "B0")] {
        let mut from = at;
        if kind == Kind::BusEntry {
            from = (at.0 + 10 * way.x(), at.1 + 10);
            draw.bus_entry("mid", at, from);
        }
        if kind == Kind::NamedWireMiddle {
            draw.line("mid", 27, &[(at.0, at.1 - 40), (at.0, at.1 + 40)]);
        }
        let end = (from.0 + 60 * way.x(), from.1);
        draw.line("mid", 27, &[from, end]);
        draw.label("mid", (from.0 + 30 * way.x(), from.1), "A0");
        pins.push(vec![draw.pin("mid", end, way, name)]);
    }
    [pins.remove(0), pins.remove(0)]
}

/// A wire with a label between two buses that have the same range.
fn between_buses(draw: &mut Draw, at: Point) -> [Vec<String>; 2] {
    draw.label("mid", at, "N0");
    draw.line("mid", 27, &[at, (at.0, at.1 - 60)]);
    let mut pins = Vec::new();
    for (way, name) in [(Way::Left, "A"), (Way::Right, "B")] {
        let from = (at.0 + 10 * way.x(), at.1 + 10);
        draw.bus_entry("mid", from, at);
        draw.line("mid", 26, &[(from.0, from.1 - 20), (from.0, from.1 + 100)]);
        draw.label("mid", (from.0, from.1 + 50), "N[0..1]");
        let mut all = draw.source("mid", (from.0, from.1 + 100), way, Load::Bus, name);
        all.truncate(1);
        pins.push(all);
    }
    [pins.remove(0), pins.remove(0)]
}

/// Two buses on one sheet, with labels for ranges that have one member in common.
fn part_of_a_range() -> Case {
    let mut projects = in_all(|mut draw| {
        let mut pins = Vec::new();
        for (range, below, y) in [("N[0..1]", "Alow", 1000), ("N[1..2]", "Blow", 2000)] {
            let at = (1000, y);
            draw.line("mid", 26, &[at, (1200, y)]);
            draw.label("mid", (1100, y), range);
            let name = format!("{below}[0..1]");
            draw.entry("mid", (1200, y), Way::Right, &name, "", below);
            draw.port(below, (500, 500), Way::Left, &name, "");
            pins.push(draw.source(below, (500, 500), Way::Right, Load::Bus, &below[..1]));
        }
        let common = [vec![pins[0][1].clone()], vec![pins[1][0].clone()]];
        (draw, common)
    });
    projects.extend([apart(0), apart(3)]);
    Case {
        place: Place::PartOfRange,
        a: Kind::RangeLabel,
        b: Kind::RangeLabel,
        projects,
    }
}

/// The same on two sheets, where the names of labels count for the whole project.
fn apart(mode: u8) -> Project {
    let mut draw = Draw::on(true);
    let mut pins = Vec::new();
    for (page, names, range) in [("mid", "A", [0, 1]), ("other", "B", [1, 2])] {
        let at = (1000, 1000);
        draw.range = range;
        draw.line(page, 26, &[at, (1100, 1000), (1100, 900)]);
        draw.label(page, at, &draw.range("N"));
        let own = draw.members(page, (1100, 970), Way::Right, "N");
        pins.push(draw.rename_pins(page, &own, names));
    }
    project(
        mode,
        draw,
        [vec![pins[0][1].clone()], vec![pins[1][0].clone()]],
    )
}

/// A bus with a label, and wires elsewhere with the names of its members.
fn members_elsewhere() -> Case {
    let wires = |draw: &mut Draw, page: &str| -> Vec<String> {
        let one = |n| {
            let at = (2000, 2000 + 100 * n);
            draw.line(page, 27, &[at, (2100, at.1)]);
            draw.label(page, at, &format!("N{n}"));
            draw.pin(page, (2100, at.1), Way::Right, &format!("B{n}"))
        };
        (0..2).map(one).collect()
    };
    let mut projects = in_all(|mut draw| {
        let first = draw.source("mid", (1000, 1000), Way::Left, Load::Bus, "A");
        draw.label("mid", (900, 1000), "N[0..1]");
        let second = wires(&mut draw, "mid");
        (draw, [first, second])
    });
    for mode in [0, 3] {
        let mut draw = Draw::on(true);
        draw.line("mid", 26, &[(1000, 1000), (1200, 1000), (1200, 900)]);
        draw.label("mid", (1100, 1000), "N[0..1]");
        let own = draw.members("mid", (1200, 970), Way::Right, "N");
        let first = draw.rename_pins("mid", &own, "A");
        let second = wires(&mut draw, "other");
        projects.push(project(mode, draw, [first, second]));
    }
    Case {
        place: Place::Member,
        a: Kind::RangeLabel,
        b: Kind::Label,
        projects,
    }
}

/// Two harness connectors on one line, where one has more entries, in another order.
fn other_entries() -> Case {
    let projects = [Way::Left, Way::Right].map(|way| {
        in_all(|mut draw| {
            let at = (1000, 1000);
            let first = draw.source("mid", at, way, Load::Harness, "A");
            let far = (at.0 - 60 * way.x(), at.1);
            draw.line("mid", 218, &[at, far]);
            let entries = [("Z", ""), ("Y", ""), ("X", "")];
            let ends = draw.connector("mid", far, way.back(), &entries, "U");
            let mut second = Vec::new();
            for (n, end) in ends.iter().enumerate().rev() {
                second.push(draw.pin("mid", *end, way.back(), &format!("B{n}")));
            }
            second.truncate(2);
            (draw, [first, second])
        })
    });
    Case {
        place: Place::OtherEntries,
        a: Kind::Connector,
        b: Kind::Connector,
        projects: projects.concat(),
    }
}

/// A line that has its name on two labels, with a pin or pins at each end.
fn one_name_twice(kind: Kind, load: Load) -> Case {
    let projects = in_all(|mut draw| {
        let at = (1000, 1000);
        let (line, text) = match load {
            Load::Bus => (26, "N[0..1]"),
            _ => (218, "N"),
        };
        draw.line("mid", line, &[at, (1300, 1000)]);
        draw.label("mid", (1100, 1000), text);
        draw.label("mid", (1200, 1000), text);
        let first = draw.source("mid", at, Way::Left, load, "A");
        let second = draw.source("mid", (1300, 1000), Way::Right, load, "B");
        (draw, [first, second])
    });
    Case {
        place: Place::Twice,
        a: kind,
        b: kind,
        projects,
    }
}

/// A harness line with a port at one end, whose label only gives it a name.
fn label_only_there() -> Case {
    let projects = [Way::Left, Way::Right].map(|way| {
        in_all(|mut draw| {
            let at = (1000, 1000);
            let far = (1000 + 400 * way.x(), 1000);
            draw.line("mid", 218, &[at, far]);
            draw.label("mid", (1000 + 200 * way.x(), 1000), "NAME");
            let (port, load) = (Kind::HarnessPort, Load::Harness);
            let first = draw.side("mid", at, way.back(), port, load, "A");
            let second = draw.side("mid", far, way, port, load, "B");
            (draw, [first, second])
        })
    });
    Case {
        place: Place::OnlyThere,
        a: Kind::HarnessPort,
        b: Kind::Label,
        projects: projects.concat(),
    }
}

/// A repeated sheet below a repeated sheet, with a bus of its own in each of the upper ones.
fn repeated_twice() -> Vec<Project> {
    // The channels of the lower one are counted on.
    let channels = |pins: &[String], numbers: [usize; 4]| -> Vec<String> {
        let one = |n: usize| {
            pins.iter()
                .map(move |pin| pin.replace(".1", &format!("_*{n}.1")))
        };
        numbers.into_iter().flat_map(one).collect()
    };
    let draw = |mode| {
        let mut draw = Draw::new(&["mid", "low"]);
        let at = (1000, 1000);
        draw.entry_of("mid", at, Way::Left, "N[0..1]", "", "low", "Repeat(CH,1,2)");
        let first = draw.source("mid", at, Way::Right, Load::Bus, "A");
        draw.port("low", (500, 500), Way::Left, "N[0..1]", "");
        let second = draw.source("low", (500, 500), Way::Right, Load::Bus, "B");
        draw.entry_of(
            "above",
            (0, 0),
            Way::Left,
            "UNUSED",
            "",
            "mid",
            "Repeat(TOP,1,2)",
        );
        let pins = [
            channels(&first, [1, 1, 2, 2]),
            channels(&second, [1, 2, 3, 4]),
        ];
        project(mode, draw, pins)
    };
    [2, 4].map(draw).into()
}

/// The same project with everything of it below a sheet symbol that is there twice.
fn repeated(project: &Project) -> Option<Project> {
    let mut out = project.clone();
    let text = |page: &Page| page.main.join("\n");
    let below: Vec<String> = project.pages.iter().map(|(_, page)| text(page)).collect();
    let mut tops = project
        .pages
        .iter()
        .map(|(name, _)| name)
        .filter(|name| !below.iter().any(|t| t.contains(&format!("Text={name}"))));
    let has_channels = project.pins.iter().flatten().any(|pin| pin.contains('*'));
    if has_channels || below.iter().any(|t| t.contains("Repeat(")) {
        return None;
    }
    let (Some(top), None, 2) = (tops.next(), tops.next(), project.mode) else {
        return None;
    };
    let mut draw = Draw::new(&["above"]);
    draw.ids = 900_000;
    let child = top.strip_suffix(".SchDoc").unwrap();
    draw.entry_of(
        "above",
        (0, 0),
        Way::Left,
        "UNUSED",
        "",
        child,
        "Repeat(CH,1,2)",
    );
    out.pages.append(&mut draw.pages);
    // The name of a part gets the names of the sheet symbols above it and the channel.
    let channel = |pin: &String, n: usize| pin.replace(".1", &format!("_*{n}.1"));
    for pins in &mut out.pins {
        *pins = (1..=2)
            .flat_map(|n| pins.iter().map(move |p| channel(p, n)))
            .collect();
    }
    Some(out)
}

/// Two lines that cross, with a junction there.
fn crossing(draw: &mut Draw, at: Point, kind: Kind, load: Load) -> [Vec<String>; 2] {
    use Kind::*;
    let line = match kind {
        BusMiddle => 26,
        HarnessMiddle => 218,
        // At the end of a line, or at anything else, a junction is no more than a dot.
        _ => {
            draw.at("mid", 29, at, "Size=1");
            let first = draw.side("mid", at, Way::Left, kind, load, "A");
            return [first, draw.side("mid", at, Way::Right, kind, load, "B")];
        }
    };
    draw.at("mid", 29, at, "Size=1");
    draw.line("mid", line, &[(at.0 - 60, at.1), (at.0 + 60, at.1)]);
    draw.line("mid", line, &[(at.0, at.1 - 60), (at.0, at.1 + 60)]);
    let first = draw.source("mid", (at.0 - 60, at.1), Way::Left, load, "A");
    [
        first,
        draw.source("mid", (at.0, at.1 + 60), Way::Right, load, "B"),
    ]
}

/// A wire or a bus entry that is one net of what it meets, by the name on it.
fn member(
    draw: &mut Draw,
    at: Point,
    kind: Kind,
    of: Kind,
    way: Way,
    load: Load,
) -> [Vec<String>; 2] {
    let mut all = draw.side("mid", at, way.back(), of, load, "B");
    all.truncate(1);
    let name = format!("B{}", draw.range_of("B")[0]);
    let mut from = at;
    if kind == Kind::BusEntry {
        from = (at.0 + 10 * way.x(), at.1 + 10);
        draw.bus_entry("mid", at, from);
    }
    let end = (from.0 + 60 * way.x(), from.1);
    if kind == Kind::NamedWireMiddle {
        draw.line("mid", 27, &[(at.0, at.1 - 40), (at.0, at.1 + 40)]);
    }
    draw.line("mid", 27, &[from, end]);
    draw.label("mid", (from.0 + 30 * way.x(), from.1), &name);
    [vec![draw.pin("mid", end, way, "A0")], all]
}

/// A bus entry whose end is at a thing for a single net, which has the name of a member.
fn tapped(draw: &mut Draw, at: Point, of: Kind, way: Way) -> [Vec<String>; 2] {
    let from = (at.0 + 10 * way.x(), at.1 + 10);
    draw.bus_entry("mid", from, at);
    draw.line("mid", 26, &[(from.0, from.1 - 20), (from.0, from.1 + 100)]);
    draw.label("mid", (from.0, from.1 + 50), "A[0..1]");
    let mut all = draw.source("mid", (from.0, from.1 + 100), way, Load::Bus, "A");
    all.truncate(1);
    let other = match of {
        Kind::NamedWire => draw.side("mid", at, way.back(), Kind::Wire, Load::One, "B"),
        Kind::NamedWireMiddle => draw.side("mid", at, way.back(), Kind::WireMiddle, Load::One, "B"),
        // The label is the member's own name, which it has somewhere else too.
        Kind::Label => {
            let other = draw.free("mid");
            draw.label("mid", other, "A0");
            draw.source("mid", other, Way::Right, Load::One, "B")
        }
        of => draw.side("mid", at, way.back(), of, Load::One, "B"),
    };
    if !matches!(of, Kind::Wire | Kind::WireMiddle) {
        draw.label("mid", at, "A0");
    }
    [all, other]
}

/// A sheet entry and the port of the same name on the sheet below, with the sheet symbol
/// drawn once or repeated.
fn below(a: Kind, b: Kind, symbol: &str, channels: usize, place: Place, modes: &[u8]) -> Case {
    let load = own_load(a).or(own_load(b)).unwrap();
    let typed = type_of;
    let projects = modes.iter().flat_map(|&mode| {
        [Way::Left, Way::Right].map(|way| {
            let mut draw = Draw::new(&["mid", "low"]);
            let name = if load == Load::Bus { "N[0..1]" } else { "N" };
            let at = (1000, 1000);
            draw.entry_of("mid", at, way.back(), name, typed(a), "low", symbol);
            let first = draw.source("mid", at, way, load, "A");
            draw.port("low", (500, 500), way.back(), name, typed(b));
            let second = draw.source("low", (500, 500), way, load, "B");
            // Each pin of the lower sheet is there once for every channel, and has to be
            // on the same net as the one above.
            // One channel alone has no ending.
            let suffix = |pin: &String, n: usize| {
                let part = pin.strip_suffix(".1").unwrap();
                match channels {
                    0 | 1 => pin.clone(),
                    _ => format!("{part}_CH{n}.1"),
                }
            };
            let times = channels.max(1);
            let upper = (1..=times).flat_map(|_| first.clone()).collect();
            let lower = (1..=times)
                .flat_map(|n| second.iter().map(move |p| suffix(p, n)))
                .collect();
            project(mode, draw, [upper, lower])
        })
    });
    Case {
        place,
        a,
        b,
        projects: projects.collect(),
    }
}

/// One sheet below two sheet symbols, each with nets of its own.
fn used_twice(a: Kind, b: Kind) -> Project {
    let load = own_load(a).or(own_load(b)).unwrap();
    let name = if load == Load::Bus { "N[0..1]" } else { "N" };
    let mut draw = Draw::new(&["mid", "low"]);
    let (mut upper, mut lower) = (Vec::new(), Vec::new());
    draw.port("low", (500, 500), Way::Left, name, type_of(b));
    let below = draw.source("low", (500, 500), Way::Right, load, "B");
    for (symbol, names, y) in [("U_X", "A", 1000), ("U_Y", "C", 2000)] {
        let at = (1000, y);
        draw.entry_of("mid", at, Way::Left, name, type_of(a), "low", symbol);
        upper.extend(draw.source("mid", at, Way::Right, load, names));
        let own = |pin: &String| pin.replace(".1", &format!("_{symbol}*.1"));
        lower.extend(below.iter().map(own));
    }
    project(2, draw, [upper, lower])
}

/// A line that goes on through a sheet to the one below that, with other names there.
fn three_levels(a: Kind, b: Kind) -> Project {
    let load = own_load(a).or(own_load(b)).unwrap();
    let [name, other] = if load == Load::Bus {
        ["N[0..1]", "M[4..5]"]
    } else {
        ["N", "M"]
    };
    let line = if load == Load::Bus { 26 } else { 218 };
    let mut draw = Draw::new(&["mid"]);
    let at = (1000, 1000);
    draw.entry("mid", at, Way::Left, name, type_of(a), "low");
    let first = draw.source("mid", at, Way::Right, load, "A");
    draw.port("low", (500, 500), Way::Left, name, type_of(b));
    draw.line("low", line, &[(500, 500), (700, 500)]);
    draw.entry("low", (700, 500), Way::Right, other, type_of(a), "last");
    draw.port("last", (500, 500), Way::Left, other, type_of(b));
    let second = draw.source("last", (500, 500), Way::Right, load, "B");
    project(2, draw, [first, second])
}

/// Two things of one name that do not touch, on one sheet or on two.
fn same_name(kind: Kind, load: Load, place: Place, modes: &[(u8, bool)]) -> Case {
    let draw = |&(mode, flat): &(u8, bool)| {
        let pages = match place {
            Place::SameSheet => ["mid", "mid"],
            _ => ["mid", "other"],
        };
        let mut draw = Draw::on(flat);
        let name = if own_load(kind) == Some(Load::Bus) {
            "N[0..1]"
        } else {
            "N"
        };
        let mut pins = Vec::new();
        for (page, names, y) in [(pages[0], "A", 1000), (pages[1], "B", 2000)] {
            let at = (1000, y);
            match kind {
                Kind::Port | Kind::RangePort | Kind::HarnessPort => {
                    draw.port(page, at, Way::Left, name, type_of(kind));
                }
                Kind::RangeOffSheet | Kind::OffSheet => {
                    let more = format!("Style=2|ShowNetName=T|Text={name}|IsCrossSheetConnector=T");
                    draw.at(page, 17, at, &more);
                }
                Kind::PowerPort => {
                    draw.at(page, 17, at, &format!("Style=2|ShowNetName=T|Text={name}"));
                }
                _ => draw.label(page, at, name),
            }
            pins.push(match (load, kind, place) {
                // The names of the members join their nets by themselves, so for ports these
                // are others than the name that is tried.
                (Load::Bus, Kind::RangeLabel, Place::Across) => {
                    draw.line(page, 26, &[at, (1100, y), (1100, y - 80)]);
                    let pins = draw.members(page, (1100, y - 30), Way::Right, "N");
                    draw.rename_pins(page, &pins, names)
                }
                // A sheet entry would make another kind of project of it.
                (Load::Bus, Kind::RangePort | Kind::RangeOffSheet, _) => {
                    draw.line(page, 26, &[at, (1100, y), (1100, y - 80)]);
                    draw.label(page, (1050, y), &draw.range(names));
                    draw.members(page, (1100, y - 30), Way::Right, names)
                }
                _ => draw.source(page, at, Way::Right, load, names),
            });
        }
        let second = pins.pop().unwrap();
        project(mode, draw, [pins.pop().unwrap(), second])
    };
    Case {
        place,
        a: kind,
        b: kind,
        projects: modes.iter().map(draw).collect(),
    }
}

/// A port that is met at both ends.
fn through(kind: Kind, load: Load) -> Case {
    let projects = in_all(|mut draw| {
        let typed = type_of(kind);
        let name = if !typed.is_empty() { "N" } else { "N[0..1]" };
        draw.port("mid", (1000, 1000), Way::Right, name, typed);
        draw.port_above("mid", (3000, -400), name, typed);
        let first = draw.source("mid", (1000, 1000), Way::Left, load, "A");
        let second = draw.source("mid", (1050, 1000), Way::Right, load, "B");
        (draw, [first, second])
    });
    Case {
        place: Place::Through,
        a: kind,
        b: kind,
        projects,
    }
}

/// One line with several names, and the nets of each.
fn several_names(kind: Kind, load: Load) -> Case {
    let projects = in_all(|mut draw| {
        let at = (1000, 1000);
        if load == Load::Harness {
            // Two names are followed to where else they are, but not three.
            let pins = on_three_ends(&mut draw, [Kind::Label; 3], load);
            return (draw, pins);
        }
        draw.label("mid", at, "A[0..1]");
        draw.line("mid", 26, &[at, (1000, 900)]);
        let first = draw.members("mid", (1000, 970), Way::Left, "A");
        draw.label("mid", (1100, 1000), "B[0..1]");
        draw.line("mid", 26, &[at, (1100, 1000), (1100, 900)]);
        let second = draw.members("mid", (1100, 970), Way::Right, "B");
        (draw, [first, second])
    });
    Case {
        place: Place::OneLine,
        a: kind,
        b: kind,
        projects,
    }
}

/// A bus that has no label of its own, with wires that have the names of the range at its
/// end.
fn unnamed(kind: Kind) -> Case {
    let projects = in_all(|mut draw| {
        let at = (1000, 1000);
        draw.line("mid", 26, &[at, (900, 1000), (900, 900)]);
        let second = draw.side("mid", at, Way::Right, kind, Load::Bus, "B");
        let first = draw.members("mid", (900, 970), Way::Left, "B");
        // The pins of both are called alike, so these get other names.
        let first_new = draw.rename_pins("mid", &first, "M");
        (draw, [first_new, second])
    });
    Case {
        place: Place::Unnamed,
        a: Kind::BusEnd,
        b: kind,
        projects,
    }
}

/// Every meeting that is tried.
pub fn cases() -> Vec<Case> {
    use Kind::*;
    let mut out = Vec::new();
    for (n, a) in ALL.into_iter().enumerate() {
        for b in &ALL[n..] {
            let touching = touch(a, *b);
            out.extend(touching.as_ref().and_then(moved));
            out.extend(touching);
            for line in [BusEnd, HarnessEnd, Wire] {
                out.extend(on_a_line(line, a, *b, false));
            }
            out.extend(on_a_line(HarnessEnd, a, *b, true));
        }
    }
    let kinds = [
        (RangeEntry, RangePort),
        (HarnessSheetEntry, HarnessPort),
        (SheetEntry, HarnessPort),
    ];
    for (a, b) in kinds {
        let mut own = below(a, b, "U_low", 0, Place::Below, &[0, 2, 4]);
        own.projects.extend([used_twice(a, b), three_levels(a, b)]);
        out.push(own);
        out.push(below(a, b, "U_low", 0, Place::BelowFlat, &[1, 3]));
        let mut one = below(a, b, "Repeat(CH,1,1)", 1, Place::BelowRepeat, &[2]);
        let more = below(a, b, "Repeat(CH,1,2)", 2, Place::BelowRepeat, &[0, 2, 4]);
        one.projects.extend(more.projects);
        if a == RangeEntry {
            one.projects.extend(repeated_twice());
        }
        out.push(one);
    }
    for (kind, load) in [
        (RangePort, Load::Bus),
        (HarnessPort, Load::Harness),
        (RangeLabel, Load::Bus),
        (Label, Load::Harness),
        (RangeOffSheet, Load::Bus),
        (OffSheet, Load::Harness),
        (Port, Load::Harness),
        (PowerPort, Load::Harness),
    ] {
        out.push(same_name(kind, load, Place::SameSheet, &MODES));
        let mut by_ports = vec![(0, true), (1, true), (3, true)];
        if matches!(kind, RangeLabel | Label) {
            // Altium keeps labels to their sheet in a flat project.
            by_ports.remove(1);
        }
        out.push(same_name(kind, load, Place::Across, &by_ports));
    }
    out.push(through(RangePort, Load::Bus));
    out.push(through(HarnessPort, Load::Harness));
    out.push(several_names(RangeLabel, Load::Bus));
    out.push(several_names(Label, Load::Harness));
    out.push(one_name_twice(RangeLabel, Load::Bus));
    out.push(one_name_twice(Label, Load::Harness));
    out.push(part_of_a_range());
    out.push(unnamed(RangePort));
    out.push(unnamed(RangeEntry));
    out.push(members_elsewhere());
    out.push(other_entries());
    out.push(label_only_there());
    // Off-sheet connectors and sheet entries are not for the same kind of project.
    out.retain(|case| !case.projects.is_empty());
    for case in out.iter_mut().filter(|c| c.place != Place::OffGrid) {
        let more: Vec<_> = case.projects.iter().filter_map(repeated).collect();
        case.projects.extend(more);
    }
    out
}

/// Three things on one line, each at an end of its own. The table is about two, and this is
/// to see that it holds for more. The first side is there twice, for each of the others.
pub fn threes() -> Vec<(String, Project)> {
    use Kind::*;
    let on_bus = [
        RangeLabel, RangePort, RangeEntry, BusEntry, NamedWire, BusEnd,
    ];
    let on_harness = [
        Connector,
        HarnessPort,
        HarnessSheetEntry,
        NestedHarnessEntry,
        Label,
        HarnessEntry,
        Port,
        PowerPort,
    ];
    let mut out = Vec::new();
    for (load, kinds) in [(Load::Bus, &on_bus[..]), (Load::Harness, &on_harness[..])] {
        for (n, a) in kinds.iter().enumerate() {
            for (m, b) in kinds.iter().enumerate().skip(n) {
                for c in &kinds[m..] {
                    let three = [*a, *b, *c];
                    let name = three.map(Kind::text).join(", ");
                    for (mode, flat) in MODES {
                        let has_entry = |k: &Kind| matches!(k, RangeEntry | HarnessSheetEntry);
                        if flat && three.iter().any(has_entry) {
                            continue;
                        }
                        let mut draw = Draw::on(flat);
                        let pins = on_three_ends(&mut draw, three, load);
                        out.push((format!("{name} in mode {mode}"), project(mode, draw, pins)));
                    }
                }
            }
        }
    }
    out
}

/// Longer ways than between two things. What etchy accepts of these has to be joined as
/// well: single nets that go on into a repeated sheet, and one name in three places.
pub fn longer_ways() -> Vec<(String, Project)> {
    use Kind::*;
    let mut out = Vec::new();
    let mut add = |name: String, mode: u8, draw: Draw, pins: [Vec<String>; 2]| {
        out.push((format!("{name} in mode {mode}"), project(mode, draw, pins)));
    };
    for (mode, symbol) in [
        (0, "U_low"),
        (2, "U_low"),
        (2, "Repeat(CH,1,2)"),
        (4, "Repeat(CH,1,2)"),
    ] {
        let channels = |pin: &String| match symbol {
            "U_low" => vec![pin.clone(), pin.clone()],
            _ => (1..=2)
                .map(|n| pin.replace(".1", &format!("_CH{n}.1")))
                .collect(),
        };
        for tap in [HarnessEntry, BusEntry] {
            // One net of a harness or bus on the top sheet, into the sheet below.
            let mut draw = Draw::new(&["mid", "low"]);
            let at = (1000, 1000);
            let first = one_net(&mut draw, "mid", at, tap);
            draw.entry_of("mid", at, Way::Right, "IN", "", "low", symbol);
            draw.port("low", (500, 500), Way::Left, "IN", "");
            let second = draw.source("low", (500, 500), Way::Right, Load::One, "B");
            let pins = [vec![first.clone(), first], channels(&second[0])];
            add(format!("{} into {symbol}", tap.text()), mode, draw, pins);
            // And one that is taken from it there.
            let mut draw = Draw::new(&["mid", "low"]);
            draw.entry_of("mid", at, Way::Right, "IN", "", "low", symbol);
            let first = draw.source("mid", at, Way::Left, Load::One, "B");
            draw.port("low", (2000, 500), Way::Right, "IN", "");
            let second = one_net(&mut draw, "low", (2000, 500), tap);
            let pins = [vec![first[0].clone(); 2], channels(&second)];
            add(format!("{} below {symbol}", tap.text()), mode, draw, pins);
        }
    }
    for (kind, load) in [
        (Label, Load::Harness),
        (RangeLabel, Load::Bus),
        (HarnessPort, Load::Harness),
        (RangePort, Load::Bus),
    ] {
        for (mode, flat) in MODES {
            for apart in [false, true] {
                let mut draw = Draw::on(flat);
                let mut all = Vec::new();
                for (n, names) in (1..).zip(["A", "B", "C"]) {
                    let page = if apart {
                        format!("page{n}")
                    } else {
                        "mid".into()
                    };
                    let at = (1000, 1000 * n);
                    match kind {
                        RangeLabel => draw.label(&page, at, "N[0..1]"),
                        Label => draw.label(&page, at, "N"),
                        RangePort => draw.port(&page, at, Way::Left, "N[0..1]", ""),
                        _ => draw.port(&page, at, Way::Left, "N", "U"),
                    }
                    if kind != RangeLabel {
                        all.push(match (load, apart) {
                            (Load::Bus, _) => {
                                draw.line(&page, 26, &[at, (1100, at.1), (1100, at.1 - 80)]);
                                draw.label(&page, (1050, at.1), &draw.range(names));
                                draw.members(&page, (1100, at.1 - 30), Way::Right, names)
                            }
                            _ => draw.source(&page, at, Way::Right, load, names),
                        });
                        continue;
                    }
                    draw.line(&page, 26, &[at, (1100, at.1), (1100, at.1 - 80)]);
                    let own = draw.members(&page, (1100, at.1 - 30), Way::Right, "N");
                    all.push(draw.rename_pins(&page, &own, names));
                }
                if apart {
                    // The first page is there anyway.
                    draw.pages.retain(|(name, _)| name != "mid.SchDoc");
                }
                // Names stay on their sheet in some of these, by Altium's rules too.
                let is_label = matches!(kind, Label | RangeLabel);
                if apart && (!flat || (is_label && mode == 1)) {
                    continue;
                }
                let first = [all[0].clone(), all[0].clone()].concat();
                let pins = [first, [all[1].clone(), all[2].clone()].concat()];
                add(
                    format!("three of {}, apart: {apart}", kind.text()),
                    mode,
                    draw,
                    pins,
                );
            }
        }
    }
    out
}

/// A net that is taken from a harness or a bus at this point, from the left. Its pin is at
/// another place of that.
fn one_net(draw: &mut Draw, page: &str, at: Point, tap: Kind) -> String {
    let far = (at.0 - 400, at.1);
    if tap == Kind::BusEntry {
        let from = (at.0 - 70, at.1 + 10);
        draw.line(page, 27, &[at, (at.0 - 60, at.1)]);
        draw.label(page, (at.0 - 30, at.1), "A0");
        draw.bus_entry(page, from, (at.0 - 60, at.1));
        draw.line(
            page,
            26,
            &[
                (from.0, from.1 - 20),
                (from.0, from.1 + 90),
                (far.0, from.1 + 90),
                (far.0, from.1 + 30),
            ],
        );
        draw.label(page, (from.0, from.1 + 50), "A[0..1]");
        let pins = draw.members(page, (far.0, from.1 + 90), Way::Left, "A");
        return pins[0].clone();
    }
    let ends = draw.connector(
        page,
        (at.0 - 100, at.1),
        Way::Right,
        &[("X", ""), ("Y", "")],
        "U",
    );
    draw.line(page, 27, &[ends[0], at]);
    draw.line(page, 218, &[(at.0 - 100, at.1), far]);
    draw.harness(page, far, Way::Left, "A")[0].clone()
}

fn on_three_ends(draw: &mut Draw, kinds: [Kind; 3], load: Load) -> [Vec<String>; 2] {
    let line = if load == Load::Bus { 26 } else { 218 };
    draw.line("mid", line, &[(1000, 1000), (1400, 1000)]);
    draw.line("mid", line, &[(1200, 1000), (1200, 400)]);
    // A net that is taken from the bus has the name that the bus has.
    let named = |kind: Kind| {
        let mut own = ["A", "B", "C"].iter().zip(kinds);
        own.find(|(_, k)| *k == kind).map(|(name, _)| *name)
    };
    let name = named(Kind::RangeLabel)
        .or(named(Kind::RangePort))
        .or(named(Kind::RangeEntry));
    let ends = [
        ("A", (1000, 1000), Way::Left),
        ("B", (1200, 400), Way::Left),
        ("C", (1400, 1000), Way::Right),
    ];
    let mut pins = Vec::new();
    for ((names, at, way), kind) in ends.into_iter().zip(kinds) {
        if !is_tap(kind) {
            pins.push(draw.side("mid", at, way, kind, load, names));
            continue;
        }
        let mut from = at;
        if kind == Kind::BusEntry {
            from = (at.0 + 10 * way.x(), at.1 + 10);
            draw.bus_entry("mid", at, from);
        }
        let end = (from.0 + 60 * way.x(), from.1);
        draw.line("mid", 27, &[from, end]);
        let text = format!("{}0", name.unwrap_or("N"));
        draw.label("mid", (from.0 + 30 * way.x(), from.1), &text);
        pins.push(vec![draw.pin("mid", end, way, &format!("{names}0"))]);
    }
    let least = pins.iter().map(Vec::len).min().unwrap();
    pins.iter_mut().for_each(|p| p.truncate(least));
    let first = [pins[0].clone(), pins[0].clone()].concat();
    [first, [pins[1].clone(), pins[2].clone()].concat()]
}

/// The table for the documentation: for each kind, with what else it is joined.
pub fn doc_table() -> String {
    let mut out = String::from(
        "| Where | One | Joined with | Not joined with, so refused |\n|---|---|---|---|\n",
    );
    // The place and the one kind, with what it is joined with and what not.
    type Line<'a> = ((&'a str, &'a str), [Vec<String>; 2]);
    let mut rows: Vec<Line<'_>> = Vec::new();
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        let parts: Vec<&str> = line.split(" | ").collect();
        let [place, a, b, entries, ports] = parts[..] else {
            panic!("{line}")
        };
        if rows.last().is_none_or(|(key, _)| *key != (place, a)) {
            // Those of one kind are not next to each other in the file.
            if !rows.iter().any(|(key, _)| *key == (place, a)) {
                rows.push(((place, a), Default::default()));
            }
        }
        let (_, lists) = rows.iter_mut().find(|(key, _)| *key == (place, a)).unwrap();
        let mut add = |is_joined: bool, more: &str| {
            lists[usize::from(!is_joined)].push(format!("{b}{more}"));
        };
        match (entries, ports) {
            ("joined", "joined" | "-") | ("-", "joined") => add(true, ""),
            ("joined", _) => {
                add(true, " (H)");
                add(false, " (F)");
            }
            (_, "joined") => {
                add(true, " (F)");
                add(false, " (H)");
            }
            _ => add(false, ""),
        }
    }
    for ((place, a), [joined, not]) in rows {
        let list = |all: Vec<String>| {
            if all.is_empty() {
                "-".into()
            } else {
                all.join(", ")
            }
        };
        out += &format!("| {place} | {a} | {} | {} |\n", list(joined), list(not));
    }
    out
}

/// Whether etchy accepts the connections of a project, or why not. Nothing is run.
pub fn accepts(project: &std::path::Path) -> Result<(), String> {
    let cancel = crate::Cancel::default();
    let tree = crate::altium_tree::read_tree(project, &crate::work::Work::new(&cancel));
    tree.map(|_| ()).map_err(|e| e.to_string())
}

impl Project {
    /// Writes it into a folder of its own.
    pub fn write(&self, folder: &std::path::Path) {
        std::fs::create_dir_all(folder).unwrap();
        let mut text = format!(
            "[Design]\nVersion=1.0\nHierarchyMode={}\nChannelRoomNamingStyle=0\n\
             ChannelDesignatorFormatString=$Component_$RoomName\nChannelRoomLevelSeperator=_\n\
             AllowPortNetNames=1\nAllowSheetEntryNetNames=1\n",
            self.mode
        );
        for (n, (name, page)) in (1..).zip(&self.pages) {
            std::fs::write(folder.join(name), page.bytes()).unwrap();
            text += &format!("[Document{n}]\nDocumentPath={name}\n");
        }
        std::fs::write(folder.join("main.PrjPcb"), text).unwrap();
    }
}

/// A drawing of more than two things that altium_monkey gets wrong, or one like it that it
/// gets right.
pub struct Form {
    pub name: String,
    pub project: Project,
    /// Whether the pins are meant to be on one net each.
    pub meant: bool,
    /// Whether altium_monkey does as meant, so that etchy accepts it.
    pub right: bool,
}

pub fn forms() -> Vec<Form> {
    let mut out = Vec::new();
    let mut add = |name: String, project: Project, meant: bool, right: bool| {
        out.push(Form {
            name,
            project,
            meant,
            right,
        });
    };
    // A harness from the top sheet through one to the next, with a connector on the way.
    let all: &[(&str, &str)] = &[("X", ""), ("Y", ""), ("IN", "V")];
    for (name, on_way, inner, right) in [
        ("no connector", None, 0, true),
        ("a connector with everything", Some(all), 2, true),
        (
            "a connector without Y",
            Some(&[all[0], all[2]][..]),
            2,
            false,
        ),
        (
            "a connector without the harness in it",
            Some(&all[..2]),
            0,
            false,
        ),
        ("nothing on the harness in it", Some(all), 0, false),
        ("a harness in it without Q", Some(all), 1, false),
    ] {
        let mut draw = Draw::new(&["mid"]);
        let nested = |draw: &mut Draw, page: &str, entries: &[(&str, &str)], inner, names| {
            let at = (1000, 0);
            let points = draw.connector(page, at, Way::Right, entries, "H");
            let mut pins = Vec::new();
            for (point, (_, kind)) in points.into_iter().zip(entries) {
                if kind.is_empty() {
                    let name = format!("{names}{}", pins.len());
                    pins.push(draw.pin(page, point, Way::Right, &name));
                } else if inner > 0 {
                    let far = (point.0 + 100, point.1);
                    draw.line(page, 218, &[point, far]);
                    let own = &[("P", ""), ("Q", "")][..inner];
                    for end in draw.connector(page, far, Way::Right, own, "V") {
                        let name = format!("{names}{}", pins.len());
                        pins.push(draw.pin(page, end, Way::Right, &name));
                    }
                }
            }
            pins
        };
        draw.line("mid", 218, &[(1000, 0), (900, 0)]);
        let first = nested(&mut draw, "mid", all, 2, "A");
        draw.entry("mid", (900, 0), Way::Left, "N", "H", "way");
        draw.port("way", (500, 0), Way::Left, "N", "H");
        draw.line("way", 218, &[(500, 0), (1000, 0)]);
        draw.line("way", 218, &[(700, 0), (700, 1000)]);
        draw.entry("way", (700, 1000), Way::Right, "M", "H", "last");
        if let Some(entries) = on_way {
            nested(&mut draw, "way", entries, inner, "T");
        }
        draw.port("last", (900, 0), Way::Left, "M", "H");
        draw.line("last", 218, &[(900, 0), (1000, 0)]);
        let second = nested(&mut draw, "last", all, 2, "B");
        add(
            format!("on the way, {name}"),
            project(2, draw, [first, second]),
            true,
            right,
        );
    }
    for (port, symbol) in [("N", "U_low"), ("N", "Repeat(CH,1,2)"), ("OTHER", "U_low")] {
        // A port for one net beside a sheet entry for a harness.
        let mut draw = Draw::new(&["mid", "low"]);
        let harness = draw.free("mid");
        draw.entry("mid", harness, Way::Left, "N", "U", "deep");
        draw.source("mid", harness, Way::Right, Load::Harness, "H");
        draw.port("deep", (500, 500), Way::Left, "N", "U");
        draw.port("mid", (1000, 1000), Way::Left, port, "");
        let second = draw.source("mid", (1000, 1000), Way::Right, Load::One, "B");
        draw.entry_of("top", (1000, 1000), Way::Left, port, "", "mid", symbol);
        let first = draw.source("top", (1000, 1000), Way::Right, Load::One, "A");
        let channel = |n| second[0].replace(".1", &format!("_CH{n}.1"));
        let pins = match symbol {
            "U_low" => [first, second],
            _ => [vec![first[0].clone(); 2], vec![channel(1), channel(2)]],
        };
        let name = format!("port {port} beside a harness N, {symbol}");
        add(name, project(2, draw, pins), true, port != "N");
    }
    for has_bus in [false, true] {
        let mut draw = Draw::new(&["mid", "low"]);
        let at = (1000, 1000);
        draw.entry_of("mid", at, Way::Left, "N[0..1]", "", "low", "Repeat(CH,1,2)");
        if has_bus {
            draw.line("mid", 26, &[at, (1100, 1000)]);
        }
        draw.port("low", (500, 500), Way::Left, "N[0..1]", "");
        let own = draw.source("low", (500, 500), Way::Right, Load::Bus, "B");
        let channel = |n: usize| {
            let own = own
                .iter()
                .map(|pin| pin.replace(".1", &format!("_CH{n}.1")));
            own.collect::<Vec<_>>()
        };
        let pins = [channel(1), channel(2)];
        let name = format!("bus entry on a repeated symbol, with a bus: {has_bus}");
        add(name, project(2, draw, pins), true, has_bus);
    }
    for whole in [false, true] {
        // One sheet twice, each with a harness of its own, where one leaves out Y.
        let mut draw = Draw::new(&["mid", "low"]);
        draw.port("low", (500, 500), Way::Left, "N", "U");
        let below = draw.source("low", (500, 500), Way::Right, Load::Harness, "B");
        let mut first = Vec::new();
        for (symbol, y, entries) in [
            ("U_X", 1000, &[("X", ""), ("Y", "")][..]),
            (
                "U_Y",
                3000,
                &[("X", ""), ("Y", "")][..1 + usize::from(whole)],
            ),
        ] {
            draw.entry_of("mid", (900, y), Way::Left, "N", "U", "low", symbol);
            draw.line("mid", 218, &[(900, y), (1000, y)]);
            let points = draw.connector("mid", (1000, y), Way::Right, entries, "U");
            for (n, at) in points.into_iter().enumerate() {
                let name = format!("{}{n}", &symbol[2..]);
                first.push(draw.pin("mid", at, Way::Right, &name));
            }
        }
        // Y of the first is not to be joined to the pin below the second.
        let pins = [
            vec![first[1].clone()],
            vec![below[1].replace(".1", "_U_Y*.1")],
        ];
        let name = format!("entries of one name, both whole: {whole}");
        add(name, project(2, draw, pins), false, whole);
    }
    // The same with no connector on that line, and others elsewhere on the sheet.
    let (x, y) = (("X", ""), ("Y", ""));
    for (name, others, right) in [
        ("one without Y", &[&[x][..]][..], false),
        ("one without X", &[&[y]], false),
        ("one for X and one for Y", &[&[x], &[y]], true),
        ("one with both", &[&[x, y]], true),
    ] {
        for by_ports in [false, true] {
            let mut draw = Draw::new(&["mid", "way", "last"]);
            draw.flat = by_ports;
            draw.entry("mid", (900, 0), Way::Left, "N", "U", "way");
            let first = draw.source("mid", (900, 0), Way::Right, Load::Harness, "A");
            draw.port("way", (0, 0), Way::Left, "N", "U");
            draw.line("way", 218, &[(0, 0), (100, 0)]);
            draw.entry("way", (100, 0), Way::Right, "M", "U", "last");
            for (n, entries) in (1..).zip(others) {
                let at = (100, -500 * n);
                draw.line("way", 218, &[(0, at.1), at]);
                for end in draw.connector("way", at, Way::Right, entries, "U") {
                    let part = format!("T{}", draw.next_id());
                    draw.pin("way", end, Way::Right, &part);
                }
            }
            draw.port("last", (900, 0), Way::Left, "M", "U");
            let second = draw.source("last", (900, 0), Way::Right, Load::Harness, "B");
            let name = format!("through a sheet with other connectors, {name}, {by_ports}");
            let mode = if by_ports { 3 } else { 2 };
            add(name, project(mode, draw, [first, second]), true, right);
        }
    }
    // One sheet twice, each with a bus of its own that has no label.
    let mut twice = used_twice(Kind::RangeEntry, Kind::RangePort);
    let (first, second) = twice.pins[0].split_at(2);
    twice.pins = [first.to_vec(), second.to_vec()];
    add(
        "buses of a sheet that is used twice".into(),
        twice,
        false,
        true,
    );
    // The same with nothing else on those buses.
    let mut draw = Draw::new(&["mid", "low"]);
    draw.port("low", (500, 500), Way::Left, "N[0..1]", "");
    let below = draw.source("low", (500, 500), Way::Right, Load::Bus, "B");
    for (symbol, y) in [("U_X", 1000), ("U_Y", 2000)] {
        draw.entry_of("mid", (1000, y), Way::Left, "N[0..1]", "", "low", symbol);
        draw.line("mid", 26, &[(1000, y), (1200, y)]);
    }
    let own = |symbol: &str| {
        let own = below
            .iter()
            .map(|pin| pin.replace(".1", &format!("_{symbol}*.1")));
        own.collect::<Vec<_>>()
    };
    let name = "buses of a sheet that is used twice, to nowhere";
    let pins = [own("U_X"), own("U_Y")];
    add(name.into(), project(2, draw, pins), false, false);
    // Two buses without a label, with one name in common.
    let mut draw = Draw::new(&["mid"]);
    let mut pins = Vec::new();
    for (range, below, y) in [("D[0..1]", "Alow", 1000), ("D[1..2]", "Blow", 2000)] {
        draw.line("mid", 26, &[(1000, y), (1200, y)]);
        draw.entry("mid", (1000, y), Way::Left, range, "", below);
        draw.port(below, (500, 500), Way::Left, range, "");
        pins.push(draw.source(below, (500, 500), Way::Right, Load::Bus, &below[..1]));
    }
    let pins = [vec![pins[0][1].clone()], vec![pins[1][0].clone()]];
    let name = "buses without labels for ranges that overlap";
    add(name.into(), project(2, draw, pins), false, false);
    for (label, has_label) in [("D1", false), ("D1", true), ("E1", false)] {
        // A bus that has its name only from a sheet entry, and that name elsewhere.
        let mut draw = Draw::new(&["mid", "low"]);
        draw.line("mid", 26, &[(1000, 1000), (1200, 1000)]);
        draw.entry("mid", (1000, 1000), Way::Left, "D[0..1]", "", "low");
        if has_label {
            draw.label("mid", (1100, 1000), "D[0..1]");
        }
        draw.port("low", (500, 500), Way::Left, "D[0..1]", "");
        let below = draw.source("low", (500, 500), Way::Right, Load::Bus, "B");
        draw.label("mid", (3000, 3000), label);
        let first = draw.source("mid", (3000, 3000), Way::Right, Load::One, "A");
        let name = format!("bus without a label and {label}, label: {has_label}");
        let pins = [first, vec![below[1].clone()]];
        let right = has_label || label == "E1";
        add(name, project(2, draw, pins), has_label, right);
    }
    out
}
