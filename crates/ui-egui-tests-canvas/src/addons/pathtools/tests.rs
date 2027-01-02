use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
use egui::Modifiers;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::ID;
use crate::addons::dialogs::tests as host;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::panel_harness::{Panel, Place, floated};
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/addons/pathtools/tests.rs");

/// An X typed for one anchor and not entered is dropped when another anchor is selected, here one with the same X.
#[test]
fn an_unfinished_anchor_position_does_not_reach_another_anchor() {
    use craft::ui::contract::Role;
    use egui::Key;
    let mut app = app();
    let anchors = json!([{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}]);
    let id = app.run("path.create", json!({"anchors": anchors, "closed": false})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, super::show);
    panel.click_role("X", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("select.anchors", json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    panel.frame();
    panel.type_text("30");
    panel.key(Key::Enter, Modifiers::NONE);
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    let x = node.path_data().unwrap().subpaths[0].anchors[2].p.x;
    assert!((x - 30.0).abs() < 1e-6, "the other anchor takes 30, not 20+30: {x}");
}

/// An X left blank after a typed number puts back each selected anchor, also the one whose X the field does not show, and
/// records no undo step.
#[test]
fn an_anchor_position_left_blank_puts_each_anchor_back() {
    use craft::ui::contract::Role;
    use egui::Key;
    let mut app = app();
    let anchors = json!([{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 160, "y": 110}]);
    let id = app.run("path.create", json!({"anchors": anchors, "closed": false})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
    let state = |panel: &Panel| {
        let app = panel.app();
        let st = app.session.active().unwrap();
        let path = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().path_data().unwrap();
        (path.subpaths[0].anchors.iter().map(|anchor| anchor.p.x).collect::<Vec<_>>(), st.history.undo.len())
    };
    let mut panel = Panel::new(app, super::show);
    let before = state(&panel);
    panel.click_role("X", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("30");
    assert_eq!(state(&panel).0, [10.0, 30.0, 30.0], "both take the typed X");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.key(Key::Backspace, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(state(&panel), before);
    assert_eq!(before.0, [10.0, 110.0, 160.0]);
}

/// In a wide panel as in a narrow one, every button is inside the panel, and the full-width buttons end at the edge the
/// fields above them end at. The buttons of the anchor edits are as wide as their labels.
#[test]
fn the_anchor_inspectors_buttons_end_at_the_panels_edge() {
    let mut panel = Panel::new(app_with_smooth_anchor(), super::show);
    for width in [PANEL_MIN_WIDTH, 2.0 * PANEL_MIN_WIDTH, 3.0 * PANEL_MIN_WIDTH] {
        panel.room(egui::vec2(width, 1600.0)).frame();
        panel.frame();
        let field = panel.rect("Angle: Outgoing handle");
        let (own_width, full_width) = (["Make Smooth", "Remove Points, Keep Shape"], ["Apply to Selected Anchors", "Set Corners…"]);
        for name in own_width.into_iter().chain(full_width) {
            let button = panel.rect(name);
            assert!(button.left() >= -0.5 && button.right() <= width + 0.5, "{name} is inside the {width} pt panel: {button:?}");
        }
        panel.assert_whole(&own_width, width);
        for name in full_width {
            let button = panel.rect(name);
            assert!((button.right() - field.right()).abs() <= 0.5, "{name} ends where the fields end at {width} pt: {button:?}, {field:?}");
        }
    }
}

/// In German at the narrowest panel width, each Close Path button shows its whole label: a button the line has no
/// room for goes to the next line instead of being cut short.
#[test]
fn the_close_path_buttons_keep_their_labels_in_a_narrow_panel_in_german() {
    let names = ["Keep Handles", "Straight", "Smooth"];
    let wide = floated(app_with_smooth_anchor(), ID, "de", Place::Floating(600.0), &names);
    let cut = floated(app_with_smooth_anchor(), ID, "de", Place::Floating(PANEL_MIN_WIDTH), &names).cut_off(&wide, &names);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

/// Shift and Alt show and hide the normals of the curve under a resting pointer as they are pressed and let go, with the
/// older setting for them off, and a lone Alt leaves the menu bar without the keys on Windows.
#[test]
fn shift_and_alt_show_the_normals_under_a_resting_pointer() {
    use egui::Event::ModifiersChanged;
    let mut app = app();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 200, "height": 200})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.alt_selects_menu_bar = true;
    app.session.prefs.measure_curve_normals = false;
    app.session.prefs.measure_curve_normal_divisions = 4;
    app.select_tool("measureInspect");
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Windows);
    let mut time = 0.0;
    // A second apart, so the view has come to rest before each frame reads what is under the pointer.
    let mut frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        time += 1.0;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let raw = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw);
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    let on_curve = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let at = app.canvas_view().unwrap().affine() * craft_geom::Point::new(150.0 + on_curve, 150.0 - on_curve);
    frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(at.x as f32, at.y as f32))]);
    frame(&mut app, vec![]);
    assert_eq!(lines(&mut app), 0, "no key held");
    for (held, normals) in [(Modifiers::SHIFT, 5), (Modifiers::ALT, 1), (Modifiers::SHIFT | Modifiers::ALT, 6)] {
        frame(&mut app, vec![ModifiersChanged(held)]);
        assert_eq!(lines(&mut app), normals, "{held:?} pressed");
        frame(&mut app, vec![ModifiersChanged(Modifiers::NONE)]);
        assert_eq!(lines(&mut app), 0, "{held:?} let go");
    }
    frame(&mut app, vec![]);
    assert!(!craft::ui::menu::bar::is_focused(&ctx), "the canvas keeps the keys after a lone Alt");
}

