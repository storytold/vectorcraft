//! Paintbrush Tool Options › Paintbrush Click Draws a Dot (`paintbrushClickDrawsDot`). With it on, a Paintbrush
//! click that does not drag, with no named brush, draws a dot at the click: a new open path of one
//! zero-length segment whose butt cap becomes round. Off (the default), the click draws nothing.

use craft_geom::Point;
use serde_json::json;
use vectorcraft_doc::LineCap;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use super::history;
use crate::*;

use PointerKind::{Down, Drag, Up};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn set_dot(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "paintbrushClickDrawsDot", "value": on})).unwrap();
}

/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// Feed the pointer events `(kind, x, y)` to the active tool.
fn gesture(s: &mut Session, events: &[(PointerKind, f64, f64)]) {
    for (k, x, y) in events {
        s.pointer(&PointerEvent::new(*k, *x, *y), view()).unwrap();
    }
}

fn click(s: &mut Session, tool: &str, at: Point) {
    s.select_tool(tool, view()).unwrap();
    gesture(s, &[(Down, at.x, at.y), (Up, at.x, at.y)]);
}

fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map(|c| c.len()).unwrap_or_default()
}

fn newest(s: &Session) -> NodeId {
    s.doc().unwrap().doc.layers[0].children().and_then(|c| c.last()).map(|n| n.id).expect("an object")
}

#[test]
fn off_by_default_and_a_click_draws_nothing() {
    let mut s = session();
    assert!(!s.prefs.paintbrush_click_draws_dot);
    let before = history(&s).0;
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    assert_eq!((objects(&s), history(&s).0), (0, before), "a click draws nothing and adds no undo step");
}

#[test]
fn with_the_preference_on_a_click_draws_one_dot_in_one_undo_step() {
    let mut s = session();
    set_dot(&mut s, true);
    let before = history(&s).0;
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    assert_eq!(objects(&s), 1, "one dot");
    assert_eq!(history(&s).0, before + 1, "one undo step");
    let id = newest(&s);
    {
        let d = s.doc().unwrap();
        let node = d.doc.node(id).unwrap();
        let pd = node.path_data().unwrap();
        assert_eq!(pd.subpaths.len(), 1);
        let sp = &pd.subpaths[0];
        assert!(!sp.closed);
        let at: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
        assert_eq!(at, vec![Point::new(120.0, 80.0); 2], "one zero-length segment at the click");
        let stroke = node.appearance.stroke().expect("a stroke");
        assert_eq!(stroke.cap, LineCap::Round, "a butt cap would paint nothing");
        assert!(stroke.brush.is_none());
        assert_eq!(d.selection.objects, vec![id], "the dot is selected as a stroke would be");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0, "one undo removes the dot");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(objects(&s), 1);
}

#[test]
fn with_the_preference_on_drags_pencil_clicks_and_named_brushes_draw_as_before() {
    let mut s = session();
    set_dot(&mut s, true);
    // A drag still draws a stroke, not a dot.
    s.select_tool("paintbrush", view()).unwrap();
    gesture(&mut s, &[(Down, 50.0, 50.0), (Drag, 100.0, 60.0), (Drag, 150.0, 50.0), (Up, 150.0, 50.0)]);
    assert_eq!(objects(&s), 1);
    let sp = s.doc().unwrap().doc.node(newest(&s)).unwrap().path_data().unwrap().subpaths[0].clone();
    assert!(sp.anchors.first().unwrap().p.distance(sp.anchors.last().unwrap().p) > 50.0, "a stroke, not a dot");
    // The Pencil's click draws nothing.
    click(&mut s, "pencil", Point::new(200.0, 200.0));
    assert_eq!(objects(&s), 1, "a Pencil click draws nothing");
    // With a named brush the click draws nothing.
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 30, "size": 8}})).unwrap();
    s.execute("brush.setCurrent", &json!({"name": "Nib"})).unwrap();
    click(&mut s, "paintbrush", Point::new(250.0, 250.0));
    assert_eq!(objects(&s), 1, "a click with a named brush draws nothing");
}

#[test]
fn a_release_away_from_the_press_without_a_drag_draws_nothing() {
    let mut s = session();
    set_dot(&mut s, true);
    s.select_tool("paintbrush", view()).unwrap();
    gesture(&mut s, &[(Down, 100.0, 100.0), (Up, 140.0, 100.0)]);
    assert_eq!(objects(&s), 0);
}

#[test]
fn a_tap_that_moves_less_than_a_pixel_is_a_click() {
    let mut s = session();
    set_dot(&mut s, true);
    s.select_tool("paintbrush", view()).unwrap();
    gesture(&mut s, &[(Down, 200.0, 200.0), (Drag, 200.25, 200.0), (Up, 200.25, 200.0)]);
    assert_eq!(objects(&s), 1, "a pen's jitter during a tap still draws the dot");
    let at: Vec<Point> = s.doc().unwrap().doc.node(newest(&s)).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(at, vec![Point::new(200.0, 200.0); 2], "at the press");
}

