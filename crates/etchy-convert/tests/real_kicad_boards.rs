//! Boards with a real KiCad 9 or 10, as in `real_kicad.rs`: these run when
//! `ETCHY_TEST_KICAD` is set. `ETCHY_BOARDS` names the folder `corpus/native/kicad`
//! when the tests run on another computer, and `ETCHY_KICAD_DEMOS` KiCad's demos.

mod own_plot;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use etchy_convert::{
    all_stale_fills, compare_designs, find_kicad, load_board, match_drills, run, BoardOptions,
    Cancel, FindOptions, NativeBoard, Tool,
};
use etchy_core::{board_from_bytes, compare_detailed, Board, BoardDiff, LayerStatus};

fn kicad() -> Option<Tool> {
    env::var_os("ETCHY_TEST_KICAD")?;
    let tool = find_kicad(&FindOptions::default()).expect("ETCHY_TEST_KICAD needs a KiCad");
    eprintln!("using KiCad {} from {}", tool.version, tool.path.display());
    Some(tool)
}

fn is_ten(tool: &Tool) -> bool {
    !tool.version.starts_with("9.")
}

fn corpus(name: &str) -> PathBuf {
    let here = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpus/native/kicad");
    env::var_os("ETCHY_BOARDS")
        .map_or(here.into(), PathBuf::from)
        .join(name)
}

fn mad(side: &str) -> PathBuf {
    corpus(&format!("mad_rp2040/{side}/Mad_RP2040.kicad_pcb"))
}

fn fixture(name: &str) -> PathBuf {
    corpus(&format!("fixtures/kicad7/{name}.kicad_pcb"))
}

fn load(path: &Path, tool: &Tool) -> Result<NativeBoard, String> {
    let options = BoardOptions::default();
    load_board(path, tool, &options, &Cancel::default()).map_err(|e| e.to_string())
}

fn compare(old: &NativeBoard, new: &NativeBoard) -> BoardDiff {
    let copy = |b: &NativeBoard| NativeBoard {
        files: b.files.clone(),
        label: b.label.clone(),
        read_with: b.read_with.clone(),
        sources: vec![],
        folders: vec![],
        left_out: vec![],
        stale_fills: vec![],
        warnings: vec![],
        design: b.design.clone(),
    };
    let (mut old, mut new) = (copy(old), copy(new));
    match_drills(&mut old, &mut new);
    let board = |b: NativeBoard| {
        let (board, _, mut warnings) = board_from_bytes(b.files).unwrap();
        // KiCad always plots the mask as its openings.
        warnings.retain(|w| !(w.contains("_Mask.") && w.contains("negative-polarity")));
        assert_eq!(warnings, [""; 0]);
        board
    };
    compare_detailed(&board(old), &board(new)).unwrap()
}

/// The names of the changed layers, in order.
fn changed(diff: &BoardDiff) -> Vec<String> {
    let layers = diff.report.layers.iter();
    layers
        .filter(|l| l.status != LayerStatus::Unchanged)
        .map(|l| l.name())
        .collect()
}

/// A folder with a board file `x.kicad_pcb` in it.
fn folder_with(text: &str) -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.kicad_pcb");
    fs::write(&path, text).unwrap();
    (folder, path)
}

fn load_text(text: &str, tool: &Tool) -> Result<NativeBoard, String> {
    let (_folder, path) = folder_with(text);
    load(&path, tool)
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

fn copy_of(source: &Path) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    for (path, bytes) in contents(source) {
        let copy = folder.path().join(path.strip_prefix(source).unwrap());
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::write(copy, bytes).unwrap();
    }
    folder
}

/// Runs KiCad on a design itself, without any of etchy's checks.
fn raw(tool: &Tool, input: &Path, out: &Path, args: &[&str]) -> bool {
    let mut args: Vec<&OsStr> = ["pcb", "export"]
        .iter()
        .chain(args)
        .map(OsStr::new)
        .collect();
    args.extend([OsStr::new("--output"), out.as_os_str(), input.as_os_str()]);
    let limit = Duration::from_secs(120);
    run(tool, &args, limit, &Cancel::default()).unwrap().ok
}

#[test]
fn mad_rp2040_boards() {
    let Some(tool) = kicad() else { return };
    let before = contents(&corpus("mad_rp2040"));
    let (old, new) = (
        load(&mad("old"), &tool).unwrap(),
        load(&mad("new"), &tool).unwrap(),
    );
    assert_eq!((&old.warnings, &new.warnings), (&vec![], &vec![]));
    // Its rings on the inner layers do touch the filled areas, also in the Gerbers of
    // that release: KiCad drew them later than it filled the zones.
    assert_eq!(old.stale_fills.len(), 3, "{:?}", old.stale_fills);
    assert_eq!(new.stale_fills, [""; 0]);
    let notes = compare_designs(&old.design, &new.design, &Cancel::default());
    assert_eq!(notes.stale_fills, [""; 0]);
    let diff = compare(&old, &new);
    assert_eq!(diff.report.layers.len(), 13);
    assert_eq!(changed(&diff).len(), 10, "{:?}", changed(&diff));
    let counts = |kind: &str, size: f64| {
        let mut layers = diff.report.layers.iter().filter(|l| l.kind == kind);
        let table = layers.next().unwrap().drill_table.as_ref().unwrap();
        let mut rows = table.rows.iter();
        let row = rows.find(|r| (r.diameter_mm - size).abs() < 1e-6).unwrap();
        (row.counts.old_holes, row.counts.new_holes)
    };
    assert_eq!(counts("drill-pth", 0.25), (208, 222));
    assert_eq!(counts("drill-npth", 2.2), (6, 0));
    assert_eq!(counts("drill-npth", 3.2), (0, 6));
    assert!(contents(&corpus("mad_rp2040")) == before);
}

#[test]
fn board_against_itself_is_clean() {
    let Some(tool) = kicad() else { return };
    let (old, new) = (
        load(&mad("old"), &tool).unwrap(),
        load(&mad("old"), &tool).unwrap(),
    );
    assert_eq!(changed(&compare(&old, &new)), [""; 0]);
}

/// The size of each hole and where it is, in mm: once, or twice for a slot.
fn holes(drill: &[u8]) -> Vec<(f64, Vec<f64>)> {
    let text = std::str::from_utf8(drill).unwrap();
    let mut sizes = BTreeMap::new();
    let mut size = 0.0;
    let mut found = Vec::new();
    for line in text.lines() {
        if let Some((tool, size)) = line.split_once('C').filter(|_| line.starts_with('T')) {
            sizes.insert(tool, size.parse::<f64>().unwrap());
        } else if line.starts_with('T') {
            size = sizes[line];
        } else if line.starts_with('X') {
            let numbers = line.replace("G85", "X").replace('Y', "X");
            let numbers = numbers.split('X').skip(1).filter(|n| !n.is_empty());
            found.push((size, numbers.map(|n| n.parse().unwrap()).collect()));
        }
    }
    found
}

