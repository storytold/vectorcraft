use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::saturate::*;

mod tests {
    use vectorcraft_engine::Session;

    use super::*;

    #[test]
    fn the_intensity_slider_has_one_caption() {
        use crate::tests::panel_harness::Panel;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        let captions: Vec<String> = panel.texts().into_iter().map(|(text, _)| text).filter(|text| text.contains("Intensity")).collect();
        assert_eq!(captions.len(), 1, "one Intensity caption, got {captions:?}");
    }
}