#[test]
fn a_dot_from_a_dashed_new_art_stroke_is_solid() {
    let mut s = session();
    set_dot(&mut s, true);
    s.execute("stroke.set", &json!({"weight": 6, "dash": [4, 4], "cap": "butt"})).unwrap();
    let line = s.execute("path.freehand", &json!({"points": [[10, 10], [60, 10]], "fit": false})).unwrap();
    let line = NodeId(line["id"].as_u64().unwrap());
    let dashed = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().dash.is_some();
    assert!(dashed(&s, line), "new art is dashed");
    s.execute("select.none", &json!({})).unwrap();
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    let dot = newest(&s);
    assert_ne!(dot, line);
    assert!(!dashed(&s, dot), "the dot is solid");
    let stroke = s.doc().unwrap().doc.node(dot).unwrap().appearance.stroke().unwrap().clone();
    assert_eq!((stroke.width, stroke.cap), (6.0, LineCap::Round));
}

#[test]
fn every_stroke_of_a_dot_is_solid() {
    let mut s = session();
    let line = s.execute("path.freehand", &json!({"points": [[10, 10], [60, 10]], "fit": false})).unwrap();
    let line = NodeId(line["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"dash": [4, 4], "cap": "butt"})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    let dashes = |s: &Session, id: NodeId| -> Vec<bool> {
        let d = s.doc().unwrap();
        d.doc
            .node(id)
            .unwrap()
            .appearance
            .items
            .iter()
            .filter_map(|i| if let vectorcraft_doc::AppearanceItem::Stroke(st) = i { Some(st.dash.is_some()) } else { None })
            .collect()
    };
    let before = dashes(&s, line);
    assert!(before.len() == 2 && before[0], "the line has two strokes, the lower one dashed: {before:?}");
    // New art takes the selection's look (New Art Has Basic Appearance off).
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let dot = s.execute("path.freehand", &json!({"points": [[120, 80]], "style": "brush", "dot": true})).unwrap();
    let dot = NodeId(dot["id"].as_u64().unwrap());
    let after = dashes(&s, dot);
    assert_eq!(after, vec![false; after.len()], "no stroke of the dot is dashed");
    assert!(after.len() == 2, "the dot keeps both strokes: {after:?}");
}

#[test]
fn the_next_stroke_does_not_take_the_selected_dots_look() {
    let mut s = session();
    set_dot(&mut s, true);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4, "dash": [4, 4], "cap": "butt"})).unwrap();
    let dashed = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().dash.is_some();
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    let dot = newest(&s);
    assert!(!dashed(&s, dot), "the dot is solid");
    assert_eq!(s.doc().unwrap().selection.objects, vec![dot], "the dot is selected");
    // A query in between leaves the defaults as they were.
    s.execute("prefs.get", &json!({"key": "paintbrushClickDrawsDot"})).unwrap();
    gesture(&mut s, &[(Down, 50.0, 250.0), (Drag, 100.0, 290.0), (Drag, 150.0, 250.0), (Up, 150.0, 250.0)]);
    let stroke = newest(&s);
    assert_ne!(stroke, dot);
    assert!(dashed(&s, stroke), "the next stroke keeps the dashes");
}

#[test]
fn a_dot_selected_again_by_redo_or_after_a_preview_does_not_give_new_art_its_look() {
    let mut s = session();
    set_dot(&mut s, true);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4, "dash": [4, 4], "cap": "butt"})).unwrap();
    let dashed = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().dash.is_some();
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    let dot = newest(&s);
    assert_eq!(s.doc().unwrap().selection.objects, vec![dot], "Redo selects the dot again");
    // A stroke canceled with Escape selects the dot again as well.
    gesture(&mut s, &[(Down, 50.0, 150.0), (Drag, 100.0, 190.0), (Drag, 150.0, 150.0)]);
    s.tool_key(ToolKey::Escape, Mods { shift: false, alt: false, cmd: false, ctrl: false, space: false }, view()).unwrap();
    assert_eq!((objects(&s), s.doc().unwrap().selection.objects.clone()), (1, vec![dot]), "the canceled stroke is gone");
    // Turning New Art Has Basic Appearance on and off with the dot selected changes nothing either.
    s.execute("appearance.setNewArtBasic", &json!({"on": true})).unwrap();
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    gesture(&mut s, &[(Down, 50.0, 250.0), (Drag, 100.0, 290.0), (Drag, 150.0, 250.0), (Up, 150.0, 250.0)]);
    let stroke = newest(&s);
    assert_ne!(stroke, dot);
    assert!(dashed(&s, stroke), "the next stroke keeps the dashes the dot dropped");
}

