//! Completing KiCad's netlist from the sheet files.
//!
//! A part drawn as several symbols has fields and switches on each of them, and
//! they can disagree. KiCad's netlist gives one answer and says nothing about the
//! rest. It also leaves out "exclude from simulation", private fields and some of
//! what a variant changes. All of that is in the files, so it is taken from there.
//!
//! The rule for a part with several units: the plain field is what KiCad says, and
//! every unit that has something else gets a field of its own, such as
//! `value (unit B)`. A unit that is not named has what KiCad says, so no unit can
//! change without the part changing.

use std::collections::{BTreeMap, BTreeSet};

use etchy_circuit::{
    Circuit, Part, Variant, Warning, WarningKind, FIELD_FITTED, FIELD_ON_BOARD, FIELD_SYMBOL,
};

use crate::netlist::{field_name, is_unit_field, unit_field, Netlist};
use crate::sheets::{unit_letters, Settings, SheetTree, Unit, UnitVariant};
use crate::ConvertError;

type Fields = BTreeMap<String, String>;

/// The switches under etchy's names, each `yes` or `no`.
fn switches(s: &Settings) -> [(&'static str, bool); 5] {
    [
        (FIELD_FITTED, s.fitted),
        (FIELD_ON_BOARD, s.on_board),
        ("exclude from bom", !s.in_bom),
        ("exclude from sim", !s.in_sim),
        ("exclude from pos files", !s.in_pos_files),
    ]
}

/// What a part has if nothing is said: fitted, on the board, excluded from nothing.
fn usual(name: &str) -> &'static str {
    if switches(&Settings::default()).contains(&(name, true)) {
        "yes"
    } else if switches(&Settings::default()).contains(&(name, false)) {
        "no"
    } else {
        ""
    }
}

/// Everything one symbol says, under etchy's names.
fn said_by(unit: &Unit) -> Fields {
    let fields = unit.fields.iter();
    let mut said: Fields = fields
        .map(|(n, text)| (field_name(n), text.clone()))
        .collect();
    said.extend(switch_fields(&unit.settings));
    said.insert(FIELD_SYMBOL.into(), unit.symbol.clone());
    said
}

fn switch_fields(settings: &Settings) -> impl Iterator<Item = (String, String)> {
    let word = |on: bool| if on { "yes" } else { "no" }.to_string();
    switches(settings)
        .into_iter()
        .map(move |(n, on)| (n.to_string(), word(on)))
}

/// The same for one variant: what the variant says, then what the design says.
fn said_in_variant(base: &Fields, variant: &UnitVariant) -> Fields {
    let mut said = base.clone();
    for (name, text) in &variant.fields {
        said.insert(field_name(name), text.clone());
    }
    said.extend(switch_fields(&variant.settings));
    said
}

fn get<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields.get(name).map_or(usual(name), String::as_str)
}

/// KiCad drops spaces at the end of a value, and reads `~` as empty.
fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        if s == "~" {
            String::new()
        } else {
            s.trim_end().to_string()
        }
    };
    plain(a) == plain(b)
}

/// Whether every unit says the same about one name. `~` is KiCad's own sign for
/// an empty field.
fn all_same<'a>(said: impl Iterator<Item = &'a str>) -> bool {
    let mut said = said.map(|text| if text == "~" { "" } else { text });
    let first = said.next();
    first.is_none_or(|first| said.all(|other| first == other))
}

