//! The new-art template (M3.65): Stroke panel options and graphic styles chosen with nothing
//! selected, New Art Has Basic Appearance and `paint.default`.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Dash, LineCap, Node, StrokeLayer};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 20, "width": 60, "height": 40}))["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn invalid_new_art_basic_parameters_keep_the_preference_unchanged() {
    let mut s = session();
    let undo = undo_len(&s);
    for params in [json!({"on": "false"}), json!({"on": 1})] {
        assert!(s.execute("appearance.setNewArtBasic", &params).is_err(), "accepted {params}");
        assert!(s.prefs.new_art_basic, "changed the preference for {params}");
        assert_eq!(undo_len(&s), undo, "recorded undo for {params}");
    }
    // Left out, it toggles; a null is refused.
    assert_eq!(s.execute("appearance.setNewArtBasic", &json!(null)).unwrap(), json!({"on": false}));
    assert!(s.execute("appearance.setNewArtBasic", &json!({"on": null})).is_err());
    assert_eq!(s.execute("appearance.setNewArtBasic", &json!({})).unwrap(), json!({"on": true}));
}

#[test]
fn stroke_options_set_with_nothing_selected_carry_to_the_next_object() {
    let mut s = session();
    let before = rect(&mut s, 20.0);
    run(&mut s, "select.none", json!({}));
    let undo = undo_len(&s);
    run(&mut s, "stroke.set", json!({"cap": "round", "dash": [4, 2], "weight": 3, "endArrow": "Arrow"}));
    assert_eq!(undo_len(&s), undo, "no document change, no undo step");
    // The Stroke panel shows them with nothing selected.
    let shown = s.shown_stroke().unwrap();
    assert_eq!((shown.cap, shown.width, shown.dash.as_ref().map(|d| d.pattern.clone())), (LineCap::Round, 3.0, Some(vec![4.0, 2.0])));
    let id = rect(&mut s, 120.0);
    let st = node(&s, id).appearance.stroke().unwrap().clone();
    assert_eq!((st.cap, st.width, st.end_arrow.is_some()), (LineCap::Round, 3.0, true));
    assert_eq!(st.dash, Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() }));
    assert_eq!(node(&s, id).appearance.fill_paint(), Paint::solid(vectorcraft_color::Color::WHITE), "the fill stays the proxy's");
    assert_eq!(node(&s, before).appearance.stroke().unwrap().cap, LineCap::Butt, "art drawn before keeps its stroke");
    // Editing a selected object's stroke leaves the template alone.
    run(&mut s, "stroke.set", json!({"cap": "square"}));
    run(&mut s, "select.none", json!({}));
    assert_eq!(s.shown_stroke().unwrap().cap, LineCap::Round);
    // Other new art takes it too (a line still without a fill).
    let line = NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": 200, "x2": 200, "y2": 200}))["id"].as_u64().unwrap());
    let l = node(&s, line).appearance;
    assert_eq!((l.fill_paint(), l.stroke().unwrap().cap), (Paint::None, LineCap::Round));
    // Default Fill and Stroke resets the template.
    run(&mut s, "paint.default", json!({}));
    let plain = rect(&mut s, 200.0);
    assert_eq!(node(&s, plain).appearance, Appearance::default_art());
    assert!(s.shown_stroke().is_some_and(|st| st.dash.is_none() && st.cap == LineCap::Butt));
}

/// A rectangle with two fills, a drop shadow and 50% opacity, selected.
fn fancy(s: &mut Session) -> NodeId {
    let id = rect(s, 20.0);
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "appearance.addFill", json!({}));
    run(s, "paint.setFill", json!({"color": "#0000ff"}));
    run(s, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    run(s, "transparency.set", json!({"opacity": 50}));
    id
}

#[test]
fn with_basic_appearance_off_new_art_takes_the_last_selections_whole_appearance() {
    let mut s = session();
    assert!(s.prefs.new_art_basic, "on by default");
    let src = fancy(&mut s);
    run(&mut s, "select.none", json!({}));
    let basic = rect(&mut s, 120.0);
    let b = node(&s, basic);
    assert_eq!((b.appearance.items.len(), b.appearance.effects.len(), b.opacity), (2, 0, 1.0), "on: one fill and stroke");
    assert_eq!(run(&mut s, "appearance.setNewArtBasic", json!({})), json!({"on": false}), "no param toggles");
    run(&mut s, "select.set", json!({"ids": [src.0]}));
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 220.0);
    let (n, from) = (node(&s, id), node(&s, src));
    assert_eq!(n.appearance.items.iter().filter(|i| i.is_fill()).count(), 2, "both fills");
    assert_eq!(n.appearance.effects.len(), 1, "the drop shadow");
    assert!(n.appearance.approx_eq(&from.appearance));
    assert_eq!((n.opacity, n.blend), (0.5, BlendMode::Normal));
    let q = run(&mut s, "appearance.newArt", json!({}));
    assert_eq!((q["basic"].clone(), q["inherited"].clone(), q["opacity"].clone()), (json!(false), json!(true), json!(50.0)));
    // Back on, new art takes only the basic fill and stroke again.
    run(&mut s, "appearance.setNewArtBasic", json!({"on": true}));
    run(&mut s, "select.none", json!({}));
    let q = run(&mut s, "appearance.newArt", json!({}));
    assert_eq!((q["basic"].clone(), q["inherited"].clone(), q["opacity"].clone()), (json!(true), json!(false), json!(100.0)));
    let again = rect(&mut s, 300.0);
    let again = node(&s, again);
    assert_eq!((again.appearance.items.len(), again.appearance.effects.len(), again.opacity), (2, 0, 1.0));
}

/// The top stroke of a new line, drawn at height `y` and then deselected.
fn line_stroke(s: &mut Session, y: f64) -> StrokeLayer {
    let id = NodeId(run(s, "shape.line", json!({"x1": 10, "y1": y, "x2": 200, "y2": y}))["id"].as_u64().unwrap());
    run(s, "select.none", json!({}));
    node(s, id).appearance.stroke().unwrap().clone()
}

/// A stroke inherited while New Art Has Basic Appearance was off gives new art none of its options
/// once the option is on, and gives them again when it goes off.
#[test]
fn turning_basic_appearance_on_drops_the_inherited_stroke_options_at_once() {
    // A width profile with the other options of the Stroke panel, and a brush.
    for brushed in [false, true] {
        let mut s = session();
        run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
        run(&mut s, "shape.line", json!({"x1": 10, "y1": 20, "x2": 200, "y2": 20}));
        run(&mut s, "stroke.set", json!({"weight": 6}));
        if brushed {
            run(&mut s, "brush.new", json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 40, "size": 7}}));
            run(&mut s, "brush.apply", json!({"name": "Nib"}));
        } else {
            run(&mut s, "stroke.set", json!({"cap": "round", "join": "bevel", "dash": [4, 2], "endArrow": "Arrow", "profile": "lens"}));
        }
        run(&mut s, "select.none", json!({}));
        let inherited = line_stroke(&mut s, 60.0);
        if brushed {
            assert_eq!(inherited.brush.as_deref(), Some("Nib"));
        } else {
            assert!(inherited.profile.is_some() && inherited.dash.is_some() && inherited.end_arrow.is_some(), "{inherited:?}");
            assert_eq!(inherited.cap, LineCap::Round);
        }

        run(&mut s, "appearance.setNewArtBasic", json!({"on": true}));
        let plain = StrokeLayer::new(inherited.paint.clone(), 6.0);
        assert_eq!(s.shown_stroke().unwrap(), plain, "the Stroke panel shows what is drawn next, brushed {brushed}");
        assert_eq!(line_stroke(&mut s, 100.0), plain, "brushed {brushed}");

        // A weight, or an option set as it already is, leaves the inherited stroke for later.
        run(&mut s, "stroke.set", json!({"weight": 8, "cap": "butt"}));
        run(&mut s, "appearance.setNewArt", json!({"weight": 9, "fillOverprint": false, "strokeOverprint": false}));
        assert_eq!(line_stroke(&mut s, 120.0), StrokeLayer { width: 9.0, ..plain }, "brushed {brushed}");
        run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
        assert_eq!(line_stroke(&mut s, 140.0), StrokeLayer { width: 9.0, ..inherited }, "off again, brushed {brushed}");
    }
}