#[test]
fn a_zero_length_path_with_a_butt_cap_still_gives_new_art_its_look() {
    let mut s = session();
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let path = s.execute("path.freehand", &json!({"points": [[50, 50], [50, 50]], "fit": false})).unwrap();
    let path = NodeId(path["id"].as_u64().unwrap());
    {
        let d = s.doc().unwrap();
        let node = d.doc.node(path).unwrap();
        let at: Vec<Point> = node.path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(at, vec![Point::new(50.0, 50.0); 2], "the same shape as a dot");
        assert_eq!(node.appearance.stroke().unwrap().cap, LineCap::Butt, "but drawn without the dot's round cap");
        assert_eq!(d.selection.objects, vec![path]);
    }
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let new_art = s.execute("appearance.newArt", &json!({})).unwrap();
    assert_eq!(new_art["opacity"].as_f64(), Some(50.0), "new art takes the selected path's opacity: {new_art}");
}

#[test]
fn a_stroke_canceled_from_a_selected_dot_leaves_the_new_art_fill() {
    let mut s = session();
    set_dot(&mut s, true);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "paintbrush", "values": {"fill": true}})).unwrap();
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    let dot = newest(&s);
    assert!(!s.doc().unwrap().doc.node(dot).unwrap().appearance.fill_paint().is_none(), "the dot is filled");
    let fill = s.paint.fill.clone();
    assert!(!fill.is_none());
    s.set_tool_option_cmd(&json!({"tool": "paintbrush", "values": {"fill": false}})).unwrap();
    gesture(&mut s, &[(Down, 50.0, 250.0), (Drag, 100.0, 290.0), (Drag, 150.0, 250.0)]);
    s.tool_key(ToolKey::Escape, Mods { shift: false, alt: false, cmd: false, ctrl: false, space: false }, view()).unwrap();
    assert_eq!((objects(&s), s.doc().unwrap().selection.objects.clone()), (1, vec![dot]), "the canceled stroke is gone");
    assert_eq!(s.paint.fill, fill, "the canceled stroke leaves the new-art fill");
}

#[test]
fn with_fill_new_brush_strokes_the_dot_and_the_next_stroke_keep_the_fill() {
    let mut s = session();
    set_dot(&mut s, true);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "paintbrush", "values": {"fill": true}})).unwrap();
    let filled = |s: &Session, id: NodeId| !s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().is_none();
    click(&mut s, "paintbrush", Point::new(120.0, 80.0));
    let dot = newest(&s);
    assert!(filled(&s, dot), "the dot takes the fill");
    gesture(&mut s, &[(Down, 50.0, 50.0), (Drag, 100.0, 90.0), (Drag, 150.0, 50.0), (Up, 150.0, 50.0)]);
    let stroke = newest(&s);
    assert_ne!(stroke, dot);
    assert!(filled(&s, stroke), "the next stroke still takes the fill");
}

#[test]
fn the_preference_is_saved_and_older_preferences_read_it_as_off() {
    let mut s = session();
    set_dot(&mut s, true);
    let saved = s.prefs.to_json();
    assert_eq!(saved["paintbrushClickDrawsDot"], json!(true));
    assert!(serde_json::from_value::<Prefs>(saved).unwrap().paintbrush_click_draws_dot);
    let mut old = Prefs::default().to_json();
    old.as_object_mut().unwrap().remove("paintbrushClickDrawsDot");
    assert!(!serde_json::from_value::<Prefs>(old).unwrap().paintbrush_click_draws_dot);
}

#[test]
fn path_freehand_dot_needs_one_brush_point() {
    let mut s = session();
    let ok = s.execute("path.freehand", &json!({"points": [[10, 20]], "style": "brush", "dot": true})).unwrap();
    let id = NodeId(ok["id"].as_u64().unwrap());
    let anchors = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len();
    assert_eq!(anchors, 2);
    for bad in [
        json!({"points": [[10, 20], [30, 40]], "style": "brush", "dot": true}),
        json!({"points": [[10, 20]], "dot": true}),
        json!({"points": [[10, 20]], "style": "brush", "dot": true, "closed": true}),
        json!({"points": [[10, 20]], "style": "brush", "dot": true, "preview": true}),
        json!({"points": [[10, 20]], "style": "brush", "dot": "yes"}),
        json!({"points": [[10, 20]], "style": "brush"}),
    ] {
        let n = objects(&s);
        assert!(s.execute("path.freehand", &bad).is_err(), "{bad}");
        assert_eq!(objects(&s), n, "nothing changes for {bad}");
    }
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Nib", "params": {"angle": 20, "roundness": 30, "size": 8}})).unwrap();
    let n = objects(&s);
    let named = json!({"points": [[10, 20]], "style": "brush", "dot": true, "brush": "Nib"});
    assert!(s.execute("brush.freehand", &named).is_err(), "a named brush draws no dot");
    assert_eq!(objects(&s), n);
}
