mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;

    /// The rows above the boxes, and the rows in the Copyright box, each share one label column, so their fields
    /// start at one x whatever the length of their own labels.
    #[test]
    fn file_info_fields_start_at_one_left_edge_in_each_block() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        panel.app().run("ui.fileInfoDialog", json!({})).unwrap();
        panel.frame();
        panel.frame();
        let top = [
            ("Document Title:", Role::TEXT_INPUT),
            ("Author:", Role::TEXT_INPUT),
            ("Author Title:", Role::TEXT_INPUT),
            ("Description:", Role::MULTILINE_TEXT_INPUT),
        ];
        let copyright =
            [("Copyright Status:", Role::COMBO_BOX), ("Copyright Notice:", Role::MULTILINE_TEXT_INPUT), ("Copyright Info URL:", Role::TEXT_INPUT)];
        for block in [&top[..], &copyright[..]] {
            let lefts: Vec<(&str, f32)> = block.iter().map(|(name, role)| (*name, panel.rect_role(name, *role).left())).collect();
            let (first, x) = lefts[0];
            for (name, left) in &lefts {
                assert!((left - x).abs() < 0.5, "{name} starts at x {left}, {first} at x {x}");
            }
        }
    }
}
