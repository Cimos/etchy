//! KiCad's XML netlist to a circuit.
//!
//! The XML form is used because KiCad's default form leaves out parts marked
//! "exclude from board".

use std::collections::{BTreeMap, BTreeSet};

use etchy_circuit::{
    Circuit, Net, Part, Pin, Variant, Warning, WarningKind, FIELD_FITTED, FIELD_FOOTPRINT,
    FIELD_ON_BOARD, FIELD_SYMBOL, FIELD_VALUE,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::names::Names;
use crate::ConvertError;

/// What KiCad's netlist says about one schematic.
#[derive(Debug)]
pub struct Netlist {
    pub circuit: Circuit,
    /// As KiCad names itself, such as `Eeschema 10.0.9`.
    pub tool: String,
    /// The path of each sheet, made of sheet ids: `/`, then `/<id>/`. This is
    /// what KiCad lists, even for a sheet whose file it could not find.
    pub sheets: Vec<String>,
    /// Designators by sheet path. A part with units on several sheets is only
    /// under one of them.
    pub parts_per_sheet: BTreeMap<String, BTreeSet<String>>,
    /// Every net KiCad listed, with the single unconnected pins that are not in
    /// the circuit.
    pub listed_nets: usize,
    pub warnings: Vec<Warning>,
}

pub(crate) struct Limits {
    pub bytes: usize,
    pub parts: usize,
    pub pins: usize,
}

pub(crate) const MAX_NETLIST_BYTES: usize = 200_000_000;

pub(crate) const LIMITS: Limits = Limits {
    bytes: MAX_NETLIST_BYTES,
    parts: 200_000,
    pins: 2_000_000,
};

/// KiCad's own nesting is under ten levels.
const MAX_DEPTH: usize = 64;

pub fn read_kicad_netlist(xml: &[u8]) -> Result<Netlist, ConvertError> {
    read_with_limits(xml, &LIMITS, &Hints::default())
}

/// What the sheet files say that the netlist can't.
#[derive(Default)]
pub(crate) struct Hints {
    /// Names that a person gave a net. One of these can look made up.
    pub labels: BTreeSet<String>,
    /// The names in the copy that KiCad reads. `${FILEPATH}` gives one of them.
    pub names: Option<Names>,
}

impl Hints {
    pub fn plain(&self, text: &str) -> Result<String, ConvertError> {
        match &self.names {
            Some(names) => names.plain(text),
            None => Ok(text.into()),
        }
    }
}

pub(crate) fn read_with_hints(xml: &[u8], hints: &Hints) -> Result<Netlist, ConvertError> {
    read_with_limits(xml, &LIMITS, hints)
}

fn bad<T>(what: impl Into<String>) -> Result<T, ConvertError> {
    Err(ConvertError::Netlist(what.into()))
}

fn read_with_limits(xml: &[u8], limits: &Limits, hints: &Hints) -> Result<Netlist, ConvertError> {
    if xml.len() > limits.bytes {
        return bad(format!("it is over {} bytes", limits.bytes));
    }
    let Ok(xml) = std::str::from_utf8(xml) else {
        return bad("it is not UTF-8 text");
    };
    let mut content = Content::default();
    read_xml(xml, hints, |event| content.take(event, limits))?;
    content.finish(hints)
}

/// One element, with where it is and what is in it.
enum Element<'a> {
    Open {
        path: &'a [String],
        attributes: &'a BTreeMap<String, String>,
    },
    /// `text` is empty for an element that holds other elements.
    Close {
        path: &'a [String],
        attributes: &'a BTreeMap<String, String>,
        text: &'a str,
    },
}

/// Walks the XML, calling `each` at the start and end of every element.
fn read_xml(
    xml: &str,
    hints: &Hints,
    mut each: impl FnMut(Element<'_>) -> Result<(), ConvertError>,
) -> Result<(), ConvertError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut path: Vec<String> = Vec::new();
    let mut attributes: Vec<BTreeMap<String, String>> = Vec::new();
    let mut text = String::new();
    let mut roots = 0;
    loop {
        let event = reader
            .read_event()
            .or_else(|e| bad(format!("{e} at byte {}", reader.error_position())))?;
        match event {
            Event::Start(start) => {
                roots += usize::from(path.is_empty());
                if path.len() >= MAX_DEPTH || roots > 1 {
                    return bad("it is not laid out like a netlist");
                }
                path.push(String::from_utf8_lossy(start.name().as_ref()).into_owned());
                attributes.push(read_attributes(&start, hints)?);
                text.clear();
                each(Element::Open {
                    path: &path,
                    attributes: &attributes[attributes.len() - 1],
                })?;
            }
            Event::End(_) => {
                // The reader has checked that this closes the last open element.
                let own = attributes.pop().unwrap_or_default();
                each(Element::Close {
                    path: &path,
                    attributes: &own,
                    text: &hints.plain(&text)?,
                })?;
                path.pop();
                text.clear();
            }
            Event::Text(t) => match t.xml10_content() {
                Ok(t) => text.push_str(&t),
                Err(e) => return bad(e.to_string()),
            },
            Event::CData(t) => match t.xml10_content() {
                Ok(t) => text.push_str(&t),
                Err(e) => return bad(e.to_string()),
            },
            Event::GeneralRef(r) => {
                let name = r.decode().or_else(|e| bad(e.to_string()))?;
                match r.resolve_char_ref() {
                    Ok(Some(c)) => text.push(c),
                    Ok(None) => match quick_xml::escape::resolve_predefined_entity(&name) {
                        Some(c) => text.push_str(c),
                        None => return bad(format!("it uses the unknown entity {name}")),
                    },
                    Err(e) => return bad(e.to_string()),
                }
            }
            Event::DocType(_) => return bad("it has a document type, which KiCad never writes"),
            Event::Eof if path.is_empty() && roots == 1 => return Ok(()),
            Event::Eof => return bad("it ends too early"),
            Event::Empty(_) | Event::Decl(_) | Event::PI(_) | Event::Comment(_) => {}
        }
    }
}

