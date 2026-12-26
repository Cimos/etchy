//! The triangles that are drawn, kept until something they depend on changes.

use super::*;

/// The inputs that change WHICH geometry is triangulated (G6 cache key). Colours,
/// the base alpha, the noise threshold, and the camera are deliberately NOT here —
/// they're applied cheaply at transform time, so they never force a re-triangulation.
/// Adding a new geometry-selecting input? It MUST join this key or the cache goes
/// stale and shows the wrong thing (a silent miss the project forbids).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct GeomKey {
    /// Indices (into `diff.layers`) of every VISIBLE layer (#58/#59). The cache
    /// triangulates each one, so the merged mesh must rebuild whenever this set
    /// changes. Highlight/dim and colours are applied per frame, so they're NOT here.
    pub(crate) visible: Vec<usize>,
    pub(crate) mode: Mode,
    pub(crate) base_on: bool,
    pub(crate) outline_effective: bool,
}

/// Build the cache key from the current view inputs. `visible` is the set of layer
/// indices to draw (one merged mesh over all of them).
pub(crate) fn build_geom_key(
    visible: &[usize],
    mode: Mode,
    base_opacity: f32,
    outline_visible: bool,
    outline: Option<usize>,
) -> GeomKey {
    GeomKey {
        visible: visible.to_vec(),
        mode,
        base_on: effective_base_opacity(mode, base_opacity) > 0.0,
        // The faint outline reference draws whenever the outline layer is visible and
        // exists (#157: its normal `visible_layers` eye now gates it). It's drawn on
        // every layer, so there's no single "selected" layer to suppress it for.
        outline_effective: outline_visible && outline.is_some(),
    }
}

/// Rebuild the tessellation cache when there's none yet or the key changed.
pub(crate) fn geom_cache_dirty(prev: Option<&GeomKey>, now: &GeomKey) -> bool {
    prev != Some(now)
}

/// On-screen px width of a region from its cached world extent (nm) and the scale.
pub(crate) fn region_screen_px(extent_nm: i64, scale: f64) -> f32 {
    (extent_nm as f64 * scale) as f32
}

/// A region's THICKNESS (nm) ≈ area / longest-dimension. Used for the LOD fade so a
/// long-but-sub-pixel-thin diff crescent (large extent, tiny thickness) fades like
/// the thin feature it is, instead of staying opaque and flickering when panned (#46).
pub(crate) fn feature_thickness_nm(area_nm2: f64, extent_nm: i64) -> i64 {
    if extent_nm <= 0 {
        0
    } else {
        (area_nm2 / extent_nm as f64) as i64
    }
}

// Level-of-detail (G9). Diff features are drawn true-to-scale: at/above
// LOD_HI_PX they're fully opaque geometry, at/below LOD_LO_PX they vanish into
// the heatmap, linear between. So tiny changes fade out instead of clamping to a
// fixed dot (the old blob/all-green-when-zoomed-out bug).
pub(crate) const LOD_LO_PX: f32 = 1.5;

pub(crate) const LOD_HI_PX: f32 = 5.0;

/// Side length (screen px) of the fixed marker dot drawn for a real-but-sub-pixel
/// diff region (below `LOD_LO_PX`), so it stays visible at every zoom instead of
/// phantoming (#14). Approximate — needs later visual tuning against real boards.
pub(crate) const MARKER_PX: f32 = 3.0;

/// Render-only contour-simplification tolerance (nm) for the faint base/outline mesh
/// (#94). At ~2µm the fixed 64-gon flashes (pads/vias) collapse to far fewer triangles
/// while large/flat features keep detail; the deviation is invisible at any practical
/// zoom and the diff geometry is never simplified.
pub(crate) const BASE_SIMPLIFY_TOL_NM: f64 = 2000.0;

/// Default min-area threshold (mm²). Diff regions smaller than this are treated
/// as noise (e.g. the sub-µm rims from a units/precision mismatch) and dropped —
/// but the count is always surfaced on the canvas (the bottom-left hidden-count
/// chip, `hidden_note`), never silently.
pub(crate) const MIN_AREA_MM2: f64 = 0.0004;

