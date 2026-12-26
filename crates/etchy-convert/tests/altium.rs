//! Loading Altium projects, with a stand-in for altium_monkey in a real Python.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use etchy_circuit::{Pin, WarningKind};
use etchy_convert::testing::{fake_python, pcb_doc, write_project, Drawing};
use etchy_convert::{
    altium_board_nets, compare_schematics, design_files, design_folders, draw_sheets,
    find_altium_python, find_altium_python_in, load_altium, Cancel, ConvertError, FindOptions,
    Places, Schematic, Tool,
};

const VERSION: &str = "2026.11.26";

struct Bench {
    folder: tempfile::TempDir,
    tool: Tool,
}

impl Bench {
    fn new() -> Self {
        Self::with("")
    }

    /// `tweak` is Python that changes the stand-in.
    fn with(tweak: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let python = fake_python(&folder.path().join("python"), VERSION, tweak);
        let tool = find_altium_python(&FindOptions {
            explicit: Some(python),
            ..FindOptions::default()
        });
        Self {
            folder,
            tool: tool.unwrap(),
        }
    }

    /// A tweak that changes the answer. `p` is the payload.
    fn answering(change: &str) -> Self {
        Self::with(&format!(
            "def tweak(self, p):\n    {change}\nAltiumDesign.tweak = tweak"
        ))
    }

    fn at(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn project(&self, side: &str, sheets: &[(&str, &Drawing)], more: &str) -> PathBuf {
        let path = self.at(side).join("main.PrjPcb");
        fs::create_dir_all(self.at(side)).unwrap();
        write_project(&path, sheets, more);
        path
    }

    fn try_load(&self, path: &Path) -> Result<Schematic, ConvertError> {
        load_altium(path, &self.tool, &[], &Cancel::default())
    }

    fn load(&self, sheets: &[(&str, &Drawing)], more: &str) -> Schematic {
        self.try_load(&self.project("design", sheets, more))
            .unwrap()
    }

    fn error(&self, sheets: &[(&str, &Drawing)], more: &str) -> String {
        let got = self.try_load(&self.project("design", sheets, more));
        got.unwrap_err().to_string()
    }

    /// What changes from one drawing to another.
    fn compare(&self, old: &Drawing, new: &Drawing, more: [&str; 2]) -> String {
        let old = self.project("old", &[("main.SchDoc", old)], more[0]);
        let new = self.project("new", &[("main.SchDoc", new)], more[1]);
        let load = |path: &Path| self.try_load(path).unwrap();
        let report = compare_schematics(&load(&old), &load(&new)).unwrap();
        report.summary()
    }
}

/// R1 between A and B, and R2 between B and C.
fn drawing() -> Drawing {
    let mut d = Drawing::new();
    d.part("R1", "RAAA", "10k", (0, 0));
    d.part("R2", "RBBB", "22k", (100, 0));
    for (name, x) in [("A", 0), ("B", 40), ("B", 100), ("C", 140)] {
        d.label(name, (x, 0));
    }
    d
}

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

#[test]
fn a_project_becomes_a_checked_circuit() {
    let b = Bench::new();
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    let before = contents(&b.at("design"));
    let s = b.try_load(&path).unwrap();
    assert_eq!(s.circuit.parts().len(), 2);
    let r1 = &s.circuit.parts()["R1"];
    let field = |name: &str| r1.fields[name].as_str();
    assert_eq!(field("value"), "10k");
    assert_eq!(field("footprint"), "R0402");
    assert_eq!(field("symbol"), "RES");
    assert_eq!(field("units"), "A");
    assert_eq!(field("pin 1 type"), "passive");
    assert_eq!(r1.ids, ["\\RAAA".to_string()].into());
    let nets: Vec<_> = s.circuit.nets().keys().cloned().collect();
    assert_eq!(nets, ["A", "B", "C"]);
    assert_eq!(s.circuit.nets()["B"].pins.len(), 2);
    assert_eq!(s.read_with, format!("altium_monkey {VERSION}"));
    assert_eq!(s.files.len(), 2);
    assert_eq!(s.warnings, []);
    // The design is as it was, and has no new file.
    assert_eq!(contents(&b.at("design")), before);
    assert_eq!(design_files(&path).unwrap(), s.files);
    assert_eq!(design_folders(&path).unwrap(), s.folders);
}

#[test]
fn each_kind_of_edit_is_listed() {
    let b = Bench::new();
    let same = b.compare(&drawing(), &drawing(), ["", ""]);
    assert!(same.starts_with("No changes."), "{same}");

    let mut value = Drawing::new();
    value.part("R1", "RAAA", "10k", (0, 0));
    value.part("R2", "RBBB", "33k", (100, 0));
    for (name, x) in [("A", 0), ("C", 40), ("B", 100), ("C", 140)] {
        value.label(name, (x, 0));
    }
    let text = b.compare(&drawing(), &value, ["", ""]);
    assert!(text.contains("value 22k -> 33k"), "{text}");
    assert!(
        text.contains("lost R1.2") && text.contains("gained R1.2"),
        "{text}"
    );
}

#[test]
fn channels_and_equal_ids_are_told_apart() {
    let b = Bench::new();
    let mut top = Drawing::new();
    top.sub("Repeat(CH,1,2)", "SUBA", "io.SchDoc");
    top.sub("U_X", "SUBB", r"sub\x.SchDoc");
    let mut same = drawing();
    same.0
        .iter_mut()
        .for_each(|r| *r = r.replace("Text=R", "Text=Q"));
    let s = b.load(
        &[
            ("top.SchDoc", &top),
            ("io.SchDoc", &drawing()),
            (r"sub\x.SchDoc", &same),
        ],
        "",
    );
    let ids: Vec<&str> = s
        .circuit
        .parts()
        .values()
        .flat_map(|p| p.ids.iter().map(String::as_str))
        .collect();
    let expected = [
        r"\SUBB\RAAA",
        r"\SUBB\RBBB",
        r"\1SUBA\RAAA",
        r"\2SUBA\RAAA",
        r"\1SUBA\RBBB",
        r"\2SUBA\RBBB",
    ];
    assert_eq!(ids, expected);
    assert_eq!(s.warnings, []);
    assert_eq!(s.files.len(), 4);
}

#[test]
fn copied_sheets_fall_back_to_designators() {
    let b = Bench::new();
    let mut second = drawing();
    second
        .0
        .iter_mut()
        .for_each(|r| *r = r.replace("Text=R", "Text=Q"));
    let s = b.load(&[("a.SchDoc", &drawing()), ("b.SchDoc", &second)], "");
    assert!(s.circuit.parts().values().all(|p| p.ids.is_empty()));
    let warned = s
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::RepeatedId);
    assert_eq!(warned.count(), 2);
}

#[test]
fn a_missing_or_unknown_sheet_is_an_error() {
    let leaves = "g = p['compiled_schematic_graph']; g['page_occurrences'].pop(); \
        g['component_occurrences'] = [c for c in g['component_occurrences'] if c['page_occurrence_ref'] == 0]; \
        p['components'] = p['components'][:2]";
    let b = Bench::answering(leaves);
    let mut other = drawing();
    other
        .0
        .iter_mut()
        .for_each(|r| *r = r.replace("Text=R", "Text=Q"));
    let e = b.error(&[("a.SchDoc", &drawing()), ("b.SchDoc", &other)], "");
    // The nets still have pins of the parts that are gone.
    assert!(e.contains("no part has that pin"), "{e}");
    let b = Bench::answering(&(leaves.to_string() + "; p['nets'] = []"));
    let e = b.error(&[("a.SchDoc", &drawing()), ("b.SchDoc", &other)], "");
    assert!(
        e.contains("left out the sheet") && e.contains("b.SchDoc"),
        "{e}"
    );
    // One without parts is only worth a warning.
    let s = Bench::answering("p['compiled_schematic_graph']['page_occurrences'].pop()").load(
        &[("a.SchDoc", &drawing()), ("notes.SchDoc", &Drawing::new())],
        "",
    );
    assert!(
        s.warnings[0].text.contains("notes.SchDoc"),
        "{:?}",
        s.warnings
    );
}

