//! Which pins a board joins, from the parts, pads and nets that the board file stores.
//!
//! This is a second answer to what is connected, so nothing of the schematic goes into
//! it. A `.kicad_pcb` is read here. A `.PcbDoc` is read by altium_monkey, from a copy that
//! holds only its parts, pads and nets.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use cfb::CompoundFile;
use etchy_circuit::Pin;
use etchy_kicad::{parse_tree, Limits, Node};
use serde::Deserialize;

use crate::altium_project::from_windows;
use crate::kicad::read_up_to;
use crate::opening::Opener;
use crate::python::read_boards_with_python;
use crate::tool::{first_words, Tool};
use crate::{Cancel, ConvertError};

/// The parts of a `.PcbDoc` that are read, together. Real boards have a few megabytes.
const MAX_STORED: u64 = 100_000_000;
/// The boards of one project.
const MAX_BOARDS: usize = 20;
/// What altium_monkey may answer for all boards of a project.
const MAX_ANSWER: u64 = 200_000_000;
const TIME_LIMIT: Duration = Duration::from_secs(180);

/// The pins of a board by the number of their part, and which of them are on one net.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardNets {
    pub file: PathBuf,
    /// Pads with a net. Several pads can have one number, and then the pin is on the nets
    /// of all of them.
    pub pins: BTreeMap<Pin, BTreeSet<String>>,
    /// Pads that are on no net.
    pub unconnected: BTreeSet<Pin>,
    /// Parts that the board says are only on it, such as mounting holes.
    pub board_only: BTreeSet<String>,
    pub warnings: Vec<String>,
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what))
}

impl BoardNets {
    fn add(&mut self, part: &str, pad: &str, net: Option<&str>) {
        let pin = Pin::new(part, pad);
        match net.filter(|net| !net.is_empty()) {
            Some(net) => {
                self.unconnected.remove(&pin);
                self.pins.entry(pin).or_default().insert(net.into());
            }
            None if self.pins.contains_key(&pin) => {}
            None => {
                self.unconnected.insert(pin);
            }
        }
    }

    /// The numbers of the parts that have pads.
    pub fn parts(&self) -> BTreeSet<&str> {
        let pins = self.pins.keys().chain(&self.unconnected);
        pins.map(|pin| pin.part.as_str()).collect()
    }

    /// What stands in the way of telling the pads apart.
    fn check_parts(&mut self, numbers: BTreeMap<String, usize>, nameless: usize) {
        let twice: Vec<String> = numbers
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(number, _)| number)
            .collect();
        if !twice.is_empty() {
            self.warnings.push(format!(
                "several parts on the board have one number, and their pads are taken \
                 together: {}",
                twice.join(", ")
            ));
        }
        if nameless > 0 {
            self.warnings.push(format!(
                "{nameless} parts on the board with pads on a net have no number, and are not \
                 checked"
            ));
        }
    }
}

