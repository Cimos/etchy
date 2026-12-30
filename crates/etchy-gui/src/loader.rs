//! Filesystem → engine input. The GUI owns I/O + path policy (like the CLI); the
//! pure naming/classify lives in `etchy_core::naming`.

use std::io::{Cursor, Read};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use etchy_core::{Board, GerberFormat};

use crate::packsets::{is_once, kind_of, left_out, print_of, sets_of, Entry, PackSet, Sort};
#[cfg(not(target_arch = "wasm32"))]
use crate::release::{Inventory, Of};

/// A board as it was read, with its format and what to warn of.
#[cfg(not(target_arch = "wasm32"))]
type Read3 = (Board, Option<GerberFormat>, Vec<String>);

/// Reject any single layer file larger than this before reading it into RAM. The
/// loaders copy the bytes a few times (read → utf8 → normalized), so an oversized
/// or junk file is a quick OOM (#82). 100 MiB is far above any real fab layer.
pub(crate) const MAX_LAYER_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Reject a `.zip` fab pack larger than this before reading it into RAM. A pack of
/// Gerber text is small even zipped; 500 MiB is a generous ceiling that still
/// guards against a junk/huge file (#82). Native only (the whole-file read guard);
/// web hands us the bytes already, guarded per-entry in [`load_zip`].
#[cfg(not(target_arch = "wasm32"))]
const MAX_ZIP_BYTES: u64 = 500 * 1024 * 1024;

/// Cap on the *decompressed* bytes one side's whole input set may occupy — the
/// sum over every zip entry, picked file, dropped file or folder entry. The
/// per-file cap alone is not enough: nothing stopped N files at 100 MiB each, so
/// a 20 MB zip holding 2,000 entries of 99 MiB of zeros passed every check and
/// asked for ~200 GB (#326). A real fab pack is a few tens of MiB uncompressed;
/// 500 MiB (five files at the per-file cap) leaves plenty of headroom while
/// bounding the worst case to something a laptop survives.
pub(crate) const MAX_TOTAL_BYTES: u64 = 500 * 1024 * 1024;

/// Cap on the number of entries a `.zip` fab pack may carry. A fab pack has well
/// under 100 files (layers, drills, P&P, a readme); 1,000 is generous headroom and
/// stops a pack padded with thousands of entries from running up allocations and
/// extraction time one entry at a time (#326).
pub(crate) const MAX_ZIP_ENTRIES: usize = 1000;

/// Fail loud once `total` — the running sum of one side's input bytes — passes
/// `limit`. `name` is the file that tipped it over. Shared by the zip loader, the
/// folder loader and the multi-file pick/drop paths so the message reads the same
/// everywhere (#326).
pub(crate) fn check_total(total: u64, limit: u64, name: &str) -> Result<()> {
    if total > limit {
        bail!(
            "{name} takes this side's input to {total} bytes, over the {limit}-byte total \
             limit for one board"
        );
    }
    Ok(())
}

/// Enforce the GUI byte limit and filename order before core parses the files.
pub fn board_from_bytes(
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    let mut files: Vec<(String, Vec<u8>)> = files.into_iter().collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, bytes) in &files {
        if bytes.len() as u64 > MAX_LAYER_FILE_BYTES {
            bail!(
                "{name} is {} bytes, over the {MAX_LAYER_FILE_BYTES}-byte per-file limit",
                bytes.len()
            );
        }
    }
    Ok(etchy_core::board_from_bytes(files)?)
}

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

/// Read a `.zip` fab pack (its raw bytes) into a [`Board`]. Entries are flattened
/// to their basename (a pack zipped with a top folder still classifies correctly),
/// and each entry's size is enforced on the *actual bytes read* so a zip bomb
/// can't OOM us — per entry, in aggregate, and by entry count (#326).
/// Cross-platform (in-memory) so the same path serves native file picks and web
/// uploads.
pub fn load_zip(bytes: Vec<u8>) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    load_zip_capped(
        bytes,
        MAX_LAYER_FILE_BYTES,
        MAX_TOTAL_BYTES,
        MAX_ZIP_ENTRIES,
    )
}

