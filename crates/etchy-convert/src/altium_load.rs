//! One Altium project to a circuit that has been checked against its files.
//!
//! altium_monkey finds the nets and the numbers of parts in channels. Everything else
//! comes from the files as etchy reads them, and every sheet, part and pin there has to
//! be in altium_monkey's answer.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use etchy_circuit::{
    Circuit, Net, Part, Pin, Variant, Warning, WarningKind, FIELD_FITTED, FIELD_FOOTPRINT,
    FIELD_SYMBOL, FIELD_VALUE,
};

use crate::altium::{
    drop_repeated_ids, read_with_names, unknown_in_variant, variation_fields, AltiumNetlist,
};
use crate::altium_fields::{copy_field, parameter_field, Made};
use crate::altium_places::AltiumSource;
use crate::altium_project::{breaks_line, sections_of, Section};
use crate::altium_sheet::{
    could_be_a_file, CopyNames, Sheet, Symbol, Thing, What, GRAPHICAL, KIND,
};
use crate::altium_text::{is_formula, Filler, Texts};
use crate::altium_tree::{read_tree, NewIds, Tree};
use crate::board_nets::{listed_in_altium, BoardNets};
use crate::kicad::{folders_of, read_up_to, way_to, Schematic, Source};
use crate::names::{new_key, Names, Original, FOLDER};
use crate::netlist::{is_unit_field, MAX_NETLIST_BYTES};
use crate::python::{read_with_python, TESTED};
use crate::sheets::unit_letters;
use crate::tool::is_inside;
use crate::units::{complete_part, complete_variant, Said};
use crate::work::Work;
use crate::{Cancel, ConvertError, Tool};

/// How long altium_monkey may take: two minutes, and more for a large project. It needs a
/// minute or two for 2,500 parts with 20,000 pins, which are 8 MB of records.
fn time_limit(tree: &Tree) -> Duration {
    let records: u64 = tree.uses.iter().map(|u| tree.sheets[u.sheet].size).sum();
    Duration::from_secs((120 + records / 1_000_000 * 45).min(900))
}

type Fields = BTreeMap<String, String>;

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Tool(what))
}

/// A symbol on one use of its sheet: the use, and the number of the symbol there.
type Placed = (usize, usize);

/// Reads a `.PrjPcb` with altium_monkey. `forbidden` are the folders of the designs being
/// compared, as from [`crate::design_folders`]: Python loads nothing from the other design
/// either. Those of this one are always included.
pub fn load_altium(
    path: &Path,
    tool: &Tool,
    forbidden: &[PathBuf],
    cancel: &Cancel,
) -> Result<Schematic, ConvertError> {
    let work = &Work::new(cancel);
    let (tree, ids) = read_tree(path, work)?;
    let shown = path.display().to_string();
    if tree
        .uses
        .iter()
        .all(|u| tree.sheets[u.sheet].symbols.is_empty())
    {
        return Err(ConvertError::Design(format!("{shown} has no parts")));
    }
    for (n, sheet) in tree.sheets.iter().enumerate() {
        // It could be the name of another net, and a change of the parameter would join
        // or part them.
        if let Some(label) = sheet.labels.iter().find(|l| is_formula(l)) {
            return Err(ConvertError::Design(format!(
                "a net on {} is named {label}, which Altium may fill in from a parameter; \
                 altium_monkey does not, so etchy can't tell what it is connected to. Write \
                 the name of the net there",
                tree.file(n).display()
            )));
        }
    }
    let files = tree.files();
    let folders = folders_of(&files);
    // Whoever chose the program may not have known every folder of the design.
    let mut kept_out = folders.clone();
    kept_out.extend(forbidden.iter().filter(|f| !folders.contains(f)).cloned());
    if is_inside(&tool.path, &kept_out) {
        return bad(format!(
            "{} is inside the design folder, so etchy will not run it",
            tool.path.display()
        ));
    }

    let key = new_key(|key| is_in_design(key, &tree));
    let temp = tempfile::Builder::new()
        .prefix(&key)
        .rand_bytes(0)
        .tempdir()
        .map_err(|e| ConvertError::file(&env::temp_dir(), e))?;
    let paths = Paths::new(&tree, &ids, work)?;
    let copy = write_copy(&tree, &ids, &paths, &key, temp.path(), work)?;
    let output = temp.path().join("answer.json");
    let out = read_with_python(
        tool,
        &copy.root,
        &output,
        &kept_out,
        time_limit(&tree),
        cancel,
    )?;
    let (name, version) = (&tool.name, &tool.version);
    if !out.ok {
        // Python says where the problem was first and what it was last.
        let said = copy.names.plain(&out.stderr)?;
        let last: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
        let last = last.last().map_or("it said nothing", |l| *l);
        let last: String = last.chars().take(500).collect();
        return bad(format!("{name} {version} could not read {shown}: {last}"));
    }
    let Ok(json) = read_up_to(&output, MAX_NETLIST_BYTES as u64 + 1) else {
        return bad(format!(
            "{name} {version} reported success but wrote nothing for {shown}"
        ));
    };
    if cancel.is_cancelled() {
        return Err(ConvertError::Cancelled);
    }

    let mut netlist = read_with_names(&json, &copy.names)?;
    let mut warnings = Vec::new();
    if version != TESTED {
        let text = format!("etchy is tested with altium_monkey {TESTED}, and this is {version}");
        warnings.push(Warning::new(WarningKind::UntestedVersion, version, text));
    }
    for line in out.stdout.lines().chain(out.stderr.lines()).map(str::trim) {
        if !line.is_empty() {
            let line = copy.names.plain(line)?;
            let text = format!("{name}: {line}");
            warnings.push(Warning::new(WarningKind::ToolMessage, &line, text));
        }
    }
    let failed = |e| match e {
        Problem::Says(what) => ConvertError::Tool(format!("{name} {version} {what}")),
        Problem::Stop(e) => e,
    };
    let found = check(&netlist, &tree, &ids, &copy.sheets, &mut warnings, work).map_err(failed)?;
    warnings.append(&mut netlist.warnings);
    warnings.extend(paths.warnings.iter().cloned());
    let files_say = Files {
        tree: &tree,
        ids: &ids,
        paths: &paths,
        entries: &copy.entries,
        work,
    };
    let circuit = complete(&netlist, &files_say, &found, &mut warnings)?;
    // Both the answer and the files can give the same one.
    let mut seen = BTreeSet::new();
    warnings.retain(|w| seen.insert((w.kind, w.text.clone())));
    let maps = pad_maps(&tree, &found, work);
    let boards = listed_in_altium(
        &tree.project.root,
        &tree.project.boards,
        &circuit,
        |board| match &maps {
            Ok(maps) => pads_to_pins(board, maps, work),
            Err(e) => Err(ConvertError::Design(e.to_string())),
        },
        (tool, &kept_out, cancel),
    )?;
    let parts = found.part_of().into_iter();
    let parts = parts.map(|(at, part)| (at, part.clone())).collect();
    drop(maps);
    let source = AltiumSource { tree, ids, parts };
    let source = Source::Altium(Arc::new(source), tool.clone());
    Ok(Schematic {
        circuit,
        boards,
        label: shown,
        read_with: format!("{name} {version}"),
        files,
        folders,
        warnings,
        source,
    })
}

/// The pins of a part by the pad that each has, for parts whose symbol says so.
type PadMaps<'a> = HashMap<&'a str, HashMap<&'a str, BTreeSet<&'a str>>>;

fn pad_maps<'a>(
    tree: &'a Tree,
    found: &'a Found,
    work: &Work<'_>,
) -> Result<PadMaps<'a>, ConvertError> {
    let mut maps: PadMaps<'a> = HashMap::new();
    for (designator, units) in &found.parts {
        let symbols = units
            .values()
            .map(|(at, symbol)| &tree.sheets[tree.uses[*at].sheet].symbols[*symbol]);
        let symbols: Vec<&Symbol> = symbols.collect();
        // One pin can also stand for several pads, with a number such as `1,7,33`.
        let is_plain =
            |s: &&Symbol| s.pads.is_empty() && !s.pins.iter().any(|p| p.number.contains(','));
        if symbols.iter().all(is_plain) {
            continue;
        }
        let map = maps.entry(designator).or_default();
        for symbol in symbols {
            let texts = symbol.pads.values().map(|pads| pads.len() + 10);
            let numbers = symbol.pins.iter().map(|pin| pin.number.len() + 10);
            work.text(&[texts.chain(numbers).sum()])?;
            // Several pins can have one number, and that has one list.
            let numbers: BTreeSet<&str> = symbol.pins.iter().map(|p| p.number.as_str()).collect();
            for number in numbers {
                match symbol.pads.get(number) {
                    Some(pads) => {
                        for pad in pads.split(", ") {
                            map.entry(pad.trim()).or_default().insert(number);
                        }
                    }
                    None => {
                        for pad in number.split(',') {
                            map.entry(pad.trim()).or_default().insert(number);
                        }
                    }
                }
            }
        }
    }
    Ok(maps)
}

