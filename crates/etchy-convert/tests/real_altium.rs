//! Tests against the real altium_monkey. They run when `ETCHY_TEST_ALTIUM` names a
//! checkout of it, whose example projects are read. Nothing of it is part of etchy.
//! `ETCHY_ALTIUM_PYTHON` names a Python that has it installed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use etchy_convert::{
    compare_schematics, find_altium_python, load_altium, Cancel, FindOptions, Schematic, Tool,
};

fn setup() -> Option<(Tool, PathBuf)> {
    let checkout = PathBuf::from(env::var_os("ETCHY_TEST_ALTIUM")?);
    let projects = checkout.join("examples/assets/projects");
    assert!(projects.is_dir(), "{} is not there", projects.display());
    let tool = find_altium_python(&FindOptions::default()).unwrap();
    eprintln!("using altium_monkey {}", tool.version);
    Some((tool, projects))
}

/// Every project of the examples.
fn projects(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let is_project = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("PrjPcb"));
            if path.is_dir() {
                folders.push(path);
            } else if is_project {
                found.push(path);
            }
        }
    }
    found.sort();
    assert!(found.len() >= 7, "{found:?}");
    found
}

fn load(tool: &Tool, project: &Path) -> Schematic {
    load_altium(project, tool, &[], &Cancel::default())
        .unwrap_or_else(|e| panic!("{}: {e}", project.display()))
}

/// Runs a script of the test's own in the same Python.
fn python(tool: &Tool, script: &str, args: &[&Path]) -> String {
    let out = Command::new(&tool.path)
        .args(["-I", "-c", script])
        .args(args)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    String::from_utf8(out.stdout).unwrap()
}

/// The pads of the project's board: part, pad and net.
const BOARD: &str = r"
import sys
from altium_monkey import AltiumPcbDoc
board = AltiumPcbDoc.from_file(sys.argv[1])
for pad in board.pads:
    if pad.component_index is None or pad.component_index >= len(board.components):
        continue
    net = pad.net_index
    net = board.nets[net].name if net is not None and net < len(board.nets) else ''
    print(board.components[pad.component_index].designator, pad.designator, net, sep='\t')
";

#[test]
fn every_example_loads_and_is_the_same_as_itself() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    for project in projects(&folder) {
        let schematic = load(&tool, &project);
        let circuit = &schematic.circuit;
        eprintln!(
            "{}: {} parts, {} nets, {} variants",
            project.file_name().unwrap().to_string_lossy(),
            circuit.parts().len(),
            circuit.nets().len(),
            circuit.variants().len()
        );
        for warning in etchy_circuit::grouped(&schematic.warnings) {
            eprintln!("  {warning}");
        }
        let again = load(&tool, &project);
        assert_eq!(circuit, &again.circuit);
        assert_eq!(schematic.warnings, again.warnings);
        let report = compare_schematics(&schematic, &again).unwrap();
        assert!(!report.any_changes(), "{}", report.summary());
        // None of etchy's own names is left.
        let text = format!("{circuit:?} {:?}", schematic.warnings);
        assert!(!text.contains("etchy-"), "{}", project.display());
    }
}

/// Where a schematic and its board really differ. On this schematic the two nets are
/// joined, and on its board they are not.
const JOINED_ON_THE_SCHEMATIC: [&str; 2] = ["SPIFI_IO0", "SPIFI_IO1"];

