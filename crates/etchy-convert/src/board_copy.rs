//! The copy of a board that KiCad gets, and what its text depends on.
//!
//! A board can hold files, name others, and have text that KiCad fills in with the date
//! or the place of the file. The copy keeps what is drawn and nothing that would make
//! KiCad open or write another file.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ops::Range;

use etchy_core::{quantize_mm, Pt};
use etchy_kicad::{Node, NodeKind};
use serde_json::{json, Value};

use crate::board_plan::read_counted;
use crate::kicad::quoted;
use crate::refill::Teardrops;
use crate::sheets::{head, lists, value};
use crate::ConvertError;

/// A text with a variable, or the value of one, may be this long and have this many
/// brackets in brackets. KiCad fills in variables in variables, so a small file could
/// become a huge text there. More than this no design needs.
const MAX_TEXT: usize = 10_000;
const MAX_LEVELS: usize = 10;
/// What all text may come to at the most when KiCad fills in the variables.
const MAX_GROWN: usize = 200_000_000;
/// How far KiCad 10 follows variables in the values of others. KiCad 9 stops after 3.
const KICAD_LEVELS: u32 = 6;
/// What all names of files that are filled in may come to.
const MAX_FILLED: usize = 20_000_000;

/// A font inside a board, and all of them.
const MAX_FONT: u64 = 50_000_000;
const MAX_FONTS: u64 = 200_000_000;

fn bad<T>(what: impl Into<String>) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what.into()))
}

pub(crate) struct Copied {
    pub board: Vec<u8>,
    pub project: Option<Vec<u8>>,
    pub notes: Vec<String>,
    /// The same board for KiCad to fill its zones, see [`for_refill`].
    /// An error says why there is none.
    pub for_refill: Option<Result<(Vec<u8>, Teardrops), String>>,
}

/// The board and its project as KiCad is to read them. `name` is the board's file name.
/// Messages of errors continue the name of the board, as in [`crate::plan_board`].
///
/// What was written is read again, and is refused if anything in it is not what etchy
/// meant to write.
pub(crate) fn copy_board(
    bytes: &[u8],
    root: Node,
    project: Option<&Value>,
    name: &str,
    refill: bool,
) -> Result<Copied, ConvertError> {
    check_growth(&root, project)?;
    let fill = Fill {
        name,
        stem: name.rsplit_once('.').map_or(name, |(stem, _)| stem),
        left: Cell::new(MAX_FILLED),
        found: RefCell::default(),
    };
    let mut changes = Changes::default();
    changes.collect(&root, &fill)?;
    let project = project.map(|project| only_what_is_drawn(project, &fill));
    let found = fill.found.take();
    if let Some(why) = found.refused {
        return bad(why);
    }
    let notes = found.notes(&root);
    // Two of these for a large board are more than is needed.
    drop(root);

    // The places are in the order of the file, and none is inside another.
    let mut board = Vec::with_capacity(bytes.len());
    let mut from = 0;
    for (place, change) in &changes.list {
        board.extend_from_slice(&bytes[from..place.start]);
        change.write(&mut board);
        from = place.end;
    }
    board.extend_from_slice(&bytes[from..]);
    let root = changes.check(&board)?;
    let for_refill = refill.then(|| for_refill(&board, &root));
    Ok(Copied {
        board,
        project,
        notes,
        for_refill,
    })
}

/// The board with no copper in its zones, so that what is there afterwards is what KiCad
/// has just filled in. The outlines of teardrops become those of other zones: KiCad would
/// draw all teardrops again, and in other places with no copper to look at.
///
/// This leaves out whole items of a copy that was checked, so nothing can come in by it.
fn for_refill(board: &[u8], root: &Node) -> Result<(Vec<u8>, Teardrops), String> {
    let mut left_out = Vec::new();
    let mut teardrops = Teardrops::new();
    let mut wrong = None;
    let mut look = |item: &Node| {
        let parts =
            |name| lists(item, name).map(|part| part.span.start.offset..part.span.end.offset);
        match head(item) {
            Some("zone") => {
                left_out.extend(parts("filled_polygon"));
                let is_teardrop = |a: &&Node| lists(a, "teardrop").next().is_some();
                let kinds: Vec<&Node> = lists(item, "attr").filter(is_teardrop).collect();
                if !kinds.is_empty() {
                    for area in lists(item, "filled_polygon") {
                        let layer = value(area, "layer").or(value(item, "layer"));
                        let of_layer = teardrops.entry(layer.unwrap_or_default().into());
                        match corners(area) {
                            Ok(corners) => of_layer.or_default().shapes.push(vec![corners]),
                            Err(e) => wrong = Some(e),
                        }
                    }
                }
                left_out.extend(kinds.iter().map(|a| a.span.start.offset..a.span.end.offset));
            }
            Some("pad" | "via") => left_out.extend(parts("teardrops")),
            _ => {}
        }
    };
    for item in root.as_list().unwrap_or_default() {
        match head(item) {
            Some("footprint" | "module") => {
                item.as_list()
                    .unwrap_or_default()
                    .iter()
                    .for_each(&mut look);
            }
            _ => look(item),
        }
    }
    left_out.sort_by_key(|part| part.start);
    let mut out = Vec::with_capacity(board.len());
    let mut from = 0;
    for part in left_out {
        out.extend_from_slice(&board[from..part.start]);
        from = part.end;
    }
    out.extend_from_slice(&board[from..]);
    wrong.map_or(Ok((out, teardrops)), Err)
}

