//! Action Studio (`actionStudio.*`): commands are recorded as they run, and the list can be
//! renamed, locked, grouped, limited and played back.

use serde_json::{Value, json};
use vectorcraft_doc::LiveNode;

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

/// An entry can play when its first step can run: with something selected for a step that acts on the selection, always
/// for one that makes its own objects. A group and a recorded batch go by their first step.
#[test]
fn an_entry_says_why_it_cannot_play_now() {
    use crate::cmd::actionstudio::play_off_reason;

    let mut s = session_with_doc();
    let rect = s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap()["id"].as_u64().unwrap();
    s.execute("object.rotate", &json!({ "angle": 30, "ids": [rect] })).unwrap();
    let turned = json!({ "command": "object.rotate", "params": { "angle": 10 } });
    s.execute("command.batch", &json!({ "label": "Turn", "commands": [turned] })).unwrap();
    let ids = ["shape.rectangle", "object.rotate", "command.batch"].map(|command| entry_id(&mut s, command));
    let [draw, turn, batch] = ids;
    assert_eq!(ids.map(|id| play_off_reason(&s, id)), [None, None, None], "the rectangle is selected");

    s.execute(
        "actionStudio.setParams",
        &json!({
            "id": batch,
            "params": { "commands": [{ "command": "command.batch", "params": { "commands": [] } }, turned] }
        }),
    )
    .unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(play_off_reason(&s, draw), None, "drawing needs no selection");
    for id in [turn, batch] {
        let why = play_off_reason(&s, id).expect("nothing is selected to rotate");
        let failed = s.execute("actionStudio.play", &json!({ "id": id })).unwrap_err().to_string();
        assert!(failed.contains(&why), "playing says {failed:?} and the reason is {why:?}");
    }

    let guide = s.execute("guide.add", &json!({ "vertical": true, "pos": 50 })).unwrap()["index"].clone();
    s.execute("guide.select", &json!({ "indexes": [guide] })).unwrap();
    let why = play_off_reason(&s, turn);
    let played = s.execute("actionStudio.play", &json!({ "id": turn }));
    assert_eq!(why.is_some(), played.is_err(), "guide-only selection: {why:?}, {played:?}");
    assert!(played.is_ok(), "the rotation can act on the selected guide: {played:?}");
    s.execute("select.none", &json!({})).unwrap();

    let group = s.execute("actionStudio.group", &json!({ "id": turn, "target": draw })).unwrap()["group"].as_u64().unwrap();
    assert_eq!(play_off_reason(&s, group), None, "the group draws the rectangle it rotates");
    assert_eq!(play_off_reason(&s, 9999), None, "no such entry");
    s.execute("actionStudio.setParams", &json!({ "id": batch, "params": { "commands": [] } })).unwrap();
    let why = play_off_reason(&s, batch).expect("the batch is empty");
    let failed = s.execute("actionStudio.play", &json!({ "id": batch })).unwrap_err().to_string();
    assert!(failed.contains(&why), "playing says {failed:?} and the reason is {why:?}");

    s.execute("object.transform", &json!({ "ids": [rect], "matrix": [2, 0, 0, 2, 0, 0] })).unwrap();
    let scale = entry_id(&mut s, "object.transform");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(play_off_reason(&s, scale), Some(crate::cmd::has_selection(&s).unwrap_err()));
    s.execute("select.set", &json!({ "ids": [rect] })).unwrap();
    assert_eq!(play_off_reason(&s, scale), None);

    s.execute("object.nudge", &json!({ "dx": 1, "dy": 0 })).unwrap();
    let nudge = entry_id(&mut s, "object.nudge");
    s.execute("actionStudio.setParams", &json!({ "id": nudge, "params": { "dx": 1, "dy": 0, "meshPoints": [] } })).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let why = play_off_reason(&s, nudge).expect("nudging still needs a selection");
    let failed = s.execute("actionStudio.play", &json!({ "id": nudge })).unwrap_err().to_string();
    assert!(failed.contains(&why), "playing says {failed:?} and the reason is {why:?}");

    // Playback leaves out the characters the journal recorded, and keeps an object the step names.
    let text = s.execute("text.create", &json!({ "x": 10, "y": 40, "text": "hello" })).unwrap()["id"].as_u64().unwrap();
    for (case, params) in [
        ("recorded characters", json!({ "case": "upper", "selectedText": { "id": text, "start": 0, "end": 2 } })),
        ("a named object", json!({ "case": "lower", "id": text })),
    ] {
        s.execute("actionStudio.clear", &json!({})).unwrap();
        s.execute("type.changeCase", &params).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let change = entry_id(&mut s, "type.changeCase");
        let why = play_off_reason(&s, change);
        let played = s.execute("actionStudio.play", &json!({ "id": change }));
        assert_eq!(why.is_some(), played.is_err(), "{case}: {why:?}, {played:?}");
        assert_eq!(why.is_some(), case == "recorded characters");
    }

    // Playback takes an effect's targets out, and the effect commands themselves are on without a selection.
    s.execute("effect.apply", &json!({ "effect": "stylize.dropShadow", "ids": [text] })).unwrap();
    let effect = entry_id(&mut s, "effect.apply");
    assert!(play_off_reason(&s, effect).is_some());
    s.execute("actionStudio.play", &json!({ "id": effect })).unwrap_err();
    s.execute("select.set", &json!({ "ids": [text] })).unwrap();
    assert_eq!(play_off_reason(&s, effect), None);
    s.execute("actionStudio.play", &json!({ "id": effect })).unwrap();
}