/// The pins of one net on the schematic are on one net of the board, and the other way
/// round. Names do not matter.
#[test]
fn nets_agree_with_the_boards() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    let mut checked = 0;
    let mut differences = 0;
    for project in projects(&folder) {
        let text = String::from_utf8_lossy(&fs::read(&project).unwrap()).into_owned();
        let boards = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("DocumentPath="));
        let board = boards
            .filter(|b| b.to_lowercase().ends_with(".pcbdoc"))
            .map(|b| project.with_file_name(b.replace('\\', "/")))
            .find(|b| b.is_file());
        let Some(board) = board else { continue };
        checked += 1;
        let circuit = load(&tool, &project).circuit;
        let mut on_schematic: BTreeMap<(&str, &str), &str> = BTreeMap::new();
        for net in circuit.nets().values() {
            for pin in &net.pins {
                on_schematic.insert((&pin.part, &pin.number), &net.name);
            }
        }
        // Several pads can have one number, and then some may have no net.
        let pads = python(&tool, BOARD, &[&board]);
        let mut on_board: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
        for pad in pads.lines() {
            let [part, number, net] = pad.split('\t').collect::<Vec<_>>()[..] else {
                panic!("{pad}")
            };
            let part_of = circuit.parts().get(part);
            if part_of.is_some_and(|p| p.pins.contains_key(number)) {
                let nets = on_board.entry((part, number)).or_default();
                nets.extend(Some(net).filter(|n| !n.is_empty()));
            }
        }
        let mut to_board: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut to_schematic: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (pin, nets) in &on_board {
            // A lonely pin has a net of its own on the board, or none.
            let alone = format!("Net{}_{}", pin.0, pin.1);
            let own = on_schematic.get(pin).copied().unwrap_or(&alone);
            assert!(nets.len() < 2, "{pin:?} {nets:?}");
            let Some(net) = nets.first().copied() else {
                assert!(own == alone, "{pin:?} is on {own} and no net of the board");
                continue;
            };
            to_board.entry(leak(own)).or_default().insert(net);
            to_schematic.entry(net).or_default().insert(leak(own));
        }
        eprintln!("{}: {} pins", project.display(), on_board.len());
        for (net, others) in to_board.into_iter().chain(to_schematic) {
            if others.len() > 1 {
                assert_eq!(net, JOINED_ON_THE_SCHEMATIC[0], "{others:?}");
                assert_eq!(others, JOINED_ON_THE_SCHEMATIC.into());
                differences += 1;
            }
        }
    }
    assert!(checked >= 6);
    assert_eq!(differences, 1);
}

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

/// Edits a copy through altium_monkey itself. `d` is the sheet.
fn edit(tool: &Tool, project: &Path, sheet: &str, change: &str) -> PathBuf {
    let copy = tempfile::tempdir().unwrap().keep();
    for entry in fs::read_dir(project.parent().unwrap()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::copy(&path, copy.join(path.file_name().unwrap())).unwrap();
        }
    }
    let script = format!(
        "import sys\nimport altium_monkey as am\nfrom altium_monkey import *\n\
         d = AltiumSchDoc(sys.argv[1])\n\
         def part(name):\n    return next(c for c in d.components if any(\
         getattr(p, 'name', '') == 'Designator' and p.text == name for p in c.parameters))\n\
         {change}\nd.save(sys.argv[1])\n"
    );
    python(tool, &script, &[&copy.join(sheet)]);
    copy.join(project.file_name().unwrap())
}

#[test]
fn edits_made_by_altium_monkey_are_listed() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    let project = folder.join("m2_emmc/m2_emmc.PrjPcb");
    let old = load(&tool, &project);
    let symbols = folder.join("../schlib/R_2P.Schlib");
    let add = format!(
        "c = d.add_component_from_library({:?}, 'R_2P', 'R99', 5000, 5000)\n\
         c.add_parameter('Value', '4k7')\n\
         for pin, net in (('1', 'CLK'), ('2', 'CMD')):\n    \
         x, y = c.get_pin_hotspot(pin)\n    \
         d.add_object(make_sch_net_label(location_mils=SchPointMils(x, y), text=net))",
        symbols.display().to_string()
    );
    let label = "[l for l in d.net_labels if l.text == '{}' and l.location.x < 800][0]";
    let label = |name: &str| label.replace("{}", name);
    for (what, change, expected) in [
        ("nothing", String::new(), vec!["No changes."]),
        (
            "value",
            "next(p for p in part('R5').parameters if p.name == 'Value').text = '999k'".into(),
            vec!["R5 ", "999k", "1 part change"],
        ),
        (
            "swapped labels",
            format!(
                "a, b = {}, {}\na.text, b.text = 'D1', 'D0'",
                label("D0"),
                label("D1")
            ),
            vec!["! D0 ", "! D1 ", "2 net changes"],
        ),
        (
            "moved wire",
            "w = [w for w in d.wires if w.points[0].x == 610 and w.points[0].y == 1400][0]\n\
             w.points = [CoordPoint(p.x, p.y + 4000) for p in w.points]"
                .into(),
            vec!["! D3 ", "lost J1.", "1 net change"],
        ),
        (
            "renamed net",
            "for l in d.net_labels:\n    if l.text == 'D3':\n        l.text = 'DATA3'".into(),
            vec!["D3 ", "now DATA3", "1 rename"],
        ),
        (
            "deleted part",
            "assert d.remove_object(part('R5'))".into(),
            vec!["- R5 "],
        ),
        ("added part", add, vec!["+ R99", "4k7", "CLK", "CMD"]),
        (
            "moved only",
            "for l in d.net_labels:\n    l.location = CoordPoint(l.location.x + 1, l.location.y)"
                .into(),
            vec!["No changes."],
        ),
    ] {
        let copy = edit(&tool, &project, "m2_emmc.SchDoc", &change);
        let report = compare_schematics(&old, &load(&tool, &copy)).unwrap();
        let text = report.summary();
        eprintln!("== {what}\n{text}");
        for part in expected {
            assert!(text.contains(part), "{what}: {part} is not in\n{text}");
        }
        fs::remove_dir_all(copy.parent().unwrap()).unwrap();
    }
}

