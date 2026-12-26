//! Loading a schematic, with a stand-in for `kicad-cli` that misbehaves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::{env, fs};

use etchy_convert::{
    compare_schematics, design_files, draw_sheets, load_schematic, Cancel, ConvertError, Schematic,
    Tool,
};

/// The fake tool. `ETCHY_FAKE_KICAD` names it when the tests run on another
/// computer than the one that built them.
fn fake() -> PathBuf {
    env::var_os("ETCHY_FAKE_KICAD").map_or(env!("CARGO_BIN_EXE_fake-kicad").into(), PathBuf::from)
}

/// Held by each test. Linux won't start a program that is open for writing, and
/// a program started by another test could hold a copy open for a moment.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A design with R1 and R2 on the root sheet and R3 on a sub-sheet, and a fake
/// KiCad that returns a netlist kept beside it.
struct Bench {
    folder: tempfile::TempDir,
}

const PRINT_NETLIST: &str = "copy NETLIST";

impl Bench {
    fn new() -> Self {
        let bench = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(bench.path("design/sheets")).unwrap();
        bench.write("design/main.kicad_pro", "{}");
        bench.write("design/sym-lib-table", "(sym_lib_table)");
        bench.write("design/own.kicad_sym", "(kicad_symbol_lib)");
        bench.write("design/notes.txt", "not needed");
        bench.sheet(
            "main",
            &["R1", "R2"],
            r#"(sheet (uuid "sub") (property "Sheetname" "psu")
            (property "Sheetfile" "sheets/psu.kicad_sch"))"#,
        );
        bench.sheet("sheets/psu", &["R3"], "");
        bench.write(
            "netlist.xml",
            &netlist(
                &[("R1", "/"), ("R2", "/"), ("R3", "/sub/")],
                &["/", "/sub/"],
            ),
        );
        bench
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    fn sheet(&self, name: &str, parts: &[&str], more: &str) {
        let parts: String = parts
            .iter()
            .map(|r| format!(r#"(symbol (lib_id "L:R") (unit 1) (uuid "id-{r}") (property "Reference" "{r}"))"#))
            .collect();
        self.write(
            &format!("design/{name}.kicad_sch"),
            &format!(r#"(kicad_sch (version 20250114) (generator_version "9.0") (uuid "x") {parts} {more})"#),
        );
    }

    /// `NETLIST` in the plan stands for the netlist beside the design.
    fn tool(&self, version: &str, plan: &str) -> Tool {
        let path = self.path(&format!("kicad-cli{}", env::consts::EXE_SUFFIX));
        if !path.exists() {
            fs::copy(fake(), &path).unwrap();
        }
        let plan = plan.replace("NETLIST", self.path("netlist.xml").to_str().unwrap());
        fs::write(path.with_extension("plan"), plan).unwrap();
        Tool {
            path,
            name: "KiCad".into(),
            version: version.into(),
        }
    }

    fn load_with(&self, version: &str, plan: &str) -> Result<Schematic, ConvertError> {
        let tool = self.tool(version, plan);
        load_schematic(
            &self.path("design/main.kicad_sch"),
            &tool,
            &Cancel::default(),
        )
    }

    fn load(&self) -> Result<Schematic, ConvertError> {
        self.load_with("10.0.5", PRINT_NETLIST)
    }

    fn error(&self, version: &str, plan: &str) -> String {
        self.load_with(version, plan).unwrap_err().to_string()
    }

    /// Every file and folder of the design, with its content.
    fn contents(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.path("design")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path.clone());
                    found.insert(path, None);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    found.insert(path, Some(bytes));
                }
            }
        }
        found
    }
}

/// The files that KiCad got, with `COPY` for what is new in their names on each run.
fn copied(folder: &Path) -> BTreeMap<String, String> {
    let files = fs::read_dir(folder).unwrap().map(|e| e.unwrap());
    let files: BTreeMap<String, String> = files
        .map(|e| {
            let name = e.file_name().into_string().unwrap();
            (name, fs::read_to_string(e.path()).unwrap())
        })
        .collect();
    let first = files.keys().find_map(|n| n.strip_suffix("00001.kicad_sch"));
    let first = first.unwrap().to_string();
    let plain = |text: &str| text.replace(&first, "COPY");
    files.iter().map(|(n, t)| (plain(n), plain(t))).collect()
}