/// [`load_zip`] with explicit caps so the guards are testable with small limits:
/// `limit` per entry, `total_limit` over every entry, `max_entries` on the count.
/// The byte caps are enforced on the bytes actually decompressed, never on the
/// header-declared uncompressed size: that size is attacker-controlled metadata,
/// so a forged header that under-declares while its deflate stream expands past
/// the limit would otherwise sail straight through (#246). Each entry is read
/// through a reader capped at one byte past the tighter of `limit` and the
/// aggregate headroom left, and we bail the moment more than that comes out — the
/// stream is abandoned before it can inflate to gigabytes, and the sum of what is
/// ever held in memory stays under `total_limit` (#326).
fn load_zip_capped(
    bytes: Vec<u8>,
    limit: u64,
    total_limit: u64,
    max_entries: usize,
) -> Result<(Board, Option<GerberFormat>, Vec<String>)> {
    let mut zip = open_zip(bytes, max_entries)?;
    let (entries, sets) = scan(&mut zip, limit, total_limit)?;
    let files = match &sets[..] {
        [] => (0..zip.len()).collect(),
        [one] => one.files.clone(),
        _ => {
            let names: Vec<&str> = sets.iter().take(3).map(|s| s.folder.as_str()).collect();
            let more = match sets.len() - names.len() {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            bail!(
                "the zip has {} sets of Gerbers: {}{more}. Zip one of them on its own",
                sets.len(),
                names.join(", ")
            );
        }
    };
    let mut board = board_from_bytes(read_files(&mut zip, &files, limit, total_limit)?)?;
    if board.0.layers.is_empty() {
        bail!("the zip has no Gerber or drill files");
    }
    board.2.extend(left_note(&entries, &sets));
    board.2.extend(etchy_kicad::boards_note(&names_in(&zip)?));
    let twice = twice_note(&board.0);
    board.2.extend(twice);
    Ok(board)
}

/// A KiCad board from a zip, and the design rules beside it.
pub(crate) struct ZippedBoard {
    pub bytes: Vec<u8>,
    pub rules: Option<String>,
}

/// The names in the zip of a whole repository, which often has a library of models in it.
const MAX_NAMES: usize = 50_000;

/// The KiCad board of a zipped project. `None` if there is none, or if the zip has Gerbers, as
/// those are what gets made. In a zip with too many files for a set of Gerbers only a board counts.
///
/// # Errors
/// If there are several boards, as it is not clear which one is meant.
pub(crate) fn board_in_zip(bytes: &[u8]) -> Result<Option<ZippedBoard>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("reading zip archive")?;
    if zip.len() > MAX_NAMES {
        bail!(
            "zip has {} entries, over the limit of {MAX_NAMES}",
            zip.len()
        );
    }
    let names = names_in(&zip)?;
    let found = etchy_kicad::boards_in(&names);
    if found.is_empty() || (zip.len() <= MAX_ZIP_ENTRIES && has_gerbers(bytes.to_vec())?) {
        return Ok(None);
    }
    let [at] = found[..] else {
        let mut some: Vec<&str> = found.iter().map(|n| names[*n].as_str()).collect();
        some.sort_unstable();
        let more = match some.len() {
            0..=3 => String::new(),
            n => format!(" and {} more", n - 3),
        };
        some.truncate(3);
        bail!(
            "the zip has {} KiCad boards: {}{more}. Unzip it and open one of them",
            found.len(),
            some.join(", ")
        );
    };
    let mut read = |at: usize| -> Result<Vec<u8>> {
        let mut entry = zip.by_index(at).context("reading the board in the zip")?;
        let declared = entry.size();
        let limit = MAX_LAYER_FILE_BYTES;
        read_entry(&mut entry, &names[at], declared, limit, limit)
    };
    let board = read(at)?;
    let stem = &names[at][..names[at].len() - ".kicad_pcb".len()];
    let beside = format!("{stem}.kicad_dru");
    let rules = names.iter().position(|name| *name == beside);
    let rules = rules.map(read).transpose()?;
    Ok(Some(ZippedBoard {
        bytes: board,
        rules: rules.map(|text| String::from_utf8_lossy(&text).into_owned()),
    }))
}

