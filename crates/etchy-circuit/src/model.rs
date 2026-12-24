//! Parts, nets and the checked circuit they make.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Serialize;

/// The part's value, such as `100n`.
pub const FIELD_VALUE: &str = "value";
/// The part's footprint.
pub const FIELD_FOOTPRINT: &str = "footprint";
/// `yes`, or `no` for a part that is not fitted.
pub const FIELD_FITTED: &str = "fitted";
/// `yes`, or `no` for a part that is left off the board.
pub const FIELD_ON_BOARD: &str = "on board";
/// The library symbol the part was placed from.
pub const FIELD_SYMBOL: &str = "symbol";

/// One pin of one part. Displays as `U4.8`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Pin {
    pub part: String,
    pub number: String,
}

impl Pin {
    pub fn new(part: impl Into<String>, number: impl Into<String>) -> Self {
        Self {
            part: part.into(),
            number: number.into(),
        }
    }
}

impl fmt::Display for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.part, self.number)
    }
}

/// One part. A part drawn as several units is still one part.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Part {
    pub designator: String,
    /// The identity the design tool stores: sheet path plus symbol id, one per unit.
    pub ids: BTreeSet<String>,
    /// The `FIELD_*` keys, then every other field under the tool's own name.
    pub fields: BTreeMap<String, String>,
    /// Pin number to pin name.
    pub pins: BTreeMap<String, String>,
}

/// One net: the pins that are connected to each other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Net {
    pub name: String,
    /// The design tool made the name up, as in `Net-(R1-Pad1)`.
    pub auto_named: bool,
    pub pins: BTreeSet<Pin>,
}

/// Why a set of parts and nets can't be used as a circuit.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CircuitError {
    #[error("two parts are both numbered {0}")]
    DuplicateDesignator(String),
    #[error("these parts are not numbered yet: {}", .0.join(", "))]
    Unnumbered(Vec<String>),
    #[error("two nets are both named {0}")]
    DuplicateNet(String),
    #[error("a net has pin {0}, but no part has that pin")]
    UnknownPart(Pin),
    #[error("variant {variant} changes part {part}, but there is no such part")]
    UnknownVariantPart { variant: String, part: String },
    #[error("there are no parts")]
    Empty,
}

/// What one variant changes from the base design: designator, then field, then
/// the value in this variant.
pub type Variant = BTreeMap<String, BTreeMap<String, String>>;

/// One revision of a design, checked and in a fixed order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Circuit {
    parts: BTreeMap<String, Part>,
    nets: BTreeMap<String, Net>,
    variants: BTreeMap<String, Variant>,
}

impl Circuit {
    /// Checks the parts and nets. The result, including which error is
    /// returned, does not depend on the order they are given in.
    pub fn new(mut parts: Vec<Part>, mut nets: Vec<Net>) -> Result<Self, CircuitError> {
        if parts.is_empty() {
            return Err(CircuitError::Empty);
        }
        let unnumbered: BTreeSet<&str> = parts
            .iter()
            .map(|p| p.designator.as_str())
            .filter(|d| d.trim().is_empty() || d.ends_with('?'))
            .collect();
        if !unnumbered.is_empty() {
            return Err(CircuitError::Unnumbered(
                unnumbered.into_iter().map(String::from).collect(),
            ));
        }

        parts.sort_by(|a, b| a.designator.cmp(&b.designator));
        if let Some(w) = parts
            .windows(2)
            .find(|w| w[0].designator == w[1].designator)
        {
            return Err(CircuitError::DuplicateDesignator(w[0].designator.clone()));
        }
        nets.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(w) = nets.windows(2).find(|w| w[0].name == w[1].name) {
            return Err(CircuitError::DuplicateNet(w[0].name.clone()));
        }

        let parts: BTreeMap<String, Part> = parts
            .into_iter()
            .map(|p| (p.designator.clone(), p))
            .collect();
        for pin in nets.iter().flat_map(|n| &n.pins) {
            let known = parts
                .get(&pin.part)
                .is_some_and(|p| p.pins.contains_key(&pin.number));
            if !known {
                return Err(CircuitError::UnknownPart(pin.clone()));
            }
        }
        let nets = nets.into_iter().map(|n| (n.name.clone(), n)).collect();
        Ok(Self {
            parts,
            nets,
            variants: BTreeMap::new(),
        })
    }

