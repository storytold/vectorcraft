//! The `lines`, `insertionPoints` and `textRanges` of text frames, text ranges and stories in the
//! script object model.

use serde_json::{Value, json};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{layouts_on_this_thread, steady_fonts};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// A document with point type holding `text`.
fn doc_with(text: &str) -> (Session, NodeId) {
    let mut s = new_doc();
    let id = s.execute("text.create", &json!({"x": 20, "y": 100, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(id))
}

/// Area type `width` × `height` at `x` holding `text`. At 12 pt a frame 28 pt wide holds one
/// three-letter word on a line.
fn area(s: &mut Session, x: f64, width: f64, height: f64, text: &str) -> NodeId {
    let r = s.execute("text.create", &json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn plain(s: &Session, id: NodeId) -> String {
    match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

/// Two frames of one story: the first holds one line of `text`, and the rest is in the second.
fn threaded(text: &str) -> (Session, NodeId, NodeId) {
    let mut s = new_doc();
    let a = area(&mut s, 10.0, 28.0, 18.0, text);
    let b = area(&mut s, 150.0, 28.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, a, b)
}

/// Script functions: the contents of each item of `list`, and the message `f` throws.
const HELPERS: &str = "var f = app.activeDocument.textFrames[0];\
    function all(list) { var m = []; for (var i = 0; i < list.length; i++) m.push(list[i].contents); return m; }\
    function thrown(f) { try { f(); return null; } catch (e) { return String(e.message); } }\n";

#[test]
fn a_frames_lines_end_at_its_breaks() {
    let (mut s, _) = doc_with("one\ntwo\u{2028}three\n\nend");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} vc.log(all(f.lines)); vc.log([f.lines[2].start, f.lines[2].end, f.lines[3].start, f.lines[3].length]);\
             vc.log(all(f.textRange.lines)); vc.log(all(f.words[1].lines)); vc.log(all(f.paragraphs[1].lines));\
             vc.log([f.lines.typename, f.lines[0].typename, f.lines.parent.contents === f.contents, f.lines[5] === undefined]);"
        ),
    );
    let lines = json!(["one", "two", "three", "", "end"]);
    // "one", its break, "two" and a forced break are the 8 units before "three".
    assert_eq!(
        out,
        [lines.clone(), json!([8, 13, 14, 0]), lines, json!(["two"]), json!(["two", "three"]), json!(["Lines", "TextRange", true, true])]
    );
}

/// The line after a break at the end of the text belongs only to an empty range there.
#[test]
fn a_break_at_the_end_of_the_text_starts_a_line_only_for_an_empty_range() {
    for text in ["a\n", "a\u{2028}"] {
        let (mut s, _) = doc_with(text);
        let out = log(&mut s, &format!("{HELPERS} vc.log(all(f.lines)); var end = f.insertionPoints[2].lines; vc.log([end.length, end[0].start]);"));
        assert_eq!(out, [json!(["a"]), json!([1, 2])], "{text:?}");
    }
}

#[test]
fn lines_wrap_as_the_text_is_laid_out_and_leave_out_text_that_does_not_fit() {
    let mut s = new_doc();
    area(&mut s, 10.0, 28.0, 200.0, "one two six ten");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} vc.log(all(f.lines)); vc.log(all(f.words[2].lines));\
             var kept = f.lines[1]; kept.contents = 'max\\rwho '; vc.log(all(f.lines)); vc.log(kept.contents);"
        ),
    );
    assert_eq!(out, [json!(["one ", "two ", "six ", "ten"]), json!(["six "]), json!(["one ", "max", "who ", "six ", "ten"]), json!("max\rwho ")]);
    // Two lines of 12 pt type fit in 34 pt.
    let mut s = new_doc();
    area(&mut s, 10.0, 28.0, 34.0, "one two six ten");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} vc.log(all(f.lines)); vc.log(f.words[3].lines.length); vc.log(f.words.length);\
             vc.log([f.insertionPoints[7].lines.length, f.insertionPoints[8].lines.length]);"
        ),
    );
    // The point after "one two " is before text that does not fit.
    assert_eq!(out, [json!(["one ", "two "]), json!(0), json!(4), json!([1, 0])]);
    let mut s = new_doc();
    area(&mut s, 10.0, 28.0, 18.0, "one\ntwo");
    let out =
        log(&mut s, &format!("{HELPERS} vc.log(all(f.lines)); vc.log([f.insertionPoints[3].lines.length, f.insertionPoints[4].lines.length]);"));
    assert_eq!(out, [json!(["one"]), json!([1, 0])]);
    // The empty line between the two breaks does not fit, and the second break is on it.
    let mut s = new_doc();
    let id = area(&mut s, 10.0, 28.0, 18.0, "a\u{2028}\nb");
    let out = log(&mut s, &format!("{HELPERS} vc.log(all(f.lines)); vc.log(f.insertionPoints[2].lines.length); f.lines.removeAll();"));
    assert_eq!(out, [json!(["a"]), json!(0)]);
    assert_eq!(plain(&s, id), "\nb");
}

