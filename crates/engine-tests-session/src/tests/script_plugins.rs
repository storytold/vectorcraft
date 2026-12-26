//! Installed object filters a script runs with `plugin.run`: the run's one undo step, a filter that
//! fails, filters that call commands, the grant, and the other `plugin.*` commands, which a script
//! may not run.

use serde_json::{Value, json};
use vectorcraft_plugins::wat as tpl;

use crate::script::{STEP_LABEL, refused_to_scripts};
use crate::*;

/// The output of a filter that adds one triangle.
const TRIANGLE: &str = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
const EMPTY: &str = r#"{"objects":[]}"#;

/// The command imports, the ids "select.all" (0x2000, 10 bytes) and "object.move" (0x2010, 11), and
/// the arguments `{"dx":5,"dy":0}` (0x2100, 15).
const CALLS: &str = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_call_result" (func $vc_call_result (param i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2010) "object.move")
  (data (i32.const 0x2100) "{\22dx\22:5,\22dy\22:0}")"#;

/// Selects everything and moves it 5 to the right.
const MOVE_ALL: &str = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0) (i32.const 0)))
  (drop (call $vc_call (i32.const 0x2010) (i32.const 11) (i32.const 0x2100) (i32.const 15)))";

/// A script line that adds a rectangle at `x` 100.
const RECT: &str = "vc.run('shape.rectangle', {x: 100, y: 10, width: 20, height: 20});";

/// A document with one rectangle at `x` 10, in a session that takes grants from requests.
fn session() -> Session {
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s
}

