//! Following a schematic's sheets in the files themselves.
//!
//! KiCad reports success when a sheet's file is missing or when two parts have
//! the same designator, and leaves parts out. So etchy reads which sheets and
//! parts there should be, and compares KiCad's answer with that.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use etchy_kicad::{parse_tree, Limits, Node};

use crate::kicad_places::Use;
use crate::opening::{tidy, Opener};
use crate::variables::{calculates, uses_file_name};
use crate::ConvertError;

const MAX_LEVELS: usize = 64;
const MAX_SHEETS: u64 = 20_000;
/// The same as for a netlist.
const MAX_SYMBOLS: u64 = 200_000;
/// The text of all symbols, once for each time their sheet is used.
const MAX_TEXT: u64 = 200_000_000;
/// KiCad's own are a few characters.
const MAX_DESIGNATOR: usize = 1000;
/// The format of KiCad 6. In older ones KiCad takes a sheet's file from the place of
/// a property and not from its name.
const OLDEST_FORMAT: u64 = 20211123;

/// Every sheet of a schematic and the parts on it, read from the files.
#[derive(Debug)]
pub struct SheetTree {
    /// Each file once, the root first.
    pub files: Vec<PathBuf>,
    /// The file of each sheet, by sheet path: `/`, then `/<id>/`, as in KiCad's
    /// netlist. A project with several top-level sheets has `/` for all of them.
    pub paths: BTreeMap<String, PathBuf>,
    /// The parts on each sheet path, leaving out power symbols.
    pub designators: BTreeMap<String, BTreeSet<String>>,
    /// The ids of the symbols that make up each part, by sheet path.
    pub symbols: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    /// The newest file format in the set.
    pub format_version: u64,
    /// The newest KiCad version that saved one of the files, with that file.
    /// Before KiCad 8 files do not say.
    pub saved_by: Option<(String, PathBuf)>,
    /// Every design variant named in the sheets or the project, including those
    /// that change nothing.
    pub variants: BTreeSet<String>,
    /// Every symbol of every part, by designator and unit number. KiCad's netlist
    /// gives one answer for a part, whatever its other units say.
    pub units: BTreeMap<String, BTreeMap<u64, Unit>>,
    /// Parts whose number starts with `#` though they are not power symbols, with
    /// the sheet they are on. KiCad leaves them out of its netlist.
    pub hidden_parts: BTreeMap<String, String>,
    /// The name on every label and power symbol, as the files write it.
    pub labels: BTreeSet<String>,
    /// The project's text variables.
    pub variables: BTreeMap<String, String>,
    /// What was read, byte for byte. KiCad gets copies of this and nothing else.
    pub(crate) contents: BTreeMap<PathBuf, Vec<u8>>,
    /// For each file, what is written of the sheets on it and which files they are.
    pub(crate) links: BTreeMap<PathBuf, Vec<(Arc<Written>, PathBuf)>>,
    /// The project file, if there is one.
    pub(crate) project: Option<serde_json::Value>,
    /// The project file as text, with the characters that JSON can write as numbers.
    pub(crate) project_text: String,
    /// Whether text that can get into the netlist has a calculation, `@{...}`.
    pub(crate) calculates: bool,
    /// Whether such text uses the name of a file, as with `${FILENAME}`.
    pub(crate) uses_file_names: bool,
    /// Every use of every sheet, for finding places on it.
    pub(crate) uses: Vec<Use>,
}

/// The properties of a sheet symbol as they are in a file.
#[derive(Debug, Default)]
pub(crate) struct Written {
    /// Where each of them is.
    pub places: Vec<Range<usize>>,
    /// The id of the sheet symbol.
    pub uuid: String,
    /// Where the place and the look of the drawn name are.
    pub name_look: Vec<Range<usize>>,
    /// The name of the sheet, which nets and text use.
    pub name: String,
    /// The others, which text on the sheet can use. Neither is a file.
    pub others: Vec<(String, String)>,
}

/// What text on a sheet can refer to: the sheet's own texts, then those of the
/// sheets above. Each sheet holds a link to the one above and copies nothing.
#[derive(Debug, Default)]
pub struct Scope {
    /// The sheet's name and path.
    own: [(&'static str, String); 2],
    /// Its other fields.
    fields: Arc<BTreeMap<String, String>>,
    /// The title block of its file.
    title_block: Arc<BTreeMap<String, String>>,
    above: Option<Arc<Scope>>,
}

impl Scope {
    fn texts(&self) -> impl Iterator<Item = (&str, &str)> {
        let shared = self.title_block.iter().chain(self.fields.iter());
        let shared = shared.map(|(name, text)| (name.as_str(), text.as_str()));
        shared.chain(self.own.iter().map(|(name, text)| (*name, text.as_str())))
    }

    fn up(&self) -> impl Iterator<Item = &Scope> {
        std::iter::successors(Some(self), |scope| scope.above.as_deref())
    }

    /// The texts of one name, in any case, on the nearest sheet that has it.
    pub(crate) fn find<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
        let has = |scope: &&Scope| scope.texts().any(|(n, _)| n.eq_ignore_ascii_case(name));
        let nearest = self.up().find(has);
        let texts = nearest.into_iter().flat_map(Scope::texts);
        texts.filter(move |(n, _)| n.eq_ignore_ascii_case(name))
    }

    /// Every text of this sheet and those above.
    pub(crate) fn all(&self) -> impl Iterator<Item = (&str, &str)> {
        self.up().flat_map(Scope::texts)
    }

    #[cfg(test)]
    pub(crate) fn of(texts: &BTreeMap<String, String>, above: Option<Arc<Scope>>) -> Arc<Self> {
        Arc::new(Self {
            own: [("SHEETNAME", String::new()), ("SHEETPATH", String::new())],
            fields: Arc::new(texts.clone()),
            title_block: Arc::default(),
            above,
        })
    }
}

/// One symbol of a part as its sheet has it, before KiCad fills in any text
/// variables.
#[derive(Clone, Debug, Default)]
pub struct Unit {
    /// Every field but the designator, under KiCad's names.
    pub fields: BTreeMap<String, String>,
    /// For a name that several fields have, each of them in order. KiCad keeps one
    /// or renames them.
    pub repeated: Vec<(String, Vec<String>)>,
    /// What text on its sheet can refer to.
    pub scope: Arc<Scope>,
    pub settings: Settings,
    /// The library symbol.
    pub symbol: String,
    /// What each variant says about it. A variant is here if it says anything
    /// about this symbol or a sheet above it.
    pub variants: BTreeMap<String, UnitVariant>,
    /// The path of its sheet.
    pub sheet: String,
    /// The sheet has an area that takes parts off the board or out of a list.
    pub near_rule_area: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitVariant {
    /// Only the fields that the variant gives.
    pub fields: BTreeMap<String, String>,
    pub settings: Settings,
}

/// `A` for unit 1, as KiCad shows it, and `AA` after `Z`.
pub(crate) fn unit_letters(mut unit: u64) -> String {
    let mut letters = Vec::new();
    while unit > 0 {
        unit -= 1;
        letters.push(char::from(b'A' + (unit % 26) as u8));
        unit /= 26;
    }
    letters.iter().rev().collect()
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what))
}

/// Reads `root` and every sheet below it. Any sheet that can't be read is an
/// error, as are parts that KiCad would drop: those with the same designator and
/// those not numbered yet.
pub fn read_sheets(root: &Path) -> Result<SheetTree, ConvertError> {
    let root = tidy(root)?;
    let mut opener = Opener::new(&root);
    let project = read_project(&root, &mut opener)?;
    let tops = top_level_sheets(&root, project.as_ref(), &opener)?;
    let mut walk = Walk::new(opener);
    // Read every file once and add up what the design comes to before any of it is
    // built. A few small files can stand for millions of parts.
    let mut total = Size::default();
    for top in &tops {
        total.add(&walk.measure(top, &mut Vec::new())?);
        total.check(&root)?;
    }
    for top in tops {
        let file = walk.file(&top)?;
        let place = Place {
            id_path: format!("/{}", file.uuid),
            path: "/".into(),
            shown: "/".into(),
            base: Settings::default(),
            variants: BTreeMap::new(),
            scope: Arc::new(Scope {
                own: [("SHEETNAME", String::new()), ("SHEETPATH", "/".into())],
                title_block: file.title_block.clone(),
                ..Scope::default()
            }),
        };
        walk.sheet(&top, file, place)?;
    }
    if let Some(project) = &project {
        let listed = project["text_variables"].as_object();
        let texts = listed.into_iter().flatten();
        walk.variables = texts
            .filter_map(|(name, text)| Some((name.clone(), text.as_str()?.to_string())))
            .collect();
        let variants = project["schematic"]["variants"].as_array();
        let names = variants
            .into_iter()
            .flatten()
            .filter_map(|v| v["name"].as_str());
        walk.variants.extend(names.map(String::from));
    }
    let mut tree = walk.finish()?;
    for text in tree.variables.values() {
        tree.calculates |= calculates(text);
        tree.uses_file_names |= uses_file_name(text);
    }
    if let Some(project) = &project {
        tree.project_text = project.to_string();
    }
    tree.project = project;
    Ok(tree)
}

/// The root schematic for a `.kicad_sch` or `.kicad_pro` file. A sheet that
/// belongs to a project beside it is refused, naming the file to open instead.
pub fn schematic_root(path: &Path) -> Result<PathBuf, ConvertError> {
    let path = tidy(path)?;
    let mut opener = Opener::new(&path);
    if has_extension(&path, "kicad_pro") {
        let root = path.with_extension("kicad_sch");
        if !opener.is_file(&root)? {
            return bad(format!(
                "{} has no schematic: {} does not exist",
                path.display(),
                root.display()
            ));
        }
        return Ok(root);
    }
    if !opener.is_file(&path)? {
        return bad(format!("{} does not exist", path.display()));
    }
    if opener.is_file(&path.with_extension("kicad_pro"))? {
        return Ok(path);
    }

    let folder = path.parent().unwrap_or(Path::new("."));
    let mut projects: Vec<PathBuf> = fs::read_dir(folder)
        .map_err(|e| ConvertError::file(folder, e))?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|p| has_extension(p, "kicad_pro"))
        .collect();
    projects.sort();
    for project in projects {
        let root = project.with_extension("kicad_sch");
        if uses_sheet(&root, &path, &mut opener) {
            return bad(format!(
                "{} is a sheet of a larger schematic; open {} instead",
                path.display(),
                root.display()
            ));
        }
    }
    Ok(path)
}

