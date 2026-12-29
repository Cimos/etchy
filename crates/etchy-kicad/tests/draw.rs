//! Compares what etchy draws with the Gerbers that KiCad made of the same board.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use etchy_core::{
    diff_layer, is_no_wider_than, polygonize_gerber, resolve_excellon, PolygonSet, Shape,
};
use etchy_kicad::{draw, parse, Drawn, Error, LimitKind};

fn corpus(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/native/kicad")
        .join(path)
}

fn drawn(path: &str) -> Drawn {
    draw(&parse(&std::fs::read(corpus(path)).unwrap()).unwrap()).unwrap()
}

/// What KiCad has and etchy does not, or the other way round, if it is wider than `width` nm.
fn differences(own: &PolygonSet, theirs: &PolygonSet, width: i64) -> Vec<Shape> {
    let diff = diff_layer(theirs, own);
    let all = diff.added.shapes.into_iter().chain(diff.removed.shapes);
    all.filter(|s| !is_no_wider_than(s, width)).collect()
}

/// Every layer that KiCad plotted is the same here. Gives the area of each in mm2.
fn check(board: &str, oracle: &str, width: i64) -> BTreeMap<String, f64> {
    let drawn = drawn(board);
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for file in std::fs::read_dir(corpus(oracle).join("gerbers")).unwrap() {
        let path = file.unwrap().path();
        let stem = path.file_stem().unwrap().to_str().unwrap();
        if !stem.ends_with("-job") {
            files.insert(stem.rsplit_once('-').unwrap().1.replace('_', "."), path);
        }
    }
    let mut areas = BTreeMap::new();
    for own in &drawn.layers {
        let name = &own.layer.internal_name;
        let label = own.layer.user_name.as_ref().unwrap_or(name);
        let Some(file) = files.remove(label).or_else(|| files.remove(name)) else {
            continue;
        };
        let theirs = polygonize_gerber(&std::fs::read(file).unwrap()).unwrap();
        let wrong = differences(&own.geometry, &theirs, width);
        let first = wrong.first().and_then(|s| s.first()?.first());
        assert!(
            wrong.is_empty(),
            "{board} {name}: {} differences, first at {first:?}",
            wrong.len()
        );
        areas.insert(name.clone(), own.geometry.area_mm2());
    }
    assert!(files.is_empty(), "not checked: {files:?}");
    areas
}

#[test]
fn every_shape_is_as_kicad_plots_it() {
    let areas = check("fixtures/kicad7/shapes.kicad_pcb", "oracles/shapes", 2_000);
    // Nothing is compared with nothing, apart from the two layers that are empty.
    let empty: Vec<&str> = areas
        .iter()
        .filter(|a| *a.1 == 0.0)
        .map(|a| a.0.as_str())
        .collect();
    assert_eq!(empty, ["B.Mask", "F.Paste"]);
    assert_eq!(areas.len(), 9);
    assert!(drawn("fixtures/kicad7/shapes.kicad_pcb")
        .not_drawn
        .is_empty());
}

/// KiCad draws a curve as a few straight lines, up to 0.03 mm away from it. etchy stays within
/// 1 um, so the corners of KiCad's lines are on the curve and what is between them is not.
#[test]
fn curves_go_through_the_points_that_kicad_plots() {
    check("fixtures/kicad7/curves.kicad_pcb", "oracles/curves", 30_000);
    for (file, p) in [
        (
            "curves-F_Cu.gtl",
            [(0.0, 4.0), (1.0, 7.0), (3.0, 1.0), (4.0, 5.0)],
        ),
        (
            "curves-B_Cu.gbl",
            [(0.0, 0.0), (8.0, 0.0), (8.0, 6.0), (0.0, 6.0)],
        ),
    ] {
        let text = std::fs::read_to_string(corpus("oracles/curves/gerbers").join(file)).unwrap();
        let points: Vec<(f64, f64)> = text
            .lines()
            .filter_map(|l| {
                let (x, y) = l.strip_prefix('X')?.split_once('Y')?;
                let y: f64 = y.split('D').next()?.parse().ok()?;
                Some((x.parse::<f64>().ok()? / 1e6, -y / 1e6))
            })
            .collect();
        assert!(points.len() > 5, "{file}: {points:?}");
        for (x, y) in points {
            let off = |n: i32| {
                let t = f64::from(n) / 100_000.0;
                let s = 1.0 - t;
                let k = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
                let at = |of: fn(&(f64, f64)) -> f64| -> f64 {
                    k.iter().zip(&p).map(|(k, p)| k * of(p)).sum()
                };
                (at(|p| p.0) - x).hypot(at(|p| p.1) - y)
            };
            let least = (0..=100_000).map(off).fold(f64::MAX, f64::min);
            assert!(least < 0.0002, "{file} {x} {y}: {least} mm off");
        }
    }
}

#[test]
fn tracks_are_as_kicad_plots_them() {
    let areas = check(
        "fixtures/kicad7/track_arc.kicad_pcb",
        "oracles/track_arc",
        2_000,
    );
    assert!(areas["F.Cu"] > 6.0, "{areas:?}");
}

#[test]
fn a_real_board_is_as_kicad_plots_it() {
    let board = "fixtures/kicad9/mad_rp2040_shapes.kicad_pcb";
    let areas = check(board, "oracles/mad_rp2040_shapes", 3_000);
    for layer in ["F.Cu", "B.Cu", "B.SilkS", "Edge.Cuts", "B.Fab", "B.CrtYd"] {
        assert!(areas[layer] > 0.5, "{layer}: {areas:?}");
    }
    assert!(drawn(board).not_drawn.is_empty());
}