/// Completes the parts and variants of a netlist from the files, and warns about
/// what can't be compared.
pub(crate) fn complete(
    netlist: Netlist,
    tree: &SheetTree,
) -> Result<(Circuit, Vec<Warning>), ConvertError> {
    let mut warnings = netlist.warnings;
    let mut parts: BTreeMap<String, Part> = netlist.circuit.parts().clone();
    let mut variants = netlist.circuit.variants().clone();
    for name in &tree.variants {
        variants.entry(name.clone()).or_default();
    }

    for (designator, units) in &tree.units {
        let Some(part) = parts.get_mut(designator) else {
            continue;
        };
        let said: BTreeMap<u64, Fields> = units.iter().map(|(n, u)| (*n, said_by(u))).collect();
        let mut disagree: Vec<String> = complete_part(part, &said).into_iter().collect();
        let listed_on = netlist.parts_per_sheet.iter();
        let listed_on = listed_on
            .filter(|(_, parts)| parts.contains(designator))
            .map(|(sheet, _)| sheet)
            .next();
        for (n, unit) in units {
            // KiCad looks at the areas around the units on the listed sheet only.
            if unit.near_rule_area && Some(&unit.sheet) != listed_on {
                let name = format!("{designator} unit {}", unit_letters(*n));
                let text = format!(
                    "{name} is on a sheet with a rule area that leaves parts out, and KiCad's \
                     netlist does not say whether it is inside"
                );
                warnings.push(Warning::new(WarningKind::NotCompared, name, text));
            }
        }

        let names: BTreeSet<&String> = units.values().flat_map(|u| u.variants.keys()).collect();
        for name in names {
            let variant: &mut Variant = variants.entry(name.clone()).or_default();
            let given = variant.remove(designator).unwrap_or_default();
            let given = complete_variant(part, units, &said, name, given);
            let new = |field: &String| is_unit_field(field) && !part.fields.contains_key(field);
            if given.keys().any(new) {
                disagree.push(format!("variant {name}"));
            }
            variant.insert(designator.clone(), given);
        }
        if !disagree.is_empty() {
            let text = format!(
                "the units of {designator} do not agree on: {}; KiCad's netlist gives one of \
                 them, and etchy compares each",
                disagree.join(", ")
            );
            warnings.push(Warning::new(WarningKind::UnitsDisagree, designator, text));
        }
    }
    for (part, sheet) in &tree.hidden_parts {
        if !parts.contains_key(part) {
            let text = format!(
                "part {part} on {sheet} is not compared: KiCad leaves out parts whose number \
                 starts with #"
            );
            warnings.push(Warning::new(WarningKind::NotCompared, part, text));
        }
    }

    let nets = netlist.circuit.nets().values().cloned().collect();
    let circuit = Circuit::new(parts.into_values().collect(), nets)?.with_variants(variants)?;
    Ok((circuit, warnings))
}

/// Returns the names that the units do not agree on.
fn complete_part(part: &mut Part, said: &BTreeMap<u64, Fields>) -> BTreeSet<String> {
    let mut disagree = BTreeSet::new();
    let names: BTreeSet<&String> = said.values().flat_map(BTreeMap::keys).collect();
    for name in names {
        let Some(first) = said.values().next().map(|s| get(s, name)) else {
            continue;
        };
        if all_same(said.values().map(|s| get(s, name))) {
            let is_switch = !usual(name).is_empty();
            match part.fields.get(name) {
                None if !is_switch || first != usual(name) => {
                    part.fields.insert(name.clone(), first.into());
                }
                // Only a switch that is set where KiCad says it is not. The other
                // way round it can be a rule area.
                Some(now) if is_switch && now == usual(name) && first != now => {
                    part.fields.insert(name.clone(), first.into());
                }
                // The spaces at the end that KiCad 10 drops.
                Some(now) if !is_switch && now != first && now.trim_end() == first.trim_end() => {
                    part.fields.insert(name.clone(), first.into());
                }
                _ => {}
            }
            continue;
        }
        disagree.insert(name.clone());
        let kicad = get(&part.fields, name).to_string();
        // Only if no unit has KiCad's exact text has KiCad changed it.
        let exact = said.values().any(|s| get(s, name) == kicad);
        for (unit, says) in said {
            let text = get(says, name);
            if text != kicad && (exact || !same(text, &kicad)) {
                let field = unit_field(name, &unit_letters(*unit));
                part.fields.insert(field, text.into());
            }
        }
    }
    disagree
}