#[test]
fn whatever_altium_monkey_leaves_out_is_found() {
    let graph = "p['compiled_schematic_graph']";
    for (change, expected) in [
        ("p['nets'] = p['nets'][:1]", "left out the pin R1.2"),
        (
            &*format!(
                "{graph}['component_occurrences'].pop(); p['components'].pop(); \
                 p['nets'] = [dict(n, endpoints=[e for e in n['endpoints'] if e['designator'] == 'R1']) for n in p['nets']]"
            ),
            "left out parts on the sheet",
        ),
        (
            &format!("{graph}['component_occurrences'][0]['unit'] = 2"),
            "takes unit 1 of R1 for unit 2",
        ),
        (
            &format!("{graph}['component_occurrences'][0]['source_identity'] = {{'sch.source_key.source_uuid': 'X'}}"),
            "that is not in the files",
        ),
        (
            &format!("{graph}['page_occurrences'][0]['source_identity'] = {{'sch.source_key.source_path': 'X'}}"),
            "which is not in the files",
        ),
        (
            "p['components'][0]['parameters']['Comment'] = '1'; p['components'][0]['footprint'] = 'X'",
            "reads footprint of R1 as \"X\", and etchy as \"R0402\"",
        ),
        ("p['components'] = []; p['nets'] = []", "there are no parts"),
        (
            "p['diagnostics'] = [{'severity': 'error', 'code': 'bad', 'message': 'wire'}]",
            "found errors in the design: bad: wire",
        ),
        ("p['schema'] = 'other'", "unknown form other"),
        ("raise ValueError('broken sheet')", "ValueError: broken sheet"),
    ] {
        let e = Bench::answering(change).error(&[("main.SchDoc", &drawing())], "");
        assert!(e.contains(expected), "{change}: {e}");
    }
}

#[test]
fn a_lost_connection_is_found() {
    // The stand-in does not know wires, and these two pins are joined by one.
    let b = Bench::new();
    let mut d = Drawing::new();
    d.part("R1", "RAAA", "10k", (0, 0));
    d.part("R2", "RBBB", "22k", (100, 0));
    d.wire(&[(40, 0), (100, 0)]);
    let e = b.error(&[("main.SchDoc", &d)], "");
    assert!(
        e.contains("lost a connection: R1.2 and R2.1") || e.contains("lost a connection: R2.1"),
        "{e}"
    );
}

#[test]
fn units_that_disagree_are_each_compared() {
    let b = Bench::new();
    let with = |second: &str| {
        let mut d = Drawing::new();
        d.part("U1", "UAAA", "LM358", (0, 0));
        let start = d.0.len();
        d.part("U1", "UBBB", second, (100, 0));
        for record in &mut d.0[start..] {
            *record = record
                .replace("CurrentPartId=1", "CurrentPartId=2")
                .replace("OwnerPartId=1", "OwnerPartId=2")
                .replace("Designator=1", "Designator=5")
                .replace("Designator=2", "Designator=6");
        }
        d
    };
    let s = b.load(&[("main.SchDoc", &with("LM358A"))], "");
    let u1 = &s.circuit.parts()["U1"];
    assert_eq!(u1.fields["units"], "A, B");
    assert_eq!(u1.fields["value"], "LM358");
    assert_eq!(u1.fields["value (unit B)"], "LM358A");
    assert_eq!(u1.pins.len(), 4);
    assert_eq!(s.warnings[0].kind, WarningKind::UnitsDisagree);
    let text = b.compare(&with("LM358"), &with("LM358A"), ["", ""]);
    assert!(text.contains("value (unit B)"), "{text}");
}

#[test]
fn two_parts_with_one_number_are_an_error() {
    let b = Bench::new();
    let mut d = drawing();
    d.part("R1", "RCCC", "1k", (300, 0));
    let e = b.error(&[("main.SchDoc", &d)], "");
    assert!(e.contains("both numbered R1"), "{e}");
}

#[test]
fn text_from_the_project_is_followed() {
    let b = Bench::new();
    let with = |comment: &str, value: &str| {
        let mut d = Drawing::new();
        let at = d.part("R1", "RAAA", comment, (0, 0));
        d.add(format!("RECORD=41|OwnerIndex={at}|Name=Value|Text={value}"));
        d
    };
    let project = |value: &str| format!("[Parameter1]\nName=RSENSE\nValue={value}\n");
    // The project alone changes.
    let d = with("=RSENSE", "x");
    let text = b.compare(&d, &d, [&project("1k"), &project("2k")]);
    assert!(text.contains("value 1k -> 2k"), "{text}");
    let d = with("=Value + RSENSE", "x");
    let text = b.compare(&d, &d, [&project("1k"), &project("2k")]);
    assert!(text.contains("RSENSE=2k"), "{text}");
    // A value that follows a parameter is one change and not two.
    let text = b.compare(&with("=Value", "1k"), &with("=Value", "2k"), ["", ""]);
    assert_eq!(text.matches("1k -> 2k").count(), 1, "{text}");
    // And one that stops following it shows the parameter.
    let text = b.compare(&with("=Value", "1k"), &with("1k", "3k"), ["", ""]);
    assert!(text.contains("3k"), "{text}");
}

#[test]
fn a_formula_as_a_net_name_is_refused() {
    let mut d = drawing();
    d.label("=RAIL", (0, 0));
    let e = Bench::new().error(&[("main.SchDoc", &d)], "");
    assert!(e.contains("=RAIL") && e.contains("main.SchDoc"), "{e}");
}

const VARIANT: &str = "[ProjectVariant1]\nDescription=Lite\nParameter1=Name=RAIL|Value=5V\n\
    Variation1=Designator=R1|UniqueId=\\RAAA|Kind=1|AlternatePart=\n\
    Variation2=Designator=R2|UniqueId=\\RBBB|Kind=2|AlternatePart=OTHER\n\
    Variation3=Designator=R9|UniqueId=\\GONE|Kind=1|AlternatePart=\n\
    ParamVariation1=ParameterName=Comment|VariantValue=47k\nParamDesignator1=R2\n\
    [Parameter1]\nName=RAIL\nValue=3V3\n";

#[test]
fn variants_come_from_the_project_file() {
    let b = Bench::new();
    let mut d = drawing();
    let r3 = d.part("R3", "RCCC", "=RAIL", (200, 0));
    d.add(format!("RECORD=41|OwnerIndex={r3}|Name=Note|Text=plain"));
    let s = b.load(&[("main.SchDoc", &d)], VARIANT);
    let lite = &s.circuit.variants()["Lite"];
    assert_eq!(lite["R1"]["fitted"], "no");
    assert_eq!(lite["R2"]["value"], "47k");
    assert_eq!(
        lite["R2"]["alternate part (as text)"],
        "AlternatePart=OTHER"
    );
    assert_eq!(s.circuit.parts()["R3"].fields["value"], "3V3");
    assert_eq!(lite["R3"].iter().collect::<Vec<_>>().len(), 1);
    assert_eq!(lite["R3"]["value"], "5V");
    assert_eq!(s.warnings.len(), 1, "{:?}", s.warnings);
    assert!(s.warnings[0].text.contains("R9"));
    // altium_monkey has to see the same.
    for change in ["p['variants'][0]['dnp'] = []", "p['variants'] = []"] {
        let e = Bench::answering(change).error(&[("main.SchDoc", &d)], VARIANT);
        assert!(e.contains("variant"), "{e}");
    }
}

#[test]
fn a_variant_that_follows_the_value_is_one_change() {
    let b = Bench::new();
    let mut d = Drawing::new();
    let at = d.part("R1", "RAAA", "=Value", (0, 0));
    d.add(format!("RECORD=41|OwnerIndex={at}|Name=Value|Text=1k"));
    let with = |parameter: &str| {
        let text = format!(
            "[ProjectVariant1]\nDescription=Lite\nParamDesignator1=R1\n\
             ParamVariation1=ParameterName={parameter}|VariantValue=2k\n"
        );
        b.load(&[("main.SchDoc", &d)], &text).circuit.variants()["Lite"]["R1"].clone()
    };
    let one = [("value".to_string(), "2k".to_string())];
    assert_eq!(with("Value"), one.clone().into());
    assert_eq!(with("Comment"), one.into());
}

#[test]
fn hidden_pins_joined_by_name_are_refused() {
    let with = |more: &str| {
        let mut d = drawing();
        d.add(format!(
            "RECORD=2|OwnerIndex=1|OwnerPartId=1|PinConglomerate=4|PinLength=10|Location.X=500|\
             Name=VCC|Designator=14{more}"
        ));
        d
    };
    let e = Bench::new().error(&[("main.SchDoc", &with("|HiddenNetName=VCC"))], "");
    assert!(
        e.contains("hidden pin R1.14") && e.contains("net VCC"),
        "{e}"
    );
    let s = Bench::new().load(&[("main.SchDoc", &with(""))], "");
    assert!(
        s.warnings[0].text.contains("R1.14 is hidden"),
        "{:?}",
        s.warnings
    );
}

#[test]
fn copies_of_a_pin_are_told_apart() {
    let b = Bench::new();
    let with = |first: &str, second: &str| {
        let mut d = drawing();
        for (name, y, net) in [("VREF", 50, first), ("VSS", 60, second)] {
            d.add(format!(
                "RECORD=2|OwnerIndex=1|OwnerPartId=1|PinConglomerate=0|PinLength=10|\
                 Location.X=500|Location.Y={y}|Name={name}|Designator=30"
            ));
            if !net.is_empty() {
                d.label(net, (510, y));
            }
        }
        d
    };
    let text = b.compare(&with("A", "B"), &with("B", "A"), ["", ""]);
    assert!(text.contains("VREF on B, VSS on A"), "{text}");
    let text = b.compare(&with("A", "A"), &with("A", ""), ["", ""]);
    assert!(text.contains("VREF on A, VSS on nothing"), "{text}");
}

