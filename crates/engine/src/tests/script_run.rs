//! `script.run` and `script.stop`: one transaction per run, the rollback after a throw, a limit, a
//! stop or a panic, the mutation lease between slices, ids, growth and what a run reports.

use std::cell::Cell;

use serde_json::{Value, json};

use crate::script::{PANIC_IN_SLICE, TEST_GROWTH, TEST_GROWTH_BYTES, TEST_RESULT_BYTES};
use crate::*;

include!("support/script_run.rs");

#[test]
fn a_failure_puts_back_every_document_and_the_session() {
    enum How {
        Throw,
        Fuel,
        Stop,
        Panic,
    }
    for how in [How::Throw, How::Fuel, How::Stop, How::Panic] {
        let mut s = two_docs();
        let before = state(&s);
        let edits = two_rect_script();
        let r = match how {
            How::Throw => run(&mut s, &format!("{edits} throw new Error('boom');")),
            How::Fuel => s.execute("script.run", &json!({"source": format!("{edits} while (true) {{}}"), "maxFuel": 2_000_000})),
            How::Stop => {
                paused(&mut s, &format!("{edits} while (true) {{}}"));
                assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
                assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
                s.script_pump().unwrap()
            }
            How::Panic => {
                paused(&mut s, &format!("{edits} while (true) {{}}"));
                PANIC_IN_SLICE.with(|p| p.set(true));
                let r = s.script_pump().unwrap();
                PANIC_IN_SLICE.with(|p| p.set(false));
                r
            }
        };
        assert!(r.is_err());
        assert_eq!(state(&s), before);
        assert!(!s.script_running());
        s.script_frames = false;
        assert_eq!(run(&mut s, "1").unwrap()["ok"], true, "a later run starts");
    }
}

#[test]
fn a_command_whose_result_cannot_cross_is_put_back() {
    TEST_RESULT_BYTES.with(|b| b.set(Some(1)));
    let mut s = two_docs();
    let r = run(&mut s, "try { vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); } catch (e) { vc.log(e.name); }");
    TEST_RESULT_BYTES.with(|b| b.set(None));
    let r = r.unwrap();
    assert_eq!(r["log"], json!(["RangeError"]), "{r}");
    assert_eq!(r["changed"], json!([]), "{r}");
    assert_eq!((objects(&s, 0), objects(&s, 1)), (1, 1));
}

#[test]
fn a_command_that_can_fail_after_copying_has_the_clipboard_put_back() {
    let mut s = two_docs();
    let keep_clipboard = |s: &mut Session, id: &str| {
        let save = script::Savepoint::take(s, id);
        s.clipboard.source_artboard = Some(Default::default());
        save.restore(s);
    };
    keep_clipboard(&mut s, "edit.cut");
    assert_eq!(s.clipboard.source_artboard, None, "put back");
    s.clipboard.source_artboard = Some(Default::default());
    keep_clipboard(&mut s, "shape.rectangle");
    assert!(s.clipboard.source_artboard.is_some(), "only those commands pay for a copy of the clipboard");
}

#[test]
fn a_commands_savepoint_copies_the_same_number_of_undo_steps_however_long_the_runs_history() {
    let copied = |n: usize| {
        let mut s = two_docs();
        crate::history::ENTRY_CLONES.with(|c| c.set(0));
        let r = run(&mut s, &format!("for (var i = 0; i < {n}; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});")).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(objects(&s, 1), n + 1);
        crate::history::ENTRY_CLONES.with(Cell::get)
    };
    let (few, many) = (copied(20), copied(200));
    // Each command copies at most its document's newest step, whatever the history holds.
    assert!(many <= 200 + few, "{few} steps copied for 20 commands, {many} for 200");
}

