//! Finding and running a tool, with a stand-in for `kicad-cli`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use etchy_convert::{find_kicad_in, run, Cancel, ConvertError, FindOptions, Places, Tool};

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

/// Puts a copy of the fake tool, called `kicad-cli`, in `folder`.
fn install(folder: &Path, plan: &str) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join(format!("kicad-cli{}", env::consts::EXE_SUFFIX));
    fs::copy(fake(), &path).unwrap();
    fs::write(path.with_extension("plan"), plan).unwrap();
    path
}

fn tool(folder: &Path, plan: &str) -> Tool {
    let path = install(folder, plan);
    Tool {
        path,
        name: "KiCad".into(),
        version: "10.0.5".into(),
    }
}

fn places(path: &[&Path]) -> Places {
    Places {
        variable: None,
        path: Some(env::join_paths(path).unwrap()),
        folders: vec![],
        current: None,
    }
}

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn explicit_beats_path() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let on_path = t.path().join("path");
    install(&on_path, "version 9.0.1");
    let mine = install(&t.path().join("mine"), "version 10.0.5");
    let variable = install(&t.path().join("variable"), "version 9.0.7");

    let mut places = places(&[&on_path]);
    let mut options = FindOptions::default();
    assert_eq!(find_kicad_in(&options, &places).unwrap().version, "9.0.1");
    places.variable = Some(variable.into());
    assert_eq!(find_kicad_in(&options, &places).unwrap().version, "9.0.7");
    options.explicit = Some(mine.clone());
    let found = find_kicad_in(&options, &places).unwrap();
    assert_eq!((found.path, &*found.version), (mine, "10.0.5"));
}

#[test]
fn bad_explicit_path_is_an_error() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let on_path = t.path().join("path");
    install(&on_path, "");
    let missing = t.path().join("missing");
    let options = FindOptions {
        explicit: Some(missing.clone()),
        ..FindOptions::default()
    };
    let e = find_kicad_in(&options, &places(&[&on_path]))
        .unwrap_err()
        .to_string();
    assert!(e.contains(missing.to_str().unwrap()), "{e}");

    let mut with_variable = places(&[&on_path]);
    with_variable.variable = Some(missing.into());
    let e = find_kicad_in(&FindOptions::default(), &with_variable)
        .unwrap_err()
        .to_string();
    assert!(e.contains("ETCHY_KICAD_CLI"), "{e}");

    // A program that is there but isn't KiCad.
    let not_kicad = install(&t.path().join("other"), "version hello");
    let options = FindOptions {
        explicit: Some(not_kicad),
        ..FindOptions::default()
    };
    assert!(find_kicad_in(&options, &places(&[&on_path])).is_err());
}

#[test]
fn tool_in_the_design_folder_is_ignored() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let design = t.path().join("design");
    let inside = design.join("tools/bin");
    install(&inside, "");
    install(&design, "");
    let options = FindOptions {
        forbidden: vec![design.clone()],
        ..FindOptions::default()
    };
    // Written another way, it is still the same folder.
    let around = design.join("tools/../../design");
    let looked = places(&[&design, &inside, &around]);
    assert!(find_kicad_in(&options, &looked).is_err());

    let good = t.path().join("good");
    let path = install(&good, "");
    let looked = places(&[&design, &inside, &good]);
    assert_eq!(find_kicad_in(&options, &looked).unwrap().path, path);
}

#[cfg(unix)]
#[test]
fn a_link_into_the_design_folder_is_ignored() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let design = t.path().join("design");
    let target = install(&design, "");
    let bin = t.path().join("bin");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(target, bin.join("kicad-cli")).unwrap();
    let options = FindOptions {
        forbidden: vec![design],
        ..FindOptions::default()
    };
    assert!(find_kicad_in(&options, &places(&[&bin])).is_err());
}

#[test]
fn relative_path_entries_are_ignored() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    // Relative to where the tests run, and an empty entry, which means "here".
    let here = env::current_dir().unwrap();
    let up: PathBuf = here.components().skip(1).map(|_| "..").collect();
    let folder = t.path().join("bin");
    install(&folder, "");
    let relative: PathBuf = up.join(folder.components().skip(1).collect::<PathBuf>());
    assert!(cfg!(windows) || relative.is_dir());
    let looked = places(&[&relative, Path::new("")]);
    assert!(find_kicad_in(&FindOptions::default(), &looked).is_err());

    // The current folder is not used even by its full name.
    let mut looked = places(&[&folder]);
    looked.current = Some(folder.clone());
    assert!(find_kicad_in(&FindOptions::default(), &looked).is_err());
}

