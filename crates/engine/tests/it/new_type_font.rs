//! The font, style and size new type takes from the last ones set (#1655), in the cases the
//! engine's own tests (`tests/newtypefont.rs`) leave to this binary: a range given end first, and
//! a discarded preview replayed from the journal.

use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, NodeId, NodeKind};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_testkit::fixtures::{exec, id_of};
use vectorcraft_tools::{PointerEvent, PointerKind};

fn session() -> Session {
    let mut s = Session::new();
    prefs(&mut s);
    exec(&mut s, "file.new", json!({"width": 800, "height": 600}));
    s
}

fn prefs(s: &mut Session) {
    s.prefs.placeholder_text = false;
    // The test families aren't installed: keep their names on the characters.
    s.prefs.missing_glyph_protection = false;
    s.prefs.real_time_drawing = true;
}

fn create(s: &mut Session, params: Value) -> NodeId {
    id_of(&exec(s, "text.create", params))
}

fn face(s: &Session, id: NodeId) -> (String, String) {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => {
            let st = t.first_style();
            (st.font_family, st.font_style)
        }
        _ => panic!("not type"),
    }
}

/// Click with the Type tool at `(x, y)`, type `text` and end the edit: the new type.
fn type_at(s: &mut Session, x: f64, y: f64, text: &str) -> NodeId {
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
    }
    s.tool_text(text, v).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    s.select_tool("selection", v).unwrap();
    id
}

/// A style set on a range given end first styles the same characters as the range given start
/// first, so new type takes the family of the same character: the first one.
#[test]
fn a_range_given_end_first_remembers_the_family_of_its_first_character() {
    let mut s = session();
    let a = create(&mut s, json!({"x": 10, "y": 40, "text": "AB"}));
    exec(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 1, "end": 2, "font": "Test Mono"}));
    exec(&mut s, "text.setStyle", json!({"ids": [a.0], "start": 2, "end": 0, "style": "Bold"}));
    let b = type_at(&mut s, 100.0, 300.0, "New");
    assert_eq!(face(&s, b), (CharStyle::default().font_family, "Bold".to_string()));
}

/// A dialog's font preview that its cancel discards is journaled when a copy is made inside it.
/// Replayed, it leaves new type as the live session did.
#[test]
fn a_discarded_font_preview_replays_without_reaching_new_type() {
    let mut s = session();
    let a = create(&mut s, json!({"x": 10, "y": 40, "text": "One"}));
    let other = create(&mut s, json!({"x": 10, "y": 200, "text": "Two"}));
    s.begin_interaction("Font").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("text.setStyle", &json!({"ids": [a.0], "font": "Test Serif", "style": "Bold", "size": 30})).unwrap();
    exec(&mut s, "edit.copy", json!({}));
    exec(&mut s, "object.move", json!({"ids": [other.0], "dx": 10, "dy": 5}));
    s.cancel_interaction().unwrap();
    assert!(s.journal.iter().any(|(_, p)| p.get("discardedPreview").is_some()), "the copy is journaled");
    let mut replayed = Session::new();
    prefs(&mut replayed);
    for (id, p) in s.journal.iter() {
        replayed.replay(id, p).unwrap_or_else(|e| panic!("{id} replays: {e}"));
    }
    let default = CharStyle::default();
    let live = type_at(&mut s, 100.0, 400.0, "Three");
    assert_eq!(face(&s, live), (default.font_family.clone(), default.font_style.clone()), "the live session");
    let again = type_at(&mut replayed, 100.0, 400.0, "Three");
    assert_eq!(face(&replayed, again), (default.font_family, default.font_style), "the replay");
}
