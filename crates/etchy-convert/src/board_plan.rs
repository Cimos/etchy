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
    /// Zones with no saved copper on a layer they are on.
    pub unfilled: Vec<UnfilledZone>,
    /// What a fab gets from KiCad in no file, or what etchy can't compare.
    pub notes: Vec<String>,
    /// The file's format.
    pub format: u64,
    /// The KiCad that saved it. Before KiCad 8 files do not say.
    pub saved_by: Option<String>,
    /// The diameter in nm of every hole, by the drill file it belongs in.
    pub(crate) holes: BTreeMap<DrillFile, Vec<Option<i64>>>,
    /// What has to be drawn on each plotted layer.
    pub(crate) drawn: BTreeMap<String, Vec<Drawn>>,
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
/// the plot. No points means that there has to be something on the layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub what: &'static str,
    pub line: usize,
    pub any_of: Vec<Point>,
}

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
    match parse_with_limits(bytes, Limits::default()) {
        Ok(board) => Ok(board.root),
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
    let mut plan = BoardPlan {
        layers: layers.to_plot(),
        format,
        saved_by,
        ..BoardPlan::default()
    };
    let mut reader = Reader {
        used: BTreeSet::new(),
        layers,
        plan: &mut plan,
    };
    for node in root.as_list().unwrap_or_default() {
        reader.item(node, None)?;
    }
    let used = reader.used;
    let shown = reader.layers.all.iter();
    plan.left_out = shown
        .filter(|name| used.contains(*name) && !plan.layers.contains(name))
        .cloned()
        .collect();
    if !used.contains("Edge.Cuts") {
        plan.notes
            .push("the board has no outline: nothing is drawn on Edge.Cuts".into());
    }
    plan.notes.extend(notes(root));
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
struct Layers {
    copper: Vec<String>,
    /// All that the board has, the copper first.
    all: Vec<String>,
}

impl Layers {
    fn read(root: &Node) -> Result<Self, ConvertError> {
        let mut tables = lists(root, "layers");
        let (Some(table), None) = (tables.next(), tables.next()) else {
            return bad("does not have one table of layers");
        };
        let (mut copper, mut all) = (Vec::new(), Vec::new());
        for row in table.as_list().unwrap_or_default().iter().skip(1) {
            let row = row.as_list().unwrap_or_default();
            let text = |n: usize| row.get(n).and_then(Node::text);
            let (Some(name), Some(kind)) = (text(1), text(2)) else {
                return bad("has a row in its table of layers that etchy can't read");
            };
            if all.iter().any(|n| n == name) {
                return bad(format!("has the layer {name} twice"));
            }
            // KiCad takes a layer for copper by its type and its place in the table, and
            // not by its name.
            let is_copper = matches!(kind, "signal" | "power" | "mixed" | "jumper");
            if is_copper != name.ends_with(".Cu") || (is_copper && all.len() > copper.len()) {
                return bad(format!("has the layer {name} as {kind}, which can't be"));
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
        Ok(Self { copper, all })
    }

    fn to_plot(&self) -> Vec<String> {
        let has = |name: &&&str| self.all.iter().any(|n| n == **name);
        let some = |names: &[&str]| -> Vec<String> {
            names.iter().filter(has).map(|n| n.to_string()).collect()
        };
        [some(&ABOVE), self.copper.clone(), some(&BELOW)].concat()
    }

    /// The layers that a name in the file stands for: itself, or several for `*.Cu`. Of
    /// a wildcard the board may have only some.
    fn named(&self, name: &str) -> Result<Vec<String>, ConvertError> {
        let known = |names: &[String]| -> Vec<String> {
            let has = names.iter().filter(|n| self.all.contains(n));
            has.cloned().collect()
        };
        let sides = |rest: &str| known(&[format!("F{rest}"), format!("B{rest}")]);
        match name {
            "*.Cu" => return Ok(self.copper.clone()),
            "*In.Cu" => return Ok(self.copper[1..self.copper.len() - 1].to_vec()),
            "F&B.Cu" => return Ok(sides(".Cu")),
            "*.Adhes" | "*.Paste" | "*.Mask" | "*.SilkS" | "*.Fab" | "*.CrtYd" => {
                return Ok(sides(&name[1..]))
            }
            _ => {}
        }
        // KiCad says nothing about an item on a layer that the board does not have, and
        // plots it nowhere.
        if !self.all.iter().any(|n| n == name) {
            return bad(format!(
                "has something on the layer {name}, which is not in its table of layers; \
                 KiCad would leave it out"
            ));
        }
        Ok(vec![name.to_string()])
    }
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
fn is_set(node: &Node, name: &str) -> bool {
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
    used: BTreeSet<String>,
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
                for layer in self.mark(node)? {
                    if self.plan.layers.contains(&layer) {
                        self.plan
                            .notes
                            .push(format!("KiCad does not plot the picture on {layer}"));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The layers an item is on.
    fn layers_of(&self, node: &Node) -> Result<Vec<String>, ConvertError> {
        let mut found = Vec::new();
        for list in lists(node, "layer").chain(lists(node, "layers")) {
            let names = list.as_list().unwrap_or_default().iter().skip(1);
            for name in names.filter_map(Node::text) {
                // `(layer "F.SilkS" knockout)`
                if name != "knockout" {
                    found.extend(self.layers.named(name)?);
                }
            }
        }
        found.sort();
        found.dedup();
        Ok(found)
    }

    fn mark(&mut self, node: &Node) -> Result<Vec<String>, ConvertError> {
        let layers = self.layers_of(node)?;
        self.used.extend(layers.iter().cloned());
        Ok(layers)
    }

    fn need_copper(&self, node: &Node, what: &str) -> Result<(), ConvertError> {
        let layers = self.layers_of(node)?;
        if layers.iter().any(|l| l.ends_with(".Cu")) {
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
        for layer in self.mark(node)? {
            self.expect(layer, node, what, any_of.clone());
        }
        Ok(())
    }

    fn expect(&mut self, layer: String, node: &Node, what: &'static str, any_of: Vec<Point>) {
        if self.plan.layers.contains(&layer) {
            // KiCad makes one shape of a whole mask, so nothing keeps its points there.
            let any_of = if layer.ends_with(".Mask") {
                vec![]
            } else {
                any_of
            };
            let line = node.span.start.line;
            let drawn = self.plan.drawn.entry(layer).or_default();
            // One item without points says as much as many.
            if !any_of.is_empty() || !drawn.iter().any(|d| d.any_of.is_empty()) {
                drawn.push(Drawn { what, line, any_of });
            }
        }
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
        let span = self.layers.copper[from..=to].to_vec();
        self.used.extend(span.iter().cloned());
        // Rings on layers where nothing connects can be left out on purpose.
        let all_rings = !is_set(node, "remove_unused_layers")
            && !is_set(node, "start_end_only")
            && lists(node, "padstack").next().is_none();
        if all_rings {
            for layer in &span {
                self.expect(layer.clone(), node, "via", vec![at]);
            }
        }
        let drill = lists(node, "drill").next();
        let drill = drill.map(|d| length(d, 1)).transpose()?;
        if drill != Some(0) {
            let file = DrillFile::Plated(span[0].clone(), span[span.len() - 1].clone());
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
        let layers = self.mark(node)?;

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

        let plain = matches!(shape, "circle" | "oval" | "rect" | "roundrect")
            && kind != "np_thru_hole"
            && !is_set(node, "remove_unused_layers")
            && lists(node, "padstack").next().is_none()
            && lists(node, "size").all(|s| length(s, 1).is_ok_and(|n| n > 0));
        if plain {
            for layer in layers.into_iter().filter(|l| l.ends_with(".Cu")) {
                self.expect(layer, node, "pad", vec![drawn_at]);
            }
        }
        Ok(())
    }

    fn zone(&mut self, node: &Node) -> Result<(), ConvertError> {
        if lists(node, "keepout").next().is_some() {
            return Ok(());
        }
        let layers = self.mark(node)?;
        let mut filled = BTreeSet::new();
        for area in lists(node, "filled_polygon") {
            let on = match self.layers_of(area)? {
                on if on.is_empty() => layers.iter().take(1).cloned().collect(),
                on => on,
            };
            let points = lists(area, "pts").flat_map(|p| p.as_list().unwrap_or_default());
            let points = points.filter(|p| head(p) == Some("xy")).take(20);
            let points = points.map(point).collect::<Result<Vec<_>, _>>()?;
            if points.is_empty() {
                continue;
            }
            for layer in on {
                self.expect(layer.clone(), area, "filled area", points.clone());
                filled.insert(layer);
            }
        }
        let plotted = layers.iter().filter(|l| self.plan.layers.contains(l));
        let missing: Vec<String> = plotted.filter(|l| !filled.contains(*l)).cloned().collect();
        if !missing.is_empty() {
            let net = value(node, "net_name").or_else(|| {
                // From KiCad 10 the net itself is the name.
                value(node, "net").filter(|n| n.parse::<u64>().is_err())
            });
            self.plan.unfilled.push(UnfilledZone {
                net: net.unwrap_or_default().into(),
                name: value(node, "name").unwrap_or_default().into(),
                layers: missing,
            });
        }
        Ok(())
    }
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
        assert_eq!(fixture("unfilled_zone").unfilled, [zone]);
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
            (r#"(gr_line (start 0 0) (end 1 1) (layer "Nope"))"#, "Nope"),
            (
                r#"(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Paste"))"#,
                "F.Paste",
            ),
        ] {
            let e = error(item);
            assert!(e.contains(part), "{e}");
        }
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
            r#"(0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (1 "F.Mask" user)"#,
        ] {
            assert!(
                plan_board(text("20241229", layers, "").as_bytes()).is_err(),
                "{layers}"
            );
        }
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
