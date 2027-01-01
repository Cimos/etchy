#[test]
fn change_cursor_starts_and_wraps() {
    use super::step_change_cursor;
    assert_eq!(step_change_cursor(0, 0, 1, false), None);
    assert_eq!(step_change_cursor(0, 3, 1, false), Some(0));
    assert_eq!(step_change_cursor(0, 3, -1, false), Some(2));
    assert_eq!(step_change_cursor(2, 3, 1, true), Some(0));
    assert_eq!(step_change_cursor(0, 3, -1, true), Some(2));
}

#[test]
fn change_frame_centers_pads_and_clamps() {
    use super::{frame_change, Camera, SCALE_MAX};
    use egui::{pos2, Rect};
    let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 500.0));
    let mut cam = Camera::default();
    frame_change(&mut cam, [0, 0, 100, 100], rect);
    assert_eq!(cam.center, [50.0, 50.0]);
    assert_eq!(cam.scale, 3.5);
    frame_change(&mut cam, [10, 20, 10, 20], rect);
    assert_eq!(cam.center, [10.0, 20.0]);
    let huge = Rect::from_min_max(pos2(0.0, 0.0), pos2(10000.0, 5000.0));
    frame_change(&mut cam, [10, 20, 10, 20], huge);
    assert_eq!(cam.scale, SCALE_MAX);
}

#[test]
fn change_defaults_are_unique_in_both_presets() {
    use super::{binding_conflict, preset_unit_binding, HotkeyAction, InputPreset, Keymap};
    let km = Keymap::default();
    assert_ne!(km.next_change, km.prev_change);
    for preset in [InputPreset::Altium, InputPreset::KiCad] {
        let units = preset_unit_binding(preset);
        assert_ne!(km.next_change, units);
        assert_ne!(km.prev_change, units);
    }
    assert_eq!(
        binding_conflict(&km, HotkeyAction::NextChange, km.next_change),
        None
    );
    assert_eq!(
        binding_conflict(&km, HotkeyAction::PrevChange, km.prev_change),
        None
    );
    assert_eq!(
        binding_conflict(&km, HotkeyAction::FitView, km.next_change),
        Some("Next change")
    );
    assert_eq!(
        binding_conflict(&km, HotkeyAction::FitView, km.prev_change),
        Some("Previous change")
    );
}
use super::{
    base_display_color, build_geom_key, cycle_base_opacity, derive_label, display_grid_pitch,
    distance_mm, export_file_names, finish_measurement, format_coord_mm, geom_cache_dirty,
    group_layers, hidden_note, is_version_like, layer_group, legacy_base_opacity, measure_click,
    pans_on, pick_outline_index, preset_unit_binding, region_screen_px, scroll_to_camera_action,
    short_layer_name, single_layer_hint, step_in_order, toggle_panel, warning_phase, CameraAction,
    InputPreset, LayerGroup, Measurement, Mode, PanelTab, RailSide, Theme, WarningPhase,
    BASE_OPACITY_FAINT, BASE_OPACITY_STRONG,
};
use etchy_core::LayerKind;

// Minimal valid RS-274X: one 1mm circular flash at the origin (same fixture
// as the loader tests).
const MIN_GERBER: &[u8] = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";

// #247: a dropped file over the per-file cap must be rejected from its
// metadata, before any bytes are read. The fixture is a *sparse* file whose
// logical length exceeds the cap but occupies almost no disk — if the guard
// ever fell through to `fs::read` it would try to buffer 100 MiB+ (the point
// of the bug), so a clean rejection proves the check runs pre-read.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropped_oversized_file_is_rejected_before_reading() {
    use super::{load_dropped_paths, loader};
    let dir = std::env::temp_dir().join(format!("etchy-drop-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("huge-F_Cu.gtl");
    let f = std::fs::File::create(&path).unwrap();
    f.set_len(loader::MAX_LAYER_FILE_BYTES + 1).unwrap();
    drop(f);
    let err = load_dropped_paths(std::slice::from_ref(&path), &super::ReadHow::default())
        .err()
        .map(|e| e.to_string());
    std::fs::remove_dir_all(&dir).ok();
    let err = err.expect("an oversized drop must be rejected");
    assert!(err.contains("per-file limit"), "got: {err}");
}

/// Classify and expect a single source (the common shape).
fn one(files: Vec<(String, Vec<u8>)>) -> anyhow::Result<super::LoadedSource> {
    use super::DroppedSources;
    match super::files_to_sources(files)? {
        DroppedSources::One(src) => Ok(src),
        DroppedSources::Pair { .. } => panic!("expected one source, got a pair"),
    }
}

/// A minimal single-layer fab pack as zip bytes, for the two-zip drop tests.
fn zip_pack(layer_name: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zw.start_file(
        layer_name,
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zw.write_all(MIN_GERBER).unwrap();
    zw.finish().unwrap().into_inner()
}

#[test]
fn files_to_source_routes_a_single_pdf_to_pdf_mode() {
    use super::LoadedSource;
    let src = one(vec![("sch.pdf".into(), b"%PDF-1.7 junk".to_vec())]).unwrap();
    match src {
        LoadedSource::Pdf(p) => {
            assert_eq!(p.label, "sch.pdf", "PDF keeps its file name as label");
            assert!(p.bytes.starts_with(b"%PDF"));
        }
        _ => panic!("a PDF must enter PDF mode, not the board path"),
    }
}

#[test]
fn files_to_source_rejects_pdf_mixed_with_layers() {
    // Trust: a PDF among Gerber layers is a loud error, never a guess.
    let err = match one(vec![
        ("sch.pdf".into(), b"%PDF-1.7".to_vec()),
        ("board-F_Cu.gtl".into(), MIN_GERBER.to_vec()),
    ]) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a PDF among layers must fail loud"),
    };
    assert!(err.contains("one schematic PDF per side"), "got: {err}");
}

#[test]
fn files_to_source_rejects_a_pdf_named_file_without_pdf_content() {
    let err = match one(vec![("sch.pdf".into(), b"not a pdf".to_vec())]) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a mislabelled .pdf must fail loud"),
    };
    assert!(err.contains("no PDF content"), "got: {err}");
}

#[test]
fn files_to_source_still_loads_gerber_layers() {
    use super::LoadedSource;
    let src = one(vec![("board-F_Cu.gtl".into(), MIN_GERBER.to_vec())]).unwrap();
    match src {
        LoadedSource::Board(b) => {
            assert_eq!(b.label, "board-F_Cu", "one loose layer: its stem (#329)");
            assert_eq!(b.board.layers.len(), 1);
        }
        _ => panic!("gerber layers must stay on the board path"),
    }
}

// #325: one zip is one source, as before.
#[test]
fn files_to_sources_loads_one_zip() {
    use super::LoadedSource;
    let src = one(vec![("rev-A.zip".into(), zip_pack("a-F_Cu.gtl"))]).unwrap();
    match src {
        LoadedSource::Board(b) => {
            assert_eq!(b.label, "rev-A", "a zip is labelled by its name (#329)");
            assert_eq!(b.board.layers.len(), 1);
        }
        _ => panic!("a zip must stay on the board path"),
    }
}

// #325: two zips dropped together fill both sides, old = first by name —
// regardless of the order the OS handed them over.
#[test]
fn files_to_sources_two_zips_become_a_pair_in_name_order() {
    use super::{files_to_sources, DroppedSources};
    let src = files_to_sources(vec![
        ("rev-B.zip".into(), zip_pack("b-F_Cu.gtl")),
        ("rev-A.zip".into(), zip_pack("a-F_Cu.gtl")),
    ])
    .unwrap();
    match src {
        DroppedSources::Pair { old, new } => {
            assert_eq!(old.label(), "rev-A");
            assert_eq!(new.label(), "rev-B");
        }
        DroppedSources::One(_) => panic!("two zips must load both sides, not one"),
    }
}

// #325: three zips is ambiguous — fail loud, never pick two.
#[test]
fn files_to_sources_rejects_three_zips() {
    use super::files_to_sources;
    let err = match files_to_sources(vec![
        ("rev-A.zip".into(), zip_pack("a-F_Cu.gtl")),
        ("rev-B.zip".into(), zip_pack("b-F_Cu.gtl")),
        ("rev-C.zip".into(), zip_pack("c-F_Cu.gtl")),
    ]) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("three zips must fail loud"),
    };
    assert!(err.contains("3 zip files"), "got: {err}");
    assert!(err.contains("one fab pack per side"), "got: {err}");
}

// #325: a zip beside loose layers used to drop the layers silently.
#[test]
fn files_to_sources_rejects_zip_mixed_with_loose_layers() {
    use super::files_to_sources;
    let err = match files_to_sources(vec![
        ("rev-A.zip".into(), zip_pack("a-F_Cu.gtl")),
        ("board-F_Cu.gtl".into(), MIN_GERBER.to_vec()),
    ]) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a zip beside loose layers must fail loud"),
    };
    assert!(err.contains("beside 1 loose layer"), "got: {err}");
    assert!(err.contains("one fab pack per side"), "got: {err}");
}

/// Nothing to compare is an error, and not an empty board that makes the other one look new.
#[test]
fn files_with_nothing_to_compare_are_refused() {
    let refused = |files: Vec<(String, Vec<u8>)>| match super::files_to_sources(files) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("must be refused"),
    };
    let text = || b"hello".to_vec();
    let said = refused(vec![("notes.txt".into(), text())]);
    assert!(said.starts_with("notes.txt is nothing"), "{said}");
    let zip = |name: &str| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let how = zip::write::SimpleFileOptions::default();
        zip.start_file(name, how).unwrap();
        std::io::Write::write_all(&mut zip, b"hello").unwrap();
        zip.finish().unwrap().into_inner()
    };
    let said = refused(vec![("a.zip".into(), zip("notes.txt"))]);
    assert!(said.contains("no Gerber or drill files"), "{said}");
    let said = refused(vec![
        ("a.zip".into(), zip_pack("a-F_Cu.gtl")),
        ("main.kicad_pcb".into(), text()),
    ]);
    assert!(said.contains("can't be compared with Gerbers"), "{said}");
}

/// The web viewer starts with an example. A file of the user's own is never compared with it.
#[test]
fn the_example_makes_room_for_the_first_file() {
    use super::{DroppedSources, LoadedSource, RevSide};
    let own = || one(vec![("rev-A.zip".into(), zip_pack("a-F_Cu.gtl"))]).unwrap();
    let example = || {
        let (LoadedSource::Board(old), LoadedSource::Board(new)) = (own(), own()) else {
            panic!("boards");
        };
        let diff = super::diff_from_sources(&old, &new).unwrap();
        let mut app = super::ViewApp::new(diff, "example".into(), "example".into());
        app.src_old = Some(LoadedSource::Board(old));
        app.src_new = Some(LoadedSource::Board(new));
        app.is_example = true;
        app
    };
    // Chosen for one side: it is there, and the other side is empty.
    let mut app = example();
    app.place_sources(Some(RevSide::New), DroppedSources::One(own()));
    assert!(app.picking() && !app.is_example);
    assert!(app.src_old.is_none() && app.src_new.is_some());
    // Dropped on it: the first place, and no question about sides.
    let mut app = example();
    app.place_sources(None, DroppedSources::One(own()));
    assert!(app.picking() && app.pending_drop.is_none());
    assert!(app.src_old.is_some() && app.src_new.is_none());
    // Both at once are compared.
    let mut app = example();
    let (old, new) = (own(), own());
    app.place_sources(None, DroppedSources::Pair { old, new });
    assert!(!app.picking() && !app.is_example && app.load_error.is_none());
    assert_eq!(app.new_label, "rev-A");
}

