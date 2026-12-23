//! Short ways to build circuits in tests.

use crate::{Circuit, Net, Part, Pin, FIELD_VALUE};

/// A part with one id, a value, and pins numbered from 1.
pub(crate) fn part(designator: &str, id: &str, value: &str, pins: usize) -> Part {
    Part {
        designator: designator.into(),
        ids: [id.to_string()].into(),
        fields: [(FIELD_VALUE.to_string(), value.to_string())].into(),
        pins: (1..=pins).map(|n| (n.to_string(), String::new())).collect(),
    }
}

/// Nets are written `("GND", "C1.2 U4.8")`. Names the tool would make up are
/// recognised by their `Net-(` start.
pub(crate) fn circuit(parts: Vec<Part>, nets: &[(&str, &str)]) -> Circuit {
    let nets = nets
        .iter()
        .map(|(name, pins)| Net {
            name: name.to_string(),
            auto_named: name.starts_with("Net-("),
            pins: self::pins(pins).into_iter().collect(),
        })
        .collect();
    Circuit::new(parts, nets).expect("test circuit is valid")
}

pub(crate) fn pins(text: &str) -> Vec<Pin> {
    text.split_whitespace()
        .map(|p| {
            let (part, number) = p.split_once('.').expect("pin is written part.number");
            Pin::new(part, number)
        })
        .collect()
}
