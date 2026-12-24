//! What a text stands for that etchy has KiCad draw as it is written.
//!
//! KiCad fills in variables again and again, and which value a name has depends on where
//! the text is. etchy follows that here, for texts where it does not let KiCad do it. It
//! only has to notice a change: every value that is looked up counts, from every place
//! that KiCad 9 or 10 could take it from, in the order they are met. If a name leads
//! nowhere, all that it could stand for counts.

use std::cell::{Cell, OnceCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};

use etchy_kicad::Node;
use serde_json::Value;

use crate::board_copy::{
    first_variable, has_variables, is_odd, unescaped, uses_outside, FROM_OUTSIDE, MARKER,
};
use crate::sheets::{head, lists, value};

/// Variables in variables are followed this far. KiCad's own limit is the same or less.
const MAX_LEVELS: usize = 10;
/// How much text may be looked at for one board, in bytes.
const MAX_TEXT: usize = 20_000_000;

/// A footprint, as far as text can name parts of it.
#[derive(Debug, Default, Hash)]
struct Footprint {
    reference: String,
    library: String,
    name: String,
    layer: String,
    /// By name in small letters.
    fields: BTreeMap<String, Vec<String>>,
    /// The net and the pin's name, by the number of the pad.
    pads: BTreeMap<String, Vec<(String, String)>>,
    /// Its sheet, and other words that no variable is known for.
    others: Vec<String>,
}

/// Everything on a board that a variable can stand for.
#[derive(Default)]
pub(crate) struct World {
    /// Of the title block, the project and the board, in this order.
    values: BTreeMap<String, Vec<String>>,
    footprints: Vec<Footprint>,
    /// What stands for each footprint as a whole, once it is needed.
    marks: Vec<OnceCell<u64>>,
    by_reference: HashMap<String, Vec<usize>>,
    by_id: HashMap<String, Vec<usize>>,
    /// By where they start in the file.
    by_place: HashMap<usize, usize>,
    /// Which net is of which class.
    classes: String,
    file: String,
    stem: String,
    all: OnceCell<u64>,
    left: Cell<usize>,
}

/// What came out for one text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Meaning {
    /// The text with its variables filled in, as far as etchy can.
    pub text: String,
    /// Stands for every value that was looked up.
    pub mark: u64,
    /// Names that etchy found nothing for.
    pub unknown: BTreeSet<String>,
    /// Variables whose value is not in the design.
    pub outside: BTreeSet<String>,
}

#[derive(Default)]
struct Trace {
    seen: DefaultHasher,
    unknown: BTreeSet<String>,
    outside: BTreeSet<String>,
    /// etchy can't follow the text, so everything counts.
    lost: bool,
}

fn texts_of(node: &Node) -> impl Iterator<Item = &str> {
    let words = node.as_list().unwrap_or_default().iter();
    words.skip(1).filter_map(Node::text)
}

fn mark_of(what: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    what.hash(&mut hash);
    hash.finish()
}

/// The text of an item as KiCad keeps it.
fn shown(text: &str) -> String {
    unescaped(text).unwrap_or_else(|| text.into())
}

