use super::*;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/align/tests.rs");

#[test]
fn single_object_aligns_to_artboard() {
    let p = align_params(json!({"horizontal": "left"}), AlignTo::Selection, 1);
    assert_eq!(p["to"], "artboard");
    let p = align_params(json!({"vertical": "top"}), AlignTo::Selection, 3);
    assert_eq!(p["to"], "selection");
    // One object and a key: the key is a guide (#2143), which it aligns to.
    assert_eq!(align_params(json!({}), AlignTo::Key, 1)["to"], "key");
}

/// The Align To choice is kept with the UI state, which the app saves with its preferences and
/// `ui.inspect` reports. A saved value other than "artboard" reads as Selection, and the rest of
/// the state still loads.
#[test]
fn the_align_to_choice_is_kept_with_the_ui_state() {
    let (app, _, _) = back_and_front();
    let mut panel = Panel::new(app, show);
    panel.click("Align to Artboard");
    assert_eq!(serde_json::to_value(&panel.app().ui).unwrap()["align_to"], "artboard");
    let back: crate::UiState = serde_json::from_value(serde_json::to_value(&panel.app().ui).unwrap()).unwrap();
    assert_eq!(back.align_to, AlignTo::Artboard);
    for v in [json!("key"), json!("Artboard"), json!(3), Value::Null] {
        let ui: crate::UiState = serde_json::from_value(json!({"align_to": v, "place_link": false})).unwrap();
        assert_eq!((ui.align_to, ui.place_link), (AlignTo::Selection, false), "{v}");
    }
    let old: crate::UiState = serde_json::from_value(json!({})).unwrap();
    assert_eq!(old.align_to, AlignTo::Selection, "preferences saved without it");
}

/// The command of an Align panel button runs what a click on the button runs: Horizontal
/// Align Right aligns to the selection, to the active artboard with Align to Artboard, and to
/// the key object while there is one. Horizontal Distribute Left sends the key and the
/// Distribute Spacing value, and Horizontal Distribute Space makes the gaps equal.
#[test]
fn a_shortcut_runs_its_align_panel_button() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let ids: Vec<Value> = [(10, 20), (50, 40), (120, 20)]
        .into_iter()
        .map(|(x, w)| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": w, "height": 10})).unwrap()["id"].clone())
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let edges = |app: &VectorcraftApp, right: bool| {
        let st = app.session.active().unwrap();
        ids.iter()
            .map(|id| {
                let b = st.doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
                if right { b.x1 } else { b.x0 }
            })
            .collect::<Vec<_>>()
    };
    let sent = |app: &VectorcraftApp| {
        let (id, p) = app.session.journal.last().unwrap();
        (id.clone(), p["to"].clone(), p.get("spacing").cloned())
    };
    app.run("align.horizontalRight", json!({})).unwrap();
    assert_eq!(edges(&app, true), [140.0; 3], "Align to Selection: {}", app.ui.status);
    app.run("edit.undo", json!({})).unwrap();
    app.ui.align_to = AlignTo::Artboard;
    app.run("align.horizontalRight", json!({})).unwrap();
    assert_eq!(edges(&app, true), [200.0; 3], "Align to Artboard: {}", app.ui.status);
    app.run("edit.undo", json!({})).unwrap();
    app.run("select.key", json!({"id": ids[1]})).unwrap();
    app.run("align.horizontalRight", json!({})).unwrap();
    assert_eq!(edges(&app, true), [90.0; 3], "the key object's right edge: {}", app.ui.status);
    app.run("edit.undo", json!({})).unwrap();
    // Distribute Objects with the key object and a Distribute Spacing value of 15 pt.
    app.ui.align_spacing = 15.0;
    app.run("align.distributeHorizontalLeft", json!({})).unwrap();
    assert_eq!(sent(&app), ("object.distribute".to_string(), json!("key"), Some(json!(15.0))));
    assert_eq!(edges(&app, false), [35.0, 50.0, 65.0], "15 pt apart: {}", app.ui.status);
    app.run("edit.undo", json!({})).unwrap();
    // Distribute Spacing with Align to Selection: the outer objects stay, and the gaps are equal.
    app.run("select.key", json!({})).unwrap();
    app.ui.align_to = AlignTo::Selection;
    app.ui.align_to = AlignTo::Selection;
    app.run("align.distributeHorizontalSpace", json!({})).unwrap();
    assert_eq!(sent(&app), ("object.distributeSpacing".to_string(), json!("selection"), None));
    assert_eq!(edges(&app, false), [10.0, 55.0, 120.0], "25 pt gaps: {}", app.ui.status);
}

