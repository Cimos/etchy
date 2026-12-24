//! Loading a board, with a stand-in for `kicad-cli` that misbehaves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;
use std::{env, fs};

use etchy_convert::{
    board_files, compare_designs, load_board, match_drills, BoardOptions, Cancel, ConvertError,
    FillCheck, NativeBoard, Tool,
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

/// Every kind of item that etchy looks for in the plots.
const BOARD: &str = r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0")
  (layers (0 "F.Cu" signal "Top") (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal)
    (5 "F.SilkS" user "F.Silkscreen") (1 "F.Mask" user) (25 "Edge.Cuts" user) (35 "F.Fab" user))
  (net 0 "") (net 1 "GND")
  (gr_line (start 0 0) (end 30 0) (layer "Edge.Cuts"))
  (gr_line (start 1 1) (end 2 1) (layer "F.Fab"))
  (segment (start 5 5) (end 6.5 5) (width 0.2) (layer "In1.Cu") (net 1))
  (via (at 7 5) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 1))
  (via blind (at 8 5) (size 0.6) (drill 0.25) (layers "F.Cu" "In1.Cu") (net 1))
  (footprint "a" (layer "F.Cu") (at 10 10 90)
    (model "x.step")
    (pad "1" smd rect (at 1 0 90) (size 1 1) (layers "F.Cu" "F.Mask"))
    (pad "" np_thru_hole circle (at 0 0) (size 2 2) (drill 2) (layers "*.Cu" "*.Mask")))
  (zone (net 1) (net_name "GND") (layer "In2.Cu") (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9)))
    (filled_polygon (layer "In2.Cu") (pts (xy 0.5 0.1) (xy 8.5 0.1) (xy 8.5 8))))
)"#;

fn gerber(function: &str, points: &[(f64, f64)]) -> String {
    let mut out = format!("%TF.FileFunction,{function}*%\n%FSLAX46Y46*%\n%MOMM*%\n");
    out.push_str("%ADD10C,0.2*%\nD10*\n");
    for (x, y) in points {
        let nm = |mm: f64| (mm * 1e6).round() as i64;
        out.push_str(&format!("X{}Y{}D03*\n", nm(*x), nm(-*y)));
    }
    out + "M02*\n"
}

fn drill(size: &str, holes: usize) -> String {
    let holes = "X1.0Y-1.0\n".repeat(holes);
    format!("M48\nFMAT,2\nMETRIC\nT1C{size}\n%\nG90\nG05\nT1\n{holes}M30\n")
}

struct Bench {
    folder: tempfile::TempDir,
}

/// The plan of a KiCad that does its work.
const PLOT: &str = "plots PLOTS\nlog LOG";

impl Bench {
    fn new() -> Self {
        let bench = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        for folder in ["design", "plots/gerbers", "plots/drill"] {
            fs::create_dir_all(bench.path(folder)).unwrap();
        }
        bench.write("design/main.kicad_pcb", BOARD);
        let (via, blind) = ((7.0, 5.0), (8.0, 5.0));
        let pad = (10.0, 9.0);
        for (name, text) in [
            ("F_Cu.gtl", gerber("Copper,L1,Top", &[via, blind, pad])),
            (
                "In1_Cu.g1",
                gerber("Copper,L2,Inr", &[via, blind, (5.0, 5.0)]),
            ),
            ("In2_Cu.g2", gerber("Copper,L3,Inr", &[via, (8.5, 0.1)])),
            ("B_Cu.gbl", gerber("Copper,L4,Bot", &[via])),
            ("F_Silkscreen.gto", gerber("Legend,Top", &[])),
            ("F_Mask.gts", gerber("Soldermask,Top", &[pad])),
            ("Edge_Cuts.gm1", gerber("Profile,NP", &[(0.0, 0.0)])),
            ("job.gbrjob", "{}".into()),
        ] {
            bench.write(&format!("plots/gerbers/board-{name}"), &text);
        }
        for (name, text) in [
            ("PTH", drill("0.300", 1)),
            ("NPTH", drill("2.000", 1)),
            ("front-in1", drill("0.250", 1)),
        ] {
            bench.write(&format!("plots/drill/board-{name}.drl"), &text);
        }
        bench
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.path(name)).unwrap();
        assert!(text.contains(from), "{from}");
        self.write(name, &text.replacen(from, to, 1));
    }

    fn load_with(
        &self,
        version: &str,
        plan: &str,
        options: BoardOptions,
    ) -> Result<NativeBoard, ConvertError> {
        let path = self.path(&format!("kicad-cli{}", env::consts::EXE_SUFFIX));
        if !path.exists() {
            fs::copy(fake(), &path).unwrap();
        }
        let plan = plan.replace("PLOTS", self.path("plots").to_str().unwrap());
        let plan = plan.replace("LOG", self.path("log.txt").to_str().unwrap());
        fs::write(path.with_extension("plan"), plan).unwrap();
        let tool = Tool {
            path,
            name: "KiCad".into(),
            version: version.into(),
        };
        let board = self.path("design/main.kicad_pcb");
        load_board(&board, &tool, &options, &Cancel::default())
    }

    fn load(&self) -> Result<NativeBoard, ConvertError> {
        self.load_with("10.0.9", PLOT, BoardOptions::default())
    }

    fn error(&self) -> String {
        self.load().unwrap_err().to_string()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.path("log.txt")).unwrap_or_default()
    }

    fn contents(&self, folder: &str) -> BTreeMap<PathBuf, Vec<u8>> {
        let entries = fs::read_dir(self.path(folder)).unwrap();
        let paths = entries.map(|e| e.unwrap().path());
        paths.map(|p| (p.clone(), fs::read(p).unwrap())).collect()
    }
}

