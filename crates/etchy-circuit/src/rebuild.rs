//! The guarantee: every list of changes is used to rebuild the new circuit from
//! the old one, and the result must be the new circuit.
//!
//! [`check`] shares no code with the matching, on purpose. It reads the list as
//! a person would, so a mistake in the matching can't also hide here.

use std::collections::{BTreeMap, BTreeSet};

use crate::nets::{net_changes, NetChange, NetChanges, NetKind};
use crate::parts::{match_parts, part_changes, PartChange};
use crate::variants::{variant_changes, VariantChange};
use crate::{Circuit, Pin, Variant};

/// Everything that changed between two circuits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub parts: Vec<PartChange>,
    pub nets: NetChanges,
    pub variants: Vec<VariantChange>,
    /// Too few parts kept their identity, so designators alone were used.
    pub by_designator_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompareError {
    #[error("the list of changes does not explain the new revision: {0}")]
    ListIncomplete(String),
}

/// Compares two revisions. The list is checked before it is returned, so a list
/// that leaves something out is an error and never a result.
pub fn compare(old: &Circuit, new: &Circuit) -> Result<Comparison, CompareError> {
    let m = match_parts(old, new);
    let comparison = Comparison {
        parts: part_changes(old, new, &m),
        nets: net_changes(old, new, &m),
        variants: variant_changes(old, new, &m),
        by_designator_only: m.by_designator_only,
    };
    check(old, new, &comparison)?;
    Ok(comparison)
}

/// [`check`], for the tests outside this crate that break a list on purpose.
#[doc(hidden)]
pub fn check_for_tests(old: &Circuit, new: &Circuit, c: &Comparison) -> Result<(), CompareError> {
    check(old, new, c)
}

/// Applies the list to `old` and compares the result with `new`: every
/// designator, field, pin, net name, set of pins and variant. Ids are not compared.
pub(crate) fn check(old: &Circuit, new: &Circuit, c: &Comparison) -> Result<(), CompareError> {
    let names = rebuild_parts(old, new, &c.parts)?;
    rebuild_nets(old, new, &c.nets.changes, &names)?;
    rebuild_variants(old, new, &c.variants, &names)?;
    for change in &c.nets.changes {
        check_kind(old, new, change)?;
    }
    check_sheet_renames(&c.nets)
}

fn wrong<T>(what: String) -> Result<T, CompareError> {
    Err(CompareError::ListIncomplete(what))
}

type Texts = BTreeMap<String, String>;

