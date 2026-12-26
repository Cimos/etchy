//! The sheets of a schematic as pictures, drawn by the KiCad that read it.
//!
//! KiCad draws a second copy, made from the same bytes that were compared. In the first one
//! the names of sheets and files are changed to protect the netlist, and that would show.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

use etchy_circuit::{PlacedSymbol, Sheet};

use crate::altium_places::AltiumSource;
use crate::altium_sheet::CopyNames;
use crate::kicad::{is_in_design, quoted, read_up_to, without_paths, EXPORT_LIMIT};
use crate::names::{new_key, FOLDER};
use crate::opening::Opener;
use crate::python::{draw_with_python, DRAWINGS};
use crate::sheets::{SheetTree, Written};
use crate::tool::{first_words, is_inside, run_within, Bounds, Cancel, Environment, Tool};
use crate::{ConvertError, Schematic, Source};

/// One drawing, and all of them together. A large sheet comes to a few MB.
const MAX_SVG: u64 = 64 * 1024 * 1024;
const MAX_ALL: u64 = 1024 * 1024 * 1024;

/// All drawings of altium_monkey in one file.
const MAX_JSON: u64 = 512 * 1024 * 1024;

/// How far the size of a drawing may be from that of the sheet, in mm. KiCad rounds it.
const NEAR: f64 = 0.05;

/// The picture of one use of a sheet, or why there is none.
#[derive(Debug)]
pub struct Drawing {
    /// [`Sheet::id`]
    pub sheet: String,
    pub svg: Result<Arc<Vec<u8>>, String>,
}

/// Has the program that read the design draw every sheet. `sheets` is what [`Schematic::sheets`] gave. The
/// design folder is not touched. No program from it or from a `forbidden` folder is run.
pub fn draw_sheets(
    schematic: &Schematic,
    sheets: &[Sheet],
    forbidden: &[PathBuf],
    cancel: &Cancel,
) -> Result<Vec<Drawing>, ConvertError> {
    let tool = match &schematic.source {
        Source::Kicad(_, tool) | Source::Altium(_, tool) => tool,
        Source::None => return Err(ConvertError::Design("this design can't be drawn".into())),
    };
    let kept_out = [schematic.folders.as_slice(), forbidden].concat();
    if is_inside(&tool.path, &kept_out) {
        return Err(ConvertError::Tool(format!(
            "{} is inside a design folder, so etchy will not run it",
            tool.path.display()
        )));
    }

    match &schematic.source {
        Source::Altium(source, _) => draw_altium(source, sheets, tool, &kept_out, cancel),
        Source::Kicad(tree, _) => draw_kicad(tree, sheets, tool, &kept_out, cancel),
        Source::None => Ok(vec![]),
    }
}

fn draw_kicad(
    tree: &SheetTree,
    sheets: &[Sheet],
    tool: &Tool,
    kept_out: &[PathBuf],
    cancel: &Cancel,
) -> Result<Vec<Drawing>, ConvertError> {
    let name = format!("{} {}", tool.name, tool.version);
    let key = new_key(|key| is_in_design(key, tree));
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let temp = tempfile::Builder::new()
        .prefix(&key)
        .tempdir()
        .map_err(failed)?;
    let [design, output, settings] = [FOLDER, "sheets", "settings"].map(|f| temp.path().join(f));
    for folder in [&design, &output, &settings] {
        fs::create_dir(folder).map_err(failed)?;
    }
    let names = Names::new(tree);
    let root = copy(tree, &names, &design, cancel)?;

    let args = [
        "sch",
        "export",
        "svg",
        "--exclude-drawing-sheet",
        "--no-background-color",
        "--output",
    ];
    let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    args.extend([output.as_os_str(), root.as_os_str()]);
    let bounds = Bounds {
        environment: Environment::Most,
        forbidden: kept_out,
        // The user's own colours could be light lines for a dark background.
        folders: &[("KICAD_CONFIG_HOME", &settings)],
        output: Some((&output, MAX_ALL)),
    };
    let out = run_within(tool, &args, EXPORT_LIMIT, cancel, &bounds)?;
    // With one sheet that it can't write, KiCad can still have written others.
    let is_empty = fs::read_dir(&output).map_err(failed)?.next().is_none();
    if !out.ok && is_empty {
        let said = first_words(&out).replace(&*temp.path().to_string_lossy(), "...");
        return Err(ConvertError::Tool(format!(
            "{name} could not draw the sheets: {said}"
        )));
    }

    let mut left = MAX_ALL;
    let mut drawings = Vec::new();
    for sheet in sheets {
        if cancel.is_cancelled() {
            return Err(ConvertError::Cancelled);
        }
        let svg = match names.drawing(&sheet.id) {
            Some(file) => read_drawing(&output.join(file), sheet, sheets, &name, &mut left),
            None => Err("two sheets have names that KiCad can't tell apart".to_string()),
        };
        drawings.push(Drawing {
            sheet: sheet.id.clone(),
            svg: svg.map(Arc::new),
        });
    }
    Ok(drawings)
}

