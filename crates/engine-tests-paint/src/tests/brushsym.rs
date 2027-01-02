//! Brushes and symbols: commands, tools, rendering and persistence.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{AngleProfile, Document, Node, NodeKind, PressureProfile};
use vectorcraft_tools::{Mods, PenPose, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/brushsym.rs");

fn line(s: &mut Session) -> NodeId {
    let r = s.execute("shape.line", &json!({"x1": 50, "y1": 100, "x2": 250, "y2": 100}));
    match r {
        Ok(v) if v["id"].is_u64() => NodeId(v["id"].as_u64().unwrap()),
        _ => {
            let r = s.execute("path.freehand", &json!({"points": [[50, 100], [150, 100], [250, 100]]})).unwrap();
            NodeId(r["id"].as_u64().unwrap())
        }
    }
}

fn close(a: Rect, b: Rect, tol: f64) -> bool {
    (a.x0 - b.x0).abs() < tol && (a.y0 - b.y0).abs() < tol && (a.x1 - b.x1).abs() < tol && (a.y1 - b.y1).abs() < tol
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    node(s, id).geometric_bounds().unwrap()
}

// ---------- brushes ----------

#[test]
fn brush_list_has_the_default_library() {
    let mut s = session();
    let l = s.execute("brush.list", &json!({})).unwrap();
    let names: Vec<&str> = l["brushes"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect();
    for n in ["3 pt. Round", "6 pt. Flat", "Charcoal", "Arrow", "Dots", "Chain", "Bristle Round"] {
        assert!(names.contains(&n), "{n} in {names:?}");
    }
    let def = s.execute("brush.get", &json!({"name": "6 pt. Flat"})).unwrap();
    assert_eq!(def["type"], "calligraphic");
    assert_eq!(def["angle"], json!(45.0));
}

/// A current brush name that is not a string is refused and keeps the current brush; null clears it.
#[test]
fn set_current_brush_refuses_a_name_that_is_not_a_string() {
    let mut s = session();
    let current = |s: &mut Session| s.execute("brush.list", &json!({})).unwrap()["current"].clone();
    s.execute("brush.setCurrent", &json!({"name": "Charcoal"})).unwrap();
    let e = s.execute("brush.setCurrent", &json!({"name": 5})).unwrap_err().to_string();
    assert!(e.contains("`name` must be a string"), "{e}");
    assert_eq!(current(&mut s), "Charcoal");
    s.execute("brush.setCurrent", &json!({"name": null})).unwrap();
    assert!(current(&mut s).is_null());
}

#[test]
fn apply_and_remove_brush_with_undo() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "Charcoal"})).unwrap();
    assert_eq!(brush_of(&s, a).as_deref(), Some("Charcoal"));
    assert_eq!(s.execute("brush.list", &json!({})).unwrap()["current"], "Charcoal");
    s.execute("brush.remove", &json!({})).unwrap();
    assert_eq!(brush_of(&s, a), None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(brush_of(&s, a).as_deref(), Some("Charcoal"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(brush_of(&s, a), None);
    assert!(s.execute("brush.apply", &json!({"name": "Nope"})).is_err());
}

/// #8552: removing the current brush from a stroke stops it being current, so the Paintbrush draws
/// plain strokes again; removing another brush leaves the current one, and Undo restores it.
#[test]
fn removing_the_current_brush_stops_it_being_current() {
    let mut s = session();
    let current = |s: &mut Session| s.execute("brush.list", &json!({})).unwrap()["current"].clone();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let b = rect(&mut s, 100.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "6 pt. Flat", "ids": [b.0]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0]})).unwrap();
    s.execute("brush.remove", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(current(&mut s), "Charcoal", "removing another brush keeps the current one");
    s.execute("brush.remove", &json!({"ids": [a.0]})).unwrap();
    assert!(current(&mut s).is_null());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(current(&mut s), "Charcoal");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(current(&mut s).is_null(), "Redo clears it again");
}

/// The Paintbrush draws with the brush applied last until Remove Brush Stroke takes that brush off,
/// and then draws plain strokes.
#[test]
fn paintbrush_draws_plain_strokes_after_its_brush_is_removed() {
    let mut s = session();
    let v = ViewInfo::default();
    let paint = |s: &mut Session, y: f64| {
        s.select_tool("paintbrush", v).unwrap();
        for (k, x) in [(PointerKind::Down, 10.0), (PointerKind::Drag, 50.0), (PointerKind::Drag, 90.0), (PointerKind::Up, 130.0)] {
            s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
        }
        s.doc().unwrap().selection.objects[0]
    };
    let a = paint(&mut s, 10.0);
    select(&mut s, &[a]);
    s.execute("brush.apply", &json!({"name": "Charcoal"})).unwrap();
    let b = paint(&mut s, 110.0);
    assert_eq!(brush_of(&s, b).as_deref(), Some("Charcoal"));
    select(&mut s, &[a, b]);
    s.execute("brush.remove", &json!({})).unwrap();
    let c = paint(&mut s, 210.0);
    assert!(c != a && c != b, "a new path is drawn");
    assert_eq!(brush_of(&s, c), None);
}

/// The current brush also stops being current when only a lower stroke row of the object had it.
#[test]
fn removing_the_current_brush_from_a_lower_stroke_stops_it_being_current() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    select(&mut s, &[a]);
    s.execute("brush.apply", &json!({"name": "Charcoal"})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "Charcoal"})).unwrap();
    assert_eq!(brush_of(&s, a).as_deref(), Some("Arrow"), "the top stroke has another brush");
    s.execute("brush.remove", &json!({})).unwrap();
    assert!(s.execute("brush.list", &json!({})).unwrap()["current"].is_null());
}

/// `brush.remove` on strokes without a brush changes neither the document, its revision nor its
/// current brush, and records no undo step.
#[test]
fn brush_remove_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let b = rect(&mut s, 80.0, 10.0, 50.0, 50.0);
    s.execute("stroke.set", &json!({"ids": [b.0], "profile": "lens"})).unwrap();
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0]})).unwrap();
    assert!(node(&s, b).appearance.stroke().unwrap().brush_uses_width_profile, "a plain stroke with a width profile");
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    let before = state(&s);
    let r = s.execute("brush.remove", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(r["ids"], json!([b.0]));
    assert_eq!(state(&s), before, "the stroke has no brush to remove");
    s.execute("brush.remove", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(brush_of(&s, a), None);
    assert_eq!(undo_steps(&s), before.2 + 1, "one stroke with a brush is one undo step");
}

/// The own brush settings of the first stroke of `id`.
fn own_options(s: &Session, id: NodeId) -> Value {
    Value::Object(node(s, id).appearance.stroke().map(|st| st.brush_options.clone()).unwrap_or_default())
}

/// The height of the brush art of `id`, drawn along a level line.
fn art_height(s: &Session, id: NodeId) -> f64 {
    let d = &s.doc().unwrap().doc;
    vectorcraft_brush::pieces_bounds(&vectorcraft_brush::node_pieces(d, &node(s, id)).unwrap()).unwrap().height()
}

#[test]
fn options_of_selected_object_change_one_path_and_leave_the_brush() {
    let mut s = session();
    let a = line(&mut s);
    let b = line(&mut s);
    select(&mut s, &[a, b]);
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    let width = s.execute("brush.get", &json!({"name": "Arrow"})).unwrap()["width"].clone();
    select(&mut s, &[a]);
    let steps = undo_steps(&s);
    let r = s.execute("brush.objectOptions", &json!({"params": {"width": 50, "flip_along": false}})).unwrap();
    assert_eq!(r["changed"], json!([a.0]));
    assert_eq!(own_options(&s, a), json!({"width": 50.0}), "flip_along equals the brush's own value and is dropped");
    assert_eq!(own_options(&s, b), json!({}));
    assert_eq!(s.execute("brush.get", &json!({"name": "Arrow"})).unwrap()["width"], width, "the brush keeps its width");
    assert_eq!(undo_steps(&s), steps + 1);
    assert!((art_height(&s, a) * 2.0 - art_height(&s, b)).abs() < 1e-6, "{} vs {}", art_height(&s, a), art_height(&s, b));
    // The same settings again, and a call without params, change nothing and add no undo step.
    assert_eq!(s.execute("brush.objectOptions", &json!({"params": {"width": 50}})).unwrap()["changed"], json!([]));
    assert_eq!(s.execute("brush.objectOptions", &json!({})).unwrap()["options"], json!({"width": 50.0}));
    assert_eq!(undo_steps(&s), steps + 1);
    // An edit of the brush reaches the settings the path does not set.
    s.execute("brush.options", &json!({"name": "Arrow", "params": {"width": 200, "flip_across": true}})).unwrap();
    assert_eq!(own_options(&s, a), json!({"width": 50.0}));
    // The settings are saved in the native file.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let st = back.node(a).and_then(|n| n.appearance.stroke().cloned()).unwrap();
    assert_eq!(Value::Object(st.brush_options), json!({"width": 50.0}));
    // Undo puts the path back on the brush's settings.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(own_options(&s, a), json!({"width": 50.0}));
    // Reset clears them, and so do applying a brush and removing it.
    s.execute("brush.objectOptions", &json!({"reset": true})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
    s.execute("brush.objectOptions", &json!({"params": {"overlap": true}})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
    s.execute("brush.objectOptions", &json!({"params": {"overlap": true}})).unwrap();
    s.execute("brush.remove", &json!({})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
    // Stroke Options' brush change clears them as well, and keeping the same brush keeps them.
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    s.execute("brush.objectOptions", &json!({"params": {"overlap": true}})).unwrap();
    s.execute("stroke.setAdvanced", &json!({"brush": "Arrow"})).unwrap();
    assert_eq!(own_options(&s, a), json!({"overlap": true}));
    s.execute("stroke.setAdvanced", &json!({"brush": null})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
    // Asking for the settings changes nothing, even when the brush has come to equal them.
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    s.execute("brush.objectOptions", &json!({"params": {"overlap": true}})).unwrap();
    s.execute("brush.options", &json!({"name": "Arrow", "params": {"overlap": true}})).unwrap();
    let steps = undo_steps(&s);
    assert_eq!(s.execute("brush.objectOptions", &json!({})).unwrap()["options"], json!({"overlap": true}));
    assert_eq!(own_options(&s, a), json!({"overlap": true}));
    assert_eq!(undo_steps(&s), steps);
}

/// Options of Selected Object keeps the scale a path has of its own for its Art brush, as the native
/// file does, and doesn't set it. Reset clears it.
#[test]
fn options_of_selected_object_keep_a_paths_own_art_scale() {
    let mut s = session();
    let a = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [a.0]})).unwrap();
    let scale = json!({"mode": "betweenGuides", "start": 0.25, "end": 0.5});
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(a).unwrap().appearance.stroke_mut().unwrap().brush_options.insert("art_scale".into(), scale.clone());
    let own = json!({"art_scale": scale});
    assert_eq!(s.execute("brush.objectOptions", &json!({"ids": [a.0]})).unwrap()["options"], own);
    // It isn't one of the fields the command sets, and a refusal changes nothing.
    let steps = undo_steps(&s);
    for params in [json!({"art_scale": {"mode": "stretch"}}), json!({"scale": {"mode": "stretch"}}), json!({"width": "wide"})] {
        assert!(s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": params})).is_err(), "{params}");
        assert_eq!((own_options(&s, a), undo_steps(&s)), (own.clone(), steps), "{params}");
    }
    let r = s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 50}})).unwrap();
    let both = json!({"art_scale": scale, "width": 50.0});
    assert_eq!((&r["changed"], &r["options"]), (&json!([a.0]), &both));
    assert_eq!((own_options(&s, a), undo_steps(&s)), (both.clone(), steps + 1));
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let st = back.node(a).and_then(|n| n.appearance.stroke().cloned()).unwrap();
    assert_eq!(Value::Object(st.brush_options), both);
    // It stays when the brush comes to have the same scale, for when the brush changes again.
    s.execute("brush.options", &json!({"name": "Arrow", "params": {"scale": scale}})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 60}})).unwrap();
    assert_eq!(own_options(&s, a), json!({"art_scale": scale, "width": 60.0}));
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "reset": true})).unwrap();
    assert_eq!(own_options(&s, a), json!({}));
}

#[test]
fn options_of_selected_object_null_items_keep_each_paths_own() {
    let mut s = session();
    let a = line(&mut s);
    let b = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Confetti", "ids": [a.0, b.0]})).unwrap();
    let brush_size = s.execute("brush.get", &json!({"name": "Confetti"})).unwrap()["size"].clone();
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"size": [50, 80]}})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [b.0], "params": {"size": [60, 120]}})).unwrap();
    let steps = undo_steps(&s);
    // Only the smallest size changes: each path keeps its own largest size.
    let r = s.execute("brush.objectOptions", &json!({"ids": [a.0, b.0], "params": {"size": [40, null]}})).unwrap();
    assert_eq!(r["changed"], json!([a.0, b.0]));
    assert_eq!(own_options(&s, a)["size"], json!([40.0, 80.0]));
    assert_eq!(own_options(&s, b)["size"], json!([40.0, 120.0]));
    assert_eq!(undo_steps(&s), steps + 1, "one undo step for both paths");
    // A path without its own value keeps the brush's item.
    let c = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Confetti", "ids": [c.0]})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [c.0], "params": {"size": [null, 150]}})).unwrap();
    assert_eq!(own_options(&s, c)["size"], json!([brush_size[0], 150.0]), "brush size {brush_size}");
}

/// The size mode the first stroke of `id`, painted with Confetti, draws with.
fn confetti_size_mode(s: &Session, id: NodeId) -> vectorcraft_brush::Variation {
    let lib = vectorcraft_brush::library(&s.doc().unwrap().doc);
    let b = lib.iter().find(|b| b.name == "Confetti").unwrap();
    match b.with_stroke_options(own_options(s, id).as_object().unwrap()).unwrap().kind {
        vectorcraft_brush::BrushKind::Scatter(sc) => sc.modes()[0],
        k => panic!("not a scatter brush: {k:?}"),
    }
}

#[test]
fn options_of_selected_object_keep_the_modes_each_path_draws_with() {
    use vectorcraft_brush::Variation;
    let mut s = session();
    let a = line(&mut s);
    let b = line(&mut s);
    select(&mut s, &[a, b]);
    s.execute("brush.apply", &json!({"name": "Confetti"})).unwrap();
    // Confetti's sizes vary at random from 60% to 140%; the second path's follow the pressure.
    select(&mut s, &[b]);
    s.execute("brush.objectOptions", &json!({"params": {"modes": ["pressure", null, null, null]}})).unwrap();
    assert_eq!((confetti_size_mode(&s, a), confetti_size_mode(&s, b)), (Variation::Random, Variation::Pressure));
    // One size with no mode keeps each path's mode.
    select(&mut s, &[a, b]);
    s.execute("brush.objectOptions", &json!({"params": {"size": [80, 80]}})).unwrap();
    assert_eq!((confetti_size_mode(&s, a), confetti_size_mode(&s, b)), (Variation::Random, Variation::Pressure));
    assert_eq!(own_options(&s, a)["size"], json!([80.0, 80.0]));
    // A mode the params give is set on each path.
    s.execute("brush.objectOptions", &json!({"params": {"size": [70, 90], "modes": ["fixed", null, null, null]}})).unwrap();
    assert_eq!((confetti_size_mode(&s, a), confetti_size_mode(&s, b)), (Variation::Fixed, Variation::Fixed));
}

/// The widths (%) the first stroke of `id`, painted with Arrow, draws with at the lightest and the
/// heaviest pressure.
fn arrow_width_range(s: &Session, id: NodeId) -> (f64, f64) {
    let lib = vectorcraft_brush::library(&s.doc().unwrap().doc);
    let b = lib.iter().find(|b| b.name == "Arrow").unwrap();
    match b.with_stroke_options(own_options(s, id).as_object().unwrap()).unwrap().kind {
        vectorcraft_brush::BrushKind::Art(a) => a.width_range(),
        k => panic!("not an art brush: {k:?}"),
    }
}

#[test]
fn options_of_selected_object_keep_each_paths_largest_width_when_the_width_changes() {
    let mut s = session();
    let a = line(&mut s);
    let b = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [a.0, b.0]})).unwrap();
    // Both widths follow the pressure; the first path's largest width is its width, the second
    // path's is its own.
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 100, "width_mode": "pressure"}})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [b.0], "params": {"width": 100, "width_mode": "pressure", "width_max": 150}})).unwrap();
    assert_eq!((arrow_width_range(&s, a), arrow_width_range(&s, b)), ((100.0, 100.0), (100.0, 150.0)));
    // The width the path has already changes nothing.
    let steps = undo_steps(&s);
    assert_eq!(s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 100}})).unwrap()["changed"], json!([]));
    assert_eq!(own_options(&s, a), json!({"width_mode": "pressure"}));
    assert_eq!(undo_steps(&s), steps);
    // A new smallest width leaves each path's largest width as it was.
    s.execute("brush.objectOptions", &json!({"ids": [a.0, b.0], "params": {"width": 50}})).unwrap();
    assert_eq!((arrow_width_range(&s, a), arrow_width_range(&s, b)), ((50.0, 100.0), (50.0, 150.0)));
    // A largest width the params give is set on each path.
    s.execute("brush.objectOptions", &json!({"ids": [a.0, b.0], "params": {"width": 40, "width_max": 120}})).unwrap();
    assert_eq!((arrow_width_range(&s, a), arrow_width_range(&s, b)), ((40.0, 120.0), (40.0, 120.0)));
}

/// The scales (%) the first stroke of `id`, painted with Stitches, draws with where the pen reads 0
/// and 1.
fn stitches_scale_range(s: &Session, id: NodeId) -> (f64, f64) {
    let lib = vectorcraft_brush::library(&s.doc().unwrap().doc);
    let b = lib.iter().find(|b| b.name == "Stitches").unwrap();
    match b.with_stroke_options(own_options(s, id).as_object().unwrap()).unwrap().kind {
        vectorcraft_brush::BrushKind::Pattern(p) => p.scale_range(),
        k => panic!("not a pattern brush: {k:?}"),
    }
}

#[test]
fn options_of_selected_object_keep_each_paths_second_scale_when_the_scale_changes() {
    let mut s = session();
    let a = line(&mut s);
    let b = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Stitches", "ids": [a.0, b.0]})).unwrap();
    // Both scales follow the pressure; the first path's second scale is its scale, the second
    // path's is its own.
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"scale": 100, "scale_mode": "pressure"}})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [b.0], "params": {"scale": 100, "scale_mode": "pressure", "scale_max": 150}})).unwrap();
    assert_eq!((stitches_scale_range(&s, a), stitches_scale_range(&s, b)), ((100.0, 100.0), (100.0, 150.0)));
    // The scale the path has already changes nothing.
    let steps = undo_steps(&s);
    assert_eq!(s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"scale": 100}})).unwrap()["changed"], json!([]));
    assert_eq!(own_options(&s, a), json!({"scale_mode": "pressure"}));
    assert_eq!(undo_steps(&s), steps);
    // A new first scale leaves each path's second scale as it was.
    s.execute("brush.objectOptions", &json!({"ids": [a.0, b.0], "params": {"scale": 50}})).unwrap();
    assert_eq!((stitches_scale_range(&s, a), stitches_scale_range(&s, b)), ((50.0, 100.0), (50.0, 150.0)));
    // A second scale the params give is set on each path, and the brush keeps its own.
    s.execute("brush.objectOptions", &json!({"ids": [a.0, b.0], "params": {"scale": 40, "scale_max": 120}})).unwrap();
    assert_eq!((stitches_scale_range(&s, a), stitches_scale_range(&s, b)), ((40.0, 120.0), (40.0, 120.0)));
    let def = s.execute("brush.get", &json!({"name": "Stitches"})).unwrap();
    assert!(def.get("scale_mode").is_none() && def.get("scale_max").is_none(), "{def}");
    // A mode that is not one is refused, and nothing changes.
    let steps = undo_steps(&s);
    assert!(s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"scale_mode": "sideways"}})).is_err());
    assert_eq!(undo_steps(&s), steps);
}

/// Pattern Brush Options' Scale mode and second scale go through `brush.new`, `brush.options`
/// and `brush.get`; a partial edit keeps the other fields, and Fixed leaves both out.
#[test]
fn pattern_brush_scale_mode_goes_through_the_brush_commands() {
    let mut s = session();
    let side = rect(&mut s, 0.0, 0.0, 40.0, 8.0);
    let params = json!({"scale": 50, "scale_mode": "tilt", "scale_max": 300});
    s.execute("brush.new", &json!({"type": "pattern", "name": "Rail", "params": params, "ids": [side.0]})).unwrap();
    let get = |s: &mut Session| s.execute("brush.get", &json!({"name": "Rail"})).unwrap();
    let def = get(&mut s);
    assert_eq!((&def["scale"], &def["scale_mode"], &def["scale_max"]), (&json!(50.0), &json!("tilt"), &json!(300.0)));
    s.execute("brush.options", &json!({"name": "Rail", "params": {"scale_max": 200, "spacing": 10}})).unwrap();
    let def = get(&mut s);
    assert_eq!((&def["scale"], &def["scale_mode"], &def["scale_max"]), (&json!(50.0), &json!("tilt"), &json!(200.0)));
    s.execute("brush.options", &json!({"name": "Rail", "params": {"scale_mode": "stylusWheel", "scale_max": 1e9}})).unwrap();
    let def = get(&mut s);
    assert_eq!((&def["scale_mode"], &def["scale_max"]), (&json!("stylusWheel"), &json!(10000.0)));
    s.execute("brush.options", &json!({"name": "Rail", "params": {"scale_mode": null, "scale_max": null}})).unwrap();
    let def = get(&mut s);
    assert!(def.get("scale_mode").is_none() && def.get("scale_max").is_none(), "{def}");
    assert!(s.execute("brush.options", &json!({"name": "Rail", "params": {"scale_mode": "sideways"}})).is_err());
}

#[test]
fn options_of_selected_object_go_when_a_freehand_stroke_changes_the_brush() {
    let mut s = session();
    let a = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [a.0]})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 50}})).unwrap();
    let extend = |s: &mut Session, brush: &str, points: Value| {
        s.execute("brush.freehand", &json!({"points": points, "style": "brush", "brush": brush, "extend": {"id": a.0}})).unwrap();
    };
    // Continuing the path with its own brush keeps the settings.
    extend(&mut s, "Arrow", json!([[0, 0], [40, 30], [80, 10]]));
    assert_eq!(own_options(&s, a), json!({"width": 50.0}));
    // Another brush, with a stroke or with only the brush changing, clears them.
    extend(&mut s, "Diamonds", json!([[0, 0]]));
    assert_eq!(brush_of(&s, a).as_deref(), Some("Diamonds"));
    assert_eq!(own_options(&s, a), json!({}));
}

#[test]
fn options_of_selected_object_keys_convert_with_the_document() {
    let mut s = session();
    let a = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [a.0]})).unwrap();
    let key = json!({"model": "rgb", "r": 0.2, "g": 0.6, "b": 0.3});
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"colorization": {"method": "hueShift", "key": key}}})).unwrap();
    assert_eq!(own_options(&s, a)["colorization"]["key"]["model"], json!("rgb"));
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_eq!(own_options(&s, a)["colorization"]["key"]["model"], json!("cmyk"), "{}", own_options(&s, a));
}

#[test]
fn options_of_selected_object_refuse_what_they_cannot_set() {
    let mut s = session();
    let a = line(&mut s);
    let c = line(&mut s);
    let plain = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [a.0]})).unwrap();
    s.execute("brush.apply", &json!({"name": "3 pt. Round", "ids": [c.0]})).unwrap();
    let steps = undo_steps(&s);
    let err = |s: &mut Session, p: Value| s.execute("brush.objectOptions", &p).unwrap_err().to_string();
    assert!(err(&mut s, json!({"ids": [plain.0], "params": {"width": 50}})).contains("brush"));
    assert!(err(&mut s, json!({"ids": [a.0, c.0], "params": {"width": 50}})).contains("different types"));
    assert!(err(&mut s, json!({"ids": [a.0], "params": {"angle": 10}})).contains("angle"));
    assert!(!err(&mut s, json!({"ids": [a.0], "params": {"width": "wide"}})).is_empty());
    assert!(!err(&mut s, json!({"ids": [a.0], "params": [1]})).is_empty());
    assert!(err(&mut s, json!({"ids": [a.0], "params": {"width": 50}, "reset": true})).contains("reset"));
    assert!(err(&mut s, json!({"ids": [a.0], "reset": "yes"})).contains("reset"));
    s.execute("brush.apply", &json!({"name": "Bristle Round", "ids": [c.0]})).unwrap();
    let steps_bristle = undo_steps(&s);
    assert!(err(&mut s, json!({"ids": [c.0], "params": {"size": 2}})).contains("bristle"));
    assert_eq!(undo_steps(&s), steps_bristle);
    assert_eq!(steps + 1, steps_bristle, "only the bristle brush's apply added a step");
    // Values outside their ranges are clamped, as brush.options clamps them.
    s.execute("brush.objectOptions", &json!({"ids": [a.0], "params": {"width": 1e308}})).unwrap();
    assert_eq!(own_options(&s, a), json!({"width": 1000.0}));
}

#[test]
fn apply_adds_a_stroke_when_missing_and_reaches_into_groups() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let b = rect(&mut s, 80.0, 10.0, 50.0, 50.0);
    s.execute("paint.setStroke", &json!({"color": null, "ids": [a.0]})).ok();
    select(&mut s, &[a, b]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("brush.apply", &json!({"name": "Dots"})).unwrap();
    assert_eq!(brush_of(&s, a).as_deref(), Some("Dots"));
    assert_eq!(brush_of(&s, b).as_deref(), Some("Dots"));
    assert!(!node(&s, a).appearance.stroke_paint().is_none());
}

#[test]
fn new_brushes_from_params_and_selection() {
    let mut s = session();
    let r = s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 30, "size": 8}})).unwrap();
    assert_eq!(r["name"], "Nib");
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(8.0));
    // Art brushes need art.
    s.select(|_, sel| sel.clear()).unwrap();
    assert!(s.execute("brush.new", &json!({"type": "art"})).is_err());
    let a = rect(&mut s, 0.0, 0.0, 40.0, 8.0);
    let r = s.execute("brush.new", &json!({"type": "art", "name": "Bar"})).unwrap();
    assert_eq!(r["name"], "Bar");
    let r = s.execute("brush.new", &json!({"type": "pattern"})).unwrap();
    assert_eq!(r["name"], "New Pattern Brush");
    let def = s.execute("brush.get", &json!({"name": "New Pattern Brush"})).unwrap();
    assert!(def["side"].is_object());
    // The new art brush draws the rectangle along another path.
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Bar", "ids": [l.0]})).unwrap();
    let g = s.execute("object.expandBrush", &json!({"ids": [l.0]})).unwrap();
    let gid = NodeId(g["ids"][0].as_u64().unwrap());
    let b = bounds(&s, gid);
    // The rectangle's stroke is 1 pt wide and is drawn as its outline, half of it outside the rectangle.
    assert!((b.width() - 201.0).abs() < 0.1 && (b.height() - 9.0).abs() < 0.1, "{b:?}");
    let _ = a;
    // Undo removes the brush again; the library was not there before.
    assert!(s.execute("brush.new", &json!({"type": "nope"})).is_err());
}

/// The `params` of a brush take the fields of its type, in `colorization` and an Art brush's `scale` too, and an
/// unknown one changes nothing. What `brush.get` gives can be given back. A saved step with an unknown field plays.
#[test]
fn an_unknown_field_of_a_brush_is_refused() {
    let mut s = session();
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Arrow", "ids": [l.0]})).unwrap();
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), undo_steps(s));
    let before = state(&s);
    let calligraphic = json!({"type": "calligraphic", "name": "Nib", "params": {"size": 8, "sizee": 9}});
    for (command, call, why) in [
        ("brush.new", calligraphic.clone(), "unknown parameter `params.sizee`; did you mean `params.size`?"),
        ("brush.new", json!({"type": "calligraphic", "params": {"spacing": 9}}), "the params of a calligraphic brush are: angle, roundness, size"),
        ("brush.new", json!({"type": "pattern", "params": {"side_tile": "none"}}), "`params.side_tile`"),
        ("brush.options", json!({"name": "Arrow", "params": {"widht": 50}}), "unknown parameter `params.widht`; did you mean `params.width`?"),
        (
            "brush.options",
            json!({"name": "Arrow", "params": {"colorization": {"method": "tints", "kye": "#ff0000"}}}),
            "unknown parameter `params.colorization.kye`; did you mean `params.colorization.key`?",
        ),
        (
            "brush.options",
            json!({"name": "Arrow", "params": {"scale": {"mode": "betweenGuides", "start": 0.1, "ende": 0.9}}}),
            "unknown parameter `params.scale.ende`; did you mean `params.scale.end`?",
        ),
        ("brush.options", json!({"name": "Arrow", "params": {"side_tile": "original"}}), "`params.side_tile`"),
        (
            "brush.objectOptions",
            json!({"ids": [l.0], "params": {"colorization": {"method": "tints", "kye": "#ff0000"}}}),
            "unknown parameter `params.colorization.kye`; did you mean `params.colorization.key`?",
        ),
    ] {
        let e = s.execute(command, &call).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{command} {call}: {e}");
        assert!(e.to_string().contains(why), "{command} {call}: {e}");
        assert_eq!(state(&s), before, "{command} {call}");
    }
    for name in ["3 pt. Round", "Arrow", "Dots", "Chain", "Bristle Round"] {
        let def = s.execute("brush.get", &json!({ "name": name })).unwrap();
        s.execute("brush.options", &json!({"name": name, "params": def})).unwrap_or_else(|e| panic!("{name}: {e}"));
        s.execute("brush.new", &json!({"type": def["type"], "name": format!("{name} copy"), "params": def}))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    s.execute("brush.options", &json!({"name": "Chain", "params": {"side_tile": "original"}})).unwrap();

    s.replay("brush.new", &calligraphic).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(8.0));
    s.replay("brush.options", &json!({"name": "Nib", "params": {"size": 7, "sizee": 9}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(7.0));
}

/// Params of a brush that the command cannot apply are refused, and the error names the parameter to use: a name that is
/// not the brush's, another type and a value that is not an object. Nothing changes. A saved step with one of them plays
/// without it.
#[test]
fn params_of_a_brush_that_have_no_effect_are_refused() {
    let mut s = session();
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), undo_steps(s));
    let before = state(&s);
    for (command, call, why) in [
        ("brush.options", json!({"name": "Arrow", "params": {"name": "Dart"}}), "`params.name` does not set the name of a brush; use `newName`"),
        (
            "brush.options",
            json!({"name": "Arrow", "newName": "Dart", "params": {"name": "Spear"}}),
            "`params.name` does not set the name of a brush; use `newName`",
        ),
        (
            "brush.options",
            json!({"name": "Arrow", "newName": " ", "params": {"name": "", "width": 70}}),
            "`params.name` does not set the name of a brush; use `newName`",
        ),
        ("brush.options", json!({"name": "Arrow", "params": {"type": "scatter"}}), "`params.type` is \"scatter\", but the type of the brush is art"),
        ("brush.options", json!({"name": "Arrow", "params": [50]}), "`params` must be an object"),
        (
            "brush.new",
            json!({"type": "calligraphic", "params": {"name": "Nib", "size": 8}}),
            "`params.name` does not set the name of a brush; use `name`",
        ),
        ("brush.new", json!({"type": "calligraphic", "name": "Nib", "params": {"type": "bristle"}}), "`params.type` is \"bristle\""),
        ("brush.new", json!({"type": "calligraphic", "name": "Nib", "params": "size"}), "`params` must be an object"),
    ] {
        let e = s.execute(command, &call).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{command} {call}: {e}");
        assert!(e.to_string().contains(why), "{command} {call}: {e}");
        assert_eq!(state(&s), before, "{command} {call}");
    }
    let named = |s: &mut Session, name: &str| s.execute("brush.get", &json!({ "name": name }));
    s.replay("brush.options", &json!({"name": "Arrow", "params": {"name": "Dart", "type": "scatter", "width": 60}})).unwrap();
    let arrow = named(&mut s, "Arrow").unwrap();
    assert_eq!((&arrow["width"], &arrow["type"]), (&json!(60.0), &json!("art")));
    named(&mut s, "Dart").unwrap_err();
    // The new name may stand in both places, with white space around one of them, and a null is a value left out.
    s.execute("brush.options", &json!({"name": "Arrow", "newName": " Dart ", "params": {"name": "Dart", "type": null, "width": 70}})).unwrap();
    assert_eq!(named(&mut s, "Dart").unwrap()["width"], json!(70.0));
}

