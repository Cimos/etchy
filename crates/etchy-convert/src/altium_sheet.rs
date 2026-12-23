//! Reading one Altium schematic sheet, a `.SchDoc`, and writing the copy that
//! altium_monkey reads.
//!
//! altium_monkey leaves things out without an error: a sheet it can't read, or records
//! past the number that the file states. So etchy reads for itself which parts, pins,
//! wires and lower sheets there are. It does not work out nets.
//!
//! The file is an OLE compound file. Its `FileHeader` stream has one record after
//! another, each a list of `|NAME=value`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};
use std::ops::Range;

use crate::altium_project::from_windows;

pub(crate) const MAIN: &str = "FileHeader";
/// Harnesses and other later additions to the format.
const MORE: &str = "Additional";

/// A point in hundred-thousandths of Altium's unit, which is 10 mil.
pub(crate) type Point = (i64, i64);

#[derive(Debug, Default)]
pub(crate) struct Sheet {
    pub symbols: Vec<Symbol>,
    pub subs: Vec<SubSheet>,
    /// The parameters of the sheet itself.
    pub parameters: Vec<(String, String)>,
    /// What is written on labels, ports and power ports.
    pub labels: BTreeSet<String>,
    /// Every unique id in the file.
    pub ids: BTreeSet<String>,
    pub wires: Vec<Vec<Point>>,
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
    /// A record that can name a file.
    NamesFiles,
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
    pub pins: Vec<SymbolPin>,
}

#[derive(Clone, Debug)]
pub(crate) struct SymbolPin {
    pub number: String,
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
    pub name: String,
    pub file: String,
    /// The names of its entries, where nets go in and out.
    pub entries: Vec<String>,
    pub parameters: Vec<(String, String)>,
}

