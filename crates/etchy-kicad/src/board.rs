//! Makes the board that etchy compares out of what is drawn.

use std::sync::Arc;

use etchy_core::{placement_marker, Board, DrillKind, Layer, LayerKind as Kind, PolygonSet};

use crate::{Drawn, LayerKind};

/// The layers of a drawn board as etchy compares them, named as in KiCad.
///
/// The mask is negative, as in KiCad's Gerbers: what is drawn are its openings.
pub fn as_board(drawn: &Drawn) -> Board {
    let layer = |kind: Kind, label: String, geometry: PolygonSet| Layer {
        kind,
        label,
        geometry: Arc::new(geometry),
        negative: matches!(kind, Kind::TopMask | Kind::BottomMask),
        x2_objects: None,
        drill_tools: None,
    };
    let mut layers = Vec::new();
    for own in &drawn.layers {
        let kind = kind_of(&own.layer.kind);
        // Drawings that a board does not use are not worth a line.
        if kind == Kind::Documentation && own.geometry.is_empty() {
            continue;
        }
        let name = own.layer.internal_name.clone();
        layers.push(layer(kind, name, own.geometry.clone()));
    }
    for holes in &drawn.holes {
        let plating = match holes.is_plated {
            true => DrillKind::Plated,
            false => DrillKind::NonPlated,
        };
        let name = match holes.is_plated {
            true => "plated holes",
            false => "holes without plating",
        };
        let label = format!("{name}, {} to {}", holes.from, holes.to);
        layers.push(Layer {
            drill_tools: Some(holes.sizes.clone()),
            ..layer(Kind::Drill(plating), label, holes.geometry.clone())
        });
    }
    if !drawn.parts.is_empty() {
        let marker =
            |(at, turn): &(etchy_core::Pt, f64)| placement_marker(at.x as f64, at.y as f64, *turn);
        let markers: Vec<_> = drawn.parts.iter().map(marker).collect();
        let name = "positions of the footprints".to_string();
        layers.push(layer(Kind::Placement, name, etchy_core::merge(&markers)));
    }
    Board { layers }
}

/// Takes out the layers that are not made: drawings, and the positions of the parts, which are in
/// the list of objects. Gives the names of the drawings that have something on them.
pub fn without_drawings(board: &mut Board) -> Vec<String> {
    let is_drawing = |l: &Layer| matches!(l.kind, Kind::Documentation | Kind::Placement);
    let own = board
        .layers
        .iter()
        .filter(|l| l.kind == Kind::Documentation);
    let names = own.map(|l| l.label.clone()).collect();
    board.layers.retain(|l| !is_drawing(l));
    names
}

/// Whether a layer is not made, and so is not compared.
pub(crate) fn is_drawing(kind: &LayerKind) -> bool {
    kind_of(kind) == Kind::Documentation
}

fn kind_of(kind: &LayerKind) -> Kind {
    match kind {
        LayerKind::TopCopper => Kind::TopCopper,
        LayerKind::InnerCopper(n) => Kind::InnerCopper(*n),
        LayerKind::BottomCopper => Kind::BottomCopper,
        LayerKind::TopMask => Kind::TopMask,
        LayerKind::BottomMask => Kind::BottomMask,
        LayerKind::TopPaste => Kind::TopPaste,
        LayerKind::BottomPaste => Kind::BottomPaste,
        LayerKind::TopSilk => Kind::TopSilk,
        LayerKind::BottomSilk => Kind::BottomSilk,
        LayerKind::Outline => Kind::Outline,
        LayerKind::Fab(_)
        | LayerKind::Courtyard(_)
        | LayerKind::Adhesive(_)
        | LayerKind::User
        | LayerKind::Eco
        | LayerKind::Comments
        | LayerKind::Drawings
        | LayerKind::Margin => Kind::Documentation,
    }
}

/// Gives each board an empty layer for every one of these that only the other has. Without it
/// holes from the front to the first inner layer could be compared with holes that go through.
pub fn match_layers(old: &mut Board, new: &mut Board) {
    let missing = |from: &Board, to: &Board| -> Vec<Layer> {
        let is_there = |l: &Layer| {
            to.layers
                .iter()
                .any(|t| t.kind == l.kind && t.label == l.label)
        };
        let own = from
            .layers
            .iter()
            .filter(|l| matches!(l.kind, Kind::Drill(_) | Kind::Documentation) && !is_there(l));
        own.map(|l| Layer {
            geometry: Arc::new(PolygonSet::new(vec![])),
            drill_tools: l.drill_tools.as_ref().map(|_| Default::default()),
            ..l.clone()
        })
        .collect()
    };
    let (for_new, for_old) = (missing(old, new), missing(new, old));
    old.layers.extend(for_old);
    new.layers.extend(for_new);
}
