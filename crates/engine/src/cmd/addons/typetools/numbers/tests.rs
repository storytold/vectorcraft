//! Make Numbers Sequence: the numbers a sequence gives, what each replace mode changes, the
//! orders, removed objects, one undo step, and bad params refused without a change.

use serde_json::{Value, json};
use vectorcraft_addons::typetools::numbers::text_passes;
use vectorcraft_doc::{NodeId, NodeKind, TextObject, TextRun};

use super::{COMMAND as C, Options, apply, edits, number_spans, placeholder_spans, sequence};
use crate::Session;
use crate::tests::calls::undo_len;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn text_at(s: &mut Session, x: f64, y: f64, words: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": x, "y": y, "text": words, "size": 20})).unwrap()["id"].as_u64().unwrap())
}

fn plain(s: &Session, id: NodeId) -> String {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

fn seq(p: Value, count: usize) -> Vec<String> {
    sequence(&Options::parse(&p).unwrap(), count)
}

#[test]
fn a_sequence_steps_toward_its_end_and_pads_with_zeros() {
    assert_eq!(seq(json!({"start": 1, "step": 5, "end": 20}), 10), ["01", "06", "11", "16"], "stops past the end");
    assert_eq!(seq(json!({"start": 10, "step": 3, "end": 1, "leadingZeros": false}), 10), ["10", "7", "4", "1"], "the step turns to run down");
    assert_eq!(seq(json!({"start": 8, "digits": 3}), 3), ["008", "009", "010"]);
    assert_eq!(seq(json!({"start": -1, "step": 1}), 3), ["-1", "0", "1"], "negative numbers get no zeros");
    assert_eq!(seq(json!({"start": 0.1, "step": 0.1, "leadingZeros": false}), 3), ["0.1", "0.2", "0.3"], "no rounding noise");
    assert_eq!(seq(json!({"start": 1, "step": 0.25, "trailingZeros": true}), 3), ["1.00", "1.25", "1.50"]);
    assert_eq!(seq(json!({"start": 4, "step": 0}), 3), ["4", "4", "4"]);
    assert_eq!(
        seq(json!({"start": 1e9 + 0.1, "step": 0.1, "end": 1e9 + 0.3}), 5),
        ["1000000000.1", "1000000000.2", "1000000000.3"],
        "a value that rounds to the end counts"
    );
    assert_eq!(
        seq(json!({"start": 10000000000.1, "step": 0.1, "end": 10000000000.3}), 5),
        ["10000000000.1", "10000000000.2", "10000000000.3"],
        "large values keep the inclusive decimal end"
    );
    assert_eq!(seq(json!({"start": 1e12, "step": 0.000001, "end": 1e12}), 3), ["1000000000000"], "an end equal to the start counts");
    assert_eq!(
        seq(json!({"start": 999999999999.9_f64, "step": 0.000001}), 3),
        ["999999999999.9", "999999999999.900001", "999999999999.900002"],
        "large values keep their decimal digits when scaled for a small step"
    );
    assert_eq!(
        seq(json!({"start": 999999999999.9_f64, "step": 0.000001, "end": 999999999999.9_f64}), 3),
        ["999999999999.9"],
        "the end uses the same decimal scaling as the start"
    );
    assert_eq!(seq(json!({"start": 0.1, "step": 3.3}), 4), ["00.1", "03.4", "06.7", "10"], "padded to the rounded last number");
    assert_eq!(seq(json!({"start": 1, "step": 1_000_000_000_000_u64}), 9009).last().map(String::as_str), Some("9008000000000001"));
    assert_eq!(seq(json!({"start": -0.25, "step": 0.125}), 5), ["-0.25", "-0.125", "0", "0.125", "0.25"]);
    assert_eq!(seq(json!({"start": -0.0000001, "step": 0}), 1), ["0"], "rounded zero has no minus sign");
    assert_eq!(seq(json!({"start": 9.9999999, "step": 0}), 1), ["10"], "width uses the rounded whole part");
    assert_eq!(seq(json!({"start": -0.0000005, "step": 0}), 1), ["-0.000001"], "decimal ties round away from zero");
}

#[test]
fn unthreaded_type_checks_the_threads_once() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|i| text_at(&mut s, 40.0, 100.0 + 40.0 * f64::from(i), "x")).collect();
    let scans = super::threads::thread_scans();
    super::make_numbers(&mut s, &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    assert_eq!(super::threads::thread_scans() - scans, 1, "selection size does not multiply thread scans");
    assert_eq!(ids.iter().map(|id| plain(&s, *id)).collect::<Vec<_>>(), ["1", "2", "3"]);
}

