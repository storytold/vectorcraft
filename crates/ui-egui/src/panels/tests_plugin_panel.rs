//! Plug-in panels in the panel harness: Window › Plug-ins lists panel plug-ins and shows and hides
//! their panels as it does the other panels, which draw the plug-in's answer, send their buttons'
//! clicks and show why an event failed, and ask afresh each time they open; a panel whose plug-in
//! is removed closes.

use serde_json::{Value, json};
use vectorcraft_plugins::wat as tpl;

use super::tests_appearance::app_with_rect;
use super::*;
use crate::tests::panel_harness::Panel;

/// The commands the test panels' `commandAllowlist` names.
const ALLOWLIST: &str = r#"["shape.rectangle","select.all","select.allOnArtboard","dataset.select"]"#;

/// Installs panel `src` (WAT), granting what test panels ask for.
fn put(app: &mut VectorcraftApp, src: String) {
    app.session.allow_plugin_grants_from_requests();
    let grant: Value = serde_json::from_str(tpl::PANEL_PERMISSIONS).unwrap();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// Installs panel `id` answering every event with `output`.
fn install(app: &mut VectorcraftApp, id: &str, output: &Value) {
    put(app, tpl::returning(&tpl::panel(id, ALLOWLIST, "[]"), &output.to_string()));
}

fn paths(app: &mut VectorcraftApp) -> u64 {
    app.session.execute("document.info", &json!({})).unwrap()["objects"]["paths"].as_u64().unwrap_or(0)
}

fn open(app: &VectorcraftApp, panel: &str) -> bool {
    crate::panel_docking::layout_of(&app.ui).contains(&panel.to_string())
}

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

const AFRESH: &str = "test.ui.afresh";

fn draw_afresh(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(AFRESH));
}

#[test]
fn a_panel_asks_its_plug_in_afresh_each_time_it_opens() {
    let mut app = app_with_rect();
    install(&mut app, AFRESH, &json!({"panel": {"items": [{"type": "text", "text": "Hello"}]}}));
    let panel_name = plugin_panel::panel_id(AFRESH);
    let item = json!({"panel": panel_name, "toggle": true});
    app.run("window.panel", item.clone()).unwrap();
    let mut panel = Panel::new(app, draw_afresh);
    // The events the panel is sent in a frame: each runs a command.
    let events = |panel: &mut Panel| {
        let before = panel.app().run_count;
        panel.frame();
        panel.app().run_count - before
    };
    assert!(panel.app().ui.plugin_panels.contains_key(AFRESH), "asked when it opened");
    assert_eq!(events(&mut panel), 0);

    // Behind another tab it is open, and remembers what it shows.
    panel.app().run("window.panel.dock", json!({"panel": panel_name, "onto": "properties"})).unwrap();
    panel.app().run("window.panel.activate", json!({"panel": "layers"})).unwrap();
    plugin_panel::tidy(&mut panel.app());
    assert!(panel.app().ui.plugin_panels.contains_key(AFRESH));

    // Hidden with its group, it forgets, and shown again it asks again.
    panel.app().run("window.pluginPanel", json!({"id": AFRESH})).unwrap();
    panel.app().run("window.panel", json!({"panel": panel_name, "toggle": true, "toggleGroup": true})).unwrap();
    assert!(!open(&panel.app(), &panel_name), "hidden");
    plugin_panel::tidy(&mut panel.app());
    assert!(!panel.app().ui.plugin_panels.contains_key(AFRESH));
    panel.app().run("window.panel", item.clone()).unwrap();
    assert!(events(&mut panel) >= 1, "open again");
    assert!(panel.app().ui.plugin_panels.contains_key(AFRESH));

    // So it does closed and opened again.
    panel.app().run("window.panel", item.clone()).unwrap();
    plugin_panel::tidy(&mut panel.app());
    assert!(!panel.app().ui.plugin_panels.contains_key(AFRESH));

    // Its plug-in installed again while it shows, it asks the new one and draws its answer.
    panel.app().run("window.panel", item.clone()).unwrap();
    panel.frame();
    assert!(panel.shows("Hello"));
    install(&mut panel.app(), AFRESH, &json!({"panel": {"items": [{"type": "text", "text": "Hello again"}]}}));
    panel.frame();
    assert!(panel.shows("Hello again"));
}

