//! Reading one Altium schematic sheet, a `.SchDoc`, and writing the copy that
//! altium_monkey reads.
//!
//! altium_monkey leaves things out without an error: a sheet it can't read, or records
//! past the number that the file states. So etchy reads for itself which parts, pins,
//! wires and lower sheets there are. It does not work out nets.
//!
//! The file is an OLE compound file. Its `FileHeader` stream has one record after
//! another, each a list of `|NAME=value`.
//!
//! altium_monkey may understand something in a file that etchy does not, and then what
//! etchy has checked is not what it reads. So only what is listed here is accepted, and
//! every record of the copy is written anew from the names and values that etchy read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};
use std::ops::Range;

use crate::altium_fields::Made;
use crate::altium_project::from_windows;
use crate::work::Work;
use crate::ConvertError;

pub(crate) const MAIN: &str = "FileHeader";
/// Harnesses and other later additions to the format.
const MORE: &str = "Additional";

/// The kinds of record that a sheet can have. One of a kind that is not here could be a
/// new way to connect things.
const KINDS: [u16; 46] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 22, 25, 26, 27, 28, 29, 30, 31,
    32, 33, 34, 37, 39, 41, 43, 44, 45, 46, 47, 48, 209, 211, 215, 216, 217, 218, 225, 226,
];

/// Those that the later stream can have: harnesses, notes and areas.
const LATER_KINDS: [u16; 8] = [209, 211, 215, 216, 217, 218, 225, 226];

/// Keys for plain numbers or words, refused in UTF-8 on every record: Altium never writes
/// them so, and another program could take that copy for the real one. This is for records
/// where etchy does not read the key itself. What it does read as a number or a switch is
/// refused in UTF-8 by `Record::plain`, whether it is here or not.
const PLAIN_KEYS: [&str; 18] = [
    "COLLAPSED",
    "COMPONENTKIND",
    "CORNER",
    "CURRENTPARTID",
    "DESIMPCOUNT",
    "DISPLAYMODE",
    "DISTANCEFROMTOP",
    "ELECTRICAL",
    "INDEXINSHEET",
    "ISCURRENT",
    "LOCATION",
    "OWNER",
    "PARTCOUNT",
    "PINCONGLOMERATE",
    "PINLENGTH",
    "RECORD",
    "UNIQUEID",
    "WEIGHT",
];

/// Whether this can only be plain: one of those, or the place of a point as in `X12`.
fn is_plain_key(key: &str) -> bool {
    let point = key.strip_prefix(['X', 'Y']).unwrap_or_default();
    let point = point.trim_end_matches("_FRAC").trim_end_matches("SIZE");
    let is_point = key.starts_with(['X', 'Y']) && point.bytes().all(|b| b.is_ascii_digit());
    is_point || PLAIN_KEYS.iter().any(|plain| key.starts_with(plain))
}

/// Parts of the names of what can say a file, a library or a place to get one from. It
/// is all left out of the copy: no net depends on it.
const PLACES: [&str; 14] = [
    "AUTHOR",
    "DATABASE",
    "DATAFILE",
    "DATALINK",
    "DESCRIPTION",
    "FILENAME",
    "GUID",
    "HYPERLINK",
    "LIBRARY",
    "PATH",
    "TEMPLATE",
    "URL",
    "VAULT",
    "VERSIONINFO",
];

/// Whether a record may keep a value with a slash or an ending in the copy. These are
/// the names of nets, pins and parts, where `RESET\` is a name with a line over it.
fn is_name(kind: u16, key: &str) -> bool {
    match key {
        "NAME" => [2, 16, 18, 215, 216, 217, 218].contains(&kind),
        "TEXT" => [17, 25, 32, 34, 217].contains(&kind),
        "HARNESSTYPE" | "DESIGNATOR" | "SWAPIDPART" | "SWAPIDPIN" => true,
        _ => false,
    }
}

/// Whether text could say where a file is. Such text is not in the copy, unless it is a
/// name.
pub(crate) fn could_be_a_file(text: &str) -> bool {
    let ending = text.rsplit_once('.').map_or("", |(_, ending)| ending);
    let is_ending = (3..=8).contains(&ending.len())
        && ending.bytes().all(|b| b.is_ascii_alphanumeric())
        && ending.bytes().any(|b| b.is_ascii_alphabetic());
    text.contains(['\\', '/', ':']) || is_ending
}

/// A point in hundred-thousandths of Altium's unit, which is 10 mil.
pub(crate) type Point = (i64, i64);

#[derive(Debug, Default)]
pub(crate) struct Sheet {
    pub symbols: Vec<Symbol>,
    pub subs: Vec<SubSheet>,
    /// Width and height in Altium's unit, if it is one that etchy knows.
    pub page: Option<(i64, i64)>,
    /// The parameters of the sheet itself.
    pub parameters: Vec<(String, String)>,
    /// What is written on labels, ports and power ports.
    pub labels: BTreeSet<String>,
    /// Every unique id in the file.
    pub ids: BTreeSet<String>,
    pub wires: Vec<Vec<Point>>,
    pub buses: Vec<Vec<Point>>,
    pub harness_lines: Vec<Vec<Point>>,
    /// The names of the ports.
    pub ports: BTreeSet<String>,
    /// What wires, buses and harness lines can meet, besides pins.
    pub things: Vec<Thing>,
    /// Areas whose contents Altium leaves out, as two corners.
    pub masks: Vec<(Point, Point)>,
    /// The bytes of all records.
    pub size: u64,
    streams: Vec<(&'static str, Vec<u8>)>,
    /// Where the copy gets a name or id of etchy's own: the stream, the record and
    /// what is written there.
    places: Vec<Place>,
}

#[derive(Debug)]
struct Place {
    record: Range<usize>,
    is: Is,
}

#[derive(Debug)]
enum Is {
    Symbol(usize),
    Pin(usize, usize),
    /// Some files have the id of a pin in a parameter of it.
    PinParameter(usize, usize),
    Sub(usize),
    SubFile(usize),
    /// A port or sheet entry.
    Thing(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum What {
    Label,
    PowerPort,
    OffSheet,
    Port,
    /// With the number of its sheet symbol.
    SheetEntry(usize),
    /// With the number of its connector among the things.
    HarnessEntry(usize),
    /// The point of a harness connector where the harness goes on.
    Connector,
    BusEntry,
    Junction,
}

/// Something that connects where it is met.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Thing {
    pub what: What,
    pub name: String,
    /// The harness type. A single net has none.
    pub harness: String,
    /// One point, or the two ends of a port or bus entry.
    pub at: Vec<Point>,
    /// What is unusual about how it is drawn. The point is then not certain.
    pub unusual: Option<&'static str>,
}

/// A box with entries on its sides.
#[derive(Clone, Copy, Debug)]
struct Frame {
    left: i64,
    top: i64,
    width: i64,
    height: i64,
}

impl Frame {
    fn new(record: &Record<'_>) -> Result<Self, String> {
        let (left, top) = record.place("LOCATION.X", "LOCATION.Y")?;
        let (width, height) = record.place("XSIZE", "YSIZE")?;
        Ok(Self {
            left,
            top,
            width,
            height,
        })
    }

