//! `etchy log` contract tests (#424): a temp git repo with a few commits of the
//! demo fab pack, driven through the real `etchy` binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn etchy(repo: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_etchy"));
    c.current_dir(repo);
    c
}

fn demo(side: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../etchy-gui/assets/demo")
        .join(side)
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args([
            "-c",
            "user.name=etchy",
            "-c",
            "user.email=etchy@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn copy_pack(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, to.join(path.file_name().unwrap())).unwrap();
    }
}

fn commit(repo: &Path, subject: &str, tag: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", subject]);
    git(repo, &["tag", tag]);
}

/// t1 add pack · t2 notes only · t3 outside the pack · t4 rev B · t5 drop the
/// top silk · t6 remove the pack.
fn history(tag: &str) -> PathBuf {
    let repo = std::env::temp_dir().join(format!("etchy-log-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&repo);
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    let fab = repo.join("fab");
    copy_pack(&demo("old"), &fab);
    commit(&repo, "add the pack", "t1");
    fs::write(fab.join("notes.txt"), "fab notes\n").unwrap();
    commit(&repo, "notes only", "t2");
    fs::write(repo.join("README.md"), "readme\n").unwrap();
    commit(&repo, "outside the pack", "t3");
    copy_pack(&demo("new"), &fab);
    commit(&repo, "rev B", "t4");
    fs::remove_file(fab.join("Mad_RP2040.gto")).unwrap();
    commit(&repo, "drop the top silk", "t5");
    fs::remove_dir_all(&fab).unwrap();
    commit(&repo, "remove the pack", "t6");
    repo
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn log_lists_each_commit_touching_the_pack() {
    let repo = history("walk");
    let out = etchy(&repo)
        .args(["log", "t6", "fab", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "a changed commit exits 1");
    let v = json(&out);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["any_changes"], true);
    let commits = v["commits"].as_array().unwrap();
    let subjects: Vec<_> = commits
        .iter()
        .map(|c| c["subject"].as_str().unwrap())
        .collect();
    // Newest first; the README commit doesn't touch fab/.
    assert_eq!(
        subjects,
        [
            "remove the pack",
            "drop the top silk",
            "rev B",
            "notes only",
            "add the pack"
        ]
    );
    let packs: Vec<_> = commits
        .iter()
        .map(|c| c["pack"].as_str().unwrap())
        .collect();
    assert_eq!(packs, ["removed", "present", "present", "present", "added"]);
    let changes: Vec<_> = commits
        .iter()
        .map(|c| c["report"]["any_changes"].as_bool().unwrap())
        .collect();
    assert_eq!(changes, [true, true, true, false, true]);
    assert!(commits[4]["parent"].is_null(), "root commit has no parent");
    assert_eq!(commits[0]["parent"], commits[1]["commit"]);

    let silk = commits[1]["report"]["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["status"] != "unchanged")
        .collect::<Vec<_>>();
    assert_eq!(silk.len(), 1, "only the top silk changed: {silk:?}");
    assert_eq!(silk[0]["kind"], "top-silk");
    assert_eq!(silk[0]["status"], "removed-layer");
    assert!(silk[0]["removed_area_mm2"].as_f64().unwrap() > 0.0);
    let removed = &commits[0]["report"]["layers"];
    assert!(removed
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["status"] == "removed-layer"));

    let out = etchy(&repo)
        .args(["log", "t1..t6", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("drop the top silk"), "{text}");
    assert!(text.contains("top-silk"), "{text}");
    assert!(text.contains("removed-layer"), "{text}");
    assert!(text.contains("pack removed"), "{text}");
    assert!(text.contains("4 commit(s) touching fab"), "{text}");
    assert!(text.ends_with("result: differences found\n"), "{text}");

    let out = etchy(&repo)
        .args(["log", "t1..t6", "fab", "--format", "md"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(md.contains("## etchy — PCB log"), "{md}");
    assert!(md.contains("| `drop the top silk` | present | 1 |"), "{md}");
    assert!(md.contains("| top-silk | removed-layer |"), "{md}");
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn log_without_layer_changes_exits_0() {
    let repo = history("unchanged");
    // t1..t3 holds the notes-only commit (and the README one, outside fab/).
    let out = etchy(&repo)
        .args(["log", "t1..t3", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("notes only"), "{text}");
    assert!(text.contains("no layer changes"), "{text}");
    assert!(!text.contains("outside the pack"), "{text}");
    assert!(text.ends_with("result: no differences\n"), "{text}");

    // An empty range is not a difference either.
    let out = etchy(&repo)
        .args(["log", "t3..t3", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn log_over_the_commit_cap_fails_loud() {
    let repo = history("cap");
    let out = etchy(&repo)
        .args(["log", "t6", "fab", "--max-commits", "4"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("more than 4 commits"), "{err}");
    assert!(err.contains("--max-commits"), "{err}");

    let out = etchy(&repo)
        .args(["log", "t6", "fab", "--max-commits", "5"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "exactly at the cap runs");
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn log_names_an_unparseable_commit() {
    let repo = history("broken");
    let fab = repo.join("fab");
    copy_pack(&demo("old"), &fab);
    // Step-and-repeat is unsupported: the load must fail loud, not be skipped.
    fs::write(
        fab.join("Mad_RP2040.gtl"),
        "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.5*%\n%SRX2Y1I5J0*%\nD10*\nX0Y0D03*\nM02*\n",
    )
    .unwrap();
    commit(&repo, "broken copper", "t7");
    let sha = git(&repo, &["rev-parse", "t7"]);
    let out = etchy(&repo)
        .args(["log", "t6..t7", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&format!("commit {}", &sha[..12])), "{err}");

    // A bad range is an error too, and an option-like one never reaches git.
    let out = etchy(&repo)
        .args(["log", "nope..t7", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = etchy(&repo)
        .args(["log", "--", "-n1", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = fs::remove_dir_all(repo);
}

#[test]
fn log_lists_a_commit_without_fab_layers() {
    // A first commit holding only a README, then the pack, walked with no
    // subdir: the README commit has files but no fab layers on either side.
    let repo = std::env::temp_dir().join(format!("etchy-log-{}-readme", std::process::id()));
    let _ = fs::remove_dir_all(&repo);
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("README.md"), "readme\n").unwrap();
    commit(&repo, "readme only", "r1");
    copy_pack(&demo("old"), &repo.join("fab"));
    commit(&repo, "add the pack", "r2");

    let out = etchy(&repo).args(["log", "HEAD"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("readme only"), "{text}");
    assert!(
        text.contains("no fab layers at this commit or its parent"),
        "{text}"
    );
    assert!(text.contains("pack added"), "{text}");

    let out = etchy(&repo)
        .args(["log", "HEAD", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v = json(&out);
    let commits = v["commits"].as_array().unwrap();
    let packs: Vec<_> = commits
        .iter()
        .map(|c| c["pack"].as_str().unwrap())
        .collect();
    assert_eq!(packs, ["added", "absent"]);
    assert_eq!(commits[1]["subject"], "readme only");
    assert_eq!(commits[1]["report"]["any_changes"], false);

    let out = etchy(&repo)
        .args(["log", "HEAD", "--format", "md"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(md.contains("| `readme only` | absent | 0 |"), "{md}");
    assert!(md.contains("`absent`: no fab layers"), "{md}");

    // Only the README commit: no fab layers anywhere is not a difference.
    let out = etchy(&repo).args(["log", "r1"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let _ = fs::remove_dir_all(repo);
}

/// The history of one KiCad board: what changed on its layers, and which of its objects.
#[test]
fn log_lists_the_changes_of_a_kicad_board() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    git(repo, &["init", "-q"]);
    fs::create_dir_all(repo.join("hw")).unwrap();
    let board = |size: u32, net: &str, track: &str| {
        let text = format!(
            "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))\n\
             (layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal) (44 \"Edge.Cuts\" user)) (setup)\n\
             (net 0 \"\") (net 1 \"{net}\")\n\
             (gr_rect (start 0 0) (end {size} {size}) (stroke (width 0.1) (type solid)) \
             (fill none) (layer \"Edge.Cuts\") (tstamp e))\n\
             (via (at 5 5) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\") (net 1) (tstamp v))\n\
             {track})"
        );
        fs::write(repo.join("hw/main.kicad_pcb"), text).unwrap();
    };
    let track = "(segment (start 5 5) (end 9 5) (width 1) (layer \"F.Cu\") (net 1) (tstamp t))";
    board(50, "A", "");
    commit(repo, "first", "b1");
    board(50, "A", track);
    commit(repo, "add a track", "b2");
    board(50, "B", track);
    commit(repo, "another net", "b3");
    board(80, "B", track);
    commit(repo, "a larger board", "b4");
    fs::write(repo.join("notes.txt"), "x").unwrap();
    commit(repo, "not the board", "b5");

    let log = |more: &[&str]| {
        let args = [&["log", "b1..b5", "hw/main.kicad_pcb"][..], more].concat();
        let out = etchy(repo).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        out
    };
    let text = String::from_utf8(log(&[]).stdout).unwrap();
    assert!(text.contains("+ track at 5, 5 on F.Cu (A)"), "{text}");
    assert!(text.contains("net A -> B"), "{text}");
    assert!(
        text.contains("3 commit(s) touching hw/main.kicad_pcb"),
        "{text}"
    );
    assert!(text.contains("3 with changes"), "{text}");
    let json = json(&log(&["--format", "json"]));
    let commits = json["commits"].as_array().unwrap();
    // Newest first. An outline that grew is a change, though the layers can't be compared.
    let subjects: Vec<&str> = commits
        .iter()
        .map(|c| c["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["a larger board", "another net", "add a track"]);
    let why = commits[0]["layers_not_compared"].as_str().unwrap();
    assert!(why.contains("not the same board"), "{why}");
    assert!(text.contains("the layers are not compared"), "{text}");
    assert!(commits[1]["layers_not_compared"].is_null());
    assert_eq!(commits[1]["report"]["totals"]["layers_changed"], 0);
    assert_eq!(
        commits[1]["objects"]["changes"].as_array().unwrap().len(),
        2
    );
    assert_eq!(commits[2]["report"]["totals"]["layers_changed"], 1);
    let markdown = String::from_utf8(log(&["--format", "md"]).stdout).unwrap();
    assert!(markdown.contains("changed objects: 1 track"), "{markdown}");
    assert!(
        markdown.contains("the layers are not compared"),
        "{markdown}"
    );
}

/// Without Git LFS set up there is only a note that stands for the file. That is no empty layer.
#[test]
fn files_in_git_lfs_are_never_left_out() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    git(repo, &["init", "-q"]);
    copy_pack(&demo("old"), &repo.join("fab"));
    for (n, tag) in ["l1", "l2"].into_iter().enumerate() {
        let note = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{n}\nsize 9\n");
        fs::write(repo.join("fab/Mad_RP2040.gtl"), note).unwrap();
        commit(repo, tag, tag);
    }
    for args in [&["l1", "l2", "fab"][..], &["log", "l1..l2", "fab"]] {
        let out = etchy(repo).args(args).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains("Git LFS"), "{args:?}: {said}");
    }
    // The list of files is from the current folder.
    let sub = repo.join("fab");
    let out = etchy(&sub).args(["l1", "l1", "."]).output().unwrap();
    assert!(String::from_utf8(out.stderr).unwrap().contains("Git LFS"));
}

#[test]
fn log_of_a_path_that_never_was_is_an_error() {
    let repo = history("nopath");
    for path in ["no/such.kicad_pcb", "Fab"] {
        let out = etchy(&repo).args(["log", "t1..t5", path]).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{path}: {out:?}");
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("check the path"));
    }
    // It is there, but not in this range.
    let out = etchy(&repo)
        .args(["log", "t2..t3", "fab"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let _ = fs::remove_dir_all(&repo);
}

/// What `etchy REF REF` warns about, `etchy log` does too.
#[test]
fn log_of_a_kicad_board_keeps_the_warnings() {
    let repo = tempfile::tempdir().unwrap();
    let repo = repo.path();
    git(repo, &["init", "-q"]);
    let board = |size: u32, more: &str| {
        let text = format!(
            "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))\n\
             (layers (0 \"F.Cu\" signal) (31 \"B.Cu\" signal) (44 \"Edge.Cuts\" user) \
             (49 \"F.Fab\" user)) (setup) (net 0 \"\")\n\
             (gr_rect (start 0 0) (end {size} {size}) (stroke (width 0.1) (type solid)) \
             (fill none) (layer \"Edge.Cuts\") (tstamp e))\n{more})"
        );
        fs::write(repo.join("main.kicad_pcb"), text).unwrap();
    };
    let rule = |by: &str| {
        let text = format!("(rule m (constraint solder_mask_expansion (opt {by}mm)))\n");
        fs::write(repo.join("main.kicad_dru"), text).unwrap();
    };
    let line = |layer: &str, sort: &str| {
        format!(
            "(gr_line (start 1 1) (end 9 1) (stroke (width 1) (type {sort})) (layer \"{layer}\"))"
        )
    };
    board(50, "");
    rule("0.05");
    commit(repo, "first", "w1");
    rule("0.5");
    commit(repo, "only the rules", "w2");
    board(80, &(line("F.Cu", "dash") + &line("F.Fab", "solid")));
    commit(repo, "larger, with a dashed line", "w3");
    let args = ["log", "w1..w3", "main.kicad_pcb"];
    let out = etchy(repo).args(args).output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("2 commit(s)"), "{text}");
    assert!(
        said.contains("they are different for the two boards"),
        "{said}"
    );
    assert!(said.contains("a dashed or dotted line"), "{said}");
    assert!(text.contains("layers left out: F.Fab"), "{text}");
}

/// The Gerbers beside a board can be from before its last change.
#[test]
fn a_board_beside_gerbers_is_never_left_out_without_a_word() {
    let folder = tempfile::tempdir().unwrap();
    for (side, size) in [("old", "1"), ("new", "2")] {
        copy_pack(&demo("old"), &folder.path().join(side));
        fs::write(folder.path().join(side).join("main.kicad_pcb"), size).unwrap();
    }
    let out = etchy(folder.path()).args(["old", "new"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(
        said.contains("old and new main.kicad_pcb: a KiCad board beside the Gerbers"),
        "{said}"
    );
}
