//! Which tool reads which design.

use std::path::{Path, PathBuf};

use crate::kicad::load_kicad;
use crate::sheets::has_extension;
use crate::{
    find_altium_python, find_kicad, load_altium, Cancel, ConvertError, FindOptions, Schematic, Tool,
};

/// Whether a path is named like an Altium project, or like one of its sheets: that is
/// refused with the name of its project.
pub fn is_altium(path: &Path) -> bool {
    has_extension(path, "PrjPcb") || has_extension(path, "SchDoc")
}

/// Finds the tool that reads this design. [`FindOptions::explicit`] has to be one for
/// that kind.
pub fn find_tool(design: &Path, options: &FindOptions) -> Result<Tool, ConvertError> {
    match is_altium(design) {
        true => find_altium_python(options),
        false => find_kicad(options),
    }
}

/// Reads a KiCad schematic or an Altium project. `forbidden` are the folders of all
/// designs being compared: nothing that runs is loaded from them.
pub fn load_design(
    path: &Path,
    tool: &Tool,
    forbidden: &[PathBuf],
    cancel: &Cancel,
) -> Result<Schematic, ConvertError> {
    match is_altium(path) {
        true => load_altium(path, tool, forbidden, cancel),
        false => load_kicad(path, tool, forbidden, cancel),
    }
}

/// An error if one design is from KiCad and the other from Altium.
pub fn same_kind(old: &Path, new: &Path) -> Result<(), ConvertError> {
    if is_altium(old) == is_altium(new) {
        return Ok(());
    }
    Err(ConvertError::Design(format!(
        "a KiCad schematic can't be compared with an Altium one: {} and {}",
        old.display(),
        new.display()
    )))
}
