//! Draws the shapes and tracks of a board, layer by layer.
//!
//! The file has Y pointing down and etchy, like Gerber, has it pointing up, so every point is
//! turned over when it is read. What can't be drawn is counted in [`Drawn::not_drawn`] and is
//! never left out without a word. A record that is not known at all is an error.

use std::collections::BTreeMap;

use etchy_core::geo::{Contour, PolygonSet, Pt};
use etchy_core::geom;

use crate::{
    decode_tables, invalid, list_name, parse_f64, parse_mm_nm, value, Error, Layer, LimitKind,
    Node, ParsedBoard, Span, IGNORED_RULES,
};

/// KiCad keeps positions in 32 bits, so nothing on a board is further out.
const FURTHEST: i64 = i32::MAX as i64;
/// An arc can go further out than its ends, but not by this much on any board.
const FURTHEST_DRAWN: i64 = 4 * FURTHEST;
/// The radius in nm from which an arc is straight for all that matters. The numbers for its
/// middle would not be exact any more.
const LARGEST_RADIUS: f64 = 1e15;
/// How far a curve and the lines that stand for it may be apart, in nm.
const CURVE_ERROR: f64 = 1_000.0;
/// Points in all that a board may turn into.
const MOST_POINTS: usize = if cfg!(target_arch = "wasm32") {
    10_000_000
} else {
    40_000_000
};

/// The layers of a board with what could be drawn on them.
#[derive(Clone, Debug)]
pub struct Drawn {
    /// In the order of the file's layer table. Layers with nothing on them are there too.
    pub layers: Vec<DrawnLayer>,
    pub not_drawn: Vec<NotDrawn>,
}

#[derive(Clone, Debug)]
pub struct DrawnLayer {
    pub layer: Layer,
    pub geometry: PolygonSet,
}

/// Records of one sort that are not in the drawing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotDrawn {
    pub record: String,
    /// `None` if the record is on several layers or on none.
    pub layer: Option<String>,
    pub reason: String,
    pub count: usize,
}

/// Draws the lines, arcs, circles, rectangles, polygons and curves of the board and its
/// footprints, and the tracks.
///
/// # Errors
/// If a record or one of its fields is not known, or a value makes no sense.
pub fn draw(board: &ParsedBoard) -> Result<Drawn, Error> {
    draw_with_limit(board, MOST_POINTS)
}

pub(crate) fn draw_with_limit(board: &ParsedBoard, most_points: usize) -> Result<Drawn, Error> {
    let tables = decode_tables(board)?;
    let mut sheet = Sheet {
        on: tables
            .layers
            .iter()
            .map(|l| (l.internal_name.as_str(), Vec::new()))
            .collect(),
        not_drawn: BTreeMap::new(),
        points_left: most_points,
    };
    for node in board.root.as_list().unwrap_or_default().iter().skip(1) {
        let Some(name) = list_name(node) else {
            continue;
        };
        match name {
            "segment" | "arc" => sheet.track(node, name)?,
            "footprint" => sheet.footprint(node)?,
            _ if name.starts_with("gr_") => sheet.graphic(node, name, &Place::default())?,
            "via" | "zone" | "dimension" | "image" | "target" => sheet.skip(name, None, LATER),
            "version" | "generator" | "generator_version" | "general" | "layers" | "setup"
            | "net" | "net_class" | "group" => {}
            _ if IGNORED_RULES.iter().any(|(known, _)| *known == name) => {}
            _ => return Err(unknown("kicad_pcb", name, node.span)),
        }
    }
    let mut on = sheet.on;
    let layers = tables.layers.iter().map(|layer| DrawnLayer {
        layer: layer.clone(),
        geometry: etchy_core::merge(&on.remove(layer.internal_name.as_str()).unwrap_or_default()),
    });
    let layers = layers.collect();
    let not_drawn = sheet.not_drawn.into_iter();
    let not_drawn = not_drawn.map(|((record, layer, reason), count)| NotDrawn {
        record,
        layer,
        reason,
        count,
    });
    Ok(Drawn {
        layers,
        not_drawn: not_drawn.collect(),
    })
}

const LATER: &str = "etchy can't draw this yet";

fn unknown(path: &str, token: &str, span: Span) -> Error {
    Error::UnknownMaterialRecord {
        path: path.into(),
        token: token.into(),
        span,
    }
}

