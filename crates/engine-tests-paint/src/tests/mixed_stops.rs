//! Gradient stops that print a spot ink with process plates, as a file can hold them: the stop shows how the two look
//! together, and keeps that color or takes the one of the new mix when its swatch changes.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};

use crate::*;

const INK: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };
const YELLOW: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 };
/// The color that the file gives the mixed stop, which is not the one its ink and plates add up to.
const MIX: Color = Color::Cmyk { c: 0.35, m: 0.45, y: 0.05, k: 0.0 };

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

/// Half of the spot ink "Ink" on a 30 % cyan plate in the color [`MIX`], to half of the ink alone.
fn mixed_gradient(ink: Color) -> Paint {
    let stop = |offset, color, plates| GradientStop { swatch: Some("Ink".into()), tint: 0.5, plates, ..GradientStop::new(offset, color) };
    let stops = vec![stop(0.0, MIX, Some([0.3, 0.0, 0.0, 0.0])), stop(1.0, ink.tinted(0.5), None)];
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
}

/// A document with the spot swatch "Ink" of the color `ink`, and [`mixed_gradient`] in a selected rectangle, in the
/// swatch "Glow" and as the fill of new art.
fn setup(ink: Color) -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": ink, "spot": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let paint = mixed_gradient(ink);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(id).unwrap().appearance.set_fill(paint.clone());
    d.swatches.push(Swatch { name: "Glow".into(), paint: paint.clone(), global: false, spot: false });
    s.paint.fill = paint;
    (s, id)
}

/// The swatch of the mixed stop, and the colors of the two stops.
fn stops(p: &Paint) -> (Option<String>, [Color; 2]) {
    let Paint::Gradient(g) = p else { panic!("not a gradient: {p:?}") };
    let [mixed, plain] = &g.gradient.stops[..] else { panic!("not two stops: {g:?}") };
    (mixed.swatch.clone(), [mixed.color, plain.color])
}

fn fill(s: &Session, id: NodeId) -> Paint {
    doc(s).node(id).unwrap().appearance.fill_paint()
}

/// The art, the gradient swatch and the fill of new art have stops linked to `link` with the CMYK amounts `want`.
fn check(s: &Session, id: NodeId, link: &str, want: [[f32; 4]; 2], what: &str) {
    for (place, paint) in [("art", fill(s, id)), ("swatch", doc(s).swatch("Glow").unwrap().paint.clone()), ("new art", s.paint.fill.clone())] {
        let (swatch, colors) = stops(&paint);
        assert_eq!(swatch.as_deref(), Some(link), "{what}, {place}");
        near(colors, want, &format!("{what}, {place}"));
    }
}

fn near(colors: [Color; 2], want: [[f32; 4]; 2], what: &str) {
    for (color, want) in colors.iter().zip(want) {
        let Color::Cmyk { c, m, y, k } = *color else { panic!("{what}: {color:?}") };
        let apart = [c, m, y, k].iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(apart < 1e-5, "{what}: {color:?}, not {want:?}");
    }
}

const FILE_MIX: [f32; 4] = [0.35, 0.45, 0.05, 0.0];

