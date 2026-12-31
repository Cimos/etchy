//! Comparing schematics from the command line, with a stand-in for KiCad.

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

/// Two revisions of a design with R1 on the net `A`, and a fake KiCad.
struct Bench(tempfile::TempDir);

impl Bench {
    fn new() -> Self {
        let bench = Self(tempfile::tempdir().unwrap());
        for side in ["old", "new"] {
            bench.write(
                &format!("{side}/main.kicad_sch"),
                r#"(kicad_sch (version 20250114) (generator_version "9.0") (uuid "x")
                (symbol (lib_id "L:R") (unit 1) (uuid "id") (property "Reference" "R1")))"#,
            );
            // The project file travels to KiCad with the design, so it says which
            // netlist the stand-in is to give.
            let netlist = bench.path(&format!("{side}.xml")).display().to_string();
            let project = serde_json::json!({ "test_netlist": netlist });
            bench.write(&format!("{side}/main.kicad_pro"), &project.to_string());
            bench.netlist(side, "1k", "A");
        }
        let kicad = bench.kicad();
        fs::copy(env!("CARGO_BIN_EXE_fake-kicad-cli"), &kicad).unwrap();
        let plan = "version 10.0.5\ncopy-named\n";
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

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn netlist(&self, side: &str, value: &str, net: &str) {
        let text = format!(
            r#"<export version="E"><design><tool>Eeschema 10.0.5</tool>
            <sheet name="/" tstamps="/"/></design><components><comp ref="R1">
            <value>{value}</value><libsource lib="L" part="R"/>
            <sheetpath names="/" tstamps="/"/><tstamps>id</tstamps>
            <units><unit name="A"><pins><pin num="1"/><pin num="2"/></pins></unit></units></comp>
            </components><nets><net name="{net}"><node ref="R1" pin="1"/><node ref="R1" pin="2"/>
            </net></nets></export>"#
        );
        self.write(&format!("{side}.xml"), &text);
    }

    fn etchy(&self, args: &[&str]) -> Ran {
        self.run_with(Some(&self.kicad()), args)
    }

    fn run_with(&self, kicad: Option<&Path>, args: &[&str]) -> Ran {
        let mut command = Command::new(env!("CARGO_BIN_EXE_etchy"));
        command.current_dir(self.0.path()).args(args);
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
}

#[derive(Debug)]
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

const PAIR: [&str; 2] = ["old/main.kicad_sch", "new/main.kicad_sch"];

#[test]
fn a_change_exits_1() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.netlist("new", "2k", "A");
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stdout.contains("~ R1         value 1k -> 2k\n"),
        "{ran:?}"
    );
    assert!(ran.stdout.contains("Read with KiCad 10.0.5\n"), "{ran:?}");
}

#[test]
fn no_change_exits_0() {
    let _one = one_at_a_time();
    let ran = Bench::new().etchy(&PAIR);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stdout.starts_with("No changes.\nRead 1 part and 1 net"),
        "{ran:?}"
    );
}

#[test]
fn only_made_up_names_exit_0() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.netlist("old", "1k", "Net-(R1-Pad1)");
    b.netlist("new", "1k", "Net-(R1-Pad2)");
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stdout.contains("1 made-up net name changed."),
        "{ran:?}"
    );
}

/// Not where KiCad is installed: the usual folders are always searched.
#[test]
fn missing_kicad_exits_2_and_names_the_variable() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.run_with(Some(&b.path("nowhere")), &PAIR);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("ETCHY_KICAD_CLI"), "{ran:?}");
    if !Path::new("/usr/bin/kicad-cli").exists() && cfg!(target_os = "linux") {
        let ran = b.run_with(None, &PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("ETCHY_KICAD_CLI"), "{ran:?}");
    }
}

