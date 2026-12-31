//! Says what is wrong with an input, and what to give instead.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;

/// Why something can't be read as a set of Gerbers. It is no folder and no zip.
pub(crate) fn why_not(path: &Path) -> String {
    let shown = path.display();
    if !path.exists() {
        return format!(
            "there is no {shown}. To compare git commits, give the path in the repository too: \
             etchy <OLD_REF> <NEW_REF> <PATH>"
        );
    }
    if is_layer(path) {
        return format!("{shown} is only one layer. Give the folder or the zip with all of them");
    }
    format!(
        "etchy can't read {shown}. It takes folders and zips of Gerbers, KiCad boards and \
         schematics, Altium projects, and PDFs"
    )
}

/// For a folder or a zip without any layers.
pub(crate) fn nothing_in(path: &Path) -> String {
    let nothing = format!("{} has no Gerber or drill files", path.display());
    match folder_below(path) {
        Some(below) => format!("{nothing}, but {} has. Give that one", below.display()),
        None => nothing,
    }
}

/// Whether a file is a Gerber or drill file, by its start.
fn is_layer(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut start));
    read.is_ok()
        && (etchy_core::looks_like_gerber(&start) || etchy_core::looks_like_excellon(&start))
}

/// The nearest folder below this one with a layer in it. Does not look far.
fn folder_below(path: &Path) -> Option<PathBuf> {
    const DEEPEST: usize = 3;
    let mut left = 2_000;
    let mut folders = vec![path.to_path_buf()];
    for _ in 0..DEEPEST {
        let mut below = Vec::new();
        for folder in &folders {
            let entries = std::fs::read_dir(folder).ok()?;
            let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for own in entries {
                left -= 1;
                if left == 0 {
                    return None;
                }
                if own.is_dir() {
                    below.push(own);
                } else if folder != path && is_layer(&own) {
                    return Some(folder.clone());
                }
            }
        }
        folders = below;
    }
    let has_layer = |folder: &PathBuf| {
        let entries = std::fs::read_dir(folder).ok()?;
        entries.flatten().take(200).find(|e| is_layer(&e.path()))
    };
    folders
        .into_iter()
        .take(50)
        .find(|f| has_layer(f).is_some())
}

/// Stops before anything is read if git does not know one of these.
pub(crate) fn check_refs(refs: [&Path; 2]) -> Result<()> {
    if super::git_bytes(&["rev-parse", "--git-dir"]).is_err() {
        anyhow::bail!(
            "this folder is not in a git repository. With a PATH, OLD and NEW are git refs; to \
             compare two folders or files, leave it out"
        );
    }
    for own in refs {
        let name = super::git_ref(own)?;
        let files = format!("{name}^{{tree}}");
        if super::git_bytes(&["rev-parse", "--verify", "--quiet", &files]).is_err() {
            anyhow::bail!("git knows no commit, branch or tag {name} here");
        }
    }
    Ok(())
}
