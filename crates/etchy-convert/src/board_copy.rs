//! The copy of a board that KiCad gets, and what its text depends on.
//!
//! A board can hold files, name others, and have text that KiCad fills in with the date
//! or the place of the file. The copy keeps what is drawn and nothing that would make
//! KiCad open or write another file.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use etchy_kicad::Node;
use serde_json::{json, Value};

use crate::kicad::quoted;
use crate::sheets::{head, lists, value};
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
}

/// The board and its project as KiCad is to read them. `name` is the board's file name.
/// Messages of errors continue the name of the board, as in [`crate::plan_board`].
pub(crate) fn copy_board(
    bytes: &[u8],
    root: &Node,
    project: Option<&Value>,
    name: &str,
    plotted: &[String],
) -> Result<Copied, ConvertError> {
    let fill = Fill {
        name,
        stem: name.rsplit_once('.').map_or(name, |(stem, _)| stem),
        left: Cell::new(MAX_ALL_TEXT),
    };
    let texts = Texts::read(root, project, plotted, &fill);
    texts.check_size()?;
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    prepare(root, &fill, &mut Fonts::default(), &mut changes)?;
    let project = project.map(|project| only_what_is_drawn(project, &fill));
    if fill.left.get() == 0 {
        return bad("uses the name of its file so often that etchy does not read it");
    }

    // The places are in the order of the file, and none is inside another.
    let mut board = Vec::with_capacity(bytes.len());
    let mut from = 0;
    for (place, text) in changes {
        board.extend_from_slice(&bytes[from..place.start]);
        board.extend_from_slice(text.as_bytes());
        from = place.end;
    }
    board.extend_from_slice(&bytes[from..]);
    Ok(Copied {
        board,
        project,
        notes: texts.notes(root),
    })
}

fn place(node: &Node) -> Range<usize> {
    node.span.start.offset..node.span.end.offset
}

/// Collects what is written differently in the copy.
fn prepare(
    node: &Node,
    fill: &Fill,
    fonts: &mut Fonts,
    changes: &mut Vec<(Range<usize>, String)>,
) -> Result<(), ConvertError> {
    if let Some(text) = node.text() {
        if has_variables(text) {
            let settled = fill.settle(text);
            if settled != text {
                changes.push((place(node), quoted(&settled)));
            }
        }
        return Ok(());
    }
    let children = node.as_list().unwrap_or_default();
    match head(node) {
        // KiCad plots no pictures, and for a plot it needs no 3D model.
        Some("model" | "image") => changes.push((place(node), String::new())),
        Some("embedded_files") => changes.push((place(node), fonts.of(node)?)),
        Some("outputdirectory") => {
            changes.push((place(node), "(outputdirectory \"\")".into()));
        }
        // KiCad names each plot after the user's name for the layer. Only the table of
        // the board has rows.
        Some("layers") if children.iter().any(|row| row.as_list().is_some()) => {
            for row in children {
                let row = row.as_list().unwrap_or_default();
                changes.extend(row.iter().skip(3).map(|n| (place(n), String::new())));
            }
        }
        _ => {
            for child in children {
                prepare(child, fill, fonts, changes)?;
            }
        }
    }
    Ok(())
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
        let text = fill.settle(text.as_str()?);
        Some((name.clone(), Value::from(text)))
    });
    copy["text_variables"] = Value::Object(variables.collect());
    copy.to_string().into_bytes()
}

/// Files inside a board. Only fonts are kept, because text is drawn with them. KiCad
/// writes each into a folder for that and takes part of the file's name from the board.
#[derive(Default)]
struct Fonts {
    count: usize,
    bytes: u64,
}

