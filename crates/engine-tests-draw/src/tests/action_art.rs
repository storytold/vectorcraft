//! Recorded steps that act on the art of earlier steps of the same action, with Select Newly Drawn
//! Objects off: playback acts on the art of the current run ([`crate::action_art`]).

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::action_art::{ActionArt, MADE_ART, MAX_ART_MARK_BYTES, MAX_ART_MARKS, MAX_STEP_MARKS, PICKED_ART, share_marks};
use crate::*;

/// The view the gestures run in: page coordinates, with Smart Guides off so nothing snaps.
fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, ..ViewInfo::default() }
}

/// A new 400 × 400 pt document with a 30 × 25 pt rectangle at (20, 20) selected, and Select Newly
/// Drawn Objects off: the session and the rectangle.
fn seeded() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    let seed = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 25})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(seed))
}

/// How many objects the first layer holds.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len())
}

/// The newest object of the first layer.
fn newest(s: &Session) -> NodeId {
    s.doc().unwrap().doc.layers[0].children().and_then(|c| c.last()).expect("an object").id
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}

/// The steps an action records while `edits` run in `s`.
fn recorded(s: &mut Session, edits: impl FnOnce(&mut Session)) -> Vec<(String, Value)> {
    let start = s.journal.len();
    s.journal.hold(Some(start));
    edits(s);
    let steps = s.journal_for_action(start);
    assert_eq!(steps, s.journal_for_action(start), "the steps are the same each time they are read");
    s.journal.hold(None);
    steps
}

fn draw_rectangle(s: &mut Session) -> NodeId {
    s.select_tool("rectangle", view()).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 100.0, 100.0), (PointerKind::Drag, 200.0, 180.0), (PointerKind::Up, 200.0, 180.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), view()).unwrap();
    }
    newest(s)
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}

fn nudge(s: &mut Session) {
    s.execute("object.move", &json!({"dx": 40, "dy": 0})).unwrap();
}

/// Draws a rectangle, picks it and moves it 40 pt.
fn draw_pick_and_move(s: &mut Session) {
    let drawn = draw_rectangle(s);
    select(s, &[drawn]);
    nudge(s);
}

/// A document in which the next object gets another id than in [`seeded`]'s.
fn other_document() -> (Session, NodeId) {
    let (mut s, seed) = seeded();
    for x in [60, 90, 120] {
        s.execute("shape.rectangle", &json!({"x": x, "y": 300, "width": 10, "height": 10})).unwrap();
    }
    select(&mut s, &[seed]);
    (s, seed)
}

/// `steps` as one batch, which is how an action plays: a recorded batch gives its own steps.
fn batch(steps: &[(String, Value)]) -> Value {
    let mut commands = Vec::new();
    for (command, params) in steps {
        if command != "command.batch" {
            commands.push(json!({"command": command, "params": params}));
            continue;
        }
        for (i, step) in params["commands"].as_array().unwrap().iter().enumerate() {
            let mut step = step.clone();
            share_marks(params, &mut step["params"], i);
            commands.push(step);
        }
    }
    json!({ "commands": commands })
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).expect("bounds")
}

/// The index of the step of `steps` with references to earlier art.
fn picking(steps: &[(String, Value)]) -> usize {
    steps.iter().position(|(_, params)| params.get(PICKED_ART).is_some()).expect("a step names new art")
}

/// The index of the step of `steps` that made art a later one names.
fn making(steps: &[(String, Value)]) -> usize {
    steps.iter().position(|(_, params)| params.get(MADE_ART).is_some()).expect("a step made the art")
}

#[test]
fn a_pick_of_art_the_action_drew_plays_on_the_new_art_of_the_run() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let drawn = newest(&s);
    assert_eq!(steps[picking(&steps)].1["ids"], json!([drawn.0]), "the recorded id stays beside the reference");

    let (mut play, seed) = other_document();
    let there = objects(&play);
    for run in 1..=2 {
        let seed_at = bounds(&play, seed);
        play.replay("command.batch", &batch(&steps)).unwrap();
        assert_eq!(objects(&play), there + run, "run {run} draws one rectangle");
        let new = newest(&play);
        assert_ne!(new, drawn, "the ids differ from the recorded ones");
        assert_eq!(selected(&play), [new], "run {run}");
        assert_eq!(bounds(&play, new).x0, bounds(&s, drawn).x0, "run {run}: the new art moved");
        assert_eq!(bounds(&play, seed), seed_at, "run {run}: other art stays");
    }
}

#[test]
fn art_that_was_there_before_the_recording_keeps_its_recorded_ids() {
    let (mut s, seed) = seeded();
    let steps = recorded(&mut s, |s| {
        let drawn = draw_rectangle(s);
        nudge(s);
        select(s, &[seed]);
        select(s, &[seed, drawn]);
        select(s, &[]);
    });
    let expected = [json!([seed.0]), json!([seed.0, newest(&s).0]), json!([])];
    let picks: Vec<&Value> = steps.iter().filter(|(command, _)| command == "select.set").map(|(_, params)| &params["ids"]).collect();
    assert_eq!(picks, expected.iter().collect::<Vec<_>>());
    for (command, params) in &steps {
        assert_eq!((params.get(MADE_ART), params.get(PICKED_ART)), (None, None), "{command}");
    }
    assert_eq!(bounds(&s, seed).x0, 60.0, "the object selected before the drawing moved");
}

