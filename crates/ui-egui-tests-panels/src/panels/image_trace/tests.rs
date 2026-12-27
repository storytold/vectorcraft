use super::*;
use crate::panels::first_selected;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/image_trace/tests.rs");

/// A divider between whole percents (as a canvas drag or an agent sets it) stays as it is while
/// the panel shows, with no undo step; an edit of the Divider slider sets it as one undo step.
#[test]
fn the_divider_slider_keeps_an_exact_divider_and_a_drag_is_one_undo_step() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = traced_app();
    app.run("imageTrace.setView", json!({"view": "split", "split": 0.3025})).unwrap();
    let steps = undo(&app);
    let mut panel = panel_over(app);
    panel.frame();
    assert_eq!(first_selected(&panel.app()).unwrap().trace_split(), 0.3025, "the panel leaves the divider as it is");
    assert_eq!(undo(&panel.app()), steps, "no undo step");
    panel.type_into("Divider", "80");
    let split = first_selected(&panel.app()).unwrap().trace_split();
    assert!(split > 0.6, "the edit moved the divider: {split}");
    assert_eq!(undo(&panel.app()), steps + 1, "one undo step for the edit");
}

/// File › Revert drops a value typed into the Divider and not finished, though the reverted document has the same
/// Image Trace object, with the same divider, selected again before the next frame: Enter afterwards leaves the
/// divider as saved.
#[test]
fn an_unfinished_divider_value_is_dropped_by_file_revert() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = traced_app();
    app.run("imageTrace.setView", json!({"view": "split", "split": 0.4})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("trace-divider-revert");
    let id = saved_trace(&mut app, &dir);
    let mut panel = panel_over(app);
    panel.frame();
    type_unfinished(&mut panel, "Divider", "8");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [id.0]})).unwrap();
    let steps = undo(&panel.app());
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(first_selected(&panel.app()).unwrap().trace_split(), 0.4, "the divider stays as saved");
    assert_eq!(undo(&panel.app()), steps, "no undo step");
}

/// Properties shows the Divider slider of the selected Image Trace object in the Split view only,
/// with its name and value for screen readers.
#[test]
fn properties_shows_the_divider_slider_in_the_split_view() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut panel = Panel::new(traced_app(), crate::panels::properties::show);
    assert!(!panel.shows("Divider"), "no divider in the Tracing Result view");
    panel.app().run("imageTrace.setView", json!({"view": "split", "split": 0.4})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Divider").as_deref().and_then(number), Some(40.0));
}

/// With another object first in the selection, the eye button and the panel menu's Release
/// act on the selected Image Trace object.
#[test]
fn the_trace_controls_work_when_another_object_is_selected_first() {
    let mut app = traced_app();
    let trace_id = first_selected(&app).unwrap().id;
    let made = app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 10, "height": 10})).unwrap();
    let rect = made["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [rect, trace_id.0]})).unwrap();
    assert_eq!(first_selected(&app).unwrap().id.0, rect, "the rectangle comes first");
    let mut panel = panel_over(app);
    panel.press(EYE);
    assert_eq!(panel.app().ui.trace_hold_source.as_deref(), Some(&vec![trace_id]), "the eye button shows the source image");
    panel.release();
    assert_eq!(panel.app().ui.trace_hold_source, None);
    panel.app().run("imageTrace.release", json!({})).unwrap();
    assert!(panel.app().session.active().unwrap().doc.node(trace_id).is_none(), "Release puts the source image back");
}

#[test]
fn advanced_is_a_section_that_stays_as_it_was_left() {
    let mut panel = panel_over(traced_app());
    assert!(panel.app().ui.image_trace_advanced && panel.shows("Advanced") && panel.shows("Corners"), "open at first");
    // The section's region and heading share its name: the header's disclosure is the button.
    panel.click_role("Advanced", craft::ui::contract::Role::BUTTON);
    assert!(!panel.app().ui.image_trace_advanced, "the header closes it");
    // Once the section has drawn itself closed (it animates), as production read it on a later frame.
    panel.advance(1.0);
    panel.frame();
    assert!(!panel.shows("Corners"));
    // Remembered with the UI preferences, across launches.
    let saved: crate::state::UiState = serde_json::from_value(serde_json::to_value(&panel.app().ui).unwrap()).unwrap();
    assert!(!saved.image_trace_advanced);
    let old: crate::state::UiState = serde_json::from_value(json!({})).unwrap();
    assert!(old.image_trace_advanced, "open for preferences saved before the section existed");
    panel.click_role("Advanced", craft::ui::contract::Role::BUTTON);
    panel.frame();
    assert!(panel.app().ui.image_trace_advanced && panel.shows("Corners"));
}

#[test]
fn the_sliders_and_selects_start_in_one_column() {
    use craft::ui::contract::Role;
    let mut panel = panel_over(traced_app());
    panel.room(egui::vec2(320.0, 1400.0));
    panel.frame();
    panel.frame();
    assert!(panel.app().ui.image_trace_advanced);
    // Threshold sits with the main rows and the others in Advanced; the Stroke slider shows dimmed.
    let sliders: Vec<(&str, egui::Rect)> =
        ["Threshold", "Paths", "Corners", "Noise", "Stroke"].into_iter().map(|n| (n, panel.rect_role(n, Role::SLIDER))).collect();
    let (_, first) = sliders[0];
    for (name, rect) in &sliders {
        assert_eq!(rect.left(), first.left(), "the {name} slider starts where Threshold's does");
        assert_eq!(rect.width(), first.width(), "the {name} slider is as long as Threshold's");
    }
    assert_eq!(panel.rect_role("Mode:", Role::COMBO_BOX).left(), first.left(), "the Mode select starts in the sliders' column");
}
