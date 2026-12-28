//! The undo history's memory (#1244): steps keep no lookup tables, unchanged selections are
//! shared between steps, and past a memory budget the oldest steps go (never the last few).

use craft_geom::shapes;
use serde_json::json;
use vectorcraft_doc::{Appearance, Node, NodeId};

use crate::*;

include!("../../../engine/src/tests/support/history_mem.rs");

#[test]
fn past_the_budget_the_oldest_steps_go_but_the_last_few_stay() {
    let n = 500;
    let mut s = session_with_rects(n);
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    let step = s.doc().unwrap().history.undo.last().unwrap().bytes;
    // Each move keeps every rectangle's old node: about 700 bytes each (measured: ~775).
    assert!((300 * n..1500 * n).contains(&step), "{step} bytes for moving {n} rectangles");
    // A budget of about three moves.
    s.active_mut().unwrap().history.byte_budget = 3 * step;
    for _ in 0..20 {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    }
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), History::MIN_STEPS, "only the last few steps are kept");
    assert!(st.history.undo.iter().all(|e| e.label == "Move"), "the newest ones: {:?}", st.history.undo.iter().map(|e| &e.label).collect::<Vec<_>>());
    // The kept steps undo as before.
    let x = first_x(&s);
    for _ in 0..History::MIN_STEPS {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(first_x(&s), x - History::MIN_STEPS as f64);
    assert!(s.execute("edit.undo", &json!({})).is_err(), "the older steps went");
    // Redo too stays within the budget, keeping the next few steps.
    let st = s.doc().unwrap();
    assert_eq!(st.history.redo.len(), History::MIN_STEPS);
    for _ in 0..History::MIN_STEPS {
        s.execute("edit.redo", &json!({})).unwrap();
    }
    assert_eq!(first_x(&s), x);
}

#[test]
fn within_the_budget_the_step_limit_still_counts() {
    let mut s = session_with_rects(10);
    s.active_mut().unwrap().history.limit = 12;
    for _ in 0..30 {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    }
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), 12);
    assert!(st.history.bytes() < st.history.byte_budget);
}

#[test]
fn one_document_keeps_its_steps_within_the_session_budget() {
    let mut s = session_with_rects(500);
    moves(&mut s, 1);
    let step = s.doc().unwrap().history.undo.last().unwrap().bytes;
    s.history_budget = 3 * step;
    moves(&mut s, 20);
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), History::MIN_STEPS, "only the last few steps are kept");
    assert_eq!(st.history.byte_budget, default_history_budget(), "the document's own budget is unchanged");
    // A lower budget applies at the next command, even one that adds no step.
    s.history_budget = usize::MAX;
    moves(&mut s, 4);
    assert_eq!(s.doc().unwrap().history.undo.len(), History::MIN_STEPS + 4);
    s.history_budget = 3 * step;
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), History::MIN_STEPS);
}