/// The board by the pins of the symbols, whatever pads those have.
fn pads_to_pins(
    board: BoardNets,
    maps: &PadMaps<'_>,
    work: &Work<'_>,
) -> Result<BoardNets, ConvertError> {
    // The names of its nets are copied for every pin of a pad.
    let count = |pad: &Pin, names: usize| {
        let map = maps.get(pad.part.as_str());
        let pins = map.and_then(|map| map.get(pad.number.as_str()));
        let pins = pins.map_or(1, BTreeSet::len);
        work.text(&[pins, pad.part.len() + pad.number.len() + names + 100])
    };
    let to_pins = |pad: &Pin| -> Vec<Pin> {
        let Some(map) = maps.get(pad.part.as_str()) else {
            return vec![pad.clone()];
        };
        match map.get(pad.number.as_str()) {
            Some(pins) => pins.iter().map(|pin| Pin::new(&pad.part, *pin)).collect(),
            // It is not the pin of this number, which has another pad.
            None => vec![Pin::new(&pad.part, format!("pad {}", pad.number))],
        }
    };
    let mut out = BoardNets {
        file: board.file,
        board_only: board.board_only,
        warnings: board.warnings,
        ..BoardNets::default()
    };
    for (pad, nets) in &board.pins {
        let names = nets.iter().flatten().map(|net| net.name.len());
        count(pad, names.map(|name| name + 50).sum())?;
        for pin in to_pins(pad) {
            out.pins
                .entry(pin)
                .or_default()
                .extend(nets.iter().cloned());
        }
    }
    Ok(out)
}

/// Every file that [`load_altium`] would read, without running anything.
pub(crate) fn altium_files(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    let cancel = Cancel::default();
    Ok(read_tree(path, &Work::new(&cancel))?.0.files())
}

fn all_sections(tree: &Tree) -> impl Iterator<Item = &Section> {
    let annotation = tree.annotation.iter().flat_map(|(_, sections)| sections);
    tree.project.sections.iter().chain(annotation)
}

/// Whether text is anywhere in the design.
fn is_in_design(text: &str, tree: &Tree) -> bool {
    let has = |s: &Section| {
        let entries = s.entries.iter();
        s.name.contains(text)
            || entries
                .clone()
                .any(|(k, v)| k.contains(text) || v.contains(text))
    };
    all_sections(tree).any(has)
        || tree.sheets.iter().any(|sheet| sheet.has_text(text))
        || tree
            .files()
            .iter()
            .any(|f| f.to_string_lossy().contains(text))
}

/// The paths of symbols and sheets, as the design's other files refer to them.
struct Paths {
    known: Vec<Known>,
    /// By the path in capitals.
    exact: HashMap<String, Vec<usize>>,
    /// The same without the numbers of channels.
    loose: HashMap<String, Vec<usize>>,
    /// The symbols by their own id.
    last: HashMap<String, Alike>,
    /// The symbols by the number on the sheet.
    numbered: HashMap<String, Alike>,
    warnings: Vec<Warning>,
}

/// Symbols that something could be for. Many entries can have the same ones, so they share
/// the list.
type Alike = Rc<[Placed]>;

struct Known {
    /// Its path in the copy.
    new: String,
    /// `None` for a sheet.
    symbol: Option<Placed>,
}

/// A path without what files write in different ways: the first `\`, the case, and `@1`
/// at the end.
fn plain_path(path: &str) -> String {
    let path = path.trim();
    let path = match path.rsplit_once('@') {
        Some((start, end)) if end.bytes().all(|b| b.is_ascii_digit()) => start,
        _ => path,
    };
    let path = path.trim_start_matches('\\').to_uppercase();
    match path.is_empty() {
        true => path,
        false => format!("\\{path}"),
    }
}

/// A path in capitals without the number of a channel before each id.
fn without_channels(path: &str) -> String {
    let ids = path.split('\\');
    let ids = ids.map(|id| id.trim_start_matches(|c: char| c.is_ascii_digit()));
    ids.collect::<Vec<_>>().join("\\")
}

impl Paths {
    fn new(tree: &Tree, ids: &NewIds, work: &Work<'_>) -> Result<Self, ConvertError> {
        let mut last: HashMap<String, Vec<Placed>> = HashMap::new();
        let mut numbered: HashMap<String, Vec<Placed>> = HashMap::new();
        let mut out = Self {
            known: Vec::new(),
            exact: HashMap::new(),
            loose: HashMap::new(),
            last: HashMap::new(),
            numbered: HashMap::new(),
            warnings: Vec::new(),
        };
        for (n, at) in tree.uses.iter().enumerate() {
            work.text(&[3 * at.path.len() + at.new_path.len()])?;
            out.add(&at.path, at.new_path.clone(), None);
            for (s, symbol) in tree.sheets[at.sheet].symbols.iter().enumerate() {
                let own = numbered.entry(symbol.designator.clone()).or_default();
                own.push((n, s));
                if symbol.id.is_empty() {
                    continue;
                }
                work.text(&[4 * (at.path.len() + symbol.id.len()) + at.new_path.len() + 30])?;
                let old = format!("{}\\{}", at.path, symbol.id);
                let new = format!("{}\\{}", at.new_path, ids.symbol(at.sheet, s));
                let own = last.entry(symbol.id.to_uppercase()).or_default();
                own.push((n, s));
                out.add(&old, new, Some((n, s)));
            }
        }
        let shared = |map: HashMap<String, Vec<Placed>>| {
            let lists = map.into_iter();
            lists.map(|(key, list)| (key, Alike::from(list))).collect()
        };
        out.last = shared(last);
        out.numbered = shared(numbered);
        let has_nets = |(_, sections): &(PathBuf, Vec<Section>)| {
            let mut nets = sections
                .iter()
                .filter(|s| s.name.eq_ignore_ascii_case("NetNameManager"));
            nets.any(|s| !s.entries.is_empty())
        };
        if let Some((file, _)) = tree.annotation.as_ref().filter(|a| has_nets(a)) {
            let file = file.display().to_string();
            let text = format!(
                "{file} gives nets other names on the board; altium_monkey does not use those, \
                 so they are not compared"
            );
            out.warnings
                .push(Warning::new(WarningKind::NotCompared, file, text));
        }
        Ok(out)
    }

    fn add(&mut self, old: &str, new: String, symbol: Option<Placed>) {
        let n = self.known.len();
        self.known.push(Known { new, symbol });
        let old = plain_path(old);
        let loose = without_channels(&old);
        self.exact.entry(old).or_default().push(n);
        self.loose.entry(loose).or_default().push(n);
    }

    fn only<'a>(&'a self, map: &HashMap<String, Vec<usize>>, key: &str) -> Option<&'a Known> {
        match map.get(key).map(Vec::as_slice) {
            Some([one]) => self.known.get(*one),
            _ => None,
        }
    }

    /// What a path stands for, if there is no doubt. The number of a channel can be
    /// missing where there is only one.
    fn find(&self, path: &str) -> Option<&Known> {
        let path = plain_path(path);
        match self.exact.contains_key(&path) {
            true => self.only(&self.exact, &path),
            false => self.only(&self.loose, &without_channels(&path)),
        }
    }

    /// The symbols with the id at the end of a path, whatever is before it.
    fn with_last_id(&self, path: &str) -> Option<&Alike> {
        let path = plain_path(path);
        self.last.get(path.rsplit('\\').next().unwrap_or_default())
    }
}

/// One entry of the `.Annotation` file that gives a part its number.
struct Entry {
    /// All that it says.
    text: String,
    /// The number that it gives.
    physical: String,
    /// The symbols that it is for, or could be for.
    symbols: Alike,
    /// It was found by its whole path, so it can be checked.
    certain: bool,
}

struct Copy {
    root: PathBuf,
    names: Names,
    /// The name of each sheet's file.
    sheets: Vec<String>,
    entries: Vec<Entry>,
}

