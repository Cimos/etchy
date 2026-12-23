//! What altium_monkey says about an Altium project, as a circuit.
//!
//! etchy's own script, `altium_read.py`, runs in the user's Python and writes this as
//! JSON. The script compares nothing and decides nothing.

use std::collections::{BTreeMap, BTreeSet};

use etchy_circuit::{
    Circuit, Net, Part, Pin, Variant, Warning, WarningKind, FIELD_FITTED, FIELD_FOOTPRINT,
    FIELD_SYMBOL, FIELD_VALUE,
};
use serde::Deserialize;

use crate::names::Names;
use crate::netlist::{is_unit_field, pins_on_several, Limits, LIMITS};
use crate::ConvertError;

/// The form of the JSON that this version reads.
const FORMAT: u64 = 1;

/// The field that has what a variant fits instead of a part. Only the text is
/// compared; what the other part is, etchy does not know.
pub(crate) const FIELD_ALTERNATE: &str = "alternate part (as text)";

/// What altium_monkey says about one project.
#[derive(Debug)]
pub struct AltiumNetlist {
    pub circuit: Circuit,
    /// The version of altium_monkey.
    pub version: String,
    /// Every sheet, once for each time the design uses it.
    pub sheets: Vec<SheetUse>,
    /// The symbols that make up each part, by designator.
    pub units: BTreeMap<String, Vec<UnitUse>>,
    /// Every net it listed, with the single unconnected pins that are not in the
    /// circuit.
    pub listed_nets: usize,
    /// What altium_monkey itself calls an error.
    pub errors: Vec<String>,
    pub warnings: Vec<Warning>,
    pub(crate) details: Details,
}

/// What only the checks need.
#[derive(Debug, Default)]
pub(crate) struct Details {
    /// Every pin by its part and its id, with its number and the net it is on. The net
    /// is a number, since two nets can have one name.
    pub pins: BTreeMap<(String, String), Vec<(String, usize)>>,
    pub nets: Vec<ListedNet>,
    /// The parts each variant does not fit.
    pub not_fitted: BTreeMap<String, BTreeSet<String>>,
    /// It read the file with the project's own numbers for parts.
    pub annotation: bool,
}

/// One net as altium_monkey lists it.
#[derive(Debug)]
pub(crate) struct ListedNet {
    pub name: String,
    pub made_up: bool,
    /// Every name that it has or could have had.
    pub names: BTreeSet<String>,
    pub pins: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SheetUse {
    /// The name of the file.
    pub file: String,
    /// The ids of the sheet symbols that lead to it, each after a `\`. Empty for a top
    /// sheet. A number before an id is that of a channel.
    pub path: String,
    /// For a person to read.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UnitUse {
    /// Which of the sheets.
    pub sheet: usize,
    pub id: String,
    /// From 1.
    pub unit: u64,
}

#[derive(Deserialize)]
struct Header {
    format: u64,
}

#[derive(Deserialize)]
struct Answer {
    altium_monkey: String,
    annotation: String,
    sheets: Vec<SheetUse>,
    parts: Vec<RawPart>,
    nets: Vec<RawNet>,
    variants: Vec<RawVariant>,
    errors: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct RawPart {
    designator: String,
    logical: String,
    value: String,
    footprint: String,
    symbol: String,
    parameters: BTreeMap<String, String>,
    units: Vec<UnitUse>,
    pins: Vec<RawPin>,
}

#[derive(Deserialize)]
struct RawPin {
    number: String,
    name: String,
    #[serde(rename = "type")]
    electrical: String,
}

#[derive(Deserialize)]
struct RawNet {
    name: String,
    aliases: Vec<String>,
    labels: Vec<String>,
    sheets: Vec<usize>,
    pins: Vec<NetPin>,
}

#[derive(Deserialize)]
struct NetPin {
    part: String,
    number: String,
    id: String,
}

#[derive(Deserialize)]
struct RawVariant {
    name: String,
    not_fitted: Vec<String>,
    changes: Vec<BTreeMap<String, String>>,
    parameters: Vec<BTreeMap<String, String>>,
}

/// Ids and names are put together from others, so a short answer can come to very much.
const MAX_JOINED: usize = 100_000_000;
/// The way to a sheet and its name. Sixty levels of real ones are shorter.
const MAX_PATH: usize = 4_000;
/// How many sheets a net's name gives.
const SHEETS_IN_NAME: usize = 3;

/// Counts text that is put together, before it is.
pub(crate) struct Joined(usize);

impl Joined {
    pub fn new() -> Self {
        Self(MAX_JOINED)
    }