fn read_attributes(
    start: &BytesStart<'_>,
    hints: &Hints,
) -> Result<BTreeMap<String, String>, ConvertError> {
    let mut out = BTreeMap::new();
    for attribute in start.attributes() {
        let attribute = attribute.or_else(|e| bad(e.to_string()))?;
        let name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .or_else(|e| bad(e.to_string()))?;
        out.insert(name, hints.plain(&value)?);
    }
    Ok(out)
}

#[derive(Default)]
struct Content {
    tool: String,
    sheets: Vec<String>,
    comps: Vec<Comp>,
    /// The name and type of each pin by number, for each library part.
    libparts: BTreeMap<(String, String), BTreeMap<String, (String, String)>>,
    libpart: (String, String),
    nets: Vec<RawNet>,
    pins: usize,
}

#[derive(Default)]
struct Comp {
    reference: String,
    value: String,
    footprint: String,
    symbol: (String, String),
    /// Every field under the name KiCad gives it.
    fields: BTreeMap<String, String>,
    properties: BTreeMap<String, String>,
    /// Properties with no value, such as `dnp`. A user's field can have the same
    /// name, so they are kept apart.
    flags: BTreeSet<String>,
    sheet: String,
    ids: Vec<String>,
    /// KiCad 10 and later. Earlier versions list pins only in the library part.
    pins: Option<BTreeSet<String>>,
    /// What each variant changes, under etchy's field names.
    variants: BTreeMap<String, BTreeMap<String, String>>,
    variant: String,
    /// Variant, flag such as `dnp`, and whether it is set.
    variant_flags: Vec<(String, String, bool)>,
}

struct RawNet {
    name: String,
    nodes: Vec<Node>,
}

struct Node {
    pin: Pin,
    function: String,
    /// Such as `input`, without the note that it has a no-connect mark.
    electrical: String,
}

impl Content {
    fn take(&mut self, element: Element<'_>, limits: &Limits) -> Result<(), ConvertError> {
        let (path, attributes, text) = match element {
            Element::Open { path, attributes } => (path, attributes, None),
            Element::Close {
                path,
                attributes,
                text,
            } => (path, attributes, Some(text)),
        };
        let need = |name: &str| match attributes.get(name) {
            Some(value) => Ok(value.clone()),
            None => bad(format!("{} has no {name}", path.join("/"))),
        };
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        if path[0] != "export" {
            return bad(format!("it starts with {}, not export", path[0]));
        }

        if let ["export", "components", "comp", inner @ ..] = &path[..] {
            if inner.is_empty() && text.is_none() {
                if self.comps.len() >= limits.parts {
                    return bad(format!("it has over {} parts", limits.parts));
                }
                self.comps.push(Comp {
                    reference: need("ref")?,
                    ..Comp::default()
                });
            }
            let Some(comp) = self.comps.last_mut() else {
                return bad("it is not laid out like a netlist");
            };
            match (inner, text) {
                (["value"], Some(text)) => comp.value = text.into(),
                (["footprint"], Some(text)) => comp.footprint = text.into(),
                (["fields", "field"], Some(text)) => {
                    // Two fields with one name are both kept.
                    comp.fields
                        .entry(need("name")?)
                        .and_modify(|v| *v = format!("{v} / {text}"))
                        .or_insert_with(|| text.into());
                }
                (["libsource"], None) => comp.symbol = (need("lib")?, need("part")?),
                (["property"], None) => match attributes.get("value") {
                    Some(value) => {
                        comp.properties.insert(need("name")?, value.clone());
                    }
                    None => {
                        comp.flags.insert(need("name")?);
                    }
                },
                (["variants", "variant"], None) => {
                    comp.variant = need("name")?;
                    comp.variants.entry(comp.variant.clone()).or_default();
                }
                (["variants", "variant", "property"], None) => {
                    let on = match need("value")?.as_str() {
                        "1" => true,
                        "0" => false,
                        other => return bad(format!("a variant has the unknown setting {other}")),
                    };
                    comp.variant_flags
                        .push((comp.variant.clone(), need("name")?, on));
                }
                (["variants", "variant", "fields", "field"], Some(text)) => {
                    let changes = comp.variants.entry(comp.variant.clone()).or_default();
                    changes.insert(field_name(&need("name")?), text.into());
                }
                (["sheetpath"], None) => comp.sheet = need("tstamps")?,
                (["tstamps"], Some(text)) => {
                    comp.ids = text.split_whitespace().map(String::from).collect();
                }
                (["units"], None) => comp.pins = Some(BTreeSet::new()),
                (["units", "unit", "pins", "pin"], None) => {
                    comp.pins.get_or_insert_default().insert(need("num")?);
                    self.pins += 1;
                }
                _ => {}
            }
        } else {
            match (&path[..], text) {
                (["export", "design", "tool"], Some(text)) => self.tool = text.trim().into(),
                (["export", "design", "sheet"], None) => self.sheets.push(need("tstamps")?),
                (["export", "libparts", "libpart"], None) => {
                    self.libpart = (need("lib")?, need("part")?);
                    self.libparts.entry(self.libpart.clone()).or_default();
                }
                (["export", "libparts", "libpart", "pins", "pin"], None) => {
                    let pins = self.libparts.entry(self.libpart.clone()).or_default();
                    let electrical = attributes.get("type").cloned().unwrap_or_default();
                    pins.insert(need("num")?, (need("name")?, electrical));
                    self.pins += 1;
                }
                (["export", "nets", "net"], None) => self.nets.push(RawNet {
                    name: need("name")?,
                    nodes: vec![],
                }),
                (["export", "nets", "net", "node"], None) => {
                    let function = attributes.get("pinfunction").cloned().unwrap_or_default();
                    let node = Node {
                        pin: Pin::new(need("ref")?, need("pin")?),
                        function,
                        electrical: attributes
                            .get("pintype")
                            .map(|t| t.trim_end_matches("+no_connect").to_string())
                            .unwrap_or_default(),
                    };
                    if let Some(net) = self.nets.last_mut() {
                        net.nodes.push(node);
                    }
                    self.pins += 1;
                }
                _ => {}
            }
        }
        if self.pins > limits.pins {
            return bad(format!("it has over {} pins", limits.pins));
        }
        Ok(())
    }