/// The art, frame, swatch and source of a pattern tile are refused beside another choice for that tile, and the error
/// names both fields. Nothing changes. A saved step plays with the choice. A field that says the same as the choice is
/// accepted, with whole numbers in place of floats too.
#[test]
fn fields_of_a_pattern_tile_beside_another_choice_for_it_are_refused() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 20.0, 40.0, 8.0);
    let art = art_json(&mut s, r);
    s.edit("Pattern", |d, _| {
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
        d.patterns.push(vectorcraft_doc::PatternDef {
            tile: Rect::new(0.0, 0.0, 10.0, 4.0),
            ..vectorcraft_doc::PatternDef::new("Wide", vec![std::sync::Arc::new(art)])
        });
        Ok(())
    })
    .unwrap();
    // Chain has art for both corners and no source. Diamonds has no corner art, and here a source for both corners.
    s.execute("brush.options", &json!({"name": "Diamonds", "params": {"outer_source": "autoBetween", "inner_source": "autoBetween"}})).unwrap();
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), undo_steps(s));
    let before = state(&s);
    let frame = json!({"x0": 1, "y0": 0, "x1": 10, "y1": 4});
    for (brush, tile, choice, field, value) in [
        ("Chain", "side_tile", "original", "side", art),
        ("Chain", "side_tile", "original", "side_frame", frame.clone()),
        ("Chain", "side_tile", "Wide", "side_frame", frame),
        ("Chain", "side_tile", "original", "side_swatch", json!("Wide")),
        ("Chain", "outer_corner_tile", "original", "outer_source", json!("none")),
        ("Chain", "inner_corner_tile", "original", "inner_source", json!("none")),
        ("Chain", "outer_corner_tile", "Wide", "outer_source", json!("none")),
        ("Chain", "inner_corner_tile", "autoSliced", "inner_source", json!("none")),
        ("Diamonds", "outer_corner_tile", "original", "outer_source", json!("autoSliced")),
        ("Diamonds", "inner_corner_tile", "original", "inner_source", json!("autoSliced")),
        ("Diamonds", "inner_corner_tile", "original", "inner_source", Value::Null),
    ] {
        let call = json!({"name": brush, "params": {(tile): choice, (field): value}});
        let e = s.execute("brush.options", &call).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{call}: {e}");
        assert!(e.to_string().contains(&format!("`params.{field}` has no effect beside `params.{tile}`")), "{call}: {e}");
        assert_eq!(state(&s), before, "{call}");
    }
    // The object form of a choice takes `pattern` only.
    for tile in ["side_tile", "outer_corner_tile", "inner_corner_tile", "start_tile", "end_tile"] {
        let call = json!({"name": "Chain", "params": {(tile): {"pattern": "Wide", "patern": "Dots"}}});
        let e = s.execute("brush.options", &call).unwrap_err();
        assert!(e.to_string().contains(&format!("unknown parameter `params.{tile}.patern`; did you mean `params.{tile}.pattern`?")), "{call}: {e}");
        assert_eq!(state(&s), before, "{call}");
    }
    let chain = s.execute("brush.get", &json!({"name": "Chain"})).unwrap();
    s.replay("brush.options", &json!({"name": "Chain", "params": {"outer_corner_tile": "original", "outer_source": "none"}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Chain"})).unwrap()["outer_corner"], chain["outer_corner"]);

    let same = json!({"side_tile": "Wide", "side_frame": {"x0": 0, "y0": 0, "x1": 10, "y1": 4}, "side_swatch": "Wide",
        "outer_corner_tile": "original", "outer_source": "autoBetween", "inner_corner_tile": "autoSliced", "inner_source": "autoSliced"});
    s.execute("brush.options", &json!({"name": "Diamonds", "params": same})).unwrap();
    let saved = s.execute("brush.get", &json!({"name": "Diamonds"})).unwrap();
    assert_eq!([&saved["side_swatch"], &saved["outer_source"], &saved["inner_source"]], ["Wide", "autoBetween", "autoSliced"]);
    assert_eq!(saved["side_frame"], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));

    // A saved step with another key in the object form of a choice takes the pattern.
    s.replay("brush.options", &json!({"name": "Chain", "params": {"side_tile": {"pattern": "Wide", "patern": "Dots"}}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Chain"})).unwrap()["side_swatch"], "Wide");
}

/// Expanding a brush stroke whose art stops at the limit of a stroke says so, and expanding one that is
/// made whole does not.
#[test]
fn expanding_a_brush_stroke_past_its_limit_warns() {
    let mut s = session();
    let ids = [60_000, 10].map(|subpaths| {
        let id = line(&mut s);
        s.execute("brush.apply", &json!({"name": "3 pt. Round", "ids": [id.0]})).unwrap();
        let mut lines = craft_geom::BezPath::new();
        for i in 0..subpaths {
            let y = f64::from(i) * 5.0;
            lines.move_to((50.0, y));
            lines.line_to((250.0, y));
        }
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = craft_geom::PathData::from_bezpath(&lines);
        id
    });
    let [cut, whole] = ids.map(|id| s.execute("object.expandBrush", &json!({"ids": [id.0]})).unwrap());
    assert_eq!((&cut["warning"], &whole["warning"]), (&json!(vectorcraft_brush::STROKE_CUT), &Value::Null));
}

/// The brush of every stroke in symbol "Mark", graph design "Bar", pattern `pattern`, graphic style
/// "Linked", the opacity mask in the layers and the art of brush "Holder", each as "<place>:
/// <brush>" ("-" for a stroke without one).
fn brushes_outside_the_layers(s: &Session, pattern: &str) -> Vec<String> {
    let d = &s.doc().unwrap().doc;
    let mut out = vec![];
    let mut items = |place: &str, items: &[vectorcraft_doc::AppearanceItem]| {
        for it in items {
            if let vectorcraft_doc::AppearanceItem::Stroke(st) = it {
                out.push(format!("{place}: {}", st.brush.as_deref().unwrap_or("-")));
            }
        }
    };
    let mut tree = |place: &str, n: &Node| n.walk(&mut |m| items(place, &m.appearance.items));
    tree("symbol", &d.symbols.iter().find(|x| x.name == "Mark").unwrap().art);
    tree("design", &d.graph_designs.iter().find(|x| x.name == "Bar").unwrap().art);
    d.pattern(pattern).unwrap().art.iter().for_each(|n| tree("pattern", n));
    let mut masks = vec![];
    d.walk(|n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    masks.iter().for_each(|n| tree("mask", n));
    let holder = vectorcraft_brush::find(d, "Holder").unwrap();
    holder.art().into_iter().for_each(|n| tree("brush art", n));
    items("style", &d.graphic_styles.iter().find(|x| x.name == "Linked").unwrap().appearance.items);
    out
}

/// Renaming a brush in Brush Options and deleting it reach every stroke that paints with it, not
/// only those in the layers: strokes in symbols, graph designs, pattern tiles, graphic styles,
/// opacity masks and the art of other brushes are renamed, or become plain strokes, in the same
/// undo step.
#[test]
fn brush_rename_and_delete_reach_strokes_outside_the_layers() {
    let mut s = session();
    let brushed = |s: &mut Session| {
        let id = rect(s, 10.0, 10.0, 40.0, 20.0);
        s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [id.0]})).unwrap();
        id
    };
    let clear = |s: &mut Session, id: NodeId| {
        if s.doc().unwrap().doc.node(id).is_some() {
            s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
        }
    };
    brushed(&mut s);
    let sym = s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    clear(&mut s, NodeId(sym["id"].as_u64().unwrap()));
    let id = brushed(&mut s);
    s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
    clear(&mut s, id);
    let id = brushed(&mut s);
    let pattern = s.execute("object.pattern.make", &json!({"edit": false})).unwrap()["name"].as_str().unwrap().to_string();
    clear(&mut s, id);
    let id = brushed(&mut s);
    s.execute("graphicStyle.new", &json!({"name": "Linked", "id": id.0})).unwrap();
    clear(&mut s, id);
    let id = brushed(&mut s);
    s.execute("brush.new", &json!({"type": "art", "name": "Holder"})).unwrap();
    clear(&mut s, id);
    let masked = rect(&mut s, 100.0, 100.0, 60.0, 60.0);
    let mask = brushed(&mut s);
    select(&mut s, &[masked, mask]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let a = brushed(&mut s);
    let plain = rect(&mut s, 200.0, 10.0, 40.0, 20.0);
    let shared = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().iter().find(|c| c.id == plain).unwrap().clone();
    let plain_before = shared(&s);
    let before = brushes_outside_the_layers(&s, &pattern);
    for place in ["symbol", "design", "pattern", "mask", "brush art", "style"] {
        assert!(before.contains(&format!("{place}: Charcoal")), "{place} in {before:?}");
    }
    let with = |to: &str| -> Vec<String> { before.iter().map(|e| e.replace(": Charcoal", &format!(": {to}"))).collect() };
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("brush.options", &json!({"name": "Charcoal", "newName": "Chalk"})).unwrap();
    assert_eq!((brush_of(&s, a).as_deref(), brushes_outside_the_layers(&s, &pattern)), (Some("Chalk"), with("Chalk")));
    assert!(std::sync::Arc::ptr_eq(&shared(&s), &plain_before), "an object without the brush is not copied");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((brush_of(&s, a).as_deref(), brushes_outside_the_layers(&s, &pattern)), (Some("Charcoal"), before.clone()));
    s.execute("brush.delete", &json!({"name": "Charcoal"})).unwrap();
    assert_eq!((brush_of(&s, a), brushes_outside_the_layers(&s, &pattern)), (None, with("-")));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // A brush made later with the deleted brush's name does not paint the strokes that used it.
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Charcoal"})).unwrap();
    assert_eq!(brushes_outside_the_layers(&s, &pattern), with("-"));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((brush_of(&s, a).as_deref(), brushes_outside_the_layers(&s, &pattern)), (Some("Charcoal"), before));
}

/// Deleting a brush with `expandStrokes` leaves its art in place of the strokes in the layers and in
/// opacity masks, under the ids of their paths, and keeps strokes of other brushes and plain strokes
/// as they are, in one undo step.
#[test]
fn deleting_a_brush_can_expand_its_strokes() {
    let mut s = session();
    let brushed = |s: &mut Session, y: f64, name: &str| {
        let id = rect(s, 10.0, y, 40.0, 20.0);
        s.execute("brush.apply", &json!({"name": name, "ids": [id.0]})).unwrap();
        id
    };
    let used = brushed(&mut s, 10.0, "10 pt. Oval");
    let other = brushed(&mut s, 60.0, "Charcoal");
    let masked = rect(&mut s, 100.0, 100.0, 60.0, 60.0);
    let mask = rect(&mut s, 110.0, 110.0, 40.0, 40.0);
    s.execute("brush.apply", &json!({"name": "10 pt. Oval", "ids": [mask.0]})).unwrap();
    select(&mut s, &[masked, mask]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let brushes = |s: &Session| {
        let mut out = vec![];
        for n in &s.doc().unwrap().doc.layers {
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| out.extend(m.appearance.stroke().and_then(|st| st.brush.clone())));
        }
        out.sort();
        out
    };
    assert_eq!(brushes(&s), ["10 pt. Oval", "10 pt. Oval", "Charcoal"]);
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let r = s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
    assert_eq!((r["plainStrokes"].as_u64(), r.get("warning")), (Some(0), None));
    let art = node(&s, used);
    assert!(matches!(art.kind, NodeKind::Group { .. }), "the path became the brush's art: {}", art.kind_label());
    assert!(bounds(&s, used).width() > 42.0, "the art is as wide as the brushed stroke: {:?}", bounds(&s, used));
    let mask = node(&s, masked).extras().mask.as_deref().expect("the opacity mask").art.clone();
    let mut groups = 0;
    mask.walk(&mut |m| groups += usize::from(matches!(m.kind, NodeKind::Group { .. })));
    assert!(groups > 0, "the stroke in the opacity mask became the brush's art");
    assert_eq!(brushes(&s), ["Charcoal"]);
    assert_eq!(brush_of(&s, other).as_deref(), Some("Charcoal"));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers, before.layers);
    assert_eq!(brushes(&s), ["10 pt. Oval", "10 pt. Oval", "Charcoal"]);
}

/// Strokes that brush art can't replace (a symbol's, a graphic style's) become plain strokes when
/// `expandStrokes` deletes their brush, and the reply says how many. A brush nothing uses is just deleted.
#[test]
fn deleting_a_brush_reports_the_strokes_it_could_not_expand() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [id.0]})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Linked", "id": id.0})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    let r = s.execute("brush.delete", &json!({"name": "Charcoal", "expandStrokes": true})).unwrap();
    assert!(r["plainStrokes"].as_u64().is_some_and(|n| n >= 2), "the symbol's stroke and the style's: {r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("became plain strokes")), "{r}");
    let mark = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Mark").unwrap().art.clone();
    let mut plain = 0;
    mark.walk(&mut |n| plain += usize::from(n.appearance.stroke().is_some_and(|st| st.brush.is_none())));
    assert!(plain > 0, "the symbol keeps its stroke without the brush");
    let r = s.execute("brush.delete", &json!({"name": "Arrow", "expandStrokes": true})).unwrap();
    assert_eq!((r["plainStrokes"].as_u64(), r.get("warning")), (Some(0), None));
}

/// An object that expands loses its hidden strokes, as with Expand Appearance, and they are not
/// counted. An object with only a hidden brushed stroke stays a path whose hidden stroke is plain.
#[test]
fn expanding_a_deleted_brush_removes_the_hidden_strokes_of_what_it_expands() {
    let mut s = session();
    let both = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    let hidden_only = rect(&mut s, 100.0, 10.0, 40.0, 20.0);
    s.execute("brush.apply", &json!({"name": "10 pt. Oval", "ids": [both.0, hidden_only.0]})).unwrap();
    s.edit("Hide strokes", |d, _| {
        let n = d.node_mut(both).unwrap();
        let mut second = n.appearance.stroke().unwrap().clone();
        second.visible = false;
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
        d.node_mut(hidden_only).unwrap().appearance.stroke_mut().unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    let r = s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
    assert_eq!(r["plainStrokes"], 1, "only the stroke of the object that stays a path: {r}");
    let art = node(&s, both);
    assert!(matches!(art.kind, NodeKind::Group { .. }), "the path became the brush's art: {}", art.kind_label());
    let mut hidden = 0;
    art.walk(&mut |m| hidden += m.appearance.items.iter().filter(|i| !i.visible()).count());
    assert_eq!(hidden, 0, "the hidden stroke went with the path");
    let kept = node(&s, hidden_only);
    assert!(matches!(kept.kind, NodeKind::Path { .. }));
    assert_eq!(kept.appearance.stroke().map(|st| (st.visible, st.brush.clone())), Some((false, None)));
}

/// The brushed keys of a blend stay paths, which the blend needs, and lose the brush.
#[test]
fn deleting_a_brush_keeps_the_keys_of_a_blend_as_paths() {
    let mut s = session();
    let keys: Vec<NodeId> = [10.0, 100.0]
        .into_iter()
        .map(|x| {
            let id = rect(&mut s, x, 10.0, 40.0, 20.0);
            s.execute("brush.apply", &json!({"name": "10 pt. Oval", "ids": [id.0]})).unwrap();
            id
        })
        .collect();
    s.execute("object.blend.make", &json!({"ids": [keys[0].0, keys[1].0], "steps": 2})).unwrap();
    let r = s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
    assert!(r["plainStrokes"].as_u64().is_some_and(|n| n >= 2), "{r}");
    for id in keys {
        assert!(matches!(node(&s, id).kind, NodeKind::Path { .. }));
        assert_eq!(brush_of(&s, id), None);
    }
}

/// Brush art can't take the place of a clipping path, or of a member that its group's own geometry
/// effect reshapes: both stay paths and lose the brush.
#[test]
fn deleting_a_brush_keeps_clipping_paths_and_members_a_group_effect_reshapes() {
    for clip in [true, false] {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0, 60.0, 40.0);
        let b = rect(&mut s, 20.0, 20.0, 60.0, 40.0);
        select(&mut s, &[a, b]);
        if clip {
            s.execute("object.clippingMask.make", &json!({})).unwrap();
        } else {
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("effect.apply", &json!({"effect": "distort.twist", "params": {"angle": 20}, "ids": [group]})).unwrap();
        }
        s.edit("Brush", |d, _| {
            let n = d.node_mut(b).unwrap();
            n.appearance.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
            n.appearance.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
            Ok(())
        })
        .unwrap();
        let r = s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
        assert_eq!(r["plainStrokes"], 1, "clip {clip}: {r}");
        assert!(matches!(node(&s, b).kind, NodeKind::Path { .. }), "clip {clip}");
        assert_eq!(brush_of(&s, b), None, "clip {clip}");
    }
}

/// With Global Edit on, expanding one member's brush strokes leaves the other members as they are.
#[test]
fn expanding_a_deleted_brush_changes_no_other_global_edit_member() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 50.0);
    let b = rect(&mut s, 200.0, 10.0, 20.0, 10.0);
    s.execute("brush.apply", &json!({"name": "10 pt. Oval", "ids": [a.0]})).unwrap();
    select(&mut s, &[a]);
    let r = s.execute("select.globalEdit", &json!({})).unwrap();
    assert!(r["ids"].as_array().unwrap().contains(&json!(b.0)), "both are members: {r}");
    let before = node(&s, b);
    s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
    assert!(matches!(node(&s, a).kind, NodeKind::Group { .. }));
    assert_eq!(node(&s, b), before);
    // The brush art left the Global Edit: a later edit of it does not reach the other member.
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(node(&s, b), before);
}

/// A hidden object's brush art, an image when the object is blurred, is drawn as if it were shown,
/// and stays hidden.
#[test]
fn expanding_a_deleted_brush_draws_a_hidden_blurred_object() {
    let mut s = session();
    let id = rect(&mut s, 50.0, 50.0, 40.0, 20.0);
    s.execute("brush.apply", &json!({"name": "10 pt. Oval", "ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [id.0]})).unwrap();
    s.edit("Hide", |d, _| {
        d.node_mut(id).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    s.execute("brush.delete", &json!({"name": "10 pt. Oval", "expandStrokes": true})).unwrap();
    assert!(!node(&s, id).visible);
    s.edit("Show", |d, _| {
        d.node_mut(id).unwrap().visible = true;
        Ok(())
    })
    .unwrap();
    assert!(matches!(node(&s, id).kind, NodeKind::Image(_)));
    let doc = s.doc().unwrap().doc.clone();
    let drawn = vectorcraft_render::Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true);
    assert_ne!(drawn.pixel(50, 60), drawn.pixel(5, 5), "the image holds the brush art");
}

/// A brush renamed while a pattern is being edited keeps its new name in the tile that pattern
/// editing's Cancel puts back.
#[test]
fn brush_rename_reaches_the_tile_that_pattern_cancel_puts_back() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [id.0]})).unwrap();
    let pattern = s.execute("object.pattern.make", &json!({"edit": false})).unwrap()["name"].as_str().unwrap().to_string();
    s.execute("object.pattern.edit", &json!({"name": pattern})).unwrap();
    s.execute("brush.options", &json!({"name": "Charcoal", "newName": "Chalk"})).unwrap();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let mut brushes = vec![];
    for n in &s.doc().unwrap().doc.pattern(&pattern).unwrap().art {
        n.walk(&mut |m| brushes.extend(m.appearance.stroke().and_then(|st| st.brush.clone())));
    }
    assert_eq!(brushes, ["Chalk"]);
}

/// A number key with the Paintbrush and a Bristle brush edits the brush in one undo step, and the
/// key of the opacity the brush has adds none.
#[test]
fn a_number_key_sets_the_bristle_brushs_paint_opacity_in_one_undo_step() {
    let mut s = session();
    let view = ViewInfo::default();
    let opacity = |s: &mut Session| s.execute("brush.get", &json!({"name": "Bristle Round"})).unwrap()["opacity"].as_f64().unwrap();
    s.execute("brush.setCurrent", &json!({"name": "Bristle Round"})).unwrap();
    s.select_tool("paintbrush", view).unwrap();
    let (before, steps) = (opacity(&mut s), undo_steps(&s));
    for _ in 0..2 {
        s.tool_key(ToolKey::Digit(4), Mods::default(), view).unwrap();
        assert_eq!((opacity(&mut s), undo_steps(&s)), (40.0, steps + 1));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((opacity(&mut s), undo_steps(&s)), (before, steps));
}

/// `brush.selectionArt` gives the art `brush.new` takes: the selected object, a group of the selected
/// objects, the object of `ids`, or null when nothing is selected. It changes nothing.
#[test]
fn selection_art_is_the_art_new_brush_takes() {
    let mut s = session();
    let art = |s: &mut Session, p: Value| s.execute("brush.selectionArt", &p).unwrap()["art"].clone();
    s.select(|_, sel| sel.clear()).unwrap();
    assert_eq!(art(&mut s, json!({})), Value::Null);
    let a = rect(&mut s, 0.0, 0.0, 40.0, 8.0);
    let b = rect(&mut s, 0.0, 20.0, 40.0, 8.0);
    let steps = s.doc().unwrap().history.undo.len();
    select(&mut s, &[a, b]);
    let group: Node = serde_json::from_value(art(&mut s, json!({}))).unwrap();
    assert!(matches!(&group.kind, NodeKind::Group { children, .. } if children.len() == 2), "{group:?}");
    let one: Node = serde_json::from_value(art(&mut s, json!({"ids": [a.0]}))).unwrap();
    assert_eq!(one.geometric_bounds(), Some(bounds(&s, a)));
    // The art brush `brush.new` makes from the same selection holds the same art.
    s.execute("brush.new", &json!({"type": "art", "name": "Two"})).unwrap();
    let made: Node = serde_json::from_value(s.execute("brush.get", &json!({"name": "Two"})).unwrap()["art"].clone()).unwrap();
    assert_eq!(made.geometric_bounds(), group.geometric_bounds());
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "only brush.new is an undo step");
}

/// A clip whose marked clipping path lies above its art goes on clipping by that path in the brushes
/// made from it: from the selection, from the art `brush.selectionArt` gives, as the new art of a
/// brush, and as a pattern swatch's tile.
#[test]
fn brushes_made_from_a_clip_keep_its_marked_clipping_path() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, PatternDef};

    /// The bounds of the clipping path of the first clip in `n`.
    fn clipped_to(n: &Node) -> Option<Rect> {
        match n.clipping_path() {
            Some(path) => path.geometric_bounds(),
            None => n.children()?.iter().find_map(|c| clipped_to(c)),
        }
    }

    let mut s = session();
    let window = Rect::new(10.0, 2.0, 20.0, 6.0);
    let clip = s
        .edit("Clip", |d, _| {
            let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 8.0)), Appearance::default_art());
            let mut mask = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(window), Appearance::default());
            mask.set_clipping_path(true);
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(art), Arc::new(mask)], clip: true });
            let (layer, id) = (d.default_layer(), clip.id);
            d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 30.0, 8.0), ..PatternDef::new("Clipped", vec![Arc::new(clip.clone())]) });
            d.insert(layer, usize::MAX, clip)?;
            Ok(id)
        })
        .unwrap();
    // An edit of the art and of the clipping path leaves the mark where it is.
    s.execute("object.move", &json!({"ids": [clip.0], "dx": 5, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"ids": [clip.0], "dx": -5, "dy": 0})).unwrap();
    let saved = |s: &mut Session, name: &str, key: &str| -> Node {
        serde_json::from_value(s.execute("brush.get", &json!({"name": name})).unwrap()[key].clone()).unwrap()
    };
    for (ty, key) in [("art", "art"), ("scatter", "art"), ("pattern", "side")] {
        s.execute("brush.new", &json!({"type": ty, "name": format!("Selected {ty}"), "ids": [clip.0]})).unwrap();
        assert_eq!(clipped_to(&saved(&mut s, &format!("Selected {ty}"), key)), Some(window), "{ty} from the objects");
        let art = art_json(&mut s, clip);
        s.execute("brush.new", &json!({"type": ty, "name": format!("Given {ty}"), "params": {key: art}})).unwrap();
        assert_eq!(clipped_to(&saved(&mut s, &format!("Given {ty}"), key)), Some(window), "{ty} from the art given");
    }
    let plain = rect(&mut s, 0.0, 40.0, 30.0, 8.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Plain", "ids": [plain.0]})).unwrap();
    s.execute("brush.replaceArt", &json!({"name": "Plain", "ids": [clip.0]})).unwrap();
    assert_eq!(clipped_to(&saved(&mut s, "Plain", "art")), Some(window), "replaced art");
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [plain.0]})).unwrap();
    s.execute("brush.options", &json!({"name": "Tiled", "params": {"side_tile": "Clipped"}})).unwrap();
    assert_eq!(clipped_to(&saved(&mut s, "Tiled", "side")), Some(window), "a pattern swatch's tile");
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The JSON of object `id`, as `brush.options` params take art.
fn art_json(s: &mut Session, id: NodeId) -> Value {
    s.execute("brush.selectionArt", &json!({"ids": [id.0]})).unwrap()["art"].clone()
}

/// `brush.placeArt` places a copy of an art or scatter brush's art centered where it is dropped
/// (by default on the first artboard's center), selected, in one undo step; brushes without art,
/// unknown brushes and a position that is not a number are refused.
#[test]
fn place_art_puts_a_copy_of_the_brush_art_where_it_is_dropped() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 20.0, 40.0, 8.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Bar", "ids": [r.0]})).unwrap();
    let steps = undo_steps(&s);
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": "Bar", "x": 100, "y": 80})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(selected(&s), vec![id]);
    assert_ne!(id, r, "a copy, not the art the brush was made from");
    assert!(close(bounds(&s, id), Rect::new(80.0, 76.0, 120.0, 84.0), 1e-6), "{:?}", bounds(&s, id));
    // Without a position: the first artboard's center (the document is 400 × 300).
    let scatter = NodeId(s.execute("brush.placeArt", &json!({"name": "Dots"})).unwrap()["id"].as_u64().unwrap());
    let c = bounds(&s, scatter).center();
    assert!((c.x - 200.0).abs() < 1e-6 && (c.y - 150.0).abs() < 1e-6, "{c:?}");
    let steps = undo_steps(&s);
    for (p, msg) in [
        (json!({"name": "3 pt. Round"}), "`3 pt. Round` has no art (only scatter, art and pattern brushes do)"),
        (json!({"name": "Bristle Round"}), "`Bristle Round` has no art (only scatter, art and pattern brushes do)"),
        (json!({"name": "Nope"}), "no brush named `Nope`"),
    ] {
        let e = s.execute("brush.placeArt", &p).unwrap_err();
        assert!(e.to_string().contains(msg), "{p}: {e}");
    }
    assert!(s.execute("brush.placeArt", &json!({"name": "Bar", "x": "100"})).is_err());
    assert_eq!(undo_steps(&s), steps, "a refused call adds no undo step");
}

/// Brush art holding an instance of a symbol whose art lies away from the symbol's origin (as
/// imported symbols can) is centered by that art, not by the box an instance has without its
/// document.
#[test]
fn placed_art_with_a_symbol_instance_is_centered_by_the_symbols_art() {
    let mut s = session();
    let r = rect(&mut s, 300.0, 10.0, 100.0, 40.0);
    let art = node(&s, r);
    s.execute("edit.clear", &json!({"ids": [r.0]})).unwrap();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Off".into(), art: std::sync::Arc::new(art) });
    let layer = d.layers[0].id;
    let inst = d.alloc_id();
    let xf = craft_geom::Affine::translate((50.0, 50.0));
    d.insert(Some(layer), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: "Off".into(), xf })).unwrap();
    let inst = inst.0;
    s.execute("brush.new", &json!({"type": "art", "name": "Stamp", "ids": [inst]})).unwrap();
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": "Stamp", "x": 200, "y": 150})).unwrap()["id"].as_u64().unwrap());
    let st = s.doc().unwrap();
    let b = st.doc.bounds_of(&[id], false).unwrap();
    assert!((b.center().x - 200.0).abs() < 1e-6 && (b.center().y - 150.0).abs() < 1e-6, "{b:?}");
    assert!((b.width() - 100.0).abs() < 1e-6, "{b:?}");
}

/// A pattern brush with side, outer corner and start tiles, the side tile with a repeat frame
/// wider than its art: → its name.
fn framed_pattern_brush(s: &mut Session) -> String {
    let side = rect(s, 0.0, 0.0, 20.0, 10.0);
    let corner = rect(s, 0.0, 40.0, 10.0, 10.0);
    let start = rect(s, 0.0, 80.0, 6.0, 10.0);
    let name = s.execute("brush.new", &json!({"type": "pattern", "name": "Rail", "ids": [side.0]})).unwrap()["name"].as_str().unwrap().to_string();
    let params = json!({
        "side": art_json(s, side),
        "side_frame": Rect::new(-2.0, 0.0, 22.0, 10.0),
        "outer_corner": art_json(s, corner),
        "start": art_json(s, start),
    });
    s.execute("brush.options", &json!({"name": name, "params": params})).unwrap();
    name
}

/// `brush.placeArt` lays a pattern brush's tiles out left to right, each in a group named for its
/// tile, with an unpainted rectangle at the back of a tile with a repeat frame marking that frame.
#[test]
fn pattern_brushes_place_their_tiles_in_a_row() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": name, "x": 200, "y": 150})).unwrap()["id"].as_u64().unwrap());
    let placed = node(&s, id);
    let tiles: Vec<Node> = placed.children().unwrap().iter().map(|c| (**c).clone()).collect();
    let names: Vec<&str> = tiles.iter().map(|t| t.name.as_deref().unwrap_or("")).collect();
    assert_eq!(names, ["Side Tile", "Outer Corner Tile", "Start Tile"]);
    let boxes: Vec<Rect> = tiles.iter().map(|t| t.geometric_bounds().unwrap()).collect();
    assert!(boxes.windows(2).all(|w| (w[1].x0 - w[0].x1 - 10.0).abs() < 1e-6), "10 pt apart, left to right: {boxes:?}");
    // The side tile: the frame's rectangle, unpainted, behind the art.
    let side = tiles[0].children().unwrap();
    assert_eq!(side.len(), 2);
    let marker = &side[0];
    assert!(marker.appearance.items.iter().all(|i| match i {
        vectorcraft_doc::AppearanceItem::Fill(f) => f.paint.is_none(),
        vectorcraft_doc::AppearanceItem::Stroke(st) => st.paint.is_none(),
    }));
    let frame = marker.geometric_bounds().unwrap();
    assert!((frame.width() - 24.0).abs() < 1e-6 && (frame.height() - 10.0).abs() < 1e-6, "{frame:?}");
    assert_eq!(tiles[1].children().unwrap().len(), 1, "no frame, no rectangle");
}

/// `brush.replaceArt` reads the tiles `brush.placeArt` places back tile by tile, frames included:
/// every tile and the frame keep their sizes, and the frame keeps its place around the art.
#[test]
fn placed_pattern_tiles_go_back_into_the_brush_tile_by_tile() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let before = s.execute("brush.get", &json!({"name": name})).unwrap();
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": name, "x": 200, "y": 150})).unwrap()["id"].as_u64().unwrap());
    let steps = undo_steps(&s);
    s.execute("brush.replaceArt", &json!({"name": name, "ids": [id.0]})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let after = s.execute("brush.get", &json!({"name": name})).unwrap();
    let size = |v: &Value| {
        let n: Node = serde_json::from_value(v.clone()).unwrap();
        let b = n.geometric_bounds().unwrap();
        (b.width(), b.height())
    };
    for key in ["side", "outer_corner", "start"] {
        let (a, b) = (size(&before[key]), size(&after[key]));
        assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "{key}: {a:?} → {b:?}");
    }
    assert!(after.get("end").is_none_or(Value::is_null) && after.get("inner_corner").is_none_or(Value::is_null));
    let frame: Rect = serde_json::from_value(after["side_frame"].clone()).unwrap();
    let art: Node = serde_json::from_value(after["side"].clone()).unwrap();
    let art = art.geometric_bounds().unwrap();
    assert!((frame.width() - 24.0).abs() < 1e-6 && (art.x0 - frame.x0 - 2.0).abs() < 1e-6, "{frame:?} around {art:?}");
    assert!(after["outer_corner_frame"].is_null() || after.get("outer_corner_frame").is_none());
}

/// Art that is not the tiles `brush.placeArt` places becomes a pattern brush's side tile, and the
/// other tiles stay; one tile group alone replaces only that tile.
#[test]
fn other_art_replaces_the_side_tile_of_a_pattern_brush() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let before = s.execute("brush.get", &json!({"name": name})).unwrap();
    let r = rect(&mut s, 100.0, 100.0, 30.0, 12.0);
    s.execute("brush.replaceArt", &json!({"name": name, "ids": [r.0]})).unwrap();
    let after = s.execute("brush.get", &json!({"name": name})).unwrap();
    let side: Node = serde_json::from_value(after["side"].clone()).unwrap();
    assert!(close(side.geometric_bounds().unwrap(), Rect::new(100.0, 100.0, 130.0, 112.0), 1e-6));
    assert!(after.get("side_frame").is_none_or(Value::is_null), "the old frame goes with the old art");
    assert_eq!((&after["outer_corner"], &after["start"]), (&before["outer_corner"], &before["start"]));
    // One placed tile, its group dragged back alone: only the start tile changes.
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": name})).unwrap()["id"].as_u64().unwrap());
    let start = node(&s, id).children().unwrap()[2].clone();
    assert_eq!(start.name.as_deref(), Some("Start Tile"));
    s.execute("brush.replaceArt", &json!({"name": name, "ids": [start.id.0]})).unwrap();
    let last = s.execute("brush.get", &json!({"name": name})).unwrap();
    assert_eq!((&last["side"], &last["outer_corner"]), (&after["side"], &after["outer_corner"]));
    let art: Node = serde_json::from_value(last["start"].clone()).unwrap();
    assert!(close(art.geometric_bounds().unwrap(), start.geometric_bounds().unwrap(), 1e-6), "the start tile is the placed one");
    assert!(art.name.is_none(), "the tile's name stays on the canvas");
}

/// `brush.replaceArt` gives a brush new art in one undo step: strokes that use it redraw with it,
/// or with `applyToStrokes: false` keep the brush as it was while a copy with the new art becomes
/// the current brush. A brush no stroke uses changes in place either way.
#[test]
fn replace_art_applies_to_strokes_or_leaves_them_on_the_old_brush() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 200.0, 40.0, 8.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Bar", "ids": [r.0]})).unwrap();
    let path = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Bar", "ids": [path.0]})).unwrap();
    let thin = brushed_bounds(&s, path).height();
    // A path painted with a brush made from the taller art: what the stroke should draw.
    let tall = rect(&mut s, 10.0, 220.0, 40.0, 20.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Tall", "ids": [tall.0]})).unwrap();
    let reference = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Tall", "ids": [reference.0]})).unwrap();
    let want = brushed_bounds(&s, reference).height();
    assert!(want > thin * 2.0, "{want} against {thin}");
    // Apply to Strokes: the stroke redraws with the taller art.
    let steps = undo_steps(&s);
    let r = s.execute("brush.replaceArt", &json!({"name": "Bar", "ids": [tall.0]})).unwrap();
    assert_eq!(r["name"], "Bar");
    assert_eq!(undo_steps(&s), steps + 1);
    assert!((brushed_bounds(&s, path).height() - want).abs() < 1e-6);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((brushed_bounds(&s, path).height() - thin).abs() < 1e-9, "undo puts the old art back");
    s.execute("edit.redo", &json!({})).unwrap();
    // Leave Strokes: the stroke keeps Bar as it was; Bar copy has the new art, after Bar, current.
    let short = rect(&mut s, 10.0, 260.0, 40.0, 4.0);
    let bar = s.execute("brush.get", &json!({"name": "Bar"})).unwrap();
    let r = s.execute("brush.replaceArt", &json!({"name": "Bar", "ids": [short.0], "applyToStrokes": false})).unwrap();
    assert_eq!(r["name"], "Bar copy");
    assert_eq!(brush_of(&s, path).as_deref(), Some("Bar"));
    assert_eq!(s.execute("brush.get", &json!({"name": "Bar"})).unwrap(), bar);
    assert!((brushed_bounds(&s, path).height() - want).abs() < 1e-6);
    let copy: Node = serde_json::from_value(s.execute("brush.get", &json!({"name": "Bar copy"})).unwrap()["art"].clone()).unwrap();
    assert!((copy.geometric_bounds().unwrap().height() - 4.0).abs() < 1e-6);
    let list = s.execute("brush.list", &json!({})).unwrap();
    assert_eq!(list["current"], "Bar copy");
    let names: Vec<&str> = list["brushes"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect();
    let at = names.iter().position(|n| *n == "Bar").unwrap();
    assert_eq!(names.get(at + 1), Some(&"Bar copy"));
    // No stroke uses Bar copy: its art changes in place, with or without applying.
    s.execute("brush.replaceArt", &json!({"name": "Bar copy", "ids": [tall.0], "applyToStrokes": false})).unwrap();
    assert!(s.execute("brush.get", &json!({"name": "Bar copy 2"})).is_err());
}

/// `brush.replaceArt` refuses a brush without art, an unknown brush, an empty selection, art with no
/// width and an `applyToStrokes` that is not a boolean, and changes nothing then.
#[test]
fn replace_art_refuses_what_it_cannot_take() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 20.0, 40.0, 8.0);
    let flat = s.execute("shape.line", &json!({"x1": 50, "y1": 100, "x2": 50, "y2": 160})).unwrap()["id"].as_u64().unwrap();
    let lib = s.execute("brush.list", &json!({})).unwrap();
    let steps = undo_steps(&s);
    for (p, msg) in [
        (json!({"name": "3 pt. Round", "ids": [r.0]}), "`3 pt. Round` has no art (only scatter, art and pattern brushes do)"),
        (json!({"name": "Bristle Round", "ids": [r.0]}), "`Bristle Round` has no art (only scatter, art and pattern brushes do)"),
        (json!({"name": "Nope", "ids": [r.0]}), "no brush named `Nope`"),
        (json!({"name": "Arrow", "ids": [flat]}), "the selected art has no width"),
        (json!({"name": "Chain", "ids": [flat]}), "the selected art has no width"),
        (json!({"name": "Arrow", "ids": [r.0], "applyToStrokes": "no"}), "`applyToStrokes` must be true or false"),
    ] {
        let e = s.execute("brush.replaceArt", &p).unwrap_err();
        assert!(e.to_string().contains(msg), "{p}: {e}");
    }
    s.select(|_, sel| sel.clear()).unwrap();
    let e = s.execute("brush.replaceArt", &json!({"name": "Arrow"})).unwrap_err();
    assert!(e.to_string().contains("nothing selected"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(s.execute("brush.list", &json!({})).unwrap(), lib);
}

/// An instance of a symbol whose art has no width is art with no width for `brush.new` and
/// `brush.replaceArt`, although an instance's box without its document has width.
#[test]
fn a_symbol_whose_art_has_no_width_makes_no_brush_art() {
    let mut s = session();
    let flat = NodeId(s.execute("shape.line", &json!({"x1": 50, "y1": 100, "x2": 50, "y2": 160})).unwrap()["id"].as_u64().unwrap());
    let art = node(&s, flat);
    s.execute("edit.clear", &json!({"ids": [flat.0]})).unwrap();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Flat".into(), art: std::sync::Arc::new(art) });
    let layer = d.layers[0].id;
    let inst = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::new(inst, NodeKind::SymbolInstance { symbol: "Flat".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    assert!(node(&s, inst).geometric_bounds().is_some_and(|b| b.width() > 1.0), "the box an instance has without its document");
    for (cmd, p) in [("brush.new", json!({"type": "art", "ids": [inst.0]})), ("brush.replaceArt", json!({"name": "Arrow", "ids": [inst.0]}))] {
        let e = s.execute(cmd, &p).unwrap_err();
        assert!(e.to_string().contains("the selected art has no width"), "{cmd}: {e}");
    }
}

/// `brush.replaceArt` checks only the art it is given: a tile the pattern brush already has that
/// has no width does not stop another tile from being replaced.
#[test]
fn replace_art_checks_only_the_tiles_it_is_given() {
    let mut s = session();
    let flat = NodeId(s.execute("shape.line", &json!({"x1": 50, "y1": 100, "x2": 50, "y2": 160})).unwrap()["id"].as_u64().unwrap());
    let end = art_json(&mut s, flat);
    s.execute("brush.options", &json!({"name": "Chain", "params": {"end": end}})).unwrap();
    let r = rect(&mut s, 10.0, 20.0, 40.0, 8.0);
    s.execute("brush.replaceArt", &json!({"name": "Chain", "ids": [r.0]})).unwrap();
    let side: Node = serde_json::from_value(s.execute("brush.get", &json!({"name": "Chain"})).unwrap()["side"].clone()).unwrap();
    assert!(close(side.geometric_bounds().unwrap(), bounds(&s, r), 1e-6));
}

/// Tile `key` (`side`, `start`…) of pattern brush `name`.
fn tile_art(s: &mut Session, name: &str, key: &str) -> Node {
    serde_json::from_value(s.execute("brush.get", &json!({"name": name})).unwrap()[key].clone()).unwrap()
}

/// A pattern brush tile placed with `brush.placeArt` and given back with `brush.replaceArt` is the
/// art it was, not that art inside the tile's group, however many times it goes out and back.
#[test]
fn pattern_tiles_go_out_and_back_without_gaining_a_group() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let size = |n: &Node| {
        let b = n.geometric_bounds().unwrap();
        (b.width(), b.height())
    };
    let first = tile_art(&mut s, &name, "side");
    assert!(matches!(first.kind, NodeKind::Path { .. }), "{:?}", first.kind);
    for round in 1..=2 {
        let id = s.execute("brush.placeArt", &json!({"name": name})).unwrap()["id"].as_u64().unwrap();
        s.execute("brush.replaceArt", &json!({"name": name, "ids": [id]})).unwrap();
        let side = tile_art(&mut s, &name, "side");
        assert!(matches!(side.kind, NodeKind::Path { .. }), "round {round}: {:?}", side.kind);
        let (a, b) = (size(&first), size(&side));
        assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "round {round}: {a:?} → {b:?}");
    }
}

/// A tile group whose art was deleted, leaving only the rectangle that marks its frame, is art with
/// no width: the brush keeps its tile.
#[test]
fn a_tile_group_holding_only_its_frame_is_refused() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let before = s.execute("brush.get", &json!({"name": name})).unwrap();
    let id = NodeId(s.execute("brush.placeArt", &json!({"name": name})).unwrap()["id"].as_u64().unwrap());
    let side = node(&s, id).children().unwrap()[0].clone();
    assert_eq!(side.name.as_deref(), Some("Side Tile"));
    let art = side.children().unwrap()[1].id;
    s.execute("edit.clear", &json!({"ids": [art.0]})).unwrap();
    let steps = undo_steps(&s);
    let e = s.execute("brush.replaceArt", &json!({"name": name, "ids": [side.id.0]})).unwrap_err();
    assert!(e.to_string().contains("the selected art has no width"), "{e}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(s.execute("brush.get", &json!({"name": name})).unwrap(), before);
}

/// Two groups named for the same tile: the frontmost one is the tile's art.
#[test]
fn the_frontmost_group_named_for_a_tile_is_that_tile() {
    let mut s = session();
    let name = framed_pattern_brush(&mut s);
    let back = rect(&mut s, 10.0, 10.0, 20.0, 10.0);
    let front = rect(&mut s, 10.0, 40.0, 30.0, 10.0);
    let (back, front) = (node(&s, back), node(&s, front));
    s.execute("edit.clear", &json!({"ids": [back.id.0, front.id.0]})).unwrap();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    let tile = |d: &mut Document, n: Node| {
        let mut g = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
        g.name = Some("Start Tile".into());
        std::sync::Arc::new(g)
    };
    let tiles = vec![tile(d, back), tile(d, front)];
    let both = Node::group(d.alloc_id(), tiles);
    let both_id = both.id;
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, both).unwrap();
    s.execute("brush.replaceArt", &json!({"name": name, "ids": [both_id.0]})).unwrap();
    let start = tile_art(&mut s, &name, "start");
    assert!((start.geometric_bounds().unwrap().width() - 30.0).abs() < 1e-6, "{:?}", start.geometric_bounds());
}