/// The Tangent Circle tool's options dialog shows the preview and snapping options, OK sets them,
/// and a value the tool refuses sets none of them and keeps the dialog open.
#[test]
fn the_tangent_circle_options_set_the_preview_and_snapping() {
    let mut app = app_with_window();
    let ctx = host::ctx(&app);
    let ok = |app: &mut VectorcraftApp, set: &[(&str, FieldValue)]| {
        held(app, |d| {
            let d = d.expect("the held dialog");
            for (key, value) in set {
                d.set_field(*key, value.clone());
            }
        });
        app.dialogs().expect("the window's dialogs").with(|h| h.confirm::<HostedParamDialog>(&ctx));
        crate::dialogs::host::pump(app, &ctx);
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
    };
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    let shown = held(&app, |d| {
        let f = d.expect("the held dialog").fields();
        (f.bool("center"), f.bool("radii"), f.text("color").map(str::to_owned), f.number("snapTolerance"), f.bool("snapWithoutGuides"))
    });
    assert_eq!(shown, (Some(true), Some(true), Some("red".to_owned()), Some(3.0), Some(true)));
    ok(
        &mut app,
        &[
            ("center", FieldValue::Bool(false)),
            ("radii", FieldValue::Bool(false)),
            ("color", FieldValue::Text("magenta".into())),
            ("snapTolerance", FieldValue::Number(9.0)),
            ("snapWithoutGuides", FieldValue::Bool(false)),
        ],
    );
    assert!(held(&app, |d| d.is_none()), "OK closes the dialog");
    let o = app.session.tool_options_of("tangentCircle");
    assert_eq!((&o["center"], &o["radii"], &o["color"], &o["snapWithoutGuides"]), (&json!(false), &json!(false), &json!("magenta"), &json!(false)));
    assert_eq!(o["snapTolerance"].as_f64(), Some(9.0));
    // A negative tolerance is refused: nothing changes and the dialog stays open.
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    ok(&mut app, &[("center", FieldValue::Bool(true)), ("snapTolerance", FieldValue::Number(-2.0))]);
    assert!(held(&app, |d| d.is_some()), "a refusal keeps the dialog open");
    let o = app.session.tool_options_of("tangentCircle");
    assert_eq!((&o["center"], o["snapTolerance"].as_f64()), (&json!(false), Some(9.0)));
}