/// Rebuilds the parts and returns the new designator of every old part that is
/// still there.
fn rebuild_parts<'a>(
    old: &'a Circuit,
    new: &Circuit,
    changes: &'a [PartChange],
) -> Result<BTreeMap<&'a str, &'a str>, CompareError> {
    // Old designators. Each part may be renumbered or removed once.
    let mut names: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for d in old.parts().keys() {
        names.insert(d, Some(d));
    }
    let mut seen = BTreeSet::new();
    for change in changes {
        let (from, to) = match change {
            PartChange::Renumbered { old, new } => (old, Some(new.as_str())),
            PartChange::Removed(part) => {
                let same = old
                    .parts()
                    .get(&part.designator)
                    .is_some_and(|p| p.fields == part.fields && p.pins == part.pins);
                if !same {
                    return wrong(format!("removed part {} was different", part.designator));
                }
                (&part.designator, None)
            }
            _ => continue,
        };
        if !seen.insert(from) || !names.contains_key(from.as_str()) {
            return wrong(format!("part {from} is renumbered or removed twice"));
        }
        names.insert(from, to);
    }

    let mut parts: BTreeMap<&str, (Texts, Texts)> = BTreeMap::new();
    let kept = names
        .iter()
        .filter_map(|(from, to)| to.map(|to| (to, &old.parts()[*from])));
    let added = changes.iter().filter_map(|c| match c {
        PartChange::Added(part) => Some((part.designator.as_str(), part)),
        _ => None,
    });
    for (name, part) in kept.chain(added) {
        let content = (part.fields.clone(), part.pins.clone());
        if parts.insert(name, content).is_some() {
            return wrong(format!("two parts end up as {name}"));
        }
    }

    for change in changes {
        let (designator, key, before, after, is_field) = match change {
            PartChange::Field {
                designator,
                field,
                old,
                new,
                ..
            } => (designator, field, old, new, true),
            PartChange::Pin {
                designator,
                number,
                old,
                new,
            } => (designator, number, old, new, false),
            _ => continue,
        };
        let Some((fields, pins)) = parts.get_mut(designator.as_str()) else {
            return wrong(format!("changed part {designator} does not exist"));
        };
        let texts = if is_field { fields } else { pins };
        let was = match after {
            Some(text) => texts.insert(key.clone(), text.clone()),
            None => texts.remove(key),
        };
        if was != *before || before == after {
            return wrong(format!("part {designator} had a different {key}"));
        }
    }

    for (name, part) in new.parts() {
        match parts.remove(name.as_str()) {
            None => return wrong(format!("part {name} is missing")),
            Some((fields, _)) if fields != part.fields => {
                return wrong(format!("part {name} has different fields"));
            }
            Some((_, pins)) if pins != part.pins => {
                return wrong(format!("part {name} has different pins"));
            }
            Some(_) => {}
        }
    }
    if let Some(name) = parts.keys().next() {
        return wrong(format!("part {name} should be gone"));
    }
    Ok(names
        .into_iter()
        .filter_map(|(from, to)| Some((from, to?)))
        .collect())
}

/// The pins of one net while it is rebuilt. Pins of removed parts keep their old
/// designator, which another part may have now, so they are held apart.
#[derive(Default)]
struct Pins {
    present: BTreeSet<Pin>,
    of_removed_parts: BTreeSet<Pin>,
}

fn rebuild_nets(
    old: &Circuit,
    new: &Circuit,
    changes: &[NetChange],
    names: &BTreeMap<&str, &str>,
) -> Result<(), CompareError> {
    let mut before: BTreeMap<&str, Pins> = BTreeMap::new();
    for (name, net) in old.nets() {
        let mut pins = Pins::default();
        for pin in &net.pins {
            match names.get(pin.part.as_str()) {
                Some(part) => pins.present.insert(Pin::new(*part, &pin.number)),
                None => pins.of_removed_parts.insert(pin.clone()),
            };
        }
        before.insert(name, pins);
    }

    let mut after: BTreeMap<&str, Pins> = BTreeMap::new();
    for change in changes {
        let mut pins = Pins::default();
        if let Some(name) = &change.old {
            match before.remove(name.as_str()) {
                Some(found) => pins = found,
                None => {
                    return wrong(format!(
                        "net {name} is not in the old revision, or is listed twice"
                    ))
                }
            }
        }
        let shown = change.new.as_ref().or(change.old.as_ref());
        let shown = shown.map_or("", String::as_str);

        let mut lost: Vec<&Pin> = change.lost.iter().collect();
        for pin in &change.from_removed_parts {
            let listed = lost.iter().position(|p| *p == pin);
            if listed.map(|i| lost.remove(i)).is_none() || !pins.of_removed_parts.remove(pin) {
                return wrong(format!("net {shown} did not lose {pin} with its part"));
            }
        }
        for pin in lost {
            if !pins.present.remove(pin) {
                return wrong(format!("net {shown} can't lose {pin}, which was not on it"));
            }
        }
        for pin in &change.gained {
            if !pins.present.insert(pin.clone()) {
                return wrong(format!("net {shown} can't gain {pin}, which was on it"));
            }
        }

        match &change.new {
            Some(name) => {
                if after.insert(name, pins).is_some() {
                    return wrong(format!("two nets end up as {name}"));
                }
            }
            None => {
                let left = pins.present.iter().chain(&pins.of_removed_parts).next();
                if let Some(pin) = left {
                    return wrong(format!("removed net {shown} still has {pin}"));
                }
            }
        }
    }
    // A net that is not in the list stays as it was.
    for (name, pins) in before {
        if after.insert(name, pins).is_some() {
            return wrong(format!("two nets end up as {name}"));
        }
    }

    for (name, net) in new.nets() {
        let Some(pins) = after.remove(name.as_str()) else {
            return wrong(format!("net {name} is missing"));
        };
        if let Some(pin) = pins.of_removed_parts.first() {
            return wrong(format!(
                "net {name} still has {pin}, whose part was removed"
            ));
        }
        if let Some(pin) = pins.present.symmetric_difference(&net.pins).next() {
            return wrong(format!("net {name} differs at {pin}"));
        }
    }
    match after.keys().next() {
        Some(name) => wrong(format!("net {name} should be gone")),
        None => Ok(()),
    }
}

