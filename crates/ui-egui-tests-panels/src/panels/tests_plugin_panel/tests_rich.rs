//! Rich controls use synthetic WAT and the existing offscreen panel harness, never a binary fixture.

use super::*;
use craft::ui::contract::Role;

/// The panel of plug-in `id`, installed with `module`. Each test names an id of its own: tests in one
/// process share the plug-in registry.
fn opened(mut app: VectorcraftApp, id: &str, module: String) -> Panel {
    put(&mut app, module);
    app.run("window.pluginPanel", json!({"id": id})).unwrap();
    let panel = plugin_panel::panel_id(id);
    Panel::showing(app, move |app, ui| plugin_panel::show(app, ui, &panel))
}

fn watching(id: &'static str, item: Value, expected: Value) -> Panel {
    let initial = json!({"panel": {"items": [item]}});
    let received = json!({"panel": {"items": [{"type": "text", "text": "Slider edit received"}]},
        "commands": [{"command": "shape.rectangle", "params": {"x": 120, "y": 120, "width": 17, "height": 19}}]});
    let event = json!({"target": "amount", "type": "change", "value": expected}).to_string();
    opened(
        app_with_rect(),
        id,
        tpl::when_given_else(&tpl::panel(id, ALLOWLIST, "[]"), tpl::Given::Input, &event, &received.to_string(), &initial.to_string()),
    )
}

fn committed_drag(id: &'static str, kind: &str, min: f64, max: f64, value: Value, expected: Value) {
    let mut panel = watching(
        id,
        json!({"type": kind, "id": "amount", "label": "Amount", "widget": "slider",
        "min": min, "max": max, "value": value, "step": 0.25}),
        expected,
    );
    let before = paths(&mut panel.app());
    assert!(panel.shows_role("Amount", Role::SLIDER), "a panel numeric row asking for a slider exposes an editable slider");
    let rect = panel.rect_role("Amount", Role::SLIDER);
    panel.drag_hold_between(rect.center(), egui::pos2(rect.right() + 40.0, rect.center().y));
    assert_eq!(paths(&mut panel.app()), before, "the held slider has not run the plug-in's document action");
    assert!(!panel.shows("Slider edit received"), "a held value is not sent as a committed change");
    panel.release();
    assert!(panel.shows("Slider edit received"), "the committed bounded number reaches the plug-in as a change event");
    assert_eq!(paths(&mut panel.app()), before + 1, "the complete gesture runs exactly one document action");
    panel.frame();
    assert_eq!(paths(&mut panel.app()), before + 1, "redrawing does not repeat the action");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(paths(&mut panel.app()), before, "the committed gesture is one undo step");
}

/// A slider's held preview must not run WASM commands; only its bounded committed value does.
#[test]
fn a_panel_number_slider_sends_one_bounded_value_on_release() {
    committed_drag("test.ui.slider.number", "number", 0.25, 7.25, json!(2.25), json!(7.25));
}

/// The same gesture on an integer range sends an integer inside the whole numbers its bounds hold.
#[test]
fn a_panel_integer_slider_sends_one_whole_value_on_release() {
    committed_drag("test.ui.slider.integer", "int", 1.2, 9.8, json!(4), json!(9));
}

fn typed_fraction(id: &'static str, slider: bool) {
    let mut item = json!({"type": "number", "id": "amount", "label": "Amount", "min": 0, "max": 10, "step": 1, "value": 2.0});
    if slider {
        item["widget"] = json!("slider");
    }
    let mut panel = watching(id, item, json!(3.125));
    panel.type_into("Amount", "3.125");
    assert!(panel.shows("Slider edit received"), "typing keeps its fractional value instead of snapping to the drag step");
}

/// A new slider must preserve the panel number field's existing independent typing precision.
#[test]
fn a_panel_slider_keeps_typed_precision_independent_of_its_step() {
    typed_fraction("test.ui.slider.typed", true);
}

/// Control for the existing number-only row, through the same real typed input and WAT payload check.
#[test]
fn a_plain_panel_number_keeps_typed_precision_independent_of_its_step() {
    typed_fraction("test.ui.slider.plain", false);
}