/// Which cache items the GPU base-transform path uploads (#243). Only the dense
/// BASE geometry goes to the GPU (the HDI/O(1) perf win); the diff (added/removed)
/// and the outline reference stay on the CPU `transform_cache` path so they keep the
/// LOD marker floor + noise cull — a sub-pixel real diff must surface as a marker,
/// never silently vanish on the GPU path (the class of miss #156 closed).
#[cfg(feature = "gpu-transform")]
pub(crate) fn gpu_uploads_role(role: Role) -> bool {
    matches!(role, Role::Base)
}

/// What a cached item is, so the per-frame pass knows how to colour it (G6).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Role {
    Base,
    Outline,
    Added,
    Removed,
}

/// One triangulated draw item, in WORLD space (camera-independent). For diff items
/// `extent_nm`/`area_nm2` drive the per-frame LOD fade + min-area cull without
/// re-triangulating; base/outline leave them 0.
pub(crate) struct CachedItem {
    pub(crate) role: Role,
    pub(crate) side: Side,
    /// Source layer index in `diff.layers` (#59) — drives the highlight/dim: items
    /// from a layer other than the selected one draw at reduced alpha. The outline
    /// reference isn't tied to one layer, so it uses `usize::MAX` (never dimmed).
    pub(crate) layer_index: usize,
    pub(crate) tris: Vec<[Pt; 3]>,
    /// World bbox [minx, miny, maxx, maxy] — for off-screen culling per frame.
    pub(crate) bbox: [i64; 4],
    pub(crate) extent_nm: i64,
    pub(crate) area_nm2: f64,
}

/// Sentinel `layer_index` for items not tied to a single layer (the board outline
/// reference); they're never dimmed by the highlight/dim pass.
pub(crate) const NO_LAYER: usize = usize::MAX;

/// World bbox of a ring as [minx, miny, maxx, maxy].
pub(crate) fn ring_bbox(ring: &[Pt]) -> [i64; 4] {
    let mut bb = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for p in ring {
        bb[0] = bb[0].min(p.x);
        bb[1] = bb[1].min(p.y);
        bb[2] = bb[2].max(p.x);
        bb[3] = bb[3].max(p.y);
    }
    bb
}

/// The tessellation cache: world-space items valid for one [`GeomKey`].
pub(crate) struct TessCache {
    pub(crate) key: GeomKey,
    pub(crate) items: Vec<CachedItem>,
}

pub(crate) fn push_context_items(
    items: &mut Vec<CachedItem>,
    set: &PolygonSet,
    role: Role,
    side: Side,
    layer_index: usize,
) {
    for shape in &set.shapes {
        let Some(outer) = shape.first() else { continue };
        if outer.len() < 3 {
            continue;
        }
        // Thickness data (#9/#10): lets transform_cache LOD-cull sub-pixel base
        // features when zoomed out, so a dense multi-layer view stays fast. Same
        // area/extent the diff path computes — from the EXACT outer, not the simplified
        // mesh, so culling/LOD stay accurate.
        let bb = ring_bbox(outer);
        let extent_nm = (bb[2] - bb[0]).max(bb[3] - bb[1]);
        let area_nm2 = lod::ring_area_nm2(outer);
        // Render-only simplification (#94): coarsen the faint base/outline mesh to
        // ~2µm so the fixed 64-gon flashes (round pads/vias) collapse to far fewer
        // triangles, cutting the per-frame transform on dense boards. The diff geometry
        // is untouched (push_diff_items uses the exact contours).
        let simplified: etchy_core::Shape = shape
            .iter()
            .map(|c| etchy_core::simplify_contour(c, BASE_SIMPLIFY_TOL_NM))
            .collect();
        let tris = etchy_core::triangulate_shape(&simplified);
        if !tris.is_empty() {
            items.push(CachedItem {
                role,
                side,
                layer_index,
                tris,
                bbox: bb,
                extent_nm,
                area_nm2,
            });
        }
    }
}