/// The panel's W and H use the shared reference index in the box's stored orientation,
/// including for shapes created with a rotated outline.
#[test]
fn the_parametric_shape_panels_size_fields_keep_the_shared_reference_point() {
    for (refi, rotation) in [(0usize, 0.0), (8, 0.0), (2, 30.0), (0, 180.0)] {
        let mut app = app();
        let params = json!({"kind": "rectangle", "center": [150, 150], "width": 100, "height": 60, "rotation": rotation});
        let id = vectorcraft_doc::NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
        let shape =
            |app: &VectorcraftApp| vectorcraft_tools::addons::parametric_shape::read(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
        app.ui.transform_panel.reference_point = refi;
        let (before, was) = (shape(&app), app.selection_box().unwrap().reference_point(refi));
        let mut panel = Panel::new(app, super::shape::show);
        panel.type_into("W", "160");
        panel.type_into("H", "20");
        let mut app = panel.app();
        let after = shape(&app);
        assert!(after.width > before.width && after.height < before.height, "reference {refi}: W and H took {after:?}");
        let moved = app.selection_box().unwrap().reference_point(refi).distance(was);
        assert!(moved < 1e-6, "reference {refi}, rotation {rotation}: the reference point moved {moved} pt");
    }
    // With an anchor direct-selected the locator shows the anchors' box, so W keeps the shape's center.
    let mut app = app();
    let params = json!({"kind": "rectangle", "center": [150, 150], "width": 100, "height": 60});
    let id = vectorcraft_doc::NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
    app.session
        .select(|_, sel| {
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    app.ui.transform_panel.reference_point = 0;
    let mut panel = Panel::new(app, super::shape::show);
    panel.type_into("W", "160");
    let app = panel.app();
    let after = vectorcraft_tools::addons::parametric_shape::read(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
    assert!((after.width - 160.0).abs() < 1e-6 && after.center.distance(craft_geom::Point::new(150.0, 150.0)) < 1e-6, "{after:?}");
}

/// The Corner Tool and Shared Edge Merge Tool items leave a floating Anchor Inspector showing
/// instead of closing it, and in Presentation Mode they choose the tool without failing.
#[test]
fn the_tool_items_keep_a_floating_anchor_inspector_showing() {
    let mut app = app();
    app.run("window.panel.float", json!({ "panel": ID })).unwrap();
    assert!(crate::panel_docking::visible(&app, ID));
    for command in [super::corner::COMMAND, super::shared_edge::COMMAND] {
        app.run(command, json!({})).unwrap();
        assert!(crate::panel_docking::visible(&app, ID), "{command} leaves the panel showing");
    }
    app.ui.screen_mode = 3;
    app.run(super::corner::COMMAND, json!({})).unwrap();
    assert_eq!(app.session.tool_id(), "cornerTool");
    app.ui.screen_mode = 0;
    assert!(crate::panel_docking::visible(&app, ID), "the panel shows when Presentation Mode ends");
}

/// A double-click on the Corner, Shared Edge Merge, Parametric Shape or Smart Pen tool
/// (`tool.options`) shows the panel that holds the tool's options.
#[test]
fn the_tools_with_panel_options_show_their_panel() {
    for (tool, panel) in [("cornerTool", ID), ("sharedEdge", ID), ("parametricShape", super::shape::ID), ("smartPen", crate::addons::pen::ID)] {
        let mut app = app();
        assert!(!crate::panel_docking::visible(&app, panel), "{panel} starts hidden");
        app.run("tool.options", json!({ "tool": tool })).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(crate::panel_docking::visible(&app, panel), "{tool} shows {panel}");
    }
    let err = app().run("tool.options", json!({"tool": "slideAnchor"})).unwrap_err();
    assert_eq!(err, "the slideAnchor tool has no options");
}

/// Common Tangents… on a point and an ellipse: every Tangents choice previews the same two lines
/// from the point, OK keeps them as one step, and a point inside the ellipse changes nothing and
/// says why.
#[test]
fn common_tangents_on_a_point_gives_the_same_lines_for_every_choice() {
    let mut app = app_with_window();
    let oval = app.run("shape.ellipse", json!({"x": 180.0, "y": 120.0, "width": 80.0, "height": 60.0})).unwrap()["id"].as_u64().unwrap();
    let point =
        |app: &mut VectorcraftApp, x: f64, y: f64| app.run("path.create", json!({"anchors": [{"x": x, "y": y}]})).unwrap()["id"].as_u64().unwrap();
    let dot = point(&mut app, 40.0, 150.0);
    app.run("select.set", json!({"ids": [oval, dot]})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node_count();
    // The end points of every two-anchor path in the document, rounded and sorted.
    let lines = |app: &VectorcraftApp| {
        let mut ends = Vec::new();
        app.session.doc().unwrap().doc.walk(|node| {
            if let Some(path) = node.path_data() {
                for sub in &path.subpaths {
                    if sub.anchors.len() == 2 {
                        let mut pair: Vec<(i64, i64)> =
                            sub.anchors.iter().map(|a| ((a.p.x * 1e6).round() as i64, (a.p.y * 1e6).round() as i64)).collect();
                        pair.sort();
                        ends.push(pair);
                    }
                }
            }
        });
        ends.sort();
        ends
    };
    let (start, n, nodes) = (app.session.doc().unwrap().doc.clone(), steps(&app), count(&app));
    let open = |app: &mut VectorcraftApp| {
        host::open_item(app, "Path Precision Tools", "Common Tangents…");
        host::dialog_id(app)
    };

    // Each choice previews the same two lines, and OK with that choice keeps them as one step;
    // undo puts the document back as it was.
    let mut first: Option<Vec<Vec<(i64, i64)>>> = None;
    for (_, kind) in super::TANGENT_KINDS {
        let id = open(&mut app);
        host::set(&app, id, "preview", json!(true));
        host::set(&app, id, "tangents", json!(kind));
        host::frame(&mut app);
        assert_eq!(count(&app), nodes + 2, "{kind}: the two lines from the point");
        let previewed = lines(&app);
        assert_eq!(previewed.len(), 2, "{kind}");
        let first = first.get_or_insert_with(|| previewed.clone());
        assert_eq!(&previewed, first, "{kind}: the same lines as the first choice");
        assert!(host::confirm(&app, id), "{kind}: OK is enabled");
        host::frame(&mut app);
        assert_eq!((steps(&app), count(&app)), (n + 1, nodes + 2), "{kind}: one undo step");
        assert_eq!(&lines(&app), first, "{kind}: OK keeps the previewed lines");
        app.run("edit.undo", json!({})).unwrap();
        app.run("select.set", json!({"ids": [oval, dot]})).unwrap();
        assert_eq!((steps(&app), count(&app)), (n, nodes), "{kind}: undone");
        assert_eq!(app.session.doc().unwrap().doc, start, "{kind}: undo restores the document");
    }
    let first = first.unwrap();

    // Switching the choice while the preview is on keeps the same two lines on the canvas.
    let id = open(&mut app);
    host::set(&app, id, "preview", json!(true));
    host::frame(&mut app);
    for (_, kind) in super::TANGENT_KINDS.iter().rev() {
        host::set(&app, id, "tangents", json!(kind));
        host::frame(&mut app);
        assert_eq!(count(&app), nodes + 2, "{kind}: switched in place");
        assert_eq!(lines(&app), first, "{kind}: the same lines after the switch");
    }
    host::cancel(&app, id);
    host::frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, start, "Cancel takes the preview away");
    assert_eq!(steps(&app), n, "and adds no undo step");

    // A point inside the ellipse: nothing changes, and a message says why.
    let inside = point(&mut app, 220.0, 150.0);
    app.run("select.set", json!({"ids": [oval, inside]})).unwrap();
    let (n, nodes) = (steps(&app), count(&app));
    let id = open(&mut app);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!((steps(&app), count(&app)), (n, nodes));
    assert!(app.ui.status.contains("The point lies inside the path"), "{}", app.ui.status);
}

/// Measure Closest Distance's menu item, with two paths selected, chooses the Measure & Inspect
/// tool showing the gap between them, without a dialog or an undo step.
#[test]
fn measure_closest_distance_shows_the_gap_in_measure_and_inspect() {
    let mut app = app_with_window();
    let find = |app: &VectorcraftApp| {
        let entries = menus::menu_entries(app);
        entries
            .into_iter()
            .find(|e| e.path == ["Object", "Plug-ins", "Path Precision Tools"] && e.label == "Measure Closest Distance")
            .expect("Measure Closest Distance")
    };
    let item = find(&app);
    assert_eq!((item.command.as_deref(), &item.params), (Some(super::CLOSEST_DISTANCE), &json!({})));
    assert!(!item.enabled, "with nothing selected");
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 10, "y": 85, "width": 20, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let steps = app.session.doc().unwrap().history.undo.len();
    let item = find(&app);
    assert!(item.enabled);
    let (cmd, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &cmd, p);
    assert!(held(&app, |d| d.is_none()), "no dialog opens");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "no undo step");
    assert_eq!(app.session.tool_id(), vectorcraft_tools::addons::measure_inspect::ID);
    let shown = app.session.tool_options();
    assert!((shown["distance"].as_f64().unwrap() - 25.0).abs() < 1e-9 && (shown["y"].as_f64().unwrap() - 85.0).abs() < 1e-9, "{shown}");
    let length = app.session.general_unit().readout(25.0);
    assert!(app.ui.status.contains(&length), "the status bar gives the gap: {}", app.ui.status);
}

#[test]
fn add_inscribed_circle_draws_its_circles_without_a_dialog() {
    let mut app = app_with_window();
    let find = |app: &VectorcraftApp| {
        let entries = menus::menu_entries(app);
        entries
            .into_iter()
            .find(|e| e.path == ["Object", "Plug-ins", "Path Precision Tools"] && e.label == "Add Inscribed Circle")
            .expect("Add Inscribed Circle")
    };
    let item = find(&app);
    assert_eq!((item.command.as_deref(), &item.params), (Some(super::INSCRIBED_CIRCLE), &json!({})));
    assert!(!item.enabled, "with nothing selected");
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 20, "width": 20, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let (steps, nodes) = (app.session.doc().unwrap().history.undo.len(), app.session.doc().unwrap().doc.node_count());
    let item = find(&app);
    assert!(item.enabled);
    let (cmd, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &cmd, p);
    assert!(held(&app, |d| d.is_none()), "no dialog opens");
    let st = app.session.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.doc.node_count()), (steps + 1, nodes + 2), "a circle in each rectangle, one undo step");
    let made = &st.selection.objects;
    assert_eq!(made.len(), 2, "the two circles are selected: {made:?}");
    for (id, inside) in made.iter().zip([[10.0, 20.0, 40.0, 60.0], [100.0, 20.0, 120.0, 60.0]]) {
        assert!(id.0 != a && id.0 != b, "{id:?} is a new object");
        let live = match &st.doc.node(*id).unwrap().kind {
            vectorcraft_doc::NodeKind::Path { live, .. } => live.as_deref(),
            _ => None,
        };
        assert!(matches!(live, Some(vectorcraft_doc::LiveShape::Ellipse { w, h, .. }) if w == h), "{id:?} is a live circle");
        let r = st.doc.bounds_of(&[*id], false).unwrap();
        assert!(r.x0 >= inside[0] && r.y0 >= inside[1] && r.x1 <= inside[2] && r.y1 <= inside[3], "{r:?} inside {inside:?}");
    }
}