/// How many folders up to look for a project that uses a sheet.
const FOLDERS_UP: usize = 4;

/// The root of a project in a folder above that uses this file as a sheet. Opened
/// by itself, the file is only a part of that design. The search ends at the first
/// folder that has a project.
pub(crate) fn larger_design(path: &Path) -> Option<PathBuf> {
    let path = tidy(path).ok()?;
    let mut opener = Opener::new(&path);
    for folder in path.ancestors().skip(1).take(FOLDERS_UP + 1) {
        let entries = fs::read_dir(folder).into_iter().flatten();
        let mut projects: Vec<PathBuf> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|p| has_extension(p, "kicad_pro"))
            .collect();
        if !projects.is_empty() {
            projects.sort();
            let mut roots = projects.iter().map(|p| p.with_extension("kicad_sch"));
            return roots.find(|root| *root != path && uses_sheet(root, &path, &mut opener));
        }
    }
    None
}

/// Whether `sheet` is below `root`. Files that can't be read are passed over:
/// they are reported when the root itself is opened.
fn uses_sheet(root: &Path, sheet: &Path, opener: &mut Opener) -> bool {
    let project = read_project(root, opener).ok().flatten();
    let tops = top_level_sheets(root, project.as_ref(), opener);
    let mut queue = tops.unwrap_or_else(|_| vec![root.into()]);
    let mut seen: BTreeSet<PathBuf> = queue.iter().cloned().collect();
    while let Some(file) = queue.pop() {
        if file == sheet {
            return true;
        }
        for sub in read_file(&file, opener).map(|f| f.subs).unwrap_or_default() {
            if let Ok(next) = sheet_file(&file, &sub, opener) {
                if seen.insert(next.clone()) {
                    queue.push(next);
                }
            }
        }
    }
    false
}

pub(crate) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// The root, then the other top-level sheets its project lists. KiCad 10 allows
/// several, and puts them all in one netlist.
fn top_level_sheets(
    root: &Path,
    project: Option<&serde_json::Value>,
    opener: &Opener,
) -> Result<Vec<PathBuf>, ConvertError> {
    let mut sheets = vec![root.to_path_buf()];
    let mut seen = BTreeSet::from([root.to_path_buf()]);
    let listed = project.and_then(|p| p["schematic"]["top_level_sheets"].as_array());
    for sheet in listed.into_iter().flatten() {
        if let Some(name) = sheet["filename"].as_str() {
            let file = opener.named(root, name)?;
            if seen.insert(file.clone()) {
                sheets.push(file);
            }
            if sheets.len() as u64 > MAX_SHEETS {
                return bad(format!("{} has over {MAX_SHEETS} sheets", root.display()));
            }
        }
    }
    Ok(sheets)
}

/// The project file beside the root, if there is one.
fn read_project(
    root: &Path,
    opener: &mut Opener,
) -> Result<Option<serde_json::Value>, ConvertError> {
    let path = root.with_extension("kicad_pro");
    if !opener.is_file(&path)? {
        return Ok(None);
    }
    match serde_json::from_slice(&opener.read(&path)?) {
        Ok(json) => Ok(Some(json)),
        Err(e) => bad(format!("{} can't be read: {e}", path.display())),
    }
}

/// The file a sheet symbol points to. KiCad looks from the folder of the file
/// that holds the sheet symbol.
fn sheet_file(parent: &Path, sub: &Sub, opener: &Opener) -> Result<PathBuf, ConvertError> {
    let file = opener.named(parent, &sub.file)?;
    if opener.is_file(&file)? {
        return Ok(file);
    }
    let within = format!("sheet \"{}\" in {}", sub.name, parent.display());
    bad(format!(
        "{} is missing; it is the file of {within}",
        file.display()
    ))
}

/// Where one use of a sheet is.
#[derive(Clone)]
struct Place {
    /// With the root's own id, as the files write it.
    id_path: String,
    /// As the netlist writes it.
    path: String,
    /// Made of sheet names, for messages.
    shown: String,
    /// What the sheets above say about every part below them.
    base: Settings,
    /// The same in each variant that says something else.
    variants: BTreeMap<String, Settings>,
    scope: Arc<Scope>,
}

/// The switches of a symbol, or of every symbol on a sheet. A part is fitted, on
/// the board and so on only if every sheet above it is too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub fitted: bool,
    pub on_board: bool,
    pub in_bom: bool,
    pub in_sim: bool,
    pub in_pos_files: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fitted: true,
            on_board: true,
            in_bom: true,
            in_sim: true,
            in_pos_files: true,
        }
    }
}

impl Settings {
    fn read(node: &Node) -> Self {
        Self::default().changed_by(node)
    }

    /// These settings with those that `node` gives in place of them.
    fn changed_by(self, node: &Node) -> Self {
        let yes = |name: &str| value(node, name).map(|v| v == "yes");
        Self {
            fitted: yes("dnp").map_or(self.fitted, |dnp| !dnp),
            on_board: yes("on_board").unwrap_or(self.on_board),
            in_bom: yes("in_bom").unwrap_or(self.in_bom),
            in_sim: yes("exclude_from_sim").map_or(self.in_sim, |out| !out),
            in_pos_files: yes("in_pos_files").unwrap_or(self.in_pos_files),
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            fitted: self.fitted && other.fitted,
            on_board: self.on_board && other.on_board,
            in_bom: self.in_bom && other.in_bom,
            in_sim: self.in_sim && other.in_sim,
            in_pos_files: self.in_pos_files && other.in_pos_files,
        }
    }
}

/// What a sheet comes to with everything below it, counted once for each use.
#[derive(Clone, Copy, Default)]
struct Size {
    levels: usize,
    sheets: u64,
    symbols: u64,
    text: u64,
}

impl Size {
    fn add(&mut self, other: &Size) {
        self.levels = self.levels.max(other.levels);
        self.sheets = self.sheets.saturating_add(other.sheets);
        self.symbols = self.symbols.saturating_add(other.symbols);
        self.text = self.text.saturating_add(other.text);
    }

    fn check(&self, at: &Path) -> Result<(), ConvertError> {
        let over = if self.levels > MAX_LEVELS {
            format!("nested over {MAX_LEVELS} levels deep")
        } else if self.sheets > MAX_SHEETS {
            format!("over {MAX_SHEETS} sheets")
        } else if self.symbols > MAX_SYMBOLS {
            format!("over {MAX_SYMBOLS} symbols")
        } else if self.text > MAX_TEXT {
            format!("over {} MB of text", MAX_TEXT / 1_000_000)
        } else {
            return Ok(());
        };
        bad(format!(
            "with every sheet counted each time it is used, {} comes to more than etchy reads: \
             {over}",
            at.display()
        ))
    }
}

struct Walk {
    opener: Opener,
    measured: BTreeMap<PathBuf, Size>,
    files: Vec<PathBuf>,
    contents: BTreeMap<PathBuf, Vec<u8>>,
    links: BTreeMap<PathBuf, Vec<(Arc<Written>, PathBuf)>>,
    read: BTreeMap<PathBuf, Arc<SheetFile>>,
    paths: BTreeMap<String, PathBuf>,
    designators: BTreeMap<String, BTreeSet<String>>,
    symbols: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    /// Designators from the root of a KiCad 6 schematic, by symbol path.
    root_instances: BTreeMap<String, (String, u64)>,
    /// For each designator, the unit and sheet of each symbol.
    placed: BTreeMap<String, Vec<(u64, String)>>,
    units: BTreeMap<String, BTreeMap<u64, Unit>>,
    hidden_parts: BTreeMap<String, String>,
    unnumbered: BTreeSet<String>,
    variants: BTreeSet<String>,
    variables: BTreeMap<String, String>,
    uses: Vec<Use>,
}

impl Walk {
    fn new(opener: Opener) -> Self {
        Self {
            opener,
            measured: BTreeMap::new(),
            files: Vec::new(),
            contents: BTreeMap::new(),
            links: BTreeMap::new(),
            read: BTreeMap::new(),
            paths: BTreeMap::new(),
            designators: BTreeMap::new(),
            symbols: BTreeMap::new(),
            root_instances: BTreeMap::new(),
            placed: BTreeMap::new(),
            units: BTreeMap::new(),
            hidden_parts: BTreeMap::new(),
            unnumbered: BTreeSet::new(),
            variants: BTreeSet::new(),
            variables: BTreeMap::new(),
            uses: Vec::new(),
        }
    }

    /// Reads a sheet and everything below it, each file once, and adds up what it
    /// comes to. Nothing is kept for the separate uses.
    fn measure(&mut self, path: &Path, above: &mut Vec<PathBuf>) -> Result<Size, ConvertError> {
        if let Some(size) = self.measured.get(path) {
            return Ok(*size);
        }
        let mut size = Size {
            levels: above.len() + 1,
            ..Size::default()
        };
        size.check(path)?;
        let file = self.file(path)?;
        let own = file.symbols.iter().map(Symbol::text).sum::<u64>();
        size = Size {
            levels: 1,
            sheets: 1,
            symbols: file.symbols.len() as u64,
            text: own,
        };
        above.push(path.into());
        for sub in &file.subs {
            let next = sheet_file(path, sub, &self.opener)?;
            if above.contains(&next) {
                return bad(format!("{} contains itself", next.display()));
            }
            let link = (sub.written.clone(), next.clone());
            self.links.entry(path.into()).or_default().push(link);
            let mut below = self.measure(&next, above)?;
            // Everything below carries this sheet's name, id and variants.
            let uses = below.sheets.saturating_add(below.symbols);
            below.text = below.text.saturating_add(uses.saturating_mul(sub.text()));
            below.levels += 1;
            size.add(&below);
            size.check(path)?;
        }
        above.pop();
        self.measured.insert(path.into(), size);
        Ok(size)
    }

