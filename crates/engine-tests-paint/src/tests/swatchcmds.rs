//! Swatches panel commands: moving swatches between colour groups, the panel menu's Add Used
//! Colors, Select All Unused, Merge, Ungroup and Sort by Kind, and colours following the
//! document's colour mode.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Node;

use crate::*;

include!("../../../engine/src/tests/support/swatchcmds.rs");

/// The swatch names of colour group `group`, or of the ungrouped swatches.
fn names(s: &Session, group: Option<&str>) -> Vec<String> {
    let d = doc(s);
    let list = match group {
        Some(g) => &d.swatch_groups.iter().find(|x| x.name == g).unwrap().swatches,
        None => &d.swatches,
    };
    list.iter().map(|w| w.name.clone()).collect()
}

#[test]
fn move_between_groups_is_one_undo_step() {
    let mut s = session();
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    // Two ungrouped colours into Brights, before its second swatch, in the order given.
    run(&mut s, "swatch.move", json!({"names": ["Orange", "Red"], "group": "Brights", "to": 1}));
    assert_eq!(names(&s, Some("Brights"))[..4], ["Bright Red", "Orange", "Red", "Bright Yellow"]);
    assert!(!names(&s, None).contains(&"Red".to_string()));
    assert_eq!(undo_len(&s), undo + 1);
    // Out of a group to the front of the ungrouped colours (`to` counts the current entries).
    run(&mut s, "swatch.move", json!({"name": "Bright Green", "to": 1}));
    assert_eq!(names(&s, None)[..3], ["[None]", "Bright Green", "White"]);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
    // Reordering within a list; past the end goes last.
    run(&mut s, "swatch.move", json!({"name": "White", "to": 999}));
    assert_eq!(names(&s, None).last().map(String::as_str), Some("White"));
}

/// A swatch or color group moved to place 2^32 goes last. A 32-bit build read the place as 0 and
/// moved it to the front.
#[test]
fn move_past_u32_goes_last() {
    let mut s = session();
    run(&mut s, "swatch.move", json!({"name": "White", "to": 1u64 << 32}));
    assert_eq!(names(&s, None).last().map(String::as_str), Some("White"));
    run(&mut s, "swatch.move", json!({"name": "Grays", "to": 1u64 << 32}));
    assert_eq!(doc(&s).swatch_groups.last().map(|g| g.name.as_str()), Some("Grays"));
}

#[test]
fn move_reorders_groups_and_refuses_bad_moves() {
    let mut s = session();
    run(&mut s, "swatch.move", json!({"name": "Brights", "to": 0}));
    let groups: Vec<&str> = doc(&s).swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["Brights", "Grays"]);
    let undo = undo_len(&s);
    for p in [
        json!({"name": "Sunset", "group": "Grays"}),
        json!({"name": "[None]"}),
        json!({"name": "Grays", "group": "Brights"}),
        json!({"names": ["Red", "Grays"]}),
        json!({"name": "Red", "group": "Nope"}),
        json!({}),
    ] {
        assert!(s.execute("swatch.move", &p).is_err(), "{p}");
    }
    assert_eq!(undo_len(&s), undo, "failed moves leave no undo step");
    assert!(doc(&s).swatch("Sunset").is_some_and(|w| matches!(w.paint, Paint::Gradient(_))));
}

fn rect_filled(s: &mut Session, fill: Value) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    let mut p = fill;
    p["ids"] = json!([id.0]);
    run(s, "paint.setFill", p);
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    id
}

fn fill(s: &Session, id: NodeId) -> Paint {
    doc(s).node(id).unwrap().appearance.fill_paint()
}

#[test]
fn add_used_colors_skips_colours_that_have_swatches() {
    let mut s = session();
    rect_filled(&mut s, json!({"color": "#123456"}));
    rect_filled(&mut s, json!({"color": "#ed1c24"}));
    rect_filled(&mut s, json!({"swatch": "Orange"}));
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.addUsedColors", json!({}));
    assert_eq!(r, json!({"added": ["R=18 G=52 B=86"], "linked": 0}), "Red and Orange are swatches already");
    assert_eq!(undo_len(&s), undo + 1);
    assert_eq!(run(&mut s, "swatch.addUsedColors", json!({}))["added"], json!([]));
    // Only the selection's colours, as global swatches its paints link to.
    let d = rect_filled(&mut s, json!({"color": "#abcdef"}));
    rect_filled(&mut s, json!({"color": "#fedcba"}));
    run(&mut s, "select.set", json!({"ids": [d.0]}));
    let r = run(&mut s, "swatch.addUsedColors", json!({"selection": true, "global": true}));
    assert_eq!(r, json!({"added": ["R=171 G=205 B=239"], "linked": 1}));
    assert_eq!(
        fill(&s, d),
        Paint::Solid { color: vectorcraft_color::Color::from_hex("#abcdef").unwrap(), swatch: Some("R=171 G=205 B=239".into()), tint: 1.0 }
    );
    assert!(doc(&s).swatch("R=171 G=205 B=239").unwrap().global);
}

