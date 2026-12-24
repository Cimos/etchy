//! Whether the saved copper of a board's zones is what KiCad would fill in now.
//!
//! KiCad plots a zone as it was last filled. Someone can move a track, or change a zone,
//! and save without filling again, and the change is hidden under the old copper. So
//! KiCad fills the zones of a second copy, and the two plots are compared. The copy goes in with no copper in its zones,
//! so a refill that did not happen can't look like one that changed nothing.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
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

/// So much may differ inside of the teardrops of a layer, in mm², without it counting. The
/// copy has them as zones, which KiCad fills a little otherwise: by 0.02 on a board with 480.
const IN_TEARDROPS: f64 = 0.1;
/// Lines around differences to look at for one layer. KiCad's largest demo has 92,000.
const MAX_LINES: u64 = 2_000_000;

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

/// What a refill changes.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Changes {
    pub changes: Vec<String>,
    /// About little differences in teardrops, which do not count.
    pub notes: Vec<String>,
}

/// Compares each copper layer as it was saved with the same after a refill. An error says why
/// there is no answer.
pub(crate) fn compare(
    saved: &BTreeMap<&str, &[u8]>,
    refilled: &BTreeMap<&str, Vec<u8>>,
    teardrops: &Teardrops,
    cancel: &Cancel,
) -> Result<Changes, String> {
    // KiCad says nothing if it does not fill zones, whatever the reason.
    let has_areas = |plot: &Vec<u8>| plot.windows(5).any(|w| w == b"\nG36*");
    if !refilled.values().any(has_areas) {
        return Err("KiCad did not fill its zones when asked to".into());
    }
    let layers = saved.par_iter().map(|(layer, saved)| {
        let work = Work::new(MAX_LINES, cancel);
        work.go_on()?;
        let refilled = &refilled[layer];
        if lines(saved).eq(lines(refilled)) {
            return Ok((None, 0.0));
        }
        let read = |plot| polygonize_gerber(plot).map_err(|e| format!("{layer}: {e}"));
        let diff = diff_layer(&read(saved)?, &read(refilled)?);
        let mut inside = 0.0;
        let mut area = |set: &PolygonSet| {
            let whole = work.thick_area(set)?;
            let Some(teardrops) = teardrops.get(*layer) else {
                return Ok::<f64, String>(whole);
            };
            // Of the whole, not of the pieces that teardrops cut it into: those can be thin.
            let outside = work.thick_area(&diff_layer(teardrops, set).added)?;
            let hidden = (whole - outside).max(0.0);
            // More than that is no matter of how teardrops are filled.
            if hidden > IN_TEARDROPS {
                return Ok(whole);
            }
            inside += hidden;
            Ok(outside)
        };
        let (added, removed) = (area(&diff.added)?, area(&diff.removed)?);
        let what = match (added > 0.0, removed > 0.0) {
            (false, false) => None,
            (true, false) => Some(format!("adds {} mm²", mm2(added))),
            (false, true) => Some(format!("removes {} mm²", mm2(removed))),
            (true, true) => Some(format!(
                "adds {} mm² and removes {} mm²",
                mm2(added),
                mm2(removed)
            )),
        };
        Ok((
            what.map(|what| format!("{layer}: refilling {what}")),
            inside,
        ))
    });
    let layers: Vec<(Option<String>, f64)> = layers.collect::<Result<_, String>>()?;
    let mut all = Changes::default();
    for ((change, inside), layer) in layers.into_iter().zip(saved.keys()) {
        all.changes.extend(change);
        if inside > 0.0 {
            all.notes.push(format!(
                "filling the zones again would change {} mm² of copper inside teardrops on \
                 {layer}; etchy does not count that, as KiCad would draw teardrops anew",
                mm2(inside)
            ));
        }
    }
    Ok(all)
}

/// How much a comparison may still look at.
struct Work<'a> {
    left: AtomicU64,
    cancel: &'a Cancel,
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

impl<'a> Work<'a> {
    fn new(lines: u64, cancel: &'a Cancel) -> Self {
        Self {
            left: AtomicU64::new(lines),
            cancel,
        }
    }

    fn go_on(&self) -> Result<(), String> {
        match self.cancel.is_cancelled() {
            true => Err("it was cancelled".into()),
            false => Ok(()),
        }
    }

    /// Counts lines before something is done with each of them.
    fn spend(&self, lines: usize) -> Result<(), String> {
        self.go_on()?;
        let take = |left: u64| left.checked_sub(lines as u64);
        let taken = self
            .left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, take);
        let too_much = "too many lines differ after filling the zones again";
        taken.map(|_| ()).map_err(|_| too_much.into())
    }

    /// The area in mm² of all parts that are thick enough.
    fn thick_area(&self, set: &PolygonSet) -> Result<f64, String> {
        let parts = set.shapes.par_iter().map(|shape| self.thick_part(shape));
        let parts: Vec<f64> = parts.collect::<Result<_, String>>()?;
        Ok(parts.into_iter().sum::<f64>() / 1e12)
    }

    /// The area of the parts of a shape where a disc as wide as [`THIN`] has room, in square
    /// nanometres. A long sliver that hangs on such a part does not count, nor hide it.
    fn thick_part(&self, shape: &Shape) -> Result<f64, String> {
        let whole = PolygonSet::new(vec![shape.clone()]);
        let radius = THIN / 2.0;
        let [left, top, right, bottom] = whole.bbox_nm().unwrap_or_default();
        // Most of them are too small for one disc, and need no more than this.
        let has_room = (right - left).min(bottom - top) as f64 >= THIN;
        let area = whole.copper_area_nm2() as f64;
        if !has_room || area < 3.0 * radius * radius {
            return Ok(0.0);
        }
        // No shape is thicker on average than in its thickest place.
        let lengths = edges(&whole).map(|[ax, ay, bx, by]| (ax - bx).hypot(ay - by));
        if 2.0 * area >= THIN * lengths.sum::<f64>() {
            return Ok(area);
        }
        // What is left inside of a line along the edge is where such discs have their middle.
        let middles = diff_layer(&self.along_edges(&whole, radius)?, &whole).added;
        if middles.is_empty() {
            return Ok(0.0);
        }
        let around = diff_layer(&middles, &self.along_edges(&middles, radius)?).added;
        Ok((middles.copper_area_nm2() + around.copper_area_nm2()) as f64)
    }

    /// The lines around some shapes drawn with a round pen.
    fn along_edges(&self, set: &PolygonSet, radius: f64) -> Result<PolygonSet, String> {
        self.spend(set.shapes.iter().flatten().map(Vec::len).sum())?;
        let drawn = edges(set).map(|[ax, ay, bx, by]| vec![stadium(ax, ay, bx, by, radius)]);
        Ok(PolygonSet::new(drawn.collect()))
    }
}

