//! Comparing nets by the pins on them. A name never decides whether a
//! connection changed.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::parts::PartMatch;
use crate::{Circuit, Pin};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetKind {
    Added,
    Removed,
    /// Pins were lost or gained. The name may have changed too.
    Connections,
    /// The same pins under another name.
    Renamed,
    /// The same pins, and the design tool made up both names.
    AutoRenamed,
}

/// One net that is not the same in both revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NetChange {
    pub kind: NetKind,
    /// The net's name in each revision. `None` where it does not exist.
    pub old: Option<String>,
    pub new: Option<String>,
    /// Pins are named as in the new revision. A removed part keeps its old
    /// designator, so a pin is here twice if a removed part and the part that
    /// took over its designator both left the net.
    pub lost: Vec<Pin>,
    pub gained: Vec<Pin>,
    /// The pins in `lost` that went because their part was removed.
    pub from_removed_parts: Vec<Pin>,
    /// Other old nets that gave this net two or more pins, or their only pin.
    pub joined_from: Vec<String>,
    /// Other new nets that took two or more pins from this net, or that have
    /// one pin and took it from this net.
    pub split_into: Vec<String>,
}

/// Several nets renamed only because a sheet in their path was renamed. Each
/// one is still in [`NetChanges::changes`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SheetRename {
    pub old: String,
    pub new: String,
    pub nets: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NetChanges {
    pub changes: Vec<NetChange>,
    pub sheet_renames: Vec<SheetRename>,
}

/// Fewer renames than this are shown one by one.
const SHEET_RENAME_MIN: usize = 3;

/// An old or new pin under one naming. `gone` keeps the pins of a removed part
/// apart from those of a part that now has the same designator.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SidedPin {
    pin: Pin,
    gone: bool,
}

type PinSets<'a> = BTreeMap<&'a str, BTreeSet<SidedPin>>;

/// Compares every pin of every net, including those of added and removed parts.
pub fn net_changes(old: &Circuit, new: &Circuit, m: &PartMatch) -> NetChanges {
    let new_names: BTreeMap<&str, &str> = m
        .pairs
        .iter()
        .map(|(o, n)| (o.as_str(), n.as_str()))
        .collect();
    let old_nets = pin_sets(old, |pin| match new_names.get(pin.part.as_str()) {
        Some(part) => SidedPin {
            pin: Pin::new(*part, &pin.number),
            gone: false,
        },
        None => SidedPin {
            pin: pin.clone(),
            gone: true,
        },
    });
    let new_nets = pin_sets(new, |pin| SidedPin {
        pin: pin.clone(),
        gone: false,
    });
    let (on_old, on_new) = (nets_by_pin(&old_nets), nets_by_pin(&new_nets));

    let pairs = pair_nets(&old_nets, &new_nets, &on_new);
    let paired_new: BTreeSet<&str> = pairs.values().copied().collect();
    let sides = old_nets
        .keys()
        .map(|o| (Some(*o), pairs.get(o).copied()))
        .chain(
            new_nets
                .keys()
                .filter(|n| !paired_new.contains(*n))
                .map(|n| (None, Some(*n))),
        );

    let none = BTreeSet::new();
    let mut changes = Vec::new();
    for (o, n) in sides {
        let old_pins = o.map_or(&none, |o| &old_nets[o]);
        let new_pins = n.map_or(&none, |n| &new_nets[n]);
        let lost: Vec<&SidedPin> = old_pins.difference(new_pins).collect();
        let gained: Vec<&SidedPin> = new_pins.difference(old_pins).collect();
        let kind = match (o, n) {
            (None, _) => NetKind::Added,
            (_, None) => NetKind::Removed,
            _ if !lost.is_empty() || !gained.is_empty() => NetKind::Connections,
            (Some(o), Some(n)) if o == n => continue,
            (Some(o), Some(n)) if old.nets()[o].auto_named && new.nets()[n].auto_named => {
                NetKind::AutoRenamed
            }
            _ => NetKind::Renamed,
        };
        changes.push(NetChange {
            kind,
            old: o.map(String::from),
            new: n.map(String::from),
            joined_from: other_ends(&gained, &on_old, o, &old_nets),
            split_into: other_ends(&lost, &on_new, n, &new_nets),
            from_removed_parts: lost
                .iter()
                .filter(|p| p.gone)
                .map(|p| p.pin.clone())
                .collect(),
            lost: lost.into_iter().map(|p| p.pin.clone()).collect(),
            gained: gained.into_iter().map(|p| p.pin.clone()).collect(),
        });
    }
    changes.sort_by(|a, b| {
        let key = |c: &NetChange| (c.new.clone().or(c.old.clone()), c.old.clone());
        key(a).cmp(&key(b))
    });
    NetChanges {
        sheet_renames: sheet_renames(&changes),
        changes,
    }
}