fn too_much(span: Span) -> Error {
    Error::LimitExceeded {
        limit: LimitKind::DrawnPoints,
        span,
    }
}

type P = (f64, f64);

/// Where a footprint is and how far it is turned. What is on the back is already mirrored in
/// the file.
#[derive(Default)]
struct Place {
    at: P,
    /// Sine and cosine of the turn, or `None` if it is not turned.
    turn: Option<P>,
}

impl Place {
    fn on_board(&self, (x, y): P) -> P {
        let (x, y) = match self.turn {
            Some((sin, cos)) => (x * cos - y * sin, x * sin + y * cos),
            None => (x, y),
        };
        ((x + self.at.0).round(), (y + self.at.1).round())
    }
}

/// How a shape is drawn: the width of its line, and whether it is filled.
struct Pen {
    width: f64,
    is_filled: bool,
}

struct Sheet<'a> {
    on: BTreeMap<&'a str, Vec<Contour>>,
    not_drawn: BTreeMap<(String, Option<String>, String), usize>,
    points_left: usize,
}

impl Sheet<'_> {
    fn skip(&mut self, record: &str, layer: Option<&str>, reason: &str) {
        let key = (record.into(), layer.map(str::to_owned), reason.into());
        *self.not_drawn.entry(key).or_insert(0) += 1;
    }

    fn track(&mut self, node: &Node, name: &str) -> Result<(), Error> {
        let known = [
            "start",
            "mid",
            "end",
            "width",
            "layer",
            "layers",
            "net",
            "uuid",
            "tstamp",
            "locked",
            "solder_mask_margin",
        ];
        let record = Record::new(node, name, &known)?;
        if record.get("layers")?.is_some() {
            self.skip(name, None, "a track that is on the mask too");
            return Ok(());
        }
        let width = record.length("width")?;
        let (from, to) = (record.point("start")?, record.point("end")?);
        let path = match name {
            "arc" => arc(from, record.point("mid")?, to, width / 2.0),
            _ => vec![from, to],
        };
        let layer = record.layer()?;
        self.line(layer, &path, width, node.span)
    }

    fn footprint(&mut self, node: &Node) -> Result<(), Error> {
        let items = node.as_list().unwrap_or_default();
        let mut at = items.iter().filter(|n| list_name(n) == Some("at"));
        let (Some(at), None) = (at.next(), at.next()) else {
            return Err(invalid("footprint", node.span));
        };
        let degrees = match at.as_list().and_then(|l| l.get(3)) {
            Some(turn) => parse_f64(turn)?,
            None => 0.0,
        };
        let place = Place {
            at: point(at, 1)?,
            turn: (degrees != 0.0).then(|| degrees.to_radians().sin_cos()),
        };
        // What is on these is for the footprint editor only.
        let private = items
            .iter()
            .filter(|n| list_name(n) == Some("private_layers"));
        let private = private.flat_map(|n| &n.as_list().unwrap_or_default()[1..]);
        let private: Vec<&str> = private.filter_map(Node::text).collect();
        for child in items {
            let own = child.as_list().unwrap_or_default();
            let layer = own.iter().find(|n| list_name(n) == Some("layer"));
            let layer = layer.and_then(|l| value(l, 1).ok()?.text());
            if layer.is_some_and(|l| private.contains(&l)) {
                let name = list_name(child).unwrap_or_default();
                self.skip(name, layer, "a layer for the footprint editor only");
                continue;
            }
            match list_name(child) {
                Some("private_layers") => {}
                Some(name @ ("fp_text" | "fp_text_box" | "property")) => {
                    // Fields that are only data have no layer to be drawn on.
                    if layer.is_some() {
                        self.skip(name, layer, LATER);
                    }
                }
                Some(name) if name.starts_with("fp_") => self.graphic(child, name, &place)?,
                Some(name @ ("pad" | "zone" | "image" | "dimension")) => {
                    self.skip(name, None, LATER);
                }
                Some(name) if FOOTPRINT_DATA.contains(&name) => {}
                Some(name) => return Err(unknown("kicad_pcb/footprint", name, child.span)),
                None => {}
            }
        }
        Ok(())
    }

    fn graphic(&mut self, node: &Node, name: &str, place: &Place) -> Result<(), Error> {
        let known: &[&str] = match &name[3..] {
            "line" => &["start", "end"],
            "arc" => &["start", "mid", "end"],
            "circle" => &["center", "end", "fill"],
            "rect" => &["start", "end", "fill"],
            "poly" => &["pts", "fill"],
            "curve" => &["pts"],
            "text" | "text_box" => {
                let own = node.as_list().unwrap_or_default();
                let layer = own.iter().find(|n| list_name(n) == Some("layer"));
                let layer = layer.map(|l| value(l, 1)).transpose()?;
                self.skip(name, layer.and_then(Node::text), LATER);
                return Ok(());
            }
            _ => return Err(unknown("kicad_pcb", name, node.span)),
        };
        let shared = [
            "stroke",
            "width",
            "layer",
            "layers",
            "net",
            "uuid",
            "tstamp",
            "locked",
            "solder_mask_margin",
        ];
        let record = Record::new(node, name, &[known, &shared].concat())?;
        if record.get("layers")?.is_some() {
            self.skip(name, None, "a shape that is on the mask too");
            return Ok(());
        }
        let layer = record.layer()?;
        let pen = match record.pen()? {
            Ok(pen) => pen,
            Err(reason) => {
                self.skip(name, Some(layer), reason);
                return Ok(());
            }
        };
        if pen.width == 0.0 && !pen.is_filled {
            self.skip(name, Some(layer), "a line without a width");
            return Ok(());
        }
        let on = |p: P| place.on_board(p);
        let named = |field: &str| record.point(field);
        let half = pen.width / 2.0;
        let (path, is_closed) = match &name[3..] {
            "line" => (vec![on(named("start")?), on(named("end")?)], false),
            "arc" => {
                let [a, b, c] = ["start", "mid", "end"].map(named);
                (arc(on(a?), on(b?), on(c?), half), false)
            }
            "circle" => {
                let (middle, edge) = (on(named("center")?), on(named("end")?));
                let radius = (edge.0 - middle.0).hypot(edge.1 - middle.1);
                if pen.is_filled {
                    let full = radius + half;
                    let edge = (middle.0 + full, middle.1);
                    let contour = circle(middle, edge, 0.0);
                    return self.area(layer, &contour, node.span);
                }
                (circle(middle, edge, half), false)
            }
            "rect" => {
                let (a, b) = (named("start")?, named("end")?);
                (vec![on(a), on((b.0, a.1)), on(b), on((a.0, b.1))], true)
            }
            "poly" => {
                let points = record.points(half, self.points_left)?;
                (points.into_iter().map(on).collect(), true)
            }
            _ => {
                let points: Vec<P> = record
                    .points(half, self.points_left)?
                    .into_iter()
                    .map(on)
                    .collect();
                let [a, b, c, d] = points[..] else {
                    return Err(invalid(name, node.span));
                };
                (curve([a, b, c, d]), false)
            }
        };
        if pen.is_filled && is_closed {
            self.area(layer, &path, node.span)?;
        }
        if pen.width == 0.0 {
            return Ok(());
        }
        let mut path = path;
        if is_closed {
            path.extend(path.first().copied());
        }
        self.line(layer, &path, pen.width, node.span)
    }

    fn spend(&mut self, points: usize, span: Span) -> Result<(), Error> {
        let left = self.points_left.checked_sub(points);
        self.points_left = left.ok_or_else(|| too_much(span))?;
        Ok(())
    }

    fn add(&mut self, layer: &str, contour: Contour, span: Span) -> Result<(), Error> {
        self.spend(contour.len(), span)?;
        let is_far = |p: &Pt| p.x.abs().max(p.y.abs()) > FURTHEST_DRAWN;
        if contour.iter().any(is_far) {
            return Err(Error::IntegerOverflow { span });
        }
        let on = (self.on.get_mut(layer)).ok_or_else(|| Error::InvalidRecord {
            record: format!("layer {layer:?} that is not in the layer table,"),
            span,
        })?;
        on.push(contour);
        Ok(())
    }

    /// A line with round ends through these points.
    fn line(&mut self, layer: &str, path: &[P], width: f64, span: Span) -> Result<(), Error> {
        for ends in path.windows(2) {
            let ((ax, ay), (bx, by)) = (ends[0], ends[1]);
            let piece = geom::stadium(ax, ay, bx, by, width / 2.0);
            self.add(layer, piece, span)?;
        }
        Ok(())
    }

    fn area(&mut self, layer: &str, points: &[P], span: Span) -> Result<(), Error> {
        // Filling takes work for each point, so they count before it too.
        self.spend(points.len(), span)?;
        let contour = points.iter().map(|p| Pt::new(p.0 as i64, p.1 as i64));
        for own in etchy_core::fill(&[contour.collect()]) {
            self.add(layer, own, span)?;
        }
        Ok(())
    }
}

