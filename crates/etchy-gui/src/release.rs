//! Which sets of Gerbers of two releases belong together, and what one release has that the
//! other does not. Only names, sizes and counts: no files and no screen.

use std::collections::{BTreeMap, BTreeSet};

use crate::packsets::{Entry, PackSet, Sort};

/// What matching needs to know about a set.
#[derive(Clone, Debug, Default)]
pub(crate) struct SetFacts {
    /// Every folder it is in.
    pub folders: Vec<String>,
    /// Width and height in nm, or `None` if it could not be read.
    pub size: Option<(i64, i64)>,
    pub is_panel: bool,
}

/// The sets to compare, by their places in the lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Match {
    Pair(usize, usize),
    /// Several pairs are as good as each other.
    Ask,
    /// Both have a single board and they do not fit, but these panels do.
    OnlyPanels(usize, usize),
    /// No set fits another.
    Nothing,
}

/// `fits` says whether two sets pass the check for the same board.
pub(crate) fn match_sets(
    old: &[SetFacts],
    new: &[SetFacts],
    fits: impl Fn(usize, usize) -> bool,
) -> Match {
    let singles = |sets: &[SetFacts]| sets.iter().any(|s| s.size.is_some() && !s.is_panel);
    let all = || (0..old.len()).flat_map(|o| (0..new.len()).map(move |n| (o, n)));
    let fitting: Vec<(usize, usize)> = all().filter(|(o, n)| fits(*o, *n)).collect();
    let both_single = singles(old) && singles(new);
    let is_single = |(o, n): &&(usize, usize)| !old[*o].is_panel && !new[*n].is_panel;
    let single: Vec<(usize, usize)> = fitting.iter().filter(is_single).copied().collect();
    match (both_single, single.is_empty()) {
        (true, false) => best(old, new, &single),
        (true, true) => match best(old, new, &fitting) {
            Match::Pair(o, n) => Match::OnlyPanels(o, n),
            other => other,
        },
        (false, _) => best(old, new, &fitting),
    }
}

/// The smallest pair, and of several with that size the one from folders with one name.
fn best(old: &[SetFacts], new: &[SetFacts], pairs: &[(usize, usize)]) -> Match {
    let area = |(o, n): &(usize, usize)| -> i128 {
        let of = |s: &SetFacts| s.size.map_or(0, |(w, h)| i128::from(w) * i128::from(h));
        of(&old[*o]) + of(&new[*n])
    };
    let Some(least) = pairs.iter().map(area).min() else {
        return Match::Nothing;
    };
    // Within the 2 % that the check for the same board allows on each side.
    let same: Vec<_> = pairs
        .iter()
        .filter(|p| area(p) * 100 <= least * 105)
        .collect();
    if let [(o, n)] = same[..] {
        return Match::Pair(*o, *n);
    }
    let named = same.iter().filter(|(o, n)| {
        let own: BTreeSet<String> = old[*o].folders.iter().map(|f| f.to_lowercase()).collect();
        let mut others = new[*n].folders.iter();
        others.any(|f| own.contains(&f.to_lowercase()))
    });
    match named.collect::<Vec<_>>()[..] {
        [(o, n)] => Match::Pair(*o, *n),
        _ => Match::Ask,
    }
}

/// What a file in a release is for, in the order of the list.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    SingleGerbers,
    PanelGerbers,
    SingleDrills,
    PanelDrills,
    /// A folder with Gerbers, by its name.
    Variant(String),
    Placement,
    Bom,
    Schematic,
    AssemblyDrawing,
    FabricationDrawing,
    Model,
    DesignFile,
    FabReport,
    /// By the ending of the file.
    Other(String),
}