/// Stroke options set with nothing selected on top of an inherited look go with that look: none of
/// it is left once the option is on, except the fill, the stroke and the weight.
#[test]
fn turning_basic_appearance_on_drops_an_inherited_look_edited_since() {
    let mut s = session();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    fancy(&mut s);
    run(&mut s, "stroke.set", json!({"profile": "lens"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "stroke.set", json!({"weight": 6, "cap": "round"}));
    let edited = s.new_art();
    let st = edited.stroke().unwrap();
    assert_eq!((st.cap, st.width, st.profile.is_some(), edited.effects.len()), (LineCap::Round, 6.0, true, 1), "off: the look with the edit");

    run(&mut s, "appearance.setNewArtBasic", json!({"on": true}));
    let id = rect(&mut s, 120.0);
    let n = node(&s, id);
    assert_eq!(n.appearance, Appearance::basic(edited.fill_paint(), edited.stroke_paint(), 6.0));
    assert_eq!(n.opacity, 1.0);

    run(&mut s, "select.none", json!({}));
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    assert_eq!(s.new_art(), edited, "off again");
}

/// With the option on, a Stroke panel edit for new art starts from the plain stroke, not from one
/// inherited while the option was off.
#[test]
fn a_stroke_option_set_with_basic_appearance_on_brings_back_no_inherited_option() {
    let mut s = session();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "shape.line", json!({"x1": 10, "y1": 20, "x2": 200, "y2": 20}));
    run(&mut s, "stroke.set", json!({"weight": 6, "profile": "lens"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "appearance.setNewArtBasic", json!({"on": true}));
    run(&mut s, "stroke.set", json!({"cap": "round"}));
    let st = line_stroke(&mut s, 60.0);
    assert_eq!((st.cap, st.width, st.profile), (LineCap::Round, 6.0, None));
    // The stroke set for new art replaced the inherited one.
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    let st = line_stroke(&mut s, 100.0);
    assert_eq!((st.cap, st.width, st.profile), (LineCap::Round, 6.0, None));
}

#[test]
fn a_graphic_style_clicked_with_nothing_selected_styles_the_next_object() {
    let mut s = session();
    fancy(&mut s);
    // A placed gradient on the top fill: the style keeps it relative to the object's bounds.
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"stops": stops, "start": [20, 40], "end": [50, 40]}}));
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Fancy"}))["name"].as_str().unwrap().to_string();
    run(&mut s, "select.none", json!({}));
    let undo = undo_len(&s);
    assert_eq!(run(&mut s, "graphicStyle.apply", json!({"name": name})), json!({"newArt": true}));
    assert_eq!(undo_len(&s), undo);
    assert_eq!(run(&mut s, "appearance.newArt", json!({}))["graphicStyle"], json!("Fancy"));
    let id = NodeId(run(&mut s, "shape.ellipse", json!({"x": 200, "y": 100, "width": 100, "height": 50}))["id"].as_u64().unwrap());
    let n = node(&s, id);
    assert_eq!((n.appearance.items.len(), n.appearance.effects.len(), n.opacity), (3, 1, 0.5));
    // Linked to the style (its look, gradient placed on the ellipse's own bounds).
    let (g, linked) = s.selection_graphic_style().unwrap();
    assert_eq!((g.name.as_str(), linked), ("Fancy", true));
    // Alt-click (add) with nothing selected stacks a style on the template, unlinked.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": name, "add": true}));
    let q = run(&mut s, "appearance.newArt", json!({}));
    assert_eq!((q["appearance"]["items"].as_array().unwrap().len(), q["graphicStyle"].clone()), (6, Value::Null));
    assert!(s.execute("graphicStyle.apply", &json!({"name": name, "ids": []})).is_err(), "explicit ids that match nothing");
}

/// A style added (Alt-click) with nothing selected goes on top of the fill and stroke new art has.
#[test]
fn a_style_added_to_new_art_keeps_the_paints_under_it_and_its_own() {
    let mut s = session();
    painted(&mut s, 0.0, "#ff8800", "#0000ff", 3.0);
    run(&mut s, "graphicStyle.new", json!({"name": "Orange"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 7}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Orange", "add": true}));
    let id = rect(&mut s, 120.0);
    let ap = &node(&s, id).appearance;
    let paints = |fill: bool| ap.items.iter().filter(|it| it.is_fill() == fill).map(|it| it.paint().clone()).collect::<Vec<_>>();
    let solid = |hex: &str| Paint::solid(Color::from_hex(hex).unwrap());
    assert_eq!(paints(true), [solid("#00ff00"), solid("#ff8800")]);
    assert_eq!(paints(false), [solid("#ff0000"), solid("#0000ff")]);
    let widths: Vec<f64> = ap.items.iter().filter_map(|it| if let AppearanceItem::Stroke(st) = it { Some(st.width) } else { None }).collect();
    assert_eq!(widths, [7.0, 3.0]);

    // An `add` that is not true or false is refused, not read as false.
    run(&mut s, "select.none", json!({}));
    let before = run(&mut s, "appearance.newArt", json!({}));
    assert!(s.execute("graphicStyle.apply", &json!({"name": "Orange", "add": "true"})).is_err());
    assert_eq!(run(&mut s, "appearance.newArt", json!({})), before);
}

/// A rectangle with this fill, stroke and weight, selected.
fn painted(s: &mut Session, x: f64, fill: &str, stroke: &str, weight: f64) -> NodeId {
    let id = rect(s, x);
    run(s, "paint.setFill", json!({"color": fill}));
    run(s, "paint.setStroke", json!({"color": stroke}));
    run(s, "stroke.set", json!({"weight": weight}));
    id
}

fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
}

#[test]
fn selecting_an_object_gives_new_art_its_fill_stroke_and_weight_with_basic_appearance_on() {
    let mut s = session();
    assert!(s.prefs.new_art_basic, "on by default");
    let green = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    painted(&mut s, 120.0, "#0000ff", "#000000", 2.0);
    select(&mut s, &[green]);
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 220.0);
    let (n, from) = (node(&s, id).appearance, node(&s, green).appearance);
    assert_eq!((n.fill_paint(), n.stroke_paint(), n.stroke_width()), (from.fill_paint(), from.stroke_paint(), 5.0));
}

#[test]
fn with_basic_appearance_on_only_the_basic_fill_and_stroke_follow_the_selection() {
    let mut s = session();
    let src = fancy(&mut s);
    painted(&mut s, 120.0, "#00ff00", "#000000", 2.0);
    select(&mut s, &[src]);
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 220.0);
    let n = node(&s, id);
    assert_eq!(n.appearance.fill_paint(), node(&s, src).appearance.fill_paint(), "the top fill");
    assert_eq!((n.appearance.items.len(), n.appearance.effects.len(), n.opacity), (2, 0, 1.0), "one fill and stroke, nothing else");
}

#[test]
fn a_paint_the_selected_objects_do_not_share_stays_as_it_was() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let b = painted(&mut s, 120.0, "#0000ff", "#00ff00", 5.0);
    painted(&mut s, 220.0, "#ffff00", "#000000", 1.0);
    let before = s.paint.fill.clone();
    select(&mut s, &[a, b]);
    assert_eq!(s.paint.fill, before, "the fills differ");
    assert_eq!((s.paint.stroke.clone(), s.paint.stroke_width), (node(&s, a).appearance.stroke_paint(), 5.0), "the strokes are shared");
}

fn add(s: &mut Session, id: NodeId) {
    run(s, "select.add", json!({"ids": [id.0]}));
}