const KICAD: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../corpus/native/kicad/fixtures/kicad7/pads.kicad_pcb"
);

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let how = zip::write::SimpleFileOptions::default();
    for (name, bytes) in files {
        zip.start_file(*name, how).unwrap();
        std::io::Write::write_all(&mut zip, bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A project as people zip it, or download it from GitHub.
#[test]
fn a_zipped_kicad_project_opens_its_board() {
    use super::{files_to_sources, DroppedSources, LoadedSource};
    let board = std::fs::read(KICAD).unwrap();
    let models: Vec<String> = (0..1_200).map(|n| format!("hw/3d/{n}.step")).collect();
    let mut files: Vec<(&str, &[u8])> = models.iter().map(|m| (m.as_str(), &b"x"[..])).collect();
    files.extend([
        ("hw/main.kicad_pcb", &board[..]),
        ("hw/main.kicad_dru", b"(version 1)"),
        ("hw/_autosave-main.kicad_pcb", b"old"),
        ("hw/main-backups/main.kicad_pcb", b"old"),
        ("__MACOSX/hw/._main.kicad_pcb", b"x"),
        ("hw/main.kicad_sch", b"(kicad_sch)"),
    ]);
    let drop = |files: Vec<(&str, Vec<u8>)>| {
        files_to_sources(files.into_iter().map(|(n, b)| (n.into(), b)).collect())
    };
    let zip = zip_of(&files);
    let both = drop(vec![("rev-a.zip", zip.clone()), ("rev-b.zip", zip)]).unwrap();
    let DroppedSources::Pair { old, new } = both else {
        panic!("two zips are two sides");
    };
    let (LoadedSource::Board(old), LoadedSource::Board(new)) = (old, new) else {
        panic!("boards");
    };
    assert_eq!((&*old.label, &*new.label), ("rev-a", "rev-b"));
    let own = old.kicad.as_ref().unwrap();
    let rules = matches!(&own.rules, super::sources::Rules::Known(Some(r)) if r == "(version 1)");
    assert!(own.is_own && rules);
    let diff = super::diff_from_sources(&old, &new).unwrap();
    assert!(diff.report.totals.layers_total > 3 && !diff.report.any_changes);

    // Gerbers are what gets made, so they go first.
    let with = zip_of(&[("main.kicad_pcb", &board), ("fab/a-F_Cu.gtl", MIN_GERBER)]);
    let Ok(DroppedSources::One(LoadedSource::Board(gerbers))) = drop(vec![("a.zip", with)]) else {
        panic!("one set of Gerbers");
    };
    assert!(gerbers.kicad.is_none());
    // The board can have changed since, so nobody may think that it was compared.
    let said = gerbers.warnings.join(" ");
    assert!(
        said.contains("main.kicad_pcb: a KiCad board beside the Gerbers"),
        "{said}"
    );
    // Holes on their own are no Gerbers, and a large model does not get in the way.
    let model = vec![b' '; 101 * 1024 * 1024];
    let drill = b"M48\nMETRIC\nT1C0.3\n%\nT1\nX1.0Y1.0\nM30\n";
    let files: [(&str, &[u8]); 3] = [
        ("main.kicad_pcb", &board),
        ("fab/a.drl", drill),
        ("3d/usb.wrl", &model),
    ];
    let Ok(DroppedSources::One(LoadedSource::Board(own))) = drop(vec![("a.zip", zip_of(&files))])
    else {
        panic!("the board");
    };
    assert!(own.kicad.is_some() && own.board.layers.len() > 3);
    // The same without a zip.
    let error = |files| drop(files).map(|_| ()).unwrap_err().to_string();
    let own = || ("a.kicad_pcb", board.clone());
    for more in [
        vec![("a.kicad_dru", b"(version 1)".to_vec())],
        vec![own(), own()],
    ] {
        let said = error([vec![own()], more].concat());
        assert!(said.contains("one KiCad board for each side"), "{said}");
    }
    let beside = drop(vec![own(), ("a-F_Cu.gtl", MIN_GERBER.to_vec())]).unwrap();
    let DroppedSources::One(LoadedSource::Board(beside)) = beside else {
        panic!("one set of Gerbers");
    };
    assert!(beside
        .warnings
        .join(" ")
        .contains("a.kicad_pcb: a KiCad board beside"));
    // And they are not compared with a board.
    let error = super::check_same_kind(&gerbers, &old)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("only be compared with another KiCad board"),
        "{error}"
    );

    let two = zip_of(&[("a/one.kicad_pcb", &board), ("b/two.kicad_pcb", &board)]);
    let Err(error) = drop(vec![("a.zip", two)]) else {
        panic!("nobody knows which one is meant");
    };
    let error = error.to_string();
    assert!(
        error.contains("2 KiCad boards: a/one.kicad_pcb, b/two.kicad_pcb"),
        "{error}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_zipped_kicad_project_opens_from_a_path() {
    let folder = std::env::temp_dir().join(format!("etchy-zipped-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("project.zip");
    let board = std::fs::read(KICAD).unwrap();
    let how = super::ReadHow::default();
    let load = |path: &std::path::Path| super::load_source_any(path, "project".into(), &how);
    // An empty folder is no board on which everything is gone.
    assert!(load(&folder).is_err());
    std::fs::write(&path, zip_of(&[("hw/main.kicad_pcb", &board)])).unwrap();
    let own = load(&path).unwrap();
    let both = zip_of(&[("main.kicad_pcb", &board), ("fab/a-F_Cu.gtl", MIN_GERBER)]);
    std::fs::write(&path, both).unwrap();
    let super::LoadedSource::Release(both) = load(&path).unwrap() else {
        panic!("a set of Gerbers");
    };
    let said = both.board(0).unwrap().warnings.join(" ");
    assert!(said.contains("a KiCad board beside the Gerbers"), "{said}");
    std::fs::remove_dir_all(&folder).unwrap();
    let super::LoadedSource::Board(own) = own else {
        panic!("a board");
    };
    assert!(own.kicad.unwrap().is_own && own.board.layers.len() > 3);
}

// #325 native: two dropped zip paths load both sides, old = first by name.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropped_two_zip_paths_fill_both_sides() {
    use super::{load_dropped_paths, DroppedSources};
    let dir = std::env::temp_dir().join(format!("etchy-drop-pair-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("rev-A.zip");
    let b = dir.join("rev-B.zip");
    std::fs::write(&a, zip_pack("a-F_Cu.gtl")).unwrap();
    std::fs::write(&b, zip_pack("b-F_Cu.gtl")).unwrap();
    let res = load_dropped_paths(&[b, a], &super::ReadHow::default());
    std::fs::remove_dir_all(&dir).ok();
    match res.unwrap() {
        DroppedSources::Pair { old, new } => {
            assert_eq!(old.label(), "rev-A");
            assert_eq!(new.label(), "rev-B");
        }
        DroppedSources::One(_) => panic!("two dropped zips must load both sides"),
    }
}

#[test]
fn load_warnings_reach_the_diff_report() {
    // #449: each side's load notices land in the warnings chip, prefixed
    // old/new like the CLI, ahead of the diff's own warnings.
    use super::{diff_from_sources, LoadedBoard};
    let side = |w: &str| {
        let (board, fmt, _) = crate::loader::board_from_bytes(vec![(
            "board-F_Cu.gtl".to_string(),
            MIN_GERBER.to_vec(),
        )])
        .unwrap();
        LoadedBoard {
            kicad: None,
            label: "x".into(),
            board,
            fmt,
            warnings: vec![w.to_string()],
            native: None,
        }
    };
    let d = diff_from_sources(&side("a.drl: one"), &side("b.drl: two")).unwrap();
    assert_eq!(d.report.warnings[..2], ["old a.drl: one", "new b.drl: two"]);
}

#[test]
fn compute_diff_refuses_a_mixed_pair() {
    use super::{compute_diff, LoadedBoard, LoadedPdf, LoadedSource};
    let (board, fmt, warnings) =
        crate::loader::board_from_bytes(vec![("board-F_Cu.gtl".to_string(), MIN_GERBER.to_vec())])
            .unwrap();
    let gerber = LoadedSource::Board(LoadedBoard {
        kicad: None,
        label: "a".into(),
        board,
        fmt,
        warnings,
        native: None,
    });
    let pdf = LoadedSource::Pdf(LoadedPdf {
        label: "b.pdf".into(),
        bytes: b"%PDF-1.7".to_vec(),
    });
    let err = match compute_diff(&gerber, &pdf, super::PDF_DPI_DEFAULT, None) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a mixed PDF/Gerber pair must fail loud"),
    };
    assert!(
        err.contains("cannot compare a PDF with Gerber"),
        "got: {err}"
    );
}

#[test]
fn set_side_restores_the_previous_source_when_the_rediff_fails() {
    // #330: after a rejected load the stored sources must still describe
    // the diff on screen. Opening a PDF as "new" over a board pair fails
    // loud; the board that side held stays, so a later successful load of
    // the other side diffs against it and not against the rejected PDF.
    use super::{LoadedBoard, LoadedPdf, LoadedSource, RevSide, ViewApp};
    let board = |label: &str| {
        let (board, fmt, warnings) = crate::loader::board_from_bytes(vec![(
            "board-F_Cu.gtl".to_string(),
            MIN_GERBER.to_vec(),
        )])
        .unwrap();
        LoadedSource::Board(LoadedBoard {
            kicad: None,
            label: label.into(),
            board,
            fmt,
            warnings,
            native: None,
        })
    };
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.set_side(RevSide::Old, board("old"));
    app.set_side(RevSide::New, board("new"));
    assert!(app.load_error.is_none());
    assert_eq!(app.old_label, "old");
    assert_eq!(app.new_label, "new");

    app.set_side(
        RevSide::New,
        LoadedSource::Pdf(LoadedPdf {
            label: "b.pdf".into(),
            bytes: b"%PDF-1.7".to_vec(),
        }),
    );
    let err = app.load_error.clone().expect("mixed pair must fail loud");
    assert!(
        err.contains("cannot compare a PDF with Gerber"),
        "got: {err}"
    );
    assert_eq!(app.new_label, "new", "on-screen labels untouched");
    assert_eq!(
        app.src_new.as_ref().map(|s| s.label()),
        Some("new"),
        "the rejected PDF must not replace the stored source"
    );
    assert!(
        matches!(app.src_new, Some(LoadedSource::Board(_))),
        "stored source agrees with the diff on screen"
    );

    // The next successful load on the other side diffs against the board
    // that is still shown, not the rejected PDF.
    app.set_side(RevSide::Old, board("old2"));
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert_eq!(app.old_label, "old2");
    assert_eq!(app.new_label, "new");
}

/// Two revision folders on disk, each holding one copper layer, for the
/// reload tests (#423).
#[cfg(not(target_arch = "wasm32"))]
fn reload_fixture(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("etchy-reload-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (old, new) = (root.join("rev-a"), root.join("rev-b"));
    for d in [&old, &new] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("board-F_Cu.gtl"), MIN_GERBER).unwrap();
    }
    (root, old, new)
}

/// [`MIN_GERBER`] with a bigger pad: a real change on the same board.
const GROWN_GERBER: &[u8] = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.2*%\nD10*\nX0Y0D03*\nM02*\n";

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reload_rediffs_and_keeps_the_view() {
    use super::{RevSide, SourceOrigin, ViewApp};
    let (root, old, new) = reload_fixture("keep");
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.load_side_path(RevSide::Old, &old);
    app.load_side_path(RevSide::New, &new);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert_eq!(app.origin_new, Some(SourceOrigin::Path(new.clone())));
    assert!(!app.diff.layers[0].is_changed());

    // The user has framed something and hidden the layer.
    app.cam.fitted = true;
    app.cam.center = [123.0, 456.0];
    app.cam.scale = 0.5;
    app.visible_layers[0] = false;

    std::fs::write(new.join("board-F_Cu.gtl"), GROWN_GERBER).unwrap();
    app.reload_sides(false, true, 10.0);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert!(app.diff.layers[0].is_changed(), "the re-export was diffed");
    assert_eq!(app.cam.center, [123.0, 456.0], "camera kept");
    assert_eq!(app.cam.scale, 0.5);
    assert!(!app.visible_layers[0], "visibility kept");
    let (note, at) = app.reload_note.clone().expect("a reload says so");
    assert!(note.contains("after a file change"), "got: {note}");
    assert!(!note.contains("reset"), "same layers, view kept: {note}");
    assert_eq!(at, 10.0);
    std::fs::remove_dir_all(&root).ok();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reload_with_a_new_layer_resets_the_view_and_says_so() {
    use super::{RevSide, ViewApp};
    let (root, old, new) = reload_fixture("reset");
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.load_side_path(RevSide::Old, &old);
    app.load_side_path(RevSide::New, &new);
    app.cam.fitted = true;
    app.cam.center = [123.0, 456.0];

    std::fs::write(new.join("board-B_Cu.gbl"), MIN_GERBER).unwrap();
    app.reload_sides(false, true, 1.0);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert_eq!(app.diff.layers.len(), 2);
    assert!(!app.cam.fitted, "a different stack re-fits");
    let (note, _) = app.reload_note.clone().unwrap();
    assert!(note.contains("view was reset"), "got: {note}");
    std::fs::remove_dir_all(&root).ok();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn failed_reload_keeps_the_previous_result_on_screen() {
    use super::{LoadedSource, RevSide, ViewApp};
    let (root, old, new) = reload_fixture("fail");
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.load_side_path(RevSide::Old, &old);
    app.load_side_path(RevSide::New, &new);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);

    // The new side becomes a PDF-vs-Gerber pair: reading works, diffing
    // fails, and the board pair must stay on screen and in the sources.
    let new_pdf = root.join("rev-b.pdf");
    std::fs::write(&new_pdf, b"%PDF-1.7").unwrap();
    app.origin_new = Some(super::SourceOrigin::Path(new_pdf));
    app.reload_sides(false, true, 1.0);
    let err = app.load_error.clone().expect("a failed reload fails loud");
    assert!(err.contains("reload after a file change"), "got: {err}");
    assert!(err.contains("previous result is still shown"), "got: {err}");
    assert!(matches!(app.src_new, Some(LoadedSource::Board(_))));
    assert_eq!(app.diff.layers.len(), 1);
    assert!(app.reload_note.is_none());

    // A read failure (the folder is gone) is reported the same way.
    app.load_error = None;
    app.origin_new = Some(super::SourceOrigin::Path(root.join("missing")));
    app.reload_sides(false, true, 2.0);
    let err = app.load_error.clone().expect("a failed read fails loud");
    assert!(err.contains("reload after a file change"), "got: {err}");
    assert!(matches!(app.src_new, Some(LoadedSource::Board(_))));
    std::fs::remove_dir_all(&root).ok();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn drop_origins_follow_the_drop_shape() {
    use super::{drop_origins, DroppedOrigins, SourceOrigin};
    let (root, old, new) = reload_fixture("shape");
    match drop_origins(&[new.clone(), old.clone()]) {
        DroppedOrigins::Pair { old: o, new: n } => {
            assert_eq!(o, SourceOrigin::Path(old.clone()), "old = first by name");
            assert_eq!(n, SourceOrigin::Path(new.clone()));
        }
        DroppedOrigins::One(_) => panic!("two folders are a pair"),
    }
    match drop_origins(std::slice::from_ref(&old)) {
        DroppedOrigins::One(o) => assert_eq!(o, SourceOrigin::Path(old.clone())),
        DroppedOrigins::Pair { .. } => panic!("one folder is one side"),
    }
    let loose = vec![old.join("board-F_Cu.gtl"), new.join("board-F_Cu.gtl")];
    match drop_origins(&loose) {
        DroppedOrigins::One(o) => {
            assert_eq!(o, SourceOrigin::Files(loose.clone()));
            assert_eq!(o.roots(), loose);
        }
        DroppedOrigins::Pair { .. } => panic!("loose files are one set"),
    }
    std::fs::remove_dir_all(&root).ok();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn watchers_follow_the_toggle_and_the_loaded_sides() {
    use super::{RevSide, ViewApp};
    let (root, old, new) = reload_fixture("toggle");
    let ctx = egui::Context::default();
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.sync_watchers(&ctx);
    assert!(app.watch_old.is_none() && app.watch_new.is_none());
    app.load_side_path(RevSide::Old, &old);
    app.load_side_path(RevSide::New, &new);
    app.sync_watchers(&ctx);
    assert_eq!(
        app.watch_old.as_ref().unwrap().roots(),
        std::slice::from_ref(&old)
    );
    assert_eq!(
        app.watch_new.as_ref().unwrap().roots(),
        std::slice::from_ref(&new)
    );
    app.watch_inputs = false;
    app.sync_watchers(&ctx);
    assert!(app.watch_old.is_none() && app.watch_new.is_none());
    std::fs::remove_dir_all(&root).ok();
}

/// A re-export that lands after the load read the files but before the
/// first frame starts the watcher is still picked up: the baseline is the
/// snapshot taken at load time, not when the watcher starts.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_change_between_load_and_watcher_start_still_reloads() {
    use super::{RevSide, ViewApp};
    let (root, old, new) = reload_fixture("early");
    let ctx = egui::Context::default();
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.load_side_path(RevSide::Old, &old);
    app.load_side_path(RevSide::New, &new);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert!(app.baseline_new.is_some(), "the load records its snapshot");

    std::fs::write(new.join("board-F_Cu.gtl"), GROWN_GERBER).unwrap();
    app.sync_watchers(&ctx);
    assert!(app.baseline_new.is_none(), "the watcher took the snapshot");
    let watcher = app.watch_new.as_ref().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut fired = false;
    while std::time::Instant::now() < deadline {
        if watcher.take_change() {
            fired = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(fired, "the early re-export must trigger a reload");
    assert!(
        !app.watch_old.as_ref().unwrap().take_change(),
        "the untouched side stays quiet"
    );
    std::fs::remove_dir_all(&root).ok();
}

/// Reloading the one loaded side on the welcome screen (camera never
/// fitted, layers unchanged) must not claim the view was reset.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_reload_of_one_side_on_the_welcome_screen_is_not_a_reset() {
    use super::{RevSide, ViewApp};
    let (root, _old, new) = reload_fixture("welcome");
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.load_side_path(RevSide::New, &new);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert!(!app.cam.fitted, "nothing has been framed yet");

    std::fs::write(new.join("board-F_Cu.gtl"), GROWN_GERBER).unwrap();
    app.reload_sides(false, true, 3.0);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    let (note, _) = app.reload_note.clone().expect("a reload says so");
    assert!(note.contains("after a file change"), "got: {note}");
    assert!(!note.contains("reset"), "nothing was reset: {note}");
    std::fs::remove_dir_all(&root).ok();
}

/// A one-layer Gerber set for the single-set tests (#466).
fn single_board(label: &str, warnings: Vec<String>) -> super::LoadedSource {
    let (board, fmt, _) =
        crate::loader::board_from_bytes(vec![("board-F_Cu.gtl".to_string(), MIN_GERBER.to_vec())])
            .unwrap();
    super::LoadedSource::Board(super::LoadedBoard {
        kicad: None,
        label: label.into(),
        board,
        fmt,
        warnings,
        native: None,
    })
}

#[test]
fn cli_args_pick_welcome_single_pair_or_usage() {
    // #466: 0 args is the opening window, 1 a single set, 2 a diff; any
    // other count, or a lone flag, prints the usage text.
    use super::{parse_cli_args, CliArgs};
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(parse_cli_args(&args(&[])), CliArgs::Picker);
    assert_eq!(
        parse_cli_args(&args(&["gerbers"])),
        CliArgs::Single("gerbers".into())
    );
    assert_eq!(
        parse_cli_args(&args(&["old", "new"])),
        CliArgs::Pair("old".into(), "new".into())
    );
    assert_eq!(parse_cli_args(&args(&["a", "b", "c"])), CliArgs::Usage);
    assert_eq!(parse_cli_args(&args(&["--help"])), CliArgs::Usage);
    assert!(super::CLI_USAGE.contains("<dir|zip>"));
    assert!(super::CLI_USAGE.contains("<old> <new>"));
}

#[test]
fn single_set_view_has_no_changes_and_keeps_load_warnings() {
    // #466: a single set shows every layer unchanged, with its load
    // notices surfaced unprefixed (there is no old/new side to name).
    let src = single_board("gerbers", vec!["x.drl: skipped".into()]);
    let view = super::single_from_source(&src).unwrap();
    assert!(!view.report.any_changes());
    assert!(view
        .layers
        .iter()
        .all(|l| l.added.is_empty() && l.removed.is_empty()));
    assert_eq!(view.report.warnings[..1], ["x.drl: skipped"]);
}

#[test]
fn single_set_of_a_pdf_fails_loud() {
    let pdf = super::LoadedSource::Pdf(super::LoadedPdf {
        label: "sch.pdf".into(),
        bytes: b"%PDF-1.7".to_vec(),
    });
    let err = match super::single_from_source(&pdf) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a lone PDF has no single-set view"),
    };
    assert!(err.contains("open two of them"), "got: {err}");
}

#[test]
fn adopt_single_enters_the_single_set_view() {
    use super::{Mode, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    let src = single_board("gerbers", Vec::new());
    let view = super::single_from_source(&src).unwrap();
    app.adopt_single(view, src);
    assert!(app.single_set);
    assert_eq!(app.mode, Mode::New, "drawn as the board, no diff colours");
    assert!(app.src_old.is_none());
    assert_eq!(app.src_new.as_ref().map(|s| s.label()), Some("gerbers"));
    assert_eq!(app.new_label, "gerbers");
    assert!(!app.diff.layers.is_empty(), "not the opening window");
}

#[test]
fn opening_an_old_revision_turns_a_single_set_into_a_diff() {
    // #466: a second set (drop or Open › Old) becomes a normal diff.
    use super::{Mode, RevSide, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    let src = single_board("new", Vec::new());
    app.adopt_single(super::single_from_source(&src).unwrap(), src);
    app.set_side(RevSide::Old, single_board("old", Vec::new()));
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert!(!app.single_set);
    assert_eq!(app.mode, Mode::Overlay);
    assert_eq!(app.old_label, "old");
    assert_eq!(app.new_label, "new");
}

#[test]
fn a_rejected_second_set_keeps_the_single_set_view() {
    // #466 + #330: a second set that cannot be diffed fails loud and
    // leaves the single set on screen and in the stored sources.
    use super::{LoadedPdf, LoadedSource, Mode, RevSide, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    let src = single_board("gerbers", Vec::new());
    app.adopt_single(super::single_from_source(&src).unwrap(), src);
    app.set_side(
        RevSide::Old,
        LoadedSource::Pdf(LoadedPdf {
            label: "a.pdf".into(),
            bytes: b"%PDF-1.7".to_vec(),
        }),
    );
    assert!(app.load_error.is_some());
    assert!(app.single_set);
    assert_eq!(app.mode, Mode::New);
    assert!(app.src_old.is_none());
}

#[test]
fn replacing_the_single_set_stays_a_single_set() {
    // Open › New revision over a single set swaps the set shown alone.
    use super::{RevSide, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    let src = single_board("first", Vec::new());
    app.adopt_single(super::single_from_source(&src).unwrap(), src);
    app.set_side(RevSide::New, single_board("second", Vec::new()));
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    assert!(app.single_set);
    assert_eq!(app.new_label, "second");
}

#[test]
fn view_alone_shows_the_one_loaded_side() {
    // #466: from the opening window, one loaded set (either side) can be
    // shown on its own; it moves to the new side.
    use super::{RevSide, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    assert!(app.lone_board_source().is_none());
    app.set_side(RevSide::Old, single_board("only", Vec::new()));
    assert!(app.diff.layers.is_empty(), "still the opening window");
    assert!(app.lone_board_source().is_some());
    app.view_alone();
    assert!(app.single_set);
    assert!(app.src_old.is_none());
    assert_eq!(app.src_new.as_ref().map(|s| s.label()), Some("only"));
    assert!(!app.diff.layers.is_empty());
}

#[test]
fn a_failed_pair_drop_restores_the_old_side() {
    // A dropped pair that cannot be diffed must not leave its old half
    // behind in the stored sources (#330).
    use super::{DroppedSources, LoadedPdf, LoadedSource, RevSide, ViewApp};
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    let src = single_board("gerbers", Vec::new());
    app.adopt_single(super::single_from_source(&src).unwrap(), src);
    app.adopt_sources(
        RevSide::Old,
        DroppedSources::Pair {
            old: single_board("old", Vec::new()),
            new: LoadedSource::Pdf(LoadedPdf {
                label: "b.pdf".into(),
                bytes: b"%PDF-1.7".to_vec(),
            }),
        },
    );
    assert!(app.load_error.is_some());
    assert!(app.src_old.is_none());
    assert!(app.single_set);
    assert_eq!(app.src_new.as_ref().map(|s| s.label()), Some("gerbers"));
}

#[test]
fn hidden_note_only_when_something_is_hidden() {
    // TRUST (#178): the noise-filter's hidden count must never be dropped
    // silently. When nothing is hidden there is no chip; when regions are
    // hidden it names the count, and a threshold that hides more than specks.
    assert_eq!(hidden_note(0, 0.0004), None);
    assert_eq!(hidden_note(0, 0.0), None);
    assert_eq!(
        hidden_note(3, 0.0004).as_deref(),
        Some("3 tiny changes hidden")
    );
    assert_eq!(
        hidden_note(1, 0.01).as_deref(),
        Some("1 tiny change hidden")
    );
    // Larger ones are not called tiny.
    assert_eq!(
        hidden_note(2, 0.5).as_deref(),
        Some("2 changes under 0.5 mm² hidden")
    );
}

#[test]
fn single_layer_hint_only_when_one_of_many_shows() {
    // #112: a lone visible layer of several reads as "traces vanished" without
    // a hint. Show it only when exactly one of two-or-more layers is visible.
    assert_eq!(single_layer_hint(1, 13).as_deref(), Some("1 / 13 layers"));
    // Focus 100% must announce its hiding (#224 review, TRUST-1)…
    assert_eq!(
        super::focus_note(1.0, 13, true).as_deref(),
        Some("focus 100% — 12 other layer(s) hidden")
    );
    // …but below 100% the others are still faintly visible (no chip), and a
    // single visible layer has nothing focus-hidden.
    assert_eq!(super::focus_note(0.99, 13, true), None);
    assert_eq!(super::focus_note(1.0, 1, true), None);
    assert_eq!(single_layer_hint(1, 2).as_deref(), Some("1 / 2 layers"));
    // Not a single-of-many situation → no hint (no clutter).
    assert_eq!(single_layer_hint(2, 13), None); // more than one shown
    assert_eq!(single_layer_hint(13, 13), None); // all shown
    assert_eq!(single_layer_hint(1, 1), None); // only one layer exists
    assert_eq!(single_layer_hint(0, 5), None); // none shown
}

#[test]
fn focus_note_counts_others_without_the_selected_layer() {
    // #328: the selected layer's eye can be off. Then it is not among the
    // shown layers, so every shown layer is focus-hidden — the count must
    // not subtract a layer that isn't there, and the chip must explain why
    // an eye-on layer is invisible.
    assert_eq!(
        super::focus_note(1.0, 2, true).as_deref(),
        Some("focus 100% — 1 other layer(s) hidden")
    );
    assert_eq!(
        super::focus_note(1.0, 2, false).as_deref(),
        Some(
            "focus 100% hides the 2 other layer(s); the selected layer's eye is off — press its eye or lower focus"
        )
    );
    // One eye-on layer, selected hidden: previously None (nothing said why
    // the canvas was blank); now the chip appears.
    assert!(super::focus_note(1.0, 1, false).is_some());
    // Nothing shown at all → nothing focus-hidden, no chip.
    assert_eq!(super::focus_note(1.0, 0, false), None);
    // Below 100% the eye-off case still shows the others faintly: no chip.
    assert_eq!(super::focus_note(0.99, 2, false), None);
}

#[test]
fn smooth_rounded_rect_is_a_dense_polygon_inside_the_rect() {
    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(40.0, 34.0));
    let pts = super::smooth_rounded_rect(rect, 11.0, 8);
    // Four corners, seg+1 points each → dense enough to read smooth.
    assert_eq!(pts.len(), 4 * (8 + 1));
    // Every point stays within the rectangle bounds (no overshoot).
    for p in &pts {
        assert!(p.x >= rect.min.x - 1e-3 && p.x <= rect.max.x + 1e-3);
        assert!(p.y >= rect.min.y - 1e-3 && p.y <= rect.max.y + 1e-3);
    }
    // The true rect corner is empty — even the CLOSEST polygon point keeps a
    // clear gap from it (proving the corner is rounded, not square). For a
    // radius-r quarter circle the nearest point sits at the 45° midpoint, a
    // gap of r·(√2−1) ≈ 4.6 px at r=11.
    let near_tl = pts
        .iter()
        .min_by(|a, b| {
            let da = (a.x - rect.min.x).hypot(a.y - rect.min.y);
            let db = (b.x - rect.min.x).hypot(b.y - rect.min.y);
            da.partial_cmp(&db).unwrap()
        })
        .unwrap();
    let gap = (near_tl.x - rect.min.x).hypot(near_tl.y - rect.min.y);
    assert!(gap > 3.0, "corner not rounded: gap {gap}");
    assert!(near_tl.x > rect.min.x + 1.0 && near_tl.y > rect.min.y + 1.0);
    // Radius is clamped to half the shorter side (no self-crossing).
    let clamped = super::smooth_rounded_rect(rect, 1000.0, 4);
    for p in &clamped {
        assert!(p.x >= rect.min.x - 1e-3 && p.x <= rect.max.x + 1e-3);
        assert!(p.y >= rect.min.y - 1e-3 && p.y <= rect.max.y + 1e-3);
    }
}

#[test]
fn display_grid_pitch_keeps_base_when_zoomed_in() {
    // #195: zoomed in, the drawn grid is the snap grid itself — same as today.
    assert_eq!(display_grid_pitch(1.0, 100.0).0, 1.0); // 100 px between lines
    assert_eq!(display_grid_pitch(1.0, 24.0).0, 1.0); // exactly at the threshold
    assert_eq!(display_grid_pitch(0.5, 60.0).0, 0.5);
}

#[test]
fn display_grid_pitch_scales_1_2_5_when_zoomed_out() {
    // #195: zoomed out, the base pitch would be sub-24 px — walk the 1-2-5
    // sequence up from grid_mm until lines are >= 24 px apart, like
    // Altium/KiCad, instead of dropping the grid entirely.
    assert_eq!(display_grid_pitch(1.0, 20.0).0, 2.0); // 1 mm → 20 px; 2 mm → 40 px
    assert_eq!(display_grid_pitch(1.0, 10.0).0, 5.0); // 2 mm → 20 px; 5 mm → 50 px
    assert_eq!(display_grid_pitch(1.0, 1.0).0, 50.0); // ...20 mm → 20 px; 50 → 50 px
    assert_eq!(display_grid_pitch(0.5, 30.0).0, 1.0); // 0.5 mm → 15 px; 1 mm → 30 px
}

#[test]
fn display_grid_pitch_survives_extreme_zoom() {
    // Deep zoom-out crosses several x10 decades and must stay finite — the
    // grid never vanishes and the loop never spins forever.
    assert_eq!(display_grid_pitch(1.0, 0.1).0, 500.0); // 200 mm → 20 px; 500 → 50
    let p = display_grid_pitch(1.0, 1e-12).0;
    assert!(p.is_finite() && p * 1e-12 >= 24.0);
    // Absurdly tiny px-per-mm still terminates with a finite pitch.
    let p = display_grid_pitch(1.0, f64::MIN_POSITIVE).0;
    assert!(p.is_finite());
    // Degenerate inputs fall back to the base pitch (caller guards them).
    assert_eq!(display_grid_pitch(0.0, 100.0), (0.0, None));
    assert_eq!(display_grid_pitch(1.0, 0.0), (1.0, None));
    assert_eq!(display_grid_pitch(1.0, f64::NAN), (1.0, None));
}

#[test]
fn display_grid_pitch_reports_the_minor_step() {
    // #195: when the drawn pitch was scaled up, the previous 1-2-5 step is the
    // fainter minor grid; at the base pitch there is nothing below the snap
    // grid to show.
    assert_eq!(display_grid_pitch(1.0, 100.0), (1.0, None));
    assert_eq!(display_grid_pitch(1.0, 20.0), (2.0, Some(1.0)));
    assert_eq!(display_grid_pitch(1.0, 10.0), (5.0, Some(2.0)));
    assert_eq!(display_grid_pitch(1.0, 1.0), (50.0, Some(20.0)));
}

#[test]
fn coord_readout_flags_grid_snap() {
    // MED (#178): snapped coords quantize to the grid, so the readout must say
    // so — otherwise 3 decimals on a 1 mm-grid value reads as false precision.
    assert_eq!(format_coord_mm(12.5, -3.25, false), "12.500, -3.250 mm");
    assert_eq!(
        format_coord_mm(12.0, -3.0, true),
        "12.000, -3.000 mm · grid"
    );
}

#[test]
fn derive_label_borrows_parent_for_generic_rev_dirs() {
    use std::path::Path;
    // A bare rev-word basename ("old"/"new") is meaningless alone → prefix the
    // parent directory so web and native present the same board name (#177).
    assert_eq!(
        derive_label(Path::new("gerbers/Mad_RP2040/old")),
        "Mad_RP2040 old"
    );
    assert_eq!(
        derive_label(Path::new("gerbers/Mad_RP2040/new")),
        "Mad_RP2040 new"
    );
    // Plain version basenames borrow the parent too — this is how the web demo
    // seeds "Mad_RP2040 v0.0.0"/"v0.0.1", matching the native derivation.
    assert_eq!(
        derive_label(Path::new("Mad_RP2040/v0.0.0")),
        "Mad_RP2040 v0.0.0"
    );
    assert_eq!(
        derive_label(Path::new("Mad_RP2040/v0.0.1")),
        "Mad_RP2040 v0.0.1"
    );
    // Other generic markers.
    assert_eq!(derive_label(Path::new("board/before")), "board before");
    assert_eq!(derive_label(Path::new("board/A")), "board A");
}

#[test]
fn derive_label_keeps_meaningful_basenames() {
    use std::path::Path;
    // A meaningful basename stands on its own — no parent prefix.
    assert_eq!(
        derive_label(Path::new("gerbers/Mad_RP2040_v1")),
        "Mad_RP2040_v1"
    );
    assert_eq!(derive_label(Path::new("some/where/RevB_fab")), "RevB_fab");
    // A generic basename with a generic (or absent) parent stays as-is rather
    // than producing "new new" or borrowing nothing useful.
    assert_eq!(derive_label(Path::new("old/new")), "new");
    assert_eq!(derive_label(Path::new("new")), "new");
    // Empty path → sentinel, never a panic.
    assert_eq!(derive_label(Path::new("")), "?");
}

#[test]
fn derive_label_drops_the_zip_extension() {
    use std::path::Path;
    // A zip reads the same as the folder it was made from (#329).
    assert_eq!(derive_label(Path::new("boards/RevB_fab.zip")), "RevB_fab");
    assert_eq!(derive_label(Path::new("RevB_fab.ZIP")), "RevB_fab");
    assert_eq!(
        derive_label(Path::new("Mad_RP2040/old.zip")),
        "Mad_RP2040 old"
    );
    // Only the zip extension goes; a bare ".zip" is not emptied.
    assert_eq!(derive_label(Path::new("sch.pdf")), "sch.pdf");
    assert_eq!(derive_label(Path::new(".zip")), ".zip");
}

#[test]
fn loose_files_label_uses_the_shared_prefix_or_first_stem() {
    use super::loose_files_label;
    assert_eq!(
        loose_files_label(["Mad_RP2040-F_Cu.gtl", "Mad_RP2040-B_Cu.gbl"]),
        "Mad_RP2040"
    );
    assert_eq!(loose_files_label(["board.gtl", "board.gbl"]), "board");
    // No useful shared prefix → the first stem in name order, whatever
    // order the files arrived in.
    assert_eq!(loose_files_label(["top.gtl", "bottom.gbl"]), "bottom");
    assert_eq!(loose_files_label(["F_Cu.gbr"]), "F_Cu");
    // A multi-byte character (a lossy name) must not split mid-char.
    assert_eq!(
        loose_files_label(["b\u{FFFD}rd-F_Cu.gtl", "b\u{FFFD}rd-B_Cu.gbl"]),
        "b\u{FFFD}rd"
    );
    assert_eq!(loose_files_label(std::iter::empty()), "?");
}

// #331: a browser can't take a dropped folder, so the web copy must not
// offer one; native keeps the folder hint.
#[test]
fn web_drop_hints_never_offer_a_folder() {
    use super::{open_menu_drop_hint, opening::picker_drop_hint, WEB_FOLDER_DROP_ERROR};
    for web_hint in [picker_drop_hint(true), open_menu_drop_hint(true)] {
        assert!(!web_hint.contains(" a folder "), "web copy: {web_hint}");
        assert!(
            web_hint.contains(".zip"),
            "web copy names the zip: {web_hint}"
        );
    }
    assert!(picker_drop_hint(false).contains("a folder"));
    assert!(open_menu_drop_hint(false).contains("a folder"));
    assert!(WEB_FOLDER_DROP_ERROR.contains("zip the fab pack"));
}

// #329: two different web-loaded packs must not share one label.
#[test]
fn different_web_packs_get_different_labels() {
    use super::LoadedSource;
    let label = |files: Vec<(String, Vec<u8>)>| match one(files).unwrap() {
        LoadedSource::Board(b) => b.label,
        _ => panic!("gerber layers must stay on the board path"),
    };
    let a = label(vec![
        ("RevA-F_Cu.gtl".into(), MIN_GERBER.to_vec()),
        ("RevA-B_Cu.gbl".into(), MIN_GERBER.to_vec()),
    ]);
    let b = label(vec![
        ("RevB-F_Cu.gtl".into(), MIN_GERBER.to_vec()),
        ("RevB-B_Cu.gbl".into(), MIN_GERBER.to_vec()),
    ]);
    assert_eq!((a.as_str(), b.as_str()), ("RevA", "RevB"));
    let za = label(vec![("RevA.zip".into(), zip_pack("a-F_Cu.gtl"))]);
    let zb = label(vec![("RevB.zip".into(), zip_pack("a-F_Cu.gtl"))]);
    assert_eq!((za.as_str(), zb.as_str()), ("RevA", "RevB"));
}

// #329 native: a dropped folder is labelled like a CLI argument, so a
// generic rev folder borrows its parent name.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropped_folder_label_matches_cli_args() {
    use super::{load_dropped_paths, DroppedSources};
    let root = std::env::temp_dir().join(format!("etchy-drop-label-{}", std::process::id()));
    let dir = root.join("Mad_RP2040").join("old");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("board-F_Cu.gtl"), MIN_GERBER).unwrap();
    let res = load_dropped_paths(std::slice::from_ref(&dir), &super::ReadHow::default());
    std::fs::remove_dir_all(&root).ok();
    match res.unwrap() {
        DroppedSources::One(src) => {
            assert_eq!(src.label(), derive_label(&dir));
            assert_eq!(src.label(), "Mad_RP2040 old");
        }
        DroppedSources::Pair { .. } => panic!("one folder is one source"),
    }
}

#[test]
fn version_like_detects_plain_versions_only() {
    assert!(is_version_like("v1"));
    assert!(is_version_like("v0.0.1"));
    assert!(is_version_like("1.0"));
    assert!(is_version_like("2"));
    // Not versions: a leading letter (other than the v prefix), or trailing text.
    assert!(!is_version_like("rev1"));
    assert!(!is_version_like("v1a"));
    assert!(!is_version_like("board"));
    assert!(!is_version_like(""));
    assert!(!is_version_like("v"));
}

// Manual perf bench for the per-frame mesh build (#80), worst case = everything
// on-screen, nothing culled. Ignored in CI (timing is machine-dependent).
// Run: cargo test --release -p etchy-gui bench_transform_cache -- --ignored --nocapture
fn dense_cache(total_tris: usize) -> super::TessCache {
    let per_item = 20usize;
    let n_items = (total_tris / per_item).max(1);
    let board = 50_000_000i64; // 50 mm
    let cols = (n_items as f64).sqrt().ceil() as i64;
    let cell = (board / cols).max(1);
    let mut items = Vec::with_capacity(n_items);
    for i in 0..n_items {
        let cx = (i as i64 % cols) * cell;
        let cy = (i as i64 / cols) * cell;
        let tris: Vec<[super::Pt; 3]> = (0..per_item)
            .map(|k| {
                let o = k as i64 * 800;
                [
                    super::Pt::new(cx + o, cy),
                    super::Pt::new(cx + o + 4000, cy),
                    super::Pt::new(cx + o, cy + 4000),
                ]
            })
            .collect();
        let role = match i % 3 {
            0 => super::Role::Base,
            1 => super::Role::Added,
            _ => super::Role::Removed,
        };
        let s = 1_000_000i64; // 1 mm feature → passes LOD (not culled)
        items.push(super::CachedItem {
            role,
            side: super::Side::Full,
            layer_index: 0,
            tris,
            bbox: [cx, cy, cx + s, cy + s],
            extent_nm: s,
            area_nm2: (s as f64) * (s as f64),
        });
    }
    super::TessCache {
        key: super::GeomKey {
            visible: vec![0],
            mode: Mode::Overlay,
            base_on: true,
            outline_effective: false,
        },
        items,
    }
}

/// Where the time goes on a real pair: loading, comparing, building the
/// triangles for every layer, and one frame of panning. The demo pair unless
/// `ETCHY_BENCH_OLD` and `ETCHY_BENCH_NEW` name another.
#[test]
#[ignore = "manual speed test; run with --release -- --ignored --nocapture bench_real_pair"]
fn bench_real_pair() {
    use std::time::Instant;
    let side = |var: &str, demo: &str| {
        std::env::var_os(var).map_or_else(
            || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(demo),
            std::path::PathBuf::from,
        )
    };
    let old = side("ETCHY_BENCH_OLD", "assets/demo/old");
    let new = side("ETCHY_BENCH_NEW", "assets/demo/new");
    // Best of five: the least disturbed run.
    fn best<T>(name: &str, mut f: impl FnMut() -> T) -> T {
        let mut out = None;
        let mut ms = f64::MAX;
        for _ in 0..5 {
            let t = Instant::now();
            out = Some(f());
            ms = ms.min(t.elapsed().as_secs_f64() * 1e3);
        }
        println!("{name:<24} {ms:>9.2} ms");
        out.unwrap()
    }
    let load = |p: &std::path::Path| {
        super::load_source_any(p, String::new(), &super::ReadHow::default()).unwrap()
    };
    let o = best("load old", || load(&old));
    let n = best("load new", || load(&new));
    let diff = match best("compare", || {
        super::compute_diff(&o, &n, 200.0, None).unwrap()
    }) {
        super::ComputedDiff::Board(d, _) => d,
        _ => panic!("needs a Gerber pair"),
    };
    let all: Vec<usize> = (0..diff.layers.len()).collect();
    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1140.0, 760.0));
    for (name, visible) in [("one layer", &all[..1]), ("all layers", &all[..])] {
        let key = super::build_geom_key(visible, super::Mode::Overlay, 0.4, false, None);
        let cache = best(&format!("triangles, {name}"), || {
            super::build_cache(&diff, &key, None)
        });
        let tris: usize = cache.items.iter().map(|i| i.tris.len()).sum();
        let mut cam = super::Camera::default();
        super::fit(&mut cam, super::board_bbox(&diff.layers).unwrap(), rect);
        for (zoom, scale) in [("fit", 1.0), ("4x", 4.0)] {
            let mut cam = cam.clone();
            cam.scale *= scale;
            best(&format!("frame, {name}, {zoom}"), || {
                super::transform_cache(
                    &cache,
                    &cam,
                    rect,
                    0.4,
                    0,
                    |_| super::C_COPPER,
                    super::C_CANVAS,
                    super::C_ADDED,
                    super::C_REMOVED,
                    0.0,
                    false,
                    0.25,
                )
            });
        }
        println!("  {tris} triangles");
    }
}

#[test]
#[ignore = "manual perf bench (#80); run with --ignored --nocapture"]
fn bench_transform_cache_scaling() {
    use std::time::Instant;
    let rect = egui::Rect::from_min_size(egui::pos2(260.0, 130.0), egui::vec2(1140.0, 760.0));
    for &target in &[50_000usize, 150_000, 300_000, 500_000] {
        let cache = dense_cache(target);
        let real: usize = cache.items.iter().map(|it| it.tris.len()).sum();
        let mut cam = super::Camera::default();
        super::fit(&mut cam, [0, 0, 50_000_000, 50_000_000], rect);
        let frames = 60u32;
        let mut sink = 0usize;
        let t = Instant::now();
        for f in 0..frames {
            cam.center[0] += f as f64 * 1000.0; // simulate a pan
            let (shapes, _h) = super::transform_cache(
                &cache,
                &cam,
                rect,
                BASE_OPACITY_FAINT,
                0,
                |_| super::C_BASE,
                egui::Color32::BLACK,
                super::C_ADDED,
                super::C_REMOVED,
                0.0,
                false, // skip_base: CPU path draws everything in this bench
                0.25,  // focus (#224)
            );
            sink += shapes.len();
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!("BENCH transform_cache: {real} tris -> {ms:.2} ms/frame (sink={sink})");
    }
}

#[test]
fn distance_mm_is_a_3_4_5_triangle() {
    // World coords are nm. A 3 mm / 4 mm leg pair → 5 mm hypotenuse.
    let mm = etchy_core::NM_PER_MM as f64;
    let a = [0.0, 0.0];
    let b = [3.0 * mm, 4.0 * mm];
    assert!((distance_mm(a, b) - 5.0).abs() < 1e-9, "3-4-5 → 5 mm");
    // Symmetric, and zero for a point on itself.
    assert!((distance_mm(b, a) - 5.0).abs() < 1e-9);
    assert_eq!(distance_mm(a, a), 0.0);
}

#[test]
fn measure_components_axis_aligned_diagonal_and_negative() {
    use super::measure_components;
    let mm = etchy_core::NM_PER_MM as f64;
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // Axis-aligned: +X is 0°, +Y (up, world y-up) is 90°.
    let (dx, dy, ang) = measure_components([0.0, 0.0], [10.0 * mm, 0.0]);
    assert!(close(dx, 10.0) && close(dy, 0.0) && close(ang, 0.0));
    let (dx, dy, ang) = measure_components([0.0, 0.0], [0.0, 5.0 * mm]);
    assert!(close(dx, 0.0) && close(dy, 5.0) && close(ang, 90.0));
    // Diagonal: equal legs → 45°.
    let (dx, dy, ang) = measure_components([1.0 * mm, 1.0 * mm], [3.0 * mm, 3.0 * mm]);
    assert!(close(dx, 2.0) && close(dy, 2.0) && close(ang, 45.0));
    // Negative directions: the angle keeps a→b's direction (signed range,
    // (-180, 180]) — left is 180, down is -90, down-left is -135.
    let (dx, dy, ang) = measure_components([10.0 * mm, 0.0], [0.0, 0.0]);
    assert!(close(dx, -10.0) && close(dy, 0.0) && close(ang, 180.0));
    let (dx, dy, ang) = measure_components([0.0, 5.0 * mm], [0.0, 0.0]);
    assert!(close(dx, 0.0) && close(dy, -5.0) && close(ang, -90.0));
    let (_, _, ang) = measure_components([0.0, 0.0], [-mm, -mm]);
    assert!(close(ang, -135.0));
    // Degenerate zero-length measurement: no NaN, angle reads 0.
    let (dx, dy, ang) = measure_components([2.0 * mm, 2.0 * mm], [2.0 * mm, 2.0 * mm]);
    assert!(close(dx, 0.0) && close(dy, 0.0) && close(ang, 0.0));
}

#[test]
fn format_components_matches_distance_formatting() {
    use super::{format_components, Unit};
    // dX/dY ride format_distance, so they carry the unit's precision; the
    // angle is one decimal of signed degrees.
    assert_eq!(
        format_components(2.0, -3.0, -56.3099324, Unit::Mm),
        "dX 2.000 mm · dY -3.000 mm · -56.3°"
    );
    assert_eq!(
        format_components(25.4, 0.0, 0.0, Unit::Inch),
        "dX 1.0000 in · dY 0.0000 in · 0.0°"
    );
    assert_eq!(
        format_components(25.4, 25.4, 45.0, Unit::Mil),
        "dX 1000.0 mil · dY 1000.0 mil · 45.0°"
    );
}

#[test]
fn chrome_dark_and_light_differ() {
    use super::{chrome, Theme, C_CANVAS, C_SURFACE};
    let d = chrome(Theme::Dark);
    assert_eq!(d.canvas, C_CANVAS);
    assert_eq!(d.surface, C_SURFACE);
    assert_ne!(d.canvas, d.surface); // chrome reads distinct from the board
    let l = chrome(Theme::Light);
    let lum = |c: egui::Color32| c.r() as u16 + c.g() as u16 + c.b() as u16;
    assert!(lum(l.canvas) > lum(d.canvas)); // light canvas is lighter
    assert!(lum(l.text) < lum(l.canvas)); // dark ink on a light board
}

#[test]
fn base_display_color_dims_toward_canvas() {
    use super::{C_CANVAS, C_COPPER};
    // Opacity 0 shows the canvas (base off); 1 shows the pure layer colour. The
    // old faint/strong stops (0.4/0.8) still order the same, and both are opaque
    // so unchanged copper isn't black.
    assert_eq!(base_display_color(C_COPPER, C_CANVAS, 0.0), C_CANVAS);
    assert_eq!(base_display_color(C_COPPER, C_CANVAS, 1.0), C_COPPER);
    // Values outside 0..=1 are clamped, never a wrap/overflow.
    assert_eq!(base_display_color(C_COPPER, C_CANVAS, -0.5), C_CANVAS);
    assert_eq!(base_display_color(C_COPPER, C_CANVAS, 1.5), C_COPPER);
    let faint = base_display_color(C_COPPER, C_CANVAS, BASE_OPACITY_FAINT);
    let strong = base_display_color(C_COPPER, C_CANVAS, BASE_OPACITY_STRONG);
    assert!(strong.r() > faint.r());
    assert!(faint.r() > C_CANVAS.r()); // even faint is visibly above the black canvas
    assert_eq!(strong.a(), 255); // opaque
}

#[test]
fn geom_key_tracks_selection_inputs_only() {
    let base = build_geom_key(&[0], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1));
    // base 0.4 vs 0.8 is a colour, not geometry -> same key (no rebuild)
    assert_eq!(
        base,
        build_geom_key(&[0], Mode::Overlay, BASE_OPACITY_STRONG, true, Some(1))
    );
    // base opacity 0 flips base_on -> different key (the base mesh joins/leaves the draw)
    assert_ne!(
        base,
        build_geom_key(&[0], Mode::Overlay, 0.0, true, Some(1))
    );
    // visible set / mode changes -> different key
    assert_ne!(
        base,
        build_geom_key(&[2], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1))
    );
    assert_ne!(
        base,
        build_geom_key(&[0], Mode::Old, BASE_OPACITY_FAINT, true, Some(1))
    );
    // With multiple layers shown, the outline still draws (it's enabled and
    // exists), so a visible-set change is what flips the key.
    assert_ne!(
        base,
        build_geom_key(&[0, 1], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1))
    );
}

#[test]
fn geom_cache_dirty_on_none_or_change() {
    let k = build_geom_key(&[0], Mode::Overlay, BASE_OPACITY_FAINT, false, None);
    assert!(geom_cache_dirty(None, &k));
    assert!(!geom_cache_dirty(Some(&k), &k));
    let k2 = build_geom_key(&[2], Mode::Overlay, BASE_OPACITY_FAINT, false, None);
    assert!(geom_cache_dirty(Some(&k), &k2));
}

#[test]
fn region_screen_px_scales_extent() {
    assert_eq!(region_screen_px(1000, 0.5), 500.0);
    assert_eq!(region_screen_px(0, 2.0), 0.0);
}

#[test]
fn marker_quad_is_a_fixed_size_square() {
    use super::push_screen_quad;
    use egui::{pos2, Color32};
    let mut mesh = egui::epaint::Mesh::default();
    push_screen_quad(&mut mesh, pos2(10.0, 20.0), 4.0, Color32::RED);
    // Two triangles, four shared corners centred on `at`, side = px.
    assert_eq!(mesh.indices.len(), 6);
    assert_eq!(mesh.vertices.len(), 4);
    let xs: Vec<f32> = mesh.vertices.iter().map(|v| v.pos.x).collect();
    let ys: Vec<f32> = mesh.vertices.iter().map(|v| v.pos.y).collect();
    assert_eq!(xs.iter().cloned().fold(f32::MAX, f32::min), 8.0);
    assert_eq!(xs.iter().cloned().fold(f32::MIN, f32::max), 12.0);
    assert_eq!(ys.iter().cloned().fold(f32::MAX, f32::min), 18.0);
    assert_eq!(ys.iter().cloned().fold(f32::MIN, f32::max), 22.0);
}

#[test]
fn feature_thickness_is_area_over_extent() {
    use super::feature_thickness_nm;
    // 1000 x 100 rect: area 100000, extent 1000 -> thickness ~100
    assert_eq!(feature_thickness_nm(100_000.0, 1000), 100);
    // a long thin crescent (10000 x 10): same area, extent 10000 -> thickness ~10,
    // so LOD treats it as THIN (it fades) rather than as a big feature by extent.
    assert_eq!(feature_thickness_nm(100_000.0, 10_000), 10);
    assert_eq!(feature_thickness_nm(5.0, 0), 0); // guard
}

#[test]
fn split_rects_halves_with_a_divider() {
    use super::{clamp_split_frac, split_rects};
    use egui::{pos2, Rect};
    let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
    let (l, rr, div) = split_rects(r, 0.5, 0.0);
    assert_eq!(div, 50.0);
    assert_eq!(l.left(), 0.0);
    assert_eq!(l.right(), 50.0);
    assert_eq!(rr.left(), 50.0);
    assert_eq!(rr.right(), 100.0);
    // frac is clamped so a side never vanishes
    assert_eq!(clamp_split_frac(0.0), 0.1);
    assert_eq!(clamp_split_frac(1.0), 0.9);
    assert_eq!(clamp_split_frac(0.5), 0.5);
}

#[test]
fn input_rect_uses_the_sub_rect_under_the_cursor_in_split() {
    use super::{input_rect, screen_to_world, split_rects, Camera};
    use egui::{pos2, vec2, Rect};
    let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
    let (lr, rr, div_x) = split_rects(full, 0.5, 6.0);
    // Every non-Split mode maps through the full canvas rect, whatever the x.
    assert_eq!(input_rect(Mode::Overlay, full, 50.0), full);
    assert_eq!(input_rect(Mode::Old, full, 350.0), full);
    assert_eq!(input_rect(Mode::New, full, 200.0), full);
    // Swipe is a curtain over ONE board through the full rect — not per-side.
    assert_eq!(input_rect(Mode::Swipe, full, 350.0), full);
    // Split routes to the half the pointer is inside — the SAME sub-rect the
    // renderer drew that half through (#242).
    assert_eq!(input_rect(Mode::Split, full, div_x - 10.0), lr);
    assert_eq!(input_rect(Mode::Split, full, div_x + 10.0), rr);

    // Trust property (#242): in Split, a pointer at the RIGHT half's centre must
    // resolve to the world point the renderer drew there (the camera centre),
    // NOT the offset world point the old full-rect mapping produced.
    let cam = Camera {
        center: [1_000_000.0, 2_000_000.0],
        scale: 1e-4,
        fit_scale: 1e-4,
        fitted: true,
    };
    let ptr = rr.center();
    let good = screen_to_world(&cam, ptr, input_rect(Mode::Split, full, ptr.x));
    assert!(
        (good[0] - cam.center[0]).abs() < 1.0 && (good[1] - cam.center[1]).abs() < 1.0,
        "sub-rect mapping puts the sub-rect centre at the camera centre; got {good:?}"
    );
    let wrong = screen_to_world(&cam, ptr, full);
    assert!(
        (wrong[0] - cam.center[0]).abs() > 1.0,
        "the old full-rect mapping is offset from the geometry — the bug this fixes"
    );
}

#[test]
fn clamp_scale_bounds_the_zoom_and_kills_non_finite() {
    use super::{clamp_scale, SCALE_MAX, SCALE_MIN};
    // In-range values pass through untouched.
    assert_eq!(clamp_scale(1e-4), 1e-4);
    // Runaway zoom-out toward 0 is floored, never reaching 0 (the divide-by-~0
    // that NaNs the camera, #248).
    assert_eq!(clamp_scale(0.0), SCALE_MIN);
    assert_eq!(clamp_scale(1e-300), SCALE_MIN);
    assert!(clamp_scale(0.0) > 0.0);
    // Runaway zoom-in toward infinity is capped.
    assert_eq!(clamp_scale(f64::MAX), SCALE_MAX);
    assert_eq!(clamp_scale(1e30), SCALE_MAX);
    // Positive infinity is zoom-in overflow and must saturate at the ceiling;
    // jumping to the floor would invert the zoom and destabilize its anchor
    // correction (#290).
    assert_eq!(clamp_scale(f64::INFINITY), SCALE_MAX);
    // Other non-finite values collapse to the floor, not inf/NaN.
    assert_eq!(clamp_scale(f64::NEG_INFINITY), SCALE_MIN);
    assert_eq!(clamp_scale(f64::NAN), SCALE_MIN);
    // A negative scale is nonsensical (mirrors the view) — floored, never < 0.
    assert!(clamp_scale(-5.0) > 0.0);
}

#[test]
fn skip_base_still_marks_and_culls_the_diff() {
    // #243: when the base is transformed on the GPU (skip_base = true), the DIFF
    // must still run the CPU LOD/marker/noise path — a real sub-pixel diff draws a
    // marker (never silently gone), and genuine noise is culled and counted. This
    // guards the invariant the GPU restriction relies on.
    use super::{
        transform_cache, CachedItem, Camera, GeomKey, Role, Side, TessCache, C_ADDED, C_BASE,
        C_REMOVED,
    };
    use egui::{pos2, vec2, Color32, Rect};
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0));
    // Zoomed far out: a µm-scale feature is sub-pixel on screen.
    let cam = Camera {
        center: [0.0, 0.0],
        scale: 1e-6,
        fit_scale: 1e-6,
        fitted: true,
    };
    let tri = |s: i64| {
        vec![[
            super::Pt::new(0, 0),
            super::Pt::new(s, 0),
            super::Pt::new(0, s),
        ]]
    };
    // A large base plane that WOULD draw — must be skipped (GPU draws it).
    let base = CachedItem {
        role: Role::Base,
        side: Side::Full,
        layer_index: 0,
        tris: tri(10_000_000),
        bbox: [0, 0, 10_000_000, 10_000_000],
        extent_nm: 10_000_000,
        area_nm2: 1e14,
    };
    // A real, sub-pixel diff region well above any noise floor.
    let s = 4000i64;
    let diff = CachedItem {
        role: Role::Added,
        side: Side::Full,
        layer_index: 0,
        tris: tri(s),
        bbox: [0, 0, s, s],
        extent_nm: s,
        area_nm2: (s as f64) * (s as f64),
    };
    let cache = TessCache {
        key: GeomKey {
            visible: vec![0],
            mode: Mode::Overlay,
            base_on: true,
            outline_effective: false,
        },
        items: vec![base, diff],
    };
    let (shapes, hidden) = transform_cache(
        &cache,
        &cam,
        rect,
        BASE_OPACITY_FAINT,
        0,
        |_| C_BASE,
        Color32::BLACK,
        C_ADDED,
        C_REMOVED,
        0.0,  // min_area: nothing is noise here
        true, // skip_base: GPU drew the base this frame
        0.0,
    );
    assert!(
        !shapes.is_empty(),
        "a real sub-pixel diff must still surface (marker) even with the base on the GPU"
    );
    assert_eq!(hidden, 0, "a real diff above the noise floor is not hidden");

    // Now make the SAME region genuine noise (min-area above its area): it culls
    // and is counted, never a silent miss.
    let big_min = (s as f64) * (s as f64) * 4.0;
    let (_shapes2, hidden2) = transform_cache(
        &cache,
        &cam,
        rect,
        BASE_OPACITY_FAINT,
        0,
        |_| C_BASE,
        Color32::BLACK,
        C_ADDED,
        C_REMOVED,
        big_min,
        true,
        0.0,
    );
    assert_eq!(
        hidden2, 1,
        "sub-min-area diff is culled AND counted as hidden"
    );
}

#[cfg(feature = "gpu-transform")]
#[test]
fn gpu_uploads_base_geometry_only() {
    // #243: the GPU base-transform path carries ONLY the dense base geometry.
    // The diff (added/removed) and the outline stay on the CPU transform_cache
    // path so a sub-pixel real diff keeps its marker floor + noise cull — the
    // silent-miss class #156 closed must not reopen on the GPU path.
    use super::{gpu_uploads_role, Role};
    assert!(gpu_uploads_role(Role::Base));
    assert!(!gpu_uploads_role(Role::Added));
    assert!(!gpu_uploads_role(Role::Removed));
    assert!(!gpu_uploads_role(Role::Outline));
}

#[test]
fn export_filter_note_explains_the_view_disagreement() {
    use super::export_filter_note;
    // Filter off: nothing to explain, no note.
    assert_eq!(export_filter_note(0.0), None);
    // Filter on: a note naming the threshold, stating the export keeps ALL
    // regions (the safe direction) so SVG/CSV numbers are explainable vs the
    // Overlay view (#245/#91).
    let note = export_filter_note(0.0004).expect("a note when the filter is active");
    assert!(note.contains("0.0004"), "names the mm² threshold: {note}");
    assert!(
        note.to_lowercase().contains("all diff regions"),
        "states the export includes all diff regions: {note}"
    );
}

#[test]
fn filtered_export_keeps_csv_header_first_and_writes_separate_notes() {
    use super::ViewApp;
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.min_area_mm2 = 0.0004;

    let files = app.build_export(false);
    let csv = files
        .iter()
        .find(|file| file.name == "areas.csv")
        .expect("areas.csv is always exported");
    let csv = std::str::from_utf8(&csv.content).expect("CSV is UTF-8");
    assert_eq!(
        csv.lines().next(),
        Some("layer,old_copper_mm2,new_copper_mm2,added_mm2,removed_mm2")
    );

    let notes = files
        .iter()
        .find(|file| file.name == "export-notes.txt")
        .expect("active filter writes separate metadata");
    let notes = std::str::from_utf8(&notes.content).expect("notes are UTF-8");
    assert!(notes.contains("0.0004"));
}

#[test]
fn swipe_rects_split_at_the_divider_with_no_gutter() {
    use super::{clamp_swipe_frac, swipe_rects};
    use egui::{pos2, Rect};
    let r = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
    // The two sides meet exactly at the divider — no gutter, one wipe line.
    let (l, rr, div) = swipe_rects(r, 0.25);
    assert_eq!(div, 25.0);
    assert_eq!(l.left(), 0.0);
    assert_eq!(l.right(), 25.0);
    assert_eq!(rr.left(), 25.0);
    assert_eq!(rr.right(), 100.0);
    // The clip rects keep the full canvas height.
    assert_eq!(l.top(), 0.0);
    assert_eq!(l.bottom(), 50.0);
    assert_eq!(rr.top(), 0.0);
    assert_eq!(rr.bottom(), 50.0);
    // frac spans the FULL canvas width (#14): the divider reaches either edge
    // so the user can wipe all the way across; only out-of-range is clamped.
    assert_eq!(clamp_swipe_frac(0.0), 0.0);
    assert_eq!(clamp_swipe_frac(1.0), 1.0);
    assert_eq!(clamp_swipe_frac(0.5), 0.5);
    assert_eq!(clamp_swipe_frac(-0.5), 0.0); // below range → left edge
    assert_eq!(clamp_swipe_frac(1.5), 1.0); // above range → right edge
                                            // A clamped frac drives the divider position too — to the very edges.
    let (_, _, div_lo) = swipe_rects(r, -1.0);
    assert_eq!(div_lo, 0.0);
    let (_, _, div_hi) = swipe_rects(r, 2.0);
    assert_eq!(div_hi, 100.0);
}

#[test]
fn union_bbox_unions_or_passes_through() {
    // board_bbox folds this over every layer so Fit frames the WHOLE board (#8),
    // not just the selected layer's extent.
    use super::union_bbox;
    assert_eq!(
        union_bbox(Some([0, 0, 10, 10]), Some([5, -5, 20, 3])),
        Some([0, -5, 20, 10])
    );
    assert_eq!(union_bbox(Some([1, 2, 3, 4]), None), Some([1, 2, 3, 4]));
    assert_eq!(union_bbox(None, Some([1, 2, 3, 4])), Some([1, 2, 3, 4]));
    assert_eq!(union_bbox(None, None), None);
}

#[test]
fn layer_type_color_is_distinct_per_family() {
    use super::{layer_type_color, Theme, C_CREAM};
    let d = Theme::Dark;
    assert_eq!(layer_type_color(LayerKind::BottomSilk, d), C_CREAM);
    // Copper kinds now default to distinct per-layer colours (#20): top vs
    // bottom differ, and inner coppers are distinct from both and each other.
    assert_ne!(
        layer_type_color(LayerKind::TopCopper, d),
        layer_type_color(LayerKind::BottomCopper, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::InnerCopper(1), d),
        layer_type_color(LayerKind::TopCopper, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::InnerCopper(1), d),
        layer_type_color(LayerKind::BottomCopper, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::InnerCopper(1), d),
        layer_type_color(LayerKind::InnerCopper(2), d)
    );
    // copper kinds are distinct from mask and paste
    assert_ne!(
        layer_type_color(LayerKind::TopMask, d),
        layer_type_color(LayerKind::TopCopper, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::TopMask, d),
        layer_type_color(LayerKind::BottomCopper, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::TopPaste, d),
        layer_type_color(LayerKind::TopMask, d)
    );
    assert_ne!(
        layer_type_color(LayerKind::TopPaste, d),
        layer_type_color(LayerKind::TopCopper, d)
    );
    // light-mode silk is darker than dark-mode silk so it reads on a cream board
    let lum = |c: egui::Color32| c.r() as u16 + c.g() as u16 + c.b() as u16;
    assert!(
        lum(layer_type_color(LayerKind::TopSilk, Theme::Light))
            < lum(layer_type_color(LayerKind::TopSilk, Theme::Dark))
    );
}

#[test]
fn resolve_base_color_prefers_override() {
    use super::{layer_type_color, resolve_base_color, Theme};
    use egui::Color32;
    let d = Theme::Dark;
    // Overrides are keyed by the layer's index, not its kind (#21).
    let ovr = [(0usize, Color32::from_rgb(1, 2, 3))];
    assert_eq!(
        resolve_base_color(0, LayerKind::TopCopper, &ovr, d),
        Color32::from_rgb(1, 2, 3)
    );
    // a different index with the same kind falls back to the per-kind default
    assert_eq!(
        resolve_base_color(1, LayerKind::TopCopper, &ovr, d),
        layer_type_color(LayerKind::TopCopper, d)
    );
    // no override for this index -> the type default
    assert_eq!(
        resolve_base_color(2, LayerKind::TopSilk, &ovr, d),
        layer_type_color(LayerKind::TopSilk, d)
    );
}

#[test]
fn scroll_maps_to_zoom_or_pan_by_modifier() {
    // plain wheel (y) = zoom
    assert!(matches!(
        scroll_to_camera_action(0.0, 10.0, false, false, 0.0015, 1.0),
        CameraAction::Zoom(_)
    ));
    // ctrl = vertical pan, shift = horizontal pan
    assert_eq!(
        scroll_to_camera_action(0.0, 10.0, true, false, 0.0015, 2.0),
        CameraAction::PanY(20.0)
    );
    assert_eq!(
        scroll_to_camera_action(0.0, 10.0, false, true, 0.0015, 2.0),
        CameraAction::PanX(20.0)
    );
    // Shift+wheel arriving on the X axis still pans (the bug we fixed)
    assert_eq!(
        scroll_to_camera_action(8.0, 0.0, false, true, 0.0015, 1.0),
        CameraAction::PanX(8.0)
    );
    // ctrl wins if both held
    assert!(matches!(
        scroll_to_camera_action(0.0, 5.0, true, true, 0.0015, 1.0),
        CameraAction::PanY(_)
    ));
    // no scroll = nothing
    assert_eq!(
        scroll_to_camera_action(0.0, 0.0, false, false, 0.0015, 1.0),
        CameraAction::None
    );
    // Ctrl+wheel that arrives on the X axis (axis-swapped) STILL pans — the bug
    // was the old code discarding it as None because Y was zero.
    assert_eq!(
        scroll_to_camera_action(8.0, 0.0, true, false, 0.0015, 1.0),
        CameraAction::PanY(8.0)
    );
}

#[test]
fn wheel_points_normalises_native_and_web_to_a_close_notch() {
    use super::wheel_points;
    use egui::{vec2, MouseWheelUnit};
    // one native notch (1 line) and one web notch (~100 points) end up close,
    // so a physical notch zooms similarly on both surfaces.
    let native = wheel_points(MouseWheelUnit::Line, vec2(0.0, 1.0), 800.0).y;
    let web = wheel_points(MouseWheelUnit::Point, vec2(0.0, 100.0), 800.0).y;
    let ratio = native / web;
    assert!((0.8..=1.25).contains(&ratio), "ratio {ratio}");
    assert_eq!(
        wheel_points(MouseWheelUnit::Page, vec2(0.0, 1.0), 800.0).y,
        800.0
    );
}

#[test]
fn cycle_base_opacity_rotates_off_faint_strong() {
    // The S key steps the three familiar stops: 0 → faint → strong → 0.
    assert_eq!(cycle_base_opacity(0.0), BASE_OPACITY_FAINT);
    assert_eq!(cycle_base_opacity(BASE_OPACITY_FAINT), BASE_OPACITY_STRONG);
    assert_eq!(cycle_base_opacity(BASE_OPACITY_STRONG), 0.0);
    // An in-between slider value below strong steps up to strong; at/above strong wraps to off.
    assert_eq!(cycle_base_opacity(0.2), BASE_OPACITY_STRONG);
    assert_eq!(cycle_base_opacity(1.0), 0.0);
}

#[test]
fn legacy_base_level_migrates_to_opacity() {
    // Pre-#12 off/faint/strong strings map to the equivalent opacity; unknown
    // values fall back to faint (the old default).
    assert_eq!(legacy_base_opacity("off"), 0.0);
    assert_eq!(legacy_base_opacity("faint"), BASE_OPACITY_FAINT);
    assert_eq!(legacy_base_opacity("strong"), BASE_OPACITY_STRONG);
    assert_eq!(legacy_base_opacity("bogus"), BASE_OPACITY_FAINT);
}

#[test]
fn old_settings_json_migrates_base_level_to_opacity() {
    use super::{Settings, ViewApp};
    // An old persisted blob carries `base_level` as a string and no `base_opacity`.
    // Deserializing fills base_opacity from Default, and apply_settings migrates
    // the legacy string over it.
    let old = r#"{"theme":"dark","base_level":"strong"}"#;
    let s: Settings = serde_json::from_str(old).expect("deserialize old blob");
    assert_eq!(s.base_level.as_deref(), Some("strong"));
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.apply_settings(s);
    assert_eq!(app.base_opacity, BASE_OPACITY_STRONG);
    // A blob with neither field keeps the faint default.
    let bare: Settings = serde_json::from_str("{}").expect("deserialize empty");
    let mut app2 = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app2.apply_settings(bare);
    assert_eq!(app2.base_opacity, BASE_OPACITY_FAINT);
    // Reload on change (#423) is on for configs that predate it.
    assert!(app2.watch_inputs);
}

#[test]
fn settings_without_focus_or_dpi_take_the_defaults_and_ignore_view_mode() {
    use super::{Settings, ViewApp, FOCUS_DEFAULT, PDF_DPI_DEFAULT};
    // A pre-#223/#224 blob has neither field — and may carry a stale
    // view-segment remnant. Both new fields default; the unknown key is
    // ignored, never an error (missing-field-safe migration).
    let old = r#"{"theme":"dark","view_mode":"highlight"}"#;
    let s: Settings = serde_json::from_str(old).expect("old blob with view_mode");
    let mut app = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app.apply_settings(s);
    assert_eq!(app.focus, FOCUS_DEFAULT);
    assert_eq!(app.pdf_dpi, PDF_DPI_DEFAULT);
    // Persisted values round-trip, clamped to sane bounds.
    let s2: Settings = serde_json::from_str(r#"{"focus":0.6,"pdf_dpi":300.0}"#).expect("new blob");
    let mut app2 = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app2.apply_settings(s2);
    assert_eq!(app2.focus, 0.6);
    assert_eq!(app2.pdf_dpi, 300.0);
    let wild: Settings =
        serde_json::from_str(r#"{"focus":7.0,"pdf_dpi":100000.0}"#).expect("wild blob");
    let mut app3 = ViewApp::new(empty_diff(), "x".into(), "y".into());
    app3.apply_settings(wild);
    assert_eq!(app3.focus, 1.0);
    assert_eq!(app3.pdf_dpi, 600.0);
}

/// #223: a PDF pair rendered below the chosen DPI puts the reason in the
/// trust-warning chip; one rendered as asked adds no warning.
#[cfg(feature = "pdf")]
#[test]
fn a_lowered_pdf_dpi_lands_in_the_warnings() {
    use super::ViewApp;
    use crate::pdfview::{build_pdf_view_fitted, multi_page_pdf, test_sized_sheet};
    let strip = multi_page_pdf(&[test_sized_sheet(6000.0, 50.0, 10, 10)]);
    let pv = build_pdf_view_fitted(&strip, &strip, 150.0).expect("fits lower");
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.adopt_pdf(pv, "old".into(), "new".into());
    assert_eq!(app.diff.report.warnings.len(), 1);
    assert!(app.diff.report.warnings[0].contains("98 DPI"));
    let pdf = crate::pdfview::one_square_pdf(10, 10);
    let pv = build_pdf_view_fitted(&pdf, &pdf, 150.0).expect("fits");
    app.adopt_pdf(pv, "old".into(), "new".into());
    assert!(app.diff.report.warnings.is_empty());
}

/// #223 review: changing the DPI re-renders the pair but keeps the page
/// the user was on and the camera (world is nm, so it frames the same
/// spot at any DPI) instead of jumping to the first changed page, refit.
#[cfg(feature = "pdf")]
#[test]
fn a_dpi_change_keeps_the_page_and_camera() {
    use super::{Camera, LoadedPdf, LoadedSource, ViewApp};
    use crate::pdfview::{multi_page_pdf, test_sheet};
    // Both pages change; page 2 changes more, so page 2 sorts first and
    // the user moves to page 1.
    let old = multi_page_pdf(&[test_sheet(10, 10), test_sheet(10, 10)]);
    let new = multi_page_pdf(&[test_sheet(12, 10), test_sheet(60, 60)]);
    let pdf = |label: &str, bytes: &[u8]| {
        Some(LoadedSource::Pdf(LoadedPdf {
            label: label.into(),
            bytes: bytes.to_vec(),
        }))
    };
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.src_old = pdf("old", &old);
    app.src_new = pdf("new", &new);
    app.pdf_dpi = 150.0;
    app.rebuild_diff();
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    let pv = app.pdf.as_ref().expect("pdf view");
    let first = pv.order[0];
    let other = pv.order[1];
    assert_ne!(pv.rows[first].old_page, pv.rows[other].old_page);
    let want_page = pv.rows[other].old_page;
    app.select_pdf_page(other);
    app.cam = Camera {
        center: [1234.0, 5678.0],
        scale: 3e-5,
        fit_scale: 1e-5,
        fitted: true,
    };
    app.set_pdf_dpi(300.0);
    assert!(app.load_error.is_none(), "{:?}", app.load_error);
    let pv = app.pdf.as_ref().expect("pdf view");
    assert_eq!(pv.dpi, 300.0, "re-rendered at the new DPI");
    assert_eq!(pv.rows[pv.selected].old_page, want_page, "same page");
    assert!(app.cam.fitted, "no refit");
    assert_eq!(app.cam.center, [1234.0, 5678.0]);
    assert_eq!(app.cam.scale, 3e-5);
    assert_eq!(app.cam.fit_scale, 1e-5);
}

/// #222 regression: a changed PDF pair yields a non-empty export set — the
/// page overlay PNGs the Export tab writes. An unchanged pair yields none.
#[cfg(feature = "pdf")]
#[test]
fn pdf_export_file_list_is_the_changed_page_pngs() {
    let old = crate::pdfview::one_square_pdf(10, 10);
    let new = crate::pdfview::one_square_pdf(60, 60);
    let pv = crate::pdfview::build_pdf_view(&old, &new, 150.0).expect("view");
    let files = super::build_pdf_export(&pv).expect("export list");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "page-1.png");
    assert!(files[0].content.starts_with(&[0x89, b'P', b'N', b'G']));
    let same = crate::pdfview::build_pdf_view(&old, &old, 150.0).expect("view");
    assert!(super::build_pdf_export(&same).expect("list").is_empty());
    assert!(
        super::pdf_no_overlay_reasons(&pv).is_empty(),
        "a normal pair has an overlay for every page"
    );
}

#[cfg(feature = "pdf")]
#[test]
fn a_resized_sheet_exports_no_png_but_is_named_with_its_reason() {
    // #262: the Export path must neither panic on a page without an overlay
    // nor drop it silently — the tab names it and says why.
    use crate::pdfview::{build_pdf_view, multi_page_pdf, test_sheet, TestSheet};
    let old = multi_page_pdf(&[test_sheet(10, 10), test_sheet(60, 60)]);
    let new = multi_page_pdf(&[
        TestSheet {
            size: (100.0, 200.0),
            square: (10, 10),
        },
        test_sheet(10, 60),
    ]);
    let pv = build_pdf_view(&old, &new, 150.0).expect("a resized sheet still loads");
    let files = super::build_pdf_export(&pv).expect("export list");
    assert_eq!(
        files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["page-2.png"],
        "only the diffable changed page has an overlay PNG"
    );
    let reasons = super::pdf_no_overlay_reasons(&pv);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("page size changed") && reasons[0].contains("208x208"),
        "the reason names the size change: {reasons:?}"
    );
}

#[test]
fn pick_outline_index_finds_the_first_outline_layer() {
    let kinds = [
        LayerKind::TopCopper,
        LayerKind::Outline,
        LayerKind::BottomCopper,
        LayerKind::Outline,
    ];
    assert_eq!(pick_outline_index(kinds.len(), |i| kinds[i]), Some(1));
    let none = [LayerKind::TopCopper, LayerKind::BottomCopper];
    assert_eq!(pick_outline_index(none.len(), |i| none[i]), None);
    assert_eq!(pick_outline_index(0, |_| LayerKind::Outline), None);
}

#[test]
fn warning_label_is_count_aware() {
    use super::warning_label;
    assert_eq!(warning_label(0), "");
    assert_eq!(warning_label(1), "1 warning");
    assert_eq!(warning_label(3), "3 warnings");
}

#[test]
fn warning_phase_auto_hides_after_the_window() {
    let hide = 6.0;
    // collapsed by the user -> chip, regardless of time
    assert_eq!(
        warning_phase(100.0, Some(10.0), false, hide),
        WarningPhase::Chip
    );
    // expanded, not yet stamped -> expanded (caller stamps this frame)
    assert_eq!(
        warning_phase(100.0, None, true, hide),
        WarningPhase::Expanded
    );
    // expanded, just shown -> counting down
    assert_eq!(
        warning_phase(10.0, Some(10.0), true, hide),
        WarningPhase::Counting
    );
    // still within the window -> counting
    assert_eq!(
        warning_phase(15.9, Some(10.0), true, hide),
        WarningPhase::Counting
    );
    // window elapsed -> auto-hidden to chip
    assert_eq!(
        warning_phase(16.0, Some(10.0), true, hide),
        WarningPhase::Chip
    );
    assert_eq!(
        warning_phase(99.0, Some(10.0), true, hide),
        WarningPhase::Chip
    );
    // clock skew (negative elapsed) -> counting, never auto-hide early
    assert_eq!(
        warning_phase(9.0, Some(10.0), true, hide),
        WarningPhase::Counting
    );
}

#[test]
fn short_layer_name_drops_the_group_suffix() {
    // With section headers, the row only needs the position within the group.
    assert_eq!(short_layer_name(LayerKind::TopCopper), "top");
    assert_eq!(short_layer_name(LayerKind::BottomMask), "bottom");
    assert_eq!(short_layer_name(LayerKind::InnerCopper(2)), "inner 2");
    assert_eq!(
        short_layer_name(LayerKind::Drill(etchy_core::DrillKind::Unspecified)),
        "drill"
    );
    assert_eq!(
        short_layer_name(LayerKind::Drill(etchy_core::DrillKind::Plated)),
        "drill (pth)"
    );
    assert_eq!(
        short_layer_name(LayerKind::Drill(etchy_core::DrillKind::NonPlated)),
        "drill (npth)"
    );
    assert_eq!(short_layer_name(LayerKind::Other), "other");
}

#[test]
fn layer_group_maps_kinds_to_sections() {
    assert_eq!(layer_group(LayerKind::TopCopper), LayerGroup::Copper);
    assert_eq!(layer_group(LayerKind::InnerCopper(2)), LayerGroup::Copper);
    assert_eq!(layer_group(LayerKind::BottomMask), LayerGroup::Mask);
    assert_eq!(layer_group(LayerKind::TopSilk), LayerGroup::Silk);
    assert_eq!(layer_group(LayerKind::BottomPaste), LayerGroup::Paste);
    assert_eq!(
        layer_group(LayerKind::Drill(etchy_core::DrillKind::Plated)),
        LayerGroup::Drill
    );
    assert_eq!(layer_group(LayerKind::Outline), LayerGroup::Mechanical);
    assert_eq!(layer_group(LayerKind::Other), LayerGroup::Other);
}

#[test]
fn group_layers_sections_in_order_preserving_input_order() {
    // index -> group; `order` is changed-first.
    let groups_by_idx = [
        LayerGroup::Copper,
        LayerGroup::Silk,
        LayerGroup::Copper,
        LayerGroup::Drill,
    ];
    let order = [2usize, 0, 1, 3]; // changed-first
    let out = group_layers(&order, |i| groups_by_idx[i]);
    // Fixed section order (Copper before Silk before Drill); within Copper the
    // incoming order [2, 0] is preserved; empty sections are omitted.
    assert_eq!(
        out,
        vec![
            (LayerGroup::Copper, vec![2, 0]),
            (LayerGroup::Silk, vec![1]),
            (LayerGroup::Drill, vec![3]),
        ]
    );
}

#[test]
fn step_in_order_wraps_both_ways() {
    // `order` is changed-first (indices into diff.layers), e.g. [3, 0, 2, 1].
    let order = [3usize, 0, 2, 1];
    // forward from the selected value 3 (pos 0) -> 0 (pos 1)
    assert_eq!(step_in_order(&order, 3, 1), 0);
    // forward past the end wraps to the front
    assert_eq!(step_in_order(&order, 1, 1), 3);
    // backward past the front wraps to the back
    assert_eq!(step_in_order(&order, 3, -1), 1);
    // a selected value not present in order starts from the front
    assert_eq!(step_in_order(&order, 99, 1), 0);
    // empty order is a no-op (returns the input)
    assert_eq!(step_in_order(&[], 5, 1), 5);
}

#[test]
fn format_distance_per_unit() {
    use super::{format_distance, Unit};
    // 25.4 mm == 1 inch == 1000 mil — a known conversion.
    assert_eq!(format_distance(25.4, Unit::Mm), "25.400 mm");
    assert_eq!(format_distance(25.4, Unit::Inch), "1.0000 in");
    assert_eq!(format_distance(25.4, Unit::Mil), "1000.0 mil");
    // Zero in every unit.
    assert_eq!(format_distance(0.0, Unit::Mm), "0.000 mm");
    assert_eq!(format_distance(0.0, Unit::Inch), "0.0000 in");
    assert_eq!(format_distance(0.0, Unit::Mil), "0.0 mil");
}

#[test]
fn snap_to_grid_rounds_to_nearest_multiple() {
    use super::snap_to_grid_mm;
    // Nearest multiple of the grid spacing.
    assert_eq!(snap_to_grid_mm(0.6, 0.5), 0.5);
    assert_eq!(snap_to_grid_mm(0.8, 0.5), 1.0);
    assert_eq!(snap_to_grid_mm(2.4, 1.0), 2.0);
    assert_eq!(snap_to_grid_mm(2.5, 1.0), 3.0); // round half up (away from zero)
                                                // Negative coords snap symmetrically.
    assert_eq!(snap_to_grid_mm(-0.6, 0.5), -0.5);
    assert_eq!(snap_to_grid_mm(-0.8, 0.5), -1.0);
    // grid <= 0 leaves the coord unchanged (guard).
    assert_eq!(snap_to_grid_mm(1.234, 0.0), 1.234);
    assert_eq!(snap_to_grid_mm(1.234, -1.0), 1.234);
}

#[test]
fn snap_world_to_grid_snaps_both_axes_in_nm() {
    use super::snap_world_to_grid;
    let mm = etchy_core::NM_PER_MM as f64;
    // 0.6 mm, 2.4 mm in nm; 1 mm grid → 1 mm, 2 mm.
    let snapped = snap_world_to_grid([0.6 * mm, 2.4 * mm], 1.0);
    assert_eq!(snapped, [1.0 * mm, 2.0 * mm]);
    // Half-mm grid, negative axis snaps symmetrically.
    let snapped = snap_world_to_grid([0.8 * mm, -0.6 * mm], 0.5);
    assert_eq!(snapped, [1.0 * mm, -0.5 * mm]);
    // grid <= 0 leaves the point unchanged (passes the guard through).
    let raw = [1.234 * mm, 5.678 * mm];
    assert_eq!(snap_world_to_grid(raw, 0.0), raw);
}

#[test]
fn pans_on_matches_each_preset() {
    use egui::PointerButton::{Middle, Primary, Secondary};
    // Left-drag pans in every preset now (#18) — the swipe-divider drag guards
    // itself separately, so primary is free to pan elsewhere on the canvas.
    // KiCad: primary, middle OR right.
    assert!(pans_on(InputPreset::KiCad, Primary));
    assert!(pans_on(InputPreset::KiCad, Middle));
    assert!(pans_on(InputPreset::KiCad, Secondary));
    // Altium: primary OR right.
    assert!(pans_on(InputPreset::Altium, Primary));
    assert!(!pans_on(InputPreset::Altium, Middle));
    assert!(pans_on(InputPreset::Altium, Secondary));
    // Default preset is Altium (alphabetically first of the supported tools, #55).
    assert_eq!(InputPreset::default(), InputPreset::Altium);
}

#[test]
fn input_preset_serde_round_trips() {
    for p in [InputPreset::KiCad, InputPreset::Altium] {
        let json = serde_json::to_string(&p).expect("serialize");
        let back: InputPreset = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(p, back);
    }
    // Unknown / legacy strings (incl. the removed "etchy") fall back to the
    // default, never error.
    assert_eq!(
        serde_json::from_str::<InputPreset>("\"etchy\"").expect("deserialize"),
        InputPreset::Altium,
    );
    assert_eq!(
        serde_json::from_str::<InputPreset>("\"bogus\"").expect("deserialize"),
        InputPreset::Altium,
    );
}

#[test]
fn rail_side_serde_round_trips() {
    for s in [RailSide::Left, RailSide::Right] {
        let json = serde_json::to_string(&s).expect("serialize");
        let back: RailSide = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(s, back);
    }
    // Unknown / legacy values fall back to the default (left), never error.
    assert_eq!(
        serde_json::from_str::<RailSide>("\"bogus\"").expect("deserialize"),
        RailSide::Left,
    );
    assert_eq!(RailSide::default(), RailSide::Left);
}

#[test]
fn toggle_panel_opens_switches_and_collapses() {
    // Clicking an inactive tab opens it; clicking the active tab collapses the
    // panel; clicking a different tab switches to it.
    assert_eq!(toggle_panel(None, PanelTab::Layers), Some(PanelTab::Layers));
    assert_eq!(toggle_panel(Some(PanelTab::Layers), PanelTab::Layers), None);
    assert_eq!(
        toggle_panel(Some(PanelTab::Layers), PanelTab::Export),
        Some(PanelTab::Export)
    );
    assert_eq!(
        toggle_panel(Some(PanelTab::Export), PanelTab::Layers),
        Some(PanelTab::Layers)
    );
    // Measure is NOT a tab (#211) — the rail's tab set is Layers + Export.
    let all = [PanelTab::Layers, PanelTab::Objects, PanelTab::Export];
    assert_eq!(PanelTab::ALL, all);
    // The rail's bottom gear drives Settings through the same semantics (#199).
    assert_eq!(
        toggle_panel(Some(PanelTab::Layers), PanelTab::Settings),
        Some(PanelTab::Settings)
    );
    assert_eq!(
        toggle_panel(Some(PanelTab::Settings), PanelTab::Settings),
        None
    );
}

#[test]
fn binding_conflict_blocks_taken_and_reserved_keys() {
    use super::{binding_conflict, HotkeyAction, KeyBinding, Keymap};
    use egui::Key;
    let km = Keymap::default();
    // A key another rebindable action already owns is refused...
    assert!(binding_conflict(&km, HotkeyAction::FitView, KeyBinding::plain(Key::S)).is_some());
    // ...but re-capturing an action's own current binding is fine.
    assert!(binding_conflict(&km, HotkeyAction::CycleBase, KeyBinding::plain(Key::S)).is_none());
    // Fixed plain-key aliases are reserved (O/B/A modes, J/K layer step)...
    for key in [Key::O, Key::B, Key::A, Key::J, Key::K] {
        assert!(
            binding_conflict(&km, HotkeyAction::FitView, KeyBinding::plain(key)).is_some(),
            "plain {key:?} is a fixed alias and must be refused"
        );
    }
    // ...but the same letters WITH a modifier are free (aliases are bare-key).
    assert!(binding_conflict(
        &km,
        HotkeyAction::FitView,
        KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::O
        },
    )
    .is_none());
    // Preset-driven clear/units keys are reserved regardless of the active
    // preset (so switching preset can't create a double-fire, #211 review):
    // Altium Shift+C, Altium Q, and KiCad Ctrl+U are ALL refused for other
    // actions while no custom binding stands them down.
    let shift_c = KeyBinding {
        ctrl: false,
        shift: true,
        alt: false,
        key: Key::C,
    };
    let q = KeyBinding::plain(Key::Q);
    let ctrl_u = KeyBinding {
        ctrl: true,
        shift: false,
        alt: false,
        key: Key::U,
    };
    for b in [shift_c, q, ctrl_u] {
        assert!(
            binding_conflict(&km, HotkeyAction::FitView, b).is_some(),
            "{b:?} is a preset default and must be refused for other actions"
        );
    }
    // Recapturing the units key for Cycle-units itself is fine, and an
    // explicit cycle-units rebind stands the preset reservation down.
    assert!(binding_conflict(&km, HotkeyAction::CycleUnit, q).is_none());
    let mut km2 = km;
    km2.set(HotkeyAction::CycleUnit, KeyBinding::plain(Key::U));
    assert!(binding_conflict(&km2, HotkeyAction::FitView, q).is_none());
    // A genuinely free key binds without complaint.
    assert!(binding_conflict(&km, HotkeyAction::FitView, KeyBinding::plain(Key::T)).is_none());
}

