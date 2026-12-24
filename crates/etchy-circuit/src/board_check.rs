//! Whether a schematic and its board join the same pins.
//!
//! Names are not compared, only which pins are together. It says nothing about which of
//! the two is right.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::Serialize;

use crate::{Circuit, Pin, FIELD_ON_BOARD};

/// A net of a board. Two nets can have one name and are still two.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoardNet {
    pub name: String,
    /// 0 for the first net of this name, 1 for the second and so on.
    pub copy: usize,
}

impl From<&str> for BoardNet {
    fn from(name: &str) -> Self {
        let name = name.into();
        Self { name, copy: 0 }
    }
}

/// The pins of a board with the nets of all pads that a pin has. `None` stands for a pad on
/// no net. A pin without any entry is on no net either.
pub type BoardPins = BTreeMap<Pin, BTreeSet<Option<BoardNet>>>;

/// How a schematic and one board agree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BoardCheck {
    /// One net on the schematic, and several on the board. At most the first 1,000.
    pub split: Vec<Mismatch>,
    /// How many there are.
    pub split_count: usize,
    /// One net on the board, and several on the schematic. At most the first 1,000.
    pub joined: Vec<Mismatch>,
    pub joined_count: usize,
    /// Parts that are not on the board, without those that are not meant to be.
    pub parts_missing: Vec<String>,
    /// Parts that the schematic marks as not on the board, and that aren't there.
    pub parts_left_out: Vec<String>,
    /// Parts that are only on the board.
    pub parts_extra: Vec<String>,
    /// Pins of parts on the board that have no pad there.
    pub pins_without_pad: Vec<Pin>,
    /// Pads of parts on the schematic that have no pin there.
    pub pads_without_pin: Vec<Pin>,
    /// Pins with a pad that are only joined with pins that the other side does not have.
    pub pins_without_partner: Vec<Pin>,
    /// Pins whose pads are not all on one net. They were compared, and don't count as agreeing.
    pub pins_on_several: Vec<Pin>,
    /// The pins that are on both and were compared.
    pub pins_checked: usize,
    /// Those of them that are joined otherwise, without those in `pins_on_several`.
    pub pins_apart: usize,
    /// The pins of the schematic that could not be compared.
    pub pins_not_checked: usize,
    /// Of all mismatches with all their pins, also those that are only counted.
    #[serde(skip)]
    pub(crate) all: u64,
}

/// What is kept of all mismatches of one kind, and of each. The rest is counted.
const MOST: usize = 1000;
const MOST_NETS: usize = 20;
const MOST_PINS: usize = 50;

/// One net that is several on the other side. Of large ones only the first nets and pins are
/// kept, with the full numbers beside them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Mismatch {
    /// Empty text stands for no net.
    pub schematic_nets: Vec<String>,
    pub schematic_net_count: usize,
    pub board_nets: Vec<String>,
    pub board_net_count: usize,
    /// The pins that are together on both sides, the smallest group first.
    pub groups: Vec<PinGroup>,
    pub group_count: usize,
    /// Of the whole of it. Two that look alike as far as they are kept can still differ.
    #[serde(skip)]
    pub(crate) all: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PinGroup {
    pub pins: Vec<Pin>,
    pub pin_count: usize,
}

impl Mismatch {
    /// Whether all of its pins are kept.
    pub(crate) fn is_whole(&self) -> bool {
        self.has_smaller_groups() && self.groups.iter().all(PinGroup::is_whole)
    }

    /// Whether all pins but those of the largest group are kept.
    pub(crate) fn has_smaller_groups(&self) -> bool {
        let smaller = self.groups.len().saturating_sub(1);
        self.groups.len() == self.group_count
            && self.groups[..smaller].iter().all(PinGroup::is_whole)
    }
}

impl PinGroup {
    pub(crate) fn is_whole(&self) -> bool {
        self.pins.len() == self.pin_count
    }
}

