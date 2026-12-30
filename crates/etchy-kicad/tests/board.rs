//! Two boards that are drawn and compared, against the same comparison of KiCad's Gerbers.

use std::path::Path;

use etchy_core::{board_from_bytes, compare, Board, LayerStatus};
use etchy_kicad::{as_board, draw, match_layers, parse, Drawn};

fn root(path: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn drawn(side: &str) -> Drawn {
    let path = format!("corpus/native/kicad/mad_rp2040/{side}/Mad_RP2040.kicad_pcb");
    draw(&parse(&std::fs::read(root(&path)).unwrap()).unwrap()).unwrap()
}

fn released(side: &str) -> Board {
    let folder = std::fs::read_dir(root(&format!("crates/etchy-gui/assets/demo/{side}"))).unwrap();
    let files = folder.map(|f| f.unwrap().path());
    let files = files.filter(|p| !p.extension().is_some_and(|e| e == "md"));
    let files = files.map(|p| {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        (name, std::fs::read(&p).unwrap())
    });
    board_from_bytes(files.collect::<Vec<_>>()).unwrap().0
}

/// The change between two revisions is the same from the board files as from the release.
#[test]
fn the_changes_of_a_real_board_are_those_of_its_gerbers() {
    let (mut old, mut new) = (as_board(&drawn("old")), as_board(&drawn("new")));
    match_layers(&mut old, &mut new);
    let own = compare(&old, &new).unwrap();
    let theirs = compare(&released("old"), &released("new")).unwrap();
    let mut seen = 0;
    for layer in &theirs.layers {
        // The release has its silk cut at the mask, which is a setting of the export.
        if layer.kind.contains("silk") {
            continue;
        }
        let kind = if layer.kind == "drill" {
            "drill-pth"
        } else {
            layer.kind
        };
        let same =
            |l: &&etchy_core::LayerReport| l.kind == kind && l.inner_index == layer.inner_index;
        let mine = own
            .layers
            .iter()
            .find(same)
            .unwrap_or_else(|| panic!("no {kind}"));
        assert_eq!(mine.status, layer.status, "{kind}");
        for (a, b) in [
            (mine.added_area_mm2, layer.added_area_mm2),
            (mine.removed_area_mm2, layer.removed_area_mm2),
        ] {
            assert!(
                (a - b).abs() < 0.2 + b * 0.02,
                "{kind} {:?}: {a} and {b}",
                layer.inner_index
            );
        }
        seen += 1;
    }
    assert_eq!(seen, 11);
    let status = |kind: &str| own.layers.iter().find(|l| l.kind == kind).unwrap().status;
    assert_eq!(status("placement"), LayerStatus::Changed);
}

#[test]
fn a_board_has_no_difference_from_itself() {
    let (mut a, mut b) = (as_board(&drawn("new")), as_board(&drawn("new")));
    match_layers(&mut a, &mut b);
    let same = compare(&a, &b).unwrap();
    assert!(same
        .layers
        .iter()
        .all(|l| l.status == LayerStatus::Unchanged));
    assert!(same.layers.len() > 14);
}

fn on(body: &str) -> Drawn {
    let layers = r#"(layers (0 "F.Cu" signal) (1 "In1.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))"#;
    let head = "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))";
    draw(&parse(format!("{head} {layers} (setup) {body})").as_bytes()).unwrap()).unwrap()
}

fn side(from: &str, to: &str) -> String {
    format!("(gr_line (start {from}) (end {to}) (width 0.1) (layer \"Edge.Cuts\"))")
}

#[test]
fn an_outline_that_does_not_close_is_found() {
    assert!(drawn("old").open_ends.is_empty() && drawn("new").open_ends.is_empty());
    let sides = [
        ("0 0", "9 0"),
        ("9 0", "9 9"),
        ("9 9", "0 9"),
        ("0 9", "0 0"),
    ];
    let all =
        |sides: &[(&str, &str)]| -> String { sides.iter().map(|(a, b)| side(a, b)).collect() };
    assert!(on(&all(&sides)).open_ends.is_empty());
    assert_eq!(on(&all(&sides[..3])).open_ends.len(), 2);
    // 5 um apart still meet, and 50 um do not.
    let near = [sides[0], sides[1], sides[2], ("0 9", "0.005 0")];
    assert!(on(&all(&near)).open_ends.is_empty());
    let gap = [sides[0], sides[1], sides[2], ("0 9", "0.05 0")];
    assert_eq!(on(&all(&gap)).open_ends.len(), 2);
    // A line that goes off from a corner, where it is not clear which way the edge goes.
    let more = all(&[sides[0], sides[1], sides[2], sides[3], ("9 9", "12 12")]);
    assert_eq!(on(&more).open_ends.len(), 4);
    // Shapes that are closed by themselves.
    let round = "(gr_circle (center 4 4) (end 5 4) (width 0.1) (layer \"Edge.Cuts\"))";
    assert!(on(&(all(&sides) + round)).open_ends.is_empty());
}

/// The drill files are in inches, so their sizes are rounded to 2.54 um.
#[test]
fn the_holes_are_counted_by_size_as_in_the_drill_files() {
    for side in ["old", "new"] {
        let own = drawn(side);
        for (is_plated, file) in [(true, "Mad_RP2040.drl"), (false, "Mad_RP2040-NPTH.drl")] {
            let path = root(&format!("crates/etchy-gui/assets/demo/{side}/{file}"));
            let theirs = etchy_core::resolve_excellon_with_tools(&std::fs::read(path).unwrap());
            let theirs = theirs.unwrap().1.by_diameter_um;
            let mine = &own
                .holes
                .iter()
                .find(|h| h.is_plated == is_plated)
                .unwrap()
                .sizes;
            let mine = &mine.by_diameter_um;
            assert_eq!(
                mine.len(),
                theirs.len(),
                "{side} {file}: {mine:?} {theirs:?}"
            );
            for ((a, n), (b, m)) in mine.iter().zip(&theirs) {
                assert!(
                    (a - b).abs() <= 2 && n == m,
                    "{side} {file}: {a} {n:?}, {b} {m:?}"
                );
            }
        }
    }
}

/// Holes to the first inner layer are not taken for holes that go through.
#[test]
fn holes_of_another_depth_are_layers_of_their_own() {
    let via = |sort: &str, to: &str| {
        format!("(via {sort} (at 5 5) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"{to}\"))")
    };
    let (mut old, mut new) = (
        as_board(&on(&via("", "B.Cu"))),
        as_board(&on(&via("blind", "In1.Cu"))),
    );
    match_layers(&mut old, &mut new);
    let report = compare(&old, &new).unwrap();
    let drills: Vec<_> = report
        .layers
        .iter()
        .filter(|l| l.kind.starts_with("drill"))
        .collect();
    assert_eq!(drills.len(), 2);
    let regions: Vec<_> = drills
        .iter()
        .map(|l| (l.added_regions, l.removed_regions))
        .collect();
    assert!(
        regions.contains(&(1, 0)) && regions.contains(&(0, 1)),
        "{regions:?}"
    );
}

/// Boards in KiCad's own demos are saved by such versions.
#[test]
fn a_board_of_a_development_version_is_read_as_the_release_after_it() {
    let text = |body: &str| {
        format!(
            "(kicad_pcb (version 20241229) (generator \"pcbnew\") (general (thickness 1.6)) \
             (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (1 \"F.Mask\" user) (25 \"Edge.Cuts\" user)) \
             (setup {body}) (net 0 \"\") \
             (via (at 5 5) (size 1) (drill 0.4) (layers \"F.Cu\" \"B.Cu\") (net 0)))"
        )
    };
    let load = |text: String| etchy_kicad::load(text.as_bytes(), true);
    let layers = |board: &etchy_kicad::LoadedBoard| -> Vec<(String, f64)> {
        let layers = board.board.layers.iter();
        layers
            .map(|l| (l.label.clone(), l.geometry.area_mm2()))
            .collect()
    };
    let plain = text("(pad_to_mask_clearance 0)");
    let released = load(plain.clone()).unwrap();
    for (date, saved_by) in [("20241030", 9), ("20250513", 10), ("20250907", 10)] {
        let own = load(plain.replace("20241229", date)).unwrap();
        assert_eq!(own.saved_by, saved_by, "{date}");
        assert_eq!(layers(&own), layers(&released), "{date}");
        let said = |b: &etchy_kicad::LoadedBoard| b.warnings.join(" ").contains("development");
        assert!(said(&own) && !said(&released), "{date}");
    }
    // Such a board can still have the setting that KiCad 9 takes over into the board.
    let open = text("(pad_to_mask_clearance 0) (pcbplotparams (viasonmask yes))");
    let mask = |board: &etchy_kicad::LoadedBoard| {
        let mask = layers(board).into_iter().find(|(name, _)| name == "F.Mask");
        mask.map_or(0.0, |(_, area)| area)
    };
    assert_eq!(mask(&load(open.clone()).unwrap()), 0.0);
    assert!(mask(&load(open.replace("20241229", "20240609")).unwrap()) > 0.7);
    // Nobody knows what comes after KiCad 10, and before KiCad 9 there is no example to go by.
    for date in ["20260207", "20230620", "20240107", "2025051", "202505130"] {
        assert!(load(plain.replace("20241229", date)).is_err(), "{date}");
    }
}

/// Leaving out the work for layers like F.Fab changes nothing in a comparison.
#[test]
fn layers_that_are_not_compared_are_only_named() {
    let folder = format!("{}/../../corpus/native/kicad", env!("CARGO_MANIFEST_DIR"));
    let boards = [
        "mad_rp2040/old/Mad_RP2040.kicad_pcb",
        "mad_rp2040/new/Mad_RP2040.kicad_pcb",
        "fixtures/kicad7/texts.kicad_pcb",
        "fixtures/kicad10/pads.kicad_pcb",
    ];
    let mut named = 0;
    for path in boards {
        let parsed = etchy_kicad::parse(&std::fs::read(format!("{folder}/{path}")).unwrap());
        let parsed = parsed.unwrap();
        let of = |drawn: etchy_kicad::Drawn| {
            let mut board = as_board(&drawn);
            let left_out = etchy_kicad::without_drawings(&mut board);
            let layers = board.layers.into_iter().map(|l| (l.label, l.geometry));
            (
                layers.collect::<Vec<_>>(),
                left_out,
                format!("{:?}", drawn.not_drawn),
            )
        };
        let (whole, fast) = (
            of(etchy_kicad::draw(&parsed).unwrap()),
            of(etchy_kicad::draw_compared(&parsed).unwrap()),
        );
        assert!(whole == fast, "{path}");
        named += fast.1.len();
    }
    assert!(named > 8, "{named}");
}

/// Nobody needs a warning about a layer that is not compared, but it is named.
#[test]
fn what_is_not_drawn_matters_only_on_layers_that_are_compared() {
    let load = |layer: &str| {
        let text = format!(
            "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6)) \
             (layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal) (37 \"F.SilkS\" user) \
             (44 \"Edge.Cuts\" user) (49 \"F.Fab\" user)) (setup) \
             (dimension (type aligned) (layer \"{layer}\") (tstamp 0)))"
        );
        etchy_kicad::load(text.as_bytes(), false).unwrap()
    };
    let (fab, silk) = (load("F.Fab"), load("F.SilkS"));
    assert_eq!((fab.warnings, fab.left_out), (vec![], vec!["F.Fab".into()]));
    assert!(
        silk.warnings[0].contains("dimension on F.SilkS"),
        "{:?}",
        silk.warnings
    );
    assert!(silk.left_out.is_empty());
}

/// KiCad 9 and 10 read a margin of 0 as none at all in files up to 20240201.
#[test]
fn a_margin_of_zero_goes_by_the_date_of_the_file() {
    let mask = |date: &str| {
        let text = format!(
            "(kicad_pcb (version {date}) (generator \"pcbnew\") (general (thickness 1.6)) \
             (layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal) (39 \"F.Mask\" user) (44 \"Edge.Cuts\" user)) \
             (setup (pad_to_mask_clearance 0.2)) (net 0 \"\") \
             (footprint \"a\" (at 0 0) (layer \"F.Cu\") (pad \"1\" smd rect (at 5 5) (size 1 1) \
             (layers \"F.Cu\" \"F.Mask\") (solder_mask_margin 0))))"
        );
        let board = etchy_kicad::load(text.as_bytes(), true).unwrap().board;
        let mask = board.layers.iter().find(|l| l.label == "F.Mask").unwrap();
        mask.geometry.area_mm2()
    };
    for (date, is_none) in [
        ("20240108", true),
        ("20240201", true),
        ("20240202", false),
        ("20241229", false),
    ] {
        assert_eq!(mask(date) > 1.5, is_none, "{date}: {}", mask(date));
    }
}
