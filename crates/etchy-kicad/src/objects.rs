//! The objects of a board, and which of them changed.
//!
//! A pair is only made if it is sure: by the reference of a part, by the ID that KiCad gives an
//! object, or by the very same shape in the same place. Everything else is one object that is gone
//! and one that is new. Names of nets are compared as text. This says nothing about what is
//! connected.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    invalid, list_name, parse_f64, parse_i64, parse_mm_nm, value, Error, LimitKind, Node,
    ParsedBoard,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObjectKind {
    Footprint,
    Pad,
    Track,
    Arc,
    Via,
    Zone,
    Keepout,
    /// A zone that KiCad made by itself where a track meets a pad.
    Teardrop,
    /// What the board says about all vias that do not say it themselves.
    Setting,
}

impl ObjectKind {
    pub const ALL: [Self; 9] = [
        Self::Setting,
        Self::Footprint,
        Self::Pad,
        Self::Track,
        Self::Arc,
        Self::Via,
        Self::Zone,
        Self::Keepout,
        Self::Teardrop,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Footprint => "footprint",
            Self::Pad => "pad",
            Self::Track => "track",
            Self::Arc => "arc",
            Self::Via => "via",
            Self::Zone => "zone",
            Self::Keepout => "keepout",
            Self::Teardrop => "teardrop",
            Self::Setting => "setting",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Added,
    Removed,
    Modified,
}

/// One object of a board. Positions are as KiCad shows them, with Y pointing down.
#[derive(Clone, Debug)]
pub struct Object {
    pub kind: ObjectKind,
    /// The reference of a footprint, `U1 pad 3` for a pad, and empty for the others.
    pub name: String,
    pub id: String,
    /// Where it is in nm, if it is at one point.
    pub at: Option<(i64, i64)>,
    /// The box around it in nm, with Y pointing up as on the drawn layers.
    pub bounds: Option<[i64; 4]>,
    /// What can change, by a name for each.
    fields: BTreeMap<&'static str, String>,
    pads: Vec<Object>,
}

/// One row of the list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Change {
    pub kind: ObjectKind,
    pub status: Status,
    /// The reference of a part, the part and number of a pad, and empty for the others.
    pub name: String,
    pub layers: String,
    pub net: String,
    /// In nm, as KiCad shows it. Where it is now, or was if it is gone.
    pub at: Option<(i64, i64)>,
    /// The boxes around the old and the new one, in nm and with Y pointing up.
    #[serde(skip)]
    pub bounds: [Option<[i64; 4]>; 2],
    pub old_id: Option<String>,
    pub new_id: Option<String>,
    /// What is different, before and after. Empty if the object is new or gone.
    pub fields: Vec<FieldChange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FieldChange {
    pub field: &'static str,
    /// Both are empty if the field is a shape that is too long to write.
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ObjectChanges {
    pub changes: Vec<Change>,
    /// Objects that are in both and the same.
    pub unchanged: usize,
}

impl Change {
    /// Whether the board is another one with this. A lock only keeps things in place in the editor.
    pub fn is_on_the_board(&self) -> bool {
        self.status != Status::Modified || self.fields.iter().any(|f| f.field != "locked")
    }

    /// One line: `~ R1 pad 2: net GND -> VCC`, or `+ via at 10, 20 on F.Cu, B.Cu (GND)`.
    pub fn line(&self) -> String {
        let sign = match self.status {
            Status::Added => '+',
            Status::Removed => '-',
            Status::Modified => '~',
        };
        let mut out = format!("{sign} ");
        if self.name.is_empty() {
            out += self.kind.name();
            if let Some((x, y)) = self.at {
                out += &format!(" at {}, {}", millimetres(x), millimetres(y));
            }
            if !self.layers.is_empty() {
                out += &format!(" on {}", self.layers);
            }
            if !self.net.is_empty() {
                out += &format!(" ({})", self.net);
            }
        } else {
            out += &self.name;
        }
        for (n, f) in self.fields.iter().enumerate() {
            out += if n == 0 { ": " } else { "; " };
            let or_none = |own: &str| {
                if own.is_empty() {
                    "none".into()
                } else {
                    own.to_string()
                }
            };
            out += &match (&*f.old, &*f.new) {
                ("", "") => format!("another {}", f.field),
                (old, new) => format!("{} {} -> {}", f.field, or_none(old), or_none(new)),
            };
        }
        out
    }
}

impl ObjectChanges {
    /// How many changes are more than a lock. See [`Change::is_on_the_board`].
    pub fn on_the_board(&self) -> usize {
        self.changes.iter().filter(|c| c.is_on_the_board()).count()
    }

    /// How many of each kind changed: `2 footprints, 1 pad, 14 tracks`. Empty if none did.
    pub fn totals(&self) -> String {
        let of = |kind: ObjectKind| match self.count_of(kind) {
            0 => None,
            1 => Some(format!("1 {}", kind.name())),
            n => Some(format!("{n} {}s", kind.name())),
        };
        ObjectKind::ALL
            .into_iter()
            .filter_map(of)
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn count(&self, status: Status) -> usize {
        self.changes.iter().filter(|c| c.status == status).count()
    }

    pub fn count_of(&self, kind: ObjectKind) -> usize {
        self.changes.iter().filter(|c| c.kind == kind).count()
    }
}

/// Reads the footprints with their pads, the tracks, vias and zones of a board.
///
/// # Errors
/// If one of them lacks a field that it needs, or a value makes no sense.
pub fn objects(board: &ParsedBoard) -> Result<Vec<Object>, Error> {
    // KiCad 10 has no table of nets, and names them where they are used.
    let mut nets = BTreeMap::new();
    for own in items(&board.root)
        .iter()
        .filter(|n| list_name(n) == Some("net"))
    {
        nets.insert(parse_i64(value(own, 1)?)?, short(word(own, 2), own)?);
    }
    let setup = field(&board.root, "setup");
    let mut usual = ViaRules::default();
    // Without a known version the board is not drawn either.
    let producer = crate::version_profile(board).map_or(u8::MAX, |p| p.producer_major);
    if crate::load::opens_vias(&board.root, producer) {
        for side in [" in front", " on the back"] {
            usual.0.insert(("covered by the mask", side), false);
        }
    }
    let vias = ViaRules::of(setup.map(items).unwrap_or_default(), &usual)?;
    let mut out = vec![Object {
        kind: ObjectKind::Setting,
        name: "vias of the board".into(),
        id: String::new(),
        at: None,
        bounds: None,
        fields: vias.fields(&ViaRules::default()),
        pads: Vec::new(),
    }];
    for node in board.root.as_list().unwrap_or_default() {
        out.push(match list_name(node) {
            Some("footprint") => footprint(node, &nets)?,
            Some("segment") => line(node, ObjectKind::Track, &nets)?,
            Some("arc") => line(node, ObjectKind::Arc, &nets)?,
            Some("via") => via(node, &nets, &vias)?,
            Some("zone") => zone(node, &nets)?,
            _ => continue,
        });
    }
    Ok(out)
}

fn items(node: &Node) -> &[Node] {
    node.as_list().unwrap_or_default()
}

fn field<'a>(node: &'a Node, name: &str) -> Option<&'a Node> {
    items(node).iter().find(|n| list_name(n) == Some(name))
}

fn need<'a>(node: &'a Node, name: &str) -> Result<&'a Node, Error> {
    field(node, name).ok_or_else(|| Error::MissingField {
        field: format!("{name} of {}", list_name(node).unwrap_or("record")),
        span: node.span,
    })
}