impl Footprint {
    fn read(node: &Node) -> Self {
        let full = texts_of(node).next().unwrap_or_default();
        let (library, name) = full.split_once(':').unwrap_or(("", full));
        let mut new = Self {
            library: library.into(),
            name: name.into(),
            layer: value(node, "layer").unwrap_or_default().into(),
            ..Self::default()
        };
        for child in node.as_list().unwrap_or_default().iter().skip(2) {
            let words: Vec<&str> = texts_of(child).take(100).collect();
            let field = match (head(child), &words[..]) {
                (Some("property"), [name, text, ..]) => Some((*name, *text)),
                (Some("fp_text"), ["reference", text, ..]) => Some(("Reference", *text)),
                (Some("fp_text"), ["value", text, ..]) => Some(("Value", *text)),
                (Some("pad"), words) => {
                    let number = words.first().copied().unwrap_or_default();
                    let net = lists(child, "net").next().and_then(|n| texts_of(n).last());
                    let pin = value(child, "pinfunction").unwrap_or_default();
                    let pad = (shown(net.unwrap_or_default()), shown(pin));
                    new.pads.entry(number.into()).or_default().push(pad);
                    let kind = value(child, "pintype");
                    new.others.extend(kind.map(String::from));
                    None
                }
                (Some("fp_text" | "zone" | "embedded_files" | "model" | "uuid" | "at"), _) => None,
                // Such as `(sheetname "/power")` and `(attr smd dnp)`.
                (Some(_), words) => {
                    new.others.extend(words.iter().map(|w| w.to_string()));
                    None
                }
                _ => None,
            };
            if let Some((name, text)) = field {
                if name == "Reference" {
                    new.reference = shown(text);
                }
                let name = name.to_lowercase();
                new.fields.entry(name).or_default().push(shown(text));
            }
        }
        new
    }
}

impl World {
    /// `file` is the name of the board.
    pub fn read(root: &Node, project: Option<&Value>, file: &str) -> Self {
        let mut new = Self {
            file: file.into(),
            stem: file.rsplit_once('.').map_or(file, |(stem, _)| stem).into(),
            left: Cell::new(MAX_TEXT),
            ..Self::default()
        };
        let mut add = |name: &str, text: &str| {
            let values = new.values.entry(name.into()).or_default();
            values.push(text.into());
        };
        for line in lists(root, "title_block").flat_map(|n| n.as_list().unwrap_or_default()) {
            let words: Vec<&str> = texts_of(line).collect();
            match (head(line), &words[..]) {
                (Some("title"), [text, ..]) => add("TITLE", text),
                (Some("date"), [text, ..]) => add("ISSUE_DATE", text),
                (Some("rev"), [text, ..]) => add("REVISION", text),
                (Some("company"), [text, ..]) => add("COMPANY", text),
                (Some("comment"), [number, text, ..]) => add(&format!("COMMENT{number}"), text),
                _ => {}
            }
        }
        let variables = project.and_then(|p| p["text_variables"].as_object());
        for (name, text) in variables.into_iter().flatten() {
            add(name, text.as_str().unwrap_or_default());
        }
        for property in lists(root, "property") {
            if let [name, text, ..] = texts_of(property).collect::<Vec<_>>()[..] {
                add(name, text);
            }
        }
        new.classes = project.map_or(String::new(), |p| p["net_settings"].to_string());
        let nodes = root.as_list().unwrap_or_default().iter();
        for node in nodes.filter(|n| matches!(head(n), Some("footprint" | "module"))) {
            let at = new.footprints.len();
            let footprint = Footprint::read(node);
            let reference = footprint.reference.to_lowercase();
            new.by_reference.entry(reference).or_default().push(at);
            for id in lists(node, "uuid").chain(lists(node, "tstamp")) {
                let id = texts_of(id).next().unwrap_or_default().to_lowercase();
                new.by_id.entry(id).or_default().push(at);
            }
            new.by_place.insert(node.span.start.offset, at);
            new.footprints.push(footprint);
            new.marks.push(OnceCell::new());
        }
        new
    }

    /// The footprint that starts at this place in the file.
    pub fn footprint_at(&self, offset: usize) -> Option<usize> {
        self.by_place.get(&offset).copied()
    }

    pub fn reference(&self, footprint: Option<usize>) -> &str {
        footprint.map_or("", |at| self.footprints[at].reference.as_str())
    }

    /// Stands for everything, for a text that etchy can't follow.
    fn all(&self) -> u64 {
        let all = || mark_of((&self.values, &self.footprints, &self.classes));
        *self.all.get_or_init(all)
    }