/// A run that finds no new color, over all the art or the selection, records no undo step.
#[test]
fn add_used_colors_with_no_new_color_records_no_undo_step() {
    let mut s = session();
    let a = rect_filled(&mut s, json!({"color": "#123456"}));
    run(&mut s, "swatch.addUsedColors", json!({}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    for p in [json!({}), json!({"selection": true, "global": true})] {
        assert_eq!(run(&mut s, "swatch.addUsedColors", p), json!({"added": [], "linked": 0}));
        assert_eq!(undo_len(&s), undo);
        assert_eq!(*doc(&s), before);
    }
    // An empty selection is still an error, with nothing changed.
    run(&mut s, "select.set", json!({"ids": []}));
    let undo = undo_len(&s);
    assert!(s.execute("swatch.addUsedColors", &json!({"selection": true})).is_err());
    assert_eq!(undo_len(&s), undo);
}

/// Add Selected Colors while Global Edit is on links only the selected art: a member of the same
/// shape with another color keeps its color and stays unlinked, and Global Edit stays on.
#[test]
fn add_selected_colors_in_global_edit_keeps_the_other_members_colors() {
    let mut s = session();
    let a = rect_filled(&mut s, json!({"color": "#123456"}));
    let b = rect_filled(&mut s, json!({"color": "#654321"}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let r = run(&mut s, "select.globalEdit", json!({}));
    assert_eq!((r["active"].clone(), r["ids"].clone()), (json!(true), json!([a.0, b.0])), "the other rectangle is a member");
    let other = fill(&s, b);
    let undo = undo_len(&s);
    run(&mut s, "swatch.addUsedColors", json!({"selection": true, "global": true}));
    assert!(matches!(fill(&s, a), Paint::Solid { swatch: Some(_), .. }), "{:?}", fill(&s, a));
    assert_eq!(fill(&s, b), other, "the unselected member keeps its color");
    assert_eq!(undo_len(&s), undo + 1);
    assert!(s.doc().unwrap().global_edit.is_some(), "Global Edit stays on");
}

/// Give `id` the fill `p` exactly as written (a command would round or convert some colors).
fn set_fill(s: &mut Session, id: NodeId, p: Paint) {
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.set_fill(p);
}

/// Rectangles filled with repeated colors, near-equal colors that get the same name, a color and
/// its twin with a -0.0 component, a color whose name a swatch already has, and colors two
/// swatches already have (one of them through -0.0). Returns the rectangles in paint order.
fn used_colors_doc(s: &mut Session) -> Vec<NodeId> {
    run(s, "swatch.new", json!({"name": "Gray K=33", "color": "#00ff00"}));
    run(s, "swatch.new", json!({"name": "Zeroed", "color": "#0080ff"}));
    let red = doc(s).swatch("Red").unwrap().paint.color().unwrap();
    let colors = [
        Color::rgb(0.2, 0.4, 0.6),
        Color::rgb(0.2, 0.4, 0.6),
        Color::rgb(0.2, 0.4, 0.6001),
        Color::rgb(0.0, 0.4, 0.6),
        Color::rgb(-0.0, 0.4, 0.6),
        Color::gray(0.33),
        Color::gray(0.3301),
        red,
        Color::rgb(-0.0, 128.0 / 255.0, 1.0),
        Color::rgb(0.2, 0.4, 0.6001),
    ];
    colors
        .into_iter()
        .map(|c| {
            let id = rect_filled(s, json!({"color": "#000000"}));
            set_fill(s, id, Paint::solid(c));
            id
        })
        .collect()
}

const USED_NAMES: [&str; 5] = ["R=51 G=102 B=153", "R=51 G=102 B=153 2", "R=0 G=102 B=153", "Gray K=33 2", "Gray K=33 3"];

#[test]
fn add_used_colors_adds_each_new_color_once_with_free_names() {
    let mut s = session();
    used_colors_doc(&mut s);
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.addUsedColors", json!({}));
    assert_eq!(r, json!({"added": USED_NAMES, "linked": 0}));
    assert_eq!(names(&s, None)[names(&s, None).len() - 5..], USED_NAMES);
    let color = |n: &str| doc(&s).swatch(n).unwrap().paint.color().unwrap();
    assert_eq!(color("R=51 G=102 B=153 2"), Color::rgb(0.2, 0.4, 0.6001));
    assert_eq!(color("Gray K=33 3"), Color::gray(0.3301));
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
}

#[test]
fn add_used_colors_global_links_every_paint_of_a_new_color() {
    let mut s = session();
    let ids = used_colors_doc(&mut s);
    let r = run(&mut s, "swatch.addUsedColors", json!({"global": true}));
    assert_eq!(r, json!({"added": USED_NAMES, "linked": 8}));
    let link = |s: &Session, id: NodeId| match fill(s, id) {
        Paint::Solid { swatch, .. } => swatch,
        p => panic!("{p:?}"),
    };
    // The index in USED_NAMES of the swatch each rectangle links to.
    let want = [Some(0), Some(0), Some(1), Some(2), Some(2), Some(3), Some(4), None, None, Some(1)];
    let got: Vec<Option<String>> = ids.iter().map(|id| link(&s, *id)).collect();
    assert_eq!(got, want.map(|i: Option<usize>| i.map(|i| USED_NAMES[i].to_string())));
    assert!(USED_NAMES.iter().all(|n| doc(&s).swatch(n).unwrap().global));
}

/// A paint linked to Registration keeps its link when a new global swatch has the same color.
#[test]
fn add_used_colors_global_leaves_registration_links_alone() {
    let mut s = session();
    let reg_paint = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    let registration = rect_filled(&mut s, json!({"color": "#000000"}));
    set_fill(&mut s, registration, reg_paint.clone());
    let plain = rect_filled(&mut s, json!({"color": "#000000"}));
    set_fill(&mut s, plain, Paint::solid(Color::cmyk(1.0, 1.0, 1.0, 1.0)));
    let r = run(&mut s, "swatch.addUsedColors", json!({"global": true}));
    assert_eq!(r["linked"], json!(1), "{r}");
    let name = r["added"][0].as_str().unwrap().to_string();
    assert_eq!(fill(&s, registration), reg_paint);
    assert_eq!(fill(&s, plain), Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(name), tint: 1.0 });
}

/// A `swatch` that is neither a string nor null is an error in the commands that take a paint and in
/// `library.add`, also when another paint or an edit is given with it. The document, its undo
/// history and the paint for new art stay as they were.
#[test]
fn a_swatch_that_is_not_a_string_is_refused_next_to_another_paint() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Plain", "color": "#123456"}));
    let a = rect_filled(&mut s, json!({"color": "#000000"}));
    let live = run(&mut s, "livePaint.make", json!({"ids": [a.0]}))["id"].clone();
    let plain = rect_filled(&mut s, json!({"color": "#123456"}));
    let b = rect_filled(&mut s, json!({"color": "#654321"}));
    let dots = run(&mut s, "object.pattern.make", json!({"ids": [b.0], "edit": false}))["name"].clone();
    let tiled = rect_filled(&mut s, json!({"swatch": dots}));
    rect_filled(&mut s, json!({"gradient": {"kind": "linear"}}));
    let calls = [
        ("paint.setFill", json!({"swatch": 5, "color": "#ff0000"})),
        ("paint.setFill", json!({"swatch": ["Plain"], "none": true})),
        ("paint.setStroke", json!({"swatch": {}, "gradient": {}})),
        ("paint.setStroke", json!({"swatch": false, "opacity": 40})),
        ("appearance.setItem", json!({"index": 0, "swatch": 5, "opacity": 40})),
        ("livePaint.fill", json!({"group": live, "point": [5, 5], "swatch": 5})),
        ("livePaint.strokeEdge", json!({"group": live, "point": [5, 0], "swatch": 5, "width": 3})),
        ("swatch.new", json!({"name": "New", "swatch": 5})),
        ("swatch.new", json!({"colors": ["#ff0000"], "swatch": 5})),
        ("swatch.new", json!({"name": "New", "pattern": dots, "swatch": 5})),
        ("swatch.edit", json!({"name": "Plain", "paint": {"swatch": 5, "color": "#ff0000"}})),
        ("swatch.edit", json!({"name": dots, "paint": {"swatch": 5, "pattern": dots}})),
        ("shapeBuilder.merge", json!({"ids": [plain.0, b.0], "points": [[2, 5], [8, 5]], "fill": {"swatch": 5, "color": "#ff0000"}})),
        ("library.add", json!({"kind": "fillColor", "swatch": 5, "color": "#ff0000"})),
        ("library.add", json!({"kind": "fillColor", "ids": [plain.0], "swatch": 5})),
        ("library.add", json!({"kind": "graphic", "ids": [plain.0], "swatch": 5})),
        ("library.add", json!({"kind": "fillGradient", "swatch": 5})),
        ("library.add", json!({"kind": "fillPattern", "ids": [tiled.0], "swatch": 5})),
    ]
    .map(|(cmd, p)| (cmd.to_string(), p, "`swatch` must be a string".to_string()));
    let before = s.paint.clone();
    let wrong = crate::tests::not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    assert_eq!(s.paint, before);
    assert_eq!(run(&mut s, "library.list", json!({}))["libraries"], json!([]), "no library was made for a refused item");
}

/// A null `swatch` is treated as omitted. A placed gradient keeps its vector, and `span` places
/// a gradient. `paint.setFill` refuses a `tint` without a swatch, and `swatch.new` applies the
/// `tint` to the swatch linked by the current fill when it has one.
#[test]
fn a_null_swatch_reads_as_one_left_out() {
    let mut s = session();
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    let a = rect_filled(&mut s, json!({"color": "#000000"}));
    let points = json!([{"at": [2, 3], "color": "#ff0000"}, {"at": [8, 4], "color": "#0000ff"}]);
    for params in [
        json!({"gradient": {"start": [2, 3], "end": [8, 4]}}),
        json!({"gradient": {}, "span": "selection"}),
        json!({"gradient": {"kind": "freeform", "freeform": {"points": points}}}),
    ] {
        run(&mut s, "paint.setFill", params.clone());
        let want = fill(&s, a);
        assert!(matches!(&want, Paint::Gradient(g) if g.geom.is_some() || g.freeform.is_some()), "{params} places the gradient");
        run(&mut s, "edit.undo", json!({}));
        let mut with_null = params;
        with_null["swatch"] = Value::Null;
        run(&mut s, "paint.setFill", with_null);
        assert_eq!(fill(&s, a), want);
    }
    let before = (doc(&s).clone(), undo_len(&s));
    assert!(s.execute("paint.setFill", &json!({"swatch": null, "tint": 50, "color": "#ff0000"})).is_err(), "a tint without a swatch");
    assert!(s.execute("swatch.new", &json!({"swatch": null, "tint": 50})).is_err(), "a tint of a gradient fill");
    let shape = json!({"ids": [a.0], "points": [[2, 5]], "fill": {"swatch": null}});
    assert!(s.execute("shapeBuilder.merge", &shape).is_err(), "a fill that gives no paint");
    let span = s.execute("paint.setFill", &json!({"swatch": "Sunset", "span": "selection"}));
    assert!(span.is_err_and(|e| e.to_string().contains("not a swatch")), "a gradient swatch has no span");
    assert_eq!((doc(&s).clone(), undo_len(&s)), before);
    run(&mut s, "paint.setFill", json!({"swatch": "Teal"}));
    let name = run(&mut s, "swatch.new", json!({"swatch": null, "tint": 50}))["name"].as_str().unwrap().to_string();
    assert!(matches!(&doc(&s).swatch(&name).unwrap().paint, Paint::Solid { swatch: Some(l), tint, .. } if l == "Teal" && *tint == 0.5));
}

/// With a null `swatch`, `library.add` adds the same selected paint or explicit color as when
/// `swatch` is omitted.
#[test]
fn library_add_with_a_null_swatch_adds_the_same_paint() {
    let mut s = session();
    let b = rect_filled(&mut s, json!({"color": "#654321"}));
    let dots = run(&mut s, "object.pattern.make", json!({"ids": [b.0], "edit": false}))["name"].clone();
    let solid = rect_filled(&mut s, json!({"color": "#123456"}));
    let ramp = rect_filled(&mut s, json!({"gradient": {"kind": "linear"}}));
    let tiled = rect_filled(&mut s, json!({"swatch": dots}));
    let library = |s: &mut Session, p: Value| {
        run(s, "library.add", p);
        let got = run(s, "library.get", json!({}));
        run(s, "library.delete", json!({}));
        got
    };
    for params in [
        json!({"kind": "fillColor", "ids": [solid.0]}),
        json!({"kind": "fillGradient", "ids": [ramp.0]}),
        json!({"kind": "fillPattern", "ids": [tiled.0]}),
        json!({"kind": "fillColor", "color": "#abcdef"}),
    ] {
        let want = library(&mut s, params.clone());
        let mut with_null = params.clone();
        with_null["swatch"] = Value::Null;
        assert_eq!(library(&mut s, with_null), want, "{params}");
    }
}

/// A saved step plays with a null `tint` read as left out, also next to a null `swatch`. A direct
/// call refuses the null `tint`.
#[test]
fn a_saved_paint_step_with_a_null_swatch_and_tint_still_plays() {
    let mut s = session();
    let a = rect_filled(&mut s, json!({"color": "#000000"}));
    let step = json!({"ids": [a.0], "color": "#ff0000", "swatch": null, "tint": null});
    assert!(s.execute("paint.setFill", &step).is_err());
    s.replay("paint.setFill", &step).unwrap();
    assert_eq!(fill(&s, a), Paint::solid(Color::from_hex("#ff0000").unwrap()));
}

/// A pattern has no tints, with or without an entry in the Swatches panel.
#[test]
fn a_tint_of_a_pattern_without_a_swatch_entry_is_refused() {
    let mut s = session();
    let a = rect_filled(&mut s, json!({"color": "#654321"}));
    let dots = run(&mut s, "object.pattern.make", json!({"ids": [a.0], "edit": false}))["name"].as_str().unwrap().to_string();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_swatch(&dots);
    let before = (doc(&s).clone(), undo_len(&s));
    assert!(s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": dots, "tint": 50})).is_err());
    assert_eq!((doc(&s).clone(), undo_len(&s)), before);
    run(&mut s, "paint.setFill", json!({"ids": [a.0], "swatch": dots}));
    assert!(matches!(fill(&s, a), Paint::Pattern { pattern, .. } if pattern == dots));
}

#[test]
fn unused_matches_links_tints_colors_gradients_and_patterns_exactly() {
    let mut s = session();
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    run(&mut s, "swatch.new", json!({"swatch": "Teal", "tint": 40}));
    run(&mut s, "swatch.new", json!({"swatch": "Teal", "tint": 70}));
    run(&mut s, "swatch.new", json!({"name": "Zeroed", "color": "#0080ff"}));
    let teal = doc(&s).swatch("Teal").unwrap().paint.color().unwrap();
    let tinted = rect_filled(&mut s, json!({"color": "#000000"}));
    set_fill(&mut s, tinted, Paint::Solid { color: teal.tinted(0.4), swatch: Some("Teal".into()), tint: 0.4 });
    let zero = rect_filled(&mut s, json!({"color": "#000000"}));
    set_fill(&mut s, zero, Paint::solid(Color::rgb(-0.0, 128.0 / 255.0, 1.0)));
    // Sunset's gradient without a link to it, beside gradients with Sunset's stop colors and a
    // different midpoint or opacity; Ocean's with one stop moved, and Ocean's with another kind,
    // method or dither.
    let gradient = |s: &Session, n: &str| match &doc(s).swatch(n).unwrap().paint {
        Paint::Gradient(g) => g.gradient.clone(),
        p => panic!("{p:?}"),
    };
    let sunset = gradient(&s, "Sunset");
    let (mut midpoint, mut opacity) = (sunset.clone(), sunset.clone());
    midpoint.stops[0].midpoint = 0.3;
    opacity.stops[1].opacity = 0.5;
    let ocean = gradient(&s, "Ocean");
    let (mut moved, mut radial, mut perceptual, mut dither) = (ocean.clone(), ocean.clone(), ocean.clone(), ocean);
    moved.stops[0].offset += 0.25;
    radial.kind = vectorcraft_color::GradientKind::Radial;
    perceptual.method = vectorcraft_color::GradientMethod::Perceptual;
    dither.dither = true;
    for g in [midpoint, sunset.clone(), opacity, sunset, moved, radial, perceptual, dither] {
        let id = rect_filled(&mut s, json!({"color": "#000000"}));
        set_fill(&mut s, id, Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g))));
    }
    let r = rect_filled(&mut s, json!({"color": "#ff0000"}));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    rect_filled(&mut s, json!({"swatch": "Dots"}));
    let names = run(&mut s, "swatch.unused", json!({}))["names"].clone();
    let names: Vec<&str> = names.as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for used in ["Teal", "Teal 40%", "Zeroed", "Sunset", "Dots"] {
        assert!(!names.contains(&used), "{used} is used: {names:?}");
    }
    for unused in ["Teal 70%", "Ocean", "Orange", "Red"] {
        assert!(names.contains(&unused), "{unused} is unused: {names:?}");
    }
}