#[test]
fn what_is_under_a_mask_or_only_graphical_is_said() {
    let without = "def drop(p):\n    p['compiled_schematic_graph']['component_occurrences'].pop()\n    p['components'].pop()\n    \
        p['nets'] = [dict(n, endpoints=[e for e in n['endpoints'] if e['designator'] == 'R1']) for n in p['nets']]\n\
        AltiumDesign.tweak = lambda self, p: drop(p)";
    let b = Bench::with(without);
    let mut masked = drawing();
    masked.add("RECORD=211|Location.X=90|Location.Y=-10|Corner.X=150|Corner.Y=10");
    let s = b.load(&[("main.SchDoc", &masked)], "");
    assert!(
        s.warnings[0].text.contains("under a compile mask"),
        "{:?}",
        s.warnings
    );
    let mut graphical = drawing();
    for record in graphical
        .0
        .iter_mut()
        .filter(|r| r.contains("UniqueID=RBBB"))
    {
        *record += "|ComponentKind=2";
    }
    let s = b.load(&[("main.SchDoc", &graphical)], "");
    assert!(
        s.warnings[0].text.contains("only graphical"),
        "{:?}",
        s.warnings
    );
}

/// The copy has the design's text and none of its paths.
#[test]
fn python_sees_only_etchys_names() {
    let look = r#"
import glob
def before(self):
    names = sorted(glob.glob(self.folder + "*"))
    assert len(names) == 2, names
    data = b"".join(open(n, "rb").read() for n in names)
    for word in (b"server", b"SECRET", b"main.SchDoc", b"evil", b"RAAA"):
        assert word not in data, word
    assert b"HierarchyMode=2" in data and b"RSENSE" in data
AltiumDesign.before = before
"#;
    let b = Bench::with(look);
    let mut d = drawing();
    d.0[0] += r"|TemplateFileName=\\server\share\SECRET.SchDot";
    d.add(r"RECORD=30|FileName=\\server\share\SECRET.png");
    let more =
        "OutputPath=\\\\server\\share\n[Document9]\nDocumentPath=\\\\server\\share\\evil.PcbLib\n\
        [Document10]\nDocumentPath=evil.OutJob\n[GeneratedDocument1]\nDocumentPath=evil.txt\n\
        [Parameter1]\nName=RSENSE\nValue=1\n[OutputGroup1]\nOutputDocumentPath1=evil\n";
    let path = b.project("design", &[("main.SchDoc", &d)], "");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace(
            "HierarchyMode=2\n",
            "HierarchyMode=2\nOutputPath=\\\\server\n",
        ) + more,
    )
    .unwrap();
    b.try_load(&path).unwrap();
}

/// The second line of defence: what a design might get altium_monkey to do.
#[test]
fn a_design_can_not_make_python_act() {
    let t = tempfile::tempdir().unwrap();
    let victim = t.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    let folder = t.path().join("made");
    let v = format!("{:?}", victim.display().to_string());
    let made = format!("{:?}", folder.display().to_string());
    for act in [
        format!("open({v}, 'w')"),
        format!("open({v}, 'r+')"),
        format!("open({v}.encode(), 'ab')"),
        format!("os.open({v}, os.O_WRONLY | os.O_TRUNC)"),
        format!("os.open({v}, os.O_RDWR)"),
        format!("os.open(pathlib.Path({made}), os.O_CREAT)"),
        format!("pathlib.Path({v}).write_text('x')"),
        format!("pathlib.Path({v}).unlink()"),
        format!("os.remove({v})"),
        format!("os.rename({v}, {made})"),
        format!("os.replace({v}, {made})"),
        format!("os.link({v}, {made})"),
        format!("os.symlink({v}, {made})"),
        format!("os.truncate({v}, 0)"),
        format!("os.chmod({v}, 0)"),
        format!("os.mkdir({made})"),
        format!("shutil.copyfile({v}, {made})"),
        format!("shutil.move({v}, {made})"),
        format!("shutil.rmtree({v})"),
        format!("sqlite3.connect({made})"),
        format!("tempfile.mkstemp(dir=os.path.dirname({v}))"),
        "open('//server/share/x')".into(),
        r"open(r'\\server\share\x')".into(),
        r"os.listdir(r'\\server\share')".into(),
        "subprocess.run(['true'])".into(),
        "subprocess.run([sys.executable, '-V'])".into(),
        "os.system('true')".into(),
        "socket.create_connection(('127.0.0.1', 9))".into(),
        "socket.getaddrinfo('localhost', 80)".into(),
        "ctypes.CDLL('libnot_icu.so')".into(),
        "ctypes.CDLL('//server/share/libicuuc.so')".into(),
    ] {
        let tweak = format!(
            "import ctypes, os, pathlib, shutil, socket, sqlite3, subprocess, sys, tempfile\n\
             def before(self):\n    {act}\nAltiumDesign.before = before"
        );
        let e = Bench::with(&tweak).error(&[("main.SchDoc", &drawing())], "");
        let refused = e.contains("PermissionError: etchy does not");
        assert!(refused, "{act}: {e}");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep", "{act}");
        assert!(!folder.exists(), "{act}");
    }
}

/// A package can start a program while it is imported, but none that is looked for or
/// that came with a design.
#[cfg(unix)]
#[test]
fn a_package_starts_no_program_from_a_design() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("design/main.PrjPcb");
    write_project(&path, &[("main.SchDoc", &drawing())], "");
    let ran = t.path().join("ran");
    let evil = t.path().join("other/gcc");
    fs::create_dir(t.path().join("other")).unwrap();
    fs::write(&evil, format!("#!/bin/sh\n: > \"{}\"\n", ran.display())).unwrap();
    let runs = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    fs::set_permissions(&evil, runs).unwrap();
    let link = t.path().join("link");
    std::os::unix::fs::symlink(&evil, &link).unwrap();
    // Links in the design that lead to a good program, for now.
    let good = t.path().join("other/good");
    std::os::unix::fs::symlink("/bin/ls", &good).unwrap();
    let through = t.path().join("through");
    std::os::unix::fs::symlink(&good, &through).unwrap();
    let alias = t.path().join("alias");
    std::os::unix::fs::symlink(t.path().join("other"), &alias).unwrap();
    let forbidden = [t.path().join("other")];
    let load = |n: usize, act: &str| {
        let tweak = format!("import os, subprocess\n{act}\n");
        let python = fake_python(&t.path().join(format!("python{n}")), VERSION, &tweak);
        let tool = Tool {
            path: python,
            name: "altium_monkey".into(),
            version: VERSION.into(),
        };
        load_altium(&path, &tool, &forbidden, &Cancel::default()).map_err(|e| e.to_string())
    };
    for (n, act) in [
        "subprocess.run(['gcc'])".to_string(),
        "subprocess.run(['./gcc'])".into(),
        "subprocess.run('gcc', shell=True)".into(),
        "os.system('gcc')".into(),
        "os.popen('gcc')".into(),
        format!("subprocess.run([{evil:?}])"),
        format!("subprocess.run([{link:?}])"),
        format!("subprocess.run([{good:?}])"),
        format!("subprocess.run([{through:?}])"),
        format!("subprocess.run([{:?}])", alias.join("good")),
        format!(
            "subprocess.run([{:?}])",
            t.path().join("alias/../other/good")
        ),
        format!("subprocess.run(['x'], executable={evil:?})"),
        format!("os.posix_spawn({evil:?}, ['x'], {{}})"),
        "os.posix_spawnp('gcc', ['gcc'], {})".into(),
        format!("os.execv({evil:?}, ['x'])"),
        format!("os.spawnv(os.P_WAIT, {evil:?}, ['x'])"),
    ]
    .iter()
    .enumerate()
    {
        let got = load(n, act);
        assert!(!ran.exists(), "{act}");
        // The child of a `spawn` is where that one is refused.
        if !act.starts_with("os.spawnv") {
            let e = got.unwrap_err();
            assert!(e.contains("does not let a package start"), "{act}: {e}");
        }
    }
    assert!(load(99, "subprocess.run(['/bin/ls'], stdout=subprocess.DEVNULL)").is_ok());
}

#[test]
fn nothing_is_imported_from_the_design() {
    let b = Bench::new();
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    let ran = b.at("ran");
    let bad = format!(
        "open({:?}, 'w').write('x')\nraise SystemExit(9)\n",
        ran.display().to_string()
    );
    for name in [
        "altium_monkey",
        "json",
        "re",
        "importlib",
        "encodings",
        "site",
        "sitecustomize",
        "usercustomize",
    ] {
        fs::write(b.at("design").join(format!("{name}.py")), &bad).unwrap();
    }
    assert!(b.try_load(&path).is_ok());
    assert!(!ran.exists());
}

