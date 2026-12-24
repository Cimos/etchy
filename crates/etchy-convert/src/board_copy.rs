//! The copy of a board that KiCad gets, and what its text depends on.
//!
//! A board can hold files, name others, and have text that KiCad fills in with the date
//! or the place of the file. The copy keeps what is drawn and nothing that would make
//! KiCad open or write another file.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use etchy_kicad::{Node, NodeKind};
use serde_json::{json, Value};

use crate::board_plan::{is_set, read_counted};
use crate::kicad::quoted;
use crate::sheets::{head, lists, value};
use crate::text_values::{Meaning, World};
use crate::ConvertError;

/// What one text may come to with its variables filled in, and all of them together.
const MAX_TEXT: usize = 1_000_000;
const MAX_ALL_TEXT: usize = 20_000_000;
/// KiCad follows variables in variables this far, or less.
const MAX_LEVELS: usize = 10;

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
    pub named: Vec<NamedText>,
}

/// Text that etchy has KiCad draw as it is written, as in `$(A) #1a2b3c4d`, because KiCad
/// could make a variable out of what it fills in. The number stands for all the values it
/// uses, so a change of one shows in the plot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NamedText {
    pub layer: String,
    pub text: String,
    /// Where it is, as the file has it.
    pub at: String,
    /// The reference of the footprint that it belongs to.
    pub owner: String,
    pub meaning: Meaning,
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
    plotted: &[String],
) -> Result<Copied, ConvertError> {
    let mut fill = Fill {
        name,
        stem: name.rsplit_once('.').map_or(name, |(stem, _)| stem),
        left: Cell::new(MAX_ALL_TEXT),
        refused: RefCell::default(),
        odd: Odd::default(),
        kept: RefCell::default(),
        world: World::read(&root, project, name),
        named: RefCell::default(),
        plotted,
    };
    let texts = Texts::read(&root, project, plotted, &fill);
    fill.odd = texts.odd(&root, project, &fill);
    texts.check_size()?;
    let mut changes = Changes::default();
    changes.collect(&root, &fill, &Around::default())?;
    let project = project.map(|project| only_what_is_drawn(project, &fill));
    if fill.left.get() == 0 {
        return bad("uses the name of its file so often that etchy does not read it");
    }
    if let Some(why) = fill.refused.take() {
        return bad(why);
    }
    let named = fill.named.take();
    let mut notes = texts.notes(&root, &named);
    notes.extend(notes_of(&named));
    // Two of these for a large board are more than is needed.
    drop((root, texts));

    // The places are in the order of the file, and none is inside another.
    let mut board = Vec::with_capacity(bytes.len());
    let mut from = 0;
    for (place, change) in &changes.list {
        board.extend_from_slice(&bytes[from..place.start]);
        change.write(&mut board);
        from = place.end;
    }
    board.extend_from_slice(&bytes[from..]);
    // What KiCad will read has to pass, not what etchy was given.
    let root = changes.check(&board)?;
    let written: Option<Value> = match &project {
        Some(bytes) => serde_json::from_slice(bytes).ok(),
        None => None,
    };
    let texts = Texts::read(&root, written.as_ref(), plotted, &fill);
    texts.check_size()?;
    let values = written
        .iter()
        .filter_map(|p| p["text_variables"].as_object());
    let mut values = values.flatten().filter_map(|(_, text)| text.as_str());
    if !values.all(|text| fill.is_kept(text)) || !are_kept(&root, &fill) {
        return bad(
            "can't be copied safely: the copy has a variable that etchy did not leave in it",
        );
    }
    Ok(Copied {
        board,
        project,
        notes,
        named,
    })
}

/// What to say about texts that are drawn as they are written.
fn notes_of(named: &[NamedText]) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(first) = named.first() {
        notes.push(format!(
            "text on the board uses a variable in a variable, or one whose value has a $, @ or \
             bracket in it: \"{}\" on {}; it is drawn as it is written, with a number that \
             stands for its values",
            start_of(&first.text),
            first.layer
        ));
    }
    let unknown = named.iter().filter(|n| !n.meaning.unknown.is_empty());
    let lines: BTreeSet<String> = unknown
        .map(|n| {
            let names = n.meaning.unknown.iter().take(3).map(|name| start_of(name));
            format!(
                "the text \"{}\" on {} can't be compared for certain, as etchy does not know \
                 what this stands for: {}",
                start_of(&n.text),
                n.layer,
                names.collect::<Vec<_>>().join(", ")
            )
        })
        .take(20)
        .collect();
    notes.extend(lines);
    notes
}

