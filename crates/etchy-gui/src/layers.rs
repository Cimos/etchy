//! Which layers are shown, in what colours, and how the list groups them.

use super::*;

/// Base-opacity stops matching the retired off/faint/strong control (#12/#6), kept
/// as named constants so the slider's default and the `S`-key cycle reproduce the
/// previous look exactly. The base is the unchanged copper drawn behind the diff
/// (G3) — an always-available faint base keeps it visible so green/red changes read
/// against it instead of floating in black (#8).
pub(crate) const BASE_OPACITY_FAINT: f32 = 0.4;

pub(crate) const BASE_OPACITY_STRONG: f32 = 0.8;

/// Opaque display colour for the unchanged base: the layer colour blended toward
/// the canvas by `t` (0 = pure canvas / base off, 1 = the full layer colour).
/// Opaque (not low-alpha) so unchanged copper reads as dim copper, not near-black
/// over the dark canvas. `t` is the continuous base opacity (#12/#6); the old
/// off/faint/strong stops map to 0.0 / 0.4 / 0.8.
pub(crate) fn base_display_color(layer: Color32, canvas: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (b as f32 + (a as f32 - b as f32) * t).round() as u8;
    Color32::from_rgb(
        mix(layer.r(), canvas.r()),
        mix(layer.g(), canvas.g()),
        mix(layer.b(), canvas.b()),
    )
}

/// Step the base opacity through the off/faint/strong stops (the `S` key), so the
/// keyboard keeps the three familiar levels even though the panel slider is now
/// continuous (#12/#6): 0 → faint → strong → 0. Any in-between slider value below
/// strong steps up to strong; strong or above wraps back to off.
pub(crate) fn cycle_base_opacity(t: f32) -> f32 {
    if t <= 0.0 {
        BASE_OPACITY_FAINT
    } else if t < BASE_OPACITY_STRONG {
        BASE_OPACITY_STRONG
    } else {
        0.0
    }
}

/// The base opacity actually applied in `mode` (#324). Base opacity is an
/// Overlay-only control: it dims the unchanged copper behind the diff. In
/// Old/New/Split/Swipe the base board IS the content, so it always draws at full
/// visibility — otherwise `S` → 0% would blank those views with no message (or
/// claim "no geometry in this view" over a board that has geometry).
pub(crate) fn effective_base_opacity(mode: Mode, base_opacity: f32) -> f32 {
    match mode {
        Mode::Overlay => base_opacity,
        Mode::Old | Mode::New | Mode::Split | Mode::Swipe => 1.0,
    }
}

/// Set visibility for every index in `idxs` (a layer group) at once (#58). Indices
/// outside `visible` are ignored, so a stale group list can't panic.
pub(crate) fn set_group_visibility(visible: &mut [bool], idxs: &[usize], show: bool) {
    for &i in idxs {
        if let Some(v) = visible.get_mut(i) {
            *v = show;
        }
    }
}

/// Whether every layer in `idxs` is currently visible — drives a group's
/// show/hide-all toggle state (#58). An empty group reads as "all visible".
pub(crate) fn group_all_visible(visible: &[bool], idxs: &[usize]) -> bool {
    idxs.iter()
        .all(|&i| visible.get(i).copied().unwrap_or(false))
}

/// Visibility vector that shows only the changed layers ("Show changed", #58),
/// from a per-index changed-flag slice. The UI button was hidden per feedback #8,
/// but the capability is kept (and tested) so it can be re-surfaced later.
#[allow(dead_code)]
pub(crate) fn visible_from_changed(changed: &[bool]) -> Vec<bool> {
    changed.to_vec()
}

