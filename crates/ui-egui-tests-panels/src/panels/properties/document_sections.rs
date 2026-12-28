use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;

    /// In a panel too short for every section, the sections below the fold still register their controls, so Tab
    /// and a screen reader reach them before the panel scrolls.
    #[test]
    fn sections_below_the_fold_keep_their_controls() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        panel.room(egui::vec2(300.0, 200.0));
        panel.frame();
        panel.frame();
        for name in ["Keyboard Increment", "Constrain Angle", "Scale Strokes & Effects", "Snap to Grid"] {
            assert!(panel.shows(name), "the panel registers {name:?} below the fold");
            assert!(panel.rect(name).top() > 200.0, "{name:?} is below the fold of a 200 pt panel");
        }
    }
}