/// Whether each text with a variable in the copy is one that etchy decided to leave.
fn are_kept(node: &Node, fill: &Fill) -> bool {
    match node.text() {
        Some(text) => fill.is_kept(text),
        None => {
            let mut children = node.as_list().unwrap_or_default().iter();
            children.all(|child| are_kept(child, fill))
        }
    }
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

/// Where a part of the file is.
#[derive(Clone, Default)]
struct Around {
    signs: Signs,
    footprint: Option<usize>,
    /// The layer and place of the item that has this one in it.
    layer: String,
    at: String,
    /// It is text that KiCad draws, on a layer that is plotted or not.
    is_drawn: bool,
}

impl Around {
    /// For the parts of an item, if that makes a difference to them.
    fn inside(&self, node: &Node, fill: &Fill) -> Option<Self> {
        let mut new = self.clone();
        match head(node)? {
            "title_block" => new.signs = Signs::Keep,
            "footprint" | "module" => {
                new.footprint = fill.world.footprint_at(node.span.start.offset);
            }
            "dimension" | "table" | "barcode" => {}
            _ => return None,
        }
        new.place(node);
        Some(new)
    }

    /// Which part of an item is the text it shows, and what there is to know about that.
    fn drawn_part(&self, node: &Node, _fill: &Fill) -> Option<(usize, Self)> {
        let part = match head(node)? {
            "property" | "fp_text" => 2,
            "gr_text" | "gr_text_box" | "fp_text_box" | "table_cell" => 1,
            // `(barcode (text "x"))`
            "text" => 1,
            _ => return None,
        };
        let mut new = self.clone();
        new.place(node);
        let hidden =
            is_set(node, "hide") || lists(node, "effects").any(|effects| is_set(effects, "hide"));
        new.is_drawn = !hidden;
        Some((part, new))
    }

    fn place(&mut self, node: &Node) {
        if let Some(layer) = value(node, "layer") {
            self.layer = layer.into();
        }
        if let Some(at) = lists(node, "at").chain(lists(node, "start")).next() {
            // Written in one way, whichever KiCad wrote it.
            let numbers = at.as_list().unwrap_or_default().iter().skip(1);
            let numbers = numbers.filter_map(|n| n.text()?.parse::<f64>().ok());
            for number in numbers {
                self.at.push_str(&format!("{number} "));
            }
        }
    }
}

impl Changes {
    fn add(&mut self, node: &Node, change: Change) {
        self.nodes += change.nodes();
        let place = node.span.start.offset..node.span.end.offset;
        self.list.push((place, change));
    }

    fn collect(&mut self, node: &Node, fill: &Fill, around: &Around) -> Result<(), ConvertError> {
        if let Some(text) = node.text() {
            let settled = fill.settle(text, around);
            if settled == text {
                self.nodes += 1;
            } else {
                self.add(node, Change::Text(settled));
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
                let inside = around.inside(node, fill);
                let around = inside.as_ref().unwrap_or(around);
                let drawn = around.drawn_part(node, fill);
                for (at, child) in children.iter().enumerate() {
                    if let Some((_, around)) = drawn.as_ref().filter(|(part, _)| *part == at) {
                        self.collect(child, fill, around)?;
                        continue;
                    }
                    match child.as_list().filter(|_| is_table) {
                        Some(row) => {
                            self.nodes += 1;
                            for (at, word) in row.iter().enumerate() {
                                if at < 3 {
                                    self.collect(word, fill, around)?;
                                } else {
                                    self.add(word, Change::Nothing);
                                }
                            }
                        }
                        None => self.collect(child, fill, around)?,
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
        let around = Around {
            signs: Signs::Keep,
            ..Around::default()
        };
        let text = fill.settle(text.as_str()?, &around);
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

/// Text variables whose value is not in the design.
pub(crate) const FROM_OUTSIDE: [&str; 6] = [
    "FILEPATH",
    "CURRENT_DATE",
    "CURRENT_TIME_HH_MM_SS",
    "CURRENT_TIME_LOCALE",
    "VCSHASH",
    "VCSSHORTHASH",
];
/// Those that KiCad takes from the name of the file, which is another in the copy.
const FROM_NAME: [&str; 2] = ["FILENAME", "PROJECTNAME"];

/// The same before KiCad's escapes are read.
fn may_have_variables(text: &str) -> bool {
    has_variables(text)
        || text.contains("{dollar}")
        || text.contains("{brace}")
        || text.contains(MARKER)
}

pub(crate) fn has_variables(text: &str) -> bool {
    text.contains("${") || text.contains("@{")
}

/// Whether a calculation of KiCad 10, `@{...}`, uses the date, chance or git.
pub(crate) fn uses_outside(calculation: &str) -> bool {
    let text = calculation.to_ascii_lowercase();
    ["today", "now", "random", "vcs"]
        .iter()
        .any(|name| text.contains(name))
}

/// The name a variable ends in: `VALUE` for `U1:VALUE`.
fn last_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// A `${...}` or `@{...}` in a text.
pub(crate) struct Variable<'a> {
    pub before: &'a str,
    pub kind: char,
    pub inside: &'a str,
    pub after: &'a str,
    /// KiCad takes all the rest as the name if there is no last bracket.
    pub closed: bool,
}

pub(crate) fn first_variable(text: &str) -> Option<Variable<'_>> {
    let mut start = None;
    let mut open = 0usize;
    let bytes = text.as_bytes();
    let variable = |from: usize, end: Option<usize>| Variable {
        before: &text[..from],
        kind: char::from(bytes[from]),
        inside: &text[from + 2..end.unwrap_or(text.len())],
        after: end.map_or("", |end| &text[end + 1..]),
        closed: end.is_some(),
    };
    for (at, byte) in bytes.iter().enumerate() {
        match (start, byte) {
            (None, b'$' | b'@') if bytes.get(at + 1) == Some(&b'{') => start = Some(at),
            (Some(_), b'{') => open += 1,
            (Some(from), b'}') => {
                open -= 1;
                if open == 0 {
                    return Some(variable(from, Some(at)));
                }
            }
            _ => {}
        }
    }
    start.map(|from| variable(from, None))
}

/// KiCad's signs for characters that have a meaning of their own, as `{slash}`.
const SIGNS: [(&str, &str); 14] = [
    ("dblquote", "\""),
    ("quote", "'"),
    ("lt", "<"),
    ("gt", ">"),
    ("backslash", "\\"),
    ("slash", "/"),
    ("bar", "|"),
    ("comma", ","),
    ("colon", ":"),
    ("space", " "),
    ("dollar", "$"),
    ("tab", "\t"),
    ("return", "\n"),
    ("brace", "{"),
];

/// Whether KiCad reads the signs in a text. In the text of an item it does, once. The
/// title block and the text variables of the project it takes as they are.
#[derive(Clone, Copy, Default, PartialEq)]
enum Signs {
    #[default]
    Read,
    Keep,
}

/// The start of what KiCad 10 writes for itself in place of `\\${` while it fills in a
/// text.
pub(crate) const MARKER: &str = "<<<ESC_";

/// Text as KiCad draws it: `{slash}` is `/` there, and `{dollar}{brace}X}` is `${X}`,
/// which it then fills in. Nothing if there are brackets in brackets beyond what etchy
/// follows.
pub(crate) fn unescaped(text: &str) -> Option<String> {
    unescaped_to(text, 0)
}

fn unescaped_to(text: &str, level: usize) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        if level > MAX_LEVELS {
            return None;
        }
        out.push_str(before);
        let mut open = 1;
        let end = after.bytes().position(|b| {
            open += i32::from(b == b'{') - i32::from(b == b'}');
            open == 0
        });
        let inside = &after[..end.unwrap_or(after.len())];
        // One of these before the bracket gives it another meaning.
        let is_kept = before.ends_with(['$', '~', '^', '_']) || end.is_none();
        let sign = SIGNS.iter().find(|(name, _)| *name == inside && !is_kept);
        match sign {
            Some((_, put)) => out.push_str(put),
            None => {
                out.push('{');
                out.push_str(&unescaped_to(inside, level + 1)?);
                if end.is_some() {
                    out.push('}');
                }
            }
        }
        rest = end.map_or("", |end| &after[end + 1..]);
    }
    out.push_str(rest);
    Some(out)
}

/// Text that KiCad reads as the given one.
fn escaped(text: &str) -> Option<String> {
    let mut out = text.to_string();
    if unescaped(text)? != text {
        // The last one is in what is written here, and no text with it gets this far.
        for (name, _) in SIGNS.iter().filter(|(name, _)| *name != "brace") {
            out = out.replace(&format!("{{{name}}}"), &format!("{{brace}}{name}}}"));
        }
    }
    (unescaped(&out)? == text).then_some(out)
}

/// Fills in what KiCad would take from the computer and not from the design.
struct Fill<'a> {
    name: &'a str,
    stem: &'a str,
    /// How much may still be written in place of variables. A short one in a small file
    /// can stand for a long name, and be there very many times.
    left: Cell<usize>,
    /// Why the board can't be copied, if there is a text that etchy can't settle.
    refused: RefCell<Option<String>>,
    odd: Odd,
    /// Every text with a variable that is left in the copy, as it is written there.
    kept: RefCell<HashSet<String>>,
    /// What variables stand for.
    world: World,
    /// The texts that are drawn as they are written, on plotted layers.
    named: RefCell<Vec<NamedText>>,
    plotted: &'a [String],
}

/// Variables that KiCad could make other variables of.
#[derive(Default)]
struct Odd {
    /// The names, in small letters, of those with a value that has a `$`, `@` or bracket.
    names: HashSet<String>,
    /// A net, pin or sheet has one, which a text can use by many names.
    others: bool,
    /// The names of those whose values are all known.
    known: HashSet<String>,
}

/// Text in which KiCad finds no variable, but a reader does.
fn as_written(text: &str) -> String {
    let text = text.replace('{', "(").replace('}', ")");
    text.replace(MARKER, "<< ESC_")
}

/// Whether text that is put in a text could become a part of a variable there.
pub(crate) fn is_odd(value: &str) -> bool {
    value.contains(['$', '@', '{', '}']) || value.contains(MARKER)
}

impl Fill<'_> {
    /// The date, the time, a path and git's state become their own names, which are the
    /// same on both sides. The name of the file is filled in as it is.
    fn settle(&self, text: &str, around: &Around) -> String {
        if !may_have_variables(text) {
            return text.into();
        }
        let settled = self.settled(text, around);
        if let Some(settled) = settled.as_ref().filter(|t| may_have_variables(t)) {
            self.kept.borrow_mut().insert(settled.clone());
        }
        settled.unwrap_or_else(|| {
            self.refused.borrow_mut().get_or_insert_with(|| {
                format!(
                    "has text with KiCad's signs for brackets in a way that etchy can't be \
                     sure of: \"{}\"",
                    start_of(text)
                )
            });
            text.into()
        })
    }

    /// Nothing if KiCad could read something else than what is checked here.
    fn settled(&self, text: &str, around: &Around) -> Option<String> {
        let shown = match around.signs {
            Signs::Read => unescaped(text)?,
            Signs::Keep => text.into(),
        };
        let has_signs = |text: &str| text.contains("{dollar}") || text.contains("{brace}");
        if has_signs(&shown) {
            return None;
        }
        let Some(settled) = self.filled(&shown) else {
            return Some(self.by_name(&shown, around));
        };
        // Text that stays the same is left as it was written.
        if settled == shown {
            return Some(text.into());
        }
        match around.signs {
            _ if has_signs(&settled) => None,
            Signs::Read => escaped(&settled),
            Signs::Keep => Some(settled),
        }
    }

    /// A text as it is written. If it is one that is drawn, with a number for its values.
    fn by_name(&self, shown: &str, around: &Around) -> String {
        let written = as_written(shown);
        if !around.is_drawn {
            return written;
        }
        let meaning = self.world.meaning(shown, around.footprint);
        let number = (meaning.mark ^ meaning.mark >> 32) as u32;
        if self.plotted.contains(&around.layer) {
            self.named.borrow_mut().push(NamedText {
                layer: around.layer.clone(),
                text: shown.into(),
                at: around.at.trim().into(),
                owner: self.world.reference(around.footprint).into(),
                meaning,
            });
        }
        format!("{written} #{number:08x}")
    }

    fn is_kept(&self, text: &str) -> bool {
        !may_have_variables(text) || self.kept.borrow().contains(text)
    }

    /// The text with what comes from outside filled in, or nothing if it has to be drawn
    /// as it is written.
    fn filled(&self, shown: &str) -> Option<String> {
        let settled = self.settle_to(shown, 0)?;
        let good = self.is_simple(&settled) && self.settle_to(&settled, 0)? == settled;
        good.then_some(settled)
    }

    /// Whether KiCad has nothing more to fill in once it has filled in each variable of
    /// the text: no name has a variable in it, no value has a part of one, and what is
    /// around them is none without them.
    fn is_simple(&self, text: &str) -> bool {
        self.rest_of(text, false)
            .is_some_and(|rest| !has_variables(&rest) && !rest.contains(MARKER))
    }

    /// A text without its variables, or nothing if one of them is not simple.
    fn rest_of(&self, text: &str, in_calculation: bool) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(found) = first_variable(rest) {
            let simple = match found.kind {
                '$' => !is_odd(found.inside) && !self.is_odd_name(found.inside),
                // A calculation can put its own text together.
                _ => {
                    !in_calculation
                        && self
                            .rest_of(found.inside, true)
                            .is_some_and(|rest| !is_odd(&rest))
                }
            };
            if !simple || !found.closed {
                return None;
            }
            out.push_str(found.before);
            rest = found.after;
        }
        out.push_str(rest);
        Some(out)
    }

    fn is_odd_name(&self, name: &str) -> bool {
        let name = last_name(name).to_ascii_lowercase();
        // The copy has only KiCad's own names of layers.
        self.odd.names.contains(&name)
            || self.odd.others && name != "layer" && !self.odd.known.contains(&name)
    }

    fn write(&self, out: &mut String, text: &str) {
        let left = self.left.get().saturating_sub(text.len());
        self.left.set(left);
        if left > 0 {
            out.push_str(text);
        }
    }

    fn settle_to(&self, text: &str, level: usize) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(found) = first_variable(rest) {
            if level > MAX_LEVELS {
                return None;
            }
            out.push_str(found.before);
            let inside = self.settle_to(found.inside, level + 1)?;
            let name = last_name(&inside);
            match found.kind {
                '$' if name == "FILENAME" => self.write(&mut out, self.name),
                '$' if name == "PROJECTNAME" => self.write(&mut out, self.stem),
                '$' if FROM_OUTSIDE.contains(&name) => out.push_str(name),
                '@' if uses_outside(&inside) => out.push_str(&inside),
                kind => {
                    out.extend([kind, '{']);
                    out.push_str(&inside);
                    if found.closed {
                        out.push('}');
                    }
                }
            }
            rest = found.after;
        }
        out.push_str(rest);
        Some(out)
    }
}

