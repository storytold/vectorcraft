use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::repeater_style::open};

pub(crate) mod adjustment;

mod tests {
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;
    use crate::tests::panel_harness::Panel;

    include!("../../../ui-egui/src/tests/support/dialogs/repeater_style/tests.rs");

    fn option(panel: &Panel, key: &str) -> Value {
        panel.app().session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0][key].clone()
    }

    /// Types `text` into Minimum Separation and leaves the field with Tab. Enter would also press the dialog's Close.
    fn type_separation(panel: &mut Panel, text: &str) {
        panel.click_role("Minimum Separation", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
    }

    /// Where Close, the first and last buttons of the source row, Randomize Sources and Minimum Separation are, once
    /// the dialog has taken its size.
    fn rects(panel: &mut Panel) -> Vec<egui::Rect> {
        for _ in 0..3 {
            panel.frame();
        }
        let buttons = ["Close", "Add Symbol", "Move Later", "Randomize Sources"].map(|name| (name, Role::BUTTON));
        buttons.into_iter().chain([("Minimum Separation", Role::SPIN_BUTTON)]).map(|(name, role)| panel.rect_role(name, role)).collect()
    }

    /// Selecting a source turns on the buttons that act on it and moves no control of the dialog (#13886).
    #[test]
    fn selecting_a_source_keeps_the_dialog_in_place() {
        let mut panel = dialog();
        let before = rects(&mut panel);
        assert_eq!(source_buttons(&panel), [false; 4], "no source is selected");
        panel.click("First");
        assert_eq!(rects(&mut panel), before);
        assert_eq!(source_buttons(&panel), [false, true, false, true], "no symbol is chosen, and the first source is selected");
        panel.click_role("Move Later", Role::BUTTON);
        assert_eq!(rects(&mut panel), before);
        assert_eq!(source_buttons(&panel), [false, true, true, false], "the source is the last one now");
    }

    /// Randomize Sources and Minimum Separation stay, dimmed until Selection and Geometry read them.
    #[test]
    fn the_seed_and_separation_controls_stay_and_dim_while_they_do_nothing() {
        let mut panel = dialog();
        let before = rects(&mut panel);
        let undo = steps(&panel);
        let enabled =
            |panel: &Panel| (panel.enabled_role("Randomize Sources", Role::BUTTON), panel.enabled_role("Minimum Separation", Role::SPIN_BUTTON));
        assert_eq!(enabled(&panel), (false, false), "all sources on a grid");
        panel.click_role("Randomize Sources", Role::BUTTON);
        type_separation(&mut panel, "5");
        assert_eq!(steps(&panel), undo, "a dimmed control changes nothing");

        panel.app().run("object.repeater.options", json!({"sourceSelection": "random"})).unwrap();
        assert_eq!(rects(&mut panel), before);
        assert_eq!(enabled(&panel), (true, false));
        let seed = option(&panel, "sourceSeed").as_u64().unwrap();
        panel.click_role("Randomize Sources", Role::BUTTON);
        panel.frame();
        assert_eq!(option(&panel, "sourceSeed").as_u64(), Some(seed + 1));

        panel.app().run("object.repeater.options", json!({"geometry": "halton"})).unwrap();
        assert_eq!(rects(&mut panel), before);
        assert_eq!(enabled(&panel), (true, true));
        type_separation(&mut panel, "5");
        assert_eq!(option(&panel, "scatterOptions")["minimumSeparation"], json!(5.0));
    }
}
