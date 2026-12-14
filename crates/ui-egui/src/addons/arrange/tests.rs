use craft::ui::contract::Role;
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use super::ZOOM;
use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel as Harness;
use crate::{VectorcraftApp, menus};

/// An app with a window, where its dialogs open, and two rectangles without a stroke, both selected.
fn app() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    let mut rect = |x, y, w, h| NodeId(app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap());
    let (a, b) = (rect(0, 0, 20, 10), rect(100, 100, 40, 40));
    app.run("select.all", json!({})).unwrap();
    (app, a, b)
}

fn bounds(app: &VectorcraftApp, id: NodeId) -> craft_geom::Rect {
    app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// Click the Arrange Tools item `label`.
fn click(app: &mut VectorcraftApp, label: &str) {
    let entries = menus::menu_entries(app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", "Arrange Tools"] && e.label == label).expect(label);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(app, &id, p);
}

/// Replace a numeric field's text and commit by moving focus, without confirming the dialog.
fn type_number(panel: &mut Harness, label: &str, text: &str) {
    panel.click(label);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
}

#[test]
fn real_grid_edits_reach_the_preview_and_confirmed_geometry() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Arrange in Grid…");
    type_number(&mut panel, "Columns", "1");
    type_number(&mut panel, "V Spacing", "7");
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.int("columns")), Some(1));
    let preview = {
        let app = panel.app();
        (bounds(&app, a), bounds(&app, b))
    };
    assert!((preview.0.center().x - preview.1.center().x).abs() < 1e-6);
    assert!((preview.1.y0 - preview.0.y1 - 7.0).abs() < 1e-6);
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert_eq!((bounds(&app, a), bounds(&app, b)), preview);
    assert!(!app.any_dialog_open());
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn real_offset_edits_reach_the_preview_and_ok_applies_them_as_one_step() {
    let (app, a, b) = app();
    let n = steps(&app);
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Offset Objects…");
    type_number(&mut panel, "Gap", "3");
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.number("gap")), Some(3.0));
    {
        // From the back: a stays and b starts 3 past its right edge, keeping its y.
        let app = panel.app();
        assert_eq!((bounds(&app, a).x0, bounds(&app, a).y0), (0.0, 0.0));
        assert_eq!((bounds(&app, b).x0, bounds(&app, b).y0), (23.0, 100.0));
    }
    panel.focus("Reverse Order");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    let preview = {
        // Reversed: b stays and a starts 3 past b's right edge, keeping its y.
        let app = panel.app();
        assert_eq!((bounds(&app, b).x0, bounds(&app, b).y0), (100.0, 100.0));
        assert_eq!((bounds(&app, a).x0, bounds(&app, a).y0), (143.0, 0.0));
        (bounds(&app, a), bounds(&app, b))
    };
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert_eq!((bounds(&app, a), bounds(&app, b)), preview);
    assert_eq!(steps(&app), n + 1, "one undo step");
    assert!(!app.any_dialog_open());
}

#[test]
fn real_offset_cancel_puts_the_objects_back() {
    let (app, a, b) = app();
    let n = steps(&app);
    let before = (bounds(&app, a), bounds(&app, b));
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Offset Objects…");
    type_number(&mut panel, "Gap", "50");
    assert_eq!(bounds(&panel.app(), b).x0, 70.0, "the preview moves b");
    panel.click("Cancel");
    panel.frame();
    let app = panel.app();
    assert_eq!((bounds(&app, a), bounds(&app, b)), before);
    assert_eq!(steps(&app), n);
    assert!(!app.any_dialog_open());
}

#[test]
fn real_size_keyboard_edits_keep_unticked_sides_unchanged() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Set Size of Each…");
    panel.frame();
    panel.focus("Height");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    // Width's number follows its checkbox in keyboard order; the number has no separate caption.
    panel.focus("Width");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("30");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| (f.number("width"), f.bool("heightOn"))), (Some(30.0), Some(false)));
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    let (first, second) = (bounds(&app, a), bounds(&app, b));
    assert_eq!((first.width(), first.height()), (30.0, 10.0));
    assert_eq!((second.width(), second.height()), (30.0, 40.0));
}

