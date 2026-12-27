//! A single board compared with the same board on a panel.
//!
//! etchy never lines up two boards. A panel is the exception: its boards are where the panel
//! wants them. So the holes of the single board have to be on the panel nearly all of them, at
//! one place that nothing else comes near, or nothing is compared. The board is then cut out
//! along the edge of the single one. What a cut can't show, such as a board that has grown, is
//! looked for and said.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::boolean;
use crate::diff::diff_layer;
use crate::error::Result;
use crate::geo::{Contour, PolygonSet, Pt, Shape};
use crate::model::{Board, DrillKind, Layer, LayerKind};
use crate::view::BoardDiff;

const UM: i64 = 1_000;
const MM: i64 = 1_000_000;
/// How far a hole may be from its place.
const HOLE_TOLERANCE: i64 = 5 * UM;
const LEAST_HOLES: usize = 20;
/// Of the holes, in percent.
const WHOLE: usize = 95;
const NEARLY: usize = 80;
const LEAD: usize = 5;
/// How many holes of the pattern are tried on every hole of the panel.
const MOST_ANCHORS: usize = 64;
const MOST_TRIES: usize = 20_000_000;
/// How often a hole is looked for in all, and how many places are kept. The real panels need
/// under a hundredth of this.
const MOST_LOOKS: usize = 300_000_000;
const MOST_PLACES: usize = 5_000;
/// From so many holes on none of the boards that is said, as they can be of another board.
const MOST_BESIDE: usize = 20;
/// No board is wider or higher.
const MOST_SIDE: i64 = 2_000 * MM;
/// As far as anything beside a board is looked at.
const MOST_REACH: i64 = 20 * MM;

/// What a comparison with a board on a panel came to.
#[derive(Debug, Clone)]
pub struct OnPanel {
    pub diff: BoardDiff,
    /// How many whole boards the panel has.
    pub boards: usize,
    /// How many of them are the same as the one that was compared, itself included.
    pub same: usize,
    /// Why this is the board, for a reader.
    pub evidence: Vec<String>,
    /// What was not compared, or may have changed without a difference to see.
    pub warnings: Vec<String>,
}

/// What to compare and how.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub single: &'a Board,
    pub panel: &'a Board,
    /// The single board is the old revision.
    pub single_is_old: bool,
    /// The files say that it is a panel. Then one board on it is enough.
    pub is_named: bool,
    /// The panels from the same release as the single board, to try the cut on.
    pub check: &'a [&'a Board],
    /// The larger grid step of the files, in nm.
    pub grid_nm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hole {
    at: Pt,
    size: i64,
}

/// Where a board is on a panel: turned by quarters and then moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    turn: u8,
    by: Pt,
    /// How many holes of the pattern are there.
    found: usize,
}

fn turned(p: Pt, turn: u8) -> Pt {
    match turn % 4 {
        0 => p,
        1 => Pt::new(-p.y, p.x),
        2 => Pt::new(-p.x, -p.y),
        _ => Pt::new(p.y, -p.x),
    }
}

impl Place {
    fn on_panel(&self, p: Pt) -> Pt {
        let p = turned(p, self.turn);
        Pt::new(p.x + self.by.x, p.y + self.by.y)
    }

    /// From the panel to where the single board is.
    fn back(&self, p: Pt) -> Pt {
        turned(Pt::new(p.x - self.by.x, p.y - self.by.y), 4 - self.turn)
    }

    fn box_on_panel(&self, b: Box4) -> Box4 {
        let (a, c) = (
            self.on_panel(Pt::new(b[0], b[1])),
            self.on_panel(Pt::new(b[2], b[3])),
        );
        [a.x.min(c.x), a.y.min(c.y), a.x.max(c.x), a.y.max(c.y)]
    }
}

type Box4 = [i64; 4];

fn box_of(points: impl IntoIterator<Item = Pt>) -> Option<Box4> {
    points.into_iter().fold(None, |b: Option<Box4>, p| {
        let b = b.unwrap_or([p.x, p.y, p.x, p.y]);
        Some([b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)])
    })
}

fn meet(a: Box4, b: Box4) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

