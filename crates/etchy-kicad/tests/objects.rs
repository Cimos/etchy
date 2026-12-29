//! Which objects of two boards are paired, and what is said about them.

use std::path::Path;

use etchy_kicad::{compare_objects, objects, parse, ObjectChanges, ObjectKind, Status};

fn list(old: &str, new: &str) -> ObjectChanges {
    list_with(["", ""], old, new)
}

/// With what the board itself says about vias.
fn list_with(setup: [&str; 2], old: &str, new: &str) -> ObjectChanges {
    let read = |setup: &str, body: &str| {
        let head = "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))";
        let layers = r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal))"#;
        let nets = r#"(net 0 "") (net 1 "GND") (net 2 "VCC")"#;
        let text = format!("{head} {layers} (setup {setup}) {nets} {body})");
        objects(&parse(text.as_bytes()).unwrap()).unwrap()
    };
    compare_objects(&read(setup[0], old), &read(setup[1], new))
}

/// Kind, status, name and the changed fields of each row.
fn rows(changes: &ObjectChanges) -> Vec<String> {
    let row = |c: &etchy_kicad::Change| {
        let fields: Vec<String> = c
            .fields
            .iter()
            .map(|f| format!("{}:{}>{}", f.field, f.old, f.new))
            .collect();
        format!(
            "{} {:?} {} [{}]",
            c.kind.name(),
            c.status,
            c.name,
            fields.join("; ")
        )
    };
    changes.changes.iter().map(row).collect()
}

fn part(reference: &str, id: &str, at: &str, side: &str, pads: &str) -> String {
    format!(
        "(footprint \"R_0603\" (layer \"{side}\") (tstamp {id}) (at {at}) \
         (fp_text reference \"{reference}\" (at 0 0) (layer \"F.SilkS\")) {pads})"
    )
}

fn pad(number: &str, id: &str, at: &str, net: &str) -> String {
    format!(
        "(pad \"{number}\" smd rect (at {at}) (size 1 1.0) (layers \"F.Cu\") {net} (tstamp {id}))"
    )
}

fn track(id: &str, from: &str, to: &str, net: u8) -> String {
    format!("(segment (start {from}) (end {to}) (width 0.2) (layer \"F.Cu\") (net {net}) (tstamp {id}))")
}

#[test]
fn a_part_that_moves_turns_and_flips_is_one_row() {
    let old = part("U1", "a", "10 20", "F.Cu", &pad("1", "p", "1 0", ""));
    // KiCad writes the turn of a pad on the board, so it changes with that of its part.
    let new = part(
        "U1",
        "a",
        "10.5 20 90",
        "B.Cu",
        &pad("1", "p", "1 0 90", ""),
    );
    assert_eq!(
        rows(&list(&old, &new)),
        ["footprint Modified U1 [position:10, 20>10.5, 20; rotation:0>90; side:F.Cu>B.Cu]"]
    );
    assert!(list(&old, &old).changes.is_empty());
    assert_eq!(list(&old, &old).unchanged, 2);
}

#[test]
fn a_part_is_found_by_its_reference_and_then_by_its_id() {
    let at = |reference: &str, id: &str, x: u8| part(reference, id, &format!("{x} 0"), "F.Cu", "");
    // Placed again with the same reference.
    assert!(rows(&list(&at("U1", "a", 1), &at("U1", "b", 1))).is_empty());
    assert_eq!(
        rows(&list(&at("U1", "a", 1), &at("U1", "b", 2))),
        ["footprint Modified U1 [position:1, 0>2, 0]"]
    );
    // Named again.
    assert_eq!(
        rows(&list(&at("U1", "a", 1), &at("U7", "a", 1))),
        ["footprint Modified U7 [reference:U1>U7]"]
    );
    // Neither fits.
    assert_eq!(
        rows(&list(&at("U1", "a", 1), &at("U7", "b", 2))),
        ["footprint Removed U1 []", "footprint Added U7 []"]
    );
    // Two with one reference are told apart by their IDs.
    let two = |x: u8| at("TP", "a", 1) + &at("TP", "b", x);
    assert_eq!(
        rows(&list(&two(5), &two(6))),
        ["footprint Modified TP [position:5, 0>6, 0]"]
    );
    // And if these are new as well, it is not known which is which.
    let other = at("TP", "c", 1) + &at("TP", "d", 6);
    let unsure = list(&two(5), &other);
    assert_eq!(
        (unsure.count(Status::Removed), unsure.count(Status::Added)),
        (1, 1)
    );
    assert_eq!(unsure.unchanged, 1);
}

