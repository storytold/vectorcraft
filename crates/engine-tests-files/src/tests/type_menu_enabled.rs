//! Type menu items, and Object › Text Wrap › Release, are on only for a selection they can change,
//! and say why they are off for any other.

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use crate::*;

const NO_TEXT: &str = "no text objects selected";
const NOT_AREA: &str = "select area type (text in a frame)";
const NOT_THREADABLE: &str = "select area type and closed paths (at least one area type object)";
const NOT_WRAPPED: &str = "Text Wrap: select a wrap object";

/// One object of each kind the commands tell apart.
struct Art {
    point: u64,
    on_path: u64,
    area: u64,
    rect: u64,
    line: u64,
}

fn made(s: &mut Session, id: &str, p: Value) -> u64 {
    s.execute(id, &p).unwrap()["id"].as_u64().unwrap()
}

fn doc_with_art() -> (Session, Art) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let point = made(&mut s, "text.create", json!({"x": 20, "y": 40, "text": "Point"}));
    let guide = made(&mut s, "path.create", json!({"d": "M20 100 L300 100"}));
    let on_path = made(&mut s, "text.createInPath", json!({"path": guide, "mode": "onPath", "text": "Along", "at": [20, 100]}));
    let area = made(&mut s, "text.create", json!({"x": 20, "y": 150, "text": "Headline", "size": 12, "area": {"width": 300, "height": 80}}));
    let rect = made(&mut s, "shape.rectangle", json!({"x": 400, "y": 150, "width": 100, "height": 80}));
    let line = made(&mut s, "path.create", json!({"d": "M400 300 L500 300"}));
    (s, Art { point, on_path, area, rect, line })
}

fn select(s: &mut Session, ids: &[u64]) {
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}

/// Why command `id` is off for the objects `ids` selected, or `None` when it is on.
fn why_off(s: &mut Session, id: &str, ids: &[u64]) -> Option<String> {
    select(s, ids);
    (find_command(id).unwrap().enabled)(s).err()
}

fn off(why: &str) -> Option<String> {
    Some(why.to_string())
}

#[test]
fn area_type_options_need_area_type_in_the_selection() {
    let (mut s, art) = doc_with_art();
    let id = "text.areaOptions";
    assert_eq!(why_off(&mut s, id, &[]), off("nothing selected"));
    assert_eq!(why_off(&mut s, id, &[art.rect]), off(NO_TEXT));
    assert_eq!(why_off(&mut s, id, &[art.point]), off(NOT_AREA));
    assert_eq!(why_off(&mut s, id, &[art.on_path]), off(NOT_AREA));
    assert_eq!(why_off(&mut s, id, &[art.area]), None);
    assert_eq!(why_off(&mut s, id, &[art.on_path, art.area]), None, "area type beside other type");

    // The command gives the same reason, for the selection and for `ids`, and changes nothing.
    select(&mut s, &[art.on_path]);
    let undo = s.doc().unwrap().history.undo.len();
    for p in [json!({"columns": 2}), json!({"columns": 2, "ids": [art.point]})] {
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(NOT_AREA), "{p}: {e}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // `ids` stand in for the selection.
    assert_eq!(s.execute(id, &json!({"columns": 2, "ids": [art.area]})).unwrap()["columns"], json!(2));

    // Area type in a group counts; the selection holds the group.
    select(&mut s, &[art.area, art.rect]);
    let group = made(&mut s, "object.group", json!({}));
    assert_eq!(why_off(&mut s, id, &[group]), None, "area type in a group");
    s.execute(id, &json!({"columns": 3})).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(art.area)).unwrap().kind else { panic!("not text") };
    assert_eq!(t.area.columns, 3);
}

#[test]
fn type_on_a_path_options_need_type_on_a_path_in_the_selection() {
    let (mut s, art) = doc_with_art();
    let id = "type.pathOptions";
    let why = off("select type on a path");
    assert_eq!(why_off(&mut s, id, &[art.line]), off(NO_TEXT));
    assert_eq!(why_off(&mut s, id, &[art.point]), why);
    assert_eq!(why_off(&mut s, id, &[art.area]), why);
    assert_eq!(why_off(&mut s, id, &[art.area, art.on_path]), None);
}

/// Both Fit Headline commands take area type; only `text.fitHeadline` finds it in a selected group.
#[test]
fn fit_headline_needs_area_type_in_the_selection() {
    let (mut s, art) = doc_with_art();
    let (menu, palette) = ("text.fitHeadline", "type.fitHeadline");
    let why = off("select area type whose first line can fit its frame");
    assert_eq!(why_off(&mut s, menu, &[art.rect]), off(NO_TEXT));
    assert_eq!(why_off(&mut s, menu, &[art.on_path]), why);
    assert_eq!(why_off(&mut s, palette, &[art.on_path]), off("select area type"));
    for id in [menu, palette] {
        assert_eq!(why_off(&mut s, id, &[art.on_path, art.area]), None, "{id}");
    }
    select(&mut s, &[art.area, art.rect]);
    let group = made(&mut s, "object.group", json!({}));
    assert_eq!(why_off(&mut s, palette, &[group]), off("select area type"));
    assert!(s.execute(palette, &json!({})).unwrap_err().to_string().contains("select area type"));
    assert_eq!(why_off(&mut s, menu, &[group]), None);
    assert!(s.execute(menu, &json!({})).unwrap()["tracking"].as_f64().unwrap() > 0.0, "the headline in the group is tracked out");
}