const FIELDS: &str = "test.ui.fields";

fn draw_fields(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(FIELDS));
}

#[test]
fn a_failed_event_says_why_and_fields_keep_their_values() {
    let mut app = app_with_rect();
    install(&mut app, FIELDS, &json!({"error": "Select a path first."}));
    app.run("window.pluginPanel", json!({"id": FIELDS})).unwrap();
    let mut panel = Panel::new(app, draw_fields);
    let error = panel.app().ui.plugin_panels[FIELDS].error.clone().unwrap_or_default();
    assert!(error.contains("Select a path first."), "{error}");
    assert!(panel.shows(&error), "the panel says why under it");

    // Fields take the values the answer gives them; a checkbox clicked is a change of its own.
    let fields = json!([
        {"type": "string", "id": "name", "label": "Name", "value": "Leaf"},
        {"type": "int", "id": "count", "label": "Count", "value": 3, "min": 1, "max": 9},
        {"type": "choice", "id": "shape", "label": "Shape", "options": ["Square", "Circle"], "value": "Circle"},
        {"type": "row", "items": [{"type": "bool", "id": "outline", "label": "Outline"}]},
        {"type": "group", "label": "More", "items": [{"type": "button", "id": "deep", "label": "Deep"}]},
        {"type": "group", "label": "Less", "open": false, "items": [
            {"type": "button", "id": "folded", "label": "Folded"},
            {"type": "string", "id": "note", "label": "Note", "value": "x"},
        ]},
    ]);
    // The checkbox's change reaches the plug-in: only to it does the plug-in answer with "Outline
    // on", a panel without the Name field, and fields that give no value.
    let changed = json!({"panel": {"items": [
        {"type": "text", "text": "Outline on"},
        {"type": "int", "id": "count", "label": "Count", "min": 1, "max": 9},
        {"type": "choice", "id": "shape", "label": "Shape", "options": ["Square", "Circle"], "value": "Circle"},
        {"type": "row", "items": [{"type": "bool", "id": "outline", "label": "Outline"}]},
        {"type": "group", "label": "Less", "open": false, "items": [{"type": "string", "id": "note", "label": "Note"}]},
    ]}});
    let needle = r#"{"target":"outline","type":"change","value":true}"#;
    let manifest = tpl::panel(FIELDS, ALLOWLIST, "[]");
    let fields = json!({"panel": {"items": fields}}).to_string();
    put(&mut panel.app(), tpl::when_given_else(&manifest, tpl::Given::Input, needle, &changed.to_string(), &fields));
    panel.app().ui.plugin_panels.remove(FIELDS);
    panel.frame();
    panel.frame();
    for shown in ["Name", "Count", "Shape", "Outline", "More", "Deep"] {
        assert!(panel.shows(shown), "{shown} not drawn");
    }
    assert_eq!(panel.app().ui.plugin_panels[FIELDS].error, None);
    let values = Value::Object(panel.app().ui.plugin_panels[FIELDS].values.clone());
    // The checkbox the answer gives no value has the value it shows, unchecked.
    assert_eq!(values, json!({"name": "Leaf", "count": 3, "shape": "Circle", "outline": false, "note": "x"}));
    panel.click("Outline");
    assert!(panel.shows("Outline on"), "the plug-in was not sent the checkbox's change");
    // Fields the answer gives no value keep theirs, the checkbox's as it was set and a field in a
    // folded group's included; the Name field the answer no longer has keeps none.
    let values = Value::Object(panel.app().ui.plugin_panels[FIELDS].values.clone());
    assert_eq!(values, json!({"count": 3, "shape": "Circle", "outline": true, "note": "x"}));
    // A group the answer gives `"open": false` starts folded, its items not drawn, and stays so.
    assert!(panel.shows("Less") && !panel.shows("Folded"));
    panel.frame();
    assert!(!panel.shows("Folded"));
}