/// The corners of a filled area as they are in a plot, where Y points up.
fn corners(area: &Node) -> Result<Vec<Pt>, String> {
    let points = lists(area, "pts").flat_map(|p| p.as_list().unwrap_or_default().iter().skip(1));
    let corner = |xy: &Node| {
        let words = xy
            .as_list()
            .filter(|w| w.len() == 3 && head(xy) == Some("xy"))?;
        let nm = |at: usize| quantize_mm(words[at].text()?.parse().ok()?).ok();
        Some(Pt::new(nm(1)?, -nm(2)?))
    };
    let wrong = || {
        let line = area.span.start.line;
        format!("etchy can't read the corners of a teardrop's copper, at line {line}")
    };
    points.map(|xy| corner(xy).ok_or_else(wrong)).collect()
}

/// What is written in place of a part of the file. Text of the design is only ever in
/// here as itself, and [`Change::write`] is the only thing that writes it.
#[derive(Debug, PartialEq)]
enum Change {
    Nothing,
    Text(String),
    NoOutputFolder,
    Fonts(Vec<Font>),
}

/// A font to be kept.
#[derive(Clone, Debug, PartialEq)]
struct Font {
    number: usize,
    /// One of [`FONT_KINDS`].
    kind: &'static str,
    checksum: Hex,
    data: Base64,
}

const FONT_KINDS: [&str; 8] = ["ttf", "otf", "ttc", "otc", "woff", "woff2", "pfb", "pfa"];

/// Text that holds nothing but hexadecimal digits.
#[derive(Clone, Debug, PartialEq)]
struct Hex(String);

impl Hex {
    fn new(text: &str) -> Option<Self> {
        let good = text.bytes().all(|b| b.is_ascii_hexdigit());
        good.then(|| Self(text.into()))
    }
}

/// Text that holds nothing but Base64.
#[derive(Clone, Debug, PartialEq)]
struct Base64(String);

impl Base64 {
    /// From `(data |AAAA BBBB|)`, whose words must not be in quotes: in those anything
    /// can be written, also the end of the list and more after it.
    fn new(data: &Node) -> Option<Self> {
        let mut words = String::new();
        for word in data.as_list()?.iter().skip(1) {
            match &word.kind {
                NodeKind::Atom(word) => words.push_str(word),
                NodeKind::String(_) | NodeKind::List(_) => return None,
            }
        }
        let inside = words.strip_prefix('|')?.strip_suffix('|')?;
        let good = |b: u8| b.is_ascii_alphanumeric() || b"+/=".contains(&b);
        inside.bytes().all(good).then(|| Self(inside.into()))
    }
}

impl Font {
    fn name(&self) -> String {
        format!("etchy-f{}.{}", self.number, self.kind)
    }
}

/// The words and brackets in `(file (name N) (type font) (data D) (checksum C))`.
const NODES_OF_A_FONT: usize = 14;

impl Change {
    fn write(&self, out: &mut Vec<u8>) {
        let mut put = |text: &str| out.extend_from_slice(text.as_bytes());
        match self {
            Self::Nothing => {}
            Self::Text(text) => put(&quoted(text)),
            Self::NoOutputFolder => put("(outputdirectory \"\")"),
            Self::Fonts(fonts) => {
                put("(embedded_files");
                for font in fonts {
                    put(" (file (name ");
                    put(&quoted(&font.name()));
                    put(") (type font) (data |");
                    put(&font.data.0);
                    put("|) (checksum ");
                    put(&quoted(&font.checksum.0));
                    put("))");
                }
                put(")");
            }
        }
    }

    /// How many words and brackets this is.
    fn nodes(&self) -> usize {
        match self {
            Self::Nothing => 0,
            Self::Text(_) => 1,
            Self::NoOutputFolder => 3,
            Self::Fonts(fonts) => 2 + NODES_OF_A_FONT * fonts.len(),
        }
    }
}

/// Everything that is written differently in the copy.
#[derive(Default)]
struct Changes {
    list: Vec<(Range<usize>, Change)>,
    /// How many words and brackets the copy has.
    nodes: usize,
    fonts: usize,
    font_bytes: u64,
}

impl Changes {
    fn add(&mut self, node: &Node, change: Change) {
        self.nodes += change.nodes();
        let place = node.span.start.offset..node.span.end.offset;
        self.list.push((place, change));
    }

    fn collect(&mut self, node: &Node, fill: &Fill) -> Result<(), ConvertError> {
        if let Some(text) = node.text() {
            match fill.settle(text) {
                None => self.nodes += 1,
                Some(settled) => self.add(node, Change::Text(settled)),
            }
            return Ok(());
        }
        match head(node) {
            // KiCad plots no pictures, and for a plot it needs no 3D model.
            Some("model" | "image") => self.add(node, Change::Nothing),
            Some("embedded_files") => {
                let fonts = self.fonts_of(node)?;
                self.add(node, Change::Fonts(fonts));
            }
            Some("outputdirectory") => self.add(node, Change::NoOutputFolder),
            name => {
                self.nodes += 1;
                let children = node.as_list().unwrap_or_default();
                // KiCad names each plot after the user's name for the layer. Only the
                // table of the board has rows.
                let is_table = name == Some("layers");
                for child in children {
                    match child.as_list().filter(|_| is_table) {
                        Some(row) => {
                            self.nodes += 1;
                            for (at, word) in row.iter().enumerate() {
                                if at < 3 {
                                    self.collect(word, fill)?;
                                } else {
                                    self.add(word, Change::Nothing);
                                }
                            }
                        }
                        None => self.collect(child, fill)?,
                    }
                }
            }
        }
        Ok(())
    }