/// The text of `id` by the size of its type, 12 or 30 pt.
fn sized(s: &Session, id: NodeId) -> (String, String) {
    let NodeKind::Text(t) = &s.active().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
    let of = |size: f64| t.runs.iter().filter(|r| r.style.size == size).map(|r| r.text.as_str()).collect::<String>();
    (of(12.0), of(30.0))
}

const BIG: &str = "var big = app.activeDocument.characterStyles.add('Big'); big.characterAttributes.size = 30;";

#[test]
fn a_style_applies_to_whole_lines_and_to_text_ranges() {
    for (list, want) in [("f.words[1].lines", ("\nsix", "one two")), ("f.words[1].textRanges", ("one \nsix", "two"))] {
        let (mut s, id) = doc_with("one two\nsix");
        run(&mut s, &format!("{HELPERS} {BIG} big.applyTo({list});")).unwrap();
        assert_eq!(sized(&s, id), (want.0.into(), want.1.into()), "{list}");
    }
    // Text that does not fit is in no line and keeps its style.
    for (list, want) in [("f.lines", ("six ten", "one two ")), ("f.words[3].lines", ("one two six ten", ""))] {
        let mut s = new_doc();
        let id = area(&mut s, 10.0, 28.0, 34.0, "one two six ten");
        run(&mut s, &format!("{HELPERS} {BIG} big.applyTo({list});")).unwrap();
        assert_eq!(sized(&s, id), (want.0.into(), want.1.into()), "{list}");
    }
}

#[test]
fn type_on_a_path_is_one_line() {
    let mut s = new_doc();
    s.execute("path.create", &json!({"anchors": [{"x": 20, "y": 200}, {"x": 500, "y": 220}], "closed": false})).unwrap();
    let out = log(
        &mut s,
        &format!("var d = app.activeDocument; d.textFrames.pathText(d.pathItems[0]).contents = 'one two'; {HELPERS} vc.log(all(f.lines));"),
    );
    assert_eq!(out, [json!(["one two"])]);
    // A break inside the text stays in its line, and the one at the end does not.
    let source = "f.contents = 'one\\rtwo\\r'; vc.log(all(f.lines)); vc.log([f.contents.length, all(f.insertionPoints[8].lines)]);";
    let out = log(&mut s, &format!("{HELPERS} {source}"));
    assert_eq!(out, [json!(["one\rtwo"]), json!([8, ["one\rtwo"]])]);
}

/// The break before the text that does not fit the path ends the line.
#[test]
fn type_on_a_short_path_leaves_out_the_break_before_text_that_does_not_fit() {
    let mut s = new_doc();
    s.execute("path.create", &json!({"anchors": [{"x": 20, "y": 200}, {"x": 46, "y": 200}], "closed": false})).unwrap();
    let out = log(
        &mut s,
        &format!(
            "var d = app.activeDocument; d.textFrames.pathText(d.pathItems[0]).contents = 'one\\rwwwwwwww'; {HELPERS}\
             f.textRange.size = 12; f.textRange.characters[4].size = 60; vc.log(all(f.lines)); vc.log(f.insertionPoints[12].lines.length);"
        ),
    );
    assert_eq!(out, [json!(["one"]), json!(0)]);
}

