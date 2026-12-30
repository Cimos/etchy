//! From the board to the screen and back, and the two split views.

use super::*;

/// Which viewport a cached item draws into (G4 split). Full = the whole canvas
/// (every non-split mode); Left/Right = the old/new halves of the split view.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Side {
    Full,
    Left,
    Right,
}

/// Keep the split fraction within [0.1, 0.9] so neither half ever vanishes.
pub(crate) fn clamp_split_frac(frac: f32) -> f32 {
    frac.clamp(0.1, 0.9)
}

/// Partition `rect` into left/right sub-rects about a divider at `frac` (clamped),
/// separated by `gutter` px; returns `(left, right, divider_x)` (G4).
pub(crate) fn split_rects(rect: Rect, frac: f32, gutter: f32) -> (Rect, Rect, f32) {
    let div = rect.left() + rect.width() * clamp_split_frac(frac);
    let left = Rect::from_min_max(rect.min, Pos2::new(div - gutter * 0.5, rect.max.y));
    let right = Rect::from_min_max(Pos2::new(div + gutter * 0.5, rect.min.y), rect.max);
    (left, right, div)
}

/// Keep the swipe divider within the canvas. The divider travels the FULL width
/// (#14) — right to either edge so you can wipe all the way across; only genuinely
/// out-of-range values are clamped back to an edge.
pub(crate) fn clamp_swipe_frac(frac: f32) -> f32 {
    frac.clamp(0.0, 1.0)
}

/// Partition `rect` into left/right clip-rects meeting at a single draggable
/// divider at `frac` (clamped); returns `(left, right, divider_x)` (#61). Unlike
/// [`split_rects`] there is no gutter — the sides touch so the wipe is seamless.
pub(crate) fn swipe_rects(rect: Rect, frac: f32) -> (Rect, Rect, f32) {
    let div = rect.left() + rect.width() * clamp_swipe_frac(frac);
    let left = Rect::from_min_max(rect.min, Pos2::new(div, rect.max.y));
    let right = Rect::from_min_max(Pos2::new(div, rect.min.y), rect.max);
    (left, right, div)
}

/// The sub-rect that pointer input (measure clicks, crosshair, coordinate readout,
/// wheel-zoom anchor) must project through for a pointer at screen-x `px`. In Split
/// each half renders a full board/page into its OWN sub-rect, so input has to use the
/// SAME sub-rect the geometry under the cursor was drawn through — otherwise clicks
/// and measurements land offset from the geometry, and a cross-divider measurement
/// reads a wrong distance (#242). Every other mode (Overlay/Old/New and the Swipe
/// curtain) projects through the full canvas rect, returned unchanged. Kept in step
/// with the split constants the renderer uses (`split_rects(rect, 0.5, 6.0)`).
pub(crate) fn input_rect(mode: Mode, full: Rect, px: f32) -> Rect {
    if mode == Mode::Split {
        let (lr, rr, div_x) = split_rects(full, 0.5, 6.0);
        if px < div_x {
            lr
        } else {
            rr
        }
    } else {
        full
    }
}

/// The PDF page view kept across a DPI re-render (#223).
pub(crate) struct PdfViewState {
    /// The selected row's (old page, new page), 1-based.
    pub(crate) pages: (Option<usize>, Option<usize>),
    pub(crate) cam: Camera,
    pub(crate) measurements: Vec<Measurement>,
    pub(crate) measure_pts: Vec<[f64; 2]>,
}

/// Pan/zoom camera in world (nm) space.
#[derive(Clone)]
pub(crate) struct Camera {
    pub(crate) center: [f64; 2], // world nm
    pub(crate) scale: f64,       // pixels per nm
    pub(crate) fit_scale: f64,   // scale at last fit — the "100%" reference for zoom %
    pub(crate) fitted: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            scale: 1.0,
            fit_scale: 1.0,
            fitted: false,
        }
    }
}

/// Bounds for the camera scale (pixels per nm). The wheel zoom multiplies
/// `cam.scale` by a factor per event; unclamped, a sustained zoom-out drives it to
/// ~0 (the next `screen_to_world` then divides by ~0, and the inf/NaN corrupts
/// `cam.center` until Fit), and zoom-in runs toward infinity (#248). These floor it
/// well above 0 and cap it well below overflow, without interfering with any real
/// board zoom (a typical Fit scale is ~1e-5..1e-6).
pub(crate) const SCALE_MIN: f64 = 1e-9;

pub(crate) const SCALE_MAX: f64 = 1e3;