    /// The entry that a record is.
    fn entry(&self, record: &Record<'_>, what: What) -> Result<Thing, String> {
        // In tens of the unit, and the rest in hundred-thousandths.
        let along = record.number("DISTANCEFROMTOP")? * 1_000_000
            + record.number("DISTANCEFROMTOP_FRAC1")?;
        let right = self.left + self.width;
        let (side, at) = match record.number("SIDE")? {
            0 => (None, (self.left, self.top - along)),
            1 => (None, (right, self.top - along)),
            2 => (Some("at the top"), (self.left + along, self.top)),
            3 => (
                Some("at the bottom"),
                (self.left + along, self.top - self.height),
            ),
            _ => return Err("it has an entry on an unknown side".into()),
        };
        let mut keys = record.0.keys();
        let is_other =
            keys.any(|key| key.contains("DISTANCEFROMTOP_") && key != "DISTANCEFROMTOP_FRAC1");
        Ok(Thing {
            what,
            name: record.text("NAME"),
            harness: record.text("HARNESSTYPE"),
            at: vec![at],
            unusual: side.or(is_other.then_some("at a distance that etchy does not know")),
        })
    }
}

/// One symbol on a sheet. A part can have several.
#[derive(Clone, Debug, Default)]
pub(crate) struct Symbol {
    pub id: String,
    pub designator: String,
    /// From 1.
    pub unit: u64,
    /// Which of the symbol's drawings is used.
    display_mode: i64,
    pub location: Point,
    /// Etchy's own fields, such as the footprint.
    pub fields: BTreeMap<&'static str, String>,
    /// The parameters in the order of the file. A name can be there twice.
    pub parameters: Vec<(String, String)>,
    /// The pads of the current footprint by pin, where they are called otherwise.
    pub pads: BTreeMap<String, String>,
    pub pins: Vec<SymbolPin>,
}

#[derive(Clone, Debug)]
pub(crate) struct SymbolPin {
    /// Without blanks at the ends. altium_monkey leaves them out too.
    pub number: String,
    /// As it is in the file.
    pub written: String,
    pub name: String,
    pub electrical: &'static str,
    /// Where a wire connects.
    pub end: Point,
    pub hidden: bool,
    /// The net that Altium joins a hidden pin to by name.
    pub hidden_net: Option<String>,
}

/// A sheet symbol: another sheet drawn as a box.
#[derive(Clone, Debug, Default)]
pub(crate) struct SubSheet {
    pub id: String,
    pub location: Point,
    /// Width and height. The location is the upper left corner.
    pub size: Point,
    pub name: String,
    pub file: String,
    /// The names of its entries, where nets go in and out.
    pub entries: Vec<String>,
    pub parameters: Vec<(String, String)>,
}

pub(crate) const KIND: &str = Made::Kind.name();
/// The kind that Altium has no net for, such as a logo.
pub(crate) const GRAPHICAL: &str = "graphical";

fn kind_name(kind: &str) -> String {
    match kind {
        "0" => "standard",
        "1" => "mechanical",
        "2" => GRAPHICAL,
        "3" => "net tie, in the BOM",
        "4" => "net tie",
        "5" => "standard, not in the BOM",
        "6" => "jumper",
        other => return format!("kind {other}"),
    }
    .into()
}

fn electrical(number: &str) -> Option<&'static str> {
    Some(match number {
        "" | "0" => "input",
        "1" => "bidirectional",
        "2" => "output",
        "3" => "open collector",
        "4" => "passive",
        "5" => "high impedance",
        "6" => "open emitter",
        "7" => "power",
        _ => return None,
    })
}

/// The values of one record by their names in capitals.
struct Record<'a>(HashMap<String, &'a [u8]>);

/// The names and values in a record, with where each is.
fn pieces(record: &[u8]) -> impl Iterator<Item = (Range<usize>, &[u8], &[u8])> {
    let end = record.iter().rposition(|b| *b != 0).map_or(0, |at| at + 1);
    let mut at = 0;
    record[..end]
        .split(|b| *b == b'|')
        .filter_map(move |piece| {
            let range = at..at + piece.len();
            at = range.end + 1;
            let split = piece.iter().position(|b| *b == b'=')?;
            Some((range, &piece[..split], &piece[split + 1..]))
        })
}

fn capitals(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_uppercase()
}

impl<'a> Record<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self, String> {
        let mut values = HashMap::new();
        for (_, name, value) in pieces(bytes) {
            let name = capitals(name);
            let plain = name.strip_prefix("%UTF8%");
            let known = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
            if name.is_empty() || !plain.unwrap_or(&name).chars().all(known) {
                return Err("a record has a name that Altium does not write".into());
            }
            if let Some(plain) = plain {
                if is_plain_key(plain) || std::str::from_utf8(value).is_err() {
                    return Err(format!("a record has {name}, which Altium does not write"));
                }
            }
            if values.insert(name.clone(), value).is_some() {
                return Err(format!("a record has {name} twice"));
            }
        }
        Ok(Self(values))
    }

    /// What kind of record it is, as a plain number.
    fn kind(&self) -> Result<u16, String> {
        let text = self.plain("RECORD")?.unwrap_or_default();
        let text = String::from_utf8_lossy(text);
        let kind = text.parse::<u16>().ok();
        let plain = kind.filter(|kind| kind.to_string() == text);
        plain
            .filter(|kind| KINDS.contains(kind))
            .ok_or_else(|| format!("it has a record of the unknown kind \"{text}\""))
    }

    /// Text, from the UTF-8 copy that Altium adds where the code page does not have a
    /// letter. In the code page `|` is written as another character.
    fn text(&self, name: &str) -> String {
        if let Some(text) = self.0.get(&format!("%UTF8%{name}")) {
            if let Ok(text) = std::str::from_utf8(text) {
                return text.into();
            }
        }
        let bytes = self.0.get(name).copied().unwrap_or_default();
        from_windows(bytes).replace('\u{17D}', "|")
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name) || self.0.contains_key(&format!("%UTF8%{name}"))
    }

    /// What is not text: a number, a switch or an id. A copy of it in UTF-8 could be what
    /// altium_monkey reads, so nothing that is read here can have one.
    fn plain(&self, name: &str) -> Result<Option<&'a [u8]>, String> {
        let copy = format!("%UTF8%{name}");
        match self.0.contains_key(&copy) {
            true => Err(format!("a record has {copy}, which Altium does not write")),
            false => Ok(self.0.get(name).copied()),
        }
    }

    fn plain_text(&self, name: &str) -> Result<String, String> {
        Ok(from_windows(self.plain(name)?.unwrap_or_default()))
    }

    fn is_on(&self, name: &str) -> Result<bool, String> {
        let value = self.plain(name)?;
        Ok(value.is_some_and(|v| v.eq_ignore_ascii_case(b"T")))
    }

    /// A number, or 0 if it is left out, as Altium does.
    fn number(&self, name: &str) -> Result<i64, String> {
        let Some(text) = self.plain(name)? else {
            return Ok(0);
        };
        let text = String::from_utf8_lossy(text);
        let number = text.parse::<i32>().ok();
        // Any other way to write one could be read otherwise.
        let plain = number.filter(|number| number.to_string() == text);
        plain
            .map(i64::from)
            .ok_or_else(|| format!("{name} is \"{text}\", which is not a plain number"))
    }

    fn place(&self, x: &str, y: &str) -> Result<Point, String> {
        let part = |name: &str| {
            Ok::<_, String>(self.number(name)? * 100_000 + self.number(&format!("{name}_FRAC"))?)
        };
        Ok((part(x)?, part(y)?))
    }
}

/// The records of a stream, each as the range of its bytes.
fn split(stream: &[u8]) -> Result<Vec<Range<usize>>, String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < stream.len() {
        let Some([a, b, c, kind]) = stream.get(at..at + 4).and_then(|h| h.first_chunk::<4>())
        else {
            return Err("it ends in the middle of a record".into());
        };
        let start = at + 4;
        at = start + usize::from(*a) + (usize::from(*b) << 8) + (usize::from(*c) << 16);
        if at > stream.len() {
            return Err("it ends in the middle of a record".into());
        }
        if *kind != 0 {
            return Err(format!("it has a record of the unknown form {kind}"));
        }
        out.push(start..at);
    }
    Ok(out)
}

/// The records after the first one, which states how many there are. altium_monkey
/// reads only that many.
fn counted(stream: &[u8], name: &str) -> Result<Vec<Range<usize>>, String> {
    let mut records = split(stream)?.into_iter();
    let header = records.next().map(|r| &stream[r]).unwrap_or_default();
    let header = Record::new(header)?;
    if !header
        .text("HEADER")
        .contains("Schematic Capture Binary File")
    {
        return Err(format!("its {name} is not that of a schematic"));
    }
    let records: Vec<_> = records.collect();
    let stated = header.number("WEIGHT")?;
    if stated != records.len() as i64 {
        return Err(format!(
            "it states {stated} records in its {name} but has {}",
            records.len()
        ));
    }
    Ok(records)
}

