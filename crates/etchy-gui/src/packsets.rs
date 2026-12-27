//! Several sets of Gerbers in one zip.
//!
//! A release from Altium has the same layers once for every variant, and for the board and
//! its panel. Put together they would be a board that nobody made, so only one set is read,
//! and the user says which. Working out the sets needs only names and what each file is.

use std::collections::{BTreeMap, BTreeSet};

use etchy_core::{classify, LayerKind};

/// What a file in a zip is, by its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sort {
    Gerber,
    Drill,
    Placement,
    Other,
}

/// A file in a zip.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// Its place in the zip.
    pub index: usize,
    /// With `/` between folders.
    pub path: String,
    pub sort: Sort,
    /// The layer of a Gerber, by its name and by what it says itself.
    pub kind: LayerKind,
    /// Equal for two files that say the same, see [`print_of`].
    pub print: u64,
}

/// Files that make one board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackSet {
    /// Its folder in the zip, or [`TOP`].
    pub folder: String,
    /// Other folders with the same set in them.
    pub also: Vec<String>,
    pub gerbers: usize,
    pub drills: usize,
    /// Places in the zip.
    pub files: Vec<usize>,
    /// Those of the files in the other folders, which say the same.
    pub same: Vec<usize>,
}

impl PackSet {
    /// All of a zip that has only one board in it. `count` is of all its files, since one can
    /// say late what it is.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn whole(entries: &[Entry], count: usize) -> Self {
        let of = |sort| entries.iter().filter(move |e| e.sort == sort);
        let folder = of(Sort::Gerber).next().map_or("", |e| above(&e.path));
        Self {
            folder: if folder.is_empty() { TOP } else { folder }.to_string(),
            also: vec![],
            gerbers: of(Sort::Gerber).count(),
            drills: of(Sort::Drill).count(),
            files: (0..count).collect(),
            same: vec![],
        }
    }

    /// The names of its Gerbers, and the last two folders on the way to them, in lower case.
    /// What is above those is the name of the release.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn names(&self, entries: &[Entry]) -> Vec<String> {
        let mut names = self.files_named(entries);
        names.extend(self.folder.rsplit('/').take(2).map(str::to_lowercase));
        names
    }

    /// The names of its Gerbers in lower case.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn files_named(&self, entries: &[Entry]) -> Vec<String> {
        let own = entries
            .iter()
            .filter(|e| e.sort == Sort::Gerber && self.files.contains(&e.index));
        let mut names: Vec<String> = own.map(|e| name(&e.path).to_lowercase()).collect();
        names.sort_unstable();
        names
    }

    /// What its layers and drills say, to know another set with the same ones.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn layers(&self, entries: &[Entry]) -> Vec<(String, u64)> {
        let is_layer = |e: &&Entry| matches!(e.sort, Sort::Gerber | Sort::Drill);
        let own = entries.iter().filter(is_layer);
        let own = own.filter(|e| self.files.contains(&e.index));
        let mut layers: Vec<_> = own.map(|e| (name(&e.path).to_string(), e.print)).collect();
        layers.sort_unstable();
        layers
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_in(&self, folder: &str) -> bool {
        self.folder == folder || self.also.iter().any(|own| own == folder)
    }
}