#[test]
fn threaded_type_is_refused() {
    let mut s = session();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "1 2 3", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let n = undo_len(&s);
    assert!(s.execute(C, &json!({"ids": [a, b]})).is_err());
    assert_eq!((plain(&s, NodeId(a)), undo_len(&s)), ("1 2 3".to_string(), n));
}

/// Replacing numbers or placeholders skips threaded type that holds none, as it skips other type.
#[test]
fn threaded_type_with_nothing_to_replace_is_skipped() {
    let mut s = session();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "a b c", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let seat = text_at(&mut s, 40.0, 300.0, "Seat 0");
    let scans = super::threads::thread_scans();
    let builds = super::threads::story_builds();
    let out = s.execute(C, &json!({"ids": [a, b, seat.0], "replace": "numbers", "start": 4})).unwrap();
    assert_eq!(super::threads::thread_scans() - scans, 1, "one thread index");
    assert_eq!(super::threads::story_builds() - builds, 1, "selected frames of one story share its match check");
    assert_eq!(out["count"], json!(1));
    assert_eq!((plain(&s, NodeId(a)), plain(&s, seat)), ("a b c".to_string(), "Seat 4".to_string()));
    let n = undo_len(&s);
    let scans = super::threads::thread_scans();
    let builds = super::threads::story_builds();
    assert!(s.execute(C, &json!({"ids": [a, b], "replace": "placeholder"})).is_ok(), "no placeholder in the story");
    assert_eq!(super::threads::thread_scans() - scans, 1, "one thread index");
    assert_eq!(super::threads::story_builds() - builds, 1, "selected frames of one story share its match check");
    assert!(s.execute(C, &json!({"ids": [a, b]})).is_err(), "the whole text of threaded type is still refused");
    assert_eq!(undo_len(&s), n);
}

/// A placeholder in a threaded story is refused even when no one frame holds all of it.
#[test]
fn threaded_type_whose_story_holds_a_placeholder_is_refused() {
    let mut s = session();
    let words = format!("{} {{%n}}", "word ".repeat(40));
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": words, "area": {"width": 60, "height": 30}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 300, "height": 300})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let first = plain(&s, NodeId(a));
    let second = plain(&s, NodeId(b));
    assert!(!first.contains("{%n}"), "the selected frame alone has no placeholder");
    assert!((first + &second).contains("{%n}"), "the story contains the placeholder in thread order");
    let n = undo_len(&s);
    assert!(s.execute(C, &json!({"ids": [a], "replace": "placeholder"})).is_err());
    assert_eq!(undo_len(&s), n);
}

#[test]
fn the_spans_find_numbers_and_placeholders() {
    assert_eq!(number_spans("No. 12, page 3.5 of 1,000."), [(4, 6), (13, 16), (20, 25)]);
    assert!(number_spans("none").is_empty());
    assert_eq!(placeholder_spans("a{%N}b{%n}"), [(1, 5), (6, 10)]);
}

#[test]
fn the_whole_text_gets_numbered_in_stacking_order_as_one_step() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|i| text_at(&mut s, 40.0, 100.0 + 40.0 * f64::from(i), "x")).collect();
    let n = undo_len(&s);
    let out = s.execute(C, &json!({"ids": [ids[2].0, ids[0].0, ids[1].0], "start": 7})).unwrap();
    assert_eq!(out["count"], json!(3));
    assert_eq!(ids.iter().map(|id| plain(&s, *id)).collect::<Vec<_>>(), ["7", "8", "9"], "from the back");
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(ids.iter().all(|id| plain(&s, *id) == "x"), "undone");
}

