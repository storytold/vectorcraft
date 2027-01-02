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

/// How many undo steps the document has.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The number of a stroke that a field of the Stroke panel shows.
type Read = fn(&vectorcraft_doc::StrokeLayer) -> Option<f64>;

/// Number fields that the Stroke panel has for a stroke with a start arrowhead and dashes.
const NUMBER_FIELDS: [(&str, Read); 4] = [
    ("Scale 1", |st| Some(st.arrow_scale.0)),
    ("Miter limit", |st| Some(st.miter_limit)),
    ("Dash 1", |st| Some(st.dash.as_ref()?.pattern[0])),
    ("Dash offset", |st| Some(st.dash.as_ref()?.offset)),
];

/// A number typed digit by digit shows on the line as it is typed. Escape puts the stroke back without an undo step, and
/// Enter keeps the number as one step, which one Undo takes back.
#[test]
fn a_number_typed_in_a_stroke_field_is_one_undo_step() {
    for (name, read) in NUMBER_FIELDS {
        let (app, a, _) = two_lines();
        let (before, count) = (stroke_of(&app, a), undo_steps(&app));
        let mut p = Panel::new(app, stroke::show);
        for (end, added) in [(Key::Escape, 0), (Key::Enter, 1)] {
            p.click_role(name, Role::SPIN_BUTTON);
            p.key(Key::A, Modifiers::COMMAND);
            for (digit, number) in [("2", 2.0), ("5", 25.0)] {
                p.type_text(digit);
                assert_eq!(read(&stroke_of(&p.app(), a)), Some(number), "{name}: after typing {digit}");
            }
            p.key(end, Modifiers::NONE);
            let app = p.app();
            assert_eq!(undo_steps(&app), count + added, "{name}: {end:?}");
            assert_eq!(stroke_of(&app, a) == before, added == 0, "{name}: {end:?}");
        }
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(stroke_of(&p.app(), a), before, "{name}: Undo");
    }
}

/// The Stroke panel with nothing selected, where new art's stroke has a start arrowhead and dashes.
fn new_art_panel() -> Panel {
    let (mut app, ..) = two_lines();
    run(&mut app, "select.none", json!({}));
    let head = serde_json::to_value(&vectorcraft_doc::Arrowhead::ALL[0]).unwrap();
    run(&mut app, "stroke.set", json!({"dash": [12, 12], "startArrow": head}));
    Panel::new(app, stroke::show)
}

/// Escape in a number field takes the typed number back from new art's stroke. An option that a command sets on that
/// stroke while the number is typed stays.
#[test]
fn escape_in_a_stroke_field_keeps_an_option_set_on_new_art_meanwhile() {
    for (name, read) in NUMBER_FIELDS {
        let mut p = new_art_panel();
        let before = p.app().session.new_art_stroke();
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("25");
        assert_eq!(read(&p.app().session.new_art_stroke()), Some(25.0), "{name}: typed");
        p.app().run("stroke.set", json!({"cap": "round"})).unwrap();
        p.key(Key::Escape, Modifiers::NONE);
        let after = p.app().session.new_art_stroke();
        assert_eq!(read(&after), read(&before), "{name}: Escape");
        assert_ne!(after.cap, before.cap, "{name}: the cap set while the number was typed");
    }
}

/// A command that changes another option of new art's stroke, or the fill of new art, leaves the number that is being
/// typed in a field. The next digit goes after it, and Enter keeps the number and the command's change.
#[test]
fn typing_in_a_stroke_field_goes_on_after_a_command_changes_something_else_of_new_art() {
    let changes = [("stroke.set", json!({"cap": "round"})), ("paint.setFill", json!({"color": "#ff0000"}))];
    for (name, read) in NUMBER_FIELDS {
        for (command, params) in &changes {
            let mut p = new_art_panel();
            let other = |p: &Panel| {
                let app = p.app();
                (app.session.new_art_stroke().cap, app.session.paint.fill.clone())
            };
            let before = other(&p);
            p.click_role(name, Role::SPIN_BUTTON);
            p.key(Key::A, Modifiers::COMMAND);
            p.type_text("2");
            p.app().run(command, params.clone()).unwrap();
            let changed = other(&p);
            assert_ne!(changed, before, "{name}: {command}");
            p.frame();
            p.type_text("5");
            assert_eq!(read(&p.app().session.new_art_stroke()), Some(25.0), "{name}: typed on after {command}");
            p.key(Key::Enter, Modifiers::NONE);
            assert_eq!(read(&p.app().session.new_art_stroke()), Some(25.0), "{name}: entered after {command}");
            assert_eq!(other(&p), changed, "{name}: {command} stays");
        }
    }
}