/// Type is art for `brush.replaceArt` as it is for `brush.new`: taken as it is.
#[test]
fn replace_art_takes_type_as_brush_new_does() {
    let mut s = session();
    let t = s.execute("text.create", &json!({"x": 20, "y": 60, "text": "Hi", "size": 24})).unwrap()["id"].as_u64().unwrap();
    let want = art_json(&mut s, NodeId(t));
    s.execute("brush.replaceArt", &json!({"name": "Arrow", "ids": [t]})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Arrow"})).unwrap()["art"], want);
    let made = s.execute("brush.new", &json!({"type": "art", "ids": [t]})).unwrap()["name"].as_str().unwrap().to_string();
    assert_eq!(s.execute("brush.get", &json!({"name": made})).unwrap()["art"], want);
}

#[test]
fn brush_options_rename_duplicate_and_delete_update_strokes() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
    s.execute("brush.options", &json!({"name": "3 pt. Round", "params": {"size": 5}, "newName": "5 pt. Round"})).unwrap();
    assert_eq!(brush_of(&s, a).as_deref(), Some("5 pt. Round"));
    assert_eq!(s.execute("brush.get", &json!({"name": "5 pt. Round"})).unwrap()["size"], json!(5.0));
    assert_eq!(s.execute("brush.list", &json!({})).unwrap()["current"], "5 pt. Round");
    let d = s.execute("brush.duplicate", &json!({"name": "5 pt. Round"})).unwrap();
    assert_eq!(d["name"], "5 pt. Round copy");
    s.execute("brush.delete", &json!({"name": "5 pt. Round"})).unwrap();
    assert_eq!(brush_of(&s, a), None);
    assert!(s.execute("brush.get", &json!({"name": "5 pt. Round"})).is_err());
    assert!(s.execute("brush.delete", &json!({"name": "5 pt. Round"})).is_err());
}

/// `brush.options` that leaves the brush as it is changes neither the document nor its revision,
/// and records no undo step, whether the library is stored or still the defaults.
#[test]
fn brush_options_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    let before = state(&s);
    s.execute("brush.options", &json!({"name": "Arrow", "params": {}})).unwrap();
    assert_eq!(state(&s), before, "unchanged options of a default library change nothing");
    s.execute("brush.options", &json!({"name": "Arrow", "params": {"width": 110.25}})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1, "a changed option is one undo step");
    let before = state(&s);
    for p in [
        json!({"name": "Arrow"}),
        json!({"name": "Arrow", "params": {}}),
        json!({"name": "Arrow", "params": {"width": 110.25}}),
        json!({"name": "Arrow", "newName": " Arrow "}),
        json!({"name": "Arrow", "newName": ""}),
    ] {
        assert_eq!(s.execute("brush.options", &p).unwrap()["name"], "Arrow");
        assert_eq!(state(&s), before, "{p} changes nothing");
    }
    s.execute("brush.options", &json!({"name": "Arrow", "newName": "Arrow 2"})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1, "a rename is one undo step");
}

/// `brush.apply` of the brush that the strokes and the current brush already have changes neither
/// the document nor its revision, and records no undo step.
#[test]
fn brush_apply_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    let before = state(&s);
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0]})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1);
    let before = state(&s);
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0]})).unwrap();
    assert_eq!(state(&s), before, "applying the brush again changes nothing");
    s.execute("brush.setCurrent", &json!({"name": "Arrow"})).unwrap();
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0]})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1, "making the brush current again is one undo step");
    assert_eq!(s.execute("brush.list", &json!({})).unwrap()["current"], "Charcoal");
    let b = rect(&mut s, 80.0, 10.0, 50.0, 50.0);
    let steps = undo_steps(&s);
    s.execute("brush.apply", &json!({"name": "Charcoal", "ids": [a.0, b.0]})).unwrap();
    assert_eq!((brush_of(&s, a).as_deref(), brush_of(&s, b).as_deref()), (Some("Charcoal"), Some("Charcoal")));
    assert_eq!(undo_steps(&s), steps + 1, "a new stroke to paint is one undo step");
}

/// Applying the current brush again to a stroke with settings of its own clears them as one undo step.
#[test]
fn brush_apply_clears_object_options_as_one_undo_step() {
    let mut s = session();
    let a = line(&mut s);
    select(&mut s, &[a]);
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    s.execute("brush.objectOptions", &json!({"params": {"width": 50}})).unwrap();
    assert_eq!(own_options(&s, a), json!({"width": 50.0}));
    let steps = undo_steps(&s);
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(own_options(&s, a), json!({}), "applying the brush clears the stroke's own settings");
    assert_eq!(undo_steps(&s), steps + 1, "clearing the settings is one undo step");
}

/// A document whose brushes repeat a name opens with the later brush numbered: strokes of the name
/// keep the first brush, and renaming or deleting one brush leaves the other and its strokes alone.
#[test]
fn a_repeated_brush_name_is_numbered_when_the_document_opens() {
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
    let nib = |size: f64| Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(Calligraphic { size, ..Default::default() }) };
    let mut s = session();
    vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[nib(1.0), nib(2.0)]);
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "Nib", "ids": [a.0]})).unwrap();
    let saved = s.execute("document.serialize", &json!({})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "a.vectorcraft", "dataBase64": saved})).unwrap();
    let names = |o: &mut Session| -> Vec<String> {
        let list = o.execute("brush.list", &json!({})).unwrap();
        list["brushes"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names(&mut o), ["Nib", "Nib 2"]);
    assert_eq!(brush_of(&o, a).as_deref(), Some("Nib"));
    assert_eq!(o.execute("brush.get", &json!({"name": "Nib"})).unwrap()["size"], json!(1.0));
    assert_eq!(o.execute("brush.get", &json!({"name": "Nib 2"})).unwrap()["size"], json!(2.0));
    let b = rect(&mut o, 80.0, 10.0, 50.0, 50.0);
    o.execute("brush.apply", &json!({"name": "Nib 2", "ids": [b.0]})).unwrap();
    o.execute("brush.options", &json!({"name": "Nib", "newName": "Pen"})).unwrap();
    assert_eq!(names(&mut o), ["Pen", "Nib 2"]);
    assert_eq!((brush_of(&o, a).as_deref(), brush_of(&o, b).as_deref()), (Some("Pen"), Some("Nib 2")));
    o.execute("brush.delete", &json!({"name": "Nib 2"})).unwrap();
    assert_eq!(names(&mut o), ["Pen"]);
    assert_eq!((brush_of(&o, a).as_deref(), brush_of(&o, b)), (Some("Pen"), None));
}

/// `brush.move`, which the Brushes panel runs when a brush is dragged, reorders brushes among those of
/// their type in one undo step and refuses to move one into another type.
#[test]
fn brush_move_reorders_brushes_within_their_type() {
    let mut s = session();
    let names = |s: &mut Session, ty: &str| -> Vec<String> {
        let list = s.execute("brush.list", &json!({})).unwrap();
        let of_type = list["brushes"].as_array().unwrap().iter().filter(|b| ty.is_empty() || b["type"] == ty);
        of_type.map(|b| b["name"].as_str().unwrap().to_string()).collect()
    };
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = names(&mut s, "");
    assert_eq!(names(&mut s, "calligraphic"), ["3 pt. Round", "6 pt. Flat", "10 pt. Oval"]);
    let steps = undo(&s);
    // To index 0 of the calligraphic brushes: before the first; the other types stay where they are.
    let r = s.execute("brush.move", &json!({"name": "10 pt. Oval", "to": 0})).unwrap();
    assert_eq!(r["moved"], json!(1));
    assert_eq!(names(&mut s, "")[..3], ["10 pt. Oval", "3 pt. Round", "6 pt. Flat"]);
    assert_eq!(names(&mut s, "")[3..], before[3..]);
    assert_eq!(undo(&s), steps + 1);
    // Several go in the order given, as one step.
    s.execute("brush.move", &json!({"names": ["6 pt. Flat", "3 pt. Round"], "to": 0, "type": "calligraphic"})).unwrap();
    assert_eq!(names(&mut s, "calligraphic"), ["6 pt. Flat", "3 pt. Round", "10 pt. Oval"]);
    assert_eq!(undo(&s), steps + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut s, "calligraphic"), ["10 pt. Oval", "3 pt. Round", "6 pt. Flat"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut s, ""), before);
    // Into the scatter brushes, with a scatter brush, or with a `to` that isn't a whole number: an
    // error, and nothing moves.
    for (p, why) in [
        (json!({"name": "3 pt. Round", "type": "scatter"}), "brushes move only within their type"),
        (json!({"names": ["3 pt. Round", "Dots"], "to": 0}), "brushes move only within their type"),
        (json!({"name": "3 pt. Round", "to": "1"}), "`to` must be a number, not \"1\""),
        (json!({"name": "3 pt. Round", "to": 1.5}), "`to` must be a whole number"),
        (json!({"name": "Nope", "to": 0}), "no brush named `Nope`"),
    ] {
        let r = s.execute("brush.move", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == why), "{p}: {r:?}");
    }
    assert_eq!((names(&mut s, ""), undo(&s)), (before.clone(), steps));
    // A move that keeps the order records no step.
    s.execute("brush.move", &json!({"name": "3 pt. Round", "to": 0})).unwrap();
    assert_eq!((names(&mut s, ""), undo(&s)), (before.clone(), steps));
    // Without `to`, or past the last one: after the last brush of the type, even one listed after
    // brushes of other types.
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Quill"})).unwrap();
    s.execute("brush.move", &json!({"name": "3 pt. Round"})).unwrap();
    assert_eq!(names(&mut s, "calligraphic"), ["6 pt. Flat", "10 pt. Oval", "Quill", "3 pt. Round"]);
    assert_eq!(names(&mut s, "").last().map(String::as_str), Some("3 pt. Round"));
    s.execute("brush.move", &json!({"name": "6 pt. Flat", "to": 99})).unwrap();
    assert_eq!(names(&mut s, "calligraphic"), ["10 pt. Oval", "Quill", "3 pt. Round", "6 pt. Flat"]);
    s.execute("brush.move", &json!({"name": "Leaves", "to": 1})).unwrap();
    assert_eq!(names(&mut s, "scatter"), ["Dots", "Leaves", "Confetti"]);
}

/// New Brush, Duplicate Brush and Brush Options trim the name they are given, as the Brush Options
/// dialog does; the trimmed name is the one compared with the brushes there are, and a blank name
/// gives the name the command gives when there is none.
#[test]
fn new_duplicate_and_renamed_brushes_trim_their_names() {
    let mut s = session();
    let new = |s: &mut Session, name: &str| s.execute("brush.new", &json!({"type": "calligraphic", "name": name})).unwrap()["name"].clone();
    assert_eq!(new(&mut s, "  Nib \t"), "Nib");
    assert_eq!(new(&mut s, " Nib"), "Nib 2");
    assert_eq!(new(&mut s, " \t "), "New Calligraphic Brush");
    assert_eq!(s.execute("brush.duplicate", &json!({"name": "Nib", "newName": " Quill\t"})).unwrap()["name"], "Quill");
    assert_eq!(s.execute("brush.duplicate", &json!({"name": "Nib", "newName": "  "})).unwrap()["name"], "Nib copy");
    assert_eq!(s.execute("brush.options", &json!({"name": "Nib 2", "newName": " Pen "})).unwrap()["name"], "Pen");
    assert_eq!(s.execute("brush.options", &json!({"name": "Pen", "newName": " "})).unwrap()["name"], "Pen");
    let e = s.execute("brush.options", &json!({"name": "Pen", "newName": " Quill"})).unwrap_err().to_string();
    assert!(e.contains("a brush named `Quill` exists"), "{e}");
    // Duplicate Brush names the copy of a brush whose saved name has white space around it, as a
    // saved file can hold, from the trimmed name (" Old " gives "Old copy").
    let mut lib = vectorcraft_brush::library(&s.doc().unwrap().doc);
    lib.iter_mut().filter(|b| b.name == "Pen").for_each(|b| b.name = " Old ".into());
    vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &lib);
    assert_eq!(s.execute("brush.duplicate", &json!({"name": " Old "})).unwrap()["name"], "Old copy");
    let names: Vec<String> = vectorcraft_brush::library(&s.doc().unwrap().doc).into_iter().map(|b| b.name).collect();
    assert_eq!(names[names.len() - 6..], ["Nib", " Old ", "New Calligraphic Brush", "Quill", "Nib copy", "Old copy"]);
}

/// New Brush and Bristle Brush Options take a bristle brush name of at most 31 characters, counted
/// in Unicode characters (31 é's fit). A longer name that a document already holds is kept, and the
/// other brush types take a name of any length.
#[test]
fn bristle_brush_names_have_at_most_31_characters() {
    let mut s = session();
    let library = |s: &Session| vectorcraft_brush::library(&s.doc().unwrap().doc);
    let refused = |s: &mut Session, cmd: &str, p: Value| s.execute(cmd, &p).unwrap_err().to_string();
    let (long, fits) = ("b".repeat(32), "é".repeat(31));
    let e = refused(&mut s, "brush.new", json!({"type": "bristle", "name": long}));
    assert!(e.contains("a bristle brush name can have at most 31 characters: `bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb` has 32"), "{e}");
    assert!(!library(&s).iter().any(|b| b.name == long));
    assert_eq!(s.execute("brush.new", &json!({"type": "bristle", "name": fits})).unwrap()["name"], fits.as_str());
    // A taken name is numbered, and the numbered name is the one counted.
    let e = refused(&mut s, "brush.new", json!({"type": "bristle", "name": fits}));
    assert!(e.contains(&format!("`{fits} 2` has 33")), "{e}");
    let e = refused(&mut s, "brush.options", json!({"name": "Bristle Round", "newName": long}));
    assert!(e.contains("at most 31 characters"), "{e}");
    let short = "c".repeat(31);
    assert_eq!(s.execute("brush.options", &json!({"name": "Bristle Round", "newName": short})).unwrap()["name"], short.as_str());
    // Calligraphic brushes take a longer name.
    assert_eq!(s.execute("brush.new", &json!({"type": "calligraphic", "name": long})).unwrap()["name"], long.as_str());
    let longer = format!("{long}x");
    assert_eq!(s.execute("brush.options", &json!({"name": long, "newName": longer})).unwrap()["name"], longer.as_str());
    // Bristle brushes that already have longer names, one of them with white space around it, as a
    // saved file can hold.
    let (old, spaced) = ("d".repeat(40), format!(" {} ", "e".repeat(40)));
    let mut lib = library(&s);
    lib.iter_mut().filter(|b| b.name == short).for_each(|b| b.name = old.clone());
    lib.iter_mut().filter(|b| b.name == fits).for_each(|b| b.name = spaced.clone());
    vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &lib);
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": old, "ids": [l.0]})).unwrap();
    // Brush Options without a new name, with the same name, or with the name only trimmed keep them.
    s.execute("brush.options", &json!({"name": old, "params": {"size": 9}})).unwrap();
    assert_eq!(s.execute("brush.options", &json!({"name": old, "newName": old, "params": {"density": 20}})).unwrap()["name"], old.as_str());
    assert_eq!(s.execute("brush.options", &json!({"name": spaced, "newName": spaced})).unwrap()["name"], spaced.trim());
    assert_eq!(s.execute("brush.get", &json!({"name": old})).unwrap()["size"], json!(9.0));
    assert_eq!(s.execute("brush.duplicate", &json!({"name": old})).unwrap()["name"], format!("{old} copy"));
    // Saved and opened again, the brush and the stroke painted with it keep the name.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert!(vectorcraft_brush::find(&back, &old).is_some_and(|b| b.kind.type_id() == "bristle"));
    assert_eq!(back.node(l).unwrap().appearance.stroke().unwrap().brush.as_deref(), Some(old.as_str()));
    let mut s2 = Session::new();
    s2.add_document(back, None);
    assert_eq!(s2.execute("brush.options", &json!({"name": old, "params": {"size": 4}})).unwrap()["name"], old.as_str());
}

/// The Brushes panel's multi-selection: `names` deletes or duplicates several brushes in one undo
/// step, and an unknown name changes nothing.
#[test]
fn brushes_delete_and_duplicate_by_names() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
    let b = rect(&mut s, 100.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "6 pt. Flat"})).unwrap();
    let names = |s: &mut Session| -> Vec<String> {
        let list = s.execute("brush.list", &json!({})).unwrap();
        list["brushes"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap().to_string()).collect()
    };
    let before = names(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    // Copies of both, after the last brush.
    let d = s.execute("brush.duplicate", &json!({"names": ["3 pt. Round", "6 pt. Flat"]})).unwrap();
    assert_eq!(d["names"], json!(["3 pt. Round copy", "6 pt. Flat copy"]));
    assert_eq!(names(&mut s)[before.len()..], ["3 pt. Round copy", "6 pt. Flat copy"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut s), before);
    // A name that isn't a brush: an error, and nothing is deleted.
    assert!(s.execute("brush.delete", &json!({"names": ["3 pt. Round", "Nope"]})).is_err());
    assert!(s.execute("brush.duplicate", &json!({"names": ["3 pt. Round", "Nope"]})).is_err());
    assert_eq!((names(&mut s), brush_of(&s, a).as_deref()), (before.clone(), Some("3 pt. Round")));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Both go in one step; the strokes that used them become plain strokes.
    s.execute("brush.delete", &json!({"names": ["3 pt. Round", "6 pt. Flat"]})).unwrap();
    assert_eq!((brush_of(&s, a), brush_of(&s, b)), (None, None));
    assert!(!names(&mut s).iter().any(|n| n == "3 pt. Round" || n == "6 pt. Flat"));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((names(&mut s), brush_of(&s, b).as_deref()), (before, Some("6 pt. Flat")));
}

fn unused(s: &mut Session) -> Vec<String> {
    serde_json::from_value(s.execute("brush.unused", &json!({})).unwrap()["names"].clone()).unwrap()
}

/// Select All Unused: `brush.unused` lists the brushes no stroke paints with, in library order,
/// without an undo step.
#[test]
fn brush_unused_lists_the_brushes_no_stroke_paints_with() {
    let mut s = session();
    let mut lib = vectorcraft_brush::library(&s.doc().unwrap().doc);
    lib.retain(|b| ["3 pt. Round", "6 pt. Flat", "Charcoal"].contains(&b.name.as_str()));
    vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &lib);
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    s.execute("brush.apply", &json!({"name": "6 pt. Flat"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(unused(&mut s), ["3 pt. Round", "Charcoal"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("brush.remove", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(unused(&mut s), ["3 pt. Round", "6 pt. Flat", "Charcoal"]);
}

#[test]
fn brush_unused_counts_strokes_on_a_type_path() {
    let mut s = session();
    let path = s.execute("path.create", &json!({"d": "M20 160 L180 160"})).unwrap()["id"].clone();
    let text = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Ink", "at": [80, 160]})).unwrap()["id"].clone();
    s.execute("select.typePath", &json!({"ids": [text]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    assert!(unused(&mut s).iter().any(|name| name == "3 pt. Round"));
    s.execute("stroke.setAdvanced", &json!({"brush": "3 pt. Round"})).unwrap();
    assert!(!unused(&mut s).iter().any(|name| name == "3 pt. Round"));
}

#[test]
fn renaming_and_deleting_a_brush_updates_type_path_strokes() {
    let mut s = session();
    let text = s.execute("text.create", &json!({"x": 20, "y": 20, "area": {"width": 160, "height": 120}, "text": "Ink"})).unwrap()["id"].clone();
    s.execute("select.typePath", &json!({"ids": [text]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.setAdvanced", &json!({"brush": "3 pt. Round"})).unwrap();
    let path_brush = |s: &Session| {
        let node = s.doc().unwrap().doc.node(NodeId(text.as_u64().unwrap())).unwrap();
        let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!("expected area type") };
        t.type_path_appearance().unwrap().stroke().unwrap().brush.clone()
    };
    s.execute("brush.options", &json!({"name": "3 pt. Round", "newName": "Round Nib"})).unwrap();
    assert_eq!(path_brush(&s).as_deref(), Some("Round Nib"));
    s.execute("brush.delete", &json!({"name": "Round Nib"})).unwrap();
    assert_eq!(path_brush(&s), None);
}

/// The stroke a Shaper group's edit gives an edge that no visible piece shows counts as a use of its
/// brush, and renaming or deleting the brush changes it there.
#[test]
fn a_shaper_edit_of_a_hidden_edge_follows_its_brush() {
    let mut s = session();
    let square = rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    rect(&mut s, 70.0, 20.0, 100.0, 100.0);
    let mut look = (*node(&s, square).appearance).clone();
    let points = json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]});
    let group = NodeId(s.execute("shaper.scribble", &points).unwrap()["id"].as_u64().unwrap());
    assert!(unused(&mut s).iter().any(|name| name == "3 pt. Round"));
    look.items.iter_mut().for_each(|it| {
        if let vectorcraft_doc::AppearanceItem::Stroke(stroke) = it {
            stroke.brush = Some("3 pt. Round".into());
        }
    });
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap();
    n.extras_mut().shaper.as_mut().unwrap().edges.push(vectorcraft_doc::shaper::EdgeEdit {
        source: 0,
        sides: [vec![], vec![]],
        anchor: craft_geom::Point::new(0.5, 0.5),
        erase: false,
        paint: Some(look),
    });
    let edge_brush = |s: &Session| {
        let n = node(s, group);
        let look = n.extras().shaper.as_ref().unwrap().edges.last().unwrap().paint.clone().unwrap();
        look.stroke().unwrap().brush.clone()
    };
    assert!(!unused(&mut s).iter().any(|name| name == "3 pt. Round"));
    s.execute("brush.options", &json!({"name": "3 pt. Round", "newName": "Round Nib"})).unwrap();
    assert_eq!(edge_brush(&s).as_deref(), Some("Round Nib"));
    s.execute("brush.delete", &json!({"name": "Round Nib"})).unwrap();
    assert_eq!(edge_brush(&s), None);
}

/// The look an edge of a Shaper group had before another brush was applied to it or it was erased, and
/// a stroke in the look of a face, which draws none, are not uses of their brushes.
#[test]
fn a_shaper_look_that_never_draws_does_not_use_its_brush() {
    use vectorcraft_doc::shaper::{EdgeEdit, FaceEdit, FaceSelector, STROKE_PREFIX};
    let mut s = session();
    let square = rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    rect(&mut s, 70.0, 20.0, 100.0, 100.0);
    let mut look = (*node(&s, square).appearance).clone();
    let points = json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]});
    let group = NodeId(s.execute("shaper.scribble", &points).unwrap()["id"].as_u64().unwrap());
    let strokes = |s: &Session| -> Vec<u64> {
        let n = node(s, group);
        n.children().unwrap().iter().filter(|c| c.name.as_deref().is_some_and(|name| name.starts_with(STROKE_PREFIX))).map(|c| c.id.0).collect()
    };
    let is_unused = |s: &mut Session, brush: &str| unused(s).iter().any(|name| name == brush);
    let ids = strokes(&s);
    s.execute("brush.apply", &json!({"name": "3 pt. Round", "ids": ids})).unwrap();
    assert!(!is_unused(&mut s, "3 pt. Round"));
    let ids = strokes(&s);
    s.execute("brush.apply", &json!({"name": "6 pt. Flat", "ids": ids})).unwrap();
    assert!(!is_unused(&mut s, "6 pt. Flat"));
    assert!(is_unused(&mut s, "3 pt. Round"), "the edge shows its later look");

    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let anchor = craft_geom::Point::new(0.5, 0.5);
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(group).unwrap();
    let spec = n.extras_if_any().unwrap().shaper.as_mut().unwrap();
    spec.faces.push(FaceEdit {
        selector: FaceSelector { sources: vec![], anchor },
        erase: false,
        erase_edges: false,
        paint_source: None,
        merge: None,
        paint: Some(look.clone()),
    });
    let painted = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor, erase: false, paint: Some(look) };
    spec.edges.push(painted.clone());
    spec.edges.push(EdgeEdit { erase: true, paint: None, ..painted });
    assert!(is_unused(&mut s, "3 pt. Round"), "a face draws no stroke, and the edge was erased later");

    // Renaming and deleting the brush still change these looks.
    let looks_with = |s: &Session, brush: &str| {
        let n = node(s, group);
        let spec = n.extras().shaper.as_deref().unwrap();
        spec.looks().filter(|look| look.stroke().is_some_and(|stroke| stroke.brush.as_deref() == Some(brush))).count()
    };
    assert_eq!(looks_with(&s, "3 pt. Round"), 2);
    s.execute("brush.options", &json!({"name": "3 pt. Round", "newName": "Round Nib"})).unwrap();
    assert_eq!((looks_with(&s, "3 pt. Round"), looks_with(&s, "Round Nib")), (0, 2));
    s.execute("brush.delete", &json!({"name": "Round Nib"})).unwrap();
    assert_eq!(looks_with(&s, "Round Nib"), 0);
}

/// An edge painted or erased again after its source moved, which gives it another anchor, no longer
/// uses the brush it had.
#[test]
fn a_shaper_edge_edited_again_after_its_source_moved_drops_its_old_brush() {
    use vectorcraft_doc::shaper::STROKE_PREFIX;
    let mut s = session();
    s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    let line = s.execute("shape.line", &json!({"x1": 50, "y1": 150, "x2": 250, "y2": 150})).unwrap()["id"].clone();
    let scribble = |s: &mut Session, points: Value| {
        let made = s.execute("shaper.scribble", &json!({"points": points})).unwrap();
        assert!(made["strokes"].as_u64().unwrap() > 0, "{made}");
        NodeId(made["id"].as_u64().unwrap())
    };
    let brush_strokes = |s: &mut Session, group: NodeId, brush: &str| {
        let n = node(s, group);
        let shown = n.children().unwrap().iter().filter(|c| c.name.as_deref().is_some_and(|name| name.starts_with(STROKE_PREFIX)));
        let ids: Vec<u64> = shown.map(|c| c.id.0).collect();
        s.execute("brush.apply", &json!({"name": brush, "ids": ids})).unwrap();
    };
    // Slides the line along itself, so that the circle cuts it at other places.
    let slide = |s: &mut Session| {
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 10, 0], "ids": [line]})).unwrap();
    };
    let group = scribble(&mut s, json!([[60, 140], [70, 160], [80, 140], [90, 160]]));
    brush_strokes(&mut s, group, "3 pt. Round");
    assert!(!unused(&mut s).iter().any(|name| name == "3 pt. Round"));
    slide(&mut s);
    brush_strokes(&mut s, group, "6 pt. Flat");
    assert!(unused(&mut s).iter().any(|name| name == "3 pt. Round"), "the edges were painted again");

    // Erase the line's right end, then paint the strokes left: no edge keeps the second brush.
    slide(&mut s);
    let group = scribble(&mut s, json!([[210, 140], [220, 160], [230, 140], [240, 160]]));
    brush_strokes(&mut s, group, "3 pt. Round");
    assert!(unused(&mut s).iter().any(|name| name == "6 pt. Flat"), "the right end was erased and the rest painted again");
}

/// A stroke in the tile that pattern editing's Cancel puts back counts as a use, as `brush.delete`
/// clears it there.
#[test]
fn brush_unused_counts_pattern_edit_originals() {
    let mut s = session();
    let id = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("brush.apply", &json!({"name": "6 pt. Flat", "ids": [id.0]})).unwrap();
    let name = s.execute("object.pattern.make", &json!({"ids": [id.0], "edit": false})).unwrap()["name"].clone();
    s.execute("brush.remove", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.pattern.edit", &json!({ "name": name })).unwrap();
    // The tile's copies in the editing layer are selected; only the tile kept for Cancel paints with the brush.
    s.execute("brush.remove", &json!({})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let original = d.pattern_edit.as_ref().and_then(|pe| pe.original.as_ref()).expect("pattern edit original");
    assert_eq!(original.art.first().and_then(|n| n.appearance.stroke()).and_then(|k| k.brush.as_deref()), Some("6 pt. Flat"));
    for pattern in &mut d.patterns {
        for art in &mut pattern.art {
            if let Some(stroke) = std::sync::Arc::make_mut(art).appearance.stroke_mut() {
                stroke.brush = None;
            }
        }
    }
    assert!(!unused(&mut s).contains(&"6 pt. Flat".to_string()));
}

/// A brush counts as used when a stroke paints with it in an opacity mask, a symbol, a graph
/// design, a pattern tile, a graphic style, or the art of a brush that is used. The art of a brush
/// that is not used, its own strokes included, does not count.
#[test]
fn brush_unused_counts_strokes_in_masks_symbols_designs_patterns_styles_and_used_brush_art() {
    let mut s = session();
    // Makes a rectangle painted with `brush` and leaves it selected; the test clears it once it
    // has been used.
    let brushed = |s: &mut Session, brush: &str| {
        let id = rect(s, 10.0, 10.0, 40.0, 20.0);
        s.execute("brush.apply", &json!({"name": brush, "ids": [id.0]})).unwrap();
        id
    };
    let clear = |s: &mut Session, id: NodeId| {
        s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    };
    brushed(&mut s, "Charcoal");
    let sym = s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
    clear(&mut s, NodeId(sym["id"].as_u64().unwrap()));
    let id2 = brushed(&mut s, "Dots");
    s.execute("graph.design", &json!({"new": "Bar"})).unwrap();
    clear(&mut s, id2);
    let id3 = brushed(&mut s, "Arrow");
    s.execute("object.pattern.make", &json!({"edit": false})).unwrap();
    if s.doc().unwrap().doc.node(id3).is_some() {
        clear(&mut s, id3);
    }
    let id4 = brushed(&mut s, "Chain");
    s.execute("graphicStyle.new", &json!({"name": "Linked", "id": id4.0})).unwrap();
    clear(&mut s, id4);
    let masked = rect(&mut s, 100.0, 100.0, 60.0, 60.0);
    let mask = brushed(&mut s, "6 pt. Flat");
    select(&mut s, &[masked, mask]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    // "Holder" is used, and its art paints with "10 pt. Oval"; "Idle" is not, and its art paints
    // with "Bristle Round". "Loop" paints its own art with itself and is not used anywhere else.
    let id5 = brushed(&mut s, "10 pt. Oval");
    s.execute("brush.new", &json!({"type": "art", "name": "Holder"})).unwrap();
    clear(&mut s, id5);
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Holder", "ids": [l.0]})).unwrap();
    let id6 = brushed(&mut s, "Bristle Round");
    s.execute("brush.new", &json!({"type": "art", "name": "Idle"})).unwrap();
    clear(&mut s, id6);
    let id7 = rect(&mut s, 10.0, 10.0, 40.0, 20.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Loop"})).unwrap();
    s.execute("brush.apply", &json!({"name": "Loop", "ids": [id7.0]})).unwrap();
    let art = serde_json::to_value(node(&s, id7)).unwrap();
    s.execute("brush.options", &json!({"name": "Loop", "params": {"art": art}})).unwrap();
    clear(&mut s, id7);
    let left = unused(&mut s);
    for used in ["Charcoal", "Dots", "Arrow", "Chain", "6 pt. Flat", "Holder", "10 pt. Oval"] {
        assert!(!left.iter().any(|n| n == used), "{used} in {left:?}");
    }
    for name in ["Idle", "Bristle Round", "Loop", "3 pt. Round"] {
        assert!(left.iter().any(|n| n == name), "{name} not in {left:?}");
    }
}

#[test]
fn expand_brush_replaces_path_with_art_group() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("brush.apply", &json!({"name": "10 pt. Oval"})).unwrap();
    let r = s.execute("object.expandBrush", &json!({})).unwrap();
    let g = NodeId(r["ids"][0].as_u64().unwrap());
    assert!(s.doc().unwrap().doc.node(a).is_none());
    let gn = node(&s, g);
    assert!(matches!(gn.kind, NodeKind::Group { .. }));
    // White fill kept + the black nib outline.
    assert_eq!(gn.children().unwrap().len(), 2);
    let b = bounds(&s, g);
    assert!(b.width() > 104.0 && b.width() < 112.0, "{b:?}");
    assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
    assert!(s.execute("object.expandBrush", &json!({})).is_err(), "nothing brushed left");
}

#[test]
fn brush_freehand_paints_with_a_brush_in_one_step() {
    let mut s = session();
    let n = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Paintbrush").unwrap();
    s.preview("brush.freehand", &json!({"points": [[10, 10], [60, 40], [120, 10]], "style": "brush", "brush": "Charcoal"})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), n + 1);
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(brush_of(&s, id).as_deref(), Some("Charcoal"));
}

/// `brush.freehand` refuses a `brush` that is not a string or names no brush in the document,
/// and a `style` other than "pencil" or "brush", before it draws: the document, the selection
/// and the undo history stay as they were; so is a null `brush`. A `brush` left out draws the plain
/// path.
#[test]
fn brush_freehand_refuses_a_brush_or_style_it_cannot_use() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a]);
    let points = json!([[10, 10], [60, 40], [120, 10]]);
    for (extra, words) in [
        (json!({"brush": "Nope"}), "no brush named `Nope`"),
        (json!({"brush": ""}), "no brush named ``"),
        (json!({"brush": 5}), "`brush` must be a string"),
        (json!({"brush": {"name": "Charcoal"}}), "`brush` must be a string"),
        (json!({"brush": true}), "`brush` must be a string"),
        (json!({"brush": null}), "`brush` must be a string"),
        (json!({"brush": "Charcoal", "style": "marker"}), "`style` must be \"pencil\" or \"brush\", not \"marker\""),
        (json!({"brush": "Charcoal", "style": 1}), "`style` must be \"pencil\" or \"brush\", not 1"),
    ] {
        let mut p = extra.clone();
        p["points"] = points.clone();
        let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("brush.freehand", &p).expect_err(&format!("{extra} is refused"));
        assert!(e.to_string().contains(words), "{extra}: {e}");
        assert!(*s.doc().unwrap().doc == *before, "{extra} leaves the document");
        assert_eq!(s.doc().unwrap().selection.objects, [a], "{extra} leaves the selection");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{extra} records no undo step");
    }
    for extra in [json!({}), json!({"style": null})] {
        let mut p = extra.clone();
        p["points"] = points.clone();
        let id = NodeId(s.execute("brush.freehand", &p).unwrap()["id"].as_u64().unwrap());
        assert_eq!(brush_of(&s, id), None, "{extra} draws the plain path");
    }
    for style in ["pencil", "brush"] {
        let r = s.execute("brush.freehand", &json!({"points": points, "style": style, "brush": "Charcoal"})).unwrap();
        assert!(r["id"].is_u64(), "{style}: {r}");
    }
}

