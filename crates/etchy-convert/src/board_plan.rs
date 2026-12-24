//! What a KiCad board file should plot, worked out from the file itself.
//!
//! KiCad reports success for a board with an unfilled zone or with tracks on a layer
//! that is switched off, and leaves the copper out. So etchy reads the board first and
//! then looks for everything in what KiCad wrote.

use std::collections::{BTreeMap, BTreeSet};

use etchy_kicad::{parse_with_limits, Limits, Node};

use crate::sheets::{head, lists, plainly_written, value, version};
use crate::ConvertError;

/// The format of KiCad 6. The first one where a layer row has KiCad's own name and the
/// user's name apart.
const OLDEST_FORMAT: u64 = 20211014;

/// The last format of each KiCad version that etchy knows, for messages and to tell
/// whether a KiCad can read a file.
const FORMATS: [(u64, u64); 5] = [
    (6, 20211014),
    (7, 20221018),
    (8, 20240108),
    (9, 20241229),
    (10, 20260206),
];

/// The first KiCad version that reads a board format, or `None` if it is newer than
/// etchy knows.
pub(crate) fn kicad_for(format: u64) -> Option<u64> {
    let known = FORMATS.iter().find(|(_, last)| format <= *last);
    known.map(|(kicad, _)| *kicad)
}

/// What KiCad should write for one board.
#[derive(Clone, Debug, Default)]
pub struct BoardPlan {
    /// KiCad's own names (`F.Cu`) of the layers to plot, in stack order.
    pub layers: Vec<String>,
    /// Layers with something on them that are not plotted.
    pub left_out: Vec<String>,
    /// The first and last layer of each kind of plated hole.
    pub drill_spans: BTreeSet<(String, String)>,
    /// Back-drilled holes, which have a file of their own per span.
    pub backdrill_spans: BTreeSet<(String, String)>,
    pub plated: bool,
    pub non_plated: bool,
    /// Zones that were never filled.
    pub unfilled: Vec<UnfilledZone>,
    /// Zones that were filled and have no copper on a layer, as where another zone covers
    /// all of it.
    pub without_copper: Vec<UnfilledZone>,
    /// Plot settings in the board that etchy does not use, by name, as they are written.
    pub plot_settings: BTreeMap<String, String>,
    /// What a fab gets from KiCad in no file, or what etchy can't compare.
    pub notes: Vec<String>,
    /// The file's format.
    pub format: u64,
    /// The KiCad that saved it. Before KiCad 8 files do not say.
    pub saved_by: Option<String>,
    /// The diameter in nm of every hole, by the drill file it belongs in.
    pub(crate) holes: BTreeMap<DrillFile, Vec<Option<i64>>>,
    /// What has to be drawn on the plotted layers.
    pub(crate) drawn: Vec<Drawn>,
    /// The layers of the board, in the order of [`LayerSet`].
    pub(crate) all_layers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfilledZone {
    pub net: String,
    pub name: String,
    pub layers: Vec<String>,
}

/// One of the drill files KiCad writes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DrillFile {
    NonPlated,
    Plated(String, String),
    Back(String, String),
}

/// An item of the file and points of it, in nm. At least one of the points has to be in
/// the plot of each of its layers. No points means that there has to be something there.
///
/// It is one entry for all layers: a small file can have very many vias that each go
/// through all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub what: &'static str,
    pub line: usize,
    pub layers: LayerSet,
    pub any_of: Vec<Point>,
}

/// Some of a board's layers: a bit for each, in the order of its table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LayerSet(u128);

impl LayerSet {
    fn one(at: usize) -> Self {
        Self(1 << at)
    }

    pub fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn has(self, at: usize) -> bool {
        self.0 >> at & 1 == 1
    }
}

/// The most copper layers that KiCad has, and the most layers of all kinds.
const MAX_COPPER: usize = 32;
const MAX_LAYERS: usize = 128;

/// Words and brackets in one file. KiCad's largest demo, of 85 MB, has 12 million.
const MAX_NODES: usize = 16_000_000;
/// More than this in one board is no design.
const MAX_ITEMS: usize = 5_000_000;
const MAX_UNFILLED: usize = 10_000;

pub(crate) type Point = (i64, i64);

fn bad<T>(what: impl Into<String>) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what.into()))
}

/// Works out what KiCad should plot. The message of an error continues the name of the
/// file: "is not a KiCad board".
pub fn plan_board(bytes: &[u8]) -> Result<BoardPlan, ConvertError> {
    plan_tree(&read_tree(bytes)?)
}

/// Reads a board, or refuses it if KiCad could read it in another way than etchy.
pub(crate) fn read_tree(bytes: &[u8]) -> Result<Node, ConvertError> {
    read_counted(bytes).map(|(root, _)| root)
}

/// The same, with the number of words and lists in it.
pub(crate) fn read_counted(bytes: &[u8]) -> Result<(Node, usize), ConvertError> {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        return bad(
            "starts with a byte order mark, which KiCad does not accept; save it as UTF-8 \
             without one",
        );
    }
    if bytes.starts_with(b"PCBNEW-BOARD") {
        return bad("is from KiCad 3 or earlier; open and save it in a newer KiCad first");
    }
    if !plainly_written(bytes, true) {
        return bad(
            "is not written the way KiCad writes its files (a comment, or a quote inside a \
             word); open and save it in KiCad first",
        );
    }
    let limits = Limits {
        max_node_count: MAX_NODES,
        ..Limits::default()
    };
    match parse_with_limits(bytes, limits) {
        Ok(board) => {
            let count = board.node_count();
            Ok((board.root, count))
        }
        Err(e) => bad(format!("can't be read: {e}")),
    }
}

