//! One KiCad board to the Gerber and drill files KiCad makes of it, checked against the
//! board file.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs, thread};

use etchy_kicad::Node;

use crate::board_copy::copy_board;
use crate::board_plan::{kicad_for, plan_tree, read_tree, BoardPlan, Drawn, DrillFile, Point};
use crate::kicad::{folders_of, is_about_the_computer, read_up_to, without_time};
use crate::kicad::{EXPORT_LIMIT, TESTED};
use crate::netlist::major_version;
use crate::opening::{tidy, Opener};
use crate::sheets::has_extension;
use crate::tool::{first_words, is_inside, run_within, Bounds, Cancel, Output, Tool};
use crate::ConvertError;

/// The limits of etchy's loaders for a folder of Gerbers.
const MAX_FILE: u64 = 100 * 1024 * 1024;
const MAX_ALL: u64 = 500 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub struct BoardOptions {
    /// Read a board although a zone has no saved copper, with a warning.
    pub allow_unfilled_zones: bool,
}

/// What KiCad plotted of one board.
#[derive(Debug)]
pub struct NativeBoard {
    /// Names and contents, for `etchy_core::board_from_bytes`.
    pub files: Vec<(String, Vec<u8>)>,
    /// The file as the user gave it.
    pub label: String,
    /// The tool and its version, such as `KiCad 10.0.5`.
    pub read_with: String,
    /// Every design file that decided the result, the board first.
    pub sources: Vec<PathBuf>,
    /// The folders those files are in, also where links lead.
    pub folders: Vec<PathBuf>,
    /// Layers with something on them that are not compared.
    pub left_out: Vec<String>,
    pub warnings: Vec<String>,
}

fn bad<T>(what: String) -> Result<T, ConvertError> {
    Err(ConvertError::Tool(what))
}

/// Whether a path is named like a board that etchy can open.
pub fn is_board(path: &Path) -> bool {
    has_extension(path, "kicad_pcb")
}

/// A board and the files beside it that KiCad reads with it.
struct Design {
    root: Node,
    plan: BoardPlan,
    /// The board, its project and its design rules.
    files: Vec<PathBuf>,
    board: Vec<u8>,
    project: Option<serde_json::Value>,
    rules: Option<Vec<u8>>,
}

fn read_design(path: &Path) -> Result<Design, ConvertError> {
    let board = tidy(path)?;
    let mut opener = Opener::new(&board);
    if !opener.is_file(&board)? {
        return Err(ConvertError::Design(format!(
            "{} does not exist",
            board.display()
        )));
    }
    let bytes = opener.read(&board)?;
    let root = read_tree(&bytes).map_err(|e| about(path, e))?;
    let plan = plan_tree(&root).map_err(|e| about(path, e))?;
    let mut design = Design {
        root,
        plan,
        files: vec![board.clone()],
        board: bytes,
        project: None,
        rules: None,
    };
    let project = board.with_extension("kicad_pro");
    if opener.is_file(&project)? {
        let json = serde_json::from_slice(&opener.read(&project)?).map_err(|e| {
            ConvertError::Design(format!("{} can't be read: {e}", project.display()))
        })?;
        design.project = Some(json);
        design.files.push(project);
    }
    // From KiCad 10 the design rules can set the size of mask and paste openings.
    let rules = board.with_extension("kicad_dru");
    if opener.is_file(&rules)? {
        design.rules = Some(opener.read(&rules)?);
        design.files.push(rules);
    }
    Ok(design)
}

/// Puts the name of the board before a message that continues it.
fn about(path: &Path, e: ConvertError) -> ConvertError {
    match e {
        ConvertError::Design(what) => ConvertError::Design(format!("{} {what}", path.display())),
        e => e,
    }
}

/// Every file that [`load_board`] would read, without running KiCad.
pub fn board_files(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    Ok(read_design(path)?.files)
}

/// The folders of a board. No program in one of them, or below, is to be run. If the
/// board can't be read, no program may be run at all.
pub fn board_folders(path: &Path) -> Result<Vec<PathBuf>, ConvertError> {
    Ok(folders_of(&board_files(path)?))
}