/// The example of the `InsertionPoints` help page puts a space between the characters.
#[test]
fn insertion_points_take_new_text_between_characters() {
    let (mut s, id) = doc_with("abcd");
    let before = undo_steps(&s);
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var r = f.textRange; vc.log(r.insertionPoints.length);\
             for (var i = 0; i < r.insertionPoints.length; i += 2) {{ var ip = r.insertionPoints[i]; ip.characters.add(' '); r = f.textRange; }}"
        ),
    );
    assert_eq!(out, [json!(5)]);
    assert_eq!(plain(&s, id), " a b c d ");
    assert_eq!(undo_steps(&s), before + 1);
}

#[test]
fn an_insertion_point_stays_after_the_text_inserted_at_it() {
    let (mut s, id) = doc_with("ad e\u{1F600}");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} vc.log([f.insertionPoints.length, f.words[1].insertionPoints.length, f.insertionPoints.typename]);\
             var p = f.insertionPoints[1]; p.characters.add('b'); p.characters.add('c');\
             vc.log([p.typename, p.parent.contents, p.story.typename, p.characters.length, p.textRanges.length]);\
             vc.log([all(p.words), all(p.lines), all(p.paragraphs)]);"
        ),
    );
    // Five characters have six points around them, and the two of the second word have three.
    assert_eq!(out[0], json!([6, 3, "InsertionPoints"]));
    assert_eq!(out[1], json!(["InsertionPoint", "abcd e\u{1F600}", "Story", 0, 0]));
    let line = ["abcd e\u{1F600}"];
    assert_eq!(out[2], json!([["abcd"], line, line]));
    assert_eq!(plain(&s, id), "abcd e\u{1F600}");
}

#[test]
fn text_ranges_hold_one_range_for_each_character() {
    let (mut s, id) = doc_with("a\u{1F600}b");
    let out = log(&mut s, &format!("{HELPERS} vc.log(all(f.textRanges)); vc.log(f.textRanges.typename); f.textRange.textRanges[2].size = 30;"));
    assert_eq!(out, [json!(["a", "\u{1F600}", "b"]), json!("TextRanges")]);
    let doc = &s.active().unwrap().doc;
    let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("not text") };
    let sizes: Vec<(&str, f64)> = t.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
    assert_eq!(sizes, [("a\u{1F600}", 12.0), ("b", 30.0)]);
}

#[test]
fn index_finds_an_item_by_its_number_alone() {
    let (mut s, _) = doc_with("ab cd\nef");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} vc.log([f.lines.index(1).contents, f.textRanges.index(1).contents, f.characters.index(0).contents,\
                 f.words.index(1).contents, f.paragraphs.index(1).contents, f.insertionPoints.index(8).typename]);\
             var names = ['lines', 'textRanges', 'insertionPoints', 'words'], m = [];\
             for (var i = 0; i < names.length; i++) {{ var c = f[names[i]];\
                 m.push([thrown(function () {{ c.index(9); }}), thrown(function () {{ c.index('ab'); }}), thrown(function () {{ c.index(true); }})]); }}\
             vc.log(m);"
        ),
    );
    assert_eq!(out[0], json!(["ef", "b", "a", "cd", "ef", "InsertionPoint"]));
    assert_eq!(out[1], json!(vec![["Not found", "Not found", "give an index"]; 4]));
}

