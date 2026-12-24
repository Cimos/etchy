//! Whether a schematic and its board join the same pins.
//!
//! Names are not compared, only which pins are together. It says nothing about which of
//! the two is right.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{Circuit, Pin, FIELD_ON_BOARD};

/// How a schematic and one board agree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BoardCheck {
    /// One net on the schematic, and several on the board.
    pub split: Vec<Mismatch>,
    /// One net on the board, and several on the schematic.
    pub joined: Vec<Mismatch>,
    /// Parts that are not on the board, without those that are not meant to be.
    pub parts_missing: Vec<String>,
    /// Parts that are only on the board.
    pub parts_extra: Vec<String>,
    /// Pins of parts on the board that have no pad there.
    pub pins_without_pad: Vec<Pin>,
    /// Pads of parts on the schematic that have no pin there.
    pub pads_without_pin: Vec<Pin>,
    /// The pins that are on both and were compared.
    pub pins_checked: usize,
    /// Those of them that are joined otherwise.
    pub pins_apart: usize,
    /// The pins of the schematic that could not be compared.
    pub pins_not_checked: usize,
}

/// One net that is several on the other side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Mismatch {
    /// Empty text stands for no net.
    pub schematic_nets: Vec<String>,
    pub board_nets: Vec<String>,
    /// The pins that are together on both sides, the smallest group first.
    pub groups: Vec<Vec<Pin>>,
}

impl BoardCheck {
    pub fn agrees(&self) -> bool {
        self.split.is_empty() && self.joined.is_empty()
    }
}

type Nets<'a> = BTreeSet<&'a str>;

/// Compares the pins that both have. In `board` a pin has the nets of all pads with its
/// number, or none. Parts in `board_only` are not missing on the schematic.
pub fn check_board(
    schematic: &Circuit,
    board: &BTreeMap<Pin, BTreeSet<String>>,
    board_only: &BTreeSet<String>,
) -> BoardCheck {
    let mut on_schematic: BTreeMap<&Pin, Nets<'_>> = BTreeMap::new();
    for net in schematic.nets().values() {
        for pin in &net.pins {
            on_schematic.entry(pin).or_default().insert(&net.name);
        }
    }
    let on_board = |pin: &Pin| -> Option<Nets<'_>> {
        Some(board.get(pin)?.iter().map(String::as_str).collect())
    };
    let board_parts: BTreeSet<&str> = board.keys().map(|pin| pin.part.as_str()).collect();

    let mut check = BoardCheck::default();
    let mut both: BTreeMap<Pin, (Nets<'_>, Nets<'_>)> = BTreeMap::new();
    for part in schematic.parts().values() {
        let is_there = board_parts.contains(part.designator.as_str());
        let is_left_out = part.fields.get(FIELD_ON_BOARD).is_some_and(|on| on == "no");
        // Not meant to be on a board, and it isn't.
        if !is_there && (is_left_out || part.pins.is_empty()) {
            continue;
        }
        if !is_there {
            check.parts_missing.push(part.designator.clone());
            check.pins_not_checked += part.pins.len();
            continue;
        }
        for number in part.pins.keys() {
            let pin = Pin::new(&part.designator, number);
            let Some(nets) = on_board(&pin) else {
                check.pins_not_checked += 1;
                check.pins_without_pad.push(pin);
                continue;
            };
            let own = on_schematic.get(&pin).cloned().unwrap_or_default();
            both.insert(pin, (own, nets));
        }
    }
    for pin in board.keys() {
        match schematic.parts().get(&pin.part) {
            Some(part) if part.pins.contains_key(&pin.number) => {}
            Some(_) => check.pads_without_pin.push(pin.clone()),
            None if board_only.contains(&pin.part) => {}
            None if check.parts_extra.last() == Some(&pin.part) => {}
            None => check.parts_extra.push(pin.part.clone()),
        }
    }

    let mut apart: BTreeSet<&Pin> = BTreeSet::new();
    let by_schematic = both.iter().map(|(pin, (own, other))| (pin, own, other));
    for (net, groups) in nets_with_groups(by_schematic) {
        let board_nets = names(&groups);
        check.split.push(Mismatch {
            schematic_nets: vec![net.into()],
            board_nets,
            groups: pins_of(&groups, &mut apart),
        });
    }
    let by_board = both.iter().map(|(pin, (own, other))| (pin, other, own));
    for (net, groups) in nets_with_groups(by_board) {
        let schematic_nets = names(&groups);
        check.joined.push(Mismatch {
            schematic_nets,
            board_nets: vec![net.into()],
            groups: pins_of(&groups, &mut apart),
        });
    }
    check.pins_apart = apart.len();
    check.pins_checked = both.len();
    check
}