pub(crate) fn plan_tree(root: &Node) -> Result<BoardPlan, ConvertError> {
    let Some(format) = version(root) else {
        return bad("does not start with its file format");
    };
    if format < OLDEST_FORMAT {
        return bad("is in a format from before KiCad 6; open and save it in a newer KiCad first");
    }
    let saved_by = value(root, "generator_version").map(String::from);
    if kicad_for(format).is_none() {
        let by = saved_by.map(|v| format!(", saved by KiCad {v}"));
        return bad(format!(
            "has a file format that this etchy does not know ({format}{}); it reads boards up \
             to KiCad 10",
            by.unwrap_or_default()
        ));
    }
    let layers = Layers::read(root)?;
    let to_plot = layers.to_plot();
    let plotted = to_plot.iter().filter_map(|name| layers.find(name));
    let mut plan = BoardPlan {
        layers: to_plot.clone(),
        all_layers: layers.all.clone(),
        format,
        saved_by,
        ..BoardPlan::default()
    };
    let mut reader = Reader {
        used: LayerSet::default(),
        plotted: plotted.fold(LayerSet::default(), LayerSet::with),
        masks: layers.sides(".Mask"),
        something: LayerSet::default(),
        lost_openings: BTreeSet::new(),
        tiny: (0, (0, 0)),
        layers,
        plan: &mut plan,
    };
    for node in root.as_list().unwrap_or_default() {
        reader.item(node, None)?;
    }
    if let (count @ 1.., (x, y)) = reader.tiny {
        return bad(format!(
            "has {count} vias or pads with almost no drill, the first at {:.3}, {:.3} mm; KiCad \
             writes a drill of 0 mm for them, which no one can make or compare. Give them a \
             real drill size",
            x as f64 / 1e6,
            y as f64 / 1e6
        ));
    }
    let lost: Vec<String> = reader.lost_openings.iter().cloned().collect();
    let (used, plotted, layers) = (reader.used, reader.plotted, reader.layers);
    if !lost.is_empty() {
        plan.notes.push(format!(
            "the board has pads with openings on {}, which it does not have; no one gets those",
            lost.join(" and ")
        ));
    }
    plan.left_out = layers.names(used.without(plotted));
    let outline = layers.find("Edge.Cuts").unwrap_or_default();
    if used.and(outline).is_empty() {
        plan.notes
            .push("the board has no outline: nothing is drawn on Edge.Cuts".into());
    }
    plan.notes.extend(notes(root));
    plan.plot_settings = plot_settings(root);
    let through = (String::from("F.Cu"), String::from("B.Cu"));
    for file in plan.holes.keys() {
        match file {
            DrillFile::NonPlated => plan.non_plated = true,
            DrillFile::Plated(from, to) => {
                plan.plated |= *from == through.0 && *to == through.1;
                plan.drill_spans.insert((from.clone(), to.clone()));
            }
            DrillFile::Back(from, to) => {
                plan.backdrill_spans.insert((from.clone(), to.clone()));
            }
        }
    }
    Ok(plan)
}

/// Everything that is plotted besides copper, in the order of the board from the top.
const ABOVE: [&str; 3] = ["F.SilkS", "F.Paste", "F.Mask"];
const BELOW: [&str; 4] = ["B.Mask", "B.Paste", "B.SilkS", "Edge.Cuts"];

/// The layers of a board, by KiCad's own names.
pub(crate) struct Layers {
    copper: Vec<String>,
    /// All that the board has, the copper first.
    all: Vec<String>,
}

impl Layers {
    pub fn read(root: &Node) -> Result<Self, ConvertError> {
        let mut tables = lists(root, "layers");
        let (Some(table), None) = (tables.next(), tables.next()) else {
            return bad("does not have one table of layers");
        };
        let rows = table.as_list().unwrap_or_default();
        // Before anything is made of them.
        if rows.len() > MAX_LAYERS {
            return bad(format!("has more than the {MAX_LAYERS} layers KiCad has"));
        }
        let (mut copper, mut all) = (Vec::new(), Vec::new());
        for row in rows.iter().skip(1) {
            let row = row.as_list().unwrap_or_default();
            let text = |n: usize| row.get(n).and_then(Node::text);
            let (Some(name), Some(kind)) = (text(1), text(2)) else {
                return bad("has a row in its table of layers that etchy can't read");
            };
            if all.iter().any(|n| n == name) {
                return bad(format!("has the layer {name} twice"));
            }
            // KiCad takes the first layers for copper, up to one that is not by its type,
            // and does not look at the names. Later on the type does not matter.
            let copper_type = matches!(kind, "signal" | "power" | "mixed" | "jumper");
            let is_first = all.len() == copper.len();
            let is_copper = name.ends_with(".Cu");
            if is_copper != (is_first && copper_type) {
                return bad(format!(
                    "has the layer {name} as {kind} in a place where it can't be"
                ));
            }
            if is_copper {
                copper.push(name.to_string());
            }
            all.push(name.to_string());
        }
        let last = copper.len().saturating_sub(1);
        for (n, name) in copper.iter().enumerate() {
            let should = match n {
                0 => "F.Cu".to_string(),
                n if n == last => "B.Cu".into(),
                n => format!("In{n}.Cu"),
            };
            if *name != should {
                return bad(format!(
                    "has the copper layer {name} where {should} should be"
                ));
            }
        }
        if copper.len() < 2 {
            return bad("has fewer than two copper layers");
        }
        if copper.len() > MAX_COPPER {
            return bad(format!(
                "has {} copper layers, and KiCad has {MAX_COPPER} at most",
                copper.len()
            ));
        }
        Ok(Self { copper, all })
    }

    fn to_plot(&self) -> Vec<String> {
        let has = |name: &&&str| self.all.iter().any(|n| n == **name);
        let some = |names: &[&str]| -> Vec<String> {
            names.iter().filter(has).map(|n| n.to_string()).collect()
        };
        [some(&ABOVE), self.copper.clone(), some(&BELOW)].concat()
    }

    pub fn find(&self, name: &str) -> Option<LayerSet> {
        let at = self.all.iter().position(|n| n == name)?;
        Some(LayerSet::one(at))
    }

    /// The front and back layer of a kind. The board may have only one of them.
    fn sides(&self, rest: &str) -> LayerSet {
        let sides = ["F", "B"].map(|side| self.find(&format!("{side}{rest}")));
        let sides = sides.into_iter().flatten();
        sides.fold(LayerSet::default(), LayerSet::with)
    }

    /// The copper is first in the table.
    fn copper(&self, from: usize, to: usize) -> LayerSet {
        let layers = (from..=to).map(LayerSet::one);
        layers.fold(LayerSet::default(), LayerSet::with)
    }

    pub fn names(&self, layers: LayerSet) -> Vec<String> {
        let all = self.all.iter().enumerate();
        all.filter(|(at, _)| layers.has(*at))
            .map(|(_, name)| name.clone())
            .collect()
    }

    pub fn all_copper(&self) -> LayerSet {
        self.copper(0, self.copper.len() - 1)
    }

    /// The copper from the first to the last of these.
    pub fn between(&self, layers: LayerSet) -> LayerSet {
        let on = |at: &usize| layers.has(*at);
        let first = (0..self.copper.len()).find(on);
        let last = (0..self.copper.len()).rev().find(on);
        match (first, last) {
            (Some(first), Some(last)) => self.copper(first, last),
            _ => LayerSet::default(),
        }
    }

