//! Files a person picked for a plug-in run ([`crate::cmd::plugin_files`]): only the run they were
//! handed to reads them, once. The test filters return the contents of their first file, so a file
//! holding a filter's output shows in the document that the run read it.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_plugins::picked::PickedFiles;
use vectorcraft_plugins::{registry, wat as tpl};

use crate::cmd::plugin::{CHANGED_MEANWHILE, FilterRun, Ready, WaitingRun, command_id};
use crate::*;

const TRIANGLE: &str = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
const NOTHING: &str = r#"{"objects":[]}"#;
const ART: &str = r#"{"art":{"type":"file","label":"Art"}}"#;

/// A file of a test's own, removed when the test ends.
struct Temp(PathBuf);

impl Temp {
    fn new(id: &str, contents: &str) -> Temp {
        let path = std::env::temp_dir().join(format!("vc-{id}-{}.json", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        Temp(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A session with an empty document and filter `id`, which reads files for its parameter `art` and
/// for the one of its command Load.
fn session(id: &str) -> Session {
    let mut s = Session::new();
    s.allow_plugin_grants_from_requests();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    install(&mut s, id, "1");
    s
}

fn install(s: &mut Session, id: &str, version: &str) {
    install_given(s, id, version, "");
}

/// [`install`] with `more` in the manifest: members of its object, each with a comma after it.
fn install_given(s: &mut Session, id: &str, version: &str, more: &str) {
    let grant = json!(["doc.read", "doc.write", "files.read"]);
    let manifest = format!(
        r#"{{{more}"id":"{id}","name":"Reader","version":"{version}","kind":"filter","api":8,"permissions":{grant},"params":{ART},"commands":[{{"id":"load","label":"Load","params":{ART}}}]}}"#
    );
    let wasm = wat::parse_str(tpl::returning_file(&manifest, "", 4096, NOTHING)).unwrap();
    let data = vectorcraft_format::base64_encode(&wasm);
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// `file`, picked for parameter `art` of the installed plug-in `id`.
fn picked(s: &Session, id: &str, file: &Temp) -> Arc<PickedFiles> {
    let plugin = registry::get(id).unwrap();
    let file = Arc::new(s.open_plugin_file(&file.0).unwrap());
    Arc::new(PickedFiles::new(&plugin, plugin.manifest(), vec![("art".to_string(), file)]).unwrap())
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Whether a run of `command` with nothing selected adds the triangle. A run leaves what it made
/// selected, and one that is given no file would delete it.
fn draws(s: &mut Session, command: &str, params: &Value) -> bool {
    s.execute("select.none", &json!({})).unwrap();
    let before = steps(s);
    s.execute(command, params).unwrap();
    steps(s) > before
}

/// The run the files were handed to reads them; the next run, and a run of anything else, does not.
#[test]
fn only_the_run_they_were_picked_for_reads_the_files() {
    let id = "test.engine.files.once";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    let load = command_id(id, "load");
    let (filter, none) = (json!({"id": id}), json!({}));
    for (command, params) in [("plugin.run", &filter), (load.as_str(), &none)] {
        assert!(!draws(&mut s, command, params), "{command}: no file was picked");
        let files = picked(&s, id, &file);
        s.hand_plugin_files(command, files);
        assert!(draws(&mut s, command, params), "{command}: the picked file was read");
        assert!(!draws(&mut s, command, params), "{command}: the files were spent");
    }

    let files = picked(&s, id, &file);
    s.hand_plugin_files(&load, files);
    assert!(!draws(&mut s, "plugin.run", &filter), "they were for the command Load");
    assert!(!draws(&mut s, &load, &none), "the other run dropped them");

    let files = picked(&s, id, &file);
    install(&mut s, id, "2");
    s.hand_plugin_files("plugin.run", files);
    assert!(!draws(&mut s, "plugin.run", &filter), "they were for the module installed before");
    registry::remove(id);
}

/// A run that fails spends its files, and a parameter can't name a file.
#[test]
fn a_failed_run_spends_its_files_and_no_parameter_names_one() {
    let id = "test.engine.files.failed";
    let (mut s, file, broken) = (session(id), Temp::new(id, TRIANGLE), Temp::new("test.engine.files.broken", "not an output"));
    let before = steps(&s);
    let files = picked(&s, id, &broken);
    s.hand_plugin_files("plugin.run", files);
    assert!(s.execute("plugin.run", &json!({"id": id})).is_err());
    s.execute("plugin.run", &json!({"id": id})).unwrap();
    assert_eq!(steps(&s), before);
    let path = file.0.to_string_lossy();
    for art in [json!([path]), json!(path), json!([{"handle": 1, "name": "art.json", "size": 1}])] {
        let r = s.execute("plugin.run", &json!({"id": id, "params": {"art": art}}));
        assert!(matches!(r, Err(EngineError::BadParams { .. })), "{art}: {r:?}");
    }
    assert_eq!(steps(&s), before);
    registry::remove(id);
}

/// An action that recorded a run with picked files stops at that step, which says why and leaves the
/// selected art alone: played without the files, the filter would return nothing and delete it. A
/// run without files plays again.
#[test]
fn a_recorded_run_that_read_files_does_not_play_without_them() {
    let id = "test.engine.files.recorded";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    for (command, params) in [("plugin.run".to_string(), json!({"id": id})), (command_id(id, "load"), json!({}))] {
        let files = picked(&s, id, &file);
        s.hand_plugin_files(&command, files);
        s.execute(&command, &params).unwrap();
        let (recorded, step) = s.journal_for_action(0).pop().unwrap();
        assert_eq!(recorded, command);
        assert!(!step.to_string().contains(&*file.0.file_name().unwrap().to_string_lossy()), "the step does not name the file: {step}");
        let before = steps(&s);
        let e = s.replay(&command, &step).unwrap_err().to_string();
        assert!(e.contains("choose the files again"), "{e}");
        assert_eq!(steps(&s), before, "{command}");

        s.execute(&command, &params).unwrap();
        assert_eq!(steps(&s), before + 1, "{command}: without a file it deletes the selected triangle");
        let (_, step) = s.journal_for_action(0).pop().unwrap();
        s.replay(&command, &step).unwrap();
    }
    registry::remove(id);
}

/// A run made away from the session keeps its files, and its output, handed in, is applied without
/// running the plug-in again: the file has changed since, and what was read before is what applies.
#[test]
fn a_run_made_in_the_background_reads_its_files_once() {
    let id = "test.engine.files.background";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    for (command, params) in [("plugin.run".to_string(), json!({"id": id})), (command_id(id, "load"), json!({}))] {
        std::fs::write(&file.0, TRIANGLE).unwrap();
        let before = steps(&s);
        let files = picked(&s, id, &file);
        s.hand_plugin_files(&command, files);
        let made = FilterRun::prepare_for(&s, &command, &params).unwrap();
        s.clear_plugin_files();
        let output = made.run().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), serde_json::from_str::<Value>(TRIANGLE).unwrap());
        std::fs::write(&file.0, NOTHING).unwrap();
        made.hand_in(&mut s, output);
        s.execute(&command, &params).unwrap();
        assert_eq!(steps(&s), before + 1, "{command}");
    }
    registry::remove(id);
}

/// The output of a run with files does not apply once the plug-in would be given another active artboard, which changes
/// without an edit. The command is refused and does not read the files again.
#[test]
fn a_run_with_files_is_refused_after_the_active_artboard_changed() {
    let id = "test.engine.files.artboard";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    install_given(&mut s, id, "2", r#""context":["artboards"],"#);
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 100, "height": 100})).unwrap();
    let boards: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    assert_eq!(boards.len(), 2);
    let load = format!("“Reader” › Load: {CHANGED_MEANWHILE}");
    let runs = [("plugin.run".to_string(), json!({"id": id}), CHANGED_MEANWHILE.to_string()), (command_id(id, "load"), json!({}), load)];
    for (command, params, refused) in runs {
        s.doc_mut().unwrap().active_artboard = Some(boards[0]);
        let before = steps(&s);
        let files = picked(&s, id, &file);
        s.hand_plugin_files(&command, files);
        let made = FilterRun::prepare_for(&s, &command, &params).unwrap();
        s.clear_plugin_files();
        let output = made.run().unwrap();
        s.doc_mut().unwrap().active_artboard = Some(boards[1]);
        assert!(made.current(&s), "{command}: no edit was made");
        made.hand_in(&mut s, output);
        assert_eq!(s.execute(&command, &params).unwrap_err().to_string(), refused);
        assert_eq!(steps(&s), before, "{command}");
    }
    registry::remove(id);
}

/// A run that waited for its document to be laid out in the fonts reads the files it was confirmed
/// with, and no other run does.
#[test]
fn a_run_that_waited_for_the_fonts_reads_its_files() {
    let id = "test.engine.files.waiting";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type"})).unwrap();
    for (command, params) in [("plugin.run".to_string(), json!({"id": id})), (command_id(id, "load"), json!({}))] {
        let files = picked(&s, id, &file);
        s.hand_plugin_files(&command, files);
        let mut waiting = WaitingRun::new_for(&s, &command, params.clone()).unwrap();
        s.clear_plugin_files();
        s.doc().unwrap().doc.type_measured.set(u64::MAX);
        assert_eq!(waiting.prepare(&mut s).unwrap(), Ready::Now, "{command}");
        let run = waiting.into_run();
        assert!(run.current(&s), "{command}");
        let output = run.run().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), serde_json::from_str::<Value>(TRIANGLE).unwrap(), "{command}");
        assert!(!draws(&mut s, &command, &params), "{command}: the next run read the files too");
    }
    registry::remove(id);
}

/// Installs filter `id`, which calls `select.all` before it reads its file.
fn install_caller(s: &mut Session, id: &str) {
    let grant = json!(["doc.read", "doc.write", "files.read", "commands"]);
    let manifest = format!(
        r#"{{"id":"{id}","name":"Reader","version":"1","kind":"filter","api":8,"permissions":{grant},"commandAllowlist":["select.all"],"params":{ART},"commands":[{{"id":"load","label":"Load","params":{ART}}}]}}"#
    );
    let call = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let source = tpl::with_field(&tpl::returning_file(&manifest, first, 4096, NOTHING), call).unwrap();
    let data = vectorcraft_format::base64_encode(&wat::parse_str(source).unwrap());
    s.execute("plugin.install", &json!({"dataBase64": data, "grant": grant, "replace": true})).unwrap();
}

/// The run of a filter that calls commands, made away from the session, reads the files it was
/// confirmed with. Its calls and its output are one undo step, and the next run is given no file.
#[test]
fn a_calling_run_made_in_the_background_reads_its_files() {
    let id = "test.engine.files.calling";
    let (mut s, file) = (session(id), Temp::new(id, TRIANGLE));
    install_caller(&mut s, id);
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 20, "height": 20})).unwrap();
    for (command, params) in [("plugin.run".to_string(), json!({"id": id})), (command_id(id, "load"), json!({}))] {
        s.execute("select.none", &json!({})).unwrap();
        let before = steps(&s);
        let files = picked(&s, id, &file);
        s.hand_plugin_files(&command, files);
        let waiting = WaitingRun::new_for(&s, &command, params.clone()).unwrap();
        s.clear_plugin_files();
        let job = waiting.begin_calls(&mut s, &params).unwrap();
        assert!(s.plugin_calls_open(), "{command}: the session does not hold the run");
        let mut called = Vec::new();
        let output = job.run_calling(&mut |call: &str, args: &Value| {
            called.push(call.to_string());
            s.plugin_call(call, args)
        });
        let output = output.unwrap();
        assert_eq!(called, ["select.all"], "{command}");
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), serde_json::from_str::<Value>(TRIANGLE).unwrap(), "{command}");
        s.hand_in_plugin_calls(output);
        s.execute(&command, &params).unwrap();
        assert!(!s.plugin_calls_open(), "{command}");
        assert_eq!(steps(&s), before + 1, "{command}");
        assert!(!draws(&mut s, &command, &params), "{command}: the next run read the files too");
    }
    registry::remove(id);
}