impl Fonts {
    /// The fonts of `(embedded_files (file ...))`, under names that etchy makes up.
    fn of(&mut self, node: &Node) -> Result<String, ConvertError> {
        let mut out = String::from("(embedded_files");
        for file in lists(node, "file").filter(|f| value(f, "type") == Some("font")) {
            let name = value(file, "name").unwrap_or_default();
            let wrong = |what: &str| bad(format!("has a font inside, {name}, {what}"));
            let kind = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            let kinds = ["ttf", "otf", "ttc", "otc", "woff", "woff2", "pfb", "pfa"];
            let Some(kind) = kind.filter(|k| kinds.contains(&k.as_str())) else {
                return wrong("that is not named like one");
            };
            let checksum = value(file, "checksum").unwrap_or_default();
            let is_hex = checksum.bytes().all(|b| b.is_ascii_hexdigit());
            if !is_hex || !matches!(checksum.len(), 32 | 64) {
                return wrong("without a proper checksum");
            }
            let data = lists(file, "data").next().and_then(Node::as_list);
            let data = data.unwrap_or_default().iter().skip(1);
            let data: String = data.filter_map(Node::text).collect();
            let data = data.trim_matches('|');
            match unpacked_size(data) {
                Some(size @ 1..=MAX_FONT) => self.bytes += size,
                Some(_) => return wrong("that is too big or empty"),
                None => return wrong("that etchy can't read"),
            }
            if self.bytes > MAX_FONTS {
                return wrong("and all of them together are too big");
            }
            self.count += 1;
            out.push_str(&format!(
                "(file (name \"etchy-f{}.{kind}\") (type font) (data |{data}|) \
                 (checksum \"{checksum}\"))",
                self.count
            ));
        }
        out.push(')');
        Ok(out)
    }
}