/// KiCad writes pads of a custom shape, and round corners next to one that is cut off, as polygons
/// with a corner every few degrees. They are up to this many nm inside the round shape.
const POLYGONS: i64 = 8_000;

/// Every drill file has the holes that are drawn, and there are no others. `files` are the
/// plating, the first and last copper layer, and the file.
fn check_holes(board: &str, files: &[(bool, &str, &str, &str)]) {
    let drawn = drawn(board);
    assert_eq!(drawn.holes.len(), files.len(), "{board}");
    for (is_plated, from, to, file) in files {
        let own = drawn
            .holes
            .iter()
            .find(|h| (h.is_plated, h.from.as_str(), h.to.as_str()) == (*is_plated, *from, *to));
        let own = &own
            .unwrap_or_else(|| panic!("no holes for {file}"))
            .geometry;
        let theirs = resolve_excellon(&std::fs::read(corpus(file)).unwrap()).unwrap();
        assert_eq!(own.shapes.len(), theirs.shapes.len(), "{file}");
        assert!(!own.is_empty(), "{file}");
        // KiCad rounds the places to 1 um.
        let wrong = differences(own, &theirs, 2_000);
        assert!(wrong.is_empty(), "{file}: {} differences", wrong.len());
    }
}

#[test]
fn every_pad_and_via_is_as_kicad_plots_it() {
    let areas = check("fixtures/kicad7/pads.kicad_pcb", "oracles/pads", POLYGONS);
    for layer in ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"] {
        assert!(areas[layer] > 10.0, "{layer}: {areas:?}");
    }
    let file = "oracles/pads/drill/pads-";
    check_holes(
        "fixtures/kicad7/pads.kicad_pcb",
        &[
            (true, "F.Cu", "B.Cu", &format!("{file}PTH.drl")),
            (false, "F.Cu", "B.Cu", &format!("{file}NPTH.drl")),
            (true, "F.Cu", "In1.Cu", &format!("{file}front-in1.drl")),
            (true, "In2.Cu", "B.Cu", &format!("{file}in2-back.drl")),
        ],
    );
}

/// The same board as KiCad 10 saves and plots it.
#[test]
fn a_board_of_kicad_10_is_as_it_plots_it() {
    let board = "fixtures/kicad10/pads.kicad_pcb";
    // Its polygons are a little further inside the round shape than those of KiCad 7.
    let areas = check(board, "oracles/kicad10_pads", 11_000);
    assert!(
        areas.len() == 4 && areas.values().all(|a| *a > 10.0),
        "{areas:?}"
    );
    let file = "oracles/kicad10_pads/drill/pads-";
    check_holes(
        board,
        &[
            (true, "F.Cu", "B.Cu", &format!("{file}PTH.drl")),
            (false, "F.Cu", "B.Cu", &format!("{file}NPTH.drl")),
            (true, "F.Cu", "In1.Cu", &format!("{file}front-in1.drl")),
            (true, "In2.Cu", "B.Cu", &format!("{file}back-in2.drl")),
        ],
    );
    assert!(drawn(board).not_drawn.is_empty());
}

/// Both revisions of a real board with all their zones, against the Gerbers of their releases.
#[test]
fn the_copper_and_holes_of_a_real_board_are_as_released() {
    for side in ["old", "new"] {
        let board = drawn(&format!("mad_rp2040/{side}/Mad_RP2040.kicad_pcb"));
        let demo = |file: &str| {
            corpus(&format!(
                "../../../crates/etchy-gui/assets/demo/{side}/{file}"
            ))
        };
        for (layer, file) in [
            ("F.Cu", "Mad_RP2040.gtl"),
            ("In1.Cu", "Mad_RP2040.gl2"),
            ("In2.Cu", "Mad_RP2040.gl3"),
            ("B.Cu", "Mad_RP2040.gbl"),
            ("F.Paste", "Mad_RP2040.gtp"),
            ("B.Paste", "Mad_RP2040.gbp"),
            ("F.Mask", "Mad_RP2040.gts"),
            ("B.Mask", "Mad_RP2040.gbs"),
        ] {
            let own = board
                .layers
                .iter()
                .find(|l| l.layer.internal_name == layer)
                .unwrap();
            let theirs = polygonize_gerber(&std::fs::read(demo(file)).unwrap()).unwrap();
            assert!(own.geometry.area_mm2() > 1.0, "{side} {layer}");
            let wrong = differences(&own.geometry, &theirs, POLYGONS);
            assert!(
                wrong.is_empty(),
                "{side} {layer}: {} differences",
                wrong.len()
            );
        }
        for (is_plated, file) in [(true, "Mad_RP2040.drl"), (false, "Mad_RP2040-NPTH.drl")] {
            let own = board
                .holes
                .iter()
                .find(|h| h.is_plated == is_plated)
                .unwrap();
            let theirs = resolve_excellon(&std::fs::read(demo(file)).unwrap()).unwrap();
            assert_eq!(
                own.geometry.shapes.len(),
                theirs.shapes.len(),
                "{side} {file}"
            );
            // These files are in inches with four decimals, which is a grid of 2.54 um.
            let wrong = differences(&own.geometry, &theirs, 5_000);
            assert!(
                wrong.is_empty(),
                "{side} {file}: {} differences",
                wrong.len()
            );
        }
    }
}