/// KiCad writes the place of a hole with three digits, and cuts the rest off.
fn same_holes(ours: &[(f64, Vec<f64>)], theirs: &[(f64, Vec<f64>)]) -> Result<(), String> {
    let mut left = theirs.to_vec();
    for (size, place) in ours {
        let near = |a: &[f64], b: &[f64]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.0011);
        let turned: Vec<f64> = place
            .iter()
            .copied()
            .cycle()
            .skip(2)
            .take(place.len())
            .collect();
        let is_it = |(s, p): &(f64, Vec<f64>)| {
            s == size && p.len() == place.len() && (near(place, p) || near(&turned, p))
        };
        let Some(at) = left.iter().position(is_it) else {
            return Err(format!("no hole of {size} mm at {place:?}"));
        };
        left.remove(at);
    }
    match left.first() {
        Some(more) => Err(format!("a hole too many: {more:?}")),
        None => Ok(()),
    }
}

/// Every drawn item of a board, plotted by the test itself from the file, against what
/// KiCad plotted: pads, tracks, vias and filled areas on each copper layer, and all holes.
#[test]
fn copper_is_where_the_file_says() {
    let Some(tool) = kicad() else { return };
    for side in ["old", "new"] {
        let theirs = load(&mad(side), &tool).unwrap();
        let ours = own_plot::plot(&fs::read(mad(side)).unwrap());
        let mut compared = 0;
        for (name, own) in ours {
            let (_, kicads) = theirs.files.iter().find(|(n, _)| *n == name).unwrap();
            compared += 1;
            if name.ends_with(".drl") {
                same_holes(&holes(&own), &holes(kicads)).unwrap();
                continue;
            }
            let board = |bytes: &[u8]| {
                let files = [(name.clone(), bytes.to_vec())];
                board_from_bytes(files).unwrap().0
            };
            let diff = compare_detailed(&board(&own), &board(kicads)).unwrap();
            let layer = &diff.report.layers[0];
            let off = layer.added_area_mm2 + layer.removed_area_mm2;
            let count = layer.regions.len();
            eprintln!("{side} {name}: {off:.6} mm2 in {count} regions");
            // KiCad draws the round ends of the solder jumpers with corners, up to 5
            // microns inside of the curve. Nothing larger may differ.
            for region in &layer.regions {
                let [left, top, right, bottom] = region.bbox_nm;
                let size = (right - left).min(bottom - top);
                assert!(
                    region.area_mm2 < 0.001 && size < 100_000,
                    "{name}: {region:?}"
                );
            }
            assert!(off < 0.05, "{side} {name}: {off} mm2");
        }
        assert_eq!(compared, 6);
    }
}

fn once(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}");
    text.replacen(from, to, 1)
}

/// The items that start with `start` and have `with` in them, by their lines.
fn items<'a>(text: &'a str, start: &'a str, with: &'a str) -> impl Iterator<Item = &'a str> {
    let indent: String = start.chars().take_while(|c| *c == '\t').collect();
    let starts = text.match_indices(start).filter(move |(at, _)| {
        text[..*at].ends_with('\n') && text[at + start.len()..].starts_with('\n')
    });
    let all = starts.map(move |(at, _)| {
        let end = text[at..].find(&format!("\n{indent})\n")).unwrap();
        &text[at..at + end + indent.len() + 2]
    });
    all.filter(move |item| item.contains(with))
}

fn item<'a>(text: &'a str, start: &'a str, with: &'a str) -> &'a str {
    let found = items(text, start, with).next();
    found.unwrap_or_else(|| panic!("no {start} with {with}"))
}

fn own_board(text: &str) -> Board {
    let files = own_plot::plot(text.as_bytes());
    board_from_bytes(files).unwrap().0
}

/// The copper layers and drill files that differ when the test plots both by itself.
fn changed_by_own_plot(old: &Board, new: &str) -> BTreeSet<String> {
    let diff = compare_detailed(old, &own_board(new)).unwrap();
    changed(&diff).into_iter().collect()
}

/// `x` of `(name x y)` in an item, moved.
fn moved(item: &str, name: &str, by: f64) -> String {
    let at = item.find(&format!("({name} ")).unwrap() + name.len() + 2;
    let end = at + item[at..].find([' ', ')']).unwrap();
    let x: f64 = item[at..end].parse().unwrap();
    format!("{}{:.6}{}", &item[..at], x + by, &item[end..])
}