/// With Align to Artboard chosen, the Align panel's Horizontal Distribute Left puts the
/// outermost of three objects (20, 40 and 20 pt wide) on the active artboard's left and right
/// edges and spaces their left edges evenly, and Horizontal Distribute Space makes the gaps
/// between them equal. With Align to Selection chosen, the outermost objects stay put.
#[test]
fn the_distribute_buttons_follow_align_to_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": 2})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let ids: Vec<Value> = [(10, 20), (50, 40), (120, 20)]
        .into_iter()
        .map(|(x, w)| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": w, "height": 10})).unwrap()["id"].clone())
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let lefts = |panel: &Panel| ids.iter().map(|id| left_edge(&panel.app(), id)).collect::<Vec<_>>();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Left");
    assert_eq!(lefts(&panel), [10.0, 65.0, 120.0], "Align to Selection: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    // The objects are on artboard 0, and artboard 1 is the active one.
    panel.app().ui.align_to = AlignTo::Artboard;
    panel.app().view_mut().unwrap().artboard = 1;
    let (x0, x1) = (boards[1].x0, boards[1].x1);
    panel.click("Horizontal Distribute Left");
    assert_eq!(lefts(&panel), [x0, x0 + 90.0, x1 - 20.0], "the active artboard's edges: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.click("Horizontal Distribute Space");
    assert_eq!(lefts(&panel), [x0, x0 + 80.0, x1 - 20.0], "60 pt gaps: {}", panel.app().ui.status);
}

/// With a key object, the Align panel's Distribute Objects buttons send the Distribute Spacing
/// value: Horizontal Distribute Left puts the others' left edges on the key's left edge with
/// the default value of 0, and puts them 15 pt apart from it with 15. Without a key object
/// they send no spacing.
#[test]
fn the_distribute_objects_buttons_send_the_spacing_with_a_key_object() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let ids: Vec<Value> = [(10, 20), (50, 40), (120, 20)]
        .into_iter()
        .map(|(x, w)| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": w, "height": 10})).unwrap()["id"].clone())
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let lefts = |panel: &Panel| ids.iter().map(|id| left_edge(&panel.app(), id)).collect::<Vec<_>>();
    // The command and its `to` and `spacing` params (the app adds the active artboard).
    let sent = |app: &VectorcraftApp| {
        let (id, p) = app.session.journal.last().unwrap();
        (id.clone(), p["to"].clone(), p.get("spacing").cloned())
    };
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Left");
    assert_eq!(sent(&panel.app()), ("object.distribute".to_string(), json!("selection"), None), "no key object");
    assert_eq!(lefts(&panel), [10.0, 65.0, 120.0], "{}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("select.key", json!({"id": ids[1]})).unwrap();
    panel.click("Horizontal Distribute Left");
    assert_eq!(sent(&panel.app()), ("object.distribute".to_string(), json!("key"), Some(json!(0.0))));
    assert_eq!(lefts(&panel), [50.0; 3], "on the key's left edge: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().ui.align_spacing = 15.0;
    panel.click("Horizontal Distribute Left");
    assert_eq!(lefts(&panel), [35.0, 50.0, 65.0], "15 pt apart: {}", panel.app().ui.status);
}

/// #2143: with a key guide, the Distribute Objects and Distribute Spacing buttons send the
/// Distribute Spacing value too, and the objects are spaced from the guide, which stays put.
#[test]
fn the_distribute_buttons_send_the_spacing_with_a_key_guide() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let ids: Vec<Value> = [(10, 20), (50, 40), (120, 20)]
        .into_iter()
        .map(|(x, w)| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": w, "height": 10})).unwrap()["id"].clone())
        .collect();
    app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
    app.run("select.set", json!({"ids": ids})).unwrap();
    app.run("guide.select", json!({"indexes": [0], "toggle": true})).unwrap();
    app.run("select.key", json!({"guide": 0})).unwrap();
    let lefts = |panel: &Panel| ids.iter().map(|id| left_edge(&panel.app(), id)).collect::<Vec<_>>();
    let sent = |app: &VectorcraftApp| {
        let (id, p) = app.session.journal.last().unwrap();
        (id.clone(), p["to"].clone(), p.get("spacing").cloned())
    };
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Left");
    assert_eq!(sent(&panel.app()), ("object.distribute".to_string(), json!("key"), Some(json!(0.0))));
    assert_eq!(lefts(&panel), [100.0; 3], "on the guide: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().ui.align_spacing = 15.0;
    panel.click("Horizontal Distribute Left");
    assert_eq!(lefts(&panel), [70.0, 85.0, 115.0], "15 pt apart, outward from the guide: {}", panel.app().ui.status);
    assert_eq!(panel.app().session.active().unwrap().doc.ruler_guides()[0].pos, 100.0, "the guide stays put");
    // Horizontal Distribute Space with 15: the object before the guide ends 15 pt before it,
    // the one after it starts 15 pt after it.
    panel.click("Horizontal Distribute Space");
    assert_eq!(sent(&panel.app()), ("object.distributeSpacing".to_string(), json!("key"), Some(json!(15.0))));
    assert_eq!(lefts(&panel), [10.0, 45.0, 115.0], "{}", panel.app().ui.status);
    assert_eq!(panel.app().session.active().unwrap().doc.ruler_guides()[0].pos, 100.0, "the guide stays put");
}

/// Three vertical ruler guides selected without objects: Align Objects buttons are on, and
/// Horizontal Align Left puts every guide on the artboard's left edge (#3463).
#[test]
fn the_align_buttons_align_guides_selected_alone_to_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    for pos in [20, 50, 180] {
        app.run("guide.add", json!({"vertical": true, "pos": pos})).unwrap();
    }
    app.run("guide.select", json!({"indexes": [0, 1, 2]})).unwrap();
    app.ui.align_to = AlignTo::Artboard;
    let mut panel = Panel::new(app, show);
    assert!(panel.enabled("Horizontal Align Left"), "Horizontal Align Left is enabled");
    panel.click("Horizontal Align Left");
    let pos = |panel: &Panel| panel.app().session.active().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect::<Vec<_>>();
    assert_eq!(pos(&panel), [0.0, 0.0, 0.0], "{}", panel.app().ui.status);
}

/// Three vertical ruler guides selected without objects: the Distribute buttons are on, and
/// Horizontal Distribute Center puts the middle guide halfway between the other two, or with
/// Align to Artboard spaces them from its left edge to its right edge, as a public forum answer
/// describes for equal columns (https://community.adobe.com/questions-652/illustrator-equal-guides-822924).
#[test]
fn the_distribute_buttons_space_guides_selected_alone() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    for pos in [20, 50, 180] {
        app.run("guide.add", json!({"vertical": true, "pos": pos})).unwrap();
    }
    app.run("guide.select", json!({"indexes": [0, 1, 2]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Center");
    let pos = |panel: &Panel| panel.app().session.active().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect::<Vec<_>>();
    assert_eq!(pos(&panel), [20.0, 100.0, 180.0], "{}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(pos(&panel), [20.0, 50.0, 180.0], "one undo step");
    // With Align to Artboard, the outermost guides go to its edges: equal columns across it.
    panel.app().ui.align_to = AlignTo::Artboard;
    panel.click("Horizontal Distribute Center");
    assert_eq!(pos(&panel), [0.0, 100.0, 200.0], "{}", panel.app().ui.status);
}

/// Object → Align aligns as the align buttons do: it aligns one object to the active artboard
/// whatever Align To says, and with Align to Artboard chosen it aligns two objects to the active
/// artboard too.
#[test]
fn object_align_follows_align_to() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": 2})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    let bounds = |app: &VectorcraftApp, id: &Value| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap()
    };
    app.run("select.set", json!({"ids": [b]})).unwrap();
    object_align(&mut app, "Horizontal Align Left");
    assert_eq!(bounds(&app, &b).x0, 0.0, "one object, Align to Selection: the artboard's left edge");
    app.ui.align_to = AlignTo::Artboard;
    app.view_mut().unwrap().artboard = 1;
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    object_align(&mut app, "Horizontal Align Right");
    assert_eq!((bounds(&app, &a).x1, bounds(&app, &b).x1), (boards[1].x1, boards[1].x1), "the active artboard's right edge");
}

/// With anchor points of one path selected (Direct Selection), Align to Selection returns
/// `"selection"`: the points align to each other, so the lone path does not make it Artboard.
#[test]
fn align_to_selection_with_anchor_points_returns_selection() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap();
    app.ui.align_to = AlignTo::Artboard;
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    assert_eq!(app.run("align.toSelection", json!({})).unwrap(), json!({"alignTo": "selection"}));
    assert_eq!(app.ui.align_to, AlignTo::Selection);
    assert_eq!(align_to_checks(&app), [Some(true), Some(false), Some(false)]);
}

/// With the Artboard tool chosen and one object selected with no anchor points, Align to Selection
/// returns `"selection"`, the stored choice, not `"artboard"`.
#[test]
fn align_to_selection_with_one_object_and_the_artboard_tool_returns_selection() {
    let (mut app, back, _) = back_and_front();
    app.run("select.set", json!({"ids": [back]})).unwrap();
    app.ui.align_to = AlignTo::Artboard;
    app.select_tool("artboard");
    assert_eq!(app.run("align.toSelection", json!({})).unwrap(), json!({"alignTo": "selection"}));
    assert_eq!(app.ui.align_to, AlignTo::Selection);
    assert_eq!(align_to_checks(&app), [Some(true), Some(false), Some(false)]);
}

/// With a key anchor, Object → Align shows Align to Key Object checked under its menu name, and
/// the command keeps the key anchor → `{alignTo: "key"}`.
#[test]
fn align_to_key_object_with_a_key_anchor() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    app.run("select.key", json!({"id": id, "anchor": [0, 2]})).unwrap();
    assert_eq!(align_to_checks(&app), [Some(false), Some(true), Some(false)]);
    let key_item = crate::menus::menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("align.toKeyObject")).unwrap();
    assert_eq!((key_item.label.as_str(), key_item.enabled), ("Align to Key Object", true));
    assert_eq!(app.run("align.toKeyObject", json!({})).unwrap(), json!({"alignTo": "key"}));
    let key_anchor = app.session.active().unwrap().selection.key_anchor.map(|(k, a)| (k.0, a));
    assert_eq!(key_anchor, Some((id, (0, 2))), "the key anchor stays");
}

/// With anchor points selected, Object → Align sends its params unchanged: two anchor points of
/// one path align to their own bounds with Align to Selection and with Align to Artboard chosen.
#[test]
fn object_align_aligns_anchor_points_to_each_other() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap();
    let anchors = |app: &VectorcraftApp| -> Vec<(f64, f64)> {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        node.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
    };
    for to in [AlignTo::Selection, AlignTo::Artboard] {
        app.ui.align_to = to;
        app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        object_align(&mut app, "Horizontal Align Left");
        assert_eq!(anchors(&app), [(100.0, 40.0), (100.0, 60.0), (150.0, 160.0)], "{to:?}: {}", app.ui.status);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(anchors(&app)[1], (200.0, 60.0), "undone");
    }
}

/// #1636: with two anchor points of one path selected, the Align panel's buttons align the
/// points to each other, not to the artboard as they align a lone object, and Align To shows
/// the stored choice. With Align to Artboard chosen the points go to the artboard.
#[test]
fn anchor_points_of_one_path_align_to_each_other() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap()["id"].as_u64().unwrap();
    let xs = |panel: &Panel| -> Vec<f64> {
        let app = panel.app();
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        node.path_data().unwrap().anchors().map(|(_, _, a)| a.p.x).collect()
    };
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Align Left");
    assert_eq!(xs(&panel), [100.0, 100.0, 150.0], "to the points' left edge: {}", panel.app().ui.status);
    assert_eq!(align_to_checks(&panel.app()), [Some(true), Some(false), Some(false)], "the stored choice");
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.click("Align to Artboard");
    panel.click("Horizontal Align Left");
    assert_eq!(xs(&panel), [0.0, 0.0, 150.0], "to the artboard's left edge: {}", panel.app().ui.status);
}

