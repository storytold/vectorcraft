//! Object › Plug-ins › Apply Last Filter and Last Filter…: the object filter that last ran in the
//! session runs again with the same parameters, or opens its dialog with them, and each filter's
//! dialog opens with the parameters it last ran with. Both items are off before a filter ran and
//! once that filter was removed or installed again.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;

use super::plugins::{Window, at, window};
use crate::dialogs::plugin::{APPLY_LAST, LAST, NO_LAST_FILTER};
use crate::{VectorcraftApp, dialogs, menus};

/// The whole-number parameter `n` of [`filter`]: 0 to 10, 3 by default.
const N: &str = r#"{"n":{"type":"int","min":0,"max":10,"default":3}}"#;

/// An app with a new 200 × 200 pt document.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// A filter `id` named `name` with `params` that adds a 30 pt wide triangle when it is given `n` 7,
/// and a 50 pt square otherwise.
fn filter(id: &str, name: &str, params: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"{name}","version":"1","kind":"filter","params":{params}}}"#);
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    let square = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[50,0]},{"p":[50,50]},{"p":[0,50]}]}]}}]}"#;
    wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""n":7"#, triangle, square)).unwrap()
}

/// Installs `wasm`, in place of a plug-in with its id if there is one.
fn install(app: &mut VectorcraftApp, wasm: &[u8]) {
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(wasm), "replace": true})).unwrap();
}

/// The width of what a filter run returned as `ids`, in points.
fn width(app: &VectorcraftApp, ran: &Value) -> f64 {
    let ids: Vec<vectorcraft_doc::NodeId> = ran["ids"].as_array().unwrap().iter().map(|i| vectorcraft_doc::NodeId(i.as_u64().unwrap())).collect();
    let r = app.session.doc().unwrap().doc.bounds_of(&ids, false).unwrap();
    r.x1 - r.x0
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// The id of the dialog on top of the host.
fn top(app: &VectorcraftApp) -> Option<egui::Id> {
    app.dialogs()?.with(|host| host.open_dialogs().last().map(|d| d.id))
}

/// The values of the dialog on top of the host, as automation lists them.
fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().last().and_then(|d| d.fields.clone()))).unwrap_or(Value::Null)
}

/// Draws a frame a tenth of a second after the one before.
fn step(h: &mut Window) {
    let time = h.input_mut().time.unwrap_or(0.0) + 0.1;
    at(h, time);
}

/// Sets `field` of the top dialog as `ui.dialog.set` does, and draws the frame that previews it.
fn set(h: &mut Window, field: &str, value: Value) {
    let (ctx, id) = (h.ctx.clone(), top(h.state()).expect("a dialog is open"));
    h.state().dialogs().expect("the dialog host").with(|host| host.set_json_field(&ctx, id, field, value)).unwrap();
    step(h);
}

/// Answers the top dialog with OK (`ok`) or Cancel and draws the frames that take the answer.
fn answer(h: &mut Window, ok: bool) {
    let (ctx, id) = (h.ctx.clone(), top(h.state()).expect("a dialog is open"));
    let done = h.state().dialogs().expect("the dialog host").with(|host| if ok { host.confirm_by_id(&ctx, id) } else { host.cancel_by_id(&ctx, id) });
    assert!(done, "the dialog took the answer");
    for _ in 0..3 {
        step(h);
        if top(h.state()) != Some(id) {
            return;
        }
    }
    panic!("the answered dialog stayed open");
}

/// Runs `cmd` with `p`, then draws the frame that shows the dialog it opened.
fn open(h: &mut Window, cmd: &str, p: Value) {
    h.state_mut().run(cmd, p).unwrap();
    step(h);
    assert!(top(h.state()).is_some(), "{cmd} opened a dialog");
}

/// The value of `n` filter `id`'s own dialog opens with, after which the dialog is canceled.
fn opens_with(h: &mut Window, id: &str) -> Value {
    open(h, "plugin.dialog", json!({"id": id}));
    let n = fields(h.state())["n"].clone();
    answer(h, false);
    n
}

