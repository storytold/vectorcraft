use craft::ui::{
    dialog::DialogId,
    patterns::form_dialogs::{FieldValue, HostedParamDialog},
};
use serde_json::{Value, json};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::transform_each::pump};

pub(crate) use vectorcraft_ui_egui::testing::steps::dialogs::transform_each::{EACH_KEY, open};

mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/transform_each/tests.rs");

    #[test]
    fn move_field_uses_the_document_canvas_limit() {
        use egui::{Event, Key, Modifiers, accesskit::Role};

        // The document's canvas when the dialog opens, and the one it has when the field is typed in.
        let entered_move = |canvas: &str, then: &str| {
            let (mut app, _) = square_app();
            app.session.execute("document.setup", &json!({"canvas": canvas})).unwrap();
            let mut h = start(app);
            open(h.state_mut());
            set(&mut h, "preview", json!(false));
            h.run_steps(2);
            h.state_mut().session.execute("document.setup", &json!({"canvas": then})).unwrap();
            h.run_steps(2);
            h.get_by_role_and_label(Role::SpinButton, "Move Horizontal:").click();
            h.run_steps(2);
            h.key_press_modifiers(Modifiers::COMMAND, Key::A);
            h.run_steps(1);
            h.input_mut().events.push(Event::Text("1800000000 pt".into()));
            h.run_steps(2);
            h.key_press(Key::Tab);
            h.run_steps(2);

            number(&h, "moveH")
        };
        assert_eq!(entered_move("standard", "standard"), 1.0e7);
        assert_eq!(entered_move("infinite", "infinite"), 1.8e9);
        assert_eq!(entered_move("standard", "infinite"), 1.8e9, "the limit follows the canvas");
        assert_eq!(entered_move("infinite", "standard"), 1.0e7, "the limit follows the canvas");
    }

    /// Automation's numbers stay within the limits of the fields, and Move's follows the canvas as the field's does.
    #[test]
    fn set_refuses_a_number_past_the_limit_of_its_field() {
        let (app, _) = square_app();
        let mut h = start(app);
        open(h.state_mut());
        set(&mut h, "preview", json!(false));
        h.run_steps(2);
        let refused = |h: &Harness, key: &str, value: Value| {
            let (ctx, id) = (h.ctx.clone(), id(h));
            let answer = h.state().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value.clone()));
            assert_eq!(answer, Err(format!("`{key}` can't take {value}")));
        };
        for (key, value) in [
            ("moveH", json!(2.0e7)),
            ("moveV", json!("-20000000 pt")),
            ("scaleH", json!(100_001)),
            ("scaleV", json!("-100001")),
            ("absH", json!(1.1e7)),
            ("absV", json!(-1.1e7)),
        ] {
            refused(&h, key, value);
        }
        assert_eq!(["moveH", "moveV", "scaleH", "scaleV"].map(|key| number(&h, key)), [0.0, 0.0, 100.0, 100.0]);
        set(&mut h, "moveV", json!(-1.0e7));
        set(&mut h, "scaleH", json!("50\n"));
        assert_eq!((number(&h, "moveV"), number(&h, "scaleH")), (-1.0e7, 50.0));

        // A request sees the canvas a request before it set, with no frame between them.
        let mut on_canvas = |canvas: &str, value: f64| {
            let app = h.state_mut();
            app.session.execute("document.setup", &json!({"canvas": canvas})).unwrap();
            crate::testing::control_reply(app, "ui.dialog.set", json!({"field": "moveH", "value": value}))
        };
        let taken = on_canvas("infinite", 1.8e9);
        assert_eq!(taken["ok"], true, "{taken}");
        let past = on_canvas("infinite", 2.1e9);
        assert_eq!(past["error"], "`moveH` can't take 2100000000.0", "{past}");
        let past = on_canvas("standard", 1.8e9);
        assert_eq!(past["error"], "`moveH` can't take 1800000000.0", "{past}");
        assert_eq!(number(&h, "moveH"), 1.8e9, "a refused value leaves the one before");
    }

    #[test]
    fn preview_and_ok_stay_on_the_opening_document() {
        let (mut h, first) = open_with_two_documents();
        set(&mut h, "moveH", json!(45));
        h.run_steps(2);
        assert!(h.state().session.in_interaction(), "the opening document has a preview");

        h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
        let other = h.state().session.doc().unwrap().doc.clone();
        set(&mut h, "moveH", json!(100));
        h.run_steps(2);
        assert_eq!(h.state().session.doc().unwrap().doc, other, "Preview must leave the other document unchanged");
        assert!(!h.state().session.in_interaction());
        confirm(&mut h);
        assert_eq!(h.state().session.doc().unwrap().doc, other, "OK must leave the other document unchanged");
        assert!(h.state().transform_each_id().is_some(), "the draft is still open");

        h.state_mut().run("document.activate", json!({"index": 0})).unwrap();
        confirm(&mut h);
        let doc = &h.state().session.doc().unwrap().doc;
        assert!((doc.node(first).unwrap().geometric_bounds().unwrap().x0 - 120.0).abs() < 1e-6);
    }

    #[test]
    fn cancel_keeps_the_other_documents_gesture_active() {
        let (mut h, _) = open_with_two_documents();
        set(&mut h, "moveH", json!(45));
        h.run_steps(2);
        assert!(h.state().session.in_interaction());
        h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
        let app = h.state_mut();
        app.session.begin_interaction("Another gesture").unwrap();
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        let other = app.session.doc().unwrap().doc.clone();

        let (ctx, id) = (h.ctx.clone(), id(&h));
        assert!(h.state().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        h.run_steps(3);
        assert_eq!(h.state().session.doc().unwrap().doc, other, "Cancel preserves the other document's gesture");
        assert!(h.state().session.in_interaction());
    }

    #[test]
    fn switching_back_preserves_a_gesture_that_started_after_the_preview() {
        let (mut h, _) = open_with_two_documents();
        set(&mut h, "moveH", json!(45));
        h.run_steps(2);
        assert!(h.state().session.in_interaction());
        let app = h.state_mut();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.session.begin_interaction("Another gesture").unwrap();
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        let gesture = app.session.doc().unwrap().doc.clone();

        set(&mut h, "moveH", json!(100));
        h.run_steps(2);
        confirm(&mut h);

        assert_eq!(h.state().session.doc().unwrap().doc, gesture, "Preview and OK leave the newer gesture alone");
        assert!(h.state().session.in_interaction());
        let (ctx, id) = (h.ctx.clone(), id(&h));
        assert!(h.state().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        h.run_steps(2);
        assert_eq!(h.state().session.doc().unwrap().doc, gesture, "Cancel also leaves the newer gesture alone");
        assert!(h.state().session.in_interaction());
    }

    /// After File > Revert the draft neither previews on nor commits to the restored square, and OK
    /// is refused; reopened, the dialog applies again.
    #[test]
    fn transform_each_refuses_its_draft_after_file_revert() {
        let (mut h, square, _dir) = open_on_a_saved_document("transform-each-revert");
        set(&mut h, "moveH", json!(45));
        h.run_steps(2);
        assert!(h.state().session.in_interaction(), "the draft previews before the revert");

        revert_and_reselect(&mut h);
        let restored = h.state().session.doc().unwrap().doc.clone();
        let undo = h.state().session.doc().unwrap().history.undo.len();
        set(&mut h, "moveH", json!(60));
        h.run_steps(2);
        assert_eq!(h.state().session.doc().unwrap().doc, restored, "Preview must leave the restored square unchanged");
        confirm(&mut h);
        assert_eq!(h.state().session.doc().unwrap().doc, restored, "OK must leave the restored square unchanged");
        assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo, "OK must record no undo step");
        assert!(h.state().transform_each_id().is_some(), "the dialog stays open with the refusal");
        assert_refused_for_the_revert(&h);

        let (ctx, dialog) = (h.ctx.clone(), id(&h));
        assert!(h.state().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        h.run_steps(3);
        assert_eq!(h.state().session.doc().unwrap().doc, restored, "Cancel must leave the restored square unchanged");
        open(h.state_mut());
        h.run_steps(2);
        set(&mut h, "moveH", json!(30));
        confirm(&mut h);
        assert!(h.state().transform_each_id().is_none(), "the reopened dialog applies");
        let x0 = h.state().session.doc().unwrap().doc.node(square).unwrap().geometric_bounds().unwrap().x0;
        assert!((x0 - 50.0).abs() < 1e-6, "the reopened dialog moves the restored square, x0 is {x0}");
        assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
    }

    /// Every open document with its undo depth.
    fn documents(h: &Harness) -> Vec<(std::sync::Arc<vectorcraft_doc::Document>, usize)> {
        h.state().session.documents().iter().map(|doc| (doc.doc.clone(), doc.history.undo.len())).collect()
    }

    /// Presses Copy, then checks over several frames that the dialog stays open with `reason` shown
    /// under the rows and that no document changed.
    fn assert_copy_refused(h: &mut Harness, reason: &str) {
        let before = documents(h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
        // The press, the refusal and the pass that draws it.
        h.run_steps(3);
        for frame in 0..4 {
            h.run_steps(1);
            assert!(h.state().transform_each_id().is_some(), "the dialog stays open, frame {frame}");
            let id = id(h);
            let held = h.state().dialogs().unwrap().with(|host| host.held_state(id));
            assert!(
                matches!(&held, Some(craft::ui::dialog::HeldOk::Refused(shown)) if shown.as_str() == reason),
                "Copy is refused with {reason:?} on frame {frame}, the held state is {held:?}"
            );
            assert!(h.query_by_label_contains(reason).is_some(), "the reason shows under the rows on frame {frame}");
            assert!(documents(h) == before, "a refused Copy changes no document and records no undo step, frame {frame}");
        }
    }

    /// Asserts that a press of Copy copies the selection of the active document once, as one undo step.
    fn assert_copy_applies(h: &mut Harness) {
        let st = h.state().session.doc().unwrap();
        let (count, undo) = (st.doc.layers[0].children().unwrap().len(), st.history.undo.len());
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
        h.run_steps(4);
        assert!(h.state().transform_each_id().is_none(), "Copy closes the dialog");
        let st = h.state().session.doc().unwrap();
        assert_eq!(st.doc.layers[0].children().unwrap().len(), count + 1, "Copy adds a copy of the square");
        assert_eq!(st.history.undo.len(), undo + 1, "Copy is one undo step");
    }

    /// Copy from another document is refused with its reason, which stays shown; back on the
    /// opening document, Copy applies.
    #[test]
    fn a_refused_copy_keeps_showing_switch_back() {
        let (mut h, _) = open_with_two_documents();
        set(&mut h, "preview", json!(false));
        set(&mut h, "moveH", json!(100));
        h.run_steps(2);
        h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
        assert_copy_refused(&mut h, "switch back to the document where Transform Each was opened");

        h.state_mut().run("document.activate", json!({"index": 0})).unwrap();
        h.run_steps(2);
        assert_copy_applies(&mut h);
    }

    /// Copy after the opening document closed is refused with its reason, which stays shown.
    #[test]
    fn a_refused_copy_keeps_showing_that_the_document_closed() {
        let (mut h, _) = open_with_two_documents();
        set(&mut h, "preview", json!(false));
        set(&mut h, "moveH", json!(100));
        h.run_steps(2);
        h.state_mut().session.execute("file.close", &json!({"index": 0})).unwrap();
        h.run_steps(2);
        assert_copy_refused(&mut h, "the document where Transform Each was opened has closed");
    }

    /// Copy during an edit that started after the preview is refused with its reason, which stays
    /// shown; once the edit ends, Copy applies.
    #[test]
    fn a_refused_copy_keeps_showing_finish_the_active_edit() {
        let (mut h, _) = open_with_two_documents();
        set(&mut h, "moveH", json!(45));
        h.run_steps(2);
        let app = h.state_mut();
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.session.begin_interaction("Another gesture").unwrap();
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        h.run_steps(2);
        assert_copy_refused(&mut h, "finish the active edit before applying Transform Each");
        assert!(h.state().session.in_interaction(), "the other edit goes on");

        h.state_mut().session.cancel_interaction().unwrap();
        h.run_steps(2);
        assert_copy_applies(&mut h);
    }

    /// #1732: the Copy button transforms a copy of each object, in one undo step, and Transform
    /// Again makes a further copy; there is no Copy checkbox.
    #[test]
    fn the_copy_button_transforms_a_copy_of_each_object() {
        let (app, id) = square_app();
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut h = start(app);
        open(h.state_mut());
        h.run_steps(2);
        set(&mut h, "moveH", json!(100));
        h.run_steps(2);
        assert!(h.query_by_role_and_label(egui::accesskit::Role::CheckBox, "Copy").is_none(), "no Copy checkbox");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
        h.run_steps(4);
        let app = h.state_mut();
        assert!(app.transform_each_id().is_none(), "Copy closes the dialog");
        let xs = |app: &VectorcraftApp| {
            let st = app.session.doc().unwrap();
            let mut xs: Vec<f64> = st.doc.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0.round()).collect();
            xs.sort_by(f64::total_cmp);
            xs
        };
        assert_eq!(xs(app), vec![20.0, 120.0], "the square stays, its copy moved 100 pt");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        assert!(app.session.doc().unwrap().doc.node(id).is_some());
        app.run("object.transformAgain", json!({})).unwrap();
        assert_eq!(xs(app), vec![20.0, 120.0, 220.0], "Transform Again copies once more");
        open(h.state_mut());
        h.run_steps(2);
        confirm(&mut h);
        assert_eq!(h.state().session.doc().unwrap().doc.layers[0].children().unwrap().len(), 3, "a plain OK after Copy does not copy");
        h.ctx.forget_all_images();
    }
}