    /// The layers that a name in the file stands for: itself, or several for `*.Cu`.
    /// `None` is a layer that the board does not have.
    fn named(&self, name: &str) -> Option<LayerSet> {
        let last = self.copper.len() - 1;
        match name {
            "*.Cu" => Some(self.all_copper()),
            "*In.Cu" => Some(self.copper(1, last - 1)),
            "F&B.Cu" => Some(self.sides(".Cu")),
            "*.Adhes" | "*.Paste" | "*.Mask" | "*.SilkS" | "*.Fab" | "*.CrtYd" => {
                Some(self.sides(&name[1..]))
            }
            _ => self.find(name),
        }
    }

    /// Every layer named for an item, leaving out those that the board does not have.
    pub fn set_of(&self, node: &Node) -> LayerSet {
        let sets = names_of(node).filter_map(|name| self.named(name));
        sets.fold(LayerSet::default(), LayerSet::with)
    }
}

/// The names of the layers that an item is on, as they are written.
fn names_of(node: &Node) -> impl Iterator<Item = &str> {
    let all = lists(node, "layer").chain(lists(node, "layers"));
    let names = all.flat_map(|l| l.as_list().unwrap_or_default().iter().skip(1));
    // `(layer "F.SilkS" knockout)`
    names.filter_map(Node::text).filter(|n| *n != "knockout")
}

/// Whether a layer with this name is one that is plotted.
fn would_be_plotted(name: &str) -> bool {
    let kinds = [".Cu", ".Mask", ".Paste", ".SilkS", ".Silkscreen"];
    name == "Edge.Cuts" || kinds.iter().any(|kind| name.ends_with(kind))
}

/// Where a footprint is and how it is turned.
#[derive(Clone, Copy)]
struct Place {
    at: Point,
    angle: f64,
}

impl Place {
    fn read(node: &Node) -> Result<Self, ConvertError> {
        let Some(at) = lists(node, "at").next() else {
            return Ok(Self {
                at: (0, 0),
                angle: 0.0,
            });
        };
        let has_angle = at.as_list().is_some_and(|l| l.get(3).is_some());
        Ok(Self {
            at: point(at)?,
            angle: if has_angle { number(at, 3)? } else { 0.0 },
        })
    }

    /// A point given from here, on the board. Y points down and angles are counter-clockwise.
    fn point(&self, (x, y): Point) -> Point {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (x, y) = (x as f64, y as f64);
        (
            self.at.0 + (x * cos + y * sin).round() as i64,
            self.at.1 + (y * cos - x * sin).round() as i64,
        )
    }
}

fn number(node: &Node, at: usize) -> Result<f64, ConvertError> {
    let text = node.as_list().and_then(|l| l.get(at)).and_then(Node::text);
    match text.and_then(|t| t.parse::<f64>().ok()) {
        Some(n) if n.is_finite() => Ok(n),
        _ => bad(format!(
            "has no number where one should be, at line {}",
            node.span.start.line
        )),
    }
}

/// A length in mm, in nm.
fn length(node: &Node, at: usize) -> Result<i64, ConvertError> {
    Ok((number(node, at)? * 1e6).round() as i64)
}

fn point(node: &Node) -> Result<Point, ConvertError> {
    Ok((length(node, 1)?, length(node, 2)?))
}

/// The point in `(name x y)` inside `node`.
fn point_of(node: &Node, name: &str) -> Result<Point, ConvertError> {
    match lists(node, name).next() {
        Some(at) => point(at),
        None => bad(format!(
            "has an item with no {name}, at line {}",
            node.span.start.line
        )),
    }
}

/// Whether `node` has the word `name` or `(name yes)`.
pub(crate) fn is_set(node: &Node, name: &str) -> bool {
    let children = node.as_list().unwrap_or_default();
    let word = children.iter().skip(1).any(|n| n.as_atom() == Some(name));
    word || lists(node, name).any(|n| {
        let text = n.as_list().and_then(|l| l.get(1)).and_then(Node::text);
        matches!(text, None | Some("yes" | "true"))
    })
}

struct Reader<'a> {
    layers: Layers,
    /// Every layer with something on it.
    used: LayerSet,
    plotted: LayerSet,
    masks: LayerSet,
    /// Layers with openings for pads that the board does not have.
    lost_openings: BTreeSet<String>,
    /// Holes too small to be holes, and the first of them.
    tiny: (usize, Point),
    /// Layers that are known to have something on them.
    something: LayerSet,
    plan: &'a mut BoardPlan,
}