/// altium_monkey draws each sheet file once, also if several channels use it.
fn draw_altium(
    source: &AltiumSource,
    sheets: &[Sheet],
    tool: &Tool,
    kept_out: &[PathBuf],
    cancel: &Cancel,
) -> Result<Vec<Drawing>, ConvertError> {
    let (tree, ids) = (&source.tree, &source.ids);
    let name = format!("{} {}", tool.name, tool.version);
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let temp = tempfile::Builder::new()
        .prefix("etchy-")
        .tempdir()
        .map_err(failed)?;
    let folder = temp.path().join(FOLDER);
    fs::create_dir(&folder).map_err(failed)?;
    for (n, sheet) in tree.sheets.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(ConvertError::Cancelled);
        }
        let file = |sub: usize| {
            // Only drawn, as the text below the symbol of a sheet.
            let file = sheet.subs[sub].file.replace('\\', "/");
            file.rsplit('/').next().unwrap_or_default().to_string()
        };
        let copy = sheet.copy(&CopyNames {
            drawing: true,
            symbol: &|s| ids.symbol(n, s).into(),
            pin: &|s, p| ids.pin(n, s, p).into(),
            sub: &|s| ids.sub(n, s).into(),
            thing: &|t| ids.thing(n, t).into(),
            file: &file,
        });
        let copy = copy.map_err(|why| {
            ConvertError::Design(format!("{} can't be drawn: {why}", tree.file(n).display()))
        })?;
        // The script takes them in the order of their names.
        fs::write(folder.join(format!("sheet{n:05}.SchDoc")), copy).map_err(failed)?;
    }
    let output = temp.path().join("drawings");
    fs::create_dir(&output).map_err(failed)?;
    let limit = EXPORT_LIMIT + Duration::from_secs(5 * tree.sheets.len() as u64);
    let out = draw_with_python(tool, &folder, (&output, MAX_JSON), kept_out, limit, cancel)?;
    if !out.ok {
        let said = out
            .stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty());
        let said: String = said
            .unwrap_or("it said nothing")
            .chars()
            .take(300)
            .collect();
        return Err(ConvertError::Tool(format!(
            "{name} could not draw the sheets: {said}"
        )));
    }
    #[derive(serde::Deserialize)]
    struct Answer {
        svg: Option<String>,
        problem: Option<String>,
    }
    let file = fs::File::open(output.join(DRAWINGS)).map_err(failed)?;
    let mut answers: Vec<Answer> = Vec::new();
    // A line at a time, so that only one is there twice.
    for line in BufReader::new(file.take(MAX_JSON)).split(b'\n') {
        match serde_json::from_slice(&line.map_err(failed)?) {
            Ok(answer) if answers.len() < tree.sheets.len() => answers.push(answer),
            _ => return Err(ConvertError::Tool(format!("{name} gave no drawings"))),
        }
    }
    if answers.len() < tree.sheets.len() {
        return Err(ConvertError::Tool(format!("{name} gave no drawings")));
    }
    let files: Vec<Result<Arc<Vec<u8>>, String>> = answers
        .into_iter()
        .zip(&tree.sheets)
        .map(|(answer, sheet)| match (answer.svg, answer.problem) {
            (Some(svg), _) if svg.len() as u64 > MAX_SVG => {
                Err("its drawing is larger than etchy shows".into())
            }
            (Some(svg), _) => {
                // The drawing is in mil, ten to Altium's unit.
                let page = sheet
                    .page
                    .map(|(w, h)| format!("viewBox=\"0 0 {}0 {}0\"", w, h));
                match page {
                    Some(page) if svg.lines().take(3).any(|line| line.contains(&page)) => {
                        Ok(Arc::new(svg.into_bytes()))
                    }
                    Some(_) => Err("its drawing has another size than the sheet".into()),
                    None => Err("the size of the sheet is not known".into()),
                }
            }
            (None, Some(problem)) => Err(format!("{name}: {problem}")),
            (None, None) => Err(format!("{name} did not draw it")),
        })
        .collect();
    let drawings = sheets.iter().zip(&tree.uses).map(|(sheet, used)| Drawing {
        sheet: sheet.id.clone(),
        svg: files[used.sheet].clone(),
    });
    Ok(drawings.collect())
}

