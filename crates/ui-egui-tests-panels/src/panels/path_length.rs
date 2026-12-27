use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::path_length::*;

mod tests {
    use craft::ui::contract::Role;
    use craft_geom::Rect;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/panels/path_length/tests.rs");

    /// The number the field shows, and whether it takes input.
    fn field(panel: &Panel) -> (Option<String>, bool) {
        (panel.value_role("Length", Role::SPIN_BUTTON), panel.enabled_role("Length", Role::SPIN_BUTTON))
    }

    #[test]
    fn a_typed_length_scales_the_selection_about_the_shared_reference_point_in_one_undo_step() {
        let (mut panel, id) = panel();
        assert_eq!(field(&panel), (Some("200 pt".into()), true));
        panel.app().ui.transform_panel.reference_point = 0;
        let steps = undo_steps(&panel);
        let before = bounds(&panel, id);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        for digit in ["5", "0", "0"] {
            panel.type_text(digit);
            assert_eq!((bounds(&panel, id), undo_steps(&panel)), (before, steps));
        }
        panel.key(Key::Enter, Modifiers::NONE);
        let b = bounds(&panel, id);
        assert!((b.x0 - 100.0).abs() < 1e-6 && (b.y0 - 100.0).abs() < 1e-6, "the top left corner stays: {b:?}");
        assert!((b.width() - 150.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{b:?}");
        assert_eq!(undo_steps(&panel), steps + 1);
        panel.frame();
        assert_eq!(field(&panel), (Some("500 pt".into()), true));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(bounds(&panel, id), Rect::new(100.0, 100.0, 160.0, 140.0));
    }

    #[test]
    fn the_field_reads_and_takes_the_documents_unit() {
        let (mut panel, id) = panel();
        panel.app().run("document.setUnits", json!({"units": "in"})).unwrap();
        panel.type_into("Length", "10");
        let b = bounds(&panel, id);
        assert!((2.0 * (b.width() + b.height()) - 720.0).abs() < 1e-3, "10 inches: {b:?}");
    }

    /// A length that is refused leaves the art and the history alone and says why in the status bar.
    #[test]
    fn a_zero_is_refused_with_a_message() {
        let (mut panel, id) = panel();
        let (before, steps) = (bounds(&panel, id), undo_steps(&panel));
        let status = panel.app().ui.status.clone();
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("0");
        assert_eq!(panel.app().ui.status, status);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((bounds(&panel, id), undo_steps(&panel)), (before, steps));
        assert!(panel.app().ui.status.contains("0.01 pt or more"), "{}", panel.app().ui.status);
    }

    #[test]
    fn a_pixel_aligned_square_accepts_420_typed_one_digit_at_a_time() {
        let (mut panel, _) = panel();
        panel.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        panel.app().run("paint.setStroke", json!({"none": true})).unwrap();
        panel.app().run("object.setPixelAligned", json!({"on": true})).unwrap();
        panel.app().ui.transform_panel.reference_point = 0;
        let steps = undo_steps(&panel);
        panel.focus("Length");
        panel.key(Key::A, Modifiers::COMMAND);
        for digit in ["4", "2", "0"] {
            panel.type_text(digit);
            assert_eq!(panel.app().session.selection_path_length().unwrap(), 40.0);
            assert_eq!(undo_steps(&panel), steps);
        }
        panel.key(Key::Enter, Modifiers::NONE);

        let length = panel.app().session.selection_path_length().unwrap();
        assert!((length - 420.0).abs() < 1e-6, "{length}");
        assert_eq!(undo_steps(&panel), steps + 1);
    }

    /// Without a length to set, the field is disabled and the panel says why.
    #[test]
    fn a_selection_without_a_length_disables_the_field() {
        let (mut panel, id) = panel();
        assert!(field(&panel).1);
        panel
            .app()
            .session
            .select(|_, sel| {
                sel.anchors.insert(id, [(0, 0), (0, 1)].into_iter().collect());
            })
            .unwrap();
        panel.frame();
        panel.frame();
        assert!(!field(&panel).1);
        assert!(panel.texts().iter().any(|(text, _)| text.contains("only some points of a path")), "{:?}", panel.texts());
        // The notice is a status region of its own, not one of the app's one-time announcements.
        let why = panel.app().session.selection_path_length().unwrap_err();
        assert!(panel.announces(&why), "the reason is announced: {:?}", panel.read_out());
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!field(&panel).1);
        assert!(panel.texts().iter().any(|(text, _)| text.contains("nothing selected")), "{:?}", panel.texts());
    }

    #[test]
    fn the_window_menu_command_shows_the_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        app.run("window.panel", json!({"panel": "Path Length"})).unwrap();
        assert!(crate::panel_docking::showing(&app.ui, ID));
        let panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, ID));
        assert!(panel.shows_role("Length", Role::SPIN_BUTTON), "{:?}", panel.read_out());
    }
}