    /// The fonts of `(embedded_files (file ...))`. Files of other kinds are left out.
    /// KiCad writes each into a folder for that and takes part of the file's name from
    /// the board, so they get names that etchy makes up.
    fn fonts_of(&mut self, node: &Node) -> Result<Vec<Font>, ConvertError> {
        let mut fonts = Vec::new();
        for file in lists(node, "file").filter(|f| value(f, "type") == Some("font")) {
            let name = value(file, "name").unwrap_or_default();
            let wrong = |what: &str| bad(format!("has a font inside, {name}, {what}"));
            let kind = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            let kind = FONT_KINDS.iter().find(|k| kind.as_deref() == Some(**k));
            let Some(kind) = kind else {
                return wrong("that is not named like one");
            };
            let checksum = value(file, "checksum").and_then(Hex::new);
            let Some(checksum) = checksum.filter(|c| matches!(c.0.len(), 32 | 64)) else {
                return wrong("without a proper checksum");
            };
            let mut all = lists(file, "data");
            let data = match (all.next(), all.next()) {
                (Some(data), None) => Base64::new(data),
                _ => None,
            };
            let Some(data) = data else {
                return wrong("that etchy can't read");
            };
            match unpacked_size(&data.0) {
                Some(size @ 1..=MAX_FONT) => self.font_bytes += size,
                Some(_) => return wrong("that is too big or empty"),
                None => return wrong("that etchy can't read"),
            }
            if self.font_bytes > MAX_FONTS {
                return wrong("and all of them together are too big");
            }
            self.fonts += 1;
            fonts.push(Font {
                number: self.fonts,
                kind,
                checksum,
                data,
            });
        }
        Ok(fonts)
    }

    /// Reads the copy as KiCad will and looks for anything that etchy did not mean to
    /// write.
    fn check(&self, board: &[u8]) -> Result<Node, ConvertError> {
        let (root, nodes) = read_counted(board)?;
        let wrong = |what: &str| bad(format!("can't be copied safely: {what}"));
        if nodes != self.nodes {
            return wrong("the copy has more or less in it than it should");
        }
        let mut found = Vec::new();
        find_files(&root, &mut found);
        let meant = self.list.iter().filter_map(|(_, change)| match change {
            Change::Fonts(fonts) => Some(fonts),
            _ => None,
        });
        let meant: Vec<&Vec<Font>> = meant.collect();
        let mut meant = meant.into_iter();
        for node in found {
            let good = match head(node) {
                Some("outputdirectory") => {
                    let words = node.as_list().unwrap_or_default();
                    words.len() == 2 && words[1].text() == Some("")
                }
                Some("embedded_files") => meant.next().is_some_and(|f| are_fonts(node, f)),
                Some("layers") => {
                    let rows = node.as_list().unwrap_or_default().iter();
                    let mut rows = rows.filter_map(Node::as_list);
                    rows.all(|row| row.len() == 3)
                }
                _ => false,
            };
            if !good {
                return wrong(&format!(
                    "the copy still has a \"{}\" in it",
                    head(node).unwrap_or_default()
                ));
            }
        }
        match meant.next() {
            Some(_) => wrong("the copy lacks a font"),
            None => Ok(root),
        }
    }
}

/// Every item that names a file or holds one, or that KiCad names files after.
fn find_files<'a>(node: &'a Node, found: &mut Vec<&'a Node>) {
    match head(node) {
        Some(
            "model" | "image" | "embedded_files" | "file" | "data" | "outputdirectory" | "layers",
        ) => found.push(node),
        _ => {
            for child in node.as_list().unwrap_or_default() {
                find_files(child, found);
            }
        }
    }
}

/// Whether a list of files has exactly these fonts, each with nothing else to it.
fn are_fonts(node: &Node, fonts: &[Font]) -> bool {
    let files = node.as_list().unwrap_or_default();
    let is = |file: &Node, font: &Font| {
        let parts = file.as_list().unwrap_or_default();
        let data =
            |n: &Node| head(n) == Some("data") && Base64::new(n).as_ref() == Some(&font.data);
        let pair = |n: &Node, name: &str, text: &str| {
            let words = n.as_list().unwrap_or_default();
            head(n) == Some(name) && words.len() == 2 && words[1].text() == Some(text)
        };
        parts.len() == 5
            && head(file) == Some("file")
            && pair(&parts[1], "name", &font.name())
            && pair(&parts[2], "type", "font")
            && data(&parts[3])
            && pair(&parts[4], "checksum", &font.checksum.0)
    };
    files.len() == fonts.len() + 1 && files.iter().skip(1).zip(fonts).all(|(file, f)| is(file, f))
}

/// The settings of a project that can change what is plotted: the text variables, and
/// those that the board and its design rules use. Everything else is left out, such as the
/// names of drawing sheets, libraries and output folders.
fn only_what_is_drawn(project: &Value, fill: &Fill) -> Vec<u8> {
    let mut copy = json!({});
    if project["meta"]["version"].is_u64() {
        copy["meta"] = json!({ "version": project["meta"]["version"] });
    }
    let settings = &project["board"]["design_settings"];
    if settings.is_object() {
        copy["board"] = json!({ "design_settings": settings });
    }
    for name in [
        "net_settings",
        "component_class_settings",
        "tuning_profiles",
    ] {
        if project[name].is_object() {
            copy[name] = project[name].clone();
        }
    }
    let variables = project["text_variables"].as_object().into_iter().flatten();
    let variables = variables.filter_map(|(name, text)| {
        let text = text.as_str()?;
        fill.check_value(text);
        let text = fill.settle(text).unwrap_or_else(|| text.into());
        Some((name.clone(), Value::from(text)))
    });
    copy["text_variables"] = Value::Object(variables.collect());
    copy.to_string().into_bytes()
}

/// The size a Zstandard file says it unpacks to. It is in the first few bytes.
fn unpacked_size(base64: &str) -> Option<u64> {
    let mut bytes = Vec::new();
    for four in base64.as_bytes().as_chunks::<4>().0.iter().take(6) {
        let mut bits = 0u32;
        for b in four {
            let value = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => 0,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        bytes.extend_from_slice(&bits.to_be_bytes()[1..]);
    }
    let rest = bytes.strip_prefix(&[0x28, 0xb5, 0x2f, 0xfd])?;
    let (&descriptor, rest) = rest.split_first()?;
    let single = descriptor & 0x20 != 0;
    let skip = usize::from(!single) + [0, 1, 2, 4][usize::from(descriptor & 3)];
    let length = match descriptor >> 6 {
        0 if single => 1,
        0 => return None,
        1 => 2,
        2 => 4,
        _ => 8,
    };
    let field = rest.get(skip..skip + length)?;
    let size = field.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b));
    size.checked_add(if length == 2 { 256 } else { 0 })
}