/// The panel of plug-in `id` with the one field `item`. The plug-in answers each change of it with a rectangle and the
/// text "Change received".
fn drawing_on_change(app: VectorcraftApp, id: &str, item: &Value) -> Panel {
    let initial = json!({"panel": {"items": [item]}});
    let received = json!({"panel": {"items": [item, {"type": "text", "text": "Change received"}]},
        "commands": [{"command": "shape.rectangle", "params": {"x": 120, "y": 120, "width": 17, "height": 19}}]});
    opened(
        app,
        id,
        tpl::when_given_else(&tpl::panel(id, ALLOWLIST, "[]"), tpl::Given::Input, r#""type":"change""#, &received.to_string(), &initial.to_string()),
    )
}

/// A document with two artboards, the first one active, and one path, which is selected.
fn app_with_two_artboards() -> VectorcraftApp {
    let mut app = app_with_rect();
    app.run("artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
    crate::panels::artboards::select(&mut app, 0);
    app.run("select.all", json!({})).unwrap();
    app
}

/// `change` moves what the plug-in's commands act on while the slider is held: the held value is dropped.
fn drops_held_value_after(id: &str, change: impl FnOnce(&mut VectorcraftApp)) {
    let app = app_with_two_artboards();
    let slider = json!({"type": "number", "id": "amount", "label": "Amount", "widget": "slider",
        "min": 0.25, "max": 7.25, "value": 2.25, "step": 0.25});
    let mut panel = drawing_on_change(app, id, &slider);
    let rect = panel.rect_role("Amount", Role::SLIDER);
    panel.drag_hold_between(rect.center(), egui::pos2(rect.right() + 40.0, rect.center().y));
    change(&mut panel.app());
    let before = paths(&mut panel.app());
    panel.frame();
    panel.release();
    assert_eq!(paths(&mut panel.app()), before, "a held slider must not execute its document action on another target");
    assert!(!panel.shows("Change received"), "the panel must not receive a stale committed change after its target changes");
}

/// A panel remains open across documents; a held draft must never become an edit of the next document.
#[test]
fn a_panel_slider_does_not_send_a_held_value_to_a_new_document() {
    drops_held_value_after("test.ui.slider.document", |app| {
        let original = app.session.active().unwrap().uid;
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        assert_ne!(app.session.active().unwrap().uid, original, "the active document really changed during the held gesture");
    });
}

/// The plug-in's commands act on the selection, so a held draft does not outlive a change of it.
#[test]
fn a_panel_slider_does_not_send_a_held_value_to_another_selection() {
    drops_held_value_after("test.ui.slider.selection", |app| {
        assert_eq!(app.session.active().unwrap().selection.objects.len(), 1);
        app.run("select.none", json!({})).unwrap();
        assert!(app.session.active().unwrap().selection.objects.is_empty());
    });
}

/// Commands such as Select All on Active Artboard act on the view's artboard, which can change with the selection kept.
#[test]
fn a_panel_slider_does_not_send_a_held_value_to_another_artboard() {
    drops_held_value_after("test.ui.slider.artboard", |app| {
        let before = app.session.active().unwrap().selection.objects.clone();
        crate::panels::artboards::select(app, 1);
        assert_eq!(crate::panels::artboards::selected(app, 2), 1, "the second artboard is the active one");
        assert_eq!(app.session.active().unwrap().selection.objects, before, "the selection is kept");
    });
}

/// An edit that the field `item`, named Amount, holds until it is committed.
struct HeldEdit {
    /// What the plug-in's id ends with.
    name: &'static str,
    item: Value,
    hold: fn(&mut Panel),
    commit: fn(&mut Panel),
}

/// Replaces the text of the field of `role` and leaves it uncommitted.
fn type_over(panel: &mut Panel, role: Role, text: &str) {
    panel.click_role("Amount", role);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
}

fn enter(panel: &mut Panel) {
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
}

/// A typed text, a number typed and one turned with the wheel, a choice led to in the open list and one turned to with
/// the wheel over the closed field.
fn held_edits() -> [HeldEdit; 5] {
    let number = json!({"type": "number", "id": "amount", "label": "Amount", "value": 20, "min": 0, "max": 100, "step": 1});
    let choice = json!({"type": "choice", "id": "amount", "label": "Amount", "value": "Less", "options": ["Less", "Some", "More"]});
    [
        HeldEdit {
            name: "text",
            item: json!({"type": "string", "id": "amount", "label": "Amount", "value": "Less"}),
            hold: |panel| type_over(panel, Role::TEXT_INPUT, "More"),
            commit: enter,
        },
        HeldEdit { name: "number", item: number.clone(), hold: |panel| type_over(panel, Role::SPIN_BUTTON, "35"), commit: enter },
        HeldEdit { name: "wheel", item: number, hold: |panel| panel.wheel_field("Amount", -2), commit: Panel::end_wheel },
        HeldEdit {
            name: "list",
            item: choice.clone(),
            hold: |panel| {
                panel.click_role("Amount", Role::COMBO_BOX);
                panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
            },
            commit: enter,
        },
        HeldEdit {
            name: "choice",
            item: choice,
            hold: |panel| {
                panel.focus_role("Amount", Role::COMBO_BOX);
                let at = panel.rect_role("Amount", Role::COMBO_BOX).center();
                panel.frame_with(vec![egui::Event::PointerMoved(at)]);
                panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(-1.0)]);
            },
            commit: Panel::end_wheel,
        },
    ]
}