fn start_of(text: &str) -> String {
    text.chars().take(40).collect()
}

/// The texts of a board and what the variables in them can stand for.
struct Texts {
    /// Texts with variables, and whether they are on a layer that is plotted.
    shown: Vec<(String, bool)>,
    /// Everything that a name can stand for, in any part of the board.
    values: BTreeMap<String, BTreeSet<String>>,
}

impl Texts {
    fn read(root: &Node, project: Option<&Value>, plotted: &[String], fill: &Fill) -> Self {
        let mut texts = Self {
            shown: Vec::new(),
            values: BTreeMap::new(),
        };
        texts.add_as_is("FILENAME", fill.name);
        texts.add_as_is("PROJECTNAME", fill.stem);
        let project = project.and_then(|p| p["text_variables"].as_object());
        for (name, text) in project.into_iter().flatten() {
            texts.add_as_is(name, text.as_str().unwrap_or_default());
        }
        for line in lists(root, "title_block").flat_map(|n| n.as_list().unwrap_or_default()) {
            let words = line.as_list().unwrap_or_default();
            let word = |n: usize| words.get(n).and_then(Node::text).unwrap_or_default();
            match word(0) {
                "title" => texts.add_as_is("TITLE", word(1)),
                "date" => texts.add_as_is("ISSUE_DATE", word(1)),
                "rev" => texts.add_as_is("REVISION", word(1)),
                "company" => texts.add_as_is("COMPANY", word(1)),
                "comment" => texts.add_as_is(&format!("COMMENT{}", word(1)), word(2)),
                _ => {}
            }
        }
        texts.walk(root, plotted);
        texts
    }

