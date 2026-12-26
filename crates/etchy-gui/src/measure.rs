//! The ruler, the grid and how lengths are written.

use super::*;

/// Euclidean distance between two world-space points (nm), returned in mm — the
/// pure kernel behind the measure tool (#22). World coords are nm, so the raw
/// distance is nm; divide by `NM_PER_MM` for the mm the label shows.
pub(crate) fn distance_mm(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    (dx * dx + dy * dy).sqrt() / etchy_core::NM_PER_MM as f64
}

/// ΔX / ΔY components (mm) and angle (degrees) of a measurement a→b (#208) — the
/// pure kernel behind the per-measurement detail line. World coords are nm with
/// y up (board coordinates), so the components convert straight to mm. The angle
/// is measured from the +X axis, counter-clockwise positive, in SIGNED degrees in
/// (-180, 180] — atan2's native range — so "up" is 90, "down" is -90 and "left"
/// is 180. Signed beats 0..180 here because it keeps the measurement's direction
/// (a→b), not just its slope.
pub(crate) fn measure_components(a: [f64; 2], b: [f64; 2]) -> (f64, f64, f64) {
    let mm = etchy_core::NM_PER_MM as f64;
    let dx = (b[0] - a[0]) / mm;
    let dy = (b[1] - a[1]) / mm;
    let angle_deg = dy.atan2(dx).to_degrees();
    (dx, dy, angle_deg)
}

/// The compact "dX · dY · angle" detail line shown under a measurement's distance
/// (#208) on the canvas ruler label. Reuses
/// [`format_distance`] so dX/dY carry the exact same unit formatting as the
/// primary distance.
pub(crate) fn format_components(dx_mm: f64, dy_mm: f64, angle_deg: f64, unit: Unit) -> String {
    format!(
        "dX {} · dY {} · {angle_deg:.1}°",
        format_distance(dx_mm, unit),
        format_distance(dy_mm, unit),
    )
}

/// A completed measurement: the two world-space endpoints of a ruler (#50). The
/// canvas draws the running list of these as persistent rulers (#211);
/// `distance_mm(a, b)` gives the length in the chosen unit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Measurement {
    pub(crate) a: [f64; 2],
    pub(crate) b: [f64; 2],
}

/// Build a completed `Measurement` from two world points (#50) — the pure kernel
/// behind finishing a ruler.
pub(crate) fn finish_measurement(a: [f64; 2], b: [f64; 2]) -> Measurement {
    Measurement { a, b }
}

/// Apply a measure click at world point `p` to the in-progress buffer `pts` (#50).
/// The buffer holds 0 or 1 points: a click on an empty buffer stores the first
/// point and returns `None`; a click when a point is already placed completes the
/// pair — it empties the buffer and returns the finished `Measurement` (the caller
/// pushes it onto the running list). The next click then starts a fresh pair. Pure
/// so the click→state transition is unit-testable off-screen.
pub(crate) fn measure_click(pts: &mut Vec<[f64; 2]>, p: [f64; 2]) -> Option<Measurement> {
    match pts.first().copied() {
        Some(a) => {
            pts.clear();
            Some(finish_measurement(a, p))
        }
        None => {
            pts.push(p);
            None
        }
    }
}

/// Unit the measure tool reports distances in (#50). Cycles mm → inch → mil.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Mm,
    Inch,
    Mil,
}

impl Unit {
    /// Next unit in the cycle (mm → inch → mil → mm), for the hotkey/toggle.
    pub(crate) fn next(self) -> Unit {
        match self {
            Unit::Mm => Unit::Inch,
            Unit::Inch => Unit::Mil,
            Unit::Mil => Unit::Mm,
        }
    }
}

/// Format a millimetre distance for display in the chosen unit (#50) — the pure
/// kernel behind the measure label. 25.4 mm == 1 in == 1000 mil. Decimals are
/// tuned per unit so the precision is sensible at each scale.
pub(crate) fn format_distance(mm: f64, unit: Unit) -> String {
    match unit {
        Unit::Mm => format!("{mm:.3} mm"),
        Unit::Inch => format!("{:.4} in", mm / 25.4),
        Unit::Mil => format!("{:.1} mil", mm / 25.4 * 1000.0),
    }
}