#[test]
fn pads_are_paired_in_their_part() {
    let pads = |net: &str, x: &str| {
        pad("1", "p", "0 0", "(net 1 \"GND\")") + &pad("2", "q", x, net) + &pad("", "r", "9 9", "")
    };
    let old = part("R1", "a", "0 0", "F.Cu", &pads("(net 1 \"GND\")", "2 0"));
    let new = part("R1", "a", "0 0", "F.Cu", &pads("(net 2 \"VCC\")", "2.1 0"));
    assert_eq!(
        rows(&list(&old, &new)),
        ["pad Modified R1 pad 2 [net:GND>VCC; position in the part:2, 0>2.1, 0]"]
    );
    // With another reference, the pads are still the same.
    let named = new.replace("\"R1\"", "\"R2\"");
    assert_eq!(
        rows(&list(&new, &named)),
        ["footprint Modified R2 [reference:R1>R2]"]
    );
    // The pads of a part that is gone have no rows.
    assert_eq!(rows(&list(&old, "")), ["footprint Removed R1 []"]);
}

#[test]
fn tracks_go_by_their_id_and_then_by_where_they_are() {
    let one = track("a", "0 0", "5 0", 1);
    assert_eq!(
        rows(&list(&one, &track("a", "0 0", "6 0", 1))),
        ["track Modified  [end:5, 0>6, 0]"]
    );
    // Drawn again at the same place, also from the other end and with other zeros.
    assert!(rows(&list(&one, &track("b", "5.000 0", "0 0", 1))).is_empty());
    assert_eq!(
        rows(&list(&one, &track("b", "0 0", "5 0", 2))),
        ["track Modified  [net:GND>VCC]"]
    );
    // Something close is not taken for the same.
    let near = list(&one, &track("b", "0 0", "5.01 0", 1));
    assert_eq!(
        (near.count(Status::Removed), near.count(Status::Added)),
        (1, 1)
    );
    // Two on top of each other, of which one goes.
    let twice = track("a", "0 0", "5 0", 1) + &track("b", "0 0", "5 0", 1);
    assert_eq!(rows(&list(&twice, &one)), ["track Removed  []"]);
}

#[test]
fn zones_say_what_is_different_and_not_every_point() {
    let zone = |more: &str, corner: &str, fill: &str| {
        format!(
            "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (tstamp z) (min_thickness 0.2) {more} \
             (polygon (pts (xy 0 0) (xy 9 0) (xy {corner}))) \
             (filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 9 0) (xy {fill}))))"
        )
    };
    let one = zone("", "9 9", "9 9");
    assert_eq!(
        rows(&list(&one, &zone("(priority 3)", "9 9", "9 9"))),
        ["zone Modified  [priority:>3]"]
    );
    assert_eq!(
        rows(&list(&one, &zone("", "9 9", "8 9"))),
        ["zone Modified  [saved fill:>]"]
    );
    assert_eq!(
        rows(&list(&one, &zone("", "8 9", "9 9"))),
        ["zone Modified  [border:>]"]
    );
    let free = zone("(keepout (tracks not_allowed))", "9 9", "9 9");
    let kinds: Vec<ObjectKind> = list(&one, &free).changes.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [ObjectKind::Zone, ObjectKind::Keepout]);
}

