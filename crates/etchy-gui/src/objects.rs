//! The panel with the changed objects of two KiCad boards.

use etchy_kicad::{Change, ObjectChanges, ObjectKind, Status};

use super::*;

/// The changed objects of the pair on screen, and what is chosen in the list.
pub(crate) struct ObjectList {
    /// The list, or why there is none.
    pub(crate) found: Result<ObjectChanges, String>,
    search: String,
    rows: Vec<Row>,
    /// The chosen one of the changes.
    pub(crate) chosen: Option<usize>,
    /// Move the view to it with the next frame.
    pub(crate) go_there: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    /// A kind, and how many of it are in the list below.
    Head(ObjectKind, usize),
    Change(usize),
}

impl ObjectList {
    /// `None` if one of the two is not a KiCad board.
    pub(crate) fn new(old: &LoadedBoard, new: &LoadedBoard) -> Option<Self> {
        let (old, new) = (old.kicad.as_ref()?, new.kicad.as_ref()?);
        let found = match (&old.objects, &new.objects) {
            (Ok(old), Ok(new)) => Ok(etchy_kicad::compare_objects(old, new)),
            (Err(e), _) | (_, Err(e)) => Err(e.clone()),
        };
        let mut list = Self {
            found,
            search: String::new(),
            rows: Vec::new(),
            chosen: None,
            go_there: false,
        };
        list.search_for(String::new());
        Some(list)
    }

    fn search_for(&mut self, text: String) {
        self.rows.clear();
        if let Ok(found) = &self.found {
            for kind in ObjectKind::ALL {
                let mut own: Vec<usize> = (0..found.changes.len())
                    .filter(|n| {
                        found.changes[*n].kind == kind && is_match(&found.changes[*n], &text)
                    })
                    .collect();
                own.sort_by_key(|n| found.changes[*n].status);
                if !own.is_empty() {
                    self.rows.push(Row::Head(kind, own.len()));
                    self.rows.extend(own.into_iter().map(Row::Change));
                }
            }
        }
        self.search = text;
    }

    pub(crate) fn chosen_change(&self) -> Option<&Change> {
        self.found.as_ref().ok()?.changes.get(self.chosen?)
    }

    /// Where the chosen object was and is.
    pub(crate) fn boxes(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.chosen_change()
            .into_iter()
            .flat_map(|c| c.bounds)
            .flatten()
    }
}

/// The name of a part or net, or an ID, whatever the case.
fn is_match(change: &Change, text: &str) -> bool {
    let text = text.trim().to_lowercase();
    let ids = [&change.old_id, &change.new_id].into_iter().flatten();
    let nets = change.fields.iter().filter(|f| f.field == "net");
    let mut all = [&change.name, &change.net]
        .into_iter()
        .chain(ids)
        .chain(nets.flat_map(|f| [&f.old, &f.new]));
    text.is_empty() || all.any(|own| own.to_lowercase().contains(&text))
}

/// The layer of an object: the first that changed, or else the first there is. KiCad's plots have
/// the name of the board before that of the layer.
pub(crate) fn layer_of(change: &Change, layers: &[etchy_core::LayerView]) -> Option<usize> {
    let mut names: Vec<&str> = change.layers.split(", ").collect();
    if names.contains(&"*.Cu") || names.contains(&"F&B.Cu") {
        names.extend(["F.Cu", "B.Cu"]);
    }
    let of = |name: &str| {
        let in_file = format!("-{}", name.replace('.', "_"));
        layers.iter().position(|l| {
            [&l.label_new, &l.label_old]
                .into_iter()
                .flatten()
                .any(|own| {
                    own == name
                        || own
                            .rsplit_once('.')
                            .is_some_and(|(stem, _)| stem.ends_with(&in_file))
                })
        })
    };
    let found: Vec<usize> = names.into_iter().filter_map(of).collect();
    let changed = found.iter().find(|n| layers[**n].is_changed());
    changed.or(found.first()).copied()
}