/// The ends of each line around some shapes.
fn edges(set: &PolygonSet) -> impl Iterator<Item = [f64; 4]> + '_ {
    set.shapes.iter().flatten().flat_map(|line| {
        let next = line.iter().cycle().skip(1);
        let ends = line.iter().zip(next);
        ends.map(|(a, b)| [a.x as f64, a.y as f64, b.x as f64, b.y as f64])
    })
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
        compare(&saved, &refilled, &Teardrops::new(), &Cancel::default()).map(|c| c.changes)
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

    /// What is called a teardrop in the file can be anything.
    #[test]
    fn only_a_little_in_teardrops_does_not_count() {
        let zone = [0.0, 0.0, 20.0, 10.0];
        let with = |gone: [f64; 4], drop: [f64; 4], layer: &str| {
            let (saved, refilled) = (plot(&[zone, gone]), plot(&[zone]));
            let saved = BTreeMap::from([("B.Cu", &saved[..])]);
            let refilled = BTreeMap::from([("B.Cu", refilled)]);
            let drop = polygonize_gerber(&plot(&[drop])).unwrap();
            let teardrops = Teardrops::from([(layer.to_string(), drop)]);
            compare(&saved, &refilled, &teardrops, &Cancel::default()).unwrap()
        };
        let speck = [30.0, 0.0, 30.2, 0.2];
        let around = [29.0, 0.0, 31.0, 1.0];
        let little = with(speck, around, "B.Cu");
        assert_eq!(little.changes, [""; 0]);
        assert!(little.notes[0].contains("0.040 mm² of copper inside teardrops on B.Cu"));
        let of_another_layer = with(speck, around, "F.Cu");
        assert_eq!(
            (of_another_layer.changes.len(), of_another_layer.notes.len()),
            (1, 0)
        );
        // A track's worth, also in something as large as a zone.
        for drop in [around, [-1.0, -1.0, 40.0, 40.0]] {
            let track = with([30.0, 0.0, 31.0, 0.3], drop, "B.Cu");
            assert_eq!(track.changes, ["B.Cu: refilling removes 0.300 mm²"]);
        }
    }

    /// Strips that leave only thin pieces of what is really gone.
    #[test]
    fn teardrops_can_not_cut_a_difference_into_slivers() {
        let zone = [0.0, 0.0, 20.0, 10.0];
        let (saved, refilled) = (plot(&[zone, [30.0, 0.0, 34.0, 5.0]]), plot(&[zone]));
        let saved = BTreeMap::from([("B.Cu", &saved[..])]);
        let refilled = BTreeMap::from([("B.Cu", refilled)]);
        // Of every 80 microns 40 are a strip, so no piece on either side is thick.
        let strips: Vec<[f64; 4]> = (0..52)
            .map(|n| 30.0 + f64::from(n) * 0.08)
            .map(|x| [x, -1.0, x + 0.04, 6.0])
            .collect();
        let strips = polygonize_gerber(&plot(&strips)).unwrap();
        let teardrops = Teardrops::from([("B.Cu".to_string(), strips)]);
        let found = compare(&saved, &refilled, &teardrops, &Cancel::default()).unwrap();
        assert_eq!(found.changes, ["B.Cu: refilling removes 20.0 mm²"]);
    }

    #[test]
    fn too_many_lines_are_no_result() {
        let cancel = Cancel::default();
        let sliver = polygonize_gerber(&plot(&[[0.0, 0.0, 0.06, 90.0]])).unwrap();
        // Thin on average, so that it has to be looked at.
        let comb: Vec<[f64; 4]> = (0..50)
            .map(|n| f64::from(n) * 0.06)
            .map(|x| [x, 0.0, x + 0.02, 5.0])
            .chain([[0.0, 4.9, 3.0, 5.0]])
            .collect();
        let comb = polygonize_gerber(&plot(&comb)).unwrap();
        assert!(Work::new(10_000, &cancel).thick_area(&comb).unwrap() > 0.0);
        let few = Work::new(100, &cancel).thick_area(&comb).unwrap_err();
        assert!(few.contains("too many lines"), "{few}");
        assert!(Work::new(100, &cancel).thick_area(&sliver).is_ok());
        cancel.cancel();
        assert!(Work::new(10_000, &cancel).thick_area(&comb).is_err());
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
