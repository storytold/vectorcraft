//! Headless frames of panel rows that the framework lays out: controls side by side stay inside the panel's width.

use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::panel_harness::{Panel, Place, ROOM, floated};

include!("../tests/support/panels/tests_panel_rows.rs");

#[test]
fn the_color_themes_hex_row_stays_inside_a_narrow_panel() {
    let mut panel = Panel::new(app_with_rect(), color_themes::show);
    panel.room(egui::vec2(PANEL_MIN_WIDTH, ROOM.y)).frame();
    // The tab strip spans the panel's width.
    let width = panel.rect("Color Themes");
    for name in ["Color", "Set the current fill or stroke to the selected color", "Set the selected color to the current color"] {
        let at = panel.rect(name);
        assert!(at.left() >= width.left() && at.right() <= width.right(), "{name} at {at:?} is outside the panel {width:?}");
    }
}

/// The controls named `names` (catalog strings, shown in `lang`) that panel `panel`, floated at the narrowest panel
/// width in the whole app window, cuts off ([`crate::tests::panel_harness::Shown::cut_off`]) compared with the same
/// panel floated 600 pt wide.
fn cut_off_in_a_narrow_panel(panel: &str, lang: &str, names: &[&str]) -> Vec<String> {
    let wide = floated(app_with_rect(), panel, lang, Place::Floating(600.0), names);
    floated(app_with_rect(), panel, lang, Place::Floating(PANEL_MIN_WIDTH), names).cut_off(&wide, names)
}

#[test]
fn the_flip_and_square_box_buttons_stay_whole_in_a_narrow_panel() {
    let square = "Keep Bounding Box Square to the Page";
    let rows: [(&str, &[&str]); 2] = [
        ("properties", &["Flip Along Horizontal Axis", "Flip Along Vertical Axis", "More Options"]),
        ("transform", &["Flip Horizontal", "Flip Vertical", square]),
    ];
    for (panel, names) in rows {
        let cut = cut_off_in_a_narrow_panel(panel, "en", names);
        assert!(cut.is_empty(), "{panel}, cut off: {cut:?}");
    }
    // A wide Properties row has the button. A narrow one has no room for it, and More Options has a check box.
    let mut panel = Panel::new(app_with_rect(), properties::show);
    panel.room(egui::vec2(2.0 * PANEL_MIN_WIDTH, ROOM.y)).frame();
    assert!(panel.shows(square));
    panel.room(egui::vec2(0.8 * PANEL_MIN_WIDTH, ROOM.y)).frame();
    assert!(!panel.shows(square));
    panel.click("More Options");
    panel.frame();
    panel.click(square);
    assert!(panel.app().session.prefs.bounding_box_stays_square);
}

#[test]
fn the_profile_row_wraps_in_a_narrow_stroke_panel() {
    let cut = cut_off_in_a_narrow_panel("stroke", "en", &["Profile", "Flip Along", "Flip Across"]);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_attributes_rows_wrap_in_a_narrow_panel() {
    let cut = cut_off_in_a_narrow_panel("attributes", "en", &["Fill Rule", "Image Map", "Browser", "URL"]);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_variables_footer_wraps_in_a_narrow_panel() {
    let cut = cut_off_in_a_narrow_panel("variables", "en", &["Delete Variable", "Lock Variables"]);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_align_row_wraps_in_a_narrow_properties_panel() {
    let cut = cut_off_in_a_narrow_panel("properties", "en", &["Vertical Align Bottom", "More Align options"]);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_document_info_rows_wrap_in_a_narrow_panel_in_german() {
    let cut = cut_off_in_a_narrow_panel("docInfo", "de", &["Flattener Preset"]);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_magic_wand_rows_wrap_in_a_narrow_panel_in_french() {
    use crate::i18n::{Lang, LangExt as _, tr};

    let captions = ["Tolerance:"];
    let panel = floated(app_with_rect(), "magicWand", "fr", Place::Floating(PANEL_MIN_WIDTH), &captions);
    let prefix = format!("{} ", tr(Lang::from_code("fr").unwrap(), "Tolerance:"));
    let fields: Vec<_> = panel.nodes.iter().filter(|(name, _)| name.starts_with(&prefix)).cloned().collect();
    assert_eq!(fields.len(), 4, "{fields:?}");
    let mut past = panel.past_named(&captions);
    past.extend(panel.past(fields));
    assert!(past.is_empty(), "past the panel: {past:?}");
}

#[test]
fn long_stroke_notes_stay_inside_a_narrow_appearance_panel() {
    let mut panel = Panel::new(app_with_rect(), appearance::show);
    let name = "A calligraphic brush with a very long name for the notes";
    run(&mut panel.app(), "brush.new", json!({"type": "calligraphic", "name": name}));
    run(&mut panel.app(), "brush.apply", json!({"name": name}));
    run(&mut panel.app(), "stroke.set", json!({"dash": [4, 2]}));
    panel.room(egui::vec2(PANEL_MIN_WIDTH, ROOM.y)).frame();
    let (stroke, fill) = (panel.rect("Stroke swatch"), panel.rect("Fill swatch"));
    assert!((stroke.left() - fill.left()).abs() < 1.0, "the stroke swatch at {stroke:?} and the fill swatch at {fill:?} are in different columns");
    for at in [stroke, fill] {
        assert!(at.right() <= PANEL_MIN_WIDTH, "the swatch at {at:?} runs past the {PANEL_MIN_WIDTH} pt panel");
    }
}

#[test]
fn the_align_panel_rows_wrap_in_a_narrow_panel() {
    let cut = align_controls_cut_off(Place::Floating(PANEL_MIN_WIDTH));
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn align_to_goes_below_the_distribute_spacing_line_without_its_rule_in_a_narrow_panel() {
    let mut panel = Panel::new(app_with_rect(), align::show);
    panel.room(egui::vec2(PANEL_MIN_WIDTH, ROOM.y)).frame();
    let (field, to) = (panel.rect("Distribute Spacing"), panel.rect("Align to Selection"));
    assert!(to.top() >= field.bottom(), "Align To at {to:?} is not below the spacing field {field:?}");
    // The rule between the two groups belongs to the shared line: none is left after the field or before Align To.
    let dangling: Vec<[egui::Pos2; 2]> = upright_lines(&mut panel)
        .into_iter()
        .filter(|[a, b]| {
            let y = (a.y + b.y) / 2.0;
            (a.x >= field.right() && (field.top()..=field.bottom()).contains(&y)) || (a.x <= to.left() && (to.top()..=to.bottom()).contains(&y))
        })
        .collect();
    assert!(dangling.is_empty(), "a rule at {dangling:?} is left beside the spacing field {field:?} or Align To {to:?}");
}