/// Objects added one at a time are compared with the objects already selected: a fill and weight
/// they all share loads, one they don't stays as it was.
#[test]
fn objects_added_one_at_a_time_load_only_the_paints_all_selected_objects_share() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let b = painted(&mut s, 120.0, "#ff0000", "#00ff00", 5.0);
    let c = painted(&mut s, 220.0, "#0000ff", "#00ff00", 1.0);
    let red = node(&s, a).appearance.fill_paint();
    run(&mut s, "select.none", json!({}));
    add(&mut s, a);
    (s.paint.fill, s.paint.stroke_width) = (Paint::None, 0.5);
    add(&mut s, b);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (red, 5.0), "a and b share them");
    (s.paint.fill, s.paint.stroke_width) = (Paint::None, 0.5);
    add(&mut s, c);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 0.5), "c's differ");
}

/// An edit of the selected objects between two additions is read: the objects selected before it
/// are compared as the edit left them.
#[test]
fn an_object_added_after_an_edit_is_compared_with_the_edited_objects() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let b = painted(&mut s, 120.0, "#ff0000", "#00ff00", 5.0);
    let c = painted(&mut s, 220.0, "#0000ff", "#00ff00", 5.0);
    let blue = node(&s, c).appearance.fill_paint();
    run(&mut s, "select.none", json!({}));
    add(&mut s, a);
    add(&mut s, b);
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [a.0, b.0]}));
    s.paint.fill = Paint::None;
    add(&mut s, c);
    assert_eq!(s.paint.fill, blue, "a, b and c are all blue now");
}

fn toggle(s: &mut Session, id: NodeId) {
    run(s, "select.toggle", json!({"id": id.0}));
}

/// Objects taken out one at a time leave the others to be compared: a fill and weight the objects
/// left share loads, one they don't stays as it was.
#[test]
fn objects_taken_out_one_at_a_time_load_only_the_paints_the_objects_left_share() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let b = painted(&mut s, 120.0, "#00ffff", "#00ff00", 5.0);
    let c = painted(&mut s, 220.0, "#0000ff", "#00ff00", 1.0);
    let d = painted(&mut s, 320.0, "#ff0000", "#00ff00", 5.0);
    let red = node(&s, a).appearance.fill_paint();
    select(&mut s, &[a, b, c, d]);
    (s.paint.fill, s.paint.stroke_width) = (Paint::None, 0.5);
    toggle(&mut s, c);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 5.0), "a, b and d share the weight, not the fill");
    s.paint.stroke_width = 0.5;
    toggle(&mut s, b);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (red, 5.0), "a and d share both");
}

/// Taking out every object with the fill met first leaves the other objects' fills to compare.
#[test]
fn taking_out_the_objects_with_the_first_fill_compares_the_fills_left() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let b = painted(&mut s, 120.0, "#0000ff", "#00ff00", 5.0);
    let c = painted(&mut s, 220.0, "#0000ff", "#00ff00", 5.0);
    let blue = node(&s, b).appearance.fill_paint();
    select(&mut s, &[a, b, c]);
    s.paint.fill = Paint::None;
    toggle(&mut s, a);
    assert_eq!(s.paint.fill, blue, "b and c are both blue");
}

#[test]
fn art_without_paint_leaves_the_proxies_as_they_were() {
    let mut s = session();
    painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let (fill, stroke) = (s.paint.fill.clone(), s.paint.stroke.clone());
    let dir = super::links::Folder::new("new-art-image");
    let path = dir.file("pic.png");
    super::links::write(&path, &super::links::png(4, 4, super::links::RED));
    let image = super::links::place(&mut s, &path);
    run(&mut s, "select.none", json!({}));
    select(&mut s, &[image]);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width), (fill, stroke, 5.0), "new art stays visible");
}

#[test]
fn an_object_without_a_stroke_clears_the_stroke_and_keeps_the_weight() {
    let mut s = session();
    let bare = rect(&mut s, 20.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    painted(&mut s, 120.0, "#0000ff", "#000000", 7.0);
    select(&mut s, &[bare]);
    assert_eq!((s.paint.stroke.clone(), s.paint.stroke_width), (Paint::None, 7.0));
}

#[test]
fn a_selected_gradient_loads_without_its_place_on_the_object() {
    let mut s = session();
    let src = rect(&mut s, 20.0);
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"stops": stops, "start": [20, 40], "end": [50, 40]}}));
    painted(&mut s, 120.0, "#0000ff", "#000000", 2.0);
    select(&mut s, &[src]);
    assert!(matches!(s.paint.fill, Paint::Gradient(_)), "{:?}", s.paint.fill);
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 220.0);
    assert!(matches!(node(&s, id).appearance.fill_paint(), Paint::Gradient(_)));
}

#[test]
fn selecting_leaves_the_stroke_panels_options_for_new_art_alone() {
    let mut s = session();
    let plain = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "stroke.set", json!({"cap": "round", "dash": [4, 2]}));
    select(&mut s, &[plain]);
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 120.0);
    let st = node(&s, id).appearance.stroke().unwrap().clone();
    assert_eq!((st.paint.clone(), st.width), (node(&s, plain).appearance.stroke_paint(), 5.0));
    assert_eq!((st.cap, st.dash.map(|d| d.pattern)), (LineCap::Round, Some(vec![4.0, 2.0])));
}

#[test]
fn a_sampled_paint_stays_until_the_selection_changes() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let sampled = Paint::solid(vectorcraft_color::Color::WHITE);
    s.paint.fill = sampled.clone();
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    assert_eq!(s.paint.fill, sampled, "not a selection command");
    select(&mut s, &[a]);
    assert_eq!(s.paint.fill, sampled, "the same selection again");
    run(&mut s, "select.none", json!({}));
    assert_eq!(s.paint.fill, sampled, "nothing selected shows nothing to load");
    select(&mut s, &[a]);
    assert_eq!(s.paint.fill, node(&s, a).appearance.fill_paint(), "selected anew");
}

#[test]
fn targeting_a_layer_loads_the_paints_of_its_contents() {
    let mut s = session();
    let a = painted(&mut s, 20.0, "#ff0000", "#00ff00", 5.0);
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "layer.target", json!({"id": layer.0}));
    assert_eq!(s.paint.fill, node(&s, a).appearance.fill_paint());
}

#[test]
fn the_option_round_trips_with_the_preferences() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "newArtBasic", "value": false}));
    assert!(!s.prefs.new_art_basic);
    assert_eq!(run(&mut s, "prefs.get", json!({"key": "newArtBasic"})), json!(false));
    let json = s.prefs.to_json();
    assert_eq!(json["newArtBasic"], json!(false));
    let back: Prefs = serde_json::from_value(json).unwrap();
    assert_eq!(back, s.prefs);
    // Older preference files load with it on.
    let old: Prefs = serde_json::from_value(json!({"keyboardIncrement": 2})).unwrap();
    assert!(old.new_art_basic);
}

/// Line Segment Tool Options' Fill Line: `shape.line {fill: true}` gives the line the current
/// fill; without it a new line has none.
#[test]
fn fill_line_gives_a_new_line_the_current_fill() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let plain = NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": 20, "x2": 200, "y2": 80}))["id"].as_u64().unwrap());
    let filled = NodeId(run(&mut s, "shape.line", json!({"x1": 10, "y1": 20, "x2": 200, "y2": 80, "fill": true}))["id"].as_u64().unwrap());
    assert_eq!(node(&s, plain).appearance.fill_paint(), Paint::None);
    assert_eq!(node(&s, filled).appearance.fill_paint(), s.paint.fill);
    assert_ne!(s.paint.fill, Paint::None);
    assert!(s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 1, "y2": 1, "fill": "yes"})).is_err());
}

