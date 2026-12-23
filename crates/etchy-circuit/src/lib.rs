//! Compares two revisions of a circuit: its parts, their fields and its nets.
//!
//! This crate is pure logic. It reads no files, starts no programs and prints
//! nothing.

mod model;
pub mod nets;
pub mod parts;
#[cfg(test)]
mod testing;

pub use model::{
    Circuit, CircuitError, Net, Part, Pin, FIELD_FITTED, FIELD_FOOTPRINT, FIELD_ON_BOARD,
    FIELD_SYMBOL, FIELD_VALUE,
};
pub use nets::{NetChange, NetChanges, NetKind, SheetRename};
pub use parts::PartChange;
