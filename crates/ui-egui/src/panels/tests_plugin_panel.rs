//! Plug-in panels in the panel harness: Window › Plug-ins lists panel plug-ins and shows and hides
//! their panels as it does the other panels, which draw the plug-in's answer, send their buttons'
//! clicks and show why an event failed, and ask afresh each time they open; a panel whose plug-in
//! is removed closes.

use serde_json::{Value, json};
use vectorcraft_plugins::wat as tpl;

use super::tests_appearance::app_with_rect;
use super::*;
use crate::tests::panel_harness::Panel;

include!("../tests/support/panels/tests_plugin_panel.rs");

fn floats(app: &VectorcraftApp, panel: &str) -> bool {
    crate::panel_docking::floating_window(crate::panel_docking::layout_of(&app.ui), panel).is_some()
}

const SHAPES: &str = "test.ui.panel";

fn draw_shapes(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(SHAPES));
}

#[test]
fn window_plug_ins_opens_a_panel_that_draws_its_answer_and_sends_clicks() {
    let mut app = app_with_rect();
    let square = json!({"command": "shape.rectangle", "params": {"x": 120, "y": 120, "width": 20, "height": 20}});
    let items = json!([
        {"type": "heading", "text": "Quick Shapes"},
        {"type": "text", "text": "Adds a square."},
        {"type": "button", "id": "add", "label": "Add Square"},
        {"type": "mystery", "text": "Not drawn"},
    ]);
    install(&mut app, SHAPES, &json!({"panel": {"items": items}, "commands": [square]}));
    let entries = crate::menus::menu_entries(&app);
    let entry = entries.iter().find(|e| e.path == ["Window", "Plug-ins"] && e.label == "Test test.ui.panel").expect("listed");
    assert_eq!((entry.command.as_deref(), &entry.params), (Some("window.panel"), &json!({"panel": "plugin:test.ui.panel", "toggle": true})));

    let r = app.run("window.pluginPanel", json!({"id": SHAPES})).unwrap();
    assert_eq!(r["panel"], json!("plugin:test.ui.panel"));
    assert!(open(&app, "plugin:test.ui.panel"));
    assert_eq!(plugin_panel::tab_label("plugin:test.ui.panel").as_deref(), Some("Test test.ui.panel"));

    // Drawn for the first time, it asks the plug-in what it shows (whose answer here also adds a
    // square), and draws the items it knows.
    let before = paths(&mut app);
    let mut panel = Panel::new(app, draw_shapes);
    for shown in ["Quick Shapes", "Adds a square.", "Add Square"] {
        assert!(panel.shows(shown), "{shown} not drawn");
    }
    assert!(!panel.shows("Not drawn"));
    assert_eq!(paths(&mut panel.app()), before + 1);
    // Drawn again, it shows what it was told: no other event.
    panel.frame();
    assert_eq!(paths(&mut panel.app()), before + 1);

    // A click on its button is an event, whose commands run as one undo step.
    panel.click("Add Square");
    assert_eq!(paths(&mut panel.app()), before + 2);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(paths(&mut panel.app()), before + 1);

    // Opened again it is brought forward, not asked again.
    panel.app().run("window.pluginPanel", json!({"id": SHAPES})).unwrap();
    panel.frame();
    assert_eq!(paths(&mut panel.app()), before + 1);

    // Removed, its panel closes, but not while plug-ins still load at launch: its plug-in may be
    // one of them.
    let mut app = panel.app();
    app.run("plugin.remove", json!({"id": SHAPES})).unwrap();
    plugin_panel::tidy_with(&mut app, true);
    assert!(open(&app, "plugin:test.ui.panel"), "closed while plug-ins load");
    plugin_panel::tidy(&mut app);
    assert!(!open(&app, "plugin:test.ui.panel"));
}

#[test]
fn window_plug_ins_shows_and_hides_a_panel_as_the_window_menu_does_the_others() {
    let mut app = app_with_rect();
    let id = "test.ui.toggles";
    install(&mut app, id, &json!({"panel": {"items": []}}));
    let panel = plugin_panel::panel_id(id);
    let item = json!({"panel": panel, "toggle": true});
    let checked = |app: &VectorcraftApp| crate::menus::checked(app, "window.panel", &item) == Some(true);

    // Chosen, it floats and is checked; chosen again, it hides.
    assert!(!checked(&app));
    app.run("window.panel", item.clone()).unwrap();
    assert!(floats(&app, &panel));
    assert!(checked(&app));
    app.run("window.panel", item.clone()).unwrap();
    assert!(!open(&app, &panel));
    assert!(!checked(&app));

    // Docked in a group that is hidden with it, it comes back with the group rather than floating
    // on its own.
    app.run("window.panel", item.clone()).unwrap();
    app.run("window.panel.dock", json!({"panel": panel, "onto": "properties"})).unwrap();
    assert!(checked(&app));
    app.run("window.panel", json!({"panel": panel, "toggle": true, "toggleGroup": true})).unwrap();
    assert!(!open(&app, &panel) && !open(&app, "properties"));
    app.run("window.panel", item.clone()).unwrap();
    assert!(!floats(&app, &panel));
    assert!(open(&app, "properties"));
    assert!(checked(&app));

    // window.pluginPanel shows it and leaves it be when it shows.
    app.run("window.pluginPanel", json!({"id": id})).unwrap();
    assert!(checked(&app));
    assert!(app.run("window.pluginPanel", json!({"id": "test.ui.none"})).is_err());
}

