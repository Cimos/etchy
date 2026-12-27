//! Real exporter output must keep resolving after the G75 radius check (#491):
//! every Gerber KiCad wrote for the native corpus and the demo boards.

use etchy_core::resolve_layer;
use std::path::{Path, PathBuf};

const GERBER_EXTENSIONS: [&str; 10] = [
    "gbr", "gtl", "gbl", "gto", "gbo", "gts", "gbs", "gtp", "gbp", "gm1",
];

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            collect(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| GERBER_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        {
            out.push(path);
        }
    }
}

fn arcs(text: &str) -> usize {
    text.lines()
        .filter(|l| l.contains('I') && l.contains('J') && l.ends_with("D01*"))
        .count()
}

#[test]
fn kicad_exports_with_arcs_resolve() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "corpus/native/kicad/oracles",
        "crates/etchy-gui/assets/demo",
    ] {
        collect(&root.join(dir), &mut files);
    }
    files.sort();

    let mut arc_count = 0;
    let mut failures = Vec::new();
    for path in &files {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        arc_count += arcs(&String::from_utf8_lossy(&bytes));
        if let Err(e) = resolve_layer(&bytes) {
            failures.push(format!("{}: {e:#}", path.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(arc_count > 0, "no arcs in {} files", files.len());
}