/// While a pattern is edited, the tile that Cancel puts back uses its swatches: those of its fills and those
/// that the settings of its effects name.
#[test]
fn the_tile_that_canceling_pattern_editing_puts_back_uses_its_swatches() {
    use vectorcraft_doc::{PatternDef, PatternEdit};

    let mut s = session();
    for (name, color) in [("Filled", "#123456"), ("Toned", "#654321")] {
        run(&mut s, "swatch.new", json!({"name": name, "color": color, "global": true}));
    }
    let tile = rect_filled(&mut s, json!({"swatch": "Filled"}));
    s.edit("Keep the tile as it was", |d, _| {
        let mut art = d.remove(tile).unwrap();
        let toned = vectorcraft_doc::Effect { id: "addon.color.duotone".into(), params: json!({"tones": [{"swatch": "Toned"}]}), visible: true };
        std::sync::Arc::make_mut(&mut art).appearance.effects.push(toned);
        let original = PatternDef::new("Editing", vec![art]);
        d.pattern_edit = Some(PatternEdit { pattern: "Editing".into(), layer: NodeId(0), original: Some(original) });
        Ok(())
    })
    .unwrap();
    let listed = |s: &mut Session| {
        let names = run(s, "swatch.unused", json!({}))["names"].clone();
        ["Filled", "Toned"].map(|name| names.as_array().unwrap().contains(&json!(name)))
    };
    assert_eq!(listed(&mut s), [false, false]);
    s.edit("Leave pattern editing", |d, _| {
        d.pattern_edit = None;
        Ok(())
    })
    .unwrap();
    assert_eq!(listed(&mut s), [true, true]);
}

/// Art painted with a gradient swatch's stops uses the swatch only when its midpoints are drawn with
/// the swatch's curve.
#[test]
fn unused_tells_midpoint_curves_apart() {
    let gradient = |curve: &str| {
        let stops = json!([{"offset": 0, "color": "#112233", "midpoint": 0.3}, {"offset": 1, "color": "#ddeeff"}]);
        json!({"kind": "linear", "midpoints": curve, "stops": stops})
    };
    for (art, unused) in [("smooth", false), ("straight", true)] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Fade", "gradient": gradient("smooth")}));
        rect_filled(&mut s, json!({"gradient": gradient(art)}));
        let names = run(&mut s, "swatch.unused", json!({}))["names"].clone();
        assert_eq!(names.as_array().unwrap().contains(&json!("Fade")), unused, "{art}: {names}");
    }
}

#[test]
fn new_swatches_from_colors_are_numbered_after_names_already_taken() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "R=255 G=0 B=0 2", "color": "#0000ff"}));
    run(&mut s, "swatch.newGroup", json!({"name": "Mine"}));
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    // Near-equal colors with the same name, and a Lab color and its twin with a -0.0 component.
    let colors = json!([
        "#ff0000",
        "#ff0000",
        "#ff0000",
        "#00ff00",
        "#00ff00",
        [0.2, 0.4, 0.6],
        [0.2, 0.4, 0.6001],
        {"l": 50, "a": 0.0, "b": 0},
        {"l": 50, "a": -0.0, "b": 0}
    ]);
    let r = run(&mut s, "swatch.new", json!({ "colors": colors }));
    let want = [
        "R=255 G=0 B=0",
        "R=255 G=0 B=0 3",
        "R=255 G=0 B=0 4",
        "R=0 G=255 B=0",
        "R=0 G=255 B=0 2",
        "R=51 G=102 B=153",
        "R=51 G=102 B=153 2",
        "L=50 a=0 b=0",
        "L=50 a=0 b=0 2",
    ];
    assert_eq!(r, json!({"name": want[0], "names": want}));
    assert_eq!(names(&s, None)[names(&s, None).len() - want.len()..], want);
    assert!(matches!(doc(&s).swatch("L=50 a=0 b=0 2").unwrap().paint.color(), Some(Color::Lab { a, .. }) if a.is_sign_negative()));
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
    let r = run(&mut s, "swatch.new", json!({"colors": ["#ff0000", "#ff0000", "#ff0000"]}));
    assert_eq!(r["names"], json!(["R=255 G=0 B=0", "R=255 G=0 B=0 3", "R=255 G=0 B=0 4"]));
    let r = run(&mut s, "swatch.new", json!({"colors": ["#ff0000", "#ff0000"], "group": "Mine"}));
    assert_eq!(r["names"], json!(["R=255 G=0 B=0 5", "R=255 G=0 B=0 6"]));
    assert_eq!(names(&s, Some("Mine")), ["R=255 G=0 B=0 5", "R=255 G=0 B=0 6"]);
}

#[test]
fn new_color_group_numbers_its_colors_after_the_group_and_its_moved_swatches() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "R=255 G=0 B=0 2", "color": "#0000ff"}));
    let r = run(
        &mut s,
        "swatch.newGroup",
        json!({"name": "R=255 G=0 B=0", "swatches": ["R=255 G=0 B=0 2"], "colors": ["#ff0000", "#ff0000", "#00ff00", "#ff0000"]}),
    );
    let want = ["R=255 G=0 B=0 2", "R=255 G=0 B=0 3", "R=255 G=0 B=0 4", "R=0 G=255 B=0", "R=255 G=0 B=0 5"];
    assert_eq!(r, json!({"name": "R=255 G=0 B=0", "swatches": want, "linked": 0}));
}

/// New Color Group from artwork lists each color once in paint order: a repeat and a twin with a
/// -0.0 component are the same color, near-equal colors with the same name are numbered after the
/// names already taken, and a paint linked to Registration brings no color. One undo step.
#[test]
fn new_color_group_from_artwork_lists_each_color_once_with_free_names() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "R=0 G=102 B=153", "color": "#00ff00"}));
    let colors = [
        Color::rgb(0.2, 0.4, 0.6),
        Color::rgb(0.0, 0.4, 0.6),
        Color::rgb(0.2, 0.4, 0.6001),
        Color::rgb(-0.0, 0.4, 0.6),
        Color::rgb(0.2, 0.4, 0.6),
        Color::lab(50.0, 0.0, 0.0),
        Color::lab(50.0, -0.0, 0.0),
        Color::lab(50.0, 0.0001, 0.0),
    ];
    let mut ids: Vec<u64> = vec![];
    for c in colors {
        let id = rect_filled(&mut s, json!({"color": "#000000"}));
        set_fill(&mut s, id, Paint::solid(c));
        ids.push(id.0);
    }
    let registration = rect_filled(&mut s, json!({"color": "#000000"}));
    let reg_paint = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
    set_fill(&mut s, registration, reg_paint);
    ids.push(registration.0);
    run(&mut s, "select.set", json!({ "ids": ids }));
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.newGroup", json!({"name": "R=51 G=102 B=153 2", "fromArtwork": true}));
    let want = ["R=51 G=102 B=153", "R=0 G=102 B=153 2", "R=51 G=102 B=153 3", "L=50 a=0 b=0", "L=50 a=0 b=0 2"];
    assert_eq!(r, json!({"name": "R=51 G=102 B=153 2", "swatches": want, "linked": 8}));
    assert_eq!(names(&s, Some("R=51 G=102 B=153 2")), want);
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
}

