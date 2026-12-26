//! Tests against the real altium_monkey. They run when `ETCHY_TEST_ALTIUM` names a
//! checkout of it, whose example projects are read. Nothing of it is part of etchy.
//! `ETCHY_ALTIUM_PYTHON` names a Python that has it installed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs};

use etchy_circuit::BoardNet;
use etchy_convert::altium_joins::{cell, table, Row, TABLE};
use etchy_convert::testing::joins::{accepts, cases, forms, longer_ways, threes, Case, Project};
use etchy_convert::testing::random;
use etchy_convert::{
    altium_board_nets, compare_schematics, find_altium_python, load_altium, Cancel, FindOptions,
    Schematic, Tool,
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

/// For each project, its nets as lists of pins.
const NETS: &str = r"
import json
import sys
from altium_monkey import AltiumDesign
for path in open(sys.argv[1], encoding='utf-8').read().splitlines():
    try:
        nets = AltiumDesign.from_prjpcb(path).to_json(
            include_indexes=False, include_compile_metadata=True, include_pnp=False)['nets']
        nets = [[e['designator'] + '.' + e['pin'] for e in n['endpoints'] if e['role'] == 'pin']
                for n in nets]
    except Exception as error:
        nets = [[repr(error)]]
    print(json.dumps(nets))
";

/// What altium_monkey finds in many small projects, some at a time.
fn nets_of(tool: &Tool, projects: &[&Project]) -> Vec<Vec<Vec<String>>> {
    nets_with(tool, projects, NETS)
}

fn nets_with(tool: &Tool, projects: &[&Project], script: &str) -> Vec<Vec<Vec<String>>> {
    let count = std::thread::available_parallelism().map_or(4, usize::from);
    let size = projects.len().div_ceil(count);
    std::thread::scope(|scope| {
        let run = |own: &[&Project]| {
            let folder = tempfile::tempdir().unwrap();
            let mut list = String::new();
            for (n, project) in own.iter().enumerate() {
                let to = folder.path().join(n.to_string());
                project.write(&to);
                list += &format!("{}\n", to.join("main.PrjPcb").display());
            }
            let file = folder.path().join("list");
            fs::write(&file, list).unwrap();
            let said = python(tool, script, &[&file]);
            let nets = said.lines().map(|line| serde_json::from_str(line).unwrap());
            nets.collect::<Vec<_>>()
        };
        let all = projects
            .chunks(size)
            .map(|own| scope.spawn(move || run(own)));
        let all: Vec<_> = all.collect();
        all.into_iter()
            .flat_map(|one| one.join().unwrap())
            .collect()
    })
}

/// Whether each pin of one side is on the net of its pin on the other side, and no two
/// pins of a side are on one net.
fn is_joined_in(project: &Project, nets: &[Vec<String>], one_net: bool) -> bool {
    let find = |pin: &String| {
        let is = |name: &String| match pin.split_once('*') {
            Some((start, end)) => name.starts_with(start) && name.ends_with(end),
            None => name == pin,
        };
        let mut on = nets
            .iter()
            .enumerate()
            .filter(|(_, net)| net.iter().any(is));
        let first = on.next().map(|(n, _)| n);
        first.filter(|_| on.next().is_none())
    };
    let [a, b] = &project.pins;
    assert!(!a.is_empty() && !b.is_empty());
    // One pin where the other side has several is not a whole bus.
    if a.len() != b.len() {
        return false;
    }
    let all: Option<Vec<usize>> = a.iter().map(find).collect();
    let others: Option<Vec<usize>> = b.iter().map(find).collect();
    let (Some(all), Some(others)) = (all, others) else {
        return false;
    };
    let pins: BTreeSet<&String> = a.iter().collect();
    let apart = all.iter().collect::<BTreeSet<_>>().len() == pins.len();
    all == others && (apart || one_net)
}

/// Draws every two things that can meet and asks altium_monkey whether they are joined.
/// `ETCHY_WRITE_JOINS=1` writes the table anew.
#[test]
fn every_meeting_is_as_in_the_table() {
    let Some((tool, _)) = setup() else {
        return;
    };
    let cases = cases();
    let projects: Vec<&Project> = cases.iter().flat_map(|c| &c.projects).collect();
    let mut nets = nets_of(&tool, &projects).into_iter();
    let mut text = String::from(
        "# Written by every_meeting_is_as_in_the_table: where | one | other | sheets joined by \
         entries | by ports\n",
    );
    for case in &cases {
        let mut row: Row = [None, None];
        for project in &case.projects {
            // Power ports of one name are one net in every channel.
            let one_net = [case.a, case.b].iter().any(|k| k.text() == "power port");
            let joined = is_joined_in(project, &nets.next().unwrap(), one_net);
            let own = &mut row[usize::from(project.by_ports)];
            *own = Some(own.unwrap_or(true) && joined);
        }
        text += &format!(
            "{} | {} | {} | {} | {}\n",
            case.place.text(),
            case.a.text(),
            case.b.text(),
            cell(row[0]),
            cell(row[1])
        );
    }
    eprintln!("{} drawings of {} meetings", projects.len(), cases.len());
    if env::var_os("ETCHY_WRITE_JOINS").is_some() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/altium_joins.txt");
        fs::write(file, &text).unwrap();
    }
    for (is, was) in text.lines().zip(TABLE.lines()).skip(1) {
        assert_eq!(is, was);
    }
    assert_eq!(table().len(), cases.len());
}

