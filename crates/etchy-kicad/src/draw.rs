//! Draws the shapes, tracks, pads, vias, filled zones and texts of a board, layer by layer.
//!
//! The file has Y pointing down and etchy, like Gerber, has it pointing up, so every point is
//! turned over when it is read. What can't be drawn is counted in [`Drawn::not_drawn`] and is
//! never left out without a word. A record that is not known at all is an error.

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;

use etchy_core::geo::{Contour, PolygonSet, Pt};
use etchy_core::geom;
use etchy_core::DrillTools;

use crate::board::is_drawing;
use crate::joints::{self, Joint, Shape};
use crate::text::{self, Style};
use crate::{
    decode_tables, invalid, list_name, parse_f64, parse_mm_nm, value, Error, Layer, LayerKind,
    LimitKind, Node, ParsedBoard, Span, IGNORED_RULES,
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
/// The widest strip of mask that KiCad may close, and the most that the sides of a pad move, in
/// nm. Far more than on any board, and little enough that only neighbours can touch.
const WIDEST_WEB: i64 = 2_000_000;
const FURTHEST_MOVE: f64 = 20_000_000.0;
/// Points of a single pad whose sides move.
const MOST_MOVED: usize = 50_000;
/// Bytes of one text with its values filled in.
const LONGEST_TEXT: usize = 100_000;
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
    pub holes: Vec<Holes>,
    /// Where each footprint is, and how far it is turned in degrees, with Y pointing up.
    pub parts: Vec<(Pt, f64)>,
    /// Where the outline of the board has a gap or an end that nothing goes on from.
    pub open_ends: Vec<Pt>,
    pub not_drawn: Vec<NotDrawn>,
}

#[derive(Clone, Debug)]
pub struct DrawnLayer {
    pub layer: Layer,
    pub geometry: PolygonSet,
}

/// The holes and slots that go through the same copper layers and are plated, or not.
#[derive(Clone, Debug)]
pub struct Holes {
    pub is_plated: bool,
    /// The first and the last copper layer, by their names in the file.
    pub from: String,
    pub to: String,
    pub geometry: PolygonSet,
    /// How many holes and slots there are of each size.
    pub sizes: DrillTools,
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
/// footprints, the tracks, pads and vias with their openings in the mask and paste, zones as they were filled when the board
/// was saved, and all holes.
///
/// # Errors
/// If a record or one of its fields is not known, or a value makes no sense.
pub fn draw(board: &ParsedBoard) -> Result<Drawn, Error> {
    draw_with(board, MOST_POINTS, true)
}

/// [`draw`] for a comparison: a layer that is not compared, such as `F.Fab`, only gets the first of
/// its shapes, which says that there is something on it. All of them can take most of the time.
///
/// # Errors
/// As [`draw`], but it does not matter how much is on such a layer.
pub fn draw_compared(board: &ParsedBoard) -> Result<Drawn, Error> {
    draw_with(board, MOST_POINTS, false)
}

pub(crate) fn draw_with(
    board: &ParsedBoard,
    most_points: usize,
    has_drawings: bool,
) -> Result<Drawn, Error> {
    let tables = decode_tables(board)?;
    let producer = tables.profile.producer_major;
    let setup = tables.setup.raw.as_list().unwrap_or_default();
    // Up to KiCad 8 and in the first versions after it, a margin of 0 means that it comes from the
    // next level.
    let zero_counts = producer > 8 && board.header.version.as_str() > "20240201";
    let mut sheet = Sheet {
        producer,
        zero_counts,
        board: Margins::of(setup, &BOARD_MARGINS, zero_counts)?,
        covers_vias: {
            let usual = !crate::load::opens_vias(&board.root, producer);
            covers(setup).map(|(a, b)| (a.unwrap_or(usual), b.unwrap_or(usual)))?
        },
        on: tables
            .layers
            .iter()
            .map(|l| (l.internal_name.as_str(), Vec::new()))
            .collect(),
        stack: stack(&tables.layers, board.root.span)?,
        holes: BTreeMap::new(),
        parts: Vec::new(),
        ends: Vec::new(),
        not_drawn: BTreeMap::new(),
        points_left: most_points,
        crossings_left: MOST_CROSSINGS,
        looks_left: MOST_LOOKS,
        joints: has_unused_layers(&board.root).then(Vec::new),
        later: Vec::new(),
        closes_gaps: (tables.setup.solder_mask_min_width_nm).is_some_and(|w| w > 0),
    };
    for node in board.root.as_list().unwrap_or_default().iter().skip(1) {
        let Some(name) = list_name(node) else {
            continue;
        };
        match name {
            "segment" | "arc" => sheet.track(node, name)?,
            "footprint" => sheet.footprint(node)?,
            _ if name.starts_with("gr_") => sheet.graphic(node, name, &Place::default())?,
            "via" => sheet.via(node)?,
            "zone" => sheet.zone(node)?,
            "dimension" | "image" | "target" => {
                let own = node.as_list().unwrap_or_default();
                let layer = own.iter().find(|n| list_name(n) == Some("layer"));
                let layer = layer.map(|l| value(l, 1)).transpose()?;
                sheet.skip(name, layer.and_then(Node::text), LATER);
            }
            "version" | "generator" | "generator_version" | "general" | "layers" | "setup"
            // Files that are attached, such as fonts and 3D models.
            | "net" | "net_class" | "group" | "embedded_files" => {}
            _ if IGNORED_RULES.iter().any(|(known, _)| *known == name) => {}
            _ => return Err(unknown("kicad_pcb", name, node.span)),
        }
    }
    sheet.add_used_copper()?;
    if !has_drawings {
        for layer in tables.layers.iter().filter(|l| is_drawing(&l.kind)) {
            if let Some(own) = sheet.on.get_mut(layer.internal_name.as_str()) {
                let has_area = |c: &Contour| !etchy_core::merge(std::slice::from_ref(c)).is_empty();
                let first = own.iter().position(has_area);
                *own = first.map(|n| own.swap_remove(n)).into_iter().collect();
            }
        }
    }
    let drills = sheet.holes.values().map(|(contours, _)| contours);
    for contours in sheet.on.values().chain(drills) {
        etchy_core::check_tangle(contours).map_err(|_| too_much(board.root.span))?;
    }
    // KiCad fills gaps in the mask that are narrower than this.
    if let Some(web) = tables.setup.solder_mask_min_width_nm.filter(|w| *w > 0) {
        let half = (web <= WIDEST_WEB).then_some(web / 2);
        let half = half.ok_or_else(|| invalid("solder_mask_min_width", tables.setup.raw.span))?;
        for name in ["F.Mask", "B.Mask"] {
            let Some(own) = sheet.on.get(name) else {
                continue;
            };
            let points: usize = own.iter().map(Vec::len).sum();
            // Each side turns into a strip and a piece of a circle, twice.
            sheet.spend(points.saturating_mul(16), tables.setup.raw.span)?;
            let grow = |own: &[Contour], by| {
                etchy_core::grow(own, by).map_err(|_| too_much(tables.setup.raw.span))
            };
            let closed = grow(&grow(&sheet.on[name], half)?, -half)?;
            if let Some(own) = sheet.on.get_mut(name) {
                own.extend(closed);
            }
        }
    }
    let mut on = sheet.on;
    let layers = tables.layers.iter().map(|layer| DrawnLayer {
        layer: layer.clone(),
        geometry: etchy_core::merge(&on.remove(layer.internal_name.as_str()).unwrap_or_default()),
    });
    let layers = layers.collect();
    let (first, last) = (0, sheet.stack.len() - 1);
    // A board has a drill file for its plated holes, also if it is empty.
    sheet.holes.entry((first, last, true)).or_default();
    let holes = sheet
        .holes
        .iter()
        .map(|((from, to, is_plated), (contours, sizes))| Holes {
            is_plated: *is_plated,
            from: sheet.stack[*from].to_owned(),
            to: sheet.stack[*to].to_owned(),
            geometry: etchy_core::merge(contours),
            sizes: sizes.clone(),
        });
    let holes = holes.collect();
    let not_drawn = sheet.not_drawn.into_iter();
    let not_drawn = not_drawn.map(|((record, layer, reason), count)| NotDrawn {
        record,
        layer,
        reason,
        count,
    });
    Ok(Drawn {
        layers,
        holes,
        parts: sheet.parts,
        open_ends: open_ends(&sheet.ends),
        not_drawn: not_drawn.collect(),
    })
}

const LATER: &str = "etchy can't draw this yet";
const LAYERED: &str = "it has another shape on each layer";
/// Why a zone is not drawn if KiCad never filled it.
pub const UNFILLED: &str = "it was saved without a fill on this layer";
const NO_COPPER: &str = "it is filled, but has no copper on this layer";
const UNUSED: &str = "it has copper only on the layers that use it";

/// A setting that is there without a value means yes.
fn is_yes(node: &Node) -> bool {
    match node.as_list().and_then(|l| l.get(1)) {
        Some(word) => word.text() == Some("yes"),
        None => true,
    }
}

/// What the fields of a footprint say, by their names in capitals.
fn fields_of(items: &[Node]) -> BTreeMap<String, &str> {
    let mut out = BTreeMap::new();
    for item in items {
        if matches!(list_name(item), Some("property" | "fp_text")) {
            let word = |n: usize| item.as_list().and_then(|l| l.get(n)?.text());
            if let (Some(name), Some(says)) = (word(1), word(2)) {
                if list_name(item) == Some("property") || matches!(name, "reference" | "value") {
                    out.entry(name.to_uppercase()).or_insert(says);
                }
            }
        }
    }
    out
}

/// Fills in `${REFERENCE}` and the like. `None` if one is not a field of the footprint, or has
/// another one in it. What gets too long is cut off after [`LONGEST_TEXT`], for the caller to
/// refuse.
fn with_values(text: &str, fields: &BTreeMap<String, &str>) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let (name, after) = rest[at + 2..].split_once('}')?;
        let says = fields.get(&name.to_uppercase())?;
        if says.contains("${") {
            return None;
        }
        out.push_str(says);
        rest = after;
        if out.len() > LONGEST_TEXT {
            return Some(out);
        }
    }
    Some(out + rest)
}

