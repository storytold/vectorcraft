mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;

    #[test]
    fn the_narrow_filter_gallery_elides_a_long_word_and_shows_it_on_hover() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::tooltip::DELAY;

        const NAME: &str = "Underpainting";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        panel.room(egui::vec2(800.0, 600.0)).frame();
        panel.app().run("ui.effectGalleryDialog", json!({})).unwrap();
        panel.frame();
        panel.frame();

        let start = panel.painted("Cutout").into_iter().next().expect("the Artistic category opens with Cutout");
        let caption = (0..8)
            .find_map(|_| {
                if let Some((rect, _, elided)) = panel.painted_runs(NAME).into_iter().find(|(rect, clip, _)| clip.contains(rect.center())) {
                    assert!(elided, "the gallery cuts the word at the end of the line");
                    return Some(rect);
                }
                panel.scroll_at(start.center(), -90.0);
                None
            })
            .expect("Underpainting can scroll into view in the Artistic grid");

        let whole = |panel: &Panel| panel.painted_runs(NAME).iter().filter(|(_, _, elided)| !elided).count();
        let before = whole(&panel);
        panel.frame_with(vec![egui::Event::PointerMoved(caption.center())]);
        panel.advance(DELAY + 0.1);
        panel.frame();
        panel.frame();
        assert!(whole(&panel) > before, "hovering the elided caption shows the full word");
    }
}
