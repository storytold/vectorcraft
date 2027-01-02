//! The undo history's memory (#1244): steps keep no lookup tables, unchanged selections are
//! shared between steps, and past a memory budget the oldest steps go (never the last few). What a
//! command keeps to put the history back shares its steps.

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

/// A session with two documents. Each has two selected rectangles, `n` steps to undo and `n` steps to
/// redo: a step that adds the rectangles, and moves.
fn session_with_steps(n: usize) -> Session {
    let mut s = Session::new();
    for _ in 0..2 {
        open_with_rects(&mut s, 2);
        moves(&mut s, 2 * n - 1);
        for _ in 0..n {
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }
    let lens: Vec<_> = s.docs.iter().map(|d| (d.history.undo.len(), d.history.redo.len())).collect();
    assert_eq!(lens, [(n, n); 2]);
    s
}

/// How many undo and redo steps `f` copies.
fn copied_steps(f: impl FnOnce()) -> usize {
    crate::history::ENTRY_CLONES.with(|n| n.set(0));
    f();
    crate::history::ENTRY_CLONES.with(std::cell::Cell::get)
}

/// The number, the label and the document of each undo step and each redo step of the active document.
fn steps_of(s: &Session) -> [Vec<(u64, String, *const vectorcraft_doc::Document)>; 2] {
    let h = &s.doc().unwrap().history;
    [&h.undo, &h.redo].map(|steps| steps.iter().map(|e| (e.serial(), e.label.clone(), std::sync::Arc::as_ptr(&e.doc))).collect())
}

/// A top-level command keeps the history of every open document, to put it back after a panic. It copies a step only
/// when it takes that step out or changes it.
#[test]
fn a_command_copies_only_the_step_it_takes_out_or_changes() {
    let plain = |id: &'static str, copies: usize| (id, json!({}), copies);
    let moved = |copies: usize| ("object.move", json!({"dx": 1, "dy": 0}), copies);
    let step = json!({"command": "object.move", "params": {"dx": 1, "dy": 0}});
    let script = "for (var i = 0; i < 3; i++) vc.run('object.move', {dx: 1, dy: 0});";
    for commands in [
        vec![plain("select.none", 0)],
        vec![moved(0), moved(0)],
        vec![plain("edit.undo", 1), plain("edit.undo", 1), plain("edit.redo", 1)],
        vec![("command.batch", json!({"commands": [step, step]}), 0)],
        // Leaving isolation mode looks in every step for text edited in it.
        vec![plain("object.isolate", 0), plain("object.exitIsolation", 0)],
        vec![plain("edit.undoGroup.begin", 0), plain("edit.undo", 1), plain("edit.undoGroup.end", 0)],
        vec![plain("edit.undoGroup.begin", 0), moved(0), plain("edit.undoGroup.end", 0)],
        // The second move joins the group's step, and the cancel takes that step out.
        vec![plain("edit.undoGroup.begin", 0), moved(0), moved(1), ("edit.undoGroup.end", json!({"cancel": true}), 1)],
        // A stroke of 1000 pt gets no wider, so the step up records nothing.
        vec![("stroke.set", json!({"weight": 1000}), 0), plain("stroke.weightUp", 0)],
        // Each command of a script keeps the newest steps of the run, to put them back when it fails.
        vec![("script.run", json!({"source": script, "name": "t.js"}), 0)],
        vec![plain("edit.clearHistory", 0)],
    ] {
        let mut s = session_with_steps(20);
        for (id, params, copies) in &commands {
            let copied = copied_steps(|| {
                s.execute(id, params).unwrap();
            });
            assert_eq!(copied, *copies, "{id} in {commands:?}");
        }
    }
}

/// Leaving isolation mode looks in every step for text edited in it, and a step keeps no lookup table.
#[test]
fn leaving_isolation_mode_drops_the_lookup_table_of_every_step_without_copying_any() {
    let mut s = session_with_steps(3);
    let id = s.doc().unwrap().selection.objects[0];
    let tables = |s: &Session| {
        let h = &s.doc().unwrap().history;
        [&h.undo, &h.redo].map(|steps| steps.iter().map(|e| e.doc.has_lookup_cache()).collect::<Vec<_>>())
    };
    let h = &s.doc().unwrap().history;
    let with_object = h.undo.iter().chain(&h.redo).filter(|e| e.doc.node(id).is_some()).count();
    assert_eq!(with_object, 5, "every step but the oldest holds the object");
    assert_eq!(tables(&s), [[true; 3]; 2], "the search made a table for each step");
    let _other = h.clone();
    assert_eq!(copied_steps(|| crate::cmd::distortcmds::finish_edit_text(s.doc_mut().unwrap(), id)), 0);
    assert_eq!(tables(&s), [[false; 3]; 2]);
}

#[test]
fn a_step_past_the_limit_lets_the_oldest_one_go_without_copying_any() {
    let mut s = session_with_steps(20);
    s.doc_mut().unwrap().history.limit = 20;
    let fourth = s.doc().unwrap().history.undo[3].serial();
    assert_eq!(copied_steps(|| moves(&mut s, 3)), 0);
    assert_eq!(undo_lens(&s), [20, 20]);
    assert_eq!(s.doc().unwrap().history.undo[0].serial(), fourth);
}

/// What is done to a session, in words and as a function.
type Change = (&'static str, fn(&mut Session));

#[test]
fn an_edit_that_records_no_step_copies_none() {
    let edits: &[Change] = &[
        ("an edit that changes nothing", |s| s.edit("Edit", |_, _| Ok(())).unwrap()),
        ("a named edit that changes nothing", |s| s.edit_named("Apply {name}", "Body", false, |_, _| Ok(())).unwrap()),
        ("a preview of a length, with every point of a rectangle picked", |s| {
            let id = s.doc().unwrap().selection.objects[0];
            s.select(|_, sel| {
                sel.anchors.insert(id, (0..4).map(|anchor| (0, anchor)).collect());
            })
            .unwrap();
            s.begin_interaction("Scale").unwrap();
            s.preview("object.setLength", &json!({"length": 100})).unwrap();
        }),
    ];
    for &(what, edit) in edits {
        let mut s = session_with_steps(3);
        let before = steps_of(&s);
        let _other = s.doc().unwrap().history.clone();
        assert_eq!(copied_steps(|| edit(&mut s)), 0, "{what}");
        assert_eq!(steps_of(&s), before, "{what}");
    }
}

/// A command can cancel an undo scope that joined an open undo group.
#[test]
fn canceling_a_scope_in_an_undo_group_copies_only_the_groups_step() {
    let mut s = session_with_steps(20);
    s.begin_undo_group();
    moves(&mut s, 1);
    let x = first_x(&s);
    let copied = copied_steps(|| {
        s.run_guarded("test.cancel", |s| {
            let scope = s.begin_undo_scope().unwrap();
            moves(s, 1);
            s.end_undo_scope(scope, true);
            Ok(json!({}))
        })
        .unwrap();
    });
    assert_eq!(copied, 1);
    assert_eq!(first_x(&s), x);
}

#[test]
fn a_panic_gives_back_the_steps_a_command_added_changed_or_took_out() {
    let changes: &[Change] = &[
        ("adds one", |s| moves(s, 1)),
        ("undoes one", |s| {
            s.execute("edit.undo", &json!({})).unwrap();
        }),
        ("redoes one", |s| {
            s.execute("edit.redo", &json!({})).unwrap();
        }),
        ("renames the newest one", |s| s.doc_mut().unwrap().history.undo.last_mut().unwrap().label = "Renamed".into()),
        ("renames every one", |s| {
            for e in s.doc_mut().unwrap().history.undo.iter_mut() {
                e.label = "Renamed".into();
            }
        }),
        ("lets the oldest ones go", |s| {
            let st = s.doc_mut().unwrap();
            st.history.limit = 2;
            st.trim_history();
        }),
        ("clears them", |s| {
            s.execute("edit.clearHistory", &json!({})).unwrap();
        }),
    ];
    for &(what, change) in changes {
        let mut s = session_with_steps(4);
        let before = steps_of(&s);
        let mut during = before.clone();
        let r = s.run_guarded("test.panic", |s| {
            change(s);
            during = steps_of(s);
            panic!("boom")
        });
        assert!(matches!(&r, Err(EngineError::Internal { msg, .. }) if msg == "boom"), "a command that {what}: {r:?}");
        assert_ne!(during, before, "a command that {what}");
        assert_eq!(steps_of(&s), before, "a command that {what}");
        // The steps still lead to each move, and back to the rectangles as they were added.
        for (id, times, x) in [("edit.redo", 4, 7.0), ("edit.undo", 7, 0.0)] {
            for _ in 0..times {
                s.execute(id, &json!({})).unwrap();
            }
            assert_eq!(first_x(&s), x, "{id} after a command that {what}");
        }
    }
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