impl Reader<'_> {
    /// Reads one item of the board, or of a footprint that is at `place`.
    fn item(&mut self, node: &Node, place: Option<Place>) -> Result<(), ConvertError> {
        let on_board = |p: Point| place.map_or(p, |place| place.point(p));
        match head(node) {
            Some("footprint" | "module") => {
                let place = Place::read(node)?;
                for child in node.as_list().unwrap_or_default() {
                    self.item(child, Some(place))?;
                }
            }
            Some("segment") => {
                self.need_copper(node, "track")?;
                let points = vec![point_of(node, "start")?, point_of(node, "end")?];
                self.draw(node, "track", points)?;
            }
            Some("arc") => {
                self.need_copper(node, "track")?;
                self.draw(node, "curved track", vec![point_of(node, "end")?])?;
            }
            Some("via") => self.via(node)?,
            Some("pad") => self.pad(node, place)?,
            Some("zone") => self.zone(node)?,
            Some("gr_line" | "fp_line") => {
                // Of a dashed line the ends need not be there.
                let stroke = lists(node, "stroke").next();
                let dashed = stroke.and_then(|s| value(s, "type"));
                let points = match dashed {
                    None | Some("solid" | "default") => vec![
                        on_board(point_of(node, "start")?),
                        on_board(point_of(node, "end")?),
                    ],
                    _ => vec![],
                };
                self.draw(node, "line", points)?;
            }
            Some(
                "gr_arc" | "gr_curve" | "gr_poly" | "gr_circle" | "gr_rect" | "fp_arc" | "fp_curve"
                | "fp_poly" | "fp_circle" | "fp_rect" | "barcode",
            ) => self.draw(node, "shape", vec![])?,
            Some("gr_text" | "fp_text" | "property" | "gr_text_box" | "fp_text_box") => {
                let text = node.as_list().unwrap_or_default();
                // `(gr_text "x")`, `(fp_text user "x")`, `(property "Value" "x")`
                let words = text.iter().skip(1).take(2).map_while(Node::text);
                let shown = words.last().is_some_and(|t| !t.trim().is_empty());
                let hidden = is_set(node, "hide")
                    || lists(node, "effects").any(|effects| is_set(effects, "hide"));
                if shown && !hidden {
                    self.mark(node)?;
                }
            }
            Some("table" | "dimension" | "target" | "point") => {
                self.mark(node)?;
            }
            Some("image") => {
                let on = self.mark(node)?.and(self.plotted);
                for layer in self.layers.names(on) {
                    let note = format!("KiCad does not plot the picture on {layer}");
                    if !self.plan.notes.contains(&note) {
                        self.plan.notes.push(note);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The layers an item is on. KiCad says nothing about one on a layer that the board
    /// does not have, and plots it nowhere. That is an error if there is something to lose.
    fn layers_of(&mut self, node: &Node) -> Result<LayerSet, ConvertError> {
        let mut found = LayerSet::default();
        let mut missing = Vec::new();
        for name in names_of(node) {
            match self.layers.named(name) {
                Some(layers) => found = found.with(layers),
                None => missing.push(name),
            }
        }
        let is_pad = head(node) == Some("pad");
        let has_copper = !found.and(self.layers.all_copper()).is_empty();
        for name in missing.into_iter().filter(|name| would_be_plotted(name)) {
            if is_pad && !name.ends_with(".Cu") {
                self.lost_openings.insert(name.to_string());
            } else if !(is_pad && has_copper) {
                return bad(format!(
                    "has something on the layer {name}, which is not in its table of layers, \
                     at line {}; KiCad would leave it out",
                    node.span.start.line
                ));
            }
        }
        Ok(found)
    }

    fn mark(&mut self, node: &Node) -> Result<LayerSet, ConvertError> {
        let layers = self.layers_of(node)?;
        self.used = self.used.with(layers);
        Ok(layers)
    }

    fn need_copper(&mut self, node: &Node, what: &str) -> Result<(), ConvertError> {
        if !self
            .layers_of(node)?
            .and(self.layers.all_copper())
            .is_empty()
        {
            return Ok(());
        }
        bad(format!(
            "has a {what} on no copper layer, at line {}; KiCad would leave it out",
            node.span.start.line
        ))
    }

    /// Notes that an item has to be on each of its layers.
    fn draw(
        &mut self,
        node: &Node,
        what: &'static str,
        any_of: Vec<Point>,
    ) -> Result<(), ConvertError> {
        let layers = self.mark(node)?;
        self.expect(layers, node, what, any_of)
    }

    fn expect(
        &mut self,
        layers: LayerSet,
        node: &Node,
        what: &'static str,
        any_of: Vec<Point>,
    ) -> Result<(), ConvertError> {
        let line = node.span.start.line;
        let layers = layers.and(self.plotted);
        // KiCad makes one shape of a whole mask, so nothing keeps its points there.
        let mut anything = layers.and(self.masks);
        let mut points = layers.without(self.masks);
        if any_of.is_empty() {
            (anything, points) = (layers, LayerSet::default());
        }
        let drawn = &mut self.plan.drawn;
        if !points.is_empty() {
            drawn.push(Drawn {
                what,
                line,
                layers: points,
                any_of,
            });
        }
        // One item without points says as much as many.
        let anything = anything.without(self.something);
        self.something = self.something.with(anything);
        if !anything.is_empty() {
            drawn.push(Drawn {
                what,
                line,
                layers: anything,
                any_of: vec![],
            });
        }
        if drawn.len() > MAX_ITEMS {
            return bad(format!("has more than {MAX_ITEMS} items"));
        }
        Ok(())
    }

    fn via(&mut self, node: &Node) -> Result<(), ConvertError> {
        let at = point_of(node, "at")?;
        let named: Vec<&str> = lists(node, "layers")
            .flat_map(|n| n.as_list().unwrap_or_default().iter().skip(1))
            .filter_map(Node::text)
            .collect();
        let [first, last] = named[..] else {
            return bad(format!(
                "has a via that is not on two layers, at line {}",
                node.span.start.line
            ));
        };
        let mut from = self.copper_at(first, node)?;
        let mut to = self.copper_at(last, node)?;
        if from > to {
            (from, to) = (to, from);
        }
        // Without one of these words it is a through via for KiCad, whatever its layers.
        let children = node.as_list().unwrap_or_default();
        let is = |name: &str| children.iter().any(|n| n.as_atom() == Some(name));
        if !["blind", "buried", "micro"].iter().any(|kind| is(kind)) {
            (from, to) = (0, self.layers.copper.len() - 1);
        }
        let span = self.layers.copper(from, to);
        self.used = self.used.with(span);
        // Rings on layers where nothing connects can be left out on purpose.
        let all_rings = !is_set(node, "remove_unused_layers")
            && !is_set(node, "start_end_only")
            && lists(node, "padstack").next().is_none();
        if all_rings {
            self.expect(span, node, "via", vec![at])?;
        }
        let drill = lists(node, "drill").next();
        let drill = drill.map(|d| length(d, 1)).transpose()?;
        self.see_hole(drill, at);
        if drill != Some(0) {
            let file = DrillFile::Plated(
                self.layers.copper[from].clone(),
                self.layers.copper[to].clone(),
            );
            self.plan.holes.entry(file).or_default().push(drill);
        }
        for back in lists(node, "backdrill").chain(lists(node, "tertiary_drill")) {
            let size = lists(back, "size").next();
            let layers = lists(back, "layers").next();
            let names = layers.and_then(Node::as_list).unwrap_or_default();
            let name = |n: usize| names.get(n).and_then(Node::text);
            let (Some(size), Some(start), Some(end)) = (size, name(1), name(2)) else {
                return bad(format!(
                    "has a back-drilled via that etchy can't read, at line {}",
                    back.span.start.line
                ));
            };
            self.copper_at(start, node)?;
            self.copper_at(end, node)?;
            let size = length(size, 1)?;
            if size > 0 {
                let file = DrillFile::Back(start.into(), end.into());
                self.plan.holes.entry(file).or_default().push(Some(size));
            }
        }
        Ok(())
    }

    /// KiCad writes sizes with three digits after the point, so this one becomes 0.
    fn see_hole(&mut self, size: Option<i64>, at: Point) {
        if size.is_some_and(|size| (1..500).contains(&size)) {
            let (count, first) = self.tiny;
            self.tiny = (count + 1, if count == 0 { at } else { first });
        }
    }

    /// The place of a copper layer in the stack.
    fn copper_at(&self, name: &str, node: &Node) -> Result<usize, ConvertError> {
        match self.layers.copper.iter().position(|n| n == name) {
            Some(at) => Ok(at),
            None => bad(format!(
                "has a via to {name}, which is not one of its copper layers, at line {}",
                node.span.start.line
            )),
        }
    }

    fn pad(&mut self, node: &Node, place: Option<Place>) -> Result<(), ConvertError> {
        let line = node.span.start.line;
        let words = node.as_list().unwrap_or_default();
        let word = |n: usize| words.get(n).and_then(Node::text).unwrap_or_default();
        let (kind, shape) = (word(2), word(3));
        let mut layers = self.mark(node)?;
        if kind == "thru_hole" {
            // KiCad gives a plated hole a ring on every layer, also where the file has
            // `F&B.Cu` for it.
            layers = layers.with(self.layers.all_copper());
        }

        let own = Place::read(node)?;
        // A pad's angle is from the board and not from its footprint.
        let turn = Place {
            at: (0, 0),
            angle: own.angle,
        };
        let centre = place.map_or(own.at, |place| place.point(own.at));
        let drill = lists(node, "drill").next();
        let offset = drill.and_then(|d| lists(d, "offset").next());
        let offset = turn.point(offset.map(point).transpose()?.unwrap_or((0, 0)));
        let drawn_at = (centre.0 + offset.0, centre.1 + offset.1);

        let sizes = drill.map(|d| d.as_list().unwrap_or_default());
        let sizes: Vec<f64> = sizes
            .unwrap_or_default()
            .iter()
            .filter_map(|n| n.as_atom()?.parse().ok())
            .collect();
        let hole = sizes.iter().map(|mm| (mm * 1e6).round() as i64).min();
        match (kind, hole) {
            ("thru_hole" | "np_thru_hole", Some(0)) | ("smd" | "connect", _) => {}
            ("np_thru_hole", None) => {
                return bad(format!("has a hole with no size, at line {line}"));
            }
            ("np_thru_hole", hole) => {
                let holes = self.plan.holes.entry(DrillFile::NonPlated);
                holes.or_default().push(hole);
            }
            ("thru_hole", hole) => {
                let file = DrillFile::Plated("F.Cu".into(), "B.Cu".into());
                self.plan.holes.entry(file).or_default().push(hole);
            }
            _ => return bad(format!("has a pad of an unknown kind, at line {line}")),
        }

        // An opening can be smaller than its pad, but not all of them are gone.
        let openings = layers.without(self.layers.all_copper());
        self.expect(openings, node, "pad", vec![])?;
        if kind.ends_with("thru_hole") {
            self.see_hole(hole.or(Some(1)), centre);
        }
        let plain = matches!(shape, "circle" | "oval" | "rect" | "roundrect")
            && kind != "np_thru_hole"
            && !is_set(node, "remove_unused_layers")
            && lists(node, "padstack").next().is_none()
            && lists(node, "size").all(|s| length(s, 1).is_ok_and(|n| n > 0));
        if plain {
            self.expect(
                layers.and(self.layers.all_copper()),
                node,
                "pad",
                vec![drawn_at],
            )?;
        }
        Ok(())
    }

    fn zone(&mut self, node: &Node) -> Result<(), ConvertError> {
        if lists(node, "keepout").next().is_some() {
            return Ok(());
        }
        let layers = self.mark(node)?;
        let mut filled = LayerSet::default();
        for area in lists(node, "filled_polygon") {
            // Without a layer it is on the zone's only one.
            let on = Some(self.layers_of(area)?).filter(|on| !on.is_empty());
            let on = on.unwrap_or(layers);
            let points = lists(area, "pts").flat_map(|p| p.as_list().unwrap_or_default());
            let points = points.filter(|p| head(p) == Some("xy")).take(20);
            let points = points.map(point).collect::<Result<Vec<_>, _>>()?;
            if !points.is_empty() {
                self.expect(on, area, "filled area", points)?;
                filled = filled.with(on);
            }
        }
        let missing = layers.and(self.plotted).without(filled);
        if !missing.is_empty() {
            // `(fill yes ...)` is a zone that has been filled.
            let mut fills = lists(node, "fill").flat_map(|f| f.as_list().unwrap_or_default());
            let was_filled = fills.any(|word| word.as_atom() == Some("yes"));
            let list = match was_filled {
                true => &mut self.plan.without_copper,
                false => &mut self.plan.unfilled,
            };
            if list.len() >= MAX_UNFILLED {
                return bad(format!("has more than {MAX_UNFILLED} zones without copper"));
            }
            let net = value(node, "net_name").or_else(|| {
                // From KiCad 10 the net itself is the name.
                value(node, "net").filter(|n| n.parse::<u64>().is_err())
            });
            list.push(UnfilledZone {
                net: net.unwrap_or_default().into(),
                name: value(node, "name").unwrap_or_default().into(),
                layers: self.layers.names(missing),
            });
        }
        Ok(())
    }
}

/// Settings for Gerbers that a board has saved and etchy does not use, where they differ
/// from what it does use. They change what a maker gets.
fn plot_settings(root: &Node) -> BTreeMap<String, String> {
    let setup = lists(root, "setup").flat_map(|n| lists(n, "pcbplotparams"));
    let mut found = BTreeMap::new();
    for line in setup.flat_map(|n| n.as_list().unwrap_or_default()) {
        let (Some(name), Some(words)) = (head(line), line.as_list()) else {
            continue;
        };
        let text = words.get(1).and_then(Node::text).unwrap_or_default();
        let is_on = matches!(text, "yes" | "true");
        let differs = match name {
            "subtractmaskfromsilk"
            | "useauxorigin"
            | "mirror"
            | "psnegative"
            | "plotinvisibletext" => is_on,
            "plotreference" | "plotvalue" | "plotfptext" | "excludeedgelayer" => !is_on,
            // A bit for each layer that is drawn on all the others.
            "plot_on_all_layers_selection" => text
                .trim_start_matches("0x")
                .bytes()
                .any(|b| b != b'0' && b != b'_'),
            "gerberprecision" => text != "6",
            _ => false,
        };
        if differs {
            found.insert(name.to_string(), text.to_string());
        }
    }
    found
}

/// What KiCad puts in none of the files.
fn notes(root: &Node) -> Vec<String> {
    let mut notes = Vec::new();
    let vias: Vec<&Node> = lists(root, "via").collect();
    let footprints = lists(root, "footprint").chain(lists(root, "module"));
    let pads: Vec<&Node> = footprints.flat_map(|f| lists(f, "pad")).collect();
    let count =
        |nodes: &[&Node], what: &dyn Fn(&Node) -> bool| nodes.iter().filter(|n| what(n)).count();
    let machined = |n: &Node| {
        ["front_post_machining", "back_post_machining"]
            .iter()
            .any(|name| lists(n, name).next().is_some())
    };
    let bored = count(&vias, &machined) + count(&pads, &machined);
    if bored > 0 {
        notes.push(format!(
            "{bored} holes have a counterbore or countersink, which etchy does not compare"
        ));
    }
    let back = |n: &Node| {
        ["backdrill", "tertiary_drill"]
            .iter()
            .any(|name| lists(n, name).next().is_some())
    };
    let back = count(&pads, &back);
    if back > 0 {
        notes.push(format!(
            "{back} pads are back-drilled, which KiCad puts in no drill file, so etchy does not \
             compare it"
        ));
    }
    let protected = |n: &Node| {
        ["covering", "plugging", "filling", "capping"]
            .iter()
            .flat_map(|name| lists(n, name))
            .any(says_yes)
    };
    let setup = lists(root, "setup").any(protected);
    if setup || vias.iter().any(|via| protected(via)) {
        notes.push(
            "vias are filled, capped, plugged or covered, which etchy does not compare".into(),
        );
    }
    let variants = lists(root, "variants").flat_map(|v| lists(v, "variant"));
    let names: Vec<&str> = variants.filter_map(|v| value(v, "name")).collect();
    if !names.is_empty() {
        notes.push(format!(
            "the design variants {} are not compared, only the board without a variant",
            names.join(", ")
        ));
    }
    notes
}

/// Whether there is a `yes` anywhere in a setting, as in `(covering (front yes) (back no))`.
fn says_yes(node: &Node) -> bool {
    let children = node.as_list().unwrap_or_default();
    children
        .iter()
        .any(|n| n.as_atom() == Some("yes") || says_yes(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corpus(name: &str) -> Vec<u8> {
        let path = format!(
            "{}/../../corpus/native/kicad/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(path).unwrap()
    }

    fn fixture(name: &str) -> BoardPlan {
        plan_board(&corpus(&format!("fixtures/kicad7/{name}.kicad_pcb"))).unwrap()
    }

    const LAYERS: &str = r#"(0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal)
        (2 "B.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (1 "F.Mask" user) (25 "Edge.Cuts" user)
        (35 "F.Fab" user) (17 "Dwgs.User" user "User.Drawings") (31 "F.CrtYd" user)"#;

    fn text(version: &str, layers: &str, body: &str) -> String {
        format!("(kicad_pcb (version {version}) (generator \"pcbnew\") (layers {layers}) {body})")
    }

    fn plan(body: &str) -> BoardPlan {
        plan_board(text("20241229", LAYERS, body).as_bytes()).unwrap()
    }

    fn error(body: &str) -> String {
        let text = text("20241229", LAYERS, body);
        plan_board(text.as_bytes()).unwrap_err().to_string()
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn span(from: &str, to: &str) -> (String, String) {
        (from.into(), to.into())
    }

    #[test]
    fn lists_every_copper_layer_in_order() {
        let plan = plan_board(&corpus("mad_rp2040/old/Mad_RP2040.kicad_pcb")).unwrap();
        let copper: Vec<&String> = plan.layers.iter().filter(|l| l.ends_with(".Cu")).collect();
        assert_eq!(copper, ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]);
        assert_eq!(plan.layers.len(), 11);
        assert_eq!(plan.saved_by.as_deref(), Some("9.0"));
        assert!(plan.plated && plan.non_plated);
        assert!(plan.unfilled.is_empty(), "{:?}", plan.unfilled);
        assert_eq!(plan.drill_spans, [span("F.Cu", "B.Cu")].into());
        assert!(plan.left_out.contains(&"F.Fab".into()));
        assert_eq!(plan.notes, [""; 0]);
    }

    #[test]
    fn renamed_layer_uses_kicads_own_name() {
        assert_eq!(
            fixture("renamed_layer").layers,
            ["F.Cu", "B.Cu", "Edge.Cuts"]
        );
    }

    #[test]
    fn unfilled_zone_is_found() {
        let zone = UnfilledZone {
            net: "GND".into(),
            name: String::new(),
            layers: names(&["F.Cu"]),
        };
        // It says that it was filled, so there may be no room for copper.
        let plan = fixture("unfilled_zone");
        assert_eq!(plan.unfilled, []);
        assert_eq!(plan.without_copper, std::slice::from_ref(&zone));
        let text = corpus("fixtures/kicad7/unfilled_zone.kicad_pcb");
        let text = String::from_utf8(text)
            .unwrap()
            .replace("(fill yes", "(fill");
        let plan = plan_board(text.as_bytes()).unwrap();
        assert_eq!(plan.unfilled, [zone]);
        assert_eq!(plan.without_copper, []);
    }

    #[test]
    fn filled_zone_is_not() {
        assert_eq!(fixture("filled_zone").unfilled, []);
    }

    const OUTLINE: &str = "(polygon (pts (xy 0 0) (xy 1 0) (xy 1 1)))";
    const FILL: &str = r#"(filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 1 0) (xy 1 1)))"#;

    #[test]
    fn keepout_is_exempt() {
        let plan = plan(&format!(
            r#"(zone (net 0) (net_name "") (layers "*.Cu") (name "K")
            (keepout (tracks not_allowed) (copperpour not_allowed)) {OUTLINE})"#
        ));
        assert_eq!(plan.unfilled, []);
        assert_eq!(plan.left_out, [""; 0]);
    }

    #[test]
    fn zone_filled_on_one_of_two_layers_names_the_other() {
        // Also with the net as KiCad 10 writes it.
        for net in [r#"(net 1) (net_name "GND")"#, r#"(net "GND")"#] {
            let plan = plan(&format!(
                r#"(zone {net} (layers "F.Cu" "In1.Cu") (name "Z") {OUTLINE} {FILL})"#
            ));
            let zone = UnfilledZone {
                net: "GND".into(),
                name: "Z".into(),
                layers: names(&["In1.Cu"]),
            };
            assert_eq!(plan.unfilled, [zone]);
        }
        // Silkscreen is lost in the same way, but no one makes a fab file of drawings.
        assert_eq!(
            plan(&format!(r#"(zone (layer "F.SilkS") {OUTLINE})"#))
                .unfilled
                .len(),
            1
        );
        assert_eq!(
            plan(&format!(r#"(zone (layer "F.Fab") {OUTLINE})"#)).unfilled,
            []
        );
        // An area without a single point is none.
        let empty = r#"(filled_polygon (layer "F.Cu") (pts))"#;
        let plan = plan(&format!(r#"(zone (layer "F.Cu") {OUTLINE} {empty})"#));
        assert_eq!(plan.unfilled.len(), 1);
    }

    #[test]
    fn via_spans_are_listed() {
        let plan = fixture("via_spans");
        assert_eq!(
            plan.drill_spans,
            [
                span("F.Cu", "B.Cu"),
                span("F.Cu", "In1.Cu"),
                span("In1.Cu", "In2.Cu")
            ]
            .into()
        );
        assert!(plan.plated && !plan.non_plated);
    }

    #[test]
    fn a_via_without_a_kind_goes_through() {
        let via = |kind: &str, layers: &str| {
            plan(&format!(
                "(via {kind} (at 1 1) (size 1) (drill 0.5) (layers {layers}))"
            ))
        };
        let through = [span("F.Cu", "B.Cu")].into();
        assert_eq!(via("", r#""F.Cu" "In1.Cu""#).drill_spans, through);
        // The order in the file does not matter.
        assert_eq!(
            via("micro", r#""In1.Cu" "F.Cu""#).drill_spans,
            [span("F.Cu", "In1.Cu")].into()
        );
        let e = error(r#"(via blind (at 1 1) (size 1) (drill 0.5) (layers "F.Cu" "In9.Cu"))"#);
        assert!(e.contains("In9.Cu"), "{e}");
    }

    #[test]
    fn holes_are_counted_by_file() {
        let plan = plan(
            r#"(footprint "x" (layer "F.Cu") (at 0 0)
            (pad "1" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers "*.Cu" "*.Mask"))
            (pad "2" thru_hole oval (at 0 0) (size 2 2) (drill oval 1.2 0.8 (offset 0.1 0)) (layers "*.Cu"))
            (pad "" np_thru_hole circle (at 0 0) (size 3 3) (drill 3) (layers "*.Cu"))
            (pad "3" smd rect (at 0 0) (size 1 1) (drill (offset 0.1 0)) (layers "F.Cu")))
            (via (at 1 1) (size 1) (layers "F.Cu" "B.Cu"))
            (via (at 1 1) (size 1) (drill 0.5) (layers "F.Cu" "B.Cu")
                (backdrill (size 0.7) (layers "B.Cu" "In1.Cu")))"#,
        );
        let through = DrillFile::Plated("F.Cu".into(), "B.Cu".into());
        assert_eq!(
            plan.holes[&through],
            [Some(1_000_000), Some(800_000), None, Some(500_000)]
        );
        assert_eq!(plan.holes[&DrillFile::NonPlated], [Some(3_000_000)]);
        assert_eq!(plan.backdrill_spans, [span("B.Cu", "In1.Cu")].into());
    }

    #[test]
    fn left_out_layers_need_content() {
        assert_eq!(plan("").left_out, [""; 0]);
        let content = [
            (r#"(gr_line (start 0 0) (end 1 1) (layer "F.Fab"))"#, true),
            (r#"(gr_text "hello" (at 0 0) (layer "F.Fab"))"#, true),
            (r#"(gr_text " " (at 0 0) (layer "F.Fab"))"#, false),
            (
                r#"(footprint "x" (layer "F.Cu") (property "Value" "1k" (at 0 0) (layer "F.Fab")))"#,
                true,
            ),
            (
                r#"(footprint "x" (layer "F.Cu") (property "Value" "1k" (at 0 0) (layer "F.Fab") (hide yes)))"#,
                false,
            ),
            (
                r#"(footprint "x" (layer "F.Cu") (fp_text value "1k" (at 0 0) (layer "F.Fab") hide))"#,
                false,
            ),
            (
                r#"(footprint "x" (layer "F.Cu") (fp_text user "1k" (at 0 0) (layer "F.Fab") (effects (hide yes))))"#,
                false,
            ),
            (r#"(zone (layer "F.Fab"))"#, true),
        ];
        for (item, is_left_out) in content {
            let expected = if is_left_out { vec!["F.Fab"] } else { vec![] };
            assert_eq!(plan(item).left_out, expected, "{item}");
        }
    }

    #[test]
    fn unknown_file_version_is_an_error() {
        let read = |version: &str| {
            plan_board(text(version, LAYERS, "").as_bytes()).map_err(|e| e.to_string())
        };
        for known in ["20211014", "20221018", "20240108", "20241229", "20260206"] {
            assert!(read(known).is_ok(), "{known}");
        }
        assert!(read("20260207").unwrap_err().contains("20260207"));
        for old in ["20200119", "4", "020241229", "20241229x"] {
            assert!(read(old).is_err(), "{old}");
        }
        let twice = text("20241229", LAYERS, "(version 20211014)");
        assert!(plan_board(twice.as_bytes()).is_err());
    }

    /// A small file with every via on every layer must not come to more than the file.
    #[test]
    fn a_small_file_can_not_stand_for_a_lot() {
        let start = std::time::Instant::now();
        let table = |copper: usize| -> String {
            let inner = (1..copper - 1).map(|n| format!("({n} \"In{n}.Cu\" signal)"));
            let inner: String = inner.collect();
            format!("(0 \"F.Cu\" signal) {inner} (2 \"B.Cu\" signal)")
        };
        let vias = "(via (at 1 1) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\"))".repeat(20_000);
        let read = |copper| plan_board(text("20241229", &table(copper), &vias).as_bytes());
        for too_many in [34, 128, 129, 20_000] {
            let e = read(too_many).unwrap_err().to_string();
            assert!(e.contains("KiCad has"), "{e}");
        }
        // One entry for each via, whatever the number of layers.
        let plan = read(32).unwrap();
        assert_eq!(plan.drawn.len(), 20_000);
        assert_eq!((0..32).filter(|n| plan.drawn[0].layers.has(*n)).count(), 32);
        // The same layers named over and over.
        let names = "\"*.Cu\" ".repeat(100_000);
        let zone = format!("(zone (layers {names}) {OUTLINE})").repeat(3);
        let plan = plan_board(text("20241229", &table(32), &zone).as_bytes()).unwrap();
        assert_eq!(plan.unfilled.len(), 3);
        assert!(plan.unfilled.iter().all(|z| z.layers.len() == 32));
        let zones = "(zone (layers \"*.Cu\"))".repeat(MAX_UNFILLED + 1);
        assert!(plan_board(text("20241229", &table(32), &zones).as_bytes()).is_err());
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    /// KiCad says nothing in any of these cases, and the item is in no file.
    #[test]
    fn items_that_kicad_would_drop_are_an_error() {
        for (item, part) in [
            (
                r#"(segment (start 0 0) (end 1 1) (width 1) (layer "In3.Cu"))"#,
                "In3.Cu",
            ),
            (
                r#"(segment (start 0 0) (end 1 1) (width 1) (layer "F.Mask"))"#,
                "no copper",
            ),
            (
                r#"(gr_line (start 0 0) (end 1 1) (layer "B.SilkS"))"#,
                "B.SilkS",
            ),
            (
                r#"(pad "1" smd rect (at 0 0) (size 1 1) (layers "In5.Cu" "F.Mask"))"#,
                "In5.Cu",
            ),
            (r#"(zone (layers "F.Cu" "In5.Cu"))"#, "In5.Cu"),
            (
                r#"(gr_line (start 0 0) (end 1 1) (layer "Inner2.Cu"))"#,
                "Inner2.Cu",
            ),
        ] {
            let e = error(item);
            assert!(e.contains(part), "{e}");
        }
    }

    /// Nothing of these would be plotted, whatever the layer.
    #[test]
    fn items_on_layers_that_are_switched_off_are_fine() {
        for item in [
            r#"(gr_line (start 0 0) (end 1 1) (layer "B.Fab"))"#,
            r#"(gr_text "x" (at 0 0) (layer "User.7"))"#,
            r#"(gr_line (start 0 0) (end 1 1) (layer "Nope"))"#,
            r#"(footprint "x" (layer "F.Cu") (fp_text user "x" (at 0 0) (layer "B.CrtYd")))"#,
            // KiCad's templates have both of these.
            r#"(pad "1" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) (layers "*.Cu" "In5.Cu"))"#,
            r#"(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "In5.Cu"))"#,
        ] {
            assert_eq!(plan(item).left_out, [""; 0], "{item}");
        }
        // Openings are lost, but the maker's files have no such layer either.
        let pad = r#"(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Paste"))"#;
        let notes = plan(pad).notes;
        assert!(
            notes.iter().any(|n| n.contains("openings on F.Paste")),
            "{notes:?}"
        );
    }

    #[test]
    fn holes_of_no_size_are_named() {
        let via = r#"(via (at 3 4) (size 0.5) (drill 0.00001) (layers "F.Cu" "B.Cu"))"#;
        let e = error(&format!("{via}{via}"));
        assert!(
            e.contains("2 vias or pads") && e.contains("3.000, 4.000 mm"),
            "{e}"
        );
        assert!(
            error(r#"(pad "1" thru_hole circle (at 0 0) (size 1 1) (layers "*.Cu"))"#)
                .contains("almost no drill")
        );
        plan(r#"(via (at 3 4) (size 0.5) (drill 0.001) (layers "F.Cu" "B.Cu"))"#);
    }

    #[test]
    fn plot_settings_that_matter_are_listed() {
        let settings = |text: &str| {
            let plan = plan(&format!("(setup (pcbplotparams {text}))"));
            plan.plot_settings.into_keys().collect::<Vec<_>>()
        };
        let usual = "(subtractmaskfromsilk no) (useauxorigin no) (gerberprecision 6) \
            (plot_on_all_layers_selection 0x00000000_00000000) (plotreference yes) (hidednponfab yes)";
        assert_eq!(settings(usual), [""; 0]);
        assert_eq!(
            settings("(subtractmaskfromsilk yes)"),
            ["subtractmaskfromsilk"]
        );
        assert_eq!(
            settings("(plot_on_all_layers_selection 0x00000000_00000080) (plotvalue false)"),
            ["plot_on_all_layers_selection", "plotvalue"]
        );
    }

    #[test]
    fn a_strange_table_of_layers_is_refused() {
        for layers in [
            r#"(0 "F.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (2 "B.Cu" signal) (4 "In1.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (4 "In2.Cu" signal) (2 "B.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (4 "In1.Cu" user) (2 "B.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (1 "F.Mask" user) (2 "B.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (1 "F.Mask" signal) (2 "B.Cu" signal)"#,
            r#"(0 "F.Cu" signal) (2 "B.Cu" signal) (39 "User.1" signal)"#,
            r#"(0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (1 "F.Mask" user)"#,
        ] {
            assert!(
                plan_board(text("20241229", layers, "").as_bytes()).is_err(),
                "{layers}"
            );
        }
        // KiCad 9 wrote this for a while, and it means nothing.
        let odd = format!("{LAYERS} (39 \"User.1\" signal)");
        let plan = plan_board(text("20241229", &odd, "").as_bytes()).unwrap();
        assert_eq!(plan.layers.len(), 7);
    }

    #[test]
    fn writing_that_kicad_reads_otherwise_is_refused() {
        for body in ["# (via)\n", "(a b\"c\")", "(net 1 \"x\"y)", "(a |x|)"] {
            assert!(
                plan_board(text("20241229", LAYERS, body).as_bytes()).is_err(),
                "{body}"
            );
        }
        // Files inside the board are written like this.
        let file = "(embedded_files (file (name \"x\") (data |KLUv/ab+\n\t\tcd==|)))";
        plan(file);
        for body in [
            "(data |ab(|)",
            "(data |ab\"|)",
            "(data |ab",
            "(data x|ab|)",
            "(data |ab|c)",
        ] {
            assert!(
                plan_board(text("20241229", LAYERS, body).as_bytes()).is_err(),
                "{body}"
            );
        }
    }

    #[test]
    fn what_is_in_no_file_is_said() {
        for (item, part) in [
            (
                r#"(via (at 0 0) (size 1) (drill 0.5) (layers "F.Cu" "B.Cu") (front_post_machining counterbore (size 1)))"#,
                "counterbore",
            ),
            (
                r#"(via (at 0 0) (size 1) (drill 0.5) (layers "F.Cu" "B.Cu") (filling yes))"#,
                "filled",
            ),
            ("(setup (covering (front yes) (back no)))", "covered"),
            (r#"(variants (variant (name "Lite")))"#, "Lite"),
            (
                r#"(image (at 0 0) (layer "F.SilkS") (data "x"))"#,
                "picture on F.SilkS",
            ),
        ] {
            let notes = plan(item).notes;
            assert!(notes.iter().any(|n| n.contains(part)), "{notes:?}");
        }
        let plain = plan(
            r#"(setup (covering (front no) (back no)))
            (gr_line (start 0 0) (end 1 1) (layer "Edge.Cuts"))"#,
        );
        assert_eq!(plain.notes, [""; 0]);
    }
}