    /// What a text stands for that belongs to a footprint, or to the board.
    pub fn meaning(&self, text: &str, owner: Option<usize>) -> Meaning {
        let mut trace = Trace::default();
        let text = self.fill(text, owner, 0, &mut trace);
        text.hash(&mut trace.seen);
        if trace.lost {
            self.all().hash(&mut trace.seen);
            trace.unknown.insert("a calculation or a long text".into());
        }
        Meaning {
            text,
            mark: trace.seen.finish(),
            unknown: trace.unknown,
            outside: trace.outside,
        }
    }

    /// Takes this much from what may still be looked at.
    fn spend(&self, size: usize, trace: &mut Trace) {
        let left = self.left.get().saturating_sub(size + 1);
        self.left.set(left);
        trace.lost |= left == 0;
    }

    fn fill(&self, text: &str, owner: Option<usize>, level: usize, trace: &mut Trace) -> String {
        let mut text = text.to_string();
        // KiCad 10 looks again at what it has filled in.
        for _ in 0..MAX_LEVELS {
            self.spend(text.len(), trace);
            trace.lost |= level > MAX_LEVELS || text.contains(MARKER);
            if trace.lost || !has_variables(&text) {
                return text;
            }
            let filled = self.fill_once(&text, owner, level, trace);
            if filled == text {
                return text;
            }
            text = filled;
        }
        trace.lost |= has_variables(&text);
        text
    }

