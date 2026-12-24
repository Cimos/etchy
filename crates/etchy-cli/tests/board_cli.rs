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

#[test]
fn a_changed_board_exits_1() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.pair(&[]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.stdout.contains("1 of 5 layer(s) changed"), "{ran:?}");
    let line = "Read with KiCad 10.0.9. Layers left out: F.Fab.\n";
    assert!(ran.stdout.ends_with(line), "{ran:?}");
    assert!(ran.stderr.contains("- old KiCad: Font 'X' not found"));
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
    let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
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
        warnings.contains("old KiCad: Font 'X' not found"),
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
    let zone = r#"(zone (net "GND") (layer "B.Cu") (connect_pads (clearance 0.2)) (fill yes)
        (polygon (pts (xy 20 0) (xy 29 0) (xy 29 9) (xy 20 9)))
        (filled_polygon (layer "B.Cu") (pts (xy 20 0) (xy 29 0) (xy 29 9) (xy 20 9))))"#;
    let old = b.read(PAIR[0]);
    let old = old.replacen("(segment", &format!("{zone} (segment"), 1);
    b.write(PAIR[0], &old);
    let track = r#"(segment (start 23 3) (end 25 3) (width 0.2) (layer "B.Cu") (net "SDA"))"#;
    b.write(
        "moved/main.kicad_pcb",
        &old.replacen("(segment", &format!("{track} (segment"), 1),
    );
    let plot = gerber("Copper,L2,Bot", &[(20, 0), (29, 9), (23, 3), (25, 3)]);
    b.write("plots-old/gerbers/board-B_Cu.gbl", &plot);
    let args = |more: &[&'static str]| [&[PAIR[0], "moved/main.kicad_pcb"][..], more].concat();

    let clean = b.etchy(&[PAIR[0], PAIR[0]]);
    assert!(
        clean.stdout.contains("result: no differences\n"),
        "{clean:?}"
    );
    assert!(!clean.stdout.contains("out of date"), "{clean:?}");

    let ran = b.etchy(&args(&["--html", "stale.html"]));
    assert_eq!(ran.code, 0, "{ran:?}");
    let beside = "result: no differences in the plots\nBUT the copper fill may be out of date";
    assert!(ran.stdout.contains(beside), "{ran:?}");
    assert!(
        ran.stdout.contains("refill all zones in KiCad (B)"),
        "{ran:?}"
    );
    let first = "warnings:\n  - in the new board, the copper fill of the zone GND on B.Cu";
    assert!(ran.stderr.contains(first), "{ran:?}");
    assert!(
        ran.stderr.contains("a track of SDA at 23.00, 3.00 mm"),
        "{ran:?}"
    );

    let html = b.read("stale.html");
    let body = &html[html.find("</header>").unwrap()..];
    assert!(
        body[..200].contains("the copper fill may be out of date"),
        "{body}"
    );
    assert!(!html.contains("are identical"), "{html}");

    let ran = b.etchy(&args(&["--format", "md"]));
    assert!(!ran.stdout.contains("No differences found"), "{ran:?}");
    let beside = "**No differences in the plots.**\n\n⚠️ **The copper fill may be out of date";
    assert!(ran.stdout.contains(beside), "{ran:?}");

    let ran = b.etchy(&args(&["--format", "json"]));
    assert_eq!(ran.code, 0, "{ran:?}");
    let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(json["any_changes"], false);
    let said = json["native"]["stale_fills"][0].as_str().unwrap();
    assert!(said.contains("the zone GND on B.Cu"));
    assert_eq!(json["warnings"][0], said);

    // With other changes, beside those.
    b.write(
        PAIR[1],
        &b.read(PAIR[1])
            .replacen("(segment", &format!("{zone} {track} (segment"), 1),
    );
    b.write("plots-new/gerbers/board-B_Cu.gbl", &plot);
    let ran = b.pair(&[]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stdout
            .contains("differences found\nBUT the copper fill"),
        "{ran:?}"
    );
    let ran = b.pair(&["--format", "md"]);
    assert!(
        ran.stdout[..300].contains("The copper fill may be out of date"),
        "{ran:?}"
    );
}