pub(crate) const KIND: &str = "kind";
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
            if values.insert(name.clone(), value).is_some() {
                return Err(format!("a record has {name} twice"));
            }
        }
        Ok(Self(values))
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
        self.0.contains_key(name)
    }

    fn is_on(&self, name: &str) -> bool {
        self.0
            .get(name)
            .is_some_and(|v| v.eq_ignore_ascii_case(b"T"))
    }

    /// A number, or 0 if it is left out, as Altium does.
    fn number(&self, name: &str) -> Result<i64, String> {
        let Some(text) = self.0.get(name) else {
            return Ok(0);
        };
        let text = String::from_utf8_lossy(text);
        let number = text.trim().parse::<i32>();
        number
            .map(i64::from)
            .map_err(|_| format!("{name} is {text}, which is not a number"))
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
            for range in counted(stream, name)? {
                let record = Record::new(&stream[range])?;
                // These are only ever in the main stream.
                if ["1", "2", "15"].contains(&record.text("RECORD").as_str()) {
                    return Err(format!("it has parts or sheets in its {name}"));
                }
                sheet.ids.insert(record.text("UNIQUEID"));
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
        let mut symbols: HashMap<usize, usize> = HashMap::new();
        let mut subs: HashMap<usize, usize> = HashMap::new();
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
            self.ids.insert(record.text("UNIQUEID"));
            match record.text("RECORD").as_str() {
                "1" => {
                    symbols.insert(n, self.symbols.len());
                    places.push(place(Is::Symbol(self.symbols.len())));
                    self.symbols.push(Symbol::new(record)?);
                }
                "15" => {
                    subs.insert(n, self.subs.len());
                    places.push(place(Is::Sub(self.subs.len())));
                    self.subs.push(SubSheet {
                        id: record.text("UNIQUEID"),
                        ..SubSheet::default()
                    });
                }
                "17" | "25" => {
                    self.labels.insert(record.text("TEXT"));
                }
                "18" => {
                    self.labels.insert(record.text("NAME"));
                }
                "27" => {
                    let count = record.number("LOCATIONCOUNT")?;
                    // Every point has a name in the record, or is at 0.
                    if count < 0 || count as usize > ranges[n].len() {
                        return Err(format!("a wire has {count} points"));
                    }
                    let points = (1..=count)
                        .map(|p| record.place(&format!("X{p}"), &format!("Y{p}")))
                        .collect::<Result<_, _>>()?;
                    self.wires.push(points);
                }
                "211" if !record.is_on("COLLAPSED") => {
                    let a = record.place("LOCATION.X", "LOCATION.Y")?;
                    let b = record.place("CORNER.X", "CORNER.Y")?;
                    let corners = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));
                    self.masks.push(corners);
                }
                "30" | "31" | "39" => places.push(place(Is::NamesFiles)),
                _ => {}
            }
        }
        // The implementation lists and what they are of.
        let mut lists: HashMap<usize, usize> = HashMap::new();
        for (n, record) in records.iter().enumerate() {
            if record.text("RECORD") == "44" {
                if let Some(symbol) = symbols.get(&owner(record)?) {
                    lists.insert(n, *symbol);
                }
            }
        }
        let mut pins: HashMap<usize, (usize, usize)> = HashMap::new();
        for (n, record) in records.iter().enumerate() {
            let place = |is| Place {
                record: ranges[n].clone(),
                is,
            };
            match record.text("RECORD").as_str() {
                "2" => {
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
                "34" => {
                    if let Some(symbol) = symbols.get(&owner(record)?) {
                        let own = &mut self.symbols[*symbol].designator;
                        if !own.is_empty() {
                            return Err(format!("{own} has two numbers"));
                        }
                        *own = record.text("TEXT");
                    }
                }
                "41" => {
                    let parameter = (record.text("NAME"), record.text("TEXT"));
                    if let Some(symbol) = symbols.get(&owner(record)?) {
                        self.symbols[*symbol].parameters.push(parameter);
                    } else if let Some(sub) = subs.get(&owner(record)?) {
                        self.subs[*sub].parameters.push(parameter);
                    } else if !record.has("OWNERINDEX") {
                        self.parameters.push(parameter);
                    }
                }
                "16" => {
                    if let Some(sub) = subs.get(&owner(record)?) {
                        self.subs[*sub].entries.push(record.text("NAME"));
                    }
                }
                "32" => {
                    if let Some(sub) = subs.get(&owner(record)?) {
                        self.subs[*sub].name = record.text("TEXT");
                    }
                }
                "33" => {
                    if let Some(sub) = subs.get(&owner(record)?) {
                        self.subs[*sub].file = record.text("TEXT");
                        places.push(place(Is::SubFile(*sub)));
                    }
                }
                "45" => {
                    let symbol = lists.get(&owner(record)?);
                    let is_footprint = record.text("MODELTYPE").eq_ignore_ascii_case("PCBLIB");
                    if let (Some(symbol), true) = (symbol, is_footprint) {
                        let own = &mut self.symbols[*symbol];
                        if record.is_on("ISCURRENT") {
                            let name = record.text("MODELNAME");
                            own.fields.insert(etchy_circuit::FIELD_FOOTPRINT, name);
                        }
                    }
                }
                _ => {}
            }
        }
        for (n, record) in records.iter().enumerate() {
            if record.text("RECORD") == "41" && record.text("NAME") == "PinUniqueId" {
                if let Some((symbol, pin)) = pins.get(&owner(record)?) {
                    places.push(Place {
                        record: ranges[n].clone(),
                        is: Is::PinParameter(*symbol, *pin),
                    });
                }
            }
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

    /// The file for altium_monkey: the same records, with the ids and file names that
    /// `symbol`, `pin`, `sub` and `file` give, and without the name of any other file.
    /// Pictures are left out.
    pub fn copy(&self, names: &CopyNames<'_>) -> std::io::Result<Vec<u8>> {
        let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new()))?;
        for (name, stream) in &self.streams {
            let written = match *name == MAIN {
                true => self.rewritten(stream, names)?,
                false => stream.clone(),
            };
            file.create_stream(name)?.write_all(&written)?;
        }
        file.flush()?;
        Ok(file.into_inner().into_inner())
    }

    fn rewritten(&self, stream: &[u8], names: &CopyNames<'_>) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(stream.len());
        let mut done = 0;
        for place in &self.places {
            let (key, value) = match place.is {
                Is::Symbol(n) => ("UNIQUEID", (names.symbol)(n)),
                Is::Pin(n, pin) => ("UNIQUEID", (names.pin)(n, pin)),
                Is::PinParameter(n, pin) => ("TEXT", (names.pin)(n, pin)),
                Is::Sub(n) => ("UNIQUEID", (names.sub)(n)),
                Is::SubFile(n) => ("TEXT", (names.file)(n)),
                Is::NamesFiles => ("FILENAME", String::new()),
            };
            let old = &stream[place.record.clone()];
            let mut new = Vec::with_capacity(old.len());
            for (_, name, text) in pieces(old) {
                let plain = capitals(name);
                let plain = plain.strip_prefix("%UTF8%").unwrap_or(&plain);
                // A sheet record can also name its template.
                if plain != key && !plain.contains("FILENAME") && plain != "LIBRARYPATH" {
                    new.push(b'|');
                    new.extend_from_slice(name);
                    new.push(b'=');
                    new.extend_from_slice(text);
                }
            }
            if !value.is_empty() {
                new.extend_from_slice(format!("|{key}={value}").as_bytes());
            }
            new.push(0);
            if new.len() > 0xFF_FFFF {
                return Err(std::io::Error::other("a record is too long"));
            }
            out.extend_from_slice(&stream[done..place.record.start - 4]);
            out.extend_from_slice(&(new.len() as u32).to_le_bytes());
            out.extend_from_slice(&new);
            done = place.record.end;
        }
        out.extend_from_slice(&stream[done..]);
        Ok(out)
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
    pub fn touching(&self) -> Vec<Vec<(usize, usize)>> {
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
        let mut left = Lines::MOST;
        for at in points {
            for wire in on_line.through(at, &mut left) {
                groups.join(Node::At(at), Node::Wire(wire));
            }
        }
        let mut out: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (n, p, at) in pins {
            out.entry(groups.of(Node::At(at))).or_default().push((n, p));
        }
        out.into_values().filter(|group| group.len() > 1).collect()
    }
}