/// One edit at a time to a real board. Each has to be listed on the layers it is on, and
/// no other layer may change.
#[test]
fn single_edits_are_listed_on_their_layers() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(mad("old")).unwrap();
    let before = load(&mad("old"), &tool).unwrap();
    let own = own_board(&text);
    let mut edits: Vec<(&str, String, Vec<&str>)> = Vec::new();
    for (layer, name) in [
        ("F.Cu", "top-copper"),
        ("In1.Cu", "inner-copper1"),
        ("In2.Cu", "inner-copper2"),
        ("B.Cu", "bottom-copper"),
    ] {
        let layer = format!("(layer \"{layer}\")");
        // Most tracks to the ground are under the filled area of the same net.
        let mut tracks = items(&text, "\t(segment", &layer);
        let track = tracks.find(|track| {
            ["", &moved(track, "start", 0.05)].iter().all(|new| {
                let changed = changed_by_own_plot(&own, &once(&text, track, new));
                changed == [name.to_string()].into()
            })
        });
        let track = track.unwrap();
        let there = moved(track, "start", 0.05);
        edits.push(("a track moved", once(&text, track, &there), vec![name]));
        edits.push(("a track removed", once(&text, track, ""), vec![name]));
        let wider = once(track, "(width 0.", "(width 0.9");
        edits.push(("a track wider", once(&text, track, &wider), vec![name]));
    }
    // A via is on every layer, but its ring can be under a filled area.
    let copper = [
        "top-copper",
        "inner-copper1",
        "inner-copper2",
        "bottom-copper",
    ];
    for via in items(&text, "\t(via", "(drill 0.25)").step_by(50) {
        let without = once(&text, via, "");
        let changed = changed_by_own_plot(&own, &without);
        assert!(changed.contains("drill-pth"));
        let all = copper.iter().chain(&["drill-pth"]);
        let expected = all.filter(|name| changed.contains(**name)).copied();
        edits.push(("a via removed", without, expected.collect()));
        let drill = once(via, "(drill 0.25)", "(drill 0.21)");
        let drill = once(&text, via, &drill);
        edits.push(("a via's hole", drill, vec!["drill-pth"]));
    }

    let pad = item(&text, "\t\t(pad \"1\" smd roundrect", "\"F.Paste\"");
    let size = moved(pad, "size", 0.1);
    edits.push((
        "a pad larger",
        once(&text, pad, &size),
        vec!["top-copper", "top-mask", "top-paste"],
    ));
    let pad = item(&text, "\t\t(pad \"\" np_thru_hole circle", "(drill 2.2)");
    let hole = once(pad, "(drill 2.2)", "(drill 2.1)");
    let hole = once(&hole, "(size 2.2 2.2)", "(size 2.1 2.1)");
    edits.push((
        "a mounting hole",
        once(&text, pad, &hole),
        vec!["drill-npth", "top-mask", "bottom-mask"],
    ));

    let silk = item(&text, "\t(gr_text \"TX\"", "F.SilkS");
    edits.push((
        "text moved",
        once(&text, silk, &moved(silk, "at", 0.2)),
        vec!["top-silk"],
    ));
    edits.push((
        "text changed",
        once(&text, "(gr_text \"HAND\"", "(gr_text \"HAMD\""),
        vec!["bottom-silk"],
    ));
    let outline = item(&text, "\t(gr_line", "\"Edge.Cuts\"");
    edits.push((
        "the outline",
        once(&text, outline, &moved(outline, "start", 0.1)),
        vec!["outline"],
    ));
    let fill = item(&text, "\t\t(filled_polygon", "(layer \"In1.Cu\")");
    let point = moved(fill, "xy", 0.3);
    edits.push((
        "a filled area",
        once(&text, fill, &point),
        vec!["inner-copper1"],
    ));
    // The outline of a zone alone draws nothing until it is filled again.
    let mask = once(
        &text,
        "(pad_to_mask_clearance 0.00127)",
        "(pad_to_mask_clearance 0.05)",
    );
    edits.push(("the mask's size", mask, vec!["top-mask", "bottom-mask"]));
    let paste = once(
        &text,
        "(pad_to_paste_clearance_ratio -0.08)",
        "(pad_to_paste_clearance_ratio -0.1)",
    );
    edits.push(("the paste's size", paste, vec!["top-paste", "bottom-paste"]));
    let fab = item(&text, "\t\t(fp_line", "\"F.Fab\"");
    edits.push((
        "a line on a layer that is left out",
        once(&text, fab, &moved(fab, "start", 1.0)),
        vec![],
    ));

    assert!(edits.len() >= 15, "{}", edits.len());
    let mut wrong = Vec::new();
    for (what, edited, expected) in edits {
        assert_ne!(edited, text, "{what}");
        let new = load_text(&edited, &tool).unwrap_or_else(|e| panic!("{what}: {e}"));
        let got = changed(&compare(&before, &new));
        let got: BTreeSet<&str> = got.iter().map(String::as_str).collect();
        if got != expected.iter().copied().collect() {
            wrong.push(format!("{what}: {got:?}, not {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A track under a filled area of its own net. Without it the board is made the same, so
/// nothing is listed. docs/TRUST.md says so.
#[test]
fn a_track_under_a_fill_makes_no_difference() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(mad("old")).unwrap();
    let own = own_board(&text);
    let tracks = items(&text, "\t(segment", "(layer \"F.Cu\")");
    let hidden = tracks.map(|track| once(&text, track, ""));
    let hidden = hidden
        .take(40)
        .find(|new| changed_by_own_plot(&own, new).is_empty());
    let new = load_text(&hidden.unwrap(), &tool).unwrap();
    assert_eq!(
        changed(&compare(&load(&mad("old"), &tool).unwrap(), &new)),
        [""; 0]
    );
}

/// Changes that the plots can't show, because no one filled the zones again.
#[test]
fn stale_fills_are_said_where_the_plots_are_silent() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(mad("new")).unwrap();
    let before = load(&mad("new"), &tool).unwrap();
    let copper = [
        "top-copper",
        "inner-copper1",
        "inner-copper2",
        "bottom-copper",
    ];
    let added = |item: &str| {
        let end = text.trim_end().len() - 1;
        format!("{}{item}\n)\n", &text[..end])
    };
    // Middle of the ground plane on In2.Cu.
    let track = |net: u32| {
        format!(
            "\t(segment (start 196.5 107) (end 197.5 107) (width 0.2) (layer \"In2.Cu\") (net {net}) \
             (uuid \"00000000-0000-4000-8000-000000000001\"))"
        )
    };
    let gnd: u32 = {
        let line = text
            .lines()
            .find(|l| l.ends_with(" \"GND\")") && l.contains("(net "));
        line.unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };
    let zone = item(&text, "\t(zone", "(uuid \"827ce465-");
    let edits = [
        ("another net", added(&track(gnd + 1)), "a track of"),
        ("its own net", added(&track(gnd)), ""),
        (
            "clearance",
            once(
                &text,
                zone,
                &once(zone, "(clearance 0.1524)", "(clearance 0.16)"),
            ),
            "clearance",
        ),
        (
            "priority",
            once(
                &text,
                zone,
                &once(zone, "\t\t(hatch", "\t\t(priority 7)\n\t\t(hatch"),
            ),
            "priority",
        ),
        (
            "outline",
            once(&text, zone, &moved_in(zone, "(polygon", "xy", -1.0)),
            "outline",
        ),
    ];
    for (what, edited, part) in edits {
        assert_ne!(edited, text, "{what}");
        let new = load_text(&edited, &tool).unwrap();
        let changed = changed(&compare(&before, &new));
        assert!(
            !changed.iter().any(|c| copper.contains(&c.as_str())),
            "{what}: {changed:?}"
        );
        let notes = compare_designs(&before.design, &new.design, &Cancel::default());
        let said = all_stale_fills(&before.stale_fills, &new.stale_fills, &notes.stale_fills);
        let said = said.join("\n");
        assert_eq!(said.is_empty(), part.is_empty(), "{what}: {said}");
        assert!(said.contains(part), "{what}: {said}");
    }
}

/// The same with a board that KiCad 10 has saved. It writes other things than the version
/// that made the board: nets by name, and no ids for teardrops.
#[test]
fn stale_fills_are_found_in_a_board_saved_again() {
    let Some(tool) = kicad().filter(is_ten) else {
        return;
    };
    let (_folder, path) = folder_with(&fs::read_to_string(mad("new")).unwrap());
    let args = ["pcb", "upgrade", "--force"].map(OsStr::new);
    let args = [&args[..], &[path.as_os_str()]].concat();
    let limit = Duration::from_secs(120);
    assert!(run(&tool, &args, limit, &Cancel::default()).unwrap().ok);
    // On Windows KiCad ends lines in another way.
    let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    let before = load(&path, &tool).unwrap();
    assert_eq!(before.stale_fills, [""; 0]);

    let zone = item(&text, "\t(zone", "(uuid \"827ce465-");
    let track = item(&text, "\t(segment", "(end 173.8141 56.7566)");
    let edge = item(&text, "\t(gr_arc", "(layer \"Edge.Cuts\")");
    let edits = [
        (
            once(
                &text,
                zone,
                &once(zone, "(clearance 0.1524)", "(clearance 0.16)"),
            ),
            "its clearance or pad connections changed",
        ),
        (once(&text, track, ""), "still goes around it"),
        (
            once(&text, edge, &moved(edge, "start", 0.5)),
            "the board's edge changed",
        ),
    ];
    for (edited, part) in edits {
        assert_ne!(edited, text);
        let new = load_text(&edited, &tool).unwrap();
        let notes = compare_designs(&before.design, &new.design, &Cancel::default());
        let said = notes.stale_fills.join("\n");
        assert!(said.contains(part), "{part}: {said}");
    }
}

/// `moved` for the first `(name x y)` after `start`.
fn moved_in(item: &str, start: &str, name: &str, by: f64) -> String {
    let at = item.find(start).unwrap();
    format!("{}{}", &item[..at], moved(&item[at..], name, by))
}

/// Vias drilled again from one side, which KiCad 10 writes to two files each.
#[test]
fn back_drilled_vias_are_read() {
    let Some(tool) = kicad().filter(is_ten) else {
        return;
    };
    let text = fs::read_to_string(fixture("via_spans")).unwrap();
    let text = once(&text, "20221018", "20260206");
    let through = "(layers \"F.Cu\" \"B.Cu\")";
    let with = |drills: &str| {
        let text = once(&text, through, &format!("{through} {drills}"));
        load_text(&text, &tool)
    };
    let names = |b: &NativeBoard| -> Vec<String> {
        let names = b.files.iter().map(|(n, _)| n.clone());
        names.filter(|n| n.contains("back-drilled")).collect()
    };
    let bottom =
        |size: &str, to: &str| format!("(backdrill (size {size}) (layers \"B.Cu\" \"{to}\"))");
    let top = "(tertiary_drill (size 0.9) (layers \"F.Cu\" \"In1.Cu\"))";
    let one = with(&bottom("0.8", "In2.Cu")).unwrap();
    assert_eq!(names(&one), ["board-NPTH-back-drilled-back-in2.drl"]);
    assert_eq!(
        names(&with(top).unwrap()),
        ["board-NPTH-back-drilled-front-in1.drl"]
    );
    let both = with(&format!("{} {top}", bottom("0.8", "In2.Cu"))).unwrap();
    assert_eq!(names(&both).len(), 2);
    // Another depth, another size, and none at all each show.
    let none = load_text(&text, &tool).unwrap();
    for other in [
        with(&bottom("0.8", "In1.Cu")).unwrap(),
        with(&bottom("0.9", "In2.Cu")).unwrap(),
        none,
    ] {
        let changed = changed(&compare(&one, &other));
        assert!(changed.iter().all(|l| l == "drill-npth"), "{changed:?}");
        assert!(!changed.is_empty());
    }
    let same = with(&bottom("0.8", "In2.Cu")).unwrap();
    assert_eq!(changed(&compare(&one, &same)), [""; 0]);
}

/// Layers that no one plots can be switched off, and settings that etchy does not use are
/// said where KiCad would plot something else with them.
#[test]
fn switched_off_layers_and_saved_plot_settings() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(mad("new")).unwrap();
    let before = load(&mad("new"), &tool).unwrap();
    let without = once(&text, "\t\t(35 \"F.Fab\" user)\n", "");
    let new = load_text(&without, &tool).unwrap();
    assert_eq!(changed(&compare(&before, &new)), [""; 0]);
    assert!(!new.left_out.contains(&"F.Fab".into()));

    let (_folder, path) = folder_with(&once(
        &text,
        "(subtractmaskfromsilk no)",
        "(subtractmaskfromsilk yes)",
    ));
    let new = load(&path, &tool).unwrap();
    assert!(
        new.warnings[0].contains("subtractmaskfromsilk yes"),
        "{:?}",
        new.warnings
    );
    let notes = compare_designs(&before.design, &new.design, &Cancel::default());
    assert!(notes.warnings[0].contains("subtractmaskfromsilk"));
    let out = tempfile::tempdir().unwrap();
    let args = ["gerbers", "--layers", "B.SilkS", "--board-plot-params"];
    assert!(raw(&tool, &path, out.path(), &args));
    let theirs = contents(out.path());
    let (_, silk) = theirs
        .iter()
        .find(|(name, _)| name.to_string_lossy().contains("B_Silk"))
        .unwrap();
    let (_, ours) = new
        .files
        .iter()
        .find(|(n, _)| n.contains("B_Silk"))
        .unwrap();
    assert_ne!(drawing(silk), drawing(ours));
}

#[test]
fn a_via_with_almost_no_drill_is_named() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(fixture("via_spans")).unwrap();
    let (_folder, path) = folder_with(&once(&text, "(drill 0.6)", "(drill 0.00001)"));
    let e = load(&path, &tool).unwrap_err();
    assert!(
        e.contains("almost no drill") && e.contains("10.000, 10.000 mm"),
        "{e}"
    );
    // This is what KiCad makes of it.
    let out = tempfile::tempdir().unwrap();
    assert!(raw(
        &tool,
        &path,
        out.path(),
        &["drill", "--excellon-separate-th"]
    ));
    let all: Vec<u8> = contents(out.path()).into_values().flatten().collect();
    assert!(String::from_utf8(all).unwrap().contains("C0.000"));
}

