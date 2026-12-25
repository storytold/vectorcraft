//! The `lines`, `insertionPoints` and `textRanges` of text frames, text ranges and stories in the
//! script object model.

use serde_json::{Value, json};
use vectorcraft_doc::text::{NumberStyle, ParaList};
use vectorcraft_doc::{Justify, RubySpan, TextObject};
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
fn a_paragraph_style_applies_to_the_paragraphs_of_lines() {
    let mut s = new_doc();
    area(&mut s, 10.0, 28.0, 200.0, "one\ntwo six\nten");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var p = app.activeDocument.paragraphStyles.add('P'); p.paragraphAttributes.justification = Justification.CENTER;\
             p.applyTo(f.words[2].lines); var m = []; for (var i = 0; i < 3; i++) m.push(f.paragraphs[i].justification); vc.log(m);"
        ),
    );
    assert_eq!(out, [json!(["Justification.LEFT", "Justification.CENTER", "Justification.LEFT"])]);
    // An empty line that comes last is in the list, and so is its paragraph.
    let (mut s, id) = doc_with("one\n\n");
    let source = "var p = app.activeDocument.paragraphStyles.add('P'); p.paragraphAttributes.justification = Justification.CENTER;";
    let out = log(&mut s, &format!("{HELPERS} {source} vc.log(all(f.lines)); p.applyTo(f.lines);"));
    assert_eq!(out, [json!(["one", ""])]);
    let NodeKind::Text(t) = &s.active().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
    let centered: Vec<bool> = (0..t.paragraph_count()).map(|i| t.para_at(i).justify == Justify::Center).collect();
    assert_eq!(centered, [true, true, false]);
}

#[test]
fn a_style_is_not_applied_to_the_lines_of_a_locked_frame() {
    let (mut s, id) = doc_with("one\ntwo");
    let out = log(&mut s, &format!("{HELPERS} {BIG} f.locked = true; vc.log(thrown(function () {{ big.applyTo(f.lines); }}));"));
    assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{out:?}");
    assert_eq!(sized(&s, id), ("one\ntwo".into(), String::new()));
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

/// The words go and the white space around them stays, in one undo step. A list with no words
/// changes nothing.
#[test]
fn removing_all_words_keeps_the_white_space() {
    let cases = [
        ("one two\nsix", "f.words.removeAll();", " \n", 1),
        ("one\ttwo\u{2028}six", "f.textRange.words.removeAll();", "\t\u{2028}", 1),
        ("  one  two  ", "f.words.removeAll();", "      ", 1),
        ("one two six", "f.words[1].words.removeAll();", "one  six", 1),
        ("one two\nsix", "f.paragraphs[0].words.removeAll();", " \nsix", 1),
        ("a\u{1F600} b c", "f.words[0].words.removeAll();", " b c", 1),
        // A word is deleted whole when the range has some of it, and when an empty range is in it.
        ("one two six", "var r = f.textRange; r.length = 5; r.words.removeAll();", "  six", 1),
        ("one two", "f.insertionPoints[1].words.removeAll();", " two", 1),
        ("one two", "f.characters[3].words.removeAll();", "one two", 0),
        ("  \n ", "f.words.removeAll();", "  \n ", 0),
    ];
    for (text, source, want, steps) in cases {
        let (mut s, id) = doc_with(text);
        let before = undo_steps(&s);
        run(&mut s, &format!("{HELPERS} {source}")).unwrap();
        assert_eq!((plain(&s, id).as_str(), undo_steps(&s) - before), (want, steps), "{text:?} {source}");
    }
}

/// Changes the type object `id` with `f`, outside the undo history.
fn change_type(s: &mut Session, id: NodeId, f: impl FnOnce(&mut TextObject)) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    f(t);
}

fn type_object(s: &Session, id: NodeId) -> TextObject {
    let NodeKind::Text(t) = &s.active().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
    (**t).clone()
}

#[test]
fn removing_all_words_keeps_the_attributes_of_the_white_space() {
    let (mut s, id) = doc_with("one two six");
    run(&mut s, &format!("{HELPERS} f.characters[3].size = 30; f.words.removeAll();")).unwrap();
    let runs: Vec<(String, f64)> = type_object(&s, id).runs.into_iter().map(|r| (r.text, r.style.size)).collect();
    assert_eq!(runs, [(" ".into(), 30.0), (" ".into(), 12.0)]);

    // Each paragraph keeps its own attributes, and the number its list gives it.
    let numbered = Some(ParaList { number: Some(NumberStyle::Arabic), start: Some(3), ..ParaList::default() });
    for alike in [false, true] {
        let (mut s, id) = doc_with("one two\nsix\nten");
        change_type(&mut s, id, |t| {
            t.para.list = numbered;
            if !alike {
                let mut paras = vec![t.para.clone(); 3];
                (paras[1].list, paras[1].justify) = (None, Justify::Center);
                (paras[2].list, paras[2].justify) = (None, Justify::Right);
                t.set_paragraph_styles(paras);
            }
        });
        let before = type_object(&s, id).paragraph_styles();
        assert_eq!((before.len(), before[2].list == numbered), (3, alike));
        run(&mut s, &format!("{HELPERS} f.words.removeAll();")).unwrap();
        let after = type_object(&s, id);
        assert_eq!((after.plain_text().as_str(), after.paragraph_styles()), (" \n\n", before), "alike: {alike}");
    }
}