impl BoardCheck {
    pub fn agrees(&self) -> bool {
        self.split_count + self.joined_count == 0
    }

    pub(crate) fn pins_agreeing(&self) -> usize {
        self.pins_checked - self.pins_apart - self.pins_on_several.len()
    }

    /// How many mismatches are only counted.
    pub(crate) fn only_counted(&self) -> usize {
        self.split_count + self.joined_count - self.split.len() - self.joined.len()
    }
}

/// A net by its name and copy.
type Net<'a> = (&'a str, usize);
type Nets<'a> = BTreeSet<Net<'a>>;

/// Compares the pins that both have. Parts in `board_only` are not missing on the schematic.
///
/// A pin with pads on several nets does not hold these together: nothing on the board does.
///
/// `count` gets the number of steps before they are done, and an error from it ends the
/// check. A file can have pins on very many nets on both sides.
pub fn check_board<E>(
    schematic: &Circuit,
    board: &BoardPins,
    board_only: &BTreeSet<String>,
    count: impl Fn(usize) -> Result<(), E>,
) -> Result<BoardCheck, E> {
    let on_nets = schematic.nets().values().map(|net| net.pins.len());
    let on_board_nets = board.values().map(|nets| nets.len() + 1);
    count(on_nets.chain(on_board_nets).sum())?;
    let mut on_schematic: BTreeMap<&Pin, Nets<'_>> = BTreeMap::new();
    for net in schematic.nets().values() {
        for pin in &net.pins {
            on_schematic.entry(pin).or_default().insert((&net.name, 0));
        }
    }
    let board_parts: BTreeSet<&str> = board.keys().map(|pin| pin.part.as_str()).collect();

    let mut check = BoardCheck::default();
    let mut both: BTreeMap<Pin, (Nets<'_>, Nets<'_>)> = BTreeMap::new();
    for part in schematic.parts().values() {
        if !board_parts.contains(part.designator.as_str()) {
            if part.pins.is_empty() {
                continue;
            }
            let is_left_out = part.fields.get(FIELD_ON_BOARD).is_some_and(|on| on == "no");
            let parts = match is_left_out {
                true => &mut check.parts_left_out,
                false => &mut check.parts_missing,
            };
            parts.push(part.designator.clone());
            check.pins_not_checked += part.pins.len();
            continue;
        }
        for number in part.pins.keys() {
            let pin = Pin::new(&part.designator, number);
            let Some(pads) = board.get(&pin) else {
                check.pins_not_checked += 1;
                check.pins_without_pad.push(pin);
                continue;
            };
            if pads.len() > 1 {
                check.pins_on_several.push(pin.clone());
            }
            let own = on_schematic.get(&pin).cloned().unwrap_or_default();
            both.insert(pin, (own, nets_on_board(pads)));
        }
    }
    check.pins_without_partner = {
        let own = on_schematic.values().flatten();
        let other = board.values().flat_map(nets_on_board);
        let all = (sizes(own.copied()), sizes(other));
        let own = both.values().flat_map(|(own, _)| own);
        let other = both.values().flat_map(|(_, other)| other);
        let compared = (sizes(own.copied()), sizes(other.copied()));
        let has_partner = |pin: &Pin, (own, other): &(BTreeMap<_, _>, BTreeMap<_, _>)| {
            let is_shared = |sizes: &BTreeMap<Net<'_>, usize>, nets: &Nets<'_>| {
                nets.iter().any(|net| sizes[net] > 1)
            };
            is_shared(own, &both[pin].0) || is_shared(other, &both[pin].1)
        };
        let several: BTreeSet<&Pin> = check.pins_on_several.iter().collect();
        let pins = both.keys().filter(|pin| !several.contains(pin));
        let pins = pins.filter(|pin| has_partner(pin, &all) && !has_partner(pin, &compared));
        pins.cloned().collect()
    };
    for pin in &check.pins_without_partner {
        both.remove(pin);
    }
    check.pins_not_checked += check.pins_without_partner.len();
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
    let mut all = DefaultHasher::new();
    let by_schematic = both.iter().map(|(pin, (own, other))| (pin, own, other));
    for (net, groups) in nets_with_groups(by_schematic, &count)? {
        count_apart(&groups, &mut apart);
        let hash = hash_of(&groups);
        (true, hash).hash(&mut all);
        check.split_count += 1;
        if check.split.len() < MOST {
            let own = (vec![net.0.to_string()], 1);
            check.split.push(kept(own, names(&groups), &groups, hash));
        }
    }
    let by_board = both.iter().map(|(pin, (own, other))| (pin, other, own));
    for (net, groups) in nets_with_groups(by_board, &count)? {
        count_apart(&groups, &mut apart);
        let hash = hash_of(&groups);
        (false, hash).hash(&mut all);
        check.joined_count += 1;
        if check.joined.len() < MOST {
            let own = (vec![net.0.to_string()], 1);
            check.joined.push(kept(names(&groups), own, &groups, hash));
        }
    }
    check.all = all.finish();
    for pin in &check.pins_on_several {
        apart.remove(pin);
    }
    check.pins_apart = apart.len();
    check.pins_checked = both.len();
    Ok(check)
}