#[test]
fn newest_install_wins() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    for version in ["9.0", "10.0", "8.0", "old"] {
        install(
            &t.path().join(version).join("bin"),
            &format!("version {version}.1"),
        );
    }
    let mut looked = places(&[]);
    looked.folders = vec![t.path().join("*").join("bin")];
    let found = find_kicad_in(&FindOptions::default(), &looked).unwrap();
    assert_eq!(found.version, "10.0.1");
}

#[test]
fn not_found_says_where_it_looked() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("a"), t.path().join("b"));
    let mut looked = places(&[&a]);
    looked.folders = vec![b.clone()];
    let e = find_kicad_in(&FindOptions::default(), &looked)
        .unwrap_err()
        .to_string();
    for part in [a.to_str().unwrap(), b.to_str().unwrap(), "ETCHY_KICAD_CLI"] {
        assert!(e.contains(part), "{e}");
    }
}

#[test]
fn it_runs_in_a_folder_of_its_own() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let record = t.path().join("record.txt");
    let plan = format!(
        "record {}\nprint hello\ncomplain oh no\nexit 4",
        record.display()
    );
    let tool = tool(&t.path().join("bin"), &plan);
    let args = ["a b", "$(x)", "c;d"].map(OsStr::new);
    let out = run(&tool, &args, MINUTE, &Cancel::default()).unwrap();
    assert!(!out.ok);
    assert_eq!((out.stdout.trim(), out.stderr.trim()), ("hello", "oh no"));

    let record = fs::read_to_string(record).unwrap();
    let lines: Vec<&str> = record.lines().collect();
    // The arguments arrive as they were given: no shell reads them.
    assert_eq!(lines[..3], ["a b", "$(x)", "c;d"]);
    let folder = Path::new(lines[3]);
    assert_ne!(folder, env::current_dir().unwrap());
    // KiCad has a lock file in the temporary folder, so that is its own too.
    let same = |a: &str| Path::new(a).file_name().map(|n| n.to_owned());
    assert_eq!(same(lines[4]), same(lines[3]));
    assert!(!folder.exists(), "the folder is removed afterwards");
}

/// Whether a program has stopped. Linux and Windows refuse to write to the file of
/// one that is running. A stopped one may take a moment to let go.
#[cfg(not(target_os = "macos"))]
fn is_gone(program: &Path) -> bool {
    (0..20).any(|_| {
        thread::sleep(Duration::from_millis(50));
        fs::OpenOptions::new().write(true).open(program).is_ok()
    })
}

#[test]
fn a_hang_is_stopped() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let tool = tool(t.path(), "sleep 100");
    let start = Instant::now();
    let e = run(&tool, &[], Duration::from_secs(1), &Cancel::default()).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(matches!(e, ConvertError::TimedOut { .. }), "{e}");
    assert!(e.to_string().contains("KiCad"), "{e}");
    #[cfg(not(target_os = "macos"))]
    assert!(is_gone(&tool.path));
}

#[test]
fn cancel_stops_it() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let tool = tool(t.path(), "sleep 100");
    let cancel = Cancel::default();
    let from_elsewhere = cancel.clone();
    let start = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        from_elsewhere.cancel();
    });
    let e = run(&tool, &[], MINUTE, &cancel).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(matches!(e, ConvertError::Cancelled), "{e}");
    #[cfg(not(target_os = "macos"))]
    assert!(is_gone(&tool.path));
}

#[test]
fn huge_output_is_capped() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let tool = tool(t.path(), "flood 5000000");
    let out = run(&tool, &[], MINUTE, &Cancel::default()).unwrap();
    assert!(out.ok);
    assert_eq!((out.stdout.len(), out.stderr.len()), (1_000_000, 1_000_000));
}

/// A `kicad-cli` that is only a script must not leave the real one running.
#[cfg(not(target_os = "macos"))]
#[test]
fn what_the_tool_started_is_stopped_too() {
    let _one = one_at_a_time();
    let t = tempfile::tempdir().unwrap();
    let real = install(&t.path().join("real"), "sleep 100");
    let tool = tool(
        &t.path().join("script"),
        &format!("start {}", real.display()),
    );
    let start = Instant::now();
    let limit = Duration::from_secs(1);
    let e = run(&tool, &[], limit, &Cancel::default()).unwrap_err();
    assert!(matches!(e, ConvertError::TimedOut { .. }), "{e}");
    assert!(is_gone(&real) && is_gone(&tool.path));
    assert!(start.elapsed() < Duration::from_secs(5));
}