/// Openings that are larger and smaller than the pad, by the board, the footprint and the pad,
/// and gaps that are too narrow to stay.
#[test]
fn openings_in_mask_and_paste_are_as_kicad_plots_them() {
    for kicad in ["kicad6", "kicad7", "kicad8", "kicad9", "kicad10"] {
        // KiCad moves the sides of its polygons, and a round corner is off by a little twice then.
        // Where two round pads almost touch, it fills up to 0.05 mm less of the wedge.
        for (name, width) in [("openings", 14_000), ("webs", 45_000)] {
            let board = format!("fixtures/{kicad}/{name}.kicad_pcb");
            let areas = check(&board, &format!("oracles/{kicad}_{name}"), width);
            assert!(areas["F.Mask"] > 10.0, "{board}: {areas:?}");
            assert!(drawn(&board).not_drawn.is_empty(), "{board}");
        }
    }
}

/// All characters of the font, in one export for each KiCad.
#[test]
fn every_character_is_as_kicad_plots_it() {
    for kicad in ["kicad7", "kicad9"] {
        let board = format!("fixtures/{kicad}/font.kicad_pcb");
        let areas = check(&board, &format!("oracles/{kicad}_font"), 2_000);
        assert!(areas["F.SilkS"] > 500.0, "{areas:?}");
        assert!(drawn(&board).not_drawn.is_empty(), "{board}");
    }
}

/// Every way that a text can be held, sized, turned and written, on both sides.
#[test]
fn text_is_as_kicad_plots_it() {
    for kicad in ["kicad6", "kicad7", "kicad8", "kicad9", "kicad10"] {
        let board = format!("fixtures/{kicad}/texts.kicad_pcb");
        let areas = check(&board, &format!("oracles/{kicad}_texts"), 2_000);
        for layer in ["F.Cu", "B.Cu", "F.SilkS", "B.SilkS"] {
            assert!(areas[layer] > 50.0, "{board} {layer}: {areas:?}");
        }
        assert!(drawn(&board).not_drawn.is_empty(), "{board}");
    }
}

#[test]
fn a_saved_fill_is_drawn_and_a_missing_one_is_said() {
    let areas = check(
        "fixtures/kicad7/filled_zone.kicad_pcb",
        "oracles/filled_zone",
        2_000,
    );
    assert!(areas["F.Cu"] > 1.0, "{areas:?}");
    let board = drawn("fixtures/kicad7/unfilled_zone.kicad_pcb");
    assert_eq!(board.not_drawn.len(), 1);
    assert_eq!(board.not_drawn[0].layer.as_deref(), Some("F.Cu"));
    // The zone says that it was filled, and nothing came of it.
    assert!(board.not_drawn[0].reason.contains("no copper"));

    let square = "(pts (xy 0 0) (xy 2 0) (xy 2 2) (xy 0 2))";
    let zone = |more: &str| {
        on(&format!(
            "(zone (net 0) (net_name \"\") (layers \"F.Cu\" \"B.Cu\") {more} (polygon {square}))"
        ))
    };
    let fill = |layer: &str| format!("(filled_polygon (layer \"{layer}\") {square})");
    let thin = "(filled_areas_thickness no)";
    // One of its two layers has a fill.
    let half = zone(&format!("{thin} {}", fill("F.Cu"))).unwrap();
    assert_eq!(half.layers[0].geometry.area_mm2(), 4.0);
    assert_eq!(half.not_drawn[0].layer.as_deref(), Some("B.Cu"));
    let old = zone(&fill("F.Cu")).unwrap();
    assert!(old.not_drawn[0].reason.contains("line around it"));
    let free = zone("(keepout (tracks not_allowed))").unwrap();
    assert!(free.not_drawn.is_empty() && free.layers[0].geometry.is_empty());
    for (more, says) in [
        (format!("{thin} {}", fill("Edge.Cuts")), "filled_polygon"),
        (
            format!("(keepout (tracks not_allowed)) {}", fill("F.Cu")),
            "kept free",
        ),
        ("(lava 1)".into(), "lava"),
    ] {
        let error = zone(&more).unwrap_err().to_string();
        assert!(error.contains(says), "{more}: {error}");
    }
}

#[test]
fn what_is_not_drawn_is_counted() {
    let board = drawn("mad_rp2040/new/Mad_RP2040.kicad_pcb");
    let count = |record: &str| -> usize {
        let own = board.not_drawn.iter().filter(|n| n.record == record);
        own.map(|n| n.count).sum()
    };
    assert_eq!(
        ["zone", "gr_text", "fp_text", "property"].map(count),
        [0; 4]
    );
    assert_eq!(count("dimension"), 1);
    assert_eq!(["pad", "via"].map(count), [0, 0]);
}

/// A board with this in it.
fn board(body: &str) -> Vec<u8> {
    let layers = r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))"#;
    let head = "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))";
    format!("{head} {layers} (setup) {body})").into_bytes()
}

fn on(body: &str) -> Result<Drawn, Error> {
    draw(&parse(&board(body)).unwrap())
}

#[test]
fn what_is_not_known_is_an_error() {
    let line = |more: &str| format!("(gr_line (start 0 0) (end 1 0) (width 0.1) {more})");
    assert!(on(&line("(layer \"F.Cu\")")).is_ok());
    for (body, says) in [
        (line("(layer \"F.Cu\") (glow 1)"), "glow"),
        (line("(layer \"F.Cu\") bright"), "bright"),
        (line("(layer \"In7.Cu\")"), "In7.Cu"),
        (line("(layer \"F.Cu\") (layer \"B.Cu\")"), "duplicate"),
        (line(""), "layer of gr_line"),
        ("(gr_star (layer \"F.Cu\"))".into(), "gr_star"),
        ("(hologram)".into(), "hologram"),
        (
            "(footprint \"a\" (at 0 0) (layer \"F.Cu\") (magnet 1))".into(),
            "magnet",
        ),
        ("(footprint \"a\" (layer \"F.Cu\"))".into(), "footprint"),
        (
            "(gr_line (start 0 0) (end 3000 0) (width 0.1) (layer \"F.Cu\"))".into(),
            "overflow",
        ),
        (
            "(gr_line (start 0 0) (end 1 0) (width -1) (layer \"F.Cu\"))".into(),
            "width",
        ),
        (
            "(gr_curve (pts (xy 0 0) (xy 1 1)) (width 0.1) (layer \"F.Cu\"))".into(),
            "gr_curve",
        ),
    ] {
        let error = on(&body).unwrap_err().to_string();
        assert!(error.contains(says), "{body}: {error}");
    }
}

