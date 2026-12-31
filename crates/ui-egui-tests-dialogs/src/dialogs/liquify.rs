use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::liquify::*;

mod tests {
    use super::*;
    use crate::dialogs::tests::{cancel, confirm, is_open, set};
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app
    }

    #[test]
    fn type_under_the_brush_is_reported_in_the_status_bar() {
        let mut app = app();
        app.run("text.create", json!({"x": 100, "y": 100, "text": "Hi"})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        app.select_tool("bloat");
        let view = app.view_info();
        crate::canvas::dispatch(&mut app, &vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Down, 105.0, 95.0), view);
        assert!(app.ui.status.contains("Bloat left 1 object under the brush"), "{}", app.ui.status);
    }

    #[test]
    fn changing_brush_width_preserves_untouched_fractional_percentages() {
        for intensity in [0.0, 0.304] {
            for save in [false, true] {
                let mut app = crate::testing::windowed(app());
                app.run(
                    "tool.setOption",
                    json!({"tool": "wrinkle", "values": {
                        "intensity": intensity, "horizontal": 0.457, "vertical": 0.623
                    }}),
                )
                .unwrap();
                let original = app.session.tool_options_of("wrinkle");
                let document = app.session.active().unwrap().doc.clone();
                let undo = app.session.active().unwrap().history.undo.len();
                open(&mut app, "wrinkle").unwrap();
                set(&mut app, "width", json!(73.0));
                if save {
                    assert!(confirm(&mut app));
                } else {
                    cancel(&mut app);
                }
                assert!(!is_open(&app));
                let mut expected = original;
                if save {
                    expected["width"] = json!(73.0);
                }
                assert_eq!(app.session.tool_options_of("wrinkle"), expected);
                assert_eq!(app.session.active().unwrap().doc, document);
                assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
            }
        }
    }

    #[test]
    fn accepting_a_percentage_edit_keeps_the_other_percentages() {
        let mut app = crate::testing::windowed(app());
        app.run(
            "tool.setOption",
            json!({"tool": "wrinkle", "values": {
                "intensity": 0.304, "horizontal": 0.457, "vertical": 0.623
            }}),
        )
        .unwrap();
        let mut expected = app.session.tool_options_of("wrinkle");
        open(&mut app, "wrinkle").unwrap();
        set(&mut app, "intensity", json!(65.0));
        assert!(confirm(&mut app));
        assert!(!is_open(&app));
        expected["intensity"] = json!(0.65);
        assert_eq!(app.session.tool_options_of("wrinkle"), expected);
    }

    /// A row shows 30 for a stored 30.4 %, and 30 typed there is an edit.
    #[test]
    fn typing_the_shown_percentage_replaces_the_saved_fraction() {
        for key in ["intensity", "horizontal", "vertical"] {
            let mut app = crate::testing::windowed(app());
            app.run("tool.setOption", json!({"tool": "wrinkle", "values": {key: 0.304}})).unwrap();
            open(&mut app, "wrinkle").unwrap();
            set(&mut app, key, json!(30.0));
            assert!(confirm(&mut app));
            assert_eq!(app.session.tool_options_of("wrinkle")[key], json!(0.3), "{key}");
        }
    }

    /// Simplify takes 0, as the tool's option does.
    #[test]
    fn simplify_starts_at_zero() {
        let mut app = crate::testing::windowed(app());
        open(&mut app, "warp").unwrap();
        set(&mut app, "simplify", json!(0.0));
        assert!(confirm(&mut app));
        assert_eq!(app.session.tool_options_of("warp")["simplify"].as_f64(), Some(0.0));
    }
}