    pub fn add(&mut self, length: usize) -> Result<(), String> {
        let left = self.0.checked_sub(length);
        self.0 = left.ok_or_else(|| {
            let most = MAX_JOINED / 1_000_000;
            format!("the names and ids of its sheets come to over {most} MB")
        })?;
        Ok(())
    }
}

fn bad<T>(what: impl Into<String>) -> Result<T, ConvertError> {
    Err(ConvertError::Altium(what.into()))
}

pub fn read_altium_json(json: &[u8]) -> Result<AltiumNetlist, ConvertError> {
    read_with_limits(json, &LIMITS, None)
}

/// The same with the design's own names put back for those in the copy.
pub(crate) fn read_with_names(json: &[u8], names: &Names) -> Result<AltiumNetlist, ConvertError> {
    read_with_limits(json, &LIMITS, Some(names))
}

fn read_with_limits(
    json: &[u8],
    limits: &Limits,
    names: Option<&Names>,
) -> Result<AltiumNetlist, ConvertError> {
    if json.len() > limits.bytes {
        return bad(format!("it is over {} bytes", limits.bytes));
    }
    let failed = |e: serde_json::Error| ConvertError::Altium(e.to_string());
    let Header { format } = serde_json::from_slice(json).map_err(failed)?;
    if format != FORMAT {
        return bad(format!("it is in the unknown format {format}"));
    }
    let mut answer: Answer = serde_json::from_slice(json).map_err(failed)?;
    let pins = answer.nets.iter().map(|n| n.pins.len()).sum::<usize>()
        + answer.parts.iter().map(|p| p.pins.len()).sum::<usize>();
    if answer.parts.len() > limits.parts || pins > limits.pins {
        return bad(format!(
            "it has over {} parts or {} pins",
            limits.parts, limits.pins
        ));
    }
    if let Some(names) = names {
        answer.put_back(names)?;
    }
    answer.finish()
}

/// For a parameter without a name.
const NO_NAME: &str = "(no name)";

/// The name for a parameter among etchy's own fields. `Comment` is what Altium shows
/// as the value of a part. One that has the name of a field of etchy's gets an ending,
/// as with KiCad.
pub(crate) fn parameter_field(name: &str) -> String {
    if name == "Comment" {
        return FIELD_VALUE.into();
    }
    if name.is_empty() {
        return NO_NAME.into();
    }
    let mut base = name;
    while let Some(shorter) = base.strip_suffix(" (field)") {
        base = shorter;
    }
    const OWN: [&str; 15] = [
        "units",
        "value follows",
        "annotation entry",
        NO_NAME,
        FIELD_VALUE,
        FIELD_FOOTPRINT,
        FIELD_FITTED,
        FIELD_SYMBOL,
        "on board",
        "description",
        "design item",
        "kind",
        "library",
        "variation kind",
        FIELD_ALTERNATE,
    ];
    let of_pin = base.starts_with("pin ");
    let of_copy = base.ends_with(')') && base.contains(" (copy ");
    if OWN.contains(&base) || of_pin || of_copy || is_unit_field(base) {
        format!("{name} (field)")
    } else {
        name.into()
    }
}

/// What one `Variation` line of a variant changes on its part.
pub(crate) fn variation_fields(row: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let get = |key: &str| row.get(key).map_or("", String::as_str);
    let mut fields = BTreeMap::new();
    match get("Kind") {
        "0" | "" => {}
        "1" => {
            fields.insert(FIELD_FITTED.into(), "no".into());
        }
        "2" => {
            let known = ["Designator", "UniqueId", "Kind"];
            let rest = row
                .iter()
                .filter(|(k, v)| !known.contains(&k.as_str()) && !v.is_empty());
            let rest: Vec<String> = rest.map(|(k, v)| format!("{k}={v}")).collect();
            fields.insert(FIELD_ALTERNATE.into(), rest.join(", "));
        }
        other => {
            fields.insert("variation kind".into(), other.into());
        }
    }
    fields
}

/// `NetR3_1` is what Altium calls a net that nobody named, after one of its pins. If a
/// label or port on the net has that name, a person gave it.
fn is_made_up(net: &RawNet, logical: &BTreeMap<&str, &str>) -> bool {
    let after = |part: &str, number: &str| {
        let rest = net.name.strip_prefix("Net");
        let rest = rest.and_then(|r| r.strip_prefix(part));
        rest.and_then(|r| r.strip_prefix('_')) == Some(number)
    };
    let of_pin = |pin: &NetPin| {
        let own = logical.get(pin.part.as_str());
        after(&pin.part, &pin.number) || own.is_some_and(|part| after(part, &pin.number))
    };
    !net.labels.contains(&net.name) && net.pins.iter().any(of_pin)
}

/// The ids that several symbols have, taken from their parts. Those are then matched by
/// designator. A copied sheet has the ids of the first one.
pub(crate) fn drop_repeated_ids(
    ids: &mut BTreeMap<String, Vec<String>>,
    warnings: &mut Vec<Warning>,
) {
    let mut used_by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (designator, ids) in ids.iter() {
        for id in ids {
            used_by.entry(id).or_default().push(designator);
        }
    }
    let mut repeated = BTreeSet::new();
    for (id, parts) in used_by.into_iter().filter(|(_, parts)| parts.len() > 1) {
        let mut parts = parts;
        parts.dedup();
        let text = format!(
            "the id {id} is used more than once, on {}; such parts are matched by their number",
            parts.join(", ")
        );
        warnings.push(Warning::new(WarningKind::RepeatedId, id, text));
        repeated.insert(id.to_string());
    }
    for ids in ids.values_mut() {
        ids.retain(|id| !repeated.contains(id));
    }
}

impl Answer {
    fn put_back(&mut self, names: &Names) -> Result<(), ConvertError> {
        let put = |text: &mut String| {
            *text = names.plain(text)?;
            Ok::<(), ConvertError>(())
        };
        for sheet in &mut self.sheets {
            // The file is left as it is in the copy: that says which one it is.
            put(&mut sheet.name)?;
        }
        for part in &mut self.parts {
            let texts = [
                &mut part.designator,
                &mut part.logical,
                &mut part.value,
                &mut part.footprint,
                &mut part.symbol,
            ];
            texts
                .into_iter()
                .chain(part.parameters.values_mut())
                .try_for_each(put)?;
        }
        for net in &mut self.nets {
            let parts = net.pins.iter_mut().map(|p| &mut p.part);
            let texts = net.aliases.iter_mut().chain(&mut net.labels).chain(parts);
            texts.chain([&mut net.name]).try_for_each(put)?;
        }
        for variant in &mut self.variants {
            variant.not_fitted.iter_mut().try_for_each(put)?;
        }
        let said = self.errors.iter_mut().chain(&mut self.warnings);
        said.chain([&mut self.altium_monkey]).try_for_each(put)
    }