#[test]
fn undo_redo_and_a_long_redo_stack_copy_the_same_number_of_steps_per_command() {
    let copied = |n: usize| {
        let mut s = two_docs();
        crate::history::ENTRY_CLONES.with(|c| c.set(0));
        let source = format!(
            "for (var i = 0; i < {n}; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});\
             for (var i = 0; i < {n}; i++) vc.run('edit.undo');\
             for (var i = 0; i < {n}; i++) vc.run('select.none');\
             for (var i = 0; i < {n}; i++) vc.run('edit.redo');"
        );
        let r = run(&mut s, &source).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(objects(&s, 1), n + 1);
        crate::history::ENTRY_CLONES.with(Cell::get)
    };
    let (few, many) = (copied(20), copied(200));
    // Ten times the commands copy about ten times the steps: each command copies its document's
    // newest undo and redo steps, whatever the stacks hold.
    assert!(many <= 12 * few, "{few} steps copied for 80 commands, {many} for 800");
}

#[test]
fn a_failed_command_gives_back_the_redo_steps_and_an_undo_it_made() {
    let mut s = two_docs();
    for x in 1..=3 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    let before = state(&s);
    let save = script::Savepoint::take(&mut s, "shape.rectangle");
    s.execute("shape.rectangle", &rect(9)).unwrap();
    assert_eq!(s.documents()[1].history.redo.len(), 0);
    assert!(save.restore(&mut s), "the redo steps the new step cleared are put back");
    assert_eq!(state(&s), before);
    let save = script::Savepoint::take(&mut s, "edit.undo");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(save.restore(&mut s));
    assert_eq!(state(&s), before);
    for _ in 0..2 {
        s.execute("edit.redo", &json!({})).unwrap();
    }
    assert_eq!(objects(&s, 1), 4);
}

#[test]
fn a_failed_command_at_the_history_limit_keeps_the_oldest_step() {
    let mut s = two_docs();
    s.docs[1].history.limit = 5;
    let before = state(&s);
    for x in 1..=5 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    let save = script::Savepoint::take(&mut s, "shape.rectangle");
    s.execute("shape.rectangle", &rect(9)).unwrap();
    assert!(save.restore(&mut s), "the step the limit would have let go is put back");
    assert_eq!(objects(&s, 1), 6);
    for _ in 0..5 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(state(&s)["docs"][1]["art"], before["docs"][1]["art"]);
}

#[test]
fn a_snapshot_too_large_to_cross_throws_instead_of_reading_as_no_document() {
    let mut s = two_docs();
    s.docs[1].path = Some("x".repeat(17 << 20));
    let r = run(&mut s, "var m = ''; try { vc.document; m = 'read'; } catch (e) { m = e.name + ': ' + e.message; } vc.log(m);").unwrap();
    let m = r["log"][0].as_str().unwrap();
    assert!(m.starts_with("RangeError: vc.document.") && m.ends_with("is too large for a script"), "{m}");
}

#[test]
fn recovery_copies_made_between_slices_hold_the_art_before_the_run() {
    let store = std::sync::Arc::new(cmd::recovery::MemoryStore::default());
    let mut s = two_docs();
    s.recovery.set_store(store.clone());
    paused(&mut s, &format!("{} while (true) {{}}", two_rect_script()));
    cmd::recovery::save_copies(&mut s).unwrap();
    s.script_abandon();
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store);
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!((objects(&s, 0), objects(&s, 1)), (1, 1), "the copies hold the art from before the run");
}

#[test]
fn a_string_over_the_crossing_limit_does_not_cross() {
    let limits = vectorcraft_js::DataLimits { bytes: 20, ..vectorcraft_js::DataLimits::default() };
    assert!(script::to_data(&json!("four"), &limits, 0, &mut (0, 0)).is_ok());
    assert_eq!(script::to_data(&json!("fives"), &limits, 0, &mut (0, 0)), Err(String::new()));
}

#[test]
fn a_result_too_large_to_cross_names_its_place() {
    let limits = vectorcraft_js::DataLimits { bytes: 90, ..vectorcraft_js::DataLimits::default() };
    let v = json!({"a": [1, {"name": "x".repeat(40)}]});
    assert_eq!(script::to_data(&v, &limits, 0, &mut (0, 0)), Err(".a[1].name".to_string()));
}

