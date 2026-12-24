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
use etchy_circuit::{check_board, BoardNet, BoardPins, BoardResult, Circuit, Pin};
use etchy_kicad::{parse_tree, Limits, Node};
use serde::Deserialize;

use crate::altium_project::from_windows;
use crate::kicad::{read_up_to, way_to};
use crate::opening::Opener;
use crate::python::read_boards_with_python;
use crate::tool::{first_words, Tool};
use crate::work::Work;
use crate::{Cancel, ConvertError};

/// The parts of a `.PcbDoc` that are read, together. Real boards have a few megabytes.
const MAX_STORED: u64 = 100_000_000;
/// The footprints of a `.kicad_pcb` together, and what is kept of their pads.
const MAX_FOOTPRINTS: usize = 100_000_000;
const MAX_KEPT: u64 = 200_000_000;
/// The steps to compare one board. A real one needs a few for each pin.
const MAX_STEPS: u64 = 200_000_000;
/// The number of a part or pad, or the name of a net. Real ones are far shorter.
const MAX_NAME: usize = 1024;
/// The boards of one project.
const MAX_BOARDS: usize = 20;
/// What altium_monkey may answer for all boards of a project.
const MAX_ANSWER: u64 = 200_000_000;
const TIME_LIMIT: Duration = Duration::from_secs(180);

/// The pins of a board by the number of their part, and which of them are on one net.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardNets {
    pub file: PathBuf,
    /// Several pads can have one number, and then the pin has the nets of all of them.
    pub pins: BoardPins,
    /// Parts that the board says are only on it, such as mounting holes.
    pub board_only: BTreeSet<String>,
    pub warnings: Vec<String>,
}

impl BoardNets {
    /// The nets of a pin that a pad with this one goes to. Every pad comes through here: the
    /// names are limited, and what is kept is counted for all of the board together.
    fn pin(
        &mut self,
        part: &str,
        pad: &str,
        net: Option<&BoardNet>,
        work: &Work<'_>,
    ) -> Result<&mut BTreeSet<Option<BoardNet>>, ConvertError> {
        let names = [part, pad, net.map_or("", |net| &net.name)];
        if names.iter().any(|name| name.len() > MAX_NAME) {
            return Err(ConvertError::Design(format!(
                "a part, pad or net of the board has a name of over {MAX_NAME} bytes"
            )));
        }
        work.text(&[names.iter().map(|name| name.len() + 50).sum()])?;
        Ok(self.pins.entry(Pin::new(part, pad)).or_default())
    }

    fn add(
        &mut self,
        part: &str,
        pad: &str,
        net: Option<BoardNet>,
        work: &Work<'_>,
    ) -> Result<(), ConvertError> {
        self.pin(part, pad, net.as_ref(), work)?.insert(net);
        Ok(())
    }