#[test]
fn steps_read_with_no_recording_hold_no_references() {
    let (mut s, _) = seeded();
    let start = s.journal.len();
    draw_pick_and_move(&mut s);
    for (command, params) in s.journal_for_action(start) {
        assert_eq!((params.get(MADE_ART), params.get(PICKED_ART)), (None, None), "{command}");
    }
}

#[test]
fn steps_that_name_new_art_in_their_own_params_play_on_the_art_of_the_run() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, |s| {
        let drawn = draw_rectangle(s);
        s.execute("select.anchorsMany", &json!({"items": [{"id": drawn.0, "anchors": [[0, 0]]}], "mode": "replace"})).unwrap();
        s.execute("layer.setProps", &json!({"id": drawn.0, "name": "Panel"})).unwrap();
        s.execute("object.move", &json!({"ids": [drawn.0], "dx": 40, "dy": 0})).unwrap();
    });
    let places: Vec<String> =
        steps.iter().filter_map(|(_, params)| params.get(PICKED_ART)?.as_object()).flat_map(|picked| picked.keys().cloned()).collect();
    assert_eq!(places, ["/items/0/id", "/id", "/ids/0"]);

    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps)).unwrap();
    let new = newest(&play);
    assert_eq!(play.doc().unwrap().doc.node(new).unwrap().name.as_deref(), Some("Panel"));
    assert_eq!(bounds(&play, new).x0, bounds(&s, newest(&s)).x0);
}

/// A step on the whole of the selected type plays on the type that the action made, also when other type is selected
/// then. When the action made none, it plays on the selected type.
#[test]
fn a_style_for_selected_new_type_plays_on_the_type_of_the_run() {
    let create = |s: &mut Session, text: &str| {
        let made = s.execute("text.create", &json!({"x": 20, "y": 200, "text": text, "size": 12})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    };
    // The selection is set directly, as no step records how the type came to be selected.
    let pick = |s: &mut Session, id: NodeId| s.doc_mut().unwrap().selection.objects = vec![id];
    let size = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.size,
        _ => panic!("not type"),
    };
    let style = |s: &mut Session| s.execute("text.setRangeStyle", &json!({"typeSelection": true, "size": 30})).map(drop).unwrap();

    let (mut s, _) = seeded();
    let old = create(&mut s, "Before");
    let on_old = recorded(&mut s, |s| {
        pick(s, old);
        style(s);
    });
    let mut made = None;
    let on_new = recorded(&mut s, |s| {
        let new = create(s, "Title");
        pick(s, new);
        style(s);
        made = Some(new);
    });
    assert_eq!(on_old, [("text.setRangeStyle".to_string(), json!({"typeSelection": true, "size": 30}))]);
    let step = &on_new[picking(&on_new)].1;
    assert_eq!(step["selectedText"], json!({"ids": [made.unwrap().0]}), "{step}");

    let (mut play, _) = other_document();
    let other = create(&mut play, "Other");
    let mut steps = on_new.clone();
    steps.insert(picking(&on_new), ("select.set".into(), json!({"ids": [other.0]})));
    let again = recorded(&mut play, |s| {
        s.replay("command.batch", &batch(&steps)).unwrap();
    });
    // The action, and the one recorded while it plays.
    let first = newest(&play);
    assert_ne!(first, other);
    assert_eq!((size(&play, first), size(&play, other)), (30.0, 12.0), "the new type changes");
    play.replay("command.batch", &batch(&again)).unwrap();
    let second = newest(&play);
    assert_ne!(second, first);
    assert_eq!((size(&play, second), size(&play, other)), (30.0, 12.0), "the new type of the second action changes");
    pick(&mut play, other);
    play.replay("command.batch", &batch(&on_old)).unwrap();
    assert_eq!(size(&play, other), 30.0, "the selected type changes");
}

/// The path whose edge a neighbor lies on is the one of the run too, so the neighbor follows the curve that bends.
#[test]
fn a_neighbor_on_the_edge_of_new_art_follows_the_edge_of_the_run() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, |s| {
        let mut make = |command: &str, params: Value| s.execute(command, &params).unwrap()["id"].as_u64();
        let curve = make("path.create", json!({"d": "M100 100 C100 150 200 150 200 100"})).unwrap();
        let line = make("path.create", json!({"d": "M150 137.5 L150 200"})).unwrap();
        let handles = [(0, "out"), (1, "in")].map(|(anchor, which)| json!({"id": curve, "anchor": anchor, "which": which}));
        let follow = json!([{"id": line, "onEdges": [[0, 0, curve, 0, 0]]}]);
        make("path.moveHandles", json!({"handles": handles, "dx": 0, "dy": 40, "follow": follow}));
    });
    let end = |s: &Session| bounds(s, newest(s)).y0;
    assert!((end(&s) - 167.5).abs() < 1e-6, "{}", end(&s));
    let references = steps[picking(&steps)].1[PICKED_ART].as_object().unwrap();
    assert!(references.contains_key("/follow/0/onEdges/0/2"), "{references:?}");
    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps)).unwrap();
    assert!((end(&play) - 167.5).abs() < 1e-6, "{}", end(&play));
}