#[test]
fn a_run_with_nobody_to_ask_ends_at_its_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    let before = state(&s);
    let source = "try { while (true) vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); } catch (e) { vc.run('shape.rectangle', {x:2,y:1,width:1,height:1}); }";
    let e = run(&mut s, source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

/// A run that moves each of many objects adds what it changes, whatever the length of the layer's
/// list, which each move copies. A run that adds more new art than the allowance ends.
#[test]
fn a_run_that_changes_each_object_stays_within_the_growth_allowance() {
    const OBJECTS: usize = 2_200;
    const ALLOWANCE: usize = 18 << 20;
    // The copies of the layer's list alone are larger than the allowance, with pointers of 4 bytes as well.
    const { assert!(OBJECTS * OBJECTS * 4 > ALLOWANCE) };
    let mut s = two_docs();
    s.edit("Add", |d, _| {
        let layer = d.layers[0].id;
        let model = (*d.layers[0].children().unwrap()[0]).clone();
        for _ in 1..OBJECTS {
            let mut n = model.clone();
            n.id = d.alloc_id();
            d.insert(Some(layer), usize::MAX, n)?;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let before = state(&s);
    let ids: Vec<u64> = s.documents()[1].doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    let left =
        |s: &Session| -> Vec<f64> { s.documents()[1].doc.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect() };
    let was = left(&s);
    TEST_GROWTH_BYTES.with(|g| g.set(Some(ALLOWANCE as u64)));
    let moved = run(&mut s, &format!("{ids:?}.forEach(function (id) {{ vc.run('object.move', {{ids: [id], dx: 7, dy: 0}}); }});"));
    let now = left(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = state(&s);
    TEST_GROWTH_BYTES.with(|g| g.set(Some(16 << 10)));
    let grown = run(&mut s, "for (var i = 0; i < 200; i++) vc.run('shape.rectangle', {x: i, y: 1, width: 1, height: 1});");
    TEST_GROWTH_BYTES.with(|g| g.set(None));
    assert_eq!(moved.unwrap()["ok"], true);
    assert_eq!(now, was.iter().map(|x| x + 7.0).collect::<Vec<_>>());
    assert_eq!(undone["docs"][1]["art"], before["docs"][1]["art"]);
    let e = grown.unwrap_err().to_string();
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), undone);
}

#[test]
fn a_document_a_run_opens_counts_toward_its_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let rects: String = (0..30).map(|i| format!(r#"<rect x="{i}" y="0" width="1" height="1"/>"#)).collect();
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{rects}</svg>"#);
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let mut s = two_docs();
    let before = state(&s);
    let source = format!("try {{ vc.run('document.open', {{name: 'a.svg', dataBase64: '{data}'}}); }} catch (e) {{}}");
    let e = run(&mut s, &source).unwrap_err().to_string();
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);

    // A document whose art is all in a symbol counts it too.
    let mut maker = Session::new();
    maker.execute("file.new", &json!({})).unwrap();
    for x in 0..30 {
        maker.execute("shape.rectangle", &rect(x)).unwrap();
    }
    maker.execute("select.all", &json!({})).unwrap();
    let instance = maker.execute("symbol.new", &json!({"name": "Many"})).unwrap()["id"].as_u64().unwrap();
    maker.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
    assert_eq!(objects(&maker, 0), 0);
    let data = maker.execute("document.serialize", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let source = format!("vc.run('document.open', {{name: 'b.vectorcraft', dataBase64: '{data}'}});");
    let e = run(&mut s, &source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

#[test]
fn graph_design_art_counts_toward_the_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    for x in 0..30 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    let before = state(&s);
    let designs = |s: &Session| s.documents().iter().map(|d| d.doc.graph_designs.len()).collect::<Vec<_>>();
    let designs_before = designs(&s);
    // A design saved from the selection in an open document.
    let e = run(&mut s, "vc.run('select.all'); vc.run('graph.design', {new: 'Many'});").unwrap_err().to_string();
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
    assert_eq!(designs(&s), designs_before);

    // A document a run opens whose art is all in a graph design.
    let mut maker = Session::new();
    maker.execute("file.new", &json!({})).unwrap();
    let ids: Vec<u64> = (0..30).map(|x| maker.execute("shape.rectangle", &rect(x)).unwrap()["id"].as_u64().unwrap()).collect();
    maker.execute("select.all", &json!({})).unwrap();
    maker.execute("graph.design", &json!({"new": "Many"})).unwrap();
    maker.execute("edit.clear", &json!({"ids": ids})).unwrap();
    assert_eq!(objects(&maker, 0), 0);
    assert_eq!(maker.documents()[0].doc.graph_designs[0].art.count_with_masks(), 31);
    let data = maker.execute("document.serialize", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let source = format!("vc.run('document.open', {{name: 'g.vectorcraft', dataBase64: '{data}'}});");
    let e = run(&mut s, &source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

#[test]
fn a_person_can_let_a_growing_run_go_on_or_stop_it() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let run_to_the_question = |s: &mut Session| {
        s.script_frames = true;
        run(s, "for (var i = 0; i < 25; i++) vc.run('shape.rectangle', {x:i,y:1,width:1,height:1});").unwrap();
        let slices = Cell::new(0);
        while !s.script_waiting() {
            assert!(s.script_pump().is_none());
            slices.set(slices.get() + 1);
            assert!(slices.get() < 1_000);
        }
        // Waiting takes no fuel, however often the frame comes round.
        assert!(s.script_pump().is_none());
    };
    let mut s = two_docs();
    run_to_the_question(&mut s);
    s.script_continue();
    assert!(!s.script_waiting());
    let done = loop {
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(objects(&s, 1), 26);

    let mut s = two_docs();
    let before = state(&s);
    run_to_the_question(&mut s);
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    assert!(!s.script_waiting());
    assert!(s.script_pump().unwrap().is_err());
    TEST_GROWTH.with(|g| g.set(None));
    assert_eq!(state(&s), before);
}

#[test]
fn point_changes_written_as_the_script_ends_wait_for_the_growth_answer() {
    // The point change waits in the object model until the script ends.
    let source = "app.activeDocument.pathItems[0].pathPoints[0].anchor = [3, -4];";
    let mut s = two_docs();
    let start = s.documents()[1].doc.clone();
    assert_eq!(run(&mut s, source).unwrap()["ok"], true);
    let added = start.added_bytes(&s.documents()[1].doc) as u64;
    assert!(added >= 3, "{added}");
    // The change goes past this allowance and stays within twice it.
    TEST_GROWTH_BYTES.with(|g| g.set(Some(added * 2 / 3)));
    let run_to_the_question = |s: &mut Session| {
        s.script_frames = true;
        run(s, source).unwrap();
        for _ in 0..1_000 {
            if s.script_waiting() {
                break;
            }
            assert!(s.script_pump().is_none());
        }
        assert!(s.script_waiting());
        assert!(s.script_pump().is_none());
        assert!(s.script_running());
    };
    let mut s = two_docs();
    let before = state(&s);
    let undo = s.documents()[1].history.undo.len();
    run_to_the_question(&mut s);
    assert_eq!(state(&s), before);
    s.script_continue();
    assert!(!s.script_waiting());
    let done = s.script_pump().expect("the run ends once it may go on");
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(s.documents()[1].history.undo.len(), undo + 1);
    assert_ne!(state(&s), before);

    let mut s = two_docs();
    let before = state(&s);
    run_to_the_question(&mut s);
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    let ended = s.script_pump().expect("a stopped run ends");
    TEST_GROWTH_BYTES.with(|g| g.set(None));
    assert!(ended.is_err());
    assert_eq!(s.script_report().unwrap()["kind"], "stopped");
    assert!(!s.script_running());
    assert_eq!(state(&s), before);
}

/// A script that ends past the allowance the person's last answer gave is asked again before its
/// changes are kept.
#[test]
fn a_finished_run_past_its_last_allowance_asks_again() {
    let draw = "vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); vc.run('shape.rectangle', {x:2,y:1,width:1,height:1});";
    let point = "var P = app.activeDocument.pathItems, q = P[0];\
                 for (var k = 1; k < P.length; k++) if (P[k].pathPoints.length > q.pathPoints.length) q = P[k];\
                 var p = q.pathPoints; for (var i = 0; i < p.length; i++) p[i].anchor = [i * 3, -4 - i];";
    // The path the script moves has 600 anchors, so its point changes weigh more than the
    // rectangles do.
    let two_docs = || {
        let mut s = two_docs();
        let id = s.documents()[1].doc.layers[0].children().unwrap()[0].id;
        let anchors: Vec<Value> = (0..600)
            .map(|i| json!({"x": f64::from(i), "y": f64::from(i % 7), "in": [f64::from(i), 0.0], "out": [f64::from(i), 0.0], "smooth": false}))
            .collect();
        s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": [{"anchors": anchors, "closed": false}]})).unwrap();
        s
    };
    let added = |source: &str| {
        let mut s = two_docs();
        let start = s.documents()[1].doc.clone();
        assert_eq!(run(&mut s, source).unwrap()["ok"], true);
        start.added_bytes(&s.documents()[1].doc) as u64
    };
    let whole = format!("{draw} {point}");
    let (m, p) = (added(draw), added(&whole) - added(draw));
    // The rectangles go past one object, which asks once, and stay within twice the bytes; the
    // point changes, written as the script ends, then go past the second allowance and also past
    // the third.
    let b = (m + p - 1) / 3;
    assert!(m <= 2 * b && 3 * b < m + p && m + p <= 4 * b, "m {m}, p {p}, b {b}");
    TEST_GROWTH.with(|g| g.set(Some(1)));
    TEST_GROWTH_BYTES.with(|g| g.set(Some(b)));
    let mut s = two_docs();
    s.script_frames = true;
    run(&mut s, &whole).unwrap();
    let mut questions = 0;
    let done = loop {
        assert!(questions < 10);
        if s.script_waiting() {
            questions += 1;
            s.script_continue();
        }
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    TEST_GROWTH.with(|g| g.set(None));
    TEST_GROWTH_BYTES.with(|g| g.set(None));
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(questions, 3, "asked mid-run, as the script ended, and again for the third allowance");
}

/// A script that ends with nothing left to write, past the allowance the person's last answer
/// gave, is asked again before its changes are kept.
#[test]
fn a_run_that_ends_past_its_last_allowance_with_nothing_to_write_asks_again() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    // 21 rectangles go past the first allowance, and the 45 the document opens go past the
    // second and stay within twice it, which leaves them past the third.
    let rects: String = (0..45).map(|i| format!(r#"<rect x="{i}" y="0" width="1" height="1"/>"#)).collect();
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{rects}</svg>"#);
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let source = format!(
        "for (var i = 0; i < 21; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});\
         vc.run('document.open', {{name: 'a.svg', dataBase64: '{data}'}});"
    );
    let mut s = two_docs();
    s.script_frames = true;
    run(&mut s, &source).unwrap();
    let mut questions = 0;
    let done = loop {
        assert!(questions < 10);
        if s.script_waiting() {
            questions += 1;
            s.script_continue();
        }
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    TEST_GROWTH.with(|g| g.set(None));
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(questions, 3, "asked for the rectangles, for the document, and again as the script ended");
}

#[test]
fn a_run_waiting_to_grow_stops_at_the_next_slice_once_its_work_is_canceled() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    let before = state(&s);
    s.script_frames = true;
    run(&mut s, "for (var i = 0; i < 25; i++) vc.run('shape.rectangle', {x:i,y:1,width:1,height:1});").unwrap();
    let token = crate::cancel::CancelToken::new();
    for _ in 0..1_000 {
        if s.script_waiting() {
            break;
        }
        assert!(crate::cancel::scope(&token, None, || s.script_pump()).is_none());
    }
    assert!(s.script_waiting());
    token.cancel();
    let ended = crate::cancel::scope(&token, None, || s.script_pump());
    TEST_GROWTH.with(|g| g.set(None));
    assert!(ended.expect("the run goes on waiting for Continue").is_err());
    assert_eq!(s.script_report().unwrap()["kind"], "stopped");
    assert!(!s.script_running());
    assert_eq!(state(&s), before);
}

/// Script text: pieces that change documents, throw or loop, mixed with arbitrary text.
fn source_text() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::prelude::*;
    let piece = prop_oneof![
        Just("vc.run('shape.rectangle', {x:1,y:1,width:5,height:5});".to_string()),
        Just("vc.run('select.all'); vc.run('edit.clear');".to_string()),
        Just("vc.run('file.new', {});".to_string()),
        Just("vc.run('document.activate', {index:0});".to_string()),
        Just("vc.run('no.such');".to_string()),
        Just("vc.log(vc.document);".to_string()),
        Just("throw new Error('x');".to_string()),
        Just("vc.run('shape.rectangle', {x:2,y:2,width:5,height:5}); throw new Error('y');".to_string()),
        Just("while (true) {}".to_string()),
        Just("var o = {}; o.o = o; vc.run('shape.rectangle', o);".to_string()),
        Just("{".to_string()),
        Just("try {".to_string()),
        Just("} catch (e) {}".to_string()),
        Just("\n#include \"x.jsxinc\"\n".to_string()),
        Just("\n//@include 'x\n".to_string()),
        Just("\n#includepath \";;..;\"\n".to_string()),
        Just("\n#script \"\"\n".to_string()),
        Just("\n#target\n".to_string()),
        Just("\n#strict on\n".to_string()),
        Just("\n#\u{0}\n".to_string()),
        Just("try { $.evalFile('x.jsx', NaN); } catch (e) {}".to_string()),
        "\n#[a-z]{0,12}[ -~]{0,20}\n",
        "[ -~]{0,30}",
        "\\PC{0,10}",
    ];
    proptest::collection::vec(piece, 0..12).prop_map(|p| p.concat())
}

/// The debug text of each open document but its next id, and the rest of what a rollback puts back.
/// The text leaves out the counts of font and plug-in changes, which other tests move. A
/// failed run raises the next id past the ids it gave out, which [`next_ids`] reads.
fn saved(s: &Session) -> (Value, Vec<String>) {
    let docs = s
        .documents()
        .iter()
        .map(|d| {
            let mut doc = (*d.doc).clone();
            doc.raise_next_id(1 << 50);
            format!("{doc:?}")
        })
        .collect();
    (state(s), docs)
}

fn next_ids(s: &Session) -> Vec<u64> {
    s.documents().iter().map(|d| d.doc.peek_next_id()).collect()
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    /// Any script text ends with a report or a script error, and a run that fails leaves every
    /// document as it was.
    #[test]
    fn any_source_ends_with_a_report_or_a_script_error(source in source_text()) {
        let mut s = two_docs();
        let (before, ids) = (saved(&s), next_ids(&s));
        match s.execute("script.run", &json!({"source": source, "maxFuel": 200_000})) {
            Ok(r) => proptest::prop_assert_eq!(&r["ok"], &json!(true), "{}", r),
            Err(e) => {
                proptest::prop_assert!(matches!(e, EngineError::Other(_)), "{:?}", e);
                let kind = s.script_report.as_ref().map(|r| r["kind"].clone());
                proptest::prop_assert!(kind.as_ref().is_some_and(|k| k != "internal"), "{:?}: {}", kind, e);
                proptest::prop_assert_eq!(saved(&s), before);
                proptest::prop_assert_eq!((next_ids(&s).len(), ids.len()), (2, 2));
                proptest::prop_assert!(next_ids(&s).iter().zip(&ids).all(|(after, was)| after >= was), "{:?} after {:?}", next_ids(&s), ids);
            }
        }
    }
}