/// On-load visibility (#9/#10 perf): the selected layer plus the board outline are
/// shown; every other layer is opt-in via the per-row/per-group checkboxes.
/// Rendering one layer by default keeps the common case fast on dense boards (the old
/// default showed every changed layer at once). The outline is on by default so the
/// board edge reads as orientation context from the start (#157); it's a normal layer
/// row now, toggled like any other. Out-of-range `selected`/`outline` are ignored.
pub(crate) fn default_visible(n: usize, selected: usize, outline: Option<usize>) -> Vec<bool> {
    let mut v = vec![false; n];
    if let Some(s) = v.get_mut(selected) {
        *s = true;
    }
    if let Some(o) = outline.and_then(|oi| v.get_mut(oi)) {
        *o = true;
    }
    v
}

/// Rebuild a per-layer visibility vector of length `n` from saved visible indices
/// (#52). Out-of-range indices (the layer count shrank between sessions) are
/// dropped rather than panicking.
pub(crate) fn restore_visibility(saved: &[usize], n: usize) -> Vec<bool> {
    let mut vis = vec![false; n];
    for &i in saved {
        if let Some(v) = vis.get_mut(i) {
            *v = true;
        }
    }
    vis
}

/// Stable identity of a board's layer stack for the persisted per-index settings
/// (#327). `visible_layers` and `base_overrides` are indices into the layer list of
/// whatever board was open when the settings were saved; they only mean the same
/// thing on a board with the same stack. The key is the ordered list of layer tags
/// (`kind_str` plus the inner-copper index), so it is independent of the Rust repr
/// and of file names, and two revisions of the same board produce the same key.
pub(crate) fn board_key(diff: &BoardDiff) -> String {
    diff.layers
        .iter()
        .map(|l| l.name())
        .collect::<Vec<_>>()
        .join(",")
}

/// The indices of the set bits in a visibility vector, in order (for the GeomKey
/// and for persistence).
pub(crate) fn visible_indices(visible: &[bool]) -> Vec<usize> {
    visible
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| v.then_some(i))
        .collect()
}

/// Default base/context colour for a layer by type, so flipping layers reads by
/// colour (copper→copper-gold, silk→cream, mask→green, paste→grey…). Added/removed
/// stay green/red — these only colour the unchanged base. Per-review re-scope.
pub(crate) fn layer_type_color(kind: etchy_core::LayerKind, theme: Theme) -> Color32 {
    use etchy_core::LayerKind::*;
    // (dark, light) per family — light variants are darker so they read on a
    // cream board (e.g. silk's cream would vanish on a light canvas) (#57).
    let (dark, light) = match kind {
        // Per-layer copper defaults in the spirit of KiCad/Altium so flipping
        // layers reads by colour, not all one gold (#20). Top = F.Cu red,
        // bottom = B.Cu blue, inners cycle through distinct muted tones.
        TopCopper => (
            Color32::from_rgb(0xc8, 0x34, 0x34),
            Color32::from_rgb(0xa3, 0x2a, 0x2a),
        ),
        BottomCopper => (
            Color32::from_rgb(0x4d, 0x7f, 0xc4),
            Color32::from_rgb(0x36, 0x5c, 0x94),
        ),
        InnerCopper(n) => {
            let inner = [
                (0x4f_u8, 0x9c_u8, 0x4f_u8), // green
                (0x9c, 0x8a, 0x3a),          // olive
                (0x7a, 0x5c, 0xa8),          // violet
                (0x3a, 0x9c, 0x94),          // teal
                (0xb0, 0x6a, 0x3a),          // burnt orange
                (0x8a, 0x4f, 0x6a),          // mauve
            ];
            let (r, g, b) = inner[(n as usize).saturating_sub(1) % inner.len()];
            let darker = |v: u8| (v as f32 * 0.78) as u8;
            (
                Color32::from_rgb(r, g, b),
                Color32::from_rgb(darker(r), darker(g), darker(b)),
            )
        }
        TopSilk | BottomSilk => (C_CREAM, Color32::from_rgb(0x6b, 0x64, 0x56)),
        TopMask | BottomMask => (
            Color32::from_rgb(0x2e, 0x7d, 0x4f),
            Color32::from_rgb(0x1f, 0x5c, 0x3a),
        ),
        TopPaste | BottomPaste => (
            Color32::from_rgb(0xb4, 0xb4, 0xbe),
            Color32::from_rgb(0x6b, 0x6f, 0x78),
        ),
        Drill(_) => (
            Color32::from_rgb(0x7a, 0x8a, 0xa0),
            Color32::from_rgb(0x4a, 0x55, 0x68),
        ),
        Outline => (C_COPPER, C_COPPER),
        // Fab documentation (drill drawing/guide, pad master) — a parchment tan so
        // it reads as a drawing/annotation, distinct from anonymous "other".
        Documentation => (
            Color32::from_rgb(0x9a, 0x8c, 0x6b),
            Color32::from_rgb(0x6b, 0x60, 0x48),
        ),
        // Pick-and-place markers (#115) — a violet so parts read distinct from
        // copper/silk/docs.
        Placement => (
            Color32::from_rgb(0xa2, 0x7c, 0xd8),
            Color32::from_rgb(0x6f, 0x52, 0x9a),
        ),
        Other => (C_BASE, Color32::from_rgb(0x6b, 0x72, 0x80)),
    };
    match theme {
        Theme::Dark => dark,
        Theme::Light => light,
    }
}