/// New Color Group takes the named solid swatches in the order given. A name listed twice takes
/// the next swatch of that name, found ungrouped first and then in each colour group, and the
/// lists the swatches leave keep their order. Gradients and names no swatch has take nothing.
#[test]
fn new_color_group_takes_named_swatches_in_order_from_every_list() {
    let mut s = session();
    let twin = vectorcraft_color::Swatch { name: "Red".into(), paint: Paint::solid(Color::rgb(0.5, 0.0, 0.0)), global: false, spot: false };
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc)
        .swatch_groups
        .iter_mut()
        .find(|g| g.name == "Brights")
        .unwrap()
        .swatches
        .push(twin.clone());
    let red = doc(&s).swatch("Red").cloned().unwrap();
    let mut ungrouped = names(&s, None);
    let mut brights = names(&s, Some("Brights"));
    let r = run(&mut s, "swatch.newGroup", json!({"name": "Mine", "swatches": ["Red", "Orange", "Sunset", "Red", "Missing", "Bright Red"]}));
    assert_eq!(r["swatches"], json!(["Red", "Orange", "Red", "Bright Red"]));
    let group = &doc(&s).swatch_groups.iter().find(|g| g.name == "Mine").unwrap().swatches;
    assert_eq!(group[0], red);
    assert_eq!(group[2], twin);
    ungrouped.retain(|n| n != "Red" && n != "Orange");
    brights.retain(|n| n != "Red" && n != "Bright Red");
    assert_eq!(names(&s, None), ungrouped);
    assert_eq!(names(&s, Some("Brights")), brights);
    assert!(doc(&s).swatch("Sunset").is_some());
}

#[test]
fn edit_color_group_numbers_extra_colors_after_the_names_it_keeps() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": ["#ff0000", "#00ff00", "#0000ff"]}));
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    // Near-equal colors with the same name, and a Lab color and its twin with a -0.0 component.
    let colors = json!([
        "#0000ff",
        "#ff0000",
        "#ff0000",
        "#ff0000",
        "#ff0000",
        "#00ff00",
        [0.2, 0.4, 0.6],
        [0.2, 0.4, 0.6001],
        {"l": 50, "a": 0.0, "b": 0},
        {"l": 50, "a": -0.0, "b": 0}
    ]);
    let r = run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": colors, "rename": "R=255 G=0 B=0 2"}));
    let want = [
        "R=255 G=0 B=0",
        "R=0 G=255 B=0",
        "R=0 G=0 B=255",
        "R=255 G=0 B=0 3",
        "R=255 G=0 B=0 4",
        "R=0 G=255 B=0 2",
        "R=51 G=102 B=153",
        "R=51 G=102 B=153 2",
        "L=50 a=0 b=0",
        "L=50 a=0 b=0 2",
    ];
    assert_eq!(r, json!({"name": "R=255 G=0 B=0 2", "swatches": want, "relinked": 0}));
    assert_eq!(names(&s, Some("R=255 G=0 B=0 2")), want);
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
}

/// The gradient swatch that fill `p` names.
fn gradient_swatch(p: &Paint) -> Option<&str> {
    match p {
        Paint::Gradient(g) => g.swatch.as_deref(),
        p => panic!("not a gradient: {p:?}"),
    }
}

/// Art and new-art paint given a gradient swatch of a color group keep the gradient and drop the swatch's name when the
/// group's edit removes the swatch or turns it into a color.
#[test]
fn edit_color_group_unlinks_paints_from_a_gradient_swatch_it_replaces() {
    for color in [json!(null), json!("#336699")] {
        let mut s = session();
        run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": ["#123456"]}));
        s.edit("Group", |d, _| {
            let at = d.swatches.iter().position(|w| w.name == "Sunset").unwrap();
            let sunset = d.swatches.remove(at);
            d.swatch_groups.iter_mut().find(|g| g.name == "Mine").unwrap().swatches.push(sunset);
            Ok(())
        })
        .unwrap();
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "paint.setFill", json!({"swatch": "Sunset"}));
        let art = |s: &Session| doc(s).node(id).unwrap().appearance.fill_paint();
        let Paint::Gradient(before) = art(&s) else { panic!("a gradient fill") };
        assert_eq!((before.swatch.as_deref(), gradient_swatch(&s.paint.fill)), (Some("Sunset"), Some("Sunset")), "{color}: named at first");

        let r = run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": ["#123456", color]}));
        assert_eq!(r["relinked"], 1, "{color}");
        let mut unnamed = before.clone();
        unnamed.swatch = None;
        assert_eq!(art(&s), Paint::Gradient(unnamed), "{color}: the art keeps its gradient");
        assert_eq!(gradient_swatch(&s.paint.fill), None, "{color}: new art too");

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(art(&s), Paint::Gradient(before), "{color}: undone");
    }
}

/// `swatch.editGroup` with the group's own colors, in order, and its own name (or a blank one)
/// records no undo step; a new order, a new color or a new name records one.
#[test]
fn edit_color_group_with_its_own_colors_records_no_undo_step() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": ["#ff0000", "#00ff00"], "keepModel": true}));
    let undo = undo_len(&s);
    for p in [
        json!({"group": "Mine", "colors": ["#ff0000", "#00ff00"]}),
        json!({"group": "Mine", "colors": ["#ff0000", "#00ff00"], "rename": "Mine"}),
        json!({"group": "Mine", "colors": ["#ff0000", "#00ff00"], "rename": " "}),
    ] {
        let r = run(&mut s, "swatch.editGroup", p.clone());
        assert_eq!(r, json!({"name": "Mine", "swatches": ["R=255 G=0 B=0", "R=0 G=255 B=0"], "relinked": 0}), "{p}");
        assert_eq!(undo_len(&s), undo, "{p}: no undo step");
    }
    run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": ["#00ff00", "#ff0000"]}));
    assert_eq!(undo_len(&s), undo + 1, "a new order is a step");
    run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": ["#00ff00", "#ff0000"], "rename": "Yours"}));
    assert_eq!(undo_len(&s), undo + 2, "a new name is a step");
}

/// `swatch.editGroup` with the color keys of the group's own colors records no undo step when a
/// color lies between the keys' steps, and a rename keeps that color unrounded; a color given as a
/// value is taken as it is.
#[test]
fn edit_color_group_with_its_own_color_keys_keeps_the_colors() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": [{"c": 60.005, "m": 0, "y": 0, "k": 0}, "#00ff00"], "keepModel": true}));
    let colors = |s: &Session| -> Vec<Color> {
        doc(s).swatch_groups.iter().find(|g| g.name == "Mine" || g.name == "Yours").unwrap().swatches.iter().filter_map(|w| w.paint.color()).collect()
    };
    let own = colors(&s);
    let keys: Vec<String> = own.iter().map(|c| vectorcraft_color::recolor::ColorKey::of(c).to_string()).collect();
    assert_ne!(crate::cmd::color_value(&json!(keys[0])), Some(own[0]), "the key rounds the color");
    let undo = undo_len(&s);
    run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": keys}));
    assert_eq!(undo_len(&s), undo, "the group's own colors record no step");
    run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": keys, "rename": "Yours"}));
    assert_eq!(undo_len(&s), undo + 1, "a new name is a step");
    assert_eq!(colors(&s), own, "the colors are kept unrounded");
    // A color given as a value, not a key, is taken exactly, also within a key's step.
    let Color::Cmyk { c, .. } = own[0] else { panic!("a CMYK swatch: {:?}", own[0]) };
    let nudged = Color::cmyk(c - 0.000_002, 0.0, 0.0, 0.0);
    assert_eq!(vectorcraft_color::recolor::ColorKey::of(&nudged), vectorcraft_color::recolor::ColorKey::of(&own[0]));
    let p = json!({"group": "Yours", "colors": [{"c": c - 0.000_002, "m": 0, "y": 0, "k": 0}, "#00ff00"], "keepModel": true});
    run(&mut s, "swatch.editGroup", p);
    assert_eq!(undo_len(&s), undo + 2, "a new value is a step");
    assert_eq!(colors(&s)[0], nudged);
}

/// `swatch.edit` with the swatch's own name, color, mode and flags, or with the paint a gradient swatch has, records no
/// undo step; another name, color, mode or flag is one.
#[test]
fn editing_a_swatch_to_what_it_is_records_no_step() {
    let mut s = session();
    let color = json!({"model": "cmyk", "c": 0.1, "m": 0.9, "y": 0.7, "k": 0.4});
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": color, "global": true}));
    let r = rect_filled(&mut s, json!({"swatch": "Ink"}));
    let Paint::Gradient(sunset) = doc(&s).swatch("Sunset").unwrap().paint.clone() else { panic!("a gradient swatch") };
    let gradient = json!({"name": "Sunset", "paint": {"gradient": vectorcraft_tools::params::gradient_params(&sunset), "keepModel": true}});
    run(&mut s, "swatch.edit", gradient.clone());
    let undo = undo_len(&s);
    run(&mut s, "swatch.edit", gradient);
    let own = json!({"name": "Ink", "newName": "Ink", "color": color, "mode": "cmyk", "global": true, "spot": false});
    assert_eq!(run(&mut s, "swatch.edit", own.clone()), json!({"name": "Ink", "relinked": 0}));
    assert_eq!(undo_len(&s), undo);
    for (key, value) in [("mode", json!("rgb")), ("color", json!("#00ff00")), ("spot", json!(true)), ("newName", json!("Deep Ink"))] {
        let mut p = own.clone();
        p[key] = value;
        run(&mut s, "swatch.edit", p);
        assert_eq!(undo_len(&s), undo + 1, "{key} is a step");
        run(&mut s, "edit.undo", json!({}));
    }
    let linked = fill(&s, r);
    assert!(matches!(&linked, Paint::Solid { swatch: Some(name), .. } if name == "Ink"), "the art stays linked");
    // Linked art that shows another color than its swatch takes the swatch's color, as a step.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.map_solid_paints(&mut |c, link, _| {
        let ink = link.as_deref() == Some("Ink");
        if ink {
            *c = Color::cmyk(0.0, 0.5, 0.0, 0.0);
        }
        ink
    });
    assert_ne!(fill(&s, r), linked);
    assert_eq!(run(&mut s, "swatch.edit", own)["relinked"], 1);
    assert_eq!((fill(&s, r), undo_len(&s)), (linked, undo + 1));
}