/// Reads a `.kicad_pcb`. No program is run.
pub fn kicad_board_nets(path: &Path) -> Result<BoardNets, ConvertError> {
    let bytes = Opener::new(path).read(path)?;
    let shown = path.display();
    let root = parse_tree(&bytes, Limits::native())
        .map_err(|e| ConvertError::Design(format!("{shown} can't be read: {e}")))?;
    drop(bytes);
    if name_of(&root) != Some("kicad_pcb") {
        return bad(format!("{shown} is not a KiCad board"));
    }
    // Up to version 9 a net has a number, and here is its name.
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    for net in lists(&root, "net") {
        if let [_, number, name, ..] = net.as_list().unwrap_or_default() {
            names.extend(number.as_atom().zip(name.text()));
        }
    }
    let mut out = BoardNets {
        file: path.into(),
        ..BoardNets::default()
    };
    let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
    let mut nameless = 0;
    let old_name = lists(&root, "module");
    for part in lists(&root, "footprint").chain(old_name) {
        let number = number_of(part).unwrap_or_default().trim();
        let mut pads = lists(part, "pad").filter_map(|pad| {
            let pad = pad.as_list()?;
            let own = pad.get(1)?.text().filter(|own| !own.is_empty())?;
            let net = pad.iter().find(|node| name_of(node) == Some("net"));
            let net = match net.and_then(Node::as_list) {
                // The name is there as well, or only the name, or only the number.
                Some([_, _, name, ..]) => name.text(),
                Some([_, one]) => {
                    let known = one.as_atom().and_then(|number| names.get(number));
                    known.copied().or(one.text())
                }
                _ => None,
            };
            Some((own, net))
        });
        if number.is_empty() || number == "REF**" {
            nameless += usize::from(pads.any(|(_, net)| net.is_some_and(|net| !net.is_empty())));
            continue;
        }
        *numbers.entry(number.into()).or_default() += 1;
        let is_board_only = lists(part, "attr")
            .filter_map(Node::as_list)
            .flatten()
            .any(|word| word.as_atom() == Some("board_only"));
        if is_board_only {
            out.board_only.insert(number.into());
        }
        for (pad, net) in pads {
            out.add(number, pad, net);
        }
    }
    out.check_parts(numbers, nameless);
    Ok(out)
}

fn name_of(node: &Node) -> Option<&str> {
    node.as_list()?.first()?.as_atom()
}

fn lists<'a>(node: &'a Node, name: &'a str) -> impl Iterator<Item = &'a Node> {
    let children = node.as_list().unwrap_or_default().iter();
    children.filter(move |child| name_of(child) == Some(name))
}

/// The number of a part. Until version 7 it is a text and since then a property.
fn number_of(part: &Node) -> Option<&str> {
    let property = lists(part, "property").filter_map(Node::as_list);
    let property = property.filter(|p| p.get(1).and_then(Node::text) == Some("Reference"));
    let text = lists(part, "fp_text").filter_map(Node::as_list);
    let text = text.filter(|t| t.get(1).and_then(Node::text) == Some("reference"));
    property.chain(text).find_map(|p| p.get(2)?.text())
}

/// The storages of a `.PcbDoc` that the copy has. The number of a part is a text on the
/// board as well, and in a repeated sheet only that is the one it really has.
const PARTS: &str = "Components6";
const NETS: &str = "Nets6";
const PADS: &str = "Pads6";
const TEXTS: [&str; 2] = ["Texts6", "WideStrings6"];

/// The values that the copy has of a part or a net. No path or library is among them.
const KEPT: [&str; 7] = [
    "LAYER",
    "NAME",
    "ROTATION",
    "SOURCEDESIGNATOR",
    "UNIQUEID",
    "X",
    "Y",
];

/// A board as etchy reads it, to see that altium_monkey leaves nothing out.
struct Stored {
    copy: Vec<u8>,
    parts: usize,
    nets: Vec<String>,
    pads: usize,
}

