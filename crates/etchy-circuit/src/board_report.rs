//! What the report says about the boards of both revisions.
//!
//! A mismatch is about one revision. It is no difference between the two, and does not
//! count as one. But if the list has no net change and the boards say otherwise, one may be
//! missing from the list, and then this comes first.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::report::{clean, count};
use crate::{BoardCheck, Mismatch, Pin};

/// One board of a revision, or why there is none to say anything about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BoardResult {
    Checked {
        /// The way to the file from the schematic or project.
        board: String,
        check: BoardCheck,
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

/// A mismatch by its pins, so that a renamed net does not make it another one. What is
/// apart on the schematic sorts first: that can be a connection that the tool has lost. If
/// not all of its pins are kept, there is a number that stands for all of them.
type Key = (bool, BTreeSet<BTreeSet<Pin>>, Option<u64>);

/// `renumbered` has the new number of each part by the old one, and `any_net_change` is
/// whether the list has a connection change.
pub(crate) fn board_lines(
    old: &[BoardResult],
    new: &[BoardResult],
    renumbered: &BTreeMap<&str, &str>,
    any_net_change: bool,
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
    let none = BTreeMap::new();
    let (was, now) = (mismatches(old, renumbered), mismatches(new, &none));
    let is_checked = |all: &[BoardResult]| {
        let mut all = all.iter();
        all.any(|b| matches!(b, BoardResult::Checked { check, .. } if check.pins_checked > 0))
    };
    let only_counted =
        |all: &[BoardResult]| -> usize { checks(all).map(BoardCheck::only_counted).sum() };
    let (left, left_now) = (only_counted(old), only_counted(new));
    let is_same = match left + left_now {
        0 => was.keys().eq(now.keys()),
        _ => checks(old).map(|c| c.all).eq(checks(new).map(|c| c.all)),
    };
    let differs = is_checked(old) && is_checked(new) && !is_same;
    out.first = !any_net_change && !(was.is_empty() && now.is_empty());
    if out.first && differs {
        let text = "The list has no net change, but the boards do not agree with the two \
                    schematics in the same way. A net change may be missing from the list.";
        out.lines.push(('!', text.into()));
    }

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
    let mut parts = vec![match (all, check.pins_apart) {
        (0, _) => format!("no pin could be compared with {board}"),
        (_, 0) => format!("{} with {board}", agree(all)),
        (_, apart) => format!(
            "{} of {} agree with {board}",
            all - apart,
            count(all, "pin")
        ),
    }];
    if check.pins_not_checked > 0 {
        let mut why = Vec::new();
        if !check.parts_missing.is_empty() {
            let count = are(check.parts_missing.len(), "part");
            why.push(format!(
                "{count} not on the board ({})",
                few(&check.parts_missing)
            ));
        }
        if !check.pins_without_pad.is_empty() {
            let has = match check.pins_without_pad.len() {
                1 => "1 pin has".to_string(),
                n => format!("{n} pins have"),
            };
            why.push(format!("{has} no pad ({})", few(&check.pins_without_pad)));
        }
        let mut text = match check.parts_missing.is_empty() {
            true => format!("{}, so not compared", why.join("")),
            false => format!(
                "{} could not be compared: {}",
                count(check.pins_not_checked, "pin"),
                why.join(", and ")
            ),
        };
        if !check.parts_missing.is_empty() {
            text += ". The board may be behind the schematic";
        }
        parts.push(text);
    }
    if !check.parts_extra.is_empty() {
        let count = are(check.parts_extra.len(), "part");
        parts.push(format!(
            "{count} only on the board ({})",
            few(&check.parts_extra)
        ));
    }
    if !check.pads_without_pin.is_empty() {
        let has = match check.pads_without_pin.len() {
            1 => "1 pad has".to_string(),
            n => format!("{n} pads have"),
        };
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
        BoardResult::Checked { check, .. } => Some(check),
        BoardResult::NotChecked { .. } => None,
    })
}

fn mismatches(boards: &[BoardResult], renumbered: &BTreeMap<&str, &str>) -> BTreeMap<Key, String> {
    let mut out = BTreeMap::new();
    for check in checks(boards) {
        let now = |pin: &Pin| {
            let part = renumbered.get(pin.part.as_str()).copied();
            Pin::new(part.unwrap_or(&pin.part), &pin.number)
        };
        for (is_split, all) in [(true, &check.split), (false, &check.joined)] {
            for one in all {
                let groups = one.groups.iter();
                let groups = groups.map(|g| g.pins.iter().map(now).collect());
                let all = (!one.is_whole()).then_some(one.all);
                out.insert((is_split, groups.collect(), all), text_of(is_split, one));
            }
        }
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