/// Writes the project that altium_monkey reads, from what etchy has read. It is one
/// folder with files that etchy names, and the project file lists nothing but the sheets
/// that etchy has read. No name of a file or folder in the design gets into it, except in
/// text that is only text.
fn write_copy(
    tree: &Tree,
    ids: &NewIds,
    paths: &Paths,
    key: &str,
    temp: &Path,
    work: &Work<'_>,
) -> Result<Copy, ConvertError> {
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let to = temp.join(FOLDER);
    fs::create_dir(&to).map_err(failed)?;
    let count = tree.sheets.len();
    let sheets: Vec<String> = (1..=count)
        .map(|n| format!("{}.SchDoc", Names::stem(key, n)))
        .collect();
    for (n, sheet) in tree.sheets.iter().enumerate() {
        work.steps(&[1])?;
        let bytes = sheet
            .copy(&CopyNames {
                drawing: false,
                symbol: &|s| ids.symbol(n, s).into(),
                pin: &|s, p| ids.pin(n, s, p).into(),
                sub: &|s| ids.sub(n, s).into(),
                thing: &|t| ids.thing(n, t).into(),
                file: &|s| sheets[tree.links[n][s]].clone(),
            })
            .map_err(|why| {
                ConvertError::Design(format!("{} can't be used: {why}", tree.file(n).display()))
            })?;
        fs::write(to.join(&sheets[n]), bytes).map_err(failed)?;
    }
    let project = Names::stem(key, count + 1);
    let root = to.join(format!("{project}.PrjPcb"));
    let text = write_sections(&project_sections(tree, &sheets));
    let text = text.map_err(|why| bad_copy(&tree.project.root, &why))?;
    fs::write(&root, text).map_err(failed)?;
    let mut entries = Vec::new();
    if let Some((from, given)) = &tree.annotation {
        let sections;
        (sections, entries) = annotation_sections(given, paths, tree, &sheets, ids);
        let file = to.join(format!("{project}.Annotation"));
        let text = write_sections(&sections).map_err(|why| bad_copy(from, &why))?;
        fs::write(file, text).map_err(failed)?;
    }

    let text =
        |name: Option<&std::ffi::OsStr>| name.unwrap_or_default().to_string_lossy().into_owned();
    let own = &tree.project;
    let files = own.sheets.iter().chain([&own.root]).map(|file| Original {
        way: way_to(&own.root, file),
        name: text(file.file_name()),
        stem: text(file.file_stem()),
    });
    let real = fs::canonicalize(temp).unwrap_or_else(|_| temp.into());
    let names = Names::new(key.into(), &[temp, &real], files.collect()).with_ending(".SchDoc");
    Ok(Copy {
        root,
        names,
        sheets,
        entries,
    })
}

fn bad_copy(file: &Path, why: &str) -> ConvertError {
    ConvertError::Design(format!("{} can't be used: {why}", file.display()))
}

/// Writes sections as text, and reads that again to see that Python finds the same ones.
fn write_sections(sections: &[Section]) -> Result<Vec<u8>, String> {
    let mut out = String::from("\u{feff}");
    let mut names = BTreeSet::new();
    for section in sections {
        let name = &section.name;
        let plain = |c: char| c.is_ascii_alphanumeric();
        if name.is_empty() || !name.chars().all(plain) || !names.insert(name.to_lowercase()) {
            return Err(format!(
                "the section [{}] is there twice or has a wrong name",
                shown(name)
            ));
        }
        out += &format!("[{name}]\r\n");
        let mut keys = BTreeSet::new();
        for (key, value) in &section.entries {
            let plain = |c: char| c.is_ascii_alphanumeric() || "_-. ".contains(c);
            let first = key
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            if !first || !key.chars().all(plain) || !keys.insert(key.to_lowercase()) {
                let key = shown(key);
                return Err(format!("[{name}] has {key} twice, or it is a wrong name"));
            }
            if value.chars().any(|c| c.is_control() || breaks_line(c)) {
                return Err(format!(
                    "{key} in [{name}] has a character that is not text: {}",
                    shown(value)
                ));
            }
            out += &format!("{key}={value}\r\n");
        }
        out += "\r\n";
    }
    let lines: Vec<&str> = out[3..].split(breaks_line).collect();
    if sections_of(lines.into_iter())? != sections {
        return Err("the copy of it is not read as it was written".into());
    }
    Ok(out.into_bytes())
}

/// The start of a text for a message, with everything unusual as a number.
fn shown(text: &str) -> String {
    text.escape_debug().take(60).collect()
}

/// How nets and channels get their names, the sheets, the parameters and the variants.
/// Everything else in a project is about output, libraries and Altium itself.
fn project_sections(tree: &Tree, sheets: &[String]) -> Vec<Section> {
    let mut out = Vec::new();
    for section in &tree.project.sections {
        let is_design = section.name.eq_ignore_ascii_case("Design");
        if is_design {
            // Only settings that can't be a path. How the numbers in channels are made can
            // have the same characters, and is no more than text.
            let is_path = |v: &str| v.contains(['\\', '/', ':']);
            let names = ["ChannelDesignatorFormatString", "ChannelRoomLevelSeperator"];
            let is_names = |key: &str| names.iter().any(|n| key.eq_ignore_ascii_case(n));
            let mut own = section.clone();
            own.entries
                .retain(|(key, value)| !is_path(value) || is_names(key));
            out.push(own);
        } else if section.is_numbered("Parameter") || section.is_numbered("ProjectVariant") {
            out.push(section.clone());
        }
    }
    let listed = tree.project.listed_in.iter().zip(sheets);
    out.extend(listed.map(|(name, sheet)| Section {
        name: name.clone(),
        entries: vec![("DocumentPath".into(), sheet.clone())],
    }));
    out
}

/// The numbers of parts and sheets in channels, with etchy's ids. What is said of a part
/// that is gone is left out.
fn annotation_sections(
    sections: &[Section],
    paths: &Paths,
    tree: &Tree,
    sheets: &[String],
    ids: &NewIds,
) -> (Vec<Section>, Vec<Entry>) {
    let base = |name: &str| {
        let name = name.replace('\\', "/");
        name.rsplit('/').next().unwrap_or_default().to_lowercase()
    };
    let by_name: HashMap<String, &String> = tree
        .project
        .sheets
        .iter()
        .map(|file| base(&file.to_string_lossy()))
        .zip(sheets)
        .collect();
    let new_path = |(at, symbol): Placed| {
        let at = &tree.uses[at];
        format!("{}\\{}", at.new_path, ids.symbol(at.sheet, symbol))
    };
    let nothing = Alike::from([]);
    let mut out = Vec::new();
    let mut found = Vec::new();
    for section in sections {
        let is = |name: &str| section.name.eq_ignore_ascii_case(name);
        if !is("DesignatorManager") && !is("SheetNumberManager") {
            continue;
        }
        // The keys of one entry end in the same number.
        let mut rows: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for (key, value) in &section.entries {
            let name = key.trim_end_matches(|c: char| c.is_ascii_digit());
            let row = rows.entry(&key[name.len()..]).or_default();
            row.push((name, value));
        }
        let mut entries = Vec::new();
        for (number, row) in rows {
            let get = |key: &str| {
                let mut same = row.iter().filter(|(k, _)| k.eq_ignore_ascii_case(key));
                same.next().map_or("", |(_, value)| *value)
            };
            let path = get("UniqueID");
            let known = paths.find(path);
            let mut new = known.map(|k| k.new.clone());
            if is("DesignatorManager") && !number.is_empty() {
                let certain = known.and_then(|k| k.symbol);
                let alike = paths.with_last_id(path);
                // Above that symbol there was another sheet symbol once. There is only one
                // it can be for.
                if let (Some([one]), None) = (alike.map(|a| &a[..]), &new) {
                    new = Some(new_path(*one));
                }
                let symbols = match certain {
                    Some(one) => Alike::from([one]),
                    None => {
                        let numbered = paths.numbered.get(get("LogicalDesignator"));
                        alike.or(numbered).unwrap_or(&nothing).clone()
                    }
                };
                let text: Vec<String> = row.iter().map(|(k, v)| format!("{k}={v}")).collect();
                found.push(Entry {
                    text: text.join(", "),
                    physical: get("PhysicalDesignator").into(),
                    symbols,
                    certain: certain.is_some(),
                });
            }
            // What is said of something that is gone is left out.
            if new.is_none() && !number.is_empty() {
                continue;
            }
            for (name, value) in &row {
                let value = match name.to_lowercase().as_str() {
                    "uniqueid" => new.clone().unwrap_or_default(),
                    "documentname" => match by_name.get(&base(value)) {
                        Some(sheet) => (*sheet).clone(),
                        None => continue,
                    },
                    "logicaldesignator"
                    | "logicalpartid"
                    | "channelname"
                    | "physicaldesignator"
                    | "physicaldesignatorlocked"
                    | "sheetnumber"
                    | "sheetnumberorder"
                    | "documentnumber" => value.to_string(),
                    _ => continue,
                };
                entries.push((format!("{name}{number}"), value));
            }
        }
        out.push(Section {
            name: section.name.clone(),
            entries,
        });
    }
    (out, found)
}

/// Compares the entries of the `.Annotation` file with the numbers that parts got. One
/// that did not have its effect, or may not have, is added to the parts it could be for, so
/// that a change of it is listed.
fn unused_entries(
    entries: &[Entry],
    found: &Found,
    warnings: &mut Vec<Warning>,
    work: &Work<'_>,
) -> Result<BTreeMap<String, String>, ConvertError> {
    let part_of = found.part_of();
    let mut out: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for entry in entries {
        // Every entry can have the same thousands of parts. Each takes a few steps.
        work.steps(&[entry.symbols.len(), 10])?;
        let parts: BTreeSet<&String> = entry
            .symbols
            .iter()
            .filter_map(|at| part_of.get(at).copied())
            .collect();
        let one = parts.first().filter(|_| parts.len() == 1);
        let done = one.is_some_and(|part| **part == entry.physical);
        if parts.is_empty() || (entry.certain && (done || entry.physical.is_empty())) {
            continue;
        }
        let names = list(parts.iter().copied());
        work.text(&[2 * names.len() + entry.text.len() + 200])?;
        let text = format!(
            "the project's .Annotation file has an entry for {names} that {}, so the number on \
             the board can be another one; etchy compares it as it is written: {}",
            match entry.certain {
                true => "altium_monkey does not follow",
                false => "does not clearly say which part it is for",
            },
            entry.text
        );
        warnings.push(Warning::new(WarningKind::NotCompared, names, text));
        for part in parts {
            work.text(&[entry.text.len() + 3])?;
            out.entry(part.clone()).or_default().insert(&entry.text);
        }
    }
    let text = |(part, texts): (String, BTreeSet<&str>)| {
        (part, texts.into_iter().collect::<Vec<_>>().join(" / "))
    };
    Ok(out.into_iter().map(text).collect())
}

