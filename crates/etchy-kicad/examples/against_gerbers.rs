//! Compares a board that etchy draws with the Gerbers that KiCad made of it.
//!
//!     cargo run --release -p etchy-kicad --example against_gerbers -- BOARD FOLDER
//!
//! FOLDER has what `kicad-cli pcb export gerbers` and `drill --excellon-separate-th` write.
//! Prints what is not drawn, and each layer with differences wider than 15 um.

use std::path::Path;

use etchy_core::{diff_layer, is_no_wider_than, polygonize_gerber, resolve_excellon, PolygonSet};
use etchy_kicad::{draw, objects, parse};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (board, folder) = (Path::new(&args[1]), Path::new(&args[2]));
    let start = std::time::Instant::now();
    let bytes = std::fs::read(board).expect("the board");
    let parsed = match parse(&bytes) {
        Ok(parsed) => parsed,
        Err(e) => return println!("NOT READ: {e}"),
    };
    let drawn = match draw(&parsed) {
        Ok(drawn) => drawn,
        Err(e) => return println!("NOT DRAWN: {e}"),
    };
    match objects(&parsed) {
        Ok(list) => println!(
            "{} objects, drawn in {:.1} s",
            list.len(),
            start.elapsed().as_secs_f64()
        ),
        Err(e) => println!("NO OBJECTS: {e}"),
    }
    for n in &drawn.not_drawn {
        let layer = n.layer.as_deref().unwrap_or("-");
        println!(
            "  not drawn: {} x {} on {layer}: {}",
            n.count, n.record, n.reason
        );
    }
    if !drawn.open_ends.is_empty() {
        println!("  the outline has {} open ends", drawn.open_ends.len());
    }
    let stem = board.file_stem().unwrap().to_string_lossy().into_owned();
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .expect("the folder")
        .flatten()
        .collect();
    files.sort_by_key(|f| f.file_name());
    let mut same = 0;
    for file in files {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&format!("{stem}-")) else {
            continue;
        };
        let Some((layer, end)) = rest.rsplit_once('.') else {
            continue;
        };
        let bytes = std::fs::read(file.path()).unwrap();
        let (own, theirs): (&PolygonSet, _) = if end == "drl" {
            let is_plated = match layer {
                "PTH" => true,
                "NPTH" => false,
                _ => {
                    println!("  not compared: {name}");
                    continue;
                }
            };
            let through = |h: &&etchy_kicad::Holes| {
                h.is_plated == is_plated && h.from == "F.Cu" && h.to == "B.Cu"
            };
            let Some(own) = drawn.holes.iter().find(through) else {
                continue;
            };
            (&own.geometry, resolve_excellon(&bytes))
        } else if end == "gbrjob" {
            continue;
        } else {
            let plain = |s: &str| s.replace(['.', ' ', '/'], "_");
            let own = drawn.layers.iter().find(|l| {
                let named = l.layer.user_name.as_deref();
                plain(&l.layer.internal_name) == layer || named.is_some_and(|n| plain(n) == layer)
            });
            let Some(own) = own else {
                println!("  no layer for {name}");
                continue;
            };
            (&own.geometry, polygonize_gerber(&bytes))
        };
        let theirs = match theirs {
            Ok(theirs) => theirs,
            Err(e) => {
                println!("  {name}: {e}");
                continue;
            }
        };
        let diff = diff_layer(&theirs, own);
        let wide = |set: &PolygonSet| -> Vec<etchy_core::Shape> {
            let own = set.shapes.iter().filter(|s| !is_no_wider_than(s, 15_000));
            own.cloned().collect()
        };
        let (more, less) = (wide(&diff.added), wide(&diff.removed));
        if more.is_empty() && less.is_empty() {
            same += 1;
            continue;
        }
        let at = |set: &[etchy_core::Shape]| -> String {
            let largest = set.iter().max_by(|a, b| {
                let area = |s: &etchy_core::Shape| PolygonSet::new(vec![s.clone()]).area_mm2();
                area(a).total_cmp(&area(b))
            });
            largest.map_or(String::new(), |s| {
                let area = PolygonSet::new(vec![s.clone()]).area_mm2();
                format!(
                    ", largest {area:.4} mm2 at {:.3} {:.3}",
                    s[0][0].x as f64 / 1e6,
                    -s[0][0].y as f64 / 1e6
                )
            })
        };
        println!(
            "  {layer}: {} more{}; {} less{}",
            more.len(),
            at(&more),
            less.len(),
            at(&less)
        );
    }
    println!("  {same} files are the same");
}
