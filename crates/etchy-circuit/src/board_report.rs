//! What the report says about the boards of both revisions.
//!
//! A mismatch is about one revision. It is no difference between the two, and does not
//! count as one. But if the boards do not agree with their schematics in the same way, and no
//! net change in the list has the pins, one may be missing from it. Then this comes first.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::report::{clean, count};
use crate::{BoardCheck, Mismatch, NetChange, NetKind, PartChange, Pin};

/// One board of a revision, or why there is none to say anything about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BoardResult {
    Checked {
        /// The way to the file from the schematic or project.
        board: String,
        check: Box<BoardCheck>,
        /// What else to know about the board.
        notes: Vec<String>,
    },
    NotChecked {
        board: Option<String>,
        why: String,
    },
}

/// The lines about the boards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardLines {
    /// They belong before the list, since a net change may be missing from it.
    pub first: bool,
    /// `!` for a mismatch, or a space.
    pub lines: Vec<(char, String)>,
    /// Said with what was read, if no board was compared on either side.
    pub notes: Vec<String>,
}

pub(crate) const HEADING: &str = "Checked against the board";

/// How many mismatches are given in full, and how many groups, pins and names of each.
const SHOWN: usize = 5;
const GROUPS: usize = 4;
const PINS: usize = 4;
/// How many pins are named that are in no net change.
const UNLISTED: usize = 10;

/// A pin by the new number of its part, and whether that part was removed.
type NowPin = (Pin, bool);

/// A mismatch by its pins, so that a renamed net does not make it another one. What is
/// apart on the schematic sorts first: that can be a connection that the tool has lost. If
/// not all of its pins are kept, there is a number that stands for all of them.
type Key = (bool, BTreeSet<BTreeSet<NowPin>>, Option<u64>);

/// What the list of changes says about parts and pins.
#[derive(Default)]
pub(crate) struct Listed<'a> {
    /// The new number of each part by the old one.
    pub renumbered: BTreeMap<&'a str, &'a str>,
    /// Old numbers.
    pub removed: BTreeSet<&'a str>,
    /// All pins of all connection changes.
    pub pins: BTreeSet<NowPin>,
    pub any_net_change: bool,
}

impl<'a> Listed<'a> {
    pub(crate) fn new(parts: &'a [PartChange], nets: &[NetChange]) -> Self {
        let mut out = Self::default();
        for part in parts {
            match part {
                PartChange::Renumbered { old, new } => {
                    out.renumbered.insert(old, new);
                }
                PartChange::Removed(part) => {
                    out.removed.insert(&part.designator);
                }
                _ => {}
            }
        }
        let only_names = [NetKind::Renamed, NetKind::AutoRenamed];
        for net in nets.iter().filter(|net| !only_names.contains(&net.kind)) {
            out.any_net_change = true;
            out.pins
                .extend(net.gained.iter().map(|p| (p.clone(), false)));
            // A pin is in `lost` twice if a removed part and another one with its number
            // were both on the net.
            let mut gone: BTreeSet<&Pin> = net.from_removed_parts.iter().collect();
            for pin in &net.lost {
                let is_gone = gone.remove(pin);
                out.pins.insert((pin.clone(), is_gone));
            }
        }
        out
    }

    fn old(&self, pin: &Pin) -> NowPin {
        let part = pin.part.as_str();
        let now = self.renumbered.get(part).copied().unwrap_or(part);
        (Pin::new(now, &pin.number), self.removed.contains(part))
    }
}

/// What is left of a mismatch without the pins that are in a listed change.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Unlisted {
    is_split: bool,
    /// The groups but the largest one.
    apart: BTreeSet<BTreeSet<NowPin>>,
    /// The first pin of the largest group, to know it by. What else is on it changes only
    /// with a listed change or with a mismatch of its own.
    from: Option<NowPin>,
    /// Stands for all pins if some that are not kept can be apart.
    all: Option<u64>,
}