    fn file(&mut self, path: &Path) -> Result<Arc<SheetFile>, ConvertError> {
        if let Some(file) = self.read.get(path) {
            return Ok(file.clone());
        }
        let bytes = self.opener.read(path)?;
        let file = Arc::new(parse_file(path, &bytes)?);
        self.contents.insert(path.into(), bytes);
        self.files.push(path.into());
        self.read.insert(path.into(), file.clone());
        Ok(file)
    }

    /// Adds one use of a sheet and everything below it, all of it measured before.
    fn sheet(
        &mut self,
        path: &Path,
        file: Arc<SheetFile>,
        place: Place,
    ) -> Result<(), ConvertError> {
        if place.path == "/" {
            self.root_instances.clone_from(&file.root_instances);
        }
        self.paths
            .entry(place.path.clone())
            .or_insert_with(|| path.into());
        self.uses.push(Use {
            id_path: place.id_path.clone(),
            file: path.into(),
            shown: place.shown.clone(),
            symbols: BTreeMap::new(),
            scope: place.scope.clone(),
        });
        for symbol in &file.symbols {
            self.symbol(symbol, &place, path, file.has_rule_area);
        }

        for (n, sub) in file.subs.iter().enumerate() {
            // The files were found when all was measured, once for all uses.
            let next = self.links[path][n].1.clone();
            let sub_file = self.file(&next)?;
            let own = sub.variants.get(&place.id_path);
            let names = own
                .into_iter()
                .flat_map(BTreeMap::keys)
                .chain(place.variants.keys());
            let variants: BTreeMap<String, Settings> = names
                .map(|name| {
                    let above = place.variants.get(name).copied().unwrap_or(place.base);
                    let own = own.and_then(|v| v.get(name)).copied().unwrap_or(sub.base);
                    (name.clone(), above.and(own))
                })
                .collect();
            self.variants.extend(variants.keys().cloned());
            let shown = format!("{}{}/", place.shown, sub.name);
            let place = Place {
                scope: Arc::new(Scope {
                    own: [("SHEETNAME", sub.name.clone()), ("SHEETPATH", shown)],
                    fields: sub.fields.clone(),
                    title_block: sub_file.title_block.clone(),
                    above: Some(place.scope.clone()),
                }),
                base: place.base.and(sub.base),
                variants,
                id_path: format!("{}/{}", place.id_path, sub.uuid),
                path: format!("{}{}/", place.path, sub.uuid),
                shown: format!("{}{}/", place.shown, sub.name),
            };
            self.sheet(&next, sub_file, place)?;
        }
        Ok(())
    }

    fn symbol(&mut self, symbol: &Symbol, place: &Place, file: &Path, near_rule_area: bool) {
        let here = symbol.instances.get(&place.id_path);
        let old_style = || {
            self.root_instances
                .get(&format!("{}{}", place.path, symbol.uuid))
        };
        let (reference, unit) = here
            .or_else(old_style)
            .cloned()
            .unwrap_or_else(|| (symbol.reference.clone(), symbol.unit));
        let on_sheet = self.designators.entry(place.path.clone()).or_default();
        let shown = format!("sheet {} ({})", place.shown, file.display());
        if reference.starts_with('#') {
            if !symbol.is_power {
                // Only the file's name, so that the warning is the same for a copy.
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                self.hidden_parts
                    .insert(reference, format!("sheet {} ({name})", place.shown));
            }
            return;
        }
        if reference.is_empty() || reference.ends_with('?') {
            self.unnumbered.insert(format!("{reference} on {shown}"));
        }
        on_sheet.insert(reference.clone());
        if let Some(used) = self.uses.last_mut() {
            let record = (reference.clone(), unit);
            used.symbols.insert(symbol.uuid.clone(), record);
        }
        let ids = self.symbols.entry(place.path.clone()).or_default();
        let ids = ids.entry(reference.clone()).or_default();
        ids.insert(symbol.uuid.clone());
        let variants = self.symbol_variants(symbol, place);
        self.variants.extend(variants.keys().cloned());
        let record = Unit {
            fields: symbol.fields.clone(),
            repeated: symbol.repeated.clone(),
            scope: place.scope.clone(),
            settings: place.base.and(symbol.base),
            symbol: symbol.library.clone(),
            variants,
            sheet: place.path.clone(),
            near_rule_area,
        };
        let units = self.units.entry(reference.clone()).or_default();
        units.insert(unit, record);
        let placed = self.placed.entry(reference).or_default();
        placed.push((unit, shown));
    }

    fn symbol_variants(&self, symbol: &Symbol, place: &Place) -> BTreeMap<String, UnitVariant> {
        let own = symbol.variants.get(&place.id_path);
        let names = own.into_iter().flat_map(BTreeMap::keys);
        names
            .chain(place.variants.keys())
            .map(|name| {
                let above = place.variants.get(name).copied().unwrap_or(place.base);
                let own = own.and_then(|v| v.get(name));
                let settings = above.and(own.map_or(symbol.base, |v| v.settings));
                let fields = own.map(|v| v.fields.clone()).unwrap_or_default();
                (name.clone(), UnitVariant { fields, settings })
            })
            .collect()
    }

    fn finish(self) -> Result<SheetTree, ConvertError> {
        if !self.unnumbered.is_empty() {
            let list: Vec<String> = self.unnumbered.into_iter().collect();
            return bad(format!(
                "these parts are not numbered yet, so they can't be told apart: {}; \
                 annotate the schematic first",
                list.join(", ")
            ));
        }
        let mut duplicates = Vec::new();
        for (reference, symbols) in &self.placed {
            let units: BTreeSet<u64> = symbols.iter().map(|(unit, _)| *unit).collect();
            if units.len() < symbols.len() {
                let sheets: BTreeSet<&str> = symbols.iter().map(|(_, s)| s.as_str()).collect();
                let sheets: Vec<&str> = sheets.into_iter().collect();
                duplicates.push(format!("{reference} on {}", sheets.join(" and ")));
            }
        }
        if !duplicates.is_empty() {
            return bad(format!(
                "more than one part has the same designator: {}; \
                 KiCad would leave parts out, so number them first",
                duplicates.join(", ")
            ));
        }
        let mut designators = self.designators;
        for path in self.paths.keys() {
            designators.entry(path.clone()).or_default();
        }
        let numbers =
            |v: &str| -> Vec<u64> { v.split('.').map_while(|n| n.parse().ok()).collect() };
        let saved = self.read.iter();
        let saved_by = saved
            .filter_map(|(path, f)| Some((f.saved_by.clone()?, path.clone())))
            .max_by_key(|(version, _)| numbers(version));
        Ok(SheetTree {
            files: self.files,
            paths: self.paths,
            designators,
            symbols: self.symbols,
            format_version: self.read.values().map(|f| f.version).max().unwrap_or(0),
            saved_by,
            variants: self.variants,
            units: self.units,
            hidden_parts: self.hidden_parts,
            labels: self
                .read
                .values()
                .flat_map(|f| f.labels.iter().cloned())
                .collect(),
            variables: self.variables,
            contents: self.contents,
            links: self.links,
            project: None,
            project_text: String::new(),
            calculates: self.read.values().any(|f| f.calculates),
            uses_file_names: self.read.values().any(|f| f.uses_file_names),
            uses: self.uses,
        })
    }
}

/// The property of a sheet with its file's name, now and in KiCad 6.
const FILE_NAMES: [&str; 2] = ["Sheetfile", "Sheet file"];
pub(crate) const SHEET_NAMES: [&str; 2] = ["Sheetname", "Sheet name"];

/// What one `.kicad_sch` file holds, as far as it matters here.
struct SheetFile {
    version: u64,
    saved_by: Option<String>,
    uuid: String,
    symbols: Vec<Symbol>,
    subs: Vec<Sub>,
    root_instances: BTreeMap<String, (String, u64)>,
    labels: BTreeSet<String>,
    has_rule_area: bool,
    calculates: bool,
    uses_file_names: bool,
    /// Under the names of the text variables for them.
    title_block: Arc<BTreeMap<String, String>>,
}

impl SheetFile {
    /// Every text that can get into KiCad's netlist, also through another one.
    fn texts(&self) -> impl Iterator<Item = &str> {
        let symbols = self.symbols.iter().flat_map(|s| {
            let repeated = s.repeated.iter().flat_map(|(_, texts)| texts);
            let variants = s.variants.values().flatten();
            let variants = variants.flat_map(|(_, v)| v.fields.values());
            s.fields.values().chain(repeated).chain(variants)
        });
        let subs = self.subs.iter().flat_map(|s| {
            let others = s.written.others.iter().map(|(_, text)| text);
            others.chain([&s.name])
        });
        let texts = self.title_block.values().chain(symbols).chain(subs);
        texts.chain(&self.labels).map(String::as_str)
    }
}

struct Symbol {
    uuid: String,
    library: String,
    /// The designator and unit last shown. KiCad uses them where a sheet path has
    /// no record of its own.
    reference: String,
    unit: u64,
    /// Designator and unit by sheet path, with the root's id.
    instances: BTreeMap<String, (String, u64)>,
    base: Settings,
    fields: BTreeMap<String, String>,
    repeated: Vec<(String, Vec<String>)>,
    is_power: bool,
    /// By sheet path, then variant name.
    variants: BTreeMap<String, BTreeMap<String, UnitVariant>>,
}

/// What one entry costs besides its text, roughly.
const ENTRY: usize = 64;

fn text_of(fields: &BTreeMap<String, String>) -> usize {
    fields.iter().map(|(n, t)| n.len() + t.len() + ENTRY).sum()
}