impl std::fmt::Display for Group {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Group::SingleGerbers => "Single-board Gerbers",
            Group::PanelGerbers => "Panel Gerbers",
            Group::SingleDrills => "Single-board drill files",
            Group::PanelDrills => "Panel drill files",
            Group::Variant(name) => return write!(f, "Folder \"{name}\""),
            Group::Placement => "Placement files",
            Group::Bom => "BOM",
            Group::Schematic => "Schematic",
            Group::AssemblyDrawing => "Assembly drawing",
            Group::FabricationDrawing => "Fabrication drawing",
            Group::Model => "3D model",
            Group::DesignFile => "Design files",
            Group::FabReport => "Reports beside the Gerbers",
            Group::Other(ending) => return write!(f, "Files ending in .{ending}"),
        })
    }
}

/// What a file that is no Gerber and no drill file is for, by its name.
fn group_of(path: &str, sort: Sort) -> Group {
    if sort == Sort::Placement {
        return Group::Placement;
    }
    let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let (stem, ending) = file.rsplit_once('.').unwrap_or((&file, ""));
    let is = |list: &[&str]| list.contains(&ending);
    let document = is(&["pdf", "csv", "xls", "xlsx", "txt", "html", "htm", "ods"]);
    // `Combined.pdf` is no BOM.
    let mut words = stem.split(|c: char| !c.is_alphanumeric());
    if is(&[
        "step", "stp", "stl", "wrl", "iges", "igs", "x_t", "3mf", "glb",
    ]) {
        Group::Model
    } else if is(&[
        "rep", "drr", "ldp", "extrep", "rul", "apr", "apr_lib", "gbrjob",
    ]) {
        Group::FabReport
    } else if is(&[
        "pcbdoc",
        "schdoc",
        "prjpcb",
        "outjob",
        "bomdoc",
        "pcbdwf",
        "prjpcbvariants",
        "schlib",
        "pcblib",
        "intlib",
        "specialstrings",
        "kicad_pcb",
        "kicad_sch",
        "kicad_pro",
        "kicad_prl",
        "kicad_dru",
        "brd",
        "sch",
        "dsn",
        "epro",
    ]) {
        Group::DesignFile
    } else if document && words.any(|w| w == "bom" || w == "bill") {
        Group::Bom
    } else if ending == "pdf" && stem.contains("schematic") {
        Group::Schematic
    } else if ending == "pdf" && (stem.contains("assembl") || stem.contains("assy")) {
        Group::AssemblyDrawing
    } else if ending == "pdf" && stem.contains("fab") {
        Group::FabricationDrawing
    } else {
        Group::Other(ending.to_string())
    }
}

/// Everything in a release, by what it is for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inventory(BTreeMap<Group, Vec<String>>);

impl Inventory {
    /// `is_panel` is for each of the sets.
    pub fn new(entries: &[Entry], sets: &[(&PackSet, bool)]) -> Self {
        let mut found: BTreeMap<Group, Vec<String>> = BTreeMap::new();
        for entry in entries {
            // Gerbers and drills are counted by the folder below, not by the layer.
            if !matches!(entry.sort, Sort::Gerber | Sort::Drill) {
                let group = group_of(&entry.path, entry.sort);
                found.entry(group).or_default().push(entry.path.clone());
            }
        }
        for (set, is_panel) in sets {
            let (gerbers, drills) = match is_panel {
                true => (Group::PanelGerbers, Group::PanelDrills),
                false => (Group::SingleGerbers, Group::SingleDrills),
            };
            let folders = std::iter::once(&set.folder).chain(&set.also);
            found
                .entry(gerbers)
                .or_default()
                .extend(folders.clone().cloned());
            if set.drills > 0 {
                found.entry(drills).or_default().extend(folders.cloned());
            }
        }
        // A release is often in one folder with its own name, which says nothing.
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        let first = |path: &str| path.split_once('/').map(|(top, _)| format!("{top}/"));
        let top = paths.first().and_then(|p| first(p)).unwrap_or_default();
        let shared = if paths.iter().all(|p| p.starts_with(&top)) {
            top.len()
        } else {
            0
        };
        for (set, _) in sets {
            for folder in std::iter::once(&set.folder).chain(&set.also) {
                let own = folder.get(shared..).unwrap_or_default();
                // `Gerber` itself is no variant.
                if let Some((name, _)) = own.split_once('/') {
                    let list = found.entry(Group::Variant(name.to_string())).or_default();
                    if list.is_empty() {
                        list.push(name.to_string());
                    }
                }
            }
        }
        Self(found)
    }

