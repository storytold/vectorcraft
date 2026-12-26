//! Rich text editing: range edit/style commands, the Type tools through the session, area and
//! on-path type from paths, Fit Headline, Convert To Area/Point Type.

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::*;

include!("support/textedit.rs");

/// A range that starts inside a run with a glyph choice, given the values it already has, is no
/// edit in any of the range style commands: the run is not split. Another value splits it as one
/// undo step.
#[test]
fn an_unchanged_range_inside_a_run_with_a_glyph_choice_is_not_an_edit() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    let _fonts = crate::adding_fonts();
    let db = vectorcraft_text::FontDb::global();
    db.add_font(alternates_font(true).expect("the test font builds"));
    let [u1, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let face = db.face(alternates_family(true), "Regular").expect("the test face");
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "aay", "size": 20, "font": alternates_family(true)})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("text") };
    text.runs[0].style.glyph_alternate = Some(face.choice('a', u1));
    crate::cmd::typecmd::refresh_bounds(text);
    let state = |s: &Session| (s.doc().unwrap().history.undo.len(), s.doc().unwrap().revision);
    let texts = |s: &Session| obj(s, id).runs.iter().map(|r| r.text.clone()).collect::<Vec<_>>();
    let before = state(&s);
    let r = s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 1, "end": 2, "warichuCharsBefore": 1})).unwrap();
    assert_eq!(r["runs"], 1);
    s.execute("text.setFormat", &json!({"ids": [id.0], "start": 1, "end": 2, "warichuCharsBefore": 1})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id.0], "start": 1, "end": 2, "tracking": 0})).unwrap();
    assert_eq!((state(&s), texts(&s)), (before, vec!["aay".to_string()]), "no edit");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 1, "end": 2, "warichuCharsBefore": 2})).unwrap();
    assert_eq!((state(&s).0, texts(&s)), (before.0 + 1, vec!["a".to_string(), "a".into(), "y".into()]));
    let choices: Vec<bool> = obj(&s, id).runs.iter().map(|r| r.style.glyph_alternate.is_some()).collect();
    assert_eq!(choices, [true, false, false], "the choice stays with its character");
}