fn read_drawing(
    file: &Path,
    sheet: &Sheet,
    all: &[Sheet],
    tool: &str,
    left: &mut u64,
) -> Result<Vec<u8>, String> {
    let bytes = read_up_to(file, MAX_SVG + 1).map_err(|_| format!("{tool} did not draw it"))?;
    let size = bytes.len() as u64;
    if size > MAX_SVG || size > *left {
        return Err("its drawing is larger than etchy shows".into());
    }
    *left -= size;
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).into_owned();
    let (Some(w), Some(h)) = (length(&start, "width"), length(&start, "height")) else {
        return Err(format!("{tool} drew something that is not a sheet"));
    };
    if let Some((width, height)) = sheet.page {
        if (w - width).abs() > NEAR || (h - height).abs() > NEAR {
            return Err(format!(
                "its drawing is {w:.0} x {h:.0} mm and the sheet {width:.0} x {height:.0} mm"
            ));
        }
    }
    // Each use of a sheet has part numbers of its own, so this shows a drawing of another.
    let drawn: BTreeSet<&str> = descriptions(&bytes).flat_map(parts_of).collect();
    let is_there = |s: &PlacedSymbol| drawn.contains(s.part.as_str());
    // One word can be the number of a pin, such as D1, so all parts of the other have to be.
    let is_all_there = |s: &Sheet| !s.symbols.is_empty() && s.symbols.iter().all(is_there);
    let own = sheet.symbols.iter().any(is_there);
    if !sheet.symbols.is_empty() && !own && all.iter().any(is_all_there) {
        return Err(format!("{tool} drew another sheet in its place"));
    }
    Ok(bytes)
}

/// The parts that a word can stand for. A unit of a part is written with a letter or a
/// number, in one of the ways that KiCad's settings offer: `U1B`, `U1.B`, `U1-B`, `U1_2`.
fn parts_of(text: &str) -> [&str; 3] {
    let before_unit = |is_unit: fn(char) -> bool| {
        let rest = text.trim_end_matches(is_unit);
        let without = rest.strip_suffix(['.', '-', '_']);
        (rest, without.filter(|_| rest != text))
    };
    let (plain, letter) = before_unit(|c| c.is_ascii_uppercase());
    let (_, number) = before_unit(|c| c.is_ascii_digit());
    [text, letter.unwrap_or(plain), number.unwrap_or(text)]
}

/// `width="297.0022mm"` in the first tag.
fn length(start: &str, name: &str) -> Option<f64> {
    let tag = &start[start.find("<svg")?..];
    let tag = &tag[..tag.find('>')?];
    let value = tag.split_once(&format!(" {name}=\""))?.1;
    value.split_once("mm\"")?.0.parse().ok()
}

/// KiCad writes every text that it draws as lines in plain words before them.
fn descriptions(svg: &[u8]) -> impl Iterator<Item = &str> {
    const OPEN: &[u8] = b"<desc>";
    let mut rest = svg;
    std::iter::from_fn(move || {
        let at = rest.windows(OPEN.len()).position(|w| w == OPEN)?;
        rest = &rest[at + OPEN.len()..];
        let end = rest.iter().position(|b| *b == b'<')?;
        Some(std::str::from_utf8(&rest[..end]).unwrap_or_default())
    })
}

/// The names that KiCad gets. It makes the name of each drawing from those of the sheets,
/// and a name with a slash or a colon can lead out of the folder it is to write to.
struct Names {
    /// By file, a number for each.
    stems: BTreeMap<PathBuf, String>,
    /// By the file a sheet symbol is in and its id.
    sheets: HashMap<(PathBuf, String), String>,
    /// The drawing of each use, by its id path, if no other has the same.
    drawings: BTreeMap<String, Option<String>>,
}