/// Whether there is a Gerber in a zip. Holes on their own are not a board, so they do not count.
fn has_gerbers(bytes: Vec<u8>) -> Result<bool> {
    const START: u64 = 64 * 1024;
    let mut zip = open_zip(bytes, MAX_ZIP_ENTRIES)?;
    for at in 0..zip.len() {
        let entry = zip.by_index(at).context("reading a file in the zip")?;
        let mut start = Vec::new();
        entry
            .take(START)
            .read_to_end(&mut start)
            .context("reading a file in the zip")?;
        if etchy_core::looks_like_gerber(&start) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn names_in<R: Read + std::io::Seek>(zip: &zip::ZipArchive<R>) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for name in zip.file_names() {
        names.push(
            name.context("reading the names in the zip")?
                .replace('\\', "/"),
        );
    }
    Ok(names)
}

type Zip = zip::ZipArchive<Cursor<Vec<u8>>>;

fn open_zip(bytes: Vec<u8>, max_entries: usize) -> Result<Zip> {
    let zip = zip::ZipArchive::new(Cursor::new(bytes)).context("reading zip archive")?;
    if zip.len() > max_entries {
        bail!(
            "zip has {} entries, over the {max_entries}-entry limit for a fab pack",
            zip.len()
        );
    }
    Ok(zip)
}

/// These entries with their names, without the folders. Classification keys on the name of the
/// file, however the pack was zipped.
fn read_files(
    zip: &mut Zip,
    wanted: &[usize],
    limit: u64,
    total_limit: u64,
) -> Result<Vec<(String, Vec<u8>)>> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(wanted.len());
    let mut total: u64 = 0;
    for &i in wanted {
        let mut entry = zip
            .by_index(i)
            .with_context(|| format!("reading zip entry {i}"))?;
        if !entry.is_file() {
            continue;
        }
        let name = entry
            .name()
            .with_context(|| format!("reading zip entry {i} name"))?
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let declared = entry.size();
        let buf = read_entry(&mut entry, &name, declared, limit, total_limit - total)?;
        total += buf.len() as u64;
        check_total(total, total_limit, &format!("zip entry {name}"))?;
        files.push((name, buf));
    }
    Ok(files)
}

/// Never pulls more than one byte past whichever cap is nearer: the per-entry limit or what
/// the aggregate limit still allows.
fn read_entry(
    entry: &mut impl Read,
    name: &str,
    declared: u64,
    limit: u64,
    left: u64,
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    entry
        .take(limit.min(left) + 1)
        .read_to_end(&mut buf)
        .with_context(|| format!("extracting {name}"))?;
    if buf.len() as u64 > limit {
        bail!(
            "zip entry {name} expands past the {limit}-byte per-file limit \
             (header declared {declared} bytes)"
        );
    }
    Ok(buf)
}

/// The files of a zip and its sets. If there are several, all of their files are read to find
/// those that say the same.
fn scan(zip: &mut Zip, limit: u64, total_limit: u64) -> Result<(Vec<Entry>, Vec<PackSet>)> {
    /// Enough to see what a file is.
    const START: u64 = 64 * 1024;
    let mut entries = Vec::new();
    let mut total = 0;
    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .with_context(|| format!("reading zip entry {index}"))?;
        if !entry.is_file() {
            continue;
        }
        let path = entry
            .name()
            .with_context(|| format!("reading zip entry {index} name"))?
            .replace('\\', "/");
        let mut start = Vec::new();
        (&mut entry)
            .take(START)
            .read_to_end(&mut start)
            .with_context(|| format!("extracting {path}"))?;
        // A long header can come before what tells a layer, so all of a text file is looked at,
        // as when it is read. Large models and drawings are passed over.
        let is_text = !start.contains(&0)
            && !start.starts_with(b"%PDF")
            && !start.starts_with(b"ISO-10303-21");
        if start.len() as u64 == START && is_text {
            let declared = entry.size();
            let left = limit.min(total_limit - total).saturating_sub(START);
            let rest = read_entry(&mut entry, &path, declared, limit - START.min(limit), left)?;
            total += rest.len() as u64;
            check_total(total, total_limit, &format!("zip entry {path}"))?;
            start.extend(rest);
        }
        let sort = if etchy_core::looks_like_gerber(&start) {
            Sort::Gerber
        } else if etchy_core::looks_like_excellon(&start) {
            Sort::Drill
        } else if etchy_core::looks_like_placement(&start) {
            Sort::Placement
        } else {
            Sort::Other
        };
        let mut kind = kind_of(&path);
        if sort == Sort::Gerber {
            // As the loader does it: some names say nothing, and the file does.
            kind = etchy_core::reconcile_kind(kind, etchy_core::file_function(&start), &path).0;
        }
        entries.push(Entry {
            index,
            kind,
            path: path.trim_start_matches('/').to_string(),
            sort,
            print: index as u64,
        });
    }
    if sets_of(&entries).is_empty() {
        return Ok((entries, vec![]));
    }
    let mut total = 0;
    for entry in entries.iter_mut().filter(|e| e.sort != Sort::Other) {
        let mut file = zip
            .by_index(entry.index)
            .with_context(|| format!("reading zip entry {}", entry.path))?;
        let declared = file.size();
        let bytes = read_entry(&mut file, &entry.path, declared, limit, total_limit - total)?;
        total += bytes.len() as u64;
        check_total(total, total_limit, &format!("zip entry {}", entry.path))?;
        entry.print = print_of(&bytes, entry.sort);
    }
    let sets = sets_of(&entries);
    Ok((entries, sets))
}