/// Whether this is an area where copper or something else may not be.
pub(crate) fn is_kept_free(zone: &Node) -> bool {
    let items = zone.as_list().unwrap_or_default();
    items.iter().any(|n| list_name(n) == Some("keepout"))
}

/// The copper layers from front to back.
fn stack(layers: &[Layer], span: Span) -> Result<Vec<&str>, Error> {
    let mut inner = Vec::new();
    let (mut front, mut back) = (None, None);
    for layer in layers {
        let name = layer.internal_name.as_str();
        match layer.kind {
            LayerKind::TopCopper => front = Some(name),
            LayerKind::BottomCopper => back = Some(name),
            LayerKind::InnerCopper(_) => inner.push(name),
            _ => {}
        }
    }
    let is_in_order = |(n, name): (usize, &&str)| *name == format!("In{}.Cu", n + 1);
    match (front, back) {
        // KiCad has at most 32 of them.
        (Some(front), Some(back))
            if inner.len() <= 30 && inner.iter().enumerate().all(is_in_order) =>
        {
            Ok([vec![front], inner, vec![back]].concat())
        }
        _ => Err(invalid("copper layer", span)),
    }
}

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

/// How much larger openings in the mask and paste are than the copper. What is not given comes
/// from the footprint, and then from the board.
#[derive(Clone, Copy, Default)]
struct Margins {
    mask: Option<f64>,
    paste: Option<f64>,
    /// Of the width and height of the pad.
    paste_ratio: Option<f64>,
}

const BOARD_MARGINS: [&[&str]; 3] = [
    &["pad_to_mask_clearance"],
    &["pad_to_paste_clearance"],
    &["pad_to_paste_clearance_ratio"],
];
const OWN_MARGINS: [&[&str]; 3] = [
    &["solder_mask_margin"],
    &["solder_paste_margin"],
    &["solder_paste_margin_ratio", "solder_paste_ratio"],
];

impl Margins {
    fn of(items: &[Node], names: &[&[&str]; 3], zero_counts: bool) -> Result<Self, Error> {
        let find = |names: &[&str]| -> Result<Option<&Node>, Error> {
            let mut found = items
                .iter()
                .filter(|n| list_name(n).is_some_and(|n| names.contains(&n)));
            match (found.next(), found.next()) {
                (_, Some(twice)) => Err(invalid("margin that is there twice,", twice.span)),
                (first, None) => Ok(first),
            }
        };
        let is_given = |v: &f64| zero_counts || *v != 0.0;
        let nm = |names: &[&str]| -> Result<Option<f64>, Error> {
            let Some(node) = find(names)? else {
                return Ok(None);
            };
            let nm = parse_mm_nm(value(node, 1)?)?;
            match (-FURTHEST..=FURTHEST).contains(&nm) {
                true => Ok(Some(nm as f64).filter(is_given)),
                false => Err(Error::IntegerOverflow { span: node.span }),
            }
        };
        let ratio = find(names[2])?.map(|n| match parse_f64(value(n, 1)?)? {
            ratio if ratio.abs() <= 1.0 => Ok(ratio),
            _ => Err(invalid("ratio of the paste", n.span)),
        });
        Ok(Self {
            mask: nm(names[0])?,
            paste: nm(names[1])?,
            paste_ratio: ratio.transpose()?.filter(is_given),
        })
    }

    fn or(self, next: Self) -> Self {
        Self {
            mask: self.mask.or(next.mask),
            paste: self.paste.or(next.paste),
            paste_ratio: self.paste_ratio.or(next.paste_ratio),
        }
    }

    /// How far each side of the opening for a pad moves out.
    fn mask(&self, (w, h): P) -> P {
        let by = self.mask.unwrap_or(0.0).max(-w.min(h) / 2.0);
        (by, by)
    }

    fn paste(&self, (w, h): P) -> P {
        let (by, ratio) = (self.paste.unwrap_or(0.0), self.paste_ratio.unwrap_or(0.0));
        let side = |size: f64| (by + (size * ratio).round()).max(-size / 2.0);
        (side(w), side(h))
    }
}

