//! Input presets, key bindings and the keymap.

use super::*;

/// Input scheme matching the user's ECAD tool (#54). MVP: it only controls which
/// mouse button pans the canvas (the real differentiator between tools) — scroll
/// stays zoom-to-cursor for all three. A full per-key remapper is a follow-up.
/// Persisted via #52 with a stable serde string repr (like `Theme`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum InputPreset {
    /// KiCad: middle OR right drag pans.
    KiCad,
    /// Altium: right drag pans. The default (alphabetically first of the supported
    /// ECAD tools) (#54/#55).
    #[default]
    Altium,
}

/// Whether `button` drags should pan the canvas under the given preset (#54). Pure
/// → unit-testable; the only per-preset difference in the MVP.
pub(crate) fn pans_on(preset: InputPreset, button: egui::PointerButton) -> bool {
    use egui::PointerButton::{Middle, Primary, Secondary};
    // Left-drag pans in every preset (#18). The swipe divider guards its own primary
    // drag (see `draw_canvas`), so primary is free to pan everywhere else.
    match preset {
        InputPreset::KiCad => button == Primary || button == Middle || button == Secondary,
        InputPreset::Altium => button == Primary || button == Secondary,
    }
}

/// What a scroll gesture should do to the camera (G7b #12). Pan amounts are in
/// screen px; Zoom is a multiplicative scale factor.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum CameraAction {
    Zoom(f64),
    PanX(f64),
    PanY(f64),
    None,
}

/// Map a scroll delta + modifiers to a camera action: plain wheel zooms (cursor-
/// anchored by the caller), Ctrl pans vertically, Shift pans horizontally; Ctrl wins
/// if both held. Drives off the LARGER-magnitude axis (not "y else x") so a Ctrl/
/// Shift+wheel that lands on either axis still pans — the old guard discarded it when
/// it arrived on the zeroed axis (why Ctrl-scroll did nothing). Pure → unit-testable.
pub(crate) fn scroll_to_camera_action(
    dx: f32,
    dy: f32,
    ctrl: bool,
    shift: bool,
    zoom_rate: f64,
    pan_step: f64,
) -> CameraAction {
    let primary = if dy.abs() >= dx.abs() { dy } else { dx };
    if primary == 0.0 {
        CameraAction::None
    } else if ctrl {
        CameraAction::PanY(primary as f64 * pan_step)
    } else if shift {
        CameraAction::PanX(primary as f64 * pan_step)
    } else {
        CameraAction::Zoom((primary as f64 * zoom_rate).exp())
    }
}

/// Normalise a raw wheel delta to a common "points" scale so a physical notch zooms
/// the same on native (Line units, ~1/notch) and web (Point units, ~100/notch): Line
/// scales up to ≈ a web notch; Page is viewport-relative (#56 scroll-feel parity).
pub(crate) fn wheel_points(
    unit: egui::MouseWheelUnit,
    delta: egui::Vec2,
    viewport_h: f32,
) -> egui::Vec2 {
    match unit {
        egui::MouseWheelUnit::Point => delta,
        egui::MouseWheelUnit::Line => delta * 100.0,
        egui::MouseWheelUnit::Page => delta * viewport_h,
    }
}

/// A key press that can clear measure state (#50, #198).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MeasureKey {
    Escape,
    ShiftC,
}

/// What a measure-clearing key press does (#198). Pure → unit-testable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MeasureAction {
    /// Nothing to do.
    None,
    /// Clear the in-progress point; stay in the tool.
    ClearPoints,
    /// Clear the completed measurements list.
    ClearList,
    /// Leave measure mode.
    ExitTool,
}

/// Resolve a measure-clearing key press (#50, #198). Esc cascades: while a
/// measurement is in progress it clears the point but keeps measure mode on;
/// under the KiCad preset the next Esc clears the completed list (matching
/// KiCad's own binding, even when the tool is disarmed); an Esc with nothing
/// left to clear exits measure mode. Shift+C clears the completed list under
/// the Altium preset (its native binding) and is unbound under KiCad.
/// `custom_clear` = the user rebound Clear-measurements in the Hotkeys editor
/// (#201): the preset list-clears stand down so only the explicit binding
/// clears the list (Esc keeps its point-clear and exit steps).
pub(crate) fn measure_key_action(
    preset: InputPreset,
    key: MeasureKey,
    measure_mode: bool,
    has_points: bool,
    has_list: bool,
    custom_clear: bool,
) -> MeasureAction {
    match key {
        MeasureKey::ShiftC => {
            if !custom_clear && preset == InputPreset::Altium && has_list {
                MeasureAction::ClearList
            } else {
                MeasureAction::None
            }
        }
        MeasureKey::Escape => {
            if has_points {
                MeasureAction::ClearPoints
            } else if !custom_clear && preset == InputPreset::KiCad && has_list {
                MeasureAction::ClearList
            } else if measure_mode {
                MeasureAction::ExitTool
            } else {
                MeasureAction::None
            }
        }
    }
}