fn grown(b: Box4, by: i64) -> Box4 {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

fn rect(b: Box4) -> Contour {
    vec![
        Pt::new(b[0], b[1]),
        Pt::new(b[2], b[1]),
        Pt::new(b[2], b[3]),
        Pt::new(b[0], b[3]),
    ]
}

/// Twice the area, with a sign for the direction.
fn area2(c: &[Pt]) -> i128 {
    let next = c.iter().cycle().skip(1);
    c.iter()
        .zip(next)
        .map(|(a, b)| i128::from(a.x) * i128::from(b.y) - i128::from(b.x) * i128::from(a.y))
        .sum()
}

fn length(c: &[Pt]) -> f64 {
    let next = c.iter().cycle().skip(1);
    c.iter()
        .zip(next)
        .map(|(a, b)| ((b.x - a.x) as f64).hypot((b.y - a.y) as f64))
        .sum()
}

fn is_inside(c: &[Pt], p: Pt) -> bool {
    let next = c.iter().cycle().skip(1);
    let crossed = c.iter().zip(next).filter(|(a, b)| {
        if (a.y > p.y) == (b.y > p.y) {
            return false;
        }
        // Whether the side is to the right of the point.
        let turn = i128::from(b.x - a.x) * i128::from(p.y - a.y)
            - i128::from(p.x - a.x) * i128::from(b.y - a.y);
        (turn > 0) == (b.y > a.y)
    });
    crossed.count() % 2 == 1
}

fn is_drill(layer: &Layer) -> bool {
    matches!(layer.kind, LayerKind::Drill(_))
}

/// The hole that a shape is, if it is round.
fn round(shape: &Shape) -> Option<Hole> {
    let [round] = &shape[..] else { return None };
    let b = box_of(round.iter().copied())?;
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    let circle = std::f64::consts::PI / 2.0 * (w as f64) * (w as f64);
    let share = area2(round).unsigned_abs() as f64 / circle;
    let is_round = (w - h).abs() <= 2 * UM && (0.97..1.01).contains(&share);
    is_round.then(|| Hole {
        at: Pt::new((b[0] + b[2]) / 2, (b[1] + b[3]) / 2),
        size: w,
    })
}

/// How much of a shape is inside the edge, from 0 to 1.
fn share_inside(shape: &Shape, edge: &Edge) -> f64 {
    let all = PolygonSet::new(vec![shape.clone()]).area_mm2();
    let inside = boolean::intersect(shape, std::slice::from_ref(&edge.line));
    inside.area_mm2() / all.max(1e-12)
}

/// The round holes of a board. Slots and holes that run into each other are left out.
fn holes_of(board: &Board) -> Vec<Hole> {
    let shapes = board.layers.iter().filter(|l| is_drill(l));
    let shapes = shapes.flat_map(|l| &l.geometry.shapes);
    let mut holes: Vec<Hole> = shapes.filter_map(round).collect();
    holes.sort_by_key(|h| (h.at.x, h.at.y, h.size));
    holes.dedup();
    holes
}

/// Holes by where they are.
struct Field {
    cells: HashMap<(i64, i64), Vec<Hole>>,
    /// How many holes have been looked at.
    looks: std::sync::atomic::AtomicUsize,
}

impl Field {
    const CELL: i64 = 200 * UM;

    fn new(holes: &[Hole]) -> Self {
        let mut cells: HashMap<(i64, i64), Vec<Hole>> = HashMap::new();
        for hole in holes {
            let cell = (
                hole.at.x.div_euclid(Self::CELL),
                hole.at.y.div_euclid(Self::CELL),
            );
            cells.entry(cell).or_default().push(*hole);
        }
        Self {
            cells,
            looks: 0.into(),
        }
    }

    fn is_spent(&self) -> bool {
        self.looks.load(std::sync::atomic::Ordering::Relaxed) > MOST_LOOKS
    }

    /// The nearest hole of this size, not farther than `most` along either axis.
    fn near(&self, at: Pt, size: i64, most: i64) -> Option<Hole> {
        let cell = |v: i64| v.div_euclid(Self::CELL);
        let mut best: Option<(i64, Hole)> = None;
        let mut looks = 1;
        for x in cell(at.x - most)..=cell(at.x + most) {
            for y in cell(at.y - most)..=cell(at.y + most) {
                for hole in self.cells.get(&(x, y)).into_iter().flatten() {
                    looks += 1;
                    let off = (hole.at.x - at.x).abs().max((hole.at.y - at.y).abs());
                    let fits = off <= most && (hole.size - size).abs() <= HOLE_TOLERANCE;
                    if fits && best.is_none_or(|(least, _)| off < least) {
                        best = Some((off, *hole));
                    }
                }
            }
        }
        self.looks
            .fetch_add(looks, std::sync::atomic::Ordering::Relaxed);
        best.map(|(_, hole)| hole)
    }
}

/// Sizes that are the same but for rounding.
fn size_key(size: i64) -> i64 {
    (size + 5 * UM) / (10 * UM)
}

/// Every place on the panel with nearly all holes of the pattern, the best first.
fn places_of(pattern: &[Hole], panel: &[Hole]) -> std::result::Result<Vec<Place>, String> {
    let mut by_size: HashMap<i64, Vec<Hole>> = HashMap::new();
    for hole in panel {
        by_size.entry(size_key(hole.size)).or_default().push(*hole);
    }
    let same_size = |size: i64| {
        let key = size_key(size);
        (key - 1..=key + 1).flat_map(|k| by_size.get(&k).into_iter().flatten())
    };
    // Sizes that the panel has few of leave few places to look at.
    let mut order = pattern.to_vec();
    order.sort_by_key(|h| (same_size(h.size).count(), h.size, h.at.x, h.at.y));
    // One of these is there wherever 80 % of all are. With very many holes a share of them is
    // enough: half are of the rarest sizes, and half are from all over the board.
    let enough = order.len() * (100 - NEARLY) / 100 + 1;
    let anchors: Vec<Hole> = match enough <= MOST_ANCHORS {
        true => order[..enough].to_vec(),
        false => {
            let half = MOST_ANCHORS / 2;
            let rest = &order[half..];
            let spread = rest.iter().step_by((rest.len() / half).max(1)).take(half);
            order[..half].iter().chain(spread).copied().collect()
        }
    };
    let tries: usize = anchors.iter().map(|a| 4 * same_size(a.size).count()).sum();
    if tries > MOST_TRIES {
        return Err("the panel has more holes than etchy searches".into());
    }

    let field = Field::new(panel);
    let may_miss = order.len() * (100 - NEARLY) / 100;
    let mut seen: HashSet<(u8, i64, i64)> = HashSet::new();
    let mut places: Vec<Place> = Vec::new();
    for turn in 0..4_u8 {
        let turned_order: Vec<(Pt, i64)> =
            order.iter().map(|h| (turned(h.at, turn), h.size)).collect();
        for anchor in &anchors {
            let from = turned(anchor.at, turn);
            for hole in same_size(anchor.size) {
                let by = Pt::new(hole.at.x - from.x, hole.at.y - from.y);
                if field.is_spent() || places.len() > MOST_PLACES {
                    return Err("the holes fit the panel in more ways than etchy looks at".into());
                }
                // Small enough that the first look finds what is anywhere in it.
                let step = HOLE_TOLERANCE;
                if !seen.insert((turn, by.x.div_euclid(step), by.y.div_euclid(step))) {
                    continue;
                }
                // The anchor itself can be off, so the first look is not as strict.
                let look = |by: Pt, most: i64| {
                    let (mut missed, mut off) = (0, Vec::with_capacity(order.len()));
                    for (at, size) in &turned_order {
                        // Too much is refused at the next place.
                        if field.is_spent() {
                            return None;
                        }
                        let at = Pt::new(at.x + by.x, at.y + by.y);
                        match field.near(at, *size, most) {
                            Some(there) => off.push((there.at.x - at.x, there.at.y - at.y)),
                            None => {
                                missed += 1;
                                if missed > may_miss {
                                    return None;
                                }
                            }
                        }
                    }
                    Some(off)
                };
                let Some(off) = look(by, 2 * HOLE_TOLERANCE) else {
                    continue;
                };
                let middle = |mut v: Vec<i64>| {
                    v.sort_unstable();
                    v[v.len() / 2]
                };
                let by = Pt::new(
                    by.x + middle(off.iter().map(|o| o.0).collect()),
                    by.y + middle(off.iter().map(|o| o.1).collect()),
                );
                let Some(off) = look(by, HOLE_TOLERANCE) else {
                    continue;
                };
                let place = Place {
                    turn,
                    by,
                    found: off.len(),
                };
                let is_same = |p: &Place| {
                    p.turn == turn && (p.by.x - by.x).abs().max((p.by.y - by.y).abs()) < 50 * UM
                };
                match places.iter_mut().find(|p| is_same(p)) {
                    Some(known) if known.found < place.found => *known = place,
                    Some(_) => {}
                    None => places.push(place),
                }
            }
        }
    }
    if field.is_spent() {
        return Err("the holes fit the panel in more ways than etchy looks at".into());
    }
    places.sort_by_key(|p| (std::cmp::Reverse(p.found), p.turn, p.by.y, p.by.x));
    Ok(places)
}

/// The edge of a single board: the inside of the closed line that its outline layer draws.
#[derive(Debug)]
struct Edge {
    line: Contour,
    corners: Box4,
    width: i64,
    /// There is another line well inside this one.
    is_double: bool,
}

fn edge_of(board: &Board, holes: &[Hole]) -> Option<Edge> {
    let outlines = board.layers.iter().filter(|l| l.kind == LayerKind::Outline);
    let mut found: Vec<(i128, Edge)> = Vec::new();
    for shape in outlines.flat_map(|l| &l.geometry.shapes) {
        let (outer, inner) = shape.split_first()?;
        let hole = inner.iter().max_by_key(|c| area2(c).unsigned_abs());
        let whole = area2(outer).unsigned_abs();
        let (mut line, width) = match hole {
            Some(hole) if area2(hole).unsigned_abs() * 2 >= whole => {
                let between = (whole - area2(hole).unsigned_abs()) as f64 / 2.0;
                (hole.clone(), (between / length(hole)) as i64)
            }
            // A filled outline is as good, with or without cutouts.
            _ if line_width(shape) > MM => (outer.clone(), 0),
            _ => continue,
        };
        if area2(&line) < 0 {
            line.reverse();
        }
        let inside = holes.iter().filter(|h| is_inside(&line, h.at)).count();
        // Holes on the edge, where a board breaks out of its panel, are not inside.
        if inside * 100 < holes.len() * NEARLY {
            continue;
        }
        let area = area2(&line);
        let corners = box_of(line.iter().copied())?;
        if (corners[2] - corners[0]).max(corners[3] - corners[1]) <= MOST_SIDE {
            let edge = Edge {
                line,
                corners,
                width,
                is_double: false,
            };
            found.push((area, edge));
        }
    }
    // A frame around a drawing is much larger. Of several lines along the edge the inner ones
    // are for something else, such as copper that has to stay away.
    let least = found.iter().map(|(area, _)| *area).min()?;
    let near = found
        .into_iter()
        .filter(|(area, _)| *area <= least + least / 10);
    let mut near: Vec<(i128, Edge)> = near.collect();
    near.sort_by_key(|(area, edge)| (std::cmp::Reverse(*area), edge.width));
    let inner = near.last().map(|(area, _)| *area)?;
    let (outer, mut edge) = near.into_iter().next()?;
    let apart = (outer - inner) as f64 / 2.0 / length(&edge.line);
    edge.is_double = apart > (edge.width + 250 * UM) as f64;
    Some(edge)
}

/// Half the width that a line is drawn with. More than a millimetre is a filled shape.
fn line_width(shape: &Shape) -> i64 {
    let area = shape.iter().map(|c| area2(c)).sum::<i128>().unsigned_abs() as f64;
    let around: f64 = shape.iter().map(|c| length(c)).sum();
    (area / around.max(1.0)) as i64
}

/// The same, but none for a filled shape, whose side is the edge itself.
fn half_width(shape: &Shape) -> i64 {
    Some(line_width(shape))
        .filter(|w| *w <= MM / 2)
        .unwrap_or(0)
}

/// Whether a box is inside a closed line, outside it, or on it.
enum Side {
    In,
    Out,
    On,
}

fn side_of(line: &[Pt], b: Box4) -> Side {
    let next = line.iter().cycle().skip(1);
    let touches = line.iter().zip(next).any(|(p, q)| {
        let own = [p.x.min(q.x), p.y.min(q.y), p.x.max(q.x), p.y.max(q.y)];
        if !meet(own, b) {
            return false;
        }
        // The corners are on both sides of the line through the two points.
        let side = |x: i64, y: i64| {
            (i128::from(q.x - p.x) * i128::from(y - p.y)
                - i128::from(q.y - p.y) * i128::from(x - p.x))
            .signum()
        };
        let corners = [
            side(b[0], b[1]),
            side(b[2], b[1]),
            side(b[2], b[3]),
            side(b[0], b[3]),
        ];
        !(corners.iter().all(|s| *s > 0) || corners.iter().all(|s| *s < 0))
    });
    match (touches, is_inside(line, Pt::new(b[0], b[1]))) {
        (true, _) => Side::On,
        (false, true) => Side::In,
        (false, false) => Side::Out,
    }
}

/// What is inside the edge at a place, moved to where the single board is.
fn cut(set: &PolygonSet, place: &Place, edge: &Edge, is_drill: bool) -> PolygonSet {
    let near = place.box_on_panel(edge.corners);
    let mut shapes: Vec<Shape> = Vec::new();
    let mut crossing: Vec<Contour> = Vec::new();
    for shape in &set.shapes {
        let Some(own) = shape.first().and_then(|c| box_of(c.iter().copied())) else {
            continue;
        };
        if !meet(own, near) {
            continue;
        }
        let moved: Shape = shape
            .iter()
            .map(|c| c.iter().map(|p| place.back(*p)).collect())
            .collect();
        let Some(own) = box_of(moved[0].iter().copied()) else {
            continue;
        };
        if is_drill {
            // A hole is there or it is not. Half of one is a difference that nobody made. A
            // routed line around the board has its middle on the board, so for all but round
            // holes the larger part decides.
            let middle = Pt::new((own[0] + own[2]) / 2, (own[1] + own[3]) / 2);
            let is_in = match round(&moved) {
                Some(_) => is_inside(&edge.line, middle),
                None => share_inside(&moved, edge) >= 0.5,
            };
            if is_in {
                shapes.push(moved);
            }
            continue;
        }
        match side_of(&edge.line, own) {
            Side::In => shapes.push(moved),
            Side::Out => {}
            Side::On => crossing.extend(moved),
        }
    }
    if !crossing.is_empty() {
        let edge = std::slice::from_ref(&edge.line);
        shapes.extend(boolean::intersect(&crossing, edge).shapes);
    }
    PolygonSet::new(shapes)
}

/// Whether a difference is nowhere wider than `width`, as from rounding a board that was
/// moved. Its area does not matter: a missing pad is small too.
pub(crate) fn is_rim(shape: &Shape, width: i64) -> bool {
    let Some(b) = shape.first().and_then(|c| box_of(c.iter().copied())) else {
        return true;
    };
    if (b[2] - b[0]).min(b[3] - b[1]) <= width {
        return true;
    }
    // A circle as wide as the area over the outline fits into any shape.
    let area = shape.iter().map(|c| area2(c)).sum::<i128>().unsigned_abs() as f64 / 2.0;
    let around: f64 = shape.iter().map(|c| length(c)).sum();
    if area / around > width as f64 / 2.0 {
        return false;
    }
    // What is left where the shape and itself moved both ways cover each other.
    let half = width / 2;
    let mut left = shape.clone();
    for (x, y) in [(half, 0), (-half, 0), (0, half), (0, -half)] {
        let moved: Vec<Contour> = shape
            .iter()
            .map(|c| c.iter().map(|p| Pt::new(p.x + x, p.y + y)).collect())
            .collect();
        left = boolean::flatten(&boolean::intersect(&left, &moved));
        if left.is_empty() {
            return true;
        }
    }
    false
}

/// The layers that are compared, and the names of those that are not.
fn compared(board: &Board) -> (Vec<&Layer>, Vec<String>) {
    let is_left = |l: &&Layer| {
        matches!(
            l.kind,
            LayerKind::Outline | LayerKind::Documentation | LayerKind::Placement | LayerKind::Other
        )
    };
    let (left, own): (Vec<&Layer>, Vec<&Layer>) = board.layers.iter().partition(is_left);
    (own, left.iter().map(|l| l.label.clone()).collect())
}

/// Puts all drill files together, for when the two sides split them differently.
fn joined(layers: Vec<Layer>) -> Vec<Layer> {
    let (drills, mut out): (Vec<Layer>, Vec<Layer>) = layers.into_iter().partition(is_drill);
    let Some(first) = drills.first() else {
        return out;
    };
    let labels: Vec<&str> = drills.iter().map(|l| l.label.as_str()).collect();
    let shapes = drills
        .iter()
        .flat_map(|l| l.geometry.shapes.iter().cloned());
    out.push(Layer {
        kind: LayerKind::Drill(DrillKind::Unspecified),
        label: labels.join(" + "),
        geometry: Arc::new(PolygonSet::new(shapes.collect())),
        ..first.clone()
    });
    out
}

/// Whether the drill files of two sides can be compared one with one: as many for each kind,
/// and by the same names if there are several.
fn is_split_alike(a: &[&Layer], b: &[&Layer]) -> bool {
    let files = |layers: &[&Layer]| {
        let mut by_kind: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for layer in layers.iter().filter(|l| is_drill(l)) {
            by_kind
                .entry(layer.kind.kind_str())
                .or_default()
                .push(layer.label.clone());
        }
        by_kind.values_mut().for_each(|names| names.sort_unstable());
        by_kind
    };
    let (a, b) = (files(a), files(b));
    a.len() == b.len()
        && a.iter().zip(&b).all(|((kind, own), (other_kind, other))| {
            kind == other_kind && (own == other || (own.len() == 1 && other.len() == 1))
        })
}

/// How far nine of ten holes are from their place at most.
fn scatter_of(pattern: &[Hole], panel: &Board, places: &[Place]) -> i64 {
    let field = Field::new(&holes_of(panel));
    let off = |place: &Place, h: &Hole| {
        let at = place.on_panel(h.at);
        let there = field.near(at, h.size, HOLE_TOLERANCE)?;
        Some((there.at.x - at.x).abs().max((there.at.y - at.y).abs()))
    };
    let few = places.iter().take(4);
    let mut all: Vec<i64> = few
        .flat_map(|p| pattern.iter().filter_map(move |h| off(p, h)))
        .collect();
    all.sort_unstable();
    all.get(all.len() * 9 / 10).copied().unwrap_or(0)
}

/// Gives the holes of `board` that are at their place in `like` the very shape that they have
/// there. Drill files are often written on a coarser grid than the rest.
fn settle_holes(board: &mut Board, like: &Board) {
    let mut cells: HashMap<(i64, i64), Vec<(Hole, &Shape)>> = HashMap::new();
    let cell = |v: i64| v.div_euclid(Field::CELL);
    for shape in like
        .layers
        .iter()
        .filter(|l| is_drill(l))
        .flat_map(|l| &l.geometry.shapes)
    {
        if let Some(hole) = round(shape) {
            let at = (cell(hole.at.x), cell(hole.at.y));
            cells.entry(at).or_default().push((hole, shape));
        }
    }
    let there = |own: Hole| -> Option<&Shape> {
        let most = HOLE_TOLERANCE;
        for x in cell(own.at.x - most)..=cell(own.at.x + most) {
            for y in cell(own.at.y - most)..=cell(own.at.y + most) {
                for (hole, shape) in cells.get(&(x, y)).into_iter().flatten() {
                    let off = (hole.at.x - own.at.x)
                        .abs()
                        .max((hole.at.y - own.at.y).abs());
                    if off <= most && (hole.size - own.size).abs() <= most {
                        return Some(shape);
                    }
                }
            }
        }
        None
    };
    for layer in board.layers.iter_mut().filter(|l| is_drill(l)) {
        let settle = |shape: &Shape| {
            let same = round(shape).and_then(there);
            same.unwrap_or(shape).clone()
        };
        let shapes = layer.geometry.shapes.iter().map(settle).collect();
        layer.geometry = Arc::new(PolygonSet::new(shapes));
    }
}

/// The board at a place, or the single one, inside the edge.
fn cut_board(layers: &[&Layer], place: &Place, edge: &Edge, all_drills: bool) -> Board {
    let own = layers.iter().map(|l| Layer {
        kind: l.kind,
        label: l.label.clone(),
        geometry: Arc::new(cut(&l.geometry, place, edge, is_drill(l))),
        negative: l.negative,
        // Their places are those on the panel.
        x2_objects: None,
        drill_tools: None,
    });
    let own = own.collect();
    Board {
        layers: if all_drills { joined(own) } else { own },
    }
}

/// The difference of two sets without rims.
fn real_area(a: &PolygonSet, b: &PolygonSet, rim: i64) -> f64 {
    let d = diff_layer(a, b);
    let shapes = d.added.shapes.iter().chain(&d.removed.shapes);
    let real = shapes.filter(|s| !is_rim(s, rim)).cloned().collect();
    PolygonSet::new(real).area_mm2()
}

/// Whether two boards that were cut out have the same on every layer.
fn is_same(a: &Board, b: &Board, rim: i64) -> bool {
    let mut b = b.clone();
    settle_holes(&mut b, a);
    a.layers.iter().all(|own| {
        let other = b.layers.iter().find(|l| l.label == own.label);
        other.is_some_and(|l| real_area(&own.geometry, &l.geometry, rim) == 0.0)
    })
}

/// The whole boards on a panel.
struct Found {
    places: Vec<Place>,
    /// Places with 80 to 95 % of the holes, where no whole board is.
    differ: usize,
    holes: usize,
    /// The holes at the best place that is none of these.
    next: Option<usize>,
}

fn find(
    pattern: &[Hole],
    edge: &Edge,
    panel: &Board,
    is_named: bool,
) -> std::result::Result<Found, String> {
    let total = pattern.len();
    let sizes: HashSet<i64> = pattern.iter().map(|h| size_key(h.size)).collect();
    if total < LEAST_HOLES || sizes.len() < 2 {
        return Err(format!(
            "the single board has {total} round holes of {} sizes, and etchy needs at least \
             {LEAST_HOLES} of 2 sizes to find it on a panel",
            sizes.len()
        ));
    }
    let all = places_of(pattern, &holes_of(panel))?;
    let share = |found: usize| found * 100 / total;
    let (whole, rest): (Vec<Place>, Vec<Place>) =
        all.iter().partition(|p| p.found * 100 >= total * WHOLE);
    if whole.is_empty() {
        return Err(match rest.first() {
            Some(best) => format!(
                "the single board is not on the panel: the best place has {} % of its {total} \
                 holes, and {WHOLE} % are needed",
                share(best.found)
            ),
            None => format!(
                "the single board is not on the panel: no place has {NEARLY} % of its {total} \
                 holes"
            ),
        });
    }
    // Boards beside each other can share a line, so a little less than each counts.
    let small = (edge.corners[2] - edge.corners[0]).min(edge.corners[3] - edge.corners[1]) / 20;
    let own = |p: &Place| p.box_on_panel(grown(edge.corners, -small));
    for (n, place) in whole.iter().enumerate() {
        let others = whole.iter().skip(n + 1).chain(&rest);
        let mut near = others.filter(|o| meet(own(o), own(place)));
        let is_close = |o: &Place| {
            let lead = place.found.saturating_sub(o.found);
            o.found * 100 >= total * WHOLE || lead * 100 < total * LEAD
        };
        if let Some(other) = near.find(|o| is_close(o)) {
            return Err(format!(
                "the single board fits the panel in two ways that are too much alike: {} and {} \
                 of its {total} holes are there",
                place.found, other.found
            ));
        }
    }
    if whole.len() < 2 && !is_named {
        return Err(
            "the board is there only once, and nothing says that this is a panel. etchy does not \
             move single boards"
                .into(),
        );
    }
    let is_free = |p: &&Place| !whole.iter().any(|w| meet(own(w), own(p)));
    let mut differ: Vec<Place> = Vec::new();
    for place in rest.iter().filter(is_free) {
        if !differ.iter().any(|d| meet(own(d), own(place))) {
            differ.push(*place);
        }
    }
    let next = rest.iter().find(|p| !differ.contains(p)).map(|p| p.found);
    Ok(Found {
        places: whole,
        differ: differ.len(),
        holes: total,
        next,
    })
}

/// Row and column of each place, counted from the lower left.
fn grid(places: &[Place], corners: Box4) -> Vec<(usize, usize)> {
    let boxes: Vec<Box4> = places.iter().map(|p| p.box_on_panel(corners)).collect();
    let lines = |axis: usize| {
        let mut all: Vec<i64> = boxes.iter().map(|b| b[axis]).collect();
        all.sort_unstable();
        all.dedup_by(|b, a| *b - *a < MM);
        all
    };
    let (xs, ys) = (lines(0), lines(1));
    let at = |all: &[i64], v: i64| all.iter().filter(|l| **l <= v).count();
    boxes
        .iter()
        .map(|b| (at(&ys, b[1]), at(&xs, b[0])))
        .collect()
}

/// A side of a line from one point to the next, with half the width of the line.
type LineSide = (Pt, Pt, i64);

/// The sides of outlines, to ask how near a point is to them.
struct Lines {
    /// The sides by cell, each with half the width of its line. A filled shape has none.
    cells: HashMap<(i64, i64), Vec<LineSide>>,
}

impl Lines {
    const CELL: i64 = MM;

    fn new(sets: &[PolygonSet], inside: Box4) -> Self {
        let mut cells: HashMap<(i64, i64), Vec<LineSide>> = HashMap::new();
        for shape in sets.iter().flat_map(|s| &s.shapes) {
            let half = half_width(shape);
            for c in shape {
                let next = c.iter().cycle().skip(1);
                for (a, b) in c.iter().zip(next) {
                    let own = [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)];
                    if !meet(own, inside) {
                        continue;
                    }
                    let clipped = [
                        own[0].max(inside[0]),
                        own[1].max(inside[1]),
                        own[2].min(inside[2]),
                        own[3].min(inside[3]),
                    ];
                    // Only the cells that the side goes through, a row of them at a time.
                    let cell = |v: i64| v.div_euclid(Self::CELL);
                    for y in cell(clipped[1])..=cell(clipped[3]) {
                        let (low, high) = (y * Self::CELL, (y + 1) * Self::CELL);
                        let x_at = |y: i64| match a.y == b.y {
                            true => None,
                            false => {
                                let t = (y - a.y) as f64 / (b.y - a.y) as f64;
                                Some(a.x + ((b.x - a.x) as f64 * t.clamp(0.0, 1.0)) as i64)
                            }
                        };
                        let (from, to) = match (x_at(low), x_at(high)) {
                            (Some(p), Some(q)) => (p.min(q), p.max(q)),
                            _ => (own[0], own[2]),
                        };
                        let from = cell(from.max(clipped[0]).min(clipped[2]) - 1);
                        let to = cell(to.min(clipped[2]).max(clipped[0]) + 1);
                        for x in from..=to {
                            cells.entry((x, y)).or_default().push((*a, *b, half));
                        }
                    }
                }
            }
        }
        Self { cells }
    }

    /// Whether there is a side of a line within `most`. `half` is half the width of the line
    /// that `p` is a side of: the sides of a wider line are further out, and not elsewhere.
    fn is_near(&self, p: Pt, half: i64, most: i64) -> bool {
        let cell = |v: i64| v.div_euclid(Self::CELL);
        let reach = most + MM / 2;
        (cell(p.x - reach)..=cell(p.x + reach)).any(|x| {
            (cell(p.y - reach)..=cell(p.y + reach)).any(|y| {
                let mut sides = self.cells.get(&(x, y)).into_iter().flatten();
                sides.any(|(a, b, own)| distance(p, *a, *b) <= (most + (own - half).abs()) as f64)
            })
        })
    }

    /// Whether the middle of a line is at `p`, or the side of a filled shape. `way` goes across
    /// the line and is one long.
    fn is_middle(&self, p: Pt, way: (f64, f64), most: f64) -> bool {
        let cell = |v: i64| v.div_euclid(Self::CELL);
        let mut sides: Vec<(Pt, Pt)> = Vec::new();
        for x in cell(p.x - MM)..=cell(p.x + MM) {
            for y in cell(p.y - MM)..=cell(p.y + MM) {
                let own = self.cells.get(&(x, y)).into_iter().flatten();
                sides.extend(own.map(|(a, b, _)| (*a, *b)));
            }
        }
        sides.sort_unstable_by_key(|(a, b)| (a.x, a.y, b.x, b.y));
        sides.dedup();
        // Where the way goes into the drawn shape and where it comes out.
        let mut ends: Vec<(f64, bool)> = Vec::new();
        for (a, b) in sides {
            let off = |q: Pt| ((q.x - p.x) as f64, (q.y - p.y) as f64);
            let ((ax, ay), (bx, by)) = (off(a), off(b));
            let past = |x: f64, y: f64| way.0 * y - way.1 * x;
            let (from, to) = (past(ax, ay), past(bx, by));
            if (from > 0.0) == (to > 0.0) {
                continue;
            }
            let t = from / (from - to);
            let at = (ax + (bx - ax) * t) * way.0 + (ay + (by - ay) * t) * way.1;
            // What is drawn is to the left of its sides.
            ends.push((at, to > from));
        }
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let is_wide = |from: f64, to: f64| to - from > MM as f64;
        let mut from = f64::NEG_INFINITY;
        for (at, is_out) in ends.into_iter().chain([(f64::INFINITY, true)]) {
            if !is_out {
                from = at;
                continue;
            }
            let is_here = match is_wide(from, at) {
                true => from.abs() <= most || at.abs() <= most,
                false => ((from + at) / 2.0).abs() <= most,
            };
            if is_here {
                return true;
            }
            from = f64::INFINITY;
        }
        false
    }
}

