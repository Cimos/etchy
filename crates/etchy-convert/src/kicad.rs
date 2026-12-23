//! One KiCad schematic to a circuit that has been checked against its files.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use etchy_circuit::{compare, Circuit, CircuitReport, SideInfo, Warning, WarningKind};

use crate::netlist::{major_version, read_with_hints, Hints, Netlist, MAX_NETLIST_BYTES};
use crate::opening::{tidy, Opener};
use crate::sheets::{has_extension, larger_design, read_sheets, schematic_root, SheetTree};
use crate::tool::{first_words, is_inside, run, Cancel, Tool};
use crate::units::complete;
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
    let files = with_project(&root, tree.files.clone());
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
    let copy = copy_design(&root, &tree.files, &temp.path().join("design"))?;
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

    let hints = Hints {
        labels: tree.labels.clone(),
        paths: copy.names,
    };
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
fn with_project(root: &Path, mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    // The sheets were read through the same check of this path.
    files.extend(Some(root.with_extension("kicad_pro")).filter(|p| p.is_file()));
    files
}

/// Every file that [`load_schematic`] would read, without running KiCad.
pub fn design_files(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    let root = schematic_root(path)?;
    let files = read_sheets(&root)?.files;
    Ok(with_project(&root, files))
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
/// none of them, and KiCad might open what they name.
fn without_paths(project: &[u8]) -> Result<Vec<u8>, ConvertError> {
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
    let read = serde_json::from_slice(project);
    let mut json = read.map_err(|e| ConvertError::Design(format!("the project file: {e}")))?;
    clear(&mut json);
    Ok(json.to_string().into_bytes())
}

fn read_up_to(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(most).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Copies the sheets and the project file, but not the library tables: every sheet
/// holds the symbols it uses, and KiCad 10 opens paths that a table names. Keeps them
/// in the same places relative to each other.
fn copy_design(root: &Path, sheets: &[PathBuf], to: &Path) -> Result<Copied, ConvertError> {
    let folder = root.parent().unwrap_or(Path::new(""));
    let project = root.with_extension("kicad_pro");
    let files: BTreeSet<PathBuf> = with_project(root, sheets.to_vec()).into_iter().collect();

    // The deepest folder that holds everything.
    let mut top = folder;
    while !files.iter().all(|f| f.starts_with(top)) {
        let Some(above) = top.parent() else {
            return Err(ConvertError::Design(format!(
                "the sheets of {} are on different drives, which etchy can't copy",
                root.display()
            )));
        };
        top = above;
    }
    let mut opener = Opener::new(root);
    let place = |file: &Path| to.join(file.strip_prefix(top).unwrap_or(file));
    for file in &files {
        let copy = place(file);
        if let Some(parent) = copy.parent() {
            fs::create_dir_all(parent).map_err(|e| ConvertError::file(parent, e))?;
        }
        // Not `fs::copy`, which would keep a read-only mark and could stop the
        // temporary folder from being removed.
        let mut bytes = opener.read(file)?;
        if *file == project {
            bytes = without_paths(&bytes)?;
        }
        fs::write(&copy, bytes).map_err(|e| ConvertError::file(&copy, e))?;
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