/// `appearance.setNewArt` sets what the next object gets while the selection keeps its own look.
#[test]
fn set_new_art_changes_the_next_object_and_not_the_selection() {
    let mut s = session();
    let picked = rect(&mut s, 20.0);
    run(&mut s, "select.set", json!({"ids": [picked.0]}));
    let (look, undo, recent, active) = (node(&s, picked).appearance, undo_len(&s), s.recent_colors.clone(), s.fill_active);
    let r = run(
        &mut s,
        "appearance.setNewArt",
        json!({"fill": {"color": "#ff0000"}, "stroke": {"none": true}, "weight": 4, "cap": "round", "dash": [3, 1], "dashOffset": 1, "fillOverprint": true}),
    );
    assert_eq!(r, json!({"changed": true}));
    assert_eq!(node(&s, picked).appearance, look, "the selected art kept its look");
    assert_eq!(s.doc().unwrap().selection.objects, vec![picked]);
    assert_eq!((undo_len(&s), &s.recent_colors, s.fill_active), (undo, &recent, active));
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 200.0);
    let ap = node(&s, id).appearance;
    let (fill, st) = (ap.fill().unwrap(), ap.stroke().unwrap());
    assert_eq!(fill.paint, Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    assert!(fill.overprint);
    assert_eq!((st.paint.clone(), st.width, st.cap), (Paint::None, 4.0, LineCap::Round));
    assert_eq!(st.dash, Some(Dash { pattern: vec![3.0, 1.0], offset: 1.0, ..Default::default() }));
    // The same values again change nothing.
    assert_eq!(run(&mut s, "appearance.setNewArt", json!({"weight": 4, "cap": "round"})), json!({"changed": false}));
}

#[test]
fn set_new_art_refuses_bad_values_with_nothing_changed() {
    let mut s = session();
    let before = s.paint.clone();
    for params in [
        json!({"weight": -1}),
        json!({"weight": 1001}),
        json!({"weight": "3"}),
        json!({"miterLimit": 0.5}),
        json!({"cap": "flat"}),
        json!({"join": 2}),
        json!({"dash": [0, 0]}),
        json!({"dash": [-1]}),
        json!({"dash": "4 2"}),
        json!({"dashOffset": 2}),
        json!({"fill": "#ff0000"}),
        json!({"fill": {}}),
        json!({"fill": {"color": "#ff0000"}, "weight": -1}),
        json!({"stroke": {"tint": 50, "color": "#000000"}}),
        json!({"fillOverprint": "yes"}),
        json!({"widht": 3}),
        // A setting a paint does not take, here or nested in it, is refused too.
        json!({"fill": {"color": "#ff0000", "opacity": 25}}),
        json!({"stroke": {"none": true, "weight": 2}}),
    ] {
        assert!(s.execute("appearance.setNewArt", &params).is_err(), "accepted {params}");
        assert_eq!(s.paint, before, "changed new art for {params}");
    }
}

#[test]
fn set_new_art_refuses_a_tint_on_a_pattern_without_a_swatch_entry() {
    let mut s = session();
    let id = rect(&mut s, 20.0);
    let name = run(&mut s, "object.pattern.make", json!({"ids": [id.0], "edit": false}))["name"].as_str().unwrap().to_string();
    run(&mut s, "select.none", json!({}));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_swatch(&name);
    let before = s.paint.clone();
    assert!(s.execute("appearance.setNewArt", &json!({"fill": {"swatch": name, "tint": 50}})).is_err(), "accepted a tint on {name}");
    assert_eq!(s.paint, before);
    assert_eq!(run(&mut s, "appearance.setNewArt", json!({"fill": {"swatch": name}})), json!({"changed": true}));
}

#[test]
fn set_new_art_refuses_a_swatch_that_is_not_a_name() {
    let mut s = session();
    let before = s.paint.clone();
    for p in [json!({"fill": {"swatch": 7, "color": "#ff0000"}}), json!({"stroke": {"swatch": null, "color": "#ff0000"}})] {
        assert!(s.execute("appearance.setNewArt", &p).is_err(), "accepted {p}");
        assert_eq!(s.paint, before, "{p} changed new art");
    }
}

#[test]
fn set_new_art_refuses_while_new_art_takes_the_selected_look() {
    let mut s = session();
    let picked = rect(&mut s, 20.0);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [picked.0]}));
    let before = s.paint.clone();
    assert!(s.execute("appearance.setNewArt", &json!({"weight": 7})).is_err());
    assert_eq!(s.paint, before);
    run(&mut s, "select.none", json!({}));
    assert_eq!(run(&mut s, "appearance.setNewArt", json!({"weight": 7})), json!({"changed": true}));
    assert_eq!(s.new_art().stroke().unwrap().width, 7.0);
}

fn new_type(s: &mut Session, p: Value) -> Node {
    let id = NodeId(run(s, "text.create", p)["id"].as_u64().unwrap());
    node(s, id)
}

/// The fill of `n`'s first run of characters.
fn char_fill(n: &Node) -> Paint {
    match &n.kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.fill.clone(),
        _ => panic!("{} is not type", n.id.0),
    }
}

/// Type with a second fill and a drop shadow on the object, selected.
fn styled_type(s: &mut Session) -> NodeId {
    let id = NodeId(run(s, "text.create", json!({"x": 20, "y": 60, "text": "RIP", "size": 30}))["id"].as_u64().unwrap());
    run(s, "appearance.addFill", json!({}));
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    run(s, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    id
}

#[test]
fn with_basic_appearance_off_new_type_takes_the_last_selections_fills_and_effects() {
    let mut s = session();
    let group = run(&mut s, "object.newGroup", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.none", json!({}));
    let src = styled_type(&mut s);
    let from = node(&s, src).appearance;
    assert_eq!(from.effects.len(), 1);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [src.0]}));
    run(&mut s, "select.none", json!({}));
    let n = new_type(&mut s, json!({"x": 200, "y": 200, "text": "new"}));
    assert_eq!(n.appearance.effects.len(), 1, "the drop shadow");
    assert_eq!(n.appearance.items.iter().filter(|i| i.is_fill()).count(), from.items.iter().filter(|i| i.is_fill()).count());
    assert_eq!(n.appearance.fill_paint(), from.fill_paint(), "the template keeps its own fill");
    // Override Character Color: the object's fill shows instead of the characters' own.
    assert_eq!(char_fill(&n), Paint::None);
    // Type placed in a group takes it too, and a color given keeps the characters' fill.
    run(&mut s, "select.set", json!({"ids": [src.0]}));
    run(&mut s, "select.none", json!({}));
    let g = new_type(&mut s, json!({"x": 200, "y": 250, "text": "in", "parent": group, "color": "#00ff00"}));
    assert_eq!(g.appearance.effects.len(), 1);
    assert_ne!(char_fill(&g), Paint::None);
}

#[test]
fn new_type_keeps_plain_characters_without_a_template_beyond_a_basic_fill_and_stroke() {
    let mut s = session();
    let plain = new_type(&mut s, json!({"x": 20, "y": 60, "text": "a"}));
    assert!(plain.appearance.items.is_empty() && plain.appearance.effects.is_empty());
    // Option on: a styled selection gives new type only its basic paints, so it stays plain.
    let src = styled_type(&mut s);
    run(&mut s, "select.none", json!({}));
    let n = new_type(&mut s, json!({"x": 200, "y": 200, "text": "b"}));
    assert_eq!((n.appearance.items.len(), n.appearance.effects.len(), char_fill(&n)), (0, 0, char_fill(&plain)));
    // Option off with plain type last selected: its characters' basic look, no fills of the object.
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [n.id.0]}));
    run(&mut s, "select.none", json!({}));
    let m = new_type(&mut s, json!({"x": 200, "y": 250, "text": "c"}));
    assert_eq!((m.appearance.items.len(), char_fill(&m)), (0, char_fill(&plain)));
    assert!(node(&s, src).appearance.effects.len() == 1, "the source keeps its look");
}

#[test]
fn a_graphic_style_clicked_with_nothing_selected_styles_the_next_type() {
    let mut s = session();
    fancy(&mut s);
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Fancy"}))["name"].as_str().unwrap().to_string();
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": name}));
    let n = new_type(&mut s, json!({"x": 200, "y": 200, "text": "styled"}));
    assert_eq!((n.appearance.items.iter().filter(|i| i.is_fill()).count(), n.appearance.effects.len()), (2, 1));
    assert_eq!(char_fill(&n), Paint::None);
    // With Override Character Color off the characters keep their fill under the style's.
    run(&mut s, "graphicStyle.setOptions", json!({"overrideCharColor": false}));
    run(&mut s, "select.none", json!({}));
    let kept = new_type(&mut s, json!({"x": 200, "y": 250, "text": "kept"}));
    assert_eq!(kept.appearance.effects.len(), 1);
    assert_ne!(char_fill(&kept), Paint::None);
}

