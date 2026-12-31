//! Headless SVG export of a layer's diff — a pure string builder (no I/O, no
//! extra dependencies). The CLI calls [`layer_svg`] per changed layer and writes
//! the returned document to disk; core itself never touches the filesystem.
//!
//! The SVG draws three stacked groups: the faint **base** board (new revision),
//! then **removed** copper (`#ff5d73`) and **added** copper (`#46d18a`) on top.
//! etchy contours are outer-CCW / holes-CW, so each shape becomes one `<path>`
//! with `fill-rule:evenodd` — holes fall out for free. Integer-nm coordinates are
//! scaled to mm (÷1e6) and the Y axis is flipped so the export reads the same way
//! up as a board does (SVG Y grows downward; board Y grows upward).

use crate::geo::{PolygonSet, NM_PER_MM};
use crate::report::{DrillTableReport, LayerReport};
use crate::view::{BoardDiff, LayerView};

/// Base (unchanged board) fill — faint grey so the diff colours read on top.
const BASE_FILL: &str = "#cfcfcf";
/// Removed copper (present only in the old revision). etchy red.
const REMOVED_FILL: &str = "#ff5d73";
/// Added copper (present only in the new revision). etchy green.
const ADDED_FILL: &str = "#46d18a";

/// nm → mm for an SVG coordinate, formatted compactly (trailing zeros trimmed).
fn mm(nm: i64) -> String {
    mm_to(nm, EXACT)
}

/// Decimals of a mm: all of them for a file, and a thousandth of a mm for a picture in a report,
/// which is less than anybody can see and makes it a lot smaller.
const EXACT: usize = 6;
const TO_LOOK_AT: usize = 3;

fn mm_to(nm: i64, decimals: usize) -> String {
    let v = nm as f64 / NM_PER_MM as f64;
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// One `PolygonSet` → SVG `<path>` data. Each shape (outer + holes) is one
/// subpath group; `fill-rule:evenodd` on the element cuts the holes. Y is flipped
/// about `max_y` (the bbox top) so board-up maps to SVG-down.
fn paths_for(set: &PolygonSet, fill: &str, max_y: i64, decimals: usize) -> Vec<String> {
    let mut out = Vec::new();
    for shape in &set.shapes {
        let mut d = String::new();
        for ring in shape {
            if ring.len() < 3 {
                continue;
            }
            let mut before = None;
            for p in ring {
                let own = (mm_to(p.x, decimals), mm_to(max_y - p.y, decimals));
                // Rounded, points can be at the same place.
                if before.as_ref() == Some(&own) {
                    continue;
                }
                let cmd = if before.is_none() { 'M' } else { 'L' };
                d.push_str(&format!("{cmd}{} {} ", own.0, own.1));
                before = Some(own);
            }
            d.push('Z');
        }
        if !d.is_empty() {
            out.push(format!(
                "<path d=\"{}\" fill=\"{fill}\" fill-rule=\"evenodd\"/>",
                d.trim_end()
            ));
        }
    }
    out
}

/// Combined bounding box of a layer's base + diff geometry, in nm, or `None` when
/// the layer is entirely empty.
fn layer_bbox(layer: &LayerView) -> Option<[i64; 4]> {
    let mut bb: Option<[i64; 4]> = None;
    for set in [&layer.new, &layer.removed, &layer.added] {
        if let Some(b) = set.bbox_nm() {
            bb = Some(match bb {
                None => b,
                Some(a) => [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ],
            });
        }
    }
    bb
}

/// Render one paired layer's diff to a standalone SVG document string, using the
/// etchy default added/removed colours. The CLI's output is stable through this
/// entry point; a caller with a user-chosen palette uses [`layer_svg_with_colors`].
///
/// Pure: no I/O. The CLI writes the result to `<layer>.svg`. The viewBox is in
/// mm, computed from the layer's combined bounding box; an empty layer yields a
/// minimal valid (1×1) document so callers never have to special-case it.
pub fn layer_svg(layer: &LayerView) -> String {
    layer_svg_with_colors(layer, ADDED_FILL, REMOVED_FILL)
}

/// Like [`layer_svg`], but with caller-supplied fills for added/removed copper so
/// an export matches the diff colours shown on screen (#244) — including the
/// colour-safe preset (#155). `added_fill`/`removed_fill` are any valid SVG fill
/// (e.g. `"#3b82f6"`); the unchanged base stays the faint grey [`BASE_FILL`].
pub fn layer_svg_with_colors(layer: &LayerView, added_fill: &str, removed_fill: &str) -> String {
    draw_layer(layer, added_fill, removed_fill, EXACT)
}

fn draw_layer(layer: &LayerView, added_fill: &str, removed_fill: &str, decimals: usize) -> String {
    let bb = layer_bbox(layer).unwrap_or([0, 0, NM_PER_MM, NM_PER_MM]);
    let [min_x, min_y, max_x, max_y] = bb;
    let w_nm = (max_x - min_x).max(1);
    let h_nm = (max_y - min_y).max(1);

    let mut body = Vec::new();
    body.extend(paths_for(&layer.new, BASE_FILL, max_y, decimals));
    body.extend(paths_for(&layer.removed, removed_fill, max_y, decimals));
    body.extend(paths_for(&layer.added, added_fill, max_y, decimals));

    // viewBox: min-x/min-y in mm (Y origin shifts to 0 after the flip), width/height in mm.
    let view_box = format!("{} {} {} {}", mm(min_x), mm(0), mm(w_nm), mm(h_nm));
    let mut doc = String::new();
    doc.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{view_box}\" \
         width=\"{}mm\" height=\"{}mm\">\n",
        mm(w_nm),
        mm(h_nm)
    ));
    doc.push_str(&format!(
        "<title>etchy diff — {}</title>\n",
        xml_escape(&layer.name())
    ));
    for p in body {
        doc.push_str(&p);
        doc.push('\n');
    }
    doc.push_str("</svg>\n");
    doc
}