/// What the table has as joined is also loaded, with the same nets.
#[test]
fn joined_buses_and_harnesses_load() {
    let Some((tool, _)) = setup() else {
        return;
    };
    let cases = cases();
    // Everything but the many that touch, which are in these as well.
    let is_many = |place: &str| place.starts_with("on one") || place == "touching";
    let cases = cases.iter().filter(|c| !is_many(c.place.text()));
    let cases: Vec<_> = cases.collect();
    let count = AtomicUsize::new(0);
    let check = |case: &Case| {
        for project in &case.projects {
            let row = table()[&(case.place, case.a.min(case.b), case.a.max(case.b))];
            let is_joined = row[usize::from(project.by_ports)] == Some(true);
            if !is_joined || ![1, 2].contains(&project.mode) {
                continue;
            }
            let folder = tempfile::tempdir().unwrap();
            project.write(folder.path());
            let circuit = load(&tool, &folder.path().join("main.PrjPcb")).circuit;
            let pins = circuit.nets().values().map(|net| {
                let pins = net.pins.iter();
                pins.map(|p| format!("{}.{}", p.part, p.number))
                    .collect::<Vec<_>>()
            });
            let pins: Vec<Vec<String>> = pins.collect();
            assert!(
                is_joined_in(project, &pins, false),
                "{} {} {}: {pins:?}",
                case.place.text(),
                case.a.text(),
                case.b.text()
            );
            count.fetch_add(1, Ordering::Relaxed);
        }
    };
    std::thread::scope(|scope| {
        for own in cases.chunks(cases.len().div_ceil(6)) {
            let check = &check;
            scope.spawn(move || own.iter().for_each(|case| check(case)));
        }
    });
    let count = count.into_inner();
    eprintln!("{count} loaded");
    assert!(count > 20);
}