/// Ruby stays over the words that are left, and goes with the last word it is over.
#[test]
fn removing_all_words_moves_the_ruby_of_the_words_that_stay() {
    let (mut s, id) = doc_with("one two six ten");
    change_type(&mut s, id, |t| t.ruby = vec![RubySpan::new(0, 3, "a"), RubySpan::new(4, 11, "b"), RubySpan::new(12, 15, "c")]);
    let ruby = |s: &Session| type_object(s, id).ruby.into_iter().map(|r| (r.start, r.end, r.text)).collect::<Vec<_>>();
    run(&mut s, &format!("{HELPERS} var r = f.textRange; r.length = 7; r.words.removeAll();")).unwrap();
    assert_eq!(plain(&s, id), "  six ten");
    assert_eq!(ruby(&s), [(1, 5, "b".into()), (6, 9, "c".into())]);
    run(&mut s, &format!("{HELPERS} f.words.removeAll();")).unwrap();
    assert_eq!((plain(&s, id), ruby(&s)), ("   ".into(), vec![]));
}

/// A range made before is empty where its word was, and one of the white space still holds it. A
/// change made outside the model then makes them stale.
#[test]
fn ranges_keep_their_place_when_all_words_are_removed() {
    let (mut s, id) = doc_with("one two six");
    let ranges = "var two = f.words[1], gap = f.characters[7], six = f.words[2], whole = f.textRange, list = f.words;";
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} {ranges} list.removeAll();\
             vc.log([two.start, two.length, gap.start, gap.contents, six.start, six.length, whole.length, list.length]);\
             two.contents = 'new'; vc.log([whole.contents, two.contents, six.start]);"
        ),
    );
    assert_eq!(out, [json!([1, 0, 1, " ", 2, 0, 2, 0]), json!([" new ", "new", 5])]);
    assert_eq!(plain(&s, id), " new ");
    let (mut s, id) = doc_with("one two six");
    let outside = format!("vc.run('text.editRange', {{id: {}, start: 0, end: 0, insert: 'z'}});", id.0);
    let e = failure(&mut s, &format!("{HELPERS} {ranges} list.removeAll(); {outside} gap.contents;"));
    assert!(e.contains("Stale text range"), "{e}");
}

#[test]
fn a_protected_frame_keeps_its_words() {
    for protect in ["f.locked = true;", "f.hidden = true;"] {
        let (mut s, id) = doc_with("one two");
        run(&mut s, &format!("{HELPERS} {protect}")).unwrap();
        let before = undo_steps(&s);
        let e = failure(&mut s, &format!("{HELPERS} f.words.removeAll();"));
        assert!(e.contains("Cannot edit TextFrame"), "{protect}: {e}");
        assert_eq!((plain(&s, id).as_str(), undo_steps(&s)), ("one two", before), "{protect}");
    }
}

/// How often the run of `source` ran `text.editRange`.
fn text_edits(s: &mut Session, source: &str) -> u64 {
    let r = run(s, source).unwrap();
    let rows = r["slowestCommands"].as_array().unwrap();
    rows.iter().filter(|c| c["id"] == "text.editRange").map(|c| c["calls"].as_u64().unwrap()).sum()
}

/// A frame is edited once and a story of two frames twice, for a few words and for many.
#[test]
fn removing_all_words_edits_each_frame_once() {
    for words in [3, 300] {
        let text = vec!["one"; words].join(" ");
        let gaps = " ".repeat(words - 1);
        let (mut s, id) = doc_with(&text);
        assert_eq!(text_edits(&mut s, &format!("{HELPERS} f.words.removeAll();")), 1, "{words} words");
        assert_eq!(plain(&s, id), gaps);
        let (mut s, a, b) = threaded(&text);
        assert!(!plain(&s, a).trim().is_empty() && !plain(&s, b).trim().is_empty(), "both frames hold words");
        assert_eq!(text_edits(&mut s, &format!("{HELPERS} f.story.words.removeAll();")), 2, "{words} words");
        assert_eq!(plain(&s, a) + &plain(&s, b), gaps);
    }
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

/// Renaming one frame of a story leaves the other as it is, so only the renamed one is laid out
/// again for the story's lines.
#[test]
fn a_change_of_one_frame_lays_out_that_frame_of_the_story_alone() {
    let _steady = steady_fonts(FontDb::global());
    let (mut s, _, _) = threaded("one two six\nten");
    let mut layouts = |name: &str, again: &str| {
        let before = layouts_on_this_thread();
        let source = format!("{HELPERS} var st = f.story, n = st.lines.length; st.textFrames[1].name = '{name}'; {again} vc.log(n);");
        let out = log(&mut s, &source);
        (layouts_on_this_thread() - before, out)
    };
    layouts("first", "");
    let (renamed, out) = layouts("second", "");
    assert_eq!(out, [json!(4)]);
    let (read_again, out) = layouts("third", "n += st.lines.length;");
    assert_eq!((read_again - renamed, out), (1, vec![json!(8)]));
}

/// A composite font defined in another document changes the fonts of the whole app, and leaves the
/// frame's own document as it is.
#[test]
fn lines_are_laid_out_again_after_the_fonts_change() {
    let _steady = steady_fonts(FontDb::global());
    let layouts = |font: &str, again: &str| {
        let (mut s, _) = doc_with("one\ntwo");
        let before = layouts_on_this_thread();
        let source = format!(
            "{HELPERS} var n = f.lines.length; app.documents.add();\
             vc.run('type.compositeFonts.set', {{fonts: [{{name: '{font}', parts: {{kanji: {{font: 'Source Sans 3'}}}}}}]}}); {again} vc.log(n);"
        );
        let out = log(&mut s, &source);
        (layouts_on_this_thread() - before, out)
    };
    // Each font has a name of its own, so that defining it changes the fonts.
    let (read_once, out) = layouts("CF Script Lines A", "");
    assert_eq!(out, [json!(2)]);
    let (read_again, out) = layouts("CF Script Lines B", "n += f.lines.length;");
    assert_eq!((read_again - read_once, out), (1, vec![json!(4)]));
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

/// The example of the `InsertionPoints` help page, on a story of two frames.
#[test]
fn a_storys_insertion_points_take_new_text() {
    let (mut s, a, b) = threaded("one two");
    let before = undo_steps(&s);
    run(
        &mut s,
        &format!(
            "{HELPERS} var r = f.story.textRange;\
             for (var i = 0; i < r.insertionPoints.length; i += 2) {{ var ip = r.insertionPoints[i]; ip.characters.add(' '); r = f.story.textRange; }}"
        ),
    )
    .unwrap();
    assert_eq!(plain(&s, a) + &plain(&s, b), " o n e   t w o ");
    assert_eq!(undo_steps(&s), before + 1);
    // The point between the two frames stays after the text inserted at it.
    let (mut s, a, b) = threaded("one two");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var p = f.story.insertionPoints[4]; p.characters.add('x'); p.characters.add('y ');\
             vc.log([p.parent.contents, all(p.words)]);"
        ),
    );
    assert_eq!(out, [json!(["one xy two", ["two"]])]);
    assert_eq!(plain(&s, a) + &plain(&s, b), "one xy two");
}

