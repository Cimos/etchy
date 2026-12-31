//! etchy-gui — native desktop viewer (egui).
//!
//! `etchy-gui <old> <new>` diffs two Gerber revision directories and shows the
//! result: a changed-first layer list and a pan/zoom canvas overlaying the diff
//! (added copper green, removed red, base muted). `etchy-gui <dir|zip>` shows a
//! single Gerber set on its own, with no diff (#466). The geometry + diff come from
//! the pure `etchy-core` engine via `compare_detailed`; this crate only does I/O
//! and rendering. M1 scope: flash-only geometry (the engine fails loud otherwise).

// Release builds on Windows open no console window behind the viewer.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod camera;
#[cfg(not(target_arch = "wasm32"))]
mod circuitview;
// Web-only at runtime (#453); the pure batching logic stays unit-tested on native.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod dropbatch;
// Sheets of a schematic: native only, as the web viewer can't run KiCad.
#[cfg(not(target_arch = "wasm32"))]
mod drawing;
mod exportio;
#[cfg(feature = "gpu-transform")]
mod gpu;
// Background loading: native only, the web viewer has no threads or paths.
#[cfg(not(target_arch = "wasm32"))]
mod jobs;
mod keys;
mod layers;
mod loader;
mod lod;
mod measure;
mod objects;
mod opening;
mod panels;
// Without the `pdf` feature the view model can't be constructed, so most of the
// module is (deliberately) dead — the pure helpers stay compiled + unit-tested.
#[cfg_attr(not(feature = "pdf"), allow(dead_code))]
mod pdfview;
#[cfg(not(target_arch = "wasm32"))]
mod release;
#[cfg(not(target_arch = "wasm32"))]
mod releaseview;
mod settings;
#[cfg(not(target_arch = "wasm32"))]
mod sheetview;
mod sources;
mod tess;
#[cfg(test)]
mod tests;
mod theme;
// Reload on change (#423): native only, the web viewer has no files to watch.
#[cfg(not(target_arch = "wasm32"))]
mod watch;
mod widgets;

use eframe::egui;
use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};
use etchy_core::{BoardDiff, LayerStatus, LayerView, PolygonSet, Pt};
use pdfview::PdfView;

use camera::*;
use keys::*;
use layers::*;
use measure::*;
use panels::*;
use settings::*;
use sources::*;
use tess::*;
use theme::*;
use widgets::*;

// ===========================================================================
// Native entry (desktop) — diff two Gerber directories given on the CLI.
// ===========================================================================
#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::rc::Rc;

    /// WSLg's GPU OpenGL path (ZINK/Vulkan-on-GL) commonly fails to initialize, and
    /// its Wayland socket can drop ("Broken pipe"). Software rendering (llvmpipe) over
    /// X11 (Xwayland) is the reliable combination, so on WSL we default to it.
    fn configure_display_for_wsl() {
        let is_wsl = std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .map(|s| {
                    let s = s.to_ascii_lowercase();
                    s.contains("microsoft") || s.contains("wsl")
                })
                .unwrap_or(false);
        if !is_wsl {
            return;
        }
        if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
        if std::env::var_os("DISPLAY").is_some() && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            std::env::remove_var("WAYLAND_DISPLAY");
        }
    }

    /// An AppImage launcher changes into the image before starting us; its runtime
    /// keeps the user's folder in `OWD`, so relative paths resolve against that.
    fn resolve_arg(owd: Option<&std::path::Path>, arg: &str) -> PathBuf {
        let p = PathBuf::from(arg);
        match owd {
            Some(dir) if p.is_relative() => dir.join(p),
            _ => p,
        }
    }

    pub fn run() -> ExitCode {
        configure_display_for_wsl();
        let args: Vec<String> = std::env::args().skip(1).collect();
        let owd = std::env::var_os("OWD").map(PathBuf::from);
        let arg_path = |a: &str| resolve_arg(owd.as_deref(), a);
        // 0 args → the picker (#389); 1 arg → one set on its own (#466); 2 args →
        // compare them. The window opens first and loads behind itself, so a slow
        // load shows progress and a bad path shows its error on screen.
        let args = parse_cli_args(&args);
        let start = match args {
            CliArgs::Picker => Start::Picker,
            CliArgs::Single(p) => Start::Single(arg_path(&p)),
            CliArgs::Pair(o, n) => Start::Pair(arg_path(&o), arg_path(&n)),
            CliArgs::Usage => {
                eprintln!("{CLI_USAGE}");
                return ExitCode::from(2);
            }
        };
        // OS-level window icon (#271): the etchy app mark in the title bar,
        // taskbar, alt-tab and dock. This is a different job from the in-app
        // wordmark (#18) — that stays the on-screen brand; this is the binary's
        // identity at the desktop level. A decode failure falls back to no icon
        // (the OS default) rather than panicking — see `window_icon`.
        let mut viewport = egui::ViewportBuilder::default()
            // Also with files to open: it grows when there is something to show.
            .with_inner_size(opening::COMPACT_SIZE)
            .with_title("etchy — PCB diff viewer");
        if let Some(icon) = window_icon() {
            viewport = viewport.with_icon(icon);
        }
        // 4x MSAA so sub-pixel slivers (thin track/pad junctions, shared edges)
        // cover at least one sample and don't drop out as "no copper" (#55/#47).
        // BUT under software GL — Mesa llvmpipe on WSLg (no GPU passthrough) —
        // rasterisation runs across every core, so 4x MSAA on a dense board
        // pegs the whole machine per rendered frame (#215). Drop MSAA there and
        // keep it on real GPUs; `ETCHY_MSAA=<n>` overrides either way (e.g. a WSL
        // user with working GPU passthrough who wants the samples back). Diffs
        // stay safe without MSAA — sub-pixel changes are marker-LOD'd, not
        // multisample-dependent.
        let multisampling: u16 = std::env::var("ETCHY_MSAA")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(if is_wsl() { 0 } else { 4 });
        if multisampling == 0 {
            eprintln!(
                "etchy-gui: MSAA off for software rendering (WSL) — set ETCHY_MSAA=4 to force it on"
            );
        }
        let open = |(renderer, multisampling)| {
            let native_options = eframe::NativeOptions {
                #[cfg(windows)]
                wgpu_options: direct3d(),
                viewport: viewport.clone(),
                renderer,
                multisampling,
                // Windows would place it lower with every start, and off a small screen.
                centered: true,
                // eframe would reopen the picker at the viewer's last size, and the
                // viewer at the picker's. The viewer's size is in our own settings.
                persist_window: false,
                ..Default::default()
            };
            let started = Rc::new(Cell::new(false));
            let (start, has_started) = (start.clone(), started.clone());
            let result = eframe::run_native(
                "etchy",
                native_options,
                Box::new(move |cc| {
                    has_started.set(true);
                    Ok(Box::new(build_app(cc, start)))
                }),
            );
            (result, started.get())
        };
        let mut failed = Vec::new();
        for way in ways_to_draw(multisampling) {
            match open(way) {
                (Ok(()), _) => return ExitCode::from(0),
                (Err(e), started) => {
                    eprintln!(
                        "etchy-gui: window error with {} (MSAA {}): {e}",
                        way.0, way.1
                    );
                    failed.push(format!("{}: {e}", way.0));
                    // Not a second window after one that worked.
                    if started {
                        break;
                    }
                }
            }
        }
        // There is no console on Windows, so without this nothing at all would happen.
        #[cfg(windows)]
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("etchy")
            .set_description(format!(
                "etchy could not open its window. Updating the graphics driver may help.\n\n{}",
                failed.join("\n")
            ))
            .show();
        ExitCode::from(2)
    }

    /// Direct3D with the shader compiler that is part of Windows. By default it looks for
    /// `dxcompiler.dll` first, also in the current folder, which can be a design from
    /// someone else.
    #[cfg(windows)]
    fn direct3d() -> eframe::egui_wgpu::WgpuConfiguration {
        use eframe::{egui_wgpu, wgpu};
        let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        let instance = &mut setup.instance_descriptor;
        instance.backends = wgpu::Backends::DX12;
        instance.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        egui_wgpu::WgpuConfiguration {
            wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(setup),
            ..Default::default()
        }
    }

    /// The renderers to try in turn, with the samples per pixel for each. Some drivers have
    /// no mode with several samples.
    fn ways_to_draw(multisampling: u16) -> Vec<(eframe::Renderer, u16)> {
        let mut ways = vec![(eframe::Renderer::Glow, multisampling)];
        if multisampling > 0 {
            ways.push((eframe::Renderer::Glow, 0));
        }
        // Windows without a graphics driver has no usable OpenGL.
        #[cfg(windows)]
        ways.push((eframe::Renderer::Wgpu, 0));
        ways
    }

    /// What to open first.
    #[derive(Clone)]
    enum Start {
        Picker,
        Single(PathBuf),
        Pair(PathBuf, PathBuf),
    }

    /// Build the app with its persisted settings and start loading what the
    /// command line named.
    fn build_app(cc: &eframe::CreationContext<'_>, start: Start) -> ViewApp {
        let mut app = ViewApp::from_cc(cc, empty_diff(), String::new(), String::new());
        app.from_command_line = !matches!(start, Start::Picker);
        match start {
            Start::Picker => {}
            Start::Single(path) => app.open_single(path, &cc.egui_ctx),
            Start::Pair(old, new) => app.open_pair(old, new, &cc.egui_ctx),
        }
        app
    }

    /// The etchy app icon (#271), embedded at compile time so a bare binary
    /// carries its OS-level window icon with no external file. 512 px source;
    /// the windowing backend scales it to the sizes the title bar / taskbar /
    /// dock want.
    const WINDOW_ICON_PNG: &[u8] =
        include_bytes!("../../../assets/brand/png/etchy-app-icon-512.png");

    /// Decode a PNG byte slice to `(rgba, width, height)`, or `None` if it does
    /// not decode. Split out from [`window_icon`] so the embedded asset can be
    /// checked in a unit test without building an `IconData`.
    fn decode_icon_rgba(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
        let img = image::load_from_memory(png).ok()?.to_rgba8();
        let (width, height) = (img.width(), img.height());
        Some((img.into_raw(), width, height))
    }

    /// The native window icon, or `None` if the embedded PNG fails to decode.
    /// Deliberately fallible, not an `expect`: a bad decode must open the window
    /// without an icon (the OS default), never take the app down.
    fn window_icon() -> Option<egui::IconData> {
        let (rgba, width, height) = decode_icon_rgba(WINDOW_ICON_PNG)?;
        Some(egui::IconData {
            rgba,
            width,
            height,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::{decode_icon_rgba, window_icon, WINDOW_ICON_PNG};

        const WINDOWS_ICON: &[u8] = include_bytes!("../../../assets/brand/etchy-app-icon.ico");

        // #271: the embedded app icon must decode to a full RGBA buffer of the
        // expected dimensions, so `window_icon` hands the windowing backend a
        // valid icon (a silently-empty or mis-sized buffer would show nothing).
        #[test]
        fn embedded_window_icon_decodes_to_expected_rgba() {
            let (rgba, width, height) =
                decode_icon_rgba(WINDOW_ICON_PNG).expect("embedded app-icon PNG decodes");
            assert_eq!((width, height), (512, 512), "app icon is the 512 px source");
            assert_eq!(
                rgba.len(),
                width as usize * height as usize * 4,
                "RGBA buffer is 4 bytes/pixel and non-empty"
            );
            // The whole point of the fallible loader: a valid embed yields Some.
            assert!(window_icon().is_some());
        }

        // A decode failure must fall back to no icon, not panic — the guarantee
        // that keeps a bad asset from taking the window down.
        #[test]
        fn garbage_png_yields_no_icon_without_panicking() {
            assert!(decode_icon_rgba(b"not a png").is_none());
        }

        #[test]
        fn windows_icon_contains_desktop_sizes() {
            assert_eq!(&WINDOWS_ICON[..4], &[0, 0, 1, 0]);
            let count = u16::from_le_bytes([WINDOWS_ICON[4], WINDOWS_ICON[5]]) as usize;
            let sizes: Vec<_> = WINDOWS_ICON[6..6 + count * 16]
                .as_chunks::<16>()
                .0
                .iter()
                .map(|entry| {
                    let width = if entry[0] == 0 { 256 } else { entry[0] as u16 };
                    let height = if entry[1] == 0 { 256 } else { entry[1] as u16 };
                    assert_eq!(width, height);
                    let length = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
                    let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
                    assert!(length > 0 && offset + length <= WINDOWS_ICON.len());
                    width
                })
                .collect();
            for size in [16, 32, 48, 256] {
                assert!(sizes.contains(&size), "missing {size} px Windows icon");
            }
        }
    }
}

// ===========================================================================
// Entry points
// ===========================================================================
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run()
}

/// The bundled demo board (committed and hash-checked by
/// scripts/check-demo-assets.sh, embedded at compile time). A layer that
/// fails to parse is skipped rather than crashing the demo, and the skip is a
/// warning naming the file and the error, so the diff never looks complete
/// when it is not (#449).
#[cfg(target_arch = "wasm32")]
fn board_from_files(
    dir: &include_dir::Dir,
) -> (
    etchy_core::Board,
    Option<etchy_core::GerberFormat>,
    Vec<String>,
) {
    let mut files: Vec<_> = dir.files().collect();
    files.sort_by_key(|f| f.path().to_path_buf());
    let mut builder = etchy_core::BoardBuilder::new();
    let mut skipped = Vec::new();
    for f in files {
        let name = f
            .path()
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Err(e) = builder.push(name.clone(), f.contents().to_vec()) {
            // The error already names the file and its layer kind.
            skipped.push(format!("layer skipped, it could not be read: {e}"));
        }
    }
    let (board, fmt, mut warnings) = builder.finish();
    warnings.append(&mut skipped);
    (board, fmt, warnings)
}