#[test]
fn a_board_is_plotted_and_checked() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let board = bench.load().unwrap();
    let names: Vec<&str> = board.files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "board-F_Silkscreen.gto",
            "board-F_Mask.gts",
            "board-F_Cu.gtl",
            "board-In1_Cu.g1",
            "board-In2_Cu.g2",
            "board-B_Cu.gbl",
            "board-Edge_Cuts.gm1",
            "board-NPTH.drl",
            "board-PTH.drl",
            "board-PTH-front-in1.drl"
        ]
    );
    assert_eq!(board.left_out, ["F.Fab"]);
    assert_eq!(board.warnings, [""; 0]);
    assert_eq!(board.read_with, "KiCad 10.0.9");
    assert_eq!(board.sources, [bench.path("design/main.kicad_pcb")]);
    let log = bench.log();
    let mut runs: Vec<&str> = log.lines().collect();
    runs.sort_unstable();
    assert!(runs[0].starts_with("pcb export drill --excellon-separate-th --output "));
    assert!(runs[1].starts_with(
        "pcb export gerbers --layers F.SilkS,F.Mask,F.Cu,In1.Cu,In2.Cu,B.Cu,Edge.Cuts --output "
    ));
}

/// One area on In2.Cu from 0, 0 to 9 and `right`.
fn area(right: f64) -> String {
    let nm = (right * 1e6) as i64;
    let area =
        format!("G01*\nG36*\nX0Y0D02*\nX{nm}Y0D01*\nX{nm}Y-9000000D01*\nX0Y-9000000D01*\nX0Y0D01*\nG37*\nM02*");
    gerber("Copper,L3,Inr", &[(7.0, 5.0), (8.5, 0.1)]).replace("M02*", &area)
}

impl Bench {
    /// With a project, and plots of the same after a refill.
    fn with_refill() -> Self {
        let bench = Self::new();
        bench.write("design/main.kicad_pro", "{}");
        bench.write("plots/gerbers/board-In2_Cu.g2", &area(9.0));
        fs::create_dir(bench.path("plots/refilled")).unwrap();
        for (path, bytes) in bench.contents("plots/gerbers") {
            let to = bench.path("plots/refilled").join(path.file_name().unwrap());
            fs::write(to, bytes).unwrap();
        }
        bench
    }
}

#[test]
fn a_second_copy_is_refilled_and_the_plot_is_not() {
    let _one = one_at_a_time();
    let bench = Bench::with_refill();
    let plan = format!("{PLOT}\nsave-if-refill SAVED")
        .replace("SAVED", bench.path("saved").to_str().unwrap());
    let board = bench
        .load_with("10.0.9", &plan, BoardOptions::default())
        .unwrap();
    assert_eq!(board.fill, FillCheck::Fits);
    let log = bench.log();
    assert_eq!(log.lines().count(), 3);
    let refills: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("--check-zones"))
        .collect();
    assert_eq!(refills.len(), 1);
    let start = "pcb export gerbers --check-zones --layers F.Cu,In1.Cu,In2.Cu,B.Cu --output ";
    assert!(refills.iter().any(|l| l.starts_with(start)), "{log}");
    // Copper that KiCad did not fill in can't be taken for a match: there is none.
    let copy = fs::read_to_string(bench.path("saved/board.kicad_pcb")).unwrap();
    assert!(!copy.contains("(filled_polygon"));
    assert!(copy.contains("(polygon (pts (xy 0 0) (xy 9 0) (xy 9 9)))"));
    assert_eq!(
        bench.contents("design").len(),
        2,
        "nothing beside the design"
    );
}

