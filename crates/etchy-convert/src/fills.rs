//! Whether the saved copper of a board's zones fits the rest of the board.
//!
//! KiCad plots the copper of a zone as it was last filled. Someone can move a track, or
//! change a zone, and save without filling again. The plots then show the old copper, and
//! a change can be hidden under it. etchy does not fill zones, so it can't say what the
//! copper should be. It can say when it can't be right.

use std::cell::{Cell, OnceCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::f64::consts::PI;
use std::hash::{Hash, Hasher};

use etchy_kicad::Node;

use crate::board_plan::{LayerSet, Layers};
use crate::sheets::{head, lists, value, version};
use crate::Cancel;

/// In nm. KiCad's own numbers have the same range.
type Point = (i32, i32);

/// Copper has to be this much too close before etchy speaks. KiCad draws curves with
/// corners that are up to 5 microns off, on both sides of a gap.
const TOLERANCE: f64 = 3_000.0;

/// The same for copper outside of its zone, whose curves are drawn twice.
const OUTSIDE: f64 = 15_000.0;

/// Pairs of lines compared for one board. More is not a design but an attempt to keep
/// etchy busy.
const MAX_WORK: u64 = 300_000_000;

/// Points in the outlines and filled areas of one board, with those that arcs become.
const MAX_POINTS: usize = 20_000_000;
/// Past so many points from arcs, each further arc gets only a few.
const MANY_ARC_POINTS: usize = 4_000_000;
const FEW_STEPS: u32 = 16;

/// Zones named in the warnings.
const MAX_NAMED: usize = 10;

/// What has to be kept free of a zone's copper: a line with a width, or an area with a
/// border of that width.
#[derive(Clone, Debug)]
struct Shape {
    points: Vec<Point>,
    closed: bool,
    radius: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Track,
    Via,
    Pad,
    Drawing,
    Hole,
    Edge,
    Keepout,
}

#[derive(Clone, Debug)]
struct Item {
    kind: Kind,
    /// Empty if it has none.
    net: u32,
    layers: LayerSet,
    shape: Shape,
    /// A clearance of its own, which goes before that of the zone.
    clearance: Option<i32>,
    /// A zone gives a pad of its own net spokes and a gap around it.
    spokes: bool,
}

#[derive(Clone, Debug, Default)]
struct Zone {
    id: String,
    name: String,
    net: u32,
    layers: LayerSet,
    clearance: i32,
    min_width: i32,
    /// All pads of the net are joined without a gap.
    solid: bool,
    /// What decides how it is filled, by name.
    settings: BTreeMap<String, String>,
    outline: Vec<Vec<Point>>,
    /// Zones are filled from the highest down, and one that comes later keeps away.
    priority: u32,
    teardrop: bool,
    /// By layer.
    fills: BTreeMap<usize, Vec<Vec<Point>>>,
}

/// The zones of a board, and what they have to keep away from.
#[derive(Clone, Debug, Default)]
pub struct Fills {
    layers: Vec<String>,
    nets: Vec<String>,
    zones: Vec<Zone>,
    items: Vec<Item>,
    /// The design rules set clearances, which can be smaller than those of a zone.
    own_rules: bool,
    /// The largest clearance of any net class, if that is known.
    widest: Option<i32>,
    format: u64,
    /// The rules and net classes, for all zones.
    rules: String,
    /// There was too much to read, so nothing of it is kept.
    too_big: bool,
}

fn to_nm(mm: f64) -> i32 {
    (mm * 1e6).round() as i32
}

fn number(node: &Node, at: usize) -> Option<f64> {
    let text = node.as_list()?.get(at)?.text()?;
    text.parse().ok().filter(|n: &f64| n.is_finite())
}

fn length(node: &Node, name: &str) -> Option<i32> {
    number(lists(node, name).next()?, 1).map(to_nm)
}

fn point_at(node: &Node) -> Option<(f64, f64)> {
    Some((number(node, 1)?, number(node, 2)?))
}

fn point(node: &Node, name: &str) -> Option<(f64, f64)> {
    point_at(lists(node, name).next()?)
}

/// Where something is and how it is turned. Y points down.
#[derive(Clone, Copy, Default)]
struct Place {
    at: (f64, f64),
    angle: f64,
}

impl Place {
    fn read(node: &Node) -> Self {
        let at = lists(node, "at").next();
        Self {
            at: at.and_then(point_at).unwrap_or_default(),
            angle: at.and_then(|a| number(a, 3)).unwrap_or_default(),
        }
    }

    fn put(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        (self.at.0 + x * cos + y * sin, self.at.1 + y * cos - x * sin)
    }
}

/// Counts the points that a board comes to. A short arc in the file can be many.
#[derive(Default)]
struct Points {
    all: Cell<usize>,
    of_arcs: Cell<usize>,
}

impl Points {
    fn add(&self, count: usize) {
        self.all.set(self.all.get().saturating_add(count));
    }

    fn is_too_much(&self) -> bool {
        self.all.get() > MAX_POINTS
    }

    /// Points on an arc, see [`arc`].
    fn arc(&self, a: (f64, f64), m: (f64, f64), b: (f64, f64)) -> Vec<(f64, f64)> {
        let most = match self.of_arcs.get() {
            0..MANY_ARC_POINTS => 512,
            _ => FEW_STEPS,
        };
        let points = arc(a, m, b, most);
        self.add(points.len());
        self.of_arcs.set(self.of_arcs.get() + points.len());
        points
    }

    /// `(pts (xy 0 0) (arc (start ..) (mid ..) (end ..)))`
    fn outline(&self, node: &Node) -> Vec<(f64, f64)> {
        let mut points = Vec::new();
        for part in lists(node, "pts").flat_map(|p| p.as_list().unwrap_or_default()) {
            if self.is_too_much() {
                break;
            }
            match head(part) {
                Some("xy") => {
                    self.add(1);
                    points.extend(point_at(part));
                }
                Some("arc") => {
                    let ends = (point(part, "start"), point(part, "mid"), point(part, "end"));
                    if let (Some(a), Some(m), Some(b)) = ends {
                        points.push(a);
                        points.extend(self.arc(a, m, b));
                    }
                }
                _ => {}
            }
        }
        points
    }
}

/// Points on the arc from `a` through `m` to `b`, at most 2 microns off if `most` steps
/// allow that, without `a`.
fn arc(a: (f64, f64), m: (f64, f64), b: (f64, f64), most: u32) -> Vec<(f64, f64)> {
    let d = 2.0 * (a.0 * (m.1 - b.1) + m.0 * (b.1 - a.1) + b.0 * (a.1 - m.1));
    if d.abs() < 1e-9 {
        return vec![b];
    }
    let square = |p: (f64, f64)| p.0 * p.0 + p.1 * p.1;
    let centre = (
        (square(a) * (m.1 - b.1) + square(m) * (b.1 - a.1) + square(b) * (a.1 - m.1)) / d,
        (square(a) * (b.0 - m.0) + square(m) * (a.0 - b.0) + square(b) * (m.0 - a.0)) / d,
    );
    let angle = |p: (f64, f64)| (p.1 - centre.1).atan2(p.0 - centre.0);
    let radius = (a.0 - centre.0).hypot(a.1 - centre.1);
    let from = angle(a);
    let around = |to: f64| (to - from).rem_euclid(2.0 * PI);
    let mut sweep = around(angle(b));
    if around(angle(m)) > sweep {
        sweep -= 2.0 * PI;
    }
    let step = 2.0 * (1.0 - (0.002 / radius).min(1.0)).acos();
    let steps = (sweep.abs() / step.max(1e-3))
        .ceil()
        .clamp(1.0, f64::from(most)) as u32;
    let along = (1..steps).map(|n| from + sweep * f64::from(n) / f64::from(steps));
    let along = along.map(|t| (centre.0 + radius * t.cos(), centre.1 + radius * t.sin()));
    along.chain([b]).collect()
}

/// Reads a board that [`crate::plan_board`] accepts.
struct Reader<'a> {
    layers: &'a Layers,
    out: Fills,
    /// The nets by the number or name that items have.
    nets: HashMap<String, u32>,
    /// The nets by name. Two numbers with one name are one net.
    names: HashMap<String, u32>,
    points: Points,
}