/// The base colour for the layer at `index` (with kind `kind`): a per-layer user
/// override if set, else the per-kind type default. Overrides are keyed by the
/// layer's index in `diff.layers` so two layers of the same kind colour apart (#21).
pub(crate) fn resolve_base_color(
    index: usize,
    kind: etchy_core::LayerKind,
    overrides: &[(usize, Color32)],
    theme: Theme,
) -> Color32 {
    overrides
        .iter()
        .find(|(i, _)| *i == index)
        .map(|(_, c)| *c)
        .unwrap_or_else(|| layer_type_color(kind, theme))
}

/// Default Focus (#224): a gentle highlight — non-selected layers at 75% so the
/// stack reads as context behind the selected layer without hiding anything.
pub(crate) const FOCUS_DEFAULT: f32 = 0.25;

/// Floor for the Layers-panel row ghosting (#224): rows mirror the canvas focus
/// dim but never fade below this — a control you need to click back must stay
/// legible even at focus 100%.
pub(crate) const ROW_GHOST_FLOOR: f32 = 0.35;

/// The Focus dim (#224, owner-locked): the alpha multiplier for a VISIBLE layer
/// under the Focus slider. The selected layer always draws at full strength;
/// every other visible layer's whole render — base AND diff geometry — scales by
/// `1 - focus`. Focus 0 = all visible layers equal; focus 1 = only the selected
/// layer visible. Pure → unit-testable. Replaces the deleted view segment
/// (single/highlight/all/none): the per-row eyes are the ONLY visibility
/// control, and this one slider is the only emphasis control.
pub(crate) fn focus_alpha(focus: f32, is_selected: bool) -> f32 {
    if is_selected {
        1.0
    } else {
        1.0 - focus.clamp(0.0, 1.0)
    }
}

/// [`focus_alpha`] keyed by layer index: layer-less items (the outline
/// orientation reference, `NO_LAYER`) never dim — they are context, not a layer
/// competing for attention.
pub(crate) fn layer_focus_alpha(layer_index: usize, selected: usize, focus: f32) -> f32 {
    focus_alpha(focus, layer_index == selected || layer_index == NO_LAYER)
}

/// A section in the layer list (G5). Sections render in [`LayerGroup::ALL`] order;
/// classification works for both KiCad and Altium because it keys off the engine's
/// already-normalized [`etchy_core::LayerKind`], not raw filenames.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LayerGroup {
    Copper,
    Mask,
    Silk,
    Paste,
    Drill,
    Mechanical,
    Other,
}