/// A `brush.freehand` call outside an interaction draws the path and paints it with the brush in
/// one undo step: one Undo removes the path and gives back the earlier selection, and one Redo
/// brings back the brushed path. Continuing a path with a brush is one step too.
#[test]
fn brush_freehand_direct_call_has_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a]);
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("brush.freehand", &json!({"points": [[10, 10], [60, 40], [120, 10]], "style": "brush", "brush": "Charcoal"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert_eq!(brush_of(&s, id).as_deref(), Some("Charcoal"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*s.doc().unwrap().doc == *before, "one Undo removes the brushed path");
    assert_eq!(selected(&s), [a], "Undo gives back the earlier selection");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(brush_of(&s, id).as_deref(), Some("Charcoal"), "Redo brings back the brush");
    assert_eq!(selected(&s), [id]);

    let undo = s.doc().unwrap().history.undo.len();
    let p = json!({"points": [[120, 10], [160, 60], [200, 10]], "extend": {"id": id.0, "end": "end"}, "brush": "Dots"});
    assert_eq!(s.execute("brush.freehand", &p).unwrap()["id"], json!(id.0));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "continuing is one undo step");
    assert_eq!(brush_of(&s, id).as_deref(), Some("Dots"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(brush_of(&s, id).as_deref(), Some("Charcoal"), "one Undo takes back the stroke and its brush");

    let undo = s.doc().unwrap().history.undo.len();
    s.execute("brush.freehand", &json!({"points": [[10, 100], [60, 140], [120, 100]], "style": "pencil", "brush": "Charcoal"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Paintbrush"), "a stroke with a brush is a Paintbrush step");
}

/// A `brush.freehand` call that continues a path by one point changes only the path's brush, and
/// applies `keepSelected` as a longer continuation does: off, the path is deselected while the
/// rest of the selection stays; on, the path is selected. A call that leaves the brush as it is
/// changes neither the selection nor the undo history.
#[test]
fn brush_freehand_continued_by_one_point_follows_keep_selected() {
    let mut s = session();
    let r = s.execute("brush.freehand", &json!({"points": [[10, 10], [60, 40], [120, 10]], "style": "brush", "brush": "Charcoal"})).unwrap();
    let p = NodeId(r["id"].as_u64().unwrap());
    let a = rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    let extend = json!({"id": p.0, "end": "end"});

    select(&mut s, &[p, a]);
    let off = json!({"points": [[120, 10]], "extend": extend, "brush": "Dots", "keepSelected": false});
    assert_eq!(s.execute("brush.freehand", &off).unwrap()["id"], json!(p.0));
    assert_eq!(brush_of(&s, p).as_deref(), Some("Dots"));
    assert_eq!(selected(&s), [a], "Keep selected off: the path is deselected and the rest stays");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(brush_of(&s, p).as_deref(), Some("Charcoal"), "one Undo takes back the brush");
    assert_eq!(selected(&s), [p, a], "Undo gives back the earlier selection");

    select(&mut s, &[a]);
    let on = json!({"points": [[120, 10]], "extend": extend, "brush": "Dots"});
    s.execute("brush.freehand", &on).unwrap();
    assert_eq!(brush_of(&s, p).as_deref(), Some("Dots"));
    assert_eq!(selected(&s), [p], "Keep selected on: the continued path is selected");

    select(&mut s, &[a]);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("brush.freehand", &on).unwrap();
    assert_eq!(selected(&s), [a], "the same brush again: the selection stays");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "the same brush again: no undo step");
}

/// A `brush.freehand` call that continues a path by one point with a bad `connect` is refused
/// before the path's brush changes: the brush, the selection and the undo history stay as they were.
#[test]
fn brush_freehand_continued_by_one_point_refuses_a_bad_connect() {
    let mut s = session();
    let r = s.execute("brush.freehand", &json!({"points": [[10, 10], [60, 40], [120, 10]], "style": "brush", "brush": "Charcoal"})).unwrap();
    let p = NodeId(r["id"].as_u64().unwrap());
    let art = rect(&mut s, 300.0, 300.0, 10.0, 10.0);
    let clip = NodeId(s.execute("path.create", &json!({"d": "M290 290 L320 290 L320 320"})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[art, clip]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let a = rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    select(&mut s, &[a]);
    let undo = undo_steps(&s);
    let one = json!({"points": [[120, 10]], "extend": {"id": p.0, "end": "end"}, "brush": "Dots"});
    for connect in [
        json!({"id": p.0, "end": "end"}),
        json!({"id": a.0, "end": "middle"}),
        json!({"end": "end"}),
        json!({"id": 999_999, "end": "end"}),
        json!({"id": clip.0, "end": "start"}),
    ] {
        let mut params = one.clone();
        params["connect"] = connect;
        assert!(s.execute("brush.freehand", &params).is_err(), "{params}");
        assert_eq!(brush_of(&s, p).as_deref(), Some("Charcoal"), "{params}: the brush stays");
        assert_eq!(selected(&s), [a], "{params}: the selection stays");
        assert_eq!(undo_steps(&s), undo, "{params}: no undo step");
    }
}

/// `brush.freehand` refuses a brush for a path with no stroke (a continued path, a redrawn one
/// and a new filled pencil path while the stroke is None) instead of reporting it painted: the
/// document, the selection and the undo history stay as they were. Without a brush the path is
/// drawn as `path.freehand` draws it.
#[test]
fn brush_freehand_refuses_a_brush_on_a_path_without_a_stroke() {
    let mut s = session();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let drawn = json!([[10, 10], [60, 20], [90, 80], [20, 90]]);
    let p = NodeId(s.execute("path.freehand", &json!({"points": drawn, "fill": true})).unwrap()["id"].as_u64().unwrap());
    assert!(node(&s, p).appearance.stroke_paint().is_none(), "the path has no stroke");
    // The redraw below replaces a section of the path rather than drawing a new one.
    let redraw = json!({"points": [[10, 10], [40, 30], [60, 20]], "redraw": {"id": p.0}});
    assert_eq!(s.execute("path.freehand", &redraw).unwrap()["id"], json!(p.0));
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[p]);
    let extend = json!({"id": p.0, "end": "end"});
    for (what, mut params) in [
        ("continued", json!({"points": [[20, 90], [0, 120], [-10, 150]], "extend": extend})),
        ("continued by one point", json!({"points": [[20, 90]], "extend": extend})),
        ("redrawn", redraw.clone()),
        ("new filled pencil", json!({"points": [[100, 100], [150, 120], [180, 180]], "style": "pencil", "fill": true})),
    ] {
        params["brush"] = json!("Charcoal");
        let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("brush.freehand", &params).expect_err(&format!("{what}: refused"));
        assert_eq!(e.to_string(), "invalid parameters for `brush.freehand`: cannot apply brush `Charcoal`: path has no stroke", "{what}");
        assert!(*s.doc().unwrap().doc == *before, "{what}: the document stays");
        assert_eq!(selected(&s), [p], "{what}: the selection stays");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{what}: no undo step");
    }
    let r = s.execute("brush.freehand", &json!({"points": [[20, 90], [0, 120], [-10, 150]], "extend": extend})).unwrap();
    assert_eq!(r["id"], json!(p.0));
    assert_eq!(brush_of(&s, p), None, "without a brush the path is continued as it is");
}

/// The Paintbrush skips a brush deleted after it was chosen: a deleted tool brush gives way to
/// the document's current brush, and with neither the stroke is drawn without a brush.
#[test]
fn paintbrush_tool_skips_a_deleted_brush() {
    let mut s = session();
    s.execute("brush.setCurrent", &json!({"name": "Arrow"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    s.set_tool_option("brush", &json!("Dots"));
    s.execute("brush.delete", &json!({"name": "Dots"})).unwrap();
    let stroke = |s: &mut Session, y: f64| {
        for (k, x) in [(PointerKind::Down, 10.0), (PointerKind::Drag, 50.0), (PointerKind::Drag, 90.0), (PointerKind::Up, 130.0)] {
            s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
        }
        s.doc().unwrap().selection.objects[0]
    };
    let id = stroke(&mut s, 10.0);
    assert_eq!(brush_of(&s, id).as_deref(), Some("Arrow"));
    s.execute("brush.delete", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("currentBrush"), None);
    let id = stroke(&mut s, 110.0);
    assert_eq!(brush_of(&s, id), None);
}

#[test]
fn paintbrush_tool_uses_the_current_brush() {
    let mut s = session();
    s.execute("brush.setCurrent", &json!({"name": "Arrow"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    for (k, x, y) in
        [(PointerKind::Down, 10.0, 10.0), (PointerKind::Drag, 50.0, 30.0), (PointerKind::Drag, 90.0, 20.0), (PointerKind::Up, 130.0, 10.0)]
    {
        s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(brush_of(&s, id).as_deref(), Some("Arrow"));
    // A tool option overrides the document's current brush.
    s.set_tool_option("brush", &json!("Dots"));
    for (k, x, y) in [(PointerKind::Down, 10.0, 110.0), (PointerKind::Drag, 50.0, 130.0), (PointerKind::Up, 130.0, 110.0)] {
        s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(brush_of(&s, id).as_deref(), Some("Dots"));
    assert!(s.execute("brush.setCurrent", &json!({"name": "Nope"})).is_err());
}

/// The current brush and symbol are not undo steps, so undo and redo of other steps leave them as
/// they are. With nothing else changed outside the history, undo back to the saved document leaves
/// it saved.
#[test]
fn undo_and_redo_keep_the_current_brush_and_symbol() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    s.execute("symbol.new", &json!({"name": "A"})).unwrap();
    rect(&mut s, 40.0, 10.0, 20.0, 20.0);
    s.execute("symbol.new", &json!({"name": "B"})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    rect(&mut s, 70.0, 10.0, 20.0, 20.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty(), "back at the saved document");
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "Arrow"})).unwrap();
    s.execute("symbol.setCurrent", &json!({"name": "A"})).unwrap();
    let current = |s: &mut Session| {
        let brush = s.execute("brush.list", &json!({})).unwrap()["current"].clone();
        (brush, s.execute("symbol.list", &json!({})).unwrap()["current"].clone())
    };
    let want = (json!("Arrow"), json!("A"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(current(&mut s), want);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(current(&mut s), want);
    // A symbol made current between undoing and redoing its deletion is not kept as current.
    s.execute("symbol.delete", &json!({"name": "B"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.setCurrent", &json!({"name": "B"})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("currentSymbol"), Some(&json!("A")));
}

/// A Size: Pressure variant of "3 pt. Round" (3 ± 3 pt).
fn pressure_round(s: &mut Session) {
    let params = json!({"variation": [0, 0, 3], "modes": ["fixed", "fixed", "pressure"]});
    s.execute("brush.options", &json!({"name": "3 pt. Round", "params": params})).unwrap();
}

fn pressure_of(s: &Session, id: NodeId) -> Option<vectorcraft_doc::PressureProfile> {
    node(s, id).appearance.stroke().and_then(|st| st.pressure.clone())
}

/// #852: the Paintbrush records the pen pressure on the stroke, the brush draws it, and it lasts
/// through saving and every export; a mouse stroke records none.
#[test]
fn paintbrush_records_pen_pressure_on_the_stroke() {
    let mut s = session();
    pressure_round(&mut s);
    s.execute("brush.setCurrent", &json!({"name": "3 pt. Round"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    let strokes = |s: &mut Session, y: f64, pressure: [f32; 4]| {
        let kinds = [PointerKind::Down, PointerKind::Drag, PointerKind::Drag, PointerKind::Up];
        for ((k, x), p) in kinds.into_iter().zip([20.0, 120.0, 220.0, 320.0]).zip(pressure) {
            s.pointer(&PointerEvent { pressure: p, ..PointerEvent::new(k, x, y) }, v).unwrap();
        }
        let id = s.doc().unwrap().selection.objects[0];
        // Deselected, so the next stroke starts a path of its own.
        select(s, &[]);
        id
    };
    let pen = strokes(&mut s, 60.0, [0.0, 0.4, 0.8, 1.0]);
    let p = pressure_of(&s, pen).expect("pressure recorded");
    assert!(p.at(0.0) < 0.05 && p.at(1.0) > 0.95 && (p.at(0.5) - 0.6).abs() < 0.05, "{p:?}");
    let mouse = strokes(&mut s, 200.0, [1.0; 4]);
    assert_eq!(pressure_of(&s, mouse), None, "a mouse presses fully: nothing to record");
    // Drawn: thin where the pen pressed lightly, 6 pt where it pressed fully.
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let art = |d: &Document, id: NodeId| vectorcraft_brush::node_pieces(d, d.node(id).unwrap()).unwrap();
    let heavy_end = vectorcraft_brush::pieces_bounds(&art(&doc, pen)).unwrap();
    assert!((heavy_end.height() - 6.0).abs() < 0.3, "{heavy_end:?}");
    let even = vectorcraft_brush::pieces_bounds(&art(&doc, mouse)).unwrap();
    assert!((even.height() - 3.0).abs() < 0.1, "no pressure draws the size itself: {even:?}");
    // Saved and reopened as it was.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(pen).unwrap().appearance.stroke().unwrap().pressure, Some(p));
    // SVG and PDF draw the brush through the same stroke code: without the pressure they differ.
    let mut flat = doc.clone();
    flat.node_mut(pen).unwrap().appearance.stroke_mut().unwrap().pressure = None;
    assert_ne!(vectorcraft_svg::export(&doc, &Default::default()), vectorcraft_svg::export(&flat, &Default::default()));
    let pdf = |d: &Document| {
        vectorcraft_pdf::export(d, &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() }).unwrap()
    };
    assert_ne!(pdf(&doc), pdf(&flat));
}

/// Continuing a pressure stroke keeps its pressure where it was and adds the new stroke's after it.
#[test]
fn continuing_a_stroke_joins_its_pressure() {
    let mut s = session();
    let r = s.execute("path.freehand", &json!({"points": [[0, 50, 0], [100, 50, 1]], "style": "brush"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("path.freehand", &json!({"points": [[100, 50, 1], [200, 50, 0]], "style": "brush", "extend": {"id": id.0, "end": "end"}})).unwrap();
    let p = pressure_of(&s, id).unwrap();
    assert!(p.at(0.0) < 0.05 && (p.at(0.5) - 1.0).abs() < 0.05 && p.at(1.0) < 0.05, "{p:?}");
    // Continued at its start: the new stroke comes first, running backwards from where it joined.
    let r = s.execute("path.freehand", &json!({"points": [[0, 150], [100, 150]], "style": "brush"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("path.freehand", &json!({"points": [[0, 150, 1], [-100, 150, 0]], "style": "brush", "extend": {"id": id.0, "end": "start"}})).unwrap();
    let p = pressure_of(&s, id).unwrap();
    assert!(p.at(0.0) < 0.05 && (p.at(0.5) - 1.0).abs() < 0.05, "{p:?}");
    assert_eq!(p.at(1.0), vectorcraft_doc::PressureProfile::MID, "the old part had no pressure");
}

/// The pen's tilt, bearing and barrel rotation recorded on the stroke `id`.
fn pose_of(s: &Session, id: NodeId) -> (Option<PressureProfile>, Option<AngleProfile>, Option<AngleProfile>) {
    let st = node(s, id).appearance.stroke().cloned().unwrap();
    (st.tilt, st.bearing, st.rotation)
}

/// #764: `path.freehand` points carry the pen's tilt and barrel rotation; the stroke keeps how far
/// the pen leaned (0 upright to 1 flat), which way (counter-clockwise on the page) and how far its
/// barrel turned (counter-clockwise), and a continued stroke joins them.
#[test]
fn freehand_points_record_the_pens_tilt_bearing_and_rotation() {
    let mut s = session();
    let draw = |s: &mut Session, points: Value| {
        NodeId(s.execute("path.freehand", &json!({"points": points, "style": "brush"})).unwrap()["id"].as_u64().unwrap())
    };
    // Leaning 30° to the right, the barrel turned 90° clockwise.
    let id = draw(&mut s, json!([[0, 50, 0.5, 30, 0, 90], [100, 50, 0.5, 30, 0, 90]]));
    let (tilt, bearing, rotation) = pose_of(&s, id);
    assert!((tilt.unwrap().at(0.5) - 1.0 / 3.0).abs() < 1e-3);
    assert!(bearing.unwrap().at(0.5).abs() < 1e-6);
    assert!((rotation.unwrap().at(0.5) + 90.0).abs() < 1e-6, "counter-clockwise");
    // Leaning down the page (towards the user) is −90°; no rotation axis, no rotation.
    let id = draw(&mut s, json!([[0, 150, 0.5, 0, 30, null], {"x": 100, "y": 150, "pressure": 0.5, "tiltY": 30}]));
    let (_, bearing, rotation) = pose_of(&s, id);
    assert!((bearing.unwrap().at(0.5) + 90.0).abs() < 1e-6);
    assert_eq!(rotation, None);
    // Upright, the pen leans no way: the bearing it leaned before.
    let id = draw(&mut s, json!([[0, 250, 0.5, 0, -40], [50, 250, 0.5, 0.2, 0.2], [100, 250, 0.5, 0, 0]]));
    let (tilt, bearing, _) = pose_of(&s, id);
    let bearing = bearing.unwrap();
    assert!((bearing.at(1.0) - 90.0).abs() < 1e-6 && tilt.unwrap().at(1.0) < 1e-6, "{bearing:?}");
    // Pressure alone, or nothing: no pen pose.
    let id = draw(&mut s, json!([[0, 350, 0.5], [100, 350, 0.5]]));
    assert_eq!(pose_of(&s, id), (None, None, None));
    // Continued at its end: the old part keeps its rotation, the new part has none (unturned).
    let id = draw(&mut s, json!([[0, 450, 0.5, 30, 0, 90], [100, 450, 0.5, 30, 0, 90]]));
    s.execute("path.freehand", &json!({"points": [[100, 450], [200, 450]], "style": "brush", "extend": {"id": id.0, "end": "end"}})).unwrap();
    let (tilt, _, rotation) = pose_of(&s, id);
    let rotation = rotation.unwrap();
    assert!((rotation.at(0.25) + 90.0).abs() < 1e-6 && rotation.at(0.9).abs() < 1e-6, "{rotation:?}");
    assert_eq!(tilt.unwrap().at(0.9), vectorcraft_doc::PressureProfile::MID, "half way over without one");
}

/// The airbrush finger wheel recorded on the stroke `id`.
fn wheel_of(s: &Session, id: NodeId) -> Option<PressureProfile> {
    node(s, id).appearance.stroke().and_then(|st| st.wheel.clone())
}

/// `path.freehand` points carry an airbrush pen's finger wheel seventh (or as `wheel`), 0..1; the
/// stroke keeps it, a continued or reversed stroke keeps it in step, a wheel that is not a number
/// or is outside 0..1 is refused, and the Paintbrush records it from the pen. A Calligraphic brush with
/// Size on Stylus Wheel draws it, and it lasts through saving, new art leaving it behind.
#[test]
fn freehand_points_record_the_stylus_wheel() {
    let mut s = session();
    let draw = |s: &mut Session, points: Value| {
        NodeId(s.execute("path.freehand", &json!({"points": points, "style": "brush"})).unwrap()["id"].as_u64().unwrap())
    };
    let id = draw(&mut s, json!([[0, 50, null, null, null, null, 0], [100, 50, null, null, null, null, 1]]));
    let w = wheel_of(&s, id).unwrap();
    assert!(w.at(0.0) < 1e-6 && (w.at(1.0) - 1.0).abs() < 1e-6, "{w:?}");
    assert_eq!(pose_of(&s, id), (None, None, None), "the wheel alone");
    assert_eq!(pressure_of(&s, id), None);
    // As keys; a point without one is half way.
    let id = draw(&mut s, json!([{"x": 0, "y": 150, "wheel": 0}, {"x": 50, "y": 150}, {"x": 100, "y": 150, "wheel": 1}]));
    let w = wheel_of(&s, id).unwrap();
    assert!(w.at(0.0) < 1e-6 && (w.at(0.5) - 0.5).abs() < 1e-6 && (w.at(1.0) - 1.0).abs() < 1e-6, "{w:?}");
    // No wheel given: none recorded.
    let id = draw(&mut s, json!([[0, 250, 0.5, 30, 0, 90], [100, 250, 0.5, 30, 0, 90]]));
    assert_eq!(wheel_of(&s, id), None);
    // Not a number: refused, and nothing drawn.
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("path.freehand", &json!({"points": [[0, 0, null, null, null, null, "0.5"], [10, 0]], "style": "brush"}));
    assert!(err.unwrap_err().to_string().contains("`wheel` must be a number"));
    assert_eq!(s.doc().unwrap().doc.layers, before.layers, "the document is unchanged");
    // Outside 0..1: refused, and nothing drawn.
    for points in [json!([{"x": 0, "y": 0, "wheel": -2}, {"x": 10, "y": 0}]), json!([[0, 0], [10, 0, null, null, null, null, 9]])] {
        let err = s.execute("path.freehand", &json!({"points": points, "style": "brush"}));
        assert!(err.unwrap_err().to_string().contains("`wheel` must be from 0 to 1"));
        assert_eq!(s.doc().unwrap().doc.layers, before.layers, "the document is unchanged");
    }
    // Continued at its end by a stroke without a wheel: the old part keeps it, the new one is half way.
    let id = draw(&mut s, json!([[0, 350, null, null, null, null, 1], [100, 350, null, null, null, null, 1]]));
    s.execute("path.freehand", &json!({"points": [[100, 350], [200, 350]], "style": "brush", "extend": {"id": id.0, "end": "end"}})).unwrap();
    let w = wheel_of(&s, id).unwrap();
    assert!((w.at(0.25) - 1.0).abs() < 1e-6 && (w.at(0.9) - 0.5).abs() < 1e-6, "{w:?}");
    // The Paintbrush records it, and a brush with Size on Stylus Wheel draws it.
    let params = json!({"angle": 0, "roundness": 100, "size": 6, "variation": [0, 0, 4], "modes": ["fixed", "fixed", "stylusWheel"]});
    s.execute("brush.options", &json!({"name": "3 pt. Round", "params": params})).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "3 pt. Round"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    let strokes = |s: &mut Session, y: f64, wheel: Option<f32>| {
        let pen = wheel.map(|w| PenPose { wheel: Some(w), ..PenPose::default() });
        for (k, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 120.0), (PointerKind::Drag, 220.0), (PointerKind::Up, 320.0)] {
            s.pointer(&PointerEvent { pen, ..PointerEvent::new(k, x, y) }, v).unwrap();
        }
        let id = s.doc().unwrap().selection.objects[0];
        select(s, &[]);
        id
    };
    let far = strokes(&mut s, 500.0, Some(1.0));
    let near = strokes(&mut s, 600.0, Some(0.0));
    let mouse = strokes(&mut s, 700.0, None);
    assert_eq!(wheel_of(&s, far).map(|w| w.at(0.5)), Some(1.0));
    assert_eq!(wheel_of(&s, mouse), None, "a mouse has no wheel");
    let height = |s: &Session, id| brushed_bounds(s, id).height();
    assert!((height(&s, far) - 10.0).abs() < 0.1 && (height(&s, near) - 2.0).abs() < 0.1, "{} {}", height(&s, far), height(&s, near));
    assert!((height(&s, mouse) - 6.0).abs() < 0.1, "the brush's own size: {}", height(&s, mouse));
    // Saved and reopened as it was; new art takes the look without the wheel.
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(far).unwrap().appearance.stroke(), doc.node(far).unwrap().appearance.stroke());
    assert!(vectorcraft_doc::Appearance::clone(&doc.node(far).unwrap().appearance).without_pressure().stroke().is_some_and(|st| st.wheel.is_none()));
}

/// #764: a stroke that connects two paths joins the pen's tilt, bearing and rotation of both, the
/// connected path's after the stroke's.
#[test]
fn connecting_two_strokes_joins_their_pens_rotation() {
    let mut s = session();
    let draw = |s: &mut Session, points: Value| {
        NodeId(s.execute("path.freehand", &json!({"points": points, "style": "brush"})).unwrap()["id"].as_u64().unwrap())
    };
    let a = draw(&mut s, json!([[0, 50, 0.5, 30, 0, 90], [100, 50, 0.5, 30, 0, 90]]));
    let b = draw(&mut s, json!([[200, 50, 0.5, 30, 0, 45], [300, 50, 0.5, 30, 0, 45]]));
    let connect =
        json!({"points": [[100, 50], [200, 50]], "style": "brush", "extend": {"id": a.0, "end": "end"}, "connect": {"id": b.0, "end": "start"}});
    s.execute("path.freehand", &connect).unwrap();
    assert!(s.doc().unwrap().doc.node(b).is_none(), "joined on");
    let (_, _, rotation) = pose_of(&s, a);
    let rotation = rotation.unwrap();
    assert!((rotation.at(0.1) + 90.0).abs() < 1e-6, "{rotation:?}");
    assert!(rotation.at(0.5).abs() < 1e-6, "the stroke is unturned: {rotation:?}");
    assert!((rotation.at(0.9) + 45.0).abs() < 1e-6, "the connected path's: {rotation:?}");
}

/// #764: the Paintbrush records a pen's tilt, bearing and rotation on the stroke, a brush with
/// Roundness on Tilt draws it, and it lasts through saving; a mouse stroke records none.
#[test]
fn paintbrush_records_the_pens_tilt_on_the_stroke() {
    let mut s = session();
    let params = json!({"angle": 0, "roundness": 50, "size": 10, "variation": [0, 50, 0], "modes": ["fixed", "tilt", "fixed"]});
    s.execute("brush.options", &json!({"name": "3 pt. Round", "params": params})).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "3 pt. Round"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("paintbrush", v).unwrap();
    let strokes = |s: &mut Session, y: f64, pen: Option<PenPose>| {
        for (k, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 120.0), (PointerKind::Drag, 220.0), (PointerKind::Up, 320.0)] {
            s.pointer(&PointerEvent { pen, ..PointerEvent::new(k, x, y) }, v).unwrap();
        }
        let id = s.doc().unwrap().selection.objects[0];
        select(s, &[]);
        id
    };
    let pen = strokes(&mut s, 60.0, Some(PenPose { tilt: Some([0.0, 0.0]), rotation: Some(30.0), wheel: None }));
    let (tilt, bearing, rotation) = pose_of(&s, pen);
    assert_eq!(tilt.as_ref().map(|t| t.at(0.5)), Some(0.0), "upright");
    assert!(bearing.is_some() && (rotation.unwrap().at(0.5) + 30.0).abs() < 1e-6);
    let mouse = strokes(&mut s, 200.0, None);
    assert_eq!(pose_of(&s, mouse), (None, None, None), "a mouse reads no tilt");
    // Drawn: upright, the nib is round (10 pt); without a tilt, roundness 50 (5 pt).
    assert!((brushed_bounds(&s, pen).height() - 10.0).abs() < 0.1, "{:?}", brushed_bounds(&s, pen));
    assert!((brushed_bounds(&s, mouse).height() - 5.0).abs() < 0.1, "{:?}", brushed_bounds(&s, mouse));
    // Saved and reopened as it was.
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(pen).unwrap().appearance.stroke(), doc.node(pen).unwrap().appearance.stroke());
}

/// A Bristle path made from pen samples keeps its input when saved and uses it when exported.
#[test]
fn bristle_path_keeps_and_draws_its_pen_pose() {
    let mut s = session();
    let id = NodeId(
        s.execute(
            "brush.freehand",
            &json!({"points": [[20, 60, 0.1, 10, 0, 0], [200, 60, 0.9, 35, 0, 90]], "style": "brush", "brush": "Bristle Round"}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let doc: Document = (*s.doc().unwrap().doc).clone();
    let st = doc.node(id).unwrap().appearance.stroke().unwrap();
    assert!(st.pressure.is_some() && st.tilt.is_some() && st.bearing.is_some() && st.rotation.is_some());
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.node(id).unwrap().appearance.stroke(), Some(st));

    let mut neutral = doc.clone();
    let st = neutral.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
    st.pressure = None;
    st.tilt = None;
    st.bearing = None;
    st.rotation = None;
    assert_ne!(vectorcraft_svg::export(&doc, &Default::default()), vectorcraft_svg::export(&neutral, &Default::default()));
}

/// A width profile chosen for new art before the Paintbrush paints leaves the brush its own size, so
/// a pressure-sized brush still follows the pen, as when the brush is applied to a path. One edited on
/// a stroke with the brush carries over to the next stroke of that brush.
#[test]
fn a_new_brush_stroke_keeps_its_own_size_under_the_new_art_profile() {
    let mut s = session();
    pressure_round(&mut s);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("stroke.set", &json!({"profile": "lens"})).unwrap();
    let points = json!([[0, 50, 0.2], [100, 50, 0.9]]);
    let paint = json!({"points": points, "style": "brush", "brush": "3 pt. Round"});
    let first = NodeId(s.execute("brush.freehand", &paint).unwrap()["id"].as_u64().unwrap());
    let follows = |s: &Session, id: NodeId| {
        let st = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone();
        (st.profile.is_some(), st.brush_uses_width_profile)
    };
    assert_eq!(follows(&s, first), (true, false));
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    select(&mut s, &[first]);
    s.execute("stroke.set", &json!({"profile": "taperStart"})).unwrap();
    assert_eq!(follows(&s, first), (true, true));
    let next = NodeId(s.execute("brush.freehand", &paint).unwrap()["id"].as_u64().unwrap());
    assert_eq!(follows(&s, next), (true, true));
}

/// Pen pressure belongs to its path: new art, graphic styles and Brush Options' edits leave it.
#[test]
fn pressure_stays_with_its_own_path() {
    let mut s = session();
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let points = json!([[0, 50, 0.2, 30, 10, 45], [100, 50, 0.9, 20, 0, 90]]);
    let r = s.execute("brush.freehand", &json!({"points": points, "style": "brush", "brush": "3 pt. Round"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    assert!(pressure_of(&s, id).is_some());
    assert!(matches!(pose_of(&s, id), (Some(_), Some(_), Some(_))));
    select(&mut s, &[id]);
    s.execute("graphicStyle.new", &json!({"name": "Inked"})).unwrap();
    let style = s.doc().unwrap().doc.graphic_style("Inked").unwrap().appearance.clone();
    assert!(style.stroke().is_some_and(|st| st.pressure.is_none() && st.tilt.is_none() && st.bearing.is_none() && st.rotation.is_none()));
    let other = rect(&mut s, 10.0, 100.0, 50.0, 50.0);
    assert_eq!(pressure_of(&s, other), None, "new art takes the look, not the pressure");
    assert_eq!(pose_of(&s, other), (None, None, None), "nor the tilt, bearing or rotation");
    pressure_round(&mut s);
    assert!(pressure_of(&s, id).is_some(), "editing the brush keeps the strokes' pressure");
}

/// Brush Options sets the variation modes; bad modes are refused, never a panic.
#[test]
fn brush_options_set_variation_modes() {
    let mut s = session();
    pressure_round(&mut s);
    let b = s.execute("brush.get", &json!({"name": "3 pt. Round"})).unwrap();
    assert_eq!(b["modes"], json!(["fixed", "fixed", "pressure"]));
    assert_eq!(b["variation"], json!([0.0, 0.0, 3.0]));
    for bad in [json!({"modes": ["fixed", "fixed", "wobble"]}), json!({"modes": "pressure"}), json!({"variation": "x"}), json!({"modes": [1, 2, 3]})]
    {
        assert!(s.execute("brush.options", &json!({"name": "3 pt. Round", "params": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.execute("brush.get", &json!({"name": "3 pt. Round"})).unwrap(), b, "a refused edit changes nothing");
    // #764: Tilt, Bearing and Rotation, on a Calligraphic and a Scatter brush.
    let modes = json!(["tilt", "bearing", "rotation"]);
    s.execute("brush.options", &json!({"name": "3 pt. Round", "params": {"modes": modes}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "3 pt. Round"})).unwrap()["modes"], modes);
    let modes = json!(["tilt", "bearing", "rotation", "pressure"]);
    s.execute("brush.options", &json!({"name": "Dots", "params": {"modes": modes}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Dots"})).unwrap()["modes"], modes);
}

/// The fill colors of the copies brushed path `id` draws in `doc`, as `#rrggbb`.
fn piece_fills(doc: &Document, id: NodeId) -> Vec<String> {
    let pieces = vectorcraft_brush::node_pieces(doc, doc.node(id).unwrap()).expect("brushed");
    pieces.iter().map(|n| n.appearance.fill_paint().color().unwrap().to_hex()).collect()
}

/// Scatter Brush Options' `hue_jitter`: shown by `brush.get`, set by `brush.options`, saved with the
/// document, and the turned colors drawn the same after Open and written by SVG export.
#[test]
fn scatter_hue_jitter_saves_and_exports() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 200.0, 8.0, 8.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let name = s.execute("brush.new", &json!({"type": "scatter", "name": "Confetti", "ids": [r.0]})).unwrap()["name"].as_str().unwrap().to_string();
    let id = line(&mut s);
    select(&mut s, &[id]);
    s.execute("brush.apply", &json!({ "name": name })).unwrap();
    let plain = piece_fills(&s.doc().unwrap().doc, id);
    assert!(plain.len() > 10 && plain.iter().all(|c| c == "#ff0000"), "{plain:?}");
    assert_eq!(s.execute("brush.get", &json!({ "name": name })).unwrap()["hue_jitter"], json!(0.0), "brush.get shows the option at 0");
    s.execute("brush.options", &json!({"name": name, "params": {"hue_jitter": 120}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({ "name": name })).unwrap()["hue_jitter"], json!(120.0));
    let doc = s.doc().unwrap().doc.clone();
    let turned = piece_fills(&doc, id);
    assert_eq!(turned.len(), plain.len());
    let distinct: std::collections::HashSet<&String> = turned.iter().collect();
    assert!(distinct.len() > 5, "{turned:?}");
    // Saved and opened again, the stroke draws the same colors.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(piece_fills(&back, id), turned);
    // SVG export writes each copy's turned color.
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    for c in &distinct {
        assert!(svg.contains(&format!("fill=\"{c}\"")), "{c} missing from the SVG");
    }
    // Back to 0, the copies draw the art's own color.
    s.execute("brush.options", &json!({"name": name, "params": {"hue_jitter": 0}})).unwrap();
    assert_eq!(piece_fills(&s.doc().unwrap().doc, id), plain);
}

/// Scatter Brush Options' `saturation_jitter`: shown by `brush.get`, set by `brush.options` (a value
/// past 100 clamped), saved with the document, and the moved colors drawn the same after Open and
/// written by SVG export.
#[test]
fn scatter_saturation_jitter_saves_and_exports() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 200.0, 8.0, 8.0);
    s.execute("paint.setFill", &json!({"color": "#cc6666"})).unwrap();
    let name = s.execute("brush.new", &json!({"type": "scatter", "name": "Confetti", "ids": [r.0]})).unwrap()["name"].as_str().unwrap().to_string();
    let id = line(&mut s);
    select(&mut s, &[id]);
    s.execute("brush.apply", &json!({ "name": name })).unwrap();
    let plain = piece_fills(&s.doc().unwrap().doc, id);
    assert!(plain.len() > 10 && plain.iter().all(|c| c == "#cc6666"), "{plain:?}");
    let get = |s: &mut Session| s.execute("brush.get", &json!({ "name": name })).unwrap()["saturation_jitter"].clone();
    assert_eq!(get(&mut s), json!(0.0), "brush.get shows the option at 0");
    s.execute("brush.options", &json!({"name": name, "params": {"saturation_jitter": 250}})).unwrap();
    assert_eq!(get(&mut s), json!(100.0), "a value past 100 is clamped");
    s.execute("brush.options", &json!({"name": name, "params": {"saturation_jitter": 40}})).unwrap();
    assert_eq!(get(&mut s), json!(40.0));
    let doc = s.doc().unwrap().doc.clone();
    let moved = piece_fills(&doc, id);
    assert_eq!(moved.len(), plain.len());
    let distinct: std::collections::HashSet<&String> = moved.iter().collect();
    assert!(distinct.len() > 5, "{moved:?}");
    // Saved and opened again, the stroke draws the same colors.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(piece_fills(&back, id), moved);
    // SVG export writes each copy's moved color.
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    for c in &distinct {
        assert!(svg.contains(&format!("fill=\"{c}\"")), "{c} missing from the SVG");
    }
    // Back to 0, the copies draw the art's own color.
    s.execute("brush.options", &json!({"name": name, "params": {"saturation_jitter": 0}})).unwrap();
    assert_eq!(piece_fills(&s.doc().unwrap().doc, id), plain);
}

/// Scatter Brush Options' `brightness_jitter`: shown by `brush.get`, set by `brush.options` (a value
/// past 100 clamped), saved with the document, and the moved colors drawn the same after Open and
/// written by SVG export.
#[test]
fn scatter_brightness_jitter_saves_and_exports() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 200.0, 8.0, 8.0);
    s.execute("paint.setFill", &json!({"color": "#cc6666"})).unwrap();
    let name = s.execute("brush.new", &json!({"type": "scatter", "name": "Confetti", "ids": [r.0]})).unwrap()["name"].as_str().unwrap().to_string();
    let id = line(&mut s);
    select(&mut s, &[id]);
    s.execute("brush.apply", &json!({ "name": name })).unwrap();
    let plain = piece_fills(&s.doc().unwrap().doc, id);
    assert!(plain.len() > 10 && plain.iter().all(|c| c == "#cc6666"), "{plain:?}");
    let get = |s: &mut Session| s.execute("brush.get", &json!({ "name": name })).unwrap()["brightness_jitter"].clone();
    assert_eq!(get(&mut s), json!(0.0), "brush.get shows the option at 0");
    s.execute("brush.options", &json!({"name": name, "params": {"brightness_jitter": 250}})).unwrap();
    assert_eq!(get(&mut s), json!(100.0), "a value past 100 is clamped");
    s.execute("brush.options", &json!({"name": name, "params": {"brightness_jitter": 15}})).unwrap();
    assert_eq!(get(&mut s), json!(15.0));
    let doc = s.doc().unwrap().doc.clone();
    let moved = piece_fills(&doc, id);
    assert_eq!(moved.len(), plain.len());
    let distinct: std::collections::HashSet<&String> = moved.iter().collect();
    assert!(distinct.len() > 5, "{moved:?}");
    // Saved and opened again, the stroke draws the same colors.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(piece_fills(&back, id), moved);
    // SVG export writes each copy's moved color.
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    for c in &distinct {
        assert!(svg.contains(&format!("fill=\"{c}\"")), "{c} missing from the SVG");
    }
    // Back to 0, the copies draw the art's own color.
    s.execute("brush.options", &json!({"name": name, "params": {"brightness_jitter": 0}})).unwrap();
    assert_eq!(piece_fills(&s.doc().unwrap().doc, id), plain);
}

/// The bounds of the brush art `id`'s strokes draw.
fn brushed_bounds(s: &Session, id: NodeId) -> Rect {
    let st = s.doc().unwrap();
    let pieces = vectorcraft_brush::node_pieces(&st.doc, &node(s, id)).expect("brushed");
    vectorcraft_brush::pieces_bounds(&pieces).expect("draws")
}

/// Scatter, Art and Pattern Brush Options: the params reach the brush and every stroke painted
/// with it redraws; values out of range are clamped, unknown choices refused.
#[test]
fn scatter_art_and_pattern_brush_options_update_strokes() {
    let mut s = session();
    // A rectangle as an art brush (straight edges: no flattening between sizes).
    let r = rect(&mut s, 10.0, 200.0, 40.0, 8.0);
    let bar = s.execute("brush.new", &json!({"type": "art", "name": "Bar", "ids": [r.0]})).unwrap()["name"].as_str().unwrap().to_string();
    let id = line(&mut s);
    select(&mut s, &[id]);
    let edit = |s: &mut Session, name: &str, params: Value| -> f64 {
        s.execute("brush.apply", &json!({ "name": name })).unwrap();
        let before = brushed_bounds(s, id).height();
        s.execute("brush.options", &json!({ "name": name, "params": params })).unwrap();
        brushed_bounds(s, id).height() / before
    };
    // Art: Width 300 % draws the art three times as wide across the path.
    let art = json!({"width": 300, "direction": "rightToLeft", "flip_across": true});
    assert!((edit(&mut s, &bar, art) - 3.0).abs() < 1e-3);
    s.execute("brush.options", &json!({"name": bar, "params": {"scale": {"mode": "betweenGuides", "start": 0.2, "end": 0.6}}})).unwrap();
    let b = s.execute("brush.get", &json!({ "name": bar })).unwrap();
    assert_eq!(
        (&b["direction"], &b["flip_across"], &b["scale"]),
        (&json!("rightToLeft"), &json!(true), &json!({"mode": "betweenGuides", "start": 0.2, "end": 0.6}))
    );
    // Pattern: Scale 200 % doubles the tiles.
    assert!((edit(&mut s, "Stitches", json!({"scale": 200, "spacing": 50, "fit": "addSpace", "flip_along": true})) - 2.0).abs() < 0.05);
    let b = s.execute("brush.get", &json!({"name": "Stitches"})).unwrap();
    assert_eq!((&b["spacing"], &b["fit"]), (&json!(50.0), &json!("addSpace")));
    // Scatter: a fixed Size of 200 % doubles the dots; the modes and Hue Shift are kept.
    let key = json!({"model": "rgb", "r": 0.0, "g": 0.0, "b": 0.0});
    let scatter = json!({"size": [200, 50], "modes": ["fixed", "fixed", "fixed", "random"], "rotation_relative_to_path": true, "colorization": {"method": "hueShift", "key": key}});
    assert!((edit(&mut s, "Dots", scatter) - 2.0).abs() < 0.05);
    let b = s.execute("brush.get", &json!({"name": "Dots"})).unwrap();
    assert_eq!(
        (&b["modes"], &b["colorization"]["method"], &b["colorization"]["key"]),
        (&json!(["fixed", "fixed", "fixed", "random"]), &json!("hueShift"), &key)
    );
    // Out of range: clamped. Unknown choices: refused, nothing changes.
    let junk = json!({"size": [1e308, -1e308], "spacing": [0, 1e308], "rotation": [720, -1e9], "scatter": [-1e308, 5]});
    s.execute("brush.options", &json!({"name": "Dots", "params": junk})).unwrap();
    let b = s.execute("brush.get", &json!({"name": "Dots"})).unwrap();
    assert_eq!(
        (&b["size"], &b["spacing"], &b["rotation"], &b["scatter"]),
        (&json!([10000.0, 1.0]), &json!([1.0, 10000.0]), &json!([180.0, -180.0]), &json!([-1000.0, 5.0]))
    );
    assert!(brushed_bounds(&s, id).is_finite());
    for (name, bad) in [
        ("Dots", json!({"modes": ["fixed", "wobble", "fixed", "fixed"]})),
        ("Dots", json!({"modes": ["fixed"]})),
        ("Dots", json!({"colorization": {"method": "sparkle"}})),
        ("Arrow", json!({"direction": "diagonal"})),
        ("Arrow", json!({"width": "wide"})),
        ("Chain", json!({"fit": "squeeze"})),
    ] {
        let before = s.execute("brush.get", &json!({ "name": name })).unwrap();
        assert!(s.execute("brush.options", &json!({ "name": name, "params": bad })).is_err(), "{bad}");
        assert_eq!(s.execute("brush.get", &json!({ "name": name })).unwrap(), before);
    }
    s.execute("brush.options", &json!({"name": "Chain", "params": {"scale": 1e308, "spacing": -1e308}})).unwrap();
    let b = s.execute("brush.get", &json!({"name": "Chain"})).unwrap();
    assert_eq!((&b["scale"], &b["spacing"]), (&json!(10000.0), &json!(0.0)));
}

/// Hue Shift given without a key color takes the color the art's fills and strokes use most, in
/// New Brush and in Brush Options, and a Brush Options edit that gives only the method keeps the
/// brush's key color.
#[test]
fn hue_shift_without_a_key_takes_the_most_used_art_color() {
    let mut s = session();
    let paint = |s: &mut Session, id: NodeId, fill: &str, stroke: Option<&str>| {
        s.execute("paint.setFill", &json!({"color": fill, "ids": [id.0]})).unwrap();
        match stroke {
            Some(c) => s.execute("paint.setStroke", &json!({"color": c, "ids": [id.0]})).unwrap(),
            None => s.execute("paint.setStroke", &json!({"none": true, "ids": [id.0]})).unwrap(),
        };
    };
    // Blue comes first; red paints two fills and a stroke.
    let a = rect(&mut s, 10.0, 200.0, 20.0, 8.0);
    paint(&mut s, a, "#0000ff", None);
    let b = rect(&mut s, 40.0, 200.0, 20.0, 8.0);
    paint(&mut s, b, "#ff0000", Some("#ff0000"));
    let c = rect(&mut s, 70.0, 200.0, 20.0, 8.0);
    paint(&mut s, c, "#ff0000", None);
    let color = |r: f32, g: f32, b: f32| serde_json::to_value(vectorcraft_color::Color::rgb(r, g, b)).unwrap();
    let (red, green) = (color(1.0, 0.0, 0.0), color(0.0, 1.0, 0.0));
    let hue_shift = json!({"colorization": {"method": "hueShift"}});
    let r = s.execute("brush.new", &json!({"type": "scatter", "name": "Key", "ids": [a.0, b.0, c.0], "params": hue_shift})).unwrap();
    assert_eq!(r["name"], "Key");
    let colorization = |s: &mut Session| s.execute("brush.get", &json!({"name": "Key"})).unwrap()["colorization"].clone();
    assert_eq!(colorization(&mut s), json!({"method": "hueShift", "key": red}));
    let options = |s: &mut Session, params: Value| s.execute("brush.options", &json!({"name": "Key", "params": params})).unwrap();
    // Brush Options switches from Tints to Hue Shift without a key.
    options(&mut s, json!({"colorization": {"method": "tints"}}));
    assert_eq!(colorization(&mut s), json!({"method": "tints"}));
    options(&mut s, hue_shift.clone());
    assert_eq!(colorization(&mut s), json!({"method": "hueShift", "key": red}));
    // A key color that was set stays when an edit gives only the method.
    options(&mut s, json!({"colorization": {"method": "hueShift", "key": green}}));
    options(&mut s, hue_shift.clone());
    assert_eq!(colorization(&mut s), json!({"method": "hueShift", "key": green}));
    // Art with no solid color takes black.
    let d = rect(&mut s, 100.0, 200.0, 20.0, 8.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}, "ids": [d.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [d.0]})).unwrap();
    let r = s.execute("brush.new", &json!({"type": "art", "name": "Plain", "ids": [d.0], "params": hue_shift})).unwrap();
    assert_eq!(r["name"], "Plain");
    let b = s.execute("brush.get", &json!({"name": "Plain"})).unwrap();
    assert_eq!(b["colorization"], json!({"method": "hueShift", "key": color(0.0, 0.0, 0.0)}));
}

/// The key color of Hue Shift is read the same way by New Brush, Brush Options and Stroke Options: a
/// color in any form is kept as a color object, and one that gives no color is refused and changes
/// nothing.
#[test]
fn a_hue_shift_key_that_is_no_color_is_refused_and_a_hex_one_is_kept_as_a_color() {
    let mut s = session();
    let dot = rect(&mut s, 10.0, 200.0, 20.0, 8.0);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Dots", "ids": [dot.0]})).unwrap();
    let id = NodeId(s.execute("path.create", &json!({"d": "M50 50 L200 50"})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[id]);
    s.execute("brush.apply", &json!({"name": "Dots"})).unwrap();
    let params = |key: &Value| json!({"colorization": {"method": "hueShift", "key": key}});
    let calls = |key: &Value| -> [(&str, Value); _] {
        [
            ("brush.new", json!({"type": "scatter", "name": "New", "ids": [dot.0], "params": params(key)})),
            ("brush.options", json!({"name": "Dots", "params": params(key)})),
            ("brush.objectOptions", json!({"params": params(key)})),
        ]
    };
    for key in [json!({"model": "gray", "k": 1e300}), json!("not a color"), json!(5), json!({"model": "rgb"})] {
        for (command, p) in calls(&key) {
            let before = s.doc().unwrap().doc.clone();
            let undo = s.doc().unwrap().history.undo.len();
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("bad color"), "{command} {key}: {error}");
            assert!(s.doc().unwrap().doc == before, "{command} {key}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{command} {key}");
        }
    }
    // A stroke drops the options equal to its brush's, so each command takes a color of its own.
    let keys = [("#ff0000", [1.0, 0.0, 0.0]), ("#00ff00", [0.0, 1.0, 0.0]), ("#0000ff", [0.0, 0.0, 1.0])];
    for (i, (hex, [r, g, b])) in keys.into_iter().enumerate() {
        let (command, p) = calls(&json!(hex))[i].clone();
        let want = json!({"method": "hueShift", "key": serde_json::to_value(vectorcraft_color::Color::rgb(r, g, b)).unwrap()});
        let answer = s.execute(command, &p).unwrap_or_else(|e| panic!("{command}: {e}"));
        let kept = match command {
            "brush.new" => s.execute("brush.get", &json!({"name": answer["name"]})).unwrap()["colorization"].clone(),
            "brush.options" => s.execute("brush.get", &json!({"name": "Dots"})).unwrap()["colorization"].clone(),
            _ => s.execute(command, &json!({})).unwrap()["options"]["colorization"].clone(),
        };
        assert_eq!(kept, want, "{command}");
    }
}

/// Brush Options merges an art brush's `scale` field by field: an edit that gives only the start
/// guide keeps the end guide.
#[test]
fn art_brush_options_keep_the_scale_fields_an_edit_leaves_out() {
    let mut s = session();
    let r = rect(&mut s, 10.0, 200.0, 40.0, 8.0);
    s.execute("brush.new", &json!({"type": "art", "name": "Bar", "ids": [r.0]})).unwrap();
    s.execute("brush.options", &json!({"name": "Bar", "params": {"scale": {"mode": "betweenGuides", "start": 0.2, "end": 0.6}}})).unwrap();
    s.execute("brush.options", &json!({"name": "Bar", "params": {"scale": {"mode": "betweenGuides", "start": 0.3}}})).unwrap();
    let b = s.execute("brush.get", &json!({"name": "Bar"})).unwrap();
    assert_eq!(b["scale"], json!({"mode": "betweenGuides", "start": 0.3, "end": 0.6}));
    // A scale that becomes a plain mode drops the guides.
    s.execute("brush.options", &json!({"name": "Bar", "params": {"scale": {"mode": "stretch"}}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name": "Bar"})).unwrap()["scale"], json!({"mode": "stretch"}));
}

#[test]
fn pattern_tile_choices_copy_whole_swatch_art_and_reject_invalid_side() {
    use craft_geom::BezPath;
    use std::sync::Arc;
    use vectorcraft_doc::{PatternDef, StrokeLayer};

    let mut s = session();
    s.edit("Pattern", |d, _| {
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new("Wide", vec![Arc::new(art)]) });
        Ok(())
    })
    .unwrap();
    let side = s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap()["side"].clone();
    s.execute("brush.new", &json!({"type":"pattern", "name":"Plain Tiles", "params":{"side":side}})).unwrap();
    let original = s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    for choice in ["none", "Missing"] {
        let error = s.execute("brush.options", &json!({"name":"Plain Tiles", "params":{"side_tile":choice}})).unwrap_err().to_string();
        assert!(error.contains(if choice == "none" { "You must choose a side pattern." } else { "no pattern named" }), "{error}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
        assert_eq!(s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap(), original);
    }
    s.execute("brush.options", &json!({"name":"Plain Tiles", "params":{"side_tile":"Wide", "fit":"addSpace"}})).unwrap();
    let saved = s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap();
    assert_eq!(saved["side_frame"], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
    assert_eq!(saved["side_swatch"], "Wide");
    let brush: vectorcraft_brush::Brush = serde_json::from_value(saved).unwrap();
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((100.0, 0.0));
    let pieces = vectorcraft_brush::stroke_pieces(
        &s.doc().unwrap().doc,
        &brush,
        &path,
        &StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0),
    );
    assert_eq!(pieces.len(), 10, "10 pt tile frame repeats ten times along 100 pt");
    assert!(pieces[0].geometric_bounds().unwrap().width() >= 29.9, "whole 30 pt art is copied");
    s.execute("brush.options", &json!({"name":"Plain Tiles", "params":{"inner_corner_tile":"Wide", "outer_corner_tile":"none"}})).unwrap();
    let corners: vectorcraft_brush::Brush = serde_json::from_value(s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap()).unwrap();
    let mut fallback = corners.clone();
    if let (vectorcraft_brush::BrushKind::Pattern(actual), vectorcraft_brush::BrushKind::Pattern(legacy)) = (&corners.kind, &mut fallback.kind) {
        assert_eq!(actual.outer_source, Some(vectorcraft_brush::CornerSource::None));
        assert!(actual.inner_corner.is_some());
        legacy.outer_source = None;
    }
    let square = |clockwise: bool| {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        if clockwise {
            for point in [(100.0, 0.0), (100.0, 100.0), (0.0, 100.0)] {
                p.line_to(point);
            }
        } else {
            for point in [(0.0, 100.0), (100.0, 100.0), (100.0, 0.0)] {
                p.line_to(point);
            }
        }
        p.close_path();
        p
    };
    let stroke = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
    assert!(
        [false, true].into_iter().any(|clockwise| {
            let path = square(clockwise);
            vectorcraft_brush::stroke_pieces(&s.doc().unwrap().doc, &corners, &path, &stroke)
                != vectorcraft_brush::stroke_pieces(&s.doc().unwrap().doc, &fallback, &path, &stroke)
        }),
        "explicit outer None omits the inner corner art on outer turns"
    );
    let borrowed_art = s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap()["inner_corner"].clone();
    s.execute("brush.new", &json!({"type":"pattern", "name":"Borrowed Corner", "params":{"side":original["side"], "inner_corner":borrowed_art}}))
        .unwrap();
    s.execute("brush.options", &json!({"name":"Borrowed Corner", "params":{"outer_corner_tile":"original", "inner_corner_tile":"none"}})).unwrap();
    let borrowed = s.execute("brush.get", &json!({"name":"Borrowed Corner"})).unwrap();
    assert!(borrowed["outer_corner"].is_object());
    assert_eq!(borrowed["inner_source"], "none");
    s.edit("Delete pattern", |d, _| {
        d.patterns.clear();
        Ok(())
    })
    .unwrap();
    let after: vectorcraft_brush::Brush = serde_json::from_value(s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap()).unwrap();
    assert_eq!(
        vectorcraft_brush::stroke_pieces(
            &s.doc().unwrap().doc,
            &after,
            &path,
            &StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0)
        )
        .len(),
        10
    );
    let copied = s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap()["side"].clone();
    s.execute("brush.options", &json!({"name":"Plain Tiles", "params":{"side_tile":"original"}})).unwrap();
    let original_choice = s.execute("brush.get", &json!({"name":"Plain Tiles"})).unwrap();
    assert_eq!(original_choice["side"], copied);
    assert!(original_choice.get("side_swatch").is_none());
}

#[test]
fn pattern_original_corner_keeps_borrowed_art_and_frame_when_source_is_cleared() {
    let mut s = session();
    let chain = s.execute("brush.get", &json!({"name": "Chain"})).unwrap();
    let art = chain["outer_corner"].clone();
    let frame = json!(Rect::new(1.0, 2.0, 15.0, 18.0));
    for (name, source, borrowed) in [("Borrow Outer", "inner", "outer"), ("Borrow Inner", "outer", "inner")] {
        let source_art = format!("{source}_corner");
        let source_frame = format!("{source_art}_frame");
        let borrowed_art = format!("{borrowed}_corner");
        let borrowed_frame = format!("{borrowed_art}_frame");
        let source_tile = format!("{source_art}_tile");
        let borrowed_tile = format!("{borrowed_art}_tile");
        s.execute("brush.new", &json!({"type":"pattern", "name":name, "params":{"side":chain["side"], source_art:art, source_frame:frame}})).unwrap();
        s.execute("brush.options", &json!({"name":name, "params":{source_tile:"none", borrowed_tile:"original"}})).unwrap();
        let saved = s.execute("brush.get", &json!({"name":name})).unwrap();
        assert_eq!(saved[&borrowed_art], chain["outer_corner"], "{borrowed} art");
        assert_eq!(saved[&borrowed_frame], frame, "{borrowed} frame");
        assert_eq!(saved[format!("{source}_source")], "none");
    }
}

#[test]
fn pattern_tile_object_selects_reserved_swatch_names() {
    use std::sync::Arc;
    use vectorcraft_doc::PatternDef;

    let mut s = session();
    let names = ["none", "original", "autoCentered", "autoBetween", "autoSliced", "autoOverlap"];
    s.edit("Patterns", |doc, _| {
        for name in names {
            let art =
                Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 4.0)), vectorcraft_doc::Appearance::default_art());
            doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 4.0), ..PatternDef::new(name, vec![Arc::new(art)]) });
        }
        Ok(())
    })
    .unwrap();
    let before = s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap();
    for invalid in [json!({}), json!({"pattern": null}), json!({"pattern": 1})] {
        let error = s.execute("brush.options", &json!({"name":"Diamonds", "params":{"side_tile":invalid}})).unwrap_err().to_string();
        assert!(error.contains("invalid pattern tile choice"), "{error}");
        assert_eq!(s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap(), before);
    }
    let slots = ["side_tile", "outer_corner_tile", "inner_corner_tile", "start_tile", "end_tile"];
    for (slot, name) in slots.into_iter().zip(names) {
        s.execute("brush.options", &json!({"name":"Diamonds", "params":{(slot):{"pattern":name}}})).unwrap();
    }
    let saved = s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap();
    for (art, name) in ["side", "outer_corner", "inner_corner", "start", "end"].into_iter().zip(names) {
        assert_eq!(saved[format!("{art}_swatch")], name);
        assert_eq!(saved[format!("{art}_frame")], json!(Rect::new(0.0, 0.0, 10.0, 4.0)));
    }
    s.execute("brush.options", &json!({"name":"Diamonds", "params":{"outer_corner_tile":{"pattern":"autoOverlap"}}})).unwrap();
    assert_eq!(s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap()["outer_corner_swatch"], "autoOverlap");
}

#[test]
fn pattern_end_tile_none_choices_leave_side_art_at_both_path_ends() {
    use craft_geom::BezPath;
    use vectorcraft_doc::StrokeLayer;

    let mut s = session();
    let side = s.execute("brush.get", &json!({"name":"Diamonds"})).unwrap()["side"].clone();
    let cap = s.execute("brush.get", &json!({"name":"Chain"})).unwrap()["outer_corner"].clone();
    s.execute("brush.new", &json!({"type":"pattern", "name":"Capped", "params":{"side":side, "start":cap, "end":cap}})).unwrap();
    s.execute("brush.options", &json!({"name":"Capped", "params":{"start_tile":"none", "end_tile":"none"}})).unwrap();
    let def = s.execute("brush.get", &json!({"name":"Capped"})).unwrap();
    assert!(def.get("start").is_none() && def.get("end").is_none());
    let brush: vectorcraft_brush::Brush = serde_json::from_value(def).unwrap();
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((100.0, 0.0));
    let pieces = vectorcraft_brush::stroke_pieces(
        &s.doc().unwrap().doc,
        &brush,
        &path,
        &StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0),
    );
    let bounds = pieces.iter().fold(None, |bounds, node| craft_geom::union_opt(bounds, node.geometric_bounds())).unwrap();
    assert!((bounds.x0 - 0.0).abs() < 1e-6 && (bounds.x1 - 100.0).abs() < 1e-6, "{bounds:?}");
}

// ---------- symbols ----------

fn make_symbol(s: &mut Session) -> (NodeId, String, Rect) {
    let a = rect(s, 100.0, 50.0, 80.0, 40.0);
    let b = bounds(s, a);
    let r = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    (NodeId(r["id"].as_u64().unwrap()), r["name"].as_str().unwrap().to_string(), b)
}

#[test]
fn new_symbol_replaces_selection_with_instance_of_same_bounds() {
    let mut s = session();
    let (inst, name, b) = make_symbol(&mut s);
    assert_eq!(name, "Box");
    let n = node(&s, inst);
    assert!(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Box"));
    assert!(close(n.geometric_bounds().unwrap(), b, 1e-9), "{:?} vs {b:?}", n.geometric_bounds());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.symbols.len(), 1);
    assert_eq!(d.layers[0].children().unwrap().len(), 1);
    let l = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!(l["symbols"][0]["instances"], 1);
    assert_eq!(l["symbols"][0]["size"], json!([80.0, 40.0]));
    // A second symbol gets a unique name.
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["name"], "Box 2");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 1);
}

/// New Symbol given `ids` that list an object and then the group that holds it puts the instance
/// where the group was and removes both, as removing one object at a time does.
#[test]
fn new_symbol_of_an_object_and_the_group_that_holds_it_keeps_order_and_ids() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
    select(&mut s, &[a, b]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, group.0]})).unwrap();
    let inst = NodeId(r["id"].as_u64().unwrap());
    let ids = |n: &Node| n.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&s.doc().unwrap().doc.layers[0]), [inst, c]);
    assert_eq!(s.doc().unwrap().selection.objects, [inst]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*s.doc().unwrap().doc == *before, "Undo gives back the document");
}

/// New Symbol given `ids` that list an object and a group that holds it (directly, or inside
/// another group) makes the symbol of the outer group, whose art holds the object once, as it does
/// with those objects selected.
#[test]
fn new_symbol_of_an_object_and_a_group_that_holds_it_has_the_object_once() {
    let nested = || {
        let mut s = session();
        let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0));
        select(&mut s, &[a, b]);
        let inner = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let c = rect(&mut s, 200.0, 0.0, 10.0, 10.0);
        select(&mut s, &[inner, c]);
        let outer = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.none", &json!({})).unwrap();
        (s, [a, inner, outer])
    };
    for (picks, paths) in [(&[0, 1][..], 2), (&[1, 0, 2], 3)] {
        let (mut given, ids) = nested();
        let list: Vec<NodeId> = picks.iter().map(|i| ids[*i]).collect();
        given.execute("symbol.new", &json!({"name": "Pair", "ids": list.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        let d = &given.doc().unwrap().doc;
        let mut n = 0;
        d.symbols[0].art.walk(&mut |c| n += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        assert_eq!(n, paths, "ids {list:?}");
        let (mut selected, _) = nested();
        select(&mut selected, &list);
        selected.execute("symbol.new", &json!({"name": "Pair"})).unwrap();
        let e = &selected.doc().unwrap().doc;
        assert!(d.symbols == e.symbols && d.layers == e.layers, "ids {list:?}");
    }
}

#[test]
fn place_and_break_link_round_trip_geometry() {
    let mut s = session();
    let (_, name, _) = make_symbol(&mut s);
    let r = s.execute("symbol.place", &json!({"name": name, "x": 300, "y": 200})).unwrap();
    let p = NodeId(r["id"].as_u64().unwrap());
    assert!(close(bounds(&s, p), Rect::new(260.0, 180.0, 340.0, 220.0), 1e-9), "{:?}", bounds(&s, p));
    let r = s.execute("symbol.breakLink", &json!({"ids": [p.0]})).unwrap();
    let art = NodeId(r["ids"][0].as_u64().unwrap());
    let n = node(&s, art);
    assert!(matches!(n.kind, NodeKind::Path { .. }));
    assert!(close(n.geometric_bounds().unwrap(), Rect::new(260.0, 180.0, 340.0, 220.0), 1e-6));
    assert_eq!(n.appearance.stroke_width(), 1.0, "strokes are not scaled by normalisation");
}

/// Break Link leaves out the Pathfinder effect that `effect.apply` puts on one selected instance,
/// which the instance does not draw. The art needs no group for it, and a group made for another
/// effect carries that effect alone.
#[test]
fn break_link_leaves_out_an_instances_pathfinder_effect() {
    for shadowed in [false, true] {
        let mut s = session();
        let (inst, ..) = make_symbol(&mut s);
        select(&mut s, &[inst]);
        s.execute("effect.apply", &json!({"effect": "pathfinder.add", "item": null})).unwrap();
        if shadowed {
            s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null})).unwrap();
        }
        let effects = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert!(effects(&node(&s, inst)).contains(&"pathfinder.add".to_string()), "the effect is on the instance");
        let r = s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).unwrap();
        let art = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        assert_eq!(matches!(art.kind, NodeKind::Group { .. }), shadowed);
        assert_eq!(effects(&art), if shadowed { vec!["stylize.dropShadow"] } else { vec![] });
    }
}

/// In Draw Behind, Place Symbol Instance puts the instance directly below the bottommost selected
/// object (beside the compound path that holds a selected path, below a clipping path too), or at the
/// bottom of the current layer with nothing selected, selected and in one undo step. Draw Normal
/// and Draw Inside keep it on top, and a locked layer refuses it with no edit.
#[test]
fn placed_instances_go_below_the_selection_in_draw_behind() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 10.0, 10.0));
    let layer = s.doc().unwrap().doc.layers[0].id;
    let kids = |s: &Session, id: NodeId| node(s, id).children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    let place = |s: &mut Session| NodeId(s.execute("symbol.place", &json!({"name": name, "x": 300, "y": 200})).unwrap()["id"].as_u64().unwrap());
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    select(&mut s, &[b]);
    let before = undo_len(&s);
    let p = place(&mut s);
    assert_eq!(kids(&s, layer), vec![inst, a, p, b], "directly below the selected object");
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.doc().unwrap().selection.objects, [p]);
    assert!(close(bounds(&s, p), Rect::new(260.0, 180.0, 340.0, 220.0), 1e-9), "{:?}", bounds(&s, p));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, layer), vec![inst, a, b]);
    // Below the bottommost of several selected objects.
    select(&mut s, &[b, a]);
    let p = place(&mut s);
    assert_eq!(kids(&s, layer), vec![inst, p, a, b]);
    s.execute("edit.undo", &json!({})).unwrap();
    // With nothing selected, at the bottom of the current layer.
    select(&mut s, &[]);
    let p = place(&mut s);
    assert_eq!(kids(&s, layer), vec![p, inst, a, b]);
    s.execute("edit.undo", &json!({})).unwrap();
    // A path selected in a compound path: beside the compound path, not inside it.
    select(&mut s, &[a, b]);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = kids(&s, layer)[1];
    let member = kids(&s, compound)[1];
    select(&mut s, &[member]);
    let p = place(&mut s);
    assert_eq!(kids(&s, layer), vec![inst, p, compound]);
    assert_eq!(kids(&s, compound).len(), 2);
    s.execute("edit.undo", &json!({})).unwrap();
    // Draw Normal and Draw Inside put it on top of the layer.
    for mode in ["normal", "inside"] {
        select(&mut s, &[compound]);
        s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
        let p = place(&mut s);
        assert_eq!(kids(&s, layer), vec![inst, compound, p], "{mode}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // In a clipping layer drawing behind stays independent of the mask's position.
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert_eq!(kids(&s, layer), vec![inst, compound]);
    for picked in [&[][..], &[compound]] {
        select(&mut s, picked);
        let p = place(&mut s);
        let expected = if picked.is_empty() { vec![p, inst, compound] } else { vec![inst, p, compound] };
        assert_eq!(kids(&s, layer), expected, "{picked:?}");
        assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().clipping_path().map(|c| c.id), Some(compound));
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // A locked layer takes nothing.
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    let before = (undo_len(&s), s.doc().unwrap().doc.clone());
    assert!(s.execute("symbol.place", &json!({"name": name})).is_err());
    assert_eq!((undo_len(&s), &s.doc().unwrap().doc), (before.0, &before.1));
}

#[test]
fn hidden_instance_fill_does_not_tint_expanded_symbol_art() {
    for command in ["symbol.breakLink", "object.expand"] {
        let mut s = session();
        let source = rect(&mut s, 100.0, 50.0, 80.0, 40.0);
        s.execute("paint.setFill", &json!({"ids": [source.0], "color": "#0000ff"})).unwrap();
        let inst = NodeId(s.execute("symbol.new", &json!({"name": "Blue Box"})).unwrap()["id"].as_u64().unwrap());
        s.execute("appearance.addFill", &json!({"ids": [inst.0]})).unwrap();
        let fill = node(&s, inst).appearance.items.len() - 1;
        s.execute("appearance.setItem", &json!({"ids": [inst.0], "index": fill, "color": "#ff0000"})).unwrap();
        let center = |s: &Session| {
            let doc = s.doc().unwrap().doc.clone();
            vectorcraft_render::Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(140, 70)
        };
        let tinted = center(&s);
        assert!(tinted[0] > tinted[2], "the visible instance fill tints the symbol: {tinted:?}");
        s.execute("appearance.setItem", &json!({"ids": [inst.0], "index": fill, "visible": false})).unwrap();
        let original = center(&s);
        assert!(original[2] > original[0], "hiding the fill restores the blue symbol: {original:?}");

        let params = if command == "symbol.breakLink" { json!({"ids": [inst.0]}) } else { json!({"object": true, "fill": false, "stroke": false}) };
        s.execute(command, &params).unwrap();
        assert_eq!(center(&s), original, "{command} must keep the untinted colors");
    }
}

#[test]
fn break_link_then_update_redefines_all_instances() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    let other = NodeId(s.execute("symbol.place", &json!({"x": 300, "y": 200})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[inst]);
    let r = s.execute("symbol.breakLink", &json!({})).unwrap();
    let art = NodeId(r["ids"][0].as_u64().unwrap());
    // Make the art twice as wide, then redefine.
    s.execute("object.transform", &json!({"ids": [art.0], "matrix": [2, 0, 0, 1, -140, 0]})).ok();
    let w = bounds(&s, art).width();
    let r = s.execute("symbol.update", &json!({"name": name})).unwrap();
    let new_inst = NodeId(r["id"].as_u64().unwrap());
    assert!((bounds(&s, new_inst).width() - w).abs() < 1e-6);
    assert!((bounds(&s, other).width() - w).abs() < 1e-6, "other instances pick up the new size");
    assert!((bounds(&s, other).center().x - 300.0).abs() < 1e-6);
}

/// Redefine Symbol with `keepArt: true` updates the symbol and its instances from the selection,
/// and the selected art stays ordinary art in its place, with its ids, still selected; the result
/// has no instance id. One undo step takes the definition back. Without `keepArt`, or with false,
/// the art becomes an instance.
#[test]
fn redefine_with_keep_art_leaves_the_art_as_ordinary_art() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    let a = rect(&mut s, 20.0, 200.0, 60.0, 30.0);
    let b = rect(&mut s, 100.0, 200.0, 40.0, 50.0);
    let spot = |s: &Session, id: NodeId| s.doc().unwrap().doc.position(id).map(|(p, i, _)| (p, i));
    let before = (node(&s, a), node(&s, b), spot(&s, a), spot(&s, b));
    let symbol_art = |s: &Session| s.doc().unwrap().doc.symbols.iter().find(|x| x.name == name).map(|x| x.art.clone()).unwrap();
    let old_art = symbol_art(&s);
    let steps = s.doc().unwrap().history.undo.len();
    select(&mut s, &[a, b]);
    let r = s.execute("symbol.update", &json!({"name": name, "keepArt": true})).unwrap();
    assert_eq!(r, json!({"name": name, "id": null}));
    assert_eq!((node(&s, a), node(&s, b), spot(&s, a), spot(&s, b)), before, "the art is unchanged and in its place");
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b], "the art stays selected");
    let instances = |s: &Session| {
        let mut n = 0;
        s.doc().unwrap().doc.walk(|c| n += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
        n
    };
    assert_eq!(instances(&s), 1, "no new instance");
    // The instance shows the new art: the 120 × 50 pair.
    let w = bounds(&s, inst);
    assert!((w.width() - 120.0).abs() < 1e-6 && (w.height() - 50.0).abs() < 1e-6, "{w:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(symbol_art(&s), old_art, "undo takes the definition back");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!((bounds(&s, inst).width() - 120.0).abs() < 1e-6, "{:?}", bounds(&s, inst));
    // false, like no keepArt, makes the art an instance.
    for p in [json!({"name": name, "ids": [a.0], "keepArt": false}), json!({"name": name, "ids": [b.0]})] {
        let r = s.execute("symbol.update", &p).unwrap();
        let id = NodeId(r["id"].as_u64().expect("an instance id"));
        assert!(matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }), "{p}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![id], "{p}");
    }
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_none());
}

/// Redefine Symbol with `keepArt: true` and explicit ids keeps the named art selected only where
/// it can be selected: locked or hidden art is left out. A `keepArt` that is not true or false is
/// refused, with no change and no undo step.
#[test]
fn redefine_with_keep_art_selects_only_selectable_art_and_refuses_a_bad_switch() {
    let mut s = session();
    let (_, name, _) = make_symbol(&mut s);
    let a = rect(&mut s, 20.0, 200.0, 60.0, 30.0);
    let locked = rect(&mut s, 100.0, 200.0, 40.0, 50.0);
    let hidden = rect(&mut s, 200.0, 200.0, 40.0, 50.0);
    {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(locked).unwrap().locked = true;
        doc.node_mut(hidden).unwrap().visible = false;
    }
    for bad in [json!("true"), json!(1), json!([true])] {
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let e = s.execute("symbol.update", &json!({"name": name, "ids": [a.0], "keepArt": bad})).unwrap_err();
        assert!(e.to_string().contains("`keepArt` must be true or false"), "{bad}: {e}");
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "{bad}: the document is unchanged");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{bad}: no undo step");
    }
    select(&mut s, &[]);
    s.execute("symbol.update", &json!({"name": name, "ids": [a.0, locked.0, hidden.0], "keepArt": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a], "only the selectable art is selected");
    for id in [a, locked, hidden] {
        assert!(matches!(node(&s, id).kind, NodeKind::Path { .. }), "{id:?} stays ordinary art");
    }
}

/// The number of symbol instances in the document.
fn instance_count(s: &Session) -> usize {
    let mut n = 0;
    s.doc().unwrap().doc.walk(|c| n += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
    n
}

/// New Symbol with `keepArt: true` makes a symbol of the selection and makes it the current
/// symbol, and the selected art stays ordinary art in its place, with its ids, still selected; the
/// result has no instance id and nothing places the symbol. One undo step takes the symbol away
/// and redo makes it again. Without `keepArt`, or with false, the art becomes an instance.
#[test]
fn new_symbol_with_keep_art_leaves_the_art_as_ordinary_art() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 200.0, 60.0, 30.0);
    let b = rect(&mut s, 100.0, 200.0, 40.0, 50.0);
    let spot = |s: &Session, id: NodeId| s.doc().unwrap().doc.position(id).map(|(p, i, _)| (p, i));
    let before = (node(&s, a), node(&s, b), spot(&s, a), spot(&s, b));
    let steps = s.doc().unwrap().history.undo.len();
    select(&mut s, &[a, b]);
    let r = s.execute("symbol.new", &json!({"name": "Kept", "keepArt": true})).unwrap();
    assert_eq!((&r["name"], &r["id"]), (&json!("Kept"), &Value::Null), "{r}");
    assert_eq!((node(&s, a), node(&s, b), spot(&s, a), spot(&s, b)), before, "the art is unchanged and in its place");
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b], "the art stays selected");
    assert_eq!(instance_count(&s), 0, "no instance");
    let list = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!((&list["current"], &list["symbols"][0]["name"], &list["symbols"][0]["instances"]), (&json!("Kept"), &json!("Kept"), &json!(0)));
    // The symbol's art is the pair: an instance placed from it is 120 × 50.
    let placed = NodeId(s.execute("symbol.place", &json!({"name": "Kept"})).unwrap()["id"].as_u64().unwrap());
    let w = bounds(&s, placed);
    assert!((w.width() - 120.0).abs() < 1e-6 && (w.height() - 50.0).abs() < 1e-6, "{w:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "New Symbol is one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.symbols.is_empty(), "undo takes the symbol away");
    assert_eq!((node(&s, a), node(&s, b)), (before.0.clone(), before.1.clone()), "and leaves the art");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.execute("symbol.list", &json!({})).unwrap()["current"], json!("Kept"), "redo");
    assert_eq!(instance_count(&s), 0, "redo places no instance");
    // false, like no keepArt, makes the art an instance.
    for p in [json!({"name": "Plain", "ids": [a.0], "keepArt": false}), json!({"name": "Plain", "ids": [b.0]})] {
        let r = s.execute("symbol.new", &p).unwrap();
        let id = NodeId(r["id"].as_u64().expect("an instance id"));
        assert!(matches!(node(&s, id).kind, NodeKind::SymbolInstance { .. }), "{p}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![id], "{p}");
    }
    assert!(s.doc().unwrap().doc.node(a).is_none() && s.doc().unwrap().doc.node(b).is_none());
}