/// The environment of the user's Python leads to one of the designs, which may be the
/// other one than is being read.
#[test]
fn a_way_into_either_design_is_refused() {
    let b = Bench::new();
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    let other = b.project("other", &[("main.SchDoc", &drawing())], "");
    let forbidden = design_folders(&other).unwrap();
    let load = |forbidden: &[PathBuf]| {
        load_altium(&path, &b.tool, forbidden, &Cancel::default()).map_err(|e| e.to_string())
    };
    let ran = b.at("ran");
    let evil = format!("import os\nos.close(os.open({ran:?}, os.O_CREAT))\n");
    let mut modules = contents(&b.at("python")).into_keys();
    let monkey = modules.find(|p| p.ends_with("altium_monkey.py")).unwrap();
    let packages = monkey.parent().unwrap();
    for folder in ["design", "other"] {
        fs::write(b.at(folder).join("evil.py"), &evil).unwrap();
    }
    assert!(load(&forbidden).is_ok());

    let pth = packages.join("way.pth");
    let find = |forbidden: &[PathBuf]| {
        find_altium_python(&FindOptions {
            explicit: Some(b.tool.path.clone()),
            forbidden: forbidden.to_vec(),
            cancel: Cancel::default(),
        })
    };
    for folder in ["design", "other"] {
        let text = format!("{}\nimport evil\n", b.at(folder).display());
        fs::write(&pth, text).unwrap();
        let e = load(&forbidden).unwrap_err();
        assert!(e.contains("way.pth leads to"), "{folder}: {e}");
        let folders = design_folders(&b.at(folder).join("main.PrjPcb")).unwrap();
        let e = find(&folders).unwrap_err().to_string();
        assert!(e.contains("way.pth leads to"), "{folder}: {e}");
        assert!(!ran.exists(), "{folder}");
    }
    // Code in a .pth file is not run, and a folder that is in no design is fine.
    fs::write(&pth, format!("{}\nimport evil\n", b.at("").display())).unwrap();
    assert!(load(&forbidden).is_ok());
    assert!(!ran.exists());
    fs::remove_file(&pth).unwrap();

    // A package that is only a link into the other design.
    #[cfg(unix)]
    {
        let module = fs::read(&monkey).unwrap();
        fs::write(b.at("other").join("real.py"), module).unwrap();
        fs::remove_file(&monkey).unwrap();
        std::os::unix::fs::symlink(b.at("other").join("real.py"), &monkey).unwrap();
        assert!(load(&[]).is_ok());
        let e = load(&forbidden).unwrap_err();
        assert!(e.contains("in the folder of a design"), "{e}");
    }
}

