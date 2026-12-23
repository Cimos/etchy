//! Deciding which old part is which new part, and what changed on it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{Circuit, Part, FIELD_VALUE};

/// Which old part became which new part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartMatch {
    /// Old and new designator, in order of the new one.
    pub pairs: Vec<(String, String)>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Too few parts kept their identity, so designators alone were used.
    pub by_designator_only: bool,
}

/// One change to a part. `designator` is the new one, except in `Removed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PartChange {
    Added(Part),
    Removed(Part),
    Renumbered {
        old: String,
        new: String,
    },
    /// The same designator, but a different symbol on the sheet. This is only
    /// information: anything that differs is listed as its own change.
    Replaced {
        designator: String,
    },
    /// `None` means the part has no such field, which is not the same as an
    /// empty one.
    Field {
        designator: String,
        field: String,
        old: Option<String>,
        new: Option<String>,
        /// The two values are the same number written differently.
        same_value: bool,
    },
    /// A pin's name. `None` means the part has no such pin.
    Pin {
        designator: String,
        number: String,
        old: Option<String>,
        new: Option<String>,
    },
}

/// Matches by stored identity first, then the rest by designator.
pub fn match_parts(old: &Circuit, new: &Circuit) -> PartMatch {
    let mut pairs = pairs_by_id(old, new);
    let smaller = old.parts().len().min(new.parts().len());
    let by_designator_only = pairs.len() * 2 < smaller;
    if by_designator_only {
        pairs.clear();
    }

    let used_old: BTreeSet<&str> = pairs.values().copied().collect();
    let rest: Vec<&str> = new
        .parts()
        .keys()
        .map(String::as_str)
        .filter(|d| !pairs.contains_key(d) && !used_old.contains(d) && old.parts().contains_key(*d))
        .collect();
    pairs.extend(rest.into_iter().map(|d| (d, d)));

    let used_old: BTreeSet<&str> = pairs.values().copied().collect();
    PartMatch {
        added: new
            .parts()
            .keys()
            .filter(|d| !pairs.contains_key(d.as_str()))
            .cloned()
            .collect(),
        removed: old
            .parts()
            .keys()
            .filter(|d| !used_old.contains(d.as_str()))
            .cloned()
            .collect(),
        pairs: pairs
            .iter()
            .map(|(n, o)| (o.to_string(), n.to_string()))
            .collect(),
        by_designator_only,
    }
}

/// New designator to old, for parts that share an id. If units have moved
/// between parts, the pair sharing the most ids wins, then the pair with the
/// same designator.
fn pairs_by_id<'a>(old: &'a Circuit, new: &'a Circuit) -> BTreeMap<&'a str, &'a str> {
    let mut holders: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for part in old.parts().values() {
        for id in &part.ids {
            holders.entry(id).or_default().push(&part.designator);
        }
    }
    let mut shared: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for part in new.parts().values() {
        for id in &part.ids {
            for o in holders.get(id.as_str()).into_iter().flatten() {
                *shared.entry((o, &part.designator)).or_default() += 1;
            }
        }
    }
    let mut candidates: Vec<_> = shared.into_iter().collect();
    candidates.sort_by_key(|&((o, n), count)| (Reverse(count), o != n, o, n));

    let mut used_old = BTreeSet::new();
    let mut pairs = BTreeMap::new();
    for ((o, n), _) in candidates {
        if !used_old.contains(o) && !pairs.contains_key(n) {
            used_old.insert(o);
            pairs.insert(n, o);
        }
    }
    pairs
}