/// The table is about two things. Whatever etchy accepts with three has to be joined too.
#[test]
fn more_than_two_things_are_joined_or_refused() {
    let Some((tool, _)) = setup() else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let all = [threes(), longer_ways()].concat();
    let first = threes().len();
    let mut accepted = Vec::new();
    for (n, (name, project)) in all.iter().enumerate() {
        let to = folder.path().join(n.to_string());
        project.write(&to);
        match accepts(&to.join("main.PrjPcb")) {
            Ok(()) => accepted.push((name, project)),
            Err(why) if n >= first && !name.starts_with("three of") => panic!("{name}: {why}"),
            Err(_) => {}
        }
    }
    eprintln!("{} of {} are accepted", accepted.len(), all.len());
    let projects: Vec<&Project> = accepted.iter().map(|(_, project)| *project).collect();
    let mut wrong = Vec::new();
    for ((name, project), nets) in accepted.iter().zip(nets_of(&tool, &projects)) {
        // The first side is in the list for each of the others.
        if !is_joined_in(project, &nets, false) {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(accepted.len() > 100);
}

/// What altium_monkey gets wrong is refused, and what is like it and right is not.
#[test]
fn known_losses_are_still_lost() {
    let Some((tool, _)) = setup() else {
        return;
    };
    let forms = forms();
    let projects: Vec<&Project> = forms.iter().map(|form| &form.project).collect();
    let mut wrong = Vec::new();
    for (form, nets) in forms.iter().zip(nets_of(&tool, &projects)) {
        if is_joined_in(&form.project, &nets, false) != (form.meant == form.right) {
            wrong.push(format!("{}: {nets:?}", form.name));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// For each project, its nets as lists of the ids on the way to each part.
const NETS_BY_ID: &str = r"
import json
import sys
from altium_monkey import AltiumDesign
for path in open(sys.argv[1], encoding='utf-8').read().splitlines():
    answer = AltiumDesign.from_prjpcb(path).to_json(
        include_indexes=False, include_compile_metadata=True, include_pnp=False)
    ids = {c['designator']: c['source_unique_id_path'] for c in answer['components']}
    nets = [[ids[e['designator']] for e in n['endpoints'] if e['role'] == 'pin']
            for n in answer['nets']]
    print(json.dumps([n for n in nets if n]))
";

/// Whatever etchy accepts of these has the nets that were meant when it was drawn.
/// `ETCHY_RANDOM_DESIGNS=1000..3000` takes other ones.
#[test]
fn random_designs_are_joined_as_meant_or_refused() {
    let Some((tool, _)) = setup() else {
        return;
    };
    let range = env::var("ETCHY_RANDOM_DESIGNS").unwrap_or("0..240".into());
    let (first, last) = range.split_once("..").unwrap();
    let (first, last): (u64, u64) = (first.parse().unwrap(), last.parse().unwrap());
    let folder = tempfile::tempdir().unwrap();
    let mut accepted = Vec::new();
    for seed in first..last {
        let design = random::design(seed);
        let to = folder.path().join("one");
        design.project.write(&to);
        match accepts(&to.join("main.PrjPcb")) {
            Ok(()) => accepted.push((seed, design)),
            Err(why) => assert!(why.contains("can't be relied on for"), "{seed}: {why}"),
        }
        fs::remove_dir_all(to).unwrap();
    }
    let modes: BTreeSet<u8> = accepted.iter().map(|(_, d)| d.project.mode).collect();
    eprintln!("{} of {} are accepted", accepted.len(), last - first);
    assert_eq!(modes, [0, 1, 2, 3].into());
    assert!(accepted.len() as u64 > (last - first) / 3);
    let projects: Vec<&Project> = accepted.iter().map(|(_, d)| &d.project).collect();
    let mut wrong = Vec::new();
    for ((seed, design), nets) in accepted.iter().zip(nets_with(&tool, &projects, NETS_BY_ID)) {
        let nets: BTreeSet<BTreeSet<String>> = nets
            .into_iter()
            .map(|net| net.into_iter().collect())
            .collect();
        if nets != design.nets {
            wrong.push(seed);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// What etchy's copy of a board gives is what altium_monkey reads in the whole board.
#[test]
fn boards_are_read_whole_from_the_copy() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    let mut boards = Vec::new();
    for project in projects(&folder) {
        for entry in fs::read_dir(project.parent().unwrap()).unwrap() {
            let path = entry.unwrap().path();
            let extension = path.extension().unwrap_or_default();
            if extension.eq_ignore_ascii_case("PcbDoc") {
                boards.push(path);
            }
        }
    }
    assert!(boards.len() >= 5, "{boards:?}");
    let read = altium_board_nets(&boards, &tool, &[], &Cancel::default()).unwrap();
    for (path, board) in boards.iter().zip(read) {
        let board = board.unwrap();
        assert!(board.warnings.is_empty(), "{:?}", board.warnings);
        let mut wanted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for pad in python(&tool, BOARD, &[path]).lines() {
            let [part, number, net] = pad.split('\t').collect::<Vec<_>>()[..] else {
                panic!("{pad}")
            };
            if !number.is_empty() {
                let nets = wanted.entry(format!("{part}.{number}")).or_default();
                nets.insert(net.to_string());
            }
        }
        let name = |net: &Option<BoardNet>| net.as_ref().map_or(String::new(), |n| n.name.clone());
        let pins = board.pins.iter();
        let got: BTreeMap<_, _> = pins
            .map(|(pin, nets)| (pin.to_string(), nets.iter().map(name).collect()))
            .collect();
        eprintln!("{}: {} pins", path.display(), got.len());
        assert_eq!(got, wanted);
    }
}

/// The boards of the examples agree with their schematics, apart from the two nets of
/// Hydroscope. A connection that is broken on the schematic is named.
#[test]
fn a_broken_connection_is_named_by_the_board() {
    let Some((tool, folder)) = setup() else {
        return;
    };
    let mut checked = 0;
    for project in projects(&folder) {
        let s = load(&tool, &project);
        let report = compare_schematics(&s, &s).unwrap();
        let lines = report.board_lines();
        eprintln!(
            "{}: {:#?} {:?}",
            project.display(),
            lines.lines,
            lines.notes
        );
        let wrong: Vec<&String> = lines.lines.iter().skip(1).map(|(_, text)| text).collect();
        checked += usize::from(!lines.lines.is_empty());
        if project.ends_with("Hydroscope.PrjPcb") {
            assert_eq!(wrong.len(), 1, "{wrong:?}");
            assert!(wrong[0].contains("SPIFI_IO0, SPIFI_IO1"), "{wrong:?}");
        } else {
            assert!(wrong.is_empty(), "{wrong:?}");
        }
    }
    assert!(checked >= 6);

    let project = folder.join("m2_emmc/m2_emmc.PrjPcb");
    let change = "for l in d.net_labels:\n    if l.text == 'D3' and l.location.x < 800:\n        l.text = 'D4'";
    let copy = edit(&tool, &project, "m2_emmc.SchDoc", change);
    let s = load(&tool, &copy);
    let lines = compare_schematics(&s, &s).unwrap().board_lines();
    eprintln!("{lines:#?}");
    let text: String = lines.lines.iter().map(|(_, text)| text.as_str()).collect();
    assert!(lines.first && text.contains("joined on the board") && text.contains("D3"));
    fs::remove_dir_all(copy.parent().unwrap()).unwrap();
}

/// Every wire is drawn where etchy has it, most pins have a proven place, and a symbol that
/// is read wrongly on purpose has none in a wrong one.
#[test]
fn changes_can_be_marked_on_the_sheets() {
    use etchy_circuit::{trace, Pin, Place};
    let Some((tool, folder)) = setup() else {
        return;
    };
    let (mut all, mut good, mut tried, mut twins) = (0, 0, 0, 0);
    let mut wrong = Vec::new();
    for project in projects(&folder) {
        let name = project.file_stem().unwrap().to_string_lossy().into_owned();
        let Ok(schematic) = load_altium(&project, &tool, &[], &Cancel::default()) else {
            eprintln!("{name}: not compared");
            continue;
        };
        let circuit = &schematic.circuit;
        let sheets = schematic.sheets().unwrap();
        let start = std::time::Instant::now();
        let drawings = etchy_convert::draw_sheets(&schematic, &sheets, &[], &Cancel::default());
        let took = start.elapsed();
        let mut lines = 0;
        for (sheet, drawing) in sheets.iter().zip(drawings.unwrap()) {
            let svg = drawing
                .svg
                .unwrap_or_else(|e| panic!("{name} {}: {e}", sheet.name));
            let svg = String::from_utf8_lossy(&svg);
            // The drawing is in mil and upside down as a whole.
            let height = (sheet.page.unwrap().1 / 0.0254).round();
            let turned = format!("transform=\"matrix(1 0 0 -1 0 {height})\"");
            assert_eq!(svg.matches(&turned).count(), 1, "{name}");
            let mil = |v: i64| v as f64 / 10_000.0;
            let value = |tag: &str, key: &str| {
                let rest = tag.split_once(&format!(" {key}=\""))?.1;
                Some(rest.split_once('"')?.0.to_string())
            };
            let mut drawn: Vec<[f64; 4]> = Vec::new();
            for tag in svg.split('<').filter(|t| t.starts_with("line ")) {
                let ends = ["x1", "y1", "x2", "y2"].map(|k| value(tag, k)?.parse().ok());
                if let [Some(a), Some(b), Some(c), Some(d)] = ends {
                    drawn.push([a, b, c, d]);
                }
            }
            for tag in svg.split('<').filter(|t| t.starts_with("path d=\"M ")) {
                let points = value(tag, "d").unwrap_or_default();
                let points = points[2..].split(" L ").map(|point| {
                    let (x, y) = point.split_once(',')?;
                    Some((x.parse().ok()?, y.parse().ok()?))
                });
                let points: Option<Vec<(f64, f64)>> = points.collect();
                let points = points.unwrap_or_default();
                drawn.extend(points.windows(2).map(|p| [p[0].0, p[0].1, p[1].0, p[1].1]));
            }
            for ends in sheet.wires.iter().flat_map(|w| w.windows(2)) {
                let [a, b] = [ends[0], ends[1]].map(|p| (mil(p.0), height - mil(p.1)));
                lines += 1;
                // Several pieces in a row are drawn as one line.
                let on = |p: (f64, f64), l: &[f64; 4]| {
                    let near = |v: f64, a: f64, b: f64| v > a.min(b) - 0.1 && v < a.max(b) + 0.1;
                    let cross = (l[2] - l[0]) * (p.1 - l[1]) - (l[3] - l[1]) * (p.0 - l[0]);
                    let length = (l[2] - l[0]).hypot(l[3] - l[1]).max(1.0);
                    near(p.0, l[0], l[2]) && near(p.1, l[1], l[3]) && (cross / length).abs() < 0.1
                };
                assert!(
                    drawn.iter().any(|l| on(a, l) && on(b, l)),
                    "{name} {}: no line from {a:?} to {b:?}",
                    sheet.name
                );
            }
        }
        let traced = trace(&sheets, circuit);
        let mut missing = Vec::new();
        let mut found = 0;
        for net in circuit.nets().values().filter(|net| net.pins.len() > 1) {
            for pin in &net.pins {
                let mut places = traced.iter().flatten().map(|t| t.place(pin, &net.name));
                if places.any(|p| matches!(p, Place::Proven(_))) {
                    found += 1;
                } else {
                    missing.push(format!("{pin} on {}", net.name));
                }
            }
        }
        let bad: Vec<String> = (sheets.iter().zip(&traced))
            .filter_map(|(s, t)| Some(format!("{}: {}", s.name, t.as_ref().err()?)))
            .collect();
        eprintln!(
            "{name}: {found} of {} pins, {} of {} sheets without marks, {lines} lines, drawn in {took:?}",
            found + missing.len(), bad.len(), sheets.len()
        );
        for line in bad.iter().take(5).chain(missing.iter().take(5)) {
            eprintln!("    {line}");
        }
        good += found;
        all += found + missing.len();

        for (at, sheet) in sheets
            .iter()
            .enumerate()
            .filter(|(at, _)| traced[*at].is_ok())
        {
            let step = sheet.symbols.len() / 40 + 1;
            for n in (0..sheet.symbols.len()).step_by(step) {
                let right = &sheet.symbols[n];
                let (x, y) = (right.min.0 + right.max.0, right.min.1 + right.max.1);
                for how in 0..3 {
                    let mut read = sheets.clone();
                    for pin in &mut read[at].symbols[n].pins {
                        let (px, py) = pin.at;
                        pin.at = [(x - px, y - py), (x - px, py), (px, y - py)][how];
                    }
                    if read[at].symbols[n].pins == right.pins {
                        continue;
                    }
                    tried += 1;
                    let Ok(traced) = trace(&read, circuit).swap_remove(at) else {
                        continue;
                    };
                    for pin in &right.pins {
                        let own = Pin::new(&right.part, &pin.number);
                        for net in circuit
                            .nets()
                            .values()
                            .filter(|net| net.pins.contains(&own))
                        {
                            let Place::Proven(spots) = traced.place(&own, &net.name) else {
                                continue;
                            };
                            for spot in spots.iter().filter(|spot| spot.at != pin.at) {
                                let units = sheet.symbols.iter().filter(|s| s.part == right.part);
                                let mut pins = units.flat_map(|s| &s.pins);
                                let twin = pins.any(|other| {
                                    let other_name = Pin::new(&right.part, &other.number);
                                    other.at == spot.at && net.pins.contains(&other_name)
                                });
                                if twin {
                                    twins += 1;
                                } else {
                                    wrong.push(format!(
                                        "{name} {}: {own} on {}",
                                        sheet.name, net.name
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{good} of {all} pins proven, {tried} read wrongly, {twins} on a twin, wrong: {wrong:#?}"
    );
    assert!(good * 100 >= all * 95 && wrong.is_empty());
}