fn nets_on_board(pads: &BTreeSet<Option<BoardNet>>) -> Nets<'_> {
    let nets = pads.iter().flatten();
    nets.map(|net| (net.name.as_str(), net.copy)).collect()
}

/// How many pins are on each net.
fn sizes<'a>(nets: impl Iterator<Item = Net<'a>>) -> BTreeMap<Net<'a>, usize> {
    let mut out = BTreeMap::new();
    for net in nets {
        *out.entry(net).or_default() += 1;
    }
    out
}

/// The pins on one net, or one pin on none.
type Group<'a> = (Option<Net<'a>>, Vec<&'a Pin>);

/// Each net of one side whose pins are not all on one net of the other side, with the groups
/// that they are in there.
#[allow(clippy::type_complexity)]
fn nets_with_groups<'a, E>(
    pins: impl Iterator<Item = (&'a Pin, &'a Nets<'a>, &'a Nets<'a>)>,
    count: &impl Fn(usize) -> Result<(), E>,
) -> Result<BTreeMap<Net<'a>, Vec<Group<'a>>>, E> {
    let mut nets: BTreeMap<Net<'_>, Vec<(&Pin, &Nets<'a>)>> = BTreeMap::new();
    for (pin, own, other) in pins {
        // Each net of the one side is looked at with each of the other.
        count(own.len().saturating_mul(other.len() + 1))?;
        for net in own {
            nets.entry(*net).or_default().push((pin, other));
        }
    }
    let mut out = BTreeMap::new();
    for (net, pins) in nets {
        let groups = groups_of(&pins);
        if groups.len() > 1 {
            out.insert(net, groups);
        }
    }
    Ok(out)
}

/// The pins by the nets of the other side, the smallest group first. A pin on several of
/// them is in several groups, and a group that has only pins of larger ones is left out. So
/// there is one group only if one net has all pins.
fn groups_of<'a>(pins: &[(&'a Pin, &'a Nets<'a>)]) -> Vec<Group<'a>> {
    let mut by_net: BTreeMap<Net<'a>, Vec<&'a Pin>> = BTreeMap::new();
    let mut all: Vec<Group<'a>> = Vec::new();
    for (pin, nets) in pins {
        if nets.is_empty() {
            all.push((None, vec![pin]));
        }
        for net in *nets {
            by_net.entry(*net).or_default().push(pin);
        }
    }
    all.extend(by_net.into_iter().map(|(net, pins)| (Some(net), pins)));
    for (_, pins) in &mut all {
        pins.sort();
    }
    all.sort_by(|a, b| (a.1.len(), &a.1).cmp(&(b.1.len(), &b.1)));
    let mut seen: BTreeSet<&Pin> = BTreeSet::new();
    let mut groups: Vec<Group<'a>> = Vec::new();
    for group in all.into_iter().rev() {
        let before = seen.len();
        seen.extend(&group.1);
        if seen.len() > before {
            groups.push(group);
        }
    }
    groups.reverse();
    groups
}