pub(crate) fn push_diff_items(
    items: &mut Vec<CachedItem>,
    set: &PolygonSet,
    role: Role,
    layer_index: usize,
) {
    for shape in &set.shapes {
        let Some(outer) = shape.first() else { continue };
        if outer.len() < 3 {
            continue;
        }
        let area_nm2 = lod::ring_area_nm2(outer);
        let bb = ring_bbox(outer);
        let extent_nm = (bb[2] - bb[0]).max(bb[3] - bb[1]);
        let tris = etchy_core::triangulate_shape(shape);
        if !tris.is_empty() {
            items.push(CachedItem {
                role,
                side: Side::Full,
                layer_index,
                tris,
                bbox: bb,
                extent_nm,
                area_nm2,
            });
        }
    }
}

/// Triangulate the geometry selected by `key` into world-space items, once.
///
/// Multi-layer (#58/#59): every VISIBLE layer is triangulated and pushed, each item
/// tagged with its source layer so the per-frame pass can highlight the selected
/// layer and dim the rest. Split shows the active (selected) layer only — a
/// stacked old|new of many layers reads as mud — so it never grows past one layer.
///
/// Perf note (#59 MVP): a board with many large visible layers merges into one big
/// mesh. The per-frame off-screen cull keeps draw cheap, but there's no adaptive
/// LOD across the merged set yet — a known follow-up if very dense packs stutter.
pub(crate) fn build_cache(diff: &BoardDiff, key: &GeomKey, outline: Option<usize>) -> TessCache {
    let mut items = Vec::new();
    // Outline first (drawn underneath), in all modes (G10). Not tied to a layer, so
    // it never dims.
    if key.outline_effective {
        if let Some(oi) = outline {
            let lo = &diff.layers[oi];
            let set = if !lo.new.shapes.is_empty() {
                &lo.new
            } else {
                &lo.old
            };
            push_context_items(&mut items, set, Role::Outline, Side::Full, NO_LAYER);
        }
    }
    if key.mode == Mode::Split || key.mode == Mode::Swipe {
        // Split & Swipe: active layer only (the selected layer is the first visible
        // one the shell records; see draw_canvas). Single-layer old|new view; only
        // the on-screen clip boundary differs (fixed vs draggable divider) — #61.
        if let Some(&li) = key.visible.first() {
            let layer = &diff.layers[li];
            if key.base_on {
                push_context_items(&mut items, &layer.old, Role::Base, Side::Left, li);
                push_context_items(&mut items, &layer.new, Role::Base, Side::Right, li);
            }
        }
        return TessCache {
            key: key.clone(),
            items,
        };
    }
    // Overlay / Before / After: stack every visible layer's base first.
    for &li in &key.visible {
        let layer = &diff.layers[li];
        match key.mode {
            Mode::Old => push_context_items(&mut items, &layer.old, Role::Base, Side::Full, li),
            Mode::New => push_context_items(&mut items, &layer.new, Role::Base, Side::Full, li),
            Mode::Overlay => {
                if key.base_on {
                    push_context_items(&mut items, &layer.new, Role::Base, Side::Full, li);
                }
            }
            Mode::Split | Mode::Swipe => unreachable!("split/swipe handled above"),
        }
    }
    // Overlay: the diff of every layer goes on in a SECOND pass, after every base.
    // Interleaving base and diff per layer let a later layer's opaque base (a
    // bottom-copper plane, say) paint over an earlier layer's added/removed regions
    // and hide a real change (#323). Two passes match the GPU-feature path, which
    // draws all base before any diff.
    if key.mode == Mode::Overlay {
        for &li in &key.visible {
            let layer = &diff.layers[li];
            push_diff_items(&mut items, &layer.removed, Role::Removed, li);
            push_diff_items(&mut items, &layer.added, Role::Added, li);
        }
    }
    TessCache {
        key: key.clone(),
        items,
    }
}