/// Parts with their sheets, and the sheets KiCad lists.
fn netlist(parts: &[(&str, &str)], sheets: &[&str]) -> String {
    let sheets: String = sheets
        .iter()
        .map(|s| format!(r#"<sheet name="s" tstamps="{s}"/>"#))
        .collect();
    let comps: String = parts
        .iter()
        .map(|(r, sheet)| {
            format!(
                r#"<comp ref="{r}"><value>1k</value><libsource lib="L" part="R"/>
                <sheetpath names="s" tstamps="{sheet}"/><tstamps>id-{r}</tstamps>
                <units><unit name="A"><pins><pin num="1"/></pins></unit></units></comp>"#
            )
        })
        .collect();
    let nodes: String = parts
        .iter()
        .map(|(r, _)| format!(r#"<node ref="{r}" pin="1"/>"#))
        .collect();
    format!(
        r#"<export version="E"><design><tool>Eeschema 10.0.5</tool>{sheets}</design>
        <components>{comps}</components><nets><net name="A">{nodes}</net></nets></export>"#
    )
}

#[test]
fn a_good_schematic_loads() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let s = b.load().unwrap();
    assert_eq!(s.circuit.parts().len(), 3);
    assert_eq!(s.read_with, "KiCad 10.0.5");
    assert_eq!(
        s.label,
        b.path("design/main.kicad_sch").display().to_string()
    );
    // Reload watches every file that was read.
    let names: Vec<_> = s
        .files
        .iter()
        .map(|f| f.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(names, ["main.kicad_sch", "psu.kicad_sch", "main.kicad_pro"]);
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    let files = design_files(&b.path("design/main.kicad_pro")).unwrap();
    assert_eq!(files, s.files);
    // The project file opens the same schematic.
    let tool = b.tool("10.0.5", PRINT_NETLIST);
    let from_project = load_schematic(&b.path("design/main.kicad_pro"), &tool, &Cancel::default());
    assert_eq!(from_project.unwrap().circuit, s.circuit);
}

#[test]
fn exit_0_with_no_file_is_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let e = b.error("10.0.5", "print Done.");
    assert!(
        e.contains("KiCad 10.0.5") && e.contains("main.kicad_sch") && e.contains("Done."),
        "{e}"
    );
    b.write("netlist.xml", "");
    assert!(b.load().is_err());
}

#[test]
fn a_failure_says_what_kicad_said() {
    let _one = one_at_a_time();
    let b = Bench::new();
    // Even if it wrote a netlist.
    let e = b.error(
        "10.0.5",
        "copy NETLIST\ncomplain Failed to load schematic\nexit 3",
    );
    assert!(e.contains("Failed to load schematic"), "{e}");
}

#[test]
fn a_dropped_sheet_is_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("netlist.xml", &netlist(&[("R1", "/"), ("R2", "/")], &["/"]));
    let e = b.load().unwrap_err().to_string();
    assert!(e.contains("psu.kicad_sch"), "{e}");
    // A sheet that is not in the files is as wrong.
    let extra = netlist(
        &[("R1", "/"), ("R2", "/"), ("R3", "/sub/")],
        &["/", "/sub/", "/other/"],
    );
    b.write("netlist.xml", &extra);
    assert!(b.load().unwrap_err().to_string().contains("/other/"));
}

#[test]
fn a_dropped_part_is_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write(
        "netlist.xml",
        &netlist(&[("R1", "/"), ("R3", "/sub/")], &["/", "/sub/"]),
    );
    let e = b.load().unwrap_err().to_string();
    assert!(e.contains("R2") && e.contains("main.kicad_sch"), "{e}");
    assert!(!e.contains("R1") && !e.contains("R3"), "{e}");
    // So is one that is not in the files, or is on the wrong sheet.
    for parts in [
        &[("R1", "/"), ("R2", "/"), ("R3", "/sub/"), ("R4", "/")][..],
        &[("R1", "/"), ("R2", "/sub/"), ("R3", "/sub/")],
    ] {
        b.write("netlist.xml", &netlist(parts, &["/", "/sub/"]));
        assert!(b.load().is_err(), "{parts:?}");
    }
}

#[test]
fn a_dropped_symbol_of_a_part_is_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let unit = r#"(symbol (lib_id "L:R") (unit 2) (uuid "id-more") (property "Reference" "R3"))"#;
    b.sheet("sheets/psu", &["R3"], unit);
    let e = b.load().unwrap_err().to_string();
    assert!(e.contains("R3"), "{e}");
    let text = fs::read_to_string(b.path("netlist.xml")).unwrap();
    b.write("netlist.xml", &text.replace("id-R3", "id-more id-R3"));
    b.load().unwrap();
}

#[test]
fn an_empty_netlist_is_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("netlist.xml", &netlist(&[], &["/", "/sub/"]));
    assert!(b.load().is_err());
    // Parts with pins but not one net, not even an unconnected one.
    let no_nets = netlist(
        &[("R1", "/"), ("R2", "/"), ("R3", "/sub/")],
        &["/", "/sub/"],
    );
    let start = no_nets.find("<nets>").unwrap();
    b.write("netlist.xml", &format!("{}</export>", &no_nets[..start]));
    let e = b.load().unwrap_err().to_string();
    assert!(e.contains("no nets"), "{e}");
    // A schematic that really is empty is not compared either.
    b.sheet("main", &[], "");
    b.write("netlist.xml", &netlist(&[], &["/"]));
    let e = b.load().unwrap_err().to_string();
    assert!(
        e.contains("no parts") && e.contains("main.kicad_sch"),
        "{e}"
    );
}

