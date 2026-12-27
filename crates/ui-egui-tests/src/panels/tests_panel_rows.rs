//! Headless frames of panel rows that the framework lays out: controls side by side stay inside the panel's width.

use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::panel_harness::{Panel, Place, ROOM, floated};

#[test]
fn the_arrowhead_row_stays_inside_the_stroke_panel() {
    let panel = Panel::new(app_with_rect(), stroke::show);
    // The Arrowheads field spans the panel's width.
    let row = panel.rect("Arrowheads");
    for name in ["Start arrowhead", "End arrowhead", "Swap start and end arrowheads"] {
        assert!(row.contains_rect(panel.rect(name)), "{name} at {:?} is outside the row {row:?}", panel.rect(name));
    }
}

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
fn the_profile_row_stays_on_one_line_in_a_wide_stroke_panel() {
    let names = ["Profile", "Flip Along", "Flip Across"];
    let panel = floated(app_with_rect(), "stroke", "en", Place::Floating(360.0), &names);
    // The field, its caption, the list and the two buttons share one line, so their middles are level.
    let middles = panel.middles(&names);
    assert!(middles.len() >= 3, "{middles:?}");
    assert!(middles.windows(2).all(|m| (m[0] - m[1]).abs() < 1.0), "{middles:?}");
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
fn the_profile_select_paints_every_built_in_profile_whole() {
    use crate::i18n::LangExt as _;

    let mut cut = Vec::new();
    for code in ["en", "de"] {
        let Some(lang) = crate::i18n::Lang::from_code(code) else { panic!("no {code} catalog") };
        crate::i18n::set_current(lang);
        let mut panel = Panel::new(app_with_rect(), stroke::show);
        for preset in vectorcraft_doc::WidthProfile::PRESETS {
            run(&mut panel.app(), "stroke.set", json!({ "profile": preset.id }));
            panel.frame();
            let label = crate::i18n::t(preset.label);
            assert!(!panel.painted(label).is_empty(), "{code}: no {label:?} in {:?}", panel.texts());
            if panel.elided(label) {
                cut.push(format!("{code}: {label:?} in a select {} wide", panel.rect("Profile").width()));
            }
        }
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert!(cut.is_empty(), "cut short: {cut:#?}");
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
fn the_color_wheel_box_and_its_strip_stay_inside_the_panel() {
    let mut app = app_with_rect();
    app.ui.color_wheel.view = color_wheel::View::Box;
    let panel = Panel::new(app, color_wheel::show);
    let (field, strip) = (panel.rect("Color box"), panel.rect("Hue"));
    assert!(strip.height() <= field.height(), "the strip {strip:?} is taller than the box {field:?}");
    assert!(field.right() <= ROOM.x && strip.right() <= ROOM.x, "the box {field:?} or its strip {strip:?} runs past the panel");
}

#[test]
fn the_symbols_panel_with_no_symbols_says_how_to_make_one() {
    let panel = Panel::new(app_with_rect(), symbols::show);
    assert!(panel.shows("No symbols in this document"));
    assert!(panel.shows("Select art and click New Symbol to make one."), "the empty panel has no hint");
}

#[test]
fn the_appearance_swatches_and_labels_line_up() {
    let panel = Panel::new(app_with_rect(), appearance::show);
    let (stroke, fill) = (panel.rect("Stroke swatch"), panel.rect("Fill swatch"));
    assert!((stroke.left() - fill.left()).abs() < 1.0, "the stroke swatch at {stroke:?} and the fill swatch at {fill:?} are in different columns");
    let opacity = panel.rect("Opacity:");
    for name in ["Stroke:", "Fill:"] {
        let at = panel.rect(name);
        assert!((at.left() - opacity.left()).abs() < 1.0, "Opacity: at {opacity:?} does not start where {name} at {at:?} does");
    }
}

#[test]
fn the_appearance_swatches_of_neighboring_rows_do_not_touch() {
    let panel = Panel::new(app_with_rect(), appearance::show);
    let (stroke, fill) = (panel.rect("Stroke swatch"), panel.rect("Fill swatch"));
    let gap = (fill.top() - stroke.bottom()).max(stroke.top() - fill.bottom());
    assert!(gap >= 1.0, "the stroke swatch at {stroke:?} and the fill swatch at {fill:?} touch or overlap (gap {gap})");
}

#[test]
fn the_fill_swatch_lines_up_with_a_dashed_stroke_that_has_a_profile() {
    let mut panel = Panel::new(app_with_rect(), appearance::show);
    run(&mut panel.app(), "stroke.set", json!({"dash": [4, 2], "profile": "lens"}));
    panel.frame();
    assert!(panel.shows("Dashed"), "the stroke row shows no notes");
    let (stroke, fill) = (panel.rect("Stroke swatch"), panel.rect("Fill swatch"));
    assert!((stroke.left() - fill.left()).abs() < 1.0, "the stroke swatch at {stroke:?} and the fill swatch at {fill:?} are in different columns");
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
fn align_to_shares_the_distribute_spacing_line_inside_the_align_panel() {
    let panel = Panel::new(app_with_rect(), align::show);
    let (field, to) = (panel.rect("Distribute Spacing"), panel.rect("Align to Artboard"));
    assert!(to.left() > field.right(), "Align To at {to:?} is not beside the spacing field {field:?}");
    assert!((field.top()..=field.bottom()).contains(&to.center().y), "Align To at {to:?} is off the spacing field's line {field:?}");
    assert!(to.right() <= ROOM.x, "Align To at {to:?} runs past the panel");
}

/// The upright lines painted in `panel`, each as its two ends.
fn upright_lines(panel: &mut Panel) -> Vec<[egui::Pos2; 2]> {
    let (shapes, _) = panel.paint_at(1.0);
    shapes
        .iter()
        .filter_map(|s| match s {
            egui::Shape::LineSegment { points, .. } if (points[0].x - points[1].x).abs() < 0.5 && (points[0].y - points[1].y).abs() > 1.0 => {
                Some(*points)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_rule_parts_distribute_spacing_and_align_to_in_a_wide_align_panel() {
    let mut panel = Panel::new(app_with_rect(), align::show);
    let (field, to) = (panel.rect("Distribute Spacing"), panel.rect("Align to Selection"));
    let between = upright_lines(&mut panel).into_iter().filter(|[a, _]| a.x > field.right() && a.x < to.left()).count();
    assert_eq!(between, 1, "no single rule between the spacing field {field:?} and Align To {to:?}");
}

/// The last control of each Align panel row.
const ALIGN_ROW_ENDS: [&str; 4] = ["Vertical Align Bottom", "Horizontal Distribute Right", "Distribute Spacing", "Align to Artboard"];

/// The controls of [`ALIGN_ROW_ENDS`] that the Align panel at `place` cuts off compared with a 600 pt floating panel
/// ([`crate::tests::panel_harness::Shown::cut_off`]).
fn align_controls_cut_off(place: Place) -> Vec<String> {
    let wide = floated(app_with_rect(), "align", "en", Place::Floating(600.0), &ALIGN_ROW_ENDS);
    floated(app_with_rect(), "align", "en", place, &ALIGN_ROW_ENDS).cut_off(&wide, &ALIGN_ROW_ENDS)
}

#[test]
fn the_align_panel_rows_wrap_in_a_narrow_panel() {
    let cut = align_controls_cut_off(Place::Floating(PANEL_MIN_WIDTH));
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

#[test]
fn the_align_panel_shows_align_to_docked() {
    let cut = align_controls_cut_off(Place::Docked);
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

#[test]
fn the_swatches_footer_stays_inside_a_short_panel() {
    let height = 400.0;
    let mut panel = Panel::new(app_with_rect(), swatches::show);
    panel.room(egui::vec2(ROOM.x, height)).frame();
    // The swatch browser fills the room the footer leaves, so every footer action is in the panel.
    for name in ["Show Swatch Kinds", "New Swatch", "New Color Group", "Delete Swatch"] {
        let at = panel.rect(name);
        assert!(at.bottom() <= height && at.top() >= 0.0, "{name} at {at:?} is outside the panel's {height} pt");
    }
}

#[test]
fn the_arrowhead_heads_and_swap_share_one_line_in_the_stroke_panel() {
    let names = ["Start arrowhead", "End arrowhead", "Swap start and end arrowheads"];
    let panel = floated(app_with_rect(), "stroke", "en", Place::Floating(340.0), &names);
    let middles = panel.middles(&names);
    let rects: Vec<&(String, egui::Rect)> = panel.nodes.iter().filter(|(name, _)| names.contains(&name.as_str())).collect();
    assert!(middles.windows(2).all(|m| (m[0] - m[1]).abs() < 1.0), "{middles:?} {rects:?} in {:?}", panel.body);
    assert!(panel.past_named(&names).is_empty(), "past the panel: {:?}", panel.past_named(&names));
}

#[test]
// test-lint: allow only-weak the search itself checks the painted text and its place on the row
fn the_arrowhead_scale_and_align_rows_show_their_labels() {
    let mut panel = Panel::new(app_with_rect(), stroke::show);
    let (shapes, _) = panel.paint_at(1.0);
    let texts: Vec<(String, egui::Rect)> = shapes
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Text(t) => Some((t.galley.text().trim_end_matches(':').to_string(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect();
    // Each label sits at the start of its row, before the row's controls.
    for (label, control) in [("Scale", "Scale"), ("Align", "Align")] {
        let field = panel.rect(control);
        let shown =
            texts.iter().find(|(text, at)| text == label && at.right() <= field.right() && (field.top()..=field.bottom()).contains(&at.center().y));
        assert!(shown.is_some(), "no {label:?} label on its row at {field:?}; painted: {:?}", texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    }
}