/// Format the live cursor coordinate readout (#179), in millimetres. When the
/// value is grid-snapped (#178 fix) it carries a "· grid" suffix so the three
/// decimals on a quantised value don't read as false precision — the readout is
/// honest about being on the grid.
pub(crate) fn format_coord_mm(x_mm: f64, y_mm: f64, snapped: bool) -> String {
    let base = format!("{x_mm:.3}, {y_mm:.3} mm");
    if snapped {
        format!("{base} · grid")
    } else {
        base
    }
}

/// Snap a millimetre coordinate to the nearest grid multiple (#51) — the pure
/// kernel behind snap-to-grid. `grid_mm <= 0` (or non-finite) leaves it unchanged.
/// Rounds half away from zero so the behaviour is symmetric across the origin.
pub(crate) fn snap_to_grid_mm(coord_mm: f64, grid_mm: f64) -> f64 {
    if !grid_mm.is_finite() || grid_mm <= 0.0 {
        return coord_mm;
    }
    (coord_mm / grid_mm).round() * grid_mm
}

/// Snap a world point (nm) to the nearest grid intersection (#51/#52). World
/// coords are nm; snap in mm then convert back. `grid_mm <= 0` leaves it as-is.
pub(crate) fn snap_world_to_grid(w: [f64; 2], grid_mm: f64) -> [f64; 2] {
    let mm = etchy_core::NM_PER_MM as f64;
    [
        snap_to_grid_mm(w[0] / mm, grid_mm) * mm,
        snap_to_grid_mm(w[1] / mm, grid_mm) * mm,
    ]
}

/// Minimum on-screen spacing (px) between drawn grid lines (#195). Below this
/// the drawn pitch steps up the 1-2-5 sequence so the grid stays readable
/// instead of vanishing or fusing into a solid fill.
pub(crate) const MIN_GRID_PX: f64 = 24.0;

/// Pick the drawn grid pitch for the current zoom (#195), Altium/KiCad style.
/// Starting from the snap pitch `grid_mm`, walk up a 1-2-5 (x10) sequence until
/// adjacent lines land at least `MIN_GRID_PX` apart on screen. Zoomed in the
/// base pitch already clears the bar and draws unchanged; snapping always stays
/// at `grid_mm` — only the DRAWN grid adapts. Returns `(major, minor)`: the
/// pitch to draw plus the previous 1-2-5 step as the fainter minor grid —
/// `None` when the major IS the base pitch (nothing below the snap grid is
/// honest to draw). Degenerate inputs return `(grid_mm, None)` (the caller
/// guards those).
pub(crate) fn display_grid_pitch(grid_mm: f64, px_per_mm: f64) -> (f64, Option<f64>) {
    if !grid_mm.is_finite() || grid_mm <= 0.0 || !px_per_mm.is_finite() || px_per_mm <= 0.0 {
        return (grid_mm, None);
    }
    let mut prev = None;
    let mut pow10 = 1.0f64;
    loop {
        for mult in [1.0, 2.0, 5.0] {
            let pitch = grid_mm * mult * pow10;
            if !pitch.is_finite() {
                // Overflow guard: never spin forever on absurd zoom — settle for
                // the last finite candidate.
                return (grid_mm * pow10, prev);
            }
            if pitch * px_per_mm >= MIN_GRID_PX {
                return (pitch, prev);
            }
            prev = Some(pitch);
        }
        pow10 *= 10.0;
    }
}

/// Draw the reference grid (#51) across the canvas. The drawn pitch adapts to
/// zoom (#195): zoomed in it is the snap grid `grid_mm` itself; zoomed out it
/// steps up a 1-2-5 sequence (see `display_grid_pitch`) so the grid never
/// vanishes, with the previous step as a fainter minor grid. Snapping is
/// untouched — it stays on `grid_mm`.
pub(crate) fn draw_grid(
    painter: &egui::Painter,
    cam: &Camera,
    rect: Rect,
    grid_mm: f64,
    grid_color: Color32,
) {
    if !grid_mm.is_finite() || grid_mm <= 0.0 || !cam.scale.is_finite() || cam.scale <= 0.0 {
        return;
    }
    let px_per_mm = etchy_core::NM_PER_MM as f64 * cam.scale;
    let (major_mm, minor_mm) = display_grid_pitch(grid_mm, px_per_mm);
    if let Some(minor) = minor_mm {
        // The minor sits one 1-2-5 step below the major (>= MIN_GRID_PX / 2.5 px
        // apart, so it always fits) — fainter, painted first so majors read on top.
        draw_grid_lines(painter, cam, rect, minor, grid_color.gamma_multiply(0.4));
    }
    draw_grid_lines(painter, cam, rect, major_mm, grid_color);
}