/// An entry recorded without `ids` for a command that is on in every document says that it needs a selection. A selected
/// guide is enough for a transform.
#[test]
fn an_entry_recorded_without_ids_needs_a_selection() {
    use crate::cmd::actionstudio::play_off_reason;

    let mut s = session_with_doc();
    let guide = s.execute("guide.add", &json!({ "vertical": true, "pos": 50 })).unwrap()["index"].clone();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("object.transform", &json!({ "matrix": [2, 0, 0, 2, 0, 0] })).unwrap();
    s.execute("object.setProps", &json!({ "opacity": 50 })).unwrap();
    let entries = ["object.transform", "object.setProps"].map(|command| entry_id(&mut s, command));
    assert_eq!(entries.map(|id| play_off_reason(&s, id)), [None, None], "the rectangle is selected");
    s.execute("select.none", &json!({})).unwrap();
    let why = crate::cmd::has_selection(&s).unwrap_err();
    assert_eq!(entries.map(|id| play_off_reason(&s, id)), [Some(why.clone()), Some(why)]);
    s.execute("guide.select", &json!({ "indexes": [guide] })).unwrap();
    assert_eq!(play_off_reason(&s, entries[0]), None, "a transform moves a selected guide");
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
fn resuming_the_same_type_unticks_every_entry_of_it_and_no_other() {
    let mut s = session_with_doc();
    for x in [20, 90] {
        s.execute("shape.rectangle", &json!({ "x": x, "y": 20, "width": 60, "height": 60 })).unwrap();
    }
    s.execute("paint.setFill", &json!({ "color": "#00ff00" })).unwrap();
    let ticked = |s: &Session| -> Vec<(u64, bool)> {
        let entry = |node: &LiveNode| match node {
            LiveNode::Entry(e) => (e.id, e.pause_type),
            LiveNode::Group(g) => panic!("no group was made: {g:?}"),
        };
        s.active().unwrap().action_studio.nodes.iter().map(entry).collect()
    };
    let ids: Vec<u64> = ticked(&s).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 3);
    for id in &ids {
        s.execute("actionStudio.setPauseType", &json!({ "id": id })).unwrap();
    }
    let all = [(ids[0], true), (ids[1], true), (ids[2], true)];
    for refused in [
        json!({ "id": ids[0], "sameType": true }),
        json!({ "id": ids[0], "paused": true, "sameType": true }),
        json!({ "id": ids[0], "paused": false, "sameType": "yes" }),
        json!({ "id": 9999, "paused": false, "sameType": true }),
    ] {
        assert!(s.execute("actionStudio.setPauseType", &refused).is_err(), "{refused}");
        assert_eq!(ticked(&s), all, "{refused}");
    }
    let reply = s.execute("actionStudio.setPauseType", &json!({ "id": ids[1], "paused": false, "sameType": true })).unwrap();
    assert_eq!(reply, json!({ "id": ids[1], "paused": false }));
    assert_eq!(ticked(&s), [(ids[0], false), (ids[1], false), (ids[2], true)]);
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
fn a_lock_is_set_on_several_items_at_once() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 30, "height": 30 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let ids = [entry_id(&mut s, "shape.rectangle"), entry_id(&mut s, "paint.setFill")];
    for bad in [
        json!({ "items": [] }),
        json!({ "items": 1 }),
        json!({ "items": [ids[0], "x"] }),
        json!({ "items": [ids[0], 999] }),
        json!({ "id": ids[0], "items": ids }),
    ] {
        let mut p = bad.clone();
        p["lock"] = json!("full");
        assert!(s.execute("actionStudio.setLock", &p).is_err(), "{bad}");
    }
    for params in [json!({ "items": ids }), json!({ "items": ids, "lock": "unknown" })] {
        let err = s.execute("actionStudio.setLock", &params).unwrap_err();
        let EngineError::BadParams { cmd, msg } = err else { panic!("unexpected error for {params}: {err}") };
        assert_eq!(cmd, "actionStudio.setLock");
        assert_eq!(msg, "`lock` must be none, history or full");
    }
    let locks = |s: &mut Session| list(s)["nodes"].as_array().unwrap().iter().map(|n| n["lock"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(locks(&mut s), ["none", "none"], "a refused call locks nothing");
    let out = s.execute("actionStudio.setLock", &json!({ "items": ids, "lock": "full" })).unwrap();
    assert_eq!(out, json!({ "items": ids, "lock": "full" }));
    assert_eq!(locks(&mut s), ["full", "full"]);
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
    let batch =
        std::sync::Arc::make_mut(&mut s.active_mut().unwrap().action_studio).record("Batch".into(), "command.batch".into(), recorded).unwrap();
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
    let saved = serde_json::to_string(&list(&mut s)).unwrap();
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
    // An index past every count puts the item last.
    for id in [fill, rect] {
        s.execute("actionStudio.move", &json!({ "id": id, "index": u64::MAX })).unwrap();
        assert_eq!(list(&mut s)["nodes"].as_array().unwrap().last().unwrap()["id"], id);
    }
    let group = s.execute("actionStudio.group", &json!({ "id": fill, "target": rect })).unwrap()["group"].as_u64().unwrap();

    for bad in [json!("false"), json!(null), json!(1)] {
        assert!(s.execute("actionStudio.setPauseType", &json!({ "id": rect, "paused": bad })).is_err());
        assert!(s.execute("actionStudio.setCollapsed", &json!({ "id": group, "collapsed": bad })).is_err());
        assert!(s.execute("actionStudio.setRecording", &json!({ "paused": bad })).is_err());
    }
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": vectorcraft_doc::ActionStudio::MAX_LIMIT + 1 })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": u64::MAX })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": -1 })).is_err());
    assert!(s.execute("actionStudio.setLimit", &json!({ "limit": 0 })).is_ok());
    assert!(s.execute("actionStudio.move", &json!({ "id": rect, "index": u64::MAX })).is_err());
}

#[test]
fn setting_a_hotkey_clears_the_previous_owner_and_rejects_reserved_keys() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    let fill = entry_id(&mut s, "paint.setFill");
    s.execute("actionStudio.setHotkey", &json!({ "id": rect, "hotkey": "F9" })).unwrap();
    s.execute("actionStudio.setHotkey", &json!({ "id": fill, "hotkey": "F9" })).unwrap();
    assert_eq!(s.active().unwrap().action_studio.find_entry(rect).unwrap().hotkey, None);
    assert_eq!(s.active().unwrap().action_studio.find_entry(fill).unwrap().hotkey.as_deref(), Some("F9"));
    for reserved in ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F13", "Ctrl+A"] {
        assert!(s.execute("actionStudio.setHotkey", &json!({ "id": fill, "hotkey": reserved })).is_err(), "{reserved} must be rejected");
    }
}

#[test]
fn played_rotations_use_the_targets_own_pivot() {
    let mut s = session_with_doc();
    // An 80x20 rectangle at (60, 60) rotated 90° about its own center (100, 70):
    // Action Studio omits originRel for centered rotations.
    s.execute("shape.rectangle", &json!({ "x": 60, "y": 60, "width": 80, "height": 20 })).unwrap();
    s.execute("object.rotate", &json!({ "angle": 90, "origin": [100, 70] })).unwrap();
    let id = entry_id(&mut s, "object.rotate");
    // A second rectangle elsewhere, played on: it turns about its own center, not [100, 70].
    let second = s.execute("shape.rectangle", &json!({ "x": 140, "y": 140, "width": 40, "height": 10 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    let before = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    s.execute("actionStudio.play", &json!({ "id": id })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    // Turned about its own center: the center stays put, width and height swap.
    assert!(after.center().distance(before.center()) < 1e-6, "{before:?} -> {after:?}");
    assert!((after.width() - before.height()).abs() < 1e-6 && (after.height() - before.width()).abs() < 1e-6, "{before:?} -> {after:?}");
}

#[test]
fn parameter_settings_commands_stay_out_of_the_list() {
    for id in ["brush.options", "brush.objectOptions", "pattern.options", "symbol.options", "magicWand.options", "webExport.settings"] {
        assert!(Session::action_studio_silent(id), "{id} stays silent");
    }
    // Toggles, selection flutters and keystroke text edits flood the list, so they
    // stay silent too.
    for id in ["paint.toggleActive", "select.toggle", "text.editRange"] {
        assert!(Session::action_studio_silent(id), "{id} stays silent");
    }
    // Anchor picks, Pen add-anchor, Curvature tool, Split Path, and live-shape property edits
    // are not recorded in Action Studio.
    for id in
        ["select.anchors", "select.anchorsMany", "object.setLiveShape", "path.appendAnchor", "path.curvature", "path.curvatureEdit", "path.split"]
    {
        assert!(Session::action_studio_silent(id), "{id} stays silent");
    }
    for id in ["shape.rectangle", "paint.setFill", "object.rotate"] {
        assert!(!Session::action_studio_silent(id), "{id} still records");
    }
}

#[test]
fn setting_entry_params_replays_the_new_params() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60 })).unwrap();
    s.execute("paint.setFill", &json!({ "color": "#ff0000" })).unwrap();
    let fill = entry_id(&mut s, "paint.setFill");
    s.execute("actionStudio.setParams", &json!({ "id": fill, "params": { "color": "#00ff00" } })).unwrap();
    let steps = s.execute("actionStudio.steps", &json!({ "id": fill })).unwrap();
    assert_eq!(steps["steps"][0]["params"], json!({ "color": "#00ff00" }), "playing the entry replays the new params");
    // Unknown ids, missing or non-object params, and locked entries are errors that change nothing.
    assert!(s.execute("actionStudio.setParams", &json!({ "id": 9999, "params": {} })).is_err());
    assert!(s.execute("actionStudio.setParams", &json!({ "id": fill })).is_err());
    assert!(s.execute("actionStudio.setParams", &json!({ "id": fill, "params": 5 })).is_err());
    s.execute("actionStudio.setLock", &json!({ "id": fill, "lock": "full" })).unwrap();
    assert!(s.execute("actionStudio.setParams", &json!({ "id": fill, "params": { "color": "#0000ff" } })).is_err());
    let steps = s.execute("actionStudio.steps", &json!({ "id": fill })).unwrap();
    assert_eq!(steps["steps"][0]["params"], json!({ "color": "#00ff00" }), "a refused edit keeps the old params");
}

#[test]
fn pdf_place_password_is_never_recorded_or_set_via_params() {
    let mut s = session_with_doc();
    let before = commands(&mut s).len();
    assert!(s.record_action_studio("file.place", &json!({ "path": "x.pdf", "password": "secret" })).is_none());
    assert_eq!(commands(&mut s).len(), before);
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    assert!(s.execute("actionStudio.setParams", &json!({ "id": rect, "params": { "password": "secret" } })).is_err());
}

