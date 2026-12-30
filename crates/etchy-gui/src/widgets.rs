//! Buttons, icons, legends and chips.

use super::*;

/// The shared segmented-group chrome (#57/#200): the outlined rounded frame with
/// zero gap between the widgets inside, and the widgets restyled flat — no
/// per-button fill or stroke at rest, the usual soft fill on hover, and copper
/// with board-dark text while a menu inside is open (matching the selected
/// segment). Both the mode picker and the top-bar action cluster build on this,
/// so they read as one visual family.
pub(crate) fn segmented_frame<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::default()
        .stroke(Stroke::new(1.0_f32, ui.visuals().widgets.inactive.bg_fill))
        .corner_radius(8.0)
        .inner_margin(2.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let v = ui.visuals_mut();
                // Buttons in the group draw like unselected segments at rest
                // (selectable_label-flat), not like framed stand-alone buttons.
                v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                v.widgets.inactive.bg_stroke = Stroke::NONE;
                v.widgets.hovered.bg_stroke = Stroke::NONE;
                v.widgets.active.bg_stroke = Stroke::NONE;
                v.widgets.open.bg_stroke = Stroke::NONE;
                // An open menu button reads like the selected segment.
                v.widgets.open.weak_bg_fill = C_COPPER;
                v.widgets.open.fg_stroke = Stroke::new(1.0_f32, C_CANVAS);
                // Selected segment (the mode picker's) reads brand copper.
                v.selection.bg_fill = C_COPPER;
                v.selection.stroke = Stroke::NONE;
                add(ui)
            })
            .inner
        })
        .inner
}

/// A rounded **segmented control** (#57): a pill-group of options, zero gap
/// between them, the selected one filled copper with board-dark text. Used for the
/// top-bar mode and base pickers. egui 0.34 has no built-in segmented widget.
pub(crate) fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
) {
    segmented_frame(ui, |ui| {
        for (opt, label) in options {
            let on = *value == *opt;
            let text = if on {
                egui::RichText::new(*label).color(C_CANVAS).strong()
            } else {
                egui::RichText::new(*label)
            };
            if ui.selectable_label(on, text).clicked() {
                *value = *opt;
            }
        }
    });
}

// Width tiers in egui POINTS (screen_rect width; ~half the CSS px at ppp 2). With
// the reduced Open/Fit/Help cluster (#57) the inline bar needs ~660 pt (down from
// ~900 when Measure/Export/Settings still lived here), so below that the actions
// fold into "More" and Open/Fit/Help never clip.
/// Below this window width (pt) the right action cluster collapses into "More".
pub(crate) const TIER_MORE_PX: f32 = 660.0;
/// Below this width the window is that of a phone, and shows less in the top bar.
pub(crate) const NARROW_PX: f32 = 520.0;
/// The room that "10/13 layers changed" needs there.
pub(crate) const NARROW_TOTALS_PX: f32 = 165.0;

/// Hover text for the single-set chip that stands in for the mode picker (#466).
pub(crate) const SINGLE_SET_MODE_TIP: &str =
    "One Gerber set on its own, not a diff. Overlay, Old, \
     Split and Swipe need two revisions: open or drop an old revision to compare.";

/// Hover text on diff-only controls disabled in the single-set view (#466).
pub(crate) const SINGLE_SET_DIFF_ONLY_TIP: &str =
    "Needs two revisions. Open or drop an old revision to compare.";

/// Running under WSL? WSL sets `WSL_DISTRO_NAME`, and the kernel release contains
/// "microsoft". On real Windows/macOS/Linux this is always false (the /proc read
/// just fails), so it only affects the WSL dev path.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.to_ascii_lowercase().contains("microsoft"))
            .unwrap_or(false)
}

/// Open a URL in the user's browser (#159). On WSL the Linux browser handlers
/// don't reach the Windows browser, so route through `explorer.exe`; everywhere
/// else use egui's normal handler (Win32 ShellExecute / macOS `open` / a Linux
/// desktop's opener).
pub(crate) fn open_url(ctx: &egui::Context, url: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_wsl() {
        let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
        return;
    }
    ctx.open_url(egui::OpenUrl::new_tab(url));
}

/// The Help menu's links + version — shared by the top bar's Help button and the
/// narrow "More" menu (#57). Uses [`open_url`] so the links work on WSL too (#159).
pub(crate) fn help_links(ui: &mut egui::Ui) {
    for (label, url) in [
        ("etchy on GitHub", URL_REPO),
        ("Website", URL_SITE),
        ("Report an issue", URL_ISSUES),
    ] {
        if ui.link(label).clicked() {
            open_url(ui.ctx(), url);
        }
    }
    ui.separator();
    if ui.link("Sponsor / fund etchy").clicked() {
        open_url(ui.ctx(), URL_SPONSOR);
    }
    ui.separator();
    ui.label(format!("etchy v{}", env!("CARGO_PKG_VERSION")))
        .on_hover_text("The engine version.");
    // The build stamp (#213): a weak one-liner so a user can prove which build
    // is running — e.g. a browser tab still serving stale wasm.
    ui.label(
        egui::RichText::new(format!("build {BUILD_SHA}"))
            .weak()
            .small(),
    )
    .on_hover_text("The git commit this build was made from.");
}