#[test]
fn remove_all_deletes_the_items_in_one_edit() {
    let cases = [
        ("one\ntwo\u{2028}three", "f.paragraphs[1].lines.removeAll();", "one\n"),
        // The whole line goes with its break, so the text around it keeps its own.
        ("one\ntwo\nsix", "f.words[1].lines.removeAll();", "one\nsix"),
        ("one two\nsix", "f.lines.removeAll();", ""),
        ("one two\nsix", "f.words[0].textRanges.removeAll();", " two\nsix"),
        ("one two\nsix", "f.words[1].characters.removeAll();", "one \nsix"),
        ("one two\nsix", "f.words[1].paragraphs.removeAll();", "six"),
        ("one two\nsix", "f.insertionPoints[0].characters.removeAll();", "one two\nsix"),
    ];
    for (text, source, want) in cases {
        let (mut s, id) = doc_with(text);
        run(&mut s, &format!("{HELPERS} {source}")).unwrap();
        assert_eq!(plain(&s, id), want, "{source}");
    }
    // A line in the middle of a paragraph leaves the paragraph's break where it is.
    let mut s = new_doc();
    let id = area(&mut s, 10.0, 28.0, 200.0, "one two\nsix");
    run(&mut s, &format!("{HELPERS} f.words[1].lines.removeAll();")).unwrap();
    assert_eq!(plain(&s, id), "one \nsix");
}

#[test]
fn a_locked_frame_keeps_its_lines() {
    let (mut s, id) = doc_with("one\ntwo");
    let out = log(&mut s, &format!("{HELPERS} f.locked = true; vc.log(all(f.lines)); vc.log(thrown(function () {{ f.lines.removeAll(); }}));"));
    assert_eq!(out[0], json!(["one", "two"]));
    assert!(out[1].as_str().is_some_and(|m| m.contains("Cannot edit")), "{out:?}");
    assert_eq!(plain(&s, id), "one\ntwo");
}

/// Reading every line lays the text out as often as reading their number does, also after an edit
/// that leaves the frame as it is.
#[test]
fn reading_each_line_does_not_lay_the_text_out_again() {
    let _steady = steady_fonts(FontDb::global());
    let (mut s, _) = doc_with(&vec!["ab"; 40].join("\n"));
    let mut layouts = |source: &str| {
        let before = layouts_on_this_thread();
        let out = log(&mut s, &format!("{HELPERS} {source}"));
        (layouts_on_this_thread() - before, out)
    };
    let (none, _) = layouts("vc.log(f.contents.length);");
    let (once, out) = layouts("vc.log(f.lines.length);");
    assert_eq!((once - none, out), (1, vec![json!(40)]));
    let (each, out) = layouts("var n = 0; for (var i = 0; i < f.lines.length; i++) n += f.lines[i].length; vc.log(n);");
    assert_eq!((each - none, out), (1, vec![json!(80)]));
    let shape = "vc.run('shape.rectangle', {x: 1, y: 1, width: 5, height: 5});";
    let (drawn, _) = layouts(shape);
    let (between, out) = layouts(&format!("var n = f.lines.length; {shape} vc.log(n + f.lines.length);"));
    assert_eq!((between - drawn, out), (1, vec![json!(80)]));
}

/// Laying the text out counts toward the data a run passes, as reading the text does.
#[test]
fn laying_out_lines_counts_toward_the_data_a_run_passes() {
    let (mut s, _) = doc_with(&"ab ".repeat(700));
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 17)));
    let read = run(&mut s, "app.activeDocument.textFrames[0].words.length;");
    let laid_out = run(&mut s, "app.activeDocument.textFrames[0].lines.length;");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    read.unwrap();
    let e = laid_out.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// With no room to keep two frames' lines, each is laid out again and reads the same.
#[test]
fn lines_given_up_under_the_budget_read_the_same() {
    let _steady = steady_fonts(FontDb::global());
    let (mut s, _) = doc_with("one\ntwo");
    s.execute("text.create", &json!({"x": 20, "y": 200, "text": "six", "size": 12})).unwrap();
    let source = format!("{HELPERS} var g = app.activeDocument.textFrames[1]; for (var i = 0; i < 2; i++) vc.log([all(f.lines), all(g.lines)]);");
    let mut read = |budget: Option<usize>| {
        crate::script::TEST_INDEX_BUDGET.with(|b| b.set(budget));
        let before = layouts_on_this_thread();
        let out = run(&mut s, &source);
        crate::script::TEST_INDEX_BUDGET.with(|b| b.set(None));
        (layouts_on_this_thread() - before, out.unwrap()["log"].clone())
    };
    let (room, kept) = read(None);
    let (tight, again) = read(Some(1));
    let both = json!([["six"], ["one", "two"]]);
    assert_eq!(kept, json!([both, both]));
    assert_eq!(again, kept);
    // Four texts are read in turn, and only the first two are laid out when both are kept.
    assert_eq!(tight - room, 2);
}