/// `given` is what KiCad's netlist lists for this variant of the part.
fn complete_variant(
    part: &Part,
    units: &BTreeMap<u64, Unit>,
    said: &BTreeMap<u64, Fields>,
    name: &str,
    mut given: Fields,
) -> Fields {
    let in_variant: BTreeMap<u64, Fields> = units
        .iter()
        .map(|(n, unit)| {
            let says = match unit.variants.get(name) {
                Some(variant) => said_in_variant(&said[n], variant),
                None => said[n].clone(),
            };
            (*n, says)
        })
        .collect();
    let names: BTreeSet<&String> = in_variant.values().flat_map(BTreeMap::keys).collect();
    for field in names {
        let changed = |n: &u64| get(&in_variant[n], field) != get(&said[n], field);
        if !units.keys().any(changed) {
            continue;
        }
        if units.len() == 1 {
            let text = get(&in_variant[units.keys().next().unwrap_or(&1)], field);
            given.entry(field.clone()).or_insert_with(|| text.into());
            continue;
        }
        let kicad = match given.get(field) {
            Some(text) => text.clone(),
            None => get(&part.fields, field).to_string(),
        };
        let exact = in_variant.values().any(|s| get(s, field) == kicad);
        for (unit, says) in &in_variant {
            let key = unit_field(field, &unit_letters(*unit));
            let text = get(says, field);
            // A unit with an entry in the base design needs one here too, or it
            // would seem to keep that one.
            let differs = text != kicad && (exact || !same(text, &kicad));
            if part.fields.contains_key(&key) || differs {
                given.insert(key, text.into());
            }
        }
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;
    use etchy_circuit::FIELD_VALUE;

    fn unit(fields: &[(&str, &str)]) -> Unit {
        Unit {
            fields: fields
                .iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect(),
            symbol: "L:X".into(),
            sheet: "/".into(),
            ..Unit::default()
        }
    }

    fn with_variant(mut unit: Unit, fitted: bool, fields: &[(&str, &str)]) -> Unit {
        let variant = UnitVariant {
            fields: fields
                .iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect(),
            settings: Settings {
                fitted,
                ..unit.settings
            },
        };
        unit.variants.insert("V".into(), variant);
        unit
    }

    /// The part as KiCad gives it, and its variant V.
    fn completed(
        kicad: &[(&str, &str)],
        variant: &[(&str, &str)],
        units: &[Unit],
    ) -> (Fields, Fields) {
        let text = |f: &[(&str, &str)]| -> Fields {
            f.iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect()
        };
        let units: BTreeMap<u64, Unit> = (1..).zip(units.iter().cloned()).collect();
        let said = units.iter().map(|(n, u)| (*n, said_by(u))).collect();
        let mut part = Part {
            designator: "U1".into(),
            fields: text(&[
                (FIELD_FITTED, "yes"),
                (FIELD_ON_BOARD, "yes"),
                (FIELD_SYMBOL, "L:X"),
            ]),
            ..Part::default()
        };
        part.fields.extend(text(kicad));
        let before = part.fields.clone();
        complete_part(&mut part, &said);
        let variant = complete_variant(&part, &units, &said, "V", text(variant));
        part.fields
            .retain(|name, text| before.get(name) != Some(text));
        (part.fields, variant)
    }

    fn fields(f: &[(&str, &str)]) -> Fields {
        f.iter()
            .map(|(n, t)| (n.to_string(), t.to_string()))
            .collect()
    }

    #[test]
    fn a_unit_that_differs_from_kicads_answer_is_named() {
        let (a, b) = (
            unit(&[("Value", "X")]),
            unit(&[("Value", "Y"), ("MPN", "Z")]),
        );
        let units = [a, b];
        // Whichever unit KiCad picks, both answers are there.
        let got = completed(&[(FIELD_VALUE, "X")], &[], &units).0;
        assert_eq!(
            got,
            fields(&[("value (unit B)", "Y"), ("MPN (unit B)", "Z")])
        );
        let got = completed(&[(FIELD_VALUE, "Y"), ("MPN", "Z")], &[], &units).0;
        assert_eq!(
            got,
            fields(&[("value (unit A)", "X"), ("MPN (unit A)", "")])
        );
        // Units that say the same add nothing, even where KiCad fills in a variable.
        let same = [unit(&[("Value", "${X}")]), unit(&[("Value", "${X}")])];
        assert!(completed(&[(FIELD_VALUE, "filled in")], &[], &same)
            .0
            .is_empty());
    }

    #[test]
    fn a_space_at_the_end_of_one_unit_is_kept() {
        let units = [unit(&[("Value", "X")]), unit(&[("Value", "X ")])];
        let got = completed(&[(FIELD_VALUE, "X")], &[], &units).0;
        assert_eq!(got, fields(&[("value (unit B)", "X ")]));
        // If both have it, KiCad 10 trims it and the part gets it back.
        let units = [unit(&[("Value", "X ")]), unit(&[("Value", "X ")])];
        let got = completed(&[(FIELD_VALUE, "X")], &[], &units).0;
        assert_eq!(got, fields(&[(FIELD_VALUE, "X ")]));
    }

    #[test]
    fn switches_of_each_unit_are_kept() {
        let mut b = unit(&[]);
        b.settings.fitted = false;
        b.settings.in_sim = false;
        let got = completed(&[], &[], &[unit(&[]), b.clone()]).0;
        let expected = [
            ("fitted (unit B)", "no"),
            ("exclude from sim (unit B)", "yes"),
        ];
        assert_eq!(got, fields(&expected));
        // KiCad takes "not fitted" from any unit on the same sheet.
        let got = completed(&[(FIELD_FITTED, "no")], &[], &[unit(&[]), b.clone()]).0;
        assert_eq!(got["fitted (unit A)"], "yes");
        // KiCad never says that a part is left out of simulation.
        let got = completed(&[(FIELD_FITTED, "no")], &[], &[b.clone()]).0;
        assert_eq!(got, fields(&[("exclude from sim", "yes")]));
        // A rule area can set a switch that the symbol does not.
        assert!(completed(&[(FIELD_FITTED, "no")], &[], &[unit(&[])])
            .0
            .is_empty());
    }

    #[test]
    fn what_kicad_leaves_out_or_trims_is_put_back() {
        let one = [unit(&[("Private", "p"), ("Value", "1k ")])];
        let got = completed(&[(FIELD_VALUE, "1k")], &[], &one).0;
        assert_eq!(got, fields(&[("Private", "p"), (FIELD_VALUE, "1k ")]));
    }

    #[test]
    fn a_variant_of_one_unit_is_kept() {
        let plain = || unit(&[("Value", "X")]);
        let kicad = [(FIELD_VALUE, "X")];
        // Only unit B has the variant, and KiCad lists nothing.
        let units = [plain(), with_variant(plain(), false, &[("Value", "Y")])];
        let expected = fields(&[("value (unit B)", "Y"), ("fitted (unit B)", "no")]);
        assert_eq!(completed(&kicad, &[], &units).1, expected);
        // Both have one and KiCad gives that of unit A.
        let units = [
            with_variant(plain(), true, &[("Value", "1")]),
            with_variant(plain(), true, &[("Value", "2")]),
        ];
        let got = completed(&kicad, &[(FIELD_VALUE, "1")], &units).1;
        assert_eq!(got, fields(&[(FIELD_VALUE, "1"), ("value (unit B)", "2")]));
        // A single symbol gets what KiCad left out.
        let units = [with_variant(plain(), false, &[("Private", "p")])];
        let expected = fields(&[(FIELD_FITTED, "no"), ("Private", "p")]);
        assert_eq!(completed(&kicad, &[], &units).1, expected);
    }

    #[test]
    fn a_unit_that_differs_in_the_base_and_not_in_the_variant_is_told_apart() {
        let (a, b) = (unit(&[("Value", "X")]), unit(&[("Value", "Y")]));
        let units = [a, with_variant(b, true, &[("Value", "X")])];
        let (base, variant) = completed(&[(FIELD_VALUE, "X")], &[], &units);
        assert_eq!(base, fields(&[("value (unit B)", "Y")]));
        assert_eq!(variant, fields(&[("value (unit B)", "X")]));
    }
}