/// Both items are off, and say so when run, until a filter ran; then they are named after it, and
/// Apply runs it again with its parameters on what is selected now (nothing, here), without a
/// dialog, as one undo step.
#[test]
fn apply_last_filter_runs_the_last_filter_again_with_its_parameters() {
    let mut h = window(app());
    let app = h.state_mut();
    let id = "test.ui.last.apply";
    install(app, &filter(id, "Grow Shape", N));
    let entries = menus::menu_entries(app);
    let under: Vec<&str> = entries.iter().filter(|e| e.path == ["Object", "Plug-ins"]).map(|e| e.label.as_str()).take(2).collect();
    assert_eq!(under, ["Apply Last Filter", "Last Filter…"], "the first items of Object › Plug-ins");
    for cmd in [APPLY_LAST, LAST] {
        assert!(!menus::enabled(app, cmd), "{cmd} before any filter ran");
        assert_eq!(app.run(cmd, json!({})), Err(NO_LAST_FILTER.to_string()));
    }
    assert_eq!(menus::dynamic_label(app, APPLY_LAST, "Apply Last Filter"), "Apply Last Filter");

    let first = app.run("plugin.dialog", json!({"id": id, "params": {"n": 7}})).unwrap();
    assert_eq!(width(app, &first), 30.0);
    assert_eq!(app.last_filters.last_id(), Some(id));
    assert!(menus::enabled(app, APPLY_LAST) && menus::enabled(app, LAST));
    assert_eq!(menus::dynamic_label(app, APPLY_LAST, "Apply Last Filter"), "Apply Grow Shape");
    assert_eq!(menus::dynamic_label(app, LAST, "Last Filter…"), "Grow Shape…");
    assert_eq!(menus::display_label(app, APPLY_LAST, "Apply Last Filter"), "Apply Grow Shape");

    app.run("select.none", json!({})).unwrap();
    let undo = undo_len(app);
    let again = app.run(APPLY_LAST, json!({})).unwrap();
    step(&mut h);
    assert!(top(h.state()).is_none(), "no dialog");
    let app = h.state();
    assert_eq!(width(app, &again), 30.0, "the same parameters: n 7");
    assert_ne!(again["ids"], first["ids"], "a new run");
    let st = app.session.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.undo.last().unwrap().label.as_str()), (undo + 1, "Grow Shape"));
}

/// Last Filter… opens the dialog with the parameters the filter last ran with; Cancel changes
/// nothing, and OK runs it, with a kept preview or without one, the values it ran with becoming
/// the last ones.
#[test]
fn last_filter_opens_its_dialog_with_the_last_parameters() {
    let mut h = window(app());
    let id = "test.ui.last.dialog";
    install(h.state_mut(), &filter(id, "Grow Dialog…", N));
    h.state_mut().run("plugin.dialog", json!({"id": id, "params": {"n": 7}})).unwrap();
    assert_eq!(menus::dynamic_label(h.state(), LAST, "Last Filter…"), "Grow Dialog…", "one ellipsis");
    h.state_mut().run("select.none", json!({})).unwrap();
    let undo = undo_len(h.state());

    open(&mut h, LAST, json!({}));
    assert_eq!(fields(h.state())["n"], json!(7), "the last value");
    answer(&mut h, false);
    assert_eq!(undo_len(h.state()), undo, "Cancel changes nothing");

    // OK with the preview kept.
    open(&mut h, LAST, json!({}));
    set(&mut h, "n", json!(5));
    assert!(h.state().session.in_interaction(), "previewing");
    answer(&mut h, true);
    assert_eq!(undo_len(h.state()), undo + 1);
    open(&mut h, LAST, json!({}));
    assert_eq!(fields(h.state())["n"], json!(5), "OK made 5 the last value");

    // OK without a preview.
    set(&mut h, "n", json!(7));
    set(&mut h, "preview", json!(false));
    assert!(!h.state().session.in_interaction(), "the preview is off");
    answer(&mut h, true);
    assert_eq!(undo_len(h.state()), undo + 2);
    h.state_mut().run("select.none", json!({})).unwrap();
    let again = h.state_mut().run(APPLY_LAST, json!({})).unwrap();
    assert_eq!(width(h.state(), &again), 30.0);
}