/// KiCad's board templates, which are beside its demos.
#[test]
fn every_template_is_read_whole() {
    let Some(tool) = kicad() else { return };
    let folder = env::var_os("ETCHY_KICAD_TEMPLATES");
    let folder = folder.map_or("/usr/share/kicad/template".into(), PathBuf::from);
    if !folder.is_dir() {
        return;
    }
    let (read, wrong) = read_all(&folder, &tool);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(read, 19);
}

#[test]
fn via_spans_keep_their_layers() {
    let Some(tool) = kicad() else { return };
    let text = fs::read_to_string(fixture("via_spans")).unwrap();
    let old = load_text(&text, &tool).unwrap();
    let drills = |b: &NativeBoard| -> Vec<String> {
        let names = b.files.iter().map(|(name, _)| name.clone());
        names.filter(|n| n.ends_with(".drl")).collect()
    };
    assert_eq!(
        drills(&old),
        [
            "board-NPTH.drl",
            "board-PTH.drl",
            "board-PTH-front-in1.drl",
            "board-PTH-in1-in2.drl"
        ]
    );
    // The same holes at the same places, one layer further down.
    let via = r#"(layers "F.Cu" "In1.Cu")"#;
    let new = load_text(&once(&text, via, r#"(layers "F.Cu" "In2.Cu")"#), &tool).unwrap();
    let diff = compare(&old, &new);
    let drills: Vec<(&str, bool)> = diff
        .report
        .layers
        .iter()
        .filter(|l| l.kind.starts_with("drill"))
        .map(|l| {
            assert_eq!(l.label_old, l.label_new);
            let name = l.label_old.as_deref().unwrap();
            (name, l.status != LayerStatus::Unchanged)
        })
        .collect();
    let drills: BTreeMap<&str, bool> = drills.into_iter().collect();
    assert_eq!(
        drills,
        [
            ("board-NPTH.drl", false),
            ("board-PTH.drl", false),
            ("board-PTH-front-in1.drl", true),
            ("board-PTH-front-in2.drl", true),
            ("board-PTH-in1-in2.drl", false),
        ]
        .into()
    );
}

#[test]
fn different_layer_counts() {
    let Some(tool) = kicad() else { return };
    let four = fs::read_to_string(fixture("via_spans")).unwrap();
    // An outline shows that the two are the same board.
    let outline = "(gr_rect (start 0 0) (end 30 20) (stroke (width 0.1) (type solid)) \
        (fill none) (layer \"Edge.Cuts\"))\n  (via (at";
    let four = once(&four, "(via (at", outline);
    let vias: Vec<&str> = four.lines().filter(|l| l.contains("(via blind")).collect();
    let mut two = once(&four, "    (2 \"In1.Cu\" power)\n", "");
    two = once(&two, "    (4 \"In2.Cu\" power)\n", "");
    for via in vias {
        two = once(&two, via, "");
    }
    let (four, two) = (
        load_text(&four, &tool).unwrap(),
        load_text(&two, &tool).unwrap(),
    );
    for (old, new, status) in [
        (&two, &four, LayerStatus::AddedLayer),
        (&four, &two, LayerStatus::RemovedLayer),
    ] {
        let diff = compare(old, new);
        for layer in &diff.report.layers {
            let expected = match layer.kind {
                "inner-copper" => status,
                "top-copper" => LayerStatus::Changed,
                "drill-pth" if layer.label_old.as_deref() != Some("board-PTH.drl") => {
                    LayerStatus::Changed
                }
                _ => LayerStatus::Unchanged,
            };
            assert_eq!(layer.status, expected, "{}", layer.name());
        }
    }
}

#[test]
fn every_fixture_plots() {
    let Some(tool) = kicad() else { return };
    let mut read = 0;
    for entry in fs::read_dir(corpus("fixtures/kicad7")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_string();
        let board = load(&path, &tool);
        if name == "unfilled_zone" {
            // The file says that the zone was filled.
            let board = board.unwrap();
            let said = board.warnings.join("\n");
            assert!(said.contains("no copper there") && said.contains("GND on F.Cu"));
            let text = fs::read_to_string(&path).unwrap();
            let e = load_text(&once(&text, "(fill yes", "(fill"), &tool).unwrap_err();
            assert!(e.contains("not filled: GND on F.Cu"), "{e}");
            // KiCad says nothing of it.
            let folder = tempfile::tempdir().unwrap();
            assert!(raw(
                &tool,
                &path,
                folder.path(),
                &["gerbers", "--layers", "F.Cu"]
            ));
            let plot = contents(folder.path());
            assert!(plot.values().all(|p| !p.windows(3).any(|w| w == b"G36")));
            continue;
        }
        let board = board.unwrap();
        same_as_the_design(&path, &tool, &board).unwrap();
        board_from_bytes(board.files).unwrap();
        read += 1;
    }
    assert_eq!(read, 7);
}

/// What etchy adds to one side only must read as no holes at all.
#[test]
fn an_empty_drill_file_is_like_kicads() {
    let Some(tool) = kicad() else { return };
    let board = load(&fixture("track_arc"), &tool).unwrap();
    let mut other = load(&fixture("via_spans"), &tool).unwrap();
    let mut board = board;
    match_drills(&mut board, &mut other);
    let empty = |name: &str| {
        let (_, bytes) = board.files.iter().find(|(n, _)| n == name).unwrap();
        String::from_utf8(bytes.clone()).unwrap()
    };
    let theirs = empty("board-NPTH.drl");
    let theirs: Vec<&str> = theirs.lines().filter(|l| !l.starts_with(';')).collect();
    let ours = empty("board-PTH-front-in1.drl");
    assert_eq!(theirs, ours.lines().collect::<Vec<_>>());
}

/// A board with text that KiCad fills in, under a name and with a project.
struct Texts {
    folder: tempfile::TempDir,
}

impl Texts {
    fn new(text: &str) -> Self {
        let new = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        new.write("board-v1.kicad_pcb", &Self::board(text));
        new.write(
            "board-v1.kicad_pro",
            r#"{ "meta": { "version": 3 }, "text_variables": { "REV": "A", "DEEP": "x${REV}" } }"#,
        );
        new
    }

    fn board(text: &str) -> String {
        format!(
            r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0")
            (general (thickness 1.6)) (paper "A4") (title_block (rev "T1"))
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user "Legend") (25 "Edge.Cuts" user))
            (setup (pad_to_mask_clearance 0)) (net 0 "")
            (gr_rect (start 0 0) (end 90 20) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts"))
            (footprint "a:b" (layer "F.Cu") (at 5 5) (property "Reference" "U1" (at 0 0) (layer "F.SilkS")
                (effects (font (size 1 1) (thickness 0.1))))
              (property "Value" "V1" (at 0 2) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.1)))))
            (gr_text "{text}" (at 40 10) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.1)))))"#
        )
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.folder.path().join(name), text).unwrap();
    }

    fn try_load(&self, tool: &Tool) -> Result<NativeBoard, String> {
        load(&self.folder.path().join("board-v1.kicad_pcb"), tool)
    }

    fn load(&self, tool: &Tool) -> NativeBoard {
        self.try_load(tool).unwrap()
    }
}