    fn finish(self) -> Result<AltiumNetlist, ConvertError> {
        let mut warnings: Vec<Warning> = self
            .warnings
            .iter()
            .map(|said| {
                let text = format!("altium_monkey: {said}");
                Warning::new(WarningKind::ToolMessage, said, text)
            })
            .collect();
        let sheet_count = self.sheets.len();
        let on_a_sheet = |sheet: &usize| *sheet < sheet_count;
        let of_parts = self.parts.iter().flat_map(|p| &p.units).map(|u| &u.sheet);
        let of_nets = self.nets.iter().flat_map(|n| &n.sheets);
        if !of_parts.chain(of_nets).all(on_a_sheet) {
            return bad("it uses a sheet that it does not list");
        }

        let long = |s: &&SheetUse| s.path.len().max(s.name.len()) > MAX_PATH;
        if let Some(sheet) = self.sheets.iter().find(long) {
            let start: String = sheet.name.chars().take(100).collect();
            return bad(format!(
                "the way to the sheet {start} is over {MAX_PATH} bytes"
            ));
        }
        let mut joined = Joined::new();
        let mut ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for part in &self.parts {
            let own = ids.entry(part.designator.clone()).or_default();
            for unit in part.units.iter().filter(|u| !u.id.is_empty()) {
                let path = &self.sheets[unit.sheet].path;
                joined
                    .add(path.len() + unit.id.len())
                    .map_err(ConvertError::Altium)?;
                own.push(format!("{path}\\{}", unit.id));
            }
        }
        drop_repeated_ids(&mut ids, &mut warnings);
        let logical: BTreeMap<&str, &str> = self
            .parts
            .iter()
            .map(|p| (p.designator.as_str(), p.logical.as_str()))
            .collect();

        let mut details = Details {
            annotation: self.annotation == "loaded",
            ..Details::default()
        };
        let mut nets: Vec<(&RawNet, Net)> = Vec::new();
        for (n, net) in self.nets.iter().enumerate() {
            for pin in &net.pins {
                let key = (pin.part.clone(), pin.id.clone());
                let on = details.pins.entry(key).or_default();
                on.push((pin.number.clone(), n));
            }
            let auto_named = is_made_up(net, &logical);
            let names = [&net.name].into_iter().chain(&net.aliases);
            details.nets.push(ListedNet {
                name: net.name.clone(),
                made_up: auto_named,
                names: names.chain(&net.labels).cloned().collect(),
                pins: net.pins.len(),
            });
            if net.pins.is_empty() || (auto_named && net.pins.len() == 1) {
                continue;
            }
            let pins = net.pins.iter().map(|p| Pin::new(&p.part, &p.number));
            nets.push((
                net,
                Net {
                    name: net.name.clone(),
                    auto_named,
                    pins: pins.collect(),
                },
            ));
        }
        let nets = self
            .told_apart(nets, &mut joined)
            .map_err(ConvertError::Altium)?;
        warnings.extend(pins_on_several(&nets));

        let mut parts = Vec::new();
        let mut units = BTreeMap::new();
        for part in &self.parts {
            parts.push(part.part(ids.get(&part.designator)));
            units.insert(part.designator.clone(), part.units.clone());
        }
        let circuit = Circuit::new(parts, nets)?;
        let mut variants: BTreeMap<String, Variant> = BTreeMap::new();
        for variant in &self.variants {
            if variants.contains_key(&variant.name) {
                return bad(format!("it has two variants named {}", variant.name));
            }
            let own = variant.fields(&circuit, &mut warnings);
            variants.insert(variant.name.clone(), own);
            let not_fitted = variant.not_fitted.iter().cloned().collect();
            details.not_fitted.insert(variant.name.clone(), not_fitted);
        }
        Ok(AltiumNetlist {
            circuit: circuit.with_variants(variants)?,
            version: self.altium_monkey,
            sheets: self.sheets,
            units,
            listed_nets: self.nets.len(),
            errors: self.errors,
            warnings,
            details,
        })
    }

