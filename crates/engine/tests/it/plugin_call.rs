//! A filter plug-in whose manifest's `commandAllowlist` names commands calls them with `vc_call`:
//! each call sees what the calls before it left, the calls and the filter's output are one undo
//! step, and a run that fails leaves the document as it was.
//!
//! Each test runs in a process of its own: installed plug-ins are process-wide.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;
use vectorcraft_testkit::in_own_process;

/// The command imports and the strings the plug-ins pass: the ids "select.all" (0x2000, 10 bytes),
/// "object.move" (0x2010, 11), "no.such.cmd" (0x2020, 11), "effect.apply" (0x2030, 12) and
/// "select.globalEditOptions" (0x2040, 24), and the arguments `{"dx":5,"dy":0}` (0x2100, 15),
/// `{"dx":"x"}` (0x2200, 10), `{"effect":"plugin.test.call.fx"}` (0x2300, 32) and `{"size":true}`
/// (0x2400, 13).
const CALLS: &str = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_call_result" (func $vc_call_result (param i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2010) "object.move")
  (data (i32.const 0x2020) "no.such.cmd")
  (data (i32.const 0x2030) "effect.apply")
  (data (i32.const 0x2040) "select.globalEditOptions")
  (data (i32.const 0x2100) "{\22dx\22:5,\22dy\22:0}")
  (data (i32.const 0x2200) "{\22dx\22:\22x\22}")
  (data (i32.const 0x2300) "{\22effect\22:\22plugin.test.call.fx\22}")
  (data (i32.const 0x2400) "{\22size\22:true}")"#;

/// Selects everything.
const SELECT_ALL: &str = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0) (i32.const 0)))";
/// Moves the selection 5 to the right.
const MOVE: &str = "(drop (call $vc_call (i32.const 0x2010) (i32.const 11) (i32.const 0x2100) (i32.const 15)))";

const EMPTY: &str = r#"{"objects":[]}"#;

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// Installs filter `id` with `permissions` (a JSON list) and `allowlist` (a JSON list), whose
/// `vc_run` runs `first`, then returns `output` → what `plugin.install` returned, or why it refused.
fn install(s: &mut Session, id: &str, permissions: &str, allowlist: &str, first: &str, output: &str) -> Result<Value, String> {
    let manifest =
        format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{permissions},"commandAllowlist":{allowlist}}}"#);
    let wasm = wat::parse_str(tpl::with_imports(&manifest, CALLS, first, output)).unwrap();
    let grant: Value = serde_json::from_str(permissions).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant, "replace": true})).map_err(|e| e.to_string())
}

/// A filter `id` that may read and change the document and call `select.all` and `object.move`.
fn install_mover(s: &mut Session, id: &str, first: &str, output: &str) {
    install(s, id, r#"["doc.read","doc.write","commands"]"#, r#"["select.all","object.move"]"#, first, output).unwrap();
}

/// A document with two rectangles and nothing selected.
fn document() -> Session {
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    run(&mut s, "file.new", json!({"width": 400, "height": 200}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 10, "width": 50, "height": 50}));
    run(&mut s, "select.none", json!({}));
    s
}

/// The active document's layers, its undo and redo steps and how many objects are selected.
fn state(s: &mut Session) -> (Value, usize, usize, usize) {
    let content = run(s, "document.inspect", json!({}))["layers"].take();
    let d = s.doc().unwrap();
    (content, d.history.undo.len(), d.history.redo.len(), d.selection.len())
}

/// Runs filter `id` on nothing, so only its calls change the document.
fn run_plugin(s: &mut Session, id: &str) -> Result<Value, String> {
    s.execute("plugin.run", &json!({"id": id, "ids": []})).map_err(|e| e.to_string())
}

