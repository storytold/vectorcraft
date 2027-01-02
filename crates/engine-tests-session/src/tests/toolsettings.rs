//! Tool options that persist across tool switches, documents and launches (`Prefs::tool_settings`).

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/toolsettings.rs");

#[test]
fn blob_tip_options_report_and_persist() {
    let mut s = session();
    select(&mut s, "blobBrush");
    assert_eq!((s.tool_options()["angle"].as_f64(), s.tool_options()["roundness"].as_f64()), (Some(0.0), Some(100.0)));
    s.set_tool_option("angle", &json!(45));
    s.set_tool_option("roundness", &json!(0));
    select(&mut s, "selection");
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut next, "blobBrush");
    assert_eq!((next.tool_options()["angle"].as_f64(), next.tool_options()["roundness"].as_f64()), (Some(45.0), Some(0.0)));
}

/// The Blob Brush's Angle, Roundness and Size modes and Variations are saved with the preferences, and
/// the Eraser keeps its own.
#[test]
fn blob_tip_variations_persist() {
    let mut s = session();
    let values = json!({
        "angleMode": "bearing", "angleVariation": 120.0,
        "roundnessMode": "random", "roundnessVariation": 35.0,
        "sizeMode": "tilt", "sizeVariation": 6.0
    });
    s.set_tool_option_cmd(&json!({"tool": "blobBrush", "values": values})).unwrap();
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    let (blob, eraser) = (next.tool_options_of("blobBrush"), next.tool_options_of("eraser"));
    for (key, want) in values.as_object().unwrap() {
        assert_eq!(&blob[key], want, "{key}");
        assert_ne!(&eraser[key], want, "the Eraser's {key}");
    }
}

/// The Circle tool's From Center survives a tool switch and is saved with the preferences.
#[test]
fn circle_from_center_persists() {
    let mut s = session();
    select(&mut s, "circle");
    let mut want = s.tool_options();
    assert_eq!(want["fromCenter"], json!(false));
    want["fromCenter"] = json!(true);
    s.set_tool_option("fromCenter", &json!(true));
    select(&mut s, "selection");
    select(&mut s, "circle");
    assert_eq!(s.tool_options(), want);
    select(&mut s, "selection");
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut next, "circle");
    assert_eq!(next.tool_options(), want);
}

#[test]
fn circle_tangent_to_start_path_persists() {
    let mut s = session();
    select(&mut s, "circle");
    assert_eq!(s.tool_options()["tangentToStartPath"], json!(false));
    s.set_tool_option("tangentToStartPath", &json!(true));
    select(&mut s, "selection");
    select(&mut s, "circle");
    assert_eq!(s.tool_options()["tangentToStartPath"], json!(true));

    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut next, "circle");
    assert_eq!(next.tool_options()["tangentToStartPath"], json!(true));
}

/// The Smart Connector tool's Route and Arrowhead survive a tool switch and are saved with the
/// preferences.
#[test]
fn smart_connector_options_persist() {
    let mut s = session();
    select(&mut s, "smartConnector");
    assert_eq!(s.tool_options(), json!({"route": "straight", "arrow": false}));
    s.set_tool_option("route", &json!("elbow"));
    s.set_tool_option("arrow", &json!(true));
    select(&mut s, "selection");
    select(&mut s, "smartConnector");
    assert_eq!(s.tool_options(), json!({"route": "elbow", "arrow": true}));

    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut next, "smartConnector");
    assert_eq!(next.tool_options(), json!({"route": "elbow", "arrow": true}));
}

/// An option set during a press (`tool.setOption`, or a Control bar change) is kept when the press
/// is dropped: the drop gives back only what the press itself changed.
#[test]
fn the_circle_from_center_set_during_a_dropped_press_is_kept() {
    let v = ViewInfo::default();
    let mut s = session();
    select(&mut s, "circle");
    let mut want = s.tool_options();
    s.set_tool_option("fromCenter", &json!(true));
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.set_tool_option_cmd(&json!({"key": "fromCenter", "value": false})).unwrap();
    s.drop_tool_press(v).unwrap();
    want["fromCenter"] = json!(false);
    assert_eq!(s.tool_options(), want);
    assert_eq!(s.prefs.tool_settings["circle"]["fromCenter"], json!(false));
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.set_tool_option("fromCenter", &json!(true));
    s.drop_tool_press(v).unwrap();
    want["fromCenter"] = json!(true);
    assert_eq!(s.tool_options(), want);
    assert_eq!(s.prefs.tool_settings["circle"]["fromCenter"], json!(true));
    // Setting a Parametric Shape's kind also puts its numbers back to that kind's: those are kept too.
    select(&mut s, "parametricShape");
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    let set = s.set_tool_option_cmd(&json!({"key": "kind", "value": "star"})).unwrap();
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.tool_options(), set);
}