/// Text that is drawn as it is written has a number for its values in the plot, so a
/// change of them is a change of its layer.
#[test]
fn a_change_behind_text_drawn_as_written_is_one_of_its_layer() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let with = |layer: &str| {
        let text = format!(r#"(gr_text "${{${{A}}}}" (at 5 5) (layer "{layer}")) (segment"#);
        for (side, value) in [("old", "REV1"), ("new", "REV2")] {
            let board = format!("{side}/main.kicad_pcb");
            let plain = b.read(&board);
            let plain = plain.replacen("(end 25 10)", "(end 20 10)", 1);
            let from = plain.find("(segment").unwrap();
            let start = plain.find("(gr_text \"${").unwrap_or(from);
            let new = format!(
                "{}{text}{}",
                &plain[..start],
                &plain[from + "(segment".len()..]
            );
            b.write(&board, &new);
            let project = format!(r#"{{ "text_variables": {{ "A": "{value}" }} }}"#);
            b.write(&format!("{side}/main.kicad_pro"), &project);
        }
    };
    with("F.Cu");
    let line = "changed on F.Cu: the text \"${${A}}\", old \"${REV1}\", new \"${REV2}\"";
    let ran = b.pair(&["--html", "text.html"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr.contains(&format!("warnings:\n  - {line}")),
        "{ran:?}"
    );
    assert!(ran.stdout.contains("result: differences found"), "{ran:?}");
    assert!(b.read("text.html").contains("changed on F.Cu"));
    assert!(b
        .pair(&["--format", "md"])
        .stdout
        .contains("changed on F.Cu"));
    assert_eq!(b.pair(&["--gate-layers", "copper"]).code, 1);
    assert_eq!(b.pair(&["--gate-layers", "silk"]).code, 0);
    let ran = b.pair(&["--format", "json", "--gate-layers", "copper"]);
    let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    let change = &json["native"]["text_changes"][0];
    assert_eq!(change["layer"], "F.Cu");
    assert_eq!(
        (&change["old"], &change["new"]),
        (&"${REV1}".into(), &"${REV2}".into())
    );
    assert_eq!(json["gate"]["passed"], false, "{json}");

    // The plots of B.Cu are the same. Something could be over the text, but whatever it
    // is, there is no result.
    with("B.Cu");
    for more in [&[][..], &["--gate-layers", "silk"]] {
        let ran = b.pair(more);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("does not show in the plot"), "{ran:?}");
    }
    assert_eq!(b.etchy(&[PAIR[0], PAIR[0]]).code, 0);
}

/// Names from a design can't write what they want on the terminal.
#[test]
fn characters_that_steer_the_terminal_are_spelled_out() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let bad = "a\u{1b}[2K\u{202e}b\u{200b}";
    let text = format!("(gr_text \"{bad}${{${{A}}}}\" (at 5 5) (layer \"F.Cu\")) (segment");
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
    for args in [
        &["a", "b", "new/main.kicad_pcb"][..],
        &[PAIR[0], PAIR[1], "--git"],
    ] {
        let ran = b.etchy(args);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("git refs"), "{ran:?}");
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

/// A folder of Gerbers is read as before, also with a board in it, and with no KiCad.
#[test]
fn folder_with_a_board_file_reads_the_gerbers() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let folders = ["plots-old/gerbers", "plots-new/gerbers"];
    let before = run(b.0.path(), None, &[&folders[..], &["--json"]].concat());
    assert_eq!(before.code, 1, "{before:?}");
    b.write("plots-old/gerbers/main.kicad_pcb", &b.read(PAIR[0]));
    let after = run(b.0.path(), None, &[&folders[..], &["--json"]].concat());
    assert_eq!(before.stdout, after.stdout);
    // And a folder that is named like a board.
    fs::rename(b.path("plots-old/gerbers"), b.path("x.kicad_pcb")).unwrap();
    let named = run(b.0.path(), None, &["x.kicad_pcb", folders[1], "--json"]);
    assert_eq!(before.stdout, named.stdout);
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