#[test]
fn design_folder_is_untouched() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let before = b.contents();
    let record = b.path("record.txt");
    // KiCad writes a settings file beside the schematic it reads.
    let plan = format!(
        "record {}\nlitter main.kicad_prl\ncopy NETLIST",
        record.display()
    );
    b.load_with("10.0.5", &plan).unwrap();
    assert_eq!(b.contents(), before);

    let record = fs::read_to_string(record).unwrap();
    let args: Vec<&str> = record.lines().collect();
    assert_eq!(
        args[..5],
        ["sch", "export", "netlist", "--format", "kicadxml"]
    );
    assert_eq!(args[5], "--output");
    assert!(args[7].ends_with("00001.kicad_sch"));
    assert!(!args[7].starts_with(b.path("design").to_str().unwrap()));
}

#[test]
fn folders_of_a_design_that_can_not_be_read_are_an_error() {
    use etchy_convert::design_folders;
    let _one = one_at_a_time();
    let b = Bench::new();
    assert!(design_folders(&b.path("design/main.kicad_sch")).is_ok());
    fs::remove_file(b.path("design/sheets/psu.kicad_sch")).unwrap();
    let e = design_folders(&b.path("design/main.kicad_sch")).unwrap_err();
    assert!(e.to_string().contains("psu.kicad_sch"), "{e}");
}

/// KiCad 10 opens the paths in a library table, and a project file names some too.
#[test]
fn kicad_gets_no_paths_to_other_files() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write(
        "design/main.kicad_pro",
        r#"{"schematic": {"page_layout_descr_file": "//evil/a/b", "legacy_lib_dir": "//evil/a",
        "variants": [{"name": "Lite"}]}, "pcbnew": {"page_layout_descr_file": "//evil/c"},
        "text_variables": {"legacy_lib_dir": "kept"}}"#,
    );
    let seen = b.path("seen");
    b.load_with(
        "10.0.5",
        &format!("save-folder {}\ncopy NETLIST", seen.display()),
    )
    .unwrap();
    let names: Vec<String> = copied(&seen).into_keys().collect();
    let expected = [
        "COPY00001.kicad_pro",
        "COPY00001.kicad_sch",
        "COPY00002.kicad_sch",
    ];
    assert_eq!(names, expected);
    let project = copied(&seen)["COPY00001.kicad_pro"].clone();
    assert!(!project.contains("evil"), "{project}");
    assert!(
        project.contains("Lite") && project.contains("kept"),
        "{project}"
    );
}

#[cfg(unix)]
#[test]
fn read_only_folder_works() {
    use std::os::unix::fs::PermissionsExt;
    let _one = one_at_a_time();
    let b = Bench::new();
    let set = |mode: u32, file_mode: u32| {
        for path in b.contents().keys().filter(|p| p.is_file()) {
            fs::set_permissions(path, fs::Permissions::from_mode(file_mode)).unwrap();
        }
        for folder in ["design/sheets", "design"] {
            fs::set_permissions(b.path(folder), fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    set(0o555, 0o444);
    let loaded = b.load_with("10.0.5", "litter main.kicad_prl\ncopy NETLIST");
    set(0o755, 0o644);
    loaded.unwrap();
}

#[test]
fn temp_folder_is_removed_after_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let record = b.path("record.txt");
    for end in ["exit 3", "print nothing written", "copy NETLIST"] {
        b.load_with("10.0.5", &format!("record {}\n{end}", record.display()))
            .ok();
        let text = fs::read_to_string(&record).unwrap();
        let args: Vec<&str> = text.lines().collect();
        let used = [args[6], args[7]].map(|p| Path::new(p).parent().unwrap());
        for path in used.into_iter().chain([Path::new(args[8])]) {
            assert!(!path.exists(), "{} after {end}", path.display());
        }
    }
}

#[test]
fn newer_file_says_which_kicad_is_needed() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let psu = b.path("design/sheets/psu.kicad_sch");
    let newer = fs::read_to_string(&psu)
        .unwrap()
        .replace("\"9.0\"", "\"10.0\"");
    fs::write(&psu, newer).unwrap();
    let e = b.error("9.0.9", PRINT_NETLIST);
    for part in ["psu.kicad_sch", "KiCad 10.0", "9.0.9"] {
        assert!(e.contains(part), "{e}");
    }
    b.load_with("10.0.5", PRINT_NETLIST).unwrap();
    // A newer minor version may still work, so it is only named on failure.
    let newer = fs::read_to_string(&psu)
        .unwrap()
        .replace("\"10.0\"", "\"10.1\"");
    fs::write(&psu, newer).unwrap();
    b.load_with("10.0.5", PRINT_NETLIST).unwrap();
    let e = b.error("10.0.5", "complain Failed to load schematic\nexit 3");
    assert!(
        e.contains("psu.kicad_sch") && e.contains("KiCad 10.1"),
        "{e}"
    );
}

#[test]
fn different_tool_versions_are_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let old = b.load_with("9.0.9", PRINT_NETLIST).unwrap();
    let new = b.load_with("10.0.5", PRINT_NETLIST).unwrap();
    let e = compare_schematics(&old, &new).unwrap_err().to_string();
    assert!(e.contains("9.0.9") && e.contains("10.0.5"), "{e}");
}

