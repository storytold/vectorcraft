//! Action Studio (`actionStudio.*`): commands are recorded as they run, and the list can be
//! renamed, locked, grouped, limited and played back.

use serde_json::{Value, json};

use crate::*;

fn session_with_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 200, "height": 200 })).unwrap();
    // Recording starts paused; the tests resume it, as the panel does.
    s.execute("actionStudio.setRecording", &json!({ "paused": false })).unwrap();
    s
}

fn list(s: &mut Session) -> Value {
    s.execute("actionStudio.list", &json!({})).unwrap()["actionStudio"].clone()
}

fn commands(s: &mut Session) -> Vec<String> {
    let live = list(s);
    let mut out = Vec::new();
    for node in live["nodes"].as_array().unwrap() {
        match node["kind"].as_str() {
            Some("entry") => out.push(node["command"].as_str().unwrap().to_string()),
            Some("group") => {
                for child in node["children"].as_array().unwrap() {
                    out.push(child["command"].as_str().unwrap().to_string());
                }
            }
            other => panic!("unknown node kind {other:?}"),
        }
    }
    out
}

fn entry_id(s: &mut Session, command: &str) -> u64 {
    let live = list(s);
    for node in live["nodes"].as_array().unwrap() {
        if node["kind"] == "entry" && node["command"] == command {
            return node["id"].as_u64().unwrap();
        }
        if node["kind"] == "group" {
            for child in node["children"].as_array().unwrap() {
                if child["command"] == command {
                    return child["id"].as_u64().unwrap();
                }
            }
        }
    }
    panic!("no entry for {command} in {live}");
}

#[test]
fn commands_are_recorded_as_they_run() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let recorded = commands(&mut s);
    assert!(recorded.contains(&"shape.rectangle".to_string()), "{recorded:?}");
    assert!(recorded.contains(&"paint.setFill".to_string()), "{recorded:?}");
    // The Action Studio commands themselves are not recorded.
    s.execute("actionStudio.list", &json!({})).unwrap();
    assert_eq!(commands(&mut s), recorded);
}

#[test]
fn recording_pauses_stop_new_entries() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    let before = commands(&mut s).len();
    s.execute("actionStudio.setRecording", &json!({ "paused": true })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 90, "y": 20, "width": 60, "height": 60 })).unwrap();
    assert_eq!(commands(&mut s).len(), before, "a paused recording adds nothing");
    s.execute("actionStudio.setRecording", &json!({ "paused": false })).unwrap();
    // Pause one type: rectangles stop being recorded, other commands still are.
    let rect = entry_id(&mut s, "shape.rectangle");
    s.execute("actionStudio.setPauseType", &json!({ "id": rect, "paused": true })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 90, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#00ff00" })).unwrap();
    let recorded = commands(&mut s);
    assert_eq!(recorded.iter().filter(|c| *c == "shape.rectangle").count(), 1, "{recorded:?}");
    assert!(recorded.contains(&"paint.setFill".to_string()), "{recorded:?}");
    s.execute("actionStudio.clearPauseTypes", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 90, "y": 90, "width": 60, "height": 60 })).unwrap();
    assert_eq!(commands(&mut s).iter().filter(|c| *c == "shape.rectangle").count(), 2);
}

#[test]
fn locks_limit_and_clear_hold_in_the_session() {
    let mut s = session_with_doc();
    for i in 0..4 {
        s.execute("shape.rectangle", &json!({ "x": 20 + i * 10, "y": 20, "width": 30, "height": 30 })).unwrap();
    }
    let first = entry_id(&mut s, "shape.rectangle");
    s.execute("actionStudio.setLock", &json!({ "id": first, "lock": "full" })).unwrap();
    // A locked entry cannot be deleted; an unlocked one can.
    assert_eq!(s.execute("actionStudio.delete", &json!({ "id": first })).unwrap()["deleted"], false);
    s.execute("actionStudio.setLimit", &json!({ "limit": 2 })).unwrap();
    assert_eq!(commands(&mut s).len(), 2, "the limit keeps the locked entry and the newest");
    assert_eq!(entry_id(&mut s, "shape.rectangle"), first, "the locked entry survived the limit");
    // Clearing keeps only the locked entry.
    s.execute("actionStudio.rename", &json!({ "id": first, "name": "Kept" })).unwrap();
    s.execute("actionStudio.clear", &json!({})).unwrap();
    let live = list(&mut s);
    assert_eq!(live["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(live["nodes"][0]["name"], "Kept");
}

#[test]
fn grouping_collects_steps_in_order() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    let fill = entry_id(&mut s, "paint.setFill");
    let grouped = s.execute("actionStudio.group", &json!({ "id": fill, "target": rect })).unwrap();
    let group = grouped["group"].as_u64().expect("a group was made");
    let steps = s.execute("actionStudio.steps", &json!({ "id": group })).unwrap();
    let names: Vec<&str> = steps["steps"].as_array().unwrap().iter().map(|step| step["command"].as_str().unwrap()).collect();
    assert_eq!(names, ["shape.rectangle", "paint.setFill"]);
}

#[test]
fn playing_an_entry_repeats_it_as_one_undo_step() {
    let mut s = session_with_doc();
    let drawn = s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    let rect_id = drawn["id"].as_u64().unwrap();
    s.execute("layer.delete", &json!({ "ids": [rect_id] })).unwrap();
    let undo_before = s.active().unwrap().history.undo.len();
    let entry = entry_id(&mut s, "shape.rectangle");
    s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
    assert_eq!(s.active().unwrap().history.undo.len(), undo_before + 1, "playback is one undo step");
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.active().unwrap().selection.len(), 1, "playing the entry drew the rectangle again");
    // Playing back did not record new entries.
    assert_eq!(commands(&mut s).iter().filter(|c| *c == "shape.rectangle").count(), 1);
}

