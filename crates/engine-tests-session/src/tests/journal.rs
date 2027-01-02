//! The journal replays to the same document whenever it runs: values a command takes from the
//! clock (File ▸ New's created date, a save's modified date) are recorded in its entry, and left out
//! of recorded actions.

use serde_json::json;

use crate::*;

include!("../../../engine/src/tests/support/journal.rs");

fn created(s: &Session) -> Option<i64> {
    s.doc().unwrap().doc.metadata.created
}

#[test]
fn file_new_records_its_created_date_in_the_journal() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!(id, "file.new");
    assert!(created(&s).is_some(), "a new document is dated now");
    assert_eq!(p, json!({"width": 200, "height": 100, "created": created(&s)}));
}

#[test]
fn file_new_takes_a_given_created_date() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": 1_000_000_000})).unwrap();
    assert_eq!(created(&s), Some(1_000_000_000));
    s.execute("file.new", &json!({"created": null})).unwrap();
    assert_eq!(created(&s), None);
    // Given values are journaled as given.
    assert_eq!(s.journal.last().unwrap().1, json!({"created": null}));
    for bad in [json!("2026-01-01"), json!(1.5), json!(true)] {
        assert!(s.execute("file.new", &json!({"created": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.documents().len(), 2, "a bad date makes no document");
}

#[test]
fn replay_reproduces_the_created_date_of_an_earlier_run() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    // As if the original run happened long ago: a replay now must still land on its date.
    s.journal.get_mut(0).unwrap().1["created"] = json!(1_234_567_890);
    let mut r = Session::new();
    for (id, p) in &s.journal {
        r.execute(id, p).unwrap();
    }
    assert_eq!(created(&r), Some(1_234_567_890));
    assert_eq!(r.doc().unwrap().doc.node_count(), s.doc().unwrap().doc.node_count());
}

#[test]
fn recorded_actions_leave_out_replay_only_values() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let steps = s.journal_for_action(0);
    assert_eq!(steps.len(), s.journal.len());
    // Playing the action later dates its new document then…
    assert_eq!(steps[0], ("file.new".to_string(), json!({"width": 300, "height": 200})));
    // …while values resolved from the preferences stay recorded.
    let scale = steps.iter().find(|(id, _)| id == "object.scale").unwrap();
    assert!(scale.1.get("strokes").is_some(), "{scale:?}");
    assert_eq!(s.journal_for_action(1), s.journal.since(1).to_vec());
}

/// The artboard the app passes to Paste in Place, in Front and in Back, to Align to Artboard, to
/// Distribute Objects and Distribute Spacing, to All on Active Artboard and to a batch (its active
/// one) is journaled and left out of recorded actions, so a played action uses the artboard active
/// when it plays.
#[test]
fn recorded_actions_leave_out_the_artboard_the_app_passes() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2, "created": null})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let start = s.journal.len();
    let steps = [
        ("edit.pasteInPlace", json!({"artboard": 1})),
        ("edit.pasteInFront", json!({"artboard": 1})),
        ("edit.pasteInBack", json!({"artboard": 1})),
        ("select.allOnArtboard", json!({"artboard": 1})),
        ("object.align", json!({"horizontal": "left", "to": "artboard", "artboard": 1})),
        ("object.distribute", json!({"horizontal": "left", "to": "artboard", "artboard": 1})),
        ("object.distributeSpacing", json!({"axis": "horizontal", "to": "artboard", "artboard": 1})),
        ("command.batch", json!({"artboard": 1, "commands": [{"command": "select.allOnArtboard", "params": {}}]})),
    ];
    for (id, p) in &steps {
        s.execute(id, p).unwrap();
    }
    assert_eq!(s.journal.since(start).len(), 8, "{:?}", s.journal.since(start));
    assert!(s.journal.since(start).iter().all(|(_, p)| p["artboard"] == json!(1)), "the journal keeps it: {:?}", s.journal.since(start));
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), steps.len());
    for ((id, mut p), (step, recorded)) in steps.into_iter().zip(action) {
        p.as_object_mut().unwrap().remove("artboard");
        assert_eq!((step.as_str(), recorded), (id, p));
    }
}

/// A batch passes its `artboard` (the app's active one) to each step that acts on the active
/// artboard and names none, when the step runs: once a step deletes the last artboard, the new
/// last one, and in a new document with fewer artboards, its last one. A step that names an
/// artboard keeps it.
#[test]
fn a_batch_passes_its_artboard_to_each_step_when_it_runs() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let ids: Vec<u64> = boards
        .iter()
        .map(|b| {
            s.execute("shape.rectangle", &json!({"x": b.x0 + 10.0, "y": b.y0 + 10.0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        })
        .collect();
    let picked = |s: &Session| s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>();
    let step = |command: &str, params: Value| json!({"command": command, "params": params});
    let all_on_artboard = step("select.allOnArtboard", json!({}));
    s.execute("command.batch", &json!({"artboard": 2, "commands": [all_on_artboard]})).unwrap();
    assert_eq!(picked(&s), [ids[2]], "the batch's artboard 3");
    s.execute("command.batch", &json!({"artboard": 2, "commands": [step("select.allOnArtboard", json!({"artboard": 0}))]})).unwrap();
    assert_eq!(picked(&s), [ids[0]], "an artboard the step names is kept");
    s.execute("command.batch", &json!({"artboard": 2, "commands": [step("artboard.delete", json!({"index": 2})), all_on_artboard]})).unwrap();
    assert_eq!(picked(&s), [ids[1]], "artboard 2, the last one once artboard 3 is deleted");
    let new = step("file.new", json!({"width": 100, "height": 100}));
    s.execute("command.batch", &json!({"artboard": 2, "commands": [new, all_on_artboard]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "in the new document");
}

/// A Paste in Place, in Front or in Back step that names `artboards` keeps them inside a batch
/// given `artboard`, and pastes a copy on each; one that names neither takes the batch's artboard,
/// unless the Artboard tool is chosen with several artboards selected: then it pastes on those.
#[test]
fn a_batch_keeps_the_artboards_a_paste_step_names() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 10.0, "width": 20, "height": 20})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let step = |command: &str, params: Value| json!({"command": command, "params": params});
    for id in ["edit.pasteInPlace", "edit.pasteInFront", "edit.pasteInBack"] {
        let origins = |r: &Value, s: &Session| {
            let ids = r["results"][0]["ids"].as_array().unwrap().iter().map(|i| vectorcraft_doc::NodeId(i.as_u64().unwrap())).collect::<Vec<_>>();
            ids.iter().map(|i| s.doc().unwrap().doc.bounds_of(&[*i], false).unwrap().origin().x).collect::<Vec<_>>()
        };
        let r = s.execute("command.batch", &json!({"artboard": 1, "commands": [step(id, json!({"artboards": [0, 2]}))]})).unwrap();
        assert_eq!(origins(&r, &s), [boards[0].x0 + 10.0, boards[2].x0 + 10.0], "{id}");
        let r = s.execute("command.batch", &json!({"artboard": 1, "commands": [step(id, json!({}))]})).unwrap();
        assert_eq!(origins(&r, &s), [boards[1].x0 + 10.0], "{id}: the batch's artboard");
    }
    s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
    s.set_tool_option("selected", &json!([2, 0]));
    for id in ["edit.pasteInPlace", "edit.pasteInFront", "edit.pasteInBack"] {
        let r = s.execute("command.batch", &json!({"artboard": 1, "commands": [step(id, json!({}))]})).unwrap();
        let ids = r["results"][0]["ids"].as_array().unwrap().iter().map(|i| vectorcraft_doc::NodeId(i.as_u64().unwrap())).collect::<Vec<_>>();
        let xs: Vec<f64> = ids.iter().map(|i| s.doc().unwrap().doc.bounds_of(&[*i], false).unwrap().origin().x).collect();
        assert_eq!(xs, [boards[0].x0 + 10.0, boards[2].x0 + 10.0], "{id}: the Artboard tool's selection");
        let r = s.execute("command.batch", &json!({"artboard": 1, "commands": [step(id, json!({"artboard": 1}))]})).unwrap();
        assert_eq!(r["results"][0]["ids"].as_array().map(Vec::len), Some(1), "{id}: a step's own `artboard` wins");
    }
}

/// A batch passes its `artboard` to each Fit to Artwork Bounds and Fit to Selected Art step that
/// names no `index`, as their `index` (past the document's last artboard, the last one), and a
/// step's own `index` is kept. A recorded action leaves out the `index` or `indices` the app
/// passes them, so the action resizes the artboard active when it plays.
#[test]
fn fit_steps_take_the_batchs_artboard_and_actions_leave_out_their_index() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    // Across the three artboards, so it is on each.
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 610, "height": 30})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let (was, art) = (boards(&s), craft_geom::Rect::new(10.0, 10.0, 620.0, 40.0));
    let step = |command: &str, params: Value| json!({"command": command, "params": params});
    s.execute("command.batch", &json!({"artboard": 9, "commands": [step("artboard.fitToArt", json!({}))]})).unwrap();
    assert_eq!(boards(&s), [was[0], was[1], art], "artboard 3, the last one, for a batch's artboard past it");
    s.execute("command.batch", &json!({"artboard": 1, "commands": [step("artboard.fitToSelection", json!({}))]})).unwrap();
    assert_eq!(boards(&s), [was[0], art, art], "the batch's artboard 2");
    s.execute("command.batch", &json!({"artboard": 2, "commands": [step("artboard.fitToArt", json!({"index": 0}))]})).unwrap();
    assert_eq!(boards(&s)[0], art, "an index the step names is kept");
    let start = s.journal.len();
    s.execute("artboard.fitToArt", &json!({"index": 1})).unwrap();
    s.execute("artboard.fitToArt", &json!({"indices": [1, 2]})).unwrap();
    s.execute("artboard.fitToSelection", &json!({"index": 1})).unwrap();
    let kept: Vec<Value> = s.journal.since(start).iter().map(|(_, p)| p.clone()).collect();
    assert_eq!(kept, [json!({"index": 1}), json!({"indices": [1, 2]}), json!({"index": 1})], "the journal keeps them");
    let action = s.journal_for_action(start);
    let fit = |id: &str| (id.to_string(), json!({}));
    assert_eq!(action, [fit("artboard.fitToArt"), fit("artboard.fitToArt"), fit("artboard.fitToSelection")]);
}

/// A document of three artboards with art of its own on each → its artboards before any fit.
fn three_artboards_with_art(s: &mut Session) -> Vec<craft_geom::Rect> {
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 3, "created": null})).unwrap();
    for (x, h) in [(10, 30), (130, 20), (250, 40)] {
        s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": h})).unwrap();
    }
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect()
}

/// The artboards of [`three_artboards_with_art`], each fitted to its art.
fn three_fitted_artboards() -> [craft_geom::Rect; 3] {
    let rect = craft_geom::Rect::new;
    [rect(10.0, 10.0, 30.0, 40.0), rect(130.0, 10.0, 150.0, 30.0), rect(250.0, 10.0, 270.0, 50.0)]
}

/// A Fit to Artwork Bounds step that names neither `index` nor `indices`, while the Artboard tool
/// is chosen with several artboards selected, fits each of those (not the batch's artboard), as the
/// command does on its own; a step's own `index` or `indices` wins, and with one artboard or none
/// selected the step takes the batch's artboard.
#[test]
fn a_batch_fit_step_uses_the_artboard_tool_selection() {
    let fitted = three_fitted_artboards();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let fit = |params: Value| json!({"artboard": 1, "commands": [{"command": "artboard.fitToArt", "params": params}]});
    let session = |picks: &Value| {
        let mut s = Session::new();
        let was = three_artboards_with_art(&mut s);
        s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
        s.set_tool_option("selected", picks);
        (s, was)
    };
    let (mut s, was) = session(&json!([2, 0]));
    s.execute("command.batch", &fit(json!({}))).unwrap();
    assert_eq!(boards(&s), [fitted[0], was[1], fitted[2]], "artboards 1 and 3, the selected ones, and not the batch's artboard 2");
    let (mut s, was) = session(&json!([2, 0]));
    s.execute("command.batch", &fit(json!({"index": 1}))).unwrap();
    assert_eq!(boards(&s), [was[0], fitted[1], was[2]], "a step's own index");
    let (mut s, was) = session(&json!([2, 0]));
    s.execute("command.batch", &fit(json!({"indices": [1, 2]}))).unwrap();
    assert_eq!(boards(&s), [was[0], fitted[1], fitted[2]], "a step's own indices");
    for picks in [json!([2]), json!([])] {
        let (mut s, was) = session(&picks);
        s.execute("command.batch", &fit(json!({}))).unwrap();
        assert_eq!(boards(&s), [was[0], fitted[1], was[2]], "the batch's artboard with {picks} selected");
    }
}

/// The journal records the artboards a batch's Fit to Artwork Bounds step took from the Artboard
/// tool, so a replay in a new session fits the same ones; an action leaves them out and fits the
/// artboards selected when it plays.
#[test]
fn a_batch_fit_selection_replays_but_an_action_uses_the_current_selection() {
    let fitted = three_fitted_artboards();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let mut s = Session::new();
    let was = three_artboards_with_art(&mut s);
    s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
    s.set_tool_option("selected", &json!([0, 2]));
    let start = s.journal.len();
    let steps = json!([{"command": "artboard.fitToArt", "params": {}}]);
    s.execute("command.batch", &json!({"artboard": 1, "commands": steps})).unwrap();
    assert_eq!(boards(&s), [fitted[0], was[1], fitted[2]]);
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &p["commands"][0]["params"]), ("command.batch", &json!({"indices": [0, 2]})));
    let r = replayed(&s);
    assert_ne!(r.tool_id(), "artboard", "the new session's tool selects no artboards");
    assert_eq!(boards(&r), boards(&s), "the replay fits the recorded artboards");
    let action = s.journal_for_action(start);
    assert_eq!(action, [("command.batch".to_string(), json!({"commands": steps}))]);
    // Played on a fresh copy of the document with other artboards selected.
    let mut a = Session::new();
    three_artboards_with_art(&mut a);
    a.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
    a.set_tool_option("selected", &json!([1, 2]));
    a.execute("command.batch", &json!({"artboard": 0, "commands": action[0].1["commands"]})).unwrap();
    assert_eq!(boards(&a), [was[0], fitted[1], fitted[2]], "the action fits the artboards selected when it plays");
}

/// The journal records the `index` a batch's Fit to Artwork Bounds step took from the batch's
/// `artboard`, or the command's default (the first artboard) when the batch names none, so a replay
/// fits that artboard even when the Artboard tool then has several selected.
#[test]
fn a_batch_fit_step_records_the_batchs_artboard() {
    let fitted = three_fitted_artboards();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let steps = json!([{"command": "artboard.fitToArt", "params": {}}]);
    for (batch, index, picks) in [(json!({"artboard": 1, "commands": steps}), 1, json!([0, 2])), (json!({"commands": steps}), 0, json!([1, 2]))] {
        let mut s = Session::new();
        let was = three_artboards_with_art(&mut s);
        let start = s.journal.len();
        s.execute("command.batch", &batch).unwrap();
        let mut want = was.clone();
        want[index] = fitted[index];
        assert_eq!(boards(&s), want, "{batch}");
        let (id, p) = s.journal.last().unwrap().clone();
        assert_eq!((id.as_str(), &p["commands"][0]["params"]), ("command.batch", &json!({ "index": index })));
        let mut r = Session::new();
        for (n, (id, p)) in s.journal.iter().enumerate() {
            if n == start {
                r.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
                r.set_tool_option("selected", &picks);
            }
            r.execute(id, p).unwrap();
        }
        assert_eq!(boards(&r), want, "{batch}: the replay fits artboard {index}, not the selected ones");
        assert_eq!(s.journal_for_action(start), [("command.batch".to_string(), json!({"commands": steps}))]);
    }
}

/// A batch step with `"params": null` gets the Artboard tool's selected artboards, or else the
/// batch's `artboard`, as a step without params does.
#[test]
fn a_batch_fit_step_with_null_params_gets_the_artboards() {
    let fitted = three_fitted_artboards();
    let boards = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let steps = json!([{"command": "artboard.fitToArt", "params": null}]);
    let mut s = Session::new();
    let was = three_artboards_with_art(&mut s);
    s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
    s.set_tool_option("selected", &json!([2, 0]));
    s.execute("command.batch", &json!({"artboard": 1, "commands": steps})).unwrap();
    assert_eq!(boards(&s), [fitted[0], was[1], fitted[2]], "the selected artboards");
    let (_, p) = s.journal.last().unwrap().clone();
    assert_eq!(p["commands"][0]["params"], json!({"indices": [0, 2]}));
    let mut s = Session::new();
    three_artboards_with_art(&mut s);
    s.execute("command.batch", &json!({"artboard": 1, "commands": steps})).unwrap();
    assert_eq!(boards(&s), [was[0], fitted[1], was[2]], "the batch's artboard");
}

#[test]
fn a_save_records_its_date_and_replays_it() {
    let dir = vectorcraft_testkit::TempDir::new("journal-save");
    let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let m = &s.doc().unwrap().doc.metadata;
    assert!(m.modified.is_some() && m.created == m.modified, "a save dates a document without one");
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &p["modified"]), ("document.save", &json!(m.modified)));
    // A given date is used as is; null leaves the dates alone.
    s.execute("document.save", &json!({"path": path, "modified": 2_000_000_000})).unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(2_000_000_000));
    s.execute("document.save", &json!({"path": path, "modified": null})).unwrap();
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(2_000_000_000));
    assert!(s.execute("document.save", &json!({"path": path, "modified": "today"})).is_err());
    // Save As stamps the same way; Save a Copy leaves the document's dates (and records none).
    s.execute("file.saveAs", &json!({"path": dir.join("b.vectorcraft").to_string_lossy(), "modified": 2_000_000_100})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["modified"], json!(2_000_000_100));
    s.execute("file.saveCopy", &json!({"path": dir.join("c.vectorcraft").to_string_lossy()})).unwrap();
    assert!(s.journal.last().unwrap().1.get("modified").is_none());
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(2_000_000_100));
    // Replayed later, the saves stamp the recorded dates; an action stamps the time it plays.
    let mut r = Session::new();
    for (id, p) in &s.journal {
        r.execute(id, p).unwrap();
    }
    assert_eq!(r.doc().unwrap().doc.metadata, s.doc().unwrap().doc.metadata);
    assert!(s.journal_for_action(0).iter().all(|(_, p)| p.get("modified").is_none() && p.get("created").is_none()));
}

