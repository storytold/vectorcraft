use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use craft::ui::dialog::DialogHost;
    use vectorcraft_engine::Session;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/perspective_plane/tests.rs");

    fn right_plane_with_art(app: &mut VectorcraftApp) {
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
        app.run("perspective.attach", json!({"ids": [id], "plane": "right"})).unwrap();
    }

    /// The choices for the objects on the plane show in the interface language.
    #[test]
    fn object_choices_show_in_the_interface_language() {
        use crate::i18n::{Lang, LangExt, tr};
        use crate::tests::{panel_harness::Panel, picks::dialogs};
        use craft::ui::contract::Role;

        let cs = Lang::from_code("cs").unwrap();
        let english = ["Move All Objects", "Copy All Objects"];
        let names = english.map(|name| tr(cs, name));
        assert!(!names.iter().any(|name| english.contains(name)), "Czech has rows for the names");
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        app.session.prefs.interface_language = "cs".into();
        crate::i18n::set_current(cs);
        let mut panel = Panel::new(app, dialogs);
        panel.app().run("ui.perspectivePlane", json!({"plane": "right"})).unwrap();
        panel.frame();
        let shown = names.map(|name| panel.shows_role(name, Role::RADIO_BUTTON));
        crate::i18n::set_current(Lang::EN);
        assert_eq!(shown, [true, true], "Move All Objects and Copy All Objects in Czech");
    }

    #[test]
    fn plane_options_keep_the_plane_and_copied_objects_in_the_opening_document() {
        let mut app = app();
        right_plane_with_art(&mut app);
        let opening = app.session.doc().unwrap().doc.clone();
        app.run("ui.perspectivePlane", json!({"plane": "right"})).unwrap();
        set(&app, "location", json!(40.0));
        set(&app, "objects", json!("copy"));

        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        right_plane_with_art(&mut app);
        let other = app.session.doc().unwrap().doc.clone();
        let history = app.session.doc().unwrap().history.undo.len();
        let (id, _) = the_dialog(&app);
        pump_ok(&mut app);

        assert_eq!(app.session.doc().unwrap().doc, other, "foreign OK leaves the other drawing and its art unchanged");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), history);
        assert!(matches!(host(&app, |h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert_eq!(the_dialog(&app).1["location"], 40.0);
        assert_eq!(the_dialog(&app).1["objects"], "copy");

        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, opening);
        ok(&mut app);
        let doc = &app.session.doc().unwrap().doc;
        assert_eq!(PerspectiveGrid::current(doc).right_offset, 40.0);
        assert_eq!(doc.layers[0].children().unwrap().len(), 2, "one copy in the opening drawing");
    }

    #[test]
    fn replacement_plane_options_use_the_replacement_drawing_and_plane() {
        let mut app = app();
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        let opening = app.session.doc().unwrap().doc.clone();
        app.run("ui.perspectivePlane", json!({"plane": "right"})).unwrap();

        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        app.run("ui.perspectivePlane", json!({"plane": "ground"})).unwrap();
        set(&app, "location", json!(40.0));
        ok(&mut app);

        let grid = PerspectiveGrid::current(&app.session.doc().unwrap().doc);
        assert_eq!(grid.offset(Plane::Ground), 40.0, "OK moves the replacement opening's plane");
        assert_eq!(grid.offset(Plane::Right), 0.0);
        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, opening);
    }

    #[test]
    fn a_click_to_size_rectangle_goes_on_the_active_plane() {
        let mut app = app();
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        app.run("perspective.plane.set", json!({"plane": "right"})).unwrap();
        app.select_tool("rectangle");
        let view = app.view_info();
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 470.0, 300.0), view);
        }
        // The rectangle's click dialog is the one open dialog.
        ok(&mut app);
        assert_eq!(app.session.journal.last().unwrap().0, "perspective.draw");
        let st = app.session.active().unwrap();
        let id = *st.selection.objects.first().unwrap();
        assert_eq!(vectorcraft_tools::distort::perspective::attachment(st.doc.node(id).unwrap()).map(|a| a.0), Some(Plane::Right));
    }

    #[test]
    fn held_plane_options_cannot_move_or_copy_restored_artwork() {
        let mut app = app();
        right_plane_with_art(&mut app);
        let dir = vectorcraft_testkit::TempDir::new("perspective-plane-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("perspective.plane.move", json!({"plane": "right", "offset": 10.0, "objects": "none"})).unwrap();
        app.run("ui.perspectivePlane", json!({"plane": "right"})).unwrap();
        set(&app, "location", json!(40.0));
        set(&app, "objects", json!("copy"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let restored = app.session.active().unwrap().doc.clone();
        let (id, _) = the_dialog(&app);
        pump_ok(&mut app);
        assert!(matches!(host(&app, |h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert_eq!(app.session.active().unwrap().doc, restored);

        let ctx = app.ui_ctx().clone().unwrap();
        host(&app, |h| h.cancel_by_id(&ctx, id));
        app.run("ui.perspectivePlane", json!({"plane": "right"})).unwrap();
        set(&app, "location", json!(40.0));
        set(&app, "objects", json!("copy"));
        ok(&mut app);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(PerspectiveGrid::current(doc).right_offset, 40.0);
        assert_eq!(doc.layers[0].children().unwrap().len(), 2);
    }
}