fn list<'a>(items: impl IntoIterator<Item = &'a String>) -> String {
    let mut items = items.into_iter();
    let first: Vec<&str> = items.by_ref().take(20).map(String::as_str).collect();
    let more = match items.count() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    first.join(", ") + &more
}

/// Where each symbol ended up: the part that it belongs to.
struct Found {
    parts: BTreeMap<String, BTreeMap<u64, Placed>>,
    /// The net of each pin, by its number among the pins of the symbol.
    net_of: HashMap<(usize, usize, usize), usize>,
}

impl Found {
    fn part_of(&self) -> HashMap<Placed, &String> {
        let parts = self.parts.iter();
        parts
            .flat_map(|(part, units)| units.values().map(move |at| (*at, part)))
            .collect()
    }
}

/// Why a check ends: something about altium_monkey's answer, or anything else.
enum Problem {
    /// The message continues "altium_monkey 2026.11.26 ...".
    Says(String),
    Stop(ConvertError),
}

impl From<ConvertError> for Problem {
    fn from(e: ConvertError) -> Self {
        Self::Stop(e)
    }
}

fn says<T>(what: String) -> Result<T, Problem> {
    Err(Problem::Says(what))
}

/// The sheet entries and ports of the files, by etchy's ids for them, and whether each has
/// nothing on the other side.
struct Open<'a>(HashMap<&'a str, (&'a Thing, bool)>);

/// Names are the same in any case, and without blanks at the ends.
fn plain_name(name: &str) -> String {
    name.trim().to_lowercase()
}

impl<'a> Open<'a> {
    fn new(tree: &'a Tree, ids: &'a NewIds, work: &Work<'_>) -> Result<Self, ConvertError> {
        let ports = |sheet: &Sheet| sheet.ports.iter().map(|p| plain_name(p)).collect();
        let ports: Vec<BTreeSet<String>> = tree.sheets.iter().map(ports).collect();
        // What the symbols for each sheet have. A port has something to go to if one of
        // them has it. An entry needs it on its own sheet.
        let mut entries: Vec<BTreeSet<String>> = vec![BTreeSet::new(); tree.sheets.len()];
        for (sheet, links) in tree.sheets.iter().zip(&tree.links) {
            for (sub, child) in sheet.subs.iter().zip(links) {
                work.steps(&[sub.entries.len() + 1, 20])?;
                entries[*child].extend(sub.entries.iter().map(|e| plain_name(e)));
            }
        }
        let mut out = HashMap::new();
        for (n, sheet) in tree.sheets.iter().enumerate() {
            work.steps(&[sheet.things.len() + 1, 20])?;
            for (t, thing) in sheet.things.iter().enumerate() {
                let others = match thing.what {
                    What::SheetEntry(sub) => &ports[tree.links[n][sub]],
                    What::Port => &entries[n],
                    _ => continue,
                };
                let is_open = !others.contains(&plain_name(&thing.name));
                out.insert(ids.thing(n, t), (thing, is_open));
            }
        }
        Ok(Self(out))
    }
}

/// An entry of a sheet symbol, or a port, that altium_monkey says leads nowhere. That is
/// how an unfinished design is. `None` for any other message, and an error if the files
/// have what it did not find.
fn leads_nowhere(message: &str, id: &str, open: &Open) -> Result<Option<Warning>, Problem> {
    let is_entry = message.starts_with("sheet_entry_not_linked_to_port: ");
    if !is_entry && !message.starts_with("port_not_linked_to_sheet_symbol: ") {
        return Ok(None);
    }
    let place = message.rsplit_once(" at ").map_or("", |(_, place)| place);
    let Some((thing, is_open)) = open.0.get(id) else {
        return says(format!(
            "did not connect something at {place} that is not in the files"
        ));
    };
    let name = &thing.name;
    let text = match (thing.what, is_entry) {
        (What::SheetEntry(_), true) => format!("the sheet entry {name} has no port"),
        (What::Port, false) => format!("the port {name} has no sheet entry"),
        _ => return says(format!("takes {name} for something else than it is")),
    };
    if !is_open {
        return says(format!(
            "did not connect {name} at {place}, though it is on both sides of the sheet symbol"
        ));
    }
    let text = format!("{text} to go to (at {place})");
    Ok(Some(Warning::new(WarningKind::LeadsNowhere, name, text)))
}

/// Compares altium_monkey's answer with the files. The message continues
/// "altium_monkey 2026.11.26 ...".
fn check(
    netlist: &AltiumNetlist,
    tree: &Tree,
    ids: &NewIds,
    copies: &[String],
    warnings: &mut Vec<Warning>,
    work: &Work<'_>,
) -> Result<Found, Problem> {
    let mut errors = Vec::new();
    let open = Open::new(tree, ids, work)?;
    for (message, id) in netlist.errors.iter().zip(&netlist.details.error_ids) {
        match leads_nowhere(message, id, &open)? {
            Some(warning) => warnings.push(warning),
            None => errors.push(message),
        }
    }
    if !errors.is_empty() {
        return says(format!("found errors in the design: {}", list(errors)));
    }
    if tree.annotation.is_some() && !netlist.details.annotation {
        return says("did not read the project's .Annotation file".into());
    }
    let shown = |sheet: usize| tree.file(sheet).display().to_string();
    // The file is named again for every part or label on it.
    let note = |about: &str, text: String| {
        work.text(&[about.len() + text.len()])?;
        Ok::<_, ConvertError>(Warning::new(WarningKind::NotCompared, about, text))
    };

    // Every use of every sheet.
    let mut expected: HashMap<(&str, &str), usize> = HashMap::new();
    for (n, at) in tree.uses.iter().enumerate() {
        expected.insert((at.new_path.as_str(), copies[at.sheet].as_str()), n);
    }
    let mut uses = Vec::new();
    for sheet in &netlist.sheets {
        match expected.remove(&(sheet.path.as_str(), sheet.file.as_str())) {
            Some(n) => uses.push(n),
            None => {
                return says(format!(
                    "listed the sheet {}, which is not in the files",
                    sheet.name
                ))
            }
        }
    }
    let mut left_out: Vec<usize> = expected.into_values().collect();
    left_out.sort_unstable();
    let mut hidden = BTreeSet::new();
    for n in left_out {
        let sheet = tree.uses[n].sheet;
        let above = |at: &usize| tree.uses[*at].above.map(|(above, _)| above);
        for at in std::iter::successors(Some(n), above) {
            work.steps(&[tree.sheets[tree.uses[at].sheet].masks.len() + 1])?;
        }
        let masked = std::iter::successors(Some(n), above).any(|at| {
            tree.uses[at].above.is_some_and(|(above, sub)| {
                let parent = &tree.sheets[tree.uses[above].sheet];
                parent.is_masked(parent.subs[sub].location)
            })
        });
        if masked {
            let name = shown(sheet);
            let text = format!(
                "the sheet {name} is under a compile mask where its sheet symbol is, so nothing \
                 on it is compared there"
            );
            warnings.push(note(&name, text)?);
            hidden.insert(n);
            continue;
        }
        if !tree.sheets[sheet].symbols.is_empty() {
            return says(format!(
                "left out the sheet {}, which has parts. No sheet symbol leads to it, and in a \
                 project with sheet symbols only one top sheet and those below it are read. Add \
                 a sheet symbol for it, or take it out of the project",
                shown(sheet)
            ));
        }
        let name = shown(sheet);
        let text = format!("altium_monkey left out the sheet {name}, which has no parts");
        warnings.push(note(&name, text)?);
    }

    // Every symbol on them.
    let mut by_id: HashMap<&str, (usize, usize)> = HashMap::new();
    for (n, sheet) in tree.sheets.iter().enumerate() {
        by_id.extend((0..sheet.symbols.len()).map(|s| (ids.symbol(n, s), (n, s))));
    }
    let mut parts: BTreeMap<String, BTreeMap<u64, Placed>> = BTreeMap::new();
    let mut part_of: HashMap<Placed, &String> = HashMap::new();
    for (designator, units) in &netlist.units {
        for unit in units {
            let at = uses[unit.sheet];
            let symbol = match by_id.get(unit.id.as_str()) {
                Some((sheet, symbol)) if *sheet == tree.uses[at].sheet => *symbol,
                _ => {
                    return says(format!(
                        "listed a part of {designator} that is not in the files"
                    ))
                }
            };
            let own = &tree.sheets[tree.uses[at].sheet].symbols[symbol];
            if own.unit != unit.unit {
                return says(format!(
                    "takes unit {} of {designator} for unit {}",
                    own.unit, unit.unit
                ));
            }
            if part_of.insert((at, symbol), designator).is_some() {
                return says(format!("listed a symbol of {designator} twice"));
            }
            let units = parts.entry(designator.clone()).or_default();
            if units.insert(own.unit, (at, symbol)).is_some() {
                return says(format!(
                    "found two parts, or two of the same unit, that are both numbered {designator}"
                ));
            }
        }
    }
    for (n, at) in tree.uses.iter().enumerate() {
        if hidden.contains(&n) {
            continue;
        }
        let sheet = &tree.sheets[at.sheet];
        let mut missing = Vec::new();
        for (s, symbol) in sheet.symbols.iter().enumerate() {
            if part_of.contains_key(&(n, s)) {
                continue;
            }
            work.steps(&[sheet.masks.len() + 1])?;
            let why = if symbol.fields[KIND] == GRAPHICAL {
                "is only graphical for Altium"
            } else if sheet.is_masked(symbol.location) {
                "is under a compile mask"
            } else {
                missing.push(symbol.designator.clone());
                continue;
            };
            let name = &symbol.designator;
            let text = format!(
                "{name} on {} {why}, so it is in no netlist and not compared",
                shown(at.sheet)
            );
            warnings.push(note(name, text)?);
        }
        if !missing.is_empty() {
            return says(format!(
                "left out parts on the sheet {}: {}",
                shown(at.sheet),
                list(&missing)
            ));
        }
    }
    if let Some(empty) = netlist
        .circuit
        .parts()
        .keys()
        .find(|d| !parts.contains_key(*d))
    {
        return says(format!(
            "listed the part {empty} without saying where it is"
        ));
    }

    // Every pin of those, on one net.
    let mut net_of: HashMap<(usize, usize, usize), usize> = HashMap::new();
    let mut pins = 0;
    for (designator, units) in &parts {
        work.steps(&[units.len()])?;
        let mut nets: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
        let mut merged = Vec::new();
        for at in units.values() {
            let sheet = tree.uses[at.0].sheet;
            for (p, pin) in tree.sheets[sheet].symbols[at.1].pins.iter().enumerate() {
                let key = (designator.clone(), ids.pin(sheet, at.1, p).to_string());
                let number = &pin.number;
                let place = (at.0, at.1, p);
                let net = match netlist.details.pins.get(&key).map(Vec::as_slice) {
                    None => {
                        merged.push((place, pin));
                        continue;
                    }
                    Some([(got, net)]) if got.trim() == number || !number.is_ascii() => *net,
                    Some([(got, _)]) => {
                        return says(format!("takes the pin {designator}.{number} for {got}"))
                    }
                    Some(_) => {
                        return says(format!("has the pin {designator}.{number} on several nets"))
                    }
                };
                pins += 1;
                nets.entry(number).or_default().insert(net);
                net_of.insert(place, net);
                check_hidden(netlist, designator, pin, net, warnings)?;
            }
        }
        // Of several pins with one number on one net it lists only one. If they are on
        // different nets it lists each.
        for (place, pin) in merged {
            let nets = nets.get(pin.number.as_str());
            let mut nets = nets.into_iter().flatten();
            let (Some(net), None) = (nets.next(), nets.next()) else {
                return says(format!("left out the pin {designator}.{}", pin.number));
            };
            net_of.insert(place, *net);
            check_hidden(netlist, designator, pin, *net, warnings)?;
        }
    }
    let listed: usize = netlist.details.pins.values().map(Vec::len).sum();
    if listed != pins {
        return says(format!("listed {listed} pins, and the files have {pins}"));
    }

    // What touches on a sheet has to be one net.
    let touching = tree.sheets.iter().map(|sheet| sheet.touching(work));
    let touching = touching.collect::<Result<Vec<_>, _>>()?;
    for (n, at) in tree.uses.iter().enumerate() {
        for group in &touching[at.sheet] {
            let known = group.iter().filter_map(|(s, p)| {
                let net = net_of.get(&(n, *s, *p))?;
                let pin = &tree.sheets[at.sheet].symbols[*s].pins[*p].number;
                Some((*net, format!("{}.{pin}", part_of.get(&(n, *s))?)))
            });
            let known: Vec<(usize, String)> = known.collect();
            if let Some(other) = known.iter().find(|(net, _)| *net != known[0].0) {
                return says(format!(
                    "lost a connection: {} and {} are joined on the sheet {}, and it has them \
                     on different nets",
                    known[0].1,
                    other.1,
                    shown(at.sheet)
                ));
            }
        }
    }
    let names: BTreeSet<&String> = netlist.details.nets.iter().flat_map(|n| &n.names).collect();
    let read: BTreeSet<usize> = uses.iter().map(|at| tree.uses[*at].sheet).collect();
    for n in read {
        for label in &tree.sheets[n].labels {
            // A bus is not a net.
            if label.is_empty() || label.contains("..") || names.contains(label) {
                continue;
            }
            let text = format!(
                "the net name {label} on {} is on no net in altium_monkey's answer; it may not \
                 touch a wire",
                shown(n)
            );
            warnings.push(note(label, text)?);
        }
    }
    warnings.sort_by(|a, b| (a.kind, &a.text).cmp(&(b.kind, &b.text)));
    Ok(Found { parts, net_of })
}

/// In older designs a hidden pin is joined to a net by its name alone. altium_monkey does
/// not do that.
fn check_hidden(
    netlist: &AltiumNetlist,
    designator: &str,
    pin: &crate::altium_sheet::SymbolPin,
    net: usize,
    warnings: &mut Vec<Warning>,
) -> Result<(), Problem> {
    let net = &netlist.details.nets[net];
    let name = format!("{designator}.{}", pin.number);
    match &pin.hidden_net {
        Some(to) if pin.hidden && !net.names.contains(to) => says(format!(
            "does not know that the hidden pin {name} is on the net {to}; show the pin in Altium \
             and connect it with a wire"
        )),
        None if pin.hidden && net.pins == 1 && net.made_up => {
            let text = format!(
                "pin {name} is hidden and on no net; if Altium joins it to a net by name, \
                 altium_monkey does not say so"
            );
            warnings.push(Warning::new(WarningKind::NotCompared, name, text));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Fills in the texts of the design's parts.
struct Texter<'a> {
    tree: &'a Tree,
    filler: Filler<'a>,
}

/// What one symbol says, and which parameter is left out because the value is the same
/// text by its own rule.
struct Says {
    said: Said,
    same_as_value: Option<String>,
    /// About how much there is to go through to do it again for a variant.
    size: usize,
}

/// All that a symbol has and says, in bytes.
fn size_of(symbol: &Symbol, said: &Said) -> usize {
    let each = |name: &str, text: &str| name.len() + text.len() + 30;
    let fields = symbol.fields.iter().map(|(n, t)| each(n, t));
    let pads = symbol.pads.iter().map(|(n, t)| each(n, t));
    let parameters = symbol.parameters.iter().map(|(n, t)| each(n, t));
    let said = said.fields.iter().map(|(n, t)| each(n, t));
    fields.chain(pads).chain(parameters).chain(said).sum()
}

/// Counts one part in one variant before anything is done for it. What its units have is
/// read, copied and put together once more, and then every name is looked at for each unit.
fn count_variant(
    base: &BTreeMap<u64, Says>,
    changes: &Texts,
    work: &Work<'_>,
) -> Result<(), ConvertError> {
    let own: usize = base.values().map(|says| says.size).sum();
    let changed: usize = changes.iter().map(|(n, t)| n.len() + t.len() + 30).sum();
    // Every unit gets the changed texts.
    let size = own.saturating_add(changed.saturating_mul(base.len()));
    work.steps(&[size, 3 + base.len()])
}

impl Texter<'_> {
    /// The texts that a part on this use of a sheet can refer to, the nearest first.
    fn above<'t>(&'t self, at: usize, project: &'t Texts) -> Vec<&'t Texts> {
        let mut out = Vec::new();
        let mut next = Some(at);
        while let Some(n) = next {
            let own = &self.tree.uses[n];
            out.push(self.tree.sheets[own.sheet].parameters.as_slice());
            next = own.above.map(|(above, sub)| {
                let parent = &self.tree.sheets[self.tree.uses[above].sheet];
                out.push(parent.subs[sub].parameters.as_slice());
                above
            });
        }
        out.push(project);
        out
    }

    fn symbol(&self, (at, symbol): Placed) -> &Symbol {
        &self.tree.sheets[self.tree.uses[at].sheet].symbols[symbol]
    }

    fn says(&self, placed: Placed, project: &Texts) -> Result<Says, ConvertError> {
        let symbol = self.symbol(placed);
        let same_as_value = follows(&symbol.parameters);
        let mut said = self.with(placed, &symbol.parameters, project)?;
        if let Some(name) = &same_as_value {
            said.fields.remove(&parameter_field(name));
            said.fields
                .insert(Made::ValueFollows.name().into(), name.clone());
        }
        Ok(Says {
            size: size_of(symbol, &said),
            said,
            same_as_value,
        })
    }

    /// What the symbol says if it has these parameters.
    fn with(
        &self,
        placed: Placed,
        parameters: &Texts,
        project: &Texts,
    ) -> Result<Said, ConvertError> {
        let above = self.above(placed.0, project);
        // The names of the fields are texts as well.
        let names = parameters.iter().map(|(name, _)| name.len() + 10);
        let pads = self.symbol(placed).pads.keys().map(|pin| pin.len() + 10);
        self.filler.work.text(&[names.chain(pads).sum()])?;
        let mut said = Said::default();
        for (name, text) in &self.symbol(placed).fields {
            said.fields.insert(name.to_string(), text.clone());
        }
        for (pin, pads) in &self.symbol(placed).pads {
            said.fields.insert(Made::PinPad.of(pin), pads.clone());
        }
        said.fields.insert(FIELD_FITTED.into(), "yes".into());
        said.fields.entry(FIELD_VALUE.into()).or_default();
        let mut times: HashMap<&str, usize> = HashMap::new();
        for (name, text) in parameters {
            let count = times.entry(name).or_default();
            *count += 1;
            let field = match *count {
                1 => parameter_field(name),
                n => copy_field(name, n),
            };
            let filled = self.filler.fill(text, parameters, &above)?;
            if !filled.certain {
                said.open.insert(field.clone());
            }
            said.fields.insert(field, filled.text);
        }
        Ok(said)
    }

    /// The same in a variant that sets these parameters.
    fn in_variant(
        &self,
        placed: Placed,
        base: &Says,
        changes: &[(String, String)],
        project: &Texts,
    ) -> Result<Said, ConvertError> {
        let mut own = self.symbol(placed).parameters.clone();
        for (name, value) in changes {
            self.filler.work.steps(&[own.len()])?;
            let same = |(n, _): &&mut (String, String)| n.eq_ignore_ascii_case(name);
            match own.iter_mut().find(same) {
                Some((_, text)) => text.clone_from(value),
                None => own.push((name.clone(), value.clone())),
            }
        }
        let mut said = self.with(placed, &own, project)?;
        if let Some(name) = &base.same_as_value {
            said.fields
                .insert(Made::ValueFollows.name().into(), name.clone());
            // The base design does not list it, so it is only listed here if it says
            // something of its own.
            let field = parameter_field(name);
            let changed = changes.iter().any(|(n, _)| n.eq_ignore_ascii_case(name));
            if !changed || said.fields.get(&field) == said.fields.get(FIELD_VALUE) {
                said.fields.remove(&field);
            }
        }
        Ok(said)
    }
}

/// The parameter that the value follows, as with `=Value`. Its text is then the value of
/// the part, and listing both would give every change twice.
fn follows(parameters: &Texts) -> Option<String> {
    let mut comments = parameters.iter().filter(|(name, _)| name == "Comment");
    let (_, text) = comments.next()?;
    let wanted = text.strip_prefix('=')?.trim();
    let mut same = parameters
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(wanted));
    let (name, value) = same.next()?;
    let only = same.next().is_none() && comments.next().is_none();
    (only && name != "Comment" && !is_formula(value)).then(|| name.clone())
}

/// The numbered entries of a section, as `Variation` with 1, 2 and so on.
fn numbered<'a>(section: &'a Section, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    section.entries.iter().filter_map(move |(key, value)| {
        let start = key.get(..name.len())?;
        let number = &key[name.len()..];
        let is_number = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        (start.eq_ignore_ascii_case(name) && is_number).then_some((number, value.as_str()))
    })
}

