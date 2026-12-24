//! Warnings about one revision, and how repeated ones are shown on one line.

use std::collections::BTreeMap;

use serde::Serialize;

/// How many names a grouped line gives.
const NAMES_SHOWN: usize = 3;

/// What a warning is about. Warnings of one kind are shown together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// The design tool's version is not one that etchy is tested with.
    UntestedVersion,
    /// A pin is on more than one net.
    PinOnSeveralNets,
    /// A net is named as unconnected but has several pins.
    UnconnectedNetWithPins,
    /// The units of one part have different fields or settings.
    UnitsDisagree,
    /// A symbol has several fields with one name.
    RepeatedField,
    /// Text whose variables could not be filled in for certain.
    TextVariables,
    /// Several symbols have the id that should tell them apart.
    RepeatedId,
    /// A sheet entry or a port has nothing to connect to on the other sheet.
    LeadsNowhere,
    /// Something is in the design that is not in the comparison.
    NotCompared,
    /// The file is a sheet of a larger schematic.
    PartOfLargerSchematic,
    /// Something the design tool itself said.
    ToolMessage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub kind: WarningKind,
    /// The part, pin or net it is about, or the tool's own message.
    pub name: String,
    /// The whole warning.
    pub text: String,
}

impl Warning {
    pub fn new(kind: WarningKind, name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
            text: text.into(),
        }
    }
}

/// One line for each kind. A kind with one warning gives its whole text. With
/// more, the line has their number and the first few names. The JSON report
/// always has every warning in full.
pub fn grouped(warnings: &[Warning]) -> Vec<String> {
    let mut kinds: BTreeMap<WarningKind, Vec<&Warning>> = BTreeMap::new();
    for warning in warnings {
        kinds.entry(warning.kind).or_default().push(warning);
    }
    let line = |(kind, all): (WarningKind, Vec<&Warning>)| {
        if let [one] = all[..] {
            return one.text.clone();
        }
        let what = match kind {
            WarningKind::UntestedVersion => "messages about the tool's version",
            WarningKind::PinOnSeveralNets => "pins are on more than one net",
            WarningKind::UnconnectedNetWithPins => {
                "nets are named as unconnected but have several pins"
            }
            WarningKind::UnitsDisagree => {
                "parts have units that do not agree on their fields or settings, \
                 and each unit is compared"
            }
            WarningKind::RepeatedField => {
                "parts have several fields with one name, and each is compared"
            }
            WarningKind::TextVariables => {
                "parts have text variables that could not be filled in for certain, so the text \
                 is compared as written, with what it uses"
            }
            WarningKind::RepeatedId => {
                "ids are used by several symbols, which are matched by their number instead"
            }
            WarningKind::LeadsNowhere => "sheet entries or ports lead nowhere",
            WarningKind::NotCompared => "parts or units are not fully compared",
            WarningKind::PartOfLargerSchematic => "files belong to a larger schematic",
            WarningKind::ToolMessage => "messages from the design tool",
        };
        let names: Vec<&str> = all
            .iter()
            .take(NAMES_SHOWN)
            .map(|w| w.name.as_str())
            .collect();
        let more = match all.len() - names.len() {
            0 => String::new(),
            n => format!(" and {n} more (all of them are in the JSON report)"),
        };
        format!("{} {what}: {}{more}", all.len(), names.join(", "))
    };
    kinds.into_iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_warnings_share_a_line() {
        let pin = |n: usize| {
            let name = format!("J{n}.1");
            let text = format!("pin {name} is on 2 nets: A, B");
            Warning::new(WarningKind::PinOnSeveralNets, name, text)
        };
        let version = Warning::new(WarningKind::UntestedVersion, "11.0", "untested 11.0");
        let lines = |pins: usize| {
            let mut all: Vec<Warning> = (1..=pins).map(pin).collect();
            all.push(version.clone());
            grouped(&all)
        };
        assert_eq!(lines(1), ["untested 11.0", "pin J1.1 is on 2 nets: A, B"]);
        assert_eq!(
            lines(3)[1],
            "3 pins are on more than one net: J1.1, J2.1, J3.1"
        );
        assert_eq!(
            lines(12)[1],
            "12 pins are on more than one net: J1.1, J2.1, J3.1 and 9 more \
             (all of them are in the JSON report)"
        );
        assert!(grouped(&[]).is_empty());
    }
}