/// Text variables whose value is not in the design. KiCad gets their names in their place,
/// so that both sides draw the same.
const FROM_OUTSIDE: [&str; 6] = [
    "FILEPATH",
    "CURRENT_DATE",
    "CURRENT_TIME_HH_MM_SS",
    "CURRENT_TIME_LOCALE",
    "VCSHASH",
    "VCSSHORTHASH",
];
/// Those that KiCad takes from the name of the file, which is another in the copy.
const FROM_NAME: [&str; 2] = ["FILENAME", "PROJECTNAME"];
/// What a calculation of KiCad 10, `@{...}`, can take from outside.
const CALCULATED: [&str; 4] = ["today", "now", "random", "vcs"];

/// Fills in the few things that would differ on the two sides for no reason in the design.
/// All other variables are left to KiCad.
struct Fill<'a> {
    name: &'a str,
    stem: &'a str,
    /// How much may still be written in place of variables.
    left: Cell<usize>,
    found: RefCell<Found>,
}

/// What there is to say about the texts.
#[derive(Default)]
struct Found {
    /// Variables that were filled in.
    filled: BTreeSet<&'static str>,
    /// A text that can have the date or the place of the copy in it when KiCad draws it.
    unsettled: Option<String>,
    /// A text shows the name of a layer.
    layer: bool,
    refused: Option<String>,
}

impl Fill<'_> {
    /// The text to write instead, if there is one: for plain characters with variables
    /// among them, of which some are from outside.
    fn settle(&self, text: &str) -> Option<String> {
        let has_variable = text.contains("${") || text.contains("@{");
        if !has_variable && !text.contains("{dollar}") && !text.contains("{brace}") {
            return None;
        }
        self.check_value(text);
        let mut found = self.found.borrow_mut();
        found.layer |= text.contains("LAYER");
        let Some(filled) = self.fill_in(text, &mut found.filled) else {
            let lower = text.to_ascii_lowercase();
            let is_named = FROM_OUTSIDE
                .iter()
                .chain(&FROM_NAME)
                .any(|n| text.contains(n));
            let is_calculated = text.contains("@{") && CALCULATED.iter().any(|n| lower.contains(n));
            if is_named || is_calculated || has_open_name(text) {
                found.unsettled.get_or_insert_with(|| start_of(text));
            }
            return None;
        };
        (filled != text).then_some(filled)
    }

    /// Nothing if the text has any bracket that is not one of a plain `${NAME}`.
    fn fill_in(&self, text: &str, names: &mut BTreeSet<&'static str>) -> Option<String> {
        let odd = |text: &str| text.contains(['{', '}', '\\', '$', '@']);
        if odd(self.name) {
            return None;
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("${") {
            let (name, after) = after.split_once('}')?;
            if odd(before) || odd(name) {
                return None;
            }
            out.push_str(before);
            let known = FROM_OUTSIDE
                .iter()
                .chain(&FROM_NAME)
                .find(|n| name.ends_with(**n));
            // `${U1:FILEPATH}` can be a field of U1.
            if known.is_some_and(|n| *n != name) {
                return None;
            }
            let value = match name {
                "FILENAME" => self.name,
                "PROJECTNAME" => self.stem,
                name => name,
            };
            match known {
                Some(known) => {
                    names.insert(known);
                    let left = self.left.get().saturating_sub(value.len());
                    self.left.set(left);
                    if left > 0 {
                        out.push_str(value);
                    }
                }
                None => out.push_str(&format!("${{{name}}}")),
            }
            rest = after;
        }
        if odd(rest) {
            return None;
        }
        out.push_str(rest);
        Some(out)
    }

    /// Refuses what could become a huge text in KiCad.
    fn check_value(&self, text: &str) {
        let (mut open, mut most) = (0i32, 0);
        for byte in text.bytes() {
            open += i32::from(byte == b'{') - i32::from(byte == b'}' && open > 0);
            most = most.max(open);
        }
        let too_big = text.len() > MAX_TEXT || most > MAX_LEVELS as i32;
        if too_big || self.left.get() == 0 {
            let mut found = self.found.borrow_mut();
            found.refused.get_or_insert_with(|| {
                format!(
                    "has text that could become more than etchy reads when its variables are \
                     filled in: \"{}\"",
                    start_of(text)
                )
            });
        }
    }
}

/// Refuses a small file that could become a huge text in KiCad. This is only a rough guard:
/// one text through values with the most variables that any has, down to the longest string
/// anywhere, and all variables of the board once.
fn check_growth(root: &Node, project: Option<&Value>) -> Result<(), ConvertError> {
    let signs = ["${", "@{", "{dollar}", "{brace}"];
    let count = |text: &str| -> usize { signs.iter().map(|s| text.matches(s).count()).sum() };
    let (mut longest, mut most, mut uses) = (0usize, 1usize, 0usize);
    let mut see = |text: &str, can_be_value: bool| {
        let count = if text.contains('{') { count(text) } else { 0 };
        longest = longest.max(text.len());
        uses += count;
        if can_be_value {
            most = most.max(count);
        }
    };
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        let children = node.as_list().unwrap_or_default();
        // KiCad has no way to name the text of these. Old files have the reference and the
        // value of a part in `fp_text` too.
        let is_drawn = match head(node) {
            Some("gr_text" | "gr_text_box" | "fp_text_box") => true,
            Some("fp_text") => children.get(1).and_then(Node::text) == Some("user"),
            _ => false,
        };
        for text in children.iter().filter_map(Node::text) {
            see(text, !is_drawn);
        }
        if head(node) != Some("embedded_files") {
            nodes.extend(children.iter().filter(|n| n.as_list().is_some()));
        }
    }
    let mut values: Vec<&Value> = project.into_iter().collect();
    while let Some(value) = values.pop() {
        see(value.as_str().unwrap_or_default(), true);
        values.extend(value.as_array().into_iter().flatten());
        for (key, value) in value.as_object().into_iter().flatten() {
            see(key, true);
            values.push(value);
        }
    }
    let one = longest.saturating_mul(most.saturating_pow(KICAD_LEVELS));
    match one.max(longest.saturating_mul(uses)) <= MAX_GROWN {
        true => Ok(()),
        false => {
            bad("has text that KiCad could make more than 200 MB of when it fills in the variables")
        }
    }
}