#[test]
fn numbers_and_placeholders_are_replaced_inside_the_text() {
    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, "Seat 99, row 4");
    let b = text_at(&mut s, 40.0, 140.0, "no digits");
    let c = text_at(&mut s, 40.0, 180.0, "Seat 1");
    s.execute(C, &json!({"ids": [a.0, b.0, c.0], "replace": "numbers", "start": 5})).unwrap();
    assert_eq!([plain(&s, a), plain(&s, b), plain(&s, c)], ["Seat 5, row 5", "no digits", "Seat 6"], "text with no number is skipped");
    let d = text_at(&mut s, 40.0, 220.0, "Tag {%N} / {%n}");
    let e = text_at(&mut s, 40.0, 260.0, "Tag 3");
    s.execute(C, &json!({"ids": [d.0, e.0], "replace": "placeholder", "start": 2})).unwrap();
    assert_eq!([plain(&s, d), plain(&s, e)], ["Tag 2 / 2", "Tag 3"]);
}

#[test]
fn ruby_follows_each_number_or_placeholder_replacement() {
    let mut s = session();
    let word = "漢字";
    for (replace, words) in [("numbers", "1 2 漢字"), ("placeholder", "{%n} {%N} 漢字")] {
        let id = text_at(&mut s, 40.0, 100.0, words);
        let start = words.find(word).unwrap();
        s.execute("type.ruby", &json!({"ids": [id.0], "start": start, "end": start + word.len(), "text": "かんじ"})).unwrap();
        s.execute(C, &json!({"ids": [id.0], "replace": replace, "start": 123456})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
        let text = t.plain_text();
        assert_eq!(text, "123456 123456 漢字");
        assert_eq!(t.ruby.len(), 1);
        let ruby = &t.ruby[0];
        assert_eq!(&text[ruby.start..ruby.end], word, "ruby follows both replacements in {replace} mode");
        assert_eq!(ruby.text, "かんじ");
    }
}

#[test]
fn rows_and_columns_order_by_position() {
    let mut s = session();
    // Created bottom-right first, so stacking order differs from both positions.
    let br = text_at(&mut s, 300.0, 200.0, "x");
    let tl = text_at(&mut s, 40.0, 100.0, "x");
    let bl = text_at(&mut s, 40.0, 200.0, "x");
    let tr = text_at(&mut s, 300.0, 102.0, "x");
    let ids = json!([br.0, tl.0, bl.0, tr.0]);
    s.execute(C, &json!({"ids": ids, "order": "rows"})).unwrap();
    assert_eq!([tl, tr, bl, br].map(|id| plain(&s, id)), ["1", "2", "3", "4"], "a small offset stays in its row");
    s.execute(C, &json!({"ids": ids, "order": "columns"})).unwrap();
    assert_eq!([tl, bl, tr, br].map(|id| plain(&s, id)), ["1", "2", "3", "4"]);
}

#[test]
fn an_end_leaves_the_rest_or_removes_it() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..4).map(|i| text_at(&mut s, 40.0, 100.0 + 40.0 * f64::from(i), "x")).collect();
    let all = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
    s.execute(C, &json!({"ids": all, "end": 2})).unwrap();
    assert_eq!(ids.iter().map(|id| plain(&s, *id)).collect::<Vec<_>>(), ["1", "2", "x", "x"]);
    let out = s.execute(C, &json!({"ids": all, "start": 5, "end": 6, "removeUnused": true})).unwrap();
    assert_eq!(out["removed"], json!([ids[2].0, ids[3].0]));
    assert!(s.doc().unwrap().doc.node(ids[3]).is_none());
}

#[test]
fn shuffle_gives_every_number_once() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..6).map(|i| text_at(&mut s, 40.0, 60.0 + 40.0 * f64::from(i), "x")).collect();
    let all = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
    s.execute(C, &json!({"ids": all, "shuffle": true, "seed": 3, "leadingZeros": false})).unwrap();
    let mut got: Vec<String> = ids.iter().map(|id| plain(&s, *id)).collect();
    assert_ne!(got, ["1", "2", "3", "4", "5", "6"], "seed 3 moves them");
    got.sort();
    assert_eq!(got, ["1", "2", "3", "4", "5", "6"]);
}