#[test]
fn untested_versions_warn() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for name in ["main", "sheets/psu"] {
        let path = format!("design/{name}.kicad_sch");
        let text = fs::read_to_string(b.path(&path)).unwrap();
        b.write(&path, &text.replace("\"9.0\"", "\"8.0\""));
    }
    for (version, warns) in [
        ("8.0.4", true),
        ("9.0.9", false),
        ("10.0.5", false),
        ("11.0.0", true),
    ] {
        let s = b.load_with(version, PRINT_NETLIST).unwrap();
        assert_eq!(!s.warnings.is_empty(), warns, "{version} {:?}", s.warnings);
    }
}

#[test]
fn kicads_own_warnings_are_passed_on() {
    let _one = one_at_a_time();
    let b = Bench::new();
    // Two of the lines are about the computer and not the design.
    let plan = "complain 12:46:25: Warning: something odd\n\
        complain 12:46:25: Warning: Invalid lock file '/tmp/x'.\n\
        complain Fontconfig error: No writable cache directories\ncopy NETLIST";
    let s = b.load_with("10.0.5", plan).unwrap();
    assert_eq!(
        etchy_circuit::grouped(&s.warnings),
        ["KiCad: Warning: something odd"]
    );
}

#[test]
fn compared_schematics_give_a_report() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let old = b.load().unwrap();
    let same = compare_schematics(&b.load().unwrap(), &b.load().unwrap()).unwrap();
    assert!(!same.any_changes());
    let text = fs::read_to_string(b.path("netlist.xml")).unwrap();
    b.write("netlist.xml", &text.replacen("1k", "2k", 1));
    let r = compare_schematics(&old, &b.load().unwrap()).unwrap();
    assert!(r.any_changes());
    let text = r.summary();
    assert!(text.contains("~ R1         value 1k -> 2k\n"), "{text}");
    assert!(
        text.contains("Read 3 parts and 1 net, then 3 parts and 1 net.\nRead with KiCad 10.0.5\n")
    );
}

/// The design with `variants` on R1, in the schematic file.
fn with_variants(b: &Bench, variants: &str) {
    let path = b.path("design/main.kicad_sch");
    let record = format!(
        r#"(property "Reference" "R1") (instances (project "main" (path "/x" (reference "R1") (unit 1) {variants})))"#
    );
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        text.replace(r#"(property "Reference" "R1")"#, &record),
    )
    .unwrap();
}

#[test]
fn variants_kicad_can_not_export_are_an_error() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write(
        "design/main.kicad_pro",
        r#"{"schematic": {"variants": [{"name": "Lite"}]}}"#,
    );
    let e = b.error("9.0.9", PRINT_NETLIST);
    assert!(e.contains("Lite") && e.contains("KiCad 10"), "{e}");
    // One that changes nothing is kept by name.
    let s = b.load().unwrap();
    assert!(s.circuit.variants()["Lite"].is_empty());
}

#[test]
fn a_variant_missing_from_the_netlist_is_read_from_the_file() {
    let _one = one_at_a_time();
    let b = Bench::new();
    with_variants(
        &b,
        r#"(variant (name "Lite") (dnp yes) (field (name "MPN") (value "Z")))"#,
    );
    let from_file = b.load().unwrap().circuit.variants()["Lite"]["R1"].clone();
    assert_eq!((&*from_file["fitted"], &*from_file["MPN"]), ("no", "Z"));
    // What KiCad does list comes first, with its text variables filled in.
    let text = fs::read_to_string(b.path("netlist.xml")).unwrap();
    let listed = r#"<variants><variant name="Lite"><property name="dnp" value="1"/>
        <fields><field name="MPN">filled in</field></fields></variant></variants></comp>"#;
    b.write("netlist.xml", &text.replacen("</comp>", listed, 1));
    let lite = b.load().unwrap().circuit.variants()["Lite"]["R1"].clone();
    assert_eq!((&*lite["fitted"], &*lite["MPN"]), ("no", "filled in"));
}

