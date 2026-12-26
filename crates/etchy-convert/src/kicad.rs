//! One KiCad schematic to a circuit that has been checked against its files.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use etchy_circuit::{
    compare, BoardResult, Circuit, CircuitReport, Sheet, SideInfo, Warning, WarningKind,
};

use crate::altium_load::altium_files;
use crate::altium_places::{altium_places, AltiumSource};
use crate::board_nets::{beside_kicad, board_beside};
use crate::kicad_places::places;
use crate::kinds::{is_altium, same_kind};
use crate::names::{changed_name, new_key, Names, Original, FOLDER};
use crate::netlist::{major_version, read_with_hints, Hints, Netlist, MAX_NETLIST_BYTES};
use crate::opening::{tidy, Opener};
use crate::sheets::{
    has_extension, larger_design, read_sheets, schematic_root, Scope, SheetTree, Written,
};
use crate::tool::{first_words, is_inside, run_apart, Cancel, Environment, Output, Tool};
use crate::units::complete;
use crate::variables::Variables;
use crate::ConvertError;

pub(crate) const EXPORT_LIMIT: Duration = Duration::from_secs(120);

/// The versions etchy's tests run.
pub(crate) const TESTED: [u64; 2] = [9, 10];

/// The first version with design variants.
const FIRST_WITH_VARIANTS: u64 = 10;

/// The first version that calculates `@{...}` in text.
const FIRST_WITH_CALCULATIONS: u64 = 10;

/// One schematic, read and checked.
#[derive(Debug)]
pub struct Schematic {
    pub circuit: Circuit,
    /// The file as the user gave it.
    pub label: String,
    /// The tool and its version, such as `KiCad 10.0.5`.
    pub read_with: String,
    /// Every design file that decided the result, the root sheet first.
    pub files: Vec<PathBuf>,
    /// The folders those files are in, also where links lead. No program from one
    /// of them is to be run.
    pub folders: Vec<PathBuf>,
    pub warnings: Vec<Warning>,
    /// How it agrees with its boards, or why that was not checked.
    pub boards: Vec<BoardResult>,
    /// What was read, to show the changes on the sheets.
    pub source: Source,
}

/// The files of a schematic as they were when it was read.
#[derive(Clone, Debug, Default)]
pub enum Source {
    #[default]
    None,
    /// With the program that read them, which draws them too.
    Kicad(Arc<SheetTree>, Tool),
    Altium(Arc<AltiumSource>, Tool),
}

impl Schematic {
    /// Every use of every sheet, with the places of what is on it. This reads the kept
    /// files again, so it is done only when a sheet is to be shown.
    pub fn sheets(&self) -> Result<Vec<Sheet>, ConvertError> {
        match &self.source {
            Source::None => Ok(vec![]),
            // Since version 10 KiCad leaves out spaces around the name of a sheet.
            Source::Kicad(tree, tool) => {
                places(tree, &self.circuit, !tool.version.starts_with("9."))
            }
            Source::Altium(source, _) => altium_places(source),
        }
    }
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Tool(what))
}

/// Reads a `.kicad_sch` or `.kicad_pro` with KiCad. KiCad works on a copy,
/// because it writes a settings file beside whatever it opens.
pub fn load_schematic(
    path: &Path,
    tool: &Tool,
    cancel: &Cancel,
) -> Result<Schematic, ConvertError> {
    load_kicad(path, tool, &[], cancel)
}