const FILE: &str = "test.ui.file";

fn draw_file(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(FILE));
}

#[test]
fn a_file_field_sends_the_file_picked_with_its_name_and_bytes() {
    let mut app = app_with_rect();
    let picker = crate::tests::picks::scripted(&mut app);
    let file = json!({"type": "file", "id": "pick", "label": "Choose Data…", "extensions": ["csv", "txt", "No.Dots"]});
    // The panel answers with "Read data.csv" only to a file event that brings the file's name and
    // bytes; any other event fails and says so under it.
    let csv = b"name,Title\nOne,Alpha\n";
    let needle = format!(r#""dataBase64":"{}","name":"data.csv""#, vectorcraft_format::base64_encode(csv));
    let read = json!({"panel": {"items": [file, {"type": "text", "text": "Read data.csv"}]}});
    let src = tpl::when_given(&tpl::panel(FILE, ALLOWLIST, "[]"), tpl::Given::Input, &needle, &read.to_string());
    install(&mut app, FILE, &json!({"panel": {"items": [file]}}));
    app.run("window.pluginPanel", json!({"id": FILE})).unwrap();
    let mut panel = Panel::new(app, draw_file);
    put(&mut panel.app(), src);

    // It offers the field's file types, and the file picked comes with its name and bytes, not its
    // folder.
    panel.click("Choose Data…");
    let requests = picker.requests();
    let filters = &requests.last().expect("an open dialog").filters;
    assert_eq!(filters.iter().map(|f| f.extensions.clone()).collect::<Vec<_>>(), vec![vec!["csv".to_string(), "txt".to_string()]]);
    picker.answer_contents(&[("/somewhere/data.csv", csv)]);
    let ctx = panel.ctx().clone();
    crate::tests::picks::poll(&mut panel.app(), &ctx);
    panel.frame();
    assert_eq!(panel.app().ui.plugin_panels[FILE].error, None);
    assert!(panel.shows("Read data.csv"));

    // A file larger than a panel takes is not sent: the panel says why.
    panel.click("Choose Data…");
    picker.answer_contents(&[("big.csv", &vec![0; vectorcraft_plugins::panel::MAX_FILE + 1])]);
    crate::tests::picks::poll(&mut panel.app(), &ctx);
    let error = panel.app().ui.plugin_panels[FILE].error.clone().unwrap_or_default();
    assert!(error.contains("larger than 4 MiB"), "{error}");

    // A file picked after another document became active goes to the panel with the document it
    // was asked from active again.
    let asked = panel.app().session.active().map(|d| d.uid);
    panel.click("Choose Data…");
    panel.app().run("file.new", json!({"width": 100, "height": 80})).unwrap();
    assert_ne!(panel.app().session.active().map(|d| d.uid), asked);
    picker.answer_contents(&[("/somewhere/data.csv", csv)]);
    crate::tests::picks::poll(&mut panel.app(), &ctx);
    panel.frame();
    assert_eq!(panel.app().session.active().map(|d| d.uid), asked);
    assert!(panel.shows("Read data.csv"));

    // A file picked for one installation of the plug-in is not sent to one installed in its place
    // while the dialog was open.
    panel.click("Choose Data…");
    let wrong = json!({"panel": {"items": [file, {"type": "text", "text": "Sent to the new install"}]}});
    put(&mut panel.app(), tpl::when_given(&tpl::panel(FILE, ALLOWLIST, "[]"), tpl::Given::Input, &needle, &wrong.to_string()));
    picker.answer_contents(&[("/somewhere/data.csv", csv)]);
    crate::tests::picks::poll(&mut panel.app(), &ctx);
    panel.frame();
    assert!(!panel.shows("Sent to the new install"));
}

const TALL: &str = "test.ui.tall";

fn draw_tall(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(TALL));
}