#[test]
fn undo_steps_keep_no_lookup_tables() {
    let mut s = session_with_rects(200);
    for _ in 0..5 {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        // Lookups build the current document's table.
        first_x(&s);
        assert!(s.doc().unwrap().doc.has_lookup_cache());
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(!st.history.undo.is_empty() && !st.history.redo.is_empty());
    for e in st.history.undo.iter().chain(&st.history.redo) {
        assert!(!e.doc.has_lookup_cache(), "step {} keeps a lookup table", e.label);
    }
    // The document undone to builds its table again on its first lookup.
    first_x(&s);
    assert!(s.doc().unwrap().doc.has_lookup_cache());
    // A drag's snapshot goes into the history without its table too.
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    first_x(&s);
    s.commit_interaction().unwrap();
    assert!(!s.doc().unwrap().history.undo.last().unwrap().doc.has_lookup_cache());
}

#[test]
fn steps_share_an_unchanged_selection() {
    let mut s = session_with_rects(100);
    for _ in 0..4 {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    }
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.preview("object.move", &json!({"dx": 4, "dy": 0})).unwrap();
    s.commit_interaction().unwrap();
    let st = s.doc().unwrap();
    let moves: Vec<_> = st.history.undo.iter().filter(|e| e.label == "Move").collect();
    assert_eq!(moves.len(), 5);
    assert_eq!(moves[0].selection.objects.len(), 100);
    assert!(moves.windows(2).all(|w| Arc::ptr_eq(&w[0].selection, &w[1].selection)), "one selection for all the moves");
    // Undo and redo keep it shared, and restore it.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert!(Arc::ptr_eq(&st.history.redo[0].selection, &st.history.redo[1].selection));
    assert_eq!(st.selection.objects.len(), 100);
}

/// Undo and redo don't estimate the steps again: the step an undo (redo) makes takes the undone
/// step's figures the other way round, which are what a fresh estimate gives.
#[test]
fn undo_and_redo_reuse_the_estimates() {
    let mut s = session_with_rects(200);
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    // A deletion is lopsided: the step before it keeps the objects, the one after keeps nothing.
    s.execute("edit.clear", &json!({})).unwrap();
    let fresh = |e: &HistoryEntry, now: &Document| e.doc.retained_bytes(now);
    let st = s.doc().unwrap();
    let delete = st.history.undo.last().unwrap();
    assert!(delete.bytes > 200 * 300, "the deleted objects: {}", delete.bytes);
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let redo = st.history.redo.last().unwrap();
    assert_eq!(redo.bytes, fresh(redo, &st.doc));
    // An unchanged copy keeps `alone`. The rest is the emptied layer, whose list can still have room for the 200 objects.
    let alone = redo.doc.retained_bytes(&Document::clone(&redo.doc));
    let layer = 2 * size_of::<Node>() + 200 * size_of::<Arc<Node>>();
    assert!(redo.bytes < alone + layer, "the document without the objects keeps little of its own: {} over {alone}", redo.bytes);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let undo = st.history.undo.last().unwrap();
    assert_eq!(undo.label, "Move");
    assert_eq!(undo.bytes, fresh(undo, &st.doc));
    s.execute("edit.redo", &json!({})).unwrap();
    let st = s.doc().unwrap();
    let delete = st.history.undo.last().unwrap();
    assert_eq!(delete.bytes, fresh(delete, &st.doc));
}

/// #1719: Redo while a drag is in progress keeps the drag as a step (which ends the steps to redo,
/// as any new edit does) instead of swapping the document under it: before, the next preview or a
/// cancel went back to the document from before the redo while the history said it was redone.
#[test]
fn redo_during_an_interaction_keeps_the_history_and_the_document_in_step() {
    let mut s = session_with_rects(1);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let moved = first_x(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    let start = first_x(&s);
    // A drag that changed nothing yet is no step: Redo redoes, and a cancel has nothing to undo.
    s.begin_interaction("Move").unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(first_x(&s), moved, "the redone move stays");
    s.execute("edit.undo", &json!({})).unwrap();
    // A drag that moved the art is the newest step: nothing is left to redo, and nothing is lost.
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    assert!(s.execute("edit.redo", &json!({})).is_err(), "the drag ended the steps to redo");
    assert!(!s.in_interaction());
    assert_eq!(first_x(&s), start + 3.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(first_x(&s), start);
}

/// `History::step` changes with every new step, Undo and Redo, also when an undo and a new edit
/// leave as many steps as before, and with an edit merged into an undo group's step. It stays the
/// same for a selection change.
#[test]
fn the_history_step_changes_with_each_step_undo_and_redo() {
    let mut s = session_with_rects(2);
    let step = |s: &Session| s.doc().unwrap().history.step();
    let start = step(&s);
    assert!(start.0 != 0 && start.1 == 0, "the Add step, and nothing to redo: {start:?}");
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    let moved = step(&s);
    assert!(moved.0 != start.0 && moved.1 == 0, "{moved:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = step(&s);
    assert!(undone.0 == start.0 && undone.1 != 0, "{undone:?}");
    s.execute("edit.redo", &json!({})).unwrap();
    let redone = step(&s);
    assert!(![start, moved, undone].contains(&redone) && redone.1 == 0, "{redone:?}");
    // An undo and a new edit: as many undo steps as after the move, at a different step.
    s.execute("edit.undo", &json!({})).unwrap();
    let depth = s.doc().unwrap().history.undo.len();
    s.execute("object.move", &json!({"dx": 0, "dy": 1})).unwrap();
    let other = step(&s);
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1);
    assert!(![start, moved, undone, redone].contains(&other), "{other:?}");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(step(&s), other, "a selection change is no step");
    s.execute("select.all", &json!({})).unwrap();
    s.begin_undo_group();
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    let (grouped, depth) = (step(&s), s.doc().unwrap().history.undo.len());
    assert_ne!(grouped, other);
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), depth, "the second move is merged into the first");
    let merged = step(&s);
    assert!(merged != grouped && merged.1 == 0, "a merged edit moves the step: {merged:?}");
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(step(&s), merged);
    s.end_undo_group(false);
}

#[test]
fn color_mode_paint_snapshots_count_toward_the_history_budget() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    let mut appearance = s.new_art();
    appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        visible: true,
        params: json!({"color":"#ab6739", "retainedTemplateData":"x".repeat(128*1024)}),
    });
    s.paint.appearance = Some(appearance);
    let original = s.paint.clone();
    s.active_mut().unwrap().history.byte_budget = 64 * 1024;
    for i in 0..12 {
        s.execute("file.documentColorMode", &json!({"mode": if i%2 == 0 {"cmyk"} else {"rgb"}})).unwrap();
    }
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), History::MIN_STEPS);
    assert!(st.history.undo.iter().all(|e| e.bytes > 256 * 1024), "both large templates count even without artwork");
    assert!(st.doc.layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())));
    let retained = st.history.bytes();
    let after = s.paint.clone();
    for _ in 0..History::MIN_STEPS {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.redo.len(), History::MIN_STEPS);
    assert!(s.doc().unwrap().history.redo.iter().all(|e| e.bytes > 256 * 1024));
    assert!(s.doc().unwrap().history.bytes().abs_diff(retained) < 64 * 1024, "turning entries must not double-count paint snapshots");
    for _ in 0..History::MIN_STEPS {
        s.execute("edit.redo", &json!({})).unwrap();
    }
    assert_eq!(s.paint, after);
    assert!(s.doc().unwrap().history.bytes().abs_diff(retained) < 64 * 1024);
    assert_eq!(
        s.paint.appearance.as_ref().unwrap().effects[0].params["retainedTemplateData"],
        original.appearance.unwrap().effects[0].params["retainedTemplateData"]
    );
}

