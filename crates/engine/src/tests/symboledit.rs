//! Symbol editing mode (`symbol.edit`, `symbol.exitEditing`).

use serde_json::{Value, json};

use crate::*;

include!("support/symboledit.rs");

/// An undo group, a batch, a script and a plug-in run can each enter symbol editing and change other art
/// in one step. Leaving without an edit of the symbol keeps that step and adds one of its own, and Undo
/// and Redo go through both.
#[test]
fn leaving_keeps_other_art_changed_in_the_step_that_entered() {
    for entered_by in ["undo group", "batch", "script", "plug-in"] {
        let (mut s, first, square) = instance_and_red_square();
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let (entry, fill) = (json!({"id": first.0}), json!({"ids": [square.0], "color": "#00ff00"}));
        match entered_by {
            "undo group" => {
                run(&mut s, "edit.undoGroup.begin", json!({}));
                run(&mut s, "symbol.edit", entry);
                run(&mut s, "paint.setFill", fill);
                run(&mut s, "edit.undoGroup.end", json!({}));
            }
            "batch" => {
                let commands = json!([{"command": "symbol.edit", "params": entry}, {"command": "paint.setFill", "params": fill}]);
                run(&mut s, "command.batch", json!({"commands": commands}));
            }
            "script" => {
                let source = format!("vc.run('symbol.edit', {entry}); vc.run('paint.setFill', {fill});");
                run(&mut s, "script.run", json!({"source": source, "name": "t.js"}));
            }
            _ => {
                crate::cmd::plugin_call::transaction(&mut s, "Plug-in", |s| {
                    let calls = crate::cmd::plugin_call::Calls::of(s, true, true);
                    for (command, params) in [("symbol.edit", &entry), ("paint.setFill", &fill)] {
                        crate::cmd::plugin_call::call(s, &calls, command, params).expect(command);
                    }
                    Ok(json!({}))
                })
                .unwrap();
            }
        }
        let editing = s.doc().unwrap().doc.clone();
        assert!(editing.symbol_edit.is_some(), "{entered_by}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{entered_by}: entering and filling are one step");

        run(&mut s, "symbol.exitEditing", json!({}));
        let left = s.doc().unwrap().doc.clone();
        assert!(left.symbol_edit.is_none(), "{entered_by}");
        assert_eq!(fill_of(&s, square), "#00ff00", "{entered_by}: leaving keeps the fill");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 2, "{entered_by}: leaving is a step");
        for (command, state) in [("edit.undo", &editing), ("edit.undo", &before), ("edit.redo", &editing), ("edit.redo", &left)] {
            run(&mut s, command, json!({}));
            assert_eq!(s.doc().unwrap().doc, *state, "{entered_by}: {command}");
        }
    }
}

/// A script can enter symbol editing and change other art in one batch. Its run is then compared with the
/// document from before it: leaving keeps a fill that stays, and takes the run's step back when the script
/// gave the old fill again.
#[test]
fn leaving_keeps_the_fill_from_a_batch_of_the_script_that_entered() {
    for (last, steps_added) in [("#00ff00", 2), ("#ff0000", 0)] {
        let (mut s, first, square) = instance_and_red_square();
        let steps = s.doc().unwrap().history.undo.len();
        let fill = |color: &str| json!({"ids": [square.0], "color": color});
        let batch = json!({"commands": [
            {"command": "symbol.edit", "params": {"id": first.0}},
            {"command": "paint.setFill", "params": fill("#00ff00")},
        ]});
        let source = format!("vc.run('command.batch', {batch}); vc.run('paint.setFill', {});", fill(last));
        run(&mut s, "script.run", json!({"source": source, "name": "t.js"}));
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "{last}");
        run(&mut s, "symbol.exitEditing", json!({}));
        let st = s.doc().unwrap();
        assert!(st.doc.symbol_edit.is_none(), "{last}");
        assert_eq!(fill_of(&s, square), last);
        assert_eq!(st.history.undo.len(), steps + steps_added, "{last}");
    }
}