/// A dragged handle, a line that continues a path and a connector name their objects inside other
/// params: playback acts on the ones of the run, not on the art with the recorded ids.
#[test]
fn steps_that_name_new_art_inside_other_params_play_on_the_art_of_the_run() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, |s| {
        let mut make = |command: &str, params: Value| s.execute(command, &params).unwrap()["id"].as_u64();
        let curve = make("path.create", json!({"d": "M100 100 C100 150 200 150 200 100"})).unwrap();
        make("path.moveHandles", json!({"handles": [{"id": curve, "anchor": 0, "which": "out"}], "dx": 0, "dy": 40}));
        let end = json!({"id": curve, "end": "end"});
        make("shape.line", json!({"x1": 200, "y1": 100, "x2": 260, "y2": 100, "join": true, "joinStart": end}));
        let shape = make("shape.rectangle", json!({"x": 100, "y": 200, "width": 40, "height": 40})).unwrap();
        make("connector.create", json!({"start": [300, 300], "end": {"object": shape, "port": "right"}}));
    });
    let places: Vec<String> =
        steps.iter().filter_map(|(_, params)| params.get(PICKED_ART)?.as_object()).flat_map(|picked| picked.keys().cloned()).collect();
    assert_eq!(places, ["/handles/0/id", "/joinStart/id", "/end/object"]);

    // The bounds of the first layer's objects from number `from` on.
    let drawn = |s: &Session, from: usize| -> Vec<Rect> {
        s.doc().unwrap().doc.layers[0].children().unwrap()[from..].iter().map(|n| n.geometric_bounds().unwrap()).collect()
    };
    let (mut play, _) = other_document();
    let (there, earlier) = (objects(&play), drawn(&play, 0));
    play.replay("command.batch", &batch(&steps)).unwrap();
    assert_eq!(objects(&play), there + 3, "the curve with its line, the rectangle and the connector");
    assert_eq!(drawn(&play, there), drawn(&s, 1));
    assert_eq!(drawn(&play, 0)[..there], earlier, "other art stays");
    let children = play.doc().unwrap().doc.layers[0].children().unwrap();
    let bound = children[there + 2].extras().connector.and_then(|connector| connector.end).unwrap();
    assert_eq!(bound.object, children[there + 1].id);
}

/// A user slice is no object of the layers, but it has an id that a later step can name.
#[test]
fn a_step_that_names_a_new_slice_plays_on_the_slice_of_the_run() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, |s| {
        let slice = s.execute("object.slice.create", &json!({"x": 100, "y": 100, "width": 50, "height": 40})).unwrap()["id"].clone();
        s.execute("object.slice.move", &json!({"slices": [slice], "dx": 30, "dy": 0})).unwrap();
    });
    assert!(steps[picking(&steps)].1[PICKED_ART]["/slices/0"].is_string());

    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps)).unwrap();
    let rects = |s: &Session| s.doc().unwrap().doc.slices.iter().map(|slice| slice.rect).collect::<Vec<_>>();
    assert_eq!(rects(&play), [Rect::new(130.0, 100.0, 180.0, 140.0)]);
    assert_eq!(rects(&play), rects(&s));
}

/// A list can name art from before the recording beside new art, as in a drag of the handles of two
/// paths: the step then keeps its recorded ids.
#[test]
fn a_step_that_also_names_older_art_in_a_list_keeps_its_recorded_ids() {
    let (mut s, seed) = seeded();
    let steps = recorded(&mut s, |s| {
        let drawn = draw_rectangle(s);
        let handles = [seed, drawn].map(|id| json!({"id": id.0, "anchor": 0, "which": "out"}));
        s.execute("path.moveHandles", &json!({"handles": handles, "dx": 5, "dy": 5})).unwrap();
    });
    let (_, params) = steps.iter().find(|(command, _)| command == "path.moveHandles").unwrap();
    assert!(params.get(PICKED_ART).is_none(), "{params}");
}

/// Objects inside a group that the action made are named by their place among them.
#[test]
fn a_pick_inside_a_group_of_new_art_plays_on_the_same_object_of_the_run() {
    // A group of two rectangles, selected.
    let grouped = |(mut s, _): (Session, NodeId)| {
        let ids: Vec<u64> = [100, 200]
            .into_iter()
            .map(|x| s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap())
            .collect();
        s.execute("object.group", &json!({"ids": ids})).unwrap();
        let group = newest(&s);
        select(&mut s, &[group]);
        s
    };
    let mut s = grouped(seeded());
    let steps = recorded(&mut s, |s| {
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("edit.pasteInPlace", &json!({})).unwrap();
        let pasted = newest(s);
        let inside = s.doc().unwrap().doc.node(pasted).unwrap().children().unwrap()[1].id;
        select(s, &[inside]);
        nudge(s);
    });
    let reference = steps[picking(&steps)].1[PICKED_ART]["/ids/0"].as_str().unwrap();
    assert!(reference.ends_with(":in:1/2"), "{reference}");
    let mut play = grouped(other_document());
    play.replay("command.batch", &batch(&steps)).unwrap();
    let picked = selected(&play);
    assert_eq!(picked.len(), 1);
    assert_eq!(bounds(&play, picked[0]).x0, 240.0, "the second rectangle of the pasted group moved");
}