#[cfg(target_arch = "wasm32")]
fn demo_seed() -> (LoadedBoard, LoadedBoard, BoardDiff) {
    static OLD: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/assets/demo/old");
    static NEW: include_dir::Dir = include_dir::include_dir!("$CARGO_MANIFEST_DIR/assets/demo/new");
    let (ob, of, ow) = board_from_files(&OLD);
    let (nb, nf, nw) = board_from_files(&NEW);
    // Derive the demo labels through the same helper native uses (#177), from the
    // board's release layout, so web and native present the same old->new text.
    let old = LoadedBoard {
        kicad: None,
        label: derive_label(std::path::Path::new("Mad_RP2040/v0.0.0")),
        board: ob,
        fmt: of,
        warnings: ow,
        #[cfg(not(target_arch = "wasm32"))]
        native: None,
    };
    let new = LoadedBoard {
        kicad: None,
        label: derive_label(std::path::Path::new("Mad_RP2040/v0.0.1")),
        board: nb,
        fmt: nf,
        warnings: nw,
        #[cfg(not(target_arch = "wasm32"))]
        native: None,
    };
    let diff = diff_from_sources(&old, &new).expect("demo diff");
    (old, new, diff)
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;
    console_error_panic_hook::set_once();
    let web_options = eframe::WebOptions::default();
    wasm_bindgen_futures::spawn_local(async move {
        let canvas = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(WEB_CANVAS_ID))
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .expect("canvas element #the_canvas_id");
        // The bundled demo board is the public Mad_RP2040 (v0.0.0 -> v0.0.1), from
        // its GitHub release fab packs — label it accordingly. The creation closure
        // restores persisted settings from localStorage via `cc.storage` (#52).
        eframe::WebRunner::new()
            .start(
                canvas,
                web_options,
                Box::new(|cc| {
                    install_web_folder_drop_guard(cc.egui_ctx.clone());
                    let (old, new, diff) = demo_seed();
                    let (ol, nl) = (old.label.clone(), new.label.clone());
                    let mut app = ViewApp::from_cc(cc, diff, ol, nl);
                    // Seed the sources so "Open A/B" re-diffs against the demo side
                    // the user keeps (#120).
                    app.src_old = Some(LoadedSource::Board(old));
                    app.src_new = Some(LoadedSource::Board(new));
                    app.is_example = true;
                    Ok(Box::new(app))
                }),
            )
            .await
            .expect("failed to start eframe web runner");
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Overlay,
    /// The old revision alone (was "Before"; renamed to match the CLI + RevSide, #160).
    Old,
    /// The new revision alone (was "After").
    New,
    /// Side-by-side: old board left, new board right, one shared camera (G4).
    Split,
    /// Curtain wipe: one draggable divider, old board left of it, new board right,
    /// one shared camera (#61). Like Split but the boundary is user-movable.
    Swipe,
}

/// Which side panel the activity rail (Feature 1) has expanded. The rail drives
/// one docked panel at a time; `None` collapses it (rail-only, canvas full width).
/// Runtime-only — not persisted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PanelTab {
    Layers,
    /// Only for two KiCad boards.
    Objects,
    Export,
    Settings,
}

impl PanelTab {
    /// The rail's top-down panel tabs. Settings is NOT here — its gear is pinned
    /// to the rail's bottom (#199) but drives the same `toggle_panel` flow. Each
    /// tab has a full body: Layers (`layers_panel_ui`), Export
    /// (`export_panel_ui`), Settings (`settings_panel_ui`). Measure is NOT a tab
    /// (#211): its rail ruler icon is a plain tool toggle that opens no panel.
    const ALL: [PanelTab; 3] = [PanelTab::Layers, PanelTab::Objects, PanelTab::Export];

    fn label(self) -> &'static str {
        match self {
            PanelTab::Layers => "Layers",
            PanelTab::Objects => "Objects",
            PanelTab::Export => "Export",
            PanelTab::Settings => "Settings",
        }
    }
}

/// Which edge the activity rail (and the panel it drives) live on (Feature 8).
/// Flippable from Settings; persisted with a stable serde string repr (like
/// `Theme`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum RailSide {
    #[default]
    Left,
    Right,
}

/// Rail click semantics: clicking the active tab collapses the panel; clicking any
/// other tab switches to (and opens) it. Pure → unit-testable off-screen.
fn toggle_panel(current: Option<PanelTab>, clicked: PanelTab) -> Option<PanelTab> {
    if current == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
}

/// The file names an export writes, in order, for the Export tab's preview.
/// Mirrors [`ViewApp::build_export`]'s naming — an index-prefixed SVG per chosen
/// layer plus a board-wide `areas.csv` and, when the noise filter is active, an
/// `export-notes.txt` metadata file — so the panel can show the set without
/// generating the (expensive) SVG content. `layer_names` are the display names of
/// the layers that will be written, in export order. Pure → unit-testable. (#60)
fn export_file_names(layer_names: &[String], include_notes: bool) -> Vec<String> {
    let mut names: Vec<String> = layer_names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{i:02}-{n}.svg"))
        .collect();
    names.push("areas.csv".into());
    if include_notes {
        names.push("export-notes.txt".into());
    }
    names
}

struct ViewApp {
    diff: BoardDiff,
    old_label: String,
    new_label: String,
    order: Vec<usize>, // indices into diff.layers, changed-first
    selected: usize,   // active/highlighted layer; index into diff.layers
    /// Per-layer visibility, indexed the same as `diff.layers` (#58/#59). Several
    /// layers can be drawn at once; the `selected` one is highlighted and the rest
    /// are dimmed at draw time. Persisted via #52.
    visible_layers: Vec<bool>,
    /// New-revision area (mm²) per layer, cached at load so the sidebar %-change
    /// (#114) doesn't reshoelace every frame. Denominator for "how much changed".
    new_area_mm2: Vec<f64>,
    mode: Mode,
    /// One Gerber set on its own, not a diff (#466). The set lives in `src_new`
    /// with `src_old` empty and the canvas forced to `Mode::New`; diff-only
    /// controls are hidden or disabled. Loading an old revision beside it turns
    /// the view into a normal diff and clears this.
    single_set: bool,
    /// Opacity of the always-available base copper behind the diff (G3), 0..=1
    /// (#12/#6). 0 hides the base; the old off/faint/strong stops are 0.0/0.4/0.8.
    /// Driven by the slider at the top of the Layers panel.
    base_opacity: f32,
    /// User-configurable diff colors (G3, Altium-compare style). Default to the
    /// brand green/red; a "Settings" popover edits them.
    col_added: Color32,
    col_removed: Color32,
    /// Canvas (board background) colour (#53), kept per-theme so a dark board tuned
    /// in dark mode never leaks into light mode (#31). Resolved via `canvas_color()`;
    /// editable in the Settings window (active theme) and persisted (#52).
    canvas_dark: Color32,
    canvas_light: Color32,
    /// Grid colour (#53), per-theme for the same reason as the canvas (#31).
    grid_dark: Color32,
    grid_light: Color32,
    /// Per-layer base/context colour overrides, keyed by the layer's index in
    /// `diff.layers` (default = layer_type_color for that kind) (#21).
    base_overrides: Vec<(usize, Color32)>,
    /// The user's hotkey map (#201), edited in Settings > Hotkeys and persisted
    /// via #52. The dispatch in `fn ui` resolves its bindings every frame.
    keymap: Keymap,
    /// A Hotkeys rebind capture is armed for this action (#201): the next key
    /// press becomes its binding, Esc cancels. Runtime-only — never persisted.
    capture_action: Option<HotkeyAction>,
    /// Why the last capture was rejected (the binding is already taken) —
    /// shown under the Hotkeys grid; the capture stays armed for another try.
    capture_conflict: Option<String>,
    /// Set each frame the Hotkeys editor draws. A capture armed while the
    /// editor is off-screen (rail tab switched, panel collapsed) cancels
    /// instead of silently eating — and rebinding on — the next key press.
    hotkeys_drawn: bool,
    /// Focus 0..=1 (#224): how strongly the selected layer stands out — every
    /// other VISIBLE layer renders at `1 - focus` (base and diff alike). The
    /// slider at the top of the Layers panel drives it; persisted via #52.
    focus: f32,
    /// Rasterization DPI for schematic-PDF pairs (#223), set in Settings > Diff
    /// (150/200/300 chips). Changing it re-rasterizes a loaded PDF pair from the
    /// retained source bytes; a DPI that breaches the pixel caps fails loud into
    /// `load_error` and the setting reverts. Persisted via #52. The CLI default
    /// stays 150 (its --dpi flag covers it).
    pdf_dpi: f32,
    /// Min-area noise threshold in mm² (G9): diff regions smaller than this are
    /// dropped. 0 disables it. Always surfaced — the caption reports how many were
    /// hidden. Driven by a slider in the top bar.
    min_area_mm2: f64,
    /// Regions hidden by the threshold last frame, for the caption.
    last_hidden: usize,
    cam: Camera,
    change_cursor: usize,
    navigating_change: bool,
    /// Set for two KiCad boards.
    objects: Option<Box<objects::ObjectList>>,
    pending_change_frame: bool,
    /// Current theme (dark/light) and the one last applied to egui, so a change
    /// re-applies the visuals (the old code applied once and never updated).
    theme: Theme,
    applied_theme: Option<Theme>,
    /// Trust warning is expanded (G1b). Auto-hide is time-derived; this records
    /// only explicit user intent (chip click expands, overlay dismiss collapses).
    warning_expanded: bool,
    /// `ctx.input().time` when the warning was first shown / last re-expanded.
    warning_shown_at: Option<f64>,
    /// Index of the board-outline layer (Edge.Cuts/GKO), drawn faintly on every layer
    /// for orientation (G10); None if the board has no outline layer. It's a normal
    /// layer row now (#157) — its `visible_layers` bit drives the faint reference, so
    /// there's no separate `show_outline` control.
    outline: Option<usize>,
    /// World-space tessellation cache (G6): rebuilt only when the GeomKey changes,
    /// so pan/zoom/colour edits skip re-triangulation.
    cache: Option<TessCache>,
    /// Measure tool active (#22): canvas clicks drop ruler points instead of
    /// panning; Esc clears and exits.
    measure_mode: bool,
    /// The in-progress ruler buffer (#50): 0 or 1 world-space points. A second
    /// click completes the pair into `measurements` and empties this.
    measure_pts: Vec<[f64; 2]>,
    /// Completed measurements (#50): the running list the canvas draws as
    /// persistent rulers (#211 — no list UI; cleared by key, MEAS-4).
    /// Runtime-only and per-board — cleared on load.
    measurements: Vec<Measurement>,
    /// Unit the measure label is shown in (#50): mm / inch / mil.
    measure_unit: Unit,
    /// Grid overlay on (#51): faint world-spaced lines over the canvas.
    show_grid: bool,
    /// Grid spacing in mm (#51); the DragValue edits this.
    grid_mm: f64,
    /// Snap measure clicks to the nearest grid intersection (#51).
    snap_grid: bool,
    /// Always-on cursor crosshair + coordinate readout (#179), independent of
    /// measure mode. On by default; toggled in Settings › Measure (#211).
    show_crosshair: bool,
    /// Input scheme matching the user's ECAD tool (#54). MVP: controls which mouse
    /// button pans the canvas. Persisted via #52.
    input_preset: InputPreset,
    /// Swipe/curtain divider position, normalized 0..1 across the canvas width
    /// (#61). Clamped to [0, 1] on use, so it reaches both edges; persisted via #52.
    swipe_frac: f32,
    /// Transient: the swipe divider is being dragged (#61). Not persisted — it only
    /// holds the grab across frames so leaving the handle mid-drag keeps it.
    swipe_drag: bool,

    /// PDF mode (#63): the per-page raster diff shown instead of the board diff.
    /// `Some` exactly when the two loaded sources are PDFs; loading a Gerber pair
    /// resets it (and vice versa — `adopt_pdf` clears the board state).
    pdf: Option<PdfView>,
    /// Two schematics compared as circuits. Like `pdf`, it takes the place of
    /// the board diff, which is empty meanwhile.
    #[cfg(not(target_arch = "wasm32"))]
    circuit: Option<Box<circuitview::CircuitView>>,
    /// The `kicad-cli` to use, as typed in the settings. Empty means etchy looks
    /// for it. Kept on the web too, so one settings blob round-trips.
    kicad_path: String,
    /// The same for the Python that has altium_monkey.
    altium_python: String,
    /// The time of the current frame, for notes that go away by themselves.
    #[cfg(not(target_arch = "wasm32"))]
    clock: f64,
    /// Retained sources (#120) so either side can be reopened and re-diffed.
    /// `None` before a board is chosen (the opening window shows in that state).
    src_old: Option<LoadedSource>,
    src_new: Option<LoadedSource>,
    /// The last load/diff error, surfaced in the UI (fail-loud, never silent).
    load_error: Option<String>,
    /// What to load again if the user goes on in spite of unfilled zones.
    #[cfg(not(target_arch = "wasm32"))]
    open_anyway: Option<jobs::OpenAnyway>,
    /// The opening window's own state (#389); its slots are `src_old`/`src_new`.
    picker: opening::Picker,
    /// Pairs compared before, newest first (#389). Persisted; filled on native
    /// only, but kept on both surfaces so one settings blob round-trips.
    recent: Vec<opening::RecentPair>,
    /// A pack dropped on a full comparison, waiting to be told its side.
    pending_drop: Option<DroppedPack>,
    /// The saved layer choices, waiting for a board they belong to: the
    /// comparison now loads after the settings do.
    saved_view: Option<SavedView>,
    /// Loads on their own threads.
    #[cfg(not(target_arch = "wasm32"))]
    jobs: Vec<jobs::Job>,
    /// It was started with paths, so an error is also said in the terminal.
    #[cfg(not(target_arch = "wasm32"))]
    from_command_line: bool,
    /// The two releases on screen, if a zip is compared.
    #[cfg(not(target_arch = "wasm32"))]
    release: Option<releaseview::ReleaseView>,
    #[cfg(not(target_arch = "wasm32"))]
    release_box: Option<releaseview::ReleaseBox>,
    /// The Gerbers on screen, to find them again after a file change.
    #[cfg(not(target_arch = "wasm32"))]
    pick: Option<releaseview::Pick>,
    /// What was read for a comparison that waits for the user's choice.
    #[cfg(not(target_arch = "wasm32"))]
    held: (Option<jobs::Fetched>, Option<jobs::Fetched>),
    /// The viewer has set its window size this run.
    #[cfg(not(target_arch = "wasm32"))]
    window_sized: bool,
    /// The size the user last gave the viewer's window. Persisted.
    viewer_size: Option<[f32; 2]>,
    viewer_maximized: bool,
    /// The directory of the last board opened, so the next "Open" dialog starts
    /// there (revisions A and B usually live side by side) (#120 polish). Native
    /// only — the web file picker has no directory concept.
    #[cfg(not(target_arch = "wasm32"))]
    last_dir: Option<std::path::PathBuf>,
    /// Web only: async file-pick results land here and are drained each frame. The
    /// sender is cloned into each pick task; native uses a blocking dialog instead.
    #[cfg(target_arch = "wasm32")]
    file_tx: std::sync::mpsc::Sender<FilePick>,
    #[cfg(target_arch = "wasm32")]
    file_rx: std::sync::mpsc::Receiver<FilePick>,
    /// Web only: a drop's files arrive over several frames; they gather here
    /// until the whole drop is in (#453).
    #[cfg(target_arch = "wasm32")]
    drop_batch: dropbatch::DropBatch<egui::DroppedFile>,