fn pin_sets(circuit: &Circuit, side: impl Fn(&Pin) -> SidedPin) -> PinSets<'_> {
    circuit
        .nets()
        .iter()
        .map(|(name, net)| (name.as_str(), net.pins.iter().map(&side).collect()))
        .collect()
}

fn nets_by_pin<'a, 'b>(nets: &'b PinSets<'a>) -> BTreeMap<&'b SidedPin, Vec<&'a str>> {
    let mut map: BTreeMap<_, Vec<&str>> = BTreeMap::new();
    for (name, pins) in nets {
        for pin in pins {
            map.entry(pin).or_default().push(name);
        }
    }
    map
}

/// Old name to new. The pair sharing the most pins goes first, then the pair
/// with the same name, then name order. Nets left over that have the same name
/// are paired last, even with no pin in common.
fn pair_nets<'a>(
    old: &PinSets<'a>,
    new: &PinSets<'a>,
    on_new: &BTreeMap<&SidedPin, Vec<&'a str>>,
) -> BTreeMap<&'a str, &'a str> {
    let mut shared: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for (o, pins) in old {
        for n in pins.iter().filter_map(|p| on_new.get(p)).flatten() {
            *shared.entry((o, n)).or_default() += 1;
        }
    }
    let mut candidates: Vec<_> = shared.into_iter().collect();
    candidates.sort_by_key(|&((o, n), count)| (Reverse(count), o != n, o, n));

    let same_name = old
        .keys()
        .filter(|o| new.contains_key(*o))
        .map(|o| (*o, *o));
    let mut used_new = BTreeSet::new();
    let mut pairs = BTreeMap::new();
    for (o, n) in candidates
        .into_iter()
        .map(|(pair, _)| pair)
        .chain(same_name)
    {
        if !pairs.contains_key(o) && !used_new.contains(n) {
            used_new.insert(n);
            pairs.insert(o, n);
        }
    }
    pairs
}

/// Nets on the other side, apart from this net's own pair, that hold two or more
/// of `moved`, or that hold one and nothing else.
fn other_ends(
    moved: &[&SidedPin],
    holders: &BTreeMap<&SidedPin, Vec<&str>>,
    own: Option<&str>,
    nets: &PinSets<'_>,
) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for net in moved.iter().filter_map(|p| holders.get(*p)).flatten() {
        *counts.entry(net).or_default() += 1;
    }
    counts
        .into_iter()
        .filter(|(net, count)| Some(*net) != own && (*count >= 2 || nets[net].len() == 1))
        .map(|(net, _)| net.to_string())
        .collect()
}

fn sheet_renames(changes: &[NetChange]) -> Vec<SheetRename> {
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for c in changes.iter().filter(|c| c.kind == NetKind::Renamed) {
        if let (Some(old), Some(new)) = (&c.old, &c.new) {
            if let Some(paths) = sheet_paths_changed(old, new) {
                *counts.entry(paths).or_default() += 1;
            }
        }
    }
    counts
        .into_iter()
        .filter(|(_, nets)| *nets >= SHEET_RENAME_MIN)
        .map(|((old, new), nets)| SheetRename { old, new, nets })
        .collect()
}

