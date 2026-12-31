//! Comparing KiCad boards from the command line, with a stand-in for KiCad.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::{env, fs};

/// Held by each test. Linux won't start a program that is open for writing, and
/// a program started by another test could hold a copy open for a moment.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn gerber(function: &str, points: &[(i64, i64)]) -> String {
    let mut out = format!("%TF.FileFunction,{function}*%\n%FSLAX46Y46*%\n%MOMM*%\n");
    out.push_str("%ADD10C,0.5*%\nD10*\n");
    for (x, y) in points {
        out.push_str(&format!("X{}Y{}D03*\n", x * 1_000_000, -y * 1_000_000));
    }
    out + "M02*\n"
}

/// Two boards that differ in one track on F.Cu, and a fake KiCad.
struct Bench(tempfile::TempDir);

const PAIR: [&str; 2] = ["old/main.kicad_pcb", "new/main.kicad_pcb"];

impl Bench {
    fn new() -> Self {
        let bench = Self(tempfile::tempdir().unwrap());
        let mut plan = String::from("version 10.0.9\ncomplain Font 'X' not found\n");
        for (side, end) in [("old", 20), ("new", 25)] {
            let text = format!(
                r#"(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0")
                (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user) (35 "F.Fab" user))
                (gr_line (start 0 0) (end 50 50) (layer "Edge.Cuts"))
                (gr_line (start 0 0) (end 50 50) (layer "F.Fab"))
                (segment (start 10 10) (end {end} 10) (width 0.5) (layer "F.Cu"))
                (gr_text "side-{side}" (layer "F.Fab")))"#
            );
            bench.write(&format!("{side}/main.kicad_pcb"), &text);
            let edge = gerber("Profile,NP", &[(0, 0), (50, 50)]);
            let track = gerber("Copper,L1,Top", &[(10, 10), (end, 10)]);
            for (name, text) in [
                ("F_Cu.gtl", track),
                ("B_Cu.gbl", gerber("Copper,L2,Bot", &[])),
                ("Edge_Cuts.gm1", edge),
            ] {
                bench.write(&format!("plots-{side}/gerbers/board-{name}"), &text);
            }
            for name in ["PTH", "NPTH"] {
                let text = "M48\nFMAT,2\nMETRIC\n%\nG90\nG05\nM30\n";
                bench.write(&format!("plots-{side}/drill/board-{name}.drl"), text);
            }
            let plots = bench.path(&format!("plots-{side}"));
            plan.push_str(&format!("plots-if side-{side} {}\n", plots.display()));
        }
        plan.push_str(&format!("log {}\n", bench.path("log.txt").display()));
        let kicad = bench.kicad();
        fs::copy(env!("CARGO_BIN_EXE_fake-kicad-cli"), &kicad).unwrap();
        fs::write(kicad.with_extension("plan"), plan).unwrap();
        bench
    }

    fn kicad(&self) -> PathBuf {
        let name = format!("kicad-cli{}", env::consts::EXE_SUFFIX);
        fs::create_dir_all(self.path("bin")).unwrap();
        self.path("bin").join(name)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn etchy(&self, args: &[&str]) -> Ran {
        run(self.0.path(), Some(&self.kicad()), args)
    }

    fn pair(&self, more: &[&str]) -> Ran {
        self.etchy(&[&PAIR, more].concat())
    }
}