/// The commands that change type of every kind are off for a selection without type.
#[test]
fn commands_for_any_type_need_type_in_the_selection() {
    let (mut s, art) = doc_with_art();
    for id in ["type.orientation.vertical", "type.fillPlaceholder", "type.changeCase", "type.insert", "type.size.increase", "type.resetTracking"] {
        assert_eq!(why_off(&mut s, id, &[art.rect, art.line]), off(NO_TEXT), "{id}");
        assert_eq!(why_off(&mut s, id, &[art.rect, art.point]), None, "{id}");
    }
}

/// While the Type tool edits type, Insert puts the character at its caret whatever is selected.
#[test]
fn insert_is_on_at_the_type_tools_caret_with_other_art_selected() {
    let (mut s, art) = doc_with_art();
    select(&mut s, &[art.rect]);
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": art.point, "anchor": 2, "caret": 2}));
    // Change Case leaves type outside the selection alone, so it is off.
    assert_eq!((find_command("type.changeCase").unwrap().enabled)(&s).err(), off(NO_TEXT));
    s.execute("type.insert", &json!({"text": "-"})).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(art.point)).unwrap().kind else { panic!("not text") };
    assert_eq!(t.plain_text(), "Po-int");
}

/// Insert given objects is on for the type among them, not for the Type tool's caret, and an empty `ids`
/// names no object, for Type on a Path Options too: the selection does not stand in for it.
#[test]
fn insert_and_path_options_are_checked_against_the_ids_given() {
    let (mut s, art) = doc_with_art();
    let refused = |s: &mut Session, id: &str, p: Value| match s.execute(id, &p) {
        Err(EngineError::Disabled(of, why)) => (of, why),
        r => panic!("{id} {p}: {r:?}"),
    };
    select(&mut s, &[art.on_path]);
    for (id, p) in [("type.pathOptions", json!({"ids": [], "spacing": 5})), ("type.insert", json!({"ids": [], "text": "-"}))] {
        assert_eq!(refused(&mut s, id, p).0, id);
    }
    select(&mut s, &[art.rect]);
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": art.point, "anchor": 2, "caret": 2}));
    let before = s.doc().unwrap().doc.clone();
    assert_eq!(refused(&mut s, "type.insert", json!({"text": "-", "ids": [art.rect]})), ("type.insert".into(), NO_TEXT.into()));
    assert!(s.doc().unwrap().doc == before, "nothing is inserted at the caret");
    s.execute("type.insert", &json!({"text": "-", "ids": [art.area]})).unwrap();
}

/// Threaded Text › Create needs frames and closed paths only, with at least one frame.
#[test]
fn threaded_text_create_needs_a_selection_it_can_thread() {
    let (mut s, art) = doc_with_art();
    let id = "text.thread.create";
    assert_eq!(why_off(&mut s, id, &[art.area]), off("select at least two objects"));
    for (ids, what) in [
        ([art.rect, art.line], "no type"),
        ([art.point, art.rect], "point type"),
        ([art.area, art.line], "an open path"),
        ([art.area, art.point], "point type beside area type"),
    ] {
        assert_eq!(why_off(&mut s, id, &ids), off(NOT_THREADABLE), "{what}");
        let e = s.execute(id, &json!({})).unwrap_err().to_string();
        assert!(e.contains(NOT_THREADABLE), "{what}: {e}");
    }
    assert_eq!(why_off(&mut s, id, &[art.area, art.on_path]), None, "area type and type on a path");
    assert_eq!(why_off(&mut s, id, &[art.area, art.rect]), None, "area type and a closed path");
    s.execute(id, &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads.len(), 1);
}

#[test]
fn text_wrap_release_needs_a_wrap_object_in_the_selection() {
    let (mut s, art) = doc_with_art();
    let id = "object.textWrap.release";
    assert_eq!(why_off(&mut s, id, &[art.rect]), off(NOT_WRAPPED));
    s.execute("object.textWrap.make", &json!({"ids": [art.rect]})).unwrap();
    assert_eq!(why_off(&mut s, id, &[art.line]), off(NOT_WRAPPED), "the wrap object is not selected");
    assert_eq!(why_off(&mut s, id, &[art.line, art.rect]), None);
    // An id that names no object is named in the error.
    let e = s.execute(id, &json!({"ids": [99_999]})).unwrap_err().to_string();
    assert!(e.contains("99999"), "{e}");
    s.execute(id, &json!({})).unwrap();
    assert_eq!(why_off(&mut s, id, &[art.line, art.rect]), off(NOT_WRAPPED), "released");

    // A selected path of a wrapped compound path stands for the compound path.
    let hole = made(&mut s, "shape.rectangle", json!({"x": 420, "y": 170, "width": 20, "height": 20}));
    select(&mut s, &[art.rect, hole]);
    let ring = made(&mut s, "object.compoundPath.make", json!({}));
    s.execute("object.textWrap.make", &json!({"ids": [ring]})).unwrap();
    s.active_mut().unwrap().selection.set([NodeId(hole)]);
    assert!((find_command(id).unwrap().enabled)(&s).is_ok());
    s.execute(id, &json!({})).unwrap();
    assert_eq!(why_off(&mut s, id, &[ring]), off(NOT_WRAPPED));
    // Given as `ids`, the path is the object itself.
    s.execute("object.textWrap.make", &json!({"ids": [hole]})).unwrap();
    assert!(matches!(s.execute(id, &json!({"ids": [ring, hole]})), Err(EngineError::Disabled(_, why)) if why == NOT_WRAPPED));
    s.execute(id, &json!({"ids": [hole]})).unwrap();
}