    #[cfg(test)]
    fn count(&self, group: &Group) -> usize {
        self.0.get(group).map_or(0, Vec::len)
    }
}

/// A group that the two releases do not have the same number of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Difference {
    pub group: Group,
    pub old: Vec<String>,
    pub new: Vec<String>,
}

impl Difference {
    /// `BOM`, or `BOM: 5 in old, 4 in new` if both have some.
    pub fn text(&self) -> String {
        match (self.old.len(), self.new.len()) {
            (0, _) | (_, 0) => self.group.to_string(),
            (old, new) => format!("{}: {old} in old, {new} in new", self.group),
        }
    }
}

pub(crate) fn differences(old: &Inventory, new: &Inventory) -> Vec<Difference> {
    let groups: BTreeSet<&Group> = old.0.keys().chain(new.0.keys()).collect();
    let of = |side: &Inventory, group: &Group| side.0.get(group).cloned().unwrap_or_default();
    let all = groups.into_iter().map(|group| Difference {
        group: group.clone(),
        old: of(old, group),
        new: of(new, group),
    });
    all.filter(|d| d.old.len() != d.new.len()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(folders: &[&str], (w, h): (i64, i64), is_panel: bool) -> SetFacts {
        SetFacts {
            folders: folders.iter().map(|f| f.to_string()).collect(),
            size: Some((w * 1_000_000, h * 1_000_000)),
            is_panel,
        }
    }

    /// As the check for the same board, near enough.
    fn matched(old: &[SetFacts], new: &[SetFacts]) -> Match {
        match_sets(old, new, |o, n| match (old[o].size, new[n].size) {
            (Some(a), Some(b)) => {
                let slack = a.0.max(a.1).max(b.0).max(b.1) / 50;
                (a.0 - b.0).abs() <= slack && (a.1 - b.1).abs() <= slack
            }
            _ => false,
        })
    }

    #[test]
    fn the_only_pair_that_fits_is_taken() {
        let board = set(&["a"], (65, 25), false);
        let panel = set(&["p"], (366, 191), true);
        let other = set(&["q"], (366, 275), true);
        assert_eq!(
            matched(&[board.clone()], &[board.clone()]),
            Match::Pair(0, 0)
        );
        assert_eq!(
            matched(
                &[panel.clone(), board.clone()],
                &[other.clone(), board.clone()]
            ),
            Match::Pair(1, 1)
        );
        // Only panels, on both sides.
        assert_eq!(
            matched(&[panel.clone()], &[panel.clone()]),
            Match::Pair(0, 0)
        );
        // One release has the board alone, and the panels differ.
        assert_eq!(matched(&[board, panel], &[other]), Match::Nothing);
    }

    #[test]
    fn of_several_sizes_the_single_board_is_taken() {
        let both = [set(&["p"], (366, 191), true), set(&["a"], (65, 25), false)];
        assert_eq!(matched(&both, &both), Match::Pair(1, 1));
    }

    #[test]
    fn of_one_size_the_folder_decides_or_the_user() {
        let red = |f: &str| set(&[f], (65, 25), false);
        let old = [red("Red/Gerber"), red("Blue/Gerber")];
        assert_eq!(matched(&old, &[red("blue/gerber")]), Match::Pair(1, 0));
        assert_eq!(matched(&old, &[red("Green/Gerber")]), Match::Ask);
        assert_eq!(
            matched(&old, &[red("Red/Gerber"), red("Blue/Gerber")]),
            Match::Ask
        );
    }

    #[test]
    fn panels_do_not_stand_in_for_boards_without_a_word() {
        let old = [set(&["a"], (65, 25), false), set(&["p"], (366, 191), true)];
        let new = [set(&["a"], (80, 25), false), set(&["p"], (366, 191), true)];
        assert_eq!(matched(&old, &new), Match::OnlyPanels(1, 1));
    }

    #[test]
    fn a_set_that_can_not_be_read_fits_nothing() {
        let bad = SetFacts {
            folders: vec!["a".into()],
            ..SetFacts::default()
        };
        let panel = set(&["p"], (366, 191), true);
        assert_eq!(matched(&[bad.clone()], &[bad.clone()]), Match::Nothing);
        assert_eq!(matched(&[bad, panel.clone()], &[panel]), Match::Pair(1, 0));
    }

    #[test]
    fn every_file_has_its_group() {
        for (path, group) in [
            ("a/BOM/BOM_x(Red).csv", Group::Bom),
            ("a/x bom.xlsx", Group::Bom),
            ("a/Combined.pdf", Group::Other("pdf".into())),
            ("a/Drawings/Schematic_x.PDF", Group::Schematic),
            ("a/AssyDrawing_x.PDF", Group::AssemblyDrawing),
            ("a/FabricationDrawing_x.PDF", Group::FabricationDrawing),
            ("a/x.step", Group::Model),
            ("Sources/x.PcbDoc", Group::DesignFile),
            ("Sources/x.BomDoc", Group::DesignFile),
            ("a/Gerber/x.EXTREP", Group::FabReport),
            ("a/readme", Group::Other(String::new())),
        ] {
            assert_eq!(group_of(path, Sort::Other), group, "{path}");
        }
        assert_eq!(group_of("a/x.csv", Sort::Placement), Group::Placement);
    }

    fn inventory(paths: &[&str], sets: &[(&str, &[&str], bool)]) -> Inventory {
        let entry = |(index, path): (usize, &&str)| Entry {
            index,
            path: path.to_string(),
            sort: Sort::Other,
            print: 0,
        };
        let entries: Vec<Entry> = paths.iter().enumerate().map(entry).collect();
        let sets: Vec<(PackSet, bool)> = (sets.iter())
            .map(|(folder, also, is_panel)| {
                let set = PackSet {
                    folder: folder.to_string(),
                    also: also.iter().map(|f| f.to_string()).collect(),
                    gerbers: 2,
                    drills: 1,
                    files: vec![],
                };
                (set, *is_panel)
            })
            .collect();
        let sets: Vec<(&PackSet, bool)> = sets.iter().map(|(s, p)| (s, *p)).collect();
        Inventory::new(&entries, &sets)
    }

    #[test]
    fn what_is_missing_is_listed_with_its_number() {
        let old = inventory(
            &["A/BOM/BOM.csv", "B/BOM/BOM.csv", "A/x.step", "S/x.pdf"],
            &[
                ("A/Ext/Gerber", &["B/Ext/Gerber"], false),
                ("A/Gerber", &["B/Gerber"], true),
            ],
        );
        let new = inventory(
            &["A/BOM/BOM.csv", "A/x.step", "S/x.pdf"],
            &[("A/Gerber", &[], true)],
        );
        let texts: Vec<String> = differences(&old, &new)
            .iter()
            .map(Difference::text)
            .collect();
        assert_eq!(
            texts,
            [
                "Single-board Gerbers",
                "Panel Gerbers: 2 in old, 1 in new",
                "Single-board drill files",
                "Panel drill files: 2 in old, 1 in new",
                "Folder \"B\"",
                "BOM: 2 in old, 1 in new",
            ]
        );
        assert_eq!(differences(&old, &old), []);
    }

    #[test]
    fn a_folder_around_everything_is_no_variant() {
        let own = inventory(
            &["Rev A/Red/x.step", "Rev A/Blue/x.step"],
            &[("Rev A/Red/Gerber", &["Rev A/Blue/Gerber"], false)],
        );
        assert_eq!(own.count(&Group::Variant("Red".into())), 1);
        assert_eq!(own.count(&Group::Variant("Rev A".into())), 0);
        // Gerbers right at the top belong to no variant.
        let plain = inventory(&["x.step"], &[("Gerber", &[], false)]);
        assert_eq!(plain.0.len(), 3);
    }
}
