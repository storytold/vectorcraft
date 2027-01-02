//! The undo history's memory (#1244): steps keep no lookup tables, unchanged selections are
//! shared between steps, and past a memory budget the oldest steps go (never the last few).

use craft_geom::shapes;
use serde_json::json;
use vectorcraft_doc::{Appearance, Node};

use crate::*;

include!("support/history_mem.rs");

fn undo_lens(s: &Session) -> Vec<usize> {
    s.docs.iter().map(|d| d.history.undo.len()).collect()
}

fn history_bytes(s: &Session) -> usize {
    s.docs.iter().map(|d| d.history.bytes()).sum()
}

#[test]
fn open_documents_share_one_budget_and_the_oldest_steps_go_first() {
    let n = 300;
    let mut s = session_with_rects(n);
    moves(&mut s, 1);
    let step = s.doc().unwrap().history.undo.last().unwrap().bytes;
    // Room for about 22 moves in all the open documents together.
    s.history_budget = 22 * step;
    moves(&mut s, 11);
    assert_eq!(undo_lens(&s), [13], "Add and 12 moves fit in the budget");
    open_with_rects(&mut s, n);
    moves(&mut s, 12);
    let lens = undo_lens(&s);
    assert_eq!(lens[1], 13, "the newer document keeps all of its steps: {lens:?}");
    assert!((History::MIN_STEPS..13).contains(&lens[0]), "the older document's oldest steps went: {lens:?}");
    assert!(history_bytes(&s) <= s.history_budget, "{} bytes kept, budget {}", history_bytes(&s), s.history_budget);
    // Closing the older document frees its share: the other keeps more steps than before.
    assert!(s.close_document(0));
    assert!(s.set_active(0));
    moves(&mut s, 6);
    assert_eq!(undo_lens(&s), [19], "Add and 18 moves fit in the budget alone");
}

#[test]
fn an_undo_group_lets_no_other_documents_steps_go_until_it_ends() {
    let mut s = session_with_rects(50);
    moves(&mut s, 12);
    open_with_rects(&mut s, 50);
    // The steps kept now fill the budget exactly.
    s.history_budget = history_bytes(&s);
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(undo_lens(&s), [13, 1]);
    // A scrubbed field's edits in the second document, then canceled.
    s.begin_undo_group();
    moves(&mut s, 3);
    assert_eq!(undo_lens(&s), [13, 2], "the group's step waits for the group to end");
    s.end_undo_group(true);
    assert_eq!(undo_lens(&s), [13, 1], "a canceled group leaves the other document's steps");
    // The same edits kept: the other document's oldest steps go.
    s.begin_undo_group();
    moves(&mut s, 3);
    s.end_undo_group(false);
    let lens = undo_lens(&s);
    assert_eq!(lens[1], 2);
    assert!((History::MIN_STEPS..13).contains(&lens[0]), "the older document's oldest steps went: {lens:?}");
    assert!(history_bytes(&s) <= s.history_budget);
    // A scrub through an undo scope: its step counts once the scope ends.
    s.history_budget = usize::MAX;
    assert!(s.set_active(0));
    moves(&mut s, 6);
    assert!(s.set_active(1));
    s.history_budget = history_bytes(&s);
    let before = undo_lens(&s)[0];
    let scope = s.begin_undo_scope().unwrap();
    moves(&mut s, 3);
    assert_eq!(undo_lens(&s), [before, 3], "the scope's step waits for the scope to end");
    s.end_undo_scope(scope, false);
    let lens = undo_lens(&s);
    assert!(lens[0] < before, "the older document's oldest steps went once the scope ended: {lens:?}");
    assert!(history_bytes(&s) <= s.history_budget);
}

/// A canceled undo group, and a canceled undo scope that joined one, put back an older snapshot:
/// both advance the document's history restores, as Undo does, and a kept one does not.
#[test]
fn canceled_undo_groups_and_scopes_count_as_history_restores() {
    let mut s = session_with_rects(2);
    let restores = |s: &Session| s.docs[0].history_restores;
    s.begin_undo_group();
    moves(&mut s, 2);
    s.end_undo_group(false);
    assert_eq!(restores(&s), 0, "a kept group restores nothing");
    s.begin_undo_group();
    moves(&mut s, 2);
    s.end_undo_group(true);
    assert_eq!(restores(&s), 1, "a canceled group");
    s.begin_undo_group();
    moves(&mut s, 1);
    let scope = s.begin_undo_scope().unwrap();
    moves(&mut s, 2);
    s.end_undo_scope(scope, true);
    assert_eq!(restores(&s), 2, "a canceled scope that joined the open group");
    let scope = s.begin_undo_scope().unwrap();
    s.end_undo_scope(scope, true);
    assert_eq!(restores(&s), 2, "a canceled scope that made no edit puts back the same snapshot");
    s.end_undo_group(false);
}

/// A canceled undo scope that joined a group counts as a selection change when it puts back another document or another
/// selection, and not when both are as they were.
#[test]
fn a_canceled_scope_counts_a_selection_only_when_it_restores_something() {
    let (edit, select) = (("object.move", json!({"dx": 5, "dy": 0})), ("select.none", json!({})));
    for (case, steps, counted) in [("nothing", vec![], 0), ("an edit", vec![edit], 1), ("a selection", vec![select], 1)] {
        let mut s = session_with_rects(2);
        s.begin_undo_group();
        moves(&mut s, 1);
        let (doc, selection) = (s.docs[0].doc.clone(), s.docs[0].selection.clone());
        assert_eq!(selection.objects.len(), 2, "{case}: the rectangles are selected");
        let scope = s.begin_undo_scope().unwrap();
        for (command, params) in &steps {
            s.execute(command, params).unwrap();
        }
        let selections = s.docs[0].selections;
        s.end_undo_scope(scope, true);
        assert_eq!(s.docs[0].selections - selections, counted, "{case}");
        assert_eq!((&s.docs[0].doc, &s.docs[0].selection), (&doc, &selection), "{case}: the scope is undone");
        s.end_undo_group(false);
    }
}