#[test]
fn shuffle_with_an_end_can_number_any_object() {
    let mut numbered = [false; 6];
    for seed in 0..40 {
        let mut s = session();
        let ids: Vec<NodeId> = (0..6).map(|i| text_at(&mut s, 40.0, 60.0 + 40.0 * f64::from(i), "x")).collect();
        let all = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
        let out = s.execute(C, &json!({"ids": all, "shuffle": true, "seed": seed, "end": 2, "removeUnused": true})).unwrap();
        assert_eq!(out["removed"].as_array().unwrap().len(), 4);
        for (i, id) in ids.iter().enumerate() {
            numbered[i] |= s.doc().unwrap().doc.node(*id).is_some();
        }
    }
    assert_eq!(numbered, [true; 6], "every object is numbered for some seed");
}

#[test]
fn the_same_seed_numbers_and_removes_the_same_objects() {
    let run = || {
        let mut s = session();
        let ids: Vec<NodeId> = (0..8).map(|i| text_at(&mut s, 40.0, 40.0 + 40.0 * f64::from(i), "x")).collect();
        let all = json!(ids.iter().map(|id| id.0).collect::<Vec<_>>());
        let out = s.execute(C, &json!({"ids": all, "shuffle": true, "seed": 11, "end": 4, "removeUnused": true})).unwrap();
        let texts: Vec<Option<String>> = ids.iter().map(|id| s.doc().unwrap().doc.node(*id).map(|_| plain(&s, *id))).collect();
        let removed: Vec<usize> =
            out["removed"].as_array().unwrap().iter().map(|r| ids.iter().position(|id| Some(id.0) == r.as_u64()).unwrap()).collect();
        (texts, removed)
    };
    let (texts, removed) = run();
    assert_eq!(removed.len(), 4);
    assert_eq!(run(), (texts, removed), "seed 11 gives each object the same number and removes the same ones");
}

fn group_of(s: &mut Session, ids: &[NodeId]) -> NodeId {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.doc().unwrap().doc.parent_of(ids[0]).unwrap()
}

#[test]
fn a_negative_number_in_the_text_is_replaced_with_its_sign() {
    assert_eq!(number_spans("Seat -4, A-4"), [(5, 7), (11, 12)], "a hyphen after a letter is not a sign");
    assert_eq!(number_spans("É-4"), [(3, 4)], "nor after a letter outside ASCII");
    assert_eq!(number_spans("E\u{301}-4"), [(4, 5)], "nor after a letter with a combining mark");
    assert_eq!(number_spans("क्-4"), [(7, 8)], "nor after a letter with a virama");
    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, "Seat -4");
    let b = text_at(&mut s, 40.0, 140.0, "Seat 9");
    s.execute(C, &json!({"ids": [a.0, b.0], "replace": "numbers", "start": 2, "step": -3})).unwrap();
    assert_eq!([plain(&s, a), plain(&s, b)], ["Seat 2", "Seat -1"]);
}

#[test]
fn a_match_that_already_reads_the_number_is_not_edited() {
    let text = "5 and 4";
    assert_eq!(super::edits(text, number_spans(text), "5"), [(6, 7, "5".to_string())]);
}

#[test]
fn too_many_matches_in_one_run_are_refused() {
    let mut unchanged = session();
    let text = vec!["1"; super::MAX_MATCHES + 1].join(" ");
    let id = text_at(&mut unchanged, 40.0, 100.0, &text);
    let before = undo_len(&unchanged);
    let out = unchanged.execute(C, &json!({"ids": [id.0], "start": 1, "replace": "numbers"})).unwrap();
    assert_eq!(out["count"], 0);
    assert_eq!(plain(&unchanged, id), text);
    assert_eq!(undo_len(&unchanged), before);

    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, &"{%n}".repeat(super::MAX_MATCHES + 1));
    let n = undo_len(&s);
    assert!(s.execute(C, &json!({"ids": [a.0], "replace": "placeholder"})).is_err());
    assert_eq!(undo_len(&s), n);
    // Whole texts are not matches: the object limit covers them.
    s.execute("edit.undo", &json!({})).unwrap();
    text_at(&mut s, 40.0, 140.0, "x");
    // Each duplicate of the whole selection doubles it: 2^14 objects in 14 steps.
    for _ in 0..14 {
        s.execute("edit.duplicate", &json!({})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
    }
    let count = s.doc().unwrap().selection.objects.len();
    assert!(count > super::MAX_MATCHES, "{count} objects");
    let out = s.execute(C, &json!({"step": 0}));
    assert!(out.is_ok());
    let out = out.unwrap();
    assert!(out["count"].as_u64().unwrap() > super::MAX_MATCHES as u64);
}