#[test]
fn new_art_and_type_from_a_knockout_style_stay_linked_to_it() {
    let mut s = session();
    rect(&mut s, 20.0);
    run(&mut s, "transparency.set", json!({"knockout": "on", "isolate": true}));
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Knockout"}))["name"].as_str().unwrap().to_string();
    for (make, p) in
        [("shape.rectangle", json!({"x": 200, "y": 200, "width": 40, "height": 30})), ("text.create", json!({"x": 200, "y": 200, "text": "k"}))]
    {
        run(&mut s, "select.none", json!({}));
        run(&mut s, "graphicStyle.apply", json!({"name": name}));
        run(&mut s, make, p);
        assert_eq!(s.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked)), Some((name.clone(), true)), "{make}");
    }
}

#[test]
fn a_basic_graphic_style_picked_with_basic_appearance_off_styles_each_new_type() {
    let mut s = session();
    let src = painted(&mut s, 20.0, "#ff0000", "#0000ff", 2.0);
    let red = node(&s, src).appearance.fill_paint();
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Plain"}))["name"].as_str().unwrap().to_string();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": name}));
    // The first type is linked to the style, so the next one, taking its look, gets it too.
    for (y, text) in [(200, "one"), (250, "two")] {
        let n = new_type(&mut s, json!({"x": 200, "y": y, "text": text}));
        assert_eq!(n.appearance.fill_paint(), red, "{text}");
        assert_eq!(s.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked)), Some((name.clone(), true)), "{text}");
        run(&mut s, "select.none", json!({}));
    }
}

#[test]
fn new_type_that_text_wrap_moves_takes_the_styles_gradient_on_the_frame_it_ends_with() {
    let mut s = session();
    let group = run(&mut s, "object.newGroup", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 80}));
    // A placed vertical gradient, top to bottom of the rectangle.
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"stops": stops, "start": [50, 0], "end": [50, 80]}}));
    let name = run(&mut s, "graphicStyle.new", json!({"name": "Vertical"}))["name"].as_str().unwrap().to_string();
    run(&mut s, "object.textWrap.make", json!({"offset": 0}));
    let style = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == name).unwrap().clone();
    assert!(style.unit_box && style.appearance.has_placed_gradient());
    let area = json!({"width": 100, "height": 20, "fit": "autoHeight"});
    // Drawn behind the wrap object, and placed into a group below it.
    for p in [
        json!({"x": 0, "y": 0, "text": "a", "size": 12, "area": area}),
        json!({"x": 0, "y": 0, "text": "a", "size": 12, "area": area, "parent": group}),
    ] {
        run(&mut s, "select.none", json!({}));
        run(&mut s, "view.drawMode", json!({"mode": if p.get("parent").is_some() { "normal" } else { "behind" }}));
        run(&mut s, "graphicStyle.apply", json!({"name": name}));
        let n = new_type(&mut s, p.clone());
        let b = n.geometric_bounds().unwrap();
        assert!(b.height() > 80.0, "the frame grows below the wrap object: {b:?} ({p})");
        let mut placed = style.appearance.clone();
        placed.rebase_gradients(vectorcraft_doc::GraphicStyle::UNIT_BOX, b);
        assert_eq!(*n.appearance, placed, "{p}");
    }
}

#[test]
fn new_art_in_another_document_is_not_linked_to_a_style_of_the_same_name() {
    let mut s = session();
    // The other document is open before the style is picked, as a new one resets the look.
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    fancy(&mut s);
    run(&mut s, "transparency.set", json!({"knockout": "on", "isolate": true}));
    run(&mut s, "graphicStyle.new", json!({"name": "Shared"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Shared"}));
    s.set_active(1);
    rect(&mut s, 20.0);
    run(&mut s, "graphicStyle.new", json!({"name": "Shared"}));
    for (make, p) in
        [("shape.rectangle", json!({"x": 200, "y": 200, "width": 40, "height": 30})), ("text.create", json!({"x": 200, "y": 200, "text": "k"}))]
    {
        run(&mut s, "select.none", json!({}));
        let id = NodeId(run(&mut s, make, p)["id"].as_u64().unwrap());
        let n = node(&s, id);
        assert_eq!((n.extras().graphic_style, n.isolate), (None, false), "{make}");
        assert_eq!(n.appearance.effects.len(), 1, "{make} keeps the template's look");
    }
    // Back in the document the style came from, new art is linked to it again.
    s.set_active(0);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "text.create", json!({"x": 200, "y": 200, "text": "k"}));
    assert_eq!(s.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked)), Some(("Shared".to_string(), true)));
}

#[test]
fn new_type_in_another_document_takes_a_basic_styles_look_and_transparency() {
    let mut s = session();
    // The other document is open before the style is picked, as a new one resets the look.
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    let src = painted(&mut s, 20.0, "#ff0000", "#0000ff", 2.0);
    let red = node(&s, src).appearance.fill_paint();
    run(&mut s, "transparency.set", json!({"opacity": 50, "blend": "multiply"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Red"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Red"}));
    s.set_active(1);
    let n = new_type(&mut s, json!({"x": 200, "y": 200, "text": "k"}));
    assert_eq!(n.appearance.fill_paint(), red, "the style's fill");
    assert_eq!((n.opacity, n.blend), (0.5, BlendMode::Multiply), "the style's transparency");
    assert_eq!(n.extras().graphic_style, None, "no link to a style of another document");
}

#[test]
fn new_art_and_type_from_a_style_redefined_after_it_was_picked_keep_the_picked_look_unlinked() {
    let mut s = session();
    fancy(&mut s);
    run(&mut s, "graphicStyle.new", json!({"name": "Picked"}));
    let other = painted(&mut s, 120.0, "#00ff00", "#000000", 3.0);
    run(&mut s, "transparency.set", json!({"knockout": "on", "isolate": true}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Picked"}));
    let picked = s.new_art();
    let redefine = |s: &mut Session| run(s, "graphicStyle.redefine", json!({"name": "Picked", "id": other.0}));
    let linked = |s: &mut Session| run(s, "appearance.newArt", json!({}))["graphicStyle"].clone();
    let make =
        [("shape.rectangle", json!({"x": 200, "y": 200, "width": 40, "height": 30})), ("text.create", json!({"x": 200, "y": 200, "text": "k"}))];
    redefine(&mut s);
    assert_eq!(linked(&mut s), Value::Null);
    // Undone, the style has the picked look again, and new art links to it.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(linked(&mut s), json!("Picked"));
    for (cmd, p) in &make {
        run(&mut s, "select.none", json!({}));
        run(&mut s, cmd, p.clone());
        assert_eq!(s.selection_graphic_style().map(|(g, linked)| (g.name.clone(), linked)), Some(("Picked".to_string(), true)), "{cmd}");
    }
    redefine(&mut s);
    assert_eq!(linked(&mut s), Value::Null);
    for (cmd, p) in &make {
        run(&mut s, "select.none", json!({}));
        let id = NodeId(run(&mut s, cmd, p.clone())["id"].as_u64().unwrap());
        let n = node(&s, id);
        assert_eq!((n.extras().graphic_style, n.isolate, n.opacity), (None, false, 0.5), "{cmd}: the picked transparency, unlinked");
        assert_eq!((n.appearance.effects.len(), n.appearance.fill_paint()), (1, picked.fill_paint()), "{cmd}: the picked look");
    }
}

/// Add library pattern `name` with nothing selected, and paint new art's `apply` with it when given.
fn add_pattern(s: &mut Session, name: &str, apply: Option<&str>) {
    let mut p = json!({"library": "geometric-patterns", "names": [name]});
    if let Some(apply) = apply {
        p["apply"] = json!(apply);
    }
    run(s, "swatch.library.add", p);
}

/// The fill and stroke paint of a rectangle drawn now, which leaves no undo step and no selection.
fn drawn(s: &mut Session) -> (Paint, Paint) {
    let id = rect(s, 200.0);
    let n = node(s, id);
    run(s, "edit.undo", json!({}));
    run(s, "select.none", json!({}));
    (n.appearance.fill_paint(), n.appearance.stroke_paint())
}

fn is_pattern(p: &Paint, name: &str) -> bool {
    matches!(p, Paint::Pattern { pattern, .. } if pattern == name)
}

#[test]
fn undo_of_an_applied_library_pattern_gives_new_art_its_paints_before_it() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    let before = drawn(&mut s);
    for apply in ["fill", "stroke"] {
        add_pattern(&mut s, "Polka Dots", Some(apply));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), before, "{apply}: the proxies after Undo");
        assert_eq!(drawn(&mut s), before, "{apply}: art drawn after Undo");
    }
}