    /// The numbers of the parts that have pads.
    pub fn parts(&self) -> BTreeSet<&str> {
        self.pins.keys().map(|pin| pin.part.as_str()).collect()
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
                 together: {}{}",
                twice[..twice.len().min(10)].join(", "),
                if twice.len() > 10 { " and more" } else { "" }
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

/// For one footprint.
const LIMITS: Limits = Limits {
    max_input_bytes: 50_000_000,
    max_node_count: 2_000_000,
    ..Limits::native()
};

/// Reads a `.kicad_pcb`. No program is run.
pub fn kicad_board_nets(path: &Path, cancel: &Cancel) -> Result<BoardNets, ConvertError> {
    let work = &Work::with(cancel, MAX_FOOTPRINTS as u64, MAX_KEPT);
    let bytes = Opener::new(path).read(path)?;
    let damaged =
        |why: String| ConvertError::Design(format!("{} can't be read: {why}", path.display()));
    let lists_of = lists_in_board(&bytes).map_err(|why| damaged(why.into()))?;
    let read = |list: &&[u8]| {
        // Every one counts for the whole board, and sees whether it was cancelled.
        work.steps(&[list.len()])?;
        parse_tree(list, LIMITS).map_err(|e| damaged(e.to_string()))
    };
    let of = |name: &'static [u8]| {
        let lists = lists_of.iter().filter(move |list| first_word(list) == name);
        lists.copied()
    };
    // Up to version 9 a net has a number, and here is its name.
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for net in of(b"net") {
        let net = read(&net)?;
        if let [_, number, name, ..] = net.as_list().unwrap_or_default() {
            let named = number.as_atom().zip(name.text());
            if let Some((number, name)) = named {
                work.text(&[number.len() + name.len() + 100])?;
                names.insert(number.into(), name.into());
            }
        }
    }
    let mut out = BoardNets {
        file: path.into(),
        ..BoardNets::default()
    };
    let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
    let mut nameless = 0;
    // One after another, since the parts of a large board take a lot of memory.
    for part in of(b"footprint").chain(of(b"module")) {
        let part = &read(&part)?;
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
                    known.map(String::as_str).or(one.text())
                }
                _ => None,
            };
            let net = net.map(without_count).filter(|net| !net.is_empty());
            Some((own, net, is_on_copper(pad)))
        });
        if number.is_empty() || number == "REF**" {
            nameless += usize::from(pads.any(|(_, net, _)| net.is_some()));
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
        for (pad, net, is_on_copper) in pads {
            if net.is_none() && !is_on_copper {
                // It says nothing about the other pads of the pin.
                out.pin(number, pad, None, work)?;
                continue;
            }
            out.add(number, pad, net.map(BoardNet::from), work)?;
        }
    }
    out.check_parts(numbers, nameless);
    Ok(out)
}

/// A pad can be only an opening for paste or in the mask.
fn is_on_copper(pad: &[Node]) -> bool {
    let layers = pad.iter().find(|node| name_of(node) == Some("layers"));
    let layers = layers.and_then(Node::as_list);
    layers.is_none_or(|all| {
        let mut names = all.iter().filter_map(Node::text);
        names.any(|name| name.ends_with(".Cu"))
    })
}

/// Pins that are marked as not connected can share a net on the schematic, and the board
/// counts them: `unconnected-(U1-NC-Pad3)_2`. That is no other connection.
fn without_count(net: &str) -> &str {
    let Some((name, count)) = net.rsplit_once(")_") else {
        return net;
    };
    let is_count = !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit());
    match net.starts_with("unconnected-(") && is_count {
        true => &net[..=name.len()],
        false => net,
    }
}

/// The lists right below the root of a board, as text. Most of a file is copper, which is
/// not needed here and can be far too much to read as a tree.
fn lists_in_board(bytes: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
    let mut out = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    let mut is_new_line = true;
    let mut at = 0;
    let end_of = |from: usize, is_end: fn(&u8) -> bool| {
        let end = bytes[from..].iter().position(is_end);
        end.map_or(bytes.len(), |end| from + end)
    };
    while at < bytes.len() {
        let here = at;
        at += 1;
        let is_first = is_new_line;
        is_new_line = match bytes[here] {
            b'\n' => true,
            blank => is_new_line && blank.is_ascii_whitespace(),
        };
        match bytes[here] {
            blank if blank.is_ascii_whitespace() => {}
            b'"' => loop {
                at = end_of(at.min(bytes.len()), |b| matches!(b, b'"' | b'\\')) + 1;
                if bytes.get(at - 1) != Some(&b'\\') {
                    break;
                }
                at += 1;
            },
            // As in KiCad, a comment is a line that starts with this.
            b'#' if is_first => at = end_of(at, |b| *b == b'\n'),
            b'(' => {
                if depth == 0 && first_word(&bytes[here..]) != b"kicad_pcb" {
                    return Err("it is not a KiCad board");
                }
                depth += 1;
                if depth == 2 {
                    start = here;
                }
            }
            b')' => {
                depth = depth.checked_sub(1).ok_or("it is not a KiCad board")?;
                match depth {
                    // KiCad reads no further either. One of its own demos has more.
                    0 => return Ok(out),
                    1 => out.push(&bytes[start..at]),
                    _ => {}
                }
            }
            // Quotes and `#` inside a word are part of it.
            _ => at = end_of(at, |b| b.is_ascii_whitespace() || matches!(b, b'(' | b')')),
        }
    }
    Err("it ends too early, or is not a KiCad board")
}