/// One point of a long border is different, and so is one digit far behind the point.
#[test]
fn a_small_change_in_something_long_is_never_lost() {
    let zone = |last: &str| {
        let points: String = (0..5_000)
            .map(|n| format!("(xy {n}.5 {})", n % 7))
            .collect();
        format!("(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (tstamp z) (polygon (pts {points} (xy {last}))))")
    };
    assert!(list(&zone("1 2"), &zone("1.0 2.000")).changes.is_empty());
    assert_eq!(
        rows(&list(&zone("1 2"), &zone("1 2.000001"))),
        ["zone Modified  [border:>]"]
    );
}

#[test]
fn names_and_numbers_can_not_fill_the_memory() {
    let read = |body: String| {
        let head = "(kicad_pcb (version 20221018) (generator pcbnew) (general (thickness 1.6))";
        let layers = r#"(layers (0 "F.Cu" signal) (31 "B.Cu" signal))"#;
        objects(&parse(format!("{head} {layers} (setup) {body})").as_bytes()).unwrap())
    };
    let long = "N".repeat(100_000);
    assert!(read(format!(
        "(net 1 \"{long}\") {}",
        track("a", "0 0", "1 0", 1)
    ))
    .is_err());
    assert!(read(part(&long, "a", "0 0", "F.Cu", "")).is_err());
    // Each of these has 300 digits if it is written out.
    let huge = "1e300 ".repeat(200_000);
    let pads = pad("1", "p", "0 0", &format!("(primitives {huge})"));
    assert!(read(part("U1", "a", "0 0", "F.Cu", &pads)).is_ok());
}

#[test]
fn rows_are_in_the_order_that_a_person_counts() {
    let all: String = ["C10", "C2", "R1", "C1"]
        .iter()
        .map(|r| part(r, r, "0 0", "F.Cu", ""))
        .collect();
    let names: Vec<String> = list("", &all).changes.into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["C1", "C2", "C10", "R1"]);
}

fn real(side: &str) -> Vec<etchy_kicad::Object> {
    let path = format!("../../corpus/native/kicad/mad_rp2040/{side}/Mad_RP2040.kicad_pcb");
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    objects(&parse(&std::fs::read(path).unwrap()).unwrap()).unwrap()
}

/// The way back is the same list with old and new changed over, and it is always the same list.
#[test]
fn a_real_board_gives_the_same_list_both_ways() {
    let (old, new) = (real("old"), real("new"));
    let there = compare_objects(&old, &new);
    let back = compare_objects(&new, &old);
    assert_eq!(there, compare_objects(&old, &new));
    assert_eq!(there.unchanged, back.unchanged);
    assert_eq!(there.count(Status::Added), back.count(Status::Removed));
    assert_eq!(there.count(Status::Removed), back.count(Status::Added));
    assert_eq!(there.count(Status::Modified), back.count(Status::Modified));
    let same = compare_objects(&new, &new);
    assert!(same.changes.is_empty());
    // Everything is in the list or the same.
    let pads = 470;
    let all = new.iter().filter(|o| o.kind != ObjectKind::Setting).count() + pads;
    assert_eq!(same.unchanged, all);
    assert_eq!(
        there.unchanged + there.count(Status::Modified) + there.count(Status::Added),
        all
    );
}

/// What is known to be different between these two: six holes for screws are larger, the diodes of
/// three columns went to the nets of the rows, a connector moved and a part got another name.
#[test]
fn the_known_changes_of_a_real_board_are_in_the_list() {
    let all = compare_objects(&real("old"), &real("new"));
    let of = |kind: ObjectKind, field: &str| -> Vec<(String, String, String)> {
        let own = all.changes.iter().filter(|c| c.kind == kind);
        let own = own.flat_map(|c| c.fields.iter().map(move |f| (c, f)));
        let own = own.filter(|(_, f)| f.field == field);
        own.map(|(c, f)| (c.name.clone(), f.old.clone(), f.new.clone()))
            .collect()
    };
    let drills = of(ObjectKind::Pad, "drill");
    let screws = drills
        .iter()
        .filter(|(_, old, new)| old == "2.2" && new == "3.2");
    assert_eq!(screws.count(), 6);
    let nets = of(ObjectKind::Pad, "net");
    let diodes: Vec<_> = nets
        .iter()
        .filter(|(name, old, new)| {
            name.starts_with('D') && old.starts_with("/Col") && new.starts_with("/Row")
        })
        .collect();
    assert_eq!(diodes.len(), 12);
    let moved = of(ObjectKind::Footprint, "position");
    let one = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(moved, [one("J1", "135.3325, 46.075", "135.3325, 45.5")]);
    assert_eq!(
        of(ObjectKind::Footprint, "reference"),
        [one("U0", "U1", "U0")]
    );
}