#[test]
fn items_taller_than_the_panel_scroll_into_view() {
    let mut app = app_with_rect();
    let mut items: Vec<Value> = (1..=40).map(|i| json!({"type": "text", "text": format!("Line {i}")})).collect();
    items.push(json!({"type": "button", "id": "last", "label": "Last Button"}));
    install(&mut app, TALL, &json!({"panel": {"items": items}}));
    app.run("window.pluginPanel", json!({"id": TALL})).unwrap();
    let mut panel = Panel::new(app, draw_tall);
    panel.room(egui::vec2(240.0, 200.0));
    panel.frame();
    assert!(panel.in_view("Line 1") && !panel.in_view("Last Button"));
    let at = panel.rect("Line 1").center();
    for _ in 0..20 {
        panel.scroll_at(at, -200.0);
    }
    assert!(panel.in_view("Last Button"), "the wheel scrolls to the last item");
    assert!(!panel.in_view("Line 1"));
}

const NUMBER: &str = "test.ui.number";

fn draw_number(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(NUMBER));
}

#[test]
fn a_number_field_sends_its_value_once_the_edit_commits() {
    let mut app = app_with_rect();
    let count = json!({"type": "int", "id": "count", "label": "Count", "value": 3, "min": 1, "max": 99, "step": 1});
    install(&mut app, NUMBER, &json!({"panel": {"items": [count]}}));
    app.run("window.pluginPanel", json!({"id": NUMBER})).unwrap();
    let mut panel = Panel::new(app, draw_number);
    assert_eq!(events(&mut panel), 0);

    // Wheel notches over the focused field step it as one gesture: nothing is sent while the
    // gesture runs, and its value is sent once when it ends.
    let role = craft::ui::contract::Role::SPIN_BUTTON;
    panel.click_role("Count", role);
    let at = panel.rect_role("Count", role).center();
    let before = panel.app().run_count;
    panel.scroll_at(at, -30.0);
    panel.scroll_at(at, -30.0);
    assert_eq!(panel.app().run_count - before, 0, "sent while the wheel turns");
    panel.advance(1.0);
    panel.frame();
    assert_eq!(panel.app().run_count - before, 1, "sent once the gesture ends");
}

// Each test that installs a plug-in of its own gives it an id of its own: tests in one process
// share the plug-in registry, and installing replaces a plug-in with the same id.
const BOUNDS: &str = "test.ui.bounds";

fn draw_bounds(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(BOUNDS));
}

/// An `int` field with fractional bounds sends only whole numbers within them.
#[test]
fn an_int_field_stays_within_fractional_bounds() {
    let mut app = app_with_rect();
    // The answer gives no value, so the field keeps what was sent.
    let count = json!({"type": "int", "id": "count", "label": "Count", "min": 1.2, "max": 9.8});
    install(&mut app, BOUNDS, &json!({"panel": {"items": [count]}}));
    app.run("window.pluginPanel", json!({"id": BOUNDS})).unwrap();
    let mut panel = Panel::new(app, draw_bounds);
    for (typed, sent) in [("0", 2), ("100", 9)] {
        panel.type_into("Count", typed);
        assert_eq!(panel.app().ui.plugin_panels[BOUNDS].values["count"], json!(sent), "{typed}");
    }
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

/// A batch run through the app shows its first step warning just as a panel event does.
#[test]
fn a_command_batch_shows_its_commands_warning() {
    let mut app = app_with_rect();
    app.run("dataset.import", json!({"csv": "Name\nAnn\nBob\n"})).unwrap();
    assert!(!app.ui.status.contains("was applied"), "{}", app.ui.status);

    app.run(
        "command.batch",
        json!({"commands": [
            {"command": "select.all"},
            {"command": "dataset.select", "params": {"name": "Data Set 1"}},
            {"command": "dataset.select", "params": {"name": "Data Set 2"}},
        ]}),
    )
    .unwrap();

    assert!(app.ui.status.contains("was applied"), "{}", app.ui.status);
    assert!(app.ui.status.contains("Data Set 1"), "{}", app.ui.status);
}

const SELECTION: &str = "test.ui.selection";

fn draw_selection(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(SELECTION));
}

