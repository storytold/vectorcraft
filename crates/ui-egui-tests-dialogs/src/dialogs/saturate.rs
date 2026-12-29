use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::saturate::*;

mod tests {
    use craft::ui::dialog::dialog_id;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;
    use crate::dialogs::host;

    #[test]
    fn commits_without_a_drawn_frame_as_one_step() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        *app.ui_ctx_mut() = Some(ctx.clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"color": "#cc6666"})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();
        open(&mut app);
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(&ctx, dialog_id(KIND), "intensity", json!(-100))).unwrap();
        // OK in the frame the value was set, with no drawn pass of the dialog: still one undo step.
        dialogs.with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
        host::pump(&mut app, &ctx);
        let st = app.session.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        let c = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint().color().unwrap();
        assert!(c.to_hsb()[1] < 1e-3, "fully desaturated");
    }

    #[test]
    fn the_intensity_slider_has_one_caption() {
        use crate::tests::panel_harness::Panel;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        open(&mut *panel.app());
        panel.frame();
        panel.frame();
        let captions: Vec<String> = panel.texts().into_iter().map(|(text, _)| text).filter(|text| text.contains("Intensity")).collect();
        assert_eq!(captions.len(), 1, "one Intensity caption, got {captions:?}");
    }
}