impl Reader<'_> {
    fn net_of(&mut self, node: &Node) -> u32 {
        let Some(net) = lists(node, "net").next().and_then(|n| n.as_list()) else {
            return 0;
        };
        let Some(key) = net.get(1).and_then(Node::text) else {
            return 0;
        };
        match self.nets.get(key) {
            Some(net) => *net,
            None => {
                // From KiCad 10 the name itself is there.
                let name = net.get(2).and_then(Node::text).unwrap_or(key);
                let at = self.net_named(name);
                self.nets.insert(key.into(), at);
                at
            }
        }
    }

    fn net_named(&mut self, name: &str) -> u32 {
        if let Some(at) = self.names.get(name) {
            return *at;
        }
        let at = self.out.nets.len() as u32;
        self.out.nets.push(name.into());
        self.names.insert(name.into(), at);
        at
    }

    fn put(&mut self, mut item: Item) {
        // A round pad can also be written as an oval of the same width and height.
        item.shape.points.dedup();
        if !item.shape.points.is_empty() {
            self.out.items.push(item);
        }
    }

    fn drawing(&mut self, node: &Node, place: Place, in_net_tie: bool) {
        let edge = self.layers.find("Edge.Cuts").unwrap_or_default();
        let on = self.layers.set_of(node);
        let copper = on.and(self.layers.all_copper());
        let is_edge = !on.and(edge).is_empty();
        if (copper.is_empty() || in_net_tie) && !is_edge {
            return;
        }
        let name = head(node).unwrap_or_default();
        let kind = name.split_once('_').map_or("", |(_, kind)| kind);
        let own = |name| point(node, name);
        let mut closed = false;
        let points = match kind {
            "line" => own("start").into_iter().chain(own("end")).collect(),
            "arc" => match (own("start"), own("mid"), own("end")) {
                (Some(a), Some(m), Some(b)) => [vec![a], self.points.arc(a, m, b)].concat(),
                _ => return,
            },
            "circle" => match (own("center"), own("end")) {
                (Some(c), Some(e)) => {
                    let r = (c.0 - e.0).hypot(c.1 - e.1);
                    closed = true;
                    let at = |t: f64| (c.0 + r * t.cos(), c.1 + r * t.sin());
                    let half = |from: f64| {
                        self.points
                            .arc(at(from), at(from + PI / 2.0), at(from + PI))
                    };
                    [half(0.0), half(PI)].concat()
                }
                _ => return,
            },
            "rect" => match (own("start"), own("end")) {
                (Some(a), Some(b)) => {
                    closed = true;
                    vec![a, (b.0, a.1), b, (a.0, b.1)]
                }
                _ => return,
            },
            "poly" => {
                closed = true;
                self.points.outline(node)
            }
            _ => return,
        };
        let stroke = lists(node, "stroke").next();
        let width = stroke.and_then(|s| length(s, "width"));
        let width = width.or_else(|| length(node, "width")).unwrap_or(0);
        let points = points.into_iter().map(|p| place.put(p));
        let shape = Shape {
            points: points.map(|(x, y)| (to_nm(x), to_nm(y))).collect(),
            closed,
            radius: if is_edge { 0 } else { width / 2 },
        };
        let net = self.net_of(node);
        self.put(Item {
            kind: if is_edge { Kind::Edge } else { Kind::Drawing },
            net,
            layers: if is_edge {
                self.layers.all_copper()
            } else {
                copper
            },
            shape,
            clearance: None,
            spokes: false,
        });
    }

    fn pad(&mut self, node: &Node, place: Place, clearance: Option<i32>) {
        let words = node.as_list().unwrap_or_default();
        let word = |n: usize| words.get(n).and_then(Node::text).unwrap_or_default();
        let (kind, form) = (word(2), word(3));
        let own = Place::read(node);
        let middle = place.put(own.at);
        let turned = Place {
            at: middle,
            angle: own.angle,
        };
        let copper = self.layers.all_copper();
        let on = match kind {
            "thru_hole" => copper,
            _ => self.layers.set_of(node).and(copper),
        };
        let nm = |points: &[(f64, f64)]| -> Vec<Point> {
            let points = points.iter().map(|p| turned.put(*p));
            points.map(|(x, y)| (to_nm(x), to_nm(y))).collect()
        };
        let drill = lists(node, "drill").next();
        let offset = drill.and_then(|d| point(d, "offset")).unwrap_or_default();
        let net = self.net_of(node);
        // Copper around a hole can be missing where nothing connects.
        let unsure = lists(node, "padstack").next().is_some()
            || lists(node, "remove_unused_layers").any(value_is_not_no);
        let size = lists(node, "size").next().and_then(point_at);
        if let Some((w, h)) = size.filter(|_| !unsure) {
            let (w2, h2) = (w / 2.0, h / 2.0);
            let around = |w: f64, h: f64| {
                let corners = [(-w, -h), (w, -h), (w, h), (-w, h)];
                nm(&corners.map(|(x, y)| (x + offset.0, y + offset.1)))
            };
            let line = |a: (f64, f64)| {
                nm(&[
                    (offset.0 - a.0, offset.1 - a.1),
                    (offset.0 + a.0, offset.1 + a.1),
                ])
            };
            let ratio = lists(node, "roundrect_rratio").next();
            let ratio = ratio.and_then(|r| number(r, 1)).unwrap_or(0.0);
            let round = match form {
                "roundrect" => w.min(h) * ratio.clamp(0.0, 0.5),
                _ => 0.0,
            };
            let shape = match form {
                "circle" => Some((nm(&[offset]), false, w2)),
                "oval" if w > h => Some((line((w2 - h2, 0.0)), false, h2)),
                "oval" => Some((line((0.0, h2 - w2)), false, w2)),
                "roundrect" if lists(node, "chamfer").next().is_some() => {
                    let ratio = lists(node, "chamfer_ratio").next();
                    let ratio = ratio.and_then(|r| number(r, 1)).unwrap_or(0.0);
                    let cut = w.min(h) * ratio.clamp(0.0, 0.5);
                    let words = lists(node, "chamfer").next().and_then(Node::as_list);
                    let words = words.unwrap_or_default();
                    let is_cut = |name: &str| words.iter().any(|w| w.as_atom() == Some(name));
                    let mut points = Vec::new();
                    for (name, x, y) in [
                        ("top_left", -1.0, -1.0),
                        ("top_right", 1.0, -1.0),
                        ("bottom_right", 1.0, 1.0),
                        ("bottom_left", -1.0, 1.0),
                    ] {
                        let by = if is_cut(name) { cut } else { round };
                        let ends = [(x * w2, y * (h2 - by)), (x * (w2 - by), y * h2)];
                        // On the way around, every other corner is met the other way.
                        let [a, b] = if x * y > 0.0 {
                            ends
                        } else {
                            [ends[1], ends[0]]
                        };
                        points.push(a);
                        if is_cut(name) || by == 0.0 {
                            points.push(b);
                        } else {
                            let d = by * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
                            points.extend(self.points.arc(a, (x * (w2 - d), y * (h2 - d)), b));
                        }
                    }
                    let points = points.iter().map(|(x, y)| (x + offset.0, y + offset.1));
                    let points: Vec<(f64, f64)> = points.collect();
                    Some((nm(&points), true, 0.0))
                }
                "rect" | "roundrect" => Some((around(w2 - round, h2 - round), true, round)),
                // Of the others only the hole is looked at.
                _ => None,
            };
            let bare = kind == "np_thru_hole";
            if let Some((points, closed, radius)) = shape.filter(|_| !bare) {
                self.put(Item {
                    kind: Kind::Pad,
                    net,
                    layers: on,
                    shape: Shape {
                        points,
                        closed,
                        radius: to_nm(radius),
                    },
                    clearance: length(node, "clearance").or(clearance),
                    spokes: lists(node, "zone_connect").all(|z| number(z, 1) == Some(1.0)),
                });
            }
        }
        let sizes = drill.and_then(Node::as_list).unwrap_or_default().iter();
        let sizes: Vec<f64> = sizes.filter_map(|n| n.as_atom()?.parse().ok()).collect();
        let (Some(w), true) = (sizes.first(), kind.ends_with("thru_hole")) else {
            return;
        };
        let h = sizes.get(1).unwrap_or(w);
        let half = (((w - h) / 2.0).max(0.0), ((h - w) / 2.0).max(0.0));
        self.put(Item {
            kind: Kind::Hole,
            net: if kind == "thru_hole" { net } else { 0 },
            // KiCad keeps copper away from a bare hole only on the layers it is listed for.
            layers: on,
            shape: Shape {
                points: nm(&[(-half.0, -half.1), half]),
                closed: false,
                radius: to_nm(w.min(*h) / 2.0),
            },
            clearance: None,
            spokes: false,
        });
    }

    fn zone(&mut self, node: &Node) {
        let mut on = self.layers.set_of(node).and(self.layers.all_copper());
        if on.is_empty() {
            return;
        }
        let nm = |points: Vec<(f64, f64)>| -> Vec<Point> {
            points
                .into_iter()
                .map(|(x, y)| (to_nm(x), to_nm(y)))
                .collect()
        };
        let polygons = lists(node, "polygon").map(|p| nm(self.points.outline(p)));
        let polygons: Vec<Vec<Point>> = polygons.filter(|p| p.len() > 2).collect();
        if let Some(keepout) = lists(node, "keepout").next() {
            if value(keepout, "copperpour") == Some("not_allowed") {
                for points in polygons.into_iter().take(1) {
                    self.put(Item {
                        kind: Kind::Keepout,
                        net: 0,
                        layers: on,
                        shape: Shape {
                            points,
                            closed: true,
                            radius: 0,
                        },
                        clearance: None,
                        spokes: false,
                    });
                }
            }
            return;
        }
        let connect = lists(node, "connect_pads").next();
        let mut settings = BTreeMap::new();
        let mut set = |name: &str, words: String| {
            settings.insert(name.to_string(), words);
        };
        set("priority", value(node, "priority").unwrap_or("0").into());
        set("minimum width", plain(lists(node, "min_thickness").next()));
        set("clearance or pad connections", plain(connect));
        for part in lists(node, "fill").flat_map(|f| f.as_list().unwrap_or_default()) {
            if let Some(name) = head(part) {
                set(&name.replace('_', " "), plain(Some(part)));
            }
        }
        let mut fills: BTreeMap<usize, Vec<Vec<Point>>> = BTreeMap::new();
        for area in lists(node, "filled_polygon") {
            let own = self.layers.set_of(area).and(self.layers.all_copper());
            let own = if own.is_empty() { on } else { own };
            on = on.with(own);
            let points = nm(self.points.outline(area));
            for at in (0..self.out.layers.len()).filter(|at| own.has(*at)).take(1) {
                if points.len() > 2 {
                    fills.entry(at).or_default().push(points.clone());
                }
            }
        }
        let is_solid = |c: &Node| {
            let words = c.as_list().unwrap_or_default().iter();
            words.filter_map(Node::as_atom).any(|w| w == "yes")
        };
        let mut net = self.net_of(node);
        if let Some(name) = value(node, "net_name") {
            // The number can be one that the list of nets does not have.
            if self.out.nets.get(net as usize).map(String::as_str) != Some(name) {
                net = self.net_named(name);
            }
        }
        self.out.zones.push(Zone {
            id: value(node, "uuid")
                .or(value(node, "tstamp"))
                .unwrap_or_default()
                .into(),
            name: value(node, "name").unwrap_or_default().into(),
            net,
            layers: on,
            clearance: connect.and_then(|c| length(c, "clearance")).unwrap_or(0),
            min_width: length(node, "min_thickness").unwrap_or(0),
            solid: connect.is_some_and(is_solid),
            settings,
            outline: polygons,
            priority: value(node, "priority")
                .and_then(|p| p.parse().ok())
                .unwrap_or(0),
            teardrop: lists(node, "attr").any(|a| lists(a, "teardrop").next().is_some()),
            fills,
        });
    }

    fn item(&mut self, node: &Node) {
        match head(node) {
            Some(name @ ("segment" | "arc")) => {
                let ends = (point(node, "start"), point(node, "end"));
                let (Some(a), Some(b)) = ends else { return };
                let mut points = vec![a];
                match point(node, "mid").filter(|_| name == "arc") {
                    Some(m) => points.extend(self.points.arc(a, m, b)),
                    None => points.push(b),
                }
                let shape = Shape {
                    points: points.iter().map(|p| (to_nm(p.0), to_nm(p.1))).collect(),
                    closed: false,
                    radius: length(node, "width").unwrap_or(0) / 2,
                };
                self.copper(node, Kind::Track, shape);
            }
            Some("via") => {
                let Some((x, y)) = point(node, "at") else {
                    return;
                };
                let round = |size: i32| Shape {
                    points: vec![(to_nm(x), to_nm(y))],
                    closed: false,
                    radius: size / 2,
                };
                let unsure = ["padstack", "remove_unused_layers", "start_end_only"];
                let unsure = unsure
                    .iter()
                    .any(|name| lists(node, name).any(value_is_not_no));
                let ring = length(node, "size").filter(|_| !unsure);
                let size = ring.or_else(|| length(node, "drill")).unwrap_or(0);
                self.copper(node, Kind::Via, round(size));
            }
            Some("zone") => self.zone(node),
            Some("footprint" | "module") => {
                let place = Place::read(node);
                let clearance = length(node, "clearance");
                let in_net_tie = lists(node, "net_tie_pad_groups").next().is_some();
                for child in node.as_list().unwrap_or_default() {
                    if self.points.is_too_much() {
                        break;
                    }
                    match head(child) {
                        Some("pad") => self.pad(child, place, clearance),
                        Some("zone") => self.zone(child),
                        Some(name) if name.starts_with("fp_") => {
                            self.drawing(child, place, in_net_tie)
                        }
                        _ => {}
                    }
                }
            }
            Some(name) if name.starts_with("gr_") => self.drawing(node, Place::default(), false),
            _ => {}
        }
    }

    fn copper(&mut self, node: &Node, kind: Kind, shape: Shape) {
        let mut layers = self.layers.set_of(node).and(self.layers.all_copper());
        if kind == Kind::Via {
            layers = self.layers.between(layers);
            let words = node.as_list().unwrap_or_default();
            let is = |name: &str| words.iter().any(|w| w.as_atom() == Some(name));
            if !["blind", "buried", "micro"].iter().any(|k| is(k)) {
                layers = self.layers.all_copper();
            }
        }
        let net = self.net_of(node);
        self.put(Item {
            kind,
            net,
            layers,
            shape,
            clearance: None,
            spokes: false,
        });
    }
}

