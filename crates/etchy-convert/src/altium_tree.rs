//! An Altium project as etchy reads it: every sheet, and how often each is used.
//!
//! A sheet symbol stands for a whole sheet, and `Repeat(CH,1,8)` for eight of them. All
//! of it is counted before any of it is built or given to altium_monkey.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::altium_project::{open_project, read_sections, AltiumProject, Section};
use crate::altium_rule::check_joins;
use crate::altium_sheet::{read_sheet, Sheet, SubSheet, GRAPHICAL, KIND};
use crate::opening::{tidy, Opener};
use crate::work::Work;
use crate::ConvertError;

/// altium_monkey needs far more time and memory than KiCad does, so these are lower.
const MAX_USES: u64 = 5_000;
const MAX_SYMBOLS: u64 = 100_000;
/// The records of all sheets, once for each time a sheet is used.
const MAX_RECORDS: u64 = 60_000_000;
const MAX_LEVELS: usize = 60;
/// Altium's own ids are eight letters, or longer where it makes them from others.
const MAX_ID: usize = 200;

#[derive(Debug)]
pub(crate) struct Tree {
    pub project: AltiumProject,
    /// In the order of the project.
    pub sheets: Vec<Sheet>,
    /// For each sheet, the sheet that each of its sheet symbols stands for.
    pub links: Vec<Vec<usize>>,
    /// Every use of a sheet, with the one it is under before it.
    pub uses: Vec<Use>,
    /// The project's own numbers for parts in channels, if it has that file.
    pub annotation: Option<(PathBuf, Vec<Section>)>,
}

/// One use of a sheet.
#[derive(Debug)]
pub(crate) struct Use {
    pub sheet: usize,
    /// The use above this one, and which of its sheet symbols this is.
    pub above: Option<(usize, usize)>,
    /// The ids of the sheet symbols that lead here, each after a `\`.
    pub path: String,
    /// The same with etchy's ids.
    pub new_path: String,
}

#[derive(Clone, Copy, Debug, Default)]
struct Size {
    uses: u64,
    symbols: u64,
    records: u64,
}

impl Size {
    fn add(&mut self, other: Size, times: u64) {
        let more = |a: u64, b: u64| a.saturating_add(b.saturating_mul(times));
        self.uses = more(self.uses, other.uses);
        self.symbols = more(self.symbols, other.symbols);
        self.records = more(self.records, other.records);
    }
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what))
}

/// The channels of `Repeat(CH,1,8)`: 8. Any other name is one sheet.
fn channels(name: &str) -> Result<Option<u64>, ()> {
    let plain: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(inner) = plain
        .get(..7)
        .filter(|start| start.eq_ignore_ascii_case("repeat("))
        .map(|_| &plain[7..])
    else {
        return Ok(None);
    };
    let mut parts = inner.strip_suffix(')').ok_or(())?.rsplitn(3, ',');
    let mut number = || parts.next().and_then(|n| n.parse::<u32>().ok()).ok_or(());
    let (last, first) = (number()?, number()?);
    let count = last.checked_sub(first).ok_or(())?;
    // altium_monkey takes any other order for one sheet, with that name.
    Ok(Some(u64::from(count) + 1))
}

/// The ids that the copy has: eight letters each, and none that the design uses.
#[derive(Debug)]
pub(crate) struct NewIds {
    /// For each sheet, the first number of its symbols, of its pins and sheet symbols.
    symbols: Vec<usize>,
    pins: Vec<Vec<usize>>,
    subs: Vec<usize>,
    things: Vec<usize>,
    ids: Vec<String>,
}