fn run(folder: &Path, kicad: Option<&Path>, args: &[&str]) -> Ran {
    let mut command = Command::new(env!("CARGO_BIN_EXE_etchy"));
    command.current_dir(folder).args(args);
    match kicad {
        Some(path) => command.env("ETCHY_KICAD_CLI", path),
        None => command.env_remove("ETCHY_KICAD_CLI").env("PATH", ""),
    };
    let out = command.output().unwrap();
    Ran {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

#[derive(Debug)]
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn real(side: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/native/kicad");
    let path = root.join(format!("mad_rp2040/{side}/Mad_RP2040.kicad_pcb"));
    path.to_str().unwrap().to_string()
}

/// With no KiCad anywhere, a real board gives the numbers of its released Gerbers, which are in
/// the README too.
#[test]
fn boards_are_read_without_kicad() {
    let _one = one_at_a_time();
    let folder = tempfile::tempdir().unwrap();
    let etchy = |args: &[&str]| run(folder.path(), None, args);
    let (old, new) = (real("old"), real("new"));
    let ran = etchy(&[&old, &new]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    for said in [
        "10 of 13 layer(s) changed",
        "(967+/863- regions)",
        "objects changed: 9 footprints, 231 pads,",
        "~ D17 pad 1: net /Col0 -> /Row0",
        "Read with etchy's own reader, as boards of KiCad 9.",
    ] {
        assert!(ran.stdout.contains(said), "{said}: {}", ran.stdout);
    }
    assert!(ran
        .stderr
        .contains("can't check if the copper fill is up to date"));
    let same = etchy(&[&old, &old]);
    assert_eq!(same.code, 0, "{}", same.stderr);
    assert!(same.stdout.contains("objects: none changed"));
    // It has to be KiCad if that is asked for.
    let only = etchy(&[&old, &new, "--board-reader", "kicad"]);
    assert_eq!(only.code, 2);
    // This computer can have an old one, which is no help with these boards.
    let is_said = ["KiCad was not found", "is too old"]
        .iter()
        .any(|s| only.stderr.contains(s));
    assert!(is_said, "{}", only.stderr);
    // This can't be known without KiCad, so it is an error and not a yes.
    assert_eq!(etchy(&[&old, &old, "--fail-on-stale-fill"]).code, 2);
}

/// A pad on another net looks the same on every layer, and a lock is nothing on the board.
#[test]
fn a_change_that_no_layer_shows_is_a_difference() {
    let _one = one_at_a_time();
    let folder = tempfile::tempdir().unwrap();
    let (old, text) = (real("old"), fs::read_to_string(real("old")).unwrap());
    let with = |from: &str, to: &str| {
        let other = text.replacen(from, to, 1);
        assert_ne!(text, other);
        fs::write(folder.path().join("other.kicad_pcb"), other).unwrap();
    };
    let etchy = |more: &[&str]| {
        let pair = [&*old, "other.kicad_pcb", "--board-reader", "built-in"];
        run(folder.path(), None, &[&pair, more].concat())
    };

    // One pad, by the name of its net.
    let pad = text
        .find("(net 1 \"")
        .map(|at| &text[at..at + text[at..].find(')').unwrap()]);
    let named = text.find("(pad ").unwrap();
    let net = text[named..].find("(net ").unwrap() + named;
    let own = &text[net..net + text[net..].find(')').unwrap() + 1];
    assert!(pad.is_some());
    let one = &text[named..net + own.len()];
    with(one, &one.replace(own, "(net 9999 \"SOMETHING_ELSE\")"));
    let ran = etchy(&[]);
    assert_eq!(ran.code, 1, "{}", ran.stderr);
    assert!(
        ran.stdout.contains("0 of 13 layer(s) changed"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("objects changed: 1 pad"),
        "{}",
        ran.stdout
    );
    assert!(ran.stdout.contains("-> SOMETHING_ELSE"), "{}", ran.stdout);
    assert!(
        !ran.stdout.contains("result: no differences\n"),
        "{}",
        ran.stdout
    );
    assert_eq!(etchy(&["--no-objects"]).code, 0);
    // A gate on the area is about the layers, and this one is about the objects.
    assert_eq!(etchy(&["--fail-on-area", "1"]).code, 0);
    assert_eq!(
        etchy(&["--fail-on-area", "1", "--fail-on-objects", "1"]).code,
        0
    );
    let gated = etchy(&["--fail-on-area", "1", "--fail-on-objects", "0"]);
    assert_eq!(gated.code, 1);
    assert!(
        gated.stdout.contains("(--fail-on-objects)"),
        "{}",
        gated.stdout
    );
    etchy(&["--html", "report.html"]);
    let html = fs::read_to_string(folder.path().join("report.html")).unwrap();
    assert!(html.contains("objects changed: 1 pad"));

    with("(segment\n", "(segment\n\t\t(locked yes)\n");
    let ran = etchy(&[]);
    assert_eq!(ran.code, 0, "{}", ran.stdout);
    assert!(ran.stdout.contains("locked no -> yes"), "{}", ran.stdout);
    assert_eq!(etchy(&["--fail-on-objects", "0"]).code, 0);
}

/// The layers are still compared, and nobody is told that no object changed.
#[test]
fn a_list_that_cannot_be_made_is_a_warning() {
    let folder = tempfile::tempdir().unwrap();
    let text = std::fs::read_to_string(real("old")).unwrap();
    let net = text.find("(net 1 \"").unwrap();
    let own = &text[net..net + text[net..].find("\")").unwrap() + 2];
    let long = text.replace(own, &format!("(net 1 \"{}\")", "N".repeat(1_001)));
    std::fs::write(folder.path().join("long.kicad_pcb"), long).unwrap();
    let etchy = |more: &[&str]| {
        let pair = [
            "long.kicad_pcb",
            "long.kicad_pcb",
            "--board-reader",
            "built-in",
        ];
        run(folder.path(), None, &[&pair, more].concat())
    };
    let ran = etchy(&[]);
    let said = "the list of changed objects can't be made";
    assert!(
        ran.stderr.contains(said) || ran.stdout.contains(said),
        "{ran:?}"
    );
    assert!(!ran.stdout.contains("objects: none changed"), "{ran:?}");
    // A gate that can't be checked must not pass.
    let ran = etchy(&["--fail-on-objects", "5"]);
    assert_eq!(ran.code, 2);
    assert!(ran.stderr.contains(said), "{ran:?}");
}

#[test]
fn the_reader_is_for_boards_only() {
    let _one = one_at_a_time();
    let folder = tempfile::tempdir().unwrap();
    let options = [
        &["--board-reader", "built-in"][..],
        &["--no-objects"][..],
        &["--fail-on-objects", "1"][..],
    ];
    for option in options {
        let ran = run(folder.path(), None, &[&["a", "b"], option].concat());
        assert_eq!(ran.code, 2);
        assert!(ran.stderr.contains("KiCad boards only"), "{}", ran.stderr);
    }
}

#[test]
fn a_changed_board_exits_1() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.pair(&[]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.stdout.contains("1 of 5 layer(s) changed"), "{ran:?}");
    let line = "Read with KiCad 10.0.9. Layers left out: F.Fab.\n";
    assert!(ran.stdout.ends_with(line), "{ran:?}");
    assert!(ran
        .stderr
        .contains("- old and new KiCad: Font 'X' not found"));
    // Two runs of KiCad for each side.
    assert_eq!(b.read("log.txt").lines().count(), 4);

    let ran = b.etchy(&[PAIR[0], PAIR[0]]);
    assert_eq!(ran.code, 0, "{ran:?}");
}

#[test]
fn gates_work_on_native_boards() {
    let _one = one_at_a_time();
    let b = Bench::new();
    assert_eq!(b.pair(&["--gate-layers", "copper"]).code, 1);
    assert_eq!(b.pair(&["--gate-layers", "silk"]).code, 0);
    assert_eq!(b.pair(&["--fail-on-area", "100"]).code, 0);
    assert_eq!(b.pair(&["--fail-on-regions", "1"]).code, 1);
    let waiver = |x: f64| {
        let text = format!(
            "[[waiver]]\nlayer = \"top-copper\"\nbox = [{x}, -11, 26, -9]\nreason = \"moved\"\n"
        );
        b.write("waivers.toml", &text);
        b.pair(&["--waivers", "waivers.toml"])
    };
    assert_eq!(waiver(19.0).code, 0);
    assert_eq!(waiver(24.0).code, 1);
}

#[test]
fn json_names_the_tool_and_left_out_layers() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write(
        "new/main.kicad_pcb",
        &b.read("new/main.kicad_pcb")
            .replace("\"F.Fab\"))", "\"F.Fab\")) "),
    );
    let ran = b.pair(&["--format", "json"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    let mut json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    // The two boards have a track without an ID that ends somewhere else.
    let objects = json["native"].as_object_mut().unwrap().remove("objects");
    let objects = objects.unwrap();
    assert_eq!(objects["changes"].as_array().unwrap().len(), 2, "{objects}");
    assert_eq!(objects["changes"][0]["kind"], "track");
    assert_eq!(
        json["native"],
        serde_json::json!({
            "read_with": "KiCad 10.0.9",
            "old": { "left_out": ["F.Fab"] },
            "new": { "left_out": ["F.Fab"] },
        })
    );
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["gate"]["passed"], false);
    let warnings = json["warnings"].to_string();
    assert!(
        warnings.contains("old and new KiCad: Font 'X' not found"),
        "{warnings}"
    );
}

#[test]
fn every_output_works() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.pair(&["--format", "md", "--html", "report.html", "--svg", "svg"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    let line = "Read with KiCad 10.0.9. Layers left out: F.Fab.";
    assert!(ran.stdout.contains(line), "{ran:?}");
    let html = b.read("report.html");
    assert!(html.contains(line) && html.contains("Font 'X' not found") || html.contains("Font &"));
    assert!(html.contains("new KiCad:"), "{html}");
    let pictures = fs::read_dir(b.path("svg")).unwrap().count();
    assert_eq!(pictures, 1);
}

#[test]
fn board_against_a_gerber_folder_is_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for pair in [
        ["old/main.kicad_pcb", "plots-new"],
        ["plots-old", "new/main.kicad_pcb"],
    ] {
        let ran = b.etchy(&pair);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("another KiCad board"), "{ran:?}");
    }
    assert_eq!(b.read("log.txt"), "");
}

#[test]
fn board_against_a_schematic_is_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("new/main.kicad_sch", "(kicad_sch)");
    b.write("new/x.pdf", "%PDF");
    for other in ["new/main.kicad_sch", "new/x.pdf", "new/none.PcbDoc"] {
        for pair in [[PAIR[0], other], [other, PAIR[0]]] {
            let ran = b.etchy(&pair);
            assert_eq!(ran.code, 2, "{ran:?}");
            assert!(ran.stderr.contains("another KiCad board"), "{ran:?}");
        }
    }
}

#[test]
fn unfilled_zone_exits_2_and_names_the_option() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let zone = r#"(zone (net "GND") (layer "B.Cu") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))"#;
    let text = b.read(PAIR[1]);
    b.write(
        PAIR[1],
        &text.replacen("(segment", &format!("{zone} (segment"), 1),
    );
    let ran = b.pair(&[]);
    assert_eq!(ran.code, 2, "{ran:?}");
    for part in ["GND on B.Cu", "--allow-unfilled-zones", "new"] {
        assert!(ran.stderr.contains(part), "{ran:?}");
    }
    let ran = b.pair(&["--allow-unfilled-zones"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.stderr.contains("GND on B.Cu"), "{ran:?}");
}

/// A track moved into the copper of another net, with nothing to see in the plots: every
/// output has to say so beside its result, and the exit code stays as it is.
#[test]
fn a_stale_fill_is_said_beside_the_result() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let zone = r#"(zone (net "GND") (layer "B.Cu") (fill yes)
        (polygon (pts (xy 20 0) (xy 29 0) (xy 29 9) (xy 20 9)))
        (filled_polygon (layer "B.Cu") (pts (xy 20 0) (xy 29 0) (xy 29 9) (xy 20 9))))"#;
    let plot = |right: i64| {
        let points = [(20, 0), (right, 0), (right, -9), (20, -9), (20, 0)];
        let points = points
            .iter()
            .enumerate()
            .map(|(n, (x, y))| format!("X{x}000000Y{y}000000D0{}*\n", if n == 0 { 2 } else { 1 }));
        let area = format!("G01*\nG36*\n{}G37*\nM02*", points.collect::<String>());
        gerber("Copper,L2,Bot", &[(29, 9)]).replace("M02*", &area)
    };
    for side in ["old", "new"] {
        let board = format!("{side}/main.kicad_pcb");
        let text = b.read(&board);
        b.write(
            &board,
            &text.replacen("(segment", &format!("{zone} (segment"), 1),
        );
        b.write(&format!("{side}/main.kicad_pro"), "{}");
        for (folder, right) in [("gerbers", 29), ("refilled", 29)] {
            let track = b.read(&format!("plots-{side}/gerbers/board-F_Cu.gtl"));
            b.write(&format!("plots-{side}/{folder}/board-F_Cu.gtl"), &track);
            b.write(
                &format!("plots-{side}/{folder}/board-B_Cu.gbl"),
                &plot(right),
            );
        }
    }
    let clean = b.etchy(&[PAIR[0], PAIR[0], "--fail-on-stale-fill"]);
    assert_eq!(clean.code, 0, "{clean:?}");
    assert!(
        clean.stdout.contains("result: no differences\n"),
        "{clean:?}"
    );
    assert!(!clean.stdout.contains("copper fill"), "{clean:?}");

    b.write("plots-old/refilled/board-B_Cu.gbl", &plot(27));
    let same = |more: &[&'static str]| b.etchy(&[&[PAIR[0], PAIR[0]][..], more].concat());
    let ran = same(&["--html", "stale.html"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let beside = "result: no differences in the plots\nBUT the copper fill is out of date";
    assert!(ran.stdout.contains(beside), "{ran:?}");
    assert!(
        ran.stdout.contains("refill all zones in KiCad (B)"),
        "{ran:?}"
    );
    let first = "warnings:\n  - in both boards, the copper fill is out of date: \
                 B.Cu: refilling removes 18.0 mm² (KiCad 10.0.9)\n";
    assert!(ran.stderr.contains(first), "{ran:?}");

    let html = b.read("stale.html");
    let body = &html[html.find("</header>").unwrap()..];
    assert!(
        body[..200].contains("the copper fill is out of date"),
        "{body}"
    );
    assert!(!html.contains("are identical"), "{html}");

    let ran = same(&["--format", "md"]);
    assert!(!ran.stdout.contains("No differences found"), "{ran:?}");
    let beside = "**No differences in the plots.**\n\n⚠️ **The copper fill is out of date";
    assert!(ran.stdout.contains(beside), "{ran:?}");

    // For CI that wants to stop on it.
    let ran = same(&["--fail-on-stale-fill"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    let result =
        "no differences in the plots, but the copper fill is out of date — gate FAIL, exit 1";
    assert!(ran.stdout.contains(result), "{ran:?}");
    let ran = same(&["--format", "json", "--fail-on-stale-fill"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(json["any_changes"], false);
    assert_eq!(json["gate"]["stale_fill"], true);
    assert_eq!(json["gate"]["passed"], false);
    assert_eq!(json["warnings"][0], json["native"]["stale_fills"][0]);

    // One side only, with other changes.
    let ran = b.pair(&[]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stdout
            .contains("differences found\nBUT the copper fill"),
        "{ran:?}"
    );
    assert!(ran
        .stderr
        .contains("- in the old board, the copper fill is out of date"));
    assert!(!ran.stderr.contains("in the new board"), "{ran:?}");
    let ran = b.pair(&["--format", "md"]);
    assert!(
        ran.stdout[..300].contains("The copper fill is out of date"),
        "{ran:?}"
    );

    // What can't be checked is not taken for a fill that fits.
    fs::remove_file(b.path("old/main.kicad_pro")).unwrap();
    let ran = same(&[]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let beside = "result: no differences in the plots\nBUT the copper fill was not checked";
    assert!(ran.stdout.contains(beside), "{ran:?}");
    let ran = same(&["--fail-on-stale-fill"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains(".kicad_pro"), "{ran:?}");
    let ran = b.etchy(&[
        "plots-old/gerbers",
        "plots-new/gerbers",
        "--fail-on-stale-fill",
    ]);
    assert_eq!(ran.code, 2, "{ran:?}");
}

/// Names from a design can't write what they want on the terminal.
#[test]
fn characters_that_steer_the_terminal_are_spelled_out() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let bad = "a\u{1b}[2K\u{202e}b\u{200b}";
    let text = format!("(gr_text \"{bad}${{FILEPATH\" (at 5 5) (layer \"F.Cu\")) (segment");
    let board = b.read(PAIR[0]).replacen("(segment", &text, 1);
    b.write(PAIR[0], &board);
    for format in ["summary", "md"] {
        let ran = b.pair(&["--format", format]);
        let all = ran.stdout.clone() + &ran.stderr;
        assert!(all.contains("\\u{202e}"), "{ran:?}");
        assert!(!all.contains(['\u{1b}', '\u{202e}', '\u{200b}']), "{ran:?}");
    }
    // An error too.
    let ran = b.etchy(&["no\u{1b}[31m.kicad_pcb", PAIR[0]]);
    assert_eq!(ran.code, 2);
    assert!(
        !ran.stderr.contains('\u{1b}') && ran.stderr.contains("\\u{1b}"),
        "{ran:?}"
    );
}

#[test]
fn options_for_other_inputs_are_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.etchy(&[
        "plots-old/gerbers",
        "plots-new/gerbers",
        "--allow-unfilled-zones",
    ]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("KiCad boards only"), "{ran:?}");
    for option in [&["--dpi", "100"][..], &["--out", "x"]] {
        let ran = b.pair(option);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("PDF inputs only"), "{ran:?}");
    }
    // Refs where there is no repository, and files where refs belong.
    for (args, says) in [
        (
            &["a", "b", "new/main.kicad_pcb"][..],
            "not in a git repository",
        ),
        (&[PAIR[0], PAIR[1], "--git"], "with git refs"),
    ] {
        let ran = b.etchy(args);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains(says), "{ran:?}");
    }
    assert_eq!(b.read("log.txt"), "");
}

/// No program is run before both boards have been read, and none from their folders.
#[test]
fn no_program_of_a_design_is_run() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let mark = b.path("ran.txt");
    let plan = b.read("bin/kicad-cli.plan");
    fs::write(
        b.kicad().with_extension("plan"),
        format!("{plan}mark {}\n", mark.display()),
    )
    .unwrap();
    let text = b.read(PAIR[1]);
    b.write(PAIR[1], "(kicad_pcb");
    assert_eq!(b.pair(&[]).code, 2);
    assert!(!mark.exists());
    b.write(PAIR[1], &text);
    // KiCad's own folder beside the board of one side.
    b.write("bin/main.kicad_pcb", &text);
    let ran = b.etchy(&[PAIR[0], "bin/main.kicad_pcb"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("inside the design folder"), "{ran:?}");
    assert!(!mark.exists());
    assert_eq!(b.pair(&[]).code, 1);
    assert!(mark.exists());
}

/// A folder of Gerbers is read as before, also with a board in it, and with no KiCad. It only says
/// that the board is not compared.
#[test]
fn folder_with_a_board_file_reads_the_gerbers() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let folders = ["plots-old/gerbers", "plots-new/gerbers"];
    let before = run(b.0.path(), None, &[&folders[..], &["--json"]].concat());
    assert_eq!(before.code, 1, "{before:?}");
    b.write("plots-old/gerbers/main.kicad_pcb", &b.read(PAIR[0]));
    let after = run(b.0.path(), None, &[&folders[..], &["--json"]].concat());
    let parts = |ran: &Ran| {
        let mut report: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
        let warnings = report["warnings"].take().to_string();
        (report, warnings)
    };
    let (before, after) = (parts(&before), parts(&after));
    assert_eq!(before.0, after.0);
    assert!(!before.1.contains("main.kicad_pcb"), "{}", before.1);
    assert!(
        after.1.contains("old main.kicad_pcb: a KiCad board beside"),
        "{}",
        after.1
    );
    // And a folder that is named like a board.
    fs::rename(b.path("plots-old/gerbers"), b.path("x.kicad_pcb")).unwrap();
    let named = run(b.0.path(), None, &["x.kicad_pcb", folders[1], "--json"]);
    assert_eq!(after, parts(&named));
}

/// `snapshots/gerber.json` was written by etchy 0.4.0. A change of the format that is
/// wanted gets a new file.
#[test]
fn gerber_json_is_unchanged() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for (side, drill) in [("old", 1), ("new", 2)] {
        let holes = "X20.0Y-20.0\n".repeat(drill);
        let text = format!("M48\nMETRIC\nT1C0.300\n%\nG90\nT1\n{holes}M30\n");
        b.write(&format!("plots-{side}/gerbers/board-PTH.drl"), &text);
    }
    let folders = ["plots-old/gerbers", "plots-new/gerbers"];
    let gate = ["--json", "--gate-layers", "copper", "--fail-on-area", "9"];
    let ran = run(b.0.path(), None, &[&folders[..], &gate].concat());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots/gerber.json");
    if let Some(to) = env::var_os("ETCHY_KEEP_SNAPSHOT_INPUT") {
        fs::rename(b.0.path(), to).unwrap();
    }
    let expected = fs::read_to_string(path).unwrap_or_default();
    let expected = expected.replace("\"0.4.0\"", concat!("\"", env!("CARGO_PKG_VERSION"), "\""));
    assert_eq!(ran.stdout, expected.replace("\r\n", "\n"), "{ran:?}");
}

/// A check of the copper fill says nothing about changed objects, so they still fail the run.
#[test]
fn a_check_of_the_fill_does_not_hide_changed_objects() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let same = b.read("plots-old/gerbers/board-F_Cu.gtl");
    b.write("plots-new/gerbers/board-F_Cu.gtl", &same);
    let wide = b
        .read("old/main.kicad_pcb")
        .replace("(width 0.5)", "(width 0.6)");
    b.write("new/main.kicad_pcb", &wide.replace("side-old", "side-new"));
    let fill = "--fail-on-stale-fill";
    for (more, code) in [
        (&[][..], 1),
        (&[fill][..], 1),
        (&[fill, "--fail-on-objects", "0"][..], 1),
        (&[fill, "--fail-on-objects", "2"][..], 0),
        (&[fill, "--no-objects"][..], 0),
        (&[fill, "--fail-on-area", "5"][..], 0),
    ] {
        let ran = b.pair(more);
        assert!(ran.stdout.contains("0 of 5 layer(s) changed"), "{ran:?}");
        assert_eq!(ran.code, code, "{more:?}: {ran:?}");
        assert!(
            code == 0 || !ran.stdout.contains("PASS"),
            "{more:?}: {ran:?}"
        );
    }
}

/// KiCad 7 can't make the files, but etchy reads its boards.
#[test]
fn an_old_kicad_is_not_used() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let kicad = b.kicad();
    std::fs::write(kicad.with_extension("plan"), "version 7.0.11\n").unwrap();
    let board = "corpus/native/kicad/fixtures/kicad7/bottom_footprint.kicad_pcb";
    let board = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(board);
    let out = Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(b.path("old"))
        .args([&board, &board])
        .env_remove("ETCHY_KICAD_CLI")
        .env("PATH", kicad.parent().unwrap())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("Read with etchy's own reader"), "{said}");
    // It has no zones, so nothing is said about their fill.
    assert!(!said.contains("BUT"), "{said}");
}