#[test]
fn keymap_defaults_match_the_shipped_bindings() {
    use super::{HotkeyAction, KeyBinding, Keymap};
    use egui::Key;
    let km = Keymap::default();
    assert_eq!(
        km.toggle_measure,
        KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::M
        },
        "measure arms on Ctrl+M (#197)"
    );
    // Clear-measurements follows the #198 preset (Shift+C / Esc) until an
    // explicit rebind overrides it; cycle-units likewise rides the #211
    // preset defaults (Altium Q / KiCad Ctrl+U).
    assert_eq!(km.clear_measure, None);
    assert_eq!(km.cycle_unit, None);
    assert_eq!(km.fit_view, KeyBinding::plain(Key::F));
    assert_eq!(km.cycle_base, KeyBinding::plain(Key::S));
    assert_eq!(km.toggle_grid, KeyBinding::plain(Key::G));
    assert_eq!(km.mode_overlay, KeyBinding::plain(Key::Num1));
    assert_eq!(km.mode_old, KeyBinding::plain(Key::Num2));
    assert_eq!(km.mode_new, KeyBinding::plain(Key::Num3));
    assert_eq!(km.mode_split, KeyBinding::plain(Key::Num4));
    assert_eq!(km.mode_swipe, KeyBinding::plain(Key::Num5));
    // get/set round-trip through the action enum, for every action.
    let mut km = km;
    for (action, _) in HotkeyAction::ALL {
        let b = KeyBinding {
            ctrl: false,
            shift: true,
            alt: false,
            key: Key::X,
        };
        km.set(action, b);
        assert_eq!(km.get(action), Some(b));
    }
}