    fn finish(self, hints: &Hints) -> Result<Netlist, ConvertError> {
        if self.tool.is_empty() {
            return bad("it does not say which tool wrote it");
        }
        let mut warnings = Vec::new();
        // From KiCad 10 a pin's name here ends in its number: `SCK_3`.
        let numbered = major_version(&self.tool).is_none_or(|v| v >= 10);
        /// The names and the types that one pin has on its nets.
        type Seen<'a> = (BTreeSet<&'a str>, BTreeSet<&'a str>);
        let mut on_nets: BTreeMap<&str, BTreeMap<&str, Seen>> = BTreeMap::new();
        for node in self.nets.iter().flat_map(|n| &n.nodes) {
            let suffix = format!("_{}", node.pin.number);
            let name = match node.function.strip_suffix(&suffix) {
                Some(name) if numbered => name,
                _ => &node.function,
            };
            let pins = on_nets.entry(&node.pin.part).or_default();
            let (names, types) = pins.entry(&node.pin.number).or_default();
            names.insert(name);
            types.insert(&node.electrical);
        }

        let mut parts = Vec::new();
        let mut parts_per_sheet: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut variants: BTreeMap<String, Variant> = BTreeMap::new();
        for comp in &self.comps {
            let library = self.libparts.get(&comp.symbol);
            let named = |number: &String| {
                let pin = library.and_then(|l| l.get(number)).cloned();
                (number.clone(), pin.unwrap_or_default())
            };
            let mut pins: BTreeMap<String, (String, String)> = match (&comp.pins, library) {
                (Some(pins), _) => pins.iter().map(named).collect(),
                (None, Some(library)) => library.clone(),
                (None, None) => BTreeMap::new(),
            };
            // The names on the nets are the ones this symbol really has.
            for (number, seen) in on_nets.get(comp.reference.as_str()).into_iter().flatten() {
                let join = |s: &BTreeSet<&str>| s.iter().copied().collect::<Vec<_>>().join(" / ");
                pins.insert(number.to_string(), (join(&seen.0), join(&seen.1)));
            }
            let mut fields = comp.all_fields();
            for (number, (_, electrical)) in &pins {
                fields.insert(format!("pin {number} type"), electrical.clone());
            }
            for (variant, changes) in comp.all_variants() {
                let variant = variants.entry(variant).or_default();
                variant.insert(comp.reference.clone(), changes);
            }
            parts.push(Part {
                designator: comp.reference.clone(),
                ids: comp
                    .ids
                    .iter()
                    .map(|id| format!("{}{id}", comp.sheet))
                    .collect(),
                fields,
                pins: pins.into_iter().map(|(n, (name, _))| (n, name)).collect(),
            });
            parts_per_sheet
                .entry(comp.sheet.clone())
                .or_default()
                .insert(comp.reference.clone());
        }

        let mut nets = Vec::new();
        for net in &self.nets {
            let pins: BTreeSet<Pin> = net.nodes.iter().map(|n| n.pin.clone()).collect();
            // The name after the sheet path. A slash inside a name is written
            // `{slash}`.
            let own_name = net.name.rsplit('/').next().unwrap_or_default();
            let is_label = hints.labels.contains(own_name);
            let unconnected = own_name.starts_with("unconnected-(") && !is_label;
            if unconnected && pins.len() == 1 {
                continue;
            }
            if unconnected {
                let text = format!(
                    "net {} is named as unconnected but has {} pins",
                    net.name,
                    pins.len()
                );
                warnings.push(Warning::new(
                    WarningKind::UnconnectedNetWithPins,
                    &net.name,
                    text,
                ));
            }
            nets.push(Net {
                name: net.name.clone(),
                auto_named: unconnected || (own_name.starts_with("Net-(") && !is_label),
                pins,
            });
        }

        warnings.extend(pins_on_several(&nets));

        Ok(Netlist {
            circuit: Circuit::new(parts, nets)?.with_variants(variants)?,
            tool: self.tool,
            sheets: self.sheets,
            parts_per_sheet,
            listed_nets: self.nets.len(),
            warnings,
        })
    }
}