/// Clamp a camera scale into `[SCALE_MIN, SCALE_MAX]`. Positive infinity is a
/// zoom-in overflow and therefore maps to the ceiling; NaN, negative infinity,
/// and non-positive values map to the floor (#248/#290).
pub(crate) fn clamp_scale(scale: f64) -> f64 {
    if scale == f64::INFINITY {
        return SCALE_MAX;
    }
    if !scale.is_finite() || scale <= 0.0 {
        return SCALE_MIN;
    }
    scale.clamp(SCALE_MIN, SCALE_MAX)
}

// ---- coordinate transforms (world nm <-> screen px) ----

pub(crate) fn world_to_screen(cam: &Camera, p: Pt, rect: Rect) -> Pos2 {
    let x = rect.center().x as f64 + (p.x as f64 - cam.center[0]) * cam.scale;
    let y = rect.center().y as f64 - (p.y as f64 - cam.center[1]) * cam.scale; // flip y
    Pos2::new(x as f32, y as f32)
}

pub(crate) fn screen_to_world(cam: &Camera, s: Pos2, rect: Rect) -> [f64; 2] {
    let wx = cam.center[0] + (s.x - rect.center().x) as f64 / cam.scale;
    let wy = cam.center[1] - (s.y - rect.center().y) as f64 / cam.scale;
    [wx, wy]
}

/// Zoom so that the point of the board under `at` stays there.
pub(crate) fn zoom_at(cam: &mut Camera, at: Pos2, by: f64, rect: Rect) {
    let before = screen_to_world(cam, at, rect);
    // Clamp so a runaway zoom can't drive scale to 0/inf and NaN the
    // camera on the next screen↔world round-trip (#248).
    cam.scale = clamp_scale(cam.scale * by);
    let after = screen_to_world(cam, at, rect);
    cam.center[0] += before[0] - after[0];
    cam.center[1] += before[1] - after[1];
}

pub(crate) fn fit(cam: &mut Camera, bb: [i64; 4], rect: Rect) {
    let (w, h) = ((bb[2] - bb[0]) as f64, (bb[3] - bb[1]) as f64);
    cam.center = [
        (bb[0] as f64 + bb[2] as f64) / 2.0,
        (bb[1] as f64 + bb[3] as f64) / 2.0,
    ];
    let sx = if w > 0.0 {
        rect.width() as f64 / w
    } else {
        1.0
    };
    let sy = if h > 0.0 {
        rect.height() as f64 / h
    } else {
        1.0
    };
    cam.scale = 0.9 * sx.min(sy);
    if !cam.scale.is_finite() || cam.scale <= 0.0 {
        cam.scale = 1e-6;
    }
    cam.fit_scale = cam.scale; // "100%" reference for the zoom readout
}

pub(crate) fn step_change_cursor(
    cursor: usize,
    count: usize,
    delta: i32,
    active: bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if !active {
        return Some(if delta < 0 { count - 1 } else { 0 });
    }
    Some((cursor as i64 + delta as i64).rem_euclid(count as i64) as usize)
}

pub(crate) fn frame_change(cam: &mut Camera, bb: [i64; 4], rect: Rect) {
    let w = (bb[2] as f64 - bb[0] as f64).max(1.0);
    let h = (bb[3] as f64 - bb[1] as f64).max(1.0);
    cam.center = [
        (bb[0] as f64 + bb[2] as f64) / 2.0,
        (bb[1] as f64 + bb[3] as f64) / 2.0,
    ];
    cam.scale = clamp_scale(0.7 * (rect.width() as f64 / w).min(rect.height() as f64 / h));
    cam.fitted = true;
}

pub(crate) fn draw_change_outline(painter: &egui::Painter, cam: &Camera, rect: Rect, bb: [i64; 4]) {
    let a = world_to_screen(cam, Pt { x: bb[0], y: bb[3] }, rect);
    let b = world_to_screen(cam, Pt { x: bb[2], y: bb[1] }, rect);
    let box_rect = Rect::from_two_pos(a, b).expand(3.0);
    painter.rect_stroke(
        box_rect,
        2.0,
        Stroke::new(2.0_f32, C_COPPER),
        StrokeKind::Outside,
    );
}

/// Union two optional bboxes `[minx, miny, maxx, maxy]`; `None` is the identity.
pub(crate) fn union_bbox(a: Option<[i64; 4]>, b: Option<[i64; 4]>) -> Option<[i64; 4]> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Union bbox of a layer's old+new geometry.
pub(crate) fn layer_bbox(layer: &LayerView) -> Option<[i64; 4]> {
    union_bbox(layer.old.bbox_nm(), layer.new.bbox_nm())
}

/// Union bbox of every layer — the WHOLE board's extent, so Fit and the initial
/// view frame the entire board rather than one layer's geometry (#8).
pub(crate) fn board_bbox(layers: &[LayerView]) -> Option<[i64; 4]> {
    layers.iter().map(layer_bbox).fold(None, union_bbox)
}
