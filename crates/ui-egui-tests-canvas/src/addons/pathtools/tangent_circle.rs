pub(crate) use vectorcraft_ui_egui::addons::pathtools::tangent_circle::*;

mod tests {
    use serde_json::{Value, json};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::addons::dialogs::tests::{cancel, confirm, ctx, dialog_id, frame, read, set};
    use crate::{VectorcraftApp, menus};

    fn circle(app: &mut VectorcraftApp, cx: f64, cy: f64, r: f64) -> u64 {
        app.run("shape.ellipse", json!({"x": cx - r, "y": cy - r, "width": 2.0 * r, "height": 2.0 * r})).unwrap()["id"].as_u64().unwrap()
    }

    #[test]
    fn actual_diameter_and_circle_edits_control_preview_cancel_and_ok() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use craft::ui::patterns::form_dialogs::HostedParamDialog;

        fn app() -> VectorcraftApp {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            let a = circle(&mut app, 100.0, 100.0, 10.0);
            let b = circle(&mut app, 130.0, 100.0, 10.0);
            app.run("select.set", json!({"ids": [a, b]})).unwrap();
            app
        }

        fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        }

        fn previewing(app: &VectorcraftApp) -> bool {
            let id = dialog_id(app);
            app.dialogs().unwrap().with(|host| host.get_by_id::<HostedParamDialog>(id).unwrap().is_previewing())
        }

        fn count(app: &VectorcraftApp) -> usize {
            app.session.active().unwrap().doc.layers[0].children().unwrap().len()
        }

        fn last_bounds(app: &VectorcraftApp) -> craft_geom::Rect {
            app.session.active().unwrap().doc.layers[0].children().unwrap().last().unwrap().geometric_bounds().unwrap()
        }

        let mut expected = app();
        expected.run(super::COMMAND, json!({"radius": 20, "circle": 2})).unwrap();
        let expected = last_bounds(&expected);

        for cancel in [true, false] {
            let app = app();
            let original = app.session.active().unwrap().doc.clone();
            let selection = app.session.active().unwrap().selection.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 600.0));
            crate::addons::dialogs::tests::open_item(&mut panel.app(), "Path Precision Tools", "Tangent Circle…");
            panel.frame();
            let id = dialog_id(&panel.app());
            assert!(previewing(&panel.app()), "the hosted dialog starts with Preview on");
            assert_eq!(count(&panel.app()), 10);
            panel.click_role("Preview", Role::CHECK_BOX);
            assert!(!previewing(&panel.app()));
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            // Each of the two size fields updates the other.
            for (field, typed, sizes) in [("Radius", "15 pt", (Some(30.0), Some(15.0))), ("Diameter", "40 pt", (Some(40.0), Some(20.0)))] {
                panel.click_role(field, Role::SPIN_BUTTON);
                panel.key(egui::Key::A, egui::Modifiers::COMMAND);
                panel.type_text(typed);
                panel.key(egui::Key::Tab, egui::Modifiers::NONE);
                assert_eq!(read(&panel.app(), id, |fields| (fields.number("diameter"), fields.number("radius"))), sizes, "{field}");
            }
            assert_eq!(count(&panel.app()), 2, "editing with Preview off keeps the originals");
            panel.click_role("Preview", Role::CHECK_BOX);
            assert!(previewing(&panel.app()));
            assert_eq!(count(&panel.app()), 8);
            assert_eq!(read(&panel.app(), id, |fields| fields.int("found")), Some(6));
            panel.click("Circle");
            panel.click("2");
            assert_eq!(read(&panel.app(), id, |fields| fields.text("circle").map(str::to_owned)), Some("2".into()));
            assert_eq!(count(&panel.app()), 3);
            let actual = last_bounds(&panel.app());
            assert!((actual.x0 - expected.x0).abs() < 1e-6 && (actual.y0 - expected.y0).abs() < 1e-6);
            assert!((actual.x1 - expected.x1).abs() < 1e-6 && (actual.y1 - expected.y1).abs() < 1e-6);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            panel.click(if cancel { "Cancel" } else { "OK" });
            assert!(panel.app().dialogs().unwrap().with(|host| host.open_dialogs().is_empty()));
            assert!(!panel.app().session.in_interaction());
            if cancel {
                let app = panel.app();
                let state = app.session.active().unwrap();
                assert_eq!(state.doc, original);
                assert_eq!(state.selection, selection);
                assert_eq!(state.history.undo.len(), undo);
            } else {
                assert_eq!(count(&panel.app()), 3);
                assert_eq!(last_bounds(&panel.app()), actual);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, original);
            }
        }
    }

    #[test]
    fn tangent_circle_previews_picks_one_cancels_and_runs_on_ok() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let a = circle(&mut app, 100.0, 100.0, 10.0);
        let b = circle(&mut app, 130.0, 100.0, 10.0);
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
        // Preview is on from the start: a 72 pt diameter gives eight circles, and the choice lists them.
        frame(&mut app);
        assert_eq!(read(&app, dialog, |f| f.number("diameter")), Some(72.0));
        assert_eq!(count(&app), 10, "previewed on opening: {}", app.ui.status);
        assert_eq!(read(&app, dialog, |f| f.int("found")), Some(8));
        set(&app, dialog, "diameter", json!(40));
        frame(&mut app);
        // Six circles of radius 20 touch both: all previewed.
        assert_eq!(count(&app), 8, "previewed: {}", app.ui.status);
        assert_eq!(read(&app, dialog, |f| f.int("found")), Some(6));
        set(&app, dialog, "circle", json!("2"));
        frame(&mut app);
        assert_eq!(count(&app), 3, "one previewed");
        // A pick past the circles found is refused: the choice holds only the circles it lists.
        let past = json!(u64::MAX.to_string());
        assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx(&app), dialog, "circle", past)).is_err());
        // A 4 pt diameter cannot reach across the 10 pt gap, so the choice goes back to All.
        set(&app, dialog, "diameter", json!(4));
        frame(&mut app);
        assert_eq!(
            read(&app, dialog, |f| (f.int("found"), f.text("circle").map(str::to_string))),
            (Some(0), Some("0".to_string())),
            "{}",
            app.ui.status
        );
        cancel(&app, dialog);
        frame(&mut app);
        assert_eq!(count(&app), 2, "rolled back");
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        let n = app.session.doc().unwrap().history.undo.len();
        set(&app, dialog, "diameter", json!(10));
        assert!(confirm(&app, dialog), "OK is on");
        frame(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), n + 1);
        // A 10 pt diameter fits the gap exactly.
        assert_eq!(count(&app), 3);
    }

    #[test]
    fn setting_the_diameter_or_the_radius_updates_the_other() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let ids = [100.0, 130.0, 160.0].map(|x| circle(&mut app, x, 100.0, 10.0));
        app.run("select.set", json!({"ids": ids[..2]})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        let sizes = |app: &VectorcraftApp| read(app, dialog, |f| (f.number("diameter"), f.number("radius")));
        assert_eq!(sizes(&app), (Some(72.0), Some(36.0)));
        // The largest value of each field is the same circle.
        for (key, value, now) in [
            ("diameter", json!(40), (Some(40.0), Some(20.0))),
            ("radius", json!(5), (Some(10.0), Some(5.0))),
            ("diameter", json!(2e6), (Some(2e6), Some(1e6))),
            ("radius", json!(0.01), (Some(0.02), Some(0.01))),
        ] {
            set(&app, dialog, key, value);
            assert_eq!(sizes(&app), now, "{key}");
        }
        for (key, value) in [
            ("diameter", json!(2_000_002)),
            ("diameter", json!(0.01)),
            ("radius", json!(1_000_001)),
            ("diameter", json!("40")),
            ("radius", json!("20")),
        ] {
            assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx(&app), dialog, key, value)).is_err(), "{key}");
            assert_eq!(sizes(&app), (Some(0.02), Some(0.01)), "{key}");
        }
        cancel(&app, dialog);
        frame(&mut app);
        // Three shapes set the size themselves: neither field takes a value.
        app.run("select.set", json!({"ids": ids})).unwrap();
        menus::invoke(&mut app, super::COMMAND, Value::Null);
        let dialog = dialog_id(&app);
        for key in ["diameter", "radius"] {
            assert!(app.dialogs().unwrap().with(|h| h.set_json_field(&ctx(&app), dialog, key, json!(20))).is_err(), "{key}");
        }
    }
}