/// A warning for each pin that is on more than one net.
pub(crate) fn pins_on_several(nets: &[Net]) -> Vec<Warning> {
    let mut nets_of: BTreeMap<&Pin, BTreeSet<&str>> = BTreeMap::new();
    for net in nets {
        for pin in &net.pins {
            nets_of.entry(pin).or_default().insert(&net.name);
        }
    }
    let several = nets_of.into_iter().filter(|(_, on)| on.len() > 1);
    let warning = |(pin, on): (&Pin, BTreeSet<&str>)| {
        let on: Vec<&str> = on.into_iter().collect();
        let text = format!("pin {pin} is on {} nets: {}", on.len(), on.join(", "));
        Warning::new(WarningKind::PinOnSeveralNets, pin.to_string(), text)
    };
    several.map(warning).collect()
}

/// `exclude_from_bom` becomes `exclude from bom`.
fn flag_name(flag: &str) -> String {
    flag.replace('_', " ")
}

/// The names etchy uses itself.
const OWN_FIELDS: [&str; 9] = [
    "units",
    FIELD_VALUE,
    FIELD_FOOTPRINT,
    FIELD_FITTED,
    FIELD_ON_BOARD,
    FIELD_SYMBOL,
    "exclude from bom",
    "exclude from sim",
    "exclude from pos files",
];

/// The name a field is stored under. A user's own field called `value` becomes
/// `value (field)`, one called `value (field)` gets a second ending, and so on,
/// so two different fields never share a name.
pub(crate) fn field_name(kicad: &str) -> String {
    match kicad {
        "Value" => return FIELD_VALUE.into(),
        "Footprint" => return FIELD_FOOTPRINT.into(),
        _ => {}
    }
    let mut base = kicad;
    while let Some(shorter) = base.strip_suffix(" (field)") {
        base = shorter;
    }
    // `pin 3 type` and `value (unit B)` are etchy's as well.
    let of_pin = base.starts_with("pin ") && base.ends_with(" type");
    // And `MPN (copy 2)`.
    let of_copy = base.ends_with(')') && base.contains(" (copy ");
    if OWN_FIELDS.contains(&base) || of_pin || of_copy || is_unit_field(base) {
        format!("{kicad} (field)")
    } else {
        kicad.into()
    }
}

/// Whether a name is one that [`unit_field`] makes.
pub(crate) fn is_unit_field(name: &str) -> bool {
    name.ends_with(')') && name.contains(" (unit ")
}

/// The name for what one unit of a part has, where the units differ.
pub(crate) fn unit_field(name: &str, unit: &str) -> String {
    format!("{name} (unit {unit})")
}

impl Comp {
    /// KiCad lists every variant in every netlist. Its `--variant` option makes
    /// no difference to a netlist, not even for a name that does not exist.
    fn all_variants(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut variants = self.variants.clone();
        for (variant, flag, on) in &self.variant_flags {
            let changes = variants.entry(variant.clone()).or_default();
            let word = |yes: bool| if yes { "yes" } else { "no" }.to_string();
            match flag.as_str() {
                "dnp" => changes.insert(FIELD_FITTED.into(), word(!on)),
                "exclude_from_board" => changes.insert(FIELD_ON_BOARD.into(), word(!on)),
                // The base design has these only when they are set.
                _ if *on != self.flags.contains(flag) => changes.insert(flag_name(flag), word(*on)),
                _ => None,
            };
        }
        variants
    }

    fn all_fields(&self) -> BTreeMap<String, String> {
        let mut fields = BTreeMap::new();
        for (name, value) in &self.fields {
            fields.insert(field_name(name), value.clone());
        }
        // The sheet's name and file, and notes from the symbol library.
        let not_a_field =
            |name: &str| name == "Sheetname" || name == "Sheetfile" || name.starts_with("ki_");
        for (name, value) in &self.properties {
            if !not_a_field(name) && !self.fields.contains_key(name) {
                fields.insert(field_name(name), value.clone());
            }
        }
        for flag in &self.flags {
            if !not_a_field(flag) && flag != "dnp" && flag != "exclude_from_board" {
                fields.insert(flag_name(flag), "yes".into());
            }
        }
        let yes_unless = |flag: &str| {
            if self.flags.contains(flag) {
                "no"
            } else {
                "yes"
            }
        };
        fields.insert(FIELD_VALUE.into(), self.value.clone());
        fields.insert(FIELD_FOOTPRINT.into(), self.footprint.clone());
        fields.insert(FIELD_FITTED.into(), yes_unless("dnp").into());
        fields.insert(
            FIELD_ON_BOARD.into(),
            yes_unless("exclude_from_board").into(),
        );
        let (lib, part) = &self.symbol;
        fields.insert(FIELD_SYMBOL.into(), format!("{lib}:{part}"));
        fields
    }
}