/// `A=1|B=2`
fn row(text: &str) -> BTreeMap<String, String> {
    let pieces = text.split('|').filter_map(|piece| piece.split_once('='));
    pieces.map(|(k, v)| (k.into(), v.into())).collect()
}

/// The parameters of the project, from sections or from the rows of a variant.
fn project_parameters(sections: &[Section]) -> Vec<(String, String)> {
    let own = sections.iter().filter(|s| s.is_numbered("Parameter"));
    own.filter_map(|s| Some((s.get("Name")?.into(), s.get("Value")?.into())))
        .collect()
}

/// What etchy has read itself.
struct Files<'a> {
    tree: &'a Tree,
    ids: &'a NewIds,
    paths: &'a Paths,
    entries: &'a [Entry],
    work: &'a Work<'a>,
}

/// Makes the circuit: the nets of altium_monkey, and the parts as the files have them.
fn complete(
    netlist: &AltiumNetlist,
    files: &Files<'_>,
    found: &Found,
    warnings: &mut Vec<Warning>,
) -> Result<Circuit, ConvertError> {
    let Files {
        tree,
        ids,
        paths,
        entries,
        work,
    } = *files;
    let texter = Texter {
        tree,
        filler: Filler { work },
    };
    let project = project_parameters(&tree.project.sections);

    let mut part_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (designator, units) in &found.parts {
        let own = part_ids.entry(designator.clone()).or_default();
        for at in units.values() {
            let (path, id) = (&tree.uses[at.0].path, &texter.symbol(*at).id);
            if !id.is_empty() {
                work.text(&[path.len() + id.len()])?;
                own.push(format!("{path}\\{id}"));
            }
        }
    }
    drop_repeated_ids(&mut part_ids, warnings);

    let mut entries = unused_entries(entries, found, warnings, work)?;
    let mut parts: BTreeMap<String, Part> = BTreeMap::new();
    let mut says: BTreeMap<&String, BTreeMap<u64, Says>> = BTreeMap::new();
    for (designator, units) in &found.parts {
        let mut own = BTreeMap::new();
        for (unit, at) in units {
            own.insert(*unit, texter.says(*at, &project)?);
        }
        let said: BTreeMap<u64, Said> = own.iter().map(|(n, s)| (*n, s.said.clone())).collect();
        count_units(&said, work)?;
        let first = said.values().next().map(|s| s.fields.clone());
        let mut part = Part {
            designator: designator.clone(),
            ids: part_ids.remove(designator).into_iter().flatten().collect(),
            fields: first.unwrap_or_default(),
            pins: BTreeMap::new(),
        };
        let done = complete_part(&mut part, &said);
        let mut open: BTreeSet<String> = done.open;
        open.extend(
            said.values()
                .next()
                .into_iter()
                .flat_map(|s| s.open.clone()),
        );
        let letters: Vec<String> = units.keys().map(|n| unit_letters(*n)).collect();
        part.fields
            .insert(Made::Units.name().into(), letters.join(", "));
        add_pins(&mut part, units.values().map(|at| texter.symbol(*at)));
        let copies = pin_copies(netlist, &texter, found, units.values());
        part.fields.extend(copies);
        if let Some(text) = entries.remove(designator) {
            part.fields
                .insert(Made::AnnotationEntry.name().into(), text);
        }
        part_warnings(designator, &part, &open, &done.disagree, warnings);
        if let ([symbol], Some(tools)) = (
            &units
                .values()
                .map(|at| texter.symbol(*at))
                .collect::<Vec<_>>()[..],
            netlist.circuit.parts().get(designator),
        ) {
            same_texts(symbol, &part, tools)
                .map_err(|e| ConvertError::Tool(format!("altium_monkey {e}")))?;
        }
        parts.insert(designator.clone(), part);
        says.insert(designator, own);
    }

    let variants = variants(
        netlist, &texter, paths, found, &parts, &says, &project, warnings, work,
    )?;
    // Pins get the number that the file has. altium_monkey can read a letter in it otherwise.
    let mut numbers: HashMap<(&String, &String), &String> = HashMap::new();
    for (place, designator) in &found.part_of() {
        let sheet = tree.uses[place.0].sheet;
        for (p, pin) in texter.symbol(*place).pins.iter().enumerate() {
            let key = (
                designator.to_string(),
                ids.pin(sheet, place.1, p).to_string(),
            );
            if let Some(((part, _), listed)) = netlist.details.pins.get_key_value(&key) {
                numbers.extend(listed.iter().map(|(got, _)| ((part, got), &pin.number)));
            }
        }
    }
    let mut nets: Vec<Net> = netlist.circuit.nets().values().cloned().collect();
    for net in &mut nets {
        let own = |pin: &Pin| match numbers.get(&(&pin.part, &pin.number)) {
            Some(number) => Pin::new(&pin.part, *number),
            None => pin.clone(),
        };
        net.pins = net.pins.iter().map(own).collect();
    }
    let circuit = Circuit::new(parts.into_values().collect(), nets)?;
    Ok(circuit.with_variants(variants)?)
}

