//! A second way to plot a board: straight from the file, with nothing of KiCad and
//! nothing of etchy's own check of the plots. It knows what is in the Mad_RP2040 boards
//! and stops at anything else.

use std::f64::consts::PI;
use std::fmt::Write;

use etchy_kicad::{parse, Node};

type Point = (f64, f64);

fn head(node: &Node) -> &str {
    node.as_list().map_or("", |l| l[0].text().unwrap_or(""))
}

fn all<'a>(node: &'a Node, name: &'a str) -> impl Iterator<Item = &'a Node> {
    let children = node.as_list().unwrap_or_default().iter();
    children.filter(move |n| head(n) == name)
}

fn one<'a>(node: &'a Node, name: &'a str) -> Option<&'a Node> {
    all(node, name).next()
}

fn word(node: &Node, at: usize) -> &str {
    let word = node.as_list().and_then(|l| l.get(at)?.text());
    word.unwrap_or_default()
}

fn number(node: &Node, at: usize) -> f64 {
    word(node, at).parse().unwrap()
}

fn point(node: &Node, name: &str) -> Point {
    let node = one(node, name).unwrap();
    (number(node, 1), number(node, 2))
}

fn is_on(node: &Node, layer: &str) -> bool {
    let names = all(node, "layer").chain(all(node, "layers"));
    let mut names = names.flat_map(|n| n.as_list().unwrap()[1..].iter());
    names.any(|n| match n.text().unwrap() {
        "*.Cu" => true,
        "F&B.Cu" => !layer.starts_with("In"),
        name => name == layer,
    })
}

/// Turned counter-clockwise on a page where Y points down.
fn turned((x, y): Point, degrees: f64) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos + y * sin, y * cos - x * sin)
}

fn plus(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}

/// A Gerber file that is being written.
struct Plot {
    sizes: Vec<f64>,
    body: String,
}

impl Plot {
    fn at(&mut self, (x, y): Point, code: &str) {
        let nm = |mm: f64| (mm * 1e6).round() as i64;
        writeln!(self.body, "X{}Y{}{code}*", nm(x), nm(-y)).unwrap();
    }

    fn pen(&mut self, size: f64) {
        self.sizes.push(size);
        writeln!(self.body, "D{}*", self.sizes.len() + 9).unwrap();
    }

    fn dot(&mut self, at: Point, size: f64) {
        self.pen(size);
        self.at(at, "D03");
    }

    fn line(&mut self, points: &[Point], width: f64) {
        self.pen(width);
        self.at(points[0], "D02");
        for p in &points[1..] {
            self.at(*p, "D01");
        }
    }

    fn area(&mut self, points: &[Point]) {
        self.body.push_str("G36*\n");
        self.at(points[0], "D02");
        for p in points[1..].iter().chain(&points[..1]) {
            self.at(*p, "D01");
        }
        self.body.push_str("G37*\n");
    }

    fn finish(self) -> Vec<u8> {
        let mut out = String::from("%FSLAX46Y46*%\n%MOMM*%\n");
        for (n, size) in self.sizes.iter().enumerate() {
            writeln!(out, "%ADD{}C,{size:.6}*%", n + 10).unwrap();
        }
        (out + "G01*\n%LPD*%\n" + &self.body + "M02*\n").into_bytes()
    }
}

/// Points along an arc through three points.
fn arc(a: Point, m: Point, b: Point) -> Vec<Point> {
    let d = 2.0 * (a.0 * (m.1 - b.1) + m.0 * (b.1 - a.1) + b.0 * (a.1 - m.1));
    let square = |p: Point| p.0 * p.0 + p.1 * p.1;
    let centre = (
        (square(a) * (m.1 - b.1) + square(m) * (b.1 - a.1) + square(b) * (a.1 - m.1)) / d,
        (square(a) * (b.0 - m.0) + square(m) * (a.0 - b.0) + square(b) * (m.0 - a.0)) / d,
    );
    let angle = |p: Point| (p.1 - centre.1).atan2(p.0 - centre.0);
    let radius = (a.0 - centre.0).hypot(a.1 - centre.1);
    let from = angle(a);
    let around = |to: f64| (to - from).rem_euclid(2.0 * PI);
    let mut sweep = around(angle(b));
    if around(angle(m)) > sweep {
        sweep -= 2.0 * PI;
    }
    let steps = 128;
    let along = (1..steps).map(|n| from + sweep * f64::from(n) / f64::from(steps));
    let along = along.map(|t| (centre.0 + radius * t.cos(), centre.1 + radius * t.sin()));
    [a].into_iter().chain(along).chain([b]).collect()
}