/// What a footprint has that is not drawn: names, links and rules.
const FOOTPRINT_DATA: &[&str] = &[
    "layer",
    "at",
    "uuid",
    "tstamp",
    "tedit",
    "descr",
    "tags",
    "path",
    "sheetname",
    "sheetfile",
    "attr",
    "locked",
    "placed",
    "model",
    "embedded_fonts",
    "embedded_files",
    "net_tie_pad_groups",
    "group",
    "autoplace_cost90",
    "autoplace_cost180",
    "solder_mask_margin",
    "solder_paste_margin",
    "solder_paste_ratio",
    "solder_paste_margin_ratio",
    "clearance",
    "zone_connect",
    "thermal_width",
    "thermal_gap",
];

/// One record, whose fields are all known.
struct Record<'a> {
    node: &'a Node,
    name: &'a str,
}

impl<'a> Record<'a> {
    fn new(node: &'a Node, name: &'a str, known: &[&str]) -> Result<Self, Error> {
        for child in node.as_list().unwrap_or_default().iter().skip(1) {
            let field = list_name(child).or(child.text()).unwrap_or_default();
            let is_known = match child.as_list() {
                Some(_) => known.contains(&field),
                // KiCad 7 and older have words without brackets.
                None => field == "locked",
            };
            if !is_known {
                return Err(unknown(name, field, child.span));
            }
        }
        Ok(Self { node, name })
    }