fn add_pins<'a>(part: &mut Part, symbols: impl Iterator<Item = &'a Symbol>) {
    let mut pins: BTreeMap<&str, [BTreeSet<&str>; 3]> = BTreeMap::new();
    for pin in symbols.flat_map(|s| &s.pins) {
        if pin.written != pin.number {
            part.fields.insert(
                Made::PinWritten.of(&pin.number),
                format!("\"{}\"", pin.written),
            );
        }
        let own = pins.entry(&pin.number).or_default();
        own[0].insert(&pin.name);
        own[1].insert(pin.electrical);
        own[2].insert(if pin.hidden { "yes" } else { "no" });
    }
    let join = |s: &BTreeSet<&str>| s.iter().copied().collect::<Vec<_>>().join(" / ");
    for (number, [names, types, hidden]) in &pins {
        part.pins.insert(number.to_string(), join(names));
        part.fields.insert(Made::PinType.of(number), join(types));
        if hidden.contains("yes") {
            part.fields.insert(Made::PinHidden.of(number), join(hidden));
        }
    }
}

/// For a number that several pins of a part have, what each of them is on. The circuit has
/// that number on all of their nets, which does not tell them apart: two could change
/// places, or one could come off its net while another stays.
fn pin_copies<'a>(
    netlist: &AltiumNetlist,
    texter: &Texter<'_>,
    found: &Found,
    units: impl Iterator<Item = &'a Placed>,
) -> Fields {
    let mut copies: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for at in units {
        for (p, pin) in texter.symbol(*at).pins.iter().enumerate() {
            let net = found.net_of.get(&(at.0, at.1, p));
            let on = match net.map(|n| &netlist.details.nets[*n]) {
                None => "nothing",
                Some(net) if net.made_up && net.pins == 1 => "nothing",
                // These names change by themselves.
                Some(net) if net.made_up => "an unnamed net",
                Some(net) => &net.name,
            };
            let own = copies.entry(pin.number.clone()).or_default();
            own.push(format!("{} on {on}", pin.name));
        }
    }
    copies.retain(|_, own| own.len() > 1);
    let field = |(number, mut own): (String, Vec<String>)| {
        own.sort();
        (
            Made::PinDrawn.of(format!("{number} is drawn {}", own.len())),
            own.join(", "),
        )
    };
    copies.into_iter().map(field).collect()
}

