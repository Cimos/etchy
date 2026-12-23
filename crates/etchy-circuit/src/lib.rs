//! Compares two revisions of a circuit: its parts, their fields and its nets.
//!
//! This crate is pure logic. It reads no files, starts no programs and prints
//! nothing.

mod model;
mod nets;
mod parts;
mod rebuild;
mod report;
#[cfg(test)]
mod testing;

pub use model::{
    Circuit, CircuitError, Net, Part, Pin, FIELD_FITTED, FIELD_FOOTPRINT, FIELD_ON_BOARD,
    FIELD_SYMBOL, FIELD_VALUE,
};
pub use nets::{NetChange, NetChanges, NetKind, SheetRename};
pub use parts::PartChange;
#[doc(hidden)]
pub use rebuild::check_for_tests;
pub use rebuild::{compare, CompareError, Comparison};
pub use report::{CircuitReport, SideInfo};