#[test]
fn a_story_lists_the_lines_of_all_its_frames() {
    let (mut s, a, b) = threaded("one two six\nten");
    assert_eq!((plain(&s, a), plain(&s, b)), ("one ".into(), "two six\nten".into()));
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story, t = st.textFrames; vc.log(all(st.lines)); vc.log([all(t[0].lines), all(t[1].lines)]);\
             vc.log([st.lines[1].start, st.lines[3].start, st.lines.typename, st.lines[0].typename, st.lines.parent.length]);\
             vc.log([all(st.textRange.lines), all(st.words[2].lines), all(st.paragraphs[0].lines)]);"
        ),
    );
    let lines = json!(["one ", "two ", "six", "ten"]);
    assert_eq!(out[0], lines);
    assert_eq!(out[1], json!([["one "], ["two ", "six", "ten"]]));
    assert_eq!(out[2], json!([4, 12, "Lines", "TextRange", 15]));
    assert_eq!(out[3], json!([lines, ["six"], ["one ", "two ", "six"]]));
}

/// A frame that ends at a paragraph break adds no empty line to its story or to its own lines.
#[test]
fn a_frame_that_ends_at_a_break_adds_no_line() {
    let (mut s, a, _) = threaded("one\ntwo\n");
    assert_eq!(plain(&s, a), "one\n");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story; vc.log([all(st.lines), all(st.textFrames[0].lines)]);\
             vc.log(st.insertionPoints[4].lines[0].contents); vc.log(st.insertionPoints[8].lines[0].start);"
        ),
    );
    assert_eq!(out, [json!([["one", "two"], ["one"]]), json!("two"), json!(8)]);
}

#[test]
fn a_storys_insertion_points_and_text_ranges_cross_its_frames() {
    let (mut s, a, b) = threaded("one two six\nten");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story, p = st.insertionPoints[4];\
             vc.log([st.insertionPoints.length, st.textRanges.length, st.words[1].insertionPoints.length, st.textRange.textRanges.length]);\
             vc.log([p.typename, p.parent.contents === st.textRange.contents, p.story.length, p.characters.length, p.textRanges.length]);\
             vc.log([all(p.words), all(p.lines), p.paragraphs.length, st.insertionPoints.typename, st.textRanges.typename]);\
             vc.log([st.lines.index(2).contents, st.words.index(0).contents, thrown(function () {{ st.lines.index('one'); }})]);\
             st.textRanges[4].contents = 'T';"
        ),
    );
    assert_eq!(out[0], json!([16, 15, 4, 15]));
    assert_eq!(out[1], json!(["InsertionPoint", true, 15, 0, 0]));
    assert_eq!(out[2], json!([["two"], ["two "], 1, "InsertionPoints", "TextRanges"]));
    assert_eq!(out[3], json!(["six", "one", "Not found"]));
    assert_eq!(plain(&s, a) + &plain(&s, b), "one Two six\nten");
}

#[test]
fn a_storys_remove_all_edits_every_frame_in_one_undo_step() {
    let (mut s, a, b) = threaded("one two six\nten");
    let before = undo_steps(&s);
    run(&mut s, &format!("{HELPERS} f.story.words[2].lines.removeAll();")).unwrap();
    assert_eq!(plain(&s, a) + &plain(&s, b), "one two \nten");
    run(&mut s, &format!("{HELPERS} f.story.lines.removeAll();")).unwrap();
    assert_eq!(plain(&s, a) + &plain(&s, b), "");
    assert_eq!(undo_steps(&s), before + 2);
}

