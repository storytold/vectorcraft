//! Object › Transform › Transform Again as a step of `command.batch` or of a played action.

use craft_geom::Rect;
use serde_json::{Value, json};

use super::persp_select::persp_session;
use crate::action_art::ActionArt;
use crate::*;

const AGAIN: &str = "object.transformAgain";

/// A new document with a selected square whose left edge is at 107 after a move by 7.
fn moved_square() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 7, "dy": 0})).unwrap();
    (s, NodeId(id))
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).unwrap()
}

fn last_transform(s: &Session) -> Option<LastTransform> {
    s.doc().unwrap().last_transform.clone()
}

fn step(command: &str, params: &Value) -> Value {
    json!({"command": command, "params": params})
}

fn batch(steps: &[Value]) -> Value {
    json!({ "commands": steps })
}

/// Plays `actions` step by step, each step as a batch of its own.
fn play_step_by_step(s: &mut Session, actions: &[&[Value]]) {
    for steps in actions {
        let mut art = ActionArt::default();
        for step in *steps {
            s.set_action_art(art);
            s.replay("command.batch", &batch(std::slice::from_ref(step))).unwrap();
            art = s.take_action_art().expect("the batch gives the art back");
        }
    }
}

/// Plays the journal of `s` in a new session.
fn replayed(s: &Session) -> Session {
    let mut played = Session::new();
    for (id, p) in &s.journal {
        played.replay(id, p).unwrap();
    }
    played
}

/// The steps of a batch leave the art as the same commands do one by one, for each kind of transform. Transform Again
/// after the batch repeats the transform before it.
#[test]
fn a_repeat_in_a_batch_repeats_the_transform_in_it() {
    let anchors = |s: &mut Session, id: NodeId| {
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    };
    for (command, params, picks_anchors) in [
        ("object.move", json!({"dx": 20, "dy": 5}), false),
        ("object.scale", json!({"sx": 150, "sy": 120}), false),
        ("object.transformEach", json!({"moveH": 30}), false),
        ("path.moveAnchors", json!({"dx": 20, "dy": -10}), true),
    ] {
        let (mut alone, id) = moved_square();
        let (mut batched, same) = moved_square();
        if picks_anchors {
            anchors(&mut alone, id);
            anchors(&mut batched, same);
        }
        let before = last_transform(&batched);
        alone.execute(command, &params).unwrap();
        let once = bounds(&alone, id);
        alone.execute(AGAIN, &json!({})).unwrap();
        alone.execute(AGAIN, &json!({})).unwrap();
        assert_ne!(bounds(&alone, id), once, "{command}");

        let again = step(AGAIN, &json!({}));
        batched.execute("command.batch", &batch(&[step(command, &params), again.clone(), again])).unwrap();
        assert_eq!(bounds(&batched, same), bounds(&alone, id), "{command}");
        assert_eq!(last_transform(&batched), before, "{command}: after the batch");
        let played = replayed(&batched);
        assert_eq!(bounds(&played, same), bounds(&alone, id), "{command}: played back");
    }
}

#[test]
fn a_repeat_in_a_batch_repeats_the_perspective_move_in_it() {
    let transform = json!({"matrix": [1, 0, 0, 1, 25, 10]});
    let (mut alone, id) = persp_session();
    alone.execute("perspective.transform", &transform).unwrap();
    let once = bounds(&alone, id);
    alone.execute(AGAIN, &json!({})).unwrap();
    assert_ne!(bounds(&alone, id), once);

    let (mut batched, same) = persp_session();
    batched.execute("command.batch", &batch(&[step("perspective.transform", &transform), step(AGAIN, &json!({}))])).unwrap();
    assert_eq!(bounds(&batched, same), bounds(&alone, id));
}

/// In a new document, with nothing selected, the copies of the copied artboard make a row.
#[test]
fn a_repeat_in_a_batch_repeats_the_artboard_copy_in_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let copy = step("artboard.move", &json!({"index": 0, "dx": 900, "dy": 0, "copy": true}));
    s.execute("command.batch", &batch(&[copy, step(AGAIN, &json!({}))])).unwrap();
    let lefts = |s: &Session| s.doc().unwrap().doc.artboards.iter().map(|a| a.rect.x0).collect::<Vec<_>>();
    assert_eq!(lefts(&s), [0.0, 900.0, 1800.0]);
    assert_eq!(lefts(&replayed(&s)), [0.0, 900.0, 1800.0]);
    assert_eq!(last_transform(&s), None);
}