/// Whether a `${` has another in it, or no end, so that its name comes from elsewhere.
fn has_open_name(text: &str) -> bool {
    let mut parts = text.split("${");
    let first = parts.next().unwrap_or_default();
    !first.contains("@{") && parts.any(|part| !part.contains('}'))
}

fn start_of(text: &str) -> String {
    text.chars().take(40).collect()
}

impl Found {
    fn notes(&self, root: &Node) -> Vec<String> {
        let mut notes = Vec::new();
        let named = |of: &[&str]| {
            let names = self.filled.iter().filter(|n| of.contains(n));
            names.map(|n| format!("${{{n}}}")).collect::<Vec<_>>()
        };
        let outside = named(&FROM_OUTSIDE);
        if !outside.is_empty() {
            notes.push(format!(
                "text of the board uses {}, which is not part of the design; its name is drawn \
                 in its place, so a change of its value does not show",
                outside.join(", ")
            ));
        }
        let names = named(&FROM_NAME);
        if !names.is_empty() {
            notes.push(format!(
                "text of the board uses {}, so it changes with the name of the file",
                names.join(", ")
            ));
        }
        if let Some(text) = &self.unsettled {
            notes.push(format!(
                "the text \"{text}\" can have the date, or the name and place of etchy's copy \
                 in it, so a difference there may not be real, and one in the name of the file \
                 may not show"
            ));
        }
        if self.layer {
            notes.extend(renamed_layers(root));
        }
        notes
    }
}