#[test]
fn design_rules_that_are_not_followed_are_said() {
    let folder = tempfile::tempdir().unwrap();
    let board = "corpus/native/kicad/fixtures/kicad7/bottom_footprint.kicad_pcb";
    let board = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(board);
    for (name, by) in [("a", "0.05"), ("b", "0.3")] {
        std::fs::copy(&board, folder.path().join(format!("{name}.kicad_pcb"))).unwrap();
        let rule =
            format!("(version 1)\n(rule m (constraint solder_mask_expansion (opt {by}mm)))\n");
        std::fs::write(folder.path().join(format!("{name}.kicad_dru")), rule).unwrap();
    }
    let ran = run(folder.path(), None, &["a.kicad_pcb", "b.kicad_pcb"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stderr.contains("they are different for the two boards"),
        "{ran:?}"
    );
}

/// Two commits of a board are compared without a checkout and without KiCad.
#[test]
fn a_board_is_compared_between_git_refs() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let quiet = ["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];
        let out = Command::new("git")
            .args([&who[..], &quiet, args].concat())
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    fs::create_dir_all(repo.path().join("hw/rules")).unwrap();
    let board = repo.path().join("hw/main board.kicad_pcb");
    for (side, by) in [("old", "0.05"), ("new", "0.3")] {
        fs::copy(real(side), &board).unwrap();
        let rule = format!("(rule m (constraint solder_mask_expansion (opt {by}mm)))\n");
        fs::write(board.with_extension("kicad_dru"), rule).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", side]);
    }
    fs::remove_file(&board).unwrap();
    let etchy = |folder: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_etchy"))
            .current_dir(repo.path().join(folder))
            .args(args)
            .env_remove("ETCHY_KICAD_CLI")
            .output()
            .unwrap();
        Ran {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    };
    let ran = etchy("", &["HEAD~1", "HEAD", "hw/main board.kicad_pcb"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.stdout.contains("10 of 13 layer(s) changed"), "{ran:?}");
    assert!(
        ran.stdout.contains("objects changed: 9 footprints"),
        "{ran:?}"
    );
    assert!(ran.stderr.contains("they are different"), "{ran:?}");
    // The path is from the current folder.
    let ran = etchy("hw", &["HEAD", "HEAD", "main board.kicad_pcb"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    for (args, says) in [
        (
            &["HEAD~1", "HEAD", "hw/other.kicad_pcb"][..],
            "other.kicad_pcb",
        ),
        (&["HEAD~9", "HEAD", "hw/main board.kicad_pcb"], "HEAD~9"),
        (
            &[
                "HEAD~1",
                "HEAD",
                "hw/main board.kicad_pcb",
                "--board-reader",
                "kicad",
            ],
            "check out both revisions",
        ),
        (
            &["--git", "a.kicad_pcb", "b.kicad_pcb"],
            "give the KiCad board after them",
        ),
    ] {
        let ran = etchy("", args);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains(says), "{says}: {ran:?}");
    }
    // Without Git LFS there is only the note that stands for the board.
    fs::write(
        &board,
        "version https://git-lfs.github.com/spec/v1\noid sha256:0\nsize 1\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "lfs"]);
    let ran = etchy("", &["HEAD~1", "HEAD", "hw/main board.kicad_pcb"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("Git LFS"), "{ran:?}");
}