#[test]
fn format_binding_reads_like_a_shortcut() {
    use super::{format_binding, KeyBinding};
    use egui::Key;
    assert_eq!(
        format_binding(KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::M
        }),
        "Ctrl+M"
    );
    assert_eq!(
        format_binding(KeyBinding {
            ctrl: false,
            shift: true,
            alt: false,
            key: Key::C
        }),
        "Shift+C"
    );
    assert_eq!(format_binding(KeyBinding::plain(Key::S)), "S");
    assert_eq!(format_binding(KeyBinding::plain(Key::Num1)), "1");
    assert_eq!(
        format_binding(KeyBinding {
            ctrl: true,
            shift: true,
            alt: true,
            key: Key::X
        }),
        "Ctrl+Shift+Alt+X"
    );
}

#[test]
fn parse_binding_round_trips_and_rejects_unknown() {
    use super::{format_binding, parse_binding, HotkeyAction, KeyBinding, Keymap};
    use egui::Key;
    // Every shipped default plus a fully-modified combo round-trips.
    let km = Keymap::default();
    let mut all: Vec<KeyBinding> = HotkeyAction::ALL
        .iter()
        .filter_map(|(a, _)| km.get(*a))
        .collect();
    all.push(KeyBinding {
        ctrl: true,
        shift: true,
        alt: true,
        key: Key::Home,
    });
    for b in all {
        assert_eq!(parse_binding(&format_binding(b)), Some(b), "{b:?}");
    }
    // Unknown key names and dangling modifiers are rejected, never guessed.
    assert_eq!(parse_binding("Bogus"), None);
    assert_eq!(parse_binding("Ctrl+"), None);
    assert_eq!(parse_binding(""), None);
}

