//! Tests against a real KiCad 9 or 10. They run when `ETCHY_TEST_KICAD` is set,
//! and then fail if no KiCad is found, so they can't be skipped by accident.
//!
//! `ETCHY_CORPUS` names the `schematics` folder when the tests run on another
//! computer than the one that built them. `ETCHY_KICAD_DEMOS` may name KiCad's
//! demo folder, to read every schematic in it as well.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use etchy_convert::{
    compare_schematics, draw_sheets, find_kicad, load_schematic, read_kicad_netlist, run, Cancel,
    FindOptions, Netlist, Output, Tool,
};

fn kicad() -> Option<Tool> {
    env::var_os("ETCHY_TEST_KICAD")?;
    let tool = find_kicad(&FindOptions::default()).expect("ETCHY_TEST_KICAD needs a KiCad");
    eprintln!("using KiCad {} from {}", tool.version, tool.path.display());
    Some(tool)
}

fn corpus() -> PathBuf {
    let here = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../corpus/native/kicad/schematics"
    );
    env::var_os("ETCHY_CORPUS").map_or(here.into(), PathBuf::from)
}

/// KiCad 10 or newer.
fn has_variants(tool: &Tool) -> bool {
    !tool.version.starts_with("9.")
}

/// Every file below a folder, with its content.
fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// Compares a case and returns the summary, or the error. The lines about KiCad's version
/// and that there is no board are left out.
fn outcome(tool: &Tool, case: &Path) -> Result<String, String> {
    let load = |side: &str| {
        let file = case.join(side).join("main.kicad_sch");
        load_schematic(&file, tool, &Cancel::default()).map_err(|e| e.to_string())
    };
    let report = compare_schematics(&load("old")?, &load("new")?).map_err(|e| e.to_string())?;
    let read_with = format!("Read with KiCad {}\n", tool.version);
    let text = report.summary();
    assert!(text.contains(&read_with), "{text}");
    // KiCad 9 says this when the units of one part differ, and KiCad 10 does not.
    let units = "KiCad: Warning: schematic has annotation errors";
    let no_board = "Board not checked: there is no board of the same name beside the schematic";
    assert!(text.contains(no_board), "{text}");
    let left_out = [read_with.trim_end(), no_board];
    let lines = text
        .lines()
        .filter(|l| !l.contains(units) && !left_out.contains(l));
    Ok(lines.map(|l| format!("{l}\n")).collect())
}