impl Symbol {
    /// How much one use of it adds. Its own records of each use are counted with
    /// every use, which is more than is needed.
    fn text(&self) -> u64 {
        let variants = self.variants.values().flatten();
        let variants = variants.map(|(name, v)| name.len() + ENTRY + text_of(&v.fields));
        let places = self
            .instances
            .values()
            .map(|(reference, _)| reference.len());
        let reference = places.max().unwrap_or(0).max(self.reference.len());
        // A designator is kept in several lists.
        let own = self.uuid.len() + self.library.len() + 4 * reference + ENTRY;
        let repeated = self.repeated.iter().flat_map(|(_, texts)| texts);
        let repeated = repeated.map(|text| text.len() + ENTRY).sum::<usize>();
        (own + text_of(&self.fields) + repeated + variants.sum::<usize>()) as u64
    }
}

impl Sub {
    fn text(&self) -> u64 {
        let variants = self.variants.values().flatten();
        let variants = variants.map(|(name, _)| name.len() + ENTRY);
        let others = self.written.others.iter();
        let others = others.map(|(name, text)| name.len() + text.len() + ENTRY);
        // The name is in the path as shown and in the texts a symbol can use.
        let own = self.uuid.len() + 3 * self.name.len();
        (own + others.sum::<usize>() + variants.sum::<usize>()) as u64
    }
}

struct Sub {
    uuid: String,
    name: String,
    file: String,
    written: Arc<Written>,
    fields: Arc<BTreeMap<String, String>>,
    base: Settings,
    /// By the path of the sheet it is on, then variant name.
    variants: BTreeMap<String, BTreeMap<String, Settings>>,
}

fn read_file(path: &Path, opener: &mut Opener) -> Result<SheetFile, ConvertError> {
    parse_file(path, &opener.read(path)?)
}

fn parse_file(path: &Path, bytes: &[u8]) -> Result<SheetFile, ConvertError> {
    let wrong = |what: &str| ConvertError::Design(format!("{} {what}", path.display()));
    if bytes.starts_with(b"EESchema") {
        return Err(wrong(
            "is from KiCad 5 or earlier; open and save it in a newer KiCad first",
        ));
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        return Err(wrong(
            "starts with a byte order mark, which KiCad does not accept; save it as UTF-8 without one",
        ));
    }
    if !is_plainly_written(bytes) {
        return Err(wrong(
            "is not written the way KiCad writes its files (a comment, or a quote inside a word); \
             open and save it in KiCad first",
        ));
    }
    let root =
        parse_tree(bytes, Limits::default()).map_err(|e| wrong(&format!("can't be read: {e}")))?;
    if head(&root) != Some("kicad_sch") {
        return Err(wrong("is not a KiCad schematic"));
    }

    let version = version(&root).ok_or_else(|| wrong("does not start with its file format"))?;
    if version < OLDEST_FORMAT {
        return Err(wrong(
            "is in a format from before KiCad 6; open and save it in a newer KiCad first",
        ));
    }
    let mut file = SheetFile {
        version,
        saved_by: value(&root, "generator_version").map(String::from),
        uuid: value(&root, "uuid").unwrap_or_default().into(),
        symbols: vec![],
        subs: vec![],
        root_instances: BTreeMap::new(),
        labels: BTreeSet::new(),
        has_rule_area: false,
        calculates: false,
        uses_file_names: false,
        title_block: lists(&root, "title_block")
            .next()
            .map(title_block)
            .unwrap_or_default()
            .into(),
    };
    let libraries = lists(&root, "lib_symbols").flat_map(|n| lists(n, "symbol"));
    let power: BTreeSet<&str> = libraries
        .filter(|n| is_power_symbol(n))
        .filter_map(|n| n.as_list()?.get(1)?.text())
        .collect();
    let too_long = |reference: &str| reference.len() > MAX_DESIGNATOR;
    let long = || {
        Err(wrong(&format!(
            "has a part number of over {MAX_DESIGNATOR} characters"
        )))
    };
    let mut sheet_ids = BTreeSet::new();
    for node in root.as_list().unwrap_or_default() {
        match head(node) {
            Some("symbol") => {
                let uuid = value(node, "uuid").ok_or_else(|| wrong("has a symbol with no id"))?;
                let base = Settings::read(node);
                let mut instances = BTreeMap::new();
                let mut variants = BTreeMap::new();
                for place in places(node) {
                    let Some((path, reference)) = instance(place) else {
                        continue;
                    };
                    if too_long(&reference.0) {
                        return long();
                    }
                    let here = named_variants(place, |v| UnitVariant {
                        settings: base.changed_by(v),
                        fields: lists(v, "field")
                            .filter_map(|field| {
                                let text = value(field, "value").unwrap_or_default();
                                Some((value(field, "name")?.into(), text.into()))
                            })
                            .collect(),
                    });
                    variants.insert(path.clone(), here);
                    instances.insert(path, reference);
                }
                if too_long(property(node, "Reference").unwrap_or_default()) {
                    return long();
                }
                let library = value(node, "lib_id").unwrap_or_default();
                // A symbol edited in this schematic has a library entry of its own.
                let entry = value(node, "lib_name").unwrap_or(library);
                let is_power = power.contains(entry);
                let fields: BTreeMap<String, String> = properties(node)
                    .filter(|(name, _)| *name != "Reference")
                    .map(|(name, text)| (name.into(), text.into()))
                    .collect();
                let mut texts: BTreeMap<&str, Vec<String>> = BTreeMap::new();
                for (name, text) in properties(node) {
                    texts.entry(name).or_default().push(text.into());
                }
                let repeated = texts
                    .into_iter()
                    .filter(|(name, texts)| texts.len() > 1 && *name != "Reference")
                    .map(|(name, texts)| (name.to_string(), texts))
                    .collect();
                if is_power {
                    file.labels.extend(fields.get("Value").cloned());
                }
                file.symbols.push(Symbol {
                    uuid: uuid.into(),
                    library: library.into(),
                    reference: property(node, "Reference").unwrap_or_default().into(),
                    unit: number(node, "unit").unwrap_or(1),
                    instances,
                    base,
                    fields,
                    repeated,
                    is_power,
                    variants,
                });
            }
            Some("sheet") => {
                let uuid = value(node, "uuid").ok_or_else(|| wrong("has a sheet with no id"))?;
                // KiCad must not be able to take another file than etchy checks.
                let named = |names: &[&str; 2]| {
                    let found = properties(node)
                        .filter(|(n, _)| names.iter().any(|name| n.eq_ignore_ascii_case(name)));
                    found.map(|(_, text)| text).collect::<Vec<_>>()
                };
                let sub = match named(&FILE_NAMES)[..] {
                    [sub] if !sub.is_empty() => sub,
                    [] | [_] => return Err(wrong("has a sheet with no file name")),
                    _ => return Err(wrong("has a sheet with two file names")),
                };
                let name = match named(&SHEET_NAMES)[..] {
                    [] => "",
                    [name] => name,
                    _ => return Err(wrong("has a sheet with two names")),
                };
                let known = |n: &str| {
                    let mut names = FILE_NAMES.iter().chain(&SHEET_NAMES);
                    names.any(|name| n.eq_ignore_ascii_case(name))
                };
                let written = Written {
                    places: lists(node, "property")
                        .map(|p| p.span.start.offset..p.span.end.offset)
                        .collect(),
                    uuid: uuid.into(),
                    name_look: lists(node, "property")
                        .filter(|p| {
                            let name = property_at(p).and_then(|n| p.as_list()?.get(n)?.text());
                            let is_name =
                                |own: &&str| name.is_some_and(|n| n.eq_ignore_ascii_case(own));
                            SHEET_NAMES.iter().any(is_name)
                        })
                        .flat_map(|p| lists(p, "at").chain(lists(p, "effects")))
                        .map(|n| n.span.start.offset..n.span.end.offset)
                        .collect(),
                    name: name.into(),
                    others: properties(node)
                        .filter(|(n, _)| !known(n))
                        .map(|(n, text)| (n.into(), text.into()))
                        .collect(),
                };
                if !sheet_ids.insert(uuid) {
                    return Err(wrong(&format!("has two sheets with the id {uuid}")));
                }
                let base = Settings::read(node);
                let variants = places(node)
                    .filter_map(|place| {
                        let path = place.as_list()?.get(1)?.text()?;
                        Some((path.into(), named_variants(place, |v| base.changed_by(v))))
                    })
                    .collect();
                file.subs.push(Sub {
                    uuid: uuid.into(),
                    name: name.into(),
                    file: sub.into(),
                    fields: Arc::new(written.others.iter().cloned().collect()),
                    written: Arc::new(written),
                    base,
                    variants,
                });
            }
            Some("label" | "global_label" | "hierarchical_label") => {
                let text = node.as_list().and_then(|n| n.get(1)?.text());
                file.labels.extend(text.map(String::from));
            }
            Some("rule_area") => {
                file.has_rule_area |= Settings::read(node) != Settings::default();
            }
            Some("symbol_instances") => {
                file.root_instances = lists(node, "path").filter_map(instance).collect();
                if file.root_instances.values().any(|(r, _)| too_long(r)) {
                    return long();
                }
            }
            _ => {}
        }
    }
    (file.calculates, file.uses_file_names) = {
        let mut texts = file.texts();
        (texts.any(calculates), file.texts().any(uses_file_name))
    };
    Ok(file)
}

/// A symbol that names a net and is no part. Older libraries have such symbols
/// without the mark: a single pin that takes or gives power.
pub(crate) fn is_power_symbol(library: &Node) -> bool {
    let units = lists(library, "symbol");
    let mut pins = units.flat_map(|unit| lists(unit, "pin"));
    let single = match (pins.next(), pins.next()) {
        (Some(pin), None) => pin.as_list().and_then(|p| p.get(1)?.as_atom()),
        _ => None,
    };
    lists(library, "power").next().is_some() || matches!(single, Some("power_in" | "power_out"))
}

/// Whether the text outside quotes is of the simple kind that KiCad writes. For
/// anything else its reader and etchy's do not agree on where a word or a comment
/// ends, so a file could show KiCad a sheet that etchy never sees.
fn is_plainly_written(bytes: &[u8]) -> bool {
    plainly_written(bytes, false)
}