/// The same, with the folders of the other designs that are being compared. KiCad finds
/// no program in them either.
pub(crate) fn load_kicad(
    path: &Path,
    tool: &Tool,
    forbidden: &[PathBuf],
    cancel: &Cancel,
) -> Result<Schematic, ConvertError> {
    let root = schematic_root(path)?;
    let tree = read_sheets(&root)?;
    let shown = path.display();
    if tree.designators.values().all(BTreeSet::is_empty) {
        return Err(ConvertError::Design(format!("{shown} has no parts")));
    }
    let files = files_of(&root, &tree);
    let folders = folders_of(&files);
    // Whoever chose the program may not have known every folder of the design.
    let kept_out = [folders.as_slice(), forbidden].concat();
    if is_inside(&tool.path, &kept_out) {
        return bad(format!(
            "{} is inside the design folder, so etchy will not run it",
            tool.path.display()
        ));
    }
    let tool_major = major_version(&tool.version);
    if let Some((version, file)) = &tree.saved_by {
        if major_version(version) > tool_major {
            return Err(needs_newer(version, file, tool));
        }
    }
    if let Some(name) = tree.variants.first() {
        if tool_major < Some(FIRST_WITH_VARIANTS) {
            return bad(format!(
                "{shown} has design variants, such as {name}, which {} {} can't read; \
                 use KiCad {FIRST_WITH_VARIANTS} or newer",
                tool.name, tool.version
            ));
        }
    }

    // KiCad 9 does not calculate, and writes such text as it is.
    if tool_major >= Some(FIRST_WITH_CALCULATIONS) && tree.calculates && tree.uses_file_names {
        return Err(changed_name());
    }

    let key = new_key(|key| is_in_design(key, &tree));
    let temp = tempfile::Builder::new()
        .prefix(&key)
        .rand_bytes(0)
        .tempdir()
        .map_err(|e| ConvertError::file(&env::temp_dir(), e))?;
    let copy = copy_design(&root, &tree, &key, temp.path())?;
    // A label can be a variable too, and the net then has the name it stands for.
    let (variables, none) = (Variables::new(&tree.variables), Default::default());
    let no_sheet = Scope::default();
    let mut labels = tree.labels.clone();
    for label in &tree.labels {
        labels.insert(variables.fill(label, &none, &no_sheet)?.text);
    }
    let hints = Hints {
        labels,
        names: Some(copy.names),
    };
    let output = temp.path().join("netlist.xml");
    let args = [
        "sch", "export", "netlist", "--format", "kicadxml", "--output",
    ];
    let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    args.push(output.as_os_str());
    args.push(copy.root.as_os_str());
    let most = Environment::Most;
    let out = run_apart(tool, &args, EXPORT_LIMIT, cancel, most, &kept_out)?;
    if !out.ok {
        // KiCad does not say when a file is too new for it.
        if let Some((version, file)) = &tree.saved_by {
            if version_numbers(version) > version_numbers(&tool.version) {
                return Err(needs_newer(version, file, tool));
            }
        }
        let said = first_words(&all_plain(&out, &hints)?);
        return bad(format!(
            "{} {} could not read {shown}: {said}",
            tool.name, tool.version
        ));
    }
    // The folder is new, so a file that is there was written by this run.
    let Ok(xml) = read_up_to(&output, MAX_NETLIST_BYTES as u64 + 1) else {
        let said = first_words(&all_plain(&out, &hints)?);
        return bad(format!(
            "{} {} reported success but wrote no netlist for {shown}: {said}",
            tool.name, tool.version
        ));
    };

    if cancel.is_cancelled() {
        return Err(ConvertError::Cancelled);
    }
    let netlist = read_with_hints(&xml, &hints)?;
    check(&netlist, &tree)
        .map_err(|e| ConvertError::Tool(format!("{} {} {e}", tool.name, tool.version)))?;

    let mut warnings = Vec::new();
    if !tool_major.is_some_and(|v| TESTED.contains(&v)) {
        let text = format!(
            "etchy is tested with KiCad 9 and 10, and this is {}",
            tool.version
        );
        warnings.push(Warning::new(
            WarningKind::UntestedVersion,
            &tool.version,
            text,
        ));
    }
    let said = out.stderr.lines().chain(out.stdout.lines()).map(str::trim);
    for line in said.filter(|line| !line.is_empty() && !is_about_the_computer(line)) {
        let line = hints.plain(without_time(line))?;
        let text = format!("{}: {line}", tool.name);
        warnings.push(Warning::new(WarningKind::ToolMessage, &line, text));
    }
    if let Some(larger) = larger_design(path) {
        let text = format!(
            "{shown} is a sheet of {}, so this is only a part of that schematic",
            larger.display()
        );
        let kind = WarningKind::PartOfLargerSchematic;
        warnings.push(Warning::new(kind, shown.to_string(), text));
    }
    let (circuit, more) = complete(netlist, &tree)?;
    warnings.extend(more);
    let boards = vec![beside_kicad(&root, &circuit, cancel)];
    if cancel.is_cancelled() {
        return Err(ConvertError::Cancelled);
    }

    Ok(Schematic {
        circuit,
        boards,
        label: shown.to_string(),
        read_with: format!("{} {}", tool.name, tool.version),
        files,
        folders,
        warnings,
        source: Source::Kicad(Arc::new(tree), tool.clone()),
    })
}