/// Everything that changed on the parts, leaving out their nets.
pub fn part_changes(old: &Circuit, new: &Circuit, m: &PartMatch) -> Vec<PartChange> {
    let mut changes = Vec::new();
    for (old_name, new_name) in &m.pairs {
        let (o, n) = (&old.parts()[old_name], &new.parts()[new_name]);
        if old_name != new_name {
            changes.push(PartChange::Renumbered {
                old: old_name.clone(),
                new: new_name.clone(),
            });
        }
        let ids_known = !o.ids.is_empty() && !n.ids.is_empty();
        if !m.by_designator_only && ids_known && o.ids.is_disjoint(&n.ids) {
            changes.push(PartChange::Replaced {
                designator: new_name.clone(),
            });
        }
        for (field, old, new) in differences(&o.fields, &n.fields) {
            let same_value = field == FIELD_VALUE
                && matches!((&old, &new), (Some(a), Some(b)) if same_value(a, b));
            changes.push(PartChange::Field {
                designator: new_name.clone(),
                field,
                old,
                new,
                same_value,
            });
        }
        for (number, old, new) in differences(&o.pins, &n.pins) {
            changes.push(PartChange::Pin {
                designator: new_name.clone(),
                number,
                old,
                new,
            });
        }
    }
    changes.extend(
        m.added
            .iter()
            .map(|d| PartChange::Added(new.parts()[d].clone())),
    );
    changes.extend(
        m.removed
            .iter()
            .map(|d| PartChange::Removed(old.parts()[d].clone())),
    );
    changes
}

type Difference = (String, Option<String>, Option<String>);

fn differences(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Vec<Difference> {
    let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    keys.into_iter()
        .filter(|k| old.get(*k) != new.get(*k))
        .map(|k| (k.clone(), old.get(k).cloned(), new.get(k).cloned()))
        .collect()
}

/// Whether two values are the same number written differently, such as `100n`
/// and `0.1uF`. A unit may be left out of one side, but two units must agree.
pub fn same_value(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (Quantity::read(a), Quantity::read(b)) {
        (Some(a), Some(b)) => {
            a.digits == b.digits
                && a.exponent == b.exponent
                && (a.unit == b.unit || a.unit.is_empty() || b.unit.is_empty())
        }
        _ => false,
    }
}

/// `digits` times ten to the `exponent`. Digits are kept as text so that no
/// rounding can make two different values equal.
struct Quantity {
    digits: String,
    exponent: i64,
    unit: &'static str,
}

impl Quantity {
    fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let number_end = text
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(text.len());
        let (number, rest) = text.split_at(number_end);
        let (whole, mut fraction) = number.split_once('.').unwrap_or((number, ""));
        if fraction.contains('.') || (whole.is_empty() && fraction.is_empty()) {
            return None;
        }

        let rest = rest.trim_start();
        let (scale, after) = match rest.chars().next() {
            Some(c) => match scale_of(c) {
                Some(scale) => (scale, &rest[c.len_utf8()..]),
                None => (0, rest),
            },
            None => (0, rest),
        };
        // In `4k7` and `4R7` the letter stands where the point would be.
        let letter_is_point = !number.contains('.') && rest.len() > after.len();
        let after_letter = if letter_is_point {
            after
        } else if !number.contains('.') {
            rest.strip_prefix(['R', 'r']).unwrap_or("")
        } else {
            ""
        };
        let digits_end = after_letter
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_letter.len());
        let mut unit_text = after;
        if digits_end > 0 {
            (fraction, unit_text) = after_letter.split_at(digits_end);
        }

        let unit = unit_of(unit_text.trim())?;
        let all = format!("{whole}{fraction}");
        let digits = all.trim_start_matches('0');
        let trimmed = digits.trim_end_matches('0');
        if trimmed.is_empty() {
            return Some(Self {
                digits: String::new(),
                exponent: 0,
                unit,
            });
        }
        Some(Self {
            digits: trimmed.into(),
            exponent: scale - fraction.len() as i64 + (digits.len() - trimmed.len()) as i64,
            unit,
        })
    }
}

fn scale_of(c: char) -> Option<i64> {
    Some(match c {
        'p' => -12,
        'n' => -9,
        // The micro sign and the Greek letter look the same.
        'u' | '\u{b5}' | '\u{3bc}' => -6,
        'm' => -3,
        'k' | 'K' => 3,
        'M' => 6,
        'G' => 9,
        _ => return None,
    })
}