#[test]
fn a_kicad_in_either_design_folder_is_not_run() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for side in ["old", "new"] {
        let inside = b.path(side).join(b.kicad().file_name().unwrap());
        fs::copy(b.kicad(), &inside).unwrap();
        let ran = b.run_with(Some(&inside), &PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("design folder"), "{ran:?}");
    }
}

#[test]
fn the_old_side_is_reported_first() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for side in ["old", "new"] {
        fs::remove_file(b.path(side).join("main.kicad_sch")).unwrap();
        fs::remove_file(b.path(side).join("main.kicad_pro")).unwrap();
    }
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        ran.stderr.contains("old revision") && !ran.stderr.contains("new revision"),
        "{ran:?}"
    );
}

/// The board beside a schematic is a second answer to what is connected. It never decides
/// whether the two revisions differ.
#[test]
fn a_board_beside_the_schematic_is_checked() {
    let b = Bench::new();
    let board = |second: &str| {
        format!(
            r#"(kicad_pcb (version 20241229) (net 0 "") (net 1 "X") (net 2 "Y")
            (footprint "R" (property "Reference" "R1")
              (pad "1" smd rect (net 1 "X")) (pad "2" smd rect {second})))"#
        )
    };
    let write = |side: &str, text: &str| b.write(&format!("{side}/main.kicad_pcb"), text);
    let sides = ["old/main.kicad_sch", "new/main.kicad_sch"];
    for side in ["old", "new"] {
        write(side, &board(r#"(net 1 "X")"#));
    }
    let ran = b.etchy(&sides);
    assert_eq!(ran.code, 0, "{ran:?}");
    let same = "  both: 2 pins agree with main.kicad_pcb.";
    assert!(ran.stdout.contains(same), "{ran:?}");

    write("new", &board(r#"(net 2 "Y")"#));
    let ran = b.etchy(&sides);
    assert_eq!(ran.code, 0, "{ran:?}");
    let mut lines = ran.stdout.lines();
    assert_eq!(lines.next(), Some("CHECKED AGAINST THE BOARD"), "{ran:?}");
    assert!(lines
        .next()
        .unwrap()
        .starts_with("! The boards of the two revisions do not agree"));
    assert!(ran
        .stdout
        .contains("new: joined on the schematic, apart on the board: A is X, Y"));
    assert!(ran.stdout.contains("(R1.1 / R1.2)"), "{ran:?}");
    let json = b.etchy(&["--json", sides[0], sides[1]]);
    let json: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(json["new"]["boards"][0]["check"]["pins_apart"], 2);
    assert_eq!(json["any_changes"], false);

    // A board that can't be read stops nothing.
    write("new", "(kicad_pcb (footprint");
    let ran = b.etchy(&sides);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stdout.contains("new: main.kicad_pcb not checked:"),
        "{ran:?}"
    );
    assert!(ran.stdout.contains("can't be read"), "{ran:?}");
}

#[test]
fn schematic_against_a_folder_exits_2() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write("file.pdf", "%PDF-1.4");
    for pair in [
        ["old/main.kicad_sch", "new"],
        ["old", "new/main.kicad_sch"],
        ["old/main.kicad_sch", "file.pdf"],
        ["file.pdf", "new/main.kicad_sch"],
    ] {
        let ran = b.etchy(&pair);
        assert_eq!(ran.code, 2, "{pair:?} {ran:?}");
        assert!(ran.stderr.contains("schematic"), "{pair:?} {ran:?}");
    }
}

#[test]
fn copper_options_are_refused() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.write(
        "w.toml",
        "[[waiver]]\nlayer = \"top-copper\"\nbox = [0.0, 0.0, 1.0, 1.0]\nreason = \"x\"\n",
    );
    for option in [
        &["--svg", "out"][..],
        &["--waivers", "w.toml"],
        &["--fail-on-area", "1"],
        &["--fail-on-regions", "1"],
        &["--gate-layers", "copper"],
        &["--dpi", "300"],
        &["--out", "out"],
        &["--min-region-px", "2"],
        &["--git"],
    ] {
        let ran = b.etchy(&[&PAIR, option].concat());
        assert_eq!(ran.code, 2, "{option:?} {ran:?}");
        assert!(ran.stderr.contains(option[0]), "{option:?} {ran:?}");
        assert!(ran.stdout.is_empty(), "{option:?} {ran:?}");
    }
    assert!(!b.path("out").exists());
    // A folder in the repository, with two git refs.
    let ran = b.etchy(&["v1", "v2", "hw/main.kicad_sch"]);
    assert_eq!(ran.code, 2);
    assert!(ran.stderr.contains("git"), "{ran:?}");
}