#[test]
fn options_survive_a_tool_switch() {
    let mut s = session();
    select(&mut s, "mirrorCut");
    s.set_tool_option("axis", &json!("horizontal"));
    s.set_tool_option("keep", &json!("bottom"));
    select(&mut s, "selection");
    select(&mut s, "mirrorCut");
    assert_eq!(s.tool_options(), json!({"axis": "horizontal", "keep": "bottom"}));
    // Interaction state isn't kept: the Rotate tool's reference point starts afresh.
    select(&mut s, "rotate");
    s.set_tool_option("origin", &json!([10, 20]));
    select(&mut s, "selection");
    select(&mut s, "rotate");
    assert_eq!(s.tool_options(), json!({"origin": null}));
}

#[test]
fn liquify_tools_share_the_global_brush_but_not_their_own_options() {
    let mut s = session();
    select(&mut s, "warp");
    s.set_tool_option("width", &json!(60));
    s.set_tool_option("intensity", &json!(80));
    s.set_tool_option("detail", &json!(7));
    select(&mut s, "twirl");
    let o = s.tool_options();
    assert_eq!((o["width"].as_f64(), o["intensity"].as_f64(), o["detail"].as_f64()), (Some(60.0), Some(0.8), Some(2.0)));
    s.set_tool_option("rate", &json!(-90));
    select(&mut s, "warp");
    assert_eq!(s.tool_options()["detail"], json!(7.0));
    select(&mut s, "twirl");
    assert_eq!(s.tool_options()["rate"], json!(-90.0));
}

#[test]
fn another_tools_options_are_stored_and_shared_ones_reach_the_active_tool() {
    let mut s = session();
    select(&mut s, "warp");
    let o = s.set_tool_option_cmd(&json!({"tool": "pucker", "values": {"width": 40, "height": 30, "detail": 5}})).unwrap();
    assert_eq!((o["tool"].as_str(), o["detail"].as_f64()), (Some("pucker"), Some(5.0)));
    assert_eq!((s.tool_id(), s.tool_options()["width"].as_f64(), s.tool_options()["detail"].as_f64()), ("warp", Some(40.0), Some(2.0)));
    assert_eq!(s.tool_options_of("pucker")["height"], json!(30.0));
    select(&mut s, "pucker");
    assert_eq!(s.tool_options()["detail"], json!(5.0));
    // `{}` reads the options; an unknown tool is an error.
    assert_eq!(s.set_tool_option_cmd(&json!({})).unwrap(), s.tool_options());
    assert!(s.set_tool_option_cmd(&json!({"tool": "nope", "key": "width", "value": 1})).is_err());
}

#[test]
fn a_gesture_keeps_what_it_changed_and_a_document_switch_keeps_options() {
    let mut s = session();
    select(&mut s, "spiral");
    s.set_tool_option("segments", &json!(14));
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    assert_eq!(s.tool_id(), "spiral");
    assert_eq!(s.tool_options()["segments"], json!(14));
    s.set_active(0);
    assert_eq!(s.tool_options()["segments"], json!(14));
}

/// Escape on a grid drag puts back the dividers its arrows changed, in the saved options too,
/// while an option set during the drag stays.
#[test]
fn escape_on_a_drag_saves_the_options_it_put_back() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    select(&mut s, "rectangularGrid");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    // Saves every option, the rows the arrow changed included.
    s.set_tool_option("columns", &json!(8));
    assert_eq!(s.prefs.tool_settings["rectangularGrid"]["rows"], json!(6));
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    let saved = &s.prefs.tool_settings["rectangularGrid"];
    assert_eq!((saved["rows"].clone(), saved["columns"].clone()), (json!(5), json!(8)));
}

/// A dropped press (a long touch, a canceled touch, a second finger) keeps nothing it began: the
/// tool ends at rest with the options it had before the press, and the options the drag changed
/// are not stored. A release stores them.
#[test]
fn a_dropped_press_does_not_keep_what_its_drag_changed() {
    let mut s = session();
    select(&mut s, "polygon");
    let v = ViewInfo::default();
    let drag_with_one_more_side = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 150.0), v).unwrap();
        s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    };
    assert_eq!(s.tool_options()["sides"], json!(6));
    drag_with_one_more_side(&mut s);
    assert_eq!(s.tool_options()["sides"], json!(7));
    s.drop_tool_press(v).unwrap();
    assert!(!s.tool_busy(), "the tool is at rest");
    let st = s.active().unwrap();
    assert!(st.interaction.is_none() && st.doc.art_bounds().is_none(), "the polygon is not drawn");
    assert_eq!(s.tool_options()["sides"], json!(6), "the tool has its sides from before the press");
    assert_eq!(s.prefs.tool_settings.get("polygon").and_then(|o| o.get("sides")), None, "the dropped drag's sides are not stored");
    drag_with_one_more_side(&mut s);
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
    assert!(s.active().unwrap().doc.art_bounds().is_some(), "a release draws the polygon");
    assert_eq!(s.prefs.tool_settings["polygon"]["sides"], json!(7), "and stores its sides");
}

