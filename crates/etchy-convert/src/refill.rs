//! Whether the saved copper of a board's zones is what KiCad would fill in now.
//!
//! KiCad plots a zone as it was last filled. Someone can move a track, or change a zone,
//! and save without filling again, and the change is hidden under the old copper. So
//! KiCad fills the zones of a second copy, and the two plots are compared. The copy goes in with no copper in its zones,
//! so a refill that did not happen can't look like one that changed nothing.

use std::collections::BTreeMap;
use std::time::Duration;

use etchy_core::geom::stadium;
use etchy_core::{diff_layer, polygonize_gerber, PolygonSet, Shape};
use rayon::prelude::*;

use crate::Cancel;

/// The slowest of KiCad's demos needs a minute and a half, because of its design rules.
pub(crate) const REFILL_LIMIT: Duration = Duration::from_secs(300);

/// Copper that differs has to be this thick somewhere, in nanometres. The same KiCad fills a
/// board in the same way each time, but KiCad 9 and 10 differ by slivers, which are up to 40
/// microns thick in places.
const THIN: f64 = 50_000.0;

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

/// The copper of teardrops as it was saved, by layer.
pub(crate) type Teardrops = BTreeMap<String, PolygonSet>;

/// Compares each copper layer as it was saved with the same after a refill. What differs
/// inside of a teardrop does not count: KiCad did not draw those again.
pub(crate) fn compare(
    saved: &BTreeMap<&str, &[u8]>,
    refilled: &BTreeMap<&str, Vec<u8>>,
    teardrops: &Teardrops,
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
            if cancel.is_cancelled() {
                return Err("it was cancelled".into());
            }
            if lines(saved).eq(lines(refilled)) {
                return Ok(None);
            }
            let read = |plot| polygonize_gerber(plot).map_err(|e| format!("{layer}: {e}"));
            let diff = diff_layer(&read(saved)?, &read(refilled)?);
            let area = |set: &PolygonSet| match teardrops.get(*layer) {
                Some(teardrops) => thick_area(&diff_layer(teardrops, set).added),
                None => thick_area(set),
            };
            let (added, removed) = (area(&diff.added), area(&diff.removed));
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
    set.shapes.par_iter().map(thick_part).sum::<f64>() / 1e12
}

/// The area of the parts of a shape where a disc as wide as [`THIN`] has room, in square
/// nanometres. A long sliver that hangs on such a part does not count, nor hide it.
fn thick_part(shape: &Shape) -> f64 {
    let whole = PolygonSet::new(vec![shape.clone()]);
    let radius = THIN / 2.0;
    let [left, top, right, bottom] = whole.bbox_nm().unwrap_or_default();
    // Most of them are too small for one disc, and need no more than this.
    let has_room = (right - left).min(bottom - top) as f64 >= THIN;
    let area = whole.copper_area_nm2() as f64;
    if !has_room || area < 3.0 * radius * radius {
        return 0.0;
    }
    // No shape is thicker on average than in its thickest place.
    let edges = || edges(&whole).map(|[ax, ay, bx, by]| (ax - bx).hypot(ay - by));
    if 2.0 * area >= THIN * edges().sum::<f64>() {
        return area;
    }
    // What is left inside of a line along the edge is where such discs have their middle.
    let middles = diff_layer(&along_edges(&whole, radius), &whole).added;
    if middles.is_empty() {
        return 0.0;
    }
    let around = diff_layer(&middles, &along_edges(&middles, radius)).added;
    (middles.copper_area_nm2() + around.copper_area_nm2()) as f64
}

/// The ends of each line around some shapes.
fn edges(set: &PolygonSet) -> impl Iterator<Item = [f64; 4]> + '_ {
    set.shapes.iter().flatten().flat_map(|line| {
        let next = line.iter().cycle().skip(1);
        let ends = line.iter().zip(next);
        ends.map(|(a, b)| [a.x as f64, a.y as f64, b.x as f64, b.y as f64])
    })
}

