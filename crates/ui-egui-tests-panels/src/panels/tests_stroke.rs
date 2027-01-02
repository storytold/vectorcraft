//! Headless frames of the Stroke panel: its Dashed Line section, its row layout, what its number fields edit, and what
//! its arrowhead and profile controls show for several strokes.

use craft::behavior::Mixed;
use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_doc::{ArrowAlign, NodeId, WidthProfile};

use crate::tests::panel_harness::Panel;
// PLAN: assumed path of object-panels-w8's `Panel` harness (op.A15).
use super::tests_appearance::{app_with_rect, run};
use super::*;

include!("../../../ui-egui/src/tests/support/panels/tests_stroke.rs");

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

#[test]
fn an_unfinished_value_does_not_reach_another_line_with_the_same_stroke() {
    type Read = fn(&vectorcraft_doc::StrokeLayer) -> f64;
    let fields: [(&str, Read); 6] = [
        ("Weight", |s| s.width),
        ("Miter limit", |s| s.miter_limit),
        ("Dash 1", |s| s.dash.as_ref().map_or(0.0, |d| d.pattern[0])),
        ("Gap 1", |s| s.dash.as_ref().map_or(0.0, |d| d.pattern[1])),
        ("Dash offset", |s| s.dash.as_ref().map_or(0.0, |d| d.offset)),
        ("Scale 1", |s| s.arrow_scale.0),
    ];
    for (name, read) in fields {
        let (app, a, b) = two_lines();
        let before = read(&stroke_of(&app, a));
        assert_eq!(before, read(&stroke_of(&app, b)), "{name}: both lines start with one value");
        let mut p = Panel::new(app, stroke::show);
        start_typing(&mut p, name);
        p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        p.frame();
        assert_ne!(p.value_role(name, Role::SPIN_BUTTON).as_deref(), Some("3+"), "{name}: the field drops the value typed for a");
        finish_typing(&mut p);
        let app = p.app();
        assert_eq!((read(&stroke_of(&app, a)), read(&stroke_of(&app, b))), (before, 5.0), "{name}: b takes 5, not 3+5");
    }
}

#[test]
fn changing_the_new_art_width_drops_an_unfinished_weight_on_a_selected_path() {
    let mut app = app_with_rect();
    let id = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "stroke.set", json!({"weight": 2}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("stroke.set", json!({"defaultsOnly": true, "weight": 7})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    assert_ne!(app.session.paint.stroke_width, 4.0, "the new-art width does not receive the unfinished expression");
    assert_eq!(stroke_of(&app, id).width, 1.0);
}

#[test]
fn replacing_the_new_art_stroke_drops_an_unfinished_weight() {
    let (mut app, _, _) = two_lines();
    run(&mut app, "select.set", json!({"ids": []}));
    let before = app.session.new_art_stroke();
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("stroke.set", json!({"cap": "round"})).unwrap();
    assert_eq!(p.app().session.new_art_stroke().width, before.width);
    assert_ne!(p.app().session.new_art_stroke().cap, before.cap);
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    assert_eq!(p.app().session.new_art_stroke().width, 5.0);
}

#[test]
fn adding_an_identical_new_art_stroke_drops_an_unfinished_weight() {
    let (mut app, _, _) = two_lines();
    let name = run(&mut app, "graphicStyle.new", json!({"name": "Stroke"}))["name"].as_str().unwrap().to_owned();
    run(&mut app, "select.set", json!({"ids": []}));
    run(&mut app, "graphicStyle.apply", json!({"name": name}));
    let before = app.session.new_art();
    assert_eq!(before.items.iter().filter(|item| !item.is_fill()).count(), 1);
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("graphicStyle.apply", json!({"name": name, "add": true})).unwrap();
    let after = p.app().session.new_art();
    assert_eq!(after.items.iter().filter(|item| !item.is_fill()).count(), 2);
    assert_eq!(before.stroke(), after.stroke());
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!(app.session.new_art_stroke().width, 5.0);
    assert_eq!(app.session.new_art().items.iter().filter(|item| !item.is_fill()).count(), 2, "new art keeps both strokes");
    assert!(app.session.new_art().items.iter().all(|item| match item {
        vectorcraft_doc::AppearanceItem::Stroke(stroke) => stroke.width != 8.0,
        _ => true,
    }));
}

#[test]
fn changing_a_later_character_stroke_drops_an_unfinished_weight() {
    use vectorcraft_doc::NodeKind;
    let mut app = app_with_rect();
    let id = NodeId(run(&mut app, "text.create", json!({"x": 20, "y": 100, "text": "Stroke"}))["id"].as_u64().unwrap());
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    run(&mut app, "paint.setStroke", json!({"color": "#ff0000"}));
    let before = app.session.shown_stroke().unwrap().width;
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("text.setRangeStyle", json!({"id": id.0, "start": 2, "end": 6, "strokeOptions": {"weight": 2}})).unwrap();
    assert_eq!(p.app().session.shown_stroke().unwrap().width, before);
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.plain_text(), "Stroke");
    assert!(!t.runs.is_empty(), "the text keeps its runs");
    assert!(t.runs.iter().all(|run| run.style.stroke_width == 1.0), "each character takes the fresh weight");
}

#[test]
fn a_collapsed_type_caret_drops_an_unfinished_weight_when_other_characters_change() {
    use vectorcraft_doc::NodeKind;
    let mut app = app_with_rect();
    let id = NodeId(run(&mut app, "text.create", json!({"x": 20, "y": 100, "text": "Stroke"}))["id"].as_u64().unwrap());
    run(&mut app, "text.setRangeStyle", json!({"id": id.0, "strokeOptions": {"weight": 1}}));
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 1, "caret": 1}));
    assert_eq!(character::text_editing(&app), Some((id, 1, 1)));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("text.setRangeStyle", json!({"id": id.0, "start": 3, "end": 6, "strokeOptions": {"weight": 2}})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.plain_text(), "Stroke");
    assert!(!t.runs.is_empty(), "the text keeps its runs");
    assert!(t.runs.iter().all(|run| run.style.stroke_width != 4.0), "the unfinished expression reaches no character");
    assert!(t.runs.iter().all(|run| run.style.stroke_width == 1.0), "the fresh weight edits the whole frame");
}

#[test]
fn moving_a_run_boundary_in_selected_characters_drops_an_unfinished_weight() {
    use vectorcraft_doc::NodeKind;
    let mut app = app_with_rect();
    let id = NodeId(run(&mut app, "text.create", json!({"x": 20, "y": 100, "text": "Stroke"}))["id"].as_u64().unwrap());
    run(&mut app, "text.setRangeStyle", json!({"id": id.0, "start": 0, "end": 2, "strokeOptions": {"weight": 1}}));
    run(&mut app, "text.setRangeStyle", json!({"id": id.0, "start": 2, "end": 6, "strokeOptions": {"weight": 2}}));
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 1, "caret": 5}));
    assert_eq!(character::text_editing(&app), Some((id, 1, 5)));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("text.setRangeStyle", json!({"id": id.0, "start": 2, "end": 3, "strokeOptions": {"weight": 1}})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    assert!(t.runs.iter().all(|run| run.style.stroke_width != 4.0), "the unfinished expression reaches no character");
    let widths: Vec<_> = t.runs.iter().map(|run| (run.text.as_str(), run.style.stroke_width)).collect();
    assert_eq!(widths, [("Strok", 1.0), ("e", 2.0)], "the fresh weight edits only the selected characters");
}