#[test]
fn keymap_serde_round_trips_and_defaults_missing_fields() {
    use super::{HotkeyAction, KeyBinding, Keymap, Settings};
    use egui::Key;
    let mut km = Keymap::default();
    km.set(
        HotkeyAction::FitView,
        KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Home,
        },
    );
    km.set(
        HotkeyAction::ClearMeasurements,
        KeyBinding {
            ctrl: false,
            shift: true,
            alt: false,
            key: Key::Delete,
        },
    );
    let json = serde_json::to_string(&km).expect("serialize");
    let back: Keymap = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(km, back);
    // A pre-#201 config (no keymap at all) gets the defaults.
    let s: Settings = serde_json::from_str("{}").expect("deserialize empty");
    assert_eq!(s.keymap, Keymap::default());
    // A partial keymap fills the missing fields from the defaults.
    let partial: Keymap =
        serde_json::from_str(r#"{"fit_view":"Ctrl+Home"}"#).expect("deserialize partial");
    assert_eq!(
        partial.fit_view,
        KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::Home
        }
    );
    assert_eq!(partial.toggle_measure, Keymap::default().toggle_measure);
}

#[test]
fn capture_key_binds_next_press_and_esc_cancels() {
    use super::{capture_key, CaptureResult, KeyBinding};
    use egui::Key;
    // Esc cancels the capture — even with modifiers held, it never binds
    // Ctrl+Esc.
    assert_eq!(
        capture_key(Key::Escape, false, false, false),
        CaptureResult::Cancel
    );
    assert_eq!(
        capture_key(Key::Escape, true, true, true),
        CaptureResult::Cancel
    );
    // Any other press becomes the binding, modifiers included.
    assert_eq!(
        capture_key(Key::M, true, false, false),
        CaptureResult::Bind(KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: Key::M
        })
    );
    assert_eq!(
        capture_key(Key::X, false, true, true),
        CaptureResult::Bind(KeyBinding {
            ctrl: false,
            shift: true,
            alt: true,
            key: Key::X
        })
    );
}

