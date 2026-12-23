//! Following a schematic's sheets in the files themselves.
//!
//! KiCad reports success when a sheet's file is missing or when two parts have
//! the same designator, and leaves parts out. So etchy reads which sheets and
//! parts there should be, and compares KiCad's answer with that.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use etchy_kicad::{parse_tree, Limits, Node};

use crate::ConvertError;

const MAX_LEVELS: usize = 64;
const MAX_SHEETS: usize = 20_000;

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
    /// The newest file format in the set.
    pub format_version: u64,
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Design(what))
}

/// Reads `root` and every sheet below it. Any sheet that can't be read is an
/// error, as are parts that KiCad would drop: those with the same designator and
/// those not numbered yet.
pub fn read_sheets(root: &Path) -> Result<SheetTree, ConvertError> {
    let root = tidy(root)?;
    let mut walk = Walk::default();
    for top in top_level_sheets(&root)? {
        let file = walk.file(&top)?;
        let place = Place {
            id_path: format!("/{}", file.uuid),
            path: "/".into(),
            shown: "/".into(),
        };
        walk.sheet(&top, file, place, &mut Vec::new())?;
    }
    walk.finish()
}

/// The root schematic for a `.kicad_sch` or `.kicad_pro` file. A sheet that
/// belongs to a project beside it is refused, naming the file to open instead.
pub fn schematic_root(path: &Path) -> Result<PathBuf, ConvertError> {
    let path = tidy(path)?;
    if has_extension(&path, "kicad_pro") {
        let root = path.with_extension("kicad_sch");
        if !root.is_file() {
            return bad(format!(
                "{} has no schematic: {} does not exist",
                path.display(),
                root.display()
            ));
        }
        return Ok(root);
    }
    if path.with_extension("kicad_pro").is_file() {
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
        if uses_sheet(&root, &path) {
            return bad(format!(
                "{} is a sheet of a larger schematic; open {} instead",
                path.display(),
                root.display()
            ));
        }
    }
    Ok(path)
}

