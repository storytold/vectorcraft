use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::Services;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    #[test]
    fn the_material_tiles_share_the_width_of_the_panel() {
        use craft::ui::contract::Role;

        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.rotate", "params": {"rotationX": 0, "rotationY": 0, "rotationZ": 0}})).unwrap();
        *app.three_d_page_mut() = "materials".into();
        let mut panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, crate::panels::three_d::ID));
        let mut tiles = |width: f32| {
            panel.room(egui::vec2(width, 2400.0));
            panel.frame();
            panel.frame();
            ["Matte", "Plastic"].map(|name| panel.rect_role(name, Role::LIST_BOX_OPTION))
        };
        let [matte, plastic] = tiles(250.0);
        assert!(matte.right() <= plastic.left() && matte.top() == plastic.top(), "two tiles share a line: {matte:?} {plastic:?}");
        let width = matte.width() * 1.2;
        let [matte, plastic] = tiles(width);
        assert!(matte.bottom() <= plastic.top() && matte.right() <= width, "one tile to a line: {matte:?} {plastic:?}");
    }

    #[test]
    fn a_narrow_material_dock_scrolls_to_its_library_controls() {
        let dir = vectorcraft_testkit::TempDir::new("narrow-material-dock");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.material_library_dir = Some(dir.to_string_lossy().into_owned());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.rotate", "params": {"rotationX": 0, "rotationY": 0, "rotationZ": 0}})).unwrap();
        *app.three_d_page_mut() = "materials".into();
        let mut panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, crate::panels::three_d::ID));
        let dock_height = 200.0;
        panel.room(egui::vec2(250.0, dock_height));
        panel.frame();
        panel.frame();
        let visible = |panel: &Panel, name: &str| {
            if !panel.shows(name) {
                return false;
            }
            let rect = panel.rect(name);
            rect.top() >= 0.0 && rect.bottom() <= dock_height && panel.in_view(name)
        };
        assert!(!visible(&panel, "Import…"), "the narrow dock needs scrolling to reach the import row");
        for _ in 0..60 {
            panel.scroll_at(egui::pos2(225.0, 100.0), -45.0);
            for _ in 0..4 {
                panel.frame();
            }
            if visible(&panel, "Import…") && visible(&panel, "New Material") {
                break;
            }
        }
        assert!(visible(&panel, "Import…"), "the material import row must be reachable by scrolling the dock body");
        assert!(visible(&panel, "New Material"), "the material creation button must be fully visible too");
        panel.click("New Material");
        assert!(panel.app().session.doc().unwrap().doc.material("Material 1").is_some());
    }
}