#[test]
fn a_fill_that_is_out_of_date_is_measured() {
    let _one = one_at_a_time();
    let bench = Bench::with_refill();
    bench.write("plots/refilled/board-In2_Cu.g2", &area(8.0));
    let FillCheck::Stale(what) = bench.load().unwrap().fill else {
        panic!("not stale");
    };
    assert_eq!(what, "In2.Cu: refilling removes 9.0 mm² (KiCad 10.0.9)");
    // Slivers are no more than what two versions of KiCad differ by.
    bench.write("plots/refilled/board-In2_Cu.g2", &area(9.01));
    assert_eq!(bench.load().unwrap().fill, FillCheck::Fits);
}

/// The boards are compared all the same, and no one can take it for a fill that fits.
#[test]
fn a_fill_that_could_not_be_checked_is_said() {
    let _one = one_at_a_time();
    let why = |bench: &Bench, version: &str, plan: &str| {
        let board = bench
            .load_with(version, plan, BoardOptions::default())
            .unwrap();
        assert_eq!(board.files.len(), 10);
        match board.fill {
            FillCheck::Unchecked(why) => why,
            other => panic!("{other:?}"),
        }
    };
    let bench = Bench::with_refill();
    assert!(why(&bench, "9.0.9", PLOT).contains("KiCad 9.0.9 can't fill zones"));
    assert!(!bench.log().contains("--check-zones"));
    let failed = why(&bench, "10.0.9", &format!("{PLOT}\nrefill-exit 3"));
    assert!(failed.contains("could not plot"), "{failed}");
    // One that plots the copy as it is, without filling its zones or saying so.
    let none = gerber("Copper,L3,Inr", &[(7.0, 5.0), (8.5, 0.1)]);
    bench.write("plots/refilled/board-In2_Cu.g2", &none);
    let ignored = why(&bench, "10.0.9", PLOT);
    assert!(
        ignored.contains("did not fill its zones when asked to"),
        "{ignored}"
    );
    bench.write(
        "plots/refilled/board-In2_Cu.g2",
        &area(9.0).replace("M02*", ""),
    );
    assert!(why(&bench, "10.0.9", PLOT).contains("stops in the middle"));
    fs::remove_file(bench.path("plots/refilled/board-In2_Cu.g2")).unwrap();
    assert!(why(&bench, "10.0.9", PLOT).contains("did not plot In2.Cu"));
    fs::remove_file(bench.path("design/main.kicad_pro")).unwrap();
    assert!(why(&bench, "10.0.9", PLOT).contains(".kicad_pro"));

    // With no zones there is nothing to check.
    let start = BOARD.find("(zone").unwrap();
    bench.write("design/main.kicad_pcb", &format!("{})", &BOARD[..start]));
    let board = bench
        .load_with("9.0.9", PLOT, BoardOptions::default())
        .unwrap();
    assert_eq!(board.fill, FillCheck::Fits);
}

#[test]
fn a_missing_layer_is_an_error() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    fs::remove_file(bench.path("plots/gerbers/board-In1_Cu.g1")).unwrap();
    let e = bench.error();
    assert!(e.contains("In1.Cu") && e.contains("KiCad 10.0.9"), "{e}");
}

#[test]
fn a_missing_drill_file_is_an_error() {
    let _one = one_at_a_time();
    for name in ["PTH", "NPTH", "front-in1"] {
        let bench = Bench::new();
        fs::remove_file(bench.path(&format!("plots/drill/board-{name}.drl"))).unwrap();
        let e = bench.error();
        assert!(e.contains(name), "{e}");
    }
}