/// A Weight left blank, or one Escape cancels, keeps the text being typed and its open typing edit.
#[test]
fn a_weight_that_sets_nothing_keeps_the_text_being_typed() {
    use vectorcraft_doc::NodeKind;
    let mut app = app_with_rect();
    let id = NodeId(run(&mut app, "text.create", json!({"x": 20, "y": 100, "text": "Stroke"}))["id"].as_u64().unwrap());
    run(&mut app, "text.setRangeStyle", json!({"id": id.0, "strokeOptions": {"weight": 1}}));
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.begin_interaction("Typing").unwrap();
    app.session.preview("text.editRange", &json!({"id": id.0, "start": 6, "end": 6, "insert": "s"})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 0, "caret": 7}));
    let mut p = Panel::new(app, stroke::show);
    for end in [Key::Enter, Key::Escape] {
        p.click_role("Weight", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("4");
        p.key(Key::A, Modifiers::COMMAND);
        p.key(Key::Backspace, Modifiers::NONE);
        p.key(end, Modifiers::NONE);
        let app = p.app();
        let st = app.session.active().unwrap();
        let NodeKind::Text(t) = &st.doc.node(id).unwrap().kind else { panic!("type") };
        assert_eq!(t.plain_text(), "Strokes", "{end:?} keeps the typed text");
        assert!(!t.runs.is_empty(), "{end:?} keeps the text runs");
        assert!(t.runs.iter().all(|run| run.style.stroke_width == 1.0), "{end:?} sets no weight");
        assert!(st.interaction.as_ref().is_some_and(|it| it.label == "Typing"), "{end:?} leaves the typing open");
    }
}

/// An object's Weight left blank after a value showed puts back the weight the edit began with.
#[test]
fn a_blank_weight_puts_the_objects_weight_back() {
    let (app, a, _) = two_lines();
    let before = stroke_of(&app, a).width;
    let mut p = Panel::new(app, stroke::show);
    p.click_role("Weight", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("7");
    assert_eq!(stroke_of(&p.app(), a).width, 7.0, "the typed weight shows");
    p.key(Key::A, Modifiers::COMMAND);
    p.key(Key::Backspace, Modifiers::NONE);
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(stroke_of(&p.app(), a).width, before);
    assert!(!p.app().session.in_interaction(), "no preview is open");
}

/// Enables drags on numeric field bodies while showing the Stroke panel.
fn show_with_field_scrubbing(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::runtime::env::{ScrubDrags, with_env};
    with_env(
        ui,
        |env| {
            env.values.set(ScrubDrags::FieldAndLabel);
        },
        |ui| stroke::show(app, ui),
    );
}

#[test]
fn moving_another_stroke_to_the_top_ends_a_held_dash_scrub() {
    let (mut app, a, _) = two_lines();
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "stroke.set", json!({"dash": [12, 12]}));
    run(&mut app, "appearance.moveItem", json!({"from": 0, "to": 2}));
    assert_eq!(app.session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().rposition(|item| !item.is_fill()), Some(1));
    let mut p = Panel::new(app, show_with_field_scrubbing);
    p.drag_hold_role("Dash 1", Role::SPIN_BUTTON, egui::vec2(12.0, 0.0));
    let first = stroke_of(&p.app(), a).dash.unwrap().pattern[0];
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(24.0, 0.0))]);
    assert!(stroke_of(&p.app(), a).dash.unwrap().pattern[0] > first, "the held gesture changes its starting stroke");
    p.app().run("appearance.moveItem", json!({"from": 0, "to": 2})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().rposition(|item| !item.is_fill()), Some(2));
    let before = stroke_of(&p.app(), a);
    p.frame();
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(48.0, 0.0))]);
    p.frame();
    p.release();
    assert_eq!(stroke_of(&p.app(), a), before, "later pointer moves leave the new top stroke unchanged");
}

#[test]
fn swapping_the_top_strokes_ends_a_held_scrub_at_the_same_row() {
    let (mut app, a, _) = two_lines();
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "stroke.set", json!({"dash": [12, 12]}));
    let top = app.session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().rposition(|item| !item.is_fill());
    let mut p = Panel::new(app, show_with_field_scrubbing);
    p.drag_hold_role("Dash 1", Role::SPIN_BUTTON, egui::vec2(12.0, 0.0));
    let first = stroke_of(&p.app(), a).dash.unwrap().pattern[0];
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(24.0, 0.0))]);
    p.frame();
    assert!(stroke_of(&p.app(), a).dash.unwrap().pattern[0] > first, "the scrub keeps changing its starting stroke");
    p.app().run("appearance.moveItem", json!({"from": 1, "to": 2})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().rposition(|item| !item.is_fill()), top);
    let before = stroke_of(&p.app(), a);
    p.frame();
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(48.0, 0.0))]);
    p.frame();
    p.release();
    assert_eq!(stroke_of(&p.app(), a), before, "the held scrub leaves the replacement stroke unchanged");
}

#[test]
fn changing_global_edit_members_drops_an_unfinished_weight() {
    for change in ["start", "stop", "exclude"] {
        let mut app = app_with_rect();
        let a = app.session.active().unwrap().selection.objects[0];
        let b = NodeId(run(&mut app, "edit.duplicate", json!({"dx": 20}))["ids"][0].as_u64().unwrap());
        let c = NodeId(run(&mut app, "edit.duplicate", json!({"dy": 20}))["ids"][0].as_u64().unwrap());
        run(&mut app, "select.set", json!({"ids": [a.0]}));
        if change != "start" {
            run(&mut app, "select.globalEdit", json!({}));
            assert_eq!(app.session.active().unwrap().global_edit.as_ref().unwrap().members.len(), 3);
        }
        let before = [a, b, c].map(|id| stroke_of(&app, id));
        let mut p = Panel::new(app, stroke::show);
        start_typing(&mut p, "Weight");
        if change == "exclude" {
            p.app().run("select.globalEditExclude", json!({"id": b.0})).unwrap();
        } else {
            p.app().run("select.globalEdit", json!({})).unwrap();
        }
        p.frame();
        assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"), "{change}: the draft is dropped");
        finish_typing(&mut p);
        for (id, before) in [a, b, c].into_iter().zip(before) {
            let after = stroke_of(&p.app(), id);
            assert_ne!(after.width, 8.0, "{change}: the unfinished value reaches no member");
            assert!(after.width == before.width || after.width == 5.0, "{change}: only the fresh weight can be applied");
        }
        assert_eq!(stroke_of(&p.app(), a).width, 5.0, "{change}: the field still takes a fresh weight");
    }
}

#[test]
fn replacing_text_with_the_same_byte_length_drops_an_unfinished_weight() {
    use vectorcraft_doc::NodeKind;
    let mut app = app_with_rect();
    let id = NodeId(run(&mut app, "text.create", json!({"x": 20, "y": 100, "text": "Stroke"}))["id"].as_u64().unwrap());
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    run(&mut app, "paint.setStroke", json!({"color": "#ff0000"}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("text.setText", json!({"id": id.0, "text": "Weight"})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    let app = p.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.plain_text(), "Weight");
    assert!(!t.runs.is_empty(), "the replacement text has runs");
    assert!(t.runs.iter().all(|run| run.style.stroke_width == 5.0), "the replacement text takes only the fresh value");
}

#[test]
fn a_new_art_weight_scrub_keeps_going() {
    let (mut app, _, _) = two_lines();
    run(&mut app, "select.set", json!({"ids": []}));
    let mut p = Panel::new(app, stroke::show);
    p.drag_hold_role("Weight", Role::LABEL, egui::vec2(12.0, 0.0));
    let first = p.app().session.new_art_stroke().width;
    p.frame();
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(24.0, 0.0))]);
    p.frame();
    let further = p.app().session.new_art_stroke().width;
    assert!(further > first, "the held scrub keeps increasing the new-art weight");
    p.release();
    assert_eq!(p.app().session.new_art_stroke().width, further);
}

#[test]
fn an_unfinished_weight_stays_with_its_line_and_document() {
    let (mut app, a, _) = two_lines();
    // A second document built the same way: its line `a` has the same id and weight.
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let other = run(&mut app, "shape.line", json!({"x1": 10, "y1": 50, "x2": 190, "y2": 50}))["id"].as_u64().unwrap();
    assert_eq!(other, a.0, "both documents' lines have the same id");
    run(&mut app, "select.set", json!({"ids": [a.0]}));
    run(&mut app, "document.activate", json!({"index": 0}));
    let mut p = Panel::new(app, stroke::show);

    // With the selection and the document unchanged, the value typed so far is kept: 3+5 gives 8.
    start_typing(&mut p, "Weight");
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), a).width, 8.0, "an unchanged target keeps the typed value");
    p.app().run("stroke.set", json!({"weight": 1})).unwrap();

    // Another document with the same selection drops it.
    start_typing(&mut p, "Weight");
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    p.frame();
    finish_typing(&mut p);
    let width = |index: u64| {
        p.app().run("document.activate", json!({"index": index})).unwrap();
        stroke_of(&p.app(), a).width
    };
    assert_eq!((width(0), width(1)), (1.0, 5.0), "the other document takes 5 pt");
}