#[test]
fn what_can_not_be_drawn_says_why() {
    let reason = |body: &str| {
        let drawn = on(body).unwrap();
        assert!(drawn.layers.iter().all(|l| l.geometry.is_empty()), "{body}");
        assert_eq!(drawn.not_drawn.len(), 1, "{body}");
        drawn.not_drawn[0].reason.clone()
    };
    let shape = |name: &str, fields: &str| format!("({name} {fields} (layer \"F.Cu\"))");
    let dash = "(start 0 0) (end 1 0) (stroke (width 0.1) (type dash))";
    assert!(reason(&shape("gr_line", dash)).contains("dashed"));
    assert!(reason(&shape("gr_line", "(start 0 0) (end 1 0) (width 0)")).contains("width"));
    let square = "(pts (xy 0 0) (xy 1 0) (xy 1 1)) (width 0.1)";
    assert!(reason(&shape("gr_poly", square)).contains("does not say"));
    assert!(reason(&shape("gr_poly", &format!("{square} (fill hatch)"))).contains("hatched"));
    let private = "(footprint \"a\" (at 0 0) (private_layers \"F.Cu\") (layer \"B.Cu\") \
                   (fp_line (start 0 0) (end 1 0) (width 0.1) (layer \"F.Cu\")))";
    assert!(reason(private).contains("footprint editor"));
}

#[test]
fn pads_that_make_no_sense_are_errors() {
    let pad =
        |fields: &str| format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") (pad \"1\" {fields}))");
    let copper = "(at 0 0) (size 1 1) (layers \"F.Cu\")";
    assert!(on(&pad(&format!("smd circle {copper}")))
        .unwrap()
        .not_drawn
        .is_empty());
    for (fields, says) in [
        (format!("smd star {copper}"), "star"),
        (format!("magic circle {copper}"), "magic"),
        (format!("thru_hole circle {copper}"), "pad"),
        (format!("thru_hole circle {copper} (drill 0)"), "pad"),
        (format!("thru_hole circle {copper} (drill 1 2 3)"), "drill"),
        (
            format!("smd roundrect {copper} (roundrect_rratio 0.6)"),
            "roundrect_rratio",
        ),
        (
            format!("smd roundrect {copper} (chamfer_ratio 0.2) (chamfer middle)"),
            "chamfer",
        ),
        (
            format!("smd trapezoid {copper} (rect_delta 3 0)"),
            "rect_delta",
        ),
        (format!("smd custom {copper}"), "options"),
        (format!("smd circle {copper} (sparkle 1)"), "sparkle"),
        (
            "smd circle (at 0 0) (size 0 1) (layers \"F.Cu\")".into(),
            "size",
        ),
        (
            "smd circle (at 0 0) (size 1 1) (layers \"In9.Cu\")".into(),
            "In9.Cu",
        ),
    ] {
        let error = on(&pad(&fields)).unwrap_err().to_string();
        assert!(error.contains(says), "{fields}: {error}");
    }
    let via = |layers: &str| format!("(via (at 0 0) (size 1) (drill 0.5) (layers {layers}))");
    assert!(on(&via("\"F.Cu\" \"B.Cu\"")).is_ok());
    for layers in ["\"F.Cu\" \"F.Cu\"", "\"F.Cu\" \"Edge.Cuts\"", "\"F.Cu\""] {
        assert!(on(&via(layers)).is_err(), "{layers}");
    }
}

/// KiCad 7 leaves the inner layers of such a pad empty, and KiCad 9 and 10 do not.
#[test]
fn a_plated_pad_on_both_sides_follows_the_kicad_that_saved_it() {
    let pad = "(at 0 0) (size 1 1) (drill 0.5) (layers \"F&B.Cu\")";
    let body =
        format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") (pad \"1\" thru_hole circle {pad}))");
    let text = String::from_utf8(board(&body)).unwrap();
    let text = text.replace("(31 \"B.Cu\"", "(1 \"In1.Cu\" signal) (31 \"B.Cu\"");
    for (version, has_ring) in [("20221018", false), ("20241229", true)] {
        let drawn = draw(&parse(text.replace("20221018", version).as_bytes()).unwrap()).unwrap();
        let empty: Vec<bool> = drawn.layers.iter().map(|l| l.geometry.is_empty()).collect();
        assert_eq!(empty, [false, !has_ring, false, true], "{version}");
    }
}