/// A warning for the drill files that belong to no set.
fn left_note(entries: &[Entry], sets: &[PackSet]) -> Option<String> {
    if sets.is_empty() {
        return None;
    }
    let left = left_out(entries, sets);
    let more = match left.len() {
        0 => return None,
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    Some(format!(
        "{}{more}: a drill or placement file in the zip that is beside none of its Gerbers, not read",
        left[0]
    ))
}

/// Two files for a layer that a board has once: most likely a board and its panel.
fn twice_note(board: &Board) -> Option<String> {
    let layers = board
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| is_once(&l.kind));
    let mut pairs = layers.filter_map(|(at, layer)| {
        let other = board.layers[..at]
            .iter()
            .find(|other| other.kind == layer.kind)?;
        Some((&other.label, &layer.label))
    });
    let (a, b) = pairs.next()?;
    Some(format!(
        "{a} and {b} are for the same layer. Two boards in one folder are not told apart, and are \
         shown as one"
    ))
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

/// The bytes of a zip on disk that is not too large.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_zip_file(path: &Path) -> Result<Vec<u8>> {
    let len = path
        .metadata()
        .with_context(|| format!("reading metadata for {}", path.display()))?
        .len();
    if len > MAX_ZIP_BYTES {
        bail!(
            "{} is {len} bytes, over the {MAX_ZIP_BYTES}-byte zip limit",
            path.display()
        );
    }
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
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
            layers: crate::packsets::hash(&layers),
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
        let len = path
            .metadata()
            .with_context(|| format!("reading metadata for {}", path.display()))?
            .len();
        if len > MAX_ZIP_BYTES {
            bail!(
                "{} is {len} bytes, over the {MAX_ZIP_BYTES}-byte zip limit",
                path.display()
            );
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        return load_zip(bytes);
    }
    bail!("{} is not a folder or a .zip fab pack", path.display())
}