/// Whether vias are covered in front and on the back. `None` is what the board says.
pub(crate) fn covers(items: &[Node]) -> Result<(Option<bool>, Option<bool>), Error> {
    let Some(node) = crate::optional_node(items, "tenting")? else {
        return Ok((None, None));
    };
    let wrong = |n: &Node| invalid("tenting", n.span);
    let mut out = (None, None);
    for word in node.as_list().unwrap_or_default().iter().skip(1) {
        // KiCad 10 has an answer for each side, and `none` is no answer.
        if let Some(side) = list_name(word) {
            let answer = match value(word, 1)?.text() {
                Some("yes") => Some(true),
                Some("no") => Some(false),
                Some("none") => None,
                _ => return Err(wrong(word)),
            };
            match side {
                "front" => out.0 = answer,
                "back" => out.1 = answer,
                _ => return Err(wrong(word)),
            }
            continue;
        }
        // KiCad 9 names the sides that are covered, and the others are not.
        let (front, back) = (out.0.unwrap_or(false), out.1.unwrap_or(false));
        out = match word.as_atom() {
            Some("front") => (Some(true), Some(back)),
            Some("back") => (Some(front), Some(true)),
            Some("none") => (Some(false), Some(false)),
            _ => return Err(wrong(word)),
        };
    }
    Ok(out)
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
    fn new(at: P, degrees: f64) -> Self {
        Self {
            at,
            turn: (degrees != 0.0).then(|| degrees.to_radians().sin_cos()),
        }
    }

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
    /// The KiCad that saved the board, such as 9.
    producer: u8,
    /// Whether a margin of 0 is one, and not the sign for none.
    zero_counts: bool,
    on: BTreeMap<&'a str, Vec<Contour>>,
    board: Margins,
    /// Whether vias are covered by the mask in front and on the back.
    covers_vias: (bool, bool),
    /// The copper layers from front to back.
    stack: Vec<&'a str>,
    /// By the first and last layer in the stack, and whether they are plated.
    holes: BTreeMap<(usize, usize, bool), (Vec<Contour>, DrillTools)>,
    parts: Vec<(Pt, f64)>,
    /// The ends of all lines of the outline that are not closed by themselves.
    ends: Vec<P>,
    not_drawn: BTreeMap<(String, Option<String>, String), usize>,
    points_left: usize,
    /// How often lines of one area may still cross each other.
    crossings_left: usize,
    looks_left: u64,
    /// What tracks, vias and pads touch, with the copper of each. Only kept if a via or pad is only
    /// on the layers that use it.
    joints: Option<Vec<(Joint, Vec<Contour>, Span)>>,
    /// Openings that are only there if their pad has copper on that side: which of the joints it
    /// is, the bit of that copper layer, the layer of the opening, and its shape.
    later: Vec<(usize, u64, &'static str, Vec<Contour>)>,
    /// Whether KiCad closes narrow gaps in the mask. It plots openings in another way then.
    closes_gaps: bool,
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
        let record = Record::new(node, name, &known, 0)?;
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
        if let (Some(joints), Some(depth)) = (
            &mut self.joints,
            self.stack.iter().position(|l| *l == layer),
        ) {
            let joint = Joint {
                on: 1 << depth,
                always: 1 << depth,
                copper: vec![Shape {
                    points: path.clone(),
                    is_area: false,
                    round: width / 2.0,
                }],
                hole: None,
                is_pad: false,
                net: record.net()?,
            };
            joints.push((joint, Vec::new(), node.span));
        }
        self.add(layer, line(&path, width).collect(), node.span)
    }

    /// Adds a via or a pad to its copper layers, or keeps it for later if that depends on what
    /// touches it.
    fn add_copper(
        &mut self,
        record: &Record,
        on: u64,
        contours: Vec<Contour>,
        copper: Vec<Shape>,
        hole: Option<Shape>,
    ) -> Result<(), Error> {
        let span = record.node.span;
        let mut always = on;
        if let Some(joints) = &mut self.joints {
            if record.leaves_out_layers()? && hole.is_some() {
                // It can still be on the first and last layer that it goes through.
                always = record.connected_zones(&self.stack)? & on;
                if record.is_on("keep_end_layers")? && on != 0 {
                    always |= 1 << on.trailing_zeros();
                    always |= 1 << (63 - on.leading_zeros());
                }
            }
            let own = Joint {
                on,
                always,
                copper,
                hole,
                is_pad: record.name == "pad",
                net: record.net()?,
            };
            joints.push((own, contours.clone(), span));
        }
        for depth in (0..self.stack.len()).filter(|n| always >> n & 1 == 1) {
            self.add(self.stack[depth], contours.clone(), span)?;
        }
        Ok(())
    }

    fn add_used_copper(&mut self) -> Result<(), Error> {
        let joints = self.joints.take().unwrap_or_default();
        let Some((_, _, span)) = joints.first() else {
            return Ok(());
        };
        let (own, rest): (Vec<Joint>, Vec<_>) =
            joints.iter().map(|(j, c, s)| (j.clone(), (c, *s))).unzip();
        let used = joints::used(&own, &mut self.looks_left).ok_or_else(|| too_much(*span))?;
        for (at, bit, layer, contours) in std::mem::take(&mut self.later) {
            if used[at] & bit != 0 {
                self.add(layer, contours, *span)?;
            }
        }
        for ((joint, used), (contours, span)) in own.iter().zip(used).zip(rest) {
            let more = used & !joint.always;
            for depth in (0..self.stack.len()).filter(|n| more >> n & 1 == 1) {
                self.add(self.stack[depth], contours.clone(), span)?;
            }
        }
        Ok(())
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
        let place = Place::new(point(at, 1)?, degrees);
        let (x, y) = place.at;
        self.parts.push((Pt::new(x as i64, y as i64), degrees));
        let margins = Margins::of(items, &OWN_MARGINS, self.zero_counts)?.or(self.board);
        // What is on these is for the footprint editor only.
        let private = items
            .iter()
            .filter(|n| list_name(n) == Some("private_layers"));
        let private = private.flat_map(|n| &n.as_list().unwrap_or_default()[1..]);
        let private: Vec<&str> = private.filter_map(Node::text).collect();
        let fields = fields_of(items);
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
                // Fields that are only data have no layer to be drawn on.
                Some("property") if layer.is_none() => {}
                Some(name @ ("fp_text" | "property")) => {
                    self.text(child, name, 2, &place, &fields)?
                }
                Some(name) if name.starts_with("fp_") => self.graphic(child, name, &place)?,
                Some("pad") => self.pad(child, &place, margins)?,
                // What is kept free has nothing to draw.
                Some("zone") if is_kept_free(child) => {}
                Some(name @ ("zone" | "image" | "dimension")) => {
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
        if name == "gr_text" {
            return self.text(node, name, 1, place, &BTreeMap::new());
        }
        if name[3..] == *"text_box" {
            let own = node.as_list().unwrap_or_default();
            let layer = own.iter().find(|n| list_name(n) == Some("layer"));
            let layer = layer.map(|l| value(l, 1)).transpose()?;
            self.skip(name, layer.and_then(Node::text), LATER);
            return Ok(());
        }
        let record = Record::shape(node, name)?;
        if record.get("layers")?.is_some() {
            self.skip(name, None, "a shape that is on the mask too");
            return Ok(());
        }
        let layer = record.layer()?;
        match self.shape(&record, place)? {
            Ok(contours) => {
                if layer == "Edge.Cuts" {
                    self.ends.extend(ends_of(&record, place)?);
                }
                self.add(layer, contours, node.span)?;
            }
            Err(reason) => self.skip(name, Some(layer), reason),
        }
        Ok(())
    }

    /// The contours of a line, arc, circle, rectangle, polygon or curve, or why there are none.
    fn shape(
        &mut self,
        record: &Record,
        place: &Place,
    ) -> Result<Result<Vec<Contour>, &'static str>, Error> {
        let (node, name) = (record.node, record.name);
        let pen = match record.pen()? {
            Ok(pen) => pen,
            Err(reason) => return Ok(Err(reason)),
        };
        if pen.width == 0.0 && !pen.is_filled {
            return Ok(Err("a line without a width"));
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
                    return self.area(&contour, node.span).map(Ok);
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
        let mut out = Vec::new();
        if pen.is_filled && is_closed {
            out = self.area(&path, node.span)?;
        }
        if pen.width > 0.0 {
            let mut path = path;
            if is_closed {
                path.extend(path.first().copied());
            }
            // Each piece has the ends of a circle. It counts before it is made, so that many small
            // shapes in one pad count as well.
            let points = path.len().saturating_mul(geom::CIRCLE_SEGMENTS);
            self.spend(points, node.span)?;
            out.extend(line(&path, pen.width));
        }
        Ok(Ok(out))
    }

    /// A text, or one of the fields of a footprint. `words` come before what is in brackets, and
    /// the last of them is what it says.
    fn text(
        &mut self,
        node: &Node,
        name: &str,
        words: usize,
        place: &Place,
        fields: &BTreeMap<String, &str>,
    ) -> Result<(), Error> {
        let items = node.as_list().unwrap_or_default();
        let said = items.get(words).and_then(Node::text);
        let said = said.ok_or_else(|| invalid(name, node.span))?;
        let known = [
            "at",
            "layer",
            "effects",
            "uuid",
            "tstamp",
            "hide",
            "unlocked",
            "locked",
            "render_cache",
            "show_name",
            "do_not_autoplace",
            "knockout",
        ];
        // KiCad 7 has these without brackets, and after the position.
        let mut is_hidden = false;
        for child in items.iter().skip(1 + words) {
            let field = list_name(child).or(child.text()).unwrap_or_default();
            let is_known = match child.as_list() {
                Some(_) => known.contains(&field),
                None => matches!(field, "hide" | "locked" | "unlocked"),
            };
            if !is_known {
                return Err(unknown(name, field, child.span));
            }
            is_hidden |= field == "hide" && is_yes(child);
        }
        let record = Record { node, name };
        let effects = record.need("effects")?;
        let effects = Record::new(effects, "effects", &["font", "justify", "hide", "href"], 0)?;
        is_hidden |= effects.get("hide")?.is_some_and(is_yes);
        if is_hidden {
            return Ok(());
        }
        let layer = record.layer()?;
        let is_cut_out = record.need("layer")?.as_list().is_some_and(|l| l.len() > 2)
            || record.get("knockout")?.is_some_and(is_yes);
        let font = effects.need("font")?;
        let known = [
            "size",
            "thickness",
            "face",
            "bold",
            "italic",
            // Saved for all, and only used for other fonts.
            "line_spacing",
            "color",
        ];
        let words = font.as_list().unwrap_or_default().iter().skip(1);
        let words = words.filter(|n| n.as_list().is_none());
        let old: Vec<&str> = words.filter_map(Node::text).collect();
        if let Some(word) = old.iter().find(|w| !matches!(**w, "bold" | "italic")) {
            return Err(unknown("font", word, font.span));
        }
        let brackets = font
            .as_list()
            .unwrap_or_default()
            .iter()
            .filter_map(list_name);
        if let Some(word) = brackets.into_iter().find(|w| !known.contains(w)) {
            return Err(unknown("font", word, font.span));
        }
        let font = Record {
            node: font,
            name: "font",
        };
        let has_own_font = font.get("face")?.is_some();
        let size = font.need("size")?;
        let (height, width) = (length_at(size, 1)?, length_at(size, 2)?);
        let pen = font.get("thickness")?.map(length).transpose()?;
        if height == 0.0 || width == 0.0 {
            return Err(invalid("font", font.node.span));
        }
        let is_bold = old.contains(&"bold") || font.get("bold")?.is_some_and(is_yes);
        // One that is not given, or is none, goes by the width of the letters. In a footprint it is
        // 0.15 mm up to KiCad 9 if it is not given.
        let is_small = pen.is_none() && self.producer < 10 && !name.starts_with("gr_");
        let written = pen.unwrap_or(if is_small { 150_000.0 } else { 0.0 });
        let pen = pen.filter(|pen| *pen > 0.0);
        let pen = pen.unwrap_or(match is_bold {
            _ if is_small => 150_000.0,
            true => width / 5.0,
            false => width / 8.0,
        });
        // KiCad draws no line wider than a quarter of the letters.
        let pen = pen.min(height.min(width) / 4.0);
        let mut style = Style {
            height,
            width,
            pen,
            // Text that is cut out is placed by what the file says, and other text by what is drawn.
            placed_by: if is_cut_out { written } else { pen },
            is_italic: old.contains(&"italic") || font.get("italic")?.is_some_and(is_yes),
            across: 0,
            down: 0,
            producer: self.producer,
        };
        let mut is_mirrored = false;
        if let Some(justify) = effects.get("justify")? {
            for word in justify.as_list().unwrap_or_default().iter().skip(1) {
                match word.as_atom() {
                    Some("left") => style.across = -1,
                    Some("right") => style.across = 1,
                    Some("top") => style.down = -1,
                    Some("bottom") => style.down = 1,
                    Some("mirror") => is_mirrored = true,
                    _ => return Err(invalid("justify", justify.span)),
                }
            }
        }
        let Some(said) = with_values(said, fields) else {
            self.skip(
                name,
                Some(layer),
                "text with a value that is not in the board",
            );
            return Ok(());
        };
        if said.len() > LONGEST_TEXT {
            return Err(too_much(node.span));
        }
        let at = record.need("at")?;
        let turn = at
            .as_list()
            .and_then(|l| l.get(3))
            .filter(|n| n.text() != Some("unlocked"));
        let turn = turn.map(parse_f64).transpose()?.unwrap_or(0.0);
        let mut turn = turn.rem_euclid(360.0);
        // A text of a footprint is not upside down, unless it is unlocked.
        let is_free = record.get("unlocked")?.is_some_and(is_yes)
            || (items.iter().chain(at.as_list().unwrap_or_default()))
                .any(|n| n.as_atom() == Some("unlocked"));
        if !name.starts_with("gr_") && !is_free {
            if self.producer == 6 {
                turn %= 180.0;
            } else if turn > 90.0 && turn <= 270.0 {
                turn -= 180.0;
            }
        }
        let own = Place::new(place.on_board(point(at, 1)?), turn);
        // A letter has at most a few dozen lines, so this counts before they are made.
        self.spend(said.len().saturating_mul(geom::CIRCLE_SEGMENTS), node.span)?;
        let said = text::without_names(&said);
        let mut shapes: Vec<Contour> = Vec::new();
        if has_own_font {
            // KiCad saves the shapes of the letters, as not every computer has the font.
            let Some(areas) = saved_letters(&record, &said, turn)? else {
                let why =
                    "a font that is not KiCad's own, and its letters are not saved in the board";
                self.skip(name, Some(layer), why);
                return Ok(());
            };
            for area in areas {
                // KiCad also saves outlines of one point, with nothing in them.
                let count = area.need("pts")?.as_list().map_or(0, <[Node]>::len) - 1;
                if count < 3 {
                    continue;
                }
                let points = area.points(0.0, self.points_left)?;
                shapes.extend(self.area(&points, node.span)?);
            }
            return self.text_shapes(layer, shapes, is_cut_out, &style, turn, node.span);
        }
        if self.producer == 6 && text::is_odd_in_kicad_6(&said, &style) {
            self.skip(
                name,
                Some(layer),
                "marks or tabs that KiCad 6 draws in its own way",
            );
            return Ok(());
        }
        let paths = match text::lines(&said, &style) {
            Ok(paths) => paths,
            Err(char) => {
                let why = format!(
                    "a character that etchy has no shape for, U+{:04X}",
                    char as u32
                );
                self.skip(name, Some(layer), &why);
                return Ok(());
            }
        };
        let side = if is_mirrored { -1.0 } else { 1.0 };
        for path in paths {
            let path: Vec<P> = (path.iter())
                .map(|(x, y)| own.on_board((x * side, *y)))
                .collect();
            self.spend(path.len().saturating_mul(geom::CIRCLE_SEGMENTS), node.span)?;
            shapes.extend(line(&path, style.pen));
        }
        self.text_shapes(layer, shapes, is_cut_out, &style, turn, node.span)
    }

    /// Adds the letters, or an area around them without them.
    fn text_shapes(
        &mut self,
        layer: &str,
        shapes: Vec<Contour>,
        is_cut_out: bool,
        style: &Style,
        turn: f64,
        span: Span,
    ) -> Result<(), Error> {
        if !is_cut_out || shapes.is_empty() {
            return self.add(layer, shapes, span);
        }
        // The area goes by the text before it is turned.
        let origin = (0.0, 0.0);
        let (upright, back) = (Place::new(origin, -turn), Place::new(origin, turn));
        let points = shapes.iter().flatten();
        let points = points.map(|p| upright.on_board((p.x as f64, p.y as f64)));
        let far = f64::INFINITY;
        let (mut low, mut high) = ((far, far), (-far, -far));
        for (x, y) in points {
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
        }
        // Measured in what these versions plot.
        let part = if self.producer < 8 { 7.0 } else { 9.0 };
        let by = (style.pen / 2.0).max(style.height / part);
        let corners = [
            (low.0 - by, low.1 - by),
            (high.0 + by, low.1 - by),
            (high.0 + by, high.1 + by),
            (low.0 - by, high.1 + by),
        ];
        let corners = corners.map(|p| back.on_board(p));
        let mut area = vec![corners.map(|p| Pt::new(p.0 as i64, p.1 as i64)).to_vec()];
        area.extend(etchy_core::merge(&shapes).shapes.into_iter().flatten());
        self.add(layer, etchy_core::fill(&area), span)
    }

    /// The fill that was saved. etchy never fills a zone itself, and never takes its border for
    /// the fill.
    fn zone(&mut self, node: &Node) -> Result<(), Error> {
        let known = [
            "net",
            "net_name",
            "layer",
            "layers",
            "uuid",
            "tstamp",
            "name",
            "locked",
            "hatch",
            "priority",
            "attr",
            "connect_pads",
            "min_thickness",
            "filled_areas_thickness",
            "keepout",
            "placement",
            "fill",
            "polygon",
            "filled_polygon",
        ];
        let mut parts = vec![];
        let items = node.as_list().unwrap_or_default();
        for child in items.iter().skip(1) {
            match list_name(child) {
                Some("filled_polygon") => parts.push(child),
                Some(name) if known.contains(&name) => {}
                // KiCad 7 has this word without brackets.
                None if child.as_atom() == Some("locked") => {}
                name => {
                    let name = name.or(child.text()).unwrap_or_default();
                    return Err(unknown("zone", name, child.span));
                }
            }
        }
        if is_kept_free(node) {
            return match parts.is_empty() {
                true => Ok(()),
                false => Err(invalid("zone that is kept free and filled,", node.span)),
            };
        }
        let record = Record { node, name: "zone" };
        let names = match (record.get("layer")?, record.get("layers")?) {
            (Some(names), None) | (None, Some(names)) => names,
            _ => return Err(invalid("layers of a zone", node.span)),
        };
        let mut layers = Vec::new();
        for name in names.as_list().unwrap_or_default().iter().skip(1) {
            match name.text().unwrap_or_default() {
                "*.Cu" => layers.extend(self.stack.iter().map(|n| n.to_string())),
                "F&B.Cu" => layers.extend(["F.Cu".into(), "B.Cu".into()]),
                name if self.on.contains_key(name) => layers.push(name.into()),
                _ => return Err(invalid("layers of a zone", names.span)),
            }
        }
        // Fills of KiCad 5 have a line around them that is not in the polygon. KiCad 7 and 9 say
        // that theirs do not, and KiCad 10 can't have them any more.
        let border = record.get("filled_areas_thickness")?;
        let border = border
            .map(|n| value(n, 1))
            .transpose()?
            .and_then(Node::text);
        if !parts.is_empty() && self.producer < 10 && border != Some("no") {
            self.skip(
                "zone",
                None,
                "its fill has a line around it, as in old boards",
            );
            return Ok(());
        }
        // KiCad writes the yes for a zone that it has filled, whatever came of it.
        let fill = record.get("fill")?.and_then(Node::as_list);
        let is_filled = !parts.is_empty()
            || fill.is_some_and(|f| f.get(1).and_then(Node::as_atom) == Some("yes"));
        let mut is_empty: BTreeMap<String, bool> = layers.into_iter().map(|l| (l, true)).collect();
        for part in parts {
            let known = ["layer", "island", "pts"];
            let part = Record::new(part, "filled_polygon", &known, 0)?;
            let layer = part.layer()?;
            let Some(is_empty) = is_empty.get_mut(layer) else {
                return Err(invalid("layer of a filled_polygon", part.node.span));
            };
            *is_empty = false;
            let points = part.points(0.0, self.points_left)?;
            let contours = self.area(&points, part.node.span)?;
            self.add(layer, contours, part.node.span)?;
        }
        for (layer, _) in is_empty.iter().filter(|(_, is_empty)| **is_empty) {
            self.skip(
                "zone",
                Some(layer),
                if is_filled { NO_COPPER } else { UNFILLED },
            );
        }
        Ok(())
    }

    fn via(&mut self, node: &Node) -> Result<(), Error> {
        let known = [
            "at",
            "size",
            "drill",
            "layers",
            "net",
            "uuid",
            "tstamp",
            "locked",
            "free",
            "remove_unused_layers",
            "keep_end_layers",
            "zone_layer_connections",
            "teardrops",
            "tenting",
            "padstack",
            "covering",
            "plugging",
            "capping",
            "filling",
        ];
        let words = node.as_list().unwrap_or_default().iter().skip(1);
        let words = words.take_while(|n| matches!(n.as_atom(), Some("blind" | "micro")));
        let record = Record::new(node, "via", &known, words.count())?;
        let at = record.point("at")?;
        let (size, drill) = (record.length("size")?, record.length("drill")?);
        let span = record.need("layers")?;
        let depth = |n: usize| {
            let name = value(span, n)?.text();
            let depth = self.stack.iter().position(|own| Some(*own) == name);
            depth.ok_or_else(|| invalid("layers of via", span.span))
        };
        let (a, b) = (depth(1)?, depth(2)?);
        let (from, to) = (a.min(b), a.max(b));
        if from == to || size == 0.0 || drill == 0.0 {
            return Err(invalid("via", node.span));
        }
        let hole = dot(at, drill);
        self.hole((from, to, true), hole, (drill, drill), node.span)?;
        let own = covers(node.as_list().unwrap_or_default())?;
        let own = (
            own.0.unwrap_or(self.covers_vias.0),
            own.1.unwrap_or(self.covers_vias.1),
        );
        let open = size + 2.0 * self.board.mask.unwrap_or(0.0);
        for (layer, is_covered, is_there) in [
            ("F.Mask", own.0, from == 0),
            ("B.Mask", own.1, to == self.stack.len() - 1),
        ] {
            if !is_covered && is_there && open > 0.0 && self.on.contains_key(layer) {
                self.add(layer, vec![dot(at, open)], node.span)?;
            }
        }
        if let Some(reason) = record.has_other_copper(self.producer)? {
            self.skip("via", None, reason);
            return Ok(());
        }
        let on = (from..=to).fold(0, |on, n| on | 1 << n);
        let round = |size: f64| Shape {
            points: vec![at],
            is_area: false,
            round: size / 2.0,
        };
        let copper = vec![round(size)];
        self.add_copper(&record, on, vec![dot(at, size)], copper, Some(round(drill)))
    }

    fn hole(
        &mut self,
        key: (usize, usize, bool),
        contour: Contour,
        (w, h): P,
        span: Span,
    ) -> Result<(), Error> {
        self.spend(contour.len(), span)?;
        let (contours, sizes) = self.holes.entry(key).or_default();
        contours.push(contour);
        // By the drill, which is the width of a slot, in um as for a drill file.
        let size = (w.min(h) / 1e3).round() as i64;
        let count = sizes.by_diameter_um.entry(size).or_default();
        if w == h {
            count.holes += 1;
        } else {
            count.slots += 1;
        }
        Ok(())
    }

    fn pad(&mut self, node: &Node, footprint: &Place, margins: Margins) -> Result<(), Error> {
        let known = [
            "at",
            "size",
            "rect_delta",
            "drill",
            "property",
            "layers",
            "net",
            "pinfunction",
            "pintype",
            "die_length",
            "die_delay",
            "solder_mask_margin",
            "solder_paste_margin",
            "solder_paste_margin_ratio",
            "clearance",
            "zone_connect",
            "thermal_width",
            "thermal_gap",
            "thermal_bridge_angle",
            "thermal_bridge_width",
            "roundrect_rratio",
            "chamfer_ratio",
            "chamfer",
            "options",
            "primitives",
            "remove_unused_layers",
            "keep_end_layers",
            "zone_layer_connections",
            "uuid",
            "tstamp",
            "teardrops",
            "tenting",
            "padstack",
            "locked",
        ];
        let record = Record::new(node, "pad", &known, 3)?;
        let sort = value(node, 2)?.text().unwrap_or_default();
        if !matches!(sort, "smd" | "connect" | "thru_hole" | "np_thru_hole") {
            return Err(unknown("pad", sort, node.span));
        }
        let at = record.need("at")?;
        let turn = at.as_list().and_then(|l| l.get(3));
        let place = Place::new(
            footprint.on_board(point(at, 1)?),
            turn.map(parse_f64).transpose()?.unwrap_or(0.0),
        );
        let size = record.need("size")?;
        let size = (length_at(size, 1)?, length_at(size, 2)?);

        // The hole, and where the middle of the copper is from it.
        let mut offset = (0.0, 0.0);
        let mut hole = None;
        if let Some(drill) = record.get("drill")? {
            let items = drill.as_list().unwrap_or_default();
            let is_slot = items.get(1).and_then(Node::as_atom) == Some("oval");
            let words = items.iter().skip(1).filter(|n| n.as_list().is_none());
            let sizes: Vec<&Node> = words.skip(usize::from(is_slot)).collect();
            let words = items.iter().skip(1).take_while(|n| n.as_list().is_none());
            let drill = Record::new(drill, "drill", &["offset"], words.count())?;
            if let Some(from) = drill.get("offset")? {
                offset = point(from, 1)?;
            }
            let w = sizes.first().map(|n| length_of(n)).transpose()?;
            let h = sizes.get(1).map(|n| length_of(n)).transpose()?;
            hole = match (w, h, sizes.len()) {
                (Some(w), None, 1) => Some((w, w)),
                (Some(w), Some(h), 2) if is_slot => Some((w, h)),
                (None, None, 0) => None,
                _ => return Err(invalid("drill", drill.node.span)),
            };
        }
        let is_through = sort.ends_with("thru_hole");
        let is_plated = sort == "thru_hole";
        if is_through {
            let hole = hole.filter(|h| h.0 > 0.0 && h.1 > 0.0);
            let hole = hole.ok_or_else(|| invalid("pad", node.span))?;
            let key = (0, self.stack.len() - 1, is_plated);
            self.hole(key, slot(&place, (0.0, 0.0), hole), hole, node.span)?;
        }

        // Which layers it is on.
        let layers = record.need("layers")?;
        let mut copper = vec![false; self.stack.len()];
        let mut openings = Vec::new();
        for name in layers.as_list().unwrap_or_default().iter().skip(1) {
            let name = name.text().unwrap_or_default();
            match name {
                "*.Cu" => copper.fill(true),
                "F&B.Cu" => {
                    copper[0] = true;
                    copper[self.stack.len() - 1] = true;
                }
                _ => match self.stack.iter().position(|own| *own == name) {
                    Some(depth) => copper[depth] = true,
                    None => match name {
                        "*.Mask" => openings.extend(["F.Mask", "B.Mask"]),
                        "*.Paste" => openings.extend(["F.Paste", "B.Paste"]),
                        "F.Mask" | "B.Mask" | "F.Paste" | "B.Paste" => openings.push(name),
                        _ if self.on.contains_key(name) || name.starts_with("*.") => {
                            self.skip("pad", Some(name), LATER);
                        }
                        _ => {
                            let what = format!("layer {name:?} of a pad");
                            return Err(invalid(&what, layers.span));
                        }
                    },
                },
            }
        }
        let shape = value(node, 3)?.text().unwrap_or_default();
        if covers(node.as_list().unwrap_or_default())? != (None, None) {
            self.skip("pad", None, "it says that the mask covers it, or does not");
        }
        if record.get("padstack")?.is_some() {
            self.skip("pad", None, LAYERED);
            return Ok(());
        }
        // A pad with no copper is an opening of just its size.
        let own = Margins::of(
            node.as_list().unwrap_or_default(),
            &OWN_MARGINS,
            self.zero_counts,
        )?;
        let margins = match copper.contains(&true) {
            true => own.or(margins),
            false => Margins::default(),
        };
        openings.sort_unstable();
        openings.dedup();
        let depends = self.closes_gaps
            && is_plated
            && copper.contains(&true)
            && self.producer > 6
            && record.leaves_out_layers()?;
        let mut later = Vec::new();
        for layer in openings.into_iter().filter(|l| !l.is_empty()) {
            if !self.on.contains_key(layer) {
                continue;
            }
            let by = match layer.ends_with("Mask") {
                true => margins.mask(size),
                false => margins.paste(size),
            };
            // KiCad has no opening then where a pad has no copper.
            let outer = match layer {
                "F.Mask" => Some(("F.Mask", 1)),
                "B.Mask" => Some(("B.Mask", 1 << (self.stack.len() - 1))),
                _ => None,
            };
            let outer = outer.filter(|_| depends);
            match self.pad_shape(&record, shape, size, offset, &place, by)? {
                Ok(contours) => match outer {
                    Some((layer, bit)) => later.push((bit, layer, contours)),
                    None => self.add(layer, contours, node.span)?,
                },
                Err(reason) => self.skip("pad", Some(layer), reason),
            }
        }
        // KiCad 9 and 10 give a plated hole a ring on every layer, also where the file says
        // `F&B.Cu`, and KiCad 7 and 8 do not.
        if is_plated && self.producer >= 9 && copper.contains(&true) {
            copper.fill(true);
        }
        // KiCad leaves out a ring that is no larger than its hole.
        let is_bare = sort == "np_thru_hole"
            && matches!(shape, "circle" | "oval")
            && offset == (0.0, 0.0)
            && hole.is_some_and(|(w, h)| size.0 <= w && size.1 <= h);
        if is_bare || !copper.contains(&true) {
            return Ok(());
        }
        if let Some(reason) = record.has_other_copper(self.producer)? {
            self.skip("pad", None, reason);
            return Ok(());
        }
        let contours = match self.pad_shape(&record, shape, size, offset, &place, (0.0, 0.0))? {
            Ok(contours) => contours,
            Err(reason) => {
                self.skip("pad", None, reason);
                return Ok(());
            }
        };
        let on = copper.iter().enumerate();
        let on = on.fold(0, |on, (n, is_on)| on | u64::from(*is_on) << n);
        let area = |c: &Contour| Shape {
            points: c.iter().map(|p| (p.x as f64, p.y as f64)).collect(),
            is_area: true,
            round: 0.0,
        };
        let shapes = match self.joints {
            Some(_) => contours.iter().map(area).collect(),
            None => Vec::new(),
        };
        // A hole without plating keeps its copper everywhere.
        let hole = hole.filter(|_| is_plated).map(|(w, h)| {
            let half = ((w - h).max(0.0) / 2.0, (h - w).max(0.0) / 2.0);
            Shape {
                points: vec![
                    place.on_board((-half.0, -half.1)),
                    place.on_board((half.0, half.1)),
                ],
                is_area: false,
                round: w.min(h) / 2.0,
            }
        });
        // It is the next one.
        let at = self.joints.as_ref().map_or(0, Vec::len);
        let later = later.into_iter();
        self.later
            .extend(later.map(|(bit, layer, contours)| (at, bit, layer, contours)));
        self.add_copper(&record, on, contours, shapes, hole)
    }

    /// The shape of a pad with its sides moved out by `by`.
    fn pad_shape(
        &mut self,
        record: &Record,
        shape: &str,
        size: P,
        offset: P,
        place: &Place,
        by: P,
    ) -> Result<Result<Vec<Contour>, &'static str>, Error> {
        let span = record.node.span;
        if size.0 == 0.0 || size.1 == 0.0 {
            return Err(invalid("size of a pad", span));
        }
        // KiCad makes a polygon of these and moves its sides, and gives the others another size.
        // KiCad 9 does the first with cut corners only if all sides move out by the same.
        let is_cut = shape == "roundrect" && record.get("chamfer")?.is_some();
        let is_even = by.0 == by.1 && by.0 > 0.0;
        let is_moved =
            matches!(shape, "trapezoid" | "custom") || (is_cut && (self.producer < 9 || is_even));
        if by != (0.0, 0.0) && is_moved {
            let own = self.pad_shape(record, shape, size, offset, place, (0.0, 0.0))?;
            return match own {
                Ok(own) => {
                    let points: usize = own.iter().map(Vec::len).sum();
                    if points > MOST_MOVED {
                        return Err(too_much(span));
                    }
                    if by.0.abs() > FURTHEST_MOVE {
                        return Err(invalid("margin of a pad", span));
                    }
                    self.spend(points.saturating_mul(8), span)?;
                    let out = etchy_core::grow(&own, by.0 as i64);
                    let mut out = out.map_err(|_| too_much(span))?;
                    if shape == "custom" {
                        // The anchor gets another size as well, which is not the same if the
                        // paste goes by the width and the height.
                        let anchor = record.need("options")?.as_list().unwrap_or_default();
                        let anchor = anchor.iter().find(|n| list_name(n) == Some("anchor"));
                        let anchor = anchor.map(|n| value(n, 1)).transpose()?;
                        let is_circle = anchor.and_then(Node::text) == Some("circle");
                        let anchor = if is_circle { "circle" } else { "rect" };
                        let anchor = self.pad_shape(record, anchor, size, offset, place, by)?;
                        out.extend(anchor.unwrap_or_default());
                    }
                    Ok(Ok(out))
                }
                reason => Ok(reason),
            };
        }
        let size = (size.0 + 2.0 * by.0, size.1 + 2.0 * by.1);
        if size.0 <= 0.0 || size.1 <= 0.0 {
            // The opening has closed.
            return Ok(Ok(vec![]));
        }
        let least = size.0.min(size.1);
        let ratio = |field: &str| -> Result<f64, Error> {
            let ratio = record.get(field)?.map(|n| parse_f64(value(n, 1)?));
            let ratio = ratio.transpose()?.unwrap_or(0.0);
            match (0.0..=0.5).contains(&ratio) {
                true => Ok(ratio * least),
                false => Err(invalid(field, span)),
            }
        };
        let path = match shape {
            "circle" => return Ok(Ok(vec![slot(place, offset, (size.0, size.0))])),
            "oval" => return Ok(Ok(vec![slot(place, offset, size)])),
            "rect" => corners(size, by.0.clamp(0.0, least / 2.0), 0.0, [false; 4]),
            "roundrect" => {
                let mut cut = [false; 4];
                if let Some(chamfer) = record.get("chamfer")? {
                    for word in chamfer.as_list().unwrap_or_default().iter().skip(1) {
                        let names = ["bottom_right", "top_right", "top_left", "bottom_left"];
                        let which = names.iter().position(|n| Some(*n) == word.text());
                        cut[which.ok_or_else(|| invalid("chamfer", chamfer.span))?] = true;
                    }
                }
                // Of a larger or smaller opening. KiCad 10 moves the round corners out or in like
                // the sides if these all move by the same, and the ratio stays the same if not.
                // KiCad 6 always moves them like the sides on the left and right.
                let mut round = ratio("roundrect_rratio")?;
                let is_moved = self.producer == 6 || (self.producer >= 10 && by.0 == by.1);
                if is_moved && !is_cut && by != (0.0, 0.0) {
                    let before = (size.0 - 2.0 * by.0).min(size.1 - 2.0 * by.1);
                    let own = round * before / least;
                    round = (own + by.0).clamp(0.0, least / 2.0);
                }
                corners(size, round, ratio("chamfer_ratio")?, cut)
            }
            "trapezoid" => {
                // KiCad 9 leaves it out if there is no slant.
                let delta = record.get("rect_delta")?;
                let (dx, dy) = delta.map(|n| point(n, 1)).transpose()?.unwrap_or_default();
                let (w, h, dx, dy) = (size.0 / 2.0, size.1 / 2.0, dx / 2.0, -dy / 2.0);
                if dx.abs() > h || dy.abs() > w {
                    return Err(invalid("rect_delta", span));
                }
                vec![
                    (-w - dy, -h - dx),
                    (w + dy, -h + dx),
                    (w - dy, h - dx),
                    (-w + dy, h + dx),
                ]
            }
            "custom" => {
                let options = record.need("options")?;
                let options = Record::new(options, "options", &["clearance", "anchor"], 0)?;
                let anchor = match value(options.need("anchor")?, 1)?.text() {
                    Some("circle") => vec![slot(place, offset, (size.0, size.0))],
                    Some("rect") => {
                        let path = corners(size, 0.0, 0.0, [false; 4]);
                        self.area(&on_pad(place, offset, &path), span)?
                    }
                    _ => return Err(invalid("anchor", span)),
                };
                let mut out = anchor;
                let own = Place {
                    at: place.on_board(offset),
                    turn: place.turn,
                };
                let primitives = record.get("primitives")?.and_then(Node::as_list);
                for part in primitives.unwrap_or_default().iter().skip(1) {
                    let name = list_name(part).unwrap_or_default();
                    if !name.starts_with("gr_") {
                        return Err(unknown("pad/primitives", name, part.span));
                    }
                    let part = Record::shape(part, name)?;
                    match self.shape(&part, &own)? {
                        Ok(contours) => out.extend(contours),
                        Err(reason) => return Ok(Err(reason)),
                    }
                }
                return Ok(Ok(out));
            }
            _ => return Err(unknown("pad", shape, span)),
        };
        self.area(&on_pad(place, offset, &path), span).map(Ok)
    }

    fn spend(&mut self, points: usize, span: Span) -> Result<(), Error> {
        let left = self.points_left.checked_sub(points);
        self.points_left = left.ok_or_else(|| too_much(span))?;
        Ok(())
    }

    fn add(&mut self, layer: &str, contours: Vec<Contour>, span: Span) -> Result<(), Error> {
        for contour in contours {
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
        }
        Ok(())
    }

    fn area(&mut self, points: &[P], span: Span) -> Result<Vec<Contour>, Error> {
        // Filling takes work for each point, so they count before it too.
        self.spend(points.len(), span)?;
        let contour = points.iter().map(|p| Pt::new(p.0 as i64, p.1 as i64));
        let contour: Contour = contour.collect();
        // Each crossing is a new corner, and there can be far more of them than points.
        let area = std::slice::from_ref(&contour);
        let found = etchy_core::crossings(area, self.crossings_left, &mut self.looks_left);
        self.crossings_left -= found.ok_or_else(|| too_much(span))?;
        Ok(etchy_core::fill(&[contour]))
    }
}