/// #1636: the Distribute buttons work on the anchor points of one path (one object selected).
#[test]
fn distribute_buttons_space_the_anchor_points_of_one_path() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("path.create", json!({"d": "M10 10 L20 50 L100 30"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Center");
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    let xs: Vec<f64> = node.path_data().unwrap().anchors().map(|(_, _, a)| a.p.x).collect();
    assert_eq!(xs, [10.0, 55.0, 100.0], "{}", app.ui.status);
}

/// With the Artboard tool chosen, the Distribute Objects and Distribute Spacing buttons space the
/// selected artboards. With Align to Artboard they send the Distribute Spacing value and the
/// active artboard stays in place. They are off for one artboard.
#[test]
fn the_distribute_buttons_space_the_selected_artboards() {
    let app = selected_artboards();
    let mut panel = Panel::new(app, show);
    panel.click("Horizontal Distribute Left");
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (200.0, 40.0), (400.0, 10.0)], "{}", panel.app().ui.status);
    assert_eq!(last_sent(&panel.app()), ("artboard.distribute".to_string(), json!("selection"), None));
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.click("Horizontal Distribute Space");
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (220.0, 40.0), (400.0, 10.0)], "gaps of 120: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().ui.align_to = AlignTo::Artboard;
    panel.app().ui.align_spacing = 20.0;
    panel.click("Horizontal Distribute Space");
    assert_eq!(panel_corners(&panel), [(30.0, 0.0), (150.0, 40.0), (230.0, 10.0)], "gaps of 20: {}", panel.app().ui.status);
    assert_eq!(last_sent(&panel.app()), ("artboard.distributeSpacing".to_string(), json!("artboard"), Some(json!(20.0))));
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.click("Horizontal Distribute Left");
    assert_eq!(panel_corners(&panel), [(130.0, 0.0), (150.0, 40.0), (170.0, 10.0)], "left edges 20 apart: {}", panel.app().ui.status);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().session.set_tool_option("selected", &json!([1]));
    panel.frame();
    for name in ["Horizontal Distribute Left", "Horizontal Distribute Space"] {
        assert!(!panel.enabled(name), "one artboard: {name} is off");
    }
}

