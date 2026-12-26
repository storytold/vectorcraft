use serde_json::json;
use vectorcraft_engine::Session;

use super::*;

/// `ui.layersFilter` reads its lists by name in the popup's order, keeps a list it is not given,
/// and changes nothing when a list holds anything else.
#[test]
fn the_filter_command_reads_its_lists_by_name() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let r = app.run("ui.layersFilter", json!({"objects": ["guides", "paths", "paths"], "layers": ["hidden"]})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": ["hidden"]}));
    let r = app.run("ui.layersFilter", json!({"layers": []})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": []}));
    for bad in [json!({"objects": ["paths", "layers"]}), json!({"objects": "paths"}), json!({"objects": [], "layers": ["visible"]})] {
        let e = app.run("ui.layersFilter", bad.clone()).unwrap_err();
        let key = if bad["layers"].is_null() { "objects" } else { "layers" };
        assert!(e.starts_with(&format!("`{key}` must be an array of these names: ")), "{bad}: {e}");
    }
    assert_eq!(app.run("ui.layersFilter", json!({})).unwrap(), json!({"objects": ["paths", "guides"], "layers": []}), "unchanged");
}

#[test]
fn footer_disables_unavailable_actions_and_enables_valid_targets() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.enabled("Locate Object"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
    assert!(!panel.enabled("Delete Selection"));

    panel.app().session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    panel.frame();
    assert!(panel.enabled("Locate Object"));
    assert!(panel.enabled("Make/Release Clipping Mask"));

    panel.app().session.execute("layer.new", &json!({})).unwrap();
    panel.frame();
    assert!(panel.enabled("Delete Selection"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
}

/// A collapsed row's held-art mark stays legible next to a full selection and inside the hit cell.
#[test]
fn a_collapsed_layers_held_art_mark_is_legible_and_distinct() {
    use crate::tests::panel_harness::Panel;
    use egui::{Color32, Rect, Shape};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 320, "height": 240})).unwrap();
    app.run("layer.new", json!({"name": "Empty", "color": "#20f1da"})).unwrap();
    app.run("layer.new", json!({"name": "Full", "color": "#e33acf"})).unwrap();
    let full = app.run("shape.rectangle", json!({"x": 35, "y": 80, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("layer.new", json!({"name": "Partial", "color": "#e3c33a"})).unwrap();
    let held = app.run("shape.rectangle", json!({"x": 35, "y": 120, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 120, "y": 120, "width": 35, "height": 25})).unwrap();
    app.run("select.set", json!({"ids": [full, held]})).unwrap();
    app.run("ui.layersExpand", json!({"open": false})).unwrap();
    let mut panel = Panel::new(app, show);

    for pixels_per_point in [1.0, 1.5] {
        let (shapes, _) = panel.paint_at(pixels_per_point);
        let cell = |row: &str| panel.rect(&format!("Select art of {row}"));
        let mark = |cell: Rect, fill| {
            shapes.iter().find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == fill && cell.contains(rect.rect.center()) => Some(rect.rect),
                _ => None,
            })
        };
        let held_cell = cell("Partial");
        let full_cell = cell("Full");
        let held = mark(held_cell, Color32::from_rgb(227, 195, 58)).expect("collapsed partial layer's mark");
        let full = mark(full_cell, Color32::from_rgb(227, 58, 207)).expect("full selection mark");
        assert!(held.width() >= 0.75 * full.width(), "the held mark remains easy to see at {pixels_per_point} px/pt");
        assert!(held.width() < full.width(), "full and partial selection remain visibly different");
        assert!(held_cell.contains_rect(held) && full_cell.contains_rect(full));
        assert!(held_cell.width() > full.width() && held_cell.size() == full_cell.size());
        assert!(mark(cell("Empty"), Color32::from_rgb(32, 241, 218)).is_none());
    }
}

/// In isolation mode, Delete Selection with a ruler guide selected and no row highlighted deletes
/// nothing outside the isolated art: the guide and the art stay.
#[test]
fn delete_selection_in_isolation_mode_keeps_a_selected_guide_outside_it() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let _ = app.run("ui.layerDelete", json!({}));
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.ruler_guides().len(), 1, "the guide outside the isolated group stays");
    assert!([layer, group, a, b].iter().all(|id| doc.node(*id).is_some()), "nothing else is deleted");
}