    /// GPU base-transform (#106): the glow resources, present only when the
    /// `gpu-transform` feature is built and a GL context is available.
    #[cfg(feature = "gpu-transform")]
    gpu: Option<gpu::GpuMesh>,
    /// Runtime toggle for the GPU path; the CPU path is always the fallback.
    #[cfg(feature = "gpu-transform")]
    use_gpu: bool,
    /// Hash of the inputs that determine the uploaded GPU mesh (geometry, visible
    /// set, selection, colours). We re-upload only when it changes — never per pan
    /// frame, which is what makes the GPU path O(1) in triangle count.
    #[cfg(feature = "gpu-transform")]
    gpu_hash: Option<u64>,
    /// Whether the uploaded GPU base mesh has any triangles, so an empty upload
    /// (e.g. Overlay at 0% base opacity) doesn't suppress the "no geometry in this
    /// view" hint (#324).
    #[cfg(feature = "gpu-transform")]
    gpu_has_tris: bool,
    /// Transient status line from the last export (#60), shown by the Export
    /// control. Not persisted.
    export_msg: Option<String>,
    /// Which side panel the activity rail has expanded (Feature 1); `None` =
    /// rail-only (canvas full width). Runtime-only — not persisted.
    active_panel: Option<PanelTab>,
    /// The board on screen is the one that the web viewer starts with, and not the user's.
    #[cfg(any(target_arch = "wasm32", test))]
    is_example: bool,
    /// Whether the first frame in the browser has looked at the width of the window.
    #[cfg(target_arch = "wasm32")]
    is_width_seen: bool,
    /// The top-bar brand mark (#191): the real etchy icon, decoded from the
    /// embedded PNG and uploaded to a texture once — cached here, never per frame.
    brand_tex: Option<egui::TextureHandle>,
    /// Which edge the activity rail lives on (Feature 8); persisted via #52.
    rail_side: RailSide,
    /// Reload and re-diff when an opened input changes on disk (#423). On by
    /// default; toggled in Settings > Input and persisted. Native only in
    /// effect (the web viewer has nothing to watch), but kept on both
    /// surfaces so one settings blob round-trips everywhere.
    watch_inputs: bool,
    /// Where each side was loaded from on disk (#423), so a change there can
    /// be re-read. `None` for a side with no source or no files behind it.
    #[cfg(not(target_arch = "wasm32"))]
    origin_old: Option<SourceOrigin>,
    #[cfg(not(target_arch = "wasm32"))]
    origin_new: Option<SourceOrigin>,
    /// The state of each side's files just before the load read them (#423),
    /// waiting to become the next watcher's baseline. Taken at load time, not
    /// when the watcher starts a frame or more later, so a re-export landing
    /// in between still triggers a reload.
    #[cfg(not(target_arch = "wasm32"))]
    baseline_old: Option<watch::Snapshot>,
    #[cfg(not(target_arch = "wasm32"))]
    baseline_new: Option<watch::Snapshot>,
    /// The running watchers, one per side (#423). Rebuilt when the origins or
    /// the toggle change, or when a new load leaves a fresh baseline;
    /// dropping one stops its thread.
    #[cfg(not(target_arch = "wasm32"))]
    watch_old: Option<watch::FileWatcher>,
    #[cfg(not(target_arch = "wasm32"))]
    watch_new: Option<watch::FileWatcher>,
    /// "Reloaded after a file change" and when it was shown (#423), so a
    /// reload never changes the screen without saying so. Cleared after
    /// `RELOAD_NOTE_SECS`.
    #[cfg(not(target_arch = "wasm32"))]
    reload_note: Option<(String, f64)>,
}

/// How long the reload notice stays up (#423).
#[cfg(not(target_arch = "wasm32"))]
const RELOAD_NOTE_SECS: f64 = 4.0;

impl ViewApp {
    fn new(diff: BoardDiff, old_label: String, new_label: String) -> Self {
        #[cfg(target_arch = "wasm32")]
        let (file_tx_init, file_rx_init) = std::sync::mpsc::channel::<FilePick>();
        let mut order: Vec<usize> = (0..diff.layers.len()).collect();
        order.sort_by_key(|&i| !diff.layers[i].is_changed()); // changed first, stable
        let selected = order.first().copied().unwrap_or(0);
        let outline = pick_outline_index(diff.layers.len(), |i| diff.layers[i].kind);
        // Default visibility (#9/#10 perf): show the selected layer plus the board
        // outline on load; every other layer is opt-in via the checkboxes. Keeps the
        // common case fast on dense boards. `selected` is the most-changed layer
        // (changed-first order); the outline is on for orientation (#157).
        let visible_layers = default_visible(diff.layers.len(), selected, outline);
        let new_area_mm2 = layer_new_areas(&diff);
        Self {
            diff,
            old_label,
            new_label,
            order,
            selected,
            visible_layers,
            new_area_mm2,
            mode: Mode::Overlay,
            single_set: false,
            base_opacity: BASE_OPACITY_FAINT,
            col_added: C_ADDED,
            col_removed: C_REMOVED,
            canvas_dark: C_CANVAS,
            canvas_light: C_CANVAS_LIGHT,
            grid_dark: C_GRID_DEFAULT,
            grid_light: C_GRID_DEFAULT_LIGHT,
            base_overrides: Vec::new(),
            keymap: Keymap::default(),
            capture_action: None,
            capture_conflict: None,
            hotkeys_drawn: false,
            focus: FOCUS_DEFAULT,
            pdf_dpi: PDF_DPI_DEFAULT,
            min_area_mm2: MIN_AREA_MM2,
            last_hidden: 0,
            cam: Camera::default(),
            change_cursor: 0,
            navigating_change: false,
            objects: None,
            pending_change_frame: false,
            theme: Theme::Dark,
            applied_theme: None,
            warning_expanded: false,
            warning_shown_at: None,
            outline,
            cache: None,
            measure_mode: false,
            measure_pts: Vec::new(),
            measurements: Vec::new(),
            measure_unit: Unit::Mm,
            // Grid + snap + crosshair default ON (#179): the snapped-cursor crosshair
            // and coordinate readout are available all the time, not only in measure
            // mode.
            show_grid: true,
            grid_mm: 1.0,
            snap_grid: true,
            show_crosshair: true,
            input_preset: InputPreset::default(),
            swipe_frac: 0.5,
            swipe_drag: false,
            pdf: None,
            #[cfg(not(target_arch = "wasm32"))]
            circuit: None,
            kicad_path: String::new(),
            altium_python: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            clock: 0.0,
            src_old: None,
            src_new: None,
            load_error: None,
            #[cfg(not(target_arch = "wasm32"))]
            open_anyway: None,
            picker: opening::Picker::default(),
            recent: Vec::new(),
            pending_drop: None,
            saved_view: None,
            #[cfg(not(target_arch = "wasm32"))]
            jobs: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            from_command_line: false,
            #[cfg(not(target_arch = "wasm32"))]
            release: None,
            #[cfg(not(target_arch = "wasm32"))]
            release_box: None,
            #[cfg(not(target_arch = "wasm32"))]
            pick: None,
            #[cfg(not(target_arch = "wasm32"))]
            held: (None, None),
            #[cfg(not(target_arch = "wasm32"))]
            window_sized: false,
            viewer_size: None,
            viewer_maximized: false,
            #[cfg(not(target_arch = "wasm32"))]
            last_dir: None,
            #[cfg(target_arch = "wasm32")]
            file_tx: file_tx_init,
            #[cfg(target_arch = "wasm32")]
            file_rx: file_rx_init,
            #[cfg(target_arch = "wasm32")]
            drop_batch: dropbatch::DropBatch::default(),
            // The feature is opt-in (off in normal builds), so defaulting the
            // runtime toggle on inside a feature build is safe and lets the GPU
            // path be exercised; the checkbox still turns it off.
            #[cfg(feature = "gpu-transform")]
            gpu: None,
            #[cfg(feature = "gpu-transform")]
            use_gpu: true,
            #[cfg(feature = "gpu-transform")]
            gpu_hash: None,
            #[cfg(feature = "gpu-transform")]
            gpu_has_tris: false,
            export_msg: None,
            // The Layers panel is open by default, matching the old always-visible
            // left panel; the rail can collapse it.
            active_panel: Some(PanelTab::Layers),
            #[cfg(any(target_arch = "wasm32", test))]
            is_example: false,
            #[cfg(target_arch = "wasm32")]
            is_width_seen: false,
            brand_tex: None,
            rail_side: RailSide::default(),
            watch_inputs: true,
            #[cfg(not(target_arch = "wasm32"))]
            origin_old: None,
            #[cfg(not(target_arch = "wasm32"))]
            origin_new: None,
            #[cfg(not(target_arch = "wasm32"))]
            baseline_old: None,
            #[cfg(not(target_arch = "wasm32"))]
            baseline_new: None,
            #[cfg(not(target_arch = "wasm32"))]
            watch_old: None,
            #[cfg(not(target_arch = "wasm32"))]
            watch_new: None,
            #[cfg(not(target_arch = "wasm32"))]
            reload_note: None,
        }
    }

    /// Build the export file set (#60): per-layer SVGs (current layer, or all
    /// changed layers) plus the board-wide copper-area CSV.
    fn build_export(&self, all_layers: bool) -> Vec<exportio::ExportFile> {
        let mut files = Vec::new();
        let chosen: Vec<&LayerView> = if all_layers {
            self.diff
                .layers
                .iter()
                .filter(|l| l.status != LayerStatus::Unchanged)
                .collect()
        } else {
            self.diff.layers.get(self.selected).into_iter().collect()
        };
        // The export always includes EVERY diff region (the safe direction — an
        // export must never quietly drop a real change). The Overlay view hides
        // regions below the noise threshold, so when that filter is active, stamp a
        // note into each artifact making the view/export disagreement explainable
        // rather than silent (#245/#91).
        let note = export_filter_note(self.min_area_mm2);
        // Export with the diff colours the user is actually looking at, not the
        // hard-coded defaults — the file must agree with the screen, including the
        // colour-safe preset (#244).
        let added_hex = color_to_svg_hex(self.col_added);
        let removed_hex = color_to_svg_hex(self.col_removed);
        for (i, l) in chosen.iter().enumerate() {
            let mut svg = etchy_core::layer_svg_with_colors(l, &added_hex, &removed_hex);
            if let Some(note) = &note {
                // A leading XML comment is valid in the SVG prolog and ignored by
                // renderers, so the drawing is unchanged — only annotated.
                svg.insert_str(0, &format!("<!-- {note} -->\n"));
            }
            // Prefix with an index so two layers sharing a display name (e.g. two
            // "other" layers) don't clobber each other's file.
            files.push(exportio::ExportFile {
                name: format!("{i:02}-{}.svg", l.name()),
                content: svg.into_bytes(),
            });
        }
        let csv = etchy_core::board_areas_csv(&self.diff);
        files.push(exportio::ExportFile {
            name: "areas.csv".into(),
            content: csv.into_bytes(),
        });
        if let Some(note) = &note {
            // Keep areas.csv strictly tabular for standard CSV readers. Export
            // context belongs in a separate metadata artifact (#290).
            files.push(exportio::ExportFile {
                name: "export-notes.txt".into(),
                content: format!("{note}\n").into_bytes(),
            });
        }
        files
    }

    /// Where the native export folder is rooted (#222): next to the last opened
    /// input when known, so the output lands where the user is already looking.
    /// Web has no directory concept — downloads go wherever the browser puts them.
    fn export_dir_hint(&self) -> Option<std::path::PathBuf> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.last_dir.clone()
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// Run an export and stash the result message for the toast.
    fn do_export(&mut self, all_layers: bool) {
        let files = self.build_export(all_layers);
        self.export_msg = Some(
            match exportio::save(&files, self.export_dir_hint().as_deref()) {
                Ok(msg) => msg,
                Err(e) => format!("export failed: {e}"),
            },
        );
    }