/// With Align to Selection chosen, two selected artboards are the ends of the distribution
/// already, so the Distribute buttons are off; with Align to Artboard and the active artboard
/// selected, the spacing places the second from it, and they are on.
#[test]
fn the_distribute_buttons_need_three_artboards_without_a_spacing() {
    let mut app = selected_artboards();
    // Making an artboard active selects it alone, so the selection is set after.
    crate::panels::artboards::select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([1, 2]));
    let mut panel = Panel::new(app, show);
    panel.frame();
    let on = |panel: &Panel| ["Horizontal Distribute Left", "Horizontal Distribute Space"].map(|name| panel.enabled(name));
    assert_eq!(on(&panel), [false, false], "Align to Selection: off for two artboards");
    panel.app().ui.align_to = AlignTo::Artboard;
    panel.frame();
    assert_eq!(on(&panel), [true, true], "Align to Artboard: on for two artboards");
    panel.app().ui.align_spacing = 20.0;
    panel.click("Horizontal Distribute Space");
    assert_eq!(panel_corners(&panel), [(0.0, 0.0), (150.0, 40.0), (230.0, 10.0)], "a gap of 20: {}", panel.app().ui.status);
}

/// A click on an outside-edge button aligns to the key object as the other align buttons do: the other object ends
/// up against it from outside.
#[test]
fn an_outside_edge_button_puts_the_object_against_the_key() {
    let (mut app, back, front) = back_and_front();
    app.run("select.key", json!({"id": front})).unwrap();
    app.run("prefs.set", json!({"key": "alignOutsideEdges", "value": true})).unwrap();
    let mut panel = Panel::new(app, show);
    let bounds = |app: &VectorcraftApp, id: &Value| {
        app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id.as_u64().unwrap())], false).unwrap()
    };
    let steps = panel.app().session.active().unwrap().history.undo.len();
    panel.click("Horizontal Align Outside Right");
    let app = panel.app();
    let (b, f) = (bounds(&app, &back), bounds(&app, &front));
    assert_eq!(b.x0, f.x1, "the back object's left edge on the key's right edge");
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
}