/// Text that KiCad fills in has to show a change of what it stands for, and must not
/// change by itself.
#[test]
fn text_variables_are_compared_as_plotted() {
    let Some(tool) = kicad() else { return };
    let silk = |b: &NativeBoard| {
        let (_, bytes) = b.files.iter().find(|(n, _)| n.contains("Silk")).unwrap();
        drawing(bytes)
    };
    let plain = |text: &str| silk(&Texts::new(text).load(&tool));
    // Each is drawn as what it stands for.
    let mut cases = vec![
        ("${REV}", "A"),
        ("${REVISION}", "T1"),
        ("${FILENAME}", "board-v1.kicad_pcb"),
        ("${PROJECTNAME}", "board-v1"),
        ("${FILEPATH}", "FILEPATH"),
        ("${CURRENT_DATE}", "CURRENT_DATE"),
        ("${NOT_THERE}", "${NOT_THERE}"),
        // The same with KiCad's signs for the brackets.
        ("{dollar}{brace}FILEPATH}", "FILEPATH"),
        ("{dollar}{brace}FILENAME}", "board-v1.kicad_pcb"),
        ("{dollar}{brace}REV}", "A"),
    ];
    if is_ten(&tool) {
        cases.extend([
            ("a{slash}{dollar}{brace}FILEPATH}", "a/FILEPATH"),
            ("${U1:VALUE}", "V1"),
            ("@{1+1}", "2"),
            ("${CURRENT_TIME_HH_MM_SS}", "CURRENT_TIME_HH_MM_SS"),
            ("${VCSHASH}", "VCSHASH"),
        ]);
    }
    for (text, stands_for) in cases {
        let drawn = plain(text);
        assert_eq!(drawn, plain(stands_for), "{text}");
        assert_ne!(drawn, plain("other"), "{text}");
    }
    // Written twice or more, KiCad would draw the signs, or fill in what etchy did not see
    // if etchy wrote them once less.
    let signs = |t: &str| t.replace('{', "{brace}").replace('$', "{dollar}");
    let twice = signs(&signs("${FILEPATH}"));
    for text in [
        twice.clone(),
        signs(&twice),
        ["${FILENAME} ", &twice].concat(),
        ["${FILENAME} ", &signs(&twice)].concat(),
    ] {
        let e = Texts::new(&text).try_load(&tool).unwrap_err();
        assert!(e.contains("signs for brackets"), "{text}: {e}");
    }
    let slash = plain("${FILENAME} {brace}slash} {slash}");
    assert_eq!(slash, plain("board-v1.kicad_pcb {brace}slash} /"));
    assert_ne!(slash, plain("board-v1.kicad_pcb / /"));
    // KiCad 10 finds variables that others are the parts of, so these are drawn as they are
    // written, and what they stand for is compared apart from the plots.
    for (text, a, b) in [
        ("${${A}}", "FILEPATH}", ""),
        ("${FILE${A}}", "PATH}", ""),
        ("${J1${A}${B}}", ":FILE", "PATH"),
        ("${${A}}", "FILEPATH", ""),
        ("${A}{FILEPATH}", "$", ""),
        ("$${A}", "{FILEPATH}", ""),
        ("${A}PATH}", "${FILE", ""),
        ("$${B}{FILEPATH}", "", ""),
    ] {
        let with = |a: &str| {
            let board = Texts::new(text);
            let project = format!(r#"{{ "text_variables": {{ "A": "{a}", "B": "{b}" }} }}"#);
            board.write("board-v1.kicad_pro", &project);
            board.load(&tool)
        };
        let board = with(a);
        assert!(
            board
                .warnings
                .iter()
                .any(|w| w.contains("as it is written")),
            "{text}"
        );
        let none = Cancel::default();
        let same = compare_designs(&board.design, &with(a).design, &none);
        assert_eq!(same.text_changes, [], "{text}");
        assert_eq!(silk(&board), silk(&with(a)), "{text}");
        if text.contains("${A}") {
            let other = with("other${");
            let said = compare_designs(&board.design, &other.design, &none).text_changes;
            assert_eq!(said[0].layer, "F.SilkS", "{text}");
            assert_eq!(changed(&compare(&board, &other)), ["top-silk"], "{text}");
        }
    }
    // Without an end the rest is the name.
    assert_eq!(plain("a ${FILEPATH"), plain("a FILEPATH"));

    if is_ten(&tool) {
        for text in ["@{now()}", "@{random()}", "@{vcsidentifier()}"] {
            let board = Texts::new(text);
            assert_eq!(silk(&board.load(&tool)), silk(&board.load(&tool)));
            assert!(board.load(&tool).warnings[0].contains(text));
        }
    }

    // And a change of the project alone shows.
    let (old, new) = (Texts::new("${REV}"), Texts::new("${REV}"));
    new.write(
        "board-v1.kicad_pro",
        r#"{ "text_variables": { "REV": "B", "DEEP": "x${REV}" } }"#,
    );
    let diff = compare(&old.load(&tool), &new.load(&tool));
    assert_eq!(changed(&diff), ["top-silk"]);
}

/// Each case changes one value on a board with two footprints. If KiCad itself plots
/// something else then, etchy has to list a change, whatever it makes of the text.
#[test]
fn a_text_that_kicad_plots_otherwise_is_never_missed() {
    let Some(tool) = kicad() else { return };
    // Each text has a strip of its own on the board. `true` is for those of U1, the others
    // belong to no footprint. `${BR}` is a bracket, so that etchy does not leave the text to
    // KiCad.
    let id = "00000000-0000-4000-8000-000000000001";
    let by_id = format!("${{{id}:X}}${{BR}}");
    let cases = [
        ("${X}${BR}", true),
        ("${Y}${BR}", true),
        ("${NET_NAME(1)}${BR}", true),
        ("${SHORT_NET_NAME(1)}${BR}", true),
        ("${PIN_NAME(1)}${BR}", true),
        ("${NET_${N}(1)}", true),
        ("${FOOTPRINT_${N}}", true),
        ("${SHEETNAME}${BR}", true),
        ("${NOBODY}${BR}", true),
        ("${TITLE}${BR}", true),
        ("${A}${BR}", true),
        ("${U1:X}${U2:X}${BR}", false),
        ("${U1:Y} ${U2:Y}${BR}", false),
        (&by_id[..], false),
        ("${U1:NET_NAME(1)}${BR}", false),
        ("${U2:PIN_NAME(1)}${BR}", false),
        ("${U1:FOOTPRINT_NAME}${BR}", false),
        ("${TITLE} ${A}${BR}", false),
        ("@{'${A}' + '}'}", false),
        // These KiCad fills in.
        (
            "${X} ${NET_NAME(1)} ${PIN_NAME(1)} ${FOOTPRINT_NAME} ${A} ${TITLE}",
            true,
        ),
        ("${U1:X} ${U2:X} ${U1:NET_NAME(1)} ${A} ${TITLE}", false),
    ];
    let font = "(effects (font (size 1 1) (thickness 0.1)))";
    let strip = |n: usize| 20 + 5 * n;
    let texts = |of_footprint: bool| -> String {
        let all = cases.iter().enumerate();
        let own = all.filter(|(_, (_, own))| *own == of_footprint);
        let one = |(n, (text, _)): (usize, &(&str, bool))| match of_footprint {
            true => format!(
                "(fp_text user \"{text}\" (at 50 {}) (layer \"F.SilkS\") {font}) ",
                strip(n) - 10
            ),
            false => format!(
                "(gr_text \"{text}\" (at 60 {}) (layer \"F.SilkS\") {font}) ",
                strip(n)
            ),
        };
        own.map(one).collect()
    };
    let board = |values: [&str; 8]| -> tempfile::TempDir {
        let [x1, x2, net, pin, sheet, name, a, title] = values;
        let part = |n: u32, x: &str, more: &str| {
            format!(
                r#"(footprint "lib:{name}" (layer "F.Cu") (uuid "00000000-0000-4000-8000-00000000000{n}") (at {n}0 10)
                (property "Reference" "U{n}" (at 0 0) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.1))))
                (property "Value" "V{n}" (at 0 2) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.1))))
                (property "X" "{x}" (at 0 3) (layer "F.Fab") (hide yes) (effects (font (size 1 1) (thickness 0.1))))
                (property "Y" "${{X}}" (at 0 4) (layer "F.Fab") (hide yes) (effects (font (size 1 1) (thickness 0.1))))
                (sheetname "{sheet}") {more}
                (pad "1" smd rect (at 0 -3) (size 1 1) (layers "F.Cu") (net 1 "{net}") (pinfunction "{pin}")
                (uuid "00000000-0000-4000-8000-0000000000b{n}")))"#
            )
        };
        let (one, two) = (part(1, x1, &texts(true)), part(2, x2, ""));
        let on_board = texts(false);
        let all = format!(
            r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0")
            (general (thickness 1.6)) (paper "A4") (title_block (title "{title}"))
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user))
            (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "{net}")
            (gr_rect (start 0 0) (end 140 140) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts"))
            {one} {two} {on_board})"#
        );
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("b.kicad_pcb"), all).unwrap();
        let project =
            format!(r#"{{ "text_variables": {{ "A": "{a}", "N": "NAME", "BR": "}}" }} }}"#);
        fs::write(folder.path().join("b.kicad_pro"), project).unwrap();
        folder
    };
    let first = ["p", "q", "NET1", "PIN1", "/s1", "name1", "one", "t1"];
    let changes = [
        ["r", "q", "NET1", "PIN1", "/s1", "name1", "one", "t1"],
        // The two values change places.
        ["q", "p", "NET1", "PIN1", "/s1", "name1", "one", "t1"],
        ["p", "q", "NET2", "PIN1", "/s1", "name1", "one", "t1"],
        ["p", "q", "NET1", "PIN2", "/s1", "name1", "one", "t1"],
        ["p", "q", "NET1", "PIN1", "/s2", "name1", "one", "t1"],
        ["p", "q", "NET1", "PIN1", "/s1", "name2", "one", "t1"],
        ["p", "q", "NET1", "PIN1", "/s1", "name1", "two", "t1"],
        ["p", "q", "NET1", "PIN1", "/s1", "name1", "one", "t2"],
        ["${A}", "q", "NET1", "PIN1", "/s1", "name1", "one", "t1"],
        ["p$", "q", "NET1", "PIN1", "/s1", "name1", "one", "t1"],
    ];
    // What KiCad makes of the board itself.
    let theirs = |folder: &Path| {
        let out = tempfile::tempdir().unwrap();
        let args = ["gerbers", "--layers", "F.SilkS"];
        assert!(raw(&tool, &folder.join("b.kicad_pcb"), out.path(), &args));
        let files = contents(out.path());
        let silk = files
            .iter()
            .find(|(n, _)| n.to_string_lossy().contains("Silk"));
        drawing(silk.unwrap().1)
    };
    // The points of a plot that are in the strip of a text.
    let in_strip = |plot: &[String], n: usize| -> Vec<String> {
        let middle = strip(n) as f64 * -1e6;
        let is_in = |line: &&String| {
            let y = line.strip_prefix('X').and_then(|l| l.split_once('Y'));
            let y = y.map(|(_, y)| y.split('D').next().unwrap().parse::<f64>().unwrap());
            y.is_some_and(|y| (y - middle).abs() < 2.5e6)
        };
        plot.iter().filter(is_in).cloned().collect()
    };
    let read = |values: [&str; 8]| {
        let folder = board(values);
        let ours = load(&folder.path().join("b.kicad_pcb"), &tool).unwrap();
        let (_, silk) = ours.files.iter().find(|(n, _)| n.contains("Silk")).unwrap();
        let silk = drawing(silk);
        (ours, silk, theirs(folder.path()))
    };
    let (before, our_before, their_before) = read(first);
    let (mut seen, mut more) = (0, Vec::new());
    for change in changes {
        let (now, ours, theirs) = read(change);
        for (n, (text, _)) in cases.iter().enumerate() {
            assert!(!in_strip(&ours, n).is_empty(), "{text}");
            let differs = in_strip(&their_before, n) != in_strip(&theirs, n);
            let listed = in_strip(&our_before, n) != in_strip(&ours, n);
            assert!(listed || !differs, "{text}: {change:?}");
            seen += usize::from(differs);
            if listed && !differs {
                more.push(*text);
            }
        }
        // And those are differences for the comparison too.
        let layers = changed(&compare(&before, &now));
        assert!(
            layers.iter().any(|l| l == "top-silk"),
            "{change:?}: {layers:?}"
        );
    }
    eprintln!(
        "KiCad plots {seen} changes; {} listed that it does not: {more:?}",
        more.len()
    );
    // KiCad 9 fills in fewer of them.
    assert!(seen > 20, "{seen}");
}