/// An option set with `tool.setOption` while a press is held survives the dropped press, in the
/// tool and in the stored options, while what the drag itself changed is put back in both.
#[test]
fn an_option_set_during_a_dropped_press_is_kept() {
    let mut s = session();
    select(&mut s, "rectangularGrid");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    s.tool_key(ToolKey::Right, Mods::default(), v).unwrap();
    assert_eq!((s.tool_options()["rows"].clone(), s.tool_options()["columns"].clone()), (json!(6), json!(6)));
    s.set_tool_option_cmd(&json!({"key": "columns", "value": 9})).unwrap();
    s.drop_tool_press(v).unwrap();
    let o = s.tool_options();
    assert_eq!((o["rows"].clone(), o["columns"].clone()), (json!(5), json!(9)), "the drag's rows go back; the set columns stay");
    let saved = &s.prefs.tool_settings["rectangularGrid"];
    assert_eq!((saved["rows"].clone(), saved["columns"].clone()), (json!(5), json!(9)), "the drag's rows are not stored; the set columns are");
    select(&mut s, "selection");
    select(&mut s, "rectangularGrid");
    let o = s.tool_options();
    assert_eq!((o["rows"].clone(), o["columns"].clone()), (json!(5), json!(9)), "a tool switch keeps the set columns");
    // The same through the desktop app's setter.
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    s.set_tool_option("columns", &json!(3));
    s.drop_tool_press(v).unwrap();
    let o = s.tool_options();
    assert_eq!((o["rows"].clone(), o["columns"].clone()), (json!(5), json!(3)));
    let saved = &s.prefs.tool_settings["rectangularGrid"];
    assert_eq!((saved["rows"].clone(), saved["columns"].clone()), (json!(5), json!(3)));
}

/// A Corner Radius preference set while a Rounded Rectangle press is held survives the dropped
/// press, in the tool and in the preference.
#[test]
fn a_corner_radius_set_during_a_dropped_press_is_kept() {
    let mut s = session();
    select(&mut s, "roundedRectangle");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    let mut p = s.prefs.clone();
    p.corner_radius = 30.0;
    s.apply_prefs(p);
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.tool_options()["cornerRadius"].as_f64(), Some(30.0), "the tool keeps the new radius");
    assert_eq!(s.prefs.corner_radius, 30.0, "the preference keeps it");
}

/// A dropped Pen press drops only the anchor it was placing: the path being drawn goes on with
/// the next click.
#[test]
fn a_dropped_pen_press_keeps_the_path_being_drawn() {
    let mut s = session();
    select(&mut s, "pen");
    let v = ViewInfo::default();
    let click = |s: &mut Session, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    };
    click(&mut s, 10.0, 10.0);
    click(&mut s, 100.0, 10.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 140.0, 120.0), v).unwrap();
    s.drop_tool_press(v).unwrap();
    click(&mut s, 10.0, 100.0);
    let d = &s.active().unwrap().doc;
    let paths = d.layers[0].children().unwrap();
    assert_eq!(paths.len(), 1, "no new path starts");
    assert_eq!(paths[0].path_data().unwrap().anchor_count(), 3, "the dropped anchor is not placed");
}

/// A dropped Pen press on the first anchor does not close the path or end it.
#[test]
fn a_dropped_pen_close_keeps_the_path_open_and_being_drawn() {
    let mut s = session();
    select(&mut s, "pen");
    let v = ViewInfo::default();
    let click = |s: &mut Session, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
    };
    click(&mut s, 10.0, 10.0);
    click(&mut s, 100.0, 10.0);
    click(&mut s, 100.0, 100.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, 10.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 40.0, 30.0), v).unwrap();
    s.drop_tool_press(v).unwrap();
    click(&mut s, 10.0, 100.0);
    let d = &s.active().unwrap().doc;
    let paths = d.layers[0].children().unwrap();
    assert_eq!(paths.len(), 1, "no new path starts");
    let pd = paths[0].path_data().unwrap();
    assert_eq!(pd.anchor_count(), 4, "the next click goes on the path");
    assert!(!pd.subpaths[0].closed, "the path is not closed");
}

/// A dropped marquee selects nothing: the selection stays as it was before the press.
#[test]
fn a_dropped_marquee_leaves_the_selection_alone() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 600, "y": 400, "width": 100, "height": 100})).unwrap();
    let before = s.doc().unwrap().selection.objects.clone();
    assert_eq!(before.len(), 1);
    select(&mut s, "selection");
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 350.0, 350.0), v).unwrap();
    s.drop_tool_press(v).unwrap();
    assert!(!s.tool_busy(), "the tool is at rest");
    assert_eq!(s.doc().unwrap().selection.objects, before);
}