impl NewIds {
    pub fn new(sheets: &[Sheet]) -> Self {
        let taken: BTreeSet<&str> = sheets
            .iter()
            .flat_map(|s| s.ids.iter().map(String::as_str))
            .collect();
        let mut next = 0;
        let mut out = Self {
            symbols: Vec::new(),
            pins: Vec::new(),
            subs: Vec::new(),
            things: Vec::new(),
            ids: Vec::new(),
        };
        let mut reserve = |count: usize| {
            let first = out.ids.len();
            while out.ids.len() < first + count {
                let id = letters(next);
                next += 1;
                if !taken.contains(id.as_str()) {
                    out.ids.push(id);
                }
            }
            first
        };
        for sheet in sheets {
            out.symbols.push(reserve(sheet.symbols.len()));
            let pins = sheet.symbols.iter().map(|s| reserve(s.pins.len()));
            out.pins.push(pins.collect());
            out.subs.push(reserve(sheet.subs.len()));
            out.things.push(reserve(sheet.things.len()));
        }
        out
    }

    pub fn symbol(&self, sheet: usize, symbol: usize) -> &str {
        &self.ids[self.symbols[sheet] + symbol]
    }

    pub fn pin(&self, sheet: usize, symbol: usize, pin: usize) -> &str {
        &self.ids[self.pins[sheet][symbol] + pin]
    }

    /// A port or sheet entry, by its number among the things of the sheet.
    pub fn thing(&self, sheet: usize, thing: usize) -> &str {
        &self.ids[self.things[sheet] + thing]
    }

    pub fn sub(&self, sheet: usize, sub: usize) -> &str {
        &self.ids[self.subs[sheet] + sub]
    }
}

fn letters(mut number: usize) -> String {
    let mut out = [b'A'; 8];
    for letter in out.iter_mut().rev() {
        *letter += (number % 26) as u8;
        number /= 26;
    }
    out.iter().map(|b| char::from(*b)).collect()
}

/// Reads a project and all its sheets. Nothing is run.
pub(crate) fn read_tree(path: &Path, work: &Work<'_>) -> Result<(Tree, NewIds), ConvertError> {
    let root = tidy(path)?;
    let mut opener = Opener::new(&root);
    let project = open_project(&root, &mut opener)?;
    let mut sheets = Vec::new();
    for file in &project.sheets {
        work.steps(&[1])?;
        let sheet = read_sheet(&opener.read(file)?).map_err(|why| {
            ConvertError::Design(format!("{} can't be read: {why}", file.display()))
        })?;
        let long = sheet.ids.iter().any(|id| id.len() > MAX_ID);
        if long {
            return bad(format!(
                "{} has an id of over {MAX_ID} bytes",
                file.display()
            ));
        }
        check_sheet(&sheet, file, work)?;
        sheets.push(sheet);
    }
    let annotation = root.with_extension("Annotation");
    let annotation = match opener.is_file(&annotation)? {
        true => {
            let sections = read_sections(&opener.read(&annotation)?).map_err(|why| {
                ConvertError::Design(format!("{} can't be read: {why}", annotation.display()))
            })?;
            Some((annotation, sections))
        }
        false => None,
    };

    let links = find_links(&project, &sheets, work)?;
    let ids = NewIds::new(&sheets);
    let mut tree = Tree {
        project,
        sheets,
        links,
        uses: Vec::new(),
        annotation,
    };
    tree.build(&ids, work)?;
    check_joins(&tree, work)?;
    Ok((tree, ids))
}

/// Digits that Python takes for a digit but not for a number. altium_monkey sorts names by
/// their numbers and fails there.
fn is_odd_digit(c: char) -> bool {
    matches!(c, '\u{b2}' | '\u{b3}' | '\u{b9}' | '\u{1369}'..='\u{1371}' | '\u{19da}'
        | '\u{2070}' | '\u{2074}'..='\u{2079}' | '\u{2080}'..='\u{2089}'
        | '\u{2460}'..='\u{2468}' | '\u{2474}'..='\u{247c}' | '\u{2488}'..='\u{2490}'
        | '\u{24ea}' | '\u{24f5}'..='\u{24fd}' | '\u{24ff}' | '\u{2776}'..='\u{277e}'
        | '\u{2780}'..='\u{2788}' | '\u{278a}'..='\u{2792}' | '\u{10a40}'..='\u{10a43}'
        | '\u{10e60}'..='\u{10e68}' | '\u{11052}'..='\u{1105a}' | '\u{1f100}'..='\u{1f10a}')
}