impl Names {
    /// The names are kept as they are if they can be. KiCad joins those of all sheets on the
    /// way with a `-`, so `USB` with `PD` in it and `USB-PD` would be one file, and many long
    /// ones are more than a file name can have. Then they are changed further.
    fn new(tree: &SheetTree) -> Self {
        let ways = [160, 40, 20, 10, 5].map(|most| [(most, true), (most, false)]);
        let mut ways = ways.into_iter().flatten().peekable();
        loop {
            let (most, dashes) = ways.next().unwrap_or((5, false));
            let (names, longest) = Self::with(tree, most, dashes);
            let is_good = longest <= LONGEST_FILE && names.drawings.values().all(Option::is_some);
            if is_good || ways.peek().is_none() {
                return names;
            }
        }
    }

    /// With at most this many bytes of each name. Also gives the bytes of the longest file name.
    fn with(tree: &SheetTree, most: usize, dashes: bool) -> (Self, usize) {
        let stems: BTreeMap<PathBuf, String> = (tree.files.iter().zip(1..))
            .map(|(file, n)| (file.clone(), format!("sheet{n}")))
            .collect();
        let mut sheets = HashMap::new();
        for (file, links) in &tree.links {
            let mut used = BTreeSet::new();
            for (written, _) in links {
                let plain = harmless(&written.name, most);
                let plain = match dashes {
                    true => plain,
                    false => plain.replace('-', "_"),
                };
                let mut name = plain.clone();
                let mut n = 2;
                while !used.insert(name.to_lowercase()) {
                    name = format!("{plain}_{n}");
                    n += 1;
                }
                sheets.insert((file.clone(), written.uuid.clone()), name);
            }
        }

        // KiCad joins the names of the root's file and of every sheet on the way.
        let mut stem_of: HashMap<&str, String> = HashMap::new();
        let files: HashMap<&str, &PathBuf> = tree
            .uses
            .iter()
            .map(|u| (u.id_path.as_str(), &u.file))
            .collect();
        // A sheet comes after the one it is on.
        for used in &tree.uses {
            let path = used.id_path.as_str();
            let above = path
                .rsplit_once('/')
                .filter(|(above, _)| stem_of.contains_key(above));
            let stem = match above {
                Some((above, id)) => {
                    let name = sheets.get(&(files[above].clone(), id.to_string()));
                    let name = name.map_or("", String::as_str);
                    format!("{}-{name}", stem_of[above])
                }
                None => stems[&used.file].clone(),
            };
            stem_of.insert(path, stem);
        }
        let mut count: HashMap<String, usize> = HashMap::new();
        for stem in stem_of.values() {
            // Windows takes names that differ in capitals for the same.
            *count.entry(stem.to_lowercase()).or_default() += 1;
        }
        let longest = stem_of.values().map(String::len).max().unwrap_or(0);
        let drawings = stem_of.iter().map(|(path, stem)| {
            let alone = count[&stem.to_lowercase()] == 1;
            (path.to_string(), alone.then(|| format!("{stem}.svg")))
        });
        let drawings = drawings.collect();
        let names = Self {
            stems,
            sheets,
            drawings,
        };
        (names, longest)
    }

    fn drawing(&self, id_path: &str) -> Option<&str> {
        self.drawings.get(id_path)?.as_deref()
    }
}

/// Bytes of a file name without its end. Linux takes 255, and Windows 260 with all folders.
const LONGEST_FILE: usize = 150;

/// The name without what a file name can't have or a text variable needs, and not longer than
/// this many bytes. The viewer shows the real one above the drawing.
fn harmless(name: &str, most: usize) -> String {
    const LONGEST: usize = 40;
    let mut plain = String::new();
    for c in name.chars().take(LONGEST) {
        let c = match c {
            c if c.is_alphanumeric() || " -_+=,()".contains(c) => c,
            _ => '_',
        };
        if plain.len() + c.len_utf8() > most {
            break;
        }
        plain.push(c);
    }
    match plain.trim() {
        "" => "_".into(),
        name => name.into(),
    }
}