#[test]
fn an_unfinished_weight_is_dropped_by_file_revert() {
    let (mut app, a, _) = two_lines();
    let dir = vectorcraft_testkit::TempDir::new("stroke-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Lines.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the lines as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");

    // The restored document has the same line and, selected again, the same selection.
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), a).width, 5.0, "Revert drops the unfinished value");
}

#[test]
fn an_unfinished_weight_is_dropped_when_its_layer_is_targeted() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "edit.clear", json!({"ids": [b.0]}));
    let layer = app.session.active().unwrap().doc.parent_of(a).unwrap();
    // The layer's rows match the path's: a fill under a 1 pt stroke.
    run(&mut app, "appearance.addFill", json!({"ids": [layer.0]}));
    run(&mut app, "appearance.addStroke", json!({"ids": [layer.0]}));
    assert_eq!(stroke_of(&app, a).width, stroke_of(&app, layer).width);
    let fills = |id: NodeId| -> Vec<bool> {
        app.session.active().unwrap().doc.node(id).unwrap().appearance.items.iter().map(|item| item.is_fill()).collect()
    };
    assert_eq!(fills(a), fills(layer), "the path and the layer have their rows in one order");
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    // The path stays selected, and `stroke.set` with no active row still edits the path's stroke.
    p.app().run("layer.target", json!({"id": layer.0})).unwrap();
    assert_eq!(p.app().session.active().unwrap().selection.objects, [a]);
    assert_eq!(p.app().session.appearance_item(), None, "no row is active");
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!((stroke_of(&app, a).width, stroke_of(&app, layer).width), (5.0, 1.0), "the subject change drops the draft and the layer keeps 1 pt");
}

#[test]
fn an_unfinished_weight_is_dropped_when_strokes_of_one_color_swap_places() {
    let (mut app, a, _) = two_lines();
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "stroke.set", json!({"cap": "round"}));
    let strokes: Vec<usize> = {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [bottom, top] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        let (lower, upper) = (ap.stroke_at(Some(bottom)).unwrap(), ap.stroke_at(Some(top)).unwrap());
        assert_eq!((&lower.paint, lower.width), (&upper.paint, upper.width));
        assert_ne!(lower.cap, upper.cap);
    }
    let before = stroke_of(&app, a);
    assert_eq!(app.session.appearance_item(), None);
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.moveItem", json!({"from": top, "to": bottom})).unwrap();
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let moved = app.session.active().unwrap().doc.node(a).unwrap().appearance.stroke_at(Some(bottom)).unwrap();
    assert_eq!((moved.cap, moved.width), (before.cap, before.width), "the moved stroke keeps its weight");
    let shown = stroke_of(&app, a);
    assert_ne!(shown.cap, before.cap, "the other stroke is now on top");
    assert_eq!(shown.width, 5.0, "the top stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_strokes_that_differ_in_miter_limit_swap() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "stroke.set", json!({"miterLimit": 4}));
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "stroke.set", json!({"miterLimit": 10}));
    let strokes: Vec<usize> = {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [bottom, top] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        let (lower, upper) = (ap.stroke_at(Some(bottom)).unwrap(), ap.stroke_at(Some(top)).unwrap());
        assert_eq!(lower.width, upper.width);
        assert_eq!((lower.miter_limit, upper.miter_limit), (4.0, 10.0));
        let mut matched = upper.clone();
        matched.miter_limit = lower.miter_limit;
        assert_eq!(lower, &matched, "only the miter limits differ");
    }
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.moveItem", json!({"from": top, "to": bottom})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    let app = p.app();
    let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
    let (lower, upper) = (ap.stroke_at(Some(bottom)).unwrap(), ap.stroke_at(Some(top)).unwrap());
    assert_eq!((lower.miter_limit, upper.miter_limit), (10.0, 4.0));
    assert_eq!((lower.width, upper.width), (1.0, 5.0), "the top stroke takes a fresh 5 pt, not 3+5");
}

#[test]
fn a_miter_only_stroke_swap_drops_the_miter_draft() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [b.0]}));
    run(&mut app, "stroke.set", json!({"miterLimit": 6}));
    let lower = stroke_of(&app, b);
    run(&mut app, "appearance.addStroke", json!({}));
    let upper = stroke_of(&app, a);
    app.session
        .edit("Strokes", |d, _| {
            let ap = &mut d.node_mut(b).unwrap().appearance;
            let indices: Vec<_> = (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect();
            *ap.stroke_at_mut(Some(indices[0])).unwrap() = lower.clone();
            *ap.stroke_at_mut(Some(indices[1])).unwrap() = upper.clone();
            Ok(())
        })
        .unwrap();
    let strokes: Vec<_> = {
        let ap = &app.session.active().unwrap().doc.node(b).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [bottom, top] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    let mut matched = lower.clone();
    matched.miter_limit = upper.miter_limit;
    assert_eq!(matched, upper, "only the miter limits differ");
    assert_ne!(lower.miter_limit, upper.miter_limit);
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let shown = current_stroke(&app).unwrap().miter_limit;
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Miter limit");
    assert_eq!(p.value_role("Miter limit", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    p.app().run("appearance.moveItem", json!({"ids": [b.0], "from": top, "to": bottom})).unwrap();
    p.frame();
    assert_eq!(current_stroke(&p.app()).unwrap().miter_limit, shown, "the first path keeps the shown value");
    assert_ne!(p.value_role("Miter limit", Role::SPIN_BUTTON).as_deref(), Some("3+"), "the field drops the draft");
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    for id in [a, b] {
        let ap = &app.session.active().unwrap().doc.node(id).unwrap().appearance;
        for i in 0..ap.items.len() {
            if let Some(stroke) = ap.stroke_at(Some(i)) {
                assert_ne!(stroke.miter_limit, 4.0, "the draft cannot reach either path's strokes");
            }
        }
    }
}

#[test]
fn an_unfinished_weight_is_dropped_when_strokes_swap_places() {
    let (mut app, a, _) = two_lines();
    run(&mut app, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "paint.setStroke", json!({"color": "#0000ff"}));
    let strokes: Vec<usize> = {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [bottom, top] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    let before = stroke_of(&app, a);
    assert_eq!(app.session.appearance_item(), None);
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.moveItem", json!({"from": top, "to": bottom})).unwrap();
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
    let moved = ap.stroke_at(Some(bottom)).unwrap();
    assert_eq!((moved.paint.clone(), moved.width), (before.paint.clone(), before.width), "the moved stroke keeps its weight");
    let shown = stroke_of(&app, a);
    assert_ne!(shown.paint, before.paint, "the other stroke is now on top");
    assert_eq!(shown.width, 5.0, "the top stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_the_group_gets_its_own_stroke() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "object.group", json!({}));
    let group = app.session.active().unwrap().selection.objects[0];
    assert!(app.session.active().unwrap().doc.node(group).unwrap().appearance.stroke().is_none());
    let before = stroke_of(&app, a).width;
    assert_eq!(stroke_of(&app, b).width, before);
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.addStroke", json!({"ids": [group.0]})).unwrap();
    assert_eq!(stroke_of(&p.app(), group).width, before, "the group's stroke has the members' weight");
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), group).width, 5.0, "the group's stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_a_group_member_gets_a_stroke_on_top() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "object.group", json!({}));
    let group = app.session.active().unwrap().selection.objects[0];
    assert!(app.session.active().unwrap().doc.node(group).unwrap().appearance.stroke().is_none());
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.addStroke", json!({"ids": [a.0]})).unwrap();
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), a).width, 5.0, "the member's top stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_arrowhead_scale_is_dropped_when_a_stroked_group_gets_a_stroke_on_top() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "object.group", json!({}));
    let group = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "appearance.addStroke", json!({"ids": [group.0]}));
    assert!(app.session.active().unwrap().doc.node(group).unwrap().appearance.stroke().is_some());
    assert_eq!(app.session.appearance_item(), None, "no row is active");
    run(&mut app, "stroke.set", json!({"startArrow": "Triangle"}));
    let members = [a, b].map(|id| stroke_of(&app, id));
    let before = stroke_of(&app, group).arrow_scale;
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Scale 1");
    p.app().run("appearance.duplicateItem", json!({"ids": [group.0], "index": 0})).unwrap();
    assert_eq!(stroke_of(&p.app(), group).arrow_scale, before, "the new top stroke has the same arrowhead scale");
    assert_eq!(p.app().session.active().unwrap().selection.objects, [group]);
    assert_eq!(p.app().session.appearance_item(), None, "no row is active");
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), group).arrow_scale.0, 5.0, "the group's top stroke takes 5, not 3+5");
    assert_eq!([a, b].map(|id| stroke_of(&p.app(), id)), members, "the members keep their strokes");
}