/// A recorded batch plays as steps of its own, so a step that names the art of an earlier step of the
/// same batch follows it too. A step whose art no other names gets no mark.
#[test]
fn a_step_of_a_batch_acts_on_the_art_of_an_earlier_step_of_it() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, |s| {
        let next = s.doc().unwrap().doc.peek_next_id();
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20, "select": false}},
            {"command": "shape.rectangle", "params": {"x": 100, "y": 200, "width": 20, "height": 20, "select": false}},
            {"command": "object.move", "params": {"ids": [next], "dx": 40, "dy": 0}}
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
    });
    let commands = steps[0].1["commands"].as_array().unwrap();
    let marked: Vec<bool> = commands.iter().map(|step| step["params"].get(MADE_ART).is_some()).collect();
    assert_eq!(marked, [true, false, false], "{commands:?}");
    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps)).unwrap();
    let art: Vec<f64> = play.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|node| bounds(&play, node.id).x0).collect();
    assert_eq!(art, [20.0, 60.0, 90.0, 120.0, 140.0, 100.0], "only the first new rectangle moved");
}

/// Recording adds a mark to a step only while playback takes one more. Past the limit, the later step keeps its recorded
/// ids, and the action still plays.
#[test]
fn recording_adds_no_mark_past_the_limit_of_a_step() {
    for (given, linked) in [(MAX_STEP_MARKS - 1, true), (MAX_STEP_MARKS, false)] {
        let marks: Vec<String> = (0..given).map(|n| format!("m{n}")).collect();
        let (mut s, _) = seeded();
        let steps = recorded(&mut s, |s| {
            let next = s.doc().unwrap().doc.peek_next_id();
            let commands = json!([
                {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20, (MADE_ART): marks}},
                {"command": "object.move", "params": {"ids": [next], "dx": 40, "dy": 0}}
            ]);
            s.execute("command.batch", &json!({"commands": commands})).unwrap();
            // The batch as a whole gets no mark either: its first step would play with one too many.
            s.execute("object.move", &json!({"ids": [next], "dx": 20, "dy": 0})).unwrap();
        });
        let commands = &steps[0].1["commands"];
        assert_eq!(commands[0]["params"][MADE_ART].as_array().map(Vec::len), Some(MAX_STEP_MARKS), "{given} given");
        assert_eq!(steps[0].1.get(MADE_ART), None, "{given} given");
        let links = [&commands[1]["params"], &steps[1].1].map(|params| params.get(PICKED_ART).is_some());
        assert_eq!(links, [linked; 2], "{given} given");
        let mut play = seeded().0;
        play.replay("command.batch", &batch(&steps)).unwrap();
        assert_eq!(bounds(&play, newest(&play)).x0, 160.0, "{given} given");
    }
}

/// Art from before the recording that Undo and Redo take away and bring back is not new art.
#[test]
fn art_from_before_the_recording_that_redo_brings_back_keeps_its_id() {
    let (mut s, seed) = seeded();
    let steps = recorded(&mut s, |s| {
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        select(s, &[seed]);
    });
    assert_eq!(steps.last().unwrap().1["ids"], json!([seed.0]));
    for (command, params) in &steps {
        assert_eq!((params.get(MADE_ART), params.get(PICKED_ART)), (None, None), "{command}");
    }
}

/// After a Revert, an id can be another object's in the file.
#[test]
fn a_reference_does_not_reach_art_that_a_revert_replaced() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let dir = vectorcraft_testkit::TempDir::new("action-art-revert");
    let path = dir.join("art.vectorcraft");
    let (mut play, _) = other_document();
    play.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut reverted = steps.clone();
    reverted.insert(making(&steps) + 1, ("file.revert".into(), json!({})));
    let error = play_step_by_step(&mut play, &reverted).unwrap_err().to_string();
    assert!(error.contains("reverted"), "{error}");
}