/// The same, for a file that can have other files in it: `(data |KLUv...|)`. A `|`
/// is allowed there and nowhere else.
pub(crate) fn plainly_written(bytes: &[u8], with_data: bool) -> bool {
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let mut before = b' ';
    let mut rest = bytes.iter().copied().enumerate();
    while let Some((at, byte)) = rest.next() {
        match byte {
            b'"' => {
                // A quote starts a word and does not stand inside one.
                if !is_space(before) && before != b'(' {
                    return false;
                }
                loop {
                    match rest.next() {
                        Some((_, b'\\')) => drop(rest.next()),
                        Some((_, b'"')) => break,
                        Some((_, 0)) | None => return false,
                        Some(_) => {}
                    }
                }
                before = b'"';
                continue;
            }
            b'|' if with_data && bytes[..at].trim_ascii_end().ends_with(b"(data") => {
                let base64 = |b: u8| b.is_ascii_alphanumeric() || b"+/=".contains(&b);
                let end = rest.find(|(_, b)| !base64(*b) && !is_space(*b));
                if !is_space(before) || !matches!(end, Some((_, b'|'))) {
                    return false;
                }
                before = b'"';
                continue;
            }
            b'#' | b'|' => return false,
            _ if byte.is_ascii_control() && !is_space(byte) => return false,
            // And after a quote the word is over.
            _ if before == b'"' && !is_space(byte) && byte != b')' => return false,
            _ => {}
        }
        before = byte;
    }
    true
}

/// `(kicad_sch (version 20250114) ...`: once, first, and only a plain number, so
/// that KiCad can't take another one from the file than this.
pub(crate) fn version(root: &Node) -> Option<u64> {
    let first = root.as_list()?.get(1)?;
    let [_, text] = first.as_list()? else {
        return None;
    };
    let version: u64 = text.as_atom()?.parse().ok()?;
    let plain = head(first) == Some("version") && text.as_atom()? == version.to_string();
    (plain && lists(root, "version").count() == 1).then_some(version)
}

/// `(title_block (title "x") (rev "1") (comment 1 "y"))` as text variables.
fn title_block(node: &Node) -> BTreeMap<String, String> {
    let mut texts = BTreeMap::new();
    for line in node.as_list().unwrap_or_default() {
        let words = line.as_list().unwrap_or_default();
        let word = |n: usize| words.get(n).and_then(Node::text);
        let (name, text) = match (head(line), word(1), word(2)) {
            (Some("title"), text, _) => ("TITLE".to_string(), text),
            (Some("date"), text, _) => ("ISSUE_DATE".to_string(), text),
            (Some("rev"), text, _) => ("REVISION".to_string(), text),
            (Some("company"), text, _) => ("COMPANY".to_string(), text),
            (Some("comment"), Some(n), text) => (format!("COMMENT{n}"), text),
            _ => continue,
        };
        texts.insert(name, text.unwrap_or_default().to_string());
    }
    texts
}

/// The records of where a symbol or sheet is used:
/// `(instances (project "name" (path ...)))`
fn places(node: &Node) -> impl Iterator<Item = &Node> {
    let projects = lists(node, "instances").flat_map(|n| lists(n, "project"));
    projects.flat_map(|n| lists(n, "path"))
}

/// `(variant (name "Lite") ...)` directly inside `place`, by name.
fn named_variants<T>(place: &Node, read: impl Fn(&Node) -> T) -> BTreeMap<String, T> {
    lists(place, "variant")
        .filter_map(|v| Some((value(v, "name")?.to_string(), read(v))))
        .collect()
}

/// `(path "/<id>" (reference "R1") (unit 1))`
fn instance(node: &Node) -> Option<(String, (String, u64))> {
    let path = node.as_list()?.get(1)?.text()?;
    let reference = value(node, "reference")?;
    Some((
        path.into(),
        (reference.into(), number(node, "unit").unwrap_or(1)),
    ))
}

pub(crate) fn head(node: &Node) -> Option<&str> {
    node.as_list()?.first()?.as_atom()
}

/// The lists directly inside `node` that start with `name`.
pub(crate) fn lists<'a>(node: &'a Node, name: &'a str) -> impl Iterator<Item = &'a Node> {
    let children = node.as_list().unwrap_or_default().iter();
    children.filter(move |n| head(n) == Some(name))
}

/// `b` from `(name b)` directly inside `node`.
pub(crate) fn value<'a>(node: &'a Node, name: &'a str) -> Option<&'a str> {
    lists(node, name).next()?.as_list()?.get(1)?.text()
}

pub(crate) fn number(node: &Node, name: &str) -> Option<u64> {
    value(node, name)?.parse().ok()
}

/// `b` from `(property "name" "b" ...)` directly inside `node`.
pub(crate) fn property<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    let mut found = properties(node).filter(|(n, _)| *n == name);
    found.next().map(|(_, text)| text)
}

/// The name and text of every property. `(property private "name" "text")` is one
/// that KiCad leaves out of its netlist.
pub(crate) fn properties(node: &Node) -> impl Iterator<Item = (&str, &str)> {
    lists(node, "property").filter_map(|p| {
        let first = property_at(p)?;
        let p = p.as_list()?;
        Some((p.get(first)?.text()?, p.get(first + 1)?.text()?))
    })
}