/// A number for what a file says, without when and by what it was made. Altium writes the
/// same Gerbers once for each variant, and only their dates differ.
pub(crate) fn print_of(bytes: &[u8], sort: Sort) -> u64 {
    use std::hash::{Hash, Hasher};
    let says_nothing = |line: &[u8]| match sort {
        Sort::Gerber => {
            // One line can have more commands after the comment.
            let alone = line.strip_suffix(b"%").unwrap_or(line).strip_suffix(b"*");
            if alone.is_none_or(|command| command.contains(&b'*')) {
                return false;
            }
            // KiCad can have the attributes in comments.
            let line = line.strip_prefix(b"G04 #@! ").unwrap_or(line);
            let line = line.strip_prefix(b"%").unwrap_or(line);
            let starts = [
                &b"G04"[..],
                b"TF.CreationDate",
                b"TF.GenerationSoftware",
                // Altium makes a new one for each export.
                b"TF.SameCoordinates",
            ];
            starts.iter().any(|start| line.starts_with(start))
        }
        Sort::Drill => line.starts_with(b"; DRILL file"),
        Sort::Placement | Sort::Other => false,
    };
    let lines = bytes.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    // Above the header are the date, the variant and the file's own name.
    let is_header = |line: &[u8]| {
        let line = line.to_ascii_lowercase();
        line.windows(10).any(|w| w == b"designator") && line.windows(8).any(|w| w == b"center-x")
    };
    let skip = match sort {
        Sort::Placement => lines.clone().position(is_header).unwrap_or(0),
        _ => 0,
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for line in lines.skip(skip).filter(|line| !says_nothing(line)) {
        line.hash(&mut hasher);
    }
    hasher.finish()
}

/// The name of the set that is in no folder.
pub(crate) const TOP: &str = "(top folder)";

/// Where a file or folder is.
fn above(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The layer that a file name stands for.
pub(crate) fn kind_of(path: &str) -> LayerKind {
    let file = name(path);
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    classify(stem, ext)
}

/// Whether a board has only one file for this layer. There can be several of any other.
pub(crate) fn is_once(kind: &LayerKind) -> bool {
    !matches!(
        kind,
        LayerKind::Other
            | LayerKind::Documentation
            | LayerKind::Outline
            | LayerKind::Drill(_)
            | LayerKind::Placement
    )
}

/// The layers in a folder that a board has only once, and the names of all its files.
#[derive(Default)]
struct Folder {
    layers: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl Folder {
    fn clashes(&self, other: &Self) -> bool {
        !self.layers.is_disjoint(&other.layers) || !self.names.is_disjoint(&other.names)
    }
}

/// The sets of a zip if it has several. Empty if all its layers can be of one board, as in a
/// zip with a folder for copper and one for the masks.
pub(crate) fn sets_of(entries: &[Entry]) -> Vec<PackSet> {
    let mut folders: BTreeMap<&str, Folder> = BTreeMap::new();
    for entry in entries.iter().filter(|e| e.sort == Sort::Gerber) {
        let folder = folders.entry(above(&entry.path)).or_default();
        if is_once(&entry.kind) {
            folder.layers.insert(format!("{:?}", entry.kind));
        }
        folder.names.insert(name(&entry.path).to_lowercase());
    }
    let clash = |list: &[&str]| {
        let mut seen = Folder::default();
        list.iter().any(|folder| {
            let clashes = seen.clashes(&folders[folder]);
            seen.layers.extend(folders[folder].layers.iter().cloned());
            seen.names.extend(folders[folder].names.iter().cloned());
            clashes
        })
    };
    let all: Vec<&str> = folders.keys().copied().collect();
    if !clash(&all) {
        return vec![];
    }

    // Folders beside each other can still be one board.
    let mut beside: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for folder in all {
        beside.entry(above(folder)).or_default().push(folder);
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for (parent, list) in beside {
        match list.len() > 1 && !clash(&list) {
            true => groups.push((parent, list)),
            false => groups.extend(list.into_iter().map(|folder| (folder, vec![folder]))),
        }
    }

    // The group that each drill and placement file goes with.
    let mut goes_with: BTreeMap<usize, usize> = BTreeMap::new();
    for entry in entries {
        let own = above(&entry.path);
        // A folder with Gerbers of its own keeps what is in it.
        if !matches!(entry.sort, Sort::Drill | Sort::Placement) || folders.contains_key(own) {
            continue;
        }
        let is_beside = |gerbers: &&str| {
            let parent = above(gerbers);
            // `NC Drill` is beside `Gerber`, and some have the drill file one up.
            own == parent
                || (above(own) == parent && !own.is_empty())
                || own.starts_with(&format!("{gerbers}/"))
        };
        let near: Vec<usize> = (0..groups.len())
            .filter(|n| groups[*n].1.iter().any(is_beside))
            .collect();
        let found = match near[..] {
            [one] => Some(one),
            // Beside a board and its panel only its name says which it is for.
            _ => by_name(entry, &near, |n| {
                let folders = &groups[n].1;
                let is_own =
                    |e: &&Entry| e.sort == Sort::Gerber && folders.contains(&above(&e.path));
                entries
                    .iter()
                    .filter(is_own)
                    .map(|e| stem(&e.path))
                    .collect()
            }),
        };
        if let Some(found) = found {
            goes_with.insert(entry.index, found);
        }
    }

    // With what each has: its layers and drills, and its placement files.
    let mut sets: Vec<(PackSet, [Vec<u64>; 2])> = Vec::new();
    for (n, (folder, gerbers)) in groups.into_iter().enumerate() {
        let belongs = |entry: &&Entry| {
            gerbers.contains(&above(&entry.path)) || goes_with.get(&entry.index) == Some(&n)
        };
        let files: Vec<&Entry> = entries.iter().filter(belongs).collect();
        let prints = |sorts: &[Sort]| {
            let own = files.iter().filter(|e| sorts.contains(&e.sort));
            let mut prints: Vec<(&str, u64)> = own.map(|e| (name(&e.path), e.print)).collect();
            prints.sort_unstable();
            prints
        };
        let layers = prints(&[Sort::Gerber, Sort::Drill]);
        let layers: Vec<_> = layers
            .into_iter()
            .map(|(name, print)| hash(&(name, print)))
            .collect();
        // The variant is in the name of a placement file.
        let mut parts: Vec<u64> = prints(&[Sort::Placement])
            .into_iter()
            .map(|p| p.1)
            .collect();
        parts.sort_unstable();
        let folder = if folder.is_empty() { TOP } else { folder }.to_string();
        // A set with fewer placement files says nothing else than one that has those and more.
        let within = |a: &[u64], b: &[u64]| a.iter().all(|print| b.contains(print));
        let same = sets.iter_mut().find(|(_, [own, own_parts])| {
            *own == layers && (within(&parts, own_parts) || within(own_parts, &parts))
        });
        let count = |sort| files.iter().filter(|e| e.sort == sort).count();
        let mut also = Vec::new();
        if let Some((set, [_, own_parts])) = same {
            if parts.len() <= own_parts.len() {
                set.also.push(folder);
                set.same.extend(files.iter().map(|e| e.index));
                continue;
            }
            // This one has more, so it takes the place of the other.
            also = std::mem::take(&mut set.also);
            also.push(std::mem::replace(&mut set.folder, folder));
            set.also = also;
            let others = std::mem::take(&mut set.files);
            set.same.extend(others);
            set.files = files.iter().map(|e| e.index).collect();
            *own_parts = parts;
            continue;
        }
        let set = PackSet {
            folder,
            also,
            gerbers: count(Sort::Gerber),
            drills: count(Sort::Drill),
            files: files.iter().map(|e| e.index).collect(),
            same: vec![],
        };
        sets.push((set, [layers, parts]));
    }
    sets.into_iter().map(|(set, _)| set).collect()
}

/// The name of a file in lower case, without its ending.
fn stem(path: &str) -> String {
    let file = name(path).to_lowercase();
    file.rsplit_once('.')
        .map_or(file.clone(), |(stem, _)| stem.to_string())
}

/// Of several sets the one whose Gerbers have the name that this file starts with. `None` if no
/// name or more than one is as good.
fn by_name(entry: &Entry, near: &[usize], stems: impl Fn(usize) -> Vec<String>) -> Option<usize> {
    let own = stem(&entry.path);
    let length = |n: usize| {
        let stems = stems(n).into_iter();
        stems
            .filter(|s| own.starts_with(s.as_str()))
            .map(|s| s.len())
            .max()
    };
    let lengths: Vec<(usize, usize)> = near
        .iter()
        .filter_map(|n| Some((*n, length(*n)?)))
        .collect();
    let most = lengths.iter().map(|(_, length)| *length).max()?;
    let best: Vec<usize> = lengths
        .iter()
        .filter(|(_, l)| *l == most)
        .map(|(n, _)| *n)
        .collect();
    match best[..] {
        [one] => Some(one),
        _ => None,
    }
}

pub(crate) fn hash(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(value)
}

/// Drill and placement files that are in none of the sets. They are left out, and that has to
/// be said.
pub(crate) fn left_out<'a>(entries: &'a [Entry], sets: &[PackSet]) -> Vec<&'a str> {
    let own = sets.iter().flat_map(|s| s.files.iter().chain(&s.same));
    let used: BTreeSet<usize> = own.copied().collect();
    let fab = |e: &&Entry| matches!(e.sort, Sort::Drill | Sort::Placement);
    let left = entries
        .iter()
        .filter(fab)
        .filter(|e| !used.contains(&e.index));
    left.map(|e| e.path.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(paths: &[&str]) -> Vec<Entry> {
        let sort = |path: &str| match name(path).rsplit('.').next().unwrap() {
            "TXT" | "drl" => Sort::Drill,
            "csv" => Sort::Placement,
            "pdf" | "step" => Sort::Other,
            _ => Sort::Gerber,
        };
        let entry = |(index, path): (usize, &&str)| Entry {
            index,
            path: path.to_string(),
            sort: sort(path),
            kind: kind_of(path),
            print: index as u64,
        };
        paths.iter().enumerate().map(entry).collect()
    }

    fn folders(sets: &[PackSet]) -> Vec<&str> {
        sets.iter().map(|s| s.folder.as_str()).collect()
    }

    #[test]
    fn one_board_is_no_choice() {
        for paths in [
            &["b.GTL", "b.GBL", "b.TXT"][..],
            &["fab/b.GTL", "fab/b.GBL", "fab/drill/b.TXT"],
            &["copper/b.GTL", "copper/b.GBL", "mask/b.GTS", "mask/b.GBS"],
            // Altium has several mechanical layers.
            &["a/b.GTL", "a/b.GM1", "docs/c.GM1"],
            &[],
        ] {
            assert_eq!(sets_of(&entries(paths)), [], "{paths:?}");
        }
    }

    #[test]
    fn a_release_has_a_set_for_each_variant_and_the_panel() {
        let entries = entries(&[
            "Assembly/Ext/Gerber/b.GTL",
            "Assembly/Ext/Gerber/b.GBL",
            "Assembly/Ext/NC Drill/b.TXT",
            "Assembly/Ext/Pick Place/b.csv",
            "Assembly/Gerber/b_Panel.GTL",
            "Assembly/Gerber/b_Panel.GBL",
            "Assembly/NC Drill/b_Panel.TXT",
            "Assembly/Drawings/b.pdf",
            "Sources/b.csv",
            "Fabrication/Gerber/b.GTL",
        ]);
        let sets = sets_of(&entries);
        assert_eq!(
            folders(&sets),
            [
                "Assembly/Gerber",
                "Assembly/Ext/Gerber",
                "Fabrication/Gerber"
            ]
        );
        assert_eq!(sets[0].files, [4, 5, 6]);
        assert_eq!(sets[1].files, [0, 1, 2, 3]);
        assert_eq!((sets[1].gerbers, sets[1].drills), (2, 1));
        assert_eq!(left_out(&entries, &sets), ["Sources/b.csv"]);
    }

    #[test]
    fn the_same_set_twice_is_one() {
        let mut entries = entries(&["a/b.GTL", "a/b.TXT", "c/b.GTL", "c/b.TXT", "d/b.GTL"]);
        for (n, stamp) in [(2, 0), (3, 1)] {
            entries[n].print = stamp;
        }
        let sets = sets_of(&entries);
        assert_eq!(folders(&sets), ["a", "d"]);
        assert_eq!(sets[0].also, ["c"]);
        assert!(left_out(&entries, &sets).is_empty());
        assert!(sets[0].is_in("c") && sets[0].is_in("a") && !sets[0].is_in("d"));
    }

    #[test]
    fn placement_files_that_differ_are_a_choice_and_missing_ones_are_not() {
        let mut entries = entries(&[
            "a/b.GTL", "c/b.GTL", "c/x.csv", "d/b.GTL", "d/y.csv", "e/b.GTL", "e/z.csv",
        ]);
        for (n, print) in [(1, 0), (3, 0), (5, 0), (4, 2)] {
            entries[n].print = print;
        }
        let sets = sets_of(&entries);
        // `c` and `d` say the same, and `a` has no placement file at all.
        assert_eq!(folders(&sets), ["c", "e"]);
        assert_eq!(sets[0].also, ["a", "d"]);
        assert_eq!(sets[0].files, [1, 2]);
    }

    #[test]
    fn a_print_leaves_out_dates_and_nothing_else() {
        let gerber = |s: &str| print_of(s.as_bytes(), Sort::Gerber);
        let one = gerber("G04 made on Monday*\n%TF.CreationDate,1*%\n%FSLAX46Y46*%\nX1Y1D01*\n");
        assert_eq!(
            one,
            gerber("%TF.CreationDate,2*%\r\n%FSLAX46Y46*%\r\nX1Y1D01*\r\n")
        );
        assert_ne!(one, gerber("%FSLAX46Y46*%\nX1Y2D01*\n"));
        // What comes after a comment on its line counts, and so does an open one.
        assert_ne!(gerber("G04 a*X1Y1D03*"), gerber("G04 a*X2Y1D03*"));
        assert_ne!(
            gerber("%TF.CreationDate,1*%X1Y1D03*"),
            gerber("%TF.CreationDate,1*%X2Y1D03*")
        );
        assert_ne!(gerber("G04 a\n*X1Y1D03*"), gerber("G04 b\n*X1Y1D03*"));
        let kicad = |s: &str| gerber(&format!("G04 #@! {s}*\nX1Y1D01*\n"));
        assert_eq!(kicad("TF.CreationDate,1"), kicad("TF.CreationDate,2"));
        assert_eq!(
            kicad("TF.SameCoordinates,A1"),
            kicad("TF.SameCoordinates,B2")
        );
        assert_ne!(
            kicad("TF.FilePolarity,Negative"),
            kicad("TF.FilePolarity,Positive")
        );
        let drill = |s: &str| print_of(s.as_bytes(), Sort::Drill);
        assert_ne!(drill(";TYPE=PLATED\nT1"), drill(";TYPE=NON_PLATED\nT1"));
        let parts = |s: &str| print_of(s.as_bytes(), Sort::Placement);
        let table = "Designator Center-X(mm)\nR1 5";
        assert_eq!(
            parts(&format!("Variant: A\n{table}")),
            parts(&format!("Variant: B\n{table}"))
        );
        assert_ne!(parts(table), parts(&table.replace('5', "6")));
    }

    #[test]
    fn split_folders_of_two_boards_stay_together() {
        let entries = entries(&[
            "v1/copper/b.GTL",
            "v1/mask/b.GTS",
            "v2/copper/b.GTL",
            "v2/mask/b.GTS",
            "v2/b.drl",
            "x/y/z.drl",
        ]);
        let sets = sets_of(&entries);
        assert_eq!(folders(&sets), ["v1", "v2"]);
        assert_eq!(sets[1].files, [2, 3, 4]);
        assert_eq!(left_out(&entries, &sets), ["x/y/z.drl"]);
    }

    #[test]
    fn a_layer_that_only_the_file_names_itself_still_tells_boards_apart() {
        let mut entries = entries(&["Board/b_Signal.gbr", "Panel/b_Panel_Signal.gbr"]);
        assert_eq!(sets_of(&entries), []);
        for entry in &mut entries {
            entry.kind = LayerKind::TopCopper;
        }
        assert_eq!(folders(&sets_of(&entries)), ["Board", "Panel"]);
    }

    #[test]
    fn a_drill_file_beside_two_sets_goes_by_its_name_or_is_left_out() {
        let files = [
            "Gerber/b.GTL",
            "Gerber Panel/b_Panel.GTL",
            "NC Drill/b-RoundHoles.TXT",
            "NC Drill Panel/b_Panel-RoundHoles.TXT",
            "NC Drill/other.TXT",
        ];
        let entries = entries(&files);
        let sets = sets_of(&entries);
        assert_eq!(folders(&sets), ["Gerber", "Gerber Panel"]);
        assert_eq!(
            (&sets[0].files[..], &sets[1].files[..]),
            (&[0, 2][..], &[1, 3][..])
        );
        assert_eq!(left_out(&entries, &sets), ["NC Drill/other.TXT"]);
    }

    #[test]
    fn a_set_can_be_in_no_folder() {
        let sets = sets_of(&entries(&["b.GTL", "b.TXT", "old/b.GTL"]));
        assert_eq!(folders(&sets), [TOP, "old"]);
        assert_eq!(sets[0].files, [0, 1]);
        // The drill file is beside Gerbers of its own folder.
        assert_eq!(sets[1].files, [2]);
    }
}