    /// Nets of the same name that are not connected get the names of their sheets, and a
    /// number if that is not enough. With local net names that is a normal design.
    fn told_apart(
        &self,
        nets: Vec<(&RawNet, Net)>,
        joined: &mut Joined,
    ) -> Result<Vec<Net>, String> {
        let mut same: BTreeMap<String, Vec<(&RawNet, Net)>> = BTreeMap::new();
        for (raw, net) in nets {
            same.entry(net.name.clone()).or_default().push((raw, net));
        }
        // A name that is made here must not be one that a net already has.
        let mut taken: BTreeSet<String> = same.keys().cloned().collect();
        // Where the numbers after each name have got to.
        let mut numbers: BTreeMap<String, usize> = BTreeMap::new();
        let mut out = Vec::new();
        for (_, mut group) in same {
            if group.len() == 1 {
                out.extend(group.pop().map(|(_, net)| net));
                continue;
            }
            // In the order of their pins, so that it does not matter how they were listed.
            group.sort_by(|(_, a), (_, b)| a.pins.cmp(&b.pins));
            for (raw, mut net) in group {
                let on: BTreeSet<usize> = raw.sheets.iter().copied().collect();
                let shown = on.iter().take(SHEETS_IN_NAME);
                let shown = shown.map(|s| self.sheets[*s].name.as_str());
                let mut base = format!("{} (on ", net.name);
                for (n, sheet) in shown.enumerate() {
                    joined.add(base.len() + sheet.len())?;
                    base += if n > 0 { ", " } else { "" };
                    base += sheet;
                }
                base += match on.len() > SHEETS_IN_NAME {
                    true => " and others)",
                    false => ")",
                };
                let mut name = base.clone();
                let next = numbers.entry(base.clone()).or_insert(1);
                while !taken.insert(name.clone()) {
                    *next += 1;
                    name = format!("{base} ({next})");
                }
                net.name = name;
                out.push(net);
            }
        }
        Ok(out)
    }
}

impl RawPart {
    fn part(&self, ids: Option<&Vec<String>>) -> Part {
        let mut fields: BTreeMap<String, String> = self
            .parameters
            .iter()
            .map(|(name, text)| (parameter_field(name), text.clone()))
            .collect();
        for (name, text) in [
            (FIELD_VALUE, self.value.as_str()),
            (FIELD_FOOTPRINT, &self.footprint),
            (FIELD_SYMBOL, &self.symbol),
            (FIELD_FITTED, "yes"),
        ] {
            fields.insert(name.into(), text.into());
        }
        let mut pins: BTreeMap<&str, (BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
        for pin in &self.pins {
            // A number can be on several pins of one symbol.
            let (names, types) = pins.entry(&pin.number).or_default();
            names.insert(&pin.name);
            types.insert(&pin.electrical);
        }
        let join = |s: &BTreeSet<&str>| s.iter().copied().collect::<Vec<_>>().join(" / ");
        for (number, (_, types)) in &pins {
            fields.insert(format!("pin {number} type"), join(types));
        }
        Part {
            designator: self.designator.clone(),
            ids: ids.into_iter().flatten().cloned().collect(),
            fields,
            pins: pins
                .iter()
                .map(|(number, (names, _))| (number.to_string(), join(names)))
                .collect(),
        }
    }
}

impl RawVariant {
    fn fields(&self, circuit: &Circuit, warnings: &mut Vec<Warning>) -> Variant {
        let mut out = Variant::new();
        let mut add = |designator: &str, fields: BTreeMap<String, String>| {
            if circuit.parts().contains_key(designator) {
                out.entry(designator.into()).or_default().extend(fields);
            } else {
                warnings.push(unknown_in_variant(&self.name, designator));
            }
        };
        let get =
            |row: &BTreeMap<String, String>, key: &str| row.get(key).cloned().unwrap_or_default();
        for row in &self.changes {
            add(&get(row, "Designator"), variation_fields(row));
        }
        for designator in &self.not_fitted {
            let no = [(FIELD_FITTED.to_string(), "no".to_string())];
            add(designator, no.into());
        }
        for row in &self.parameters {
            let field = parameter_field(&get(row, "ParameterName"));
            let change = [(field, get(row, "VariantValue"))];
            add(&get(row, "Designator"), change.into());
        }
        out
    }
}

/// Altium keeps what a variant said about a part that is gone.
pub(crate) fn unknown_in_variant(variant: &str, designator: &str) -> Warning {
    let text = format!(
        "variant {variant} has an entry for {designator}, which is not in the design; it is not \
         compared"
    );
    Warning::new(WarningKind::NotCompared, designator, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use etchy_circuit::{compare, NetKind};
    use serde_json::{json, Value};

    fn part(designator: &str, id: &str, pins: &[&str]) -> Value {
        let pins: Vec<Value> = pins
            .iter()
            .map(|n| json!({"number": n, "name": format!("P{n}"), "type": "PASSIVE"}))
            .collect();
        json!({
            "designator": designator, "logical": designator, "value": "1k",
            "footprint": "R0402", "symbol": "RES", "parameters": {"Comment": "1k", "MPN": "X"},
            "units": [{"sheet": 0, "id": id, "unit": 1}], "pins": pins,
        })
    }

    /// Pins are written `R1.2`, and the id of a pin is the same text.
    fn net(name: &str, labels: &[&str], sheets: &[usize], pins: &[&str]) -> Value {
        let pins: Vec<Value> = pins
            .iter()
            .map(|p| {
                let (part, number) = p.split_once('.').unwrap();
                json!({"part": part, "number": number, "id": p})
            })
            .collect();
        json!({"name": name, "aliases": [], "labels": labels, "sheets": sheets, "pins": pins})
    }

    fn answer(parts: Vec<Value>, nets: Vec<Value>) -> Value {
        json!({
            "format": 1, "altium_monkey": "2026.11.26", "annotation": "absent",
            "sheets": [
                {"file": "main.SchDoc", "path": "", "name": "main"},
                {"file": "io.SchDoc", "path": "\\AAAA", "name": "main\\IO"},
            ],
            "parts": parts, "nets": nets, "variants": [], "errors": [], "warnings": [],
        })
    }

    fn try_read(answer: &Value) -> Result<AltiumNetlist, ConvertError> {
        read_altium_json(answer.to_string().as_bytes())
    }

    fn read(answer: &Value) -> AltiumNetlist {
        try_read(answer).unwrap()
    }

    fn error(answer: &Value) -> String {
        try_read(answer).unwrap_err().to_string()
    }

    fn pins(n: &AltiumNetlist, net: &str) -> Vec<String> {
        n.circuit.nets()[net]
            .pins
            .iter()
            .map(Pin::to_string)
            .collect()
    }

    fn two() -> Vec<Value> {
        vec![part("R1", "A", &["1", "2"]), part("R2", "B", &["1", "2"])]
    }

    #[test]
    fn reads_parts_fields_pins_and_nets() {
        let n = read(&answer(
            two(),
            vec![net("VCC", &["VCC"], &[0], &["R1.1", "R2.1"])],
        ));
        assert_eq!(n.version, "2026.11.26");
        let r1 = &n.circuit.parts()["R1"];
        let field = |name: &str| r1.fields[name].as_str();
        assert_eq!(field(FIELD_VALUE), "1k");
        assert_eq!(field(FIELD_FOOTPRINT), "R0402");
        assert_eq!(field(FIELD_SYMBOL), "RES");
        assert_eq!(field(FIELD_FITTED), "yes");
        assert_eq!(field("MPN"), "X");
        assert_eq!(field("pin 1 type"), "PASSIVE");
        assert_eq!(r1.pins["2"], "P2");
        assert_eq!(r1.ids, ["\\A".to_string()].into());
        assert_eq!(pins(&n, "VCC"), ["R1.1", "R2.1"]);
        assert!(!n.circuit.nets()["VCC"].auto_named);
        assert!(n.warnings.is_empty() && n.errors.is_empty());
    }

    #[test]
    fn two_nets_with_one_name_are_both_kept() {
        let nets = vec![
            net("CLK", &["CLK"], &[0], &["R1.1", "R2.1"]),
            net("CLK", &["CLK"], &[1], &["R1.2", "R2.2"]),
        ];
        let n = read(&answer(two(), nets.clone()));
        assert_eq!(pins(&n, "CLK (on main)"), ["R1.1", "R2.1"]);
        assert_eq!(pins(&n, "CLK (on main\\IO)"), ["R1.2", "R2.2"]);
        // The order does not matter, and on one sheet they get a number.
        let same = |a: usize, b: usize| {
            let mut nets = vec![nets[a].clone(), nets[b].clone()];
            for net in &mut nets {
                net["sheets"] = json!([0]);
            }
            read(&answer(two(), nets)).circuit
        };
        assert_eq!(same(0, 1), same(1, 0));
        let names: Vec<_> = same(0, 1).nets().keys().cloned().collect();
        assert_eq!(names, ["CLK (on main)", "CLK (on main) (2)"]);
        // A net that is really called that keeps its name.
        let mut three = nets.clone();
        three.push(net("CLK (on main)", &["CLK (on main)"], &[0], &["R1.1"]));
        assert_eq!(read(&answer(two(), three)).circuit.nets().len(), 3);
    }

    #[test]
    fn a_pin_that_moves_between_nets_of_one_name_is_a_change() {
        let with = |a: &[&str], b: &[&str]| {
            let nets = vec![net("CLK", &["CLK"], &[0], a), net("CLK", &["CLK"], &[1], b)];
            read(&answer(two(), nets)).circuit
        };
        let old = with(&["R1.1", "R2.1"], &["R1.2", "R2.2"]);
        let new = with(&["R1.1", "R2.2"], &["R1.2", "R2.1"]);
        let c = compare(&old, &new).unwrap();
        assert!(c
            .nets
            .changes
            .iter()
            .any(|n| n.kind == NetKind::Connections));
    }

    #[test]
    fn made_up_names_are_recognised() {
        let name = |name: &str, labels: &[&str]| {
            let n = read(&answer(
                two(),
                vec![net(name, labels, &[0], &["R1.1", "R2.1"])],
            ));
            n.circuit.nets()[name].auto_named
        };
        assert!(name("NetR1_1", &[]));
        assert!(name("NetR2_1", &["OTHER"]));
        // Typed by a person, or not a pin of this net.
        assert!(!name("NetR1_1", &["NetR1_1"]));
        assert!(!name("NetR1_2", &[]));
        assert!(!name("NetR3_1", &[]));
        assert!(!name("Network", &[]));
        // In a channel, Altium can use the number the part has on the sheet.
        let mut parts = two();
        parts[0]["designator"] = "R1_CH2".into();
        let n = read(&answer(
            parts,
            vec![net("NetR1_1", &[], &[0], &["R1_CH2.1", "R2.1"])],
        ));
        assert!(n.circuit.nets()["NetR1_1"].auto_named);
    }

    #[test]
    fn a_lonely_pin_is_unconnected_unless_it_is_named() {
        let nets = vec![
            net("NetR1_1", &[], &[0], &["R1.1"]),
            net("TP", &["TP"], &[0], &["R1.2"]),
            net("NetR2_1", &["NetR2_1"], &[0], &["R2.1"]),
            net("GND", &["GND"], &[0], &[]),
        ];
        let n = read(&answer(two(), nets));
        let names: Vec<_> = n.circuit.nets().keys().cloned().collect();
        assert_eq!(names, ["NetR2_1", "TP"]);
        assert_eq!(n.listed_nets, 4);
    }

    #[test]
    fn a_part_listed_twice_is_an_error() {
        let parts = vec![part("R1", "A", &["1"]), part("R1", "B", &["1"])];
        assert!(error(&answer(parts, vec![])).contains("two parts are both numbered R1"));
        let e = error(&answer(vec![part("R?", "A", &["1"])], vec![]));
        assert!(e.contains("not numbered yet"), "{e}");
    }

    #[test]
    fn a_pin_number_used_twice_holds_both_nets() {
        let mut parts = two();
        parts[0]["pins"] = json!([
            {"number": "1", "name": "A", "type": "INPUT"},
            {"number": "1", "name": "B", "type": "INPUT"},
        ]);
        let nets = vec![
            net("X", &["X"], &[0], &["R1.1", "R2.1"]),
            net("Y", &["Y"], &[0], &["R1.1", "R2.2"]),
        ];
        let n = read(&answer(parts, nets));
        assert_eq!(n.circuit.parts()["R1"].pins["1"], "A / B");
        assert_eq!(n.warnings.len(), 1);
        assert_eq!(n.warnings[0].text, "pin R1.1 is on 2 nets: X, Y");
    }

    #[test]
    fn a_pin_of_an_unknown_part_is_an_error() {
        let nets = |pin: &str| vec![net("X", &["X"], &[0], &[pin, "R1.1"])];
        assert!(error(&answer(two(), nets("R9.1"))).contains("R9.1"));
        assert!(error(&answer(two(), nets("R2.9"))).contains("R2.9"));
    }

    #[test]
    fn repeated_ids_fall_back_to_designators() {
        let n = read(&answer(
            vec![
                part("R1", "A", &["1"]),
                part("R2", "A", &["1"]),
                part("R3", "C", &["1"]),
            ],
            vec![],
        ));
        let ids = |p: &str| n.circuit.parts()[p].ids.len();
        assert_eq!([ids("R1"), ids("R2"), ids("R3")], [0, 0, 1]);
        assert_eq!(n.warnings[0].kind, WarningKind::RepeatedId);
        assert!(n.warnings[0].text.contains("R1, R2"));
        // The same id on another sheet is another part.
        let mut other = part("R2", "A", &["1"]);
        other["units"][0]["sheet"] = 1.into();
        let n = read(&answer(vec![part("R1", "A", &["1"]), other], vec![]));
        assert!(n.warnings.is_empty());
        assert_eq!(
            n.circuit.parts()["R2"].ids,
            ["\\AAAA\\A".to_string()].into()
        );
    }

    #[test]
    fn variants_are_read() {
        let mut a = answer(two(), vec![]);
        a["variants"] = json!([{
            "name": "Lite", "not_fitted": ["R1"],
            "changes": [
                {"Designator": "R1", "Kind": "1", "AlternatePart": ""},
                {"Designator": "R2", "Kind": "2", "AlternatePart": "BIG", "Lib": "", "Item": "5"},
                {"Designator": "R9", "Kind": "1"},
            ],
            "parameters": [
                {"Designator": "R1", "ParameterName": "Comment", "VariantValue": "2k"},
                {"Designator": "R1", "ParameterName": "MPN", "VariantValue": "Y"},
            ],
        }]);
        let n = read(&a);
        let lite = &n.circuit.variants()["Lite"];
        assert_eq!(lite["R1"][FIELD_FITTED], "no");
        assert_eq!(lite["R1"][FIELD_VALUE], "2k");
        assert_eq!(lite["R1"]["MPN"], "Y");
        assert_eq!(lite["R2"][FIELD_ALTERNATE], "AlternatePart=BIG, Item=5");
        assert_eq!(n.warnings.len(), 1);
        assert!(n.warnings[0].text.contains("R9"));
        a["variants"] = json!([
            {"name": "A", "not_fitted": [], "changes": [], "parameters": []},
            {"name": "A", "not_fitted": [], "changes": [], "parameters": []},
        ]);
        assert!(error(&a).contains("two variants named A"));
    }

    #[test]
    fn a_users_parameter_never_replaces_etchys_field() {
        for name in [
            "value",
            "footprint",
            "kind",
            "units",
            "pin 1 type",
            "value (unit B)",
            "MPN (copy 2)",
            "value (field)",
        ] {
            assert_eq!(parameter_field(name), format!("{name} (field)"));
        }
        for name in ["Value", "MPN", "notes (field)", "Pin count"] {
            assert_eq!(parameter_field(name), name);
        }
        assert_eq!(parameter_field("Comment"), FIELD_VALUE);
    }

    #[test]
    fn messages_are_kept() {
        let mut a = answer(two(), vec![]);
        a["errors"] = json!(["e1"]);
        a["warnings"] = json!(["w1"]);
        let n = read(&a);
        assert_eq!(n.errors, ["e1"]);
        assert_eq!(n.warnings[0].text, "altium_monkey: w1");
    }

    #[test]
    fn unknown_format_is_an_error() {
        let mut a = answer(two(), vec![]);
        a["format"] = 2.into();
        assert!(error(&a).contains("unknown format 2"));
        a.as_object_mut().unwrap().remove("format");
        assert!(error(&a).contains("format"));
        let mut a = answer(two(), vec![]);
        a.as_object_mut().unwrap().remove("nets");
        assert!(error(&a).contains("nets"));
        let mut a = answer(two(), vec![]);
        a["parts"][0]["units"][0]["sheet"] = 7.into();
        assert!(error(&a).contains("does not list"));
        assert!(error(&answer(vec![], vec![])).contains("no parts"));
    }

    #[test]
    fn truncated_json_is_an_error() {
        let whole = answer(two(), vec![net("X", &["X"], &[0], &["R1.1"])]).to_string();
        for end in 0..whole.len() {
            assert!(read_altium_json(&whole.as_bytes()[..end]).is_err(), "{end}");
        }
        assert!(read_altium_json(format!("{whole} x").as_bytes()).is_err());
    }

    #[test]
    fn a_short_answer_can_not_come_to_much() {
        let long = "x".repeat(MAX_PATH);
        let with = |sheet: Value, parts: Vec<Value>, nets: Vec<Value>| {
            let mut a = answer(parts, nets);
            a["sheets"][1] = sheet;
            a
        };
        let sheet = |path: &str, name: &str| json!({"file": "f", "path": path, "name": name});
        for sheet in [
            sheet(&(long.clone() + "x"), ""),
            sheet("", &(long.clone() + "x")),
        ] {
            let e = error(&with(sheet, two(), vec![]));
            assert!(e.contains("over 4000 bytes"), "{e}");
        }
        // One long path on very many units.
        let units: Vec<Value> = (0..30_000)
            .map(|n| json!({"sheet": 1, "id": n.to_string(), "unit": n}))
            .collect();
        let mut parts = two();
        parts[0]["units"] = units.into();
        let e = error(&with(sheet(&long, ""), parts, vec![]));
        assert!(e.contains("over 100 MB"), "{e}");
        // One long name on very many nets that are called the same.
        let many = vec![net("CLK", &["CLK"], &[1], &["R1.1"]); 30_000];
        let e = error(&with(sheet("", &long), two(), many));
        assert!(e.contains("over 100 MB"), "{e}");
        // A net on many sheets names the first few.
        let mut a = answer(
            two(),
            vec![
                net("CLK", &["CLK"], &[0, 1, 2, 3], &["R1.1"]),
                net("CLK", &["CLK"], &[0], &["R1.2"]),
            ],
        );
        for name in ["c", "d"] {
            a["sheets"].as_array_mut().unwrap().push(sheet("", name));
        }
        let n = read(&a);
        assert!(n
            .circuit
            .nets()
            .contains_key("CLK (on main, main\\IO, c and others)"));
    }

    #[test]
    fn sizes_are_limited() {
        let text = answer(two(), vec![]).to_string();
        let read = |bytes, parts, pins| {
            let limits = Limits { bytes, parts, pins };
            read_with_limits(text.as_bytes(), &limits, None)
        };
        assert!(read(100_000, 2, 4).is_ok());
        for got in [read(100, 2, 4), read(100_000, 1, 4), read(100_000, 2, 3)] {
            assert!(got.unwrap_err().to_string().contains("over"));
        }
        let deep = "[".repeat(1_000_000);
        assert!(read_altium_json(deep.as_bytes()).is_err());
    }
}