/// A dropped Shift-drag marquee of the Artboard tool toggles no artboard: the tool takes Escape,
/// as during a drag, before its release.
#[test]
fn a_dropped_artboard_marquee_toggles_nothing() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 400})).unwrap();
    select(&mut s, "artboard");
    let before = s.tool_options()["selected"].clone();
    let v = ViewInfo::default();
    let shift = Mods { shift: true, ..Mods::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 1200.0, 500.0).with_mods(shift), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 1250.0, 550.0).with_mods(shift), v).unwrap();
    s.drop_tool_press(v).unwrap();
    assert!(!s.tool_busy(), "the tool is at rest");
    assert_eq!(s.tool_options()["selected"], before, "no artboard is toggled");
}

#[test]
fn options_are_saved_with_the_preferences() {
    let mut s = session();
    select(&mut s, "polygon");
    s.set_tool_option("sides", &json!(9));
    select(&mut s, "selection");
    let saved = serde_json::to_string(&s.prefs).unwrap();
    assert!(saved.contains("toolSettings"), "{saved}");
    // Next launch.
    let mut t = session();
    t.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut t, "polygon");
    assert_eq!(t.tool_options()["sides"], json!(9));
    // Older preference files have none; none are written until a tool keeps something.
    assert!(Prefs::default().to_json().get("toolSettings").is_none());
    let old: Prefs = serde_json::from_value(json!({"keyboardIncrement": 2})).unwrap();
    assert!(old.tool_settings.is_empty());
    // Resetting the preferences keeps them.
    t.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(t.prefs.tool_settings["polygon"]["sides"], json!(9));
}

#[test]
fn spiral_decay_is_normalized_for_active_and_inactive_tools_and_preferences() {
    let mut s = session();
    for active in [false, true] {
        select(&mut s, if active { "spiral" } else { "selection" });
        // A decay past the 99.99 % a spiral draws is refused, and nothing changes.
        let before = s.tool_options_of("spiral");
        let refused = s.set_tool_option_cmd(&json!({"tool": "spiral", "values": {"decay": 150, "segments": 4, "clockwise": false}}));
        assert_eq!(refused.err(), Some("tool `spiral`: `decay` must be a number from 5 to 99.99".to_string()));
        assert_eq!(s.tool_options_of("spiral"), before);
        let options = s.set_tool_option_cmd(&json!({"tool": "spiral", "values": {"decay": 99.99, "segments": 4, "clockwise": false}})).unwrap();
        assert_eq!(options["decay"], json!(99.99));
        assert_eq!(s.tool_options_of("spiral")["decay"], json!(99.99));
        assert_eq!(s.prefs.tool_settings["spiral"]["decay"], json!(99.99));
        assert_eq!(s.tool_id(), if active { "spiral" } else { "selection" });
        select(&mut s, "selection");
        select(&mut s, "spiral");
        assert_eq!(s.tool_options()["decay"], json!(99.99));
    }
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut restored = session();
    restored.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut restored, "spiral");
    assert_eq!(restored.tool_options(), json!({"decay": 99.99, "segments": 4, "clockwise": false}));
}

#[test]
fn legacy_spiral_decay_preferences_report_the_ratio_drawn_after_reopening() {
    use craft_geom::Point;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    // Older versions saved 100–150, although their geometry already capped the ratio at 0.9999.
    for clockwise in [false, true] {
        let mut s = session();
        let mut prefs = Prefs::default();
        prefs.tool_settings.insert("spiral".into(), json!({"decay": 150, "segments": 4, "clockwise": clockwise}).as_object().unwrap().clone());
        s.apply_prefs(serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap());
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        s.select_tool("spiral", view).unwrap();
        let decay = s.tool_options()["decay"].as_f64().unwrap();
        assert_eq!(decay, 99.99);
        let before = s.doc().unwrap().history.undo.len();
        for (kind, x) in [(PointerKind::Down, 200.0), (PointerKind::Drag, 300.0), (PointerKind::Up, 300.0)] {
            s.pointer(&PointerEvent::new(kind, x, 200.0), view).unwrap();
        }
        let d = s.doc().unwrap();
        assert_eq!(d.history.undo.len(), before + 1);
        assert_eq!(d.selection.objects.len(), 1);
        let id = d.selection.objects[0];
        let path = d.doc.node(id).unwrap().path_data().unwrap().clone();
        let anchors = &path.subpaths[0].anchors.to_vec();
        assert_eq!(anchors.len(), 5);
        assert!(!path.is_closed());
        let center = Point::new(200.0, 200.0);
        // The path runs from the centre end outwards, and decay is per full wind: four quarter-turn
        // segments give the decay.
        for pair in anchors.windows(2) {
            let ratio = pair[0].p.distance(center) / pair[1].p.distance(center);
            assert!((100.0 * ratio.powi(4) - decay).abs() < 1e-9);
        }
        assert_eq!(s.prefs.tool_settings["spiral"]["decay"], json!(99.99));
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(id).is_none());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap(), &path);
    }
}

