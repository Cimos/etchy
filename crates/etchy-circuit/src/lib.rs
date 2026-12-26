//! Compares two revisions of a circuit: its parts, their fields and its nets.
//!
//! This crate is pure logic. It reads no files, starts no programs and prints
//! nothing.

mod board_check;
mod board_report;
mod marks;
mod model;
mod nets;
mod parts;
mod rebuild;
mod report;
mod sheet;
#[cfg(test)]
mod testing;
mod variants;
mod warnings;

pub use board_check::{check_board, BoardCheck, BoardNet, BoardPins, Mismatch, PinGroup};
pub use board_report::{BoardLines, BoardResult};
pub use marks::{PinMark, RowMarks, SideMarks, Sign};
pub use model::{
    Circuit, CircuitError, Net, Part, Pin, Variant, FIELD_FITTED, FIELD_FOOTPRINT, FIELD_ON_BOARD,
    FIELD_SYMBOL, FIELD_VALUE,
};
pub use nets::{NetChange, NetChanges, NetKind, SheetRename};
pub use parts::PartChange;
#[doc(hidden)]
pub use rebuild::check_for_tests;
pub use rebuild::{compare, CompareError, Comparison};
pub use report::{clean, CircuitReport, Row, RowDetail, Section, SectionKind, SideInfo};
pub use sheet::{
    trace, NameKind, Place, PlacedName, PlacedPin, PlacedSheet, PlacedSymbol, Point, Sheet, Spot,
    Traced,
};
pub use variants::VariantChange;
pub use warnings::{grouped, Warning, WarningKind};