/// What the copy has instead of the design's own ids and file names.
pub(crate) struct CopyNames<'a> {
    pub symbol: &'a dyn Fn(usize) -> String,
    pub pin: &'a dyn Fn(usize, usize) -> String,
    pub sub: &'a dyn Fn(usize) -> String,
    pub file: &'a dyn Fn(usize) -> String,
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
            ("description", record.text("COMPONENTDESCRIPTION")),
            ("design item", record.text("DESIGNITEMID")),
            ("library", record.text("SOURCELIBRARYNAME")),
            (KIND, kind_name(&kind.to_string())),
        ];
        Ok(Self {
            id: record.text("UNIQUEID"),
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
        let kind = record.text("ELECTRICAL");
        let electrical =
            electrical(&kind).ok_or_else(|| format!("a pin has the unknown type {kind}"))?;
        // What Altium calls this key is not documented, so any that says so counts.
        let named = record.0.keys().find(|k| k.contains("HIDDENNET"));
        let hidden_net = named.map(|key| record.text(key.trim_start_matches("%UTF8%")));
        Ok(Self {
            number: record.text("DESIGNATOR"),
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
struct Lines {
    /// By height, with both ends and the wire.
    level: HashMap<i64, Vec<(i64, i64, usize)>>,
    upright: HashMap<i64, Vec<(i64, i64, usize)>>,
}

impl Lines {
    /// How many pieces may be looked at for one sheet. Real sheets need thousands.
    const MOST: usize = 50_000_000;

    /// A slanted piece only connects at its ends here.
    fn add(&mut self, a: Point, b: Point, wire: usize) {
        if a.1 == b.1 {
            let list = self.level.entry(a.1).or_default();
            list.push((a.0.min(b.0), a.0.max(b.0), wire));
        } else if a.0 == b.0 {
            let list = self.upright.entry(a.0).or_default();
            list.push((a.1.min(b.1), a.1.max(b.1), wire));
        }
    }

    fn through(&self, at: Point, left: &mut usize) -> Vec<usize> {
        let level = self.level.get(&at.1).map(|l| (at.0, l));
        let upright = self.upright.get(&at.0).map(|l| (at.1, l));
        let mut out = Vec::new();
        for (along, list) in level.into_iter().chain(upright) {
            let Some(rest) = left.checked_sub(list.len()) else {
                *left = 0;
                return out;
            };
            *left = rest;
            let on = list.iter().filter(|(a, b, _)| (*a..=*b).contains(&along));
            out.extend(on.map(|(_, _, wire)| *wire));
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Node {
    At(Point),
    Wire(usize),
}

/// What is joined to what.
#[derive(Default)]
struct Groups {
    numbers: HashMap<Node, usize>,
    above: Vec<usize>,
}

impl Groups {
    fn of(&mut self, node: Node) -> usize {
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

    fn join(&mut self, a: Node, b: Node) {
        let (a, b) = (self.of(a), self.of(b));
        self.above[a] = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use etchy_circuit::{FIELD_FOOTPRINT, FIELD_SYMBOL};

    fn read(drawing: &Drawing) -> Sheet {
        read_sheet(&drawing.bytes()).unwrap()
    }

    fn error(bytes: &[u8]) -> String {
        read_sheet(bytes).unwrap_err()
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
        assert!(with("RECORD=2|OwnerIndex=0").contains("belongs to no part"));
        assert!(with("RECORD=27|LocationCount=2000000000").contains("points"));
        assert!(with("RECORD=27|LocationCount=x").contains("not a number"));
        assert!(with("RECORD=1|CurrentPartId=-3").contains("unit -3"));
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
        let groups: BTreeSet<Vec<String>> = s
            .touching()
            .iter()
            .map(|g| g.iter().map(name).collect())
            .collect();
        let expected = [vec!["R1.2", "R2.1", "R3.1"], vec!["R4.2", "R5.1"]];
        let expected = expected.map(|g| g.into_iter().map(String::from).collect());
        assert_eq!(groups, expected.into());
        // Under a mask nothing connects.
        d.add("RECORD=211|Location.X=30|Location.Y=-20|Corner.X=130|Corner.Y=60");
        assert_eq!(read(&d).touching().len(), 1);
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
                symbol: &|n| format!("S{n}"),
                pin: &|n, p| format!("P{n}{p}"),
                sub: &|n| format!("B{n}"),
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
