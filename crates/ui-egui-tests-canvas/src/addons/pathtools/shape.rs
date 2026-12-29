use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_tools::addons::{
    parametric_shape as tool,
    parametric_shape::{ParametricShape, read},
};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::addons::pathtools::shape::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    include!("../../../../ui-egui/src/tests/support/addons/pathtools/shape/tests.rs");

    #[test]
    fn slice_fields_are_available_for_shapes_that_slice() {
        for (kind, visible) in [("rectangle", true), ("ellipse", true), ("polygon", true), ("star", true), ("ring", true), ("gear", false)] {
            let panel = Panel::new(app(kind), show);
            assert_eq!(panel.shows("Slice Start"), visible, "{kind}");
            assert_eq!(panel.shows("Slice End"), visible, "{kind}");
            assert_eq!(panel.shows("Open Slice"), visible, "{kind}");
        }
    }

    #[test]
    fn open_slice_sets_the_next_shape_or_the_selected_one_in_one_undo_step() {
        let mut panel = Panel::new(app("ellipse"), show);
        let undo = undo_len(&panel.app());
        panel.click_role("Open Slice", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(panel.app().session.tool_options_of(tool::ID)["sliceOpen"], json!(true));
        assert_eq!(undo_len(&panel.app()), undo, "the next shape's option is no undo step");

        let (mut app, id) = app_with_shape("ellipse");
        app.run("addon.pathtools.shape.set", json!({"id": id.0, "sliceStart": 0, "sliceEnd": 90})).unwrap();
        let mut panel = Panel::new(app, show);
        let undo = undo_len(&panel.app());
        let open = |app: &VectorcraftApp| {
            let node = app.session.active().unwrap().doc.node(id).unwrap();
            (tool::read_drawn(node).unwrap().slice_open, node.path_data().unwrap().subpaths[0].closed)
        };
        assert_eq!(open(&panel.app()), (false, true));
        panel.click_role("Open Slice", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(open(&panel.app()), (true, false));
        assert_eq!(undo_len(&panel.app()), undo + 1);
        assert_eq!(panel.app().session.tool_options_of(tool::ID)["sliceOpen"], json!(false), "the next shape keeps its own");
        panel.click_role("Open Slice", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(open(&panel.app()), (false, true));
    }

    #[test]
    fn canceling_a_selected_shape_field_restores_the_shape_and_enter_is_one_undo_step() {
        for &(kind, label, _, text) in TYPED {
            for cancel in [false, true] {
                let (app, id) = app_with_shape(kind);
                let mut panel = Panel::new(app, show);
                let options = panel.app().session.tool_options_of(tool::ID);
                let doc = panel.app().session.active().unwrap().doc.clone();
                let before = shape_of(&panel.app(), id);
                let undo = undo_len(&panel.app());
                panel.click_role(label, Role::SPIN_BUTTON);
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(text);
                panel.frame();
                let proposed = shape_of(&panel.app(), id);
                assert_ne!(proposed, before, "{label} changes the shape while typing");
                if cancel {
                    panel.key(Key::Escape, Modifiers::NONE);
                } else {
                    panel.key(Key::Enter, Modifiers::NONE);
                }
                panel.frame();
                assert!(panel.shows(label), "{label}: the panel stays open");
                let app = panel.app();
                if cancel {
                    assert_eq!(shape_of(&app, id), before, "{label} restores the shape on Escape");
                    assert_eq!(app.session.active().unwrap().doc, doc, "{label}: Escape leaves the document as it was");
                    assert_eq!(undo_len(&app), undo, "{label}: Escape leaves no undo step");
                } else {
                    assert_eq!(shape_of(&app, id), proposed, "{label}: Enter keeps the edit");
                    assert_eq!(undo_len(&app), undo + 1, "{label}: the edit is one undo step");
                }
                assert_eq!(app.session.tool_options_of(tool::ID), options, "{label} leaves the tool's next shape alone");
            }
        }
    }

    #[test]
    fn a_selected_shape_field_left_empty_leaves_no_undo_step() {
        let (app, id) = app_with_shape("gear");
        let mut panel = Panel::new(app, show);
        let undo = undo_len(&panel.app());
        let before = shape_of(&panel.app(), id);
        panel.click_role("W", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("160");
        panel.frame();
        let typed = shape_of(&panel.app(), id);
        assert!((typed.width - 160.0).abs() < 1e-9, "W changes the shape while typing: {typed:?}");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.key(Key::Backspace, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let mut app = panel.app();
        assert_eq!(shape_of(&app, id), before, "an emptied field puts back the width from before the typing");
        assert_eq!(undo_len(&app), undo, "the shape is as it began, so no undo step is left");
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        assert_eq!(undo_len(&app), undo + 1, "the next edit is a step of its own");
    }

    #[test]
    fn canceling_a_selected_shape_kind_restores_the_shape_and_enter_is_one_undo_step() {
        for cancel in [false, true] {
            let (app, id) = app_with_shape("gear");
            let mut panel = Panel::new(app, show);
            let before = shape_of(&panel.app(), id);
            let undo = undo_len(&panel.app());
            panel.click_role("Shape", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.frame();
            let proposed = shape_of(&panel.app(), id);
            assert_ne!(proposed.kind, before.kind, "the highlighted entry previews the kind");
            panel.key(if cancel { Key::Escape } else { Key::Enter }, Modifiers::NONE);
            panel.frame();
            assert!(panel.shows("Shape"), "the panel stays open");
            let app = panel.app();
            if cancel {
                assert_eq!(shape_of(&app, id), before, "Escape restores the kind");
                assert_eq!(undo_len(&app), undo, "Escape leaves no undo step");
            } else {
                assert_eq!(shape_of(&app, id).kind, proposed.kind, "Enter keeps the kind");
                assert_eq!(undo_len(&app), undo + 1, "the choice is one undo step");
            }
        }
    }
}