#[test]
fn a_variant_that_takes_a_part_off_the_board_is_read_from_the_file() {
    let _one = one_at_a_time();
    let b = Bench::new();
    with_variants(&b, r#"(variant (name "Lite") (on_board no))"#);
    let s = b.load().unwrap();
    assert_eq!(s.circuit.variants()["Lite"]["R1"]["on board"], "no");
}

#[test]
fn a_part_kicad_leaves_out_by_its_number_is_named() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.sheet("sheets/psu", &["R3", "#X1"], "");
    let s = b.load().unwrap();
    assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
    let text = &s.warnings[0].text;
    assert!(
        text.contains("#X1") && text.contains("psu.kicad_sch"),
        "{text}"
    );
    // If a KiCad does list it, it is a part like any other.
    let parts = [("R1", "/"), ("R2", "/"), ("R3", "/sub/"), ("#X1", "/sub/")];
    b.write("netlist.xml", &netlist(&parts, &["/", "/sub/"]));
    let s = b.load().unwrap();
    assert!(s.warnings.is_empty(), "{:?}", s.warnings);
    assert!(s.circuit.parts().contains_key("#X1"));
}

#[test]
fn a_sheet_of_a_project_above_warns() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("netlist.xml", &netlist(&[("R3", "/")], &["/"]));
    let tool = b.tool("10.0.5", PRINT_NETLIST);
    let sheet = b.path("design/sheets/psu.kicad_sch");
    let s = load_schematic(&sheet, &tool, &Cancel::default()).unwrap();
    let text = &s.warnings[0].text;
    assert!(
        text.contains("main.kicad_sch") && text.contains("only a part"),
        "{text}"
    );
}

#[test]
fn the_path_of_the_copy_is_not_in_the_result() {
    let _one = one_at_a_time();
    let b = Bench::new();
    // A stand-in that writes the path it was given into a field, as KiCad does for
    // ${FILEPATH}. The sheets are in two folders above the root's own.
    let shared = r#"(kicad_sch (version 20250114) (uuid "y"))"#;
    fs::create_dir_all(b.path("shared")).unwrap();
    b.write("shared/x.kicad_sch", shared);
    b.sheet(
        "main",
        &["R1"],
        r#"(sheet (uuid "sub") (property "Sheetname" "x")
        (property "Sheetfile" "../shared/x.kicad_sch"))"#,
    );
    let text = netlist(&[("R1", "/")], &["/", "/sub/"]).replace("1k", "INPUT and FOLDER/a.pdf");
    b.write("netlist.xml", &text);
    let load = || {
        let s = b.load_with("10.0.5", "copy-filled NETLIST").unwrap();
        s.circuit.parts()["R1"].fields["value"].clone()
    };
    assert_eq!(load(), "main.kicad_sch and a.pdf");
}

#[cfg(unix)]
#[test]
fn a_program_behind_a_link_into_the_design_is_not_run() {
    use etchy_convert::design_folders;
    use std::os::unix::fs::symlink;
    let _one = one_at_a_time();
    let b = Bench::new();
    // The design is opened through a link, and one of its sheets is a link too.
    fs::create_dir_all(b.path("real/tools")).unwrap();
    fs::rename(
        b.path("design/sheets/psu.kicad_sch"),
        b.path("real/psu.kicad_sch"),
    )
    .unwrap();
    symlink(
        b.path("real/psu.kicad_sch"),
        b.path("design/sheets/psu.kicad_sch"),
    )
    .unwrap();
    symlink(b.path("design/main.kicad_sch"), b.path("opened.kicad_sch")).unwrap();
    let folders = design_folders(&b.path("design/main.kicad_sch")).unwrap();
    // Where links lead. The temporary folder itself is behind a link on macOS.
    for folder in ["design", "design/sheets", "real"] {
        let folder = fs::canonicalize(b.path(folder)).unwrap();
        let known = |f: &PathBuf| fs::canonicalize(f).is_ok_and(|f| f == folder);
        assert!(folders.iter().any(known), "{folder:?} in {folders:?}");
    }
    // KiCad looks for sheets beside the link and not beside the file it leads to, so
    // this design is not complete, and then nothing may be run.
    assert!(design_folders(&b.path("opened.kicad_sch")).is_err());
    // Even a caller that did not ask for the folders can't run one from there.
    let good = b.tool("10.0.5", PRINT_NETLIST);
    let inside = b.path("real/tools/kicad-cli");
    fs::copy(&good.path, &inside).unwrap();
    let tool = Tool {
        path: inside,
        ..good
    };
    let e = load_schematic(&b.path("design/main.kicad_sch"), &tool, &Cancel::default());
    assert!(e
        .unwrap_err()
        .to_string()
        .contains("inside the design folder"));
}