/// With nothing selected, a repeat of the artboard move before the batch runs after a transform of an object in it, and
/// a repeat of that transform is refused.
#[test]
fn a_repeat_with_nothing_selected_needs_an_artboard_move() {
    let (mut s, id) = moved_square();
    s.execute("artboard.move", &json!({"index": 0, "dx": 900, "dy": 0, "moveArt": false})).unwrap();
    let left = |s: &Session| s.doc().unwrap().doc.artboards[0].rect.x0;
    let steps = |params: Value| batch(&[step("object.move", &json!({"dx": 20, "dy": 0})), step("select.none", &json!({})), step(AGAIN, &params)]);
    let error = s.execute("command.batch", &steps(json!({}))).unwrap_err().to_string();
    assert!(error.contains(AGAIN), "{error}");
    assert_eq!((left(&s), bounds(&s, id).x0), (900.0, 107.0));
    s.execute("command.batch", &steps(json!({"inBatch": false}))).unwrap();
    assert_eq!((left(&s), bounds(&s, id).x0), (1800.0, 127.0));
}

/// `inBatch: false` repeats the transform before the batch, and so does a step with no transform before it in the batch.
#[test]
fn a_repeat_in_a_batch_can_repeat_the_transform_before_it() {
    let (mut s, id) = moved_square();
    let by_20 = step("object.move", &json!({"dx": 20, "dy": 0}));
    s.execute("command.batch", &batch(&[by_20, step(AGAIN, &json!({"inBatch": false}))])).unwrap();
    assert_eq!(bounds(&s, id).x0, 134.0);
    // The move by 20 of the batch before is not one of this batch.
    s.execute("command.batch", &batch(&[step(AGAIN, &json!({}))])).unwrap();
    assert_eq!(bounds(&s, id).x0, 141.0);
    for refused in [json!("no"), json!(true)] {
        let error = s.execute(AGAIN, &json!({ "inBatch": refused })).unwrap_err().to_string();
        assert!(error.contains("inBatch"), "{error}");
    }
}

/// `inBatch: false` in a document that nothing was transformed in before the batch fails, and the batch rolls back.
#[test]
fn a_repeat_that_opts_out_of_its_batch_needs_a_transform_before_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let by_20 = step("object.move", &json!({"dx": 20, "dy": 0}));
    let error = s.execute("command.batch", &batch(&[by_20, step(AGAIN, &json!({"inBatch": false}))])).unwrap_err().to_string();
    assert!(error.contains("no previous transform"), "{error}");
    assert_eq!(bounds(&s, NodeId(id)).x0, 100.0);
}

/// `artboards: false` after an artboard move in the batch repeats the transform of objects in the batch before it.
#[test]
fn a_repeat_in_a_batch_passes_over_its_artboard_move() {
    let (mut s, id) = moved_square();
    let steps = [
        step("object.move", &json!({"dx": 20, "dy": 0})),
        step("artboard.move", &json!({"index": 0, "dx": 900, "dy": 0, "moveArt": false})),
        step(AGAIN, &json!({"artboards": false})),
    ];
    s.execute("command.batch", &batch(&steps)).unwrap();
    assert_eq!((s.doc().unwrap().doc.artboards[0].rect.x0, bounds(&s, id).x0), (900.0, 147.0));
}

/// An action that plays step by step repeats its own transforms, and the next action does not repeat those of the first.
#[test]
fn a_repeat_in_an_action_played_step_by_step_repeats_the_transform_in_it() {
    let (mut s, id) = moved_square();
    let by_20 = step("object.move", &json!({"dx": 20, "dy": 0}));
    let again = step(AGAIN, &json!({}));
    let fill = step("paint.setFill", &json!({"color": "#ff0000"}));
    play_step_by_step(&mut s, &[&[by_20, fill.clone(), again.clone(), again.clone()], &[fill, again]]);
    assert_eq!(bounds(&s, id).x0, 107.0 + 3.0 * 20.0 + 7.0);
    assert_eq!(bounds(&replayed(&s), id), bounds(&s, id));
}