/// New Symbol with `keepArt: true` and explicit ids keeps the named art selected only where it
/// can be selected: locked or hidden art is left out. A symbol instance in the art stays the
/// instance it was. A `keepArt` that is not true or false is refused, with no symbol, no change and
/// no undo step.
#[test]
fn new_symbol_with_keep_art_selects_only_selectable_art_and_refuses_a_bad_switch() {
    let mut s = session();
    let (inst, _, _) = make_symbol(&mut s);
    let a = rect(&mut s, 20.0, 200.0, 60.0, 30.0);
    let locked = rect(&mut s, 100.0, 200.0, 40.0, 50.0);
    let hidden = rect(&mut s, 200.0, 200.0, 40.0, 50.0);
    {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(locked).unwrap().locked = true;
        doc.node_mut(hidden).unwrap().visible = false;
    }
    for bad in [json!("true"), json!(1), json!([true])] {
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let e = s.execute("symbol.new", &json!({"name": "Bad", "ids": [a.0], "keepArt": bad})).unwrap_err();
        assert!(e.to_string().contains("`keepArt` must be true or false"), "{bad}: {e}");
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "{bad}: the document is unchanged");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{bad}: no undo step");
    }
    select(&mut s, &[]);
    let symbols = s.doc().unwrap().doc.symbols.len();
    let ids = [a.0, locked.0, hidden.0, inst.0];
    s.execute("symbol.new", &json!({"name": "Kept", "ids": ids, "keepArt": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), symbols + 1);
    let selected = &s.doc().unwrap().selection.objects;
    assert!(selected.len() == 2 && selected.contains(&a) && selected.contains(&inst), "only the selectable art is selected: {selected:?}");
    for id in [a, locked, hidden] {
        assert!(matches!(node(&s, id).kind, NodeKind::Path { .. }), "{id:?} stays ordinary art");
    }
    assert!(matches!(node(&s, inst).kind, NodeKind::SymbolInstance { .. }), "the instance stays an instance");
    assert_eq!(instance_count(&s), 1, "no new instance");
}