/// Escape on a polygon or rounded rectangle drag puts back the side count or corner radius its
/// arrows changed, in the saved options and the Corner Radius preference too.
#[test]
fn escape_on_a_shape_drag_saves_the_option_it_put_back() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let drag = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
        s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
        // Saves every option, the one the arrow changed included.
        s.set_tool_option("length", &json!(50));
    };
    select(&mut s, "polygon");
    drag(&mut s);
    assert_eq!(s.prefs.tool_settings["polygon"]["sides"], json!(7));
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert_eq!(s.prefs.tool_settings["polygon"]["sides"], json!(6));
    select(&mut s, "roundedRectangle");
    let radius = s.prefs.corner_radius;
    drag(&mut s);
    assert_eq!(s.prefs.corner_radius, radius + 1.0);
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert_eq!(s.prefs.corner_radius, radius);
}

/// Setting another tool's option during a polygon drag leaves the drag's options alone: Escape
/// still puts back the side count the arrow changed.
#[test]
fn escape_puts_back_the_sides_after_another_tool_s_option_is_set() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    select(&mut s, "polygon");
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    // Saves every option, the one the arrow changed included.
    s.set_tool_option("length", &json!(50));
    let values = json!({"points": 9});
    s.set_tool_options(Some("star"), values.as_object().unwrap());
    assert_eq!(s.tool_options()["sides"], json!(7), "the drag keeps its side count");
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert_eq!(s.tool_options()["sides"], json!(6));
    assert_eq!(s.prefs.tool_settings["polygon"]["sides"], json!(6));
    assert_eq!(s.prefs.tool_settings["star"]["points"], json!(9));
}

/// `tool.setOption` with a value of the wrong type, a number out of range, an unknown value or an
/// option the tool doesn't have is an error naming the tool and the option. Nothing is set, also
/// when another option given with it is good, and nothing is saved or recorded for undo.
#[test]
fn bad_option_values_are_errors_that_set_nothing() {
    let mut s = session();
    select(&mut s, "smooth");
    let (options, saved, undo) = (s.tool_options(), s.prefs.tool_settings.clone(), s.doc().unwrap().history.undo.len());
    let fidelity = "tool `smooth`: `fidelity` must be a number from 0.05 to 100";
    for bad in [json!("abc"), json!(true), json!(-3), json!(1e9), json!(null), json!([2])] {
        assert_eq!(s.set_tool_option_cmd(&json!({"key": "fidelity", "value": bad})).unwrap_err(), fidelity, "{bad}");
    }
    let cases = [
        (json!({"key": "bogus", "value": 1}), "tool `smooth`: unknown option `bogus`"),
        (json!({"tool": "pencil", "values": {"closeWithin": 5, "fidelity": "x"}}), "tool `pencil`: `fidelity` must be a number from 0.01 to 100"),
        (json!({"tool": "pencil", "key": "fill", "value": "yes"}), "tool `pencil`: `fill` must be true or false"),
        (
            json!({"tool": "blobBrush", "key": "sizeMode", "value": "huge"}),
            "tool `blobBrush`: `sizeMode` must be one of `fixed`, `random`, `pressure`, `tilt`, `bearing`, `rotation`, `stylusWheel`",
        ),
        (
            json!({"tool": "blobBrush", "values": {"angleMode": "random", "angleVariation": 181}}),
            "tool `blobBrush`: `angleVariation` must be a number from 0 to 180",
        ),
        (json!({"tool": "eraser", "key": "fidelity", "value": 4}), "tool `eraser`: unknown option `fidelity`"),
        (json!({"tool": "polygon", "key": "sides", "value": 2}), "tool `polygon`: `sides` must be a whole number from 3 to 1000"),
        (
            json!({"tool": "mirrorCut", "key": "axis", "value": "diagonal"}),
            "tool `mirrorCut`: `axis` must be one of `vertical`, `horizontal`, `free`",
        ),
        (json!({"tool": "selection", "key": "fidelity", "value": 4}), "tool `selection`: unknown option `fidelity`"),
        (json!({"values": [1]}), "`values` must be an object"),
        (json!({"tool": 3, "key": "fidelity", "value": 4}), "`tool` must be a tool id"),
        (json!({"key": "fidelity"}), "`value` is missing for `fidelity`"),
    ];
    for (p, want) in cases {
        assert_eq!(s.set_tool_option_cmd(&p).unwrap_err(), want, "{p}");
    }
    assert_eq!(s.tool_options_of("pencil")["closeWithin"], session().tool_options_of("pencil")["closeWithin"]);
    assert_eq!((s.tool_options(), &s.prefs.tool_settings, s.doc().unwrap().history.undo.len()), (options, &saved, undo));
    // A good value after the errors is set and read back.
    assert_eq!(s.set_tool_option_cmd(&json!({"key": "fidelity", "value": 9})).unwrap()["fidelity"], json!(9.0));
}