/// Per-frame: transform cached world items to screen meshes, applying colour, the
/// Focus dim (#224), the LOD fade (diff only), and the min-area cull (returns the
/// hidden count). No triangulation here — this is the cheap part that runs every
/// frame. `base_of` resolves each layer's base/context colour by its index, so
/// stacked layers read by their own colour.
#[allow(clippy::too_many_arguments)]
pub(crate) fn transform_cache(
    cache: &TessCache,
    cam: &Camera,
    rect: Rect,
    base_opacity: f32,
    selected: usize,
    base_of: impl Fn(usize) -> Color32,
    canvas: Color32,
    col_added: Color32,
    col_removed: Color32,
    min_area_nm2: f64,
    // When true, Role::Base items are skipped here because the GPU path is drawing
    // them this frame (#106). Always false without the `gpu-transform` feature.
    skip_base: bool,
    // The Focus slider (#224): non-selected visible layers render at 1 - focus,
    // base AND diff geometry alike. Replaces the old Highlight dim and the #158
    // diff-only "All view" trick (retired — GPU surfaces carry the cost).
    focus: f32,
) -> (Vec<Shape>, usize) {
    // Merge everything into ONE mesh (per-vertex colour preserves the LOD fade)
    // instead of one Mesh+Shape per region — a real board's top-copper layer was ~5.5k
    // mesh allocations per frame; this makes it one. Off-screen items are culled
    // before their vertices are built (cheaper when zoomed in). Items are pushed
    // outline → every layer's base → every layer's diff (see build_cache), so draw
    // order within the single mesh stays correct: no layer's opaque base lands on
    // top of another layer's added/removed regions (#323).
    let mut mesh = egui::epaint::Mesh::default();
    // Pre-reserve the vertex/index buffers (#80). Without this they double-and-copy
    // as they grow; on a dense board (e.g. an 8-layer pack with all layers on) the
    // per-frame mesh rebuild hits a realloc cliff — a measured 500k-triangle frame
    // dropped from ~27 ms to ~4.6 ms just from reserving. (3 verts + 3 indices/tri.)
    let cap: usize = cache.items.iter().map(|it| it.tris.len() * 3).sum();
    mesh.vertices.reserve(cap);
    mesh.indices.reserve(cap);
    let mut hidden = 0usize;
    for item in &cache.items {
        if !bbox_visible(item.bbox, cam, rect) {
            continue; // off-screen: not a threshold "hidden", just nothing to draw
        }
        // Adaptive LOD for base copper (#9/#10): a base feature thinner than a pixel
        // on screen is invisible, so don't transform it. Large planes/pads (big
        // area/extent) stay; thin sub-pixel traces drop out when zoomed out, which is
        // exactly where dense multi-layer views were slow. The outline reference
        // (Role::Outline) is deliberately never culled, and diff items keep their own
        // marker-dot LOD below.
        if item.role == Role::Base {
            if skip_base {
                continue; // base drawn on the GPU this frame (#106)
            }
            let thickness = feature_thickness_nm(item.area_nm2, item.extent_nm);
            if region_screen_px(thickness, cam.scale) < LOD_LO_PX {
                continue;
            }
        }
        // The Focus dim (#224): the selected layer at full opacity, the other
        // visible layers at 1 - focus; layer-less items (outline) never dim.
        let dim = layer_focus_alpha(item.layer_index, selected, focus);
        if dim == 0.0 {
            // Focus at 100%: non-selected layers are fully invisible — skip
            // them outright instead of drawing alpha-0 vertices, so an
            // all-dimmed canvas honestly reports "no geometry in this view"
            // (n == 0) and no invisible work is transformed (#224 review).
            // User-chosen, like an eye off — NOT counted in `hidden`.
            continue;
        }
        let (mut color, is_diff) = match item.role {
            Role::Base => (
                base_display_color(base_of(item.layer_index), canvas, base_opacity),
                false,
            ),
            Role::Outline => (C_OUTLINE_FAINT, false),
            Role::Added => (col_added, true),
            Role::Removed => (col_removed, true),
        };
        if !is_diff && dim < 1.0 {
            // Dim the base/context layers by scaling their existing alpha.
            color = with_alpha(color, (color.a() as f32 / 255.0) * dim);
        }
        if is_diff {
            // Fade by on-screen THICKNESS, not extent: a long thin crescent has a
            // large extent but is sub-pixel thick — fading by thickness stops it
            // flickering by position when panned (#46).
            let thickness = feature_thickness_nm(item.area_nm2, item.extent_nm);
            let px = region_screen_px(thickness, cam.scale);
            // The kernel keeps the absolute-min cull (genuine noise) separate from
            // the screen-px LOD: a real diff below LOD_LO_PX draws as a fixed marker
            // dot instead of vanishing (the #14 phantom/all-green-when-zoomed-out fix).
            match lod::lod_render(px, LOD_LO_PX, LOD_HI_PX, item.area_nm2 < min_area_nm2) {
                lod::Lod::Cull => {
                    hidden += 1;
                    continue;
                }
                lod::Lod::Marker => {
                    // A fixed-size dot at the region centre so the diff stays visible
                    // at every zoom. Centre comes from the cached world bbox.
                    let cx = (item.bbox[0] + item.bbox[2]) / 2;
                    let cy = (item.bbox[1] + item.bbox[3]) / 2;
                    let at = world_to_screen(cam, Pt::new(cx, cy), rect);
                    push_screen_quad(&mut mesh, at, MARKER_PX, with_alpha(color, dim));
                    continue;
                }
                // Combine the LOD fade with the per-layer dim so a non-selected
                // layer's diffs sit behind the active layer's.
                lod::Lod::Fade(alpha) => color = with_alpha(color, alpha * dim),
            }
        }
        for tri in &item.tris {
            let base = mesh.vertices.len() as u32;
            for &p in tri {
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: world_to_screen(cam, p, rect),
                    uv: egui::epaint::WHITE_UV,
                    color,
                });
            }
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
    }
    let shapes = if mesh.is_empty() {
        Vec::new()
    } else {
        vec![Shape::from(mesh)]
    };
    (shapes, hidden)
}