#[test]
fn gradient_action_keeps_a_selected_text_frame_target_without_pinning_plain_edits() {
    use vectorcraft_color::{Color, Paint};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "created": null})).unwrap();
    let frame = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Frame target", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let other = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Other frame", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 220, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.typePath", &json!({"ids": [frame]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [other]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [frame]})).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 1);
    assert_eq!(action[0].0, "paint.editGradient");
    assert_eq!(action[0].1["typePath"], json!(true));

    // Replay maps the recorded frame-target kind to the currently selected second text frame.
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.edit("Replay fixture", |doc, _| {
        for (id, path_color, char_color) in
            [(frame, Color::rgb8(10, 20, 30), Color::rgb8(20, 30, 40)), (other, Color::rgb8(50, 60, 70), Color::rgb8(80, 90, 100))]
        {
            let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text frame") };
            let mut path = text.type_path_paint.take().expect("path paint");
            path.set_fill(Paint::solid(path_color));
            text.type_path_paint = Some(path);
            for run in &mut text.runs {
                run.style.fill = Paint::solid(char_color);
            }
        }
        Ok(())
    })
    .unwrap();
    s.execute(&action[0].0, &action[0].1).unwrap();
    let NodeKind::Text(first) = &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind else { panic!("text frame") };
    assert_eq!(
        first.type_path_paint.as_ref().unwrap().fill_paint(),
        Paint::solid(Color::rgb8(10, 20, 30)),
        "the originally recorded frame is unchanged"
    );
    let NodeKind::Text(second) = &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind else { panic!("text frame") };
    assert!(
        matches!(second.type_path_paint.as_ref().map(|p| p.fill_paint()), Some(Paint::Gradient(_))),
        "the selected second frame receives the edit"
    );
    assert!(second.runs.iter().all(|run| run.style.fill == Paint::solid(Color::rgb8(80, 90, 100))), "frame replay leaves characters unchanged");

    // Stop-only actions carry the same target marker and edit the selected frame's own stop.
    s.execute("select.typePath", &json!({"ids": [frame]})).unwrap();
    let stop_start = s.journal.len();
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#123456"}})).unwrap();
    let stop_action = s.journal_for_action(stop_start);
    assert_eq!(stop_action[0].1["typePath"], json!(true));
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    let before_stop_replay = match &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_ref().unwrap().fill_paint(),
        _ => panic!("text frame"),
    };
    s.execute(&stop_action[0].0, &stop_action[0].1).unwrap();
    let after_stop_replay = match &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_ref().unwrap().fill_paint(),
        _ => panic!("text frame"),
    };
    assert_ne!(after_stop_replay, before_stop_replay, "stop replay edits the selected second frame's gradient");
    let Paint::Gradient(second_gradient) = &after_stop_replay else { panic!("second frame gradient") };
    assert_eq!(second_gradient.gradient.stops[0].color, Color::from_hex("#123456").unwrap());
    assert!(
        s.execute("paint.editGradient", &json!({"typePath": true, "stop": {"index": 0, "color": "#abcdef"}, "unrelated": true})).is_err(),
        "the replay marker does not allow unrelated stop-edit keys"
    );
    let after_rejected_stop = match &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_ref().unwrap().fill_paint(),
        _ => panic!("text frame"),
    };
    assert_eq!(after_rejected_stop, after_stop_replay, "a refused stop edit leaves the selected frame unchanged");

    // Match the existing known-valid area-frame attachment fixture and the default left plane.
    let mut perspective = Session::new();
    perspective.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let projected = perspective
        .execute("text.create", &json!({"x": 20, "y": 20, "size": 12, "area": {"width": 160, "height": 120}, "text": "Hi"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    perspective.execute("select.typePath", &json!({"ids": [projected]})).unwrap();
    assert!(perspective.doc().unwrap().selection.is_type_paths(), "the area frame is initially a selectable type path");
    perspective.execute("perspective.attach", &json!({"plane": "left"})).unwrap();
    assert!(perspective.doc().unwrap().doc.node(NodeId(projected)).unwrap().extras().perspective.is_some());
    assert_eq!(perspective.doc().unwrap().selection.objects, [NodeId(projected)]);
    assert!(perspective.doc().unwrap().selection.type_paths.is_empty(), "attachment converts it to ordinary object selection");
    assert!(perspective.execute(&action[0].0, &action[0].1).is_err(), "perspective-attached text is not a selectable type-path target");

    // Ordinary object selection does not acquire a sticky frame target.
    s.execute("select.set", &json!({"ids": [frame]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    assert!(s.journal.last().unwrap().1.get("typePath").is_none());
    let before = match &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind {
        NodeKind::Text(text) => text.runs[0].style.fill.clone(),
        _ => panic!("text frame"),
    };
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    assert!(s.execute(&action[0].0, &action[0].1).is_err(), "an incompatible selection is rejected");
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind else { panic!("text frame") };
    assert_eq!(text.runs[0].style.fill, before, "a stale frame target errors without falling through to characters");

    // Explicit character selection keeps character scope and is not recorded as a frame target.
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"id": frame, "start": 0, "end": 5}));
    let char_before = match &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind {
        NodeKind::Text(text) => text.runs[0].style.fill.clone(),
        _ => panic!("text frame"),
    };
    assert!(s.execute(&action[0].0, &action[0].1).is_err(), "a frame action refuses to fall through to a character selection");
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind else { panic!("text frame") };
    assert_eq!(text.runs[0].style.fill, char_before);
    s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    assert!(s.journal.last().unwrap().1.get("typePath").is_none());
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(frame)).unwrap().kind else { panic!("text frame") };
    assert!(text.runs.iter().any(|run| matches!(run.style.fill, Paint::Gradient(_))), "character selection still edits characters");
}

#[test]
fn gradient_frame_replay_infers_item_kind_from_the_selected_frame_rows() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "created": null})).unwrap();
    let frame = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Frame source", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let other = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Frame target", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();

    for id in [frame, other] {
        s.execute("select.typePath", &json!({"ids": [id]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    }
    // Item 1 in the ordinary object appearance is a fill, but item 1 on each frame is a stroke.
    s.edit("Give frame objects a different second row", |doc, _| {
        for id in [frame, other] {
            let node = doc.node_mut(NodeId(id)).unwrap();
            node.appearance.items = vec![
                AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(10, 20, 30)))),
                AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(40, 50, 60)))),
            ];
        }
        Ok(())
    })
    .unwrap();

    s.execute("select.typePath", &json!({"ids": [frame]})).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"item": 1, "kind": "linear"})).unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 1);
    assert_eq!(action[0].1["typePath"], json!(true));

    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    let before_rejected_default = s.doc().unwrap().doc.clone();
    let journal_before_rejected_default = s.journal.len();
    for (value, expected) in [(json!(true), "cannot be combined"), (json!(null), "must be true or false")] {
        let mut refused = action[0].1.clone();
        refused["defaultsOnly"] = value;
        let error = s.execute(&action[0].0, &refused).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert_eq!(s.doc().unwrap().doc, before_rejected_default, "a refused frame replay leaves the document unchanged");
        assert_eq!(s.journal.len(), journal_before_rejected_default, "a refused frame replay adds no journal entry");
    }
    let outer_before = s.doc().unwrap().doc.node(NodeId(other)).unwrap().appearance.clone();
    let path_before = match &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref().unwrap().clone(),
        _ => panic!("text frame"),
    };
    let mut replay = action[0].1.clone();
    replay["defaultsOnly"] = json!(false);
    s.execute(&action[0].0, &replay).unwrap();
    let node = s.doc().unwrap().doc.node(NodeId(other)).unwrap();
    let NodeKind::Text(text) = &node.kind else { panic!("text frame") };
    let path = text.type_path_paint.as_deref().unwrap();
    assert!(matches!(path.stroke_at(Some(1)).unwrap().paint, Paint::Gradient(_)), "the frame's row kind selects its stroke");
    assert_eq!(path.fill_at(Some(0)).unwrap().paint, path_before.fill_at(Some(0)).unwrap().paint, "the other frame fill stays unchanged");
    assert_eq!(node.appearance, outer_before, "replay leaves the ordinary object appearance alone");

    // An explicit kind remains authoritative, and unmarked edits keep targeting the ordinary row.
    let stroke_after = path.stroke_at(Some(1)).unwrap().paint.clone();
    s.execute("paint.editGradient", &json!({"typePath": true, "item": 0, "stroke": false, "kind": "radial"})).unwrap();
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(other)).unwrap().kind else { panic!("text frame") };
    let path = text.type_path_paint.as_deref().unwrap();
    assert!(matches!(path.fill_at(Some(0)).unwrap().paint, Paint::Gradient(_)), "explicit fill edits the frame fill");
    assert_eq!(path.stroke_at(Some(1)).unwrap().paint, stroke_after, "explicit fill leaves the frame stroke alone");

    let ordinary_start = s.journal.len();
    s.execute("paint.editGradient", &json!({"item": 1, "kind": "conic"})).unwrap();
    let ordinary = s.journal_for_action(ordinary_start);
    assert!(ordinary[0].1.get("typePath").is_none(), "ordinary edits do not acquire the replay marker");
    let node = s.doc().unwrap().doc.node(NodeId(other)).unwrap();
    assert!(
        matches!(node.appearance.fill_at(Some(1)).unwrap().paint, Paint::Gradient(_)),
        "an unmarked edit keeps the ordinary appearance row target"
    );
    let NodeKind::Text(text) = &node.kind else { panic!("text frame") };
    assert_eq!(text.type_path_paint.as_deref().unwrap().stroke_at(Some(1)).unwrap().paint, stroke_after);

    let before_default_only = s.doc().unwrap().doc.clone();
    let before_default_paint = s.paint.fill.clone();
    let before_default_stroke = s.paint.stroke.clone();
    let default_only_start = s.journal.len();
    s.execute("paint.editGradient", &json!({"defaultsOnly": true, "kind": "radial", "stroke": false})).unwrap();
    let default_only = s.journal_for_action(default_only_start);
    assert!(default_only[0].1.get("typePath").is_none(), "an unmarked default edit does not acquire a frame replay marker");
    assert_eq!(default_only[0].1["defaultsOnly"], json!(true));
    assert_eq!(s.doc().unwrap().doc, before_default_only, "ordinary defaults-only behavior leaves the selected object alone");
    assert!(matches!(&s.paint.fill, Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Radial));
    assert_ne!(s.paint.fill, before_default_paint, "ordinary defaults-only behavior still changes the default gradient");
    assert_eq!(s.paint.stroke, before_default_stroke, "a fill-only defaults edit leaves the stroke default alone");
}

struct MixedGradientReplay {
    session: Session,
    action: (String, serde_json::Value),
    generated_text: NodeId,
    target: u64,
}

fn mixed_gradient_replay() -> MixedGradientReplay {
    use vectorcraft_doc::NodeKind;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800, "created": null})).unwrap();
    let source =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Source", "area": {"width": 120, "height": 40}})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.typePath", &json!({"ids": [source]})).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"kind": "linear", "stroke": false})).unwrap();
    let action = s.journal_for_action(start).remove(0);
    assert_eq!(action.1["typePath"], json!(true));

    let design =
        s.execute("text.create", &json!({"x": 600, "y": 600, "text": "Frame", "size": 20, "area": {"width": 120, "height": 40}})).unwrap()["id"]
            .as_u64()
            .unwrap();
    s.execute("select.set", &json!({"ids": [design]})).unwrap();
    s.execute("graph.design", &json!({"new": "Frame"})).unwrap();
    let graph = NodeId(
        s.execute(
            "graph.create",
            &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"}),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("graph.column", &json!({"id": graph.0, "seriesIndexes": [0], "design": "Frame"})).unwrap();
    let generated_text = {
        let graph = s.doc().unwrap().doc.node(graph).unwrap().clone();
        let mut found = None;
        graph.walk(&mut |node| {
            if matches!(&node.kind, NodeKind::Text(text) if text.type_path_outline().is_some()) {
                found = Some(node.id);
            }
        });
        found.expect("the generated design copy retains its area-text frame")
    };
    assert!(s.doc().unwrap().doc.is_graph_design_art(generated_text));

    let target = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Target", "area": {"width": 120, "height": 40}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    assert!(matches!(
        &s.doc().unwrap().doc.node(generated_text).unwrap().kind,
        NodeKind::Text(text) if text.type_path_outline().is_some()
    ));
    assert!(matches!(
        &s.doc().unwrap().doc.node(NodeId(target)).unwrap().kind,
        NodeKind::Text(text) if text.type_path_outline().is_some()
    ));
    assert!(!s.doc().unwrap().doc.is_graph_design_art(NodeId(target)));
    MixedGradientReplay { session: s, action, generated_text, target }
}

fn saved_gradient_batch(action: &(String, serde_json::Value)) -> serde_json::Value {
    // A saved step can encode optional gradient settings as null.
    let mut marked_params = action.1.clone();
    marked_params["mode"] = json!(null);
    marked_params["angle"] = json!(null);
    json!({"commands": [{"command": &action.0, "params": marked_params}]})
}

#[test]
fn gradient_frame_replay_rejects_a_graph_frame_mixed_with_an_editable_frame() {
    let MixedGradientReplay { session: mut s, action, generated_text, target } = mixed_gradient_replay();
    let before = s.doc().unwrap().doc.clone();
    let batch = saved_gradient_batch(&action);
    for ids in [[generated_text.0, target], [target, generated_text.0]] {
        s.execute("select.typePath", &json!({"ids": ids})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
        assert!(s.doc().unwrap().selection.is_type_paths());
        let journal_len = s.journal.len();

        let error = s.execute(&action.0, &action.1).unwrap_err().to_string();
        assert!(error.contains("exactly one selected text frame"), "{ids:?}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "refused direct replay changes no artwork");
        assert_eq!(s.journal.len(), journal_len, "refused direct replay adds no journal entry");

        let live = json!({"commands": [{"command": &action.0, "params": &action.1}]});
        let error = s.execute("command.batch", &live).unwrap_err().to_string();
        assert!(error.contains("batch step 0 (`paint.editGradient`) failed:"), "{ids:?}: {error}");
        assert!(error.contains("exactly one selected text frame"), "{ids:?}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "a rejected live batch changes no artwork");
        assert_eq!(s.journal.len(), journal_len, "a rejected live batch adds no journal entry");

        let error = s.replay("command.batch", &batch).unwrap_err().to_string();
        assert!(error.contains("batch step 0 (`paint.editGradient`) failed:"), "{ids:?}: {error}");
        assert!(error.contains("exactly one selected text frame"), "{ids:?}: {error}");
        assert_eq!(s.doc().unwrap().doc, before, "refused batch replay changes no artwork");
        assert_eq!(s.journal.len(), journal_len, "refused batch replay adds no journal entry");
    }
}

#[test]
fn rejected_gradient_replay_restores_earlier_batch_steps() {
    let MixedGradientReplay { session: mut s, action, generated_text, target } = mixed_gradient_replay();
    let before = s.doc().unwrap().doc.clone();
    let batch = saved_gradient_batch(&action);
    // An action can mutate artwork and then bring a mixed selection in as a later step.
    // The failed gradient must restore the earlier artwork and the single-frame input.
    for ids in [[generated_text.0, target], [target, generated_text.0]] {
        s.execute("select.typePath", &json!({"ids": [target]})).unwrap();
        let journal_len = s.journal.len();
        let undo_len = s.doc().unwrap().history.undo.len();
        let default_fill = s.paint.fill.clone();
        let default_stroke = s.paint.stroke.clone();
        let selection_and_gradient = json!({"commands": [
            {"command": "shape.rectangle", "params": {"x": 300, "y": 300, "width": 20, "height": 10}},
            {"command": "select.typePath", "params": {"ids": ids}},
            &batch["commands"][0],
        ]});
        let error = s.replay("command.batch", &selection_and_gradient).unwrap_err().to_string();
        assert!(error.contains("batch step 2 (`paint.editGradient`) failed:"), "{ids:?}: {error}");
        assert!(error.contains("exactly one selected text frame"), "{ids:?}: {error}");
        let restored = s.doc().unwrap();
        assert_eq!(restored.selection.objects.as_slice(), [NodeId(target)]);
        assert!(restored.selection.is_type_paths());
        assert_eq!(restored.doc, before, "the refused saved action removes the earlier rectangle");
        assert_eq!(restored.history.undo.len(), undo_len);
        assert_eq!(s.journal.len(), journal_len);
        assert_eq!(s.paint.fill, default_fill);
        assert_eq!(s.paint.stroke, default_stroke);
    }
}

#[test]
fn recorded_gradient_preserves_mixed_and_single_frame_editing() {
    use vectorcraft_color::{GradientKind, Paint};
    use vectorcraft_doc::NodeKind;

    let MixedGradientReplay { session: mut s, action, generated_text, target } = mixed_gradient_replay();
    let before = s.doc().unwrap().doc.clone();
    let batch = saved_gradient_batch(&action);
    s.execute("select.typePath", &json!({"ids": [target, generated_text.0]})).unwrap();

    let frame_gradient = |s: &Session| {
        let node = s.doc().unwrap().doc.node(NodeId(target)).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("expected the editable text frame") };
        match text.type_path_paint.as_deref().map(|appearance| appearance.fill_paint()) {
            Some(Paint::Gradient(paint)) => Some(paint.gradient.kind),
            _ => None,
        }
    };
    let initial_fill = frame_gradient(&s);
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"kind": "radial", "stroke": false})).unwrap();
    assert_eq!(frame_gradient(&s), Some(GradientKind::Radial), "an unmarked edit still paints the editable frame");
    assert_eq!(s.doc().unwrap().doc.node(generated_text), before.node(generated_text), "unmarked edits still skip generated art");

    let mixed = s.journal_for_action(start);
    let (command, params) = mixed.first().unwrap();
    assert_eq!(command, "paint.editGradient");
    assert!(params.get("typePath").is_none(), "a mixed edit must not acquire the single-frame replay requirement");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame_gradient(&s), initial_fill);
    assert_ne!(initial_fill, Some(GradientKind::Radial), "the replay must visibly change the frame");
    s.execute("select.typePath", &json!({"ids": [generated_text.0, target]})).unwrap();
    let commands: Vec<_> = mixed.iter().map(|(command, params)| json!({"command": command, "params": params})).collect();
    s.execute("command.batch", &json!({"commands": commands})).expect("the ordinary mixed action preserves its selection scope");
    assert_eq!(frame_gradient(&s), Some(GradientKind::Radial), "the recorded mixed edit paints the editable frame");
    assert_eq!(s.doc().unwrap().doc.node(generated_text), before.node(generated_text), "replayed mixed edits still skip generated art");

    s.execute("select.typePath", &json!({"ids": [target]})).unwrap();
    s.replay("command.batch", &batch).expect("the remaining editable frame is still a valid replay target");
    assert_eq!(frame_gradient(&s), Some(GradientKind::Linear), "replay applies the recorded fill to the editable frame");
    assert_eq!(s.doc().unwrap().doc.node(generated_text), before.node(generated_text), "valid replay does not edit generated art");

    // Only saved steps can treat these null settings as omitted. A fresh batch must still reject them.
    let error = s.execute("command.batch", &batch).unwrap_err().to_string();
    assert!(error.contains("`mode` must be a string"), "{error}");
}

#[test]
fn a_gradient_stop_action_edits_the_next_selected_text_frames() {
    use vectorcraft_color::{Color, Paint};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let mut frame = |y| {
        let value = s.execute("text.create", &json!({"x": 10, "y": y, "text": "Frame", "area": {"width": 180, "height": 48}})).unwrap();
        value["id"].as_u64().unwrap()
    };
    let sources = [frame(10), frame(70)];
    let targets = [frame(130), frame(190)];
    for (ids, last_color) in [(sources, "#0000ff"), (targets, "#000000")] {
        s.execute("select.typePath", &json!({"ids": ids})).unwrap();
        s.execute(
            "paint.setFill",
            &json!({"gradient": {"stops": [
                {"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": last_color},
            ]}}),
        )
        .unwrap();
    }
    let paint = |s: &Session, id| {
        let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        let characters = text.runs.iter().map(|run| run.style.fill.clone()).collect::<Vec<_>>();
        (text.type_path_paint.as_ref().unwrap().fill_paint(), characters)
    };
    let before = targets.map(|id| paint(&s, id));
    s.execute("select.typePath", &json!({"ids": sources})).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#008000"}})).unwrap();
    let action = s.journal_for_action(start);
    let [(command, params)] = action.as_slice() else { panic!("one gradient action") };
    assert_eq!(params["recordedTypePath"], true);
    assert_eq!(params["stroke"], false);
    s.execute("select.set", &json!({"ids": targets})).unwrap();
    s.replay(command, params).unwrap();

    for (id, (original, characters)) in targets.into_iter().zip(before) {
        let (actual, after_chars) = paint(&s, id);
        let Paint::Gradient(mut expected) = original else { panic!("frame gradient fixture") };
        expected.gradient.stops.first_mut().unwrap().set_color(Color::rgb8(0, 128, 0), None);
        assert_eq!(actual, Paint::Gradient(expected), "the replayed stop edit takes the frame's own ramp");
        assert_eq!(after_chars, characters, "the frame's character colors stay the same");
    }
}