/// One rebindable hotkey (#201): a key plus its exact modifier set. `ctrl` maps
/// to egui's `command` modifier (Ctrl on Windows/Linux, Cmd on mac), matching
/// the shipped Ctrl+M wiring (#197). Persists as its display string ("Ctrl+M")
/// via [`format_binding`] / [`parse_binding`], so the config stays hand-readable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct KeyBinding {
    pub(crate) ctrl: bool,
    pub(crate) shift: bool,
    pub(crate) alt: bool,
    pub(crate) key: egui::Key,
}

impl KeyBinding {
    /// A bare key with no modifiers.
    pub(crate) const fn plain(key: egui::Key) -> Self {
        Self {
            ctrl: false,
            shift: false,
            alt: false,
            key,
        }
    }
}

/// Render a binding the way menus show shortcuts: "Ctrl+Shift+Alt+Key".
pub(crate) fn format_binding(b: KeyBinding) -> String {
    let mut s = String::new();
    if b.ctrl {
        s.push_str("Ctrl+");
    }
    if b.shift {
        s.push_str("Shift+");
    }
    if b.alt {
        s.push_str("Alt+");
    }
    s.push_str(b.key.name());
    s
}

/// Parse [`format_binding`]'s output back into a binding. `None` on anything
/// unknown (fail-loud: a bad persisted string falls back to the defaults rather
/// than guessing a key).
pub(crate) fn parse_binding(s: &str) -> Option<KeyBinding> {
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    let mut parts = s.split('+').peekable();
    let mut key = None;
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            match part {
                "Ctrl" => ctrl = true,
                "Shift" => shift = true,
                "Alt" => alt = true,
                _ => return None,
            }
        } else {
            key = egui::Key::from_name(part);
        }
    }
    Some(KeyBinding {
        ctrl,
        shift,
        alt,
        key: key?,
    })
}

/// A binding persists as its display string (see [`format_binding`]); unknown
/// strings error, which drops the whole `Settings` blob back to defaults —
/// fail-loud over a silently wrong key.
impl serde::Serialize for KeyBinding {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&format_binding(*self))
    }
}

impl<'de> serde::Deserialize<'de> for KeyBinding {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_binding(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown key binding {s:?}")))
    }
}

/// The rebindable actions (#201), addressed by the Hotkeys editor and resolved
/// against the [`Keymap`] by the dispatch in `fn ui`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HotkeyAction {
    ToggleMeasure,
    ClearMeasurements,
    FitView,
    NextChange,
    PrevChange,
    CycleBase,
    CycleUnit,
    ToggleGrid,
    ModeOverlay,
    ModeOld,
    ModeNew,
    ModeSplit,
    ModeSwipe,
}

