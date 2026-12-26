//! The settings that are kept between runs.

use super::*;

/// The GUI's default PDF rasterization DPI (#223). Deliberately HIGHER than the
/// CLI's `etchy_pdf::DEFAULT_DPI` (150): 150 reads soft when zooming a schematic
/// on screen, while the CLI's overlay PNGs are usually consumed at 1:1 and keep
/// their `--dpi` flag for anything else.
pub(crate) const PDF_DPI_DEFAULT: f32 = 200.0;

/// The Settings > Diff DPI chips (#223). Bounded choices, not a free slider.
/// Each is checked against the raster caps at load: a pair that breaches them
/// at the chosen DPI is rendered at the highest whole DPI that fits, with a
/// warning naming the page and the cap.
pub(crate) const PDF_DPI_CHOICES: [f32; 3] = [150.0, 200.0, 300.0];

// ===========================================================================
// Persisted user settings (#52). eframe's built-in storage saves these to a RON
// config file on native and to localStorage on web — no new external crate. The
// struct mirrors the user-tunable view state on `ViewApp`; `Color32` isn't
// `Serialize`, so colours are stored as `[u8; 4]` (unmultiplied sRGBA).
// ===========================================================================

/// Theme persists as a stable string so the on-disk form survives enum reordering.
impl serde::Serialize for Theme {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
        })
    }
}

impl<'de> serde::Deserialize<'de> for Theme {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(match String::deserialize(d)?.as_str() {
            "light" => Theme::Light,
            _ => Theme::Dark,
        })
    }
}

/// Map a legacy persisted base level (pre-#12 off/faint/strong string) to the
/// equivalent continuous opacity, so old configs keep their look after the slider
/// migration. Unknown values fall back to faint (the old default).
pub(crate) fn legacy_base_opacity(level: &str) -> f32 {
    match level {
        "off" => 0.0,
        "strong" => BASE_OPACITY_STRONG,
        _ => BASE_OPACITY_FAINT,
    }
}

/// Input preset persists as a stable string (same rationale as `Theme`).
impl serde::Serialize for InputPreset {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            InputPreset::KiCad => "kicad",
            InputPreset::Altium => "altium",
        })
    }
}

impl<'de> serde::Deserialize<'de> for InputPreset {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // Unknown / legacy values (incl. the removed "etchy") fall back to the default.
        Ok(match String::deserialize(d)?.as_str() {
            "kicad" => InputPreset::KiCad,
            _ => InputPreset::Altium,
        })
    }
}

/// Rail side persists as a stable string (same rationale as `Theme`).
impl serde::Serialize for RailSide {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(match self {
            RailSide::Left => "left",
            RailSide::Right => "right",
        })
    }
}

impl<'de> serde::Deserialize<'de> for RailSide {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // Unknown / legacy values fall back to the default (left), never error.
        Ok(match String::deserialize(d)?.as_str() {
            "right" => RailSide::Right,
            _ => RailSide::Left,
        })
    }
}

/// `Color32` -> unmultiplied sRGBA bytes, for storage (Color32 isn't Serialize).
pub(crate) fn color_to_rgba(c: Color32) -> [u8; 4] {
    c.to_srgba_unmultiplied()
}