/// Whether text is anywhere in the design, as it is written or as it is read.
pub(crate) fn is_in_design(text: &str, tree: &SheetTree) -> bool {
    let mut files = tree.contents.values();
    let mut paths = tree.files.iter();
    files.any(|bytes| String::from_utf8_lossy(bytes).contains(text))
        || paths.any(|path| path.to_string_lossy().contains(text))
        || tree.project_text.contains(text)
}

/// What KiCad said, with the design's own names. A part of it is not enough, since
/// that could end within a name.
fn all_plain(out: &Output, hints: &Hints) -> Result<Output, ConvertError> {
    Ok(Output {
        ok: out.ok,
        stdout: hints.plain(&out.stdout)?,
        stderr: hints.plain(&out.stderr)?,
    })
}

/// A schematic's files with its project file and its board, if there are any.
fn files_of(root: &Path, tree: &SheetTree) -> Vec<PathBuf> {
    let project = tree
        .project
        .as_ref()
        .map(|_| root.with_extension("kicad_pro"));
    let board = board_beside(root);
    tree.files
        .iter()
        .cloned()
        .chain(project)
        .chain(board)
        .collect()
}

/// Every file that reading the schematic takes, without running a program.
pub fn design_files(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    if is_altium(path) {
        return altium_files(path);
    }
    let root = schematic_root(path)?;
    Ok(files_of(&root, &read_sheets(&root)?))
}

/// The folders that a design's files are in, also where links lead.
pub(crate) fn folders_of(files: &[PathBuf]) -> Vec<PathBuf> {
    let real = files.iter().filter_map(|f| fs::canonicalize(f).ok());
    let folders = files.iter().cloned().chain(real);
    let folders: BTreeSet<PathBuf> = folders
        .filter_map(|f| Some(f.parent()?.to_path_buf()))
        .collect();
    folders.into_iter().collect()
}

/// The folders of a schematic and all its sheets. No program in one of them, or
/// below, is to be run. If the design can't be read its folders are not known, and
/// then no program may be run at all.
pub fn design_folders(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    let mut files = design_files(path)?;
    files.push(tidy(path)?);
    Ok(folders_of(&files))
}

/// Whether a path is named like a schematic that etchy can open.
pub fn is_schematic(path: &Path) -> bool {
    has_extension(path, "kicad_sch") || has_extension(path, "kicad_pro") || is_altium(path)
}

/// What to say about a design file that etchy can't open yet.
pub fn not_supported_yet(path: &Path) -> Option<String> {
    let what = if has_extension(path, "pcbdoc") {
        "Altium boards"
    } else {
        return None;
    };
    Some(format!(
        "this version can't open {what} yet: {}. Export Gerbers and compare those",
        path.display()
    ))
}

/// Compares two schematics that were read with the same tool.
pub fn compare_schematics(old: &Schematic, new: &Schematic) -> Result<CircuitReport, ConvertError> {
    if let [Some(old), Some(new)] = [&old.files.first(), &new.files.first()] {
        same_kind(old, new)?;
    }
    if old.read_with != new.read_with {
        return bad(format!(
            "the old schematic was read with {} and the new one with {}; \
             both have to be read with the same version",
            old.read_with, new.read_with
        ));
    }
    let comparison = compare(&old.circuit, &new.circuit)?;
    let side = |s: &Schematic| SideInfo {
        parts: s.circuit.parts().len(),
        nets: s.circuit.nets().len(),
        variants: s.circuit.variants().len(),
        label: s.label.clone(),
        warnings: s.warnings.clone(),
        boards: s.boards.clone(),
    };
    let read_with = old.read_with.clone();
    Ok(CircuitReport::new(
        comparison,
        side(old),
        side(new),
        read_with,
    ))
}