#[test]
fn custom_clear_binding_disables_preset_clears() {
    use super::{measure_key_action, MeasureAction, MeasureKey};
    // With an explicit Clear-measurements rebind (#201), the preset defaults
    // stand down: Shift+C under Altium no longer clears the list…
    assert_eq!(
        measure_key_action(
            InputPreset::Altium,
            MeasureKey::ShiftC,
            true,
            false,
            true,
            true
        ),
        MeasureAction::None
    );
    // …and KiCad's Esc skips the list-clear step, going straight to exit.
    assert_eq!(
        measure_key_action(
            InputPreset::KiCad,
            MeasureKey::Escape,
            true,
            false,
            true,
            true
        ),
        MeasureAction::ExitTool
    );
    // The point-clear and exit steps of the Esc cascade are untouched.
    assert_eq!(
        measure_key_action(
            InputPreset::KiCad,
            MeasureKey::Escape,
            true,
            true,
            true,
            true
        ),
        MeasureAction::ClearPoints
    );
    assert_eq!(
        measure_key_action(
            InputPreset::KiCad,
            MeasureKey::Escape,
            false,
            false,
            true,
            true
        ),
        MeasureAction::None
    );
}

#[test]
fn export_file_names_mirror_build_export() {
    // The preview must match `build_export`'s naming exactly: an
    // index-prefixed SVG per chosen layer (so two layers with the same
    // display name don't clobber each other) plus a trailing `areas.csv`.
    let names = vec!["top-copper".to_string(), "inner-copper1".to_string()];
    assert_eq!(
        export_file_names(&names, true),
        vec![
            "00-top-copper.svg".to_string(),
            "01-inner-copper1.svg".to_string(),
            "areas.csv".to_string(),
            "export-notes.txt".to_string(),
        ]
    );

    // No layers (e.g. nothing changed, or none selected) still writes the CSV.
    assert_eq!(export_file_names(&[], false), vec!["areas.csv".to_string()]);

    // Same display name twice → distinct index-prefixed files.
    let dup = vec!["other".to_string(), "other".to_string()];
    assert_eq!(
        export_file_names(&dup, false),
        vec![
            "00-other.svg".to_string(),
            "01-other.svg".to_string(),
            "areas.csv".to_string(),
        ]
    );
}

