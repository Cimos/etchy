//! The panels, menus and windows around the canvas.

use super::*;

/// A one-line note reconciling the export with the Overlay view's noise filter
/// (#245/#91). The Overlay view hides diff regions below `min_area_mm2`, but the
/// export includes ALL regions (the safe direction — an export must never hide a
/// real change), so when the filter is active the note documents that so the
/// SVG/CSV numbers stay explainable. Returns `None` when the filter is off (nothing
/// to reconcile).
pub(crate) fn export_filter_note(min_area_mm2: f64) -> Option<String> {
    if min_area_mm2 > 0.0 {
        Some(format!(
            "etchy: this export includes all diff regions; the Overlay view hides regions \
             smaller than {min_area_mm2} mm² (noise filter)."
        ))
    } else {
        None
    }
}

impl ViewApp {
    /// The Layers panel body (Feature 1): moved out of `fn ui` so the rail slice stays
    /// layout-only. Holds all layer behaviour — eye toggles, groups, view modes, Δ%,
    /// per-layer colour. The board outline is a normal layer row here now (#157).
    pub(crate) fn layers_panel_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Layers");
        // Focus (#224, owner-locked): the ONE emphasis control, replacing the
        // deleted view segment (single/highlight/all/none). Non-selected VISIBLE
        // layers render at 1 - focus — base and diff alike; 0% = all layers
        // equal, 100% = only the selected layer visible. The per-row/group eyes
        // are the ONLY visibility control; selection stays separate from both.
        // The base-opacity slider moved to Settings > Diff (`S` still cycles it).
        // "Show changed" stays hidden per feedback #8 — the capability lives on in
        // `visible_from_changed` (still unit-tested) so it can be re-surfaced later.
        // Label + right-aligned copper % on one line, full-width slider below —
        // the presentation from the approved wireframe (#227). The % is a
        // DragValue so click-to-type/drag still round-trips.
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Focus on selected").weak().small());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.visuals_mut().override_text_color = Some(C_COPPER);
                ui.add(
                    egui::DragValue::new(&mut self.focus)
                        .speed(0.01)
                        .range(0.0..=1.0)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                        .custom_parser(|s| {
                            s.trim()
                                .trim_end_matches('%')
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .map(|p| p / 100.0)
                        }),
                );
            });
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 12.0).max(60.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Slider::new(&mut self.focus, 0.0..=1.0)
                    .show_value(false)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    // Parse the "%"-formatted text back so click-to-type round-trips
                    // (without a matching parser egui's default numeric parse rejects
                    // the "%" suffix and the typed value is silently dropped).
                    .custom_parser(|s| {
                        s.trim()
                            .trim_end_matches('%')
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .map(|p| p / 100.0)
                    }),
            )
            .on_hover_text(
                "How strongly the selected layer stands out: other visible layers \
                 fade by this amount (100% shows only the selected layer).",
            );
        });
        ui.separator();
        // Panel rows ghost to mirror the canvas (#224): a visible non-selected
        // row's name and Δ% fade with the same focus dim (floored so rows stay
        // legible and clickable); the selected row keeps its full highlight.
        // Steeper than the canvas dim so the ghosting is legible at gentle focus
        // values — the wireframe's look (#227): 25% focus reads clearly ghosted.
        let row_ghost = focus_alpha(self.focus, false)
            .powf(1.7)
            .max(ROW_GHOST_FLOOR);
        // Actions deferred so the per-frame group iteration doesn't borrow
        // self mutably while it's borrowed for the group list.
        let mut select: Option<usize> = None;
        let mut toggle: Option<(usize, bool)> = None; // (layer, show)
        let mut group_set: Option<(Vec<usize>, bool)> = None; // (idxs, show)
        let mut set_color: Option<(usize, Color32)> = None; // (layer, colour) (#3)
        let mut choose_change = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            // The board outline is a normal layer row now (#157) — it lives under
            // Mechanical > outline with an ordinary eye toggle, no separate "board
            // edge" reference control. Its visibility drives the faint orientation
            // outline drawn on every layer (see draw_canvas / build_cache).
            // Group into sections (copper / mask / silk / …) in fixed order,
            // changed-first within each (G5).
            let groups = group_layers(&self.order, |i| layer_group(self.diff.layers[i].kind));
            for (group, idxs) in groups {
                ui.add_space(4.0);
                // Group header (#36 collapse + #58 show/hide-all): a
                // CollapsingState lets the header carry BOTH the disclosure
                // triangle (rotates down=open / right=collapsed) AND a group
                // show/hide-all checkbox; the body holds the layer rows. egui
                // (with eframe persistence) remembers each group's open state.
                let gid = ui.make_persistent_id(("layer-group", group.title()));
                let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    gid,
                    true,
                );
                state
                    .show_header(ui, |ui| {
                        // Show/hide every layer in the group (#58), same eye
                        // toggle as the rows (#4). Separate from collapsing,
                        // which only hides the list rows.
                        let all = group_all_visible(&self.visible_layers, &idxs);
                        if eye_toggle(ui, all)
                            .on_hover_text("Show / hide every layer in this group")
                            .clicked()
                        {
                            group_set = Some((idxs.clone(), !all));
                        }
                        ui.label(
                            egui::RichText::new(group.title())
                                .small()
                                .color(Color32::from_rgb(0xe8, 0xa3, 0x3d)),
                        );
                    })
                    // Indent the rows under the header (#1) so the group name
                    // reads as the parent, left of its layers.
                    .body(|ui| {
                        for idx in &idxs {
                            let idx = *idx;
                            let l = &self.diff.layers[idx];
                            // Row: a per-layer visibility checkbox, a small
                            // colour swatch (painted rect, not a font glyph —
                            // the default font lacks ● and renders tofu,
                            // #16), the layer name, then a compact change
                            // micro-label (#25).
                            let kind = l.kind;
                            let changed = l.is_changed();
                            let added = l.change.added_area_mm2();
                            let removed = l.change.removed_area_mm2();
                            let name = short_layer_name(kind);
                            let visible = self.visible_layers.get(idx).copied().unwrap_or(false);
                            let swatch =
                                resolve_base_color(idx, kind, &self.base_overrides, self.theme);
                            let resp = ui
                                .horizontal(|ui| {
                                    // Per-layer visibility: an Altium-style
                                    // eye toggle, separate from the
                                    // click-to-select label (#4/#58).
                                    if eye_toggle(ui, visible)
                                        .on_hover_text("Show / hide this layer")
                                        .clicked()
                                    {
                                        toggle = Some((idx, !visible));
                                    }
                                    // Clickable colour swatch (#3): opens this
                                    // layer's colour picker; a change records a
                                    // per-layer base override (applied below).
                                    let mut sw = swatch;
                                    if square_color_swatch(ui, &mut sw)
                                        .on_hover_text("Layer colour — click to change")
                                        .changed()
                                    {
                                        set_color = Some((idx, sw));
                                    }
                                    // Visible layers read brighter; hidden grey.
                                    // Visible non-selected rows GHOST with the
                                    // canvas focus dim (#224) so the panel
                                    // mirrors what's drawn.
                                    let ghosted = visible && idx != self.selected;
                                    let label = match (visible, changed) {
                                        (true, true) if ghosted => {
                                            egui::RichText::new(&name).strong().color(
                                                ui.visuals()
                                                    .strong_text_color()
                                                    .gamma_multiply(row_ghost),
                                            )
                                        }
                                        (true, false) if ghosted => egui::RichText::new(&name)
                                            .color(
                                                ui.visuals().text_color().gamma_multiply(row_ghost),
                                            ),
                                        (true, true) => egui::RichText::new(&name).strong(),
                                        (true, false) => egui::RichText::new(&name),
                                        (false, _) => {
                                            egui::RichText::new(&name).weak().color(Color32::GRAY)
                                        }
                                    };
                                    let r = ui.selectable_label(idx == self.selected, label);
                                    // Compact %-change micro-label on changed
                                    // layers (#114): the changed area as a
                                    // share of the layer's new-revision area.
                                    // The mm² deltas move into the hover text so
                                    // the row stays scannable. If the layer is
                                    // gone in the new rev (area 0), fall back to
                                    // the raw deltas.
                                    if changed {
                                        let area =
                                            self.new_area_mm2.get(idx).copied().unwrap_or(0.0);
                                        let txt = if area > 0.0 {
                                            format!("Δ {:.1}%", (added + removed) / area * 100.0)
                                        } else {
                                            format!("+{added:.3} −{removed:.3}")
                                        };
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                // Δ% in copper so the change
                                                // magnitude reads at a glance
                                                // (#20); ghosted with the row
                                                // under focus (#224).
                                                let delta_col = if ghosted {
                                                    C_COPPER.gamma_multiply(row_ghost)
                                                } else {
                                                    C_COPPER
                                                };
                                                ui.label(
                                                    egui::RichText::new(txt)
                                                        .small()
                                                        .color(delta_col),
                                                )
                                                .on_hover_text(format!(
                                                    "+{added:.4} mm² added · \
                                                             −{removed:.4} mm² removed · \
                                                             layer area {area:.3} mm²"
                                                ));
                                            },
                                        );
                                    }
                                    r
                                })
                                .inner;
                            if resp.clicked() {
                                select = Some(idx);
                            }
                        }
                    });
            }
            if self.single_set {
                // #466: no second revision, so no changes to list.
                ui.separator();
                ui.label(
                    egui::RichText::new(
                        "Single set, not a diff: no changes to list. \
                         Open or drop an old revision to compare.",
                    )
                    .weak()
                    .small(),
                );
            } else if let Some(layer) = self.diff.report.layers.get(self.selected) {
                ui.separator();
                let total = layer.regions.len();
                egui::CollapsingHeader::new(format!("Changes ({total})"))
                    .default_open(true)
                    .show(ui, |ui| {
                        if total > 0 && !layer.labels_available {
                            ui.label(egui::RichText::new("X2 labels unavailable").weak().small());
                        }
                        for (i, region) in layer.top_regions(200).into_iter().enumerate() {
                            let marker = match region.change {
                                etchy_core::report::RegionChange::Added => ("+", self.col_added),
                                etchy_core::report::RegionChange::Removed => {
                                    ("−", self.col_removed)
                                }
                            };
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(marker.0).color(marker.1));
                                let mut title = format!("{:.4} mm²", region.area_mm2);
                                if let Some(labels) = region.labels_text() {
                                    title.push_str(" · ");
                                    title.push_str(&labels);
                                }
                                if ui
                                    .selectable_label(
                                        self.navigating_change && self.change_cursor == i,
                                        title,
                                    )
                                    .clicked()
                                {
                                    choose_change = Some(i);
                                }
                            });
                        }
                        if total > 200 {
                            ui.label(format!("+{} more (use N/P to navigate)", total - 200));
                        }
                    });
            }
        });
        // Apply deferred actions.
        if let Some((idxs, show)) = group_set {
            set_group_visibility(&mut self.visible_layers, &idxs, show);
        }
        if let Some((idx, show)) = toggle {
            if let Some(v) = self.visible_layers.get_mut(idx) {
                *v = show;
            }
        }
        if let Some(idx) = select {
            self.select(idx);
        }
        if let Some(idx) = choose_change {
            self.navigate_change(idx);
        }
        // Per-layer colour override from the inline swatch picker (#3).
        if let Some((idx, c)) = set_color {
            if let Some(e) = self.base_overrides.iter_mut().find(|(i, _)| *i == idx) {
                e.1 = c;
            } else {
                self.base_overrides.push((idx, c));
            }
        }
    }

    /// Arm/disarm the measure tool (#211): the rail ruler button and the
    /// toggle-measure hotkey (default Ctrl+M) both route here. Disarming drops
    /// the in-progress point; COMPLETED measurements stay drawn on the canvas
    /// until cleared by key (MEAS-4) — there is no list UI to manage them.
    pub(crate) fn set_measure_mode(&mut self, on: bool) {
        self.measure_mode = on;
        if !on {
            self.measure_pts.clear();
        }
    }

    /// Export tab (#60): surfaces the existing export (per-layer SVG + copper-area
    /// CSV) in the panel. Previews *what* each action writes, then runs the same
    /// `do_export` the top-bar Export menu calls — both drive one code path.
    pub(crate) fn export_panel_ui(&mut self, ui: &mut egui::Ui) {
        // Preview data — owned up front so the render below never borrows `self`,
        // leaving `do_export(&mut self)` free to run afterwards. Derived from the
        // layer set, not by generating the (expensive) SVG content.
        let current_names: Vec<String> = self
            .diff
            .layers
            .get(self.selected)
            .map(|l| l.name())
            .into_iter()
            .collect();
        let changed_names: Vec<String> = self
            .diff
            .layers
            .iter()
            .filter(|l| l.is_changed())
            .map(|l| l.name())
            .collect();
        let include_notes = self.min_area_mm2 > 0.0;
        let current_files = export_file_names(&current_names, include_notes);
        let all_files = export_file_names(&changed_names, include_notes);
        let status = self.export_msg.clone();

        let mut exp_current = false;
        let mut exp_all = false;
        // #466: the exports write the diff, which a single set doesn't have.
        let can_export = !self.single_set;
        let diff_only = |r: egui::Response| {
            if can_export {
                r
            } else {
                r.on_disabled_hover_text(SINGLE_SET_DIFF_ONLY_TIP)
            }
        };

        // One panel-level scroll (#196): the file lists render at full height and
        // the whole tab overflows here, instead of nested per-list scroll boxes.
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Export");
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Write the diff to files you can open outside etchy.")
                    .weak()
                    .small(),
            );
            if !can_export {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Single set, not a diff: there is nothing to export yet.")
                        .color(C_COPPER)
                        .small(),
                );
            }

            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("Current layer")
                    .color(C_COPPER)
                    .strong(),
            );
            ui.add_space(2.0);
            match current_names.first() {
                Some(name) => {
                    ui.label(
                        egui::RichText::new(format!("{name} — {} file(s)", current_files.len()))
                            .weak()
                            .small(),
                    );
                    Self::export_file_list(ui, &current_files);
                }
                None => {
                    ui.label(egui::RichText::new("No layer selected.").weak().small());
                }
            }
            if diff_only(ui.add_enabled(
                can_export && !current_names.is_empty(),
                egui::Button::new("Export current layer"),
            ))
            .on_hover_text("Write the selected layer's SVG plus areas.csv.")
            .clicked()
            {
                exp_current = true;
            }

            ui.add_space(12.0);
            ui.label(
                egui::RichText::new(format!("All changed layers ({})", changed_names.len()))
                    .color(C_COPPER)
                    .strong(),
            );
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(format!("{} file(s)", all_files.len()))
                    .weak()
                    .small(),
            );
            Self::export_file_list(ui, &all_files);
            if diff_only(ui.add_enabled(can_export, egui::Button::new("Export all changed layers")))
                .on_hover_text("Write an SVG for every changed layer plus areas.csv.")
                .clicked()
            {
                exp_all = true;
            }

            if let Some(msg) = status {
                ui.add_space(10.0);
                ui.separator();
                ui.label(egui::RichText::new(msg).weak().small());
            }
        });

        // Run after the render above — `do_export` needs `&mut self`.
        if exp_current {
            self.do_export(false);
        }
        if exp_all {
            self.do_export(true);
        }
    }

    /// Render an export file-name preview list at full height; the tab's
    /// panel-level ScrollArea handles overflow (#196).
    pub(crate) fn export_file_list(ui: &mut egui::Ui, files: &[String]) {
        for f in files {
            ui.label(egui::RichText::new(f).monospace().small().weak());
        }
    }

    /// A copper section heading for the Settings panes (#121).
    pub(crate) fn settings_header(ui: &mut egui::Ui, text: &str) {
        ui.add_space(1.0);
        ui.label(egui::RichText::new(text).color(C_COPPER).strong());
        ui.add_space(3.0);
    }

    /// The Settings panel body (#199): the rail's bottom gear docks this like any
    /// other tab (the old floating Settings window is gone). The six sections plus
    /// Hotkeys (#201) stack as collapsible headers — Display open by default — in
    /// one panel-level scroll.
    pub(crate) fn settings_panel_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        ui.add_space(4.0);
        // Copper selection accent (#121): theme/units/preset toggles read
        // brand-copper, not the default blue. Child uis inherit it.
        ui.visuals_mut().selection.bg_fill = C_COPPER.gamma_multiply(0.30);
        ui.visuals_mut().selection.stroke = egui::Stroke::new(1.0_f32, C_COPPER);
        // auto_shrink off (#212): the scroll area always fills the panel width,
        // so the panel keeps its user-dragged size instead of re-fitting itself
        // to the widest visible row every time a section opens or closes (which
        // also fought the resize handle — the drag was undone the next frame).
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::CollapsingHeader::new("Display")
                    .default_open(true)
                    .show(ui, |ui| self.settings_display(ui));
                // A list of circuit changes has no canvas for these to act on.
                let canvas = !self.circuit_shown();
                if canvas {
                    egui::CollapsingHeader::new("Diff").show(ui, |ui| self.settings_diff(ui));
                    egui::CollapsingHeader::new("Grid").show(ui, |ui| self.settings_grid(ui));
                    egui::CollapsingHeader::new("Measure").show(ui, |ui| self.settings_measure(ui));
                }
                egui::CollapsingHeader::new("Input").show(ui, |ui| self.settings_input(ui));
                #[cfg(not(target_arch = "wasm32"))]
                egui::CollapsingHeader::new("KiCad")
                    .default_open(!canvas)
                    .show(ui, |ui| self.settings_kicad(ui));
                #[cfg(not(target_arch = "wasm32"))]
                egui::CollapsingHeader::new("Altium")
                    .default_open(!canvas)
                    .show(ui, |ui| self.settings_altium(ui));
                egui::CollapsingHeader::new("Colours").show(ui, |ui| self.settings_colours(ui));
                // Per-layer base colours are a board concept — raster PDF pages
                // have no layers, so the section is absent in PDF mode (#63).
                if self.pdf.is_none() && canvas {
                    egui::CollapsingHeader::new("Layers").show(ui, |ui| self.settings_layers(ui));
                }
                egui::CollapsingHeader::new("Hotkeys").show(ui, |ui| self.settings_hotkeys(ui));
            });
    }

    /// Settings → KiCad: which `kicad-cli` reads schematics.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn settings_kicad(&mut self, ui: &mut egui::Ui) {
        let hint = "The full path of KiCad's kicad-cli. Leave it empty and etchy looks in \
             ETCHY_KICAD_CLI, on PATH and in the usual install folders. It is used the next \
             time a KiCad design is opened.";
        ui.label("kicad-cli program, used to read KiCad designs");
        program_field(
            ui,
            &mut self.kicad_path,
            hint,
            "Pick KiCad's kicad-cli program",
        );
    }

    /// Settings → Altium: which Python reads Altium projects.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn settings_altium(&mut self, ui: &mut egui::Ui) {
        let hint = "The full path of a Python that has the package altium_monkey \
             (pip install altium-monkey). Leave it empty and etchy looks in \
             ETCHY_ALTIUM_PYTHON and for python3 and python on PATH. It is used the next time \
             a project is opened.";
        ui.label("Python with altium_monkey, used to read projects");
        program_field(
            ui,
            &mut self.altium_python,
            hint,
            "Pick a Python that has altium_monkey",
        );
    }

    /// Settings → Measure (#211): the measure tool's options, moved here from
    /// the removed Measure tab. ONE home for snap/crosshair/units — the copies
    /// that used to sit in the Grid section and the Display units row are
    /// consolidated here, not duplicated.
    pub(crate) fn settings_measure(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Units");
            segmented(
                ui,
                &mut self.measure_unit,
                &[(Unit::Mm, "mm"), (Unit::Mil, "mil"), (Unit::Inch, "inch")],
            );
        })
        .response
        .on_hover_text(format!(
            "Unit for measurements and the coordinate readout; {} cycles",
            format_binding(self.keymap.unit_binding(self.input_preset))
        ));
        ui.checkbox(
            &mut self.snap_grid,
            "Snap measure clicks to grid intersections",
        )
        .on_hover_text("Snap each placed point to the nearest grid intersection (#51).");
        ui.checkbox(
            &mut self.show_crosshair,
            "Cursor crosshair + coordinate readout",
        )
        .on_hover_text(
            "Show a crosshair at the cursor plus live coordinates in the \
             bottom-left chip, always (not only while measuring). Snaps to \
             the grid when snap is on.",
        );
    }

    /// Settings → Hotkeys (#201): one row per rebindable action — name, current
    /// binding, Rebind. Clicking Rebind arms a capture; the next key press (with
    /// modifiers) becomes the binding and Esc cancels.
    pub(crate) fn settings_hotkeys(&mut self, ui: &mut egui::Ui) {
        // Tell the dispatch the editor is on screen this frame — a rebind
        // capture cancels the moment this stops being drawn.
        self.hotkeys_drawn = true;
        ui.label(
            egui::RichText::new("Click Rebind, then press the new key. Esc cancels.")
                .weak()
                .small(),
        );
        ui.add_space(4.0);
        egui::Grid::new("hotkeys_grid")
            .num_columns(3)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                for (action, label) in HotkeyAction::ALL {
                    ui.label(label);
                    if self.capture_action == Some(action) {
                        ui.label(
                            egui::RichText::new("press a key…")
                                .color(C_COPPER)
                                .monospace(),
                        );
                        if ui.small_button("Cancel").clicked() {
                            self.capture_action = None;
                            self.capture_conflict = None;
                        }
                    } else {
                        let binding = match self.keymap.get(action) {
                            Some(b) => format_binding(b),
                            // Preset-driven defaults until explicitly rebound:
                            // clear-measurements (#198) and cycle-units (#211).
                            None if action == HotkeyAction::CycleUnit => format!(
                                "{} (preset)",
                                format_binding(preset_unit_binding(self.input_preset))
                            ),
                            None => match self.input_preset {
                                InputPreset::Altium => "Shift+C (preset)".to_string(),
                                InputPreset::KiCad => "Esc (preset)".to_string(),
                            },
                        };
                        ui.label(egui::RichText::new(binding).monospace());
                        if ui.small_button("Rebind").clicked() {
                            self.capture_action = Some(action);
                        }
                    }
                    ui.end_row();
                }
            });
        // A rejected rebind (the key is already taken) — the capture stays
        // armed so the user can try another key.
        if let Some(msg) = &self.capture_conflict {
            ui.colored_label(C_REMOVED, msg.as_str());
        }
        ui.add_space(4.0);
        if ui
            .button("Reset to defaults")
            .on_hover_text(
                "Restore every binding, including the preset-driven \
                 clear-measurements (#198) and cycle-units (#211) keys.",
            )
            .clicked()
        {
            self.keymap = Keymap::default();
            self.capture_action = None;
            self.capture_conflict = None;
        }
    }

    /// Settings → Display: theme, rail side, and (feature build) the GPU path.
    /// The selectable values render as segmented chips (#205) — the shared
    /// `segmented` chrome, selected = copper fill — so they read as controls,
    /// clearly distinct from the plain row label. Measure units moved to the
    /// Measure section (#211) so the tool's options have one home.
    pub(crate) fn settings_display(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Theme");
            segmented(
                ui,
                &mut self.theme,
                &[(Theme::Dark, "dark"), (Theme::Light, "light")],
            );
        });
        ui.horizontal(|ui| {
            ui.label("Activity rail");
            segmented(
                ui,
                &mut self.rail_side,
                &[(RailSide::Left, "left"), (RailSide::Right, "right")],
            );
        })
        .response
        .on_hover_text("Which edge the activity rail and its panel dock to (Feature 8).");
        #[cfg(feature = "gpu-transform")]
        if self.gpu.is_some() {
            ui.checkbox(&mut self.use_gpu, "GPU base transform (experimental)")
                .on_hover_text(
                    "Transform the base layer on the GPU (#106). \
                     Off falls back to the CPU path.",
                );
        }
    }

    /// Settings → Diff: the base-copper opacity (moved here from the Layers
    /// panel, #224 — the Focus slider took its spot), the noise-filter threshold
    /// (moved off the top bar, #154), and the PDF rasterization DPI (#223).
    pub(crate) fn settings_diff(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("Base opacity")
                .small()
                .color(Color32::from_gray(150)),
        );
        // Base opacity (#12/#6): the unchanged base copper's strength, continuous
        // 0..=1. 0 hides the base; the old off/faint/strong stops are 0%/40%/80%.
        // `S` still steps those three stops.
        ui.add(
            egui::Slider::new(&mut self.base_opacity, 0.0..=1.0)
                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                // Parse the "%"-formatted text back so click-to-type round-trips
                // (without a matching parser egui's default numeric parse rejects
                // the "%" suffix and the typed value is silently dropped).
                .custom_parser(|s| {
                    s.trim()
                        .trim_end_matches('%')
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .map(|p| p / 100.0)
                }),
        )
        .on_hover_text(format!(
            "Opacity of the unchanged base copper behind the diff in Overlay (0 hides \
             it; Old/New/Split/Swipe always show the board in full); \
             {} cycles off/faint/strong.",
            format_binding(self.keymap.cycle_base)
        ));
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Noise filter")
                .small()
                .color(Color32::from_gray(150)),
        );
        // Linear range 0..=0.1 mm² (#52/#23).
        ui.add(
            egui::Slider::new(&mut self.min_area_mm2, 0.0..=0.1)
                .text("mm²")
                .fixed_decimals(4),
        )
        .on_hover_text("Drop diff regions smaller than this as noise; 0 = off.");
        // Editable field for any value beyond the slider's max (#23).
        ui.add(
            egui::DragValue::new(&mut self.min_area_mm2)
                .speed(0.001)
                .range(0.0..=f64::INFINITY)
                .fixed_decimals(4),
        )
        .on_hover_text(
            "Type or drag to set the noise filter exactly (mm²), beyond the slider's range.",
        );
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("PDF resolution")
                .small()
                .color(Color32::from_gray(150)),
        );
        // Rasterization DPI for schematic-PDF pairs (#223). A click with a PDF
        // pair loaded re-rasterizes from the retained bytes; over the caps it
        // renders lower and warns (see `set_pdf_dpi`). The CLI default stays
        // 150 (--dpi).
        let mut pick: Option<f32> = None;
        ui.horizontal(|ui| {
            ui.label("DPI");
            segmented_frame(ui, |ui| {
                for dpi in PDF_DPI_CHOICES {
                    let on = self.pdf_dpi == dpi;
                    let label = format!("{dpi:.0}");
                    let text = if on {
                        egui::RichText::new(label).color(C_CANVAS).strong()
                    } else {
                        egui::RichText::new(label)
                    };
                    if ui.selectable_label(on, text).clicked() && !on {
                        pick = Some(dpi);
                    }
                }
            });
        })
        .response
        .on_hover_text(
            "Rasterization DPI for schematic-PDF diffs. Changing it re-renders \
             the loaded pair; a page too big for the raster caps at this DPI is \
             rendered at the highest DPI that fits, with a warning.",
        );
        // The chip shows the setting; when the loaded pair had to be rendered
        // lower, say so right here too, so the chip never reads as the DPI on
        // screen when it is not.
        if let Some(pv) = &self.pdf {
            if pv.dpi != self.pdf_dpi {
                ui.label(
                    egui::RichText::new(format!(
                        "This pair is rendered at {} DPI (lowered to fit the raster caps)",
                        pv.dpi
                    ))
                    .small()
                    .color(C_COPPER),
                );
            }
        }
        if let Some(dpi) = pick {
            self.set_pdf_dpi(dpi);
        }
    }

    /// Settings → Grid: the reference grid overlay. Snap + crosshair moved to
    /// the Measure section (#211) — one home, no duplicate toggles; snapping
    /// still uses the spacing configured here.
    pub(crate) fn settings_grid(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(
            &mut self.show_grid,
            format!(
                "Show reference grid ({})",
                format_binding(self.keymap.toggle_grid)
            ),
        );
        ui.horizontal(|ui| {
            ui.label("Spacing");
            ui.add(
                egui::DragValue::new(&mut self.grid_mm)
                    .speed(0.1)
                    .range(0.01..=100.0)
                    .suffix(" mm"),
            );
        })
        .response
        .on_hover_text("Grid pitch; measure snapping (Settings › Measure) uses this spacing.");
    }

    /// Settings → Input: pan/zoom scheme matching the user's ECAD tool (#54).
    /// Values are segmented chips, distinct from the row label (#205).
    pub(crate) fn settings_input(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("ECAD preset");
            segmented(
                ui,
                &mut self.input_preset,
                &[
                    (InputPreset::Altium, "Altium"),
                    (InputPreset::KiCad, "KiCad"),
                ],
            );
        })
        .response
        .on_hover_text(
            "Pan mouse button by ECAD tool: \
             Altium = right-drag, KiCad = middle/right-drag.",
        );
        // The web viewer has no files on disk to watch (#423).
        #[cfg(not(target_arch = "wasm32"))]
        ui.checkbox(&mut self.watch_inputs, "Reload when files change")
            .on_hover_text(
                "Re-read and re-diff an opened folder, zip, PDF or set of files when it \
                 changes on disk, once it has been quiet for half a second. If the layers \
                 are the same, the camera, selected layer and visibility are kept; if a \
                 layer was added or removed, the view is reset.",
            );
    }

    /// Settings → Colours: diff colours + per-theme canvas/grid (#53/#31/#52).
    pub(crate) fn settings_colours(&mut self, ui: &mut egui::Ui) {
        // The added/removed diff colours only drive the vector board render —
        // the PDF overlay bakes its colours in the engine, so showing these in
        // PDF mode would be dead controls (#63 review). Canvas & grid below
        // still apply everywhere.
        if self.pdf.is_none() {
            Self::settings_header(ui, "Diff colours");
            // One-click palette presets (#155); the pickers below still fine-tune.
            // Rendered as segmented chips (#205) — "selected" is derived from the
            // current colours, so this uses the frame directly, not `segmented`.
            ui.horizontal(|ui| {
                ui.label("Preset");
                segmented_frame(ui, |ui| {
                    for (pal, label) in DiffPalette::ALL {
                        let (a, r) = pal.colors();
                        let active = self.col_added == a && self.col_removed == r;
                        let text = if active {
                            egui::RichText::new(label).color(C_CANVAS).strong()
                        } else {
                            egui::RichText::new(label)
                        };
                        if ui.selectable_label(active, text).clicked() {
                            self.col_added = a;
                            self.col_removed = r;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("added");
                ui.color_edit_button_srgba(&mut self.col_added);
                ui.label("removed");
                ui.color_edit_button_srgba(&mut self.col_removed);
            });
            ui.add_space(6.0);
        }
        // The pickers edit the ACTIVE theme; switch dark/light to tune the other,
        // so a charcoal canvas never bleeds into light mode.
        let theme_name = match self.theme {
            Theme::Dark => "dark",
            Theme::Light => "light",
        };
        Self::settings_header(ui, &format!("Canvas & grid ({theme_name} mode)"));
        ui.horizontal(|ui| {
            ui.label("Canvas");
            ui.color_edit_button_srgba(self.canvas_color_mut());
            ui.label("Grid");
            ui.color_edit_button_srgba(self.grid_color_mut());
        });
        if ui.button("reset canvas & grid to default").clicked() {
            self.canvas_dark = default_canvas(Theme::Dark);
            self.canvas_light = default_canvas(Theme::Light);
            self.grid_dark = default_grid(Theme::Dark);
            self.grid_light = default_grid(Theme::Light);
        }
    }

    /// Settings → Layers: one base-colour row per layer (#21). Rendered at full
    /// height — the Settings panel's own scroll handles overflow (#199), the same
    /// pattern as the Export tab's file lists (#196).
    pub(crate) fn settings_layers(&mut self, ui: &mut egui::Ui) {
        Self::settings_header(ui, "Layer base colours");
        for idx in 0..self.diff.layers.len() {
            let kind = self.diff.layers[idx].kind;
            let label = self.diff.layers[idx].name();
            ui.horizontal(|ui| {
                let mut base = resolve_base_color(idx, kind, &self.base_overrides, self.theme);
                if square_color_swatch(ui, &mut base).changed() {
                    if let Some(e) = self.base_overrides.iter_mut().find(|(i, _)| *i == idx) {
                        e.1 = base;
                    } else {
                        self.base_overrides.push((idx, base));
                    }
                }
                ui.label(label);
                if self.base_overrides.iter().any(|(i, _)| *i == idx)
                    && ui.small_button("reset").clicked()
                {
                    self.base_overrides.retain(|(i, _)| *i != idx);
                }
            });
        }
    }

    /// Active-theme canvas colour (#31). The board paints with this, so light mode
    /// keeps its own background independent of any dark-mode tuning.
    pub(crate) fn canvas_color(&self) -> Color32 {
        match self.theme {
            Theme::Dark => self.canvas_dark,
            Theme::Light => self.canvas_light,
        }
    }

    /// Mutable handle to the active-theme canvas colour, for the colour picker (#31).
    pub(crate) fn canvas_color_mut(&mut self) -> &mut Color32 {
        match self.theme {
            Theme::Dark => &mut self.canvas_dark,
            Theme::Light => &mut self.canvas_light,
        }
    }

    /// Active-theme grid colour (#31).
    pub(crate) fn grid_color(&self) -> Color32 {
        match self.theme {
            Theme::Dark => self.grid_dark,
            Theme::Light => self.grid_light,
        }
    }

    /// Mutable handle to the active-theme grid colour, for the colour picker (#31).
    pub(crate) fn grid_color_mut(&mut self) -> &mut Color32 {
        match self.theme {
            Theme::Dark => &mut self.grid_dark,
            Theme::Light => &mut self.grid_light,
        }
    }

    /// Is the canvas being dragged with a button the current input preset assigns
    /// to panning (#54)? Maps egui's per-button drag state through `pans_on`.
    pub(crate) fn dragging_pans(&self, response: &egui::Response) -> bool {
        use egui::PointerButton::{Middle, Primary, Secondary};
        [Primary, Middle, Secondary]
            .into_iter()
            .any(|b| pans_on(self.input_preset, b) && response.dragged_by(b))
    }

    /// Camera + tool input over the canvas — the swipe divider, measure clicks,
    /// drag panning, and wheel zoom/pan. Extracted from `draw_canvas` verbatim so
    /// the PDF canvas (#63) shares exactly the same feel (same divider latch, same
    /// pan buttons, same zoom anchoring). Returns whether the swipe divider is
    /// hovered or dragged, for the highlighted handle in the draw pass (#61).
    pub(crate) fn canvas_camera_input(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        rect: Rect,
    ) -> bool {
        // Swipe/curtain divider (#61): a draggable vertical wipe line. Dragging it
        // takes priority over panning, so when the pointer grabs the divider the
        // pan logic below is skipped for this frame. The handle has a few px of
        // grab tolerance and shows a horizontal-resize cursor on hover.
        let mut swipe_dragging = false;
        // Hover-or-drag on the divider (#61) — drives a heavier, highlighted handle
        // in the draw pass so it reads as grabbable.
        let mut swipe_hot = false;
        if self.mode == Mode::Swipe {
            // Generous grab band (#61): the old 6px was very hard to hit on a
            // trackpad. A wide band the full height of the divider makes it easy.
            const GRAB_PX: f32 = 16.0;
            let (_, _, div_x) = swipe_rects(rect, self.swipe_frac);
            // Hover highlight only: hover_pos is Some when the pointer is NOT pressed.
            let hovering_div = response
                .hover_pos()
                .is_some_and(|p| (p.x - div_x).abs() <= GRAB_PX);
            // LATCH the divider grab at drag START, then hold it for the whole
            // gesture. Two things have to be right (#171):
            //  - Detect the grab from press_origin (the button-DOWN point), not the
            //    drag-start point egui reports only after the drag threshold — that
            //    threshold movement could push a grab near the band edge outside the
            //    band and miss it.
            //  - Compare against the PRE-drag div_x (swipe_frac hasn't moved yet at
            //    drag-start) ONCE, then latch. div_x follows the pointer as the wipe
            //    moves, so re-checking every frame would drop the grab after GRAB_PX
            //    of travel and — since left-drag now pans — the board would pan with
            //    the wipe. The latch persists while the primary drag is held.
            if response.drag_started_by(egui::PointerButton::Primary)
                && ui
                    .input(|i| i.pointer.press_origin())
                    .is_some_and(|p| (p.x - div_x).abs() <= GRAB_PX)
            {
                self.swipe_drag = true;
            }
            if !response.dragged_by(egui::PointerButton::Primary) {
                self.swipe_drag = false;
            }
            if self.swipe_drag {
                if let Some(p) = response.interact_pointer_pos() {
                    let frac = (p.x - rect.left()) / rect.width().max(1.0);
                    self.swipe_frac = clamp_swipe_frac(frac);
                }
                swipe_dragging = true;
            }
            swipe_hot = hovering_div || self.swipe_drag;
            if swipe_hot {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
        } else {
            self.swipe_drag = false;
        }

        // Measure tool (#22): record clicks as world points (keep the last 2).
        // In measure mode only a PRIMARY click places a point; secondary
        // (right) and middle drags still pan the board (#52, fix #2) so the user
        // can reposition mid-measure. Outside measure mode, any drag pans.
        let fingers = ui
            .input(|i| i.multi_touch())
            .filter(|t| rect.contains(t.start_pos));
        if swipe_dragging {
            // Divider drag owns the pointer this frame — no panning or measuring.
        } else if let Some(touch) = fingers {
            // Two fingers zoom around the point between them, and move the board.
            let d = touch.translation_delta;
            self.cam.center[0] -= d.x as f64 / self.cam.scale;
            self.cam.center[1] += d.y as f64 / self.cam.scale; // y flipped
            let at = touch.center_pos;
            let by = f64::from(touch.zoom_delta);
            zoom_at(&mut self.cam, at, by, input_rect(self.mode, rect, at.x));
        } else if self.measure_mode {
            if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    // Map the click through the sub-rect it landed in (Split renders
                    // each half through its own sub-rect), so the placed point sits on
                    // the geometry under the cursor and cross-divider distances are
                    // right (#242).
                    let ir = input_rect(self.mode, rect, pos.x);
                    let mut w = screen_to_world(&self.cam, pos, ir);
                    // Snap the placed point to the nearest grid intersection when
                    // enabled (#51) — the click follows the already-snapped cursor.
                    if self.snap_grid {
                        w = snap_world_to_grid(w, self.grid_mm);
                    }
                    // The second click completes the pair onto the running list; the
                    // next click starts a fresh one (#50).
                    if let Some(m) = measure_click(&mut self.measure_pts, w) {
                        self.measurements.push(m);
                    }
                }
            }
            // Pan with secondary/middle drag while measuring (#52, fix #2):
            // primary-drag stays reserved for point placement.
            if response.dragged_by(egui::PointerButton::Secondary)
                || response.dragged_by(egui::PointerButton::Middle)
            {
                let d = response.drag_delta();
                self.cam.center[0] -= d.x as f64 / self.cam.scale;
                self.cam.center[1] += d.y as f64 / self.cam.scale; // y flipped
            }
        } else if self.dragging_pans(response) {
            // Pan (only when not measuring), on the button(s) the input preset
            // assigns to panning (#54).
            let d = response.drag_delta();
            self.cam.center[0] -= d.x as f64 / self.cam.scale;
            self.cam.center[1] += d.y as f64 / self.cam.scale; // y flipped
        }
        // Plain wheel = zoom (cursor-anchored); Ctrl+wheel = pan Y; Shift+wheel = pan X (G7b #12).
        // Read the RAW MouseWheel events (not smooth_scroll_delta): egui consumes
        // Ctrl+wheel into its own zoom and routes Shift+wheel to the X axis, so the
        // smoothed delta misses both modifiers. Sum the raw deltas, normalised to
        // points by unit, with the modifiers carried on each event.
        let vp_h = rect.height();
        let (raw, ctrl, shift) = ui.input(|i| {
            let mut d = egui::Vec2::ZERO;
            let (mut ctrl, mut shift) = (false, false);
            for ev in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = ev
                {
                    d += wheel_points(*unit, *delta, vp_h);
                    ctrl |= modifiers.ctrl;
                    shift |= modifiers.shift;
                }
            }
            // Clamp per-frame so a fast trackpad burst can't fling the view.
            d.x = d.x.clamp(-200.0, 200.0);
            d.y = d.y.clamp(-200.0, 200.0);
            (d, ctrl, shift)
        });
        match scroll_to_camera_action(raw.x, raw.y, ctrl, shift, 0.0015, 1.0) {
            CameraAction::Zoom(f) => {
                if let Some(ptr) = response.hover_pos() {
                    // Anchor the zoom through the sub-rect the cursor is over so the
                    // point under the pointer stays put in Split too (#242).
                    zoom_at(&mut self.cam, ptr, f, input_rect(self.mode, rect, ptr.x));
                }
            }
            // Screen px → world; y is flipped (matches drag panning).
            CameraAction::PanX(dx) => self.cam.center[0] -= dx / self.cam.scale,
            CameraAction::PanY(dy) => self.cam.center[1] += dy / self.cam.scale,
            CameraAction::None => {}
        }
        swipe_hot
    }

    pub(crate) fn draw_canvas(&mut self, ui: &mut egui::Ui) {
        let size = ui.available_size();
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = response.rect;
        // The board background uses the user-configurable canvas colour (#53),
        // defaulting to the brand board-dark.
        painter.rect_filled(rect, 0.0, self.canvas_color());

        // Fit on first show / explicit Fit. Fit frames the WHOLE board (#8),
        // not the selected layer, so selection alone never moves the camera.
        if !self.cam.fitted {
            if let Some(bb) = board_bbox(&self.diff.layers) {
                fit(&mut self.cam, bb, rect);
            }
            self.cam.fitted = true;
        }
        if self.pending_change_frame {
            if let Some(region) = self
                .diff
                .report
                .layers
                .get(self.selected)
                .and_then(|l| l.top_regions(self.change_cursor + 1).last().copied())
            {
                let frame_rect = if self.mode == Mode::Split {
                    split_rects(rect, 0.5, 6.0).0
                } else {
                    rect
                };
                frame_change(&mut self.cam, region.bbox_nm, frame_rect);
            }
            self.pending_change_frame = false;
        }
        if let Some(list) = self.objects.as_mut().filter(|l| l.go_there) {
            list.go_there = false;
            if let Some(bb) = list.boxes().map(Some).fold(None, union_bbox) {
                // A small one is shown with what is around it.
                let near = 2_000_000;
                let bb = [bb[0] - near, bb[1] - near, bb[2] + near, bb[3] + near];
                let frame_rect = match self.mode {
                    Mode::Split => split_rects(rect, 0.5, 6.0).0,
                    _ => rect,
                };
                frame_change(&mut self.cam, bb, frame_rect);
            }
        }

        // Camera + tool input (swipe divider, measure clicks, panning, wheel
        // zoom), shared with the PDF canvas (#63).
        let swipe_hot = self.canvas_camera_input(ui, &response, rect);

        // Grid overlay (#51): faint world-spaced lines, drawn UNDER the geometry.
        // The drawn pitch adapts to zoom (#195) so it never fills solid or vanishes.
        if self.show_grid {
            draw_grid(&painter, &self.cam, rect, self.grid_mm, self.grid_color());
        }

        // Build the shapes to draw, per mode.
        // Geometry is triangulated ONCE and cached in world space (G6); only the
        // cheap world→screen transform + colour/alpha/min-area cull run per frame,
        // so pan/zoom and colour edits never re-triangulate. The cache rebuilds only
        // when the GeomKey (selection inputs) changes.
        // The board outline is drawn as the faint orientation reference (Side::Full,
        // on every layer / into both split halves), NOT as a stacked base layer — so
        // its `visible_layers` bit gates that reference (`outline_effective`) and is
        // kept OUT of the stacked `visible` set below (#157: board edge is a normal
        // layer row, but it still renders faint, not as bright copper).
        let outline_visible = self
            .outline
            .is_some_and(|oi| self.visible_layers.get(oi).copied().unwrap_or(false));
        // The visible set: every layer the user has shown (#58/#59), minus the
        // outline (handled above). Split renders the active layer only (a stacked
        // old|new of many layers reads as mud), so it keys off just the selected layer
        // and falls back to it when nothing is on.
        let visible = if self.mode == Mode::Split || self.mode == Mode::Swipe {
            // Split/Swipe still force the selected layer visible (a stacked
            // old|new of many layers reads as mud, and a blank half is useless).
            vec![self.selected]
        } else {
            // The eyes rule absolutely (#224): hiding every layer leaves a truly
            // blank canvas (the "no geometry in this view" hint says so) — no
            // forced fallback. Outline-only is content: the faint reference
            // draws via `outline_effective` above.
            visible_indices(&self.visible_layers)
                .into_iter()
                .filter(|&i| Some(i) != self.outline)
                .collect()
        };
        let key = build_geom_key(
            &visible,
            self.mode,
            self.base_opacity,
            outline_visible,
            self.outline,
        );
        if geom_cache_dirty(self.cache.as_ref().map(|c| &c.key), &key) {
            self.cache = Some(build_cache(&self.diff, &key, self.outline));
        }
        // GPU path (#80/#107): upload the dense BASE geometry once, with per-vertex
        // colour, whenever the inputs change — then pan/zoom only updates a uniform,
        // so frame time is O(1) in triangle count (the HDI fix). The diff + outline
        // stay on the CPU path so they keep their LOD marker floor + noise cull
        // (#243). Overlay/Old/New only; Split/Swipe keep the full CPU path. The cache
        // borrow is dropped before we set the hash.
        #[cfg(feature = "gpu-transform")]
        {
            let pending = {
                let cache = self.cache.as_ref().expect("cache built above");
                let eligible = self.use_gpu
                    && self.gpu.is_some()
                    && matches!(self.mode, Mode::Overlay | Mode::Old | Mode::New);
                let hash = self.gpu_input_hash(cache);
                if eligible && self.gpu_hash != Some(hash) {
                    Some((self.build_gpu_tris(cache), hash))
                } else {
                    None
                }
            };
            if let Some((tris, hash)) = pending {
                if let Some(g) = &self.gpu {
                    g.upload(&tris);
                }
                self.gpu_hash = Some(hash);
                self.gpu_has_tris = !tris.is_empty();
            }
        }
        let min_area_nm2 =
            self.min_area_mm2 * etchy_core::NM_PER_MM as f64 * etchy_core::NM_PER_MM as f64;
        // Per-layer base/context colour resolver (#21) — used for both the stacked
        // overlay and the split halves.
        let theme = self.theme;
        let base_overrides = &self.base_overrides;
        let layers = &self.diff.layers;
        // Guard the outline sentinel (NO_LAYER): the Side::Full outline item isn't
        // tied to a real layer, so never index `layers` with it. The Split/Swipe
        // render path runs base_of over every item (outline included) and would panic
        // on `layers[usize::MAX]` (#61 swipe froze the app here). The outline is drawn
        // C_OUTLINE_FAINT regardless, so the returned colour is unused for it.
        let base_of = |li: usize| {
            if li == NO_LAYER {
                C_BASE
            } else {
                resolve_base_color(li, layers[li].kind, base_overrides, theme)
            }
        };
        let cache = self.cache.as_ref().expect("cache built above");
        let n;
        if self.mode == Mode::Split || self.mode == Mode::Swipe {
            // Side-by-side / curtain: old (left) and new (right), one shared camera,
            // each clipped to its side so geometry can't bleed past the divider (G4,
            // #61). Split fixes the boundary at 50/50 with a gutter; Swipe puts it at
            // the draggable `swipe_frac` with no gutter (seamless wipe).
            let swipe = self.mode == Mode::Swipe;
            let (lr, rr, div_x) = if swipe {
                swipe_rects(rect, self.swipe_frac)
            } else {
                split_rects(rect, 0.5, 6.0)
            };
            // Projection target per side. Swipe is a CURTAIN over one board: both
            // halves project through the SAME full-canvas rect so the divider bisects
            // a single board (left=old, right=new) and it reads as one board with a
            // wipe — only the clip differs. Split compares the two revs whole, so each
            // half projects into its own sub-rect (a full board per side). (#171
            // follow-up: "half and half on the dividing line" at fit.)
            let (ltarget, rtarget) = if swipe { (rect, rect) } else { (lr, rr) };
            // One mesh per side (not per item) → a single clipped draw per half,
            // matching the smooth non-split path instead of a painter per item.
            let mut lmesh = egui::epaint::Mesh::default();
            let mut rmesh = egui::epaint::Mesh::default();
            // Base boards ARE the content here, so they draw at full visibility —
            // base opacity is Overlay-only (#324, superseding #44's dimming); the
            // board outline (Side::Full) is drawn into BOTH halves for orientation — #45.
            // Split shows the active layer only, so its base colour is per-item.
            let base_t = effective_base_opacity(self.mode, self.base_opacity);
            for item in &cache.items {
                let base_col =
                    base_display_color(base_of(item.layer_index), self.canvas_color(), base_t);
                match item.side {
                    Side::Left => append_tris(&mut lmesh, &item.tris, &self.cam, ltarget, base_col),
                    Side::Right => {
                        append_tris(&mut rmesh, &item.tris, &self.cam, rtarget, base_col)
                    }
                    Side::Full => {
                        append_tris(&mut lmesh, &item.tris, &self.cam, ltarget, C_OUTLINE_FAINT);
                        append_tris(&mut rmesh, &item.tris, &self.cam, rtarget, C_OUTLINE_FAINT);
                    }
                }
            }
            let (ln, rn) = (lmesh.vertices.len(), rmesh.vertices.len());
            if !lmesh.is_empty() {
                painter.with_clip_rect(lr).add(Shape::from(lmesh));
            }
            if !rmesh.is_empty() {
                painter.with_clip_rect(rr).add(Shape::from(rmesh));
            }
            self.draw_split_chrome(&painter, rect, lr, rr, div_x, swipe, swipe_hot);
            self.last_hidden = 0;
            n = ln + rn;
        } else {
            // GPU path active this frame iff a base mesh is uploaded for the current
            // inputs (#80). When active, the GPU transforms the dense BASE geometry
            // (the O(1)/HDI win) and the CPU path still runs for the DIFF + outline,
            // with `skip_base` telling it the base is already on the GPU — so the
            // diff keeps its LOD marker floor + noise cull (#243). The diff is never
            // swept onto the GPU true-scale, which would let a sub-pixel real change
            // vanish (the #156 silent-miss class).
            #[cfg(feature = "gpu-transform")]
            let gpu_active = self.use_gpu
                && self.gpu.is_some()
                && self.gpu_hash.is_some()
                && matches!(self.mode, Mode::Overlay | Mode::Old | Mode::New);
            #[cfg(not(feature = "gpu-transform"))]
            let gpu_active = false;

            #[cfg(feature = "gpu-transform")]
            if gpu_active {
                if let Some(g) = &self.gpu {
                    painter.add(g.callback(rect, self.cam.scale, self.cam.center));
                }
            }

            // The diff + outline always run through the CPU LOD/marker/noise path;
            // when the GPU is active `skip_base` drops only the base (drawn on GPU).
            let (shapes, hidden) = transform_cache(
                cache,
                &self.cam,
                rect,
                effective_base_opacity(self.mode, self.base_opacity),
                self.selected,
                base_of,
                self.canvas_color(),
                self.col_added,
                self.col_removed,
                min_area_nm2,
                gpu_active, // skip_base: the GPU drew the base this frame
                self.focus,
            );
            self.last_hidden = hidden;
            #[cfg(feature = "gpu-transform")]
            let gpu_drew = gpu_active && self.gpu_has_tris;
            #[cfg(not(feature = "gpu-transform"))]
            let gpu_drew = false;
            // Count the GPU-drawn base as present so the "no geometry" hint doesn't
            // fire when only the diff mesh is empty — but only if the upload had
            // triangles, so an empty base mesh can't mask a blank canvas (#324).
            n = shapes.len() + usize::from(gpu_drew);
            painter.extend(shapes);
        }

        // Empty-state hint.
        if n == 0 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no geometry in this view",
                egui::FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        // In Old/New the whole board is drawn in its layer colour (not the
        // green "added") — say so, so it's not mistaken for the diff (#3). Split and
        // Swipe likewise show the RAW boards, not the computed diff, and skip the
        // noise filter — spell that out so a filtered Overlay and a raw Split aren't
        // read as disagreeing about "what changed" (#91).
        let mode_note = match self.mode {
            // #466: one set, labelled on the canvas too so a screenshot of it is
            // never mistaken for a diff with no changes.
            _ if self.single_set => Some("single set, not a diff"),
            Mode::Old => Some("showing OLD board"),
            Mode::New => Some("showing NEW board"),
            Mode::Split => {
                Some("raw boards: OLD (left) | NEW (right) — diff + noise filter apply in Overlay")
            }
            Mode::Swipe => {
                Some("raw boards, swipe OLD / NEW — diff + noise filter apply in Overlay")
            }
            Mode::Overlay => None,
        };
        if let Some(note) = mode_note {
            painter.text(
                rect.right_top() + egui::vec2(-8.0, 8.0),
                egui::Align2::RIGHT_TOP,
                note,
                egui::FontId::proportional(13.0),
                C_COPPER,
            );
        }

        // The busy per-layer status caption (layer name, status, region counts) was
        // removed from the board surface (#178) to keep it clean — but the colour
        // legend and the trust/context signals (now in the bottom-left chip stack
        // below) stay on-canvas, because those must remain visible. The underlying
        // counts (`self.last_hidden`, `layer.change`) are untouched.
        if self.mode == Mode::Overlay {
            legend(&painter, rect, self.col_added, self.col_removed);
        }

        // Board-specific chips for the bottom-left stack: the noise-filter trust
        // count (Overlay only — Split/Swipe/Old/New show raw boards and clear
        // `last_hidden`) and the single-of-many layer hint (#112; the board
        // outline is orientation context, so it's left out of the "shown" tally,
        // #157). The shared trailing pass adds the coordinate readout and the
        // measure chip around them.
        let mut extra_chips: Vec<String> = Vec::new();
        if self.mode == Mode::Overlay {
            if let Some(note) = hidden_note(self.last_hidden, self.min_area_mm2) {
                extra_chips.push(note);
            }
        }
        let shown = self
            .visible_layers
            .iter()
            .enumerate()
            .filter(|&(i, &v)| v && Some(i) != self.outline)
            .count();
        if let Some(hint) = single_layer_hint(shown, self.visible_layers.len()) {
            extra_chips.push(hint);
        }
        // Focus at 100% hides every non-selected layer — that suppression must
        // be accounted for on-canvas, like the old single-mode hint (#224
        // review: no silent misses, TRUST-1). The selected layer's own eye may
        // be off (#328), in which case every shown layer is focus-hidden.
        let selected_visible = self
            .visible_layers
            .get(self.selected)
            .copied()
            .unwrap_or(false);
        if let Some(note) = focus_note(self.focus, shown, selected_visible) {
            extra_chips.push(note);
        }
        if self.navigating_change {
            if let Some(region) = self
                .diff
                .report
                .layers
                .get(self.selected)
                .and_then(|l| l.top_regions(self.change_cursor + 1).last().copied())
            {
                let visible = self
                    .visible_layers
                    .get(self.selected)
                    .copied()
                    .unwrap_or(false)
                    || matches!(self.mode, Mode::Split | Mode::Swipe);
                if visible {
                    if self.mode == Mode::Split {
                        let (left, right, _) = split_rects(rect, 0.5, 6.0);
                        draw_change_outline(
                            &painter.with_clip_rect(left),
                            &self.cam,
                            left,
                            region.bbox_nm,
                        );
                        draw_change_outline(
                            &painter.with_clip_rect(right),
                            &self.cam,
                            right,
                            region.bbox_nm,
                        );
                    } else {
                        draw_change_outline(&painter, &self.cam, rect, region.bbox_nm);
                    }
                }
                extra_chips.push(format!(
                    "change {} / {}",
                    self.change_cursor + 1,
                    self.diff.report.layers[self.selected].regions.len()
                ));
            }
        }
        if let Some(list) = &self.objects {
            let split = split_rects(rect, 0.5, 6.0);
            let views: &[Rect] = match self.mode {
                Mode::Split => &[split.0, split.1],
                _ => &[rect],
            };
            for view in views {
                let painter = painter.with_clip_rect(*view);
                for bb in list.boxes() {
                    draw_change_outline(&painter, &self.cam, *view, bb);
                }
            }
        }
        self.canvas_trailing(&painter, &response, rect, extra_chips);
    }

    /// The divider + old/new identity chrome for Split and Swipe, shared by the
    /// board and PDF canvases (#61/#63): the copper wipe line, the swipe grab
    /// handle (heavier and brighter when hovered/dragged), and the per-half
    /// bottom-left labels (#48).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_split_chrome(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        lr: Rect,
        rr: Rect,
        div_x: f32,
        swipe: bool,
        swipe_hot: bool,
    ) {
        // The divider: a copper wipe line. In Swipe it's the draggable handle,
        // heavier and brighter when hovered/dragged (#61) so it reads as movable.
        let line_col = if swipe && swipe_hot {
            C_CREAM
        } else {
            C_COPPER
        };
        painter.line_segment(
            [
                Pos2::new(div_x, rect.top()),
                Pos2::new(div_x, rect.bottom()),
            ],
            Stroke::new(if swipe { 2.5_f32 } else { 1.5_f32 }, line_col),
        );
        if swipe {
            // A clear grab handle at mid-height: a rounded copper pill with three
            // grip lines, so the divider is an obvious, easy target (#61). It
            // brightens with a cream outline when hovered/dragged.
            let mid_y = rect.center().y;
            let handle = Rect::from_center_size(Pos2::new(div_x, mid_y), egui::vec2(12.0, 48.0));
            painter.rect_filled(handle, 6.0, C_COPPER);
            if swipe_hot {
                painter.rect_stroke(
                    handle,
                    6.0,
                    Stroke::new(1.5_f32, C_CREAM),
                    egui::StrokeKind::Outside,
                );
            }
            // Grip lines.
            for dy in [-8.0, 0.0, 8.0] {
                painter.line_segment(
                    [
                        Pos2::new(div_x - 3.0, mid_y + dy),
                        Pos2::new(div_x + 3.0, mid_y + dy),
                    ],
                    Stroke::new(1.2_f32, C_CANVAS),
                );
            }
        }
        // Labels at each half's BOTTOM-left so they don't collide with the
        // top-left per-layer caption — #48.
        for (r, txt) in [
            (lr, format!("{} (old)", self.old_label)),
            (rr, format!("{} (new)", self.new_label)),
        ] {
            painter.text(
                r.left_bottom() + egui::vec2(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                txt,
                egui::FontId::proportional(13.0),
                C_COPPER,
            );
        }
    }

    /// The trailing canvas overlays shared by the board and PDF canvases (#63):
    /// the always-on crosshair + coordinate readout (#179), the bottom-left chip
    /// stack (#193/#194 — coordinate readout bottom-most, then the caller's
    /// mode-specific chips, then the measure how-to while the tool is armed), the
    /// persistent measure rulers (#22/#50), and the canvas border.
    pub(crate) fn canvas_trailing(
        &self,
        painter: &egui::Painter,
        response: &egui::Response,
        rect: Rect,
        extra_chips: Vec<String>,
    ) {
        // Always-on crosshair + coordinate readout (#179): a snapped-cursor
        // crosshair drawn regardless of measure mode (default on). Snaps to the
        // grid when snap-to-grid is on, so what the readout shows is exactly where
        // a measure click would land. In measure mode the crosshair is always
        // drawn so the ruler stays aligned even if the standalone crosshair is
        // toggled off. The coordinate readout itself no longer chases the cursor —
        // it lives in the fixed bottom-left chip stack below (#193).
        let mut coord_txt = None;
        if self.show_crosshair || self.measure_mode {
            if let Some(ptr) = response.hover_pos() {
                // Read the cursor through the sub-rect it is over (Split projects
                // each half through its own sub-rect), so the coordinate readout and
                // the crosshair track the geometry under the pointer (#242).
                let ir = input_rect(self.mode, rect, ptr.x);
                let w_raw = screen_to_world(&self.cam, ptr, ir);
                let w = if self.snap_grid {
                    snap_world_to_grid(w_raw, self.grid_mm)
                } else {
                    w_raw
                };
                let cross_at = Pos2::new(
                    (ir.center().x as f64 + (w[0] - self.cam.center[0]) * self.cam.scale) as f32,
                    (ir.center().y as f64 - (w[1] - self.cam.center[1]) * self.cam.scale) as f32,
                );
                let cross = Stroke::new(1.0_f32, C_CROSSHAIR);
                painter.line_segment(
                    [
                        Pos2::new(rect.left(), cross_at.y),
                        Pos2::new(rect.right(), cross_at.y),
                    ],
                    cross,
                );
                painter.line_segment(
                    [
                        Pos2::new(cross_at.x, rect.top()),
                        Pos2::new(cross_at.x, rect.bottom()),
                    ],
                    cross,
                );
                // When snap is on the value is grid-quantised, so the readout says
                // "· grid" (#178) — the three decimals aren't false precision,
                // they're an on-grid point.
                let mm = etchy_core::NM_PER_MM as f64;
                coord_txt = Some(format_coord_mm(w[0] / mm, w[1] / mm, self.snap_grid));
            }
        }

        // Bottom-left chip stack (#193/#194): every trust/context chip has ONE
        // fixed home, stacked up from the corner, so nothing chases the cursor and
        // nothing is scattered across four corners. Bottom-most is the live cursor
        // readout (absent when the cursor is off-canvas — the rest slide down);
        // then the caller's mode-specific trust/context chips; then the measure
        // tool's how-to hint while the tool is armed (#22).
        let mut chips: Vec<String> = Vec::new();
        if let Some(txt) = coord_txt {
            chips.push(txt);
        }
        chips.extend(extra_chips);
        if self.measure_mode {
            // With the Measure panel gone (#211) this chip is the tool's whole
            // how-to. All three keys resolve from the live keymap/preset: the
            // units cycle (preset Q / Ctrl+U unless rebound), the list clear
            // (#198 preset unless rebound), and the toggle-off key.
            let clear_key = match self.keymap.clear_measure {
                Some(b) => format_binding(b),
                None => match self.input_preset {
                    InputPreset::Altium => "Shift+C".to_string(),
                    InputPreset::KiCad => "Esc".to_string(),
                },
            };
            chips.push(format!(
                "measure: click two points · {} units · {} clears · {} exits",
                format_binding(self.keymap.unit_binding(self.input_preset)),
                clear_key,
                format_binding(self.keymap.toggle_measure),
            ));
        }
        // Split/Swipe draw their old/new identity labels at this same corner
        // (#48) — start the chip stack above them so neither is covered.
        let label_clear = if matches!(self.mode, Mode::Split | Mode::Swipe) {
            24.0
        } else {
            0.0
        };
        let mut anchor = rect.left_bottom() + egui::vec2(8.0, -8.0 - label_clear);
        for text in &chips {
            let painted = corner_chip(painter, anchor, egui::Align2::LEFT_BOTTOM, text);
            anchor.y = painted.top() - 4.0;
        }

        // Measure tool overlay (#22/#50): completed rulers from the running list,
        // plus the in-progress point while the tool is armed. Each ruler is a
        // segment with a distance label offset off the line. The cursor crosshair
        // is drawn above (always-on, #179).
        //
        // Projection targets: in Split each half is a full board in its own sub-rect,
        // so the ruler is drawn into BOTH halves (clipped) — the same world point on
        // the OLD (left) and NEW (right) board, matching where the click landed
        // (#242). Every other mode draws once through the full canvas rect.
        let targets: Vec<Rect> = if self.mode == Mode::Split {
            let (lr, rr, _) = split_rects(rect, 0.5, 6.0);
            vec![lr, rr]
        } else {
            vec![rect]
        };
        for target in targets {
            let p = painter.with_clip_rect(target);
            // World [f64;2] → screen, matching world_to_screen's float transform.
            let w2s = |w: [f64; 2]| -> Pos2 {
                let x = target.center().x as f64 + (w[0] - self.cam.center[0]) * self.cam.scale;
                let y = target.center().y as f64 - (w[1] - self.cam.center[1]) * self.cam.scale;
                Pos2::new(x as f32, y as f32)
            };
            // Completed measurements persist on-canvas so they stay visible for
            // reference even when the tool is disarmed (#211: the canvas is their
            // only home — cleared by the preset key / a custom clear binding).
            for m in &self.measurements {
                let (dx, dy, angle) = measure_components(m.a, m.b);
                draw_ruler(
                    &p,
                    w2s(m.a),
                    w2s(m.b),
                    &format_distance(distance_mm(m.a, m.b), self.measure_unit),
                    &format_components(dx, dy, angle, self.measure_unit),
                );
            }
            if self.measure_mode {
                // In-progress: the first point of the pair (the second click completes
                // it into the list above). The how-to hint lives in the bottom-left
                // chip stack (#194).
                for w in &self.measure_pts {
                    p.circle_filled(w2s(*w), 3.0, C_COPPER);
                }
            }
        }

        // Keep a border.
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0_f32, Color32::from_gray(60)),
            StrokeKind::Inside,
        );
    }

    /// The PDF-mode canvas (#63): one page of the pair, driven by the same mode
    /// segment, camera, measure tool, grid, and chip stack as the board canvas.
    /// Old/New show that side's raster; Overlay shows the engine's diff overlay
    /// (green added / red removed / amber changed); Split shows old|new side by
    /// side; Swipe is the curtain over one page. Pixels map to millimetres via
    /// the rasterization DPI, so Fit, the grid, and MEASURE keep working in mm.
    pub(crate) fn draw_canvas_pdf(&mut self, ui: &mut egui::Ui) {
        let size = ui.available_size();
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = response.rect;
        painter.rect_filled(rect, 0.0, self.canvas_color());

        // The selected page's world bboxes (nm, via DPI). `bb` is what Fit frames
        // (the union of the two sides); each side also draws at its OWN size, so a
        // resized sheet (#262) is never stretched onto the other side's frame.
        let (sel, bb, bb_old, bb_new) = {
            let pv = self.pdf.as_ref().expect("pdf mode");
            let row = &pv.rows[pv.selected];
            (
                pv.selected,
                row.fit_bbox(pv.dpi),
                row.old_bbox(pv.dpi),
                row.new_bbox(pv.dpi),
            )
        };
        let bb_old = bb_old.unwrap_or(bb);
        let bb_new = bb_new.unwrap_or(bb);
        if !self.cam.fitted {
            fit(&mut self.cam, bb, rect);
            self.cam.fitted = true;
        }

        // Same camera/tool input pass as the board canvas: swipe divider latch,
        // measure clicks, pan buttons per input preset, wheel zoom/pan.
        let swipe_hot = self.canvas_camera_input(ui, &response, rect);

        // Grid under the page chrome (#51). The opaque page raster covers it
        // within the sheet; it still frames the page against the canvas.
        if self.show_grid {
            draw_grid(&painter, &self.cam, rect, self.grid_mm, self.grid_color());
        }

        // Textures for the selected page — uploaded once on first draw, cached
        // in the row (never re-uploaded per frame).
        let ctx = ui.ctx().clone();
        let (old_tex, new_tex, overlay_tex, presence, page_label, size_change, rounding_crop) = {
            let pv = self.pdf.as_mut().expect("pdf mode");
            let row = &mut pv.rows[sel];
            (
                row.old_texture(&ctx),
                row.new_texture(&ctx),
                row.overlay_texture(&ctx),
                row.presence,
                row.label(),
                row.size_change,
                row.rounding_crop,
            )
        };

        // A page missing on one side has no raster there — say so, loudly.
        let missing_note = |painter: &egui::Painter, target: Rect, side: &str| {
            painter.text(
                target.center(),
                egui::Align2::CENTER_CENTER,
                format!("{page_label} does not exist in the {side} revision"),
                egui::FontId::proportional(15.0),
                C_COPPER,
            );
        };
        // Each side draws in its own world bbox, so a resized sheet shows both
        // sheets at true scale instead of one stretched onto the other.
        let draw_side = |painter: &egui::Painter,
                         clip: Rect,
                         target: Rect,
                         tex: Option<egui::TextureId>,
                         side_bb: [i64; 4],
                         side: &str| match tex {
            Some(id) => draw_page_image(painter, &self.cam, clip, target, side_bb, id),
            None => missing_note(painter, target, side),
        };

        match self.mode {
            Mode::Old => draw_side(&painter, rect, rect, old_tex, bb_old, "old"),
            Mode::New => draw_side(&painter, rect, rect, new_tex, bb_new, "new"),
            Mode::Overlay => match overlay_tex {
                Some(id) => draw_page_image(&painter, &self.cam, rect, rect, bb, id),
                None if size_change.is_some() => {
                    // Resized sheet (#262): the two rasters have no pixel
                    // correspondence, so there IS no overlay. Show both sides
                    // instead of an empty canvas; the chips carry the reason.
                    let (lr, rr, div_x) = split_rects(rect, 0.5, 6.0);
                    draw_side(&painter, lr, lr, old_tex, bb_old, "old");
                    draw_side(&painter, rr, rr, new_tex, bb_new, "new");
                    self.draw_split_chrome(&painter, rect, lr, rr, div_x, false, false);
                }
                None => {
                    // Unpaired page: there is no diff to overlay — show the side
                    // that exists, with the trust note carried by the chips below.
                    let (tex, side_bb, side) = if presence == pdfview::Presence::OldOnly {
                        (old_tex, bb_old, "new")
                    } else {
                        (new_tex, bb_new, "old")
                    };
                    draw_side(&painter, rect, rect, tex, side_bb, side);
                }
            },
            Mode::Split => {
                // Side-by-side halves, one shared camera, each projected into its
                // own sub-rect (a full page per side) — same as the board split.
                let (lr, rr, div_x) = split_rects(rect, 0.5, 6.0);
                draw_side(&painter, lr, lr, old_tex, bb_old, "old");
                draw_side(&painter, rr, rr, new_tex, bb_new, "new");
                self.draw_split_chrome(&painter, rect, lr, rr, div_x, false, false);
            }
            Mode::Swipe => {
                // Curtain over ONE page: both sides project through the same
                // full-canvas rect and only the clip differs, so the divider
                // bisects a single sheet (#61 pattern).
                let (lr, rr, div_x) = swipe_rects(rect, self.swipe_frac);
                draw_side(&painter, lr, rect, old_tex, bb_old, "old");
                draw_side(&painter, rr, rect, new_tex, bb_new, "new");
                self.draw_split_chrome(&painter, rect, lr, rr, div_x, true, swipe_hot);
            }
        }

        // Mode note (top-right), matching the board canvas' language: Old/New and
        // the raw Split/Swipe views are NOT the computed diff — say so (#91).
        let mode_note = match self.mode {
            Mode::Old => Some("showing OLD page".to_string()),
            Mode::New => Some("showing NEW page".to_string()),
            Mode::Split => {
                Some("raw pages: OLD (left) | NEW (right) — diff applies in Overlay".to_string())
            }
            Mode::Swipe => Some("raw pages, swipe OLD / NEW — diff applies in Overlay".to_string()),
            // A resized sheet has no overlay to show, so Overlay falls back to the
            // two raw pages — never leave that unexplained (#262).
            Mode::Overlay => size_change
                .map(|c| format!("page size changed ({c}) — no pixel overlay, showing both pages")),
        };
        if let Some(note) = mode_note {
            painter.text(
                rect.right_top() + egui::vec2(-8.0, 8.0),
                egui::Align2::RIGHT_TOP,
                note,
                egui::FontId::proportional(13.0),
                C_COPPER,
            );
        }
        if self.mode == Mode::Overlay && size_change.is_none() {
            // The overlay raster's colours are baked by the engine (brand green /
            // red / amber) — legend those, not the user's board diff colours. A
            // resized sheet shows raw pages, so there is nothing to legend.
            pdf_legend(&painter, rect);
        }

        // PDF-specific chips: the page summary (trust — a page-count mismatch is
        // always visible) and the selected page's own presence tag.
        let mut extra_chips: Vec<String> = Vec::new();
        {
            let pv = self.pdf.as_ref().expect("pdf mode");
            extra_chips.push(format!("{page_label} · {summary}", summary = pv.summary()));
            // A content re-pairing (#249) changed WHICH sheets were compared —
            // always on screen, never inferred from the row order.
            if let Some(note) = &pv.alignment_note {
                extra_chips.push(note.clone());
            }
        }
        if let Some(tag) = presence.tag() {
            extra_chips.push(format!("{page_label} is {tag}"));
        }
        // Why a 100%-changed page shows no diff overlay (#262).
        if let Some(c) = size_change {
            extra_chips.push(format!(
                "{page_label} page size changed ({c}) — the whole sheet counts as changed"
            ));
        }
        // The two renders round a pixel apart: the same sheet size, diffed over
        // the pixels they share (#262). Stated so the cropped edge is never a
        // silent difference between what is on screen and what was compared.
        if let Some(c) = rounding_crop {
            extra_chips.push(format!(
                "{page_label} page size rounding ({c}) — same sheet size, diffed over \
                 the shared pixels"
            ));
        }
        self.canvas_trailing(&painter, &response, rect, extra_chips);
    }

    /// The Pages panel (#63): PDF mode's stand-in for the Layers panel. One row
    /// per page, changed-first, selectable like layers; pages that exist on only
    /// one side are tagged explicitly (trust). The board-only controls (view
    /// presets, base slider, eyes, colour swatches) don't apply to raster pages
    /// and are absent, not disabled.
    pub(crate) fn pdf_pages_panel_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Pages");
        let Some(pv) = &self.pdf else { return };
        ui.label(
            egui::RichText::new(format!("{} · rendered at {} DPI", pv.summary(), pv.dpi))
                .weak()
                .small(),
        );
        // The alignment chosen (#249) sits with the page list, in copper, because
        // it changes which sheets each row compares.
        if let Some(note) = &pv.alignment_note {
            ui.label(egui::RichText::new(note).small().color(C_COPPER));
        }
        // A DPI lowered to fit the raster caps (#223) is also a trust note.
        if let Some(note) = &pv.dpi_note {
            ui.label(egui::RichText::new(note).small().color(C_COPPER));
        }
        ui.separator();
        let order = pv.order.clone();
        let mut select: Option<usize> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let pv = self.pdf.as_ref().expect("pdf mode");
            for idx in order {
                let row = &pv.rows[idx];
                let name = row.label();
                let label = if row.changed {
                    egui::RichText::new(&name).strong()
                } else {
                    egui::RichText::new(&name)
                };
                let resp = ui
                    .horizontal(|ui| {
                        let r = ui.selectable_label(pv.selected == idx, label);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match row.presence.tag() {
                                // Old-only = a removed sheet, new-only = an added
                                // one — colour them like the diff itself.
                                Some(tag) => {
                                    let col = if row.presence == pdfview::Presence::OldOnly {
                                        C_REMOVED
                                    } else {
                                        C_ADDED
                                    };
                                    ui.label(egui::RichText::new(tag).small().color(col));
                                }
                                // A resized sheet is wholly changed with no changed
                                // pixels behind it — label the reason, not "100%"
                                // (#262).
                                None if row.size_change.is_some() => {
                                    ui.label(
                                        egui::RichText::new("page size changed")
                                            .small()
                                            .color(C_COPPER),
                                    )
                                    .on_hover_text(format!(
                                        "{} — the whole sheet counts as changed and it has \
                                         no pixel overlay",
                                        row.size_change.expect("checked above")
                                    ));
                                }
                                None if row.changed => {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Δ {:.2}%",
                                            row.changed_fraction * 100.0
                                        ))
                                        .small()
                                        .color(C_COPPER),
                                    );
                                }
                                None => {}
                            }
                        });
                        r
                    })
                    .inner;
                if resp.clicked() {
                    select = Some(idx);
                }
            }
        });
        if let Some(idx) = select {
            // Route through select_pdf_page so page switches clear the rulers.
            self.select_pdf_page(idx);
        }
    }

    /// The Export tab in PDF mode (#63): per-page diff-overlay PNGs through the
    /// same exportio download/save path as the board exports. Only same-size
    /// paired pages have an overlay; every page without one is named with its
    /// reason so an absent PNG is never a silent gap.
    pub(crate) fn pdf_export_panel_ui(&mut self, ui: &mut egui::Ui) {
        let (names, no_overlay, dpi) = match &self.pdf {
            Some(pv) => (
                pv.rows
                    .iter()
                    .filter(|r| r.overlay_img.is_some() && r.changed)
                    .map(|r| format!("page-{}.png", r.page))
                    .collect::<Vec<_>>(),
                pdf_no_overlay_reasons(pv),
                pv.dpi,
            ),
            None => return,
        };
        let status = self.export_msg.clone();
        let mut export = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Export");
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "Write each changed page's diff overlay as a PNG ({dpi} DPI raster)."
                ))
                .weak()
                .small(),
            );
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new(format!("Changed pages ({})", names.len()))
                    .color(C_COPPER)
                    .strong(),
            );
            ui.add_space(2.0);
            if names.is_empty() {
                ui.label(
                    egui::RichText::new("No changed pages — nothing to export.")
                        .weak()
                        .small(),
                );
            }
            Self::export_file_list(ui, &names);
            if !no_overlay.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!("No overlay for {}.", no_overlay.join("; ")))
                        .weak()
                        .small(),
                );
            }
            ui.add_space(6.0);
            if ui
                .add_enabled(!names.is_empty(), egui::Button::new("Export overlay PNGs"))
                .on_hover_text("Write a diff-overlay PNG for every changed page.")
                .clicked()
            {
                export = true;
            }
            if let Some(msg) = status {
                ui.add_space(10.0);
                ui.separator();
                ui.label(egui::RichText::new(msg).weak().small());
            }
        });
        if export {
            self.do_export_pdf();
        }
    }

    /// Encode + save the changed pages' overlay PNGs (#63), stashing the result
    /// message for the Export tab's status line (same flow as `do_export`).
    pub(crate) fn do_export_pdf(&mut self) {
        let Some(pv) = &self.pdf else { return };
        let files = match build_pdf_export(pv) {
            Ok(files) => files,
            Err(e) => {
                self.export_msg = Some(format!("export failed: {e}"));
                return;
            }
        };
        self.export_msg = Some(
            match exportio::save(&files, self.export_dir_hint().as_deref()) {
                Ok(msg) => msg,
                Err(e) => format!("export failed: {e}"),
            },
        );
    }
}