#[test]
fn actions_keep_rotation_origin_while_action_studio_records_relative_pivot() {
    let mut s = session_with_doc();
    // 20x40 rect at (10, 20): center (20, 40), top-left corner (10, 20) -> rel (-0.5, -0.5).
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 20, "height": 40 })).unwrap();
    let start = s.journal.len();
    s.execute("object.rotate", &json!({ "angle": 90, "origin": [10, 20] })).unwrap();
    let recorded = s.journal_for_action(start);
    assert_eq!(recorded.last().and_then(|(_, p)| p.get("origin")), Some(&json!([10, 20])), "ordinary actions keep origin");
    let rot = entry_id(&mut s, "object.rotate");
    let steps = s.execute("actionStudio.steps", &json!({ "id": rot })).unwrap();
    let params = &steps["steps"][0]["params"];
    assert!(params.get("origin").is_none(), "Action Studio drops absolute origin: {params}");
    let rel = params["originRel"].as_array().expect("Action Studio stores originRel");
    assert!((rel[0].as_f64().unwrap() - (-0.5)).abs() < 1e-6 && (rel[1].as_f64().unwrap() - (-0.5)).abs() < 1e-6, "rel={rel:?}");

    // Play the same rotation on a larger 40x80 rect at (100, 50): its top-left corner (100, 50)
    // must stay fixed! Rotating 90° CCW (y-down) about (100, 50) maps (100, 50) -> (100, 50) and
    // (140, 130) -> (180, 10), so new bounds are [100..180, 10..50].
    let second = s.execute("shape.rectangle", &json!({ "x": 100, "y": 50, "width": 40, "height": 80 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": rot })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    assert!((after.x0 - 100.0).abs() < 1e-6 && (after.y1 - 50.0).abs() < 1e-6, "rotated about target's own top-left corner: {after:?}");
    assert!((after.width() - 80.0).abs() < 1e-6 && (after.height() - 40.0).abs() < 1e-6, "{after:?}");
}

#[test]
fn record_on_start_pref_starts_new_documents_recording() {
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 200, "height": 200 })).unwrap();
    assert!(s.active().unwrap().action_studio.recording_paused, "recording starts paused by default");
    s.execute("prefs.set", &json!({ "key": "actionStudioAutoRecord", "value": true })).unwrap();
    s.execute("file.new", &json!({ "width": 200, "height": 200 })).unwrap();
    assert!(!s.active().unwrap().action_studio.recording_paused, "new documents start recording when Record on Start is enabled");
}

#[test]
fn action_studio_playback_is_never_recorded_as_a_new_entry() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    let before = commands(&mut s).len();
    let rect = entry_id(&mut s, "shape.rectangle");
    s.execute("actionStudio.play", &json!({ "id": rect })).unwrap();
    assert_eq!(commands(&mut s).len(), before, "playing an entry does not record the playback");
}

#[test]
fn transform_matrix_rotation_converts_to_relative_rotate() {
    let mut s = session_with_doc();
    // 20x40 rect at (10, 20): center (20, 40), top-left corner (10, 20) -> rel (-0.5, -0.5).
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 20, "height": 40 })).unwrap();
    // 90° CCW (y-down) about (10, 20): exactly what the Rotate tool emits via object.transform.
    let xf = craft_geom::Affine::translate((10.0, 20.0))
        * craft_geom::Affine::rotate(-90.0_f64.to_radians())
        * craft_geom::Affine::translate((-10.0, -20.0));
    let m = xf.as_coeffs();
    s.execute("object.transform", &json!({ "matrix": [m[0], m[1], m[2], m[3], m[4], m[5]] })).unwrap();
    let rot = entry_id(&mut s, "object.rotate");
    let steps = s.execute("actionStudio.steps", &json!({ "id": rot })).unwrap();
    let params = &steps["steps"][0]["params"];
    assert!((params["angle"].as_f64().unwrap() - 90.0).abs() < 1e-6, "{params}");
    let rel = params["originRel"].as_array().expect("originRel recorded from matrix rotation");
    assert!((rel[0].as_f64().unwrap() - (-0.5)).abs() < 1e-6 && (rel[1].as_f64().unwrap() - (-0.5)).abs() < 1e-6, "rel={rel:?}");
    // Play on a larger 40x80 rect at (100, 50): its top-left corner (100, 50) must stay fixed.
    let second = s.execute("shape.rectangle", &json!({ "x": 100, "y": 50, "width": 40, "height": 80 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": rot })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    assert!((after.x0 - 100.0).abs() < 1e-6 && (after.y1 - 50.0).abs() < 1e-6, "rotated about target's own top-left corner: {after:?}");
}

#[test]
fn played_effects_target_selection_and_resolve_relative_origin() {
    let mut s = session_with_doc();
    let first = s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 20, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({ "ids": [first], "effect": "stylize.dropShadow", "params": { "x": 5.0, "y": 5.0 } })).unwrap();
    let fx_id = entry_id(&mut s, "effect.apply");
    let second = s.execute("shape.rectangle", &json!({ "x": 100, "y": 50, "width": 40, "height": 80 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    let before_first = s.doc().unwrap().doc.node(NodeId(first)).unwrap().appearance.effects.len();
    let before_second = s.doc().unwrap().doc.node(NodeId(second)).unwrap().appearance.effects.len();
    s.execute("actionStudio.play", &json!({ "id": fx_id })).unwrap();
    let after_first = s.doc().unwrap().doc.node(NodeId(first)).unwrap().appearance.effects.len();
    let after_second = s.doc().unwrap().doc.node(NodeId(second)).unwrap().appearance.effects.len();
    assert_eq!(after_first, before_first, "playing an effect does not re-apply to the old object id");
    assert_eq!(after_second, before_second + 1, "playing an effect applies to the selected object");

    // Verify SVG filter `params.origin` is converted to `originRel` on record, preserved in
    // `actionStudio.steps`, and resolved at step execution time (reflecting earlier moves).
    s.execute("select.set", &json!({ "ids": [first] })).unwrap();
    let rec = s.record_action_studio("effect.apply", &json!({ "ids": [first], "effect": "svg.filter", "params": { "origin": [10.0, 20.0] } }));
    let svg_entry = rec.unwrap().recorded.id.unwrap();
    let stored = s.active().unwrap().action_studio.find_entry(svg_entry).unwrap().params.clone();
    assert!(stored["params"].get("origin").is_none(), "absolute origin replaced: {stored}");
    let rel = stored["params"]["originRel"].as_array().expect("originRel stored");
    assert!((rel[0].as_f64().unwrap() - (-0.5)).abs() < 1e-6 && (rel[1].as_f64().unwrap() - (-0.5)).abs() < 1e-6);
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    let steps = s.execute("actionStudio.steps", &json!({ "id": svg_entry })).unwrap();
    assert!(steps["steps"][0]["params"]["params"].get("origin").is_none(), "steps leave origin unresolved");
    let step_rel = steps["steps"][0]["params"]["params"]["originRel"].as_array().expect("steps keep originRel");
    assert!((step_rel[0].as_f64().unwrap() - (-0.5)).abs() < 1e-6 && (step_rel[1].as_f64().unwrap() - (-0.5)).abs() < 1e-6);
    let mut resolved_step = steps["steps"][0]["params"].clone();
    s.execute("object.move", &json!({ "ids": [second], "dx": 25.0, "dy": 15.0 })).unwrap();
    crate::cmd::actionstudio::resolve_effect_origin(&s, &mut resolved_step);
    let origin = resolved_step["params"]["origin"].as_array().expect("origin resolved after move");
    assert!((origin[0].as_f64().unwrap() - 125.0).abs() < 1e-6 && (origin[1].as_f64().unwrap() - 65.0).abs() < 1e-6, "origin={origin:?}");
}

#[test]
fn playing_inside_a_batch_is_refused_and_direct_batches_are_recorded() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    let rect = entry_id(&mut s, "shape.rectangle");
    assert!(s.execute("command.batch", &json!({ "commands": [{ "command": "actionStudio.play", "params": { "id": rect } }] })).is_err());
    s.execute("command.batch", &json!({ "commands": [{ "command": "object.rotate", "params": { "angle": 15, "origin": [10, 10] } }] })).unwrap();
    assert!(commands(&mut s).contains(&"command.batch".to_string()));
    let batch_id = entry_id(&mut s, "command.batch");
    let stored = s.active().unwrap().action_studio.find_entry(batch_id).unwrap().params.clone();
    assert!(stored["commands"][0]["params"].get("origin").is_none(), "direct batch drops absolute origin: {stored}");
    assert!(stored["commands"][0]["params"].get("originRel").is_some(), "direct batch keeps originRel: {stored}");
}

/// An action leaves out the paths a drag moved with the selected ones, and their references with them:
/// a reference to an id that is not there stops the playback.
#[test]
fn values_only_a_replay_reads_leave_a_step_with_their_references() {
    let mut step = json!({ "dx": 5, "dy": 0, "ids": [1], "with": [{ "id": 2, "anchors": [[0, 0]] }],
        "pickedArt": { "/ids/0": "a:0/2", "/with/0/id": "a:1/2" } });
    crate::command_sets::strip_replay_only("path.moveAnchors", &mut step);
    assert_eq!(step, json!({ "dx": 5, "dy": 0, "ids": [1], "pickedArt": { "/ids/0": "a:0/2" } }));
}

/// A played move acts on the selection, without the ids it was recorded with or their references.
#[test]
fn a_batch_with_references_to_new_art_plays_back_on_the_selection() {
    let mut s = session_with_doc();
    let rectangle = json!({ "x": 10, "y": 10, "width": 20, "height": 20, "madeArt": ["rect"] });
    let moved = json!({ "ids": [0], "dx": 40, "dy": 0, "pickedArt": { "/ids/0": "rect:0/1" } });
    let steps = json!([{ "command": "shape.rectangle", "params": rectangle }, { "command": "object.move", "params": moved }]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    let batch_id = entry_id(&mut s, "command.batch");
    s.execute("actionStudio.play", &json!({ "id": batch_id })).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].clone();
    let lefts: Vec<f64> = layer.children().unwrap().iter().map(|node| node.geometric_bounds().unwrap().x0).collect();
    assert_eq!(lefts, [50.0, 50.0]);
}

/// A played fill of mesh points on art whose step ran fills those points of the new mesh. When that step did not run, it
/// fills the selected mesh, whose points keep their colors.
#[test]
fn a_played_fill_of_mesh_points_does_without_art_that_was_not_made() {
    let rectangle =
        |mark: &str| json!({ "command": "shape.rectangle", "params": { "x": 10, "y": 10, "width": 20, "height": 20, "madeArt": [mark] } });
    let mesh = json!({ "command": "object.mesh.create", "params": { "rows": 1, "cols": 1 } });
    let points = json!([{ "id": 0, "points": [1] }]);
    let fill = json!({ "command": "paint.setFill",
        "params": { "color": "#0000ff", "meshPoints": points, "pickedArt": { "/meshPoints/0/id": "rect:0/1" } } });
    for (mark, colored, mesh_filled) in [("rect", vec![1], false), ("other", vec![], true)] {
        // A fill also sets the color of new art, so each batch has a session of its own.
        let mut s = session_with_doc();
        s.replay("command.batch", &json!({ "commands": [rectangle(mark), mesh, fill] })).unwrap();
        let st = s.active().unwrap();
        let node = st.doc.node(st.selection.objects[0]).unwrap();
        let NodeKind::Mesh(m) = &node.kind else { panic!("not a mesh") };
        assert_eq!(m.points.len(), 4);
        let blue: Vec<usize> = m.points.iter().enumerate().filter(|(_, p)| p.color.to_hex() == "#0000ff").map(|(i, _)| i).collect();
        assert_eq!(blue, colored, "{mark}");
        let fill = node.appearance.fill_paint().color().map(|c| c.to_hex());
        assert_eq!(fill.as_deref() == Some("#0000ff"), mesh_filled, "{mark}: {fill:?}");
    }
}

#[test]
fn committed_preview_batch_with_single_rotation_records_origin_rel() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 40, "height": 20 })).unwrap();
    s.begin_interaction("Rotate").unwrap();
    s.preview("command.batch", &json!({ "commands": [{ "command": "object.rotate", "params": { "angle": 30, "origin": [20, 20] } }] })).unwrap();
    s.commit_interaction().unwrap();
    let batch_id = entry_id(&mut s, "command.batch");
    let stored = s.active().unwrap().action_studio.find_entry(batch_id).unwrap().params.clone();
    assert!(stored["commands"][0]["params"].get("origin").is_none(), "preview batch drops absolute origin: {stored}");
    assert!(stored["commands"][0]["params"].get("originRel").is_some(), "preview batch keeps originRel: {stored}");
}