/// Redefine Symbol gives the instances in opacity masks, the art of other symbols, graph designs, pattern
/// tiles and brushes the size of the new art, as it does those on the layers, in one undo step. Objects
/// that share an opacity mask go on sharing it.
#[test]
fn redefining_a_symbol_resizes_its_instances_in_stored_art() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{GraphDesign, OpacityMask, PatternDef, Symbol, swatches::walk_with_masks};
    let mut s = session();
    let dot = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap();
    let masked = [100.0, 160.0].map(|x| rect(&mut s, x, 20.0, 40.0, 40.0));
    let big = rect(&mut s, 200.0, 200.0, 90.0, 60.0);
    s.edit("Store Instances", |d, _| {
        let [mask, badge, bar, tile, spray] = std::array::from_fn(|_| {
            let xf = craft_geom::Affine::new([0.5, 0.0, 0.1, 0.25, 3.0, 4.0]);
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf })
        });
        let mask = OpacityMask::new(mask, true);
        for id in masked {
            d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
        }
        d.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false });
        d.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(bar) });
        vectorcraft_doc::pattern::add_pattern(d, PatternDef::new("Tile", vec![Arc::new(tile)]));
        let kind = BrushKind::Scatter(Scatter { art: spray, ..Default::default() });
        vectorcraft_brush::store(d, &[Brush { name: "Spray".into(), kind }]);
        Ok(())
    })
    .unwrap();
    // The transform of each instance of Dot: on the layer, in the two masks, and in the four definitions.
    let instances = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let library = vectorcraft_brush::library(d);
        let mut found = vec![];
        for art in d.art_roots().map(|n| &**n).chain(library.iter().flat_map(Brush::art)) {
            walk_with_masks(art, &mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
                    && symbol == "Dot"
                {
                    found.push(*xf);
                }
            });
        }
        found
    };
    let was = instances(&s);
    assert_eq!(was.len(), 7);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let now = instances(&s);
    assert_eq!(now.len(), 7);
    for (i, (was, now)) in was.iter().zip(&now).enumerate() {
        let wanted = (*was * craft_geom::Affine::scale_non_uniform(2.25, 1.5)).as_coeffs();
        for (a, b) in now.as_coeffs().into_iter().zip(wanted) {
            assert!((a - b).abs() < 1e-9, "instance {i}: {now:?}");
        }
    }
    let [first, second] = masked.map(|id| node(&s, id).extras().mask.as_ref().unwrap().art.clone());
    assert!(Arc::ptr_eq(&first, &second), "the mask is still shared");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(instances(&s), was);
}

/// An instance of symbol Dot at (100, 100), a square to the right of it, and a straight connector from the
/// instance's right port to the square's left one.
fn dot_wired_to_square(d: &mut Document) -> Vec<std::sync::Arc<Node>> {
    use craft_geom::{Affine, Point, Vec2};
    use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
    let xf = Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(0.4, 0.4);
    let dot = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
    let square = craft_geom::shapes::rectangle(Rect::new(200.0, 80.0, 240.0, 120.0));
    let square = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
    let route = Route::Straight.path(Point::new(120.0, 100.0), Point::new(200.0, 100.0), Vec2::ZERO, Vec2::ZERO);
    let mut wire = Node::path(d.alloc_id(), route, vectorcraft_doc::Appearance::default_art());
    wire.extras_mut().connector = Some(Connector {
        route: Route::Straight,
        start: Some(Binding { object: dot.id, port: Port::Right }),
        end: Some(Binding { object: square.id, port: Port::Left }),
        keep_copied_route: false,
    });
    [dot, square, wire].map(std::sync::Arc::new).into()
}

/// The first and last points of each connector of `s`: in the layers with their opacity masks, in the art of
/// symbols, graph designs and patterns, and in brushes.
fn wire_ends(s: &Session) -> Vec<[craft_geom::Point; 2]> {
    let d = &s.doc().unwrap().doc;
    let library = vectorcraft_brush::library(d);
    let mut found = vec![];
    for art in d.art_roots().map(|n| &**n).chain(library.iter().flat_map(vectorcraft_brush::Brush::art)) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if n.extras().connector.is_some() {
                let anchors = &n.path_data().unwrap().subpaths[0].anchors;
                found.push([anchors.first().unwrap().p, anchors.last().unwrap().p]);
            }
        });
    }
    found
}

/// A session with symbol Dot, a 40 × 40 square, and [`dot_wired_to_square`] on the layer, in two objects that
/// share an opacity mask, and in the art of symbol Badge, a graph design, a pattern and a brush. In symbol
/// Outer, a connector from a free point ends at the left port of an instance of Badge. Returns the instance on
/// the layer and the two masked objects.
fn stored_wires() -> (Session, NodeId, [NodeId; 2]) {
    use craft_geom::{Affine, Point, Vec2};
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::connector::{Binding, Connector, Port, Route};
    use vectorcraft_doc::{GraphDesign, OpacityMask, PatternDef, Symbol};
    let mut s = session();
    let dot = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap();
    let masked = [100.0, 160.0].map(|x| rect(&mut s, x, 200.0, 40.0, 40.0));
    let on_layer = s
        .edit("Store Connectors", |d, _| {
            let layer = d.layers[0].id;
            let on_layer = dot_wired_to_square(d);
            let instance = on_layer[0].id;
            for part in on_layer {
                d.insert(Some(layer), usize::MAX, Arc::unwrap_or_clone(part))?;
            }
            let [mask, badge, bar, spray] = std::array::from_fn(|_| {
                let parts = dot_wired_to_square(d);
                Node::group(d.alloc_id(), parts)
            });
            let mask = OpacityMask::new(mask, true);
            for id in masked {
                d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
            }
            let held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            let route = Route::Straight.path(Point::new(0.0, 100.0), Point::new(80.0, 100.0), Vec2::ZERO, Vec2::ZERO);
            let mut wire = Node::path(d.alloc_id(), route, vectorcraft_doc::Appearance::default_art());
            let end = Some(Binding { object: held.id, port: Port::Left });
            wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end, keep_copied_route: false });
            let outer = Node::group(d.alloc_id(), vec![Arc::new(held), Arc::new(wire)]);
            // Outer comes before the symbol whose size its connector depends on.
            for (name, art) in [("Outer", outer), ("Badge", badge)] {
                d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
            }
            d.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(bar) });
            let tile = dot_wired_to_square(d);
            vectorcraft_doc::pattern::add_pattern(d, PatternDef::new("Tile", tile));
            let kind = BrushKind::Scatter(Scatter { art: spray, ..Default::default() });
            vectorcraft_brush::store(d, &[Brush { name: "Spray".into(), kind }]);
            Ok(instance)
        })
        .unwrap();
    (s, on_layer, masked)
}

/// Every connector of [`stored_wires`] starts at the right port that the instance on the layer has now, and the
/// one in Outer ends as far to the left of the instances' middle. Returns that port.
fn assert_wires_on_ports(s: &Session, on_layer: NodeId) -> craft_geom::Point {
    use vectorcraft_doc::connector::{Binding, Port};
    let d = &s.doc().unwrap().doc;
    let (right, _) = Binding { object: on_layer, port: Port::Right }.resolve(d, &d.symbol_boxes()).unwrap();
    let wires = wire_ends(s);
    assert_eq!(wires.len(), 8);
    let mut outside = 0;
    for (i, [start, end]) in wires.into_iter().enumerate() {
        let free = start.x == 0.0;
        outside += usize::from(free);
        let left = craft_geom::Point::new(200.0 - right.x, right.y);
        let wanted = if free { [craft_geom::Point::new(0.0, 100.0), left] } else { [right, craft_geom::Point::new(200.0, 100.0)] };
        assert!(start.distance(wanted[0]) < 1e-6 && end.distance(wanted[1]) < 1e-6, "connector {i}: {start:?} to {end:?}, not {wanted:?}");
    }
    assert_eq!(outside, 1);
    right
}

/// Redefine Symbol moves the ports of the symbol's instances, and the connectors attached to them follow in
/// opacity masks, the art of other symbols, graph designs, patterns and brushes, as those on the layers do.
/// A symbol that holds such an instance gets larger, and a connector to it follows too. Undo puts all of them
/// back.
#[test]
fn redefining_a_symbol_routes_the_connectors_in_stored_art_again() {
    let (mut s, on_layer, masked) = stored_wires();
    let was = wire_ends(&s);
    let before = assert_wires_on_ports(&s, on_layer);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let after = assert_wires_on_ports(&s, on_layer);
    assert!(after.x > before.x + 1.0, "the wider art moves the port: {after:?}");
    let [first, second] = masked.map(|id| node(&s, id).extras().mask.as_ref().unwrap().art.clone());
    assert!(std::sync::Arc::ptr_eq(&first, &second), "the mask is still shared");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(wire_ends(&s), was);
}

/// An edit of a symbol's art in symbol editing mode takes the connectors in stored art along at once.
#[test]
fn editing_a_symbol_routes_the_connectors_in_stored_art_again() {
    let (mut s, on_layer, _) = stored_wires();
    let before = assert_wires_on_ports(&s, on_layer);
    let placed = s.execute("symbol.place", &json!({"name": "Dot", "x": 300, "y": 250})).unwrap();
    s.execute("symbol.edit", &json!({"id": placed["id"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let square = d.node(d.symbol_edit.as_ref().unwrap().layer).unwrap().children().unwrap()[0].id;
    s.execute("object.scale", &json!({"ids": [square.0], "sx": 200, "sy": 100})).unwrap();
    let after = assert_wires_on_ports(&s, on_layer);
    assert!(after.x > before.x + 1.0, "the wider art moves the port: {after:?}");
}

/// A session with symbol Dot, a 40 × 40 square, and symbol Hub, which holds an instance of Dot with its right
/// port at (104, 100) and the objects that `parts` makes for the id of that instance. The edit that stores Hub
/// routes its connectors to their ports.
fn session_with_hub(parts: impl FnOnce(&mut Document, NodeId) -> Vec<std::sync::Arc<Node>>) -> Session {
    use craft_geom::Affine;
    let mut s = session();
    let dot = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap();
    s.edit("Store Connectors", |d, _| {
        let xf = Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(0.4, 0.4);
        let dot = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
        let mut children = parts(d, dot.id);
        children.insert(0, std::sync::Arc::new(dot));
        let hub = Node::group(d.alloc_id(), children);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Hub".into(), art: std::sync::Arc::new(hub), dynamic: false });
        Ok(())
    })
    .unwrap();
    s
}

/// A straight connector between two x positions at y 100, with the objects and ports its ends are attached to.
fn level_wire(d: &mut Document, [from, to]: [f64; 2], ends: [Option<(NodeId, vectorcraft_doc::connector::Port)>; 2]) -> std::sync::Arc<Node> {
    use craft_geom::{Point, Vec2};
    use vectorcraft_doc::connector::{Binding, Connector, Route};
    let route = Route::Straight.path(Point::new(from, 100.0), Point::new(to, 100.0), Vec2::ZERO, Vec2::ZERO);
    let mut wire = Node::path(d.alloc_id(), route, vectorcraft_doc::Appearance::default_art());
    let [start, end] = ends.map(|end| end.map(|(object, port)| Binding { object, port }));
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start, end, keep_copied_route: false });
    std::sync::Arc::new(wire)
}

/// The compound path `id` of the one path `child`.
fn compound_of(id: NodeId, child: std::sync::Arc<Node>) -> std::sync::Arc<Node> {
    let kind = NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero };
    std::sync::Arc::new(Node::new(id, kind))
}

/// In the art of a symbol, a connector attached to a compound path follows when the connector in that path
/// follows a redefined symbol. When it is in a compound path itself, a connector attached to that one follows
/// too.
#[test]
fn a_connector_to_a_compound_path_follows_the_connector_in_it() {
    use vectorcraft_doc::connector::Port;
    let mut s = session_with_hub(|d, dot| {
        let (first, second) = (d.alloc_id(), d.alloc_id());
        let to_dot = level_wire(d, [20.0, 120.0], [None, Some((dot, Port::Right))]);
        let to_first = level_wire(d, [120.0, 300.0], [Some((first, Port::Right)), None]);
        let to_second = level_wire(d, [120.0, 400.0], [Some((second, Port::Left)), None]);
        vec![compound_of(first, to_dot), compound_of(second, to_first), to_second]
    });
    let ends = |s: &Session| {
        let wires = wire_ends(s);
        let [first, second, third] = wires[..] else { panic!("three connectors: {wires:?}") };
        assert_eq!([first[0].x, second[1].x, third[1].x], [20.0, 300.0, 400.0], "the free ends stay");
        assert!(first[1].distance(second[0]) < 1e-6 && first[1].distance(third[0]) < 1e-6, "{wires:?}");
        first[1].x
    };
    let was = ends(&s);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let now = ends(&s);
    assert!(now > was + 1.0, "the wider art moves the port: {was} to {now}");
}

/// A chain of compound paths in a symbol, each with a connector to the one before it, follows a redefined symbol
/// to its last connector, also when the chain is longer than symbols can be nested.
#[test]
fn a_long_chain_of_connectors_in_compound_paths_follows_to_its_end() {
    use vectorcraft_doc::connector::Port;
    let links = vectorcraft_doc::depth::MAX_DRAWN_DEPTH + 12;
    let mut s = session_with_hub(|d, dot| {
        let mut before = d.alloc_id();
        let mut parts = vec![compound_of(before, level_wire(d, [120.0, 300.0], [Some((dot, Port::Right)), None]))];
        for _ in 1..links {
            let id = d.alloc_id();
            parts.push(compound_of(id, level_wire(d, [120.0, 300.0], [Some((before, Port::Left)), None])));
            before = id;
        }
        parts
    });
    let was = wire_ends(&s)[0][0].x;
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let wires = wire_ends(&s);
    assert_eq!(wires.len(), links);
    assert!(wires[0][0].x > was + 1.0, "the wider art moves the port: {was} to {:?}", wires[0]);
    let behind = wires.iter().position(|wire| wire[0].distance(wires[0][0]) > 1e-6);
    assert_eq!(behind, None, "each connector starts at the port of the instance");
}

/// An Objects on Path group of the one object `member`, which is placed at the start of the connector `guide`.
fn on_path_of(d: &mut Document, guide: std::sync::Arc<Node>, member: Node) -> std::sync::Arc<Node> {
    use vectorcraft_doc::objects_on_path::{CENTER, ObjectsOnPath};
    let record = ObjectsOnPath::new(guide.id, &[&member], CENTER, 0.0);
    let mut group = Node::group(d.alloc_id(), vec![guide, std::sync::Arc::new(member)]);
    group.extras_mut().objects_on_path = Some(Box::new(record));
    std::sync::Arc::new(group)
}

/// In the art of a symbol, the objects of an Objects on Path group whose path is a connector follow it when it
/// follows a redefined symbol, and so does a connector attached to one of them.
#[test]
fn objects_on_a_connector_in_stored_art_follow_its_new_route() {
    use vectorcraft_doc::connector::Port;
    // Where the guide starts, with the square's middle there and the other connector at its right side.
    let start = |s: &Session| {
        let hub = &s.doc().unwrap().doc.symbol("Hub").unwrap().art;
        let square = hub.children().unwrap()[1].children().unwrap()[1].geometric_bounds().unwrap();
        let wires = wire_ends(s);
        let [guide, other] = wires[..] else { panic!("two connectors: {wires:?}") };
        assert!(square.center().distance(guide[0]) < 1e-6, "{square:?} on {guide:?}");
        assert!((square.width() - 20.0).abs() < 1e-6 && (square.height() - 20.0).abs() < 1e-6, "{square:?} keeps its size");
        assert!(other[0].distance(craft_geom::Point::new(square.x1, 100.0)) < 1e-6, "{other:?} at {square:?}");
        assert!((guide[1].x - 300.0).abs() < 1e-6 && (other[1].x - 400.0).abs() < 1e-6, "the free ends stay: {wires:?}");
        guide[0].x
    };
    // Hub is drawn at the size of its art, and three times as high.
    for size in [(20.0, 20.0), (20.0, 60.0)] {
        let mut s = session_with_hub(|d, dot| {
            vectorcraft_flatten::symbols::set_natural_size(d, "Hub", Some(size));
            let guide = level_wire(d, [120.0, 300.0], [Some((dot, Port::Right)), None]);
            let square = craft_geom::shapes::rectangle(Rect::new(110.0, 90.0, 130.0, 110.0));
            let square = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
            let to_square = level_wire(d, [130.0, 400.0], [Some((square.id, Port::Right)), None]);
            vec![on_path_of(d, guide, square), to_square]
        });
        let was = start(&s);
        let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
        s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
        let now = start(&s);
        assert!(now > was + 1.0, "{size:?}, the wider art moves the port: {was} to {now}");
    }
}

/// In the art of a symbol, a connector that is placed along another connector goes back to its port when the
/// other one follows a redefined symbol.
#[test]
fn a_connector_placed_on_a_connector_in_stored_art_stays_on_its_port() {
    use vectorcraft_doc::connector::Port;
    let mut s = session_with_hub(|d, dot| {
        let guide = level_wire(d, [120.0, 300.0], [Some((dot, Port::Right)), None]);
        let square = craft_geom::shapes::rectangle(Rect::new(90.0, 90.0, 110.0, 110.0));
        let square = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
        let member = level_wire(d, [110.0, 130.0], [Some((square.id, Port::Right)), None]);
        vec![on_path_of(d, guide, std::sync::Arc::unwrap_or_clone(member)), std::sync::Arc::new(square)]
    });
    let was = wire_ends(&s);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let now = wire_ends(&s);
    assert_eq!((was.len(), now.len()), (2, 2));
    assert!(now[0][0].x > was[0][0].x + 1.0, "the wider art moves the port: {was:?} to {now:?}");
    assert!((now[1][1].x - was[1][1].x).abs() > 1.0, "the other connector is placed again: {was:?} to {now:?}");
    assert!((was[1][0].x - 110.0).abs() < 1e-6 && (now[1][0].x - 110.0).abs() < 1e-6, "on its port: {was:?} to {now:?}");
}

/// In the art of a symbol, a connector whose bound end and guide both follow a redefined symbol moves along the
/// guide before its bound end is routed, so its free end moves as far as the guide does.
#[test]
fn a_connector_placed_on_a_connector_in_stored_art_moves_its_free_end_with_the_guide() {
    use craft_geom::{Anchor, Point};
    use vectorcraft_doc::connector::{Binding, Port};
    let mut s = session_with_hub(|d, dot| {
        let right = 100.0 + 0.4 * vectorcraft_doc::SYMBOL_HALF;
        let guide = level_wire(d, [right, 300.0], [Some((dot, Port::Right)), None]);
        let member = level_wire(d, [right, right + 10.0], [Some((dot, Port::Right)), None]);
        let mut member = std::sync::Arc::unwrap_or_clone(member);
        // The member doubles back so its center and its bound end both start at the port.
        member.path_data_mut().unwrap().subpaths[0].anchors.insert(1, Anchor::corner(Point::new(right - 10.0, 100.0)));
        vec![on_path_of(d, guide, member)]
    });
    let endpoints = |s: &Session| {
        let wires = wire_ends(s);
        let [guide, member] = wires[..] else { panic!("two connectors: {wires:?}") };
        (guide[0], member)
    };
    let (guide_before, member_before) = endpoints(&s);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let (guide_after, member_after) = endpoints(&s);
    let d = &s.doc().unwrap().doc;
    let dot = &d.symbol("Hub").unwrap().art.children().unwrap()[0];
    let (port, _) = Binding { object: dot.id, port: Port::Right }.resolve_on(dot, &d.symbol_boxes()).unwrap();
    let shift = guide_after - guide_before;
    assert!(shift.x > 1.0, "the wider art moves the port: {guide_before:?} to {guide_after:?}");
    assert!(guide_after.distance(port) < 1e-6, "the guide starts at the port: {guide_after:?}, {port:?}");
    assert!(member_after[0].distance(port) < 1e-6, "the bound end follows the port: {member_after:?}, {port:?}");
    assert!(member_after[1].distance(member_before[1] + shift) < 1e-6, "the free end follows the guide: {member_before:?} to {member_after:?}");
    let drawn: Vec<usize> = hub_wires(&s).values().map(|path| path.subpaths[0].anchors.len()).collect();
    assert_eq!(drawn, [2, 3], "the member was moved without a turn and still doubles back");
}

/// The connectors in the art of symbol Hub, by id, each with its path.
fn hub_wires(s: &Session) -> std::collections::BTreeMap<NodeId, craft_geom::PathData> {
    let mut found = std::collections::BTreeMap::new();
    s.doc().unwrap().doc.symbol("Hub").unwrap().art.walk(&mut |n| {
        if n.extras().connector.is_some() {
            found.insert(n.id, n.path_data().unwrap().clone());
        }
    });
    found
}

/// The route of connector `id` in the art of Hub between its ports as they are now. A free end is where it is.
fn hub_route(s: &Session, id: NodeId) -> craft_geom::PathData {
    use craft_geom::Vec2;
    let d = &s.doc().unwrap().doc;
    let mut nodes = std::collections::HashMap::new();
    d.symbol("Hub").unwrap().art.walk(&mut |n| {
        nodes.insert(n.id, n);
    });
    let connector = nodes[&id].extras().connector.unwrap();
    let anchors = &nodes[&id].path_data().unwrap().subpaths[0].anchors;
    let boxes = d.symbol_boxes();
    let [(a, a_dir), (b, b_dir)] = [(connector.start, anchors.first().unwrap().p), (connector.end, anchors.last().unwrap().p)]
        .map(|(end, at)| end.map_or((at, Vec2::ZERO), |end| end.resolve_on(nodes[&end.object], &boxes).unwrap()));
    connector.route.path(a, b, a_dir, b_dir)
}

/// How far the points and handles of `a` are from those of `b` at most.
fn path_distance(a: &craft_geom::PathData, b: &craft_geom::PathData) -> f64 {
    let (a, b) = (&a.subpaths[0].anchors, &b.subpaths[0].anchors);
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).flat_map(|(a, b)| [a.p.distance(b.p), a.h_in.distance(b.h_in), a.h_out.distance(b.h_out)]).fold(0.0, f64::max)
}

/// Hub with two connectors to the top port of Dot, each the guide of one object that is placed at its start and
/// turns there about a port: an instance of symbol Pin, which has a curved connector on that port, and an elbow
/// connector, which starts at a square. Returns the ids of the curved and the elbow connector.
fn hub_with_turning_ports() -> (Session, [NodeId; 2]) {
    use craft_geom::{Affine, Point, Vec2};
    use std::sync::Arc;
    use vectorcraft_doc::connector::{Port, Route};
    let mut ids = [NodeId(0); 2];
    let s = session_with_hub(|d, dot| {
        let pin = vectorcraft_doc::Symbol { name: "Pin".into(), ..d.symbol("Dot").unwrap().clone() };
        d.symbols.push(pin);
        let wire = |d: &mut Document, route: Route, [from, to]: [Point; 2], start: (NodeId, Port)| {
            let mut wire = Arc::unwrap_or_clone(level_wire(d, [from.x, to.x], [Some(start), None]));
            *wire.path_data_mut().unwrap() = route.path(from, to, Vec2::ZERO, Vec2::ZERO);
            wire.extras_mut().connector.as_mut().unwrap().route = route;
            wire
        };
        // The object is on the guide with the reference point `pivot` of its bounds.
        let on_guide = |d: &mut Document, from: f64, member: Node, pivot: u8| {
            let mut guide = Arc::unwrap_or_clone(level_wire(d, [from, 100.0], [None, Some((dot, Port::Top))]));
            guide.transform(Affine::translate((0.0, -4.0)), false);
            let mut group = Arc::unwrap_or_clone(on_path_of(d, Arc::new(guide), member));
            group.extras_mut().objects_on_path.as_mut().unwrap().pivot = pivot;
            Arc::new(group)
        };
        let xf = Affine::translate((46.0, 96.0)) * Affine::scale_non_uniform(0.4, 0.4);
        let pin = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pin".into(), xf });
        let curved = wire(d, Route::Curved, [Point::new(10.0, 10.0), Point::new(300.0, 200.0)], (pin.id, Port::Right));
        let square = craft_geom::shapes::rectangle(Rect::new(15.0, 91.0, 25.0, 101.0));
        let square = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
        let elbow = wire(d, Route::Elbow, [Point::new(20.0, 96.0), Point::new(60.0, 116.0)], (square.id, Port::Center));
        ids = [curved.id, elbow.id];
        vec![on_guide(d, 50.0, pin, 5), Arc::new(curved), on_guide(d, 20.0, elbow, 0), Arc::new(square)]
    });
    (s, ids)
}

/// In the art of a symbol, a port that stays where it is but turns with an object on a connector takes the
/// curve of a connector there along, and an elbow connector that is turned about its own port gets upright legs
/// again, as on the layers. One that keeps the route of its copy does so until its port moves away.
#[test]
fn a_port_that_turns_in_place_in_stored_art_routes_its_connector_again() {
    for keep in [false, true] {
        let (mut s, wires) = hub_with_turning_ports();
        s.edit("Keep Routes", |d, _| {
            fn keep_routes(n: &mut Node, wires: &[NodeId], keep: bool) {
                if wires.contains(&n.id) {
                    n.extras_mut().connector.as_mut().unwrap().keep_copied_route = keep;
                }
                n.children_mut().into_iter().flatten().for_each(|c| keep_routes(std::sync::Arc::make_mut(c), wires, keep));
            }
            let hub = d.symbols.iter_mut().find(|symbol| symbol.name == "Hub").unwrap();
            keep_routes(std::sync::Arc::make_mut(&mut hub.art), &wires, keep);
            Ok(())
        })
        .unwrap();
        let was = hub_wires(&s);
        for id in wires {
            assert!(path_distance(&was[&id], &hub_route(&s, id)) < 1e-6, "on its route at first: {:?}", was[&id]);
        }
        let tall = rect(&mut s, 300.0, 200.0, 40.0, 120.0);
        s.execute("symbol.update", &json!({"name": "Dot", "ids": [tall.0], "keepArt": true})).unwrap();
        let now = hub_wires(&s);
        for id in wires {
            let (was, now, route) = (&was[&id], &now[&id], hub_route(&s, id));
            assert!(was.subpaths[0].anchors[0].p.distance(now.subpaths[0].anchors[0].p) < 1e-6, "the port stays: {was:?} to {now:?}");
            assert_eq!(path_distance(now, &route) < 1e-6, !keep, "keep: {keep}, {now:?}, routed {route:?}");
        }
        let curved = wires[0];
        assert_eq!(path_distance(&was[&curved], &now[&curved]) < 1e-6, keep, "keep: {keep}, {was:?} to {now:?}");
        // Another edit of the symbol that changes no port leaves the routes as they are.
        s.execute("symbol.update", &json!({"name": "Dot", "ids": [tall.0], "keepArt": true})).unwrap();
        assert_eq!(hub_wires(&s), now, "keep: {keep}");
    }
}

/// A connector keeps its drawn path when its guide and port move together, with either value of `keep_copied_route`.
#[test]
fn a_connector_that_follows_its_port_along_a_guide_keeps_its_drawn_path() {
    use craft_geom::{Affine, Point, Vec2};
    use std::sync::Arc;
    use vectorcraft_doc::connector::{Binding, Port, Route};
    // Two instances of Dot and a connector between their top ports, along which `member` is placed at the first.
    fn between_dots(d: &mut Document, first: NodeId, member: impl FnOnce(&mut Document) -> (Node, u8)) -> [Arc<Node>; 2] {
        let xf = Affine::translate((200.0, 100.0)) * Affine::scale_non_uniform(0.4, 0.4);
        let second = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
        let mut guide = Arc::unwrap_or_clone(level_wire(d, [100.0, 200.0], [Some((first, Port::Top)), Some((second.id, Port::Top))]));
        guide.transform(Affine::translate((0.0, -4.0)), false);
        let (member, pivot) = member(d);
        let mut group = Arc::unwrap_or_clone(on_path_of(d, Arc::new(guide), member));
        group.extras_mut().objects_on_path.as_mut().unwrap().pivot = pivot;
        [second, group].map(Arc::new)
    }
    for keep in [true, false] {
        let (mut wire, mut badge) = (NodeId(0), NodeId(0));
        let mut s = session_with_hub(|d, dot| {
            // The square on the connector in Badge is the top of its art.
            let xf = Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(0.4, 0.4);
            let first = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
            let mut parts = between_dots(d, first.id, |d| {
                let square = craft_geom::shapes::rectangle(Rect::new(90.0, 86.0, 110.0, 106.0));
                (Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art()), 4)
            })
            .to_vec();
            parts.push(Arc::new(first));
            let art = Arc::new(Node::group(d.alloc_id(), parts));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
            // The top port of the instance of Badge is where the connector in Hub starts.
            let mut held = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            let end = Binding { object: held.id, port: Port::Top };
            let (top, _) = end.resolve_on(&held, &d.symbol_boxes()).unwrap();
            held.transform(Affine::translate(Point::new(100.0, 96.0) - top), false);
            badge = held.id;
            let mut parts = between_dots(d, dot, |d| {
                let mut member = Arc::unwrap_or_clone(level_wire(d, [100.0, 140.0], [Some((held.id, Port::Top)), None]));
                // Give the straight connector a bent path whose top-left corner is at its port.
                *member.path_data_mut().unwrap() = Route::Elbow.path(Point::new(100.0, 96.0), Point::new(140.0, 120.0), Vec2::ZERO, Vec2::ZERO);
                member.extras_mut().connector.as_mut().unwrap().keep_copied_route = keep;
                wire = member.id;
                (member, 0)
            })
            .to_vec();
            parts.push(Arc::new(held));
            parts
        });
        let was = hub_wires(&s)[&wire].clone();
        let route = hub_route(&s, wire);
        let (drawn, routed) = (&was.subpaths[0].anchors, &route.subpaths[0].anchors);
        assert!(drawn[0].p.distance(routed[0].p) < 1e-6, "starts on its port with keep_copied_route = {keep}");
        assert_ne!(drawn.len(), routed.len(), "starts with a different path with keep_copied_route = {keep}");
        let tall = rect(&mut s, 300.0, 200.0, 40.0, 120.0);
        s.execute("symbol.update", &json!({"name": "Dot", "ids": [tall.0], "keepArt": true})).unwrap();
        let now = hub_wires(&s)[&wire].clone();
        let d = &s.doc().unwrap().doc;
        let held = d.symbol("Hub").unwrap().art.children().unwrap().iter().find(|c| c.id == badge).unwrap();
        let (port, _) = Binding { object: badge, port: Port::Top }.resolve_on(held, &d.symbol_boxes()).unwrap();
        assert!(
            (port.y - 88.0).abs() < 1e-6 && now.subpaths[0].anchors[0].p.distance(port) < 1e-6,
            "on its port with keep_copied_route = {keep}: {port:?}, {now:?}"
        );
        let moved = was.transformed(Affine::translate((0.0, -8.0)));
        assert!(path_distance(&moved, &now) < 1e-6, "keep_copied_route = {keep}: {was:?} to {now:?}");
    }
}

/// A connector in stored art that was turned with that art keeps its drawn path when a symbol changes and its
/// ports do not.
#[test]
fn a_connector_drawn_turned_in_stored_art_keeps_its_path_while_its_ports_stay() {
    use craft_geom::{Anchor, Point};
    use vectorcraft_doc::connector::Port;
    let mut s = session_with_hub(|d, dot| {
        let mut wire = std::sync::Arc::unwrap_or_clone(level_wire(d, [104.0, 300.0], [Some((dot, Port::Right)), None]));
        wire.path_data_mut().unwrap().subpaths[0].anchors.insert(1, Anchor::corner(Point::new(200.0, 130.0)));
        vec![std::sync::Arc::new(wire)]
    });
    let was = hub_wires(&s);
    assert_eq!(was.values().next().unwrap().subpaths[0].anchors.len(), 3, "the path as drawn: {was:?}");
    let other = rect(&mut s, 300.0, 200.0, 40.0, 120.0);
    s.execute("symbol.new", &json!({"name": "Other", "ids": [other.0]})).unwrap();
    assert_eq!(hub_wires(&s), was);
}

/// A connector in stored art that is the path of an object it is attached to keeps its route, because it would
/// move its own port.
#[test]
fn a_connector_attached_to_an_object_on_it_keeps_its_route_in_stored_art() {
    use vectorcraft_doc::connector::Port;
    let mut s = session_with_hub(|d, _| {
        let xf = craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::scale_non_uniform(0.4, 0.4);
        let member = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf });
        let guide = level_wire(d, [120.0, 300.0], [Some((member.id, Port::Right)), None]);
        vec![on_path_of(d, guide, member)]
    });
    let was = wire_ends(&s);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    assert_eq!(wire_ends(&s), was);
}