const PUSHES: [&str; 2] = ["Vertical Push Together", "Horizontal Push Together"];

/// The Push Together buttons and the spacing field they send appear in use only while the General preference is on,
/// in the Distribute Spacing row between its buttons and its value.
#[test]
fn the_push_together_buttons_show_with_the_preference() {
    let (app, _, _) = back_and_front();
    let mut panel = Panel::new(app, show);
    assert!(PUSHES.iter().all(|name| !panel.shows(name)), "off by default");
    assert!(!panel.enabled("Distribute Spacing"), "no key object: the value is not used");
    panel.app().run("prefs.set", json!({"key": "alignPushTogether", "value": true})).unwrap();
    panel.frame();
    assert!(PUSHES.iter().all(|name| panel.shows(name) && panel.enabled(name)), "on with the preference");
    assert!(panel.enabled("Distribute Spacing"), "the buttons send the value without a key object");
    let x = |name: &str| panel.rect(name).center().x;
    assert!(x("Horizontal Distribute Space") < x(PUSHES[0]) && x(PUSHES[0]) < x(PUSHES[1]) && x(PUSHES[1]) < x("Distribute Spacing"));
    panel.app().run("prefs.set", json!({"key": "alignPushTogether", "value": false})).unwrap();
    panel.frame();
    assert!(PUSHES.iter().all(|name| !panel.shows(name)) && !panel.enabled("Distribute Spacing"), "off again");
}