#[test]
fn the_redo_steps_of_earlier_entries_count_against_the_history_budget_and_go_first() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let st = s.doc_mut().unwrap();
    let held = |st: &crate::DocState| -> Vec<usize> {
        st.history.symbol_edit_return.chain().skip(1).map(|r| r.redo.iter().map(|e| e.bytes).sum()).collect()
    };
    let parked = held(st);
    assert!(parked.len() == 2 && parked.iter().all(|&b| b > 0), "the earlier entries' redo steps are held");
    let steps = st.history.undo.len();
    let live: usize = st.history.undo.iter().chain(&st.history.redo).map(|e| e.bytes).sum();
    // Room for every step and the inner held redo steps: only the outermost redo steps go.
    st.history.byte_budget = live + parked[0];
    st.trim_history();
    assert_eq!(held(st), [parked[0], 0]);
    // Room for the steps alone: the held redo steps go, and no step does.
    st.history.byte_budget = live;
    st.trim_history();
    assert_eq!(held(st), [0]);
    assert_eq!(st.history.undo.len(), steps);
}

/// The memory of the redo steps the top symbol editing return saved.
fn top_return_bytes(st: &crate::DocState) -> usize {
    st.history.symbol_edit_return.redo.iter().map(|e| e.bytes).sum()
}

#[test]
fn the_redo_steps_of_an_undone_entry_count_after_leaving_a_second_entry_and_go_first() {
    for second_entry in [false, true] {
        let (mut s, first, _) = undone_entry_over_a_redo_step();
        if second_entry {
            run(&mut s, "symbol.edit", json!({"id": first.0}));
            run(&mut s, "symbol.exitEditing", json!({}));
        }
        let st = s.doc_mut().unwrap();
        let parked = top_return_bytes(st);
        assert!(parked > 0, "the undone entry's redo steps are held");
        let steps = (st.history.undo.len(), st.history.redo.len());
        let live: usize = st.history.undo.iter().chain(&st.history.redo).map(|e| e.bytes).sum();
        assert_eq!(st.history.bytes(), live + parked);

        st.history.byte_budget = live;
        st.trim_history();
        assert_eq!(top_return_bytes(st), 0);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), steps);
        assert_eq!(st.history.bytes(), live);

        // Leaving the first entry again without an edit still takes its step back.
        run(&mut s, "edit.redo", json!({}));
        run(&mut s, "symbol.exitEditing", json!({}));
        let st = s.doc().unwrap();
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (steps.0, 0));
    }
}

#[test]
fn an_edit_that_clears_the_undone_entry_releases_its_return() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert!(top_return_bytes(s.doc().unwrap()) > 0);
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}));
    let back = &s.doc().unwrap().history.symbol_edit_return;
    assert!(back.redo.is_empty() && back.before.is_none() && back.entry.is_none() && back.outer.is_none());
}

#[test]
fn canceling_a_group_restores_parked_redo_trimmed_by_an_edit() {
    let (mut s, first, rectangle) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undoGroup.begin", json!({}));

    let history = &mut s.doc_mut().unwrap().history;
    let budget = history.byte_budget;
    assert!(!history.symbol_edit_return.outer.as_ref().unwrap().redo.is_empty());
    // The existing history fits, but the grouped edit puts it over budget.
    history.byte_budget = history.bytes();
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let history = &s.doc().unwrap().history;
    assert!(history.symbol_edit_return.outer.as_ref().unwrap().redo.is_empty());

    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    s.doc_mut().unwrap().history.byte_budget = budget;
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_redo_goes_through_the_entry(&mut s, &rectangle);
}

#[test]
fn canceling_a_group_that_undid_the_entry_restores_its_trimmed_redo() {
    let (mut s, _, rectangle) = undone_entry_over_a_redo_step();
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 5, "y": 5, "width": 5, "height": 5}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));

    let st = s.doc_mut().unwrap();
    assert!(top_return_bytes(st) > 0);
    let budget = st.history.byte_budget;
    st.history.byte_budget = st.history.undo.iter().chain(&st.history.redo).map(|e| e.bytes).sum();
    st.trim_history();
    assert_eq!(top_return_bytes(st), 0);
    st.history.byte_budget = budget;

    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert_redo_goes_through_the_entry(&mut s, &rectangle);
}