#[test]
fn redo_gives_new_art_the_pattern_back_unless_a_paint_was_chosen_since() {
    let mut s = session();
    let white = s.paint.fill.clone();
    run(&mut s, "paint.setStroke", json!({"color": "#ffffff"}));
    let source = rect(&mut s, 20.0);
    run(&mut s, "select.none", json!({}));
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    assert!(is_pattern(&drawn(&mut s).0, "Polka Dots"));
    // The fill chosen after Undo is the one that already stood in for the pattern.
    for (cmd, p) in [
        ("paint.setFill", json!({"color": "#ffffff"})),
        ("appearance.setNewArt", json!({"fill": {"color": "#ffffff"}})),
        ("appearance.copyFrom", json!({"source": source.0, "defaultsOnly": true})),
        ("paint.swap", json!({"defaultsOnly": true})),
    ] {
        add_pattern(&mut s, "Polka Dots", Some("fill"));
        while s.doc().unwrap().doc.pattern("Polka Dots").is_some() {
            run(&mut s, "edit.undo", json!({}));
        }
        run(&mut s, cmd, p);
        run(&mut s, "edit.redo", json!({}));
        assert!(s.doc().unwrap().doc.pattern("Polka Dots").is_some());
        assert_eq!(s.paint.fill, white, "{cmd}");
    }
}

#[test]
fn redo_keeps_the_stand_in_fill_taken_from_a_selection() {
    for (basic, inherited) in [(true, false), (false, false), (false, true)] {
        let mut s = session();
        let white = s.paint.fill.clone();
        let source = rect(&mut s, 20.0);
        run(&mut s, "select.none", json!({}));
        run(&mut s, "appearance.setNewArtBasic", json!({"on": basic}));
        if inherited {
            run(&mut s, "select.set", json!({"ids": [source.0]}));
            run(&mut s, "select.none", json!({}));
        }
        add_pattern(&mut s, "Polka Dots", Some("fill"));
        assert!(is_pattern(&s.paint.fill, "Polka Dots"));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.paint.fill, white);
        run(&mut s, "select.set", json!({"ids": [source.0]}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "edit.redo", json!({}));
        assert!(s.doc().unwrap().doc.pattern("Polka Dots").is_some());
        assert_eq!(s.paint.fill, white, "basic appearance {basic}, already inherited {inherited}");
    }
}

#[test]
fn undo_steps_back_through_the_patterns_new_art_had_and_redo_steps_forward() {
    let mut s = session();
    let white = s.paint.fill.clone();
    let names: Vec<String> = run(&mut s, "swatch.library.get", json!({"library": "geometric-patterns"}))["swatches"]
        .as_array()
        .unwrap()
        .iter()
        .take(2)
        .map(|w| w["name"].as_str().unwrap().to_string())
        .collect();
    let (first, second) = (names[0].as_str(), names[1].as_str());
    add_pattern(&mut s, first, Some("fill"));
    add_pattern(&mut s, second, Some("fill"));
    run(&mut s, "edit.undo", json!({}));
    assert!(is_pattern(&s.paint.fill, first));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.fill, white);
    run(&mut s, "edit.redo", json!({}));
    assert!(is_pattern(&s.paint.fill, first));
    run(&mut s, "edit.redo", json!({}));
    assert!(is_pattern(&s.paint.fill, second));
}

#[test]
fn a_pattern_added_again_without_applying_it_does_not_repaint_new_art() {
    let mut s = session();
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    run(&mut s, "edit.undo", json!({}));
    add_pattern(&mut s, "Polka Dots", None);
    assert_eq!(s.paint.fill, white);
    // Nor does stepping over that edit.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(drawn(&mut s).0, white);
}

#[test]
fn new_art_in_a_document_without_its_pattern_takes_the_paint_before_it() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let red = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    s.set_active(1);
    assert_eq!(drawn(&mut s).0, red);
    // A pattern of that name added there does not repaint new art there.
    add_pattern(&mut s, "Polka Dots", None);
    assert_eq!(s.paint.fill, red);
    s.set_active(0);
    assert!(is_pattern(&drawn(&mut s).0, "Polka Dots"), "back in the pattern's document");
    // A fill chosen in the other document stays.
    s.set_active(1);
    run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
    let green = s.paint.fill.clone();
    s.set_active(0);
    assert_eq!(drawn(&mut s).0, green);
}

#[test]
fn a_pasted_look_keeps_the_stand_in_fill_when_switching_back() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    let white = s.paint.fill.clone();
    rect(&mut s, 20.0);
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "select.none", json!({}));
    // Pasting takes a different look even though the stand-in fill is white.
    run(&mut s, "stroke.set", json!({"weight": 3}));
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    s.set_active(1);
    assert_eq!(s.paint.fill, white);
    run(&mut s, "edit.paste", json!({}));
    s.set_active(0);
    assert!(s.doc().unwrap().selection.is_empty());
    assert_eq!(s.paint.fill, white);
}

#[test]
fn switching_documents_keeps_the_earlier_patterns_for_undo() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    add_pattern(&mut s, "Fine Dots", Some("fill"));
    s.set_active(1);
    assert_eq!(s.paint.fill, white);
    s.set_active(0);
    assert!(is_pattern(&s.paint.fill, "Fine Dots"));
    run(&mut s, "edit.undo", json!({}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.fill, white);
}

/// The fill and stroke a document of color mode `mode` starts new art with.
fn shipped(mode: ColorMode) -> (Paint, Paint) {
    let (white, black) = match mode {
        ColorMode::Rgb => (Color::WHITE, Color::BLACK),
        ColorMode::Cmyk => (Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)),
    };
    (Paint::solid(white), Paint::solid(black))
}

/// An RGB document in tab 0 and a CMYK one in tab 1, with the RGB one in front and new art's look
/// untouched.
fn rgb_and_cmyk() -> Session {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
    s.set_active(0);
    s
}

#[test]
fn the_default_look_takes_the_color_mode_of_the_document_in_front() {
    let mut s = rgb_and_cmyk();
    // A stroke option and a click on art in the default look choose no color.
    run(&mut s, "stroke.set", json!({"weight": 3, "cap": "round"}));
    for (tab, mode) in [(0, ColorMode::Rgb), (1, ColorMode::Cmyk), (0, ColorMode::Rgb), (1, ColorMode::Cmyk)] {
        s.set_active(tab);
        let id = rect(&mut s, 20.0);
        let n = node(&s, id);
        assert_eq!((n.appearance.fill_paint(), n.appearance.stroke_paint()), shipped(mode), "tab {tab}");
        let line = n.appearance.stroke().unwrap();
        assert_eq!((line.width, line.cap), (3.0, LineCap::Round), "tab {tab}");
        run(&mut s, "select.none", json!({}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
    }
    // Closing the document in front brings another one there.
    run(&mut s, "file.close", json!({"index": 1}));
    assert_eq!(drawn(&mut s), shipped(ColorMode::Rgb));
}

#[test]
fn default_fill_and_stroke_gives_back_the_look_that_follows_the_color_mode() {
    let mut s = rgb_and_cmyk();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "paint.setStroke", json!({"color": "#0000ff"}));
    run(&mut s, "paint.default", json!({}));
    s.set_active(1);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Cmyk));
}