#[test]
fn effect_apply_with_string_id_plays_back_without_dropping_effect_id() {
    let mut s = session_with_doc();
    let first = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 40, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    let rec = s.record_action_studio("effect.apply", &json!({ "id": "stylize.dropShadow", "ids": [first], "params": { "x": 4.0, "y": 4.0 } }));
    let fx_id = rec.unwrap().recorded.id.unwrap();
    let steps = s.execute("actionStudio.steps", &json!({ "id": fx_id })).unwrap();
    assert_eq!(steps["steps"][0]["params"]["id"], "stylize.dropShadow", "string effect id is kept: {steps}");
    assert!(steps["steps"][0]["params"].get("ids").is_none(), "target ids are stripped: {steps}");
    let second = s.execute("shape.rectangle", &json!({ "x": 100, "y": 10, "width": 40, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    let before = s.doc().unwrap().doc.node(NodeId(second)).unwrap().appearance.effects.len();
    s.execute("actionStudio.play", &json!({ "id": fx_id })).unwrap();
    let after = s.doc().unwrap().doc.node(NodeId(second)).unwrap().appearance.effects.len();
    assert_eq!(after, before + 1, "playing effect.apply with string id succeeds");
}

#[test]
fn revert_preserves_recording_paused_and_limit() {
    let mut s = session_with_doc();
    s.execute("actionStudio.setLimit", &json!({ "limit": 42 })).unwrap();
    s.execute("actionStudio.setRecording", &json!({ "paused": false })).unwrap();
    let doc = (*s.active().unwrap().doc).clone();
    let idx = s.active_index().unwrap();
    s.replace_document(idx, doc);
    assert_eq!(s.active().unwrap().action_studio.limit, 42);
    assert!(!s.active().unwrap().action_studio.recording_paused);
}

#[test]
fn undo_scope_coalesces_repeated_set_props_and_restores_evicted_entries() {
    let mut s = session_with_doc();
    let r = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [r] })).unwrap();
    s.execute("actionStudio.setLimit", &json!({ "limit": 3 })).unwrap();
    s.execute("object.setProps", &json!({ "opacity": 90.0 })).unwrap();
    s.execute("object.setProps", &json!({ "opacity": 80.0 })).unwrap();
    let before = commands(&mut s);
    assert_eq!(before.len(), 3, "at limit: rect + 2 setProps");

    let scope = s.begin_undo_scope().unwrap();
    for step in [70.0, 60.0, 50.0, 40.0, 30.0] {
        s.execute("object.setProps", &json!({ "opacity": step })).unwrap();
    }
    s.end_undo_scope(scope, false);

    let after = commands(&mut s);
    assert_eq!(after.len(), 3, "drag leaves one new entry instead of five: {after:?}");
    let last_id = s.active().unwrap().action_studio.nodes.last().unwrap().id();
    let last = s.active().unwrap().action_studio.find_entry(last_id).unwrap();
    assert_eq!(last.command, "object.setProps");
    assert_eq!(last.params["opacity"].as_f64(), Some(30.0), "keeps final dragged value");
    assert_eq!(after[0], "object.setProps", "only one older entry evicted, not five");
}

#[test]
fn canceling_undo_group_restores_action_studio_list() {
    let mut s = session_with_doc();
    let r = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [r] })).unwrap();
    let before = s.active().unwrap().action_studio.clone();

    s.execute("edit.undoGroup.begin", &json!({ "label": "Canceled" })).unwrap();
    s.execute("object.setProps", &json!({ "opacity": 50.0 })).unwrap();
    s.execute("object.move", &json!({ "dx": 10, "dy": 0 })).unwrap();
    s.execute("edit.undoGroup.end", &json!({ "cancel": true })).unwrap();

    assert_eq!(s.active().unwrap().action_studio.nodes, before.nodes, "canceling undo group restores Action Studio list");
}