#[test]
fn a_step_whose_art_was_not_made_reports_it_and_changes_nothing() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let (made, pick) = (making(&steps), picking(&steps));
    let without: Vec<_> = steps.iter().enumerate().filter(|(i, _)| *i != made).map(|(_, step)| step.clone()).collect();
    let mut late = steps.clone();
    late.swap(made, pick);
    let mut fewer = steps.clone();
    let reference = fewer[pick].1[PICKED_ART]["/ids/0"].as_str().unwrap().replace("/1", "/2");
    fewer[pick].1[PICKED_ART]["/ids/0"] = json!(reference);
    let mut malformed = steps.clone();
    malformed[pick].1[PICKED_ART]["/ids/0"] = json!("nowhere");
    let mut misplaced = steps.clone();
    let reference = misplaced[pick].1[PICKED_ART]["/ids/0"].clone();
    misplaced[pick].1[PICKED_ART] = json!({"/ids/7": reference});
    let mut listed = steps.clone();
    listed[pick].1[PICKED_ART] = json!([reference]);
    let mut sized = steps.clone();
    let rectangle = json!({"x": 10, "y": 10, "width": 20, "height": 20, (PICKED_ART): {"/width": reference}});
    sized.push(("shape.rectangle".into(), rectangle));
    let mut unmarked = steps.clone();
    unmarked[made].1[MADE_ART] = json!("all");
    let mut elsewhere = steps.clone();
    elsewhere.insert(made + 1, ("file.new".into(), json!({"width": 100, "height": 100})));
    for (what, steps, reason) in [
        ("deleted", without, "a step that did not run before it"),
        ("moved after the pick", late, "a step that did not run before it"),
        ("another count", fewer, "(1, and 2 when recorded)"),
        ("malformed", malformed, "is not a reference to a step's art"),
        ("no such param", misplaced, "holds no object id"),
        ("a param that is no object id", sized, "holds no object id"),
        ("references of another type", listed, "must be an object"),
        ("marks of another type", unmarked, "must be a list of strings"),
        ("another document", elsewhere, "in another document"),
    ] {
        let (mut play, seed) = other_document();
        let (before, docs) = (play.doc().unwrap().doc.clone(), play.documents().len());
        let error = play.replay("command.batch", &batch(&steps)).unwrap_err().to_string();
        assert!(error.contains(reason), "{what}: {error}");
        assert_eq!((play.doc().unwrap().doc.clone(), play.documents().len()), (before, docs), "{what}");
        assert_eq!(selected(&play), [seed], "{what}");
    }
}

/// An action played while another one records is recorded as one batch, whose steps keep their
/// references.
#[test]
fn an_action_recorded_from_the_playback_of_another_plays_on_new_art_too() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let (mut second, _) = other_document();
    let nested = recorded(&mut second, |s| {
        s.replay("command.batch", &batch(&steps)).unwrap();
    });
    assert_eq!(nested.len(), 1);
    let (mut play, seed) = seeded();
    let seed_at = bounds(&play, seed);
    play.replay(&nested[0].0, &nested[0].1).unwrap();
    let new = newest(&play);
    assert_eq!((selected(&play), bounds(&play, new).x0), (vec![new], bounds(&s, newest(&s)).x0));
    assert_eq!(bounds(&play, seed), seed_at);
}

/// A step that runs on its own plays the recorded ids: no batch gives it the art of other steps.
#[test]
fn a_step_replayed_on_its_own_uses_the_recorded_ids() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let (mut play, _) = seeded();
    for (command, params) in &steps {
        play.replay(command, params).unwrap();
    }
    assert_eq!(selected(&play), [newest(&play)]);
    assert_eq!(bounds(&play, newest(&play)).x0, bounds(&s, newest(&s)).x0);
}

/// Each of `steps` as a batch of its own, as an action plays step by step.
fn play_step_by_step(s: &mut Session, steps: &[(String, Value)]) -> Result<()> {
    let mut art = ActionArt::default();
    for step in steps {
        s.set_action_art(art);
        s.replay("command.batch", &batch(std::slice::from_ref(step)))?;
        art = s.take_action_art().expect("the batch gives the art back");
    }
    Ok(())
}

/// An action recorded while another one plays step by step plays on the type that it makes itself, also when other
/// type is selected then. One recorded after the type was made leaves the type to the selection.
#[test]
fn a_step_by_step_playback_is_recorded_with_its_selected_new_type() {
    let create = |s: &mut Session, text: &str| {
        let made = s.execute("text.create", &json!({"x": 20, "y": 200, "text": text, "size": 12})).unwrap();
        NodeId(made["id"].as_u64().unwrap())
    };
    let look = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (t.plain_text(), t.runs[0].style.size),
        _ => panic!("not type"),
    };
    let (mut s, _) = seeded();
    let styled = recorded(&mut s, |s| {
        let new = create(s, "Title");
        s.doc_mut().unwrap().selection.objects = vec![new];
        s.execute("text.setRangeStyle", &json!({"typeSelection": true, "size": 30})).unwrap();
    });
    let at = picking(&styled);
    let style = styled[at].clone();
    let (new, reference) = (&style.1["selectedText"]["ids"][0], &style.1[PICKED_ART]["/selectedText/ids/0"]);
    assert!(new.is_u64() && reference.is_string(), "{style:?}");
    let letters = json!({"case": "upper", "selectedText": {"id": new, "start": 1, "end": 3}, (PICKED_ART): {"/selectedText/id": reference}});
    let case = ("type.changeCase".to_string(), letters);

    for (step, text, size) in [(style, "Title", 30.0), (case, "TITle", 12.0)] {
        let (mut play, _) = other_document();
        let other = create(&mut play, "Other");
        let mut steps = styled[..at].to_vec();
        steps.extend([("select.set".to_string(), json!({"ids": [other.0]})), step.clone()]);
        let again = recorded(&mut play, |s| play_step_by_step(s, &steps).unwrap());
        let first = newest(&play);
        play.replay("command.batch", &batch(&again)).unwrap();
        let second = newest(&play);
        assert!(first != other && second != first, "{}: each playback makes type", step.0);
        for (id, run) in [(first, "the action"), (second, "the one recorded from it")] {
            assert_eq!(look(&play, id), (text.to_string(), size), "{}: {run}", step.0);
        }
        assert_eq!(look(&play, other), ("Other".to_string(), 12.0), "{}: the selected type stays", step.0);

        let (mut late, _) = other_document();
        late.set_action_art(ActionArt::default());
        late.replay("command.batch", &batch(&styled[..at])).unwrap();
        let rest = recorded(&mut late, |s| {
            s.replay("command.batch", &batch(std::slice::from_ref(&step))).unwrap();
        });
        let kept = &batch(&rest)["commands"][0]["params"];
        assert_eq!((kept.get("selectedText"), kept.get(PICKED_ART)), (None, None), "{}: {kept}", step.0);
        assert_eq!(kept["typeSelection"], true, "{}: {kept}", step.0);
    }
}