/// Installs the module `src` with the permissions `grant`.
fn install(s: &mut Session, src: &str, grant: &[&str]) {
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// Installs filter `id`, which moves everything 5 to the right with command calls, then runs `then`.
fn install_mover(s: &mut Session, id: &str, then: &str) {
    let grant = ["doc.read", "doc.write", "commands"];
    let manifest =
        json!({"id": id, "name": "Mover", "kind": "filter", "api": 2, "permissions": grant, "commandAllowlist": ["select.all", "object.move"]});
    install(s, &tpl::with_imports(&manifest.to_string(), CALLS, &format!("{MOVE_ALL} {then}"), EMPTY), &grant);
}

fn script(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// A script line that runs filter `id` on nothing, as an expression.
fn filter_call(id: &str) -> String {
    format!("vc.run('plugin.run', {{id: '{id}', ids: []}})")
}

/// `call` in a `try` that logs the error's message, or `"ok"`.
fn caught(call: &str) -> String {
    format!("try {{ {call}; vc.log('ok'); }} catch (e) {{ vc.log(e.message); }}")
}

/// The left edges of the document's objects, from the bottom up.
fn lefts(s: &Session) -> Vec<f64> {
    let doc = &s.doc().unwrap().doc;
    let ids = doc.layers.iter().flat_map(|l| l.children().unwrap()).map(|n| n.id);
    ids.map(|id| doc.bounds_of(&[id], false).unwrap().x0).collect()
}

fn undo_labels(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

/// The filter's object and the script's own edits are one undo step, and the script gets the ids.
#[test]
fn a_script_runs_an_installed_filter_in_its_one_undo_step() {
    let mut s = session();
    let id = "test.script.filter.adds";
    install(&mut s, &tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE), &[]);
    let before = undo_labels(&s);
    let r = script(&mut s, &format!("{RECT} vc.log({}.ids);", filter_call(id))).unwrap();
    let added = s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().id;
    assert_eq!(r["log"], json!([[added.0]]), "{r}");
    assert_eq!(lefts(&s), [10.0, 100.0, 0.0]);
    let after = undo_labels(&s);
    assert_eq!(after.len(), before.len() + 1, "{after:?}");
    assert_eq!(after.last().map(String::as_str), Some(STEP_LABEL));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(lefts(&s), [10.0]);
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// A filter's command calls join the script's step, and a call-making filter that fails puts back
/// its calls alone: the script catches the error and what it did before stays.
#[test]
fn a_filter_that_calls_commands_joins_the_script_s_step_or_is_put_back_alone() {
    let mut s = session();
    let (moves, fails) = ("test.script.filter.moves", "test.script.filter.fails");
    install_mover(&mut s, moves, "");
    install_mover(&mut s, fails, "unreachable");
    let before = undo_labels(&s);

    script(&mut s, &format!("{RECT} {};", filter_call(moves))).unwrap();
    assert_eq!(lefts(&s), [15.0, 105.0]);
    assert_eq!(undo_labels(&s).len(), before.len() + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(lefts(&s), [10.0]);

    // As a step of a batch, which is a step of the script's own.
    let rect = json!({"command": "shape.rectangle", "params": {"x": 100, "y": 10, "width": 20, "height": 20}});
    let batch = json!({"commands": [rect, {"command": "plugin.run", "params": {"id": moves, "ids": []}}]});
    script(&mut s, &format!("vc.run('command.batch', {batch});")).unwrap();
    assert_eq!(lefts(&s), [15.0, 105.0]);
    assert_eq!(undo_labels(&s).len(), before.len() + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(lefts(&s), [10.0]);

    let r = script(&mut s, &format!("{RECT} {}", caught(&filter_call(fails)))).unwrap();
    assert!(r["log"][0].as_str().is_some_and(|m| m.contains("trapped")), "{r}");
    assert_eq!(lefts(&s), [10.0, 100.0], "the calls of the filter that failed are put back");
    assert_eq!(undo_labels(&s).len(), before.len() + 1);
    s.execute("edit.undo", &json!({})).unwrap();

    // An error after a filter that succeeded puts the whole run back.
    assert!(script(&mut s, &format!("{RECT} {}; throw new Error('stop');", filter_call(moves))).is_err());
    assert_eq!(lefts(&s), [10.0]);
    assert_eq!(undo_labels(&s), before);
    for id in [moves, fails] {
        s.execute("plugin.remove", &json!({"id": id})).unwrap();
    }
}

/// A script's run of a filter has the filter's grant and no more.
#[test]
fn a_filter_a_script_runs_keeps_to_its_grant() {
    let mut s = session();
    let id = "test.script.filter.reads";
    let manifest = json!({"id": id, "name": "Reads", "kind": "filter", "api": 2, "permissions": ["doc.read"]}).to_string();
    install(&mut s, &tpl::returning(&manifest, TRIANGLE), &["doc.read"]);
    let r = script(&mut s, &caught(&filter_call(id))).unwrap();
    assert!(r["log"][0].as_str().is_some_and(|m| m.contains("wasn't granted `doc.write`")), "{r}");
    assert_eq!(lefts(&s), [10.0]);
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// Of the `plugin.*` commands `plugin.run` alone is open to a script: not the ones that install,
/// remove or turn off a plug-in, nor a plug-in's own commands, called directly or in a batch.
#[test]
fn a_script_runs_no_other_plugin_command() {
    let mut s = session();
    let id = "test.script.filter.commands";
    let manifest = json!({"id": id, "name": "Commands", "kind": "filter", "commands": [{"id": "grow", "label": "Grow"}]}).to_string();
    let module = tpl::returning(&manifest, TRIANGLE);
    install(&mut s, &module, &[]);
    let grow = crate::cmd::plugin::command_id(id, "grow");
    let data = vectorcraft_format::base64_encode(&wat::parse_str(&module).unwrap());
    for (command, params) in [
        ("plugin.install", json!({"dataBase64": data, "replace": true})),
        ("plugin.remove", json!({"id": id})),
        ("plugin.setEnabled", json!({"id": id, "enabled": false})),
        (grow.as_str(), json!({})),
    ] {
        let batch = json!({"commands": [{"command": command, "params": params}]});
        for call in [format!("vc.run('{command}', {params})"), format!("vc.run('command.batch', {batch})")] {
            let r = script(&mut s, &caught(&call)).unwrap();
            assert!(r["log"][0].as_str().is_some_and(|m| m.contains(&format!("cannot run `{command}`"))), "{call}: {r}");
        }
    }
    assert_eq!(lefts(&s), [10.0]);
    assert!(vectorcraft_plugins::registry::get(id).is_some());
    // The command `grow` of a plug-in with the id `run`.
    assert!(refused_to_scripts("plugin.run.grow"));
    let r = script(&mut s, "vc.log(vc.commands.map(function (c) { return c.id; }).filter(function (i) { return i.indexOf('plugin.') === 0; }));");
    assert_eq!(r.unwrap()["log"], json!([["plugin.run"]]));
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// `app.doScript` plays an action's `plugin.run` step, and an action with a step that removes a
/// plug-in stops before any step.
#[test]
fn do_script_plays_a_filter_step() {
    let mut s = session();
    let id = "test.script.filter.action";
    install(&mut s, &tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE), &[]);
    let play = json!({"command": "plugin.run", "params": {"id": id, "ids": []}});
    let remove = json!({"command": "plugin.remove", "params": {"id": id}});
    let actions = json!([
        {"set": "Set", "name": "Filter", "steps": [play]},
        {"set": "Set", "name": "Remove", "steps": [play, remove]},
    ]);
    let source = format!("app.doScript('Filter', 'Set'); {}", caught("app.doScript('Remove', 'Set')"));
    let r = s.execute("script.run", &json!({"source": source, "name": "t.js", "actions": actions})).unwrap();
    assert!(r["log"][0].as_str().is_some_and(|m| m.contains("runs `plugin.remove`, which a script cannot run")), "{r}");
    assert_eq!(lefts(&s), [10.0, 0.0], "one filter run");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}
