//! Rich controls use synthetic WAT and the existing offscreen panel harness, never a binary fixture.
use super::*;
use craft::ui::contract::Role;

/// The panel of plug-in `id`, installed with `module`. Each test names an id of its own: tests in one
/// process share the plug-in registry.
fn opened(mut app: VectorcraftApp, id: &'static str, module: String) -> Panel {
    put(&mut app, module);
    app.run("window.pluginPanel", json!({"id": id})).unwrap();
    Panel::showing(app, move |app, ui| plugin_panel::show(app, ui, &plugin_panel::panel_id(id)))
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

/// `change` moves what the plug-in's commands act on while the slider is held: the held value is dropped.
fn drops_held_value_after(id: &'static str, change: impl FnOnce(&mut VectorcraftApp)) {
    let mut app = app_with_rect();
    app.run("artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
    crate::panels::artboards::select(&mut app, 0);
    app.run("select.all", json!({})).unwrap();
    let initial = json!({"panel": {"items": [{"type": "number", "id": "amount", "label": "Amount", "widget": "slider",
        "min": 0.25, "max": 7.25, "value": 2.25, "step": 0.25}]}});
    let received = json!({"panel": {"items": [{"type": "text", "text": "Stale change received"}]},
        "commands": [{"command": "shape.rectangle", "params": {"x": 120, "y": 120, "width": 17, "height": 19}}]});
    let mut panel = opened(
        app,
        id,
        tpl::when_given_else(
            &tpl::panel(id, ALLOWLIST, "[]"),
            tpl::Given::Input,
            r#""type":"change""#,
            &received.to_string(),
            &initial.to_string(),
        ),
    );
    let rect = panel.rect_role("Amount", Role::SLIDER);
    panel.drag_hold_between(rect.center(), egui::pos2(rect.right() + 40.0, rect.center().y));
    change(&mut panel.app());
    let before = paths(&mut panel.app());
    panel.frame();
    panel.release();
    assert_eq!(paths(&mut panel.app()), before, "a held slider must not execute its document action on another target");
    assert!(!panel.shows("Stale change received"), "the panel must not receive a stale committed change after its target changes");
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