/// A command that sets the option a number is being typed for ends the typing. The field then has the command's number,
/// and the next digit replaces it.
#[test]
fn a_command_that_sets_the_option_typed_in_a_stroke_field_ends_the_typing() {
    let commands = [
        ("stroke.setAdvanced", json!({"arrowScale": [7, 100]})),
        ("stroke.set", json!({"miterLimit": 7})),
        ("stroke.set", json!({"dash": [7, 12]})),
        ("stroke.set", json!({"dashOffset": 7})),
    ];
    for ((name, read), (command, params)) in NUMBER_FIELDS.into_iter().zip(commands) {
        let mut p = new_art_panel();
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("2");
        p.app().run(command, params).unwrap();
        p.frame();
        assert_eq!(read(&p.app().session.new_art_stroke()), Some(7.0), "{name}: the command's number");
        p.type_text("9");
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!(read(&p.app().session.new_art_stroke()), Some(9.0), "{name}: typed afterward");
    }
}

/// Clearing a number field puts back the number that the line had, and leaving the field blank records no undo step.
#[test]
fn a_cleared_stroke_field_goes_back_to_the_number_the_line_had() {
    for name in ["Scale 1", "Miter limit", "Dash 1", "Dash offset"] {
        let (app, a, _) = two_lines();
        let (before, count) = (stroke_of(&app, a), undo_steps(&app));
        let mut p = Panel::new(app, stroke::show);
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("25");
        assert_ne!(stroke_of(&p.app(), a), before, "{name}: typed");
        p.key(Key::A, Modifiers::COMMAND);
        p.key(Key::Backspace, Modifiers::NONE);
        assert_eq!(stroke_of(&p.app(), a), before, "{name}: cleared");
        p.key(Key::Enter, Modifiers::NONE);
        let app = p.app();
        assert_eq!((stroke_of(&app, a), undo_steps(&app)), (before, count), "{name}: left blank");
    }
}

/// A Scale field is blank while the selected strokes differ in it. Its number sets that end of each of them in one undo
/// step and leaves the other end alone, and a field left blank changes no stroke. The strokes can share the other end.
#[test]
fn a_scale_of_different_strokes_sets_one_end_of_each() {
    for ends in [[120, 140], [120, 120]] {
        let (mut app, a, b) = two_lines();
        for (id, scales) in [(a, [50, ends[0]]), (b, [80, ends[1]])] {
            run(&mut app, "stroke.setAdvanced", json!({"ids": [id.0], "arrowScale": scales}));
        }
        run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
        let scales = |p: &Panel| [a, b].map(|id| stroke_of(&p.app(), id).arrow_scale);
        let count = undo_steps(&app);
        let mut p = Panel::new(app, stroke::show);
        let own = scales(&p);
        for (name, blank) in [("Scale 1", true), ("Scale 2", ends[0] != ends[1])] {
            let shown = p.value_role(name, Role::SPIN_BUTTON);
            assert_eq!(shown.as_ref().is_none_or(String::is_empty), blank, "{name} for the ends {ends:?}: {shown:?}");
        }
        p.click_role("Scale 1", Role::SPIN_BUTTON);
        p.type_text("30");
        p.key(Key::A, Modifiers::COMMAND);
        p.key(Key::Backspace, Modifiers::NONE);
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!((scales(&p), undo_steps(&p.app())), (own, count), "left blank, for the ends {ends:?}");

        p.click_role("Scale 1", Role::SPIN_BUTTON);
        p.type_text("30");
        p.key(Key::Enter, Modifiers::NONE);
        assert_eq!((scales(&p), undo_steps(&p.app())), (ends.map(|end| (30.0, f64::from(end))), count + 1));
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(scales(&p), own, "Undo, for the ends {ends:?}");
    }
}

/// With nothing selected, the Scale field sets the scale of new art's stroke. Escape and clearing the field both put back
/// the stroke that new art had.
#[test]
fn a_scale_typed_for_new_art_goes_back_on_escape_and_when_cleared() {
    let (mut app, a, _) = two_lines();
    let head = stroke_of(&app, a).start_arrow;
    run(&mut app, "select.set", json!({"ids": []}));
    run(&mut app, "stroke.set", json!({"startArrow": head}));
    let before = app.session.paint.clone();
    let mut p = Panel::new(app, stroke::show);
    for cleared in [false, true] {
        p.click_role("Scale 1", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("25");
        assert_eq!(p.app().session.new_art_stroke().arrow_scale, (25.0, 100.0));
        if cleared {
            p.key(Key::A, Modifiers::COMMAND);
            p.key(Key::Backspace, Modifiers::NONE);
        } else {
            p.key(Key::Escape, Modifiers::NONE);
        }
        assert!(p.app().session.paint == before, "cleared: {cleared}");
    }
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
