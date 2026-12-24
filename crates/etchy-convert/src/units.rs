//! Completing KiCad's netlist from the sheet files.
//!
//! A part drawn as several symbols has fields and switches on each of them, and
//! they can disagree. KiCad's netlist gives one answer and says nothing about the
//! rest. It also leaves out "exclude from simulation", private fields and some of
//! what a variant changes. All of that is in the files, so it is taken from there.
//!
//! The rule for a part with several units: the plain field has one answer, and every
//! unit that says something else gets a field of its own, such as `value (unit B)`. A
//! unit that is not named has the plain answer, so no unit can change without the
//! part changing.

use std::collections::{BTreeMap, BTreeSet};

use etchy_circuit::{
    Circuit, Part, Variant, Warning, WarningKind, FIELD_FITTED, FIELD_ON_BOARD, FIELD_SYMBOL,
};

use crate::netlist::{field_name, is_unit_field, unit_field, Netlist};
use crate::sheets::{unit_letters, Settings, SheetTree, Unit, UnitVariant};
use crate::variables::{Filled, Variables};
use crate::ConvertError;

pub(crate) type Fields = BTreeMap<String, String>;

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
#[derive(Clone, Default)]
pub(crate) struct Said {
    pub fields: Fields,
    /// Fields with text variables that could not be filled in for certain.
    pub open: BTreeSet<String>,
}

impl Said {
    fn add(&mut self, name: String, filled: Filled) {
        if filled.certain {
            self.open.remove(&name);
        } else {
            self.open.insert(name.clone());
        }
        self.fields.insert(name, filled.text);
    }
}

fn said_by(unit: &Unit, variables: &Variables) -> Result<Said, ConvertError> {
    let fill = |text: &str| variables.fill(text, &unit.fields, &unit.scope);
    let mut said = Said::default();
    for (name, text) in &unit.fields {
        said.add(field_name(name), fill(text)?);
    }
    for (name, texts) in &unit.repeated {
        for (n, text) in (1..).zip(texts) {
            said.add(format!("{} (copy {n})", field_name(name)), fill(text)?);
        }
    }
    said.fields.extend(switch_fields(&unit.settings));
    said.fields.insert(FIELD_SYMBOL.into(), unit.symbol.clone());
    Ok(said)
}

fn switch_fields(settings: &Settings) -> impl Iterator<Item = (String, String)> {
    let word = |on: bool| if on { "yes" } else { "no" }.to_string();
    switches(settings)
        .into_iter()
        .map(move |(n, on)| (n.to_string(), word(on)))
}