/// Areas that people draw hardly ever cross themselves. This and the next are for a whole board.
const MOST_CROSSINGS: usize = 200_000;
/// How many looks at a side of an area, or at two of them, finding that out may take. The demo boards
/// of KiCad need up to 10 million.
const MOST_LOOKS: u64 = 200_000_000;

/// The outlines of the letters that KiCad has saved with a text in another font. `None` if there are
/// none, or they are those of another text or turn, which KiCad does not use either.
fn saved_letters<'a>(
    text: &Record<'a>,
    said: &str,
    turn: f64,
) -> Result<Option<Vec<Record<'a>>>, Error> {
    let Some(saved) = text.get("render_cache")? else {
        return Ok(None);
    };
    let items = saved.as_list().unwrap_or_default();
    let own_turn = parse_f64(value(saved, 2)?)?;
    let is_turned = ((own_turn - turn + 180.0).rem_euclid(360.0) - 180.0).abs() > 1e-3;
    if value(saved, 1)?.text() != Some(said) || is_turned {
        return Ok(None);
    }
    let areas = items.iter().skip(3);
    let areas = areas.map(|n| Record::new(n, "polygon", &["pts"], 0));
    areas.collect::<Result<_, _>>().map(Some)
}

/// Whether a via or a pad is only on the layers that use it.
fn has_unused_layers(node: &Node) -> bool {
    let own = node.as_list().unwrap_or_default();
    own.iter().any(|n| match list_name(n) {
        Some("footprint" | "via" | "pad") => has_unused_layers(n),
        Some("remove_unused_layers") => {
            let word = n.as_list().and_then(|l| l.get(1));
            word.and_then(Node::text) != Some("no")
        }
        _ => false,
    })
}