#[test]
fn locked_and_hidden_type_in_a_group_is_left_alone() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..3).map(|i| text_at(&mut s, 40.0, 100.0 + 40.0 * f64::from(i), "x")).collect();
    let group = group_of(&mut s, &ids);
    s.execute("object.setProps", &json!({"ids": [ids[1].0], "locked": true})).unwrap();
    s.execute("object.setProps", &json!({"ids": [ids[2].0], "visible": false})).unwrap();
    let out = s.execute(C, &json!({"ids": [group.0], "end": 1, "removeUnused": true})).unwrap();
    assert_eq!(out["removed"], json!([]));
    assert_eq!(ids.iter().map(|id| plain(&s, *id)).collect::<Vec<_>>(), ["1", "x", "x"]);
}

#[test]
fn removing_unused_type_keeps_a_clipping_mask_and_the_selection() {
    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, "x");
    let b = text_at(&mut s, 40.0, 140.0, "x");
    // The top object becomes the mask; it sits lowest on the page, so rows number it last.
    let mask = text_at(&mut s, 40.0, 300.0, "x");
    s.execute("select.set", &json!({"ids": [a.0, b.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = s.doc().unwrap().doc.parent_of(mask).unwrap();
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    let out = s.execute(C, &json!({"order": "rows", "end": 1, "removeUnused": true})).unwrap();
    assert_eq!(out["removed"], json!([b.0]), "the mask stays");
    assert!(s.doc().unwrap().doc.node(mask).is_some());
    assert_eq!(s.doc().unwrap().selection.objects, [group], "the group stays selected");
}

#[test]
fn rows_are_found_among_the_type_that_gets_numbers() {
    let mut s = session();
    let upper = text_at(&mut s, 300.0, 100.0, "1");
    let lower = text_at(&mut s, 40.0, 135.0, "1");
    let h1 = NodeId(s.execute("text.create", &json!({"x": 40, "y": 400, "text": "Title", "size": 200})).unwrap()["id"].as_u64().unwrap());
    let h2 = NodeId(s.execute("text.create", &json!({"x": 40, "y": 700, "text": "Title", "size": 200})).unwrap()["id"].as_u64().unwrap());
    s.execute(C, &json!({"ids": [upper.0, lower.0, h1.0, h2.0], "replace": "numbers", "order": "rows", "start": 1, "leadingZeros": false})).unwrap();
    assert_eq!([plain(&s, upper), plain(&s, lower)], ["1", "2"], "headings without numbers do not merge the rows");
}

#[test]
fn a_run_that_changes_nothing_makes_no_step_and_bad_params_fail() {
    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, "1");
    let n = undo_len(&s);
    assert_eq!(s.execute(C, &json!({"ids": [a.0]})).unwrap()["count"], json!(0));
    assert_eq!(undo_len(&s), n);
    for p in [
        json!({"ids": [a.0], "start": "one"}),
        json!({"ids": [a.0], "step": 1e13}),
        json!({"ids": [a.0], "order": "diagonal"}),
        json!({"ids": [a.0], "digits": 0}),
        json!({"ids": [a.0], "removeUnused": true}),
        json!({"ids": [a.0], "shuffle": "yes"}),
        json!({"ids": [a.0], "seed": "x"}),
    ] {
        assert!(s.execute(C, &p).is_err(), "{p} fails");
    }
    assert_eq!((plain(&s, a), undo_len(&s)), ("1".to_string(), n));
}

#[test]
fn a_long_text_is_numbered_in_a_few_passes() {
    let mut s = session();
    let a = text_at(&mut s, 40.0, 100.0, &"9 ".repeat(2_000));
    let before = text_passes();
    s.execute(C, &json!({"ids": [a.0], "replace": "numbers", "start": 1})).unwrap();
    let passes = text_passes() - before;
    assert_eq!(plain(&s, a), "1 ".repeat(2_000));
    assert!(passes <= 4, "2,000 numbers in one object took {passes} passes over its text");
}

/// `t` with `changes` made one at a time, as the command made them before it made them in one pass.
fn one_at_a_time(t: &TextObject, changes: &[(usize, usize, String)]) -> TextObject {
    let mut t = t.clone();
    for (a, b, n) in changes {
        t.splice_paras(*a, *b, n);
        vectorcraft_text::edit::replace_range(&mut t.runs, *a, *b, n);
        t.ruby_after_replace(*a, *b, n.len());
    }
    t
}

#[test]
fn numbers_made_in_one_pass_keep_the_styles_and_ruby_of_one_at_a_time() {
    let mut s = session();
    let id = text_at(&mut s, 40.0, 100.0, "x");
    let NodeKind::Text(base) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
    let base = base.clone();
    let style = |size: f64, glyph: Option<char>| {
        let mut st = base.first_style();
        st.size = size;
        st.glyph_alternate = glyph.map(|ch| serde_json::from_value(json!({"ch": ch.to_string(), "gid": 7, "font": "F"})).unwrap());
        st
    };
    let ruby = |start: usize, end: usize| serde_json::from_value(json!({"start": start, "end": end, "text": "r"})).unwrap();
    // Runs that split numbers, start at them and end inside them, with glyph choices and ruby
    // over, across and between the numbers.
    type Case<'a> = (Vec<(&'a str, f64, Option<char>)>, Vec<(usize, usize)>);
    let cases: Vec<Case> = vec![
        (vec![("a12 b", 10.0, None), ("34 c5", 12.0, Some('3')), ("6 -7.8 9", 14.0, None)], vec![(1, 3), (0, 6), (7, 12), (12, 14), (16, 18)]),
        (vec![("1", 10.0, Some('1')), ("2", 11.0, Some('2')), (" x ", 12.0, None), ("333", 13.0, None)], vec![(0, 2), (2, 4), (5, 8)]),
        (vec![("no 1, 2 or 3", 10.0, None), ("", 11.0, None), ("44", 12.0, Some('4'))], vec![(3, 4), (4, 9), (13, 14)]),
        (vec![("a", 10.0, Some('a')), ("a", 10.0, Some('a')), (" 12 34", 10.0, None)], vec![(3, 5), (6, 8)]),
        // A paragraph for each of three styles, with numbers at both sides of each break.
        (vec![("12 a 3\n4", 10.0, None), ("56 b\n7", 12.0, None), (" 88", 14.0, None)], vec![(0, 2), (5, 6), (7, 10), (13, 14)]),
    ];
    for (runs, spans) in cases {
        let mut t = base.clone();
        t.runs = runs.iter().map(|(text, size, glyph)| TextRun { text: text.to_string(), style: style(*size, *glyph), inline: None }).collect();
        let text = t.plain_text();
        t.paras = (0..text.split('\n').count())
            .map(|i| {
                let mut para = t.para.clone();
                para.space_before = 1.0 + i as f64;
                para
            })
            .collect();
        // Without ruby the runs are rebuilt in one pass; with it each change is made in turn.
        for with_ruby in [false, true] {
            t.ruby = if with_ruby { spans.iter().map(|(a, b)| ruby(*a, *b)).collect() } else { Vec::new() };
            for number in ["0", "123456", "5", "123"] {
                let changes = edits(&text, number_spans(&text), number);
                let mut fast = t.clone();
                apply(&mut fast, &changes);
                let slow = one_at_a_time(&t, &changes);
                assert_eq!((&fast.runs, &fast.ruby, &fast.paras), (&slow.runs, &slow.ruby, &slow.paras), "{text:?} numbered {number}");
            }
        }
    }
}
