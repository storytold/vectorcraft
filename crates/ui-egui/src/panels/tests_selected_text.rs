//! Selected text in a panel's number field: the selection shows against the field, and the selected digits read on it.

use craft::theme::{Rgba, contrast_ratio, over};
use egui::{Color32, Key, Modifiers};
use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;

fn rgba(c: Color32) -> Rgba {
    Rgba(c.to_srgba_unmultiplied())
}

/// The Stroke panel's Weight field, focused with all of its text selected, under `scheme` and `brightness`: the
/// field's fill, the selection's fill and the colors of the selected glyphs, as painted.
fn selected_weight(scheme: &str, brightness: &str) -> (Rgba, Rgba, Vec<Rgba>) {
    let mut app = app_with_rect();
    app.session.prefs.interface_language = "en".into();
    app.session.prefs.ui_color_scheme = scheme.into();
    app.session.prefs.ui_brightness = brightness.into();
    run(&mut app, "paint.setStroke", json!({"color": "#222222"}));
    let mut panel = Panel::new(app, stroke::show);
    let field = panel.rect_role("Weight", craft::ui::contract::Role::SPIN_BUTTON);
    panel.click_at(field.center());
    panel.key(Key::A, Modifiers::COMMAND);
    let (shapes, _) = panel.paint_at(1.0);
    let (at, text) = shapes
        .iter()
        .enumerate()
        .find_map(|(i, s)| match s {
            egui::Shape::Text(t) if field.intersects(t.visual_bounding_rect()) => Some((i, t)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{scheme} {brightness}: the value is drawn"));
    // The shapes come last painted first, so the field's fill is the first opaque rect over the field's center after
    // the value: the last one painted under it.
    let fill = shapes[at..]
        .iter()
        .find_map(|s| match s {
            egui::Shape::Rect(r) if r.rect.contains(field.center()) && r.fill.a() == 255 => Some(rgba(r.fill)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{scheme} {brightness}: the field has a fill"));
    let (mut selection, mut glyphs) = (None, Vec::new());
    for row in &text.galley.rows {
        let visuals = &row.row.visuals;
        for (i, v) in visuals.mesh.vertices.iter().enumerate() {
            if visuals.glyph_vertex_range.contains(&i) {
                glyphs.push(rgba(v.color));
            } else {
                selection = Some(rgba(v.color));
            }
        }
    }
    (fill, selection.unwrap_or_else(|| panic!("{scheme} {brightness}: the text is selected")), glyphs)
}

// Regression test for #11575: in the Classic scheme the selection was the accent at 27% over the field, about 1.3:1
// against it, so the selected digits hardly showed as selected. The selection now stands at least 1.5:1 against the
// field, and the selected digits at least 4.5:1 on the selection. Modern is the control: it already did both.
#[test]
fn selected_digits_in_a_number_field_show_as_selected_and_stay_readable() {
    for (scheme, brightness) in [("classic", "mediumDark"), ("classic", "mediumLight"), ("classic", "light"), ("modern", "dark")] {
        let (field, selection, glyphs) = selected_weight(scheme, brightness);
        let shown = over(selection, field);
        let apart = contrast_ratio(shown, field);
        assert!(apart >= 1.5, "{scheme} {brightness}: the selection against the field: {apart:.2}");
        assert!(!glyphs.is_empty(), "{scheme} {brightness}: the digits are drawn");
        for glyph in glyphs {
            let ink = contrast_ratio(glyph, shown);
            assert!(ink >= 4.5, "{scheme} {brightness}: a selected digit on the selection: {ink:.2}");
        }
    }
}