#[test]
fn a_storys_collections_add_characters_words_and_paragraphs() {
    let cases = [
        ("st.words.add('x')", "one two six\nten x", "x"),
        ("st.words.addBefore('x')", "x one two six\nten", "x"),
        ("st.words[0].words.add('x')", "one x two six\nten", "x"),
        ("st.words.add('x', st.words[2], ElementPlacement.PLACEBEFORE)", "one two x six\nten", "x"),
        // A frame of the story, and text of it, are found where they are in the story.
        ("st.words.add('x', st.textFrames[1], ElementPlacement.PLACEATBEGINNING)", "one x two six\nten", "x"),
        ("st.words.add('x', st.textFrames[1].words[0])", "one two x six\nten", "x"),
        ("st.characters.add(7)", "one two six\nten7", "7"),
        ("st.characters.addBefore('')", "one two six\nten", ""),
        ("st.paragraphs.add('end')", "one two six\nten\nend", "end"),
        ("st.paragraphs[0].paragraphs.add('mid')", "one two six\nmid\nten", "mid"),
        ("st.paragraphs.addBefore('top')", "top\none two six\nten", "top"),
        // The break after "six" ends the paragraph added there.
        ("st.paragraphs.add('mid', st.words[2])", "one two six\nmid\nten", "mid"),
    ];
    for (call, after, added) in cases {
        let (mut s, a, b) = threaded("one two six\nten");
        let out = log(&mut s, &format!("{HELPERS} var st = f.story, n = {call}; vc.log([n.typename, n.contents, n.length]);"));
        assert_eq!(out, [json!(["TextRange", added, added.len()])], "{call}");
        assert_eq!(plain(&s, a) + &plain(&s, b), after, "{call}");
    }
}

/// A locked first frame that ends at a paragraph break does not take the text added after it; one
/// that ends inside a paragraph does.
#[test]
fn text_added_after_a_break_that_ends_a_frame_goes_into_the_next_frame() {
    let (mut s, a, b) = threaded("one\ntwo");
    let source = "var st = f.story; st.textFrames[0].locked = true;";
    let out = log(&mut s, &format!("{HELPERS} {source} vc.log(st.paragraphs[0].paragraphs.add('mid').contents);"));
    assert_eq!(out, [json!("mid")]);
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "mid\ntwo".into()));
    let (mut s, a, b) = threaded("one two");
    let out = log(&mut s, &format!("{HELPERS} {source} vc.log(thrown(function () {{ st.words[1].characters.addBefore('x'); }}));"));
    assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{out:?}");
    assert_eq!((plain(&s, a), plain(&s, b)), ("one ".into(), "two".into()));
}