#[test]
fn a_mixed_stop_follows_edits_of_its_ink() {
    let (mut s, id) = setup(INK);
    let r = run(&mut s, "swatch.edit", json!({"name": "Ink"}));
    assert_eq!(r["relinked"], 0, "nothing changed: {r}");
    check(&s, id, "Ink", [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "unchanged");
    run(&mut s, "swatch.edit", json!({"name": "Ink", "newName": "Base"}));
    check(&s, id, "Base", [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "renamed");
    run(&mut s, "swatch.edit", json!({"name": "Base", "color": YELLOW}));
    check(&s, id, "Base", [[0.3, 0.0, 0.5, 0.0], [0.0, 0.0, 0.5, 0.0]], "another color");
    // Plates beside a global process color do not print.
    run(&mut s, "swatch.edit", json!({"name": "Base", "spot": false, "global": true}));
    check(&s, id, "Base", [[0.0, 0.0, 0.5, 0.0]; 2], "a process color");
    assert_eq!(mixed_plates(&fill(&s, id)), None);
}

/// An ink with the name of a process color prints on that plate.
#[test]
fn a_mixed_stop_shows_its_new_mix_when_its_ink_is_named_like_a_process_plate() {
    let (mut s, id) = setup(INK);
    // The name of a default swatch.
    run(&mut s, "swatch.delete", json!({"name": "Yellow"}));
    let plain = [0.0, 0.5, 0.0, 0.0];
    run(&mut s, "swatch.edit", json!({"name": "Ink", "newName": "Yellow"}));
    check(&s, id, "Yellow", [[0.3, 0.0, 0.5, 0.0], plain], "on the yellow plate");
    run(&mut s, "swatch.edit", json!({"name": "Yellow", "newName": "Base"}));
    check(&s, id, "Base", [[0.3, 0.5, 0.0, 0.0], plain], "on a plate of its own");
}

#[test]
fn a_mixed_stop_follows_a_color_group_edit_of_its_ink() {
    let (mut s, id) = setup(INK);
    run(&mut s, "swatch.newGroup", json!({"name": "Pair", "swatches": ["Ink"], "colors": ["#336699"]}));
    run(&mut s, "swatch.editGroup", json!({"group": "Pair", "colors": [INK, "#993366"]}));
    check(&s, id, "Ink", [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "another swatch of the group");
    run(&mut s, "swatch.editGroup", json!({"group": "Pair", "colors": [YELLOW, "#993366"]}));
    check(&s, id, "Ink", [[0.3, 0.0, 0.5, 0.0], [0.0, 0.0, 0.5, 0.0]], "its own swatch");
}

#[test]
fn a_mixed_stop_keeps_its_color_when_the_spot_colors_option_changes() {
    let (mut s, id) = setup(Color::lab(50.0, 60.0, -20.0));
    let plain = stops(&fill(&s, id)).1[1];
    run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    for paint in [fill(&s, id), doc(&s).swatch("Glow").unwrap().paint.clone(), s.paint.fill.clone()] {
        let (_, [mixed, tint]) = stops(&paint);
        assert_eq!(mixed, MIX);
        assert_ne!(tint, plain, "the ink alone shows its CMYK equivalent");
    }
}

#[test]
fn a_pasted_mixed_stop_keeps_its_color_unless_it_takes_another_ink() {
    let (mut s, _) = setup(INK);
    run(&mut s, "edit.copy", json!({}));
    let plain = [0.0, 0.5, 0.0, 0.0];
    // The document's own ink "Ink", if it has one, and the colors that the pasted stops take.
    let cases = [
        (None, [FILE_MIX, plain]),
        (Some((INK, true)), [FILE_MIX, plain]),
        (Some((YELLOW, true)), [[0.3, 0.0, 0.5, 0.0], [0.0, 0.0, 0.5, 0.0]]),
        (Some((YELLOW, false)), [[0.0, 0.0, 0.5, 0.0]; 2]),
    ];
    for (own, want) in cases {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        if let Some((color, spot)) = own {
            run(&mut s, "swatch.new", json!({"name": "Ink", "color": color, "spot": spot, "global": true}));
        }
        let pasted = NodeId(run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}))["ids"][0].as_u64().unwrap());
        let (link, colors) = stops(&fill(&s, pasted));
        assert_eq!(link.as_deref(), Some("Ink"), "{own:?}");
        near(colors, want, &format!("{own:?}"));
    }
}

#[test]
fn a_pasted_mixed_stop_follows_an_ink_with_other_tints() {
    let (mut s, _) = setup(INK);
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": INK, "spot": true}));
    // Its tints are those of an RGB yellow, whose CMYK equivalent has far more yellow than the ink's own tints.
    assert!(Arc::make_mut(&mut s.doc_mut().unwrap().doc).set_tint_source("Ink", Color::rgb(1.0, 0.9, 0.0)));
    let pasted = NodeId(run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}))["ids"][0].as_u64().unwrap());
    let (_, [mixed, _]) = stops(&fill(&s, pasted));
    let Color::Cmyk { m, y, .. } = mixed else { panic!("{mixed:?}") };
    assert!(y > m, "{mixed:?}");
}

#[test]
fn library_patterns_with_mixed_stops_alone_follow_the_spot_colors_option() {
    let (mut s, id) = setup(Color::lab(50.0, 60.0, -20.0));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut paint = d.node(id).unwrap().appearance.fill_paint();
    let Paint::Gradient(g) = &mut paint else { panic!("not a gradient") };
    g.gradient.stops[1].color = MIX;
    g.gradient.stops[1].plates = Some([0.3, 0.0, 0.0, 0.0]);
    d.node_mut(id).unwrap().appearance.set_fill(paint.clone());
    d.swatches.retain(|w| w.name != "Glow");
    let library = d.clone();
    d.spot_use_lab = false;
    let shown = cmd::swatchlib::shown_patterns(d, &library).unwrap();
    assert!(!shown.spot_use_lab);
    assert_eq!(shown.node(id).unwrap().appearance.fill_paint(), paint);
}