#[test]
fn a_chosen_paint_keeps_its_color_mode_when_the_document_changes() {
    let (_, black) = shipped(ColorMode::Cmyk);
    // Also a paint equal to the default one, chosen by hand; the stroke nobody chose still follows.
    for color in ["#ff0000", "#ffffff"] {
        let mut s = rgb_and_cmyk();
        run(&mut s, "paint.setFill", json!({"color": color}));
        let chosen = s.paint.fill.clone();
        s.set_active(1);
        assert_eq!(drawn(&mut s), (chosen.clone(), black.clone()), "{color}");
        s.set_active(0);
        assert_eq!(drawn(&mut s), (chosen, shipped(ColorMode::Rgb).1), "{color}");
    }
    // Inverting the default with nothing selected chooses a color, also when a second Invert gives white again.
    let mut s = rgb_and_cmyk();
    run(&mut s, "paint.invert", json!({}));
    assert_eq!(s.paint.fill, shipped(ColorMode::Rgb).1);
    run(&mut s, "paint.invert", json!({}));
    s.set_active(1);
    assert_eq!(drawn(&mut s), (shipped(ColorMode::Rgb).0, black));
    // A fill taken from the selection is a choice as well.
    let mut s = rgb_and_cmyk();
    let id = painted(&mut s, 20.0, "#ff0000", "#0000ff", 2.0);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.default", json!({}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let taken = (s.paint.fill.clone(), s.paint.stroke.clone());
    s.set_active(1);
    assert_eq!(drawn(&mut s), taken);
}

#[test]
fn a_graphic_style_with_the_default_colors_keeps_them_in_a_document_of_the_other_mode() {
    let mut s = rgb_and_cmyk();
    rect(&mut s, 20.0);
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "graphicStyle.new", json!({"name": "Half"}));
    run(&mut s, "select.none", json!({}));
    for add in [false, true] {
        run(&mut s, "paint.default", json!({}));
        run(&mut s, "graphicStyle.apply", json!({"name": "Half", "add": add}));
        s.set_active(1);
        assert_eq!(drawn(&mut s), shipped(ColorMode::Rgb), "add: {add}");
        s.set_active(0);
    }
}

#[test]
fn the_default_paint_behind_a_missing_pattern_follows_the_color_mode() {
    let mut s = rgb_and_cmyk();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    s.set_active(1);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Cmyk), "the stand-in");
    s.set_active(0);
    assert!(is_pattern(&drawn(&mut s).0, "Polka Dots"), "back in the pattern's document");
    // Undo there gives the default of that document, and Redo the pattern, also after a visit to
    // the other document.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), shipped(ColorMode::Rgb));
    s.set_active(1);
    assert_eq!(s.paint.fill, shipped(ColorMode::Cmyk).0);
    s.set_active(0);
    assert_eq!(s.paint.fill, shipped(ColorMode::Rgb).0);
    run(&mut s, "edit.redo", json!({}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));

    // A paint chosen before the pattern stands in for it as it is.
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let red = s.paint.fill.clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Polka Dots"}));
    s.set_active(1);
    assert_eq!(s.paint.fill, red);
}

#[test]
fn undo_of_a_pattern_in_a_document_of_the_other_mode_gives_that_documents_default() {
    let mut s = rgb_and_cmyk();
    s.set_active(1);
    add_pattern(&mut s, "Polka Dots", None);
    s.set_active(0);
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    // New art keeps the pattern when it comes to a document that has it.
    s.set_active(1);
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.fill, shipped(ColorMode::Cmyk).0);
}

#[test]
fn undo_of_a_pattern_changes_only_the_paint_that_takes_its_place() {
    let mut s = session();
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk", "convert": false}));
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    assert_eq!(s.paint.stroke, shipped(ColorMode::Rgb).1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), (shipped(ColorMode::Cmyk).0, shipped(ColorMode::Rgb).1));
}

#[test]
fn a_converted_default_look_is_still_the_default_in_the_next_document() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), shipped(ColorMode::Rgb));
    run(&mut s, "edit.redo", json!({}));
    s.set_active(0);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Rgb));
    s.set_active(1);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Cmyk));
    // Without a switch, changing only the mode leaves the paints as they are, as it does the art.
    run(&mut s, "file.documentColorMode", json!({"mode": "rgb", "convert": false}));
    assert_eq!(drawn(&mut s), shipped(ColorMode::Cmyk));
}

#[test]
fn a_failed_batch_leaves_the_default_look_unchosen() {
    let mut s = rgb_and_cmyk();
    let white = json!({"command": "paint.setFill", "params": {"color": "#ffffff"}});
    let bad = json!({"command": "paint.setFill", "params": {"swatch": "No Such Swatch"}});
    assert!(s.execute("command.batch", &json!({"commands": [white, bad]})).is_err());
    s.set_active(1);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Cmyk));
    // The same choice in a batch that succeeds is one.
    s.set_active(0);
    run(&mut s, "command.batch", json!({"commands": [white]}));
    s.set_active(1);
    assert_eq!(s.paint.fill, shipped(ColorMode::Rgb).0);
}

#[test]
fn a_look_inherited_from_the_selection_keeps_its_colors_and_a_tools_own_fill_follows() {
    // With New Art Has Basic Appearance off, new art takes the look of the object, default or not.
    let mut s = rgb_and_cmyk();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    rect(&mut s, 20.0);
    run(&mut s, "select.none", json!({}));
    s.set_active(1);
    assert_eq!(drawn(&mut s), shipped(ColorMode::Rgb));

    // The fill the Shape Builder paints with is not taken from the object, so it is still the default.
    let mut s = rgb_and_cmyk();
    let id = painted(&mut s, 20.0, "#ff0000", "#0000ff", 2.0);
    run(&mut s, "select.none", json!({}));
    let blue = s.paint.stroke.clone();
    run(&mut s, "paint.default", json!({}));
    s.select_tool("shapeBuilder", ViewInfo::default()).unwrap();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), (shipped(ColorMode::Rgb).0, blue.clone()));
    s.set_active(1);
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), (shipped(ColorMode::Cmyk).0, blue));
}

#[test]
fn reverting_to_the_other_color_mode_gives_the_default_look_that_mode() {
    let mut s = session();
    let saved = (*s.doc().unwrap().doc).clone();
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    assert!(s.replace_document(0, saved));
    assert_eq!(drawn(&mut s), shipped(ColorMode::Rgb));
}

/// Document Color Mode converts the stand-in fill and rows without choosing another paint.
#[test]
fn converting_the_color_mode_of_a_document_without_the_pattern_keeps_it_for_its_own_document() {
    let mut s = session();
    // Both other documents are open before the pattern is picked, as a new one resets the look.
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    let look = s.new_art();
    s.paint.appearance = Some(look);
    s.set_active(1);
    let red = s.paint.fill.clone();
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    let converted = s.paint.fill.clone();
    assert_ne!(converted, red, "the stand-in is converted");
    s.set_active(2);
    assert_eq!(s.paint.fill, converted, "in a third document without the pattern");
    s.set_active(0);
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    assert!(is_pattern(&s.paint.appearance.as_ref().unwrap().fill_paint(), "Polka Dots"));

    // Undo of the conversion leaves the pattern for the return too.
    s.set_active(1);
    run(&mut s, "edit.undo", json!({}));
    s.set_active(0);
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
}

