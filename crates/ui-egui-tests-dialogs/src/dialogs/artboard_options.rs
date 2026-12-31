use craft::ui::dialog::{DialogId, dialog_id};
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::artboard_options::*;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/artboard_options/tests.rs");

    #[test]
    fn fractional_artboard_lengths_show_their_full_unit_suffix() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = app();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1100.0));
        open(&mut panel.app()).unwrap();
        set(&panel.app(), &[("x", json!(1234.5678)), ("y", json!(567.8901))]).unwrap();
        panel.frame();
        panel.frame();
        let shapes = panel.clipped_shapes();
        for label in ["Width:", "Height:", "X:", "Y:"] {
            let value = panel.value_role(label, Role::SPIN_BUTTON).unwrap();
            assert!(value.ends_with("mm"), "{label}: {value}");
            let whole = shapes.iter().any(|(clip, shape)| match shape {
                egui::Shape::Text(text) if text.galley.text() == value.as_str() => clip.expand(0.5).contains_rect(text.visual_bounding_rect()),
                _ => false,
            });
            assert!(whole, "the full {label} value {value} fits its visible field");
        }
    }

    #[test]
    fn accepted_width_and_pixel_aspect_commit_before_ok_and_cancel_remains_safe() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        for (label, typed, blur, cancel) in [
            ("Width:", "300", true, false),
            ("Width:", "300", false, false),
            ("Width:", "300", true, true),
            ("Video Ruler Pixel Aspect Ratio:", "1.75", true, false),
        ] {
            let app = app();
            let document = app.session.active().unwrap().doc.clone();
            let undo = undo_len(&app);
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1100.0, 1100.0));
            open(&mut panel.app()).unwrap();
            panel.frame();
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(&crate::tests::regional_text(typed));
            if blur {
                panel.key(Key::Tab, Modifiers::NONE);
            }
            panel.click(if cancel { "Cancel" } else { "OK" });
            panel.frame();
            assert!(!is_open(&panel.app()));
            if cancel {
                assert_eq!(panel.app().session.active().unwrap().doc, document);
                assert_eq!(undo_len(&panel.app()), undo);
            } else {
                {
                    let app = panel.app();
                    let artboard = &app.session.active().unwrap().doc.artboards[0];
                    if label == "Width:" {
                        assert_eq!(artboard.rect.width(), 300.0, "OK receives a focused field's accepted value in the same pass");
                        assert_eq!(artboard.rect.height(), 150.0);
                    } else {
                        assert_eq!(artboard.video_ruler_pixel_aspect_ratio, 1.75);
                    }
                    assert_eq!(undo_len(&app), undo + 1);
                }
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, document);
            }
        }
    }
}