#[test]
fn a_mixed_stop_keeps_its_color_when_the_document_becomes_cmyk() {
    let (mut s, id) = setup(INK);
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    near(stops(&fill(&s, id)).1, [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "art");
    near(stops(&doc(&s).swatch("Glow").unwrap().paint).1, [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "swatch");
    near(stops(&s.paint.fill).1, [FILE_MIX, [0.0, 0.5, 0.0, 0.0]], "new art");
}

/// Half of the global process swatch "Ink" with a cyan plate, to half of it alone, in a selected rectangle and in the
/// swatch "Glow" of an RGB document.
fn process_setup() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#2040e0", "global": true}));
    let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap());
    let gradient = json!({"stops": [
        {"offset": 0, "swatch": "Ink", "tint": 50, "plates": [0.3, 0, 0, 0]},
        {"offset": 1, "swatch": "Ink", "tint": 50}
    ]});
    run(&mut s, "paint.editGradient", json!({"ids": [id.0], "stroke": false, "stops": gradient["stops"]}));
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": gradient}));
    (s, id)
}

fn mixed_plates(p: &Paint) -> Option<[f32; 4]> {
    let Paint::Gradient(g) = p else { panic!("not a gradient: {p:?}") };
    g.gradient.stops[0].plates
}

#[test]
fn a_process_stop_with_plates_changes_only_with_its_swatch() {
    let (mut s, id) = process_setup();
    let (before, undo) = (fill(&s, id), s.doc().unwrap().history.undo.len());
    let r = run(&mut s, "swatch.edit", json!({"name": "Ink"}));
    assert_eq!((&r["relinked"], s.doc().unwrap().history.undo.len()), (&json!(0), undo), "nothing changed: {r}");
    assert_eq!(fill(&s, id), before);
    run(&mut s, "swatch.edit", json!({"name": "Ink", "color": "#e04020"}));
    let paint = fill(&s, id);
    let (_, [plated, plain]) = stops(&paint);
    assert_eq!(plated, plain, "the tint of the new color");
    assert_ne!(plated, stops(&before).1[0]);
    assert_eq!(mixed_plates(&paint), Some([0.3, 0.0, 0.0, 0.0]));
}

#[test]
fn a_process_stop_with_plates_converts_as_a_swatch_tint() {
    let (mut s, id) = process_setup();
    let paint = fill(&s, id);
    assert!(mixed_plates(&paint).is_some());
    let (_, [before, _]) = stops(&paint);
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    for paint in [fill(&s, id), doc(&s).swatch("Glow").unwrap().paint.clone()] {
        let (_, [plated, plain]) = stops(&paint);
        assert_eq!(plated, plain);
        assert_ne!(plated, before);
    }
}

#[test]
fn a_mixed_stop_moved_to_another_tint_shows_the_mix_at_that_tint() {
    let (mut s, id) = setup(INK);
    run(&mut s, "edit.colors.adjustBalance", json!({"mode": "global", "tint": -25}));
    near(stops(&fill(&s, id)).1, [[0.3, 0.25, 0.0, 0.0], [0.0, 0.25, 0.0, 0.0]], "a quarter of the ink");
}

#[test]
fn a_character_style_keeps_the_color_of_a_mixed_stop() {
    let (mut s, _) = setup(INK);
    let attrs = json!({"fill": mixed_gradient(INK)});
    for (style, spot, want) in [("Spot", true, FILE_MIX), ("Process", false, [0.0, 0.5, 0.0, 0.0])] {
        run(&mut s, "swatch.edit", json!({"name": "Ink", "spot": spot, "global": true}));
        run(&mut s, "charStyle.new", json!({"name": style, "attrs": attrs}));
        let held = doc(&s).char_styles.iter().find(|st| st.name == style).unwrap().attrs["fill"].clone();
        near(stops(&serde_json::from_value(held).unwrap()).1, [want, [0.0, 0.5, 0.0, 0.0]], style);
    }
}
