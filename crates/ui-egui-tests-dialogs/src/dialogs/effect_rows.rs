mod tests {
    use super::super::tests_warp::{json_fields, set};
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::dialog::DialogId;
    use egui::{Key, Modifiers, Ui};
    use serde_json::{Value, json};
    use vectorcraft_doc::NodeId;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/effect_rows/tests.rs");

    /// Crystallize's Cell Size goes from 3 to 300 points: a size typed past an end becomes that end, which the live
    /// preview draws and OK stores, and `ui.dialog.set` is refused.
    #[test]
    fn a_distance_typed_past_its_range_becomes_the_nearer_end() {
        const CRYSTALLIZE: &str = "pixelate.crystallize";
        let (mut panel, dialog, id) = open(CRYSTALLIZE);
        for (text, end) in [("900", 300.0), ("1", 3.0)] {
            panel.click_role("Cell Size", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(text);
            panel.key(Key::Tab, Modifiers::NONE);
            assert_eq!(json_fields(&panel.app(), dialog)["cellSize"].as_f64(), Some(end), "{text} typed");
            assert_eq!(live(&panel, id, CRYSTALLIZE)["cellSize"].as_f64(), Some(end), "{text} in the preview");
        }
        assert!(refuses(&panel, dialog, "cellSize", 301.0));
        assert!(refuses(&panel, dialog, "cellSize", 2.0));
        set(&panel.app(), dialog, "cellSize", json!(300.0));
        panel.frame();
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog));
        assert_eq!(live(&panel, id, CRYSTALLIZE)["cellSize"].as_f64(), Some(300.0));
    }

    /// A tile that Scale Strokes & Effects took past its range can be set up to the size reached and no further. The
    /// same number stored without that record leaves the documented range.
    #[test]
    fn a_scaled_tile_keeps_the_sizes_up_to_the_one_reached() {
        const MOSAIC: &str = "texture.mosaicTiles";
        let (mut panel, _) = saved(MOSAIC, &json!({"tileSize": 240.0, "_scaled": {"tileSize": 240.0}}));
        let dialog = edit(&mut panel, MOSAIC);
        assert!(!refuses(&panel, dialog, "tileSize", 200.0));
        assert!(refuses(&panel, dialog, "tileSize", 241.0));
        let (mut panel, _) = saved(MOSAIC, &json!({"tileSize": 240.0}));
        let dialog = edit(&mut panel, MOSAIC);
        assert!(refuses(&panel, dialog, "tileSize", 200.0));
        assert!(!refuses(&panel, dialog, "tileSize", 100.0));
    }
}