/// Reads a sheet. The error continues "x.SchDoc can't be read: ".
pub(crate) fn read_sheet(bytes: &[u8]) -> Result<Sheet, String> {
    if bytes.starts_with(b"|") {
        return Err("it is saved as text; save it as a binary schematic in Altium".into());
    }
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|_| "it is not an Altium schematic".to_string())?;
    let mut streams = Vec::new();
    for name in [MAIN, MORE] {
        if !file.is_stream(name) {
            if name == MAIN {
                return Err("it is not an Altium schematic".into());
            }
            continue;
        }
        let mut stream = Vec::new();
        // One stream can't be larger than the file. Both could be the same bytes.
        file.open_stream(name)
            .and_then(|s| s.take(bytes.len() as u64 + 1).read_to_end(&mut stream))
            .map_err(|e| format!("its {name} can't be read: {e}"))?;
        if stream.len() > bytes.len() {
            return Err(format!("its {name} is larger than the file"));
        }
        streams.push((name, stream));
    }

    let mut sheet = Sheet::default();
    let mut places = Vec::new();
    {
        let main = &streams[0].1;
        let ranges = counted(main, MAIN)?;
        let records = ranges
            .iter()
            .map(|r| Record::new(&main[r.clone()]))
            .collect::<Result<Vec<_>, _>>()?;
        sheet.take(&records, &ranges, &mut places)?;
        for (name, stream) in &streams[1..] {
            // The harness connector that each of its records is: its box, and which of the
            // sheet's things it is.
            let mut harnesses: HashMap<i64, (Frame, usize)> = HashMap::new();
            let mut typed: BTreeSet<usize> = BTreeSet::new();
            for (n, range) in (0..).zip(counted(stream, name)?) {
                let size = range.len();
                let record = Record::new(&stream[range])?;
                let kind = record.kind()?;
                match kind {
                    215 => {
                        let frame = Frame::new(&record)?;
                        harnesses.insert(n, (frame, sheet.things.len()));
                        sheet.things.push(connector(&record, frame)?);
                    }
                    216 | 217 => {
                        let owner = harnesses.get(&record.number("OWNERINDEX")?);
                        let Some((frame, at)) = owner else {
                            let what = if kind == 216 { "an entry" } else { "a type" };
                            return Err(format!(
                                "it has {what} that belongs to no harness connector"
                            ));
                        };
                        if kind == 216 {
                            let entry = frame.entry(&record, What::HarnessEntry(*at))?;
                            sheet.things.push(entry);
                        } else if !typed.insert(*at) {
                            return Err("a harness connector has two types".into());
                        } else {
                            sheet.things[*at].harness = record.text("TEXT");
                        }
                    }
                    218 => sheet.harness_lines.push(line(&record, size)?),
                    _ => {}
                }
                if !LATER_KINDS.contains(&kind) {
                    return Err(format!("it has a record of kind {kind} in its {name}"));
                }
                sheet.ids.insert(record.plain_text("UNIQUEID")?);
            }
        }
    }
    sheet.size = streams.iter().map(|(_, s)| s.len() as u64).sum();
    sheet.streams = streams;
    sheet.places = places;
    Ok(sheet)
}