/// Whether `sheet` is below `root`. Files that can't be read are passed over:
/// they are reported when the root itself is opened.
fn uses_sheet(root: &Path, sheet: &Path) -> bool {
    let mut queue = top_level_sheets(root).unwrap_or_else(|_| vec![root.into()]);
    let mut seen: BTreeSet<PathBuf> = queue.iter().cloned().collect();
    while let Some(file) = queue.pop() {
        if file == sheet {
            return true;
        }
        for sub in read_file(&file).map(|f| f.subs).unwrap_or_default() {
            if let Ok(next) = sheet_file(&file, &sub) {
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
fn top_level_sheets(root: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    let mut sheets = vec![root.to_path_buf()];
    let Some(project) = read_project(root)? else {
        return Ok(sheets);
    };
    let listed = project["schematic"]["top_level_sheets"].as_array();
    for sheet in listed.into_iter().flatten() {
        if let Some(name) = sheet["filename"].as_str() {
            let file = tidy(&root.with_file_name("").join(name))?;
            if !sheets.contains(&file) {
                sheets.push(file);
            }
        }
    }
    Ok(sheets)
}

/// The project file beside the root, if there is one.
fn read_project(root: &Path) -> Result<Option<serde_json::Value>, ConvertError> {
    let path = root.with_extension("kicad_pro");
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read(&path).map_err(|e| ConvertError::file(&path, e))?;
    match serde_json::from_slice(&text) {
        Ok(json) => Ok(Some(json)),
        Err(e) => bad(format!("{} can't be read: {e}", path.display())),
    }
}

/// An absolute path without `.` and `..`, so one file always has one path.
fn tidy(path: &Path) -> Result<PathBuf, ConvertError> {
    let full = std::path::absolute(path).map_err(|e| ConvertError::file(path, e))?;
    let mut out = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    Ok(out)
}

/// The file a sheet symbol points to. KiCad looks from the folder of the file
/// that holds the sheet symbol.
fn sheet_file(parent: &Path, sub: &Sub) -> Result<PathBuf, ConvertError> {
    let file = tidy(&parent.with_file_name("").join(&sub.file))?;
    if file.is_file() {
        return Ok(file);
    }
    let within = format!("sheet \"{}\" in {}", sub.name, parent.display());
    if let Some(start) = sub.file.find("${") {
        let end = sub.file[start..]
            .find('}')
            .map_or(sub.file.len(), |e| start + e + 1);
        return bad(format!(
            "{within} uses the variable {}, which KiCad does not fill in here; \
             give the sheet's file as a plain path",
            &sub.file[start..end]
        ));
    }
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
}

#[derive(Default)]
struct Walk {
    files: Vec<PathBuf>,
    read: BTreeMap<PathBuf, Rc<SheetFile>>,
    paths: BTreeMap<String, PathBuf>,
    designators: BTreeMap<String, BTreeSet<String>>,
    sheets: usize,
    /// Designators from the root of a KiCad 6 schematic, by symbol path.
    root_instances: BTreeMap<String, (String, u64)>,
    /// For each designator, the library symbol, unit and sheet of each symbol.
    placed: BTreeMap<String, Vec<(String, u64, String)>>,
    unnumbered: BTreeSet<String>,
}

impl Walk {
    fn file(&mut self, path: &Path) -> Result<Rc<SheetFile>, ConvertError> {
        if let Some(file) = self.read.get(path) {
            return Ok(file.clone());
        }
        let file = Rc::new(read_file(path)?);
        self.files.push(path.into());
        self.read.insert(path.into(), file.clone());
        Ok(file)
    }

    fn sheet(
        &mut self,
        path: &Path,
        file: Rc<SheetFile>,
        place: Place,
        above: &mut Vec<PathBuf>,
    ) -> Result<(), ConvertError> {
        self.sheets += 1;
        if self.sheets > MAX_SHEETS {
            return bad(format!("the schematic has over {MAX_SHEETS} sheets"));
        }
        if above.len() >= MAX_LEVELS {
            return bad(format!(
                "sheets are nested over {MAX_LEVELS} levels deep, at {}",
                path.display()
            ));
        }
        if above.is_empty() {
            self.root_instances.clone_from(&file.root_instances);
        }
        self.paths
            .entry(place.path.clone())
            .or_insert_with(|| path.into());
        for symbol in &file.symbols {
            self.symbol(symbol, &place, path);
        }

        above.push(path.into());
        for sub in &file.subs {
            let next = sheet_file(path, sub)?;
            if above.contains(&next) {
                return bad(format!("{} contains itself", next.display()));
            }
            let sub_file = self.file(&next)?;
            let place = Place {
                id_path: format!("{}/{}", place.id_path, sub.uuid),
                path: format!("{}{}/", place.path, sub.uuid),
                shown: format!("{}{}/", place.shown, sub.name),
            };
            self.sheet(&next, sub_file, place, above)?;
        }
        above.pop();
        Ok(())
    }

    fn symbol(&mut self, symbol: &Symbol, place: &Place, file: &Path) {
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
        if reference.starts_with('#') {
            return;
        }
        let shown = format!("sheet {} ({})", place.shown, file.display());
        if reference.is_empty() || reference.ends_with('?') {
            self.unnumbered.insert(format!("{reference} on {shown}"));
        }
        on_sheet.insert(reference.clone());
        let placed = self.placed.entry(reference).or_default();
        placed.push((symbol.library.clone(), unit, shown));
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
            let units: BTreeSet<u64> = symbols.iter().map(|(_, unit, _)| *unit).collect();
            let libraries: BTreeSet<&String> = symbols.iter().map(|(lib, ..)| lib).collect();
            if units.len() < symbols.len() || libraries.len() > 1 {
                let sheets: BTreeSet<&str> = symbols.iter().map(|(.., s)| s.as_str()).collect();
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
        Ok(SheetTree {
            files: self.files,
            paths: self.paths,
            designators,
            format_version: self.read.values().map(|f| f.version).max().unwrap_or(0),
        })
    }
}

/// What one `.kicad_sch` file holds, as far as it matters here.
struct SheetFile {
    version: u64,
    uuid: String,
    symbols: Vec<Symbol>,
    subs: Vec<Sub>,
    root_instances: BTreeMap<String, (String, u64)>,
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
}

struct Sub {
    uuid: String,
    name: String,
    file: String,
}

fn read_file(path: &Path) -> Result<SheetFile, ConvertError> {
    let bytes = fs::read(path).map_err(|e| ConvertError::file(path, e))?;
    let wrong = |what: &str| ConvertError::Design(format!("{} {what}", path.display()));
    if bytes.starts_with(b"EESchema") {
        return Err(wrong(
            "is from KiCad 5 or earlier; open and save it in a newer KiCad first",
        ));
    }
    let root =
        parse_tree(&bytes, Limits::default()).map_err(|e| wrong(&format!("can't be read: {e}")))?;
    if head(&root) != Some("kicad_sch") {
        return Err(wrong("is not a KiCad schematic"));
    }

    let mut file = SheetFile {
        version: number(&root, "version").ok_or_else(|| wrong("does not say its file format"))?,
        uuid: value(&root, "uuid").unwrap_or_default().into(),
        symbols: vec![],
        subs: vec![],
        root_instances: BTreeMap::new(),
    };
    for node in root.as_list().unwrap_or_default() {
        match head(node) {
            Some("symbol") => {
                let uuid = value(node, "uuid").ok_or_else(|| wrong("has a symbol with no id"))?;
                let mut instances = BTreeMap::new();
                for project in lists(node, "instances").flat_map(|n| lists(n, "project")) {
                    instances.extend(lists(project, "path").filter_map(instance));
                }
                file.symbols.push(Symbol {
                    uuid: uuid.into(),
                    library: value(node, "lib_id").unwrap_or_default().into(),
                    reference: property(node, "Reference").unwrap_or_default().into(),
                    unit: number(node, "unit").unwrap_or(1),
                    instances,
                });
            }
            Some("sheet") => {
                let uuid = value(node, "uuid").ok_or_else(|| wrong("has a sheet with no id"))?;
                // KiCad 6 wrote these two names with a space.
                let either = |a: &str, b: &str| property(node, a).or_else(|| property(node, b));
                let sub = either("Sheetfile", "Sheet file")
                    .ok_or_else(|| wrong("has a sheet with no file name"))?;
                file.subs.push(Sub {
                    uuid: uuid.into(),
                    name: either("Sheetname", "Sheet name").unwrap_or_default().into(),
                    file: sub.into(),
                });
            }
            Some("symbol_instances") => {
                file.root_instances = lists(node, "path").filter_map(instance).collect();
            }
            _ => {}
        }
    }
    Ok(file)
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

fn head(node: &Node) -> Option<&str> {
    node.as_list()?.first()?.as_atom()
}

/// The lists directly inside `node` that start with `name`.
fn lists<'a>(node: &'a Node, name: &'a str) -> impl Iterator<Item = &'a Node> {
    let children = node.as_list().unwrap_or_default().iter();
    children.filter(move |n| head(n) == Some(name))
}

/// `b` from `(name b)` directly inside `node`.
fn value<'a>(node: &'a Node, name: &'a str) -> Option<&'a str> {
    lists(node, name).next()?.as_list()?.get(1)?.text()
}

fn number(node: &Node, name: &str) -> Option<u64> {
    value(node, name)?.parse().ok()
}

/// `b` from `(property "name" "b" ...)` directly inside `node`.
fn property<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    let mut texts = lists(node, "property").filter_map(|p| {
        let p = p.as_list()?;
        Some((p.get(1)?.text()?, p.get(2)?.text()?))
    });
    texts.find(|(n, _)| *n == name).map(|(_, text)| text)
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
        // KiCad's command line does not fill in any variable here, not even its
        // own KIPRJMOD, and leaves the sheet out without a word.
        for file in ["${LIB}/x.kicad_sch", "${KIPRJMOD}/x.kicad_sch"] {
            d.sheet("main.kicad_sch", &[("a", file)], "");
            d.sheet("x.kicad_sch", &[], "");
            let e = d.error();
            assert!(e.contains(&file[..file.find('/').unwrap()]), "{e}");
            assert!(e.contains("main.kicad_sch"), "{e}");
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
        // Two different symbols are, whatever their units.
        let other = symbol("t", 2, &[(&place, "R1")]).replace("L:R", "L:C");
        d.sheet("x.kicad_sch", &[], &other);
        assert!(d.error().contains("R1"));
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
        assert!(d.read().unwrap().designators["/"].is_empty());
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
        assert!(d.error().contains("sheets"), "{}", d.error());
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
