//! What altium_monkey is known to join.
//!
//! It does not join everything that Altium does, and says nothing about the rest. So for
//! buses, harnesses and what goes with them there is a table: every two kinds of things
//! were drawn where they can meet, and it says whether altium_monkey put the pins of both
//! on one net. `altium_rule.rs` refuses a design with a meeting that is not in the table
//! as joined. `tests/real_altium.rs` draws all of it again and compares.

use std::collections::HashMap;
use std::sync::OnceLock;

macro_rules! names {
    ($(#[$about:meta])* $type:ident: $($(#[$of:meta])* $name:ident = $text:expr;)*) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $type { $($(#[$of])* $name),* }

        impl $type {
            pub const ALL: [Self; [$(Self::$name),*].len()] = [$(Self::$name),*];

            /// As in the table.
            pub fn text(self) -> &'static str {
                match self { $(Self::$name => $text),* }
            }
        }
    };
}

names! {
    /// A thing at a point of a sheet.
    Kind:
    BusEnd = "end of a bus";
    BusMiddle = "middle of a bus";
    RangeLabel = "label of a range";
    RangePort = "port of a range";
    RangeEntry = "sheet entry of a range";
    RangeHarnessEntry = "harness entry of a range";
    RangeOffSheet = "off-sheet connector of a range";
    HarnessEnd = "end of a harness line";
    HarnessMiddle = "middle of a harness line";
    Connector = "harness connector";
    HarnessPort = "port with a harness type";
    HarnessSheetEntry = "sheet entry with a harness type";
    NestedHarnessEntry = "harness entry with a harness type";
    BusEntry = "bus entry";
    NamedWire = "end of a wire with a label";
    NamedWireMiddle = "middle of a wire with a label";
    Wire = "end of a wire";
    WireMiddle = "middle of a wire";
    Pin = "pin";
    Label = "label";
    PowerPort = "power port";
    OffSheet = "off-sheet connector";
    Port = "port";
    SheetEntry = "sheet entry";
    HarnessEntry = "harness entry";
    Junction = "junction";
}

names! {
    /// Where two things meet.
    Place:
    Touch = "touching";
    OffGrid = "touching, off the grid";
    OnBus = "on one bus";
    OnHarness = "on one harness line";
    OnTapped = "on one harness line with a connector";
    OnlyThere = "on one harness line, and the label nowhere else";
    OnWire = "on one wire";
    Below = "sheet entry and port below";
    BelowRepeat = "sheet entry and port below, repeated";
    BelowFlat = "sheet entry and port below, flat or global";
    SameSheet = "same name on one sheet";
    Across = "same name on two sheets";
    Through = "both ends of a port";
    PartOfRange = "ranges that overlap";
    Member = "range and the name of one member";
    OtherEntries = "harness connectors with other entries";
    Twice = "one name twice on one line";
    OneLine = "several names on one line";
    Unnamed = "bus entries on a bus without a label";
}

/// How the sheets of a project are joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Through the entries of sheet symbols: a hierarchical project, or an automatic one
    /// that has entries.
    Entries,
    /// Through ports of one name.
    Ports,
}

/// What came out for one drawing in each scope: joined or not, or not drawn.
pub type Row = [Option<bool>; 2];

/// One line for each place and pair, with the scopes in the order of [`Scope`].
pub const TABLE: &str = include_str!("altium_joins.txt");

pub fn cell(joined: Option<bool>) -> &'static str {
    match joined {
        Some(true) => "joined",
        Some(false) => "not joined",
        None => "-",
    }
}

type Table = HashMap<(Place, Kind, Kind), Row>;

/// The table by place and pair, with the kinds in the order of [`Kind::ALL`].
pub fn table() -> &'static Table {
    static TABLE_READ: OnceLock<Table> = OnceLock::new();
    TABLE_READ.get_or_init(|| {
        let line = |line: &str| {
            let mut parts = line.split(" | ");
            let mut next = || parts.next().unwrap_or_default();
            let place = next();
            let place = Place::ALL.into_iter().find(|p| p.text() == place)?;
            let mut kind = || {
                let text = next();
                Kind::ALL.into_iter().find(|k| k.text() == text)
            };
            let (a, b) = (kind()?, kind()?);
            let mut joined = || match next() {
                "joined" => Some(true),
                "not joined" => Some(false),
                _ => None,
            };
            Some(((place, a.min(b), a.max(b)), [joined(), joined()]))
        };
        TABLE.lines().filter_map(line).collect()
    })
}

/// Whether these are known to be joined. What was not drawn is not.
pub fn are_joined(place: Place, a: Kind, b: Kind, scope: Scope) -> bool {
    let row = table().get(&(place, a.min(b), a.max(b)));
    row.is_some_and(|row| row[scope as usize] == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_table_is_read() {
        let lines = TABLE.lines().filter(|l| !l.starts_with('#')).count();
        assert_eq!(table().len(), lines);
        assert!(lines > 350);
    }

    /// `ETCHY_WRITE_JOINS=1` writes it there.
    #[test]
    fn the_documentation_has_the_same_table() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/TRUST.md");
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("\r\n", "\n");
        let start = "<!-- joins: written by a test, see CONTRIBUTING.md -->\n";
        let (before, rest) = text.split_once(start).unwrap();
        let (table, after) = rest.split_once("<!-- end of joins -->").unwrap();
        let wanted = format!("\n{}\n", crate::testing::joins::doc_table());
        if std::env::var_os("ETCHY_WRITE_JOINS").is_some() {
            let text = format!("{before}{start}{wanted}<!-- end of joins -->{after}");
            std::fs::write(file, text).unwrap();
            return;
        }
        assert!(table == wanted, "docs/TRUST.md has another table");
    }

    #[test]
    fn what_was_not_drawn_is_not_joined() {
        let joined = |a, b| are_joined(Place::Touch, a, b, Scope::Entries);
        assert!(joined(Kind::BusEnd, Kind::RangePort) && joined(Kind::RangePort, Kind::BusEnd));
        assert!(!joined(Kind::BusEnd, Kind::HarnessEnd));
        assert!(!joined(Kind::BusEnd, Kind::Pin));
    }
}
