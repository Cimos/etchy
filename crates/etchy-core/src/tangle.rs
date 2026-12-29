//! Finds shapes that would take minutes and all the memory to merge.
//!
//! Each place where two lines cross becomes a corner. A few thousand lines across each other have
//! millions of them, so a small file could stop a computer. Boards that people draw are far from
//! that: the largest that was tried has 0.6 crossings for each line, and tangled ones more than 10.

use crate::error::{EngineError, Result};
use crate::geo::{Contour, Pt};

/// How many crossings any layer may have, and how many more for each of its lines.
const FREE: usize = 2_000_000;
const FOR_EACH_LINE: usize = 2;
/// Fewer lines than this can't cross that often.
const FEW: usize = 2_000;
/// How many looks at a line, or at two of them, counting may take.
const LOOKS: u64 = 2_000_000_000;
const LOOKS_FOR_EACH_LINE: u64 = 1_000;
/// How many places of lines are kept at the same time.
const MOST_KEPT: usize = 40_000_000;

/// An error if merging all of these would take too much.
pub(crate) fn check(all: &[&[Contour]]) -> Result<()> {
    let lines: usize = all.iter().flat_map(|c| c.iter()).map(Vec::len).sum();
    let limit = FREE + FOR_EACH_LINE * lines;
    let mut looks = LOOKS + LOOKS_FOR_EACH_LINE * lines as u64;
    // What it goes by is more than there can be, and far more than there is on a board.
    let is_fine = lines < FEW || are_few(all, 2 * limit);
    if is_fine || crossings(all, limit, &mut looks).is_some() {
        return Ok(());
    }
    Err(EngineError::ObjectLimit {
        what: "crossings of lines",
        count: limit + 1,
        limit,
    })
}

/// A grid over some contours. Only sides that go through the same cell can cross.
struct Grid {
    left: i64,
    low: i64,
    wide: f64,
    high: f64,
    cells: i64,
}

impl Grid {
    /// `None` if there is nothing.
    fn new(all: &[&[Contour]], finest: f64) -> Option<Self> {
        let far = (i64::MAX, i64::MIN);
        let (mut x, mut y, mut count) = (far, far, 0_usize);
        for c in all.iter().flat_map(|c| c.iter()) {
            for p in c {
                x = (x.0.min(p.x), x.1.max(p.x));
                y = (y.0.min(p.y), y.1.max(p.y));
            }
            count += c.len();
        }
        (count > 0).then(|| {
            let cells = (count as f64).sqrt().clamp(1.0, finest) as i64;
            Self {
                left: x.0,
                low: y.0,
                wide: cells as f64 / (x.1 - x.0 + 1) as f64,
                high: cells as f64 / (y.1 - y.0 + 1) as f64,
                cells,
            }
        })
    }

    fn column(&self, x: f64) -> i64 {
        ((x * self.wide) as i64).clamp(0, self.cells - 1)
    }

    fn row(&self, y: f64) -> i64 {
        ((y * self.high) as i64).clamp(0, self.cells - 1)
    }

    fn cell(&self, p: Pt) -> usize {
        let (x, y) = ((p.x - self.left) as f64, (p.y - self.low) as f64);
        (self.row(y) * self.cells + self.column(x)) as usize
    }

    /// Calls `on` with each cell that a side goes through, until it says no.
    fn along(&self, (a, b): (Pt, Pt), mut on: impl FnMut(usize) -> bool) -> bool {
        let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
        let (ax, ay) = ((a.x - self.left) as f64, (a.y - self.low) as f64);
        let (bx, by) = ((b.x - self.left) as f64, (b.y - self.low) as f64);
        let (first, last) = (self.row(ay), self.row(by));
        for row in first..=last {
            let at = |row: i64| match by > ay {
                true => {
                    let y = row as f64 / self.high;
                    ax + (bx - ax) * ((y - ay) / (by - ay)).clamp(0.0, 1.0)
                }
                false => ax,
            };
            let from = if row == first { ax } else { at(row) };
            let to = if row == last { bx } else { at(row + 1) };
            let (from, to) = (self.column(from.min(to)), self.column(from.max(to)));
            if !(from..=to).all(|column| on((row * self.cells + column) as usize)) {
                return false;
            }
        }
        true
    }
}

