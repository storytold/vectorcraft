pub(crate) use vectorcraft_ui_egui::addons::color::nearest::*;

mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::COMMAND;
    use crate::{VectorcraftApp, menus};

    #[test]
    fn find_nearest_swatch_draws_its_matches_and_buttons() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff8000", "global": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff8010"})).unwrap();
        let mut p = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
        menus::invoke(&mut p.app(), COMMAND, serde_json::Value::Null);
        p.frame();
        p.frame();
        for name in ["Brand", "Apply", "Cancel"] {
            assert!(p.shows(name), "{name} is drawn");
        }
    }
}