/// The inverse of [`color_to_rgba`].
pub(crate) fn rgba_to_color([r, g, b, a]: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// `Color32` -> a `#rrggbb` SVG fill string (alpha dropped — the export fills are
/// opaque). Used to thread the user's diff colours into the SVG export (#244).
pub(crate) fn color_to_svg_hex(c: Color32) -> String {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The user-tunable view state, persisted via eframe storage (#52). Colours are
/// `[u8; 4]` because `Color32` isn't `Serialize`; everything round-trips through
/// [`ViewApp::to_settings`] / [`ViewApp::apply_settings`].
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub(crate) struct Settings {
    pub(crate) theme: Theme,
    /// Base opacity 0..=1 (#12/#6). Replaces the old off/faint/strong `base_level`
    /// segment. An old persisted `base_level` string is migrated in `apply_settings`.
    pub(crate) base_opacity: f32,
    /// Legacy off/faint/strong base level, read only for migration from pre-#12
    /// configs. Never written (new configs persist `base_opacity`), so a fresh
    /// round-trip always sees `None` here.
    #[serde(default, skip_serializing)]
    pub(crate) base_level: Option<String>,
    /// Focus 0..=1 (#224): non-selected visible layers render at `1 - focus`.
    /// Missing in pre-#224 configs → the default (serde(default) on the struct).
    /// A pre-#224 persisted `view_mode` string, if one ever existed, is simply
    /// an unknown field to serde and is ignored.
    pub(crate) focus: f32,
    /// PDF rasterization DPI (#223). Missing in pre-#223 configs → the default.
    pub(crate) pdf_dpi: f32,
    /// Per-layer base-colour overrides, keyed by layer index (#21).
    pub(crate) base_overrides: Vec<(usize, [u8; 4])>,
    pub(crate) min_area_mm2: f64,
    pub(crate) col_added: [u8; 4],
    pub(crate) col_removed: [u8; 4],
    /// Canvas + grid colours (#53), per-theme so light/dark keep separate boards (#31).
    pub(crate) canvas_dark: [u8; 4],
    pub(crate) canvas_light: [u8; 4],
    pub(crate) grid_dark: [u8; 4],
    pub(crate) grid_light: [u8; 4],
    /// Input scheme matching the user's ECAD tool (#54).
    pub(crate) input_preset: InputPreset,
    /// Indices of the layers that were visible (#58/#59), restored on next open
    /// (#52). Empty = fall back to the on-load default (changed layers + selected).
    pub(crate) visible_layers: Vec<usize>,
    /// The layer stack the per-index fields (`visible_layers`, `base_overrides`)
    /// belong to (#327), as [`board_key`] of the board open at save time. They are
    /// restored only onto a board with the same key; `None` (a pre-#327 config)
    /// restores neither.
    pub(crate) board_key: Option<String>,
    /// Swipe/curtain divider position, normalized 0..1 (#61).
    pub(crate) swipe_frac: f32,
    /// Which edge the activity rail lives on (Feature 8).
    pub(crate) rail_side: RailSide,
    /// The user's hotkey map (#201). Missing in pre-#201 configs → defaults.
    pub(crate) keymap: Keymap,
    /// Reload when an opened input changes (#423). Missing in older configs →
    /// on, the default.
    pub(crate) watch_inputs: bool,
    /// The user's own `kicad-cli`; empty means look for it.
    pub(crate) kicad_path: String,
    /// The user's own Python with altium_monkey; empty means look for it.
    pub(crate) altium_python: String,
    /// Pairs compared before (#389), as paths, newest first.
    pub(crate) recent: Vec<opening::RecentPair>,
    /// The viewer window's last size and whether it was maximized (#389). The
    /// opening window always starts small.
    pub(crate) viewer_size: Option<[f32; 2]>,
    pub(crate) viewer_maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            base_opacity: BASE_OPACITY_FAINT,
            base_level: None,
            focus: FOCUS_DEFAULT,
            pdf_dpi: PDF_DPI_DEFAULT,
            base_overrides: Vec::new(),
            min_area_mm2: MIN_AREA_MM2,
            col_added: color_to_rgba(C_ADDED),
            col_removed: color_to_rgba(C_REMOVED),
            canvas_dark: color_to_rgba(C_CANVAS),
            canvas_light: color_to_rgba(C_CANVAS_LIGHT),
            grid_dark: color_to_rgba(C_GRID_DEFAULT),
            grid_light: color_to_rgba(C_GRID_DEFAULT_LIGHT),
            input_preset: InputPreset::default(),
            visible_layers: Vec::new(),
            board_key: None,
            swipe_frac: 0.5,
            rail_side: RailSide::default(),
            keymap: Keymap::default(),
            watch_inputs: true,
            kicad_path: String::new(),
            altium_python: String::new(),
            recent: Vec::new(),
            viewer_size: None,
            viewer_maximized: false,
        }
    }
}