/// Everything KiCad could leave out of a file it did write.
#[test]
fn a_plot_that_lacks_something_is_an_error() {
    let _one = one_at_a_time();
    let plot = |name: &str| format!("plots/gerbers/board-{name}");
    let hole = |name: &str| format!("plots/drill/board-{name}.drl");
    for (file, from, to, part) in [
        (
            plot("In1_Cu.g1"),
            "X5000000Y-5000000D03*\n",
            "",
            "track at 5.000, 5.000 mm",
        ),
        (
            plot("B_Cu.gbl"),
            "X7000000Y-5000000D03*\n",
            "",
            "via at 7.000",
        ),
        (
            plot("F_Cu.gtl"),
            "X10000000Y-9000000D03*\n",
            "",
            "pad at 10.000, 9.000",
        ),
        (plot("F_Cu.gtl"), "X10000000", "X10003000", "pad"),
        (
            plot("In2_Cu.g2"),
            "X8500000Y-100000D03*\n",
            "",
            "filled area",
        ),
        (plot("Edge_Cuts.gm1"), "X0Y0D03*\n", "", "line at 0.000"),
        (
            plot("F_Mask.gts"),
            "X10000000Y-9000000D03*\n",
            "",
            "is empty",
        ),
        (plot("F_Cu.gtl"), "M02*\n", "", "stops in the middle"),
        (
            plot("F_Cu.gtl"),
            "Copper,L1,Top",
            "Copper,L4,Bot",
            "another layer",
        ),
        (
            plot("In1_Cu.g1"),
            "Copper,L2",
            "Copper,L21",
            "another layer",
        ),
        (plot("F_Cu.gtl"), "%MOMM*%", "%MOIN*%", "format"),
        (
            hole("PTH"),
            "X1.0Y-1.0\n",
            "",
            "has 0 holes, and the board has 1",
        ),
        (hole("PTH"), "C0.300", "C0.400", "0.400 mm where"),
        (hole("front-in1"), "M30\n", "", "stops in the middle"),
        (hole("PTH"), "METRIC", "INCH", "not in mm"),
    ] {
        let bench = Bench::new();
        bench.edit(&file, from, to);
        let e = bench.error();
        assert!(e.contains(part), "{file} without {from}: {e}");
    }
    // An empty file.
    let bench = Bench::new();
    bench.write(&plot("F_Silkscreen.gto"), "");
    assert!(bench.error().contains("F.SilkS is empty"));
}

#[test]
fn an_unknown_file_is_an_error() {
    let _one = one_at_a_time();
    for name in ["plots/drill/board-in1-in2.drl", "plots/gerbers/board-x.gbr"] {
        let bench = Bench::new();
        bench.write(name, "x");
        let e = bench.error();
        assert!(e.contains(name.rsplit('/').next().unwrap()), "{e}");
    }
}

fn unfilled(bench: &Bench) {
    let start = BOARD.find("(filled_polygon").unwrap();
    let end = BOARD.rfind(")\n)").unwrap();
    bench.edit("design/main.kicad_pcb", &BOARD[start..end], "");
}

#[test]
fn unfilled_zone_stops_before_kicad_runs() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    unfilled(&bench);
    let e = bench.load().unwrap_err();
    assert!(matches!(e, ConvertError::UnfilledZones(_)));
    let e = e.to_string();
    assert!(e.contains("GND on In2.Cu"), "{e}");
    assert_eq!(bench.log(), "");
}

#[test]
fn allowing_unfilled_zones_warns_and_names_them() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    unfilled(&bench);
    let options = BoardOptions {
        allow_unfilled_zones: true,
        ..BoardOptions::default()
    };
    let board = bench.load_with("10.0.9", PLOT, options).unwrap();
    assert_eq!(board.warnings.len(), 1);
    assert!(board.warnings[0].contains("GND on In2.Cu"));
}

#[test]
fn design_folder_is_untouched() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let before = bench.contents("design");
    let plan = format!("{PLOT}\nlitter board.kicad_prl");
    bench
        .load_with("10.0.9", &plan, BoardOptions::default())
        .unwrap();
    assert!(bench.contents("design") == before);
}

/// The copy has the board, its project and its rules, under etchy's own names.
#[test]
fn project_file_is_copied() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let project =
        r#"{ "text_variables": { "REV": "7" }, "pcbnew": { "page_layout_descr_file": "x" } }"#;
    bench.write("design/main.kicad_pro", project);
    bench.write("design/main.kicad_dru", "(version 1)");
    bench.write("design/fp-lib-table", "(fp_lib_table)");
    bench.write("design/other.kicad_pcb", "x");
    let saved = bench.path("saved");
    // Only one of the two runs can save the folder.
    let plan = format!("{PLOT}\nsave-folder {}", saved.display());
    let _ = bench.load_with("10.0.9", &plan, BoardOptions::default());
    let names: Vec<_> = fs::read_dir(&saved)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    let mut names = names;
    names.sort();
    assert_eq!(
        names,
        ["board.kicad_dru", "board.kicad_pcb", "board.kicad_pro"]
    );
    let read = |name: &str| fs::read_to_string(saved.join(name)).unwrap();
    assert_eq!(read("board.kicad_pro"), r#"{"text_variables":{"REV":"7"}}"#);
    assert_eq!(read("board.kicad_dru"), "(version 1)");
    let board = read("board.kicad_pcb");
    assert!(!board.contains("x.step") && !board.contains("\"Top\""));

    let main = bench.path("design/main.kicad_pcb");
    let files = board_files(&main).unwrap();
    let files: Vec<_> = files.iter().map(|f| f.extension().unwrap()).collect();
    assert_eq!(files, ["kicad_pcb", "kicad_pro", "kicad_dru"]);
}