/// `None` if the listed changes have all pins that are apart.
fn unlisted(
    is_split: bool,
    one: &Mismatch,
    now: impl Fn(&Pin) -> NowPin,
    listed: &BTreeSet<NowPin>,
) -> Option<Unlisted> {
    let mut groups: Vec<(usize, BTreeSet<NowPin>)> = Vec::new();
    for group in &one.groups {
        let pins: BTreeSet<NowPin> = group.pins.iter().map(&now).collect();
        let pins: BTreeSet<NowPin> = pins.difference(listed).cloned().collect();
        let count = group.pin_count - (group.pins.len() - pins.len());
        if count > 0 {
            groups.push((count, pins));
        }
    }
    let is_known = one.has_smaller_groups();
    if is_known && groups.len() < 2 {
        return None;
    }
    groups.sort();
    let from = groups.pop().and_then(|(_, pins)| pins.into_iter().next());
    Some(Unlisted {
        is_split,
        apart: groups.into_iter().map(|(_, pins)| pins).collect(),
        from,
        all: (!is_known).then_some(one.all),
    })
}

/// Says so if the boards do not agree in the same way and no listed net change explains it.
fn may_be_missing(old: &[BoardResult], new: &[BoardResult], listed: &Listed<'_>) -> Option<String> {
    let of = |boards: &[BoardResult], now: &dyn Fn(&Pin) -> NowPin| -> BTreeSet<Unlisted> {
        let all = checks(boards).flat_map(both_kinds);
        all.filter_map(|(is_split, one)| unlisted(is_split, one, now, &listed.pins))
            .collect()
    };
    let (was, now) = (of(old, &|pin| listed.old(pin)), of(new, &as_new));
    let counted = |boards| checks(boards).any(|check| check.only_counted() > 0);
    let is_unknown = (counted(old) || counted(new))
        && !checks(old).map(|c| c.all).eq(checks(new).map(|c| c.all));
    if was == now && !is_unknown {
        return None;
    }
    let differing = was.symmetric_difference(&now);
    let pins = differing.flat_map(|one| one.apart.iter().flatten());
    let pins: BTreeSet<&Pin> = pins.map(|(pin, _)| pin).collect();
    let first: Vec<String> = pins
        .iter()
        .take(UNLISTED)
        .map(|pin| clean(&pin.to_string()))
        .collect();
    let named = match (first.len(), pins.len() - first.len()) {
        (0, _) => "some of the pins are in no net change of the list".into(),
        (_, 0) => format!("no net change in the list has {}", first.join(", ")),
        (_, more) => format!(
            "no net change in the list has {} and {more} more",
            first.join(", ")
        ),
    };
    Some(format!(
        "The boards of the two revisions do not agree with their schematics in the same way, \
         and {named}. A net change may be missing from the list."
    ))
}

fn as_new(pin: &Pin) -> NowPin {
    (pin.clone(), false)
}