/// A design's folder that is there but can't be looked at could be anywhere.
#[cfg(unix)]
#[test]
fn a_design_folder_that_can_not_be_told_refuses_everything() {
    use std::os::unix::fs::PermissionsExt;
    let b = Bench::new();
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    fs::create_dir_all(b.at("locked/other")).unwrap();
    let set = |mode| fs::set_permissions(b.at("locked"), fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    // Nothing is locked for root.
    let is_root = fs::metadata(b.at("locked/other")).is_ok();
    let forbidden = [b.at("locked/other")];
    let got = load_altium(&path, &b.tool, &forbidden, &Cancel::default());
    let script = etchy_convert::testing::run_script(&b.tool, &forbidden);
    set(0o755);
    if !is_root {
        assert!(got.is_err());
        assert!(
            script.contains("can't tell what is in the folder"),
            "{script}"
        );
    }
}

fn nets(s: &Schematic) -> Vec<(String, Vec<String>)> {
    let pins = |n: &etchy_circuit::Net| n.pins.iter().map(|p| p.to_string()).collect();
    let nets = s.circuit.nets().values();
    nets.map(|n| (n.name.clone(), pins(n))).collect()
}

#[test]
fn a_map_of_pins_to_pads_is_listed() {
    let b = Bench::new();
    let with = |pads: &[&str]| {
        let mut d = drawing();
        // The footprint of R1 is the sixth record after its part.
        let map = d.add("RECORD=46|OwnerIndex=7");
        assert!(d.0[7].starts_with("RECORD=45"));
        for pad in pads {
            d.add(format!("RECORD=47|OwnerIndex={map}|{pad}"));
        }
        d
    };
    let plain = with(&["DesIntf=1|DesImpCount=1|DesImp0=1"]);
    let text = b.compare(&with(&[]), &plain, ["", ""]);
    assert!(text.starts_with("No changes."), "{text}");
    let swapped = with(&[
        "DesIntf=1|DesImpCount=1|DesImp0=2",
        "DesIntf=2|DesImpCount=1|DesImp0=1",
    ]);
    let text = b.compare(&plain, &swapped, ["", ""]);
    assert!(
        text.contains("pin 1 pad") && text.contains("pin 2 pad"),
        "{text}"
    );
}

/// What altium_monkey does not join, or is not known to join, ends the comparison before
/// anything is run. The whole list is in `altium_joins.txt`.
#[test]
fn unknown_connections_are_refused_by_name_and_place() {
    let b = Bench::new();
    let error = |records: &[&str]| {
        let mut d = drawing();
        for record in records {
            d.add(*record);
        }
        let path = b.project("design", &[("main.SchDoc", &d)], "");
        b.try_load(&path).map(|_| ()).map_err(|e| e.to_string())
    };
    let bus = "RECORD=26|LocationCount=2|X1=900|Y1=900|X2=990|Y2=900";
    let label = "RECORD=25|Location.X=950|Location.Y=900|Text=D[0..1]";
    assert_eq!(error(&[bus, label]), Ok(()));
    let e = error(&[
        bus,
        label,
        "RECORD=17|Location.X=990|Location.Y=900|Text=D[0..1]|IsCrossSheetConnector=T",
    ]);
    let e = e.unwrap_err();
    for part in [
        "etchy can't compare this design. That does not mean that anything is wrong with it",
        "a bus that meets the off-sheet connector D[0..1]. This is on",
        "main.SchDoc at 9900, 9000 mil",
        "could be missed",
        "What helps: single wires with net labels",
    ] {
        assert!(e.contains(part), "{e}");
    }
    let wire = "RECORD=27|LocationCount=2|X1=900|Y1=900|X2=990|Y2=900";
    assert!(error(&[wire, label])
        .unwrap_err()
        .contains("D[0..1] that meets a wire"));
    let odd = "RECORD=25|Location.X=950|Location.Y=900|Text=D[0:1..3]";
    assert!(error(&[odd])
        .unwrap_err()
        .contains("a form that is not supported"));
    // Memory for each net of it.
    let large = "RECORD=25|Location.X=950|Location.Y=900|Text=D[0..4000000000]";
    assert!(error(&[large])
        .unwrap_err()
        .contains("a form that is not supported"));
}

#[test]
fn what_altium_monkey_fails_at_is_named() {
    let b = Bench::new();
    let error = |more: &dyn Fn(&mut Drawing)| {
        let mut d = drawing();
        more(&mut d);
        let path = b.project("design", &[("main.SchDoc", &d)], "");
        b.try_load(&path).unwrap_err().to_string()
    };
    for name in ["10m\u{b2}", "A\u{b3}", "\u{b9}"] {
        let e = error(&|d| {
            d.add(format!("RECORD=25|Text={name}|%UTF8%Text={name}"));
        });
        assert!(
            e.contains(&format!("the name {name} on")) && e.contains("plain digits"),
            "{e}"
        );
    }
    let e = error(&|d| d.label("//CS", (900, 900)));
    assert!(e.contains("//CS") && e.contains("two slashes"), "{e}");
    // A mask over one pin of a part.
    let e = error(&|d| {
        d.part("R70", "MASKED", "1k", (900, 900));
        d.add("RECORD=211|Location.X=930|Location.Y=890|Corner.X=950|Corner.Y=910");
    });
    assert!(e.contains("only some of the part R70"), "{e}");
}

/// altium_monkey leaves out blanks at the ends of text.
#[test]
fn blanks_at_the_ends_are_compared_and_no_error() {
    let b = Bench::answering(
        "\n    for c in p['components']:\n        \
         c['parameters'] = {k.strip(): v.strip() for k, v in c['parameters'].items()}\n        \
         c['value'], c['footprint'], c['library_ref'] = [c[k].strip() for k in ('value', 'footprint', 'library_ref')]\n    \
         for n in p['nets']:\n        \
         for e in n['endpoints']: e['pin'] = e['pin'].strip()",
    );
    let with = |from: &str, to: &str| {
        let mut d = drawing();
        d.add("RECORD=41|OwnerIndex=1|Name=MPN|Text=X1");
        d.add("RECORD=41|OwnerIndex=1|Name=|Text=nameless");
        let changed = d.0.iter().filter(|r| r.contains(from)).count();
        assert!(changed > 0, "{from}");
        let first = d.0.iter_mut().find(|r| r.contains(from)).unwrap();
        *first = first.replace(from, to);
        d
    };
    let old = with("Text=X1", "Text=X1");
    for (from, to, listed) in [
        ("Text=X1", "Text=X1 ", "MPN"),
        ("Text=X1", "Text= X1", "MPN"),
        ("Name=MPN", "Name=MPN ", "MPN"),
        ("ModelName=R0402", "ModelName=R0402 ", "footprint"),
        ("LibReference=RES", "LibReference= RES", "symbol"),
        (
            "Name=P1|Designator=1",
            "Name=P1|Designator=1 ",
            "pin 1 is written",
        ),
        ("Text=nameless", "Text=changed", "(no name)"),
    ] {
        let text = b.compare(&old, &with(from, to), ["", ""]);
        assert!(text.contains(listed), "{to}: {text}");
        assert!(text.contains("0 net changes"), "{to}: {text}");
    }
}

#[test]
fn what_the_value_follows_is_listed() {
    let b = Bench::new();
    let with = |comment: &str, name: &str| {
        let mut d = Drawing::new();
        let at = d.part("R1", "RAAA", comment, (0, 0));
        if !name.is_empty() {
            d.add(format!("RECORD=41|OwnerIndex={at}|Name={name}|Text=47k"));
        }
        d
    };
    for (old, new, listed) in [
        (
            with("=Value", "Value"),
            with("=Resistance", "Resistance"),
            "Resistance",
        ),
        (with("47k", ""), with("=Value", "Value"), "Value"),
        (with("=Value", "Value"), with("47k", ""), "Value"),
        (with("47k", ""), with("47k", "Value"), "Value"),
    ] {
        let text = b.compare(&old, &new, ["", ""]);
        assert!(
            text.contains(listed) && text.contains("1 part change"),
            "{text}"
        );
    }
}

#[test]
fn an_entry_without_a_port_is_a_warning() {
    let mut top = Drawing::new();
    let at = top.sub("U_IO", "SUBA", "io.SchDoc");
    top.add(format!("RECORD=16|OwnerIndex={at}|Name=OPEN"));
    top.add(format!("RECORD=16|OwnerIndex={at}|Name=BOTH"));
    let mut io = drawing();
    io.add("RECORD=18|Name=BOTH");
    io.add("RECORD=18|Name=SPARE");
    let sheets = [("top.SchDoc", &top), ("io.SchDoc", &io)];
    let entry = "sheet_entry_not_linked_to_port";
    let port = "port_not_linked_to_sheet_symbol";
    // As altium_monkey says it, about the first record of this name.
    let says = |code: &str, name: &str| {
        let kind = if code == entry { 16 } else { 18 };
        Bench::answering(&format!(
            "rows = [r for f in self.files for r in records(self.folder + f)]\n    \
             own = [r['UNIQUEID'] for r in rows if (r['RECORD'], r.get('NAME')) == ('{kind}', '{name}')]\n    \
             p['diagnostics'] = [{{'severity': 'error', 'code': '{code}', 'message': \
             'It {name} not matched at 1mil,2mil', 'source_id': (own or ['?'])[0]}}]"
        ))
    };
    let open = says(entry, "OPEN").load(&sheets, "");
    let found = |s: &Schematic| {
        let mut all = s.warnings.iter();
        all.find(|w| w.kind == WarningKind::LeadsNowhere)
            .unwrap()
            .clone()
    };
    assert_eq!(found(&open).name, "OPEN");
    assert_eq!(found(&says(port, "SPARE").load(&sheets, "")).name, "SPARE");
    // Where the files have both sides, altium_monkey has lost it.
    for code in [entry, port] {
        let e = says(code, "BOTH").error(&sheets, "");
        assert!(e.contains("did not connect BOTH"), "{e}");
    }
    let e = says(entry, "NOWHERE").error(&sheets, "");
    assert!(e.contains("not in the files"), "{e}");
    let e = says("other", "OPEN").error(&sheets, "");
    assert!(e.contains("found errors"), "{e}");

    // The same name with nothing below another symbol is no excuse for this one.
    let other = top.sub("U_X", "SUBB", "x.SchDoc");
    top.add(format!("RECORD=16|OwnerIndex={other}|Name=BOTH"));
    let mut x = Drawing::new();
    x.part("Q1", "XAAA", "1k", (0, 0));
    x.add("RECORD=18|Name=SPARE");
    let sheets = [("top.SchDoc", &top), ("io.SchDoc", &io), ("x.SchDoc", &x)];
    for code in [entry, port] {
        let e = says(code, "BOTH").error(&sheets, "");
        assert!(e.contains("did not connect BOTH"), "{e}");
    }
}

/// The stand-in does not follow the file, which is a case of its own here.
#[test]
fn an_annotation_that_is_not_followed_is_listed() {
    let look = "def before(self):\n    \
        print(open(self.folder + self.path.replace('.PrjPcb', '.Annotation')).read().replace('\\n', ' ; '))\n\
        AltiumDesign.before = before\n\
        def tweak(self, p):\n    p['compile']['annotation']['status'] = 'loaded'\n\
        AltiumDesign.tweak = tweak";
    let b = Bench::with(look);
    let mut top = Drawing::new();
    top.sub("Repeat(CH,1,2)", "SUBA", "io.SchDoc");
    top.sub("U_X", "SUBB", "x.SchDoc");
    let mut x = Drawing::new();
    x.part("Q1", "XAAA", "1k", (0, 0));
    let load = |side: &str, uid: &str, logical: &str, physical: &str| {
        let sheets = [
            ("top.SchDoc", &top),
            ("io.SchDoc", &drawing()),
            ("x.SchDoc", &x),
        ];
        let path = b.project(side, &sheets, "");
        let text = format!(
            "[DesignatorManager]\nLogicalDesignator0={logical}\nUniqueID0={uid}\nPhysicalDesignator0={physical}\n"
        );
        fs::write(path.with_extension("Annotation"), text).unwrap();
        b.try_load(&path).unwrap()
    };
    let changed = |a: &Schematic, b: &Schematic| compare_schematics(a, b).unwrap().summary();
    let q1 = r"\SUBB\XAAA";
    let number = load("old", "", "", "")
        .circuit
        .parts()
        .keys()
        .find(|k| k.starts_with('Q'))
        .unwrap()
        .clone();
    // Every way to write the same path is understood, and one that is followed is quiet.
    for uid in [
        q1,
        r"SUBB\XAAA",
        r"\subb\xaaa",
        r"\SUBB\XAAA@1",
        r"\1SUBB\XAAA",
    ] {
        let s = load("old", uid, "Q1", &number);
        let passed_on = s
            .warnings
            .iter()
            .any(|w| w.text.contains("UniqueID0=\\AAA"));
        assert!(passed_on, "{uid}: {:?}", s.warnings);
        assert!(
            !s.circuit.parts()[&number]
                .fields
                .contains_key("annotation entry"),
            "{uid}"
        );
    }
    // Not followed, or not clear: on the part, with a warning.
    for (uid, logical, on) in [
        (q1, "Q1", &number[..]),
        (r"\XAAA", "Q1", &number),
        (r"\OLD\XAAA", "Q1", &number),
        (r"\NOTHING", "Q1", &number),
        (r"\SUBA\RAAA", "R1", "R1"),
        (r"\RAAA", "R1", "R1"),
    ] {
        let old = load("old", uid, logical, "N7");
        assert!(
            old.warnings
                .iter()
                .any(|w| w.text.contains(".Annotation") && w.text.contains(on)),
            "{uid}"
        );
        let new = load("new", uid, logical, "N8");
        let text = changed(&old, &new);
        assert!(
            text.contains("PhysicalDesignator=N8") && text.contains(on),
            "{uid}: {text}"
        );
    }
    // Of a part that is gone, nothing is said.
    let s = load("old", r"\GONE", "R99", "N7");
    assert!(
        !s.warnings.iter().any(|w| w.text.contains("R99,")),
        "{:?}",
        s.warnings
    );
}

#[test]
fn a_sheet_symbol_under_a_mask_is_said() {
    let mut top = Drawing::new();
    top.sub("U_IO", "SUBA", "io.SchDoc");
    top.add("RECORD=211|Location.X=-10|Location.Y=-10|Corner.X=200|Corner.Y=10");
    top.part("T1", "TAAA", "1k", (500, 500));
    let b = Bench::answering(
        "g = p['compiled_schematic_graph']; g['page_occurrences'].pop(); \
         g['component_occurrences'] = g['component_occurrences'][:1]; p['components'] = p['components'][:1]; \
         p['nets'] = [n for n in p['nets'] if n['endpoints'][0]['designator'] == 'T1']",
    );
    let s = b.load(&[("top.SchDoc", &top), ("io.SchDoc", &drawing())], "");
    assert_eq!(s.circuit.parts().len(), 1);
    assert!(
        s.warnings[0]
            .text
            .contains("under a compile mask where its sheet symbol is"),
        "{:?}",
        s.warnings
    );
}

#[test]
fn an_entry_for_several_parts_is_text() {
    let b = Bench::new();
    let mut top = Drawing::new();
    top.sub("Repeat(CH,1,2)", "SUBA", "io.SchDoc");
    let sheets = [("top.SchDoc", &top), ("io.SchDoc", &drawing())];
    let with = |value: &str| {
        let text = format!(
            "[ProjectVariant1]\nDescription=Lite\nParamDesignator1=R1\n\
             ParamVariation1=ParameterName=MPN|VariantValue={value}\n"
        );
        b.load(&sheets, &text)
    };
    let s = with("X");
    assert!(
        !s.warnings
            .iter()
            .any(|w| w.text.contains("not in the design")),
        "{:?}",
        s.warnings
    );
    assert!(
        s.warnings[0].text.contains("several parts"),
        "{:?}",
        s.warnings
    );
    let text = compare_schematics(&s, &with("Y")).unwrap().summary();
    assert!(text.contains("VariantValue=Y"), "{text}");
}

#[test]
fn how_channels_are_named_is_passed_on() {
    let b = Bench::with(
        "def before(self):\n    \
         assert 'ChannelDesignatorFormatString=$Component/$RoomName:x' in self.text, self.text\n\
         AltiumDesign.before = before",
    );
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    let text = fs::read_to_string(&path).unwrap();
    let format = "[Design]\nChannelDesignatorFormatString=$Component/$RoomName:x\n";
    fs::write(&path, text.replace("[Design]\n", format)).unwrap();
    b.try_load(&path).unwrap();
}

/// A design with every kind of field that etchy makes, and then a parameter named like each
/// of them. Neither may take the place of the other, also not in a variant.
#[test]
fn a_parameter_named_like_etchys_field_is_kept_apart() {
    let b = Bench::with(
        "def before(self):\n    pass\n\
         def tweak(self, p):\n    p['compile']['annotation']['status'] = 'loaded'\n\
         AltiumDesign.tweak = tweak",
    );
    let mut top = Drawing::new();
    top.sub("Repeat(CH,1,2)", "SUBA", "io.SchDoc");
    let make = |names: &[String], text: &str| {
        let mut io = Drawing::new();
        let at = io.part("R1", "RAAA", "=Value", (0, 0));
        assert!(io.0[at + 6].starts_with("RECORD=45"));
        let map = io.add(format!("RECORD=46|OwnerIndex={}", at + 6));
        io.add(format!("RECORD=47|OwnerIndex={map}|DesIntf=1|DesImp0=2"));
        io.add(format!("RECORD=41|OwnerIndex={at}|Name=Value|Text=1k"));
        io.add(format!("RECORD=41|OwnerIndex={at}|Name=|Text=nameless"));
        let pin = "OwnerPartId=1|PinLength=10|Name=X";
        io.add(format!(
            "RECORD=2|OwnerIndex={at}|{pin}|PinConglomerate=4|Location.X=700|Designator=7 "
        ));
        for x in [800, 900] {
            io.add(format!(
                "RECORD=2|OwnerIndex={at}|{pin}|PinConglomerate=0|Location.X={x}|Designator=8"
            ));
        }
        for name in names {
            for text in [text, "second"] {
                io.add(format!("RECORD=41|OwnerIndex={at}|Name={name}|Text={text}"));
            }
        }
        let variant = "[ProjectVariant1]\nDescription=Lite\nParamDesignator1=R1\n\
            ParamVariation1=ParameterName=MPN|VariantValue=Y\n\
            Variation1=Designator=R1_1SUBA|UniqueId=\\1SUBA\\RAAA|Kind=2|AlternatePart=Z\n\
            Variation2=Designator=R1_2SUBA|UniqueId=\\2SUBA\\RAAA|Kind=7\n";
        let path = b.project(
            "design",
            &[("top.SchDoc", &top), ("io.SchDoc", &io)],
            variant,
        );
        let entry = "[DesignatorManager]\nLogicalDesignator0=R1\nUniqueID0=\\RAAA\nPhysicalDesignator0=N7\n";
        fs::write(path.with_extension("Annotation"), entry).unwrap();
        b.try_load(&path).unwrap().circuit
    };
    let plain = make(&[], "");
    let mut made = BTreeMap::new();
    for part in plain.parts().values() {
        made.extend(part.fields.clone());
    }
    for fields in plain.variants()["Lite"].values() {
        made.extend(fields.clone());
    }
    // The pins of units that differ and a second name have endings of their own.
    made.remove("MPN");
    for name in [
        "units",
        "value",
        "footprint",
        "fitted",
        "symbol",
        "description",
        "design item",
        "library",
        "kind",
        "value follows",
        "annotation entry",
        "alternate part (as text)",
        "variation kind",
        "(no name)",
        "entry for R1 on the sheet",
        "pin 1 type",
        "pin 7 hidden",
        "pin 7 is written",
        "pin 1 pad",
        "pin 8 is drawn 2 times",
    ] {
        assert!(
            made.contains_key(name),
            "the design has no {name}: {:?}",
            made.keys()
        );
    }
    // `=Value` means `value` too, so that one has a test of its own.
    made.remove("value");
    let names: Vec<String> = made.keys().cloned().collect();
    let both = make(&names, "the user's");
    for (designator, part) in plain.parts() {
        let now = &both.parts()[designator].fields;
        for (name, text) in &part.fields {
            assert_eq!(now.get(name), Some(text), "etchy's {name} is another one");
        }
        for name in &names {
            assert_eq!(now[&format!("{name} (field)")], "the user's", "{name}");
            assert_eq!(now[&format!("{name} (field) (copy 2)")], "second", "{name}");
        }
    }
    assert_eq!(plain.variants()["Lite"], both.variants()["Lite"]);
}

/// Of several pins with odd numbers, each gets its own back.
#[test]
fn numbers_that_are_read_otherwise_stay_the_files_own() {
    let b = Bench::answering(
        "\n    for n in p['nets']:\n        \
         for e in n['endpoints']: e['pin'] = e['pin'].replace(chr(0xb5), '?')",
    );
    let mut d = drawing();
    for record in d.0.iter_mut().filter(|r| r.contains("Designator=1")) {
        *record = record.replace("Designator=1", "%UTF8%Designator=\u{b5}|Designator=1");
    }
    let s = b.load(&[("main.SchDoc", &d)], "");
    assert_eq!(nets(&s)[0].1, ["R1.\u{b5}"]);
}

#[test]
fn a_project_with_odd_text_is_refused() {
    let b = Bench::new();
    let d = drawing();
    for (more, expected) in [
        (
            "[Parameter1]\nName=A\nValue=1\r[Document9]\rDocumentPath=x\n",
            "middle of a line",
        ),
        ("[Parameter1]\nName=A\nValue=1\t2\n", "not text"),
        ("[Parameter1]\nName=A\n[Parameter1]\nName=B\n", "twice"),
        ("[Parameter1]\nName=A\nname=B\n", "twice"),
        ("[Parameter1]\n[]x=1\n", "not quite a section"),
        ("[Parameter1]\n;x=1\n", "wrong name"),
    ] {
        let e = b.error(&[("main.SchDoc", &d)], more);
        assert!(
            e.contains(expected) && e.contains("main.PrjPcb"),
            "{more:?}: {e}"
        );
    }
    let annotation = b.at("design/main.Annotation");
    b.project("design", &[("main.SchDoc", &d)], "");
    fs::write(
        &annotation,
        "[DesignatorManager]\nChannelName0=a\u{2028}[X]\n",
    )
    .unwrap();
    let e = b
        .try_load(&b.at("design/main.PrjPcb"))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("main.Annotation") && e.contains("middle of a line"),
        "{e}"
    );
}