#[test]
fn first_gradient_frame_fill_remaps_only_a_selected_frame_row() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "created": null})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Frame", "area": {"width": 180, "height": 40}})).unwrap()["id"].as_u64().unwrap();
    s.edit("Set two outer fills and one frame stroke", |doc, _| {
        let node = doc.node_mut(NodeId(id)).unwrap();
        node.appearance.items = vec![
            AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(10, 20, 30)))),
            AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(40, 50, 60)))),
        ];
        let NodeKind::Text(text) = &mut node.kind else { panic!("text frame") };
        text.type_path_paint.get_or_insert_default().items =
            vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb8(70, 80, 90)), 1.0))];
        Ok(())
    })
    .unwrap();

    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert!(!s.doc().unwrap().selection.is_type_paths());
    let outer = s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.clone();
    let replay = json!({"typePath": true, "kind": "linear", "stroke": false});
    s.execute("paint.editGradient", &replay).unwrap();
    let node = s.doc().unwrap().doc.node(NodeId(id)).unwrap();
    let NodeKind::Text(text) = &node.kind else { panic!("text frame") };
    let path = text.type_path_paint.as_deref().unwrap();
    assert!(matches!(path.fill_at(Some(0)).unwrap().paint, Paint::Gradient(_)));
    assert!(path.stroke_at(Some(1)).is_some());
    assert_eq!(node.appearance, outer);
    assert_eq!(s.appearance_item(), Some(0), "the outer fill did not move");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    s.execute("select.typePath", &json!({"ids": [id]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert!(!s.fill_active, "Undo restored the original frame stroke at row zero");
    s.execute("paint.editGradient", &json!({"typePath": true, "kind": "linear", "stroke": false, "item": null})).unwrap();
    assert_eq!(s.appearance_item(), Some(1), "the frame stroke follows the inserted fill");
}

#[test]
fn gradient_frame_replay_uses_frame_owned_rows_and_actual_text_ranges() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "created": null})).unwrap();
    let frame = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Frame source", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let target = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Frame target", "area": {"width": 180, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let same_kind = s.execute("text.create", &json!({"x": 10, "y": 170, "text": "Same kind", "area": {"width": 180, "height": 20}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    for id in [frame, target, same_kind] {
        s.execute("select.typePath", &json!({"ids": [id]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    }
    s.execute("select.typePath", &json!({"ids": [frame]})).unwrap();
    let start = s.journal.len();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(action[0].1["typePath"], json!(true));
    assert!(action[0].1.get("item").is_none(), "the action relies on the frame's active proxy kind");

    s.edit("Make the outer row differ from the frame row", |doc, _| {
        for id in [frame, target, same_kind] {
            let node = doc.node_mut(NodeId(id)).unwrap();
            node.appearance.items = vec![
                AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(10, 20, 30)))),
                AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(40, 50, 60)))),
            ];
            let NodeKind::Text(text) = &mut node.kind else { panic!("text frame") };
            let mut path = text.type_path_paint.take().unwrap();
            path.items = if id == same_kind {
                vec![
                    AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(70, 80, 90)))),
                    AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(100, 110, 120)))),
                ]
            } else {
                vec![
                    AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(70, 80, 90)))),
                    AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb8(100, 110, 120)), 1.0)),
                ]
            };
            text.type_path_paint = Some(path);
        }
        Ok(())
    })
    .unwrap();

    // The outer text object's active fill row 1 must not become frame row 1 (a stroke).
    s.execute("select.set", &json!({"ids": [target]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    assert!(s.fill_active);
    assert_eq!(s.appearance_item(), Some(1), "the active row belongs to the outer frame object");
    assert!(!s.doc().unwrap().selection.is_type_paths());
    let outer_before = s.doc().unwrap().doc.node(NodeId(target)).unwrap().appearance.clone();
    let stroke_before = match &s.doc().unwrap().doc.node(NodeId(target)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref().unwrap().stroke_at(Some(1)).unwrap().paint.clone(),
        _ => panic!("text frame"),
    };
    s.execute(&action[0].0, &action[0].1).unwrap();
    let node = s.doc().unwrap().doc.node(NodeId(target)).unwrap();
    let NodeKind::Text(text) = &node.kind else { panic!("text frame") };
    let path = text.type_path_paint.as_deref().unwrap();
    assert!(matches!(path.fill_at(Some(0)).unwrap().paint, Paint::Gradient(_)), "the proxy-kind top frame fill is edited");
    assert_eq!(path.stroke_at(Some(1)).unwrap().paint, stroke_before, "the outer row index does not retarget frame stroke");
    assert_eq!(node.appearance, outer_before, "the replay leaves the ordinary appearance stack unchanged");

    // An outer fill row 0 must not retarget frame fill row 0 when frame fill row 1 is topmost.
    s.execute("select.set", &json!({"ids": [same_kind]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    let fill_before = match &s.doc().unwrap().doc.node(NodeId(same_kind)).unwrap().kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref().unwrap().fill_at(Some(0)).unwrap().paint.clone(),
        _ => panic!("text frame"),
    };
    s.execute(&action[0].0, &action[0].1).unwrap();
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(same_kind)).unwrap().kind else { panic!("text frame") };
    let path = text.type_path_paint.as_deref().unwrap();
    assert_eq!(path.fill_at(Some(0)).unwrap().paint, fill_before, "the outer same-kind row is ignored");
    assert!(matches!(path.fill_at(Some(1)).unwrap().paint, Paint::Gradient(_)), "the top frame fill row is targeted");

    s.select_tool("type", Default::default()).unwrap();
    s.execute("select.set", &json!({"ids": [target]})).unwrap();
    assert!(s.tool_has_text_selection(), "the Type tool can carry a range");
    s.execute(&action[0].0, &action[0].1).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": target, "start": 0, "end": 0}));
    s.execute(&action[0].0, &action[0].1).unwrap();
}

#[test]
fn a_save_in_a_batch_records_its_date_and_replays_it() {
    let dir = vectorcraft_testkit::TempDir::new("journal-batch");
    let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": 1_000_000_000})).unwrap();
    let rect = json!({"x": 10, "y": 10, "width": 50, "height": 40});
    let steps = json!([{"command": "shape.rectangle", "params": rect}, {"command": "document.save", "params": {"path": path}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    let modified = s.doc().unwrap().doc.metadata.modified;
    assert!(modified.is_some(), "the save in the batch dates the document");
    // The step's entry records the date it used; steps that take nothing from elsewhere stay as given.
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!(id, "command.batch");
    assert_eq!(p["commands"][0], steps[0]);
    assert_eq!(p["commands"][1]["params"], json!({"path": path, "modified": modified}));
    // As if the original run happened at another time: the replay lands on the recorded date.
    s.journal.last_mut().unwrap().1["commands"][1]["params"]["modified"] = json!(1_234_567_890);
    let r = replayed(&s);
    assert_eq!(r.doc().unwrap().doc.metadata.modified, Some(1_234_567_890));
    assert_eq!(r.doc().unwrap().doc.metadata.created, Some(1_000_000_000));
    assert_eq!(r.doc().unwrap().doc.node_count(), s.doc().unwrap().doc.node_count());
    // An action leaves the step's date out, so playing it later dates the document then.
    let action = s.journal_for_action(0);
    assert_eq!(action[1].1["commands"][1]["params"], json!({ "path": path }));
    assert_eq!(action[1].1["commands"][0], steps[0]);
}

/// A batch with `fileAccess: false` refuses a step that writes a file and rolls back, its journal
/// entry keeps the flag (a replay and an action run as confined), and a value other than a bool is
/// refused before any step runs.
#[test]
fn a_batch_without_file_access_writes_no_file_and_journals_it() {
    let dir = vectorcraft_testkit::TempDir::new("journal-batch-nofiles");
    let path = dir.join("a.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let rect = json!({"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 50, "height": 40}});
    let save = json!({"command": "document.save", "params": {"path": path}});
    let nodes = s.doc().unwrap().doc.node_count();
    assert!(s.execute("command.batch", &json!({"commands": [rect, save], "fileAccess": false})).is_err());
    assert!(!dir.join("a.vectorcraft").exists(), "no file is written");
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes, "the batch rolls back");
    let e = s.execute("command.batch", &json!({"commands": [rect], "fileAccess": "no"})).unwrap_err();
    assert!(e.to_string().contains("fileAccess"), "{e}");
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes, "a bad value runs no step");
    s.execute("command.batch", &json!({"commands": [rect], "fileAccess": false})).unwrap();
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &p["fileAccess"]), ("command.batch", &json!(false)));
    assert_eq!(s.journal_for_action(0).last().unwrap().1["fileAccess"], json!(false));
}

/// Step restrictions survive replay and cannot relax a batch restriction. Invalid flags roll back.
#[test]
fn batch_step_execution_restrictions_are_preserved() {
    let dir = vectorcraft_testkit::TempDir::new("batch-step-options");
    let path = dir.join("saved.vectorcraft");
    for option in ["fileAccess", "requireSavePath"] {
        let restricted = option == "requireSavePath";
        for outer_restricted in [false, true] {
            for step_restricted in [false, true] {
                let mut s = Session::new();
                s.execute("file.new", &json!({})).unwrap();
                let before = s.doc().unwrap().doc.clone();
                let save_params = if option == "fileAccess" { json!({"path": path}) } else { json!({}) };
                let mut batch = json!({"commands": [
                    {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 50, "height": 40}},
                    {"command": "document.save", "params": save_params, option: if step_restricted { restricted } else { !restricted }}
                ], option: if outer_restricted { restricted } else { !restricted }});
                let refused = outer_restricted || step_restricted;
                assert_eq!(s.execute("command.batch", &batch).is_err(), refused, "{batch}");
                if refused {
                    assert_eq!(s.doc().unwrap().doc, before, "a refused save rolls back the artwork");
                    assert!(!path.exists(), "a refused save writes no file");
                } else {
                    if path.exists() {
                        std::fs::remove_file(&path).unwrap();
                    }
                    let replay = replayed(&s);
                    assert_eq!(replay.doc().unwrap().doc, s.doc().unwrap().doc, "step flags replay");
                    assert_eq!(path.exists(), option == "fileAccess");
                    if path.exists() {
                        std::fs::remove_file(&path).unwrap();
                    }
                }
                batch["commands"][1][option] = json!("invalid");
                let before = s.doc().unwrap().doc.clone();
                assert!(s.execute("command.batch", &batch).unwrap_err().to_string().contains(option));
                assert_eq!(s.doc().unwrap().doc, before, "invalid flags roll back earlier steps");
            }
        }
    }
}

#[test]
fn a_batch_step_records_what_it_took_from_the_preferences() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.prefs.scale_strokes = true;
    let steps = json!([
        {"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 50, "height": 40}},
        {"command": "stroke.set", "params": {"weight": 2}},
        {"command": "object.scale", "params": {"sx": 300}},
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    let p = &s.journal.last().unwrap().1;
    assert_eq!(
        p["commands"][2]["params"],
        json!({
            "sx": 300, "strokes": true, "symbolArtStrokes": false, "corners": false, "basis": "page", "pivot": "page",
            "guideBox": true, "guideLines": true
        })
    );
    // Replayed with other preferences, the scale still scales the stroke.
    let r = replayed(&s);
    assert!(!r.prefs.scale_strokes);
    let doc = |s: &Session| serde_json::to_value(&*s.doc().unwrap().doc).unwrap();
    assert_eq!(doc(&r), doc(&s));
}

/// A document of three artboards with a rectangle on the second, the Artboard tool chosen and that
/// artboard selected → the journal's length, where the entries under test start.
fn second_artboard_selected(s: &mut Session) -> usize {
    s.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 300, "height": 100})).unwrap();
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 100, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 1010, "y": 10, "width": 100, "height": 50})).unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("artboard", crate::tooling::ViewInfo::default()).unwrap();
    s.set_tool_option("selected", &json!([1]));
    s.journal.len()
}

/// A new session's Artboard tool has nothing selected, so a replay of a command that took its
/// artboards from the selection acts on the artboards it recorded, and an action does not keep them.
#[test]
fn artboard_commands_record_the_selected_artboards_for_a_replay_and_not_for_an_action() {
    for (id, params, recorded, action) in [
        ("artboard.switchOrientation", json!({}), json!({"selectedArtboards": [1], "scaleArt": false}), json!({"scaleArt": false})),
        ("artboard.rename", json!({"name": "Back"}), json!({"name": "Back", "selectedArtboards": [1]}), json!({"name": "Back"})),
        (
            "artboard.duplicate",
            json!({}),
            json!({"selectedArtboards": [1], "art": true, "lockedAndHidden": false}),
            json!({"art": true, "lockedAndHidden": false}),
        ),
        (
            "artboard.cut",
            json!({}),
            json!({"selectedArtboards": [1], "art": true, "lockedAndHidden": false}),
            json!({"art": true, "lockedAndHidden": false}),
        ),
        (
            "artboard.copy",
            json!({}),
            json!({"selectedArtboards": [1], "art": true, "lockedAndHidden": false}),
            json!({"art": true, "lockedAndHidden": false}),
        ),
    ] {
        let mut s = Session::new();
        let start = second_artboard_selected(&mut s);
        s.execute(id, &params).unwrap();
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), recorded), "{id}");
        assert_eq!(s.journal_for_action(start), [(id.to_string(), action)], "{id}");
        assert_eq!(documents(&replayed(&s)), documents(&s), "{id}");
    }
}

/// A copy of the artboard the tool had selected replays as a copy of that artboard: what it pastes
/// is the same.
#[test]
fn a_replayed_artboard_copy_pastes_the_selected_artboard() {
    let mut s = Session::new();
    second_artboard_selected(&mut s);
    s.execute("artboard.copy", &json!({})).unwrap();
    s.execute("artboard.switchOrientation", &json!({"index": 0})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 4);
    assert_eq!(documents(&replayed(&s)), documents(&s));
}

/// The artboards a call names are recorded as given and stay in an action, and a batch step records
/// the selected ones in its own params.
#[test]
fn artboard_commands_keep_a_named_artboard_and_note_a_batch_steps_artboards() {
    let mut s = Session::new();
    let start = second_artboard_selected(&mut s);
    s.execute("artboard.switchOrientation", &json!({"index": 0})).unwrap();
    assert_eq!(s.journal.last().unwrap().1, json!({"index": 0, "scaleArt": false}));
    s.execute("artboard.duplicate", &json!({"indices": [0]})).unwrap();
    assert_eq!(s.journal.last().unwrap().1, json!({"indices": [0], "art": true, "lockedAndHidden": false}));
    let steps = json!([{"command": "artboard.switchOrientation", "params": {}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    assert_eq!(s.journal.last().unwrap().1["commands"][0]["params"], json!({"selectedArtboards": [1], "scaleArt": false}));
    assert_eq!(documents(&replayed(&s)), documents(&s));
    let action = s.journal_for_action(start);
    assert_eq!(action[0].1, json!({"index": 0, "scaleArt": false}));
    assert_eq!(action[1].1, json!({"indices": [0], "art": true, "lockedAndHidden": false}));
    assert_eq!(action[2].1["commands"][0]["params"], json!({"scaleArt": false}));
}

/// A recorded `selectedArtboards` goes ahead of the tool's selection, gives way to a named artboard,
/// and is checked as `indices` is.
#[test]
fn artboard_commands_read_the_recorded_selected_artboards() {
    let mut s = Session::new();
    second_artboard_selected(&mut s);
    let run = |s: &mut Session, p| s.execute("artboard.switchOrientation", &p).map(|r| r["switched"].clone());
    assert_eq!(run(&mut s, json!({"selectedArtboards": [2]})).unwrap(), json!([2]));
    assert_eq!(run(&mut s, json!({"selectedArtboards": [2], "index": 0})).unwrap(), json!([0]));
    for bad in [json!([9]), json!([]), json!("1"), json!(null)] {
        assert!(run(&mut s, json!({ "selectedArtboards": bad })).is_err(), "{bad}");
    }
}

/// A Cut or Copy with the Artboard tool replays on the artboards it took in a new session, where
/// another tool is chosen: with nothing selected there, and with an object selected that a Cut or
/// Copy of objects would take. What it pastes is the same.
#[test]
fn edit_copy_and_cut_with_the_artboard_tool_replay_on_its_artboards() {
    for id in ["edit.copy", "edit.cut"] {
        for select in ["select.all", "select.none"] {
            let mut s = Session::new();
            second_artboard_selected(&mut s);
            s.execute(select, &json!({})).unwrap();
            s.execute(id, &json!({})).unwrap();
            let boards = if id == "edit.cut" { 2 } else { 3 };
            assert_eq!(s.doc().unwrap().doc.artboards.len(), boards, "{id} after {select}");
            assert_eq!(documents(&replayed(&s)), documents(&s), "{id} after {select}");
            let entry = s.journal.last().unwrap().clone();
            s.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().doc.artboards.len(), boards + 1, "{id} after {select}");
            let r = replayed(&s);
            assert_ne!(r.tool_id(), "artboard");
            assert_eq!(documents(&r), documents(&s), "{id} after {select}");
            assert_eq!(entry, (id.to_string(), json!({"selectedArtboards": [1], "art": true, "lockedAndHidden": false})), "{id} after {select}");
        }
    }
}

/// A Copy after a Paste takes the pasted artboards, which the Artboard tool selected, and so does its
/// replay, though `edit.paste` selects nothing in a new session's tool.
#[test]
fn edit_copy_after_a_paste_with_the_artboard_tool_replays_on_the_pasted_artboards() {
    let mut s = Session::new();
    second_artboard_selected(&mut s);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(s.journal.last().unwrap().1, json!({"selectedArtboards": [3], "art": true, "lockedAndHidden": false}));
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 5);
    assert_eq!(documents(&replayed(&s)), documents(&s));
}

/// A recorded action keeps `edit.copy` and `edit.cut` as given, so when it plays they follow the tool
/// chosen then, and a batch step records and leaves out the same values. The locked-art preference
/// that the Artboard tool's copy notes stays in the action.
#[test]
fn edit_copy_and_cut_with_the_artboard_tool_record_nothing_for_an_action() {
    for id in ["edit.copy", "edit.cut"] {
        let mut s = Session::new();
        let start = second_artboard_selected(&mut s);
        s.execute(id, &json!({})).unwrap();
        let action = s.journal_for_action(start);
        assert_eq!(action, [(id.to_string(), json!({"lockedAndHidden": false}))], "{id}");
        let mut played = Session::new();
        played.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
        played.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
        played.execute(id, &action[0].1).unwrap();
        assert_eq!(played.doc().unwrap().doc.artboards.len(), 1, "{id}");
        assert!(played.clipboard.artboards.is_empty(), "{id}");
        assert_eq!(played.clipboard.nodes.len(), 1, "{id}");

        let mut s = Session::new();
        let start = second_artboard_selected(&mut s);
        let steps = json!([{"command": id, "params": {}}, {"command": "edit.paste", "params": {}}]);
        s.execute("command.batch", &json!({ "commands": steps })).unwrap();
        assert_eq!(
            s.journal.last().unwrap().1["commands"][0]["params"],
            json!({"selectedArtboards": [1], "art": true, "lockedAndHidden": false}),
            "{id}"
        );
        assert_eq!(documents(&replayed(&s)), documents(&s), "{id}");
        assert_eq!(s.journal_for_action(start)[0].1["commands"][0]["params"], json!({"lockedAndHidden": false}), "{id}");
    }
}

/// Without the Artboard tool, Cut and Copy of objects record nothing more than they did.
#[test]
fn edit_copy_and_cut_of_objects_record_their_params_as_given() {
    for id in ["edit.copy", "edit.cut"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
        s.execute(id, &json!({})).unwrap();
        assert_eq!(s.journal.last().unwrap(), &(id.to_string(), json!({})), "{id}");
        assert!(s.clipboard.artboards.is_empty(), "{id}");
        assert_eq!(documents(&replayed(&s)), documents(&s), "{id}");
    }
}

/// A recorded `selectedArtboards` needs only a document and is checked as `indices` is, as are `art`
/// and the rule that a cut leaves one artboard. A failed call changes neither the document nor the
/// clipboard.
#[test]
fn edit_copy_and_cut_read_the_recorded_artboards() {
    for id in ["edit.copy", "edit.cut"] {
        assert!(matches!(Session::new().execute(id, &json!({"selectedArtboards": [0]})), Err(crate::EngineError::Disabled(..))));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
        s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 300, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 1010, "y": 10, "width": 100, "height": 50})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        assert!(matches!(s.execute(id, &json!({})), Err(crate::EngineError::Disabled(..))), "{id}");
        let before = documents(&s);
        for (bad, want) in [
            (json!({"selectedArtboards": [9]}), "no such artboard"),
            (json!({"selectedArtboards": []}), "`selectedArtboards` must be a non-empty list of artboard indices"),
            (json!({"selectedArtboards": "1"}), "`selectedArtboards` must be a list of artboard indices"),
            (json!({"selectedArtboards": null}), "`selectedArtboards` must be a list of artboard indices"),
            (json!({"selectedArtboards": [1, "0"]}), "`selectedArtboards` must contain whole numbers"),
            (json!({"selectedArtboards": [1, -1]}), "`selectedArtboards` must contain whole numbers"),
            (json!({"selectedArtboards": [1], "art": "yes"}), "`art` must be true or false"),
        ] {
            let err = s.execute(id, &bad).unwrap_err().to_string();
            assert!(err.ends_with(want), "{id} {bad}: {err}");
            assert!(err.contains(id) || want == "no such artboard", "{id} {bad}: {err}");
            assert_eq!(documents(&s), before, "{id} {bad}");
            assert!(s.clipboard.artboards.is_empty(), "{id} {bad}");
        }
        s.execute(id, &json!({"selectedArtboards": [1], "art": false})).unwrap();
        assert_eq!(s.clipboard.artboards.len(), 1, "{id}");
        assert!(s.clipboard.nodes.is_empty(), "{id}");
        assert_eq!(s.journal.last().unwrap().1, json!({"selectedArtboards": [1], "art": false}), "{id}");
        // Objects selected, `art` is still checked.
        s.execute("select.all", &json!({})).unwrap();
        let err = s.execute(id, &json!({"art": "yes"})).unwrap_err().to_string();
        assert!(err.contains(id), "{id}: {err}");
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
    assert!(s.execute("edit.cut", &json!({"selectedArtboards": [0]})).is_err());
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
}

