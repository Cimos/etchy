//! Reads one board file for a comparison: what is drawn, what is missing, and the objects.

use etchy_core::Board;

use crate::{
    as_board, draw, millimetres, objects, parse, version_profile, without_drawings, Error, Object,
    UNFILLED,
};

/// What read a board, for reports. The same for both sides, whatever KiCad saved them.
pub const READER: &str = "etchy's own reader";

/// Why nobody can say if a change is hidden by copper that is out of date.
pub const FILL_NOT_CHECKED: &str = "etchy's own reader can't check if the copper fill is up to \
    date. Fill all zones in KiCad (B) before you save";

/// One board, ready to be compared.
#[derive(Clone, Debug)]
pub struct LoadedBoard {
    pub board: Board,
    /// Or why they can't be listed. The drawn layers are right without them.
    pub objects: Result<Vec<Object>, Error>,
    /// The KiCad that saved it, such as 9.
    pub saved_by: u8,
    /// Drawings with something on them that are not compared.
    pub left_out: Vec<String>,
    /// What is in the file and not in the board.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoadError {
    /// A zone that KiCad never filled, and the layer.
    Unfilled(Option<String>),
    Board(Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unfilled(layer) => {
                let on = layer
                    .as_ref()
                    .map(|l| format!(" on {l}"))
                    .unwrap_or_default();
                write!(
                    f,
                    "a zone was never filled{on}. Fill all zones in KiCad (B) and save"
                )
            }
            Self::Board(e) => write!(f, "{READER}: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<Error> for LoadError {
    fn from(e: Error) -> Self {
        Self::Board(e)
    }
}

/// Reads a `.kicad_pcb` file.
///
/// # Errors
/// If it can't be read, or has a zone without copper and that is not allowed.
pub fn load(bytes: &[u8], allow_unfilled_zones: bool) -> Result<LoadedBoard, LoadError> {
    let parsed = parse(bytes)?;
    let saved_by = version_profile(&parsed)?.producer_major;
    let drawn = draw(&parsed)?;
    let mut board = as_board(&drawn);
    let left_out = without_drawings(&mut board);
    let mut warnings = Vec::new();
    for gap in &drawn.not_drawn {
        if gap.reason == UNFILLED && !allow_unfilled_zones {
            return Err(LoadError::Unfilled(gap.layer.clone()));
        }
        // What is missing on a layer that is not compared does not matter.
        if gap.layer.as_ref().is_some_and(|l| left_out.contains(l)) {
            continue;
        }
        let on = gap
            .layer
            .as_ref()
            .map(|l| format!(" on {l}"))
            .unwrap_or_default();
        warnings.push(format!(
            "not drawn: {} x {}{on}: {}",
            gap.count, gap.record, gap.reason
        ));
    }
    if let Some(at) = drawn.open_ends.first() {
        warnings.push(format!(
            "the outline of the board has {} open ends, the first at {}, {}",
            drawn.open_ends.len(),
            millimetres(at.x),
            millimetres(-at.y),
        ));
    }
    Ok(LoadedBoard {
        board,
        objects: objects(&parsed),
        saved_by,
        left_out,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(body: &str) -> Vec<u8> {
        let layers = r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user) (49 "F.Fab" user))"#;
        let head = "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))";
        format!("{head} {layers} (setup) {body})").into_bytes()
    }

    #[test]
    fn what_is_missing_is_a_warning_or_an_error() {
        let line = |layer: &str, style: &str| {
            format!("(gr_line (start 0 0) (end 9 0) (stroke (width 1) (type {style})) (layer \"{layer}\"))")
        };
        // It is missing on a drawing that is left out anyway, as something else is on it.
        let drawing = line("F.Fab", "solid") + &line("F.Fab", "dash");
        let loaded = load(&board(&drawing), false).unwrap();
        assert_eq!(loaded.left_out, ["F.Fab"]);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let loaded = load(&board(&line("F.Cu", "dash")), false).unwrap();
        assert!(loaded.warnings[0].contains("dashed") && loaded.warnings[0].contains("F.Cu"));
        let loaded = load(&board(&line("Edge.Cuts", "solid")), false).unwrap();
        assert!(loaded.warnings[0].contains("2 open ends, the first at 0, 0"));

        let zone = "(zone (net 0) (net_name \"\") (layer \"F.Cu\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let error = load(&board(zone), false).unwrap_err();
        assert_eq!(error, LoadError::Unfilled(Some("F.Cu".into())));
        assert_eq!(load(&board(zone), true).unwrap().warnings.len(), 1);
    }
}