/// New text after a break that ends the story's text goes past a full locked frame into the empty
/// one that follows, in the type of the text before it. A locked frame with room for it, or one it
/// would flow into, does not take it.
#[test]
fn text_added_after_a_break_that_ends_the_story_goes_past_a_full_locked_frame() {
    let add = "st.insertionPoints[st.length].characters.add('x').contents";
    let (mut s, a, b) = threaded("one\n");
    s.execute("text.setRangeStyle", &json!({"id": a.0, "size": 10})).unwrap();
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), String::new()));
    let out = log(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[0].locked = true; vc.log({add});"));
    assert_eq!(out, [json!("x")]);
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "x".into()));
    match &s.active().unwrap().doc.node(b).unwrap().kind {
        NodeKind::Text(t) => assert_eq!(t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>(), [10.0]),
        _ => panic!("not text"),
    }

    let (mut s, a, b) = threaded("one\n");
    let out = log(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[1].locked = true; vc.log({add});"));
    assert_eq!(out, [json!("x")]);
    assert_eq!(plain(&s, a) + &plain(&s, b), "one\nx");

    // The height of the first frame, and the frames of three that are locked.
    for (height, locked) in [(200.0, "[0]"), (18.0, "[0, 1]")] {
        let mut s = new_doc();
        let ids = [("one\n", 10.0, height), ("", 150.0, 200.0), ("", 300.0, 200.0)].map(|(text, x, height)| area(&mut s, x, 28.0, height, text));
        s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        let lock = format!("{locked}.forEach(function (i) {{ st.textFrames[i].locked = true; }});");
        let out = log(&mut s, &format!("{HELPERS} var st = f.story; {lock} vc.log(thrown(function () {{ {add}; }}));"));
        assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{height} {locked}: {out:?}");
        assert_eq!(ids.map(|id| plain(&s, id)), ["one\n", "", ""], "{height} {locked}");
    }

    // The new paragraph is measured in the style of the empty frame, which it takes, and not with
    // the space before the locked frame's own empty last paragraph.
    let mut s = new_doc();
    let ids = [("one\n", 10.0), ("", 150.0)].map(|(text, x)| area(&mut s, x, 28.0, 40.0, text));
    s.execute("text.setFormat", &json!({"ids": [ids[0].0], "start": 4, "end": 4, "spaceBefore": 100})).unwrap();
    s.execute("object.lock", &json!({"ids": [ids[0].0]})).unwrap();
    thread_as_they_are(&mut s, &ids);
    let out = log(&mut s, &format!("{HELPERS} var st = f.story; vc.log(thrown(function () {{ {add}; }}));"));
    assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{out:?}");
    assert_eq!(ids.map(|id| plain(&s, id)), ["one\n", ""]);
}

/// A paragraph added before one that starts a frame takes the type of the text before it, and the
/// number a list starts at stays with its paragraph, as within one frame.
#[test]
fn a_paragraph_added_between_frames_is_styled_as_within_one_frame() {
    let styled = |s: &mut Session, id: NodeId, from: usize| {
        let len = plain(s, id).len();
        s.execute("text.setFormat", &json!({"ids": [id.0], "start": from, "end": len, "number": "arabic", "startNumber": 5})).unwrap();
    };
    let numbers = |t: &TextObject| (0..t.paragraph_count()).map(|i| t.para_at(i).list.map(|l| l.start)).collect::<Vec<_>>();
    let sizes = |t: &TextObject| t.runs.iter().map(|r| (r.text.clone(), r.style.size)).collect::<Vec<_>>();
    let text = |s: &Session, id: NodeId| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    let add = format!("{HELPERS} f.story.paragraphs[0].paragraphs.add('mid');");

    let (mut s, a, b) = threaded("one\ntwo");
    s.execute("text.setRangeStyle", &json!({"id": a.0, "size": 10})).unwrap();
    styled(&mut s, b, 0);
    run(&mut s, &add).unwrap();
    let t = text(&s, b);
    assert_eq!(sizes(&t), [("mid\n".to_string(), 10.0), ("two".to_string(), 12.0)]);
    assert_eq!(numbers(&t), [Some(None), Some(Some(5))]);

    let (mut s, id) = doc_with("one\ntwo");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 4, "size": 10})).unwrap();
    styled(&mut s, id, 4);
    run(&mut s, &add).unwrap();
    let t = text(&s, id);
    assert_eq!(sizes(&t), [("one\nmid\n".to_string(), 10.0), ("two".to_string(), 12.0)]);
    assert_eq!(numbers(&t), [None, Some(None), Some(Some(5))]);
}

/// A range read from a frame itself is stale after its story's text changes; one of the story is
/// not.
#[test]
fn a_storys_add_leaves_the_storys_ranges_and_not_its_frames_ranges() {
    let (mut s, a, b) = threaded("one two six\nten");
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story, kept = st.words[1], own = st.textFrames[1].words[0];\
             st.words.add('a', kept); st.words.add('b', kept); vc.log(kept.contents); vc.log(thrown(function () {{ own.contents; }}));"
        ),
    );
    // Text added at the end of a range joins it.
    assert_eq!(out, [json!("two a b"), json!("Stale text range")]);
    assert_eq!(plain(&s, a) + &plain(&s, b), "one two a b six\nten");
}