/// Canceling a group takes back every entry it recorded, also when it ran more commands than the
/// journal keeps take-back info for outside a group.
#[test]
fn canceling_a_long_undo_group_restores_the_action_studio_list() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    s.execute("actionStudio.setLimit", &json!({ "limit": 20 })).unwrap();
    let before = s.active().unwrap().action_studio.clone();

    s.execute("edit.undoGroup.begin", &json!({ "label": "Canceled" })).unwrap();
    for _ in 0..journal::Journal::MIN_ENTRIES + 10 {
        s.execute("object.move", &json!({ "dx": 1, "dy": 0 })).unwrap();
    }
    assert_eq!(commands(&mut s), vec!["object.move"; 20], "the moves took the place of the rectangle");
    s.execute("edit.undoGroup.end", &json!({ "cancel": true })).unwrap();

    assert_eq!(s.active().unwrap().action_studio.nodes, before.nodes);
}

/// Once its group is closed, an old entry gives up its take-back info with the next command.
#[test]
fn a_closed_undo_group_lets_go_of_old_take_back_info() {
    let mut s = session_with_doc();
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    let first = s.journal.len();
    for _ in 0..journal::Journal::MIN_ENTRIES + 10 {
        s.execute("object.move", &json!({ "dx": 1, "dy": 0 })).unwrap();
    }
    assert!(s.journal.take_live(first).is_some_and(|live| live.recorded.id.is_some()), "the open group can cancel its first entry");
    s.end_undo_scope(scope, false);
    s.execute("object.move", &json!({ "dx": 1, "dy": 0 })).unwrap();
    assert_eq!(s.journal.take_live(first + 1), None);
    assert!(s.journal.take_live(s.journal.len() - 1).is_some_and(|live| live.recorded.id.is_some()), "the newest entry keeps its own");
}