/// After an Undo, new art gets the ids of the art undone. A step that names the undone art does not
/// act on the new art, and one that names art put back by Redo acts on it.
#[test]
fn a_reference_does_not_reach_art_with_the_id_of_undone_art() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let made = making(&steps);
    let undo = ("edit.undo".to_owned(), json!({}));

    let (mut play, _) = other_document();
    let mut redone = steps.clone();
    redone.splice(made + 1..made + 1, [undo.clone(), ("edit.redo".to_owned(), json!({}))]);
    play_step_by_step(&mut play, &redone).unwrap();
    assert_eq!(bounds(&play, newest(&play)).x0, bounds(&s, newest(&s)).x0);

    let (mut play, seed) = other_document();
    let mut replaced = steps.clone();
    let other = ("shape.rectangle".to_owned(), json!({"x": 300, "y": 300, "width": 20, "height": 20, "select": false}));
    replaced.splice(made + 1..made + 1, [undo, other]);
    let error = play_step_by_step(&mut play, &replaced).unwrap_err().to_string();
    assert!(error.contains("a step that did not run before it"), "{error}");
    assert_eq!((bounds(&play, newest(&play)).x0, selected(&play)), (300.0, vec![seed]));
}

#[test]
fn an_undo_between_batches_invalidates_art_even_when_its_id_is_reused() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let (mut play, seed) = other_document();
    let pick = picking(&steps);
    play.set_action_art(ActionArt::default());
    play.replay("command.batch", &batch(&steps[..pick])).unwrap();
    let art = play.take_action_art().unwrap();
    let drawn = newest(&play);
    play.execute("edit.undo", &json!({})).unwrap();
    let replacement = play.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20, "select": false})).unwrap();
    assert_eq!(replacement["id"], json!(drawn.0));
    select(&mut play, &[seed]);

    let (command, params) = &steps[pick];
    assert_eq!(art.step_params(&play, command, params), None, "the dialog of the step does not name the other object");

    play.set_action_art(art);
    let error = play.replay("command.batch", &batch(&steps[pick..])).unwrap_err().to_string();
    assert!(error.contains("a step that did not run before it"), "{error}");
    assert_eq!((bounds(&play, drawn).x0, selected(&play)), (300.0, vec![seed]));
}