/// Says by name what altium_monkey would fail at without saying where.
fn check_sheet(sheet: &Sheet, file: &Path, work: &Work<'_>) -> Result<(), ConvertError> {
    let shown = file.display();
    let odd = |name: &str| name.chars().any(is_odd_digit);
    let numbers = sheet
        .symbols
        .iter()
        .flat_map(|s| &s.pins)
        .map(|p| &p.number);
    let parts = sheet.symbols.iter().map(|s| &s.designator);
    let subs = sheet
        .subs
        .iter()
        .flat_map(|s| s.entries.iter().chain([&s.name]));
    let names = sheet.labels.iter().chain(parts).chain(numbers).chain(subs);
    if let Some(name) = names.into_iter().find(|name| odd(name)) {
        return bad(format!(
            "the name {name} on {shown} has a raised or special digit, which altium_monkey can't \
             read in a net name. Write it with plain digits"
        ));
    }
    for symbol in &sheet.symbols {
        work.steps(&[symbol.pins.len() + 1, sheet.masks.len() + 1])?;
        let points = symbol.pins.iter().map(|p| p.end).chain([symbol.location]);
        let hidden = points.filter(|at| sheet.is_masked(*at)).count();
        if hidden > 0 && hidden <= symbol.pins.len() && symbol.fields[KIND] != GRAPHICAL {
            return bad(format!(
                "a compile mask on {shown} covers only some of the part {}, and it is not \
                 certain which of its pins count. Put the mask over all of it, or off it",
                symbol.designator
            ));
        }
    }
    Ok(())
}

/// Finds the sheet that each sheet symbol stands for: the one at its place, or the only
/// one of that name.
fn find_links(
    project: &AltiumProject,
    sheets: &[Sheet],
    work: &Work<'_>,
) -> Result<Vec<Vec<usize>>, ConvertError> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    let last = |path: &Path| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().to_lowercase()
    };
    for (n, file) in project.sheets.iter().enumerate() {
        by_name.entry(last(file)).or_default().push(n);
    }
    let find = |from: &Path, sub: &SubSheet| {
        let (shown, name) = (from.display(), &sub.name);
        if sub.file.is_empty() {
            return bad(format!("the sheet symbol {name} on {shown} has no file"));
        }
        let mut file = sub.file.replace('\\', "/");
        if !file.to_lowercase().ends_with(".schdoc") {
            file += ".SchDoc";
        }
        let named = by_name.get(&last(Path::new(&file)));
        match named.map_or(&[][..], Vec::as_slice) {
            [] => bad(format!(
                "the sheet symbol {name} on {shown} stands for {}, which the project does not list",
                sub.file
            )),
            [one] => Ok(*one),
            several => {
                // Paths are longer to compare than numbers.
                work.steps(&[several.len(), 100])?;
                // Only as text: the project's own sheets are the only files there are.
                let places =
                    [from, project.root.as_path()].map(|p| tidy(&p.with_file_name("").join(&file)));
                let at = |n: &&usize| {
                    let path = &project.sheets[**n];
                    places.iter().flatten().any(|place| place == path)
                };
                let at: Vec<&usize> = several.iter().filter(at).collect();
                match at[..] {
                    [one] => Ok(*one),
                    _ => bad(format!(
                        "the sheet symbol {name} on {shown} stands for {}, and the project has \
                         several sheets of that name",
                        sub.file
                    )),
                }
            }
        }
    };
    let mut links = Vec::new();
    for (sheet, file) in sheets.iter().zip(&project.sheets) {
        for sub in &sheet.subs {
            let repeats = |e: &&String| {
                let plain: String = e.chars().filter(|c| !c.is_whitespace()).collect();
                plain.to_lowercase().starts_with("repeat(")
            };
            // altium_monkey 2026.11.26 leaves these unconnected and says nothing.
            if let Some(entry) = sub.entries.iter().find(repeats) {
                return bad(format!(
                    "the sheet symbol {} on {} has the entry {entry}, which gives each channel \
                     its own net of a bus; altium_monkey does not connect those, so changes to \
                     them could be missed. etchy can't compare this design",
                    sub.name,
                    file.display()
                ));
            }
        }
        let own = sheet.subs.iter().map(|sub| find(file, sub));
        links.push(own.collect::<Result<Vec<_>, _>>()?);
    }
    Ok(links)
}