#[test]
fn every_fixture_gives_the_expected_list() {
    let Some(tool) = kicad() else { return };
    let before = contents(&corpus());
    let mut cases = 0;
    let mut wrong = Vec::new();
    for entry in fs::read_dir(corpus()).unwrap() {
        let case = entry.unwrap().path();
        let Ok(expected) = fs::read_to_string(case.join("expected.txt")) else {
            continue;
        };
        cases += 1;
        let mut expected = expected.replace("\r\n", "\n");
        let text = fs::read_to_string(case.join("new/main.kicad_sch")).unwrap();
        if text.contains("(generator_version \"10.0\")") && !has_variants(&tool) {
            // KiCad 9 can't open a file from KiCad 10.
            expected = "ERROR\nwas saved by KiCad 10.0\n".into();
        }
        let got = outcome(&tool, &case);
        let good = match (expected.strip_prefix("ERROR\n"), &got) {
            (Some(parts), Err(e)) => parts.lines().all(|part| e.contains(part)),
            (None, Ok(text)) => *text == expected,
            _ => false,
        };
        if !good {
            wrong.push(format!("{}:\n{expected}got:\n{got:?}", case.display()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    assert_eq!(cases, 35);
    // KiCad writes beside what it opens, so this shows it only saw the copy.
    assert!(contents(&corpus()) == before, "the fixtures were changed");
}

/// A symbol in a fixture: its text, and where that is in the file.
struct Symbol {
    part: String,
    start: usize,
    text: String,
}

/// The symbols of a sheet, as `make_fixtures.py` lays them out.
fn symbols(sheet: &str) -> Vec<Symbol> {
    let mut found = Vec::new();
    for (start, _) in sheet.match_indices("\t(symbol (lib_id") {
        let length = sheet[start..].find("\n\t)").unwrap() + 3;
        let text = &sheet[start..start + length];
        let part = text.split("(reference \"").nth(1).unwrap();
        found.push(Symbol {
            part: part.split('"').next().unwrap().to_string(),
            start,
            text: text.to_string(),
        });
    }
    found
}

/// Every way to change one field or switch of a symbol, with a name for it.
fn edits(symbol: &str, kicad_10: bool) -> Vec<(String, String)> {
    let mut edits = Vec::new();
    // Each property, the ones KiCad always has and the user's.
    for (at, _) in symbol.match_indices("(property ") {
        let line = &symbol[at..at + symbol[at..].find('\n').unwrap()];
        let mut quoted = line.split('"');
        let (name, value) = (quoted.nth(1).unwrap(), quoted.nth(1).unwrap());
        if name == "Reference" {
            continue; // See `what_an_edit_does_not_change`.
        }
        for new in [format!("{value}x"), format!("{value} ")] {
            let line_now = line.replacen(&format!("\"{value}\" (at"), &format!("\"{new}\" (at"), 1);
            assert_ne!(line, line_now);
            let now = format!("{}{line_now}{}", &symbol[..at], &symbol[at + line.len()..]);
            edits.push((format!("{name} to {new:?}"), now));
        }
        if !["Value", "Footprint", "Datasheet", "Description"].contains(&name) {
            let now = symbol.replacen(&format!("{line}\n"), "", 1);
            edits.push((format!("without {name}"), now));
        }
    }
    let first = symbol.find("(property ").unwrap();
    for kind in ["", "private "] {
        let field = format!("(property {kind}\"Extra\" \"1\" (at 0 0 0))\n\t\t");
        let now = format!("{}{field}{}", &symbol[..first], &symbol[first..]);
        edits.push((format!("a new {kind}field"), now));
    }
    // Each switch of the symbol itself, which come before the first property.
    for switch in ["exclude_from_sim", "in_bom", "on_board", "dnp"] {
        let (yes, no) = (format!("({switch} yes)"), format!("({switch} no)"));
        let (head, rest) = symbol.split_at(first);
        let now = if head.contains(&yes) {
            head.replacen(&yes, &no, 1)
        } else {
            head.replacen(&no, &yes, 1)
        };
        assert_ne!(head, now);
        edits.push((switch.into(), now + rest));
    }
    if kicad_10 {
        let now = symbol.replacen("(in_bom", "(in_pos_files no) (in_bom", 1);
        edits.push(("in_pos_files".into(), now));
        // What a variant says, added to those that are there.
        let settings = [
            "(dnp yes)",
            "(exclude_from_sim yes)",
            "(in_bom no)",
            "(on_board no)",
            "(in_pos_files no)",
            "(field (name \"Value\") (value \"other\"))",
            "(field (name \"Extra\") (value \"other\"))",
        ];
        for setting in settings {
            let at = symbol.find("(reference ").unwrap();
            let at = at + symbol[at..].find('\n').unwrap();
            let variant = format!(" (variant (name \"Added\") {setting})");
            let now = format!("{}{variant}{}", &symbol[..at], &symbol[at..]);
            edits.push((format!("variant with {setting}"), now));
        }
        for (at, _) in symbol.match_indices("(variant ") {
            let line = &symbol[at..at + symbol[at..].find('\n').unwrap()];
            edits.push((format!("without {line}"), symbol.replacen(line, "", 1)));
        }
    }
    let library = symbol.split('"').nth(1).unwrap();
    let now = symbol.replacen(library, &library.replace("test:", "other:"), 1);
    edits.push(("another library symbol".into(), now));
    edits
}

/// Edits each field and each switch of each symbol in the fixtures, one at a time.
/// Every edit has to be listed, on the part it was made to.
#[test]
fn no_edit_to_a_symbol_goes_unlisted() {
    let Some(tool) = kicad() else { return };
    let mut seen = BTreeSet::new();
    let mut work = Vec::new();
    for entry in fs::read_dir(corpus()).unwrap() {
        let old = entry.unwrap().path().join("old");
        let Ok(main) = fs::read_to_string(old.join("main.kicad_sch")) else {
            continue;
        };
        let kicad_10 = main.contains("(generator_version \"10.0\")");
        if kicad_10 && !has_variants(&tool) {
            continue;
        }
        // Each text variable of the project, changed and taken away.
        let project = fs::read_to_string(old.join("main.kicad_pro")).unwrap();
        let project: serde_json::Value = serde_json::from_str(&project).unwrap();
        for (name, _) in project["text_variables"].as_object().into_iter().flatten() {
            let mut changed = project.clone();
            changed["text_variables"][name] = "another text".into();
            let mut without = project.clone();
            without["text_variables"]
                .as_object_mut()
                .unwrap()
                .remove(name);
            for (what, now) in [("changed", changed), ("removed", without)] {
                let what = format!("variable {name} {what}");
                let path = PathBuf::from("main.kicad_pro");
                work.push((old.clone(), path, String::new(), what, now.to_string()));
            }
        }
        for sheet in contents(&old).into_keys() {
            if sheet.extension() != Some(OsStr::new("kicad_sch")) {
                continue;
            }
            let text = fs::read_to_string(&sheet).unwrap().replace("\r\n", "\n");
            for symbol in symbols(&text) {
                // Many cases start from the same symbols. A part with two units is
                // done in each case, since what the other unit has matters.
                let twice = symbol.part.starts_with('U') && text.contains("DUAL\") (at");
                let key = (kicad_10, symbol.text.clone(), twice.then(|| old.clone()));
                // KiCad leaves this one out, and etchy says so.
                if symbol.part.starts_with('#') || !seen.insert(key) {
                    continue;
                }
                let path = sheet.strip_prefix(&old).unwrap().to_path_buf();
                for (what, now) in edits(&symbol.text, kicad_10) {
                    let end = symbol.start + symbol.text.len();
                    let edited = format!("{}{now}{}", &text[..symbol.start], &text[end..]);
                    // The other library has the same symbols.
                    let library = text.find("\t(lib_symbols").unwrap();
                    let library_end = library + text[library..].find("\n\t)").unwrap();
                    let symbols = &text[library + "\t(lib_symbols".len()..library_end];
                    let other = symbols.replace("(symbol \"test:", "(symbol \"other:");
                    let edited = edited.replacen(symbols, &format!("{symbols}{other}"), 1);
                    work.push((old.clone(), path.clone(), symbol.part.clone(), what, edited));
                }
            }
        }
    }
    eprintln!("{} edits", work.len());
    assert!(work.len() > 300, "{}", work.len());

    let load = |file: &Path| load_schematic(file, &tool, &Cancel::default());
    let designs: BTreeSet<PathBuf> = work.iter().map(|w| w.0.clone()).collect();
    let before: BTreeMap<PathBuf, _> = designs
        .into_iter()
        .map(|d| (d.clone(), load(&d.join("main.kicad_sch")).unwrap()))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    let one = || {
        while let Some((old, path, part, what, edited)) =
            work.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        {
            let folder = copy_of(old);
            fs::write(folder.path().join(path), edited).unwrap();
            let result = load(&folder.path().join("main.kicad_sch"))
                .and_then(|new| compare_schematics(&before[old], &new));
            let case = format!("{} {part}: {what}", old.display());
            let problem = match result {
                Err(e) => format!("{case}: {e}"),
                Ok(r) if !r.any_changes() => format!("{case}: not listed"),
                Ok(r) if !r.summary().contains(part.as_str()) => format!("{case}: on another part"),
                Ok(_) => continue,
            };
            wrong.lock().unwrap().push(problem);
        }
    };
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(8)
        {
            s.spawn(one);
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(
        wrong.is_empty(),
        "{} edits:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Files from KiCad 6, 7 and 8, whose sheets have other names for their properties and
/// numbers on them. The one with a number that means "file" is not the file.
#[test]
fn files_of_older_versions_read_the_same() {
    let Some(tool) = kicad() else { return };
    let load = |file: &Path| load_schematic(file, &tool, &Cancel::default());
    // KiCad gives the parts on a sheet the sheet's own fields, so both have this one.
    let decoy = |more: &str| {
        format!("(property \"Decoy\" \"r1.kicad_sch\"{more} (at 0 0 0))\n(property \"")
    };
    let source = copy_of(&corpus().join("sub-sheet/old"));
    let source = source.path();
    let main = source.join("main.kicad_sch");
    let text = fs::read_to_string(&main).unwrap();
    let named = "(property \"Sheetname";
    let with_decoy = text.replace(named, &format!("{}Sheetname", decoy("")));
    assert_ne!(text, with_decoy);
    fs::write(&main, with_decoy).unwrap();
    let before = load(&main).unwrap();
    for version in ["20211123", "20230121", "20231120"] {
        let folder = copy_of(source);
        for file in ["main.kicad_sch", "psu.kicad_sch"] {
            let text = fs::read_to_string(folder.path().join(file)).unwrap();
            let text = text
                .replace("(version 20250114)", &format!("(version {version})"))
                .replace(" (generator_version \"9.0\")", "")
                .replace("(embedded_fonts no)", "")
                .replace(&decoy(""), &decoy(" (id 1)"))
                .replace("\"Sheetname\"", "\"Sheet name\"")
                .replace("\"Sheetfile\"", "\"Sheet file\"");
            fs::write(folder.path().join(file), text).unwrap();
        }
        let old = load(&folder.path().join("main.kicad_sch")).unwrap();
        assert_eq!(old.circuit, before.circuit, "{version}");
    }
    let folder = copy_of(source);
    let main = folder.path().join("main.kicad_sch");
    let text = fs::read_to_string(&main).unwrap();
    fs::write(
        &main,
        text.replace("(version 20250114)", "(version 20200310)"),
    )
    .unwrap();
    assert!(load(&main)
        .unwrap_err()
        .to_string()
        .contains("before KiCad 6"));
}

/// A design in `a/b/design` and, beside `a`, a sheet with other parts that no name in the
/// design may lead KiCad to. The name of the sheet is in the main sheet, or in the
/// project's list of top-level sheets.
struct Outside {
    folder: tempfile::TempDir,
}

impl Outside {
    fn new(name: &str, listed: bool) -> Self {
        let source = corpus().join("sub-sheet/old");
        let new = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        let main = fs::read_to_string(source.join("main.kicad_sch")).unwrap();
        let quoted = serde_json::json!(name).to_string();
        let mut project = serde_json::json!({ "text_variables": { "QQ": new.path("out") } });
        let main = if listed {
            let id = |n: u8| format!("00000000-0000-4000-8000-00000000000{n}");
            project["schematic"]["top_level_sheets"] = serde_json::json!([
                { "uuid": id(1), "name": "main", "filename": "main.kicad_sch" },
                { "uuid": id(2), "name": "psu", "filename": name },
            ]);
            without_sheet(&main)
        } else {
            main.replace("\"psu.kicad_sch\"", &quoted)
        };
        new.write("a/b/design/main.kicad_sch", &main);
        new.write("a/b/design/main.kicad_pro", &project.to_string());
        let evil = new.psu().replace("\"R4\"", "\"R94\"");
        new.write("out/evil.kicad_sch", &evil.replace("\"R5\"", "\"R95\""));
        new.write("out/psu.kicad_sch", &evil.replace("\"R5\"", "\"R95\""));
        new
    }

    fn psu(&self) -> String {
        fs::read_to_string(corpus().join("sub-sheet/old/psu.kicad_sch")).unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Changes the file that names the sheets.
    fn edit(&self, edit: impl Fn(&str) -> String) {
        let path = self.path("a/b/design/main.kicad_sch");
        let text = fs::read_to_string(&path).unwrap();
        let new = edit(&text);
        assert_ne!(text, new);
        fs::write(path, new).unwrap();
    }

    fn parts(&self, tool: &Tool) -> Result<BTreeSet<String>, String> {
        let main = self.path("a/b/design/main.kicad_sch");
        let loaded = load_schematic(&main, tool, &Cancel::default());
        let loaded = loaded.map_err(|e| e.to_string())?;
        Ok(loaded.circuit.parts().keys().cloned().collect())
    }

    /// Whether KiCad opens the outside sheet if it gets the design itself.
    fn is_opened_by_kicad(&self, tool: &Tool) -> bool {
        self.raw_netlist(tool).contains("\"R94\"")
    }

    fn raw_netlist(&self, tool: &Tool) -> String {
        let out = self.path("netlist.xml");
        let main = self.path("a/b/design/main.kicad_sch");
        let args = [
            "sch", "export", "netlist", "--format", "kicadxml", "--output",
        ];
        let mut args = args.map(OsStr::new).to_vec();
        args.extend([out.as_os_str(), main.as_os_str()]);
        run(tool, &args, Duration::from_secs(120), &Cancel::default()).unwrap();
        fs::read_to_string(out).unwrap()
    }
}

/// Whether this KiCad reads the project's list of top-level sheets. 10.0.9 does. 9 and
/// 10.0.5 leave all but the first out, and etchy then stops.
fn reads_lists(tool: &Tool) -> bool {
    let plain = Outside::new("psu.kicad_sch", true);
    plain.write("a/b/design/psu.kicad_sch", &plain.psu());
    plain.raw_netlist(tool).contains("\"R4\"")
}

/// The main sheet without its one sheet symbol.
fn without_sheet(main: &str) -> String {
    let start = main.find("(sheet ").or(main.find("(sheet\n")).unwrap();
    let mut open = 0;
    let end = main[start..].find(|c| {
        open += i32::from(c == '(') - i32::from(c == ')');
        open == 0
    });
    format!("{}{}", &main[..start], &main[start + end.unwrap() + 1..])
}

/// Designs that make KiCad itself open a file outside of them, while the name looks like
/// that of a file inside. etchy has to stop before it runs KiCad.
#[test]
fn a_design_can_not_lead_kicad_elsewhere() {
    let Some(tool) = kicad() else { return };
    let (ten, lists) = (has_variants(&tool), reads_lists(&tool));
    for listed in [false, true] {
        // Before KiCad 6 the second property is the file, whatever its name.
        let old = Outside::new("psu.kicad_sch", listed);
        old.write("a/b/design/psu.kicad_sch", &old.psu());
        let evil = old.path("out/evil.kicad_sch").display().to_string();
        let evil = evil.replace('\\', "/");
        old.edit(|text| {
            let property =
                format!("(property \"X\" \"{evil}\" (at 0 0 0)) (property \"Sheetfile\"");
            text.replace("(version 20250114)", "(version 20200310)")
                .replace("(property \"Sheetfile\"", &property)
        });
        if !listed {
            assert!(old.is_opened_by_kicad(&tool));
        }
        assert!(old.parts(&tool).unwrap_err().contains("before KiCad 6"));

        if cfg!(unix) {
            let name = r"..\..\..\out\evil.kicad_sch";
            let back = Outside::new(name, listed);
            back.write(&format!("a/b/design/{name}"), &back.psu());
            assert!((listed && !lists) || back.is_opened_by_kicad(&tool));
            assert!(back.parts(&tool).unwrap_err().contains("rename"));
        }

        for (name, by_kicad) in [
            ("${QQ}/psu.kicad_sch", ten && !listed),
            // This one is not tried on KiCad: it opens the home folder.
            ("~/psu.kicad_sch", false),
        ] {
            let design = Outside::new(name, listed);
            design.write(&format!("a/b/design/{name}"), &design.psu());
            assert!(!by_kicad || design.is_opened_by_kicad(&tool), "{name}");
            let e = design.parts(&tool).unwrap_err();
            assert!(e.contains(name) && e.contains("KiCad"), "{e}");
        }
    }
}

/// Odd names that are only names. KiCad reads etchy's copy, so what it makes of them does
/// not matter.
#[test]
fn odd_sheet_names_give_the_right_sheet() {
    let Some(tool) = kicad() else { return };
    let expected: BTreeSet<String> = ["C1", "C2", "R1", "R2", "R3", "R4", "R5", "U1"]
        .map(String::from)
        .into();
    let lists = reads_lists(&tool);
    for listed in [false, true] {
        for name in [
            r"sub\psu.kicad_sch",
            "sub/psu.kicad_sch",
            "$QQ/psu.kicad_sch",
            "$(QQ)/psu.kicad_sch",
            "%QQ%/psu.kicad_sch",
            "~x.kicad_sch",
            "@{1+1}.kicad_sch",
            "a{slash}b.kicad_sch",
            "../../psu.kicad_sch",
        ] {
            let design = Outside::new(name, listed);
            let file = format!("a/b/design/{}", name.replace('\\', "/"));
            design.write(&file, &design.psu());
            // Other fields of a sheet stay, as text.
            if !listed {
                let evil = design.path("out/evil.kicad_sch").display().to_string();
                let evil = evil.replace('\\', "/");
                design.edit(|text| {
                    let more =
                        format!("(property \"X\" \"{evil}\" (at 0 0 0)) (property \"Sheetname\"");
                    text.replace("(property \"Sheetname\"", &more)
                });
            }
            match design.parts(&tool) {
                Ok(parts) => assert_eq!(parts, expected, "{name}"),
                Err(e) => assert!(listed && !lists, "{name}: {e}"),
            }
        }
    }
}

/// The name of the copy is new on each run. It must not get into the result, also not
/// through KiCad 10's calculations.
#[test]
fn names_of_the_copy_do_not_show() {
    let Some(tool) = kicad() else { return };
    let load = |text: &str| {
        let folder = copy_of(&corpus().join("sub-sheet/old"));
        for (file, part) in [("main", "R1"), ("psu", "R4")] {
            let path = folder.path().join(format!("{file}.kicad_sch"));
            let old = fs::read_to_string(&path).unwrap();
            let reference = format!("(property \"Reference\" \"{part}\"");
            let text = text.replace('"', "\\\"");
            let more = format!("(property \"X\" \"{text}\" (at 0 0 0)) {reference}");
            let new = old.replacen(&reference, &more, 1);
            assert_ne!(old, new);
            fs::write(path, new).unwrap();
        }
        let loaded = load_schematic(
            &folder.path().join("main.kicad_sch"),
            &tool,
            &Cancel::default(),
        );
        let loaded = loaded.map_err(|e| e.to_string())?;
        let field = |part: &str| loaded.circuit.parts()[part].fields["X"].clone();
        let shown = (field("R1"), field("R4"));
        Ok::<_, String>((shown, loaded.circuit, loaded.warnings))
    };
    let all = "${FILENAME} ${FILEPATH} ${SHEETFILE} ${PROJECTNAME} etchy-s00001";
    let (first, second) = (load(all).unwrap(), load(all).unwrap());
    assert_eq!(first.1, second.1);
    assert_eq!(first.2, second.2);
    let (main, psu) = &first.0;
    for text in [main, psu] {
        assert!(text.ends_with(" main etchy-s00001"), "{text}");
        assert!(text.contains(".kicad_sch "), "{text}");
    }
    assert!(main.starts_with("main.kicad_sch main.kicad_sch "), "{main}");
    assert!(psu.contains("psu.kicad_sch"), "{psu}");

    let changed = "@{upper(\"${FILENAME}\")}";
    if has_variants(&tool) {
        assert!(load(changed).unwrap_err().contains("calculation"));
    } else {
        let (shown, ..) = load(changed).unwrap();
        assert_eq!(shown.0, "@{upper(\"main.kicad_sch\")}");
    }
    // A calculation alone is fine.
    assert!(load("@{1+1}").is_ok());
}

/// A sheet given by its whole path, as KiCad writes for one on another drive. KiCad
/// gets the way to etchy's copy instead and reads the same.
#[test]
fn a_whole_path_to_a_sheet_works() {
    let Some(tool) = kicad() else { return };
    let load = |file: &Path| load_schematic(file, &tool, &Cancel::default()).unwrap();
    let folder = copy_of(&corpus().join("sub-sheet/old"));
    let main = folder.path().join("main.kicad_sch");
    let before = load(&main);
    let text = fs::read_to_string(&main).unwrap();
    let whole = folder.path().join("psu.kicad_sch").display().to_string();
    let now = text.replace(
        "\"psu.kicad_sch\"",
        &format!("\"{}\"", whole.replace('\\', "/")),
    );
    assert_ne!(text, now);
    fs::write(&main, now).unwrap();
    assert_eq!(load(&main).circuit, before.circuit);
}

/// The exceptions, which docs/TRUST.md lists. Each of these really does not change
/// the circuit that KiCad reads.
#[test]
fn what_an_edit_does_not_change() {
    let Some(tool) = kicad() else { return };
    let old = corpus().join("value/old");
    let load = |file: &Path| load_schematic(file, &tool, &Cancel::default()).unwrap();
    let before = load(&old.join("main.kicad_sch"));
    type Edit = fn(&str) -> String;
    let edits: [(&str, Edit); 3] = [
        // The number is kept for each place a sheet is used. This is a copy of the
        // last one shown.
        ("the shown number", |s| {
            s.replacen("\"Reference\" \"R1\"", "\"Reference\" \"R9\"", 1)
        }),
        ("a drawn position", |s| {
            s.replacen(
                "\"Value\" \"10k\" (at 127.0",
                "\"Value\" \"10k\" (at 130.0",
                1,
            )
        }),
        ("an empty field", |s| {
            s.replacen("\"Datasheet\" \"\"", "\"Datasheet\" \"~\"", 1)
        }),
    ];
    for (what, edit) in edits {
        let folder = copy_of(&old);
        let file = folder.path().join("main.kicad_sch");
        let text = fs::read_to_string(&file).unwrap();
        let found = symbols(&text);
        let r1 = &found.iter().find(|s| s.part == "R1").unwrap().text;
        let now = edit(r1);
        assert_ne!(*r1, now, "{what}");
        fs::write(&file, text.replacen(r1, &now, 1)).unwrap();
        let report = compare_schematics(&before, &load(&file)).unwrap();
        // KiCad 9 tells `~` from an empty field.
        let listed = what == "an empty field" && !has_variants(&tool);
        assert_eq!(report.any_changes(), listed, "{what}: {}", report.summary());
    }
}

fn copy_of(source: &Path) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    for (path, bytes) in contents(source) {
        let copy = folder.path().join(path.strip_prefix(source).unwrap());
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(copy, bytes).unwrap();
    }
    folder
}

/// Runs KiCad on a copy of a fixture, without any of etchy's checks.
fn raw(tool: &Tool, case: &str, more: &[&str]) -> (Output, tempfile::TempDir) {
    let folder = copy_of(&corpus().join(case));
    let output = folder.path().join("out");
    let input = folder.path().join("main.kicad_sch");
    let mut args = ["sch", "export", "netlist"].map(OsStr::new).to_vec();
    args.extend(more.iter().map(OsStr::new));
    args.extend([
        OsStr::new("--output"),
        output.as_os_str(),
        input.as_os_str(),
    ]);
    let out = run(tool, &args, Duration::from_secs(120), &Cancel::default()).unwrap();
    (out, folder)
}

fn raw_netlist(tool: &Tool, case: &str) -> (Output, Netlist) {
    let (out, folder) = raw(tool, case, &["--format", "kicadxml"]);
    let xml = fs::read(folder.path().join("out")).unwrap();
    (out, read_kicad_netlist(&xml).unwrap())
}

/// What KiCad said, without the complaint about its own lock file that it makes
/// when several copies start at once.
fn said(out: &Output) -> String {
    let lines = out.stdout.lines().chain(out.stderr.lines());
    let lines = lines.filter(|l| !l.contains("lock file") && !l.starts_with("Fontconfig"));
    lines.collect::<Vec<_>>().join("\n")
}

/// What KiCad gets wrong without failing. If one of these tests breaks with a new
/// KiCad, the check in etchy that covers it can be looked at again.
mod known_kicad_behaviour {
    use super::*;

    #[test]
    fn a_missing_sheet_file_is_not_reported() {
        let Some(tool) = kicad() else { return };
        let (out, netlist) = raw_netlist(&tool, "missing-sheet/new");
        assert!(out.ok);
        assert_eq!(said(&out), "");
        // The sheet is listed all the same, but not its three parts.
        assert_eq!(netlist.sheets.len(), 2);
        assert_eq!(netlist.circuit.parts().len(), 5);
    }

    #[test]
    fn one_of_two_parts_with_one_designator_is_dropped() {
        let Some(tool) = kicad() else { return };
        let (out, netlist) = raw_netlist(&tool, "duplicate-designator/new");
        assert!(out.ok);
        let parts: Vec<_> = netlist.circuit.parts().keys().collect();
        assert_eq!(parts, ["C1", "R1", "R2", "U1"]);
    }

    #[test]
    fn a_pin_number_used_twice_is_not_reported() {
        let Some(tool) = kicad() else { return };
        let (out, netlist) = raw_netlist(&tool, "duplicate-pin/new");
        assert!(out.ok);
        assert_eq!(said(&out), "");
        let on: BTreeSet<&str> = netlist
            .circuit
            .nets()
            .values()
            .filter(|n| n.pins.iter().any(|p| p.part == "J1"))
            .map(|n| n.name.as_str())
            .collect();
        assert_eq!(on, BTreeSet::from(["3V3", "SCK_MCU"]));
    }

    #[test]
    fn the_default_format_leaves_out_parts_not_on_the_board() {
        let Some(tool) = kicad() else { return };
        let (out, folder) = raw(&tool, "not-on-board/new", &[]);
        assert!(out.ok);
        let text = fs::read_to_string(folder.path().join("out")).unwrap();
        assert!(text.contains(r#"(ref "R2")"#));
        assert!(!text.contains(r#"(comp (ref "R3")"#) && !text.contains("(comp\n(ref \"R3\")"));
        let (_, netlist) = raw_netlist(&tool, "not-on-board/new");
        assert!(netlist.circuit.parts().contains_key("R3"));
    }

    #[test]
    fn the_variant_option_changes_nothing() {
        let Some(tool) = kicad().filter(has_variants) else {
            return;
        };
        let without_date = |more: &[&str]| -> Vec<String> {
            let (out, folder) = raw(&tool, "variant/new", more);
            assert!(out.ok);
            let text = fs::read_to_string(folder.path().join("out")).unwrap();
            let same = |l: &&str| !l.contains("<date>") && !l.contains("<source>");
            text.lines().filter(same).map(String::from).collect()
        };
        let base = without_date(&["--format", "kicadxml"]);
        for name in ["Lite", "no such variant"] {
            let variant = without_date(&["--format", "kicadxml", "--variant", name]);
            assert!(base == variant, "--variant {name} now makes a difference");
        }
    }

    #[test]
    fn a_variant_that_takes_a_part_off_the_board_is_not_listed() {
        let Some(tool) = kicad().filter(has_variants) else {
            return;
        };
        let (_, netlist) = raw_netlist(&tool, "variant/new");
        let pro = &netlist.circuit.variants()["Pro"];
        assert!(pro.contains_key("C1") && !pro.contains_key("R2"));
    }

    #[test]
    fn kicad_10_writes_beside_the_schematic() {
        let Some(tool) = kicad().filter(has_variants) else {
            return;
        };
        let (_, folder) = raw(&tool, "value/new", &["--format", "kicadxml"]);
        assert!(folder.path().join("main.kicad_prl").is_file());
    }
}

#[test]
fn every_demo_is_read_whole() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    let (mut read, mut checked) = (0, 0);
    let mut wrong = Vec::new();
    for path in contents(Path::new(&demos)).into_keys() {
        let project = path.extension() == Some(OsStr::new("kicad_pro"));
        if !project || !path.with_extension("kicad_sch").is_file() {
            continue;
        }
        match load_schematic(&path, &tool, &Cancel::default()) {
            Ok(s) => {
                read += 1;
                let (parts, nets) = (s.circuit.parts().len(), s.circuit.nets().len());
                eprintln!(
                    "{}: {parts} parts, {nets} nets, {:?}",
                    path.display(),
                    s.warnings
                );
                let lines = compare_schematics(&s, &s).unwrap().board_lines();
                eprintln!("  {:#?} {:?}", lines.lines, lines.notes);
                checked += usize::from(!lines.lines.is_empty());
                // On this board one pin of a connector was left unconnected.
                let differs = path.ends_with("One-Air-Max.kicad_pro");
                assert!(!lines.first || differs, "{}", path.display());
                let circuit = s.circuit.clone();
                assert!(etchy_circuit::compare(&circuit, &s.circuit)
                    .unwrap()
                    .nets
                    .changes
                    .is_empty());
            }
            Err(e) => wrong.push(e.to_string()),
        }
    }
    eprintln!("{read} read, not read:\n{}", wrong.join("\n"));
    assert!(read > 0 && checked >= 10, "{checked} boards");
}

/// A net label of a demo gets another name, as if KiCad had lost that connection. The board
/// still has it, and names the pin.
#[test]
fn a_broken_connection_is_named_by_the_board() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    let from = Path::new(&demos).join("interf_u");
    let temp = tempfile::tempdir().unwrap();
    for (path, bytes) in contents(&from) {
        fs::write(temp.path().join(path.file_name().unwrap()), bytes).unwrap();
    }
    let path = temp.path().join("interf_u.kicad_sch");
    let load = || load_schematic(&path, &tool, &Cancel::default()).unwrap();
    let good = load();
    let text = fs::read_to_string(&path).unwrap();
    let at = text.rfind("(label \"").unwrap() + "(label \"".len();
    fs::write(&path, format!("{}BROKEN_{}", &text[..at], &text[at..])).unwrap();
    let broken = load();
    let report = compare_schematics(&good, &broken).unwrap();
    let changes = report.nets.changes.iter();
    let lost: Vec<String> = changes
        .flat_map(|c| &c.lost)
        .map(|p| p.to_string())
        .collect();
    assert!(!lost.is_empty(), "{}", report.summary());
    let lines = report.board_lines();
    eprintln!("lost {lost:?}\n{:#?}", lines.lines);
    let is_named = |(_, text): &(char, String)| {
        text.starts_with("new: apart on the schematic") && lost.iter().any(|pin| text.contains(pin))
    };
    assert!(lines.lines.iter().any(is_named));

    // If the two were said to be the same, that would come first.
    let same = compare_schematics(&broken, &broken).unwrap();
    assert!(same.board_lines().first && !same.any_changes());
}

/// A pin gets a second pad, and that one and all pads after it go to another net. Nothing on
/// the board joins the two halves of GND then.
#[test]
fn a_net_that_only_one_pin_holds_together_is_cut() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    for (path, bytes) in contents(&Path::new(&demos).join("interf_u")) {
        fs::write(temp.path().join(path.file_name().unwrap()), bytes).unwrap();
    }
    let path = temp.path().join("interf_u.kicad_sch");
    let load = || load_schematic(&path, &tool, &Cancel::default()).unwrap();
    let good = load();
    let board = path.with_extension("kicad_pcb");
    let text = fs::read_to_string(&board).unwrap();
    let part = text.find("\"Reference\" \"U1\"").unwrap();
    let pad = part + text[part..].find("(pad \"10\"").unwrap();
    let rest = text[pad..].replace("\"GND\"", "\"GND_B\"");
    let end = pad + text[pad..].find("(pad \"11\"").unwrap();
    fs::write(&board, format!("{}{rest}", &text[..end])).unwrap();
    let report = compare_schematics(&good, &load()).unwrap();
    let lines = report.board_lines();
    eprintln!("{:#?}", lines.lines);
    let has = |part: &str| lines.lines.iter().any(|(_, text)| text.contains(part));
    assert!(lines.first && has("new: joined on the schematic, apart on the board: GND is"));
    assert!(has("1 pin has pads that are not all on one net (U1.10)"));
}

/// A symbol with nothing the same on two sides: two units, two drawing styles, a pin that
/// belongs to every unit, and a pin off the usual grid.
const ODD: &str = r#"(symbol "T:Odd" (in_bom yes) (on_board yes)
  (property "Reference" "X" (at 0 0 0)) (property "Value" "Odd" (at 0 0 0))
  (symbol "Odd_0_0" (pin passive line (at 2.54 7.62 270) (length 2.54) (name "all") (number "1")))
  (symbol "Odd_1_1" (rectangle (start -2.54 5.08) (end 5.08 -2.54))
    (pin passive line (at -5.08 1.27 0) (length 2.54) (name "a") (number "2"))
    (pin passive line (at 7.62 -1.27 180) (length 2.54) (name "b") (number "3")))
  (symbol "Odd_1_2"
    (pin passive line (at -6.35 3.81 0) (length 2.54) (name "a") (number "2"))
    (pin passive line (at 8.89 0.635 180) (length 2.54) (name "b") (number "3")))
  (symbol "Odd_2_1"
    (pin passive line (at -10.16 2.54 0) (length 2.54) (name "c") (number "4"))
    (pin passive line (at 1.27 -8.89 90) (length 2.54) (name "d") (number "5"))))"#;

/// The place that etchy has for a pin is where KiCad connects it. A label is put at every
/// place, and KiCad's own netlist has to have that pin, and no other, on its net.
#[test]
fn kicad_agrees_with_every_place() {
    let Some(tool) = kicad() else { return };
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("main.kicad_sch");
    let root = "11111111-1111-4111-8111-111111111111";
    let mut symbols = String::new();
    let mut count = 0;
    for turn in [0, 90, 180, 270] {
        for mirror in ["", "(mirror x)", "(mirror y)"] {
            for (unit, style) in [(1, 1), (1, 2), (2, 1)] {
                let (x, y) = (
                    25.4 + 38.1 * (count % 9) as f64,
                    38.1 * (1 + count / 9) as f64,
                );
                count += 1;
                symbols += &format!(
                    r#"(symbol (lib_id "T:Odd") (at {x:.2} {y:.2} {turn}) {mirror} (unit {unit})
  (convert {style}) (in_bom yes) (on_board yes) (dnp no) (uuid "22222222-2222-4222-8222-{count:012}")
  (property "Reference" "X{count}" (at 0 0 0)) (property "Value" "Odd" (at 0 0 0))
  (instances (project "main" (path "/{root}" (reference "X{count}") (unit {unit})))))
"#
                );
            }
        }
    }
    let write = |labels: &str| {
        let text = format!(
            r#"(kicad_sch (version 20230121) (generator eeschema) (uuid "{root}") (paper "A2")
(lib_symbols {ODD})
{labels}{symbols}(sheet_instances (path "/" (page "1"))))"#
        );
        fs::write(&file, text).unwrap();
        load_schematic(&file, &tool, &Cancel::default()).unwrap()
    };

    let sheets = write("").sheets().unwrap();
    let [sheet] = &sheets[..] else {
        panic!("{} sheets", sheets.len())
    };
    assert_eq!(sheet.symbols.len(), count);
    let mut labels = String::new();
    let mut expected = BTreeMap::new();
    for symbol in &sheet.symbols {
        for pin in &symbol.pins {
            let mm = |n: i64| n as f64 / sheet.units_per_mm;
            let name = format!("L_{}_{}", symbol.part, pin.number);
            let id = expected.len();
            labels += &format!(
                "(label \"{name}\" (at {} {} 0) (uuid \"33333333-3333-4333-8333-{id:012}\"))\n",
                mm(pin.at.0),
                mm(pin.at.1)
            );
            expected.insert(
                format!("/{name}"),
                format!("{}.{}", symbol.part, pin.number),
            );
        }
    }
    assert_eq!(expected.len(), 3 * count);

    let schematic = write(&labels);
    let nets = schematic.circuit.nets().iter();
    let found: BTreeMap<String, String> = nets
        .filter(|(name, _)| name.starts_with("/L_"))
        .map(|(name, net)| {
            let pins: Vec<String> = net.pins.iter().map(ToString::to_string).collect();
            (name.clone(), pins.join(" "))
        })
        .collect();
    assert_eq!(found, expected);

    // And with the labels there, every pin can be marked.
    let sheets = schematic.sheets().unwrap();
    let traced = etchy_circuit::trace(&sheets, &schematic.circuit)
        .remove(0)
        .unwrap();
    for (net, pin) in &found {
        let (part, number) = pin.split_once('.').unwrap();
        let place = traced.place(&etchy_circuit::Pin::new(part, number), net);
        assert!(
            matches!(place, etchy_circuit::Place::Proven(_)),
            "{pin} on {net}"
        );
    }
}

/// How many pins that are on a net with others have a proven place, with those that have
/// none and the sheets that do not agree with KiCad's nets.
fn proven(schematic: &etchy_convert::Schematic) -> (usize, Vec<String>, Vec<String>) {
    let sheets = schematic.sheets().unwrap();
    let traced = etchy_circuit::trace(&sheets, &schematic.circuit);
    let (mut good, mut unmarked) = (Vec::new(), Vec::new());
    for (sheet, traced) in sheets.iter().zip(traced) {
        match traced {
            Ok(traced) => good.push(traced),
            Err(e) => unmarked.push(format!("{}: {e}", sheet.name)),
        }
    }
    let (mut proven, mut missing) = (0, Vec::new());
    let nets = schematic.circuit.nets().values();
    for net in nets.filter(|net| net.pins.len() > 1) {
        for pin in &net.pins {
            let mut places = good.iter().map(|t| t.place(pin, &net.name));
            if places.any(|p| matches!(p, etchy_circuit::Place::Proven(_))) {
                proven += 1;
            } else {
                missing.push(format!("{pin} on {}", net.name));
            }
        }
    }
    (proven, missing, unmarked)
}

/// Every design that can be compared can also be marked: its sheets agree with KiCad's nets,
/// and every pin that is on a net with others has a proven place.
#[test]
fn every_fixture_can_be_marked() {
    let Some(tool) = kicad() else { return };
    let mut all = 0;
    for folder in [corpus(), corpus().join("../mad_rp2040_sheets")] {
        for file in contents(&folder).into_keys() {
            let roots = ["main.kicad_sch", "Mad_RP2040.kicad_sch"];
            if !roots.iter().any(|name| file.ends_with(name)) {
                continue;
            }
            let Ok(schematic) = load_schematic(&file, &tool, &Cancel::default()) else {
                continue;
            };
            let (good, missing, unmarked) = proven(&schematic);
            assert!(unmarked.is_empty(), "{}: {unmarked:?}", file.display());
            assert!(missing.is_empty(), "{}: {missing:?}", file.display());
            all += good;
        }
    }
    // KiCad 9 can't read the designs with variants.
    assert!(all > 1400, "{all}");
}

/// Things that once took all marks from a sheet: a pin that stands for several, one without a
/// number, one drawn twice and wired once, and labels of two kinds with one text. The name of
/// the sheet has a space at its start and a slash.
#[test]
fn odd_pins_and_names_do_not_take_the_marks_away() {
    let Some(tool) = kicad() else { return };
    let temp = tempfile::tempdir().unwrap();
    let id = |n: usize| format!("55555555-5555-4555-8555-{n:012}");
    let pin = |number: &str, x: f64, y: f64| {
        format!(r#"(pin passive line (at {x} {y} 0) (length 1.27) (name "~") (number "{number}"))"#)
    };
    let library = format!(
        r#"(lib_symbols (symbol "T:U" (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0))
  (property "Value" "U" (at 0 0 0)) (symbol "U_1_1" {} {} {} {}))
  (symbol "T:R" (in_bom yes) (on_board yes) (property "Reference" "R" (at 0 0 0))
  (property "Value" "R" (at 0 0 0)) (symbol "R_1_1" {} {})))"#,
        pin("[1-3]", -5.08, 0.0),
        pin("~", -5.08, 5.08),
        pin("5", 5.08, 0.0),
        pin("5", 5.08, 5.08),
        pin("1", -2.54, 0.0),
        pin("2", 2.54, 0.0)
    );
    let mut symbols = String::new();
    let parts = [
        ("U", "U1", 50.8, 50.8),
        ("R", "R1", 25.4, 50.8),
        ("R", "R2", 25.4, 45.72),
        ("R", "R3", 76.2, 50.8),
    ];
    for (n, (kind, name, x, y)) in parts.into_iter().enumerate() {
        symbols += &format!(
            r#"(symbol (lib_id "T:{kind}") (at {x} {y} 0) (unit 1) (in_bom yes) (on_board yes) (dnp no) (uuid "{}")
  (property "Reference" "{name}" (at 0 0 0)) (property "Value" "{kind}" (at 0 0 0))
  (instances (project "main" (path "/{}/{}" (reference "{name}") (unit 1)))))
"#,
            id(10 + n),
            id(1),
            id(2)
        );
    }
    let wires = [
        (27.94, 50.8, 45.72, 50.8),
        (27.94, 45.72, 45.72, 45.72),
        (55.88, 50.8, 73.66, 50.8),
    ];
    let wire = |n: usize, (a, b, c, d): (f64, f64, f64, f64)| {
        format!(
            r#"(wire (pts (xy {a} {b}) (xy {c} {d})) (uuid "{}"))"#,
            id(20 + n)
        )
    };
    let wires: String = (wires.into_iter().enumerate())
        .map(|(n, w)| wire(n, w))
        .collect();
    let head = r#"(kicad_sch (version 20230121) (generator eeschema)"#;
    let sub = format!(
        r#"{head} (uuid "{}") (paper "A4") {library}
(label "SDA" (at 22.86 50.8 0) (uuid "{}")) (label "NET" (at 73.66 50.8 0) (uuid "{}"))
(hierarchical_label "SDA" (shape input) (at 22.86 45.72 180) (uuid "{}")) {wires} {symbols})"#,
        id(3),
        id(30),
        id(31),
        id(32)
    );
    let main = format!(
        r#"{head} (uuid "{}") (paper "A4") (lib_symbols)
(label "I2C" (at 101.6 50.8 0) (uuid "{}"))
(sheet (at 50.8 40.64) (size 50.8 20.32) (uuid "{}")
  (property "Sheetname" " A{{slash}}B" (at 0 0 0)) (property "Sheetfile" "sub.kicad_sch" (at 0 0 0))
  (pin "SDA" input (at 101.6 50.8 0) (uuid "{}"))
  (instances (project "main" (path "/{}" (page "2")))))
(sheet_instances (path "/" (page "1"))))"#,
        id(1),
        id(33),
        id(2),
        id(34),
        id(1)
    );
    let file = temp.path().join("main.kicad_sch");
    fs::write(&file, main).unwrap();
    fs::write(temp.path().join("sub.kicad_sch"), sub).unwrap();
    let schematic = load_schematic(&file, &tool, &Cancel::default()).unwrap();
    let nets = schematic.circuit.nets();
    let sheets = schematic.sheets().unwrap();
    assert!(sheets[1].name.ends_with("A/B"), "{}", sheets[1].name);
    let net = format!("{}NET", sheets[1].prefix);
    assert!(nets.contains_key(&net), "{net} in {:?}", nets.keys());
    let (good, missing, unmarked) = proven(&schematic);
    assert!(
        unmarked.is_empty() && missing.is_empty(),
        "{unmarked:?} {missing:?}\n{nets:?}"
    );
    assert!(good >= 8, "{nets:?}");
}

/// The same for KiCad's own demos, which have what a small design does not.
#[test]
fn most_pins_of_every_demo_can_be_marked() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    let (mut all, mut good) = (0, 0);
    for path in contents(Path::new(&demos)).into_keys() {
        let project = path.extension() == Some(OsStr::new("kicad_pro"));
        if !project || !path.with_extension("kicad_sch").is_file() {
            continue;
        }
        let Ok(schematic) = load_schematic(&path, &tool, &Cancel::default()) else {
            continue;
        };
        let start = std::time::Instant::now();
        let (found, missing, unmarked) = proven(&schematic);
        eprintln!(
            "{}: {found} of {} pins, {} sheets without marks, {:?}",
            path.file_stem().unwrap().to_string_lossy(),
            found + missing.len(),
            unmarked.len(),
            start.elapsed()
        );
        for line in unmarked.iter().take(4).chain(missing.iter().take(6)) {
            eprintln!("    {line}");
        }
        good += found;
        all += found + missing.len();
    }
    eprintln!("{good} of {all} pins proven");
    assert!(all > 0 && good * 100 >= all * 95);
}