pub(crate) fn board_lines(
    old: &[BoardResult],
    new: &[BoardResult],
    listed: &Listed<'_>,
) -> BoardLines {
    let mut out = BoardLines::default();
    if old.is_empty() && new.is_empty() {
        return out;
    }
    let all = || old.iter().chain(new);
    if all().all(|b| matches!(b, BoardResult::NotChecked { .. })) {
        let of = |boards: &[BoardResult]| {
            let texts = boards.iter().map(|board| state(board).1);
            texts.collect::<Vec<_>>().join(". ")
        };
        let (was, now) = (of(old), of(new));
        out.notes = match was == now {
            true => vec![format!("Board {now}")],
            false => [("old", was), ("new", now)]
                .into_iter()
                .filter(|(_, text)| !text.is_empty())
                .map(|(side, text)| format!("Board of the {side} revision {text}"))
                .collect(),
        };
        return out;
    }
    let was = mismatches(old, |pin| listed.old(pin));
    let now = mismatches(new, as_new);
    let is_checked = |all: &[BoardResult]| checks(all).any(|check| check.pins_checked > 0);
    let only_counted =
        |all: &[BoardResult]| -> usize { checks(all).map(BoardCheck::only_counted).sum() };
    let (left, left_now) = (only_counted(old), only_counted(new));
    let missing = match is_checked(old) && is_checked(new) {
        true => may_be_missing(old, new, listed),
        false => None,
    };
    out.first =
        missing.is_some() || (!listed.any_net_change && !(was.is_empty() && now.is_empty()));
    out.lines.extend(missing.map(|text| ('!', text)));

    let (states, new_states) = (states(old), states(new));
    if states == new_states {
        out.lines.extend(labelled("both", states));
    } else {
        out.lines.extend(labelled("old", states));
        out.lines.extend(labelled("new", new_states));
    }
    let of = |here: &BTreeMap<Key, String>, there: &BTreeMap<Key, String>, both: bool| {
        let own = here
            .iter()
            .filter(|(key, _)| there.contains_key(*key) == both);
        own.map(|(_, text)| text.clone()).collect::<Vec<_>>()
    };
    for (label, texts) in [
        ("both", of(&now, &was, true)),
        ("old", of(&was, &now, false)),
        ("new", of(&now, &was, false)),
    ] {
        let more = texts.len().saturating_sub(SHOWN);
        let shown = texts.into_iter().take(SHOWN).map(|text| ('!', text));
        out.lines.extend(labelled(label, shown.collect()));
        if more > 0 {
            let text = format!("{label}: and {more} more, which the JSON report has.");
            out.lines.push(('!', text));
        }
    }
    for (label, left) in [("old", left), ("new", left_now)] {
        if left > 0 {
            let text = format!("{label}: and {left} more, which are only counted.");
            out.lines.push(('!', text));
        }
    }
    out
}

fn labelled(label: &str, lines: Vec<(char, String)>) -> Vec<(char, String)> {
    let with = |(mark, text)| (mark, format!("{label}: {text}"));
    lines.into_iter().map(with).collect()
}

/// A line about each board: how many pins were compared and how many could not be.
fn states(boards: &[BoardResult]) -> Vec<(char, String)> {
    boards.iter().map(state).collect()
}

fn state(board: &BoardResult) -> (char, String) {
    let (board, check, notes) = match board {
        BoardResult::NotChecked { board: None, why } => {
            return (' ', format!("not checked: {}", clean(why)))
        }
        BoardResult::NotChecked {
            board: Some(board),
            why,
        } => return (' ', format!("{} not checked: {}", clean(board), clean(why))),
        BoardResult::Checked {
            board,
            check,
            notes,
        } => (clean(board), check, notes),
    };
    let all = check.pins_checked;
    let mut parts = vec![match (all, all - check.pins_agreeing()) {
        (0, _) => format!("no pin could be compared with {board}"),
        (_, 0) => format!("{} with {board}", agree(all)),
        (_, other) => format!(
            "{} of {} agree with {board}",
            all - other,
            count(all, "pin")
        ),
    }];
    let several = &check.pins_on_several;
    if !several.is_empty() {
        let has = have(several.len(), "pin");
        parts.push(format!(
            "{has} pads that are not all on one net ({})",
            few(several)
        ));
    }
    let mut why = Vec::new();
    if !check.parts_missing.is_empty() {
        let count = are(check.parts_missing.len(), "part");
        why.push(format!(
            "{count} not on the board ({})",
            few(&check.parts_missing)
        ));
    }
    if !check.parts_left_out.is_empty() {
        let count = are(check.parts_left_out.len(), "part");
        why.push(format!(
            "{count} marked as not on the board ({})",
            few(&check.parts_left_out)
        ));
    }
    if !check.pins_without_pad.is_empty() {
        let has = have(check.pins_without_pad.len(), "pin");
        why.push(format!("{has} no pad ({})", few(&check.pins_without_pad)));
    }
    if !check.pins_without_partner.is_empty() {
        let count = are(check.pins_without_partner.len(), "pin");
        why.push(format!(
            "{count} only joined with pins that the other side does not have ({})",
            few(&check.pins_without_partner)
        ));
    }
    if check.pins_not_checked > 0 {
        parts.push(format!(
            "{} could not be compared: {}",
            count(check.pins_not_checked, "pin"),
            why.join(", and ")
        ));
    }
    if !check.parts_missing.is_empty() {
        parts.push("The board may be behind the schematic".into());
    }
    if !check.parts_extra.is_empty() {
        let count = are(check.parts_extra.len(), "part");
        parts.push(format!(
            "{count} only on the board ({})",
            few(&check.parts_extra)
        ));
    }
    if !check.pads_without_pin.is_empty() {
        let has = have(check.pads_without_pin.len(), "pad");
        parts.push(format!("{has} no pin ({})", few(&check.pads_without_pin)));
    }
    parts.extend(notes.iter().map(|note| clean(note)));
    let mark = if check.agrees() { ' ' } else { '!' };
    (mark, parts.join(". ") + ".")
}