impl Tree {
    pub fn file(&self, sheet: usize) -> &Path {
        &self.project.sheets[sheet]
    }

    /// The top sheets: those that no sheet symbol stands for.
    fn tops(&self) -> Vec<usize> {
        let below: BTreeSet<usize> = self.links.iter().flatten().copied().collect();
        (0..self.sheets.len())
            .filter(|n| !below.contains(n))
            .collect()
    }

    pub fn channels(&self, sheet: usize, sub: usize) -> Result<Option<u64>, ConvertError> {
        let name = &self.sheets[sheet].subs[sub].name;
        channels(name).or_else(|()| {
            bad(format!(
                "the sheet symbol {name} on {} is not a Repeat(name, first, last) that etchy \
                 can read",
                self.file(sheet).display()
            ))
        })
    }

    /// How much a sheet comes to with everything below it.
    fn measure(
        &self,
        sheet: usize,
        level: usize,
        done: &mut BTreeMap<usize, Option<Size>>,
    ) -> Result<Size, ConvertError> {
        match done.get(&sheet) {
            Some(Some(size)) => return Ok(*size),
            // It is above itself.
            Some(None) => {
                return bad(format!(
                    "the sheet {} is below itself",
                    self.file(sheet).display()
                ))
            }
            None => {}
        }
        if level > MAX_LEVELS {
            return bad(format!("the sheets are over {MAX_LEVELS} levels deep"));
        }
        done.insert(sheet, None);
        let own = &self.sheets[sheet];
        let mut size = Size {
            uses: 1,
            symbols: own.symbols.len() as u64,
            records: own.size,
        };
        for (sub, child) in self.links[sheet].iter().enumerate() {
            let below = self.measure(*child, level + 1, done)?;
            size.add(below, self.channels(sheet, sub)?.unwrap_or(1));
        }
        done.insert(sheet, Some(size));
        Ok(size)
    }

    fn build(&mut self, ids: &NewIds, work: &Work<'_>) -> Result<(), ConvertError> {
        let shown = self.project.root.display().to_string();
        let mut done = BTreeMap::new();
        // Also those that are only below each other, so that a circle is found.
        for sheet in 0..self.sheets.len() {
            self.measure(sheet, 1, &mut done)?;
        }
        let tops = self.tops();
        let mut total = Size::default();
        for size in tops.iter().filter_map(|t| done[t]) {
            total.add(size, 1);
        }
        for (count, most, what) in [
            (total.uses, MAX_USES, "sheets"),
            (total.symbols, MAX_SYMBOLS, "parts"),
            (total.records, MAX_RECORDS, "bytes of records"),
        ] {
            if count > most {
                return bad(format!(
                    "{shown} comes to over {most} {what}, with every sheet counted each time \
                     it is used"
                ));
            }
        }

        let mut queue: Vec<Use> = tops
            .into_iter()
            .rev()
            .map(|sheet| Use {
                sheet,
                above: None,
                path: String::new(),
                new_path: String::new(),
            })
            .collect();
        while let Some(at) = queue.pop() {
            let number = self.uses.len();
            let sheet = at.sheet;
            for (sub, child) in self.links[sheet].iter().enumerate().rev() {
                let channels = self.channels(sheet, sub)?;
                for channel in (1..=channels.unwrap_or(1)).rev() {
                    // Altium writes the number of a channel before the id.
                    let channel = channels.map(|_| channel.to_string()).unwrap_or_default();
                    let id = &self.sheets[sheet].subs[sub].id;
                    work.text(&[2 * at.path.len() + id.len() + 30])?;
                    queue.push(Use {
                        sheet: *child,
                        above: Some((number, sub)),
                        path: format!("{}\\{channel}{id}", at.path),
                        new_path: format!("{}\\{channel}{}", at.new_path, ids.sub(sheet, sub)),
                    });
                }
            }
            self.uses.push(at);
        }
        Ok(())
    }