/// Append a cached item's world triangles to `mesh`, transformed into `target` and
/// tinted `color`. Shared by the split path (which draws into two half-rects).
pub(crate) fn append_tris(
    mesh: &mut egui::epaint::Mesh,
    tris: &[[Pt; 3]],
    cam: &Camera,
    target: Rect,
    color: Color32,
) {
    for tri in tris {
        let b = mesh.vertices.len() as u32;
        for &p in tri {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: world_to_screen(cam, p, target),
                uv: egui::epaint::WHITE_UV,
                color,
            });
        }
        mesh.indices.extend_from_slice(&[b, b + 1, b + 2]);
    }
}

/// Is a world bbox at all on-screen? Transforms its corners and tests the screen
/// AABB against the canvas rect — used to cull fully-off-screen items per frame.
pub(crate) fn bbox_visible(bbox: [i64; 4], cam: &Camera, rect: Rect) -> bool {
    let corners = [
        Pt::new(bbox[0], bbox[1]),
        Pt::new(bbox[2], bbox[1]),
        Pt::new(bbox[0], bbox[3]),
        Pt::new(bbox[2], bbox[3]),
    ];
    let mut lo = Pos2::new(f32::INFINITY, f32::INFINITY);
    let mut hi = Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
    for c in corners {
        let s = world_to_screen(cam, c, rect);
        lo.x = lo.x.min(s.x);
        lo.y = lo.y.min(s.y);
        hi.x = hi.x.max(s.x);
        hi.y = hi.y.max(s.y);
    }
    Rect::from_min_max(lo, hi).intersects(rect)
}

/// Scale a colour's opacity by `a` (clamped to [0,1]).
pub(crate) fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Push a fixed-size, axis-aligned square (two triangles) centred at `at` in screen
/// space into `mesh` — the LOD marker dot for a sub-pixel diff region (#14).
pub(crate) fn push_screen_quad(mesh: &mut egui::epaint::Mesh, at: Pos2, px: f32, color: Color32) {
    let h = px * 0.5;
    let corners = [
        Pos2::new(at.x - h, at.y - h),
        Pos2::new(at.x + h, at.y - h),
        Pos2::new(at.x + h, at.y + h),
        Pos2::new(at.x - h, at.y + h),
    ];
    let base = mesh.vertices.len() as u32;
    for pos in corners {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color,
        });
    }
    mesh.indices
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}