/// Those lines drawn with a round pen.
fn along_edges(set: &PolygonSet, radius: f64) -> PolygonSet {
    let drawn = edges(set).map(|[ax, ay, bx, by]| vec![stadium(ax, ay, bx, by, radius)]);
    PolygonSet::new(drawn.collect())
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
        compare(&saved, &refilled, &Teardrops::new(), &Cancel::default())
    }

    #[test]
    fn thick_changes_are_listed_and_thin_ones_not() {
        let zone = [0.0, 0.0, 20.0, 10.0];
        assert_eq!(check(&[zone], &[zone]).unwrap(), [""; 0]);
        // All along one side.
        assert_eq!(check(&[zone], &[[0.0, 0.0, 20.02, 10.0]]).unwrap(), [""; 0]);
        let more = check(&[zone], &[[0.0, 0.0, 20.11, 10.0]]).unwrap();
        assert_eq!(more, ["B.Cu: refilling adds 1.1 mm²"]);
        let less = check(&[zone], &[[0.0, 0.0, 10.0, 10.0]]).unwrap();
        assert_eq!(less, ["B.Cu: refilling removes 100.0 mm²"]);
        let moved = check(&[zone], &[[1.0, 0.0, 21.0, 10.0]]).unwrap();
        assert_eq!(
            moved,
            ["B.Cu: refilling adds 10.0 mm² and removes 10.0 mm²"]
        );
    }

    /// As when KiCad 10 refills what 9 has filled, and a real change is somewhere along it.
    #[test]
    fn a_long_sliver_does_not_hide_a_thick_patch() {
        let zone = [0.0, 0.0, 1000.0, 10.0];
        let sliver = |by: f64| [-by, -by, 1000.0 + by, 10.0 + by];
        assert_eq!(check(&[zone], &[sliver(0.02)]).unwrap(), [""; 0]);
        assert_eq!(check(&[sliver(0.02)], &[zone]).unwrap(), [""; 0]);
        // 40 mm² of sliver along 2,000 mm, and 5 mm² that are really gone. All of it is one
        // shape, on average 23 microns thick.
        let patch = [500.0, 10.0, 502.5, 12.0];
        let missing = check(&[sliver(0.02), patch], &[zone]).unwrap();
        assert_eq!(missing, ["B.Cu: refilling removes 5.0 mm²"]);
        let filled = check(&[zone], &[sliver(0.02), patch]).unwrap();
        assert_eq!(filled, ["B.Cu: refilling adds 5.0 mm²"]);
        // Small, but not thin.
        let speck = [500.0, 10.0, 500.07, 10.09];
        assert_eq!(check(&[sliver(0.02), speck], &[zone]).unwrap().len(), 1);
        // A strip that is thick enough all along.
        assert_eq!(check(&[sliver(0.055)], &[zone]).unwrap().len(), 1);
    }

    #[test]
    fn what_differs_in_a_teardrop_does_not_count() {
        let zone = [0.0, 0.0, 20.0, 10.0];
        let (saved, refilled) = (plot(&[zone, [30.0, 0.0, 31.0, 1.0]]), plot(&[zone]));
        let saved = BTreeMap::from([("B.Cu", &saved[..])]);
        let refilled = BTreeMap::from([("B.Cu", refilled)]);
        let drop = polygonize_gerber(&plot(&[[29.9, 0.0, 31.0, 1.0]])).unwrap();
        let with = |layer: &str| {
            let teardrops = Teardrops::from([(layer.to_string(), drop.clone())]);
            compare(&saved, &refilled, &teardrops, &Cancel::default()).unwrap()
        };
        assert_eq!(with("B.Cu"), [""; 0]);
        assert_eq!(with("F.Cu").len(), 1);
    }

    #[test]
    fn a_comparison_that_was_stopped_is_no_result() {
        let plot = plot(&[[0.0, 0.0, 1.0, 1.0]]);
        let stopped = Cancel::default();
        stopped.cancel();
        let saved = BTreeMap::from([("B.Cu", &plot[..])]);
        let refilled = BTreeMap::from([("B.Cu", plot.clone())]);
        assert!(compare(&saved, &refilled, &Teardrops::new(), &stopped).is_err());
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