/// The steps of an `action.batch` step repeat a transform of the batch it is a step of.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_repeat_in_a_nested_batch_repeats_the_transform_of_the_outer_one() {
    let (mut s, id) = moved_square();
    s.execute("dataset.new", &json!({"name": "One"})).unwrap();
    let inner = json!({"source": "datasets", "commands": [step("select.set", &json!({"ids": [id.0]})), step(AGAIN, &json!({}))]});
    let result = s.execute("command.batch", &batch(&[step("object.move", &json!({"dx": 20, "dy": 0})), step("action.batch", &inner)])).unwrap();
    assert_eq!(result["results"][1]["failed"], 0, "{result}");
    assert_eq!(bounds(&s, id).x0, 147.0);
}

/// A batch that runs while the action waits, and that fails, transforms nothing or is a preview that is canceled, leaves
/// what the action repeats.
#[test]
fn a_batch_during_a_paused_action_leaves_what_the_action_repeats() {
    let (mut s, id) = moved_square();
    let by_20 = step("object.move", &json!({"dx": 20, "dy": 0}));
    s.set_action_art(ActionArt::default());
    s.replay("command.batch", &batch(std::slice::from_ref(&by_20))).unwrap();
    let art = s.take_action_art().unwrap();
    s.execute("command.batch", &batch(&[step("paint.setFill", &json!({"color": "#ff0000"}))])).unwrap();
    s.execute("command.batch", &batch(&[step("object.move", &json!({"dx": 1, "dy": 0})), step("no.such", &json!({}))])).unwrap_err();
    s.begin_interaction("Preview").unwrap();
    s.preview("command.batch", &batch(&[step("object.move", &json!({"dx": 3, "dy": 0}))])).unwrap();
    s.cancel_interaction().unwrap();
    s.set_action_art(art);
    s.replay("command.batch", &batch(&[step(AGAIN, &json!({}))])).unwrap();
    assert_eq!(bounds(&s, id).x0, 147.0);
    assert_eq!(bounds(&replayed(&s), id), bounds(&s, id));
}

/// A transform made between two batches of an action, as in a step's dialog, is the one the next batch repeats.
#[test]
fn a_repeat_in_an_action_repeats_a_transform_made_between_its_batches() {
    let (mut s, id) = moved_square();
    s.set_action_art(ActionArt::default());
    s.replay("command.batch", &batch(&[step("object.move", &json!({"dx": 20, "dy": 0}))])).unwrap();
    let art = s.take_action_art().unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.set_action_art(art);
    s.replay("command.batch", &batch(&[step(AGAIN, &json!({}))])).unwrap();
    assert_eq!(bounds(&s, id).x0, 107.0 + 20.0 + 3.0 + 3.0);
    assert_eq!(bounds(&replayed(&s), id), bounds(&s, id));
}

/// With Transform Again Follows Undo History, an Undo in a batch also takes back what the batch's steps made it repeat.
/// The Undo takes back the batch's move by 20. The repeat is then the move by 5 from before the batch, and it is still the
/// move by 20 when it does not follow the history.
#[test]
fn an_undo_in_a_batch_that_transform_again_follows_forgets_the_undone_transform() {
    for (follows, left) in [(true, 112.0 + 5.0), (false, 112.0 + 20.0)] {
        let (mut s, id) = moved_square();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let steps = [
            step("object.move", &json!({"dx": 20, "dy": 0})),
            step("edit.undo", &json!({"transformAgainFollowsHistory": follows})),
            step(AGAIN, &json!({})),
        ];
        s.execute("command.batch", &batch(&steps)).unwrap();
        assert_eq!(bounds(&s, id).x0, left, "follows: {follows}");
    }
}

/// A repeat run in an open preview does not repeat the preview, and neither does the batch the journal makes of them.
#[test]
fn a_repeat_in_an_open_preview_plays_back_as_it_ran() {
    let (mut s, id) = moved_square();
    let other = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [other]})).unwrap();
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, 20, 0]})).unwrap();
    s.execute(AGAIN, &json!({})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.journal.last().unwrap().0, "command.batch");
    let played = replayed(&s);
    for s in [&s, &played] {
        assert_eq!((bounds(s, id).x0, bounds(s, NodeId(other)).x0), (127.0, 307.0));
    }
}