#[test]
fn edit_color_group_with_a_null_removes_that_swatch() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": ["#ff0000", "#00ff00", "#0000ff"], "keepModel": true}));
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": ["#ff0000", null, "#0000ff"]}));
    assert_eq!(r["swatches"], json!(["R=255 G=0 B=0", "R=0 G=0 B=255"]));
    assert_eq!(names(&s, Some("Mine")), ["R=255 G=0 B=0", "R=0 G=0 B=255"]);
    assert_eq!(undo_len(&s), undo + 1, "a removed swatch is a step");
    run(&mut s, "swatch.editGroup", json!({"group": "Mine", "colors": ["#ff0000", "#0000ff", null]}));
    assert_eq!(undo_len(&s), undo + 1, "a null past the swatches removes nothing and records no step");
    assert!(s.execute("swatch.editGroup", &json!({"group": "Mine", "colors": ["#ff0000", "nope"]})).is_err());
}

/// A session with the global swatch "Ink" (red) and two tint swatches of it: "Ink 70%", ungrouped,
/// and "Ink 40%", in the group "Inks" ahead of its base.
fn ink_group() -> Session {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"swatch": "Ink", "tint": 70}));
    run(&mut s, "swatch.new", json!({"swatch": "Ink", "tint": 40}));
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink 40%", "Ink"]}));
    assert_eq!(names(&s, Some("Inks")), ["Ink 40%", "Ink"]);
    s
}

fn swatch_paint(s: &Session, name: &str) -> Paint {
    doc(s).swatch(name).unwrap().paint.clone()
}

/// `swatch.editGroup` gives each swatch the color at its place: a tint swatch given the color it
/// has keeps it, unlinked, when its base takes another color. A tint swatch outside the group and
/// art linked to the base follow the base.
#[test]
fn edit_color_group_keeps_the_color_given_to_a_tint_swatch() {
    let mut s = ink_group();
    let art = rect_filled(&mut s, json!({"swatch": "Ink", "tint": 40}));
    let ink_tint = |color: Color, tint: f32| Paint::Solid { color: color.tinted(tint), swatch: Some("Ink".into()), tint };
    let (red, blue) = (Color::from_hex("#ff0000").unwrap(), Color::from_hex("#0000ff").unwrap());
    let own = red.tinted(0.4);
    assert_eq!(swatch_paint(&s, "Ink 40%"), ink_tint(red, 0.4));
    let key = vectorcraft_color::recolor::ColorKey::of(&own).to_string();
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.editGroup", json!({"group": "Inks", "colors": [key, "#0000ff"]}));
    assert_eq!(swatch_paint(&s, "Ink 40%"), Paint::solid(own), "the group shows the colors given");
    assert_eq!(swatch_paint(&s, "Ink"), Paint::solid(blue));
    assert_eq!(swatch_paint(&s, "Ink 70%"), ink_tint(blue, 0.7), "a tint swatch outside the group follows");
    assert_eq!(fill(&s, art), ink_tint(blue, 0.4), "linked art follows");
    assert_eq!(r["relinked"], 2, "the art and the ungrouped tint swatch");
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
}

/// A base that is not global changes no linked art, and its tint swatch keeps the color given to it
/// the same way: a later edit of the base leaves it alone.
#[test]
fn edit_color_group_unlinks_a_tint_swatch_of_a_base_that_is_not_global() {
    let mut s = ink_group();
    let art = rect_filled(&mut s, json!({"swatch": "Ink", "tint": 40}));
    let painted = fill(&s, art);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatch_mut("Ink").unwrap().global = false;
    let own = swatch_paint(&s, "Ink 40%").color().unwrap();
    let key = vectorcraft_color::recolor::ColorKey::of(&own).to_string();
    run(&mut s, "swatch.editGroup", json!({"group": "Inks", "colors": [key, "#0000ff"]}));
    assert_eq!(swatch_paint(&s, "Ink 40%"), Paint::solid(own));
    assert_eq!(fill(&s, art), painted, "art of a base that is not global stays");
    run(&mut s, "swatch.edit", json!({"name": "Ink", "global": true, "color": "#00ff00"}));
    assert_eq!(swatch_paint(&s, "Ink 40%"), Paint::solid(own));
}

/// A tint swatch of a rewritten group keeps its link while its base keeps its color, and loses it,
/// not its color, when its base is removed.
#[test]
fn edit_color_group_unlinks_a_tint_swatch_only_when_its_base_changes() {
    let mut s = ink_group();
    let tint = swatch_paint(&s, "Ink 40%");
    let own = tint.color().unwrap();
    let key = vectorcraft_color::recolor::ColorKey::of(&own).to_string();
    // A new color added to the group rewrites it without a change to the base.
    run(&mut s, "swatch.editGroup", json!({"group": "Inks", "colors": [key, "#ff0000", "#00ff00"]}));
    assert_eq!(names(&s, Some("Inks")).len(), 3);
    assert_eq!(swatch_paint(&s, "Ink 40%"), tint, "still linked to its base");
    run(&mut s, "swatch.editGroup", json!({"group": "Inks", "colors": [key, null, "#00ff00"]}));
    assert!(doc(&s).swatch("Ink").is_none());
    assert_eq!(swatch_paint(&s, "Ink 40%"), Paint::solid(own));
}

#[test]
fn unused_leaves_out_linked_colours_gradients_and_patterns_in_use() {
    let mut s = session();
    let all = run(&mut s, "swatch.unused", json!({}));
    assert!(!all["names"].as_array().unwrap().contains(&json!("[None]")));
    assert!(all["names"].as_array().unwrap().contains(&json!("Sunset")));
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    rect_filled(&mut s, json!({"swatch": "Teal"}));
    run(&mut s, "swatch.edit", json!({"name": "Teal", "color": "#010203"}));
    rect_filled(&mut s, json!({"swatch": "Sunset"}));
    rect_filled(&mut s, json!({"color": "#ed1c24"}));
    let r = rect_filled(&mut s, json!({"color": "#ff0000"}));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    rect_filled(&mut s, json!({"swatch": "Dots"}));
    let names = run(&mut s, "swatch.unused", json!({}))["names"].clone();
    let names: Vec<&str> = names.as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for used in ["Teal", "Sunset", "Red", "Dots", "White"] {
        assert!(!names.contains(&used), "{used} is used: {names:?}");
    }
    for unused in ["Orange", "Ocean", "Bright Red", "K=50"] {
        assert!(names.contains(&unused), "{unused} is unused: {names:?}");
    }
}

#[test]
fn merge_keeps_the_first_and_relinks_the_others_art() {
    let mut s = session();
    for n in ["Red", "Orange"] {
        run(&mut s, "swatch.edit", json!({"name": n, "global": true}));
    }
    let a = rect_filled(&mut s, json!({"swatch": "Red"}));
    let b = rect_filled(&mut s, json!({"swatch": "Orange"}));
    let red = doc(&s).swatch("Red").unwrap().paint.color().unwrap();
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.merge", json!({"names": ["Red", "Orange"]}));
    assert_eq!(r, json!({"name": "Red", "merged": ["Orange"], "relinked": 1}));
    assert!(doc(&s).swatch("Orange").is_none());
    assert_eq!(fill(&s, b), Paint::Solid { color: red, swatch: Some("Red".into()), tint: 1.0 });
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
    // A kept swatch that isn't global leaves the merged swatches' art unlinked, in its colour.
    run(&mut s, "swatch.merge", json!({"names": ["Lime", "Red", "Bright Red"]}));
    let lime = doc(&s).swatch("Lime").unwrap().paint.color().unwrap();
    assert_eq!(fill(&s, a), Paint::solid(lime));
    assert!(doc(&s).swatch("Red").is_none() && doc(&s).swatch("Bright Red").is_none());
    for bad in [json!({"names": ["Lime"]}), json!({"names": ["Lime", "Sunset"]}), json!({"names": ["Lime", "Nope"]})] {
        assert!(s.execute("swatch.merge", &bad).is_err(), "{bad}");
    }
}