fn unit_of(text: &str) -> Option<&'static str> {
    Some(match text {
        "" => "",
        "F" => "F",
        "H" => "H",
        // The ohm sign and the Greek letter look the same.
        "R" | "r" | "\u{3a9}" | "\u{2126}" | "ohm" | "Ohm" | "ohms" | "Ohms" => "ohm",
        "Hz" => "Hz",
        "V" => "V",
        "A" => "A",
        "W" => "W",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part};
    use crate::{FIELD_FITTED, FIELD_FOOTPRINT, FIELD_SYMBOL};

    fn changes(old: &Circuit, new: &Circuit) -> Vec<PartChange> {
        part_changes(old, new, &match_parts(old, new))
    }

    fn renumbered(old: &str, new: &str) -> PartChange {
        PartChange::Renumbered {
            old: old.into(),
            new: new.into(),
        }
    }

    fn field(
        designator: &str,
        field: &str,
        old: Option<&str>,
        new: Option<&str>,
        same_value: bool,
    ) -> PartChange {
        PartChange::Field {
            designator: designator.into(),
            field: field.into(),
            old: old.map(String::from),
            new: new.map(String::from),
            same_value,
        }
    }

    #[test]
    fn renumbered_part_is_one_change() {
        let old = circuit(vec![part("R12", "a", "10k", 2)], &[]);
        let new = circuit(vec![part("R15", "a", "10k", 2)], &[]);
        assert_eq!(changes(&old, &new), [renumbered("R12", "R15")]);
    }

    #[test]
    fn swapped_designators_follow_identity() {
        let old = circuit(
            vec![part("R1", "a", "1k", 2), part("R2", "b", "2k", 2)],
            &[],
        );
        let new = circuit(
            vec![part("R2", "a", "1k", 2), part("R1", "b", "2k", 2)],
            &[],
        );
        assert_eq!(
            changes(&old, &new),
            [renumbered("R2", "R1"), renumbered("R1", "R2")]
        );
    }

    #[test]
    fn re_created_project_falls_back_to_designators() {
        // One id survives by chance, on the wrong part. One of three is under
        // half, so it is not used.
        let old = circuit(
            vec![
                part("R1", "a", "1k", 2),
                part("R2", "b", "1k", 2),
                part("R3", "c", "1k", 2),
            ],
            &[],
        );
        let new = circuit(
            vec![
                part("R1", "x", "1k", 2),
                part("R2", "a", "1k", 2),
                part("R3", "z", "1k", 2),
            ],
            &[],
        );
        let m = match_parts(&old, &new);
        assert!(m.by_designator_only);
        assert_eq!(m.pairs.len(), 3);
        assert!(m.pairs.iter().all(|(o, n)| o == n));
        assert!(changes(&old, &new).is_empty());
    }

    #[test]
    fn half_the_parts_by_identity_is_enough() {
        let old = circuit(
            vec![part("R1", "a", "1k", 2), part("R2", "b", "1k", 2)],
            &[],
        );
        let new = circuit(
            vec![part("R9", "a", "1k", 2), part("R2", "x", "1k", 2)],
            &[],
        );
        let m = match_parts(&old, &new);
        assert!(!m.by_designator_only);
        assert_eq!(
            m.pairs,
            [("R2".into(), "R2".into()), ("R1".into(), "R9".into())]
        );
    }

    #[test]
    fn replaced_part_is_noted() {
        let old = circuit(vec![part("R1", "a", "1k", 2), part("U1", "b", "X", 2)], &[]);
        let new = circuit(vec![part("R1", "a", "1k", 2), part("U1", "c", "X", 2)], &[]);
        assert_eq!(
            changes(&old, &new),
            [PartChange::Replaced {
                designator: "U1".into()
            }]
        );
    }

    #[test]
    fn a_unit_shared_by_two_parts_matches_one_of_them() {
        // The two units of U1 are now two parts. One keeps the match.
        let mut u1 = part("U1", "a", "X", 2);
        u1.ids.insert("b".into());
        let old = circuit(vec![u1], &[]);
        let new = circuit(vec![part("U1", "b", "X", 2), part("U2", "a", "X", 2)], &[]);
        let m = match_parts(&old, &new);
        assert_eq!(m.pairs, [("U1".into(), "U1".into())]);
        assert_eq!(m.added, ["U2"]);
        assert!(m.removed.is_empty());
    }

    #[test]
    fn value_change() {
        let old = circuit(vec![part("R1", "a", "10k", 2)], &[]);
        let new = circuit(vec![part("R1", "a", "100k", 2)], &[]);
        assert_eq!(
            changes(&old, &new),
            [field("R1", FIELD_VALUE, Some("10k"), Some("100k"), false)]
        );
    }

    #[test]
    fn value_written_differently_is_still_a_change() {
        let old = circuit(vec![part("C1", "a", "100n", 2)], &[]);
        let new = circuit(vec![part("C1", "a", "0.1uF", 2)], &[]);
        assert_eq!(
            changes(&old, &new),
            [field("C1", FIELD_VALUE, Some("100n"), Some("0.1uF"), true)]
        );
    }

    #[test]
    fn only_values_are_marked_as_the_same() {
        // 0402 and 402 are the same number but not the same footprint.
        let (mut a, mut b) = (part("C1", "a", "1u", 2), part("C1", "a", "1u", 2));
        a.fields.insert(FIELD_FOOTPRINT.into(), "0402".into());
        b.fields.insert(FIELD_FOOTPRINT.into(), "402".into());
        assert_eq!(
            changes(&circuit(vec![a], &[]), &circuit(vec![b], &[])),
            [field(
                "C1",
                FIELD_FOOTPRINT,
                Some("0402"),
                Some("402"),
                false
            )]
        );
    }

    #[test]
    fn symbol_swap_in_place() {
        let (mut a, mut b) = (part("U1", "a", "X", 2), part("U1", "a", "X", 2));
        a.fields.insert(FIELD_SYMBOL.into(), "lib:OLD".into());
        b.fields.insert(FIELD_SYMBOL.into(), "lib:NEW".into());
        a.pins.insert("1".into(), "IN".into());
        b.pins.insert("1".into(), "OUT".into());
        b.pins.insert("3".into(), "EN".into());
        assert_eq!(
            changes(&circuit(vec![a], &[]), &circuit(vec![b], &[])),
            [
                field("U1", FIELD_SYMBOL, Some("lib:OLD"), Some("lib:NEW"), false),
                PartChange::Pin {
                    designator: "U1".into(),
                    number: "1".into(),
                    old: Some("IN".into()),
                    new: Some("OUT".into()),
                },
                PartChange::Pin {
                    designator: "U1".into(),
                    number: "3".into(),
                    old: None,
                    new: Some("EN".into()),
                },
            ]
        );
    }

    #[test]
    fn field_added_and_removed() {
        let (mut a, mut b) = (part("R1", "a", "1k", 2), part("R1", "a", "1k", 2));
        a.fields.insert("Tolerance".into(), "1%".into());
        // An empty field is not the same as no field.
        b.fields.insert("MPN".into(), "".into());
        b.fields.insert(FIELD_FITTED.into(), "no".into());
        assert_eq!(
            changes(&circuit(vec![a], &[]), &circuit(vec![b], &[])),
            [
                field("R1", "MPN", None, Some(""), false),
                field("R1", "Tolerance", Some("1%"), None, false),
                field("R1", FIELD_FITTED, None, Some("no"), false),
            ]
        );
    }

    #[test]
    fn added_and_removed_parts() {
        let old = circuit(
            vec![part("R1", "a", "1k", 2), part("R2", "b", "1k", 2)],
            &[],
        );
        let new = circuit(
            vec![part("R1", "a", "1k", 2), part("C1", "c", "1u", 2)],
            &[],
        );
        assert_eq!(
            changes(&old, &new),
            [
                PartChange::Added(part("C1", "c", "1u", 2)),
                PartChange::Removed(part("R2", "b", "1k", 2)),
            ]
        );
    }

    #[test]
    fn same_value_reads_the_number() {
        for (a, b) in [
            ("100n", "0.1uF"),
            ("4k7", "4.7k"),
            ("1M", "1000k"),
            ("10\u{b5}F", "10uF"),
            ("10\u{3bc}F", "10uF"),
            ("4R7", "4.7"),
            ("0R", "0"),
            ("10k\u{3a9}", "10 kohm"),
            ("2.20k", "2k2"),
        ] {
            assert!(same_value(a, b), "{a} {b}");
            assert!(same_value(b, a), "{b} {a}");
        }
        for (a, b) in [
            ("1m", "1M"),
            ("10k", "100k"),
            ("LM358", "LM358A"),
            ("", "0"),
            ("10uF", "10uH"),
            ("100n 50V", "100n 25V"),
            ("1.2.3", "1.23"),
            (".", "0"),
            ("k", "0"),
            ("4k7k", "4.7k"),
        ] {
            assert!(!same_value(a, b), "{a} {b}");
            assert!(!same_value(b, a), "{b} {a}");
        }
    }
}