/// Adds a 40 pt square at `(x, y)` with an SVG filter on it, and leaves it selected.
fn filtered_square(s: &mut Session, x: f64, y: f64) -> NodeId {
    let xml = r##"<filter id="Red"><feFlood flood-color="#ff0000"/></filter>"##;
    let id = s.execute("shape.rectangle", &json!({ "x": x, "y": y, "width": 40, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({ "ids": [id], "effect": "svg.filter", "item": null, "params": { "xml": xml } })).unwrap();
    s.execute("select.set", &json!({ "ids": [id] })).unwrap();
    NodeId(id)
}

/// The origin of the SVG filter on `id`.
fn filter_origin(s: &Session, id: NodeId) -> [f64; 2] {
    let origin = &s.doc().unwrap().doc.node(id).unwrap().appearance.effects[0].params["origin"];
    [origin[0].as_f64().unwrap(), origin[1].as_f64().unwrap()]
}

/// An edit of an SVG filter's origin plays back at the same place of the selected object, whether the
/// command ran alone, in a batch or in a preview.
#[test]
fn an_edited_svg_filter_origin_plays_back_on_the_selection() {
    let edit = json!({ "index": 0, "item": null, "params": { "origin": [15.0, 30.0] } });
    let batch = json!({ "commands": [{ "command": "effect.setParams", "params": edit.clone() }] });
    for (way, command) in [("alone", "effect.setParams"), ("batch", "command.batch"), ("preview", "command.batch")] {
        let mut s = session_with_doc();
        let first = filtered_square(&mut s, 10.0, 20.0);
        match way {
            "alone" => {
                s.execute(command, &edit).unwrap();
            }
            "batch" => {
                s.execute(command, &batch).unwrap();
            }
            _ => {
                s.begin_interaction("Effect Options").unwrap();
                s.preview(command, &batch).unwrap();
                s.commit_interaction().unwrap();
            }
        }
        assert_eq!(filter_origin(&s, first), [15.0, 30.0], "{way}");
        let entry = entry_id(&mut s, command);
        let second = filtered_square(&mut s, 110.0, 70.0);
        s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
        let [x, y] = filter_origin(&s, second);
        assert!((x - 115.0).abs() < 1e-6 && (y - 80.0).abs() < 1e-6, "{way}: 5 pt and 10 pt from the corner, not [{x}, {y}]");
        assert_eq!(filter_origin(&s, first), [15.0, 30.0], "{way}: the recorded object is left as it is");
    }
}

/// A previewed or executed batch that moves a filter's origin and then selects other art records the origin
/// for the object that had the filter.
#[test]
fn a_batch_that_selects_other_art_records_the_origin_of_the_first_selection() {
    for previewed in [false, true] {
        let mut s = session_with_doc();
        let other = filtered_square(&mut s, 200.0, 150.0);
        filtered_square(&mut s, 10.0, 20.0);
        let edit = json!({ "command": "effect.setParams", "params": { "index": 0, "item": null, "params": { "origin": [15.0, 30.0] } } });
        let batch = json!({ "commands": [edit, { "command": "select.set", "params": { "ids": [other.0] } }] });
        if previewed {
            s.begin_interaction("Effect Options").unwrap();
            s.preview("command.batch", &batch).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.execute("command.batch", &batch).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [other], "previewed: {previewed}");
        let live = list(&mut s);
        let recorded = live["nodes"].as_array().unwrap().last().unwrap();
        let params = &recorded["params"]["commands"][0]["params"]["params"];
        // 5 pt and 10 pt from the corner of a square of 40 pt.
        assert_eq!(params, &json!({ "originRel": [-0.375, -0.25, 0.0, 0.0] }), "previewed: {previewed}");
    }
}

/// What a batch previewed on one object noted of a filter's origin is not used for a later edit of another
/// object with the same params, whether that preview was canceled or committed.
#[test]
fn a_filter_origin_is_not_recorded_from_an_earlier_preview() {
    let edit = json!({ "index": 0, "item": null, "params": { "origin": [15.0, 30.0] } });
    let batch = json!({ "commands": [{ "command": "effect.setParams", "params": edit.clone() }] });
    for earlier in ["none", "canceled", "committed"] {
        for previewed in [false, true] {
            let mut s = session_with_doc();
            let second = filtered_square(&mut s, 110.0, 70.0);
            filtered_square(&mut s, 10.0, 20.0);
            if earlier != "none" {
                s.begin_interaction("Effect Options").unwrap();
                s.preview("command.batch", &batch).unwrap();
                if earlier == "canceled" {
                    s.cancel_interaction().unwrap();
                } else {
                    s.commit_interaction().unwrap();
                }
            }
            s.execute("select.set", &json!({ "ids": [second.0] })).unwrap();
            s.begin_interaction("Effect Options").unwrap();
            if previewed {
                s.preview("effect.setParams", &edit).unwrap();
            } else {
                s.execute("effect.setParams", &edit).unwrap();
            }
            s.execute("effect.duplicate", &json!({ "index": 0, "item": null })).unwrap();
            s.commit_interaction().unwrap();
            let live = list(&mut s);
            let recorded = live["nodes"].as_array().unwrap().last().unwrap();
            let edited = &recorded["params"]["commands"][0];
            assert_eq!(edited["command"], "effect.setParams", "{earlier}, previewed: {previewed}");
            // 95 pt left of the corner of a square of 40 pt, and 40 pt above it.
            assert_eq!(edited["params"]["params"], json!({ "originRel": [-2.875, -1.5, 0.0, 0.0] }), "{earlier}, previewed: {previewed}");
        }
    }
}

/// The origin of a filter on a horizontal line, whose box has no height, keeps its distance from the
/// line, and Use Preview Bounds does not change where the origin plays back.
#[test]
fn an_svg_filter_origin_off_a_line_plays_back_at_the_same_distance() {
    for preview_bounds in [false, true] {
        let mut s = session_with_doc();
        s.prefs.use_preview_bounds = preview_bounds;
        let xml = r##"<filter id="Red"><feFlood flood-color="#ff0000"/></filter>"##;
        let mut line = |x: f64, y: f64| {
            let id = s.execute("shape.line", &json!({ "x1": x, "y1": y, "x2": x + 40.0, "y2": y })).unwrap()["id"].as_u64().unwrap();
            s.execute("effect.apply", &json!({ "ids": [id], "effect": "svg.filter", "item": null, "params": { "xml": xml } })).unwrap();
            NodeId(id)
        };
        let (first, second) = (line(10.0, 50.0), line(110.0, 90.0));
        let edit = json!({ "ids": [first.0], "index": 0, "item": null, "params": { "origin": [15.0, 30.0] } });
        s.execute("effect.setParams", &edit).unwrap();
        let entry = entry_id(&mut s, "effect.setParams");
        s.execute("select.set", &json!({ "ids": [second.0] })).unwrap();
        s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
        let [x, y] = filter_origin(&s, second);
        assert!((x - 115.0).abs() < 1e-6 && (y - 70.0).abs() < 1e-6, "20 pt above the line, not [{x}, {y}] ({preview_bounds})");
    }
}

/// How far each edge of the bounds of `second` (left, top, right, bottom) is from that of `first`, to a
/// millionth of a point.
fn edges_apart(s: &Session, first: NodeId, second: NodeId) -> [f64; 4] {
    let doc = &s.doc().unwrap().doc;
    let [a, b] = [first, second].map(|id| doc.bounds_of(&[id], false).unwrap());
    [b.x0 - a.x0, b.y0 - a.y0, b.x1 - a.x1, b.y1 - a.y1].map(|apart| (apart * 1e6).round() / 1e6)
}

/// A transform of a horizontal line about a point above it plays back about the point at the same
/// distance above another line, also with Use Preview Bounds on and another stroke weight.
#[test]
fn a_transform_about_a_point_beside_a_line_plays_back_at_the_same_distance() {
    let turned = (craft_geom::Affine::translate((30.0, 30.0)) * craft_geom::rotate_deg(-90.0) * craft_geom::Affine::translate((-30.0, -30.0)))
        .as_coeffs()
        .to_vec();
    let transforms = [
        ("object.rotate", json!({ "angle": 90, "origin": [30, 30] }), "object.rotate"),
        ("object.scale", json!({ "sx": 100, "sy": 200, "origin": [30, 30] }), "object.scale"),
        ("object.reflect", json!({ "axis": "horizontal", "origin": [30, 30] }), "object.reflect"),
        ("object.shear", json!({ "angle": 45, "axis": "horizontal", "origin": [30, 30] }), "object.shear"),
        ("object.transform", json!({ "matrix": turned }), "object.rotate"),
        ("object.transform", json!({ "matrix": [1, 0, 0, 2, 0, -30] }), "object.transform"),
    ];
    for preview_bounds in [false, true] {
        for (command, params, recorded) in &transforms {
            let mut s = session_with_doc();
            s.prefs.use_preview_bounds = preview_bounds;
            let line = |s: &mut Session, x: f64, y: f64| {
                let id = s.execute("shape.line", &json!({ "x1": x, "y1": y, "x2": x + 40.0, "y2": y })).unwrap()["id"].as_u64().unwrap();
                s.execute("select.set", &json!({ "ids": [id] })).unwrap();
                NodeId(id)
            };
            let first = line(&mut s, 10.0, 50.0);
            s.execute(command, params).unwrap();
            let entry = entry_id(&mut s, recorded);
            let second = line(&mut s, 110.0, 90.0);
            s.execute("stroke.set", &json!({ "weight": 6 })).unwrap();
            s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
            assert_eq!(edges_apart(&s, first, second), [100.0, 40.0, 100.0, 40.0], "{command} {params} ({preview_bounds})");
        }
    }
}

/// A scale about a horizontal line itself plays back about the other line with Use Preview Bounds on, also
/// when an effect draws the lines elsewhere.
#[test]
fn a_transform_about_a_line_drawn_elsewhere_plays_back_about_the_line() {
    let mut s = session_with_doc();
    s.prefs.use_preview_bounds = true;
    let line = |s: &mut Session, x: f64, y: f64| {
        let id = s.execute("shape.line", &json!({ "x1": x, "y1": y, "x2": x + 40.0, "y2": y })).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({ "ids": [id] })).unwrap();
        s.execute("effect.apply", &json!({ "effect": "distort.transform", "item": null, "params": { "moveV": 100 } })).unwrap();
        NodeId(id)
    };
    let first = line(&mut s, 10.0, 50.0);
    s.execute("object.transform", &json!({ "matrix": [2, 0, 0, 2, -30, -50] })).unwrap();
    let entry = entry_id(&mut s, "object.transform");
    let second = line(&mut s, 110.0, 90.0);
    s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
    assert_eq!(edges_apart(&s, first, second), [100.0, 40.0, 100.0, 40.0]);
}

/// Runs the two `steps` as one entry: a direct batch, a committed preview of a batch, or a preview of the
/// first step with the second one run inside it. Recording is on when a preview is committed.
fn run_as_one_entry(s: &mut Session, way: &str, steps: &[Value; 2]) {
    if way == "batch" {
        s.execute("command.batch", &json!({ "commands": steps })).unwrap();
        return;
    }
    s.begin_interaction("Edit").unwrap();
    if way == "preview" {
        s.preview("command.batch", &json!({ "commands": steps })).unwrap();
    } else {
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        s.preview(steps[0]["command"].as_str().unwrap(), &steps[0]["params"]).unwrap();
        s.execute(steps[1]["command"].as_str().unwrap(), &steps[1]["params"]).unwrap();
    }
    s.execute("actionStudio.setRecording", &json!({ "paused": false })).unwrap();
    s.commit_interaction().unwrap();
}

/// A filter origin set in one entry with a move plays back at the same place of the selected object,
/// whichever comes first.
#[test]
fn a_filter_origin_set_beside_a_move_plays_back_on_the_selection() {
    let moved = json!({ "command": "object.move", "params": { "dx": 20, "dy": 5 } });
    let edited = json!({ "command": "effect.setParams", "params": { "index": 0, "item": null, "params": { "origin": [35.0, 40.0] } } });
    for way in ["batch", "preview", "command in a preview"] {
        for steps in [[moved.clone(), edited.clone()], [edited.clone(), moved.clone()]] {
            let mut s = session_with_doc();
            let first = filtered_square(&mut s, 10.0, 20.0);
            run_as_one_entry(&mut s, way, &steps);
            let [x, y] = filter_origin(&s, first);
            let entry = entry_id(&mut s, "command.batch");
            let second = filtered_square(&mut s, 110.0, 70.0);
            s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
            let [played_x, played_y] = filter_origin(&s, second);
            let off = (played_x - x - 100.0).abs().max((played_y - y - 50.0).abs());
            assert!(off < 1e-6, "{way}, {} first: [{played_x}, {played_y}] from [{x}, {y}]", steps[0]["command"]);
            assert_eq!(edges_apart(&s, first, second), [100.0, 50.0, 100.0, 50.0], "{way}");
        }
    }
}

/// Two transforms in one entry each play back about their own corner of the selected object, also when
/// recording was paused while they were previewed.
#[test]
fn two_transforms_in_one_entry_each_keep_their_pivot() {
    let steps = [
        json!({ "command": "object.scale", "params": { "sx": 200, "sy": 100, "origin": [10, 20] } }),
        json!({ "command": "object.rotate", "params": { "angle": 90, "origin": [50, 60] } }),
    ];
    for (way, paused) in [("batch", false), ("preview", false), ("command in a preview", false), ("preview", true), ("command in a preview", true)] {
        let mut s = session_with_doc();
        let square = |s: &mut Session, x: f64, y: f64| {
            let id = s.execute("shape.rectangle", &json!({ "x": x, "y": y, "width": 20, "height": 40 })).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({ "ids": [id] })).unwrap();
            NodeId(id)
        };
        let first = square(&mut s, 10.0, 20.0);
        s.execute("actionStudio.setRecording", &json!({ "paused": paused })).unwrap();
        run_as_one_entry(&mut s, way, &steps);
        let entry = entry_id(&mut s, "command.batch");
        let second = square(&mut s, 110.0, 70.0);
        s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
        assert_eq!(edges_apart(&s, first, second), [100.0, 50.0, 100.0, 50.0], "{way}, paused: {paused}");
    }
}

/// Transforms that run beside a preview of character settings for new type keep their pivots when the
/// settings are taken back, which leaves the transforms alone in the entry.
#[test]
fn transforms_beside_a_preview_that_is_taken_back_keep_their_pivots() {
    let mut s = session_with_doc();
    let square = |s: &mut Session, x: f64, y: f64| {
        let id = s.execute("shape.rectangle", &json!({ "x": x, "y": y, "width": 20, "height": 40 })).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({ "ids": [id] })).unwrap();
        NodeId(id)
    };
    let first = square(&mut s, 10.0, 20.0);
    let start = crate::interaction::NewTypeStart::of(s.doc().unwrap(), None);
    s.begin_interaction("Edit").unwrap();
    s.preview("text.newTypeStyle", &json!({ "tracking": 50 })).unwrap();
    s.execute("object.scale", &json!({ "sx": 200, "sy": 100, "origin": [10, 20] })).unwrap();
    s.execute("object.rotate", &json!({ "angle": 90, "origin": [50, 60] })).unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().cancel_new_type(&start);
    s.commit_interaction().unwrap();
    let entry = entry_id(&mut s, "command.batch");
    let second = square(&mut s, 110.0, 70.0);
    s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
    assert_eq!(edges_apart(&s, first, second), [100.0, 50.0, 100.0, 50.0]);
}