/// Whether a contour only turns to one side and goes round once, as a round pad or a track does. A
/// line crosses such a one at most twice.
fn is_convex(c: &[Pt]) -> bool {
    // Points that are there twice say nothing about where it turns.
    let steps = c.iter().zip(c.iter().cycle().skip(1));
    let steps = steps.map(|(a, b)| ((b.x - a.x) as f64, (b.y - a.y) as f64));
    let steps = steps.filter(|s| *s != (0.0, 0.0));
    let Some(last) = steps.clone().last() else {
        return true;
    };
    let (mut left, mut right, mut rounds) = (false, false, 0);
    let mut before = last;
    for own in steps {
        let turn = before.0 * own.1 - before.1 * own.0;
        // Straight back is a turn to neither side.
        if turn == 0.0 && before.0 * own.0 + before.1 * own.1 < 0.0 {
            return false;
        }
        left |= turn > 0.0;
        right |= turn < 0.0;
        rounds += u32::from(before.1 < 0.0 && own.1 >= 0.0);
        before = own;
    }
    !(left && right) && rounds <= 1
}

/// Whether there are so few shapes near each other that they can't cross more than `most` times.
/// This is quick, and enough for nearly all boards.
fn are_few(all: &[&[Contour]], most: usize) -> bool {
    let Some(grid) = Grid::new(all, 2_048.0) else {
        return true;
    };
    // For each cell, how many convex shapes go through it, their sides, and those of others.
    let mut cells = vec![[0_u32; 3]; (grid.cells * grid.cells) as usize];
    let mut left = most as u64;
    let mut add = |cell: usize, sides: u32, is_convex: bool| {
        let there = &mut cells[cell];
        let [shapes, convex, others] = there.map(u64::from);
        let own = u64::from(sides);
        // Two convex ones cross at most twice for each side of the one with fewer.
        let with_convex = 2 * (own * shapes).min(if is_convex { convex } else { u64::MAX });
        let found = match is_convex {
            true => {
                there[0] = there[0].saturating_add(1);
                there[1] = there[1].saturating_add(sides);
                with_convex + 2 * others
            }
            false => {
                there[2] = there[2].saturating_add(sides);
                with_convex + own * others + own * own / 2
            }
        };
        left.checked_sub(found).map(|rest| left = rest).is_some()
    };
    for c in all.iter().flat_map(|c| c.iter()).filter(|c| !c.is_empty()) {
        let is_convex = is_convex(c);
        // Most sides are those of round pads and ends, and many in a row are in one cell.
        let (mut before, mut run) = (c[c.len() - 1], 0);
        let mut in_cell = grid.cell(before);
        for p in c {
            let cell = grid.cell(*p);
            if cell == in_cell {
                run += 1;
            } else {
                if run > 0 && !add(in_cell, run, is_convex) {
                    return false;
                }
                if !grid.along((before, *p), |cell| add(cell, 1, is_convex)) {
                    return false;
                }
                (in_cell, run) = (cell, 0);
            }
            before = *p;
        }
        if run > 0 && !add(in_cell, run, is_convex) {
            return false;
        }
    }
    true
}