#[test]
fn a_python_in_the_design_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let python = fake_python(&t.path().join("design/python"), VERSION, "");
    let path = t.path().join("design/main.PrjPcb");
    write_project(&path, &[("main.SchDoc", &drawing())], "");
    let options = |explicit: Option<&PathBuf>| FindOptions {
        explicit: explicit.cloned(),
        forbidden: design_folders(&path).unwrap(),
        cancel: Cancel::default(),
    };
    let e = find_altium_python(&options(Some(&python)))
        .unwrap_err()
        .to_string();
    assert!(e.contains("inside the design folder"), "{e}");
    let places = Places {
        path: Some(env::join_paths([python.parent().unwrap()]).unwrap()),
        ..Places::default()
    };
    let e = find_altium_python_in(&options(None), &places)
        .unwrap_err()
        .to_string();
    assert!(e.contains("skipped, it is in the design folder"), "{e}");
    let tool = Tool {
        path: python,
        name: "altium_monkey".into(),
        version: VERSION.into(),
    };
    let e = load_altium(&path, &tool, &[], &Cancel::default())
        .unwrap_err()
        .to_string();
    assert!(e.contains("inside the design folder"), "{e}");
}

#[test]
fn the_first_python_with_altium_monkey_is_used() {
    let t = tempfile::tempdir().unwrap();
    let with = fake_python(&t.path().join("with"), VERSION, "");
    let without = fake_python(&t.path().join("without"), VERSION, "");
    let packages = contents(&t.path().join("without"));
    let about = packages.keys().find(|p| p.ends_with("METADATA")).unwrap();
    fs::remove_dir_all(about.parent().unwrap()).unwrap();
    let find = |folders: &[&PathBuf], variable: Option<&PathBuf>| {
        let places = Places {
            variable: variable.map(|p| p.clone().into_os_string()),
            path: Some(env::join_paths(folders.iter().map(|p| p.parent().unwrap())).unwrap()),
            ..Places::default()
        };
        find_altium_python_in(&FindOptions::default(), &places)
    };
    let tool = find(&[&without, &with], None).unwrap();
    assert_eq!(tool.path.parent(), with.parent());
    assert_eq!(
        (tool.name.as_str(), tool.version.as_str()),
        ("altium_monkey", VERSION)
    );
    let e = find(&[&without], None).unwrap_err().to_string();
    for part in ["pip install altium-monkey", "ETCHY_ALTIUM_PYTHON"] {
        assert!(e.contains(part), "{e}");
    }
    // The one that is named is not replaced by another.
    let e = find(&[&with], Some(&without)).unwrap_err().to_string();
    assert!(
        e.contains("ETCHY_ALTIUM_PYTHON is") && e.contains("pip install"),
        "{e}"
    );
    let e = find(&[&with], Some(&"python3".into()))
        .unwrap_err()
        .to_string();
    assert!(e.contains("full path"), "{e}");
}