impl ViewApp {
    pub(crate) fn objects_panel_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Objects");
        let colors = [self.col_added, self.col_removed];
        let Some(list) = &mut self.objects else {
            ui.label(
                "Open two KiCad boards to see which footprints, tracks, vias and zones changed.",
            );
            return;
        };
        let found = match &list.found {
            Ok(found) => found,
            Err(e) => {
                let why = etchy_circuit::clean(e);
                ui.colored_label(C_COPPER, format!("The list can't be made: {why}"));
                return;
            }
        };
        if found.changes.is_empty() {
            ui.label("No footprint, pad, track, via or zone changed.");
            return;
        }
        ui.label(egui::RichText::new(found.totals()).weak().small());
        let mut text = list.search.clone();
        let hint = "Search for a part, net or ID";
        let field = egui::TextEdit::singleline(&mut text).hint_text(hint);
        if ui.add(field.desired_width(f32::INFINITY)).changed() {
            list.search_for(text);
        }
        let mut choose = None;
        // It always has its place, so that the rows don't move under the mouse.
        egui::Panel::bottom("chosen object")
            .exact_size(110.0)
            .show_inside(ui, |ui| {
                let Some(own) = list.chosen_change() else {
                    ui.label(egui::RichText::new("Click a row to mark it on the board.").weak());
                    return;
                };
                let has_place = own.bounds.iter().any(Option::is_some);
                let button = egui::Button::new("Show on the board");
                if ui.add_enabled(has_place, button).clicked() {
                    choose = list.chosen.map(|n| (n, true));
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let text = egui::RichText::new(etchy_circuit::clean(&own.line())).small();
                    ui.add(egui::Label::new(text).wrap());
                });
            });
        let Ok(found) = &list.found else { return };
        if list.rows.is_empty() {
            ui.label("Nothing in the list matches.");
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::both().auto_shrink(false).show_rows(
            ui,
            height,
            list.rows.len(),
            |ui, shown| {
                for row in &list.rows[shown] {
                    let n = match row {
                        Row::Head(kind, count) => {
                            let s = if *count == 1 { "" } else { "s" };
                            ui.strong(format!("{count} {}{s}", kind.name()));
                            continue;
                        }
                        Row::Change(n) => *n,
                    };
                    let change = &found.changes[n];
                    let line = etchy_circuit::clean(&change.line());
                    let color = match change.status {
                        Status::Added => colors[0],
                        Status::Removed => colors[1],
                        Status::Modified => C_COPPER,
                    };
                    ui.horizontal(|ui| {
                        // The sign is the first letter of the line.
                        let (sign, rest) = line.split_at(1);
                        ui.colored_label(color, sign);
                        let short: String = rest.chars().take(80).collect();
                        let row = ui.selectable_label(list.chosen == Some(n), short.trim());
                        if row.double_clicked() {
                            choose = Some((n, true));
                        } else if row.clicked() {
                            choose = Some((n, false));
                        }
                        row.on_hover_text(rest.trim());
                    });
                }
            },
        );
        if let Some((n, go_there)) = choose {
            self.choose_object(n, go_there);
        }
    }

    /// Marks an object and selects its layer. The view stays where it is unless asked for.
    pub(crate) fn choose_object(&mut self, n: usize, go_there: bool) {
        let Some(list) = &mut self.objects else {
            return;
        };
        list.chosen = Some(n);
        list.go_there = go_there;
        let layer = list
            .chosen_change()
            .and_then(|c| layer_of(c, &self.diff.layers));
        if let Some(layer) = layer {
            self.select(layer);
        }
        self.navigating_change = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(version: u32, body: &str) -> Vec<u8> {
        let layers = r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))"#;
        let outline = "(gr_rect (start 0 0) (end 50 50) (stroke (width 0.1) (type solid)) \
                       (fill none) (layer \"Edge.Cuts\"))";
        format!(
            "(kicad_pcb (version {version}) (generator pcbnew) (general (thickness 1.6)) {layers} \
             (setup) (net 0 \"\") (net 1 \"GND\") {outline} {body})"
        )
        .into_bytes()
    }

    fn board(label: &str, body: &str) -> LoadedBoard {
        board_from_kicad_file(
            label.into(),
            &file(20221018, body),
            false,
            crate::sources::Rules::NotGiven,
        )
        .unwrap()
    }

    fn via(x: u32) -> String {
        format!(
            "(via (at {x} 10) (size 2) (drill 1) (layers \"F.Cu\" \"B.Cu\") (net 1) (tstamp v{x}))"
        )
    }

    const TRACK: &str =
        "(segment (start 0 0) (end 5 0) (width 1) (layer \"B.Cu\") (net 1) (tstamp t))";

    #[test]
    fn a_changed_object_is_found_and_marked() {
        let (old, new) = (board("a", &via(10)), board("b", &(via(20) + TRACK)));
        let mut list = ObjectList::new(&old, &new).unwrap();
        // A track, the via that is new and the one that is gone, and a head for each kind.
        assert_eq!(list.rows.len(), 5, "{:?}", list.rows);
        list.search_for("V10".into());
        assert_eq!(list.rows.len(), 2);
        let Row::Change(n) = list.rows[1] else {
            panic!()
        };
        list.chosen = Some(n);
        // Up is up for the canvas, and down for KiCad.
        let mm = 1_000_000;
        assert_eq!(
            list.boxes().collect::<Vec<_>>(),
            [[9 * mm, -11 * mm, 11 * mm, -9 * mm]]
        );
        list.search_for("gnd".into());
        assert_eq!(list.rows.len(), 5);
        list.search_for("nothing".into());
        assert!(list.rows.is_empty());

        let diff = diff_from_sources(&old, &new).unwrap();
        let track = list
            .found
            .as_ref()
            .unwrap()
            .changes
            .iter()
            .position(|c| c.kind == ObjectKind::Track);
        let track = &list.found.as_ref().unwrap().changes[track.unwrap()];
        let at = layer_of(track, &diff.layers).unwrap();
        assert_eq!(diff.layers[at].name(), "bottom-copper");
        // As KiCad names its files.
        let mut plotted = diff.layers;
        plotted[at].label_new = Some("main-B_Cu.gbl".into());
        plotted[at].label_old = None;
        assert_eq!(layer_of(track, &plotted), Some(at));
    }

    #[test]
    fn only_kicad_boards_have_a_list() {
        let mut gerbers = board("a", "");
        gerbers.kicad = None;
        assert!(ObjectList::new(&gerbers, &board("b", "")).is_none());
    }

    #[test]
    fn dropped_boards_are_read_without_kicad() {
        let file = |x| file(20221018, &via(x));
        let files = vec![
            ("b.kicad_pcb".to_string(), file(20)),
            ("a.kicad_pcb".to_string(), file(10)),
        ];
        let Ok(DroppedSources::Pair { old, new }) = files_to_sources(files) else {
            panic!()
        };
        assert_eq!((old.label(), new.label()), ("a.kicad_pcb", "b.kicad_pcb"));
        let ComputedDiff::Board(diff, Some(list)) = compute_diff(&old, &new, 100.0, None).unwrap()
        else {
            panic!()
        };
        assert!(diff.layers.iter().any(|l| l.is_changed()));
        assert_eq!(list.found.unwrap().changes.len(), 2);
        // Nothing is said about the fill of zones, as there are none.
        let said = &diff.report.warnings;
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("Read with etchy's own reader"));
    }

    /// A board that KiCad plotted is read again if etchy had to read the other one.
    #[test]
    fn both_boards_are_read_by_the_same() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.kicad_pcb");
        std::fs::write(&path, file(20221018, &via(10))).unwrap();
        let mut plotted = board("a", "");
        plotted.kicad = Some(std::sync::Arc::new(KicadBoard {
            objects: Ok(Vec::new()),
            is_own: false,
            has_fills: false,
            rules: crate::sources::Rules::NotGiven,
            left_out: Vec::new(),
        }));
        plotted.native = Some(std::sync::Arc::new(NativeInfo {
            read_with: "KiCad 9.0.7".into(),
            left_out: Vec::new(),
            folders: Vec::new(),
            fill: Default::default(),
            design: Default::default(),
            file: path.clone(),
        }));
        let mut own = board("b", &via(10));
        own.native = Some(std::sync::Arc::new(NativeInfo {
            read_with: etchy_kicad::READER.into(),
            left_out: Vec::new(),
            folders: Vec::new(),
            fill: Default::default(),
            design: Default::default(),
            file: path.clone(),
        }));
        let (plotted, own) = (LoadedSource::Board(plotted), LoadedSource::Board(own));
        for (old, new) in [(&plotted, &own), (&own, &plotted)] {
            let ComputedDiff::Board(diff, Some(list)) =
                compute_diff(old, new, 100.0, None).unwrap()
            else {
                panic!()
            };
            assert!(!diff.layers.iter().any(|l| l.is_changed()));
            assert!(list.found.unwrap().changes.is_empty());
        }
        // It says so if it can't.
        std::fs::remove_file(&path).unwrap();
        assert!(compute_diff(&plotted, &own, 100.0, None).is_err());
    }
}