#[test]
fn settings_serde_round_trips() {
    use super::{color_to_rgba, rgba_to_color, HotkeyAction, KeyBinding, Keymap, Settings};
    use egui::{Color32, Key};
    let mut keymap = Keymap::default();
    keymap.set(
        HotkeyAction::ToggleMeasure,
        KeyBinding {
            ctrl: true,
            shift: true,
            alt: false,
            key: Key::M,
        },
    );
    let s = Settings {
        kicad_path: "/opt/kicad-cli".into(),
        altium_python: "/opt/venv/bin/python".into(),
        theme: Theme::Light,
        base_opacity: BASE_OPACITY_STRONG,
        base_level: None, // legacy migration field; never written, always None after a round trip
        focus: 0.65,
        pdf_dpi: 300.0,
        base_overrides: vec![(0, [1, 2, 3, 4]), (3, [255, 0, 128, 255])],
        min_area_mm2: 0.0123,
        col_added: [10, 20, 30, 255],
        col_removed: [200, 50, 60, 255],
        canvas_dark: [11, 15, 14, 255],
        canvas_light: [244, 241, 232, 255],
        grid_dark: [56, 39, 14, 60],
        grid_light: [138, 102, 34, 70],
        input_preset: InputPreset::KiCad,
        visible_layers: vec![0, 2, 5],
        board_key: Some("top-copper,inner-copper1,inner-copper2,bottom-copper,outline".into()),
        swipe_frac: 0.42,
        rail_side: RailSide::Right,
        keymap,
        watch_inputs: false,
        recent: vec![crate::opening::RecentPair {
            old: "/b/rev1".into(),
            new: "/b/rev2".into(),
        }],
        viewer_size: Some([1280.0, 800.0]),
        viewer_maximized: true,
    };
    let json = serde_json::to_string(&s).expect("serialize");
    let back: Settings = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(s, back);
    // Color32 <-> [u8;4] is a faithful round trip.
    let c = Color32::from_rgba_unmultiplied(56, 39, 14, 60);
    assert_eq!(rgba_to_color(color_to_rgba(c)), c);
}

#[test]
fn measure_escape_clears_then_exits() {
    use super::{measure_key_action, MeasureAction, MeasureKey};
    // In measure mode with an in-progress measurement: first Esc clears the
    // points but stays in measure mode (#50) — same in every preset.
    for p in [InputPreset::Altium, InputPreset::KiCad] {
        assert_eq!(
            measure_key_action(p, MeasureKey::Escape, true, true, false, false),
            MeasureAction::ClearPoints
        );
    }
    // Altium, in measure mode with nothing in progress: Esc exits measure
    // mode — even when the completed list is non-empty (#198: list-clearing
    // Esc is KiCad-only; Altium uses Shift+C).
    assert_eq!(
        measure_key_action(
            InputPreset::Altium,
            MeasureKey::Escape,
            true,
            false,
            true,
            false
        ),
        MeasureAction::ExitTool
    );
    assert_eq!(
        measure_key_action(
            InputPreset::Altium,
            MeasureKey::Escape,
            true,
            false,
            false,
            false
        ),
        MeasureAction::ExitTool
    );
    // Not in measure mode, nothing to clear: Esc is a no-op.
    assert_eq!(
        measure_key_action(
            InputPreset::Altium,
            MeasureKey::Escape,
            false,
            false,
            false,
            false
        ),
        MeasureAction::None
    );
}

#[test]
fn kicad_escape_clears_list_before_exiting() {
    use super::{measure_key_action, MeasureAction, MeasureKey};
    let esc = |mode, pts, list| {
        measure_key_action(
            InputPreset::KiCad,
            MeasureKey::Escape,
            mode,
            pts,
            list,
            false,
        )
    };
    // KiCad (#198): the Esc cascade gains a middle step — in-progress point
    // first, then the completed list, then exit the tool.
    assert_eq!(esc(true, true, true), MeasureAction::ClearPoints);
    assert_eq!(esc(true, false, true), MeasureAction::ClearList);
    assert_eq!(esc(true, false, false), MeasureAction::ExitTool);
    // A leftover list still clears even when the tool is disarmed.
    assert_eq!(esc(false, false, true), MeasureAction::ClearList);
    assert_eq!(esc(false, false, false), MeasureAction::None);
}

#[test]
fn shift_c_clears_list_under_altium_only() {
    use super::{measure_key_action, MeasureAction, MeasureKey};
    // Altium (#198): Shift+C clears the completed list whenever it's
    // non-empty, armed or not; it never touches the in-progress point.
    for (mode, pts) in [(true, true), (true, false), (false, false)] {
        assert_eq!(
            measure_key_action(
                InputPreset::Altium,
                MeasureKey::ShiftC,
                mode,
                pts,
                true,
                false
            ),
            MeasureAction::ClearList
        );
    }
    // Nothing listed: no-op.
    assert_eq!(
        measure_key_action(
            InputPreset::Altium,
            MeasureKey::ShiftC,
            true,
            true,
            false,
            false
        ),
        MeasureAction::None
    );
    // KiCad doesn't bind Shift+C (it clears via Esc).
    assert_eq!(
        measure_key_action(
            InputPreset::KiCad,
            MeasureKey::ShiftC,
            true,
            false,
            true,
            false
        ),
        MeasureAction::None
    );
}

#[test]
fn finish_measurement_carries_both_endpoints() {
    let m = finish_measurement([1.0, 2.0], [3.0, 4.0]);
    assert_eq!(
        m,
        Measurement {
            a: [1.0, 2.0],
            b: [3.0, 4.0]
        }
    );
}

#[test]
fn measure_click_completes_a_pair_then_resets() {
    // Two clicks produce one Measurement and leave the buffer empty, ready for
    // the next pair (#50).
    let mut pts: Vec<[f64; 2]> = Vec::new();
    // First click: stores the point, nothing completed yet.
    assert_eq!(measure_click(&mut pts, [0.0, 0.0]), None);
    assert_eq!(pts, vec![[0.0, 0.0]]);
    // Second click: completes the pair and empties the buffer.
    let done = measure_click(&mut pts, [3_000_000.0, 4_000_000.0]);
    assert_eq!(
        done,
        Some(Measurement {
            a: [0.0, 0.0],
            b: [3_000_000.0, 4_000_000.0],
        })
    );
    assert!(pts.is_empty(), "buffer resets after completing a pair");
    // Third click starts a fresh pair.
    assert_eq!(measure_click(&mut pts, [5.0, 6.0]), None);
    assert_eq!(pts, vec![[5.0, 6.0]]);
}

#[test]
fn preset_unit_binding_matches_each_ecad_tool() {
    use super::{format_binding, KeyBinding};
    use egui::Key;
    // Each preset defaults the units cycle to that tool's own key (#211):
    // Altium's Q, KiCad's Ctrl+U.
    assert_eq!(
        preset_unit_binding(InputPreset::Altium),
        KeyBinding::plain(Key::Q)
    );
    assert_eq!(
        format_binding(preset_unit_binding(InputPreset::KiCad)),
        "Ctrl+U"
    );
}

#[test]
fn unit_binding_prefers_an_explicit_rebind_over_the_preset() {
    use super::{HotkeyAction, KeyBinding, Keymap};
    use egui::Key;
    // Default keymap: the effective binding follows the preset (#211)…
    let km = Keymap::default();
    assert_eq!(
        km.unit_binding(InputPreset::Altium),
        preset_unit_binding(InputPreset::Altium)
    );
    assert_eq!(
        km.unit_binding(InputPreset::KiCad),
        preset_unit_binding(InputPreset::KiCad)
    );
    // …and an explicit rebind overrides it under EVERY preset.
    let mut km = km;
    let custom = KeyBinding {
        ctrl: false,
        shift: true,
        alt: false,
        key: Key::U,
    };
    km.set(HotkeyAction::CycleUnit, custom);
    assert_eq!(km.unit_binding(InputPreset::Altium), custom);
    assert_eq!(km.unit_binding(InputPreset::KiCad), custom);
}

#[test]
fn legacy_cycle_unit_default_yields_the_preset_default() {
    use super::Keymap;
    // A pre-#211 config persisted the fixed default `"cycle_unit":"U"`.
    // The field moved (serde rename), so the stale value is dropped and the
    // preset defaults take over instead of U being read back as an
    // explicit rebind that pins the old key forever.
    let km: Keymap = serde_json::from_str(r#"{"cycle_unit":"U"}"#).expect("deserialize");
    assert_eq!(km.cycle_unit, None);
    // The renamed field round-trips an explicit rebind.
    let mut km = Keymap::default();
    km.set(
        super::HotkeyAction::CycleUnit,
        super::KeyBinding::plain(egui::Key::U),
    );
    let json = serde_json::to_string(&km).expect("serialize");
    assert!(json.contains("cycle_units"), "{json}");
    let back: Keymap = serde_json::from_str(&json).expect("round trip");
    assert_eq!(back, km);
}

#[test]
fn set_measure_mode_disarm_drops_the_point_keeps_the_rulers() {
    // The rail ruler toggle / Ctrl+M route through set_measure_mode (#211):
    // disarming clears only the in-progress point — completed rulers stay
    // drawn on the canvas (they're cleared by key, MEAS-4).
    let mut app = super::ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.set_measure_mode(true);
    assert!(app.measure_mode);
    app.measure_pts.push([0.0, 0.0]);
    app.measurements.push(Measurement {
        a: [0.0, 0.0],
        b: [1.0, 0.0],
    });
    app.set_measure_mode(false);
    assert!(!app.measure_mode);
    assert!(app.measure_pts.is_empty(), "in-progress point is dropped");
    assert_eq!(app.measurements.len(), 1, "completed rulers persist");
}

#[test]
fn canvas_and_grid_colours_are_per_theme() {
    use super::ViewApp;
    use egui::Color32;
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());

    // Defaults differ by theme, so light mode is never a dark canvas (#31).
    app.theme = Theme::Dark;
    let dark_default = app.canvas_color();
    app.theme = Theme::Light;
    let light_default = app.canvas_color();
    assert_ne!(
        dark_default, light_default,
        "light canvas default must differ from dark"
    );

    // Editing the canvas in one theme must not bleed into the other (#31).
    app.theme = Theme::Dark;
    *app.canvas_color_mut() = Color32::from_rgb(1, 2, 3);
    app.theme = Theme::Light;
    assert_eq!(
        app.canvas_color(),
        light_default,
        "light canvas unchanged by a dark-mode edit"
    );
    *app.canvas_color_mut() = Color32::from_rgb(4, 5, 6);
    app.theme = Theme::Dark;
    assert_eq!(
        app.canvas_color(),
        Color32::from_rgb(1, 2, 3),
        "dark canvas kept its own edit"
    );

    // Grid colour is per-theme the same way.
    app.theme = Theme::Dark;
    *app.grid_color_mut() = Color32::from_rgb(7, 8, 9);
    app.theme = Theme::Light;
    assert_ne!(app.grid_color(), Color32::from_rgb(7, 8, 9));
}

#[test]
fn per_theme_colours_round_trip_through_settings() {
    use super::ViewApp;
    use egui::Color32;
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.canvas_dark = Color32::from_rgb(1, 1, 1);
    app.canvas_light = Color32::from_rgb(250, 250, 250);
    app.grid_dark = Color32::from_rgba_unmultiplied(2, 2, 2, 30);
    app.grid_light = Color32::from_rgba_unmultiplied(200, 200, 200, 30);

    let mut fresh = ViewApp::new(empty_diff(), "x".into(), "y".into());
    fresh.apply_settings(app.to_settings());
    assert_eq!(fresh.canvas_dark, app.canvas_dark);
    assert_eq!(fresh.canvas_light, app.canvas_light);
    assert_eq!(fresh.grid_dark, app.grid_dark);
    assert_eq!(fresh.grid_light, app.grid_light);
}

/// A minimal empty diff for constructing a `ViewApp` in tests (no layers).
fn empty_diff() -> super::BoardDiff {
    super::BoardDiff {
        report: etchy_core::DiffReport::new(Vec::new(), Vec::new()),
        layers: Vec::new(),
    }
}

#[test]
fn viewapp_to_settings_and_back_preserves_fields() {
    use super::ViewApp;
    use egui::Color32;
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    app.theme = Theme::Light;
    app.base_opacity = BASE_OPACITY_STRONG;
    app.min_area_mm2 = 0.05;
    app.col_added = Color32::from_rgb(1, 2, 3);
    app.col_removed = Color32::from_rgb(4, 5, 6);
    app.canvas_dark = Color32::from_rgb(7, 8, 9);
    app.grid_dark = Color32::from_rgba_unmultiplied(10, 11, 12, 40);
    app.base_overrides = vec![(0, Color32::from_rgb(20, 21, 22))];
    app.input_preset = InputPreset::Altium;
    app.swipe_frac = 0.37;

    let settings = app.to_settings();
    // A fresh app gets the saved settings applied; every tunable field matches.
    let mut fresh = ViewApp::new(empty_diff(), "x".into(), "y".into());
    fresh.apply_settings(settings);
    assert_eq!(fresh.theme, app.theme);
    assert_eq!(fresh.base_opacity, app.base_opacity);
    assert_eq!(fresh.min_area_mm2, app.min_area_mm2);
    assert_eq!(fresh.col_added, app.col_added);
    assert_eq!(fresh.col_removed, app.col_removed);
    assert_eq!(fresh.canvas_dark, app.canvas_dark);
    assert_eq!(fresh.grid_dark, app.grid_dark);
    assert_eq!(fresh.base_overrides, app.base_overrides);
    assert_eq!(fresh.input_preset, app.input_preset);
    assert_eq!(fresh.swipe_frac, app.swipe_frac);
}

