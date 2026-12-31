//! Zips on the command line: sets of Gerbers, and KiCad projects.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn etchy(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_etchy"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn zip(path: &Path, files: &[(&str, Vec<u8>)]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, bytes) in files {
        let how = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, how).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

/// The Gerbers of the demo board in a folder of a zip.
fn pack(side: &str, folder: &str) -> Vec<(String, Vec<u8>)> {
    let own = repo("crates/etchy-gui/assets/demo").join(side);
    let files = fs::read_dir(own).unwrap().map(|e| e.unwrap().path());
    let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_owned();
    files
        .map(|p| (format!("{folder}/{}", name(&p)), fs::read(&p).unwrap()))
        .collect()
}

fn borrowed(files: &[(String, Vec<u8>)]) -> Vec<(&str, Vec<u8>)> {
    files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect()
}

/// The report without what says how the sides are named.
fn layers(out: &Output) -> serde_json::Value {
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    serde_json::json!([report["totals"], report["layers"]])
}

#[test]
fn zipped_gerbers_give_the_same_as_folders() {
    let here = tempfile::tempdir().unwrap();
    let here = here.path();
    for side in ["old", "new"] {
        let name = format!("{side}.zip");
        zip(&here.join(name), &borrowed(&pack(side, "fab")));
    }
    let demo = repo("crates/etchy-gui/assets/demo");
    let folders = ["old", "new"].map(|s| demo.join(s).to_str().unwrap().to_owned());
    let plain = etchy(here, &[&folders[0], &folders[1], "--json"]);
    let zipped = etchy(here, &["old.zip", "new.zip", "--json"]);
    assert_eq!(zipped.status.code(), Some(1), "{}", text(&zipped.stderr));
    assert_eq!(layers(&plain), layers(&zipped));
    // One side can be a folder.
    let mixed = etchy(here, &[&folders[0], "new.zip", "--json"]);
    assert_eq!(layers(&plain), layers(&mixed));
    assert_eq!(etchy(here, &["old.zip", "old.zip"]).status.code(), Some(0));
}

