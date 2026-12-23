//! One KiCad schematic to a circuit that has been checked against its files.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use etchy_circuit::{compare, Circuit, CircuitReport, SideInfo, Warning, WarningKind};

use crate::netlist::{major_version, read_with_hints, Hints, Netlist, MAX_NETLIST_BYTES};
use crate::opening::{tidy, Opener};
use crate::sheets::{has_extension, larger_design, read_sheets, schematic_root, SheetTree};
use crate::tool::{first_words, is_inside, run, Cancel, Tool};
use crate::units::complete;
use crate::variables::Variables;
use crate::ConvertError;

const EXPORT_LIMIT: Duration = Duration::from_secs(120);

/// The versions etchy's tests run.
const TESTED: [u64; 2] = [9, 10];

/// The first version with design variants.
const FIRST_WITH_VARIANTS: u64 = 10;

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
    let root = schematic_root(path)?;
    let tree = read_sheets(&root)?;
    let shown = path.display();
    if tree.designators.values().all(BTreeSet::is_empty) {
        return Err(ConvertError::Design(format!("{shown} has no parts")));
    }
    let files = files_of(&root, &tree);
    let folders = folders_of(&files);
    // Whoever chose the program may not have known every folder of the design.
    if is_inside(&tool.path, &folders) {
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

    let temp = tempfile::Builder::new()
        .prefix("etchy-")
        .tempdir()
        .map_err(|e| ConvertError::file(&env::temp_dir(), e))?;
    let copy = copy_design(&root, &tree, &temp.path().join("design"))?;
    let output = temp.path().join("netlist.xml");
    let args = [
        "sch", "export", "netlist", "--format", "kicadxml", "--output",
    ];
    let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    args.push(output.as_os_str());
    args.push(copy.root.as_os_str());
    let out = run(tool, &args, EXPORT_LIMIT, cancel)?;
    if !out.ok {
        // KiCad does not say when a file is too new for it.
        if let Some((version, file)) = &tree.saved_by {
            if version_numbers(version) > version_numbers(&tool.version) {
                return Err(needs_newer(version, file, tool));
            }
        }
        let said = first_words(&out);
        return bad(format!(
            "{} {} could not read {shown}: {said}",
            tool.name, tool.version
        ));
    }
    // The folder is new, so a file that is there was written by this run.
    let Ok(xml) = read_up_to(&output, MAX_NETLIST_BYTES as u64 + 1) else {
        let said = first_words(&out);
        return bad(format!(
            "{} {} reported success but wrote no netlist for {shown}: {said}",
            tool.name, tool.version
        ));
    };

    // A label can be a variable too, and the net then has the name it stands for.
    let (variables, none) = (Variables::new(&tree.variables), Default::default());
    let mut labels = tree.labels.clone();
    for label in &tree.labels {
        labels.insert(variables.fill(label, &none, &none)?.text);
    }
    let hints = Hints {
        labels,
        paths: copy.names,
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
        let line = without_time(line);
        let text = format!("{}: {line}", tool.name);
        warnings.push(Warning::new(WarningKind::ToolMessage, line, text));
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

    Ok(Schematic {
        circuit,
        label: shown.to_string(),
        read_with: format!("{} {}", tool.name, tool.version),
        files,
        folders,
        warnings,
    })
}

/// A schematic's files with its project file, if there is one.
fn files_of(root: &Path, tree: &SheetTree) -> Vec<PathBuf> {
    let project = tree
        .project
        .as_ref()
        .map(|_| root.with_extension("kicad_pro"));
    tree.files.iter().cloned().chain(project).collect()
}

/// Every file that [`load_schematic`] would read, without running KiCad.
pub fn design_files(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    let root = schematic_root(path)?;
    Ok(files_of(&root, &read_sheets(&root)?))
}

/// The folders that a design's files are in, also where links lead.
fn folders_of(files: &[PathBuf]) -> Vec<PathBuf> {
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
    has_extension(path, "kicad_sch") || has_extension(path, "kicad_pro")
}

/// What to say about a design file that etchy can't open yet.
pub fn not_supported_yet(path: &Path) -> Option<String> {
    let what = if ["schdoc", "prjpcb", "pcbdoc"]
        .iter()
        .any(|e| has_extension(path, e))
    {
        "Altium files"
    } else if has_extension(path, "kicad_pcb") {
        "KiCad boards"
    } else {
        return None;
    };
    Some(format!(
        "this version can't open {what} yet: {}. Export Gerbers, or a PDF of the schematic, \
         and compare those",
        path.display()
    ))
}

/// Compares two schematics that were read with the same tool.
pub fn compare_schematics(old: &Schematic, new: &Schematic) -> Result<CircuitReport, ConvertError> {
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
fn without_time(line: &str) -> &str {
    let is_time = |t: &str| t.len() == 8 && t.chars().all(|c| c.is_ascii_digit() || c == ':');
    match line.split_once(": ") {
        Some((time, rest)) if is_time(time) => rest,
        _ => line,
    }
}

/// Two messages that say nothing about the design: KiCad complains about its own
/// lock file when two copies start at once, as etchy does, and the font library
/// about a cache folder it can't write to.
fn is_about_the_computer(line: &str) -> bool {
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
    /// Paths of the copy and what to call them: their place as seen from the
    /// root's folder, which is the same for every copy.
    names: Vec<(String, String)>,
}

/// The project file without the settings that name other files. A netlist needs
/// none of them, and KiCad might open what they name. `sheet` gives the name for each
/// top-level sheet.
fn without_paths(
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

/// How to write the way from the folder of `from` to `to`, both in the copy.
fn way_to(from: &Path, to: &Path) -> Result<String, ConvertError> {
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
    for part in down.components() {
        let name = part.as_os_str().to_str();
        let name = name.ok_or_else(|| {
            ConvertError::Design(format!("{} has a name that is not text", to.display()))
        })?;
        names.push(name.into());
    }
    Ok(names.join("/"))
}

/// Writes the new names over the old ones, from the last to the first so that the
/// places stay right.
fn with_names(mut bytes: Vec<u8>, mut names: Vec<(Range<usize>, String)>) -> Vec<u8> {
    names.sort_by_key(|(at, _)| std::cmp::Reverse(at.start));
    for (at, name) in names {
        let quoted = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
        bytes.splice(at, quoted.into_bytes());
    }
    bytes
}

fn read_up_to(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Makes the copy that KiCad reads, from what etchy has read and checked. It holds
/// plain files only and no link, and every name of a sheet in it is written anew, as
/// the way to that sheet's copy. So KiCad opens the sheets etchy has read, also where
/// the design gives a whole path or more `..` than there are folders. Library tables
/// are left out: every sheet holds the symbols it uses, and KiCad 10 opens paths that
/// a table names.
fn copy_design(root: &Path, tree: &SheetTree, to: &Path) -> Result<Copied, ConvertError> {
    let folder = root.parent().unwrap_or(Path::new(""));
    // The deepest folder that holds everything.
    let mut top = folder;
    while !tree.files.iter().all(|f| f.starts_with(top)) {
        let Some(above) = top.parent() else {
            return Err(ConvertError::Design(format!(
                "the sheets of {} are on different drives, which etchy can't copy",
                root.display()
            )));
        };
        top = above;
    }
    let place = |file: &Path| to.join(file.strip_prefix(top).unwrap_or(file));
    let write = |file: &Path, bytes: Vec<u8>| {
        let copy = place(file);
        let parent = copy.parent().unwrap_or(to);
        fs::create_dir_all(parent).map_err(|e| ConvertError::file(parent, e))?;
        fs::write(&copy, bytes).map_err(|e| ConvertError::file(&copy, e))
    };
    for (file, bytes) in &tree.contents {
        let links = tree.links.get(file).into_iter().flatten();
        let names = links
            .map(|(at, sheet)| Ok((at.clone(), way_to(&place(file), &place(sheet))?)))
            .collect::<Result<Vec<_>, ConvertError>>()?;
        write(file, with_names(bytes.clone(), names))?;
    }
    if let Some(project) = &tree.project {
        let opener = Opener::new(root);
        let name = |name: &str| way_to(&place(root), &place(&opener.named(root, name)?));
        let project = without_paths(project, name)?;
        write(&root.with_extension("kicad_pro"), project)?;
    }

    let mut names = Vec::new();
    let home = place(folder);
    // From the root's folder up to the top of the copy: `x`, `../x`, `../../x`.
    for (up, folder) in home.ancestors().enumerate() {
        if !folder.starts_with(to) {
            break;
        }
        let real = fs::canonicalize(folder).unwrap_or_else(|_| folder.into());
        for path in [folder.display().to_string(), real.display().to_string()] {
            // On Windows KiCad may write either kind of slash.
            for path in [path.replace('\\', "/"), path] {
                let here = if up == 0 {
                    ".".into()
                } else {
                    vec![".."; up].join("/")
                };
                for slash in ["/", "\\"] {
                    names.push((format!("{path}{slash}"), "../".repeat(up)));
                }
                names.push((path, here));
            }
        }
    }
    Ok(Copied {
        root: place(root),
        names,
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
        let way = |from: &str, to: &str| way_to(Path::new(from), Path::new(to)).unwrap();
        assert_eq!(way("/t/a/main", "/t/a/x"), "x");
        assert_eq!(way("/t/a/main", "/t/a/b/x"), "b/x");
        assert_eq!(way("/t/a/b/main", "/t/c/x"), "../../c/x");
    }

    #[test]
    fn names_are_written_over_in_place() {
        let text = br#"(a "one") (b "two")"#.to_vec();
        let names = vec![
            (3..8, r#"1"\2"#.to_string()),
            (13..18, "longer than it was".to_string()),
        ];
        let got = String::from_utf8(with_names(text, names)).unwrap();
        assert_eq!(got, r#"(a "1\"\\2") (b "longer than it was")"#);
    }
}