fn distance(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let (px, py) = ((p.x - a.x) as f64, (p.y - a.y) as f64);
    let along = ((px * dx + py * dy) / (dx * dx + dy * dy).max(1.0)).clamp(0.0, 1.0);
    (px - along * dx).hypot(py - along * dy)
}

/// A point on a line, with how much of the line it stands for and the way out of what the line
/// goes around, one long.
struct Step {
    at: Pt,
    long: f64,
    out: (f64, f64),
}

/// Points along a closed line inside a box, some 0.25 mm apart.
fn along(c: &[Pt], inside: Box4) -> impl Iterator<Item = Step> + '_ {
    let next = c.iter().cycle().skip(1);
    c.iter().zip(next).flat_map(move |(a, b)| {
        let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        // The part of the side that is in the box.
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for (start, by, least, most) in [
            (a.x, dx, inside[0], inside[2]),
            (a.y, dy, inside[1], inside[3]),
        ] {
            let (low, high) = ((least - start) as f64, (most - start) as f64);
            if by == 0.0 {
                if low > 0.0 || high < 0.0 {
                    to = -1.0;
                }
                continue;
            }
            from = from.max((low / by).min(high / by));
            to = to.min((low / by).max(high / by));
        }
        let whole = dx.hypot(dy);
        let long = (whole * (to - from)).max(0.0);
        let steps = (long / (0.25 * MM as f64)).ceil() as i64;
        (0..steps).map(move |n| {
            let t = from + (to - from) * (n as f64 + 0.5) / steps as f64;
            Step {
                at: Pt::new(a.x + (dx * t) as i64, a.y + (dy * t) as i64),
                long: long / steps as f64,
                out: (dy / whole, -dx / whole),
            }
        })
    })
}

