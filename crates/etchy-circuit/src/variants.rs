//! Comparing design variants by name.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::Variant;
use crate::parts::PartMatch;
use crate::Circuit;

/// One change to a variant. `designator` is the new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VariantChange {
    /// What the new variant changes is listed as `Field` entries.
    Added { variant: String },
    /// Everything the variant changed went with it.
    Removed { variant: String },
    /// `None` means the variant leaves the field as it is in the base design.
    /// What a variant said about a removed part goes with the part and is not
    /// listed.
    Field {
        variant: String,
        designator: String,
        field: String,
        old: Option<String>,
        new: Option<String>,
    },
}

/// Compares what each variant changes from its own base design.
pub fn variant_changes(old: &Circuit, new: &Circuit, m: &PartMatch) -> Vec<VariantChange> {
    let nothing = Variant::new();
    let mut changes = Vec::new();
    let names: BTreeSet<&String> = old.variants().keys().chain(new.variants().keys()).collect();
    for name in names {
        let variant = name.clone();
        let (o, n) = (old.variants().get(name), new.variants().get(name));
        if n.is_none() {
            changes.push(VariantChange::Removed { variant });
            continue;
        }
        if o.is_none() {
            changes.push(VariantChange::Added { variant });
        }
        let (o, n) = (o.unwrap_or(&nothing), n.unwrap_or(&nothing));
        let kept = m.pairs.iter().map(|(o, n)| (Some(o), n));
        let parts: BTreeMap<_, _> = kept
            .chain(m.added.iter().map(|n| (None, n)))
            .map(|(old_name, new_name)| (new_name, old_name))
            .collect();
        for (new_name, old_name) in parts {
            let empty = BTreeMap::new();
            let before = old_name.and_then(|p| o.get(p)).unwrap_or(&empty);
            let after = n.get(new_name).unwrap_or(&empty);
            let fields: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
            for field in fields {
                if before.get(field) != after.get(field) {
                    changes.push(VariantChange::Field {
                        variant: name.clone(),
                        designator: new_name.clone(),
                        field: field.clone(),
                        old: before.get(field).cloned(),
                        new: after.get(field).cloned(),
                    });
                }
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::match_parts;
    use crate::testing::{circuit, part};
    use crate::{Part, FIELD_FITTED, FIELD_VALUE};

    fn parts() -> Vec<Part> {
        vec![part("R1", "a", "1k", 2), part("R2", "b", "2k", 2)]
    }

    /// Entries are written `("Lite", "R1", "value", "4k7")`. An empty part gives
    /// a variant that changes nothing.
    fn with(parts: Vec<Part>, entries: &[(&str, &str, &str, &str)]) -> Circuit {
        let mut variants: BTreeMap<String, Variant> = BTreeMap::new();
        for (variant, part, field, value) in entries {
            let variant = variants.entry(variant.to_string()).or_default();
            if !part.is_empty() {
                let fields = variant.entry(part.to_string()).or_default();
                fields.insert(field.to_string(), value.to_string());
            }
        }
        circuit(parts, &[]).with_variants(variants).unwrap()
    }

    fn compare(old: &Circuit, new: &Circuit) -> Vec<VariantChange> {
        variant_changes(old, new, &match_parts(old, new))
    }

    fn field(variant: &str, part: &str, old: Option<&str>, new: Option<&str>) -> VariantChange {
        VariantChange::Field {
            variant: variant.into(),
            designator: part.into(),
            field: FIELD_VALUE.into(),
            old: old.map(String::from),
            new: new.map(String::from),
        }
    }

    #[test]
    fn variants_are_compared_by_name() {
        let old = with(
            parts(),
            &[
                ("Lite", "R1", FIELD_VALUE, "4k7"),
                ("Lite", "R2", FIELD_VALUE, "3k"),
                ("Gone", "R1", FIELD_VALUE, "9k"),
            ],
        );
        let new = with(
            parts(),
            &[
                ("Lite", "R1", FIELD_VALUE, "5k"),
                ("Pro", "R1", FIELD_VALUE, "9k"),
                ("Empty", "", "", ""),
            ],
        );
        assert_eq!(
            compare(&old, &new),
            [
                VariantChange::Added {
                    variant: "Empty".into()
                },
                VariantChange::Removed {
                    variant: "Gone".into()
                },
                field("Lite", "R1", Some("4k7"), Some("5k")),
                field("Lite", "R2", Some("3k"), None),
                VariantChange::Added {
                    variant: "Pro".into()
                },
                field("Pro", "R1", None, Some("9k")),
            ]
        );
        assert!(compare(&old, &old).is_empty());
    }

    #[test]
    fn a_renumbered_part_keeps_its_variants() {
        let old = with(parts(), &[("Lite", "R1", FIELD_VALUE, "4k7")]);
        let mut renumbered = parts();
        renumbered[0].designator = "R7".into();
        let new = with(renumbered.clone(), &[("Lite", "R7", FIELD_VALUE, "4k7")]);
        assert!(compare(&old, &new).is_empty());
        let lost = with(renumbered, &[("Lite", "", "", "")]);
        assert_eq!(
            compare(&old, &lost),
            [field("Lite", "R7", Some("4k7"), None)]
        );
    }

    #[test]
    fn a_removed_part_takes_its_variants_with_it() {
        let old = with(parts(), &[("Lite", "R2", FIELD_FITTED, "no")]);
        let new = with(vec![parts().remove(0)], &[("Lite", "", "", "")]);
        assert!(compare(&old, &new).is_empty());
    }

    #[test]
    fn only_differences_from_the_base_are_kept() {
        let c = with(
            parts(),
            &[
                ("Lite", "R1", FIELD_VALUE, "1k"),
                ("Lite", "R2", FIELD_VALUE, "1k"),
                ("Lite", "R2", "MPN", ""),
            ],
        );
        let lite = &c.variants()["Lite"];
        assert!(!lite.contains_key("R1"));
        // A field the base does not have is a difference even when empty.
        assert_eq!(lite["R2"].len(), 2);
    }

    #[test]
    fn a_variant_of_an_unknown_part_is_an_error() {
        let variant = Variant::from([("R9".to_string(), BTreeMap::new())]);
        let got = circuit(parts(), &[]).with_variants([("Lite".to_string(), variant)].into());
        let e = got.unwrap_err().to_string();
        assert!(e.contains("Lite") && e.contains("R9"), "{e}");
    }
}