const ORDER: &str = "test.ui.order";

/// The events of one pass, a field's change and then a button's click, are both sent, in that
/// order; one that fails stops the rest.
#[test]
fn the_events_of_one_pass_are_all_sent_in_order() {
    let mut app = app_with_rect();
    let manifest = tpl::panel(ORDER, ALLOWLIST, "[]");
    let clicked = r#"{"panel":{"items":[{"type":"text","text":"Clicked"}]}}"#;
    put(&mut app, tpl::when_given_else(&manifest, tpl::Given::Input, r#""event":{"target":"go","type":"click"}"#, clicked, r#"{"panel":{}}"#));
    let events = vec![json!({"type": "change", "target": "name", "value": "Stem"}), json!({"type": "click", "target": "go"})];
    let before = app.run_count;
    plugin_panel::send_all(&mut app, ORDER, events.clone());
    assert_eq!(app.run_count - before, 2, "the change and the click");
    assert_eq!(app.ui.plugin_panels[ORDER].panel["items"][0]["text"], json!("Clicked"), "the click went last");

    install(&mut app, ORDER, &json!({"error": "No."}));
    let before = app.run_count;
    plugin_panel::send_all(&mut app, ORDER, events);
    assert_eq!(app.run_count - before, 1, "the failed change stops the click");
}

/// A panel's commands that act on the active artboard act on the view's, as they do from a menu.
#[test]
fn a_panel_answer_acts_on_the_active_artboard() {
    let mut app = app_with_rect();
    app.run("artboard.new", json!({"x": 300, "y": 0, "width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 350, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    crate::panels::artboards::select(&mut app, 1);
    let panel = "test.ui.artboard";
    install(&mut app, panel, &json!({"panel": {}, "commands": [{"command": "select.allOnArtboard"}]}));
    plugin_panel::send_all(&mut app, panel, vec![json!({"type": "click", "target": "go"})]);
    let selected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    assert_eq!(selected, [id.as_u64().unwrap()], "the art on the second artboard, not the first");
}

/// A panel event keeps the first command warning in the app's normal status line.
#[test]
fn a_panel_event_shows_its_commands_warning() {
    let mut app = app_with_rect();
    app.run("dataset.import", json!({"csv": "Name\nAnn\nBob\n"})).unwrap();
    let id = "test.ui.warning";
    let commands = json!([
        {"command": "select.all"},
        {"command": "dataset.select", "params": {"name": "Data Set 1"}},
        {"command": "dataset.select", "params": {"name": "Data Set 2"}},
    ]);
    install(&mut app, id, &json!({"panel": {"items": []}, "commands": commands}));
    assert!(!app.ui.status.contains("was applied"), "{}", app.ui.status);

    plugin_panel::send_all(&mut app, id, vec![json!({"type": "click", "target": "go"})]);

    assert!(app.ui.plugin_panels[id].error.is_none());
    assert!(app.ui.status.contains("was applied"), "{}", app.ui.status);
    assert!(app.ui.status.contains("Data Set 1"), "{}", app.ui.status);
}

const RETYPED: &str = "test.ui.retyped";

/// A value a field can't show, kept from an earlier answer or given by this one, is not sent: the
/// field has the value it shows.
#[test]
fn a_value_a_field_cannot_show_is_not_sent() {
    let mut app = app_with_rect();
    let values = |app: &VectorcraftApp| Value::Object(app.ui.plugin_panels[RETYPED].values.clone());
    let first = json!([
        {"type": "string", "id": "flag", "label": "Flag", "value": "Leaf"},
        {"type": "choice", "id": "shape", "label": "Shape", "options": ["Square", "Circle"], "value": "Circle"},
        {"type": "int", "id": "count", "label": "Count", "value": "three"},
    ]);
    install(&mut app, RETYPED, &json!({"panel": {"items": first}}));
    plugin_panel::send_all(&mut app, RETYPED, vec![json!({"type": "open"})]);
    assert_eq!(values(&app), json!({"flag": "Leaf", "shape": "Circle", "count": 0}));
    let retyped = json!([
        {"type": "bool", "id": "flag", "label": "Flag"},
        {"type": "choice", "id": "shape", "label": "Shape", "options": ["Square"]},
        {"type": "int", "id": "count", "label": "Count"},
        {"type": "future-group", "items": [{"type": "string", "id": "hidden", "label": "Hidden", "value": "Leaf"}]},
    ]);
    install(&mut app, RETYPED, &json!({"panel": {"items": retyped}}));
    plugin_panel::send_all(&mut app, RETYPED, vec![json!({"type": "click", "target": "go"})]);
    assert_eq!(values(&app), json!({"flag": false, "count": 0}), "nothing from an item the panel doesn't draw");
    // An `int` whose bounds hold no whole number keeps no value.
    let empty = json!([{"type": "int", "id": "count", "label": "Count", "min": 1.2, "max": 1.8}]);
    install(&mut app, RETYPED, &json!({"panel": {"items": empty}}));
    plugin_panel::send_all(&mut app, RETYPED, vec![json!({"type": "click", "target": "go"})]);
    assert_eq!(values(&app), json!({}));
}

/// A field changed from `number` to `int` keeps and sends a rounded integer within its new bounds.
#[test]
fn a_number_changed_to_int_keeps_and_sends_a_whole_number() {
    let mut app = app_with_rect();
    let id = "test.ui.rounded";
    let first = json!({"panel": {"items": [{"type": "number", "id": "count", "label": "Count", "value": 1.5}]}});
    install(&mut app, id, &first);
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "open"})]);
    assert_eq!(app.ui.plugin_panels[id].values["count"], json!(1.5));

    let count = json!({"type": "int", "id": "count", "label": "Count", "min": 1.2, "max": 2.8});
    install(&mut app, id, &json!({"panel": {"items": [count]}}));
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "click", "target": "go"})]);
    assert_eq!(app.ui.plugin_panels[id].values["count"].as_i64(), Some(2));

    let received = json!({"panel": {"items": [count, {"type": "bool", "id": "received", "label": "Received", "value": true}]}});
    let missed = json!({"panel": {"items": [{"type": "bool", "id": "received", "label": "Received", "value": false}]}});
    put(
        &mut app,
        tpl::when_given_else(
            &tpl::panel(id, ALLOWLIST, "[]"),
            tpl::Given::Input,
            r#""values":{"count":2}"#,
            &received.to_string(),
            &missed.to_string(),
        ),
    );
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "click", "target": "go"})]);
    assert_eq!(app.ui.plugin_panels[id].values["received"], json!(true));
    assert_eq!(app.ui.plugin_panels[id].values["count"].as_i64(), Some(2));
}