fn outlines(board: &Board) -> impl Iterator<Item = &Layer> {
    board.layers.iter().filter(|l| l.kind == LayerKind::Outline)
}

/// Whether the outline that the panel has for the board is still that of the single one.
fn edge_note(single: &Board, panel: &Board, place: &Place, edge: &Edge) -> Option<String> {
    let around = grown(edge.corners, 2 * MM);
    let on_panel = place.box_on_panel(around);
    let near = |l: &Layer| {
        let shapes = l.geometry.shapes.iter().filter(|s| {
            let own = s.first().and_then(|c| box_of(c.iter().copied()));
            own.is_some_and(|b| meet(b, on_panel))
        });
        let back = |c: &Contour| -> Contour { c.iter().map(|p| place.back(*p)).collect() };
        PolygonSet::new(shapes.map(|s| s.iter().map(back).collect()).collect())
    };
    let new: Vec<PolygonSet> = outlines(panel).map(near).collect();
    let old: Vec<PolygonSet> = outlines(single).map(|l| (*l.geometry).clone()).collect();
    let most = 50 * UM;
    let half = edge.width / 2;
    let sum = |steps: &mut dyn Iterator<Item = Step>| steps.map(|s| s.long).sum::<f64>() / 1e6;
    let new_lines = Lines::new(&new, around);

    // The edge itself, by the middle of its line. One file on the panel has to have it there.
    let each: Vec<Lines> = new
        .iter()
        .map(|s| Lines::new(std::slice::from_ref(s), around))
        .collect();
    let is_gone = |s: &Step| {
        let off = |v: i64, by: f64| v + (by * half as f64) as i64;
        let middle = Pt::new(off(s.at.x, s.out.0), off(s.at.y, s.out.1));
        !each.iter().any(|l| l.is_middle(middle, s.out, most as f64))
    };
    let all = length(&edge.line) / 1e6;
    let gone = sum(&mut along(&edge.line, around).filter(is_gone));

    // Other lines on the board, such as cutouts, by both sides of each.
    let own_edge = Lines::new(&[PolygonSet::new(vec![vec![edge.line.clone()]])], around);
    let inner = |from: &[PolygonSet], other: &Lines| {
        let mut long = 0.0;
        for shape in from.iter().flat_map(|s| &s.shapes) {
            let own = half_width(shape);
            let is_new = |s: &Step| {
                !own_edge.is_near(s.at, own - half, most)
                    && !other.is_near(s.at, own, most)
                    && is_inside(&edge.line, s.at)
            };
            let steps = shape.iter().flat_map(|c| along(c, edge.corners));
            long += sum(&mut steps.filter(is_new));
        }
        // A line has two sides.
        long / 2.0
    };
    let come = inner(&new, &Lines::new(&old, around));
    let lost = inner(&old, &new_lines);

    let is_far = |s: &Step| !new_lines.is_near(s.at, half, MM);
    let far = sum(&mut along(&edge.line, around).filter(is_far));
    if far > all * 0.7 && come < all * 0.3 {
        return Some(
            "The panel has no outline for its boards, so a change of the board's edge can't be seen"
                .into(),
        );
    }
    let mm = |v: f64| match v < 10.0 {
        true => format!("{v:.1} mm"),
        false => format!("{v:.0} mm"),
    };
    let mut said = Vec::new();
    if gone > 5.0 {
        said.push(format!("{} of its edge are not on the panel", mm(gone)));
    }
    if come > 0.3 {
        said.push(format!("the panel has {} of outline inside it", mm(come)));
    }
    if lost > 0.3 {
        let lost = mm(lost);
        said.push(format!(
            "{lost} of outline inside it, such as a cutout, are gone"
        ));
    }
    let said = (!said.is_empty()).then(|| said.join(", and "))?;
    Some(format!(
        "The edge of the board may have changed: {said}. Differences there can be from the panel"
    ))
}

/// What is beside every board of a panel in the same way.
#[derive(Default)]
struct Beside {
    holes: Vec<Hole>,
    layers: Vec<(LayerKind, String, PolygonSet)>,
}

fn beside(panel: &Board, places: &[Place], edge: &Edge) -> Beside {
    if places.len() < 2 {
        return Beside::default();
    }
    // As far as the next board. What belongs to that one is not there for the boards at the end
    // of a row, and so it is not beside every board.
    let boxes: Vec<Box4> = places
        .iter()
        .map(|p| p.box_on_panel(edge.corners))
        .collect();
    // It can be small one way and wide the other, as between columns and rows.
    let reach_of = |axis: usize| {
        let mut least = MOST_REACH;
        for (n, a) in boxes.iter().enumerate() {
            for b in &boxes[n + 1..] {
                let other = 1 - axis;
                let is_level = a[other] < b[other + 2] && b[other] < a[other + 2];
                let gap = (b[axis] - a[axis + 2]).max(a[axis] - b[axis + 2]);
                if is_level {
                    least = least.min(gap.max(0));
                }
            }
        }
        least
    };
    let (mut x, mut y) = (reach_of(0), reach_of(1));
    if places[0].turn % 2 == 1 {
        std::mem::swap(&mut x, &mut y);
    }
    let c = edge.corners;
    let ring = [c[0] - x, c[1] - y, c[2] + x, c[3] + y];
    let is_out = |p: Pt| meet([p.x, p.y, p.x, p.y], ring) && !is_inside(&edge.line, p);

    let all = holes_of(panel);
    let field = Field::new(&all);
    let first = all.iter().map(|h| Hole {
        at: places[0].back(h.at),
        size: h.size,
    });
    let everywhere = |h: &Hole| {
        let there = |p: &Place| field.near(p.on_panel(h.at), h.size, 4 * HOLE_TOLERANCE);
        is_out(h.at) && places.iter().all(|p| there(p).is_some())
    };
    let holes = first.filter(everywhere).collect();

    // For the other layers those in the corners of the panel stand for the rest.
    let ends = |sign: (i64, i64)| {
        let far = |p: &&Place| sign.0 * p.by.x + sign.1 * p.by.y;
        places.iter().max_by_key(far)
    };
    let mut few: Vec<&Place> = [(1, 1), (-1, -1), (1, -1), (-1, 1)]
        .into_iter()
        .filter_map(ends)
        .collect();
    few.dedup();
    let window = Edge {
        line: rect(ring),
        corners: ring,
        width: 0,
        is_double: false,
    };
    let own_edge = std::slice::from_ref(&edge.line);
    let mut layers = Vec::new();
    for layer in &panel.layers {
        if matches!(
            layer.kind,
            LayerKind::Drill(_) | LayerKind::Placement | LayerKind::Documentation
        ) {
            continue;
        }
        let mut common: Option<PolygonSet> = None;
        for place in &few {
            let here = boolean::flatten(&cut(&layer.geometry, place, &window, false));
            let next = match &common {
                None => boolean::difference_grouped(&here, own_edge),
                Some(so_far) => boolean::intersect(&boolean::flatten(so_far), &here),
            };
            let is_empty = next.is_empty();
            common = Some(next);
            if is_empty {
                break;
            }
        }
        if let Some(common) = common.filter(|c| !c.is_empty()) {
            layers.push((layer.kind, layer.label.clone(), common));
        }
    }
    Beside { holes, layers }
}