/// A click pushes the objects together along the button's axis and leaves the Distribute Spacing value between them.
#[test]
fn a_push_together_button_slides_the_objects_until_they_touch() {
    let (mut app, back, _) = back_and_front();
    let beside = app.run("shape.rectangle", json!({"x": 120, "y": 12, "width": 20, "height": 20})).unwrap()["id"].clone();
    let below = app.run("shape.rectangle", json!({"x": 10, "y": 90, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("prefs.set", json!({"key": "alignPushTogether", "value": true})).unwrap();
    app.ui.align_spacing = 6.0;
    let mut panel = Panel::new(app, show);
    let corner = |app: &VectorcraftApp, id: &Value| {
        let b = app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id.as_u64().unwrap())], false).unwrap();
        (b.x0, b.y0)
    };
    panel.app().run("select.set", json!({"ids": [beside, back]})).unwrap();
    panel.frame();
    panel.click("Horizontal Push Together");
    let moved = corner(&panel.app(), &beside);
    assert_eq!(moved, (26.0, 12.0), "6 past the back object's right edge: {}", panel.app().ui.status);
    panel.app().run("select.set", json!({"ids": [below, back]})).unwrap();
    panel.frame();
    panel.click("Vertical Push Together");
    let moved = corner(&panel.app(), &below);
    assert_eq!(moved, (10.0, 26.0), "6 below the back object's bottom edge: {}", panel.app().ui.status);
}

#[test]
fn the_between_locked_checkbox_distributes_only_the_selected_artboards() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
    for x in [32, 100, 172, 260] {
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    for i in [0, 2, 4] {
        app.run("artboard.setProps", json!({"index": i, "locked": true})).unwrap();
    }
    app.select_tool("artboard");
    crate::panels::artboards::select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([0, 1, 2, 3, 4]));
    let before = artboard_corners(&app);
    let mut panel = Panel::new(app, show);
    let checkbox = "Between Locked Artboards";
    assert!(panel.enabled(checkbox));
    assert!(!panel.app().ui.align_between_locked);
    panel.click("Horizontal Distribute Space");
    assert!(panel.app().session.journal.last().unwrap().1.get("betweenLocked").is_none(), "off does not opt in");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel_corners(&panel), before);
    panel.click(checkbox);
    assert!(panel.app().ui.align_between_locked);
    panel.click("Horizontal Distribute Space");
    let after = panel_corners(&panel);
    assert_eq!([after[0], after[2], after[4]], [before[0], before[2], before[4]], "anchors stay");
    assert_eq!(after[1].0, (after[0].0 + after[2].0) * 0.5, "first segment is spaced equally");
    assert_eq!(after[3].0, (after[2].0 + after[4].0) * 0.5, "second segment is spaced equally");
    assert_eq!(panel.app().session.journal.last().unwrap().1["betweenLocked"], true);
    panel.click("Align to Artboard");
    assert!(!panel.enabled(checkbox), "explicit spacing and Align to Artboard are incompatible");
    panel.click("Horizontal Distribute Space");
    assert_eq!(last_sent(&panel.app()), ("artboard.distributeSpacing".into(), json!("artboard"), Some(json!(0.0))));
    assert!(panel.app().session.journal.last().unwrap().1.get("betweenLocked").is_none());
    panel.app().select_tool("selection");
    panel.frame();
    assert!(!panel.shows(checkbox), "objects never use the artboard option");
}