/// Whatever a sheet's file is called in the design, KiCad finds etchy's copy of it.
#[test]
fn kicad_opens_only_copies_of_what_etchy_read() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let sheet = b.path("design/sheets/psu.kicad_sch").display().to_string();
    // A whole path, and one with more `..` than there are folders above.
    let up = "../".repeat(40);
    let from_top = sheet.trim_start_matches('/');
    let mut names = vec![sheet.replace('\\', "/")];
    if cfg!(unix) {
        names.push(format!("{up}{from_top}"));
        names.push(format!("sheets/../{up}{from_top}"));
    }
    for (n, name) in names.iter().enumerate() {
        let text = format!(
            r#"(sheet (uuid "sub") (property "Sheetname" "psu") (property "Sheetfile" "{name}"))"#
        );
        b.sheet("main", &["R1", "R2"], &text);
        let project = serde_json::json!({ "schematic": { "top_level_sheets": [
            { "filename": b.path("design/main.kicad_sch") }, { "filename": 7 }
        ] } });
        b.write("design/main.kicad_pro", &project.to_string());
        let seen = b.path(&format!("seen{n}"));
        b.load_with(
            "10.0.5",
            &format!("save-folder {}\ncopy NETLIST", seen.display()),
        )
        .unwrap();
        let main = copied(&seen)["COPY00001.kicad_sch"].clone();
        assert!(
            main.contains(r#""Sheetfile" "COPY00002.kicad_sch""#),
            "{name}: {main}"
        );
        assert!(!main.contains(name.as_str()), "{main}");
        let project = copied(&seen)["COPY00001.kicad_pro"].clone();
        let project: serde_json::Value = serde_json::from_str(&project).unwrap();
        let tops = &project["schematic"]["top_level_sheets"];
        assert_eq!(
            *tops,
            serde_json::json!([{ "filename": "COPY00001.kicad_sch" }])
        );
        assert!(copied(&seen).contains_key("COPY00002.kicad_sch"));
    }
}

#[cfg(unix)]
#[test]
fn the_copy_has_no_links() {
    let _one = one_at_a_time();
    let b = Bench::new();
    fs::rename(b.path("design/sheets"), b.path("real")).unwrap();
    fs::rename(b.path("real/psu.kicad_sch"), b.path("real/other.kicad_sch")).unwrap();
    std::os::unix::fs::symlink("other.kicad_sch", b.path("real/psu.kicad_sch")).unwrap();
    std::os::unix::fs::symlink("../real", b.path("design/sheets")).unwrap();
    let seen = b.path("seen");
    b.load_with(
        "10.0.5",
        &format!("save-folder {}\ncopy NETLIST", seen.display()),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(b.path("seen.links")).unwrap(), "");
    let copy = copied(&seen)["COPY00002.kicad_sch"].clone();
    assert_eq!(
        copy,
        fs::read_to_string(b.path("real/other.kicad_sch")).unwrap()
    );
}

/// Names that a system or KiCad could take for something else. None of them gets into
/// the copy, and messages and text still have the user's own.
#[test]
fn no_name_of_the_design_is_used_for_the_copy() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let mut names = vec!["~x", "~", "$HOME", "%TEMP%", "-o", "a b", "etchy-s00001"];
    if cfg!(unix) {
        names.extend(["a\"b", "CON", "a:b"]);
    }
    for name in names {
        let file = format!("{name}.kicad_sch");
        let from = b.path("design/sheets/psu.kicad_sch");
        fs::copy(from, b.path("design").join(&file)).unwrap();
        let written = file.replace('\\', r"\\").replace('"', r#"\""#);
        b.sheet(
            "main",
            &["R1", "R2"],
            &format!(
                r#"(sheet (uuid "sub") (property "Sheetname" "{written}")
                (property "Sheetfile" "{written}"))"#
            ),
        );
        // The stand-in writes the sheet's name in the copy into a field, and says it.
        let text = netlist(
            &[("R1", "/"), ("R2", "/"), ("R3", "/sub/")],
            &["/", "/sub/"],
        )
        .replacen("1k", "COPY00002.kicad_sch in FOLDER/COPY00002.kicad_sch", 1);
        b.write("netlist.xml", &text);
        let seen = b.path("seen");
        fs::remove_dir_all(&seen).ok();
        let plan = format!(
            "save-folder {}\ncomplain odd COPY00002.kicad_sch\ncopy-filled NETLIST",
            seen.display()
        );
        let s = b.load_with("10.0.5", &plan).unwrap();
        let copies: Vec<String> = copied(&seen).into_keys().collect();
        let expected = [
            "COPY00001.kicad_pro",
            "COPY00001.kicad_sch",
            "COPY00002.kicad_sch",
        ];
        assert_eq!(copies, expected, "{name}");
        let main = copied(&seen)["COPY00001.kicad_sch"].clone();
        assert!(
            !main.contains(&format!(r#""Sheetfile" "{written}""#)),
            "{main}"
        );
        assert_eq!(
            s.circuit.parts()["R1"].fields["value"],
            format!("{file} in {file}")
        );
        assert_eq!(s.warnings[0].text, format!("KiCad: odd {file}"));
        fs::remove_file(b.path("design").join(&file)).unwrap();
    }
}

/// Text of the design that looks like a name in the copy is the design's own.
#[test]
fn text_like_a_name_in_the_copy_is_not_touched() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let good = fs::read_to_string(b.path("netlist.xml")).unwrap();
    for text in [
        "etchy-s00001",
        "etchy-s00002.kicad_sch",
        "etchy-0123456789abcdef-00001",
    ] {
        b.write("netlist.xml", &good.replacen("1k", text, 1));
        let s = b.load().unwrap();
        assert_eq!(s.circuit.parts()["R1"].fields["value"], text);
    }
}

