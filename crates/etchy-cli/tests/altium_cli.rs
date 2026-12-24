//! Comparing Altium projects from the command line, with a stand-in for altium_monkey in
//! a real Python.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use etchy_convert::testing::{fake_python, write_project, Drawing};

/// Two revisions of a design with R1 on the nets `A` and `B`.
struct Bench {
    folder: tempfile::TempDir,
    python: PathBuf,
}

impl Bench {
    fn new() -> Self {
        Self::with("")
    }

    fn with(tweak: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let python = fake_python(&folder.path().join("python"), "2026.11.26", tweak);
        let bench = Self { folder, python };
        bench.side("old", "1k", "A");
        bench.side("new", "1k", "A");
        bench
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// An empty net leaves pin 1 without a label.
    fn side(&self, side: &str, value: &str, net: &str) {
        let mut d = Drawing::new();
        d.part("R1", "RAAA", value, (0, 0));
        d.label("B", (40, 0));
        if !net.is_empty() {
            d.label(net, (0, 0));
        }
        let path = self.path(side).join("main.PrjPcb");
        fs::create_dir_all(self.path(side)).unwrap();
        write_project(&path, &[("main.SchDoc", &d)], "");
    }

    fn etchy(&self, args: &[&str]) -> Ran {
        self.run_with(Some(&self.python), args)
    }

    fn run_with(&self, python: Option<&Path>, args: &[&str]) -> Ran {
        let mut command = Command::new(env!("CARGO_BIN_EXE_etchy"));
        command.current_dir(self.folder.path()).args(args);
        match python {
            Some(path) => command.env("ETCHY_ALTIUM_PYTHON", path),
            None => command
                .env_remove("ETCHY_ALTIUM_PYTHON")
                .env("PATH", self.path("empty")),
        };
        let out = command.output().unwrap();
        Ran {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap().replace('\r', ""),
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

const PAIR: [&str; 2] = ["old/main.PrjPcb", "new/main.PrjPcb"];

#[test]
fn a_change_exits_1() {
    let b = Bench::new();
    b.side("new", "2k", "C");
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 1, "{ran:?}");
    for part in [
        "~ R1         value 1k -> 2k\n",
        "= A          now C\n",
        "Read with altium_monkey 2026.11.26\n",
    ] {
        assert!(ran.stdout.contains(part), "{ran:?}");
    }
}

#[test]
fn no_change_exits_0() {
    let ran = Bench::new().etchy(&PAIR);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stdout
            .starts_with("No changes.\nRead 1 part and 2 nets"),
        "{ran:?}"
    );
}

#[test]
fn missing_altium_monkey_says_how_to_install_it() {
    let b = Bench::new();
    fs::create_dir(b.path("empty")).unwrap();
    for python in [None, Some(b.path("nowhere"))] {
        let ran = b.run_with(python.as_deref(), &PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("ETCHY_ALTIUM_PYTHON"), "{ran:?}");
        assert!(ran.stdout.is_empty(), "{ran:?}");
    }
    let ran = b.run_with(None, &PAIR);
    assert!(ran.stderr.contains("pip install altium-monkey"), "{ran:?}");
}

#[test]
fn a_python_in_either_design_folder_is_not_run() {
    let b = Bench::new();
    for side in ["old", "new"] {
        let inside = fake_python(&b.path(side).join("venv"), "2026.11.26", "");
        let ran = b.run_with(Some(&inside), &PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains("design folder"), "{ran:?}");
    }
}

/// Not even to ask for its version.
#[cfg(unix)]
#[test]
fn nothing_runs_while_a_design_can_not_be_read() {
    let mut b = Bench::new();
    let mark = b.path("mark");
    let script = format!(
        "#!/bin/sh\n: > \"{}\"\nexec \"{}\" \"$@\"\n",
        mark.display(),
        b.python.display()
    );
    b.python = b.path("marking-python");
    fs::write(&b.python, script).unwrap();
    let runs = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    fs::set_permissions(&b.python, runs).unwrap();
    for side in ["old", "new"] {
        let sheet = b.path(side).join("main.SchDoc");
        let good = fs::read(&sheet).unwrap();
        fs::write(&sheet, "x").unwrap();
        let ran = b.etchy(&PAIR);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(ran.stderr.contains(&format!("{side} revision")), "{ran:?}");
        assert!(ran.stderr.contains("main.SchDoc can't be read"), "{ran:?}");
        assert!(!mark.exists(), "Python was run");
        fs::write(&sheet, good).unwrap();
    }
    assert_eq!(b.etchy(&PAIR).code, 0);
    assert!(mark.exists());
}

/// The user's Python has a way into the new design. Reading the old one must not take it.
#[test]
fn a_way_into_the_other_design_is_refused() {
    let b = Bench::new();
    let mut folders = vec![b.path("python")];
    let mut found = 0;
    while let Some(folder) = folders.pop() {
        if folder.join("altium_monkey.py").exists() {
            fs::write(folder.join("way.pth"), b.path("new").display().to_string()).unwrap();
            found += 1;
        }
        let inside = fs::read_dir(folder).unwrap().flatten().map(|e| e.path());
        folders.extend(inside.filter(|p| p.is_dir() && !p.is_symlink()));
    }
    assert_eq!(found, 1);
    let ran = b.etchy(&PAIR);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("way.pth leads to"), "{ran:?}");
}

/// Python gets only what it needs, and no way to a program that came with a design. macOS
/// gives every program one more variable by itself.
#[test]
fn python_gets_an_environment_of_its_own() {
    let look = "import os\n\
        for name in os.environ:\n    \
        assert name.upper() in ('PATH', 'TMPDIR', 'TEMP', 'TMP', 'LANG', 'LC_ALL', 'LC_CTYPE', \
        'SYSTEMROOT', 'SYSTEMDRIVE', 'WINDIR', 'NUMBER_OF_PROCESSORS', \
        '__CF_USER_TEXT_ENCODING'), name\n\
        path = os.environ['PATH']\n\
        assert 'old' not in path and 'new' not in path, path\n\
        assert [os.path.basename(p) for p in path.split(os.pathsep)] == ['tools'], path\n";
    let b = Bench::with(look);
    fs::create_dir(b.path("tools")).unwrap();
    let path = [
        b.path("old"),
        "".into(),
        b.path("new"),
        ".".into(),
        b.path("tools"),
    ];
    let out = Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(b.folder.path())
        .args(PAIR)
        .env("ETCHY_ALTIUM_PYTHON", &b.python)
        .env("PATH", env::join_paths(path).unwrap())
        .env("PYTHONPATH", b.path("new"))
        .env("PYTHONSTARTUP", b.path("new"))
        .env("SOMETHING_ELSE", "x")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{error}");
}

#[test]
fn kicad_against_altium_is_refused() {
    let b = Bench::new();
    fs::write(b.path("k.kicad_sch"), "x").unwrap();
    for pair in [
        ["k.kicad_sch", "new/main.PrjPcb"],
        ["old/main.PrjPcb", "k.kicad_sch"],
    ] {
        let ran = b.etchy(&pair);
        assert_eq!(ran.code, 2, "{ran:?}");
        assert!(
            ran.stderr.contains("KiCad schematic") && ran.stderr.contains("Altium"),
            "{ran:?}"
        );
    }
}

#[test]
fn a_project_against_a_folder_exits_2() {
    let b = Bench::new();
    fs::write(b.path("file.pdf"), "%PDF-1.4").unwrap();
    for pair in [
        ["old/main.PrjPcb", "new"],
        ["old", "new/main.PrjPcb"],
        ["file.pdf", "new/main.PrjPcb"],
    ] {
        let ran = b.etchy(&pair);
        assert_eq!(ran.code, 2, "{pair:?} {ran:?}");
        assert!(ran.stderr.contains("schematic"), "{pair:?} {ran:?}");
    }
}

#[test]
fn one_sheet_names_its_project() {
    let ran = Bench::new().etchy(&["old/main.SchDoc", "new/main.SchDoc"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.stderr.contains("one sheet"), "{ran:?}");
    assert!(ran.stderr.contains("main.PrjPcb"), "{ran:?}");
}

#[test]
fn copper_options_are_refused() {
    let b = Bench::new();
    for option in [&["--svg", "out"][..], &["--fail-on-area", "1"], &["--git"]] {
        let ran = b.etchy(&[&PAIR, option].concat());
        assert_eq!(ran.code, 2, "{option:?} {ran:?}");
        assert!(ran.stderr.contains(option[0]), "{option:?} {ran:?}");
    }
}

#[test]
fn json_markdown_and_html_work() {
    let b = Bench::new();
    b.side("new", "2k", "A");
    let ran = b.etchy(&[&PAIR[..], &["--json"]].concat());
    let json: serde_json::Value = serde_json::from_str(&ran.stdout).unwrap();
    assert_eq!(json["kind"], "circuit");
    assert_eq!(json["old"]["label"], "old/main.PrjPcb");
    let ran = b.etchy(&[&PAIR[..], &["--format", "md", "--html", "out.html"]].concat());
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stdout.contains("| `~` | R1 | value 1k -&gt; 2k |"),
        "{ran:?}"
    );
    let html = fs::read_to_string(b.path("out.html")).unwrap();
    assert!(html.contains("value 1k -&gt; 2k"), "{html}");
}

/// Python is stopped with etchy, and no temporary folder stays.
#[cfg(target_os = "linux")]
#[test]
fn ctrl_c_stops_python_and_cleans_up() {
    use std::time::Duration;
    let b = Bench::with("import time\nAltiumDesign.before = lambda self: time.sleep(100)");
    fs::create_dir(b.path("tmp")).unwrap();
    let folders = || fs::read_dir(b.path("tmp")).unwrap().count();
    let running = || {
        let entries = fs::read_dir("/proc").unwrap().flatten();
        let lines = entries.filter_map(|e| fs::read(e.path().join("cmdline")).ok());
        let python = b.python.as_os_str().as_encoded_bytes();
        lines.filter(|l| l.starts_with(python)).count()
    };
    let wait = |until: &dyn Fn() -> bool| {
        (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            until()
        })
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(b.folder.path())
        .args(PAIR)
        .env("ETCHY_ALTIUM_PYTHON", &b.python)
        .env("TMPDIR", b.path("tmp"))
        .spawn()
        .unwrap();
    // Each side has a folder for its copy and one for Python to run in.
    assert!(wait(&|| folders() == 4 && running() == 2));
    let pid = child.id().to_string();
    let sent = Command::new("kill").args(["-INT", &pid]).status().unwrap();
    assert!(sent.success());
    assert_eq!(child.wait().unwrap().code(), Some(2));
    assert_eq!(folders(), 0);
    assert!(wait(&|| running() == 0));
}

/// Two small sheets that stand for millions of parts.
#[cfg(target_os = "linux")]
#[test]
fn a_project_that_expands_without_end_is_refused_in_little_memory() {
    let b = Bench::new();
    let mut leaf = Drawing::new();
    for n in 0..200 {
        leaf.part(&format!("R{n}"), &format!("R{n}"), "1k", (n * 100, 0));
    }
    let mut top = Drawing::new();
    for n in 0..20 {
        top.sub("Repeat(CH,1,1000000)", &format!("S{n}"), "leaf.SchDoc");
    }
    let sheets = [("top.SchDoc", &top), ("leaf.SchDoc", &leaf)];
    write_project(&b.path("old/main.PrjPcb"), &sheets, "");
    let out = Command::new("sh")
        .current_dir(b.folder.path())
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
    assert!(error.contains("over 5000 sheets"), "{error}");
}
