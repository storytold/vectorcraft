use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::separations::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    /// #6419: Edit › Assign Profile… and Color Settings… show the panel scrolled to its Color
    /// Settings section, which a window shorter than the panel (a floated panel stops at 320
    /// points) otherwise shows only after scrolling past the plates and Proof Setup. Once: the
    /// request is spent by the pass that read it.
    #[test]
    fn color_settings_and_assign_profile_scroll_the_color_settings_into_view() {
        const BPC: &str = "Use Black Point Compensation";
        const HEIGHT: f32 = 200.0;
        for id in ["edit.assignProfile", "edit.colorSettings"] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(300.0, HEIGHT));
            panel.frame();
            // The settings controls start below the view.
            assert!(panel.rect(BPC).top() >= HEIGHT, "the section starts below the view");
            panel.app().run(id, json!({})).unwrap();
            panel.frame();
            assert!(!panel.app().ui.color_settings_scroll, "{id}: the pass that read the request spent it");
            // The glide starts in a later pass, its clock starts when it leaves rest, and its aim is
            // worked out again from where the section was placed after each run; let it end.
            for _ in 0..4 {
                panel.advance(1.0);
                panel.frame();
            }
            panel.frame();
            let shown = panel.rect(BPC);
            assert!(panel.in_view(BPC) && shown.top() >= 0.0 && shown.bottom() <= HEIGHT, "{id} scrolls the section into the view: {shown:?}");
            // PLAN: the harness has no scroll driver, so "a later scroll to the top stays there" is
            // covered only as far as the spent request not scrolling again.
            panel.frame();
            assert_eq!(panel.rect(BPC), shown, "{id}: nothing scrolls it again");
        }
    }

    #[test]
    fn a_short_separations_panel_scrolls_to_the_color_settings_actions() {
        use craft::ui::testing::{Fixture, pointer};

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let mut fixture = Fixture::new(move |ui| show(&mut app, ui));
        fixture.room(egui::vec2(220.0, 320.0)).settle();
        let at = |fixture: &Fixture, name| fixture.by_label(name).unwrap().rect;
        assert!(at(&fixture, "Load Profile…").top() >= 320.0, "Color Settings starts below the view");
        for _ in 0..6 {
            fixture.frame(vec![pointer::moved(egui::pos2(120.0, 250.0)), pointer::wheel(-300.0)]).settle();
        }
        for name in ["Load Profile…", "Gamut Check"] {
            let rect = at(&fixture, name);
            assert!(rect.top() >= 0.0 && rect.bottom() <= 320.0, "{name} scrolls into the view: {rect:?}");
        }
    }

    #[test]
    fn tab_reaches_color_settings_before_any_manual_scroll() {
        use craft::ui::testing::Fixture;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let mut fixture = Fixture::new(move |ui| show(&mut app, ui));
        fixture.room(egui::vec2(300.0, 120.0)).settle();
        let focused_gamut_check = |fixture: &Fixture| fixture.tree().name_of(fixture.tree().focused_key()) == Some("Gamut Check");
        for _ in 0..32 {
            fixture.key(egui::Key::Tab, egui::Modifiers::NONE).settle();
            if focused_gamut_check(&fixture) {
                break;
            }
        }
        assert!(focused_gamut_check(&fixture));
        let gamut = fixture.by_label("Gamut Check").unwrap().rect;
        assert!(gamut.top() >= 0.0 && gamut.bottom() <= 120.0, "focused action scrolls into the view: {gamut:?}");
    }
}