/// An Altium-style eye toggle for layer visibility (#4): an open eye when shown, a
/// dimmed eye with a slash when hidden. Painted (egui's default font has no eye
/// glyph — same reason the layer swatch is a painted rect, #16). Returns the click
/// response so the caller flips visibility. Replaces the old per-row checkbox.
pub(crate) fn eye_toggle(ui: &mut egui::Ui, visible: bool) -> egui::Response {
    let size = egui::vec2(18.0, 16.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = resp.hovered();
    let c = rect.center();
    // The wireframe's toggle (#231): a copper ring with a copper dot in the
    // middle while the layer is ON; the dot disappears when it's off (the ring
    // stays, dimmed, so the click target is always visible).
    let ring = if visible {
        C_COPPER
    } else if hovered {
        C_COPPER.gamma_multiply(0.65)
    } else {
        C_COPPER.gamma_multiply(0.35)
    };
    let p = ui.painter();
    // V1 (owner pick 2026-07-12): a THIN ring with a BIG dot — the original
    // wireframe glyph. The dot fills most of the ring when on, and vanishes
    // when off (the thin ring stays, dimmed, as the click target).
    p.circle_stroke(c, 6.0, Stroke::new(1.1_f32, ring));
    if visible {
        p.circle_filled(c, 3.6, C_COPPER);
    }
    resp
}

/// A small SQUARE colour swatch (Feature 7) that opens egui's colour picker on
/// click. `color_edit_button_srgba` is normally a rounded, interact-sized button;
/// scoping the interact size down and zeroing the widget corner radius makes it a
/// compact square while keeping the picker popup intact.
pub(crate) fn square_color_swatch(ui: &mut egui::Ui, color: &mut Color32) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = egui::vec2(14.0, 14.0);
        let v = ui.visuals_mut();
        v.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
        v.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
        v.widgets.active.corner_radius = egui::CornerRadius::ZERO;
        v.widgets.open.corner_radius = egui::CornerRadius::ZERO;
        ui.color_edit_button_srgba(color)
    })
    .inner
}

/// Points tracing a rounded rectangle with `seg` segments per corner, clockwise
/// in screen space (y-down). egui's own rounded-rect tessellation is too coarse
/// at small sizes (the jagged rail-highlight corners, #230); feeding these to a
/// `convex_polygon` gives smooth corners at any size. `r` is clamped to half the
/// shorter side. Pure → unit-testable.
pub(crate) fn smooth_rounded_rect(rect: Rect, r: f32, seg: usize) -> Vec<Pos2> {
    let r = r.min(rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
    let seg = seg.max(1);
    // (corner-arc centre, start angle, end angle) clockwise from the top-right.
    let q = std::f32::consts::FRAC_PI_2;
    let corners = [
        (egui::pos2(rect.max.x - r, rect.min.y + r), -q, 0.0),
        (egui::pos2(rect.max.x - r, rect.max.y - r), 0.0, q),
        (
            egui::pos2(rect.min.x + r, rect.max.y - r),
            q,
            std::f32::consts::PI,
        ),
        (
            egui::pos2(rect.min.x + r, rect.min.y + r),
            std::f32::consts::PI,
            3.0 * q,
        ),
    ];
    let mut pts = Vec::with_capacity(4 * (seg + 1));
    for (centre, a0, a1) in corners {
        for i in 0..=seg {
            let t = a0 + (a1 - a0) * (i as f32 / seg as f32);
            pts.push(egui::pos2(centre.x + r * t.cos(), centre.y + r * t.sin()));
        }
    }
    pts
}

/// One activity-rail cell (Feature 1): a fixed-size button that paints a
/// hover/active background (copper accent when active, matching the app's selection
/// accent) then draws its glyph via the painter — never a font symbol (the bundled
/// font renders many symbols as tofu, #16/#30). Returns the click response.
pub(crate) fn rail_button(
    ui: &mut egui::Ui,
    active: bool,
    draw: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(40.0, 34.0), Sense::click());
    let hovered = resp.hovered();
    // Rounded-rect highlight (#230, owner pick H1): the shape is right, but
    // egui tessellates rounded-rect corners with too few segments at rail size
    // and they read jagged. Draw it as our own many-point polygon so the
    // corners are smooth regardless of the tessellator.
    let rounding = rect.height() * 0.32;
    let fill = if active {
        Some(C_COPPER.gamma_multiply(0.30))
    } else if hovered {
        Some(C_COPPER.gamma_multiply(0.12))
    } else {
        None
    };
    if let Some(col) = fill {
        ui.painter().add(Shape::convex_polygon(
            smooth_rounded_rect(rect, rounding, 8),
            col,
            Stroke::NONE,
        ));
    }
    let col = if active {
        C_COPPER
    } else if hovered {
        C_CREAM
    } else {
        Color32::from_rgb(0xcd, 0xd6, 0xe4)
    };
    let icon = Rect::from_center_size(rect.center(), egui::vec2(18.0, 18.0));
    draw(ui.painter(), icon, col);
    resp
}