#[test]
fn a_recorded_batch_entry_plays_its_steps_without_nesting() {
    let mut s = session_with_doc();
    // A preview commit records a `command.batch` entry holding the steps it ran, with the
    // batch's whole-batch options beside them.
    let recorded = json!({
        "label": "Draw, fill and select",
        "fileAccess": false,
        "requireSavePath": true,
        "artboard": 5,
        "commands": [
            {
                "command": "shape.rectangle",
                "params": { "x": 20, "y": 20, "width": 60, "height": 60 },
                "fileAccess": true,
                "standalonePaints": true,
                "restoredSelection": true,
                "keepNewArtPaints": true
            },
            { "command": "paint.setFill", "params": { "color": "#ff0000" } },
            {
                "command": "command.batch",
                "params": {
                    "fileAccess": true,
                    "commands": [{ "command": "shape.rectangle", "params": { "x": 90, "y": 20, "width": 60, "height": 60 } }]
                }
            },
            { "command": "select.allOnArtboard", "params": {} }
        ]
    });
    let batch = s.active_mut().unwrap().action_studio.record("Batch".into(), "command.batch".into(), recorded).unwrap();
    // The exported steps are the batch's own steps.
    let steps = s.execute("actionStudio.steps", &json!({ "id": batch })).unwrap();
    let flat = steps["steps"].as_array().unwrap();
    let names: Vec<&str> = flat.iter().map(|step| step["command"].as_str().unwrap()).collect();
    assert_eq!(names, ["shape.rectangle", "paint.setFill", "shape.rectangle", "select.allOnArtboard"], "{steps}");
    // Restrictions combine as the runner combines them: an outer `fileAccess: false`
    // confines every step, and an outer `requireSavePath: true` requires every step.
    assert!(flat.iter().all(|step| step["fileAccess"] == false), "{steps}");
    assert!(flat.iter().all(|step| step["requireSavePath"] == true), "{steps}");
    // Step execution flags ride along; the recorded artboard resolves into the step's
    // own parameter, clamped to the document.
    assert_eq!(flat[0]["standalonePaints"], true);
    assert_eq!(flat[0]["restoredSelection"], true);
    assert_eq!(flat[0]["keepNewArtPaints"], true);
    let last = s.active().and_then(|d| d.doc.artboards.len().checked_sub(1));
    match last {
        Some(last) => assert_eq!(flat[3]["params"]["artboard"], json!(last.min(5))),
        None => assert!(flat[3]["params"].get("artboard").is_none()),
    }
    assert!(flat[3].get("artboard").is_none(), "the runner reads the batch option, not a step sibling");
    // Playing the entry repeats its steps as one batch, not a batch inside a batch.
    let undo_before = s.active().unwrap().history.undo.len();
    s.execute("actionStudio.play", &json!({ "id": batch })).unwrap();
    assert_eq!(s.active().unwrap().history.undo.len(), undo_before + 1, "playback is one undo step");
    assert_eq!(s.active().unwrap().selection.len(), 2, "playing the batch entry drew both rectangles");
}