/// What the new board, or its panel, has beside each board that the old one does not.
fn beside_note(new: &Beside, old: &Beside, edge: &Edge) -> Option<String> {
    let known = Field::new(&old.holes);
    let holes = new.holes.iter();
    let holes = holes.filter(|h| known.near(h.at, h.size, 4 * HOLE_TOLERANCE).is_none());
    let holes = holes.count();
    let c = edge.corners;
    let mut said = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for (kind, _, set) in &new.layers {
        let mut left = set.clone();
        for (_, _, known) in old.layers.iter().filter(|l| l.0 == *kind) {
            let own = boolean::flatten(&left);
            left = boolean::difference_grouped(&own, &boolean::flatten(known));
        }
        // The line of the edge itself is no more than its width past it.
        let slack = 200 * UM + 2 * edge.width;
        let far = |s: &Shape| {
            let b = s.first().and_then(|c| box_of(c.iter().copied()));
            b.is_some_and(|b| {
                let past = [c[0] - b[0], c[1] - b[1], b[2] - c[2], b[3] - c[3]];
                past.iter().any(|p| *p > slack)
            }) && !is_rim(s, 5 * UM)
        };
        let far: Vec<Shape> = left.shapes.iter().filter(|s| far(s)).cloned().collect();
        let far = PolygonSet::new(far);
        let Some(b) = far.bbox_nm().filter(|_| far.area_mm2() > 0.02) else {
            continue;
        };
        if *kind == LayerKind::Outline {
            let past = [
                (c[0] - b[0], "to the left"),
                (c[1] - b[1], "down"),
                (b[2] - c[2], "to the right"),
                (b[3] - c[3], "up"),
            ];
            let past = past.iter().filter(|(p, _)| *p > MM / 2);
            let past: Vec<String> = past
                .map(|(p, way)| format!("{:.0} mm {way}", *p as f64 / 1e6))
                .collect();
            if !past.is_empty() {
                said.push(format!("outline up to {}", past.join(" and ")));
            }
        } else if !names.contains(&kind.kind_str()) {
            names.push(kind.kind_str());
        }
    }
    if holes > 0 {
        said.push(format!(
            "{holes} {}",
            if holes == 1 { "hole" } else { "holes" }
        ));
    }
    // Outline and holes are of a board. Copper and the like can be the frame of the panel.
    let is_board = !said.is_empty();
    names.sort_unstable();
    said.extend(names.iter().map(|n| n.to_string()));
    let list = said.join(", ");
    match (is_board, said.is_empty()) {
        (_, true) => None,
        (true, _) => Some(format!(
            "The board may be larger than the single one, or has another board next to it: beside \
             each board on the panel there is {list}. That was not compared"
        )),
        (false, _) => Some(format!(
            "Beside each board the panel has {list}, most likely its own frame. That was not \
             compared"
        )),
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What the check says, with a warning, or why not to compare.
type Checked = std::result::Result<(String, Option<String>), String>;

/// Tries the cut on the panel of the single board's own release. An error is a reason not to
/// compare at all.
fn check_note(layers: &[&Layer], panel: &Board, place: &Place, edge: &Edge, rim: i64) -> Checked {
    let (own_layers, _) = compared(panel);
    let stay = Place {
        turn: 0,
        by: Pt::new(0, 0),
        found: 0,
    };
    let old = cut_board(layers, &stay, edge, true);
    let mut new = cut_board(&own_layers, place, edge, true);
    settle_holes(&mut new, &old);
    let mut left = Vec::new();
    for pair in crate::pair_layers(&old, &new) {
        let (own, other) = match pair {
            crate::LayerPairing::Both { old, new, .. } => (old, new),
            crate::LayerPairing::OnlyOld(own) => {
                left.push(format!("{} is not on that panel", own.label));
                continue;
            }
            crate::LayerPairing::OnlyNew(_) => continue,
        };
        let off = real_area(&own.geometry, &other.geometry, rim);
        if off == 0.0 {
            continue;
        }
        if is_drill(own) || off > own.geometry.area_mm2() / 100.0 {
            return Err(format!(
                "the panel in the release of the single board does not have the same board: {} \
                 differs by {off:.2} mm2",
                own.label
            ));
        }
        left.push(format!("{} by {off:.3} mm2", own.label));
    }
    let evidence =
        "Check: the same cut on the panel in the release of the single board gives back \
                    that board";
    Ok(match left.is_empty() {
        true => (evidence.to_string(), None),
        false => (
            format!("{evidence}, except for small differences"),
            Some(format!(
                "The single board and the panel of its own release differ a little: {}",
                left.join(", ")
            )),
        ),
    })
}

/// Compares a single board with the same board on a panel, or says why it can't.
///
/// # Errors
/// Only from the comparison itself, such as a positive layer against a negative one.
pub fn compare_on_panel(req: &Request<'_>) -> Result<std::result::Result<OnPanel, String>> {
    let all = holes_of(req.single);
    let Some(edge) = edge_of(req.single, &all) else {
        return Ok(Err(
            "the single board has no closed outline to cut along".into()
        ));
    };
    let pattern: Vec<Hole> = all
        .into_iter()
        .filter(|h| is_inside(&edge.line, h.at))
        .collect();
    let found = match find(&pattern, &edge, req.panel, req.is_named) {
        Ok(found) => found,
        Err(why) => return Ok(Err(why)),
    };
    // The place comes from the holes, and is no better than the grid that they are written on.
    let scatter = scatter_of(&pattern, req.panel, &found.places);
    let rim = (4 * req.grid_nm).max(2 * scatter).clamp(2 * UM, 5 * UM);
    let (single_layers, mut left) = compared(req.single);
    let (panel_layers, left_on_panel) = compared(req.panel);
    left.extend(left_on_panel);
    // Those that a reader has to know come first.
    let (mut first, mut warnings) = (Vec::new(), Vec::new());
    let mut evidence = Vec::new();

    // Every board on the panel, and which of them are the same.
    let boards: Vec<Board> = in_parallel(&found.places, |place| {
        cut_board(&panel_layers, place, &edge, false)
    });
    let all: Vec<usize> = (0..boards.len()).collect();
    let like = |first: usize| -> Vec<bool> {
        in_parallel(&all, |n| {
            *n == first || is_same(&boards[first], &boards[*n], rim)
        })
    };
    let is_most = |same: &[bool]| same.iter().filter(|s| **s).count() * 2 > same.len();
    let mut same = like(0);
    if !is_most(&same) {
        // If one kind is more than half, it is the one left when unlike boards cancel out.
        let (mut kept, mut votes) = (0, 0_usize);
        for n in 0..boards.len() {
            if votes == 0 {
                (kept, votes) = (n, 1);
            } else if is_same(&boards[kept], &boards[n], rim) {
                votes += 1;
            } else {
                votes -= 1;
            }
        }
        same = like(kept);
    }
    let (used, odd): (Vec<usize>, Vec<usize>) = all.iter().partition(|n| same[**n]);
    let cells = grid(&found.places, edge.corners);
    if used.len() * 2 <= boards.len() && boards.len() > 1 {
        return Ok(Err(format!(
            "the {} boards on the panel are not the same, and no kind is more than half of them",
            boards.len()
        )));
    }
    let same = used.len();
    let used = used.into_iter().min_by_key(|n| cells[*n]).unwrap_or(0);
    let place = found.places[used];

    let whole = found.holes;
    let fewest = found.places.iter().map(|p| p.found).min().unwrap_or(0);
    let share = match fewest == whole {
        true => format!("All {whole} holes"),
        false => format!("At least {fewest} of the {whole} holes"),
    };
    evidence.push(format!(
        "{share} of the single board are on the panel, {}. {}",
        match boards.len() {
            1 => "once".to_string(),
            n => format!("{n} times"),
        },
        match found.next {
            Some(next) => format!("The next best place has {next}"),
            None => format!("No other place has {NEARLY} % of them"),
        }
    ));
    let (row, column) = cells[used];
    evidence.push(match boards.len() {
        1 => "It is the only one of these boards on the panel".to_string(),
        _ => format!("The one in row {row} and column {column} from the lower left was compared"),
    });
    if boards.len() > 1 {
        if same == boards.len() {
            evidence.push(format!("The {same} boards on the panel are the same"));
        } else {
            let odd: Vec<String> = odd
                .iter()
                .map(|n| format!("row {} column {}", cells[*n].0, cells[*n].1))
                .collect();
            let more = odd.len().saturating_sub(6);
            let mut text = odd[..odd.len().min(6)].join(", ");
            if more > 0 {
                text += &format!(" and {more} more");
            }
            warnings.push(format!(
                "Only {same} of the {} boards on the panel are the same. These differ: {text}",
                boards.len()
            ));
        }
    }
    if found.differ > 0 {
        let few = count(found.differ, "place");
        warnings.push(format!(
            "The panel has {few} with only {NEARLY} to {WHOLE} % of the holes: boards that differ, \
             not compared"
        ));
    }
    // Boards of another kind, by their holes.
    let boxes: Vec<Box4> = (found.places.iter())
        .map(|p| p.box_on_panel(edge.corners))
        .collect();
    let on_one = |h: &Hole| {
        boxes
            .iter()
            .any(|b| meet([h.at.x, h.at.y, h.at.x, h.at.y], *b))
    };
    let others = holes_of(req.panel).iter().filter(|h| !on_one(h)).count();
    if others >= MOST_BESIDE {
        warnings.push(format!(
            "{others} holes of the panel are on none of these boards. They can be of its frame or of \
             other boards, which were not compared"
        ));
    }
    if edge.is_double {
        warnings.push(
            "The outline of the single board has several lines that are not at the same place. The \
             outermost was used as its edge"
                .into(),
        );
    }
    if place.turn > 0 {
        let degrees = u32::from(place.turn) * 90;
        evidence.push(format!("It is turned by {degrees} degrees on the panel"));
    }

    // On the first of these panels that has the board. Others can be for another board.
    let own_panel = req.check.iter().find_map(|panel| {
        let found = find(&pattern, &edge, panel, true).ok()?;
        Some((*panel, found))
    });
    match &own_panel {
        Some((panel, found)) => {
            match check_note(&single_layers, panel, &found.places[0], &edge, rim) {
                Ok((text, warning)) => {
                    evidence.push(text);
                    warnings.extend(warning);
                }
                Err(why) => return Ok(Err(why)),
            }
        }
        None if !req.check.is_empty() => warnings.push(
            "The single board is not on a panel of its own release, so the cut could not be tried \
             there"
                .into(),
        ),
        None => {}
    }

    // The two releases can split their drill files in different ways.
    let join = !is_split_alike(&single_layers, &panel_layers);
    if join {
        warnings.push(
            "The two releases split their drill files differently, so all holes are compared as one \
             layer and a change of plating or depth can't be seen"
                .into(),
        );
    }
    let stay = Place {
        turn: 0,
        by: Pt::new(0, 0),
        found: 0,
    };
    let single = cut_board(&single_layers, &stay, &edge, join);
    let mut on_panel = cut_board(&panel_layers, &place, &edge, join);
    settle_holes(&mut on_panel, &single);

    // Silkscreen and the like can go past the edge, and is cut off with it.
    let mut past = Vec::new();
    for layer in &single_layers {
        let own = cut(&layer.geometry, &stay, &edge, is_drill(layer));
        if real_area(&layer.geometry, &own, rim) > 0.0 {
            past.push(layer.label.clone());
        }
    }
    if !past.is_empty() {
        warnings.push(format!(
            "What the single board has past its edge was not compared, in {}",
            past.join(", ")
        ));
    }
    if edge.width > 100 * UM {
        warnings.push(format!(
            "The outline is drawn {:.2} mm wide, and what is under it was not compared",
            edge.width as f64 / 1e6
        ));
    }
    first.extend(edge_note(req.single, req.panel, &place, &edge));
    if boards.len() < 2 {
        first.push(
            "With one board on the panel etchy can't tell what beside it belongs to it, so a board \
             that has grown would not be seen"
                .into(),
        );
    } else {
        let new = beside(req.panel, &found.places, &edge);
        let mut old = match &own_panel {
            Some((panel, found)) => beside(panel, &found.places, &edge),
            None => Beside::default(),
        };
        // The single board can have something past its edge too, such as half holes.
        old.holes.extend(holes_of(req.single));
        for layer in &single_layers {
            let own = (layer.kind, layer.label.clone(), (*layer.geometry).clone());
            old.layers.push(own);
        }
        first.extend(beside_note(&new, &old, &edge));
    }
    if !left.is_empty() {
        left.sort_unstable();
        left.dedup();
        warnings.push(format!(
            "Not compared with a board on a panel: {}",
            left.join(", ")
        ));
    }

    let (old, new) = match req.single_is_old {
        true => (&single, &on_panel),
        false => (&on_panel, &single),
    };
    let (diff, rims) = crate::compare_without_rims(old, new, rim)?;
    if rims > 0 {
        evidence.push(format!(
            "{} no wider than {} um from moving the board {} left out",
            count(rims, "difference"),
            rim / UM,
            if rims == 1 { "was" } else { "were" }
        ));
    }
    first.append(&mut warnings);
    Ok(Ok(OnPanel {
        diff,
        boards: boards.len(),
        same,
        evidence,
        warnings: first,
    }))
}

fn in_parallel<T: Sync, R: Send>(list: &[T], work: impl Fn(&T) -> R + Send + Sync) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        list.par_iter().map(work).collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        list.iter().map(work).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom;
    use crate::report::LayerStatus;
    use proptest::prelude::*;

    const W: i64 = 40 * MM;
    const H: i64 = 20 * MM;

    fn set(contours: Vec<Contour>) -> PolygonSet {
        boolean::union(&contours, &[])
    }

    fn layer(kind: LayerKind, contours: Vec<Contour>) -> Layer {
        Layer {
            kind,
            label: format!("b.{}", kind.kind_str()),
            geometry: Arc::new(set(contours)),
            negative: false,
            x2_objects: None,
            drill_tools: None,
        }
    }

    fn dot(x: i64, y: i64, d: i64) -> Contour {
        geom::ngon(x as f64, y as f64, d as f64 / 2.0)
    }

    fn bar(a: (i64, i64), b: (i64, i64), w: i64) -> Contour {
        geom::stadium(
            a.0 as f64,
            a.1 as f64,
            b.0 as f64,
            b.1 as f64,
            w as f64 / 2.0,
        )
    }

    /// A closed line through these corners.
    fn line(corners: &[(i64, i64)]) -> Vec<Contour> {
        let next = corners.iter().cycle().skip(1);
        corners
            .iter()
            .zip(next)
            .map(|(a, b)| bar(*a, *b, 50 * UM))
            .collect()
    }

    const PLATED: LayerKind = LayerKind::Drill(DrillKind::Plated);
    const OTHER: LayerKind = LayerKind::Drill(DrillKind::NonPlated);

    /// Holes that repeat nowhere.
    fn holes(seed: u64, count: usize) -> Vec<(i64, i64, i64)> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = |most: i64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % most as u64) as i64
        };
        // One in each cell of a grid, so that none run into each other.
        let cells = (0..9).flat_map(|y| (0..19).map(move |x| (x, y)));
        let mut cells: Vec<(i64, i64)> = cells.collect();
        let mut out = Vec::new();
        for n in 0..count {
            let (x, y) = cells.swap_remove(next(cells.len() as i64) as usize);
            let size = if n % 5 == 0 { 900 * UM } else { 300 * UM };
            let at = |cell: i64, off: i64| (1 + 2 * cell) * MM + 100 * UM * off;
            out.push((at(x, next(9)), at(y, next(9)), size));
        }
        out
    }

    type Shapes = Vec<(LayerKind, Vec<Contour>)>;

    /// Pads around the holes and tracks between them on every layer, inside the outline.
    fn shapes(holes: &[(i64, i64, i64)], outline: &[(i64, i64)]) -> Shapes {
        let pads = |more: i64| -> Vec<Contour> {
            holes
                .iter()
                .map(|(x, y, d)| dot(*x, *y, d + more))
                .collect()
        };
        let tracks = holes
            .windows(2)
            .map(|w| bar((w[0].0, w[0].1), (w[1].0, w[1].1), 150 * UM));
        let mut top = pads(400 * UM);
        top.extend(tracks);
        let of = |big: bool| -> Vec<Contour> {
            let own = holes.iter().filter(|h| (h.2 > 500 * UM) == big);
            own.map(|(x, y, d)| dot(*x, *y, *d)).collect()
        };
        vec![
            (LayerKind::TopCopper, top),
            (LayerKind::BottomCopper, pads(400 * UM)),
            (LayerKind::TopMask, pads(500 * UM)),
            (LayerKind::TopPaste, pads(200 * UM)),
            (
                LayerKind::TopSilk,
                vec![bar((5 * MM, 19 * MM), (9 * MM, 19 * MM), 150 * UM)],
            ),
            (PLATED, of(false)),
            (OTHER, of(true)),
            (LayerKind::Outline, line(outline)),
        ]
    }

    fn corners(w: i64, h: i64) -> Vec<(i64, i64)> {
        vec![(0, 0), (w, 0), (w, h), (0, h)]
    }

    fn board(shapes: &Shapes) -> Board {
        let layers = shapes.iter().map(|(kind, c)| layer(*kind, c.clone()));
        Board {
            layers: layers.collect(),
        }
    }

    fn single(holes: &[(i64, i64, i64)]) -> Board {
        board(&shapes(holes, &corners(W, H)))
    }

    /// These boards at these places, with copper all around as in a real frame.
    fn panel(boards: &[(&Shapes, Place)]) -> Board {
        let mut all: BTreeMap<String, (LayerKind, Vec<Contour>)> = BTreeMap::new();
        let mut frame: Vec<Contour> = Vec::new();
        for (own, place) in boards {
            for (kind, contours) in own.iter() {
                let moved = contours
                    .iter()
                    .map(|c| c.iter().map(|p| place.on_panel(*p)).collect::<Contour>());
                let list = all.entry(kind.kind_str().into()).or_insert((*kind, vec![]));
                list.1.extend(moved);
            }
            let b = place.box_on_panel([0, 0, W, H]);
            frame.push(rect([b[0], b[1] - 2 * MM, b[2], b[1] - 100 * UM]));
        }
        let mut layers: Vec<Layer> = all.into_values().map(|(k, c)| layer(k, c)).collect();
        for l in layers.iter_mut().filter(|l| l.kind.is_copper()) {
            let own = boolean::flatten(&l.geometry);
            l.geometry = Arc::new(boolean::union(&own, &frame));
        }
        Board { layers }
    }

    fn at(x: i64, y: i64, turn: u8) -> Place {
        Place {
            turn,
            by: Pt::new(x, y),
            found: 0,
        }
    }

    fn places(columns: i64, rows: i64) -> Vec<Place> {
        let all = (0..rows).flat_map(|y| (0..columns).map(move |x| (x, y)));
        all.map(|(x, y)| at(7_123_457 + x * 46 * MM, 9_876_543 + y * 27 * MM, 0))
            .collect()
    }

    fn request<'a>(single: &'a Board, panel: &'a Board) -> Request<'a> {
        Request {
            single,
            panel,
            single_is_old: true,
            is_named: false,
            check: &[],
            grid_nm: 100,
        }
    }

    fn compare(single: &Board, panel: &Board) -> std::result::Result<OnPanel, String> {
        compare_on_panel(&request(single, panel)).unwrap()
    }

    fn changed(got: &OnPanel) -> Vec<&'static str> {
        let layers = got.diff.report.layers.iter();
        layers
            .filter(|l| l.status != LayerStatus::Unchanged)
            .map(|l| l.kind)
            .collect()
    }

    fn all_the_same(boards: &Shapes, places: &[Place]) -> Board {
        panel(&places.iter().map(|p| (boards, *p)).collect::<Vec<_>>())
    }

    #[test]
    fn a_board_comes_back_from_a_panel_without_a_difference() {
        let holes = holes(1, 60);
        let (own, one) = (shapes(&holes, &corners(W, H)), single(&holes));
        for (columns, rows) in [(2, 1), (3, 2)] {
            let got = compare(&one, &all_the_same(&own, &places(columns, rows))).unwrap();
            assert_eq!(changed(&got), Vec::<&str>::new());
            assert_eq!(
                (got.boards, got.same),
                ((columns * rows) as usize, (columns * rows) as usize)
            );
            assert!(
                got.evidence[0].starts_with("All 60 holes of the single board are on the panel")
            );
            // The copper of the frame, and the layers that a cut can't compare.
            assert_eq!(got.warnings.len(), 2, "{:?}", got.warnings);
            assert!(got.warnings[0].contains("most likely its own frame"));
            assert!(got.warnings[1].contains("b.outline"));
        }
        // The other way round is the same comparison.
        let on = all_the_same(&own, &places(2, 1));
        let req = Request {
            single_is_old: false,
            ..request(&one, &on)
        };
        assert!(changed(&compare_on_panel(&req).unwrap().unwrap()).is_empty());
    }

    #[test]
    fn every_turn_is_found() {
        let holes = holes(2, 60);
        let (own, one) = (shapes(&holes, &corners(W, H)), single(&holes));
        for turn in 0..4 {
            let two = [at(100 * MM, 100 * MM, turn), at(200 * MM, 100 * MM, turn)];
            let got = compare(&one, &all_the_same(&own, &two)).unwrap();
            assert_eq!(changed(&got), Vec::<&str>::new(), "turn {turn}");
        }
    }

    #[test]
    fn a_change_is_shown_on_its_layer_and_nowhere_else() {
        let holes = holes(3, 60);
        let one = single(&holes);
        for n in 0..7 {
            let mut own = shapes(&holes, &corners(W, H));
            let kind = own[n].0;
            // A pad of 0.1 mm, where nothing else is.
            own[n].1.push(dot(39_500 * UM, 500 * UM, 100 * UM));
            let got = compare(&one, &all_the_same(&own, &places(2, 2))).unwrap();
            assert_eq!(changed(&got), [kind.kind_str()]);
            assert_eq!(got.diff.report.totals.added_regions, 1);
        }
        // A hole that is gone, and one that has moved.
        let mut fewer = holes.clone();
        fewer.pop();
        fewer[0].0 += 50 * UM;
        let own = shapes(&fewer, &corners(W, H));
        let got = compare(&one, &all_the_same(&own, &places(2, 1))).unwrap();
        assert!(
            got.evidence[0].starts_with("At least 58 of the 60 holes"),
            "{:?}",
            got.evidence
        );
        assert!(changed(&got).contains(&"drill-pth"));
    }

    #[test]
    fn a_rim_goes_by_its_width_and_what_hangs_on_it_stays() {
        let strip = |w: i64| vec![rect([0, 0, 10 * MM, w])];
        assert!(is_rim(&strip(UM), 2 * UM) && is_rim(&strip(2 * UM), 2 * UM));
        assert!(!is_rim(&strip(4 * UM), 2 * UM));
        // Along a circle and at an angle, where no side is straight up.
        let ring = |w: i64| {
            let (a, b) = (dot(0, 0, 5 * MM), dot(0, 0, 5 * MM - 2 * w));
            boolean::difference(&[a], &[b]).shapes.remove(0)
        };
        assert!(is_rim(&ring(UM), 2 * UM));
        assert!(!is_rim(&ring(5 * UM), 2 * UM));
        // A long rim with a small pad on it.
        let pad = boolean::union(&strip(UM), &[dot(5 * MM, 0, 100 * UM)]);
        assert_eq!(pad.shapes.len(), 1);
        assert!(!is_rim(&pad.shapes[0], 2 * UM));
    }

    #[test]
    fn what_is_not_sure_is_refused() {
        let own = holes(4, 60);
        let why = |one: &Board, on: &Board| compare(one, on).unwrap_err();
        let shape = |holes: &[(i64, i64, i64)]| shapes(holes, &corners(W, H));

        // Too few holes, or all of one size.
        let few = &own[..19];
        assert!(
            why(&single(few), &all_the_same(&shape(few), &places(2, 1))).contains("19 round holes")
        );
        let one_size: Vec<_> = own.iter().map(|h| (h.0, h.1, 300 * UM)).collect();
        let on = all_the_same(&shape(&one_size), &places(2, 1));
        assert!(why(&single(&one_size), &on).contains("of 1 sizes"));

        // Another board, and one with a tenth of its holes gone.
        let other = all_the_same(&shape(&holes(5, 60)), &places(2, 1));
        assert!(why(&single(&own), &other).contains("is not on the panel: no place"));
        let gone = all_the_same(&shape(&own[..54]), &places(2, 1));
        assert!(why(&single(&own), &gone).contains("the best place has 90 % of its 60 holes"));

        // The same upside down, and rows of holes that fit one step further.
        let mut even = own[..30].to_vec();
        even.retain(|h| h.0 < W / 2 - MM);
        let twin: Vec<_> = even.iter().map(|h| (W - h.0, H - h.1, h.2)).collect();
        even.extend(twin);
        assert!(even.len() >= LEAST_HOLES);
        let on = all_the_same(&shape(&even), &places(2, 1));
        assert!(why(&single(&even), &on).contains("in two ways that are too much alike"));
        let mut rows: Vec<_> = (0..19)
            .flat_map(|x| (0..9).map(move |y| ((1 + 2 * x) * MM, (1 + 2 * y) * MM, 300 * UM)))
            .collect();
        rows[0].2 = 900 * UM;
        let on = all_the_same(&shape(&rows), &places(2, 1));
        assert!(compare(&single(&rows), &on).is_err());

        // Only once, and nothing says that it is a panel.
        let on = all_the_same(&shape(&own), &places(1, 1));
        assert!(why(&single(&own), &on).contains("etchy does not move single boards"));
        let one = single(&own);
        let req = Request {
            is_named: true,
            ..request(&one, &on)
        };
        let got = compare_on_panel(&req).unwrap().unwrap();
        assert!(got
            .warnings
            .iter()
            .any(|w| w.starts_with("With one board on the panel")));

        // No outline to cut along.
        let mut open = shape(&own);
        open[7].1.pop();
        assert!(why(&board(&open), &on).contains("no closed outline"));
    }

    #[test]
    fn a_board_that_is_not_like_the_others_is_not_the_one_compared() {
        let holes = holes(6, 60);
        let own = shapes(&holes, &corners(W, H));
        let mut odd = own.clone();
        odd[0].1.push(dot(39_500 * UM, 500 * UM, 100 * UM));
        let all = places(3, 1);
        let on = panel(&[(&odd, all[0]), (&own, all[1]), (&own, all[2])]);
        let got = compare(&single(&holes), &on).unwrap();
        assert_eq!((got.boards, got.same), (3, 2));
        assert!(changed(&got).is_empty());
        assert!(
            got.warnings
                .iter()
                .any(|w| w.contains("These differ: row 1 column 1")),
            "{:?}",
            got.warnings
        );
        // Two kinds, and no more of one than of the other.
        let on = panel(&[(&odd, all[0]), (&own, all[1])]);
        assert!(compare(&single(&holes), &on)
            .unwrap_err()
            .contains("are not the same"));
        // One with a tenth of its holes gone is another board, and is named.
        let less = shapes(&holes[..54], &corners(W, H));
        let on = panel(&[(&own, all[0]), (&own, all[1]), (&less, all[2])]);
        let got = compare(&single(&holes), &on).unwrap();
        assert_eq!(got.boards, 2);
        assert!(got
            .warnings
            .iter()
            .any(|w| w.starts_with("The panel has 1 place with only 80")));
    }

    #[test]
    fn a_board_that_grew_or_shrank_is_said() {
        let holes: Vec<_> = holes(7, 80).into_iter().filter(|h| h.0 < 30 * MM).collect();
        let one = single(&holes);
        let warned = |own: &Shapes| {
            let got = compare(&one, &all_the_same(own, &places(2, 2))).unwrap();
            got.warnings.join("\n")
        };
        let same = warned(&shapes(&holes, &corners(W, H)));
        assert!(!same.contains("edge") && !same.contains("larger"), "{same}");

        // 3 mm more at the top, with a hole and a track in it.
        let mut own = shapes(&holes, &corners(W, H + 3 * MM));
        own[0]
            .1
            .push(bar((9 * MM, H + MM), (20 * MM, H + MM), 200 * UM));
        own[5].1.push(dot(9 * MM, H + MM, 300 * UM));
        let text = warned(&own);
        assert!(
            text.contains("beside each board on the panel there is outline up to 3 mm up, 1 hole"),
            "{text}"
        );
        assert!(text.contains("top-copper"), "{text}");
        assert!(
            text.contains("40 mm of its edge are not on the panel"),
            "{text}"
        );

        // 5 mm less on the right, and a notch.
        let text = warned(&shapes(&holes, &corners(W - 5 * MM, H)));
        assert!(text.contains("mm of outline inside it"), "{text}");
        let notch = [
            (0, 0),
            (W, 0),
            (W, 8 * MM),
            (35 * MM, 8 * MM),
            (35 * MM, 12 * MM),
            (W, 12 * MM),
            (W, H),
            (0, H),
        ];
        let text = warned(&shapes(&holes, &notch));
        assert!(text.contains("mm of outline inside it"), "{text}");
        // A panel that has no outline for its boards says nothing about their edge.
        let mut bare = shapes(&holes, &corners(W, H));
        bare.pop();
        let text = warned(&bare);
        assert!(
            text.contains("The panel has no outline for its boards"),
            "{text}"
        );
    }

    #[test]
    fn the_cut_is_tried_on_the_panel_of_the_same_release() {
        let holes = holes(8, 60);
        let (own, one) = (shapes(&holes, &corners(W, H)), single(&holes));
        let on = all_the_same(&own, &places(2, 1));
        let tried = |check: &Board| {
            let req = Request {
                check: &[check],
                ..request(&one, &on)
            };
            compare_on_panel(&req).unwrap()
        };
        let got = tried(&on).unwrap();
        assert!(got
            .evidence
            .iter()
            .any(|e| e.ends_with("gives back that board")));
        // A little is said, and much or a hole is a reason to stop.
        let mut little = own.clone();
        little[0].1.push(dot(39_500 * UM, 500 * UM, 100 * UM));
        let got = tried(&all_the_same(&little, &places(2, 1))).unwrap();
        let little = "differ a little: b.top-copper by 0.008 mm2";
        assert!(
            got.warnings.iter().any(|w| w.contains(little)),
            "{:?}",
            got.warnings
        );
        let mut much = own.clone();
        much[0].1.push(rect([33 * MM, MM, 39 * MM, 19 * MM]));
        assert!(tried(&all_the_same(&much, &places(2, 1))).is_err());
        let mut drilled = own.clone();
        drilled[5].1.push(dot(39_500 * UM, 500 * UM, 300 * UM));
        assert!(tried(&all_the_same(&drilled, &places(2, 1))).is_err());
        // What that panel has beside its boards too is not the board's.
        let mut frame = own.clone();
        frame[0].1.push(rect([5 * MM, H + MM, 9 * MM, H + 2 * MM]));
        let on = all_the_same(&frame, &places(2, 1));
        let req = Request {
            check: &[&on],
            ..request(&one, &on)
        };
        let got = compare_on_panel(&req).unwrap().unwrap();
        let said = got.warnings.join("");
        assert!(
            !said.contains("frame") && !said.contains("larger"),
            "{said}"
        );
        let said = compare(&one, &on).unwrap().warnings.join("");
        assert!(said.contains("frame"), "{said}");
    }

    #[test]
    fn holes_are_one_layer_if_the_files_are_split_differently() {
        let holes = holes(9, 60);
        let mut own = shapes(&holes, &corners(W, H));
        let on = all_the_same(&own, &places(2, 1));
        let more = own.remove(6).1;
        own[5].0 = LayerKind::Drill(DrillKind::Unspecified);
        own[5].1.extend(more);
        let got = compare(&board(&own), &on).unwrap();
        assert!(changed(&got).is_empty());
        assert!(got
            .warnings
            .iter()
            .any(|w| w.contains("split their drill files differently")));
    }

    #[test]
    fn a_hole_is_cut_by_its_middle_and_silk_past_the_edge_is_said() {
        let holes = holes(10, 60);
        let mut own = shapes(&holes, &corners(W, H));
        // Half of this one is outside.
        own[6].1.push(dot(39_800 * UM, 500 * UM, 900 * UM));
        own[4]
            .1
            .push(bar((20 * MM, 19 * MM), (20 * MM, 21 * MM), 200 * UM));
        let got = compare(&board(&own), &all_the_same(&own, &places(2, 1))).unwrap();
        assert!(changed(&got).is_empty());
        let past = got
            .warnings
            .iter()
            .find(|w| w.contains("past its edge"))
            .unwrap();
        assert!(
            past.contains("b.top-silk") && !past.contains("drill"),
            "{past}"
        );
    }

    /// A closed line of this width through these corners.
    fn wide(corners: &[(i64, i64)], w: i64) -> Vec<Contour> {
        let next = corners.iter().cycle().skip(1);
        let sides = corners.iter().zip(next);
        sides.map(|(a, b)| bar(*a, *b, w)).collect()
    }

    fn notes(one: &Board, on: &Board) -> String {
        compare(one, on).unwrap().warnings.join("\n")
    }

    #[test]
    fn an_edge_that_moved_a_little_is_said_for_every_line_width() {
        let holes: Vec<_> = holes(11, 80)
            .into_iter()
            .filter(|h| h.0 < 36 * MM)
            .collect();
        let with = |by: i64, w: i64| {
            let mut own = shapes(&holes, &[]);
            let edge = corners(W + by, H);
            own[7].1 = match w {
                0 => vec![rect([0, 0, W + by, H])],
                w => wide(&edge, w),
            };
            own
        };
        for (old, new) in [
            (50, 50),
            (100, 100),
            (200, 200),
            (254, 254),
            (0, 0),
            (100, 254),
            (254, 50),
        ] {
            // The check of the edge alone, as a whole comparison for each takes a minute.
            let one = board(&with(0, old * UM));
            let edge = edge_of(&one, &holes_of(&one)).unwrap();
            let all = places(2, 1);
            let said = |by: i64| {
                let on = all_the_same(&with(by, new * UM), &all);
                edge_note(&one, &on, &all[0], &edge)
            };
            assert_eq!(said(0), None, "{old} {new}");
            for by in [-800, -400, -254, -200, -100, 100, 200, 254, 400] {
                let text = said(by * UM).unwrap_or_default();
                assert!(
                    text.contains("edge of the board may"),
                    "{old} {new} {by}: {text}"
                );
            }
        }
    }

    #[test]
    fn cutouts_that_come_and_go_are_said() {
        let holes: Vec<_> = holes(12, 90)
            .into_iter()
            .filter(|h| h.0 < 30 * MM)
            .collect();
        let plain = shapes(&holes, &corners(W, H));
        for (w, h) in [(5 * MM, 10 * MM), (200 * UM, 200 * UM)] {
            let (x, y) = (32 * MM, 5 * MM);
            let mut cut = plain.clone();
            cut[7]
                .1
                .extend(line(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)]));
            let came = notes(&board(&plain), &all_the_same(&cut, &places(2, 1)));
            assert!(came.contains("of outline inside it"), "{came}");
            let went = notes(&board(&cut), &all_the_same(&plain, &places(2, 1)));
            assert!(went.contains("such as a cutout, are gone"), "{went}");
            let same = notes(&board(&cut), &all_the_same(&cut, &places(2, 1)));
            assert!(!same.contains("edge of the board"), "{same}");
        }
        // Less on all sides is a change, and not a panel without an outline.
        let mut small = plain.clone();
        let (a, b, c) = (MM / 2, W - MM / 2, H - MM / 2);
        small[7].1 = line(&[(a, a), (b, a), (b, c), (a, c)]);
        let text = notes(&board(&plain), &all_the_same(&small, &places(2, 1)));
        assert!(
            text.contains("mm of its edge are not on the panel"),
            "{text}"
        );
        // A filled outline with a cutout is as good as a line.
        let mut filled = plain.clone();
        filled[7].1 = vec![rect([0, 0, W, H])];
        let mut one = board(&filled);
        let hole = [rect([32 * MM, 5 * MM, 36 * MM, 9 * MM])];
        let own = one.layers.last_mut().unwrap();
        own.geometry = Arc::new(boolean::difference(&[rect([0, 0, W, H])], &hole));
        assert!(compare(&one, &all_the_same(&plain, &places(2, 1))).is_ok());
    }

    #[test]
    fn the_outermost_line_is_the_edge() {
        let holes = holes(13, 60);
        let mut own = shapes(&holes, &corners(W, H));
        let (a, b, c) = (400 * UM, W - 400 * UM, H - 400 * UM);
        own[7]
            .1
            .extend(wide(&[(a, a), (b, a), (b, c), (a, c)], 30 * UM));
        let one = board(&own);
        own[0].1.push(rect([5 * MM, 100 * UM, 15 * MM, 300 * UM]));
        let got = compare(&one, &all_the_same(&own, &places(2, 1))).unwrap();
        assert_eq!(changed(&got), ["top-copper"]);
        assert!(got.warnings.iter().any(|w| w.contains("several lines")));
    }

    #[test]
    fn a_hole_that_changes_its_drill_file_is_shown() {
        let holes = holes(14, 60);
        let (deep, blind): (Vec<_>, Vec<_>) = holes.iter().partition(|h| h.0 < W / 2);
        let split = |deep: &[&(i64, i64, i64)], blind: &[&(i64, i64, i64)], names: [&str; 2]| {
            let mut own = board(&shapes(&holes, &corners(W, H)));
            own.layers.retain(|l| !is_drill(l));
            for (some, name) in [deep, blind].into_iter().zip(names) {
                let dots = some.iter().map(|(x, y, d)| dot(*x, *y, *d)).collect();
                let mut own_layer = layer(PLATED, dots);
                own_layer.label = name.into();
                own.layers.push(own_layer);
            }
            own
        };
        let on_two = |one: &Board| {
            let shapes = |l: &Layer, p: &Place| -> Vec<Shape> {
                let moved = |c: &Contour| c.iter().map(|q| p.on_panel(*q)).collect();
                let all = l.geometry.shapes.iter();
                all.map(|s| s.iter().map(moved).collect()).collect()
            };
            let mut on = one.clone();
            for l in &mut on.layers {
                let all = places(2, 1);
                let all = all.iter().flat_map(|p| shapes(l, p)).collect();
                l.geometry = Arc::new(PolygonSet::new(all));
            }
            on
        };
        let names = ["b-L1-L4.drl", "b-L1-L2.drl"];
        let one = split(&deep, &blind, names);
        assert!(changed(&compare(&one, &on_two(&one)).unwrap()).is_empty());
        let mut more = blind.clone();
        more.push(deep[0]);
        let on = on_two(&split(&deep[1..], &more, names));
        assert_eq!(
            changed(&compare(&one, &on).unwrap()),
            ["drill-pth", "drill-pth"]
        );
        // With other names it can't be told which is which, and that is said.
        let on = on_two(&split(&deep, &blind, ["c.1", "c.2"]));
        assert!(notes(&one, &on).contains("plating or depth"));
    }

    #[test]
    fn drills_on_a_coarser_grid_are_no_change() {
        let holes = holes(15, 60);
        let own = shapes(&holes, &corners(W, H));
        let coarse = |mut board: Board| {
            for l in board.layers.iter_mut().filter(|l| is_drill(l)) {
                let snap = |v: i64| (v + 1_270).div_euclid(2_540) * 2_540;
                let snapped = |s: &Shape| {
                    let own = round(s).unwrap();
                    vec![dot(snap(own.at.x), snap(own.at.y), own.size)]
                };
                l.geometry = Arc::new(PolygonSet::new(
                    l.geometry.shapes.iter().map(snapped).collect(),
                ));
            }
            board
        };
        let one = coarse(board(&own));
        let on = coarse(all_the_same(&own, &places(3, 2)));
        let req = Request {
            check: &[&on],
            ..request(&one, &on)
        };
        let got = compare_on_panel(&req).unwrap().unwrap();
        assert_eq!((got.same, changed(&got)), (6, vec![]));
    }

    #[test]
    fn a_small_lead_over_another_turn_is_refused() {
        let mut half: Vec<_> = holes(16, 90)
            .into_iter()
            .filter(|h| h.0 < W / 2 - MM)
            .collect();
        half.truncate(19);
        let twin: Vec<_> = half.iter().map(|h| (W - h.0, H - h.1, h.2)).collect();
        let mut old = half.clone();
        old.extend(twin);
        let mut new = old.clone();
        let odd = (W / 2 - 500 * UM, 3_300 * UM, 300 * UM);
        old.push(odd);
        new.push((W - odd.0, H - odd.1, odd.2));
        new[3].0 += 200 * UM;
        let on = all_the_same(&shapes(&new, &corners(W, H)), &places(2, 1));
        assert!(compare(&single(&old), &on).is_err());
    }

    #[test]
    fn a_routed_frame_is_not_on_the_board() {
        let holes = holes(17, 60);
        let mut own = shapes(&holes, &corners(W, H));
        let one = board(&own);
        let (a, b, c) = (-MM, W + MM, H + MM);
        for (from, to) in [
            ((a, a), (b, a)),
            ((b, a), (b, c)),
            ((b, c), (a, c)),
            ((a, c), (a, 5 * MM)),
        ] {
            own[6].1.push(bar(from, to, 1_500 * UM));
        }
        let got = compare(&one, &all_the_same(&own, &places(2, 1))).unwrap();
        assert_eq!(changed(&got), Vec::<&str>::new());
    }

    #[test]
    fn one_hole_that_moved_a_little_hides_no_board() {
        let holes = holes(18, 60);
        let one = single(&holes);
        // The holes that are looked for first are of the rarest size.
        for by in [12, 15, 18, 25] {
            let mut new = holes.clone();
            for h in new.iter_mut().filter(|h| h.2 > 500 * UM).take(1) {
                h.0 += by * UM;
            }
            let own = shapes(&new, &corners(W, H));
            for off in [0, 3_333, 7_777, 12_345, 17_171] {
                let all: Vec<Place> = (0..3)
                    .map(|n| at(off + n * 50 * MM + n * 6_001, off, 0))
                    .collect();
                let got = compare(&one, &all_the_same(&own, &all));
                assert_eq!(got.map(|g| g.boards), Ok(3), "{by} {off}");
            }
        }
    }

    #[test]
    fn the_check_uses_the_panel_that_has_the_board() {
        let (a, b) = (holes(19, 60), holes(20, 60));
        let own = shapes(&a, &corners(W, H));
        let (one, on) = (single(&a), all_the_same(&own, &places(2, 1)));
        let other = all_the_same(&shapes(&b, &corners(W, H)), &places(2, 1));
        let tried = |check: &[&Board]| {
            let req = Request {
                check,
                ..request(&one, &on)
            };
            compare_on_panel(&req).unwrap().unwrap()
        };
        assert!(tried(&[&other, &on])
            .evidence
            .iter()
            .any(|e| e.starts_with("Check: ")));
        let got = tried(&[&other]);
        assert!(got
            .warnings
            .iter()
            .any(|w| w.contains("not on a panel of its own release")));
        // Two files of one kind in another order.
        let with = |board: &Board, names: [&str; 2]| {
            let mut out = board.clone();
            for name in names {
                let y = if name == "a.silk1" { 5 } else { 12 };
                let all = places(2, 1);
                let dots = |p: &Place| rect(p.box_on_panel([MM, y * MM, 3 * MM, y * MM + MM]));
                let mut own = layer(LayerKind::BottomSilk, all.iter().map(dots).collect());
                if board.layers.last().unwrap().geometry.shapes.len() == 1 {
                    own = layer(
                        LayerKind::BottomSilk,
                        vec![rect([MM, y * MM, 3 * MM, y * MM + MM])],
                    );
                }
                own.label = name.into();
                out.layers.push(own);
            }
            out
        };
        let one = with(&one, ["a.silk1", "a.silk2"]);
        let on = with(&on, ["a.silk2", "a.silk1"]);
        let req = Request {
            check: &[&on],
            ..request(&one, &on)
        };
        assert!(changed(&compare_on_panel(&req).unwrap().unwrap()).is_empty());
    }

    #[test]
    fn what_is_said_beside_a_board_is_true() {
        // Half holes on the edge are on the single board as well.
        let holes_a: Vec<_> = holes(21, 90)
            .into_iter()
            .filter(|h| h.0 < 36 * MM)
            .collect();
        let mut own = shapes(&holes_a, &corners(W, H));
        for y in [3, 6, 9] {
            own[5].1.push(dot(W + 50 * UM, y * MM, 600 * UM));
            own[0].1.push(dot(W + 50 * UM, y * MM, 900 * UM));
        }
        let text = notes(&board(&own), &all_the_same(&own, &places(2, 2)));
        assert!(!text.contains("may be larger"), "{text}");
        // Boards of another kind are mentioned.
        let b = shapes(&holes(22, 60), &corners(W, H));
        let all = places(2, 2);
        let on = panel(&[(&own, all[0]), (&b, all[1]), (&own, all[2]), (&b, all[3])]);
        let text = notes(&board(&own), &on);
        assert!(
            text.contains("holes of the panel are on none of these boards"),
            "{text}"
        );
    }

    #[test]
    fn a_line_without_end_does_not_take_long() {
        let holes = holes(23, 60);
        let own = shapes(&holes, &corners(W, H));
        let mut on = all_the_same(&own, &places(2, 1));
        let edge = on
            .layers
            .iter_mut()
            .find(|l| l.kind == LayerKind::Outline)
            .unwrap();
        let mut all = (*edge.geometry).clone();
        let far = 90_000_000 * MM;
        for n in 0..200 {
            all.shapes
                .push(vec![rect([-far, n * MM, far, n * MM + 50 * UM])]);
        }
        edge.geometry = Arc::new(all);
        let start = std::time::Instant::now();
        let _ = compare(&single(&holes), &on);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn a_heap_of_holes_ends_soon() {
        // All in one cell, so that each look is at all of them.
        let hole = |n: i64| Hole {
            at: Pt::new(n * 7 % 199_000, n * 13 % 199_000),
            size: if n % 9 == 0 { 900 * UM } else { 300 * UM },
        };
        let heap: Vec<Hole> = (0..20_000).map(hole).collect();
        let start = std::time::Instant::now();
        assert!(places_of(&heap[..2_000], &heap).is_err());
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn any_board_comes_back_from_any_panel(
            seed in 1_u64..1_000_000,
            count in 25_usize..100,
            turn in 0_u8..4,
            x in -90_000_000_i64..90_000_000,
            y in -90_000_000_i64..90_000_000,
        ) {
            let holes = holes(seed, count);
            let own = shapes(&holes, &corners(W, H));
            let two = [at(x, y, turn), at(x + 70 * MM, y + 3 * MM, turn)];
            let got = compare(&single(&holes), &all_the_same(&own, &two)).unwrap();
            prop_assert!(changed(&got).is_empty(), "{:?}", changed(&got));
            prop_assert_eq!(got.same, 2);
        }
    }
}