fn part_warnings(
    designator: &str,
    part: &Part,
    open: &BTreeSet<String>,
    disagree: &BTreeSet<String>,
    warnings: &mut Vec<Warning>,
) {
    if !open.is_empty() {
        let text = format!(
            "{designator} has text that Altium makes from other text, in {}; it is compared as \
             written, with what it uses",
            list(open)
        );
        warnings.push(Warning::new(WarningKind::TextVariables, designator, text));
    }
    if !disagree.is_empty() {
        let text = format!(
            "the units of {designator} do not agree on: {}; etchy compares each",
            list(disagree)
        );
        warnings.push(Warning::new(WarningKind::UnitsDisagree, designator, text));
    }
    if part
        .fields
        .keys()
        .any(|f| f.contains(" (copy ") && !is_unit_field(f))
    {
        let text = format!("{designator} has several parameters of one name; each is compared");
        warnings.push(Warning::new(WarningKind::RepeatedField, designator, text));
    }
}

/// Where units differ, each gets a field of its own for every name that any of them has.
fn count_units(said: &BTreeMap<u64, Said>, work: &Work<'_>) -> Result<(), ConvertError> {
    if said.len() > 1 {
        let fields = said.values().flat_map(|s| &s.fields);
        let size: usize = fields.map(|(n, t)| n.len() + t.len() + 20).sum();
        work.text(&[size, said.len()])?;
    }
    Ok(())
}

/// Compares the texts of a part as etchy and altium_monkey read them. If they differ, one
/// of them reads the file wrong.
fn same_texts(symbol: &Symbol, part: &Part, tools: &Part) -> Result<(), String> {
    // altium_monkey leaves out blanks at the ends. etchy compares them, but that is no
    // reason to think that it reads something else.
    let given = tools.fields.iter();
    let given: HashMap<&str, &str> = given.map(|(n, t)| (n.trim(), t.as_str())).collect();
    let got = |field: &str| given.get(field.trim()).copied().unwrap_or_default();
    let mut times: HashMap<String, usize> = HashMap::new();
    for (name, _) in &symbol.parameters {
        *times.entry(plain_name(name)).or_default() += 1;
    }
    let plain = symbol.parameters.iter().filter(|(name, text)| {
        let once = times.get(&plain_name(name)) == Some(&1);
        let in_copy = !could_be_a_file(name) && !could_be_a_file(text);
        let named = !name.trim().is_empty() && name.trim() != "Comment";
        in_copy && named && once && !is_formula(text.trim()) && text.is_ascii() && name.is_ascii()
    });
    let plain = plain.map(|(name, text)| (parameter_field(name.trim()), text));
    let own = [FIELD_FOOTPRINT, FIELD_SYMBOL];
    let own = own.map(|name| (name.to_string(), &symbol.fields[name]));
    let own = own
        .into_iter()
        .filter(|(_, text)| text.is_ascii() && !could_be_a_file(text));
    for (field, text) in plain.chain(own) {
        if got(&field).trim() != text.trim() {
            return Err(format!(
                "reads {field} of {} as \"{}\", and etchy as \"{text}\"",
                part.designator,
                got(&field)
            ));
        }
    }
    Ok(())
}

/// Compares an entry of a variant that could be for several parts as text, on each of them.
fn for_several(
    variant: &str,
    name: &str,
    parts: &[&String],
    text: &str,
    fields: &mut Variant,
    work: &Work<'_>,
) -> Result<Warning, ConvertError> {
    work.text(&[parts.len(), text.len() + name.len() + 20])?;
    for part in parts {
        let own = fields.entry(part.to_string()).or_default();
        let entry = own.entry(Made::EntryFor.of(name)).or_default();
        *entry += if entry.is_empty() { "" } else { " / " };
        *entry += text;
    }
    let text = format!(
        "variant {variant} has an entry for {name}, which is the number of several parts on the \
         board: {}; it is compared as text",
        list(parts.iter().copied())
    );
    work.text(&[text.len()])?;
    Ok(Warning::new(WarningKind::NotCompared, name, text))
}