    /// Trust-warning affordance (G1b): a fixed-height copper chip. While expanded
    /// it drops the full warning text as a floating overlay (so toggling never
    /// reflows the canvas); it auto-collapses to the chip after AUTO_HIDE_SECS, and
    /// clicking the chip re-expands. Always present when there are warnings — never
    /// silently gone.
    fn warnings_ui(&mut self, ui: &mut egui::Ui, now: f64) {
        if self.diff.report.warnings.is_empty() {
            return;
        }
        if self.warning_shown_at.is_none() {
            self.warning_shown_at = Some(now);
        }
        let phase = warning_phase(
            now,
            self.warning_shown_at,
            self.warning_expanded,
            AUTO_HIDE_SECS,
        );
        let n = self.diff.report.warnings.len();
        let label = match ui.ctx().content_rect().width() < NARROW_PX {
            true => n.to_string(),
            false => warning_label(n),
        };
        // No hover/active size change, so hovering the chip can't nudge the row.
        ui.visuals_mut().widgets.hovered.expansion = 0.0;
        ui.visuals_mut().widgets.active.expansion = 0.0;
        // Inline chip in the controls row. ASCII "[!]" marker — egui's default font
        // has no warning glyph (⚠ rendered as tofu). Click expands the overlay.
        let text = egui::RichText::new(format!("[!] {label}"));
        let chip = segmented_frame(ui, |ui| ui.button(text.strong().color(C_COPPER)))
            .on_hover_text(self.diff.report.warnings[0].as_str());
        if chip.clicked() {
            self.warning_expanded = true;
            self.warning_shown_at = Some(now);
        }
        if matches!(phase, WarningPhase::Expanded | WarningPhase::Counting) {
            let pos = chip.rect.left_bottom() + egui::vec2(0.0, 4.0);
            egui::Area::new(egui::Id::new("etchy-warning-overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ui.ctx(), |ui| {
                    egui::Frame::default()
                        .fill(chrome(self.theme).canvas)
                        .stroke(Stroke::new(1.0_f32, C_COPPER))
                        .inner_margin(8.0)
                        .corner_radius(4.0)
                        .show(ui, |ui| {
                            ui.set_max_width(560.0_f32.min(ui.ctx().content_rect().width() - 40.0));
                            for w in &self.diff.report.warnings {
                                ui.label(egui::RichText::new("warning:").strong().color(C_COPPER));
                                ui.label(egui::RichText::new(w).color(C_CREAM));
                            }
                            if ui.small_button("dismiss").clicked() {
                                self.warning_expanded = false;
                            }
                        });
                });
            if phase == WarningPhase::Counting {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
    }

    fn select(&mut self, idx: usize) {
        // Selection (highlight) is independent of visibility (#2): clicking a layer
        // name highlights it but does NOT tick it on — the per-row checkbox is the
        // only thing that toggles visibility. Split/Swipe force the selected layer
        // visible regardless, so a highlight is never blank there. Selecting a layer
        // does NOT move the camera (#4) — the view stays where the user left it.
        // Fit and explicit change navigation reframe.
        if self.selected != idx {
            self.change_cursor = 0;
            self.navigating_change = false;
            self.pending_change_frame = false;
        }
        self.selected = idx;
    }

    fn navigate_change(&mut self, idx: usize) {
        self.change_cursor = idx;
        self.navigating_change = true;
        self.pending_change_frame = true;
    }

    fn step_change(&mut self, delta: i32) {
        if self.pdf.is_some() {
            return;
        }
        let count = self
            .diff
            .report
            .layers
            .get(self.selected)
            .map_or(0, |l| l.regions.len());
        if let Some(next) =
            step_change_cursor(self.change_cursor, count, delta, self.navigating_change)
        {
            self.navigate_change(next);
        }
    }

    /// Move the selection `delta` steps through the displayed (changed-first)
    /// order — the keyboard equivalent of clicking the next/previous layer. In
    /// PDF mode the same keys step through the pages instead (#63).
    fn step_layer(&mut self, delta: i32) {
        if self.pdf.is_some() {
            let next = {
                let pv = self.pdf.as_ref().unwrap();
                step_in_order(&pv.order, pv.selected, delta)
            };
            self.select_pdf_page(next);
            return;
        }
        self.select(step_in_order(&self.order, self.selected, delta));
    }

    /// Select a PDF page. Unlike board layers — which share one physical world —
    /// each sheet is its own drawing at origin [0,0], so rulers measured on one
    /// page would render as stale, misleading annotations on another (#63
    /// review). Switching pages clears the measurements.
    fn select_pdf_page(&mut self, idx: usize) {
        if let Some(pv) = &mut self.pdf {
            if pv.selected != idx {
                pv.selected = idx;
                self.measurements.clear();
                self.measure_pts.clear();
            }
        }
    }
}

impl ViewApp {
    /// Build the app and restore any persisted settings from eframe storage (#52).
    /// The creation closure for both `run_native` and the web `WebRunner` routes
    /// through here so saved preferences apply identically on both surfaces.
    fn from_cc(
        cc: &eframe::CreationContext<'_>,
        diff: BoardDiff,
        old_label: String,
        new_label: String,
    ) -> Self {
        let mut app = Self::new(diff, old_label, new_label);
        if let Some(storage) = cc.storage {
            if let Some(settings) = eframe::get_value::<Settings>(storage, eframe::APP_KEY) {
                app.apply_settings(settings);
            }
        }
        #[cfg(feature = "gpu-transform")]
        {
            // Build the GL program once from eframe's glow context; None (e.g. no
            // GL) just leaves the CPU path in charge.
            app.gpu = cc
                .gl
                .as_ref()
                .and_then(|gl| gpu::GpuMesh::new(std::sync::Arc::clone(gl)));
        }
        app
    }

    /// Build the colour'd triangle list for the GPU path (#80): the BASE geometry
    /// only (`gpu_uploads_role`), with its colour baked per-vertex using the same
    /// colour logic as `transform_cache`. The diff (added/removed) and the outline
    /// stay on the CPU `transform_cache` path so they keep the per-frame LOD marker
    /// floor + noise cull — a sub-pixel real diff must surface as a marker, never
    /// silently vanish (the #156 class of miss; #243). Base is the dense/HDI bulk, so
    /// it carries the O(1) perf win. Colours are premultiplied (`Color32::to_array`)
    /// to match egui's blend.
    #[cfg(feature = "gpu-transform")]
    fn build_gpu_tris(&self, cache: &TessCache) -> Vec<gpu::ColorTri> {
        let canvas = self.canvas_color();
        let mut out = Vec::new();
        for item in &cache.items {
            if !gpu_uploads_role(item.role) {
                continue; // diff + outline stay on the CPU LOD path (#243)
            }
            let dim = layer_focus_alpha(item.layer_index, self.selected, self.focus);
            if dim == 0.0 {
                continue; // fully focus-dimmed — same skip as the CPU path (#224)
            }
            let mut color = match item.role {
                Role::Base => {
                    let base = if item.layer_index == NO_LAYER {
                        C_BASE
                    } else {
                        resolve_base_color(
                            item.layer_index,
                            self.diff.layers[item.layer_index].kind,
                            &self.base_overrides,
                            self.theme,
                        )
                    };
                    base_display_color(
                        base,
                        canvas,
                        effective_base_opacity(self.mode, self.base_opacity),
                    )
                }
                Role::Outline => C_OUTLINE_FAINT,
                Role::Added => self.col_added,
                Role::Removed => self.col_removed,
            };
            if dim < 1.0 {
                color = with_alpha(color, (color.a() as f32 / 255.0) * dim);
            }
            let [r, g, b, a] = color.to_array();
            let inv = 1.0 / 255.0;
            let c = [
                r as f32 * inv,
                g as f32 * inv,
                b as f32 * inv,
                a as f32 * inv,
            ];
            for &tri in &item.tris {
                out.push((tri, c));
            }
        }
        out
    }

    /// Hash of everything that affects the uploaded GPU mesh — geometry/visibility
    /// (the cache key), selection, base opacity, theme, and colours — so we re-upload
    /// only on a real change, never per pan frame. The GPU mesh is base-only (#243),
    /// so the noise threshold `min_area_mm2` is deliberately NOT hashed: it filters
    /// the diff, which lives on the CPU `transform_cache` path (re-run every frame),
    /// so the slider takes effect without re-uploading the base mesh.
    #[cfg(feature = "gpu-transform")]
    fn gpu_input_hash(&self, cache: &TessCache) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cache.key.visible.hash(&mut h);
        (cache.key.mode as u8).hash(&mut h);
        cache.key.base_on.hash(&mut h);
        cache.key.outline_effective.hash(&mut h);
        self.selected.hash(&mut h);
        self.base_opacity.to_bits().hash(&mut h);
        // The Focus dim is baked into the uploaded vertex colours (#224).
        self.focus.to_bits().hash(&mut h);
        (self.theme as u8).hash(&mut h);
        self.canvas_color().to_array().hash(&mut h);
        self.col_added.to_array().hash(&mut h);
        self.col_removed.to_array().hash(&mut h);
        for (i, c) in &self.base_overrides {
            i.hash(&mut h);
            c.to_array().hash(&mut h);
        }
        h.finish()
    }

    /// Snapshot the user-tunable state for persistence (#52).
    fn to_settings(&self) -> Settings {
        // Closed without opening a board: keep the choices saved for the last
        // one, not those of an empty view.
        let saved = self.saved_view.as_ref().filter(|_| self.picking());
        Settings {
            theme: self.theme,
            base_opacity: self.base_opacity,
            base_level: None, // legacy field is read-only; new configs store base_opacity
            focus: self.focus,
            pdf_dpi: self.pdf_dpi,
            base_overrides: match saved {
                Some(v) => v.base_overrides.clone(),
                None => self
                    .base_overrides
                    .iter()
                    .map(|(i, c)| (*i, color_to_rgba(*c)))
                    .collect(),
            },
            min_area_mm2: self.min_area_mm2,
            col_added: color_to_rgba(self.col_added),
            col_removed: color_to_rgba(self.col_removed),
            canvas_dark: color_to_rgba(self.canvas_dark),
            canvas_light: color_to_rgba(self.canvas_light),
            grid_dark: color_to_rgba(self.grid_dark),
            grid_light: color_to_rgba(self.grid_light),
            input_preset: self.input_preset,
            visible_layers: match saved {
                Some(v) => v.visible_layers.clone(),
                None => visible_indices(&self.visible_layers),
            },
            board_key: Some(match saved {
                Some(v) => v.board_key.clone(),
                None => board_key(&self.diff),
            }),
            swipe_frac: self.swipe_frac,
            rail_side: self.rail_side,
            keymap: self.keymap,
            watch_inputs: self.watch_inputs,
            kicad_path: self.kicad_path.clone(),
            altium_python: self.altium_python.clone(),
            recent: self.recent.clone(),
            viewer_size: self.viewer_size,
            viewer_maximized: self.viewer_maximized,
        }
    }

    /// Apply persisted settings onto a freshly-built app (#52). Diff geometry and
    /// the layer order are NOT touched — only view preferences.
    fn apply_settings(&mut self, s: Settings) {
        self.theme = s.theme;
        self.applied_theme = None; // force re-applying the egui visuals next frame
                                   // Migrate a pre-#12 off/faint/strong string if present; otherwise use the
                                   // stored continuous opacity (new configs never write the legacy field).
        self.base_opacity = match s.base_level.as_deref() {
            Some(level) => legacy_base_opacity(level),
            None => s.base_opacity.clamp(0.0, 1.0),
        };
        self.focus = s.focus.clamp(0.0, 1.0);
        // Any persisted DPI is honoured within sane raster bounds; the chips
        // only ever write PDF_DPI_CHOICES values.
        self.pdf_dpi = s.pdf_dpi.clamp(72.0, 600.0);
        // The per-index fields are only meaningful on the board they were saved
        // from (#327): a different stack gets the on-load defaults instead of
        // another board's indices landing on the wrong layers (or on none).
        let same_board = s.board_key.as_deref() == Some(board_key(&self.diff).as_str());
        // Nothing is open yet: hold them until a board is (#389).
        self.saved_view = match (&s.board_key, self.picking()) {
            (Some(key), true) if !same_board => Some(SavedView {
                board_key: key.clone(),
                visible_layers: s.visible_layers.clone(),
                base_overrides: s.base_overrides.clone(),
            }),
            _ => None,
        };
        if same_board {
            self.base_overrides = s
                .base_overrides
                .into_iter()
                .map(|(i, c)| (i, rgba_to_color(c)))
                .collect();
        } else {
            self.base_overrides.clear();
        }
        self.min_area_mm2 = s.min_area_mm2;
        self.col_added = rgba_to_color(s.col_added);
        self.col_removed = rgba_to_color(s.col_removed);
        self.canvas_dark = rgba_to_color(s.canvas_dark);
        self.canvas_light = rgba_to_color(s.canvas_light);
        self.grid_dark = rgba_to_color(s.grid_dark);
        self.grid_light = rgba_to_color(s.grid_light);
        self.input_preset = s.input_preset;
        // Restore the visible set (#58/#59) over the current layer count, dropping
        // stale indices. An empty saved set keeps the on-load default, and so does
        // a set saved on a different board (#327).
        if same_board && !s.visible_layers.is_empty() {
            // Selection is separate from visibility (#224): the restored eye
            // state is honoured as-is, even if it hides the selected layer.
            self.visible_layers = restore_visibility(&s.visible_layers, self.visible_layers.len());
        } else if !same_board {
            self.visible_layers =
                default_visible(self.diff.layers.len(), self.selected, self.outline);
        }
        self.swipe_frac = clamp_swipe_frac(s.swipe_frac);
        self.rail_side = s.rail_side;
        self.keymap = s.keymap;
        self.watch_inputs = s.watch_inputs;
        self.kicad_path = s.kicad_path;
        self.altium_python = s.altium_python;
        self.recent = s.recent;
        self.recent.truncate(opening::RECENT_MAX);
        self.viewer_size = s.viewer_size;
        self.viewer_maximized = s.viewer_maximized;
    }

    /// Put the saved layer choices onto the first board opened, if it is the one
    /// they were made on (#327).
    #[cfg(not(target_arch = "wasm32"))]
    fn restore_saved_view(&mut self) {
        if self.diff.layers.is_empty() {
            return;
        }
        let Some(v) = self.saved_view.take() else {
            return;
        };
        if v.board_key != board_key(&self.diff) {
            return;
        }
        self.base_overrides = v
            .base_overrides
            .iter()
            .map(|(i, c)| (*i, rgba_to_color(*c)))
            .collect();
        if !v.visible_layers.is_empty() {
            self.visible_layers = restore_visibility(&v.visible_layers, self.visible_layers.len());
        }
    }
}

impl ViewApp {
    /// Replace the shown diff with a freshly loaded one, resetting board-derived
    /// state (layer order/selection/visibility, outline, caches, camera) while
    /// keeping user preferences (theme, colours, presets). The camera re-fits next
    /// frame (#120).
    fn adopt_diff(&mut self, diff: BoardDiff, old_label: String, new_label: String) {
        let mut order: Vec<usize> = (0..diff.layers.len()).collect();
        order.sort_by_key(|&i| !diff.layers[i].is_changed());
        let selected = order.first().copied().unwrap_or(0);
        let outline = pick_outline_index(diff.layers.len(), |i| diff.layers[i].kind);
        let visible_layers = default_visible(diff.layers.len(), selected, outline);
        self.diff = diff;
        self.old_label = old_label;
        self.new_label = new_label;
        self.order = order;
        self.selected = selected;
        self.change_cursor = 0;
        self.navigating_change = false;
        self.pending_change_frame = false;
        self.outline = outline;
        self.visible_layers = visible_layers;
        self.new_area_mm2 = layer_new_areas(&self.diff);
        self.base_overrides.clear(); // indices are per-board
        self.cache = None;
        self.cam = Camera::default(); // fitted=false → auto-fit next frame
        self.measure_pts.clear();
        self.measurements.clear(); // world coords are per-board
        self.warning_shown_at = None;
        self.warning_expanded = false;
        self.load_error = None;
        // Any board or PDF diff leaves the single-set view (#466) and returns
        // the canvas to the overlay it opens on.
        if self.single_set {
            self.single_set = false;
            self.mode = Mode::Overlay;
        }
        // A board load leaves PDF mode (#63): the page rasters/textures are
        // per-pair state and must never linger behind a board diff.
        self.pdf = None;
        self.objects = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.circuit = None;
            self.release = None;
            self.release_box = None;
            self.held = (None, None);
            self.pick = None;
        }
        #[cfg(feature = "gpu-transform")]
        {
            self.gpu_hash = None;
            self.gpu_has_tris = false;
        }
    }

