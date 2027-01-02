//! Panel plug-ins (`"kind": "panel"`) through the engine: `plugin.panelEvent` hands a panel its
//! event, what it kept, its values and the selection, keeps what it returns, and runs its commands
//! as one undo step, or none of them when one is refused or fails. A panel runs only the commands
//! its `commandAllowlist` names, and installing one asks for the permissions it lists.
//!
//! Each test runs in a process of its own: installed plug-ins are process-wide.

use serde_json::{Value, json};
use vectorcraft_engine::{EngineError, Session};
use vectorcraft_plugins::panel::MAX_FILE;
use vectorcraft_plugins::wat::{self as tpl, Given};
use vectorcraft_testkit::in_own_process;

/// The commands the test panels' `commandAllowlist` names.
const ALLOWLIST: &str = r#"["shape.rectangle","text.create","variable.define","variable.bind","dataset.new","dataset.next","dataset.select","select.all","select.allOnArtboard"]"#;

/// A document with one rectangle, selected, in a session that takes `grant` from requests.
fn session() -> Session {
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

/// The paths of the active document (each has its anchors).
fn paths(s: &Session) -> usize {
    String::from_utf8(vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap().matches("\"anchors\"").count()
}

/// Installs the plug-in written in WAT `src`, granting it `grant` (a JSON list) → what
/// `plugin.install` returned, or why it refused.
fn try_install(s: &mut Session, src: &str, grant: &str) -> Result<Value, EngineError> {
    let wasm = wat::parse_str(src).unwrap_or_else(|e| panic!("bad test WAT: {e}"));
    let grant: Value = serde_json::from_str(grant).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true}))
}

/// Installs the panel written in WAT `src`, granting it what test panels ask for.
fn install(s: &mut Session, src: &str) {
    try_install(s, src, tpl::PANEL_PERMISSIONS).unwrap();
}

/// A panel `id` that answers every event with `output`.
fn answering(s: &mut Session, id: &str, output: &Value) {
    install(s, &tpl::returning(&tpl::panel(id, ALLOWLIST, "[]"), &output.to_string()));
}