/// Writes the copy and gives the way to its root.
fn copy(
    tree: &SheetTree,
    names: &Names,
    to: &Path,
    cancel: &Cancel,
) -> Result<PathBuf, ConvertError> {
    let failed = |e| ConvertError::file(&env::temp_dir(), e);
    let stem = |file: &Path| {
        names.stems.get(file).ok_or_else(|| {
            // Every sheet was read before, so this can't be.
            ConvertError::Design(format!("{} was not read", file.display()))
        })
    };
    for (file, bytes) in &tree.contents {
        if cancel.is_cancelled() {
            return Err(ConvertError::Cancelled);
        }
        let mut sheets = Vec::new();
        for (written, sheet) in tree.links.get(file).into_iter().flatten() {
            let name = names.sheets.get(&(file.clone(), written.uuid.clone()));
            let name = name.map_or("_", String::as_str);
            sheets.push((&**written, name, format!("{}.kicad_sch", stem(sheet)?)));
        }
        let bytes = with_names(bytes, &sheets);
        fs::write(to.join(format!("{}.kicad_sch", stem(file)?)), bytes).map_err(failed)?;
    }
    let root = tree.files.first().map_or(Path::new(""), PathBuf::as_path);
    let root_stem = stem(root)?;
    if let Some(project) = &tree.project {
        let opener = Opener::new(root);
        let name = |name: &str| Ok(format!("{}.kicad_sch", stem(&opener.named(root, name)?)?));
        // Top-level sheets have their names here.
        let mut project = project.clone();
        let tops = project.pointer_mut("/schematic/top_level_sheets");
        for (n, top) in (1..).zip(tops.and_then(|t| t.as_array_mut()).into_iter().flatten()) {
            if let Some(top) = top.as_object_mut() {
                top.insert("name".into(), format!("top{n}").into());
            }
        }
        let project = without_paths(&project, name)?;
        fs::write(to.join(format!("{root_stem}.kicad_pro")), project).map_err(failed)?;
    }
    Ok(to.join(format!("{root_stem}.kicad_sch")))
}

/// Writes the name and the file of each sheet anew. The name keeps its place and its look,
/// and the file, which would show etchy's own name, is hidden. Other properties are
/// written as plain text, as they are for the netlist, and hidden too.
fn with_names(bytes: &[u8], sheets: &[(&Written, &str, String)]) -> Vec<u8> {
    let mut changes = Vec::new();
    for (written, name, file) in sheets {
        let hidden = "(at 0 0 0) (effects (font (size 1.27 1.27)) hide)";
        let look = written
            .name_look
            .iter()
            .filter_map(|part| bytes.get(part.clone()));
        let look: String = look.map(String::from_utf8_lossy).collect();
        let mut all = format!(
            "(property \"Sheetname\" {} {})(property \"Sheetfile\" {} {hidden})",
            quoted(name),
            if look.is_empty() { hidden } else { &look },
            quoted(file)
        );
        for (name, text) in &written.others {
            all += &format!("(property {} {} {hidden})", quoted(name), quoted(text));
        }
        let mut all = Some(all);
        for place in &written.places {
            changes.push((place, all.take().unwrap_or_default()));
        }
    }
    changes.sort_by_key(|(at, _)| at.start);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_name_leads_out_of_the_folder() {
        for (name, expected) in [
            ("Power", "Power"),
            ("USB-C (left)", "USB-C (left)"),
            ("ünï", "ünï"),
            ("../../x", "______x"),
            ("C:D", "C_D"),
            ("a\\b", "a_b"),
            ("${SHEETNAME}", "__SHEETNAME_"),
            ("a.b", "a_b"),
            ("\u{202e}x\n", "_x_"),
            ("", "_"),
            ("  ", "_"),
        ] {
            assert_eq!(harmless(name, 160), expected, "{name:?}");
        }
        assert_eq!(harmless(&"x".repeat(500), 160).len(), 40);
        assert_eq!(harmless("電源回路", 10), "電源回");
    }

    #[test]
    fn a_unit_is_known_in_every_way_kicad_writes_it() {
        for text in [
            "U1", "U1B", "U1.B", "U1-B", "U1_B", "U1.2", "U1-12", "U1_2", "U1AB",
        ] {
            assert!(parts_of(text).contains(&"U1"), "{text}");
        }
        for text in ["U12", "U2", "U1b", "XU1", "U1..B"] {
            assert!(!parts_of(text).contains(&"U1"), "{text}");
        }
    }

    #[test]
    fn the_size_of_a_drawing_is_read() {
        let svg = "<?xml?>\n<svg\n  version=\"1.1\"\n  width=\"297.0022mm\" height=\"210.0072mm\" x=\"1\">";
        assert_eq!(length(svg, "width"), Some(297.0022));
        assert_eq!(length(svg, "height"), Some(210.0072));
        assert_eq!(length("<svg width=\"5px\">", "width"), None);
        assert_eq!(length("text", "width"), None);
    }

    #[test]
    fn the_words_of_a_drawing_are_found() {
        let svg = b"<desc>R1</desc><g><desc>10k</desc><desc>R2";
        assert_eq!(descriptions(svg).collect::<Vec<_>>(), ["R1", "10k"]);
    }
}