/// `10` from `Eeschema 10.0.9` or `10.0.9`.
pub(crate) fn major_version(text: &str) -> Option<u64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits = text[start..].split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::Original;
    use etchy_circuit::{compare, NetKind, FIELD_FITTED};
    use std::path::Path;

    const KICAD_9: &[u8] =
        include_bytes!("../../../corpus/native/kicad/schematics/netlists/kicad9.xml");
    const KICAD_10: &[u8] =
        include_bytes!("../../../corpus/native/kicad/schematics/netlists/kicad10.xml");
    const DUPLICATE_PIN: &[u8] =
        include_bytes!("../../../corpus/native/kicad/schematics/netlists/duplicate-pin.xml");

    const VARIANTS: &[u8] =
        include_bytes!("../../../corpus/native/kicad/schematics/netlists/variants.xml");

    /// A small netlist in KiCad 10's form around the given parts and nets.
    fn netlist(comps: &str, nets: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<export version="E"><design><tool>Eeschema 10.0.9</tool>
<sheet number="1" name="/" tstamps="/"/></design>
<components>{comps}</components><nets>{nets}</nets></export>"#
        )
    }

    fn comp(reference: &str, pins: &[&str], more: &str) -> String {
        let pins: String = pins
            .iter()
            .map(|p| format!(r#"<pin num="{p}"/>"#))
            .collect();
        format!(
            r#"<comp ref="{reference}"><value>1k</value><libsource lib="L" part="P"/>{more}
<sheetpath names="/" tstamps="/"/><tstamps>id-{reference}</tstamps>
<units><unit name="A"><pins>{pins}</pins></unit></units></comp>"#
        )
    }

    fn net(name: &str, nodes: &[(&str, &str)]) -> String {
        let nodes: String = nodes
            .iter()
            .map(|(r, p)| format!(r#"<node ref="{r}" pin="{p}" pintype="passive"/>"#))
            .collect();
        format!(r#"<net code="1" name="{name}">{nodes}</net>"#)
    }

    fn read(comps: &str, nets: &str) -> Netlist {
        read_kicad_netlist(netlist(comps, nets).as_bytes()).unwrap()
    }

    fn pins(n: &Netlist, name: &str) -> Vec<String> {
        n.circuit.nets()[name]
            .pins
            .iter()
            .map(Pin::to_string)
            .collect()
    }

    #[test]
    fn reads_parts_fields_pins_and_nets() {
        for (xml, tool) in [(KICAD_9, "Eeschema 9.0.9"), (KICAD_10, "Eeschema 10.0.9")] {
            let n = read_kicad_netlist(xml).unwrap();
            assert_eq!(n.tool, tool);
            assert_eq!(n.circuit.parts().len(), 7);
            let u1 = &n.circuit.parts()["U1"];
            assert_eq!(u1.fields[FIELD_VALUE], "ICM-1");
            assert_eq!(u1.fields[FIELD_FOOTPRINT], "");
            assert_eq!(u1.fields[FIELD_SYMBOL], "test:IMU");
            assert_eq!(u1.fields[FIELD_FITTED], "yes");
            assert_eq!(u1.fields[FIELD_ON_BOARD], "yes");
            // Pin names are the same whichever version wrote them.
            let names: Vec<_> = u1.pins.iter().map(|(n, s)| format!("{n} {s}")).collect();
            assert_eq!(names, ["1 VDD", "2 GND", "3 SCK", "4 INT"]);
            assert_eq!(pins(&n, "SCK_MCU"), ["R2.2", "R3.1"]);
            assert_eq!(n.sheets.len(), 2);
            assert_eq!(n.sheets[0], "/");
            assert_eq!(n.parts_per_sheet[&n.sheets[1]], ["H1".to_string()].into());
            assert!(n.warnings.is_empty());
        }
    }

    #[test]
    fn other_fields_are_kept() {
        let more = r#"<fields><field name="Datasheet">a &amp; b&#10;c</field>
<field name="MPN"/></fields><property name="MPN" value=""/>
<property name="ki_keywords" value="res"/><property name="Sheetname" value="x"/>
<property name="exclude_from_bom"/>"#;
        let n = read(&comp("R1", &["1"], more), "");
        let fields = &n.circuit.parts()["R1"].fields;
        assert_eq!(fields["Datasheet"], "a & b\nc");
        assert_eq!(fields["MPN"], "");
        assert_eq!(fields["exclude from bom"], "yes");
        assert_eq!(fields.len(), 9, "{fields:?}");
    }

    #[test]
    fn a_users_field_never_replaces_etchys() {
        let more = r#"<fields><field name="value">a</field><field name="value (field)">b</field>
<field name="fitted">c</field><field name="on board">d</field><field name="symbol">e</field>
<field name="footprint">f</field><field name="notes (field)">g</field>
<field name="pin 1 type">i</field><field name="value (unit B)">j</field></fields>
<property name="value" value="a"/><property name="dnp" value="h"/>"#;
        let n = read(&comp("R1", &["1"], more), "");
        let fields = &n.circuit.parts()["R1"].fields;
        for (name, value) in [
            ("value", "1k"),
            ("value (field)", "a"),
            ("value (field) (field)", "b"),
            ("fitted", "yes"),
            ("fitted (field)", "c"),
            ("on board", "yes"),
            ("on board (field)", "d"),
            ("symbol", "L:P"),
            ("symbol (field)", "e"),
            ("footprint", ""),
            ("footprint (field)", "f"),
            ("notes (field)", "g"),
            ("pin 1 type", ""),
            ("pin 1 type (field)", "i"),
            ("value (unit B) (field)", "j"),
            // A user's field called dnp says nothing about fitting the part.
            ("dnp", "h"),
        ] {
            assert_eq!(fields[name], value, "{name}");
        }
        assert_eq!(fields.len(), 16, "{fields:?}");
    }

    #[test]
    fn pin_types_are_fields() {
        let n = read_kicad_netlist(KICAD_10).unwrap();
        assert_eq!(n.circuit.parts()["U1"].fields["pin 3 type"], "passive");
        let xml = netlist(&comp("U1", &["1"], ""), &net("A", &[("U1", "1")]))
            .replace(r#"pintype="passive""#, r#"pintype="input+no_connect""#);
        let n = read_kicad_netlist(xml.as_bytes()).unwrap();
        assert_eq!(n.circuit.parts()["U1"].fields["pin 1 type"], "input");
    }

    #[test]
    fn a_label_that_looks_made_up_is_a_name() {
        let nets = net("/a/Net-(A)", &[("R1", "1")]) + &net("unconnected-(B)", &[("R1", "2")]);
        let xml = netlist(&comp("R1", &["1", "2"], ""), &nets);
        let read = |labels: &[&str]| {
            let hints = Hints {
                labels: labels.iter().map(|l| l.to_string()).collect(),
                ..Hints::default()
            };
            let n = read_with_hints(xml.as_bytes(), &hints).unwrap();
            let nets = n.circuit.nets().values();
            nets.map(|n| (n.name.clone(), n.auto_named))
                .collect::<Vec<_>>()
        };
        assert_eq!(read(&[]), [("/a/Net-(A)".to_string(), true)]);
        let expected = [("/a/Net-(A)", false), ("unconnected-(B)", false)];
        assert_eq!(
            read(&["Net-(A)", "unconnected-(B)"]),
            expected.map(|(n, auto)| (n.to_string(), auto))
        );
    }

    #[test]
    fn paths_of_the_copy_are_replaced() {
        let more = r#"<fields><field name="P">see /tmp/etchy-1/design/etchy-1-00001.kicad_sch</field></fields>
            <property name="P" value="see /tmp/etchy-1/design/etchy-1-00001.kicad_sch"/>"#;
        let xml = netlist(&comp("R1", &["1"], more), "");
        let main = Original {
            way: "main.kicad_sch".into(),
            name: "main.kicad_sch".into(),
            stem: "main".into(),
        };
        let folder = Path::new("/tmp/etchy-1");
        let names = Names::new("etchy-1".into(), &[folder], vec![main]);
        let hints = Hints {
            names: Some(names),
            ..Hints::default()
        };
        let n = read_with_hints(xml.as_bytes(), &hints).unwrap();
        assert_eq!(n.circuit.parts()["R1"].fields["P"], "see main.kicad_sch");
    }

    #[test]
    fn a_users_field_does_not_undo_a_flag() {
        let field = r#"<fields><field name="dnp">x</field></fields>"#;
        let (flag, valued) = (
            r#"<property name="dnp"/>"#,
            r#"<property name="dnp" value="x"/>"#,
        );
        for more in [
            [field, flag, valued].concat(),
            [field, valued, flag].concat(),
        ] {
            let n = read(&comp("R1", &["1"], &more), "");
            let fields = &n.circuit.parts()["R1"].fields;
            assert_eq!((&*fields[FIELD_FITTED], &*fields["dnp"]), ("no", "x"));
        }
    }

    #[test]
    fn two_fields_with_one_name_are_both_kept() {
        let more = r#"<fields><field name="A">x</field><field name="A">y</field></fields>"#;
        let n = read(&comp("R1", &["1"], more), "");
        assert_eq!(n.circuit.parts()["R1"].fields["A"], "x / y");
    }

    #[test]
    fn multi_unit_part_is_one_part_with_two_ids() {
        let xml = netlist(&comp("U1", &["1", "2"], ""), "")
            .replace("id-U1", "aaa bbb")
            .replace(
                "</units>",
                r#"<unit name="B"><pins><pin num="3"/></pins></unit></units>"#,
            );
        let n = read_kicad_netlist(xml.as_bytes()).unwrap();
        let u1 = &n.circuit.parts()["U1"];
        assert_eq!(u1.ids, ["/aaa".to_string(), "/bbb".to_string()].into());
        assert_eq!(u1.pins.len(), 3);
    }

    #[test]
    fn not_fitted_and_not_on_board() {
        let more = r#"<property name="dnp"/><property name="exclude_from_board"/>"#;
        let n = read(&(comp("R1", &["1"], more) + &comp("R2", &["1"], "")), "");
        let fields = |r: &str| n.circuit.parts()[r].fields.clone();
        assert_eq!(fields("R1")[FIELD_FITTED], "no");
        assert_eq!(fields("R1")[FIELD_ON_BOARD], "no");
        assert_eq!(fields("R2")[FIELD_FITTED], "yes");
        assert_eq!(fields("R2")[FIELD_ON_BOARD], "yes");
    }

    #[test]
    fn part_with_no_pins_is_kept() {
        for xml in [KICAD_9, KICAD_10] {
            let n = read_kicad_netlist(xml).unwrap();
            assert!(n.circuit.parts()["H1"].pins.is_empty());
        }
    }

    #[test]
    fn auto_names() {
        let nets: String = [
            "Net-(R1-1)",
            "/psu/Net-(R1-1)",
            "CLK",
            "/Net",
            "/a/unconnected-(R1-1)",
        ]
        .iter()
        .map(|name| net(name, &[("R1", "1"), ("R1", "2")]))
        .collect();
        let n = read(&comp("R1", &["1", "2"], ""), &nets);
        let auto: Vec<_> = n
            .circuit
            .nets()
            .values()
            .map(|n| (n.name.as_str(), n.auto_named))
            .collect();
        assert_eq!(
            auto,
            [
                ("/Net", false),
                ("/a/unconnected-(R1-1)", true),
                ("/psu/Net-(R1-1)", true),
                ("CLK", false),
                ("Net-(R1-1)", true),
            ]
        );
    }

    #[test]
    fn an_unconnected_pin_is_on_no_net() {
        for name in [
            "unconnected-(U1-INT-Pad4)",
            "/psu/unconnected-(U1-INT-Pad4)",
        ] {
            let parts = comp("U1", &["3", "4"], "") + &comp("R1", &["1", "2"], "");
            let old = read(
                &parts,
                &(net("A", &[("U1", "3"), ("R1", "1")]) + &net(name, &[("U1", "4")])),
            );
            assert_eq!(old.circuit.nets().len(), 1);
            assert!(old.warnings.is_empty());
            // Connecting it is one gained pin and nothing else.
            let new = read(&parts, &net("A", &[("U1", "3"), ("R1", "1"), ("U1", "4")]));
            let c = compare(&old.circuit, &new.circuit).unwrap();
            assert!(c.parts.is_empty());
            assert_eq!(c.nets.changes.len(), 1);
            assert_eq!(c.nets.changes[0].kind, NetKind::Connections);
            assert_eq!(c.nets.changes[0].gained, [Pin::new("U1", "4")]);
            assert!(c.nets.changes[0].lost.is_empty());
        }
    }

    #[test]
    fn an_unconnected_net_with_two_pins_is_kept() {
        let n = read(
            &comp("U1", &["3", "4"], ""),
            &net("unconnected-(U1-NC)", &[("U1", "3"), ("U1", "4")]),
        );
        assert_eq!(pins(&n, "unconnected-(U1-NC)"), ["U1.3", "U1.4"]);
        assert_eq!(n.warnings.len(), 1);
        assert!(
            n.warnings[0].text.contains("unconnected-(U1-NC)"),
            "{:?}",
            n.warnings
        );
    }

    #[test]
    fn pin_number_on_two_nets_warns() {
        // Real KiCad output. KiCad itself says nothing about it.
        let n = read_kicad_netlist(DUPLICATE_PIN).unwrap();
        assert!(pins(&n, "3V3").contains(&"J1.1".into()));
        assert!(pins(&n, "SCK_MCU").contains(&"J1.1".into()));
        assert_eq!(
            etchy_circuit::grouped(&n.warnings),
            ["pin J1.1 is on 2 nets: 3V3, SCK_MCU"]
        );
        // The library lists only one of the two names.
        assert_eq!(n.circuit.parts()["J1"].pins["1"], "A / A2");
    }

    #[test]
    fn variants_hold_what_differs_from_the_base() {
        // Real KiCad output. R3 is not fitted in the base design, and NoPsu
        // leaves out a whole sheet.
        let n = read_kicad_netlist(VARIANTS).unwrap();
        let shown: Vec<String> = n
            .circuit
            .variants()
            .iter()
            .flat_map(|(variant, parts)| {
                parts.iter().flat_map(move |(part, fields)| {
                    let one = move |(f, v): (&String, &String)| format!("{variant} {part} {f}={v}");
                    fields.iter().map(one)
                })
            })
            .collect();
        assert_eq!(
            shown,
            [
                "FLAGS R1 exclude from bom=yes",
                "FLAGS R1 exclude from pos files=yes",
                "FLAGS R1 exclude from sim=yes",
                "Lite R3 MPN=XYZ",
                "Lite R3 New=n",
                "Lite R3 Tol=",
                "Lite R3 fitted=yes",
                "Lite R5 value=9k",
                "NoPsu C2 fitted=no",
                "NoPsu R4 fitted=no",
                "NoPsu R5 fitted=no",
                "OnlyInSymbol R3 footprint=f:x",
            ]
        );
        // The base values are the design's own.
        let r3 = &n.circuit.parts()["R3"].fields;
        assert_eq!((&*r3[FIELD_FITTED], &*r3["MPN"]), ("no", "ABC"));
        // Real fields named like etchy's own.
        let c1 = &n.circuit.parts()["C1"].fields;
        assert_eq!(c1["value (field) (field)"], "hello");
        assert_eq!(c1["fitted (field)"], "maybe");
    }

    #[test]
    fn a_variant_can_undo_a_flag() {
        let variant = |flag: &str, v: &str| {
            format!(
                r#"<property name="exclude_from_bom"/><variants><variant name="V">
                <property name="{flag}" value="{v}"/></variant></variants>"#
            )
        };
        let read = |more: &str| read(&comp("R1", &["1"], more), "").circuit.variants()["V"].clone();
        assert_eq!(
            read(&variant("exclude_from_bom", "0"))["R1"]["exclude from bom"],
            "no"
        );
        assert!(read(&variant("exclude_from_bom", "1")).is_empty());
        assert!(read(&variant("exclude_from_sim", "0")).is_empty());
        assert_eq!(
            read(&variant("exclude_from_board", "1"))["R1"][FIELD_ON_BOARD],
            "no"
        );
        let xml = netlist(&comp("R1", &["1"], &variant("dnp", "maybe")), "");
        assert!(read_kicad_netlist(xml.as_bytes()).is_err());
    }

    #[test]
    fn a_pin_missing_from_the_library_part_is_added() {
        // Two edited copies of one library symbol share a library entry, so a
        // pin can be on a net and not in the list.
        let n = read(&comp("U1", &["1"], ""), &net("A", &[("U1", "9")]));
        assert_eq!(n.circuit.parts()["U1"].pins.len(), 2);
    }

    #[test]
    fn net_with_an_unknown_part_is_an_error() {
        let xml = netlist(
            &comp("R1", &["1"], ""),
            &net("A", &[("R1", "1"), ("R2", "1")]),
        );
        let e = read_kicad_netlist(xml.as_bytes()).unwrap_err().to_string();
        assert!(e.contains("R2.1"), "{e}");
    }

    #[test]
    fn duplicate_parts_and_nets_are_errors() {
        let twice = comp("R1", &["1"], "").repeat(2);
        let nets = net("A", &[("R1", "1")]).repeat(2);
        for (xml, name) in [
            (netlist(&twice, ""), "R1"),
            (netlist(&comp("R1", &["1"], ""), &nets), "A"),
        ] {
            let e = read_kicad_netlist(xml.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(name), "{e}");
        }
    }

    #[test]
    fn truncated_xml_is_an_error() {
        for cut in [1, 20, 200, KICAD_10.len() / 2, KICAD_10.len() - 12] {
            assert!(read_kicad_netlist(&KICAD_10[..cut]).is_err(), "{cut}");
        }
    }

    #[test]
    fn not_a_netlist_is_an_error() {
        for text in [
            "",
            "hello",
            "<html></html>",
            "(export (version E))",
            "<export version=\"E\"></export>",
            "<export/><export/>",
        ] {
            let e = read_kicad_netlist(text.as_bytes());
            assert!(e.is_err(), "{text}");
        }
        assert!(read_kicad_netlist(b"<export>\xff</export>").is_err());
        // A part or net without its name can't be compared.
        let nameless = netlist(&comp("R1", &["1"], ""), "").replace(r#"ref="R1""#, "");
        assert!(read_kicad_netlist(nameless.as_bytes()).is_err());
    }

    #[test]
    fn external_entities_are_not_read() {
        let xml = netlist(&comp("R1", &["1"], ""), "");
        let doctype = xml.replace(
            "<export",
            r#"<!DOCTYPE export [<!ENTITY x SYSTEM "file:///etc/passwd">]><export"#,
        );
        let e = read_kicad_netlist(doctype.as_bytes())
            .unwrap_err()
            .to_string();
        assert!(e.contains("document type"), "{e}");
        let entity = xml.replace("<value>1k", "<value>&x;1k");
        assert!(read_kicad_netlist(entity.as_bytes()).is_err());
    }

    #[test]
    fn too_many_parts_is_an_error() {
        let limits = Limits {
            bytes: 10_000,
            parts: 1,
            pins: 2,
        };
        let two = netlist(&comp("R1", &["1"], "").replace("R1", "R2"), "").replace(
            "<components>",
            &format!("<components>{}", comp("R1", &["1"], "")),
        );
        assert!(read_with_limits(two.as_bytes(), &limits, &Hints::default()).is_err());
        let pins = netlist(&comp("R1", &["1", "2", "3"], ""), "");
        assert!(read_with_limits(pins.as_bytes(), &limits, &Hints::default()).is_err());
        let long = netlist(&comp("R1", &["1"], ""), "") + &" ".repeat(10_000);
        assert!(read_with_limits(long.as_bytes(), &limits, &Hints::default()).is_err());
    }
}