/// From KiCad 10 design rules can set the size of openings in the mask.
#[test]
fn design_rules_are_read() {
    let Some(tool) = kicad().filter(is_ten) else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.kicad_pcb");
    fs::copy(mad("old"), &path).unwrap();
    let old = load(&path, &tool).unwrap();
    let rule = "(version 1)\n(rule m (constraint solder_mask_expansion (opt 0.2mm)))\n";
    fs::write(path.with_extension("kicad_dru"), rule).unwrap();
    let new = load(&path, &tool).unwrap();
    assert_eq!(new.sources.len(), 2);
    let changed = changed(&compare(&old, &new));
    assert_eq!(changed, ["top-mask", "bottom-mask"]);
}

/// A board made to lead KiCad to other files. KiCad has to plot what it would without all
/// that, and nothing may appear outside. What it opens was looked at with strace.
#[test]
fn a_board_can_not_lead_kicad_elsewhere() {
    let Some(tool) = kicad() else { return };
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    fs::create_dir_all(at("design")).unwrap();
    fs::create_dir_all(at("evil")).unwrap();
    let evil = at("evil").display().to_string().replace('\\', "/");
    let text = fs::read_to_string(mad("old")).unwrap();
    let clean = load(&mad("old"), &tool).unwrap();
    let mut hostile = once(
        &text,
        "(outputdirectory \"",
        &format!("(outputdirectory \"{evil}/"),
    );
    hostile = once(
        &hostile,
        "(0 \"F.Cu\" signal)",
        &format!("(0 \"F.Cu\" signal \"{evil}/layer\")"),
    );
    hostile = once(
        &hostile,
        "(9 \"F.Adhes\" user \"F.Adhesive\")",
        "(9 \"F.Adhes\" user \"../../x\")",
    );
    let more = format!(
        "\t(image (at 150 50) (layer \"F.SilkS\") (scale 1) (data \"{evil}/x.png\"))\n\
         \t(embedded_files (file (name \"x.kicad_wks\") (type worksheet) (data |AAAA|) \
         (checksum \"/../../{evil}/hash\")))\n)\n"
    );
    let end = hostile.trim_end().len() - 1;
    hostile.replace_range(end.., &more);
    hostile = hostile.replace("(model \"", &format!("(model \"{evil}/"));
    fs::write(at("design/x.kicad_pcb"), hostile).unwrap();
    let project = serde_json::json!({
        "pcbnew": { "page_layout_descr_file": format!("{evil}/x.kicad_wks"),
            "last_paths": { "plot": evil.clone() } },
        "schematic": { "page_layout_descr_file": format!("{evil}/x.kicad_wks") },
        "cvpcb": { "equivalence_files": [format!("{evil}/x.equ")] },
        "text_variables": { "KIPRJMOD": evil.clone(), "KICAD9_3DMODEL_DIR": evil.clone() },
    });
    fs::write(at("design/x.kicad_pro"), project.to_string()).unwrap();
    let table = format!("(fp_lib_table (lib (name x)(type KiCad)(uri {evil}/x.pretty)))");
    fs::write(at("design/fp-lib-table"), table).unwrap();
    let before = contents(folder.path());
    let got = load(&at("design/x.kicad_pcb"), &tool).unwrap();
    assert!(contents(folder.path()) == before);
    for ((name, a), (_, b)) in got.files.iter().zip(&clean.files) {
        assert_eq!(drawing(a), drawing(b), "{name}");
    }
    assert!(got
        .warnings
        .iter()
        .any(|w| w.contains("picture on F.SilkS")));

    // A font whose data ends early and goes on with a file of another kind.
    let hash = "0123456789ABCDEF0123456789ABCDEF";
    let data = format!("KLUv/SAYAAAA|) (checksum \\\"{hash}\\\")) (file (name \\\"{evil}/x");
    let font = format!(
        "\t(embedded_files (file (name \"x.ttf\") (type font) (data \"{data}\") \
         (checksum \"{hash}\")))\n)\n"
    );
    let end = text.trim_end().len() - 1;
    let e = load_text(&format!("{}{font}", &text[..end]), &tool).unwrap_err();
    assert!(e.contains("x.ttf"), "{e}");
}