/// Draw the glyph for a panel tab's rail icon (painter marks, glyph-free). The
/// measure ruler is not a tab (#211) — the rail draws `draw_measure_icon`
/// directly for its tool toggle.
pub(crate) fn draw_panel_icon(tab: PanelTab, p: &egui::Painter, r: Rect, col: Color32) {
    match tab {
        PanelTab::Layers => draw_layers_icon(p, r, col),
        PanelTab::Objects => draw_objects_icon(p, r, col),
        PanelTab::Export => draw_export_icon(p, r, col),
        PanelTab::Settings => draw_cog_icon(p, r, col),
    }
}

/// Layers icon: three stacked bars reading as a layer list.
pub(crate) fn draw_layers_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let bar_h = (r.height() * 0.16).max(2.0);
    for i in 0..3 {
        let y = r.min.y + r.height() * (0.10 + i as f32 * 0.33);
        let bar = Rect::from_min_size(egui::pos2(r.min.x, y), egui::vec2(r.width(), bar_h));
        p.rect_filled(bar, 1.0, col);
    }
}

/// Measure icon: a ruler — an outlined bar with tick marks along its top edge.
pub(crate) fn draw_measure_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let bar = Rect::from_min_max(
        egui::pos2(r.min.x, r.center().y - r.height() * 0.20),
        egui::pos2(r.max.x, r.center().y + r.height() * 0.20),
    );
    p.rect_stroke(bar, 1.0, Stroke::new(1.4_f32, col), StrokeKind::Inside);
    for i in 1..4 {
        let x = r.min.x + r.width() * (i as f32 / 4.0);
        p.line_segment(
            [
                egui::pos2(x, bar.min.y),
                egui::pos2(x, bar.min.y + r.height() * 0.16),
            ],
            Stroke::new(1.2_f32, col),
        );
    }
}

/// Objects icon: a part with two pads on each side.
pub(crate) fn draw_objects_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let body = Rect::from_center_size(r.center(), r.size() * egui::vec2(0.5, 0.8));
    p.rect_stroke(body, 1.0, Stroke::new(1.6_f32, col), StrokeKind::Inside);
    let size = egui::vec2(r.width() * 0.2, r.height() * 0.14);
    for x in [r.min.x + size.x / 2.0, r.max.x - size.x / 2.0] {
        for y in [-0.2, 0.2] {
            let middle = egui::pos2(x, r.center().y + r.height() * y);
            p.rect_filled(Rect::from_center_size(middle, size), 0.0, col);
        }
    }
}

/// Export icon: a down arrow above a tray line ("write to disk").
pub(crate) fn draw_export_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let cx = r.center().x;
    let tip_y = r.center().y + r.height() * 0.10;
    p.line_segment(
        [egui::pos2(cx, r.min.y), egui::pos2(cx, tip_y)],
        Stroke::new(1.6_f32, col),
    );
    let aw = r.width() * 0.20;
    let ah = r.height() * 0.16;
    p.line_segment(
        [egui::pos2(cx - aw, tip_y - ah), egui::pos2(cx, tip_y)],
        Stroke::new(1.6_f32, col),
    );
    p.line_segment(
        [egui::pos2(cx + aw, tip_y - ah), egui::pos2(cx, tip_y)],
        Stroke::new(1.6_f32, col),
    );
    p.line_segment(
        [egui::pos2(r.min.x, r.max.y), egui::pos2(r.max.x, r.max.y)],
        Stroke::new(1.6_f32, col),
    );
}