/// A step that applies an effect keeps the effect, through undo and redo too. A step named like an
/// effect by anything else keeps none: a plain edit, an undo group named like the effect, and a
/// group another command started that an effect only extends.
#[test]
fn only_steps_an_effect_records_keep_the_effect() {
    let mut s = session_with_rects(2);
    let last = |s: &Session| s.doc().unwrap().history.undo.last().map(|e| (e.label.clone(), e.effect()));
    assert_eq!(last(&s), Some(("Add".into(), None)), "a plain edit named like Pathfinder › Add");
    s.execute("effect.apply", &json!({"effect": "stylize.feather"})).unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), Some("stylize.feather"))));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.redo.last().and_then(|e| e.effect()), Some("stylize.feather"), "an undone step");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), Some("stylize.feather"))), "a redone step");
    s.begin_named_undo_group(Some("Feather".into()));
    s.execute("effect.apply", &json!({"effect": "stylize.feather"})).unwrap();
    s.end_undo_group(false);
    assert_eq!(last(&s), Some(("Feather".into(), None)), "a group named like the effect");
    s.begin_undo_group();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform"})).unwrap();
    s.end_undo_group(false);
    assert_eq!(last(&s), Some(("Transform".into(), None)), "a group a transform started");
    // An interaction's step keeps the effect its last preview applied, and none when a later
    // preview replaced it with another command.
    s.begin_interaction("Feather").unwrap();
    s.preview("effect.apply", &json!({"effect": "stylize.feather"})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), Some("stylize.feather"))), "a kept preview");
    s.begin_interaction("Transform").unwrap();
    s.preview("effect.apply", &json!({"effect": "distort.transform"})).unwrap();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), Some(("Transform".into(), None)), "a replaced preview");
    s.begin_interaction("Feather").unwrap();
    s.preview("command.batch", &json!({"commands": [{"command": "effect.apply", "params": {"effect": "stylize.feather"}}]})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), None)), "a batch the preview ran");
}

/// A Pathfinder panel operation's step keeps the Pathfinder effect of the same name. Unite keeps
/// none: its effect is named Add.
#[test]
fn a_pathfinder_step_keeps_the_effect_of_its_name() {
    for (op, want) in [("outline", ("Outline", Some("pathfinder.outline"))), ("unite", ("Unite", None))] {
        let mut s = session_with_rects(2);
        s.execute("select.all", &json!({})).unwrap();
        s.execute(&format!("object.pathfinder.{op}"), &json!({})).unwrap();
        let last = s.doc().unwrap().history.undo.last().unwrap();
        assert_eq!((last.label.as_str(), last.effect()), want);
    }
}

/// An `effect.setParams` step keeps the effect it edited only when every target has that effect at
/// the index: with one target lacking it, the step keeps none, and the target that has it is still
/// edited.
#[test]
fn effect_options_keep_the_effect_only_when_every_target_has_it() {
    let mut s = session_with_rects(2);
    let ids: Vec<u64> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "ids": [ids[0]], "item": null})).unwrap();
    let last = |s: &Session| s.doc().unwrap().history.undo.last().map(|e| (e.label.clone(), e.effect()));
    let radius = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        d.node(NodeId(ids[0])).unwrap().appearance.effects[0].params["radius"].as_f64()
    };
    s.begin_interaction("Feather").unwrap();
    s.preview("effect.setParams", &json!({"ids": ids, "item": null, "index": 0, "params": {"radius": 7}})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), None)), "one target without the effect");
    assert_eq!(radius(&s), Some(7.0), "the target with the effect is edited");
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "ids": [ids[1]], "item": null})).unwrap();
    s.begin_interaction("Feather").unwrap();
    s.preview("effect.setParams", &json!({"ids": ids, "item": null, "index": 0, "params": {"radius": 9}})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(last(&s), Some(("Feather".into(), Some("stylize.feather"))), "every target with the effect");
    assert_eq!(radius(&s), Some(9.0));
}