impl HotkeyAction {
    /// (action, editor label), in the order the Hotkeys section lists them.
    pub(crate) const ALL: [(HotkeyAction, &'static str); 13] = [
        (HotkeyAction::ToggleMeasure, "Toggle measure"),
        (HotkeyAction::ClearMeasurements, "Clear measurements"),
        (HotkeyAction::FitView, "Fit view"),
        (HotkeyAction::NextChange, "Next change"),
        (HotkeyAction::PrevChange, "Previous change"),
        (HotkeyAction::CycleBase, "Cycle base opacity"),
        (HotkeyAction::CycleUnit, "Cycle measure units"),
        (HotkeyAction::ToggleGrid, "Toggle grid"),
        (HotkeyAction::ModeOverlay, "Mode: Overlay"),
        (HotkeyAction::ModeOld, "Mode: Old"),
        (HotkeyAction::ModeNew, "Mode: New"),
        (HotkeyAction::ModeSplit, "Mode: Split"),
        (HotkeyAction::ModeSwipe, "Mode: Swipe"),
    ];
}

/// The user's hotkey map (#201), persisted inside [`Settings`]. Missing fields
/// deserialize to the defaults (container-level `serde(default)`), so pre-#201
/// configs and partial blobs both come up sane.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub(crate) struct Keymap {
    pub(crate) toggle_measure: KeyBinding,
    /// `None` = the #198 preset defaults stand (Altium Shift+C / KiCad Esc).
    /// An explicit rebind overrides them and stands the presets down (see
    /// `measure_key_action`'s `custom_clear`).
    pub(crate) clear_measure: Option<KeyBinding>,
    pub(crate) fit_view: KeyBinding,
    pub(crate) next_change: KeyBinding,
    pub(crate) prev_change: KeyBinding,
    pub(crate) cycle_base: KeyBinding,
    /// `None` = the preset defaults stand: Altium **Q**, KiCad **Ctrl+U** —
    /// each tool's own units toggle (#211). An explicit rebind overrides them,
    /// same pattern as `clear_measure`. Persisted under a new name so a
    /// pre-#211 config's fixed `"cycle_unit":"U"` default is dropped (back to
    /// the preset) instead of read in as an explicit rebind pinning U forever.
    #[serde(rename = "cycle_units")]
    pub(crate) cycle_unit: Option<KeyBinding>,
    pub(crate) toggle_grid: KeyBinding,
    pub(crate) mode_overlay: KeyBinding,
    pub(crate) mode_old: KeyBinding,
    pub(crate) mode_new: KeyBinding,
    pub(crate) mode_split: KeyBinding,
    pub(crate) mode_swipe: KeyBinding,
}

impl Default for Keymap {
    fn default() -> Self {
        use egui::Key;
        Self {
            // Ctrl+M arms/disarms the measure tool (#197).
            toggle_measure: KeyBinding {
                ctrl: true,
                shift: false,
                alt: false,
                key: Key::M,
            },
            clear_measure: None,
            fit_view: KeyBinding::plain(Key::F),
            next_change: KeyBinding::plain(Key::N),
            prev_change: KeyBinding::plain(Key::P),
            cycle_base: KeyBinding::plain(Key::S),
            cycle_unit: None,
            toggle_grid: KeyBinding::plain(Key::G),
            mode_overlay: KeyBinding::plain(Key::Num1),
            mode_old: KeyBinding::plain(Key::Num2),
            mode_new: KeyBinding::plain(Key::Num3),
            mode_split: KeyBinding::plain(Key::Num4),
            mode_swipe: KeyBinding::plain(Key::Num5),
        }
    }
}

impl Keymap {
    /// The current binding for an action; `None` only for Clear-measurements
    /// and Cycle-measure-units while they still ride their preset defaults
    /// (#198 clear, #211 units).
    pub(crate) fn get(&self, a: HotkeyAction) -> Option<KeyBinding> {
        match a {
            HotkeyAction::ToggleMeasure => Some(self.toggle_measure),
            HotkeyAction::ClearMeasurements => self.clear_measure,
            HotkeyAction::FitView => Some(self.fit_view),
            HotkeyAction::NextChange => Some(self.next_change),
            HotkeyAction::PrevChange => Some(self.prev_change),
            HotkeyAction::CycleBase => Some(self.cycle_base),
            HotkeyAction::CycleUnit => self.cycle_unit,
            HotkeyAction::ToggleGrid => Some(self.toggle_grid),
            HotkeyAction::ModeOverlay => Some(self.mode_overlay),
            HotkeyAction::ModeOld => Some(self.mode_old),
            HotkeyAction::ModeNew => Some(self.mode_new),
            HotkeyAction::ModeSplit => Some(self.mode_split),
            HotkeyAction::ModeSwipe => Some(self.mode_swipe),
        }
    }

    /// Rebind an action (a successful capture).
    pub(crate) fn set(&mut self, a: HotkeyAction, b: KeyBinding) {
        match a {
            HotkeyAction::ToggleMeasure => self.toggle_measure = b,
            HotkeyAction::ClearMeasurements => self.clear_measure = Some(b),
            HotkeyAction::FitView => self.fit_view = b,
            HotkeyAction::NextChange => self.next_change = b,
            HotkeyAction::PrevChange => self.prev_change = b,
            HotkeyAction::CycleBase => self.cycle_base = b,
            HotkeyAction::CycleUnit => self.cycle_unit = Some(b),
            HotkeyAction::ToggleGrid => self.toggle_grid = b,
            HotkeyAction::ModeOverlay => self.mode_overlay = b,
            HotkeyAction::ModeOld => self.mode_old = b,
            HotkeyAction::ModeNew => self.mode_new = b,
            HotkeyAction::ModeSplit => self.mode_split = b,
            HotkeyAction::ModeSwipe => self.mode_swipe = b,
        }
    }

