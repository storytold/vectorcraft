pub(crate) use vectorcraft_ui_egui::addons::pathtools::set_corners::*;

mod tests {
    use serde_json::json;
    use vectorcraft_doc::{LiveCorners, NodeId};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::addons::dialogs::tests::{cancel, confirm, dialog_id, frame, read, set};
    use crate::tests::panel_harness::Panel as Harness;
    use crate::{VectorcraftApp, menus};

    /// The anchor indices of `id`'s uncut outline with a corner drawn.
    fn cut(app: &VectorcraftApp, id: u64) -> Vec<usize> {
        let doc = &app.session.doc().unwrap().doc;
        let lc = LiveCorners::of(doc.node(NodeId(id)).unwrap()).unwrap();
        (0..lc.base.anchor_count()).filter(|k| lc.drawn_radius(*k) > 0.0).collect()
    }

    /// A window's app with a document and the closed path through `anchors` selected; the path's id.
    fn selected_path(anchors: serde_json::Value) -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id = app.run("path.create", json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        (app, id)
    }

    #[test]
    fn set_corners_opens_from_the_menu_previews_odd_anchors_and_commits_one_step() {
        let (mut app, id) =
            selected_path(json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 0, "y": 100}, {"x": -50, "y": 50}]));
        menus::invoke(&mut app, super::COMMAND, json!({}));
        let dialog = dialog_id(&app);
        frame(&mut app);
        assert_eq!(cut(&app, id), vec![0, 1, 2, 3, 4], "all previewed from the start");
        let n = app.session.doc().unwrap().history.undo.len();
        set(&app, dialog, "every", json!("odd"));
        frame(&mut app);
        assert_eq!(cut(&app, id), vec![0, 2, 4], "odd previewed");
        cancel(&app, dialog);
        frame(&mut app);
        assert_eq!(cut(&app, id), Vec::<usize>::new(), "rolled back");
        menus::invoke(&mut app, super::COMMAND, json!({}));
        let dialog = dialog_id(&app);
        set(&app, dialog, "every", json!("even"));
        set(&app, dialog, "radius", json!(6));
        assert!(confirm(&app, dialog), "OK is on");
        frame(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), n + 1);
        assert_eq!(cut(&app, id), vec![1, 3]);
    }

    #[test]
    fn set_corners_previews_only_the_corners_in_its_angle_range() {
        // A house: square corners at 0, 1 and 3, the roof's 135° corners at 2 and 4.
        let (mut app, id) =
            selected_path(json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 50, "y": 150}, {"x": 0, "y": 100}]));
        menus::invoke(&mut app, super::COMMAND, json!({}));
        let dialog = dialog_id(&app);
        let n = app.session.doc().unwrap().history.undo.len();
        set(&app, dialog, "minAngle", json!(120));
        frame(&mut app);
        assert_eq!(cut(&app, id), vec![2, 4], "the roof previewed");
        // The ends bound each other, and a row refuses a value past its bound: the lower end goes first, then the
        // upper one above it.
        set(&app, dialog, "minAngle", json!(80));
        frame(&mut app);
        set(&app, dialog, "maxAngle", json!(100));
        frame(&mut app);
        assert_eq!(cut(&app, id), vec![0, 1, 3], "the square corners previewed");
        assert!(confirm(&app, dialog), "OK is on");
        frame(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), n + 1);
        assert_eq!(cut(&app, id), vec![0, 1, 3]);
    }

    /// The radius drawn at anchor `k` of `id`.
    fn radius(app: &VectorcraftApp, id: u64, k: usize) -> f64 {
        let doc = &app.session.doc().unwrap().doc;
        LiveCorners::of(doc.node(NodeId(id)).unwrap()).unwrap().drawn_radius(k)
    }

    /// Replaces a numeric field's text and commits it by moving focus, without confirming the dialog.
    fn type_number(panel: &mut Harness, label: &str, text: &str) {
        panel.click(label);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
    }

    #[test]
    fn typed_set_corners_edits_reach_the_preview_and_the_confirmed_corners() {
        // A house: square corners at 0, 1 and 3, the roof's 135° corners at 2 and 4.
        let (app, id) = selected_path(json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}, {"x": 100, "y": 100}, {"x": 50, "y": 150}, {"x": 0, "y": 100}]));
        let mut panel = Harness::new(app, crate::tests::picks::dialogs);
        menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
        panel.frame();
        type_number(&mut panel, "Radius", "7");
        type_number(&mut panel, "Angle", "120");
        let dialog = dialog_id(&panel.app());
        assert_eq!(read(&panel.app(), dialog, |f| (f.number("radius"), f.number("minAngle"))), (Some(7.0), Some(120.0)));
        assert_eq!(cut(&panel.app(), id), vec![2, 4], "the typed angle range previewed");
        assert_eq!(radius(&panel.app(), id, 2), 7.0, "the typed radius previewed");
        let n = panel.app().session.doc().unwrap().history.undo.len();
        panel.click("OK");
        panel.frame();
        let app = panel.app();
        assert!(!app.any_dialog_open());
        assert_eq!(app.session.doc().unwrap().history.undo.len(), n + 1);
        assert_eq!(cut(&app, id), vec![2, 4]);
        assert_eq!(radius(&app, id, 4), 7.0);
    }
}