/// Compares every board in a folder with itself, as the command line does, and its plots
/// with those of the design. Returns how many could be read, and what was wrong.
fn read_all(folder: &Path, tool: &Tool) -> (usize, Vec<String>) {
    let mut read = 0;
    let mut wrong = Vec::new();
    for path in contents(folder).into_keys() {
        if path.extension() != Some(OsStr::new("kicad_pcb")) {
            continue;
        }
        let start = std::time::Instant::now();
        let shown = path.display();
        let board = match load(&path, tool) {
            Ok(board) => board,
            // The older KiCad can't read all of them.
            Err(e) if e.contains("needs KiCad 10") => {
                eprintln!("{e}");
                continue;
            }
            // The one of KiCad 9 goes on after its last bracket.
            Err(e) if e.contains("Feather") && e.contains("trailing data") => continue,
            // Its vias have a drill of 0.00001 mm.
            Err(e) if e.contains("RoyalBlue54L-Feather") => {
                assert!(e.contains("183 vias or pads with almost no drill"), "{e}");
                continue;
            }
            // One of the templates has a zone that no one ever filled.
            Err(e) if e.contains("stm32f100-discovery-shield") => {
                assert!(e.contains("not filled: GND on B.Cu"), "{e}");
                let options = BoardOptions {
                    allow_unfilled_zones: true,
                };
                load_board(&path, tool, &options, &Cancel::default()).unwrap()
            }
            Err(e) => {
                wrong.push(e);
                continue;
            }
        };
        read += 1;
        eprintln!(
            "{shown}: {} files, {:?}, left out {:?}\n{:#?}{:#?}",
            board.files.len(),
            start.elapsed(),
            board.left_out,
            board.stale_fills,
            board.warnings
        );
        if let Err(e) = same_as_the_design(&path, tool, &board) {
            wrong.push(format!("{shown}: {e}"));
        }
        if changed(&compare(&board, &board)) != [""; 0] {
            wrong.push(format!("{shown} differs from itself"));
        }
    }
    (read, wrong)
}