/// How often the sides of these cross each other, about. Takes what it needs from `looks`, and
/// gives `None` if that is not enough or there are more than `most`.
pub(crate) fn crossings(all: &[&[Contour]], most: usize, looks: &mut u64) -> Option<usize> {
    let Some(grid) = Grid::new(all, 4_096.0) else {
        return Some(0);
    };
    let mut sides: Vec<(Pt, Pt)> = Vec::new();
    for c in all.iter().flat_map(|c| c.iter()) {
        let next = c.iter().cycle().skip(1);
        sides.extend(c.iter().zip(next).map(|(a, b)| (*a, *b)));
    }
    let mut on: Vec<(u32, u32)> = Vec::new();
    for (n, side) in sides.iter().enumerate() {
        let is_done = grid.along(*side, |cell| match looks.checked_sub(1) {
            Some(rest) if on.len() < MOST_KEPT => {
                *looks = rest;
                on.push((cell as u32, n as u32));
                true
            }
            _ => false,
        });
        if !is_done {
            return None;
        }
    }
    on.sort_unstable();
    let turn = |a: Pt, b: Pt, c: Pt| {
        let (ux, uy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        let (vx, vy) = ((c.x - a.x) as f64, (c.y - a.y) as f64);
        ux * vy - uy * vx
    };
    // Sides that lie on each other or end on each other are cut there too.
    let is_in = |p: Pt, (a, b): (Pt, Pt)| {
        let along =
            (p.x - a.x) as f64 * (p.x - b.x) as f64 + (p.y - a.y) as f64 * (p.y - b.y) as f64;
        turn(a, b, p) == 0.0 && along < 0.0
    };
    let meet = |a: Pt, b: Pt, c: Pt, d: Pt| {
        let (one, two) = (turn(a, b, c) * turn(a, b, d), turn(c, d, a) * turn(c, d, b));
        if one > 0.0 || two > 0.0 {
            return 0;
        }
        if one < 0.0 && two < 0.0 {
            return 1;
        }
        [
            is_in(a, (c, d)),
            is_in(b, (c, d)),
            is_in(c, (a, b)),
            is_in(d, (a, b)),
        ]
        .into_iter()
        .map(usize::from)
        .sum()
    };
    let mut found = 0;
    for own in on.chunk_by(|a, b| a.0 == b.0) {
        // In 64 bits, as 65,537 sides have more pairs than fit in 32, which is a usize on the web.
        let pairs = own.len() as u64 * (own.len() as u64 - 1) / 2;
        *looks = looks.checked_sub(pairs)?;
        for (n, (_, one)) in own.iter().enumerate() {
            let (a, b) = sides[*one as usize];
            for (_, other) in &own[n + 1..] {
                let (c, d) = sides[*other as usize];
                found += meet(a, b, c, d);
            }
            if found > most {
                return None;
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thin lines across each other, at places that only look random.
    fn lines(count: u64) -> Vec<Contour> {
        let mut at = 1_u64;
        let mut next = || {
            at = at
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((at >> 33) % 100_000_000) as i64
        };
        let line = |_| {
            let (a, b) = (Pt::new(next(), next()), Pt::new(next(), next()));
            let up = |p: Pt| Pt::new(p.x, p.y + 10_000);
            vec![a, b, up(b), up(a)]
        };
        (0..count).map(line).collect()
    }

    #[test]
    fn a_tangle_is_refused_and_a_board_is_not() {
        assert!(check(&[&lines(1_000)]).is_ok());
        let started = std::time::Instant::now();
        assert!(matches!(
            check(&[&lines(20_000)]),
            Err(EngineError::ObjectLimit { .. })
        ));
        // It stops counting at the limit.
        assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
        // As many lines beside each other are fine.
        let row = |n: i64| {
            let at = n * 50_000;
            let far = 100_000_000;
            vec![
                Pt::new(0, at),
                Pt::new(far, at),
                Pt::new(far, at + 10_000),
                Pt::new(0, at + 10_000),
            ]
        };
        let rows: Vec<Contour> = (0..20_000).map(row).collect();
        assert!(check(&[&rows]).is_ok());
    }

    #[test]
    fn crossings_are_counted() {
        let bar = |x: i64, y: i64, w: i64, h: i64| {
            vec![
                Pt::new(x, y),
                Pt::new(x + w, y),
                Pt::new(x + w, y + h),
                Pt::new(x, y + h),
            ]
        };
        let cross = [bar(0, 45, 100, 10), bar(45, 0, 10, 100)];
        assert_eq!(crossings(&[&cross], 100, &mut 1_000), Some(4));
        assert_eq!(
            crossings(&[&cross[..1], &cross[1..]], 100, &mut 1_000),
            Some(4)
        );
        assert_eq!(crossings(&[&cross], 3, &mut 1_000), None);
        assert_eq!(crossings(&[&cross], 100, &mut 3), None);
        assert_eq!(crossings(&[], 0, &mut 0), Some(0));
        // Two long sides are cut where the short ones end, which counts for both sides there.
        let nested = [bar(0, 0, 100, 10), bar(0, 0, 50, 5)];
        assert_eq!(crossings(&[&nested], 100, &mut 1_000), Some(4));
        // The quick look never says few if there are more.
        for count in [5, 50, 300] {
            let lines = lines(count);
            let found = crossings(&[&lines], usize::MAX, &mut 1_000_000_000).unwrap();
            assert!(
                found == 0 || !are_few(&[&lines], found - 1),
                "{count}: {found}"
            );
            assert!(are_few(&[&lines], usize::MAX));
        }
    }

    #[test]
    fn only_shapes_that_turn_to_one_side_are_convex() {
        let of = |points: &[(i64, i64)]| -> Contour {
            points.iter().map(|(x, y)| Pt::new(*x, *y)).collect()
        };
        assert!(is_convex(&of(&[(0, 0), (9, 0), (9, 9), (0, 9)])));
        assert!(is_convex(&of(&[(0, 9), (9, 9), (9, 0), (0, 0)])));
        // Points in a row, or there twice.
        assert!(is_convex(&of(&[
            (0, 0),
            (5, 0),
            (9, 0),
            (9, 0),
            (9, 9),
            (0, 9),
            (0, 0)
        ])));
        let zigzag = [(0, 0), (2, 9), (4, 0), (6, 9), (8, 0), (4, -9)];
        assert!(!is_convex(&of(&zigzag)));
        let twice: Vec<_> = zigzag.iter().flat_map(|p| [*p, *p]).collect();
        assert!(!is_convex(&of(&twice)));
        assert!(!is_convex(&of(&[(0, 0), (9, 0), (3, 0), (6, 0)])));
        // A star turns to one side all the time, and goes round twice.
        assert!(!is_convex(&of(&[
            (0, 9),
            (5, -7),
            (-9, 3),
            (9, 3),
            (-5, -7)
        ])));
    }

    #[test]
    fn zigzags_and_shared_sides_do_not_slip_through() {
        // Each point is there twice, and thin bars go across all of it.
        let up = |n: i64| [Pt::new(n * 10, (n % 2) * 100_000); 2];
        let mut zigzag: Contour = (0..3_000).flat_map(up).collect();
        zigzag.push(Pt::new(15_000, -100_000));
        let bar = |n: i64| {
            let y = n * 30 + 1_000;
            vec![
                Pt::new(-9, y),
                Pt::new(30_009, y),
                Pt::new(30_009, y + 5),
                Pt::new(-9, y + 5),
            ]
        };
        let bars: Vec<Contour> = (0..3_000).map(bar).collect();
        assert!(check(&[&[zigzag], &bars]).is_err());
        let nested = |n: i64| {
            let (w, h) = (n * 1_000 + 1_000, n * 10 + 10);
            vec![Pt::new(0, 0), Pt::new(w, 0), Pt::new(w, h), Pt::new(0, h)]
        };
        let nested: Vec<Contour> = (0..6_000).map(nested).collect();
        assert!(check(&[&nested]).is_err());
    }

    /// Lines beside each other are fine, and so are others beside each other, but not both.
    #[test]
    fn two_sides_that_cross_each_other_are_refused() {
        let bars = |is_level: bool| -> crate::geo::PolygonSet {
            let bar = |n: i64| {
                let (at, far) = (n * 30_000, 89_980_000);
                let points = [(0, at), (far, at), (far, at + 10_000), (0, at + 10_000)];
                let turn = |(x, y)| {
                    if is_level {
                        Pt::new(x, y)
                    } else {
                        Pt::new(y, x)
                    }
                };
                let mut bar: Contour = points.into_iter().map(turn).collect();
                if !is_level {
                    bar.reverse();
                }
                vec![bar]
            };
            crate::geo::PolygonSet::new((0..3_000).map(bar).collect())
        };
        let board = |geometry| crate::Board {
            layers: vec![crate::Layer {
                kind: crate::LayerKind::TopCopper,
                label: "top".into(),
                geometry: std::sync::Arc::new(geometry),
                negative: false,
                x2_objects: None,
                drill_tools: None,
            }],
        };
        let (a, b) = (board(bars(true)), board(bars(false)));
        assert!(crate::compare(&a, &a).is_ok());
        let error = crate::compare(&a, &b).map(|_| ()).unwrap_err().to_string();
        assert!(error.contains("crossings"), "{error}");
    }
}
