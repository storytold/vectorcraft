use serde_json::json;
use vectorcraft_tools::distort::perspective::widget::WidgetCorner;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::{panel_harness::Panel, picks::dialogs};
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn open_options(panel: &mut Panel) {
        panel.app().run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
        panel.frame();
    }

    #[test]
    fn perspective_grid_options_show_and_apply_widget_preferences() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.perspective_widget.position = WidgetCorner::BottomRight;
        let mut panel = Panel::new(app, dialogs);
        open_options(&mut panel);

        assert_eq!(panel.value_role("Widget Position", Role::COMBO_BOX).as_deref(), Some("Bottom Right"));
        panel.click_role("Widget Position", Role::COMBO_BOX);
        panel.click("Top Right");
        panel.click("Intersection of Gridlines");
        panel.click("OK");
        let saved = panel.app().session.prefs.perspective_widget;
        assert_eq!(saved.position, WidgetCorner::TopRight);
        assert!(!saved.gridline_intersection);

        open_options(&mut panel);
        assert_eq!(panel.value_role("Widget Position", Role::COMBO_BOX).as_deref(), Some("Top Right"));
        panel.click("Show Active Plane Widget");
        panel.click("Cancel");
        assert_eq!(panel.app().session.prefs.perspective_widget, saved);
    }
}