/// The same for one variant: what the variant says, then what the design says.
fn said_in_variant(
    unit: &Unit,
    base: &Said,
    variant: &UnitVariant,
    variables: &Variables,
) -> Result<Said, ConvertError> {
    let mut own = unit.fields.clone();
    own.extend(variant.fields.clone());
    let mut said = base.clone();
    for (name, text) in &variant.fields {
        said.add(field_name(name), variables.fill(text, &own, &unit.scope)?);
    }
    said.fields.extend(switch_fields(&variant.settings));
    Ok(said)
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

    let variables = Variables::new(&tree.variables);
    for (designator, units) in &tree.units {
        let Some(part) = parts.get_mut(designator) else {
            continue;
        };
        let mut said: BTreeMap<u64, Said> = BTreeMap::new();
        for (n, unit) in units {
            said.insert(*n, said_by(unit, &variables)?);
        }
        let done = complete_part(part, &said);
        let mut disagree: Vec<String> = done.disagree.into_iter().collect();
        let mut open = done.open;
        // Adding a unit whose pins are not connected changes nothing else.
        let letters: Vec<String> = units.keys().map(|n| unit_letters(*n)).collect();
        part.fields.insert("units".into(), letters.join(", "));
        let repeated: BTreeSet<&str> = units
            .values()
            .flat_map(|u| u.repeated.iter().map(|(name, _)| name.as_str()))
            .collect();
        if !repeated.is_empty() {
            // KiCad 9 gives the last of them and KiCad 10 the first.
            for name in &repeated {
                let field = field_name(name);
                let mut firsts = said
                    .values()
                    .map(|s| s.fields.get(&format!("{field} (copy 1)")));
                if let Some(Some(first)) = firsts.find(Option::is_some) {
                    part.fields.insert(field.clone(), first.clone());
                }
                // With one unit the plain field is the first copy, so that one would be
                // listed twice. If it is left out and there is a second one, it is the
                // same as the plain field, so nothing is lost.
                let copy = format!("{field} (copy 1)");
                if units.len() == 1 && part.fields.get(&copy) == part.fields.get(&field) {
                    part.fields.remove(&copy);
                    if open.remove(&copy) {
                        open.insert(field);
                    }
                }
            }
            let names: Vec<&str> = repeated.into_iter().collect();
            let text = format!(
                "{designator} has more than one field named {}; each is compared",
                names.join(", ")
            );
            warnings.push(Warning::new(WarningKind::RepeatedField, designator, text));
        }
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
            let mut in_variant = BTreeMap::new();
            for (n, unit) in units {
                let says = match unit.variants.get(name) {
                    Some(variant) => said_in_variant(unit, &said[n], variant, &variables)?,
                    None => said[n].clone(),
                };
                in_variant.insert(*n, says);
            }
            let (given, more) = complete_variant(part, &said, &in_variant, given);
            open.extend(
                more.into_iter()
                    .map(|field| format!("{field} in variant {name}")),
            );
            let new = |field: &String| is_unit_field(field) && !part.fields.contains_key(field);
            if given.keys().any(new) {
                disagree.push(format!("variant {name}"));
            }
            variant.insert(designator.clone(), given);
        }
        if !open.is_empty() {
            let names: Vec<&str> = open.iter().map(String::as_str).collect();
            let text = format!(
                "{designator} has text variables that etchy can't fill in for certain, in {}; the \
                 text is compared as written, with what it uses",
                names.join(", ")
            );
            warnings.push(Warning::new(WarningKind::TextVariables, designator, text));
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

#[derive(Default)]
pub(crate) struct Done {
    /// Names that the units do not agree on.
    pub disagree: BTreeSet<String>,
    /// Names where text that could not be filled in is now part of the result.
    pub open: BTreeSet<String>,
}

/// The text that the plain field gets where units differ. KiCad's own answer comes
/// from any of them, and from another one after a change, which would look like
/// several changes. So it is that of the first unit, if there is no doubt that
/// KiCad's answer is one of theirs. A switch can also come from a rule area, so
/// there KiCad's answer stays.
fn plain_answer(name: &str, said: &BTreeMap<u64, Said>, kicad: &str) -> String {
    let certain = said.values().all(|s| !s.open.contains(name));
    let known = said.values().any(|s| same(get(&s.fields, name), kicad));
    match said.values().next() {
        Some(first) if usual(name).is_empty() && certain && known => {
            get(&first.fields, name).to_string()
        }
        _ => kicad.to_string(),
    }
}

pub(crate) fn complete_part(part: &mut Part, said: &BTreeMap<u64, Said>) -> Done {
    let mut done = Done::default();
    let names: BTreeSet<&String> = said.values().flat_map(|s| s.fields.keys()).collect();
    for name in names {
        let Some(first) = said.values().next().map(|s| get(&s.fields, name)) else {
            continue;
        };
        if all_same(said.values().map(|s| get(&s.fields, name))) {
            let is_switch = !usual(name).is_empty();
            match part.fields.get(name) {
                None if !is_switch || first != usual(name) => {
                    if said.values().any(|s| s.open.contains(name)) {
                        done.open.insert(name.clone());
                    }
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
        done.disagree.insert(name.clone());
        let answer = plain_answer(name, said, get(&part.fields, name));
        if answer != get(&part.fields, name) {
            part.fields.insert(name.clone(), answer.clone());
        }
        // Only if no unit has KiCad's exact text has KiCad changed it.
        let exact = said.values().any(|s| get(&s.fields, name) == answer);
        for (unit, says) in said {
            let text = get(&says.fields, name);
            if text != answer && (exact || !same(text, &answer)) {
                let field = unit_field(name, &unit_letters(*unit));
                if says.open.contains(name) {
                    done.open.insert(field.clone());
                }
                part.fields.insert(field, text.into());
            }
        }
    }
    done
}

/// `given` is what KiCad's netlist lists for this variant of the part. Returns it
/// complete, with the names whose text could not be filled in.
pub(crate) fn complete_variant(
    part: &Part,
    said: &BTreeMap<u64, Said>,
    in_variant: &BTreeMap<u64, Said>,
    mut given: Fields,
) -> (Fields, BTreeSet<String>) {
    let mut open = BTreeSet::new();
    let names: BTreeSet<&String> = in_variant.values().flat_map(|s| s.fields.keys()).collect();
    for field in names {
        let differs = |(n, says): (&u64, &Said)| {
            said.get(n).map(|s| get(&s.fields, field)) != Some(get(&says.fields, field))
        };
        if !in_variant.iter().any(differs) {
            continue;
        }
        if let (1, Some(says)) = (in_variant.len(), in_variant.values().next()) {
            if !given.contains_key(field) {
                given.insert(field.clone(), get(&says.fields, field).into());
                open.extend(says.open.get(field).cloned());
            }
            continue;
        }
        let kicad = match given.get(field) {
            Some(text) => text.clone(),
            None => get(&part.fields, field).to_string(),
        };
        let answer = plain_answer(field, in_variant, &kicad);
        if given.contains_key(field) || answer != kicad {
            given.insert(field.clone(), answer.clone());
        }
        let exact = in_variant.values().any(|s| get(&s.fields, field) == answer);
        for (unit, says) in in_variant {
            let key = unit_field(field, &unit_letters(*unit));
            let text = get(&says.fields, field);
            // A unit with an entry in the base design needs one here too, or it
            // would seem to keep that one.
            let differs = text != answer && (exact || !same(text, &answer));
            if part.fields.contains_key(&key) || differs {
                if says.open.contains(field) {
                    open.insert(key.clone());
                }
                given.insert(key, text.into());
            }
        }
    }
    (given, open)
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
        let project = text(&[("RV", "filled in")]);
        let variables = Variables::new(&project);
        let say = |u: &Unit| said_by(u, &variables).unwrap();
        let said: BTreeMap<u64, Said> = units.iter().map(|(n, u)| (*n, say(u))).collect();
        let in_variant = units
            .iter()
            .map(|(n, u)| match u.variants.get("V") {
                Some(v) => (*n, said_in_variant(u, &said[n], v, &variables).unwrap()),
                None => (*n, said[n].clone()),
            })
            .collect();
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
        let variant = complete_variant(&part, &said, &in_variant, text(variant)).0;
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
        // The plain field is the first unit's either way.
        let got = completed(&[(FIELD_VALUE, "Y"), ("MPN", "Z")], &[], &units).0;
        let expected = [
            ("value", "X"),
            ("value (unit B)", "Y"),
            ("MPN", ""),
            ("MPN (unit B)", "Z"),
        ];
        assert_eq!(got, fields(&expected));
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
    fn text_variables_are_filled_in() {
        // A private field, which KiCad leaves out.
        let one = [unit(&[("Note", "${RV}!")])];
        assert_eq!(
            completed(&[], &[], &one).0,
            fields(&[("Note", "filled in!")])
        );
        // Two units that say the same in different ways agree until it changes.
        let kicad = [(FIELD_VALUE, "filled in")];
        let same = [unit(&[("Value", "filled in")]), unit(&[("Value", "${RV}")])];
        assert!(completed(&kicad, &[], &same).0.is_empty());
        let differ = [unit(&[("Value", "was")]), unit(&[("Value", "${RV}")])];
        let got = completed(&[(FIELD_VALUE, "was")], &[], &differ).0;
        assert_eq!(got, fields(&[("value (unit B)", "filled in")]));
        let units = [
            unit(&[]),
            with_variant(unit(&[]), true, &[("MPN", "${RV}")]),
        ];
        assert_eq!(
            completed(&[], &[], &units).1,
            fields(&[("MPN (unit B)", "filled in")])
        );
        // What can't be filled in for certain is written out with what it uses.
        let own = [unit(&[("Note", "${MPN} ${RV}"), ("MPN", "Z")])];
        let got = completed(&[("MPN", "Z")], &[], &own).0;
        assert_eq!(
            got,
            fields(&[("Note", "${MPN} ${RV} [MPN=Z, RV=filled in]")])
        );
    }

    #[test]
    fn repeated_fields_are_all_kept() {
        let mut twice = unit(&[("MPN", "2")]);
        twice.repeated = vec![("MPN".into(), vec!["1".into(), "2".into()])];
        let got = completed(&[("MPN", "2")], &[], &[twice]).0;
        assert_eq!(got, fields(&[("MPN (copy 1)", "1"), ("MPN (copy 2)", "2")]));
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
