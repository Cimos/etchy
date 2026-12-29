//! Moving the edge of an area out and in.

use std::f64::consts::PI;

use etchy_core::{fill, merge, Contour, Pt};

const MM: i64 = 1_000_000;

fn rect(x: i64, y: i64, w: i64, h: i64) -> Contour {
    let at = |x: i64, y: i64| Pt::new(x, y);
    vec![at(x, y), at(x + w, y), at(x + w, y + h), at(x, y + h)]
}

fn grow(contours: &[Contour], by: i64) -> Vec<Contour> {
    etchy_core::grow(contours, by).unwrap()
}

fn area(contours: &[Contour]) -> f64 {
    merge(contours).area_mm2()
}

#[test]
fn a_square_gets_round_corners_when_it_grows_and_none_when_it_shrinks() {
    let square = [rect(0, 0, 4 * MM, 4 * MM)];
    let larger = area(&grow(&square, MM));
    assert!((larger - (16.0 + 16.0 + PI)).abs() < 0.01, "{larger}");
    assert!((area(&grow(&square, -MM)) - 4.0).abs() < 1e-6);
    assert_eq!(area(&grow(&square, 0)), 16.0);
    assert!(grow(&square, -3 * MM).is_empty());
}

#[test]
fn a_hole_gets_smaller_when_the_area_grows() {
    let ring = fill(&[
        rect(0, 0, 10 * MM, 10 * MM),
        rect(3 * MM, 3 * MM, 4 * MM, 4 * MM),
    ]);
    // The hole keeps sharp corners when it closes and gets round ones when it opens.
    let larger = area(&grow(&ring, MM));
    assert!(
        (larger - (100.0 + 40.0 + PI - 4.0)).abs() < 0.01,
        "{larger}"
    );
    let smaller = area(&grow(&ring, -MM));
    assert!(
        (smaller - (64.0 - (16.0 + 16.0 + PI))).abs() < 0.01,
        "{smaller}"
    );
    assert!((area(&grow(&ring, 2 * MM)) - (100.0 + 80.0 + 4.0 * PI)).abs() < 0.03);
}

#[test]
fn out_and_in_again_closes_narrow_gaps_only() {
    let pair = |gap: i64| {
        [
            rect(0, 0, 2 * MM, 2 * MM),
            rect(2 * MM + gap, 0, 2 * MM, 2 * MM),
        ]
    };
    let closed = |gap: i64| area(&grow(&grow(&pair(gap), MM / 10), -MM / 10));
    assert!((closed(MM / 10) - 8.2).abs() < 0.01, "{}", closed(MM / 10));
    assert!(
        (closed(3 * MM / 10) - 8.0).abs() < 0.001,
        "{}",
        closed(3 * MM / 10)
    );
}

#[test]
fn the_same_as_with_circles_along_the_edge() {
    // A star, whose corners go both ways.
    let star: Contour = (0..14)
        .map(|n| {
            let r = if n % 2 == 0 { 5e6 } else { 2.3e6 };
            let (sin, cos) = (f64::from(n) * PI / 7.0 + 0.1).sin_cos();
            Pt::new((r * cos) as i64, (r * sin) as i64)
        })
        .collect();
    for by in [300_000_i64, -300_000] {
        let own = merge(&grow(std::slice::from_ref(&star), by));
        let next = star.iter().cycle().skip(1);
        let strokes: Vec<Contour> = (star.iter().zip(next))
            .map(|(a, b)| {
                let [ax, ay, bx, by_] = [a.x, a.y, b.x, b.y].map(|v| v as f64);
                etchy_core::geom::stadium(ax, ay, bx, by_, by.abs() as f64)
            })
            .collect();
        let edge = merge(&strokes);
        let other = match by > 0 {
            true => merge(&[strokes, vec![star.clone()]].concat()),
            false => etchy_core::diff_layer(&edge, &merge(std::slice::from_ref(&star))).added,
        };
        let diff = etchy_core::diff_layer(&own, &other);
        for shape in diff.added.shapes.iter().chain(&diff.removed.shapes) {
            assert!(
                etchy_core::is_no_wider_than(shape, 1_000),
                "{by}: {shape:?}"
            );
        }
    }
}

/// The check comes before the merge, which is what takes the memory.
#[test]
fn a_tangle_is_not_merged_first() {
    let bar = |n: i64| {
        let at = n * 5_000;
        [rect(at, 0, 1_000, 40 * MM), rect(0, at, 40 * MM, 1_000)]
    };
    let bars: Vec<Contour> = (0..4_000).flat_map(bar).collect();
    let started = std::time::Instant::now();
    assert!(etchy_core::grow(&bars, MM).is_err());
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}