/// The four corners of one rectangular gear tooth (#192): a radial quad spanning
/// radius `r0`..`r1` with half-width `half_w`, rotated to `angle` around `c`.
/// Pure geometry so it's unit-testable; `draw_cog_icon` maps it to screen points.
/// Settings gear icon (#192/#228): eight CHUNKY ROUNDED teeth — circles rooted
/// on the body rim so only their rounded outer caps stand proud (the owner's
/// reference silhouette) — over a thick annulus with an open hub. Painter-drawn
/// like every rail icon (font symbol glyphs are tofu, #16/#30). The rail passes
/// copper unconditionally — the cog is always the distinct etchy copper (#228).
pub(crate) fn draw_cog_icon(p: &egui::Painter, r: Rect, col: Color32) {
    let c = r.center();
    let half = r.width().min(r.height()) * 0.5;
    // Rounded teeth: smaller circles pushed further out so the GAPS between
    // teeth stay visible at rail-icon size — without gaps the silhouette reads
    // as a plain ring, not a gear.
    for i in 0..8 {
        let a = i as f32 / 8.0 * std::f32::consts::TAU;
        let (s, cs) = a.sin_cos();
        let centre = egui::pos2(c.x + cs * half * 0.70, c.y + s * half * 0.70);
        p.circle_filled(centre, half * 0.20, col);
    }
    // Body: a thick ring (~0.26..0.62 of the radius) the teeth root into, with
    // the hub hole open inside.
    p.circle_stroke(c, half * 0.44, Stroke::new(half * 0.36, col));
}

/// Draw one PDF page raster (#63): project its world bbox through the camera
/// into `target` (the same centre-based transform as `world_to_screen`) and blit
/// the texture, clipped to `clip`. Split projects each side into its own half;
/// Swipe projects both through the full canvas and differs only in clip.
pub(crate) fn draw_page_image(
    painter: &egui::Painter,
    cam: &Camera,
    clip: Rect,
    target: Rect,
    bb: [i64; 4],
    tex: egui::TextureId,
) {
    let sx = |wx: f64| (target.center().x as f64 + (wx - cam.center[0]) * cam.scale) as f32;
    let sy = |wy: f64| (target.center().y as f64 - (wy - cam.center[1]) * cam.scale) as f32;
    // World y-up: the page's top edge is max-y, so it maps to the smaller screen y.
    let screen = Rect::from_min_max(
        Pos2::new(sx(bb[0] as f64), sy(bb[3] as f64)),
        Pos2::new(sx(bb[2] as f64), sy(bb[1] as f64)),
    );
    painter.with_clip_rect(clip).image(
        tex,
        screen,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// The Overlay legend in PDF mode (#63): the engine bakes the overlay's colours
/// (brand green/red/amber), so the legend names those three — including "changed"
/// (recoloured ink), which the geometry diff doesn't have.
pub(crate) fn pdf_legend(painter: &egui::Painter, rect: Rect) {
    let mut y = rect.right_top() + egui::vec2(-150.0, 8.0);
    let rows = [
        (C_ADDED, "added"),
        (C_REMOVED, "removed"),
        (C_COPPER, "changed"),
    ];
    for (c, txt) in rows {
        painter.rect_filled(Rect::from_min_size(y, egui::vec2(12.0, 12.0)), 2.0, c);
        painter.text(
            y + egui::vec2(18.0, 6.0),
            egui::Align2::LEFT_CENTER,
            txt,
            egui::FontId::proportional(13.0),
            Color32::from_gray(200),
        );
        y.y += 18.0;
    }
}

pub(crate) fn legend(painter: &egui::Painter, rect: Rect, added: Color32, removed: Color32) {
    let mut y = rect.right_top() + egui::vec2(-150.0, 8.0);
    let rows = [(added, "added"), (removed, "removed")];
    for (c, txt) in rows {
        painter.rect_filled(Rect::from_min_size(y, egui::vec2(12.0, 12.0)), 2.0, c);
        painter.text(
            y + egui::vec2(18.0, 6.0),
            egui::Align2::LEFT_CENTER,
            txt,
            egui::FontId::proportional(13.0),
            Color32::from_gray(200),
        );
        y.y += 18.0;
    }
}

/// A small, unobtrusive status chip anchored into a canvas corner — copper text
/// on a translucent dark surface so it stays legible over any board colour while
/// reading as chrome, not diff content. `anchor`/`align` place it against a corner
/// (e.g. `LEFT_TOP` for top-left, `RIGHT_BOTTOM` for bottom-right). Returns the
/// painted rect so callers can stack further chips above it (#194).
pub(crate) fn corner_chip(
    painter: &egui::Painter,
    anchor: Pos2,
    align: egui::Align2,
    text: &str,
) -> Rect {
    let font = egui::FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, C_COPPER);
    let pad = egui::vec2(6.0, 3.0);
    let rect = align.anchor_size(anchor, galley.size() + pad * 2.0);
    painter.rect_filled(rect, 3.0, C_SURFACE.gamma_multiply(0.85));
    painter.galley(rect.min + pad, galley, C_COPPER);
    rect
}