/// `artboard.duplicate` and the cut and copy record the tool's Move/Copy Artwork option: replayed in
/// a new session, where the option is on, the art stays behind as it did.
#[test]
fn artboard_commands_record_the_tools_move_art_option() {
    for id in ["artboard.duplicate", "artboard.cut", "artboard.copy", "edit.cut", "edit.copy"] {
        let mut s = Session::new();
        second_artboard_selected(&mut s);
        s.set_tool_option("moveArt", &json!(false));
        s.execute(id, &json!({})).unwrap();
        assert_eq!(s.journal.last().unwrap().1["art"], json!(false), "{id}");
        assert_eq!(documents(&replayed(&s)), documents(&s), "{id}");
    }
}

/// `artboard.switchOrientation` records the tool's Scale Artwork option: replayed in a new session,
/// where it is off, the art scales as it did.
#[test]
fn artboard_switch_orientation_records_the_tools_scale_art_option() {
    let mut s = Session::new();
    second_artboard_selected(&mut s);
    s.set_tool_option("scaleArt", &json!(true));
    s.execute("artboard.switchOrientation", &json!({})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["scaleArt"], json!(true));
    assert_eq!(documents(&replayed(&s)), documents(&s));
}

/// `artboard.switchOrientation` records whether locked and hidden art goes along: replayed in a new
/// session, where the preference is off, the locked art scales as it did.
#[test]
fn artboard_switch_orientation_records_whether_locked_art_goes_along() {
    let mut s = Session::new();
    second_artboard_selected(&mut s);
    let r = s.execute("shape.rectangle", &json!({"x": 1150, "y": 10, "width": 100, "height": 50})).unwrap();
    s.execute("layer.setProps", &json!({"ids": [r["id"]], "locked": true})).unwrap();
    s.prefs.move_locked_with_artboard = true;
    s.set_tool_option("scaleArt", &json!(true));
    s.execute("artboard.switchOrientation", &json!({})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["lockedAndHidden"], json!(true));
    let r = replayed(&s);
    assert!(!r.prefs.move_locked_with_artboard);
    assert_eq!(documents(&r), documents(&s));
    // The params' own values win over the preferences.
    let mut t = Session::new();
    second_artboard_selected(&mut t);
    t.prefs.move_locked_with_artboard = true;
    t.execute("artboard.switchOrientation", &json!({"scaleArt": true, "lockedAndHidden": false})).unwrap();
    assert_eq!(t.journal.last().unwrap().1["lockedAndHidden"], json!(false));
    assert!(t.execute("artboard.switchOrientation", &json!({"strokes": "yes"})).is_err());
}

/// `artboard.convertToArtboards` records the offset it used, so a replay makes the same artboards whatever the
/// preference is then. A step saved without one plays back at the object's bounds.
#[test]
fn convert_to_artboards_records_its_offset() {
    let drawn = |offset: f64| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "created": null})).unwrap();
        s.prefs.convert_to_artboards_offset = offset;
        s.execute("shape.rectangle", &json!({"x": 1000, "y": 0, "width": 100, "height": 50})).unwrap();
        s
    };
    let mut s = drawn(12.0);
    s.execute("artboard.convertToArtboards", &json!({})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["offset"], json!(12.0));
    let r = replayed(&s);
    assert_eq!(r.prefs.convert_to_artboards_offset, 0.0);
    assert_eq!(documents(&r), documents(&s));

    let mut older = drawn(12.0);
    older.set_replaying(true);
    older.execute("artboard.convertToArtboards", &json!({})).unwrap();
    assert_eq!(older.doc().unwrap().doc.artboards[1].rect, craft_geom::Rect::new(1000.0, 0.0, 1100.0, 50.0));
}

#[test]
fn a_batch_that_opens_a_new_document_is_journaled_and_replays() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let steps = json!([rect_step(10), {"command": "file.new", "params": {"width": 300, "height": 200}}, rect_step(50), rect_step(90)]);
    s.execute("command.batch", &json!({"label": "Two documents", "commands": steps})).unwrap();
    // The steps before the new document stay in the first one and the rest go in the new one: one
    // undo step in each, nothing left in progress.
    assert_eq!(s.documents().len(), 2);
    assert_eq!(s.active_index(), Some(1));
    for (st, objects) in s.documents().iter().zip([1, 2]) {
        assert_eq!(st.doc.node_count(), 1 + objects);
        assert_eq!(st.history.undo.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["Two documents"]);
        assert!(st.interaction.is_none());
    }
    // The batch is journaled, with the new document's date, and replays to the same documents.
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!(id, "command.batch");
    assert!(p["commands"][1]["params"]["created"].is_i64(), "{p}");
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());
    // Undo in the new document takes its part of the batch back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node_count(), 1);
}

#[test]
fn a_failed_batch_closes_the_documents_it_opened_and_restores_the_ones_it_closed() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    let (before, active, journal, next) = (documents(&s), s.active_index(), s.journal.len(), s.peek_untitled());
    let steps = json!([
        rect_step(10),
        {"command": "file.close", "params": {}},
        rect_step(30),
        {"command": "file.new", "params": {}},
        rect_step(50),
        {"command": "no.such.command", "params": {}},
    ]);
    let e = s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert!(e.to_string().contains("batch step 5"), "{e}");
    assert_eq!(documents(&s), before);
    assert_eq!(s.active_index(), active);
    assert_eq!(s.journal.len(), journal, "a failed batch isn't journaled");
    assert_eq!(s.peek_untitled(), next, "the next new document keeps its name");
    assert!(s.documents().iter().all(|d| d.interaction.is_none()));
    assert_eq!(s.documents()[1].history.undo.len(), 1, "only the ellipse drawn before the batch");
}

#[test]
fn a_failed_batch_brings_back_a_document_it_reverted() {
    let dir = vectorcraft_testkit::TempDir::new("journal-batch");
    let path = dir.join("revert.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("document.save", &json!({"path": path, "modified": null})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    let (before, revision) = (documents(&s), s.doc().unwrap().revision);
    let steps = json!([rect_step(10), {"command": "file.revert", "params": {}}, rect_step(30), {"command": "no.such.command"}]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    assert_eq!(documents(&s), before, "the unsaved ellipse is back");
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), 1);
    assert!(st.is_dirty() && st.interaction.is_none());
    assert!(st.revision > revision, "the restored document redraws");
}

#[test]
fn a_failed_batch_gives_back_the_highlighted_rows_and_the_current_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    // A step that highlights the layer's row, then one that fails: the highlight goes back too.
    let steps = json!([{"command": "layer.setCurrent", "params": {"id": layer.0}}, {"command": "no.such.command"}]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    assert!(s.doc().unwrap().layer_rows.is_empty(), "no row stays highlighted");
    assert_eq!(s.doc().unwrap().active_layer, Some(layer));
    // So Collect in New Layer acts on the drawn rectangle, as it does when the journal is replayed
    // (a failed batch isn't journaled).
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap();
    s.execute("layer.collectInNew", &json!({})).unwrap();
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
}

/// Canceling undo groups open in two documents undoes the edits of both and drops the entries of
/// both from the journal, whichever document comes first in the list.
#[test]
fn canceling_undo_groups_in_two_documents_drops_the_edits_of_both_from_the_journal() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let objects = |s: &Session| s.documents().iter().map(|d| d.doc.node_count()).collect::<Vec<_>>();
    let before = objects(&s);
    // The first document's group begins first, and the second document's group begins after it.
    let journal = s.journal.len();
    assert!(s.set_active(0));
    s.begin_undo_group();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    assert!(s.set_active(1));
    s.begin_undo_group();
    s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
    s.end_undo_group(true);
    assert_eq!(objects(&s), before, "both documents' edits are undone");
    assert_eq!(s.journal.len(), journal, "the journal holds neither group's edits");
    assert_eq!(documents(&replayed(&s)), documents(&s));

    // The commands do the same: neither group's begin nor its edit stays in the journal.
    let journal = s.journal.len();
    for (id, p) in [
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect_step(10)["params"].clone()),
        ("document.activate", json!({"index": 1})),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect_step(50)["params"].clone()),
        ("edit.undoGroup.end", json!({"cancel": true})),
    ] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), before);
    let ids = s.journal.since(journal).iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
    assert!(!ids.iter().any(|id| matches!(*id, "edit.undoGroup.begin" | "shape.rectangle")), "{ids:?}");
    assert_eq!(ids.last(), Some(&"edit.undoGroup.end"));
}

/// Exit Symbol Editing Mode with nothing changed takes back the entering step, which puts back an older snapshot, so
/// it advances `rollbacks`; leaving after an edit adds a step and leaves it as it is.
#[test]
fn leaving_symbol_editing_advances_rollbacks_only_when_taking_back_the_entering_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    for edited in [false, true] {
        let rollbacks = s.doc().unwrap().rollbacks;
        s.execute("symbol.edit", &json!({})).unwrap();
        if edited {
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        }
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        if edited {
            assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "leaving after an edit keeps the rollback count");
        } else {
            assert!(s.doc().unwrap().rollbacks > rollbacks, "taking back the entering step advances the rollback count");
        }
    }
}

/// Discard Empty Type advances `rollbacks` when it takes back the step that made the empty text, which frees the
/// text's node ID; when it removes the text as a new step instead, it leaves the count as it is.
#[test]
fn discard_empty_type_advances_rollbacks_only_when_taking_back_the_step_that_made_the_text() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let made = s.execute("text.create", &json!({"x": 10, "y": 40, "text": ""})).unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    s.execute("text.discardEmpty", &json!({"id": made["id"]})).unwrap();
    assert!(s.doc().unwrap().rollbacks > rollbacks, "taking back the step that made the text advances the rollback count");
    let kept = s.execute("text.create", &json!({"x": 10, "y": 80, "text": ""})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    s.execute("text.discardEmpty", &json!({"id": kept["id"]})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(kept["id"].as_u64().unwrap())).is_none(), "the empty text is removed");
    assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "removing the text as a new step keeps the rollback count");
}

/// Canceling an interaction whose preview changed the document advances `rollbacks`; canceling one that changed
/// nothing leaves it as it is.
#[test]
fn interaction_cancellation_advances_rollbacks_only_when_restoring() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for previewed in [true, false] {
        let rollbacks = s.doc().unwrap().rollbacks;
        s.begin_interaction("Rectangle").unwrap();
        if previewed {
            s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
        }
        s.cancel_interaction().unwrap();
        if previewed {
            assert!(s.doc().unwrap().rollbacks > rollbacks, "a canceled preview advances the rollback count");
        } else {
            assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "a cancel with no preview keeps the rollback count");
        }
    }
}

/// A preview advances `rollbacks` when it discards earlier art and frees its node IDs, whether it
/// succeeds or fails. A failed preview also advances it when it discards an earlier document change
/// without freeing IDs. A successful preview that draws the earlier art again also advances the count.
#[test]
fn a_preview_that_discards_earlier_art_and_frees_its_ids_advances_rollbacks() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
    assert!(s.preview("unknown.command", &json!({})).is_err(), "an unknown preview command returns an error");
    assert!(s.doc().unwrap().rollbacks > rollbacks, "a failed preview after a drawn preview advances the rollback count");
    s.cancel_interaction().unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    s.begin_interaction("Rectangle").unwrap();
    assert!(s.preview("unknown.command", &json!({})).is_err(), "an unknown preview command returns an error");
    assert_eq!(s.doc().unwrap().rollbacks, rollbacks, "a failed preview with nothing previewed keeps the rollback count");
    s.cancel_interaction().unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.preview("shape.rectangle", &rect_step(30)["params"]).unwrap();
    assert_eq!(s.doc().unwrap().rollbacks, rollbacks + 1, "a preview that replaces earlier drawn art advances the rollback count");
    s.cancel_interaction().unwrap();
    let rollbacks = s.doc().unwrap().rollbacks;
    let starting_doc = s.doc().unwrap().doc.clone();
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.preview("select.set", &json!({"ids": []})).unwrap();
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &starting_doc), "a selection-only preview leaves the starting document Arc");
    assert_eq!(
        s.doc().unwrap().rollbacks,
        rollbacks + 1,
        "a preview that leaves the starting document after a drawn preview advances the rollback count"
    );
    s.cancel_interaction().unwrap();
    let kept = s.execute("shape.rectangle", &rect_step(5)["params"]).unwrap()["id"].clone();
    let rollbacks = s.doc().unwrap().rollbacks;
    let starting_doc = s.doc().unwrap().doc.clone();
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
    let steps = json!({"commands": [
        {"command": "select.set", "params": {"ids": [kept]}},
        {"command": "object.move", "params": {"dx": 5, "dy": 0}}
    ]});
    s.preview("command.batch", &steps).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &starting_doc), "the move changes the document");
    assert_eq!(s.doc().unwrap().rollbacks, rollbacks + 1, "a preview that moves art instead of drawing it advances the rollback count");
    s.cancel_interaction().unwrap();
}

/// A preview that activates another document advances rollbacks in the document whose art it discards.
#[test]
fn a_preview_that_activates_another_document_advances_only_the_source_rollbacks() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let source_rollbacks = s.documents()[0].rollbacks;
    let destination_rollbacks = s.documents()[1].rollbacks;
    s.begin_interaction("Rectangle").unwrap();
    s.preview("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.preview("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(s.active_index(), Some(1), "the activation preview makes the destination document active");
    assert!(s.documents()[0].rollbacks > source_rollbacks, "discarding the rectangle preview advances the source document's rollback count");
    assert_eq!(s.documents()[1].rollbacks, destination_rollbacks, "the activation preview keeps the destination document's rollback count unchanged");
}

/// A cancel drops only the canceled groups' own entries from the journal: an edit made in another
/// document while a group was open stays in that document and in the journal.
#[test]
fn canceling_undo_groups_keeps_the_journal_entries_made_outside_them() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let objects = |s: &Session| s.documents().iter().map(|d| d.doc.node_count()).collect::<Vec<_>>();
    let before = objects(&s);
    // The second document's rectangle at 30 is drawn between the two groups and belongs to neither.
    for (id, p) in [
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect_step(10)["params"].clone()),
        ("document.activate", json!({"index": 1})),
        ("shape.rectangle", rect_step(30)["params"].clone()),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect_step(50)["params"].clone()),
        ("edit.undoGroup.end", json!({"cancel": true})),
    ] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), vec![before[0], before[1] + 1], "only the groups' edits are undone");
    let ids = s.journal.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
    assert_eq!(ids.iter().filter(|id| **id == "shape.rectangle").count(), 1, "{ids:?}");
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());

    // With one group open, a rectangle drawn in the other document stays in the journal too. A live
    // drag committed in the group goes with the group, and one committed in the other document stays.
    let before = objects(&s);
    let opacity = |s: &mut Session, opacity: i32| {
        s.begin_interaction("Opacity").unwrap();
        s.preview("transparency.set", &json!({ "opacity": opacity })).unwrap();
        s.commit_interaction().unwrap();
    };
    for (id, p) in
        [("document.activate", json!({"index": 0})), ("edit.undoGroup.begin", json!({})), ("shape.rectangle", rect_step(10)["params"].clone())]
    {
        s.execute(id, &p).unwrap();
    }
    opacity(&mut s, 50);
    for (id, p) in [("document.activate", json!({"index": 1})), ("shape.rectangle", rect_step(70)["params"].clone())] {
        s.execute(id, &p).unwrap();
    }
    opacity(&mut s, 40);
    for (id, p) in [("document.activate", json!({"index": 0})), ("edit.undoGroup.end", json!({"cancel": true}))] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), vec![before[0], before[1] + 1]);
    let opacities = s.journal.iter().filter(|(id, _)| id == "transparency.set").map(|(_, p)| p["opacity"].clone()).collect::<Vec<_>>();
    assert_eq!(opacities, vec![json!(40)]);
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());

    // A batch that edits the group's document and then switches documents goes with the group, and
    // only its switch stays, so the rectangle drawn after it replays in the second document.
    let before = objects(&s);
    let steps = json!([rect_step(90), {"command": "document.activate", "params": {"index": 1}}]);
    for (id, p) in [
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("command.batch", json!({ "commands": steps })),
        ("shape.rectangle", rect_step(110)["params"].clone()),
        ("edit.undoGroup.end", json!({"cancel": true})),
    ] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), vec![before[0], before[1] + 1]);
    assert!(!s.journal.iter().any(|(id, _)| id == "command.batch"));
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());

    // So does a batch that opens the group itself before it switches documents.
    let before = objects(&s);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let steps = json!([{"command": "edit.undoGroup.begin"}, rect_step(130), {"command": "document.activate", "params": {"index": 1}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    s.end_undo_group(true);
    assert_eq!(objects(&s), before);
    assert!(!s.journal.iter().any(|(id, _)| id == "command.batch"));
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());
}

/// An undo group begun with an owner ends only for that owner. A command that names an owner and ends no group is not
/// journaled.
#[test]
fn an_undo_group_with_an_owner_ends_for_that_owner_only() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let before = s.doc().unwrap().doc.node_count();
    let begun = s.execute("edit.undoGroup.begin", &json!({"label": "Batch", "owner": "a"})).unwrap();
    let number = begun["number"].as_u64().expect("the number of the group");
    assert_eq!(begun, json!({"began": true, "number": number}));
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    let journal = s.journal.len();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "b"})).unwrap(), json!({"ended": false}));
    assert_eq!((s.undo_group_owner(), s.journal.len()), (Some("a"), journal), "the group of `a` stays open");
    s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap(), json!({"ended": true, "closed": [number]}));
    assert_eq!(s.undo_group_owner(), None);
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap(), json!({"ended": false}), "no group is open");
    assert_eq!(documents(&replayed(&s)), documents(&s));
    assert_eq!(s.doc().unwrap().doc.node_count(), before + 2);
    assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Batch");
    assert_eq!(s.doc().unwrap().doc.node_count(), before, "both rectangles are one undo step");
}

/// While an undo group is open, a begin with an owner begins none: the edits belong to the open group, and the end with that
/// owner leaves the group open.
#[test]
fn a_begin_with_an_owner_joins_the_undo_group_that_is_open() {
    for open in [json!({"label": "Mine"}), json!({"label": "Mine", "owner": "a"})] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"created": null})).unwrap();
        let before = s.doc().unwrap().doc.node_count();
        s.execute("edit.undoGroup.begin", &open).unwrap();
        s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
        let joined = s.execute("edit.undoGroup.begin", &json!({"label": "Batch", "owner": "b"})).unwrap();
        assert_eq!(joined["began"], false, "{open}");
        s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap();
        assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "b"})).unwrap(), json!({"ended": false}), "{open}");
        s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
        s.execute("edit.undoGroup.end", &json!({"owner": open["owner"]})).unwrap();
        assert_eq!(documents(&replayed(&s)), documents(&s), "{open}");
        assert_eq!(s.doc().unwrap().doc.node_count(), before + 3, "{open}");
        assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Mine", "{open}");
        assert_eq!(s.doc().unwrap().doc.node_count(), before, "{open}: the three rectangles are one undo step");
    }
}

