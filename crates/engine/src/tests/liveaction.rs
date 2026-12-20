//! Live Action (`liveAction.*`): commands are recorded as they run, and the list can be
//! renamed, locked, grouped, limited and played back.

use serde_json::{Value, json};

use crate::*;

fn session_with_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 200, "height": 200 })).unwrap();
    s
}

fn list(s: &mut Session) -> Value {
    s.execute("liveAction.list", &json!({})).unwrap()["liveAction"].clone()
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
    // The Live Action commands themselves are not recorded.
    s.execute("liveAction.list", &json!({})).unwrap();
    assert_eq!(commands(&mut s), recorded);
}

#[test]
fn recording_pauses_stop_new_entries() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    let before = commands(&mut s).len();
    s.execute("liveAction.setRecording", &json!({ "paused": true })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 90, "y": 20, "width": 60, "height": 60 })).unwrap();
    assert_eq!(commands(&mut s).len(), before, "a paused recording adds nothing");
    s.execute("liveAction.setRecording", &json!({ "paused": false })).unwrap();
    // Pause one type: rectangles stop being recorded, other commands still are.
    let rect = entry_id(&mut s, "shape.rectangle");
    s.execute("liveAction.setPauseType", &json!({ "id": rect, "paused": true })).unwrap();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 90, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#00ff00" })).unwrap();
    let recorded = commands(&mut s);
    assert_eq!(recorded.iter().filter(|c| *c == "shape.rectangle").count(), 1, "{recorded:?}");
    assert!(recorded.contains(&"paint.setFill".to_string()), "{recorded:?}");
    s.execute("liveAction.clearPauseTypes", &json!({})).unwrap();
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
    s.execute("liveAction.setLock", &json!({ "id": first, "lock": "full" })).unwrap();
    // A locked entry cannot be deleted; an unlocked one can.
    assert_eq!(s.execute("liveAction.delete", &json!({ "id": first })).unwrap()["deleted"], false);
    s.execute("liveAction.setLimit", &json!({ "limit": 2 })).unwrap();
    assert_eq!(commands(&mut s).len(), 2, "the limit keeps the locked entry and the newest");
    assert_eq!(entry_id(&mut s, "shape.rectangle"), first, "the locked entry survived the limit");
    // Clearing keeps only the fully padlocked entry.
    s.execute("liveAction.rename", &json!({ "id": first, "name": "Kept" })).unwrap();
    s.execute("liveAction.clear", &json!({})).unwrap();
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
    let grouped = s.execute("liveAction.group", &json!({ "id": fill, "target": rect })).unwrap();
    let group = grouped["group"].as_u64().expect("a group was made");
    let steps = s.execute("liveAction.steps", &json!({ "id": group })).unwrap();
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
    s.execute("liveAction.play", &json!({ "id": entry })).unwrap();
    assert_eq!(s.active().unwrap().history.undo.len(), undo_before + 1, "playback is one undo step");
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.active().unwrap().selection.len(), 1, "playing the entry drew the rectangle again");
    // Playing back did not record new entries.
    assert_eq!(commands(&mut s).iter().filter(|c| *c == "shape.rectangle").count(), 1);
}

#[test]
fn padlocked_entries_survive_a_document_round_trip_when_persisting() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    s.execute("liveAction.setLock", &json!({ "id": rect, "lock": "history" })).unwrap();
    // Persist off: the saved form holds nothing.
    let saved = s.active().unwrap().live_action.saved_form();
    assert!(saved.nodes.is_empty());
    s.execute("liveAction.setPersistLocked", &json!({ "persist": true })).unwrap();
    let saved = s.active().unwrap().live_action.saved_form();
    assert_eq!(saved.entry_count(), 1, "only the padlocked entry is saved");
    // Through a document: written into it, read back into a fresh DocState.
    let mut doc = (*s.active().unwrap().doc).clone();
    doc.live_action = saved;
    let text = serde_json::to_string(&doc).unwrap();
    let read: vectorcraft_doc::Document = serde_json::from_str(&text).unwrap();
    let state = DocState::new(read, None);
    assert_eq!(state.live_action.entry_count(), 1);
    assert_eq!(state.live_action.find_entry(rect).map(|e| e.command.as_str()), Some("shape.rectangle"));
}