/// Each name is put in once. What it contains is not looked at again.
#[test]
fn names_put_in_are_not_read_again() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let good = fs::read_to_string(b.path("netlist.xml")).unwrap();
    // The name of each file has that of the next one in it, twice.
    let names: Vec<String> = (2..16)
        .map(|n| format!("{n:02} etchy-s{0:05} etchy-s{0:05}.kicad_sch", n + 1))
        .collect();
    let mut subs = String::new();
    let mut sheets = String::new();
    for (n, name) in names.iter().enumerate() {
        b.write(
            &format!("design/{name}"),
            r#"(kicad_sch (version 20250114) (uuid "y"))"#,
        );
        subs += &format!(
            r#"(sheet (uuid "n{n}") (property "Sheetname" "{n}") (property "Sheetfile" "{name}"))"#
        );
        sheets += &format!(r#"<sheet name="s" tstamps="/n{n}/"/>"#);
    }
    b.sheet("main", &["R1", "R2", "R3"], &subs);
    let text = netlist(&[("R1", "/"), ("R2", "/"), ("R3", "/")], &["/"]);
    let text = text.replacen("1k", "COPY00002.kicad_sch", 1);
    b.write(
        "netlist.xml",
        &text.replacen("<sheet ", &format!("{sheets}<sheet "), 1),
    );
    let s = b.load_with("10.0.5", "copy-filled NETLIST").unwrap();
    assert_eq!(s.circuit.parts()["R1"].fields["value"], names[0]);
    b.write("netlist.xml", &good);
}

/// Nothing that differs from run to run is in the result, a warning or an error.
#[test]
fn two_runs_give_the_same() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let text = fs::read_to_string(b.path("netlist.xml")).unwrap();
    b.write(
        "netlist.xml",
        &text.replacen("1k", "INPUT COPY00001 FOLDER COPY00002.kicad_sch", 1),
    );
    let long = "x".repeat(480);
    let plans = [
        "complain a INPUT b FOLDER c COPY00002 d\ncomplain COPY00001\ncopy-filled NETLIST"
            .to_string(),
        "complain a INPUT b FOLDER c COPY00002 d\nexit 1".into(),
        // A long message is cut, but not within one of etchy's names.
        format!("complain {long} FOLDER/COPY00002.kicad_sch\nexit 1"),
        format!("complain {long} FOLDER/COPY00002.kicad_sch"),
    ];
    for plan in plans {
        let load = || match b.load_with("10.0.5", &plan) {
            Ok(s) => format!("{:?} {:?}", s.circuit, s.warnings),
            Err(e) => e.to_string(),
        };
        let first = load();
        assert_eq!(first, load());
        assert!(!first.contains("etchy-"), "{first}");
        assert!(
            first.contains("main") || first.contains(&long[..400]),
            "{first}"
        );
    }
}

/// Many properties in a large file take seconds and not hours.
#[test]
fn many_sheet_properties_are_written_in_one_go() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let more: String = (0..200_000)
        .map(|n| format!(r#"(property "P{n}" "{n}") "#))
        .collect();
    b.sheet(
        "main",
        &["R1", "R2"],
        &format!(
            r#"(sheet (uuid "sub") (property "Sheetname" "psu") {more}
            (property "Sheetfile" "sheets/psu.kicad_sch")) {}"#,
            format!(r#"(text "{}")"#, "x".repeat(20_000)).repeat(1000)
        ),
    );
    let seen = b.path("seen");
    let started = std::time::Instant::now();
    let plan = format!("save-folder {}\ncopy NETLIST", seen.display());
    b.load_with("10.0.5", &plan).unwrap();
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    let main = &copied(&seen)["COPY00001.kicad_sch"];
    assert_eq!(main.matches("(property \"P").count(), 200_000);
    assert!(main.contains(r#"(property "P199999" "199999" (at 0 0 0))"#));
}

const DRAWN: &str = r#"<svg width="297.0022mm" height="210.0072mm"><desc>R1</desc></svg>"#;

/// What the drawing of each sheet came to, or why there is none at all.
fn drawn(b: &Bench, plan: &str, cancel: &Cancel) -> Result<Vec<Result<usize, String>>, String> {
    let s = b.load().unwrap();
    let sheets = s.sheets().unwrap();
    let before = b.contents();
    let tool = b.tool("10.0.5", plan);
    let drawings = draw_sheets(&s, &sheets, &tool, &[], cancel).map_err(|e| e.to_string());
    assert!(b.contents() == before, "the design folder has changed");
    let sizes = |svg: Result<Vec<u8>, String>| svg.map(|svg| svg.len());
    Ok(drawings?.into_iter().map(|d| sizes(d.svg)).collect())
}

#[test]
fn a_drawing_goes_with_its_sheet() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("drawn.svg", DRAWN);
    // A symbol with no place is on no sheet.
    for name in ["main", "sheets/psu"] {
        let file = b.path(&format!("design/{name}.kicad_sch"));
        let text = fs::read_to_string(&file).unwrap();
        fs::write(file, text.replace("(unit 1)", "(unit 1) (at 10 10 0)")).unwrap();
    }
    let plan = format!("draw {}", b.path("drawn.svg").display());
    let none = Cancel::default();
    // Only the root is drawn, and the sheet below says so.
    let missing = Err("KiCad 10.0.5 did not draw it".to_string());
    assert_eq!(drawn(&b, &plan, &none), Ok(vec![Ok(DRAWN.len()), missing]));

    // The part on it is one of the other sheet.
    b.write("drawn.svg", &DRAWN.replace("R1", "R3"));
    let found = drawn(&b, &plan, &none).unwrap();
    let other = "KiCad 10.0.5 drew another sheet in its place";
    assert_eq!(found[0], Err(other.to_string()));

    for wrong in ["", "<svg>", "<svg width=\"5px\" height=\"5px\">", "text"] {
        b.write("drawn.svg", wrong);
        let found = drawn(&b, &plan, &none).unwrap();
        let why = "KiCad 10.0.5 drew something that is not a sheet";
        assert_eq!(found[0], Err(why.to_string()), "{wrong}");
    }
}

#[test]
fn a_drawing_of_another_size_is_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.sheet(
        "main",
        &["R1", "R2"],
        r#"(paper "A3") (sheet (uuid "sub") (property "Sheetname" "psu")
        (property "Sheetfile" "sheets/psu.kicad_sch"))"#,
    );
    b.write("drawn.svg", DRAWN);
    let plan = format!("draw {}", b.path("drawn.svg").display());
    let found = drawn(&b, &plan, &Cancel::default()).unwrap();
    let why = "its drawing is 297 x 210 mm and the sheet 420 x 297 mm";
    assert_eq!(found[0], Err(why.to_string()));
}