fn word(node: &Node, at: usize) -> &str {
    items(node).get(at).and_then(Node::text).unwrap_or_default()
}

/// The words of a field, such as the layers. Their order means nothing, and versions of KiCad write
/// them in different ones.
fn words(node: &Node, name: &str) -> String {
    let own = field(node, name).map(items).unwrap_or_default();
    let mut words: Vec<&str> = own.iter().skip(1).filter_map(Node::text).collect();
    words.sort_by_key(|w| (w.starts_with("B."), !w.starts_with("F."), *w));
    words.join(", ")
}

/// A length without zeros at its end.
pub fn millimetres(nm: i64) -> String {
    let sign = if nm < 0 { "-" } else { "" };
    let (whole, rest) = (nm.unsigned_abs() / 1_000_000, nm.unsigned_abs() % 1_000_000);
    let rest = format!("{rest:06}");
    match rest.trim_end_matches('0') {
        "" => format!("{sign}{whole}"),
        rest => format!("{sign}{whole}.{rest}"),
    }
}

fn length(node: &Node, at: usize) -> Result<String, Error> {
    Ok(millimetres(parse_mm_nm(value(node, at)?)?))
}

fn point(node: &Node, name: &str) -> Result<(i64, i64), Error> {
    let own = need(node, name)?;
    Ok((parse_mm_nm(value(own, 1)?)?, parse_mm_nm(value(own, 2)?)?))
}

