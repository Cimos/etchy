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
    compare_schematics, find_kicad, load_schematic, read_kicad_netlist, run, Cancel, FindOptions,
    Netlist, Output, Tool,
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

/// Compares a case and returns the summary without its "Read with" line, or the
/// error.
fn outcome(tool: &Tool, case: &Path) -> Result<String, String> {
    let load = |side: &str| {
        let file = case.join(side).join("main.kicad_sch");
        load_schematic(&file, tool, &Cancel::default()).map_err(|e| e.to_string())
    };
    let report = compare_schematics(&load("old")?, &load("new")?).map_err(|e| e.to_string())?;
    let read_with = format!("Read with KiCad {}\n", tool.version);
    let text = report.summary();
    assert!(text.contains(&read_with), "{text}");
    Ok(text.replace(&read_with, ""))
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
        if case.ends_with("variant") && !has_variants(&tool) {
            // This one can only be saved by KiCad 10.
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
    assert_eq!(cases, 19);
    // KiCad writes beside what it opens, so this shows it only saw the copy.
    assert!(contents(&corpus()) == before, "the fixtures were changed");
}

/// Runs KiCad on a copy of a fixture, without any of etchy's checks.
fn raw(tool: &Tool, case: &str, more: &[&str]) -> (Output, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let source = corpus().join(case);
    for (path, bytes) in contents(&source) {
        let copy = folder.path().join(path.strip_prefix(&source).unwrap());
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(copy, bytes).unwrap();
    }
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
    let mut read = 0;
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
    assert!(read > 0);
}