#[test]
fn a_recorded_batch_that_closes_a_document_keeps_its_recorded_ids() {
    let (mut s, _) = seeded();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = json!({"x": 30, "y": 30, "width": 20, "height": 20, "select": false});
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    let from_closing_doc = newest(&s);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let steps = recorded(&mut s, |s| {
        s.execute("shape.rectangle", &rect).unwrap();
        assert_eq!(newest(s), from_closing_doc);
        s.execute("document.activate", &json!({"index": 1})).unwrap();
        let commands = json!([
            {"command": "select.set", "params": {"ids": [from_closing_doc.0]}},
            {"command": "file.close", "params": {}}
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
    });
    assert_eq!(s.documents().len(), 1);
    let (_, params) = steps.iter().find(|(command, _)| command == "command.batch").unwrap();
    let pick = params["commands"].as_array().unwrap().iter().find(|step| step["command"] == "select.set").unwrap();
    assert_eq!(pick["params"]["ids"], json!([from_closing_doc.0]));
    assert!(pick["params"].get(PICKED_ART).is_none(), "{pick}");
}

/// A recorded batch that draws, makes another document active and comes back plays as steps of its
/// own, which keep its art.
#[test]
fn the_art_of_a_batch_that_visits_another_document_is_kept() {
    let two_documents = |(mut s, seed): (Session, NodeId)| {
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        (s, seed)
    };
    let (mut s, _) = two_documents(seeded());
    let steps = recorded(&mut s, |s| {
        let commands = json!([
            {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20, "select": false}},
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "document.activate", "params": {"index": 0}}
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        let drawn = newest(s);
        select(s, &[drawn]);
        nudge(s);
    });
    let (mut play, _) = two_documents(other_document());
    play.replay("command.batch", &batch(&steps)).unwrap();
    assert_eq!((selected(&play), bounds(&play, newest(&play)).x0), (vec![newest(&play)], 140.0));
}

/// Canceling an undo group takes only its own steps out of a batch that also drew in another
/// document: a later step still finds the art of the step that stays.
#[test]
fn a_batch_keeps_the_art_of_its_other_steps_when_an_undo_group_is_canceled() {
    let (mut s, _) = seeded();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let there = objects(&s);
    let steps = recorded(&mut s, |s| {
        s.begin_undo_group();
        let rect = json!({"x": 30, "y": 30, "width": 20, "height": 20, "select": false});
        let commands = json!([
            {"command": "shape.rectangle", "params": rect},
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "shape.rectangle", "params": rect}
        ]);
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        s.end_undo_group(true);
        let kept = newest(s);
        select(s, &[kept]);
    });
    let first = s.documents()[0].doc.layers[0].children().map_or(0, |c| c.len());
    assert_eq!(first, there, "the cancel takes the first rectangle back");
    let (_, params) = steps.iter().find(|(command, _)| command == "command.batch").unwrap();
    let drew: Vec<&Value> = params["commands"].as_array().unwrap().iter().filter(|step| step["command"] == "shape.rectangle").collect();
    assert_eq!(drew.len(), 1, "{params}");
    let mark = drew[0]["params"][MADE_ART][0].as_str().unwrap();
    assert_eq!(steps[picking(&steps)].1[PICKED_ART], json!({"/ids/0": format!("{mark}:0/1")}));
}

/// The ids of a drop are those of the document it copies from.
#[test]
fn the_ids_of_a_drop_from_another_document_are_not_new_art() {
    let (mut s, seed) = seeded();
    let source = s.doc().unwrap().uid;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let steps = recorded(&mut s, |s| {
        let drawn = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64();
        assert_eq!(drawn, Some(seed.0), "both documents have an object with this id");
        s.execute("edit.dropSelection", &json!({"sourceDocument": source, "ids": [seed.0], "grab": [30, 30], "at": [200, 200]})).unwrap();
    });
    assert!(steps.iter().any(|(command, _)| command == "edit.dropSelection"), "{steps:?}");
    for (command, params) in &steps {
        assert_eq!((params.get(MADE_ART), params.get(PICKED_ART)), (None, None), "{command}");
    }
}

/// A script's commands are recorded as steps too.
#[test]
fn a_script_run_while_recording_records_which_art_its_commands_name() {
    let (mut s, _) = seeded();
    let source = "var r = vc.run('shape.rectangle', {x: 100, y: 100, width: 20, height: 20, select: false});\
                  vc.run('select.set', {ids: [r.id]}); vc.run('object.move', {dx: 40, dy: 0});";
    let steps = recorded(&mut s, |s| {
        s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    });
    assert!(making(&steps) < picking(&steps));
    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps)).unwrap();
    assert_eq!((selected(&play), bounds(&play, newest(&play)).x0), (vec![newest(&play)], 140.0));
}

#[test]
fn a_batch_over_files_takes_steps_with_references() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let mut params = batch(&steps);
    params["source"] = json!("datasets");
    check_params("action.batch", &params).unwrap();
    params["commands"][picking(&steps)]["params"]["idz"] = json!([1]);
    let error = check_params("action.batch", &params).unwrap_err().to_string();
    assert!(error.contains("idz"), "{error}");
}

#[test]
fn invalid_batch_marks_reach_only_the_first_step_and_stop_playback() {
    let invalid = [json!("mark"), json!(["mark", 42]), json!(vec!["mark"; MAX_ART_MARKS + 1]), json!(["é".repeat(MAX_ART_MARK_BYTES)])];
    let mut s = seeded().0;
    let before = objects(&s);
    for marks in invalid {
        let params = batch(&[(
            "command.batch".into(),
            json!({
                (MADE_ART): marks,
                "commands": [
                    {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20}},
                    {"command": "shape.rectangle", "params": {"x": 150, "y": 100, "width": 20, "height": 20}}
                ]
            }),
        )]);
        assert_eq!(params["commands"][0]["params"].get(MADE_ART), Some(&Value::Null));
        assert!(params["commands"][1]["params"].get(MADE_ART).is_none());
        let error = s.replay("command.batch", &params).unwrap_err().to_string();
        assert!(error.contains("batch step 0") && error.contains(MADE_ART), "{error}");
        assert_eq!(objects(&s), before);
    }
}

/// A batch and its step may each have the most and the longest marks, and params that are no object
/// stay as they are.
#[test]
fn the_steps_of_a_batch_play_with_its_marks_and_their_own() {
    let marks = |name: &str| (0..MAX_ART_MARKS).map(|n| format!("{name}{n:0>width$}", width = MAX_ART_MARK_BYTES - 1)).collect::<Vec<_>>();
    let rectangle = |x: u32| json!({"command": "shape.rectangle", "params": {"x": x, "y": 100, "width": 20, "height": 20, (MADE_ART): marks("s")}});
    let mut s = seeded().0;
    let before = objects(&s);
    let steps = [("command.batch".into(), json!({(MADE_ART): marks("b"), "commands": [rectangle(100), rectangle(150)]}))];
    s.replay("command.batch", &batch(&steps)).unwrap();
    assert_eq!(objects(&s), before + 2);

    for given in [json!({(MADE_ART): ["mark"]}), json!({(MADE_ART): "mark"})] {
        let mut params = json!(5);
        share_marks(&given, &mut params, 0);
        assert_eq!(params, json!(5), "{given}");
    }
}