    fn get(&self, field: &str) -> Result<Option<&'a Node>, Error> {
        crate::optional_node(self.node.as_list().unwrap_or_default(), field)
    }

    fn need(&self, field: &str) -> Result<&'a Node, Error> {
        self.get(field)?.ok_or_else(|| Error::MissingField {
            field: format!("{} of {}", field, self.name),
            span: self.node.span,
        })
    }

    fn layer(&self) -> Result<&'a str, Error> {
        let layer = self.need("layer")?;
        let name = value(layer, 1)?.text();
        name.ok_or_else(|| invalid("layer", layer.span))
    }

    fn point(&self, field: &str) -> Result<P, Error> {
        point(self.need(field)?, 1)
    }

    fn length(&self, field: &str) -> Result<f64, Error> {
        length(self.need(field)?)
    }

    /// The points of a polygon. A side of it can be an arc.
    fn points(&self, half: f64, most: usize) -> Result<Vec<P>, Error> {
        let mut out = Vec::new();
        let pts = self.need("pts")?;
        for node in pts.as_list().unwrap_or_default().iter().skip(1) {
            match list_name(node) {
                Some("xy") => out.push(point(node, 1)?),
                Some("arc") => {
                    let side = Record::new(node, "arc", &["start", "mid", "end"])?;
                    let [a, b, c] = ["start", "mid", "end"].map(|f| side.point(f));
                    out.extend(arc(a?, b?, c?, half));
                }
                _ => return Err(unknown(self.name, "pts", node.span)),
            }
            if out.len() > most {
                return Err(too_much(node.span));
            }
        }
        match out.len() {
            0 | 1 => Err(invalid(self.name, pts.span)),
            _ => Ok(out),
        }
    }

    /// The pen, or why etchy can't draw with it.
    fn pen(&self) -> Result<Result<Pen, &'static str>, Error> {
        let width = match (self.get("stroke")?, self.get("width")?) {
            (Some(stroke), None) => {
                let stroke = Record::new(stroke, "stroke", &["width", "type", "color"])?;
                let style = stroke.get("type")?.map(|s| value(s, 1)).transpose()?;
                match style.and_then(Node::text) {
                    None | Some("solid" | "default") => {}
                    Some(_) => return Ok(Err("a dashed or dotted line")),
                }
                stroke.length("width")?
            }
            (None, Some(width)) => length(width)?,
            (None, None) => return Err(invalid(self.name, self.node.span)),
            (Some(_), Some(width)) => return Err(unknown(self.name, "width", width.span)),
        };
        let is_filled = match self.get("fill")? {
            None if self.name.ends_with("_poly") => {
                // Older files leave it out for a filled polygon, and newer ones for an empty one.
                return Ok(Err("a polygon that does not say if it is filled"));
            }
            None => false,
            Some(fill) => match value(fill, 1)?.text() {
                Some("none" | "no") => false,
                Some("solid" | "yes") => true,
                _ => return Ok(Err("a hatched area")),
            },
        };
        Ok(Ok(Pen { width, is_filled }))
    }
}