#[test]
fn another_number_of_a_pad_is_a_change() {
    let with = |numbers: [&str; 2]| {
        let [a, b] = numbers.map(|n| pad(n, &format!("p{}", numbers[0].len()), "0 0", ""));
        part(
            "U1",
            "a",
            "5 5",
            "F.Cu",
            &(a + &b
                .replace("(at 0 0)", "(at 3 0)")
                .replace("(tstamp p", "(tstamp q")),
        )
    };
    let changes = list(&with(["1", "2"]), &with(["A", "2"]));
    assert_eq!(rows(&changes), ["pad Modified U1 pad A [number:1>A]"]);
    assert!(!list(&with(["1", "2"]), &with(["4", "3"]))
        .changes
        .is_empty());
}

#[test]
fn a_zone_of_a_part_is_in_the_list() {
    let keepout = |rule: &str, x: u8| {
        format!(
            "(zone (net 0) (net_name \"\") (layer \"F.Cu\") (tstamp k) (hatch edge 0.5) \
             (keepout (tracks {rule}) (vias allowed)) \
             (polygon (pts (xy 0 0) (xy {x} 0) (xy 9 9))))"
        )
    };
    let antenna = |zone: &str| part("AE1", "a", "5 5", "F.Cu", zone);
    let old = antenna(&keepout("not_allowed", 9));
    let gone = list(&old, &antenna(""));
    assert_eq!(rows(&gone), ["keepout Removed AE1 keepout []"]);
    let other = list(&old, &antenna(&keepout("allowed", 8)));
    let row = &rows(&other)[0];
    assert!(
        row.contains("border:>") && row.contains("kept free of:"),
        "{row}"
    );
    let copper = |net| {
        antenna(&format!(
            "(zone (net {net}) (net_name \"N{net}\") (layer \"F.Cu\") (tstamp z) \
             (polygon (pts (xy 0 0) (xy 1 0) (xy 9 9))))"
        ))
    };
    let changes = list(&copper(1), &copper(2));
    assert_eq!(rows(&changes), ["zone Modified AE1 zone [net:N1>N2]"]);
}

#[test]
fn what_the_board_says_about_vias_counts() {
    let via = |more: &str| {
        format!("(via (at 5 5) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\") {more} (net 1) (tstamp v))")
    };
    let (no, yes) = ("(capping no) (filling no)", "(capping yes) (filling yes)");
    let plain = via("");
    let changes = list_with([no, yes], &plain, &plain);
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.on_the_board(), 1);
    assert_eq!(
        changes.changes[0].line(),
        "~ vias of the board: capped none -> yes; filled none -> yes"
    );
    let sides = [
        "(plugging (front no) (back no))",
        "(plugging (front no) (back yes))",
    ];
    let changes = list_with(sides, &plain, &plain);
    assert_eq!(
        rows(&changes),
        ["setting Modified vias of the board [plugged:>yes on the back]"]
    );
    // A via can say what the board says, or something else.
    let own =
        |board: &str, from: &str, to: &str| rows(&list_with([board, board], &via(from), &via(to)));
    let none = "(filling none)";
    assert!(own(no, none, "(filling no)").is_empty());
    assert!(own(no, "", none).is_empty());
    assert_eq!(
        own(yes, none, "(filling no)"),
        ["via Modified  [filled:>no]"]
    );
    assert_eq!(
        own(no, none, "(filling yes)"),
        ["via Modified  [filled:>yes]"]
    );
    // The mask covers vias if nobody says so.
    assert!(own("", "", "(tenting front back)").is_empty());
    assert_eq!(
        own("", "", "(tenting front)"),
        ["via Modified  [covered by the mask:>no on the back]"]
    );
    // Nothing is said about boards that are the same.
    assert_eq!(list_with([yes, yes], &plain, &plain).unchanged, 1);
}