#[test]
fn ungroup_and_sort_by_kind_are_one_undo_step_each() {
    let mut s = session();
    let undo = undo_len(&s);
    assert_eq!(run(&mut s, "swatch.ungroup", json!({"name": "Brights"}))["swatches"].as_array().unwrap().len(), 5);
    assert!(doc(&s).swatch_groups.iter().all(|g| g.name != "Brights"));
    assert_eq!(names(&s, None).last().map(String::as_str), Some("Bright Violet"));
    assert!(s.execute("swatch.ungroup", &json!({"name": "Red"})).is_err());
    // A gradient first, a spot colour among the process ones.
    run(&mut s, "swatch.move", json!({"name": "Ocean", "to": 0}));
    run(&mut s, "swatch.edit", json!({"name": "Orange", "spot": true}));
    run(&mut s, "swatch.sortByKind", json!({}));
    assert_eq!(undo_len(&s), undo + 4);
    let rank = |w: &vectorcraft_color::Swatch| match &w.paint {
        Paint::None => 0,
        Paint::Solid { .. } if !w.spot => 1,
        Paint::Solid { .. } => 2,
        Paint::Gradient(_) => 3,
        Paint::Pattern { .. } => 4,
    };
    let ranks: Vec<u8> = doc(&s).swatches.iter().map(rank).collect();
    assert!(ranks.is_sorted(), "{ranks:?}");
    let n = names(&s, None);
    assert_eq!((n[0].as_str(), n[1].as_str()), ("[None]", "White"), "the order within a kind is kept");
    assert_eq!(n[n.iter().position(|x| x == "Orange").unwrap() + 1], "Ocean", "the spot colour comes after the process ones, then the gradients");
}

/// Color Group Options renames a color group alone, as one undo step: its swatches, their colors
/// and the art linked to them stay as they are. A name another group or a swatch has, an empty
/// name and a parameter that is missing or not a string are errors that change nothing, and the
/// group's own name records no undo step.
#[test]
fn rename_group_renames_only_the_group_in_one_undo_step() {
    let mut s = session();
    run(&mut s, "swatch.edit", json!({"name": "Bright Red", "global": true}));
    let a = rect_filled(&mut s, json!({"swatch": "Bright Red"}));
    let linked = fill(&s, a);
    let members = names(&s, Some("Brights"));
    let before = doc(&s).clone();
    let undo = undo_len(&s);
    assert_eq!(run(&mut s, "swatch.renameGroup", json!({"group": "Brights", "name": "  Vivid Colors "}))["name"], "Vivid Colors");
    assert!(doc(&s).swatch_groups.iter().all(|g| g.name != "Brights"));
    assert_eq!(names(&s, Some("Vivid Colors")), members);
    assert_eq!(fill(&s, a), linked, "linked art keeps its swatch and color");
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(names(&s, Some("Vivid Colors")), members);
    let renamed = doc(&s).clone();
    // The group's own name, trimmed, changes nothing.
    assert_eq!(run(&mut s, "swatch.renameGroup", json!({"group": "Vivid Colors", "name": " Vivid Colors"}))["name"], "Vivid Colors");
    assert_eq!(undo_len(&s), undo + 1);
    let refused = [
        json!({"group": "Vivid Colors", "name": "Grays"}),
        json!({"group": "Vivid Colors", "name": "White"}),
        json!({"group": "Vivid Colors", "name": "[None]"}),
        json!({"group": "Vivid Colors", "name": "[Registration]"}),
        json!({"group": "Vivid Colors", "name": ""}),
        json!({"group": "Vivid Colors", "name": "   "}),
        json!({"group": "Vivid Colors"}),
        json!({"group": "Vivid Colors", "name": null}),
        json!({"group": "Vivid Colors", "name": 5}),
        json!({"name": "Bold"}),
        json!({"group": 5, "name": "Bold"}),
        json!({"group": "Nope", "name": "Bold"}),
        json!({"group": "White", "name": "Bold"}),
    ];
    for p in refused {
        assert!(s.execute("swatch.renameGroup", &p).is_err(), "{p}");
        assert_eq!(*doc(&s), renamed, "{p}");
        assert_eq!(undo_len(&s), undo + 1, "{p}");
    }
}

/// A color group renamed while a drag is still in progress keeps its new name when the drag is
/// canceled: the drag becomes a step of its own first, and the rename is the next step.
#[test]
fn rename_group_during_a_drag_is_a_step_of_its_own() {
    let mut s = session();
    rect_filled(&mut s, json!({"swatch": "Bright Red"}));
    let undo = undo_len(&s);
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 7, "dy": 0})).unwrap();
    run(&mut s, "swatch.renameGroup", json!({"group": "Brights", "name": "Vivid"}));
    s.cancel_interaction().ok();
    assert!(doc(&s).swatch_groups.iter().any(|g| g.name == "Vivid"), "canceling the drag keeps the rename");
    assert_eq!(undo_len(&s), undo + 2, "the drag and the rename are two steps");
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).swatch_groups.iter().any(|g| g.name == "Brights"), "Undo takes back the rename alone");
    assert_eq!(undo_len(&s), undo + 1);
}

#[test]
fn a_cmyk_document_starts_with_cmyk_swatches_and_stores_new_colours_as_cmyk() {
    use vectorcraft_color::Color;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    assert_eq!(doc(&s).color_mode, vectorcraft_doc::ColorMode::Cmyk);
    assert!(doc(&s).swatches_iter().filter_map(|w| w.paint.color()).all(|c| !matches!(c, Color::Rgb { .. })));
    assert_eq!(doc(&s).swatch("Black").and_then(|w| w.paint.color()), Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    // RGB colors separate through the color settings (Generic CMYK: red is C0 M97 Y100 K0).
    let cms = vectorcraft_color::cms::active();
    let managed = |c: Color| cms.convert(&c, vectorcraft_color::cms::Model::Cmyk, cms.settings().intent);
    let a = rect_filled(&mut s, json!({"color": "#ff0000"}));
    assert_eq!(fill(&s, a), Paint::solid(managed(Color::rgb(1.0, 0.0, 0.0))));
    // Gray stays Gray; keepModel keeps RGB; gradient stops follow the document too.
    run(&mut s, "paint.setFill", json!({"ids": [a.0], "color": {"gray": 0.4}}));
    assert_eq!(fill(&s, a), Paint::solid(Color::gray(0.4)));
    run(&mut s, "paint.setFill", json!({"ids": [a.0], "color": "#ff0000", "keepModel": true}));
    assert_eq!(fill(&s, a), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [a.0], "gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#0000ff"}]}}),
    );
    let Paint::Gradient(g) = fill(&s, a) else { panic!("a gradient") };
    assert_eq!(g.gradient.stops.len(), 2, "{:?}", g.gradient.stops);
    assert!(g.gradient.stops.iter().all(|st| matches!(st.color, Color::Cmyk { .. })), "{:?}", g.gradient.stops);
    // A swatch made from a hex colour is CMYK as well; the document round-trips natively.
    let name = run(&mut s, "swatch.new", json!({"color": "#00ff00"}))["name"].as_str().unwrap().to_string();
    assert_eq!(doc(&s).swatch(&name).and_then(|w| w.paint.color()), Some(managed(Color::rgb(0.0, 1.0, 0.0))));
    assert_eq!(name, "C=65 M=0 Y=100 K=0");
    let json = serde_json::to_string(doc(&s)).unwrap();
    assert_eq!(serde_json::from_str::<vectorcraft_doc::Document>(&json).unwrap(), *doc(&s));
}

/// The other swatch commands store RGB colors in a CMYK document as `swatch.new {color}` does:
/// `swatch.new {colors}`, `swatch.newGroup {colors}`, `swatch.editGroup {colors}` and
/// `swatch.edit {color}`. A color a swatch already has, and a color given with `mode`, keep their
/// model.
#[test]
fn a_cmyk_document_stores_rgb_colors_given_to_the_swatch_commands_as_cmyk() {
    use vectorcraft_color::Color;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let cms = vectorcraft_color::cms::active();
    let managed = |c: Color| cms.convert(&c, vectorcraft_color::cms::Model::Cmyk, cms.settings().intent);
    let (red, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0));
    let color = |s: &Session, n: &Value| doc(s).swatch(n.as_str().unwrap()).and_then(|w| w.paint.color());
    let r = run(&mut s, "swatch.new", json!({"colors": ["#ff0000", {"c": 0, "m": 0, "y": 100, "k": 0}]}));
    assert_eq!((color(&s, &r["names"][0]), color(&s, &r["names"][1])), (Some(managed(red)), Some(Color::cmyk(0.0, 0.0, 1.0, 0.0))));
    let r = run(&mut s, "swatch.newGroup", json!({"name": "G", "colors": ["#00ff00"]}));
    assert_eq!(color(&s, &r["swatches"][0]), Some(managed(green)));
    let kept = run(&mut s, "swatch.newGroup", json!({"name": "K", "colors": ["#00ff00"], "keepModel": true}));
    assert_eq!(color(&s, &kept["swatches"][0]), Some(green), "keepModel keeps RGB");
    let r = run(&mut s, "swatch.editGroup", json!({"group": "G", "colors": ["#ff0000", "#00ff00"]}));
    assert_eq!((color(&s, &r["swatches"][0]), color(&s, &r["swatches"][1])), (Some(managed(red)), Some(managed(green))));
    let name = run(&mut s, "swatch.new", json!({"color": "#000000", "keepModel": true}))["name"].clone();
    assert_eq!(color(&s, &name), Some(Color::BLACK));
    run(&mut s, "swatch.edit", json!({"name": name, "color": "#ff0000"}));
    assert_eq!(color(&s, &name), Some(managed(red)));
    // An RGB swatch sent back unchanged stays RGB.
    let rgb = run(&mut s, "swatch.new", json!({"color": "#00ff00", "keepModel": true}))["name"].clone();
    run(&mut s, "swatch.edit", json!({"name": rgb, "color": "#00ff00", "global": true}));
    assert_eq!(color(&s, &rgb), Some(green));
    run(&mut s, "swatch.newGroup", json!({"name": "H", "swatches": [rgb]}));
    let r = run(&mut s, "swatch.editGroup", json!({"group": "H", "colors": ["#00ff00", "#ff0000"]}));
    assert_eq!((color(&s, &r["swatches"][0]), color(&s, &r["swatches"][1])), (Some(green), Some(managed(red))));
    // With `mode`, the color is converted once, into that mode.
    let r = run(&mut s, "swatch.new", json!({"color": "#00ff00", "mode": "rgb"}));
    assert_eq!(color(&s, &r["name"]), Some(green));
    let r = run(&mut s, "swatch.new", json!({"colors": ["#00ff00"], "mode": "rgb"}));
    assert_eq!(color(&s, &r["names"][0]), Some(green));
}