/// Why a page has no overlay PNG to export, one entry per such page. Pure over
/// the view so it is unit-testable: an absent PNG must always come with a stated
/// reason, never read as a page the tool quietly skipped.
pub(crate) fn pdf_no_overlay_reasons(pv: &PdfView) -> Vec<String> {
    pv.rows
        .iter()
        .filter(|r| r.overlay_img.is_none())
        .map(|r| match (r.size_change, r.presence.tag()) {
            (Some(c), _) => format!(
                "{}: its page size changed ({c}), so there is no pixel diff to overlay",
                r.label()
            ),
            (None, Some(tag)) => format!(
                "{} ({tag}): a sheet that exists on one side only has nothing to diff against",
                r.label()
            ),
            // Not reachable today (a same-size pair always gets an overlay), but
            // silence here would be exactly the gap this list exists to close.
            (None, None) => format!("{}: no diff overlay was produced", r.label()),
        })
        .collect()
}

/// The PDF-mode export file set (#222 regression seam): one `page-N.png` per
/// CHANGED paired page — the exact list the Export tab previews. Pure over the
/// view, so a changed pair provably yields a non-empty set in tests.
pub(crate) fn build_pdf_export(pv: &PdfView) -> anyhow::Result<Vec<exportio::ExportFile>> {
    let mut files = Vec::new();
    for row in &pv.rows {
        let Some(img) = &row.overlay_img else {
            // No overlay: an unpaired sheet or a resized one. Both are named in
            // the Export tab by pdf_no_overlay_reasons, so nothing is silent.
            continue;
        };
        if !row.changed {
            continue;
        }
        files.push(exportio::ExportFile {
            name: format!("page-{}.png", row.page),
            content: pdfview::overlay_png(img)?,
        });
    }
    Ok(files)
}