    fn adopt_board(
        &mut self,
        diff: BoardDiff,
        list: Option<Box<objects::ObjectList>>,
        old_label: String,
        new_label: String,
    ) {
        self.adopt_diff(diff, old_label, new_label);
        self.objects = list;
    }

    /// Enter PDF mode (#63): the same full reset as `adopt_diff` (camera,
    /// measurements, caches, board state — via an empty board diff), then the
    /// page view takes over the canvas and panels.
    fn adopt_pdf(&mut self, view: PdfView, old_label: String, new_label: String) {
        self.adopt_diff(empty_diff(), old_label, new_label);
        self.set_pdf_view(view);
    }

    /// Install a PDF view. A view rendered below the chosen DPI (#223) puts its
    /// note in the trust-warning chip, so the lower resolution is never silent.
    fn set_pdf_view(&mut self, view: PdfView) {
        if let Some(note) = &view.dpi_note {
            self.diff.report.warnings.push(note.clone());
        }
        self.pdf = Some(view);
    }

    /// Show two schematics as a list of circuit changes: the same full reset as
    /// `adopt_diff`. Warnings about either side go in the warnings chip as well.
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_circuit(
        &mut self,
        view: Box<circuitview::CircuitView>,
        old_label: String,
        new_label: String,
    ) {
        self.adopt_diff(empty_diff(), old_label, new_label);
        for (side, info) in [("old", &view.report.old), ("new", &view.report.new)] {
            for warning in etchy_circuit::grouped(&info.warnings) {
                let warning = etchy_circuit::clean(&warning);
                self.diff
                    .report
                    .warnings
                    .push(format!("{side} revision: {warning}"));
            }
        }
        self.circuit = Some(view);
        self.measure_mode = false;
    }

    /// What the changes on screen may lack for KiCad boards, in short and in full: the saved
    /// copper of a zone is out of date, or was not checked.
    #[cfg(not(target_arch = "wasm32"))]
    fn beside_result(&self) -> Vec<(&'static str, &'static str)> {
        use etchy_convert::{FillCheck, STALE_RESULT, UNCHECKED_RESULT};
        let sides = [&self.src_old, &self.src_new].into_iter().flatten();
        let fills = sides.filter_map(|s| match s {
            LoadedSource::Board(b) => b.native.as_ref().map(|n| &n.fill),
            _ => None,
        });
        let fills: Vec<&FillCheck> = fills.collect();
        let mut said = Vec::new();
        if fills.iter().any(|f| matches!(f, FillCheck::Stale(_))) {
            said.push(("[!] copper fill out of date", STALE_RESULT));
        }
        if fills.iter().any(|f| matches!(f, FillCheck::Unchecked(_))) {
            said.push(("[!] copper fill not checked", UNCHECKED_RESULT));
        }
        said
    }