/// In a CMYK document `swatch.new` (with `color`, `colors` or `mode`), `swatch.newGroup`,
/// `swatch.edit` (its `keepModel` and its `paint`'s) and `swatch.editGroup` refuse a `keepModel` given
/// as text or as another value that is not true or false, and the swatches and the undo history stay
/// as they were. Null is read as `keepModel` left out.
#[test]
fn the_swatch_commands_refuse_a_keep_model_given_as_text() {
    use vectorcraft_color::Color;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let cms = vectorcraft_color::cms::active();
    let managed = |c: Color| cms.convert(&c, vectorcraft_color::cms::Model::Cmyk, cms.settings().intent);
    let name = run(&mut s, "swatch.new", json!({"color": "#000000", "keepModel": true}))["name"].clone();
    run(&mut s, "swatch.newGroup", json!({"name": "G", "colors": ["#00ff00"]}));
    let before = (doc(&s).clone(), undo_len(&s));
    let calls = [
        ("swatch.new", json!({"color": "#ff0000", "keepModel": "true"})),
        ("swatch.new", json!({"colors": ["#ff0000"], "keepModel": 1})),
        ("swatch.new", json!({"color": "#ff0000", "mode": "rgb", "keepModel": "false"})),
        ("swatch.newGroup", json!({"name": "K", "colors": ["#00ff00"], "keepModel": "true"})),
        ("swatch.edit", json!({"name": name, "color": "#ff0000", "keepModel": [true]})),
        ("swatch.edit", json!({"name": name, "paint": {"color": "#ff0000", "keepModel": "true"}, "mode": "cmyk"})),
        ("swatch.editGroup", json!({"group": "G", "colors": ["#ff0000"], "keepModel": "true"})),
    ];
    for (cmd, p) in &calls {
        let r = s.execute(cmd, p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepModel` must be true or false"), "{cmd} {p}: {r:?}");
        assert_eq!((doc(&s).clone(), undo_len(&s)), before, "{cmd} {p}");
    }
    let r = s.execute("swatch.new", &json!({"color": "#ff0000", "keepModel": null}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepModel` must be true or false"), "{r:?}");
    assert_eq!((doc(&s).clone(), undo_len(&s)), before);
    let r = run(&mut s, "swatch.new", json!({"color": "#ff0000"}));
    assert_eq!(doc(&s).swatch(r["name"].as_str().unwrap()).and_then(|w| w.paint.color()), Some(managed(Color::rgb(1.0, 0.0, 0.0))));
}

/// The swatch commands refuse an on/off option given as text or as another value that is not true
/// or false, and `swatch.move` a `to` that is not a number, naming the key; the swatches and the
/// undo history stay as they were; so does a null. True, false and numbers still work.
#[test]
fn the_swatch_commands_refuse_a_boolean_or_number_given_as_text() {
    use crate::tests::{not_a_number, not_a_switch, not_refused};
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": "#3366cc"}));
    let name = run(&mut s, "swatch.new", json!({"color": "#000000"}))["name"].clone();
    let mut calls: Vec<_> = [
        ("swatch.new", json!({"color": "#ff0000", "spot": "true"}), "spot"),
        ("swatch.new", json!({"color": "#ff0000", "global": 1}), "global"),
        ("swatch.delete", json!({"name": name, "unlink": "false"}), "unlink"),
        ("swatch.newGroup", json!({"name": "K", "colors": ["#00ff00"], "includeTints": "true"}), "includeTints"),
        ("swatch.newGroup", json!({"name": "K", "fromArtwork": "true"}), "fromArtwork"),
        ("swatch.newGroup", json!({"name": "K", "fromArtwork": true, "toGlobal": "false"}), "toGlobal"),
        ("swatch.edit", json!({"name": name, "spot": "true"}), "spot"),
        ("swatch.edit", json!({"name": name, "global": [true]}), "global"),
        ("swatch.addUsedColors", json!({"global": "true"}), "global"),
        ("swatch.addUsedColors", json!({"selection": 1}), "selection"),
        ("swatch.edit", json!({"name": name, "global": true, "spot": null}), "spot"),
    ]
    .into_iter()
    .map(|(cmd, p, key)| not_a_switch(cmd, p, key))
    .collect();
    calls.push(not_a_number("swatch.move", json!({"name": name, "to": "0"}), "to"));
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    run(&mut s, "swatch.move", json!({"name": name, "to": 0}));
    assert!(doc(&s).swatch(name.as_str().unwrap()).is_some_and(|w| w.global && !w.spot));
}

#[test]
fn rgb_documents_keep_colours_as_given_and_edits_keep_the_source_model() {
    use vectorcraft_color::Color;
    let mut s = session();
    assert_eq!(doc(&s).swatch("Black").and_then(|w| w.paint.color()), Some(Color::rgb(0.0, 0.0, 0.0)));
    let a = rect_filled(&mut s, json!({"color": "#ff0000"}));
    assert_eq!(fill(&s, a), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let b = rect_filled(&mut s, json!({"color": {"c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}}));
    assert_eq!(fill(&s, b), Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), "an RGB document doesn't convert CMYK either");
    // Recolor Artwork keeps the replaced colour's model.
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let hex = Color::cmyk(0.0, 1.0, 0.0, 0.0).to_hex();
    run(&mut s, "recolor.apply", json!({"map": {hex: "#00ff00"}}));
    assert!(matches!(fill(&s, b).color(), Some(Color::Cmyk { .. })));
    // Blending ends of different models gives the document's model.
    let c = rect_filled(&mut s, json!({"color": "#808080"}));
    run(&mut s, "select.set", json!({"ids": [a.0, c.0, b.0]}));
    run(&mut s, "edit.colors.blendFrontToBack", json!({}));
    assert!(matches!(fill(&s, c).color(), Some(Color::Rgb { .. })));
}

const PIE_CSV: &str = ",North,South\nP,1,1";

/// A pie with Legends in Wedges whose North wedge is filled with the new global swatch "Brand", light yellow, drawn
/// again so its label is black.
fn branded_pie(s: &mut Session) -> NodeId {
    run(s, "swatch.new", json!({"name": "Brand", "color": "#ffff66", "global": true}));
    let g = run(s, "graph.create", json!({"type": "pie", "x": 50, "y": 50, "width": 200, "height": 200, "csv": PIE_CSV}));
    let g = NodeId(g["id"].as_u64().unwrap());
    run(s, "graph.setType", json!({"id": g.0, "pieLegend": "wedges"}));
    let mut wedges = vec![];
    for c in doc(s).node(g).unwrap().children().unwrap().iter().filter(|c| c.extras().series_index == Some(0)) {
        c.walk(&mut |m| {
            if matches!(m.kind, NodeKind::Path { .. }) {
                wedges.push(m.id.0);
            }
        });
    }
    assert!(!wedges.is_empty());
    run(s, "paint.setFill", json!({"ids": wedges, "swatch": "Brand"}));
    run(s, "graph.setData", json!({"id": g.0, "csv": PIE_CSV}));
    g
}

/// The legend label in `art` that says `name`: its object and its fill.
fn legend_label(art: &Node, name: &str) -> (NodeId, Paint) {
    let mut out = None;
    art.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind
            && t.plain_text() == name
        {
            out = Some((n.id, t.first_style().fill.clone()));
        }
    });
    out.unwrap_or_else(|| panic!("no label {name}"))
}

/// Editing a global swatch that fills a pie's wedge gives the legend label in the wedge the color a redraw gives it,
/// in the same undo step: white when the wedge turns dark, black when it turns light again. The other label stays.
#[test]
fn a_swatch_edit_keeps_the_contrast_of_legend_labels_in_wedges() {
    for (mode, black, white) in [("rgb", Color::BLACK, Color::WHITE), ("cmyk", Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.0, 0.0, 0.0, 0.0))] {
        let (black, white) = (Paint::solid(black), Paint::solid(white));
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": mode}));
        let g = branded_pie(&mut s);
        let label = |s: &Session, name: &str| legend_label(doc(s).node(g).unwrap(), name).1;
        let south = label(&s, "South");
        assert_eq!(label(&s, "North"), black, "{mode}: on the light wedge");

        let undo = undo_len(&s);
        run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
        assert_eq!(undo_len(&s), undo + 1, "{mode}");
        assert_eq!(label(&s, "North"), white, "{mode}: on the dark wedge");
        assert_eq!(label(&s, "South"), south, "{mode}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(label(&s, "North"), black, "{mode}: undone");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(label(&s, "North"), white, "{mode}: redone");
        run(&mut s, "graph.setData", json!({"id": g.0, "csv": PIE_CSV}));
        assert_eq!(label(&s, "North"), white, "{mode}: as a redraw sets it");

        run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#ffff66"}));
        assert_eq!(label(&s, "North"), black, "{mode}: light again");
    }
}

/// Merging a wedge's swatch into a dark one and recoloring its color group change the wedge as a swatch edit does, and
/// the legend label in it follows.
#[test]
fn swatch_merge_and_group_edits_keep_the_contrast_of_legend_labels_in_wedges() {
    let mut s = session();
    let g = branded_pie(&mut s);
    let north = |s: &Session| legend_label(doc(s).node(g).unwrap(), "North").1;
    run(&mut s, "swatch.newGroup", json!({"name": "Kit", "swatches": ["Brand"]}));
    run(&mut s, "swatch.editGroup", json!({"group": "Kit", "colors": ["#202020"]}));
    assert_eq!(north(&s), Paint::solid(Color::WHITE), "the group turned dark");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(north(&s), Paint::solid(Color::BLACK));
    run(&mut s, "swatch.new", json!({"name": "Night", "color": "#101030", "global": true}));
    run(&mut s, "swatch.merge", json!({"names": ["Night", "Brand"]}));
    assert_eq!(north(&s), Paint::solid(Color::WHITE), "merged into a dark swatch");
}

/// Legend labels given a fill of their own keep it when a swatch edit turns their wedge dark.
#[test]
fn a_swatch_edit_leaves_legend_labels_with_a_fill_of_their_own() {
    let mut s = session();
    let g = branded_pie(&mut s);
    let label = |s: &Session, name: &str| legend_label(doc(s).node(g).unwrap(), name);
    let ids = [label(&s, "North").0.0, label(&s, "South").0.0];
    run(&mut s, "paint.setFill", json!({"ids": ids, "color": "#ff0000"}));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    assert_eq!(label(&s, "North").1, red);
    run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
    assert_eq!(label(&s, "North").1, red);
}

/// Give the first two characters of each legend label in `labels` the fill `fill`, as a run of their own.
fn color_first_characters(s: &mut Session, labels: [NodeId; 2], fill: &Paint) {
    s.edit("Color characters", |d, _| {
        for id in labels {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                let mut rest = t.runs[0].clone();
                rest.text = t.runs[0].text.split_off(2);
                t.runs[0].style.fill = fill.clone();
                t.runs.push(rest);
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The fill of each run of type `id`.
fn run_fills(s: &Session, id: NodeId) -> Vec<Paint> {
    match &doc(s).node(id).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| r.style.fill.clone()).collect(),
        _ => vec![],
    }
}

/// Characters of a legend label in another color, a dark red and a pale pink included, which the graph does not store,
/// keep it when a swatch edit turns a wedge of the pie dark and light again. The black characters turn white in that
/// wedge and black again, and stay black in the other one.
#[test]
fn a_swatch_edit_leaves_colored_characters_of_legend_labels() {
    for color in [Color::rgb(1.0, 0.0, 0.0), Color::rgb8(0x19, 0, 0), Color::rgb8(0xff, 0xe6, 0xe6)] {
        let mut s = session();
        let g = branded_pie(&mut s);
        let labels = ["North", "South"].map(|name| legend_label(doc(&s).node(g).unwrap(), name).0);
        let colored = Paint::solid(color);
        color_first_characters(&mut s, labels, &colored);
        let (black, white) = (Paint::solid(Color::BLACK), Paint::solid(Color::WHITE));
        let [north, south] = labels;
        assert_eq!(run_fills(&s, north), [colored.clone(), black.clone()]);
        run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
        assert_eq!(run_fills(&s, north), [colored.clone(), white], "{color:?}: on the dark wedge");
        assert_eq!(run_fills(&s, south), [colored.clone(), black.clone()], "{color:?}");
        run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#ffff66"}));
        assert_eq!(run_fills(&s, north), [colored, black], "{color:?}: on the light wedge");
    }
}

/// Characters of a legend label in a black with a slight cast, as a color conversion can leave it, turn white when a
/// swatch edit turns their wedge dark, as the black ones do.
#[test]
fn a_swatch_edit_recolors_legend_characters_in_a_black_with_a_slight_cast() {
    let mut s = session();
    let g = branded_pie(&mut s);
    let labels = ["North", "South"].map(|name| legend_label(doc(&s).node(g).unwrap(), name).0);
    let cast = Paint::solid(Color::rgb8(0x23, 0x1f, 0x20));
    color_first_characters(&mut s, labels, &cast);
    let [north, south] = labels;
    run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
    let fills = run_fills(&s, north);
    assert!(!fills.is_empty() && fills.iter().all(|f| *f == Paint::solid(Color::WHITE)), "{fills:?}");
    assert_eq!(run_fills(&s, south), [cast, Paint::solid(Color::BLACK)]);
}

/// A legend label whose black was linked to a new global swatch, as New Color Group links the selected art's colors,
/// still turns white when a swatch edit turns its wedge dark, as a redraw sets it.
#[test]
fn a_swatch_edit_keeps_the_contrast_of_a_legend_label_linked_to_black() {
    let mut s = session();
    let g = branded_pie(&mut s);
    let north = |s: &Session| legend_label(doc(s).node(g).unwrap(), "North").1;
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    run(&mut s, "swatch.newGroup", json!({"name": "From art", "fromArtwork": true}));
    assert_eq!(north(&s).color(), Some(Color::BLACK));
    assert!(matches!(north(&s), Paint::Solid { swatch: Some(_), .. }), "{:?}", north(&s));
    run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
    assert_eq!(north(&s), Paint::solid(Color::WHITE));
}

/// The black ink of a legend label in a CMYK document turns white on a wedge that a swatch edit turns dark also with a
/// CMYK profile that shows black ink alone as a gray.
#[test]
fn a_swatch_edit_keeps_the_contrast_of_legend_labels_with_a_light_black_ink() {
    use vectorcraft_color::cms::{Cms, ColorSettings, FOGRA52_CMYK, with_active};
    let settings = ColorSettings { cmyk: FOGRA52_CMYK.into(), bpc: false, ..Default::default() };
    with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let [r, g, b] = black.to_rgb();
        assert!(r.min(g).min(b) > 0.2, "{:?}", black.to_rgb());
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
        let g = branded_pie(&mut s);
        let north = |s: &Session| legend_label(doc(s).node(g).unwrap(), "North").1;
        assert_eq!(north(&s), Paint::solid(black));
        run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
        assert_eq!(north(&s), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)));
    });
}

/// Legend labels whose white took the tint of the paper, or whose black became a gray, when Document Color Mode
/// converted a CMYK document to RGB with absolute colorimetric intent still follow a swatch edit.
#[test]
fn a_swatch_edit_keeps_the_contrast_of_legend_labels_converted_with_the_paper_tint() {
    use vectorcraft_color::cms::{Cms, ColorSettings, FOGRA52_CMYK, with_active};
    let settings = ColorSettings { cmyk: FOGRA52_CMYK.into(), ..Default::default() };
    with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        for (from, to, label) in [("#202020", "#ffff66", Color::BLACK), ("#ffff66", "#202020", Color::WHITE)] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
            let g = branded_pie(&mut s);
            run(&mut s, "swatch.edit", json!({"name": "Brand", "color": from}));
            run(&mut s, "file.documentColorMode", json!({"mode": "rgb", "intent": "absolute"}));
            let north = |s: &Session| legend_label(doc(s).node(g).unwrap(), "North").1;
            let [r, g, b] = north(&s).color().unwrap().to_rgb();
            let (low, high) = (r.min(g).min(b), r.max(g).max(b));
            assert!(high - low > 0.04 || (0.2..0.9).contains(&low), "{from}: neither black nor white by its channels alone: {r} {g} {b}");
            run(&mut s, "swatch.edit", json!({"name": "Brand", "color": to}));
            assert_eq!(north(&s), Paint::solid(label), "{from} to {to}");
        }
    });
}