#[test]
fn json_is_a_circuit_report() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for option in [&["--format", "json"][..], &["--json"]] {
        let ran = b.etchy(&[&PAIR, option].concat());
        let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
        assert_eq!(json["kind"], "circuit");
        assert_eq!(json["old"]["label"], "old/main.kicad_sch");
    }
}

#[test]
fn markdown_and_html_work() {
    let _one = one_at_a_time();
    let b = Bench::new();
    b.netlist("new", "2k", "A");
    let ran = b.etchy(&[&PAIR[..], &["--format", "md", "--html", "out.html"]].concat());
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stdout.contains("| `~` | R1 | value 1k -&gt; 2k |"),
        "{ran:?}"
    );
    let html = fs::read_to_string(b.path("out.html")).unwrap();
    assert!(html.contains("value 1k -&gt; 2k"), "{html}");
}

#[test]
fn kicad_pro_works() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let ran = b.etchy(&["old/main.kicad_pro", "new/main.kicad_sch"]);
    assert_eq!(ran.code, 0, "{ran:?}");
}

#[test]
fn boards_say_not_yet() {
    let _one = one_at_a_time();
    let b = Bench::new();
    for name in ["a.PcbDoc", "b.pcbdoc"] {
        b.write(name, "x");
        for pair in [[name, name], [name, "old"], ["old/main.kicad_sch", name]] {
            let ran = b.etchy(&pair);
            assert_eq!(ran.code, 2, "{pair:?} {ran:?}");
            assert!(ran.stderr.contains("can't open"), "{pair:?} {ran:?}");
            assert!(ran.stderr.contains(name), "{pair:?} {ran:?}");
        }
    }
}

/// Ctrl+C goes to etchy alone, so etchy has to stop KiCad and clean up, whatever it
/// is doing. `folders` is how many temporary folders there are at that moment.
#[cfg(target_os = "linux")]
fn stops_on_ctrl_c(plan: &str, expected: usize) {
    use std::time::Duration;
    let _one = one_at_a_time();
    let b = Bench::new();
    // A script that starts the real program, which must not be left running.
    let real = b.path("real").join("kicad-cli");
    fs::create_dir_all(b.path("real")).unwrap();
    fs::copy(b.kicad(), &real).unwrap();
    fs::write(real.with_extension("plan"), plan).unwrap();
    fs::remove_file(b.kicad()).unwrap();
    let script = format!("#!/bin/sh\n\"{}\" \"$@\"\nexit $?\n", real.display());
    fs::write(b.kicad(), script).unwrap();
    let runs = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    fs::set_permissions(b.kicad(), runs).unwrap();

    fs::create_dir(b.path("tmp")).unwrap();
    let folders = || fs::read_dir(b.path("tmp")).unwrap().count();
    let mut child = Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(b.0.path())
        .args(PAIR)
        .env("ETCHY_KICAD_CLI", b.kicad())
        .env("TMPDIR", b.path("tmp"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let wait = |until: &dyn Fn() -> bool| {
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            until()
        })
    };
    // Linux refuses to write to a program that is running.
    let stopped = || fs::OpenOptions::new().write(true).open(&real).is_ok();
    assert!(wait(&|| folders() == expected && !stopped()));
    let pid = child.id().to_string();
    let sent = Command::new("kill").args(["-INT", &pid]).status().unwrap();
    assert!(sent.success());
    assert_eq!(child.wait().unwrap().code(), Some(2));
    assert_eq!(folders(), 0);
    assert!(wait(&stopped));
}

