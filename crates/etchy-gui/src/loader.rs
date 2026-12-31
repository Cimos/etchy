//! Filesystem → engine input. The GUI owns I/O + path policy (like the CLI); the
//! pure naming/classify lives in `etchy_core::naming`.

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use anyhow::{bail, Context, Result};
#[cfg(not(target_arch = "wasm32"))]
use etchy_core::{Board, GerberFormat};

#[cfg(not(target_arch = "wasm32"))]
use crate::release::{Inventory, Of};
#[cfg(not(target_arch = "wasm32"))]
use etchy_pack::sets::{PackSet, Sort};
pub(crate) use etchy_pack::*;

/// A board as it was read, with its format and what to warn of.
#[cfg(not(target_arch = "wasm32"))]
type Read3 = (Board, Option<GerberFormat>, Vec<String>);

/// Walk a directory (one level), read each Gerber file, classify it, and
/// polygonize it into a [`Layer`]. Non-Gerber files are skipped (Excellon later).
/// Native only — the web build has no filesystem (it loads via bytes/zip).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_board(dir: &Path) -> Result<(Board, Option<etchy_core::GerberFormat>, Vec<String>)> {
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    // Every entry must list or the load fails: an entry that errors (transient
    // I/O on a network/FUSE mount) would otherwise vanish from one revision and
    // read as a removed layer, or as nothing at all (#300).
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading directory {}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("listing directory {}", dir.display()))?;
    entries.retain(|p| p.is_file());
    entries.sort();

    // Read the bytes here (with a pre-read size guard so a huge file can't OOM
    // us before we even look at it, #82) and hand the shared builder the set.
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(entries.len());
    let mut total: u64 = 0;
    for path in entries {
        let len = path
            .metadata()
            .with_context(|| format!("reading metadata for {}", path.display()))?
            .len();
        if len > MAX_LAYER_FILE_BYTES {
            bail!(
                "{} is {len} bytes, over the {MAX_LAYER_FILE_BYTES}-byte per-file limit",
                path.display()
            );
        }
        let name = file_label(&path);
        // Aggregate guard, also pre-read (#326).
        total += len;
        check_total(total, MAX_TOTAL_BYTES, &name)?;
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        files.push((name, bytes));
    }
    let names: Vec<String> = files.iter().map(|(name, _)| name.clone()).collect();
    let mut board = board_from_bytes(files)?;
    board.2.extend(etchy_kicad::boards_note(&names));
    Ok(board)
}

/// A file's basename as its layer label. Lossy, never empty-on-failure: a
/// non-UTF-8 name (a Latin-1 export on Linux) keeps its readable part and its
/// extension, so it still classifies and stays distinguishable (#299).
#[cfg(not(target_arch = "wasm32"))]
fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// One set of a zip, read.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct ReadSet {
    pub set: PackSet,
    pub is_panel: bool,
    /// Width and height in nm.
    pub size: Option<(i64, i64)>,
    /// The same for two sets that differ in their placement files only.
    pub layers: u64,
    /// The board, or why it could not be read.
    pub board: std::result::Result<Read3, String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReadSet {
    pub fn of(&self) -> Of {
        match (self.board.is_ok() && self.size.is_none(), self.is_panel) {
            (true, _) => Of::Nothing,
            (false, true) => Of::Panel,
            (false, false) => Of::Single,
        }
    }
}

/// A zip with all of its sets, and what else is in it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct ReadZip {
    pub sets: Vec<ReadSet>,
    pub inventory: Inventory,
}