/// `(remove_unused_layers)` and `(remove_unused_layers yes)`, and a list such as a
/// padstack.
fn value_is_not_no(node: &Node) -> bool {
    let word = node.as_list().and_then(|l| l.get(1)).and_then(Node::text);
    word != Some("no")
}

/// The words of a setting, with every number written in one way.
fn plain(node: Option<&Node>) -> String {
    let Some(node) = node else {
        return String::new();
    };
    match node.as_list() {
        Some(children) => {
            let words: Vec<String> = children.iter().map(|c| plain(Some(c))).collect();
            format!("({})", words.join(" "))
        }
        None => {
            let text = node.text().unwrap_or_default();
            match text.parse::<f64>() {
                Ok(n) if n.is_finite() => n.to_string(),
                _ => text.into(),
            }
        }
    }
}

/// What a board's settings say about clearances, as text to compare.
fn rules_of(project: Option<&serde_json::Value>, rules: Option<&[u8]>) -> String {
    let mut text = String::from_utf8_lossy(rules.unwrap_or_default()).into_owned();
    if let Some(project) = project {
        let own = &project["board"]["design_settings"]["rules"];
        for name in [
            "min_clearance",
            "min_copper_edge_clearance",
            "min_hole_clearance",
        ] {
            text.push_str(&format!("\n{name} {}", own[name]));
        }
        let classes = project["net_settings"]["classes"].as_array();
        for class in classes.into_iter().flatten() {
            text.push_str(&format!("\n{} {}", class["name"], class["clearance"]));
        }
    }
    text
}

fn widest_clearance(project: Option<&serde_json::Value>) -> Option<i32> {
    let classes = project?["net_settings"]["classes"].as_array()?;
    let widths = classes.iter().filter_map(|c| c["clearance"].as_f64());
    widths.map(to_nm).max()
}

impl Fills {
    pub(crate) fn read(
        root: &Node,
        layers: &Layers,
        project: Option<&serde_json::Value>,
        rules: Option<&[u8]>,
        cancel: &Cancel,
    ) -> Self {
        let own_rules = rules.is_some_and(|r| String::from_utf8_lossy(r).contains("clearance"));
        let mut reader = Reader {
            layers,
            out: Fills {
                layers: layers.names(layers.all_copper()),
                nets: vec![String::new()],
                own_rules,
                widest: widest_clearance(project).filter(|_| !own_rules),
                format: version(root).unwrap_or(0),
                rules: rules_of(project, rules),
                ..Fills::default()
            },
            nets: [("0".to_string(), 0), (String::new(), 0)].into(),
            names: [(String::new(), 0)].into(),
            points: Points::default(),
        };
        for net in lists(root, "net") {
            reader.net_of_table(net);
        }
        for node in root.as_list().unwrap_or_default() {
            if reader.points.is_too_much() || cancel.is_cancelled() {
                break;
            }
            reader.item(node);
        }
        if reader.points.is_too_much() {
            reader.out.zones.clear();
            reader.out.items.clear();
            reader.out.too_big = true;
        }
        reader.out
    }
}

impl Reader<'_> {
    /// `(net 3 "GND")` in the list of nets.
    fn net_of_table(&mut self, net: &Node) {
        let words = net.as_list().unwrap_or_default();
        let word = |n: usize| words.get(n).and_then(Node::text);
        if let (Some(number), Some(name)) = (word(1), word(2)) {
            if !name.is_empty() {
                let at = self.net_named(name);
                self.nets.insert(number.into(), at);
            }
        }
    }
}

type Line = (Point, Point);

/// The lines around some areas, by where they are.
struct Edges {
    lines: Vec<Line>,
    from: (i64, i64),
    to: (i64, i64),
    cell: i64,
    columns: i64,
    rows: i64,
    /// For each cell the end of its part of `inside`.
    ends: Vec<u32>,
    inside: Vec<u32>,
}

fn lines_of(area: &[Point]) -> impl Iterator<Item = Line> + '_ {
    let next = area.iter().cycle().skip(1);
    let lines = area.iter().zip(next).map(|(a, b)| (*a, *b));
    lines.filter(|(a, b)| a != b)
}

fn box_of(points: impl Iterator<Item = Point>) -> Option<[i64; 4]> {
    points.fold(None, |found: Option<[i64; 4]>, (x, y)| {
        let (x, y) = (i64::from(x), i64::from(y));
        let [l, t, r, b] = found.unwrap_or([x, y, x, y]);
        Some([l.min(x), t.min(y), r.max(x), b.max(y)])
    })
}

impl Edges {
    /// Everything that is written or looked at for it counts as work, also when it has to
    /// be done again. Nothing if there are no lines, or the work ran out.
    fn new(areas: &[Vec<Point>], work: &Work) -> Option<Self> {
        if !work.add(areas.iter().map(Vec::len).sum()) {
            return None;
        }
        let lines: Vec<Line> = areas.iter().flat_map(|a| lines_of(a)).collect();
        let [left, top, right, bottom] = box_of(lines.iter().flat_map(|(a, b)| [*a, *b]))?;
        let size = (right - left).max(bottom - top).max(1);
        let mut cell = (size / ((lines.len() as f64).sqrt() as i64 + 1)).max(100_000);
        loop {
            let mut edges = Self {
                lines: vec![],
                from: (left, top),
                to: (right, bottom),
                cell,
                columns: (right - left) / cell + 1,
                rows: (bottom - top) / cell + 1,
                ends: vec![],
                inside: vec![],
            };
            let cells = (edges.columns * edges.rows) as usize + 1;
            if !work.add(cells) {
                return None;
            }
            let mut counts = vec![0u32; cells];
            // Long lines are in many cells.
            let most = 8 * lines.len() as u64 + 1_000_000;
            let mut all = 0u64;
            for line in &lines {
                edges.cells(line, 0, |cell| {
                    counts[cell] += 1;
                    all += 1;
                    all <= most
                });
                if all > most {
                    break;
                }
            }
            // Once to count them, and once more to write them down.
            if !work.add(2 * all as usize) {
                return None;
            }
            if all > most {
                cell *= 2;
                continue;
            }
            let mut sum = 0;
            for count in &mut counts {
                sum += *count;
                *count = sum - *count;
            }
            // Now each is the start of its cell, and moves to its end.
            let mut inside = vec![0; sum as usize];
            for (n, line) in lines.iter().enumerate() {
                edges.cells(line, 0, |cell| {
                    inside[counts[cell] as usize] = n as u32;
                    counts[cell] += 1;
                    true
                });
            }
            (edges.lines, edges.ends, edges.inside) = (lines, counts, inside);
            return Some(edges);
        }
    }

    /// The cells of the box around a line, made larger by `more`, until `each` says stop.
    fn cells(&self, (a, b): &Line, more: i64, mut each: impl FnMut(usize) -> bool) {
        let range = |a: i32, b: i32, from: i64, count: i64| {
            let (a, b) = (i64::from(a.min(b)) - more, i64::from(a.max(b)) + more);
            let at = |v: i64| (v - from).div_euclid(self.cell);
            (at(a).max(0), at(b).min(count - 1))
        };
        let (c0, c1) = range(a.0, b.0, self.from.0, self.columns);
        let (r0, r1) = range(a.1, b.1, self.from.1, self.rows);
        for row in r0..=r1 {
            for column in c0..=c1 {
                if !each((row * self.columns + column) as usize) {
                    return;
                }
            }
        }
    }

    fn in_cell(&self, cell: usize) -> &[u32] {
        let start = if cell == 0 { 0 } else { self.ends[cell - 1] };
        &self.inside[start as usize..self.ends[cell] as usize]
    }

    fn touches(&self, [l, t, r, b]: [i64; 4], more: i64) -> bool {
        l - more <= self.to.0
            && r + more >= self.from.0
            && t - more <= self.to.1
            && b + more >= self.from.1
    }

    /// Whether a point is in one of the areas. An area with a hole has a slit to it, or
    /// the hole is an area of its own; both come out right by counting lines.
    fn has(&self, (x, y): Point, work: &Work) -> bool {
        let (px, py) = (i64::from(x), i64::from(y));
        if !work.add(1) || !self.touches([px, py, px, py], 0) {
            return false;
        }
        let row = (py - self.from.1) / self.cell;
        let first = (px - self.from.0) / self.cell;
        let mut is_in = false;
        for column in first..self.columns {
            let cell = (row * self.columns + column) as usize;
            let lines = self.in_cell(cell);
            if !work.add(lines.len()) {
                break;
            }
            for n in lines {
                let (a, b) = self.lines[*n as usize];
                if (a.1 > y) == (b.1 > y) {
                    continue;
                }
                let part = (py - i64::from(a.1)) as f64 / (i64::from(b.1) - i64::from(a.1)) as f64;
                let at = f64::from(a.0) + part * (f64::from(b.0) - f64::from(a.0));
                // The line is in several cells and counts in the one where it crosses.
                let own =
                    ((at.floor() as i64 - self.from.0) / self.cell).clamp(0, self.columns - 1);
                if at > px as f64 && own == column {
                    is_in = !is_in;
                }
            }
        }
        is_in
    }