/// Reads the records of a `.PcbDoc` and writes a copy with nothing else.
fn read_stored(path: &Path) -> Result<Stored, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut file = CompoundFile::open(file).map_err(|_| "it is not an Altium board")?;
    let mut left = MAX_STORED;
    let mut stream = |name: String| -> Result<Option<Vec<u8>>, String> {
        if !file.is_stream(&name) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.open_stream(&name)
            .and_then(|s| s.take(left + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("its {name} can't be read: {e}"))?;
        left = left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| format!("its parts and pads are over {} MB", MAX_STORED / 1_000_000))?;
        Ok(Some(bytes))
    };
    let failed = |e: std::io::Error| format!("a copy can't be made: {e}");
    let mut copy = CompoundFile::create(Cursor::new(Vec::new())).map_err(failed)?;
    let header = stream("FileHeader".into())?.ok_or("it is not an Altium board")?;
    let mut write = |name: &str, bytes: &[u8]| {
        let mut out = copy.create_stream(name)?;
        out.write_all(bytes)
    };
    write("FileHeader", &header).map_err(failed)?;
    let mut storages = Vec::new();
    for storage in [PARTS, NETS, PADS].into_iter().chain(TEXTS) {
        let data = stream(format!("{storage}/Data"))?;
        let count = stream(format!("{storage}/Header"))?;
        if data.is_none() && !TEXTS.contains(&storage) {
            return Err(format!("it has no {storage}"));
        }
        storages.push((storage, data, count));
    }
    let (mut parts, mut nets, mut pads) = (0, Vec::new(), 0);
    for (storage, data, count) in storages {
        let Some(data) = data else { continue };
        let number = count.as_deref().and_then(|c| c.first_chunk::<4>());
        let number = number.map_or(0, |bytes| u32::from_le_bytes(*bytes) as usize);
        let data = match storage {
            PARTS | NETS => {
                let records = records(&data).ok_or(format!("its {storage} is damaged"))?;
                if records.len() != number {
                    return Err(format!(
                        "it states {number} records in {storage} and has {}",
                        records.len()
                    ));
                }
                match storage {
                    PARTS => parts = number,
                    _ => nets = records.iter().map(|r| net_name(r)).collect(),
                }
                records.iter().flat_map(|r| kept(r)).collect()
            }
            PADS => {
                pads = number;
                data
            }
            _ => data,
        };
        copy.create_storage(storage).map_err(failed)?;
        for (name, bytes) in [
            ("Header", &(number as u32).to_le_bytes()[..]),
            ("Data", &data),
        ] {
            copy.create_stream(format!("{storage}/{name}"))
                .and_then(|mut out| out.write_all(bytes))
                .map_err(failed)?;
        }
    }
    copy.flush().map_err(failed)?;
    Ok(Stored {
        copy: copy.into_inner().into_inner(),
        parts,
        nets,
        pads,
    })
}

/// The records of a stream, each with its length before it.
fn records(mut data: &[u8]) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    while let Some((length, rest)) = data.split_first_chunk::<4>() {
        let length = u32::from_le_bytes(*length) as usize;
        let (record, rest) = rest.split_at_checked(length)?;
        out.push(record.strip_suffix(b"\0").unwrap_or(record));
        data = rest;
    }
    data.is_empty().then_some(out)
}

fn pieces(record: &[u8]) -> impl Iterator<Item = (String, &[u8])> {
    record.split(|b| *b == b'|').filter_map(|piece| {
        let at = piece.iter().position(|b| *b == b'=')?;
        let key = String::from_utf8_lossy(&piece[..at]).to_uppercase();
        Some((key, &piece[at + 1..]))
    })
}

fn net_name(record: &[u8]) -> String {
    let mut names = pieces(record).filter(|(key, _)| key == "NAME");
    names
        .next()
        .map_or(String::new(), |(_, name)| from_windows(name))
}

/// The record for the copy, with its length.
fn kept(record: &[u8]) -> Vec<u8> {
    let mut text = Vec::new();
    for (key, value) in pieces(record) {
        if KEPT.contains(&key.trim_start_matches("%UTF8%")) {
            text.extend([b"|", key.as_bytes(), b"=", value].concat());
        }
    }
    text.push(0);
    [&(text.len() as u32).to_le_bytes()[..], &text].concat()
}

#[derive(Deserialize)]
struct Answer {
    boards: Vec<Answered>,
}

#[derive(Deserialize)]
struct Answered {
    problem: Option<String>,
    #[serde(default)]
    parts: Vec<Part>,
    #[serde(default)]
    nets: Vec<String>,
    /// The place of the part in the list, the number and the place of the net.
    #[serde(default)]
    pads: Vec<(Option<usize>, String, Option<usize>)>,
}

#[derive(Deserialize)]
struct Part {
    /// Its number as the part stores it.
    stored: String,
    /// The texts on the board that show its number.
    shown: Vec<String>,
}

