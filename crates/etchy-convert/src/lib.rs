//! Reads native design files by running the design tool the user already has.
//!
//! An exit code of 0 is not taken as proof that a tool read everything: etchy
//! reads the sheet files itself and checks the tool's answer against them.

#[cfg(target_arch = "wasm32")]
compile_error!("etchy-convert runs other programs, so it can't be built for the web");

mod altium;
mod altium_fields;
#[doc(hidden)]
pub mod altium_joins;
mod altium_load;
mod altium_project;
mod altium_rule;
mod altium_sheet;
mod altium_text;
mod altium_tree;
mod board_nets;
mod error;
mod kicad;
mod kinds;
mod names;
mod netlist;
mod opening;
mod python;
mod sheets;
#[cfg(any(test, feature = "test-tools"))]
#[doc(hidden)]
pub mod testing;
mod tool;
mod units;
mod variables;
mod work;

pub use altium::{read_altium_json, AltiumNetlist, SheetUse, UnitUse};
pub use altium_load::load_altium;
pub use altium_project::{read_project, AltiumProject};
pub use board_nets::{altium_board_nets, kicad_board_nets, BoardNets};
pub use error::ConvertError;
pub use kicad::{
    compare_schematics, design_files, design_folders, is_schematic, load_schematic,
    not_supported_yet, Schematic,
};
pub use kinds::{find_tool, is_altium, load_design, same_kind};
pub use netlist::{read_kicad_netlist, Netlist};
pub use opening::stays_here;
pub use python::{find_altium_python, find_altium_python_in};
pub use sheets::{read_sheets, schematic_root, SheetTree};
pub use tool::{find_kicad, run, Cancel, FindOptions, Output, Tool};
#[doc(hidden)]
pub use tool::{find_kicad_in, Places};