/// Nothing touches these, so they only have a hole. Of KiCad 6 that is not known, and what is on
/// each layer of a padstack is not drawn yet.
#[test]
fn copper_that_depends_on_the_layer_is_drawn_or_said() {
    let through = "(at 0 0) (size 1 1) (drill 0.5) (layers \"*.Cu\")";
    for (version, field, says, is_empty) in [
        ("20221018", "(remove_unused_layers)", None, true),
        ("20221018", "(remove_unused_layers yes)", None, true),
        (
            "20221018",
            "(remove_unused_layers) (keep_end_layers)",
            None,
            false,
        ),
        ("20221018", "(remove_unused_layers no)", None, false),
        (
            "20211014",
            "(remove_unused_layers)",
            Some("layers that use it"),
            true,
        ),
        (
            "20221018",
            "(padstack (mode front_inner_back))",
            Some("another shape"),
            true,
        ),
    ] {
        for body in [
            format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") (pad \"1\" thru_hole circle {through} {field}))"),
            format!("(via (at 0 0) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\") {field})"),
        ] {
            let text = String::from_utf8(board(&body)).unwrap().replace("20221018", version);
            let drawn = draw(&parse(text.as_bytes()).unwrap()).unwrap();
            assert_eq!(drawn.holes[0].geometry.shapes.len(), 1);
            let own = drawn.not_drawn.iter().map(|n| n.reason.as_str());
            let own: Vec<&str> = own.filter(|r| !r.contains("mask")).collect();
            assert_eq!(own.len(), usize::from(says.is_some()), "{body}: {own:?}");
            assert!(says.is_none_or(|says| own[0].contains(says)), "{own:?}");
            assert_eq!(drawn.layers[0].geometry.is_empty(), is_empty, "{body}");
        }
    }
}

/// What the pad says goes before the footprint. None at all is a size in KiCad 9, and means that
/// it comes from the footprint in KiCad 7.
#[test]
fn the_size_of_an_opening_comes_from_the_nearest_that_has_one() {
    let open = |version: &str, footprint: &str, pad: &str| {
        let pad =
            format!("(pad \"1\" smd rect (at 0 0) (size 2 2) (layers \"F.Cu\" \"F.Mask\") {pad})");
        let body = format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") {footprint} {pad})");
        let text = String::from_utf8(board(&body))
            .unwrap()
            .replace("20221018", version);
        let text = text.replace("(setup)", "(setup (pad_to_mask_clearance -0.5))");
        let text = text.replace("(44 \"Edge", "(39 \"F.Mask\" user) (44 \"Edge");
        let drawn = draw(&parse(text.as_bytes()).unwrap())?;
        Ok::<f64, Error>(drawn.layers[2].geometry.area_mm2())
    };
    let margin = |by: &str| format!("(solder_mask_margin {by})");
    for version in ["20221018", "20241229"] {
        assert_eq!(open(version, "", "").unwrap(), 1.0);
        assert_eq!(open(version, &margin("-0.25"), "").unwrap(), 2.25);
        assert_eq!(
            open(version, &margin("-0.25"), &margin("-0.75")).unwrap(),
            0.25
        );
        // It closes and does not turn inside out.
        assert_eq!(open(version, "", &margin("-3")).unwrap(), 0.0);
        assert!(open(version, "", &format!("{0} {0}", margin("-1"))).is_err());
        assert!(open(version, "", &margin("-3000")).is_err());
    }
    assert_eq!(
        open("20221018", &margin("-0.25"), &margin("0")).unwrap(),
        2.25
    );
    assert_eq!(
        open("20241229", &margin("-0.25"), &margin("0")).unwrap(),
        4.0
    );
    let via = "(via (at 0 0) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\") (tenting maybe))";
    assert!(on(via).unwrap_err().to_string().contains("tenting"));
}

#[test]
fn a_mask_that_no_board_has_is_refused_at_once() {
    let start = std::time::Instant::now();
    let pads: String = (0..3_000)
        .map(|n| {
            let (x, y) = (n % 60, n / 60);
            format!("(pad \"1\" smd circle (at {x} {y}) (size 0.9 0.9) (layers \"F.Mask\"))")
        })
        .collect();
    let with = |setup: &str, body: &str| {
        let text = String::from_utf8(board(body))
            .unwrap()
            .replace("(setup)", setup);
        let text = text.replace("(44 \"Edge", "(39 \"F.Mask\" user) (44 \"Edge");
        draw(&parse(text.as_bytes()).unwrap())
    };
    let body = format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") {pads})");
    let web = |mm: &str| format!("(setup (solder_mask_min_width {mm}))");
    let error = with(&web("1000"), &body).unwrap_err().to_string();
    assert!(error.contains("solder_mask_min_width"), "{error}");
    // One that is wider than their gaps joins all of them, and does not take long. Real boards have
    // 0.1 to 0.25 mm.
    for wide in ["0.2", "0.5", "2"] {
        let all = with(&web(wide), &body).unwrap();
        assert_eq!(all.layers[2].geometry.shapes.len(), 1, "{wide}");
    }
    let line = "(gr_line (start 0 0) (end 1 1) (width 0.1))";
    let custom = |lines: usize, margin: &str| {
        let shape = "smd custom (at 0 0) (size 1 1) (layers \"F.Cu\" \"F.Mask\")";
        let options = "(options (clearance outline) (anchor circle))";
        let lines = line.repeat(lines);
        let pad = format!("(pad \"1\" {shape} {margin} {options} (primitives {lines}))");
        with(
            "(setup)",
            &format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") {pad})"),
        )
    };
    assert!(custom(2, "(solder_mask_margin 0.1)").is_ok());
    assert!(custom(2, "(solder_mask_margin 500)").is_err());
    assert!(custom(2_000, "(solder_mask_margin 0.1)").is_err());
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