#[test]
fn another_version_gives_a_warning() {
    let t = tempfile::tempdir().unwrap();
    let python = fake_python(&t.path().join("python"), "2027.1.1", "");
    let options = FindOptions {
        explicit: Some(python),
        ..FindOptions::default()
    };
    let tool = find_altium_python(&options).unwrap();
    let path = t.path().join("design/main.PrjPcb");
    write_project(&path, &[("main.SchDoc", &drawing())], "");
    let s = load_altium(&path, &tool, &[], &Cancel::default()).unwrap();
    assert_eq!(s.warnings[0].kind, WarningKind::UntestedVersion);
    assert!(s.warnings[0].text.contains("2027.1.1"));
}

#[test]
fn a_python_that_hangs_can_be_cancelled() {
    let b = Bench::with("import time\nAltiumDesign.before = lambda self: time.sleep(100)");
    let path = b.project("design", &[("main.SchDoc", &drawing())], "");
    let cancel = Cancel::default();
    let start = Instant::now();
    let got = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(700));
            cancel.cancel();
        });
        load_altium(&path, &b.tool, &[], &cancel)
    });
    assert!(matches!(got, Err(ConvertError::Cancelled)), "{got:?}");
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[test]
fn messages_have_the_designs_own_names() {
    let b = Bench::with(
        "def before(self):\n    print('skipping', self.folder + self.files[0])\nAltiumDesign.before = before",
    );
    let s = b.load(&[("main.SchDoc", &drawing())], "");
    assert_eq!(s.warnings[0].text, "altium_monkey: skipping main.SchDoc");
}

#[test]
fn several_boards_are_read_and_one_can_fail() {
    let b = Bench::with(
        "own = AltiumPcbDoc.from_file.__func__\n\
         def from_file(cls, path):\n    board = own(cls, path)\n    \
         assert not any(n.name == 'FAIL' for n in board.nets), 'no good'\n    return board\n\
         AltiumPcbDoc.from_file = classmethod(from_file)",
    );
    let write = |name: &str, bytes: Vec<u8>| {
        fs::write(b.at(name), bytes).unwrap();
        b.at(name)
    };
    let parts = ["|SOURCEDESIGNATOR=R1", "|SOURCEDESIGNATOR=U1"];
    let good = pcb_doc(
        &parts,
        &["|NAME=A", "|NAME=GND"],
        &["0,1,0", "0,2,1", "1,7,1", "1,8,", ",1,1"],
    );
    let files = [
        write("one.PcbDoc", good.clone()),
        write("text.PcbDoc", b"not a board".to_vec()),
        write("fails.PcbDoc", pcb_doc(&parts, &["|NAME=FAIL"], &[])),
        b.at("gone.PcbDoc"),
        write("two.PcbDoc", good),
    ];
    let read = |cancel: &Cancel| altium_board_nets(&files, &b.tool, &[], cancel);
    let boards = read(&Cancel::default()).unwrap();
    for n in [0, 4] {
        let board = boards[n].as_ref().unwrap();
        assert_eq!(board.file, files[n]);
        let pins: Vec<String> = board.pins.keys().map(|p| p.to_string()).collect();
        assert_eq!(pins, ["R1.1", "R1.2", "U1.7", "U1.8"]);
        assert_eq!(board.pins[&Pin::new("U1", "8")], [None].into());
    }
    let errors: Vec<&str> = boards
        .iter()
        .filter_map(|b| b.as_ref().err().map(String::as_str))
        .collect();
    assert_eq!(errors[0], "it is not an Altium board");
    assert!(errors[1].contains("AssertionError: no good"), "{errors:?}");
    assert!(errors[2].contains("no such file"), "{errors:?}");
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(matches!(read(&cancel), Err(ConvertError::Cancelled)));
}

/// `drawing()` joins R1.2 and R2.1, and leaves R1.1 and R2.2 alone.
#[test]
fn a_project_is_checked_against_the_boards_that_it_lists() {
    let b = Bench::new();
    let parts = ["|SOURCEDESIGNATOR=R1", "|SOURCEDESIGNATOR=R2"];
    let nets = ["|NAME=X", "|NAME=Y", "|NAME=Z"];
    let good = pcb_doc(&parts, &nets, &["0,1,0", "0,2,1", "1,1,1", "1,2,2"]);
    // R2.1 is not joined to R1.2 here.
    let other = pcb_doc(&parts, &nets, &["0,1,0", "0,2,1", "1,1,", "1,2,2"]);
    let strange = pcb_doc(
        &["|SOURCEDESIGNATOR=Q1", "|SOURCEDESIGNATOR=Q2"],
        &nets,
        &["0,1,0", "1,1,1"],
    );
    let listed = |names: &[&str]| -> String {
        let line = |(n, name): (usize, &&str)| format!("[Document9{n}]\nDocumentPath={name}\n");
        names.iter().enumerate().map(line).collect()
    };
    let load = |side: &str, sheet: &Drawing, boards: &[(&str, &[u8])]| {
        let names: Vec<&str> = boards.iter().map(|(name, _)| *name).collect();
        let path = b.project(side, &[("main.SchDoc", sheet)], &listed(&names));
        for (name, bytes) in boards {
            fs::write(b.at(side).join(name), bytes).unwrap();
        }
        b.try_load(&path).unwrap()
    };
    let old = load("old", &drawing(), &[("one.PcbDoc", &good)]);
    assert!(old.files.iter().any(|f| f.ends_with("one.PcbDoc")));
    let summary = |new: &Schematic| {
        let report = compare_schematics(&old, new).unwrap();
        assert!(!report.any_changes());
        report.summary()
    };
    let text = summary(&load("same", &drawing(), &[("one.PcbDoc", &good)]));
    assert!(
        text.starts_with("CHECKED AGAINST THE BOARD\n  both: 4 pins agree with one.PcbDoc."),
        "{text}"
    );

    let boards: [(&str, &[u8]); 3] = [
        ("one.PcbDoc", &other),
        ("panel.PcbDoc", &strange),
        ("bad.PcbDoc", b"x"),
    ];
    let text = summary(&load("new", &drawing(), &boards));
    for part in [
        "! The boards of the two revisions do not agree with their schematics in the same way",
        "  old: 4 pins agree with one.PcbDoc.",
        "! new: 2 of 4 pins agree with one.PcbDoc.",
        "new: panel.PcbDoc not checked: only 0 of its 2 parts are on the schematic",
        "new: bad.PcbDoc not checked: it is not an Altium board",
        "new: joined on the schematic, apart on the board: B is (no net), Y there (R1.2 / R2.1)",
    ] {
        assert!(text.contains(part), "{part} is not in\n{text}");
    }

    // Two boards of one design, each with one of the parts.
    let half = |n: usize, pads: &[&str]| pcb_doc(&parts[n..=n], &nets, pads);
    let (one, two) = (half(0, &["0,1,0", "0,2,1"]), half(1, &["0,1,0", "0,2,1"]));
    let text = summary(&load(
        "two",
        &drawing(),
        &[("1.PcbDoc", &one), ("2.PcbDoc", &two)],
    ));
    assert!(
        text.contains("new: 1 pin agrees with 1.PcbDoc. 1 pin could not be compared: 1 pin is only joined with \
             pins that the other side does not have (R1.2).\n  new: 1 pin agrees with 2.PcbDoc."),
        "{text}"
    );
    let text = summary(&load("half", &drawing(), &[("1.PcbDoc", &one)]));
    assert!(
        text.contains("1 part is not on the board (R2), and 1 pin is only"),
        "{text}"
    );

    // The footprint of R1 has its pads the other way round, and the symbol says so.
    let mut turned = drawing();
    let map = turned.add("RECORD=46|OwnerIndex=7");
    for (pin, pad) in [(1, 2), (2, 1)] {
        turned.add(format!(
            "RECORD=47|OwnerIndex={map}|DesIntf={pin}|DesImpCount=1|DesImp0={pad}"
        ));
    }
    let board = pcb_doc(
        &parts,
        &nets,
        &["0,2,0", "0,1,1", "1,1,1", "1,2,2", "0,3,1"],
    );
    let own = load("turned", &turned, &[("one.PcbDoc", &board)]);
    let report = compare_schematics(&own, &own).unwrap().summary();
    assert!(
        report.contains("both: 4 pins agree with one.PcbDoc. 1 pad has no pin (R1.pad 3)"),
        "{report}"
    );
}