/// While something else makes a step in the active document, such as a number that the user drags, a begin with an owner
/// begins no group: its edits belong to that step, and the end with that owner leaves the step open.
#[test]
fn a_begin_with_an_owner_joins_the_step_that_is_made_in_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let before = s.doc().unwrap().doc.node_count();
    let scope = s.begin_undo_scope().unwrap();
    let owner = json!({"owner": "batch"});
    assert_eq!(s.execute("edit.undoGroup.begin", &owner).unwrap()["began"], false);
    assert_eq!(s.undo_group_owner(), None);
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &owner).unwrap(), json!({"ended": false}));
    s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap();
    s.end_undo_scope(scope, false);
    assert_eq!(s.doc().unwrap().doc.node_count(), before + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node_count(), before);
}

/// A begin with an owner beside a step that is made in the active document gives the number of a group for the documents that
/// are opened while that step is open. The edits in each are one undo step with the label of the begin, and the end with that
/// owner closes it and leaves the step open. The edits in the step's own document belong to the step.
#[test]
fn a_begin_beside_a_step_groups_the_edits_in_the_documents_opened_meanwhile() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    let begun = s.execute("edit.undoGroup.begin", &json!({"owner": "batch", "label": "Batch"})).unwrap();
    let [number, drag] = ["number", "joined"].map(|key| begun[key].as_u64().unwrap());
    assert_eq!(begun, json!({"began": false, "joined": drag, "number": number}));
    assert_ne!(number, drag);
    assert_eq!(s.undo_group_owner(), None, "no document is open in the group yet");
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    for n in [1, 2] {
        s.execute("file.new", &json!({"created": null})).unwrap();
        assert_eq!(s.undo_group_owner(), Some("batch"));
        for x in [10, 30] {
            s.execute("shape.rectangle", &rect_step(x)["params"]).unwrap();
        }
        assert!(s.documents()[n].undo_group.is_some(), "document {n}");
    }
    // In one of those documents, another client joins the group, and in the document of the step the step.
    let other = json!({"owner": "other"});
    assert_eq!(s.execute("edit.undoGroup.begin", &other).unwrap(), json!({"began": false, "joined": number}));
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(s.execute("edit.undoGroup.begin", &other).unwrap(), json!({"began": false, "joined": drag}));
    assert_eq!(s.execute("edit.undoGroup.end", &other).unwrap(), json!({"ended": false}));

    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "batch"})).unwrap(), json!({"ended": true, "closed": [number]}));
    assert_eq!(undo_groups(&s), (None, vec![true, false, false]), "the step goes on");
    let labels = |s: &Session, n: usize| s.documents()[n].history.undo.iter().map(|step| step.label.clone()).collect::<Vec<_>>();
    assert_eq!((labels(&s, 1), labels(&s, 2)), (vec!["Batch".to_string()], vec!["Batch".to_string()]));
    s.end_undo_scope(scope, false);
    assert_eq!(labels(&s, 0).len(), 1);

    // The journal has the begin once, after the command that made the first of those documents, and playback gives each of
    // them the same undo step.
    let ids: Vec<_> = s.journal.iter().map(|(id, _)| id.as_str()).collect();
    let begins: Vec<_> = (0..ids.len()).filter(|&n| ids[n] == "edit.undoGroup.begin").collect();
    assert_eq!(begins.len(), 1, "{ids:?}");
    assert_eq!(ids[begins[0] - 1], "file.new", "{ids:?}");
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    for n in [1, 2] {
        assert_eq!(labels(&r, n), labels(&s, n), "document {n}");
    }
}

/// When one command opens two documents in the group that was begun beside a step, playback of the journal opens the group in
/// both of them, so the edits made in each are one undo step there too. An end without an owner gives the number of that group
/// also when no document has opened in it.
#[test]
fn playback_opens_a_group_begun_beside_a_step_in_each_document_of_a_batch() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("edit.undoGroup.begin", &json!({"owner": "batch", "label": "Batch"})).unwrap();
    let new = json!({"command": "file.new", "params": {"created": null}});
    let activate = |index: usize| json!({"command": "document.activate", "params": {"index": index}});
    s.execute("command.batch", &json!({"commands": [new, new, activate(0)]})).unwrap();
    for index in [1, 2] {
        s.execute("command.batch", &json!({"commands": [activate(index), rect_step(10)]})).unwrap();
        s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap();
    }
    s.execute("edit.undoGroup.end", &json!({"owner": "batch"})).unwrap();
    s.end_undo_scope(scope, false);
    let r = replayed(&s);
    for s in [&s, &r] {
        assert!(s.documents()[0].history.undo.is_empty());
        for n in [1, 2] {
            let labels: Vec<_> = s.documents()[n].history.undo.iter().map(|step| step.label.clone()).collect();
            assert_eq!(labels, ["Batch"], "document {n}");
        }
    }
    let begins: Vec<_> = s.journal.iter().filter(|(id, _)| id == "edit.undoGroup.begin").map(|(_, p)| &p["documents"]).collect();
    assert_eq!(begins, [&json!([1, 2])]);
    assert!(s.journal_for_action(0).iter().all(|(id, _)| id != "edit.undoGroup.begin"), "an action names no open documents");

    let scope = s.begin_undo_scope().unwrap();
    let begun = s.execute("edit.undoGroup.begin", &json!({"owner": "batch"})).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({})).unwrap(), json!({"closed": [begun["number"], begun["joined"]]}));
    s.end_undo_scope(scope, false);

    // A group that held a document stays open after that document closed and the step is over, as it does in playback.
    let scope = s.begin_undo_scope().unwrap();
    s.execute("edit.undoGroup.begin", &json!({"owner": "late"})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.end_undo_scope(scope, false);
    assert_eq!((s.undo_group_owner(), replayed(&s).undo_group_owner()), (Some("late"), Some("late")));
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "late"})).unwrap()["ended"], true);
    assert_eq!(replayed(&s).undo_group_owner(), None);

    // A batch keeps its begin in an action, without the documents of this session.
    let from = s.journal.len();
    s.execute("command.batch", &json!({"commands": [{"command": "edit.undoGroup.begin", "params": {"documents": [1]}}]})).unwrap();
    assert_eq!(s.journal_for_action(from)[0].1["commands"][0]["params"], json!({}));
}

/// The group that a begin gives beside a step takes in nothing once that step is over, when no document was opened in it: a
/// document opened after that has undo steps of its own, and the next begin with an owner begins a group of its own. The end
/// with the first owner closes nothing. A document that is active without a step is added to the group while the step is open.
#[test]
fn a_group_beside_a_step_ends_with_the_step_when_it_holds_no_document() {
    for (next, owner) in [("file.new", None), ("edit.undoGroup.begin", Some("other"))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"created": null})).unwrap();
        let scope = s.begin_undo_scope().unwrap();
        let number = s.execute("edit.undoGroup.begin", &json!({"owner": "batch"})).unwrap()["number"].clone();
        let asked = json!({ "joined": number });
        assert_eq!(s.execute("edit.undoGroup.begin", &asked).unwrap()["open"], true, "{next}");
        s.end_undo_scope(scope, false);
        assert_eq!(s.execute("edit.undoGroup.begin", &asked).unwrap()["open"], false, "{next}");
        let params = if next == "file.new" { json!({"created": null}) } else { json!({"owner": "other"}) };
        let reply = s.execute(next, &params).unwrap();
        if owner.is_some() {
            assert_eq!(reply["began"], true, "{reply}");
        }
        assert_eq!(s.undo_group_owner(), owner, "{next}");
        assert_eq!(s.doc().unwrap().undo_group.is_some(), owner.is_some(), "{next}");
        assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "batch"})).unwrap(), json!({"ended": false}), "{next}");
        assert_eq!(s.undo_group_owner(), owner, "{next}");
    }

    let mut s = Session::new();
    for _ in 0..2 {
        s.execute("file.new", &json!({"created": null})).unwrap();
    }
    let scope = s.begin_undo_scope().unwrap();
    let begin = json!({"owner": "batch"});
    let number = s.execute("edit.undoGroup.begin", &begin).unwrap()["number"].clone();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(s.execute("edit.undoGroup.begin", &begin).unwrap(), json!({"began": false, "joined": number, "added": true}));
    assert_eq!(undo_groups(&s), (Some("batch"), vec![true, true]));
    assert_eq!(s.execute("edit.undoGroup.end", &begin).unwrap(), json!({"ended": true, "closed": [number]}));
    assert_eq!(undo_groups(&s), (None, vec![false, true]), "the step goes on");
    s.end_undo_scope(scope, false);
}

/// A panel's live preview in the active document, such as that of a number field, is a step that is being made too: a begin
/// with an owner begins no group, and the preview stays an undo step of its own. Typing is no such step, and neither is
/// the interaction that a batch runs its steps in.
#[test]
fn a_begin_with_an_owner_begins_no_group_during_a_live_preview() {
    let begin = json!({"owner": "batch"});
    for (label, began) in [("Opacity", false), ("Typing", true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"created": null})).unwrap();
        s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
        s.begin_interaction(label).unwrap();
        s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
        assert_eq!(s.execute("edit.undoGroup.begin", &begin).unwrap()["began"], began, "{label}");
        assert_eq!(s.undo_group_owner(), began.then_some("batch"), "{label}");
    }

    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Opacity").unwrap();
    s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("edit.undoGroup.begin", &begin).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the preview is one undo step");
    let batch = json!({"commands": [{"command": "edit.undoGroup.begin", "params": begin}, rect_step(30)]});
    assert_eq!(s.execute("command.batch", &batch).unwrap()["results"][0]["began"], true);
    assert_eq!(s.undo_group_owner(), Some("batch"));
}

/// A begin with an owner in a document that was open before the group of another owner began adds the document to that group,
/// alone and as a step of a batch: the edits there are one undo step, which ends with the group. The journal plays this
/// again. A further begin there adds nothing and is not journaled.
#[test]
fn a_begin_with_an_owner_adds_an_earlier_document_to_the_open_undo_group() {
    for batch in [false, true] {
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({"created": null})).unwrap();
        }
        let group = s.execute("edit.undoGroup.begin", &json!({"label": "Mine", "owner": "a"})).unwrap()["number"].clone();
        s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let before = s.doc().unwrap().doc.node_count();
        assert_eq!(undo_groups(&s), (Some("a"), vec![false, true]), "batch: {batch}");

        let begin = json!({"label": "Batch", "owner": "b"});
        let reply = if batch {
            let steps = json!({"commands": [{"command": "edit.undoGroup.begin", "params": begin}]});
            s.execute("command.batch", &steps).unwrap()["results"][0].clone()
        } else {
            s.execute("edit.undoGroup.begin", &begin).unwrap()
        };
        assert_eq!(reply, json!({"began": false, "joined": group, "added": true}), "batch: {batch}");
        assert_eq!(undo_groups(&s), (Some("a"), vec![true, true]), "batch: {batch}");
        let journal = s.journal.len();
        assert_eq!(s.execute("edit.undoGroup.begin", &begin).unwrap(), json!({"began": false, "joined": group}), "batch: {batch}");
        assert_eq!(s.journal.len(), journal, "batch: {batch}");

        for x in [10, 30] {
            s.execute("shape.rectangle", &rect_step(x)["params"]).unwrap();
        }
        assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "b"})).unwrap(), json!({"ended": false}), "batch: {batch}");
        assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap(), json!({"ended": true, "closed": [group]}), "batch: {batch}");
        assert_eq!(s.doc().unwrap().doc.node_count(), before + 2, "batch: {batch}");
        assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Mine", "batch: {batch}");
        assert_eq!(s.doc().unwrap().doc.node_count(), before, "batch: {batch}: both rectangles are one undo step");
        assert_eq!(documents(&replayed(&s)), documents(&s), "batch: {batch}");
    }
}

/// A begin that puts the first document in a group begun beside a step plays back as the begin of that group, with the
/// owner and the name that the group has, and not with those of the client that added the document. The end of the group's
/// owner then closes it in playback too, and a later edit is an undo step of its own. In a batch that opened a document in
/// the group before, playback opens the group in that document too. A list of documents that the client gave names none of
/// them.
#[test]
fn playback_keeps_the_owner_and_name_of_a_group_that_another_begin_adds_the_first_document_to() {
    let owner_and_name = [(json!({"owner": "a", "label": "Mine"}), "Mine"), (json!({"owner": "a"}), "Rectangle")];
    for (first, name) in owner_and_name {
        for opens in [false, true] {
            let case = format!("{first}, the batch opens a document: {opens}");
            let mut s = Session::new();
            for _ in 0..2 {
                s.execute("file.new", &json!({"created": null})).unwrap();
            }
            let scope = s.begin_undo_scope().unwrap();
            let number = s.execute("edit.undoGroup.begin", &first).unwrap()["number"].clone();
            let activate = json!({"command": "document.activate", "params": {"index": 0}});
            let second = json!({"owner": "b", "label": "Theirs", "documents": []});
            let reply = if opens {
                let new = json!({"command": "file.new", "params": {"created": null}});
                let begin = json!({"command": "edit.undoGroup.begin", "params": second});
                s.execute("command.batch", &json!({"commands": [new, activate, begin]})).unwrap()["results"][2].clone()
            } else {
                s.execute("document.activate", &activate["params"]).unwrap();
                s.execute("edit.undoGroup.begin", &second).unwrap()
            };
            assert_eq!(reply, json!({"began": false, "joined": number, "added": true}), "{case}");
            let held: &[usize] = if opens { &[2, 0] } else { &[0] };
            for &index in held {
                s.execute("document.activate", &json!({ "index": index })).unwrap();
                for x in [10, 30] {
                    s.execute("shape.rectangle", &rect_step(x)["params"]).unwrap();
                }
            }
            assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "b"})).unwrap(), json!({"ended": false}), "{case}");
            assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap()["ended"], true, "{case}");
            s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
            s.end_undo_scope(scope, false);

            let r = replayed(&s);
            for (s, which) in [(&s, "live"), (&r, "playback")] {
                let labels = |n: usize| s.documents()[n].history.undo.iter().map(|step| step.label.clone()).collect::<Vec<_>>();
                assert_eq!(s.undo_group_owner(), None, "{which}: {case}");
                assert_eq!(labels(0), [name, "Rectangle"], "{which}: {case}");
                if opens {
                    assert_eq!(labels(2), [name], "{which}: {case}");
                }
            }
            assert_eq!(documents(&r), documents(&s), "{case}");
        }
    }
}

/// An end without an owner gives the numbers of all that it closed: the group that a begin opened, once for all its
/// documents, and a step that the user makes in another document. With nothing open it gives none.
#[test]
fn an_end_without_an_owner_gives_the_numbers_of_what_it_closed() {
    let begin = json!({"owner": "batch"});
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({})).unwrap(), json!({"closed": []}));
    let group = s.execute("edit.undoGroup.begin", &begin).unwrap()["number"].clone();
    s.execute("file.new", &json!({"created": null})).unwrap();
    assert_eq!(undo_groups(&s).1, [true, true], "the group holds both documents");
    assert_eq!(s.execute("edit.undoGroup.end", &json!({})).unwrap(), json!({ "closed": [group] }));

    assert!(s.begin_undo_scope().is_some());
    let drag = s.execute("edit.undoGroup.begin", &begin).unwrap()["joined"].clone();
    s.set_active(0);
    let group = s.execute("edit.undoGroup.begin", &json!({})).and_then(|_| s.execute("edit.undoGroup.begin", &begin)).unwrap()["joined"].clone();
    assert_ne!(group, drag);
    assert_eq!(s.execute("edit.undoGroup.end", &json!({})).unwrap(), json!({"closed": [group, drag]}));
    assert_eq!(undo_groups(&s), (None, vec![false, false]));
}

/// A begin with an owner that begins no group gives the number of the open group or step that its edits join. The number
/// stays the same until that one ends, and no later group or step gets it.
#[test]
fn a_begin_that_joins_an_open_step_gives_the_number_of_that_step() {
    let joined = |s: &mut Session| {
        let reply = s.execute("edit.undoGroup.begin", &json!({"owner": "batch"})).unwrap();
        assert_eq!(reply["began"], false, "{reply}");
        reply["joined"].as_u64().expect("the number of the open step")
    };
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    let mut numbers = std::collections::BTreeSet::new();

    for begin in [json!({}), json!({"owner": "a"}), json!({"owner": "a"})] {
        s.execute("edit.undoGroup.begin", &begin).unwrap();
        let group = joined(&mut s);
        s.execute("edit.undoGroup.begin", &json!({"label": "Joined"})).unwrap();
        s.execute("file.new", &json!({"created": null})).unwrap();
        s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
        assert_eq!(joined(&mut s), group, "{begin}: the group is open in the new document too");
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
        assert!(numbers.insert(group), "{begin}: {group} was another group");
    }

    // A group that begins while the user drags a number takes no edits of the document until the drag ends.
    for _ in 0..2 {
        let drag = s.begin_undo_scope().unwrap();
        let step = joined(&mut s);
        s.execute("edit.undoGroup.begin", &json!({})).unwrap();
        assert_eq!(joined(&mut s), step, "the drag goes on");
        s.end_undo_scope(drag, false);
        assert!(numbers.insert(step), "{step} was another step");
        let group = joined(&mut s);
        s.execute("edit.undoGroup.end", &json!({})).unwrap();
        assert!(numbers.insert(group), "{group} was another step");
    }

    for opacity in [50, 70] {
        s.begin_interaction("Opacity").unwrap();
        s.preview("transparency.set", &json!({"opacity": opacity})).unwrap();
        let preview = joined(&mut s);
        s.preview("transparency.set", &json!({"opacity": opacity + 1})).unwrap();
        assert_eq!(joined(&mut s), preview, "the preview goes on");
        s.commit_interaction().unwrap();
        assert!(numbers.insert(preview), "{preview} was another step");
    }
}

/// A begin with the number of a group or step says whether that one is still open, also while another document is active and
/// has a step of its own. It begins nothing and is not in the journal.
#[test]
fn a_begin_with_the_number_of_a_step_says_whether_that_step_is_open() {
    let open = |s: &mut Session, number: u64| {
        let before = (s.journal.len(), s.undo_group_owner().map(str::to_owned));
        let reply = s.execute("edit.undoGroup.begin", &json!({"joined": number})).unwrap();
        assert_eq!((s.journal.len(), s.undo_group_owner().map(str::to_owned)), before, "{reply}");
        assert_eq!(reply["began"], false, "{reply}");
        reply["open"].as_bool().expect("whether the step is open")
    };
    let joined = |s: &mut Session| s.execute("edit.undoGroup.begin", &json!({"owner": "batch"})).unwrap()["joined"].as_u64().expect("a number");
    let mut s = Session::new();
    for _ in 0..2 {
        s.execute("file.new", &json!({"created": null})).unwrap();
        s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    }

    for begun in [true, false] {
        s.set_active(0);
        let drag = if begun { None } else { s.begin_undo_scope() };
        if begun {
            s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
        }
        let first = joined(&mut s);
        assert!(open(&mut s, first), "begun: {begun}");
        s.set_active(1);
        let other = s.begin_undo_scope().unwrap();
        let second = joined(&mut s);
        assert_ne!(first, second, "begun: {begun}: the next edit belongs to the step of the active document");
        assert_eq!((open(&mut s, first), open(&mut s, second)), (true, true), "begun: {begun}");
        match drag {
            Some(drag) => s.end_undo_scope(drag, false),
            None => assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap(), json!({"ended": true, "closed": [first]})),
        }
        assert_eq!((open(&mut s, first), open(&mut s, second)), (false, true), "begun: {begun}: the first one ended");
        s.end_undo_scope(other, false);
        assert!(!open(&mut s, second), "begun: {begun}");
    }

    s.begin_interaction("Opacity").unwrap();
    s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
    let preview = joined(&mut s);
    assert!(open(&mut s, preview), "the preview goes on");
    s.active_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    let revision = s.doc().unwrap().revision;
    assert!(open(&mut s, preview), "the preview of a dialog goes on");
    assert_eq!(s.doc().unwrap().revision, revision, "the question does not set the dialog's preview aside");
    s.commit_interaction().unwrap();
    assert!(!open(&mut s, preview), "the preview is over");

    for (params, why) in [
        (json!({"joined": -1}), "must be the number"),
        (json!({"joined": "1"}), "must be the number"),
        (json!({"joined": 1, "owner": "a"}), "goes without `label`, `owner` and `documents`"),
        (json!({"joined": 1, "label": "Mine"}), "goes without `label`, `owner` and `documents`"),
    ] {
        let error = s.execute("edit.undoGroup.begin", &params).unwrap_err().to_string();
        assert!(error.contains(why), "{params}: {error}");
    }
    assert!(s.documents().iter().all(|st| st.undo_group.is_none()), "no refused begin opened a group");
}