    /// A list of circuit changes is on screen, so there is no canvas.
    fn circuit_shown(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.circuit.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Show one set on its own (#466): the same full reset as `adopt_diff`,
    /// then the single-set state.
    fn adopt_single(&mut self, view: BoardDiff, src: LoadedSource) {
        let label = src.label().to_string();
        self.adopt_diff(view, label.clone(), label);
        self.enter_single(src);
    }

    /// Mark the shown view as one set, not a diff (#466): the set is the new
    /// side, there is no old side, and the canvas draws it as the New view —
    /// full-opacity copper with no added/removed colouring.
    fn enter_single(&mut self, src: LoadedSource) {
        self.src_old = None;
        self.src_new = Some(src);
        self.single_set = true;
        self.mode = Mode::New;
        self.navigating_change = false;
    }

    /// The loaded source to show alone from the opening window (#466), when
    /// exactly one side holds a Gerber set and the other is empty.
    fn lone_board_source(&self) -> Option<&LoadedSource> {
        match (&self.src_old, &self.src_new) {
            (Some(s @ LoadedSource::Board(_)), None) | (None, Some(s @ LoadedSource::Board(_))) => {
                Some(s)
            }
            #[cfg(not(target_arch = "wasm32"))]
            (Some(s @ LoadedSource::Release(_)), None)
            | (None, Some(s @ LoadedSource::Release(_))) => Some(s),
            _ => None,
        }
    }

    /// Open the one loaded set on its own (#466). A failure fails loud and
    /// leaves the loaded side where it was.
    fn view_alone(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let pick = self.pick.take();
        let Some(src) = self.lone_board_source() else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let found = match jobs::single_of(src, pick.as_ref()) {
            Ok(Err(view)) => {
                self.release_box = Some(releaseview::ReleaseBox {
                    why: releaseview::BoxFor::Ask,
                    view: *view,
                    reload: false,
                });
                return;
            }
            Ok(Ok(view)) => Ok(view),
            Err(e) => Err(e),
        };
        #[cfg(target_arch = "wasm32")]
        let found = single_from_source(src);
        match found {
            Ok(view) => {
                // The set becomes the new side; its origin, pending baseline
                // and running watcher move with it, so the reload watcher
                // (#423) keeps covering it without losing its baseline.
                #[cfg(not(target_arch = "wasm32"))]
                if self.src_old.is_some() {
                    self.origin_new = self.origin_old.take();
                    self.baseline_new = self.baseline_old.take();
                    self.watch_new = self.watch_old.take();
                } else {
                    self.origin_old = None;
                    self.baseline_old = None;
                    self.watch_old = None;
                }
                let src = self.src_old.take().or_else(|| self.src_new.take());
                if let Some(src) = src {
                    self.adopt_single(view, src);
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.pick = pick;
                    }
                }
            }
            Err(e) => self.load_error = Some(format!("{e:#}")),
        }
    }

    /// Store a freshly loaded source on one side and re-diff if both sides are set.
    ///
    /// A failed re-diff (#330) restores the side's previous source: the diff,
    /// labels, layer list and export on screen still describe the previous
    /// pair, so the stored sources must too. The error stays visible; the
    /// rejected file is dropped rather than silently kept for the next load.
    #[cfg(any(target_arch = "wasm32", test))]
    fn set_side(&mut self, side: RevSide, loaded: LoadedSource) {
        let slot = match side {
            RevSide::Old => &mut self.src_old,
            RevSide::New => &mut self.src_new,
        };
        let prev = slot.replace(loaded);
        self.load_error = None;
        self.rebuild_diff();
        if self.load_error.is_some() {
            match side {
                RevSide::Old => self.src_old = prev,
                RevSide::New => self.src_new = prev,
            }
        }
    }

    /// Place what a drop or pick resolved to (#325): one source goes to `side`;
    /// a pair fills old and new together and re-diffs once.
    #[cfg(any(target_arch = "wasm32", test))]
    fn adopt_sources(&mut self, side: RevSide, sources: DroppedSources) {
        match sources {
            DroppedSources::One(src) => self.set_side(side, src),
            DroppedSources::Pair { old, new } => {
                // Restore the old side too if the pair fails to diff (#330), so
                // the stored sources keep describing what is on screen.
                let prev_old = self.src_old.replace(old);
                self.set_side(RevSide::New, new);
                if self.load_error.is_some() {
                    self.src_old = prev_old;
                }
            }
        }
    }

    /// Web: put loaded sources where they belong. The picker only holds them;
    /// on a full comparison a single pack with no `side` waits to be asked about.
    #[cfg(any(target_arch = "wasm32", test))]
    fn place_sources(&mut self, side: Option<RevSide>, sources: DroppedSources) {
        self.load_error = None;
        // A file of the user's own is never compared with the example.
        if self.is_example && matches!(sources, DroppedSources::One(_)) {
            self.leave_example();
        }
        if self.picking() {
            match sources {
                DroppedSources::One(src) => {
                    match side.unwrap_or_else(|| self.picker_slot()) {
                        RevSide::Old => self.src_old = Some(src),
                        RevSide::New => self.src_new = Some(src),
                    }
                    self.picker.target = None;
                }
                DroppedSources::Pair { old, new } => {
                    self.src_old = Some(old);
                    self.src_new = Some(new);
                }
            }
            return;
        }
        match (side.or_else(|| self.drop_side()), sources) {
            (None, DroppedSources::One(src)) => {
                #[cfg(target_arch = "wasm32")]
                {
                    self.pending_drop = Some(src);
                }
                // The desktop viewer asks before it reads the file, and only tests come here.
                #[cfg(not(target_arch = "wasm32"))]
                drop(src);
            }
            (side, sources) => {
                self.adopt_sources(side.unwrap_or(RevSide::Old), sources);
                self.is_example &= self.load_error.is_some();
            }
        }
    }

    /// Web: from the example to the start window, with a place for each side.
    #[cfg(any(target_arch = "wasm32", test))]
    fn leave_example(&mut self) {
        self.is_example = false;
        self.src_old = None;
        self.src_new = None;
        self.adopt_diff(empty_diff(), String::new(), String::new());
    }

    /// Web: says that the board on screen is an example, and how to go on.
    #[cfg(target_arch = "wasm32")]
    fn example_ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("example").show_inside(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(C_COPPER, "This is an example.");
                let own = egui::RichText::new("Compare your own")
                    .color(C_CANVAS)
                    .strong();
                if ui.add(egui::Button::new(own).fill(C_COPPER)).clicked() {
                    self.leave_example();
                }
                if ui.ctx().content_rect().width() >= NARROW_PX {
                    ui.label("or drop both files anywhere");
                }
            });
            ui.add_space(2.0);
        });
    }

    /// Web: compare the picker's two sides. There are no threads here.
    #[cfg(target_arch = "wasm32")]
    fn compare(&mut self, _ctx: &egui::Context) {
        self.load_error = None;
        self.rebuild_diff();
    }

    /// Web: swap old and new and compare again.
    #[cfg(target_arch = "wasm32")]
    fn swap_shown(&mut self, _ctx: &egui::Context) {
        self.swap_slots();
        self.load_error = None;
        self.rebuild_diff();
        if self.load_error.is_some() {
            self.swap_slots();
        }
    }

    /// Recompute the comparison from the two sources, if both are present; in
    /// the single-set view (#466) the one set is rebuilt on its own.
    fn rebuild_diff(&mut self) {
        if self.single_set && self.src_old.is_none() {
            let Some(src) = self.src_new.as_ref() else {
                return;
            };
            match single_from_source(src) {
                Ok(view) => {
                    if let Some(src) = self.src_new.take() {
                        self.adopt_single(view, src);
                    }
                }
                Err(e) => self.load_error = Some(format!("{e:#}")),
            }
            return;
        }
        let (Some(o), Some(n)) = (self.src_old.as_ref(), self.src_new.as_ref()) else {
            return;
        };
        let (ol, nl) = (o.label().to_string(), n.label().to_string());
        let computed = compute_diff(
            o,
            n,
            self.pdf_dpi,
            #[cfg(not(target_arch = "wasm32"))]
            self.pick.as_ref(),
        );
        match computed {
            Ok(ComputedDiff::Board(diff, list)) => self.adopt_board(diff, list, ol, nl),
            Ok(ComputedDiff::Pdf(view)) => self.adopt_pdf(view, ol, nl),
            #[cfg(not(target_arch = "wasm32"))]
            Ok(ComputedDiff::Circuit(view)) => self.adopt_circuit(view, ol, nl),
            #[cfg(not(target_arch = "wasm32"))]
            Ok(ComputedDiff::Release(view, diff)) => self.adopt_release(*view, diff, ol, nl),
            Err(e) => self.load_error = Some(format!("{e:#}")),
        }
    }

    /// Change the PDF rasterization DPI (#223). With a PDF pair loaded, the pair
    /// is re-rasterized from the retained source bytes at the new DPI. A DPI
    /// that breaches the pixel caps renders at the highest DPI that fits, with
    /// a warning; the setting keeps the chosen DPI for the next pair. Only a
    /// pair that fits at no usable DPI fails loud (`load_error`) and reverts,
    /// leaving the previous view on screen. Without a PDF pair the setting
    /// simply takes effect on the next load.
    ///
    /// A successful re-render keeps the page, camera and rulers the user had.
    /// The canvas world is nm (raster pixels map through each view's own DPI),
    /// so the same camera frames the same part of the sheet at any DPI: raising
    /// the DPI on a zoomed-in page sharpens it in place instead of jumping back
    /// to the first changed page, zoomed out.
    fn set_pdf_dpi(&mut self, dpi: f32) {
        let prev = self.pdf_dpi;
        if dpi == prev {
            return;
        }
        self.pdf_dpi = dpi;
        let pdf_pair = matches!(
            (&self.src_old, &self.src_new),
            (Some(LoadedSource::Pdf(_)), Some(LoadedSource::Pdf(_)))
        );
        if pdf_pair {
            let kept = self.pdf_view_state();
            self.load_error = None;
            self.rebuild_diff();
            if self.load_error.is_some() {
                // Fail loud AND revert: the error stays visible, the setting
                // goes back to the DPI the on-screen view was built at.
                self.pdf_dpi = prev;
            } else if let Some(kept) = kept {
                self.restore_pdf_view_state(kept);
            }
        }
    }

    /// The selected page (by its old/new page numbers) with the camera and
    /// rulers on it, copied before a PDF re-render (#223).
    fn pdf_view_state(&self) -> Option<PdfViewState> {
        let pv = self.pdf.as_ref()?;
        let row = pv.rows.get(pv.selected)?;
        Some(PdfViewState {
            pages: (row.old_page, row.new_page),
            cam: self.cam.clone(),
            measurements: self.measurements.clone(),
            measure_pts: self.measure_pts.clone(),
        })
    }

    /// Put back what [`Self::pdf_view_state`] copied, when the same page is
    /// in the re-rendered view. If it is not, the fresh view stays as built
    /// (first changed page, refit next frame).
    fn restore_pdf_view_state(&mut self, kept: PdfViewState) {
        let Some(pv) = self.pdf.as_mut() else {
            return;
        };
        let Some(idx) = pv
            .rows
            .iter()
            .position(|r| (r.old_page, r.new_page) == kept.pages)
        else {
            return;
        };
        pv.selected = idx;
        self.cam = kept.cam;
        self.measurements = kept.measurements;
        self.measure_pts = kept.measure_pts;
    }

    /// Drain any completed async file picks (web) into the diff.
    #[cfg(target_arch = "wasm32")]
    fn poll_file_picks(&mut self) {
        while let Ok(pick) = self.file_rx.try_recv() {
            match pick.result {
                Ok(loaded) => self.place_sources(Some(pick.side), loaded),
                Err(e) => self.load_error = Some(format!("{e:#}")),
            }
        }
    }

    /// Native: browse for `side`. System dialogs pick either files or folders,
    /// never both, so this one picks a file: a `.zip`, a `.pdf`, or any file of
    /// a Gerber folder, which opens the whole folder.
    #[cfg(not(target_arch = "wasm32"))]
    fn browse(&mut self, side: RevSide, ctx: &egui::Context) {
        let title = format!("Open {} revision: {}", side.word(), opening::BROWSE_HINT);
        let mut dialog = rfd::FileDialog::new().set_title(title);
        if let Some(d) = &self.last_dir {
            dialog = dialog.set_directory(d);
        }
        if let Some(file) = dialog.pick_file() {
            let path = opening::picked_input(&file);
            self.load_side(side, SourceOrigin::Path(path), ctx);
        }
    }

    /// Record where a side now comes from (#423), after it loaded cleanly,
    /// with the snapshot of its files taken just before they were read.
    #[cfg(not(target_arch = "wasm32"))]
    fn set_origin(&mut self, side: RevSide, origin: SourceOrigin, baseline: watch::Snapshot) {
        match side {
            RevSide::Old => {
                self.origin_old = Some(origin);
                self.baseline_old = Some(baseline);
            }
            RevSide::New => {
                self.origin_new = Some(origin);
                self.baseline_new = Some(baseline);
            }
        }
    }

    /// Start, stop or replace the per-side watchers (#423) so they cover
    /// exactly the loaded sides' origins while the setting is on. A load
    /// leaves a fresh baseline, which always starts a new watcher from it.
    /// Cheap when nothing changed: it only compares path lists.
    #[cfg(not(target_arch = "wasm32"))]
    fn sync_watchers(&mut self, ctx: &egui::Context) {
        fn want(
            on: bool,
            loaded: &Option<LoadedSource>,
            origin: &Option<SourceOrigin>,
        ) -> Option<Vec<std::path::PathBuf>> {
            match (on, loaded) {
                // Every sheet that was read, in whatever folder it is.
                (true, Some(LoadedSource::Schematic(s))) => Some(s.schematic.files.clone()),
                (true, Some(LoadedSource::Board(b))) if b.native.is_some() => {
                    origin.as_ref().map(SourceOrigin::files)
                }
                (true, Some(_)) => origin.as_ref().map(SourceOrigin::roots),
                _ => None,
            }
        }
        fn sync(
            slot: &mut Option<watch::FileWatcher>,
            roots: Option<Vec<std::path::PathBuf>>,
            baseline: &mut Option<watch::Snapshot>,
            ctx: &egui::Context,
        ) {
            let Some(r) = roots else {
                // Off or unloaded: stop. A pending baseline stays, so turning
                // the setting back on still compares against the load.
                *slot = None;
                return;
            };
            let same = slot.as_ref().is_some_and(|w| w.roots() == r.as_slice());
            if same && baseline.is_none() {
                return;
            }
            // Without a load-time snapshot (none was recorded) the best
            // available baseline is the state right now.
            let base = baseline.take().unwrap_or_else(|| watch::take(&r));
            let ctx = ctx.clone();
            *slot = Some(watch::FileWatcher::spawn(r, base, move || {
                ctx.request_repaint()
            }));
        }
        let old = want(self.watch_inputs, &self.src_old, &self.origin_old);
        let new = want(self.watch_inputs, &self.src_new, &self.origin_new);
        sync(&mut self.watch_old, old, &mut self.baseline_old, ctx);
        sync(&mut self.watch_new, new, &mut self.baseline_new, ctx);
    }

    /// Once per frame (#423): keep the watchers in step, and reload any side
    /// whose files changed and then settled.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_watchers(&mut self, ctx: &egui::Context, now: f64) {
        self.sync_watchers(ctx);
        let old = self.watch_old.as_ref().is_some_and(|w| w.take_change());
        let new = self.watch_new.as_ref().is_some_and(|w| w.take_change());
        if old || new {
            // The design tool takes a second or more, so this one can't run here.
            let slow = [&self.src_old, &self.src_new];
            if slow.iter().any(|s| match s {
                // A zip can have hundreds of megabytes.
                Some(LoadedSource::Schematic(_) | LoadedSource::Release(_)) => true,
                Some(LoadedSource::Board(b)) => b.native.is_some(),
                _ => false,
            }) {
                self.reload_in_background(old, new, ctx);
            } else {
                self.reload_sides(old, new, now);
            }
        }
        if let Some((_, at)) = self.reload_note {
            if now - at >= RELOAD_NOTE_SECS {
                self.reload_note = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                    RELOAD_NOTE_SECS - (now - at),
                ));
            }
        }
    }

    /// Re-read the changed sides from disk and re-diff (#423), keeping the
    /// camera, selection, visibility and rulers when the layer stack is the
    /// same. Any failure, reading or diffing, leaves the previous result and
    /// sources on screen with the error in the banner (the #330 path).
    #[cfg(not(target_arch = "wasm32"))]
    fn reload_sides(&mut self, old: bool, new: bool, now: f64) {
        fn read(want: bool, origin: &Option<SourceOrigin>) -> anyhow::Result<Option<LoadedSource>> {
            match (want, origin) {
                (true, Some(o)) => o.reload(&ReadHow::default()).map(Some),
                _ => Ok(None),
            }
        }
        let fresh = read(old, &self.origin_old).and_then(|o| Ok((o, read(new, &self.origin_new)?)));
        let (fresh_old, fresh_new) = match fresh {
            Ok(pair) => pair,
            Err(e) => {
                self.load_error = Some(format!(
                    "reload after a file change: {e:#} (the previous result is still shown)"
                ));
                return;
            }
        };
        if fresh_old.is_none() && fresh_new.is_none() {
            return;
        }
        if self.picking() {
            // Held in the picker: swap in the new contents, compare nothing.
            let mut names = Vec::new();
            for (slot, fresh) in [
                (&mut self.src_old, fresh_old),
                (&mut self.src_new, fresh_new),
            ] {
                if let Some(src) = fresh {
                    names.push(src.label().to_string());
                    *slot = Some(src);
                }
            }
            self.load_error = None;
            self.reload_note = Some((
                format!("reloaded {} after a file change", names.join(" and ")),
                now,
            ));
            return;
        }
        let kept = self.keep_view();
        let prev_old = fresh_old.map(|s| self.src_old.replace(s));
        let prev_new = fresh_new.map(|s| self.src_new.replace(s));
        self.load_error = None;
        self.rebuild_diff();
        if let Some(e) = self.load_error.take() {
            if let Some(p) = prev_old {
                self.src_old = p;
            }
            if let Some(p) = prev_new {
                self.src_new = p;
            }
            self.load_error = Some(format!(
                "reload after a file change: {e} (the previous result is still shown)"
            ));
            return;
        }
        let same_view = self.restore_view(kept);
        let mut labels = Vec::new();
        if prev_old.is_some() {
            labels.push(self.old_label.clone());
        }
        if prev_new.is_some() {
            labels.push(self.new_label.clone());
        }
        let tail = if same_view {
            ""
        } else {
            "; the layers changed, so the view was reset"
        };
        self.reload_note = Some((
            format!(
                "reloaded {} after a file change{tail}",
                labels.join(" and ")
            ),
            now,
        ));
    }

    /// Browse for a side: the system file dialog on native, the browser's on web.
    fn open_primary(&mut self, side: RevSide, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        self.browse(side, ctx);
        #[cfg(target_arch = "wasm32")]
        self.pick_files_web(side, ctx);
    }

    /// Handle files dropped onto the window. Two packs fill both sides; one goes
    /// to the picker's highlighted slot, or in the viewer to the empty side. On
    /// a full comparison the user is asked, so a side is never replaced unasked.
    #[cfg(not(target_arch = "wasm32"))]
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if paths.is_empty() {
            return;
        }
        self.pending_drop = None;
        match drop_origins(&paths) {
            DroppedOrigins::Pair { old, new } => self.load_both(old, new, ctx),
            DroppedOrigins::One(origin) => match self.drop_side() {
                Some(side) => self.load_side(side, origin, ctx),
                None => self.pending_drop = Some(origin),
            },
        }
    }

    /// Web: eframe reads each dropped file in its own task, so one drop's files
    /// can arrive over several frames (#453). Gather them until the whole drop
    /// is in, then load them as one set.
    #[cfg(target_arch = "wasm32")]
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        use dropbatch::DropPoll;
        let now = ctx.input(|i| i.time);
        let count = WEB_DROP_FILE_COUNT.swap(0, std::sync::atomic::Ordering::Relaxed);
        self.drop_batch.on_drop(count, now);
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        self.drop_batch.on_files(dropped, now);
        match self.drop_batch.poll(now) {
            DropPoll::Idle => {}
            DropPoll::Waiting => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            DropPoll::Ready(files) => {
                self.load_dropped(files);
            }
            DropPoll::Incomplete { got, expected } => {
                self.load_error = Some(dropbatch::incomplete_message(got, expected));
            }
        }
    }

    /// The side a single drop loads into, or `None` to ask: both sides of the
    /// comparison on screen are taken.
    fn drop_side(&self) -> Option<RevSide> {
        if self.picking() {
            Some(self.picker_slot())
        } else if self.src_old.is_none() {
            Some(RevSide::Old)
        } else if self.src_new.is_none() {
            Some(RevSide::New)
        } else {
            None
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn load_dropped(&mut self, files: Vec<egui::DroppedFile>) {
        // Web drops carry bytes; the shared classifier routes a `.zip` (or a
        // pair of them, #325), a schematic `.pdf` (#63), or loose Gerber layers.
        let had_entries = !files.is_empty();
        let byte_files: Vec<(String, Vec<u8>)> = files
            .into_iter()
            .filter_map(|f| f.bytes.map(|b| (basename(&f.name), b.to_vec())))
            .collect();
        if byte_files.is_empty() {
            // Entries with no bytes are what a browser gives for a folder; say
            // so rather than doing nothing (#331). The drop listener normally
            // catches a folder first; this is the fallback.
            if had_entries {
                self.load_error = Some(WEB_FOLDER_DROP_ERROR.to_string());
            }
            return;
        }
        match files_to_sources(byte_files) {
            Ok(sources) => {
                self.pending_drop = None;
                self.place_sources(None, sources);
            }
            Err(e) => self.load_error = Some(format!("{e:#}")),
        }
    }

    /// Web: open the browser file picker for `side` (multiple Gerbers, one
    /// `.zip`, or one schematic `.pdf` — #63); the result comes back over the
    /// channel and is drained next frame.
    #[cfg(target_arch = "wasm32")]
    fn pick_files_web(&mut self, side: RevSide, ctx: &egui::Context) {
        let tx = self.file_tx.clone();
        let ctx = ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let Some(handles) = rfd::AsyncFileDialog::new()
                .add_filter(
                    "KiCad board / Gerber / fab pack / schematic PDF",
                    &[
                        "kicad_pcb",
                        "gbr",
                        "ger",
                        "gtl",
                        "gbl",
                        "gts",
                        "gbs",
                        "gto",
                        "gbo",
                        "gtp",
                        "gbp",
                        "gko",
                        "gm1",
                        "g1",
                        "g2",
                        "g3",
                        "g4",
                        "drl",
                        "xln",
                        "exc",
                        "txt",
                        "zip",
                        "pdf",
                    ],
                )
                .pick_files()
                .await
            else {
                return;
            };
            let mut byte_files: Vec<(String, Vec<u8>)> = Vec::new();
            let mut oversized: Option<anyhow::Error> = None;
            let mut total: u64 = 0;
            for h in handles {
                let name = h.file_name();
                // Check `File.size` BEFORE reading, so an oversized upload is
                // rejected without ever pulling it into wasm memory (#247) —
                // per file, and in aggregate across the pick (#326).
                let size = h.inner().size();
                if size > loader::MAX_LAYER_FILE_BYTES as f64 {
                    oversized = Some(anyhow::anyhow!(
                        "{} is {} bytes, over the {}-byte per-file limit",
                        basename(&name),
                        size as u64,
                        loader::MAX_LAYER_FILE_BYTES
                    ));
                    break;
                }
                total += size as u64;
                if let Err(e) =
                    loader::check_total(total, loader::MAX_TOTAL_BYTES, &basename(&name))
                {
                    oversized = Some(e);
                    break;
                }
                let bytes = h.read().await;
                byte_files.push((basename(&name), bytes));
            }
            let result = match oversized {
                Some(e) => Err(e),
                None => files_to_sources(byte_files),
            };
            let _ = tx.send(FilePick { side, result });
            ctx.request_repaint();
        });
    }
}