/// Reads symbols of the demos turned or mirrored, as a mistake in etchy would. A pin may
/// then only be proven where another pin of the same part and net really is.
#[test]
fn a_symbol_read_wrongly_is_never_proven_in_a_wrong_place() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    const PER_SHEET: usize = 25;
    let (mut tried, mut caught, mut twins) = (0, 0, 0);
    let mut wrong = Vec::new();
    for path in contents(Path::new(&demos)).into_keys() {
        let project = path.extension() == Some(OsStr::new("kicad_pro"));
        if !project || !path.with_extension("kicad_sch").is_file() {
            continue;
        }
        let Ok(schematic) = load_schematic(&path, &tool, &Cancel::default()) else {
            continue;
        };
        for sheet in schematic.sheets().unwrap() {
            let step = sheet.symbols.len() / PER_SHEET + 1;
            for n in (0..sheet.symbols.len()).step_by(step) {
                let right = &sheet.symbols[n];
                let sum = |a: i64, b: i64| a + b;
                let (x, y) = (sum(right.min.0, right.max.0), sum(right.min.1, right.max.1));
                for how in 0..3 {
                    let mut read = sheet.clone();
                    for pin in &mut read.symbols[n].pins {
                        let (px, py) = pin.at;
                        pin.at = match how {
                            0 => (x - px, y - py),
                            1 => (x - px, py),
                            _ => (px, y - py),
                        };
                    }
                    if read.symbols[n].pins == right.pins {
                        continue;
                    }
                    tried += 1;
                    let circuit = &schematic.circuit;
                    let Ok(traced) = etchy_circuit::trace(&[read], circuit).remove(0) else {
                        caught += 1;
                        continue;
                    };
                    for pin in &right.pins {
                        let name = etchy_circuit::Pin::new(&right.part, &pin.number);
                        let nets = circuit.nets().values();
                        for net in nets.filter(|net| net.pins.contains(&name)) {
                            let etchy_circuit::Place::Proven(spots) =
                                traced.place(&name, &net.name)
                            else {
                                continue;
                            };
                            for spot in spots.iter().filter(|spot| spot.at != pin.at) {
                                // The other units of the part are read as they are.
                                let units = sheet.symbols.iter().filter(|s| s.part == right.part);
                                let mut units = units.flat_map(|s| &s.pins);
                                if units.any(|p| p.number == pin.number && p.at == spot.at) {
                                    continue;
                                }
                                let same_net = right.pins.iter().any(|other| {
                                    let other_name =
                                        etchy_circuit::Pin::new(&right.part, &other.number);
                                    other.at == spot.at && net.pins.contains(&other_name)
                                });
                                if same_net {
                                    twins += 1;
                                } else {
                                    wrong.push(format!(
                                        "{} {}: {name} on {} at {:?}, not {:?}, read {how}",
                                        path.file_stem().unwrap().to_string_lossy(),
                                        sheet.name,
                                        net.name,
                                        spot.at,
                                        pin.at
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("{tried} tried, {caught} sheets refused, {twins} pins on a twin, wrong pins proven:");
    eprintln!("{} {:#?}", wrong.len(), &wrong[..wrong.len().min(25)]);
    assert!(tried > 1000 && wrong.is_empty());
}

/// Sheets with names that KiCad can't write, or that would lead elsewhere, and one file
/// used by all of them.
#[test]
fn every_sheet_is_drawn_whatever_its_name() {
    let Some(tool) = kicad() else { return };
    let temp = tempfile::tempdir().unwrap();
    let names = [
        "Plain",
        "A{slash}B",
        "A_B",
        "a b.c",
        "C:D",
        "x*y?",
        "q\\\"r",
        "Pow-er",
        "${NAME}",
        "ünï",
        "back\\\\s",
        "<t>",
        "../../up",
        "..",
        "",
    ];
    let root = "11111111-1111-4111-8111-111111111111";
    let id = |n: usize| format!("22222222-2222-4222-8222-{n:012}");
    let (mut sheets, mut places) = (String::new(), String::new());
    for (n, name) in names.iter().enumerate() {
        let (x, y) = (20 + 40 * (n % 5), 20 + 30 * (n / 5));
        let id = id(n);
        sheets += &format!(
            r#"(sheet (at {x} {y}) (size 20 10) (uuid "{id}")
  (property "Sheetname" "{name}" (at {x} {y} 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
  (property "Sheetfile" "sub.kicad_sch" (at 0 0 0) (effects (font (size 1.27 1.27)) hide))
  (instances (project "main" (path "/{root}" (page "{}")))))
"#,
            n + 2
        );
        places += &format!(r#"(path "/{root}/{id}" (reference "X{}") (unit 1))"#, n + 1);
    }
    let head = |id: &str, paper: &str| {
        format!(
            r#"(kicad_sch (version 20230121) (generator eeschema) (uuid "{id}") (paper {paper}) "#
        )
    };
    let main = format!(
        r#"{}(lib_symbols) {sheets} (sheet_instances (path "/" (page "1"))))"#,
        head(root, "\"A3\"")
    );
    let sub = format!(
        r#"{}(lib_symbols {ODD}) (symbol (lib_id "T:Odd") (at 50.8 50.8 0) (unit 1) (in_bom yes)
  (on_board yes) (dnp no) (uuid "{}") (property "Reference" "X1" (at 60 60 0)
  (effects (font (size 1.27 1.27)))) (property "Value" "Odd" (at 60 65 0))
  (instances (project "main" {places}))))"#,
        head("33333333-3333-4333-8333-333333333333", "\"A5\" portrait"),
        id(99)
    );
    let file = temp.path().join("main.kicad_sch");
    fs::write(&file, main).unwrap();
    fs::write(temp.path().join("sub.kicad_sch"), sub).unwrap();

    let schematic = load_schematic(&file, &tool, &Cancel::default()).unwrap();
    let before = contents(temp.path());
    let sheets = schematic.sheets().unwrap();
    assert_eq!(sheets.len(), names.len() + 1);
    let drawings = draw_sheets(&schematic, &sheets, &[], &Cancel::default()).unwrap();
    assert!(contents(temp.path()) == before);
    for (sheet, drawing) in sheets.iter().zip(&drawings) {
        assert_eq!(sheet.id, drawing.sheet);
        let svg = drawing
            .svg
            .as_ref()
            .unwrap_or_else(|e| panic!("{}: {e}", sheet.name));
        let svg = String::from_utf8_lossy(svg);
        // Each has the number of its own use, and the letter of its unit.
        for symbol in &sheet.symbols {
            assert!(
                svg.contains(&format!("<desc>{}A</desc>", symbol.part)),
                "{}",
                sheet.name
            );
        }
        // Nothing of etchy's own names is seen.
        assert!(!svg.contains("<desc>sheet") && !svg.contains("<desc>File"));
    }
}

/// `USB` with `PD` in it beside `USB-PD`, which KiCad would write to one file, and names that
/// are too long for a file name when they are joined.
#[test]
fn sheets_with_alike_and_with_long_names_are_drawn() {
    let Some(tool) = kicad() else { return };
    let temp = tempfile::tempdir().unwrap();
    let long: Vec<String> = (1..=8)
        .map(|n| format!("{n} 電源 {}", "long name ".repeat(4)))
        .collect();
    let id = |n: usize| format!("44444444-4444-4444-8444-{n:012}");
    let write = |file: &str, n: usize, below: &[(&str, &str, usize)]| {
        // KiCad gives no netlist without a part.
        let part = match file {
            "main" => format!(
                r#"(symbol (lib_id "T:Odd") (at 50.8 101.6 0) (unit 1) (in_bom yes) (on_board yes)
  (dnp no) (uuid "{}") (property "Reference" "X1" (at 60 100 0)) (property "Value" "Odd" (at 60 105 0))
  (instances (project "main" (path "/{}" (reference "X1") (unit 1)))))"#,
                id(99),
                id(1)
            ),
            _ => String::new(),
        };
        let mut sheets = String::new();
        for (name, file, id_of) in below {
            sheets += &format!(
                r#"(sheet (at {} 20) (size 20 10) (uuid "{}")
  (property "Sheetname" "{name}" (at 0 0 0)) (property "Sheetfile" "{file}.kicad_sch" (at 0 0 0)))"#,
                20 + id_of,
                id(*id_of)
            );
        }
        let text = format!(
            r#"(kicad_sch (version 20230121) (generator eeschema) (uuid "{}") (paper "A4") (lib_symbols {ODD}) {sheets} {part})"#,
            id(n)
        );
        fs::write(temp.path().join(format!("{file}.kicad_sch")), text).unwrap();
    };
    write(
        "main",
        1,
        &[
            ("USB", "usb", 101),
            ("USB-PD", "other", 102),
            (&long[0], "l1", 103),
        ],
    );
    write("usb", 2, &[("PD", "pd", 104)]);
    write("pd", 3, &[]);
    write("other", 4, &[]);
    for (n, name) in long.iter().enumerate().skip(1) {
        write(
            &format!("l{n}"),
            10 + n,
            &[(name, &format!("l{}", n + 1), 110 + n)],
        );
    }
    write("l8", 18, &[]);
    let file = temp.path().join("main.kicad_sch");
    let schematic = load_schematic(&file, &tool, &Cancel::default()).unwrap();
    let sheets = schematic.sheets().unwrap();
    assert_eq!(sheets.len(), 12);
    let drawings = draw_sheets(&schematic, &sheets, &[], &Cancel::default()).unwrap();
    for (sheet, drawing) in sheets.iter().zip(&drawings) {
        assert!(drawing.svg.is_ok(), "{}: {:?}", sheet.name, drawing.svg);
    }
}

/// Every sheet of the public designs and of KiCad's demos is drawn, at its right size and
/// with its own parts.
#[test]
fn every_real_sheet_is_drawn() {
    let Some(tool) = kicad() else { return };
    let mut roots = vec![
        corpus().join("../mad_rp2040_sheets/old/Mad_RP2040.kicad_sch"),
        corpus().join("../mad_rp2040_sheets/new/Mad_RP2040.kicad_sch"),
    ];
    if let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") {
        let files = contents(Path::new(&demos)).into_keys();
        let files = files.filter(|p| p.extension() == Some(OsStr::new("kicad_pro")));
        roots.extend(files.filter(|p| p.with_extension("kicad_sch").is_file()));
    }
    let (mut all, mut wrong) = (0, Vec::new());
    for root in roots {
        let Ok(schematic) = load_schematic(&root, &tool, &Cancel::default()) else {
            continue;
        };
        let sheets = schematic.sheets().unwrap();
        let start = std::time::Instant::now();
        let drawings = draw_sheets(&schematic, &sheets, &[], &Cancel::default());
        let drawings = drawings.unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        let name = root.file_stem().unwrap().to_string_lossy().into_owned();
        eprintln!("{name}: {} sheets in {:?}", sheets.len(), start.elapsed());
        for (sheet, drawing) in sheets.iter().zip(drawings) {
            all += 1;
            if let Err(e) = drawing.svg {
                wrong.push(format!("{name} {}: {e}", sheet.name));
            }
        }
    }
    eprintln!("{all} sheets, not drawn: {wrong:#?}");
    assert!(all > 5 && wrong.is_empty());
}