#[test]
fn real_opacity_edits_drive_validation_confirmation_and_cancel() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Randomize Opacity…");
    type_number(&mut panel, "Minimum", "80");
    type_number(&mut panel, "Maximum", "20");
    assert!(!panel.enabled("OK"), "a minimum above the maximum disables confirmation");
    type_number(&mut panel, "Maximum", "80");
    assert!(panel.enabled("OK"));
    panel.click("OK");
    panel.frame();
    let opacity = |panel: &Harness, id| panel.app().session.doc().unwrap().doc.node(id).unwrap().opacity;
    assert!((opacity(&panel, a) - 0.8).abs() < 1e-6 && (opacity(&panel, b) - 0.8).abs() < 1e-6);
    click(&mut panel.app(), "Randomize Opacity…");
    type_number(&mut panel, "Minimum", "25");
    type_number(&mut panel, "Maximum", "25");
    assert!((opacity(&panel, a) - 0.25).abs() < 1e-6);
    panel.click("Cancel");
    panel.frame();
    assert!((opacity(&panel, a) - 0.8).abs() < 1e-6 && (opacity(&panel, b) - 0.8).abs() < 1e-6);
}

/// The bounds of the guide paths on the top-level layer Artboard Guides, from the back.
fn artboard_guides(app: &VectorcraftApp) -> Vec<craft_geom::Rect> {
    let d = &app.session.doc().unwrap().doc;
    let layer = d.layers.iter().find(|l| l.name.as_deref() == Some("Artboard Guides"));
    let guides = layer.and_then(|l| l.children()).into_iter().flatten();
    guides.filter(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { guide: true, .. })).map(|n| n.geometric_bounds().unwrap()).collect()
}

#[test]
fn real_artboard_guide_edits_reach_the_preview_and_ok_adds_one_undo_step() {
    for cancel in [true, false] {
        let (app, _, _) = app();
        let board = app.session.doc().unwrap().doc.artboards[0].rect;
        let (original, undo) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
        let mut panel = Harness::new(app, crate::tests::picks::dialogs);
        click(&mut panel.app(), "Add Artboard Guides…");
        panel.frame();
        type_number(&mut panel, "Offset", "-12");
        let id = host::dialog_id(&panel.app());
        assert_eq!(host::read(&panel.app(), id, |f| f.number("offset")), Some(-12.0));
        assert_eq!(artboard_guides(&panel.app()), vec![board.inflate(-12.0, -12.0)], "the preview insets the active artboard");
        panel.click_role("Preview", craft::ui::contract::Role::CHECK_BOX);
        panel.frame();
        assert!(artboard_guides(&panel.app()).is_empty(), "no guide with Preview off");
        panel.click_role("Preview", craft::ui::contract::Role::CHECK_BOX);
        panel.frame();
        assert_eq!(artboard_guides(&panel.app()), vec![board.inflate(-12.0, -12.0)]);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo, "a preview makes no step");
        panel.click(if cancel { "Cancel" } else { "OK" });
        panel.frame();
        let app = panel.app();
        assert!(!app.any_dialog_open());
        let state = app.session.doc().unwrap();
        if cancel {
            assert!(*state.doc == *original, "Cancel leaves the document as it was");
            assert_eq!(state.history.undo.len(), undo);
        } else {
            assert_eq!(artboard_guides(&app), vec![board.inflate(-12.0, -12.0)]);
            assert_eq!(state.history.undo.len(), undo + 1, "OK adds the guide as one undo step");
        }
    }
}