#[cfg(test)]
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
    fn assumed_drill_format_is_a_named_warning() {
        // #449: the TZ assumed-format notice (#429) reaches the viewer, named by
        // file, and a declared format stays silent.
        let drl = b"M48\nINCH,TZ\nT1C0.032\n%\nT1\nX10000Y10000\nM30\n".to_vec();
        let (board, _, warnings) =
            board_from_bytes(vec![("board-PTH.drl".to_string(), drl)]).unwrap();
        assert_eq!(board.layers.len(), 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("board-PTH.drl: no digit format declared"),
            "{warnings:?}"
        );
        let drl = b"M48\n;FILE_FORMAT=2:4\nINCH,TZ\nT1C0.032\n%\nT1\nX10000Y10000\nM30\n".to_vec();
        let (_, _, warnings) = board_from_bytes(vec![("board-PTH.drl".to_string(), drl)]).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn board_from_bytes_classifies_and_skips_non_gerber() {
        let files = vec![
            ("readme.txt".to_string(), b"not a gerber file".to_vec()),
            ("board-F_Cu.gtl".to_string(), MIN_GERBER.to_vec()),
        ];
        let (board, fmt, _) = board_from_bytes(files).unwrap();
        assert_eq!(board.layers.len(), 1, "the non-Gerber file is skipped");
        assert_eq!(board.layers[0].kind, LayerKind::TopCopper);
        assert_eq!(board.layers[0].label, "board-F_Cu.gtl");
        assert!(fmt.is_some(), "format sniffed from the one Gerber");
    }

    #[test]
    fn board_from_bytes_retains_x2_labels() {
        let gerber = b"%FSLAX46Y46*%\n%MOMM*%\n%ADD10R,1X1*%\nD10*\n%TO.C,U7*%\nX10000000Y10000000D03*\nM02*\n";
        let (board, _, _) = board_from_bytes(vec![("board.gtl".into(), gerber.to_vec())]).unwrap();
        let objects = board.layers[0].x2_objects.as_ref().unwrap();
        assert_eq!(objects.object(0).labels.refdes.as_deref(), Some("U7"));
    }

    #[test]
    fn board_from_bytes_rejects_oversized() {
        let big = vec![0u8; (MAX_LAYER_FILE_BYTES + 1) as usize];
        let err = board_from_bytes(vec![("huge.gtl".to_string(), big)])
            .unwrap_err()
            .to_string();
        assert!(err.contains("per-file limit"), "got: {err}");
    }

    #[test]
    fn load_zip_flattens_entries_and_skips_non_gerber() {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            // Zipped under a top folder — load_zip should flatten to the basename.
            w.start_file("fab/board-F_Cu.gtl", opts).unwrap();
            w.write_all(MIN_GERBER).unwrap();
            w.start_file("fab/readme.txt", opts).unwrap();
            w.write_all(b"just notes").unwrap();
            w.finish().unwrap();
        }
        let (board, fmt, _) = load_zip(buf).unwrap();
        assert_eq!(board.layers.len(), 1, "non-Gerber entry skipped");
        assert_eq!(board.layers[0].kind, LayerKind::TopCopper);
        assert_eq!(
            board.layers[0].label, "board-F_Cu.gtl",
            "flattened basename"
        );
        assert!(fmt.is_some());
    }

    /// Overwrite the little-endian u32 at `field_off` inside the record that
    /// begins with `sig`, but only when it currently holds `expect` — so we patch
    /// the intended header field and nothing that merely happens to match.
    fn forge_u32(buf: &mut [u8], sig: &[u8; 4], field_off: usize, expect: u32, forged: u32) {
        let pos = buf
            .windows(4)
            .position(|w| w == sig)
            .expect("record signature present");
        let at = pos + field_off;
        assert_eq!(
            u32::from_le_bytes(buf[at..at + 4].try_into().unwrap()),
            expect,
            "field holds the expected real size before forging"
        );
        buf[at..at + 4].copy_from_slice(&forged.to_le_bytes());
    }

    // #246: the cap must bite on the bytes actually decompressed, not the size the
    // header claims. We build a real entry, then forge its declared uncompressed
    // size down to 10 in both the local file header and the central directory —
    // the old `entry.size()` check would wave it through.
    #[test]
    fn load_zip_enforces_actual_bytes_over_a_forged_declared_size() {
        use std::io::Write;
        // Real content ~2 KiB (well over our test cap of 100), but highly
        // compressible so the archive stays tiny.
        let payload = MIN_GERBER.repeat(40);
        let real = payload.len() as u32;
        assert!(real > 100, "payload must exceed the test cap");
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            w.start_file("bomb-F_Cu.gtl", opts).unwrap();
            w.write_all(&payload).unwrap();
            w.finish().unwrap();
        }
        // Honest headers: our own cap rejects the oversized entry.
        let err = load_zip_capped(buf.clone(), 100, MAX_TOTAL_BYTES, MAX_ZIP_ENTRIES)
            .expect_err("an entry over the cap must be rejected")
            .to_string();
        assert!(err.contains("per-file limit"), "got: {err}");

        // Local file header (PK\x03\x04): uncompressed size at +22.
        forge_u32(&mut buf, b"PK\x03\x04", 22, real, 10);
        // Central directory header (PK\x01\x02): uncompressed size at +24 —
        // this is the field `entry.size()` reports.
        forge_u32(&mut buf, b"PK\x01\x02", 24, real, 10);

        // Cap of 100: above the forged 10 (so a declared-size check passes it) but
        // below the real payload (so an actual-bytes check must reject it). zip 9+
        // also refuses to read past the declared size, so either error is a pass.
        let err = load_zip_capped(buf, 100, MAX_TOTAL_BYTES, MAX_ZIP_ENTRIES)
            .expect_err("a forged small declaration must not bypass the cap")
            .to_string();
        assert!(
            err.contains("per-file limit") || err.contains("extracting"),
            "got: {err}"
        );
    }

    // A small honest zip still loads through the capped path.
    #[test]
    fn load_zip_capped_accepts_within_limit() {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            w.start_file("board-F_Cu.gtl", opts).unwrap();
            w.write_all(MIN_GERBER).unwrap();
            w.finish().unwrap();
        }
        let (board, _, _) =
            load_zip_capped(buf, MAX_LAYER_FILE_BYTES, MAX_TOTAL_BYTES, MAX_ZIP_ENTRIES).unwrap();
        assert_eq!(board.layers.len(), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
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

    /// A stored zip of `n` copies of `MIN_GERBER`, each a distinct copper layer.
    fn zip_of_n_layers(n: usize) -> Vec<u8> {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for i in 0..n {
                w.start_file(format!("board-{i}-F_Cu.gtl"), opts).unwrap();
                w.write_all(MIN_GERBER).unwrap();
            }
            w.finish().unwrap();
        }
        buf
    }

    // #326: entries each under the per-entry cap, whose sum passes the aggregate
    // cap, must fail loud — the per-entry check alone waved N x cap through.
    #[test]
    fn load_zip_capped_rejects_aggregate_over_total_limit() {
        let one = MIN_GERBER.len() as u64;
        let buf = zip_of_n_layers(3);
        // Per-entry cap clears every entry; the total cap sits between two and
        // three of them, so the third entry tips it.
        let err = load_zip_capped(buf, one + 10, 2 * one + 10, MAX_ZIP_ENTRIES)
            .expect_err("three entries over the aggregate cap must be rejected")
            .to_string();
        assert!(err.contains("total limit"), "got: {err}");
        assert!(!err.contains("per-file limit"), "wrong cap named: {err}");
    }

    // #326: an aggregate cap that exactly fits still loads (boundary is >, not >=).
    #[test]
    fn load_zip_capped_accepts_aggregate_at_total_limit() {
        let one = MIN_GERBER.len() as u64;
        let buf = zip_of_n_layers(3);
        let (board, _, _) = load_zip_capped(buf, one, 3 * one, MAX_ZIP_ENTRIES).unwrap();
        assert_eq!(board.layers.len(), 3);
    }

    // #326: more entries than the count cap fails before any entry is extracted.
    #[test]
    fn load_zip_capped_rejects_too_many_entries() {
        let buf = zip_of_n_layers(5);
        let err = load_zip_capped(buf, MAX_LAYER_FILE_BYTES, MAX_TOTAL_BYTES, 4)
            .expect_err("five entries over a four-entry cap must be rejected")
            .to_string();
        assert!(err.contains("entry limit"), "got: {err}");
        // At the cap exactly it still loads.
        let (board, _, _) =
            load_zip_capped(zip_of_n_layers(4), MAX_LAYER_FILE_BYTES, MAX_TOTAL_BYTES, 4).unwrap();
        assert_eq!(board.layers.len(), 4);
    }

    // A normal small pack still loads through the public, real-constant path.
    #[test]
    fn load_zip_accepts_a_normal_small_pack() {
        let (board, fmt, _) = load_zip(zip_of_n_layers(6)).unwrap();
        assert_eq!(board.layers.len(), 6);
        assert!(fmt.is_some());
    }

    #[test]
    fn check_total_bites_only_past_the_limit() {
        assert!(check_total(10, 10, "a.gtl").is_ok());
        let err = check_total(11, 10, "a.gtl").unwrap_err().to_string();
        assert!(
            err.contains("a.gtl") && err.contains("total limit"),
            "got: {err}"
        );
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