    /// The boards that the project lists and that are there.
    fn boards(&self) -> Vec<PathBuf> {
        let opener = Opener::new(&self.project.root);
        let boards = self.project.boards.iter();
        let boards = boards.filter(|board| opener.is_file(board).unwrap_or(false));
        boards.cloned().collect()
    }

    /// Every file that was read, the project first.
    pub fn files(&self) -> Vec<PathBuf> {
        let annotation = self.annotation.as_ref().map(|(file, _)| file.clone());
        [self.project.root.clone()]
            .into_iter()
            .chain(self.project.sheets.iter().cloned())
            .chain(annotation)
            .chain(self.boards())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Drawing;
    use crate::Cancel;
    use std::fs;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn sheet(&self, name: &str, subs: &[(&str, &str)]) {
            let mut d = Drawing::new();
            for (n, (sub, file)) in subs.iter().enumerate() {
                d.sub(sub, &format!("SUB{n}"), file);
            }
            d.part("R1", "PART", "1k", (0, 0));
            let path = self.0.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, d.bytes()).unwrap();
        }

        fn read(&self, sheets: &[&str]) -> Result<Tree, ConvertError> {
            let mut text = "[Design]\n".to_string();
            for (n, sheet) in (1..).zip(sheets) {
                text += &format!("[Document{n}]\nDocumentPath={sheet}\n");
            }
            let path = self.0.path().join("p.PrjPcb");
            fs::write(&path, text).unwrap();
            read_tree(&path, &Work::new(&Cancel::default())).map(|(tree, _)| tree)
        }

