// PLAN: assumed `GlyphCell`, `CellInfo`, `AlternatePick`, the `GlyphSource` trait, `GlyphsPanelSettings`, `VcGlyphs`, `Fit`, `Pick`,
// `activate`, `pick_alternate`, `marked_cell`, `menu_rows`, `menu_states` and `run` reach this module through `use super::*`
// (type-w15 imports them in `glyphs.rs`).
use serde_json::{Value, json};
use vectorcraft_text::FontDb;

use super::*;

include!("../../../../ui-egui/src/tests/support/panels/glyphs/tests.rs");

/// The panel's remembered state is saved with the preferences: a `serde(skip)` slip would lose it, and an older preferences file
/// reads the default.
#[test]
fn the_preview_step_is_kept_in_the_ui_preferences() {
    let mut ui = crate::state::UiState::default();
    let default = ui.glyphs_panel.clone();
    ui.glyphs_panel.category = "Currency".into();
    ui.glyphs_panel.zoom = 1.5;
    let saved = serde_json::to_value(&ui).unwrap();
    assert_eq!(saved["glyphs_panel"]["category"], json!("Currency"), "the category is saved");
    assert!(saved["glyphs_panel"].get("zoom").is_some(), "the zoom is saved");
    let back: crate::state::UiState = serde_json::from_value(saved).unwrap();
    assert_eq!(back.glyphs_panel, ui.glyphs_panel);
    let old: crate::state::UiState = serde_json::from_value(json!({})).unwrap();
    assert_eq!(old.glyphs_panel, default, "an older preferences file reads the default");
}

/// The grid scrolls to the selected character where the panel's container measures the panel first.
#[test]
fn a_measured_panel_scrolls_to_the_selected_character() {
    let (mut app, _) = editing("A\u{FF}");
    select(&mut app, 1, 1);
    let mut panel = crate::tests::panel_harness::Panel::measured(app, super::show);
    panel.exact_window(egui::vec2(300.0, 340.0));
    panel.frame();
    let far = "\u{FF}, U+00FF";
    assert!(!panel.shows(far) || !panel.in_view(far), "the character's cell starts outside the grid's view");
    select(&mut panel.app(), 3, 3);
    for _ in 0..4 {
        panel.frame();
    }
    assert!(panel.shows(far) && panel.in_view(far), "the grid scrolls to the character's cell");
    let cell = panel.rect(far).center();
    panel.scroll_at(cell, 2000.0);
    for _ in 0..4 {
        panel.frame();
    }
    assert!(!panel.shows(far) || !panel.in_view(far), "scrolling away is kept while the character stays selected");
}

#[test]
fn insert_glyph_is_disabled_without_a_text_target() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Regular".to_string()));
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    panel.secondary_click("B, U+0042");
    assert!(!panel.menu_item_enabled("Insert Glyph"));
}