#[test]
fn a_storys_add_refuses_other_text_and_a_locked_frame() {
    let (mut s, a, b) = threaded("one two six\nten");
    area(&mut s, 300.0, 28.0, 200.0, "who");
    let before = undo_steps(&s);
    // The newest frame is the first of `textFrames`.
    let refused = [
        ("st.words.add('x', f)", "text of the same story"),
        ("st.words.add('x', f.words[0])", "text of the same story"),
        ("st.words.add('x', 5)", "relativeObject must be a TextRange or a TextFrame"),
        ("st.words.add('x', st.words[0], ElementPlacement.INSIDE)", "insertionLocation must be"),
        ("st.words.add(null)", "contents must be a string or a number"),
    ];
    for (call, want) in refused {
        let e = failure(&mut s, &format!("{HELPERS} var st = app.activeDocument.textFrames[1].story; {call};"));
        assert!(e.contains(want), "{call}: {e}");
    }
    assert_eq!(undo_steps(&s), before);
    let source = "var st = app.activeDocument.textFrames[1].story; st.textFrames[1].locked = true;";
    let out = log(&mut s, &format!("{HELPERS} {source} vc.log(thrown(function () {{ st.words.add('x'); }}));"));
    assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{out:?}");
    assert_eq!((plain(&s, a), plain(&s, b)), ("one ".into(), "two six\nten".into()));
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
        for edit in [
            "st.lines.removeAll()",
            "st.words.removeAll()",
            "st.textRange.textRanges.removeAll()",
            "st.textRange.remove()",
            "st.words[1].contents = 'x'",
            "st.words[1].changeCaseTo(CaseChangeType.UPPERCASE)",
            "st.words[1].move(st.words[0], ElementPlacement.PLACEBEFORE)",
            "st.words[0].duplicate(st.words[1], ElementPlacement.PLACEAFTER)",
        ] {
            let (mut s, a, b) = threaded("one two six\nten");
            let out = log(&mut s, &format!("{HELPERS} var st = f.story; {protect} vc.log(thrown(function () {{ {edit}; }}));"));
            assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{protect} {edit}: {out:?}");
            assert_eq!((plain(&s, a), plain(&s, b)), ("one ".into(), "two six\nten".into()), "{protect} {edit}");
        }
    }
    let (mut s, a, _) = threaded("one two six\nten");
    run(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[1].locked = true; st.words[0].contents = 'who';")).unwrap();
    assert_eq!(plain(&s, a), "who ");
    // The story flows through the locked frame again, as after typing in the first one.
    let (mut s, a, b) = threaded("one two six\nten");
    run(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[1].locked = true; st.words[0].contents = 'who ten';")).unwrap();
    assert_eq!((plain(&s, a), plain(&s, b)), ("who ".into(), "ten two six\nten".into()));
}

/// Two frames of one story whose first holds a short and a long word and whose second starts with a
/// short one: the long word flows out of the first when text as long as it goes in before it.
fn long_word_last() -> (Session, NodeId, NodeId) {
    let mut s = new_doc();
    let a = area(&mut s, 10.0, 69.0, 18.0, "abc abcabc abc end");
    let b = area(&mut s, 150.0, 200.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!((plain(&s, a), plain(&s, b)), ("abc abcabc ".into(), "abc end".into()));
    (s, a, b)
}

/// A move inside an editable frame goes through when the text put in moves the range's own text into
/// a locked frame before it is taken away, and the story's ranges keep their text.
#[test]
fn a_story_move_inside_one_frame_passes_the_locked_frame_after_it() {
    let (mut s, a, b) = long_word_last();
    let before = undo_steps(&s);
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story; st.textFrames[1].locked = true; var first = st.words[0], end = st.words[3];\
             var m = st.words[1].move(first, ElementPlacement.PLACEBEFORE);\
             vc.log([m.contents, m.start, first.contents, first.start, end.contents, end.start]);"
        ),
    );
    assert_eq!(out, [json!(["abcabc", 0, "abc", 6, "end", 15])]);
    assert_eq!(plain(&s, a) + &plain(&s, b), "abcabcabc  abc end");
    // The run's one step also holds the lock.
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((plain(&s, a), plain(&s, b)), ("abc abcabc ".into(), "abc end".into()));
}

/// `changeCaseTo`, `duplicate` and `move` of a story's range change nothing when a hidden or locked
/// frame holds some of the text or would take the text in, and the ranges made before still read.
#[test]
fn a_story_ranges_copies_and_case_changes_refuse_a_protected_frame() {
    for protect in ["locked", "hidden"] {
        for edit in [
            "st.words[2].changeCaseTo(CaseChangeType.UPPERCASE)",
            "st.textRange.changeCaseTo(CaseChangeType.UPPERCASE)",
            "st.words[0].duplicate(st.words[3])",
            "st.words[0].move(st.words[3])",
            "st.words[2].move(first, ElementPlacement.PLACEBEFORE)",
        ] {
            let (mut s, a, b) = long_word_last();
            let out = log(
                &mut s,
                &format!(
                    "{HELPERS} var st = f.story, first = st.words[0], end = st.words[3]; st.textFrames[1].{protect} = true;\
                     vc.log(thrown(function () {{ {edit}; }})); vc.log([first.contents, end.contents]);"
                ),
            );
            assert!(out[0].as_str().is_some_and(|m| m.contains(&format!("Cannot edit TextFrame {}", b.0))), "{protect} {edit}: {out:?}");
            assert_eq!(out[1], json!(["abc", "end"]), "{protect} {edit}");
            assert_eq!((plain(&s, a), plain(&s, b)), ("abc abcabc ".into(), "abc end".into()), "{protect} {edit}");
        }
    }
}

/// Text put before a paragraph that starts a frame goes into that frame and not the one that ends
/// at the paragraph break before it, so a lock on the second refuses it and a lock on the first
/// does not.
#[test]
fn a_copy_before_a_paragraph_that_starts_a_frame_goes_into_that_frame() {
    for (locked, refused) in [(1, true), (0, false)] {
        let (mut s, a, b) = threaded("one\ntwo");
        assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "two".into()));
        area(&mut s, 300.0, 200.0, 200.0, "six");
        let out = log(
            &mut s,
            &format!(
                "{HELPERS} {STORY_BEHIND} st.textFrames[{locked}].locked = true;\
                 vc.log(thrown(function () {{ f.words[0].duplicate(st.paragraphs[1], ElementPlacement.PLACEBEFORE); }}));"
            ),
        );
        if refused {
            assert!(out[0].as_str().is_some_and(|m| m.contains(&format!("Cannot edit TextFrame {}", b.0))), "{out:?}");
        } else {
            assert_eq!(out[0], Value::Null);
        }
        let text = if refused { "two" } else { "sixtwo" };
        assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), text.into()), "{locked}");
    }
}