/// The box around points of KiCad, `more` wider on each side.
fn around(points: impl IntoIterator<Item = (i64, i64)>, more: i64) -> Option<[i64; 4]> {
    let boxes = points.into_iter().map(|(x, y)| {
        let y = y.saturating_neg();
        [
            x.saturating_sub(more),
            y.saturating_sub(more),
            x.saturating_add(more),
            y.saturating_add(more),
        ]
    });
    boxes.reduce(both)
}

fn both(a: [i64; 4], b: [i64; 4]) -> [i64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn place((x, y): (i64, i64)) -> String {
    format!("{}, {}", millimetres(x), millimetres(y))
}

/// Turns are the same after a whole one, and KiCad writes none as nothing at all.
fn turn(at: &Node) -> Result<f64, Error> {
    let own = items(at).get(3).filter(|n| n.as_list().is_none());
    let own = own.filter(|n| n.text() != Some("unlocked"));
    let turn = own
        .map(parse_f64)
        .transpose()?
        .unwrap_or(0.0)
        .rem_euclid(360.0);
    // As exact as KiCad writes it.
    Ok((turn * 1e6).round() / 1e6 % 360.0)
}

fn net(node: &Node, nets: &BTreeMap<i64, String>) -> Result<String, Error> {
    let Some(own) = field(node, "net") else {
        return Ok(String::new());
    };
    // Pads have the number and the name, tracks only the number, and KiCad 10 only the name.
    if let Some(name) = items(own).get(2).and_then(Node::text) {
        return short(name, own);
    }
    let word = word(own, 1);
    let known = word.parse().ok().and_then(|n: i64| nets.get(&n));
    short(known.map_or(word, String::as_str), own)
}

fn id(node: &Node) -> String {
    let own = field(node, "uuid").or(field(node, "tstamp"));
    own.map(|n| word(n, 1).to_owned()).unwrap_or_default()
}

fn is_locked(node: &Node) -> bool {
    let is_word = items(node).iter().any(|n| n.as_atom() == Some("locked"));
    is_word || field(node, "locked").is_some_and(|n| matches!(word(n, 1), "yes" | ""))
}

fn yes_or_no(is_so: bool) -> String {
    if is_so { "yes" } else { "no" }.into()
}

fn footprint(node: &Node, nets: &BTreeMap<i64, String>) -> Result<Object, Error> {
    let at = point(node, "at")?;
    let own_turn = turn(need(node, "at")?)?;
    // KiCad 7 has the reference in a text, and later ones in a property.
    let reference = items(node).iter().find(|n| match list_name(n) {
        Some("property") => word(n, 1) == "Reference",
        Some("fp_text") => word(n, 1) == "reference",
        _ => false,
    });
    let name = reference.map(|n| short(word(n, 2), n)).transpose()?;
    let name = name.unwrap_or_default();
    let mut out = Object {
        kind: ObjectKind::Footprint,
        id: id(node),
        at: Some(at),
        bounds: around([at], 0),
        fields: BTreeMap::from([
            ("reference", name.clone()),
            ("footprint", word(node, 1).to_owned()),
            ("position", place(at)),
            ("rotation", format!("{own_turn}")),
            ("side", words(node, "layer")),
            ("locked", yes_or_no(is_locked(node))),
            ("attributes", words(node, "attr")),
        ]),
        pads: Vec::new(),
        name,
    };
    for own in items(node).iter().filter(|n| list_name(n) == Some("pad")) {
        let mut pad = pad(own, &out.name, own_turn, nets)?;
        // Its place is given from the middle of the part, which can be turned.
        let (x, y) = point(own, "at")?;
        let size = need(own, "size")?;
        let (w, h) = (parse_mm_nm(value(size, 1)?)?, parse_mm_nm(value(size, 2)?)?);
        let (sin, cos) = own_turn.to_radians().sin_cos();
        let (x, y) = (x as f64, y as f64);
        let middle = (
            at.0.saturating_add((x * cos + y * sin) as i64),
            at.1.saturating_add((y * cos - x * sin) as i64),
        );
        // Turned in any way it fits in this.
        let half = (w as f64).hypot(h as f64) / 2.0;
        pad.bounds = around([middle], half as i64);
        out.bounds = [out.bounds, pad.bounds].into_iter().flatten().reduce(both);
        out.pads.push(pad);
    }
    for own in items(node).iter().filter(|n| list_name(n) == Some("zone")) {
        let mut zone = zone(own, nets)?;
        zone.name = format!("{} {}", out.name, zone.kind.name()).trim().into();
        out.pads.push(zone);
    }
    Ok(out)
}

fn pad(
    node: &Node,
    part: &str,
    part_turn: f64,
    nets: &BTreeMap<i64, String>,
) -> Result<Object, Error> {
    let at = point(node, "at")?;
    // The file has the turn on the board, and a part that is turned is not a change of its pads.
    let own_turn = (turn(need(node, "at")?)? - part_turn).rem_euclid(360.0);
    let own_turn = (own_turn * 1e6).round() / 1e6 % 360.0;
    let size = need(node, "size")?;
    let mut fields = BTreeMap::from([
        ("type", word(node, 2).to_owned()),
        ("shape", word(node, 3).to_owned()),
        ("position in the part", place(at)),
        ("rotation in the part", format!("{own_turn}")),
        (
            "size",
            format!("{} x {}", length(size, 1)?, length(size, 2)?),
        ),
        ("layers", words(node, "layers")),
        ("net", net(node, nets)?),
        // KiCad 9 and later drop the number of a hole without copper, as nothing connects to it.
        (
            "number",
            match word(node, 2) {
                "np_thru_hole" => String::new(),
                _ => short(word(node, 1), node)?,
            },
        ),
    ]);
    add_unused(node, &mut fields);
    // These are compared as they are written, if they are there.
    for (name, field_name) in [
        ("drill", "drill"),
        ("corner radius", "roundrect_rratio"),
        ("cut corners", "chamfer"),
        ("size of the cut", "chamfer_ratio"),
        ("slant", "rect_delta"),
        ("custom shape", "primitives"),
        ("anchor", "options"),
        ("mask margin", "solder_mask_margin"),
        ("paste margin", "solder_paste_margin"),
        ("paste ratio", "solder_paste_margin_ratio"),
        ("clearance", "clearance"),
        ("zone connection", "zone_connect"),
        ("layers with another shape", "padstack"),
        ("property", "property"),
        ("mask", "tenting"),
        ("gap of the spokes", "thermal_gap"),
        // KiCad 7 has another name for it.
        ("width of the spokes", "thermal_width"),
        ("width of the spokes", "thermal_bridge_width"),
        ("angle of the spokes", "thermal_bridge_angle"),
        ("length in the part", "die_length"),
        ("delay in the part", "die_delay"),
    ] {
        if let Some(own) = field(node, field_name) {
            let own = written(own);
            // Without a slant KiCad 9 leaves it out.
            if field_name == "rect_delta" && own == "0 0" {
                continue;
            }
            fields.insert(name, own);
        }
    }
    let number = &short(word(node, 1), node)?[..];
    Ok(Object {
        kind: ObjectKind::Pad,
        name: match (part, number) {
            ("", number) => format!("pad {number}"),
            (part, "") => format!("{part}, pad without a number"),
            (part, number) => format!("{part} pad {number}"),
        },
        id: id(node),
        at: None,
        bounds: None,
        fields,
        pads: Vec::new(),
    })
}

/// What a field has, as text. A long one is told by its length and a sum over it.
fn written(node: &Node) -> String {
    let mut out = Written::default();
    out.add_items(node);
    out.finish()
}

/// Text that is not kept if it is long. The sum is SHA-256, as two that are different must never
/// look the same.
#[derive(Default)]
struct Written {
    head: String,
    length: usize,
    sum: Sha256,
}

impl Written {
    /// What is still written out.
    const MOST: usize = 80;

    fn push(&mut self, text: &str) {
        self.length += text.len();
        self.sum.update(text.as_bytes());
        if self.length <= Self::MOST {
            self.head.push_str(text);
        }
    }

    fn add_items(&mut self, node: &Node) {
        // KiCad 10 writes out that islands are taken away, which older ones do without a word.
        let is_usual = |n: &&Node| list_name(n) != Some("island_removal_mode") || word(n, 1) != "0";
        for (n, own) in items(node).iter().skip(1).filter(is_usual).enumerate() {
            if n > 0 {
                self.push(" ");
            }
            self.add(own);
        }
    }

    fn add(&mut self, node: &Node) {
        if let Some(text) = node.text() {
            // A number is the same however many zeros it ends with. One that is far too large or
            // small for a board is not written with all its digits.
            match parse_f64(node) {
                Ok(0.0) => self.push("0"),
                Ok(n) if (1e-9..1e12).contains(&n.abs()) => self.push(&format!("{n}")),
                Ok(n) => self.push(&format!("{n:e}")),
                Err(_) => self.push(text),
            }
            return;
        }
        // KiCad 7 and later ones have other words for the same.
        if let [name, own] = items(node) {
            let word = match own.as_atom() {
                Some("solid" | "yes") => "yes",
                Some("none" | "no") => "no",
                _ => "",
            };
            if name.as_atom() == Some("fill") && !word.is_empty() {
                self.push("(fill ");
                self.push(word);
                return self.push(")");
            }
        }
        self.push("(");
        for (n, own) in items(node).iter().enumerate() {
            if n > 0 {
                self.push(" ");
            }
            self.add(own);
        }
        self.push(")");
    }

    fn finish(self) -> String {
        if self.length <= Self::MOST {
            return self.head;
        }
        let sum = self.sum.finalize();
        let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        format!("{} characters, {sum}", self.length)
    }
}

/// The names of nets and parts are kept with every object that has them, so a longer one is
/// refused.
const LONGEST_NAME: usize = 1_000;

fn short(name: &str, node: &Node) -> Result<String, Error> {
    match name.len() <= LONGEST_NAME {
        true => Ok(name.into()),
        false => Err(Error::LimitExceeded {
            limit: LimitKind::StringLength,
            span: node.span,
        }),
    }
}

fn line(node: &Node, kind: ObjectKind, nets: &BTreeMap<i64, String>) -> Result<Object, Error> {
    let (from, to) = (point(node, "start")?, point(node, "end")?);
    // Which end KiCad calls the start does not matter.
    let (from, to) = (from.min(to), from.max(to));
    let layer = field(node, "layer").map(|_| "layer").unwrap_or("layers");
    let mut fields = BTreeMap::from([
        ("start", place(from)),
        ("end", place(to)),
        ("width", length(need(node, "width")?, 1)?),
        ("layer", words(node, layer)),
        ("net", net(node, nets)?),
        ("locked", yes_or_no(is_locked(node))),
    ]);
    let mut points = vec![from, to];
    if kind == ObjectKind::Arc {
        let middle = point(node, "mid")?;
        fields.insert("middle", place(middle));
        points.push(middle);
    }
    let bounds = around(points, parse_mm_nm(value(need(node, "width")?, 1)?)? / 2);
    Ok(Object {
        kind,
        name: String::new(),
        id: id(node),
        at: Some(from),
        bounds,
        fields,
        pads: Vec::new(),
    })
}

/// What is done to vias besides the hole and its copper: `None` for a side is what the board says.
#[derive(Clone, Debug, Default, PartialEq)]
struct ViaRules(BTreeMap<(&'static str, &'static str), bool>);

impl ViaRules {
    const NAMES: [(&'static str, &'static str); 4] = [
        ("covering", "covered"),
        ("plugging", "plugged"),
        ("capping", "capped"),
        ("filling", "filled"),
    ];

    /// Reads them from a via or from the setup of the board. KiCad 10 writes `none` for what the
    /// board says, and KiCad 9 leaves it out.
    fn of(own: &[Node], board: &Self) -> Result<Self, Error> {
        let mut out = board.clone();
        let (front, back) = crate::draw::covers(own)?;
        for (side, answer) in [(" in front", front), (" on the back", back)] {
            if let Some(answer) = answer {
                out.0.insert(("covered by the mask", side), answer);
            }
        }
        for (name, said) in Self::NAMES {
            let Some(node) = crate::optional_node(own, name)? else {
                continue;
            };
            for word in &items(node)[1..] {
                let (side, word) = match list_name(word) {
                    Some("front") => (" in front", value(word, 1)?),
                    Some("back") => (" on the back", value(word, 1)?),
                    Some(_) => return Err(invalid(name, node.span)),
                    None => ("", word),
                };
                match word.text() {
                    Some("yes") => out.0.insert((said, side), true),
                    Some("no") => out.0.insert((said, side), false),
                    Some("none") => None,
                    _ => return Err(invalid(name, node.span)),
                };
            }
        }
        Ok(out)
    }

    /// Those that are not as in `usual`. The mask covers vias, and nothing else is done to them,
    /// if nobody says so.
    fn fields(&self, usual: &Self) -> BTreeMap<&'static str, String> {
        let of = |rules: &Self, key: &(&'static str, &'static str)| -> bool {
            let is_mask = key.0 == "covered by the mask";
            rules.0.get(key).copied().unwrap_or(is_mask)
        };
        let mut out: BTreeMap<&'static str, String> = BTreeMap::new();
        for key in self.0.keys().filter(|key| of(self, key) != of(usual, key)) {
            let said = out.entry(key.0).or_default();
            if !said.is_empty() {
                said.push_str(", ");
            }
            said.push_str(&(yes_or_no(of(self, key)) + key.1));
        }
        out
    }
}