/// The weight the Stroke panel's field shows after `weight` is typed into it.
fn typed_weight(app: VectorcraftApp, weight: &str) -> (Panel, Option<String>) {
    let mut p = Panel::new(app, stroke::show);
    p.type_into("Weight", weight);
    p.frame();
    let shown = p.value_role("Weight", Role::SPIN_BUTTON);
    (p, shown)
}

/// #11855: a path selected in a compound path takes the weight on the compound path, and the field
/// shows that weight, not the one of the path's own stroke, which is never drawn.
#[test]
fn the_weight_typed_for_a_member_of_a_compound_stays_in_the_field() {
    for make in ["object.compoundPath.make", "object.compoundShape.make"] {
        let (mut app, a, b) = two_lines();
        run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
        let compound = NodeId(run(&mut app, make, json!({}))["id"].as_u64().unwrap());
        let d = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        d.node_mut(a).unwrap().appearance.set_stroke(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
        d.node_mut(a).unwrap().appearance.stroke_mut().unwrap().width = 2.975;
        run(&mut app, "select.set", json!({"ids": [a.0]}));
        let (mut p, shown) = typed_weight(app, "7");
        assert_eq!(shown.as_deref(), Some("7 pt"), "{make}: the field keeps the typed weight");
        assert_eq!(stroke_of(&p.app(), compound).width, 7.0, "{make}");
        assert_eq!(stroke_of(&p.app(), a).width, 2.975, "{make}: the member's own stroke is left alone");
        p.app().run("edit.undo", json!({})).unwrap();
        p.frame();
        assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("7 pt"), "{make}: one undo step");
    }
}

/// A group with a stroke of its own takes the weight on that stroke, and the field shows it, not a
/// member's.
#[test]
fn the_weight_typed_for_a_group_with_its_own_stroke_stays_in_the_field() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "object.group", json!({}));
    let group = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "appearance.addStroke", json!({"ids": [group.0]}));
    let before = stroke_of(&app, a).width;
    let (p, shown) = typed_weight(app, "7");
    assert_eq!(shown.as_deref(), Some("7 pt"));
    let app = p.app();
    assert_eq!((stroke_of(&app, group).width, stroke_of(&app, a).width), (7.0, before));
}

#[test]
fn an_unfinished_weight_is_dropped_when_a_stroke_is_added_to_the_compound_of_a_selected_member() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let compound = NodeId(run(&mut app, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap());
    run(&mut app, "select.set", json!({"ids": [a.0]}));
    assert_eq!(app.session.active().unwrap().selection.objects, [a]);
    assert_eq!(app.session.active().unwrap().doc.parent_of(a), Some(compound));
    let before = stroke_of(&app, compound).width;
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.addStroke", json!({"ids": [compound.0]})).unwrap();
    assert_eq!(p.app().session.active().unwrap().selection.objects, [a]);
    assert_eq!(p.app().session.appearance_item(), None, "no row is active");
    assert_eq!(stroke_of(&p.app(), compound).width, before, "the top stroke has the same weight");
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let widths: Vec<f64> = app.session.active().unwrap().doc.node(compound).unwrap().appearance.painted_strokes().map(|s| s.width).collect();
    assert_eq!(widths, [before, 5.0], "the compound's new top stroke takes 5 pt, not 3+5");
    assert!(app.session.active().unwrap().doc.node(a).unwrap().appearance.stroke().is_none(), "the member has no stroke of its own");
}

#[test]
fn an_unfinished_weight_is_dropped_when_another_symbol_part_is_selected() {
    let (mut app, a, b) = two_lines();
    let instance = run(&mut app, "symbol.new", json!({"name": "Lines", "ids": [a.0, b.0], "type": "dynamic"}))["id"].as_u64().unwrap();
    run(&mut app, "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("symbol.instance.selectPart", json!({"id": instance, "path": [1]})).unwrap();
    p.frame();
    assert_eq!(p.app().session.active().unwrap().selection.objects, [NodeId(instance)]);
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"), "the field drops the first part's draft");
}

#[test]
fn an_unfinished_weight_is_dropped_when_the_live_paint_bucket_is_chosen() {
    let (app, a, _) = two_lines();
    assert_eq!(stroke_of(&app, a).width, app.session.paint.stroke_width, "the line and the bucket's stroke have one weight");
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().session.select_tool("livePaintBucket", Default::default()).unwrap();
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!((stroke_of(&app, a).width, app.session.paint.stroke_width), (1.0, 5.0), "the bucket's stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_other_characters_are_selected() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let v = ViewInfo::default();
    app.session.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(k, 50.0, 200.0), v).unwrap();
    }
    app.session.tool_text("Make this bold", v).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().session.set_tool_option("select", &json!({"start": 5, "end": 9}));
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let id = app.session.active().unwrap().selection.objects[0];
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
    let widths: Vec<(&str, f64)> = t.runs.iter().map(|r| (r.text.as_str(), r.style.stroke_width)).collect();
    assert_eq!(widths, [("Make ", 0.0), ("this", 5.0), (" bold", 0.0)], "the second selection takes 5 pt, not 3+5");
}

#[test]
fn a_weight_scrub_that_creates_the_stroke_keeps_going() {
    let (mut app, a, _) = two_lines();
    let stroke = app.session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().position(|item| !item.is_fill()).unwrap();
    run(&mut app, "appearance.removeItem", json!({"index": stroke}));
    assert!(app.session.active().unwrap().doc.node(a).unwrap().appearance.stroke().is_none());
    let original = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut p = Panel::new(app, stroke::show);
    p.drag_hold_role("Weight", Role::LABEL, egui::vec2(12.0, 0.0));
    let first = stroke_of(&p.app(), a).width;
    p.frame();
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(24.0, 0.0))]);
    p.frame();
    let further = stroke_of(&p.app(), a).width;
    assert!(further > first, "the held scrub keeps increasing the weight after creating the stroke: {first} to {further}");
    p.release();
    assert_eq!(stroke_of(&p.app(), a).width, further, "release keeps the weight from the whole drag");
    {
        let app = p.app();
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        assert_eq!(ap.items.iter().filter(|item| !item.is_fill()).count(), 1, "the scrub creates exactly one stroke row");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the whole scrub is one undo step");
    }
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc, original, "one undo removes the scrub's stroke");
}

#[test]
fn an_unfinished_weight_is_dropped_when_a_stroke_is_added_on_top() {
    let (app, a, _) = two_lines();
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    // The new stroke has the line's 1 pt and goes on top, where `stroke.set` edits with no active row.
    p.app().run("appearance.addStroke", json!({})).unwrap();
    assert_eq!(p.app().session.appearance_item(), None, "no row is active");
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    let widths: Vec<f64> = app.session.active().unwrap().doc.node(a).unwrap().appearance.painted_strokes().map(|s| s.width).collect();
    assert_eq!(widths, [1.0, 5.0], "the new top stroke takes 5 pt, not 3+5");
}