    fn add(&mut self, name: &str, text: &str) {
        // Also signs that are no variable yet can become a part of one.
        match text.contains('{').then(|| unescaped(text)).flatten() {
            Some(shown) => self.add_as_is(name, &shown),
            None => self.add_as_is(name, text),
        }
    }

    fn add_as_is(&mut self, name: &str, text: &str) {
        let values = self.values.entry(name.to_ascii_lowercase()).or_default();
        if !values.contains(text) {
            values.insert(text.into());
        }
    }

    fn walk(&mut self, node: &Node, plotted: &[String]) {
        for child in node.as_list().unwrap_or_default() {
            let words = child.as_list().unwrap_or_default();
            let word = |n: usize| words.get(n).and_then(Node::text);
            let text = match head(child) {
                Some("property") => {
                    self.add(word(1).unwrap_or_default(), word(2).unwrap_or_default());
                    word(2)
                }
                Some("fp_text") => {
                    let text = word(2).unwrap_or_default();
                    match word(1) {
                        Some("reference") => self.add("REFERENCE", text),
                        Some("value") => self.add("VALUE", text),
                        _ => {}
                    }
                    word(2)
                }
                // A barcode's text has a name: `(text "x")`.
                Some("barcode") => value(child, "text"),
                Some("gr_text" | "gr_text_box" | "fp_text_box" | "table_cell") => word(1),
                Some("footprint" | "module" | "table" | "cells" | "dimension") => {
                    self.walk(child, plotted);
                    None
                }
                _ => None,
            };
            let text = text.filter(|t| may_have_variables(t)).and_then(unescaped);
            if let Some(text) = text.filter(|t| has_variables(t) || t.contains(MARKER)) {
                let mut layers = lists(child, "layer").chain(lists(node, "layer"));
                let layer = layers.next().and_then(|l| l.as_list()?.get(1)?.text());
                let is_plotted = layer.is_none_or(|l| plotted.iter().any(|p| p == l));
                self.shown.push((text, is_plotted));
            }
        }
    }