/// How far two lines of an outline may be apart and still meet, in nm. KiCad takes 0.01 mm.
const JOINED: f64 = 10_000.0;

/// Where a line, arc or curve starts and ends. Other shapes are closed.
fn ends_of(record: &Record, place: &Place) -> Result<Vec<P>, Error> {
    let ends = match &record.name[3..] {
        "line" | "arc" => vec![record.point("start")?, record.point("end")?],
        "curve" => {
            let points = record.points(0.0, 4)?;
            vec![points[0], points[points.len() - 1]]
        }
        _ => vec![],
    };
    let ends: Vec<P> = ends.into_iter().map(|p| place.on_board(p)).collect();
    // An arc that goes all the way round.
    let is_closed = ends.len() == 2 && ends[0] == ends[1];
    Ok(if is_closed { vec![] } else { ends })
}

/// The ends that do not meet exactly one other end.
fn open_ends(ends: &[P]) -> Vec<Pt> {
    // Two ends in the same cell always meet, so one with three needs no look at the others. That
    // keeps this quick however many there are.
    let cell = |v: f64| (v / JOINED * std::f64::consts::SQRT_2).floor() as i64;
    let mut cells: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (n, (x, y)) in ends.iter().enumerate() {
        cells.entry((cell(*x), cell(*y))).or_default().push(n);
    }
    let is_open = |n: usize| {
        let (x, y) = ends[n];
        let (cx, cy) = (cell(x), cell(y));
        if cells[&(cx, cy)].len() > 2 {
            return true;
        }
        let near = (-2..=2).flat_map(|dx| (-2..=2).map(move |dy| (cx + dx, cy + dy)));
        let near = near.filter_map(|at| cells.get(&at)).flatten();
        let others = near.filter(|other| {
            let (ox, oy) = ends[**other];
            **other != n && (ox - x).hypot(oy - y) <= JOINED
        });
        // Two are enough to know.
        others.take(2).count() != 1
    };
    let open = (0..ends.len()).filter(|n| is_open(*n));
    open.map(|n| Pt::new(ends[n].0 as i64, ends[n].1 as i64))
        .collect()
}