#[test]
fn a_pdf_password_is_never_recorded() {
    let mut s = session_with_doc();
    let before = commands(&mut s).len();
    s.record_action_studio("document.exportPdf", &json!({ "security": { "openPassword": "secret", "permissionsPassword": "owner" } }));
    assert_eq!(commands(&mut s).len(), before, "a password-bearing export is not recorded");
    s.record_action_studio("document.exportPdf", &json!({ "security": { "printing": "high" } }));
    assert_eq!(commands(&mut s).len(), before + 1, "an export without passwords is recorded");
    // And so nothing with a password can reach the saved form.
    let rect = entry_id(&mut s, "document.exportPdf");
    s.execute("actionStudio.setLock", &json!({ "id": rect, "lock": "full" })).unwrap();
    s.execute("actionStudio.setPersistLocked", &json!({ "persist": true })).unwrap();
    let saved = serde_json::to_string(&s.active().unwrap().action_studio.saved_form()).unwrap();
    assert!(!saved.contains("secret") && !saved.contains("owner"), "{saved}");
}

#[test]
fn taking_back_a_provisional_entry_and_journaling_the_final_one() {
    let mut s = session_with_doc();
    let at = s.journal.len();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    let before = commands(&mut s).len();
    // The provisional journal entry and its Action Studio entry go together.
    assert!(s.take_back_journaled(at, "shape.rectangle").is_some());
    assert_eq!(commands(&mut s).len(), before - 1, "the provisional Action Studio entry went too");
    // The final accepted command, with its destination, is recorded instead.
    assert!(s.journal_written("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60, "path": "final" })));
    let live = list(&mut s);
    let last = live["nodes"].as_array().unwrap().last().unwrap();
    assert_eq!(last["command"], "shape.rectangle");
    assert_eq!(last["params"]["path"], "final", "playback repeats the final command");
}

#[test]
fn taking_back_a_paused_provisional_keeps_the_older_identical_entry() {
    let mut s = session_with_doc();
    let params = json!({ "x": 20, "y": 20, "width": 60, "height": 60 });
    s.execute("shape.rectangle", &params).unwrap();
    let before = commands(&mut s).len();
    s.execute("actionStudio.setRecording", &json!({ "paused": true })).unwrap();
    let at = s.journal.len();
    s.execute("shape.rectangle", &params).unwrap();
    assert_eq!(commands(&mut s).len(), before, "a paused recording adds nothing");
    assert!(s.take_back_journaled(at, "shape.rectangle").is_some());
    assert_eq!(commands(&mut s).len(), before, "the take-back leaves the older identical entry");
}

#[test]
fn taking_back_a_provisional_entry_restores_the_limit_eviction() {
    let mut s = session_with_doc();
    s.execute("actionStudio.setLimit", &json!({ "limit": 1 })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    assert_eq!(commands(&mut s).len(), 1);
    let at = s.journal.len();
    s.execute("shape.rectangle", &json!({ "x": 90, "y": 20, "width": 60, "height": 60 })).unwrap();
    assert_eq!(commands(&mut s).len(), 1, "the provisional entry evicts the accepted one at the limit");
    assert!(s.take_back_journaled(at, "shape.rectangle").is_some());
    let live = list(&mut s);
    assert_eq!(live["nodes"][0]["params"]["x"], 20, "canceling brings the evicted entry back");
}

#[test]
fn locked_entries_survive_a_document_round_trip_when_persisting() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    s.execute("actionStudio.setLock", &json!({ "id": rect, "lock": "history" })).unwrap();
    // Persist off: the saved form holds nothing.
    let saved = s.active().unwrap().action_studio.saved_form();
    assert!(saved.nodes.is_empty());
    s.execute("actionStudio.setPersistLocked", &json!({ "persist": true })).unwrap();
    let saved = s.active().unwrap().action_studio.saved_form();
    assert_eq!(saved.entry_count(), 1, "only the locked entry is saved");
    // Through a document: written into it, read back into a fresh DocState.
    let mut doc = (*s.active().unwrap().doc).clone();
    doc.action_studio = saved;
    let text = serde_json::to_string(&doc).unwrap();
    let read: vectorcraft_doc::Document = serde_json::from_str(&text).unwrap();
    let state = DocState::new(read, None);
    assert_eq!(state.action_studio.entry_count(), 1);
    assert_eq!(state.action_studio.find_entry(rect).map(|e| e.command.as_str()), Some("shape.rectangle"));
}

#[test]
fn taking_back_two_consecutive_entries_restores_both() {
    let mut s = session_with_doc();
    s.execute("actionStudio.setLimit", &json!({ "limit": 1 })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    let at1 = s.journal.len();
    s.execute("shape.rectangle", &json!({ "x": 40, "y": 10, "width": 20, "height": 20 })).unwrap();
    let at2 = s.journal.len();
    s.execute("edit.undo", &json!({})).unwrap();
    // Undo leaves no entry behind; the second rectangle's entry stays.
    assert_eq!(commands(&mut s), ["shape.rectangle"]);
    assert!(s.take_back_journaled(at2, "edit.undo").is_some());
    assert!(s.take_back_journaled(at1, "shape.rectangle").is_some());
    let live = list(&mut s);
    assert_eq!(live["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(live["nodes"][0]["command"], "shape.rectangle");
    assert_eq!(live["nodes"][0]["params"]["x"], 10);
}

#[test]
fn taking_back_a_paused_provisional_never_touches_another_document() {
    let mut s = session_with_doc();
    let params = json!({ "x": 20, "y": 20, "width": 60, "height": 60 });
    s.execute("shape.rectangle", &params).unwrap();
    let doc_a_count = commands(&mut s).len();
    // Open a second document, pause its recording, run the same command, and take it back.
    s.execute("file.new", &json!({ "width": 200, "height": 200 })).unwrap();
    s.execute("actionStudio.setRecording", &json!({ "paused": true })).unwrap();
    let at = s.journal.len();
    s.execute("shape.rectangle", &params).unwrap();
    assert!(s.take_back_journaled(at, "shape.rectangle").is_some());
    // Switch back to the first document: its entry must still be intact.
    // (`document.activate` itself is journaled and recorded into the newly active document.)
    s.execute("document.activate", &json!({ "index": 0 })).unwrap();
    let doc_a = commands(&mut s);
    assert_eq!(doc_a.iter().filter(|c| *c == "shape.rectangle").count(), 1);
    assert_eq!(doc_a.len(), doc_a_count + 1);
}

#[test]
fn non_boolean_switches_and_out_of_range_counts_are_rejected() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    let fill = entry_id(&mut s, "paint.setFill");
    let group = s.execute("actionStudio.group", &json!({ "id": fill, "target": rect })).unwrap()["group"].as_u64().unwrap();

    for bad in [json!("false"), json!(null), json!(1)] {
        assert!(s.execute("actionStudio.setPauseType", &json!({ "id": rect, "paused": bad })).is_err());
        assert!(s.execute("actionStudio.setCollapsed", &json!({ "id": group, "collapsed": bad })).is_err());
        assert!(s.execute("actionStudio.setRecording", &json!({ "paused": bad })).is_err());
        assert!(s.execute("actionStudio.setPersistLocked", &json!({ "persist": bad })).is_err());
    }
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": vectorcraft_doc::ActionStudio::MAX_LIMIT + 1 })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": u64::MAX })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": -1 })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": 0 })).is_ok());
    assert!(s.execute("actionStudio.move", &json!({ "id": rect, "index": u64::MAX })).is_err());
}