/// `tool.setOption {}` reads the options, of the active tool or of the tool named, and saves nothing.
#[test]
fn an_empty_set_option_reads_and_saves_nothing() {
    let mut s = session();
    select(&mut s, "smooth");
    let saved = s.prefs.tool_settings.clone();
    assert_eq!(s.set_tool_option_cmd(&json!({})).unwrap(), s.tool_options());
    assert_eq!(s.set_tool_option_cmd(&json!({"tool": "flare"})).unwrap(), s.tool_options_of("flare"));
    // No params (null) read too; params that are not an object are an error.
    assert_eq!(s.set_tool_option_cmd(&serde_json::Value::Null).unwrap(), s.tool_options());
    for (bad, got) in [(json!(true), "true"), (json!([]), "[]")] {
        assert_eq!(s.set_tool_option_cmd(&bad).unwrap_err(), format!("the params must be an object, not {got}"));
    }
    assert_eq!(s.prefs.tool_settings, saved);
}

/// A Place queue with a malformed entry is an error, and the queue held stays as it was.
#[test]
fn a_malformed_place_queue_is_an_error() {
    let mut s = session();
    select(&mut s, "place");
    let entry = json!({"params": {"svg": "<svg/>"}, "name": "a", "width": 10, "height": 10});
    s.set_tool_option_cmd(&json!({"key": "queue", "value": {"entries": [entry]}})).unwrap();
    let bad = json!({"params": {}, "name": "b", "width": "wide", "height": 10});
    let e = s.set_tool_option_cmd(&json!({"key": "queue", "value": {"entries": [entry, bad]}})).unwrap_err();
    assert!(e.starts_with("tool `place`: `queue` must be"), "{e}");
    assert_eq!(s.tool_options()["names"], json!(["a"]));
    assert_eq!(
        s.set_tool_option_cmd(&json!({"key": "current", "value": 1})).unwrap_err(),
        "tool `place`: `current` must be the index of a queued file, from 0 to 0"
    );
}

/// A `current` given with a new Place queue picks among the files of that queue.
#[test]
fn a_place_queue_and_its_current_file_set_together() {
    let mut s = session();
    select(&mut s, "place");
    let entry = |name: &str| json!({"params": {"svg": "<svg/>"}, "name": name, "width": 10, "height": 10});
    let queue = json!({"entries": [entry("a"), entry("b"), entry("c")]});
    let out = s.set_tool_option_cmd(&json!({"values": {"queue": queue, "current": 2}})).unwrap();
    assert_eq!((out["names"].clone(), out["current"].clone()), (json!(["a", "b", "c"]), json!(2)));
    let short = json!({"entries": [entry("d")]});
    let e = s.set_tool_option_cmd(&json!({"values": {"queue": short, "current": 2}})).unwrap_err();
    assert_eq!(e, "tool `place`: `current` must be the index of a queued file, from 0 to 0");
    assert_eq!(s.tool_options()["names"], json!(["a", "b", "c"]), "a refused call keeps the queue held");
}

/// A value given with a parametric shape's new `kind` is checked against that kind's range and
/// set on it, whether the tool is chosen or not.
#[test]
fn a_parametric_shape_kind_and_its_values_set_together() {
    for active in [false, true] {
        let mut s = session();
        if active {
            select(&mut s, "parametricShape");
        }
        let set = |s: &mut Session, values: serde_json::Value| s.set_tool_option_cmd(&json!({"tool": "parametricShape", "values": values}));
        set(&mut s, json!({"kind": "polygon"})).unwrap();
        let out = set(&mut s, json!({"kind": "star", "a": 0.8})).unwrap();
        assert_eq!((out["kind"].clone(), out["a"].clone()), (json!("star"), json!(0.8)), "active {active}");
        set(&mut s, json!({"kind": "ring"})).unwrap();
        let out = set(&mut s, json!({"kind": "star", "a": 1.0})).unwrap();
        assert_eq!((out["kind"].clone(), out["a"].clone()), (json!("star"), json!(1.0)), "active {active}");
        let e = set(&mut s, json!({"kind": "ring", "a": 1.0})).unwrap_err();
        assert!(e.contains("`a`"), "{e}");
        assert_eq!(s.tool_options_of("parametricShape")["kind"], json!("star"), "a refused call sets nothing");
    }
}

/// Open Slice is kept while another tool is chosen, and a call with a bad value of it sets nothing.
#[test]
fn a_parametric_shapes_open_slice_stays_set_across_a_tool_switch() {
    let mut s = session();
    select(&mut s, "parametricShape");
    s.set_tool_option_cmd(&json!({"values": {"kind": "ellipse", "sliceOpen": true}})).unwrap();
    select(&mut s, "selection");
    select(&mut s, "parametricShape");
    assert_eq!(s.tool_options()["sliceOpen"], json!(true));
    let before = s.tool_options();
    let e = s.set_tool_option_cmd(&json!({"values": {"width": 40, "sliceOpen": 1}})).unwrap_err();
    assert!(e.contains("`sliceOpen`"), "{e}");
    assert_eq!(s.tool_options(), before);
}