/// Paint one family of grid lines at `pitch_mm` world spacing across the canvas.
pub(crate) fn draw_grid_lines(
    painter: &egui::Painter,
    cam: &Camera,
    rect: Rect,
    pitch_mm: f64,
    color: Color32,
) {
    let step_nm = pitch_mm * etchy_core::NM_PER_MM as f64;
    let px_per_line = step_nm * cam.scale; // screen px between adjacent grid lines
    if !px_per_line.is_finite() || px_per_line < 6.0 {
        return; // safety net only — the adaptive pitch already cleared MIN_GRID_PX
    }
    let stroke = Stroke::new(1.0_f32, color);
    // World coords visible at the rect edges (y is flipped on screen).
    let left = screen_to_world(cam, Pos2::new(rect.left(), rect.center().y), rect)[0];
    let right = screen_to_world(cam, Pos2::new(rect.right(), rect.center().y), rect)[0];
    let bottom = screen_to_world(cam, Pos2::new(rect.center().x, rect.bottom()), rect)[1];
    let top = screen_to_world(cam, Pos2::new(rect.center().x, rect.top()), rect)[1];
    // Vertical lines at each grid X within view.
    let mut i = (left / step_nm).ceil() as i64;
    while (i as f64 * step_nm) <= right {
        let sx = rect.center().x + ((i as f64 * step_nm - cam.center[0]) * cam.scale) as f32;
        painter.line_segment(
            [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
            stroke,
        );
        i += 1;
    }
    // Horizontal lines at each grid Y within view.
    let mut j = (bottom / step_nm).ceil() as i64;
    while (j as f64 * step_nm) <= top {
        let sy = rect.center().y - ((j as f64 * step_nm - cam.center[1]) * cam.scale) as f32;
        painter.line_segment(
            [Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)],
            stroke,
        );
        j += 1;
    }
}

/// Draw the measure label as text on a filled copper chip with dark text (#50),
/// centred at `at` — legible instead of bare text over the copper line. The
/// distance is the primary line; the dX/dY/angle `detail` renders beneath it in a
/// smaller size (#208), both centred within one chip.
pub(crate) fn measure_label(painter: &egui::Painter, at: Pos2, text: &str, detail: &str) {
    let main = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(13.0), C_CANVAS);
    let sub = painter.layout_no_wrap(
        detail.to_owned(),
        egui::FontId::proportional(10.0),
        C_CANVAS,
    );
    let (main_size, sub_size) = (main.size(), sub.size());
    let gap = 1.0;
    let inner = egui::vec2(main_size.x.max(sub_size.x), main_size.y + gap + sub_size.y);
    let pad = egui::vec2(5.0, 3.0);
    let rect = Rect::from_center_size(at, inner + pad * 2.0);
    painter.rect_filled(rect, 3.0, C_COPPER);
    let top = rect.min.y + pad.y;
    painter.galley(
        Pos2::new(rect.center().x - main_size.x / 2.0, top),
        main,
        C_CANVAS,
    );
    painter.galley(
        Pos2::new(rect.center().x - sub_size.x / 2.0, top + main_size.y + gap),
        sub,
        C_CANVAS,
    );
}

/// Draw one complete measure ruler in screen space (#50): both endpoints, the
/// segment, and the distance `label` (+ its component `detail` line, #208) offset
/// perpendicular to the line so it never sits on top of it. Shared by the
/// completed-measurement loop so every ruler looks identical.
pub(crate) fn draw_ruler(painter: &egui::Painter, a: Pos2, b: Pos2, label: &str, detail: &str) {
    painter.circle_filled(a, 3.0, C_COPPER);
    painter.circle_filled(b, 3.0, C_COPPER);
    painter.line_segment([a, b], Stroke::new(1.5_f32, C_COPPER));
    let mid = Pos2::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    // The two-line chip is taller than the old single-line one — push it a
    // little further off the segment so the line stays clear.
    let off = egui::vec2(-dy / len, dx / len) * 18.0;
    measure_label(painter, mid + off, label, detail);
}