#[test]
fn tool_warnings_are_kept() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let plan = format!(
        "{PLOT}\ncomplain 12:10:01: Font 'X' not found\nprint-filled Plotted to 'OUTPUT/x'.\nprint-drill Done.\n\
         complain Fontconfig error: x"
    );
    let board = bench
        .load_with("10.0.9", &plan, BoardOptions::default())
        .unwrap();
    // Both runs say it, and it is listed once.
    assert_eq!(board.warnings, ["KiCad: Font 'X' not found"]);
}

/// KiCad's progress is in the user's language.
#[test]
fn progress_in_any_language_is_no_warning() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let plan = format!(
        "{PLOT}\nprint-filled Plot in \"OUTPUT/board-F_Cu.gtl\" geschrieben.\n\
         print-filled Datei \"OUTPUT/board-NPTH.drl\" wurde erstellt\nprint-drill Fertig.\n\
         complain Schriftart 'X' fehlt in FOLDER/board.kicad_pcb"
    );
    let plan = plan.replace("complain", "complain-filled");
    let board = bench
        .load_with("10.0.9", &plan, BoardOptions::default())
        .unwrap();
    assert_eq!(
        board.warnings,
        ["KiCad: Schriftart 'X' fehlt in main.kicad_pcb"]
    );
    // Anything else on the same output stays.
    let plan = format!("{PLOT}\nprint Etwas ist falsch\nprint Fertig.");
    let board = bench
        .load_with("10.0.9", &plan, BoardOptions::default())
        .unwrap();
    assert_eq!(board.warnings.len(), 2);
}

/// KiCad 10 writes the holes that are drilled from the back twice, under two names.
#[test]
fn back_drills_are_compared_once() {
    let _one = one_at_a_time();
    let back = |layers: &str, name: &str| {
        let bench = Bench::new();
        bench.edit(
            "design/main.kicad_pcb",
            "(drill 0.3) (layers \"F.Cu\" \"B.Cu\")",
            &format!(
                "(drill 0.3) (layers \"F.Cu\" \"B.Cu\") (backdrill (size 0.5) (layers {layers}))"
            ),
        );
        bench.write(&format!("plots/drill/{name}"), &drill("0.500", 1));
        bench
    };
    for (layers, numbers, second, ours) in [
        ("\"B.Cu\" \"In2.Cu\"", "4_3", "in2-back", "back-in2"),
        ("\"F.Cu\" \"In1.Cu\"", "1_2", "front-in1", "front-in1"),
        ("\"B.Cu\" \"In1.Cu\"", "4_2", "in1-back", "back-in1"),
    ] {
        let first = format!("board_Backdrills_Drill_{numbers}.drl");
        let bench = back(layers, &first);
        let name = format!("board-NPTH-back-drilled-{ours}.drl");
        let has = |b: &NativeBoard| b.files.iter().filter(|(n, _)| *n == name).count();
        assert_eq!(has(&bench.load().unwrap()), 1, "{first}");
        // KiCad 10.0.5 has the layers the other way round.
        let (a, b) = second.split_once('-').unwrap();
        let turned = format!("plots/drill/board-{b}-{a}-backdrill.drl");
        bench.write(&turned, &drill("0.500", 1));
        assert_eq!(has(&bench.load().unwrap()), 1, "{turned}");
        bench.write(&turned, &drill("0.500", 2));
        assert!(bench.error().contains("twice"));
        fs::remove_file(bench.path(&turned)).unwrap();
        let second = format!("plots/drill/board-{second}-backdrill.drl");
        bench.write(&second, &format!("; a remark\n{}", drill("0.500", 1)));
        assert_eq!(has(&bench.load().unwrap()), 1, "{second}");
        bench.write(&second, &drill("0.500", 2));
        assert!(bench.error().contains("twice"));
        bench.write(&second, &drill("0.600", 1));
        assert!(bench.error().contains("twice"));
        // The second name alone is not enough.
        fs::remove_file(bench.path(&format!("plots/drill/{first}"))).unwrap();
        assert!(bench.error().contains("Backdrills_Drill"));
    }
}