#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_stops_kicad_and_cleans_up() {
    // Each side has a folder for its copy and one for KiCad to run in.
    stops_on_ctrl_c("version 10.0.5\nsleep 100\n", 4);
}

#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_during_the_version_check_cleans_up_too() {
    stops_on_ctrl_c("slow-version 100\n", 1);
}

#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_after_kicad_has_finished_gives_no_result() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let plan = "version 10.0.5\ncopy-named\ninterrupt\n";
    fs::write(b.kicad().with_extension("plan"), plan).unwrap();
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        ran.stdout.is_empty() && ran.stderr.contains("cancelled"),
        "{ran:?}"
    );
}

/// The design is opened through a link, and `PATH` leads to a program that came
/// with it, or with a sheet it uses from another folder.
#[cfg(unix)]
#[test]
fn a_kicad_behind_a_linked_design_is_not_run() {
    use std::os::unix::fs::symlink;
    let _one = one_at_a_time();
    let b = Bench::new();
    fs::create_dir_all(b.path("links")).unwrap();
    symlink(b.path("old"), b.path("links/folder")).unwrap();
    symlink(b.path("old/main.kicad_sch"), b.path("links/file.kicad_sch")).unwrap();
    b.write(
        "shared/user.kicad_sch",
        r#"(kicad_sch (version 20250114) (uuid "y") (sheet (uuid "sub")
        (property "Sheetname" "s") (property "Sheetfile" "../old/main.kicad_sch")))"#,
    );
    let inside = b.path("old").join(b.kicad().file_name().unwrap());
    fs::copy(b.kicad(), &inside).unwrap();
    for design in [
        "links/folder/main.kicad_sch",
        "links/file.kicad_sch",
        "shared/user.kicad_sch",
    ] {
        let ran = b.run_with(Some(&inside), &[design, "new/main.kicad_sch"]);
        assert_eq!(ran.code, 2, "{design} {ran:?}");
        assert!(ran.stderr.contains("design folder"), "{design} {ran:?}");
    }
}

/// KiCad gets no way to a program that came with either design, for its version or for
/// the netlist.
#[cfg(unix)]
#[test]
fn a_design_on_path_is_not_passed_to_kicad() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let real = b.path("real").join("kicad-cli");
    fs::create_dir_all(b.path("real")).unwrap();
    fs::copy(b.kicad(), &real).unwrap();
    let plan = "version 10.0.5\ncopy-named\n";
    fs::write(real.with_extension("plan"), plan).unwrap();
    fs::remove_file(b.kicad()).unwrap();
    let log = b.path("log");
    let script = format!(
        "#!/bin/sh\necho \"$PATH;$PYTHONPATH;$KEPT\" >> \"{}\"\nexec \"{}\" \"$@\"\n",
        log.display(),
        real.display()
    );
    fs::write(b.kicad(), script).unwrap();
    let runs = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    fs::set_permissions(b.kicad(), runs).unwrap();
    let path = [
        b.path("old"),
        "".into(),
        b.path("new"),
        ".".into(),
        "/usr/bin".into(),
    ];
    let out = Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(b.0.path())
        .args(PAIR)
        .env("ETCHY_KICAD_CLI", b.kicad())
        .env("PATH", env::join_paths(path).unwrap())
        .env("PYTHONPATH", b.path("new"))
        .env("KEPT", "yes")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{error}");
    let log = fs::read_to_string(log).unwrap();
    assert_eq!(log, "/usr/bin;;yes\n".repeat(3));
}