/// The shape of a pad around its own middle, before it is turned.
fn draw_pad(plot: &mut Plot, pad: &Node, middle: Point, angle: f64) {
    let on_board = |p: Point| plus(middle, turned(p, angle));
    let (w, h) = point(pad, "size");
    let corners = |w: f64, h: f64| {
        let (w, h) = (w / 2.0, h / 2.0);
        [(-w, -h), (w, -h), (w, h), (-w, h)].map(on_board)
    };
    match word(pad, 3) {
        "circle" => plot.dot(middle, w),
        "rect" => plot.area(&corners(w, h)),
        "oval" => {
            let half = ((w - h).max(0.0) / 2.0, (h - w).max(0.0) / 2.0);
            let ends = [half, (-half.0, -half.1)].map(on_board);
            plot.line(&ends, w.min(h));
        }
        "roundrect" => {
            let r = w.min(h) * number(one(pad, "roundrect_rratio").unwrap(), 1);
            assert!(one(pad, "chamfer").is_none());
            plot.area(&corners(w - 2.0 * r, h));
            plot.area(&corners(w, h - 2.0 * r));
            for corner in corners(w - 2.0 * r, h - 2.0 * r) {
                plot.dot(corner, 2.0 * r);
            }
        }
        "custom" => {
            match word(one(one(pad, "options").unwrap(), "anchor").unwrap(), 1) {
                "rect" => plot.area(&corners(w, h)),
                "circle" => plot.dot(middle, w),
                other => panic!("anchor {other}"),
            }
            for shape in one(pad, "primitives").unwrap().as_list().unwrap()[1..].iter() {
                assert_eq!(number(one(shape, "width").unwrap(), 1), 0.0);
                match head(shape) {
                    "gr_circle" => {
                        let (c, e) = (point(shape, "center"), point(shape, "end"));
                        let radius = (c.0 - e.0).hypot(c.1 - e.1);
                        plot.dot(on_board(c), 2.0 * radius);
                    }
                    "gr_poly" => {
                        let points = one(shape, "pts").unwrap();
                        let points = all(points, "xy").map(|p| (number(p, 1), number(p, 2)));
                        let points: Vec<Point> = points.map(on_board).collect();
                        plot.area(&points);
                    }
                    other => panic!("a pad with {other}"),
                }
            }
        }
        other => panic!("a pad of shape {other}"),
    }
}

fn copper(root: &Node, layer: &str) -> Vec<u8> {
    let mut plot = Plot {
        sizes: vec![],
        body: String::new(),
    };
    for node in root.as_list().unwrap() {
        match head(node) {
            "segment" if is_on(node, layer) => {
                let width = number(one(node, "width").unwrap(), 1);
                plot.line(&[point(node, "start"), point(node, "end")], width);
            }
            "arc" if is_on(node, layer) => {
                let width = number(one(node, "width").unwrap(), 1);
                let [a, m, b] = ["start", "mid", "end"].map(|p| point(node, p));
                plot.line(&arc(a, m, b), width);
            }
            // All vias of these boards go through.
            "via" => plot.dot(point(node, "at"), number(one(node, "size").unwrap(), 1)),
            "zone" => {
                for area in all(node, "filled_polygon").filter(|a| is_on(a, layer)) {
                    let points = all(one(area, "pts").unwrap(), "xy");
                    let points: Vec<Point> = points.map(|p| (number(p, 1), number(p, 2))).collect();
                    plot.area(&points);
                }
            }
            name if name.starts_with("gr_") => assert!(!is_on(node, layer), "{name}"),
            "footprint" => {
                let at = one(node, "at").unwrap();
                let place = (number(at, 1), number(at, 2));
                let angle = word(at, 3).parse().unwrap_or(0.0);
                for child in node.as_list().unwrap() {
                    if head(child) == "fp_poly" && is_on(child, layer) {
                        // The copper of a net tie, filled and without a border.
                        let border = one(one(child, "stroke").unwrap(), "width").unwrap();
                        assert_eq!(number(border, 1), 0.0);
                        let points = all(one(child, "pts").unwrap(), "xy");
                        let points = points.map(|p| (number(p, 1), number(p, 2)));
                        let points: Vec<Point> =
                            points.map(|p| plus(place, turned(p, angle))).collect();
                        plot.area(&points);
                        continue;
                    }
                    if head(child) != "pad" {
                        let name = head(child);
                        assert!(!name.starts_with("fp_") || !is_on(child, layer), "{name}");
                        continue;
                    }
                    let own = one(child, "at").unwrap();
                    let middle = turned((number(own, 1), number(own, 2)), angle);
                    let turn: f64 = word(own, 3).parse().unwrap_or(0.0);
                    let drill = one(child, "drill");
                    let offset = drill.and_then(|d| one(d, "offset"));
                    let offset = offset.map_or((0.0, 0.0), |o| (number(o, 1), number(o, 2)));
                    let middle = plus(plus(place, middle), turned(offset, turn));
                    // KiCad leaves out the ring of a hole that has none.
                    let bare = word(child, 2) == "np_thru_hole"
                        && point(child, "size").0 == number(drill.unwrap(), 1);
                    // KiCad gives a plated hole a ring on every layer, also where the file
                    // says `F&B.Cu`.
                    let on = is_on(child, layer) || word(child, 2) == "thru_hole";
                    if on && !bare {
                        draw_pad(&mut plot, child, middle, turn);
                    }
                }
            }
            _ => {}
        }
    }
    plot.finish()
}