/// The size a Zstandard file says it unpacks to. It is in the first few bytes.
fn unpacked_size(base64: &str) -> Option<u64> {
    let mut bytes = Vec::new();
    for four in base64.as_bytes().chunks_exact(4).take(6) {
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

fn has_variables(text: &str) -> bool {
    text.contains("${") || text.contains("@{")
}

/// Whether a calculation of KiCad 10, `@{...}`, uses the date, chance or git.
fn uses_outside(calculation: &str) -> bool {
    let text = calculation.to_ascii_lowercase();
    ["today", "now", "random", "vcs"]
        .iter()
        .any(|name| text.contains(name))
}

/// The name a variable ends in: `VALUE` for `U1:VALUE`.
fn last_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// `(before, kind, inside, after)` for the first `${...}` or `@{...}` of a text.
fn first_variable(text: &str) -> Option<(&str, char, &str, &str)> {
    let mut start = None;
    let mut open = 0usize;
    let bytes = text.as_bytes();
    for (at, byte) in bytes.iter().enumerate() {
        match (start, byte) {
            (None, b'$' | b'@') if bytes.get(at + 1) == Some(&b'{') => start = Some(at),
            (Some(_), b'{') => open += 1,
            (Some(from), b'}') => {
                open -= 1;
                if open == 0 {
                    let kind = char::from(bytes[from]);
                    let inside = &text[from + 2..at];
                    return Some((&text[..from], kind, inside, &text[at + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// Fills in what KiCad would take from the computer and not from the design.
struct Fill<'a> {
    name: &'a str,
    stem: &'a str,
    /// How much may still be written in place of variables. A short one in a small file
    /// can stand for a long name, and be there very many times.
    left: Cell<usize>,
}

impl Fill<'_> {
    /// The date, the time, a path and git's state become their own names, which are the
    /// same on both sides. The name of the file is filled in as it is.
    fn settle(&self, text: &str) -> String {
        self.settle_to(text, 0)
    }

    fn write(&self, out: &mut String, text: &str) {
        let left = self.left.get().saturating_sub(text.len());
        self.left.set(left);
        if left > 0 {
            out.push_str(text);
        }
    }

    fn settle_to(&self, text: &str, level: usize) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, kind, inside, after)) = first_variable(rest) {
            out.push_str(before);
            let inside = if level < MAX_LEVELS {
                self.settle_to(inside, level + 1)
            } else {
                inside.to_string()
            };
            let name = last_name(&inside);
            match kind {
                '$' if name == "FILENAME" => self.write(&mut out, self.name),
                '$' if name == "PROJECTNAME" => self.write(&mut out, self.stem),
                '$' if FROM_OUTSIDE.contains(&name) => out.push_str(name),
                '@' if uses_outside(&inside) => out.push_str(&inside),
                kind => {
                    out.extend([kind, '{']);
                    out.push_str(&inside);
                    out.push('}');
                }
            }
            rest = after;
        }
        out.push_str(rest);
        out
    }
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
        texts.add("FILENAME", fill.name);
        texts.add("PROJECTNAME", fill.stem);
        let project = project.and_then(|p| p["text_variables"].as_object());
        for (name, text) in project.into_iter().flatten() {
            texts.add(name, text.as_str().unwrap_or_default());
        }
        for line in lists(root, "title_block").flat_map(|n| n.as_list().unwrap_or_default()) {
            let words = line.as_list().unwrap_or_default();
            let word = |n: usize| words.get(n).and_then(Node::text).unwrap_or_default();
            match word(0) {
                "title" => texts.add("TITLE", word(1)),
                "date" => texts.add("ISSUE_DATE", word(1)),
                "rev" => texts.add("REVISION", word(1)),
                "company" => texts.add("COMPANY", word(1)),
                "comment" => texts.add(&format!("COMMENT{}", word(1)), word(2)),
                _ => {}
            }
        }
        texts.walk(root, plotted);
        texts
    }

    fn add(&mut self, name: &str, text: &str) {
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
            if let Some(text) = text.filter(|t| has_variables(t)) {
                let mut layers = lists(child, "layer").chain(lists(node, "layer"));
                let layer = layers.next().and_then(|l| l.as_list()?.get(1)?.text());
                let is_plotted = layer.is_none_or(|l| plotted.iter().any(|p| p == l));
                self.shown.push((text.into(), is_plotted));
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
            while let Some((_, kind, inside, after)) = first_variable(rest) {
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
                let start: String = text.chars().take(40).collect();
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
        while let Some((_, kind, inside, after)) = first_variable(rest) {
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

    fn notes(&self, root: &Node) -> Vec<String> {
        let mut notes = Vec::new();
        let used = self.used();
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
        let root = read_tree(text.as_bytes()).unwrap();
        let plotted = ["F.SilkS".to_string()];
        let copied = copy_board(
            text.as_bytes(),
            &root,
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
            (start[..end].to_string(), notes.join("\n"))
        };
        for (given, want, note) in [
            ("${REVISION}", "${REVISION}", ""),
            ("a ${FILENAME} b", "a my.v1.kicad_pcb b", "${FILENAME}"),
            ("${PROJECTNAME}", "my.v1", "${PROJECTNAME}"),
            ("${FILEPATH}", "FILEPATH", "${FILEPATH}"),
            ("${CURRENT_DATE}", "CURRENT_DATE", "${CURRENT_DATE}"),
            ("${VCSHASH}x", "VCSHASHx", "${VCSHASH}"),
            ("${U1:FILEPATH}", "FILEPATH", "${FILEPATH}"),
            ("${J1:UNIT(${ROW})}", "${J1:UNIT(${ROW})}", ""),
            ("@{f(today())}", "f(today())", "@{f(today())}"),
            (
                "@{1 + ${FILENAME}}",
                "@{1 + my.v1.kicad_pcb}",
                "${FILENAME}",
            ),
            ("@{1+1}", "@{1+1}", ""),
            ("${A", "${A", ""),
            ("}{${", "}{${", ""),
        ] {
            let (got, notes) = text(given);
            assert_eq!(got, want, "{given}");
            assert_eq!(note.is_empty(), notes.is_empty(), "{given}: {notes}");
            assert!(notes.contains(note), "{given}: {notes}");
        }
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
        // One inside another, and none that ends.
        let deep = format!("{}{}", "${".repeat(300_000), "}".repeat(300_000));
        // It is not of use what these give, only that they end.
        let _ = read(&text(&deep));
        let _ = read(&text(&"${".repeat(1_000_000)));
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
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