/// Pins that are together, with the nets that they are on.
type Group<'a> = (Nets<'a>, Vec<&'a Pin>);

/// Each net of one side whose pins are not all together on the other side, with the groups
/// that they are in there. A pin on no net is by itself, and one on several nets holds
/// those together.
fn nets_with_groups<'a>(
    pins: impl Iterator<Item = (&'a Pin, &'a Nets<'a>, &'a Nets<'a>)>,
) -> BTreeMap<&'a str, Vec<Group<'a>>> {
    let mut nets: BTreeMap<&str, Vec<(&Pin, &Nets<'a>)>> = BTreeMap::new();
    for (pin, own, other) in pins {
        for net in own {
            nets.entry(net).or_default().push((pin, other));
        }
    }
    let mut out = BTreeMap::new();
    for (net, pins) in nets {
        let mut groups: Vec<Group<'_>> = Vec::new();
        // The group that each net of the other side is in.
        let mut group_of: BTreeMap<&str, usize> = BTreeMap::new();
        for (pin, others) in pins {
            let known: BTreeSet<usize> = others
                .iter()
                .filter_map(|n| group_of.get(n))
                .copied()
                .collect();
            let mut known = known.into_iter();
            let at = known.next().unwrap_or(groups.len());
            if at == groups.len() {
                groups.push(Group::default());
            }
            groups[at].0.extend(others);
            groups[at].1.push(pin);
            for joined in known {
                let (nets, pins) = std::mem::take(&mut groups[joined]);
                groups[at].0.extend(nets);
                groups[at].1.extend(pins);
            }
            for net in &groups[at].0 {
                group_of.insert(net, at);
            }
        }
        groups.retain(|(_, pins)| !pins.is_empty());
        if groups.len() > 1 {
            for (_, pins) in &mut groups {
                pins.sort();
            }
            groups.sort_by(|a, b| (a.1.len(), &a.1).cmp(&(b.1.len(), &b.1)));
            out.insert(net, groups);
        }
    }
    out
}

fn names(groups: &[Group<'_>]) -> Vec<String> {
    let nets = groups.iter().flat_map(|(nets, _)| match nets.is_empty() {
        true => vec![""],
        false => nets.iter().copied().collect(),
    });
    let nets: BTreeSet<&str> = nets.collect();
    nets.into_iter().map(String::from).collect()
}

/// The pins of the groups. All but those of the one largest group are counted as apart.
fn pins_of<'a>(groups: &[Group<'a>], apart: &mut BTreeSet<&'a Pin>) -> Vec<Vec<Pin>> {
    let largest = groups.last().map_or(0, |(_, pins)| pins.len());
    let is_one = groups.iter().filter(|(_, p)| p.len() == largest).count() == 1;
    for (_, pins) in groups {
        if pins.len() < largest || !is_one {
            apart.extend(pins);
        }
    }
    let own = |(_, pins): &Group<'a>| pins.iter().map(|pin| (*pin).clone()).collect();
    groups.iter().map(own).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part, pins};
    use proptest::prelude::*;

    /// Written like the nets of a circuit. A name that starts with `-` is no net.
    fn board(nets: &[(&str, &str)]) -> BTreeMap<Pin, BTreeSet<String>> {
        let mut out: BTreeMap<Pin, BTreeSet<String>> = BTreeMap::new();
        for (name, own) in nets {
            for pin in pins(own) {
                let nets = out.entry(pin).or_default();
                nets.extend(Some(name.to_string()).filter(|n| !n.starts_with('-')));
            }
        }
        out
    }

    fn small() -> Circuit {
        let parts = vec![
            part("R1", "a", "1k", 2),
            part("R2", "b", "1k", 2),
            part("U1", "c", "IC", 4),
        ];
        let nets = [
            ("GND", "R1.2 R2.2 U1.1"),
            ("A", "R1.1 U1.2"),
            ("B", "R2.1 U1.3"),
        ];
        circuit(parts, &nets)
    }

    const SAME: [(&str, &str); 4] = [
        ("GND", "R1.2 R2.2 U1.1"),
        ("A", "R1.1 U1.2"),
        ("B", "R2.1 U1.3"),
        ("-", "U1.4"),
    ];

    fn check(nets: &[(&str, &str)]) -> BoardCheck {
        check_board(&small(), &board(nets), &BTreeSet::new())
    }

    fn groups(mismatch: &Mismatch) -> Vec<String> {
        let text = |g: &Vec<Pin>| g.iter().map(Pin::to_string).collect::<Vec<_>>().join(" ");
        mismatch.groups.iter().map(text).collect()
    }

    #[test]
    fn the_same_pins_agree_whatever_the_nets_are_called() {
        let got = check(&SAME);
        assert!(got.agrees());
        assert_eq!(
            (got.pins_checked, got.pins_apart, got.pins_not_checked),
            (8, 0, 0)
        );
        let renamed: Vec<_> = SAME
            .iter()
            .map(|(n, p)| (if *n == "GND" { "0V" } else { n }, *p))
            .collect();
        assert!(check(&renamed).agrees());
        let mut turned = SAME;
        turned.reverse();
        assert_eq!(check(&turned), got);
    }

    #[test]
    fn a_net_that_is_two_on_the_other_side_is_told() {
        let mut nets = SAME.to_vec();
        nets[0] = ("GND", "R2.2 U1.1");
        nets.push(("GNDA", "R1.2"));
        let got = check(&nets);
        assert!(got.joined.is_empty());
        assert_eq!(got.split[0].schematic_nets, ["GND"]);
        assert_eq!(got.split[0].board_nets, ["GND", "GNDA"]);
        assert_eq!(groups(&got.split[0]), ["R1.2", "R2.2 U1.1"]);
        assert_eq!((got.pins_checked, got.pins_apart), (8, 1));

        let got = check(&[
            ("GND", "R1.2 R2.2 U1.1"),
            ("A", "R1.1 U1.2 R2.1 U1.3"),
            ("-", "U1.4"),
        ]);
        assert!(got.split.is_empty());
        assert_eq!(got.joined[0].schematic_nets, ["A", "B"]);
        assert_eq!(groups(&got.joined[0]), ["R1.1 U1.2", "R2.1 U1.3"]);
        // Neither half is the odd one.
        assert_eq!(got.pins_apart, 4);
    }

    #[test]
    fn a_pin_on_no_net_is_by_itself() {
        // Joined on the schematic, and not connected on the board.
        let got = check(&[SAME[0], ("A", "R1.1"), ("-", "U1.2 U1.4"), SAME[2]]);
        assert_eq!(got.split[0].board_nets, ["", "A"]);
        // On the board on a net, and not connected on the schematic.
        let got = check(&[SAME[0], ("A", "R1.1 U1.2 U1.4"), SAME[2]]);
        assert_eq!(got.joined[0].schematic_nets, ["", "A"]);
        assert_eq!(groups(&got.joined[0]), ["U1.4", "R1.1 U1.2"]);
        // Two of those are not together.
        let parts = || vec![part("U1", "a", "", 2)];
        let got = check_board(
            &circuit(parts(), &[]),
            &board(&[("-", "U1.1 U1.2")]),
            &BTreeSet::new(),
        );
        assert!(got.agrees());
    }

    #[test]
    fn a_pin_whose_pads_are_on_several_nets_is_on_all_of_them() {
        let mut nets = SAME.to_vec();
        nets[0] = ("GND", "R1.2 U1.1");
        nets.push(("GND2", "R2.2 U1.1"));
        assert!(check(&nets).agrees());
        // In any order.
        nets[0] = ("GND", "R1.2 R2.2");
        nets[4] = ("GND2", "U1.1 R2.2");
        assert!(check(&nets).agrees());
        // Such a pin still joins what is apart on the schematic.
        nets[0] = SAME[0];
        nets[4] = ("A", "U1.1");
        assert_eq!(check(&nets).joined[0].schematic_nets, ["A", "GND"]);
    }

    #[test]
    fn what_is_only_on_one_side_is_counted_and_no_mismatch() {
        let mut nets = SAME.to_vec();
        nets[0] = ("GND", "R1.2 U1.1 U1.EP H1.1 X9.1 X9.2");
        nets[2] = ("B", "U1.3");
        nets.pop();
        let only = ["H1".to_string()].into();
        let got = check_board(&small(), &board(&nets), &only);
        assert!(got.agrees());
        assert_eq!(got.parts_missing, ["R2"]);
        assert_eq!(got.parts_extra, ["X9"]);
        assert_eq!(got.pads_without_pin, pins("U1.EP"));
        assert_eq!(got.pins_without_pad, pins("U1.4"));
        assert_eq!((got.pins_checked, got.pins_not_checked), (5, 3));

        // A part that is not meant to be on the board.
        let mut parts: Vec<_> = small().parts().values().cloned().collect();
        parts[1].fields.insert(FIELD_ON_BOARD.into(), "no".into());
        let nets_of = small().nets().values().cloned().collect();
        let schematic = Circuit::new(parts, nets_of).unwrap();
        let got = check_board(&schematic, &board(&nets), &only);
        assert_eq!((got.parts_missing.len(), got.pins_not_checked), (0, 1));
    }

    #[test]
    fn net_ties_and_jumpers_keep_their_nets_apart() {
        let parts = vec![part("NT1", "a", "", 2), part("R1", "b", "", 2)];
        let nets = [("AGND", "NT1.1 R1.1"), ("GND", "NT1.2 R1.2")];
        let got = check_board(&circuit(parts, &nets), &board(&nets), &BTreeSet::new());
        assert!(got.agrees() && got.pins_checked == 4);
    }

    proptest! {
        /// Any one pin that is moved on either side is reported, and named.
        #[test]
        fn one_moved_pin_is_always_named(
            nets in proptest::collection::vec(0..5_usize, 6..30),
            pin in 0..30_usize,
            to in 0..6_usize,
            on_the_board: bool,
        ) {
            let pin = pin % nets.len();
            let from = nets[pin];
            let count = |net: usize| nets.iter().enumerate().filter(|(n, own)| **own == net && *n != pin).count();
            // From nothing to nothing is no change.
            prop_assume!(to != from && count(from) + count(to) > 0);
            let mut moved = nets.clone();
            moved[pin] = to;
            let parts = || vec![part("U1", "a", "", nets.len())];
            let text = |nets: &[usize]| -> Vec<(String, String)> {
                let own = |net: usize| nets.iter().enumerate().filter(move |(_, n)| **n == net);
                (0..6)
                    .map(|net| (format!("N{net}"), own(net).map(|(p, _)| format!("U1.{} ", p + 1)).collect()))
                    .filter(|(_, pins): &(String, String)| !pins.is_empty())
                    .collect()
            };
            let (one, other) = if on_the_board { (&nets, &moved) } else { (&moved, &nets) };
            let (one, other) = (text(one), text(other));
            let one: Vec<(&str, &str)> = one.iter().map(|(n, p)| (n.as_str(), p.as_str())).collect();
            let other: Vec<(&str, &str)> = other.iter().map(|(n, p)| (n.as_str(), p.as_str())).collect();
            let got = check_board(&circuit(parts(), &one), &board(&other), &BTreeSet::new());
            let moved = Pin::new("U1", (pin + 1).to_string());
            let all = got.split.iter().chain(&got.joined);
            let is_named = |m: &Mismatch| m.groups.iter().any(|g| *g == [moved.clone()]);
            prop_assert!(all.into_iter().any(is_named), "{got:?}");
            prop_assert!(got.pins_apart > 0);
        }
    }
}