impl Sheet {
    fn take(
        &mut self,
        records: &[Record<'_>],
        ranges: &[Range<usize>],
        places: &mut Vec<Place>,
    ) -> Result<(), String> {
        let kinds = records
            .iter()
            .map(Record::kind)
            .collect::<Result<Vec<u16>, _>>()?;
        let mut symbols: HashMap<usize, usize> = HashMap::new();
        let mut subs: HashMap<usize, usize> = HashMap::new();
        let mut frames = Vec::new();
        if kinds.iter().any(|kind| (215..=218).contains(kind)) {
            // altium_monkey does not look for them there.
            return Err(format!("it has a harness in its {MAIN}"));
        }
        let owner = |record: &Record<'_>| {
            let owner = record.number("OWNERINDEX")?;
            usize::try_from(owner).map_err(|_| format!("a record belongs to number {owner}"))
        };
        // A record comes after the one it belongs to in every file that Altium writes,
        // but nothing here depends on it.
        for (n, record) in records.iter().enumerate() {
            let place = |is| Place {
                record: ranges[n].clone(),
                is,
            };
            self.ids.insert(record.plain_text("UNIQUEID")?);
            match kinds[n] {
                1 => {
                    symbols.insert(n, self.symbols.len());
                    places.push(place(Is::Symbol(self.symbols.len())));
                    self.symbols.push(Symbol::new(record)?);
                }
                15 => {
                    subs.insert(n, self.subs.len());
                    frames.push(Frame::new(record)?);
                    places.push(place(Is::Sub(self.subs.len())));
                    self.subs.push(SubSheet {
                        id: record.plain_text("UNIQUEID")?,
                        location: record.place("LOCATION.X", "LOCATION.Y")?,
                        size: record.place("XSIZE", "YSIZE")?,
                        ..SubSheet::default()
                    });
                }
                17 | 25 => {
                    let what = match kinds[n] {
                        25 => What::Label,
                        _ if record.is_on("ISCROSSSHEETCONNECTOR")? => What::OffSheet,
                        _ => What::PowerPort,
                    };
                    self.labels.insert(record.text("TEXT"));
                    self.things.push(Thing {
                        what,
                        name: record.text("TEXT"),
                        harness: String::new(),
                        at: vec![record.place("LOCATION.X", "LOCATION.Y")?],
                        unusual: None,
                    });
                }
                18 => {
                    self.labels.insert(record.text("NAME"));
                    self.ports.insert(record.text("NAME"));
                    places.push(place(Is::Thing(self.things.len())));
                    self.things.push(port(record)?);
                }
                29 | 37 => {
                    let mut at = vec![record.place("LOCATION.X", "LOCATION.Y")?];
                    let what = match kinds[n] {
                        29 => What::Junction,
                        _ => {
                            at.push(record.place("CORNER.X", "CORNER.Y")?);
                            What::BusEntry
                        }
                    };
                    self.things.push(Thing {
                        what,
                        name: String::new(),
                        harness: String::new(),
                        at,
                        unusual: None,
                    });
                }
                26 | 27 => {
                    let points = line(record, ranges[n].len())?;
                    match kinds[n] {
                        26 => self.buses.push(points),
                        _ => self.wires.push(points),
                    }
                }
                31 => self.page = page(record)?,
                211 if !record.is_on("COLLAPSED")? => {
                    let a = record.place("LOCATION.X", "LOCATION.Y")?;
                    let b = record.place("CORNER.X", "CORNER.Y")?;
                    let corners = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));
                    self.masks.push(corners);
                }
                _ => {}
            }
        }
        // The implementation lists and what they are of.
        let mut lists: HashMap<usize, usize> = HashMap::new();
        for (n, record) in records.iter().enumerate() {
            if kinds[n] == 44 {
                if let Some(symbol) = symbols.get(&owner(record)?) {
                    lists.insert(n, *symbol);
                }
            }
        }
        let mut pins: HashMap<usize, (usize, usize)> = HashMap::new();
        // The footprint that each list of pads is for: its part, and whether it is the
        // current one.
        let mut maps: HashMap<usize, (usize, bool)> = HashMap::new();
        for (n, record) in records.iter().enumerate() {
            if kinds[n] == 45 {
                if let Some(symbol) = lists.get(&owner(record)?) {
                    let is_footprint = record.text("MODELTYPE").eq_ignore_ascii_case("PCBLIB");
                    maps.insert(n, (*symbol, record.is_on("ISCURRENT")? && is_footprint));
                }
            }
        }
        for (n, record) in records.iter().enumerate() {
            if kinds[n] == 46 {
                if let Some(map) = maps.get(&owner(record)?).copied() {
                    maps.insert(n, map);
                }
            }
        }
        // What a part or sheet symbol has one of. An empty one counts as well.
        let mut taken: BTreeSet<(u16, usize)> = BTreeSet::new();
        let mut is_second = |kind: u16, of: usize| !taken.insert((kind, of));
        for (n, record) in records.iter().enumerate() {
            let place = |is| Place {
                record: ranges[n].clone(),
                is,
            };
            match kinds[n] {
                2 => {
                    let Some(symbol) = symbols.get(&owner(record)?) else {
                        return Err("it has a pin that belongs to no part".into());
                    };
                    let own = &mut self.symbols[*symbol];
                    if own.shows(record)? {
                        places.push(place(Is::Pin(*symbol, own.pins.len())));
                        pins.insert(n, (*symbol, own.pins.len()));
                        own.pins.push(SymbolPin::new(record)?);
                    }
                }
                34 => {
                    if let Some(symbol) = symbols.get(&owner(record)?) {
                        let own = &mut self.symbols[*symbol].designator;
                        if is_second(34, *symbol) {
                            return Err(format!("the part {own} has two numbers"));
                        }
                        *own = record.text("TEXT");
                    }
                }
                41 => {
                    let parameter = (record.text("NAME"), record.text("TEXT"));
                    if let Some(symbol) = symbols.get(&owner(record)?) {
                        self.symbols[*symbol].parameters.push(parameter);
                    } else if let Some(sub) = subs.get(&owner(record)?) {
                        self.subs[*sub].parameters.push(parameter);
                    } else if !record.has("OWNERINDEX") {
                        self.parameters.push(parameter);
                    }
                }
                16 => {
                    let Some(sub) = subs.get(&owner(record)?) else {
                        return Err("it has an entry that belongs to no sheet symbol".into());
                    };
                    self.subs[*sub].entries.push(record.text("NAME"));
                    let entry = frames[*sub].entry(record, What::SheetEntry(*sub))?;
                    places.push(place(Is::Thing(self.things.len())));
                    self.things.push(entry);
                }
                32 => {
                    if let Some(sub) = subs.get(&owner(record)?) {
                        let own = &mut self.subs[*sub].name;
                        if is_second(32, *sub) {
                            return Err(format!("the sheet symbol {own} has two names"));
                        }
                        *own = record.text("TEXT");
                    }
                }
                33 => {
                    let Some(sub) = subs.get(&owner(record)?) else {
                        return Err("it has a sheet's file that belongs to no sheet symbol".into());
                    };
                    let own = &mut self.subs[*sub].file;
                    if is_second(33, *sub) {
                        return Err(format!("the sheet symbol for {own} has two files"));
                    }
                    *own = record.text("TEXT");
                    places.push(place(Is::SubFile(*sub)));
                }
                45 => {
                    if let Some((symbol, true)) = maps.get(&n) {
                        let name = record.text("MODELNAME");
                        let own = &mut self.symbols[*symbol];
                        if is_second(45, *symbol) {
                            return Err(format!(
                                "the part {} has two current footprints",
                                own.designator
                            ));
                        }
                        own.fields.insert(etchy_circuit::FIELD_FOOTPRINT, name);
                    }
                }
                47 => {
                    let Some((symbol, current)) = maps.get(&owner(record)?) else {
                        return Err("it has a list of pads that belongs to no footprint".into());
                    };
                    if *current {
                        let own = &mut self.symbols[*symbol].pads;
                        let pads = own.entry(record.text("DESINTF")).or_default();
                        for pad in 0.. {
                            let key = format!("DESIMP{pad}");
                            if !record.has(&key) {
                                break;
                            }
                            *pads += if pads.is_empty() { "" } else { ", " };
                            *pads += &record.text(&key);
                        }
                    }
                }
                _ => {}
            }
        }
        for (n, record) in records.iter().enumerate() {
            if kinds[n] == 41 && record.text("NAME") == "PinUniqueId" {
                if let Some((symbol, pin)) = pins.get(&owner(record)?) {
                    places.push(Place {
                        record: ranges[n].clone(),
                        is: Is::PinParameter(*symbol, *pin),
                    });
                }
            }
        }
        for symbol in &mut self.symbols {
            // A pad with the number of its pin is what there is without a list.
            symbol.pads.retain(|pin, pads| pin != pads);
        }
        places.sort_by_key(|p| p.record.start);
        Ok(())
    }

    /// Whether Altium leaves out what is at this place.
    pub fn is_masked(&self, at: Point) -> bool {
        self.masks
            .iter()
            .any(|(low, high)| low.0 <= at.0 && at.0 <= high.0 && low.1 <= at.1 && at.1 <= high.1)
    }

    /// The file for altium_monkey: the same records in the same order, with the ids and
    /// file names that `names` gives, and without anything that could say another file.
    /// Pictures are left out. It is read back to see that this is so.
    pub fn copy(&self, names: &CopyNames<'_>) -> Result<Vec<u8>, String> {
        let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new()))
            .map_err(|e| format!("a copy can't be made: {e}"))?;
        for (name, stream) in &self.streams {
            let places = match *name == MAIN {
                true => &self.places[..],
                false => &[],
            };
            let written = rewritten(stream, places, names)?;
            file.create_stream(name)
                .and_then(|mut out| out.write_all(&written))
                .map_err(|e| format!("a copy can't be made: {e}"))?;
        }
        file.flush()
            .map_err(|e| format!("a copy can't be made: {e}"))?;
        let bytes = file.into_inner().into_inner();
        self.check_copy(&bytes, names)?;
        Ok(bytes)
    }

    fn check_copy(&self, bytes: &[u8], names: &CopyNames<'_>) -> Result<(), String> {
        let copy = read_sheet(bytes).map_err(|e| format!("the copy of it is wrong: {e}"))?;
        let bad = |what: &str| Err(format!("the copy of it has other {what}"));
        let ids = copy.symbols.iter().enumerate();
        if copy.symbols.len() != self.symbols.len()
            || ids.clone().any(|(n, s)| s.id != (names.symbol)(n))
        {
            return bad("parts");
        }
        let pins = |sheet: &Self| -> Vec<Vec<(String, Point)>> {
            let own = |s: &Symbol| s.pins.iter().map(|p| (p.number.clone(), p.end)).collect();
            sheet.symbols.iter().map(own).collect()
        };
        let same_lines = copy.wires == self.wires
            && copy.buses == self.buses
            && copy.harness_lines == self.harness_lines;
        if pins(&copy) != pins(self) || !same_lines || copy.things != self.things {
            return bad("connections");
        }
        let mut subs = copy.subs.iter().enumerate();
        if copy.subs.len() != self.subs.len()
            || subs.any(|(n, s)| {
                let named = s.file == (names.file)(n) || self.subs[n].file.is_empty();
                !named || s.id != (names.sub)(n)
            })
        {
            return bad("sheets");
        }
        for (_, stream) in &copy.streams {
            for range in split(stream)?.into_iter().skip(1) {
                let kind = Record::new(&stream[range.clone()])?.kind()?;
                for (_, key, value) in pieces(&stream[range]) {
                    let key = capitals(key);
                    let own = kind == 33 && key == "TEXT";
                    if !own && !is_kept(kind, &key, &from_windows(value), names.drawing)? {
                        return bad(&format!("files, in {key}"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether any record holds this text.
    pub fn has_text(&self, text: &str) -> bool {
        let text = text.as_bytes();
        let has = |stream: &[u8]| stream.windows(text.len()).any(|w| w == text);
        self.streams.iter().any(|(_, stream)| has(stream))
    }

    /// Pins that touch for certain: at one point, or through wires that meet at an end.
    /// Each group has the symbol and the pin. The nets themselves are altium_monkey's
    /// to find; this is to see that it has not lost a plain connection.
    pub fn touching(&self, work: &Work<'_>) -> Result<Vec<Vec<(usize, usize)>>, ConvertError> {
        let ends: usize = self.wires.iter().map(Vec::len).sum();
        let pins: usize = self.symbols.iter().map(|s| s.pins.len() + 1).sum();
        work.steps(&[ends + pins, self.masks.len() + 1])?;
        let mut groups = Groups::default();
        let mut on_line = Lines::default();
        for (n, wire) in self.wires.iter().enumerate() {
            if wire.len() < 2 || wire.iter().any(|p| self.is_masked(*p)) {
                continue;
            }
            for end in wire {
                groups.join(Node::At(*end), Node::Wire(n));
            }
            for ends in wire.windows(2) {
                on_line.add(ends[0], ends[1], n);
            }
        }
        let mut pins = Vec::new();
        for (n, symbol) in self.symbols.iter().enumerate() {
            if self.is_masked(symbol.location) || symbol.fields[KIND] == GRAPHICAL {
                continue;
            }
            for (p, pin) in symbol.pins.iter().enumerate() {
                if !self.is_masked(pin.end) {
                    pins.push((n, p, pin.end));
                }
            }
        }
        let ends = self
            .wires
            .iter()
            .flat_map(|w| w.first().into_iter().chain(w.last()));
        let mut points: BTreeSet<Point> = ends.copied().collect();
        points.extend(pins.iter().map(|(_, _, at)| *at));
        for at in points {
            for wire in on_line.through(at, work)? {
                groups.join(Node::At(at), Node::Wire(wire));
            }
        }
        let mut out: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (n, p, at) in pins {
            out.entry(groups.of(Node::At(at))).or_default().push((n, p));
        }
        Ok(out.into_values().filter(|group| group.len() > 1).collect())
    }
}

/// Whether the copy keeps this value. A name that looks like a place on another computer
/// is an error: nothing is certain about how that would be read.
fn is_kept(kind: u16, key: &str, text: &str, drawing: bool) -> Result<bool, String> {
    let key = key.strip_prefix("%UTF8%").unwrap_or(key);
    if PLACES.iter().any(|part| key.contains(part)) {
        return Ok(false);
    }
    if drawing && ["TEXT", "NAME"].contains(&key) && kind != 33 {
        return Ok(true);
    }
    // What is only drawn: labels, frames, notes and links.
    if [4, 28, 209, 226].contains(&kind) && key == "TEXT" {
        return Ok(false);
    }
    if !could_be_a_file(text) {
        return Ok(true);
    }
    let plain = text.replace('\\', "/");
    if is_name(kind, key) && (plain.starts_with("//") || plain.starts_with("/??/")) {
        return Err(format!(
            "the net or part name {text} looks like a place on another computer, so etchy does \
             not pass it on; give it a name that does not start with two slashes"
        ));
    }
    Ok(is_name(kind, key))
}

/// A stream with every record written anew.
fn rewritten(stream: &[u8], places: &[Place], names: &CopyNames<'_>) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(stream.len());
    let mut write = |record: Vec<u8>| {
        if record.len() > 0xFF_FFFF {
            return Err("a record is too long".to_string());
        }
        out.extend_from_slice(&(record.len() as u32).to_le_bytes());
        out.extend_from_slice(&record);
        Ok(())
    };
    let places: HashMap<usize, &Is> = places.iter().map(|p| (p.record.start, &p.is)).collect();
    for (n, range) in split(stream)?.into_iter().enumerate() {
        let bytes = &stream[range.clone()];
        let mut new = Vec::with_capacity(bytes.len());
        let mut add = |key: &[u8], value: &[u8]| {
            new.push(b'|');
            new.extend_from_slice(key);
            new.push(b'=');
            new.extend_from_slice(value);
        };
        if n == 0 {
            let known = ["HEADER", "WEIGHT", "MINORVERSION"];
            for (_, key, value) in pieces(bytes) {
                if known.contains(&capitals(key).as_str()) {
                    add(key, value);
                }
            }
            new.push(0);
            write(new)?;
            continue;
        }
        let own = places.get(&range.start).map(|is| match is {
            Is::Symbol(n) => ("UNIQUEID", (names.symbol)(*n)),
            Is::Pin(n, pin) => ("UNIQUEID", (names.pin)(*n, *pin)),
            Is::PinParameter(n, pin) => ("TEXT", (names.pin)(*n, *pin)),
            Is::Sub(n) => ("UNIQUEID", (names.sub)(*n)),
            Is::Thing(n) => ("UNIQUEID", (names.thing)(*n)),
            Is::SubFile(n) => ("TEXT", (names.file)(*n)),
        });
        let record = Record::new(bytes)?;
        let kind = record.kind()?;
        // Of a parameter that says a file, neither the text nor the name is kept.
        let hidden = !names.drawing
            && kind == 41
            && ["NAME", "TEXT"]
                .iter()
                .any(|k| could_be_a_file(&record.text(k)));
        for (_, key, value) in pieces(bytes) {
            let plain = capitals(key);
            let plain = plain.strip_prefix("%UTF8%").unwrap_or(&plain);
            let replaced = own.as_ref().is_some_and(|(own, _)| *own == plain);
            let hidden = hidden && ["NAME", "TEXT"].contains(&plain);
            if !replaced && !hidden && is_kept(kind, plain, &record.text(plain), names.drawing)? {
                add(key, value);
            }
        }
        if let Some((key, value)) = own {
            add(key.as_bytes(), value.as_bytes());
        }
        new.push(0);
        write(new)?;
    }
    Ok(out)
}

/// Width and height of a sheet, in Altium's unit.
fn page(record: &Record<'_>) -> Result<Option<(i64, i64)>, String> {
    if record.is_on("USECUSTOMSHEET")? {
        let (w, h) = (record.number("CUSTOMX")?, record.number("CUSTOMY")?);
        return Ok((w > 0 && h > 0).then_some((w, h)));
    }
    let (w, h) = match record.number("SHEETSTYLE")? {
        0 => (1150, 760),
        1 => (1550, 1110),
        2 => (2230, 1570),
        3 => (3150, 2230),
        4 => (4460, 3150),
        5 => (950, 750),
        6 => (1500, 950),
        7 => (2000, 1500),
        8 => (3200, 2000),
        9 => (4200, 3200),
        10 => (1100, 850),
        11 => (1400, 850),
        12 => (1700, 1100),
        13 => (990, 790),
        14 => (1540, 990),
        15 => (2060, 1560),
        16 => (3260, 2060),
        17 => (4280, 3280),
        _ => return Ok(None),
    };
    let upright = record.number("WORKSPACEORIENTATION")? == 1;
    Ok(Some(if upright { (h, w) } else { (w, h) }))
}

/// What the copy has instead of the design's own ids and file names.
pub(crate) struct CopyNames<'a> {
    /// The copy is only drawn, so text that no net depends on is kept.
    pub drawing: bool,
    pub symbol: &'a dyn Fn(usize) -> String,
    pub pin: &'a dyn Fn(usize, usize) -> String,
    pub sub: &'a dyn Fn(usize) -> String,
    pub thing: &'a dyn Fn(usize) -> String,
    pub file: &'a dyn Fn(usize) -> String,
}

/// The points of a wire, bus or harness line in a record of this size.
fn line(record: &Record<'_>, size: usize) -> Result<Vec<Point>, String> {
    let count = record.number("LOCATIONCOUNT")?;
    // Every point has a name in the record, or is at 0.
    if count < 0 || count as usize > size / 4 {
        return Err(format!("a wire has {count} points"));
    }
    (1..=count)
        .map(|p| record.place(&format!("X{p}"), &format!("Y{p}")))
        .collect()
}

fn port(record: &Record<'_>) -> Result<Thing, String> {
    let (x, y) = record.place("LOCATION.X", "LOCATION.Y")?;
    let (width, _) = record.place("WIDTH", "HEIGHT")?;
    let is_upright = !(0..4).contains(&record.number("STYLE")?);
    let far = match is_upright {
        true => (x, y + width),
        false => (x + width, y),
    };
    Ok(Thing {
        what: What::Port,
        name: record.text("NAME"),
        harness: record.text("HARNESSTYPE"),
        at: vec![(x, y), far],
        unusual: is_upright.then_some("upright"),
    })
}

fn connector(record: &Record<'_>, frame: Frame) -> Result<Thing, String> {
    let along = record.number("PRIMARYCONNECTIONPOSITION")? * 100_000
        + record.number("PRIMARYCONNECTIONPOSITION_FRAC")?;
    let (side, x) = match record.number("HARNESSCONNECTORSIDE")? {
        0 => (None, frame.left),
        1 => (None, frame.left + frame.width),
        _ => (Some("upright"), frame.left),
    };
    Ok(Thing {
        what: What::Connector,
        name: String::new(),
        harness: String::new(),
        at: vec![(x, frame.top - along)],
        unusual: side,
    })
}

impl Symbol {
    fn new(record: &Record<'_>) -> Result<Self, String> {
        let unit = record.number("CURRENTPARTID")?;
        let unit = u64::try_from(unit).map_err(|_| format!("a part has the unit {unit}"))?;
        // The later key is for kinds that older versions of Altium do not have.
        let kind = match record.has("COMPONENTKINDVERSION2") {
            true => record.number("COMPONENTKINDVERSION2")?,
            false => record.number("COMPONENTKIND")?,
        };
        let fields = [
            (etchy_circuit::FIELD_SYMBOL, record.text("LIBREFERENCE")),
            (etchy_circuit::FIELD_FOOTPRINT, String::new()),
            (
                Made::Description.name(),
                record.text("COMPONENTDESCRIPTION"),
            ),
            (Made::DesignItem.name(), record.text("DESIGNITEMID")),
            (Made::Library.name(), record.text("SOURCELIBRARYNAME")),
            (KIND, kind_name(&kind.to_string())),
        ];
        Ok(Self {
            id: record.plain_text("UNIQUEID")?,
            unit: unit.max(1),
            display_mode: record.number("DISPLAYMODE")?,
            location: record.place("LOCATION.X", "LOCATION.Y")?,
            fields: fields.into(),
            ..Self::default()
        })
    }

    /// A symbol holds the pins of all its units and drawings. Those of unit 0 are on
    /// every unit.
    fn shows(&self, pin: &Record<'_>) -> Result<bool, String> {
        let unit = pin.number("OWNERPARTID")?;
        let on_unit = unit <= 0 || unit.unsigned_abs() == self.unit;
        Ok(on_unit && pin.number("OWNERPARTDISPLAYMODE")? == self.display_mode)
    }
}

impl SymbolPin {
    fn new(record: &Record<'_>) -> Result<Self, String> {
        let bits = record.number("PINCONGLOMERATE")?;
        let length = record.number("PINLENGTH")? * 100_000 + record.number("PINLENGTH_FRAC")?;
        let (x, y) = record.place("LOCATION.X", "LOCATION.Y")?;
        let end = match bits & 3 {
            0 => (x + length, y),
            1 => (x, y + length),
            2 => (x - length, y),
            _ => (x, y - length),
        };
        let kind = record.plain_text("ELECTRICAL")?;
        let electrical =
            electrical(&kind).ok_or_else(|| format!("a pin has the unknown type {kind}"))?;
        // What Altium calls this key is not documented, so any that says so counts.
        let keys = record.0.keys().filter(|k| k.contains("HIDDENNET"));
        let keys: BTreeSet<&str> = keys.map(|k| k.trim_start_matches("%UTF8%")).collect();
        if keys.len() > 1 {
            return Err("a hidden pin has its net under several names".into());
        }
        let hidden_net = keys.first().map(|key| record.text(key));
        let written = record.text("DESIGNATOR");
        Ok(Self {
            number: written.trim().into(),
            written,
            name: record.text("NAME"),
            electrical,
            end,
            hidden: bits & 4 != 0,
            hidden_net: hidden_net.filter(|net| !net.is_empty()),
        })
    }
}

/// Wire pieces by the line they are on.
#[derive(Default)]
pub(crate) struct Lines {
    /// By height, with both ends and the wire.
    level: HashMap<i64, Vec<(i64, i64, usize)>>,
    upright: HashMap<i64, Vec<(i64, i64, usize)>>,
}

impl Lines {
    /// A slanted piece only connects at its ends here.
    pub fn add(&mut self, a: Point, b: Point, wire: usize) {
        if a.1 == b.1 {
            let list = self.level.entry(a.1).or_default();
            list.push((a.0.min(b.0), a.0.max(b.0), wire));
        } else if a.0 == b.0 {
            let list = self.upright.entry(a.0).or_default();
            list.push((a.1.min(b.1), a.1.max(b.1), wire));
        }
    }

    pub fn through(&self, at: Point, work: &Work<'_>) -> Result<Vec<usize>, ConvertError> {
        let level = self.level.get(&at.1).map(|l| (at.0, l));
        let upright = self.upright.get(&at.0).map(|l| (at.1, l));
        let mut out = Vec::new();
        for (along, list) in level.into_iter().chain(upright) {
            work.steps(&[list.len()])?;
            let on = list.iter().filter(|(a, b, _)| (*a..=*b).contains(&along));
            out.extend(on.map(|(_, _, wire)| *wire));
        }
        Ok(out)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Node {
    At(Point),
    Wire(usize),
}

/// What is joined to what.
#[derive(Default)]
pub(crate) struct Groups {
    numbers: HashMap<Node, usize>,
    above: Vec<usize>,
}

impl Groups {
    pub fn of(&mut self, node: Node) -> usize {
        let next = self.above.len();
        let mut at = *self.numbers.entry(node).or_insert(next);
        if at == next {
            self.above.push(next);
        }
        while self.above[at] != at {
            self.above[at] = self.above[self.above[at]];
            at = self.above[at];
        }
        at
    }

    pub fn join(&mut self, a: Node, b: Node) {
        let (a, b) = (self.of(a), self.of(b));
        self.above[a] = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use crate::Cancel;
    use etchy_circuit::{FIELD_FOOTPRINT, FIELD_SYMBOL};

    fn read(drawing: &Drawing) -> Sheet {
        read_sheet(&drawing.bytes()).unwrap()
    }

    fn error(bytes: &[u8]) -> String {
        read_sheet(bytes).unwrap_err()
    }

    fn touching(s: &Sheet) -> Vec<Vec<(usize, usize)>> {
        s.touching(&Work::new(&Cancel::default())).unwrap()
    }

    /// Two short lists in a file can stand for very many pairs.
    #[test]
    fn what_a_sheet_multiplies_is_limited() {
        let cancel = Cancel::default();
        let limited = |sheet: &Sheet| {
            let work = Work::with(&cancel, 1_000_000, 0);
            let e = sheet.touching(&work).expect_err("a limit").to_string();
            assert!(e.contains("far too much"), "{e}");
        };
        limited(&Sheet {
            masks: vec![((1, 1), (2, 2)); 2000],
            wires: vec![vec![(5, 9), (9, 9)]; 2000],
            ..Sheet::default()
        });
        // Wires on one line, with an end each on all the others.
        limited(&Sheet {
            wires: (0..2000).map(|n| vec![(n, 0), (9000, 0)]).collect(),
            ..Sheet::default()
        });
        cancel.cancel();
        let work = Work::new(&cancel);
        let one = Sheet::default();
        assert!(matches!(one.touching(&work), Err(ConvertError::Cancelled)));
    }

    #[test]
    fn reads_parts_pins_and_lower_sheets() {
        let mut d = Drawing::new();
        d.add("RECORD=41|Text=Rev 2|Name=Revision");
        let r1 = d.part("R1", "AAA", "10k", (100, 200));
        d.add(format!(
            "RECORD=41|OwnerIndex={r1}|%UTF8%Text=1 \u{b5}F|||Text=1 uF|Name=Note"
        ));
        d.add(format!(
            "RECORD=2|OwnerIndex={r1}|OwnerPartId=2|Designator=9"
        ));
        d.add(format!(
            "RECORD=2|OwnerIndex={r1}|OwnerPartId=1|OwnerPartDisplayMode=1|Designator=8"
        ));
        d.sub("U_IO", "BBB", r"sub\io.SchDoc");
        d.label("CLK", (0, 0));
        d.add("RECORD=17|Text=GND");
        d.add("RECORD=18|Name=OUT");
        let s = read(&d);
        assert_eq!(
            s.parameters,
            [("Revision".to_string(), "Rev 2".to_string())]
        );
        let r1 = &s.symbols[0];
        assert_eq!(
            (r1.id.as_str(), r1.designator.as_str(), r1.unit),
            ("AAA", "R1", 1)
        );
        assert_eq!(r1.fields[FIELD_FOOTPRINT], "R0402");
        assert_eq!(r1.fields[FIELD_SYMBOL], "RES");
        assert_eq!(r1.fields[KIND], "standard");
        assert_eq!(r1.parameters[0], ("Comment".into(), "10k".into()));
        assert_eq!(r1.parameters[1], ("Note".into(), "1 \u{b5}F".into()));
        // Not the pin of another unit or drawing.
        let pins: Vec<_> = r1.pins.iter().map(|p| (p.number.as_str(), p.end)).collect();
        assert_eq!(
            pins,
            [
                ("1", (100 * 100_000, 200 * 100_000)),
                ("2", (140 * 100_000, 200 * 100_000))
            ]
        );
        assert_eq!(r1.pins[0].electrical, "passive");
        assert_eq!(
            (s.subs[0].name.as_str(), s.subs[0].file.as_str()),
            ("U_IO", r"sub\io.SchDoc")
        );
        assert_eq!(s.labels, ["CLK", "GND", "OUT"].map(String::from).into());
    }

    #[test]
    fn text_of_any_kind_can_be_in_utf_8() {
        let mut d = Drawing::new();
        d.add("RECORD=4|%UTF8%Later=\u{3a9}|%UTF8%SheetName=x|%UTF8%XText=y|%UTF8%FileName=z.x");
        let copy = read(&d);
        assert!(copy.has_text("%UTF8%Later"));
    }

    #[test]
    fn where_things_are_met_is_read() {
        let main = [
            "RECORD=15|Location.X=100|Location.Y=300|XSize=60|YSize=50|UniqueID=A",
            "RECORD=16|OwnerIndex=0|DistanceFromTop=1|DistanceFromTop_Frac1=500000|Name=D[0..1]",
            "RECORD=16|OwnerIndex=0|DistanceFromTop=2|Side=1|Name=H|HarnessType=U",
            "RECORD=16|OwnerIndex=0|DistanceFromTop=2|Side=3|Name=S",
            "RECORD=18|Location.X=10|Location.Y=20|Width=30|Name=P",
            "RECORD=18|Location.X=10|Location.Y=20|Width=30|Style=5|Name=Q",
            "RECORD=17|Location.X=1|Text=X|IsCrossSheetConnector=T",
            "RECORD=37|Location.X=1|Corner.X=2|Corner.Y=3",
        ];
        let later = [
            "RECORD=215|Location.X=200|Location.Y=300|XSize=60|YSize=60|\
             PrimaryConnectionPosition=10|HarnessConnectorSide=1",
            "RECORD=216|OwnerIndexAdditionalList=T|DistanceFromTop=3|Name=E",
            "RECORD=217|OwnerIndexAdditionalList=T|Text=U",
            "RECORD=218|LocationCount=2|X1=260|Y1=290|X2=300|Y2=290",
        ];
        let s = read_sheet(&file(&[(MAIN, stream(&main)), (MORE, stream(&later))])).unwrap();
        let find = |name: &str| s.things.iter().find(|t| t.name == name).unwrap();
        let at = |name: &str| -> Vec<Point> {
            let points = find(name).at.iter();
            points.map(|(x, y)| (x / 100_000, y / 100_000)).collect()
        };
        assert_eq!(at("D[0..1]"), [(100, 285)]);
        assert_eq!(at("H"), [(160, 280)]);
        assert_eq!(
            (at("S"), find("S").unusual),
            (vec![(120, 250)], Some("at the bottom"))
        );
        assert_eq!(at("P"), [(10, 20), (40, 20)]);
        assert_eq!(
            (at("Q"), find("Q").unusual),
            (vec![(10, 20), (10, 50)], Some("upright"))
        );
        assert_eq!(at("E"), [(200, 270)]);
        assert_eq!(find("X").what, What::OffSheet);
        let connector = s.things.iter().find(|t| t.what == What::Connector).unwrap();
        assert_eq!(
            (connector.at[0], connector.harness.as_str()),
            ((26_000_000, 29_000_000), "U")
        );
        assert_eq!(s.harness_lines[0].len(), 2);
        assert_eq!(
            s.things
                .iter()
                .find(|t| t.what == What::BusEntry)
                .unwrap()
                .at
                .len(),
            2
        );

        for what in [
            "RECORD=216|OwnerIndex=0|Name=X",
            "RECORD=217|OwnerIndex=0|Text=X",
        ] {
            let e = error(&file(&[
                (MAIN, stream(&["RECORD=31"])),
                (MORE, stream(&[what])),
            ]));
            assert!(e.contains("no harness connector"), "{e}");
        }
        for kind in 215..=218 {
            let e = error(&file(&[(MAIN, stream(&[&format!("RECORD={kind}")]))]));
            assert!(e.contains("a harness in its FileHeader"), "{e}");
        }
    }

    #[test]
    fn the_pads_of_the_current_footprint_are_read() {
        let mut d = Drawing::new();
        let list = d.part("R1", "A", "1", (0, 0)) + 5;
        assert!(d.0[list].starts_with("RECORD=44"));
        d.0[list + 1] = d.0[list + 1].replace("|IsCurrent=T", "");
        let mut add = |current: &str, pads: &[&str]| {
            let model =
                format!("RECORD=45|OwnerIndex={list}|ModelName=X|ModelType=PCBLIB{current}");
            let model = d.add(model);
            let map = d.add(format!("RECORD=46|OwnerIndex={model}"));
            for pads in pads {
                d.add(format!("RECORD=47|OwnerIndex={map}|{pads}"));
            }
        };
        add(
            "|IsCurrent=T",
            &[
                "DesIntf=1|DesImpCount=1|DesImp0=2",
                "DesIntf=2|DesImpCount=2|DesImp0=1|DesImp1=3",
                "DesIntf=3|DesImpCount=1|DesImp0=3",
            ],
        );
        add("", &["DesIntf=1|DesImpCount=1|DesImp0=9"]);
        let pads = &read(&d).symbols[0].pads;
        let pad = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(*pads, [pad("1", "2"), pad("2", "1, 3")].into());
        let mut two = d.clone();
        two.add(format!(
            "RECORD=45|OwnerIndex={list}|ModelName=Y|ModelType=PCBLIB|IsCurrent=T"
        ));
        assert!(error(&two.bytes()).contains("two current footprints"));
        d.add("RECORD=47|OwnerIndex=0|DesIntf=1|DesImp0=1");
        assert!(error(&d.bytes()).contains("belongs to no footprint"));
    }

    #[test]
    fn hidden_pins_are_seen() {
        let mut d = Drawing::new();
        let at = d.part("U1", "AAA", "74HC00", (0, 0));
        d.add(format!(
            "RECORD=2|OwnerIndex={at}|OwnerPartId=0|PinConglomerate=4|Designator=14|HiddenNetName=VCC"
        ));
        let s = read(&d);
        let pin = &s.symbols[0].pins[2];
        assert!(pin.hidden && !s.symbols[0].pins[0].hidden);
        assert_eq!(pin.hidden_net.as_deref(), Some("VCC"));
    }

    #[test]
    fn a_wrong_number_of_records_is_an_error() {
        // altium_monkey stops at the stated number and says nothing.
        let mut d = Drawing::new();
        d.part("R1", "AAA", "10k", (0, 0));
        for stated in [d.0.len() - 1, d.0.len() + 1, 0] {
            let e = error(&sheet_that_states(&d.0, stated));
            assert!(e.contains("states"), "{e}");
        }
    }

    #[test]
    fn what_can_not_be_read_is_an_error() {
        assert!(error(b"garbage").contains("not an Altium schematic"));
        assert!(
            error(b"|HEADER=Protel for Windows - Schematic Capture Ascii File").contains("binary")
        );
        assert!(error(&file(&[("Other", vec![])])).contains("not an Altium schematic"));
        assert!(error(&file(&[(MAIN, vec![])])).contains("not that of a schematic"));
        assert!(error(&file(&[(MAIN, vec![9, 0, 0, 0, b'x'])])).contains("middle of a record"));
        assert!(error(&file(&[(MAIN, vec![1, 0, 0, 1, b'x'])])).contains("unknown form"));
        let with = |record: &str| {
            let mut d = Drawing::new();
            d.add(record);
            error(&d.bytes())
        };
        assert!(with("RECORD=1|Text=a|TEXT=b").contains("TEXT twice"));
        for record in [
            "RECORD=33|%UTF8%RECORD=4",
            "RECORD=4|%UTF8%OwnerIndex=1",
            "RECORD=4|%UTF8%LocationCount=1",
            "RECORD=4|%UTF8%X1=1",
            "RECORD=4|%UTF8%Location.X=1",
        ] {
            assert!(
                with(record).contains("which Altium does not write"),
                "{record}"
            );
        }
        // Whatever is read as a number or a switch, also if no list has it.
        for (kind, more, keys) in [
            (15, "", "XSize,YSize,Location.X"),
            (
                16,
                "RECORD=15",
                "Side,DistanceFromTop,DistanceFromTop_Frac1",
            ),
            (17, "", "IsCrossSheetConnector,Location.Y"),
            (18, "", "Width,Height,Style,Width_Frac"),
            (
                215,
                "",
                "PrimaryConnectionPosition,HarnessConnectorSide,XSize",
            ),
        ] {
            for key in keys.split(',') {
                let record = format!("RECORD={kind}|%UTF8%{key}=1|{key}=0");
                let e = match kind {
                    215 => error(&file(&[(MAIN, stream(&[])), (MORE, stream(&[&record]))])),
                    16 => error(&file(&[(MAIN, stream(&[more, &record]))])),
                    _ => with(&record),
                };
                assert!(e.contains("which Altium does not write"), "{key}: {e}");
            }
        }
        // One would hide the other.
        for (records, what) in [
            (
                ["RECORD=1", "RECORD=34|Text=", "RECORD=34|Text=R1"],
                "two numbers",
            ),
            (
                ["RECORD=15", "RECORD=32|Text=", "RECORD=32|Text=A"],
                "two names",
            ),
            (
                ["RECORD=15", "RECORD=33|Text=", "RECORD=33|Text=A"],
                "two files",
            ),
        ] {
            let e = error(&file(&[(MAIN, stream(&records))]));
            assert!(e.contains(what), "{e}");
        }
        let types = ["RECORD=215", "RECORD=217|Text=", "RECORD=217|Text=U"];
        let e = error(&file(&[(MAIN, stream(&[])), (MORE, stream(&types))]));
        assert!(e.contains("two types"), "{e}");
        for record in ["RECORD=4| OwnerIndex=1", "RECORD=4|%UTF8=1", "RECORD=4|=1"] {
            assert!(
                with(record).contains("name that Altium does not"),
                "{record}"
            );
        }
        for record in [
            "RECORD=033",
            "RECORD= 33",
            "RECORD=+33",
            "RECORD=33x",
            "RECORD=",
            "Text=1",
            "RECORD=999",
            "RECORD=3.3",
        ] {
            assert!(with(record).contains("unknown kind"), "{record}");
        }
        assert!(with("RECORD=2|OwnerIndex=01").contains("not a plain number"));
        assert!(with("RECORD=33|OwnerIndex=0|Text=x.SchDoc").contains("belongs to no sheet symbol"));
        assert!(with("RECORD=33|Text=x.SchDoc").contains("belongs to no sheet symbol"));
        assert!(with("RECORD=16|OwnerIndex=9|Name=x").contains("belongs to no sheet symbol"));
        assert!(with("RECORD=2|OwnerIndex=0").contains("belongs to no part"));
        assert!(with("RECORD=27|LocationCount=2000000000").contains("points"));
        assert!(with("RECORD=27|LocationCount=x").contains("not a plain number"));
        assert!(with("RECORD=1|CurrentPartId=-3").contains("unit -3"));
    }

    fn stream(records: &[&str]) -> Vec<u8> {
        let header = "HEADER=Protel for Windows - Schematic Capture Binary File Version 5.0";
        let first = format!("{header}|Weight={}", records.len());
        let mut out = Vec::new();
        for record in [first.as_str()].iter().chain(records) {
            out.extend((record.len() as u32 + 2).to_le_bytes());
            out.extend(format!("|{record}\0").into_bytes());
        }
        out
    }

    #[test]
    fn the_later_stream_is_read_as_strictly() {
        let with = |record: &str| {
            file(&[
                (MAIN, stream(&["RECORD=31"])),
                (MORE, stream(&[record])),
                ("Storage", b"SECRET.png".to_vec()),
            ])
        };
        for kind in [
            "1", "2", "15", "16", "30", "31", "33", "39", "41", "27", "25",
        ] {
            let e = error(&with(&format!("RECORD={kind}|Text=x.SchDoc")));
            assert!(e.contains(&format!("kind {kind} in its Additional")), "{e}");
        }
        assert!(error(&with("RECORD=215|%UTF8%RECORD=33")).contains("does not write"));
        // What it may have is cleaned like the rest, and no other stream is copied.
        let s = read_sheet(&with(
            r"RECORD=215|Name=BUS|FileName=SECRET.SchDoc|LibraryPath=C:\SECRET|Other=\\s\SECRET",
        ))
        .unwrap();
        let none = |_| String::new();
        let copy = s
            .copy(&CopyNames {
                drawing: false,
                symbol: &none,
                pin: &|_, _| String::new(),
                sub: &none,
                thing: &|_| "OWN".into(),
                file: &none,
            })
            .unwrap();
        assert!(!copy.windows(6).any(|w| w == b"SECRET"));
        assert!(read_sheet(&copy).unwrap().has_text("Name=BUS"));
    }

    #[test]
    fn no_record_of_any_kind_keeps_a_file() {
        let own = |_| "own.SchDoc".to_string();
        let names = CopyNames {
            drawing: false,
            symbol: &|_| "OWN".into(),
            pin: &|_, _| String::new(),
            sub: &|_| "OWN".into(),
            thing: &|_| "OWN".into(),
            file: &own,
        };
        for kind in KINDS {
            if [2, 16, 33, 47].contains(&kind) {
                continue; // These need an owner.
            }
            for key in [
                "Text",
                "Name",
                "%UTF8%Text",
                "FileName",
                "ModelDatafile0",
                "Url",
                "Later",
            ] {
                for value in [r"C:\SECRET", "../SECRET", "SECRET.SchDoc"] {
                    let record = format!("RECORD={kind}|{key}={value}");
                    let streams = match (215..=218).contains(&kind) {
                        true => [stream(&["RECORD=31"]), stream(&["RECORD=215", &record])],
                        false => [stream(&[&record]), stream(&[])],
                    };
                    let [main, more] = streams;
                    let bytes = file(&[(MAIN, main), (MORE, more)]);
                    let copy = read_sheet(&bytes).unwrap().copy(&names).unwrap();
                    let text = String::from_utf8_lossy(&copy);
                    let plain = capitals(key.as_bytes());
                    let plain = plain.strip_prefix("%UTF8%").unwrap_or(&plain);
                    assert_eq!(
                        text.contains("SECRET"),
                        is_name(kind, plain),
                        "{kind} {key} {value}"
                    );
                }
            }
        }
        // The name of a net can have a slash, but not look like another computer.
        for name in [r"\\server\share", "//server/share"] {
            let mut d = Drawing::new();
            d.label(name, (0, 0));
            let e = read(&d).copy(&names).unwrap_err();
            assert!(e.contains("another computer"), "{e}");
        }
    }

    #[test]
    fn every_part_of_a_file_can_be_damaged() {
        let mut d = Drawing::new();
        d.part("R1", "AAA", "10k", (0, 0));
        d.sub("U_IO", "BBB", "io.SchDoc");
        let whole = d.bytes();
        // Most of the file is empty space between its parts.
        for at in (0..whole.len()).filter(|at| whole[*at] != 0 || at % 997 == 0) {
            for to in [0, 0xFF, whole[at] ^ 1] {
                let mut bytes = whole.clone();
                bytes[at] = to;
                let _ = read_sheet(&bytes);
            }
        }
        for end in (0..whole.len()).step_by(97) {
            let _ = read_sheet(&whole[..end]);
        }
    }

    #[test]
    fn plain_connections_are_found() {
        let mut d = Drawing::new();
        d.part("R1", "A", "1", (0, 0)); // 1 at 0,0 and 2 at 40,0
        d.part("R2", "B", "1", (100, 0));
        d.part("R3", "C", "1", (60, 50));
        d.part("R4", "D", "1", (200, 0));
        d.part("R5", "E", "1", (240, 0)); // Its pin 1 is on pin 2 of R4.
        d.wire(&[(40, 0), (100, 0)]);
        // From R3 down to the middle of that wire.
        d.wire(&[(60, 50), (60, 0)]);
        // Crosses without an end on it.
        d.wire(&[(80, 90), (80, -10), (140, -10), (140, 0)]);
        let s = read(&d);
        let name = |(n, p): &(usize, usize)| format!("R{}.{}", n + 1, p + 1);
        let groups: BTreeSet<Vec<String>> = touching(&s)
            .iter()
            .map(|g| g.iter().map(name).collect())
            .collect();
        let expected = [vec!["R1.2", "R2.1", "R3.1"], vec!["R4.2", "R5.1"]];
        let expected = expected.map(|g| g.into_iter().map(String::from).collect());
        assert_eq!(groups, expected.into());
        // Under a mask nothing connects.
        d.add("RECORD=211|Location.X=30|Location.Y=-20|Corner.X=130|Corner.Y=60");
        assert_eq!(touching(&read(&d)).len(), 1);
    }

    #[test]
    fn the_copy_has_only_etchys_names() {
        let mut d = Drawing::new();
        d.0[0] += r"|TemplateFileName=\\server\share\a.SchDot";
        d.part("R1", "AAA", "10k", (0, 0));
        // Pin 1 is three records after its part.
        d.add("RECORD=41|OwnerIndex=4|Name=PinUniqueId|Text=OLDPIN");
        d.sub("U_IO", "BBB", r"\\server\share\io.SchDoc");
        d.0.last_mut()
            .unwrap()
            .push_str(r"|%UTF8%Text=\\server\share\io.SchDoc");
        d.add(r"RECORD=30|FileName=\\server\share\p.png|EmbedImage=T");
        let s = read(&d);
        let copy = s
            .copy(&CopyNames {
                drawing: false,
                symbol: &|n| format!("S{n}"),
                pin: &|n, p| format!("P{n}{p}"),
                sub: &|n| format!("B{n}"),
                thing: &|_| "OWN".into(),
                file: &|n| format!("file-{n}.SchDoc"),
            })
            .unwrap();
        let copy = read_sheet(&copy).unwrap();
        assert!(copy.has_text("TEXT=P00") && !copy.has_text("OLDPIN"));
        assert!(s.has_text("server") && !copy.has_text("server"));
        assert_eq!(copy.symbols[0].id, "S0");
        assert_eq!(copy.symbols[0].designator, "R1");
        assert_eq!(copy.symbols[0].parameters, s.symbols[0].parameters);
        assert_eq!(
            (copy.subs[0].id.as_str(), copy.subs[0].file.as_str()),
            ("B0", "file-0.SchDoc")
        );
        assert_eq!(copy.subs[0].name, "U_IO");
        assert!(copy.ids.contains("P00") && !copy.ids.contains("AAA"));
    }
}