/// A begin whose `documents` is no list of the indexes of open documents, or goes with `joined`, is an error and opens no
/// group.
#[test]
fn undo_group_begin_rejects_invalid_documents() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    for (params, why) in [
        (json!({"documents": 0}), "must be a list of document indexes"),
        (json!({"documents": [0, "0"]}), "must be a list of document indexes"),
        (json!({"documents": [-1]}), "must be a list of document indexes"),
        (json!({"documents": [0.5]}), "must be a list of document indexes"),
        (json!({"documents": [0, 1]}), "index 1 names no open document"),
        (json!({"joined": 1, "documents": [0]}), "goes without `label`, `owner` and `documents`"),
    ] {
        let error = s.execute("edit.undoGroup.begin", &params).unwrap_err().to_string();
        assert!(error.contains(why), "{params}: {error}");
        assert_eq!(undo_groups(&s), (None, vec![false]), "{params}");
    }
}

/// The end of a group with an owner closes it in the documents that were created and reopened since the begin too: the next
/// edit there is an undo step of its own.
#[test]
fn the_end_of_an_undo_group_with_an_owner_reaches_the_documents_opened_in_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let reopened = s.doc().unwrap().uid;
    s.keep_closed(None, |s| s.execute("file.close", &json!({}))).unwrap();

    let owner = json!({"owner": "batch", "label": "Batch"});
    assert_eq!(s.execute("edit.undoGroup.begin", &owner).unwrap()["began"], true);
    s.execute("file.new", &json!({"created": null})).unwrap();
    let new = s.doc().unwrap().uid;
    let before_new = s.doc().unwrap().doc.node_count();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.reopen_closed(reopened).unwrap();
    let before_reopened = s.doc().unwrap().doc.node_count();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "batch"})).unwrap()["ended"], true);

    for (uid, before) in [(new, before_new), (reopened, before_reopened)] {
        let index = s.documents().iter().position(|st| st.uid == uid).unwrap();
        s.execute("document.activate", &json!({"index": index})).unwrap();
        s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap();
        assert_eq!(s.doc().unwrap().doc.node_count(), before + 2);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node_count(), before + 1);
        assert_eq!(s.execute("edit.undo", &json!({})).unwrap()["undone"], "Batch");
        assert_eq!(s.doc().unwrap().doc.node_count(), before);
    }
}

/// A batch step that names another owner leaves the group open and is not journaled, so a cancel of the group takes the
/// selection that the batch made before that step out of the journal, with the art it selects.
#[test]
fn a_batch_step_for_another_owner_leaves_the_batchs_selection_in_the_undo_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
    let first = s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap()["id"].clone();
    s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
    let steps = json!([
        {"command": "select.set", "params": {"ids": [first]}},
        {"command": "edit.undoGroup.begin", "params": {"owner": "b"}},
        {"command": "edit.undoGroup.end", "params": {"owner": "b"}}
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    let recorded = |s: &Session| -> Vec<Value> {
        let steps = s.journal.iter().filter_map(|(_, p)| p["commands"].as_array()).flatten();
        steps.map(|step| step["command"].clone()).collect()
    };
    assert_eq!((s.undo_group_owner(), recorded(&s)), (Some("a"), vec![json!("select.set")]));
    s.execute("edit.undoGroup.end", &json!({"owner": "a", "cancel": true})).unwrap();
    assert_eq!(recorded(&s), Vec::<Value>::new(), "the selection leaves the journal with the group");
    assert_eq!(documents(&replayed(&s)), documents(&s));
}

/// The end of a group with an owner leaves open the step that something else makes in another document, such as a number
/// that the user drags: its edits before and after that end are one undo step.
#[test]
fn the_end_of_an_undo_group_with_an_owner_leaves_another_step_open() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let objects = |s: &Session| s.documents().iter().map(|d| d.doc.node_count()).collect::<Vec<_>>();
    let before = objects(&s);
    s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.execute("shape.rectangle", &rect_step(30)["params"]).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let dragged = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap()["ended"], true);
    s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
    s.end_undo_scope(dragged, false);
    assert_eq!(objects(&s), vec![before[0] + 2, before[1] + 2]);
    for index in [0, 1] {
        s.execute("document.activate", &json!({"index": index})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(objects(&s), before, "one undo in each document takes back both of its rectangles");
}

/// A batch that ends a group with an owner leaves its selection in the step that something else makes in the document, so a
/// cancel of that step takes the selection out of the journal with the art it selects.
#[test]
fn a_batch_that_ends_an_undo_group_leaves_its_selection_in_another_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let dragged = s.begin_undo_scope().unwrap();
    let first = s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap()["id"].clone();
    s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
    let steps = json!([
        {"command": "select.set", "params": {"ids": [first]}},
        {"command": "edit.undoGroup.end", "params": {"owner": "a"}}
    ]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    assert_eq!(s.undo_group_owner(), None);
    let selects = |s: &Session| s.journal.iter().filter_map(|(_, p)| p["commands"].as_array()).flatten().any(|step| step["command"] == "select.set");
    assert!(selects(&s), "the journal holds the batch's selection");
    s.end_undo_scope(dragged, true);
    assert!(!selects(&s), "the selection leaves the journal with the step");
    let replay = replayed(&s);
    assert_eq!(undo_groups(&replay), (None, vec![false, false]), "the replay ends the group too");
    assert_eq!(documents(&replay), documents(&s));
}

/// The owner of the undo group that `edit.undoGroup.begin` began in `s`, and for each document whether an undo group is open
/// in it.
fn undo_groups(s: &Session) -> (Option<&str>, Vec<bool>) {
    (s.undo_group_owner(), s.documents().iter().map(|d| d.undo_group.is_some()).collect())
}

/// A cancel of the step that something else makes in the active document, such as a number that the user drags, keeps the
/// end of an undo group in the journal, also the end in a batch. The replay then ends the group as the session did.
#[test]
fn canceling_a_step_keeps_the_end_of_an_undo_group_in_the_journal() {
    fn run(s: &mut Session, steps: &Value) {
        for step in steps.as_array().unwrap() {
            s.execute(step["command"].as_str().unwrap(), &step["params"]).unwrap();
        }
    }
    let activate = |index: usize| json!({"command": "document.activate", "params": {"index": index}});
    let batch = |steps: Value| json!({"command": "command.batch", "params": {"commands": steps}});
    let begin = json!({"command": "edit.undoGroup.begin", "params": {"owner": "a"}});
    let end = json!({"command": "edit.undoGroup.end", "params": {"owner": "a"}});
    let cancel = json!({"command": "edit.undoGroup.end", "params": {"owner": "a", "cancel": true}});
    // What runs before the step that is canceled, and what runs in it.
    let rows = [
        ("an end", json!([begin, rect_step(10), activate(0)]), json!([rect_step(30), end])),
        ("the cancel of a group without edits", json!([begin, activate(0)]), json!([rect_step(30), cancel])),
        ("an end in a batch", json!([begin, rect_step(10), activate(0)]), json!([batch(json!([rect_step(30), end]))])),
        (
            "a whole group in a batch",
            json!([activate(0)]),
            json!([rect_step(30), batch(json!([activate(1), begin, rect_step(10), activate(0), end]))]),
        ),
    ];
    for (name, before, during) in &rows {
        for joined in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"created": null})).unwrap();
            s.execute("file.new", &json!({"created": null})).unwrap();
            run(&mut s, before);
            let outer = if joined { s.begin_undo_scope() } else { None };
            if joined {
                run(&mut s, &json!([rect_step(50)]));
            }
            let canceled = s.begin_undo_scope().unwrap();
            run(&mut s, during);
            s.end_undo_scope(canceled, true);
            if let Some(outer) = outer {
                s.end_undo_scope(outer, false);
            }
            let replay = replayed(&s);
            assert_eq!(undo_groups(&s), (None, vec![false, false]), "{name}, joined: {joined}");
            assert_eq!(undo_groups(&replay), (None, vec![false, false]), "{name}, joined: {joined}, replayed");
            assert_eq!(documents(&replay), documents(&s), "{name}, joined: {joined}");
        }
    }
}

/// The owner of an undo group is a text of 1 to 200 characters. Another value is an error that neither begins nor ends a
/// group.
#[test]
fn an_undo_group_refuses_an_owner_that_is_no_name() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    for owner in [json!(""), json!("  "), json!(7), json!(["a"]), json!("a".repeat(201))] {
        for command in ["edit.undoGroup.begin", "edit.undoGroup.end"] {
            let error = s.execute(command, &json!({ "owner": owner })).unwrap_err().to_string();
            assert!(error.contains("`owner` must be a non-empty name of at most 200 characters"), "{command} {owner}: {error}");
        }
    }
    assert!(s.doc().unwrap().undo_group.is_none(), "no group is open");
}

/// A batch that edits the canceled group's document and then a document without a group keeps the
/// steps outside the group in the journal, so a replay draws the edit the second document keeps.
#[test]
fn canceling_an_undo_group_keeps_a_batchs_steps_in_other_documents() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    let objects = |s: &Session| s.documents().iter().map(|d| d.doc.node_count()).collect::<Vec<_>>();
    let before = objects(&s);
    let steps = json!([rect_step(10), rect_step(20), {"command": "document.activate", "params": {"index": 1}}, rect_step(30)]);
    for (id, p) in [
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("command.batch", json!({ "commands": steps })),
        ("shape.rectangle", rect_step(50)["params"].clone()),
        ("edit.undoGroup.end", json!({"cancel": true})),
    ] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), vec![before[0], before[1] + 2], "only the group's edits are undone");
    let (_, batch) = s.journal.iter().find(|(id, _)| id == "command.batch").unwrap();
    assert_eq!(batch["commands"], json!([steps[2], steps[3]]));
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());

    // Undo scopes in two documents canceled one at a time: the second cancel finds its own step after
    // the first one took a step out of the batch, and the third document's edit stays.
    s.execute("file.new", &json!({"created": null})).unwrap();
    let before = objects(&s);
    assert!(s.set_active(0));
    let first = s.begin_undo_scope().unwrap();
    assert!(s.set_active(1));
    let second = s.begin_undo_scope().unwrap();
    assert!(s.set_active(0));
    let activate = |index: usize| json!({"command": "document.activate", "params": {"index": index}});
    let steps = json!([rect_step(10), activate(1), rect_step(30), activate(2), rect_step(50)]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap();
    s.end_undo_scope(first, true);
    s.end_undo_scope(second, true);
    assert_eq!(objects(&s), vec![before[0], before[1], before[2] + 1]);
    let (_, batch) = s.journal.iter().rev().find(|(id, _)| id == "command.batch").unwrap();
    assert_eq!(batch["commands"], json!([steps[1], steps[3], steps[4]]));
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());
}

/// A batch step in the canceled group that leaves another document in front (switching to the
/// grouped document measures its type again in its own composite font) is dropped from the batch's
/// journal entry and replaced by that switch, so the edit made after the group replays in the
/// document it was made in.
#[test]
fn canceling_an_undo_group_keeps_the_switch_of_a_dropped_batch_step() {
    let mut s = Session::new();
    let fonts = |size: i32| {
        let parts = json!({"kanji": {"font": "Source Sans 3"}, "roman": {"font": "JetBrains Mono", "size": size}});
        json!({"fonts": [{"name": "CF Undo Group", "parts": parts}]})
    };
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("type.compositeFonts.set", &fonts(50)).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "CF Undo Group"})).unwrap();
    s.execute("file.new", &json!({"created": null})).unwrap();
    s.execute("type.compositeFonts.set", &fonts(75)).unwrap();
    let objects = |s: &Session| s.documents().iter().map(|d| d.doc.node_count()).collect::<Vec<_>>();
    let before = objects(&s);
    let activate = |index: usize| json!({"command": "document.activate", "params": {"index": index}});
    let steps = json!([rect_step(10), activate(0)]);
    for (id, p) in [
        ("document.activate", json!({"index": 0})),
        ("edit.undoGroup.begin", json!({})),
        ("shape.rectangle", rect_step(50)["params"].clone()),
        ("document.activate", json!({"index": 1})),
        ("command.batch", json!({ "commands": steps })),
        ("edit.undoGroup.end", json!({"cancel": true})),
        ("shape.rectangle", rect_step(30)["params"].clone()),
    ] {
        s.execute(id, &p).unwrap();
    }
    assert_eq!(objects(&s), vec![before[0] + 1, before[1] + 1]);
    let (_, batch) = s.journal.iter().find(|(id, _)| id == "command.batch").unwrap();
    assert_eq!(batch["commands"], json!([steps[0], activate(0)]));
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());
}

/// The edits made in an undo group (a scrubbed numeric field, #400) are one undo step, journaled
/// one by one; a cancelled group undoes them and leaves the journal as it was.
#[test]
fn an_undo_group_is_one_undo_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    let width = |s: &Session| s.transform_box(&s.doc().unwrap().selection.objects).unwrap().rect.width();
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    let (undo, journal) = (undo_len(&s), s.journal.len());
    s.begin_undo_group();
    for w in [101, 102, 103] {
        s.execute("object.setBounds", &json!({"width": w})).unwrap();
    }
    // A live drag committed in the group (the Transparency panel's opacity field) joins it too.
    s.begin_interaction("Opacity").unwrap();
    s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
    s.commit_interaction().unwrap();
    s.end_undo_group(false);
    assert!((width(&s) - 103.0).abs() < 1e-9);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    assert_eq!(s.journal.len(), journal + 4, "each edit journaled");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((width(&s) - 100.0).abs() < 1e-9, "undo takes the whole drag back");
    assert_eq!(undo_len(&s), undo);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!((width(&s) - 103.0).abs() < 1e-9);

    // Escape: back where it started, with no trace in the history or the journal.
    let (undo, journal) = (undo_len(&s), s.journal.len());
    s.begin_undo_group();
    s.execute("object.setBounds", &json!({"width": 150})).unwrap();
    s.execute("object.setBounds", &json!({"width": 160})).unwrap();
    s.end_undo_group(true);
    assert!((width(&s) - 103.0).abs() < 1e-9);
    assert_eq!((undo_len(&s), s.journal.len()), (undo, journal));
    // Closed: the next edits are steps of their own again.
    s.execute("object.setBounds", &json!({"width": 110})).unwrap();
    s.execute("object.setBounds", &json!({"width": 120})).unwrap();
    assert_eq!(undo_len(&s), undo + 2);
    // A group with no edits records nothing, and cancelling it undoes nothing.
    s.begin_undo_group();
    s.end_undo_group(true);
    assert!((width(&s) - 120.0).abs() < 1e-9);
    assert_eq!(undo_len(&s), undo + 2);
}

/// Between `edit.undoGroup.begin` and `edit.undoGroup.end`, each document created meanwhile opens an
/// undo group with the begun group's name, also when no document was open at the begin: its edits
/// are one undo step there, and a cancel undoes them and leaves the document open. A group opened
/// without the command (a scrubbed field) and a begin that a failed batch rolled back open no group
/// in a new document.
#[test]
fn an_undo_group_begun_by_command_opens_in_each_document_created_before_its_end() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let new = json!({"width": 400, "height": 300});
    let labels = |s: &Session| s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>();
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    s.execute("edit.undoGroup.begin", &json!({"label": "Job"})).unwrap();
    for _ in 0..2 {
        s.execute("file.new", &new).unwrap();
        s.execute("shape.rectangle", &rect).unwrap();
        s.execute("shape.ellipse", &rect).unwrap();
    }
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!(labels(&s), ["Job"]);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(labels(&s), ["Job"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0, "one undo takes back both edits");

    // Closed: the next document's edits are steps of their own.
    s.execute("file.new", &new).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    assert_eq!(labels(&s).len(), 2);

    // Canceled: the new document stays open without the group's edits, and the journal replays to it.
    let count = s.documents().len();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("file.new", &new).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(s.documents().len(), count + 1);
    assert_eq!((objects(&s), labels(&s).len()), (0, 0));
    assert_eq!(documents(&replayed(&s)), documents(&s));

    // A scrubbed field's group stays in its own document.
    s.begin_undo_group();
    s.execute("file.new", &new).unwrap();
    assert!(s.doc().unwrap().undo_group.is_none());
    s.end_undo_group(false);

    // A group begun by command and closed with `end_undo_group` opens no group in a later document.
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.end_undo_group(false);
    s.execute("file.new", &new).unwrap();
    assert!(s.doc().unwrap().undo_group.is_none());

    // A batch that begins a group and then fails leaves no group begun.
    let steps = json!([{"command": "edit.undoGroup.begin"}, {"command": "no.such.command"}]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    s.execute("file.new", &new).unwrap();
    assert!(s.doc().unwrap().undo_group.is_none());
}

/// Between `edit.undoGroup.begin` and `edit.undoGroup.end`, a document added outside a command (a
/// template the app opens itself) opens an undo group with the begun group's name too: its edits are
/// one undo step there.
#[test]
fn an_undo_group_begun_by_command_opens_in_a_document_added_outside_a_command() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let labels = |s: &Session| s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>();
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    s.execute("edit.undoGroup.begin", &json!({"label": "Job"})).unwrap();
    s.add_document(vectorcraft_doc::Document::new(400.0, 300.0), None);
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.ellipse", &rect).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!(labels(&s), ["Job"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0, "one undo takes back both edits");
}

/// Between `edit.undoGroup.begin` and `edit.undoGroup.end`, a command that creates a document and
/// edits it (a `command.batch`) keeps its edits as an undo step of its own in that document, and the
/// edits after it are the group's step. A cancel undoes only those, keeps the document and the
/// command's edits, and the journal replays to the same documents.
#[test]
fn an_undo_group_leaves_out_the_edits_of_the_command_that_creates_its_document() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let batch = json!({"commands": [
        {"command": "file.new", "params": {"width": 400, "height": 300}},
        {"command": "shape.rectangle", "params": rect},
    ]});
    let labels = |s: &Session| s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>();
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for cancel in [false, true] {
        s.execute("edit.undoGroup.begin", &json!({"label": "Job"})).unwrap();
        s.execute("command.batch", &batch).unwrap();
        s.execute("shape.ellipse", &rect).unwrap();
        s.execute("shape.ellipse", &rect).unwrap();
        s.execute("edit.undoGroup.end", &json!({ "cancel": cancel })).unwrap();
        let (objects, steps) = (objects(&s), labels(&s).len());
        assert_eq!((objects, steps), if cancel { (1, 1) } else { (3, 2) }, "cancel: {cancel}");
        assert_eq!(documents(&replayed(&s)), documents(&s), "cancel: {cancel}");
    }
    assert_eq!(s.documents().len(), 3);
}

/// Between `edit.undoGroup.begin` and `edit.undoGroup.end`, switching to a document that was open
/// before the begin opens no group in it: each edit made there is an undo step of its own. The edits
/// made in the document active at the begin, and in a document created meanwhile, stay one undo step
/// each after a switch away and back, and the journal replays to the same documents.
#[test]
fn an_undo_group_begun_by_command_opens_no_group_in_a_document_switched_to() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let new = json!({"width": 400, "height": 300});
    let labels = |s: &Session, i: usize| s.documents()[i].history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>();
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    s.execute("file.new", &new).unwrap();
    s.execute("file.new", &new).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undoGroup.begin", &json!({"label": "Job"})).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert!(s.doc().unwrap().undo_group.is_none());
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.ellipse", &rect).unwrap();
    s.execute("file.new", &new).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("document.activate", &json!({"index": 2})).unwrap();
    s.execute("shape.ellipse", &rect).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("shape.ellipse", &rect).unwrap();
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!((labels(&s, 0), labels(&s, 2)), (vec!["Job".to_string()], vec!["Job".to_string()]));
    assert_eq!(labels(&s, 1).len(), 3, "{:?}", labels(&s, 1));
    assert!(s.documents().iter().all(|d| d.undo_group.is_none()));
    assert_eq!(documents(&replayed(&s)), documents(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0, "one undo takes back both edits in the document active at the begin");
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 2, "one undo takes back one edit in the document switched to");
}