/// Has KiCad plot a copy of the board and checks that nothing is missing.
pub fn load_board(
    path: &Path,
    tool: &Tool,
    options: &BoardOptions,
    cancel: &Cancel,
) -> Result<NativeBoard, ConvertError> {
    let Design {
        root,
        plan,
        files: sources,
        board,
        project,
        rules,
    } = read_design(path)?;
    let folders = folders_of(&sources);
    // Whoever chose the program may not have known every folder of the design.
    if is_inside(&tool.path, &folders) {
        return bad(format!(
            "{} is inside the design folder, so etchy will not run it",
            tool.path.display()
        ));
    }
    let shown = path.display();
    let major = major_version(&tool.version);
    let needed = kicad_for(plan.format);
    if major < needed {
        return Err(ConvertError::Design(format!(
            "{shown} needs KiCad {} or newer, and {} {} is too old to read it",
            needed.unwrap_or_default(),
            tool.name,
            tool.version
        )));
    }

    let mut warnings = Vec::new();
    if !major.is_some_and(|v| TESTED.contains(&v)) {
        warnings.push(format!(
            "etchy is tested with KiCad 9 and 10, and this is {}",
            tool.version
        ));
    }
    if !plan.unfilled.is_empty() {
        let zones = unfilled_zones(&plan);
        if !options.allow_unfilled_zones {
            return Err(ConvertError::UnfilledZones(format!(
                "{shown} has zones that are not filled: {zones}. KiCad would leave them out \
                 without a word. Open the board, fill all zones (B) and save it"
            )));
        }
        warnings.push(format!(
            "these zones are not filled, so nothing of them is compared: {zones}"
        ));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let copied = copy_board(&board, root, project.as_ref(), &name, &plan.layers)
        .map_err(|e| about(path, e))?;
    // A large board takes a gigabyte, which KiCad may need next.
    drop(board);
    warnings.extend(plan.notes.iter().cloned());
    warnings.extend(copied.notes);

    let temp = tempfile::Builder::new()
        .prefix("etchy-")
        .tempdir()
        .map_err(|e| ConvertError::file(&env::temp_dir(), e))?;
    let folder = |name: &str| {
        let path = temp.path().join(name);
        fs::create_dir(&path).map_err(|e| ConvertError::file(&path, e))?;
        Ok::<_, ConvertError>(path)
    };
    // The same names on both sides, so that the files KiCad writes have the same too.
    let files = [
        ("board.kicad_pcb", Some(&copied.board)),
        ("board.kicad_pro", copied.project.as_ref()),
        ("board.kicad_dru", rules.as_ref()),
    ];
    // KiCad runs twice at the same time, each with folders of its own. In one folder
    // KiCad 9 reads what the other is still writing, and could lose the project.
    let [plot, drill] = ["plot", "drill"].map(|kind| {
        let made = Folders {
            design: folder(&format!("{kind}-design"))?,
            cache: folder(&format!("{kind}-cache"))?,
            output: folder(&format!("{kind}-output"))?,
        };
        for (name, bytes) in &files {
            if let Some(bytes) = bytes {
                let path = made.design.join(name);
                fs::write(&path, bytes).map_err(|e| ConvertError::file(&path, e))?;
            }
        }
        Ok::<_, ConvertError>(made)
    });
    let (plot, drill) = (plot?, drill?);

    let layers = plan.layers.join(",");
    let gerbers = ["pcb", "export", "gerbers", "--layers", &layers];
    let drills = ["pcb", "export", "drill", "--excellon-separate-th"];
    let export = |args: &[&str], at: &Folders| -> Result<Output, ConvertError> {
        let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let input = at.design.join("board.kicad_pcb");
        args.extend([
            OsStr::new("--output"),
            at.output.as_os_str(),
            input.as_os_str(),
        ]);
        // KiCad unpacks fonts from the board into its cache folder.
        let bounds = Bounds {
            folders: &[("KICAD_CACHE_HOME", &at.cache)],
            output: Some((&at.output, MAX_ALL)),
        };
        let mut out = run_within(tool, &args, EXPORT_LIMIT, cancel, &bounds)?;
        for text in [&mut out.stdout, &mut out.stderr] {
            *text = plain(text, &at.design, &name);
        }
        if !out.ok {
            return bad(format!(
                "{} {} could not plot {shown}: {}",
                tool.name,
                tool.version,
                first_words(&out)
            ));
        }
        Ok(out)
    };
    let said = thread::scope(|s| {
        let plots = s.spawn(|| export(&gerbers, &plot));
        let drills = export(&drills, &drill);
        match plots.join() {
            Ok(plots) => [plots, drills],
            Err(panic) => std::panic::resume_unwind(panic),
        }
    });
    let [plots, drills] = said;
    let said = [plots?, drills?];
    if cancel.is_cancelled() {
        return Err(ConvertError::Cancelled);
    }

    let what = format!("{} {}", tool.name, tool.version);
    let mut written = written_files(&plot.output, &what)?;
    written.extend(written_files(&drill.output, &what)?);
    if written.values().map(|b| b.len() as u64).sum::<u64>() > MAX_ALL {
        return bad(too_big(&what));
    }
    let files = check(&plan, written)
        .map_err(|e| ConvertError::Tool(format!("{what} {e}, for {shown}")))?;

    for out in &said {
        for line in out.stderr.lines().chain(out.stdout.lines()) {
            let line = without_time(line.trim());
            if line.is_empty() || is_about_the_computer(line) || is_progress(line) {
                continue;
            }
            let line = format!("{}: {line}", tool.name);
            // Both runs read the board and complain about the same things.
            if !warnings.contains(&line) {
                warnings.push(line);
            }
        }
    }
    Ok(NativeBoard {
        files,
        label: shown.to_string(),
        read_with: what,
        sources,
        folders,
        left_out: plan.left_out,
        warnings,
    })
}

/// What one run of KiCad gets for itself.
struct Folders {
    design: PathBuf,
    cache: PathBuf,
    output: PathBuf,
}

fn unfilled_zones(plan: &BoardPlan) -> String {
    let named = plan.unfilled.iter().take(5).map(|zone| {
        let what = match (zone.name.as_str(), zone.net.as_str()) {
            ("", "") => "one with no net".to_string(),
            ("", net) => net.to_string(),
            (name, "") => name.to_string(),
            (name, net) => format!("{name} ({net})"),
        };
        format!("{what} on {}", zone.layers.join(" and "))
    });
    let named = named.collect::<Vec<_>>().join(", ");
    match plan.unfilled.len().saturating_sub(5) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// What KiCad says of each file it has written.
fn is_progress(line: &str) -> bool {
    line == "Done." || line.starts_with("Plotted to '") || line.starts_with("Created file '")
}

/// A message without the names that only the copy has.
fn plain(text: &str, copy: &Path, name: &str) -> String {
    let real = fs::canonicalize(copy).unwrap_or_else(|_| copy.into());
    let mut text = text.to_string();
    for folder in [real.display().to_string(), copy.display().to_string()] {
        for folder in [folder.replace('\\', "/"), folder] {
            for slash in ["/", "\\"] {
                text = text.replace(&format!("{folder}{slash}"), "");
            }
            text = text.replace(&folder, ".");
        }
    }
    text.replace("board.kicad_pcb", name)
}

fn too_big(what: &str) -> String {
    format!(
        "{what} wrote more than etchy reads: over {} MiB for one layer or {} MiB for the board",
        MAX_FILE >> 20,
        MAX_ALL >> 20
    )
}

/// Everything in a folder that KiCad wrote to, by name.
fn written_files(folder: &Path, what: &str) -> Result<BTreeMap<String, Vec<u8>>, ConvertError> {
    let failed = |e| ConvertError::file(folder, e);
    let mut files = BTreeMap::new();
    let mut left = MAX_ALL;
    for entry in fs::read_dir(folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.file_type().map_err(failed)?.is_file() {
            return bad(format!("{what} wrote {name}, which is not a file"));
        }
        let most = MAX_FILE.min(left);
        let bytes = read_up_to(&entry.path(), most + 1).map_err(failed)?;
        if bytes.len() as u64 > most {
            return bad(too_big(what));
        }
        left -= bytes.len() as u64;
        files.insert(name, bytes);
    }
    Ok(files)
}

/// The end of the name of a layer's file, and how the file itself says which layer it is.
fn plot_of(layer: &str, copper: usize) -> (Vec<String>, String) {
    let side = if layer.starts_with('B') { "Bot" } else { "Top" };
    let stem = layer.replace('.', "_");
    let mut stems = vec![stem.clone()];
    let function = match layer {
        "F.Cu" => "Copper,L1,Top".into(),
        "B.Cu" => format!("Copper,L{copper},Bot"),
        "Edge.Cuts" => "Profile".into(),
        l if l.ends_with(".Mask") => format!("Soldermask,{side}"),
        l if l.ends_with(".Paste") => format!("Paste,{side}"),
        l if l.ends_with(".SilkS") => {
            stems.push(stem.replace("SilkS", "Silkscreen"));
            format!("Legend,{side}")
        }
        inner => {
            let number = inner.trim_start_matches("In").trim_end_matches(".Cu");
            let number: usize = number.parse().unwrap_or_default();
            format!("Copper,L{},Inr", number + 1)
        }
    };
    (stems, function)
}

/// The name KiCad gives a drill file, and the name etchy gives it, which says whether the
/// holes are plated. KiCad's names leave that out for holes that do not go through.
fn drill_names(file: &DrillFile, copper: &[String]) -> (String, String) {
    let through = |from: &str, to: &str| from == "F.Cu" && to == "B.Cu";
    let short = |layer: &str| match layer {
        "F.Cu" => "front".to_string(),
        "B.Cu" => "back".into(),
        inner => inner.trim_end_matches(".Cu").to_lowercase(),
    };
    let number = |layer: &String| copper.iter().position(|l| l == layer).unwrap_or(0) + 1;
    match file {
        DrillFile::NonPlated => ("board-NPTH.drl".into(), "board-NPTH.drl".into()),
        DrillFile::Plated(from, to) if through(from, to) => {
            ("board-PTH.drl".into(), "board-PTH.drl".into())
        }
        DrillFile::Plated(from, to) => {
            let span = format!("{}-{}", short(from), short(to));
            (format!("board-{span}.drl"), format!("board-PTH-{span}.drl"))
        }
        DrillFile::Back(from, to) => (
            format!("board_Backdrills_Drill_{}_{}.drl", number(from), number(to)),
            format!("board-NPTH-back-drilled-{}-{}.drl", short(from), short(to)),
        ),
    }
}

/// Compares what KiCad wrote with what the board has. The message continues "KiCad
/// 10.0.5 ...".
fn check(
    plan: &BoardPlan,
    mut written: BTreeMap<String, Vec<u8>>,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let copper: Vec<String> = plan
        .layers
        .iter()
        .filter(|l| l.ends_with(".Cu"))
        .cloned()
        .collect();
    let mut files = Vec::new();
    for layer in &plan.layers {
        let (stems, function) = plot_of(layer, copper.len());
        let is_it = |name: &&String| {
            let stem = name.rsplit_once('.').map_or("", |(stem, _)| stem);
            stems.iter().any(|s| stem.strip_prefix("board-") == Some(s))
        };
        let Some(name) = written.keys().find(is_it).cloned() else {
            return Err(format!("reported success but did not plot {layer}"));
        };
        let bytes = written.remove(&name).unwrap_or_default();
        let at = plan.all_layers.iter().position(|l| l == layer);
        let drawn = plan.drawn.iter();
        let drawn = drawn.filter(|d| at.is_some_and(|at| d.layers.has(at)));
        check_plot(&bytes, &function, drawn)
            .map_err(|e| format!("reported success but the plot of {layer} {e}"))?;
        files.push((name, bytes));
    }
    // KiCad always writes these two, also with no holes.
    let mut drills: BTreeMap<DrillFile, Vec<Option<i64>>> = plan.holes.clone();
    drills.entry(DrillFile::NonPlated).or_default();
    let through = DrillFile::Plated("F.Cu".into(), "B.Cu".into());
    drills.entry(through).or_default();
    for (file, holes) in &drills {
        let (theirs, ours) = drill_names(file, &copper);
        let Some(bytes) = written.remove(&theirs) else {
            let what = theirs.trim_start_matches("board").trim_matches(['-', '_']);
            return Err(format!(
                "reported success but wrote no drill file {what}, which should have {} holes",
                holes.len()
            ));
        };
        check_drill(&bytes, holes)
            .map_err(|e| format!("reported success but the drill file {theirs} {e}"))?;
        files.push((ours, bytes));
    }
    written.remove("board-job.gbrjob");
    if let Some(name) = written.keys().next() {
        return Err(format!("wrote {name}, which etchy does not know"));
    }
    Ok(files)
}

/// How far apart two points may be and still count as the same: this, or twice as much.
/// KiCad rounds turned pads to a nanometre and draws the ends of arcs less exactly.
const CELL: i64 = 1000;

fn check_plot<'a>(
    bytes: &[u8],
    function: &str,
    drawn: impl Iterator<Item = &'a Drawn>,
) -> Result<(), String> {
    let mut points: Vec<Point> = Vec::new();
    let (mut right_layer, mut right_units, mut right_format) = (false, false, false);
    let mut last: &[u8] = b"";
    for line in bytes.split(|b| *b == b'\n') {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        last = line;
        if line[0] == b'X' {
            points.push(coordinates(line).ok_or("has a line that etchy can't read")?);
        } else if line[0] == b'%' {
            right_units |= line == b"%MOMM*%";
            right_format |= line == b"%FSLAX46Y46*%";
            if let Some(own) = line.strip_prefix(b"%TF.FileFunction,") {
                let end = own.strip_prefix(function.as_bytes());
                right_layer |= end.is_some_and(|end| matches!(end.first(), Some(b',' | b'*')));
            }
        }
    }
    if bytes.is_empty() {
        return Err("is empty".into());
    }
    if last != b"M02*" {
        return Err("stops in the middle".into());
    }
    if !right_layer {
        return Err("says it is of another layer".into());
    }
    if !right_units || !right_format {
        return Err("is not in the format etchy expects".into());
    }
    let cell = |(x, y): Point| (x.div_euclid(CELL), y.div_euclid(CELL));
    let mut cells: Vec<Point> = points.into_iter().map(cell).collect();
    cells.sort_unstable();
    cells.dedup();
    let near = |(x, y): Point| {
        // Y points up in a Gerber file.
        let (x, y) = cell((x, -y));
        (-1..=1).any(|dx| (-1..=1).any(|dy| cells.binary_search(&(x + dx, y + dy)).is_ok()))
    };
    for item in drawn {
        let is_there = match &item.any_of[..] {
            [] => !cells.is_empty(),
            points => points.iter().any(|p| near(*p)),
        };
        if !is_there {
            return Err(match item.any_of.first() {
                None => format!("is empty, though the board has a {} on it", item.what),
                Some((x, y)) => format!(
                    "lacks the {} at {:.3}, {:.3} mm, from line {} of the board",
                    item.what,
                    *x as f64 / 1e6,
                    *y as f64 / 1e6,
                    item.line
                ),
            });
        }
    }
    Ok(())
}

/// `(1, -2)` from `X1Y-2D01*`, with or without the centre of an arc.
fn coordinates(line: &[u8]) -> Option<Point> {
    let text = std::str::from_utf8(line).ok()?;
    let (x, rest) = text.strip_prefix('X')?.split_once('Y')?;
    let end = rest.find(|c: char| c != '-' && !c.is_ascii_digit());
    Some((x.parse().ok()?, rest[..end?].parse().ok()?))
}

/// Counts the holes by size.
fn check_drill(bytes: &[u8], expected: &[Option<i64>]) -> Result<(), String> {
    let strange = || "has a line that etchy can't read".to_string();
    let text = std::str::from_utf8(bytes).map_err(|_| strange())?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut sizes: BTreeMap<&str, i64> = BTreeMap::new();
    let mut metric = false;
    for line in lines.by_ref().take_while(|l| *l != "%") {
        metric |= line.starts_with("METRIC");
        if let Some((tool, size)) = line.split_once('C').filter(|_| line.starts_with('T')) {
            let size: f64 = size.parse().map_err(|_| strange())?;
            sizes.insert(tool, (size * 1e6).round() as i64);
        }
    }
    let mut found: Vec<i64> = Vec::new();
    let mut size = None;
    let mut last = "";
    for line in lines {
        last = line;
        if line.starts_with('T') {
            size = sizes.get(line).copied();
        } else if line.starts_with('X') {
            found.push(size.ok_or_else(strange)?);
        } else if line.starts_with("M15") || line.starts_with("G00") {
            return Err("has routed slots, which etchy did not ask for".into());
        }
    }
    if last != "M30" {
        return Err("stops in the middle".into());
    }
    if !metric {
        return Err("is not in mm".into());
    }
    if found.len() != expected.len() {
        return Err(format!(
            "has {} holes, and the board has {}",
            found.len(),
            expected.len()
        ));
    }
    // A via without a size takes one from its net's class, which etchy does not know.
    let known: Option<Vec<i64>> = expected.iter().copied().collect();
    if let Some(mut known) = known {
        found.sort_unstable();
        known.sort_unstable();
        // The file has three digits after the point.
        let wrong = found
            .iter()
            .zip(&known)
            .find(|(a, b)| (**a - **b).abs() > 510);
        if let Some((theirs, ours)) = wrong {
            return Err(format!(
                "has a hole of {:.3} mm where the board has one of {:.3} mm",
                *theirs as f64 / 1e6,
                *ours as f64 / 1e6
            ));
        }
    }
    Ok(())
}

/// A drill file with nothing in it, as KiCad writes one.
const NO_HOLES: &[u8] = b"M48\nFMAT,2\nMETRIC\n%\nG90\nG05\nM30\n";

/// Gives each of two boards an empty drill file for every kind of hole that only the
/// other one has. Without it the holes from F.Cu to In1.Cu of one could be compared with
/// those from In1.Cu to In2.Cu of the other, and look the same.
pub fn match_drills(old: &mut NativeBoard, new: &mut NativeBoard) {
    let names = |b: &NativeBoard| b.files.iter().map(|(name, _)| name.clone()).collect();
    let (of_old, of_new): (Vec<String>, Vec<String>) = (names(old), names(new));
    old.files.extend(missing_drills(&of_old, &of_new));
    new.files.extend(missing_drills(&of_new, &of_old));
}

/// The empty drill files for a board with the files `own`, compared with one that has
/// `others`. See [`match_drills`].
pub fn missing_drills(own: &[String], others: &[String]) -> Vec<(String, Vec<u8>)> {
    let missing = others
        .iter()
        .filter(|n| n.ends_with(".drl") && !own.contains(n));
    missing.map(|n| (n.clone(), NO_HOLES.to_vec())).collect()
}

/// How two boards were read, on one line: the KiCad, and what it was not asked for.
pub fn how_read(read_with: &str, old_left_out: &[String], new_left_out: &[String]) -> String {
    let list = |layers: &[String]| match layers {
        [] => "none".to_string(),
        layers => layers.join(", "),
    };
    let left_out = if old_left_out == new_left_out {
        list(old_left_out)
    } else {
        format!("old {}; new {}", list(old_left_out), list(new_left_out))
    };
    format!("Read with {read_with}. Layers left out: {left_out}.")
}

/// The files that decide what a board looks like, whether they are there or not: the
/// board, its project and its design rules.
pub fn board_and_settings(path: &Path) -> Vec<PathBuf> {
    let beside = ["kicad_pro", "kicad_dru"].map(|e| path.with_extension(e));
    [path.to_path_buf()].into_iter().chain(beside).collect()
}