/// After [`HELPERS`], with `f` a frame in front of the frames of a story: that story.
const STORY_BEHIND: &str = "var st = app.activeDocument.textFrames[1].story;";

/// A copy or a move to the end of a story that ends at a paragraph break goes past a full locked
/// frame into the empty one that follows, as text added there does. A locked frame with room for
/// it, or one after the break that is locked too, does not take it.
#[test]
fn text_put_after_a_break_that_ends_the_story_goes_past_a_full_locked_frame() {
    for call in ["duplicate", "move"] {
        for (height, locked, refused) in [(18.0, "[0]", false), (200.0, "[0]", true), (18.0, "[0, 1]", true)] {
            let mut s = new_doc();
            let ids = [("one\n", 10.0, height), ("", 150.0, 200.0)].map(|(text, x, height)| area(&mut s, x, 28.0, height, text));
            s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
            s.execute("text.thread.create", &json!({})).unwrap();
            let from = area(&mut s, 300.0, 200.0, 200.0, "x y");
            let out = log(
                &mut s,
                &format!(
                    "{HELPERS} {STORY_BEHIND} {locked}.forEach(function (i) {{ st.textFrames[i].locked = true; }});\
                     vc.log(thrown(function () {{ var r = f.words[0].{call}(st.textRange, ElementPlacement.PLACEATEND);\
                     vc.log([r.contents, r.start]); }}));"
                ),
            );
            let case = format!("{call} {height} {locked}: {out:?}");
            let (texts, left) = if refused {
                assert!(out[0].as_str().is_some_and(|m| m.contains(&format!("Cannot edit TextFrame {}", ids[0].0))), "{case}");
                (["one\n", ""], "x y")
            } else {
                assert_eq!(out, [json!(["x", 4]), Value::Null], "{case}");
                (["one\n", "x"], if call == "move" { " y" } else { "x y" })
            };
            assert_eq!(ids.map(|id| plain(&s, id)), texts, "{case}");
            assert_eq!(plain(&s, from), left, "{case}");
        }
    }
}

/// `duplicate` only reads the text it copies, so a hidden or locked frame that holds the text does
/// not refuse it, and `move`, which takes the text out, is refused.
#[test]
fn a_copy_of_text_in_a_protected_frame_leaves_the_frame_as_it_is() {
    for protect in ["locked", "hidden"] {
        for (source, holds, text) in [("st.words[0]", 0, "one"), ("st.textFrames[0].words[0]", 0, "one"), ("st.textRange", 1, "one two")] {
            for (call, refused) in [("duplicate", false), ("move", true)] {
                let (mut s, a, b) = threaded("one two");
                let to = area(&mut s, 300.0, 200.0, 200.0, "six");
                let before = [a, b].map(|id| plain(&s, id));
                let out = log(
                    &mut s,
                    &format!(
                        "{HELPERS} {STORY_BEHIND} st.textFrames[{holds}].{protect} = true; vc.log(thrown(function () {{ {source}.{call}(f); }}));"
                    ),
                );
                let case = format!("{protect} {source} {call}: {out:?}");
                if refused {
                    let want = format!("Cannot edit TextFrame {}", [a, b][holds].0);
                    assert!(out[0].as_str().is_some_and(|m| m.contains(&want)), "{case}");
                } else {
                    assert_eq!(out[0], Value::Null, "{case}");
                }
                assert_eq!([a, b].map(|id| plain(&s, id)), before, "{case}");
                assert_eq!(plain(&s, to), if refused { "six".to_owned() } else { format!("six{text}") }, "{case}");
            }
        }
    }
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

/// `add`, `duplicate` and `move` put text at an insertion point, of a frame and of a story, for
/// every location. Text inserted at the point before then is before it.
#[test]
fn text_goes_to_an_insertion_point_as_the_relative_object() {
    let place = ["", ", ElementPlacement.PLACEBEFORE", ", ElementPlacement.PLACEAFTER"];
    // The frame's point 4 and the story's point 4 are both before "two".
    for (point, list) in
        [("f.insertionPoints[4]", "f.words"), ("f.story.insertionPoints[4]", "f.story.words"), ("f.insertionPoints[4]", "f.story.words")]
    {
        for at in place {
            let cases = [
                (format!("{list}.add('x', p{at})"), "one x two"),
                (format!("p.characters.add('x '); {list}[0].duplicate(p{at})"), "one x onetwo"),
                (format!("{list}[0].move(p{at})"), " onetwo"),
            ];
            for (source, want) in cases {
                let (mut s, id) = doc_with("one two");
                run(&mut s, &format!("{HELPERS} var p = {point}; {source};")).unwrap();
                assert_eq!(plain(&s, id), want, "{point}: {source}");
            }
        }
    }
    // A point names no text to copy, and one of another frame is no place for `add`.
    let (mut s, id) = doc_with("one two");
    area(&mut s, 300.0, 28.0, 200.0, "six");
    let source = "vc.log(thrown(function () { f.textRange.duplicate.call(f.insertionPoints[0]); }));\
                  vc.log(thrown(function () { app.activeDocument.textFrames[1].words.add('x', app.activeDocument.textFrames[0].insertionPoints[0]); }));";
    let out = log(&mut s, &format!("{HELPERS} {source}"));
    let has = |i: usize, m: &str| out[i].as_str().is_some_and(|e| e.contains(m));
    assert!(has(0, "this is not a TextRange") && has(1, "text of the same text frame"), "{out:?}");
    assert_eq!(plain(&s, id), "one two");
}

/// Text that moves within a story can flow into a locked frame before it leaves its old place, and
/// the move still goes through.
#[test]
fn a_move_in_a_story_passes_a_locked_frame_its_text_flows_into() {
    let mut s = new_doc();
    let ids = [("one two ", 10.0), ("", 150.0)].map(|(text, x)| area(&mut s, x, 28.0, 18.0, text));
    run(&mut s, "app.activeDocument.textFrames[0].locked = true;").unwrap();
    assert!(s.active().unwrap().doc.node(ids[1]).unwrap().locked);
    thread_as_they_are(&mut s, &ids);
    run(&mut s, &format!("{HELPERS} var w = f.story.words; w[1].move(w[0], ElementPlacement.PLACEBEFORE);")).unwrap();
    // Both spaces stay: the one after "one" and the one after the word that moved.
    assert_eq!(plain(&s, ids[0]) + &plain(&s, ids[1]), "twoone  ");
}

/// A copy put after the paragraph break that ends a frame goes into the next frame, as added text
/// does, so only a lock on that frame refuses it.
#[test]
fn a_copy_after_a_break_between_frames_goes_into_the_second_one() {
    let copy = "st.words[1].duplicate(st.paragraphs[1], ElementPlacement.PLACEBEFORE)";
    let (mut s, a, b) = threaded("one\ntwo");
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "two".into()));
    run(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[0].locked = true; {copy};")).unwrap();
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "twotwo".into()));
    let (mut s, a, b) = threaded("one\ntwo");
    let out = log(&mut s, &format!("{HELPERS} var st = f.story; st.textFrames[1].locked = true; vc.log(thrown(function () {{ {copy}; }}));"));
    assert!(out[0].as_str().is_some_and(|m| m.contains("Cannot edit TextFrame")), "{out:?}");
    assert_eq!((plain(&s, a), plain(&s, b)), ("one\n".into(), "two".into()));
}