    /// The distance from a line to the nearest of these lines, if that is below `most`.
    fn nearest(&self, line: Line, most: f64, work: &Work) -> Option<f64> {
        // A long line is looked at in parts, so that not everything beside it counts.
        let (a, b) = (as_f64(line.0), as_f64(line.1));
        let long = (b.0 - a.0).hypot(b.1 - a.1);
        let parts = (long / (4 * self.cell) as f64).ceil().clamp(1.0, 10_000.0) as u32;
        let mut found: Option<f64> = None;
        let at = |n: u32| {
            let part = f64::from(n) / f64::from(parts);
            let (x, y) = (a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part);
            (x.round() as i32, y.round() as i32)
        };
        for n in 0..parts {
            let part = (at(n), at(n + 1));
            self.cells(&part, most.max(0.0).ceil() as i64, |cell| {
                let lines = self.in_cell(cell);
                if !work.add(lines.len()) {
                    return false;
                }
                for n in lines {
                    let d = between(part, self.lines[*n as usize]);
                    if d < most && found.is_none_or(|f| d < f) {
                        found = Some(d);
                    }
                }
                true
            });
            if work.is_too_much() {
                break;
            }
        }
        found
    }
}

/// The lines around an area, sorted when they are first needed.
#[derive(Default)]
struct Lazy(OnceCell<Option<Edges>>);

impl Lazy {
    fn get(&self, areas: &[Vec<Point>], work: &Work) -> Option<&Edges> {
        self.0.get_or_init(|| Edges::new(areas, work)).as_ref()
    }
}

/// Counts what has been done, so that a crafted board can't keep etchy busy for hours, and
/// stops when the user does.
struct Work<'a> {
    left: Cell<u64>,
    /// When to look at `cancel` again.
    look: Cell<u64>,
    cancel: &'a Cancel,
}

impl<'a> Work<'a> {
    fn new(most: u64, cancel: &'a Cancel) -> Self {
        Self {
            left: Cell::new(most),
            look: Cell::new(most),
            cancel,
        }
    }

    /// Whether to go on. Every loop over something of the design adds what it looks at.
    fn add(&self, count: usize) -> bool {
        let mut left = self.left.get().saturating_sub(count as u64 + 1);
        if left < self.look.get() {
            self.look.set(left.saturating_sub(100_000));
            if self.cancel.is_cancelled() {
                left = 0;
            }
        }
        self.left.set(left);
        left > 0
    }

    fn is_too_much(&self) -> bool {
        self.left.get() == 0
    }
}

fn as_f64(p: Point) -> (f64, f64) {
    (f64::from(p.0), f64::from(p.1))
}

fn from_point(p: (f64, f64), (a, b): ((f64, f64), (f64, f64))) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let long = dx * dx + dy * dy;
    let along = if long == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / long).clamp(0.0, 1.0)
    };
    (p.0 - a.0 - along * dx).hypot(p.1 - a.1 - along * dy)
}

/// The distance between two lines.
fn between(p: Line, q: Line) -> f64 {
    let (a, b, c, d) = (as_f64(p.0), as_f64(p.1), as_f64(q.0), as_f64(q.1));
    let side = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| {
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    let cross = side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0;
    if cross {
        return 0.0;
    }
    let ends = [
        from_point(a, (c, d)),
        from_point(b, (c, d)),
        from_point(c, (a, b)),
        from_point(d, (a, b)),
    ];
    ends.into_iter().fold(f64::INFINITY, f64::min)
}

impl Shape {
    fn lines(&self) -> Vec<Line> {
        match (&self.points[..], self.closed) {
            ([one], _) => vec![(*one, *one)],
            (points, true) => lines_of(points).collect(),
            (points, false) => points.windows(2).map(|w| (w[0], w[1])).collect(),
        }
    }

    /// Points along it, no further apart than `step`, but not too many.
    fn samples(&self, step: f64) -> Vec<Point> {
        let mut out = Vec::new();
        for (a, b) in self.lines() {
            let (p, q) = (as_f64(a), as_f64(b));
            let parts = ((q.0 - p.0).hypot(q.1 - p.1) / step)
                .ceil()
                .clamp(1.0, 200.0) as u32;
            for n in 0..=parts {
                let part = f64::from(n) / f64::from(parts);
                let at = (p.0 + (q.0 - p.0) * part, p.1 + (q.1 - p.1) * part);
                out.push((at.0.round() as i32, at.1.round() as i32));
            }
            if out.len() > 2000 {
                break;
            }
        }
        out
    }

    fn distance(&self, p: Point) -> f64 {
        let near = self.lines().into_iter().map(|l| between(l, (p, p)));
        let near = near.fold(f64::INFINITY, f64::min) - f64::from(self.radius);
        let mut is_in = false;
        for (a, b) in lines_of(&self.points).filter(|(a, b)| (a.1 > p.1) != (b.1 > p.1)) {
            let (a, b, p) = (as_f64(a), as_f64(b), as_f64(p));
            is_in ^= p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0);
        }
        match self.closed && is_in {
            true => near.min(0.0),
            false => near,
        }
    }

    fn middle(&self) -> Point {
        let [l, t, r, b] = self.bounds().unwrap_or_default();
        (((l + r) / 2) as i32, ((t + b) / 2) as i32)
    }

    fn bounds(&self) -> Option<[i64; 4]> {
        box_of(self.points.iter().copied())
    }
}

/// A zone whose copper can't be right, and why.
struct Stale {
    zone: String,
    layer: String,
    why: String,
}

/// How far from a zone the board's edge can be and still matter to it, in nanometres. KiCad
/// asks for half a millimetre if nothing else is set.
const EDGE_REACH: f64 = 1e6;

const TOO_MUCH: &str =
    "the check of the copper fills was not done to its end, because the board has too much in \
     it, so they may be out of date";

const WHAT_TO_DO: &str = "refill all zones in KiCad (B), save and compare again";

fn as_warnings(stale: Vec<Stale>) -> Vec<String> {
    // One line for each zone and reason, with all its layers.
    let mut lines: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut known: HashMap<(String, String), usize> = HashMap::new();
    for s in stale {
        let at = *known
            .entry((s.zone.clone(), s.why.clone()))
            .or_insert(lines.len());
        match lines.get_mut(at) {
            Some(line) => line.2.push(s.layer),
            None => lines.push((s.zone, s.why, vec![s.layer])),
        }
    }
    let more = lines.len().saturating_sub(MAX_NAMED);
    let lines = lines.into_iter().take(MAX_NAMED);
    let mut out: Vec<String> = lines
        .map(|(zone, why, layers)| {
            format!(
                "the copper fill of {zone} on {} may be out of date: {why}; {WHAT_TO_DO}",
                layers.join(" and ")
            )
        })
        .collect();
    if more > 0 {
        out.push(format!(
            "the copper fills of {more} more zones may be out of date; {WHAT_TO_DO}"
        ));
    }
    out
}

fn mm(p: Point) -> String {
    format!(
        "{:.2}, {:.2} mm",
        f64::from(p.0) / 1e6,
        f64::from(p.1) / 1e6
    )
}

/// Enough of a name to know it. Messages are made for every zone.
fn short(name: &str) -> &str {
    match name.char_indices().nth(80) {
        Some((end, _)) => &name[..end],
        None => name,
    }
}

impl Fills {
    fn net(&self, net: u32) -> &str {
        self.nets.get(net as usize).map_or("", String::as_str)
    }

    fn label(&self, zone: &Zone) -> String {
        match (short(&zone.name), short(self.net(zone.net))) {
            ("", "") => "the zone with no net".into(),
            ("", net) => format!("the zone {net}"),
            (name, "") => format!("the zone {name}"),
            (name, net) => format!("the zone {name} ({net})"),
        }
    }

    fn describe(&self, item: &Item) -> String {
        let what = match item.kind {
            Kind::Track => "a track",
            Kind::Via => "a via",
            Kind::Pad => "a pad",
            Kind::Drawing => "a drawing",
            Kind::Hole => "a hole",
            Kind::Edge => "the board's edge",
            Kind::Keepout => "a keepout area",
        };
        let net = match short(self.net(item.net)) {
            "" => String::new(),
            net => format!(" of {net}"),
        };
        // A long track is easiest found at its end, and a pad in its middle.
        let at = match item.shape.closed {
            true => item.shape.middle(),
            false => item.shape.points[0],
        };
        format!("{what}{net} at {}", mm(at))
    }

    /// Whether copper of this zone may touch the item.
    fn is_same_net(zone: &Zone, item: &Item) -> bool {
        zone.net != 0 && zone.net == item.net
    }

    /// What does not fit in this board by itself.
    pub fn problems(&self, cancel: &Cancel) -> Vec<String> {
        if self.too_big {
            return vec![TOO_MUCH.into()];
        }
        self.problems_within(&Work::new(MAX_WORK, cancel))
    }

    fn problems_within(&self, work: &Work) -> Vec<String> {
        let mut stale = Vec::new();
        // Everything that does not depend on two things is worked out once.
        let items: Vec<(&Item, [i64; 4], Lazy)> = self
            .items
            .iter()
            .take_while(|item| work.add(item.shape.points.len()))
            .filter_map(|item| Some((item, item.shape.bounds()?, Lazy::default())))
            .collect();
        // The box of each area, and of all areas of a layer.
        type Boxes = (Option<[i64; 4]>, Vec<Option<[i64; 4]>>);
        let boxes: Vec<BTreeMap<usize, Boxes>> = self
            .zones
            .iter()
            .take_while(|zone| work.add(zone.fills.values().flatten().map(Vec::len).sum()))
            .map(|zone| {
                let fills = zone.fills.iter().map(|(layer, areas)| {
                    let each = areas.iter().map(|a| box_of(a.iter().copied())).collect();
                    (*layer, (box_of(areas.iter().flatten().copied()), each))
                });
                fills.collect()
            })
            .collect();
        for (n, zone) in self.zones.iter().enumerate().filter(|(_, z)| !z.teardrop) {
            if !work.add(1) {
                break;
            }
            let outline = Edges::new(&zone.outline, work);
            for (layer, areas) in &zone.fills {
                let Some(fill) = Edges::new(areas, work) else {
                    continue;
                };
                // The first, and how many.
                let mut first: Option<String> = None;
                let mut count = 0;
                let mut found = |what: &dyn Fn() -> String| {
                    first.get_or_insert_with(what);
                    count += 1;
                };
                for (item, bounds, edges) in &items {
                    if !work.add(0) {
                        break;
                    }
                    let reach = i64::from(item.shape.radius) + i64::from(zone.clearance);
                    if fill.touches(*bounds, reach)
                        && item.layers.has(*layer)
                        && !Self::is_same_net(zone, item)
                        && self.is_too_near(zone, item, edges, &fill, work)
                    {
                        found(&|| self.describe(item));
                    }
                }
                for (other, boxes) in self.zones.iter().zip(&boxes).skip(n + 1) {
                    if !work.add(0) {
                        break;
                    }
                    let same = zone.net != 0 && zone.net == other.net;
                    let (Some(areas), Some((all, each))) =
                        (other.fills.get(layer), boxes.get(layer))
                    else {
                        continue;
                    };
                    let most = zone.clearance.min(other.clearance);
                    if !same
                        && !other.teardrop
                        && all.is_some_and(|b| fill.touches(b, most.into()))
                        && self.overlap(areas, each, &fill, most, work)
                    {
                        found(&|| self.label(other));
                    }
                }
                let why = match (first, &outline) {
                    (Some(one), _) if count == 1 => format!("{one} is in it or too close"),
                    (Some(one), _) => {
                        format!("{one} is in it or too close, and {} more", count - 1)
                    }
                    (None, Some(outline)) => {
                        let off = |p: &&Point| {
                            !outline.has(**p, work)
                                && outline.nearest((**p, **p), OUTSIDE, work).is_none()
                                && !work.is_too_much()
                        };
                        match areas.iter().flatten().find(off) {
                            Some(p) => format!("it is outside of the zone at {}", mm(*p)),
                            None => continue,
                        }
                    }
                    (None, None) => continue,
                };
                stale.push(Stale {
                    zone: self.label(zone),
                    layer: self.layers.get(*layer).cloned().unwrap_or_default(),
                    why,
                });
            }
        }
        let mut out = as_warnings(stale);
        if work.is_too_much() {
            out.insert(0, TOO_MUCH.into());
        }
        out
    }