/// The first names of the nets of all groups, and how many there are.
fn names(groups: &[Group<'_>]) -> (Vec<String>, usize) {
    let nets: BTreeSet<Net<'_>> = groups
        .iter()
        .map(|(net, _)| net.unwrap_or_default())
        .collect();
    let first = nets.iter().take(MOST_NETS).map(|net| net.0.to_string());
    (first.collect(), nets.len())
}

fn hash_of(groups: &[Group<'_>]) -> u64 {
    let pins: BTreeSet<&Vec<&Pin>> = groups.iter().map(|(_, pins)| pins).collect();
    let mut hash = DefaultHasher::new();
    pins.hash(&mut hash);
    hash.finish()
}

fn kept(
    (schematic_nets, schematic_net_count): (Vec<String>, usize),
    (board_nets, board_net_count): (Vec<String>, usize),
    groups: &[Group<'_>],
    all: u64,
) -> Mismatch {
    let mut left = MOST_PINS;
    let mut first = Vec::new();
    for (_, pins) in groups {
        if left == 0 {
            break;
        }
        let own: Vec<Pin> = pins.iter().take(left).map(|pin| (*pin).clone()).collect();
        left -= own.len();
        first.push(PinGroup {
            pins: own,
            pin_count: pins.len(),
        });
    }
    Mismatch {
        schematic_nets,
        schematic_net_count,
        board_nets,
        board_net_count,
        groups: first,
        group_count: groups.len(),
        all,
    }
}

/// All pins but those of the one largest group are counted as apart.
fn count_apart<'a>(groups: &[Group<'a>], apart: &mut BTreeSet<&'a Pin>) {
    let largest = groups.last().map_or(0, |(_, pins)| pins.len());
    let is_one = groups.iter().filter(|(_, p)| p.len() == largest).count() == 1;
    let most: BTreeSet<&Pin> = match groups.last() {
        Some((_, pins)) if is_one => pins.iter().copied().collect(),
        _ => BTreeSet::new(),
    };
    let pins = groups.iter().flat_map(|(_, pins)| pins.iter().copied());
    apart.extend(pins.filter(|pin| !most.contains(pin)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part, pins};
    use proptest::prelude::*;

    /// Written like the nets of a circuit. A name that starts with `-` is no net.
    fn board(nets: &[(&str, &str)]) -> BoardPins {
        let mut out: BoardPins = BTreeMap::new();
        for (name, own) in nets {
            for pin in pins(own) {
                let nets = out.entry(pin).or_default();
                nets.insert(Some(BoardNet::from(*name)).filter(|_| !name.starts_with('-')));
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

    /// Without a limit.
    fn check_board(
        schematic: &Circuit,
        board: &BoardPins,
        board_only: &BTreeSet<String>,
    ) -> BoardCheck {
        let checked = super::check_board(schematic, board, board_only, |_| Ok::<_, ()>(()));
        checked.unwrap()
    }

    fn check(nets: &[(&str, &str)]) -> BoardCheck {
        check_board(&small(), &board(nets), &BTreeSet::new())
    }

    fn groups(mismatch: &Mismatch) -> Vec<String> {
        let text = |g: &PinGroup| {
            g.pins
                .iter()
                .map(Pin::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        };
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

    /// Nothing on the board joins the pads of one pin, so it can't make a net whole.
    #[test]
    fn a_pin_whose_pads_are_on_several_nets_does_not_join_them() {
        let mut nets = SAME.to_vec();
        nets[0] = ("GND", "R1.2 U1.1");
        nets.push(("GND2", "R2.2 U1.1"));
        let got = check(&nets);
        assert_eq!(got.split_count, 1);
        assert_eq!(got.split[0].board_nets, ["GND", "GND2"]);
        assert_eq!(groups(&got.split[0]), ["R1.2 U1.1", "R2.2 U1.1"]);
        assert_eq!(got.pins_on_several, pins("U1.1"));
        assert_eq!((got.pins_checked, got.pins_apart), (8, 2));
        assert_eq!(got.pins_agreeing(), 5);

        // One net has all the others, so only the pin is named.
        nets[0] = SAME[0];
        nets[4] = ("GND2", "U1.1");
        for other in ["GND2", "-"] {
            nets[4].0 = other;
            let got = check(&nets);
            assert!(got.agrees());
            assert_eq!(got.pins_on_several, pins("U1.1"));
            assert_eq!((got.pins_checked, got.pins_agreeing()), (8, 7));
        }
        // Such a pin still joins what is apart on the schematic.
        nets[4] = ("A", "U1.1");
        assert_eq!(check(&nets).joined[0].schematic_nets, ["A", "GND"]);

        // Each two are together somewhere, and no net has all three.
        let nets = [
            ("X", "R1.2 R2.2"),
            ("Y", "R2.2 U1.1"),
            ("Z", "R1.2 U1.1"),
            SAME[1],
            SAME[2],
            SAME[3],
        ];
        let got = check(&nets);
        assert_eq!((got.split_count, got.pins_on_several.len()), (1, 3));
    }

    #[test]
    fn two_nets_of_one_name_are_two() {
        let mut nets = board(&SAME);
        let other = BoardNet {
            name: "GND".into(),
            copy: 1,
        };
        nets.insert(Pin::new("R1", "2"), [Some(other)].into());
        let got = check_board(&small(), &nets, &BTreeSet::new());
        assert_eq!(got.split[0].board_nets, ["GND", "GND"]);
        assert_eq!(groups(&got.split[0]), ["R1.2", "R2.2 U1.1"]);
        // A net without a name still joins its pins.
        let nameless = [SAME[0], ("", "R1.1 U1.2"), SAME[2], SAME[3]];
        assert!(check(&nameless).agrees());
    }

    #[test]
    fn a_pin_without_any_partner_on_the_other_side_was_not_compared() {
        // B is R2.1 and U1.3, and R2 is not there. GND still has two pins.
        let nets = [("GND", "R1.2 U1.1"), SAME[1], ("B", "U1.3"), SAME[3]];
        let got = check(&nets);
        assert!(got.agrees());
        assert_eq!(got.pins_without_partner, pins("U1.3"));
        assert_eq!((got.pins_checked, got.pins_not_checked), (5, 3));
        // With pins that are elsewhere on the schematic it is compared, and wrong.
        let got = check(&[("GND", "R1.2 U1.1 U1.3"), SAME[1], SAME[3]]);
        assert!(got.joined_count == 1 && got.pins_without_partner.is_empty());
        // Joined only with what the schematic does not have.
        let mut nets = SAME.to_vec();
        nets[3] = ("NC", "U1.4 X9.1");
        assert_eq!(check(&nets).pins_without_partner, pins("U1.4"));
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
        assert_eq!(got.pins_without_partner, pins("U1.3"));
        assert_eq!((got.pins_checked, got.pins_not_checked), (4, 4));

        // A part that is not meant to be on the board.
        let mut parts: Vec<_> = small().parts().values().cloned().collect();
        parts[1].fields.insert(FIELD_ON_BOARD.into(), "no".into());
        let nets_of = small().nets().values().cloned().collect();
        let schematic = Circuit::new(parts, nets_of).unwrap();
        let got = check_board(&schematic, &board(&nets), &only);
        assert_eq!(got.parts_left_out, ["R2"]);
        assert_eq!((got.parts_missing.len(), got.pins_not_checked), (0, 4));
    }

    /// Each pin holds the nets of the one before and its own, and many nets have many pins.
    #[test]
    fn a_long_chain_takes_few_steps_and_a_limit_ends_it() {
        let most = 30_000;
        let parts = vec![part("U1", "a", "", most)];
        let all: String = (1..=most).map(|n| format!("U1.{n} ")).collect();
        let schematic = circuit(parts, &[("A", &all)]);
        let nets = |n: usize| {
            [n, n + 1]
                .map(|n| Some(format!("N{n}").as_str().into()))
                .into()
        };
        let board: BoardPins = (1..=most)
            .map(|n| (Pin::new("U1", n.to_string()), nets(n)))
            .collect();
        let steps = std::cell::Cell::new(0);
        let limit = |most: usize| {
            steps.set(0);
            let steps = &steps;
            move |more: usize| {
                steps.set(steps.get() + more);
                if steps.get() > most {
                    Err("limit")
                } else {
                    Ok(())
                }
            }
        };
        let only = BTreeSet::new();
        let checked = super::check_board(&schematic, &board, &only, limit(usize::MAX)).unwrap();
        assert_eq!(
            (checked.split_count, checked.pins_on_several.len()),
            (1, most)
        );
        assert!(steps.get() < 12 * most, "{}", steps.get());
        let ended = super::check_board(&schematic, &board, &only, limit(1000));
        assert_eq!(ended, Err("limit"));
    }

    /// Only so much is kept, and everything is counted.
    #[test]
    fn large_mismatches_are_counted_in_full() {
        let parts = || vec![part("U1", "a", "", 3000)];
        let pins_of = |from: usize, to: usize| -> String {
            (from..=to).map(|n| format!("U1.{n} ")).collect()
        };
        // One net with 3,000 pins, and each on a net of its own.
        let apart: Vec<(String, String)> = (1..=3000)
            .map(|n| (format!("N{n:04}"), pins_of(n, n)))
            .collect();
        let apart: Vec<(&str, &str)> = apart.iter().map(|(n, p)| (&**n, &**p)).collect();
        let one = circuit(parts(), &[("A", &pins_of(1, 3000))]);
        let got = check_board(&one, &board(&apart), &BTreeSet::new());
        let split = &got.split[0];
        assert_eq!(
            (split.board_nets.len(), split.board_net_count),
            (MOST_NETS, 3000)
        );
        assert_eq!((split.groups.len(), split.group_count), (MOST_PINS, 3000));
        assert!(!split.is_whole() && got.pins_apart == 3000);

        // A large group after the odd pin.
        let nets = [("A", pins_of(1, 2999)), ("B", pins_of(3000, 3000))];
        let nets: Vec<(&str, &str)> = nets.iter().map(|(n, p)| (*n, &**p)).collect();
        let got = check_board(&one, &board(&nets), &BTreeSet::new());
        let groups = &got.split[0].groups;
        assert_eq!(groups[0].pins, pins("U1.3000"));
        assert_eq!(
            (groups[1].pins.len(), groups[1].pin_count),
            (MOST_PINS - 1, 2999)
        );

        // 1,500 nets, each of two pins that are apart.
        let pairs: Vec<(String, String)> = (0..1500)
            .map(|n| (format!("P{n:04}"), pins_of(2 * n + 1, 2 * n + 2)))
            .collect();
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(n, p)| (&**n, &**p)).collect();
        let got = check_board(&circuit(parts(), &pairs), &board(&apart), &BTreeSet::new());
        assert_eq!((got.split.len(), got.split_count), (MOST, 1500));
        assert_eq!((got.only_counted(), got.pins_apart), (500, 3000));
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
            let is_named = |m: &Mismatch| m.groups.iter().any(|g| g.pins == [moved.clone()]);
            prop_assert!(all.into_iter().any(is_named), "{got:?}");
            prop_assert!(got.pins_apart > 0);
        }
    }
}
