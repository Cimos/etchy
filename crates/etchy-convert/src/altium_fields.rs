//! The names of the fields that etchy makes for a part of an Altium design.
//!
//! A parameter in a design can have any name, also one of these. It must not take the
//! place of etchy's field, or a change of one of them would not be seen. So every name
//! that etchy makes comes from [`Made`], and every name that [`Made`] can give is
//! reserved, because both use the same table.

use etchy_circuit::{FIELD_FITTED, FIELD_FOOTPRINT, FIELD_ON_BOARD, FIELD_SYMBOL, FIELD_VALUE};

macro_rules! made {
    ($($(#[$about:meta])* $name:ident = $before:expr, $after:expr;)*) => {
        /// A kind of field that etchy makes: what is before and after the part of its
        /// name that comes from the design. With such a part there has to be something after
        /// it, or a name with ` (field)` could be made too.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Made { $($(#[$about])* $name),* }

        impl Made {
            /// Made from the same list, so none can be left out.
            pub const ALL: &'static [Self] = &[$(Self::$name),*];

            const fn around(self) -> (&'static str, &'static str) {
                match self { $(Self::$name => ($before, $after)),* }
            }
        }
    };
}

made! {
    Value = FIELD_VALUE, "";
    Footprint = FIELD_FOOTPRINT, "";
    Fitted = FIELD_FITTED, "";
    OnBoard = FIELD_ON_BOARD, "";
    Symbol = FIELD_SYMBOL, "";
    Units = "units", "";
    Description = "description", "";
    DesignItem = "design item", "";
    Library = "library", "";
    Kind = "kind", "";
    /// The parameter that the value follows. That one has no field of its own, so this is
    /// what shows that it is there.
    ValueFollows = "value follows", "";
    /// An entry of the `.Annotation` file that did not have its effect.
    AnnotationEntry = "annotation entry", "";
    /// What a variant fits instead of a part. Only the text is compared; what the other
    /// part is, etchy does not know.
    Alternate = "alternate part (as text)", "";
    VariationKind = "variation kind", "";
    /// A parameter without a name.
    NoName = "(no name)", "";
    /// An entry of a variant for a number that several parts share.
    EntryFor = "entry for ", " on the sheet";
    PinType = "pin ", " type";
    PinHidden = "pin ", " hidden";
    PinWritten = "pin ", " is written";
    PinPad = "pin ", " pad";
    PinDrawn = "pin ", " times";
}

impl Made {
    /// The name where nothing in it comes from the design.
    pub const fn name(self) -> &'static str {
        self.around().0
    }

    pub fn of(self, what: impl std::fmt::Display) -> String {
        let (before, after) = self.around();
        format!("{before}{what}{after}")
    }

    /// Whether this kind of field could have that name.
    fn could_be(self, name: &str) -> bool {
        let (before, after) = self.around();
        match before.ends_with(' ') {
            true => name.starts_with(before) && name.ends_with(after),
            false => name == before,
        }
    }
}

/// `MPN (copy 2)`, for the second parameter with that name.
pub(crate) fn copy_field(name: &str, copy: usize) -> String {
    format!("{} (copy {copy})", parameter_field(name))
}

/// Whether etchy makes such a name, or adds this ending to one.
fn is_reserved(name: &str) -> bool {
    let of_copy = name.ends_with(')') && name.contains(" (copy ");
    of_copy || crate::netlist::is_unit_field(name) || Made::ALL.iter().any(|m| m.could_be(name))
}

/// The name for a parameter of the design. `Comment` is what Altium shows as the value of
/// a part. One that has a name of etchy's gets an ending, as with KiCad, and one that has
/// that ending as well gets another.
pub(crate) fn parameter_field(name: &str) -> String {
    match name {
        "Comment" => return Made::Value.name().into(),
        "" => return Made::NoName.name().into(),
        _ => {}
    }
    let mut base = name;
    while let Some(shorter) = base.strip_suffix(" (field)") {
        base = shorter;
    }
    match is_reserved(base) {
        true => format!("{name} (field)"),
        false => name.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_users_parameter_never_replaces_etchys_field() {
        for made in Made::ALL {
            let (before, after) = made.around();
            assert_eq!(before.ends_with(' '), !after.is_empty(), "{made:?}");
            for name in [made.name().to_string(), made.of("x"), made.of("1 (field)")] {
                let is_made = made.could_be(&name);
                let field = parameter_field(&name);
                assert_eq!(field != name, is_made, "{made:?} {name}");
                assert!(
                    !Made::ALL.iter().any(|m| m.could_be(&field)) || !is_made,
                    "{field}"
                );
            }
        }
        for name in [
            "value (unit B)",
            "MPN (copy 2)",
            "value (field)",
            "pin 1 type",
        ] {
            assert_eq!(parameter_field(name), format!("{name} (field)"));
        }
        for name in [
            "Value",
            "MPN",
            "notes (field)",
            "Pin count",
            "entry",
            "pin",
            "pin 7",
        ] {
            assert_eq!(parameter_field(name), name);
        }
        assert_eq!(parameter_field("Comment"), FIELD_VALUE);
    }

    #[test]
    fn different_parameters_have_different_fields() {
        let names = [
            "value",
            "value (field)",
            "value (field) (field)",
            "Comment",
            "Value",
        ];
        let mut fields: Vec<String> = names.iter().map(|n| parameter_field(n)).collect();
        fields.sort();
        fields.dedup();
        assert_eq!(fields.len(), names.len());
    }
}