/// A line with round ends through these points.
fn line(path: &[P], width: f64) -> impl Iterator<Item = Contour> + '_ {
    let ends = path.windows(2).map(|ends| (ends[0], ends[1]));
    ends.map(move |((ax, ay), (bx, by))| geom::stadium(ax, ay, bx, by, width / 2.0))
}

fn dot((x, y): P, size: f64) -> Contour {
    geom::ngon(x, y, size / 2.0)
}

/// A hole or pad with round ends, or a round one, around a point of a pad.
fn slot(place: &Place, middle: P, (w, h): P) -> Contour {
    let half = ((w - h).max(0.0) / 2.0, (h - w).max(0.0) / 2.0);
    let (ax, ay) = place.on_board((middle.0 - half.0, middle.1 - half.1));
    let (bx, by) = place.on_board((middle.0 + half.0, middle.1 + half.1));
    geom::stadium(ax, ay, bx, by, w.min(h) / 2.0)
}

/// A rectangle around the middle, with corners that are round or cut off. They are in the order
/// bottom right, top right, top left, bottom left.
fn corners((w, h): P, round: f64, cut: f64, is_cut: [bool; 4]) -> Vec<P> {
    let mut out = Vec::new();
    for (n, (x, y)) in [(1.0, -1.0), (1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0)]
        .into_iter()
        .enumerate()
    {
        let (cx, cy) = (x * w / 2.0, y * h / 2.0);
        let ((ax, ay), size) = match is_cut[n] {
            true => ((0.0, 0.0), cut),
            false => ((cx - x * round, cy - y * round), round),
        };
        // The side that is reached first, counter-clockwise.
        let is_level = n % 2 == 1;
        if size == 0.0 {
            out.push((cx, cy));
        } else if is_cut[n] {
            let (level, upright) = ((cx - x * size, cy), (cx, cy - y * size));
            out.extend(if is_level {
                [upright, level]
            } else {
                [level, upright]
            });
        } else {
            let step = 2.0 * (1.0 - (CURVE_ERROR / size).min(1.0)).acos();
            let steps = (FRAC_PI_2 / step).ceil().clamp(16.0, 1024.0) as u32;
            let from = FRAC_PI_2 * (n as f64 - 1.0);
            out.extend((0..=steps).map(|k| {
                let (sin, cos) = (from + FRAC_PI_2 * f64::from(k) / f64::from(steps)).sin_cos();
                (ax + size * cos, ay + size * sin)
            }));
        }
    }
    out
}