/// An edit of a story's text that reaches a hidden or locked frame changes nothing; one that stays
/// in the other frame goes through.
#[test]
fn a_story_edit_that_reaches_a_protected_frame_is_refused() {
    for protect in ["st.textFrames[1].locked = true;", "st.textFrames[1].hidden = true;"] {
        for edit in ["st.lines.removeAll()", "st.textRange.textRanges.removeAll()", "st.textRange.remove()", "st.words[1].contents = 'x'"] {
            let (mut s, a, b) = threaded("one two six\nten");
            let out = log(&mut s, &format!("{HELPERS} var st = f.story; {protect} vc.log(thrown(function () {{ {edit}; }}));"));
            assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{protect} {edit}: {out:?}");
            assert_eq!((plain(&s, a), plain(&s, b)), ("one ".into(), "two six\nten".into()), "{protect} {edit}");
        }
    }
    let (mut s, a, _) = threaded("one two six\nten");
    run(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[1].locked = true; st.words[0].contents = 'who';")).unwrap();
    assert_eq!(plain(&s, a), "who ");
}

/// Puts `ids` in one story as an opened file does, with the text each frame has.
fn thread_as_they_are(s: &mut Session, ids: &[NodeId]) {
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).text_threads = vec![ids.to_vec()];
}

/// A locked frame between two others that holds no text does not stop an edit of theirs.
#[test]
fn a_story_edit_passes_a_locked_frame_that_holds_no_text() {
    let mut s = new_doc();
    let ids = [("one ", 10.0), ("", 150.0), ("two", 300.0)].map(|(text, x)| area(&mut s, x, 28.0, 18.0, text));
    run(&mut s, "app.activeDocument.textFrames[1].locked = true;").unwrap();
    assert!(s.active().unwrap().doc.node(ids[1]).unwrap().locked);
    thread_as_they_are(&mut s, &ids);
    run(&mut s, &format!("{HELPERS} f.story.lines.removeAll();")).unwrap();
    assert_eq!(ids.map(|id| plain(&s, id)), ["", "", ""]);
}

/// Text that does not fit a frame before the story's last one is in no line.
#[test]
fn a_storys_lines_leave_out_text_that_does_not_fit_its_frame() {
    let mut s = new_doc();
    let ids = [("one\ntwo six ", 10.0), ("ten", 150.0)].map(|(text, x)| area(&mut s, x, 28.0, 18.0, text));
    thread_as_they_are(&mut s, &ids);
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story; vc.log(all(st.lines));\
             vc.log([st.words[0].lines.length, st.words[1].lines.length, st.insertionPoints[4].lines.length, st.words[3].lines.length]);\
             st.words[0].lines.removeAll();"
        ),
    );
    assert_eq!(out, [json!(["one", "ten"]), json!([1, 0, 0, 1])]);
    assert_eq!(ids.map(|id| plain(&s, id)).concat(), "two six ten");
}

/// A frame that starts with a break has an empty first line, which the frame before it does not
/// take.
#[test]
fn a_storys_lines_keep_the_empty_line_a_frame_starts_with() {
    let mut s = new_doc();
    let ids = [("one", 10.0), ("\ntwo", 150.0)].map(|(text, x)| area(&mut s, x, 28.0, 200.0, text));
    thread_as_they_are(&mut s, &ids);
    let out = log(&mut s, &format!("{HELPERS} var st = f.story; vc.log([all(st.lines), all(st.textFrames[0].lines), all(st.textFrames[1].lines)]);"));
    assert_eq!(out, [json!([["one", "", "two"], ["one"], ["", "two"]])]);
}

#[test]
fn a_list_of_text_that_changed_outside_the_model_is_stale() {
    let (mut s, id) = doc_with("abc");
    for list in ["lines", "insertionPoints", "textRanges"] {
        for read in ["c.length", "c[0]", "c.typename", "c.index(0)", "item.typename"] {
            let source = format!(
                "{HELPERS} var c = f.{list}, item = c[0]; vc.run('text.editRange', {{id: {}, start: 0, end: 0, insert: 'z'}}); {read};",
                id.0
            );
            let e = failure(&mut s, &source);
            assert!(e.contains("Stale text range"), "{list} {read}: {e}");
        }
    }
}