/// The copy has no user's names for layers, which text can show.
fn renamed_layers(root: &Node) -> Option<String> {
    let rows = lists(root, "layers").flat_map(|t| t.as_list().unwrap_or_default());
    let renamed = rows.filter_map(|row| {
        let own = row.as_list()?.get(1)?.text()?;
        let user = row.as_list()?.get(3)?.text()?;
        let usual = [
            own.to_string(),
            own.replace(".SilkS", ".Silkscreen"),
            own.replace(".Adhes", ".Adhesive"),
            own.replace(".CrtYd", ".Courtyard"),
            format!("User.{}", own.replace(".User", "")),
            "User.Drawings".into(),
            "User.Comments".into(),
        ];
        (!usual.iter().any(|name| name == user)).then(|| format!("{own} ({user})"))
    });
    let renamed: Vec<String> = renamed.collect();
    (!renamed.is_empty()).then(|| {
        format!(
            "text on the board uses ${{LAYER}}, and etchy draws KiCad's own names of the layers \
             and not the names given to them: {}",
            renamed.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_plan::read_tree;

    const START: &str = "(kicad_pcb (version 20241229)";

    fn copy(body: &str, project: Option<Value>) -> Result<(String, String, Vec<String>), String> {
        let text = format!("{START} {body})");
        let root = read_tree(text.as_bytes()).map_err(|e| e.to_string())?;
        let copied = copy_board(
            text.as_bytes(),
            root,
            project.as_ref(),
            "my.v1.kicad_pcb",
            false,
        );
        let copied = copied.map_err(|e| e.to_string())?;
        let board = String::from_utf8(copied.board).unwrap();
        read_tree(board.as_bytes()).unwrap();
        let project = String::from_utf8(copied.project.unwrap_or_default()).unwrap();
        let body = board.strip_prefix(START).unwrap();
        let body = body.strip_suffix(')').unwrap().trim().to_string();
        Ok((body, project, copied.notes))
    }

    #[test]
    fn a_plain_board_is_copied_as_it_is() {
        let body = r#"(gr_text "a \"b\" $x {y}" (layer "F.SilkS")) (segment (layer "F.Cu"))"#;
        assert_eq!(copy(body, None).unwrap().0, body);
    }

    #[test]
    fn what_leads_to_other_files_is_left_out() {
        let body = r#"(layers (0 "F.Cu" signal "../../up") (2 "B.Cu" signal))
            (setup (pcbplotparams (viasonmask no) (outputdirectory "/etc/")))
            (footprint "x" (model "//server/share/x.step" (offset (xyz 0 0 0))) (pad "1"))
            (image (at 0 0) (data "iVBO"))
            (embedded_files (file (name "../x.step") (type model) (data |AA==|)))"#;
        let expected = r#"(layers (0 "F.Cu" signal ) (2 "B.Cu" signal))
            (setup (pcbplotparams (viasonmask no) (outputdirectory "")))
            (footprint "x"  (pad "1"))
            |
            (embedded_files)"#;
        assert_eq!(copy(body, None).unwrap().0, expected.replace('|', ""));
    }

    /// Base64 of the start of a packed file of this many bytes.
    fn packed(size: u32) -> String {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut bytes = vec![0x28, 0xb5, 0x2f, 0xfd, 0xa0];
        bytes.extend(size.to_le_bytes());
        bytes.extend([1, 0, 0]);
        let letters = bytes.chunks(3).flat_map(|b| {
            let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
            [18, 12, 6, 0].map(|by| char::from(LETTERS[(n >> by & 63) as usize]))
        });
        letters.collect()
    }

    #[test]
    fn only_proper_fonts_are_kept() {
        let hash = "0123456789ABCDEF0123456789ABCDEF";
        let font = |name: &str, size: u32, hash: &str| {
            let data = packed(size);
            copy(
                &format!(
                    "(embedded_files (file (name \"{name}\") (type font) (data |{data}|) \
                     (checksum \"{hash}\")))"
                ),
                None,
            )
        };
        let (board, ..) = font("a/../My Font.TTF", 1000, hash).unwrap();
        assert!(board.contains("(name \"etchy-f1.ttf\")"), "{board}");
        assert!(board.contains(&packed(1000)) && board.contains(hash));
        assert!(!board.contains("My Font"));
        for (name, size, hash) in [
            ("x.sh", 1000, hash),
            ("x.ttf/../../y", 1000, hash),
            ("x", 1000, hash),
            ("x.ttf", 0, hash),
            ("x.ttf", 900_000_000, hash),
            ("x.ttf", 1000, "../../../../x"),
            ("x.ttf", 1000, ""),
        ] {
            assert!(font(name, size, hash).is_err(), "{name} {size} {hash}");
        }
        // Without data KiCad would write an empty file of that name.
        let empty = "(embedded_files (file (name \"x.ttf\") (type font) (checksum \"00\")))";
        assert!(copy(empty, None).is_err());
    }

    /// Text in quotes can hold `|)` and whole lists after it. None of it may come into the
    /// copy as anything but text.
    #[test]
    fn data_can_not_add_to_the_copy() {
        let hash = "0123456789ABCDEF0123456789ABCDEF";
        let good = packed(1000);
        let more = r#"|) (checksum \"00\")) (file (name \"/etc/x.kicad_wks\") (type worksheet) (data |AAAA"#;
        let file = |data: &str| {
            format!(
                "(embedded_files (file (name \"x.ttf\") (type font) (data {data}) \
                 (checksum \"{hash}\")))"
            )
        };
        assert!(copy(&file(&format!("|{good}|")), None).is_ok());
        // KiCad breaks long lines.
        let (start, end) = good.split_at(8);
        assert!(copy(&file(&format!("|{start}\n\t\t{end}|")), None).is_ok());
        for data in [
            format!("\"{good}{more}\""),
            format!("\"|{good}|\""),
            format!("|{good}| \"{more}\""),
            format!("|{good}| (x)"),
            format!("|{good}| x"),
            format!("|{good}| |{good}|"),
            format!("|{good}|) (data |{good}|"),
            good.clone(),
        ] {
            assert!(copy(&file(&data), None).is_err(), "{data}");
        }
        // The same in every other text that is written.
        let evil = r#"\") (model \"/etc/x\") (x \"${FILENAME}"#;
        let (board, ..) = copy(&format!("(gr_text \"{evil}\")"), None).unwrap();
        let root = read_tree(format!("{START} {board})").as_bytes()).unwrap();
        let item = &root.as_list().unwrap()[2];
        assert_eq!(
            item.as_list().unwrap()[1].text(),
            Some("\") (model \"/etc/x\") (x \"my.v1.kicad_pcb")
        );
    }

    /// The second look, on copies that the first did not make right.
    #[test]
    fn a_copy_with_something_else_in_it_is_refused() {
        let hash = "0123456789ABCDEF0123456789ABCDEF";
        let body = format!(
            "(layers (0 \"F.Cu\" signal)) (setup (pcbplotparams (outputdirectory \"\"))) \
             (embedded_files (file (name \"etchy-f1.ttf\") (type font) (data |{}|) \
             (checksum \"{hash}\"))) (net 1 \"a\")",
            packed(1000)
        );
        let text = format!("{START} {body})");
        let root = read_tree(text.as_bytes()).unwrap();
        let fill = Fill {
            name: "x",
            stem: "x",
            left: Cell::new(100),
            found: RefCell::default(),
        };
        let mut changes = Changes::default();
        changes.collect(&root, &fill).unwrap();
        changes.check(text.as_bytes()).unwrap();
        let edits = [
            ("(net 1 \"a\")", "(net 1 \"a\") (net 2 \"b\")"),
            ("(net 1 \"a\")", ""),
            // These have as many words as before.
            ("(net 1 \"a\")", "(model 1 \"/etc/x\")"),
            ("(net 1 \"a\")", "(image 1 \"/etc/x\")"),
            ("(net 1 \"a\")", "(file 1 \"/etc/x\")"),
            ("(outputdirectory \"\")", "(outputdirectory \"/etc\")"),
            ("etchy-f1.ttf", "../x.ttf"),
            ("(type font)", "(type model)"),
            (hash, "../../x"),
            ("|KLUv", "|AAAA"),
            ("(embedded_files", "(embedded_x"),
        ];
        for (from, to) in edits {
            assert!(text.contains(from), "{from}");
            let edited = text.replacen(from, to, 1);
            assert!(changes.check(edited.as_bytes()).is_err(), "{to}");
        }
    }

    #[test]
    fn sizes_of_packed_files_are_read() {
        assert_eq!(unpacked_size(&packed(123_456)), Some(123_456));
        assert_eq!(unpacked_size("KLUv/SAY"), Some(24));
        assert_eq!(unpacked_size("KLUv/Q=="), None);
        assert_eq!(unpacked_size("AAAAAAAAAAAA"), None);
    }

    #[test]
    fn only_plain_names_from_outside_are_filled_in() {
        for (given, want, note) in [
            ("a ${FILENAME} b", "a my.v1.kicad_pcb b", "${FILENAME}"),
            ("${PROJECTNAME}", "my.v1", "${PROJECTNAME}"),
            ("${FILEPATH}", "FILEPATH", "${FILEPATH}"),
            (
                "${REV} ${CURRENT_DATE}",
                "${REV} CURRENT_DATE",
                "${CURRENT_DATE}",
            ),
            ("${VCSHASH}x", "VCSHASHx", "${VCSHASH}"),
            // KiCad gets all others as they are.
            ("${REVISION}", "", ""),
            ("${J1:UNIT(${ROW})}", "", "may not be real"),
            ("${${A}}", "", "may not be real"),
            ("${A}{${B}", "", ""),
            ("@{1+1}", "", ""),
            ("{slash}{dollar}{brace}REVISION}", "", ""),
            ("}{x", "", ""),
            // With a warning if etchy's copy or the date can be in it.
            ("${U1:FILEPATH}", "", "may not be real"),
            ("${${FILENAME}}", "", "may not be real"),
            ("{dollar}{brace}FILEPATH}", "", "may not be real"),
            ("~{RST} ${FILEPATH}", "", "may not be real"),
            ("${A}{FILEPATH}", "", "may not be real"),
            ("a ${FILEPATH", "", "may not be real"),
            ("${A", "", "may not be real"),
            ("${FILE${A}}", "", "may not be real"),
            ("@{f(today())}", "", "may not be real"),
            ("<<<ESC_DOLLAR:FILEPATH} ${A}", "", "may not be real"),
        ] {
            let want = if want.is_empty() { given } else { want };
            for body in [
                format!("(gr_text \"{given}\" (layer \"F.SilkS\"))"),
                format!("(title_block (title \"{given}\"))"),
            ] {
                let (board, _, notes) = copy(&body, None).unwrap();
                assert!(board.contains(&format!("\"{want}\"")), "{given}: {board}");
                assert_eq!(
                    notes.len(),
                    usize::from(!note.is_empty()),
                    "{given}: {notes:?}"
                );
                assert!(notes.join("").contains(note), "{given}: {notes:?}");
            }
            let project = json!({ "text_variables": { "A": given } });
            let project = copy("", Some(project)).unwrap().1;
            assert!(
                project.contains(&format!("\"{want}\"")),
                "{given}: {project}"
            );
        }
    }

    /// A `#` can start a comment, and KiCad and etchy have to agree where. Boards have it in
    /// quotes only, and etchy writes no word without them.
    #[test]
    fn a_hash_is_only_read_in_quotes() {
        let (board, ..) = copy(
            r##"(net 1 "/CS#") (net 2 "# x") (gr_text "${FILENAME}#")"##,
            None,
        )
        .unwrap();
        assert!(
            board.contains(r##"(net 1 "/CS#") (net 2 "# x")"##),
            "{board}"
        );
        assert!(board.contains(r##""my.v1.kicad_pcb#""##), "{board}");
        for bad in ["(net 1 /CS#)", "(net 1 #C)", "\n# (net 2 x)\n(net 1 y)"] {
            assert!(copy(bad, None).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_copy_for_a_refill_has_no_copper_in_its_zones() {
        let area = r#"(filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 1 0) (xy 1 1)))"#;
        let zone =
            |more: &str| format!("(zone (net 1) {more} (polygon (pts (xy 0 0))) {area} {area})");
        let settings = "(teardrops (enabled yes))";
        let text = format!(
            "{START} (gr_text \"(filled_polygon\") {} {} (via (at 1 1) {settings}) \
             (footprint \"f\" (attr smd) (pad \"1\" smd rect {settings}) {}))",
            zone(""),
            zone("(attr (teardrop (type padvia)))"),
            zone("(attr (other))"),
        );
        let root = read_tree(text.as_bytes()).unwrap();
        let copied = copy_board(text.as_bytes(), root, None, "x", true).unwrap();
        assert_eq!(copied.board, text.as_bytes());
        let want = text.replace(area, "").replace(settings, "");
        let want = want.replace("(attr (teardrop (type padvia)))", "");
        let (board, teardrops) = copied.for_refill.unwrap().unwrap();
        assert_eq!(String::from_utf8(board).unwrap(), want);
        // Both areas of the one zone that is a teardrop.
        let corners = [(0, 0), (1_000_000, 0), (1_000_000, -1_000_000)];
        let shape = vec![corners.map(|(x, y)| Pt::new(x, y)).to_vec()];
        assert_eq!(teardrops["F.Cu"].shapes, [shape.clone(), shape]);
        assert_eq!(teardrops.len(), 1);

        for bad in [
            "(xy 1)",
            "(xy 1 x)",
            "(xy 1 nan)",
            "(xy 1 1e300)",
            "(arc 1 1)",
            "7",
        ] {
            let bad = area.replace("(xy 1 0)", bad);
            // Of other zones nothing is read.
            for (kind, is_ok) in [("(attr (teardrop (type padvia)))", false), ("", true)] {
                let zone = format!("(zone (net 1) {kind} (polygon (pts (xy 0 0))) {bad})");
                let text = format!("{START} {zone})");
                let root = read_tree(text.as_bytes()).unwrap();
                let copied = copy_board(text.as_bytes(), root, None, "x", true).unwrap();
                assert_eq!(copied.for_refill.unwrap().is_ok(), is_ok, "{bad}");
            }
        }
    }

    #[test]
    fn a_name_for_a_layer_in_text_is_said() {
        let notes = |name: &str| {
            let table = format!("(layers (5 \"F.SilkS\" user \"{name}\"))");
            let text = r#"(gr_text "${LAYER}" (layer "F.SilkS"))"#;
            copy(&format!("{table} {text}"), None).unwrap().2
        };
        assert!(notes("Legend")[0].contains("F.SilkS (Legend)"));
        assert_eq!(notes("F.Silkscreen"), [""; 0]);
    }

    #[test]
    fn text_that_could_grow_without_end_is_refused() {
        let start = std::time::Instant::now();
        let text = |t: &str| format!("(gr_text \"{t}\" (layer \"F.SilkS\"))");
        let value = |a: &str| copy("", Some(json!({ "text_variables": { "A": a } })));
        assert!(copy(&text(&"${A}".repeat(2_000)), None).is_ok());
        assert!(copy(&text(&"${A}".repeat(3_000)), None).is_err());
        assert!(value(&"x".repeat(10_000)).is_ok());
        assert!(value(&"x".repeat(10_001)).is_err());
        let deep = |n: usize| format!("{}A{}", "${".repeat(n), "}".repeat(n));
        assert!(copy(&text(&deep(10)), None).is_ok());
        assert!(copy(&text(&deep(11)), None).is_err());
        assert!(value(&deep(11)).is_err());
        assert!(copy(&text(&"{brace}".repeat(1_000_000)), None).is_err());
        // Long text without variables is as long in KiCad.
        assert!(copy(&text(&"x".repeat(1_000_000)), None).is_ok());
        // The name of the file in place of a variable, very many times.
        let many = text(&"${FILENAME}".repeat(900)).repeat(2_000);
        assert!(copy(&many, None).is_err());
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn text_that_kicad_could_make_huge_is_refused() {
        let start = std::time::Instant::now();
        let field = |name: &str, text: &str| {
            format!("(footprint \"f\" (property \"{name}\" \"{text}\" (hide yes))) ")
        };
        let text = "(gr_text \"${A}\" (layer \"F.SilkS\")) ";
        // Each holds the next so many times.
        let chain = |times: usize, last: usize| {
            json!({ "text_variables": {
                "A": "${B}".repeat(times),
                "B": "${C}".repeat(times),
                "C": "x".repeat(last),
            }})
        };
        assert!(copy(text, Some(chain(2, 10))).is_ok());
        assert!(copy(text, Some(chain(100, 10_000))).is_err());
        // The same with fields, which are named after their part.
        let fields = field("A", &"${U1:B}".repeat(400)) + &field("B", &"${U1:C}".repeat(400));
        assert!(copy(&(fields + &field("C", &"x".repeat(9_000)) + text), None).is_err());
        // Cells of a table that name each other.
        let cell = |next: &str| format!("(table_cell \"{}\") ", next.repeat(100));
        let cells = cell("${CELL(0,1)}") + &cell("${CELL(1,0)}") + &cell("x");
        assert!(copy(&format!("(table (cells {cells}))"), None).is_err());
        // A huge plain value, once and many times.
        let huge = field("A", &"x".repeat(1_000_000));
        assert!(copy(&(huge.clone() + text), None).is_ok());
        assert!(copy(&(huge.clone() + &text.repeat(400)), None).is_err());
        // Whatever the name is that it could have.
        for hidden in [
            format!(
                "(title_block (rev \"{0}\")) (property \"REVISION\" \"x\")",
                "x".repeat(1_000_000)
            ),
            format!(
                "(footprint \"f\" (fp_text value \"{0}\"))",
                "x".repeat(1_000_000)
            ),
        ] {
            let text = text.replace("${A}", "${REVISION}").repeat(400);
            assert!(copy(&(hidden + &text), None).is_err());
        }
        let class = json!({ "net_settings": { "classes": [{ "name": "x".repeat(1_000_000) }] } });
        assert!(copy(&text.repeat(400), Some(class)).is_err());
        // By a name that etchy does not know, or behind KiCad's signs.
        for other in ["${WHAT}", "{dollar}{brace}A}", "@{A}"] {
            let text = text.replace("${A}", other);
            assert!(
                copy(&(huge.clone() + &text.repeat(400)), None).is_err(),
                "{other}"
            );
        }
        // A large board: many parts with their reference drawn, one with a long description,
        // and a title with several variables.
        let parts = field("Description", &"x".repeat(20_000))
            + &r#"(footprint "f" (fp_text user "${REFERENCE}" (layer "F.Fab")))"#.repeat(5_000);
        let title = r#"(title_block (comment 1 "${TITLE} ${REVISION} ${COMPANY}"))"#;
        assert!(copy(&(parts + title), None).is_ok());
        // Long notes on a board, and what a usual title or part has.
        let usual = "(gr_text \"${TITLE} ${REVISION} ${COMPANY} ${ISSUE_DATE}\") ".repeat(20)
            + &field("Note", "${VALUE} ${REFERENCE}").repeat(50);
        let usual = usual + &"(fp_text user \"${A} ${B} ${C} ${D} ${E} ${F}\") ".repeat(20);
        let notes = format!("(gr_text_box \"{}\") ", "x".repeat(5_000));
        assert!(copy(&(notes + &usual), None).is_ok());
        // One that holds itself.
        let own = json!({ "text_variables": { "A": "${A}" } });
        assert!(copy(&text.repeat(100), Some(own)).is_ok());
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn a_project_keeps_what_is_drawn_and_no_file() {
        let project = json!({
            "meta": { "version": 3, "filename": "x.kicad_pro" },
            "board": {
                "design_settings": { "rules": { "min_clearance": 0.1 } },
                "3dviewports": ["x"],
            },
            "net_settings": { "classes": [] },
            "pcbnew": { "page_layout_descr_file": "//server/share/x.kicad_wks" },
            "schematic": { "page_layout_descr_file": "x" },
            "cvpcb": { "equivalence_files": ["x"] },
            "text_variables": { "REV": "2", "P": "${FILEPATH}", "N": 3 },
        });
        let copied = copy("", Some(project)).unwrap().1;
        let copied: Value = serde_json::from_str(&copied).unwrap();
        assert_eq!(
            copied,
            json!({
                "meta": { "version": 3 },
                "board": { "design_settings": { "rules": { "min_clearance": 0.1 } } },
                "net_settings": { "classes": [] },
                "text_variables": { "REV": "2", "P": "FILEPATH" },
            })
        );
    }
}