/// Conversion and its undo preserve the paint kept behind a live pattern.
#[test]
fn color_mode_conversion_and_undo_preserve_the_paint_kept_behind_the_pattern() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let red = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    run(&mut s, "file.documentColorMode", json!({"mode": "cmyk"}));
    s.set_active(1);
    assert_eq!(s.paint.fill, red);
    s.set_active(0);
    run(&mut s, "edit.undo", json!({}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    s.set_active(1);
    assert_eq!(s.paint.fill, red);
}

#[test]
fn switching_between_documents_that_lack_the_latest_pattern_chooses_the_stand_in_again() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(2);
    add_pattern(&mut s, "Polka Dots", None);
    s.set_active(0);
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    add_pattern(&mut s, "Fine Dots", Some("fill"));
    s.set_active(1);
    assert_eq!(s.paint.fill, white);
    s.set_active(2);
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    s.set_active(0);
    assert!(is_pattern(&s.paint.fill, "Fine Dots"));
    run(&mut s, "edit.undo", json!({}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
}

#[test]
fn choosing_an_earlier_pattern_keeps_the_later_pattern_as_a_stand_in() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(1);
    add_pattern(&mut s, "Fine Dots", None);
    s.set_active(0);
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    add_pattern(&mut s, "Fine Dots", Some("fill"));
    run(&mut s, "paint.setFill", json!({"swatch": "Polka Dots"}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    s.set_active(1);
    assert!(is_pattern(&s.paint.fill, "Fine Dots"));
}

#[test]
fn switching_back_restores_a_pattern_after_undo_of_its_stand_in_in_another_document() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(1);
    add_pattern(&mut s, "Polka Dots", None);
    s.set_active(0);
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    add_pattern(&mut s, "Fine Dots", Some("fill"));
    s.set_active(1);
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.fill, white);
    s.set_active(0);
    assert!(is_pattern(&s.paint.fill, "Fine Dots"));
}

#[test]
fn a_batch_step_after_undo_draws_without_the_undone_pattern() {
    let mut s = session();
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    let r = run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "edit.undo"},
            {"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 10, "height": 10}},
        ]}),
    );
    let id = NodeId(r["results"][1]["id"].as_u64().unwrap_or_else(|| panic!("{r}")));
    assert_eq!(node(&s, id).appearance.fill_paint(), white);
}

#[test]
fn a_canceled_undo_group_takes_its_pattern_from_new_art() {
    let mut s = session();
    let white = s.paint.fill.clone();
    s.begin_undo_group();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
    s.end_undo_group(true);
    assert_eq!(drawn(&mut s).0, white);
}

#[test]
fn a_picked_styles_rows_take_no_pattern_the_document_lost() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let red = s.paint.fill.clone();
    s.edit("Style", |d, _| {
        let dots = vectorcraft_doc::pattern::pattern_paint("Dots");
        d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Dots", vec![]));
        let rows = [dots.clone(), Paint::solid(vectorcraft_color::Color::BLACK), dots];
        let items = rows.into_iter().map(|p| vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(p))).collect();
        d.graphic_styles.push(vectorcraft_doc::GraphicStyle::new("Dotted", Appearance { items, ..Default::default() }));
        Ok(())
    })
    .unwrap();
    run(&mut s, "graphicStyle.apply", json!({"name": "Dotted"}));
    let picked = s.paint.clone();
    run(&mut s, "edit.undo", json!({}));
    assert_ne!(s.paint, picked);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.paint, picked, "Redo puts every row back");
    run(&mut s, "edit.undo", json!({}));
    let want = vec![Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), red];
    let paints = |n: &Node| n.appearance.items.iter().filter(|i| i.is_fill()).map(|i| i.paint().clone()).collect::<Vec<_>>();
    let id = rect(&mut s, 20.0);
    assert_eq!(paints(&node(&s, id)), want, "the top fill is the one before the style");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.none", json!({}));
    assert_eq!(paints(&new_type(&mut s, json!({"x": 20, "y": 20, "text": "k"}))), want, "new type");
}

#[test]
fn redo_restores_patterned_rows_and_keeps_the_edited_stroke_cap() {
    for patterned_stroke in [true, false] {
        let mut s = session();
        s.edit("Style", |d, _| {
            let dots = vectorcraft_doc::pattern::pattern_paint("Dots");
            d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Dots", vec![]));
            let mut items = vec![
                vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(dots.clone())),
                vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(dots.clone())),
            ];
            if patterned_stroke {
                items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(dots, 1.0)));
            }
            d.graphic_styles.push(vectorcraft_doc::GraphicStyle::new("Dotted", Appearance { items, ..Default::default() }));
            Ok(())
        })
        .unwrap();
        run(&mut s, "graphicStyle.apply", json!({"name": "Dotted"}));
        run(&mut s, "edit.undo", json!({}));
        assert!(s.new_art().items.iter().all(|i| !is_pattern(i.paint(), "Dots")));
        run(&mut s, "stroke.set", json!({"cap": "round"}));
        run(&mut s, "edit.redo", json!({}));
        let id = rect(&mut s, 20.0);
        let ap = node(&s, id).appearance;
        assert_eq!(ap.items.len(), 3);
        assert!(ap.items.iter().filter(|i| i.is_fill()).all(|i| is_pattern(i.paint(), "Dots")));
        assert_eq!(is_pattern(&ap.stroke_paint(), "Dots"), patterned_stroke);
        if !patterned_stroke {
            assert!(ap.stroke_paint().is_none());
        }
        assert_eq!(ap.stroke().unwrap().cap, LineCap::Round);
    }
}

#[test]
fn redo_keeps_the_style_picked_after_undo_of_a_pattern() {
    let mut s = session();
    let white = s.paint.fill.clone();
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    run(&mut s, "edit.undo", json!({}));
    // Its fill is the one that already stood in for the pattern.
    run(&mut s, "graphicStyle.apply", json!({"name": vectorcraft_doc::DEFAULT_GRAPHIC_STYLE}));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(drawn(&mut s).0, white);
}

#[test]
fn a_failed_batch_or_a_canceled_preview_keeps_the_pattern_for_redo() {
    let mut s = session();
    let white = s.paint.fill.clone();
    let blue = json!({"command": "paint.setFill", "params": {"color": "#0000ff"}});
    let fails = json!({"commands": [blue, {"command": "pattern.delete", "params": {"name": "Missing"}}]});
    add_pattern(&mut s, "Polka Dots", Some("fill"));
    // New art still has the paint from before the pattern to go back to.
    assert!(s.execute("command.batch", &fails).is_err());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.fill, white);
    assert!(s.execute("command.batch", &fails).is_err());
    s.begin_interaction("Fill").unwrap();
    s.preview("paint.setFill", &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.fill, white);
    run(&mut s, "edit.redo", json!({}));
    assert!(is_pattern(&s.paint.fill, "Polka Dots"));
}

#[test]
fn a_look_inherited_from_the_selection_leaves_its_pattern_in_its_document() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s.set_active(0);
    let white = s.paint.fill.clone();
    let id = rect(&mut s, 20.0);
    run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "names": ["Polka Dots"]}));
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "swatch": "Polka Dots", "defaultsOnly": false}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert!(is_pattern(&s.new_art().fill_paint(), "Polka Dots"));
    s.set_active(1);
    assert_eq!(drawn(&mut s).0, white);
}

#[test]
fn new_type_takes_a_selected_look_that_matches_the_redefined_default_style() {
    let mut s = session();
    let src = fancy(&mut s);
    run(&mut s, "graphicStyle.redefine", json!({"name": "Default Graphic Style", "id": src.0}));
    run(&mut s, "graphicStyle.breakLink", json!({"ids": [src.0]}));
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [src.0]}));
    run(&mut s, "select.none", json!({}));
    let n = new_type(&mut s, json!({"x": 200, "y": 200, "text": "in"}));
    assert_eq!(n.appearance.items.iter().filter(|i| i.is_fill()).count(), 2, "both fills from the selection");
    assert_eq!(n.appearance.effects.len(), 1, "the drop shadow from the selection");
    // The same look from paint.default is the document's default, so new type stays plain.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.default", json!({}));
    let d = new_type(&mut s, json!({"x": 200, "y": 260, "text": "df"}));
    assert!(d.appearance.items.is_empty() && d.appearance.effects.is_empty(), "plain type");
    assert_ne!(char_fill(&d), Paint::None);
}