        fn error(&self, sheets: &[&str]) -> String {
            self.read(sheets).unwrap_err().to_string()
        }
    }

    #[test]
    fn channels_are_counted() {
        for (name, count) in [
            ("U_IO", Ok(None)),
            ("Repeater", Ok(None)),
            ("", Ok(None)),
            ("Repeat(CH,1,8)", Ok(Some(8))),
            (" REPEAT( CH , 2 , 3 ) ", Ok(Some(2))),
            ("Repeat(CH,3,1)", Err(())),
            ("Repeat(CH)", Err(())),
            ("Repeat(CH,1,2", Err(())),
            ("Repeat(CH,1,4294967295)", Ok(Some(4_294_967_295))),
            ("Repeat(CH,1,99999999999999999999)", Err(())),
            ("Repeät(x", Ok(None)),
        ] {
            assert_eq!(channels(name), count, "{name}");
        }
    }

    #[test]
    fn every_use_of_a_sheet_is_found() {
        let t = Folder::new();
        t.sheet(
            "top.SchDoc",
            &[("Repeat(CH,1,2)", "mid.SchDoc"), ("U_L", "leaf")],
        );
        t.sheet("sub/mid.SchDoc", &[("U_L", "LEAF.SCHDOC")]);
        t.sheet("leaf.SchDoc", &[]);
        let tree = t
            .read(&["leaf.SchDoc", r"sub\mid.SchDoc", "top.SchDoc"])
            .unwrap();
        let uses: Vec<_> = tree
            .uses
            .iter()
            .map(|u| (u.sheet, u.path.as_str(), u.above))
            .collect();
        let expected = [
            (2, "", None),
            (1, r"\1SUB0", Some((0, 0))),
            (0, r"\1SUB0\SUB0", Some((1, 0))),
            (1, r"\2SUB0", Some((0, 0))),
            (0, r"\2SUB0\SUB0", Some((3, 0))),
            (0, r"\SUB1", Some((0, 1))),
        ];
        assert_eq!(uses, expected);
        let new: BTreeSet<&str> = tree.uses.iter().map(|u| u.new_path.as_str()).collect();
        assert_eq!(new.len(), uses.len());
        assert!(!new.iter().any(|path| path.contains("SUB")));
    }

    #[test]
    fn a_sheet_symbol_has_to_lead_to_a_sheet_of_the_project() {
        let t = Folder::new();
        t.sheet("top.SchDoc", &[("U_X", "gone.SchDoc")]);
        let e = t.error(&["top.SchDoc"]);
        assert!(e.contains("U_X") && e.contains("gone.SchDoc"), "{e}");
        t.sheet("top.SchDoc", &[("U_X", "")]);
        assert!(t.error(&["top.SchDoc"]).contains("has no file"));
        // Two of one name are told apart by their folder, if the symbol says it.
        t.sheet("a/x.SchDoc", &[]);
        t.sheet("b/x.SchDoc", &[]);
        let all = ["top.SchDoc", r"a\x.SchDoc", r"b\x.SchDoc"];
        t.sheet("top.SchDoc", &[("U_X", r"b\x.SchDoc")]);
        assert_eq!(t.read(&all).unwrap().links[0], [2]);
        t.sheet("top.SchDoc", &[("U_X", "x.SchDoc")]);
        assert!(t.error(&all).contains("several sheets"));
    }

    #[test]
    fn a_circle_is_an_error() {
        let t = Folder::new();
        t.sheet("a.SchDoc", &[("U_B", "b.SchDoc")]);
        t.sheet("b.SchDoc", &[("U_A", "a.SchDoc")]);
        t.sheet("top.SchDoc", &[]);
        assert!(t
            .error(&["top.SchDoc", "a.SchDoc", "b.SchDoc"])
            .contains("below itself"));
    }

    #[test]
    fn a_few_small_sheets_can_not_stand_for_millions() {
        let t = Folder::new();
        t.sheet("leaf.SchDoc", &[]);
        t.sheet("top.SchDoc", &[("Repeat(CH,1,4294967295)", "leaf.SchDoc")]);
        let e = t.error(&["top.SchDoc", "leaf.SchDoc"]);
        assert!(e.contains("over 5000 sheets"), "{e}");
        // Each sheet uses the next one twice.
        let names: Vec<String> = (0..50).map(|n| format!("s{n}.SchDoc")).collect();
        for pair in names.windows(2) {
            t.sheet(&pair[0], &[("U_A", &pair[1]), ("U_B", &pair[1])]);
        }
        t.sheet(&names[49], &[]);
        let all: Vec<&str> = names.iter().map(String::as_str).collect();
        assert!(t.error(&all).contains("over 5000 sheets"));
    }

    #[test]
    fn a_channel_entry_on_a_bus_is_refused() {
        let t = Folder::new();
        t.sheet("leaf.SchDoc", &[]);
        let mut d = Drawing::new();
        let at = d.sub("Repeat(CH,1,2)", "SUB", "leaf.SchDoc");
        d.add(format!("RECORD=16|OwnerIndex={at}|Name=Repeat(IN)"));
        fs::write(t.0.path().join("top.SchDoc"), d.bytes()).unwrap();
        let e = t.error(&["top.SchDoc", "leaf.SchDoc"]);
        assert!(
            e.contains("Repeat(IN)") && e.contains("could be missed"),
            "{e}"
        );
    }

    #[test]
    fn new_ids_are_not_in_the_design() {
        let mut d = Drawing::new();
        d.part("R1", "AAAAAAAA", "1k", (0, 0));
        d.part("R2", "AAAAAAAC", "1k", (0, 0));
        let sheets = [
            read_sheet(&d.bytes()).unwrap(),
            read_sheet(&d.bytes()).unwrap(),
        ];
        let ids = NewIds::new(&sheets);
        let mut all: Vec<&str> = ids.ids.iter().map(String::as_str).collect();
        assert_eq!(all.len(), 2 * (2 + 4));
        assert_eq!(ids.symbol(0, 0), "AAAAAAAB");
        assert!(!all.contains(&"AAAAAAAA") && !all.contains(&"AAAAAAAC"));
        all.dedup();
        assert_eq!(all.len(), 12);
        assert_ne!(ids.pin(0, 0, 0), ids.pin(1, 0, 0));
        assert_eq!(letters(26 * 26 + 1), "AAAAABAB");
    }
}