impl LayerGroup {
    /// Fixed top-to-bottom section order.
    pub(crate) const ALL: [LayerGroup; 7] = [
        LayerGroup::Copper,
        LayerGroup::Mask,
        LayerGroup::Silk,
        LayerGroup::Paste,
        LayerGroup::Drill,
        LayerGroup::Mechanical,
        LayerGroup::Other,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            LayerGroup::Copper => "Copper",
            LayerGroup::Mask => "Soldermask",
            LayerGroup::Silk => "Silkscreen",
            LayerGroup::Paste => "Paste",
            LayerGroup::Drill => "Drill",
            LayerGroup::Mechanical => "Mechanical",
            LayerGroup::Other => "Other",
        }
    }
}

/// Short layer label for the grouped list: just the position within its section
/// (the section header already names the category), e.g. `top`, `bottom`,
/// `inner 2`. The CLI keeps the full `top-copper` form via `LayerView::name`.
pub(crate) fn short_layer_name(kind: etchy_core::LayerKind) -> String {
    use etchy_core::LayerKind::*;
    match kind {
        TopCopper | TopMask | TopSilk | TopPaste => "top".to_string(),
        BottomCopper | BottomMask | BottomSilk | BottomPaste => "bottom".to_string(),
        InnerCopper(n) => format!("inner {n}"),
        Drill(etchy_core::DrillKind::Plated) => "drill (pth)".to_string(),
        Drill(etchy_core::DrillKind::NonPlated) => "drill (npth)".to_string(),
        Drill(etchy_core::DrillKind::Unspecified) => "drill".to_string(),
        Outline => "outline".to_string(),
        Documentation => "docs".to_string(),
        Placement => "placement".to_string(),
        Other => "other".to_string(),
    }
}

/// Which section a layer kind belongs to.
pub(crate) fn layer_group(kind: etchy_core::LayerKind) -> LayerGroup {
    use etchy_core::LayerKind::*;
    match kind {
        TopCopper | BottomCopper | InnerCopper(_) => LayerGroup::Copper,
        TopMask | BottomMask => LayerGroup::Mask,
        TopSilk | BottomSilk => LayerGroup::Silk,
        TopPaste | BottomPaste => LayerGroup::Paste,
        Drill(_) => LayerGroup::Drill,
        Outline | Documentation | Placement => LayerGroup::Mechanical,
        Other => LayerGroup::Other,
    }
}

/// Bucket layer indices into sections in [`LayerGroup::ALL`] order, preserving the
/// incoming (changed-first) order within each section. Empty sections are omitted.
/// `group_of` maps an index to its section, so this is testable without a `Board`.
pub(crate) fn group_layers(
    order: &[usize],
    group_of: impl Fn(usize) -> LayerGroup,
) -> Vec<(LayerGroup, Vec<usize>)> {
    LayerGroup::ALL
        .iter()
        .filter_map(|&g| {
            let idxs: Vec<usize> = order
                .iter()
                .copied()
                .filter(|&i| group_of(i) == g)
                .collect();
            (!idxs.is_empty()).then_some((g, idxs))
        })
        .collect()
}

/// Step `delta` positions through `order` from whichever entry equals `selected`,
/// wrapping at both ends; returns the new `selected` (an index into `diff.layers`).
/// A `selected` absent from `order` starts from the front; an empty `order` is a
/// no-op. Pure index math, kept separate from egui so it can be unit-tested.
pub(crate) fn step_in_order(order: &[usize], selected: usize, delta: i32) -> usize {
    if order.is_empty() {
        return selected;
    }
    let n = order.len() as i32;
    let pos = order.iter().position(|&i| i == selected).unwrap_or(0) as i32;
    let next = (pos + delta).rem_euclid(n);
    order[next as usize]
}

/// Seconds the trust warning stays expanded before auto-collapsing to a chip (G1b).
pub(crate) const AUTO_HIDE_SECS: f64 = 6.0;

/// Count-aware warning label (singular/plural); empty for zero.
pub(crate) fn warning_label(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "1 warning".to_string(),
        _ => format!("{n} warnings"),
    }
}