/// No program is run, not even for its version, until both designs are known: the
/// program could be in a folder that only the unreadable part would have named.
#[test]
fn nothing_runs_while_a_design_can_not_be_read() {
    let _one = one_at_a_time();
    let sub = r#"(kicad_sch (version 20250114) (uuid "y") (sheet (uuid "s1")
        (property "Sheetname" "s") (property "Sheetfile" "../shared/x.kicad_sch"))
        (sheet (uuid "s2") (property "Sheetname" "t") (property "Sheetfile" "gone.kicad_sch")))"#;
    for (bad, good) in [("old", "new"), ("new", "old")] {
        let b = Bench::new();
        b.write(
            "shared/x.kicad_sch",
            r#"(kicad_sch (version 20250114) (uuid "z"))"#,
        );
        b.write(&format!("{bad}/main.kicad_sch"), sub);
        let kicad = b.path("shared").join(b.kicad().file_name().unwrap());
        fs::copy(b.kicad(), &kicad).unwrap();
        let mark = b.path("mark");
        let plan = format!("version 10.0.5\nmark {}\n", mark.display());
        fs::write(kicad.with_extension("plan"), plan).unwrap();
        let ran = b.run_with(Some(&kicad), &PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        // The message is about the design and the side it is on.
        assert!(ran.stderr.contains("gone.kicad_sch is missing"), "{ran:?}");
        assert!(ran.stderr.contains(&format!("{bad} revision")), "{ran:?}");
        assert!(!ran.stderr.contains(&format!("{good} revision")), "{ran:?}");
        assert!(!ran.stderr.to_lowercase().contains("kicad-cli"), "{ran:?}");
        assert!(!mark.exists(), "the program was run");
    }
}

/// Four small files that stand for over a million symbols.
#[cfg(target_os = "linux")]
#[test]
fn a_design_that_expands_without_end_is_refused_in_little_memory() {
    let _one = one_at_a_time();
    let b = Bench::new();
    let symbols: String = (0..1000)
        .map(|n| format!(r#"(symbol (lib_id "L:R") (uuid "r{n}") (property "Reference" "R{n}"))"#))
        .collect();
    for (name, next) in [("main", "1"), ("1", "2"), ("2", "3"), ("3", "")] {
        let subs: String = (0..10)
            .filter(|_| !next.is_empty())
            .map(|n| {
                format!(
                    r#"(sheet (uuid "s{n}") (property "Sheetname" "s{n}")
                    (property "Sheetfile" "{next}.kicad_sch"))"#
                )
            })
            .collect();
        let text = format!(r#"(kicad_sch (version 20250114) (uuid "{name}") {symbols} {subs})"#);
        b.write(&format!("old/{name}.kicad_sch"), &text);
    }
    // 300 MB of address space for everything, threads included.
    let started = std::time::Instant::now();
    let out = Command::new("sh")
        .current_dir(b.0.path())
        .env("ETCHY_KICAD_CLI", b.kicad())
        .args([
            "-c",
            "ulimit -v 300000; exec \"$0\" \"$@\"",
            env!("CARGO_BIN_EXE_etchy"),
        ])
        .args(PAIR)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(error.contains("over 200000 symbols"), "{error}");
    assert!(started.elapsed().as_secs() < 10);
}

/// Reports and comments are passed on, so they do not name the folders of the user.
#[test]
fn a_report_does_not_have_the_whole_path() {
    let b = Bench::new();
    let [old, new] = PAIR.map(|p| b.path(p).display().to_string());
    let ran = b.etchy(&[&old, &new, "--format", "md", "--html", "out.html"]);
    let html = std::fs::read_to_string(b.path("out.html")).unwrap();
    let folder = b.0.path().file_name().unwrap().to_str().unwrap();
    for text in [&ran.stdout, &html] {
        assert!(
            text.contains("old/main") && text.contains("new/main"),
            "{text}"
        );
        assert!(!text.contains(folder), "{text}");
    }
}
