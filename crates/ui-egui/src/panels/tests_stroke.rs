//! Headless frames of the Stroke panel: its Dashed Line section, its row layout, and what its number fields edit.

use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_doc::NodeId;

use crate::tests::panel_harness::Panel;
// PLAN: assumed path of object-panels-w8's `Panel` harness (op.A15).
use super::tests_appearance::{app_with_rect, run};
use super::*;

include!("../tests/support/panels/tests_stroke.rs");

#[test]
fn stroke_mixed_cache_follows_active_row_changes_without_a_revision_change() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    let b = run(&mut app, "shape.rectangle", json!({"x": 120, "y": 10, "width": 50, "height": 100}))["id"].clone();
    for (id, top) in [(json!(a.0), 4), (b.clone(), 6)] {
        run(&mut app, "appearance.addStroke", json!({"ids": [id]}));
        run(&mut app, "stroke.set", json!({"ids": [id], "item": 1, "weight": 2}));
        run(&mut app, "stroke.set", json!({"ids": [id], "item": 2, "weight": top}));
    }
    run(&mut app, "select.set", json!({"ids": [a.0, b]}));
    let ctx = egui::Context::default();
    let revision = app.session.active().unwrap().revision;
    assert!(stroke_mixed(&app, &ctx).weight);
    run(&mut app, "appearance.setActiveItem", json!({"index": 1}));
    assert_eq!(app.session.active().unwrap().revision, revision);
    assert!(!stroke_mixed(&app, &ctx).weight);
    run(&mut app, "appearance.setActiveItem", json!({"index": null}));
    assert_eq!(app.session.active().unwrap().revision, revision);
    assert!(stroke_mixed(&app, &ctx).weight);
}

/// The weight field the Control bar and the Properties panel show beside their Stroke link label.
fn show_link_field(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let shown = current_stroke(app);
    let mixed = stroke_mixed(app, ui.ctx());
    let weight = stroke::shown_weight(app, shown.as_ref(), &mixed);
    stroke::link_field(app, ui, "Stroke:", weight);
}

#[test]
fn an_unfinished_link_field_weight_does_not_reach_another_line() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "stroke.set", json!({"weight": 2}));
    run(&mut app, "select.set", json!({"ids": [a.0]}));
    let mut p = Panel::new(app, show_link_field);
    start_typing(&mut p, "Weight");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"), "the field drops the value typed for a");
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    assert_eq!((stroke_of(&app, a).width, stroke_of(&app, b).width), (2.0, 1.0), "b takes 1 pt, not 3+1, and a keeps 2 pt");
}

/// The arrowhead Scale field applies each digit as it is typed and takes the next one after it, also in a panel that
/// measures itself between the digits (#11437).
#[test]
fn the_arrowhead_scale_keeps_every_digit_typed_in_a_panel_that_measures_itself() {
    let (app, a, _) = two_lines();
    let mut p = Panel::measured(app, stroke::show);
    p.click_role("Scale 1", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    for (digit, scale) in [("5", 5.0), ("0", 50.0)] {
        p.type_text(digit);
        assert_eq!(stroke_of(&p.app(), a).arrow_scale, (scale, 100.0), "after typing {digit}");
    }
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(stroke_of(&p.app(), a).arrow_scale, (50.0, 100.0));
}

#[test]
fn an_unfinished_weight_is_dropped_when_another_appearance_row_becomes_active() {
    let (mut app, a, _) = two_lines();
    // Two strokes of 1 pt: the Stroke panel edits the active one.
    run(&mut app, "appearance.addStroke", json!({}));
    let strokes: Vec<usize> = {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [first, second] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    appearance::select_row(&mut app, appearance::Sel::Item(first));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    appearance::select_row(&mut p.app(), appearance::Sel::Item(second));
    assert_eq!(p.app().session.appearance_item(), Some(second));
    p.frame();
    finish_typing(&mut p);
    let widths = {
        let app = p.app();
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (ap.stroke_at(Some(first)).unwrap().width, ap.stroke_at(Some(second)).unwrap().width)
    };
    assert_eq!(widths, (1.0, 5.0), "the second row takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_a_fill_row_becomes_active() {
    let (mut app, a, _) = two_lines();
    run(&mut app, "appearance.addFill", json!({}));
    let fill = app.session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().position(|item| item.is_fill()).unwrap();
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    appearance::select_row(&mut p.app(), appearance::Sel::Item(fill));
    assert_eq!(p.app().session.appearance_item(), Some(fill));
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), a).width, 5.0, "the edit state change drops the unfinished value");
}

#[test]
fn an_unfinished_weight_is_dropped_when_the_whole_story_is_selected() {
    use vectorcraft_doc::NodeKind;
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 900, "height": 300}));
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(6);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 100}});
    let a = run(&mut app, "text.create", area)["id"].as_u64().unwrap();
    let b = run(&mut app, "text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]}))["id"].as_u64().unwrap();
    // Every character of frame `a`, then the whole story from it: the same frame and characters either way.
    run(&mut app, "select.set", json!({"ids": [a]}));
    app.session.select_tool("type", Default::default()).unwrap();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(a)).unwrap().kind else { panic!("type") };
    let len = vectorcraft_text::edit::runs_len(&t.runs);
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": len}));
    let frame = character::text_editing(&app);
    assert!(character::text_story(&app).is_none(), "one frame's characters");
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("select.all", json!({})).unwrap();
    assert!(character::text_story(&p.app()).is_some(), "the whole story");
    assert_eq!(character::text_editing(&p.app()), frame, "the same frame and characters");
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let widths = |id: u64| {
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("type") };
        t.runs.iter().map(|r| r.style.stroke_width).collect::<Vec<_>>()
    };
    let text_len = |id: u64| {
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("type") };
        vectorcraft_text::edit::runs_len(&t.runs)
    };
    assert!(text_len(a) > 0 && text_len(b) > 0, "both frames hold characters");
    let (first, second) = (widths(a), widths(b));
    assert!(!first.is_empty(), "the first frame has runs");
    assert!(first.iter().all(|w| *w == 5.0), "the story takes 5 pt, not 3+5: {first:?}");
    assert!(!second.is_empty(), "the second frame has runs");
    assert!(second.iter().all(|w| *w == 5.0), "the story takes 5 pt, not 3+5: {second:?}");
}