/// Reads every set of a zip on disk. One that can't be read does not stop the others.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_release(path: &Path) -> Result<ReadZip> {
    let mut zip = open_zip(read_zip_file(path)?, MAX_ZIP_ENTRIES)?;
    let (entries, mut found) = scan(&mut zip, MAX_LAYER_FILE_BYTES, MAX_TOTAL_BYTES)?;
    let note = left_note(&entries, &found);
    let kicad = etchy_kicad::boards_note(&names_in(&zip)?);
    let is_one = found.is_empty();
    if is_one {
        found.push(PackSet::whole(&entries, zip.len()));
    }
    let mut sets = Vec::new();
    // All sets together, since a drill file can be in several of them.
    let mut left = MAX_TOTAL_BYTES;
    // Variants often differ in their placement files only, and a panel takes seconds to read.
    let mut known: Vec<(Vec<(String, u64)>, Read3)> = Vec::new();
    for set in found {
        let layers = set.layers(&entries);
        let same = known.iter().find(|(own, _)| !is_one && *own == layers);
        let is_new = |index: &usize| {
            let sort = entries.iter().find(|e| e.index == *index).map(|e| e.sort);
            same.is_none() || !matches!(sort, Some(Sort::Gerber | Sort::Drill))
        };
        let wanted: Vec<usize> = set.files.iter().copied().filter(is_new).collect();
        let files = read_files(&mut zip, &wanted, MAX_LAYER_FILE_BYTES, left);
        if let Ok(files) = &files {
            left -= files.iter().map(|f| f.1.len() as u64).sum::<u64>();
        }
        let mut board = files.and_then(board_from_bytes);
        if let (Ok(board), Some((_, read))) = (&mut board, same) {
            // The geometry is shared, not copied.
            let mut layers = read.0.layers.clone();
            layers.append(&mut board.0.layers);
            board.0.layers = layers;
            board.1.clone_from(&read.1);
            board.2.splice(0..0, read.2.iter().cloned());
        } else if let (Ok(board), false) = (&board, is_one) {
            // By the file, since the name of a Gerber can sound like a placement file.
            let mut own = board.clone();
            own.0
                .layers
                .retain(|l| layers.iter().any(|(name, _)| *name == l.label));
            known.push((layers.clone(), own));
        }
        let board = match board {
            // There is nothing else to show.
            Err(e) if is_one => return Err(e),
            board => board.map_err(|e| format!("{e:#}")),
        };
        let board = board.map(|(board, fmt, mut warnings)| {
            warnings.extend(note.clone());
            warnings.extend(kicad.clone());
            warnings.extend(twice_note(&board));
            (board, fmt, warnings)
        });
        let extent = board
            .as_ref()
            .ok()
            .and_then(|b| etchy_core::board_extent(&b.0));
        sets.push(ReadSet {
            is_panel: set
                .names(&entries)
                .iter()
                .any(|name| name.contains("panel")),
            size: extent.map(|e| (e[2] - e[0], e[3] - e[1])),
            layers: etchy_pack::sets::hash(&layers),
            set,
            board,
        });
    }
    // Two sets of the same files, one much larger: that is the board several times.
    let area = |s: &ReadSet| s.size.map_or(0, |(w, h)| i128::from(w) * i128::from(h));
    let files: Vec<_> = (sets.iter())
        .map(|s| (s.set.files_named(&entries), area(s)))
        .collect();
    for (set, (names, own)) in sets.iter_mut().zip(&files) {
        let is_smaller =
            |(others, area): &(Vec<String>, i128)| others == names && *area > 0 && area * 2 < *own;
        set.is_panel |= files.iter().any(is_smaller);
    }
    // Boards first, and the smaller before the larger.
    sets.sort_by_key(|s| (s.of(), area(s)));
    let inventory = Inventory::new(
        &entries,
        &sets.iter().map(|s| (&s.set, s.of())).collect::<Vec<_>>(),
    );
    Ok(ReadZip { sets, inventory })
}

/// Load one revision from a filesystem path: a directory of Gerbers, or a `.zip`
/// fab pack. The native GUI's "Open…" and drag-and-drop both go through here.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_source(path: &Path) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    if path.is_dir() {
        return load_board(path);
    }
    let is_zip = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);
    if is_zip {
        return load_zip(read_zip_file(path)?);
    }
    bail!("{} is not a folder or a .zip fab pack", path.display())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use etchy_core::LayerKind;

    // Minimal valid RS-274X: one 1mm circular flash at the origin.
    const MIN_GERBER: &[u8] = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";

    #[cfg(unix)]
    #[test]
    fn non_utf8_filename_keeps_label_and_classifies() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        // "b\xF6rd-F_Cu.gtl" — Latin-1 ö, invalid as UTF-8 (#299).
        let path = Path::new("/fab").join(OsStr::from_bytes(b"b\xF6rd-F_Cu.gtl"));
        let label = file_label(&path);
        assert!(!label.is_empty(), "label must not collapse to empty");
        assert!(label.ends_with(".gtl"), "extension survives: {label}");

        let (board, _, _) = board_from_bytes(vec![(label.clone(), MIN_GERBER.to_vec())]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(board.layers[0].kind, LayerKind::TopCopper);
        assert_eq!(board.layers[0].label, label);
    }

    #[test]
    fn load_board_lists_every_file_in_sorted_order() {
        // #300: the directory listing must be complete and deterministic. The
        // erroring-`DirEntry` path itself can't be provoked portably, so this
        // pins the two properties the listing code is responsible for.
        let dir = std::env::temp_dir().join(format!("etchy-gui-300-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["c-B_Cu.gbl", "a-F_Cu.gtl", "b-F_Mask.gts"] {
            std::fs::write(dir.join(name), MIN_GERBER).unwrap();
        }
        let (board, _, _) = load_board(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let labels: Vec<&str> = board.layers.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["a-F_Cu.gtl", "b-F_Mask.gts", "c-B_Cu.gbl"]);
    }

    /// `ETCHY_ZIPS` has zips of your own, one after another with `:`. Every set of each has to
    /// load.
    #[test]
    #[ignore = "needs zips of your own"]
    fn every_set_of_real_zips_loads() {
        let zips = std::env::var("ETCHY_ZIPS").unwrap();
        let mut failed = 0;
        for path in zips.split(':').map(Path::new) {
            let start = std::time::Instant::now();
            let zip = read_release(path).unwrap();
            println!(
                "{:?} {}",
                start.elapsed(),
                path.file_stem().unwrap().to_string_lossy()
            );
            for own in &zip.sets {
                let size = own.size.map(|(w, h)| (w / 1_000_000, h / 1_000_000));
                let read = own.board.as_ref().map(|b| b.0.layers.len());
                println!(
                    "    {} +{} {size:?} panel {}: {read:?}",
                    own.set.folder,
                    own.set.also.len(),
                    own.is_panel
                );
                failed += usize::from(own.board.is_err());
            }
        }
        assert_eq!(failed, 0);
    }
}
