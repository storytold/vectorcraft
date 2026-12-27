use egui::vec2;
use serde_json::json;
use vectorcraft_color::{harmony, harmony::Harmony};
use vectorcraft_engine::cmd::colortheme::ColorTheme;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::color_themes::*;

mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use craft::ui::testing::Fixture;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/color_themes/tests.rs");

    #[test]
    fn a_short_color_themes_panel_keeps_create_actions_in_view() {
        use craft::ui::testing::pointer;

        let app = Rc::new(RefCell::new(app()));
        let mut fx = fixture(&app);
        let room = vec2(340.0, 320.0);
        fx.room(room).settle();
        let names = ["New theme from the current color", "Add to Swatches", "Save theme to My Themes"];
        for name in names {
            let action = fx.by_label(name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(action.rect.bottom() <= room.y, "{name} at {:?} is below the panel", action.rect);
            assert!(fx.visible(&action).is_some(), "{name} is clipped");
        }
        let save_at = fx.by_label("Save theme to My Themes").unwrap().rect;
        let name_at = fx.by_label("Name:").expect("the draft name").rect;
        fx.frame(vec![pointer::moved(egui::pos2(20.0, room.y / 2.0)), pointer::wheel(-600.0)]).settle();
        let name = fx.by_label("Name:").expect("the draft name").rect;
        assert!(name.top() < name_at.top(), "the body scrolls");
        assert!(name.top() >= 0.0 && name.bottom() <= save_at.top(), "the name {name:?} scrolls above the footer {save_at:?}");
        let save = fx.by_label("Save theme to My Themes").unwrap();
        assert_eq!(save.rect, save_at, "the footer stays put while the controls scroll");
        fx.click(&save).settle();
        assert_eq!(themes(&app.borrow()).len(), 1);
    }

    /// The German catalog names the harmony rules of the Rule menu.
    #[test]
    fn german_names_the_harmony_rules() {
        use crate::i18n::{Lang, LangExt, tr};

        let de = <Lang as LangExt>::from_code("de").expect("supported interface language");
        let rules = [
            Harmony::Complementary,
            Harmony::Complementary2,
            Harmony::SplitComplementary,
            Harmony::LeftComplement,
            Harmony::RightComplement,
            Harmony::Analogous,
            Harmony::Analogous2,
            Harmony::Monochromatic,
            Harmony::Shades,
            Harmony::Triad,
            Harmony::Triad2,
            Harmony::Triad3,
            Harmony::Tetrad,
            Harmony::Tetrad2,
            Harmony::Tetrad3,
            Harmony::Compound,
            Harmony::Compound2,
            Harmony::HighContrast,
            Harmony::HighContrast2,
            Harmony::HighContrast3,
            Harmony::Pentagram,
        ];
        let untranslated: Vec<&str> = rules.into_iter().map(harmony::label).filter(|english| tr(de, english) == *english).collect();
        assert!(untranslated.is_empty(), "de has no row for {untranslated:?}");
    }
}