fn on_pad(place: &Place, offset: P, path: &[P]) -> Vec<P> {
    let at = |p: &P| place.on_board((p.0 + offset.0, p.1 + offset.1));
    path.iter().map(at).collect()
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
    // New in KiCad 10: the units of a part, and points to hold it at.
    "units",
    "point",
    "duplicate_pad_numbers_are_jumpers",
];

/// One record, whose fields are all known.
struct Record<'a> {
    node: &'a Node,
    name: &'a str,
}

impl<'a> Record<'a> {
    /// `words` is how many words without brackets come first.
    fn new(node: &'a Node, name: &'a str, known: &[&str], words: usize) -> Result<Self, Error> {
        for child in node.as_list().unwrap_or_default().iter().skip(1 + words) {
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

    fn shape(node: &'a Node, name: &'a str) -> Result<Self, Error> {
        let known: &[&str] = match &name[3..] {
            "line" => &["start", "end"],
            "arc" => &["start", "mid", "end"],
            "circle" => &["center", "end", "fill"],
            "rect" => &["start", "end", "fill"],
            "poly" => &["pts", "fill"],
            "curve" => &["pts"],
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
        Self::new(node, name, &[known, &shared].concat(), 0)
    }

    /// Why the copper of a pad or via is not the same on all its layers.
    fn has_other_copper(&self, producer: u8) -> Result<Option<&'static str>, Error> {
        if self.get("padstack")?.is_some() {
            return Ok(Some(LAYERED));
        }
        // What KiCad 6 does is not known.
        Ok((producer == 6 && self.leaves_out_layers()?).then_some(UNUSED))
    }

    fn leaves_out_layers(&self) -> Result<bool, Error> {
        self.is_on("remove_unused_layers")
    }

    /// KiCad 7 has such a setting without a value, and it means yes.
    fn is_on(&self, field: &str) -> Result<bool, Error> {
        Ok(self
            .get(field)?
            .is_some_and(|n| match n.as_list().and_then(|l| l.get(1)) {
                Some(word) => word.text() != Some("no"),
                None => true,
            }))
    }

    /// The layers on which the fill of a zone reaches it, one bit for each. KiCad saves that.
    fn connected_zones(&self, stack: &[&str]) -> Result<u64, Error> {
        let Some(zones) = self.get("zone_layer_connections")? else {
            return Ok(0);
        };
        let names = zones.as_list().unwrap_or_default().iter().skip(1);
        names.filter_map(Node::text).try_fold(0, |on, name| {
            let depth = stack.iter().position(|l| *l == name);
            let depth = depth.ok_or_else(|| invalid("zone_layer_connections", zones.span))?;
            Ok(on | 1 << depth)
        })
    }

    /// The number or name of the net as it is written, and empty for none.
    fn net(&self) -> Result<String, Error> {
        let word = self.get("net")?.and_then(|n| n.as_list()?.get(1)?.text());
        Ok(word.filter(|w| *w != "0").unwrap_or_default().to_owned())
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
                    let side = Record::new(node, "arc", &["start", "mid", "end"], 0)?;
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
                let stroke = Record::new(stroke, "stroke", &["width", "type", "color"], 0)?;
                let style = stroke.get("type")?.map(|s| value(s, 1)).transpose()?;
                match style.and_then(Node::text) {
                    None | Some("solid" | "default") => {}
                    Some(_) => return Ok(Err("a dashed or dotted line")),
                }
                // KiCad writes a border that is not drawn as a width of -1 nm.
                match parse_mm_nm(value(stroke.need("width")?, 1)?)? {
                    -1 => 0.0,
                    _ => stroke.length("width")?,
                }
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
    length_at(node, 1)
}

fn length_at(node: &Node, n: usize) -> Result<f64, Error> {
    let name = list_name(node).unwrap_or("length");
    length_of(value(node, n)?).map_err(|_| invalid(name, node.span))
}

fn length_of(number: &Node) -> Result<f64, Error> {
    let nm = parse_mm_nm(number)?;
    match (0..=FURTHEST).contains(&nm) {
        true => Ok(nm as f64),
        false => Err(invalid("length", number.span)),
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