/// An origin that an earlier version saved in two numbers is relative to the box with the stroke while Use Preview
/// Bounds is on, as it was there. A new one has four numbers, relative to the path alone.
#[test]
fn a_saved_svg_filter_origin_of_two_numbers_keeps_its_box() {
    let recorded = json!([-0.5, -0.5, 0.0, 0.0]);
    for (preview_bounds, saved, expected) in [
        (false, json!([-0.5, -0.5]), [10.0, 20.0]),
        (true, json!([-0.5, -0.5]), [5.0, 15.0]),
        (false, recorded.clone(), [10.0, 20.0]),
        (true, recorded.clone(), [10.0, 20.0]),
    ] {
        let mut s = session_with_doc();
        s.prefs.use_preview_bounds = preview_bounds;
        s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 40, "height": 40 })).unwrap();
        s.execute("paint.setStroke", &json!({ "color": "#000000" })).unwrap();
        s.execute("stroke.set", &json!({ "weight": 10 })).unwrap();
        let mut step = json!({ "effect": "svg.filter", "params": { "originRel": saved } });
        crate::cmd::actionstudio::resolve_effect_origin(&s, &mut step);
        let origin = step["params"]["origin"].as_array().unwrap();
        let [x, y] = [0, 1].map(|i| origin[i].as_f64().unwrap());
        let near = (x - expected[0]).abs() < 1e-6 && (y - expected[1]).abs() < 1e-6;
        assert!(near, "{saved} with Use Preview Bounds {preview_bounds}: [{x}, {y}]");
        let given = json!({ "params": { "origin": [10.0, 20.0] } });
        let place = crate::cmd::actionstudio::take_origin(&mut s, "effect.setParams", &given);
        let (_, new) = crate::cmd::actionstudio::recorded_step("effect.setParams", &given, place);
        assert_eq!(new["params"], json!({ "originRel": recorded }), "Use Preview Bounds {preview_bounds}");
    }
}

/// Two edits in one undo step that set different parameters of an effect both stay in the list, and a
/// later value of the same parameter takes the place of the earlier one.
#[test]
fn undo_scope_keeps_edits_to_different_effect_parameters() {
    let mut s = session_with_doc();
    filtered_square(&mut s, 10.0, 20.0);
    let before = commands(&mut s).len();
    let scope = s.begin_undo_scope().unwrap();
    for params in [json!({ "scale": 2.0 }), json!({ "origin": [15.0, 30.0] }), json!({ "origin": [20.0, 40.0] })] {
        s.execute("effect.setParams", &json!({ "index": 0, "item": null, "params": params })).unwrap();
    }
    s.end_undo_scope(scope, false);
    assert_eq!(commands(&mut s)[before..], ["effect.setParams", "effect.setParams"]);

    let entries: Vec<_> = s.active().unwrap().action_studio.nodes[before..].iter().map(LiveNode::id).collect();
    let second = filtered_square(&mut s, 110.0, 70.0);
    for id in entries {
        s.execute("actionStudio.play", &json!({ "id": id })).unwrap();
    }
    let params = &s.doc().unwrap().doc.node(second).unwrap().appearance.effects[0].params;
    assert_eq!(params["scale"], json!(2.0));
    let [x, y] = filter_origin(&s, second);
    assert!((x - 120.0).abs() < 1e-6 && (y - 90.0).abs() < 1e-6, "the last origin, not [{x}, {y}]");
}

#[test]
fn played_corner_scale_keeps_second_objects_fixed_corner_in_place() {
    let mut s = session_with_doc();
    // 20x40 rect at (10, 20): top-left corner (10, 20) -> originRel (-0.5, -0.5).
    s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 20, "height": 40 })).unwrap();
    s.execute("object.scale", &json!({ "sx": 200, "sy": 200, "origin": [10, 20] })).unwrap();
    let scale_id = entry_id(&mut s, "object.scale");
    let steps = s.execute("actionStudio.steps", &json!({ "id": scale_id })).unwrap();
    assert!(steps["steps"][0]["params"].get("origin").is_none(), "absolute origin removed: {steps}");
    assert!(steps["steps"][0]["params"].get("originRel").is_some(), "originRel stored: {steps}");

    // Play on a 40x80 rect at (500, 500): its top-left corner (500, 500) must stay fixed!
    let second = s.execute("shape.rectangle", &json!({ "x": 500, "y": 500, "width": 40, "height": 80 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": scale_id })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    assert!((after.x0 - 500.0).abs() < 1e-6 && (after.y0 - 500.0).abs() < 1e-6, "fixed corner stayed at (500, 500): {after:?}");
    assert!((after.width() - 80.0).abs() < 1e-6 && (after.height() - 160.0).abs() < 1e-6, "{after:?}");

    // Also test a matrix-based corner scale via object.transform.
    let third = s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 20, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [third] })).unwrap();
    let xf =
        craft_geom::Affine::translate((10.0, 20.0)) * craft_geom::Affine::scale_non_uniform(2.0, 1.5) * craft_geom::Affine::translate((-10.0, -20.0));
    let m = xf.as_coeffs();
    s.execute("object.transform", &json!({ "matrix": [m[0], m[1], m[2], m[3], m[4], m[5]] })).unwrap();
    let xf_id = entry_id(&mut s, "object.transform");
    let fourth = s.execute("shape.rectangle", &json!({ "x": 500, "y": 500, "width": 40, "height": 80 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [fourth] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": xf_id })).unwrap();
    let after4 = s.doc().unwrap().doc.bounds_of(&[NodeId(fourth)], false).unwrap();
    assert!((after4.x0 - 500.0).abs() < 1e-6 && (after4.y0 - 500.0).abs() < 1e-6, "matrix scale fixed corner stayed at (500, 500): {after4:?}");
    assert!((after4.width() - 80.0).abs() < 1e-6 && (after4.height() - 120.0).abs() < 1e-6, "{after4:?}");
}

/// Drawings lose the `select: false` they run with while Select Newly Drawn Objects is off, and a
/// batch loses the steps that select the prior art again. Other params and commands stay.
#[test]
fn drawings_are_recorded_selecting_their_art() {
    let rect = |select: Value| json!({ "command": "shape.rectangle", "params": { "x": 1, "select": select } });
    let drawn = json!({ "command": "shape.rectangle", "params": { "x": 1 } });
    let pick = json!({ "command": "select.set", "params": { "ids": [7] } });
    let restored = json!({ "command": "select.set", "params": { "ids": [7] }, "restoredSelection": true });
    let mut own = rect(json!(false));
    own["standalonePaints"] = json!(true);
    for (command, params, recorded_command, recorded) in [
        ("command.batch", json!({ "commands": [own] }), "command.batch", json!({ "commands": [own] })),
        ("shape.spiral", json!({ "cx": 1, "select": false }), "shape.spiral", json!({ "cx": 1 })),
        ("shape.spiral", json!({ "cx": 1, "select": true }), "shape.spiral", json!({ "cx": 1, "select": true })),
        ("perspective.draw", rect(json!(false)), "perspective.draw", drawn.clone()),
        ("document.find", json!({ "select": false }), "document.find", json!({ "select": false })),
        ("shape.drawTrail", json!({ "commands": [drawn, drawn] }), "command.batch", json!({ "commands": [drawn, drawn] })),
        ("command.batch", json!({ "commands": [rect(json!(false)), pick, restored] }), "command.batch", json!({ "commands": [drawn, pick] })),
    ] {
        assert_eq!(crate::cmd::actionstudio::selecting_new_art(command, params), (recorded_command, recorded));
    }
}

/// A selection restored before drawing stays for Draw Behind, and a restoration after drawing goes.
#[test]
fn recorded_drawings_keep_the_selection_restored_before_drawing() {
    let anchor = json!({ "command": "path.insertAnchor", "params": { "id": 3, "segment": 0, "t": 0.5 } });
    let before = json!({ "command": "select.set", "params": { "ids": [7] }, "restoredSelection": true });
    let after = json!({ "command": "select.set", "params": { "ids": [8] }, "restoredSelection": true });
    let points = [[0, 0], [20, 0], [10, 10]];
    let circle = json!({ "command": "shape.circleThroughPoints", "params": { "points": points, "select": false } });
    let drawn = json!({ "command": "shape.circleThroughPoints", "params": { "points": points } });
    let stroke = json!({ "command": "path.blob", "params": { "points": [[0, 0], [20, 0]] } });
    let batch = |commands: Vec<Value>| json!({ "commands": commands });
    let record = |steps| crate::cmd::actionstudio::selecting_new_art("command.batch", batch(steps));
    for (draw, recorded) in [
        (circle.clone(), drawn.clone()),
        (json!({ "command": "perspective.draw", "params": circle }), json!({ "command": "perspective.draw", "params": drawn })),
        (stroke.clone(), stroke),
    ] {
        assert_eq!(
            record(vec![anchor.clone(), before.clone(), draw, after.clone()]),
            ("command.batch", batch(vec![anchor.clone(), before.clone(), recorded]))
        );
    }
    assert_eq!(record(vec![anchor.clone(), before, after]), ("command.batch", batch(vec![anchor])));
}

#[test]
fn played_tangent_circle_with_added_points_draws_behind_and_selects_its_circle() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = session_with_doc();
    let mut line = |y| {
        let p = json!({ "anchors": [{ "x": 25, "y": y }, { "x": 175, "y": y }] });
        NodeId(s.execute("path.create", &p).unwrap()["id"].as_u64().unwrap())
    };
    let (first, second, other) = (line(50), line(90), line(150));
    s.execute("select.set", &json!({ "ids": [other.0] })).unwrap();
    s.execute("view.drawMode", &json!({ "mode": "behind" })).unwrap();
    s.execute("prefs.set", &json!({ "key": "selectNewlyDrawnObjects", "value": false })).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    for (x, y) in [(60.0, 50.0), (100.0, 90.0)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
        }
    }
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, [other]);
    let entry = entry_id(&mut s, "command.batch");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();

    let st = s.doc().unwrap();
    for id in [first, second] {
        assert_eq!(st.doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.len(), 3);
    }
    let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    assert!(![first, second, other].contains(&circle));
    let (circle_parent, circle_index, _) = st.doc.position(circle).unwrap();
    let (other_parent, other_index, _) = st.doc.position(other).unwrap();
    assert_eq!((circle_parent, circle_index + 1), (other_parent, other_index));
}