#[test]
fn an_unfinished_weight_is_dropped_when_a_fill_is_added() {
    let (app, a, _) = two_lines();
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    // A fill on top leaves the stroke `stroke.set` edits as it was.
    p.app().run("appearance.addFill", json!({})).unwrap();
    p.frame();
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), a).width, 5.0, "the edit state change drops the unfinished value");
}

#[test]
fn an_unfinished_weight_in_an_appearance_row_does_not_reach_another_line() {
    let (app, a, b) = two_lines();
    let mut p = Panel::new(app, appearance::show);
    start_typing(&mut p, "Weight");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!((stroke_of(&app, a).width, stroke_of(&app, b).width), (1.0, 5.0), "b takes 5 pt, not 3+5");
}

#[test]
fn changing_global_edit_members_drops_an_unfinished_appearance_weight() {
    for change in ["start", "stop", "exclude"] {
        let mut app = app_with_rect();
        let a = app.session.active().unwrap().selection.objects[0];
        let b = NodeId(run(&mut app, "edit.duplicate", json!({"dx": 20}))["ids"][0].as_u64().unwrap());
        let c = NodeId(run(&mut app, "edit.duplicate", json!({"dy": 20}))["ids"][0].as_u64().unwrap());
        run(&mut app, "select.set", json!({"ids": [a.0]}));
        if change != "start" {
            run(&mut app, "select.globalEdit", json!({}));
            assert_eq!(app.session.active().unwrap().global_edit.as_ref().unwrap().members.len(), 3);
        }
        let before = [a, b, c].map(|id| stroke_of(&app, id));
        let mut p = Panel::new(app, appearance::show);
        start_typing(&mut p, "Weight");
        if change == "exclude" {
            p.app().run("select.globalEditExclude", json!({"id": b.0})).unwrap();
        } else {
            p.app().run("select.globalEdit", json!({})).unwrap();
        }
        p.frame();
        assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"), "{change}: the draft is dropped");
        finish_typing(&mut p);
        for (id, before) in [a, b, c].into_iter().zip(before) {
            let after = stroke_of(&p.app(), id);
            assert_ne!(after.width, 8.0, "{change}: the unfinished value reaches no member");
            assert!(after.width == before.width || after.width == 5.0, "{change}: only the fresh weight can be applied");
        }
        assert_eq!(stroke_of(&p.app(), a).width, 5.0, "{change}: the field still takes a fresh weight");
    }
}

#[test]
fn an_unfinished_weight_in_an_appearance_row_is_dropped_when_equal_width_strokes_swap() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "stroke.set", json!({"miterLimit": 4}));
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "stroke.set", json!({"miterLimit": 10}));
    let strokes: Vec<usize> = {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        (0..ap.items.len()).filter(|i| ap.stroke_at(Some(*i)).is_some()).collect()
    };
    let [bottom, top] = strokes[..] else { panic!("two stroke rows: {strokes:?}") };
    {
        let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
        let (lower, upper) = (ap.stroke_at(Some(bottom)).unwrap(), ap.stroke_at(Some(top)).unwrap());
        assert_eq!(lower.width, upper.width);
        assert_ne!(lower.miter_limit, upper.miter_limit);
        let mut matched = upper.clone();
        matched.miter_limit = lower.miter_limit;
        assert_eq!(lower, &matched, "only the miter limits differ");
    }
    let mut p = Panel::new(app, appearance::show);
    start_typing(&mut p, "Weight");
    p.frame();
    assert_eq!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    let focused = p.ctx().memory(|m| m.focused()).expect("the row weight has focus");
    p.app().run("appearance.moveItem", json!({"from": top, "to": bottom})).unwrap();
    p.frame();
    assert_eq!(p.ctx().memory(|m| m.focused()), Some(focused), "the same row field keeps focus across the swap");
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    let app = p.app();
    let ap = &app.session.active().unwrap().doc.node(a).unwrap().appearance;
    let widths: Vec<_> = ap
        .items
        .iter()
        .filter_map(|item| match item {
            vectorcraft_doc::AppearanceItem::Stroke(stroke) => Some(stroke.width),
            _ => None,
        })
        .collect();
    assert!(widths.iter().all(|width| *width != 8.0), "neither stroke receives 3+5: {widths:?}");
    assert_eq!(widths.iter().filter(|width| **width == 5.0).count(), 1, "the focused row takes a fresh 5 pt: {widths:?}");
}

#[test]
fn an_unfinished_group_weight_is_dropped_when_a_member_gets_a_stroke() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "object.group", json!({}));
    let group = app.session.active().unwrap().selection.objects[0];
    run(&mut app, "appearance.addStroke", json!({"ids": [group.0]}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    p.app().run("appearance.addStroke", json!({"ids": [a.0]})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    assert_eq!(stroke_of(&p.app(), group).width, 5.0, "the document change drops the unfinished value");
}

#[test]
fn a_weight_scrub_on_an_active_row_at_different_indices_keeps_going() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    let b = NodeId(run(&mut app, "shape.rectangle", json!({"x": 120, "y": 10, "width": 50, "height": 100}))["id"].as_u64().unwrap());
    run(&mut app, "appearance.addFill", json!({"ids": [b.0]}));
    run(&mut app, "appearance.moveItem", json!({"ids": [b.0], "from": 2, "to": 0}));
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "appearance.setActiveItem", json!({"index": 1}));
    for (id, index) in [(a, 1), (b, 2)] {
        assert!(app.session.active().unwrap().doc.node(id).unwrap().appearance.stroke_at(Some(index)).is_some());
    }
    let original = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut p = Panel::new(app, stroke::show);
    p.drag_hold_role("Weight", Role::LABEL, egui::vec2(12.0, 0.0));
    let first = stroke_of(&p.app(), a).width;
    assert!(first > 1.0, "the first preview changes the weight");
    assert_eq!(stroke_of(&p.app(), b).width, first, "both matched rows receive the preview");
    p.frame();
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(24.0, 0.0))]);
    p.frame();
    let further = stroke_of(&p.app(), a).width;
    assert!(further > first, "the held scrub continues after its first preview");
    assert_eq!(stroke_of(&p.app(), b).width, further);
    p.release();
    assert_eq!(stroke_of(&p.app(), a).width, further);
    assert_eq!(stroke_of(&p.app(), b).width, further);
    assert_eq!(p.app().session.active().unwrap().history.undo.len(), undo + 1, "the whole scrub is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc, original);
}

#[test]
fn a_weight_scrub_matching_a_lower_stroke_keeps_going() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    let b = NodeId(run(&mut app, "shape.rectangle", json!({"x": 120, "y": 10, "width": 50, "height": 100}))["id"].as_u64().unwrap());
    app.session
        .edit("Strokes", |d, _| {
            let top = d.node(a).unwrap().appearance.stroke().unwrap().clone();
            let ap = &mut d.node_mut(b).unwrap().appearance;
            ap.stroke_mut().unwrap().width = 2.0;
            ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(top));
            Ok(())
        })
        .unwrap();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut app, "appearance.setActiveItem", json!({"index": 1}));
    let original = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut p = Panel::new(app, stroke::show);
    // A vertical move starts the horizontal scrub without changing the weight.
    p.drag_hold_role("Weight", Role::LABEL, egui::vec2(0.0, 12.0));
    let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
    p.frame();
    assert_eq!(stroke_of(&p.app(), a).width, 2.0);
    assert_eq!(stroke_of(&p.app(), b).width, 2.0, "the top stroke receives the matching preview");
    assert!(p.app().session.active().unwrap().interaction.is_some(), "the held scrub is still running at 2 pt");
    p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(3.0, 0.0))]);
    p.frame();
    let further = stroke_of(&p.app(), a).width;
    assert!(further > 2.0, "the scrub continues past the lower stroke's weight");
    assert_eq!(stroke_of(&p.app(), b).width, further, "both top strokes keep receiving previews");
    assert_eq!(p.app().session.active().unwrap().doc.node(b).unwrap().appearance.stroke_at(Some(1)).unwrap().width, 2.0);
    p.release();
    assert_eq!(stroke_of(&p.app(), a).width, further);
    assert_eq!(stroke_of(&p.app(), b).width, further);
    assert_eq!(p.app().session.active().unwrap().history.undo.len(), undo + 1, "the scrub is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().doc, original);
}