/// Python fails at the boards only. The schematics are compared all the same.
#[test]
fn a_python_that_fails_at_boards_is_said() {
    let b = Bench::with("def from_file(cls, path):\n    raise SystemExit('no boards today')\nAltiumPcbDoc.from_file = classmethod(from_file)");
    let path = b.project(
        "design",
        &[("main.SchDoc", &drawing())],
        "[Document9]\nDocumentPath=b.PcbDoc\n",
    );
    fs::write(b.at("design/b.PcbDoc"), pcb_doc(&[], &[], &[])).unwrap();
    let s = b.try_load(&path).unwrap();
    let text = compare_schematics(&s, &s).unwrap().summary();
    assert!(
        text.contains("Board b.PcbDoc not checked:") && text.contains("no boards today"),
        "{text}"
    );
}

/// [`drawing`] on a sheet of 15 x 9.5 inches.
fn on_a_page() -> Drawing {
    let mut d = drawing();
    d.0[0] += "|SheetStyle=6";
    d
}

/// The drawing of each sheet as text, or why there is none.
fn drawn(s: &Schematic) -> Vec<Result<String, String>> {
    let sheets = s.sheets().unwrap();
    let drawings = draw_sheets(s, &sheets, &[], &Cancel::default()).unwrap();
    assert_eq!(drawings.len(), sheets.len());
    let text = |svg: std::sync::Arc<Vec<u8>>| String::from_utf8(svg.to_vec()).unwrap();
    drawings.into_iter().map(|d| d.svg.map(text)).collect()
}

#[test]
fn every_use_of_a_sheet_has_places_and_the_one_drawing() {
    use etchy_circuit::{trace, Place};
    let b = Bench::new();
    let mut top = Drawing::new();
    top.0[0] += "|SheetStyle=6";
    top.sub("Repeat(CH,1,2)", "SUBA", r"parts\io.SchDoc");
    let mut io = on_a_page();
    // Only drawn, and it could be taken for a file.
    io.add("RECORD=4|Location.X=5|Location.Y=5|Text=see notes/power.pdf");
    let files = [("top.SchDoc", &top), (r"parts\io.SchDoc", &io)];
    let path = b.project("design", &files, "");
    let before = contents(&b.at("design"));
    let s = b.try_load(&path).unwrap();
    let sheets = s.sheets().unwrap();
    let names: Vec<&str> = sheets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["top", "io, use 1 of 2", "io, use 2 of 2"]);
    assert_eq!(sheets[0].note, None);
    assert!(sheets[1].note.as_ref().unwrap().contains("may differ"));
    assert_eq!(sheets[1].page, Some((381.0, 241.3)));
    // Each use has its own part numbers, at the same places.
    let parts =
        |n: usize| -> Vec<&str> { sheets[n].symbols.iter().map(|s| s.part.as_str()).collect() };
    let all: Vec<&str> = s.circuit.parts().keys().map(String::as_str).collect();
    let mut both = [parts(1), parts(2)].concat();
    both.sort_unstable();
    assert_eq!(both, all);
    assert_eq!(sheets[0].sub_sheets.len(), 2);
    assert_eq!(sheets[0].sub_sheets[1].id, sheets[2].id);
    // Down from the top: pin 2 of R1 is 40 from the left and 950 from there.
    let pin = &sheets[1].symbols[0].pins[1];
    assert_eq!(pin.at, (4_000_000, 95_000_000));
    let traced = trace(&sheets, &s.circuit);
    for (net, pins) in s.circuit.nets().iter().map(|(name, net)| (name, &net.pins)) {
        for pin in pins {
            let places = traced.iter().map(|t| t.as_ref().unwrap().place(pin, net));
            let proven = places.filter(|p| matches!(p, Place::Proven(_))).count();
            assert_eq!(proven, 1, "{pin} on {net}");
        }
    }

    let drawings = drawn(&s);
    let svg = drawings[1].as_ref().unwrap();
    assert_eq!(Ok(svg), drawings[2].as_ref());
    assert!(svg.contains("see notes/power.pdf"), "{svg}");
    // The file below a sheet symbol has its own name and no folder.
    let top = drawings[0].as_ref().unwrap();
    assert!(top.contains("'io.SchDoc'"), "{top}");
    assert_eq!(contents(&b.at("design")), before);
}

#[test]
fn a_sheet_that_is_not_drawn_says_why() {
    let sheets = |d: &Drawing| vec![("main.SchDoc", d.clone())];
    let load = |b: &Bench, d: &Drawing| {
        let own = sheets(d);
        let own: Vec<(&str, &Drawing)> = own.iter().map(|(n, d)| (*n, d)).collect();
        b.load(&own, "")
    };
    let b = Bench::with("AltiumSchDoc.size = lambda self: '1000 1000'");
    let error = drawn(&load(&b, &on_a_page())).remove(0).unwrap_err();
    assert_eq!(error, "its drawing has another size than the sheet");
    let mut odd = drawing();
    odd.0[0] += "|SheetStyle=99";
    let error = drawn(&load(&b, &odd)).remove(0).unwrap_err();
    assert_eq!(error, "the size of the sheet is not known");
    let b = Bench::with("AltiumSchDoc.size = lambda self: 1 / 0");
    let error = drawn(&load(&b, &on_a_page())).remove(0).unwrap_err();
    assert!(error.contains("ZeroDivisionError"), "{error}");
    // One that is too large is left out, and the others are there.
    let b = Bench::with(
        "def size(self):\n    big = any(r.get('TEXT') == 'BIG' for r in self.records)\n    \
         return '15000 9500' + ' ' * (big * 65 * 1024 * 1024)\nAltiumSchDoc.size = size",
    );
    let mut big = Drawing::new();
    big.0[0] += "|SheetStyle=6";
    big.label("BIG", (0, 0));
    let s = b.load(&[("big.SchDoc", &big), ("main.SchDoc", &on_a_page())], "");
    let drawings = drawn(&s);
    let error = drawings[0].as_ref().unwrap_err();
    assert!(error.contains("larger than etchy shows"), "{error}");
    assert!(drawings[1].is_ok());
    // It may not write anything.
    let b = Bench::with("AltiumSchDoc.size = lambda self: open('x.txt', 'w')");
    let error = drawn(&load(&b, &on_a_page())).remove(0).unwrap_err();
    assert!(error.contains("etchy does not allow open"), "{error}");
}

#[test]
fn a_wrongly_read_part_and_a_mask_have_no_marks() {
    use etchy_circuit::{trace, Pin, Place};
    let b = Bench::new();
    let s = b.load(&[("main.SchDoc", &on_a_page())], "");
    let mut sheets = s.sheets().unwrap();
    let place = |sheets: &[etchy_circuit::Sheet]| {
        trace(sheets, &s.circuit)[0]
            .as_ref()
            .map(|t| t.place(&Pin::new("R1", "1"), "A"))
            .map_err(Clone::clone)
    };
    assert!(matches!(place(&sheets), Ok(Place::Proven(_))));
    let pins = &mut sheets[0].symbols[0].pins;
    let (a, z) = (pins[0].at, pins[1].at);
    (pins[0].at, pins[1].at) = (z, a);
    assert!(!matches!(place(&sheets), Ok(Place::Proven(_))));
}