    /// `area` is for that of a keepout.
    fn is_too_near(
        &self,
        zone: &Zone,
        item: &Item,
        area: &Lazy,
        fill: &Edges,
        work: &Work,
    ) -> bool {
        let radius = f64::from(item.shape.radius);
        let deep =
            |p: &Point| fill.has(*p, work) && fill.nearest((*p, *p), TOLERANCE, work).is_none();
        // A shape is looked at along all of its lines.
        work.add(item.shape.points.len());
        // What was asked after the work ran out has no true answer.
        let found = match item.kind {
            // These have no width, and copper may go right up to them.
            Kind::Edge => item.shape.samples(500_000.0).iter().any(deep),
            Kind::Keepout => {
                item.shape.samples(500_000.0).iter().any(deep)
                    || area
                        .get(std::slice::from_ref(&item.shape.points), work)
                        .is_some_and(|area| {
                            let ends = fill.lines.iter().map(|(a, _)| *a);
                            ends.into_iter().any(|p| {
                                work.add(0)
                                    && area.has(p, work)
                                    && area.nearest((p, p), TOLERANCE, work).is_none()
                            })
                        })
            }
            _ => {
                let own = match item.clearance {
                    Some(own) => own.min(zone.clearance),
                    None => zone.clearance,
                };
                // etchy does not know what a hole needs, and rules can allow less.
                let clearance = match item.kind {
                    Kind::Hole => 0,
                    _ if self.own_rules => 0,
                    _ => own,
                };
                let most = radius + f64::from(clearance) - TOLERANCE;
                let near = |line: &Line| fill.nearest(*line, most, work).is_some();
                item.shape.lines().iter().any(near) || deep(&item.shape.points[0])
            }
        };
        found && !work.is_too_much()
    }

    fn overlap(
        &self,
        areas: &[Vec<Point>],
        boxes: &[Option<[i64; 4]>],
        fill: &Edges,
        clearance: i32,
        work: &Work,
    ) -> bool {
        let clearance = if self.own_rules { 0 } else { clearance };
        let most = f64::from(clearance) - TOLERANCE;
        let found = areas.iter().zip(boxes).any(|(area, near)| {
            if !work.add(0) || !near.is_some_and(|b| fill.touches(b, clearance.into())) {
                return false;
            }
            lines_of(area).any(|line| {
                let b = box_of([line.0, line.1].into_iter());
                work.add(0)
                    && b.is_some_and(|b| fill.touches(b, clearance.into()))
                    && (most > 0.0 && fill.nearest(line, most, work).is_some()
                        || (fill.has(line.0, work)
                            && fill.nearest((line.0, line.0), TOLERANCE, work).is_none()))
            })
        });
        found && !work.is_too_much()
    }

    /// Something that stands for the item and is the same in every board that has it.
    fn key(&self, item: &Item) -> u64 {
        let mut hash = DefaultHasher::new();
        let shape = &item.shape;
        (item.kind, self.net(item.net)).hash(&mut hash);
        (&shape.points, shape.radius, shape.closed).hash(&mut hash);
        hash.finish()
    }
}

/// A board with what both sides are compared by, worked out once for each.
struct Side<'a> {
    fills: &'a Fills,
    bounds: Vec<Option<[i64; 4]>>,
    keys: Vec<u64>,
    /// The nets by numbers that are the same on both sides.
    nets: Vec<u32>,
}

impl<'a> Side<'a> {
    fn new(fills: &'a Fills, names: &mut HashMap<&'a str, u32>, work: &Work) -> Self {
        let points = fills.items.iter().map(|i| i.shape.points.len());
        work.add(points.sum::<usize>() + fills.nets.len());
        let nets = fills.nets.iter().map(|name| {
            let next = names.len() as u32;
            *names.entry(name).or_insert(next)
        });
        Self {
            fills,
            nets: nets.collect(),
            bounds: fills.items.iter().map(|i| i.shape.bounds()).collect(),
            keys: fills.items.iter().map(|i| fills.key(i)).collect(),
        }
    }

    fn net(&self, net: u32) -> u32 {
        self.nets.get(net as usize).copied().unwrap_or(0)
    }

    /// The items on a layer that are near something, with their keys.
    fn on(&self, layer: usize, near: &Edges, reach: i64, work: &Work) -> Vec<(&'a Item, u64)> {
        let all = self.fills.items.iter().zip(&self.bounds).zip(&self.keys);
        let all = all.take_while(|_| work.add(0));
        let found = all.filter(|((item, bounds), _)| {
            item.layers.has(layer)
                && bounds.is_some_and(|b| near.touches(b, reach + i64::from(item.shape.radius)))
        });
        found.map(|((item, _), key)| (item, *key)).collect()
    }
}

/// Takes the first of the zones with this key that has no partner yet.
fn first_free<K: Hash + Eq>(
    zones: &mut HashMap<K, Vec<usize>>,
    key: &K,
    used: &[bool],
) -> Option<usize> {
    // The first is last in the list.
    let list = zones.get_mut(key)?;
    while let Some(n) = list.pop() {
        if !used[n] {
            return Some(n);
        }
    }
    None
}

/// For each zone of the new board the one it was before: by its id, or by its copper if it
/// was drawn again, or by its net and name.
fn partners(old: &Side, new: &Side) -> Vec<Option<usize>> {
    let areas_key = |fills: &Fills, layer: usize, areas: &Vec<Vec<Point>>| {
        let mut hash = DefaultHasher::new();
        (fills.layers.get(layer), areas).hash(&mut hash);
        hash.finish()
    };
    let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut by_fill: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut by_net: HashMap<(u32, &str), Vec<usize>> = HashMap::new();
    for (n, zone) in old.fills.zones.iter().enumerate().rev() {
        if zone.teardrop {
            continue;
        }
        match zone.id.as_str() {
            "" => {
                let key = (old.net(zone.net), zone.name.as_str());
                by_net.entry(key).or_default().push(n);
            }
            id => by_id.entry(id).or_default().push(n),
        }
        for (layer, areas) in &zone.fills {
            let key = areas_key(old.fills, *layer, areas);
            by_fill.entry(key).or_default().push(n);
        }
    }
    let zones = &new.fills.zones;
    let mut used = vec![false; old.fills.zones.len()];
    let mut found = vec![None; zones.len()];
    for step in 0..3 {
        for (zone, found) in zones.iter().zip(&mut found) {
            if zone.teardrop || found.is_some() {
                continue;
            }
            *found = match step {
                0 if zone.id.is_empty() => None,
                0 => first_free(&mut by_id, &zone.id.as_str(), &used),
                1 => zone.fills.iter().find_map(|(layer, areas)| {
                    first_free(&mut by_fill, &areas_key(new.fills, *layer, areas), &used)
                }),
                _ => first_free(&mut by_net, &(new.net(zone.net), &zone.name), &used),
            };
            if let Some(n) = found {
                used[*n] = true;
            }
        }
    }
    found
}

/// Zones that were changed, or have other things around them than before, but have the
/// same copper.
pub fn stale_between(old: &Fills, new: &Fills, cancel: &Cancel) -> Vec<String> {
    // Each board says that by itself.
    if old.too_big || new.too_big {
        return Vec::new();
    }
    stale_within(old, new, &Work::new(MAX_WORK, cancel))
}

fn stale_within(old: &Fills, new: &Fills, work: &Work) -> Vec<String> {
    let mut names = HashMap::from([("", 0)]);
    let (old_side, new_side) = (
        Side::new(old, &mut names, work),
        Side::new(new, &mut names, work),
    );
    for zone in old.zones.iter().chain(&new.zones) {
        // Each is looked at to find its partner, and to see if it is the same.
        let areas = zone.fills.values().flatten().chain(&zone.outline);
        work.add(areas.map(Vec::len).sum());
    }
    if work.is_too_much() {
        return vec![TOO_MUCH.into()];
    }
    let partners = partners(&old_side, &new_side);
    let outlines: Vec<Lazy> = new.zones.iter().map(|_| Lazy::default()).collect();
    let shape_of = |z: &Zone| {
        let mut hash = DefaultHasher::new();
        (&z.id, &z.outline).hash(&mut hash);
        hash.finish()
    };
    let still: HashSet<u64> = new.zones.iter().map(shape_of).collect();
    let still: Vec<bool> = old
        .zones
        .iter()
        .map(|z| still.contains(&shape_of(z)))
        .collect();

    let mut stale = Vec::new();
    let mut same = 0;
    let mut filled = 0;
    for (at, zone) in new.zones.iter().enumerate() {
        let Some(before_at) = partners[at] else {
            continue;
        };
        if !work.add(1) {
            break;
        }
        let before = &old.zones[before_at];
        let mut changed: Vec<String> = Vec::new();
        if old_side.net(before.net) != new_side.net(zone.net) {
            changed.push("net".into());
        }
        if before.outline != zone.outline {
            changed.push("outline".into());
        }
        let names: BTreeSet<&String> = before.settings.keys().chain(zone.settings.keys()).collect();
        for name in names {
            let values = (before.settings.get(name), zone.settings.get(name));
            // Another KiCad writes other settings down.
            let known = old.format == new.format || (values.0.is_some() && values.1.is_some());
            if known && values.0 != values.1 && changed.len() < 5 {
                changed.push(short(name).into());
            }
        }
        for (layer, areas) in &zone.fills {
            filled += 1;
            let name = new.layers.get(*layer);
            let old_layer = old.layers.iter().position(|l| Some(l) == name);
            let old_areas = old_layer.and_then(|at| before.fills.get(&at));
            if old_areas != Some(areas) {
                continue;
            }
            same += 1;
            let why = if !changed.is_empty() {
                Some(format!(
                    "its {} changed but its copper did not",
                    changed.join(" and ")
                ))
            } else {
                let pair = Pair {
                    old: &old_side,
                    new: &new_side,
                    outlines: &outlines,
                    still: &still,
                    before: before_at,
                    zone: at,
                    old_layer: old_layer.unwrap_or(*layer),
                    layer: *layer,
                };
                left_behind(&pair, areas, work)
            };
            if let Some(why) = why {
                stale.push(Stale {
                    zone: new.label(zone),
                    layer: name.cloned().unwrap_or_default(),
                    why,
                });
            }
        }
    }
    let mut out = as_warnings(stale);
    if work.is_too_much() {
        out.insert(0, TOO_MUCH.into());
    }
    if out.is_empty() && old.rules != new.rules && same > 0 && same == filled {
        out.push(format!(
            "the copper fills may be out of date: the design rules or net classes changed, but \
             no fill did; {WHAT_TO_DO}"
        ));
    }
    out
}