/// Minimal XML text escaping for the `<title>`.
pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Per-layer copper-area report as CSV (#60), for downstream use (e.g. a thermal
/// estimate). `old_copper_mm2`/`new_copper_mm2` are the **unioned** total copper on
/// each side (overlaps counted once — see [`PolygonSet::copper_area_mm2`]);
/// `added`/`removed` are the diff magnitudes (already clean from the boolean engine).
pub fn board_areas_csv(diff: &BoardDiff) -> String {
    let mut s = String::from("layer,old_copper_mm2,new_copper_mm2,added_mm2,removed_mm2\n");
    for l in &diff.layers {
        s.push_str(&format!(
            "{},{:.5},{:.5},{:.5},{:.5}\n",
            l.name(),
            l.old.copper_area_mm2(),
            l.new.copper_area_mm2(),
            l.added.area_mm2(),
            l.removed.area_mm2(),
        ));
    }
    s
}

/// Inline stylesheet for the HTML report — etchy's brand palette, self-contained.
const REPORT_STYLE: &str = "<style>\n\
:root{--bg:#0b0f0e;--cream:#f4f1e8;--copper:#e8a33d;--add:#46d18a;--rem:#ff5d73;--dim:#b8bec9;}\n\
*{box-sizing:border-box;}\n\
body{margin:0;background:var(--bg);color:var(--cream);\
font:15px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,Helvetica,Arial,sans-serif;}\n\
header{padding:20px 24px;border-bottom:1px solid #262c38;}\n\
h1{margin:0;color:var(--copper);font-size:28px;letter-spacing:.5px;}\n\
.rev{font-size:16px;margin-top:4px;overflow-wrap:anywhere;}\n\
.totals{margin-top:8px;color:var(--dim);}\n\
.add{color:var(--add);} .rem{color:var(--rem);}\n\
body>*{max-width:1000px;margin-left:auto;margin-right:auto;}\n\
body>p,body>details{padding:4px 24px;}\n\
.warn{margin-top:12px;margin-bottom:12px;padding:10px 14px;border:1px solid var(--copper);border-radius:8px;color:var(--copper);}\n\
.warn ul{margin:4px 0 0;padding-left:20px;color:var(--cream);}\n\
section{padding:16px 24px;border-bottom:1px solid #1c2320;}\n\
h2{margin:0 0 4px;font-size:18px;}\n\
a{color:var(--copper);}\n\
.mag{color:var(--dim);font-size:14px;margin-bottom:10px;}\n\
.diff svg{width:100%;height:auto;max-height:90vh;background:#0e1512;\
border:1px solid #262c38;border-radius:6px;}\n\
.wide{overflow-x:auto;}\n\
table{border-collapse:collapse;font-variant-numeric:tabular-nums;}\n\
td,th{padding:3px 14px 3px 0;text-align:left;border-bottom:1px solid #1c2320;}\n\
th{color:var(--dim);font-weight:normal;}\n\
summary{cursor:pointer;color:var(--dim);margin-top:8px;}\n\
.key b{display:inline-block;width:12px;height:12px;border-radius:3px;margin:0 6px 0 14px;vertical-align:-1px;}\n\
.key b:first-child{margin-left:0;}\n\
.none{color:#8b93a3;} footer{padding:16px 24px;color:#6b7280;font-size:13px;}\n\
@media print{body{background:#fff;color:#000;}section{break-inside:avoid;}}\n\
</style>\n";

/// A self-contained HTML report of the whole diff: totals, any warnings, and each
/// changed layer's overlay (the per-layer SVG, inlined) with its magnitudes. One
/// file, no external assets — shareable and printable. Pure (no I/O); the CLI
/// writes the returned string to disk.
pub fn board_report_html(diff: &BoardDiff, old: &str, new: &str) -> String {
    board_report_html_with_limit(diff, old, new, 10)
}

pub fn board_report_html_with_limit(
    diff: &BoardDiff,
    old: &str,
    new: &str,
    limit: usize,
) -> String {
    board_report_html_with_waivers(diff, old, new, limit, None)
}

/// [`board_report_html_with_limit`] plus a Waivers section (#425) listing every
/// waiver with its matched region count, area and reason, stale waivers, and
/// regions that partially overlap a waiver and so stay unwaived.
pub fn board_report_html_with_waivers(
    diff: &BoardDiff,
    old: &str,
    new: &str,
    limit: usize,
    waivers: Option<&crate::waiver::WaiverReport>,
) -> String {
    let t = &diff.report.totals;
    let mut s = String::with_capacity(4096);
    s.push_str("<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n");
    s.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    s.push_str(&format!(
        "<title>etchy diff — {} → {}</title>\n",
        xml_escape(old),
        xml_escape(new)
    ));
    s.push_str(REPORT_STYLE);
    s.push_str("</head><body>\n");
    s.push_str(&format!(
        "<header><h1>etchy</h1><div class=\"rev\">{} &rarr; {}</div>\
         <div class=\"totals\">{} of {} layers changed &middot; \
         <span class=\"add\">+{:.4} mm&sup2;</span> \
         <span class=\"rem\">&minus;{:.4} mm&sup2;</span></div></header>\n",
        xml_escape(old),
        xml_escape(new),
        t.layers_changed,
        t.layers_total,
        t.added_area_mm2,
        t.removed_area_mm2,
    ));
    s.push_str(&overview(diff));
    let mut warnings = diff.report.warnings.clone();
    warnings.extend(waivers.iter().flat_map(|w| w.warnings()));
    if !warnings.is_empty() {
        s.push_str("<div class=\"warn\">Warnings<ul>");
        for w in &warnings {
            s.push_str(&format!("<li>{}</li>", xml_escape(w)));
        }
        s.push_str("</ul></div>\n");
    }
    if let Some(w) = waivers {
        s.push_str(&w.to_html(limit));
    }
    let mut any = false;
    for (at, layer) in diff.layers.iter().enumerate() {
        if !layer.is_changed() {
            continue;
        }
        any = true;
        // Match on the labels too: a pack can hold two layers of one kind (two
        // generic drill files), and each must get its own tables.
        let report = diff.report.layers.iter().find(|r| {
            r.kind == layer.kind.kind_str()
                && r.inner_index == layer.kind.inner_index()
                && r.label_old == layer.label_old
                && r.label_new == layer.label_new
        });
        // A drill layer whose geometry is identical but whose hole counts
        // differ (a hole drilled twice at one spot, #456) has an empty
        // overlay; say where the change is and show only its table.
        if report.is_some_and(LayerReport::drill_counts_only) {
            s.push_str(&format!(
                "<section id=\"layer{at}\"><h2>{}</h2><div class=\"mag\">geometry unchanged; \
                 changed in the drill table only (hole or slot counts)</div>\n",
                xml_escape(&layer.name())
            ));
        } else {
            let c = &layer.change;
            s.push_str(&format!(
                "<section id=\"layer{at}\"><h2>{}</h2><div class=\"mag\">\
                 <span class=\"add\">+{:.4} mm&sup2;</span> \
                 <span class=\"rem\">&minus;{:.4} mm&sup2;</span> &middot; \
                 +{} / &minus;{} regions</div>\n<div class=\"diff\">\n",
                xml_escape(&layer.name()),
                c.added_area_mm2(),
                c.removed_area_mm2(),
                c.added_region_count,
                c.removed_region_count,
            ));
            s.push_str(&draw_layer(layer, ADDED_FILL, REMOVED_FILL, TO_LOOK_AT));
            s.push_str("\n</div>");
        }
        if let Some(report) = report {
            if let Some(table) = report.shown_drill_table() {
                s.push_str(&drill_table_html(table));
            }
            if !report.regions.is_empty() {
                let top = report.top_regions(limit);
                let has_labels = top.iter().any(|r| r.labels_text().is_some());
                s.push_str(&format!(
                    "<details><summary>Largest changed regions (top {limit})</summary>\
                     <div class=\"wide\"><table><thead><tr><th>Change</th><th>Area mm²</th>\
                     <th>From x, y to x, y in mm</th><th>Middle in mm</th>{}</tr></thead><tbody>",
                    if has_labels {
                        "<th>Belongs to</th>"
                    } else {
                        ""
                    }
                ));
                for r in top {
                    s.push_str(&format!(
                        "<tr><td>{}</td><td>{:.4}</td><td>{}</td><td>{}</td>",
                        r.change_str(),
                        r.area_mm2,
                        xml_escape(&r.bbox_mm_text()),
                        xml_escape(&r.centroid_mm_text()),
                    ));
                    if has_labels {
                        let labels = r.labels_text().unwrap_or_default();
                        s.push_str(&format!("<td>{}</td>", xml_escape(&labels)));
                    }
                    s.push_str("</tr>");
                }
                s.push_str("</tbody></table></div></details>");
            }
        }
        s.push_str("</section>\n");
    }
    if !any {
        s.push_str(
            "<section><p class=\"none\">No changes — the two revisions are identical.</p></section>\n",
        );
    }
    s.push_str(
        "<footer>Made with etchy, which compares two revisions of a circuit board.</footer>\n",
    );
    s.push_str("</body></html>\n");
    s
}

/// What the colours mean, and each layer that changed with a link to its picture.
fn overview(diff: &BoardDiff) -> String {
    let (changed, same): (Vec<_>, Vec<_>) =
        (diff.layers.iter().enumerate()).partition(|(_, layer)| layer.is_changed());
    if changed.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "<section><div class=\"key\"><b style=\"background:{ADDED_FILL}\"></b>added\
         <b style=\"background:{REMOVED_FILL}\"></b>removed\
         <b style=\"background:{BASE_FILL}\"></b>as before</div>\n\
         <div class=\"wide\"><table><thead><tr><th>Changed layer</th><th>Added</th><th>Removed</th>\
         </tr></thead><tbody>"
    );
    for (at, layer) in changed {
        s.push_str(&format!(
            "<tr><td><a href=\"#layer{at}\">{}</a></td><td class=\"add\">{:.4} mm²</td>\
             <td class=\"rem\">{:.4} mm²</td></tr>",
            xml_escape(&layer.name()),
            layer.change.added_area_mm2(),
            layer.change.removed_area_mm2(),
        ));
    }
    s.push_str("</tbody></table></div>\n");
    if !same.is_empty() {
        let names: Vec<String> = same.iter().map(|(_, l)| xml_escape(&l.name())).collect();
        s.push_str(&format!(
            "<div class=\"mag\">unchanged: {}</div>\n",
            names.join(", ")
        ));
    }
    s.push_str("</section>\n");
    s
}

