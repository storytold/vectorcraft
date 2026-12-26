//! `edit.findReplace` keeps per-paragraph styles lined up with the text when a find or replace
//! string holds a line break, as `text.editRange` does.

use serde_json::json;
use vectorcraft_doc::{Justify, NodeId, NodeKind};
use vectorcraft_testkit::fixtures::{self, exec, id_of};

/// "A\nB\nC" with B centred and C right-aligned.
fn setup() -> (vectorcraft_engine::Session, NodeId) {
    let mut s = fixtures::session_with(400.0, 300.0);
    let id = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "A\nB\nC", "size": 20})));
    exec(&mut s, "text.setStyle", json!({"id": id.0, "start": 2, "end": 3, "justify": "center"}));
    exec(&mut s, "text.setStyle", json!({"id": id.0, "start": 4, "end": 5, "justify": "right"}));
    exec(&mut s, "select.none", json!({}));
    (s, id)
}

fn state(s: &vectorcraft_engine::Session, id: NodeId) -> (String, Vec<Justify>) {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (t.plain_text(), t.paragraph_styles().iter().map(|p| p.justify).collect()),
        _ => panic!("not text"),
    }
}

#[test]
fn replacement_adding_a_line_break_keeps_later_paragraph_styles() {
    let (mut s, id) = setup();
    assert_eq!(state(&s, id).1, [Justify::Auto, Justify::Center, Justify::Right]);
    exec(&mut s, "edit.findReplace", json!({"find": "A", "replace": "A\nA2", "ids": [id.0]}));
    let (text, styles) = state(&s, id);
    assert_eq!(text, "A\nA2\nB\nC");
    assert_eq!(styles, [Justify::Auto, Justify::Auto, Justify::Center, Justify::Right]);
}

#[test]
fn find_text_with_a_line_break_merges_paragraphs_like_edit_range() {
    let (mut s, id) = setup();
    exec(&mut s, "edit.findReplace", json!({"find": "A\nB", "replace": "AB", "ids": [id.0]}));
    let (text, styles) = state(&s, id);
    assert_eq!(text, "AB\nC");
    assert_eq!(styles, [Justify::Auto, Justify::Right]);
}

/// Taking out the last break gives "C" the look of the paragraph it joins, which drops the empty
/// run that an earlier replacement left. The matches before it are replaced all the same.
#[test]
fn every_match_is_replaced_when_one_restyles_the_characters_after_it() {
    let mut s = fixtures::session_with(400.0, 300.0);
    let id = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "XA\nB\nC", "size": 20})));
    exec(&mut s, "text.setRangeStyle", json!({"id": id.0, "start": 0, "end": 1, "size": 30}));
    exec(&mut s, "paraStyle.new", json!({"name": "Body", "attrs": {}, "charAttrs": {"tracking": 40}}));
    exec(&mut s, "paraStyle.apply", json!({"name": "Body", "id": id.0, "start": 5, "end": 6}));
    let runs = |s: &vectorcraft_engine::Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.tracking)).collect::<Vec<_>>(),
        _ => panic!("not text"),
    };
    exec(&mut s, "edit.findReplace", json!({"find": "X", "replace": "", "ids": [id.0]}));
    assert_eq!(runs(&s), [(String::new(), 0.0), ("A\nB\n".into(), 0.0), ("C".into(), 40.0)]);
    let r = exec(&mut s, "edit.findReplace", json!({"find": "\n", "replace": "", "ids": [id.0]}));
    assert_eq!(r, json!({"count": 2, "replaced": 2}));
    assert_eq!(runs(&s), [("ABC".into(), 0.0)]);
}