fn length(node: &Node) -> Result<f64, Error> {
    let nm = parse_mm_nm(value(node, 1)?)?;
    match (0..=FURTHEST).contains(&nm) {
        true => Ok(nm as f64),
        false => Err(invalid(list_name(node).unwrap_or("length"), node.span)),
    }
}

/// The point at `first` in a list, with Y pointing up.
fn point(node: &Node, first: usize) -> Result<P, Error> {
    let at = |n: usize| {
        let nm = parse_mm_nm(value(node, n)?)?;
        match (-FURTHEST..=FURTHEST).contains(&nm) {
            true => Ok(nm as f64),
            false => Err(Error::IntegerOverflow { span: node.span }),
        }
    };
    Ok((at(first)?, -at(first + 1)?))
}

/// Points along the arc through three points. `half` is half the width of its line.
fn arc(a: P, m: P, b: P, half: f64) -> Vec<P> {
    if a == b {
        // KiCad takes the middle for the other side of a circle.
        let middle = ((a.0 + m.0) / 2.0, (a.1 + m.1) / 2.0);
        return circle(middle, a, half);
    }
    // From the start, so that the numbers stay small.
    let (mx, my, bx, by) = (m.0 - a.0, m.1 - a.1, b.0 - a.0, b.1 - a.1);
    let cross = mx * by - my * bx;
    let (mm, bb) = (mx * mx + my * my, bx * bx + by * by);
    let (x, y) = (
        (mm * by - bb * my) / (2.0 * cross),
        (bb * mx - mm * bx) / (2.0 * cross),
    );
    // Straight, or as good as straight. With no radius at all this is not a number.
    let is_round = x.hypot(y) < LARGEST_RADIUS;
    if !is_round {
        return vec![a, m, b];
    }
    let centre = (a.0 + x, a.1 + y);
    let mut path = to_points(geom::stroke_arc_points(
        a.0,
        a.1,
        b.0,
        b.1,
        centre.0,
        centre.1,
        cross > 0.0,
        half,
    ));
    // The ends are where the next piece starts, whatever the rounding.
    if let [first, .., last] = &mut path[..] {
        (*first, *last) = (a, b);
    }
    path
}

fn circle(middle: P, edge: P, half: f64) -> Vec<P> {
    let ((mx, my), (ex, ey)) = (middle, edge);
    to_points(geom::stroke_arc_points(ex, ey, ex, ey, mx, my, true, half))
}

fn to_points(contour: Contour) -> Vec<P> {
    contour
        .into_iter()
        .map(|p| (p.x as f64, p.y as f64))
        .collect()
}

/// A cubic Bezier curve as lines that are nowhere further than [`CURVE_ERROR`] from it.
fn curve([a, b, c, d]: [P; 4]) -> Vec<P> {
    let bend = |a: P, b: P, c: P| (a.0 - 2.0 * b.0 + c.0).hypot(a.1 - 2.0 * b.1 + c.1);
    let bend = bend(a, b, c).max(bend(b, c, d));
    let steps = (0.75 * bend / CURVE_ERROR).sqrt().ceil().clamp(1.0, 4096.0) as u32;
    let at = |n: u32| {
        let t = f64::from(n) / f64::from(steps);
        let s = 1.0 - t;
        let of = |a: f64, b: f64, c: f64, d: f64| {
            let x = s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d;
            x.round()
        };
        (of(a.0, b.0, c.0, d.0), of(a.1, b.1, c.1, d.1))
    };
    (0..=steps).map(at).collect()
}