/// `edit.undoGroup.begin`'s params text gives the undo step's default name next to `label`, and the
/// clause on a document switched to says only that its edits stay steps of their own.
#[test]
fn the_undo_group_params_text_names_the_default_label_next_to_label() {
    let params = cmd::find_command("edit.undoGroup.begin").unwrap().params;
    assert!(params.contains("named `label` (else after its first edit); in a document"), "{params}");
    assert!(params.contains("each edit stays its own undo step: for automation"), "{params}");
}

/// A failed replay after a successful one restores both the document and the complete history.
#[test]
fn paint_scope_replay_restores_after_a_partial_error() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let other = s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("appearance.removeItem", &json!({"index": 1})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("stroke.set", &json!({"profile": "lens"})).unwrap();
    let start = s.journal.len();
    s.execute("paint.setFill", &json!({"id": other, "color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"item": 1, "weight": 8})).unwrap();
    let entries = s.journal.since(start).to_vec();
    let doc = s.doc().unwrap().doc.clone();
    let journal = s.journal.clone();
    let history = format!("{:?}", s.doc().unwrap().history);
    let mut accepted = Vec::new();
    assert!(!s.replay_paint_scope(scope.clone(), &entries, |i, _, _| {
        accepted.push(i);
        true
    }));
    assert_eq!(accepted, [0], "the fill replay succeeds before the explicit stroke item fails");
    assert_eq!(s.doc().unwrap().doc, doc, "both edits survive");
    assert_eq!(s.journal, journal, "the original commands survive without partial replays");
    assert_eq!(format!("{:?}", s.doc().unwrap().history), history, "the original history survives");
    s.end_undo_scope(scope, false);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(s.doc().unwrap().doc, doc, "the original step remains undoable");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, doc, "Redo recovers both edits");
}

/// Identical command text in another document is not evidence that the scope's edit survived.
/// A scope that joined an existing group must refuse the split before truncating that entry.
#[test]
fn paint_scope_replay_keeps_other_document_entries() {
    for (joined, replay) in [(false, true), (true, true), (true, false)] {
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        s.set_active(0);
        if joined {
            s.begin_undo_group();
        }
        let scope = s.begin_undo_scope().unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let entry = s.journal.last().unwrap().clone();
        s.set_active(1);
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        assert_eq!(s.journal.last(), Some(&entry), "both documents have the same command text");
        s.set_active(0);
        let docs: Vec<_> = s.documents().iter().map(|st| st.doc.clone()).collect();
        let journal = s.journal.clone();
        let entries = if replay { vec![entry] } else { vec![] };
        assert!(!s.replay_paint_scope(scope.clone(), &entries, |_, _, _| true), "joined: {joined}, replay: {replay}");
        assert_eq!(s.documents().iter().map(|st| st.doc.clone()).collect::<Vec<_>>(), docs, "both documents retain their own edits");
        assert_eq!(s.journal, journal, "both original entries survive");
        s.end_undo_scope(scope, false);
    }
}

/// Two documents with a selected rectangle each, the first one active, and an undo group of the owner `a` begun in the
/// second one.
fn undo_group_in_another_document() -> Session {
    let mut s = Session::new();
    for _ in 0..2 {
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
    s.set_active(0);
    s
}

/// A scope in which an undo group of another document ended can be taken back. That end stays in the journal, before the
/// commands that run again.
#[test]
fn paint_scope_replay_keeps_the_end_of_another_undo_group() {
    let end = json!({"owner": "a"});
    let batch = json!({"commands": [{"command": "edit.undoGroup.end", "params": end}]});
    for (command, params) in [("edit.undoGroup.end", end), ("command.batch", batch)] {
        for (joined, replay) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut s = undo_group_in_another_document();
            if joined {
                s.begin_undo_group();
            }
            let original = s.doc().unwrap().doc.clone();
            let scope = s.begin_undo_scope().unwrap();
            let start = s.journal.len();
            s.execute("stroke.set", &json!({"weight": 4})).unwrap();
            assert_ne!(s.doc().unwrap().doc, original, "the scope has an edit to take back");
            s.execute(command, &params).unwrap();
            assert_eq!(s.undo_group_owner(), None, "{command} ends the group");
            let (mut entries, mut expected) = (vec![], vec![command]);
            if replay {
                s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
                entries.push(s.journal.last().unwrap().clone());
                expected.push("paint.setFill");
            }
            let taken_back = s.replay_paint_scope(scope, &entries, |_, before, _| *before == *original);
            assert!(taken_back, "{command}, joined: {joined}, replay: {replay}");
            let journal: Vec<_> = s.journal.since(start).iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(journal, expected, "joined: {joined}, replay: {replay}");
            assert_eq!(s.doc().unwrap().doc == original, !replay, "{command}, joined: {joined}, replay: {replay}");
        }
    }
}

/// A scope is not taken back when a command that would run again ran before the end of another document's undo group. Its
/// edits and the journal stay as they are. So it is when that end canceled the group, whose edits from before the scope then
/// leave the journal.
#[test]
fn paint_scope_replay_refuses_a_command_from_before_the_end_of_another_undo_group() {
    for (joined, cancel) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = undo_group_in_another_document();
        s.set_active(1);
        s.execute("shape.rectangle", &rect_step(50)["params"]).unwrap();
        s.set_active(0);
        if joined {
            s.begin_undo_group();
        }
        let scope = s.begin_undo_scope().unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let case = format!("joined: {joined}, cancel: {cancel}");
        let (entry, entries) = (s.journal.last().unwrap().clone(), s.journal.len());
        s.execute("edit.undoGroup.end", &json!({"owner": "a", "cancel": cancel})).unwrap();
        assert_eq!(s.journal.len() <= entries, cancel, "{case}: a cancel takes out the group's edit");
        let (doc, journal) = (s.doc().unwrap().doc.clone(), s.journal.clone());
        assert!(!s.replay_paint_scope(scope.clone(), &[entry], |_, _, _| true), "{case}");
        assert_eq!(s.doc().unwrap().doc, doc, "{case}");
        assert_eq!(s.journal, journal, "{case}");
        s.end_undo_scope(scope, false);
    }
}

/// The end of an undo group that changed the color mode keeps the paints of new art for Redo. A scope that changed them
/// before such an end in another document is not taken back, so that a replay of the journal gives the same Redo. A scope
/// that left them as they were is taken back.
#[test]
fn paint_scope_replay_keeps_the_paints_that_another_undo_group_has_for_redo() {
    for (weight, joined, replay) in
        [(None, false, false), (None, true, false), (Some(9.0), false, false), (Some(9.0), true, false), (Some(9.0), false, true)]
    {
        let case = format!("weight: {weight:?}, joined: {joined}, replay: {replay}");
        let mut s = Session::new();
        for _ in 0..2 {
            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        }
        s.execute("edit.undoGroup.begin", &json!({"owner": "a"})).unwrap();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        if joined {
            s.begin_undo_group();
        }
        let before = s.paint.stroke_width;
        let scope = s.begin_undo_scope().unwrap();
        s.execute("layer.new", &json!({"name": "Scope"})).unwrap();
        if let Some(weight) = weight {
            // Nothing is selected: only new art gets the weight.
            s.execute("stroke.set", &json!({"weight": weight})).unwrap();
        }
        assert_eq!(s.execute("edit.undoGroup.end", &json!({"owner": "a"})).unwrap()["ended"], true, "{case}");
        let mut entries = vec![];
        if replay {
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            entries.push(s.journal.last().unwrap().clone());
        }
        let journal = s.journal.clone();
        let taken_back = s.replay_paint_scope(scope.clone(), &entries, |_, _, _| true);
        assert_eq!(taken_back, weight.is_none(), "{case}");
        assert_eq!(s.journal == journal, !taken_back, "{case}");
        s.end_undo_scope(scope, false);
        let mut again = replayed(&s);
        let redone = [&mut s, &mut again].map(|session| {
            for (command, params) in [("document.activate", json!({"index": 1})), ("edit.undo", json!({})), ("edit.redo", json!({}))] {
                session.execute(command, &params).unwrap();
            }
            session.paint.stroke_width
        });
        assert_eq!(redone, [weight.unwrap_or(before); 2], "{case}");
    }
}

/// A joined scope can roll back its own edits without dropping the edits before it in the group.
#[test]
fn paint_scope_replay_keeps_earlier_edits_in_its_group() {
    for replay in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let original = s.doc().unwrap().doc.clone();
        s.begin_undo_group();
        s.execute("object.move", &json!({"dx": 7, "dy": 0})).unwrap();
        let prior = s.doc().unwrap().doc.clone();
        assert_ne!(prior, original, "the enclosing group already has an edit");
        let scope = s.begin_undo_scope().unwrap();
        s.execute("stroke.set", &json!({"weight": 4})).unwrap();
        let entries = if replay {
            s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
            vec![s.journal.last().unwrap().clone()]
        } else {
            vec![]
        };
        let mut checked = false;
        assert!(s.replay_paint_scope(scope, &entries, |_, before, after| {
            checked = true;
            assert_eq!(before, &*prior, "only the scope's edits roll back");
            assert_ne!(after, before, "the fill changes the rolled-back document");
            true
        }));
        assert_eq!(checked, replay, "empty replays do not call the validator");
        if !replay {
            assert_eq!(s.doc().unwrap().doc, prior, "canceling the scope keeps the earlier move");
        }
        let finished = s.doc().unwrap().doc.clone();
        s.end_undo_group(false);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, original, "the enclosing group keeps its original undo step");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, finished, "Redo restores the earlier move and any replayed fill");
    }
}

/// An undo scope ([`Session::begin_undo_scope`]) in a document without an open undo group opens
/// one, and [`Session::end_undo_scope`] closes that group only, whichever document is active, and
/// leaves another document's group open; canceled, it undoes only that group's edits and cuts the
/// journal back to where the group began.
#[test]
fn an_undo_scope_closes_only_its_own_documents_group() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let objects = |d: &DocState| d.doc.layers[0].children().map_or(0, |c| c.len());
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.begin_undo_group();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let journal = s.journal.len();
    let scope = s.begin_undo_scope().unwrap();
    assert!(s.doc().unwrap().undo_group.is_some(), "the scope opens a group");
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(objects(s.doc().unwrap()), 0, "canceled: the document's edits are undone");
    assert_eq!(s.journal.len(), journal, "and dropped from the journal");
    assert!(s.documents()[0].undo_group.is_some(), "the other document's group stays open");
    assert_eq!(objects(&s.documents()[0]), 1, "with its edit");

    let undo = s.doc().unwrap().history.undo.len();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.set_active(0);
    s.end_undo_scope(scope, false);
    let second = &s.documents()[1];
    assert_eq!(second.history.undo.len(), undo + 1, "closed: one undo step");
    assert!(second.undo_group.is_none(), "closed while another document is active");
    assert!(s.documents()[0].undo_group.is_some(), "the active document's group stays open");
}

/// An undo scope begun while the document's undo group is open joins the group: ended, its edits
/// are part of the group's step and the group stays open; canceled, the document goes back to
/// where it stood when the scope began, with the edits made in the group before it, the journal
/// drops the scope's entries, and a step that the scope's first edit recorded goes too.
#[test]
fn an_undo_scope_in_an_open_group_takes_back_only_its_own_edits() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    let objects = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let undo_len = |s: &Session| s.doc().unwrap().history.undo.len();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let undo = undo_len(&s);
    s.begin_undo_group();
    let journal = s.journal.len();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!((objects(&s), undo_len(&s), s.journal.len()), (0, undo, journal), "the group had no step: none is left");
    assert!(s.doc().unwrap().undo_group.is_some(), "the group stays open");

    s.execute("shape.rectangle", &rect).unwrap();
    let journal = s.journal.len();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!((objects(&s), undo_len(&s), s.journal.len()), (1, undo + 1, journal), "the group's own edit stays");

    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_scope(scope, false);
    assert_eq!((objects(&s), undo_len(&s)), (2, undo + 1), "ended: the edit joins the group's step");
    assert!(s.doc().unwrap().undo_group.is_some(), "the group stays open");
    s.end_undo_group(false);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s), 0, "one undo takes back the group's edits");
}

#[test]
fn canceling_an_undo_scope_preserves_redo_steps() {
    for joined in [false, true] {
        let mut s = Session::new();
        let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("shape.rectangle", &rect).unwrap();
        s.execute("shape.rectangle", &rect).unwrap();
        let previous_future = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let before = s.doc().unwrap().doc.clone();

        if joined {
            s.begin_undo_group();
        }
        let scope = s.begin_undo_scope().unwrap();
        s.execute("shape.rectangle", &rect).unwrap();
        s.execute("shape.rectangle", &rect).unwrap();
        s.end_undo_scope(scope, true);
        if joined {
            s.end_undo_group(false);
        }
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before), "the canceled edits were rolled back");
        s.execute("edit.redo", &json!({})).expect("the first redo survives cancellation");
        s.execute("edit.redo", &json!({})).expect("the second redo survives cancellation");
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &previous_future), "redo restores the original future");
    }
}

/// A scope whose edits end where they began, ended with [`Session::end_undo_scope_dropping_unchanged`], takes its step
/// and journal entries with it and brings back the redo steps and the selection. It keeps them when a paint default,
/// the active paint, the active Appearance row or the settings for new type changed, when it joined an open group and
/// when an interaction is in progress.
#[test]
fn an_undo_scope_that_changed_nothing_leaves_no_step() {
    let none = json!({});
    let red_default = json!({"color": "#ff0000", "defaultsOnly": true});
    let (row, tracking) = (json!({"index": 0}), json!({"tracking": 50}));
    for (case, meanwhile, dropped) in [
        ("only the opacity", None, true),
        ("the selection", Some(("select.none", &none)), true),
        ("a paint default", Some(("paint.setFill", &red_default)), false),
        ("the active paint", Some(("paint.toggleActive", &none)), false),
        ("the active row", Some(("appearance.setActiveItem", &row)), false),
        ("new type", Some(("text.newTypeStyle", &tracking)), false),
        ("a joined scope", None, false),
        ("an interaction", None, false),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let (doc, selection, restores) = (st.doc.clone(), st.selection.clone(), st.history_restores);
        assert!(!selection.objects.is_empty(), "{case}: the rectangle is selected");
        let (undo, redo, journal) = (st.history.undo.len(), st.history.redo.len(), s.journal.len());

        if case == "a joined scope" {
            s.begin_undo_group();
        }
        let scope = s.begin_undo_scope().unwrap();
        for opacity in [50, 100] {
            s.execute("object.setProps", &json!({"opacity": opacity})).unwrap();
        }
        if let Some((command, params)) = meanwhile {
            s.execute(command, params).unwrap();
        }
        if case == "an interaction" {
            s.begin_interaction("Drag").unwrap();
        }
        let kept_paint = (s.paint.clone(), s.fill_active);
        let entries = s.journal.len();
        assert!(entries > journal, "{case}");
        assert_eq!(s.end_undo_scope_dropping_unchanged(scope), dropped, "{case}");

        assert_eq!((s.paint.clone(), s.fill_active), kept_paint, "{case}: the paint state stays");
        let st = s.doc().unwrap();
        assert_eq!(st.doc, doc, "{case}");
        assert_eq!(st.history_restores, restores, "{case}: the content is the same");
        if dropped {
            assert_eq!((st.history.undo.len(), st.history.redo.len(), s.journal.len()), (undo, redo, journal), "{case}");
            assert_eq!(st.selection, selection, "{case}: the selection from before comes back");
            s.execute("edit.redo", &json!({})).unwrap();
            assert_ne!(s.doc().unwrap().doc, doc, "{case}: Redo makes the earlier edit again");
        } else {
            assert_eq!((st.history.undo.len(), s.journal.len()), (undo + 1, entries), "{case}");
        }
    }
}

/// A path or compound path that a scope scales and puts back gains a port frame only while the scope is open: it leaves
/// no step, whether the object had a frame at the start or not, and the object keeps the frame it began with.
#[test]
fn a_scope_that_scales_paths_and_puts_them_back_leaves_no_step() {
    let triangle = |x: i32| json!({"anchors": [{"x": x, "y": 10}, {"x": x + 40, "y": 10}, {"x": x, "y": 50}], "closed": true});
    for kind in ["path", "compound", "group"] {
        for framed in [false, true] {
            let case = format!("{kind}, framed {framed}");
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let ids = [10, 80].map(|x| s.execute("path.create", &triangle(x)).unwrap()["id"].clone());
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            let mut target = ids[0].clone();
            match kind {
                "compound" => target = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].clone(),
                "group" => _ = s.execute("object.group", &json!({})).unwrap(),
                _ => {}
            }
            let scale = |s: &mut Session, percent: f64| {
                s.execute("object.scale", &json!({"sx": percent, "sy": percent, "origin": [0, 0]})).unwrap();
            };
            if framed {
                scale(&mut s, 200.0);
                scale(&mut s, 50.0);
            }
            s.execute("connector.create", &json!({"start": [300, 200], "end": {"object": target, "port": "right"}, "select": false})).unwrap();
            let st = s.doc().unwrap();
            let (doc, undo, journal) = (st.doc.clone(), st.history.undo.len(), s.journal.len());
            assert_eq!(doc.any_node(|n| n.extras().port_frame.is_some()), framed, "{case}");

            // The product of the scales at 31% and its inverse is not quite 1, but the art comes back exactly.
            for percent in [400.0, 31.0] {
                let scope = s.begin_undo_scope().unwrap();
                scale(&mut s, percent);
                scale(&mut s, 10_000.0 / percent);
                assert!(s.doc().unwrap().doc.any_node(|n| n.extras().port_frame.is_some()), "{case}: the scales leave a frame");
                let selections = s.doc().unwrap().selections;
                assert!(s.end_undo_scope_dropping_unchanged(scope), "{case}: the art and its connector are as they began, {percent}%");
                let st = s.doc().unwrap();
                assert_eq!(st.selections, selections, "{case}: the selection did not change");
                assert_eq!((st.history.undo.len(), s.journal.len()), (undo, journal), "{case}");
                assert_eq!(st.doc, doc, "{case}: the objects keep the frames they began with");
            }

            let scope = s.begin_undo_scope().unwrap();
            scale(&mut s, 400.0);
            assert!(!s.end_undo_scope_dropping_unchanged(scope), "{case}: a scale is a step");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{case}");
        }
    }
}

#[test]
fn canceling_an_undo_group_after_undoing_its_edit_preserves_redo_steps() {
    for new_edit in [false, true] {
        let mut s = Session::new();
        let rect = |x| json!({"x": x, "y": 10, "width": 100, "height": 50});
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("shape.rectangle", &rect(10)).unwrap();
        let first = s.doc().unwrap().doc.clone();
        s.execute("shape.rectangle", &rect(20)).unwrap();
        let both = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let before = s.doc().unwrap().doc.clone();

        s.begin_undo_group();
        s.execute("shape.rectangle", &rect(30)).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        if new_edit {
            s.execute("shape.rectangle", &rect(40)).unwrap();
        }
        s.end_undo_group(true);

        assert_eq!(s.doc().unwrap().doc, before);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, first);
        assert_eq!(documents(&replayed(&s)), documents(&s));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, both);
        assert_eq!(documents(&replayed(&s)), documents(&s));
        assert!(s.execute("edit.redo", &json!({})).is_err());
    }
}

#[test]
fn canceling_an_undo_group_keeps_older_steps_undone_during_the_group_redoable() {
    for new_edit in [false, true] {
        let mut s = Session::new();
        let rect = |x| json!({"x": x, "y": 10, "width": 100, "height": 50});
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let empty = s.doc().unwrap().doc.clone();
        s.execute("shape.rectangle", &rect(10)).unwrap();
        let first = s.doc().unwrap().doc.clone();
        s.execute("shape.rectangle", &rect(20)).unwrap();
        let both = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();

        s.begin_undo_group();
        s.execute("shape.rectangle", &rect(30)).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        if new_edit {
            s.execute("command.batch", &json!({"commands": [{"command": "edit.undo"}]})).unwrap();
            s.execute("shape.rectangle", &rect(40)).unwrap();
        } else {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        s.end_undo_group(true);

        assert_eq!(s.doc().unwrap().doc, empty);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, first);
        assert_eq!(documents(&replayed(&s)), documents(&s));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, both);
        assert_eq!(documents(&replayed(&s)), documents(&s));
        assert!(s.execute("edit.redo", &json!({})).is_err());
    }
}