/// One drill layer's tool table as an HTML table (same cells as the Markdown).
fn drill_table_html(table: &DrillTableReport) -> String {
    let (header, rows) = table.cells();
    let mut s = String::from("<h3>Drill table</h3><div class=\"wide\"><table><thead><tr>");
    for h in header {
        s.push_str(&format!("<th>{}</th>", xml_escape(h)));
    }
    s.push_str("</tr></thead><tbody>");
    for cells in rows {
        s.push_str("<tr>");
        for c in cells {
            s.push_str(&format!("<td>{}</td>", xml_escape(&c)));
        }
        s.push_str("</tr>");
    }
    s.push_str("</tbody></table></div>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Pt;
    use crate::model::LayerKind;
    use crate::report::{DiffReport, LayerReport, LayerStatus};

    fn square(x: i64, y: i64, s: i64) -> Vec<Vec<Pt>> {
        vec![vec![
            Pt::new(x, y),
            Pt::new(x + s, y),
            Pt::new(x + s, y + s),
            Pt::new(x, y + s),
        ]]
    }

    fn synthetic_layer() -> LayerView {
        let s = 1_000_000; // 1 mm
                           // base/new: square at origin; removed: small square; added: small square.
        let new = PolygonSet::new(vec![square(0, 0, 4 * s)]);
        let removed = PolygonSet::new(vec![square(s, s, s)]);
        let added = PolygonSet::new(vec![square(2 * s, 2 * s, s)]);
        LayerView {
            kind: LayerKind::TopCopper,
            label_old: Some("F_Cu".into()),
            label_new: Some("F_Cu".into()),
            status: LayerStatus::Changed,
            old: std::sync::Arc::new(PolygonSet::default()),
            new: std::sync::Arc::new(new),
            added,
            removed,
            change: crate::diff::LayerChange::default(),
        }
    }

    #[test]
    fn svg_has_expected_paths_viewbox_and_colours() {
        let svg = layer_svg(&synthetic_layer());

        // One <path> per shape: base + removed + added = 3.
        assert_eq!(svg.matches("<path").count(), 3, "one path per shape");

        // mm-scaled viewBox: 4 mm board → width/height 4 mm.
        assert!(
            svg.contains("viewBox=\"0 0 4 4\""),
            "viewBox should be mm-scaled (0 0 4 4); got:\n{svg}"
        );
        assert!(svg.contains("width=\"4mm\""));

        // Diff colours present.
        assert!(svg.contains(ADDED_FILL), "added colour #46d18a");
        assert!(svg.contains(REMOVED_FILL), "removed colour #ff5d73");
        // evenodd so holes fall out.
        assert!(svg.contains("fill-rule=\"evenodd\""));
        assert!(svg.trim_start().starts_with("<svg"));
    }

    #[test]
    fn layer_svg_with_colors_uses_the_supplied_fills() {
        // A colour-safe user palette (#155): blue added / orange removed. The
        // export must carry those, not the etchy default red/green (#244).
        let added = "#3b82f6";
        let removed = "#f59e0b";
        let svg = layer_svg_with_colors(&synthetic_layer(), added, removed);
        assert!(svg.contains(added), "added uses the supplied colour");
        assert!(svg.contains(removed), "removed uses the supplied colour");
        // The defaults must NOT leak into the diff fills when a palette is given.
        assert!(!svg.contains(ADDED_FILL), "default green must not appear");
        assert!(!svg.contains(REMOVED_FILL), "default red must not appear");
        // The unchanged base stays the neutral grey regardless of palette.
        assert!(svg.contains(BASE_FILL), "base fill unchanged");
        // `layer_svg` stays on the etchy defaults (CLI output is stable).
        let default_svg = layer_svg(&synthetic_layer());
        assert!(default_svg.contains(ADDED_FILL) && default_svg.contains(REMOVED_FILL));
    }

    #[test]
    fn empty_layer_yields_valid_minimal_svg() {
        let layer = LayerView {
            kind: LayerKind::TopCopper,
            label_old: None,
            label_new: None,
            status: LayerStatus::Unchanged,
            old: std::sync::Arc::new(PolygonSet::default()),
            new: std::sync::Arc::new(PolygonSet::default()),
            added: PolygonSet::default(),
            removed: PolygonSet::default(),
            change: crate::diff::LayerChange::default(),
        };
        let svg = layer_svg(&layer);
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
        assert_eq!(svg.matches("<path").count(), 0);
    }

    #[test]
    fn y_is_flipped_not_upside_down() {
        // A point at the board top (max y) must map to SVG y=0 (top of the doc).
        let s = 1_000_000;
        let layer = LayerView {
            kind: LayerKind::TopCopper,
            label_old: None,
            label_new: Some("F_Cu".into()),
            status: LayerStatus::Changed,
            old: std::sync::Arc::new(PolygonSet::default()),
            new: std::sync::Arc::new(PolygonSet::new(vec![square(0, 0, 2 * s)])),
            added: PolygonSet::default(),
            removed: PolygonSet::default(),
            change: crate::diff::LayerChange::default(),
        };
        let svg = layer_svg(&layer);
        // The first vertex (0,0) in board space is the BOTTOM; flipped it is y=2.
        assert!(
            svg.contains("M0 2 "),
            "board-bottom maps to SVG y=max; got:\n{svg}"
        );
    }

    #[test]
    fn html_report_is_self_contained_with_the_changed_layer() {
        let layer = synthetic_layer();
        let report = DiffReport::new(
            vec![LayerReport::new(
                layer.kind,
                layer.label_old.clone(),
                layer.label_new.clone(),
                layer.status,
                &layer.change,
            )],
            Vec::new(),
        );
        let diff = crate::view::BoardDiff {
            report,
            layers: vec![layer],
        };
        let html = board_report_html(&diff, "revA", "revB");
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<title>etchy diff — revA → revB"));
        assert!(html.contains("<style>"), "inline CSS = self-contained");
        assert!(html.contains("<svg"), "embedded per-layer overlay");
        assert!(html.contains("top-copper"), "the changed layer name");
        assert!(html.trim_end().ends_with("</html>"));
        // Self-contained: no external assets to fetch (no <img src>, no <link href>).
        assert!(!html.contains("src="));
        assert!(
            html.contains("href=\"#layer0\""),
            "the overview leads to the layer"
        );
        assert_eq!(
            html.matches("href=").count(),
            html.matches("href=\"#").count()
        );
    }

    #[test]
    fn html_report_shows_drill_tables() {
        use crate::excellon::{DrillTools, ToolCount};
        let tools = |holes: u32| DrillTools {
            by_diameter_um: [(300, ToolCount { holes, slots: 0 })].into(),
        };
        let mut drill = synthetic_layer();
        drill.kind = LayerKind::Drill(crate::model::DrillKind::Plated);
        let mut changed = LayerReport::new(
            drill.kind,
            drill.label_old.clone(),
            drill.label_new.clone(),
            drill.status,
            &drill.change,
        );
        changed.drill_table = DrillTableReport::compare(Some(&tools(2)), Some(&tools(3)));
        // Unchanged geometry, different count (#456): the layer is changed, but
        // its section has no overlay, only the table.
        let twice_view = LayerView {
            kind: LayerKind::Drill(crate::model::DrillKind::NonPlated),
            label_old: Some("old-NPTH.drl".into()),
            label_new: Some("new-NPTH.drl".into()),
            status: LayerStatus::Changed,
            old: std::sync::Arc::new(PolygonSet::default()),
            new: std::sync::Arc::new(PolygonSet::default()),
            added: PolygonSet::default(),
            removed: PolygonSet::default(),
            change: crate::diff::LayerChange::default(),
        };
        let mut twice = LayerReport::new(
            twice_view.kind,
            twice_view.label_old.clone(),
            twice_view.label_new.clone(),
            twice_view.status,
            &twice_view.change,
        );
        twice.set_drill_table(DrillTableReport::compare(Some(&tools(1)), Some(&tools(2))));
        let diff = crate::view::BoardDiff {
            report: DiffReport::new(vec![changed, twice], Vec::new()),
            layers: vec![drill, twice_view],
        };
        let html = board_report_html(&diff, "revA", "revB");
        assert_eq!(html.matches("<h3>Drill table</h3>").count(), 2, "{html}");
        assert_eq!(
            html.matches("<svg").count(),
            1,
            "no overlay for counts only"
        );
        assert!(html.contains("<tr><td>0.300</td><td>2</td><td>3</td><td>changed</td></tr>"));
        assert!(html.contains(
            "<h2>drill-npth</h2><div class=\"mag\">geometry unchanged; \
             changed in the drill table only"
        ));
        assert!(html.contains("<tr><td>total</td><td>1</td><td>2</td><td></td></tr>"));
    }
}