fn holes(root: &Node, plated: bool) -> Vec<u8> {
    let mut found: Vec<(f64, String)> = Vec::new();
    let mm = |(x, y): Point| format!("X{:.3}Y{:.3}", x, -y);
    if plated {
        for via in all(root, "via") {
            let size = number(one(via, "drill").unwrap(), 1);
            found.push((size, mm(point(via, "at"))));
        }
    }
    for footprint in all(root, "footprint") {
        let at = one(footprint, "at").unwrap();
        let place = (number(at, 1), number(at, 2));
        let angle = word(at, 3).parse().unwrap_or(0.0);
        for pad in all(footprint, "pad") {
            let kind = if plated { "thru_hole" } else { "np_thru_hole" };
            if word(pad, 2) != kind {
                continue;
            }
            let own = one(pad, "at").unwrap();
            let middle = plus(place, turned((number(own, 1), number(own, 2)), angle));
            let turn: f64 = word(own, 3).parse().unwrap_or(0.0);
            let drill = one(pad, "drill").unwrap();
            if word(drill, 1) == "oval" {
                let (w, h) = (number(drill, 2), number(drill, 3));
                let half = ((w - h).max(0.0) / 2.0, (h - w).max(0.0) / 2.0);
                let ends = [(-half.0, -half.1), half].map(|p| plus(middle, turned(p, turn)));
                found.push((w.min(h), format!("{}G85{}", mm(ends[0]), mm(ends[1]))));
            } else {
                found.push((number(drill, 1), mm(middle)));
            }
        }
    }
    let mut sizes: Vec<f64> = found.iter().map(|(size, _)| *size).collect();
    sizes.sort_by(f64::total_cmp);
    sizes.dedup();
    let mut out = String::from("M48\nMETRIC\n");
    for (n, size) in sizes.iter().enumerate() {
        writeln!(out, "T{}C{size:.3}", n + 1).unwrap();
    }
    out.push_str("%\nG90\nG05\n");
    for (n, size) in sizes.iter().enumerate() {
        writeln!(out, "T{}", n + 1).unwrap();
        for (_, at) in found.iter().filter(|(s, _)| s == size) {
            writeln!(out, "{at}").unwrap();
        }
    }
    (out + "M30\n").into_bytes()
}

/// The copper layers and the drill files, under the names etchy gives KiCad's.
pub fn plot(board: &[u8]) -> Vec<(String, Vec<u8>)> {
    let root = parse(board).unwrap().root;
    let layers = [
        ("F.Cu", "board-F_Cu.gtl"),
        ("In1.Cu", "board-In1_Cu.g1"),
        ("In2.Cu", "board-In2_Cu.g2"),
        ("B.Cu", "board-B_Cu.gbl"),
    ];
    let mut files: Vec<(String, Vec<u8>)> = layers
        .iter()
        .map(|(layer, name)| (name.to_string(), copper(&root, layer)))
        .collect();
    files.push(("board-PTH.drl".into(), holes(&root, true)));
    files.push(("board-NPTH.drl".into(), holes(&root, false)));
    files
}