#[test]
fn channels_annotations_and_second_top_sheets() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    let project = folder.join("simple_hierchical/simple.PrjPCB");
    let numbers = |s: &Schematic| s.circuit.parts().keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        numbers(&load(&tool, &project)),
        ["J1", "J2", "R1_1", "R1_2", "R2_1", "R2_2"]
    );

    // The project's own number for the first R1, under the path of its ids.
    let copy = edit(&tool, &project, "parent.SchDoc", "");
    let one = load(&tool, &copy).circuit.parts()["R1_1"].clone();
    let id = one.ids.first().unwrap();
    let text = format!(
        "[DesignatorManager]\nLogicalDesignator0=R1\nLogicalPartID0=1\n\
         DocumentName0=child.SchDoc\nChannelName0=U_child1\nUniqueID0={id}\n\
         PhysicalDesignator0=R77\nPhysicalDesignatorLocked0=0\n"
    );
    fs::write(copy.with_extension("Annotation"), text).unwrap();
    let renumbered = load(&tool, &copy);
    assert!(numbers(&renumbered).contains(&"R77".to_string()));
    let report = compare_schematics(&load(&tool, &project), &renumbered).unwrap();
    let text = report.summary();
    assert!(text.contains("R1_1") && text.contains("R77"), "{text}");
    assert!(!text.contains("! "), "no connection changed: {text}");
    fs::remove_file(copy.with_extension("Annotation")).unwrap();

    // Three channels from one sheet symbol.
    let channels = "next(s for s in d.sheet_names if s.text == 'U_child1').text = 'Repeat(CH,1,3)'";
    let repeated = edit(&tool, &project, "parent.SchDoc", channels);
    assert_eq!(load(&tool, &repeated).circuit.parts().len(), 2 + 2 * 4);

    // A port without an entry, and an entry without a port, are what an unfinished design
    // has. Which ones they are is in the warnings, and the nets show what came off.
    let rename = "next(p for p in d.ports if p.name == 'OUT').name = 'SPARE'";
    let open = load(&tool, &edit(&tool, &project, "child.SchDoc", rename));
    let texts: Vec<&str> = open.warnings.iter().map(|w| w.text.as_str()).collect();
    for part in [
        "sheet entry OUT has no port",
        "port SPARE has no sheet entry",
    ] {
        assert!(texts.iter().any(|t| t.contains(part)), "{texts:?}");
    }
    let report = compare_schematics(&load(&tool, &project), &open).unwrap();
    assert!(report.summary().contains("NETS"), "{}", report.summary());

    // altium_monkey leaves out a second top sheet and says nothing.
    let listed =
        fs::read_to_string(&copy).unwrap() + "\n[Document99]\nDocumentPath=second.SchDoc\n";
    fs::write(&copy, listed).unwrap();
    fs::copy(
        copy.with_file_name("child.SchDoc"),
        copy.with_file_name("second.SchDoc"),
    )
    .unwrap();
    let e = load_altium(&copy, &tool, &[], &Cancel::default()).unwrap_err();
    assert!(e.to_string().contains("left out the sheet"), "{e}");
}