#[test]
fn canceling_an_undo_group_after_unchanged_symbol_editing_restores_each_redo_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &rect_step(10)["params"]).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("shape.rectangle", &rect_step(20)["params"]).unwrap();
    let first = s.doc().unwrap().doc.clone();
    s.execute("shape.rectangle", &rect_step(40)["params"]).unwrap();
    let both = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    s.begin_undo_group();
    for _ in 0..2 {
        s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
        s.execute("symbol.exitEditing", &json!({})).unwrap();
    }
    s.end_undo_group(true);

    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, first);
    assert_eq!(documents(&replayed(&s)), documents(&s));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, both);
    assert_eq!(documents(&replayed(&s)), documents(&s));
    assert!(s.execute("edit.redo", &json!({})).is_err());
}

#[test]
fn canceling_a_joined_scope_restores_an_undone_group_edit_until_the_group_is_canceled() {
    let mut s = Session::new();
    let rect = |x| json!({"x": x, "y": 10, "width": 100, "height": 50});
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &rect(10)).unwrap();
    let original = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    s.begin_undo_group();
    s.execute("shape.rectangle", &rect(20)).unwrap();
    let grouped = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect(30)).unwrap();
    s.end_undo_scope(scope, true);

    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, grouped);
    s.end_undo_group(true);
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, original);
    assert_eq!(documents(&replayed(&s)), documents(&s));
    assert!(s.execute("edit.redo", &json!({})).is_err());
}

/// A canceled undo scope that joined an open group forgets the journal entries it cut: when a command
/// in another document takes the same entry number, a later cancel of the group keeps that entry, and
/// the journal replays to the same documents.
#[test]
fn a_canceled_undo_scope_leaves_its_cut_entries_out_of_the_group() {
    let mut s = Session::new();
    let rect = json!({"x": 10, "y": 10, "width": 100, "height": 50});
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.begin_undo_group();
    s.execute("shape.rectangle", &rect).unwrap();
    let scope = s.begin_undo_scope().unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_scope(scope, true);
    let journal = s.journal.len();
    // The switch takes the entry number the scope's edit had, and the rectangle in the second document follows it.
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.end_undo_group(true);
    let objects = s.documents().iter().map(|d| d.doc.layers[0].children().map_or(0, |c| c.len())).collect::<Vec<_>>();
    assert_eq!(objects, [0, 1]);
    assert_eq!(s.journal.len(), journal + 1, "only the group's own edit leaves the journal");
    let r = replayed(&s);
    assert_eq!(documents(&r), documents(&s));
    assert_eq!(r.active_index(), s.active_index());
}

/// A move drag is named for what its last preview did: Alt pressed or released during the drag
/// turns it into a copy or back (the Selection and Direct Selection tools).
#[test]
fn a_move_drag_is_named_for_whether_it_copied() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let last = |s: &Session| s.doc().unwrap().history.undo.last().map(|e| e.label.clone());
    for (begin, copy, label) in [("Move", true, "Copy"), ("Copy", false, "Move"), ("Move", false, "Move")] {
        s.begin_interaction(begin).unwrap();
        s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0], "copy": copy})).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(last(&s).as_deref(), Some(label), "begun as {begin}, copy: {copy}");
    }
}

/// The same for a drag of a ruler guide, and of an object with the Perspective Selection tool.
#[test]
fn a_guide_or_perspective_drag_is_named_for_whether_it_copied() {
    fn check(s: &mut Session, cmd: &str, params: &Value, names: [&str; 2]) {
        let [moved, copied] = names;
        for (begin, copy, label) in [(moved, true, copied), (copied, false, moved), (moved, false, moved), (copied, true, copied)] {
            let steps = s.doc().unwrap().history.undo.len();
            let mut params = params.clone();
            params["copy"] = json!(copy);
            s.begin_interaction(begin).unwrap();
            s.preview(cmd, &params).unwrap();
            s.commit_interaction().unwrap();
            let undo = &s.doc().unwrap().history.undo;
            assert_eq!((undo.len(), undo.last().unwrap().label.as_str()), (steps + 1, label), "{cmd} begun as {begin}, copy: {copy}");
        }
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    check(&mut s, "guide.move", &json!({"dx": 5, "dy": 0}), ["Move Guide", "Copy Guide"]);

    let (mut s, _) = super::persp_select::persp_session();
    check(&mut s, "perspective.move", &json!({"from": [480, 410], "to": [500, 415]}), ["Move in Perspective", "Copy in Perspective"]);
}

/// An interaction begun as "Width Point" or "Copy Width Point" names its undo step for the
/// command its last preview ran.
#[test]
fn a_width_point_drag_is_named_for_whether_it_copied() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let r = s.execute("path.create", &json!({"anchors": [{"x": 10, "y": 10}, {"x": 210, "y": 10}]})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id, "t": 0.5, "left": 3, "right": 3})).unwrap();
    let last = |s: &Session| s.doc().unwrap().history.undo.last().map(|e| e.label.clone());
    let copy = |t: f64| ("stroke.widthPoint.copy", json!({"id": id, "index": 1, "t": t}));
    let set = |t: f64| ("stroke.widthPoint.set", json!({"id": id, "index": 1, "t": t, "left": 3, "right": 3}));
    for (begin, (cmd, params), label) in
        [("Width Point", copy(0.4), "Copy Width Point"), ("Copy Width Point", set(0.3), "Width Point"), ("Width Point", set(0.2), "Width Point")]
    {
        let steps = s.doc().unwrap().history.undo.len();
        s.begin_interaction(begin).unwrap();
        s.preview(cmd, &params).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "begun as {begin}, {cmd}: one new undo step");
        assert_eq!(last(&s).as_deref(), Some(label), "begun as {begin}, {cmd}");
    }
}

#[test]
fn a_failed_preview_is_not_journaled_at_commit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    let journal = s.journal.len();

    // Only a failing preview: committing records nothing.
    s.begin_interaction("Bad").unwrap();
    assert!(s.preview("no.such.command", &json!({})).is_err());
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.len(), journal);

    // A good preview followed by a failing one: the document is back at the snapshot, so the
    // earlier preview is not journaled either.
    s.begin_interaction("Opacity").unwrap();
    s.preview("transparency.set", &json!({"opacity": 50})).unwrap();
    assert!(s.preview("no.such.command", &json!({})).is_err());
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.len(), journal);
}

/// `take_shape_drawn` is true once after a shape tool's drag is released, a shape command runs (alone
/// or as a batch step), and false after a drag in progress, a canceled or failed one, a click (which
/// opens the tool's dialog), other commands and saved steps that play.
#[test]
fn take_shape_drawn_follows_the_shapes_that_were_drawn() {
    use vectorcraft_tools::{Action, PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    assert!(!s.take_shape_drawn(), "a new document draws no shape");
    let v = crate::tooling::ViewInfo { smart_guides: false, ..Default::default() };
    for (tool, kind) in [
        ("rectangle", "Rectangle"),
        ("roundedRectangle", "Rectangle"),
        ("ellipse", "Ellipse"),
        ("polygon", "Polygon"),
        ("star", "Star"),
        ("lineSegment", "Line"),
    ] {
        s.select_tool(tool, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 120.0, 110.0), v).unwrap();
        assert!(!s.take_shape_drawn(), "{tool}: a drag in progress");
        s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 130.0), v).unwrap();
        assert!(s.take_shape_drawn(), "{tool} ({kind}): the released drag");
        assert!(!s.take_shape_drawn(), "{tool}: once");
        // Nothing selected, so the next press is not on the new shape's bounding box.
        s.execute("select.none", &json!({})).unwrap();
        // A click asks for the tool's dialog and draws nothing yet.
        s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0), v).unwrap();
        assert!(!s.take_shape_drawn(), "{tool}: a click");
    }
    // A canceled drag, and a drag whose preview failed.
    let rect = json!({"x": 10, "y": 10, "width": 40, "height": 30});
    s.apply_actions(vec![Action::Begin("Rectangle".into()), Action::Preview("shape.rectangle".into(), rect.clone()), Action::Cancel]).unwrap();
    assert!(!s.take_shape_drawn(), "a canceled drag");
    let bad = json!({"x": 10, "y": 10, "width": "wide", "height": 30});
    s.apply_actions(vec![Action::Begin("Rectangle".into()), Action::Preview("shape.rectangle".into(), bad.clone()), Action::Commit]).unwrap();
    assert!(!s.take_shape_drawn(), "a failed drag");
    // Commands: each shape command, a failed one, a batch with and without a shape, other edits.
    for (id, p) in [
        ("shape.rectangle", rect.clone()),
        ("shape.ellipse", rect.clone()),
        ("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 30})),
        ("shape.star", json!({"cx": 100, "cy": 100, "radius1": 30, "radius2": 15, "points": 5})),
        ("shape.line", json!({"x1": 0, "y1": 0, "x2": 50, "y2": 50})),
    ] {
        s.execute(id, &p).unwrap();
        assert!(s.take_shape_drawn(), "{id}");
    }
    assert!(s.execute("shape.rectangle", &bad).is_err());
    assert!(!s.take_shape_drawn(), "a failed command");
    s.execute(
        "command.batch",
        &json!({"commands": [{"command": "shape.ellipse", "params": rect}, {"command": "object.move", "params": {"dx": 5, "dy": 0}}]}),
    )
    .unwrap();
    assert!(s.take_shape_drawn(), "a batch that draws");
    s.execute("command.batch", &json!({"commands": [{"command": "object.move", "params": {"dx": 5, "dy": 0}}]})).unwrap();
    assert!(!s.take_shape_drawn(), "a batch that draws nothing");
    s.execute("shape.rectangularGrid", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(!s.take_shape_drawn(), "other commands, undo and redo");
    // Saved steps that play.
    s.replay("shape.rectangle", &rect).unwrap();
    s.replay(
        "command.batch",
        &json!({"commands": [{"command": "shape.star", "params": {"cx": 50, "cy": 50, "radius1": 20, "radius2": 10, "points": 5}}]}),
    )
    .unwrap();
    assert!(!s.take_shape_drawn(), "saved steps");
    // A script's commands.
    let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
    let shapes = count(&s);
    s.execute("script.run", &json!({"source": "vc.run('shape.rectangle', {x:100,y:0,width:5,height:5});", "name": "t.js"})).unwrap();
    assert_eq!(count(&s), shapes + 1, "the script drew");
    assert!(!s.take_shape_drawn(), "a script");
}

/// With the perspective grid shown and a plane active, a shape tool's drag journals
/// `perspective.draw` naming the shape command: `take_shape_drawn` is true for a Rectangle drawn on
/// the plane and for `perspective.draw` naming a shape command (alone or as a batch step), and false
/// for one naming a shape outside [`crate::DRAWS_SHAPE`].
#[test]
fn take_shape_drawn_counts_shapes_drawn_in_perspective() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, _) = super::persp_select::persp_session();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.take_shape_drawn();
    let v = crate::tooling::ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("rectangle", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 350.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 380.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 410.0), v).unwrap();
    assert_eq!(s.journal.last().unwrap().0, "perspective.draw");
    assert!(s.take_shape_drawn(), "a Rectangle drawn on the plane");
    let rect = json!({"x": 260, "y": 360, "width": 30, "height": 30});
    s.execute("perspective.draw", &json!({"command": "shape.rectangle", "params": rect})).unwrap();
    assert!(s.take_shape_drawn(), "perspective.draw naming shape.rectangle");
    s.execute("command.batch", &json!({"commands": [{"command": "perspective.draw", "params": {"command": "shape.ellipse", "params": rect}}]}))
        .unwrap();
    assert!(s.take_shape_drawn(), "a batch step drawing in perspective");
    s.execute("perspective.draw", &json!({"command": "shape.flare", "params": {"cx": 300, "cy": 380, "diameter": 40}})).unwrap();
    assert!(!s.take_shape_drawn(), "perspective.draw naming a flare");
}

/// Show on Shape Creation (`showOnShapeCreation`) is off until set, is set and read through
/// `prefs.set` and `prefs.get`, refuses a value that is not a boolean, and is kept with the saved
/// preferences.
#[test]
fn show_on_shape_creation_is_a_saved_preference() {
    let mut s = Session::new();
    assert!(!s.prefs.show_on_shape_creation);
    assert_eq!(s.execute("prefs.get", &json!({"key": "showOnShapeCreation"})).unwrap(), json!(false));
    s.execute("prefs.set", &json!({"key": "showOnShapeCreation", "value": true})).unwrap();
    assert!(s.prefs.show_on_shape_creation);
    assert_eq!(s.execute("prefs.get", &json!({"key": "showOnShapeCreation"})).unwrap(), json!(true));
    assert!(s.execute("prefs.set", &json!({"key": "showOnShapeCreation", "value": "yes"})).is_err());
    assert!(s.prefs.show_on_shape_creation, "a refused value changes nothing");
    let saved = serde_json::to_value(&s.prefs).unwrap();
    assert_eq!(saved["showOnShapeCreation"], json!(true));
    let read: Prefs = serde_json::from_value(saved).unwrap();
    assert!(read.show_on_shape_creation);
}

#[test]
fn review_batch_options_preflight_before_saving() {
    let dir = vectorcraft_testkit::TempDir::new("batch-preflight");
    for option in ["fileAccess", "requireSavePath", "standalonePaints"] {
        let path = dir.join("should-not-exist.vectorcraft");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.begin_interaction("Panel").unwrap();
        s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        assert!(
            s.execute(
                "command.batch",
                &json!({"commands": [
                    {"command": "document.save", "params": {"path": path}},
                    {"command": "select.none", option: "invalid"}
                ]})
            )
            .is_err()
        );
        assert!(!path.exists(), "invalid later options must prevent earlier saves");
        assert!(s.in_interaction(), "invalid options do not settle the preview");
    }
}

#[test]
fn aligned_frame_gradient_replay_keeps_the_literal_row() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "created": null})).unwrap();
    let mut frame = |y| {
        let out = s.execute("text.create", &json!({"x": 10, "y": y, "text": "Frame", "area": {"width": 180, "height": 60}})).unwrap();
        out["id"].as_u64().unwrap()
    };
    let ids = [frame(10), frame(100)];
    // Row 1 is a fill in both frames: the second fill of the first, the only fill of the second.
    s.edit("Frame rows", |doc, _| {
        let fill = |v| AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(v, 20, 30))));
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb8(70, 80, 90)), 1.0));
        for (id, items) in ids.into_iter().zip([vec![fill(10), fill(40)], vec![stroke, fill(50)]]) {
            let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text frame") };
            text.type_path_paint.get_or_insert_default().items = items;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.typePath", &json!({"ids": ids})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    let start = s.journal.len();
    s.execute("paint.setGradientGeom", &json!({"aligned": true, "start": [20, 20], "end": [120, 20]})).unwrap();
    let action = s.journal_for_action(start).remove(0);
    assert_eq!(action.1["item"], 1);
    let edited = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(s.doc().unwrap().doc, edited, "Undo takes the edit back");
    s.replay(&action.0, &action.1).unwrap();
    assert_eq!(s.doc().unwrap().doc, edited, "the replay edits row 1 of both frames");
}

#[test]
fn point_edits_with_several_frames_selected_replay_on_that_selection() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "created": null})).unwrap();
    let mut frame = |y| {
        let out = s.execute("text.create", &json!({"x": 10, "y": y, "text": "Frame", "area": {"width": 180, "height": 60}})).unwrap();
        out["id"].as_u64().unwrap()
    };
    let ids = [frame(10), frame(100)];
    s.execute("select.typePath", &json!({"ids": [ids[0]]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [ids[1]]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform", "stroke": false})).unwrap();
    s.execute("select.typePath", &json!({"ids": ids})).unwrap();
    s.fill_active = true;
    for (command, params) in [("paint.freeform.setPoint", json!({"color": "#0000ff"})), ("paint.freeform.deletePoint", json!({}))] {
        s.execute("paint.freeform.selectPoint", &json!({"typePath": ids[1], "index": 1})).unwrap();
        let start = s.journal.len();
        s.execute(command, &params).unwrap();
        let action = s.journal_for_action(start).remove(0);
        assert_eq!(action.1["recordedTypePathAt"], 1, "{command}: the second selected frame shows the points");
        let edited = s.doc().unwrap().doc.clone();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_ne!(s.doc().unwrap().doc, edited, "{command}: Undo takes the edit back");
        // The step holds its point, whatever point is selected when it plays.
        s.execute("paint.freeform.selectPoint", &json!({"typePath": ids[1], "index": null})).unwrap();
        s.replay(&action.0, &action.1).unwrap();
        assert_eq!(s.doc().unwrap().doc, edited, "{command}: the replay makes the edit again");
        let after = s.doc().unwrap().doc.clone();
        s.execute("select.typePath", &json!({"ids": [ids[1]]})).unwrap();
        assert!(s.replay(&action.0, &action.1).is_err(), "{command}: one frame is too few");
        assert_eq!(s.doc().unwrap().doc, after);
        s.execute("select.typePath", &json!({"ids": ids})).unwrap();
    }
}

#[test]
fn frame_edits_beside_graph_design_art_replay_on_that_selection() {
    let MixedGradientReplay { session: mut s, generated_text, target, .. } = mixed_gradient_replay();
    let art = s.doc().unwrap().doc.node(generated_text).cloned();
    s.execute("select.typePath", &json!({"ids": [target, generated_text.0]})).unwrap();
    s.fill_active = true;
    let start = s.journal.len();
    s.execute("paint.setGradientGeom", &json!({"start": [20, 110], "end": [100, 110]})).unwrap();
    let action = s.journal_for_action(start).remove(0);
    assert_eq!((&action.1["recordedTypePath"], &action.1["stroke"]), (&json!(true), &json!(false)));
    let edited = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.fill_active = false;
    s.replay(&action.0, &action.1).unwrap();
    assert_eq!(s.doc().unwrap().doc, edited, "the step holds the paint kind it edited");
    assert_eq!(s.doc().unwrap().doc.node(generated_text).cloned(), art, "the art of the design keeps its paint");

    // A point of the frame's freeform gradient, with the art first in the selection.
    s.execute("select.typePath", &json!({"ids": [target]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform", "stroke": false})).unwrap();
    s.execute("select.typePath", &json!({"ids": [generated_text.0, target]})).unwrap();
    s.fill_active = true;
    s.execute("paint.freeform.selectPoint", &json!({"typePath": target, "index": 1})).unwrap();
    let start = s.journal.len();
    s.execute("paint.freeform.setPoint", &json!({"color": "#0000ff"})).unwrap();
    let action = s.journal_for_action(start).remove(0);
    assert_eq!((&action.1["recordedTypePathAt"], &action.1["index"]), (&json!(1), &json!(1)));
    let edited = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(s.doc().unwrap().doc, edited, "Undo takes the point's color back");
    s.execute("paint.freeform.selectPoint", &json!({"typePath": target, "index": null})).unwrap();
    s.replay(&action.0, &action.1).unwrap();
    assert_eq!(s.doc().unwrap().doc, edited, "the step holds its point");
    assert_eq!(s.doc().unwrap().doc.node(generated_text).cloned(), art);
}

#[test]
fn solid_paint_actions_apply_to_the_next_selected_type_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":300,"height":200})).unwrap();
    let mut frame = |y| {
        let out = s.execute("text.create", &json!({"x":10,"y":y,"text":"Frame","area":{"width":180,"height":60}})).unwrap();
        NodeId(out["id"].as_u64().unwrap())
    };
    let source = frame(10);
    let target = frame(100);
    s.execute("select.typePath", &json!({"ids":[source.0]})).unwrap();
    let start = s.journal.len();
    s.execute("paint.setFill", &json!({"color":"#f00040"})).unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 1);
    assert_eq!(action[0].1["recordedTypePath"], true);
    s.execute("select.set", &json!({"ids":[target.0]})).unwrap();
    let style = |s: &Session| {
        let NodeKind::Text(text) = &s.active().unwrap().doc.node(target).unwrap().kind else { panic!("text frame") };
        (text.runs[0].style.fill.clone(), text.type_path_paint.as_ref().map(|paint| paint.fill_paint()))
    };
    let before = style(&s);
    s.replay(&action[0].0, &action[0].1).unwrap();
    let after = style(&s);
    assert_eq!(after.0, before.0);
    assert!(after.1.is_some() && after.1 != before.1);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.replay(&action[0].0, &action[0].1).is_err());
    assert_eq!(style(&s), after);
}