    /// Adds the design's variants by name. The parts and nets stay those of the
    /// base design. Anything a variant leaves as it is in the base is dropped,
    /// but a variant that changes nothing is still kept.
    pub fn with_variants(
        mut self,
        mut variants: BTreeMap<String, Variant>,
    ) -> Result<Self, CircuitError> {
        for (name, variant) in &mut variants {
            for (part, fields) in variant.iter_mut() {
                let Some(base) = self.parts.get(part) else {
                    return Err(CircuitError::UnknownVariantPart {
                        variant: name.clone(),
                        part: part.clone(),
                    });
                };
                fields.retain(|field, value| base.fields.get(field) != Some(value));
            }
            variant.retain(|_, fields| !fields.is_empty());
        }
        self.variants = variants;
        Ok(self)
    }

    /// Every part, by designator.
    pub fn parts(&self) -> &BTreeMap<String, Part> {
        &self.parts
    }

    /// Every net, by name.
    pub fn nets(&self) -> &BTreeMap<String, Net> {
        &self.nets
    }

    /// Every variant, by name.
    pub fn variants(&self) -> &BTreeMap<String, Variant> {
        &self.variants
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(designator: &str, pins: &[&str]) -> Part {
        Part {
            designator: designator.into(),
            pins: pins
                .iter()
                .map(|p| (p.to_string(), String::new()))
                .collect(),
            ..Part::default()
        }
    }

    fn net(name: &str, pins: &[(&str, &str)]) -> Net {
        Net {
            name: name.into(),
            auto_named: false,
            pins: pins.iter().map(|(p, n)| Pin::new(*p, *n)).collect(),
        }
    }

    #[test]
    fn duplicate_designator_is_an_error() {
        let got = Circuit::new(vec![part("R1", &["1"]), part("R1", &["1"])], vec![]);
        assert_eq!(got, Err(CircuitError::DuplicateDesignator("R1".into())));
    }

    #[test]
    fn unnumbered_parts_are_named() {
        let got = Circuit::new(
            vec![
                part("R?", &[]),
                part("U1", &[]),
                part("C?", &[]),
                part("R?", &[]),
            ],
            vec![],
        );
        assert_eq!(
            got,
            Err(CircuitError::Unnumbered(vec!["C?".into(), "R?".into()]))
        );
    }

    #[test]
    fn a_part_with_no_designator_is_unnumbered() {
        let got = Circuit::new(vec![part("", &[]), part("U1", &[])], vec![]);
        assert_eq!(got, Err(CircuitError::Unnumbered(vec!["".into()])));
    }

    #[test]
    fn a_pin_may_hold_two_nets() {
        let got = Circuit::new(
            vec![part("P1", &["1"])],
            vec![net("A", &[("P1", "1")]), net("B", &[("P1", "1")])],
        );
        assert!(got.is_ok());
    }

    #[test]
    fn a_pin_of_an_unknown_part_is_an_error() {
        let no_part = Circuit::new(vec![part("R1", &["1"])], vec![net("A", &[("R2", "1")])]);
        assert_eq!(no_part, Err(CircuitError::UnknownPart(Pin::new("R2", "1"))));
        let no_pin = Circuit::new(vec![part("R1", &["1"])], vec![net("A", &[("R1", "2")])]);
        assert_eq!(no_pin, Err(CircuitError::UnknownPart(Pin::new("R1", "2"))));
    }

    #[test]
    fn two_nets_with_one_name_is_an_error() {
        let got = Circuit::new(
            vec![part("R1", &["1", "2"])],
            vec![net("A", &[("R1", "1")]), net("A", &[("R1", "2")])],
        );
        assert_eq!(got, Err(CircuitError::DuplicateNet("A".into())));
    }

    #[test]
    fn no_parts_is_empty() {
        assert_eq!(Circuit::new(vec![], vec![]), Err(CircuitError::Empty));
    }

    #[test]
    fn read_order_does_not_matter() {
        let parts = vec![part("R1", &["1"]), part("C1", &["1"]), part("U1", &["1"])];
        let nets = vec![
            net("B", &[("R1", "1")]),
            net("A", &[("U1", "1"), ("C1", "1")]),
        ];
        let (mut parts2, mut nets2) = (parts.clone(), nets.clone());
        parts2.reverse();
        nets2.reverse();
        assert_eq!(Circuit::new(parts, nets), Circuit::new(parts2, nets2));
    }
}