#[test]
fn a_width_only_stroke_swap_drops_the_weight_draft() {
    let mut app = app_with_rect();
    let a = app.session.active().unwrap().selection.objects[0];
    let b = NodeId(run(&mut app, "shape.rectangle", json!({"x": 120, "y": 10, "width": 50, "height": 100}))["id"].as_u64().unwrap());
    app.session
        .edit("Strokes", |d, _| {
            let mut top = d.node(a).unwrap().appearance.stroke().unwrap().clone();
            top.width = 3.0;
            let ap = &mut d.node_mut(b).unwrap().appearance;
            ap.stroke_mut().unwrap().width = 2.0;
            ap.items.push(vectorcraft_doc::AppearanceItem::Stroke(top));
            Ok(())
        })
        .unwrap();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let mut p = Panel::new(app, stroke::show);
    assert_eq!(p.value_role("Weight", Role::SPIN_BUTTON).unwrap_or_default(), "");
    start_typing(&mut p, "Weight");
    p.app().run("appearance.moveItem", json!({"ids": [b.0], "from": 2, "to": 1})).unwrap();
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"), "the swap drops the typed value");
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    for id in [a, b] {
        let ap = &app.session.active().unwrap().doc.node(id).unwrap().appearance;
        assert!(ap.painted_strokes().all(|s| s.width != 4.0), "no stroke receives the discarded 3+1 draft");
    }
    assert_eq!((stroke_of(&app, a).width, stroke_of(&app, b).width), (1.0, 1.0), "the fresh value reaches both top strokes");
}

#[test]
fn an_empty_groups_new_art_stroke_change_drops_an_unfinished_weight() {
    let (mut app, _, _) = two_lines();
    let group = app
        .session
        .edit("Empty group", |doc, _| {
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, vectorcraft_doc::Node::group(id, vec![]))?;
            Ok(id)
        })
        .unwrap();
    run(&mut app, "select.set", json!({"ids": [group.0]}));
    let mut p = Panel::new(app, stroke::show);
    start_typing(&mut p, "Weight");
    let before = p.app().session.new_art_stroke();
    p.app().run("stroke.set", json!({"cap": "round"})).unwrap();
    let after = p.app().session.new_art_stroke();
    assert_eq!(after.width, before.width);
    assert_ne!(after.cap, before.cap);
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    assert_eq!(p.app().session.new_art_stroke().width, 5.0, "new art receives only the fresh value");
}

#[test]
fn simplifying_the_new_art_stack_drops_an_unfinished_appearance_weight() {
    let mut app = app_with_rect();
    run(&mut app, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut app, "appearance.addStroke", json!({}));
    run(&mut app, "select.none", json!({}));
    let inherited = app.session.new_art();
    assert_eq!(inherited.items.len(), 3, "a fill below two strokes");
    let lower = inherited.stroke_at(Some(1)).unwrap();
    assert_eq!(lower.width, inherited.stroke_at(Some(2)).unwrap().width);
    let mut p = Panel::new(app, appearance::show);
    p.click_role_nth("Weight", Role::SPIN_BUTTON, 1);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");
    p.frame();
    assert!(p.shows_value("3+"), "the lower stroke holds the unfinished value");
    let revision = p.app().session.active().unwrap().revision;
    p.app().run("appearance.setNewArtBasic", json!({"on": true})).unwrap();
    assert_eq!(p.app().session.active().unwrap().revision, revision, "only the preference changes");
    assert_eq!(p.app().session.new_art().items.len(), 2, "one stroke survives at the lower stroke's row index");
    p.frame();
    assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
    finish_typing(&mut p);
    assert_eq!(p.app().session.new_art_stroke().width, 5.0, "new art receives 5 pt, not 3+5");
}

#[test]
fn unlocking_a_global_edit_member_drops_an_unfinished_weight() {
    for show in [stroke::show, appearance::show] {
        let mut app = app_with_rect();
        let a = app.session.active().unwrap().selection.objects[0];
        let b = NodeId(run(&mut app, "edit.duplicate", json!({"dx": 20}))["ids"][0].as_u64().unwrap());
        run(&mut app, "select.set", json!({"ids": [a.0]}));
        run(&mut app, "select.globalEdit", json!({}));
        run(&mut app, "object.lock", json!({"ids": [b.0]}));
        assert!(app.session.active().unwrap().global_edit.as_ref().unwrap().members.iter().any(|(id, _)| *id == b));
        let mut p = Panel::new(app, show);
        start_typing(&mut p, "Weight");
        p.app().run("object.unlockAll", json!({})).unwrap();
        assert!(!p.app().session.active().unwrap().doc.node(b).unwrap().locked);
        p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        assert_eq!(p.app().session.active().unwrap().global_edit.as_ref().unwrap().members.len(), 2);
        p.frame();
        assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
        finish_typing(&mut p);
        assert_ne!(stroke_of(&p.app(), b).width, 8.0, "the unfinished expression does not reach the unlocked member");
    }
}

#[test]
fn an_outside_appearance_change_ends_a_held_scrub() {
    for name in ["Miter limit", "Dash 1", "Gap 1", "Dash offset", "Scale 1"] {
        let (app, a, _) = two_lines();
        let mut p = Panel::new(app, show_with_field_scrubbing);
        p.drag_hold_role(name, Role::SPIN_BUTTON, egui::vec2(12.0, 0.0));
        p.app().run("appearance.setItem", json!({"index": 0, "opacity": 0.5})).unwrap();
        let before = stroke_of(&p.app(), a);
        p.frame();
        let at = p.ctx().input(|i| i.pointer.latest_pos()).unwrap();
        p.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(48.0, 0.0))]);
        p.frame();
        p.release();
        assert_eq!(stroke_of(&p.app(), a), before, "{name}: later pointer moves leave the changed stroke alone");
    }
}

#[test]
fn rebasing_a_tool_preview_drops_an_unfinished_weight() {
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for show in [stroke::show, appearance::show] {
        let (mut app, a, b) = two_lines();
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        app.session.select_tool("selection", view).unwrap();
        for (kind, x) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 60.0)] {
            app.session.pointer(&PointerEvent::new(kind, x, 50.0), view).unwrap();
        }
        assert!(app.session.active().unwrap().interaction.as_ref().unwrap().by_tool());
        let mut p = Panel::new(app, show);
        start_typing(&mut p, "Weight");
        let revision = p.app().session.active().unwrap().interaction.as_ref().unwrap().revision;
        p.app().run("appearance.setItem", json!({"ids": [b.0], "index": 1, "opacity": 0.5})).unwrap();
        assert!(p.app().session.active().unwrap().interaction.as_ref().unwrap().revision > revision);
        p.frame();
        assert_ne!(p.value_role("Weight", Role::SPIN_BUTTON).as_deref(), Some("3+"));
        finish_typing(&mut p);
        assert_eq!(stroke_of(&p.app(), a).width, 5.0, "the rebased document receives only the fresh value");
        assert_ne!(stroke_of(&p.app(), b).width, 8.0, "the unfinished expression reaches no other stroke");
    }
}

/// The Control bar's weight field, focused at `from` points under the pointer, after the wheel `frames` (each inner list
/// is one frame's events) and the end of the wheel gesture: the weight it leaves.
fn weight_after_wheel(from: f64, frames: &[Vec<egui::Event>]) -> f64 {
    let mut app = app_with_rect();
    run(&mut app, "stroke.set", json!({"weight": from}));
    let id = app.session.active().unwrap().selection.objects[0];
    let mut p = Panel::new(app, crate::chrome::control_bar);
    p.room(egui::vec2(2400.0, 300.0)).frame();
    p.click_role("Weight", Role::SPIN_BUTTON);
    p.advance(1.0);
    p.frame();
    for events in frames {
        p.advance(1.0 / 60.0);
        p.frame_with(events.clone());
    }
    p.advance(1.0);
    p.frame();
    p.frame();
    stroke_of(&p.app(), id).width
}