#[test]
fn values_are_filled_in_and_can_not_grow_without_end() {
    let effects = "(effects (font (size 1 1) (thickness 0.1)))";
    let with = |value: &str, text: &str| {
        on(&format!(
            "(footprint \"a\" (at 0 0) (layer \"F.Cu\") (property \"Value\" \"{value}\") \
             (fp_text user \"{text}\" (at 0 0) (layer \"F.Cu\") {effects}))"
        ))
    };
    let area = |value: &str, text: &str| {
        let drawn = with(value, text).unwrap();
        assert!(drawn.not_drawn.is_empty(), "{:?}", drawn.not_drawn);
        drawn.layers[0].geometry.area_mm2()
    };
    assert_eq!(area("10k", "R ${VALUE}"), area("", "R 10k"));
    assert_eq!(area("10k", "${value}"), area("", "10k"));
    // What is not in the board is said, and so is a value in a value.
    for (value, text) in [("", "${TITLE}"), ("${VALUE}", "${VALUE}"), ("", "${VALUE")] {
        let drawn = with(value, text).unwrap();
        assert_eq!(drawn.not_drawn.len(), 1, "{value} {text}");
        assert!(drawn.not_drawn[0].reason.contains("not in the board"));
    }
    let start = std::time::Instant::now();
    let error = with(&"M".repeat(1_000_000), &"${VALUE}".repeat(100_000)).unwrap_err();
    assert!(matches!(
        error,
        Error::LimitExceeded {
            limit: LimitKind::DrawnPoints,
            ..
        }
    ));
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

/// KiCad writes a filled shape without a border with a width of -1 nm.
#[test]
fn a_border_that_is_not_drawn_is_no_width() {
    let square = "(gr_poly (pts (xy 0 0) (xy 2 0) (xy 2 2) (xy 0 2))";
    let with = |width: &str| {
        on(&format!(
            "{square} (stroke (width {width}) (type solid)) (fill solid) (layer \"F.Cu\"))"
        ))
    };
    assert_eq!(
        with("-0.000001").unwrap().layers[0].geometry.area_mm2(),
        4.0
    );
    assert!(with("-0.1").is_err());
}

#[test]
fn arcs_that_are_hardly_arcs_are_drawn() {
    let area = |fields: &str| {
        let body = format!("(gr_arc {fields} (width 0.2) (layer \"F.Cu\"))");
        on(&body).unwrap().layers[0].geometry.area_mm2()
    };
    // Straight, almost straight, all the way round, and a single point.
    assert!((area("(start 0 0) (mid 5 0) (end 10 0)") - 2.031).abs() < 0.002);
    assert!((area("(start 0 0) (mid 5 0.000001) (end 10 0)") - 2.031).abs() < 0.002);
    let ring = std::f64::consts::PI * (1.1_f64.powi(2) - 0.9_f64.powi(2));
    assert!((area("(start 1 0) (mid -1 0) (end 1 0)") - ring).abs() < 0.01);
    assert!((area("(start 1 1) (mid 1 1) (end 1 1)") - 0.0314).abs() < 0.001);
}

#[test]
fn numbers_at_the_limits_are_errors_and_not_nonsense() {
    let line = |x: &str| format!("(gr_line (start {x} 0) (end 0 0) (width 0.1) (layer \"F.Cu\"))");
    for x in [
        "-9223372036854.775808",
        "9223372036854.775807",
        "-2147.483648",
        "2147.483648",
    ] {
        assert!(
            matches!(on(&line(x)), Err(Error::IntegerOverflow { .. })),
            "{x}"
        );
    }
    assert!(on(&line("-2147.483647")).is_ok());
    // All but straight, and very long.
    let arc = |fields: &str| on(&format!("(gr_arc {fields} (width 0.2) (layer \"F.Cu\"))"));
    for middle in [
        "0 0.000001",
        "0.000001 0",
        "0.000001 -0.000002",
        "1000 1000.000001",
    ] {
        let fields = format!("(start -2000 -2000) (mid {middle}) (end 2000 2000)");
        let corners = arc(&fields).unwrap().layers[0].geometry.bbox_nm().unwrap();
        assert!(
            corners.iter().all(|v| v.abs() < 2_001_000_000),
            "{middle}: {corners:?}"
        );
    }
    // The middle is past the end, so that the arc goes all the way round a huge circle.
    let round = arc("(start 0 0) (mid 1000 0.01) (end 10 0)");
    assert!(
        matches!(round, Err(Error::IntegerOverflow { .. })),
        "{round:?}"
    );
}

#[test]
fn a_filled_polygon_is_the_same_whichever_way_it_goes_round() {
    let area = |points: &str| {
        let body = format!("(gr_poly (pts {points}) (width 0) (fill solid) (layer \"F.Cu\"))");
        on(&body).unwrap().layers[0].geometry.area_mm2()
    };
    assert_eq!(area("(xy 0 0) (xy 2 0) (xy 2 1) (xy 0 1)"), 2.0);
    assert_eq!(area("(xy 0 1) (xy 2 1) (xy 2 0) (xy 0 0)"), 2.0);
    // One side is half a circle.
    let round = area("(xy 0 0) (arc (start 2 0) (mid 3 1) (end 2 2)) (xy 0 2)");
    assert!(
        (round - 4.0 - std::f64::consts::FRAC_PI_2).abs() < 0.01,
        "{round}"
    );
}

#[test]
fn a_board_that_turns_into_too_much_is_refused() {
    let curves: String = (0..12_000)
        .map(|n| {
            format!(
                "(gr_circle (center {} 0) (end {} 1000) (width 0.01) (layer \"F.Cu\"))",
                n as f64 / 100.0,
                n as f64 / 100.0
            )
        })
        .collect();
    let start = std::time::Instant::now();
    let error = on(&curves).unwrap_err();
    assert!(matches!(
        error,
        Error::LimitExceeded {
            limit: LimitKind::DrawnPoints,
            ..
        }
    ));
    // One polygon with as many arcs for its sides.
    let sides = "(arc (start 0 0) (mid 1000 1000) (end 2000 0))".repeat(60_000);
    let body = format!("(gr_poly (pts {sides}) (width 0) (fill solid) (layer \"F.Cu\"))");
    let error = on(&body).unwrap_err();
    assert!(matches!(
        error,
        Error::LimitExceeded {
            limit: LimitKind::DrawnPoints,
            ..
        }
    ));
    assert!(start.elapsed().as_secs() < 40, "{:?}", start.elapsed());
}

/// A small file must not take minutes or all the memory.
#[test]
fn a_tangle_of_lines_is_refused() {
    let mut at = 1_u64;
    let mut random = || {
        at = at
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (at >> 40) % 200_000
    };
    let points: Vec<String> = (0..5_000)
        .map(|_| format!("(xy {}.1 {}.1)", random() / 1_000, random() / 1_000))
        .collect();
    let area = format!(
        "(gr_poly (pts {}) (stroke (width 0) (type solid)) (fill solid) (layer \"F.Cu\"))",
        points.join(" ")
    );
    let started = std::time::Instant::now();
    assert!(matches!(on(&area), Err(Error::LimitExceeded { .. })));
    // Many that are each below the limit, and one with so many sides that counting takes long.
    let some = |n: usize| {
        format!(
            "(gr_poly (pts {}) (stroke (width 0) (type solid)) (fill solid) (layer \"F.Cu\"))",
            points[..n].join(" ")
        )
    };
    assert!(on(&some(300)).is_ok());
    assert!(matches!(
        on(&some(300).repeat(40)),
        Err(Error::LimitExceeded { .. })
    ));
    let comb: Vec<String> = (0..60_000)
        .map(|n| format!("(xy {}.{:04} {})", n / 10_000, n % 10_000, n % 2 * 100))
        .collect();
    let comb = format!(
        "(gr_poly (pts {}) (stroke (width 0) (type solid)) (fill solid) (layer \"F.Cu\"))",
        comb.join(" ")
    );
    assert!(matches!(on(&comb), Err(Error::LimitExceeded { .. })));
    // One that crosses itself once is fine.
    let bow = "(pts (xy 0 0) (xy 2 2) (xy 2 0) (xy 0 2))";
    let bow = on(&format!(
        "(gr_poly {bow} (stroke (width 0) (type solid)) (fill solid) (layer \"F.Cu\"))"
    ));
    assert!((bow.unwrap().layers[0].geometry.area_mm2() - 2.0).abs() < 1e-3);
    // Ends that are close to each other and do not meet.
    let line = "(gr_line (start 1.0005 1.0005) (end 1.0195 1.0195) (stroke (width 0.1) \
                (type solid)) (layer \"Edge.Cuts\"))";
    let many = line.repeat(30_000);
    let _ = on(&many);
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

/// Text that is cut out of an area, and letters of a font that KiCad saves with the board.
#[test]
fn cut_out_text_and_other_fonts_are_as_kicad_plots_them() {
    for (kicad, name) in [
        ("kicad7", "cut_out"),
        ("kicad8", "cut_out"),
        ("kicad9", "cut_out"),
        ("kicad9", "letters"),
    ] {
        let board = format!("fixtures/{kicad}/{name}.kicad_pcb");
        let areas = check(&board, &format!("oracles/{kicad}_{name}"), 8_000);
        assert!(areas["F.SilkS"] > 20.0, "{board}: {areas:?}");
        assert!(drawn(&board).not_drawn.is_empty(), "{board}");
    }
}

#[test]
fn letters_that_are_not_saved_are_said() {
    let text = |cache: &str| {
        let font = "(font (face \"Some Font\") (size 1 1) (thickness 0.1))";
        on(&format!(
            "(gr_text \"A\" (at 5 5 90) (layer \"F.Cu\") (effects {font}) {cache})"
        ))
        .unwrap()
    };
    let letter = "(polygon (pts (xy 1 1) (xy 3 1) (xy 3 3))) (polygon (pts (xy 1 1)))";
    let saved = text(&format!("(render_cache \"A\" 90 {letter})"));
    assert!(saved.not_drawn.is_empty());
    assert_eq!(saved.layers[0].geometry.area_mm2(), 2.0);
    // They are for another text or turn, or there are none.
    for cache in [
        format!("(render_cache \"B\" 90 {letter})"),
        format!("(render_cache \"A\" 0 {letter})"),
        String::new(),
    ] {
        let drawn = text(&cache);
        assert!(
            drawn.not_drawn[0].reason.contains("not saved in the board"),
            "{cache}"
        );
        assert!(drawn.layers[0].geometry.is_empty());
    }
}

/// What KiCad 8 does as KiCad 7 did, and not as KiCad 9.
#[test]
fn boards_of_kicad_8_follow_its_own_rules() {
    let board = "fixtures/kicad8/rules.kicad_pcb";
    let areas = check(board, "oracles/kicad8_rules", 14_000);
    assert_eq!(areas.len(), 9, "{areas:?}");
}

/// Up to KiCad 8 a setting for plots says that the mask is open over vias.
#[test]
fn vias_are_open_if_an_old_board_says_so() {
    let via = "(via (at 5 5) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\") (net 0))";
    let layers = "(layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal) (39 \"F.Mask\" user))";
    let board = |version: u32, answer: &str| {
        let text = format!(
            "(kicad_pcb (version {version}) (generator pcbnew) (general (thickness 1.6)) {layers} \
             (setup (pcbplotparams (viasonmask {answer}))) (net 0 \"\") {via})"
        );
        let parsed = parse(text.as_bytes()).unwrap();
        let changes = etchy_kicad::objects(&parsed).unwrap();
        let drawn = draw(&parsed).unwrap();
        (drawn.layers[2].geometry.area_mm2(), changes)
    };
    for version in [20211014, 20221018, 20240108] {
        let ((closed, old), (open, new)) = (board(version, "no"), board(version, "yes"));
        assert_eq!(closed, 0.0);
        assert!((open - 0.785).abs() < 0.01, "{open}");
        assert_eq!(board(version, "true").0, open);
        let changes = etchy_kicad::compare_objects(&old, &new);
        assert_eq!(
            changes.changes[0].line(),
            "~ vias of the board: covered by the mask none -> no in front, no on the back"
        );
    }
    // Later ones have it in the board, and not among the settings for plots.
    assert_eq!(board(20241229, "yes").0, 0.0);
}

/// Pads of KiCad 6, and texts that it draws in a way of its own.
#[test]
fn boards_of_kicad_6_follow_its_own_rules() {
    let areas = check(
        "fixtures/kicad6/pads.kicad_pcb",
        "oracles/kicad6_pads",
        POLYGONS,
    );
    assert_eq!(areas.len(), 6, "{areas:?}");
    let text = |said: &str, more: &str| {
        let font = format!("(font (size 1 1) (thickness 0.1){more})");
        let layers = "(layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal))";
        let text = format!(
            "(kicad_pcb (version 20211014) (generator pcbnew) (general (thickness 1.6)) {layers} \
             (setup) (net 0 \"\") (gr_text \"{said}\" (at 5 5) (layer \"F.Cu\") (effects {font})))"
        );
        draw(&parse(text.as_bytes()).unwrap()).unwrap()
    };
    for plain in [
        "a~{b}",
        "a^{b}c_{d}",
        "~{a^{b}}",
        "^{~{b}}",
        "a{b}",
        "a{slash}b",
    ] {
        assert!(text(plain, "").not_drawn.is_empty(), "{plain}");
    }
    for odd in ["^{a_{b}}", "^{a", "~{}", "~{a{b}c}", "a{tab}b"] {
        let drawn = text(odd, "");
        assert!(drawn.not_drawn[0].reason.contains("KiCad 6"), "{odd}");
        assert!(drawn.layers[0].geometry.is_empty());
    }
    assert!(!text("a~{b}", " italic").not_drawn.is_empty());
    assert!(text("ab", " italic").not_drawn.is_empty());
}

/// Vias and pads that are only on the copper layers that use them, by what touches their hole.
#[test]
fn unused_layers_are_left_out_as_kicad_does() {
    for kicad in ["kicad7", "kicad8", "kicad9", "kicad10"] {
        let board = format!("fixtures/{kicad}/unused_layers.kicad_pcb");
        let areas = check(&board, &format!("oracles/{kicad}_unused_layers"), 2_000);
        assert_eq!(areas.len(), 4, "{areas:?}");
        assert!(drawn(&board).not_drawn.is_empty(), "{board}");
    }
}

#[test]
fn a_ring_that_is_no_larger_than_its_hole_is_no_copper() {
    let areas = check(
        "fixtures/kicad7/small_rings.kicad_pcb",
        "oracles/kicad7_small_rings",
        2_000,
    );
    assert!(areas["F.Cu"] > 1.0, "{areas:?}");
}

/// Found in a review: each of these was drawn in another way than KiCad does.
#[test]
fn pads_and_texts_of_the_second_review_are_as_kicad_plots_them() {
    for (name, layers, width) in [
        ("pad_nets", 4, 2_000),
        ("pad_openings", 4, 45_000),
        ("text_lines", 1, 2_000),
        ("text_in_parts", 1, POLYGONS),
    ] {
        let board = format!("fixtures/kicad7/{name}.kicad_pcb");
        let areas = check(&board, &format!("oracles/kicad7_{name}"), width);
        assert_eq!(areas.len(), layers, "{name}: {areas:?}");
        assert!(areas.values().all(|area| *area > 1.0), "{name}: {areas:?}");
        assert!(drawn(&board).not_drawn.is_empty(), "{name}");
    }
}

/// KiCad 9 leaves out a slant of nothing.
#[test]
fn a_trapezoid_without_a_slant_is_a_rectangle() {
    let pad = |more: &str| {
        let pad = format!("(pad \"1\" smd trapezoid (at 5 5) (size 2 1) {more} (layers \"F.Cu\"))");
        let body = format!("(footprint \"a\" (at 0 0) (layer \"F.Cu\") {pad})");
        on(&body).unwrap().layers[0].geometry.area_mm2()
    };
    assert_eq!(pad(""), 2.0);
    assert_eq!(pad("(rect_delta 0 0)"), 2.0);
}

/// Two pads whose sides cross, while no corner of one is in the other.
#[test]
fn pads_that_cross_touch_each_other() {
    let pad = |size: &str, more: &str| {
        let hole = "(drill 0.2) (layers \"*.Cu\")";
        format!("(pad \"1\" thru_hole rect (at 5 5) (size {size}) {hole} {more})")
    };
    let keep = "(remove_unused_layers) (keep_end_layers)";
    let body = format!(
        "(footprint \"a\" (at 0 0) (layer \"F.Cu\") {} {})",
        pad("4 1", keep),
        pad("1 4", "").replace("(at 5 5)", "(at 5.5 5)")
    );
    let text = String::from_utf8(board(&body)).unwrap();
    let text = text.replace("(31 \"B.Cu\"", "(1 \"In1.Cu\" signal) (31 \"B.Cu\"");
    let drawn = draw(&parse(text.as_bytes()).unwrap()).unwrap();
    // Both of them, and not only the upright one.
    assert!((drawn.layers[1].geometry.area_mm2() - 7.0).abs() < 1e-6);
}
