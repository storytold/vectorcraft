use craft::ui::runtime::env::Env;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::three_d::open};

pub(crate) use vectorcraft_ui_egui::testing::steps::dialogs::three_d::with_fields;

mod drawing_tests {
    use craft::ui::dialog::StackDialog as _;
    use serde_json::json;
    use vectorcraft_doc::NodeId;
    use vectorcraft_effects::EXTRUDE;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/drawing_tests.rs");

    #[test]
    fn three_d_ownership_preview_off_preserves_another_drawings_interaction() {
        let (mut app, _) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        let other = second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let ctx = app.ui_ctx().clone().unwrap();
        with_fields(&mut app, |dialog| dialog.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
        frame(&mut app);
        assert!(app.session.in_interaction());
        assert!(app.session.active().unwrap().doc == before);
        assert!(applied(&app, other).is_empty());
    }
}

mod place_tests {
    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/place_tests.rs");

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_on_the_resize_frame() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 900.0));
        h.set("__page", json!("object"));
        let initial_width = dialog_rect(&h).width();
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        // Check the resize frame before an extra pass can correct its layout.
        h.fixture.ctx().options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
        for width in [1920.0, 1440.0] {
            h.fixture.room(egui::vec2(width, 900.0)).frame(Vec::new());
            let dialog = dialog_rect(&h);
            assert!(dialog.width() <= line + 0.5, "at {width} points the dialog {dialog:?} exceeds the {line}-point line");
            assert!(dialog.width() + 0.5 >= initial_width, "at {width} points the dialog {dialog:?} is squeezed from {initial_width}");
            assert_footer_inside(&h, dialog, effect, "object");
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_before_canvas_layout() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = localized_drawing();
        {
            let mut app = h.app();
            app.adopt_context(h.fixture.ctx());
            assert!(app.canvas_view().is_none(), "the canvas has not laid out");
            app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        }
        h.settle();
        h.set("__page", json!("object"));
        let dialog = dialog_rect(&h);
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        assert!(dialog.width() <= line + 0.5, "the dialog {dialog:?} exceeds the {line}-point line");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_width_cap_in_a_narrow_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(500.0, 900.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.width() <= window.width() * 0.8 + 0.5, "the dialog {dialog:?} exceeds its width cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_height_cap_in_a_short_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 600.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.height() <= window.height() * 0.9 + 0.5, "the dialog {dialog:?} exceeds its height cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }
}

pub(crate) mod tests_support;

mod unchanged_tests {
    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/unchanged_tests.rs");

    #[test]
    fn unchanged_three_d_dialog_approval_keeps_the_exact_document_and_history() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                let mut h = existing_effect(effect);
                let (document, undo, revision) = {
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    (st.doc.clone(), st.history.undo.len(), st.revision)
                };
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                h.ok();
                let app = h.app();
                let st = app.session.active().unwrap();
                assert_eq!(st.history.undo.len(), undo, "unchanged approval adds no Undo (effect={effect}, preview={preview})");
                assert_eq!(st.doc, document, "unchanged approval preserves the exact stored effect");
                assert_eq!(st.revision, revision, "unchanged preview and approval do not change the revision");
            }
        }
    }

    #[test]
    fn unchanged_three_d_dialog_preview_cancel_and_ok_record_no_action_steps() {
        let effect = vectorcraft_effects::CLASSIC_EXTRUDE;
        for preview in [false, true] {
            for accept in [false, true] {
                let mut h = existing_effect(effect);
                let start = h.app().session.journal.len();
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                if accept {
                    h.ok();
                } else {
                    h.cancel();
                }
                assert!(
                    h.app().session.journal_for_action(start).is_empty(),
                    "unchanged dialog adds no recorded step (preview={preview}, accept={accept})"
                );
            }
        }
    }

    #[test]
    fn three_d_dialog_changed_options_commit_once_or_cancel() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                for accept in [false, true] {
                    let mut h = existing_effect(effect);
                    let (document, undo, start) = {
                        let app = h.app();
                        let st = app.session.active().unwrap();
                        (st.doc.clone(), st.history.undo.len(), app.session.journal.len())
                    };
                    h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                    h.settle();
                    h.set("preview", json!(preview));
                    h.set("rotationX", json!(25.0));
                    if accept {
                        h.ok();
                        {
                            let app = h.app();
                            let st = app.session.active().unwrap();
                            assert_eq!(st.history.undo.len(), undo + 1, "a changed approval saves once");
                            assert_ne!(st.doc, document);
                            assert_eq!(app.session.journal_for_action(start).len(), 1, "only the committed change records an action step");
                        }
                        h.app().run("edit.undo", json!({})).unwrap();
                    } else {
                        h.cancel();
                        assert!(h.app().session.journal_for_action(start).is_empty(), "cancel records no action step");
                    }
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    assert_eq!(st.doc, document, "Cancel and Undo restore the exact effect");
                    assert_eq!(st.history.undo.len(), undo);
                }
            }
        }
    }
}