    fn fill_once(
        &self,
        text: &str,
        owner: Option<usize>,
        level: usize,
        trace: &mut Trace,
    ) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(found) = first_variable(rest) {
            out.push_str(found.before);
            let inside = match has_variables(found.inside) {
                true => self.fill(found.inside, owner, level + 1, trace),
                false => found.inside.to_string(),
            };
            if found.kind == '@' {
                // etchy does not calculate. The same calculation has the same result, unless
                // it makes a variable or looks outside.
                trace.lost |= is_odd(&inside);
                if uses_outside(&inside) {
                    trace.outside.insert(format!("@{inside}"));
                }
                out.push_str(&format!("@({inside})"));
            } else {
                match self.look_up(&inside, owner, level, trace) {
                    Some(value) => out.push_str(&value),
                    None => out.push_str(&format!("${{{inside}}}")),
                }
            }
            rest = found.after;
            self.spend(out.len() / 100, trace);
            if trace.lost {
                break;
            }
        }
        out.push_str(rest);
        out
    }

    /// The value that KiCad 10 takes. All others that the name could have count too.
    fn look_up(
        &self,
        name: &str,
        owner: Option<usize>,
        level: usize,
        trace: &mut Trace,
    ) -> Option<String> {
        name.hash(&mut trace.seen);
        let mut all = Vec::new();
        if let Some((reference, rest)) = name.split_once(':') {
            let key = reference.to_lowercase();
            let by_id = self.by_id.get(&key).into_iter().flatten();
            for at in by_id.chain(self.by_reference.get(&key).into_iter().flatten()) {
                all.extend(self.of_footprint(*at, rest, level, trace));
                if trace.lost {
                    break;
                }
            }
        }
        all.extend(owner.and_then(|at| self.of_footprint(at, name, level, trace)));
        match name {
            "FILENAME" => all.push(self.file.clone()),
            "PROJECTNAME" => all.push(self.stem.clone()),
            // KiCad is not asked for a variant.
            "VARIANT" | "VARIANT_DESC" => all.push(String::new()),
            name if FROM_OUTSIDE.contains(&name) => {
                trace.outside.insert(name.into());
                all.push(name.into());
            }
            _ => {}
        }
        for value in self.values.get(name).into_iter().flatten() {
            value.hash(&mut trace.seen);
            // Where KiCad fills these in differs, so all that is in them counts.
            all.push(self.fill(value, owner, level + 1, trace));
            if trace.lost {
                break;
            }
        }
        all.hash(&mut trace.seen);
        if all.is_empty() {
            trace.unknown.insert(name.into());
            // It can be one of the names KiCad has for parts of a footprint.
            let could_be = match owner {
                Some(at) => *self.marks[at].get_or_init(|| mark_of(&self.footprints[at])),
                None => self.all(),
            };
            could_be.hash(&mut trace.seen);
        }
        all.into_iter().next()
    }

    fn of_footprint(
        &self,
        at: usize,
        name: &str,
        level: usize,
        trace: &mut Trace,
    ) -> Option<String> {
        let footprint = &self.footprints[at];
        match name {
            "LAYER" => return Some(footprint.layer.clone()),
            "FOOTPRINT_LIBRARY" => return Some(footprint.library.clone()),
            "FOOTPRINT_NAME" => return Some(footprint.name.clone()),
            _ => {}
        }
        let mut all = Vec::new();
        let of_pad = name.split_once('(').and_then(|(what, rest)| {
            let number = rest.rsplit_once(')')?.0;
            Some((what, footprint.pads.get(number)?))
        });
        if let Some((what, pads)) = of_pad {
            for (net, pin) in pads {
                self.spend(net.len() + pin.len(), trace);
                all.push(match what {
                    "NET_NAME" => net.clone(),
                    "SHORT_NET_NAME" => net.rsplit('/').next().unwrap_or(net).to_string(),
                    "PIN_NAME" => pin.clone(),
                    "NET_CLASS" => {
                        self.spend(self.classes.len(), trace);
                        self.classes.hash(&mut trace.seen);
                        format!("the class of {net}")
                    }
                    _ => continue,
                });
                if trace.lost {
                    break;
                }
            }
        }
        let fields = footprint.fields.get(&name.to_lowercase());
        for text in fields.into_iter().flatten() {
            if trace.lost {
                break;
            }
            text.hash(&mut trace.seen);
            // A field is filled in where it is.
            all.push(self.fill(text, Some(at), level + 1, trace));
        }
        all.hash(&mut trace.seen);
        all.into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board_plan::read_tree;
    use serde_json::json;

    fn world(body: &str, project: Value) -> World {
        let text = format!("(kicad_pcb (version 20260206) {body})");
        let root = read_tree(text.as_bytes()).unwrap();
        World::read(&root, Some(&project), "b.kicad_pcb")
    }

    fn part(reference: &str, more: &str) -> String {
        format!(
            "(footprint \"lib:{reference}_fp\" (layer \"F.Cu\") (uuid \"id-{reference}\") \
             (property \"Reference\" \"{reference}\") {more})"
        )
    }

    #[test]
    fn names_are_looked_up_where_kicad_does() {
        let u1 = part(
            "U1",
            "(property \"Value\" \"V1\") (property \"Note\" \"n ${VALUE}\") \
             (sheetname \"/power\") (pad \"1\" smd rect (net 3 \"/a/GND\") (pinfunction \"VSS\"))",
        );
        let u2 = part("U2", "(property \"Value\" \"V2\")");
        let body = format!("(title_block (rev \"R\")) (property \"P\" \"prop\") {u1} {u2}");
        let world = world(
            &body,
            json!({ "text_variables": { "A": "FILE", "D": "x${E}", "E": "e", "VALUE": "V" } }),
        );
        for (text, owner, want) in [
            ("${${A}NAME}", None, "b.kicad_pcb"),
            ("${D}", None, "xe"),
            ("${REVISION} ${P}", None, "R prop"),
            ("${U1:VALUE} ${u2:VALUE}", None, "V1 V2"),
            ("${id-U1:Note}", None, "n V1"),
            // Its own, and not that of the project or another.
            ("${VALUE}", Some(1), "V2"),
            ("${VALUE}", None, "V"),
            ("${NET_NAME(1)} ${SHORT_NET_NAME(1)}", Some(0), "/a/GND GND"),
            ("${U1:PIN_NAME(1)}", None, "VSS"),
            (
                "${FOOTPRINT_LIBRARY} ${FOOTPRINT_NAME}",
                Some(0),
                "lib U1_fp",
            ),
            ("${FILEPATH}", None, "FILEPATH"),
        ] {
            let got = world.meaning(text, owner);
            assert_eq!(got.text, want, "{text}");
            assert!(got.unknown.is_empty(), "{text}: {:?}", got.unknown);
        }
        let outside = world.meaning("${${A}PATH}", None).outside;
        assert!(outside.contains("FILEPATH"));
        for (text, owner) in [
            ("${SHEETNAME}", Some(0)),
            ("${NOPE}", None),
            ("${U9:VALUE}", None),
        ] {
            assert_eq!(world.meaning(text, owner).unknown.len(), 1, "{text}");
        }
    }

    /// Whatever a text can stand for: if that changed, so does the mark.
    #[test]
    fn a_change_of_any_value_changes_the_mark() {
        let two = |a: &str, b: &str| {
            let fields = |x: &str| format!("(property \"X\" \"{x}\") (property \"Y\" \"${{X}}\")");
            part("U1", &fields(a)) + &part("U2", &fields(b))
        };
        let pad = |net: &str, sheet: &str| {
            let more = format!("(sheetname \"{sheet}\") (pad \"1\" smd rect (net 1 \"{net}\"))");
            part("U1", &more)
        };
        for (text, owner, old, new) in [
            // The same values, but of the other part.
            ("${U1:X}${U2:X}", None, two("a", "b"), two("b", "a")),
            ("${U1:Y} and ${U2:Y}", None, two("a", "b"), two("b", "a")),
            ("${X}", Some(0), two("a", "b"), two("b", "a")),
            ("${NET_NAME(1)}", Some(0), pad("A", ""), pad("B", "")),
            ("${NET_CLASS(1)}", Some(0), pad("A", ""), pad("B", "")),
            // A name that etchy has nothing for.
            ("${SHEETNAME}", Some(0), pad("A", "/x"), pad("A", "/y")),
            ("${WHAT}", Some(0), pad("A", ""), pad("B", "")),
            // A calculation that can make a variable of its own.
            ("@{'$' + '{X}'}", None, two("a", "b"), two("a", "c")),
        ] {
            let mark = |body: &str| world(body, json!({})).meaning(text, owner).mark;
            assert_eq!(mark(&old), mark(&old), "{text}");
            assert_ne!(mark(&old), mark(&new), "{text}");
        }
        let with = |a: &str, class: &str, text: &str| {
            let project = json!({
                "text_variables": { "A": a, "B": "${A}" }, "net_settings": { "x": class }
            });
            world(&pad("N", ""), project).meaning(text, Some(0)).mark
        };
        assert_ne!(with("1", "", "${B}"), with("2", "", "${B}"));
        let class = "${NET_CLASS(1)}";
        assert_ne!(with("1", "p", class), with("1", "q", class));
        // What it does not use does not matter.
        let net = "${NET_NAME(1)}";
        assert_eq!(with("1", "p", net), with("2", "q", net));
    }

    #[test]
    fn text_without_end_is_given_up() {
        let start = std::time::Instant::now();
        let names = "ABCDEFGH".chars();
        let mut project = serde_json::Map::new();
        for (name, next) in names.clone().zip(names.skip(1)) {
            let many = format!("${{{next}}}").repeat(30);
            project.insert(name.into(), many.into());
        }
        project.insert("LOOP".into(), "${LOOP}".into());
        project.insert("H".into(), "h".into());
        for text in ["${A}", &"${".repeat(100_000)] {
            let project = json!({ "text_variables": project.clone() });
            assert!(!world("", project).meaning(text, None).unknown.is_empty());
        }
        let project = json!({ "text_variables": project });
        // KiCad gives this one up as well.
        world("", project).meaning("${LOOP}", None);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }
}
