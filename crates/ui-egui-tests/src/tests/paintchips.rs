//! The Fill/Stroke chips (Control bar, Properties), their swatch and mixer popovers, the Transform
//! link and the Recolor quick action (M3.51).

use craft::ui::contract::Role;
use egui::Modifiers;
use serde_json::json;
use vectorcraft_engine::Session;

use super::panel_harness::Panel;
use crate::{VectorcraftApp, panels};

include!("../../../ui-egui/src/tests/support/tests/paintchips.rs");

/// The Fill chip's Color view reserves room for a full Recent Colors list before the first spectrum pick, so picking
/// colors keeps the pop-up's size and leaves every chip fully visible.
#[test]
fn the_color_mixer_keeps_its_size_while_recent_colors_fill() {
    let mut panel = Panel::new(app(), panels::properties::show);
    open_mixer(&mut panel, "Fill");
    panel.frame();
    assert!(panel.app().session.recent_colors.is_empty(), "the mixer starts without recent colors");
    let opened = panel.rect_role("Fill", Role::DIALOG);
    let full = Session::RECENT_MAX;
    for pick in 0..full {
        let spectrum = panel.rect("Color Ramp");
        let fraction = 0.04 + 0.92 * pick as f32 / (full - 1) as f32;
        panel.click_at(egui::pos2(spectrum.left() + spectrum.width() * fraction, spectrum.center().y));
        panel.frame();
        let colors = panel.app().session.recent_colors.clone();
        assert_eq!(colors.len(), pick + 1, "the spectrum picks a new color");
        let now = panel.rect_role("Fill", Role::DIALOG);
        assert!((now.size() - opened.size()).length() < 0.5, "the mixer keeps its size after {} colors: {opened:?} -> {now:?}", pick + 1);
        for color in colors {
            let name = color.to_hex();
            let chip = panel.rect_role(&name, Role::LIST_BOX_OPTION);
            let visible = panel.seen_rect_role(&name, Role::LIST_BOX_OPTION).expect("the chip has visible bounds");
            assert!(
                chip.is_positive() && now.contains_rect(chip) && visible.contains_rect(chip),
                "the entire {name} chip shows after {} colors: {chip:?}, visible {visible:?} in {now:?}",
                pick + 1
            );
        }
    }
}