const QUIET: &str = "test.ui.quiet";

fn draw_quiet(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(QUIET));
}

/// The events a panel is sent in the next frame: each runs a command.
fn events(panel: &mut Panel) -> u64 {
    let before = panel.app().run_count;
    panel.frame();
    panel.app().run_count - before
}

#[test]
fn a_panel_that_asks_is_sent_a_selection_event_when_the_selection_changes() {
    let mut app = app_with_rect();
    let asks = tpl::panel(SELECTION, ALLOWLIST, r#"["selection"]"#);
    put(&mut app, tpl::returning(&asks, r#"{"panel":{"items":[{"type":"text","text":"Selection"}]}}"#));
    app.run("window.pluginPanel", json!({"id": SELECTION})).unwrap();
    let mut panel = Panel::new(app, draw_selection);
    assert_eq!(events(&mut panel), 0, "nothing changed since it opened");
    // Other objects selected: an event. Again at once: none until a quarter of a second passed.
    panel.advance(1.0);
    panel.app().run("select.none", json!({})).unwrap();
    assert_eq!(events(&mut panel), 1);
    // The answer came after the panel was drawn: another frame is asked for, to draw it.
    assert!(panel.ctx().has_requested_repaint(), "no frame asked for to draw the answer");
    panel.app().run("select.all", json!({})).unwrap();
    assert_eq!(events(&mut panel), 0, "too soon");
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 1);
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
    // An edit to the selected art is no change of the selection.
    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
    // Other anchors or segments picked on the same objects: an event each.
    let id = panel.app().session.doc().unwrap().selection.objects[0].0;
    for (command, params) in [
        ("select.anchors", json!({"id": id, "anchors": [[0, 1]]})),
        ("select.anchors", json!({"id": id, "anchors": [[0, 2]]})),
        ("select.segments", json!({"id": id, "segments": [[0, 2]]})),
    ] {
        panel.app().run(command, params.clone()).unwrap();
        assert_eq!(panel.app().session.doc().unwrap().selection.objects.len(), 1, "the same object");
        panel.advance(1.0);
        assert_eq!(events(&mut panel), 1, "{command} {params}");
        panel.advance(1.0);
        assert_eq!(events(&mut panel), 0, "{command} {params}: once");
    }

    // An answer with commands is refused and says why; the same selection isn't sent again.
    put(&mut panel.app(), tpl::returning(&asks, r#"{"panel":{},"commands":[{"command":"select.all"}]}"#));
    panel.app().run("select.none", json!({})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 1);
    let error = panel.app().ui.plugin_panels[SELECTION].error.clone().unwrap_or_default();
    assert!(error.contains("in answer to a selection event"), "{error}");
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);

    // A panel that doesn't ask is sent none.
    let mut app = app_with_rect();
    install(&mut app, QUIET, &json!({"panel": {"items": []}}));
    app.run("window.pluginPanel", json!({"id": QUIET})).unwrap();
    let mut quiet = Panel::new(app, draw_quiet);
    quiet.app().run("select.none", json!({})).unwrap();
    quiet.advance(1.0);
    assert_eq!(events(&mut quiet), 0);
}

const TYPING: &str = "test.ui.typing";

fn draw_typing(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(TYPING));
}

const THEME: &str = "test.ui.theme";

fn draw_theme(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(THEME));
}

#[test]
fn a_panel_receives_theme_changes_with_the_effective_light_dark_value() {
    let mut app = app_with_rect();
    app.run("prefs.set", json!({"key": "uiBrightness", "value": "dark"})).unwrap();
    app.run("prefs.set", json!({"key": "uiContrast", "value": "standard"})).unwrap();
    let manifest = tpl::panel(THEME, ALLOWLIST, r#"["theme"]"#);
    put(
        &mut app,
        tpl::when_given_else(
            &manifest,
            tpl::Given::Input,
            r#""event":{"dark":false,"type":"theme"}"#,
            r#"{"panel":{"items":[{"type":"text","text":"Light theme event"}]}}"#,
            r#"{"panel":{"items":[{"type":"text","text":"Initial panel"}]}}"#,
        ),
    );
    app.run("window.pluginPanel", json!({"id": THEME})).unwrap();
    let mut panel = Panel::new(app, draw_theme);
    assert!(panel.shows("Initial panel"));
    assert_eq!(events(&mut panel), 0, "opening supplies the initial theme baseline");
    panel.app().run("prefs.set", json!({"key": "uiBrightness", "value": "light"})).unwrap();
    assert_eq!(events(&mut panel), 1);
    panel.frame();
    assert!(panel.shows("Light theme event"));
    panel.app().run("prefs.set", json!({"key": "uiContrast", "value": "high"})).unwrap();
    assert_eq!(events(&mut panel), 0, "automatic refresh is throttled");
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 1, "contrast changes also refresh the panel");
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 0, "an unchanged theme sends no event");
    craft::ui::testing::style::report_os_contrast(panel.ctx(), craft::theme::Contrast::High);
    panel.app().run("prefs.set", json!({"key": "uiContrast", "value": "system"})).unwrap();
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 0, "System shows the same High contrast");
    craft::ui::testing::style::report_os_contrast(panel.ctx(), craft::theme::Contrast::Standard);
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 1, "a change of the system's contrast also refreshes the panel");
    panel.app().run("plugin.remove", json!({"id": THEME})).unwrap();
}