#[test]
fn a_zipped_kicad_project_gives_the_same_as_its_board() {
    let here = tempfile::tempdir().unwrap();
    let here = here.path();
    let boards = repo("corpus/native/kicad/mad_rp2040");
    for side in ["old", "new"] {
        let board = fs::read(boards.join(side).join("Mad_RP2040.kicad_pcb")).unwrap();
        fs::write(here.join(format!("{side}.kicad_pcb")), &board).unwrap();
        let files = [
            ("hw/main.kicad_pcb", board),
            ("hw/3d/usb.step", b"x".to_vec()),
        ];
        zip(&here.join(format!("{side}.zip")), &files);
    }
    let built_in = ["--board-reader", "built-in", "--json"];
    let plain = etchy(
        here,
        &[&["old.kicad_pcb", "new.kicad_pcb"][..], &built_in].concat(),
    );
    let zipped = etchy(here, &["old.zip", "new.zip", "--json"]);
    assert_eq!(zipped.status.code(), Some(1), "{}", text(&zipped.stderr));
    assert_eq!(plain.stdout, zipped.stdout);
    let mixed = etchy(here, &["old.kicad_pcb", "new.zip", "--json"]);
    assert_eq!(plain.stdout, mixed.stdout);
    let refused = etchy(here, &["old.zip", "new.zip", "--board-reader", "kicad"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(text(&refused.stderr).contains("unzip it"));
}

#[test]
fn zips_that_say_nothing_clear_are_errors() {
    let here = tempfile::tempdir().unwrap();
    let here = here.path();
    let board = b"(kicad_pcb)".to_vec();
    zip(&here.join("fab.zip"), &borrowed(&pack("old", "fab")));
    zip(&here.join("none.zip"), &[("readme.txt", b"hello".to_vec())]);
    zip(
        &here.join("two.zip"),
        &[
            ("a.kicad_pcb", board.clone()),
            ("b.kicad_pcb", board.clone()),
        ],
    );
    zip(&here.join("board.zip"), &[("a.kicad_pcb", board)]);
    fs::write(here.join("broken.zip"), "not a zip").unwrap();
    let sets = [pack("old", "v1"), pack("new", "v2")].concat();
    zip(&here.join("sets.zip"), &borrowed(&sets));
    for (own, why) in [
        ("none.zip", "no Gerber or drill files"),
        ("two.zip", "2 KiCad boards"),
        ("board.zip", "only be compared with another KiCad board"),
        ("broken.zip", "reading zip archive"),
        ("sets.zip", "2 sets of Gerbers"),
        ("missing.zip", "there is no missing.zip"),
    ] {
        let out = etchy(here, &["fab.zip", own]);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{own}: {said}");
        assert!(said.contains(why), "{own}: {said}");
    }
}

/// For scripts: the exit code says it all, and only an error has a text.
#[test]
fn quiet_prints_nothing_but_errors() {
    let here = tempfile::tempdir().unwrap();
    let here = here.path();
    let demo = repo("crates/etchy-gui/assets/demo");
    let side = |s: &str| demo.join(s).to_str().unwrap().to_owned();
    let (old, new) = (side("old"), side("new"));
    let nothing = |out: &Output| out.stdout.is_empty() && out.stderr.is_empty();
    let same = etchy(here, &[&old, &old, "-q"]);
    assert!(same.status.code() == Some(0) && nothing(&same), "{same:?}");
    let changed = etchy(here, &[&old, &new, "--quiet", "--html", "diff.html"]);
    assert!(
        changed.status.code() == Some(1) && nothing(&changed),
        "{changed:?}"
    );
    assert!(here.join("diff.html").exists());
    let gated = etchy(here, &[&old, &new, "-q", "--gate-layers", "outline"]);
    assert!(
        gated.status.code() == Some(0) && nothing(&gated),
        "{gated:?}"
    );
    let broken = etchy(here, &[&old, "nowhere", "-q"]);
    assert_eq!(broken.status.code(), Some(2));
    assert!(broken.stdout.is_empty() && text(&broken.stderr).contains("nowhere"));
    assert_eq!(
        etchy(here, &[&old, &new, "-q", "--json"]).status.code(),
        Some(2)
    );
    // Without any arguments it says how to begin.
    let none = etchy(here, &[]);
    assert_eq!(none.status.code(), Some(2));
    assert!(text(&none.stderr).contains("Examples:"));
}

#[test]
fn the_summary_has_a_row_only_for_what_changed() {
    let here = tempfile::tempdir().unwrap();
    let demo = repo("crates/etchy-gui/assets/demo");
    let side = |s: &str| demo.join(s).to_str().unwrap().to_owned();
    let out = text(&etchy(here.path(), &[&side("old"), &side("new")]).stdout);
    assert!(
        out.contains("\nunchanged: top-silk, top-paste, outline\n"),
        "{out}"
    );
    let rows = out.lines().filter(|l| l.contains(" changed  ")).count();
    assert_eq!(rows, 10, "{out}");
    let same = text(&etchy(here.path(), &[&side("old"), &side("old")]).stdout);
    assert!(same.starts_with("unchanged: top-copper"), "{same}");
}

fn git(folder: &Path, args: &[&str]) {
    let own = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    let out = Command::new("git")
        .current_dir(folder)
        .args(own)
        .args(args)
        .output();
    assert!(out.unwrap().status.success(), "{args:?}");
}

/// Each says what is wrong and what to give instead, and none is taken for a difference.
#[test]
fn a_wrong_input_says_what_to_do() {
    let here = tempfile::tempdir().unwrap();
    let here = here.path();
    let demo = repo("crates/etchy-gui/assets/demo/old");
    let old = demo.to_str().unwrap();
    fs::create_dir_all(here.join("board/out/gerbers")).unwrap();
    fs::create_dir_all(here.join("docs")).unwrap();
    fs::write(here.join("docs/readme.txt"), "hello").unwrap();
    fs::write(here.join("board.brd"), "x").unwrap();
    for (name, bytes) in pack("old", "board/out/gerbers") {
        fs::write(here.join(name), bytes).unwrap();
    }
    let layer = fs::read_dir(&demo).unwrap().map(|e| e.unwrap().path());
    let layer = layer
        .into_iter()
        .find(|p| p.extension().unwrap() == "gtl")
        .unwrap();
    for (own, why) in [
        ("nowhere", "there is no nowhere"),
        ("docs", "docs has no Gerber or drill files"),
        ("board", "but board/out/gerbers has. Give that one"),
        (
            "board.brd",
            "can't read board.brd. It takes folders and zips",
        ),
        (layer.to_str().unwrap(), "is only one layer"),
    ] {
        for sides in [[old, own], [own, old], [own, own]] {
            let out = etchy(here, &sides);
            let said = text(&out.stderr).replace('\\', "/");
            assert_eq!(out.status.code(), Some(2), "{sides:?}: {said}");
            assert!(said.contains(why), "{sides:?}: {said}");
        }
    }
    // With git refs.
    let bare = tempfile::tempdir().unwrap();
    let said = |folder: &Path, args: &[&str]| {
        let out = etchy(folder, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        text(&out.stderr)
    };
    assert!(said(bare.path(), &["v1", "v2", "docs"]).contains("not in a git repository"));
    git(here, &["init", "-q"]);
    git(here, &["add", "docs"]);
    git(here, &["commit", "-qm", "one"]);
    git(here, &["tag", "v1"]);
    assert!(said(here, &["v1", "v9", "docs"]).contains("no commit, branch or tag v9"));
    // The first Gerbers of a folder are a difference, and that there were none is said.
    fs::copy(&layer, here.join("docs/top.gtl")).unwrap();
    git(here, &["add", "docs"]);
    git(here, &["commit", "-qm", "two"]);
    let first = etchy(here, &["v1", "HEAD", "docs"]);
    assert_eq!(first.status.code(), Some(1));
    assert!(text(&first.stderr).contains("old v1 has no Gerber or drill files in docs"));
}

#[test]
fn boards_of_another_size_are_named_in_millimetres() {
    let here = tempfile::tempdir().unwrap();
    let boards = repo("corpus/native/kicad");
    let one = boards.join("mad_rp2040/old/Mad_RP2040.kicad_pcb");
    let two = boards.join("fixtures/kicad7/texts.kicad_pcb");
    let args = [
        one.to_str().unwrap(),
        two.to_str().unwrap(),
        "--board-reader",
        "built-in",
    ];
    let out = etchy(here.path(), &args);
    assert_eq!(out.status.code(), Some(2));
    let said = text(&out.stderr);
    assert!(
        said.contains("the old one is 77.4 x 86.6 mm at 121.8, -128.9"),
        "{said}"
    );
}