/// Connectors in two compound paths of a symbol, each attached to the other compound path, do not follow one
/// another. The end on an instance still follows the redefined symbol, and the other end stays where it is, here
/// away from its port.
#[test]
fn connectors_attached_in_a_circle_follow_only_the_instance() {
    use vectorcraft_doc::connector::Port;
    let mut s = session_with_hub(|d, dot| {
        let (first, second) = (d.alloc_id(), d.alloc_id());
        let to_second = level_wire(d, [120.0, 60.0], [Some((dot, Port::Right)), Some((second, Port::Left))]);
        let to_first = level_wire(d, [120.0, 40.0], [Some((first, Port::Right)), None]);
        vec![compound_of(first, to_second), compound_of(second, to_first)]
    });
    let was = wire_ends(&s);
    let big = rect(&mut s, 300.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let now = wire_ends(&s);
    assert_eq!((was.len(), now.len()), (2, 2));
    assert!(now[0][0].x > was[0][0].x + 1.0, "the wider art moves the port: {was:?} to {now:?}");
    assert!(now[0][1].distance(was[0][1]) < 1e-6, "{was:?} to {now:?}");
    assert_eq!(now[1], was[1], "the connector on the other compound path stays");
}

/// A connector on the outside of a symbol's art follows a redefined symbol, and that changes the size of the
/// symbol it is in. A connector on the layer that is attached to an instance of it follows, and an inline
/// graphic of it takes the new size.
#[test]
fn a_new_route_in_a_symbol_moves_what_depends_on_the_size_of_the_symbol() {
    use vectorcraft_doc::connector::{Binding, Port};
    let mut s = session();
    let square = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    let dot = s.execute("symbol.new", &json!({"name": "Dot", "ids": [square.0]})).unwrap()["id"].clone();
    let inner = s.execute("connector.create", &json!({"start": [20, 40], "end": {"object": dot, "port": "right"}})).unwrap()["id"].clone();
    let badge = s.execute("symbol.new", &json!({"name": "Badge", "ids": [dot, inner]})).unwrap()["id"].clone();
    let badge = NodeId(badge.as_u64().unwrap());
    let wire = s.execute("connector.create", &json!({"start": [300, 40], "end": {"object": badge.0, "port": "right"}})).unwrap()["id"].clone();
    let wire = NodeId(wire.as_u64().unwrap());
    let text = s.execute("text.create", &json!({"x": 20, "y": 250, "text": "ab", "size": 20})).unwrap()["id"].clone();
    let text = NodeId(text.as_u64().unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Badge", "scale": 1})).unwrap();
    // The right port of the instance of Badge, where the connector ends, and the width of the inline graphic.
    let measured = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let (port, _) = Binding { object: badge, port: Port::Right }.resolve(d, &d.symbol_boxes()).unwrap();
        let end = node(s, wire).path_data().unwrap().subpaths[0].anchors.last().unwrap().p;
        assert!(end.distance(port) < 1e-6, "the connector ends at {end:?}, not at the port {port:?}");
        let NodeKind::Text(t) = node(s, text).kind else { panic!("not text") };
        (port.x, t.runs.iter().find_map(|r| r.inline.as_ref()).unwrap().bounds.unwrap().width())
    };
    let was = measured(&s);
    // The connector in Badge reaches to the right port of Dot, which moves to the left.
    let narrow = rect(&mut s, 300.0, 200.0, 20.0, 40.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [narrow.0], "keepArt": true})).unwrap();
    let now = measured(&s);
    assert!(now.0 < was.0 - 1.0 && now.1 < was.1 - 1.0, "{was:?} to {now:?}");
}

/// The id in the result of a command.
fn made(r: Value) -> NodeId {
    NodeId(r["id"].as_u64().unwrap())
}

/// A connector on the layer from `start` to the right port of the object `to`.
fn wire_to_right(s: &mut Session, start: [i32; 2], to: NodeId) -> NodeId {
    made(s.execute("connector.create", &json!({"start": start, "end": {"object": to.0, "port": "right"}})).unwrap())
}

/// A session with an instance of symbol Badge, which holds a square of symbol Dot from x 80 to x 120 and a
/// connector from x 20 to its right port. [`redefine_dot`] makes Badge narrower.
fn session_with_badge() -> (Session, NodeId) {
    let mut s = session();
    let square = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    let dot = made(s.execute("symbol.new", &json!({"name": "Dot", "ids": [square.0]})).unwrap());
    let inner = wire_to_right(&mut s, [20, 40], dot);
    let badge = made(s.execute("symbol.new", &json!({"name": "Badge", "ids": [dot.0, inner.0]})).unwrap());
    (s, badge)
}

/// Redefine symbol Dot as a square of half its width.
fn redefine_dot(s: &mut Session) {
    let narrow = rect(s, 300.0, 200.0, 20.0, 40.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [narrow.0], "keepArt": true})).unwrap();
}

/// The right port of the object `to` on the layers, where the connector `wire` ends.
fn port_with_wire(s: &Session, wire: NodeId, to: NodeId) -> craft_geom::Point {
    use vectorcraft_doc::connector::{Binding, Port};
    let d = &s.doc().unwrap().doc;
    let (port, _) = Binding { object: to, port: Port::Right }.resolve(d, &d.symbol_boxes()).unwrap();
    let end = node(s, wire).path_data().unwrap().subpaths[0].anchors.last().unwrap().p;
    assert!(end.distance(port) < 1e-6, "the connector ends at {end:?}, not at the port {port:?}");
    port
}

/// A new route in symbol Badge changes its size, and with it the type in symbol Label that Badge is an inline
/// graphic in. A connector on the layer that is attached to an instance of Label follows without a symbol
/// being edited.
#[test]
fn a_new_route_in_a_symbol_moves_a_connector_to_type_with_the_symbol_in_it() {
    let (mut s, _) = session_with_badge();
    let text = made(s.execute("text.create", &json!({"x": 20, "y": 250, "text": "ab", "size": 20})).unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Badge", "scale": 1})).unwrap();
    let label = made(s.execute("symbol.new", &json!({"name": "Label", "ids": [text.0]})).unwrap());
    let wire = wire_to_right(&mut s, [380, 40], label);
    let was = port_with_wire(&s, wire, label);
    redefine_dot(&mut s);
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    let now = port_with_wire(&s, wire, label);
    assert!(now.distance(was) > 1.0, "{was:?} to {now:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(port_with_wire(&s, wire, label), was);
}

/// In the art of a symbol, a Shaper Group with a connector among its originals is made again from the route that
/// the connector gets when a symbol is redefined. Its faces and strokes keep their ids.
#[test]
fn a_shaper_group_in_stored_art_follows_the_new_route_of_its_connector() {
    let mut s = session();
    let square = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    let dot = made(s.execute("symbol.new", &json!({"name": "Dot", "ids": [square.0]})).unwrap());
    let frame = rect(&mut s, 30.0, 10.0, 30.0, 60.0);
    let wire = wire_to_right(&mut s, [20, 40], dot);
    // The scribble takes the face above the connector away. It ends 2 pt above the connector, within its
    // tolerance: an object that a scribble does not come near stays out of the group.
    let scribble = json!({"points": [[35, 15], [55, 38]], "ids": [frame.0, wire.0]});
    let shaper = made(s.execute("shaper.scribble", &scribble).unwrap());
    s.execute("symbol.new", &json!({"name": "Hub", "ids": [dot.0, shaper.0]})).unwrap();
    // The right end of the faces and strokes, which is that of the connector, and their ids.
    let result = |s: &Session| {
        let hub = s.doc().unwrap().doc.symbol("Hub").unwrap().art.clone();
        let group = hub.children().unwrap().iter().find(|n| n.extras().shaper.is_some()).unwrap();
        let (originals, shown) = group.children().unwrap().split_first().unwrap();
        let connector = originals.children().unwrap().iter().find(|n| n.extras().connector.is_some()).unwrap();
        let end = connector.path_data().unwrap().subpaths[0].anchors.last().unwrap().p.x;
        let right = shown.iter().filter_map(|n| n.geometric_bounds()).map(|b| b.x1).fold(f64::MIN, f64::max);
        assert!((right - end).abs() < 1e-6, "the strokes end at {right}, the connector at {end}");
        (right, shown.iter().map(|n| n.id).collect::<Vec<_>>())
    };
    let was = result(&s);
    redefine_dot(&mut s);
    let now = result(&s);
    assert!(now.0 < was.0 - 1.0, "{} to {}", was.0, now.0);
    assert_eq!(now.1, was.1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(result(&s), was);
}

/// A new route in a symbol changes the size of an instance in an Objects on Path group on the layer. The
/// instance goes back to its place on the path, and a connector attached to it follows.
#[test]
fn an_object_on_a_path_goes_back_when_a_new_route_changes_its_symbol() {
    use craft_geom::Point;
    let (mut s, badge) = session_with_badge();
    let path = made(s.execute("shape.line", &json!({"x1": 100, "y1": 250, "x2": 350, "y2": 250})).unwrap());
    s.execute("object.objectsOnPath.attach", &json!({"path": path.0, "ids": [badge.0]})).unwrap();
    let wire = wire_to_right(&mut s, [380, 40], badge);
    // The box of the instance, with its middle at the start of the path.
    let placed = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let bounds = d.node(badge).unwrap().geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(bounds.center().distance(Point::new(100.0, 250.0)) < 1e-6, "{bounds:?}");
        port_with_wire(s, wire, badge);
        bounds
    };
    let was = placed(&s);
    redefine_dot(&mut s);
    let now = placed(&s);
    assert!(now.width() < was.width() - 1.0, "{was:?} to {now:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(placed(&s), was);
}

/// While symbol Outer is edited, a redefined symbol moves a connector in the art of Badge, and with it the
/// connector to Badge on the editing layer, which is on the outside of Outer. A connector on another layer that
/// is attached to an instance of Outer follows.
#[test]
fn a_new_route_in_the_symbol_being_edited_moves_the_connectors_to_its_instances() {
    use vectorcraft_doc::connector::{Binding, Port};
    let mut s = session();
    let made = |r: Value| NodeId(r["id"].as_u64().unwrap());
    let wire_to = |s: &mut Session, start: [i32; 2], to: NodeId| {
        made(s.execute("connector.create", &json!({"start": start, "end": {"object": to.0, "port": "right"}})).unwrap())
    };
    let square = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    let dot = made(s.execute("symbol.new", &json!({"name": "Dot", "ids": [square.0]})).unwrap());
    let inner = wire_to(&mut s, [20, 40], dot);
    let badge = made(s.execute("symbol.new", &json!({"name": "Badge", "ids": [dot.0, inner.0]})).unwrap());
    let middle = wire_to(&mut s, [0, 40], badge);
    let outer = made(s.execute("symbol.new", &json!({"name": "Outer", "ids": [badge.0, middle.0]})).unwrap());
    let wire = wire_to(&mut s, [300, 40], outer);
    let edited = made(s.execute("symbol.place", &json!({"name": "Outer", "x": 200, "y": 300})).unwrap());
    let narrow = rect(&mut s, 300.0, 200.0, 20.0, 40.0);
    // The right port of the instance of Outer, where the connector ends.
    let port = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let (port, _) = Binding { object: outer, port: Port::Right }.resolve(d, &d.symbol_boxes()).unwrap();
        let end = node(s, wire).path_data().unwrap().subpaths[0].anchors.last().unwrap().p;
        assert!(end.distance(port) < 1e-6, "the connector ends at {end:?}, not at the port {port:?}");
        port.x
    };
    let was = port(&s);
    s.execute("symbol.edit", &json!({"id": edited.0})).unwrap();
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [narrow.0], "keepArt": true})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Outer is still edited");
    let now = port(&s);
    assert!(now < was - 1.0, "{was} to {now}");
}

/// Symbol Options with the type that the symbol already has adds no undo step and leaves a stored brush that
/// shows the symbol as the file had it, here without one of the brush's settings.
#[test]
fn an_unchanged_symbol_type_leaves_the_stored_brushes_alone() {
    use vectorcraft_brush::{Brush, BrushKind, DOC_KEY, Scatter};
    fn without_spacing(v: &mut Value) {
        match v {
            Value::Object(fields) => {
                fields.remove("spacing");
                fields.values_mut().for_each(without_spacing);
            }
            Value::Array(items) => items.iter_mut().for_each(without_spacing),
            _ => {}
        }
    }
    let mut s = session();
    let dot = rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap();
    s.edit("Store Brush", |d, _| {
        let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        let mut stored = json!([Brush { name: "Spray".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let written = stored.clone();
        without_spacing(&mut stored);
        assert_ne!(stored, written, "the setting is left out");
        assert_eq!(json!([Brush::from_json(stored[0].clone()).unwrap()]), written, "and read as its default");
        d.unknown.insert(DOC_KEY.into(), stored);
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("symbol.options", &json!({"name": "Dot", "type": "static"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    assert_eq!(s.doc().unwrap().doc.unknown.get(DOC_KEY), before.unknown.get(DOC_KEY));
}

/// A curved connector in the art of a symbol made from art on the canvas gets the route that it has there,
/// although a symbol stores its art scaled to a square.
#[test]
fn a_connector_in_a_symbol_is_routed_at_the_size_the_symbol_is_drawn() {
    use craft_geom::{Affine, Point};
    let mut s = session();
    let dot = rect(&mut s, 80.0, 20.0, 40.0, 40.0);
    let dot = s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap()["id"].clone();
    let square = rect(&mut s, 300.0, 100.0, 40.0, 40.0);
    let ends = json!({"start": {"object": dot, "port": "bottom"}, "end": {"object": square.0, "port": "left"}, "route": "curved"});
    let wire = NodeId(s.execute("connector.create", &ends).unwrap()["id"].as_u64().unwrap());
    s.execute("symbol.new", &json!({"name": "Badge", "ids": [dot, square.0, wire.0], "keepArt": true})).unwrap();
    let points = |n: &Node| -> Vec<Point> { n.path_data().unwrap().subpaths[0].anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]).collect() };
    // The connector on the canvas, and the one in Badge at the size Badge has.
    let routes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let badge = d.symbols.iter().find(|y| y.name == "Badge").unwrap();
        let (w, h) = vectorcraft_flatten::symbols::stored_natural_size(d, "Badge").unwrap();
        let side = 2.0 * vectorcraft_doc::SYMBOL_HALF;
        let drawn = Affine::scale_non_uniform(w / side, h / side);
        let mut stored = vec![];
        badge.art.walk(&mut |n| {
            if n.extras().connector.is_some() {
                stored.extend(points(n).into_iter().map(|p| drawn * p));
            }
        });
        [points(d.node(wire).unwrap()), stored]
    };
    let [was, _] = routes(&s);
    let big = rect(&mut s, 20.0, 200.0, 90.0, 60.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [big.0], "keepArt": true})).unwrap();
    let [canvas, stored] = routes(&s);
    assert_ne!(canvas, was, "the port moved");
    assert_eq!(canvas.len(), stored.len());
    // Both end at the square, which stayed where it was. The last anchor's point is third from the end.
    let from = canvas[canvas.len() - 3] - stored[stored.len() - 3];
    for (canvas, stored) in canvas.iter().zip(&stored) {
        assert!(canvas.distance(*stored + from) < 1e-6, "{canvas:?} on the canvas, {:?} in the symbol", *stored + from);
    }
}

/// Redefine Symbol refuses art that holds an instance of the symbol it redefines, directly, in a
/// group, in an opacity mask, or through the art of another symbol it holds an instance of, and
/// then changes nothing and adds no undo step. An instance of an unrelated symbol still redefines
/// it.
#[test]
fn redefine_refuses_art_holding_an_instance_of_the_symbol() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    // Ring's art is an instance of Box.
    let ring = NodeId(s.execute("symbol.new", &json!({"name": "Ring", "ids": [inst.0]})).unwrap()["id"].as_u64().unwrap());
    let place =
        |s: &mut Session, x: f64| NodeId(s.execute("symbol.place", &json!({"name": name, "x": x, "y": 200})).unwrap()["id"].as_u64().unwrap());
    let direct = place(&mut s, 300.0);
    let plain = rect(&mut s, 20.0, 220.0, 30.0, 30.0);
    let grouped = place(&mut s, 100.0);
    // A rectangle whose opacity mask is a Box instance.
    let masked = rect(&mut s, 60.0, 260.0, 30.0, 30.0);
    let mut mask_art = node(&s, direct);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    mask_art.id = doc.alloc_id();
    doc.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    let cases = [
        ("a Box instance", vec![direct.0]),
        ("Ring, whose art holds Box", vec![ring.0]),
        ("art with a Box instance", vec![plain.0, grouped.0]),
        ("art masked by a Box instance", vec![masked.0]),
    ];
    for (case, ids) in cases {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let e = s.execute("symbol.update", &json!({"name": name, "ids": ids})).unwrap_err();
        assert!(e.to_string().contains("can't hold an instance of itself"), "{case}: {e}");
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "{case}: the document is unchanged");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{case}: no undo step");
    }
    // An instance of a symbol that does not hold Box redefines it.
    let dot = rect(&mut s, 200.0, 20.0, 10.0, 10.0);
    let dot = NodeId(s.execute("symbol.new", &json!({"name": "Dot", "ids": [dot.0]})).unwrap()["id"].as_u64().unwrap());
    let r = s.execute("symbol.update", &json!({"name": name, "ids": [dot.0]})).unwrap();
    assert_eq!(r["name"], json!(name));
    let art = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == name).map(|x| x.art.clone()).unwrap();
    assert!(matches!(&art.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot"), "{}", art.kind_label());
}

/// A linked opacity mask of a 10 × 10 square at (100, 50).
fn square_mask(s: &mut Session) -> Box<vectorcraft_doc::OpacityMask> {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 50.0, 110.0, 60.0)), Default::default());
    Box::new(vectorcraft_doc::OpacityMask::new(art, true))
}

/// Break Link to Symbol keeps the instance's opacity mask on the art.
#[test]
fn break_link_keeps_the_instances_opacity_mask() {
    let mut s = session();
    let (inst, _, _) = make_symbol(&mut s);
    let m = square_mask(&mut s);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(inst).unwrap().extras_mut().mask = Some(m.clone());
    let r = s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).unwrap();
    let art = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    assert!(matches!(art.kind, NodeKind::Path { .. }), "{}", art.kind_label());
    assert_eq!(art.extras().mask, Some(m), "the art keeps the mask");
}

/// When the symbol's art has an opacity mask of its own, Break Link puts the instance's mask on a
/// group around the art, and the art keeps its own.
#[test]
fn break_link_puts_the_instances_mask_on_a_group_around_masked_art() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    let (own, m) = (square_mask(&mut s), square_mask(&mut s));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let sym = doc.symbols.iter_mut().find(|s| s.name == name).unwrap();
    std::sync::Arc::make_mut(&mut sym.art).extras_mut().mask = Some(own);
    doc.node_mut(inst).unwrap().extras_mut().mask = Some(m.clone());
    let r = s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).unwrap();
    let art = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let NodeKind::Group { children, .. } = &art.kind else { panic!("a group around the art: {}", art.kind_label()) };
    assert_eq!(art.extras().mask, Some(m), "the group holds the instance's mask");
    assert!(children.len() == 1 && children[0].extras().mask.is_some(), "the art keeps its own mask");
}

/// The art of the instance's opacity mask counts against Break Link's object limit: an instance
/// whose mask holds more than a million objects stays an instance.
#[test]
fn break_link_counts_the_instances_mask_art() {
    let mut s = session();
    let (inst, _, _) = make_symbol(&mut s);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let square =
        std::sync::Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 50.0, 110.0, 60.0)), Default::default()));
    let art = Node::group(doc.alloc_id(), vec![square; 1_000_000]);
    doc.node_mut(inst).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    assert!(s.execute("symbol.breakLink", &json!({"ids": [inst.0]})).is_err(), "too many objects");
    assert!(matches!(node(&s, inst).kind, NodeKind::SymbolInstance { .. }), "it stays an instance");
}

/// A hidden, a locked and a plain instance of one symbol in a group, the group selected.
fn group_with_hidden_and_locked_instances(s: &mut Session) -> (NodeId, String) {
    let (shown, name, _) = make_symbol(s);
    let hidden = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 300, "y": 200})).unwrap()["id"].as_u64().unwrap());
    let locked = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 300, "y": 100})).unwrap()["id"].as_u64().unwrap());
    select(s, &[shown, hidden, locked]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(hidden).unwrap().visible = false;
    doc.node_mut(locked).unwrap().locked = true;
    select(s, &[group]);
    (group, name)
}

/// The visibility and lock state of the children of `group`, in paint order.
fn shown_and_locked(s: &Session, group: NodeId) -> Vec<(bool, bool)> {
    let g = node(s, group);
    let NodeKind::Group { children, .. } = &g.kind else { panic!("a group: {}", g.kind_label()) };
    assert!(children.iter().all(|c| !matches!(c.kind, NodeKind::SymbolInstance { .. })), "every instance is expanded");
    children.iter().map(|c| (c.visible, c.locked)).collect()
}

/// Break Link to Symbol on a selected group keeps a hidden instance's art hidden and a locked
/// instance's art locked, and selects only the art that can be selected.
#[test]
fn break_link_keeps_hidden_and_locked_instances_hidden_and_locked() {
    let mut s = session();
    let (group, _) = group_with_hidden_and_locked_instances(&mut s);
    let r = s.execute("symbol.breakLink", &json!({})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(shown_and_locked(&s, group), vec![(true, false), (false, false), (true, true)]);
    let d = &s.doc().unwrap().doc;
    let selected: Vec<NodeId> = s.doc().unwrap().selection.objects.to_vec();
    assert_eq!(selected.len(), 1, "{selected:?}");
    assert!(selected.iter().all(|id| d.node(*id).is_some_and(|n| n.visible && !n.locked)), "{selected:?}");
}

/// Break Link to Symbol on a selected group does not select the art of a shown, unlocked instance
/// that sits in a hidden or a locked group inside it.
#[test]
fn break_link_leaves_art_in_hidden_or_locked_groups_unselected() {
    let mut s = session();
    let (shown, name, _) = make_symbol(&mut s);
    let subgroup = |s: &mut Session, y: i64| {
        let id = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 300, "y": y})).unwrap()["id"].as_u64().unwrap());
        select(s, &[id]);
        NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap())
    };
    let hidden = subgroup(&mut s, 200);
    let locked = subgroup(&mut s, 100);
    select(&mut s, &[shown, hidden, locked]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(hidden).unwrap().visible = false;
    doc.node_mut(locked).unwrap().locked = true;
    select(&mut s, &[group]);
    let r = s.execute("symbol.breakLink", &json!({})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 3, "{r}");
    let d = &s.doc().unwrap().doc;
    let selected: Vec<NodeId> = s.doc().unwrap().selection.objects.to_vec();
    assert_eq!(selected.len(), 1, "{selected:?}");
    let a = d.ancestry(selected[0]).unwrap();
    assert!(!a.contains(&hidden) && !a.contains(&locked), "{a:?}");
}

/// Break Link to Symbol on an instance just placed on a locked artboard selects the art that
/// replaces it, which stays new art there. The art of an older instance there, named by id, is not
/// selected.
#[test]
fn break_link_keeps_new_art_on_a_locked_artboard_selected() {
    let mut s = session();
    let (old, name, _) = make_symbol(&mut s);
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    select(&mut s, &[old]);
    s.execute("object.move", &json!({"dx": 1000, "dy": 0})).unwrap();
    assert!(s.doc().unwrap().selection.objects.is_empty(), "moved onto the locked artboard");
    let inst = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 1100, "y": 100})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [inst], "placed art is selected");
    let r = s.execute("symbol.breakLink", &json!({})).unwrap();
    let art: Vec<NodeId> = r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(art.len(), 1, "{r}");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), art, "the art that replaces it");
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), art, "the art stays editable");
    let r = s.execute("symbol.breakLink", &json!({"ids": [old.0]})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 1, "{r}");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the older instance's art");
}

/// Delete Symbol, expanding the instances, keeps a hidden instance's art hidden and a locked
/// instance's art locked.
#[test]
fn delete_symbol_keeps_hidden_and_locked_instances_hidden_and_locked() {
    let mut s = session();
    let (group, name) = group_with_hidden_and_locked_instances(&mut s);
    s.execute("symbol.delete", &json!({"name": name})).unwrap();
    assert_eq!(shown_and_locked(&s, group), vec![(true, false), (false, false), (true, true)]);
}

#[test]
fn delete_duplicate_and_replace_symbols() {
    let mut s = session();
    let (inst, name, _) = make_symbol(&mut s);
    let d = s.execute("symbol.duplicate", &json!({"name": name})).unwrap();
    assert_eq!(d["name"], "Box copy");
    rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("symbol.new", &json!({"name": "Small"})).unwrap();
    select(&mut s, &[inst]);
    s.execute("symbol.replace", &json!({"name": "Small"})).unwrap();
    assert!(matches!(&node(&s, inst).kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Small"));
    assert!(close(bounds(&s, inst), Rect::new(130.0, 60.0, 150.0, 80.0), 1e-6), "{:?}", bounds(&s, inst));
    s.execute("symbol.delete", &json!({"name": "Small"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.symbols.iter().all(|x| x.name != "Small"));
    assert!(doc.node(inst).is_none());
    let mut plain = 0;
    doc.walk(|n| plain += matches!(n.kind, NodeKind::Path { .. }) as i32);
    assert_eq!(plain, 2, "both instances of Small were expanded");
    assert!(s.execute("symbol.delete", &json!({"name": "Small"})).is_err());
}

fn xf_of(s: &Session, id: NodeId) -> craft_geom::Affine {
    match node(s, id).kind {
        NodeKind::SymbolInstance { xf, .. } => xf,
        _ => panic!("{id:?} is not a symbol instance"),
    }
}

fn close_xf(a: craft_geom::Affine, b: craft_geom::Affine) -> bool {
    a.as_coeffs().iter().zip(b.as_coeffs()).all(|(x, y)| (x - y).abs() < 1e-9)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Reset Transformation gives rotated, scaled, sheared and reflected instances (in a group too)
/// their symbol's own scale again, each keeping the center of its bounding box, as one undo step.
#[test]
fn reset_transformation_restores_the_symbols_scale_and_keeps_the_center() {
    let mut s = session();
    let (a, name, placed) = make_symbol(&mut s);
    let b = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 300, "y": 200})).unwrap()["id"].as_u64().unwrap());
    let c = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 100, "y": 220})).unwrap()["id"].as_u64().unwrap());
    let master = xf_of(&s, b).with_translation(craft_geom::Vec2::ZERO);
    select(&mut s, &[a]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.scale", &json!({"sx": 150, "sy": 50})).unwrap();
    select(&mut s, &[b]);
    s.execute("object.shear", &json!({"angle": 20})).unwrap();
    select(&mut s, &[c]);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let turned: Vec<_> = [a, b, c].iter().map(|id| xf_of(&s, *id)).collect();
    let centers: Vec<_> = [a, b, c].iter().map(|id| bounds(&s, *id).center()).collect();
    let plain = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[b, c]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[a, group, plain]);
    let plain_before = node(&s, plain);
    let before = undo_len(&s);
    let r = s.execute("symbol.instance.resetTransform", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([a.0, b.0, c.0]));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    for (id, center) in [a, b, c].into_iter().zip(&centers) {
        let got = bounds(&s, id);
        assert!((got.width() - placed.width()).abs() < 1e-9 && (got.height() - placed.height()).abs() < 1e-9, "{id:?}: {got:?}");
        assert!((got.center() - *center).hypot() < 1e-9, "{id:?} keeps its center: {got:?} vs {center:?}");
        let xf = xf_of(&s, id);
        assert!(close_xf(xf.with_translation(craft_geom::Vec2::ZERO), master), "{id:?}: {xf:?}");
    }
    assert!(node(&s, plain) == plain_before, "other objects are left as they are");
    s.execute("edit.undo", &json!({})).unwrap();
    for (id, xf) in [a, b, c].into_iter().zip(turned) {
        assert!(close_xf(xf_of(&s, id), xf), "Undo gives {id:?} its own transform back");
    }
}

/// An instance of a symbol whose art lies away from the symbol's origin (as imported symbols can)
/// keeps the center of the box its art fills when Reset Transformation turns it back.
#[test]
fn reset_transformation_keeps_the_center_of_art_away_from_the_origin() {
    let mut s = session();
    let r = rect(&mut s, 300.0, 10.0, 20.0, 20.0);
    let art = node(&s, r);
    s.execute("edit.clear", &json!({"ids": [r.0]})).unwrap();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Off".into(), art: std::sync::Arc::new(art) });
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let xf = craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::rotate(0.5);
    d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Off".into(), xf })).unwrap();
    let measured = |s: &Session| s.doc().unwrap().doc.bounds_of(&[id], false).unwrap();
    let before = measured(&s);
    assert_eq!(s.execute("symbol.instance.resetTransform", &json!({"ids": [id.0]})).unwrap()["ids"], json!([id.0]));
    let after = measured(&s);
    assert!((after.center() - before.center()).hypot() < 1e-9, "{after:?} vs {before:?}");
    assert!((after.width() - 20.0).abs() < 1e-9 && (after.height() - 20.0).abs() < 1e-9, "{after:?}");
}

/// A stored natural size that is not positive (from a damaged file: zero or negative on either
/// side) does not flatten or mirror the instance: Reset Transformation gives it the art's own
/// size, as drawing the symbol does.
#[test]
fn reset_transformation_ignores_a_stored_size_that_is_not_positive() {
    for size in [json!([0.0, 20.0]), json!([-20.0, 20.0]), json!([20.0, -5.0]), json!([-20.0, -20.0])] {
        let mut s = session();
        let r = rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let art = node(&s, r);
        s.execute("edit.clear", &json!({"ids": [r.0]})).unwrap();
        let st = s.doc_mut().unwrap();
        let d = std::sync::Arc::make_mut(&mut st.doc);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Flat".into(), art: std::sync::Arc::new(art) });
        d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.to_string(), json!({ "Flat": size }));
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((100.0, 100.0)) * craft_geom::Affine::rotate(0.5);
        d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Flat".into(), xf })).unwrap();
        assert_eq!(s.execute("symbol.instance.resetTransform", &json!({"ids": [id.0]})).unwrap()["ids"], json!([id.0]), "{size}");
        let after = s.doc().unwrap().doc.bounds_of(&[id], false).unwrap();
        assert!((after.width() - 20.0).abs() < 1e-9 && (after.height() - 20.0).abs() < 1e-9, "{size}: {after:?}");
        assert!(close_xf(xf_of(&s, id).with_translation(craft_geom::Vec2::ZERO), craft_geom::Affine::IDENTITY), "{size}: not mirrored");
    }
}

/// Reset Transformation adds no undo step for an instance already at its symbol's scale or for
/// one in perspective, and refuses an id naming no object and objects without an instance,
/// changing nothing.
#[test]
fn reset_transformation_leaves_unchanged_instances_and_refuses_bad_ids() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 800})).unwrap();
    let (inst, name, _) = make_symbol(&mut s);
    let before = undo_len(&s);
    assert_eq!(s.execute("symbol.instance.resetTransform", &json!({"ids": [inst.0]})).unwrap()["ids"], json!([]));
    assert_eq!(undo_len(&s), before, "nothing changed: no undo step");
    let plain = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[inst]);
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    let turned = s.doc().unwrap().doc.clone();
    let before = undo_len(&s);
    for bad in [json!({"ids": [inst.0, 999_999]}), json!({"id": 999_999}), json!({"ids": [plain.0]}), json!({"ids": "x"})] {
        assert!(s.execute("symbol.instance.resetTransform", &bad).is_err(), "{bad}");
    }
    assert!(*s.doc().unwrap().doc == *turned && undo_len(&s) == before, "the refusals change nothing");
    // An instance in perspective is left as it is.
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let projected = NodeId(s.execute("symbol.place", &json!({"name": name, "x": 500, "y": 350})).unwrap()["id"].as_u64().unwrap());
    select(&mut s, &[projected]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("perspective.attach", &json!({"ids": [projected.0], "plane": "right"})).unwrap();
    let xf = xf_of(&s, projected);
    let before = undo_len(&s);
    assert_eq!(s.execute("symbol.instance.resetTransform", &json!({"ids": [projected.0]})).unwrap()["ids"], json!([]));
    assert!(undo_len(&s) == before && close_xf(xf_of(&s, projected), xf), "an instance in perspective stays as it was");
    // Selected with a turned instance, the instance in perspective still stays as it was, and only
    // the other one is reset and returned, in one undo step.
    select(&mut s, &[inst, projected]);
    assert_eq!(s.execute("symbol.instance.resetTransform", &json!({})).unwrap()["ids"], json!([inst.0]));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    assert!(close_xf(xf_of(&s, projected), xf), "the instance in perspective stays as it was");
    let reset = xf_of(&s, inst).with_translation(craft_geom::Vec2::ZERO);
    assert!(close_xf(reset, s.doc().unwrap().doc.symbol_natural_xf(&name)), "the turned instance is reset: {reset:?}");
}

/// New Symbol and Duplicate Symbol trim the name they are given, as Symbol Options trims
/// `newName`; the trimmed name is the one compared with the symbols there are.
#[test]
fn new_and_duplicate_symbols_trim_their_names_as_a_rename_does() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(s.execute("symbol.new", &json!({"name": "  Box \t"})).unwrap()["name"], "Box");
    rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    assert_eq!(s.execute("symbol.new", &json!({"name": " Box"})).unwrap()["name"], "Box 2");
    rect(&mut s, 40.0, 0.0, 10.0, 10.0);
    assert_eq!(s.execute("symbol.new", &json!({"name": "   "})).unwrap()["name"], "New Symbol");
    assert_eq!(s.execute("symbol.duplicate", &json!({"name": "Box", "newName": " Logo\t"})).unwrap()["name"], "Logo");
    assert_eq!(s.execute("symbol.duplicate", &json!({"name": "Box", "newName": " "})).unwrap()["name"], "Box copy");
    let names: Vec<String> = s.doc().unwrap().doc.symbols.iter().map(|x| x.name.clone()).collect();
    assert_eq!(names, ["Box", "Box 2", "New Symbol", "Logo", "Box copy"]);
}

#[test]
fn symbol_export_type_defaults_to_movie_clip_and_round_trips() {
    let mut s = session();
    let (_, name, _) = make_symbol(&mut s);
    let list = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!(list["symbols"][0]["exportType"], "movieClip");
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_EXPORT_TYPE).is_none());
    s.execute("symbol.options", &json!({"name": name, "exportType": "graphic"})).unwrap();
    assert_eq!(s.execute("symbol.list", &json!({})).unwrap()["symbols"][0]["exportType"], "graphic");
    assert_eq!(s.doc().unwrap().doc.unknown[vectorcraft_doc::SYMBOL_EXPORT_TYPE][&name], json!("graphic"));
    let copy = s.execute("symbol.duplicate", &json!({"name": name})).unwrap();
    assert_eq!(copy["exportType"], "graphic");
    s.execute("symbol.options", &json!({"name": name, "newName": "Renamed", "exportType": "movieClip"})).unwrap();
    let list = s.execute("symbol.list", &json!({})).unwrap();
    let renamed = list["symbols"].as_array().unwrap().iter().find(|x| x["name"] == "Renamed").unwrap();
    assert_eq!(renamed["exportType"], "movieClip");
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_EXPORT_TYPE).and_then(|m| m.get("Renamed")).is_none());
    assert_eq!(s.doc().unwrap().doc.unknown[vectorcraft_doc::SYMBOL_EXPORT_TYPE]["Box copy"], json!("graphic"));
    s.execute("symbol.delete", &json!({"name": "Box copy"})).unwrap();
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_EXPORT_TYPE).is_none());
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let r = s.execute("symbol.new", &json!({"name": "Icon", "exportType": "graphic"})).unwrap();
    assert_eq!(r["exportType"], "graphic");
    assert!(s.execute("symbol.new", &json!({"exportType": "bogus"})).is_err());
    assert!(s.execute("symbol.options", &json!({"name": "Renamed"})).is_err());
}

/// `symbol.options` whose values are the ones the symbol already has changes neither the document
/// nor its revision, and records no undo step.
#[test]
fn symbol_options_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    make_symbol(&mut s);
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    let unchanged = [
        json!({"name": "Box", "newName": "Box"}),
        json!({"name": "Box", "newName": " Box "}),
        json!({"name": "Box", "registration": 4}),
        json!({"name": "Box", "exportType": "movieClip"}),
        json!({"name": "Box", "nineSlice": false}),
        json!({"name": "Box", "type": "static"}),
        json!({"name": "Box", "alignToPixelGrid": false}),
        json!({"name": "Box", "newName": "Box", "registration": 4, "exportType": "movieClip", "type": "static", "alignToPixelGrid": false}),
    ];
    let before = state(&s);
    for p in &unchanged {
        assert_eq!(s.execute("symbol.options", p).unwrap()["name"], "Box");
        assert_eq!(state(&s), before, "{p} changes nothing");
    }
    s.execute("symbol.options", &json!({"name": "Box", "registration": 0, "exportType": "graphic", "type": "dynamic"})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1, "changed options are one undo step");
    let before = state(&s);
    let r = s.execute("symbol.options", &json!({"name": "Box", "registration": 0, "exportType": "graphic", "type": "dynamic"})).unwrap();
    assert_eq!((r["registration"].clone(), r["exportType"].clone(), r["type"].clone()), (json!(0), json!("graphic"), json!("dynamic")));
    assert_eq!(state(&s), before, "setting the options again changes nothing");
    s.execute("symbol.options", &json!({"name": "Box", "newName": "Logo"})).unwrap();
    assert_eq!(undo_steps(&s), before.2 + 1, "a rename is one undo step");
}

/// The names of the symbols that the objects of `n`, opacity masks included, show: as an instance, as
/// an inline graphic of type, or as a graphic of a type path's or their own 3D effect.
fn shown_symbols(n: &Node) -> Vec<String> {
    use vectorcraft_render::effects::{appearance_graphic_symbols, graphic_symbols};
    let mut out = vec![];
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| {
        match &m.kind {
            NodeKind::SymbolInstance { symbol, .. } => out.push(symbol.clone()),
            NodeKind::Text(t) => {
                out.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|inline| inline.symbol.clone()));
                out.extend(t.type_path_paint.as_deref().into_iter().flat_map(appearance_graphic_symbols));
            }
            _ => {}
        }
        out.extend(graphic_symbols(m));
    });
    out
}

