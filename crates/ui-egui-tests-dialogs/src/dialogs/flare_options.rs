use craft::ui::dialog::DialogId;
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::flare_options::*;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::NodeKind;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/flare_options/tests.rs");

    fn rings(app: &VectorcraftApp) -> usize {
        flare_parts(app).iter().filter(|s| *s == "Ring").count()
    }

    fn press_reset(app: &VectorcraftApp) {
        let (ctx, id) = (window(app), id(app));
        assert!(app.dialogs().unwrap().with(|host| host.reset_by_id(&ctx, id)));
    }

    /// A toolbar open holds no preview, so Cancel leaves a gesture in progress alone.
    #[test]
    fn cancelling_toolbar_options_preserves_an_existing_interaction() {
        let mut app = app();
        app.session.begin_interaction("Existing gesture").unwrap();
        app.session.preview("shape.rectangle", &json!({"x":10,"y":10,"width":40,"height":40})).unwrap();
        let previewed = app.session.doc().unwrap().doc.layers.clone();
        open(&mut app, None);
        pump(&mut app);
        press_cancel(&mut app);
        assert!(app.session.in_interaction());
        assert_eq!(app.session.doc().unwrap().doc.layers, previewed);
        app.session.cancel_interaction().unwrap();
    }

    #[test]
    fn reset_updates_live_preview_and_cancel_discards_art_and_options() {
        let mut app = app();
        app.run("tool.setOption", json!({"tool":"flare", "values":{"rings":3}})).unwrap();
        let original = app.session.doc().unwrap().doc.layers.clone();
        let depth = app.session.doc().unwrap().history.undo.len();
        let options = app.session.tool_options_of("flare");
        open(&mut app, Some(Point::new(220.0, 330.0)));
        pump(&mut app);
        assert_eq!(rings(&app), 3);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth);
        set(&app, "rings", json!(4));
        pump(&mut app);
        assert_eq!(rings(&app), 4);
        press_reset(&app);
        pump(&mut app);
        assert_eq!(rings(&app), 10);
        assert_eq!(app.session.tool_options_of("flare"), options, "preview doesn't persist options");
        press_cancel(&mut app);
        assert_eq!(app.session.doc().unwrap().doc.layers, original);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth);
        assert_eq!(app.session.tool_options_of("flare"), options);
        // Accepting the same reset preview produces one flare and one Undo step.
        open(&mut app, Some(Point::new(220.0, 330.0)));
        pump(&mut app);
        press_reset(&app);
        pump(&mut app);
        press_ok(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth + 1);
        assert_eq!(rings(&app), 10);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.layers, original);
    }

    #[test]
    fn a_click_fills_in_the_options_and_draws_a_flare_there() {
        let mut app = app();
        app.run("tool.setOption", json!({"tool": "flare", "values": {"rings": 3}})).unwrap();
        crate::dialogs::open_tool_dialog(&mut app, "flare", json!({"x": 300, "y": 300}));
        assert_eq!(fields(&app)["rings"].as_f64(), Some(3.0));
        press_ok(&mut app);
        let parts = flare_parts(&app);
        assert_eq!(parts.iter().filter(|p| *p == "Ring").count(), 3, "{parts:?}");
    }

    /// With General › Constrain Angle at 90°, the flare a click's dialog previews and draws has its
    /// rays, its rings' direction and its bounding box turned a quarter turn counter-clockwise; the
    /// tool's options keep no turn.
    #[test]
    fn a_click_flare_follows_the_constrain_angle() {
        let mut app = app();
        app.run("prefs.set", json!({"key": "constrainAngle", "value": 90})).unwrap();
        app.run("tool.setOption", json!({"tool": "flare", "values": {"direction": 0, "pathLength": 100}})).unwrap();
        open(&mut app, Some(Point::new(300.0, 300.0)));
        pump(&mut app);
        let turned = |app: &VectorcraftApp| {
            let doc = &app.session.doc().unwrap().doc;
            let n = doc.layers[0].children().unwrap().last().unwrap();
            let spec = vectorcraft_engine::flare_settings(doc, n.id).unwrap();
            assert_eq!(spec.params["rotation"].as_f64(), Some(-90.0));
            assert!(spec.end().unwrap().distance(Point::new(300.0, 200.0)) < 1e-9, "{:?}", spec.end());
            assert_eq!(n.bbox_angle, 90.0);
        };
        turned(&app);
        press_ok(&mut app);
        turned(&app);
        assert_eq!(app.session.tool_options_of("flare")["direction"].as_f64(), Some(0.0));
        assert!(app.session.tool_options_of("flare").get("rotation").is_none());
    }

    /// With Select Newly Drawn Objects off, the flare a click's dialog draws is left unselected and
    /// the selection from before stays; on, the flare is selected.
    #[test]
    fn a_click_flare_follows_select_newly_drawn_objects() {
        for select_new in [true, false] {
            let mut app = app();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let seed = app.session.doc().unwrap().selection.objects.clone();
            app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": select_new})).unwrap();
            app.run("actionStudio.setRecording", json!({"paused": false})).unwrap();
            crate::dialogs::open_tool_dialog(&mut app, "flare", json!({"x": 300, "y": 300}));
            press_ok(&mut app);
            let list = app.run("actionStudio.list", json!({})).unwrap();
            let entry = list["actionStudio"]["nodes"].as_array().unwrap().iter().find(|n| n["command"] == "shape.flare").unwrap();
            assert_eq!(entry["params"].as_object().unwrap().get("select"), None, "Action Studio plays it selecting its art");
            let doc = &app.session.doc().unwrap().doc;
            let flare = doc.layers[0].children().unwrap().last().map(|n| n.id).unwrap();
            assert_eq!(doc.node(flare).and_then(|n| n.name.as_deref()), Some("Flare"));
            let expected = if select_new { vec![flare] } else { seed };
            assert_eq!(app.session.doc().unwrap().selection.objects, expected, "select new {select_new}");
        }
    }

    /// The second click of a double-click can come while the preview of the new flare is on show. It takes the preview
    /// off, the dialog previews again after it, and Cancel leaves selected what was selected before the first click.
    #[test]
    fn cancel_after_a_double_click_keeps_the_selection() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut app = app();
        app.run("prefs.set", json!({"key": "selectNewlyDrawnObjects", "value": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let (doc, selection) = {
            let st = app.session.doc().unwrap();
            (st.doc.clone(), st.selection.clone())
        };
        let selected = |app: &VectorcraftApp| app.session.doc().unwrap().selection.clone();
        let send = |app: &mut VectorcraftApp, kind| crate::canvas::dispatch(app, &PointerEvent::new(kind, 300.0, 300.0), Default::default());

        app.select_tool("flare");
        send(&mut app, PointerKind::Down);
        send(&mut app, PointerKind::Up);
        pump(&mut app);
        assert_ne!(selected(&app), selection, "the preview selects the new flare");
        for kind in [PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
            send(&mut app, kind);
            assert_eq!(selected(&app), selection, "{kind:?}: the selection before the dialog is back");
        }
        pump(&mut app);
        assert_ne!(selected(&app), selection, "the dialog previews again");

        press_cancel(&mut app);
        assert_eq!(selected(&app), selection, "Cancel keeps the selection");
        assert_eq!(app.session.doc().unwrap().doc, doc, "Cancel leaves no art");
    }

    #[test]
    fn reset_puts_the_defaults_back_and_keeps_where_a_click_opened_it() {
        let mut app = app();
        app.run("tool.setOption", json!({"tool": "flare", "values": {"rings": 3, "raysOn": false, "largest": 120}})).unwrap();
        crate::dialogs::open_tool_dialog(&mut app, "flare", json!({"x": 300, "y": 300}));
        press_reset(&app);
        let shown = fields(&app);
        assert_eq!((shown["rings"].as_f64(), shown["raysOn"].as_bool(), shown["largest"].as_f64()), (Some(10.0), Some(true), Some(50.0)));
        // The tool keeps its options until OK, which draws the flare with the defaults where the click was.
        assert_eq!(app.session.tool_options_of("flare")["rings"].as_u64(), Some(3));
        pump(&mut app);
        press_ok(&mut app);
        let parts = flare_parts(&app);
        assert_eq!((parts.iter().filter(|p| *p == "Ring").count(), parts.iter().any(|p| p == "Rays")), (10, true), "{parts:?}");
    }
}