/// Whether a setting is there and does not say no. KiCad 7 has some without a word, which means
/// yes.
fn is_set(node: &Node, name: &str) -> bool {
    field(node, name).is_some_and(|n| word(n, 1) != "no")
}

/// Newer versions of KiCad write out a no, and older ones nothing.
fn add_unused(node: &Node, fields: &mut BTreeMap<&'static str, String>) {
    if is_set(node, "remove_unused_layers") {
        fields.insert("unused layers removed", "yes".into());
    }
    if is_set(node, "keep_end_layers") {
        fields.insert("end layers kept", "yes".into());
    }
}

fn via(node: &Node, nets: &BTreeMap<i64, String>, board: &ViaRules) -> Result<Object, Error> {
    let at = point(node, "at")?;
    let sort = items(node).iter().skip(1).filter_map(Node::as_atom);
    let sort: Vec<&str> = sort.filter(|w| *w != "locked").collect();
    let mut fields = BTreeMap::from([
        ("position", place(at)),
        ("size", length(need(node, "size")?, 1)?),
        ("drill", length(need(node, "drill")?, 1)?),
        ("layers", words(node, "layers")),
        ("net", net(node, nets)?),
        (
            "type",
            if sort.is_empty() {
                "through".into()
            } else {
                sort.join(" ")
            },
        ),
        ("locked", yes_or_no(is_locked(node))),
    ]);
    let own = ViaRules::of(items(node), board)?;
    fields.append(&mut own.fields(board));
    add_unused(node, &mut fields);
    if let Some(own) = field(node, "padstack") {
        fields.insert("layers with another shape", written(own));
    }
    Ok(Object {
        kind: ObjectKind::Via,
        name: String::new(),
        id: id(node),
        at: Some(at),
        bounds: around([at], parse_mm_nm(value(need(node, "size")?, 1)?)? / 2),
        fields,
        pads: Vec::new(),
    })
}