#[test]
fn scoped_filter_dialogs_use_the_opening_document_and_current_selection() {
    let mut h = window(app());
    let id = "test.ui.last.scope";
    let manifest = json!({
        "id": id, "name": "Scoped Filter", "kind": "filter", "api": 7,
        "permissions": ["doc.read", "doc.write"], "inputScope": "document",
        "params": serde_json::from_str::<Value>(N).unwrap(),
    });
    let wasm = wat::parse_str(tpl::returning(&manifest.to_string(), r#"{"objects":[]}"#)).unwrap();
    h.state_mut()
        .run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read", "doc.write"], "replace": true}))
        .unwrap();
    h.state_mut().run("plugin.run", json!({"id": id, "ids": []})).unwrap();
    let mut rect = |x| {
        h.state_mut().run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        h.state().session.active().unwrap().selection.objects[0]
    };
    let (first, second) = (rect(0), rect(40));
    h.state_mut().run("select.set", json!({"ids": [first.0]})).unwrap();
    open(&mut h, LAST, json!({}));
    set(&mut h, "preview", json!(false));
    h.state_mut().run("select.set", json!({"ids": [second.0]})).unwrap();
    answer(&mut h, true);
    let doc = &h.state().session.active().unwrap().doc;
    assert!(doc.node(first).is_some());
    assert!(doc.node(second).is_none());

    h.state_mut().run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let other = h.state_mut().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let other = vectorcraft_doc::NodeId(other["id"].as_u64().unwrap());
    h.state_mut().run("document.activate", json!({"index": 0})).unwrap();
    open(&mut h, "plugin.dialog", json!({"id": id}));
    set(&mut h, "preview", json!(false));
    h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
    step(&mut h);
    assert!(top(h.state()).is_none());
    assert!(h.state().session.active().unwrap().doc.node(other).is_some());
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
}

/// Each filter's own dialog opens with the parameters that filter last ran with, never another
/// filter's; one that hasn't run opens with its defaults.
#[test]
fn each_filter_dialog_opens_with_its_own_last_parameters() {
    let mut h = window(app());
    let (a, b, c) = ("test.ui.last.own.a", "test.ui.last.own.b", "test.ui.last.own.c");
    for (id, name) in [(a, "Own A"), (b, "Own B"), (c, "Own C")] {
        install(h.state_mut(), &filter(id, name, N));
    }
    for (id, n) in [(a, 7), (b, 2), (a, 8), (b, 1)] {
        h.state_mut().run("plugin.dialog", json!({"id": id, "params": {"n": n}})).unwrap();
    }
    assert_eq!(h.state().last_filters.last_id(), Some(b));
    for (id, n) in [(a, 8), (b, 1), (c, 3)] {
        assert_eq!(opens_with(&mut h, id), json!(n), "{id}");
    }
}

/// A filter a script runs leaves the last filter and the values its own dialog opens with as they
/// were, whether or not one ran before.
#[test]
fn a_filter_a_script_runs_is_not_the_last_filter() {
    let mut h = window(app());
    let (menu, scripted) = ("test.ui.last.menu", "test.ui.last.scripted");
    install(h.state_mut(), &filter(menu, "Menu", N));
    install(h.state_mut(), &filter(scripted, "Scripted", N));
    let source = format!("vc.run('plugin.run', {{id: '{scripted}', params: {{n: 7}}, ids: []}});");
    let run_script = |app: &mut VectorcraftApp| {
        app.session.script_frames = false;
        let undo = undo_len(app);
        app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap();
        assert_eq!(undo_len(app), undo + 1, "the filter ran");
    };
    run_script(h.state_mut());
    assert_eq!(h.state().last_filters.last_id(), None);
    assert_eq!(opens_with(&mut h, scripted), json!(3), "its default: only a script ran it");
    h.state_mut().run("plugin.run", json!({"id": scripted, "n": 2, "ids": []})).unwrap();
    h.state_mut().run("plugin.run", json!({"id": menu, "n": 1, "ids": []})).unwrap();
    run_script(h.state_mut());
    assert_eq!(h.state().last_filters.last_id(), Some(menu));
    assert_eq!(opens_with(&mut h, scripted), json!(2), "the value it ran with outside the script");
}

/// A batch step, a direct `plugin.run` and an Action Batch step count; a failed run, a plug-in's own
/// command and a live effect don't.
#[test]
fn only_successful_filter_runs_become_the_last_filter() {
    let mut h = window(app());
    let id = "test.ui.last.kinds";
    install(h.state_mut(), &filter(id, "Kinds", N));
    assert!(h.state_mut().run("plugin.run", json!({"id": id, "params": {"n": "seven"}})).is_err());
    assert_eq!(h.state().last_filters.last_id(), None, "a run that failed");

    let steps = json!({"commands": [{"command": "plugin.run", "params": {"id": id, "params": {"n": 7}}}]});
    h.state_mut().run("command.batch", steps).unwrap();
    assert_eq!(h.state().last_filters.last_id(), Some(id), "a batch step");
    assert_eq!(opens_with(&mut h, id), json!(7));

    let other = "test.ui.last.kinds.other";
    install(h.state_mut(), &filter(other, "Other", N));
    h.state_mut().run("plugin.run", json!({"id": other, "n": 2})).unwrap();
    assert_eq!(h.state().last_filters.last_id(), Some(other), "a direct run, its parameters as top-level keys");
    assert_eq!(opens_with(&mut h, other), json!(2));

    let app = h.state_mut();
    let cmds = "test.ui.last.cmds";
    let manifest = format!(r#"{{"id":"{cmds}","name":"Cmds","version":"1","kind":"filter","commands":[{{"id":"grow","label":"Grow"}}]}}"#);
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    install(app, &wat::parse_str(tpl::returning(&manifest, triangle)).unwrap());
    app.run("plugin.test.ui.last.cmds.grow", json!({})).unwrap();
    assert_eq!(app.last_filters.last_id(), Some(other), "a plug-in's own command");

    let fx = tpl::module(&tpl::manifest("test.ui.last.fx", "effect", "{}"), tpl::ECHO, "", 1);
    install(app, &wat::parse_str(fx).unwrap());
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    app.run("effect.apply", json!({"effect": "plugin.test.ui.last.fx"})).unwrap();
    assert_eq!(app.last_filters.last_id(), Some(other), "a live effect");

    // Action Batch over the document's data sets counts once a data set ran the step.
    app.run("dataset.new", json!({"name": "a"})).unwrap();
    let steps = json!([{"command": "plugin.run", "params": {"id": id, "params": {"n": 5}}}]);
    let r = app.run("action.batch", json!({"source": "datasets", "commands": steps})).unwrap();
    assert_eq!((r["count"].clone(), r["failed"].clone()), (json!(1), json!(0)), "{r}");
    assert_eq!(app.last_filters.last_id(), Some(id), "an Action Batch step");
    assert_eq!(opens_with(&mut h, id), json!(5));
}

/// Every filter step of a batch counts, in the order the steps ran: the last one becomes the last
/// filter, each filter's dialog opens with the parameters it last ran with in the batch, and a
/// filter that ran twice keeps the newer ones.
#[test]
fn every_filter_step_of_a_batch_counts() {
    let mut h = window(app());
    let (a, b) = ("test.ui.last.batch.a", "test.ui.last.batch.b");
    install(h.state_mut(), &filter(a, "Batch A", N));
    install(h.state_mut(), &filter(b, "Batch B", N));
    let steps = json!([
        {"command": "plugin.run", "params": {"id": a, "params": {"n": 4}}},
        {"command": "plugin.run", "params": {"id": b, "params": {"n": 2}}},
        {"command": "plugin.run", "params": {"id": a, "params": {"n": 7}}},
        {"command": "plugin.run", "params": {"id": b, "params": {"n": 6}}},
    ]);
    h.state_mut().run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(h.state().last_filters.last_id(), Some(b), "the last filter step");
    for (id, n) in [(a, 7), (b, 6)] {
        assert_eq!(opens_with(&mut h, id), json!(n), "{id}");
    }

    // Filters installed in the batch: installing another plug-in after a filter ran keeps that
    // filter's parameters.
    let (c, d) = ("test.ui.last.batch.c", "test.ui.last.batch.d");
    let steps = json!([
        {"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&filter(c, "Batch C", N)), "replace": true}},
        {"command": "plugin.run", "params": {"id": c, "params": {"n": 7}}},
        {"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&filter(d, "Batch D", N)), "replace": true}},
        {"command": "plugin.run", "params": {"id": d, "params": {"n": 2}}},
    ]);
    h.state_mut().run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(h.state().last_filters.last_id(), Some(d), "the last filter step");
    for (id, n) in [(c, 7), (d, 2)] {
        assert_eq!(opens_with(&mut h, id), json!(n), "{id}");
    }

    // The same over an Action Batch, with the filters in the other order.
    h.state_mut().run("dataset.new", json!({"name": "a"})).unwrap();
    let steps = json!([
        {"command": "plugin.run", "params": {"id": b, "params": {"n": 1}}},
        {"command": "plugin.run", "params": {"id": a, "params": {"n": 9}}},
    ]);
    let r = h.state_mut().run("action.batch", json!({"source": "datasets", "commands": steps})).unwrap();
    assert_eq!((r["count"].clone(), r["failed"].clone()), (json!(1), json!(0)), "{r}");
    assert_eq!(h.state().last_filters.last_id(), Some(a), "the last Action Batch filter step");
    for (id, n) in [(a, 9), (b, 1)] {
        assert_eq!(opens_with(&mut h, id), json!(n), "{id}");
    }
}

/// Installing the plug-in again, even the same module, another module with its id, one whose
/// manifest no longer takes the parameters, and removing it turn both items off, and the new
/// module's dialog opens with its own defaults. Installing another plug-in keeps them.
#[test]
fn the_last_filter_is_off_once_its_plugin_is_removed_or_replaced() {
    let mut h = window(app());
    let app = h.state_mut();
    let id = "test.ui.last.stale";
    let wasm = filter(id, "Stale", N);
    install(app, &wasm);
    app.run("plugin.dialog", json!({"id": id, "params": {"n": 7}})).unwrap();
    install(app, &filter("test.ui.last.unrelated", "Unrelated", N));
    assert!(menus::enabled(app, APPLY_LAST), "another plug-in installed");
    install(app, &wasm);
    assert!(!menus::enabled(app, APPLY_LAST), "the same module again");
    app.run("plugin.dialog", json!({"id": id, "params": {"n": 7}})).unwrap();

    // Another module and then the first one again: the run with the first one doesn't come back.
    install(app, &filter(id, "Stale", r#"{"n":{"type":"int","min":0,"max":20,"default":3}}"#));
    install(app, &wasm);
    assert!(!menus::enabled(app, APPLY_LAST), "replaced, then the module that ran installed again");

    install(app, &filter(id, "Stale", r#"{"n":{"type":"choice","options":["a","b"],"default":"b"}}"#));
    for cmd in [APPLY_LAST, LAST] {
        assert!(!menus::enabled(app, cmd), "{cmd} once the parameters no longer fit");
        assert_eq!(app.run(cmd, json!({})), Err(NO_LAST_FILTER.to_string()));
    }
    assert_eq!(menus::dynamic_label(app, APPLY_LAST, "Apply Last Filter"), "Apply Last Filter");
    assert_eq!(opens_with(&mut h, id), json!("b"), "the new module's default");

    let app = h.state_mut();
    install(app, &filter(id, "Stale", r#"{"n":{"type":"int","min":0,"max":20,"default":3}}"#));
    assert!(!menus::enabled(app, APPLY_LAST), "another module, though it takes n 7");
    app.run("plugin.dialog", json!({"id": id, "params": {"n": 7}})).unwrap();
    assert!(menus::enabled(app, APPLY_LAST));
    app.run("plugin.remove", json!({"id": id})).unwrap();
    assert!(!menus::enabled(app, APPLY_LAST) && !menus::enabled(app, LAST), "removed");
    assert_eq!(app.run(APPLY_LAST, json!({})), Err(NO_LAST_FILTER.to_string()));

    // A batch that runs the filter and then replaces its module.
    install(app, &wasm);
    let other = filter(id, "Stale", r#"{"n":{"type":"int","min":0,"max":20,"default":3}}"#);
    let steps = json!([
        {"command": "plugin.run", "params": {"id": id, "params": {"n": 7}}},
        {"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&other), "replace": true}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.last_filters.last_id(), Some(id));
    assert!(!menus::enabled(app, APPLY_LAST) && !menus::enabled(app, LAST), "replaced after it ran in the batch");

    // A batch that runs the filter and then installs another plug-in keeps it.
    install(app, &wasm);
    let unrelated = filter("test.ui.last.unrelated", "Unrelated", N);
    let steps = json!([
        {"command": "plugin.run", "params": {"id": id, "params": {"n": 7}}},
        {"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&unrelated), "replace": true}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert!(menus::enabled(app, APPLY_LAST), "another plug-in installed after it ran in the batch");

    // A batch that runs the filter, removes it and installs the same module again.
    let steps = json!([
        {"command": "plugin.run", "params": {"id": id, "params": {"n": 7}}},
        {"command": "plugin.remove", "params": {"id": id}},
        {"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true}},
    ]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert!(!menus::enabled(app, APPLY_LAST), "installed again in the batch after it ran");
}

/// A batch that runs a filter and then retries its stored module that didn't load, which installs
/// another module with its id, leaves Apply Last Filter off.
#[test]
fn a_retry_that_replaces_the_filter_after_it_ran_in_a_batch_forgets_it() {
    let mut h = window(app());
    let app = h.state_mut();
    let id = "test.ui.last.retried";
    let store = std::env::temp_dir().join(format!("vectorcraft-ui-last-filter-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store);
    std::fs::create_dir_all(&store).unwrap();
    app.session.attach_plugin_store(store.clone());
    let wasm = filter(id, "Retried", N);
    install(app, &wasm);
    // The module the store keeps for it.
    let stored = std::fs::read_dir(&store).unwrap().filter_map(Result::ok).map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "wasm"));
    let file = stored.expect("the store keeps the module").display().to_string();
    std::fs::write(&file, b"\0asm?").unwrap();
    app.session.load_stored_plugins();
    std::fs::write(&file, filter(id, "Other", N)).unwrap();

    let steps = json!([
        {"command": "plugin.run", "params": {"id": id, "params": {"n": 7}}},
        {"command": "plugin.retry", "params": {"file": file}},
    ]);
    let r = app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.last_filters.last_id(), Some(id), "{r}");
    assert_eq!(vectorcraft_plugins::registry::get(id).map(|p| p.manifest().name.clone()).as_deref(), Some("Other"), "the retry installed it");
    assert!(!menus::enabled(app, APPLY_LAST) && !menus::enabled(app, LAST), "replaced by the retry after it ran: {r}");
    vectorcraft_plugins::registry::remove(id);
    let _ = std::fs::remove_dir_all(&store);
}

/// A filter that runs in the background becomes the last filter only when its result is applied:
/// starting it or canceling it doesn't. Apply Last Filter starts it in the background as its menu
/// item does. With no document open both items are off.
#[test]
fn a_background_run_becomes_the_last_filter_only_when_applied() {
    let mut app = app();
    let id = "test.ui.last.heavy";
    let manifest = format!(r#"{{"id":"{id}","name":"Heavy Last","version":"1","kind":"filter","budget":"heavy"}}"#);
    let wasm = wat::parse_str(tpl::spinning(&manifest, 1_000_000_000, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "allowHeavy": true})).unwrap();
    assert_eq!(app.run("plugin.dialog", json!({"id": id})).unwrap()["background"], true);
    assert_eq!(app.last_filters.last_id(), None, "started");
    crate::plugin_runs::cancel_all(&mut app);
    crate::plugin_runs::poll(&mut app);
    assert_eq!(app.last_filters.last_id(), None, "canceled");

    // As its result would be applied: `plugin.run` with its parameters.
    dialogs::plugin::record(&mut app, &json!({"id": id, "params": {}}));
    assert_eq!(app.run(APPLY_LAST, json!({})).unwrap()["background"], true, "in the background, as its menu item runs it");
    crate::plugin_runs::cancel_all(&mut app);

    // A filter with parameters, so Last Filter… would open its dialog.
    let with_params = "test.ui.last.nodoc";
    install(&mut app, &filter(with_params, "No Document", N));
    let mut empty = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    dialogs::plugin::record(&mut empty, &json!({"id": with_params, "params": {"n": 7}}));
    assert_eq!(empty.last_filters.last_id(), Some(with_params));
    assert!(!menus::enabled(&empty, APPLY_LAST) && !menus::enabled(&empty, LAST), "no document");
    assert_eq!(dialogs::plugin::apply_last(&mut empty), Err("no document open".into()));
    assert_eq!(dialogs::plugin::open_last(&mut empty), Err("no document open".into()));
    assert!(top(&empty).is_none(), "no dialog opens without a document");
}

/// The native menu reads its rows again when the filter that ran last changes, also when nothing
/// else changed.
#[test]
fn the_native_menu_follows_the_last_filter() {
    let mut app = app();
    let (a, b) = ("test.ui.last.native.a", "test.ui.last.native.b");
    install(&mut app, &filter(a, "Native A", N));
    install(&mut app, &filter(b, "Native B", N));
    dialogs::plugin::record(&mut app, &json!({"id": a, "params": {}}));
    let before = crate::menus::model::state_key(&app, None);
    dialogs::plugin::record(&mut app, &json!({"id": b, "params": {}}));
    assert_ne!(crate::menus::model::state_key(&app, None), before);
}