/// Display state of the trust-warning affordance (G1b).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum WarningPhase {
    /// Collapsed to a clickable chip (user dismissed it, or it auto-hid).
    Chip,
    /// Expanded and counting down to auto-hide (egui must keep repainting).
    Counting,
    /// Expanded; not yet stamped with a shown-at time.
    Expanded,
}

/// Which phase the warning is in, from the current time, when it was first shown,
/// and whether the user has it expanded. Pure so the timing is unit-testable; the
/// egui shell just reads `i.time` and renders chip-or-overlay. Auto-hide is derived
/// purely from elapsed time, so `expanded` only records explicit user intent.
pub(crate) fn warning_phase(
    now: f64,
    shown_at: Option<f64>,
    expanded: bool,
    auto_hide_secs: f64,
) -> WarningPhase {
    if !expanded {
        return WarningPhase::Chip;
    }
    match shown_at {
        None => WarningPhase::Expanded,
        Some(t) => {
            if now - t >= auto_hide_secs {
                WarningPhase::Chip
            } else {
                WarningPhase::Counting
            }
        }
    }
}

/// Index of the board-outline layer (first `LayerKind::Outline`), if any (G10).
/// Takes a count + kind accessor so it's testable without building `LayerView`s.
pub(crate) fn pick_outline_index(
    n: usize,
    kind_of: impl Fn(usize) -> etchy_core::LayerKind,
) -> Option<usize> {
    (0..n).find(|&i| kind_of(i) == etchy_core::LayerKind::Outline)
}

/// The noise-filter's hidden-region trust line (#178): when the min-area filter
/// dropped `hidden` regions, name the count, so the suppression is never silent
/// (see `MIN_AREA_MM2`). A threshold that hides more than specks is named too.
/// Nothing hidden → no line.
pub(crate) fn hidden_note(hidden: usize, min_area_mm2: f64) -> Option<String> {
    /// A square with sides of 0.1 mm.
    const SPECK_MM2: f64 = 0.01;
    let s = if hidden == 1 { "" } else { "s" };
    match hidden {
        0 => None,
        _ if min_area_mm2 <= SPECK_MM2 => Some(format!("{hidden} tiny change{s} hidden")),
        _ => Some(format!(
            "{hidden} change{s} under {min_area_mm2} mm² hidden"
        )),
    }
}

/// The "one layer of many" hint (#112): when exactly one layer of several is
/// visible, a lone trace reads as "my traces vanished" rather than "one layer of
/// many". Only that single-of-many case produces a hint — anything else is None
/// so the corner stays clean.
pub(crate) fn single_layer_hint(shown: usize, total: usize) -> Option<String> {
    if shown == 1 && total > 1 {
        Some(format!("{shown} / {total} layers"))
    } else {
        None
    }
}

/// The Focus-suppression chip (#224): at focus 100% every non-selected visible
/// layer is fully hidden — that must be accounted for on-canvas (TRUST-1), the
/// way the old single-mode "1 / N" hint accounted for its hiding. Below 100%
/// the layers are still (faintly) visible, so no chip.
///
/// `shown` is the eye-on layer count (outline excluded); `selected_visible` says
/// whether the selected layer is one of them. The selected layer's eye can be
/// off (#328): then every shown layer is non-selected, focus 100% hides them
/// all and the canvas is blank — so the count of "others" must not assume the
/// selected layer is among `shown`, and the chip has to say why an eye-on
/// layer is invisible. Pure → unit-testable.
pub(crate) fn focus_note(focus: f32, shown: usize, selected_visible: bool) -> Option<String> {
    let others = shown.saturating_sub(usize::from(selected_visible));
    if focus < 1.0 || others == 0 {
        return None;
    }
    if selected_visible {
        Some(format!("focus 100% — {others} other layer(s) hidden"))
    } else {
        Some(format!(
            "focus 100% hides the {others} other layer(s); the selected layer's eye is off — press its eye or lower focus"
        ))
    }
}