/// Kept numeric values are brought within newly narrowed bounds before another event.
#[test]
fn kept_numeric_values_follow_new_bounds() {
    let mut app = app_with_rect();
    let id = "test.ui.narrowed";
    let first = json!({"panel": {"items": [
        {"type": "number", "id": "size", "label": "Size", "value": 12.5},
        {"type": "int", "id": "count", "label": "Count", "value": -3},
    ]}});
    install(&mut app, id, &first);
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "open"})]);
    let narrowed = json!({"panel": {"items": [
        {"type": "number", "id": "size", "label": "Size", "min": 1.5, "max": 4.5},
        {"type": "int", "id": "count", "label": "Count", "min": 1.2, "max": 4.8},
    ]}});
    install(&mut app, id, &narrowed);
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "click", "target": "go"})]);
    assert_eq!(app.ui.plugin_panels[id].values["size"], json!(4.5));
    assert_eq!(app.ui.plugin_panels[id].values["count"].as_i64(), Some(2));
}

/// Numeric values supplied by an answer are rounded for integers and brought within their bounds.
#[test]
fn supplied_numeric_values_follow_the_fields_bounds() {
    let mut app = app_with_rect();
    let id = "test.ui.clamped";
    let answer = json!({"panel": {"items": [
        {"type": "number", "id": "size", "label": "Size", "value": -3.5, "min": 1.5, "max": 4.5},
        {"type": "int", "id": "count", "label": "Count", "value": 12.5, "min": 1.2, "max": 4.8},
    ]}});
    install(&mut app, id, &answer);
    plugin_panel::send_all(&mut app, id, vec![json!({"type": "open"})]);
    assert_eq!(app.ui.plugin_panels[id].values["size"], json!(1.5));
    assert_eq!(app.ui.plugin_panels[id].values["count"].as_i64(), Some(4));
}

mod events;