fn zone(node: &Node, nets: &BTreeMap<i64, String>) -> Result<Object, Error> {
    let is_free = field(node, "keepout").is_some();
    let layer = field(node, "layer").map(|_| "layer").unwrap_or("layers");
    let name = |name: &str| field(node, name).map(written).unwrap_or_default();
    let mut corner = None;
    let mut bounds = None;
    let mut border = Written::default();
    // The border and the fill are long, so they are told by a sum over them.
    let mut fill = Written::default();
    for own in items(node) {
        match list_name(own) {
            Some("polygon") => {
                let points = field(own, "pts").map(items).unwrap_or_default();
                let first = points.iter().find(|n| list_name(n) == Some("xy"));
                if corner.is_none() {
                    corner = first
                        .map(|n| Ok((parse_mm_nm(value(n, 1)?)?, parse_mm_nm(value(n, 2)?)?)))
                        .transpose()?;
                }
                for own in points.iter().filter(|n| list_name(n) == Some("xy")) {
                    let at = (parse_mm_nm(value(own, 1)?)?, parse_mm_nm(value(own, 2)?)?);
                    bounds = [bounds, around([at], 0)].into_iter().flatten().reduce(both);
                }
                border.add(own);
            }
            Some("filled_polygon") => fill.add(own),
            _ => {}
        }
    }
    let shape = |own: Written| match own.length {
        0 => "none".to_string(),
        _ => own.finish(),
    };
    let mut fields = BTreeMap::from([
        ("name", name("name")),
        ("layers", words(node, layer)),
        (
            "net",
            match field(node, "net_name") {
                Some(own) => short(word(own, 1), own)?,
                None => net(node, nets)?,
            },
        ),
        ("priority", name("priority")),
        ("border", shape(border)),
        ("locked", yes_or_no(is_locked(node))),
    ]);
    if is_free {
        fields.insert("kept free of", name("keepout"));
    } else {
        fields.insert("clearance to pads", name("connect_pads"));
        fields.insert("least width", name("min_thickness"));
        fields.insert("fill settings", name("fill"));
        fields.insert("saved fill", shape(fill));
    }
    if fields["layers"].is_empty() {
        return Err(invalid("layers of a zone", node.span));
    }
    Ok(Object {
        kind: match field(node, "attr").and_then(|a| field(a, "teardrop")) {
            _ if is_free => ObjectKind::Keepout,
            Some(_) => ObjectKind::Teardrop,
            None => ObjectKind::Zone,
        },
        name: String::new(),
        id: id(node),
        at: corner,
        bounds,
        fields,
        pads: Vec::new(),
    })
}

