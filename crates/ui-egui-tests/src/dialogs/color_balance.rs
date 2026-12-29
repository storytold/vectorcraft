use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::color_balance::*;

mod tests {
    use vectorcraft_engine::Session;

    use super::*;

    /// With another drawing in front, the channel rails keep showing their colors through the profile of the drawing the
    /// dialog opened on.
    #[test]
    fn channel_rails_show_through_their_own_drawings_profile() {
        use crate::tests::panel_harness::{Panel, behind_an_srgb_drawing, previews_of};
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::color_balance::tests::channel_rails_show_through_their_own_drawings_profile") {
            return;
        }
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open(&mut panel.app());
        let full_red = Color::rgb(1.0, 0.5, 0.5);
        let [own, front] = behind_an_srgb_drawing(&mut panel.app(), full_red);
        panel.frame();
        panel.frame();
        assert_eq!([own, front].map(|color| previews_of(&mut panel, color)), [1, 0], "the end of the Red rail");
    }
}