/// KiCad starts some messages with the time, as in `12:48:41: Font ...`. Without
/// it the same design always gives the same report.
pub(crate) fn without_time(line: &str) -> &str {
    let is_time = |t: &str| t.len() == 8 && t.chars().all(|c| c.is_ascii_digit() || c == ':');
    match line.split_once(": ") {
        Some((time, rest)) if is_time(time) => rest,
        _ => line,
    }
}

/// Two messages that say nothing about the design: KiCad complains about its own
/// lock file when two copies start at once, as etchy does, and the font library
/// about a cache folder it can't write to.
pub(crate) fn is_about_the_computer(line: &str) -> bool {
    line.contains("Invalid lock file '") || line.starts_with("Fontconfig ")
}

fn needs_newer(version: &str, file: &Path, tool: &Tool) -> ConvertError {
    ConvertError::Design(format!(
        "{} was saved by KiCad {version}, and {} {} is too old to read it; \
         install KiCad {version} or newer",
        file.display(),
        tool.name,
        tool.version
    ))
}

/// `[10, 0]` from `10.0.9`. The last number does not change the file format.
fn version_numbers(text: &str) -> Vec<u64> {
    let numbers = text.split(|c: char| !c.is_ascii_digit());
    numbers.take(2).filter_map(|n| n.parse().ok()).collect()
}

struct Copied {
    root: PathBuf,
    names: Names,
}

/// The project file without the settings that name other files. A netlist needs
/// none of them, and KiCad might open what they name. `sheet` gives the name for each
/// top-level sheet.
pub(crate) fn without_paths(
    project: &serde_json::Value,
    sheet: impl Fn(&str) -> Result<String, ConvertError>,
) -> Result<Vec<u8>, ConvertError> {
    fn clear(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for name in [
                    "page_layout_descr_file",
                    "legacy_lib_dir",
                    "legacy_lib_list",
                    "workbook_filename",
                ] {
                    map.remove(name);
                }
                // The user's own names, whatever they are, are text and not files.
                map.iter_mut()
                    .filter(|(name, _)| *name != "text_variables")
                    .for_each(|(_, value)| clear(value));
            }
            serde_json::Value::Array(list) => list.iter_mut().for_each(clear),
            _ => {}
        }
    }
    let mut json = project.clone();
    clear(&mut json);
    let tops = json.pointer_mut("/schematic/top_level_sheets");
    for top in tops.and_then(|t| t.as_array_mut()).into_iter().flatten() {
        match top.get("filename").and_then(|f| f.as_str()).map(&sheet) {
            Some(name) => top["filename"] = name?.into(),
            // Not a name that etchy could check, so KiCad does not get it.
            None => *top = serde_json::Value::Null,
        }
    }
    if let Some(tops) = json
        .pointer_mut("/schematic/top_level_sheets")
        .and_then(|t| t.as_array_mut())
    {
        tops.retain(|top| !top.is_null());
    }
    Ok(json.to_string().into_bytes())
}

