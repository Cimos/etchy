//! Reads one board file for a comparison: what is drawn, what is missing, and the objects.

use std::collections::BTreeMap;

use etchy_core::Board;

use crate::{
    as_board, board::is_drawing, draw::is_kept_free, draw_compared, list_name, millimetres,
    objects, parse, version_profile, without_drawings, Error, Node, Object, UNFILLED,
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
    /// Whether there is a zone that KiCad fills, so that its fill can be out of date.
    pub has_fills: bool,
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
    let drawn = draw_compared(&parsed)?;
    let mut board = as_board(&drawn);
    let mut left_out = without_drawings(&mut board);
    let is_made = |name: &String| {
        let mut layers = drawn.layers.iter().map(|l| &l.layer);
        let own = layers.find(|l| l.internal_name == *name);
        own.is_none_or(|l| !is_drawing(&l.kind))
    };
    let is_compared = |name: &String| board.layers.iter().any(|l| l.label == *name);
    let mut warnings = Vec::new();
    for gap in &drawn.not_drawn {
        let is_needed = gap.layer.as_ref().is_none_or(is_compared);
        if gap.reason == UNFILLED && is_needed && !allow_unfilled_zones {
            return Err(LoadError::Unfilled(gap.layer.clone()));
        }
        // What is missing on a layer that is not compared does not matter, but there is something.
        if let Some(name) = gap.layer.as_ref().filter(|name| !is_made(name)) {
            if !left_out.contains(name) {
                left_out.push(name.clone());
            }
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
    left_out.sort();
    if let Some(date) = development_version(&parsed.root) {
        warnings.push(format!(
            "saved by a development version of KiCad ({date}), and read as KiCad {saved_by} would. \
             Save it with a released KiCad to be sure"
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
    let settings = plot_settings(&parsed.root).into_iter();
    let settings: Vec<String> = settings.map(|(n, t)| format!("{n} {t}")).collect();
    if !settings.is_empty() {
        warnings.push(format!(
            "the board has plot settings that etchy does not use, so the maker's files can differ \
             from what is compared: {}",
            settings.join(", ")
        ));
    }
    let has_fills = has_fills(&parsed.root);
    Ok(LoadedBoard {
        has_fills,
        board,
        objects: objects(&parsed),
        saved_by,
        left_out,
        warnings,
    })
}

/// Settings for Gerbers that a board has saved and etchy does not use, where they differ
/// from what it does use. They change what a maker gets.
pub fn plot_settings(root: &Node) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for (name, text) in saved_settings(root) {
        let is_on = matches!(text, "yes" | "true");
        let differs = match name {
            "subtractmaskfromsilk"
            | "useauxorigin"
            | "mirror"
            | "psnegative"
            | "plotinvisibletext" => is_on,
            "plotreference" | "plotvalue" | "plotfptext" | "excludeedgelayer" => !is_on,
            // A bit for each layer that is drawn on all the others.
            "plot_on_all_layers_selection" => text
                .trim_start_matches("0x")
                .bytes()
                .any(|b| b != b'0' && b != b'_'),
            "gerberprecision" => text != "6",
            _ => false,
        };
        if differs {
            found.insert(name.to_string(), text.to_string());
        }
    }
    found
}

/// The settings for plots in a board: the name of each and its first word.
fn saved_settings(root: &Node) -> impl Iterator<Item = (&str, &str)> {
    fn lists<'a>(node: &'a Node, name: &'static str) -> impl Iterator<Item = &'a Node> {
        let own = node.as_list().unwrap_or_default().iter();
        own.filter(move |n| list_name(n) == Some(name))
    }
    let setup = lists(root, "setup").flat_map(|n| lists(n, "pcbplotparams"));
    let lines = setup.flat_map(|n| n.as_list().unwrap_or_default());
    lines.filter_map(|line| {
        let text = line.as_list()?.get(1).and_then(Node::text);
        Some((list_name(line)?, text.unwrap_or_default()))
    })
}

/// The date of a board that a development version of KiCad has saved, such as 9.99.
fn development_version(root: &Node) -> Option<&str> {
    let own = root
        .as_list()?
        .iter()
        .find(|n| list_name(n) == Some("version"))?;
    let date = own.as_list()?.get(1)?.text()?;
    crate::released_as(date).map(|_| date)
}

/// Whether the mask is open over all vias. Up to KiCad 8 that is a setting for plots, which KiCad 9
/// takes over into the board.
pub(crate) fn opens_vias(root: &Node, producer: u8) -> bool {
    (producer < 9 || development_version(root).is_some())
        && saved_settings(root)
            .any(|(name, text)| name == "viasonmask" && matches!(text, "yes" | "true"))
}

fn has_fills(node: &Node) -> bool {
    let own = node.as_list().unwrap_or_default();
    own.iter().any(|n| match list_name(n) {
        Some("zone") => !is_kept_free(n),
        Some("footprint") => has_fills(n),
        _ => false,
    })
}

/// Which of these are KiCad boards that the user has made, and not a copy that KiCad saves by
/// itself or a file that macOS adds.
pub fn boards_in(names: &[String]) -> Vec<usize> {
    let is_own = |path: &str| {
        let mut parts = path.split('/').rev();
        let file = parts.next().unwrap_or_default();
        let is_copy = |folder: &str| folder.ends_with("-backups") || folder == "__MACOSX";
        !file.starts_with("_autosave-") && !file.starts_with("._") && !parts.any(is_copy)
    };
    let is_board = |path: &str| path.to_ascii_lowercase().ends_with(".kicad_pcb") && is_own(path);
    (0..names.len()).filter(|n| is_board(&names[*n])).collect()
}

/// A warning for KiCad boards beside Gerbers. Those are often from before the last change, and
/// then nothing seems to have changed.
pub fn boards_note(names: &[String]) -> Option<String> {
    let found = boards_in(names);
    let first = &names[*found.first()?];
    let more = match found.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    Some(format!(
        "{first}{more}: a KiCad board beside the Gerbers, not compared. The Gerbers can be older \
         than it"
    ))
}

/// What to say about the design rules beside two boards, which etchy's own reader does not follow.
/// Those of KiCad 10 can change the openings in the mask and the paste.
pub fn rules_warning(old: Option<&str>, new: Option<&str>) -> Option<String> {
    let of = |rules: Option<&str>| -> Vec<String> {
        // A comment starts at the start of a line.
        let lines = rules.unwrap_or_default().lines().map(str::trim);
        lines
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(Into::into)
            .collect()
    };
    let (old, new) = (of(old), of(new));
    let names = ["solder_mask", "solder_paste"];
    let opens = |rules: &[String]| {
        rules
            .iter()
            .any(|l| names.iter().any(|name| l.contains(name)))
    };
    if !opens(&old) && !opens(&new) {
        return None;
    }
    let differ = match old == new {
        true => "",
        false => ", and they are different for the two boards",
    };
    Some(format!(
        "the design rules (.kicad_dru) change openings in the mask or paste, which {READER} does \
         not do{differ}. Use KiCad 10 to compare those layers"
    ))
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

        // A zone that is filled and has copper on one of its layers only is not a reason to stop.
        let half = "(zone (net 0) (net_name \"\") (layers \"F.Cu\" \"B.Cu\") (fill yes) (filled_areas_thickness no) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))) (filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let loaded = load(&board(half), false).unwrap();
        assert!(
            loaded.warnings[0].contains("no copper on this layer"),
            "{:?}",
            loaded.warnings
        );
        assert!(loaded.has_fills);
        let free = "(zone (net 0) (net_name \"\") (layer \"F.Cu\") (keepout (tracks not_allowed)) (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        assert!(!load(&board(free), false).unwrap().has_fills);
        // A drawing is not compared.
        let drawn = "(zone (net 0) (net_name \"\") (layer \"F.Fab\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        assert!(load(&board(drawn), false).is_ok());

        let zone = "(zone (net 0) (net_name \"\") (layer \"F.Cu\") (polygon (pts (xy 0 0) (xy 1 0) (xy 1 1))))";
        let error = load(&board(zone), false).unwrap_err();
        assert_eq!(error, LoadError::Unfilled(Some("F.Cu".into())));
        assert_eq!(load(&board(zone), true).unwrap().warnings.len(), 1);
    }

    #[test]
    fn rules_that_change_openings_are_said() {
        let rule = |by: &str| {
            format!("(version 1)\n(rule a (constraint solder_mask_expansion (opt {by}mm)))\n")
        };
        let (a, b) = (rule("0.05"), rule("0.3"));
        let said = |old, new| rules_warning(old, new).unwrap_or_default();
        assert!(said(Some(&*a), Some(&*b)).contains("they are different"));
        assert!(said(Some(&*a), None).contains("they are different"));
        assert!(said(Some(&*a), Some(&*a)).contains("Use KiCad 10"));
        assert!(!said(Some(&*a), Some(&*a)).contains("different"));
        let other =
            "(version 1)\n# solder_mask_expansion\n(rule b (constraint clearance (min 1mm)))";
        assert_eq!(rules_warning(Some(other), None), None);
    }
}