#[test]
fn add_artboard_guides_puts_one_around_every_artboard_and_refuses_too_large_an_inset() {
    let (mut app, _, _) = app();
    app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
    let boards: Vec<_> = app.session.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    click(&mut app, "Add Artboard Guides…");
    let id = host::dialog_id(&app);
    assert_eq!(host::read(&app, id, |f| (f.number("offset"), f.text("scope").map(str::to_owned))), (Some(0.0), Some("active".to_owned())));
    host::set(&app, id, "offset", json!(18));
    host::set(&app, id, "scope", json!("all"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(artboard_guides(&app), boards.iter().map(|b| b.inflate(18.0, 18.0)).collect::<Vec<_>>());
    // The second artboard is 100 pt tall: an inset of 50 leaves it nothing, so OK adds nothing.
    let (before, undo) = (app.session.doc().unwrap().doc.clone(), app.session.doc().unwrap().history.undo.len());
    click(&mut app, "Add Artboard Guides…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "offset", json!(-50));
    host::set(&app, id, "scope", json!("all"));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(*app.session.doc().unwrap().doc == *before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn add_artboard_guides_does_not_open_without_artboards() {
    let (mut app, _, _) = app();
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards.clear();
    let opened = crate::addons::dialogs::open_from_menu(&mut app, "addon.arrange.artboardGuides");
    assert!(matches!(opened, Some(Err(_))), "{opened:?}");
    assert!(!app.any_dialog_open());
}

#[test]
fn add_artboard_guides_keeps_the_opening_artboard_after_reordering() {
    for preview in [false, true] {
        let (mut app, _, _) = app();
        app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
        app.view_mut().unwrap().artboard = 0;
        let board = app.session.doc().unwrap().doc.artboards[0].rect;
        click(&mut app, "Add Artboard Guides…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "preview", json!(preview));
        if preview {
            host::frame(&mut app);
            app.session.cancel_interaction().unwrap();
        }
        app.run("artboard.reorder", json!({"index": 0, "to": 1})).unwrap();
        let n = steps(&app);
        if preview {
            host::frame(&mut app);
            assert_eq!(artboard_guides(&app), vec![board]);
            assert_eq!(steps(&app), n);
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert_eq!(artboard_guides(&app), vec![board]);
        assert_eq!(steps(&app), n + 1);
    }
}

#[test]
fn add_artboard_guides_does_not_replace_a_deleted_artboard_with_its_neighbor() {
    for preview in [false, true] {
        let (mut app, _, _) = app();
        app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
        app.view_mut().unwrap().artboard = 0;
        click(&mut app, "Add Artboard Guides…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "preview", json!(preview));
        if preview {
            host::frame(&mut app);
            app.session.cancel_interaction().unwrap();
        }
        app.run("artboard.delete", json!({"index": 0})).unwrap();
        let (before, n) = (app.session.doc().unwrap().doc.clone(), steps(&app));
        if preview {
            host::frame(&mut app);
            assert!(artboard_guides(&app).is_empty());
            assert_eq!(steps(&app), n);
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert!(artboard_guides(&app).is_empty());
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert_eq!(steps(&app), n);
        assert_eq!(app.ui.status, "The artboard no longer exists.");
    }
}

#[test]
fn add_artboard_guides_preview_keeps_an_artboard_deleted_while_it_shows() {
    let (mut app, _, _) = app();
    app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
    app.view_mut().unwrap().artboard = 0;
    click(&mut app, "Add Artboard Guides…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "preview", json!(true));
    host::frame(&mut app);
    assert_eq!(artboard_guides(&app).len(), 1);
    app.run("artboard.delete", json!({"index": 0})).unwrap();
    assert!(artboard_guides(&app).is_empty(), "the remaining artboard gets no guide");
    host::frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 1);
    assert!(artboard_guides(&app).is_empty());
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 1);
    assert!(artboard_guides(&app).is_empty());
    assert_eq!(app.ui.status, "The artboard no longer exists.");
}

#[test]
fn all_artboards_recovers_from_the_deleted_opening_artboard() {
    for (preview, newer_status) in [
        (false, None),
        (true, None),
        (false, Some("Another operation finished.")),
        (true, Some("Another operation finished.")),
        (true, Some("The artboard no longer exists.")),
    ] {
        let (mut app, _, _) = app();
        app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
        app.view_mut().unwrap().artboard = 0;
        click(&mut app, "Add Artboard Guides…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "preview", json!(preview));
        host::frame(&mut app);
        app.run("artboard.delete", json!({"index": 0})).unwrap();
        host::frame(&mut app);
        assert_eq!(app.ui.status, "The artboard no longer exists.");
        assert!(artboard_guides(&app).is_empty());
        let remaining = app.session.doc().unwrap().doc.artboards[0].rect;
        let undo = steps(&app);

        host::set(&app, id, "scope", json!("all"));
        if let Some(status) = newer_status {
            app.status(status);
        }
        host::frame(&mut app);
        assert_eq!(app.ui.status, newer_status.unwrap_or_default());
        assert_eq!(artboard_guides(&app), if preview { vec![remaining] } else { vec![] });
        assert_eq!(steps(&app), undo);
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert_eq!(artboard_guides(&app), vec![remaining]);
        assert_eq!(steps(&app), undo + 1);
        assert_eq!(app.ui.status, newer_status.unwrap_or_default());
    }
}

#[test]
fn confirming_all_artboards_recovers_without_a_preview_frame() {
    for newer_status in [None, Some("Another operation finished."), Some("The artboard no longer exists.")] {
        let (mut app, _, _) = app();
        app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
        app.view_mut().unwrap().artboard = 0;
        click(&mut app, "Add Artboard Guides…");
        let id = host::dialog_id(&app);
        host::set(&app, id, "preview", json!(false));
        app.run("artboard.delete", json!({"index": 0})).unwrap();
        host::frame(&mut app);
        assert_eq!(app.ui.status, "The artboard no longer exists.");
        assert!(artboard_guides(&app).is_empty());
        let remaining = app.session.doc().unwrap().doc.artboards[0].rect;
        let undo = steps(&app);

        host::set(&app, id, "scope", json!("all"));
        if let Some(status) = newer_status {
            app.status(status);
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert_eq!(app.ui.status, newer_status.unwrap_or_default());
        assert_eq!(artboard_guides(&app), vec![remaining]);
        assert_eq!(steps(&app), undo + 1);
    }
}

#[test]
fn confirming_recovered_artboard_guides_reports_command_failure() {
    let (mut app, _, _) = app();
    app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
    app.view_mut().unwrap().artboard = 0;
    click(&mut app, "Add Artboard Guides…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "preview", json!(false));
    app.run("artboard.delete", json!({"index": 0})).unwrap();
    host::frame(&mut app);
    assert_eq!(app.ui.status, "The artboard no longer exists.");
    let before = app.session.doc().unwrap().doc.clone();
    let undo = steps(&app);

    host::set(&app, id, "scope", json!("all"));
    host::set(&app, id, "offset", json!(-50));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.ui.status.is_empty());
    assert_ne!(app.ui.status, "The artboard no longer exists.");
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(steps(&app), undo);
}

#[test]
fn artboard_guides_menu_dialog_is_available_without_a_selection() {
    let (mut app, _, _) = app();
    app.run("select.none", json!({})).unwrap();
    assert!(menus::enabled(&app, "ui.menuDialog"));
    let guides = json!({"command": "addon.arrange.artboardGuides"});
    assert_eq!(menus::shown_state(&app, "ui.menuDialog", &guides).map(|s| s.0), Some(true));
    let transform = json!({"command": "object.move"});
    assert_eq!(menus::shown_state(&app, "ui.menuDialog", &transform).map(|s| s.0), Some(false));
    let grid = json!({"command": "addon.arrange.grid"});
    assert_eq!(menus::shown_state(&app, "ui.menuDialog", &grid).map(|s| s.0), Some(false));
    app.run("select.all", json!({})).unwrap();
    assert_eq!(menus::shown_state(&app, "ui.menuDialog", &transform).map(|s| s.0), Some(true));
    assert_eq!(menus::shown_state(&app, "ui.menuDialog", &grid).map(|s| s.0), Some(true));
    app.run("select.none", json!({})).unwrap();
    app.run("ui.menuDialog", guides).unwrap();
    let id = host::dialog_id(&app);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(artboard_guides(&app), vec![app.session.doc().unwrap().doc.artboards[0].rect]);
}

#[test]
fn add_artboard_guides_uses_the_artboard_the_view_shows() {
    let (mut app, _, _) = app();
    app.run("artboard.new", json!({"x": 600, "y": 0, "width": 200, "height": 100})).unwrap();
    let second = app.session.doc().unwrap().doc.artboards[1].rect;
    // The view moves to the second artboard without a command that tells the document, which
    // still names the first.
    app.view_mut().unwrap().artboard = 1;
    let first = app.session.doc().unwrap().doc.artboards[0].id;
    app.session.active_mut().unwrap().active_artboard = Some(first);
    click(&mut app, "Add Artboard Guides…");
    let id = host::dialog_id(&app);
    host::set(&app, id, "offset", json!(6));
    host::frame(&mut app);
    assert_eq!(artboard_guides(&app), vec![second.inflate(6.0, 6.0)], "the preview");
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!(artboard_guides(&app), vec![second.inflate(6.0, 6.0)], "OK");
}

/// The objects of the first layer, from the back.
fn stacking(panel: &Harness) -> Vec<NodeId> {
    panel.app().session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

/// [`app`] with a third rectangle, c, in b's row and a's column; all three selected.
fn rows_app() -> (VectorcraftApp, NodeId, NodeId, NodeId) {
    let (mut app, a, b) = app();
    let c = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.all", json!({})).unwrap();
    (app, a, b, c)
}

fn parent(panel: &Harness, id: NodeId) -> Option<NodeId> {
    panel.app().session.doc().unwrap().doc.parent_of(id)
}

#[test]
fn real_group_by_row_keyboard_choice_reaches_the_preview_and_ok_groups_as_one_step() {
    let (app, a, b, c) = rows_app();
    let n = steps(&app);
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Group by Row…");
    panel.frame();
    let layer = panel.app().session.doc().unwrap().doc.layers[0].id;
    // Rows: b and c share one, a is alone in its own.
    assert_eq!(parent(&panel, b), parent(&panel, c), "the preview groups b's row");
    assert_ne!(parent(&panel, b), Some(layer));
    assert_eq!(parent(&panel, a), Some(layer));
    panel.click_role("Group By", Role::COMBO_BOX);
    panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.text("direction").map(str::to_owned)), Some("column".to_owned()));
    // Columns: a and c share one, b is alone in its own.
    assert_eq!(parent(&panel, a), parent(&panel, c), "the preview follows the keyboard choice");
    assert_ne!(parent(&panel, a), Some(layer));
    assert_eq!(parent(&panel, b), Some(layer));
    panel.click("OK");
    panel.frame();
    let group = parent(&panel, a).unwrap();
    assert_eq!(stacking(&panel), vec![b, group], "the group takes c's place, in front of b");
    assert_eq!(parent(&panel, c), Some(group));
    assert_eq!(steps(&panel.app()), n + 1, "one undo step");
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn real_group_by_row_cancel_leaves_the_objects_ungrouped() {
    let (app, a, b, c) = rows_app();
    let n = steps(&app);
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Group by Row…");
    panel.frame();
    assert_eq!(stacking(&panel).len(), 2, "the preview groups b and c");
    panel.click("Cancel");
    panel.frame();
    assert_eq!(stacking(&panel), vec![a, b, c]);
    assert_eq!(steps(&panel.app()), n);
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn real_replace_edits_reach_the_preview_and_confirmed_copies() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Replace with Top Object…");
    panel.frame();
    panel.click_role("Size", Role::COMBO_BOX);
    panel.click("Bounds");
    panel.click_role("Keep Original", Role::CHECK_BOX);
    panel.frame();
    let id = host::dialog_id(&panel.app());
    let fields = host::read(&panel.app(), id, |f| (f.text("fit").map(str::to_owned), f.bool("keep")));
    assert_eq!(fields, (Some("bounds".to_owned()), Some(true)));
    // The copies of the top object: every object other than the two rectangles, with its bounds.
    let copies = |panel: &Harness| {
        let ids: Vec<NodeId> = stacking(panel).into_iter().filter(|id| ![a, b].contains(id)).collect();
        let app = panel.app();
        ids.into_iter().map(|id| bounds(&app, id)).collect::<Vec<_>>()
    };
    let preview = copies(&panel);
    assert_eq!(preview, vec![bounds(&panel.app(), a)], "one copy, fitted to the kept original's bounds");
    panel.click("OK");
    panel.frame();
    assert_eq!(copies(&panel), preview);
    assert_eq!(stacking(&panel).len(), 3, "Keep Original leaves the original in place");
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn real_sort_edits_reach_the_preview_and_confirmed_stacking() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Sort Objects…");
    panel.frame();
    assert_eq!(stacking(&panel), vec![a, b], "the smaller area is already at the back");
    panel.click_role("Order", Role::COMBO_BOX);
    panel.click("Large to Small");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.text("order").map(str::to_owned)), Some("descending".to_owned()));
    assert_eq!(stacking(&panel), vec![b, a], "the preview puts the larger area at the back");
    panel.click("OK");
    panel.frame();
    assert_eq!(stacking(&panel), vec![b, a]);
    assert!(!panel.app().any_dialog_open());
}

#[test]
fn set_size_of_each_sets_the_sides_ticked() {
    let (mut app, a, b) = app();
    click(&mut app, "Set Size of Each…");
    let id = host::dialog_id(&app);
    let sides = host::read(&app, id, |f| (f.number("width"), f.number("height")));
    assert_eq!(sides, (Some(20.0), Some(10.0)), "the first object's size");
    host::set(&app, id, "width", json!(30));
    host::set(&app, id, "heightOn", json!(false));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!((bounds(&app, a).width(), bounds(&app, a).height()), (30.0, 10.0));
    assert_eq!((bounds(&app, b).width(), bounds(&app, b).height()), (30.0, 40.0));
}

/// Set Size of Each's number fields are named Width and Height for assistive technology, and the words stay drawn once,
/// beside their check boxes.
#[test]
fn set_size_of_each_names_its_number_fields() {
    let (app, _, _) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Set Size of Each…");
    panel.frame();
    for side in ["Width", "Height"] {
        assert!(panel.shows_role(side, Role::SPIN_BUTTON), "no number field named {side}");
        let drawn = panel.texts().iter().filter(|(t, _)| t.trim_end_matches(':') == side).count();
        assert_eq!(drawn, 1, "{side} drawn once");
    }
}

fn layer_order(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

#[test]
fn real_match_keyboard_edits_preview_confirm_and_cancel() {
    let (app, a, b) = app();
    let steps = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let before = steps(&app);
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    click(&mut panel.app(), "Match Objects…");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    // No key object: it opens on the top object, b, and previews its size on a.
    assert_eq!(
        host::read(&panel.app(), id, |f| (f.text("source").map(str::to_owned), f.text("size").map(str::to_owned))),
        (Some("top".into()), Some("both".into()))
    );
    assert_eq!(bounds(&panel.app(), a), craft_geom::Rect::new(-10.0, -15.0, 30.0, 25.0));
    panel.focus("Stacking Order");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(host::read(&panel.app(), id, |f| f.bool("stacking")), Some(true));
    assert_eq!(layer_order(&panel.app()), [b, a], "the preview puts a above b");
    panel.click("Cancel");
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((bounds(&app, a), layer_order(&app), steps(&app)), (craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0), vec![a, b], before));
    }
    click(&mut panel.app(), "Match Objects…");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    host::set(&panel.app(), id, "size", json!("none"));
    panel.frame();
    assert!(!panel.enabled("OK"), "nothing to match");
    host::set(&panel.app(), id, "size", json!("width"));
    host::set(&panel.app(), id, "source", json!("key"));
    panel.frame();
    assert!(!panel.enabled("OK"), "the selection has no key object");
    host::set(&panel.app(), id, "source", json!("bottom"));
    panel.frame();
    assert!(panel.enabled("OK"));
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    // b takes a's width, its height in proportion, as one undo step.
    assert_eq!(bounds(&app, b), craft_geom::Rect::new(110.0, 110.0, 130.0, 130.0));
    assert_eq!(bounds(&app, a), craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0));
    assert_eq!(steps(&app), before + 1);
}

#[test]
fn replace_opens_with_the_scale_strokes_preference_and_swap_runs_directly() {
    let (mut app, a, b) = app();
    app.run("prefs.set", json!({"key": "scaleStrokes", "value": true})).unwrap();
    click(&mut app, "Replace with Top Object…");
    let id = host::dialog_id(&app);
    let opened = host::read(&app, id, |f| (f.bool("scaleStrokes"), f.text("fit").map(str::to_owned)));
    assert_eq!(opened, (Some(true), Some("keep".to_owned())));
    host::cancel(&app, id);
    host::frame(&mut app);
    click(&mut app, "Swap Objects");
    assert!(!app.any_dialog_open());
    assert_eq!((bounds(&app, a).center(), bounds(&app, b).center()), (craft_geom::Point::new(120.0, 120.0), craft_geom::Point::new(10.0, 5.0)));
}

#[test]
fn zoom_to_selection_fits_the_selection_in_the_view() {
    let (mut app, _, b) = app();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(560.0, 460.0));
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    assert!(menus::enabled(&app, ZOOM));
    // The view fits at once, in the canvas it was laid out in.
    app.run(ZOOM, json!({})).unwrap();
    let (canvas, view) = (app.view().unwrap().rect, app.canvas_view().unwrap());
    let selected = bounds(&app, b);
    let (min, max) =
        (view.to_screen(craft_geom::Point::new(selected.x0, selected.y0)), view.to_screen(craft_geom::Point::new(selected.x1, selected.y1)));
    assert!(canvas.contains(min) && canvas.contains(max), "the selection lies in the canvas");
    assert!((view.to_screen(selected.center()) - canvas.center()).length() < 1.0, "and is centred");
    app.run("select.none", json!({})).unwrap();
    assert!(!menus::enabled(&app, ZOOM));
    assert!(app.run(ZOOM, json!({})).is_err());
}

/// The objects of the first layer, from the back.
fn layer(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

/// The points of the first corner mark in the marks group `id`.
fn first_mark(app: &VectorcraftApp, id: NodeId) -> Vec<(f64, f64)> {
    let doc = &app.session.doc().unwrap().doc;
    let mark = &doc.node(id).unwrap().children().unwrap()[0];
    mark.path_data().unwrap().subpaths[0].anchors.iter().map(|a| (a.p.x, a.p.y)).collect()
}

#[test]
fn real_mark_bounds_edits_reach_the_preview_ok_keeps_them_and_cancel_drops_them() {
    let (app, a, b) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    let before = steps(&panel.app());
    click(&mut panel.app(), "Mark Bounds of Each…");
    type_number(&mut panel, "Length", "4");
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.number("length")), Some(4.0));
    // The preview: corner marks directly above each rectangle, their legs 4 pt long.
    let preview = layer(&panel.app());
    assert_eq!((preview.len(), preview[0], preview[2]), (4, a, b), "{preview:?}");
    assert_eq!(first_mark(&panel.app(), preview[1]), vec![(4.0, 0.0), (0.0, 0.0), (0.0, 4.0)]);
    panel.click("OK");
    panel.frame();
    {
        let app = panel.app();
        assert!(!app.any_dialog_open());
        assert_eq!(layer(&app), preview);
        assert_eq!(steps(&app), before + 1, "one undo step");
    }
    panel.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    click(&mut panel.app(), "Mark Bounds of Each…");
    type_number(&mut panel, "Length", "2");
    assert_eq!(layer(&panel.app()).len(), 5, "the preview adds marks above a");
    panel.click("Cancel");
    panel.frame();
    let app = panel.app();
    assert_eq!(layer(&app), preview, "Cancel takes the preview away");
    assert_eq!(steps(&app), before + 1);
}

#[test]
fn mark_bounds_sends_the_dialog_values_to_its_command() {
    let (mut app, a, _) = app();
    click(&mut app, "Mark Bounds of Each…");
    let id = host::dialog_id(&app);
    let opened = host::read(&app, id, |f| (f.text("style").map(str::to_owned), f.text("bounds").map(str::to_owned), f.number("weight")));
    assert_eq!(opened, (Some("corners".to_owned()), Some("geometric".to_owned()), Some(1.0)));
    host::set(&app, id, "style", json!("rectangle"));
    host::set(&app, id, "weight", json!(3));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    let marks = layer(&app);
    let doc = &app.session.doc().unwrap().doc;
    let rect = doc.node(marks[1]).unwrap();
    assert_eq!((marks[0], rect.name.as_deref(), rect.appearance.stroke_width()), (a, Some("Bounds"), 3.0));
    assert_eq!(rect.geometric_bounds().unwrap(), craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0));
}