/// Where the name of a property is in its list. The text comes after it.
fn property_at(property: &Node) -> Option<usize> {
    let private = property.as_list()?.get(1)?.as_atom() == Some("private");
    Some(1 + usize::from(private))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Schematic files in a temporary folder.
    struct Design(tempfile::TempDir);

    /// A sub-sheet: its id and its file.
    type Sub<'a> = (&'a str, &'a str);

    impl Design {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn path(&self, name: &str) -> PathBuf {
            // Not through a link, so paths can be compared.
            std::path::absolute(self.0.path().join(name)).unwrap()
        }

        fn write(&self, name: &str, text: &str) -> &Self {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
            self
        }

        fn sheet(&self, name: &str, subs: &[Sub], symbols: &str) -> &Self {
            let subs: String = subs
                .iter()
                .map(|(id, file)| {
                    format!(
                        r#"(sheet (uuid "{id}") (property "Sheetname" "name {id}")
                        (property "Sheetfile" "{file}"))"#
                    )
                })
                .collect();
            self.write(
                name,
                &format!(
                    r#"(kicad_sch (version 20250114) (generator_version "9.0") (uuid "id {name}")
                    (lib_symbols (symbol "x")) {symbols} {subs})"#
                ),
            )
        }

        /// Makes the library symbol of every test symbol a power symbol.
        fn power_library(&self) {
            let text = fs::read_to_string(self.path("main.kicad_sch")).unwrap();
            let text = text.replace(r#"(symbol "x")"#, r#"(symbol "L:R" (power))"#);
            self.write("main.kicad_sch", &text);
        }

        fn read(&self) -> Result<SheetTree, ConvertError> {
            read_sheets(&self.path("main.kicad_sch"))
        }

        fn error(&self) -> String {
            self.read().unwrap_err().to_string()
        }
    }

    /// A symbol with a designator for each place its sheet is used.
    fn symbol(uuid: &str, unit: usize, places: &[(&str, &str)]) -> String {
        let places: String = places
            .iter()
            .map(|(path, r)| format!(r#"(path "{path}" (reference "{r}") (unit {unit}))"#))
            .collect();
        format!(
            r#"(symbol (lib_id "L:R") (unit {unit}) (uuid "{uuid}")
            (property "Reference" "R99") (instances (project "main" {places})))"#
        )
    }

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    const ROOT: &str = "/id main.kicad_sch";

    #[test]
    fn repeated_sheet_has_two_paths_and_one_file() {
        let d = Design::new();
        let r = symbol(
            "s",
            1,
            &[(&format!("{ROOT}/a"), "R1"), (&format!("{ROOT}/b"), "R2")],
        );
        d.sheet("ch.kicad_sch", &[], &r);
        d.sheet(
            "main.kicad_sch",
            &[("a", "ch.kicad_sch"), ("b", "ch.kicad_sch")],
            "",
        );
        let t = d.read().unwrap();
        assert_eq!(t.files, [d.path("main.kicad_sch"), d.path("ch.kicad_sch")]);
        let paths: Vec<_> = t.paths.keys().map(String::as_str).collect();
        assert_eq!(paths, ["/", "/a/", "/b/"]);
        assert_eq!(t.designators["/a/"], names(&["R1"]));
        assert_eq!(t.designators["/b/"], names(&["R2"]));
        assert!(t.designators["/"].is_empty());
        assert_eq!(t.format_version, 20250114);
    }

    #[test]
    fn missing_sheet_names_file_and_parent() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[("a", "psu.kicad_sch")], "");
        let e = d.error();
        for part in ["psu.kicad_sch", "main.kicad_sch", "name a"] {
            assert!(e.contains(part), "{e}");
        }
    }

    #[test]
    fn a_sheet_that_contains_itself_is_an_error() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[("a", "x/one.kicad_sch")], "");
        d.sheet("x/one.kicad_sch", &[("b", "../two.kicad_sch")], "");
        d.sheet("two.kicad_sch", &[("c", "x/../x/one.kicad_sch")], "");
        let e = d.error();
        assert!(
            e.contains("one.kicad_sch") && e.contains("contains itself"),
            "{e}"
        );
    }

    #[test]
    fn sheet_in_a_parent_folder() {
        let d = Design::new();
        d.sheet(
            "board/main.kicad_sch",
            &[("a", "../shared/psu.kicad_sch")],
            "",
        );
        // A sheet's own sub-sheets are found from its folder, not the root's.
        d.sheet("shared/psu.kicad_sch", &[("b", "inner.kicad_sch")], "");
        d.sheet("shared/inner.kicad_sch", &[], "");
        let t = read_sheets(&d.path("board/main.kicad_sch")).unwrap();
        assert_eq!(t.paths["/a/"], d.path("shared/psu.kicad_sch"));
        assert_eq!(t.paths["/a/b/"], d.path("shared/inner.kicad_sch"));
    }

    #[test]
    fn names_with_spaces_and_accents() {
        let d = Design::new();
        d.sheet(
            "main.kicad_sch",
            &[("a", "sub dir/n\u{e4}he.kicad_sch")],
            "",
        );
        d.sheet("sub dir/n\u{e4}he.kicad_sch", &[], "");
        assert_eq!(d.read().unwrap().files.len(), 2);
    }

    #[test]
    fn unresolved_variable_is_named() {
        let d = Design::new();
        // KiCad 10 fills in the project's variables here and KiCad 9 does not.
        for file in ["${LIB}/x.kicad_sch", "${KIPRJMOD}/x.kicad_sch"] {
            d.sheet("main.kicad_sch", &[("a", file)], "");
            d.sheet("x.kicad_sch", &[], "");
            let e = d.error();
            assert!(e.contains(&file[..file.find('/').unwrap()]), "{e}");
            assert!(e.contains("main.kicad_sch"), "{e}");
        }
    }

    /// KiCad would open another file than the one with this name.
    #[test]
    fn names_that_kicad_reads_otherwise_are_refused() {
        let names = [
            "~/x.kicad_sch",
            "~me/x.kicad_sch",
            r"~\\x.kicad_sch",
            "${QQ}/x.kicad_sch",
            "a${QQ}.kicad_sch",
            "file:///x.kicad_sch",
            " x.kicad_sch",
            "x.kicad_sch ",
        ];
        for name in names {
            let d = Design::new();
            d.sheet("main.kicad_sch", &[("a", name)], "");
            assert!(d.error().contains("KiCad"), "{name}: {}", d.error());
            // And in the project's list, where the sheet itself is fine.
            d.sheet("main.kicad_sch", &[], "");
            assert!(d.read().is_ok());
            let name = name.replace(r"\\", r"\");
            let list = serde_json::json!({ "schematic": { "top_level_sheets": [
                { "filename": "main.kicad_sch" }, { "filename": name }
            ] } });
            d.write("main.kicad_pro", &list.to_string());
            assert!(d.error().contains("KiCad"), "{name}: {}", d.error());
        }
        // These are only names.
        for name in ["~x.kicad_sch", "$HOME/x.kicad_sch", "a~/%QQ%.kicad_sch"] {
            let d = Design::new();
            d.sheet("main.kicad_sch", &[("a", name)], "");
            d.sheet(name, &[], "");
            assert!(d.read().is_ok(), "{name}");
        }
    }

    /// KiCad takes `\` for a folder on every system.
    #[test]
    fn a_backslash_is_a_folder_as_for_kicad() {
        let list = r#"{"schematic": {"top_level_sheets": [{"filename": "sub\\psu.kicad_sch"}]}}"#;
        for listed in [false, true] {
            let d = Design::new();
            if listed {
                d.sheet("main.kicad_sch", &[], "");
                d.write("main.kicad_pro", list);
            } else {
                d.sheet("main.kicad_sch", &[("a", r"sub\\psu.kicad_sch")], "");
            }
            d.sheet("sub/psu.kicad_sch", &[], "");
            let files = d.read().unwrap().files;
            assert!(files.contains(&d.path("sub/psu.kicad_sch")), "{files:?}");
            // On Linux a file can have that very name. KiCad does not open it.
            if cfg!(unix) {
                d.sheet(r"sub\psu.kicad_sch", &[], "");
                assert!(d.error().contains("rename"), "{}", d.error());
                fs::remove_file(d.path("sub/psu.kicad_sch")).unwrap();
                assert!(d.error().contains("rename"), "{}", d.error());
            }
        }
    }

    #[test]
    fn sub_sheet_is_refused_with_its_root() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[("a", "x/mid.kicad_sch")], "")
            .write("main.kicad_pro", "{}");
        d.sheet("x/mid.kicad_sch", &[("b", "../psu.kicad_sch")], "");
        d.sheet("psu.kicad_sch", &[], "");
        let e = schematic_root(&d.path("psu.kicad_sch"))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("psu.kicad_sch") && e.contains("main.kicad_sch"),
            "{e}"
        );
        // The root itself, and a schematic no project uses, are fine.
        for name in ["main.kicad_sch", "other.kicad_sch"] {
            d.sheet("other.kicad_sch", &[], "");
            assert_eq!(schematic_root(&d.path(name)).unwrap(), d.path(name));
        }
        // It is still found when another sheet of the project is missing.
        fs::remove_file(d.path("other.kicad_sch")).unwrap();
        d.sheet(
            "main.kicad_sch",
            &[("z", "gone.kicad_sch"), ("a", "psu.kicad_sch")],
            "",
        );
        assert!(schematic_root(&d.path("psu.kicad_sch")).is_err());
    }

    #[test]
    fn project_file_opens_its_schematic() {
        let d = Design::new();
        d.write("main.kicad_pro", "{}")
            .sheet("main.kicad_sch", &[], "");
        for name in ["main.kicad_pro", "main.kicad_sch"] {
            assert_eq!(
                schematic_root(&d.path(name)).unwrap(),
                d.path("main.kicad_sch")
            );
        }
        d.write("board only.kicad_pro", "{}");
        let e = schematic_root(&d.path("board only.kicad_pro"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("board only.kicad_sch"), "{e}");
    }

    #[test]
    fn every_top_level_sheet_is_read() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[], &symbol("s", 1, &[(ROOT, "R1")]));
        d.sheet(
            "two.kicad_sch",
            &[],
            &symbol("t", 1, &[("/id two.kicad_sch", "R2")]),
        );
        d.write(
            "main.kicad_pro",
            r#"{"schematic": {"top_level_sheets": [
                {"filename": "main.kicad_sch"}, {"filename": "two.kicad_sch"}]}}"#,
        );
        let t = d.read().unwrap();
        assert_eq!(t.files, [d.path("main.kicad_sch"), d.path("two.kicad_sch")]);
        assert_eq!(t.designators["/"], names(&["R1", "R2"]));
        let e = schematic_root(&d.path("two.kicad_sch"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("main.kicad_sch"), "{e}");
        d.write("main.kicad_pro", "{");
        assert!(d.error().contains("main.kicad_pro"));
    }

    #[test]
    fn duplicate_designators_are_named_with_their_sheets() {
        let d = Design::new();
        d.sheet(
            "main.kicad_sch",
            &[("a", "x.kicad_sch")],
            &symbol("s", 1, &[(ROOT, "R1")]),
        );
        let place = format!("{ROOT}/a");
        d.sheet("x.kicad_sch", &[], &symbol("t", 1, &[(&place, "R1")]));
        let e = d.error();
        assert!(e.contains("R1") && e.contains("/name a/"), "{e}");
        // Two units of one part are not duplicates.
        d.sheet("x.kicad_sch", &[], &symbol("t", 2, &[(&place, "R1")]));
        assert!(d.read().is_ok());
        // KiCad takes units from different symbols too, as one of its demos has.
        let other = symbol("t", 2, &[(&place, "R1")]).replace("L:R", "L:C");
        d.sheet("x.kicad_sch", &[], &other);
        let units = &d.read().unwrap().units["R1"];
        assert_eq!((&*units[&1].symbol, &*units[&2].symbol), ("L:R", "L:C"));
    }

    #[test]
    fn unnumbered_parts_are_named_with_their_sheet() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[], &symbol("s", 1, &[(ROOT, "R?")]));
        let e = d.error();
        assert!(e.contains("R?") && e.contains("main.kicad_sch"), "{e}");
    }

    #[test]
    fn power_symbols_are_not_parts() {
        let d = Design::new();
        let power = symbol("s", 1, &[(ROOT, "#PWR01")]);
        d.sheet("main.kicad_sch", &[], &power.repeat(2));
        d.power_library();
        let t = d.read().unwrap();
        assert!(t.designators["/"].is_empty() && t.hidden_parts.is_empty());
        // Old power symbols have one power pin and no mark.
        let old = |pins: &str| {
            d.sheet("main.kicad_sch", &[], &power);
            let text = fs::read_to_string(d.path("main.kicad_sch")).unwrap();
            let library = format!(r#"(symbol "L:R" (symbol "R_1_1" {pins}))"#);
            d.write("main.kicad_sch", &text.replace(r#"(symbol "x")"#, &library));
            d.read().unwrap().hidden_parts.len()
        };
        assert_eq!(old("(pin power_in line)"), 0);
        assert_eq!(old("(pin passive line)"), 1);
        assert_eq!(old("(pin power_in line) (pin power_in line)"), 1);
        // The number alone does not make a power symbol.
        d.sheet("main.kicad_sch", &[], &power);
        let t = d.read().unwrap();
        assert!(t.hidden_parts["#PWR01"].contains("main.kicad_sch"));
    }

    #[test]
    fn designators_come_from_older_files_too() {
        // KiCad 6 keeps them all in the root sheet, without the root's id.
        let d = Design::new();
        d.sheet(
            "x.kicad_sch",
            &[],
            r#"(symbol (lib_id "L:R") (uuid "s") (property "Reference" "R99"))"#,
        );
        d.sheet(
            "main.kicad_sch",
            &[("a", "x.kicad_sch")],
            r#"(symbol_instances (path "/a/s" (reference "R7") (unit 1)))"#,
        );
        assert_eq!(d.read().unwrap().designators["/a/"], names(&["R7"]));
        // With no record at all, the symbol's own field is used.
        d.sheet("main.kicad_sch", &[("a", "x.kicad_sch")], "");
        assert_eq!(d.read().unwrap().designators["/a/"], names(&["R99"]));
    }

    /// Variant, part, and the settings that are not what they are in the base.
    fn variants(t: &SheetTree) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (part, units) in &t.units {
            for unit in units.values() {
                for (name, v) in &unit.variants {
                    let mut what = Vec::new();
                    if v.settings.fitted != unit.settings.fitted {
                        what.push(format!("fitted {}", v.settings.fitted));
                    }
                    if v.settings.on_board != unit.settings.on_board {
                        what.push(format!("on board {}", v.settings.on_board));
                    }
                    what.extend(v.fields.iter().map(|(f, text)| format!("{f} {text}")));
                    out.push((name.clone(), format!("{part}: {}", what.join(", "))));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn variants_are_read_from_the_files() {
        let d = Design::new();
        let extra = r#"(variant (name "Value") (field (name "Value") (value "2k")))
            (variant (name "Off") (on_board no)) (variant (name "Dnp") (dnp yes))"#;
        let r = symbol("s", 1, &[(ROOT, "R1")])
            .replace("(unit 1)))))", &format!("(unit 1) {extra}))))"));
        assert!(r.contains("Dnp"));
        d.sheet("main.kicad_sch", &[], &r);
        d.write(
            "main.kicad_pro",
            r#"{"schematic": {"variants": [{"name": "Unused"}]}}"#,
        );
        let t = d.read().unwrap();
        assert_eq!(t.variants, names(&["Dnp", "Off", "Unused", "Value"]));
        let expected = [
            ("Dnp", "R1: fitted false"),
            ("Off", "R1: on board false"),
            ("Value", "R1: Value 2k"),
        ];
        assert_eq!(variants(&t), expected.map(|(a, b)| (a.into(), b.into())));
    }

    #[test]
    fn a_sheet_can_have_variants_too() {
        // The sheet is off the board in the base design. NoPsu does not fit it,
        // and OnBoard puts it back.
        let d = Design::new();
        d.sheet("main.kicad_sch", &[("a", "x.kicad_sch")], "");
        let main = fs::read_to_string(d.path("main.kicad_sch"))
            .unwrap()
            .replace(
                r#"(sheet (uuid "a")"#,
                r#"(sheet (uuid "a") (on_board no) (instances (project "main"
            (path "/id main.kicad_sch" (page "2") (variant (name "NoPsu") (dnp yes))
            (variant (name "OnBoard") (on_board yes)))))"#,
            );
        d.write("main.kicad_sch", &main);
        d.sheet(
            "x.kicad_sch",
            &[],
            &symbol("t", 1, &[(&format!("{ROOT}/a"), "R1")]),
        );
        let t = d.read().unwrap();
        assert!(!t.units["R1"][&1].settings.on_board);
        let expected = [
            ("NoPsu", "R1: fitted false"),
            ("OnBoard", "R1: on board true"),
        ];
        assert_eq!(variants(&t), expected.map(|(a, b)| (a.into(), b.into())));
    }

    #[test]
    fn every_unit_is_read() {
        let d = Design::new();
        let a = symbol("s", 1, &[(ROOT, "U1")]);
        let b = symbol("t", 2, &[(ROOT, "U1")]).replace(
            "(property",
            r#"(dnp yes) (exclude_from_sim yes) (in_bom no) (in_pos_files no)
            (property private "Note" "x") (property "MPN" "Z") (property"#,
        );
        d.sheet("main.kicad_sch", &[], &(a + &b));
        let units = &d.read().unwrap().units["U1"];
        assert_eq!(units[&1].settings, Settings::default());
        let b = &units[&2];
        let on = (
            b.settings.fitted,
            b.settings.in_sim,
            b.settings.in_bom,
            b.settings.in_pos_files,
        );
        assert_eq!(on, (false, false, false, false));
        assert_eq!((&*b.fields["Note"], &*b.fields["MPN"]), ("x", "Z"));
        assert!(!b.fields.contains_key("Reference"));
        assert_eq!(
            [1, 2, 26, 27, 52, 53].map(unit_letters),
            ["A", "B", "Z", "AA", "AZ", "BA"]
        );
    }

    #[test]
    fn what_text_can_refer_to_is_read() {
        let d = Design::new();
        d.sheet(
            "main.kicad_sch",
            &[("a", "x.kicad_sch")],
            r#"(title_block (title "T") (rev "2") (comment 1 "c"))"#,
        );
        d.write(
            "main.kicad_pro",
            r#"{"text_variables": {"RV": "a", "N": 1}}"#,
        );
        let r = symbol("s", 1, &[(&format!("{ROOT}/a"), "R1")]).replace(
            "(property",
            r#"(property "A" "1") (property private "A" "2") (property"#,
        );
        d.sheet(
            "x.kicad_sch",
            &[],
            &format!(r#"(title_block (title "sub")) {r}"#),
        );
        let t = d.read().unwrap();
        assert_eq!(t.variables, [("RV".to_string(), "a".to_string())].into());
        let unit = &t.units["R1"][&1];
        let texts = ["TITLE", "REVISION", "COMMENT1", "SHEETNAME", "SHEETPATH"];
        let texts = texts.map(|n| unit.scope.find(n).next().unwrap().1);
        assert_eq!(texts, ["sub", "2", "c", "name a", "/name a/"]);
        let twice = [("A".to_string(), vec!["1".to_string(), "2".to_string()])];
        assert_eq!(unit.repeated, twice);
    }

    #[test]
    fn labels_and_power_names_are_read() {
        let d = Design::new();
        let power = symbol("s", 1, &[(ROOT, "#PWR01")])
            .replace("(property", r#"(property "Value" "VDD") (property"#);
        let symbols =
            format!(r#"(label "A") (global_label "Net-(B)") (hierarchical_label "C") {power}"#);
        d.sheet("main.kicad_sch", &[], &symbols);
        d.power_library();
        assert_eq!(
            d.read().unwrap().labels,
            names(&["A", "C", "Net-(B)", "VDD"])
        );
    }

    #[test]
    fn a_byte_order_mark_is_refused_as_kicad_does() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[], "");
        let text = fs::read_to_string(d.path("main.kicad_sch")).unwrap();
        d.write("main.kicad_sch", &format!("\u{feff}{text}"));
        assert!(d.error().contains("byte order mark"), "{}", d.error());
    }

    #[test]
    fn a_sheet_used_from_a_folder_above_is_found() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[("a", "x/y/psu.kicad_sch")], "")
            .write("main.kicad_pro", "{}");
        d.sheet("x/y/psu.kicad_sch", &[], "");
        d.sheet("x/y/other.kicad_sch", &[], "");
        let found = |name: &str| larger_design(&d.path(name));
        assert_eq!(found("x/y/psu.kicad_sch"), Some(d.path("main.kicad_sch")));
        assert_eq!(found("x/y/other.kicad_sch"), None);
        assert_eq!(found("main.kicad_sch"), None);
        // It can still be opened. The nearest project ends the search.
        assert!(schematic_root(&d.path("x/y/psu.kicad_sch")).is_ok());
        d.write("x/near.kicad_pro", "{}");
        assert_eq!(found("x/y/psu.kicad_sch"), None);
    }

    #[test]
    fn too_deep_is_an_error() {
        let d = Design::new();
        for i in 0..70 {
            let name = if i == 0 {
                "main.kicad_sch".into()
            } else {
                format!("{i}.kicad_sch")
            };
            d.sheet(&name, &[("a", &format!("{}.kicad_sch", i + 1))], "");
        }
        d.sheet("70.kicad_sch", &[], "");
        assert!(d.error().contains("64 levels"), "{}", d.error());
    }

    #[test]
    fn too_many_uses_is_an_error() {
        // Ten uses of each sheet in the next: a few small files, 10^9 sheets.
        let d = Design::new();
        for i in 0..9 {
            let name = if i == 0 {
                "main.kicad_sch".into()
            } else {
                format!("{i}.kicad_sch")
            };
            let next = format!("{}.kicad_sch", i + 1);
            let ids: Vec<String> = (0..10).map(|n| n.to_string()).collect();
            let subs: Vec<Sub> = ids.iter().map(|id| (id.as_str(), next.as_str())).collect();
            d.sheet(&name, &subs, "");
        }
        d.sheet("9.kicad_sch", &[], "");
        assert!(d.error().contains("over 20000 sheets"), "{}", d.error());
    }

    #[test]
    fn a_few_files_that_stand_for_millions_of_parts_are_refused_at_once() {
        // Under the limit for sheets, but each of 1111 sheets holds 1000 symbols.
        let d = Design::new();
        let ids: Vec<String> = (0..10).map(|n| n.to_string()).collect();
        let many: String = (0..1000)
            .map(|n| symbol(&format!("s{n}"), 1, &[(ROOT, &format!("R{n}"))]))
            .collect();
        for (name, next) in [("main", "1"), ("1", "2"), ("2", "3")] {
            let next = format!("{next}.kicad_sch");
            let subs: Vec<Sub> = ids.iter().map(|id| (id.as_str(), next.as_str())).collect();
            d.sheet(&format!("{name}.kicad_sch"), &subs, &many);
        }
        d.sheet("3.kicad_sch", &[], &many);
        let root = d.path("main.kicad_sch");
        let mut walk = Walk::new(Opener::new(&root));
        assert!(walk.measure(&root, &mut Vec::new()).is_err());
        // It stops with only the four files read and not one part built.
        assert_eq!(walk.files.len(), 4);
        assert!(walk.units.is_empty() && walk.placed.is_empty() && walk.paths.is_empty());
        assert!(d.error().contains("over 200000 symbols"), "{}", d.error());

        // One long private field, which KiCad would not even show, does the same.
        let long = symbol("s", 1, &[(ROOT, "R1")]).replace(
            "(property",
            &format!(
                r#"(property private "P" "{}") (property"#,
                "x".repeat(1_000_000)
            ),
        );
        d.sheet("3.kicad_sch", &[], &long);
        for (name, next) in [("main", "1"), ("1", "2"), ("2", "3")] {
            let next = format!("{next}.kicad_sch");
            let subs: Vec<Sub> = ids.iter().map(|id| (id.as_str(), next.as_str())).collect();
            d.sheet(&format!("{name}.kicad_sch"), &subs, "");
        }
        assert!(d.error().contains("MB of text"), "{}", d.error());
    }

    #[test]
    fn the_other_properties_of_a_sheet_count() {
        // Three megabytes on a sheet symbol that is used 100 times.
        let d = Design::new();
        let ids: Vec<String> = (0..10).map(|n| n.to_string()).collect();
        for (name, next) in [("main", "1"), ("1", "2"), ("2", "3")] {
            let next = format!("{next}.kicad_sch");
            let subs: Vec<Sub> = ids.iter().map(|id| (id.as_str(), next.as_str())).collect();
            d.sheet(&format!("{name}.kicad_sch"), &subs, "");
        }
        d.sheet("3.kicad_sch", &[], "");
        assert!(d.read().is_ok());
        let file = fs::read_to_string(d.path("2.kicad_sch")).unwrap();
        let one = format!(r#"(property "X" "{}")"#, "x".repeat(1_000_000));
        let more = format!("{one}{one}{one} (property ");
        d.write("2.kicad_sch", &file.replacen("(property ", &more, 1));
        assert!(d.error().contains("MB of text"), "{}", d.error());
    }

    #[test]
    fn text_that_calculates_or_names_files_is_known() {
        let d = Design::new();
        let known = |d: &Design| {
            let tree = d.read().unwrap();
            (tree.calculates, tree.uses_file_names)
        };
        let r = |value: &str| {
            symbol("s", 1, &[(ROOT, "R1")]).replace(
                "(property",
                &format!(r#"(property "X" "{value}") (property"#),
            )
        };
        for (text, want) in [
            ("a", (false, false)),
            ("@{1+1}", (true, false)),
            ("${FILENAME}", (false, true)),
            ("@{upper(${FILENAME})}", (true, true)),
        ] {
            d.write("main.kicad_pro", "{}");
            d.sheet("main.kicad_sch", &[], &r(text));
            assert_eq!(known(&d), want, "{text}");
            d.sheet("main.kicad_sch", &[], &format!(r#"(label "{text}")"#));
            assert_eq!(known(&d), want, "{text}");
            d.sheet("main.kicad_sch", &[], "");
            let project = serde_json::json!({ "text_variables": { "A": text } });
            d.write("main.kicad_pro", &project.to_string());
            assert_eq!(known(&d), want, "{text}");
        }
    }

    #[test]
    fn only_plainly_written_files_are_read() {
        for text in [
            r#"(a "b" c 1.5 -2 "d # e | \" (" "" ab_c) "#,
            "(a\n\t(b \"\"))\r\n",
        ] {
            assert!(is_plainly_written(text.as_bytes()), "{text}");
        }
        // KiCad reads each of these in another way than etchy, or might.
        for text in [
            "# a comment",
            "(a)\n  # a comment (\n",
            "(a b#) (sheet)",
            r#"(a b"c) (sheet "x")"#,
            r#"(a "b"c)"#,
            r#"(a "b""c")"#,
            "(a |b c|)",
            "(a\u{c}b)",
            "(a \"b\0\")",
            "(a \"b",
        ] {
            assert!(!is_plainly_written(text.as_bytes()), "{text}");
        }
        let d = Design::new();
        d.sheet("main.kicad_sch", &[], r#"(text a#) (sheet (uuid "s"))"#);
        assert!(d.error().contains("the way KiCad writes"), "{}", d.error());
    }

    #[test]
    fn the_format_is_said_once_and_first() {
        let d = Design::new();
        d.sheet("main.kicad_sch", &[], "");
        let good = fs::read_to_string(d.path("main.kicad_sch")).unwrap();
        assert!(d.read().is_ok());
        for version in ["20200310", "20211122"] {
            d.write("main.kicad_sch", &good.replace("20250114", version));
            assert!(d.error().contains("before KiCad 6"), "{}", d.error());
        }
        d.write("main.kicad_sch", &good.replace("20250114", "20211123"));
        assert!(d.read().is_ok());
        let first = "(version 20250114)";
        for other in [
            "",
            "(generator x) (version 20250114)",
            "(version 20250114) (version 20200310)",
            "(version 020250114)",
            "(version +20250114)",
            "(version \"20250114\")",
            "(version 20250114 1)",
            "(version 2.0250114e7)",
        ] {
            d.write("main.kicad_sch", &good.replace(first, other));
            assert!(
                d.error().contains("its file format"),
                "{other}: {}",
                d.error()
            );
        }
    }

    #[test]
    fn a_large_title_block_is_not_copied_for_every_sheet() {
        // 10,000 sheets below a title of a megabyte: ten gigabytes, if copied.
        let d = Design::new();
        let ids: Vec<String> = (0..100).map(|n| n.to_string()).collect();
        let subs =
            |next: &'static str| -> Vec<Sub> { ids.iter().map(|id| (id.as_str(), next)).collect() };
        let title = format!(r#"(title_block (title "{}"))"#, "x".repeat(1_000_000));
        d.sheet("main.kicad_sch", &subs("a.kicad_sch"), &title);
        d.sheet("a.kicad_sch", &subs("b.kicad_sch"), "");
        let r = symbol("s", 1, &[]).replace("R99", "#X1");
        d.sheet("b.kicad_sch", &[], &r);
        let started = std::time::Instant::now();
        assert_eq!(d.read().unwrap().paths.len(), 10_101);
        assert!(started.elapsed().as_secs() < 20);

        // Every symbol finds the one title, through the sheets above it.
        let place = |a: &str| format!("{ROOT}/{a}");
        let r = symbol("s", 1, &[(&place("0"), "R1"), (&place("1"), "R2")]);
        d.sheet("main.kicad_sch", &subs("a.kicad_sch")[..2], &title);
        d.sheet("a.kicad_sch", &[], &r);
        let t = d.read().unwrap();
        let titles = ["R1", "R2"].map(|r| t.units[r][&1].scope.find("title").next().unwrap().1);
        assert_eq!(titles[0].len(), 1_000_000);
        assert!(std::ptr::eq(titles[0], titles[1]));
    }

    #[test]
    fn long_part_numbers_are_refused() {
        let d = Design::new();
        let long = "R".repeat(1001);
        let fields = r#"(property "Reference" "R1")"#;
        for symbols in [
            symbol("s", 1, &[(ROOT, &long)]),
            symbol("s", 1, &[(ROOT, "R1")]).replace("R99", &long),
            format!(
                r#"(symbol (lib_id "L:R") (uuid "s") {fields})
                (symbol_instances (path "/s" (reference "{long}") (unit 1)))"#
            ),
        ] {
            d.sheet("main.kicad_sch", &[], &symbols);
            assert!(d.error().contains("over 1000 characters"), "{}", d.error());
        }
        // One of just that length is counted for every use of its sheet: 300 bytes
        // of a file, used 10,000 times with 100 symbols, would be a gigabyte.
        let ids: Vec<String> = (0..100).map(|n| n.to_string()).collect();
        let use_100 = |next: &str| -> Vec<(String, String)> {
            ids.iter()
                .map(|id| (id.clone(), next.to_string()))
                .collect()
        };
        let long = "R".repeat(1000);
        let many: String = (0..19)
            .map(|n| symbol(&format!("s{n}"), 1, &[(ROOT, &long)]))
            .collect();
        for (name, next, symbols) in [("main", "a.kicad_sch", ""), ("a", "b.kicad_sch", "")] {
            let subs = use_100(next);
            let subs: Vec<Sub> = subs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
            d.sheet(&format!("{name}.kicad_sch"), &subs, symbols);
        }
        d.sheet("b.kicad_sch", &[], &many);
        assert!(d.error().contains("MB of text"), "{}", d.error());
    }

    #[test]
    fn a_sheet_with_two_file_names_or_one_id_twice_is_refused() {
        let d = Design::new();
        d.sheet("x.kicad_sch", &[], "");
        for other in ["Sheetfile", "Sheet file", "SHEETFILE", "sheet File"] {
            for text in ["x.kicad_sch", "//server/share/x.kicad_sch"] {
                for private in ["", "private "] {
                    d.sheet("main.kicad_sch", &[("a", "x.kicad_sch")], "");
                    let main = fs::read_to_string(d.path("main.kicad_sch")).unwrap();
                    let more =
                        format!(r#"(property {private}"{other}" "{text}") (property "Sheetname""#);
                    d.write(
                        "main.kicad_sch",
                        &main.replace(r#"(property "Sheetname""#, &more),
                    );
                    assert!(
                        d.error().contains("two file names"),
                        "{other} {}",
                        d.error()
                    );
                }
            }
        }
        d.sheet(
            "main.kicad_sch",
            &[("a", "x.kicad_sch"), ("a", "x.kicad_sch")],
            "",
        );
        assert!(
            d.error().contains("two sheets with the id a"),
            "{}",
            d.error()
        );
    }

    #[test]
    fn a_sheet_on_another_computer_is_refused_before_it_is_touched() {
        let d = Design::new();
        for name in [
            "//server/share/x.kicad_sch",
            r"\\\\server\\share\\x.kicad_sch",
        ] {
            d.sheet("main.kicad_sch", &[("a", name)], "");
            let e = d.error();
            assert!(
                e.contains("not a plain path") && e.contains("main.kicad_sch"),
                "{e}"
            );
        }
        d.sheet("main.kicad_sch", &[], "");
        for name in [
            "//server/share/x.kicad_sch",
            r"\\\\server\\share\\x.kicad_sch",
        ] {
            let project =
                format!(r#"{{"schematic": {{"top_level_sheets": [{{"filename": "{name}"}}]}}}}"#);
            d.write("main.kicad_pro", &project);
            assert!(d.error().contains("not a plain path"), "{}", d.error());
        }
    }

    #[test]
    fn other_files_are_refused_by_name() {
        let d = Design::new();
        for text in [
            "(kicad_pcb (version 20240108))",
            "EESchema Schematic File Version 4",
            "",
        ] {
            d.write("main.kicad_sch", text);
            assert!(d.error().contains("main.kicad_sch"), "{}", d.error());
        }
        // A symbol or sheet without its id could not be checked.
        d.sheet(
            "main.kicad_sch",
            &[],
            r#"(symbol (lib_id "L:R") (property "Reference" "R1"))"#,
        );
        assert!(d.error().contains("main.kicad_sch"));
    }
}