/// A zone with the same copper on a layer in both boards.
struct Pair<'a> {
    old: &'a Side<'a>,
    new: &'a Side<'a>,
    /// Of the new zones.
    outlines: &'a [Lazy],
    /// Whether each old zone is in the new board as it was.
    still: &'a [bool],
    before: usize,
    zone: usize,
    old_layer: usize,
    layer: usize,
}

/// Something that was in the way of the copper and is gone, while the copper still goes
/// around it.
fn left_behind(pair: &Pair, areas: &[Vec<Point>], work: &Work) -> Option<String> {
    let found = left_behind_within(pair, areas, work);
    // What was asked after the work ran out has no true answer.
    found.filter(|_| !work.is_too_much())
}

fn left_behind_within(pair: &Pair, areas: &[Vec<Point>], work: &Work) -> Option<String> {
    let (old, new) = (pair.old, pair.new);
    let zone = &new.fills.zones[pair.zone];
    let outline = pair.outlines[pair.zone].get(&zone.outline, work)?;
    let fill = Edges::new(areas, work)?;
    let reach = (i64::from(zone.clearance) + i64::from(zone.min_width)).max(EDGE_REACH as i64);
    let then = old.on(pair.old_layer, outline, reach, work);
    let now = new.on(pair.layer, outline, reach, work);
    let keys = |items: &[(&Item, u64)]| items.iter().map(|(_, k)| *k).collect::<HashSet<u64>>();
    let (old_keys, new_keys) = (keys(&then), keys(&now));
    let net = new.net(zone.net);
    let is_own = |side: &Side, item: &Item| net != 0 && side.net(item.net) == net;

    // A pad of the zone's own net gets a gap and spokes, unless they are joined. How its
    // corners are rounded makes no difference worth a word.
    if !zone.solid {
        let size = |i: &Item| {
            let [l, t, r, b] = i.shape.bounds().unwrap_or_default();
            let by = i64::from(i.shape.radius);
            (l - by, t - by, r + by, b + by)
        };
        let pads = |side: &Side, items: &[(&Item, u64)]| {
            let own = |i: &Item| i.kind == Kind::Pad && i.spokes && is_own(side, i);
            let own = items.iter().filter(|(i, _)| own(i));
            let inside = own.filter(|(i, _)| outline.has(i.shape.middle(), work));
            inside.map(|(i, _)| (*i).clone()).collect::<Vec<Item>>()
        };
        let (then, now) = (pads(old, &then), pads(new, &now));
        let sizes = |pads: &[Item]| pads.iter().map(size).collect::<HashSet<_>>();
        let (then_sizes, now_sizes) = (sizes(&then), sizes(&now));
        if let Some(pad) = now.iter().find(|i| !then_sizes.contains(&size(i))) {
            return Some(format!(
                "{} is new or changed, but the copper is not",
                new.fills.describe(pad)
            ));
        }
        if let Some(pad) = then.iter().find(|i| !now_sizes.contains(&size(i))) {
            return Some(format!(
                "{} is gone or changed, but the copper is not",
                old.fills.describe(pad)
            ));
        }
    }

    // The board's edge decides where all copper ends. If it is open, nothing is certain.
    let is_near =
        |p: &Point| outline.has(*p, work) || outline.nearest((*p, *p), EDGE_REACH, work).is_some();
    let edge_changed = |items: &[(&Item, u64)], other: &HashSet<u64>| {
        let edges = items.iter().filter(|(i, _)| i.kind == Kind::Edge);
        let mut changed = edges.filter(|(_, key)| !other.contains(key));
        changed.any(|(i, _)| !work.is_too_much() && i.shape.samples(500_000.0).iter().any(is_near))
    };
    if edge_changed(&then, &new_keys) || edge_changed(&now, &old_keys) {
        return Some("the board's edge changed there, but the copper did not".into());
    }

    let all = new.fills.zones.iter().zip(pair.outlines).enumerate();
    let all = all.take_while(|_| work.add(0));
    let others: Vec<(&Zone, &Lazy)> = all
        .filter(|(n, (z, _))| *n != pair.zone && z.layers.has(pair.layer))
        .filter(|(_, (z, _))| z.priority >= zone.priority)
        .map(|(_, other)| other)
        .collect();
    let in_the_way = now.iter().filter(|(i, _)| !is_own(new, i));
    let in_the_way: Vec<&Item> = in_the_way.map(|(i, _)| *i).collect();
    let gone = then
        .iter()
        .filter(|(i, key)| !is_own(old, i) && !new_keys.contains(key));

    // How far the copper keeps away from an item: what its net class asks for, or more if
    // the nearest copper is that far away for another reason.
    let half = f64::from(zone.min_width) / 2.0 + TOLERANCE;
    let kept = |item: &Item| {
        let radius = f64::from(item.shape.radius);
        let widest = new.fills.widest.map(|w| w.max(item.clearance.unwrap_or(0)));
        let mut kept = widest.map_or(5e6, f64::from);
        for p in item.shape.samples(500_000.0) {
            if work.is_too_much() {
                break;
            }
            if let Some(d) = fill.nearest((p, p), radius + kept, work) {
                kept = kept.min(d - radius);
            }
        }
        kept.max(f64::from(zone.clearance))
    };
    let is_free = |p: Point, margin: f64| {
        !work.is_too_much()
            && !fill.has(p, work)
            && outline.has(p, work)
            && outline.nearest((p, p), half, work).is_none()
            && !others.iter().any(|(z, lines)| {
                work.add(0) && lines.get(&z.outline, work).is_some_and(|o| o.has(p, work))
            })
            && in_the_way.iter().all(|i| {
                if !work.add(i.shape.points.len()) {
                    return false;
                }
                let away = i.shape.distance(p);
                away > margin && (away > 5e6 || away > kept(i) + half)
            })
    };
    let margin = f64::from(zone.clearance) + half;
    for (item, _) in gone {
        if work.is_too_much() {
            return None;
        }
        let along = item.shape.samples(250_000.0);
        if along.iter().any(|p| is_free(*p, margin)) {
            return Some(format!(
                "{} is gone or moved, but the copper still goes around it",
                old.fills.describe(item)
            ));
        }
    }
    for (n, z) in old.fills.zones.iter().enumerate() {
        if !work.add(0) {
            return None;
        }
        if n == pair.before || z.teardrop || pair.still[n] {
            continue;
        }
        for points in z.fills.get(&pair.old_layer).into_iter().flatten() {
            let step = (points.len() / 50).max(1);
            let mut some = points.iter().step_by(step);
            if work.add(0) && some.any(|p| is_free(*p, margin)) {
                return Some(format!(
                    "{} is gone or changed, but the copper still goes around it",
                    old.fills.label(z)
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_plan::read_tree;
    use std::path::{Path, PathBuf};

    fn fills_with(text: &[u8], rules: Option<&[u8]>) -> Fills {
        let root = read_tree(text).unwrap();
        Fills::read(
            &root,
            &Layers::read(&root).unwrap(),
            None,
            rules,
            &Cancel::default(),
        )
    }

    fn fills(body: &str) -> Fills {
        let text = format!(
            "(kicad_pcb (version 20241229) (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) \
             (25 \"Edge.Cuts\" user)) (net 0 \"\") (net 1 \"GND\") (net 2 \"SDA\") {body})"
        );
        fills_with(text.as_bytes(), None)
    }

    /// A zone from 0, 0 to 20, 20, with copper from 0.1 to 19.9 and a hole in it from
    /// 8, 8 to 12, 12.
    fn zone(settings: &str) -> String {
        format!(
            "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (uuid \"z\") {settings} \
             (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill yes (thermal_gap 0.5)) \
             (polygon (pts (xy 0 0) (xy 20 0) (xy 20 20) (xy 0 20))) \
             (filled_polygon (layer \"F.Cu\") (pts (xy 0.1 0.1) (xy 19.9 0.1) (xy 19.9 19.9) \
             (xy 0.1 19.9) (xy 0.1 8) (xy 8 8) (xy 8 12) (xy 12 12) (xy 12 8) (xy 0.1 8))))"
        )
    }

    fn track(net: u32, x: f64, y: f64) -> String {
        let end = x + 1.0;
        format!(
            "(segment (start {x} {y}) (end {end} {y}) (width 0.2) (layer \"F.Cu\") (net {net}))"
        )
    }

    fn problems(more: &str) -> String {
        fills(&(zone("") + more))
            .problems(&Cancel::default())
            .join("\n")
    }

    #[test]
    fn copper_of_another_net_in_a_fill_is_found() {
        assert_eq!(problems(""), "");
        // In the hole, half a millimetre or more from the copper.
        assert_eq!(problems(&track(2, 9.5, 10.0)), "");
        // Its own net, and the other side.
        assert_eq!(problems(&track(1, 2.0, 4.0)), "");
        assert_eq!(problems(&track(2, 2.0, 4.0).replace("F.Cu", "B.Cu")), "");
        // In the copper, over its edge, and too close to it. A width of 0.2 leaves
        // 0.599 mm to the line itself.
        for (x, y, near) in [
            (2.0, 4.0, true),
            (9.0, 8.1, true),
            (9.0, 8.59, true),
            (9.0, 8.601, false),
            (9.0, 8.7, false),
        ] {
            let found = problems(&track(2, x, y));
            assert_eq!(!found.is_empty(), near, "{x}, {y}: {found}");
            if near {
                assert!(found.contains("the zone GND on F.Cu"), "{found}");
                assert!(found.contains("a track of SDA at"), "{found}");
                assert!(found.contains("refill all zones in KiCad (B)"), "{found}");
            }
        }
        for item in [
            "(via (at 4 4) (size 0.8) (drill 0.4) (layers \"F.Cu\" \"B.Cu\") (net 2))",
            "(gr_circle (center 4 4) (end 5 4) (stroke (width 0.1) (type solid)) (fill no) \
             (layer \"F.Cu\"))",
            "(gr_line (start 4 4) (end 4 12) (stroke (width 0.1) (type solid)) \
             (layer \"Edge.Cuts\"))",
            "(zone (net 0) (net_name \"\") (layer \"F.Cu\") (keepout (copperpour not_allowed)) \
             (polygon (pts (xy 2 2) (xy 4 2) (xy 4 4) (xy 2 4))))",
            "(zone (net 2) (net_name \"SDA\") (layer \"F.Cu\") (connect_pads (clearance 0.5)) \
             (polygon (pts (xy 2 2) (xy 4 2) (xy 4 4) (xy 2 4))) (filled_polygon \
             (layer \"F.Cu\") (pts (xy 2 2) (xy 4 2) (xy 4 4) (xy 2 4))))",
        ] {
            assert_ne!(problems(item), "", "{item}");
        }
    }

    #[test]
    fn pads_are_seen_as_they_are_drawn() {
        let pad = |form: &str, x: f64, turn: f64| {
            format!(
                "(footprint \"x\" (layer \"F.Cu\") (at 10 10 90) (pad \"1\" smd {form} \
                 (at 0 {x} {turn}) (size 2 1) (layers \"F.Cu\") (roundrect_rratio 0.25) (net 2 \"SDA\")))"
            )
        };
        // The hole goes from 8 to 12, so there is room for 1 on each side of the pad,
        // and 1.5 on the others.
        for form in ["rect", "oval", "roundrect"] {
            assert_eq!(problems(&pad(form, 0.0, 0.0)), "", "{form}");
            assert_eq!(problems(&pad(form, 0.4, 0.0)), "", "{form}");
            assert_ne!(problems(&pad(form, 0.6, 0.0)), "", "{form}");
            // Turned, there is more room on that side.
            assert_eq!(problems(&pad(form, 0.6, 90.0)), "", "{form}");
        }
        // A smaller clearance of its own goes first.
        let own = pad("rect", 0.6, 0.0).replace("(size 2 1)", "(size 2 1) (clearance 0.1)");
        assert_eq!(problems(&own), "");
        // Rules can allow less than the zone.
        let body = zone("") + &track(2, 9.0, 8.3);
        let text = format!(
            "(kicad_pcb (version 20241229) (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) {body})"
        );
        let with = |rules: Option<&[u8]>| {
            fills_with(text.as_bytes(), rules)
                .problems(&Cancel::default())
                .len()
        };
        assert_eq!(with(None), 1);
        assert_eq!(
            with(Some(b"(rule x (constraint clearance (min 0.1mm)))")),
            0
        );
    }

    #[test]
    fn a_fill_outside_of_its_zone_is_found() {
        let smaller = zone("").replace("(xy 20 20) (xy 0 20)", "(xy 20 18) (xy 0 18)");
        let found = fills(&smaller).problems(&Cancel::default()).join("\n");
        assert!(found.contains("outside of the zone"), "{found}");
    }

    fn between(old: &str, new: &str) -> String {
        stale_between(&fills(old), &fills(new), &Cancel::default()).join("\n")
    }

    #[test]
    fn a_changed_zone_with_the_same_copper_is_found() {
        let before = zone("");
        assert_eq!(between(&before, &before), "");
        for (from, to, part) in [
            ("(clearance 0.5)", "(clearance 0.3)", "clearance"),
            ("(xy 20 0)", "(xy 25 0)", "outline"),
            (
                "(net 1) (net_name \"GND\")",
                "(net 2) (net_name \"SDA\")",
                "net",
            ),
            ("(uuid \"z\")", "(uuid \"z\") (priority 3)", "priority"),
            (
                "(min_thickness 0.25)",
                "(min_thickness 0.5)",
                "minimum width",
            ),
            ("(thermal_gap 0.5)", "(thermal_gap 0.6)", "thermal gap"),
            ("(connect_pads", "(connect_pads yes", "pad connections"),
        ] {
            let after = before.replacen(from, to, 1);
            assert_ne!(before, after);
            let found = between(&before, &after);
            assert!(found.contains(part), "{to}: {found}");
            assert!(found.contains("did not"), "{to}: {found}");
            // Refilled, it is a change like any other.
            let filled = after.replace("(xy 0.1 0.1)", "(xy 0.2 0.1)");
            assert_eq!(between(&before, &filled), "", "{to}");
        }
        // What does not matter to the copper.
        for (from, to) in [
            ("(uuid \"z\")", "(uuid \"z\") (name \"plane\") (locked yes)"),
            ("(uuid \"z\")", "(uuid \"z\") (hatch edge 0.5)"),
            ("(clearance 0.5)", "(clearance 0.50)"),
            ("(net 1)", "(net 7)"),
        ] {
            assert_eq!(between(&before, &before.replacen(from, to, 1)), "", "{to}");
        }
    }

    /// KiCad 10 writes no id for a teardrop, which has the net of the zone it touches.
    #[test]
    fn a_zone_is_not_taken_for_a_teardrop() {
        let teardrop = "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (attr (teardrop \
            (type padvia))) (polygon (pts (xy 30 0) (xy 31 0) (xy 31 1))) (filled_polygon \
            (layer \"F.Cu\") (pts (xy 30 0) (xy 31 0) (xy 31 1))))";
        let changed = zone("").replace("(clearance 0.5)", "(clearance 0.3)");
        for (old, new) in [
            (zone(""), changed.clone()),
            // Neither has an id, or the zone was drawn again.
            (
                zone("").replace("(uuid \"z\")", ""),
                changed.replace("(uuid \"z\")", ""),
            ),
            (zone(""), changed.replace("(uuid \"z\")", "(uuid \"new\")")),
        ] {
            let found = between(&format!("{teardrop} {old}"), &format!("{teardrop} {new}"));
            assert!(found.contains("clearance"), "{found}");
        }
        let held = track(2, 9.5, 10.0);
        let old = format!("{teardrop} {} {held}", zone(""));
        let found = between(&old, &format!("{teardrop} {}", zone("")));
        assert!(found.contains("still goes around it"), "{found}");
    }

    #[test]
    fn copper_that_goes_around_nothing_is_found() {
        let with = |more: &str| zone("") + more;
        let held = track(2, 9.5, 10.0);
        // It was the reason for the hole.
        let found = between(&with(&held), &with(""));
        assert!(
            found.contains("a track of SDA at 9.50, 10.00 mm is gone"),
            "{found}"
        );
        // Moved out of the way. In its new place it is also in the copper.
        let found = between(&with(&held), &with(&track(2, 2.0, 4.0)));
        assert!(found.contains("still goes around it"), "{found}");
        // Moved a little, so the hole is still needed, or never in the zone at all.
        assert_eq!(between(&with(&held), &with(&track(2, 9.6, 10.0))), "");
        assert_eq!(between(&with(&track(2, 30.0, 4.0)), &with("")), "");
        // Something else needs the hole now.
        let keepout = "(zone (net 0) (layer \"F.Cu\") (uuid \"k\") (keepout (copperpour \
            not_allowed)) (polygon (pts (xy 8 8) (xy 12 8) (xy 12 12) (xy 8 12))))";
        assert_eq!(between(&with(&held), &with(keepout)), "");
        // A keepout or another zone that is gone.
        assert_ne!(between(&with(keepout), &with("")), "");
        let other = "(zone (net 2) (net_name \"SDA\") (layer \"F.Cu\") (uuid \"o\") (polygon \
            (pts (xy 9 9) (xy 11 9) (xy 11 11) (xy 9 11))) (filled_polygon (layer \"F.Cu\") \
            (pts (xy 9 9) (xy 11 9) (xy 11 11) (xy 9 11))))";
        let found = between(&with(other), &with(""));
        assert!(found.contains("the zone SDA is gone"), "{found}");
    }

    #[test]
    fn a_plane_below_a_zone_does_not_need_its_gaps() {
        let held = track(2, 9.5, 10.0);
        let plane = |priority: u32| {
            format!(
                "(zone (net 3) (net_name \"VCC\") (layer \"F.Cu\") (uuid \"p\") (priority {priority}) \
                 (polygon (pts (xy -5 -5) (xy 25 -5) (xy 25 25) (xy -5 25))))"
            )
        };
        let over = zone("(priority 1)");
        let with = |plane: &str, held: &str| format!("{over} {plane} {held}");
        let found = between(&with(&plane(0), &held), &with(&plane(0), ""));
        assert!(found.contains("still goes around it"), "{found}");
        // One that goes first would take the room.
        assert_eq!(between(&with(&plane(2), &held), &with(&plane(2), "")), "");
    }

    /// With tracks on both sides, no copper is near enough to them to tell how far it has
    /// to stay away. The net classes do.
    #[test]
    fn a_gap_between_other_tracks_is_found() {
        let around = track(2, 9.5, 9.1) + &track(2, 9.5, 10.9);
        let text = |held: &str| {
            format!(
                "(kicad_pcb (version 20241229) (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) \
                 (net 1 \"GND\") (net 2 \"SDA\") {} {around} {held})",
                zone("").replace("(clearance 0.5)", "(clearance 0.3)")
            )
        };
        let read = |held: &str, clearance: f64| {
            let project = serde_json::json!({
                "net_settings": {"classes": [{"name": "Default", "clearance": clearance}]}
            });
            let root = read_tree(text(held).as_bytes()).unwrap();
            Fills::read(
                &root,
                &Layers::read(&root).unwrap(),
                Some(&project),
                None,
                &Cancel::default(),
            )
        };
        let held = track(2, 9.5, 10.0);
        let between =
            |c: f64| stale_between(&read(&held, c), &read("", c), &Cancel::default()).join("\n");
        assert!(
            between(0.2).contains("still goes around it"),
            "{}",
            between(0.2)
        );
        // This leaves no room for the least width of copper.
        assert_eq!(between(0.7), "");
    }

    #[test]
    fn a_moved_edge_with_the_same_copper_is_found() {
        let edge = |x: f64| {
            format!(
                "(gr_line (start {x} -1) (end {x} 21) (stroke (width 0.1) (type solid)) \
                 (layer \"Edge.Cuts\"))"
            )
        };
        let with = |x: f64| zone("") + &edge(x);
        assert_eq!(between(&with(20.5), &with(20.5)), "");
        for (old, new) in [(20.5, 21.0), (20.5, 40.0), (40.0, 20.5)] {
            let found = between(&with(old), &with(new));
            assert!(
                found.contains("the board's edge changed"),
                "{old} {new}: {found}"
            );
        }
        assert_eq!(between(&with(40.0), &with(50.0)), "");
        // How wide it is drawn does not matter.
        let wide = with(20.5).replace("(width 0.1)", "(width 0.2)");
        assert_eq!(between(&with(20.5), &wide), "");
    }

    #[test]
    fn a_pad_that_would_get_spokes_is_found() {
        let pad = |x: f64, more: &str| {
            format!(
                "(footprint \"x\" (layer \"F.Cu\") (at 4 4) (pad \"1\" smd rect (at {x} 0) \
                 (size 1 1) (layers \"F.Cu\") (net 1 \"GND\") {more}))"
            )
        };
        let with = |more: &str| zone("") + more;
        assert_ne!(between(&with(""), &with(&pad(0.0, ""))), "");
        assert_ne!(between(&with(&pad(0.0, "")), &with(&pad(1.0, ""))), "");
        assert_eq!(between(&with(&pad(0.0, "")), &with(&pad(0.0, ""))), "");
        let solid = pad(0.0, "(zone_connect 2)");
        assert_eq!(between(&with(""), &with(&solid)), "");
        assert_eq!(between(&with(""), &with(&pad(40.0, ""))), "");
    }

    #[test]
    fn changed_rules_with_no_new_fill_are_said() {
        let text = "(kicad_pcb (version 20241229) (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) "
            .to_string()
            + &zone("") + ")";
        let with = |rules: &str| fills_with(text.as_bytes(), Some(rules.as_bytes()));
        let same = stale_between(&with("a"), &with("a"), &Cancel::default());
        assert_eq!(same, [""; 0]);
        let found = stale_between(&with("a"), &with("b"), &Cancel::default());
        assert!(found[0].contains("design rules"), "{found:?}");
    }

    #[test]
    fn a_crafted_board_does_not_take_for_ever() {
        let start = std::time::Instant::now();
        // Long lines across each other, all around one zone.
        let mut comb = String::new();
        for n in 0..5_000 {
            let x = f64::from(n) * 0.004;
            comb.push_str(&format!("(xy {x} {}) ", if n % 2 == 0 { 0 } else { 20 }));
        }
        let zone = zone("").replace("(xy 0.1 0.1)", &comb);
        let tracks: String = (0..10_000)
            .map(|n| {
                let y = f64::from(n) * 0.002;
                format!(
                    "(segment (start -5 {y}) (end 25 {}) (width 0.1) (layer \"F.Cu\") (net 2))",
                    20.0 - y
                )
            })
            .collect();
        let cancel = Cancel::default();
        let few = Work::new(5_000_000, &cancel);
        let crafted = fills(&(zone + &tracks));
        assert_eq!(crafted.problems_within(&few)[0], TOO_MUCH);
        // Someone who stops it does not have to wait.
        cancel.cancel();
        let stopping = std::time::Instant::now();
        crafted.problems(&cancel);
        assert!(stopping.elapsed().as_secs() < 5, "{:?}", stopping.elapsed());
        assert!(start.elapsed().as_secs() < 100, "{:?}", start.elapsed());
    }

    /// Whatever there is much of, the check ends, and says so if it is not complete.
    #[test]
    fn many_of_everything_ends() {
        let start = std::time::Instant::now();
        let many = |count: usize, one: &dyn Fn(usize) -> String| -> String {
            (0..count).map(one).collect()
        };
        let square = "(polygon (pts (xy 0 0) (xy 20 0) (xy 20 20) (xy 0 20)))";
        let zones = |id: &'static str, more: &'static str| {
            move |n: usize| {
                let id = id.replace('N', &n.to_string());
                format!(
                    "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (uuid \"{id}\") {more} {square} \
                     (filled_polygon (layer \"F.Cu\") (pts (xy 1 1) (xy 9 1) (xy 9 9.{n}))))"
                )
            }
        };
        let tracks = many(20_000, &|n| track(2, 30.0, n as f64));
        let shapes = [
            many(20_000, &zones("N", "")),
            many(20_000, &zones("same", "")),
            many(20_000, &zones("", "")),
            many(3_000, &zones("N", "(net 0)")) + &tracks,
            many(3_000, &|n| {
                format!(
                    "(zone (net 0) (layer \"F.Cu\") (uuid \"k{n}\") (keepout (copperpour not_allowed)) \
                     {square})"
                )
            }) + &many(3_000, &zones("N", "")),
        ];
        for text in &shapes {
            let board = fills(text);
            let moved = fills(&text.replace("(xy 20 20)", "(xy 20 21)"));
            let cancel = Cancel::default();
            board.problems_within(&Work::new(20_000_000, &cancel));
            stale_within(&board, &board, &Work::new(20_000_000, &cancel));
            stale_within(&board, &moved, &Work::new(20_000_000, &cancel));
        }
        assert!(start.elapsed().as_secs() < 100, "{:?}", start.elapsed());
        // A little work left over is no reason to say nothing.
        let cancel = Cancel::default();
        let found = stale_within(
            &fills(&shapes[0]),
            &fills(&shapes[0]),
            &Work::new(1_000, &cancel),
        );
        assert_eq!(found, [TOO_MUCH]);
    }

    /// Long lines all over the board, each of which is in every part of it.
    #[test]
    fn lines_across_each_other_are_sorted_in_time() {
        let start = std::time::Instant::now();
        let mm = 1_000_000;
        let ends = |n: i32| match n % 2 {
            0 => (n, 0),
            _ => (200 * mm - n, 200 * mm),
        };
        let area: Vec<Point> = (0..300_000).map(ends).collect();
        let cancel = Cancel::default();
        let work = Work::new(MAX_WORK, &cancel);
        let areas = [area];
        let edges = Edges::new(&areas, &work).unwrap();
        // What it cost is at least what it holds.
        let spent = MAX_WORK - work.left.get();
        let held = edges.inside.len() + edges.ends.len() + edges.lines.len();
        assert!(spent > held as u64, "{spent} for {held}");
        // Without enough to finish, or after a stop, there is nothing.
        let few = Work::new(1_000_000, &cancel);
        assert!(Edges::new(&areas, &few).is_none() && few.is_too_much());
        cancel.cancel();
        let start_of_stop = std::time::Instant::now();
        assert!(Edges::new(&areas, &Work::new(MAX_WORK, &cancel)).is_none());
        assert!(start_of_stop.elapsed().as_secs() < 2);
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }

    #[test]
    fn arcs_do_not_grow_without_end() {
        let start = std::time::Instant::now();
        let arcs = "(arc (start 0 0) (mid 5000 5000) (end 0 9000))".repeat(60_000);
        let zone = format!(
            "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (uuid \"a\") (polygon (pts {arcs})))"
        );
        let board = fills(&zone);
        assert!(!board.too_big);
        let points: usize = board.zones[0].outline.iter().map(Vec::len).sum();
        let few = 60_000 * (FEW_STEPS as usize + 1);
        assert!(points < MANY_ARC_POINTS + few + 1000, "{points}");
        // Past the end nothing is kept, and that is said.
        let points = Points::default();
        points.add(MAX_POINTS + 1);
        assert!(points.is_too_much());
        let full = Fills {
            too_big: true,
            ..fills(&zone)
        };
        assert_eq!(full.problems(&Cancel::default()), [TOO_MUCH]);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    fn boards_in(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                boards_in(&path, found);
            } else if path.extension().is_some_and(|e| e == "kicad_pcb") {
                found.push(path);
            }
        }
        found.sort();
    }

    fn design(path: &Path) -> Fills {
        let root = read_tree(&std::fs::read(path).unwrap()).unwrap();
        let project = std::fs::read(path.with_extension("kicad_pro")).ok();
        let project = project.and_then(|p| serde_json::from_slice(&p).ok());
        let rules = std::fs::read(path.with_extension("kicad_dru")).ok();
        let layers = Layers::read(&root).unwrap();
        Fills::read(
            &root,
            &layers,
            project.as_ref(),
            rules.as_deref(),
            &Cancel::default(),
        )
    }

    /// The boards in KiCad's demos were filled and saved, all but two of them: their pads
    /// were given another net later, and KiCad fills them in another way.
    /// `ETCHY_KICAD_DEMOS_OLD` may name the demos of an older KiCad to compare with.
    #[test]
    fn demos_are_up_to_date() {
        let Some(demos) = std::env::var_os("ETCHY_KICAD_DEMOS") else {
            return;
        };
        let demos = PathBuf::from(demos);
        let old = std::env::var_os("ETCHY_KICAD_DEMOS_OLD").map(PathBuf::from);
        let mut paths = Vec::new();
        boards_in(&demos, &mut paths);
        let mut stale = Vec::new();
        for path in paths {
            let start = std::time::Instant::now();
            let fills = design(&path);
            let read = start.elapsed();
            let cancel = Cancel::default();
            let work = Work::new(MAX_WORK, &cancel);
            let mut problems = fills.problems_within(&work);
            let spent = MAX_WORK - work.left.get();
            // Against itself it has the most that is the same.
            let work = Work::new(MAX_WORK, &cancel);
            problems.extend(stale_within(&fills, &fills, &work));
            let pair = MAX_WORK - work.left.get();
            let points = fills.zones.iter().flat_map(|z| z.fills.values().flatten());
            let points: usize = points.map(Vec::len).sum();
            eprintln!("work {spent} and {pair}, points {points}");
            let checked = start.elapsed() - read;
            let before = old
                .as_ref()
                .map(|o| o.join(path.strip_prefix(&demos).unwrap()));
            let is_whole = |b: &PathBuf| std::fs::read(b).is_ok_and(|b| read_tree(&b).is_ok());
            if let Some(before) = before.filter(is_whole) {
                let pair = stale_between(&design(&before), &fills, &Cancel::default());
                eprintln!("a pair with {}", before.display());
                problems.extend(pair.into_iter().map(|p| format!("PAIR {p}")));
            }
            let zones = fills
                .zones
                .iter()
                .filter(|z| !z.fills.is_empty() && !z.teardrop);
            eprintln!(
                "{}: {} zones, {} items, read {read:?}, checked {checked:?}\n{problems:#?}",
                path.display(),
                zones.count(),
                fills.items.len(),
            );
            if !problems.is_empty() {
                stale.push(path.file_stem().unwrap().to_string_lossy().into_owned());
            }
        }
        stale.retain(|name| !["One-Air-Max", "tinytapeout-demo"].contains(&name.as_str()));
        assert_eq!(stale, [""; 0]);
    }
}