/// The way from the folder of `from` to `to`, for a person to read.
pub(crate) fn way_to(from: &Path, to: &Path) -> String {
    let folder = from.parent().unwrap_or(Path::new(""));
    let mut up = 0;
    let shared = folder.ancestors().find(|above| {
        let inside = to.starts_with(above);
        up += usize::from(!inside);
        inside
    });
    let down = to
        .strip_prefix(shared.unwrap_or(Path::new("")))
        .unwrap_or(to);
    let mut names = vec!["..".to_string(); up];
    names.extend(
        down.components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    names.join("/")
}

pub(crate) fn read_up_to(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Text in quotes as KiCad writes it.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Writes the properties of each sheet anew: its name, then its file, which is one of
/// etchy's own names, then the others as plain text. Nothing else that was written
/// there is kept, such as the numbers by which KiCad 6 knew a property.
fn with_sheets(bytes: &[u8], sheets: &[(&Written, String)]) -> Vec<u8> {
    let mut changes = Vec::new();
    for (written, file) in sheets {
        let own = [("Sheetname", &written.name), ("Sheetfile", file)];
        let others = written.others.iter().map(|(n, text)| (n.as_str(), text));
        let mut all = String::new();
        for (name, text) in own.into_iter().chain(others) {
            all += &format!("(property {} {} (at 0 0 0))", quoted(name), quoted(text));
        }
        let mut all = Some(all);
        for place in &written.places {
            changes.push((place, all.take().unwrap_or_default()));
        }
    }
    changes.sort_by_key(|(at, _)| at.start);
    // From start to end, so that nothing is moved twice.
    let mut out = Vec::with_capacity(bytes.len());
    let mut done = 0;
    for (at, text) in changes {
        out.extend_from_slice(&bytes[done..at.start]);
        out.extend_from_slice(text.as_bytes());
        done = at.end;
    }
    out.extend_from_slice(&bytes[done..]);
    out
}

/// Makes the copy that KiCad reads, from what etchy has read and checked. It is one
/// folder of plain files with names that etchy makes up, and no name from the design is
/// used for any of them. Where a sheet names its file, etchy's name is written instead.
/// So KiCad opens the sheets etchy has read and nothing else. Library tables are left
/// out: every sheet holds the symbols it uses, and KiCad 10 opens paths that a table
/// names.
fn copy_design(
    root: &Path,
    tree: &SheetTree,
    key: &str,
    temp: &Path,
) -> Result<Copied, ConvertError> {
    // These paths are new on each run, so a message has only the folder they are in.
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let to = temp.join(FOLDER);
    fs::create_dir(&to).map_err(failed)?;
    let own: BTreeMap<&Path, String> = (1..)
        .zip(&tree.files)
        .map(|(n, file)| (file.as_path(), Names::stem(key, n)))
        .collect();
    let stem = |file: &Path| {
        own.get(file).ok_or_else(|| {
            // Every sheet was read before, so this can't be.
            ConvertError::Design(format!("{} was not read", file.display()))
        })
    };
    let write = |name: String, bytes: Vec<u8>| fs::write(to.join(name), bytes).map_err(failed);
    for (file, bytes) in &tree.contents {
        let links = tree.links.get(file).into_iter().flatten();
        let links = links
            .map(|(written, sheet)| Ok((&**written, format!("{}.kicad_sch", stem(sheet)?))))
            .collect::<Result<Vec<_>, ConvertError>>()?;
        write(
            format!("{}.kicad_sch", stem(file)?),
            with_sheets(bytes, &links),
        )?;
    }
    let root_name = stem(root)?;
    if let Some(project) = &tree.project {
        let opener = Opener::new(root);
        let name = |name: &str| Ok(format!("{}.kicad_sch", stem(&opener.named(root, name)?)?));
        write(
            format!("{root_name}.kicad_pro"),
            without_paths(project, name)?,
        )?;
    }

    // Text can have these names, through variables such as `${FILENAME}`, and so can
    // KiCad's messages.
    let text = |name: Option<&OsStr>| name.unwrap_or_default().to_string_lossy().into_owned();
    let files = tree.files.iter().map(|file| Original {
        way: way_to(root, file),
        name: text(file.file_name()),
        stem: text(file.file_stem()),
    });
    let real = fs::canonicalize(temp).unwrap_or_else(|_| temp.into());
    Ok(Copied {
        root: to.join(format!("{root_name}.kicad_sch")),
        names: Names::new(key.into(), &[temp, &real], files.collect()),
    })
}

fn list<'a>(items: impl IntoIterator<Item = &'a String>) -> String {
    let items: Vec<&str> = items.into_iter().map(String::as_str).collect();
    items.join(", ")
}

/// Compares what KiCad returned with what the files say. The message continues
/// "KiCad 10.0.5 ...".
fn check(netlist: &Netlist, tree: &SheetTree) -> Result<(), String> {
    let listed: BTreeSet<&String> = netlist.sheets.iter().collect();
    for (path, file) in &tree.paths {
        if !listed.contains(path) {
            return Err(format!("left out the sheet {}", file.display()));
        }
    }
    if let Some(extra) = listed.into_iter().find(|s| !tree.paths.contains_key(*s)) {
        return Err(format!(
            "listed the sheet {extra}, which is not in the files"
        ));
    }

    // A part with units on several sheets is listed under only one of them, so
    // first look for each part anywhere, then see that none is where it is not.
    let parts = netlist.circuit.parts();
    for (path, designators) in &tree.designators {
        let missing: Vec<&String> = designators
            .iter()
            .filter(|d| !parts.contains_key(*d))
            .collect();
        if !missing.is_empty() {
            let file = tree.paths.get(path).map(|f| f.display().to_string());
            return Err(format!(
                "left out parts on the sheet {}: {}",
                file.unwrap_or_default(),
                list(missing)
            ));
        }
    }
    for (path, designators) in &netlist.parts_per_sheet {
        let known = tree.designators.get(path);
        let extra: Vec<&String> = designators
            .iter()
            .filter(|d| !known.is_some_and(|k| k.contains(*d)))
            .filter(|d| !tree.hidden_parts.contains_key(*d))
            .collect();
        if !extra.is_empty() {
            let file = tree.paths.get(path).map(|f| f.display().to_string());
            return Err(format!(
                "listed parts that are not on the sheet {}: {}",
                file.unwrap_or_else(|| path.clone()),
                list(extra)
            ));
        }
    }
    // Of a part made of several symbols, KiCad lists those on that one sheet.
    for (path, on_sheet) in &netlist.parts_per_sheet {
        for designator in on_sheet {
            if tree.hidden_parts.contains_key(designator) {
                continue;
            }
            let drawn = tree.symbols.get(path).and_then(|s| s.get(designator));
            let drawn = drawn.into_iter().flatten().map(|id| format!("{path}{id}"));
            if parts.get(designator).map(|p| &p.ids) != Some(&drawn.collect()) {
                return Err(format!("did not return every symbol of {designator}"));
            }
        }
    }
    if netlist.listed_nets == 0 && parts.values().any(|p| !p.pins.is_empty()) {
        // Even a pin on its own gets a net from KiCad.
        return Err("listed parts with pins but no nets".into());
    }

    let variants = netlist.circuit.variants();
    if let Some(extra) = variants.keys().find(|v| !tree.variants.contains(*v)) {
        return Err(format!(
            "listed the variant {extra}, which is not in the files"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_between_two_files_is_plain() {
        let way = |from: &str, to: &str| way_to(Path::new(from), Path::new(to));
        assert_eq!(way("/t/a/main", "/t/a/x"), "x");
        assert_eq!(way("/t/a/main", "/t/a/b/x"), "b/x");
        assert_eq!(way("/t/a/b/main", "/t/c/x"), "../../c/x");
    }

    #[test]
    fn the_properties_of_a_sheet_are_written_anew() {
        let text = r#"(sheet (property "B" "evil" (id 1)) (uuid "u") (property "Sheet file" "x"))"#;
        let place = |start: &str| {
            let at = text.find(start).unwrap();
            let end = at
                + text[at..]
                    .find(if start.contains('B') { "))" } else { ")" })
                    .unwrap();
            at..end + if start.contains('B') { 2 } else { 1 }
        };
        let written = Written {
            places: vec![place(r#"(property "B""#), place(r#"(property "Sheet"#)],
            name: r#"a"b\"#.into(),
            others: vec![("B".into(), "evil".into())],
            ..Written::default()
        };
        let got = with_sheets(text.as_bytes(), &[(&written, "x-00002.kicad_sch".into())]);
        let expected = concat!(
            r#"(sheet (property "Sheetname" "a\"b\\" (at 0 0 0))"#,
            r#"(property "Sheetfile" "x-00002.kicad_sch" (at 0 0 0))"#,
            r#"(property "B" "evil" (at 0 0 0)) (uuid "u") )"#
        );
        assert_eq!(String::from_utf8(got).unwrap(), expected);
    }
}