#[test]
fn saved_plot_settings_are_listed() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let old = bench.load().unwrap();
    bench.edit(
        "design/main.kicad_pcb",
        "(net 0 \"\")",
        "(setup (pcbplotparams (subtractmaskfromsilk yes))) (net 0 \"\")",
    );
    let new = bench.load().unwrap();
    assert!(new.warnings[0].contains("subtractmaskfromsilk yes"));
    let warnings = compare_designs(&old.design, &new.design);
    assert!(warnings[0].contains("subtractmaskfromsilk: old not set, new yes"));
}

#[test]
fn a_failure_gives_kicads_words() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let plan = "complain Failed to load board\nexit 3";
    let e = bench.load_with("10.0.9", plan, BoardOptions::default());
    let e = e.unwrap_err().to_string();
    assert!(
        e.contains("Failed to load board") && e.contains("main.kicad_pcb"),
        "{e}"
    );
}

#[test]
fn too_big_is_an_error() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    let plan = format!("{PLOT}\nsparse board-F_Cu.gtl 101");
    let e = bench.load_with("10.0.9", &plan, BoardOptions::default());
    assert!(e.unwrap_err().to_string().contains("100 MiB"));
    // While it is still writing, KiCad is stopped.
    let start = Instant::now();
    let e = bench.load_with("10.0.9", "sparse x 501\nsleep 60", BoardOptions::default());
    assert!(e.unwrap_err().to_string().contains("500 MiB"));
    assert!(start.elapsed().as_secs() < 30);
}

#[test]
fn a_kicad_that_is_too_old_is_not_run() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    bench.edit("design/main.kicad_pcb", "20241229", "20250907");
    let e = bench.load_with("9.0.9", PLOT, BoardOptions::default());
    let e = e.unwrap_err().to_string();
    assert!(e.contains("needs KiCad 10") && e.contains("9.0.9"), "{e}");
    assert_eq!(bench.log(), "");
    assert!(bench.load().is_ok());
    // One that etchy is not tested with works, with a warning.
    let board = bench
        .load_with("11.0.0", PLOT, BoardOptions::default())
        .unwrap();
    assert!(board.warnings[0].contains("11.0.0"));
}

#[test]
fn a_program_in_the_design_folder_is_not_run() {
    let _one = one_at_a_time();
    let bench = Bench::new();
    fs::copy(fake(), bench.path("design/kicad-cli")).unwrap();
    let tool = Tool {
        path: bench.path("design/kicad-cli"),
        name: "KiCad".into(),
        version: "10.0.9".into(),
    };
    let board = bench.path("design/main.kicad_pcb");
    let e = load_board(&board, &tool, &BoardOptions::default(), &Cancel::default());
    assert!(e
        .unwrap_err()
        .to_string()
        .contains("inside the design folder"));
}

#[test]
fn a_board_that_can_not_be_read_is_named() {
    let _one = one_at_a_time();
    let missing = Path::new("/nowhere/x.kicad_pcb");
    assert!(board_files(missing)
        .unwrap_err()
        .to_string()
        .contains("x.kicad_pcb"));
    let bench = Bench::new();
    for (name, text) in [
        ("main.kicad_pcb", "(kicad_sch (version 20241229))"),
        ("main.kicad_pcb", "hello"),
        ("main.kicad_pro", "{"),
    ] {
        bench.write("design/main.kicad_pcb", BOARD);
        bench.write(&format!("design/{name}"), text);
        let e = bench.error();
        assert!(e.contains(name), "{e}");
    }
    assert_eq!(bench.log(), "");
}

#[test]
fn both_sides_get_the_same_drill_files() {
    let _one = one_at_a_time();
    let mut a = Bench::new().load().unwrap();
    let mut b = Bench::new().load().unwrap();
    b.files.retain(|(n, _)| n != "board-PTH-front-in1.drl");
    b.files.push(("board-PTH-in1-in2.drl".into(), vec![]));
    match_drills(&mut a, &mut b);
    let names = |b: &NativeBoard| {
        let mut names: Vec<String> = b.files.iter().map(|(n, _)| n.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&a), names(&b));
    assert_eq!(a.files.len(), 11);
}