    /// The effective cycle-units binding (#211): the explicit rebind when one
    /// exists, else the input preset's default (`preset_unit_binding`).
    pub(crate) fn unit_binding(&self, preset: InputPreset) -> KeyBinding {
        self.cycle_unit
            .unwrap_or_else(|| preset_unit_binding(preset))
    }
}

/// The preset default for the cycle-units hotkey (#211): each ECAD tool's own
/// units toggle — Altium **Q**, KiCad **Ctrl+U**. Stands until an explicit
/// rebind (`Keymap::cycle_unit`) overrides it, like the clear-measure preset
/// defaults (#198). Pure → unit-testable.
pub(crate) fn preset_unit_binding(preset: InputPreset) -> KeyBinding {
    match preset {
        InputPreset::Altium => KeyBinding::plain(egui::Key::Q),
        InputPreset::KiCad => KeyBinding {
            ctrl: true,
            shift: false,
            alt: false,
            key: egui::Key::U,
        },
    }
}

/// Why a candidate binding can't be used: the label of whatever already owns
/// it — another rebindable action, a fixed plain-key alias (O/B/A modes,
/// J/K/arrow layer-step, Esc), or a preset-driven default while no custom
/// binding stands it down (the Altium Shift+C clear, the preset units-cycle
/// key). Checked at capture time so a rebind can never make one key press
/// dispatch two actions (#201 review).
pub(crate) fn binding_conflict(
    km: &Keymap,
    action: HotkeyAction,
    b: KeyBinding,
) -> Option<&'static str> {
    use egui::Key;
    for (other, label) in HotkeyAction::ALL {
        if other != action && km.get(other) == Some(b) {
            return Some(label);
        }
    }
    if !b.ctrl && !b.shift && !b.alt {
        match b.key {
            Key::O => return Some("Mode: Overlay (fixed alias)"),
            Key::B => return Some("Mode: Old (fixed alias)"),
            Key::A => return Some("Mode: New (fixed alias)"),
            Key::J | Key::K | Key::ArrowDown | Key::ArrowUp => {
                return Some("layer step (fixed)");
            }
            Key::Escape => return Some("measure escape (fixed)"),
            _ => {}
        }
    }
    // Preset-driven defaults are reserved regardless of which Input preset is
    // ACTIVE — otherwise a key bound while one preset is selected would collide
    // the moment the user switches presets, making one press dispatch two
    // actions (#211 review). Altium's Shift+C clear (KiCad's clear is the fixed
    // Esc, reserved above):
    if action != HotkeyAction::ClearMeasurements
        && km.clear_measure.is_none()
        && b.key == Key::C
        && b.shift
        && !b.ctrl
        && !b.alt
    {
        return Some("Clear measurements (preset Shift+C)");
    }
    // Either preset's units-cycle key (Altium Q, KiCad Ctrl+U), while no custom
    // cycle-units binding stands it down.
    if action != HotkeyAction::CycleUnit
        && km.cycle_unit.is_none()
        && (b == preset_unit_binding(InputPreset::Altium)
            || b == preset_unit_binding(InputPreset::KiCad))
    {
        return Some("Cycle measure units (preset)");
    }
    None
}

/// Outcome of a key press while a rebind capture is armed (#201).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CaptureResult {
    Bind(KeyBinding),
    Cancel,
}

/// Rebind capture (#201): the next key press (with its modifiers) becomes the
/// binding; Esc cancels — even with modifiers held, so Esc itself is never
/// bindable (it stays the universal way out). Pure → unit-testable.
pub(crate) fn capture_key(key: egui::Key, ctrl: bool, shift: bool, alt: bool) -> CaptureResult {
    if key == egui::Key::Escape {
        CaptureResult::Cancel
    } else {
        CaptureResult::Bind(KeyBinding {
            ctrl,
            shift,
            alt,
            key,
        })
    }
}