/// Every wheel notch steps the Control bar's weight by one point, however the notches arrive: two in one frame or one
/// event of two lines step as far as single notches, and stop at each preset below one point. Shift steps by tens: to the
/// next multiple of ten, then ten a notch.
#[test]
fn the_control_bar_weight_steps_once_per_wheel_notch() {
    let line = |lines: f32, modifiers: Modifiers| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        modifiers,
        source: egui::MouseWheelSource::Wheel,
    };
    let up = |lines| line(lines, Modifiers::NONE);
    let single: Vec<_> = (0..10).map(|_| vec![up(1.0)]).collect();
    assert_eq!(weight_after_wheel(72.0, &single), 82.0, "ten notches, one a frame");
    let paired: Vec<_> = (0..5).map(|_| vec![up(1.0), up(1.0)]).collect();
    assert_eq!(weight_after_wheel(72.0, &paired), 82.0, "ten notches, two a frame");
    let doubled: Vec<_> = (0..5).map(|_| vec![up(2.0)]).collect();
    assert_eq!(weight_after_wheel(72.0, &doubled), 82.0, "five events of two lines");
    // From 0.25 pt each notch stops at the next preset, so two notches reach 0.75 pt however they arrive.
    assert_eq!(weight_after_wheel(0.25, &[vec![up(1.0)], vec![up(1.0)]]), 0.75, "two notches over the presets, one a frame");
    assert_eq!(weight_after_wheel(0.25, &[vec![up(1.0), up(1.0)]]), 0.75, "two notches over the presets in one frame");
    assert_eq!(weight_after_wheel(0.25, &[vec![up(2.0)]]), 0.75, "an event of two lines over the presets");
    assert_eq!(weight_after_wheel(72.0, &[vec![line(1.0, Modifiers::SHIFT)]]), 80.0, "a notch with Shift steps to the next ten");
    let shifted: Vec<_> = (0..2).map(|_| vec![line(1.0, Modifiers::SHIFT)]).collect();
    assert_eq!(weight_after_wheel(72.0, &shifted), 90.0, "each notch with Shift steps ten");
    let shifted_pair = [vec![line(1.0, Modifiers::SHIFT), line(1.0, Modifiers::SHIFT)]];
    assert_eq!(weight_after_wheel(72.0, &shifted_pair), 90.0, "two notches with Shift in one frame step twice");
    assert_eq!(weight_after_wheel(72.0, &[vec![line(2.0, Modifiers::SHIFT)]]), 90.0, "an event of two lines with Shift steps twice");
}

/// An arrowhead menu reads Mixed while the selected strokes have different heads at its end. The arrow keys try a head
/// on every stroke, and Escape gives each its own back. A picked head goes to that end of each stroke in one undo step
/// and leaves the other end alone.
#[test]
fn an_arrowhead_menu_of_different_strokes_is_mixed_and_sets_its_end_of_each() {
    let menus = ["Start arrowhead", "End arrowhead"];
    for (at, menu) in menus.into_iter().enumerate() {
        let (mut app, a, b) = two_lines();
        // The first line has no head at this end.
        for (id, head) in [(a, None), (b, Some("Barbed"))] {
            let mut ends = [Some("Triangle"); 2];
            ends[at] = head;
            run(&mut app, "stroke.set", json!({"ids": [id.0], "startArrow": ends[0], "endArrow": ends[1]}));
        }
        run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
        let mut p = Panel::new(app, stroke::show);
        // The heads at both ends of each line, and how many undo steps there are.
        let state = |p: &Panel| {
            let app = p.app();
            let heads = [a, b].map(|id| {
                let st = stroke_of(&app, id);
                [st.start_arrow, st.end_arrow].map(|head| head.map(|head| head.label()))
            });
            (heads, undo_steps(&app))
        };
        let (own, count) = state(&p);
        let mut faces = ["Triangle"; 2];
        faces[at] = "Mixed";
        assert_eq!(menus.map(|name| p.value_role(name, Role::COMBO_BOX)), faces.map(|face| Some(face.to_owned())), "{menu}");

        p.focus_role(menu, Role::COMBO_BOX);
        p.key(Key::ArrowDown, Modifiers::ALT);
        p.key(Key::ArrowDown, Modifiers::NONE);
        let (tried, _) = state(&p);
        assert_ne!(tried[1][at], own[1][at], "{menu}: the keys try another head");
        assert_eq!(tried[0], tried[1], "{menu}: both lines show the tried head");
        p.key(Key::Escape, Modifiers::NONE);
        assert_eq!(state(&p), (own, count), "{menu}: Escape");

        p.click_role(menu, Role::COMBO_BOX);
        p.click("Notched Arrow");
        let mut picked = [Some("Triangle"); 2];
        picked[at] = Some("Notched Arrow");
        assert_eq!(state(&p), ([picked; 2], count + 1), "{menu}: a picked head");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(state(&p), (own, count), "{menu}: Undo");
    }
}

/// The arrowhead Scale fields and the Align buttons are on while any selected stroke has an arrowhead. No Align button
/// is lit while the strokes differ in the alignment, and a click on either one aligns every stroke in one undo step. The
/// same controls and Swap are on when the line selected first has no stroke at all, and the menu of the end where the
/// other line has a head reads Mixed.
#[test]
fn arrowhead_scale_and_align_count_every_selected_stroke() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "stroke.set", json!({"ids": [a.0], "startArrow": null}));
    run(&mut app, "stroke.set", json!({"ids": [b.0], "arrowAlign": "tip"}));
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let mut p = Panel::new(app, stroke::show);
    let (extend, tip) = ("Tip extends past the end point", "Tip on the end point");
    let enabled = |p: &Panel| {
        let fields = ["Scale 1", "Scale 2"].map(|name| p.enabled_role(name, Role::SPIN_BUTTON));
        (fields, [extend, tip].map(|name| p.enabled_role(name, Role::RADIO_BUTTON)))
    };
    let lit = |p: &Panel| [extend, tip].map(|name| p.toggled_role(name, Role::RADIO_BUTTON) == Some(Mixed::Same(true)));
    let state = |p: &Panel| {
        let app = p.app();
        ([a, b].map(|id| stroke_of(&app, id).arrow_align), undo_steps(&app))
    };
    let (own, count) = state(&p);
    assert_eq!(own, [ArrowAlign::Extend, ArrowAlign::Tip]);
    assert_eq!(enabled(&p), ([true; 2], [true; 2]), "the second line has a head");
    for (name, align, on) in [(extend, ArrowAlign::Extend, [true, false]), (tip, ArrowAlign::Tip, [false, true])] {
        assert_eq!(lit(&p), [false; 2], "{name}: the lines differ");
        p.click_role(name, Role::RADIO_BUTTON);
        assert_eq!((state(&p), lit(&p)), (([align; 2], count + 1), on), "{name}");
        p.app().run("edit.undo", json!({})).unwrap();
        p.frame();
        assert_eq!(state(&p), (own, count), "{name}: Undo");
    }
    p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    p.frame();
    assert_eq!(enabled(&p), ([false; 2], [false; 2]), "the first line has no head");

    // Without a stroke, the first line gives the buttons no alignment and the fields no scale.
    let index = p.app().session.active().unwrap().doc.node(a).unwrap().appearance.items.iter().position(|item| !item.is_fill()).unwrap();
    p.app().run("appearance.removeItem", json!({"index": index, "ids": [a.0]})).unwrap();
    let stroke = |p: &Panel| p.app().session.active().unwrap().doc.node(a).unwrap().appearance.stroke().map(|st| st.arrow_align);
    let swap = |p: &Panel| p.enabled("Swap start and end arrowheads");
    for (ids, on) in [([b.0, a.0], [false, true]), ([a.0, b.0], [false; 2])] {
        p.app().run("select.set", json!({ "ids": ids })).unwrap();
        p.frame();
        assert_eq!(stroke(&p), None);
        assert_eq!((enabled(&p), swap(&p), lit(&p)), (([true; 2], [true; 2]), true, on), "{ids:?}");
    }
    let mixed_heads = |p: &Panel| ["Start arrowhead", "End arrowhead"].map(|name| p.value_role(name, Role::COMBO_BOX).as_deref() == Some("Mixed"));
    assert_eq!(mixed_heads(&p), [true, false], "the second line has a head at its start");
    p.click("Swap start and end arrowheads");
    assert_eq!((stroke(&p), mixed_heads(&p)), (None, [false, true]), "Swap puts it at the end");
    p.app().run("edit.undo", json!({})).unwrap();
    p.frame();
    let count = undo_steps(&p.app());
    p.click_role(extend, Role::RADIO_BUTTON);
    assert_eq!((state(&p), lit(&p)), (([ArrowAlign::Extend; 2], count + 1), [true, false]), "a click aligns both lines");
    p.app().run("edit.undo", json!({})).unwrap();
    p.app().run("stroke.set", json!({"ids": [b.0], "startArrow": null})).unwrap();
    p.frame();
    assert_eq!(stroke(&p), None);
    assert_eq!((enabled(&p), swap(&p)), (([false; 2], [false; 2]), false), "no line has a head");
}