/// The word that a list starts with.
fn first_word(list: &[u8]) -> &[u8] {
    let list = list.strip_prefix(b"(").unwrap_or(list).trim_ascii_start();
    let is_end = |b: &u8| b.is_ascii_whitespace() || b"()".contains(b);
    &list[..list.iter().position(is_end).unwrap_or(list.len())]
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
        // One budget for each board.
        let work = Work::with(cancel, MAX_KEPT, MAX_KEPT);
        joined(path, &stored, answer, &work)
    });
    let boards = boards.collect();
    match cancel.is_cancelled() {
        true => Err(ConvertError::Cancelled),
        false => Ok(boards),
    }
}

fn joined(
    path: &Path,
    stored: &Stored,
    answer: Answered,
    work: &Work<'_>,
) -> Result<BoardNets, String> {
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
    let nets: Vec<BoardNet> = answer
        .nets
        .iter()
        .map(|name| {
            let count = same.entry(name).or_default();
            *count += 1;
            BoardNet {
                name: name.clone(),
                copy: *count - 1,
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
            out.add(part.number(), pad, net.cloned(), work)
                .map_err(|e| e.to_string())?;
        }
    }
    out.check_parts(numbers, nameless.len());
    Ok(out)
}

/// The board of a KiCad schematic: the file of the same name beside it.
pub(crate) fn board_beside(root: &Path) -> Option<PathBuf> {
    let board = root.with_extension("kicad_pcb");
    let is_there = Opener::new(root).is_file(&board).unwrap_or(false);
    is_there.then_some(board)
}

/// Checks a KiCad schematic against its board. Nothing that is wrong with the board stops
/// the comparison.
pub(crate) fn beside_kicad(root: &Path, circuit: &Circuit, cancel: &Cancel) -> BoardResult {
    let Some(board) = board_beside(root) else {
        return no_board("there is no board of the same name beside the schematic");
    };
    match kicad_board_nets(&board, cancel) {
        Ok(nets) => compared(root, vec![nets], circuit, cancel).remove(0),
        Err(e) => BoardResult::NotChecked {
            board: Some(way_to(root, &board)),
            why: e.to_string(),
        },
    }
}

fn no_board(why: &str) -> BoardResult {
    BoardResult::NotChecked {
        board: None,
        why: why.into(),
    }
}

/// Checks an Altium project against the boards that it lists. `to_pins` turns the pads of a
/// board into pins of the schematic.
pub(crate) fn listed_in_altium(
    root: &Path,
    boards: &[PathBuf],
    circuit: &Circuit,
    to_pins: impl Fn(BoardNets) -> Result<BoardNets, ConvertError>,
    (tool, forbidden, cancel): (&Tool, &[PathBuf], &Cancel),
) -> Result<Vec<BoardResult>, ConvertError> {
    if boards.is_empty() {
        return Ok(vec![no_board("the project lists no board")]);
    }
    let not_checked = |board: &PathBuf, why: String| BoardResult::NotChecked {
        board: Some(way_to(root, board)),
        why,
    };
    let read = match altium_board_nets(boards, tool, forbidden, cancel) {
        Ok(read) => read,
        Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
        Err(e) => {
            let all = boards.iter().map(|board| not_checked(board, e.to_string()));
            return Ok(all.collect());
        }
    };
    let mut good = Vec::new();
    let mut results = Vec::new();
    for (board, read) in boards.iter().zip(read) {
        match read {
            Err(why) => results.push(not_checked(board, why)),
            Ok(nets) => {
                let parts = nets.parts();
                let known = parts.iter().filter(|p| circuit.parts().contains_key(**p));
                let known = known.count();
                // The board of another design, or a panel of boards.
                if 2 * known < parts.len() || parts.is_empty() {
                    let all = parts.len();
                    let why = format!("only {known} of its {all} parts are on the schematic");
                    results.push(not_checked(board, why));
                } else {
                    match to_pins(nets) {
                        Ok(nets) => good.push(nets),
                        Err(ConvertError::Cancelled) => return Err(ConvertError::Cancelled),
                        Err(e) => results.push(not_checked(board, e.to_string())),
                    }
                }
            }
        }
    }
    if good.is_empty() {
        return Ok(results);
    }
    let mut out = compared(root, good, circuit, cancel);
    out.extend(results);
    match cancel.is_cancelled() {
        true => Err(ConvertError::Cancelled),
        false => Ok(out),
    }
}

/// Compares boards of one design. A part that is on one of them is not missing on another.
fn compared(
    root: &Path,
    boards: Vec<BoardNets>,
    circuit: &Circuit,
    cancel: &Cancel,
) -> Vec<BoardResult> {
    let parts = |board: &BoardNets| -> BTreeSet<String> {
        board.parts().into_iter().map(String::from).collect()
    };
    let all: Vec<BTreeSet<String>> = boards.iter().map(parts).collect();
    let one = |(n, board): (usize, BoardNets)| {
        let way = way_to(root, &board.file);
        let work = Work::with(cancel, MAX_STEPS, 0);
        let count = |steps: usize| work.steps(&[steps]);
        let mut check = match check_board(circuit, &board.pins, &board.board_only, count) {
            Ok(check) => check,
            Err(e) => {
                return BoardResult::NotChecked {
                    board: Some(way),
                    why: e.to_string(),
                }
            }
        };
        let elsewhere = |part: &String| {
            let mut others = all.iter().enumerate().filter(|(other, _)| *other != n);
            others.any(|(_, parts)| parts.contains(part))
        };
        let mut left_out = 0;
        for parts in [&mut check.parts_missing, &mut check.parts_left_out] {
            parts.retain(|part| {
                let is_elsewhere = elsewhere(part);
                if is_elsewhere {
                    left_out += circuit.parts()[part].pins.len();
                }
                !is_elsewhere
            });
        }
        check.pins_not_checked -= left_out;
        BoardResult::Checked {
            board: way,
            check: Box::new(check),
            notes: board.warnings,
        }
    };
    boards.into_iter().enumerate().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::pcb_doc;

    fn kicad(text: &str) -> Result<BoardNets, ConvertError> {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("b.kicad_pcb");
        fs::write(&file, text).unwrap();
        kicad_board_nets(&file, &Cancel::default())
    }

    /// Every pin with its nets, as `R1.1 GND`.
    fn list(board: &BoardNets) -> Vec<String> {
        let name = |net: &Option<BoardNet>| match net {
            None => "-".to_string(),
            Some(net) => net.name.clone() + &"'".repeat(net.copy),
        };
        let pins = board.pins.iter().map(|(pin, nets)| {
            let nets: Vec<String> = nets.iter().map(name).collect();
            format!("{pin} {}", nets.join("+"))
        });
        pins.collect()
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
        assert_eq!(list(&board), ["H1.1 GND", "R1.1 A", "R1.2 B", "U1.1 -+A+B"]);
        assert_eq!(board.board_only, ["H1".to_string()].into());
        assert_eq!(board.parts(), ["H1", "R1", "U1"].into());
        assert!(board.warnings[0].contains("one number") && board.warnings[0].ends_with(": R1"));
        assert!(board.warnings[1].starts_with("1 parts on the board"));
    }

    /// An opening for paste has the number of its pad, and nothing to connect.
    #[test]
    fn a_pad_that_is_not_copper_is_not_unconnected() {
        let board = kicad(
            r#"(kicad_pcb (footprint "U" (property "Reference" "U1")
              (pad "1" smd rect (layers "F.Paste")) (pad "1" smd rect (layers "F.Cu" "F.Mask") (net "A"))
              (pad "2" smd rect (layers "*.Cu")) (pad "2" smd rect (layers "F.Cu") (net "A"))
              (pad "3" smd rect (layers "F.Paste"))))"#,
        );
        assert_eq!(list(&board.unwrap()), ["U1.1 A", "U1.2 -+A", "U1.3 "]);
    }

    /// KiCad 5 writes these without quotes.
    #[test]
    fn a_hash_or_quote_inside_a_word_belongs_to_it() {
        let board = kicad(
            "(kicad_pcb (net 1 /CS#) (net 2 A\"B)\n  # one \" or (\n(module R (fp_text reference R1)
             (pad 1 smd rect (net 1 /CS#)) (pad 2 smd rect (net 2 A\"B)) (pad 3 smd rect (net 1))))",
        );
        assert_eq!(
            list(&board.unwrap()),
            ["R1.1 /CS#", "R1.2 A\"B", "R1.3 /CS#"]
        );
    }

    #[test]
    fn what_is_not_a_board_is_an_error() {
        for text in ["", "(kicad_sch)", "(kicad_pcb", "Gerber"] {
            assert!(kicad(text).is_err(), "{text}");
        }
        assert!(kicad_board_nets(Path::new("/not/there.kicad_pcb"), &Cancel::default()).is_err());
        for text in ["(kicad_pcb))", r#"(kicad_pcb "(footprint")"#] {
            assert!(kicad(text).is_ok(), "{text}");
        }
        assert_eq!(
            without_count("unconnected-(U1-NC-Pad3)_2"),
            "unconnected-(U1-NC-Pad3)"
        );
        for net in ["unconnected-(U1-NC-Pad3)", "N(1)_2", "unconnected-(U1)_x"] {
            assert_eq!(without_count(net), net);
        }
        // Brackets in text, and quotes with a backslash before them.
        let text = r#"(kicad_pcb
            # a ") comment
            (footprint "a)\" (net" (property "Reference" "R1")
            (pad "1" smd rect (net "N(1)\\"))))"#;
        assert_eq!(list(&kicad(text).unwrap()), [r"R1.1 N(1)\"]);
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
        let cancel = Cancel::default();
        let own =
            |stored: &Stored, answer| joined(path, stored, answer, &Work::with(&cancel, 0, 10_000));
        let board = own(&stored(3, 7), answer()).unwrap();
        // The number that the board shows, and nets of one name as two.
        let expected = ["R1_CH1.1 A", "R1_CH1.2 A'", "U1.3 -", "U1.EP GND"];
        assert_eq!(list(&board), expected);
        assert!(board.warnings[0].starts_with("1 parts"));
        let e = own(&stored(3, 8), answer()).unwrap_err();
        assert!(e.contains("7 of its 8 pads"), "{e}");
        assert!(own(&stored(4, 7), answer()).is_err());
        let mut other = answer();
        other.nets[0] = "B".into();
        assert!(own(&stored(3, 7), other).is_err());
        let mut out_of_range = answer();
        out_of_range.pads[0].2 = Some(9);
        assert!(own(&stored(3, 7), out_of_range).is_err());
    }

    /// Limits hold for a board and not for each of its footprints.
    #[test]
    fn what_a_board_can_take_is_limited() {
        let cancel = Cancel::default();
        let long = "N".repeat(MAX_NAME + 1);
        for (part, net) in [("R1", long.as_str()), (long.as_str(), "N")] {
            let text = format!(
                r#"(kicad_pcb (footprint "R" (property "Reference" "{part}") (pad "1" smd rect (net "{net}"))))"#
            );
            let e = kicad(&text).unwrap_err().to_string();
            assert!(e.contains("a name of over 1024 bytes"), "{e}");
        }
        // Also for a pad that is not on copper.
        let text = format!(
            r#"(kicad_pcb (footprint "R" (property "Reference" "R1") (pad "{long}" smd rect (layers "F.Paste"))))"#
        );
        assert!(kicad(&text).is_err());
        let mut board = BoardNets::default();
        let work = Work::with(&cancel, 0, 1_000);
        assert!((0..100).any(|n| board.pin("R1", &n.to_string(), None, &work).is_err()));
        let mut board = BoardNets::default();
        let work = Work::with(&cancel, 0, 1_000);
        let mut add = |n: usize| board.add(&format!("R{n}"), "1", Some("NET".into()), &work);
        assert!(add(1).is_ok());
        assert!((2..100).any(|n| add(n).is_err()));

        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("b.kicad_pcb");
        fs::write(&file, r#"(kicad_pcb (footprint "R"))"#).unwrap();
        assert!(kicad_board_nets(&file, &cancel).is_ok());
        cancel.cancel();
        let read = kicad_board_nets(&file, &cancel);
        assert!(matches!(read, Err(ConvertError::Cancelled)));
    }
}