/// The view state a reload keeps (#423): camera, selected layer (or page),
/// layer visibility, per-layer colours and rulers. Restored only when the
/// reloaded comparison has the same layer stack (or page counts), since all
/// of it is indexed per layer or in board coordinates.
#[cfg(not(target_arch = "wasm32"))]
struct KeptView {
    key: String,
    cam: Camera,
    selected: usize,
    visible_layers: Vec<bool>,
    base_overrides: Vec<(usize, Color32)>,
    measurements: Vec<Measurement>,
    pdf_selected: Option<usize>,
    circuit: Option<circuitview::Looks>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ViewApp {
    /// What identifies the shown comparison's layout, for [`KeptView`].
    fn view_key(&self) -> String {
        if self.circuit_shown() {
            return "circuit".into();
        }
        match &self.pdf {
            Some(p) => format!("pdf:{}:{}", p.old_pages, p.new_pages),
            None => format!("board:{}", board_key(&self.diff)),
        }
    }

    fn keep_view(&self) -> KeptView {
        KeptView {
            key: self.view_key(),
            cam: self.cam.clone(),
            selected: self.selected,
            visible_layers: self.visible_layers.clone(),
            base_overrides: self.base_overrides.clone(),
            measurements: self.measurements.clone(),
            pdf_selected: self.pdf.as_ref().map(|p| p.selected),
            circuit: self.circuit.as_ref().map(|c| c.looks.clone()),
        }
    }

    /// Put back a kept view after a reload, if the layout still matches.
    /// Returns false only when the layer stack (or page counts) changed and
    /// the view was reset. A camera that was never fitted (the welcome
    /// screen, or a reload before the first frame) is not put back, so the
    /// view still fits itself, but that is not a reset.
    fn restore_view(&mut self, kept: KeptView) -> bool {
        if kept.key != self.view_key() {
            return false;
        }
        if kept.cam.fitted {
            self.cam = kept.cam;
        }
        if kept.selected < self.diff.layers.len() {
            self.selected = kept.selected;
        }
        if kept.visible_layers.len() == self.visible_layers.len() {
            self.visible_layers = kept.visible_layers;
        }
        self.base_overrides = kept.base_overrides;
        self.measurements = kept.measurements;
        if let (Some(circuit), Some(looks)) = (self.circuit.as_mut(), kept.circuit) {
            circuit.looks = looks;
        }
        if let (Some(pdf), Some(sel)) = (self.pdf.as_mut(), kept.pdf_selected) {
            if sel < pdf.rows.len() {
                pdf.selected = sel;
            }
        }
        true
    }
}

impl ViewApp {
    /// The top-bar brand mark's texture (#191): decode the embedded brand-icon
    /// PNG and upload it once, on first use; every later frame returns the cached
    /// handle. The expect is safe — the PNG is compiled in, so a decode failure
    /// is a build defect, not a runtime condition.
    fn brand_texture(&mut self, ctx: &egui::Context) -> &egui::TextureHandle {
        self.brand_tex.get_or_insert_with(|| {
            let img = image::load_from_memory(BRAND_ICON_PNG)
                .expect("embedded brand icon PNG decodes")
                .to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            ctx.load_texture("etchy-brand-icon", pixels, egui::TextureOptions::LINEAR)
        })
    }
}

impl eframe::App for ViewApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Loader (#120): drain any async web file picks, then accept drag-and-drop.
        #[cfg(target_arch = "wasm32")]
        {
            self.poll_file_picks();
            if WEB_FOLDER_DROPPED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                self.load_error = Some(WEB_FOLDER_DROP_ERROR.to_string());
            }
        }
        self.handle_dropped_files(ui.ctx());
        // Reload on change (#423): native only.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.clock = ui.ctx().input(|i| i.time);
            self.poll_jobs();
            // A comparison in progress was started from the sources as they are;
            // a file change waits in the watcher until it is on screen.
            if !self.showing() {
                let now = ui.ctx().input(|i| i.time);
                self.poll_watchers(ui.ctx(), now);
            }
            if !self.picking() {
                self.size_viewer_window(ui.ctx());
            }
        }

        // On a phone an open panel would hide the board.
        #[cfg(target_arch = "wasm32")]
        if !std::mem::replace(&mut self.is_width_seen, true)
            && ui.ctx().content_rect().width() < NARROW_PX
        {
            self.active_panel = None;
        }

        // Keyboard shortcuts. Suppressed while a text field has focus (the numeric
        // noise-filter / grid-spacing DragValue) so typing digits doesn't switch mode
        // or fire a shortcut (#52, fix #4).
        let typing = ui.ctx().egui_wants_keyboard_input();
        // Rebind capture (#201): while armed, the next key press (with its
        // modifiers) becomes the action's binding and Esc cancels. `capturing`
        // is sampled BEFORE the capture resolves so the captured press never
        // also fires as a shortcut on the same frame.
        let capturing = self.capture_action.is_some();
        // A capture only lives while its editor row is on screen: switching rail
        // tabs or collapsing the panel/section cancels it, so a stale capture can
        // never silently eat — and rebind on — the next key press. The flag is set
        // by last frame's Hotkeys draw (one frame of lag, harmless).
        let editor_visible = std::mem::take(&mut self.hotkeys_drawn)
            && self.active_panel == Some(PanelTab::Settings);
        if capturing && !editor_visible {
            self.capture_action = None;
            self.capture_conflict = None;
        } else if let Some(action) = self.capture_action {
            // While a text field has focus a keystroke is text, not a binding —
            // leave the capture armed and let the field keep the input.
            let captured = if typing {
                None
            } else {
                ui.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => Some(capture_key(
                            *key,
                            modifiers.command,
                            modifiers.shift,
                            modifiers.alt,
                        )),
                        _ => None,
                    })
                })
            };
            match captured {
                Some(CaptureResult::Bind(b)) => {
                    // Refuse a binding something else already owns — one key
                    // press must never dispatch two actions.
                    if let Some(owner) = binding_conflict(&self.keymap, action, b) {
                        self.capture_conflict =
                            Some(format!("{} is taken by {owner}", format_binding(b)));
                    } else {
                        self.keymap.set(action, b);
                        self.capture_action = None;
                        self.capture_conflict = None;
                    }
                }
                Some(CaptureResult::Cancel) => {
                    self.capture_action = None;
                    self.capture_conflict = None;
                }
                None => {}
            }
        }
        // They all act on a canvas or its layers.
        let suppressed = typing || capturing || self.circuit_shown();
        let km = self.keymap;
        // The effective cycle-units binding (#211): an explicit rebind, else the
        // preset default (Altium Q / KiCad Ctrl+U — the tools' own units keys).
        let unit_kb = km.unit_binding(self.input_preset);
        let (
            toggle_base,
            fit,
            next_change,
            prev_change,
            mode_overlay,
            mode_before,
            mode_after,
            mode_split,
            mode_swipe,
            next,
            prev,
            escape,
            cycle_unit,
            toggle_grid,
            toggle_measure,
            shift_c,
            custom_clear,
        ) = ui.input(|i| {
            use egui::Key;
            if suppressed {
                return (
                    false, false, false, false, false, false, false, false, false, false, false,
                    false, false, false, false, false, false,
                );
            }
            // A rebindable action fires on its keymap binding (#201) — the key
            // plus its exact modifier set, `ctrl` matching egui's `command`
            // (Ctrl, or Cmd on mac).
            let b = |kb: KeyBinding| {
                i.key_pressed(kb.key)
                    && i.modifiers.command == kb.ctrl
                    && i.modifiers.shift == kb.shift
                    && i.modifiers.alt == kb.alt
            };
            (
                b(km.cycle_base),
                b(km.fit_view),
                b(km.next_change),
                b(km.prev_change),
                // Mode hotkeys (#55, #61): 1=Overlay 2=Old 3=New 4=Split 5=Swipe
                // via the keymap, + fixed aliases O/B/A (B/A kept as legacy
                // Old/New mnemonics). Aliases require a BARE key press — like
                // the keymap's exact-modifier match — so a rebound combo that
                // happens to contain one of these letters can't double-fire.
                b(km.mode_overlay) || (i.key_pressed(Key::O) && i.modifiers.is_none()),
                b(km.mode_old) || (i.key_pressed(Key::B) && i.modifiers.is_none()),
                b(km.mode_new) || (i.key_pressed(Key::A) && i.modifiers.is_none()),
                b(km.mode_split),
                b(km.mode_swipe),
                (i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J)) && i.modifiers.is_none(),
                (i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K)) && i.modifiers.is_none(),
                i.key_pressed(Key::Escape),
                b(unit_kb),
                b(km.toggle_grid),
                // Default Ctrl+M (Cmd on mac) arms/disarms the measure tool
                // (#197); rebindable via Settings > Hotkeys (#201).
                b(km.toggle_measure),
                // Shift+C: clear-measurements under the Altium preset (#198);
                // stands down once a custom clear binding exists (#201). Exact
                // Shift-only match — Ctrl/Alt+Shift+C must NOT clear the list.
                i.key_pressed(Key::C)
                    && i.modifiers.shift
                    && !i.modifiers.command
                    && !i.modifiers.alt,
                // An explicit Clear-measurements rebind (#201).
                km.clear_measure.is_some_and(b),
            )
        });
        if toggle_measure {
            // Ctrl+M arms/disarms measure mode (#50/#197), mirroring the rail
            // ruler icon (#211). Suppressed while typing via the `typing` guard.
            self.set_measure_mode(!self.measure_mode);
        }
        // An Esc aimed at an open menu/popup (egui doesn't consume it) must not
        // also fall through to the measure cascade — under the KiCad preset it
        // would silently wipe the completed measurements list.
        if escape && !ui.ctx().any_popup_open() {
            // Esc cascades (#50/#198): clear the in-progress point first; under
            // the KiCad preset the next Esc clears the completed list (unless a
            // custom clear binding stands it down, #201); an Esc with nothing
            // left to clear turns the measure tool off.
            match measure_key_action(
                self.input_preset,
                MeasureKey::Escape,
                self.measure_mode,
                !self.measure_pts.is_empty(),
                !self.measurements.is_empty(),
                km.clear_measure.is_some(),
            ) {
                MeasureAction::ClearPoints => self.measure_pts.clear(),
                MeasureAction::ClearList => self.measurements.clear(),
                MeasureAction::ExitTool => self.measure_mode = false,
                MeasureAction::None => {}
            }
        }
        if shift_c
            && measure_key_action(
                self.input_preset,
                MeasureKey::ShiftC,
                self.measure_mode,
                !self.measure_pts.is_empty(),
                !self.measurements.is_empty(),
                km.clear_measure.is_some(),
            ) == MeasureAction::ClearList
        {
            self.measurements.clear();
        }
        if custom_clear {
            // The user's own Clear-measurements binding (#201) — it replaces the
            // preset defaults entirely.
            self.measurements.clear();
        }
        if cycle_unit {
            self.measure_unit = self.measure_unit.next();
        }
        if toggle_grid {
            self.show_grid = !self.show_grid;
        }
        if toggle_base {
            // S still steps the three familiar off/faint/strong stops (#12/#6); the
            // Layers-panel slider handles fine-grained values.
            self.base_opacity = cycle_base_opacity(self.base_opacity);
        }
        if fit {
            self.cam.fitted = false;
        }
        // The single-set view (#466) has no second revision: no changes to
        // step through and only the New view to show, so those keys stand down.
        let single = self.single_set;
        if next_change && !single {
            self.step_change(1);
        }
        if prev_change && !single {
            self.step_change(-1);
        }
        if mode_overlay && !single {
            self.mode = Mode::Overlay;
        }
        if mode_before && !single {
            self.mode = Mode::Old;
        }
        if mode_after {
            self.mode = Mode::New;
        }
        if mode_split && !single {
            self.mode = Mode::Split;
        }
        if mode_swipe && !single {
            self.mode = Mode::Swipe;
        }
        if next {
            self.step_layer(1);
        }
        if prev {
            self.step_layer(-1);
        }

        // Brand theme, applied once (G7c).
        if self.applied_theme != Some(self.theme) {
            ui.ctx().set_visuals(brand_visuals(self.theme));
            self.applied_theme = Some(self.theme);
        }

        #[cfg(not(target_arch = "wasm32"))]
        self.release_box_ui(ui.ctx());
        // Nothing to show yet: the picker is the whole window (#389). Returning
        // here skips the bars, layer list and canvas, which assume content.
        if self.picking() {
            self.picker_ui(ui);
            return;
        }
        self.drop_question_ui(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        self.progress_ui(ui.ctx());

        egui::Panel::top("top").show_inside(ui, |ui| {
            // Title row: the etchy brand icon (#191, the real mark from
            // assets/brand — replaces the painter-drawn box-E monogram), the
            // revisions, and the headline totals.
            let is_narrow = ui.ctx().content_rect().width() < NARROW_PX;
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let brand_id = self.brand_texture(ui.ctx()).id();
                ui.add(egui::Image::new(egui::load::SizedTexture::new(
                    brand_id,
                    egui::vec2(BRAND_ICON_PT, BRAND_ICON_PT),
                )))
                // The brand mark doubles as the build stamp (#213): hovering it
                // names the version + git sha, so any running instance — native
                // or a wasm tab — can prove which build it is.
                .on_hover_text(format!(
                    "etchy v{} · build {BUILD_SHA}",
                    env!("CARGO_PKG_VERSION")
                ));
                ui.add_space(8.0);
                // ASCII "->" — egui's default font has no arrow glyph (→ renders
                // as tofu, #30). A single set (#466) names the one set and says
                // plainly that it is not a diff.
                let title = if self.single_set {
                    format!("{}  (single set, not a diff)", self.new_label)
                } else {
                    format!("{}  ->  {}", self.old_label, self.new_label)
                };
                if is_narrow {
                    // The names are cut off, so that the totals beside them can be read.
                    let left = (ui.available_width() - NARROW_TOTALS_PX).max(0.0);
                    let title = egui::RichText::new(title).size(13.0).color(C_CREAM);
                    ui.scope(|ui| {
                        ui.set_max_width(left);
                        ui.add(egui::Label::new(title).truncate());
                    });
                } else {
                    ui.label(egui::RichText::new(title).size(15.0).color(C_CREAM));
                }
                // Totals pushed to the right. PDF mode has no layers or mm² —
                // headline the page tallies instead (#63).
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.single_set {
                        // No added/removed areas exist without a second set.
                        ui.label(
                            egui::RichText::new(format!(
                                "{} layers",
                                self.diff.report.totals.layers_total
                            ))
                            .size(14.0)
                            .strong(),
                        );
                    } else if self.circuit_shown() {
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(view) = &self.circuit {
                            ui.label(egui::RichText::new(view.headline()).size(14.0).strong());
                        }
                    } else if let Some(pv) = &self.pdf {
                        if pv.old_pages != pv.new_pages {
                            // Trust: an added/removed sheet must be legible in
                            // the headline, not folded into a count.
                            ui.label(
                                egui::RichText::new(format!(
                                    "old {} / new {} pages",
                                    pv.old_pages, pv.new_pages
                                ))
                                .size(14.0)
                                .color(C_COPPER),
                            );
                            ui.add_space(10.0);
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{}/{} pages changed",
                                pv.changed_count(),
                                pv.rows.len()
                            ))
                            .size(14.0)
                            .strong(),
                        );
                    } else {
                        let t = &self.diff.report.totals;
                        if !is_narrow {
                            ui.label(
                                egui::RichText::new(format!(
                                    "+{:.4}  −{:.4} mm²",
                                    t.added_area_mm2, t.removed_area_mm2
                                ))
                                .size(14.0)
                                .color(Color32::from_gray(170)),
                            );
                            ui.add_space(10.0);
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{}/{} layers changed",
                                t.layers_changed, t.layers_total
                            ))
                            .size(14.0)
                            .strong(),
                        );
                        #[cfg(not(target_arch = "wasm32"))]
                        for (short, full) in self.beside_result() {
                            ui.add_space(10.0);
                            let text = egui::RichText::new(short);
                            ui.label(text.size(14.0).strong().color(C_REMOVED))
                                .on_hover_text(full);
                        }
                    }
                });
            });
            #[cfg(not(target_arch = "wasm32"))]
            self.release_line_ui(ui);
            ui.add_space(4.0);
            // Controls row (#57): ONE non-wrapping row. Left = the segmented mode
            // picker (never collapses); right = the reduced action cluster — Open ·
            // Fit · Help — which folds into a "More" menu when the window is narrow;
            // the flexible middle carries the warnings chip. The bar never wraps — it
            // collapses by width tier instead (replaces the old wrapped row, #5/#57).
            // Moved OUT of the bar: base opacity → Layers panel slider (#12/#6), noise
            // filter → Settings > Diff (#154), board edge → Layers panel (#157), Open
            // A/B → the Open menu (#160), GPU checkbox (Settings > Display), and — this
            // slice (#57) — Measure → rail ruler toggle, Export → rail Export tab,
            // Settings → the rail cog. The top bar spans the full window width (laid
            // out above the left panel), so the window width is the reliable tier
            // measure — available_width inside the nested layout doesn't reflect the
            // true bar width.
            let avail = ui.ctx().content_rect().width();
            let collapse_actions = avail < TIER_MORE_PX;
            let now = ui.ctx().input(|i| i.time);
            // Action intents, set in the (self-borrowing) closures and acted on after.
            let mut fit = false;
            let mut open_side: Option<RevSide> = None;
            // Native file pick (.zip fab pack or schematic .pdf, #63); web's one
            // picker already takes every kind.
            #[cfg(not(target_arch = "wasm32"))]
            let mut open_recent: Option<usize> = None;
            let mut swap = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = match is_narrow {
                    true => egui::vec2(7.0, 8.0),
                    false => egui::vec2(12.0, 8.0),
                };
                ui.spacing_mut().item_spacing.x = 8.0;
                // Mode picker — the core control, never collapses. A single set
                // (#466) has nothing to overlay, split or swipe, so the picker
                // gives way to one labelled chip saying why.
                if self.circuit_shown() {
                    segmented_frame(ui, |ui| {
                        ui.selectable_label(
                            true,
                            egui::RichText::new("Schematic").color(C_CANVAS).strong(),
                        )
                        .on_hover_text("Parts, values and nets that changed");
                    });
                } else if self.single_set {
                    segmented_frame(ui, |ui| {
                        ui.selectable_label(
                            true,
                            egui::RichText::new("Single set").color(C_CANVAS).strong(),
                        )
                        .on_hover_text(SINGLE_SET_MODE_TIP);
                    });
                } else {
                    let mut modes = vec![
                        (Mode::Overlay, "Overlay"),
                        (Mode::Old, "Old"),
                        (Mode::New, "New"),
                        (Mode::Split, "Split"),
                        (Mode::Swipe, "Swipe"),
                    ];
                    // Two boards beside each other are too small to see on a phone.
                    if is_narrow && self.mode != Mode::Split {
                        modes.retain(|(mode, _)| *mode != Mode::Split);
                    }
                    segmented(ui, &mut self.mode, &modes);
                }
                // Right-aligned action cluster. RTL adds in reverse, so the visual
                // order is Open · Fit · Help. Measure/Export/Settings moved to the rail
                // (ruler toggle, Export tab, Settings cog — #57/#211).
                // At the top and as high as the picker beside it. In the middle it would sit lower,
                // as its height is not known before it is drawn.
                let room = egui::vec2(ui.available_width(), ui.min_rect().height());
                let from_right = egui::Layout::right_to_left(egui::Align::Min);
                ui.allocate_ui_with_layout(room, from_right, |ui| {
                    // The cluster shares the mode picker's segmented chrome (#200):
                    // one outlined group, flat segments inside. `segmented_frame`
                    // lays out left-to-right, so the order is written visually.
                    if collapse_actions {
                        segmented_frame(ui, |ui| {
                            ui.menu_button("More", |ui| {
                                if ui.button("Open old revision…").clicked() {
                                    open_side = Some(RevSide::Old);
                                    ui.close();
                                }
                                if ui.button("Open new revision…").clicked() {
                                    open_side = Some(RevSide::New);
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        !self.single_set,
                                        egui::Button::new("Swap old and new"),
                                    )
                                    .clicked()
                                {
                                    swap = true;
                                    ui.close();
                                }
                                #[cfg(not(target_arch = "wasm32"))]
                                if !self.recent.is_empty() {
                                    ui.menu_button("Recent", |ui| {
                                        for (i, pair) in self.recent.iter().enumerate() {
                                            if ui
                                                .button(opening::recent_label(pair))
                                                .on_hover_text(format!(
                                                    "{}\n{}",
                                                    pair.old, pair.new
                                                ))
                                                .clicked()
                                            {
                                                open_recent = Some(i);
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                ui.separator();
                                if !self.circuit_shown() && ui.button("Fit view").clicked() {
                                    fit = true;
                                    ui.close();
                                }
                                ui.menu_button("Help", help_links);
                            });
                        });
                    } else {
                        segmented_frame(ui, |ui| {
                            ui.menu_button("Open", |ui| {
                                if ui.button("Old revision…").clicked() {
                                    open_side = Some(RevSide::Old);
                                    ui.close();
                                }
                                if ui.button("New revision…").clicked() {
                                    open_side = Some(RevSide::New);
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        !self.single_set,
                                        egui::Button::new("Swap old and new"),
                                    )
                                    .clicked()
                                {
                                    swap = true;
                                    ui.close();
                                }
                                #[cfg(not(target_arch = "wasm32"))]
                                if !self.recent.is_empty() {
                                    ui.menu_button("Recent", |ui| {
                                        for (i, pair) in self.recent.iter().enumerate() {
                                            if ui
                                                .button(opening::recent_label(pair))
                                                .on_hover_text(format!(
                                                    "{}\n{}",
                                                    pair.old, pair.new
                                                ))
                                                .clicked()
                                            {
                                                open_recent = Some(i);
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                ui.separator();
                                ui.label(
                                    egui::RichText::new(open_menu_drop_hint(cfg!(
                                        target_arch = "wasm32"
                                    )))
                                    .weak()
                                    .small(),
                                );
                            });
                            if !self.circuit_shown() && ui.button("Fit").clicked() {
                                fit = true;
                            }
                            ui.menu_button("Help", help_links);
                        });
                    }
                    // Flexible middle (left of the actions in RTL): the warnings chip
                    // (stays in-row, never reflows the canvas — #49). Export status now
                    // shows in the rail Export panel.
                    self.warnings_ui(ui, now);
                });
            });
            // Act on the collected intents (outside the closures that borrow self).
            if fit {
                self.cam.fitted = false;
            }
            if let Some(side) = open_side {
                self.open_primary(side, ui.ctx());
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(i) = open_recent {
                self.open_recent(i, ui.ctx());
            }
            if swap {
                self.swap_shown(ui.ctx());
            }
        });

        #[cfg(target_arch = "wasm32")]
        if self.is_example {
            self.example_ui(ui);
            if self.picking() {
                // There is no board to draw any more.
                ui.ctx().request_repaint();
                return;
            }
        }

        // A reopen that failed while a board is already shown: banner it (the
        // picker shows the same error under its Compare button).
        if let Some(err) = self.load_error.clone() {
            egui::Panel::top("load_error").show_inside(ui, |ui| {
                ui.colored_label(C_REMOVED, format!("[!] load failed — {err}"));
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut act = opening::PickerAction::None;
                    self.after_error_buttons(ui, &mut act);
                    self.picker_act(act, ui.ctx());
                }
            });
        }
        // A reload after a file change says so, briefly (#423).
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((note, _)) = self.reload_note.clone() {
            egui::Panel::top("reload_note").show_inside(ui, |ui| {
                ui.colored_label(C_COPPER, note);
            });
        }

        // Activity rail (Feature 1): a slim VS Code-style strip on `rail_side`
        // (Feature 8) — one icon per side panel top-down, the Settings cog pinned
        // at the bottom. The brand mark lives in the top bar only (#190/#191).
        // Replaces the always-open left Layers panel; the Layers body moved
        // verbatim into `layers_panel_ui`, so this slice is layout-only.
        let rail = match self.rail_side {
            RailSide::Left => egui::Panel::left("rail"),
            RailSide::Right => egui::Panel::right("rail"),
        };
        rail.exact_size(48.0)
            .resizable(false)
            .show_inside(ui, |ui| {
                // Settings cog pinned to the bottom of the rail. It drives the
                // same docked panel as the tabs above (#199): click opens the
                // Settings panel, click again collapses it.
                egui::Panel::bottom("rail_settings")
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.add_space(4.0);
                        ui.vertical_centered(|ui| {
                            if rail_button(
                                ui,
                                self.active_panel == Some(PanelTab::Settings),
                                // The cog is ALWAYS the distinct etchy copper,
                                // whatever the hover/active state (#228).
                                |p, r, _state_col| draw_cog_icon(p, r, C_COPPER),
                            )
                            .on_hover_text("Settings")
                            .clicked()
                            {
                                self.active_panel =
                                    toggle_panel(self.active_panel, PanelTab::Settings);
                            }
                        });
                        ui.add_space(4.0);
                    });
                // Panel tabs fill the rest, top-down (no monogram — #190). The
                // measure ruler sits between them but is NOT a tab (#211): it's a
                // plain tool toggle — armed = highlighted — and opens no panel.
                let tabs: &[PanelTab] = match self.circuit_shown() {
                    // Layers, rulers and layer exports have no meaning for a list.
                    true => &[],
                    false => &PanelTab::ALL,
                };
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(8.0);
                        for &tab in tabs {
                            if tab == PanelTab::Objects && self.objects.is_none() {
                                continue;
                            }
                            let active = self.active_panel == Some(tab);
                            if rail_button(ui, active, |p, r, c| draw_panel_icon(tab, p, r, c))
                                .on_hover_text(tab.label())
                                .clicked()
                            {
                                self.active_panel = toggle_panel(self.active_panel, tab);
                            }
                            ui.add_space(2.0);
                            if tab == PanelTab::Layers {
                                // Measure tool toggle (#211), in the old tab slot
                                // between Layers and Export. Its options live in
                                // Settings › Measure; rulers persist on canvas.
                                let hover = format!(
                                    "Measure — arm/disarm the tool ({})",
                                    format_binding(self.keymap.toggle_measure)
                                );
                                if rail_button(ui, self.measure_mode, draw_measure_icon)
                                    .on_hover_text(hover)
                                    .clicked()
                                {
                                    self.set_measure_mode(!self.measure_mode);
                                }
                                ui.add_space(2.0);
                            }
                        }
                    });
                });
            });

        // The docked panel the rail drives; shown only when a tab is active
        // (`None` = collapsed, canvas full width), on the same edge as the rail.
        let circuit = self.circuit_shown();
        let panel = self.active_panel;
        if let Some(tab) = panel.filter(|t| !circuit || *t == PanelTab::Settings) {
            let panel = match self.rail_side {
                RailSide::Left => egui::Panel::left("panel"),
                RailSide::Right => egui::Panel::right("panel"),
            };
            panel
                .resizable(true)
                .default_size(260.0)
                .show_inside(ui, |ui| match tab {
                    // In PDF mode (#63) the Layers tab lists the document's pages
                    // and Export offers the per-page overlay PNGs; the board-only
                    // controls (view presets, base slider, eyes, swatches) don't
                    // apply to raster pages, so they're not shown at all.
                    PanelTab::Layers if self.pdf.is_some() => self.pdf_pages_panel_ui(ui),
                    PanelTab::Export if self.pdf.is_some() => self.pdf_export_panel_ui(ui),
                    PanelTab::Layers => self.layers_panel_ui(ui),
                    PanelTab::Objects => self.objects_panel_ui(ui),
                    PanelTab::Export => self.export_panel_ui(ui),
                    PanelTab::Settings => self.settings_panel_ui(ui),
                });
        }

        #[cfg(not(target_arch = "wasm32"))]
        if circuit {
            egui::CentralPanel::default().show_inside(ui, |ui| self.circuit_ui(ui));
            return;
        }
        egui::CentralPanel::default().show_inside(ui, |ui| {
            if self.pdf.is_some() {
                self.draw_canvas_pdf(ui);
            } else {
                self.draw_canvas(ui);
            }
        });

        // Publish "what they're looking at" for the web feedback widget.
        let layer_name = match &self.pdf {
            Some(pv) => format!("page {}", pv.rows[pv.selected].page),
            None => self.diff.layers[self.selected].name().to_string(),
        };
        let mode = match self.mode {
            _ if self.single_set => "Single",
            Mode::Overlay => "Overlay",
            Mode::Old => "Old",
            Mode::New => "New",
            Mode::Split => "Split",
            Mode::Swipe => "Swipe",
        };
        let zoom_pct = if self.cam.fit_scale > 0.0 {
            (self.cam.scale / self.cam.fit_scale * 100.0).round() as i32
        } else {
            100
        };
        publish_state(&layer_name, mode, zoom_pct);
    }

    /// Clear the native framebuffer to the brand board-dark, so the window reads
    /// as #0b0f0e (not the default near-black) and matches the web page.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.canvas_color().to_normalized_gamma_f32()
    }

    /// Persist the user-tunable view state (#52). eframe calls this periodically
    /// and on shutdown; it writes to a RON config file on native and localStorage
    /// on web. Restored in the constructor via `eframe::get_value`.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.to_settings());
    }

    /// Closing the window during a load must not leave KiCad running, or its
    /// temporary folder behind.
    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.jobs.is_empty() {
            self.jobs.clear();
            // The loading threads look for this at least every 50 ms.
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if let Some(view) = &mut self.circuit {
            view.pane.stop(std::time::Duration::from_secs(3));
        }
    }
}

/// Publish the current view (selected layer, mode, zoom %) to JS so the web
/// feedback widget can attach "what the user was looking at" to a submission.
/// `window.__etchyState = { layer, mode, zoomPct }`. No-op off the web.
#[cfg(target_arch = "wasm32")]
fn publish_state(layer: &str, mode: &str, zoom_pct: i32) {
    use eframe::wasm_bindgen::JsValue;
    if let Some(win) = web_sys::window() {
        let obj = js_sys::Object::new();
        let set = |k: &str, v: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(k), v);
        };
        set("layer", &JsValue::from_str(layer));
        set("mode", &JsValue::from_str(mode));
        set("zoomPct", &JsValue::from_f64(zoom_pct as f64));
        let _ = js_sys::Reflect::set(&win, &JsValue::from_str("__etchyState"), &obj);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn publish_state(_layer: &str, _mode: &str, _zoom_pct: i32) {}