/// The ids of the width profiles of `lines`, and how many undo steps there are.
fn profiles(p: &Panel, lines: [NodeId; 2]) -> ([&'static str; 2], usize) {
    let app = p.app();
    (lines.map(|id| WidthProfile::id_of(stroke_of(&app, id).profile.as_ref())), undo_steps(&app))
}

/// Whether Flip Along and Flip Across are on.
fn flips(p: &Panel) -> [bool; 2] {
    ["Flip Along", "Flip Across"].map(|name| p.enabled(name))
}

/// Flip Along and Flip Across are on while any selected stroke has a width profile, and flip the strokes that have one.
/// With nothing selected, and with an empty layer targeted in the Layers panel, they are on while the next object's stroke
/// has one.
#[test]
fn flip_buttons_count_the_profile_of_every_selected_stroke() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let mut p = Panel::new(app, stroke::show);
    assert_eq!(flips(&p), [false; 2], "two uniform strokes");
    p.app().run("stroke.set", json!({"ids": [b.0], "profile": "taperStart"})).unwrap();
    p.frame();
    assert_eq!(flips(&p), [true; 2], "the second stroke has a profile");
    let (own, count) = profiles(&p, [a, b]);
    assert_eq!(own, ["uniform", "taperStart"]);
    p.click("Flip Along");
    assert_eq!(profiles(&p, [a, b]), (["uniform", "taperEnd"], count + 1));

    p.app().run("select.set", json!({"ids": []})).unwrap();
    for (profile, on) in [("uniform", false), ("taperStart", true)] {
        p.app().run("stroke.set", json!({ "profile": profile })).unwrap();
        p.frame();
        assert_eq!(flips(&p), [on; 2], "{profile} for the next object");
    }

    let layer = p.app().run("layer.new", json!({})).unwrap()["id"].as_u64().unwrap();
    p.app().run("layer.target", json!({"id": layer})).unwrap();
    for (profile, on) in [("uniform", false), ("taperStart", true)] {
        p.app().run("stroke.set", json!({ "profile": profile })).unwrap();
        p.frame();
        assert_eq!(flips(&p), [on; 2], "{profile} for the next object, an empty layer targeted");
    }
}

/// A bristle brush does not use the width profile of its stroke. Flip Along and Flip Across are off while no other selected
/// stroke has a profile, whichever stroke was selected first.
#[test]
fn flip_buttons_leave_out_a_profile_that_a_brush_does_not_use() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "stroke.set", json!({"ids": [b.0], "profile": "taperStart"}));
    run(&mut app, "brush.apply", json!({"ids": [b.0], "name": "Bristle Round"}));
    let mut p = Panel::new(app, stroke::show);
    for (profile, on) in [("uniform", false), ("taperEnd", true)] {
        p.app().run("stroke.set", json!({"ids": [a.0], "profile": profile})).unwrap();
        assert_eq!(profiles(&p, [a, b]).0, [profile, "taperStart"]);
        for ids in [[a.0, b.0], [b.0, a.0]] {
            p.app().run("select.set", json!({ "ids": ids })).unwrap();
            p.frame();
            assert_eq!(flips(&p), [on; 2], "{profile} without a brush, {ids:?}");
        }
    }
}

/// The Profile select of the Stroke panel, the Properties panel and the Control bar reads Mixed while the selected
/// strokes have different width profiles. A picked profile goes to each of them in one undo step.
#[test]
fn a_profile_select_of_different_strokes_is_mixed_and_sets_each() {
    type Show = fn(&mut VectorcraftApp, &mut egui::Ui);
    let hosts: [(&str, Show, egui::Vec2); _] = [
        ("the Stroke panel", stroke::show, egui::vec2(300.0, 1600.0)),
        ("the Properties panel", properties::show, egui::vec2(300.0, 1600.0)),
        ("the Control bar", crate::chrome::control_bar, egui::vec2(2400.0, 900.0)),
    ];
    for (host, show, room) in hosts {
        let (mut app, a, b) = two_lines();
        run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut app, "stroke.set", json!({"profile": "wave"}));
        let mut p = Panel::new(app, show);
        p.room(room).frame();
        let face = |p: &Panel| p.value_role("Profile", Role::COMBO_BOX);
        assert_eq!(face(&p).as_deref(), Some("Wave"), "{host}: one profile");
        p.app().run("stroke.set", json!({"ids": [b.0], "profile": "pinch"})).unwrap();
        p.frame();
        let (own, count) = profiles(&p, [a, b]);
        assert_eq!((own, face(&p).as_deref()), (["wave", "pinch"], Some("Mixed")), "{host}");

        p.click_role("Profile", Role::COMBO_BOX);
        p.click("Taper End");
        assert_eq!(profiles(&p, [a, b]), (["taperEnd"; 2], count + 1), "{host}: a picked profile");
        assert_eq!(face(&p).as_deref(), Some("Taper End"), "{host}: a picked profile");
        p.app().run("edit.undo", json!({})).unwrap();
        p.frame();
        assert_eq!((profiles(&p, [a, b]), face(&p).as_deref()), ((own, count), Some("Mixed")), "{host}: Undo");
    }
}

/// The arrow keys in the open Profile list try a profile on every selected stroke, and Escape gives each its own back.
#[test]
fn keys_in_a_mixed_profile_list_try_a_profile_on_each_stroke() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "stroke.set", json!({"ids": [b.0], "profile": "wave"}));
    run(&mut app, "select.set", json!({"ids": [a.0, b.0]}));
    let mut p = Panel::new(app, stroke::show);
    let (own, count) = profiles(&p, [a, b]);
    assert_eq!(own, ["uniform", "wave"]);
    p.focus_role("Profile", Role::COMBO_BOX);
    p.key(Key::ArrowDown, Modifiers::ALT);
    p.key(Key::ArrowDown, Modifiers::NONE);
    let ([first, second], _) = profiles(&p, [a, b]);
    assert_eq!(first, second, "both lines show the tried profile");
    assert_ne!(second, "wave", "the keys try another profile");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(profiles(&p, [a, b]), (own, count), "Escape");
}

/// The Control bar's Profile drop-down is as wide while it reads Mixed as with the picture of one profile, and the word
/// lies inside it.
#[test]
fn a_mixed_profile_keeps_the_width_of_the_control_bar_s_picture() {
    let (mut app, a, b) = two_lines();
    run(&mut app, "stroke.set", json!({"ids": [b.0], "profile": "wave"}));
    let mut p = Panel::new(app, crate::chrome::control_bar);
    p.room(egui::vec2(2400.0, 900.0)).frame();
    let face = |p: &Panel| p.rect_role("Profile", Role::COMBO_BOX);
    let pictured = face(&p).size();
    p.app().run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    p.frame();
    p.frame();
    let mixed = face(&p);
    assert_eq!(mixed.size(), pictured);
    let words: Vec<bool> = p.painted_runs("Mixed").into_iter().map(|(rect, ..)| mixed.contains_rect(rect)).collect();
    assert_eq!(words, [true], "{mixed:?}: {:?}", p.painted_runs("Mixed"));
}
