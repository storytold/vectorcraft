use craft::ui::{
    dialog::dialog_id,
    patterns::form_dialogs::{DialogFields, HostedParamDialog},
};
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use craft::ui::testing::Fixture;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/shapes/tests.rs");

    #[test]
    fn rectangle_click_respects_the_new_shape_selection_preference() {
        let (mut app, mut fx) = shown();
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 40.0, "y": 60.0}));
        press_ok(&mut app, &mut fx, "rectangle");
        assert_eq!(drawn(&app), 1);
        let seed = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        assert_eq!(app.session.doc().unwrap().selection.objects, [seed], "selected by default");

        app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 180.0, "y": 60.0}));
        press_ok(&mut app, &mut fx, "rectangle");
        assert!(!is_open(&app, "rectangle"));
        assert_eq!(drawn(&app), 2);
        assert_eq!(app.session.doc().unwrap().selection.objects, [seed], "the dialog keeps the prior selection");
    }

    /// The Spiral and Rectangular Grid size dialogs follow Select Newly Drawn Objects as well.
    #[test]
    fn spiral_and_grid_clicks_respect_the_new_object_selection_preference() {
        for kind in ["spiral", "rectangularGrid"] {
            let (mut app, mut fx) = shown();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let seed = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
            app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
            app.run("actionStudio.setRecording", json!({"paused": false})).unwrap();
            super::super::open_tool_dialog(&mut app, kind, json!({"x": 180.0, "y": 60.0}));
            press_ok(&mut app, &mut fx, kind);
            assert!(!is_open(&app, kind), "{kind}");
            assert_eq!(drawn(&app), 2, "{kind}: the dialog draws");
            assert_eq!(app.session.doc().unwrap().selection.objects, [seed], "{kind}: the dialog keeps the prior selection");
            let list = app.run("actionStudio.list", json!({})).unwrap();
            let command = format!("shape.{kind}");
            let entry = list["actionStudio"]["nodes"].as_array().unwrap().iter().find(|n| n["command"] == command.as_str()).unwrap();
            assert_eq!(entry["params"].as_object().unwrap().get("select"), None, "{kind}: Action Studio plays it selecting its art");
        }
    }

    #[test]
    fn rectangle_click_waits_for_its_opening_document() {
        let (mut app, mut fx) = shown();
        let opening = app.session.doc().unwrap().uid;
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 40.0, "y": 60.0}));
        set(&app, &fx, "rectangle", "width", json!(32.0)).unwrap();
        app.run("file.new", json!({"width": 350, "height": 200})).unwrap();
        assert_ne!(app.session.doc().unwrap().uid, opening);

        press_ok(&mut app, &mut fx, "rectangle");
        assert_eq!(drawn(&app), 0, "OK must leave the other document unchanged");
        assert!(is_open(&app, "rectangle"));

        app.run("document.activate", json!({"index": 0})).unwrap();
        press_ok(&mut app, &mut fx, "rectangle");
        assert!(!is_open(&app, "rectangle"));
        let doc = &app.session.doc().unwrap().doc;
        let bounds = doc.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
        assert!((bounds.x0 - 40.0).abs() < 1e-6 && (bounds.y0 - 60.0).abs() < 1e-6);
        assert!((bounds.width() - 32.0).abs() < 1e-6);
    }

    #[test]
    fn rectangle_click_draws_nothing_after_file_revert() {
        let (mut app, mut fx) = shown();
        let dir = vectorcraft_testkit::TempDir::new("shape-click-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 40.0, "y": 60.0}));
        set(&app, &fx, "rectangle", "width", json!(32.0)).unwrap();

        app.run("shape.rectangle", json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();
        press_ok(&mut app, &mut fx, "rectangle");
        assert_eq!(drawn(&app), 0, "OK must not draw on the restored drawing");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog_id("rectangle"))),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        cancel(&mut app, &mut fx, "rectangle");
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 40.0, "y": 60.0}));
        press_ok(&mut app, &mut fx, "rectangle");
        assert_eq!(drawn(&app), 1, "a click after the revert draws");
    }

    #[test]
    fn a_reopened_rectangle_uses_the_replacement_click_and_modifier() {
        let (mut app, mut fx) = shown();
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 40.0, "y": 60.0}));
        app.run("file.new", json!({"width": 350, "height": 200})).unwrap();
        super::super::open_tool_dialog(&mut app, "rectangle", json!({"x": 120.0, "y": 130.0, "alt": true}));
        set(&app, &fx, "rectangle", "width", json!(20.0)).unwrap();
        set(&app, &fx, "rectangle", "height", json!(30.0)).unwrap();

        press_ok(&mut app, &mut fx, "rectangle");

        assert!(!is_open(&app, "rectangle"));
        assert_eq!(drawn(&app), 1);
        let doc = &app.session.doc().unwrap().doc;
        let bounds = doc.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
        assert!((bounds.center().x - 120.0).abs() < 1e-6 && (bounds.center().y - 130.0).abs() < 1e-6);
    }

    #[test]
    fn spiral_click_dialog_uses_and_updates_tool_options() {
        let (mut app, mut fx) = shown();
        app.run("tool.select", json!({"tool": "spiral"})).unwrap();
        app.run("tool.setOption", json!({"tool": "spiral", "values": {"decay": 72.0, "segments": 14, "clockwise": false}})).unwrap();

        super::super::open_tool_dialog(&mut app, "spiral", json!({"x": 40.0, "y": 60.0}));
        let opened = open_fields(&app, "spiral");
        assert_eq!(
            (opened.number("radius"), opened.number("decay"), opened.number("segments"), opened.bool("clockwise")),
            (Some(50.0), Some(72.0), Some(14.0), Some(false))
        );
        for (key, value) in [("radius", json!(35.0)), ("decay", json!(65.0)), ("segments", json!(12)), ("clockwise", json!(true))] {
            set(&app, &fx, "spiral", key, value).unwrap();
        }
        press_ok(&mut app, &mut fx, "spiral");

        assert!(!is_open(&app, "spiral"));
        assert_eq!(drawn(&app), 1);
        assert_eq!(app.session.tool_options_of("spiral"), json!({"decay": 65.0, "segments": 12, "clockwise": true}));

        // A decay typed past 99.99 % draws the spiral at 99.99 %, the most a spiral draws, and
        // keeps that decay.
        super::super::open_tool_dialog(&mut app, "spiral", json!({"x": 40.0, "y": 60.0}));
        set(&app, &fx, "spiral", "decay", json!(120.0)).unwrap();
        press_ok(&mut app, &mut fx, "spiral");
        assert!(!is_open(&app, "spiral"));
        assert_eq!(drawn(&app), 2);
        assert_eq!(app.session.tool_options_of("spiral")["decay"], json!(99.99));
    }

    /// With General › Constrain Angle at 90°, the Spiral dialog's spiral starts straight up from the
    /// click, and the tool's options keep no turn.
    #[test]
    fn spiral_click_dialog_starts_along_the_constrain_angle() {
        let (mut app, mut fx) = shown();
        app.run("prefs.set", json!({"key": "constrainAngle", "value": 90})).unwrap();
        app.run("tool.select", json!({"tool": "spiral"})).unwrap();
        super::super::open_tool_dialog(&mut app, "spiral", json!({"x": 40.0, "y": 60.0}));
        set(&app, &fx, "spiral", "radius", json!(35.0)).unwrap();
        press_ok(&mut app, &mut fx, "spiral");

        let st = app.session.doc().unwrap();
        let id = *st.selection.objects.first().unwrap();
        let path = st.doc.node(id).unwrap().path_data().unwrap();
        let outer = path.subpaths[0].anchors.last().unwrap().p;
        assert_eq!(outer, Point::new(40.0, 25.0));
        assert!(app.session.tool_options_of("spiral").get("rotation").is_none());
    }

    /// A radius General › Corner Radius would refuse is answered with an error: the dialog stays open, nothing
    /// is drawn and the preference is kept.
    #[test]
    fn rounded_rectangle_click_dialog_refuses_a_radius_out_of_range() {
        let (mut app, mut fx) = shown();
        let before = app.session.prefs.corner_radius;
        for bad in [json!(-1.0), json!(1297.0)] {
            super::super::open_tool_dialog(&mut app, "roundedRectangle", json!({"x": 40.0, "y": 60.0}));
            set(&app, &fx, "roundedRectangle", "radius", bad.clone()).unwrap();
            press_ok(&mut app, &mut fx, "roundedRectangle");
            assert!(is_open(&app, "roundedRectangle"), "{bad}");
            assert_eq!(drawn(&app), 0, "{bad}");
            assert_eq!(app.session.prefs.corner_radius, before, "{bad}");
            cancel(&mut app, &mut fx, "roundedRectangle");
        }
    }

    /// The Ellipse dialog opens with Anchors 4, which draws a live ellipse; OK with 6 draws a plain
    /// path of 6 anchors, and the next Ellipse dialog opens on 6.
    #[test]
    fn the_ellipse_dialog_draws_and_keeps_its_anchor_count() {
        let (mut app, mut fx) = shown();
        app.run("tool.select", json!({"tool": "ellipse"})).unwrap();
        let last = |app: &VectorcraftApp| {
            let doc = &app.session.doc().unwrap().doc;
            doc.layers[0].children().unwrap().last().cloned().expect("an ellipse")
        };

        super::super::open_tool_dialog(&mut app, "ellipse", json!({"x": 10.0, "y": 10.0}));
        assert_eq!(open_fields(&app, "ellipse").number("anchors"), Some(4.0));
        press_ok(&mut app, &mut fx, "ellipse");
        let n = last(&app);
        assert!(matches!(n.live_shape(), Some(vectorcraft_doc::LiveShape::Ellipse { .. })), "{:?}", n.live_shape());

        super::super::open_tool_dialog(&mut app, "ellipse", json!({"x": 150.0, "y": 150.0}));
        set(&app, &fx, "ellipse", "anchors", json!(6)).unwrap();
        press_ok(&mut app, &mut fx, "ellipse");
        let n = last(&app);
        assert!(n.live_shape().is_none());
        assert_eq!(n.path_data().unwrap().anchor_count(), 6);
        let b = n.geometric_bounds().unwrap();
        assert!((b.width() - 100.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{b:?}");

        // Kept as the Ellipse tool's `anchors` option for the next click, after another tool too.
        assert_eq!(app.session.tool_options_of("ellipse")["anchors"], json!(6));
        app.run("tool.select", json!({"tool": "rectangle"})).unwrap();
        app.run("tool.select", json!({"tool": "ellipse"})).unwrap();
        super::super::open_tool_dialog(&mut app, "ellipse", json!({"x": 10.0, "y": 150.0}));
        assert_eq!(open_fields(&app, "ellipse").number("anchors"), Some(6.0));

        // Keep Ellipses with Other Anchor Counts Live: OK draws a live ellipse of the 6 and stores the preference.
        assert_eq!(open_fields(&app, "ellipse").bool("live"), Some(false));
        set(&app, &fx, "ellipse", "live", json!(true)).unwrap();
        press_ok(&mut app, &mut fx, "ellipse");
        let n = last(&app);
        assert!(matches!(n.live_shape(), Some(vectorcraft_doc::LiveShape::Ellipse { anchors: 6, .. })), "{:?}", n.live_shape());
        assert_eq!(n.path_data().unwrap().anchor_count(), 6);
        assert!(app.session.prefs.keep_ellipse_anchors_live);

        // The next dialog opens on it. Turned off, it is stored too, and an ellipse of 4 anchors stays live.
        super::super::open_tool_dialog(&mut app, "ellipse", json!({"x": 10.0, "y": 150.0}));
        assert_eq!(open_fields(&app, "ellipse").bool("live"), Some(true));
        set(&app, &fx, "ellipse", "live", json!(false)).unwrap();
        set(&app, &fx, "ellipse", "anchors", json!(4)).unwrap();
        press_ok(&mut app, &mut fx, "ellipse");
        assert!(last(&app).live_shape().is_some());
        assert!(!app.session.prefs.keep_ellipse_anchors_live);
    }
}