#[test]
fn calls_see_each_others_changes_and_make_one_undo_step() {
    if !in_own_process("plugin_call::calls_see_each_others_changes_and_make_one_undo_step") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    install_mover(&mut s, "test.call.mover", &[SELECT_ALL, MOVE].concat(), EMPTY);
    run_plugin(&mut s, "test.call.mover").unwrap();
    let after = state(&mut s);
    // `object.move` moved what `select.all` selected: both rectangles.
    let xs: Vec<&Value> = after.0[0]["children"].as_array().unwrap().iter().map(|c| &c["bounds"]["x"]).collect();
    assert_eq!(xs, [&json!(105.0), &json!(15.0)]);
    assert_eq!(after.1, before.1 + 1, "one undo step");
    assert_eq!(s.doc().unwrap().history.undo.last().map(|u| u.label.as_str()), Some("Test test.call.mover"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(state(&mut s).0, before.0);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(state(&mut s).0, after.0);
    // Without `select.all` nothing is selected, so `object.move` has nothing to move.
    run(&mut s, "select.none", json!({}));
    install_mover(&mut s, "test.call.mover", MOVE, EMPTY);
    assert!(run_plugin(&mut s, "test.call.mover").is_err());
    run(&mut s, "plugin.remove", json!({"id": "test.call.mover"}));
}

#[test]
fn a_run_that_fails_after_its_calls_changes_nothing() {
    if !in_own_process("plugin_call::a_run_that_fails_after_its_calls_changes_nothing") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    // A trap, an output that isn't JSON, and a command that fails, each after the move.
    let bad_move = "(drop (call $vc_call (i32.const 0x2010) (i32.const 11) (i32.const 0x2200) (i32.const 10)))";
    for (first, output) in
        [([SELECT_ALL, MOVE, "unreachable"].concat(), EMPTY), ([SELECT_ALL, MOVE].concat(), "nope"), ([SELECT_ALL, MOVE, bad_move].concat(), EMPTY)]
    {
        install_mover(&mut s, "test.call.fails", &first, output);
        assert!(run_plugin(&mut s, "test.call.fails").is_err(), "{first} {output}");
        assert_eq!(state(&mut s), before, "{first} {output}");
    }
    run(&mut s, "plugin.remove", json!({"id": "test.call.fails"}));
    // Session state a call changed outside the document goes back too: Global Edit's options.
    let options = "(drop (call $vc_call (i32.const 0x2040) (i32.const 24) (i32.const 0x2400) (i32.const 13))) unreachable";
    let allowlist = r#"["select.globalEditOptions"]"#;
    install(&mut s, "test.call.options", r#"["doc.read","commands"]"#, allowlist, options, EMPTY).unwrap();
    assert!(run_plugin(&mut s, "test.call.options").is_err());
    assert_eq!(run(&mut s, "select.globalEditOptions", json!({}))["size"], json!(false));
    run(&mut s, "plugin.remove", json!({"id": "test.call.options"}));
}

/// A command that changes state a failed run can't put back (the preferences, a tool's options, a
/// drag's state) is refused at install, by name.
#[test]
fn install_refuses_reviewed_denials() {
    if !in_own_process("plugin_call::install_refuses_reviewed_denials") {
        return;
    }
    let mut s = document();
    for refused in ["object.liquify", "object.pathfinder.options", "addon.pen.nextSegment"] {
        let allowlist = format!(r#"["select.all","{refused}"]"#);
        let e = install(&mut s, "test.call.reviewed", r#"["doc.read","commands"]"#, &allowlist, "", EMPTY).unwrap_err();
        assert!(e.contains(refused) && e.contains("may not call"), "{e}");
    }
}

#[test]
fn install_refuses_a_command_a_plugin_may_not_call_and_reports_unknown_ones() {
    if !in_own_process("plugin_call::install_refuses_a_command_a_plugin_may_not_call_and_reports_unknown_ones") {
        return;
    }
    let mut s = document();
    let first = "(drop (call $vc_call (i32.const 0x2020) (i32.const 11) (i32.const 0) (i32.const 0)))";
    for refused in ["document.save", "edit.undo", "plugin.run", "script.run"] {
        let allowlist = format!(r#"["select.all","{refused}"]"#);
        let e = install(&mut s, "test.call.refused", r#"["doc.read","commands"]"#, &allowlist, "", EMPTY).unwrap_err();
        assert!(e.contains(refused) && e.contains("may not call"), "{e}");
    }
    let r = install(&mut s, "test.call.unknown", r#"["doc.read","commands"]"#, r#"["select.all","no.such.cmd"]"#, first, EMPTY).unwrap();
    assert_eq!(r["unknownCommands"], json!(["no.such.cmd"]));
    let e = run_plugin(&mut s, "test.call.unknown").unwrap_err();
    assert!(e.contains("no.such.cmd"), "{e}");
    run(&mut s, "plugin.remove", json!({"id": "test.call.unknown"}));
}

#[test]
fn a_call_that_names_a_plugin_is_refused() {
    if !in_own_process("plugin_call::a_call_that_names_a_plugin_is_refused") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    let first = format!("{SELECT_ALL} (drop (call $vc_call (i32.const 0x2030) (i32.const 12) (i32.const 0x2300) (i32.const 32)))");
    install(&mut s, "test.call.fx", r#"["doc.read","doc.write","commands"]"#, r#"["select.all","effect.apply"]"#, &first, EMPTY).unwrap();
    let e = run_plugin(&mut s, "test.call.fx").unwrap_err();
    assert!(e.contains("may not call"), "{e}");
    assert_eq!(state(&mut s), before);
    run(&mut s, "plugin.remove", json!({"id": "test.call.fx"}));
}

#[test]
fn without_doc_write_a_call_that_edits_is_refused() {
    if !in_own_process("plugin_call::without_doc_write_a_call_that_edits_is_refused") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    let allowlist = r#"["select.all","object.move"]"#;
    install(&mut s, "test.call.reader", r#"["doc.read","commands"]"#, allowlist, &[SELECT_ALL, MOVE].concat(), EMPTY).unwrap();
    let e = run_plugin(&mut s, "test.call.reader").unwrap_err();
    assert!(e.contains("may not call"), "{e}");
    assert_eq!(state(&mut s), before);
    // Selecting changes no art, so it runs.
    install(&mut s, "test.call.reader", r#"["doc.read","commands"]"#, allowlist, SELECT_ALL, EMPTY).unwrap();
    run_plugin(&mut s, "test.call.reader").unwrap();
    run(&mut s, "plugin.remove", json!({"id": "test.call.reader"}));
}

/// Installs filter `id` that may read and change the document and call `allowlist`, whose `vc_run`
/// makes `calls` (command id and arguments) in order, dropping their codes, then returns nothing.
fn install_calls(s: &mut Session, id: &str, allowlist: &str, calls: &[(&str, &str)]) {
    install_calls_returning(s, id, allowlist, calls, EMPTY);
}

/// [`install_calls`], whose `vc_run` returns `output` after its calls.
fn install_calls_returning(s: &mut Session, id: &str, allowlist: &str, calls: &[(&str, &str)], output: &str) {
    let mut imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))"#.to_string();
    let mut first = String::new();
    for (i, (cmd, args)) in calls.iter().enumerate() {
        let at = 0x3000 + i * 0x400;
        imports += &format!(r#" (data (i32.const {at}) "{}") (data (i32.const {}) "{}")"#, tpl::string(cmd), at + 0x100, tpl::string(args));
        first += &format!("(drop (call $vc_call (i32.const {at}) (i32.const {}) (i32.const {}) (i32.const {})))", cmd.len(), at + 0x100, args.len());
    }
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write","commands"],"commandAllowlist":{allowlist}}}"#
    );
    let wasm = wat::parse_str(tpl::with_imports(&manifest, &imports, &first, output)).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    let grant = json!(["doc.read", "doc.write", "commands"]);
    run(s, "plugin.install", json!({"dataBase64": data, "grant": grant, "replace": true}));
}

/// A filter that renames a symbol with a call may still return the name it was given: its 3D effect
/// maps the renamed symbol. A name it was not given is refused, and the rename is undone.
#[test]
fn a_filter_that_renames_a_symbol_may_return_the_name_it_was_given() {
    if !in_own_process("plugin_call::a_filter_that_renames_a_symbol_may_return_the_name_it_was_given") {
        return;
    }
    let mut s = document();
    let mark = run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 10, "height": 10}));
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark["id"]]}));
    let solid = run(&mut s, "shape.rectangle", json!({"x": 250, "y": 10, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let params = json!({"depth": 10, "graphics": [{"symbol": "Mark"}]});
    run(&mut s, "effect.apply", json!({"ids": [solid], "effect": "threeD.extrude", "item": null, "params": params}));
    let before = s.doc().unwrap().doc.clone();
    let run_naming = |s: &mut Session, name: &str| {
        let effect = json!({"id": "threeD.extrude", "params": {"depth": 20, "graphics": [{"symbol": name}]}});
        let output = json!({"objects": [{"id": solid, "effects": [effect]}]}).to_string();
        let rename = ("symbol.options", r#"{"name":"Mark","newName":"Logo"}"#);
        install_calls_returning(s, "test.call.renames", r#"["symbol.options"]"#, &[rename], &output);
        s.execute("plugin.run", &json!({"id": "test.call.renames", "ids": [solid]})).map_err(|e| e.to_string())
    };
    let e = run_naming(&mut s, "Gone").unwrap_err();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Gone`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    run_naming(&mut s, "Mark").unwrap();
    let doc = &s.doc().unwrap().doc;
    let has = |name: &str| doc.symbols.iter().any(|x| x.name == name);
    assert_eq!((has("Logo"), has("Mark")), (true, false));
    let effect = &doc.node(vectorcraft_doc::NodeId(solid)).unwrap().appearance.effects[0];
    assert_eq!((effect.params["depth"].as_f64(), &effect.params["graphics"][0]["symbol"]), (Some(20.0), &json!("Logo")));
    run(&mut s, "plugin.remove", json!({"id": "test.call.renames"}));
}

/// A symbol that a filter's call maps onto the object it was given, and a later call deletes, may not
/// be named by its output: only the symbols the object named before the calls may be missing.
#[test]
fn a_symbol_that_only_a_call_mapped_may_not_be_named_once_deleted() {
    if !in_own_process("plugin_call::a_symbol_that_only_a_call_mapped_may_not_be_named_once_deleted") {
        return;
    }
    let mut s = document();
    for (name, x) in [("Mark", 200), ("Extra", 220)] {
        let art = run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}));
        run(&mut s, "threeD.addGraphic", json!({"name": name, "ids": [art["id"]]}));
    }
    let solid = run(&mut s, "shape.rectangle", json!({"x": 250, "y": 10, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let params = json!({"depth": 10, "graphics": [{"symbol": "Mark"}]});
    run(&mut s, "effect.apply", json!({"ids": [solid], "effect": "threeD.extrude", "item": null, "params": params}));
    let before = s.doc().unwrap().doc.clone();
    let map_extra = json!({"ids": [solid], "index": 0, "item": null, "params": {"graphics": [{"symbol": "Extra"}]}});
    let delete = json!({"names": ["Mark", "Extra"]});
    // The filter drops the results of its calls, so they are shown to work without it first.
    run(&mut s, "effect.setParams", map_extra.clone());
    run(&mut s, "symbol.delete", delete.clone());
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
    let (map_extra, delete) = (map_extra.to_string(), delete.to_string());
    let run_naming = |s: &mut Session, name: &str| {
        let effect = json!({"id": "threeD.extrude", "params": {"depth": 20, "graphics": [{"symbol": name}]}});
        let output = json!({"objects": [{"id": solid, "effects": [effect]}]}).to_string();
        let calls = [("effect.setParams", map_extra.as_str()), ("symbol.delete", delete.as_str())];
        install_calls_returning(s, "test.call.deletes", r#"["effect.setParams","symbol.delete"]"#, &calls, &output);
        s.execute("plugin.run", &json!({"id": "test.call.deletes", "ids": [solid]})).map_err(|e| e.to_string())
    };
    let e = run_naming(&mut s, "Extra").unwrap_err();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Extra`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    run_naming(&mut s, "Mark").unwrap();
    let left = &s.doc().unwrap().doc.symbols;
    assert!(!left.iter().any(|x| x.name == "Mark" || x.name == "Extra"), "the calls ran");
    run(&mut s, "plugin.remove", json!({"id": "test.call.deletes"}));
}

/// Two objects, each with a 3D effect that maps a symbol of its own (`Mark`, then `Star`), and a
/// selected object to redefine a symbol with → their ids.
fn two_mapped_solids(s: &mut Session) -> (u64, u64, u64) {
    let mut solids = [0; 2];
    for (i, (name, x)) in [("Mark", 200), ("Star", 220)].into_iter().enumerate() {
        let art = run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}));
        run(s, "threeD.addGraphic", json!({"name": name, "ids": [art["id"]]}));
        let solid = run(s, "shape.rectangle", json!({"x": x + 50, "y": 10, "width": 50, "height": 50}));
        let params = json!({"depth": 10, "graphics": [{"symbol": name}]});
        run(s, "effect.apply", json!({"ids": [solid["id"]], "effect": "threeD.extrude", "item": null, "params": params}));
        solids[i] = solid["id"].as_u64().unwrap();
    }
    let art = run(s, "shape.rectangle", json!({"x": 10, "y": 100, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [art]}));
    (solids[0], solids[1], art)
}

/// Runs a filter on `ids` that makes `calls` and then maps symbol `name` onto the first of `ids`.
/// The calls are made without the filter first and undone: it drops their results.
fn run_mapping(s: &mut Session, calls: &[(&str, Value)], ids: &[u64], name: &str) -> Result<Value, String> {
    let before = s.doc().unwrap().doc.clone();
    for (cmd, args) in calls {
        run(s, cmd, args.clone());
    }
    for _ in calls {
        run(s, "edit.undo", json!({}));
    }
    assert_eq!(s.doc().unwrap().doc, before);
    let effect = json!({"id": "threeD.extrude", "params": {"depth": 20, "graphics": [{"symbol": name}]}});
    let mut objects = vec![json!({"id": ids[0], "effects": [effect]})];
    objects.extend(ids[1..].iter().map(|id| json!({"id": id})));
    let allowlist = json!(calls.iter().map(|(cmd, _)| cmd).collect::<std::collections::BTreeSet<_>>()).to_string();
    let args: Vec<String> = calls.iter().map(|(_, args)| args.to_string()).collect();
    let calls: Vec<(&str, &str)> = calls.iter().zip(&args).map(|((cmd, _), args)| (*cmd, args.as_str())).collect();
    install_calls_returning(s, "test.call.maps", &allowlist, &calls, &json!({"objects": objects}).to_string());
    let r = s.execute("plugin.run", &json!({"id": "test.call.maps", "ids": ids})).map_err(|e| e.to_string());
    run(s, "plugin.remove", json!({"id": "test.call.maps"}));
    r
}

/// A symbol that the calls renamed and redefined may not be named by the name the filter was given,
/// also when a call took the effect that mapped it off the object.
#[test]
fn a_redefined_symbol_may_not_be_named_as_before_when_no_object_maps_it() {
    if !in_own_process("plugin_call::a_redefined_symbol_may_not_be_named_as_before_when_no_object_maps_it") {
        return;
    }
    let mut s = document();
    let (solid, _, art) = two_mapped_solids(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let calls = [
        ("symbol.options", json!({"name": "Mark", "newName": "Logo"})),
        ("symbol.update", json!({"name": "Logo", "ids": [art]})),
        ("effect.remove", json!({"ids": [solid], "index": 0, "item": null})),
    ];
    let e = run_mapping(&mut s, &calls, &[solid], "Mark").unwrap_err();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Mark`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    run_mapping(&mut s, &calls, &[solid], "Logo").unwrap();
    let effects = &s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(solid)).unwrap().appearance.effects;
    assert_eq!(effects[0].params["graphics"][0]["symbol"], json!("Logo"));
}

/// A symbol that a call deleted may still be named, also when the calls renamed and redefined the
/// symbol of another object the filter was given.
#[test]
fn a_deleted_symbol_may_be_named_beside_one_that_was_redefined() {
    if !in_own_process("plugin_call::a_deleted_symbol_may_be_named_beside_one_that_was_redefined") {
        return;
    }
    let mut s = document();
    let (marked, starred, art) = two_mapped_solids(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let calls = [
        ("symbol.delete", json!({"names": ["Mark"]})),
        ("symbol.options", json!({"name": "Star", "newName": "Logo"})),
        ("symbol.update", json!({"name": "Logo", "ids": [art]})),
    ];
    let e = run_mapping(&mut s, &calls, &[starred, marked], "Star").unwrap_err();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Star`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    run_mapping(&mut s, &calls, &[marked, starred], "Mark").unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.symbols.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Logo"], "the calls ran");
    let effects = &doc.node(vectorcraft_doc::NodeId(marked)).unwrap().appearance.effects;
    assert_eq!(effects[0].params["graphics"][0]["symbol"], json!("Mark"));
}

/// Arguments that carry a file or folder key at any depth, such as an effect's
/// `textureImage.path`, are refused before the command runs, so no file is read; arguments nested
/// without one run.
#[test]
fn a_call_whose_arguments_name_a_file_is_refused() {
    if !in_own_process("plugin_call::a_call_whose_arguments_name_a_file_is_refused") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    let allowlist = r#"["select.all","effect.apply","effect.setParams"]"#;
    let select = ("select.all", "");
    for (cmd, args) in [
        ("effect.apply", r#"{"effect":"distort.glass","params":{"textureImage":{"path":"missing-texture.png"}}}"#),
        ("effect.setParams", r#"{"index":0,"params":{"textureImage":{"path":"missing-texture.png"}}}"#),
        ("effect.apply", r#"{"effect":"distort.glass","params":{"layers":[{"name":"a"},{"file":"missing-texture.png"}]}}"#),
    ] {
        install_calls(&mut s, "test.call.files", allowlist, &[select, (cmd, args)]);
        let e = run_plugin(&mut s, "test.call.files").unwrap_err();
        assert!(e.contains("may not call") && e.contains(cmd), "{args}: {e}");
        assert_eq!(state(&mut s), before, "{args}");
    }
    // The same effect with ordinary nested params runs.
    install_calls(&mut s, "test.call.files", allowlist, &[select, ("effect.apply", r#"{"effect":"distort.glass","params":{"distortion":5}}"#)]);
    run_plugin(&mut s, "test.call.files").unwrap();
    assert_eq!(state(&mut s).1, before.1 + 1, "one undo step");
    run(&mut s, "plugin.remove", json!({"id": "test.call.files"}));
}

/// A command's result describes the document, so a plug-in without `doc.read` may call nothing.
#[test]
fn without_doc_read_every_call_is_refused() {
    if !in_own_process("plugin_call::without_doc_read_every_call_is_refused") {
        return;
    }
    let mut s = document();
    let before = state(&mut s);
    install(&mut s, "test.call.blind", r#"["commands"]"#, r#"["select.all"]"#, SELECT_ALL, EMPTY).unwrap();
    let e = run_plugin(&mut s, "test.call.blind").unwrap_err();
    assert!(e.contains("may not call") && e.contains("select.all"), "{e}");
    assert_eq!(state(&mut s), before);
    // The same for an id no command has: without `doc.read` the answer never depends on the command.
    let unknown = "(drop (call $vc_call (i32.const 0x2020) (i32.const 11) (i32.const 0) (i32.const 0)))";
    install(&mut s, "test.call.blind", r#"["commands"]"#, r#"["no.such.cmd"]"#, unknown, EMPTY).unwrap();
    let e = run_plugin(&mut s, "test.call.blind").unwrap_err();
    assert!(e.contains("may not call") && e.contains("no.such.cmd"), "{e}");
    run(&mut s, "plugin.remove", json!({"id": "test.call.blind"}));
}