impl Part {
    fn number(&self) -> &str {
        match &self.shown[..] {
            [one] if !one.trim().is_empty() && !one.starts_with('.') => one.trim(),
            _ => self.stored.trim(),
        }
    }
}

/// Reads `.PcbDoc` files with altium_monkey. A board that can't be read is an error of its
/// own. The outer error is only for a problem with the program, or if it was cancelled.
#[allow(clippy::type_complexity)]
pub fn altium_board_nets(
    paths: &[PathBuf],
    tool: &Tool,
    forbidden: &[PathBuf],
    cancel: &Cancel,
) -> Result<Vec<Result<BoardNets, String>>, ConvertError> {
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let temp = tempfile::tempdir().map_err(failed)?;
    let folder = temp.path().join("boards");
    fs::create_dir(&folder).map_err(failed)?;
    let mut stored = Vec::new();
    for (n, path) in paths.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(ConvertError::Cancelled);
        }
        let read = match (n < MAX_BOARDS, Opener::new(path).is_file(path)) {
            (false, _) => Err(format!("the project has over {MAX_BOARDS} boards")),
            (_, Err(e)) => Err(e.to_string()),
            (_, Ok(false)) => Err("there is no such file".into()),
            (_, Ok(true)) => read_stored(path),
        };
        if let Ok(read) = &read {
            fs::write(folder.join(format!("{n:03}.PcbDoc")), &read.copy).map_err(failed)?;
        }
        // Only the numbers are needed from here on.
        stored.push(read.map(|read| Stored {
            copy: Vec::new(),
            ..read
        }));
    }
    let mut answers = Vec::new();
    if stored.iter().any(Result::is_ok) {
        let output = temp.path().join("answer.json");
        let out = read_boards_with_python(tool, &folder, &output, forbidden, TIME_LIMIT, cancel)?;
        let (name, version) = (&tool.name, &tool.version);
        if !out.ok {
            let said = first_words(&out);
            let last = said.lines().last().unwrap_or_default();
            return Err(ConvertError::Tool(format!(
                "{name} {version} could not read the board: {last}"
            )));
        }
        let json = read_up_to(&output, MAX_ANSWER + 1).map_err(failed)?;
        let answer: Answer = serde_json::from_slice(&json).map_err(|e| {
            ConvertError::Tool(format!("{name} {version} gave an unknown answer: {e}"))
        })?;
        answers = answer.boards;
    }
    if answers.len() != stored.iter().filter(|s| s.is_ok()).count() {
        return Err(ConvertError::Tool("a board is not in the answer".into()));
    }
    let mut answers = answers.into_iter();
    let boards = paths.iter().zip(stored).map(|(path, stored)| {
        let stored = stored?;
        let answer = answers.next().ok_or("it is not in the answer")?;
        joined(path, &stored, answer)
    });
    Ok(boards.collect())
}