/// A panel stays open while another document becomes the active one. The edit a field holds is dropped then, and the
/// next one is sent once.
#[test]
fn a_panel_field_does_not_send_an_edit_begun_in_another_document() {
    for HeldEdit { name, item, hold, commit } in held_edits() {
        let mut panel = drawing_on_change(app_with_rect(), &format!("test.ui.held.{name}"), &item);
        let before = paths(&mut panel.app());
        hold(&mut panel);
        assert_eq!(paths(&mut panel.app()), before, "{name}: sent before its commit");
        panel.app().run("file.new", json!({"width": 200, "height": 200})).unwrap();
        panel.frame();
        commit(&mut panel);
        panel.frame();
        assert_eq!(paths(&mut panel.app()), 0, "{name}: sent with the new document");
        assert!(!panel.shows("Change received"), "{name}");

        // Enter opened the list that the new document had closed.
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        hold(&mut panel);
        commit(&mut panel);
        panel.frame();
        assert_eq!(paths(&mut panel.app()), 1, "{name}: an edit begun in the new document is sent once");
        assert!(panel.shows("Change received"), "{name}");
    }
}

/// The edit a field holds is for the document: another selection and another active artboard keep it.
#[test]
fn a_panel_field_keeps_its_edit_while_the_selection_and_the_artboard_change() {
    for HeldEdit { name, item, hold, commit } in held_edits() {
        let mut panel = drawing_on_change(app_with_two_artboards(), &format!("test.ui.kept.{name}"), &item);
        let before = paths(&mut panel.app());
        hold(&mut panel);
        panel.app().run("select.none", json!({})).unwrap();
        crate::panels::artboards::select(&mut panel.app(), 1);
        panel.frame();
        commit(&mut panel);
        panel.frame();
        assert_eq!(paths(&mut panel.app()), before + 1, "{name}: sent once");
        assert!(panel.shows("Change received"), "{name}");
    }
}

/// File › Revert keeps the document open and replaces its content, which the plug-in's commands would change.
#[test]
fn a_panel_field_does_not_send_an_edit_begun_before_file_revert() {
    let slider = HeldEdit {
        name: "slider",
        item: json!({"type": "number", "id": "amount", "label": "Amount", "widget": "slider", "value": 20, "min": 0, "max": 100}),
        hold: |panel| type_over(panel, Role::SPIN_BUTTON, "35"),
        commit: enter,
    };
    for HeldEdit { name, item, hold, commit } in held_edits().into_iter().chain([slider]) {
        let id = format!("test.ui.reverted.{name}");
        let dir = vectorcraft_testkit::TempDir::new(&id);
        let mut app = app_with_rect();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Saved.vectorcraft")})).unwrap();
        let saved = paths(&mut app);
        app.run("shape.rectangle", json!({"x": 200, "y": 50, "width": 40, "height": 40})).unwrap();
        // The restored drawing has no selection either, so only Revert changes what a slider's edit is for.
        app.run("select.none", json!({})).unwrap();
        let mut panel = drawing_on_change(app, &id, &item);
        hold(&mut panel);
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().selection, Default::default(), "{name}");
        panel.frame();
        commit(&mut panel);
        panel.frame();
        assert_eq!(paths(&mut panel.app()), saved, "{name}: sent with the restored drawing");
        assert!(!panel.shows("Change received"), "{name}");
    }
}