/// The leading paths, if they are all that differs: `/a/X` and `/b/X` give
/// `/a/` and `/b/`.
pub(crate) fn sheet_paths_changed(old: &str, new: &str) -> Option<(String, String)> {
    if !old.starts_with('/') || !new.starts_with('/') || old == new {
        return None;
    }
    let mut o: Vec<&str> = old.split('/').collect();
    let mut n: Vec<&str> = new.split('/').collect();
    let full = o.len();
    while o.len() > 1 && n.len() > 1 && o.last() == n.last() {
        o.pop();
        n.pop();
    }
    (o.len() < full).then(|| (o.join("/") + "/", n.join("/") + "/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::match_parts;
    use crate::testing::{circuit, part, pins};
    use crate::Part;

    fn compare(old: &Circuit, new: &Circuit) -> NetChanges {
        net_changes(old, new, &match_parts(old, new))
    }

    fn change(kind: NetKind, old: &str, new: &str, lost: &str, gained: &str) -> NetChange {
        let name = |n: &str| (!n.is_empty()).then(|| n.to_string());
        NetChange {
            kind,
            old: name(old),
            new: name(new),
            lost: pins(lost),
            gained: pins(gained),
            from_removed_parts: vec![],
            joined_from: vec![],
            split_into: vec![],
        }
    }

    /// Parts that are the same in both revisions.
    fn board() -> Vec<Part> {
        vec![
            part("C1", "c1", "100n", 2),
            part("R1", "r1", "10k", 2),
            part("R2", "r2", "10k", 2),
            part("U4", "u4", "IMU", 8),
        ]
    }

    #[test]
    fn moved_pin_is_lost_and_gained() {
        let old = circuit(board(), &[("3V3", "U4.8 C1.1 R1.1"), ("GND", "C1.2 U4.1")]);
        let new = circuit(board(), &[("3V3", "C1.1 R1.1"), ("GND", "C1.2 U4.1 U4.8")]);
        let got = compare(&old, &new);
        assert_eq!(
            got.changes,
            [
                change(NetKind::Connections, "3V3", "3V3", "U4.8", ""),
                change(NetKind::Connections, "GND", "GND", "", "U4.8"),
            ]
        );
        assert!(got.sheet_renames.is_empty());
    }

    #[test]
    fn rename_with_same_pins() {
        let old = circuit(board(), &[("SPI1_CK", "U4.2 R1.1")]);
        let new = circuit(board(), &[("SPI1_SCK", "U4.2 R1.1")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(NetKind::Renamed, "SPI1_CK", "SPI1_SCK", "", "")]
        );
    }

    #[test]
    fn rename_does_not_hide_a_moved_pin() {
        let old = circuit(board(), &[("SPI1_CK", "U4.2 R1.1 R2.1")]);
        let new = circuit(board(), &[("SPI1_SCK", "U4.2 R1.1 U4.3")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(
                NetKind::Connections,
                "SPI1_CK",
                "SPI1_SCK",
                "R2.1",
                "U4.3"
            )]
        );
    }

    #[test]
    fn merge_names_the_other_net() {
        let old = circuit(board(), &[("A", "U4.1 U4.2 U4.3"), ("B", "R1.1 R2.1")]);
        let new = circuit(board(), &[("A", "U4.1 U4.2 U4.3 R1.1 R2.1")]);
        let mut a = change(NetKind::Connections, "A", "A", "", "R1.1 R2.1");
        a.joined_from = vec!["B".into()];
        let mut b = change(NetKind::Removed, "B", "", "R1.1 R2.1", "");
        b.split_into = vec!["A".into()];
        assert_eq!(compare(&old, &new).changes, [a, b]);
    }

    #[test]
    fn a_net_of_one_pin_can_be_joined() {
        let old = circuit(board(), &[("A", "U4.1 U4.2"), ("B", "R1.1")]);
        let new = circuit(board(), &[("A", "U4.1 U4.2 R1.1")]);
        assert_eq!(compare(&old, &new).changes[0].joined_from, ["B"]);
    }

    #[test]
    fn split_names_both() {
        let old = circuit(board(), &[("A", "U4.1 U4.2 U4.3 R1.1 R2.1")]);
        let new = circuit(board(), &[("A", "U4.1 U4.2 U4.3"), ("A2", "R1.1 R2.1")]);
        let mut a = change(NetKind::Connections, "A", "A", "R1.1 R2.1", "");
        a.split_into = vec!["A2".into()];
        let mut a2 = change(NetKind::Added, "", "A2", "", "R1.1 R2.1");
        a2.joined_from = vec!["A".into()];
        assert_eq!(compare(&old, &new).changes, [a, a2]);
    }

    #[test]
    fn new_link_part_shows_its_nets() {
        let nets = [("A", "U4.1 R1.1"), ("B", "U4.2 R2.1")];
        let old = circuit(board(), &nets);
        let mut parts = board();
        parts.push(part("R9", "r9", "0R", 2));
        let new = circuit(parts, &[("A", "U4.1 R1.1 R9.1"), ("B", "U4.2 R2.1 R9.2")]);
        assert_eq!(
            compare(&old, &new).changes,
            [
                change(NetKind::Connections, "A", "A", "", "R9.1"),
                change(NetKind::Connections, "B", "B", "", "R9.2"),
            ]
        );
    }

    #[test]
    fn replaced_part_under_new_number() {
        // U9 takes the place of U4, but its pin 2 is on B instead of A.
        let old = circuit(board(), &[("A", "U4.2 R1.1 C1.1"), ("B", "U4.3 R2.1 C1.2")]);
        let mut parts = board();
        parts.retain(|p| p.designator != "U4");
        parts.push(part("U9", "u9", "IMU", 8));
        let new = circuit(parts, &[("A", "R1.1 C1.1"), ("B", "U9.2 U9.3 R2.1 C1.2")]);
        let mut a = change(NetKind::Connections, "A", "A", "U4.2", "");
        a.from_removed_parts = pins("U4.2");
        let mut b = change(NetKind::Connections, "B", "B", "U4.3", "U9.2 U9.3");
        b.from_removed_parts = pins("U4.3");
        assert_eq!(compare(&old, &new).changes, [a, b]);
    }

    #[test]
    fn reused_designator_does_not_collide() {
        // R2 is deleted and R1 is renumbered to R2. Both had pin 1 on A.
        let old = circuit(board(), &[("A", "R1.1 R2.1 U4.1"), ("B", "U4.2 C1.1")]);
        let parts = || {
            let mut p = board();
            p.retain(|p| p.designator != "R2" && p.designator != "R1");
            p.push(part("R2", "r1", "10k", 2));
            p
        };

        let stays = circuit(parts(), &[("A", "R2.1 U4.1"), ("B", "U4.2 C1.1")]);
        let mut a = change(NetKind::Connections, "A", "A", "R2.1", "");
        a.from_removed_parts = pins("R2.1");
        assert_eq!(compare(&old, &stays).changes, [a.clone()]);

        let moves = circuit(parts(), &[("A", "U4.1"), ("B", "R2.1 U4.2 C1.1")]);
        a.lost = pins("R2.1 R2.1");
        let b = change(NetKind::Connections, "B", "B", "", "R2.1");
        assert_eq!(compare(&old, &moves).changes, [a, b]);
    }

    #[test]
    fn renumbering_alone_changes_no_net() {
        let old = circuit(board(), &[("A", "R1.1 U4.1"), ("B", "R2.1 U4.2")]);
        let mut parts = board();
        for p in &mut parts {
            p.designator = match p.designator.as_str() {
                "R1" => "R2".into(),
                "R2" => "R1".into(),
                other => other.into(),
            };
        }
        let new = circuit(parts, &[("A", "R2.1 U4.1"), ("B", "R1.1 U4.2")]);
        assert!(compare(&old, &new).changes.is_empty());
    }

    #[test]
    fn auto_name_change_is_auto_renamed() {
        let old = circuit(board(), &[("Net-(R1-Pad1)", "R1.1 U4.1")]);
        let new = circuit(board(), &[("Net-(U4-IN)", "R1.1 U4.1")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(
                NetKind::AutoRenamed,
                "Net-(R1-Pad1)",
                "Net-(U4-IN)",
                "",
                ""
            )]
        );
        // A name a person typed is a rename, in either direction.
        let named = circuit(board(), &[("CLK", "R1.1 U4.1")]);
        assert_eq!(compare(&old, &named).changes[0].kind, NetKind::Renamed);
        assert_eq!(compare(&named, &old).changes[0].kind, NetKind::Renamed);
    }

    #[test]
    fn pin_on_two_nets_is_compared_on_both() {
        let old = circuit(board(), &[("A", "U4.1 R1.1"), ("B", "U4.1 R2.1")]);
        let new = circuit(board(), &[("A", "U4.1 R1.1"), ("B", "R2.1")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(NetKind::Connections, "B", "B", "U4.1", "")]
        );
    }

    #[test]
    fn a_net_that_lost_every_pin_keeps_its_name() {
        // Nothing is shared, but it is clearer as one net than as two.
        let old = circuit(board(), &[("A", "R1.1 R1.2")]);
        let new = circuit(board(), &[("A", "R2.1 R2.2")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(
                NetKind::Connections,
                "A",
                "A",
                "R1.1 R1.2",
                "R2.1 R2.2"
            )]
        );
    }

    #[test]
    fn a_pin_that_becomes_connected_is_gained() {
        let old = circuit(board(), &[("A", "R1.1 U4.1")]);
        let new = circuit(board(), &[("A", "R1.1 U4.1 U4.2")]);
        assert_eq!(
            compare(&old, &new).changes,
            [change(NetKind::Connections, "A", "A", "", "U4.2")]
        );
    }

    #[test]
    fn a_net_without_pins_is_still_listed() {
        let old = circuit(board(), &[("A", "R1.1 U4.1"), ("OLD", "")]);
        let new = circuit(board(), &[("A", "R1.1 U4.1"), ("SPARE", "")]);
        assert_eq!(
            compare(&old, &new).changes,
            [
                change(NetKind::Removed, "OLD", "", "", ""),
                change(NetKind::Added, "", "SPARE", "", ""),
            ]
        );
    }

    #[test]
    fn sheet_rename_is_one_line() {
        let old = circuit(
            board(),
            &[
                ("/a/X", "R1.1 U4.1"),
                ("/a/Y", "R1.2 U4.2"),
                ("/a/sub/Z", "R2.1 U4.3"),
                ("/a/W", "R2.2 U4.4 C1.1"),
                ("CLK", "U4.5 C1.2"),
            ],
        );
        let new = circuit(
            board(),
            &[
                ("/b/X", "R1.1 U4.1"),
                ("/b/Y", "R1.2 U4.2"),
                ("/b/sub/Z", "R2.1 U4.3"),
                ("/b/W", "R2.2 U4.4"),
                ("SCK", "U4.5 C1.2"),
            ],
        );
        let got = compare(&old, &new);
        assert_eq!(
            got.sheet_renames,
            [SheetRename {
                old: "/a/".into(),
                new: "/b/".into(),
                nets: 3
            }]
        );
        // The net that also lost a pin is not folded into the sheet rename, and
        // the folded ones are still in the full list.
        let kinds = |k| got.changes.iter().filter(|c| c.kind == k).count();
        assert_eq!(kinds(NetKind::Connections), 1);
        assert_eq!(kinds(NetKind::Renamed), 4);
    }

    #[test]
    fn two_renames_are_not_a_sheet_rename() {
        let old = circuit(board(), &[("/a/X", "R1.1 U4.1"), ("/a/Y", "R1.2 U4.2")]);
        let new = circuit(board(), &[("/b/X", "R1.1 U4.1"), ("/b/Y", "R1.2 U4.2")]);
        assert!(compare(&old, &new).sheet_renames.is_empty());
    }

    #[test]
    fn sheet_paths() {
        for (old, new, want) in [
            ("/a/X", "/b/X", Some(("/a/", "/b/"))),
            ("/a/sub/X", "/b/sub/X", Some(("/a/", "/b/"))),
            ("/top/a/X", "/top/b/X", Some(("/top/a/", "/top/b/"))),
            ("/X", "/b/X", Some(("/", "/b/"))),
            ("/a/a/X", "/a/X", Some(("/a/", "/"))),
            ("/a/X", "/b/Y", None),
            ("X", "/b/X", None),
            ("a/X", "b/X", None),
        ] {
            let want = want.map(|(a, b)| (a.to_string(), b.to_string()));
            assert_eq!(sheet_paths_changed(old, new), want, "{old} {new}");
        }
    }

    #[test]
    fn order_does_not_matter() {
        // Every pairing here is a tie, so only the fixed order decides it.
        let nets_old = [("A", "R1.1 R2.1"), ("B", "R1.2 R2.2"), ("C", "U4.1")];
        let nets_new = [("D", "R1.1 R1.2"), ("E", "R2.1 R2.2"), ("F", "U4.1")];
        let reversed = |nets: &[(&'static str, &'static str)]| {
            let mut parts = board();
            parts.reverse();
            let nets: Vec<_> = nets.iter().rev().copied().collect();
            circuit(parts, &nets)
        };
        let first = compare(&circuit(board(), &nets_old), &circuit(board(), &nets_new));
        let second = compare(&reversed(&nets_old), &reversed(&nets_new));
        assert_eq!(first, second);
        assert_eq!(first.changes[0].old.as_deref(), Some("A"));
        assert_eq!(first.changes[0].new.as_deref(), Some("D"));
    }
}