#[test]
fn every_demo_board_is_read_whole() {
    let Some(tool) = kicad() else { return };
    let Some(demos) = env::var_os("ETCHY_KICAD_DEMOS") else {
        return;
    };
    let (_, wrong) = read_all(Path::new(&demos), &tool);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Without the lines that have the date or a name made from that of the file.
fn drawing(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let lines = text.lines().map(str::trim);
    let made = |l: &str| l.contains(" date 20") || l.contains("CreationDate");
    let lines = lines.filter(|l| !made(l) && !l.starts_with("%TF.ProjectId"));
    lines.map(String::from).collect()
}

/// Has KiCad plot the design itself, with all that is in it and beside it, and compares
/// that with what it made of etchy's copy.
fn same_as_the_design(path: &Path, tool: &Tool, board: &NativeBoard) -> Result<(), String> {
    let folder = copy_of(path.parent().unwrap());
    let input = folder.path().join(path.file_name().unwrap());
    let out = folder.path().join("etchy-out");
    let layers = "F.SilkS,F.Paste,F.Mask,*.Cu,B.Mask,B.Paste,B.SilkS,Edge.Cuts";
    for args in [
        &["gerbers", "--layers", layers][..],
        &["drill", "--excellon-separate-th"][..],
    ] {
        let mut args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        args.splice(0..0, ["pcb", "export"].map(OsStr::new));
        args.extend([OsStr::new("--output"), out.as_os_str(), input.as_os_str()]);
        let limit = Duration::from_secs(120);
        assert!(run(tool, &args, limit, &Cancel::default()).unwrap().ok);
    }
    let theirs: BTreeSet<Vec<String>> = contents(&out)
        .into_iter()
        .filter(|(name, _)| name.extension() != Some(OsStr::new("gbrjob")))
        .map(|(_, bytes)| drawing(&bytes))
        .collect();
    let mut count = 0;
    for (name, bytes) in &board.files {
        count += 1;
        if !theirs.contains(&drawing(bytes)) {
            return Err(format!(
                "{name} is not what KiCad makes of the design itself"
            ));
        }
    }
    let written = contents(&out).len() - 1;
    if written != count {
        return Err(format!(
            "{count} files, and KiCad makes {written} of the design"
        ));
    }
    Ok(())
}