/// A copy or a moved word put after a break that ends the story goes past a locked frame with no
/// room for it into the empty one that follows. A locked frame that shows some of it, in its own
/// type size, does not take it, and neither does a second locked frame.
#[test]
fn a_copy_after_a_break_that_ends_the_story_goes_past_a_full_locked_frame() {
    let end = "st.insertionPoints[st.length]";
    // Adds the text frame "six", locks the frames `locked` of the story and runs `put`, with the
    // first frame `height` high and the word "six" at `size`. → the message `put` throws or the
    // contents of the range it gives, and the text of the three frames.
    let put = |height: f64, size: f64, locked: &str, put: &str| {
        let mut s = new_doc();
        let ids = [("one\n", 10.0, height), ("", 150.0, 200.0)].map(|(text, x, height)| area(&mut s, x, 28.0, height, text));
        s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        let other = area(&mut s, 300.0, 28.0, 200.0, "six");
        s.execute("text.setRangeStyle", &json!({"id": other.0, "size": size})).unwrap();
        let out = log(
            &mut s,
            &format!(
                "{HELPERS} var six = f.words[0], st = app.activeDocument.textFrames[1].story, r = null;\
                 {locked}.forEach(function (i) {{ st.textFrames[i].locked = true; }});\
                 var e = thrown(function () {{ r = {put}; }}); vc.log(r ? r.contents : e);"
            ),
        );
        (out[0].as_str().unwrap_or_default().to_string(), [ids[0], ids[1], other].map(|id| plain(&s, id)))
    };
    let texts = |a: &str, b: &str, c: &str| [a.to_string(), b.to_string(), c.to_string()];
    let duplicate = format!("six.duplicate({end})");
    assert_eq!(put(22.0, 12.0, "[0]", &duplicate), ("six".into(), texts("one\n", "six", "six")));
    assert_eq!(put(22.0, 12.0, "[0]", &format!("six.move({end})")), ("six".into(), texts("one\n", "six", "")));
    // The story's own word, from the locked frame.
    assert_eq!(put(22.0, 12.0, "[0]", &format!("st.words[0].duplicate({end})")), ("one".into(), texts("one\n", "one", "six")));
    for (height, size, locked) in [(200.0, 12.0, "[0]"), (22.0, 4.0, "[0]"), (22.0, 12.0, "[0, 1]")] {
        let (message, after) = put(height, size, locked, &duplicate);
        assert!(message.contains("Cannot edit TextFrame"), "{height} {size} {locked}: {message}");
        assert_eq!(after, texts("one\n", "", "six"), "{height} {size} {locked}");
    }
}

