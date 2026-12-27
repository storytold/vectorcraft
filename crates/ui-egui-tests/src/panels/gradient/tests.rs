use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::{Place, Shown, floated};

include!("../../../../ui-egui/src/tests/support/panels/gradient/tests.rs");

/// Docked, every control of the panel stays inside its column, with a solid fill (the panel shows its notice) and
/// with a stop selected (its Color row), in languages with longer words.
#[test]
fn the_gradient_panel_stays_inside_its_dock_column() {
    for lang in ["en", "fr", "de"] {
        for setup in [|_: &mut VectorcraftApp| {}, select_a_stop] {
            let panel = shown(lang, Place::Docked, setup, &[]);
            let past = panel.past(panel.nodes.clone());
            assert!(past.is_empty(), "past the docked panel in {lang}: {past:?}");
        }
    }
}

/// In a wide panel the rows stay on one line each, and the thumbnail stays level with the top of the type buttons.
#[test]
fn the_gradient_rows_stay_on_one_line_in_a_wide_panel() {
    let rows: [&[&str]; 4] = [
        &["Method:", "Method"],
        &["Midpoints:", "Midpoints"],
        &["Spread:", "Spread", "Repeats"],
        &["Opacity:", "Opacity", "Location:", "Location", "Delete Stop"],
    ];
    let names: Vec<&'static str> = rows.iter().flat_map(|row| row.iter().copied()).chain(["Gradient Fill", "Linear Gradient"]).collect();
    let panel = shown("en", Place::Floating(400.0), select_a_stop, &names);
    for row in rows {
        let middles = panel.middles(row);
        assert!(middles.len() >= 2, "{row:?}: {middles:?}");
        assert!(middles.windows(2).all(|m| (m[0] - m[1]).abs() < 1.0), "{row:?} is not on one line: {middles:?}");
    }
    let (thumb, linear) = (panel.rects("Gradient Fill")[0], panel.rects("Linear Gradient")[0]);
    assert!((thumb.top() - linear.top()).abs() < 1.0, "the thumbnail {thumb:?} is not level with the type buttons {linear:?}");
}

/// The Presets picker's list only picks: a secondary click on a preset opens no menu.
#[test]
fn a_preset_of_the_presets_list_has_no_rename_or_delete() {
    let mut panel = crate::tests::panel_harness::Panel::new(app(json!({"gradient": {}})), show);
    panel.click("Presets");
    panel.frame();
    panel.secondary_click("Soft Spectrum");
    assert!(panel.shows("Soft Spectrum"), "the picker is still open");
    assert!(!panel.shows("Rename…") && !panel.shows("Delete"), "no menu opens");
}