fn rebuild_variants(
    old: &Circuit,
    new: &Circuit,
    changes: &[VariantChange],
    names: &BTreeMap<&str, &str>,
) -> Result<(), CompareError> {
    let mut variants: BTreeMap<&str, Variant> = BTreeMap::new();
    for (name, variant) in old.variants() {
        let renamed = variant.iter().filter_map(|(part, fields)| {
            let part = names.get(part.as_str())?;
            Some((part.to_string(), fields.clone()))
        });
        variants.insert(name, renamed.collect());
    }
    for change in changes {
        match change {
            VariantChange::Added { variant } => {
                if variants.insert(variant, Variant::new()).is_some() {
                    return wrong(format!("variant {variant} was there before"));
                }
            }
            VariantChange::Removed { variant } => {
                if variants.remove(variant.as_str()).is_none() {
                    return wrong(format!("variant {variant} was not there before"));
                }
            }
            VariantChange::Field {
                variant,
                designator,
                field,
                old: before,
                new: after,
            } => {
                let Some(parts) = variants.get_mut(variant.as_str()) else {
                    return wrong(format!("changed variant {variant} does not exist"));
                };
                let fields = parts.entry(designator.clone()).or_default();
                let was = match after {
                    Some(text) => fields.insert(field.clone(), text.clone()),
                    None => fields.remove(field),
                };
                if fields.is_empty() {
                    parts.remove(designator);
                }
                if was != *before || before == after {
                    return wrong(format!(
                        "variant {variant} had a different {field} for {designator}"
                    ));
                }
            }
        }
    }
    for (name, variant) in new.variants() {
        if variants.remove(name.as_str()).as_ref() != Some(variant) {
            return wrong(format!("variant {name} differs"));
        }
    }
    match variants.keys().next() {
        Some(name) => wrong(format!("variant {name} should be gone")),
        None => Ok(()),
    }
}

/// The kind decides how a change is shown, and made-up renames are only counted,
/// so a wrong kind could hide a change that is in the list.
fn check_kind(old: &Circuit, new: &Circuit, change: &NetChange) -> Result<(), CompareError> {
    let same_pins = change.lost.is_empty() && change.gained.is_empty();
    let made_up = |c: &Circuit, name: &str| c.nets().get(name).is_some_and(|n| n.auto_named);
    let expected = match (&change.old, &change.new) {
        (None, Some(_)) if change.lost.is_empty() => Some(NetKind::Added),
        (Some(_), None) if change.gained.is_empty() => Some(NetKind::Removed),
        (Some(_), Some(_)) if !same_pins => Some(NetKind::Connections),
        (Some(o), Some(n)) if o != n && made_up(old, o) && made_up(new, n) => {
            Some(NetKind::AutoRenamed)
        }
        (Some(o), Some(n)) if o != n => Some(NetKind::Renamed),
        _ => None,
    };
    if expected != Some(change.kind) {
        let name = change.new.as_ref().or(change.old.as_ref());
        return wrong(format!(
            "net {} is listed as the wrong kind of change",
            name.map_or("", String::as_str)
        ));
    }
    Ok(())
}