/// The Shape Builder picks colors from the color swatches by default: a fresh session, and saved
/// preferences that hold other Shape Builder options but no `pickColorFrom`, give `swatches`.
/// Preferences saved without `toolSettingsVersion` read a saved `artwork` as `swatches` once and
/// are then written with the version, so a later `artwork` is kept. A saved `swatches` is kept.
#[test]
fn shape_builder_pick_color_from_defaults_to_swatches_and_migrates_a_saved_artwork_once() {
    let mut s = session();
    select(&mut s, "shapeBuilder");
    assert_eq!(s.tool_options()["pickColorFrom"], json!("swatches"), "a fresh session");
    select(&mut s, "selection");
    assert_eq!(s.prefs.to_json()["toolSettingsVersion"], json!(1), "stored settings are written with the version");
    let load = |version: Option<u32>, saved: &Value| {
        let mut prefs = Prefs::default().to_json();
        prefs["toolSettings"] = json!({ "shapeBuilder": saved });
        let fields = prefs.as_object_mut().unwrap();
        match version {
            Some(v) => fields.insert("toolSettingsVersion".into(), json!(v)),
            None => fields.remove("toolSettingsVersion"),
        };
        let mut next = session();
        next.apply_prefs(serde_json::from_str(&prefs.to_string()).unwrap());
        next
    };
    for (version, saved, want) in [
        (None, json!({"highlightFill": false}), "swatches"),
        (None, json!({"pickColorFrom": "artwork"}), "swatches"),
        (None, json!({"pickColorFrom": "swatches"}), "swatches"),
        (Some(1), json!({"pickColorFrom": "artwork"}), "artwork"),
        (Some(1), json!({"pickColorFrom": "swatches"}), "swatches"),
        (Some(1), json!({"highlightFill": false}), "swatches"),
    ] {
        let mut next = load(version, &saved);
        assert_eq!(next.prefs.tool_settings_version, 1, "the version is written: {version:?} {saved}");
        select(&mut next, "shapeBuilder");
        assert_eq!(next.tool_options()["pickColorFrom"], json!(want), "saved {version:?} {saved}");
        select(&mut next, "selection");
        assert_eq!(next.prefs.tool_settings["shapeBuilder"]["pickColorFrom"], json!(want), "stored again: {version:?} {saved}");
    }
    // Artwork picked after the update, or in a session that started without saved settings, is
    // kept at the next launch.
    for mut next in [load(None, &json!({"pickColorFrom": "artwork"})), session()] {
        select(&mut next, "shapeBuilder");
        next.set_tool_option("pickColorFrom", &json!("artwork"));
        select(&mut next, "selection");
        let saved_text = serde_json::to_string(&next.prefs).unwrap();
        let mut later = session();
        later.apply_prefs(serde_json::from_str(&saved_text).unwrap());
        select(&mut later, "shapeBuilder");
        assert_eq!(later.tool_options()["pickColorFrom"], json!("artwork"), "picked after the update: {saved_text}");
    }
}

/// Display Bitmaps as Anti-aliased Images is off by default (#10712). Preferences saved without
/// `defaultsVersion` hold the old default, on, whether or not it was chosen, so they read as off
/// once and are then saved with the version. Turned on after that, it stays on at the next launch
/// and when another preference changes.
#[test]
fn smooth_bitmaps_is_off_by_default_and_a_saved_on_is_turned_off_once() {
    let load = |saved: Value| {
        let mut next = session();
        next.apply_prefs(serde_json::from_value(saved).unwrap());
        next
    };
    let mut fresh = session();
    assert_eq!(fresh.prefs.to_json()["smoothBitmaps"], json!(false), "a fresh session");
    fresh.execute("prefs.set", &json!({"key": "smoothBitmaps", "value": true})).unwrap();
    assert!(load(fresh.prefs.to_json()).prefs.smooth_bitmaps, "turned on in a fresh session");

    for saved in [true, false] {
        let mut prefs = Prefs::default().to_json();
        prefs["smoothBitmaps"] = json!(saved);
        prefs["cornerRadius"] = json!(7.0);
        prefs.as_object_mut().unwrap().remove("defaultsVersion").unwrap();
        let mut next = load(prefs);
        assert_eq!((next.prefs.smooth_bitmaps, next.prefs.defaults_version), (false, defaults_version()), "saved {saved}");
        assert_eq!(next.prefs.corner_radius, 7.0, "the other preferences are kept");

        next.execute("prefs.set", &json!({"key": "smoothBitmaps", "value": true})).unwrap();
        next.execute("prefs.set", &json!({"key": "cornerRadius", "value": 9.0})).unwrap();
        assert!(load(next.prefs.to_json()).prefs.smooth_bitmaps, "turned on after the update, saved {saved}");
    }
}