/// A panel `id` that answers `{"panel": {}}` only when what it is given (`given`) holds `needle`.
fn expecting(s: &mut Session, id: &str, given: Given, needle: &str) {
    install(s, &tpl::when_given(&tpl::panel(id, ALLOWLIST, "[]"), given, needle, r#"{"panel":{}}"#));
}

fn event(s: &mut Session, id: &str, event: Value, values: Value) -> Result<Value, EngineError> {
    s.execute("plugin.panelEvent", &json!({"id": id, "event": event, "values": values}))
}

fn click(s: &mut Session, id: &str) -> Result<Value, EngineError> {
    event(s, id, json!({"type": "click", "target": "add"}), Value::Null)
}

fn rectangle(x: i32) -> Value {
    json!({"command": "shape.rectangle", "params": {"x": x, "y": 100, "width": 20, "height": 20}})
}

/// The panel's answer comes back as it is, and its commands run as one undo step.
#[test]
fn a_panel_answers_with_its_panel_and_commands_that_run_as_one_step() {
    if !in_own_process("plugin_panel::a_panel_answers_with_its_panel_and_commands_that_run_as_one_step") {
        return;
    }
    let mut s = session();
    let panel = json!({"title": "Shapes", "items": [{"type": "button", "id": "add", "label": "Add"}]});
    answering(&mut s, "test.shapes", &json!({"panel": panel, "commands": [rectangle(150), rectangle(200)]}));
    let before = paths(&s);
    let r = click(&mut s, "test.shapes").unwrap();
    assert_eq!((&r["plugin"], &r["panel"]), (&json!("test.shapes"), &panel));
    assert_eq!(r["results"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!(paths(&s), before + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paths(&s), before, "one undo step takes both back");
    // The batch is journaled, not the event: replaying the journal needs no plug-in.
    assert!(s.journal.iter().any(|(id, _)| id == "command.batch"));
    assert!(!s.journal.iter().any(|(id, _)| id == "plugin.panelEvent"));
}

/// A panel event as a step of a batch is refused, and none of the batch's steps stays done: its
/// commands would run as a second batch inside the first.
#[test]
fn a_panel_event_is_not_a_batch_step() {
    if !in_own_process("plugin_panel::a_panel_event_is_not_a_batch_step") {
        return;
    }
    let mut s = session();
    answering(&mut s, "test.nested", &json!({"panel": {}, "commands": [rectangle(150)]}));
    let (before, journaled) = (paths(&s), s.journal.len());
    let step = json!({"command": "plugin.panelEvent", "params": {"id": "test.nested", "event": {"type": "click", "target": "add"}}});
    let e = s.execute("command.batch", &json!({"commands": [rectangle(200), step]})).unwrap_err();
    assert!(e.to_string().contains("not as a step of a batch"), "{e}");
    assert_eq!(paths(&s), before);
    assert_eq!(s.journal.len(), journaled, "nothing journaled");
}

/// The panel is given its event, the values of its fields, the selected paths and its `_context`;
/// a test panel that answers only when it finds a text in what it is given shows each.
#[test]
fn a_panel_is_given_its_event_values_and_selection() {
    if !in_own_process("plugin_panel::a_panel_is_given_its_event_values_and_selection") {
        return;
    }
    let mut s = session();
    for (given, needle) in [
        (Given::Input, r#""type":"click""#),
        (Given::Input, r#""target":"add""#),
        (Given::Input, r#""width":40"#),
        (Given::Input, r#""type":"path""#),
        (Given::Params, r#""mode":"panel""#),
    ] {
        expecting(&mut s, "test.given", given, needle);
        let r = event(&mut s, "test.given", json!({"type": "click", "target": "add"}), json!({"width": 40}));
        assert!(r.is_ok(), "{needle}: {r:?}");
    }
    // Without it, the panel hands its input back, which is no answer.
    expecting(&mut s, "test.given", Given::Input, "not there");
    let e = click(&mut s, "test.given").unwrap_err();
    assert!(e.to_string().contains("panel"), "{e}");
}

/// The paths come with the anchors picked on them with Direct Selection.
#[test]
fn a_panel_is_given_the_picked_anchors() {
    if !in_own_process("plugin_panel::a_panel_is_given_the_picked_anchors") {
        return;
    }
    let mut s = session();
    expecting(&mut s, "test.picks", Given::Input, r#""selected":{"anchors":[[0,2]],"segments":[]}"#);
    assert!(click(&mut s, "test.picks").is_err(), "selected whole");
    let id = s.doc().unwrap().selection.objects[0].0;
    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 2]]})).unwrap();
    let r = click(&mut s, "test.picks");
    assert!(r.is_ok(), "the panel was not given the picked anchor: {r:?}");
}

/// With Real-time Drawing off, a click during a drag gives the panel the rectangle as the drag
/// left it: the move by 7 pt is committed first, so commands the panel answers with act on what it
/// was given.
#[test]
fn a_panel_is_given_the_edit_in_progress() {
    if !in_own_process("plugin_panel::a_panel_is_given_the_edit_in_progress") {
        return;
    }
    use vectorcraft_tools::Action;
    let mut s = session();
    expecting(&mut s, "test.dragged", Given::Input, r#""bounds":[17.0,10.0,117.0,60.0]"#);
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    s.apply_actions(vec![Action::Begin("Move".into()), Action::Preview("object.move".into(), json!({"dx": 7, "dy": 0}))]).unwrap();
    let r = click(&mut s, "test.dragged");
    assert!(r.is_ok(), "the panel was not given the moved rectangle: {r:?}");
    assert!(!s.in_interaction());
}

/// A panel without `doc.read` is given no objects.
#[test]
fn a_panel_without_doc_read_is_given_no_objects() {
    if !in_own_process("plugin_panel::a_panel_without_doc_read_is_given_no_objects") {
        return;
    }
    let mut s = session();
    let blind = r#"{"id":"test.blind","name":"Blind","kind":"panel","permissions":["ui.panel"]}"#;
    try_install(&mut s, &tpl::when_given(blind, Given::Input, r#""objects":[]"#, r#"{"panel":{}}"#), r#"["ui.panel"]"#).unwrap();
    click(&mut s, "test.blind").unwrap();
    let sees = r#"{"id":"test.sees","name":"Sees","kind":"panel","permissions":["ui.panel","doc.read"]}"#;
    try_install(&mut s, &tpl::when_given(sees, Given::Input, r#""objects":[]"#, r#"{"panel":{}}"#), r#"["ui.panel","doc.read"]"#).unwrap();
    assert!(click(&mut s, "test.sees").is_err(), "with doc.read it is given the selected rectangle");
}

/// A file picked in the panel comes with its name and its bytes, as plain base64, never its folder;
/// bytes that aren't base64, or more than a panel takes, are refused before the plug-in runs.
#[test]
fn a_panel_is_given_the_file_picked() {
    if !in_own_process("plugin_panel::a_panel_is_given_the_file_picked") {
        return;
    }
    let mut s = session();
    let csv = vectorcraft_format::base64_encode(b"name,Title\nOne,Alpha\n");
    let picked = |data: &str| json!({"type": "file", "target": "pick", "name": "data.csv", "dataBase64": data});
    let bytes = format!(r#""dataBase64":"{csv}""#);
    for needle in [r#""type":"file""#, r#""target":"pick""#, r#""name":"data.csv""#, &bytes] {
        expecting(&mut s, "test.file", Given::Input, needle);
        assert!(event(&mut s, "test.file", picked(&csv), Value::Null).is_ok(), "{needle}");
    }
    // White space in the base64 is left out before the plug-in is given it.
    let spaced = format!("{}\n{}", &csv[..8], &csv[8..]);
    assert!(event(&mut s, "test.file", picked(&spaced), Value::Null).is_ok());
    let big = vectorcraft_format::base64_encode(&vec![0; MAX_FILE + 1]);
    for (data, why) in [("not base64!", "not base64"), (big.as_str(), "larger than")] {
        let e = event(&mut s, "test.file", picked(data), Value::Null).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }) && e.to_string().contains(why), "{e}");
    }
    let e = event(&mut s, "test.file", json!({"type": "file", "target": "pick", "name": "/tmp/data.csv", "dataBase64": csv}), Value::Null);
    assert!(e.unwrap_err().to_string().contains("without its folder"));
}

/// Only a panel that asks for selection events is sent one, and its answer runs no commands: they
/// could change the selection, and so send it again. Refused, the panel keeps what it kept.
#[test]
fn a_selection_event_goes_only_to_a_panel_that_asks_and_runs_no_commands() {
    if !in_own_process("plugin_panel::a_selection_event_goes_only_to_a_panel_that_asks_and_runs_no_commands") {
        return;
    }
    let mut s = session();
    let selection = json!({"type": "selection"});
    answering(&mut s, "test.quiet", &json!({"panel": {}}));
    let e = event(&mut s, "test.quiet", selection.clone(), Value::Null).unwrap_err();
    assert!(e.to_string().contains("doesn't ask for selection events"), "{e}");

    let asks = tpl::panel("test.selection", ALLOWLIST, r#"["selection"]"#);
    install(&mut s, &tpl::when_given(&asks, Given::Input, r#""type":"selection""#, r#"{"panel":{},"state":{"seen":1}}"#));
    event(&mut s, "test.selection", selection.clone(), Value::Null).unwrap();
    install(&mut s, &tpl::returning(&asks, &json!({"panel": {}, "state": {"seen": 2}, "commands": [rectangle(150)]}).to_string()));
    let before = paths(&s);
    let e = event(&mut s, "test.selection", selection, Value::Null).unwrap_err();
    assert!(e.to_string().contains("in answer to a selection event"), "{e}");
    assert_eq!(paths(&s), before);
    expecting(&mut s, "test.selection", Given::Input, r#""state":{"seen":1}"#);
    click(&mut s, "test.selection").unwrap();
}

/// What a panel keeps comes back with its next event; `null` forgets it, and so does removing the
/// plug-in.
#[test]
fn a_panel_keeps_its_state_between_events() {
    if !in_own_process("plugin_panel::a_panel_keeps_its_state_between_events") {
        return;
    }
    let mut s = session();
    answering(&mut s, "test.state", &json!({"panel": {}, "state": {"count": 1}}));
    click(&mut s, "test.state").unwrap();
    expecting(&mut s, "test.state", Given::Input, r#""state":{"count":1}"#);
    click(&mut s, "test.state").unwrap();
    // No `state` keeps it.
    click(&mut s, "test.state").unwrap();
    answering(&mut s, "test.state", &json!({"panel": {}, "state": null}));
    click(&mut s, "test.state").unwrap();
    expecting(&mut s, "test.state", Given::Input, r#""state":null"#);
    click(&mut s, "test.state").unwrap();

    answering(&mut s, "test.state", &json!({"panel": {}, "state": {"count": 2}}));
    click(&mut s, "test.state").unwrap();
    s.execute("plugin.remove", &json!({"id": "test.state"})).unwrap();
    expecting(&mut s, "test.state", Given::Input, r#""state":null"#);
    click(&mut s, "test.state").unwrap();
}

/// Removing a panel plug-in in one session ends what it kept in every session: installed again,
/// it is given no state in a session that kept some. Replacing it without a removal keeps it.
#[test]
fn removing_a_panel_ends_its_state_in_every_session() {
    if !in_own_process("plugin_panel::removing_a_panel_ends_its_state_in_every_session") {
        return;
    }
    let (mut kept, mut other) = (session(), session());
    answering(&mut kept, "test.shared", &json!({"panel": {}, "state": {"count": 1}}));
    click(&mut kept, "test.shared").unwrap();
    expecting(&mut other, "test.shared", Given::Input, r#""state":{"count":1}"#);
    click(&mut kept, "test.shared").unwrap();
    other.execute("plugin.remove", &json!({"id": "test.shared"})).unwrap();
    expecting(&mut other, "test.shared", Given::Input, r#""state":null"#);
    click(&mut kept, "test.shared").unwrap();
}

/// A click while the Shape Builder merges on another thread gives the panel the merged art: the
/// merge is applied before the panel reads the document, so the commands it answers with act on
/// what it was given.
#[test]
fn a_panel_is_given_a_merge_computed_on_another_thread() {
    if !in_own_process("plugin_panel::a_panel_is_given_a_merge_computed_on_another_thread") {
        return;
    }
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let v = ViewInfo::default();
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    s.execute("file.new", &json!({"width": 600, "height": 200})).unwrap();
    // 40 squares in a row, each overlapping the next: enough segments that the merge runs on
    // another thread.
    for k in 0..40 {
        s.execute("shape.rectangle", &json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    s.execute("select.all", &json!({})).unwrap();
    answering(&mut s, "test.merging", &json!({"panel": {}}));
    s.select_tool("shapeBuilder", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 10.0), v).unwrap();
    s.tool_poll(v, true).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 10.0), v).unwrap();
    assert!(s.tool_editing() && s.tool_waiting(), "the merge is being computed");
    assert_eq!(paths(&s), 40);
    click(&mut s, "test.merging").unwrap();
    assert!(!s.tool_editing(), "the merge was applied before the panel was given the document");
    assert_eq!(paths(&s), 41, "the overlap and what is left of the two squares over it");
}

/// A command the panel's `commandAllowlist` doesn't name refuses them all before any runs, and the
/// panel keeps what it kept. Commands a plug-in may never call, such as one that changes the
/// preferences, can't be named in it: installing a panel that names one is refused.
#[test]
fn a_command_the_allowlist_does_not_name_runs_none() {
    if !in_own_process("plugin_panel::a_command_the_allowlist_does_not_name_runs_none") {
        return;
    }
    let mut s = session();
    for refused in ["shape.ellipse", "file.save", "edit.undo", "plugin.remove", "prefs.set", "object.blend.options", "command.batch"] {
        let commands = json!([rectangle(150), {"command": refused}]);
        answering(&mut s, "test.refused", &json!({"panel": {}, "state": {"ran": true}, "commands": commands}));
        let before = paths(&s);
        let e = click(&mut s, "test.refused").unwrap_err();
        let says = format!("may not run `{refused}`: its manifest's `commandAllowlist` doesn't list it");
        assert!(e.to_string().contains(&says), "{refused}: {e}");
        assert_eq!(paths(&s), before, "{refused}");
    }
    expecting(&mut s, "test.refused", Given::Input, r#""state":null"#);
    click(&mut s, "test.refused").unwrap();

    for never in ["object.blend.options", "object.pathfinder.options", "prefs.set", "file.save", "dataset.import", "variable.loadLibrary"] {
        let src = tpl::returning(&tpl::panel("test.never", &json!([never]).to_string(), "[]"), r#"{"panel":{}}"#);
        let e = try_install(&mut s, &src, tpl::PANEL_PERMISSIONS).unwrap_err();
        assert!(e.to_string().contains(&format!("lists `{never}` in `commandAllowlist`, which a plug-in may not call")), "{never}: {e}");
    }
}

/// A listed command whose arguments name a file or a plug-in is refused like any a plug-in may not
/// call, and none of the commands runs.
#[test]
fn a_listed_command_that_names_a_file_or_a_plug_in_runs_none() {
    if !in_own_process("plugin_panel::a_listed_command_that_names_a_file_or_a_plug_in_runs_none") {
        return;
    }
    let mut s = session();
    let file = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 9, "height": 9, "file": "/tmp/x.png"}});
    let path = json!({"command": "dataset.new", "params": {"name": "Row", "path": "/tmp/x"}});
    let plugin = json!({"command": "select.all", "params": {"effect": "plugin.test.other"}});
    for bad in [file, path, plugin] {
        answering(&mut s, "test.names", &json!({"panel": {}, "commands": [rectangle(150), bad.clone()]}));
        let before = paths(&s);
        let e = click(&mut s, "test.names").unwrap_err();
        assert!(e.to_string().contains("a plug-in may not call it"), "{bad}: {e}");
        assert_eq!(paths(&s), before, "{bad}");
    }
}

/// Installing a panel asks the user for what it lists: without a grant it isn't installed.
#[test]
fn installing_a_panel_asks_for_its_permissions() {
    if !in_own_process("plugin_panel::installing_a_panel_asks_for_its_permissions") {
        return;
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let wasm = wat::parse_str(tpl::returning(&tpl::panel("test.asks", ALLOWLIST, "[]"), r#"{"panel":{}}"#)).unwrap();
    let e = s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap_err();
    assert!(e.to_string().contains("asks for the permissions"), "{e}");
    assert!(e.to_string().contains("ui.panel"), "{e}");
    assert!(event(&mut s, "test.asks", json!({"type": "open"}), Value::Null).is_err(), "not installed");
}

/// A panel adds a data set whose variable name is also a file param key.
#[test]
fn a_panel_adds_a_data_set_with_a_variable_named_path() {
    if !in_own_process("plugin_panel::a_panel_adds_a_data_set_with_a_variable_named_path") {
        return;
    }
    let mut s = session();
    let commands = json!([
        {"command": "variable.define", "params": {"name": "path", "kind": "text"}},
        {"command": "dataset.new", "params": {"name": "Row", "values": {"path": "hello"}}},
    ]);
    answering(&mut s, "test.data.path", &json!({"panel": {}, "commands": commands}));
    click(&mut s, "test.data.path").unwrap();
    let datasets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(datasets["datasets"][0]["name"], "Row", "{datasets}");
    assert_eq!(datasets["datasets"][0]["values"]["path"], json!({"text": "hello"}), "{datasets}");
}

/// A panel sets type through a variable and steps through data sets it adds, all as one undo step.
#[test]
fn a_panel_steps_through_data_sets_it_adds() {
    if !in_own_process("plugin_panel::a_panel_steps_through_data_sets_it_adds") {
        return;
    }
    let mut s = session();
    let commands = json!([
        {"command": "text.create", "params": {"x": 20, "y": 150, "text": "Title"}},
        {"command": "variable.define", "params": {"name": "Title", "kind": "text"}},
        {"command": "variable.bind", "params": {"variable": "Title"}},
        {"command": "dataset.new", "params": {"name": "One", "values": {"Title": "Alpha"}}},
        {"command": "dataset.new", "params": {"name": "Two", "values": {"Title": "Beta"}}},
        {"command": "dataset.select", "params": {"name": "One"}},
        {"command": "dataset.next"},
    ]);
    answering(&mut s, "test.data", &json!({"panel": {}, "commands": commands}));
    let r = click(&mut s, "test.data").unwrap();
    let id = r["results"][0]["id"].clone();
    assert_eq!(s.execute("text.getRange", &json!({"id": id})).unwrap()["text"], "Beta", "{r}");
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["active"], "Two");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.execute("text.getRange", &json!({"id": id})).is_err(), "one undo step takes the type back");
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"], json!([]));
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["datasets"], json!([]));
}

/// A 1×1 PNG.
const DOT_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

/// A panel's commands touch no file: a data set it applies leaves an image variable's image as it
/// was, not reading the file it names. Replaying the batch it journaled on the same starting
/// document skips the image too. Outside a panel the same command reads it.
#[test]
fn a_panel_reads_no_file() {
    if !in_own_process("plugin_panel::a_panel_reads_no_file") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("vc-panel-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("other.png").to_string_lossy().into_owned();
    std::fs::write(&other, vectorcraft_format::base64_decode(DOT_PNG).unwrap()).unwrap();
    let start = |s: &mut Session| {
        s.execute("file.place", &json!({"name": "dot.png", "dataBase64": DOT_PNG})).unwrap();
        s.execute("variable.define", &json!({"name": "Picture", "kind": "image"})).unwrap();
        assert_eq!(s.execute("variable.bind", &json!({"variable": "Picture"})).unwrap()["bound"], 1);
    };
    let mut s = session();
    start(&mut s);
    let commands = json!([
        {"command": "dataset.new", "params": {"name": "Other", "values": {"Picture": other}}},
        {"command": "dataset.select", "params": {"name": "Other"}},
    ]);
    answering(&mut s, "test.files", &json!({"panel": {}, "commands": commands}));
    let r = click(&mut s, "test.files").unwrap();
    assert_eq!((&r["results"][1]["applied"], &r["results"][1]["skipped"]), (&json!(0), &json!(1)), "{r}");
    let (id, entry) = s.journal.iter().last().cloned().unwrap();
    assert_eq!(id, "command.batch");
    let mut replayed = session();
    start(&mut replayed);
    let r = replayed.replay(&id, &entry).unwrap();
    assert_eq!((&r["results"][1]["applied"], &r["results"][1]["skipped"]), (&json!(0), &json!(1)), "the replay reads no file either: {r}");
    let r = s.execute("dataset.select", &json!({"name": "Other"})).unwrap();
    assert_eq!((&r["applied"], &r["skipped"]), (&json!(1), &json!(0)), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The active artboard an event names reaches the answer's commands that act on it, and the
/// journaled batch keeps it; an artboard that is no index is refused.
#[test]
fn a_panel_answer_acts_on_the_artboard_the_event_names() {
    if !in_own_process("plugin_panel::a_panel_answer_acts_on_the_artboard_the_event_names") {
        return;
    }
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 200, "height": 200})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 450, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    answering(&mut s, "test.artboard", &json!({"panel": {}, "commands": [{"command": "select.allOnArtboard"}]}));
    let go = json!({"type": "click", "target": "go"});
    s.execute("plugin.panelEvent", &json!({"id": "test.artboard", "event": go, "artboard": 1})).unwrap();
    let selected: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
    assert_eq!(selected, [id.as_u64().unwrap()], "the art on the second artboard, not the first");
    assert_eq!(s.journal.iter().last().unwrap().1["artboard"], json!(1));
    let e = s.execute("plugin.panelEvent", &json!({"id": "test.artboard", "event": go, "artboard": -1})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
}

/// A command that fails rolls back the ones before it, and the panel keeps what it kept.
#[test]
fn a_failing_command_rolls_the_event_back() {
    if !in_own_process("plugin_panel::a_failing_command_rolls_the_event_back") {
        return;
    }
    let mut s = session();
    let bad = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": "wide", "height": 20}});
    answering(&mut s, "test.fails", &json!({"panel": {}, "state": {"ran": true}, "commands": [rectangle(150), bad]}));
    let before = paths(&s);
    let undo = s.doc().unwrap().history.undo.len();
    let e = click(&mut s, "test.fails").unwrap_err();
    assert!(e.to_string().contains("batch step 1"), "{e}");
    assert_eq!(paths(&s), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step is left behind");
    expecting(&mut s, "test.fails", Given::Input, r#""state":null"#);
    click(&mut s, "test.fails").unwrap();
}

/// Without a document a panel still answers; commands then have nothing to run in.
#[test]
fn without_a_document_a_panel_answers_but_runs_nothing() {
    if !in_own_process("plugin_panel::without_a_document_a_panel_answers_but_runs_nothing") {
        return;
    }
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    answering(&mut s, "test.nodoc", &json!({"panel": {"items": []}}));
    let r = event(&mut s, "test.nodoc", json!({"type": "open"}), Value::Null).unwrap();
    assert_eq!(r["panel"], json!({"items": []}));
    answering(&mut s, "test.nodoc", &json!({"panel": {}, "commands": [rectangle(0)]}));
    assert!(click(&mut s, "test.nodoc").is_err());
}

/// A panel is no filter, a filter no panel, and an event must say what happened.
#[test]
fn panels_and_events_are_checked() {
    if !in_own_process("plugin_panel::panels_and_events_are_checked") {
        return;
    }
    let mut s = session();
    answering(&mut s, "test.kind", &json!({"panel": {}}));
    let e = s.execute("plugin.run", &json!({"id": "test.kind"})).unwrap_err();
    assert!(e.to_string().contains("plugin.panelEvent"), "{e}");
    let filter = wat::parse_str(tpl::returning(&tpl::manifest("test.filter", "filter", "{}"), r#"{"objects":[]}"#)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&filter)})).unwrap();
    let e = click(&mut s, "test.filter").unwrap_err();
    assert!(e.to_string().contains("not a panel"), "{e}");
    for bad in [json!(null), json!({"type": "drag"}), json!({"type": "click"})] {
        let e = event(&mut s, "test.kind", bad.clone(), Value::Null).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{bad}: {e}");
    }
    let e = event(&mut s, "test.kind", json!({"type": "open"}), json!([1])).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    // A decline is the plug-in's message.
    answering(&mut s, "test.kind", &json!({"error": "Select a path first."}));
    let e = click(&mut s, "test.kind").unwrap_err();
    assert!(e.to_string().contains("Select a path first."), "{e}");
}