/// Renaming a symbol renames it in instances, inline graphics, and the graphics of 3D objects and
/// type paths, wherever the document keeps art, as one undo step.
#[test]
fn a_rename_reaches_everything_that_shows_the_symbol() {
    let mut s = session();
    let (instance, _, _) = make_symbol(&mut s);
    let area = json!({"x": 20, "y": 120, "area": {"width": 160, "height": 120}, "text": "Ink"});
    let text = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Box"})).unwrap();
    let solid = rect(&mut s, 200.0, 50.0, 60.0, 60.0);
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
    s.execute("threeD.mapGraphic", &json!({"symbol": "Box"})).unwrap();
    let extruded = (*node(&s, solid).appearance).clone();
    // The same three objects in a symbol, a pattern tile, a graph design, a brush and an opacity mask.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("not text") };
    t.type_path_paint = Some(Box::new(extruded));
    let objects = [instance, text, solid].map(|id| std::sync::Arc::new(d.node(id).unwrap().clone()));
    let group = Node::group(d.alloc_id(), Vec::from(objects));
    let [symbol, tile, design, mut scatter, mask] = std::array::from_fn(|_| d.reid(&group));
    scatter.extras_mut().auto_layer_name = Some(1);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Holder".into(), art: std::sync::Arc::new(symbol), dynamic: false });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(tile)]));
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Bars".into(), art: std::sync::Arc::new(design) });
    let mut lib = vectorcraft_brush::library(d);
    *lib.iter_mut().find(|b| b.has_art()).unwrap().art_mut()[0] = scatter;
    vectorcraft_brush::store(d, &lib);
    let stored = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap().as_array_mut().unwrap();
    // The brush's art has its automatic layer name under the key that older files use.
    let art = stored.iter_mut().flat_map(|b| b.as_object_mut().unwrap().values_mut()).find(|v| v["auto_layer_name"] == json!(1));
    let art = art.unwrap().as_object_mut().unwrap();
    let number = art.remove("auto_layer_name").unwrap();
    art.insert("eps_page_layer".into(), number);
    // An entry that no brush can be read from stays in the stored library.
    let unread = json!({"name": "Later", "type": "later"});
    stored.push(unread.clone());
    d.node_mut(solid).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));

    let check = |s: &Session, name: &str| {
        let d = &s.doc().unwrap().doc;
        let holder = d.symbols.iter().find(|x| x.name == "Holder").unwrap();
        let library = vectorcraft_brush::library(d);
        let brush = library.iter().find(|b| b.has_art()).unwrap().art()[0];
        let tile = &d.patterns.iter().find(|p| p.name == "Tile").unwrap().art[0];
        let design = &d.graph_designs.iter().find(|g| g.name == "Bars").unwrap().art;
        // An instance, an inline graphic, a graphic on a type path and one on a 3D object.
        assert_eq!(shown_symbols(&holder.art), [name; 4], "the art of a symbol");
        assert_eq!(shown_symbols(tile), [name; 4], "a pattern tile");
        assert_eq!(shown_symbols(design), [name; 4], "a graph design");
        assert_eq!(shown_symbols(brush), [name; 4], "the art of a brush");
        assert_eq!(d.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap().last(), Some(&unread));
        assert_eq!(shown_symbols(&d.layers[0]), [name; 8], "the layer and the opacity mask");
    };
    check(&s, "Box");
    let undo = undo_steps(&s);
    s.execute("symbol.options", &json!({"name": "Box", "newName": "Label"})).unwrap();
    check(&s, "Label");
    assert_eq!(undo_steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    check(&s, "Box");
}

/// `symbol.replace` with the symbol the instances already show changes neither the document nor
/// its revision, and records no undo step.
#[test]
fn symbol_replace_with_the_same_symbol_records_no_undo_step() {
    let mut s = session();
    let (inst, _, _) = make_symbol(&mut s);
    rect(&mut s, 0.0, 0.0, 20.0, 20.0);
    s.execute("symbol.new", &json!({"name": "Small"})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.revision, st.history.undo.len())
    };
    let before = state(&s);
    assert_eq!(s.execute("symbol.replace", &json!({"name": "Box", "ids": [inst.0]})).unwrap()["ids"], json!([inst.0]));
    assert_eq!(state(&s), before, "replacing an instance with its own symbol changes nothing");
    s.execute("symbol.replace", &json!({"name": "Small", "ids": [inst.0]})).unwrap();
    assert!(matches!(&node(&s, inst).kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Small"));
    assert_eq!(undo_steps(&s), before.2 + 1, "replacing it with another symbol is one undo step");
}

#[test]
fn sprayer_command_creates_a_symbol_set_and_alt_removes() {
    let mut s = session();
    make_symbol(&mut s);
    s.select(|_, sel| sel.clear()).unwrap();
    let pts: Vec<Value> = (0..20).map(|i| json!([20.0 + i as f64 * 15.0, 150.0])).collect();
    let r = s.execute("symbol.spray", &json!({"points": pts, "radius": 10, "density": 8})).unwrap();
    let set = NodeId(r["id"].as_u64().unwrap());
    let n = r["count"].as_u64().unwrap() as usize;
    assert!(n >= 3, "{n}");
    let g = node(&s, set);
    assert_eq!(g.name.as_deref(), Some("Symbol Set"));
    assert_eq!(g.children().unwrap().len(), n);
    // Spraying again with the set selected adds to it.
    s.execute("symbol.spray", &json!({"points": [[200, 250]]})).unwrap();
    assert_eq!(node(&s, set).children().unwrap().len(), n + 1);
    let r = s.execute("symbol.spray", &json!({"points": [[200, 250]], "radius": 60, "alt": true})).unwrap();
    assert!(r["count"].as_u64().unwrap() >= 1);
    assert_eq!(node(&s, set).children().unwrap().len(), n + 1 - r["count"].as_u64().unwrap() as usize);
}

#[test]
fn symbolism_adjustments() {
    let mut s = session();
    let (inst, _, b) = make_symbol(&mut s);
    let c = b.center();
    let at = json!([[c.x, c.y]]);
    s.execute("symbol.adjust", &json!({"tool": "size", "points": at, "radius": 50, "intensity": 10})).unwrap();
    assert!(bounds(&s, inst).width() > b.width() + 1.0);
    s.execute("symbol.adjust", &json!({"tool": "screen", "points": at, "intensity": 10})).unwrap();
    assert!(node(&s, inst).opacity < 1.0);
    s.execute("symbol.adjust", &json!({"tool": "stain", "points": at, "color": "#ff0000", "intensity": 10})).unwrap();
    let f = node(&s, inst).appearance.fill().cloned().unwrap();
    assert!(f.opacity > 0.0 && f.paint.color().unwrap().to_hex() == "#ff0000");
    s.execute("symbol.adjust", &json!({"tool": "shift", "points": [[c.x, c.y], [c.x + 20.0, c.y]], "intensity": 10})).unwrap();
    assert!(bounds(&s, inst).center().x > c.x + 5.0);
    let before = bounds(&s, inst);
    s.execute("symbol.adjust", &json!({"tool": "spin", "points": at, "intensity": 10})).unwrap();
    assert!(!close(bounds(&s, inst), before, 1e-6), "spin rotates");
    let far = s.execute("symbol.adjust", &json!({"tool": "size", "points": [[0, 290]], "radius": 5})).unwrap();
    assert_eq!(far["count"], 0);
    assert!(s.execute("symbol.adjust", &json!({"tool": "nope", "points": at})).is_err());
}

/// The Symbol Stainer's `color` with an alpha part (`#rrggbbaa` or `#rgba`) is refused and changes
/// nothing, rather than staining with the current fill; `#rrggbb` still stains with it.
#[test]
fn a_stain_color_with_an_alpha_part_is_refused() {
    let mut s = session();
    let (inst, _, b) = make_symbol(&mut s);
    let c = b.center();
    let at = json!([[c.x, c.y]]);
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for bad in ["#ff000080", "ff000080", "#f008"] {
        assert!(s.execute("symbol.adjust", &json!({"tool": "stain", "points": at, "color": bad, "intensity": 10})).is_err(), "{bad}");
    }
    assert_eq!(*s.doc().unwrap().doc, *before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("symbol.adjust", &json!({"tool": "stain", "points": at, "color": "#ff0000", "intensity": 10})).unwrap();
    let f = node(&s, inst).appearance.fill().cloned().unwrap();
    assert_eq!(f.paint.color().map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
}

/// In a CMYK document the Symbol Stainer's RGB `color` separates through the color settings, as
/// `paint.setFill` stores it.
#[test]
fn symbol_stainer_rgb_color_in_a_cmyk_document_separates_through_the_color_settings() {
    use vectorcraft_color::{Color, Paint, cms};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    let (inst, _, b) = make_symbol(&mut s);
    let c = b.center();
    s.execute("symbol.adjust", &json!({"tool": "stain", "points": [[c.x, c.y]], "color": "#ff0000", "intensity": 10})).unwrap();
    let red = cms::active().convert(&Color::rgb(1.0, 0.0, 0.0), cms::Model::Cmyk, cms::active().settings().intent);
    assert_eq!(node(&s, inst).appearance.fill().map(|f| f.paint.clone()), Some(Paint::solid(red)));
}

/// In a CMYK document the Symbol Stainer refuses a `keepModel` given as text or as another value that
/// is not true or false, and the instance and the undo history stay as they were. Null is read as
/// `keepModel` left out.
#[test]
fn symbol_stainer_refuses_a_keep_model_given_as_text() {
    use vectorcraft_color::{Color, Paint, cms};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    let (inst, _, b) = make_symbol(&mut s);
    let at = json!([[b.center().x, b.center().y]]);
    let state = |s: &Session| (node(s, inst), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    for keep in [json!("true"), json!(1), json!("false"), json!([true])] {
        let p = json!({"tool": "stain", "points": at, "color": "#ff0000", "intensity": 10, "keepModel": keep});
        let r = s.execute("symbol.adjust", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepModel` must be true or false"), "{p}: {r:?}");
        assert_eq!(state(&s), before, "{p}");
    }
    s.execute("symbol.adjust", &json!({"tool": "stain", "points": at, "color": "#ff0000", "intensity": 10})).unwrap();
    let red = cms::active().convert(&Color::rgb(1.0, 0.0, 0.0), cms::Model::Cmyk, cms::active().settings().intent);
    assert_eq!(node(&s, inst).appearance.fill().map(|f| f.paint.clone()), Some(Paint::solid(red)));
}

/// Place Symbol Instance, Delete Symbol, the Symbol Sprayer and the symbolism tools refuse a number
/// or an on/off option given as text or as another value of the wrong kind, naming the key; the
/// document and the undo history stay as they were; so does a null. Numbers, true and false still
/// work.
#[test]
fn symbol_commands_refuse_a_number_or_boolean_given_as_text() {
    use crate::tests::{not_a_number, not_a_switch, not_refused};
    let mut s = session();
    let (_, name, b) = make_symbol(&mut s);
    let at = json!([[b.center().x, b.center().y]]);
    let mut calls: Vec<_> = [
        ("symbol.place", json!({"name": name, "x": "200"}), "x"),
        ("symbol.place", json!({"name": name, "x": 200, "y": [100]}), "y"),
        ("symbol.spray", json!({"name": name, "points": at, "radius": "40"}), "radius"),
        ("symbol.spray", json!({"name": name, "points": at, "density": "5"}), "density"),
        ("symbol.spray", json!({"name": name, "points": at, "scale": true}), "scale"),
        ("symbol.adjust", json!({"tool": "size", "points": at, "radius": "40"}), "radius"),
        ("symbol.adjust", json!({"tool": "size", "points": at, "intensity": "10"}), "intensity"),
        ("symbol.place", json!({"name": name, "x": 200, "y": null}), "y"),
    ]
    .into_iter()
    .map(|(cmd, p, key)| not_a_number(cmd, p, key))
    .collect();
    calls.extend(
        [
            ("symbol.spray", json!({"name": name, "points": at, "alt": "true"}), "alt"),
            ("symbol.adjust", json!({"tool": "size", "points": at, "alt": 1}), "alt"),
            ("symbol.delete", json!({"name": name, "expandInstances": "false"}), "expandInstances"),
            ("brush.delete", json!({"name": "Charcoal", "expandStrokes": "true"}), "expandStrokes"),
        ]
        .map(|(cmd, p, key)| not_a_switch(cmd, p, key)),
    );
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("symbol.place", &json!({"name": name, "x": 200})).unwrap();
    s.execute("symbol.spray", &json!({"name": name, "points": at, "radius": 40, "alt": false})).unwrap();
    s.execute("symbol.delete", &json!({"name": name, "expandInstances": true})).unwrap();
    assert!(s.doc().unwrap().doc.symbols.is_empty());
}

#[test]
fn symbol_sprayer_tool_gesture_is_one_undo_step() {
    let mut s = session();
    make_symbol(&mut s);
    s.select(|_, sel| sel.clear()).unwrap();
    let n = s.doc().unwrap().history.undo.len();
    let v = ViewInfo::default();
    s.select_tool("symbolSprayer", v).unwrap();
    let mut evs = vec![PointerEvent::new(PointerKind::Down, 50.0, 200.0)];
    for i in 1..15 {
        evs.push(PointerEvent::new(PointerKind::Drag, 50.0 + i as f64 * 20.0, 200.0));
    }
    evs.push(PointerEvent::new(PointerKind::Up, 350.0, 200.0).with_mods(Mods::default()));
    for e in evs {
        s.pointer(&e, v).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), n + 1);
    let set = s.doc().unwrap().selection.objects[0];
    assert!(node(&s, set).children().unwrap().len() >= 3);
    // The sizer tool grows the sprayed instances.
    let first = node(&s, set).children().unwrap()[0].clone();
    let c = first.geometric_bounds().unwrap().center();
    s.select_tool("symbolSizer", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, c.x, c.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, c.x, c.y), v).unwrap();
    let after = s.doc().unwrap().doc.node(first.id).unwrap().geometric_bounds().unwrap();
    assert!(after.width() > first.geometric_bounds().unwrap().width());
}

// ---------- rendering & persistence ----------

#[test]
fn brushed_strokes_and_instances_render() {
    let mut s = session();
    make_symbol(&mut s);
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Chain", "ids": [l.0]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let img = vectorcraft_render::Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true);
    let dark = |x: u32, y: u32| {
        let p = img.pixel(x, y);
        (p[0] as u32 + p[1] as u32 + p[2] as u32) < 300
    };
    // The instance's outline (the rectangle's black stroke) is drawn.
    assert!((45..=55).any(|y| dark(100, y)), "instance stroke rendered");
    // Chain links are thicker than the 1 pt stroke, with gaps.
    let hits = (50..250).filter(|x| (95..=105).any(|y| dark(*x, y))).count();
    assert!(hits > 100, "chain covers most of the line: {hits}");
}

#[test]
fn brushes_and_symbols_survive_vectorcraft_round_trip() {
    let mut s = session();
    make_symbol(&mut s);
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Mine", "params": {"size": 7}})).unwrap();
    let l = line(&mut s);
    s.execute("brush.apply", &json!({"name": "Mine", "ids": [l.0]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let bytes = vectorcraft_format::save(&doc, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(vectorcraft_brush::library(&back), vectorcraft_brush::library(&doc));
    assert_eq!(vectorcraft_brush::find(&back, "Mine").map(|b| b.kind.type_id()), Some("calligraphic"));
    assert_eq!(back.symbols, doc.symbols);
    assert_eq!(back.unknown.get("symbolSizes"), doc.unknown.get("symbolSizes"));
    assert_eq!(back.unknown.get(vectorcraft_doc::SYMBOL_REGISTRATION), doc.unknown.get(vectorcraft_doc::SYMBOL_REGISTRATION));
    let bl = back.node(l).unwrap();
    assert_eq!(bl.appearance.stroke().unwrap().brush.as_deref(), Some("Mine"));
    // A reloaded document places instances at the natural size.
    let mut s2 = Session::new();
    s2.add_document(back, None);
    let r = s2.execute("symbol.place", &json!({"name": "Box", "x": 100, "y": 100})).unwrap();
    let b = s2.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
    assert!(close(b, Rect::new(60.0, 80.0, 140.0, 120.0), 1e-9));
}

/// Symbol Options › Registration: place puts the chosen 9-point grid point on (x, y).
#[test]
fn symbol_registration_places_the_chosen_point_on_xy() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 80.0, 40.0);
    let r = s.execute("symbol.new", &json!({"name": "Corner", "registration": 0})).unwrap();
    assert_eq!(r["registration"], 0);
    assert_eq!(s.execute("symbol.list", &json!({})).unwrap()["symbols"][0]["registration"], 0);
    // Creating kept the art where it was (top-left still at the origin of the selection).
    let inst = NodeId(r["id"].as_u64().unwrap());
    assert!(close(bounds(&s, inst), Rect::new(0.0, 0.0, 80.0, 40.0), 1e-9), "{:?}", bounds(&s, inst));
    let p = NodeId(s.execute("symbol.place", &json!({"name": "Corner", "x": 300, "y": 200})).unwrap()["id"].as_u64().unwrap());
    assert!(close(bounds(&s, p), Rect::new(300.0, 200.0, 380.0, 240.0), 1e-9), "{:?}", bounds(&s, p));
    assert!(s.execute("symbol.new", &json!({"registration": 9})).is_err());
}

/// Symbol Options › 9-slice guides: off by default, stored per symbol, follow rename/duplicate, validated.
#[test]
fn symbol_nine_slice_guides_round_trip() {
    let mut s = session();
    let (_, name, _) = make_symbol(&mut s);
    assert!(s.execute("symbol.list", &json!({})).unwrap()["symbols"][0]["nineSlice"].is_null());
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_NINE_SLICE).is_none());
    assert!(s.execute("symbol.options", &json!({"name": name, "nineSliceGuides": [0.6, 0.2, 0.6, 0.2]})).is_err());
    assert!(s.execute("symbol.options", &json!({"name": name, "nineSlice": "yes"})).is_err());
    let r = s.execute("symbol.options", &json!({"name": name, "nineSlice": true})).unwrap();
    assert_eq!(r["nineSlice"].as_array().unwrap().len(), 4);
    s.execute("symbol.options", &json!({"name": name, "nineSliceGuides": [0.25, 0.1, 0.25, 0.1]})).unwrap();
    let copy = s.execute("symbol.duplicate", &json!({"name": name})).unwrap();
    assert_eq!(copy["nineSlice"], json!([0.25, 0.1, 0.25, 0.1]));
    s.execute("symbol.options", &json!({"name": name, "newName": "Panel"})).unwrap();
    let g = s.doc().unwrap().doc.symbol_nine_slice("Panel").unwrap();
    assert_eq!((g.left, g.top), (0.25, 0.1));
    assert!(s.doc().unwrap().doc.symbol_nine_slice(&name).is_none());
    s.execute("symbol.options", &json!({"name": "Panel", "nineSlice": false})).unwrap();
    s.execute("symbol.delete", &json!({"name": "Box copy"})).unwrap();
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_NINE_SLICE).is_none());
}

/// Symbols panel › Select All Unused (#4918): a symbol counts as used when an instance in the art,
/// a pattern tile, the art of a brush or a used symbol places it, or type shows it inline; one
/// placed only inside an unused symbol is unused too. Delete Symbol with `names` deletes several in one undo step.
#[test]
fn symbol_unused_lists_the_symbols_nothing_places_and_delete_takes_several() {
    let mut s = session();
    // A symbol of the selection (a new square at `x` when `x` is given), left placed.
    let symbol = |s: &mut Session, name: &str, x: Option<f64>| {
        if let Some(x) = x {
            rect(s, x, 0.0, 10.0, 10.0);
        }
        NodeId(s.execute("symbol.new", &json!({"name": name})).unwrap()["id"].as_u64().unwrap())
    };
    let unused =
        |s: &mut Session| -> Vec<String> { serde_json::from_value(s.execute("symbol.unused", &json!({})).unwrap()["names"].clone()).unwrap() };
    // Placed: its instance stays on the artboard.
    symbol(&mut s, "Placed", Some(0.0));
    // Inner is placed only inside Outer, whose instance stays: both are used.
    let inner = symbol(&mut s, "Inner", Some(20.0));
    s.execute("select.set", &json!({"ids": [inner.0]})).unwrap();
    symbol(&mut s, "Outer", None);
    // Lonely's and Nested's instances go; Nested is placed only inside Lonely.
    let nested = symbol(&mut s, "Nested", Some(40.0));
    s.execute("select.set", &json!({"ids": [nested.0]})).unwrap();
    let lonely = symbol(&mut s, "Lonely", None);
    s.execute("edit.clear", &json!({"ids": [lonely.0]})).unwrap();
    // In type only, as an inline graphic.
    let inline = symbol(&mut s, "Inline", Some(80.0));
    s.execute("edit.clear", &json!({"ids": [inline.0]})).unwrap();
    let text = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "Type", "size": 20})).unwrap()["id"].clone();
    s.execute("text.insertInline", &json!({"id": text, "at": 4, "symbol": "Inline"})).unwrap();
    // In a brush's art only.
    let in_brush = symbol(&mut s, "Brushed", Some(60.0));
    s.execute("brush.new", &json!({"type": "art", "name": "B", "ids": [in_brush.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [in_brush.0]})).unwrap();
    assert_eq!(unused(&mut s), ["Nested", "Lonely"], "in panel order");
    // A placed one becomes unused when its last instance goes.
    let placed = s.doc().unwrap().doc.layers[0]
        .children()
        .unwrap()
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Placed"))
        .unwrap()
        .id;
    s.execute("edit.clear", &json!({"ids": [placed.0]})).unwrap();
    assert_eq!(unused(&mut s), ["Placed", "Nested", "Lonely"]);
    // Delete Symbol takes them all in one undo step, and Undo brings them back.
    let before = s.doc().unwrap().history.undo.len();
    s.execute("symbol.delete", &json!({"names": ["Placed", "Nested", "Lonely"]})).unwrap();
    let names = |s: &Session| s.doc().unwrap().doc.symbols.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s), ["Inner", "Outer", "Inline", "Brushed"]);
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    assert!(unused(&mut s).is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&s), ["Placed", "Inner", "Outer", "Nested", "Lonely", "Inline", "Brushed"]);
    // Deleting a symbol and the one placed inside it, in either order, expands every instance
    // while both definitions are still there: no instance is left without its symbol.
    for order in [["Inner", "Outer"], ["Outer", "Inner"]] {
        s.execute("symbol.delete", &json!({"names": order})).unwrap();
        let mut dangling = 0;
        s.doc()
            .unwrap()
            .doc
            .walk(|n| dangling += usize::from(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Inner" || symbol == "Outer")));
        assert_eq!(dangling, 0, "{order:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // Bad `names` are refused and change nothing.
    for bad in [json!({"names": []}), json!({"names": "Placed"}), json!({"names": [1]}), json!({"names": ["Placed", "Nope"]})] {
        assert!(s.execute("symbol.delete", &bad).is_err(), "{bad}");
    }
    assert_eq!(names(&s).len(), 7);
}

/// Does `n`, or a node under it, place symbol `name`?
fn places_symbol(n: &Node, name: &str) -> bool {
    let mut found = false;
    n.walk(&mut |m| found |= matches!(&m.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == name));
    found
}

/// Make the selection a symbol called `name` and return its instance.
fn symbol_of_selection(s: &mut Session, name: &str) -> NodeId {
    NodeId(s.execute("symbol.new", &json!({"name": name})).unwrap()["id"].as_u64().unwrap())
}

/// Symbols nested one in the next, `names[0]` holding a square: the instance of the last one
/// stays on the artboard.
fn nested_symbols(s: &mut Session, names: &[&str]) -> NodeId {
    let mut inst = rect(s, 20.0, 20.0, 30.0, 30.0);
    for name in names {
        select(s, &[inst]);
        inst = symbol_of_selection(s, name);
    }
    inst
}

/// The symbol definitions of `s` that place a symbol not in the document.
fn dangling_in_symbols(s: &Session) -> Vec<String> {
    let d = &s.doc().unwrap().doc;
    let mut out = vec![];
    for sym in &d.symbols {
        sym.art.walk(&mut |m| {
            if let NodeKind::SymbolInstance { symbol, .. } = &m.kind
                && d.symbol(symbol).is_none()
            {
                out.push(format!("{} places {symbol}", sym.name));
            }
        });
    }
    out
}

/// Delete Symbol expands the deleted symbol's instances inside the art of the symbols that stay,
/// not only those on layers: the instances of a kept symbol still show the art, in the same place,
/// at every depth of nesting. Undo brings the deleted symbol and the nested instance back.
#[test]
fn deleting_a_symbol_expands_its_instance_inside_another_symbol() {
    let mut s = session();
    let outer = nested_symbols(&mut s, &["Inner", "Outer"]);
    let before = s.doc().unwrap().doc.bounds_of(&[outer], false).expect("Outer shows the square");
    s.execute("symbol.delete", &json!({"name": "Inner"})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.symbol("Inner").is_none() && d.symbol("Outer").is_some());
    assert!(!places_symbol(&d.symbol("Outer").unwrap().art, "Inner"), "Outer's art still places Inner");
    let after = d.bounds_of(&[outer], false).expect("Outer still shows the square");
    assert!(close(before, after, 1e-6), "{before:?} became {after:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.symbol("Inner").is_some() && places_symbol(&d.symbol("Outer").unwrap().art, "Inner"), "Undo puts Inner back in Outer");

    // Two levels: deleting the innermost or the middle symbol leaves the outer ones whole.
    for gone in ["A", "B"] {
        let mut s = session();
        let c = nested_symbols(&mut s, &["A", "B", "C"]);
        let before = s.doc().unwrap().doc.bounds_of(&[c], false).unwrap();
        s.execute("symbol.delete", &json!({"name": gone})).unwrap();
        assert_eq!(dangling_in_symbols(&s), Vec::<String>::new(), "deleting {gone}");
        let after = s.doc().unwrap().doc.bounds_of(&[c], false).expect("C still shows the square");
        assert!(close(before, after, 1e-6), "deleting {gone}: {before:?} became {after:?}");
    }

    // Deleting two nested symbols at once leaves the symbol placing them whole.
    let mut s = session();
    let top = nested_symbols(&mut s, &["Inner", "Outer", "Top"]);
    let before = s.doc().unwrap().doc.bounds_of(&[top], false).unwrap();
    s.execute("symbol.delete", &json!({"names": ["Outer", "Inner"]})).unwrap();
    assert_eq!(dangling_in_symbols(&s), Vec::<String>::new());
    let after = s.doc().unwrap().doc.bounds_of(&[top], false).expect("Top still shows the square");
    assert!(close(before, after, 1e-6), "{before:?} became {after:?}");

    // Without Expand Instances the nested instance goes from the art too.
    let mut s = session();
    nested_symbols(&mut s, &["Inner", "Outer"]);
    s.execute("symbol.delete", &json!({"name": "Inner", "expandInstances": false})).unwrap();
    assert_eq!(dangling_in_symbols(&s), Vec::<String>::new());
}

/// Delete Symbol leaves no instance of the deleted symbol in a pattern tile or a brush's art.
#[test]
fn deleting_a_symbol_leaves_no_instance_in_pattern_or_brush_art() {
    let mut s = session();
    rect(&mut s, 20.0, 20.0, 30.0, 30.0);
    let inst = symbol_of_selection(&mut s, "Inner");
    s.execute("object.pattern.make", &json!({"ids": [inst.0], "edit": false})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "B", "ids": [inst.0]})).unwrap();
    s.execute("symbol.delete", &json!({"name": "Inner"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let in_pattern = d.patterns.iter().flat_map(|p| p.art.iter()).any(|n| places_symbol(n, "Inner"));
    let brushes = vectorcraft_brush::library(d);
    let in_brush = brushes.iter().flat_map(|b| b.art()).any(|n| places_symbol(n, "Inner"));
    assert!(!in_pattern && !in_brush, "Inner is still placed in a pattern tile ({in_pattern}) or a brush ({in_brush})");
    assert!(d.patterns.iter().all(|p| !p.art.is_empty()), "the tile keeps the expanded art");
}

/// Deleting the instances in a brush's art moves the objects after them up the list: each keeps the
/// field this version does not read, and none takes that of an instance that went.
#[test]
fn deleting_the_instances_in_a_brush_keeps_the_unread_fields_of_the_other_objects() {
    /// The object `id` in `v`.
    fn object(v: &mut Value, id: u64) -> Option<&mut serde_json::Map<String, Value>> {
        if v.get("id") == Some(&json!(id)) {
            return v.as_object_mut();
        }
        match v {
            Value::Array(a) => a.iter_mut().find_map(|v| object(v, id)),
            Value::Object(o) => o.values_mut().find_map(|v| object(v, id)),
            _ => None,
        }
    }
    let mut s = session();
    rect(&mut s, 20.0, 20.0, 30.0, 30.0);
    let inst = symbol_of_selection(&mut s, "Inner");
    let others = [rect(&mut s, 60.0, 20.0, 30.0, 30.0), rect(&mut s, 100.0, 20.0, 30.0, 30.0)];
    s.execute("brush.new", &json!({"type": "art", "name": "B", "ids": [inst.0, others[0].0, others[1].0]})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let brush = vectorcraft_brush::library(d).into_iter().find(|b| b.name == "B").unwrap();
    let (mut placed, mut kept) = (vec![], vec![]);
    brush.art()[0].walk(&mut |n| match n.kind {
        NodeKind::SymbolInstance { .. } => placed.push(n.id.0),
        NodeKind::Path { .. } => kept.push(n.id.0),
        _ => {}
    });
    assert_eq!((placed.len(), kept.len()), (1, 2));
    let stored = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap();
    for id in placed.iter().chain(&kept) {
        object(stored, *id).unwrap().insert("futureField".into(), json!(format!("of {id}")));
    }
    s.execute("symbol.delete", &json!({"name": "Inner", "expandInstances": false})).unwrap();
    let mut stored = s.doc().unwrap().doc.unknown[vectorcraft_brush::DOC_KEY].clone();
    assert!(object(&mut stored, placed[0]).is_none(), "the instance is gone");
    for id in kept {
        assert_eq!(object(&mut stored, id).unwrap().get("futureField"), Some(&json!(format!("of {id}"))), "object {id} keeps its own field");
    }
}

/// Delete Symbol reaches the instances in opacity masks: on an object of a symbol that stays, and on
/// an object of a layer.
#[test]
fn deleting_a_symbol_leaves_no_instance_in_opacity_masks() {
    for (expand, nested) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut s = session();
        let masked = rect(&mut s, 20.0, 20.0, 60.0, 60.0);
        rect(&mut s, 30.0, 30.0, 20.0, 20.0);
        let inst = symbol_of_selection(&mut s, "Inner");
        select(&mut s, &[masked, inst]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        if nested {
            symbol_of_selection(&mut s, "Outer");
        }
        s.execute("symbol.delete", &json!({"name": "Inner", "expandInstances": expand})).unwrap();
        let d = &s.doc().unwrap().doc;
        let (mut masks, mut paths, mut left) = (0, 0, 0);
        let mut look = |root: &Node| {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
                left += usize::from(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Inner"));
                if let Some(mask) = n.extras().mask.as_deref() {
                    masks += 1;
                    mask.art.walk(&mut |m| paths += usize::from(matches!(m.kind, NodeKind::Path { .. })));
                }
            });
        };
        match nested {
            true => look(&d.symbol("Outer").unwrap().art),
            false => d.layers.iter().for_each(|l| look(l)),
        }
        assert_eq!((left, masks, paths), (0, 1, usize::from(expand)), "expand {expand}, nested {nested}");
    }
}

/// A scaled and rotated instance inside another symbol keeps its scale and turn when Delete
/// Symbol expands it.
#[test]
fn deleting_a_symbol_keeps_the_transform_of_its_nested_instance() {
    let mut s = session();
    rect(&mut s, 20.0, 20.0, 60.0, 20.0);
    let inner = symbol_of_selection(&mut s, "Inner");
    select(&mut s, &[inner]);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("object.scale", &json!({"sx": 150, "sy": 50})).unwrap();
    let outer = symbol_of_selection(&mut s, "Outer");
    let before = s.doc().unwrap().doc.bounds_of(&[outer], false).unwrap();
    s.execute("symbol.delete", &json!({"name": "Inner"})).unwrap();
    assert_eq!(dangling_in_symbols(&s), Vec::<String>::new());
    let after = s.doc().unwrap().doc.bounds_of(&[outer], false).expect("Outer still shows the art");
    assert!(close(before, after, 1e-6), "{before:?} became {after:?}");
}

/// Symbols panel › Sort by Name: the document's symbols in name order, ignoring case, with names
/// that differ only in case kept in their order, as one undo step that keeps the current symbol
/// and every instance; sorting symbols already in order adds no undo step.
#[test]
fn symbol_sort_by_name_orders_the_symbols_in_one_undo_step() {
    let mut s = session();
    let names = |s: &mut Session| -> Vec<String> {
        let list = s.execute("symbol.list", &json!({})).unwrap();
        list["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap_or_default().to_string()).collect()
    };
    let current = |s: &mut Session| s.execute("symbol.list", &json!({})).unwrap()["current"].clone();
    let made = ["leaf", "Badge", "apple", "Leaf", "Zed"];
    for (i, name) in made.into_iter().enumerate() {
        rect(&mut s, 20.0 * i as f64, 0.0, 10.0, 10.0);
        s.execute("symbol.new", &json!({"name": name})).unwrap();
    }
    // No current symbol stored: the first one is current.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).unknown.remove("currentSymbol");
    assert_eq!(current(&mut s), "leaf");
    let instances = |s: &Session| {
        let mut v = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                v.push((n.id, symbol.clone()));
            }
        });
        v
    };
    let placed = instances(&s);
    assert_eq!(placed.len(), 5);
    let before = s.doc().unwrap().history.undo.len();
    s.execute("symbol.sortByName", &json!({})).unwrap();
    assert_eq!(names(&mut s), ["apple", "Badge", "leaf", "Leaf", "Zed"]);
    assert_eq!(current(&mut s), "leaf", "the current symbol stays current");
    assert_eq!(instances(&s), placed, "every instance keeps its symbol");
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1, "one undo step");
    // Already in order: nothing changes and no undo step is added.
    let revision = s.doc().unwrap().revision;
    s.execute("symbol.sortByName", &json!({})).unwrap();
    assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().revision), (before + 1, revision));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(names(&mut s), made);
    assert_eq!(current(&mut s), "leaf");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(names(&mut s), ["apple", "Badge", "leaf", "Leaf", "Zed"]);
    // An explicitly current symbol stays current too.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.setCurrent", &json!({"name": "Zed"})).unwrap();
    s.execute("symbol.sortByName", &json!({})).unwrap();
    assert_eq!(current(&mut s), "Zed");
    // Run as a batch step it sorts as well, and with no symbols it adds no undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("command.batch", &json!({"commands": [{"command": "symbol.sortByName", "params": {}}]})).unwrap();
    assert_eq!(names(&mut s), ["apple", "Badge", "leaf", "Leaf", "Zed"]);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let before = s.doc().unwrap().history.undo.len();
    s.execute("symbol.sortByName", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
}

/// `cmd::current_symbol` answers what `symbol.list` answers as `current`, and what `rule` (the
/// stored name while a symbol has it, else the first of all the names) answers:
/// with no symbols, with no stored name, with a stored name that is not first, after the current
/// symbol is deleted, with a stored name no symbol has and with a stored value that is not text.
#[test]
fn current_symbol_is_the_current_symbol_list_answers() {
    fn rule(d: &Document) -> Option<String> {
        let names: Vec<String> = d.symbols.iter().map(|s| s.name.clone()).collect();
        let stored = d.unknown.get("currentSymbol").and_then(Value::as_str).filter(|n| d.symbols.iter().any(|s| s.name == *n)).map(str::to_string);
        stored.or_else(|| names.into_iter().next())
    }
    fn check(s: &mut Session, want: Option<&str>, case: &str) {
        let listed = s.execute("symbol.list", &json!({})).unwrap()["current"].clone();
        let d = &s.doc().unwrap().doc;
        let helper = crate::cmd::current_symbol(d);
        assert_eq!(helper.as_deref(), want, "{case}");
        assert_eq!(json!(helper), listed, "{case}: symbol.list");
        assert_eq!(helper, rule(d), "{case}: the rule");
    }
    fn store(s: &mut Session, v: Value) {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).unknown.insert("currentSymbol".into(), v);
    }
    let mut s = session();
    check(&mut s, None, "no symbols");
    store(&mut s, json!("Gone"));
    check(&mut s, None, "no symbols and a stored name");
    for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
        rect(&mut s, 20.0 * i as f64, 0.0, 10.0, 10.0);
        s.execute("symbol.new", &json!({"name": name})).unwrap();
    }
    check(&mut s, Some("C"), "the newest symbol is current");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).unknown.remove("currentSymbol");
    check(&mut s, Some("A"), "no stored name");
    s.execute("symbol.setCurrent", &json!({"name": "B"})).unwrap();
    check(&mut s, Some("B"), "a stored name that is not first");
    s.execute("symbol.delete", &json!({"name": "B"})).unwrap();
    check(&mut s, Some("A"), "the current symbol deleted");
    store(&mut s, json!("Renamed"));
    check(&mut s, Some("A"), "a stored name no symbol has");
    store(&mut s, json!(3));
    check(&mut s, Some("A"), "a stored number");
    store(&mut s, json!(["C"]));
    check(&mut s, Some("A"), "a stored list");
    store(&mut s, json!("C"));
    check(&mut s, Some("C"), "a stored name that is last");
}