#[test]
fn steps_kept_outside_a_command_keep_to_the_shared_budget() {
    let mut s = session_with_rects(50);
    moves(&mut s, 12);
    open_with_rects(&mut s, 50);
    assert_eq!(undo_lens(&s), [13, 1]);
    // A drag the frontend commits itself.
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.history_budget = 1;
    assert_eq!(undo_lens(&s), [13, 1]);
    s.commit_interaction().unwrap();
    assert_eq!(undo_lens(&s), [History::MIN_STEPS, 2], "the drag's step counts against the other document's");
    // A script run across frames, whose step is kept after `script.run` returns.
    s.history_budget = usize::MAX;
    assert!(s.set_active(0));
    moves(&mut s, 4);
    assert!(s.set_active(1));
    s.script_frames = true;
    let source = "for (var i = 0; i < 3000000; i++) {} vc.run('object.move', {dx: 1, dy: 0});";
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap()["running"], true);
    s.history_budget = 1;
    let mut slices = 0;
    let r = loop {
        slices += 1;
        assert!(slices < 100_000, "the script ends");
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    assert_eq!(r.unwrap()["ok"], true);
    assert_eq!(undo_lens(&s), [History::MIN_STEPS, 3], "the run's step counts against the other document's");
    // An edit a frontend makes itself, outside a command.
    s.history_budget = usize::MAX;
    assert!(s.set_active(0));
    moves(&mut s, 4);
    assert!(s.set_active(1));
    s.history_budget = 1;
    s.edit("Add", |d, _| {
        let id = d.alloc_id();
        let r = shapes::rectangle(kurbo::Rect::new(0.0, 20.0, 10.0, 30.0));
        d.insert(Some(d.layers[0].id), usize::MAX, Node::path(id, r, Appearance::default_art()))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(undo_lens(&s), [History::MIN_STEPS, 4], "the edit's step counts against the other document's");
}

#[test]
fn each_document_keeps_its_last_steps_however_small_the_budget() {
    let mut s = Session::new();
    // Smaller than any one step.
    s.history_budget = 1;
    for _ in 0..4 {
        open_with_rects(&mut s, 50);
        moves(&mut s, 12);
    }
    assert_eq!(undo_lens(&s), [History::MIN_STEPS; 4]);
    // The kept steps undo and redo, and the document now is as it was.
    let x = first_x(&s);
    assert_eq!(x, 12.0);
    for _ in 0..History::MIN_STEPS {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(first_x(&s), x - History::MIN_STEPS as f64);
    assert!(s.execute("edit.undo", &json!({})).is_err(), "the older steps went");
    assert_eq!(s.doc().unwrap().history.redo.len(), History::MIN_STEPS);
    // A held history keeps all of its steps until it is released.
    assert!(s.set_active(0));
    s.docs[0].history.held = true;
    moves(&mut s, 3);
    assert_eq!(undo_lens(&s)[0], History::MIN_STEPS + 3, "a held history keeps its steps");
    s.docs[0].history.held = false;
    s.trim_histories();
    assert_eq!(undo_lens(&s), [History::MIN_STEPS, History::MIN_STEPS, History::MIN_STEPS, 0]);
}

#[test]
#[cfg(target_pointer_width = "64")]
fn the_default_budget_is_a_quarter_of_installed_memory() {
    assert_eq!(history_budget_for(Some(16 << 30)), 4 << 30);
    assert_eq!(history_budget_for(Some(64 << 30)), 16 << 30, "no fixed ceiling");
    // On Linux `physical_memory` returns a cgroup memory limit lower than the installed memory in
    // its place (the `cgroup_limit_*` tests in vectorcraft-render), so a 2 GiB limit on a 64 GiB
    // machine gives the budget of 2 GiB installed.
    assert_eq!(history_budget_for(Some(2 << 30)), 512 << 20, "2 GiB, or a 2 GiB cgroup limit");
    assert_eq!(history_budget_for(Some(128 << 20)), 64 << 20, "at least 64 MiB");
    assert_eq!(history_budget_for(Some(1)), 64 << 20, "at least 64 MiB");
    assert_eq!(history_budget_for(Some(0)), 1 << 30, "a reading of 0 is the 1 GiB fallback");
    assert_eq!(history_budget_for(None), 1 << 30, "no reading is the 1 GiB fallback");
}

#[test]
#[cfg(any(target_os = "linux", windows, target_os = "macos", target_os = "freebsd"))]
fn the_default_budget_follows_the_installed_memory_read() {
    // Where the memory can't be read (a sandbox that hides it), the budget is the 1 GiB fallback.
    let memory = vectorcraft_render::physical_memory();
    assert_eq!(default_history_budget(), history_budget_for(memory), "{memory:?}");
    assert_eq!(History::default().byte_budget, default_history_budget());
    assert_eq!(Session::new().history_budget, default_history_budget(), "the open documents share it");
}