/// What each variant changes, from the project file.
#[allow(clippy::too_many_arguments)]
fn variants(
    netlist: &AltiumNetlist,
    texter: &Texter<'_>,
    paths: &Paths,
    found: &Found,
    parts: &BTreeMap<String, Part>,
    says: &BTreeMap<&String, BTreeMap<u64, Says>>,
    project: &Texts,
    warnings: &mut Vec<Warning>,
    work: &Work<'_>,
) -> Result<BTreeMap<String, Variant>, ConvertError> {
    let listed = &netlist.details.not_fitted;
    let known = &texter.tree.project.variants;
    if listed.len() != known.len() || !known.iter().all(|v| listed.contains_key(v)) {
        return bad(format!(
            "altium_monkey found the variants {}, and the project has {}",
            list(listed.keys()),
            list(known)
        ));
    }
    let part_of = found.part_of();
    let mut by_logical: HashMap<&str, BTreeSet<&String>> = HashMap::new();
    for (at, designator) in &part_of {
        let own = by_logical.entry(&texter.symbol(*at).designator);
        own.or_default().insert(designator);
    }
    // The number on the board, or that on the sheet, which parts in channels share.
    let by_name = |name: &str| -> Result<Vec<&String>, ConvertError> {
        if let Some((designator, _)) = parts.get_key_value(name) {
            return Ok(vec![designator]);
        }
        let same = by_logical.get(name);
        work.steps(&[same.map_or(0, BTreeSet::len) + 1])?;
        Ok(same.into_iter().flatten().copied().collect())
    };
    let project_size: usize = project.iter().map(|(n, t)| n.len() + t.len() + 50).sum();
    let mut out = BTreeMap::new();
    let sections = &texter.tree.project.sections;
    for section in sections.iter().filter(|s| s.is_numbered("ProjectVariant")) {
        let variant = section.get("Description").unwrap_or_default();
        let mut changes: BTreeMap<&String, Vec<(String, String)>> = BTreeMap::new();
        let mut fields: Variant = Variant::new();
        let mut not_fitted = BTreeSet::new();
        for (_, text) in numbered(section, "Variation") {
            let row = row(text);
            let get = |key: &str| row.get(key).map_or("", String::as_str);
            let name = get("Designator");
            if get("Kind") == "1" {
                not_fitted.insert(name.to_string());
            }
            let by_id = paths.find(get("UniqueId")).and_then(|k| k.symbol);
            let by_id = by_id.and_then(|at| part_of.get(&at).copied());
            let named = by_name(name)?;
            let part = match (by_id, &named[..]) {
                (Some(part), _) => part,
                (None, [part]) => *part,
                (None, []) => {
                    warnings.push(unknown_in_variant(variant, name));
                    continue;
                }
                (None, _) => {
                    warnings.push(for_several(variant, name, &named, text, &mut fields, work)?);
                    continue;
                }
            };
            if !named.contains(&part) {
                let text = format!(
                    "variant {variant} has an entry for {name} with the id of {part}; etchy \
                     takes {part}"
                );
                warnings.push(Warning::new(WarningKind::NotCompared, name, text));
            }
            fields
                .entry(part.clone())
                .or_default()
                .extend(variation_fields(&row));
        }
        if listed.get(variant) != Some(&not_fitted) {
            return bad(format!(
                "altium_monkey does not read which parts the variant {variant} leaves out as the \
                 project file has them"
            ));
        }
        let designators: HashMap<&str, &str> = numbered(section, "ParamDesignator").collect();
        for (number, text) in numbered(section, "ParamVariation") {
            let name = designators.get(number).copied().unwrap_or_default();
            let part = match by_name(name)?[..] {
                [part] => part,
                [] => {
                    warnings.push(unknown_in_variant(variant, name));
                    continue;
                }
                ref named => {
                    warnings.push(for_several(variant, name, named, text, &mut fields, work)?);
                    continue;
                }
            };
            let row = row(text);
            let get = |key: &str| row.get(key).cloned().unwrap_or_default();
            let change = (get("ParameterName"), get("VariantValue"));
            changes.entry(part).or_default().push(change);
        }
        // Parameters that the whole project has in this variant.
        work.steps(&[project_size, 2])?;
        let mut in_project = project.to_vec();
        for (_, text) in numbered(section, "Parameter") {
            let row = row(text);
            let first = |keys: [&str; 2]| keys.iter().find_map(|k| row.get(*k)).cloned();
            let Some(name) = first(["Name", "ParameterName"]) else {
                continue;
            };
            let value = first(["Value", "VariantValue"]).unwrap_or_default();
            work.steps(&[in_project.len()])?;
            in_project.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
            in_project.push((name, value));
        }
        if in_project != project {
            work.steps(&[part_of.len(), 20])?;
            for (designator, units) in &found.parts {
                let mut symbols = units.values().map(|at| texter.symbol(*at));
                if symbols.any(|s| s.parameters.iter().any(|(_, text)| is_formula(text))) {
                    changes.entry(designator).or_default();
                }
            }
        }
        for (designator, changes) in changes {
            let (base, units) = (&says[designator], &found.parts[designator]);
            count_variant(base, &changes, work)?;
            let mut in_variant = BTreeMap::new();
            for (unit, at) in units {
                let said = texter.in_variant(*at, &base[unit], &changes, &in_project)?;
                in_variant.insert(*unit, said);
            }
            let said: BTreeMap<u64, Said> =
                base.iter().map(|(n, s)| (*n, s.said.clone())).collect();
            count_units(&in_variant, work)?;
            let part = &parts[designator];
            // The plain field has the answer of the first unit, as in the base design.
            let first = in_variant.values().next().map(|s| &s.fields);
            let given: Fields = first
                .into_iter()
                .flatten()
                .filter(|(name, text)| part.fields.get(*name) != Some(text))
                .map(|(name, text)| (name.clone(), text.clone()))
                .collect();
            let (done, _) = complete_variant(part, &said, &in_variant, given);
            fields.entry(designator.clone()).or_default().extend(done);
        }
        out.insert(variant.to_string(), fields);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many entries for the same many parts: each list is short in the file.
    #[test]
    fn entries_times_parts_are_limited() {
        let parts: BTreeMap<String, BTreeMap<u64, Placed>> = (0..2000)
            .map(|n| (format!("R{n}"), [(1, (n, 0))].into()))
            .collect();
        let names: Vec<&String> = parts.keys().collect();
        let found = Found {
            parts: parts.clone(),
            net_of: HashMap::new(),
        };
        let alike: Alike = (0..2000).map(|n| (n, 0)).collect();
        let entries: Vec<Entry> = (0..2000)
            .map(|n| Entry {
                text: format!("PhysicalDesignator=X{n}, {}", "x".repeat(100)),
                physical: format!("X{n}"),
                symbols: alike.clone(),
                certain: false,
            })
            .collect();
        let cancel = Cancel::default();
        let run = |work: &Work<'_>| unused_entries(&entries, &found, &mut Vec::new(), work);
        for (steps, text) in [(10_000_000, u64::MAX), (u64::MAX, 10_000_000)] {
            let e = run(&Work::with(&cancel, steps, text)).unwrap_err();
            assert!(e.to_string().contains("too much"), "{e}");
        }
        // The normal limits also stop it, long before the memory does.
        assert!(run(&Work::new(&cancel)).is_err());

        let work = Work::new(&cancel);
        let mut fields = Variant::new();
        let long = "x".repeat(1000);
        let mut each = (0..2000).map(|_| for_several("V", "R1", &names, &long, &mut fields, &work));
        assert!(each.any(|got| got.is_err()));
        let size: usize = fields
            .values()
            .flat_map(|f| f.values())
            .map(String::len)
            .sum();
        assert!(size < 210_000_000, "{size}");
        cancel.cancel();
        assert!(matches!(
            run(&Work::new(&cancel)),
            Err(ConvertError::Cancelled)
        ));
    }

    /// A part can be small in its parameters and large in everything else, and there can be
    /// a thousand variants.
    #[test]
    fn all_that_a_part_has_counts_for_each_variant() {
        let long = "x".repeat(100_000);
        let plain = Symbol::default();
        let mut said = Said::default();
        let small = size_of(&plain, &said);
        said.fields.insert("a".into(), long.clone());
        let mut each = vec![size_of(&plain, &said)];
        let said = Said::default();
        for change in [
            |s: &mut Symbol, long: &str| drop(s.fields.insert(KIND, long.into())),
            |s: &mut Symbol, long: &str| drop(s.pads.insert("1".into(), long.into())),
            |s: &mut Symbol, long: &str| s.parameters.push(("MPN".into(), long.into())),
        ] {
            let mut symbol = Symbol::default();
            change(&mut symbol, &long);
            each.push(size_of(&symbol, &said));
        }
        assert!(
            small < 100 && each.iter().all(|size| *size > 100_000),
            "{each:?}"
        );

        let says = |size| Says {
            said: Said::default(),
            same_as_value: None,
            size,
        };
        let cancel = Cancel::default();
        let variants = |units: u64, changed: usize| {
            let changes = [("MPN".to_string(), "x".repeat(changed))];
            let base: BTreeMap<u64, Says> = (1..=units).map(|n| (n, says(100_000))).collect();
            let work = Work::with(&cancel, 100_000_000, 0);
            (0..1000)
                .take_while(|_| count_variant(&base, &changes, &work).is_ok())
                .count()
        };
        assert_eq!((variants(1, 0), variants(2, 0)), (249, 99));
        // The changed text is there once for each unit.
        assert_eq!((variants(1, 100_000), variants(2, 100_000)), (124, 49));
    }

    #[test]
    fn units_times_fields_are_limited() {
        let said: BTreeMap<u64, Said> = (0..2000)
            .map(|n| {
                let mut said = Said::default();
                let own = (0..50).map(|f| (format!("field {f} of {n}"), "x".into()));
                said.fields.extend(own);
                (n, said)
            })
            .collect();
        assert!(count_units(&said, &Work::new(&Cancel::default())).is_err());
    }

    /// The pads of one pin are not joined by it, also if they have numbers of their own.
    #[test]
    fn a_pin_with_several_pads_keeps_all_their_nets() {
        let to_pin = |pads: [&'static str; 3]| pads.map(|pad| (pad, ["1"].into())).into();
        let maps: PadMaps<'_> = HashMap::from([("U1", to_pin(["1", "7", "33"]))]);
        let nets = [("1", Some("GND")), ("7", Some("GND_B")), ("33", None)];
        let nets = nets.map(|(pad, net)| (Pin::new("U1", pad), [net.map(Into::into)].into()));
        let board = BoardNets {
            pins: nets.into(),
            ..BoardNets::default()
        };
        let cancel = Cancel::default();
        let got = pads_to_pins(board, &maps, &Work::new(&cancel)).unwrap();
        let all = [None, Some("GND".into()), Some("GND_B".into())];
        assert_eq!(got.pins, [(Pin::new("U1", "1"), all.into())].into());
    }

    /// One pad for many pins, each time with the names of its nets.
    #[test]
    fn pads_times_pins_are_limited() {
        let numbers: Vec<String> = (0..1000).map(|n| n.to_string()).collect();
        let pads = HashMap::from([("1", numbers.iter().map(String::as_str).collect())]);
        let maps: PadMaps<'_> = HashMap::from([("U1", pads)]);
        let board = |part: &str| BoardNets {
            pins: [(
                Pin::new(part, "1"),
                [Some("N".repeat(1000).as_str().into())].into(),
            )]
            .into(),
            ..BoardNets::default()
        };
        let cancel = Cancel::default();
        let work = Work::with(&cancel, 0, 1_000_000);
        // A part without such a list.
        assert!(pads_to_pins(board("U2"), &maps, &work).is_ok());
        assert!(pads_to_pins(board("U1"), &maps, &work).is_err());
    }
}
