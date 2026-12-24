//! Whether the saved copper of a board's zones is what KiCad would fill in now.
//!
//! KiCad plots a zone as it was last filled. Someone can move a track, or change a zone,
//! and save without filling again, and the change is hidden under the old copper. So
//! KiCad fills the zones of a second copy, and the two plots are compared. The copy goes in with no copper in its zones,
//! so a refill that did not happen can't look like one that changed nothing.

use std::collections::BTreeMap;
use std::time::Duration;

use etchy_core::{diff_layer, polygonize_gerber, PolygonSet, Shape};
use rayon::prelude::*;

use crate::Cancel;

/// The slowest of KiCad's demos needs a minute and a half, because of its design rules.
pub(crate) const REFILL_LIMIT: Duration = Duration::from_secs(300);

/// Copper that differs has to be this thick, in nanometres. The same KiCad fills a board in
/// the same way each time, but KiCad 9 and 10 differ by slivers of up to 20 microns, and
/// teardrops that are filled like other zones by up to 24.
const THIN: f64 = 30_000.0;

/// What came out for one board.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum FillCheck {
    /// Also if there are no zones.
    #[default]
    Fits,
    /// Filling the zones again changes the copper.
    Stale(String),
    /// It could not be checked, and why.
    Unchecked(String),
}

/// What to say beside a result if one of the fills is out of date.
pub const STALE_RESULT: &str =
    "the copper fill is out of date, so changes can be missing here: refill all zones in KiCad \
     (B), save and compare again";
/// The same if it could not be checked.
pub const UNCHECKED_RESULT: &str =
    "the copper fill was not checked, so a change can be missing here if it is out of date: see \
     the warnings";

/// The warnings for two boards: about fills that are out of date, and that were not checked.
pub fn fill_warnings(old: &FillCheck, new: &FillCheck) -> (Vec<String>, Vec<String>) {
    let (mut stale, mut unchecked) = (Vec::new(), Vec::new());
    let sides = match old == new {
        true => vec![("both boards", old)],
        false => vec![("the new board", new), ("the old board", old)],
    };
    for (side, check) in sides {
        match check {
            FillCheck::Fits => {}
            FillCheck::Stale(what) => {
                stale.push(format!("in {side}, the copper fill is out of date: {what}"));
            }
            FillCheck::Unchecked(why) => unchecked.push(format!(
                "in {side}, the copper fill was not checked: {why}. If a track or a pad was moved \
                 and the zones not filled again, that does not show"
            )),
        }
    }
    (stale, unchecked)
}

/// Compares each copper layer as it was saved with the same after a refill.
pub(crate) fn compare(
    saved: &BTreeMap<&str, &[u8]>,
    refilled: &BTreeMap<&str, Vec<u8>>,
    cancel: &Cancel,
) -> Result<Vec<String>, String> {
    // KiCad says nothing if it does not fill zones, whatever the reason.
    let has_areas = |plot: &Vec<u8>| plot.windows(5).any(|w| w == b"\nG36*");
    if !refilled.values().any(has_areas) {
        return Err("KiCad did not fill its zones when asked to".into());
    }
    let changes: Vec<Option<String>> = saved
        .par_iter()
        .map(|(layer, saved)| {
            let refilled = &refilled[layer];
            if cancel.is_cancelled() || lines(saved).eq(lines(refilled)) {
                return Ok(None);
            }
            let read = |plot| polygonize_gerber(plot).map_err(|e| format!("{layer}: {e}"));
            let diff = diff_layer(&read(saved)?, &read(refilled)?);
            let (added, removed) = (thick_area(&diff.added), thick_area(&diff.removed));
            let what = match (added > 0.0, removed > 0.0) {
                (false, false) => return Ok(None),
                (true, false) => format!("adds {} mm²", mm2(added)),
                (false, true) => format!("removes {} mm²", mm2(removed)),
                (true, true) => format!("adds {} mm² and removes {} mm²", mm2(added), mm2(removed)),
            };
            Ok(Some(format!("{layer}: refilling {what}")))
        })
        .collect::<Result<_, String>>()?;
    Ok(changes.into_iter().flatten().collect())
}

/// A plot without the lines that have the date in them.
fn lines(plot: &[u8]) -> impl Iterator<Item = &[u8]> {
    let has = |line: &[u8], word: &[u8]| line.windows(word.len()).any(|w| w == word);
    let lines = plot.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    lines.filter(move |line| {
        let is_remark = line.starts_with(b"G04") || line.starts_with(b"%TF.");
        !is_remark || !(has(line, b"date") || has(line, b"CreationDate"))
    })
}

