//! Edit › Undo and Redo while the Type tool edits: the caret goes to where the step changed the text.

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.prefs.placeholder_text = false;
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn plain(s: &Session, id: NodeId) -> String {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

fn caret(s: &Session) -> (u64, u64) {
    let o = s.tool_options();
    (o["caret"].as_u64().unwrap(), o["anchor"].as_u64().unwrap())
}

/// "abc" typed before "XYZ": Undo puts the caret before "XYZ" and Redo after "abc", from the
/// menu command and from the History panel's steps alike (both run `edit.undo` and `edit.redo`).
#[test]
fn undo_and_redo_put_the_caret_where_the_step_changed_the_text() {
    let v = ViewInfo::default();
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "XYZ", "size": 20})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 101.0, 95.0), v).unwrap();
    }
    s.set_tool_option("select", &json!({"start": 0, "end": 0}));
    s.tool_text("abc", v).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("abcXYZ", (3, 3)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("XYZ", (0, 0)));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("abcXYZ", (3, 3)));
    // A deleted character comes back with the caret after it, wherever the caret went since.
    s.tool_key(ToolKey::End, Mods::default(), v).unwrap();
    s.tool_key(ToolKey::Backspace, Mods::default(), v).unwrap();
    assert_eq!(plain(&s, id), "abcXY");
    s.tool_key(ToolKey::Home, Mods::default(), v).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("abcXYZ", (6, 6)));
}

/// Backspace after Backspace through two paragraph breaks keeps the size set on "Six", though the
/// style of the paragraph between has the same, and the typing after it goes on in the same undo
/// step. Moved by one join after another, "Six" would have ended at 36 pt in the tool alone, and the
/// next letter would have begun a second step: one Undo would then leave "OneSix".
#[test]
fn joining_paragraphs_key_by_key_keeps_an_override_and_one_undo_step() {
    let v = ViewInfo::default();
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "One\nTwo\nSix"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    for (name, size, start) in [("Big", 36.0, 0), ("Small", 12.0, 4), ("Body", 24.0, 8)] {
        s.execute("paraStyle.new", &json!({"name": name, "attrs": {}, "charAttrs": {"size": size}})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": name, "id": id.0, "start": start, "end": start + 3})).unwrap();
    }
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 8, "end": 11, "size": 12.0})).unwrap();
    let looks = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.size)).collect::<Vec<_>>(),
        _ => panic!("not text"),
    };
    let look = |runs: &[(&str, f64)]| runs.iter().map(|(t, size)| (t.to_string(), *size)).collect::<Vec<_>>();
    let before = look(&[("One\n", 36.0), ("Two\nSix", 12.0)]);
    assert_eq!(looks(&s), before);
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 101.0, 95.0), v).unwrap();
    }
    s.set_tool_option("select", &json!({"start": 8, "end": 8}));
    for _ in 0..5 {
        s.tool_key(ToolKey::Backspace, Mods::default(), v).unwrap();
    }
    assert_eq!(looks(&s), look(&[("One", 36.0), ("Six", 12.0)]));
    s.tool_text("x", v).unwrap();
    assert_eq!(looks(&s), look(&[("Onex", 36.0), ("Six", 12.0)]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(looks(&s), before);
}

/// Undo and Redo run as steps of `command.batch` put the caret where they do run alone.
#[test]
fn undo_and_redo_in_a_batch_put_the_caret_where_the_step_changed_the_text() {
    let v = ViewInfo::default();
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "XYZ", "size": 20})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 101.0, 95.0), v).unwrap();
    }
    s.set_tool_option("select", &json!({"start": 0, "end": 0}));
    s.tool_text("abc", v).unwrap();
    s.execute("command.batch", &json!({"commands": [{"command": "edit.undo"}]})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("XYZ", (0, 0)));
    s.execute("command.batch", &json!({"commands": [{"command": "edit.redo"}]})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("abcXYZ", (3, 3)));
    // A batch whose later step fails is rolled back: the text and the caret are as they were, and
    // Undo still takes back the typing.
    let failed = json!({"commands": [{"command": "edit.undo"}, {"command": "no.suchCommand"}]});
    assert!(s.execute("command.batch", &failed).is_err());
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("abcXYZ", (3, 3)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((plain(&s, id).as_str(), caret(&s)), ("XYZ", (0, 0)));
}