/// Whether the locked frame has room is measured as the story flows: with the word at the size the
/// frame that takes it stores, and with the characters under one ruby text kept in one frame.
#[test]
fn a_copy_goes_past_a_locked_frame_when_the_story_would_not_flow_back_into_it() {
    // Copies `word` at `size` past the locked frame, `height` high, into the frame drawn at `scale`.
    let put = |height: f64, scale: f64, word: &str, size: f64, ruby: bool| {
        let mut s = new_doc();
        let ids = [("one\n", 10.0, height), ("", 150.0, 200.0)].map(|(text, x, height)| area(&mut s, x, 28.0, height, text));
        s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        change_type(&mut s, ids[1], |t| t.xf = craft_geom::Affine::scale(scale) * t.xf);
        let other = area(&mut s, 300.0, 28.0, 200.0, word);
        s.execute("text.setRangeStyle", &json!({"id": other.0, "size": size})).unwrap();
        if ruby {
            change_type(&mut s, other, |t| t.ruby = vec![RubySpan::new(0, word.len(), "r")]);
        }
        let copy = "f.words[0].duplicate(st.insertionPoints[st.length])";
        let source = format!(
            "{HELPERS} var st = app.activeDocument.textFrames[1].story; st.textFrames[0].locked = true;\
             vc.log(thrown(function () {{ {copy}; }}));"
        );
        let refused = log(&mut s, &source)[0].as_str().is_some_and(|e| e.contains("Cannot edit TextFrame"));
        (refused, plain(&s, ids[0]), plain(&s, ids[1]))
    };
    let refused = || (true, "one\n".to_string(), String::new());
    let taken = |word: &str| (false, "one\n".to_string(), word.to_string());
    // At three times its size, the second frame stores 12 pt type as 4 pt type, which fits in the
    // first one. At a third of its size, it stores 4 pt type as 12 pt type, which does not.
    assert_eq!(put(22.0, 3.0, "six", 12.0, false), refused());
    assert_eq!(put(22.0, 1.0 / 3.0, "six", 4.0, false), taken("six"));
    // The first of the word's two lines fits in the first frame, unless ruby is over both.
    assert_eq!(put(42.0, 1.0, "mmmm", 12.0, false), refused());
    assert_eq!(put(42.0, 1.0, "mmmm", 12.0, true), taken("mmmm"));
}

/// Ruby stays over its characters when the case of the text before or under it changes its length
/// in bytes, so a copy of them takes it along.
#[test]
fn change_case_to_moves_the_ruby_with_its_characters() {
    // `ſ` takes two bytes and its capital one; `ŉ` takes two and its capital three.
    for (text, upper, spans, want) in
        [("ſx ſy", "SX SY", [(2, 3), (4, 7)], [(1, 2), (3, 5)]), ("ŉx ŉy", "ʼNX ʼNY", [(2, 3), (4, 7)], [(3, 4), (5, 9)])]
    {
        let (mut s, id) = doc_with(text);
        let [(a, b), (c, d)] = spans;
        change_type(&mut s, id, |t| t.ruby = vec![RubySpan::new(a, b, "one"), RubySpan::new(c, d, "two")]);
        let ruby = |s: &Session| type_object(s, id).ruby.into_iter().map(|r| (r.start, r.end, r.text)).collect::<Vec<_>>();
        run(&mut s, &format!("{HELPERS} f.textRange.changeCaseTo(CaseChangeType.UPPERCASE);")).unwrap();
        let [(a, b), (c, d)] = want;
        assert_eq!((plain(&s, id).as_str(), ruby(&s)), (upper, vec![(a, b, "one".into()), (c, d, "two".into())]));
        // The copy of the last word at the end of the text has its ruby.
        run(&mut s, &format!("{HELPERS} f.words[1].duplicate();")).unwrap();
        let end = upper.len();
        assert_eq!(ruby(&s)[2..], [(end, end + d - c, "two".to_string())], "{text}");
    }
}

/// The words of every frame of the story go in one undo step, and the story's ranges keep their
/// place.
#[test]
fn a_storys_words_are_removed_from_every_frame_in_one_undo_step() {
    let (mut s, a, b) = threaded("one two six\nten");
    assert!(plain(&s, a).contains("one") && plain(&s, b).contains("ten"), "both frames hold words");
    let before = undo_steps(&s);
    let out = log(
        &mut s,
        &format!(
            "{HELPERS} var st = f.story, six = st.words[2], end = st.characters[11], whole = st.textRange; st.words.removeAll();\
             vc.log([six.start, six.length, end.start, end.contents, whole.length, st.words.length]);"
        ),
    );
    assert_eq!(out, [json!([2, 0, 2, "\r", 3, 0])]);
    assert_eq!((plain(&s, a) + &plain(&s, b), undo_steps(&s)), ("  \n".into(), before + 1));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, a) + &plain(&s, b), "one two six\nten");
}

/// A word with its start in one frame and its end in the next goes from both, and a locked frame
/// with white space alone does not stop the removal.
#[test]
fn a_storys_words_are_removed_across_frames_and_past_a_locked_one_without_words() {
    for (texts, locked, want) in [(["on", "e two", " six"], false, "  "), (["one ", " ", "two"], true, "  ")] {
        let mut s = new_doc();
        let places = [10.0, 150.0, 300.0];
        let ids = std::array::from_fn::<_, 3, _>(|i| area(&mut s, places[i], 28.0, 18.0, texts[i]));
        if locked {
            run(&mut s, "app.activeDocument.textFrames[1].locked = true;").unwrap();
            assert!(s.active().unwrap().doc.node(ids[1]).unwrap().locked);
        }
        thread_as_they_are(&mut s, &ids);
        run(&mut s, &format!("{HELPERS} f.story.words.removeAll();")).unwrap();
        assert_eq!(ids.map(|id| plain(&s, id)).concat(), want, "{texts:?}");
    }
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