#[test]
fn diff_palette_presets() {
    use super::{DiffPalette, C_ADDED, C_REMOVED};
    // Brand is exactly the default brand green/red (so it doubles as "reset").
    assert_eq!(DiffPalette::Brand.colors(), (C_ADDED, C_REMOVED));
    // The other presets differ from brand and from each other.
    let brand = DiffPalette::Brand.colors();
    let safe = DiffPalette::ColorSafe.colors();
    let hc = DiffPalette::HighContrast.colors();
    assert_ne!(safe, brand);
    assert_ne!(hc, brand);
    assert_ne!(safe, hc);
    // added != removed within each palette (so a diff is always legible).
    for (a, r) in [brand, safe, hc] {
        assert_ne!(a, r);
    }
}

#[test]
fn set_group_visibility_flips_only_the_group() {
    use super::set_group_visibility;
    let mut vis = vec![true, true, true, true];
    // Hide just indices 1 and 3.
    set_group_visibility(&mut vis, &[1, 3], false);
    assert_eq!(vis, vec![true, false, true, false]);
    // Show them again.
    set_group_visibility(&mut vis, &[1, 3], true);
    assert_eq!(vis, vec![true, true, true, true]);
    // Out-of-range indices are ignored (guard against stale group lists).
    set_group_visibility(&mut vis, &[99], false);
    assert_eq!(vis, vec![true, true, true, true]);
}

#[test]
fn focus_alpha_scales_non_selected_layers_only() {
    use super::{focus_alpha, layer_focus_alpha, NO_LAYER};
    // The selected layer always draws at full strength.
    assert_eq!(focus_alpha(0.0, true), 1.0);
    assert_eq!(focus_alpha(0.7, true), 1.0);
    assert_eq!(focus_alpha(1.0, true), 1.0);
    // Non-selected layers render at 1 - focus: 0 = all equal, 1 = only the
    // selected layer visible (#224).
    assert_eq!(focus_alpha(0.0, false), 1.0);
    assert!((focus_alpha(0.25, false) - 0.75).abs() < 1e-6);
    assert_eq!(focus_alpha(1.0, false), 0.0);
    // Out-of-range focus values clamp instead of inverting the effect.
    assert_eq!(focus_alpha(2.0, false), 0.0);
    assert_eq!(focus_alpha(-1.0, false), 1.0);
    // By layer index: the selected index and layer-less items (the outline
    // reference, NO_LAYER) never dim; every other layer follows the focus.
    assert_eq!(layer_focus_alpha(0, 0, 0.8), 1.0);
    assert_eq!(layer_focus_alpha(NO_LAYER, 0, 0.8), 1.0);
    assert!((layer_focus_alpha(1, 0, 0.8) - 0.2).abs() < 1e-6);
}

#[test]
fn group_all_visible_reports_whole_group_state() {
    use super::group_all_visible;
    let vis = vec![true, false, true, true];
    // Group {0,2,3} all visible.
    assert!(group_all_visible(&vis, &[0, 2, 3]));
    // Group {0,1} not all visible (1 is hidden).
    assert!(!group_all_visible(&vis, &[0, 1]));
    // Empty group counts as "all visible" (nothing hidden).
    assert!(group_all_visible(&vis, &[]));
    // Out-of-range index doesn't crash and reads as not-visible.
    assert!(!group_all_visible(&vis, &[99]));
}

#[test]
fn visible_from_changed_shows_only_changed_layers() {
    use super::visible_from_changed;
    // changed flags per layer index.
    let changed = [false, true, false, true];
    assert_eq!(
        visible_from_changed(&changed),
        vec![false, true, false, true]
    );
    // No changed layers -> nothing visible (caller decides whether to keep the
    // selection visible separately).
    assert_eq!(visible_from_changed(&[false, false]), vec![false, false]);
}

#[test]
fn default_visible_shows_the_selected_layer_and_outline() {
    use super::default_visible;
    // On load the selected layer plus the board outline are visible; every other
    // layer is opt-in (#9/#10 perf), and the outline reads as orientation from the
    // start (#157).
    assert_eq!(
        default_visible(4, 2, Some(0)),
        vec![true, false, true, false]
    );
    // No outline layer: just the selected one, as before.
    assert_eq!(default_visible(4, 2, None), vec![false, false, true, false]);
    // Outline == selected: a single true, no double-set panic.
    assert_eq!(default_visible(3, 1, Some(1)), vec![false, true, false]);
    // Out-of-range outline is ignored (only the selected turns on).
    assert_eq!(default_visible(2, 0, Some(9)), vec![true, false]);
    assert_eq!(default_visible(1, 0, None), vec![true]);
    // Empty board / out-of-range selected: no panic, nothing forced on.
    assert_eq!(default_visible(0, 0, None), Vec::<bool>::new());
    assert_eq!(default_visible(3, 9, None), vec![false, false, false]);
}

#[test]
fn restore_visibility_rebuilds_from_indices_guarding_count() {
    use super::restore_visibility;
    // Saved indices {0, 2} over 4 layers.
    assert_eq!(
        restore_visibility(&[0, 2], 4),
        vec![true, false, true, false]
    );
    // Out-of-range saved indices (layer count shrank) are dropped, not panicking.
    assert_eq!(restore_visibility(&[0, 9], 2), vec![true, false]);
    // No saved indices -> all hidden vector of the right length.
    assert_eq!(restore_visibility(&[], 3), vec![false, false, false]);
    // Zero layers -> empty.
    assert_eq!(restore_visibility(&[0, 1], 0), Vec::<bool>::new());
}

#[test]
fn visible_indices_lists_set_bits_in_order() {
    use super::visible_indices;
    assert_eq!(visible_indices(&[true, false, true, true]), vec![0, 2, 3]);
    assert_eq!(visible_indices(&[false, false]), Vec::<usize>::new());
    assert_eq!(visible_indices(&[]), Vec::<usize>::new());
}

#[test]
fn geom_key_tracks_the_visible_set() {
    let base = build_geom_key(&[0, 2], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1));
    // Same visible set + same other inputs -> equal (no rebuild).
    assert_eq!(
        base,
        build_geom_key(&[0, 2], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1))
    );
    // A different visible set -> different key (the merged mesh changes).
    assert_ne!(
        base,
        build_geom_key(&[0], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1))
    );
    assert_ne!(
        base,
        build_geom_key(&[0, 2, 3], Mode::Overlay, BASE_OPACITY_FAINT, true, Some(1))
    );
    // base-off and mode still flip the key.
    assert_ne!(
        base,
        build_geom_key(&[0, 2], Mode::Overlay, 0.0, true, Some(1))
    );
    assert_ne!(
        base,
        build_geom_key(&[0, 2], Mode::Old, BASE_OPACITY_FAINT, true, Some(1))
    );
}

#[test]
fn viewapp_visibility_round_trips_through_settings() {
    use super::ViewApp;
    let mut app = ViewApp::new(empty_diff(), "old".into(), "new".into());
    // Pretend a 4-layer board: drive the visible set directly.
    app.visible_layers = vec![true, false, true, false];
    let settings = app.to_settings();
    assert_eq!(settings.visible_layers, vec![0, 2]);
    let mut fresh = ViewApp::new(empty_diff(), "x".into(), "y".into());
    fresh.visible_layers = vec![false, false, false, false];
    fresh.apply_settings(settings);
    assert_eq!(fresh.visible_layers, vec![true, false, true, false]);
}

/// A board diff with the given layer stack and no geometry, for the per-board
/// settings tests (#327). `ViewApp::new` only reads `layers`.
fn diff_with_kinds(kinds: &[LayerKind]) -> super::BoardDiff {
    use etchy_core::{LayerChange, LayerStatus, LayerView, PolygonSet};
    let layers = kinds
        .iter()
        .map(|&kind| LayerView {
            kind,
            label_old: None,
            label_new: None,
            status: LayerStatus::Unchanged,
            old: std::sync::Arc::new(PolygonSet::default()),
            new: std::sync::Arc::new(PolygonSet::default()),
            added: PolygonSet::default(),
            removed: PolygonSet::default(),
            change: LayerChange::default(),
        })
        .collect();
    super::BoardDiff {
        report: etchy_core::DiffReport::new(Vec::new(), Vec::new()),
        layers,
    }
}

/// The six-layer board from the #327 report: the user hides everything but
/// inner-3 (index 5).
const BOARD_X: [LayerKind; 7] = [
    LayerKind::TopCopper,
    LayerKind::Outline,
    LayerKind::InnerCopper(1),
    LayerKind::InnerCopper(2),
    LayerKind::BottomCopper,
    LayerKind::InnerCopper(3),
    LayerKind::TopMask,
];

/// A different, four-layer board: index 5 does not exist and index 2 is a
/// different layer kind.
const BOARD_Y: [LayerKind; 4] = [
    LayerKind::TopCopper,
    LayerKind::BottomCopper,
    LayerKind::Outline,
    LayerKind::TopSilk,
];

#[test]
fn board_key_is_the_ordered_layer_tags() {
    use super::board_key;
    assert_eq!(
        board_key(&diff_with_kinds(&BOARD_Y)),
        "top-copper,bottom-copper,outline,top-silk"
    );
    // Inner index and drill plating are part of the identity; order matters.
    assert_eq!(
        board_key(&diff_with_kinds(&[
            LayerKind::InnerCopper(2),
            LayerKind::Drill(etchy_core::DrillKind::Plated),
        ])),
        "inner-copper2,drill-pth"
    );
    assert_ne!(
        board_key(&diff_with_kinds(&[
            LayerKind::TopCopper,
            LayerKind::Outline
        ])),
        board_key(&diff_with_kinds(&[
            LayerKind::Outline,
            LayerKind::TopCopper
        ]))
    );
    assert_eq!(board_key(&empty_diff()), "");
}

#[test]
fn settings_from_another_board_fall_back_to_the_defaults() {
    use super::{default_visible, ViewApp};
    use egui::Color32;
    // Board X: hide everything but inner-3 (index 5), recolour index 2.
    let mut x = ViewApp::new(diff_with_kinds(&BOARD_X), "old".into(), "new".into());
    x.visible_layers = vec![false, false, false, false, false, true, false];
    x.base_overrides = vec![(2, Color32::from_rgb(20, 21, 22))];
    x.theme = Theme::Light;
    let settings = x.to_settings();
    assert_eq!(settings.visible_layers, vec![5]);
    assert_eq!(
        settings.board_key.as_deref(),
        Some(super::board_key(&x.diff).as_str())
    );

    // Launch on board Y: neither per-index field is restored, so the canvas
    // shows the on-load default (selected + outline) instead of nothing, and
    // index 2 does not inherit X's colour.
    let mut y = ViewApp::new(diff_with_kinds(&BOARD_Y), "a".into(), "b".into());
    y.apply_settings(settings);
    assert_eq!(
        y.visible_layers,
        default_visible(BOARD_Y.len(), y.selected, y.outline)
    );
    assert!(y.visible_layers.iter().any(|&v| v), "some layer is visible");
    assert!(y.base_overrides.is_empty());
    // The board-independent preferences still apply.
    assert_eq!(y.theme, Theme::Light);
}

#[test]
fn settings_from_the_same_stack_are_restored() {
    use super::ViewApp;
    use egui::Color32;
    let mut x = ViewApp::new(diff_with_kinds(&BOARD_X), "old".into(), "new".into());
    x.visible_layers = vec![false, false, false, false, false, true, false];
    x.base_overrides = vec![(2, Color32::from_rgb(20, 21, 22))];
    let settings = x.to_settings();

    // A different revision pair of the same board has the same layer stack.
    let mut again = ViewApp::new(diff_with_kinds(&BOARD_X), "r3".into(), "r4".into());
    again.apply_settings(settings);
    assert_eq!(again.visible_layers, x.visible_layers);
    assert_eq!(again.base_overrides, x.base_overrides);
}

#[test]
fn settings_without_board_key_load_and_restore_nothing_per_board() {
    use super::{default_visible, Settings, ViewApp};
    // A pre-#327 config has no `board_key`: it still deserialises, and its
    // per-index fields are treated as belonging to an unknown board.
    let old = r#"{"theme":"light","visible_layers":[5],"base_overrides":[[2,[1,2,3,255]]]}"#;
    let s: Settings = serde_json::from_str(old).expect("deserialize pre-#327 blob");
    assert_eq!(s.board_key, None);
    assert_eq!(s.visible_layers, vec![5]);
    let mut app = ViewApp::new(diff_with_kinds(&BOARD_Y), "a".into(), "b".into());
    app.apply_settings(s);
    assert_eq!(
        app.visible_layers,
        default_visible(BOARD_Y.len(), app.selected, app.outline)
    );
    assert!(app.base_overrides.is_empty());
    assert_eq!(app.theme, Theme::Light);
}

/// #323: in Overlay the cache must hold EVERY visible layer's base before ANY
/// layer's diff. The old per-layer interleave (base, removed, added, next layer)
/// let a later layer's opaque base paint over an earlier layer's diff triangles
/// and hide a real change.
#[test]
fn overlay_cache_puts_every_base_before_every_diff() {
    use std::sync::Arc;
    let square = |x0: i64, y0: i64, s: i64| -> etchy_core::Shape {
        vec![vec![
            super::Pt::new(x0, y0),
            super::Pt::new(x0 + s, y0),
            super::Pt::new(x0 + s, y0 + s),
            super::Pt::new(x0, y0 + s),
        ]]
    };
    let set = |x0: i64, y0: i64| super::PolygonSet::new(vec![square(x0, y0, 1_000_000)]);
    // Two changed layers, each with base geometry AND diff geometry.
    let layer = |kind: etchy_core::LayerKind, x0: i64| super::LayerView {
        kind,
        label_old: None,
        label_new: None,
        status: super::LayerStatus::Changed,
        old: Arc::new(set(x0, 0)),
        new: Arc::new(set(x0, 0)),
        added: set(x0, 2_000_000),
        removed: set(x0, 4_000_000),
        change: etchy_core::LayerChange::default(),
    };
    let diff = super::BoardDiff {
        report: etchy_core::DiffReport::new(Vec::new(), Vec::new()),
        layers: vec![
            layer(etchy_core::LayerKind::TopCopper, 0),
            layer(etchy_core::LayerKind::BottomCopper, 10_000_000),
        ],
    };
    let key = super::GeomKey {
        visible: vec![0, 1],
        mode: Mode::Overlay,
        base_on: true,
        outline_effective: false,
    };
    let cache = super::build_cache(&diff, &key, None);
    let roles: Vec<super::Role> = cache.items.iter().map(|it| it.role).collect();
    let last_base = roles
        .iter()
        .rposition(|r| *r == super::Role::Base)
        .expect("both layers push a base item");
    let first_diff = roles
        .iter()
        .position(|r| matches!(r, super::Role::Added | super::Role::Removed))
        .expect("both layers push diff items");
    assert!(
        last_base < first_diff,
        "a base item follows a diff item: layer N's opaque base would cover layer N-1's diff"
    );
    // Both layers contribute both kinds, so the ordering claim is not vacuous.
    let bases: Vec<usize> = cache
        .items
        .iter()
        .filter(|it| it.role == super::Role::Base)
        .map(|it| it.layer_index)
        .collect();
    let diffs: Vec<usize> = cache
        .items
        .iter()
        .filter(|it| it.role != super::Role::Base)
        .map(|it| it.layer_index)
        .collect();
    assert_eq!(bases, vec![0, 1]);
    assert_eq!(diffs, vec![0, 0, 1, 1]);
}

/// #324: base opacity is Overlay-only. At 0% (`S` twice) Old/New/Split/Swipe
/// must still triangulate and draw the base board at full colour — otherwise
/// the canvas goes blank silently (Old/New) or the "no geometry in this view"
/// hint fires over a board that has geometry (Split/Swipe).
#[test]
fn base_opacity_zero_only_hides_base_in_overlay() {
    use std::sync::Arc;
    assert_eq!(super::effective_base_opacity(Mode::Overlay, 0.0), 0.0);
    assert_eq!(
        super::effective_base_opacity(Mode::Overlay, BASE_OPACITY_FAINT),
        BASE_OPACITY_FAINT
    );
    let sq = vec![vec![
        super::Pt::new(0, 0),
        super::Pt::new(1_000_000, 0),
        super::Pt::new(1_000_000, 1_000_000),
        super::Pt::new(0, 1_000_000),
    ]];
    let set = || super::PolygonSet::new(vec![sq.clone()]);
    let diff = super::BoardDiff {
        report: etchy_core::DiffReport::new(Vec::new(), Vec::new()),
        layers: vec![super::LayerView {
            kind: etchy_core::LayerKind::TopCopper,
            label_old: None,
            label_new: None,
            status: super::LayerStatus::Unchanged,
            old: Arc::new(set()),
            new: Arc::new(set()),
            added: super::PolygonSet::new(Vec::new()),
            removed: super::PolygonSet::new(Vec::new()),
            change: etchy_core::LayerChange::default(),
        }],
    };
    for mode in [Mode::Old, Mode::New, Mode::Split, Mode::Swipe] {
        for t in [0.0, BASE_OPACITY_FAINT, BASE_OPACITY_STRONG] {
            assert_eq!(
                super::effective_base_opacity(mode, t),
                1.0,
                "{mode:?} @ {t}"
            );
            // Full visibility → the layer colour itself, never the canvas.
            assert_eq!(
                base_display_color(
                    super::C_COPPER,
                    super::C_CANVAS,
                    super::effective_base_opacity(mode, t)
                ),
                super::C_COPPER
            );
        }
        let key = build_geom_key(&[0], mode, 0.0, false, None);
        assert!(key.base_on, "{mode:?}: base must stay on at 0% opacity");
        let cache = super::build_cache(&diff, &key, None);
        assert!(
            cache.items.iter().any(|it| it.role == super::Role::Base),
            "{mode:?}: base geometry dropped at 0% opacity"
        );
    }
    // Overlay at 0% genuinely hides the base: an unchanged layer has nothing
    // to draw, so "no geometry in this view" is the honest message there.
    let key = build_geom_key(&[0], Mode::Overlay, 0.0, false, None);
    assert!(!key.base_on);
    assert!(super::build_cache(&diff, &key, None).items.is_empty());
}