    /// Every variable that the plotted texts use, also through others. A calculation
    /// that depends on something outside is in the list as `@...`.
    fn used(&self) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let plotted = self.shown.iter().filter(|(_, plotted)| *plotted);
        let mut queue: Vec<(&str, usize)> = plotted.map(|(text, _)| (text.as_str(), 0)).collect();
        while let Some((text, level)) = queue.pop() {
            let mut rest = text;
            while let Some(found_one) = first_variable(rest) {
                let Variable {
                    kind,
                    inside,
                    after,
                    ..
                } = found_one;
                rest = after;
                if level < MAX_LEVELS {
                    queue.push((inside, level + 1));
                }
                if kind == '@' {
                    if uses_outside(inside) {
                        found.insert(format!("@{inside}"));
                    }
                    continue;
                }
                let name = last_name(inside);
                if !found.contains(name) {
                    found.insert(name.into());
                    let values = self.values.get(&name.to_ascii_lowercase());
                    let values = values.into_iter().flatten();
                    queue.extend(values.map(|value| (value.as_str(), 0)));
                }
            }
        }
        found
    }

    /// Refuses variables that make a huge text of a small file.
    fn check_size(&self) -> Result<(), ConvertError> {
        let mut known = BTreeMap::new();
        let mut all = 0usize;
        for (text, _) in &self.shown {
            let size = self.size(text, 0, &mut known);
            all = all.saturating_add(size);
            if size > MAX_TEXT || all > MAX_ALL_TEXT {
                let start = start_of(text);
                return bad(format!(
                    "has text that comes to more than etchy reads with its variables filled \
                     in: \"{start}\""
                ));
            }
        }
        Ok(())
    }

    fn size(
        &self,
        text: &str,
        level: usize,
        known: &mut BTreeMap<(String, usize), usize>,
    ) -> usize {
        let mut size = text.len();
        let mut rest = text;
        while let Some(found) = first_variable(rest) {
            let Variable {
                kind,
                inside,
                after,
                ..
            } = found;
            rest = after;
            if level >= MAX_LEVELS {
                break;
            }
            if has_variables(inside) {
                size = size.saturating_add(self.size(inside, level + 1, known));
            }
            let key = (last_name(inside).to_ascii_lowercase(), level);
            let Some(values) = self.values.get(&key.0).filter(|_| kind == '$') else {
                continue;
            };
            let value = match known.get(&key) {
                Some(size) => *size,
                None => {
                    let sizes = values.iter().map(|v| self.size(v, level + 1, known));
                    let largest = sizes.max().unwrap_or(0);
                    known.insert(key, largest);
                    largest
                }
            };
            size = size.saturating_add(value);
        }
        size
    }

    /// The variables that KiCad could make others of.
    fn odd(&self, root: &Node, project: Option<&Value>, fill: &Fill) -> Odd {
        let is_odd = |value: &String| fill.settle_to(value, 0).is_none_or(|v| is_odd(&v));
        let odd = self.values.iter().filter(|(_, v)| v.iter().any(is_odd));
        Odd {
            names: odd.map(|(name, _)| name.clone()).collect(),
            others: has_odd_part(root) || project.is_some_and(|p| has_odd_text(&p["net_settings"])),
            // A field can have a name that KiCad has another meaning for.
            known: self
                .values
                .keys()
                .filter(|name| !BUILT_IN.iter().any(|b| name.starts_with(b)))
                .cloned()
                .collect(),
        }
    }

    fn notes(&self, root: &Node, named: &[NamedText]) -> Vec<String> {
        let mut notes = Vec::new();
        let mut used = self.used();
        used.extend(named.iter().flat_map(|n| n.meaning.outside.iter().cloned()));
        let outside = |n: &&String| FROM_OUTSIDE.contains(&n.as_str()) || n.starts_with('@');
        let outside: Vec<&String> = used.iter().filter(outside).collect();
        if !outside.is_empty() {
            notes.push(format!(
                "text on the board uses {}, which is not part of the design; its name is drawn \
                 in its place, so a change of its value does not show",
                in_braces(&outside)
            ));
        }
        let names = used.iter().filter(|n| FROM_NAME.contains(&n.as_str()));
        let names: Vec<&String> = names.collect();
        if !names.is_empty() {
            notes.push(format!(
                "text on the board uses {}, so it changes with the name of the file",
                in_braces(&names)
            ));
        }
        if used.contains("LAYER") {
            notes.extend(renamed_layers(root));
        }
        notes
    }
}

