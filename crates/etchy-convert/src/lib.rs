//! Reads native design files by running the design tool the user already has.
//!
//! An exit code of 0 is not taken as proof that a tool read everything: etchy
//! reads the sheet files itself and checks the tool's answer against them.

#[cfg(target_arch = "wasm32")]
compile_error!("etchy-convert runs other programs, so it can't be built for the web");

mod board;
mod board_copy;
mod board_plan;
mod error;
mod fills;
mod kicad;
mod names;
mod netlist;
mod opening;
mod sheets;
mod text_values;
mod tool;
mod units;
mod variables;

pub use board::{
    all_stale_fills, board_and_settings, board_files, board_folders, compare_designs, how_read,
    is_about_stale_fill, is_board, load_board, match_drills, missing_drills, text_is_drawn,
    BoardOptions, DesignFacts, DesignNotes, NativeBoard, TextChange, STALE_RESULT,
};
pub use board_plan::{plan_board, BoardPlan, UnfilledZone};
pub use error::ConvertError;
pub use kicad::{
    compare_schematics, design_files, design_folders, is_schematic, load_schematic,
    not_supported_yet, Schematic,
};
pub use netlist::{read_kicad_netlist, Netlist};
pub use opening::stays_here;
pub use sheets::{read_sheets, schematic_root, SheetTree};
pub use tool::{find_kicad, run, Cancel, FindOptions, Output, Tool};
#[doc(hidden)]
pub use tool::{find_kicad_in, Places};