/// A selection event waits while a field is being typed in, and is sent once the edit ends.
#[test]
fn a_selection_event_waits_while_a_field_is_typed_in() {
    let mut app = app_with_rect();
    let asks = tpl::panel(TYPING, ALLOWLIST, r#"["selection"]"#);
    put(&mut app, tpl::returning(&asks, r#"{"panel":{"items":[{"type":"string","id":"name","label":"Name"}]}}"#));
    app.run("window.pluginPanel", json!({"id": TYPING})).unwrap();
    let mut panel = Panel::new(app, draw_typing);
    panel.click_role("Name", craft::ui::contract::Role::TEXT_INPUT);
    panel.type_text("Draft");
    panel.app().run("select.none", json!({})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0, "sent while the field is typed in");
    // Enter commits the text: the change event is sent with the new selection, so no selection
    // event follows it.
    let before = panel.app().run_count;
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert_eq!(panel.app().run_count - before, 1, "the change alone");
    assert_eq!(panel.app().ui.plugin_panels[TYPING].values["name"], json!("Draft"));
    // Once the field lets go of the keyboard (a click elsewhere), a selection change is sent.
    panel.ctx().memory_mut(egui::Memory::stop_text_input);
    panel.app().run("select.all", json!({})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 1, "sent once no field is typed in");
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

const CROWDED: &str = "test.ui.crowded";

fn draw_crowded(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(CROWDED));
}

/// A field past the 500 items a panel takes, counted through rows and groups, folded ones included,
/// is not sent.
#[test]
fn a_field_past_the_items_a_panel_takes_is_not_sent() {
    let mut app = app_with_rect();
    // The button, the folded group, its field, the row and its 496 lines are the 500.
    let texts: Vec<Value> = (0..496).map(|i| json!({"type": "text", "text": format!("Line {i}")})).collect();
    let items = json!([
        {"type": "button", "id": "go", "label": "Go"},
        {"type": "group", "label": "Folded", "open": false, "items": [{"type": "string", "id": "note", "label": "Note", "value": "x"}]},
        {"type": "row", "items": texts},
        {"type": "bool", "id": "hidden", "label": "Hidden", "value": true},
    ]);
    install(&mut app, CROWDED, &json!({"panel": {"items": items}}));
    app.run("window.pluginPanel", json!({"id": CROWDED})).unwrap();
    let panel = Panel::new(app, draw_crowded);
    assert_eq!(panel.app().ui.plugin_panels[CROWDED].error, None);
    let values = Value::Object(panel.app().ui.plugin_panels[CROWDED].values.clone());
    assert_eq!(values, json!({"note": "x"}), "the folded group's field is sent, the one past the limit is not");
}

const SHOWN: &str = "test.ui.shown";

fn draw_shown(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(SHOWN));
}

/// Fields the answer gives no value have the value they show: an unchecked checkbox, an empty text
/// field, 0 within a number field's bounds. A dropdown with none picked has none, and so does an
/// `int` whose bounds hold no whole number.
#[test]
fn fields_without_a_value_have_the_value_they_show() {
    let mut app = app_with_rect();
    let items = json!([
        {"type": "bool", "id": "outline", "label": "Outline"},
        {"type": "string", "id": "title", "label": "Title"},
        {"type": "number", "id": "size", "label": "Size", "min": 4.5, "max": 72},
        {"type": "int", "id": "count", "label": "Count", "min": -9, "max": 9},
        {"type": "int", "id": "none", "label": "None", "min": 1.2, "max": 1.8},
        {"type": "choice", "id": "shape", "label": "Shape", "options": ["Square", "Circle"]},
    ]);
    install(&mut app, SHOWN, &json!({"panel": {"items": items}}));
    app.run("window.pluginPanel", json!({"id": SHOWN})).unwrap();
    let panel = Panel::new(app, draw_shown);
    let values = Value::Object(panel.app().ui.plugin_panels[SHOWN].values.clone());
    assert_eq!(values, json!({"outline": false, "title": "", "size": 4.5, "count": 0}));
}

const HUGE: &str = "test.ui.huge";

fn draw_huge(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::show(app, ui, &plugin_panel::panel_id(HUGE));
}

/// An `int` field whose bounds lie beyond the whole numbers an `i64` holds sends nothing: no value
/// out of its range.
#[test]
fn an_int_field_with_bounds_beyond_i64_sends_nothing() {
    let mut app = app_with_rect();
    let count = json!({"type": "int", "id": "count", "label": "Count", "min": 1e20, "max": 2e20});
    install(&mut app, HUGE, &json!({"panel": {"items": [count]}}));
    app.run("window.pluginPanel", json!({"id": HUGE})).unwrap();
    let mut panel = Panel::new(app, draw_huge);
    panel.type_into("Count", "5");
    assert_eq!(panel.app().ui.plugin_panels[HUGE].values.get("count"), None);
}

const HELD: &str = "test.ui.held";

fn draw_held(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(HELD));
}

/// A panel first drawn while a plug-in run holds the documents asks its plug-in again once the run
/// ends.
#[test]
fn a_panel_opened_while_a_run_holds_the_documents_asks_once_it_ends() {
    let mut app = app_with_rect();
    app.session.allow_plugin_grants_from_requests();
    let filter = "test.ui.held.filter";
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest =
        format!(r#"{{"id":"{filter}","name":"Test {filter}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    // Its answer runs a command, which is refused while the run holds the documents.
    install(&mut app, HELD, &json!({"panel": {"items": [{"type": "text", "text": "Ready"}]}, "commands": [{"command": "select.all"}]}));
    app.run("window.pluginPanel", json!({"id": HELD})).unwrap();
    vectorcraft_engine::cmd::plugin::FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": filter})).unwrap();
    let mut panel = Panel::new(app, draw_held);
    assert!(panel.app().ui.plugin_panels[HELD].error.is_some(), "refused while the run holds the documents");
    assert!(!panel.shows("Ready"));
    panel.frame();
    assert!(!panel.shows("Ready"), "not asked again while the run holds them");
    panel.app().session.end_plugin_calls();
    panel.frame();
    panel.frame();
    assert!(panel.shows("Ready"), "asked again once the run ended");
    assert_eq!(panel.app().ui.plugin_panels[HELD].error, None);
    vectorcraft_plugins::registry::remove(filter);
}

const DRAFT: &str = "test.ui.draft";

fn draw_draft(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(DRAFT));
}

/// Text typed into a field and not yet committed is not sent to a plug-in installed in its
/// plug-in's place: the new installation's field starts afresh.
#[test]
fn a_draft_is_not_sent_to_a_plug_in_installed_in_its_place() {
    let mut app = app_with_rect();
    // The plug-in answers "Got draft" only to the field's change to "Draft".
    let field = json!({"type": "string", "id": "name", "label": "Name", "value": "Leaf"});
    let got = json!({"panel": {"items": [field, {"type": "text", "text": "Got draft"}]}}).to_string();
    // Each installation's other answer names it, so installing the next one changes the module.
    let src = |install: &str| {
        let plain = json!({"panel": {"items": [field, {"type": "text", "text": install}]}}).to_string();
        tpl::when_given_else(&tpl::panel(DRAFT, ALLOWLIST, "[]"), tpl::Given::Input, r#""value":"Draft""#, &got, &plain)
    };
    put(&mut app, src("First"));
    app.run("window.pluginPanel", json!({"id": DRAFT})).unwrap();
    let mut panel = Panel::new(app, draw_draft);
    // Committed with the same installation, the draft is sent.
    panel.type_into("Name", "Draft");
    assert!(panel.shows("Got draft"));

    put(&mut panel.app(), src("Second"));
    panel.frame();
    assert!(panel.shows("Second") && !panel.shows("Got draft"), "the new installation was asked afresh");
    panel.click_role("Name", craft::ui::contract::Role::TEXT_INPUT);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("Draft");
    put(&mut panel.app(), src("Third"));
    panel.frame();
    assert!(panel.shows("Third"));
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows("Got draft"), "the draft typed for the replaced installation was sent");
}

/// `window.panel` shows a plug-in panel only for an installed panel plug-in, and neither it nor
/// `window.pluginPanel` shows one in Presentation Mode; `window.panel.close` still closes the
/// panel of a plug-in that is gone.
#[test]
fn a_plug_in_panel_shows_only_for_a_panel_plug_in_outside_presentation_mode() {
    let mut app = app_with_rect();
    let filter = wat::parse_str(tpl::returning(&tpl::manifest("test.ui.filter", "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&filter)})).unwrap();
    for (panel, why) in [("plugin:test.ui.filter", "not a panel"), ("plugin:test.ui.missing", "no plug-in")] {
        let e = app.run("window.panel", json!({"panel": panel})).unwrap_err();
        assert!(e.contains(why), "{panel}: {e}");
        assert!(!open(&app, panel), "{panel}");
    }

    let id = "test.ui.presenting";
    install(&mut app, id, &json!({"panel": {"items": []}}));
    let panel = plugin_panel::panel_id(id);
    app.ui.screen_mode = 3;
    let e = app.run("window.pluginPanel", json!({"id": id})).unwrap_err();
    assert!(e.contains("Presentation Mode"), "{e}");
    assert!(app.run("window.panel", json!({"panel": panel})).is_err());
    assert!(!open(&app, &panel));
    app.ui.screen_mode = 0;

    app.run("window.pluginPanel", json!({"id": id})).unwrap();
    app.run("plugin.remove", json!({"id": id})).unwrap();
    app.run("window.panel.close", json!({"panel": panel})).unwrap();
    assert!(!open(&app, &panel));
}

mod events;
mod tests_rich;