#[test]
fn setting_a_hotkey_clears_the_previous_owner_and_normalizes_on_load() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    let fill = entry_id(&mut s, "paint.setFill");
    s.execute("actionStudio.setHotkey", &json!({ "id": rect, "hotkey": "F5" })).unwrap();
    s.execute("actionStudio.setHotkey", &json!({ "id": fill, "hotkey": "F5" })).unwrap();
    assert_eq!(s.active().unwrap().action_studio.find_entry(rect).unwrap().hotkey, None);
    assert_eq!(s.active().unwrap().action_studio.find_entry(fill).unwrap().hotkey.as_deref(), Some("F5"));

    // Simulate a loaded document with an over-limit value and duplicate hotkeys/ids.
    let mut doc = (*s.active().unwrap().doc).clone();
    doc.action_studio = s.active().unwrap().action_studio.clone();
    doc.action_studio.limit = vectorcraft_doc::ActionStudio::MAX_LIMIT + 99;
    doc.action_studio.next_id = 1;
    let state = DocState::new(doc, None);
    assert_eq!(state.action_studio.limit, vectorcraft_doc::ActionStudio::MAX_LIMIT);
    assert!(state.action_studio.next_id > fill);
}

#[test]
fn played_rotations_use_the_targets_own_pivot() {
    let mut s = session_with_doc();
    // A wide rectangle rotated 90° about a faraway point: the entry keeps that origin.
    s.execute("shape.rectangle", &json!({ "x": 60, "y": 60, "width": 80, "height": 20 })).unwrap();
    s.execute("object.rotate", &json!({ "angle": 90, "origin": [0, 0] })).unwrap();
    let id = entry_id(&mut s, "object.rotate");
    // A second rectangle elsewhere, played on: it must turn about its own center, not [0, 0].
    let second = s.execute("shape.rectangle", &json!({ "x": 140, "y": 140, "width": 40, "height": 10 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    let before = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    s.execute("actionStudio.play", &json!({ "id": id })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    // Turned about its own center: the center stays put, width and height swap.
    assert!(after.center().distance(before.center()) < 1e-6, "{before:?} -> {after:?}");
    assert!((after.width() - before.height()).abs() < 1e-6 && (after.height() - before.width()).abs() < 1e-6, "{before:?} -> {after:?}");
}
