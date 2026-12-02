//! Headless frames of the Stroke panel's Dashed Line section.

use serde_json::json;

use crate::tests::panel_harness::Panel;
// PLAN: assumed path of object-panels-w8's `Panel` harness (op.A15).
use super::tests_appearance::{app_with_rect, run};
use super::*;

/// Click the editor's Dashed check box and return the stroke's dash afterwards.
fn toggle_dashes(panel: &mut Panel) -> Option<vectorcraft_doc::Dash> {
    panel.click("Dashed line");
    current_stroke(&panel.app()).unwrap().dash
}

#[test]
fn turning_dashes_on_fits_them_to_corners_and_turning_back_on_restores_the_last_ones() {
    let mut panel = Panel::new(app_with_rect(), stroke::show);
    let d = toggle_dashes(&mut panel).expect("dashes on");
    assert_eq!((d.pattern, d.align_corners), (vec![12.0, 12.0], true));
    // Exact 4/2 dashes turned off and on again come back as they were.
    run(&mut panel.app(), "stroke.set", json!({"dash": [4, 2], "alignDashes": false}));
    assert!(toggle_dashes(&mut panel).is_none());
    let d = toggle_dashes(&mut panel).expect("dashes on");
    assert_eq!((d.pattern, d.align_corners), (vec![4.0, 2.0], false));
}

#[test]
fn the_panel_rows_start_their_controls_at_one_x() {
    let mut panel = Panel::new(app_with_rect(), stroke::show);
    // Dashes show the Dash offset row.
    run(&mut panel.app(), "stroke.set", json!({"dash": [4, 2]}));
    panel.frame();
    panel.frame();
    let names = ["Weight", "Miter limit", "Dash offset", "Start arrowhead", "Profile"];
    let mut starts: Vec<(&str, f32)> = names.into_iter().map(|name| (name, panel.rect(name).min.x)).collect();
    // The label text of the editor's button rows has the same names as their button groups.
    for name in ["Alignment", "Caps", "Corners"] {
        starts.push((name, panel.rect_role(name, craft::ui::contract::Role::RADIO_GROUP).min.x));
    }
    let first = starts[0].1;
    assert!(starts.iter().all(|(_, x)| (x - first).abs() < 0.5), "controls start at {starts:?}");
}
