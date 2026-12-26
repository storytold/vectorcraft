//! Headless frames of panel rows that the framework lays out: controls side by side stay inside the panel's width.

use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::{Panel, Place, ROOM, floated};

include!("../../../ui-egui/src/tests/support/panels/tests_panel_rows.rs");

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
fn the_profile_row_stays_on_one_line_in_a_wide_stroke_panel() {
    let names = ["Profile", "Flip Along", "Flip Across"];
    let panel = floated(app_with_rect(), "stroke", "en", Place::Floating(360.0), &names);
    // The field, its caption, the list and the two buttons share one line, so their middles are level.
    let middles = panel.middles(&names);
    assert!(middles.len() >= 3, "{middles:?}");
    assert!(middles.windows(2).all(|m| (m[0] - m[1]).abs() < 1.0), "{middles:?}");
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
fn align_to_shares_the_distribute_spacing_line_inside_the_align_panel() {
    let panel = Panel::new(app_with_rect(), align::show);
    let (field, to) = (panel.rect("Distribute Spacing"), panel.rect("Align to Artboard"));
    assert!(to.left() > field.right(), "Align To at {to:?} is not beside the spacing field {field:?}");
    assert!((field.top()..=field.bottom()).contains(&to.center().y), "Align To at {to:?} is off the spacing field's line {field:?}");
    assert!(to.right() <= ROOM.x, "Align To at {to:?} runs past the panel");
}

#[test]
fn a_rule_parts_distribute_spacing_and_align_to_in_a_wide_align_panel() {
    let mut panel = Panel::new(app_with_rect(), align::show);
    let (field, to) = (panel.rect("Distribute Spacing"), panel.rect("Align to Selection"));
    let between = upright_lines(&mut panel).into_iter().filter(|[a, _]| a.x > field.right() && a.x < to.left()).count();
    assert_eq!(between, 1, "no single rule between the spacing field {field:?} and Align To {to:?}");
}

#[test]
fn the_align_panel_shows_align_to_docked() {
    let cut = align_controls_cut_off(Place::Docked);
    assert!(cut.is_empty(), "cut off: {cut:?}");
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