/// Both rows of Appearance of Black are rich black by default. Preferences saved before version 2
/// of the defaults hold the old default, `accurate`, whether or not it was chosen, so they read as
/// `rich` once. `accurate` chosen after that stays at the next launch, and the update from version 1
/// leaves `smoothBitmaps`, which version 1 updated, as it was saved.
#[test]
fn appearance_of_black_is_rich_by_default_and_a_saved_accurate_becomes_rich_once() {
    // Other tests draw previews with `blackOnScreen`.
    if !super::in_own_process("tests::toolsettings::appearance_of_black_is_rich_by_default_and_a_saved_accurate_becomes_rich_once") {
        return;
    }
    let load = |saved: Value| {
        let mut next = session();
        next.apply_prefs(serde_json::from_value(saved).unwrap());
        next
    };
    let blacks = |s: &Session| (s.prefs.black_on_screen.clone(), s.prefs.black_output.clone());
    let both = |v: &str| (v.to_string(), v.to_string());
    assert_eq!(blacks(&session()), both("rich"), "a fresh session");

    for version in [None, Some(1)] {
        let mut prefs = Prefs::default().to_json();
        prefs["blackOnScreen"] = json!("accurate");
        prefs["blackOutput"] = json!("accurate");
        prefs["smoothBitmaps"] = json!(true);
        match version {
            Some(v) => prefs["defaultsVersion"] = json!(v),
            None => drop(prefs.as_object_mut().unwrap().remove("defaultsVersion").unwrap()),
        }
        let mut next = load(prefs);
        assert_eq!((blacks(&next), next.prefs.defaults_version), (both("rich"), defaults_version()), "saved with version {version:?}");
        assert_eq!(next.prefs.smooth_bitmaps, version == Some(1), "saved with version {version:?}");

        for key in ["blackOnScreen", "blackOutput"] {
            next.execute("prefs.set", &json!({"key": key, "value": "accurate"})).unwrap();
        }
        assert_eq!(blacks(&load(next.prefs.to_json())), both("accurate"), "chosen after the update from version {version:?}");
    }

    let mut newer = Prefs::default().to_json();
    newer["blackOnScreen"] = json!("accurate");
    newer["defaultsVersion"] = json!(defaults_version() + 1);
    let next = load(newer);
    let kept = (next.prefs.black_on_screen.as_str(), next.prefs.defaults_version);
    assert_eq!(kept, ("accurate", defaults_version() + 1), "a newer version is kept");
}

/// The version new preferences are saved with.
fn defaults_version() -> u32 {
    Prefs::default().defaults_version
}

/// Add Tool… Menu in Submenus is on by default. Preferences saved without it, as version 0.27.0 saves them, read as on, and
/// so does an off saved before version 3 of the defaults, once. Turned off after that, it stays off at the next launch.
#[test]
fn add_tool_submenus_is_on_by_default_and_a_saved_off_is_turned_on_once() {
    // Other tests draw previews with `blackOnScreen`.
    if !super::in_own_process("tests::toolsettings::add_tool_submenus_is_on_by_default_and_a_saved_off_is_turned_on_once") {
        return;
    }
    let load = |saved: Value| {
        let mut next = session();
        next.apply_prefs(serde_json::from_value(saved).unwrap());
        next
    };
    assert!(session().prefs.add_tool_submenus, "a fresh session");
    // As version 0.27.0 saves them: neither key.
    let mut released = Prefs::default().to_json();
    for key in ["defaultsVersion", "addToolSubmenus"] {
        released.as_object_mut().unwrap().remove(key).unwrap();
    }
    assert!(load(released).prefs.add_tool_submenus, "saved by version 0.27.0");
    let mut current = Prefs::default().to_json();
    current["defaultsVersion"] = json!(3);
    current["addToolSubmenus"] = json!(false);
    assert!(!load(current).prefs.add_tool_submenus, "an off saved with version 3 is the user's");
    for saved in [None, Some(false), Some(true)] {
        let mut prefs = Prefs::default().to_json();
        prefs["defaultsVersion"] = json!(2);
        prefs["blackOnScreen"] = json!("accurate");
        match saved {
            Some(on) => prefs["addToolSubmenus"] = json!(on),
            None => drop(prefs.as_object_mut().unwrap().remove("addToolSubmenus").unwrap()),
        }
        let mut next = load(prefs);
        assert!(next.prefs.add_tool_submenus, "saved as {saved:?}");
        assert_eq!(next.prefs.black_on_screen, "accurate", "the settings version 2 updated stay as saved");
        next.execute("prefs.set", &json!({"key": "addToolSubmenus", "value": false})).unwrap();
        assert!(!load(next.prefs.to_json()).prefs.add_tool_submenus, "turned off after the update, saved as {saved:?}");
    }
}