/// A grid change replaces the state the entries started from while the group is open. The return
/// the budget let go of comes back on the replacement, so leaving its entry still takes its step back.
#[test]
fn canceling_a_group_moves_a_trimmed_return_to_the_replaced_state() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    let spacing = s.prefs.gridline_every + 10.0;
    run(&mut s, "prefs.set", json!({"values": {"gridlineEvery": spacing}}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));

    let st = s.doc_mut().unwrap();
    assert_eq!(st.history.symbol_edit_return.chain().count(), 3);
    let budget = st.history.byte_budget;
    st.history.byte_budget = st.history.undo.iter().chain(&st.history.redo).map(|e| e.bytes).sum();
    st.trim_history();
    assert_eq!(st.history.symbol_edit_return.chain().count(), 2, "the oldest return is let go");
    st.history.byte_budget = budget;
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));

    // Leave the third, second and first entries, each without an edit.
    run(&mut s, "symbol.exitEditing", json!({}));
    for _ in 0..2 {
        run(&mut s, "edit.redo", json!({}));
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Redo enters the mode");
        run(&mut s, "symbol.exitEditing", json!({}));
        let h = &s.doc().unwrap().history;
        assert_eq!((h.undo.len(), h.redo.len()), (steps, 1));
    }
    run(&mut s, "edit.redo", json!({}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_none(), "the last redo step is the rectangle");
}

#[test]
fn entering_again_and_again_holds_a_limited_number_of_returns() {
    let max = crate::cmd::symboledit::MAX_RETURNS;
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    let steps = s.doc().unwrap().history.undo.len();
    for _ in 0..max + 2 {
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(s.doc().unwrap().history.symbol_edit_return.chain().count(), max);
    // Every entry Redo still reaches is taken back when it is left without an edit.
    for _ in 0..max {
        run(&mut s, "edit.redo", json!({}));
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "Redo enters the mode");
        run(&mut s, "symbol.exitEditing", json!({}));
        assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    }
    assert!(s.doc().unwrap().history.redo.is_empty());
}

#[test]
fn the_shared_history_budget_drops_parked_redo_before_live_steps() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    for i in 0..History::MIN_STEPS + 2 {
        run(&mut s, "shape.rectangle", json!({"x": i * 10, "y": 0, "width": 5, "height": 5}));
    }
    run(&mut s, "edit.undo", json!({}));
    assert!(s.docs[1].history.undo.len() > History::MIN_STEPS);

    let live_steps = |s: &Session| s.docs.iter().map(|d| (d.history.undo.len(), d.history.redo.len())).collect::<Vec<_>>();
    let before = live_steps(&s);
    s.history_budget = s.docs.iter().flat_map(|d| d.history.undo.iter().chain(&d.history.redo)).map(|e| e.bytes).sum();
    assert!(s.docs.iter().map(|d| d.history.bytes()).sum::<usize>() > s.history_budget);

    s.trim_histories();

    assert_eq!(live_steps(&s), before);
    assert!(s.docs[0].history.symbol_edit_return.outer.as_ref().unwrap().redo.is_empty());
    assert_eq!(s.docs.iter().map(|d| d.history.bytes()).sum::<usize>(), s.history_budget);
}

#[test]
fn trimming_the_second_entry_at_the_step_limit_releases_its_outer_return() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let st = s.doc_mut().unwrap();
    assert!(st.history.undo.iter().any(|e| st.history.symbol_edit_return.entered_by(e)));
    assert!(st.history.symbol_edit_return.outer.as_ref().unwrap().redo.iter().any(|e| e.bytes > 0));
    let kept_bytes = st.history.undo.last().unwrap().bytes;

    st.history.limit = 1;
    st.trim_history();

    assert_eq!(st.history.undo.len(), 1);
    assert!(!st.history.symbol_edit_return.entered_by(&st.history.undo[0]));
    assert!(st.history.symbol_edit_return.outer.is_none());
    assert_eq!(st.history.bytes(), kept_bytes);
}
