//! Colours and the two themes.

use super::*;

// Brand palette (assets/brand/README.md): diff accents + board-dark canvas.
pub(crate) const C_ADDED: Color32 = Color32::from_rgb(0x46, 0xd1, 0x8a); // #46d18a

pub(crate) const C_REMOVED: Color32 = Color32::from_rgb(0xff, 0x5d, 0x73); // #ff5d73

pub(crate) const C_BASE: Color32 = Color32::from_rgb(90, 95, 105);

/// Named added/removed colour presets offered in Settings → Colours (#155).
/// Brand is the default green/red; Colour-safe swaps to blue/orange so red-green
/// colour-blind viewers can still tell them apart; High-contrast maxes separation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffPalette {
    Brand,
    ColorSafe,
    HighContrast,
}

impl DiffPalette {
    pub(crate) const ALL: [(DiffPalette, &'static str); 3] = [
        (DiffPalette::Brand, "brand"),
        (DiffPalette::ColorSafe, "colour-safe"),
        (DiffPalette::HighContrast, "high-contrast"),
    ];
    /// The (added, removed) colours for this palette.
    pub(crate) fn colors(self) -> (Color32, Color32) {
        match self {
            DiffPalette::Brand => (C_ADDED, C_REMOVED),
            // Blue / orange — distinguishable under deutan/protan colour blindness.
            DiffPalette::ColorSafe => (
                Color32::from_rgb(0x3b, 0x9c, 0xff),
                Color32::from_rgb(0xff, 0x9e, 0x3d),
            ),
            // Maximum separation on the dark canvas.
            DiffPalette::HighContrast => (
                Color32::from_rgb(0x2b, 0xff, 0x88),
                Color32::from_rgb(0xff, 0x2d, 0x55),
            ),
        }
    }
}

/// Brand "board dark" — the canvas (PCB) background.
pub(crate) const C_CANVAS: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x0e); // #0b0f0e

/// The git short sha this binary was built from (#213), stamped by `build.rs`
/// at compile time — so it works identically on native and wasm, and a browser
/// tab can prove which build it runs (the stale-wasm confusion). Shown in the
/// Help menu and the brand icon's tooltip; "unknown" outside a git checkout.
pub(crate) const BUILD_SHA: &str = env!("ETCHY_BUILD_SHA");

/// Links for the Help menu.
pub(crate) const URL_REPO: &str = "https://github.com/Cimos/etchy";

pub(crate) const URL_ISSUES: &str = "https://github.com/Cimos/etchy/issues";

pub(crate) const URL_SITE: &str = "https://cimos.github.io/etchy/";

pub(crate) const URL_SPONSOR: &str = "https://github.com/sponsors/Cimos";

/// The etchy brand icon (#191), embedded at compile time. 256 px source drawn at
/// ~20 pt in the top bar, so it stays crisp on any DPI. Decoded once into a
/// texture via [`ViewApp::brand_texture`].
pub(crate) const BRAND_ICON_PNG: &[u8] =
    include_bytes!("../../../assets/brand/png/etchy-icon-256.png");

/// On-screen size (pt) of the top-bar brand icon (#191).
pub(crate) const BRAND_ICON_PT: f32 = 21.0;

/// Brand "surface" charcoal — panels/chrome, one step up from the board so the
/// UI doesn't read as one flat near-black mass.
pub(crate) const C_SURFACE: Color32 = Color32::from_rgb(0x14, 0x1a, 0x18); // #141a18

/// Brand copper-gold (ENIG) accent.
pub(crate) const C_COPPER: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d); // #e8a33d

/// Brand paper-cream text.
pub(crate) const C_CREAM: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xe8); // #f4f1e8

/// Faint copper for the board-outline reference on every layer (G10) — reads as
/// chrome, not diff content. Premultiply-safe via from_rgba_unmultiplied.
pub(crate) const C_OUTLINE_FAINT: Color32 =
    Color32::from_rgba_premultiplied(0x38, 0x27, 0x0e, 0x3c);

/// Default grid colour (#53): a faint copper, readable on the board-dark canvas
/// without competing with diff content. User-overridable + persisted (#52); the
/// grid (#51) draws with the live `grid_color`, this is just its default.
pub(crate) const C_GRID_DEFAULT: Color32 = Color32::from_rgba_premultiplied(0x1f, 0x16, 0x08, 0x22);

/// Light-theme default canvas: the paper-cream board (matches `chrome(Light)`), so a
/// dark canvas tuned in dark mode never carries into light mode and vice versa (#31).
pub(crate) const C_CANVAS_LIGHT: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xe8);

/// Light-theme default grid: a faint copper-brown that reads on the cream board (the
/// dark default is far too light to see there) (#31).
pub(crate) const C_GRID_DEFAULT_LIGHT: Color32 =
    Color32::from_rgba_premultiplied(0x26, 0x1c, 0x09, 0x46);

/// Default canvas colour for a theme (#31) — the per-theme reset target.
pub(crate) fn default_canvas(theme: Theme) -> Color32 {
    match theme {
        Theme::Dark => C_CANVAS,
        Theme::Light => C_CANVAS_LIGHT,
    }
}

/// Default grid colour for a theme (#31) — the per-theme reset target.
pub(crate) fn default_grid(theme: Theme) -> Color32 {
    match theme {
        Theme::Dark => C_GRID_DEFAULT,
        Theme::Light => C_GRID_DEFAULT_LIGHT,
    }
}

/// Faint copper for the measure crosshairs (#50) — visible against the board but
/// clearly chrome, not diff content.
pub(crate) const C_CROSSHAIR: Color32 = Color32::from_rgba_premultiplied(0x70, 0x55, 0x22, 0x80);

/// Light or dark theme (G — dark/light mode).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Theme {
    Dark,
    Light,
}

/// Theme-dependent brand colours. Copper/added/removed stay constant across themes.
pub(crate) struct Chrome {
    pub(crate) canvas: Color32,
    pub(crate) surface: Color32,
    pub(crate) text: Color32,
}

/// The board (canvas) / chrome (panels) / text colours for a theme.
pub(crate) fn chrome(theme: Theme) -> Chrome {
    match theme {
        Theme::Dark => Chrome {
            canvas: C_CANVAS,
            surface: C_SURFACE,
            text: C_CREAM,
        },
        Theme::Light => Chrome {
            canvas: Color32::from_rgb(0xf4, 0xf1, 0xe8), // paper-cream board
            surface: Color32::from_rgb(0xe6, 0xe2, 0xd5), // slightly darker chrome
            text: Color32::from_rgb(0x1c, 0x22, 0x20),   // near-black ink
        },
    }
}

/// The etchy egui theme for the given mode: branded panels, copper accents.
pub(crate) fn brand_visuals(theme: Theme) -> egui::Visuals {
    let c = chrome(theme);
    let mut v = if theme == Theme::Light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    v.panel_fill = c.surface; // chrome, distinct from the canvas board colour
    v.window_fill = c.surface;
    v.override_text_color = Some(c.text);
    v.hyperlink_color = C_COPPER;
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0xe8, 0xa3, 0x3d, 70);
    v.selection.stroke = Stroke::new(1.0_f32, C_COPPER);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, C_COPPER);
    v.widgets.active.bg_fill = Color32::from_rgb(0x6b, 0x4c, 0x1d);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, C_COPPER);
    v
}