/// Names in small letters that KiCad has for parts of a footprint.
const BUILT_IN: [&str; 5] = [
    "net_name(",
    "short_net_name(",
    "net_class(",
    "pin_name(",
    "footprint_",
];

fn has_odd_text(json: &Value) -> bool {
    match json {
        Value::String(text) => is_odd(text),
        Value::Array(all) => all.iter().any(has_odd_text),
        Value::Object(all) => all.iter().any(|(k, v)| is_odd(k) || has_odd_text(v)),
        _ => false,
    }
}

/// Whether a name that KiCad gives to texts by itself has a `$`, `@` or bracket in it.
fn has_odd_part(node: &Node) -> bool {
    let children = node.as_list().unwrap_or_default();
    let names = match head(node) {
        Some("footprint" | "module") => 1,
        Some(
            "net" | "net_name" | "pinfunction" | "pintype" | "sheetname" | "sheetfile" | "variant",
        ) => children.len(),
        _ => 0,
    };
    let mut names = children.iter().skip(1).take(names).filter_map(Node::text);
    names.any(is_odd) || children.iter().any(has_odd_part)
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

/// The first few names as they are written in a text.
fn in_braces(names: &[&String]) -> String {
    let shown = names.iter().take(5).map(|n| match n.strip_prefix('@') {
        Some(calculation) => {
            let start: String = calculation.chars().take(60).collect();
            format!("@{{{start}}}")
        }
        None => format!("${{{n}}}"),
    });
    let shown = shown.collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(5) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_plan::read_tree;

    const START: &str = "(kicad_pcb (version 20241229)";

    fn copy(body: &str, project: Option<Value>) -> Result<(String, String, Vec<String>), String> {
        let text = format!("{START} {body})");
        let root = read_tree(text.as_bytes()).map_err(|e| e.to_string())?;
        let plotted = ["F.SilkS".to_string()];
        let copied = copy_board(
            text.as_bytes(),
            root,
            project.as_ref(),
            "my.v1.kicad_pcb",
            &plotted,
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
            refused: RefCell::default(),
            odd: Odd::default(),
            kept: RefCell::default(),
            world: World::default(),
            named: RefCell::default(),
            plotted: &[],
        };
        let mut changes = Changes::default();
        changes.collect(&root, &fill, &Around::default()).unwrap();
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
    fn text_from_outside_the_design_is_settled() {
        let text = |t: &str| {
            let body = format!("(gr_text \"{t}\" (layer \"F.SilkS\"))");
            let (board, _, notes) = copy(&body, None).unwrap();
            let start = board.strip_prefix("(gr_text \"").unwrap();
            let end = start.rfind("\" (layer").unwrap();
            let text = start[..end].split(" #").next().unwrap();
            (text.to_string(), notes.join("\n"))
        };
        for (given, want, note) in [
            ("${REVISION}", "${REVISION}", ""),
            ("a ${FILENAME} b", "a my.v1.kicad_pcb b", "${FILENAME}"),
            ("${PROJECTNAME}", "my.v1", "${PROJECTNAME}"),
            ("${FILEPATH}", "FILEPATH", "${FILEPATH}"),
            ("${CURRENT_DATE}", "CURRENT_DATE", "${CURRENT_DATE}"),
            ("${VCSHASH}x", "VCSHASHx", "${VCSHASH}"),
            ("${U1:FILEPATH}", "FILEPATH", "${FILEPATH}"),
            (
                "${J1:UNIT(${ROW})}",
                "$(J1:UNIT($(ROW)))",
                "as it is written",
            ),
            ("@{f(today())}", "f(today())", "@{f(today())}"),
            (
                "@{1 + ${FILENAME}}",
                "@{1 + my.v1.kicad_pcb}",
                "${FILENAME}",
            ),
            ("@{1+1}", "@{1+1}", ""),
            ("${A", "$(A", "as it is written"),
            // KiCad reads these as the ones above.
            ("{dollar}{brace}FILEPATH}", "FILEPATH", "${FILEPATH}"),
            (
                "a{slash}{dollar}{brace}FILENAME}",
                "a/my.v1.kicad_pcb",
                "${FILENAME}",
            ),
            (
                "{slash}{dollar}{brace}REVISION}",
                "{slash}{dollar}{brace}REVISION}",
                "",
            ),
            ("{brace}x}", "{brace}x}", ""),
            ("}{${", ")($(", "as it is written"),
        ] {
            let (got, notes) = text(given);
            assert_eq!(got, want, "{given}");
            assert_eq!(note.is_empty(), notes.is_empty(), "{given}: {notes}");
            assert!(notes.contains(note), "{given}: {notes}");
        }
    }

    /// KiCad reads its signs for brackets once more in what etchy writes.
    #[test]
    fn what_kicad_reads_is_what_was_checked() {
        let silk = |t: &str| format!("(gr_text \"{t}\" (layer \"F.SilkS\"))");
        let read = |t: &str| copy(&silk(t), None);
        let signs = |t: &str| t.replace('{', "{brace}").replace('$', "{dollar}");
        let once = signs("${FILEPATH}");
        let (twice, thrice) = (signs(&once), signs(&signs(&once)));
        for text in [&twice, &thrice] {
            for text in [text.clone(), ["${FILENAME} ", text].concat()] {
                let e = read(&text).unwrap_err();
                assert!(e.contains("signs for brackets"), "{text}: {e}");
            }
        }
        // Another sign is written so that KiCad reads it as before.
        let (board, _, _) = read("${FILENAME} {brace}slash} {slash}").unwrap();
        assert!(board.contains("my.v1.kicad_pcb {brace}slash} /"), "{board}");
        // Without an end KiCad takes the rest as the name.
        let (board, _, notes) = read("a ${FILEPATH").unwrap();
        assert!(board.contains("\"a FILEPATH\""), "{board}");
        assert_eq!(notes.len(), 1);
    }

    /// KiCad 10 looks for variables again in what it has filled in.
    #[test]
    fn text_with_variables_in_variables_is_drawn_as_written() {
        let read = |text: &str, a: &str, b: &str| {
            let project = json!({ "text_variables": { "A": a, "B": b, "E": "" } });
            let body = format!("(gr_text \"{text}\" (layer \"F.SilkS\"))");
            let (board, _, notes) = copy(&body, Some(project)).unwrap();
            (board, notes.iter().any(|n| n.contains("as it is written")))
        };
        for (text, a, b) in [
            ("${${A}}", "FILEPATH", ""),
            ("${${A}}", "FILEPATH}", ""),
            ("${FILE${A}}", "PATH", ""),
            ("${FILE${A}}", "PATH}", ""),
            ("${J1${A}${B}}", ":FILE", "PATH"),
            ("${J1:UNIT(${A})}", "1", ""),
            ("${A}{FILEPATH}", "$", ""),
            ("$${A}", "{FILEPATH}", ""),
            ("${A}${B}", "$", "{FILEPATH}"),
            ("${A}PATH}", "${FILE", ""),
            ("${B}", "$", "${A}{FILEPATH}"),
            ("$${E}{FILEPATH}", "", ""),
            ("$@{''}{FILEPATH}", "", ""),
            ("@{'$' + '{FILEPATH}'}", "", ""),
            ("@{'${A}' + '${B}'}", "$", "{FILEPATH}"),
            ("${@{'FILE' + 'PATH'}}", "", ""),
            ("cost ${A}", "5 $", ""),
            ("${A", "", ""),
            ("<<<ESC_DOLLAR:FILEPATH}", "", ""),
        ] {
            let (board, noted) = read(text, a, b);
            let drawn = as_written(text);
            assert!(!may_have_variables(&drawn), "{drawn}");
            assert!(board.contains(&format!("\"{drawn} #")), "{text}: {board}");
            assert!(noted, "{text}");
        }
        let deep = format!("{}FILEPATH{}", "${".repeat(40), "}".repeat(40));
        let body = format!("(gr_text \"{deep}\" (layer \"F.SilkS\"))");
        assert!(copy(&body, None).is_err());
        for (text, a, b) in [
            ("${A}${B}", "x", "y"),
            ("${A}: ${B} {x}", "x", "y:z"),
            ("@{${A} + 1}", "2", ""),
            ("${NOT_THERE}", "$", ""),
        ] {
            let (board, noted) = read(text, a, b);
            assert!(board.contains(text) && !noted, "{text}: {board}");
        }
        // A net's name can be in a text by names that are not in the file.
        let net = |name: &str| {
            let body =
                format!("(net 1 \"{name}\") (gr_text \"${{NET_NAME}}\" (layer \"F.SilkS\"))");
            copy(&body, None).unwrap().0.contains("${NET_NAME}")
        };
        assert!(net("GND") && !net("$"));
    }

    #[test]
    fn text_drawn_as_written_has_a_number_for_its_values() {
        let read = |body: &str, a: &str| {
            let text = format!("{START} {body})");
            let project = json!({ "text_variables": { "A": a, "B": "b", "C": "c" } });
            let root = read_tree(text.as_bytes()).unwrap();
            let plotted = ["F.SilkS".to_string()];
            copy_board(text.as_bytes(), root, Some(&project), "x", &plotted).unwrap()
        };
        let number = |copied: &Copied| {
            let board = String::from_utf8(copied.board.clone()).unwrap();
            board.split(" #").nth(1).map(|rest| rest[..8].to_string())
        };
        let silk = r#"(gr_text "${${A}}" (at 1.0 2) (layer "F.SilkS"))"#;
        let one = read(silk, "B");
        assert_eq!(one.named.len(), 1);
        let NamedText {
            layer,
            text,
            at,
            owner,
            meaning,
        } = &one.named[0];
        assert_eq!(
            (&layer[..], &text[..], &at[..], &owner[..]),
            ("F.SilkS", "${${A}}", "1 2", "")
        );
        assert_eq!(meaning.text, "b");
        assert!(number(&one).is_some());
        assert_eq!(number(&one), number(&read(silk, "B")));
        assert_ne!(number(&one), number(&read(silk, "C")));
        // Nothing to say of text that no one sees.
        assert_eq!(read(&silk.replace("F.SilkS", "F.Fab"), "B").named, []);
        assert_eq!(
            read(&silk.replace("(layer", "(hide yes) (layer"), "B").named,
            []
        );
        // The same field in two footprints.
        let part = |n: u32, x: &str| {
            format!(
                "(footprint \"l:f\" (layer \"F.Cu\") (at {n} 0) (property \"Reference\" \"U{n}\") \
                 (property \"X\" \"{x}\" (hide yes)) \
                 (fp_text user \"${{X}}\" (at 0 1) (layer \"F.SilkS\")))"
            )
        };
        let both = read(&(part(1, "x$") + &part(2, "y$")), "");
        let texts: Vec<_> = both
            .named
            .iter()
            .map(|n| (&n.owner[..], &n.at[..], &n.meaning.text[..]))
            .collect();
        assert_eq!(texts, [("U1", "1 0 0 1", "x$"), ("U2", "2 0 0 1", "y$")]);
        // A name that leads nowhere is said.
        let unknown = read(r#"(gr_text "${${A}}" (layer "F.SilkS"))"#, "NOPE");
        assert!(unknown
            .notes
            .iter()
            .any(|n| n.contains("can't be compared") && n.contains("NOPE")));
    }

    #[test]
    fn a_variable_that_etchy_did_not_leave_is_found() {
        let fill = Fill {
            name: "x",
            stem: "x",
            left: Cell::new(100),
            refused: RefCell::default(),
            odd: Odd::default(),
            kept: RefCell::default(),
            world: World::default(),
            named: RefCell::default(),
            plotted: &[],
        };
        let has = |text: &str| {
            let text = format!("{START} (gr_text \"{text}\"))");
            are_kept(&read_tree(text.as_bytes()).unwrap(), &fill)
        };
        assert!(has("plain") && !has("${REV}") && !has("@{1}") && !has("{dollar}{brace}REV}"));
        fill.settle("${REV}", &Around::default());
        assert!(has("${REV}") && !has("a ${REV}"));
    }

    /// Its text variables and title block KiCad takes as they are written.
    #[test]
    fn signs_in_values_are_not_read() {
        let project = json!({ "text_variables": { "A": "x{slash}${FILENAME}" } });
        let body = r#"(title_block (title "x{slash}${FILENAME}"))"#;
        let (board, project, _) = copy(body, Some(project)).unwrap();
        assert!(board.contains("x{slash}my.v1.kicad_pcb"), "{board}");
        assert!(project.contains("x{slash}my.v1.kicad_pcb"), "{project}");
    }

    #[test]
    fn notes_are_about_plotted_text_only() {
        let title = r#"(title_block (date "${CURRENT_DATE}"))"#;
        let on = |layer: &str, text: &str| {
            let body = format!("{title} (gr_text \"{text}\" (layer \"{layer}\"))");
            copy(&body, None).unwrap().2.len()
        };
        assert_eq!(on("F.Fab", "${ISSUE_DATE}"), 0);
        assert_eq!(on("F.SilkS", "${REVISION}"), 0);
        // Also through another variable.
        assert_eq!(on("F.SilkS", "${ISSUE_DATE}"), 1);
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
    fn text_that_grows_without_end_is_refused() {
        let start = std::time::Instant::now();
        let variables = json!({ "text_variables": {
            "A": "${B}".repeat(8),
            "B": "${C}".repeat(8),
            "C": "x".repeat(100_000),
            "LOOP": "${LOOP}",
            "MANY": "${MANY}".repeat(1000),
        }});
        let read = |body: &str| copy(body, Some(variables.clone()));
        let text = |t: &str| format!("(gr_text \"{t}\" (layer \"F.SilkS\"))");
        assert!(read(&text("${C}")).is_ok());
        assert!(read(&text("${LOOP}")).is_ok());
        assert!(read(&text("${A}")).is_err());
        assert!(read(&text("${MANY}")).is_err());
        assert!(read(&text("${B}").repeat(30)).is_err());
        // The name of the file in place of a variable, very many times. Also where no
        // text is drawn.
        assert!(read(&text(&"${FILENAME}".repeat(100_000))).is_err());
        assert!(read(&format!("(net 1 \"{}\")", "${FILENAME}".repeat(1_400_000))).is_err());
        // The same behind KiCad's signs for brackets.
        assert!(read(&text(&"{dollar}{brace}B}".repeat(2))).is_err());
        let _ = read(&text(&"{".repeat(1_000_000)));
        // A name with a part that has a long value, very many times.
        let long = json!({ "text_variables": { "L": "x".repeat(900_000) } });
        let _ = copy(&text(&"${a${L}}".repeat(50_000)), Some(long));
        // One inside another, and none that ends.
        let deep = format!("{}{}", "${".repeat(300_000), "}".repeat(300_000));
        // It is not of use what these give, only that they end.
        let _ = read(&text(&deep));
        let _ = read(&text(&"${".repeat(1_000_000)));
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