fn mm2(area: f64) -> String {
    match area >= 1.0 {
        true => format!("{area:.1}"),
        false => format!("{area:.3}"),
    }
}

/// The area in mm² of all parts that are thick enough.
fn thick_area(set: &PolygonSet) -> f64 {
    let parts = set.shapes.iter().map(area_and_thickness);
    let thick = parts.filter(|(_, thickness)| *thickness > THIN);
    thick.map(|(area, _)| area).sum::<f64>() / 1e12
}

/// In square nanometres and nanometres. A long strip is as thick as it is wide.
fn area_and_thickness(shape: &Shape) -> (f64, f64) {
    let (mut area, mut around) = (0.0, 0.0);
    // The first line goes around it, and the others around its holes.
    for (n, line) in shape.iter().enumerate() {
        let next = line.iter().cycle().skip(1);
        let mut twice = 0.0;
        for (a, b) in line.iter().zip(next) {
            let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
            twice += ax * by - bx * ay;
            around += (ax - bx).hypot(ay - by);
        }
        area += if n == 0 { twice.abs() } else { -twice.abs() } / 2.0;
    }
    (area, 2.0 * area / around.max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Areas given by their corners in mm.
    fn plot(areas: &[[f64; 4]]) -> Vec<u8> {
        let mut out = String::from("%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.1*%\nD10*\nG01*\n");
        for [x0, y0, x1, y1] in areas {
            out.push_str("G36*\n");
            for (n, (x, y)) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
                .iter()
                .enumerate()
            {
                let (x, y) = ((*x * 1e6).round() as i64, (*y * 1e6).round() as i64);
                out.push_str(&format!("X{x}Y{y}D0{}*\n", if n == 0 { 2 } else { 1 }));
            }
            out.push_str("G37*\n");
        }
        (out + "M02*\n").into_bytes()
    }

    fn check(saved: &[[f64; 4]], refilled: &[[f64; 4]]) -> Result<Vec<String>, String> {
        let saved = plot(saved);
        let saved = BTreeMap::from([("B.Cu", &saved[..])]);
        let refilled = BTreeMap::from([("B.Cu", plot(refilled))]);
        compare(&saved, &refilled, &Cancel::default())
    }

    #[test]
    fn thick_changes_are_listed_and_thin_ones_not() {
        let zone = [0.0, 0.0, 20.0, 10.0];
        assert_eq!(check(&[zone], &[zone]).unwrap(), [""; 0]);
        // All along one side.
        assert_eq!(check(&[zone], &[[0.0, 0.0, 20.02, 10.0]]).unwrap(), [""; 0]);
        let more = check(&[zone], &[[0.0, 0.0, 20.07, 10.0]]).unwrap();
        assert_eq!(more, ["B.Cu: refilling adds 0.700 mm²"]);
        let less = check(&[zone], &[[0.0, 0.0, 10.0, 10.0]]).unwrap();
        assert_eq!(less, ["B.Cu: refilling removes 100.0 mm²"]);
        let moved = check(&[zone], &[[1.0, 0.0, 21.0, 10.0]]).unwrap();
        assert_eq!(
            moved,
            ["B.Cu: refilling adds 10.0 mm² and removes 10.0 mm²"]
        );
    }

    #[test]
    fn no_filled_zone_at_all_is_no_result() {
        for saved in [&[[0.0, 0.0, 1.0, 1.0]][..], &[]] {
            assert!(check(saved, &[]).unwrap_err().contains("did not fill"));
        }
        // One of two layers or zones can be empty.
        let two = [[0.0, 0.0, 1.0, 1.0], [5.0, 0.0, 6.0, 1.0]];
        assert_eq!(check(&two, &two[..1]).unwrap().len(), 1);
    }

    #[test]
    fn each_side_is_said() {
        let stale = |what: &str| FillCheck::Stale(what.into());
        let (fits, old) = (FillCheck::Fits, FillCheck::Unchecked("KiCad 9".into()));
        assert_eq!(fill_warnings(&fits, &fits), (vec![], vec![]));
        let (a, b) = fill_warnings(&old, &stale("x"));
        assert!(a[0].starts_with("in the new board, the copper fill is out of date: x"));
        assert!(b[0].starts_with("in the old board, the copper fill was not checked: KiCad 9"));
        assert_eq!(fill_warnings(&stale("x"), &stale("x")).0.len(), 1);
        assert_eq!(fill_warnings(&stale("x"), &stale("y")).0.len(), 2);
    }
}