fn joined(path: &Path, stored: &Stored, answer: Answered) -> Result<BoardNets, String> {
    if let Some(problem) = answer.problem {
        return Err(format!("altium_monkey could not read it: {problem}"));
    }
    for (what, got, has) in [
        ("parts", answer.parts.len(), stored.parts),
        ("pads", answer.pads.len(), stored.pads),
        ("nets", answer.nets.len(), stored.nets.len()),
    ] {
        if got != has {
            return Err(format!("altium_monkey read {got} of its {has} {what}"));
        }
    }
    if answer.nets != stored.nets {
        return Err("altium_monkey has other names for its nets".into());
    }
    let mut out = BoardNets {
        file: path.into(),
        ..BoardNets::default()
    };
    let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
    for part in &answer.parts {
        if !part.number().is_empty() {
            *numbers.entry(part.number().into()).or_default() += 1;
        }
    }
    // Two nets of one name are still two.
    let mut same: BTreeMap<&str, usize> = BTreeMap::new();
    let nets: Vec<String> = answer
        .nets
        .iter()
        .map(|name| {
            let count = same.entry(name).or_default();
            *count += 1;
            match *count {
                1 => name.clone(),
                n => format!("{name} ({n})"),
            }
        })
        .collect();
    let mut nameless: BTreeSet<usize> = BTreeSet::new();
    for (part, pad, net) in &answer.pads {
        // A pad that belongs to no part, such as a test point.
        let Some(at) = part else { continue };
        let Some(part) = answer.parts.get(*at) else {
            return Err("a pad belongs to a part that is not there".into());
        };
        let net = match net {
            None => None,
            Some(net) => Some(
                nets.get(*net)
                    .ok_or("a pad is on a net that is not there")?,
            ),
        };
        let pad = pad.trim();
        if part.number().is_empty() {
            nameless.extend(net.map(|_| at));
        } else if !pad.is_empty() {
            out.add(part.number(), pad, net.map(String::as_str));
        }
    }
    out.check_parts(numbers, nameless.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::pcb_doc;

    fn kicad(text: &str) -> Result<BoardNets, ConvertError> {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("b.kicad_pcb");
        fs::write(&file, text).unwrap();
        kicad_board_nets(&file)
    }

    /// Every pin with its nets, as `R1.1 GND`.
    fn list(board: &BoardNets) -> Vec<String> {
        let pins = board.pins.iter().map(|(pin, nets)| {
            let nets: Vec<&str> = nets.iter().map(String::as_str).collect();
            format!("{pin} {}", nets.join("+"))
        });
        let alone = board.unconnected.iter().map(|pin| format!("{pin} -"));
        pins.chain(alone).collect()
    }

    #[test]
    fn pads_and_nets_of_each_kicad_format_are_read() {
        let old = r#"(kicad_pcb (version 20171130) (net 0 "") (net 1 GND) (net 2 "Net-(R1-Pad2)")
            (module R (layer F.Cu) (path /5A)
              (fp_text reference R1 (at 0 0)) (fp_text value 1k (at 0 0))
              (pad 1 smd rect (at 0 0) (net 1 GND)) (pad 2 smd rect (net 2 "Net-(R1-Pad2)"))
              (pad 3 smd rect) (pad "" np_thru_hole circle (net 1 GND))))"#;
        let numbered = r#"(kicad_pcb (version 20240108) (net 0 "") (net 1 "GND") (net 2 "Net-(R1-Pad2)")
            (footprint "x:R" (property "Value" "1k") (property "Reference" "R1")
              (pad "1" smd rect (net 1 "GND")) (pad "2" smd rect (net 2)) (pad "3" smd rect (net 0 ""))))"#;
        let named = r#"(kicad_pcb (version 20260101)
            (footprint "x:R" (property "Reference" "R1")
              (pad "1" smd rect (net "GND")) (pad "2" smd rect (net "Net-(R1-Pad2)")) (pad "3" smd rect)))"#;
        for text in [old, numbered, named] {
            let board = kicad(text).unwrap();
            assert_eq!(list(&board), ["R1.1 GND", "R1.2 Net-(R1-Pad2)", "R1.3 -"]);
            assert!(board.warnings.is_empty());
        }
        // A net that is called like a number.
        let digits = r#"(kicad_pcb (footprint "R" (property "Reference" "R1") (pad "1" smd rect (net "5"))))"#;
        assert_eq!(list(&kicad(digits).unwrap()), ["R1.1 5"]);
    }

    #[test]
    fn pads_with_one_number_and_parts_without_one_are_told() {
        let board = kicad(
            r#"(kicad_pcb
            (footprint "U" (property "Reference" "U1")
              (pad "1" smd rect) (pad "1" smd rect (net "A")) (pad "1" smd rect (net "B")) (pad "1" smd rect))
            (footprint "H" (attr board_only exclude_from_bom) (property "Reference" "H1") (pad "1" thru_hole circle (net "GND")))
            (footprint "L" (property "Reference" "") (pad "1" smd rect (net "GND")))
            (footprint "L" (property "Reference" "REF**") (pad "1" smd rect))
            (footprint "R" (property "Reference" "R1") (pad "1" smd rect (net "A")))
            (footprint "R" (property "Reference" "R1") (pad "2" smd rect (net "B"))))"#,
        )
        .unwrap();
        assert_eq!(list(&board), ["H1.1 GND", "R1.1 A", "R1.2 B", "U1.1 A+B"]);
        assert_eq!(board.board_only, ["H1".to_string()].into());
        assert_eq!(board.parts(), ["H1", "R1", "U1"].into());
        assert!(board.warnings[0].contains("one number") && board.warnings[0].ends_with(": R1"));
        assert!(board.warnings[1].starts_with("1 parts on the board"));
    }

    #[test]
    fn what_is_not_a_board_is_an_error() {
        for text in ["", "(kicad_sch)", "(kicad_pcb", "Gerber"] {
            assert!(kicad(text).is_err(), "{text}");
        }
        assert!(kicad_board_nets(Path::new("/not/there.kicad_pcb")).is_err());
    }

    fn stored(bytes: &[u8]) -> Result<Stored, String> {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("b.PcbDoc");
        fs::write(&file, bytes).unwrap();
        read_stored(&file)
    }

    #[test]
    fn the_copy_of_an_altium_board_has_only_parts_pads_and_nets() {
        let part = r"|SOURCEDESIGNATOR=R1|SOURCEFOOTPRINTLIBRARY=C:\SECRET.PcbLib|PATTERN=SECRET";
        let bytes = pcb_doc(&[part], &["|NAME=GND|COLOR=1"], &["0,1,0"; 7]);
        let read = stored(&bytes).unwrap();
        assert_eq!((read.parts, read.pads), (1, 7));
        assert_eq!(read.nets, ["GND"]);
        let has = |text: &[u8]| read.copy.windows(text.len()).any(|w| w == text);
        assert!(!has(b"SECRET") && has(b"|SOURCEDESIGNATOR=R1") && has(b"|NAME=GND"));
        // Records that are cut off, or fewer than stated.
        assert!(stored(b"x").is_err());
        assert!(stored(&bytes[..bytes.len() / 2]).is_err());
        assert_eq!(records(&[9, 0, 0, 0, 1]), None);
        assert_eq!(records(&[1, 0]), None);
    }

    #[test]
    fn an_answer_has_to_have_all_of_the_board() {
        let stored = |parts, pads| Stored {
            copy: vec![],
            parts,
            nets: vec!["A".into(), "A".into(), "GND".into()],
            pads,
        };
        let answer = || -> Answered {
            serde_json::from_str(
                r#"{"parts": [{"stored": "R1", "shown": ["R1_CH1"]}, {"stored": "U1", "shown": [".Designator"]},
                    {"stored": "", "shown": []}],
                "nets": ["A", "A", "GND"],
                "pads": [[0, "1", 0], [0, "2", 1], [1, "EP", 2], [1, "", 2], [1, "3", null], [null, "1", 2], [2, "1", 2]]}"#,
            )
            .unwrap()
        };
        let path = Path::new("b.PcbDoc");
        let board = joined(path, &stored(3, 7), answer()).unwrap();
        // The number that the board shows, and nets of one name as two.
        let expected = ["R1_CH1.1 A", "R1_CH1.2 A (2)", "U1.EP GND", "U1.3 -"];
        assert_eq!(list(&board), expected);
        assert!(board.warnings[0].starts_with("1 parts"));
        let e = joined(path, &stored(3, 8), answer()).unwrap_err();
        assert!(e.contains("7 of its 8 pads"), "{e}");
        assert!(joined(path, &stored(4, 7), answer()).is_err());
        let mut other = answer();
        other.nets[0] = "B".into();
        assert!(joined(path, &stored(3, 7), other).is_err());
        let mut out_of_range = answer();
        out_of_range.pads[0].2 = Some(9);
        assert!(joined(path, &stored(3, 7), out_of_range).is_err());
    }
}