/// A drawing command run directly keeps its `select: false` and `keepSelected: false`, with Select
/// Newly Drawn Objects on or off.
#[test]
fn a_direct_drawing_is_recorded_with_its_own_selection_params() {
    for select_new in [true, false] {
        let mut s = session_with_doc();
        s.prefs.select_newly_drawn_objects = select_new;
        s.execute("shape.rectangle", &json!({ "x": 20, "y": 20, "width": 60, "height": 60, "select": false })).unwrap();
        let entry = entry_id(&mut s, "shape.rectangle");
        let steps = s.execute("actionStudio.steps", &json!({ "id": entry })).unwrap();
        assert_eq!(steps["steps"][0]["params"]["select"], json!(false), "select new: {select_new}");
        let blob = s.execute("path.blob", &json!({ "points": [[100, 100], [150, 100]], "keepSelected": false })).unwrap()["id"].clone();
        let entry = entry_id(&mut s, "path.blob");
        let steps = s.execute("actionStudio.steps", &json!({ "id": entry })).unwrap();
        assert_eq!(steps["steps"][0]["params"]["keepSelected"], json!(false), "select new: {select_new}");
        // A command run on it does not link to it, as one does to a stroke drawn by hand.
        s.execute("select.set", &json!({ "ids": [blob] })).unwrap();
        s.execute("object.move", &json!({ "dx": 10, "dy": 0 })).unwrap();
        let moved = entry_id(&mut s, "object.move");
        assert_eq!(s.doc().unwrap().action_studio.find_entry(moved).unwrap().ran_on_stroke, None, "select new: {select_new}");
    }
}

#[test]
fn played_center_scale_matrix_keeps_second_objects_center_in_place() {
    let mut s = session_with_doc();
    // 40x20 rect centered at (30, 30).
    let first = s.execute("shape.rectangle", &json!({ "x": 10, "y": 20, "width": 40, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [first] })).unwrap();
    let xf =
        craft_geom::Affine::translate((30.0, 30.0)) * craft_geom::Affine::scale_non_uniform(2.0, 1.5) * craft_geom::Affine::translate((-30.0, -30.0));
    let m = xf.as_coeffs();
    s.execute("object.transform", &json!({ "matrix": [m[0], m[1], m[2], m[3], m[4], m[5]] })).unwrap();
    let xf_id = entry_id(&mut s, "object.transform");
    let steps = s.execute("actionStudio.steps", &json!({ "id": xf_id })).unwrap();
    assert_eq!(steps["steps"][0]["params"]["originRel"], json!([0.0, 0.0]), "records [0, 0] originRel for center transform: {steps}");

    // Play on a 60x40 rect centered at (530, 520): its center must stay at (530, 520).
    let second = s.execute("shape.rectangle", &json!({ "x": 500, "y": 500, "width": 60, "height": 40 })).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": xf_id })).unwrap();
    let after = s.doc().unwrap().doc.bounds_of(&[NodeId(second)], false).unwrap();
    assert!((after.center().x - 530.0).abs() < 1e-6 && (after.center().y - 520.0).abs() < 1e-6, "center stayed at (530, 520): {after:?}");
    assert!((after.width() - 120.0).abs() < 1e-6 && (after.height() - 60.0).abs() < 1e-6, "{after:?}");
}

#[test]
fn undo_scope_does_not_coalesce_edits_to_different_objects() {
    let mut s = session_with_doc();
    let a = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({ "x": 50, "y": 10, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    let before = commands(&mut s).len();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("object.setProps", &json!({ "ids": [a], "opacity": 50.0 })).unwrap();
    s.execute("object.setProps", &json!({ "ids": [b], "opacity": 20.0 })).unwrap();
    s.end_undo_scope(scope, false);
    assert_eq!(commands(&mut s).len(), before + 2, "edits to different ids stay separate entries");
}

/// Two fills of different mesh points in one undo scope are two entries, and a second fill of the same point replaces
/// the first.
#[test]
fn fills_of_different_mesh_points_in_one_undo_scope_are_two_steps() {
    let mut s = session_with_doc();
    let m = s.execute("shape.rectangle", &json!({ "x": 10, "y": 10, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("object.mesh.create", &json!({ "rows": 1, "cols": 1 })).unwrap();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    for (second, colors, entries) in [(2, ["#0000ff", "#00ff00"], 2), (1, ["#ff00ff", "#ffff00"], 1)] {
        let before = commands(&mut s).len();
        let scope = s.begin_undo_scope().unwrap();
        for (index, color) in [1, second].into_iter().zip(colors) {
            s.set_tool_option("meshPoints", &json!([{ "id": m, "index": index }]));
            s.execute("paint.setFill", &json!({ "color": color })).unwrap();
        }
        s.end_undo_scope(scope, false);
        assert_eq!(commands(&mut s).len(), before + entries, "points 1 and {second}");
    }
}

#[test]
fn played_object_command_strips_recorded_selection_ids() {
    let mut s = session_with_doc();
    let first = s.execute("shape.rectangle", &json!({ "x": 10.5, "y": 10.5, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({ "ids": [first], "on": true })).unwrap();
    let entry = entry_id(&mut s, "object.setPixelAligned");
    let steps = s.execute("actionStudio.steps", &json!({ "id": entry })).unwrap();
    assert!(steps["steps"][0]["params"].get("ids").is_none(), "object command drops recorded ids: {steps}");

    let second = s.execute("shape.rectangle", &json!({ "x": 100.5, "y": 100.5, "width": 20, "height": 20 })).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({ "ids": [first], "on": false })).unwrap();
    s.execute("select.set", &json!({ "ids": [second] })).unwrap();
    s.execute("actionStudio.play", &json!({ "id": entry })).unwrap();
    assert!(!s.doc().unwrap().doc.node(NodeId(first)).unwrap().extras().pixel_aligned, "first object untouched");
    assert!(s.doc().unwrap().doc.node(NodeId(second)).unwrap().extras().pixel_aligned, "selected second object aligned");
}