/// Pies in an opacity mask and in the art of a symbol, a pattern and a brush follow a swatch edit as one on a layer does.
#[test]
fn a_swatch_edit_keeps_the_contrast_of_legend_labels_in_masks_and_library_art() {
    let mut s = session();
    let g = branded_pie(&mut s);
    let masked = rect_filled(&mut s, json!({"color": "#00ff00"}));
    s.edit("Mask", |d, _| {
        let pie = d.node(g).unwrap().clone();
        let art = d.reid(&pie);
        d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    run(&mut s, "symbol.new", json!({"name": "Chart", "keepArt": true, "ids": [g.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Chart tile", "edit": false, "ids": [g.0]}));
    run(&mut s, "brush.new", json!({"type": "scatter", "name": "Chart brush", "ids": [g.0]}));
    let norths = |s: &Session| {
        let d = doc(s);
        let brush = vectorcraft_brush::find(d, "Chart brush").unwrap();
        let tile = &d.pattern("Chart tile").unwrap().art;
        [
            ("mask", legend_label(&d.node(masked).unwrap().extras().mask.as_ref().unwrap().art, "North").1),
            ("symbol", legend_label(&d.symbols.iter().find(|x| x.name == "Chart").unwrap().art, "North").1),
            ("pattern", legend_label(tile.iter().find(|n| matches!(n.kind, NodeKind::Group { .. })).unwrap(), "North").1),
            ("brush", legend_label(brush.art()[0], "North").1),
        ]
    };
    for (place, fill) in norths(&s) {
        assert_eq!(fill, Paint::solid(Color::BLACK), "{place}");
    }
    run(&mut s, "swatch.edit", json!({"name": "Brand", "color": "#202020"}));
    for (place, fill) in norths(&s) {
        assert_eq!(fill, Paint::solid(Color::WHITE), "{place}");
    }
}

#[test]
fn malformed_swatch_parameters_leave_the_document_unchanged() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name":"Brick","color":"#ff0000"}));
    let before = undo_len(&s);
    for (command, params, key) in [
        ("swatch.new", json!({"color":"#f00","mode":5}), "mode"),
        ("swatch.new", json!({"color":"#f00","group":5}), "group"),
        ("swatch.edit", json!({"name":"Brick","color":"#0f0","mode":5}), "mode"),
        ("swatch.newGroup", json!({"colors":"#f00"}), "colors"),
        ("swatch.newGroup", json!({"swatches":["Brick", 5]}), "swatches"),
    ] {
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains(key), "{command}: {error}");
        assert_eq!(undo_len(&s), before, "{command}: {params}");
    }
}