#[test]
fn a_batch_with_discard_refuses_references() {
    let (mut s, seed) = seeded();
    for params in [json!({"ids": [seed.0], (PICKED_ART): {"/ids/0": "mark:0/1"}}), json!({"ids": [seed.0], (MADE_ART): ["mark"]})] {
        let discarded = json!({"discard": true, "commands": [{"command": "object.move", "params": params}]});
        let error = s.execute("command.batch", &discarded).unwrap_err().to_string();
        assert!(error.contains(PICKED_ART) && error.contains("discard"), "{error}");
    }
}

/// A batch over files finds the art its steps make in each file.
#[test]
fn a_batch_over_files_moves_the_new_art_of_each_file() {
    let (mut s, _) = seeded();
    let steps = recorded(&mut s, draw_pick_and_move);
    let dir = vectorcraft_testkit::TempDir::new("action-art-files");
    for (name, mut document) in [("a", seeded().0), ("b", other_document().0)] {
        document.execute("document.save", &json!({"path": dir.join(format!("{name}.vectorcraft")).to_string_lossy()})).unwrap();
    }
    let mut params = batch(&steps);
    params["folder"] = json!(dir.to_string_lossy());
    let mut play = Session::new();
    let result = play.execute("action.batch", &params).unwrap();
    assert_eq!((&result["count"], &result["failed"]), (&json!(2), &json!(0)), "{result}");
    let mut moved = Vec::new();
    for index in 0..play.documents().len() {
        play.execute("document.activate", &json!({"index": index})).unwrap();
        let new = newest(&play);
        moved.push(new);
        assert_eq!((bounds(&play, new).x0, selected(&play)), (140.0, vec![new]), "file {index}");
    }
    assert_eq!(moved.len(), 2);
    assert_ne!(moved[0], moved[1], "the ids differ between the files");
}

#[test]
fn recorded_operands_link_when_all_main_ids_can_link() {
    let (mut s, seed) = seeded();
    let steps = recorded(&mut s, |s| {
        let drawn = draw_rectangle(s);
        s.execute("layer.move", &json!({"ids": [drawn.0], "target": seed.0, "place": "below"})).unwrap();
        let layer = s.execute("layer.new", &json!({"name": "Destination"})).unwrap()["id"].as_u64().unwrap();
        let sub = s.execute("layer.newSublayer", &json!({"parent": layer, "name": "Inside"})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.move", &json!({"ids": [drawn.0], "target": layer})).unwrap();
        s.execute("layer.move", &json!({"ids": [seed.0, drawn.0], "target": sub})).unwrap();
    });
    let old_target = &steps.iter().find(|(id, _)| id == "layer.move").unwrap().1;
    assert!(old_target[PICKED_ART]["/ids/0"].is_string());
    assert!(old_target[PICKED_ART].get("/target").is_none());
    assert_eq!(old_target["target"], seed.0);
    let sub = &steps.iter().find(|(id, _)| id == "layer.newSublayer").unwrap().1;
    assert!(sub[PICKED_ART]["/parent"].is_string());
    let moves: Vec<&Value> = steps.iter().filter(|(id, _)| id == "layer.move").map(|(_, params)| params).collect();
    assert_eq!(moves.len(), 3);
    let (first, mixed) = (moves[1], moves[2]);
    assert!(first[PICKED_ART]["/ids/0"].is_string());
    assert!(first[PICKED_ART]["/target"].is_string());
    assert!(mixed.get(PICKED_ART).is_none());
    assert!(Session::action_reference_bytes("layer.newSublayer", sub) > 0);

    let (mut play, _) = other_document();
    play.replay("command.batch", &batch(&steps[..steps.len() - 1])).unwrap();
    let doc = &play.doc().unwrap().doc;
    let layer = doc.layers.iter().find(|node| node.name.as_deref() == Some("Destination")).unwrap();
    let children = layer.children().unwrap();
    assert!(children.iter().any(|node| node.name.as_deref() == Some("Inside")));
    assert!(children.iter().any(|node| node.geometric_bounds().is_some_and(|bounds| bounds.x0 == 100.0)));
}

#[test]
fn a_batch_records_new_art_but_leaves_redone_art_unmarked() {
    let (mut s, seed) = seeded();
    s.execute("edit.undo", &json!({})).unwrap();
    let steps = recorded(&mut s, |s| {
        s.execute(
            "command.batch",
            &json!({"commands": [
                {"command": "edit.redo"},
                {"command": "shape.rectangle", "params": {"x": 100, "y": 100, "width": 20, "height": 20}}
            ]}),
        )
        .unwrap();
        let drawn = newest(s);
        select(s, &[seed]);
        select(s, &[drawn]);
    });
    let (command, batch) = &steps[0];
    assert_eq!(command, "command.batch");
    assert!(batch.get(MADE_ART).is_none());
    assert!(batch["commands"][0]["params"].get(MADE_ART).is_none());
    assert!(batch["commands"][1]["params"][MADE_ART].is_array());
    assert!(steps[1].1.get(PICKED_ART).is_none());
    assert!(steps[2].1[PICKED_ART]["/ids/0"].is_string());
}