/// A sheet rename stands for several renames on screen, so its count must match.
fn check_sheet_renames(nets: &NetChanges) -> Result<(), CompareError> {
    for sheet in &nets.sheet_renames {
        let count = nets
            .changes
            .iter()
            .filter(|c| c.kind == NetKind::Renamed)
            .filter_map(|c| Some((c.old.as_ref()?, c.new.as_ref()?)))
            .filter_map(|(o, n)| Some((o.strip_prefix(&sheet.old)?, n.strip_prefix(&sheet.new)?)))
            .filter(|(o, n)| o == n)
            .count();
        if count != sheet.nets {
            return wrong(format!(
                "sheet {} to {} is said to rename {} nets, but {count} match",
                sheet.old, sheet.new, sheet.nets
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{circuit, part, pins};
    use crate::NetKind;

    fn error(old: &Circuit, new: &Circuit, c: &Comparison) -> String {
        check(old, new, c).unwrap_err().to_string()
    }

    #[test]
    fn the_error_names_what_is_wrong() {
        let parts = || vec![part("R1", "a", "1k", 2), part("U4", "b", "X", 2)];
        let old = circuit(parts(), &[("A", "R1.1 U4.1"), ("B", "R1.2")]);
        let new = circuit(parts(), &[("A", "R1.1"), ("B", "R1.2 U4.1")]);
        let mut c = compare(&old, &new).unwrap();
        c.nets.changes[1].gained.clear();
        let got = error(&old, &new, &c);
        assert!(got.contains("net B") && got.contains("U4.1"), "{got}");
    }

    #[test]
    fn a_lost_pin_can_not_pass_as_a_made_up_rename() {
        // Made-up renames are only counted, so nothing else may use that kind.
        let parts = || vec![part("R1", "a", "1k", 2), part("U4", "b", "X", 2)];
        let old = circuit(parts(), &[("Net-(A)", "R1.1 U4.1"), ("CLK", "R1.2 U4.2")]);
        let new = circuit(parts(), &[("Net-(B)", "R1.1"), ("SCK", "R1.2 U4.2")]);
        let full = compare(&old, &new).unwrap();
        assert!(check(&old, &new, &full).is_ok());
        for i in 0..2 {
            let mut c = full.clone();
            c.nets.changes[i].kind = NetKind::AutoRenamed;
            assert!(error(&old, &new, &c).contains("kind"));
        }
    }

    #[test]
    fn a_sheet_rename_must_match_its_nets() {
        let parts = || vec![part("U4", "b", "X", 4)];
        let old = circuit(
            parts(),
            &[("/a/X", "U4.1"), ("/a/Y", "U4.2"), ("/a/Z", "U4.3")],
        );
        let new = circuit(
            parts(),
            &[("/b/X", "U4.1"), ("/b/Y", "U4.2"), ("/b/Z", "U4.3")],
        );
        let mut c = compare(&old, &new).unwrap();
        c.nets.sheet_renames[0].nets = 4;
        assert!(error(&old, &new, &c).contains("/a/"));
    }

    #[test]
    fn a_removed_part_must_leave_its_nets() {
        // R2 is removed and R1 takes its number. Saying that the wrong one of
        // the two left the net has to fail, though both are written R2.1.
        let old = circuit(
            vec![
                part("R1", "a", "1k", 1),
                part("R2", "b", "1k", 1),
                part("U1", "c", "X", 1),
            ],
            &[("A", "R1.1 R2.1 U1.1")],
        );
        let new = circuit(
            vec![part("R2", "a", "1k", 1), part("U1", "c", "X", 1)],
            &[("A", "R2.1 U1.1")],
        );
        let mut c = compare(&old, &new).unwrap();
        assert_eq!(c.nets.changes[0].lost, pins("R2.1"));
        c.nets.changes[0].from_removed_parts.clear();
        assert!(check(&old, &new, &c).is_err());
    }
}
