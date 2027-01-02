//! An undo group that begins, ends or is canceled in a `command.batch`: a cancel takes back what was done since the
//! group began, and everything from before it stays. The journal plays back to the same state.

use serde_json::{Value, json};
use vectorcraft_engine_test_support::session;

use super::{history_document::steps, plugin_tools::steps as labels};
use crate::*;

/// A new session after a playback of the journal of `s` as saved steps.
fn replayed(s: &Session) -> Session {
    let mut played = Session::new();
    for (id, params) in &s.journal {
        played.replay(id, params).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    }
    played
}

/// Every open document of `s`, as JSON.
fn documents(s: &Session) -> Vec<Value> {
    s.documents().iter().map(|st| serde_json::to_value(&*st.doc).unwrap()).collect()
}

fn rect_step(x: i32) -> Value {
    step("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))
}

fn step(command: &str, params: Value) -> Value {
    json!({"command": command, "params": params})
}

fn begin() -> Value {
    step("edit.undoGroup.begin", json!({}))
}

fn end() -> Value {
    step("edit.undoGroup.end", json!({}))
}

fn cancel() -> Value {
    step("edit.undoGroup.end", json!({"cancel": true}))
}

fn undo() -> Value {
    step("edit.undo", json!({}))
}

fn redo() -> Value {
    step("edit.redo", json!({}))
}

fn fill(color: &str) -> Value {
    step("paint.setFill", json!({"color": color}))
}

fn move_by(dx: i32) -> Value {
    step("object.move", json!({"dx": dx, "dy": 0}))
}

fn batch(commands: &[Value]) -> Value {
    step("command.batch", json!({"label": "Steps", "commands": commands}))
}

/// Runs each command in a new session with one document.
fn played(commands: &[Value]) -> Session {
    let mut s = session();
    play(&mut s, commands);
    s
}

fn play(s: &mut Session, commands: &[Value]) {
    for command in commands {
        let id = command["command"].as_str().unwrap();
        s.execute(id, &command["params"]).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
}

/// The rectangle that the first command of a new session makes.
fn first_rect() -> NodeId {
    played(&[rect_step(10)]).doc().unwrap().selection.objects[0]
}

fn select_first() -> Value {
    step("select.set", json!({"ids": [first_rect().0]}))
}

/// The left edge of `node`, in whole points.
fn left(node: &vectorcraft_doc::Node) -> i64 {
    node.geometric_bounds().unwrap().x0.round() as i64
}

/// The left edges of the paths of document `index`, from left to right.
fn lefts(s: &Session, index: usize) -> Vec<i64> {
    let mut lefts = Vec::new();
    s.documents()[index].doc.walk(|node| {
        if matches!(node.kind, NodeKind::Path { .. }) {
            lefts.push(left(node));
        }
    });
    lefts.sort_unstable();
    lefts
}

fn selected_lefts(s: &Session) -> Vec<i64> {
    let st = s.doc().unwrap();
    st.selection.objects.iter().map(|id| left(st.doc.node(*id).unwrap())).collect()
}

/// What a list of commands leaves.
struct Case {
    name: &'static str,
    commands: Vec<Value>,
    /// The left edges of the objects, and of the selected ones.
    lefts: &'static [i64],
    selected: &'static [i64],
    /// The undo and redo steps.
    steps: (usize, usize),
}

fn check(cases: Vec<Case>) {
    for Case { name, commands, lefts: objects, selected, steps: kept } in cases {
        let s = played(&commands);
        let again = replayed(&s);
        assert_eq!(documents(&again), documents(&s), "{name}: the journal gives the same document");
        for (s, when) in [(&s, "run"), (&again, "played back")] {
            assert_eq!(lefts(s, 0), objects, "{name}, {when}: the objects");
            assert_eq!(selected_lefts(s), selected, "{name}, {when}: the selected objects");
        }
        assert_eq!(steps(&s), kept, "{name}: the undo and redo steps");
        assert_eq!(steps(&again), kept, "{name}, played back: the undo and redo steps");
    }
}

/// The steps of the batch from before the group stay, with the selection from when the group began.
#[test]
fn a_canceled_group_keeps_what_the_batch_did_before_it() {
    let [r10, r30, r50, r90] = [10, 30, 50, 90].map(rect_step);
    check(vec![
        Case {
            name: "begun and canceled in one batch",
            commands: vec![r10.clone(), batch(&[begin(), r50.clone(), cancel()])],
            lefts: &[10],
            selected: &[10],
            steps: (1, 0),
        },
        Case {
            name: "after an edit of the same batch",
            commands: vec![batch(&[r10.clone(), begin(), r50.clone(), cancel()])],
            lefts: &[10],
            selected: &[10],
            steps: (1, 0),
        },
        Case {
            name: "between two edits of the same batch",
            commands: vec![r10.clone(), batch(&[r30.clone(), begin(), r50.clone(), cancel(), r90.clone()])],
            lefts: &[10, 30, 90],
            selected: &[90],
            steps: (2, 0),
        },
        Case {
            name: "between two edits of the same batch, then Undo",
            commands: vec![r10.clone(), batch(&[r30.clone(), begin(), r50.clone(), cancel(), r90.clone()]), undo()],
            lefts: &[10],
            selected: &[10],
            steps: (1, 1),
        },
        Case {
            name: "canceled after the batch that made the first object",
            commands: vec![batch(&[r10.clone(), begin(), r50.clone()]), cancel()],
            lefts: &[10],
            selected: &[10],
            steps: (1, 0),
        },
        Case {
            name: "canceled after the batch",
            commands: vec![r10.clone(), batch(&[r50.clone(), begin(), r90.clone()]), cancel()],
            lefts: &[10, 50],
            selected: &[50],
            steps: (2, 0),
        },
        Case {
            name: "after an Undo in the batch",
            commands: vec![r10.clone(), batch(&[undo(), r50.clone(), begin(), r90.clone()]), cancel()],
            lefts: &[50],
            selected: &[50],
            steps: (1, 0),
        },
        Case {
            name: "the second group of a batch whose first group is kept",
            commands: vec![r10.clone(), batch(&[begin(), r30.clone(), end(), begin(), r50.clone()]), cancel()],
            lefts: &[10, 30],
            selected: &[30],
            steps: (2, 0),
        },
        Case {
            name: "the second group of a batch whose first group is canceled too",
            commands: vec![r10.clone(), batch(&[begin(), r30.clone(), cancel(), begin(), r50.clone()]), cancel()],
            lefts: &[10],
            selected: &[10],
            steps: (1, 0),
        },
        Case {
            name: "a selection made in the batch before the group",
            commands: vec![r10.clone(), r50.clone(), batch(&[select_first(), begin(), fill("#ff0000")]), cancel()],
            lefts: &[10, 50],
            selected: &[10],
            steps: (2, 0),
        },
        Case {
            name: "a selection made in the batch before the group, with an Undo and a Redo in the group",
            commands: vec![r10, r50, batch(&[select_first(), begin(), fill("#ff0000"), undo(), redo()]), cancel()],
            lefts: &[10, 50],
            selected: &[10],
            steps: (2, 0),
        },
    ]);
}

/// A batch step that cancels a group begun before the batch takes back the group's edits, also those of the batch.
#[test]
fn a_batch_cancels_a_group_begun_before_it() {
    let [r10, r30, r50, r90] = [10, 30, 50, 90].map(rect_step);
    check(vec![
        Case {
            name: "the batch made the group's first edit",
            commands: vec![r10.clone(), begin(), batch(&[r50.clone(), cancel()])],
            lefts: &[10],
            selected: &[10],
            steps: (1, 0),
        },
        Case {
            name: "the group has an edit from before the batch",
            commands: vec![r10.clone(), begin(), r30.clone(), batch(&[r50.clone(), cancel(), r90.clone()])],
            lefts: &[10, 90],
            selected: &[90],
            steps: (2, 0),
        },
        Case {
            name: "the batch begins another group, which is canceled after it",
            commands: vec![r10, begin(), batch(&[r30, cancel(), r50, begin(), r90]), cancel()],
            lefts: &[10, 50],
            selected: &[50],
            steps: (2, 0),
        },
    ]);
}

/// The steps to redo that the batch cleared come back with a cancel when the batch's own edits before the group take each
/// other back.
#[test]
fn a_cancel_brings_back_the_steps_to_redo() {
    let [r10, r50, r90] = [10, 50, 90].map(rect_step);
    let undone = |last: &[Value]| [&[r10.clone(), r50.clone(), undo()][..], last].concat();
    let colored = |last: &[Value]| {
        let batch = batch(&[fill("#00ff00"), fill("#ff0000"), begin(), fill("#0000ff")]);
        [&[r10.clone(), fill("#ff0000"), r50.clone(), undo(), select_first(), batch, cancel()][..], last].concat()
    };
    check(vec![
        Case {
            name: "only the group edited",
            commands: undone(&[batch(&[begin(), r90.clone(), cancel()])]),
            lefts: &[10],
            selected: &[10],
            steps: (1, 1),
        },
        Case {
            name: "Redo in the batch after the cancel",
            commands: undone(&[batch(&[begin(), r90.clone(), cancel(), redo()])]),
            lefts: &[10, 50],
            selected: &[50],
            steps: (2, 0),
        },
        Case { name: "two fills before the group give the color from before", commands: colored(&[]), lefts: &[10], selected: &[10], steps: (2, 1) },
        Case { name: "Redo after two fills before the group", commands: colored(&[redo()]), lefts: &[10, 50], selected: &[50], steps: (3, 0) },
        Case {
            name: "a move and the move back are steps of their own",
            commands: undone(&[batch(&[move_by(5), begin(), end(), move_by(-5), begin(), r90.clone()]), cancel()]),
            lefts: &[10],
            selected: &[10],
            steps: (1, 1),
        },
        Case {
            name: "Redo after a move and the move back",
            commands: undone(&[batch(&[move_by(5), begin(), end(), move_by(-5), begin(), r90.clone()]), cancel(), redo()]),
            lefts: &[10, 50],
            selected: &[50],
            steps: (2, 0),
        },
    ]);
}

/// A group that begins and ends in one batch stays in the batch's undo step. One that is still open after the batch is an
/// undo step of its own.
#[test]
fn a_group_left_open_by_a_batch_is_an_undo_step_of_its_own() {
    let [r10, r30, r50] = [10, 30, 50].map(rect_step);
    let pairs: Vec<Value> = std::iter::repeat_n([begin(), r30.clone(), end()], 20).flatten().collect();
    let canceled: Vec<Value> = std::iter::repeat_n([begin(), r30.clone(), cancel()], 20).flatten().collect();
    check(vec![
        Case {
            name: "ended in the batch",
            commands: vec![batch(&[r30.clone(), begin(), r50.clone(), end()]), undo()],
            lefts: &[],
            selected: &[],
            steps: (0, 1),
        },
        Case {
            name: "ended after the batch",
            commands: vec![batch(&[r30.clone(), begin(), r50.clone()]), end(), undo()],
            lefts: &[30],
            selected: &[30],
            steps: (1, 1),
        },
        Case {
            name: "twenty groups ended in the batch",
            commands: vec![r10.clone(), batch(&pairs), undo()],
            lefts: &[10],
            selected: &[10],
            steps: (1, 1),
        },
        Case { name: "twenty groups canceled in the batch", commands: vec![r10, batch(&canceled)], lefts: &[10], selected: &[10], steps: (1, 0) },
    ]);

    let rectangle = labels(&played(&[rect_step(50)])).concat();
    let fill_first = [select_first(), begin(), select_first(), rect_step(50), fill("#ff0000")];
    assert_eq!(labels(&played(&[batch(&[r30.clone(), begin(), r50.clone()])])), ["Steps", rectangle.as_str()], "named by its first edit");
    assert_eq!(labels(&played(&[rect_step(10), batch(&fill_first)])), [rectangle.as_str(); 2], "a selection does not name it");
    let named = step("edit.undoGroup.begin", json!({"label": "Art"}));
    assert_eq!(labels(&played(&[batch(&[r30, named, r50])])), ["Steps", "Art"], "named by its label");
}

/// The undo step of a group that a batch leaves open is named like the step of its first edit alone: a frontend can
/// translate the name of the command or the effect in it.
#[test]
fn a_group_left_open_by_a_batch_keeps_the_parts_of_its_name() {
    let redefine = step("graphicStyle.redefine", json!({"name": "S"}));
    let feather = step("effect.apply", json!({"effect": "stylize.feather"}));
    let parts = |s: &Session| {
        let e = s.doc().unwrap().history.undo.last().unwrap();
        (e.label.clone(), e.named().cloned(), e.effect())
    };
    let setup = [rect_step(10), step("graphicStyle.new", json!({"name": "S"})), fill("#ff0000")];
    for (edit, named, effect) in [(redefine, true, None), (feather, false, Some("stylize.feather"))] {
        let alone = parts(&played(&[&setup[..], &[move_by(5), edit.clone()]].concat()));
        assert_eq!((alone.1.is_some(), alone.2), (named, effect), "{edit}: the step of the edit alone");
        for label in ["Steps", alone.0.as_str()] {
            let steps = step("command.batch", json!({"label": label, "commands": [move_by(5), begin(), edit.clone()]}));
            let in_group = played(&[&setup[..], &[steps]].concat());
            assert_eq!(parts(&in_group), alone, "{edit}: the step of the group in the batch {label}");
        }
    }
}

/// The last color and the newest recent color are those from before a canceled group, and the group's color is not among
/// the recent ones, whether the color and the cancel are steps of a batch or not. A group that changed only the paint for
/// new art has nothing to take back and keeps its color, also when the same cancel ends a group with edits in another
/// document. A playback of the journal gives the same ones.
#[test]
fn a_cancel_keeps_the_color_applied_before_the_group() {
    let [red, blue, green] = ["#ff0000", "#0000ff", "#00ff00"];
    let activate = |index: usize| step("document.activate", json!({"index": index}));
    let new = step("file.new", json!({"width": 200, "height": 100}));
    let two = [rect_step(10), new, rect_step(20), activate(0)];
    let opened = [rect_step(10), fill(red), begin(), two[1].clone(), rect_step(20)];
    let moved = batch(&[fill(red), begin(), fill(blue), activate(1), move_by(5), cancel()]);
    let colored = batch(&[begin(), fill(blue), activate(1), fill(red), cancel()]);
    let second = played(&two[..3]).doc().unwrap().selection.objects[0];
    let object_only = step("paint.setFill", json!({"color": green, "ids": [second.0], "objectOnly": true}));
    let object_only = batch(&[fill(red), begin(), fill(blue), activate(1), object_only, cancel()]);
    let group = [rect_step(10), step("object.group", json!({}))];
    let made = played(&group).doc().unwrap().selection.objects[0];
    let leave = step("object.exitIsolation", json!({"all": true}));
    let leave = batch(&[fill(red), begin(), fill(blue), leave, cancel()]);
    let isolated = [step("object.isolate", json!({"id": made.0})), select_first(), leave];
    let none = step("select.none", json!({}));
    let new_art = [fill(green), none.clone(), begin(), fill(red), activate(1), begin(), fill(blue), cancel()];
    let last = step("paint.lastColor", json!({}));
    let undone = batch(&[fill(red), begin(), fill(blue), activate(1), fill(green), undo(), last, cancel()]);
    let mut remembered = fill(blue);
    remembered["standalonePaints"] = json!(true);
    let rows = [
        ("a color that a step of the group remembered", vec![rect_step(10), batch(&[fill(red), begin(), remembered, cancel()])], red, blue),
        ("an object in the group", vec![rect_step(10), batch(&[fill(red), begin(), rect_step(50), cancel()])], red, blue),
        ("a color in the group", vec![rect_step(10), batch(&[fill(red), begin(), fill(blue), cancel()])], red, blue),
        ("a color undone in the group", vec![rect_step(10), batch(&[fill(red), begin(), fill(blue), undo(), cancel()])], red, blue),
        ("isolation ended after a color in the group", [&group[..], &isolated].concat(), red, blue),
        ("only the paint for new art in the group", vec![rect_step(10), batch(&[fill(red), none, begin(), fill(blue), cancel()])], blue, red),
        ("a group begun before the batch", vec![rect_step(10), fill(red), begin(), batch(&[fill(blue), cancel()])], red, blue),
        ("a color in the group before the batch", vec![rect_step(10), fill(red), begin(), fill(blue), batch(&[rect_step(50), cancel()])], red, blue),
        ("a cancel after the batch", vec![rect_step(10), batch(&[fill(red), begin(), fill(blue)]), cancel()], red, blue),
        ("no batch", vec![rect_step(10), fill(red), begin(), fill(blue), cancel()], red, blue),
        ("a color in a document opened while the group is open", [&opened[..], &[fill(blue), cancel()]].concat(), red, blue),
        (
            "the second of two groups",
            vec![rect_step(10), batch(&[fill(red), begin(), fill(blue), end(), begin(), fill(green), cancel()])],
            blue,
            green,
        ),
        ("a move in another document after the begin", [&two[..], &[moved]].concat(), red, blue),
        ("a color that is not remembered in another document", [&two[..], &[object_only]].concat(), red, blue),
        ("a color undone and applied again in another document", [&two[..], &[undone]].concat(), green, blue),
        ("a color in another document after the begin", [&two[..], &[colored]].concat(), red, blue),
        ("only the paint for new art in one of two groups", [&two[..], &new_art].concat(), red, blue),
        ("only the paint for new art in one of two groups, in a batch", [&two[..], &[batch(&new_art)]].concat(), red, blue),
    ];
    for (name, commands, newest, absent) in rows {
        let s = played(&commands);
        for (s, when) in [(&s, "run"), (&replayed(&s), "played back")] {
            let recent: Vec<String> = s.recent_colors.iter().map(|color| color.to_hex()).collect();
            assert_eq!((s.last_solid.to_hex().as_str(), recent[0].as_str()), (newest, newest), "{name}, {when}");
            assert!(!recent.iter().any(|color| color == absent), "{name}, {when}: {recent:?}");
        }
    }
}

/// With a group open in each of two documents, a cancel takes back the colors of the canceled group only, whether the
/// other group is still open, was kept or is canceled as well.
#[test]
fn a_cancel_keeps_the_color_applied_in_the_group_of_another_document() {
    type End = fn(&mut Session, UndoScope, UndoScope);
    let [green, red, blue] = ["#00ff00", "#ff0000", "#0000ff"];
    let new = step("file.new", json!({"width": 200, "height": 100}));
    let rows: [(&str, End, &[&str]); _] = [
        (
            "the second, after the first is kept",
            |s, first, _| {
                s.end_undo_scope(first, false);
                s.end_undo_group(true);
            },
            &[red, green],
        ),
        ("the second, while the first is open", |s, _, second| s.end_undo_scope(second, true), &[red, green]),
        ("the first, while the second is open", |s, first, _| s.end_undo_scope(first, true), &[blue, green]),
        ("both at once", |s, _, _| s.end_undo_group(true), &[green]),
    ];
    for (name, end, colors) in rows {
        let mut s = played(&[rect_step(10), fill(green)]);
        let first = s.begin_undo_scope().unwrap();
        s.begin_undo_group();
        play(&mut s, &[fill(red), new.clone(), rect_step(20)]);
        let second = s.begin_undo_scope().unwrap();
        s.begin_undo_group();
        play(&mut s, &[fill(blue)]);
        end(&mut s, first, second);
        let recent: Vec<String> = s.recent_colors.iter().map(|color| color.to_hex()).collect();
        assert_eq!(recent, colors, "{name}: the recent colors");
        assert_eq!(s.last_solid.to_hex(), colors[0], "{name}: the last color");
    }
}

/// A cancel gives the recent colors from before its group, also when the open group of another document applied more
/// colors than the list holds, one of them twice, and the last ones in a batch.
#[test]
fn a_cancel_keeps_a_full_list_of_recent_colors_from_the_group_of_another_document() {
    let mut s = played(&[rect_step(10), fill("#ffffff")]);
    s.begin_undo_group();
    let reds: Vec<Value> = (0..Session::RECENT_MAX + 5).map(|at| fill(&format!("#{:02x}0000", at * 4))).collect();
    play(&mut s, &reds);
    play(&mut s, &[reds[20].clone(), batch(&[fill("#00ff00"), fill("#00ffff")])]);
    let before = (s.last_solid, s.recent_colors.clone());
    assert_eq!(before.1.len(), Session::RECENT_MAX, "the list is full");

    play(&mut s, &[step("file.new", json!({"width": 200, "height": 100})), rect_step(20)]);
    let second = s.begin_undo_scope().unwrap();
    s.begin_undo_group();
    play(&mut s, &[fill("#0000ff")]);
    assert_eq!(s.last_solid.to_hex(), "#0000ff", "the second group applied its color");
    s.end_undo_scope(second, true);
    assert_eq!((s.last_solid, s.recent_colors), before);
}

/// A color that a kept group applied, and that was also applied outside the groups, counts once. A cancel of the group
/// that is still open then gives a full list of recent colors.
#[test]
fn a_cancel_keeps_a_full_list_of_recent_colors_when_a_kept_group_applied_one_of_them_too() {
    let new = step("file.new", json!({"width": 200, "height": 100}));
    let [blue, red, green] = ["#0000ff", "#ff0000", "#00ff00"];
    let mut s = played(&[rect_step(10)]);
    let first = s.begin_undo_scope().unwrap();
    s.begin_undo_group();
    play(&mut s, &[fill(blue), fill(red), new.clone(), rect_step(20), fill(red), new.clone(), rect_step(30)]);
    let second = s.begin_undo_scope().unwrap();
    s.begin_undo_group();
    play(&mut s, &[fill(green), new, rect_step(40)]);
    s.end_undo_scope(first, false);
    let grays: Vec<String> = (1..Session::RECENT_MAX - 1).map(|at| format!("#{at:02x}{at:02x}{at:02x}")).collect();
    let fills: Vec<Value> = grays.iter().map(|gray| fill(gray)).collect();
    play(&mut s, &fills);
    s.end_undo_scope(second, true);
    let recent: Vec<String> = s.recent_colors.iter().map(|color| color.to_hex()).collect();
    let applied: Vec<String> = [blue, red].map(String::from).into_iter().chain(grays).rev().collect();
    assert_eq!(recent, applied);
}

/// A cancel also takes back the color that an `action.batch` step of the group remembered as it ended.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_cancel_takes_back_the_color_of_an_action_batch_in_the_group() {
    let [red, blue] = ["#ff0000", "#0000ff"];
    let set = step("dataset.new", json!({"name": "One"}));
    let action = step("action.batch", json!({"source": "datasets", "commands": [select_first(), fill(blue)]}));
    for (name, commands) in [
        ("in a batch", vec![batch(&[fill(red), begin(), action.clone(), cancel()])]),
        ("after the batch", vec![batch(&[fill(red), begin(), action.clone()]), cancel()]),
        ("without an outer batch", vec![fill(red), begin(), action, cancel()]),
    ] {
        let mut s = played(&[rect_step(10), set.clone()]);
        let canceled = commands.len() - 1;
        play(&mut s, &commands[..canceled]);
        if canceled > 0 {
            assert_eq!(s.last_solid.to_hex(), blue, "{name}: the action applied its color");
        }
        play(&mut s, &commands[canceled..]);
        let recent: Vec<String> = s.recent_colors.iter().map(|color| color.to_hex()).collect();
        assert_eq!((s.last_solid.to_hex().as_str(), recent), (red, vec![red.to_string()]), "{name}");
    }
}

/// Apply Last Color in a batch gives the newest remembered color, also with an undo group that began in the batch and ends
/// without a cancel. A playback of the journal gives the same one.
#[test]
fn apply_last_color_in_a_batch_follows_a_group_that_is_kept() {
    let [red, blue, green] = ["#ff0000", "#0000ff", "#00ff00"];
    let activate = |index: usize| step("document.activate", json!({"index": index}));
    let new = step("file.new", json!({"width": 200, "height": 100}));
    let last = step("paint.lastColor", json!({}));
    let mut remembered = fill(blue);
    remembered["standalonePaints"] = json!(true);
    let after = batch(&[fill(red), begin(), move_by(5), undo(), end(), last.clone()]);
    let other = batch(&[fill(red), begin(), remembered, activate(1), move_by(5), undo(), last, end()]);
    for (name, commands, newest) in [
        ("an Undo in the group", vec![rect_step(10), fill(green), after], red),
        ("a color that a step of the group remembered", vec![rect_step(10), new, rect_step(20), activate(0), fill(green), other], blue),
    ] {
        let s = played(&commands);
        for (s, when) in [(&s, "run"), (&replayed(&s), "played back")] {
            assert_eq!((s.last_solid.to_hex().as_str(), s.recent_colors[0].to_hex().as_str()), (newest, newest), "{name}, {when}");
        }
    }
}

/// The active Appearance row, the selected gradient stop, isolation and what Transform Again repeats are those from when
/// the group began, and a playback of the journal gives the same ones.
#[test]
fn a_cancel_restores_the_state_from_the_begin() {
    let row = |index: usize| step("appearance.setActiveItem", json!({"index": index}));
    let add_fill = || step("appearance.addFill", json!({}));
    let s = played(&[rect_step(10), add_fill(), row(0), batch(&[row(2), begin(), add_fill()]), cancel()]);
    assert_eq!(s.appearance_item(), Some(2), "the row chosen in the batch before the group");
    assert_eq!(replayed(&s).appearance_item(), Some(2), "the row after playback");

    let stop = |index: usize| step("gradient.selectStop", json!({"index": index}));
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    let gradient = step("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
    let turn = step("paint.editGradient", json!({"angle": 45}));
    let s = played(&[rect_step(10), gradient, stop(1), batch(&[stop(2), begin(), turn]), cancel()]);
    assert_eq!(s.selected_stop(), Some(2), "the stop selected in the batch before the group");
    assert_eq!(replayed(&s).selected_stop(), Some(2), "the stop after playback");

    let leave = step("object.exitIsolation", json!({"all": true}));
    let group = [rect_step(10), step("object.group", json!({}))];
    let made = played(&group).doc().unwrap().selection.objects[0];
    let isolate = step("object.isolate", json!({"id": made.0}));
    let s = played(&[&group[..], &[isolate, batch(&[leave, begin(), rect_step(90)]), cancel()]].concat());
    for (s, when) in [(&s, "run"), (&replayed(&s), "played back")] {
        let st = s.doc().unwrap();
        assert_eq!(st.isolation, None, "{when}: isolation ended before the group");
        assert_eq!(st.selection.objects, [made], "{when}: the group selected as isolation ended");
    }

    let again = step("object.transformAgain", json!({}));
    check(vec![Case {
        name: "Transform Again repeats the move from before the group",
        commands: vec![rect_step(10), move_by(5), batch(&[begin(), move_by(40), cancel(), again])],
        lefts: &[20],
        selected: &[20],
        steps: (3, 0),
    }]);
}

/// A batch that fails after its step canceled a group leaves everything as it was before the batch, with the group open.
#[test]
fn a_batch_that_fails_after_a_cancel_leaves_the_group_open() {
    let wrong = step("gradient.selectStop", json!({"index": 99}));
    for commands in [
        vec![rect_step(50), cancel(), wrong.clone()],
        vec![rect_step(50), cancel(), begin(), rect_step(90), wrong.clone()],
        vec![rect_step(50), cancel(), begin(), rect_step(90), cancel(), rect_step(70), wrong],
    ] {
        let mut s = played(&[rect_step(10), begin(), rect_step(30)]);
        let entries = s.journal.len();
        s.execute("command.batch", &batch(&commands)["params"]).unwrap_err();
        assert_eq!(lefts(&s, 0), [10, 30], "{commands:?}");
        assert_eq!((selected_lefts(&s), steps(&s)), (vec![30], (2, 0)), "{commands:?}");
        assert_eq!(s.journal.len(), entries, "{commands:?}: the journal");
        play(&mut s, &[cancel()]);
        assert_eq!((lefts(&s, 0), steps(&s)), (vec![10], (1, 0)), "{commands:?}: the group was open");
        assert_eq!(documents(&replayed(&s)), documents(&s), "{commands:?}: the journal after the cancel");
    }
}

/// A group belongs to the document it began in. The edits of the batch in a document that was open before stay.
#[test]
fn a_cancel_keeps_the_edits_of_another_document() {
    let activate = |index: usize| step("document.activate", json!({"index": index}));
    let new = step("file.new", json!({"width": 200, "height": 100}));
    let open = [rect_step(10), new, rect_step(20), activate(0)];
    let before = [begin(), rect_step(30), batch(&[rect_step(50), activate(1), rect_step(60), cancel()])];
    let inside = [batch(&[rect_step(30), begin(), rect_step(50), activate(1), rect_step(60), cancel()])];
    for (name, commands, first) in [("begun before the batch", &before[..], vec![10]), ("begun in the batch", &inside[..], vec![10, 30])] {
        let s = played(&[&open[..], commands].concat());
        let again = replayed(&s);
        assert_eq!(documents(&again), documents(&s), "{name}: the journal gives the same documents");
        for (s, when) in [(&s, "run"), (&again, "played back")] {
            assert_eq!((lefts(s, 0), lefts(s, 1)), (first.clone(), vec![20, 60]), "{name}, {when}");
            assert_eq!((selected_lefts(s), steps(s)), (vec![60], (2, 0)), "{name}, {when}: the second document");
            assert_eq!(s.documents()[0].history.undo.len(), first.len(), "{name}, {when}: the first document's undo steps");
        }
    }
}