#[test]
fn what_no_layer_shows_of_a_pad_is_compared() {
    let with = |more: &str| {
        let own = pad("1", "p", "0 0", "").replace("(tstamp", &format!("{more} (tstamp"));
        part("J1", "a", "5 5", "F.Cu", &own)
    };
    for more in [
        "(property pad_prop_castellated)",
        "(thermal_gap 0.1)",
        "(thermal_bridge_width 0.3)",
        "(thermal_bridge_angle 45)",
        "(tenting (front yes) (back none))",
        "(zone_connect 2)",
        "(clearance 0.4)",
    ] {
        assert_eq!(list(&with(""), &with(more)).on_the_board(), 1, "{more}");
    }
    // KiCad 7 and 9 have another name for this one.
    let (old, new) = (
        with("(thermal_width 0.3)"),
        with("(thermal_bridge_width 0.3)"),
    );
    assert!(list(&old, &new).changes.is_empty());
}

/// KiCad writes the same board in other words with each version.
#[test]
fn saving_with_a_newer_kicad_changes_nothing() {
    let with = |layers: &str, more: &str| {
        let own = pad("1", "p", "0 0", "")
            .replace("(layers \"F.Cu\")", &format!("(layers {layers}) {more}"));
        part("J1", "a", "5 5", "F.Cu", &own)
    };
    let custom = |fill: &str| {
        format!("(primitives (gr_circle (center 0 0) (end 1 0) (width 0) (fill {fill})))")
    };
    let old = with(r#""F.Cu" "F.Paste" "F.Mask""#, &custom("solid"));
    let new = with(
        r#""F.Cu" "F.Mask" "F.Paste""#,
        &format!(
            "(remove_unused_layers no) (keep_end_layers no) {}",
            custom("yes")
        ),
    );
    assert_eq!(rows(&list(&old, &new)), [""; 0]);
    let open = with(r#""F.Cu" "F.Mask" "F.Paste""#, &custom("none"));
    assert_eq!(list(&old, &open).changes.len(), 1);
    let zone = |more: &str| {
        format!(
            "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (tstamp z) \
             (fill yes (thermal_gap 0.5) {more}) (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))))"
        )
    };
    assert!(list(&zone(""), &zone("(island_removal_mode 0)"))
        .changes
        .is_empty());
    assert_eq!(
        list(&zone(""), &zone("(island_removal_mode 1)"))
            .changes
            .len(),
        1
    );
    // The word alone means yes, as in KiCad 7.
    let (bare, yes, no) = (
        "(remove_unused_layers)",
        "(remove_unused_layers yes)",
        "(remove_unused_layers no)",
    );
    let of = |more: &str| with(r#""*.Cu""#, more);
    assert!(list(&of(bare), &of(yes)).changes.is_empty());
    assert_eq!(list(&of(bare), &of(no)).changes.len(), 1);
}

#[test]
fn a_fill_that_is_gone_is_said() {
    let zone = |fill: &str| {
        format!(
            "(zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (tstamp z) \
             (polygon (pts (xy 0 0) (xy 9 0) (xy 9 9))) {fill})"
        )
    };
    let fill = "(filled_polygon (layer \"F.Cu\") (pts (xy 0 0) (xy 9 0) (xy 9 9)))";
    let line = list(&zone(fill), &zone("")).changes[0].line();
    assert!(line.ends_with("saved fill there -> none"), "{line}");
}