/// Pairs the objects of two boards and lists those that are not the same.
pub fn compare_objects(old: &[Object], new: &[Object]) -> ObjectChanges {
    let mut out = ObjectChanges::default();
    let of = |all: &'_ [Object], kind| -> Vec<usize> {
        (0..all.len()).filter(|n| all[*n].kind == kind).collect()
    };
    for kind in ObjectKind::ALL {
        let (a, b) = (of(old, kind), of(new, kind));
        let a: Vec<&Object> = a.into_iter().map(|n| &old[n]).collect();
        let b: Vec<&Object> = b.into_iter().map(|n| &new[n]).collect();
        let before = out.unchanged;
        pair_up(&a, &b, &mut out);
        // Every board has it, and nobody drew it.
        if kind == ObjectKind::Setting {
            out.unchanged = before;
        }
    }
    out.changes.sort_by(|a, b| {
        let key = |c: &Change| {
            (
                c.kind,
                natural(&c.name),
                c.layers.clone(),
                c.at,
                c.status,
                c.old_id.clone(),
                c.new_id.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    out
}

/// `C2` before `C10`.
fn natural(name: &str) -> Vec<(String, u64)> {
    let mut out = vec![(String::new(), 0_u64)];
    let mut is_number = false;
    for c in name.chars() {
        let last = out.len() - 1;
        match c.to_digit(10) {
            Some(digit) => {
                out[last].1 = out[last]
                    .1
                    .saturating_mul(10)
                    .saturating_add(u64::from(digit));
                is_number = true;
            }
            None => {
                if is_number {
                    out.push((String::new(), 0));
                    is_number = false;
                }
                let last = out.len() - 1;
                out[last].0.push(c);
            }
        }
    }
    out
}

/// Pairs objects of one kind, by the surest way first.
fn pair_up(old: &[&Object], new: &[&Object], out: &mut ObjectChanges) {
    let shape = |o: &Object| -> String {
        let fields = o.fields.iter().filter(|(name, _)| **name != "net");
        fields.map(|(name, own)| format!("{name}={own};")).collect()
    };
    let known = |text: String| Some(text).filter(|t| !t.is_empty());
    let same_name = |o: &Object| known(o.name.clone());
    let same_id = |o: &Object| known(o.id.clone());
    type Key<'a> = &'a dyn Fn(&Object) -> Option<String>;
    let ways: [Key; 5] = [
        &|o| Some(format!("{}\n{}", same_name(o)?, same_id(o)?)),
        &same_name,
        &same_id,
        &|o| {
            Some(format!(
                "{}{}",
                shape(o),
                o.fields.get("net").map_or("", |n| n)
            ))
        },
        &|o| Some(shape(o)),
    ];
    let mut left: Vec<Option<&Object>> = old.iter().copied().map(Some).collect();
    let mut right: Vec<Option<&Object>> = new.iter().copied().map(Some).collect();
    for way in ways {
        let index = |all: &[Option<&Object>]| {
            let mut index: HashMap<String, Vec<usize>> = HashMap::new();
            for (n, object) in all.iter().enumerate() {
                if let Some(key) = object.and_then(way) {
                    index.entry(key).or_default().push(n);
                }
            }
            index
        };
        let (a, b) = (index(&left), index(&right));
        for (key, own) in &a {
            // Two of the same are no proof, unless they are the same in everything.
            let Some(others) = b.get(key) else { continue };
            let is_sure = own.len() == 1 && others.len() == 1;
            let is_all_the_same = || {
                let all = own.iter().filter_map(|n| left[*n]);
                let all = all.chain(others.iter().filter_map(|n| right[*n]));
                all.map(|o| &o.fields).collect::<HashSet<_>>().len() == 1
            };
            if !is_sure && !is_all_the_same() {
                continue;
            }
            for (n, m) in own.iter().zip(others) {
                if let (Some(a), Some(b)) = (left[*n].take(), right[*m].take()) {
                    differ(a, b, out);
                }
            }
        }
    }
    let one = |o: &Object, status| Change {
        kind: o.kind,
        status,
        name: o.name.clone(),
        layers: layers_of(o),
        net: o.fields.get("net").cloned().unwrap_or_default(),
        at: o.at,
        bounds: match status {
            Status::Added => [None, o.bounds],
            _ => [o.bounds, None],
        },
        old_id: known(o.id.clone()).filter(|_| status == Status::Removed),
        new_id: known(o.id.clone()).filter(|_| status == Status::Added),
        fields: Vec::new(),
    };
    // The pads of a part that is new or gone are not worth a row each.
    let gone = left.into_iter().flatten().map(|o| one(o, Status::Removed));
    let come = right.into_iter().flatten().map(|o| one(o, Status::Added));
    out.changes.extend(gone.chain(come));
}

fn layers_of(o: &Object) -> String {
    let names = ["layer", "layers", "side"];
    let own = names.iter().find_map(|name| o.fields.get(name));
    own.cloned().unwrap_or_default()
}

fn differ(old: &Object, new: &Object, out: &mut ObjectChanges) {
    let names: std::collections::BTreeSet<_> = old.fields.keys().chain(new.fields.keys()).collect();
    let none = String::new();
    let fields = names.into_iter().filter_map(|name| {
        let of = |o: &Object| o.fields.get(name).unwrap_or(&none).clone();
        let (a, b) = (of(old), of(new));
        // Nobody can read these, so only that they changed is said.
        let is_long = matches!(*name, "border" | "saved fill" | "custom shape");
        // One that was not there before, or is not any more, can be told.
        let is_none = |own: &str| own.is_empty() || own == "none";
        let is_one_gone = is_none(&a) != is_none(&b);
        let said = |own: String| match is_long {
            true if is_none(&own) => "none".to_string(),
            true if is_one_gone => "there".to_string(),
            true => String::new(),
            false => own,
        };
        (a != b).then(|| FieldChange {
            field: name,
            old: said(a),
            new: said(b),
        })
    });
    let fields: Vec<FieldChange> = fields.collect();
    if fields.is_empty() {
        out.unchanged += 1;
    } else {
        let id = |o: &Object| Some(o.id.clone()).filter(|id| !id.is_empty());
        out.changes.push(Change {
            kind: new.kind,
            status: Status::Modified,
            name: new.name.clone(),
            layers: layers_of(new),
            net: new.fields.get("net").cloned().unwrap_or_default(),
            at: new.at,
            bounds: [old.bounds, new.bounds],
            old_id: id(old),
            new_id: id(new),
            fields,
        });
    }
    // Pads are paired inside their part. With another reference their names are different.
    if new.kind == ObjectKind::Footprint {
        let renamed = |o: &Object, part: &Object| Object {
            name: o.name.strip_prefix(&part.name).unwrap_or(&o.name).into(),
            ..o.clone()
        };
        let a: Vec<Object> = old.pads.iter().map(|p| renamed(p, old)).collect();
        let b: Vec<Object> = new.pads.iter().map(|p| renamed(p, new)).collect();
        let mut own = ObjectChanges::default();
        pair_up(
            &a.iter().collect::<Vec<_>>(),
            &b.iter().collect::<Vec<_>>(),
            &mut own,
        );
        for change in &mut own.changes {
            change.name = format!("{}{}", new.name, change.name);
            change.at = new.at;
        }
        out.unchanged += own.unchanged;
        out.changes.append(&mut own.changes);
    }
}