#[test]
fn a_tool_that_can_not_draw_is_named() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let none = Cancel::default();
    let error = drawn(&b, "complain no display\nexit 3", &none).unwrap_err();
    assert_eq!(error, "KiCad 10.0.5 could not draw the sheets: no display");
    let too_much = drawn(&b, "sparse big.svg 1100\nsleep 5", &none).unwrap_err();
    assert!(too_much.contains("wrote over 1024 MiB"), "{too_much}");
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(drawn(&b, "sleep 60", &cancel).is_err());

    // Another version could draw another thing than was compared.
    let s = b.load().unwrap();
    let tool = b.tool("9.0.0", "");
    let error = draw_sheets(&s, &[], &tool, &[], &none)
        .unwrap_err()
        .to_string();
    let why = "the design was read with KiCad 10.0.5 and can't be drawn with KiCad 9.0.0";
    assert_eq!(error, why);
    // Nor is a program run that is in a design folder.
    let tool = b.tool("10.0.5", "");
    let folder = [b.path("")];
    let error = draw_sheets(&s, &[], &tool, &folder, &none)
        .unwrap_err()
        .to_string();
    assert!(error.contains("etchy will not run it"), "{error}");
}

/// KiCad makes file names of sheet names, so it gets harmless ones, and none of the names
/// and texts that etchy had to change for the netlist.
#[test]
fn kicad_draws_a_copy_with_harmless_names() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.sheet(
        "main",
        &["R1", "R2"],
        r#"(text "kept as it is" (at 1 2 0)) (sheet (uuid "sub")
            (property "Sheetname" "../C:x" (at 10 20 0) (effects (justify left)))
            (property "Sheetfile" "sheets/psu.kicad_sch" (at 1 1 0)))"#,
    );
    b.write(
        "design/main.kicad_pro",
        r#"{"schematic": {"top_level_sheets": [{"filename": "main.kicad_sch", "name": "../C:y"}]}}"#,
    );
    let plan = format!("save-folder {}", b.path("copy").display());
    drawn(&b, &plan, &Cancel::default()).unwrap();
    let root = fs::read_to_string(b.path("copy/sheet1.kicad_sch")).unwrap();
    assert!(
        root.contains(r#"(text "kept as it is" (at 1 2 0))"#),
        "{root}"
    );
    let name = r#"(property "Sheetname" "___C_x" (at 10 20 0)(effects (justify left)))"#;
    assert!(root.contains(name), "{root}");
    assert!(
        root.contains(r#"(property "Sheetfile" "sheet2.kicad_sch" "#),
        "{root}"
    );
    assert!(!root.contains("psu") && !root.contains("../"), "{root}");
    let project = fs::read_to_string(b.path("copy/sheet1.kicad_pro")).unwrap();
    assert!(project.contains(r#""name":"top1""#), "{project}");
    assert!(!project.contains("../"), "{project}");
    let files = fs::read_dir(b.path("copy")).unwrap().count();
    assert_eq!(files, 3);
}