fn agree(pins: usize) -> String {
    match pins {
        1 => "1 pin agrees".into(),
        n => format!("{n} pins agree"),
    }
}

fn have(number: usize, what: &str) -> String {
    let has = if number == 1 { "has" } else { "have" };
    format!("{} {has}", count(number, what))
}

fn are(number: usize, what: &str) -> String {
    let is = if number == 1 { "is" } else { "are" };
    format!("{} {is}", count(number, what))
}

/// The first names of a list, and how many more there are.
fn few<T: ToString>(all: &[T]) -> String {
    few_of(all, all.len())
}

/// The same for a list that has only the first of so many.
fn few_of<T: ToString>(all: &[T], count: usize) -> String {
    let shown: Vec<String> = all
        .iter()
        .take(PINS)
        .map(|t| clean(&t.to_string()))
        .collect();
    match count.saturating_sub(shown.len()) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

fn checks(boards: &[BoardResult]) -> impl Iterator<Item = &BoardCheck> {
    boards.iter().filter_map(|board| match board {
        BoardResult::Checked { check, .. } => Some(&**check),
        BoardResult::NotChecked { .. } => None,
    })
}

/// All mismatches that are kept, and whether each is one net on the schematic.
fn both_kinds(check: &BoardCheck) -> impl Iterator<Item = (bool, &Mismatch)> {
    let split = check.split.iter().map(|one| (true, one));
    split.chain(check.joined.iter().map(|one| (false, one)))
}

fn mismatches(boards: &[BoardResult], now: impl Fn(&Pin) -> NowPin) -> BTreeMap<Key, String> {
    let mut out = BTreeMap::new();
    for (is_split, one) in checks(boards).flat_map(both_kinds) {
        let groups = one.groups.iter();
        let groups = groups.map(|g| g.pins.iter().map(&now).collect());
        let all = (!one.is_whole()).then_some(one.all);
        out.insert((is_split, groups.collect(), all), text_of(is_split, one));
    }
    out
}

fn text_of(is_split: bool, one: &Mismatch) -> String {
    let groups = one.groups.iter().take(GROUPS);
    let groups: Vec<String> = groups.map(|g| few_of(&g.pins, g.pin_count)).collect();
    let mut groups = groups.join(" / ");
    if one.group_count > GROUPS {
        groups += &format!(" / and {} more groups", one.group_count - GROUPS);
    }
    let names = |nets: &[String], count: usize| {
        let named: Vec<&str> = nets
            .iter()
            .map(|net| if net.is_empty() { "(no net)" } else { net })
            .collect();
        few_of(&named, count)
    };
    let (schematic, board) = (
        names(&one.schematic_nets, one.schematic_net_count),
        names(&one.board_nets, one.board_net_count),
    );
    match is_split {
        true => format!(
            "joined on the schematic, apart on the board: {schematic} is {board} there ({groups})"
        ),
        false => format!(
            "apart on the schematic, joined on the board: {schematic} are {board} there ({groups})"
        ),
    }
}
