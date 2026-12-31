//! Variables (data merge): definitions with kinds, bindings to objects, datasets
//! applied in one undo step, and validation that rejects instead of reinterpreting.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::tests_links::{BLUE, Folder, RED, bounds, image, place, png, write};
use crate::*;

include!("../../../engine/src/tests/support/variables.rs");

fn rect(s: &mut Session) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// A group of the objects `ids` → the group's id.
fn group(s: &mut Session, ids: &[NodeId]) -> NodeId {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    let r = s.execute("object.group", &json!({})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn plain(s: &Session, id: NodeId) -> String {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

#[test]
fn text_and_visibility_datasets_apply_in_one_undo_step() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob", "Show": false}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)));
    assert_eq!(plain(&s, t), "Bob");
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);

    // One undo step covers the whole dataset application.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "Alice");
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "Bob");
}

#[test]
fn dataset_next_and_prev_wrap_around() {
    let mut s = session();
    let t = text(&mut s, "x");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    for name in ["A", "B"] {
        s.execute("dataset.new", &json!({"name": name, "values": {"Name": name}})).unwrap();
    }
    s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "A");
    s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "B");
    s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "A");
    s.execute("dataset.prev", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "B");
    let v = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(v["active"], "B");
}

#[test]
fn applying_a_dataset_reports_the_area_type_it_overflows() {
    let mut s = session();
    let area = |s: &mut Session, y: u32, content: &str| {
        let r = s.execute("text.create", &json!({"x": 10, "y": y, "text": content, "size": 12, "area": {"width": 120, "height": 40}})).unwrap();
        NodeId(r["id"].as_u64().unwrap())
    };
    let long = "word ".repeat(60);
    let a = area(&mut s, 10, "x");
    let p = text(&mut s, "x");
    // Area type that already overflows, bound to no variable, isn't named.
    area(&mut s, 200, &long);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0, p.0]})).unwrap();
    // `variable.bind` refuses a second text variable on one type object; a document saved
    // before it did can hold two.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables.bind(a, "Title");
    s.execute("dataset.new", &json!({"name": "Short", "values": {"Name": "Ann", "Title": "Ann"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Long", "values": {"Name": long, "Title": long}})).unwrap();

    // The area type is named once though two variables rewrote it; the point type is never named.
    let v = s.execute("dataset.select", &json!({"name": "Long"})).unwrap();
    assert_eq!((v["applied"].as_u64(), &v["overflow"]), (Some(3), &json!([a.0])), "{v}");
    let v = s.execute("dataset.select", &json!({"name": "Short"})).unwrap();
    assert!(v.get("overflow").is_none(), "{v}");
    let v = s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!((&v["name"], &v["overflow"]), (&json!("Long"), &json!([a.0])), "{v}");
    let v = s.execute("dataset.prev", &json!({})).unwrap();
    assert!(v.get("overflow").is_none(), "{v}");
    let v = s.execute("dataset.prev", &json!({})).unwrap();
    assert_eq!((&v["name"], &v["overflow"]), (&json!("Long"), &json!([a.0])), "{v}");
}

/// Area type threaded into a rectangle → (session, first frame, second frame, the story).
fn threaded(second_height: u32) -> (Session, NodeId, NodeId, String) {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(3) + "\nSecond paragraph.\nThird.";
    let r = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap();
    let a = NodeId(r["id"].as_u64().unwrap());
    let r = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": second_height})).unwrap();
    let b = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    (s, a, b, story)
}

/// Whether `dataset.list` says the data set `name` matches the art.
fn matches(s: &mut Session, name: &str) -> bool {
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let set = sets["datasets"].as_array().unwrap().iter().find(|d| d["name"] == name).unwrap().clone();
    set["matches"].as_bool().unwrap()
}

#[test]
fn a_text_value_on_a_frame_of_threaded_type_replaces_the_whole_story() {
    let (mut s, a, b, story) = threaded(200);
    assert!(!plain(&s, a).is_empty() && !plain(&s, b).is_empty());
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0]})).unwrap();
    // A capture reads the whole story, every frame's text in thread order.
    s.execute("dataset.capture", &json!({"name": "Orig"})).unwrap();
    let orig = s.doc().unwrap().doc.variables.dataset("Orig").unwrap().values.get("Name").cloned();
    assert_eq!(orig, Some(vectorcraft_doc::DataValue::Text(story.clone())));
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob"}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)));
    assert_eq!((plain(&s, a), plain(&s, b)), ("Bob".to_string(), String::new()));
    assert!(matches(&mut s, "B"));
    // The captured row applied back gives the story back, every time.
    for _ in 0..2 {
        s.execute("dataset.select", &json!({"name": "Orig"})).unwrap();
        assert_eq!(format!("{}{}", plain(&s, a), plain(&s, b)), story);
        assert!(!plain(&s, b).is_empty());
        assert!(matches(&mut s, "Orig"));
        s.execute("dataset.select", &json!({"name": "B"})).unwrap();
        assert_eq!(format!("{}{}", plain(&s, a), plain(&s, b)), "Bob");
    }
}

#[test]
fn a_text_value_on_a_later_frame_of_threaded_type_replaces_the_whole_story() {
    let (mut s, a, b, story) = threaded(200);
    s.execute("variable.define", &json!({"name": "Tail", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Tail", "ids": [b.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Orig"})).unwrap();
    s.execute("dataset.new", &json!({"name": "T", "values": {"Tail": "END"}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "T"})).unwrap();
    assert_eq!(v["applied"].as_u64(), Some(1));
    assert_eq!((plain(&s, a), plain(&s, b)), ("END".to_string(), String::new()));
    assert!(matches(&mut s, "T"));
    s.execute("dataset.select", &json!({"name": "Orig"})).unwrap();
    assert_eq!(format!("{}{}", plain(&s, a), plain(&s, b)), story);
    assert!(matches(&mut s, "Orig"));
}

#[test]
fn a_story_with_a_locked_frame_is_neither_read_nor_rewritten() {
    let (mut s, a, b, story) = threaded(200);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob"}})).unwrap();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(0), Some(1)));
    assert_eq!(format!("{}{}", plain(&s, a), plain(&s, b)), story);
    assert!(s.doc().unwrap().doc.captured_values().is_empty());
}

#[test]
fn two_text_variables_in_one_story_apply_in_definition_order() {
    let (mut s, a, b, _) = threaded(200);
    s.execute("variable.define", &json!({"name": "Head", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Tail", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Tail", "ids": [a.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Head", "ids": [b.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "R", "values": {"Head": "one", "Tail": "two"}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "R"})).unwrap();
    assert_eq!(v["applied"].as_u64(), Some(2));
    assert_eq!(format!("{}{}", plain(&s, a), plain(&s, b)), "two");
}

#[test]
fn applying_a_dataset_to_threaded_type_reports_overflow_on_the_last_frame() {
    let (mut s, a, b, _) = threaded(40);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Long", "values": {"Name": "word ".repeat(120)}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Short", "values": {"Name": "Ann"}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "Long"})).unwrap();
    assert_eq!(&v["overflow"], &json!([b.0]), "{v}");
    let v = s.execute("dataset.select", &json!({"name": "Short"})).unwrap();
    assert!(v.get("overflow").is_none(), "{v}");
}

#[test]
fn mismatched_and_missing_bindings_are_skipped_and_counted() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    // A text variable bound to a rectangle applies to nothing; a dataset value for an
    // unbound variable is ignored.
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y", "Ghost": "z"}})).unwrap_err();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y"}})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [r.0]})).unwrap_err();
    let v = s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)));
    assert_eq!(plain(&s, t), "y");
}

/// A row with no value for any bound variable, such as one from Import Data Sets… before anything
/// is bound, applies nothing, and the reply's `warning` names it. A bound variable with a value in
/// the row gives no warning, even when its object is locked and skipped.
#[test]
fn a_row_with_no_value_for_a_bound_variable_warns_that_nothing_was_applied() {
    let mut s = session();
    let t = text(&mut s, "x");
    s.execute("dataset.import", &json!({"csv": "Name,Title\nAnn,Boss\nBob,Chief\n"})).unwrap();
    let (a, b) = ("Data Set 1", "Data Set 2");
    let warning = |row: &str| format!("nothing in data set {row} was applied: no object is bound to a variable it has a value for");
    let v = s.execute("dataset.select", &json!({"name": a})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64(), &v["warning"]), (Some(0), Some(0), &json!(warning(a))), "{v}");
    let v = s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!(v["warning"], json!(warning(b)), "{v}");
    let v = s.execute("dataset.prev", &json!({})).unwrap();
    assert_eq!(v["warning"], json!(warning(a)), "{v}");
    assert_eq!(plain(&s, t), "x");

    // A bound variable that the row has no value for still applies nothing.
    s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Other", "ids": [t.0]})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": b})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64(), &v["warning"]), (Some(0), Some(1), &json!(warning(b))), "{v}");

    // Bound to a variable with a value, the row applies it and gives no warning.
    s.execute("variable.unbind", &json!({"variable": "Other", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": a})).unwrap();
    assert_eq!(v["applied"].as_u64(), Some(1), "{v}");
    assert!(v.get("warning").is_none(), "{v}");
    assert_eq!(plain(&s, t), "Boss");

    // Locked art is skipped, and its binding still counts as bound.
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": b})).unwrap();
    assert_eq!(v["applied"].as_u64(), Some(0), "{v}");
    assert!(v.get("warning").is_none(), "{v}");
}

#[test]
fn deleting_a_variable_cleans_bindings_values_and_leaves_datasets_alone() {
    let mut s = session();
    let t = text(&mut s, "x");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    s.execute("variable.delete", &json!({"names": ["Name"]})).unwrap();
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().map(Vec::len), Some(0));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert!(sets["datasets"][0].get("values").is_none_or(|v| v == &json!({})));
    // The dataset named "D" is still the active one: `variable.delete` prunes variables, and
    // the dataset's own name is its own namespace.
    assert_eq!(sets["active"], "D");
    s.execute("dataset.delete", &json!({"names": ["D"]})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"].as_array().map(Vec::len), Some(0));
    assert!(sets["active"].is_null());
    let v: Value = serde_json::from_str(&serde_json::to_string(&s.doc().unwrap().doc).unwrap()).unwrap();
    assert!(v["variables"].get("bindings").is_none_or(|v| v == &json!({})));
}

/// A dataset may share a variable's name: they are separate namespaces, and deleting the
/// variable must not silently unselect the dataset that happens to be called the same.
#[test]
fn a_dataset_survives_a_variable_of_the_same_name_being_deleted() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Row", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "Row", "values": {"Row": "y"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "Row"})).unwrap();
    s.execute("variable.delete", &json!({"names": ["Row"]})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["name"], "Row", "the dataset is not a variable");
    assert_eq!(sets["active"], "Row", "the active dataset keeps its name");
}

/// Deleting art lets its bindings go, as it does for Asset Export's assets: a binding that
/// outlived its object would count as a skip in every dataset application and grow the file.
#[test]
fn deleted_art_lets_its_bindings_go() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y", "Show": false}})).unwrap();

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let vars = s.execute("variable.list", &json!({})).unwrap();
    let of = |name: &str| vars["variables"].as_array().map(|a| a.iter().find(|v| v["name"] == name).unwrap()["bindings"].as_u64().unwrap()).unwrap();
    assert_eq!(of("Name"), 0, "the deleted text object took its binding with it");
    assert_eq!(of("Show"), 1, "the rectangle is still bound");
    // Nothing stale is left for the application to skip.
    let v = s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)));
}

/// `deleted` counts what was deleted, not what was asked for.
#[test]
fn delete_reports_what_it_actually_removed() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "A", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "B", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "D"})).unwrap();
    assert_eq!(s.execute("variable.delete", &json!({"names": ["A"]})).unwrap()["deleted"], 1);
    assert_eq!(s.execute("variable.delete", &json!({"names": ["A"]})).unwrap()["deleted"], 0, "already gone");
    assert_eq!(s.execute("variable.delete", &json!({"names": ["A", "B"]})).unwrap()["deleted"], 1, "only B was left");
    assert_eq!(s.execute("dataset.delete", &json!({"names": ["D"]})).unwrap()["deleted"], 1);
    assert_eq!(s.execute("dataset.delete", &json!({"names": ["D"]})).unwrap()["deleted"], 0);
}

/// An object may be driven by several variables, so binding it again adds to what it has
/// instead of quietly dropping the earlier one.
#[test]
fn one_object_can_be_driven_by_several_variables() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Shown", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Badge", "kind": "visibility"})).unwrap();

    // A text object driven by a text variable and a visibility variable keeps both.
    assert_eq!(s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap()["bound"], 1);
    let v = s.execute("variable.bind", &json!({"variable": "Shown", "ids": [t.0]})).unwrap();
    assert_eq!((v["bound"].clone(), v["already"].clone()), (json!(1), json!([])), "Title is untouched");
    // A rectangle driven by a visibility variable as well as nothing else yet.
    s.execute("variable.bind", &json!({"variable": "Badge", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Title": "Hat", "Shown": true, "Badge": false}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(3), Some(0)), "every binding applied");
    assert_eq!(plain(&s, t), "Hat");
    assert!(s.doc().unwrap().doc.node(t).unwrap().visible);
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);

    let vars = s.execute("variable.list", &json!({})).unwrap();
    let of = |n: &str| vars["variables"].as_array().unwrap().iter().find(|v| v["name"] == n).unwrap()["bindings"].as_u64();
    assert_eq!((of("Title"), of("Shown"), of("Badge")), (Some(1), Some(1), Some(1)));

    // Binding again to one it already has is not a change, and says so.
    let v = s.execute("variable.bind", &json!({"variable": "Shown", "ids": [t.0]})).unwrap();
    assert_eq!((v["bound"].clone(), v["already"].clone()), (json!(0), json!([t.0])));
    // Unbinding one variable leaves the object's others alone.
    assert_eq!(s.execute("variable.unbind", &json!({"ids": [t.0], "variable": "Shown"})).unwrap()["unbound"], 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"][1]["bindings"], 1, "the other binding is still there");
    assert!(s.execute("variable.unbind", &json!({"ids": [t.0], "variable": "Ghost"})).is_err());

    // Deleting a variable drops only its own binding.
    s.execute("variable.delete", &json!({"names": ["Shown"]})).unwrap();
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"][0]["bindings"], 1, "Title still drives the text");
}

/// A type object holds one text variable: binding another text variable to it is refused, the
/// error names the one it has, and nothing is bound, not even the other objects of the call.
/// Variables of other kinds still share the object.
#[test]
fn a_type_object_holds_one_text_variable() {
    let mut s = session();
    let t = text(&mut s, "x");
    let u = text(&mut s, "y");
    for (name, kind) in [("Title", "text"), ("Price", "text"), ("Shown", "visibility")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    let bindings = |s: &Session, name: &str| s.doc().unwrap().doc.variables.objects_of(name);

    let e = s.execute("variable.bind", &json!({"variable": "Price", "ids": [u.0, t.0]})).unwrap_err().to_string();
    assert!(e.contains("`variable.bind`") && e.contains(&format!("node {} already has the text variable `Title`", t.0)), "{e}");
    assert_eq!((bindings(&s, "Title"), bindings(&s, "Price")), (vec![t], vec![]), "nothing was bound");
    // The same variable again is not a second one, and another type object takes Price.
    assert_eq!(s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap()["already"], json!([t.0]));
    s.execute("variable.bind", &json!({"variable": "Price", "ids": [u.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Shown", "ids": [t.0, u.0]})).unwrap();
    assert_eq!(bindings(&s, "Shown"), vec![t, u]);
    // After Title is unbound from it, the object takes Price.
    s.execute("variable.unbind", &json!({"ids": [t.0], "variable": "Title"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Price", "ids": [t.0]})).unwrap();
    assert_eq!(bindings(&s, "Price"), vec![t, u]);
}

/// Make Text Dynamic refuses type that already has a text variable and defines no variable;
/// Make Visibility Dynamic still binds it.
#[test]
fn make_text_dynamic_refuses_type_that_has_a_text_variable() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("variable.makeTextDynamic", &json!({})).unwrap();

    let e = s.execute("variable.makeTextDynamic", &json!({})).unwrap_err().to_string();
    assert!(e.contains("`variable.makeTextDynamic`") && e.contains(&format!("node {} already has the text variable `Alice`", t.0)), "{e}");
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().map(Vec::len), Some(1), "{vars}");
    let v = s.execute("variable.makeVisibilityDynamic", &json!({})).unwrap();
    assert_eq!(v["ids"], json!([t.0]));
}

/// With unbound type selected before type that has a text variable, Make Text Dynamic is still
/// refused: it defines no variable and binds neither object.
#[test]
fn make_text_dynamic_refuses_a_selection_where_a_later_object_has_a_text_variable() {
    let mut s = session();
    let u = text(&mut s, "Bob");
    let t = text(&mut s, "Alice");
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("variable.makeTextDynamic", &json!({})).unwrap();

    s.execute("select.set", &json!({"ids": [u.0, t.0]})).unwrap();
    let e = s.execute("variable.makeTextDynamic", &json!({})).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} already has the text variable `Alice`", t.0)), "{e}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.variables.variables.len(), 1, "no variable was defined");
    assert!(!doc.variables.bindings.contains_key(&u), "the unbound object stays unbound");
    assert_eq!(doc.variables.bindings[&t].iter().collect::<Vec<_>>(), ["Alice"]);
}

/// A document saved with two text variables on one type object opens with both bindings, and
/// applying a row still writes both, the later one defined last. Binding either again changes
/// nothing, and binding a third is refused with the first one named.
#[test]
fn a_document_with_two_text_variables_on_one_type_object_opens_unchanged() {
    let mut s = session();
    let t = text(&mut s, "x");
    let u = text(&mut s, "y");
    for name in ["Title", "Price", "Note"] {
        s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
    }
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables.bind(t, "Price");
    s.execute("dataset.new", &json!({"name": "D", "values": {"Title": "Hat", "Price": "9.99"}})).unwrap();
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();

    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "two.vectorcraft", "dataBase64": saved})).unwrap();
    let held: Vec<String> = o.doc().unwrap().doc.variables.bindings[&t].iter().cloned().collect();
    assert_eq!(held, ["Price", "Title"]);
    let v = o.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!(v["applied"], json!(2), "{v}");
    assert_eq!(plain(&o, t), "9.99");
    for name in ["Title", "Price"] {
        let v = o.execute("variable.bind", &json!({"variable": name, "ids": [t.0, u.0]})).unwrap();
        assert_eq!((&v["bound"], &v["already"]), (&json!(1), &json!([t.0])), "{name}: {v}");
        o.execute("edit.undo", &json!({})).unwrap();
    }
    let e = o.execute("variable.bind", &json!({"variable": "Note", "ids": [t.0]})).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} already has the text variable `Title`", t.0)), "{e}");
}

/// `unbound` counts what was actually dropped, like `variable.delete` does.
#[test]
fn unbind_reports_what_it_actually_removed() {
    let mut s = session();
    let t = text(&mut s, "x");
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Price", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Price", "ids": [t.0]})).unwrap();
    assert_eq!(s.execute("variable.unbind", &json!({"ids": [t.0], "variable": "Title"})).unwrap()["unbound"], 1);
    assert_eq!(s.execute("variable.unbind", &json!({"ids": [t.0], "variable": "Title"})).unwrap()["unbound"], 0, "already gone");
    // Without `variable` the object's last binding goes and the entry with it.
    assert_eq!(s.execute("variable.unbind", &json!({"ids": [t.0]})).unwrap()["unbound"], 1);
    assert_eq!(s.execute("variable.unbind", &json!({"ids": [t.0]})).unwrap()["unbound"], 0);
    // An object with no binding left is not kept as an empty set.
    let v: Value = serde_json::from_str(&serde_json::to_string(&s.doc().unwrap().doc).unwrap()).unwrap();
    assert!(v["variables"].get("bindings").is_none_or(|v| v == &json!({})), "{v}");
}

/// Locked type takes no new text variable binding, and a row leaves its text alone.
#[test]
fn locked_art_is_neither_bound_nor_rewritten() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y", "Show": false}})).unwrap();

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    assert!(s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).is_err(), "locked art takes no new binding");
    // The bindings made before the lock still count, and the application skips the locked art.
    let v = s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(1)));
    assert_eq!(plain(&s, t), "x", "the locked text was left alone");
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible, "the unlocked rectangle still applied");
}

/// The art on a locked artboard acts as locked art: a data set skips it, Update Data Set reads
/// nothing from it, and it takes no new binding. Unlocking the artboard lets the data set rewrite it.
#[test]
fn art_on_a_locked_artboard_is_neither_bound_nor_rewritten() {
    let mut s = session();
    let t = NodeId(s.execute("text.create", &json!({"x": 2050, "y": 50, "text": "cat"})).unwrap()["id"].as_u64().unwrap());
    let fresh = NodeId(s.execute("text.create", &json!({"x": 2100, "y": 100, "text": "new"})).unwrap()["id"].as_u64().unwrap());
    let r = rect(&mut s);
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Box", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Box", "ids": [r.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "A"})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob", "Show": false, "Box": false}})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();

    let e = s.execute("variable.bind", &json!({"variable": "Name", "ids": [fresh.0]})).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} is on a locked artboard", fresh.0)), "{e}");
    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(2)), "{v}");
    assert_eq!(plain(&s, t), "cat", "the text on the locked artboard was left alone");
    assert!(s.doc().unwrap().doc.node(t).unwrap().visible, "and still shows");
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible, "the rectangle off it applied");
    // Update Data Set keeps the row's values for the art it can't read.
    let v = s.execute("dataset.update", &json!({})).unwrap();
    assert_eq!(v["values"], 1, "{v}");
    let row = s.doc().unwrap().doc.variables.dataset("B").unwrap().values.clone();
    assert_eq!(row.get("Name"), Some(&vectorcraft_doc::DataValue::Text("Bob".into())));
    assert_eq!(row.get("Show"), Some(&vectorcraft_doc::DataValue::Visible(false)));

    s.execute("artboard.setProps", &json!({"index": 1, "locked": false})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(3), Some(0)), "{v}");
    assert_eq!(plain(&s, t), "Bob");
}

/// A locked artboard elsewhere in the document does not stop threaded type on an unlocked artboard
/// from having its whole story rewritten, and type on the locked artboard is still left alone.
#[test]
fn threaded_type_on_an_unlocked_artboard_is_rewritten_beside_a_locked_artboard() {
    let (mut s, a, b, story) = threaded(200);
    let far = NodeId(s.execute("text.create", &json!({"x": 2050, "y": 50, "text": "cat"})).unwrap()["id"].as_u64().unwrap());
    s.execute("artboard.new", &json!({"x": 2000, "y": 0, "width": 400, "height": 400})).unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Tail", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Tail", "ids": [far.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob", "Tail": "dog"}})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(1)), "{v}");
    assert_eq!((plain(&s, a), plain(&s, b)), ("Bob".to_string(), String::new()), "the whole story was rewritten");
    assert_eq!(plain(&s, far), "cat", "the text on the locked artboard was left alone");
    assert!(!story.is_empty());
}

/// Binding fails for locked art and for art in a hidden or locked group or layer, and the
/// error names which of the three applies.
#[test]
fn binding_errors_say_whether_a_layer_or_group_is_hidden_or_locked() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    let layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    let bind = |s: &mut Session| s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap_err().to_string();

    s.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
    let e = bind(&mut s);
    assert!(e.contains(&format!("node {} is in a hidden group or layer", t.0)), "{e}");
    s.execute("layer.setProps", &json!({"id": layer.0, "visible": true})).unwrap();

    s.execute("select.set", &json!({"ids": [t.0, r.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let e = bind(&mut s);
    assert!(e.contains(&format!("node {} is in a hidden group or layer", t.0)), "{e}");
    s.execute("object.showAll", &json!({})).unwrap();

    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    let e = bind(&mut s);
    assert!(e.contains(&format!("node {} is in a locked group or layer", t.0)), "{e}");
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": false})).unwrap();

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let e = bind(&mut s);
    assert!(e.contains(&format!("node {} is locked", t.0)), "{e}");
}

/// A visibility variable binds a locked layer and a locked object inside a locked group, and a row
/// hides and shows them in one undo step without unlocking them. List, Capture and Update Data Set
/// read whether they show.
#[test]
fn a_visibility_variable_shows_and_hides_locked_art() {
    let mut s = session();
    let badge = rect(&mut s);
    let other = rect(&mut s);
    let g = group(&mut s, &[badge, other]);
    let layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    rect(&mut s);
    s.execute("object.setProps", &json!({"ids": [badge.0], "locked": true})).unwrap();
    s.execute("object.setProps", &json!({"ids": [g.0], "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    s.execute("variable.define", &json!({"name": "Layer", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Badge", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Layer", "ids": [layer.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Badge", "ids": [badge.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Shown", "values": {"Layer": true, "Badge": true}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Hidden", "values": {"Layer": false, "Badge": false}})).unwrap();
    let shows = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().visible;
    let locked = |s: &Session| [layer, g, badge].iter().all(|id| s.doc().unwrap().doc.node(*id).unwrap().locked);

    let v = s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    assert!(!shows(&s, layer) && !shows(&s, badge), "the row hides the locked layer and the locked object");
    assert!(locked(&s), "the row leaves the locks as they were");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let matching: Vec<&Value> = sets["datasets"].as_array().unwrap().iter().filter(|d| d["matches"] == json!(true)).map(|d| &d["name"]).collect();
    assert_eq!(matching, [&json!("Hidden")], "List reads the locked art: {sets}");
    assert_eq!(s.execute("dataset.capture", &json!({"name": "Captured"})).unwrap()["values"], 2);
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][2]["values"], json!({"Badge": {"visible": false}, "Layer": {"visible": false}}), "{sets}");

    // Undo puts back what the row hid.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(shows(&s, layer) && shows(&s, badge), "undo shows them again");

    let v = s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!(v["applied"], 2, "{v}");
    let v = s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    assert!(shows(&s, layer) && shows(&s, badge), "the row shows them");
    assert!(locked(&s));

    // Update writes the locked layer's visibility into the active row.
    s.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
    let v = s.execute("dataset.update", &json!({})).unwrap();
    assert_eq!((v["values"].clone(), v["left"].clone()), (json!(2), json!([])), "{v}");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Badge": {"visible": true}, "Layer": {"visible": false}}), "{sets}");
}

/// Text and graph variables refuse locked art and art in a locked layer. A visibility variable is
/// refused for art on a hidden layer that is also locked, and the error says the art is in a hidden
/// group or layer.
#[test]
fn locked_art_refuses_text_and_graph_variables_and_a_hidden_layer_refuses_visibility() {
    let mut s = session();
    let layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("object.setProps", &json!({"ids": [r.0], "locked": true})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    let bind = |s: &mut Session, var: &str, id: NodeId| s.execute("variable.bind", &json!({"variable": var, "ids": [id.0]}));

    let e = bind(&mut s, "Name", t).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} is in a locked group or layer", t.0)), "{e}");
    let e = bind(&mut s, "Chart", r).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} is locked", r.0)), "{e}");
    bind(&mut s, "Show", t).unwrap();
    assert!(s.doc().unwrap().doc.variables.objects_of("Name").is_empty());

    s.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
    let e = bind(&mut s, "Show", r).unwrap_err().to_string();
    assert!(e.contains(&format!("node {} is in a hidden group or layer", r.0)), "{e}");
    // The hidden layer's own visibility is what the variable drives.
    bind(&mut s, "Show", layer).unwrap();
}

/// Make Text Dynamic / Make Visibility Dynamic: what the panel's buttons run. One step from a
/// selection to a bound variable, named after what it drives.
#[test]
fn making_a_selection_dynamic_names_and_binds_it() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    let v = s.execute("variable.makeTextDynamic", &json!({})).unwrap();
    assert_eq!(v["name"], "Alice", "named after the text it drives");
    assert_eq!(v["ids"], json!([t.0]));

    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let v = s.execute("variable.makeVisibilityDynamic", &json!({})).unwrap();
    assert_eq!(v["kind"], "visibility");

    // Type with the same name takes a number rather than colliding with the first variable.
    let twin = text(&mut s, "Alice");
    s.execute("select.set", &json!({"ids": [twin.0]})).unwrap();
    let again = s.execute("variable.makeTextDynamic", &json!({})).unwrap();
    assert_eq!(again["name"], "Alice 2");
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().map(Vec::len), Some(3));

    // Nothing selected, art that can't take the kind, and locked art are errors.
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("variable.makeTextDynamic", &json!({})).is_err());
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    assert!(s.execute("variable.makeTextDynamic", &json!({})).is_err(), "a rectangle is not type");
}

/// Make Text Dynamic reports its errors under its own command id.
#[test]
fn make_dynamic_errors_name_the_command() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("select.set", &json!({"ids": [t.0, r.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let e = s.execute("variable.makeTextDynamic", &json!({})).unwrap_err().to_string();
    assert!(e.contains("`variable.makeTextDynamic`") && e.contains("is not type"), "{e}");
}

/// Lock Variables refuses defining, deleting and renaming variables, Make … Dynamic included,
/// while binding, unbinding and the dataset commands still run (an import that would define a
/// variable is refused; see `locked_variables_refuse_header_cells_that_define_variables`).
#[test]
fn locked_variables_refuse_new_deleted_and_renamed_variables() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["locked"], false);
    assert_eq!(s.execute("variable.lock", &json!({})).unwrap()["locked"], true, "without `locked` it toggles");
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["locked"], true);

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    for (cmd, p) in [
        ("variable.define", json!({"name": "Other", "kind": "text"})),
        ("variable.delete", json!({"names": ["Name"]})),
        ("variable.rename", json!({"name": "Name", "newName": "Renamed"})),
        ("variable.makeTextDynamic", json!({})),
        ("variable.makeVisibilityDynamic", json!({})),
    ] {
        let e = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(&e, EngineError::Disabled(_, why) if why == "variables are locked"), "{cmd}: {e}");
    }
    let names = |s: &mut Session| {
        s.execute("variable.list", &json!({})).unwrap()["variables"].as_array().unwrap().iter().map(|v| v["name"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(names(&mut s), [json!("Name"), json!("Show")], "the variables are as they were");

    // Binding and unbinding still work, and so do the datasets.
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("variable.unbind", &json!({"ids": [r.0], "variable": "Show"})).unwrap();
    s.execute("dataset.capture", &json!({})).unwrap();
    s.execute("dataset.new", &json!({"name": "Bob", "values": {"Name": "Bob"}})).unwrap();
    s.execute("dataset.import", &json!({"csv": "Name\nCarol\n"})).unwrap();
    s.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();
    assert_eq!(plain(&s, t), "Carol");

    // Unlocking lets a variable be defined again; `locked` sets the state rather than toggling.
    assert_eq!(s.execute("variable.lock", &json!({"locked": false})).unwrap()["locked"], false);
    assert_eq!(s.execute("variable.lock", &json!({"locked": false})).unwrap()["locked"], false);
    s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
}

/// `variable.lock`'s params text names the dataset command it refuses: an import whose header
/// would define a variable.
#[test]
fn the_lock_params_text_names_the_refused_import() {
    let params = cmd::find_command("variable.lock").unwrap().params;
    assert!(params.contains("the dataset commands still run, except a dataset.import whose header would define a variable"), "{params}");
}

/// Locking is an undo step only when it changes the state, and the lock is saved with the
/// document: a file saved locked opens locked, and a file without the key opens unlocked.
#[test]
fn the_variables_lock_is_an_undo_step_and_is_saved() {
    let mut s = session();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    assert_eq!(steps(&s), before + 1);
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    assert_eq!(steps(&s), before + 1, "locking locked variables is not a step");
    assert!(s.doc().unwrap().is_dirty());

    let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    assert!(vectorcraft_format::load(&saved).unwrap().variables.locked, "a document saved locked opens locked");
    let mut v: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(v["document"]["variables"]["locked"], true);
    v["document"]["variables"].as_object_mut().unwrap().remove("locked");
    assert!(!vectorcraft_format::load(&serde_json::to_vec(&v).unwrap()).unwrap().variables.locked, "a file without the key opens unlocked");

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().doc.variables.locked, "undo unlocks");
    let v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert!(v["document"].get("variables").is_none_or(|v| v.get("locked").is_none()), "unlocked variables write no key: {v}");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.variables.locked, "redo locks again");
}

/// Capture Data Set records what the art holds now, which is how rows are made — the art is
/// edited and captured, rather than the values typed.
#[test]
fn capturing_records_what_the_art_holds_now() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();

    let v = s.execute("dataset.capture", &json!({})).unwrap();
    assert_eq!((v["name"].clone(), v["values"].clone()), (json!("Data Set 1"), json!(2)));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"]["Name"], json!({"text": "Alice"}));
    assert_eq!(sets["datasets"][0]["values"]["Show"], json!({"visible": true}));
    assert_eq!(sets["active"], "Data Set 1");

    // Change the art, capture again: a second row, and the first still matches its own text.
    s.execute("text.editRange", &json!({"id": t.0, "insert": "Bob"})).unwrap();
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["datasets"][0]["matches"], json!(false), "the art moved on");
    s.execute("dataset.capture", &json!({})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][1]["name"], "Data Set 2");
    assert_eq!(sets["datasets"][1]["values"]["Name"], json!({"text": "Bob"}));
    assert_eq!(sets["datasets"][0]["matches"], json!(false), "row 1 still describes the old text");

    // A named capture, and a name that is taken is an error rather than a second row.
    s.execute("dataset.capture", &json!({"name": "Winter"})).unwrap();
    assert!(s.execute("dataset.capture", &json!({"name": "Winter"})).is_err());

    // Nothing bound is nothing to capture.
    let mut empty = session();
    empty.execute("variable.define", &json!({"name": "V", "kind": "text"})).unwrap();
    assert!(empty.execute("dataset.capture", &json!({})).is_err());
}

/// Update Data Set writes the art's current values into the row that is active.
#[test]
fn updating_writes_the_art_into_the_active_row() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();

    // No active row yet: say so rather than quietly writing into some other one.
    assert!(s.execute("dataset.update", &json!({})).is_err());
    s.execute("dataset.capture", &json!({})).unwrap();
    s.execute("text.editRange", &json!({"id": t.0, "insert": "Bob"})).unwrap();
    let v = s.execute("dataset.update", &json!({})).unwrap();
    assert_eq!((v["name"].clone(), v["values"].clone()), (json!("Data Set 1"), json!(1)));
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["datasets"][0]["matches"], json!(true));
    // One undo step puts the row back as it was.
    s.execute("text.editRange", &json!({"id": t.0, "insert": "Caz"})).unwrap();
    s.execute("dataset.update", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "Caz");
}

/// Update Data Set writes only the variables the active row holds, so a row that sets some of
/// them still leaves the others alone when it is selected again. `all: true` adds the rest.
#[test]
fn updating_writes_only_the_variables_the_row_holds() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Client", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Client", "ids": [t.0]})).unwrap();
    s.execute("variable.define", &json!({"name": "Badge", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Badge", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Badge off", "values": {"Badge": false}})).unwrap();
    s.execute("dataset.select", &json!({"name": "Badge off"})).unwrap();

    s.execute("text.editRange", &json!({"id": t.0, "insert": "Typed by hand"})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r.0], "visible": true})).unwrap();
    let v = s.execute("dataset.update", &json!({})).unwrap();
    assert_eq!((v["values"].clone(), v["left"].clone()), (json!(1), json!(["Client"])), "{v}");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Badge": {"visible": true}}), "{sets}");

    // `all: true` adds every variable the art reports a value for.
    let v = s.execute("dataset.update", &json!({"all": true})).unwrap();
    assert_eq!((v["values"].clone(), v["left"].clone()), (json!(2), json!([])), "{v}");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"]["Client"], json!({"text": "Typed by hand"}), "{sets}");
}

/// A text variable whose object is locked reports no value, so Update keeps the row's value for it
/// rather than dropping it from the row.
#[test]
fn updating_keeps_a_value_the_art_does_not_report() {
    let mut s = session();
    let t = text(&mut s, "First");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Label", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Label", "ids": [t.0]})).unwrap();
    s.execute("variable.define", &json!({"name": "Mark", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Mark", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Row", "values": {"Label": "Second", "Mark": true}})).unwrap();
    s.execute("dataset.select", &json!({"name": "Row"})).unwrap();

    s.execute("object.setProps", &json!({"ids": [t.0], "locked": true})).unwrap();
    s.execute("object.setProps", &json!({"ids": [r.0], "visible": false})).unwrap();
    for params in [json!({}), json!({"all": true})] {
        let v = s.execute("dataset.update", &params).unwrap();
        assert_eq!((v["values"].clone(), v["left"].clone()), (json!(1), json!(["Label"])), "{params}: {v}");
        let sets = s.execute("dataset.list", &json!({})).unwrap();
        assert_eq!(sets["datasets"][0]["values"], json!({"Label": {"text": "Second"}, "Mark": {"visible": false}}), "{params}: {sets}");
    }
}

/// With every bound object locked, Update keeps the whole row and adds no undo step, and
/// Capture says the bound objects report no value rather than asking for a binding.
#[test]
fn updating_with_every_bound_object_locked_keeps_the_row() {
    let mut s = session();
    let t = text(&mut s, "First");
    s.execute("variable.define", &json!({"name": "Label", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Label", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Row", "values": {"Label": "Second"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "Row"})).unwrap();
    s.execute("object.setProps", &json!({"ids": [t.0], "locked": true})).unwrap();

    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    for params in [json!({}), json!({"all": true})] {
        let v = s.execute("dataset.update", &params).unwrap();
        assert_eq!((v["values"].clone(), v["left"].clone()), (json!(0), json!(["Label"])), "{params}: {v}");
        let sets = s.execute("dataset.list", &json!({})).unwrap();
        assert_eq!(sets["datasets"][0]["values"], json!({"Label": {"text": "Second"}}), "{params}: {sets}");
    }
    assert_eq!(steps(&s), before, "an update that writes nothing is not a step");

    let e = s.execute("dataset.capture", &json!({})).unwrap_err().to_string();
    assert!(e.contains("no bound object reports a value"), "{e}");
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["datasets"].as_array().unwrap().len(), 1);

    // With nothing bound at all, both still ask for a binding.
    s.execute("variable.unbind", &json!({"ids": [t.0]})).unwrap();
    for cmd in ["dataset.update", "dataset.capture"] {
        let e = s.execute(cmd, &json!({})).unwrap_err().to_string();
        assert!(e.contains("bind something to a variable first"), "{cmd}: {e}");
    }
}

/// A variable defined after a row was captured stays out of that row on Update, and joins it
/// with `all: true`.
#[test]
fn a_variable_defined_after_a_row_joins_it_only_with_all() {
    let mut s = session();
    let name = text(&mut s, "First job");
    let note = text(&mut s, "First note");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [name.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Job 1"})).unwrap();
    s.execute("variable.define", &json!({"name": "Note", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Note", "ids": [note.0]})).unwrap();

    s.execute("text.editRange", &json!({"id": name.0, "insert": "Second job"})).unwrap();
    let v = s.execute("dataset.update", &json!({})).unwrap();
    assert_eq!((v["values"].clone(), v["left"].clone()), (json!(1), json!(["Note"])), "{v}");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "Second job"}}), "{sets}");

    s.execute("dataset.update", &json!({"all": true})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "Second job"}, "Note": {"text": "First note"}}), "{sets}");
}

/// Renaming carries the variable's bindings and its values in every row with it — a name is
/// how a variable is referred to, so leaving the old one behind would orphan both.
#[test]
fn renaming_carries_the_bindings_and_values_with_it() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "Bob"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "D"})).unwrap();

    s.execute("variable.rename", &json!({"name": "Name", "newName": "Title"})).unwrap();
    assert_eq!(plain(&s, t), "Bob", "the row still applied");
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["datasets"][0]["values"]["Title"], json!({"text": "Bob"}));
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!((vars["variables"][0]["name"].clone(), vars["variables"][0]["bindings"].clone()), (json!("Title"), json!(1)));

    // Renaming a dataset keeps it active and keeps its values.
    s.execute("dataset.rename", &json!({"name": "D", "newName": "Row 1"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!((sets["active"].clone(), sets["datasets"][0]["name"].clone()), (json!("Row 1"), json!("Row 1")));

    // Taken and missing names are errors.
    s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
    assert!(s.execute("variable.rename", &json!({"name": "Title", "newName": "Other"})).is_err());
    assert!(s.execute("variable.rename", &json!({"name": "Ghost", "newName": "X"})).is_err());
    assert!(s.execute("dataset.rename", &json!({"name": "Ghost", "newName": "X"})).is_err());
    // A dataset and a variable are separate namespaces: a dataset may take a variable's name,
    // and a variable may take a dataset's.
    s.execute("dataset.rename", &json!({"name": "Row 1", "newName": "Title"})).unwrap();
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["active"], "Title");
    s.execute("dataset.new", &json!({"name": "Taken"})).unwrap();
    assert!(s.execute("dataset.rename", &json!({"name": "Title", "newName": "Taken"})).is_err());
}

/// Renaming a name that does not exist onto one that does reports the missing name, the same
/// error a rename to a free name gives.
#[test]
fn renaming_a_missing_name_onto_a_taken_one_reports_the_missing_name() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "A", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A"})).unwrap();

    let e = s.execute("variable.rename", &json!({"name": "Nope", "newName": "A"})).unwrap_err().to_string();
    assert!(e.contains("no variable named `Nope`"), "{e}");
    let e = s.execute("dataset.rename", &json!({"name": "Nope", "newName": "A"})).unwrap_err().to_string();
    assert!(e.contains("no dataset named `Nope`"), "{e}");
}

/// Variable Options changes a variable's kind: the objects that can't hold the new kind are
/// unbound, the ones that can (locked ones too) stay bound, every value of the old kind goes, and
/// the change is one undo step.
#[test]
fn variable_options_changes_the_kind_and_unbinds_what_cant_hold_it() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    let other = text(&mut s, "Held");
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [t.0, r.0, other.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [other.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Show": false, "Title": "Bob"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Show": true}})).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);

    let v = s.execute("variable.rename", &json!({"name": "Show", "kind": "text"})).unwrap();
    // The rectangle isn't type, and the other type object already has the text variable Title.
    assert_eq!(v["unbound"], json!([r.0, other.0]));
    assert_eq!((v["name"].clone(), v["kind"].clone(), v["droppedValues"].clone()), (json!("Show"), json!("text"), json!(2)));
    assert_eq!(steps(&s), before + 1, "one undo step");
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!(vars.objects_of("Show"), [t], "the locked type object stays bound");
    assert_eq!(vars.objects_of("Title"), [other], "the other variable keeps its binding");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!((sets["datasets"][0]["values"].clone(), sets["datasets"][1]["values"].clone()), (json!({"Title": {"text": "Bob"}}), json!({})));

    s.execute("edit.undo", &json!({})).unwrap();
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!(vars.variable("Show").map(|v| v.kind), Some(vectorcraft_doc::VariableKind::Visibility));
    assert_eq!(vars.objects_of("Show"), [t, r, other]);
    assert_eq!(vars.dataset("A").and_then(|d| d.values.get("Show")), Some(&vectorcraft_doc::DataValue::Visible(false)));

    // A new name and a new kind together are one undo step, and every visibility binding stays.
    s.execute("variable.rename", &json!({"name": "Title", "newName": "Heading", "kind": "visibility"})).unwrap();
    assert_eq!(steps(&s), before + 1, "one step after the undo");
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!(
        (vars.variable("Heading").map(|v| v.kind), vars.objects_of("Heading")),
        (Some(vectorcraft_doc::VariableKind::Visibility), vec![other])
    );
    // An image variable keeps only image objects.
    let v = s.execute("variable.rename", &json!({"name": "Show", "kind": "image"})).unwrap();
    assert_eq!(v["unbound"], json!([t.0, r.0, other.0]));
}

/// Variable Options with the variable's own name and kind changes nothing and adds no undo step;
/// a bad kind, a taken name, no change asked for and locked variables are refused.
#[test]
fn variable_options_refuses_bad_params_and_skips_a_change_that_changes_nothing() {
    let mut s = session();
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    for p in [
        json!({"name": "Show", "newName": "Show"}),
        json!({"name": "Show", "kind": "visibility"}),
        json!({"name": "Show", "newName": "Show", "kind": "visible"}),
    ] {
        let v = s.execute("variable.rename", &p).unwrap();
        assert_eq!((v["unbound"].clone(), v["droppedValues"].clone()), (json!([]), json!(0)), "{p}");
        assert_eq!(steps(&s), before, "{p}: no undo step");
    }
    for (p, want) in [
        (json!({"name": "Show", "kind": "unknown"}), "`kind` must be"),
        (json!({"name": "Show", "kind": "number"}), "`kind` must be"),
        (json!({"name": "Show", "kind": 1}), "`kind` must be"),
        (json!({"name": "Show", "newName": "New", "kind": null}), "`kind` must be"),
        (json!({"name": "Show", "newName": null, "kind": "text"}), "missing `newName`"),
        (json!({"name": "Show", "newName": " ", "kind": "text"}), "missing `newName`"),
        (json!({"name": "Show"}), "missing `newName` or `kind`"),
        (json!({"name": "Show", "newName": "Other", "kind": "text"}), "already exists"),
        (json!({"name": "Ghost", "kind": "text"}), "no variable named `Ghost`"),
    ] {
        let e = s.execute("variable.rename", &p).unwrap_err().to_string();
        assert!(e.contains(want), "{p}: {e}");
    }
    // A rename alone carries a value that doesn't fit the kind, as a file may hold one.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc)
        .variables
        .datasets
        .push(vectorcraft_doc::DataSet { name: "Odd".into(), values: [("Show".to_string(), vectorcraft_doc::DataValue::Text("x".into()))].into() });
    s.execute("variable.rename", &json!({"name": "Show", "newName": "Shown"})).unwrap();
    let odd = s.doc().unwrap().doc.variables.dataset("Odd").and_then(|d| d.values.get("Shown")).cloned();
    assert_eq!(odd, Some(vectorcraft_doc::DataValue::Text("x".into())));
    s.execute("edit.undo", &json!({})).unwrap();
    // A kind change drops it, though it fits the new kind: nobody gave it for that kind.
    let v = s.execute("variable.rename", &json!({"name": "Show", "kind": "text"})).unwrap();
    assert_eq!(v["droppedValues"], 1);
    assert!(s.doc().unwrap().doc.variables.dataset("Odd").is_some_and(|d| d.values.is_empty()));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    assert!(s.execute("variable.rename", &json!({"name": "Show", "kind": "text"})).is_err(), "refused while the variables are locked");
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!((vars.variable("Show").map(|v| v.kind), vars.objects_of("Show")), (Some(vectorcraft_doc::VariableKind::Visibility), vec![r]));
}

/// `dataset.set` is how a value changes after the row exists: replacing it must not need the
/// dataset to be deleted and rebuilt (which loses its place in the list and the active one).
#[test]
fn dataset_set_replaces_the_row_and_reports_what_it_dropped() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y", "Show": false}})).unwrap();

    // The dataset keeps its place and stays active while its values change.
    let v = s.execute("dataset.set", &json!({"name": "D", "values": {"Name": "z"}})).unwrap();
    assert_eq!((v["values"].clone(), v["removed"].clone()), (json!(1), json!(["Show"])));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"].as_array().map(Vec::len), Some(1));
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "z"}}));

    s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    assert_eq!(plain(&s, t), "z");
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible, "`Show` has no value in this row now");

    // Errors are errors, not a silent rewrite of some other row.
    assert!(s.execute("dataset.set", &json!({"name": "Missing"})).is_err());
    assert!(s.execute("dataset.set", &json!({"name": "D", "values": {"Ghost": "z"}})).is_err());
    assert!(s.execute("dataset.set", &json!({"name": "D", "values": {"Show": "yes"}})).is_err());
    assert!(s.execute("dataset.set", &json!({"name": "D", "values": []})).is_err());
    // One step, so one undo puts the row back as it was.
    s.execute("dataset.set", &json!({"name": "D", "values": {"Name": "w"}})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(plain(&s, t), "z");
}

/// `newName` renames the row in the same step as its values change, and keeps it active.
#[test]
fn dataset_set_with_a_new_name_renames_the_row() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "y"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "E", "values": {"Name": "e"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "D"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();

    let v = s.execute("dataset.set", &json!({"name": "D", "newName": "Spring", "values": {"Name": "z"}})).unwrap();
    assert_eq!(v["name"], "Spring");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!((sets["datasets"][0]["name"].clone(), sets["active"].clone()), (json!("Spring"), json!("Spring")));
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "z"}}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");

    // Its own name is no rename; another row's name, or an empty one, is refused and changes nothing.
    s.execute("dataset.set", &json!({"name": "Spring", "newName": "Spring", "values": {"Name": "z"}})).unwrap();
    for bad in [json!("E"), json!(""), json!(3)] {
        assert!(s.execute("dataset.set", &json!({"name": "Spring", "newName": bad, "values": {"Name": "x"}})).is_err(), "{bad}");
    }
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "z"}}));
    assert_eq!(sets["datasets"][1]["values"], json!({"Name": {"text": "e"}}));

    // The set that changed nothing added no step: one undo takes the rename back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("dataset.list", &json!({})).unwrap()["active"], "D", "undo puts the name back");
}

#[test]
fn bad_variables_requests_are_errors_not_panics() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "N", "kind": "text"})).unwrap();
    for (cmd, params) in [
        ("variable.define", json!({})),
        ("variable.define", json!({"name": "", "kind": "text"})),
        ("variable.define", json!({"name": "N", "kind": "colour"})),
        ("variable.define", json!({"name": "N", "kind": "text"})),
        ("variable.delete", json!({})),
        ("variable.bind", json!({})),
        ("variable.bind", json!({"variable": "N"})),
        ("variable.bind", json!({"variable": "Missing", "ids": [1]})),
        ("dataset.new", json!({})),
        ("dataset.new", json!({"name": "D", "values": []})),
        ("dataset.new", json!({"name": "D", "values": {"N": 5}})),
        ("dataset.select", json!({"name": "Missing"})),
        ("dataset.next", json!({})),
    ] {
        assert!(s.execute(cmd, &params).is_err(), "{cmd} {params}");
    }
}

#[test]
fn highlight_selects_without_unbinding_and_deletes_leave_the_rest() {
    // The reviewer's regression case: two variables, two rows.
    let mut s = session();
    let a = text(&mut s, "Alice");
    let b = text(&mut s, "Bob");
    for (name, id) in [("Name", a), ("Other", b)] {
        s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": name, "ids": [id.0]})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "One", "values": {"Name": "Alice", "Other": "Bob"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Two", "values": {"Name": "A2", "Other": "B2"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "One"})).unwrap();

    // What a row click runs (highlight), then what Select Bound Object runs (select).
    s.execute("variable.highlight", &json!({"variable": "Name"})).unwrap();
    let bound: Vec<u64> = s.doc().unwrap().doc.variables.objects_of("Name").iter().map(|i| i.0).collect();
    s.execute("select.set", &json!({"ids": bound})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    // …and the binding is still there: selecting never unbinds.
    assert_eq!(s.doc().unwrap().doc.variables.objects_of("Name"), vec![a]);

    // Deleting one variable leaves the other; deleting the current dataset leaves the other.
    s.execute("variable.delete", &json!({"names": ["Name"]})).unwrap();
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().unwrap().len(), 1);
    assert_eq!(vars["variables"][0]["name"], "Other");
    s.execute("dataset.delete", &json!({"names": ["One"]})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"].as_array().unwrap().len(), 1);
    assert_eq!(sets["datasets"][0]["name"], "Two");
}

#[test]
fn highlight_follows_rename_and_clears_with_delete() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    assert!(s.execute("variable.highlight", &json!({"variable": "Missing"})).is_err(), "unknown names stay errors");
    let v = s.execute("variable.highlight", &json!({"variable": "Name"})).unwrap();
    assert_eq!(v["variable"], "Name");
    // The highlight names a variable, so the rename carries it along.
    s.execute("variable.rename", &json!({"name": "Name", "newName": "Title"})).unwrap();
    assert_eq!(s.doc().unwrap().variables_highlight.as_deref(), Some("Title"));
    // Empty clears it, and deleting the highlighted variable clears it too.
    s.execute("variable.highlight", &json!({})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none());
    s.execute("variable.highlight", &json!({"variable": "Title"})).unwrap();
    s.execute("variable.delete", &json!({"names": ["Title"]})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none(), "a highlight of a deleted variable highlights nothing");
}

/// Undo of a rename takes the new name away, so the highlight that followed the rename goes
/// too: a variable defined later under that name is not highlighted, and Delete without names
/// does not delete it.
#[test]
fn undoing_a_rename_clears_the_highlight_of_the_new_name() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "A", "kind": "text"})).unwrap();
    s.execute("variable.highlight", &json!({"variable": "A"})).unwrap();
    s.execute("variable.rename", &json!({"name": "A", "newName": "B"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none());
    s.execute("variable.define", &json!({"name": "B", "kind": "visibility"})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none(), "B was never clicked");
    assert!(s.execute("variable.delete", &json!({})).is_err(), "no variable highlighted");
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().unwrap().len(), 2);
}

/// Undo of New Variable, Redo of Delete Variables and a canceled undo group each leave the
/// highlighted name undefined, and the highlight goes with it.
#[test]
fn undo_redo_and_a_canceled_group_clear_a_highlight_of_a_variable_they_remove() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "N", "kind": "text"})).unwrap();
    s.execute("variable.highlight", &json!({"variable": "N"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none(), "undo of New Variable");

    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("variable.delete", &json!({"names": ["N"]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("variable.highlight", &json!({"variable": "N"})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().variables_highlight.is_none(), "redo of Delete Variables");

    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("variable.define", &json!({"name": "G", "kind": "text"})).unwrap();
    s.execute("variable.highlight", &json!({"variable": "G"})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert!(s.doc().unwrap().doc.variables.variable("G").is_none(), "the cancel took G back");
    assert!(s.doc().unwrap().variables_highlight.is_none(), "a canceled undo group");
}

/// A row that hides an object must be able to show it again, and hiding it on the artboard
/// (as the Layers panel does) is what a capture records: a visibility variable reads and
/// writes its object's own visibility, which therefore never makes the object off limits.
#[test]
fn a_hidden_object_comes_back_and_is_captured_hidden() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0, t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Shown", "values": {"Name": "Alice", "Show": true}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Hidden", "values": {"Name": "Bob", "Show": false}})).unwrap();

    s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);
    let v = s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_eq!(v["skipped"], json!(0), "{v}");
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible, "the row shows it again");
    assert_eq!(plain(&s, t), "Alice", "and rewrites the text of the object it had hidden");

    // Hidden on the artboard, then captured: the row says hidden, and it matches the art.
    s.execute("select.set", &json!({"ids": [t.0, r.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Captured"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let captured = sets["datasets"].as_array().unwrap().iter().find(|d| d["name"] == "Captured").unwrap().clone();
    assert_eq!(captured["values"]["Show"], json!({"visible": false}), "{captured}");
    assert_eq!(captured["matches"], json!(true));

    // A hidden object can still be bound by id.
    s.execute("variable.define", &json!({"name": "More", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "More", "ids": [r.0]})).unwrap();
}

/// A row selected while a layer is hidden rewrites the type on it and applies its other values,
/// and leaves the layer hidden: showing the layer shows that row's text. On a layer that is locked
/// as well as hidden, the type keeps its text and the row's visibility value applies.
#[test]
fn a_row_rewrites_type_on_a_hidden_layer_but_not_on_a_locked_one() {
    let mut s = session();
    let layer = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Alice", "Show": true}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob", "Show": false}})).unwrap();
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();

    s.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(plain(&s, t), "Bob", "the type on the hidden layer holds the row's text");
    assert!(!doc.node(r).unwrap().visible, "the row's visibility value applies on the hidden layer");
    assert!(!doc.node(layer).unwrap().visible, "the row leaves the layer hidden");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let matching: Vec<&Value> = sets["datasets"].as_array().unwrap().iter().filter(|d| d["matches"] == json!(true)).map(|d| &d["name"]).collect();
    assert_eq!(matching, [&json!("B")], "only the row the hidden art holds matches: {sets}");
    s.execute("layer.setProps", &json!({"id": layer.0, "visible": true})).unwrap();
    assert_eq!(plain(&s, t), "Bob", "showing the layer shows the row's text");

    // Locked and hidden: the row skips the type, which keeps its text, and shows the rectangle.
    s.execute("layer.setProps", &json!({"id": layer.0, "visible": false, "locked": true})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(1)), "{v}");
    assert_eq!(plain(&s, t), "Bob", "the type on the locked layer keeps its text");
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible, "the row's visibility value applies on the locked layer");
}

/// Type inside a hidden group is rewritten too, and List and Capture Data Set read it.
#[test]
fn a_row_rewrites_type_in_a_hidden_group_and_capture_reads_it() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let other = rect(&mut s);
    let g = group(&mut s, &[t, other]);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Alice"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob"}})).unwrap();
    s.execute("object.setProps", &json!({"ids": [g.0], "visible": false})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)), "{v}");
    assert_eq!(plain(&s, t), "Bob");
    assert!(!s.doc().unwrap().doc.node(g).unwrap().visible, "the group stays hidden");

    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let matches: Vec<&Value> = sets["datasets"].as_array().unwrap().iter().map(|d| &d["matches"]).collect();
    assert_eq!(matches, [&json!(false), &json!(true)], "the art holds B's text, not A's: {sets}");
    let v = s.execute("dataset.capture", &json!({"name": "C"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][2]["values"], json!({"Name": {"text": "Bob"}}), "{v}: {sets}");
}

/// A row that hides selected objects deselects them, the key object included. Undo shows them
/// and selects them again with the key object.
#[test]
fn a_row_that_hides_selected_objects_deselects_them() {
    let mut s = session();
    let (r, q) = (rect(&mut s), rect(&mut s));
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Hidden", "values": {"Show": false}})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0, q.0]})).unwrap();
    s.execute("select.key", &json!({"id": r.0})).unwrap();

    s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![q], None), "r, the key object, is hidden");

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible);
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![r, q], Some(r)), "undo selects r again as the key object");
}

/// A row that shows or hides a group also sets the objects inside it in the same selection,
/// whichever variable was defined first.
#[test]
fn a_row_sets_the_objects_inside_a_group_it_shows_or_hides() {
    let mut s = session();
    let (inner, other) = (rect(&mut s), rect(&mut s));
    let g = group(&mut s, &[inner, other]);
    s.execute("variable.define", &json!({"name": "Inner", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Inner", "ids": [inner.0]})).unwrap();
    s.execute("variable.define", &json!({"name": "Set", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Set", "ids": [g.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Hidden", "values": {"Inner": false, "Set": false}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Shown", "values": {"Inner": true, "Set": true}})).unwrap();

    let v = s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    let v = s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(g).unwrap().visible && doc.node(inner).unwrap().visible, "the group and the object inside it show");
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let matching: Vec<&Value> = sets["datasets"].as_array().unwrap().iter().filter(|d| d["matches"] == json!(true)).map(|d| &d["name"]).collect();
    assert_eq!(matching, [&json!("Shown")], "{sets}");

    // With the inner object's variable defined last, a row that hides both still hides it.
    s.execute("variable.delete", &json!({"names": ["Inner"]})).unwrap();
    s.execute("variable.define", &json!({"name": "Inner", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Inner", "ids": [inner.0]})).unwrap();
    s.execute("dataset.set", &json!({"name": "Hidden", "values": {"Inner": false, "Set": false}})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.node(g).unwrap().visible && !doc.node(inner).unwrap().visible, "both are hidden");
}

/// A row writes the text of type inside a group that it shows or hides, whichever variable was
/// defined first.
#[test]
fn a_row_writes_type_inside_a_group_it_shows_or_hides() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let other = rect(&mut s);
    let g = group(&mut s, &[t, other]);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.define", &json!({"name": "Set", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Set", "ids": [g.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "Hidden", "values": {"Name": "Bob", "Set": false}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Shown", "values": {"Name": "Carol", "Set": true}})).unwrap();

    s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!(plain(&s, t), "Bob");
    let v = s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    assert_eq!(plain(&s, t), "Carol", "the text is written although the group started hidden");

    // With the text variable defined last, a row that hides the group still writes the text.
    s.execute("variable.delete", &json!({"names": ["Name"]})).unwrap();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.set", &json!({"name": "Hidden", "values": {"Name": "Bob", "Set": false}})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "Hidden"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(2), Some(0)), "{v}");
    assert_eq!(plain(&s, t), "Bob", "the text is written before the group is hidden");
    assert!(!s.doc().unwrap().doc.node(g).unwrap().visible);
}

/// Of two visibility variables on one object, the one defined later decides whether it shows.
#[test]
fn the_later_visibility_variable_on_an_object_wins() {
    let mut s = session();
    let r = rect(&mut s);
    for name in ["First", "Second"] {
        s.execute("variable.define", &json!({"name": name, "kind": "visibility"})).unwrap();
        s.execute("variable.bind", &json!({"variable": name, "ids": [r.0]})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "Hide", "values": {"First": true, "Second": false}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Show", "values": {"First": false, "Second": true}})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "Hide"})).unwrap();
    assert_eq!(v["applied"], json!(2), "{v}");
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);
    s.execute("dataset.select", &json!({"name": "Show"})).unwrap();
    assert!(s.doc().unwrap().doc.node(r).unwrap().visible);
}

/// Variables and datasets are separate namespaces: renaming a variable leaves a dataset of
/// the same name, and which dataset is active, alone.
#[test]
fn renaming_a_variable_leaves_a_dataset_of_the_same_name_active() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Title"})).unwrap();
    s.execute("variable.rename", &json!({"name": "Title", "newName": "Heading"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!((sets["active"].clone(), sets["datasets"][0]["name"].clone()), (json!("Title"), json!("Title")));
    s.execute("dataset.update", &json!({})).unwrap();
}

/// Without `names`, the deletes act on what the panel shows as current: the highlighted
/// variable and the active dataset (Window › Variables runs them with no params).
#[test]
fn deletes_without_names_take_the_highlight_and_the_active_dataset() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    for name in ["A", "B"] {
        s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
    }
    s.execute("variable.bind", &json!({"variable": "A", "ids": [t.0]})).unwrap();
    s.execute("dataset.capture", &json!({})).unwrap();
    s.execute("dataset.capture", &json!({})).unwrap();
    assert!(s.execute("variable.delete", &json!({})).is_err(), "nothing highlighted");

    s.execute("variable.highlight", &json!({"variable": "B"})).unwrap();
    assert_eq!(s.execute("variable.delete", &json!({})).unwrap()["deleted"], json!(1));
    let vars = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(vars["variables"].as_array().map(Vec::len), Some(1));
    assert_eq!(vars["variables"][0]["name"], "A");

    assert_eq!(s.execute("dataset.delete", &json!({})).unwrap()["deleted"], json!(1));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"].as_array().map(Vec::len), Some(1));
    assert_eq!(sets["datasets"][0]["name"], "Data Set 1");
    assert!(s.execute("dataset.delete", &json!({})).is_err(), "no active dataset left");
}

/// Ids and names from an agent are checked, never reinterpreted: an `ids` that isn't a list
/// of objects is an error rather than the selection, and names are trimmed and capped.
#[test]
fn ids_and_names_from_an_agent_are_checked() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "  Name  ", "kind": "text"})).unwrap();
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"][0]["name"], "Name");
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    for params in
        [json!({"variable": "Name", "ids": 5}), json!({"variable": "Name", "ids": [t.0, "x"]}), json!({"variable": "Name", "ids": [999_999]})]
    {
        assert!(s.execute("variable.bind", &params).is_err(), "{params}");
    }
    assert!(s.doc().unwrap().doc.variables.objects_of("Name").is_empty(), "nothing was bound");
    assert!(s.execute("variable.unbind", &json!({"ids": "all"})).is_err());
    assert!(s.execute("variable.define", &json!({"name": "x".repeat(256), "kind": "text"})).is_err());
    s.execute("variable.define", &json!({"name": "x".repeat(255), "kind": "text"})).unwrap();
    assert!(s.execute("variable.delete", &json!({"names": []})).is_err());
    assert!(s.execute("variable.delete", &json!({"names": [5]})).is_err());
}

/// Image variables swap the linked file and keep the object's bounds; capture records the path.
#[test]
fn image_datasets_swap_pixels_and_keep_bounds() {
    let dir = Folder::new("vars-image");
    let red_path = dir.file("red.png");
    let blue_path = dir.file("blue.png");
    write(&red_path, &png(40, 30, RED));
    write(&blue_path, &png(80, 60, BLUE));

    let mut s = session();
    let id = place(&mut s, &red_path);
    let before = bounds(&s, id);

    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [id.0]})).unwrap();
    // A text object can't take an image variable; a path must be a non-empty string.
    let t = text(&mut s, "x");
    assert!(s.execute("variable.bind", &json!({"variable": "Photo", "ids": [t.0]})).is_err());
    assert!(s.execute("dataset.new", &json!({"name": "B", "values": {"Photo": ""}})).is_err());
    assert!(s.execute("dataset.new", &json!({"name": "B", "values": {"Photo": true}})).is_err());

    s.execute("dataset.new", &json!({"name": "Blue", "values": {"Photo": blue_path}})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "Blue"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)));
    assert_eq!(image(&s, id).link.as_ref().map(|l| l.path.as_str()), Some(blue_path.as_str()));
    assert_eq!(bounds(&s, id), before, "bounds stay when the file swaps");

    // Capture records the path the art holds now; a missing file is skipped, not an abort.
    s.execute("dataset.capture", &json!({"name": "Now"})).unwrap();
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    let now = sets["datasets"].as_array().unwrap().iter().find(|d| d["name"] == "Now").unwrap();
    assert_eq!(now["values"]["Photo"], json!({"image": blue_path}));

    let gone = dir.file("gone.png");
    s.execute("dataset.new", &json!({"name": "Missing", "values": {"Photo": gone}})).unwrap();
    let skip = s.execute("dataset.select", &json!({"name": "Missing"})).unwrap();
    assert_eq!((skip["applied"].as_u64(), skip["skipped"].as_u64()), (Some(0), Some(1)));
    assert_eq!(image(&s, id).link.as_ref().map(|l| l.path.as_str()), Some(blue_path.as_str()));

    // Make Image Dynamic: one step from a selection to a bound image variable.
    let id2 = place(&mut s, &red_path);
    s.execute("select.set", &json!({"ids": [id2.0]})).unwrap();
    let made = s.execute("variable.makeImageDynamic", &json!({})).unwrap();
    assert_eq!(made["kind"], "image");
    assert_eq!(made["ids"], json!([id2.0]));
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    assert!(s.execute("variable.makeImageDynamic", &json!({})).is_err(), "type is not an image");
}

/// A text value with commas, quotes and line breaks comes back from the exported CSV as it went out.
#[test]
fn datasets_csv_keeps_line_breaks_in_quoted_cells() {
    let mut s = session();
    let t = text(&mut s, "One");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    let value = "Line one, \"quoted\"\nLine two";
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": value}})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let sets = &s.doc().unwrap().doc.variables.datasets;
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].values.get("Name"), Some(&vectorcraft_doc::DataValue::Text(value.into())));
    assert!(s.execute("dataset.import", &json!({"csv": "Name\n\"open"})).is_err(), "unclosed quote");
}

/// An empty text value is not a missing value: it comes back from the exported CSV as an empty
/// text, so selecting the data set still clears the bound text.
#[test]
fn datasets_csv_keeps_an_empty_text_value() {
    let mut s = session();
    let t = text(&mut s, "One");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": ""}})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let value = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get("Name")).cloned();
    assert_eq!(value(&s, "Data Set 1"), Some(vectorcraft_doc::DataValue::Text(String::new())));
    s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
    s.execute("dataset.import", &json!({"csv": "Name,Other\n,x\n\"\",y\n"})).unwrap();
    assert_eq!(value(&s, "Data Set 2"), Some(vectorcraft_doc::DataValue::Text(String::new())));
    // Compatibility rule for files written before empty text was quoted: a bare empty cell stays "no value".
    assert_eq!(value(&s, "Data Set 1"), None);
    // A data set with no value for the variable exports a bare cell and stays without a value.
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    assert_eq!(csv, "Name,Other\n,x\n\"\",y\n");
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(value(&s, "Data Set 1"), None);
}

/// A data set with no value for any variable exports as a row that imports back: a quoted empty
/// cell in the first column that isn't a text variable reads back as no value, and with only text
/// variables the first column reads back as an empty text.
#[test]
fn datasets_csv_keeps_a_data_set_without_values() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Title": "x"}})).unwrap();
    let export = |s: &mut Session| s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    let csv = export(&mut s);
    assert_eq!(csv, "Title\n\"\"\nx\n");
    let imp = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(imp["names"], json!(["Data Set 1", "Data Set 2"]));
    let values = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).map(|d| d.values.clone()).unwrap();
    assert_eq!(values(&s, "Data Set 1").get("Title"), Some(&vectorcraft_doc::DataValue::Text(String::new())));

    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("dataset.new", &json!({"name": "C", "values": {}})).unwrap();
    let csv = export(&mut s);
    assert!(csv.ends_with("\n,\"\"\n"), "{csv:?}");
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(s.doc().unwrap().doc.variables.datasets.len(), 3);
    assert!(values(&s, "Data Set 3").is_empty());
}

/// A quoted text cell keeps its leading and trailing spaces, so a padded value comes back from
/// the exported CSV as it went out; an unquoted cell, and spaces after a closing quote, are trimmed.
#[test]
fn datasets_csv_keeps_spaces_in_quoted_cells() {
    let mut s = session();
    let t = text(&mut s, "One");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "  padded "}})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let value = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get("Name")).cloned();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    assert_eq!(value(&s, "Data Set 1"), text_value("  padded "));
    s.execute("dataset.import", &json!({"csv": "Name\n  typed  \n\" quoted \"  \n"})).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("typed"));
    assert_eq!(value(&s, "Data Set 2"), text_value(" quoted "));
}

/// Export refuses a document with more data sets or variables than `dataset.import` reads, so
/// every file it writes imports back: 1,000 data sets and 256 variables export and import, and
/// one more of either is refused. The import refuses a line of 257 columns, the last one included.
#[test]
fn datasets_export_refuses_more_than_import_reads() {
    let mut s = session();
    let header: Vec<String> = (1..=256).map(|i| format!("V{i}")).collect();
    for wide in [format!("{},V257\nx\n", header.join(",")), format!("{}\nx{}\n", header.join(","), ",".repeat(256))] {
        let err = s.execute("dataset.import", &json!({"csv": wide})).unwrap_err().to_string();
        assert!(err.contains("more than 256 columns"), "{err}");
    }
    let rows: String = (1..=1000).map(|i| format!("Set {i},x\n")).collect();
    s.execute("dataset.import", &json!({"csv": format!("{}\n{rows}", header.join(","))})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();

    s.execute("dataset.new", &json!({"name": "Set 1001"})).unwrap();
    let err = s.execute("dataset.export", &json!({})).unwrap_err().to_string();
    assert!(err.contains("more than 1000 data sets"), "{err}");
    s.execute("dataset.delete", &json!({"names": ["Set 1001"]})).unwrap();
    s.execute("dataset.export", &json!({})).unwrap();

    s.execute("variable.define", &json!({"name": "V257", "kind": "text"})).unwrap();
    let err = s.execute("dataset.export", &json!({})).unwrap_err().to_string();
    assert!(err.contains("more than 256 variables"), "{err}");
    let dir = Folder::new("vars-csv-caps");
    let out = dir.file("sets.csv");
    assert!(s.execute("dataset.export", &json!({"path": out})).is_err());
    assert!(!std::path::Path::new(&out).exists(), "no file is written");
}

/// A header row with a tab and no comma outside quotes makes tabs the separator; a quoted cell
/// may then hold tabs and commas. A header row with a comma outside quotes keeps commas, even
/// when a cell holds a tab. A tab-separated header with an unclosed quote fails with the reason.
#[test]
fn datasets_csv_reads_tab_separated_files() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Last, First", "kind": "text"})).unwrap();
    let tsv = "Title\tShow\r\nTwo words\ttrue\r\n\"a, b\tc\"\tfalse\r\n";
    let imp = s.execute("dataset.import", &json!({"csv": tsv})).unwrap();
    assert_eq!(imp["names"], json!(["Data Set 1", "Data Set 2"]));
    let value = |s: &Session, name: &str, var: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get(var)).cloned();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    assert_eq!(value(&s, "Data Set 1", "Title"), text_value("Two words"));
    assert_eq!(value(&s, "Data Set 1", "Show"), Some(vectorcraft_doc::DataValue::Visible(true)));
    assert_eq!(value(&s, "Data Set 2", "Title"), text_value("a, b\tc"));
    assert_eq!(value(&s, "Data Set 2", "Show"), Some(vectorcraft_doc::DataValue::Visible(false)));
    s.execute("dataset.import", &json!({"csv": "Title,Show\none\ttwo,true"})).unwrap();
    assert_eq!(value(&s, "Data Set 1", "Title"), text_value("one\ttwo"));
    s.execute("dataset.import", &json!({"csv": "\"Last, First\"\tShow\nSmith, Jo\ttrue"})).unwrap();
    assert_eq!(value(&s, "Data Set 1", "Last, First"), text_value("Smith, Jo"));
    // A file of one variable whose name holds a tab is exported with the name quoted, and reads back as one column.
    let mut one = session();
    one.execute("variable.define", &json!({"name": "Tab\tName", "kind": "text"})).unwrap();
    one.execute("dataset.new", &json!({"name": "A", "values": {"Tab\tName": "v"}})).unwrap();
    let csv = one.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    assert_eq!(csv, "\"Tab\tName\"\nv\n");
    let imp = one.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(imp["defined"], json!([]), "{imp}");
    assert_eq!(value(&one, "Data Set 1", "Tab\tName"), text_value("v"));
    for csv in [
        "Title\t\"Show\nx\ttrue",
        "Title;\"Show\nx;true",
        "Title;Show\nx;y\n\"open",
        "sep=;\nTitle;Show\nx;\"open",
        "Name;City\nAnn;Paris\nBob;\"Oslo",
    ] {
        let unclosed = s.execute("dataset.import", &json!({"csv": csv})).unwrap_err().to_string();
        assert!(unclosed.contains("unclosed quote"), "{unclosed}");
    }
}

/// The names and values of the data sets that importing `csv` into a new document gives, and the reply.
fn imported_rows(csv: &str) -> (Value, Vec<Vec<(String, String)>>) {
    let mut s = session();
    let reply = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let text = |v: &vectorcraft_doc::DataValue| match v {
        vectorcraft_doc::DataValue::Text(t) => t.clone(),
        other => panic!("not a text value: {other:?}"),
    };
    let sets = &s.doc().unwrap().doc.variables.datasets;
    let rows = sets.iter().map(|d| d.values.iter().map(|(name, v)| (name.clone(), text(v))).collect()).collect();
    (reply, rows)
}

/// A file is split at the separator its header and rows use, or at the one a first line `sep=;`
/// names, and the reply gives it.
#[test]
fn datasets_csv_finds_the_separator() {
    let row = |cells: &[(&str, &str)]| cells.iter().map(|(n, v)| ((*n).to_string(), (*v).to_string())).collect::<Vec<_>>();
    for (csv, separator, first) in [
        ("Name;City\nAnna;Paris, France\n", ";", row(&[("City", "Paris, France"), ("Name", "Anna")])),
        ("Name;City\n;;\nAnna;Paris\n", ";", row(&[("City", "Paris"), ("Name", "Anna")])),
        ("Name;Price\nAnna;1,5\n", ";", row(&[("Name", "Anna"), ("Price", "1,5")])),
        ("Name;City\n\"a;b\";c\n", ";", row(&[("City", "c"), ("Name", "a;b")])),
        ("sep=;\r\nName;City\r\nAnna;Paris\r\n", ";", row(&[("City", "Paris"), ("Name", "Anna")])),
        ("sep=|\nA, B|C\n1|2\n", "|", row(&[("A, B", "1"), ("C", "2")])),
        ("Name,City;Zip\nAnna,Paris;1\n", ",", row(&[("City;Zip", "Paris;1"), ("Name", "Anna")])),
        ("Name\tCity\nAnna\tParis\n", "\t", row(&[("City", "Paris"), ("Name", "Anna")])),
        ("Name; full\nAnna\nBob\n", ",", row(&[("Name; full", "Anna")])),
        ("Name\nAnna; Bob\n", ",", row(&[("Name", "Anna; Bob")])),
    ] {
        let (reply, rows) = imported_rows(csv);
        assert_eq!(reply["separator"], json!(separator), "{csv:?}: {reply}");
        assert_eq!(rows[0], first, "{csv:?}");
    }
}

/// A legacy one-column export keeps its semicolons when the header names an existing variable.
/// An explicit separator takes precedence.
#[test]
fn datasets_csv_keeps_a_legacy_semicolon_in_an_existing_header() {
    let mut s = session();
    let name = "Product;Variant";
    s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
    let csv = "Product;Variant\nBlue;Large\n";
    for rows in [csv.to_string(), format!("\n \t\r\n{csv}")] {
        let reply = s.execute("dataset.import", &json!({"csv": rows})).unwrap();
        assert_eq!(reply["separator"], ",");
        assert_eq!(s.doc().unwrap().doc.variables.datasets[0].values[name], vectorcraft_doc::DataValue::Text("Blue;Large".into()));
    }

    s.execute("variable.define", &json!({"name": "Photo;Variant", "kind": "image"})).unwrap();
    let reply = s.execute("dataset.import", &json!({"csv": "@Photo;Variant\nBlue;Large.png\n"})).unwrap();
    assert_eq!(reply["separator"], ",");
    assert_eq!(s.doc().unwrap().doc.variables.datasets[0].values["Photo;Variant"], vectorcraft_doc::DataValue::Image("Blue;Large.png".into()));

    let reply = s.execute("dataset.import", &json!({"csv": format!("sep=;\n{csv}")})).unwrap();
    assert_eq!(reply["separator"], ";");
    assert_eq!(s.doc().unwrap().doc.variables.datasets[0].values["Variant"], vectorcraft_doc::DataValue::Text("Large".into()));
}

/// An older one-column export of a variable named like a separator line fills that variable. In a
/// document without the variable the line names the separator.
#[test]
fn datasets_csv_keeps_a_legacy_header_that_looks_like_a_separator_line() {
    let csv = "sep=;\nName;City\nAnna;Paris\n";
    let mut s = session();
    s.execute("variable.define", &json!({"name": "sep=;", "kind": "text"})).unwrap();
    let reply = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!((&reply["separator"], &reply["imported"], &reply["defined"]), (&json!(","), &json!(2), &json!([])), "{reply}");
    let values: Vec<_> = s.doc().unwrap().doc.variables.datasets.iter().map(|d| d.values["sep=;"].clone()).collect();
    assert_eq!(values, ["Name;City", "Anna;Paris"].map(|v| vectorcraft_doc::DataValue::Text(v.into())));
    // An export of one column writes neither a comma nor a quote outside quotes.
    for (row, price) in [("Anna;1,5", "1,5"), ("Anna;\"15\"", "15")] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": "sep=;", "kind": "text"})).unwrap();
        let reply = s.execute("dataset.import", &json!({"csv": format!("sep=;\nName;Price\n{row}\n")})).unwrap();
        assert_eq!((&reply["separator"], &reply["defined"]), (&json!(";"), &json!(["Name", "Price"])), "{row}: {reply}");
        assert_eq!(s.doc().unwrap().doc.variables.datasets[0].values["Price"], vectorcraft_doc::DataValue::Text(price.into()));
    }

    let (reply, rows) = imported_rows(csv);
    assert_eq!(reply["separator"], ";", "{reply}");
    assert_eq!(rows, [[("City", "Paris"), ("Name", "Anna")].map(|(n, v)| (n.to_string(), v.to_string())).to_vec()]);
}

/// The line that names the separator counts in the line an error gives.
#[test]
fn datasets_csv_errors_count_the_separator_line() {
    let mut s = session();
    let error = s.execute("dataset.import", &json!({"csv": "sep=;\n#Shown;Name\ntrue;a\nmaybe;b\n"})).unwrap_err().to_string();
    assert!(error.contains("line 4: "), "{error}");
}

/// A variable whose name holds a semicolon, or reads as a line that names the separator, comes back
/// from an exported file.
#[test]
fn datasets_csv_exports_headers_that_look_like_separators_in_quotes() {
    for name in ["A;B", "sep=;", "sep=|"] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
        s.execute("dataset.new", &json!({"name": "One", "values": {name: "x;y"}})).unwrap();
        let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
        assert_eq!(csv, format!("\"{name}\"\nx;y\n"));
        assert_eq!(imported_rows(&csv).1, [vec![(name.to_string(), "x;y".to_string())]]);
    }
}

/// Every header cell is a variable, whatever its case: a file laid out as the set-up page shows
/// (`Name,Age`) defines and fills `Name`, and `name` and `NAME` are variables too. The rows are
/// named Data Set 1, 2 and so on, in file order.
#[test]
fn datasets_csv_reads_every_header_cell_as_a_variable() {
    let mut s = session();
    let t = text(&mut s, "x");
    let imp = s.execute("dataset.import", &json!({"csv": "Name,Age\nBill Tucker,36\nJo Lee,41\n"})).unwrap();
    assert_eq!((imp["imported"].as_u64(), &imp["defined"]), (Some(2), &json!(["Name", "Age"])), "{imp}");
    assert_eq!(imp["names"], json!(["Data Set 1", "Data Set 2"]));
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.select", &json!({"name": "Data Set 2"})).unwrap();
    assert_eq!(plain(&s, t), "Jo Lee");
    for header in ["name", "NAME"] {
        let imp = s.execute("dataset.import", &json!({"csv": format!("{header},Age\nx,1\n")})).unwrap();
        assert_eq!((&imp["defined"], &imp["names"]), (&json!([header]), &json!(["Data Set 1"])), "{header}: {imp}");
    }
    let value = |s: &Session, var: &str| s.doc().unwrap().doc.variables.dataset("Data Set 1").and_then(|d| d.values.get(var)).cloned();
    assert_eq!(value(&s, "NAME"), Some(vectorcraft_doc::DataValue::Text("x".into())));
}

/// An import replaces every data set of the document, as Load Variable Library does, and clears
/// the active data set. The document's variables stay with their bindings, including those the
/// file has no column for, which then have no value in any data set. Undo brings the data sets back.
#[test]
fn datasets_csv_import_replaces_the_data_sets() {
    let mut s = session();
    let t = text(&mut s, "x");
    let r = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Title", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    for (name, title) in [("First", "a"), ("Data Set 2", "b"), ("Data Set 3", "c")] {
        s.execute("dataset.new", &json!({"name": name, "values": {"Title": title, "Show": true}})).unwrap();
    }
    s.execute("dataset.select", &json!({"name": "First"})).unwrap();
    let imp = s.execute("dataset.import", &json!({"csv": "Title\ny\nz\n"})).unwrap();
    assert_eq!(imp["names"], json!(["Data Set 1", "Data Set 2"]));
    assert_eq!(imp["deletedDataSets"], json!(["First", "Data Set 2", "Data Set 3"]));
    let vars = &s.doc().unwrap().doc.variables;
    let sets: Vec<_> = vars.datasets.iter().map(|d| (d.name.as_str(), d.values.get("Title").cloned(), d.values.get("Show").cloned())).collect();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    assert_eq!(sets, [("Data Set 1", text_value("y"), None), ("Data Set 2", text_value("z"), None)]);
    assert_eq!(vars.active_dataset, None);
    let listed = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(listed["variables"], json!([{"name": "Title", "kind": "text", "bindings": 1}, {"name": "Show", "kind": "visibility", "bindings": 1}]));
    s.execute("dataset.select", &json!({"name": "Data Set 2"})).unwrap();
    assert_eq!(plain(&s, t), "z");

    // The first undo takes back the selection, the second the import.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let vars = &s.doc().unwrap().doc.variables;
    let names: Vec<&str> = vars.datasets.iter().map(|d| d.name.as_str()).collect();
    assert_eq!((names, vars.active_dataset.as_deref()), (vec!["First", "Data Set 2", "Data Set 3"], Some("First")));
}

/// An error about a row's values gives the file line the row starts on, counting blank lines and
/// line breaks inside quoted cells.
#[test]
fn datasets_csv_row_errors_name_the_file_line() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    let error = |s: &mut Session, csv: &str| s.execute("dataset.import", &json!({"csv": csv})).unwrap_err().to_string();
    let blank_line = error(&mut s, "Show\n\nmaybe");
    assert!(blank_line.contains("line 3:"), "{blank_line}");
    let line_break = error(&mut s, "Title,Show\n\"one\ntwo\",true\nx,maybe");
    assert!(line_break.contains("line 4:"), "{line_break}");
}

/// A refused cell's error gives its line and why the value was refused: a visibility value that
/// isn't true or false, or a graph value longer than the graph data limit.
#[test]
fn datasets_csv_cell_errors_say_why() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Sales", "kind": "graph"})).unwrap();
    let error = |s: &mut Session, csv: &str| s.execute("dataset.import", &json!({"csv": csv})).unwrap_err();
    let maybe = error(&mut s, "Show\nmaybe");
    let want = "line 2: value for `Show` must be true or false";
    assert!(matches!(&maybe, EngineError::BadParams { msg, .. } if msg == want), "{maybe}");
    let long = error(&mut s, &format!("Sales\n\"{}\"", "1,".repeat(140_000)));
    let want = "line 2: value for `Sales` is longer than 262144 bytes";
    assert!(matches!(&long, EngineError::BadParams { msg, .. } if msg == want), "{long}");
    assert!(s.doc().unwrap().doc.variables.datasets.is_empty());
}

/// A header cell that names no variable defines one, unbound, in the import's undo step: `#`
/// defines a visibility variable, `@` defines an image variable, and a cell without a prefix
/// defines a text variable. Importing the file again finds them; a prefix of the other kind, a
/// bare prefix and a long name fail and define nothing.
#[test]
fn datasets_csv_header_prefixes_define_variables() {
    let mut s = session();
    let csv = "#Shown,@Photo,Title\ntrue,a.png,x";
    let imp = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(imp["defined"], json!(["Shown", "Photo", "Title"]));
    assert_eq!((imp["imported"].as_u64(), imp["names"].clone()), (Some(1), json!(["Data Set 1"])));
    let listed = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(
        listed["variables"],
        json!([
            {"name": "Shown", "kind": "visibility", "bindings": 0},
            {"name": "Photo", "kind": "image", "bindings": 0},
            {"name": "Title", "kind": "text", "bindings": 0},
        ])
    );
    let value = |s: &Session, var: &str| s.doc().unwrap().doc.variables.dataset("Data Set 1").and_then(|d| d.values.get(var)).cloned();
    assert_eq!(value(&s, "Shown"), Some(vectorcraft_doc::DataValue::Visible(true)));
    assert_eq!(value(&s, "Photo"), Some(vectorcraft_doc::DataValue::Image("a.png".into())));
    assert_eq!(value(&s, "Title"), Some(vectorcraft_doc::DataValue::Text("x".into())));

    let again = s.execute("dataset.import", &json!({"csv": "#Shown\t@Photo\tTitle\nfalse\tb.png\ty"})).unwrap();
    assert_eq!((again["imported"].as_u64(), again["defined"].clone()), (Some(1), json!([])));
    assert_eq!(value(&s, "Shown"), Some(vectorcraft_doc::DataValue::Visible(false)));

    let error = |s: &mut Session, csv: &str| s.execute("dataset.import", &json!({"csv": csv})).unwrap_err().to_string();
    let other_kind = error(&mut s, "Shown,New,#Title\ntrue,n,true");
    assert!(other_kind.contains("column 3:") && other_kind.contains("text variable"), "{other_kind}");
    let twice = error(&mut s, "Fresh,@Fresh\nn,f.png");
    assert!(twice.contains("column 2:") && twice.contains("text variable"), "{twice}");
    let bare = error(&mut s, "Title,#\nx,true");
    assert!(bare.contains("column 2:") && bare.contains("names no variable"), "{bare}");
    let long = error(&mut s, &format!("Title,@{}\nx,b.png", "n".repeat(256)));
    assert!(long.contains("column 2:") && long.contains("longer than 255"), "{long}");
    assert_eq!(s.doc().unwrap().doc.variables.variables.len(), 3, "a failed import defines nothing");

    // Each import is one undo step, which takes back the variables it defined with its rows.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(value(&s, "Shown"), Some(vectorcraft_doc::DataValue::Visible(true)));
    assert_eq!(s.doc().unwrap().doc.variables.variables.len(), 3);
    s.execute("edit.undo", &json!({})).unwrap();
    let vars = &s.doc().unwrap().doc.variables;
    assert!(vars.variables.is_empty() && vars.datasets.is_empty());
}

/// A header cell that is a variable's exact name names it, even when the name starts with `#`,
/// `@` or `%`, so a file `dataset.export` wrote imports back without defining anything.
#[test]
fn datasets_csv_exact_names_win_over_prefixes() {
    let mut s = session();
    for (name, kind) in [("#Shown", "text"), ("@Photo", "visibility"), ("%Chart", "graph"), ("Shown", "image")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    let values = json!({"#Shown": "hello", "@Photo": true, "%Chart": ",Q\nX,3", "Shown": "s.png"});
    s.execute("dataset.new", &json!({"name": "A", "values": values})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    assert!(csv.starts_with("#Shown,#@Photo,%Chart,@Shown\n"), "{csv}");
    let imp = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!((imp["imported"].as_u64(), imp["defined"].clone()), (Some(1), json!([])));
    let value = |var: &str| s.doc().unwrap().doc.variables.dataset("Data Set 1").and_then(|d| d.values.get(var)).cloned();
    assert_eq!(value("#Shown"), Some(vectorcraft_doc::DataValue::Text("hello".into())));
    assert_eq!(value("@Photo"), Some(vectorcraft_doc::DataValue::Visible(true)));
    assert_eq!(value("%Chart"), Some(vectorcraft_doc::DataValue::Graph(",Q\nX,3".into())));
    assert_eq!(value("Shown"), Some(vectorcraft_doc::DataValue::Image("s.png".into())));
    assert_eq!(s.doc().unwrap().doc.variables.variables.len(), 4);
}

/// `dataset.export` writes `#` before a visibility variable's header and `@` before an image
/// variable's, so a document without the variables reads the file back with their kinds. The
/// reply's `warning` names the variables it doesn't: a text variable whose name starts with `#`,
/// `@` or `%`, and a graph variable.
#[test]
fn datasets_csv_export_marks_visibility_and_image_columns() {
    let mut s = session();
    for (name, kind) in [("Name", "text"), ("Show", "visibility"), ("Photo", "image")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Ann", "Show": false, "Photo": "a.png"}})).unwrap();
    let out = s.execute("dataset.export", &json!({})).unwrap();
    assert_eq!(out["csv"], "Name,#Show,@Photo\nAnn,false,a.png\n");
    assert!(out.get("warning").is_none(), "{out}");

    let mut fresh = session();
    let imp = fresh.execute("dataset.import", &json!({"csv": out["csv"]})).unwrap();
    assert_eq!(imp["defined"], json!(["Name", "Show", "Photo"]));
    let listed = fresh.execute("variable.list", &json!({})).unwrap();
    let kinds: Vec<_> = listed["variables"].as_array().unwrap().iter().map(|v| v["kind"].clone()).collect();
    assert_eq!(kinds, [json!("text"), json!("visibility"), json!("image")]);
    let value = |var: &str| fresh.doc().unwrap().doc.variables.dataset("Data Set 1").and_then(|d| d.values.get(var)).cloned();
    assert_eq!(value("Name"), Some(vectorcraft_doc::DataValue::Text("Ann".into())));
    assert_eq!(value("Show"), Some(vectorcraft_doc::DataValue::Visible(false)));
    assert_eq!(value("Photo"), Some(vectorcraft_doc::DataValue::Image("a.png".into())));

    for (name, kind) in [("#Tag", "text"), ("Chart", "graph"), ("@Note", "text")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    let out = s.execute("dataset.export", &json!({})).unwrap();
    assert_eq!(out["warning"], "a new document won't read these variables back with their kind: `#Tag`, `Chart`, `@Note`");
    assert!(out["csv"].as_str().unwrap().starts_with("Name,#Show,@Photo,#Tag,Chart,@Note\n"), "{out}");
}

/// A file `dataset.export` writes has no column of data set names, and `dataset.import` reads
/// every column as a variable, so the file imports back to the same data sets: the same variables
/// with their kinds, and each data set's values in order, a data set without values included, named
/// Data Set 1, 2 and so on. In a document whose data sets already have those names and values, the
/// import changes nothing.
#[test]
fn datasets_csv_export_imports_back_to_the_same_data_sets() {
    let mut s = session();
    for (name, kind) in [("Name", "text"), ("Show", "visibility"), ("Photo", "image")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Ann, Jr.", "Show": true, "Photo": "a.png"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Show": false}})).unwrap();
    s.execute("dataset.new", &json!({"name": "C", "values": {}})).unwrap();
    s.execute("dataset.new", &json!({"name": "D", "values": {"Name": "", "Photo": "d.png"}})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    assert!(csv.starts_with("Name,#Show,@Photo\n"), "{csv}");
    let before = s.doc().unwrap().doc.variables.clone();

    let mut fresh = session();
    fresh.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let vars = fresh.doc().unwrap().doc.variables.clone();
    assert_eq!(vars.variables, before.variables, "the same variables, with their kinds");
    let values = |v: &vectorcraft_doc::Variables| v.datasets.iter().map(|d| d.values.clone()).collect::<Vec<_>>();
    assert_eq!(values(&vars), values(&before), "the same values in every data set");
    let names: Vec<&str> = vars.datasets.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["Data Set 1", "Data Set 2", "Data Set 3", "Data Set 4"]);

    // Exporting the imported data sets writes the same file, and importing it changes nothing: no
    // undo step, and the active data set stays.
    let again = fresh.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    assert_eq!(again, csv);
    fresh.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();
    let vars = fresh.doc().unwrap().doc.variables.clone();
    assert!(vars.active_dataset.is_some());
    let undo = fresh.doc().unwrap().history.undo.len();
    fresh.execute("dataset.import", &json!({"csv": again})).unwrap();
    assert_eq!(fresh.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert_eq!(fresh.doc().unwrap().doc.variables, vars);
}

/// The export's `warning` names the variables whose column a document without the variables
/// refuses, so it doesn't import the file: a `%` header over values, a `#` header whose values
/// aren't true or false, and a header that names a variable an earlier column defined with another kind. A
/// header that names such a variable with its kind is read with that kind, and is listed as one
/// read back with another kind.
#[test]
fn datasets_csv_export_warns_of_headers_a_new_document_refuses() {
    let export = |vars: &[(&str, &str)], values: Value| {
        let mut s = session();
        for (name, kind) in vars {
            s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        }
        s.execute("dataset.new", &json!({"name": "A", "values": values})).unwrap();
        let out = s.execute("dataset.export", &json!({})).unwrap();
        let refused = session().execute("dataset.import", &json!({"csv": out["csv"]})).is_err();
        (out["warning"].as_str().unwrap_or("").to_string(), refused)
    };
    let refuses = |names: &str| format!("a new document refuses this file because of these variables: {names}");
    let loses = |names: &str| format!("a new document won't read these variables back with their kind: {names}");

    // A `%` header's cells are read as paths of graph data files.
    assert_eq!(export(&[("%Rate", "text"), ("Chart", "graph")], json!({"%Rate": "5"})), (refuses("`%Rate`"), true));
    assert_eq!(export(&[("%Rate", "text"), ("Chart", "graph")], json!({})), (loses("`%Rate`, `Chart`"), false));
    assert_eq!(export(&[("#Tag", "text")], json!({"#Tag": "hello"})), (refuses("`#Tag`"), true));
    assert_eq!(export(&[("#Tag", "text")], json!({"#Tag": "yes"})), (loses("`#Tag`"), false));
    assert_eq!(export(&[("#Seen", "text"), ("Seen", "image")], json!({})), (refuses("`Seen`"), true));
    assert_eq!(export(&[("#Seen", "text"), ("Seen", "text")], json!({})), (refuses("`Seen`"), true));
}

/// `dataset.export` is refused, naming both variables, when a variable's header is another
/// variable's name, which an import reads as that variable; with `path`, no file is written.
#[test]
fn datasets_csv_export_refuses_a_header_that_names_another_variable() {
    let dir = Folder::new("vars-csv-header");
    for (first, second) in
        [(("Show", "visibility"), ("#Show", "text")), (("Photo", "image"), ("@Photo", "graph")), (("X", "visibility"), ("#X", "image"))]
    {
        let mut s = session();
        for (name, kind) in [first, second] {
            s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        }
        let e = s.execute("dataset.export", &json!({})).unwrap_err().to_string();
        let (name, other) = (first.0, second.0);
        assert!(e.contains(&format!("for `{name}` would read back as the variable `{other}`")), "{e}");
        let out = dir.file("sets.csv");
        assert!(s.execute("dataset.export", &json!({"path": out})).is_err());
        assert!(!std::path::Path::new(&out).exists(), "{out}");
    }
}

/// The data `graph.setData` reports for the graph `g`: series, categories and rows.
fn graph_data(s: &mut Session, g: NodeId) -> Value {
    let v = s.execute("graph.setData", &json!({"id": g.0})).unwrap();
    json!({"series": v["series"], "categories": v["categories"], "rows": v["rows"]})
}

/// A `%` header defines a graph variable, and each of its cells is the path of a graph data file,
/// as the set-up page's five-column example has them. A relative path is taken from the CSV file's
/// folder. Selecting a data set gives the bound graph the data that Graph Data's Import Data and
/// Apply give it for the same file: tab- or comma-separated, the first row the series labels and the
/// first column the category labels, in UTF-16 too. An empty cell is no value.
#[test]
fn datasets_csv_reads_graph_data_files_in_percent_columns() {
    let dir = Folder::new("vars-csv-graph-files");
    let tabs: &[u8] = b"\t2024\t2025\nQ1\t3\t4\nQ2\t5\t6\n";
    let commas: &[u8] = b",North\nJan,7\nFeb,8\n";
    let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain(",A\r\nX,9\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    write(&dir.file("graphs/bill.txt"), tabs);
    write(&dir.file("dat.csv"), commas);
    write(&dir.file("ruiz.txt"), &utf16);
    let absolute = dir.file("dat.csv");
    let csv = format!(
        "Name,Age,@Photos,%Graphs,#Visibility\nBill,36,b.jpg,graphs/bill.txt,true\nDat,53,d.jpg,{absolute},true\nMaria,26,r.jpg,ruiz.txt,false\nNone,1,n.jpg,,true\n"
    );
    let path = dir.file("data.csv");
    write(&path, csv.as_bytes());

    let mut s = session();
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 10, "y": 10, "width": 100, "height": 80, "csv": ",B\nY,1"})).unwrap();
    let g = NodeId(graph["id"].as_u64().unwrap());
    let imp = s.execute("dataset.import", &json!({"path": path})).unwrap();
    assert_eq!(imp["defined"], json!(["Name", "Age", "Photos", "Graphs", "Visibility"]));
    assert_eq!(imp["imported"], 4);
    let listed = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(listed["variables"][3], json!({"name": "Graphs", "kind": "graph", "bindings": 0}));
    s.execute("variable.bind", &json!({"variable": "Graphs", "ids": [g.0]})).unwrap();

    // What Import Data and Apply give the graph for each file.
    let sheet = |bytes: &[u8]| {
        let data = crate::cmd::graph_data_from_grid(&crate::cmd::graph_grid_from_text(&crate::cmd::graph_data_text(bytes)));
        let mut probe = session();
        let p = json!({"type": "column", "x": 10, "y": 10, "width": 100, "height": 80, "csv": ",B\nY,1"});
        let id = NodeId(probe.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap());
        let mut set = data.clone();
        set["id"] = json!(id.0);
        probe.execute("graph.setData", &set).unwrap();
        graph_data(&mut probe, id)
    };
    for (set, bytes) in ["Data Set 1", "Data Set 2", "Data Set 3"].into_iter().zip([tabs, commas, utf16.as_slice()]) {
        s.execute("dataset.select", &json!({"name": set})).unwrap();
        assert_eq!(graph_data(&mut s, g), sheet(bytes), "{set}");
    }
    assert_eq!(graph_data(&mut s, g), json!({"series": ["A"], "categories": ["X"], "rows": [[9.0]]}));
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!(vars.datasets[3].values.get("Graphs"), None, "an empty cell is no value");

    // A `%` header names a graph variable the document has, and `base` sets the folder of
    // relative paths when the CSV comes as text.
    let mut t = session();
    t.execute("variable.define", &json!({"name": "Sales", "kind": "graph"})).unwrap();
    let base = dir.0.to_string_lossy().into_owned();
    let imp = t.execute("dataset.import", &json!({"csv": "% Sales\ndat.csv", "base": base})).unwrap();
    assert_eq!(imp["defined"], json!([]));
    let value = t.doc().unwrap().doc.variables.datasets[0].values.get("Sales").cloned();
    assert!(matches!(&value, Some(vectorcraft_doc::DataValue::Graph(c)) if c.contains("North") && c.contains("Feb")), "{value:?}");
}

/// A graph data file whose rows hold more values than its first row has series labels gives the
/// bound graph the series labels that Graph Data's Import Data and Apply give it: up to the last one
/// given, with no blank label for the series after it.
#[test]
fn datasets_csv_graph_data_file_keeps_the_given_series_labels() {
    let dir = Folder::new("vars-csv-graph-wide");
    let wide: &[u8] = b"\tA\t\nX\t1\t2\n";
    write(&dir.file("wide.txt"), wide);
    let path = dir.file("data.csv");
    write(&path, b"Name,%Chart\na,wide.txt\n");

    let mut s = session();
    let p = json!({"type": "column", "x": 10, "y": 10, "width": 100, "height": 80, "csv": ",B\nY,1"});
    let g = NodeId(s.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("dataset.import", &json!({"path": path})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [g.0]})).unwrap();
    s.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();

    let data = crate::cmd::graph_data_from_grid(&crate::cmd::graph_grid_from_text(&crate::cmd::graph_data_text(wide)));
    let mut probe = session();
    let id = NodeId(probe.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap());
    let mut set = data.clone();
    set["id"] = json!(id.0);
    probe.execute("graph.setData", &set).unwrap();
    assert_eq!(graph_data(&mut s, g), graph_data(&mut probe, id));
    assert_eq!(graph_data(&mut s, g), json!({"series": ["A"], "categories": ["X"], "rows": [[1.0, 2.0]]}));
}

/// A comma-separated graph data file whose labels are in quotes keeps each label whole, with the
/// commas, tabs, quotes and line breaks in it, both in the sheet Graph Data's Import Data fills and in
/// the data a data set gives a bound graph. A number in quotes stays a label, a label that is
/// itself in quotes keeps them, and quotes inside an unquoted label are kept.
#[test]
fn graph_data_files_keep_quoted_labels_whole() {
    let file: &[u8] = b",\"Sales,\tnet\",\"Say \"\"hi\"\"\"\r\n\"North, West\",12,3\r\n \"2013\",8,\"5\"\r\n\"East\nCoast\",1,2\r\n5\" disks,4,\r\n\"\"\"West\"\"\",6,7\r\n";
    let grid = crate::cmd::graph_grid_from_text(&crate::cmd::graph_data_text(file));
    let cells: Vec<Vec<&str>> = grid.iter().map(|r| r.iter().map(String::as_str).collect()).collect();
    let want_cells = vec![
        vec!["", "Sales, net", "Say \"hi\""],
        vec!["North, West", "12", "3"],
        vec!["\"2013\"", "8", "\"5\""],
        vec!["East Coast", "1", "2"],
        vec!["5\" disks", "4", ""],
        vec!["\"\"West\"\"", "6", "7"],
    ];
    assert_eq!(cells, want_cells);
    let want = json!({
        "series": ["Sales, net", "Say \"hi\""],
        "categories": ["North, West", "2013", "East Coast", "5\" disks", "\"West\""],
        "rows": [[12.0, 3.0], [8.0, null], [1.0, 2.0], [4.0, null], [6.0, 7.0]],
    });
    assert_eq!(crate::cmd::graph_data_from_grid(&grid), want, "Import Data");

    let dir = Folder::new("vars-csv-graph-quoted");
    write(&dir.file("quoted.csv"), file);
    let path = dir.file("data.csv");
    write(&path, b"Name,%Chart\na,quoted.csv\n");
    let mut s = session();
    let p = json!({"type": "column", "x": 10, "y": 10, "width": 100, "height": 80, "csv": ",B\nY,1"});
    let g = NodeId(s.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("dataset.import", &json!({"path": path})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [g.0]})).unwrap();
    s.execute("dataset.select", &json!({"name": "Data Set 1"})).unwrap();
    assert_eq!(graph_data(&mut s, g), want, "Data Sets");
}

/// Normalization and the cell limit cannot turn a quoted label into a graph value or
/// strip a label's own quotes. Quote wrappers must fit inside the cell limit too.
#[test]
fn graph_quoted_cells_keep_their_type_after_truncation() {
    let numeric_prefix = format!("{}5x", "0".repeat(255));
    let own_quotes = format!("\"{}\"tail", "a".repeat(254));
    let cases = [numeric_prefix, "5\n".to_string(), "5".repeat(300), own_quotes, "a".repeat(300)];
    for label in cases {
        let escaped = label.replace('"', "\"\"");
        let grid = crate::cmd::graph_grid_from_text(&format!(",Value,Control\nRow,\"{escaped}\",7"));
        assert!(grid[1][1].chars().count() <= 256);
        let data = crate::cmd::graph_data_from_grid(&grid);
        assert_eq!(data["rows"], json!([[null, 7.0]]), "{label:?}");
    }
    let grid = crate::cmd::graph_grid_from_text(&format!(",Value\nRow,\"{}\"", "5".repeat(300)));
    assert!(grid[1][1].starts_with('"') && grid[1][1].ends_with('"'));
    let label = format!("\"{}\"tail", "a".repeat(254));
    let grid = crate::cmd::graph_grid_from_text(&format!(",Value\n\"{}\",3", label.replace('"', "\"\"")));
    assert!(crate::cmd::graph_data_from_grid(&grid)["categories"][0].as_str().unwrap().starts_with('"'));
}

/// Quote detection stays bounded for a cell with a long space prefix and many literal quotes.
/// Cell and record separators reset quote detection; an unfinished quoted cell keeps its text.
#[test]
fn graph_quoted_cells_track_leading_spaces_once() {
    let prefix = format!("{}x{}", " ".repeat(400_000), "\"".repeat(400_000));
    let grid = crate::cmd::graph_grid_from_text(&format!("{prefix},  \"a,b\"\r\n  \"c,d\",5\" disks\n  \"unfinished"));
    assert!(grid[0][0].starts_with("x\""));
    assert_eq!(grid[0][1], "a,b");
    assert_eq!(grid[1], vec!["c,d", "5\" disks"]);
    assert_eq!(grid[2], vec!["unfinished"]);
}

/// Interior carriage returns become spaces instead of joining digits, while CRLF ends a
/// record. A carriage return before a quote is cell content, not an opening-quote prefix.
#[test]
fn graph_data_carriage_returns_preserve_cell_contents() {
    for sep in [',', '\t'] {
        let text = format!("{sep}Value{sep}Control\r\nRow{sep}1\r2{sep}7\r\nNext{sep}12{sep}8\r\nQuoted{sep}\"1\r2\"{sep}9\r\nLast{sep}3\r4{sep}10");
        let grid = crate::cmd::graph_grid_from_text(&text);
        let data = crate::cmd::graph_data_from_grid(&grid);
        assert_eq!(data["rows"], json!([[null, 7.0], [12.0, 8.0], [null, 9.0], [null, 10.0]]), "{sep:?}");
        assert_eq!(grid[1][1], "1 2");
        assert_eq!(grid[3][1], "1 2");
        let grid = crate::cmd::graph_grid_from_text(&format!("{sep}Value\nRow{sep}\r\"two,parts\""));
        assert!(grid[1][1].starts_with('"'));
    }
    let grid = crate::cmd::graph_grid_from_text("Row,\r\"one\ttwo\"");
    assert_eq!(grid[0], vec!["Row, \"one", "two\""]);
}

/// A semicolon-separated graph data file, or one whose first line names its separator, keeps its
/// labels and gives its values a decimal point. A comma-separated file stays one.
#[test]
fn a_semicolon_separated_graph_data_file_reads_decimal_commas() {
    let data = |text: &str| crate::cmd::graph_data_from_grid(&crate::cmd::graph_grid_from_text(text));
    let want = json!({"series": ["2,5", "B"], "categories": ["Q1", "1,5"], "rows": [[1.5, -20.25], [3.0, null]]});
    assert_eq!(data("sep=;\n;2,5;B\nQ1;1,5;-20,25\n1,5;3;a,b\n"), want);
    let plain = json!({"series": ["A", "B"], "categories": ["Q1"], "rows": [[1.5, 2.0]]});
    assert_eq!(data(";A;B\nQ1;1,5;2\n"), plain);
    assert_eq!(data(",A,B\nQ1,1.5,2\n"), plain);
    let exponent = json!({"series": ["A", "B"], "categories": ["Q1"], "rows": [[1500.0, 0.0015]]});
    assert_eq!(data(";A;B\nQ1;1,5e3;1,5E-3\n"), exponent);
}

/// A line of semicolons is a header of unnamed series in a graph sheet.
#[test]
fn a_semicolon_separated_graph_data_file_keeps_an_empty_series_header() {
    let grid = crate::cmd::graph_grid_from_text(";;\nQ1;1,5;2,5");
    assert_eq!(grid, [vec!["", "", ""], vec!["Q1", "1.5", "2.5"]]);
}

/// A tab outside quotes anywhere in a sheet with semicolons rules out guessing semicolons.
#[test]
fn a_tab_separated_graph_data_file_keeps_semicolons_in_its_labels() {
    for earlier in [0, 11] {
        let text = format!("Quarter; Region\n{}Q1; West\t1.5\nQ2; East\t2.5", "Q0; Central\n".repeat(earlier));
        let grid = crate::cmd::graph_grid_from_text(&text);
        assert_eq!(grid[0], ["Quarter; Region"]);
        assert_eq!(grid[earlier + 1], ["Q1; West", "1.5"]);
        assert_eq!(grid[earlier + 2], ["Q2; East", "2.5"]);
    }
    let grid = crate::cmd::graph_grid_from_text("Category;\"Q1\tActual\"\nNorth;1,5");
    assert_eq!(grid, [vec!["Category", "Q1 Actual"], vec!["North", "1.5"]]);
}

/// An unclosed quote after a comma or semicolon stays literal in a tab-separated graph data file.
#[test]
fn a_graph_data_file_with_an_unclosed_quote_stays_tab_separated() {
    for sep in [',', ';'] {
        let label = format!("Size{sep}\"large");
        let grid = crate::cmd::graph_grid_from_text(&format!("{label}\t12\nOther\t3"));
        assert_eq!(grid, [vec![label.as_str(), "12"], vec!["Other", "3"]]);
    }
}

/// A `%` column's file that is missing, a folder, larger than 1 MB, or gives a graph value longer
/// than 256 KB, a relative path with no
/// folder to take it from, a `base` that isn't a folder path, and a `%` header whose name is a
/// variable of another kind refuse the import with the line and column, and leave the variables and
/// data sets as they were. A file of exactly 1 MB is read, and a file named by many cells is read
/// once.
#[test]
fn datasets_csv_refuses_unreadable_graph_data_files() {
    let dir = Folder::new("vars-csv-graph-refused");
    write(&dir.file("ok.txt"), b"\tA\nX\t1\n");
    write(&dir.file("big.txt"), &vec![b'1'; crate::cmd::MAX_GRAPH_DATA_FILE + 1]);
    let at_limit = [b"\tA\nX\t2\n".as_slice(), &vec![b' '; crate::cmd::MAX_GRAPH_DATA_FILE - 7]].concat();
    write(&dir.file("limit.txt"), &at_limit);
    std::fs::create_dir_all(dir.file("folder.txt")).unwrap();
    // 10,000 categories with long labels: under 1 MB, but a graph value over 256 KB.
    let long: String = (0..10_000).map(|i| format!("category label number {i:05}\t{i}\n")).collect();
    write(&dir.file("long.txt"), format!("\tA\n{long}").as_bytes());
    let base = dir.0.to_string_lossy().into_owned();

    let mut s = session();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("dataset.import", &json!({"csv": "Title\nkept"})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let cases = [
        (json!({"csv": "Name,%Chart\na,ok.txt\nb,missing.txt", "base": base}), "line 3, column 2: the graph data file for `Chart` can't be read"),
        (json!({"csv": "Name,%Chart\na,folder.txt", "base": base}), "line 2, column 2: the graph data file for `Chart` can't be read"),
        (json!({"csv": "%Chart\nbig.txt", "base": base}), "line 2, column 1: the graph data file `big.txt` for `Chart` is larger than 1048576 bytes"),
        (
            json!({"csv": "Name,%Chart\na,long.txt", "base": base}),
            "line 2, column 2: the graph data file `long.txt` for `Chart` gives a graph value longer than 262144 bytes",
        ),
        (json!({"csv": "%Chart\nok.txt"}), "line 2, column 1: the graph data file `ok.txt` for `Chart` is a relative path"),
        (json!({"csv": "%Chart\nok.txt", "base": ""}), "`base` is empty"),
        (json!({"csv": "%Chart\nok.txt", "base": 3}), "`base` must be a string"),
        (json!({"csv": "%Title\nok.txt", "base": base}), "column 1: `%Title` names `Title`, which is a text variable"),
    ];
    for (p, want) in cases {
        let e = s.execute("dataset.import", &p).unwrap_err().to_string();
        assert!(e.contains(want), "{p}: {e}");
        assert_eq!(s.doc().unwrap().doc.variables, before, "{p}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{p}");
    }

    let rows: String = (0..300).map(|_| "limit.txt\n").collect();
    let imp = s.execute("dataset.import", &json!({"csv": format!("%Chart\n{rows}"), "base": base})).unwrap();
    assert_eq!(imp["imported"], 300, "a 1 MB file named by 300 cells counts once against the import's limit");
    let value = s.doc().unwrap().doc.variables.datasets[299].values.get("Chart").cloned();
    assert!(matches!(&value, Some(vectorcraft_doc::DataValue::Graph(c)) if c.contains('2')), "{value:?}");
}

/// A `%` column's path is followed as an image variable's path is: a path on another computer (a
/// UNC path or a `file:` URL with a host) or a URL other than `file:` refuses the import with the
/// line and column and the reason, before any file is read, and leaves the variables and data sets
/// as they were. A relative path inside the CSV's folder is still read, and so is a `file:` URL
/// without a host when no folder is given.
#[test]
fn datasets_csv_refuses_graph_data_files_on_other_computers() {
    let dir = Folder::new("vars-csv-graph-network");
    write(&dir.file("sub/ok.txt"), b"\tA\nX\t1\n");
    let path = dir.file("data.csv");
    write(&path, b"Name,%Chart\na,sub/ok.txt\n");
    let base = dir.0.to_string_lossy().into_owned();

    let mut s = session();
    let imp = s.execute("dataset.import", &json!({"path": path})).unwrap();
    assert_eq!(imp["imported"], 1);
    let value = s.doc().unwrap().doc.variables.datasets[0].values.get("Chart").cloned();
    assert!(matches!(&value, Some(vectorcraft_doc::DataValue::Graph(c)) if c.contains('A')), "{value:?}");
    // A `file:` URL without a host is a path on this computer, read without a folder to take it from.
    let file = dir.file("sub/ok.txt").replace('\\', "/");
    let url = if file.starts_with('/') { format!("file://{file}") } else { format!("file:///{file}") };
    let imp = s.execute("dataset.import", &json!({"csv": format!("%Chart\n{url}")})).unwrap();
    assert_eq!(imp["imported"], 1, "{url}");
    let before = s.doc().unwrap().doc.variables.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for (cell, reason) in [
        (r"\\server\share\ok.txt", "the path is on another computer"),
        ("//server/share/ok.txt", "the path is on another computer"),
        ("file://server/share/ok.txt", "the path is on another computer"),
        ("https://example.com/ok.txt", "the link is not a file path"),
    ] {
        let want = format!("line 3, column 2: the graph data file `{cell}` for `Chart` isn't followed: {reason}");
        let p = json!({"csv": format!("Name,%Chart\na,sub/ok.txt\nb,{cell}"), "base": base});
        let e = s.execute("dataset.import", &p).unwrap_err().to_string();
        assert!(e.contains(&want), "{cell}: {e}");
        assert_eq!(s.doc().unwrap().doc.variables, before, "{cell}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cell}");
    }
}

/// Two header cells that name one variable, by the same name or by a name and its prefix, are
/// refused with both columns, and the import changes nothing.
#[test]
fn datasets_csv_refuses_two_columns_for_one_variable() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Shown", "kind": "visibility"})).unwrap();
    let error = |s: &mut Session, csv: &str| s.execute("dataset.import", &json!({"csv": csv})).unwrap_err().to_string();
    for (csv, first, second, var) in [
        ("Title,City,City\nR,Paris,Rome", 2, 3, "City"),
        ("Title,City,City\nR,Paris,", 2, 3, "City"),
        ("City,Title,City\nParis,x,Rome", 1, 3, "City"),
        ("Title,Shown,#Shown\nR,true,false", 2, 3, "Shown"),
        ("Title\t@Photo\t@ Photo\nx\ta.png\tb.png", 2, 3, "Photo"),
    ] {
        let err = error(&mut s, csv);
        assert!(err.contains(&format!("columns {first} and {second} both name the variable `{var}`")), "{csv}: {err}");
    }
    let vars = &s.doc().unwrap().doc.variables;
    assert_eq!(vars.variables.len(), 1);
    assert!(vars.datasets.is_empty());
}

/// While the variables are locked, an import is refused when a header cell would define a
/// variable, as New Variable is, and a file whose headers all name variables imports.
#[test]
fn locked_variables_refuse_header_cells_that_define_variables() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Shown", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Title", "kind": "text"})).unwrap();
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    for csv in ["#Shown,Title,New\ntrue,x,n", "@Photo\nb.png", "Title,#Fresh\nx,true"] {
        let e = s.execute("dataset.import", &json!({"csv": csv})).unwrap_err();
        assert!(matches!(&e, EngineError::Disabled(cmd, why) if cmd == "dataset.import" && why == "variables are locked"), "{csv}: {e}");
    }
    let vars = &s.doc().unwrap().doc.variables;
    assert!(vars.variables.len() == 2 && vars.datasets.is_empty(), "a refused import defines and imports nothing");

    let imp = s.execute("dataset.import", &json!({"csv": "#Shown,Title\ntrue,x"})).unwrap();
    assert_eq!((imp["imported"].as_u64(), imp["defined"].clone()), (Some(1), json!([])));
    s.execute("variable.lock", &json!({"locked": false})).unwrap();
    let imp = s.execute("dataset.import", &json!({"csv": "New\nn"})).unwrap();
    assert_eq!(imp["defined"], json!(["New"]));
}

/// Import / export datasets as CSV: one column per variable and no dataset names; round-trip keeps
/// the values in order, and the rows come back as Data Set 1, 2.
#[test]
fn datasets_csv_round_trips_and_rejects_bad_input() {
    let dir = Folder::new("vars-csv");
    let red_path = dir.file("red.png");
    let blue_path = dir.file("blue.png");
    write(&red_path, &png(8, 8, RED));
    write(&blue_path, &png(8, 8, BLUE));

    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    let img = place(&mut s, &red_path);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [img.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Alice", "Show": true, "Photo": red_path}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Bob", "Show": false, "Photo": blue_path}})).unwrap();

    let exported = s.execute("dataset.export", &json!({})).unwrap();
    let csv = exported["csv"].as_str().unwrap().to_string();
    assert!(csv.starts_with("Name,#Show,@Photo\n"), "{csv}");
    assert!(csv.contains("Alice") && csv.contains("Bob") && csv.contains("false"), "{csv}");

    // Import again, which replaces A and B, and apply the second row.
    let imp = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!((imp["imported"].as_u64(), &imp["deletedDataSets"]), (Some(2), &json!(["A", "B"])));
    s.execute("dataset.select", &json!({"name": "Data Set 2"})).unwrap();
    assert_eq!(plain(&s, t), "Bob");
    assert!(!s.doc().unwrap().doc.node(r).unwrap().visible);
    assert_eq!(image(&s, img).link.as_ref().map(|l| l.path.as_str()), Some(blue_path.as_str()));

    // Re-import replaces the rows and defines nothing; a bad visibility value is an error.
    let again = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!((again["imported"].as_u64(), &again["deletedDataSets"]), (Some(2), &json!(["Data Set 1", "Data Set 2"])));
    assert_eq!(again["defined"], json!([]));
    assert!(s.execute("dataset.import", &json!({"csv": "Show\nmaybe"})).is_err());

    let out = dir.file("sets.csv");
    s.execute("dataset.export", &json!({"path": out})).unwrap();
    let from_file = s.execute("dataset.import", &json!({"path": out})).unwrap();
    assert_eq!(from_file["names"], json!(["Data Set 1", "Data Set 2"]));

    // One undo undoes the last import's replacements.
    s.execute("edit.undo", &json!({})).unwrap();
}

/// A CSV that isn't UTF-8 is read as Windows-1252. UTF-8 files, with or without a byte-order mark,
/// read as before, and a file that starts with the UTF-8 byte-order mark but isn't UTF-8 is refused.
#[test]
fn datasets_csv_reads_windows_1252_files() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "City", "kind": "text"})).unwrap();
    let import = |s: &mut Session, bytes: &[u8]| s.execute("dataset.import", &json!({"dataBase64": vectorcraft_format::base64_encode(bytes)}));
    let value = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get("City")).cloned();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    let imp = import(&mut s, b"City\r\nJos\xe9\r\n\x80 5 \x96 \x93Caf\xe9\x94\r\n").unwrap();
    assert_eq!(imp["names"], json!(["Data Set 1", "Data Set 2"]));
    assert_eq!(value(&s, "Data Set 1"), text_value("José"));
    assert_eq!(value(&s, "Data Set 2"), text_value("€ 5 – “Café”"));
    import(&mut s, "City\nJosé\n".as_bytes()).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("José"));
    import(&mut s, "\u{feff}City\nZoë\n".as_bytes()).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("Zoë"));
    let e = import(&mut s, b"\xef\xbb\xbfCity\nJos\xe9\n").unwrap_err().to_string();
    assert!(e.contains("CSV is not UTF-8"), "{e}");
    assert_eq!(value(&s, "Data Set 1"), text_value("Zoë"));
}

/// A CSV that starts with a UTF-16 byte-order mark is read as UTF-16, and
/// one that isn't valid UTF-16 is refused. A file with NUL bytes and no byte-order mark that isn't
/// UTF-16 is refused. A text value holding NUL imports back from the `csv` that `dataset.export`
/// returns.
#[test]
fn datasets_csv_reads_utf16_files() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "City", "kind": "text"})).unwrap();
    let import = |s: &mut Session, bytes: &[u8]| s.execute("dataset.import", &json!({"dataBase64": vectorcraft_format::base64_encode(bytes)}));
    let value = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get("City")).cloned();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    let utf16 = |bom: &[u8], text: &str, le: bool| -> Vec<u8> {
        let units = text.encode_utf16().flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() });
        bom.iter().copied().chain(units).collect()
    };
    import(&mut s, &utf16(b"\xff\xfe", "City\r\nZoë 😀\r\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("Zoë 😀"));
    import(&mut s, &utf16(b"\xfe\xff", "City\nJosé\n", false)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("José"));
    let mut odd = utf16(b"\xff\xfe", "City\nx\n", true);
    odd.push(b'y');
    let e = import(&mut s, &odd).unwrap_err().to_string();
    assert!(e.contains("CSV is not UTF-16"), "{e}");
    let e = import(&mut s, &[b"\xff\xfe".as_slice(), "City\nAB,".as_bytes(), b"\x00\xd8"].concat()).unwrap_err().to_string();
    assert!(e.contains("CSV is not UTF-16"), "{e}");
    let e = import(&mut s, b"City\nx\0\n").unwrap_err().to_string();
    assert!(e.contains("CSV holds NUL bytes"), "{e}");
    assert_eq!(value(&s, "Data Set 1"), text_value("José"), "a refused file changes nothing");
    s.execute("dataset.set", &json!({"name": "Data Set 1", "values": {"City": "a\u{0}b"}})).unwrap();
    let csv = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    s.execute("dataset.delete", &json!({"names": ["Data Set 1"]})).unwrap();
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("a\u{0}b"));
}

/// A CSV in UTF-16 without a byte-order mark, with a NUL byte in at least half of its units, is
/// read in the byte order that reads a line break: in either order, with characters whose bytes
/// read as a line break, a quote or NUL, and when its bytes are also valid UTF-8. Files with fewer
/// NUL bytes, that read a line break in both orders, that aren't valid UTF-16 in it, that hold a
/// NUL character or that have an odd length are refused.
#[test]
fn datasets_csv_reads_utf16_files_without_a_byte_order_mark() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "City", "kind": "text"})).unwrap();
    let import = |s: &mut Session, bytes: &[u8]| s.execute("dataset.import", &json!({"dataBase64": vectorcraft_format::base64_encode(bytes)}));
    let value = |s: &Session, name: &str| s.doc().unwrap().doc.variables.dataset(name).and_then(|d| d.values.get("City")).cloned();
    let text_value = |v: &str| Some(vectorcraft_doc::DataValue::Text(v.into()));
    let utf16 = |text: &str, le: bool| -> Vec<u8> { text.encode_utf16().flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() }).collect() };
    import(&mut s, &utf16("City\r\nParis\r\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("Paris"));
    import(&mut s, &utf16("City\nZoë 😀\n", false)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("Zoë 😀"));
    // U+4E00's low byte is NUL, U+010A holds a `\n` byte and U+2200 a `"` byte; all three files
    // are valid UTF-8 too.
    import(&mut s, &utf16("City\n一\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("一"));
    import(&mut s, &utf16("City\nĊ\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("Ċ"));
    import(&mut s, &utf16("City\n∀∀∀\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("∀∀∀"));
    // A file with no line break has no data rows in either byte order.
    for bytes in [utf16("City", true), utf16("City", false), b"\0aa\0".to_vec()] {
        let e = import(&mut s, &bytes).unwrap_err().to_string();
        assert!(e.contains("CSV has a header but no data rows"), "{e}");
    }
    // With no line break, the side of each unit that holds the NUL byte gives the byte order, and a
    // tie is little-endian.
    let order = crate::cmd::utf16_order_without_mark;
    assert_eq!(order(&utf16("City", false)), Some(false));
    assert_eq!(order(&utf16("City", true)), Some(true));
    assert_eq!(order(b"\0aa\0"), Some(true));
    assert_eq!(order(&[utf16("City\n", false), vec![0x0A]].concat()), Some(false), "an odd last byte is left out");
    // Read big-endian, this one-line file ends in an unpaired surrogate.
    let e = import(&mut s, b"\0a\0b\xd8\0").unwrap_err().to_string();
    assert!(e.contains("CSV holds NUL bytes"), "{e}");
    import(&mut s, &utf16("City\tName\n一二三丁目\tKai\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("一二三丁目"));
    // Most units hold their NUL byte where a big-endian file would (U+4E00); the line breaks
    // give the byte order.
    import(&mut s, &utf16("City\n一一一一一一一一一一二\n", true)).unwrap();
    assert_eq!(value(&s, "Data Set 1"), text_value("一一一一一一一一一一二"));
    // Windows-1252 and UTF-8 text with stray NUL bytes (the first with `\n\0` units), UTF-16 with
    // fewer than half of its units holding a NUL byte, and, last, two files that read a line break
    // in both byte orders (U+0D00 reads as `\r` and U+0A00 as `\n` big-endian).
    let refused: [&[u8]; 9] = [
        b"Caf\xe9\n\0Lyon\n\0",
        b"Cit\0\n",
        b"City\nx\0\n",
        &utf16("City\n丁丁丁丁丁丁丁丁丁丁\n", true),
        &utf16("City\na\u{0}\n", true),
        &[utf16("City\n", true), vec![0x00, 0xD8], utf16("\n", true)].concat(),
        &[utf16("City\n", false), vec![0xDC, 0x00], utf16("\n", false)].concat(),
        &utf16("City\n\u{0D00}\u{0D00}\u{0D00}\n", true),
        &utf16("City\u{0A00}\nParis\n", true),
    ];
    for bytes in refused {
        let e = import(&mut s, bytes).unwrap_err().to_string();
        assert!(e.contains("CSV holds NUL bytes"), "{bytes:?}: {e}");
    }
    assert_eq!(value(&s, "Data Set 1"), text_value("一一一一一一一一一一二"), "a refused file changes nothing");
}

/// A data set of [`library`]: its name, and each variable's name with its paragraphs.
type LibrarySet<'a> = (&'a str, &'a [(&'a str, &'a [&'a str])]);

/// A variable library written from its public grammar: a document type declaration with the
/// namespace entities, `variableSets` › `variableSet` › `variables` with one `variable` element per
/// `(varName, trait)`, then `sampleDataSets` with one `sampleDataSet` per data set, holding an
/// element per variable with a `p` element per paragraph.
fn library(vars: &[(&str, &str)], sets: &[LibrarySet]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" [\n\
         \t<!ENTITY ns_vars \"http://ns.adobe.com/Variables/1.0/\">\n\
         \t<!ENTITY ns_custom \"http://ns.adobe.com/GenericCustomNamespace/1.0/\">\n\
         \t<!ENTITY ns_flows \"http://ns.adobe.com/Flows/1.0/\">\n\
         ]>\n<svg>\n<variableSets xmlns=\"&ns_vars;\">\n<variableSet varSetName=\"binding1\" locked=\"none\">\n<variables>\n",
    );
    for (name, kind) in vars {
        x += &format!("<variable varName=\"{name}\" trait=\"{kind}\" category=\"&ns_flows;\"></variable>\n");
    }
    x += "</variables>\n<v:sampleDataSets xmlns:v=\"&ns_vars;\" xmlns=\"&ns_custom;\">\n";
    for (set, values) in sets {
        x += &format!("<v:sampleDataSet dataSetName=\"{set}\">\n");
        for (var, paras) in *values {
            let paras: String = paras.iter().map(|p| format!("<p>{p}</p>")).collect();
            x += &format!("<{var}>{paras}</{var}>\n");
        }
        x += "</v:sampleDataSet>\n";
    }
    x + "</v:sampleDataSets>\n</variableSet>\n</variableSets>\n</svg>\n"
}

/// Load Variable Library defines the library's text variables, unbound, and adds its data sets,
/// in one undo step. A value is the text of the `p` elements, one paragraph each; an element
/// without a `p` gives no value. A file, and base64 with a UTF-8 byte-order mark, load the same.
#[test]
fn a_variable_library_defines_text_variables_and_data_sets() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let xml = library(
        &[("Name", "textcontent"), ("Note", "textcontent")],
        &[("Row 1", &[("Name", &["Bravo"]), ("Note", &["One", "Two &amp; three"])]), ("Row 2", &[("Name", &["Charlie"]), ("Note", &[])])],
    );
    let r = s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(r["variables"], json!(["Name", "Note"]));
    assert_eq!((r["deleted"].clone(), r["deletedDataSets"].clone()), (json!([]), json!([])));
    assert_eq!(r["names"], json!(["Row 1", "Row 2"]));
    assert_eq!((r.get("skipped"), r.get("warning")), (None, None));
    let listed = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(listed["variables"], json!([{"name": "Name", "kind": "text", "bindings": 0}, {"name": "Note", "kind": "text", "bindings": 0}]));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "Bravo"}, "Note": {"text": "One\nTwo & three"}}));
    assert_eq!(sets["datasets"][1]["values"], json!({"Name": {"text": "Charlie"}}));
    assert_eq!(sets["active"], Value::Null);
    assert_eq!(plain(&s, t), "Alice", "loading binds nothing and applies nothing");

    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.select", &json!({"name": "Row 2"})).unwrap();
    assert_eq!(plain(&s, t), "Charlie");

    // One undo step each: the select, the bind, then the load.
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    let vars = &s.doc().unwrap().doc.variables;
    assert!(vars.variables.is_empty() && vars.datasets.is_empty());

    let dir = Folder::new("vars-library");
    let path = dir.file("library.xml");
    write(&path, xml.as_bytes());
    let from_file = s.execute("variable.loadLibrary", &json!({"path": path})).unwrap();
    assert_eq!(from_file["names"], json!(["Row 1", "Row 2"]));
    let bom = [b"\xEF\xBB\xBF".as_slice(), xml.as_bytes()].concat();
    let from_base64 = s.execute("variable.loadLibrary", &json!({"dataBase64": vectorcraft_format::base64_encode(&bom)})).unwrap();
    // The library declares the document's text variables: they stay, and only the data sets go.
    assert_eq!((from_base64["deleted"].clone(), from_base64["deletedDataSets"].clone()), (json!([]), json!(["Row 1", "Row 2"])));
    assert_eq!(s.doc().unwrap().doc.variables.datasets.len(), 2);
}

/// The Variables panel's Import… reads a data source by its extension, in any case: a .csv, .tsv
/// or .txt file as Import Data Sets… reads it, and an .xml file as Load Variable Library… reads it.
/// Any other extension, or none, is refused before the file is read.
#[test]
fn variable_import_reads_a_data_source_by_its_extension() {
    let dir = Folder::new("vars-import");
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();

    for name in ["rows.csv", "rows.TSV", "rows.txt"] {
        let path = dir.file(name);
        write(&path, b"Name\nAnn\nBob\n");
        let r = s.execute("variable.import", &json!({"path": path})).unwrap();
        assert_eq!((r["format"].clone(), r["names"].clone()), (json!("csv"), json!(["Data Set 1", "Data Set 2"])), "{name}");
    }
    s.execute("dataset.select", &json!({"name": "Data Set 2"})).unwrap();
    assert_eq!(plain(&s, t), "Bob");

    let xml = r#"<variableSets><variableSet><variables><variable varName="Name" trait="textcontent"/></variables><sampleDataSets><sampleDataSet dataSetName="Row 1"><Name><p>Charlie</p></Name></sampleDataSet></sampleDataSets></variableSet></variableSets>"#;
    let path = dir.file("library.Xml");
    write(&path, xml.as_bytes());
    let r = s.execute("variable.import", &json!({"path": path})).unwrap();
    assert_eq!((r["format"].clone(), r["names"].clone(), r["deleted"].clone()), (json!("xml"), json!(["Row 1"]), json!([])));
    // The library declares the bound text variable, so its binding stays.
    s.execute("dataset.select", &json!({"name": "Row 1"})).unwrap();
    assert_eq!(plain(&s, t), "Charlie");

    // The extension picks the reader: CSV text in an .xml file goes to the library reader, which
    // refuses it, and a library in a .csv file goes to the CSV reader.
    let csv_in_xml = dir.file("rows.xml");
    write(&csv_in_xml, b"Name\nAnn\n");
    let e = s.execute("variable.import", &json!({"path": csv_in_xml})).unwrap_err().to_string();
    assert!(e.contains("variable.loadLibrary"), "{e}");
    let xml_in_csv = dir.file("library.csv");
    write(&xml_in_csv, xml.as_bytes());
    let e = s.execute("variable.import", &json!({"path": xml_in_csv})).unwrap_err().to_string();
    assert!(e.contains("dataset.import"), "{e}");

    // Other extensions, or none, are refused before the file is read, so a missing file gives the
    // same error; the data sets stay as they were.
    let refused = "Import reads a data source file ending in .csv, .tsv, .txt or .xml";
    for (name, exists) in [("rows.json", true), ("rows", true), ("rows.csv.bak", true), ("missing.ai", false)] {
        let path = dir.file(name);
        if exists {
            write(&path, b"Name\nAnn\n");
        }
        let e = s.execute("variable.import", &json!({"path": path})).unwrap_err().to_string();
        assert!(e.contains(refused), "{name}: {e}");
    }
    let names: Vec<String> = s.doc().unwrap().doc.variables.datasets.iter().map(|d| d.name.clone()).collect();
    assert_eq!(names, ["Row 1"]);

    // `path` is required, and the command takes no other parameter.
    for (bad, says) in [(json!({}), "missing `path`"), (json!({"path": 3}), "`path` must be a string")] {
        let e = s.execute("variable.import", &bad).unwrap_err().to_string();
        assert!(e.contains(says), "{bad}: {e}");
    }
    let e = s.execute("variable.import", &json!({"path": dir.file("rows.csv"), "csv": "Name\nX\n"})).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `csv`"), "{e}");
}

/// Load Variable Library replaces the document's variables and data sets: every variable goes with
/// its bindings and values, a variable of another kind with a library variable's name included,
/// and every data set goes, the active one included. A text variable the library also declares
/// stays bound (#4136), and the library's data sets then change its text. The highlight of a
/// variable that went highlights nothing. Undo brings back the variables, bindings, data sets and
/// active data set as they were.
#[test]
fn a_variable_library_replaces_every_variable_and_data_set() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    for (name, kind, id) in [("Name", "text", t), ("Title", "visibility", r), ("Kept", "visibility", r)] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        s.execute("variable.bind", &json!({"variable": name, "ids": [id.0]})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Old", "Title": true}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Other", "values": {"Name": "Stays", "Title": false, "Kept": true}})).unwrap();
    s.execute("dataset.select", &json!({"name": "Other"})).unwrap();
    s.execute("variable.highlight", &json!({"variable": "Kept"})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();

    let xml = library(&[("Name", "textcontent"), ("Title", "textcontent")], &[("A", &[("Name", &["New"]), ("Title", &["Heading"])])]);
    let loaded = s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(loaded["deleted"], json!(["Title", "Kept"]));
    assert_eq!((loaded["deletedDataSets"].clone(), loaded["names"].clone()), (json!(["A", "Other"]), json!(["A"])));
    let listed = s.execute("variable.list", &json!({})).unwrap();
    assert_eq!(listed["variables"], json!([{"name": "Name", "kind": "text", "bindings": 1}, {"name": "Title", "kind": "text", "bindings": 0}]));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"].as_array().map(Vec::len), Some(1));
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "New"}, "Title": {"text": "Heading"}}));
    assert_eq!(sets["active"], Value::Null);
    let bindings = &s.doc().unwrap().doc.variables.bindings;
    assert_eq!(bindings.len(), 1, "the bindings went with the variables, but for Name's");
    assert_eq!(bindings.get(&t).map(|v| v.len()), Some(1));
    assert!(s.doc().unwrap().variables_highlight.is_none(), "the highlighted variable went");
    assert_eq!(plain(&s, t), "Stays", "loading applies nothing");
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert_eq!(plain(&s, t), "New", "the library's data set changes the text bound to Name");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.variables, before, "one undo step brings everything back");
}

/// An import or a library load that leaves the variables and data sets as they were (the same CSV
/// imported again, the same rows tab-separated, the file Export Data Sets writes, the same library
/// loaded again) records no undo step: the step to redo stays, and the document stays unmodified.
/// An import or load that changes something is still one undo step.
#[test]
fn an_import_or_library_load_that_changes_nothing_records_no_undo_step() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let csv = "Name,#Shown\nAnn,true\nBob,false\n";
    s.execute("dataset.import", &json!({"csv": csv})).unwrap();
    let exported = s.execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string();
    for csv in [csv, "Name\t#Shown\nAnn\ttrue\nBob\tfalse\n", exported.as_str()] {
        super::select_with_a_step_to_redo(&mut s, &[t]);
        let before = super::history(&s);
        assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
        let r = s.execute("dataset.import", &json!({"csv": csv})).unwrap();
        assert_eq!((super::history(&s), r["imported"].clone()), (before, json!(2)), "{csv}");
    }
    // A file with one of the two rows replaces both data sets with one, which is a change.
    for csv in ["Name,#Shown\nAnn,true\n", "Name\nCy\n"] {
        super::select_with_a_step_to_redo(&mut s, &[t]);
        let undo = super::history(&s).0;
        s.execute("dataset.import", &json!({"csv": csv})).unwrap();
        assert_eq!(super::history(&s), (undo + 1, 0, true), "{csv}");
    }

    let xml = library(&[("Name", "textcontent")], &[("A", &[("Name", &["Ann"])]), ("B", &[("Name", &["Bob"])])]);
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    super::select_with_a_step_to_redo(&mut s, &[t]);
    let before = super::history(&s);
    let r = s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!((super::history(&s), r["names"].clone()), (before, json!(["A", "B"])));
    // A bound variable the library declares keeps its binding: loading it again changes nothing.
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    super::select_with_a_step_to_redo(&mut s, &[t]);
    let before = super::history(&s);
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(super::history(&s), before);
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"][0]["bindings"], json!(1));
    // A library of other variables is a change: it deletes Name with its binding.
    let other = library(&[("Note", "textcontent")], &[("A", &[("Note", &["Hi"])])]);
    let undo = super::history(&s).0;
    s.execute("variable.loadLibrary", &json!({"xml": other})).unwrap();
    assert_eq!(super::history(&s), (undo + 1, 0, true));

    // While the variables are locked, a library of the variables the document has, with their
    // kinds, still loads its data sets, and loading it again changes nothing.
    let mut s = session();
    let t = text(&mut s, "Alice");
    let xml = library(&[("Shown", "other")], &[("B", &[])]);
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    super::select_with_a_step_to_redo(&mut s, &[t]);
    let before = super::history(&s);
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(super::history(&s), before);
}

/// A library that is refused leaves the document's variables and data sets as they were.
#[test]
fn a_refused_variable_library_deletes_nothing() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Old"}})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();
    let dup = library(&[("Name", "textcontent")], &[("B", &[]), ("B", &[])]);
    assert!(s.execute("variable.loadLibrary", &json!({"xml": dup})).is_err());
    assert_eq!(s.doc().unwrap().doc.variables, before);
}

/// A library of every kind, in the layout the public grammar gives: visibility (`visibility`),
/// image (`fileref`) and graph (`graphdata`) variables beside a text variable, a variable without a
/// `trait` and one whose `trait` VectorCraft doesn't know, with values in the forms
/// [`a_variable_library_defines_every_kind_with_its_values`] reads.
fn every_kind_library() -> String {
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
     <!DOCTYPE svg [<!ENTITY ns_vars \"http://ns.adobe.com/Variables/1.0/\"><!ENTITY ns_custom \"http://ns.adobe.com/GenericCustomNamespace/1.0/\">]>\n\
     <svg><variableSets xmlns=\"&ns_vars;\"><variableSet varSetName=\"binding1\" locked=\"none\"><variables>\
     <variable varName=\"Name\" trait=\"textcontent\"/><variable varName=\"Shown\" trait=\"visibility\"/>\
     <variable varName=\"Photo\" trait=\"fileref\"/><variable varName=\"Chart\" trait=\"graphdata\"/>\
     <variable varName=\"Loose\"/><variable varName=\"Odd\" trait=\"somethingelse\"/></variables>\
     <v:sampleDataSets xmlns:v=\"&ns_vars;\" xmlns=\"&ns_custom;\">\
     <v:sampleDataSet dataSetName=\"A\"><Name><p>Bravo</p></Name><Shown>true</Shown>\
     <Photo>\n\t\tfile:////Users/me/Art%20Work/logo%23one.png\n\t\t</Photo>\
     <Chart><data numDataColumns=\"3\"><propertyRow key=\"name\"><value></value><value type=\"string\">North</value><value type=\"string\">South</value></propertyRow>\
     <values><row><value key=\"name\" type=\"string\">Q1</value><value>10</value><value>2.5</value></row>\
     <row><value key=\"name\">2024</value><value></value><value>-4</value></row></values></data></Chart>\
     <Loose></Loose><Odd>ignored</Odd></v:sampleDataSet>\
     <v:sampleDataSet dataSetName=\"B\"><Shown> FALSE </Shown><Photo>C:\\Art\\logo.png</Photo>\
     <Chart><data numDataColumns=\"2\"><values><row><value key=\"name\"></value><value>7</value><value>8</value></row></values></data></Chart></v:sampleDataSet>\
     <v:sampleDataSet dataSetName=\"C\"><Shown/><Photo>  </Photo><Chart>\n</Chart></v:sampleDataSet>\
     </v:sampleDataSets></variableSet></variableSets></svg>\n"
        .to_string()
}

/// Load Variable Library defines a library's variables of every kind, unbound, with their values:
/// a visibility value from `true` or `false` in any case, an image value from a file's absolute
/// path or a `file:` URL (escapes decoded, the white space round it left out, the file not read),
/// and a graph value from a `data` element, as the CSV Graph Data takes (series from its
/// `propertyRow`, a category from each row's `key="name"` value, blanks where a row has no
/// number). A variable without a `trait`, or with one VectorCraft doesn't know, is defined of
/// unknown kind, without values. An element holding only white space gives no value.
#[test]
fn a_variable_library_defines_every_kind_with_its_values() {
    let mut s = session();
    let r = s.execute("variable.loadLibrary", &json!({"xml": every_kind_library()})).unwrap();
    assert_eq!(r["variables"], json!(["Name", "Shown", "Photo", "Chart", "Loose", "Odd"]));
    let vars = &s.doc().unwrap().doc.variables;
    let kinds: Vec<(&str, &str)> = vars.variables.iter().map(|v| (v.name.as_str(), v.kind.label())).collect();
    assert_eq!(kinds, [("Name", "text"), ("Shown", "visibility"), ("Photo", "image"), ("Chart", "graph"), ("Loose", "unknown"), ("Odd", "unknown")]);
    assert!(vars.bindings.is_empty());
    use vectorcraft_doc::DataValue::{Graph, Image, Text, Visible};
    let a = &vars.dataset("A").unwrap().values;
    assert_eq!(a.get("Name"), Some(&Text("Bravo".into())));
    assert_eq!(a.get("Shown"), Some(&Visible(true)));
    assert_eq!(a.get("Photo"), Some(&Image("/Users/me/Art Work/logo#one.png".into())));
    assert_eq!(a.get("Chart"), Some(&Graph(",North,South\nQ1,10,2.5\n\"2024\",,-4".into())));
    assert_eq!((a.get("Loose"), a.get("Odd")), (None, None));
    let b = &vars.dataset("B").unwrap().values;
    assert_eq!((b.get("Shown"), b.get("Photo")), (Some(&Visible(false)), Some(&Image("C:\\Art\\logo.png".into()))));
    assert_eq!(b.get("Chart"), Some(&Graph(",,\n7,8".into())));
    assert!(vars.dataset("C").unwrap().values.is_empty(), "{:?}", vars.dataset("C"));
}

/// A library's visibility, image and graph variables drive the art they are bound to: a variable
/// the document already has with the same name and kind stays bound (#4136), so selecting a
/// library's data set shows or hides the object, swaps the linked image's path and replaces the
/// graph's data. A variable of the same name and another kind is replaced, and its bindings go.
#[test]
fn a_variable_library_keeps_bound_variables_of_every_kind() {
    let mut s = session();
    let r = rect(&mut s);
    let graph = s.execute("graph.create", &json!({"type": "column", "x": 10, "y": 10, "width": 120, "height": 80, "csv": ",a\nX,1"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    for (name, kind, id) in [("Shown", "visibility", r.0), ("Chart", "graph", graph), ("Photo", "text", r.0)] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        if kind != "text" {
            s.execute("variable.bind", &json!({"variable": name, "ids": [id]})).unwrap();
        }
    }
    let loaded = s.execute("variable.loadLibrary", &json!({"xml": every_kind_library()})).unwrap();
    assert_eq!(loaded["deleted"], json!(["Photo"]), "Photo is an image variable in the library");
    let listed = s.execute("variable.list", &json!({})).unwrap();
    let bindings: Vec<(String, u64)> =
        listed["variables"].as_array().unwrap().iter().map(|v| (v["name"].as_str().unwrap().to_string(), v["bindings"].as_u64().unwrap())).collect();
    assert_eq!(bindings.iter().find(|(n, _)| n == "Shown").map(|b| b.1), Some(1));
    assert_eq!(bindings.iter().find(|(n, _)| n == "Chart").map(|b| b.1), Some(1));
    s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.node(r).unwrap().visible, "Shown is false in B");
    let csv = doc.node(NodeId(graph)).and_then(|n| n.extras().graph.as_ref()).map(|g| g.to_csv());
    assert_eq!(csv.as_deref(), Some(",,\n7,8\n"), "B's graph data");
}

/// A library that isn't one, or that breaks its grammar or the caps, is refused, and the document
/// is left as it was.
#[test]
fn malformed_variable_libraries_are_refused() {
    // Two of them are nested 300 deep.
    vectorcraft_testkit::with_stack(2 << 20, || {
        refuse_malformed_libraries();
    });
}

fn refuse_malformed_libraries() {
    let mut s = session();
    let ok = library(&[("Name", "textcontent")], &[("A", &[("Name", &["x"])])]);
    let deep = format!("{}<variableSets/>{}", "<a>".repeat(300), "</a>".repeat(300));
    let markup = "<!DOCTYPE svg [<!ENTITY deep \"<a><a></a></a>\">]><svg>&deep;<variableSets/></svg>".to_string();
    // A document type declaration in a comment before the real one, and markup reached through
    // another entity.
    let hidden = format!("<!-- <!DOCTYPE svg> -->{markup}");
    let nested = "<!DOCTYPE svg [<!ENTITY a \"&b;&b;\"><!ENTITY b 'x'>]><svg>&a;<variableSets/></svg>".to_string();
    let parameter = "<!DOCTYPE svg [<!ENTITY % p \"x\">]><svg><variableSets/></svg>".to_string();
    let element = "<!DOCTYPE svg [<!ELEMENT svg ANY>]><svg><variableSets/></svg>".to_string();
    // A `>` and a comment opener inside a quoted system identifier, before elements nested too deep.
    let quoted = format!("<!DOCTYPE svg SYSTEM \"x><!--\"><svg>{}<variableSets/>{}</svg>", "<a>".repeat(300), "</a>".repeat(300));
    let entities: String = (0..65).map(|i| format!("<!ENTITY e{i} \"x\">")).collect();
    let many_entities = format!("<!DOCTYPE svg [{entities}]><svg><variableSets/></svg>");
    // 1 KiB of text referenced 9,000 times.
    let expanding = format!("<!DOCTYPE svg [<!ENTITY big \"{}\">]><svg>{}<variableSets/></svg>", "x".repeat(1024), "&big;".repeat(9000));
    // References that expand to just under the cap, then a comment that takes the text past it.
    let then_literal = format!(
        "<!DOCTYPE svg [<!ENTITY big \"{}\">]><svg>{}<!--{}--><variableSets/></svg>",
        "x".repeat(1024),
        "&big;".repeat(8000),
        " ".repeat(300_000)
    );
    // A library of one variable `Shown` of the trait given, and a data set holding `value`.
    let kind_value = |t: &str, value: &str| {
        format!(
            "<variableSets><variableSet><variables><variable varName=\"Shown\" trait=\"{t}\"/></variables>\
             <sampleDataSets><sampleDataSet dataSetName=\"A\">{value}</sampleDataSet></sampleDataSets></variableSet></variableSets>"
        )
    };
    // A library graph value of more rows or series than a graph holds.
    let rows_past = format!("<Shown><data><values>{}</values></data></Shown>", "<row><value>1</value></row>".repeat(10_001));
    let series_past =
        format!("<Shown><data><values><row><value key=\"name\">Q</value>{}</row></values></data></Shown>", "<value>1</value>".repeat(257));
    // 2,000 rows of 20 values of eight digits are more CSV than a graph value holds.
    let row = format!("<row>{}</row>", "<value>12345678</value>".repeat(20));
    let long_graph = format!("<Shown><data><values>{}</values></data></Shown>", row.repeat(2_000));
    let cases = [
        ("not well-formed XML", "<variableSets><variableSet>".to_string()),
        ("not well-formed XML", ok.replace("<p>x</p>", "<p>A&missing;B</p>")),
        ("not well-formed XML", ok.replace("</variableSets>", "")),
        ("not well-formed XML", ok.replace("varName=\"Name\"", "varName=\"Name\" varName=\"Other\"")),
        ("not well-formed XML", ok.replace("<variable ", "<variable xmlns:a=\"urn:test\" xmlns:b=\"urn:test\" a:id=\"1\" b:id=\"2\" ")),
        ("missing `varName`", ok.replace("varName=\"Name\"", "xmlns:m=\"urn:metadata\" m:varName=\"Name\"")),
        ("no `variableSets` element", "<svg><variables/></svg>".to_string()),
        ("declares no variables", "<variableSets><variableSet><variables/></variableSet></variableSets>".to_string()),
        ("is declared twice", library(&[("Name", "textcontent"), ("Name", "textcontent")], &[])),
        ("for `Shown` that isn't `true` or `false`", kind_value("visibility", "<Shown>maybe</Shown>")),
        ("for `Shown` that isn't `true` or `false`", kind_value("visibility", "<Shown><p>true</p></Shown>")),
        ("for `Shown` that isn't a file's absolute path or `file:` URL", kind_value("fileref", "<Shown>logo.png</Shown>")),
        ("for `Shown` that isn't a file's absolute path or `file:` URL", kind_value("fileref", "<Shown>C:logo.png</Shown>")),
        ("for `Shown` that isn't a file's absolute path or `file:` URL", kind_value("fileref", "<Shown>file:logo.png</Shown>")),
        ("for `Shown` that isn't a graph's `data` element", kind_value("graphdata", "<Shown>1,2</Shown>")),
        ("for `Shown` that isn't a graph's `data` element", kind_value("graphdata", "<Shown><values/></Shown>")),
        ("for `Shown` that isn't a graph's `data` element", kind_value("graphdata", "<Shown><data/><data/></Shown>")),
        ("graph value for `Shown` longer than 262144 bytes", kind_value("graphdata", &long_graph)),
        ("graph value for `Shown` with more than 10000 rows or 256 series", kind_value("graphdata", &rows_past)),
        ("graph value for `Shown` with more than 10000 rows or 256 series", kind_value("graphdata", &series_past)),
        ("missing `varName`", ok.replace("varName=\"Name\"", "varName=\" \"")),
        ("missing `dataSetName`", ok.replace(" dataSetName=\"A\"", "")),
        ("data set `A` is declared twice", library(&[("Name", "textcontent")], &[("A", &[]), ("A", &[])])),
        ("which the library doesn't declare", library(&[("Name", "textcontent")], &[("A", &[("Nmae", &["x"])])])),
        ("holds two values for `Name`", library(&[("Name", "textcontent")], &[("A", &[("Name", &["x"]), ("Name", &["y"])])])),
        ("nests elements more than 256 deep", deep),
        ("something other than entities of plain text", markup),
        ("something other than entities of plain text", hidden),
        ("something other than entities of plain text", nested),
        ("something other than entities of plain text", parameter),
        ("something other than entities of plain text", element),
        ("nests elements more than 256 deep", quoted),
        ("more than 64 entities", many_entities),
        ("entities expand to more than", expanding),
        ("entities expand to more than", then_literal),
        ("larger than", format!("{ok}<!--{}-->", " ".repeat(8 << 20))),
    ];
    for (why, xml) in cases {
        let e = s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap_err().to_string();
        assert!(e.contains(why), "{why}: {e}");
    }
    let names: Vec<String> = (0..257).map(|i| format!("V{i}")).collect();
    let many: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "textcontent")).collect();
    let e = s.execute("variable.loadLibrary", &json!({"xml": library(&many, &[])})).unwrap_err().to_string();
    assert!(e.contains("more than 256 variables"), "{e}");
    // A Latin-1 é in a comment.
    let latin1 = [ok.as_bytes(), b"<!-- \xE9 -->"].concat();
    let e = s.execute("variable.loadLibrary", &json!({"dataBase64": vectorcraft_format::base64_encode(&latin1)})).unwrap_err().to_string();
    assert!(e.contains("not UTF-8"), "{e}");
    let e = s.execute("variable.loadLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("give `path`, `xml` or `dataBase64`"), "{e}");
    let vars = &s.doc().unwrap().doc.variables;
    assert!(vars.variables.is_empty() && vars.datasets.is_empty(), "a refused library loads nothing");
}

/// Entities whose values hold plain text expand to it, in attribute values too, and a reference in
/// a CDATA section stays as written.
#[test]
fn a_variable_library_expands_entities_of_plain_text() {
    let mut s = session();
    let xml = "<!DOCTYPE svg [<!ENTITY a \"x\"><!ENTITY b 'y \"z\"'>]><svg><variableSets><variableSet><variables>\
               <variable varName=\"Name\" trait=\"textcontent\"/></variables><sampleDataSets><sampleDataSet dataSetName=\"&b;\">\
               <Name><p>&a;-&b;-&a;<![CDATA[&a;]]></p></Name></sampleDataSet></sampleDataSets></variableSet></variableSets></svg>";
    s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    let value = s.doc().unwrap().doc.variables.dataset("y \"z\"").and_then(|d| d.values.get("Name")).cloned();
    assert_eq!(value, Some(vectorcraft_doc::DataValue::Text("x-y \"z\"-x&a;".into())));
}

/// Save Variable Library writes what Load Variable Library reads back: the variables of every kind
/// in their order, every data set by name and in order, and each value as it was: text with several
/// lines, markup characters, quotes, a carriage return and an empty value; visibility values;
/// image paths with spaces, markup characters, `%`, `#` and letters past ASCII, from a Unix root,
/// a drive and a share; and graph data with series, categories, a numeric category and blanks. A
/// variable of unknown kind is declared without a `trait` and loads back as one. The library is
/// written while the variables are locked too, to a file with `path`.
#[test]
fn a_saved_variable_library_loads_back_every_variable_and_data_set() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    for (name, kind) in [("Name", "text"), ("Shown", "visibility"), ("Note", "text"), ("Photo", "image"), ("Chart", "graph"), ("Badge", "visibility")]
    {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    let chart = ",North,\"S, \"\"q\"\"\"\nQ1,10,2.5\n\"2024\",,-4";
    let first = json!({"Name": "Bravo", "Note": "One\nTwo & <three>\r\n'four' \"five\"", "Shown": true, "Photo": "/Users/me/Art & <Work> 100%/#1 ü.png", "Chart": chart});
    s.execute("dataset.new", &json!({"name": "First", "values": first})).unwrap();
    let second = json!({"Name": "", "Photo": "C:\\Art\\logo.png", "Badge": false, "Chart": ",,\n7,8"});
    s.execute("dataset.new", &json!({"name": "Say \"hi\" & <go>\tnow", "values": second})).unwrap();
    s.execute("dataset.new", &json!({"name": "Share", "values": {"Photo": "\\\\server\\share\\a.png"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Empty"})).unwrap();
    // A file can declare a variable of unknown kind, which no command defines.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc)
        .variables
        .variables
        .push(vectorcraft_doc::Variable { name: "Loose name".into(), kind: vectorcraft_doc::VariableKind::Unknown });
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();

    let saved = s.execute("variable.saveLibrary", &json!({})).unwrap();
    assert_eq!(saved["variables"], json!(["Name", "Shown", "Note", "Photo", "Chart", "Badge", "Loose name"]));
    assert_eq!(saved["datasets"], json!(4));
    assert_eq!((saved.get("skipped"), saved.get("warning")), (None, None));
    assert_eq!(s.doc().unwrap().doc.variables, before, "saving changes nothing");

    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": saved["xml"]})).unwrap();
    let vars = &other.doc().unwrap().doc.variables;
    assert_eq!(vars.variables, before.variables);
    assert_eq!(vars.datasets, before.datasets);
    // Saving the loaded library again writes the same file.
    assert_eq!(other.execute("variable.saveLibrary", &json!({})).unwrap()["xml"], saved["xml"]);

    let dir = Folder::new("vars-save-library");
    let path = dir.file("library.xml");
    let written = s.execute("variable.saveLibrary", &json!({"path": path})).unwrap();
    assert_eq!(written["path"], json!(path));
    assert!(written.get("xml").is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved["xml"].as_str().unwrap());
    let mut from_file = session();
    from_file.execute("variable.loadLibrary", &json!({"path": path})).unwrap();
    assert_eq!(from_file.doc().unwrap().doc.variables.datasets, before.datasets);
}

/// Graph data whose categories are all blank keeps them through a save and a load, and so does
/// graph data of series names without rows; graph data with neither is refused. An image value
/// written as a `file:/…` URL without a host loads as its path, graph data with more series than a
/// graph holds is refused, and wide graph data is checked against the size cap as it is written.
#[test]
fn saved_graph_values_and_file_urls_load_back_at_their_edges() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": ",S\n\"\",1\n\"\",2"}})).unwrap();
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().to_string();
    assert!(xml.contains("<row><value key=\"name\" type=\"string\"></value><value>1</value></row>"), "{xml}");
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets);
    // Series names without rows load back, and graph data with neither is refused.
    s.execute("dataset.set", &json!({"name": "A", "values": {"Chart": ",North,South"}})).unwrap();
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].clone();
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets);
    s.execute("dataset.set", &json!({"name": "A", "values": {"Chart": ","}})).unwrap();
    let e = s.execute("variable.saveLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("graph value for `Chart` without rows or series"), "{e}");

    let url = "<variableSets><variableSet><variables><variable varName=\"Photo\" trait=\"fileref\"/></variables><sampleDataSets>\
               <sampleDataSet dataSetName=\"A\"><Photo>file:/tmp/logo%20one.png</Photo></sampleDataSet>\
               <sampleDataSet dataSetName=\"B\"><Photo>file:/C:/Art/logo.png</Photo></sampleDataSet></sampleDataSets></variableSet></variableSets>";
    let mut s = session();
    s.execute("variable.loadLibrary", &json!({"xml": url})).unwrap();
    let image = |set: &str| s.doc().unwrap().doc.variables.dataset(set).and_then(|d| d.values.get("Photo")).cloned();
    assert_eq!(image("A"), Some(vectorcraft_doc::DataValue::Image("/tmp/logo one.png".into())));
    assert_eq!(image("B"), Some(vectorcraft_doc::DataValue::Image("C:/Art/logo.png".into())));

    // More series than a graph holds are refused.
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    let wide = (0..257).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": wide}})).unwrap();
    let e = s.execute("variable.saveLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("graph value for `Chart` with more than 10000 rows or 256 series"), "{e}");
    // One row of 256 values and 1,000 rows of one: every row is written 256 values wide.
    let mut csv = (0..256).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    for i in 0..1_000 {
        csv += &format!("\n{i}");
    }
    s.execute("dataset.set", &json!({"name": "A", "values": {"Chart": csv.clone()}})).unwrap();
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().to_string();
    assert_eq!(xml.matches("<row>").count(), 1_001);
    assert!(xml.contains("<data numDataColumns=\"256\">"));
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    // A hundred more rows fit in the library, and they would load as more than 262,144 bytes of graph data.
    let more = (0..100).fold(csv.clone(), |csv, i| format!("{csv}\n{i}"));
    s.execute("dataset.set", &json!({"name": "A", "values": {"Chart": more}})).unwrap();
    let e = s.execute("variable.saveLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("graph value for `Chart` longer than 262144 bytes with every row as long as the longest"), "{e}");
    // Rows that make the library larger than 8 MiB are refused as each is written.
    for i in 1_000..9_000 {
        csv += &format!("\n{i}");
    }
    s.execute("dataset.set", &json!({"name": "A", "values": {"Chart": csv}})).unwrap();
    let e = s.execute("variable.saveLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("larger than 8388608 bytes"), "{e}");
}

/// Graph data with more series names than columns of numbers is saved with rows as long as its numbers
/// and loads back as it was: no blank series is added.
#[test]
fn a_saved_graph_value_with_more_series_than_numbers_loads_back_the_same() {
    for (csv, last) in [
        (",North,South,East\nQ1,1\nQ2,2", "<row><value key=\"name\" type=\"string\">Q2</value><value>2</value></row>"),
        (",North,South,East\nQ1,1,2\nQ2,3,", "<row><value key=\"name\" type=\"string\">Q2</value><value>3</value><value></value></row>"),
    ] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
        s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": csv}})).unwrap();
        let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().to_string();
        assert!(xml.contains("<data numDataColumns=\"4\">"), "{xml}");
        assert!(xml.contains(last), "{xml}");
        let mut other = session();
        other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
        assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets, "{csv:?}");
    }
}

/// A data set whose graph value has blank rows and blank series names at its end matches the art once it
/// is shown, though the graph keeps neither, and stops matching when the graph's data changes.
#[test]
fn a_data_set_with_blank_rows_in_a_graph_value_matches_the_graph_that_shows_it() {
    let mut s = session();
    let p = json!({"type": "column", "x": 10, "y": 10, "width": 200, "height": 100, "csv": ",North\nQ1,9"});
    let chart = s.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [chart]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": ",North,South,,\nQ1,3,2\n,,\nQ2,5,4"}})).unwrap();
    assert!(!matches(&mut s, "A"));
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert!(matches(&mut s, "A"));
    s.execute("graph.setData", &json!({"id": chart, "csv": ",North,South\nQ1,3,2\nQ2,5,1"})).unwrap();
    assert!(!matches(&mut s, "A"));
}

/// A data set whose graph value has more series than a graph keeps matches the art once it is shown.
#[test]
fn a_data_set_with_more_series_than_a_graph_keeps_matches_the_graph_that_shows_it() {
    let mut s = session();
    let p = json!({"type": "column", "x": 10, "y": 10, "width": 200, "height": 100, "csv": ",North\nQ1,9"});
    let chart = s.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [chart]})).unwrap();
    let wide = format!("{}\nQ1{}", ",S".repeat(257), ",1".repeat(257));
    s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": wide}})).unwrap();
    assert!(!matches(&mut s, "A"));
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert!(matches(&mut s, "A"));
}

/// The library is the XML of the public grammar: a document type declaration with the namespace
/// entities, `variableSets` › `variableSet` › `variables` with a variable per variable, its `trait`
/// and `category` those of its kind, and `sampleDataSets` with a `sampleDataSet` per data set,
/// holding an element per variable it has a value for: a `p` element per line of a text value,
/// `true` or `false`, a `file:` URL for an image's path from a Unix root, and a `data` element for
/// graph data. Markup characters, a carriage return, and a tab or quote in a data set name are
/// escaped. A document with variables and no data sets writes an empty `sampleDataSets`.
#[test]
fn a_saved_variable_library_has_the_library_layout() {
    let mut s = session();
    for (name, kind) in [("Name", "text"), ("Shown", "visibility"), ("Note", "text"), ("Photo", "image"), ("Chart", "graph")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    let head = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
                <!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" [\n\
                \t<!ENTITY ns_vars \"http://ns.adobe.com/Variables/1.0/\">\n\
                \t<!ENTITY ns_custom \"http://ns.adobe.com/GenericCustomNamespace/1.0/\">\n\
                \t<!ENTITY ns_flows \"http://ns.adobe.com/Flows/1.0/\">\n\
                \t<!ENTITY ns_graphs \"http://ns.adobe.com/Graphs/1.0/\">\n\
                ]>\n\
                <svg>\n\
                <variableSets xmlns=\"&ns_vars;\">\n\
                \t<variableSet varSetName=\"binding1\" locked=\"none\">\n\
                \t\t<variables>\n\
                \t\t\t<variable varName=\"Name\" trait=\"textcontent\" category=\"&ns_flows;\"></variable>\n\
                \t\t\t<variable varName=\"Shown\" trait=\"visibility\" category=\"&ns_vars;\"></variable>\n\
                \t\t\t<variable varName=\"Note\" trait=\"textcontent\" category=\"&ns_flows;\"></variable>\n\
                \t\t\t<variable varName=\"Photo\" trait=\"fileref\" category=\"&ns_vars;\"></variable>\n\
                \t\t\t<variable varName=\"Chart\" trait=\"graphdata\" category=\"&ns_graphs;\"></variable>\n\
                \t\t</variables>\n\
                \t\t<v:sampleDataSets xmlns:v=\"&ns_vars;\" xmlns=\"&ns_custom;\">\n";
    let tail = "\t\t</v:sampleDataSets>\n\t</variableSet>\n</variableSets>\n</svg>\n";
    let empty = s.execute("variable.saveLibrary", &json!({})).unwrap();
    assert_eq!(empty["xml"].as_str().unwrap(), format!("{head}{tail}"));
    assert_eq!(empty["datasets"], json!(0));

    let values = json!({"Name": "x\r\ny < z", "Shown": false, "Photo": "/art/a b.png", "Chart": ",S\nQ1,1\n2,"});
    s.execute("dataset.new", &json!({"name": "A &\t\"B\"", "values": values})).unwrap();
    s.execute("dataset.new", &json!({"name": "C", "values": {"Note": ""}})).unwrap();
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().to_string();
    let sets = "\t\t\t<v:sampleDataSet dataSetName=\"A &amp;&#9;&quot;B&quot;\">\n\
                \t\t\t\t<Name>\n\
                \t\t\t\t\t<p>x&#13;</p>\n\
                \t\t\t\t\t<p>y &lt; z</p>\n\
                \t\t\t\t</Name>\n\
                \t\t\t\t<Shown>false</Shown>\n\
                \t\t\t\t<Photo>file:////art/a%20b.png</Photo>\n\
                \t\t\t\t<Chart>\n\
                \t\t\t\t\t<data numDataColumns=\"2\">\n\
                \t\t\t\t\t\t<propertyRow key=\"name\"><value></value><value type=\"string\">S</value></propertyRow>\n\
                \t\t\t\t\t\t<values>\n\
                \t\t\t\t\t\t\t<row><value key=\"name\" type=\"string\">Q1</value><value>1</value></row>\n\
                \t\t\t\t\t\t\t<row><value key=\"name\">2</value><value></value></row>\n\
                \t\t\t\t\t\t</values>\n\
                \t\t\t\t\t</data>\n\
                \t\t\t\t</Chart>\n\
                \t\t\t</v:sampleDataSet>\n\
                \t\t\t<v:sampleDataSet dataSetName=\"C\">\n\
                \t\t\t\t<Note>\n\
                \t\t\t\t\t<p></p>\n\
                \t\t\t\t</Note>\n\
                \t\t\t</v:sampleDataSet>\n";
    assert_eq!(xml, format!("{head}{sets}{tail}"));
}

/// Save Variable Library refuses a document without variables, a variable whose name can't name an
/// element (but for a variable of unknown kind), a data set name, text value or graph label with a
/// character XML can't hold, an image value that isn't a file's absolute path, a name that Load
/// Variable Library would read differently or refuse, and a library past the caps that Load
/// Variable Library reads. A refused save writes no file.
#[test]
fn save_variable_library_refuses_what_a_library_cant_hold() {
    let dir = Folder::new("vars-save-refused");
    let path = dir.file("library.xml");
    let refused = |s: &mut Session, why: &str| {
        let e = s.execute("variable.saveLibrary", &json!({"path": path})).unwrap_err().to_string();
        assert!(e.contains(why), "{why}: {e}");
        assert!(!std::path::Path::new(&path).exists(), "{why}: a file was written");
    };

    let mut s = session();
    refused(&mut s, "define a variable first");
    // A library without text variables is saved.
    s.execute("variable.define", &json!({"name": "Shown", "kind": "visibility"})).unwrap();
    assert_eq!(s.execute("variable.saveLibrary", &json!({})).unwrap()["variables"], json!(["Shown"]));

    for (name, kind) in [("First Name", "text"), ("1st", "visibility"), ("a:b", "image"), ("x/y", "graph"), ("-dash", "text")] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        refused(&mut s, &format!("variable `{name}` can't be saved in a variable library"));
    }
    // No element is named after a variable of unknown kind, so its name can be any name.
    let mut s = session();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc)
        .variables
        .variables
        .push(vectorcraft_doc::Variable { name: "First \"Name\" & <x>".into(), kind: vectorcraft_doc::VariableKind::Unknown });
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].clone();
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(other.doc().unwrap().doc.variables.variables, s.doc().unwrap().doc.variables.variables);

    // An image value that isn't a file's absolute path, which Load Variable Library refuses.
    for path in ["a.png", "C:a.png", "C:\\a.png ", "/"] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables.datasets.push(vectorcraft_doc::DataSet {
            name: "A".into(),
            values: [("Photo".to_string(), vectorcraft_doc::DataValue::Image(path.into()))].into(),
        });
        refused(&mut s, "data set `A` holds an image value for `Photo` that isn't a file's absolute path");
    }
    // A graph label with a character XML can't hold.
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Chart": ",S\u{1}\nQ1,1"}})).unwrap();
    refused(&mut s, "data set `A` holds a control character");
    for name in ["Ünïcode", "_x", "a.b-c_d", "名前"] {
        let mut s = session();
        s.execute("variable.define", &json!({"name": name, "kind": "text"})).unwrap();
        s.execute("dataset.new", &json!({"name": "A", "values": {name: "v"}})).unwrap();
        let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].clone();
        let mut other = session();
        other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
        assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets, "{name}");
    }

    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "bell \u{7}"}})).unwrap();
    refused(&mut s, "data set `A` holds a control character");
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "B\u{1}"})).unwrap();
    refused(&mut s, "holds a control character");

    // A document opened from a file can hold names that the commands don't make, and Load Variable
    // Library would read them differently or refuse them.
    let renamed = |dataset: Option<&str>, variable: Option<&str>| {
        let mut s = session();
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.define", &json!({"name": "Other", "kind": "text"})).unwrap();
        s.execute("dataset.new", &json!({"name": "A"})).unwrap();
        s.execute("dataset.new", &json!({"name": "B"})).unwrap();
        let vars = &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables;
        if let Some(name) = dataset {
            vars.datasets[1].name = name.to_string();
        }
        if let Some(name) = variable {
            vars.variables[1].name = name.to_string();
        }
        s
    };
    for name in [" B", "B\t", "B\n"] {
        refused(&mut renamed(Some(name), None), "starts or ends with white space");
    }
    refused(&mut renamed(Some(""), None), "missing `dataSetName`");
    refused(&mut renamed(Some(&"d".repeat(256)), None), "`dataSetName` is longer than 255 characters");
    refused(&mut renamed(Some("A"), None), "dataset `A` already exists");
    refused(&mut renamed(None, Some(&"v".repeat(256))), "`varName` is longer than 255 characters");
    refused(&mut renamed(None, Some("Name")), "variable `Name` is already defined");
    let mut s = renamed(Some(&"d".repeat(255)), Some(&"v".repeat(255)));
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].clone();
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets);

    let mut s = session();
    for i in 0..257 {
        s.execute("variable.define", &json!({"name": format!("V{i}"), "kind": "text"})).unwrap();
    }
    refused(&mut s, "more than 256 variables");
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    for i in 0..1001 {
        s.execute("dataset.new", &json!({"name": format!("D{i}")})).unwrap();
    }
    refused(&mut s, "more than 1000 data sets");
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "x".repeat(9 << 20)}})).unwrap();
    refused(&mut s, "larger than 8388608 bytes");
}

/// A library near the size cap is saved only when Load Variable Library reads it back, after its
/// entity references expand: each text variable's `&ns_flows;`, two `&ns_vars;` and one
/// `&ns_custom;` grow by 20, 25 and 36 bytes.
#[test]
fn a_saved_variable_library_near_the_size_cap_loads_back() {
    let mut s = session();
    for i in 0..200 {
        s.execute("variable.define", &json!({"name": format!("V{i}"), "kind": "text"})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "A", "values": {"V0": ""}})).unwrap();
    let base = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].as_str().unwrap().len();
    let room = (8 << 20) - (200 * 20 + 2 * 25 + 36);
    s.execute("dataset.set", &json!({"name": "A", "values": {"V0": "x".repeat(room - base + 1)}})).unwrap();
    let e = s.execute("variable.saveLibrary", &json!({})).unwrap_err().to_string();
    assert!(e.contains("larger than 8388608 bytes"), "{e}");
    s.execute("dataset.set", &json!({"name": "A", "values": {"V0": "x".repeat(room - base)}})).unwrap();
    let xml = s.execute("variable.saveLibrary", &json!({})).unwrap()["xml"].clone();
    assert_eq!(xml.as_str().map(str::len), Some(room));
    let mut other = session();
    other.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(other.doc().unwrap().doc.variables.datasets, s.doc().unwrap().doc.variables.datasets);
    // The same library with the value grown to a file of exactly 8 MiB doesn't load back.
    let full = xml.as_str().unwrap().replacen("<p>x", &format!("<p>{}x", "x".repeat((8 << 20) - room)), 1);
    assert_eq!(full.len(), 8 << 20);
    let e = other.execute("variable.loadLibrary", &json!({"xml": full})).unwrap_err().to_string();
    assert!(e.contains("entities expand to more than"), "{e}");
}

/// While the variables are locked, a library that would delete or define a variable is refused, as
/// Delete Variable and New Variable are, and the document keeps its variables and data sets. That
/// covers a library of other variables loaded into a document with variables, one that adds a
/// variable to the document's, one that declares a document variable's name with another kind, and
/// any library loaded into a document without variables. A library of the document's own variables
/// with their kinds deletes and defines none: it loads, replacing the data sets.
#[test]
fn locked_variables_refuse_a_library_that_deletes_or_defines_variables() {
    let mut s = session();
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Old"}})).unwrap();
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();
    for vars in [&[("Shown", "other")][..], &[("Name", "textcontent"), ("Note", "textcontent")][..], &[("Name", "visibility")][..]] {
        let e = s.execute("variable.loadLibrary", &json!({"xml": library(vars, &[("B", &[])])})).unwrap_err();
        assert!(matches!(&e, EngineError::Disabled(cmd, why) if cmd == "variable.loadLibrary" && why == "variables are locked"), "{e}");
        assert_eq!(s.doc().unwrap().doc.variables, before);
    }
    // A library of the document's own text variable deletes and defines none: it loads its data sets.
    let r = s.execute("variable.loadLibrary", &json!({"xml": library(&[("Name", "textcontent")], &[("B", &[])])})).unwrap();
    assert_eq!((r["deleted"].clone(), r["deletedDataSets"].clone()), (json!([]), json!(["A"])));

    let mut s = session();
    s.execute("dataset.new", &json!({"name": "A"})).unwrap();
    s.execute("variable.lock", &json!({"locked": true})).unwrap();
    for vars in [&[("Name", "textcontent")][..], &[("Shown", "other")][..]] {
        let e = s.execute("variable.loadLibrary", &json!({"xml": library(vars, &[("B", &[])])})).unwrap_err();
        assert!(matches!(&e, EngineError::Disabled(_, why) if why == "variables are locked"), "{e}");
    }
    let vars = &s.doc().unwrap().doc.variables;
    assert!(vars.variables.is_empty() && vars.locked);
    assert_eq!(vars.datasets.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["A"]);
}

/// A graph variable's data set applies its CSV as `graph.setData` does: a right-axis series the row's data no longer
/// has is dropped, and a row with neither a label nor a value is not drawn as an empty slot.
#[test]
fn graph_variable_applies_csv_as_set_data() {
    let mut s = session();
    let create = json!({"type": "column", "x": 10, "y": 10, "width": 120, "height": 80, "csv": ",a,b\nQ1,10,1000\nQ2,5,500"});
    let id = s.execute("graph.create", &create).unwrap()["id"].as_u64().unwrap();
    let other = s.execute("graph.create", &create).unwrap()["id"].as_u64().unwrap();
    for g in [id, other] {
        s.execute("graph.setType", &json!({"id": g, "seriesIndexes": [1], "valueAxis": "right"})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("variable.makeGraphDynamic", &json!({})).unwrap();
    let name = s.execute("variable.list", &json!({})).unwrap()["variables"][0]["name"].as_str().unwrap().to_string();
    let spec = |s: &Session, g: u64| s.doc().unwrap().doc.node(NodeId(g)).unwrap().extras().graph.as_deref().unwrap().clone();
    // A dropped empty row wider than the others (`,,`) adds no blank series, so the right axis keeps nothing.
    for (row, csv) in [("Wide", ",a\nQ1,10\n,,\nQ2,5"), ("One", ",a\nQ1,10\nQ2,5"), ("Blank", ",a\nQ1,10\n,\nQ2,5")] {
        s.execute("dataset.new", &json!({"name": row, "values": {name.clone(): csv}})).unwrap();
        s.execute("dataset.select", &json!({"name": row})).unwrap();
        s.execute("graph.setData", &json!({"id": other, "csv": csv})).unwrap();
        let (merged, set) = (spec(&s, id), spec(&s, other));
        assert_eq!(merged.right_series, set.right_series, "{row}");
        assert_eq!(merged.categories, set.categories, "{row}");
        assert_eq!(merged.cells(), set.cells(), "{row}");
        assert!(merged.right_series.is_empty(), "{row}");
        assert_eq!(merged.cells(), [[Some(10.0)], [Some(5.0)]], "{row}");
    }
    assert!(spec(&s, id).right_series.is_empty());
    assert_eq!(spec(&s, id).categories, ["Q1", "Q2"]);
}

#[test]
fn graph_variable_applies_csv_and_captures() {
    let mut s = session();
    let id = s
        .execute(
            "graph.create",
            &json!({
                "type": "column",
                "x": 10,
                "y": 10,
                "width": 120,
                "height": 80,
                "csv": ",Sales\nA,1\nB,2"
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("variable.makeGraphDynamic", &json!({})).unwrap();
    let name = s.execute("variable.list", &json!({})).unwrap()["variables"][0]["name"].as_str().unwrap().to_string();
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"][0]["kind"], "graph");
    s.execute("dataset.new", &json!({"name": "Alt", "values": {name.clone(): ",Sales\nA,10\nB,20"}})).unwrap();
    let v = s.execute("dataset.select", &json!({"name": "Alt"})).unwrap();
    assert_eq!((v["applied"].as_u64(), v["skipped"].as_u64()), (Some(1), Some(0)));
    let csv = s.doc().unwrap().doc.variable_value(NodeId(id), vectorcraft_doc::VariableKind::Graph).unwrap();
    match csv {
        vectorcraft_doc::DataValue::Graph(c) => assert!(c.contains("10") && c.contains("20"), "{c}"),
        other => panic!("expected graph csv, got {other:?}"),
    }
    // Binding a non-graph is refused.
    let r = rect(&mut s);
    assert!(s.execute("variable.bind", &json!({"variable": name, "ids": [r.0]})).is_err());
}

/// A Variables command that leaves the document as it was (binding art to the variable it already
/// has, unbinding art that has none, deleting a variable or data set that does not exist, writing a
/// row's own values back, applying the active data set again) records no undo step: the step to
/// redo stays, and the document stays unmodified.
#[test]
fn a_variables_command_that_changes_nothing_records_no_undo_step() {
    let dir = Folder::new("vars-noop");
    let red_path = dir.file("red.png");
    write(&red_path, &png(8, 8, RED));
    let mut s = session();
    let t = text(&mut s, "Alice");
    let r = rect(&mut s);
    let img = place(&mut s, &red_path);
    let other = rect(&mut s);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.define", &json!({"name": "Show", "kind": "visibility"})).unwrap();
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [r.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [img.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Name": "Bob", "Show": false, "Photo": red_path}})).unwrap();
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    let a = json!({"name": "A", "values": {"Name": "Bob", "Show": false, "Photo": red_path}});
    let calls = [
        ("variable.bind", json!({"variable": "Show", "ids": [r.0]})),
        ("variable.unbind", json!({"ids": [other.0]})),
        ("variable.unbind", json!({"variable": "Name", "ids": [r.0]})),
        ("variable.delete", json!({"names": ["Nope"]})),
        ("dataset.delete", json!({"names": ["Nope"]})),
        ("dataset.set", a),
        ("dataset.update", json!({})),
        ("dataset.update", json!({"all": true})),
        ("dataset.select", json!({"name": "A"})),
        ("dataset.next", json!({})),
        ("dataset.prev", json!({})),
    ];
    for (cmd, p) in calls {
        super::select_with_a_step_to_redo(&mut s, &[other]);
        let before = super::history(&s);
        assert_eq!((before.1, before.2), (1, false), "a step to redo, and nothing unsaved");
        s.execute(cmd, &p).unwrap();
        assert_eq!(super::history(&s), before, "{cmd} {p}");
    }
    assert_eq!(plain(&s, t), "Bob");
    // Applying the row again still deselects the art it leaves hidden, without an undo step.
    s.execute("select.set", &json!({"ids": [r.0, other.0]})).unwrap();
    assert!(s.doc().unwrap().selection.objects.contains(&r), "the hidden rectangle is selected");
    let before = super::history(&s);
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert_eq!((super::history(&s), s.doc().unwrap().selection.objects.clone()), (before, vec![other]));
    // A command that changes something is still one undo step, and it clears Redo.
    super::select_with_a_step_to_redo(&mut s, &[other]);
    let undo = super::history(&s).0;
    s.execute("variable.bind", &json!({"variable": "Show", "ids": [other.0]})).unwrap();
    assert_eq!(super::history(&s), (undo + 1, 0, true));
    s.execute("dataset.new", &json!({"name": "B", "values": {"Name": "Cy"}})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let undo = super::history(&s).0;
    s.execute("dataset.next", &json!({})).unwrap();
    assert_eq!((super::history(&s), plain(&s, t)), ((undo + 1, 0, true), "Cy".to_string()));
}

/// Applying the active data set again to threaded type that already holds the row's story records
/// no undo step.
#[test]
fn applying_a_story_row_again_records_no_undo_step() {
    let (mut s, a, b, _) = threaded(200);
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [a.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Orig"})).unwrap();
    s.execute("dataset.select", &json!({"name": "Orig"})).unwrap();
    assert!(!plain(&s, b).is_empty());
    super::select_with_a_step_to_redo(&mut s, &[a]);
    let before = super::history(&s);
    s.execute("dataset.select", &json!({"name": "Orig"})).unwrap();
    assert_eq!(super::history(&s), before);
}

/// Applying the active data set again to a graph whose data already matches the row records no
/// undo step, and a row with other data still rebuilds the graph in one.
#[test]
fn applying_a_graph_row_again_records_no_undo_step() {
    let mut s = session();
    let graph = json!({"type": "column", "x": 10, "y": 10, "width": 120, "height": 80, "csv": ",Sales\nA,1\nB,2"});
    let id = s.execute("graph.create", &graph).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("variable.makeGraphDynamic", &json!({})).unwrap();
    let name = s.execute("variable.list", &json!({})).unwrap()["variables"][0]["name"].as_str().unwrap().to_string();
    s.execute("dataset.new", &json!({"name": "A", "values": {name.clone(): ",Sales\nA,10\nB,20"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {name: ",Sales\nA,3\nB,4"}})).unwrap();
    s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    super::select_with_a_step_to_redo(&mut s, &[NodeId(id)]);
    let before = super::history(&s);
    let v = s.execute("dataset.select", &json!({"name": "A"})).unwrap();
    assert_eq!((v["applied"].as_u64(), super::history(&s)), (Some(1), before));
    s.execute("dataset.select", &json!({"name": "B"})).unwrap();
    assert_eq!(super::history(&s), (before.0 + 1, 0, true));
}

/// The document's SVG with the options `svg` → (its text, the export's warnings).
fn svg_export(s: &mut Session, svg: Value) -> (String, Vec<Value>) {
    let r = s.execute("document.export", &json!({"format": "svg", "svg": svg})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    (String::from_utf8(bytes).unwrap(), r["warnings"].as_array().cloned().unwrap_or_default())
}

/// A new session with `svg` opened as `name` → (the session, the open's warnings).
fn svg_opened(svg: &str, name: &str) -> (Session, Vec<Value>) {
    let mut o = Session::new();
    let r = o.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let warnings = r["warnings"].as_array().cloned().unwrap_or_default();
    (o, warnings)
}

/// Include Variable Data writes the text variables, the data sets' text values and each text
/// variable's bound type object into the SVG, and opening the SVG reads them back: the type
/// objects are bound again, so a data set changes them. Variables of other kinds are left out with
/// a warning. Unnamed objects get ids with Minimal ids, minified files, unique ids and style
/// entities alike, and Load Variable Library reads the same file.
#[test]
fn an_svg_with_variable_data_opens_with_its_variables_data_sets_and_bindings() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let u = text(&mut s, "9.99");
    // A fill of its appearance writes the type in a group with the fill's path.
    s.execute("appearance.addFill", &json!({"ids": [u.0]})).unwrap();
    let r = rect(&mut s);
    for (name, kind) in [("Name", "text"), ("Shown", "visibility"), ("Price", "text")] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
    }
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Price", "ids": [u.0]})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Shown", "ids": [r.0]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A & <B>", "values": {"Name": "Bob", "Price": "1.00\nper pound & tax\r", "Shown": false}})).unwrap();
    s.execute("dataset.new", &json!({"name": "Second", "values": {"Name": ""}})).unwrap();
    let before = s.doc().unwrap().doc.variables.clone();
    let text_only: Vec<vectorcraft_doc::DataSet> = before
        .datasets
        .iter()
        .map(|d| {
            let mut d = d.clone();
            d.values.retain(|k, _| k != "Shown");
            d
        })
        .collect();

    for opts in [
        json!({"variableData": true}),
        json!({"variableData": true, "objectIds": "minimal", "minify": true}),
        json!({"variableData": true, "objectIds": "unique"}),
        json!({"variableData": true, "styling": "entities", "encoding": "latin1"}),
    ] {
        let (svg, warnings) = svg_export(&mut s, opts.clone());
        assert!(warnings.contains(&json!("Variables that aren't text variables were left out of the SVG's variable data")), "{opts}: {warnings:?}");
        assert_eq!(svg.matches("docRef=\"id('").count(), 2, "{opts}: {svg}");
        assert_eq!(s.doc().unwrap().doc.variables, before, "{opts}: exporting changes nothing");

        let (mut o, warnings) = svg_opened(&svg, "vars.svg");
        assert!(warnings.is_empty(), "{opts}: {warnings:?}");
        let vars = o.doc().unwrap().doc.variables.clone();
        assert_eq!(vars.variables.iter().map(|v| (v.name.as_str(), v.kind.label())).collect::<Vec<_>>(), [("Name", "text"), ("Price", "text")]);
        assert_eq!(vars.datasets, text_only, "{opts}");
        assert_eq!(vars.active_dataset, None);
        let bound = |name: &str| {
            let ids = vars.objects_of(name);
            assert_eq!(ids.len(), 1, "{opts}: {name}");
            ids[0]
        };
        let (name, price) = (bound("Name"), bound("Price"));
        assert_eq!((plain(&o, name), plain(&o, price)), ("Alice".into(), "9.99".into()), "{opts}: the art stays as the file draws it");
        let v = o.execute("dataset.select", &json!({"name": "A & <B>"})).unwrap();
        assert_eq!(v["applied"], json!(2), "{opts}: {v}");
        assert_eq!(plain(&o, name), "Bob");

        let mut lib = session();
        lib.execute("variable.loadLibrary", &json!({"xml": svg})).unwrap();
        assert_eq!(lib.doc().unwrap().doc.variables.datasets, text_only, "{opts}");
    }
}

/// Type that an effect moves, or that has crop marks, is a group in the SVG, and its text variable is
/// bound to the type in it. Type that an effect copies or turns into paths is written unbound, with a
/// warning.
#[test]
fn an_svg_binds_the_type_that_effects_put_in_a_group() {
    const REPEATED: &str =
        "Type that its effects draw more than once is written as several objects: its text variables were written unbound in the SVG's variable data";
    const OUTLINED: &str = "Type written as outlines opens as art: its text variables were written unbound in the SVG's variable data";
    for (effect, params, warning) in [
        ("distort.transform", json!({"moveH": 15, "copies": 0}), None),
        ("cropMarks", json!({}), None),
        ("distort.transform", json!({"moveH": 200, "copies": 1}), Some(REPEATED)),
        ("distort.roughen", json!({"size": 4}), Some(OUTLINED)),
    ] {
        let mut s = session();
        let t = text(&mut s, "Alice");
        s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
        s.execute("dataset.new", &json!({"name": "Row", "values": {"Name": "Bob"}})).unwrap();
        let effect = vectorcraft_doc::Effect { id: effect.into(), params, visible: true };
        {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.node_mut(t).unwrap().appearance.effects.push(effect.clone());
        }

        let (svg, warnings) = svg_export(&mut s, json!({"variableData": true}));
        let given: Vec<&str> = [REPEATED, OUTLINED].into_iter().filter(|w| warnings.contains(&json!(w))).collect();
        assert_eq!(given, Vec::from_iter(warning), "{effect:?}: {warnings:?}");
        assert_eq!(svg.matches("docRef=\"id('").count(), usize::from(warning.is_none()), "{effect:?}: {svg}");

        let (mut o, _) = svg_opened(&svg, "vars.svg");
        let bound = o.doc().unwrap().doc.variables.objects_of("Name");
        assert_eq!(bound.len(), usize::from(warning.is_none()), "{effect:?}: {svg}");
        o.execute("dataset.select", &json!({"name": "Row"})).unwrap();
        for id in bound {
            assert_eq!(plain(&o, id), "Bob", "{effect:?}");
        }
    }
}

/// Without Include Variable Data the SVG holds no variable data, and a document without variables
/// writes none with it on. Outlined type is written unbound, characters XML can't hold are left
/// out of the values, and variable data past the 8 MiB or 2,000,000-node cap is left out, each
/// with a warning; past 256 text variables or 1,000 data sets the rest are left out with a
/// warning. Look-alike text in comments and other markup is skipped when the file opens. A file
/// whose variable data can't be read opens its art with a warning, and so does one whose
/// namespace entities would grow the library past its cap.
#[test]
fn an_svg_without_readable_variable_data_opens_its_art() {
    let mut s = session();
    let t = text(&mut s, "Alice");
    let (plain_svg, _) = svg_export(&mut s, json!({}));
    assert!(!plain_svg.contains("variableSets"));
    let (none, _) = svg_export(&mut s, json!({"variableData": true}));
    assert!(!none.contains("variableSets"), "no variables, no variable data");
    s.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Name", "ids": [t.0]})).unwrap();
    let (off, _) = svg_export(&mut s, json!({}));
    assert!(!off.contains("variableSets"), "off by default");
    // Outlined type opens as art: the variable is written unbound, and the values lose the
    // characters XML can't hold, each with a warning.
    s.execute("dataset.new", &json!({"name": "Row", "values": {"Name": "a\u{b}b\u{1}c"}})).unwrap();
    let (outlined, warnings) = svg_export(&mut s, json!({"variableData": true, "outlineText": true}));
    assert!(outlined.contains("<variable varName=\"Name\"") && !outlined.contains("docRef"), "{outlined}");
    for w in [
        "Type written as outlines opens as art: its text variables were written unbound in the SVG's variable data",
        "Characters XML can't hold were left out of data set values in the SVG's variable data",
    ] {
        assert!(warnings.contains(&json!(w)), "{warnings:?}");
    }
    let (o, _) = svg_opened(&outlined, "outlined.svg");
    let vars = &o.doc().unwrap().doc.variables;
    assert!(vars.bindings.is_empty() && vars.variables.len() == 1, "{vars:?}");
    assert_eq!(vars.datasets[0].values["Name"], vectorcraft_doc::DataValue::Text("a bc".into()));
    // Variable data larger than Load Variable Library reads is left out with a warning.
    s.execute("dataset.new", &json!({"name": "Huge", "values": {"Name": "x".repeat(8 << 20)}})).unwrap();
    let (huge, warnings) = svg_export(&mut s, json!({"variableData": true}));
    assert!(!huge.contains("variableSets"));
    assert!(warnings.contains(&json!("The variable data is larger than 8 MiB, which Load Variable Library reads, and was left out of the SVG")));

    let head = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\">";
    let art = "<rect x=\"1\" y=\"1\" width=\"5\" height=\"5\"/></svg>";
    let untraited = format!("{head}<variableSets><variableSet><variables><variable varName=\"A\"/></variables></variableSet></variableSets>{art}");
    let relative = format!(
        "{head}<variableSets><variableSet><variables><variable varName=\"T\" trait=\"textcontent\"/><variable varName=\"A\" trait=\"fileref\"/></variables>\
         <sampleDataSets><sampleDataSet dataSetName=\"D\"><T><p>kept</p></T><A>a.png</A></sampleDataSet></sampleDataSets></variableSet></variableSets>{art}"
    );
    let refs = "&ns_big;".repeat(40_000);
    let big = "x".repeat(250);
    let growing = format!(
        "<!DOCTYPE svg [<!ENTITY ns_big \"{big}\">]>{head}<variableSets><variableSet><variables><variable varName=\"A\" trait=\"textcontent\" category=\"{refs}\"/></variables></variableSet></variableSets>{art}"
    );
    // Variable data under 8 MiB with more XML nodes than Load Variable Library reads (a million
    // one-character paragraphs, minified) is left out with a warning.
    let mut lines = session();
    lines.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
    lines.execute("dataset.new", &json!({"name": "Row", "values": {"Name": "a\n".repeat(1_000_000)}})).unwrap();
    let (dense, warnings) = svg_export(&mut lines, json!({"variableData": true, "minify": true}));
    assert!(!dense.contains("variableSets"));
    assert!(
        warnings.contains(&json!(
            "The variable data holds more than 2,000,000 XML nodes, which Load Variable Library reads, and was left out of the SVG"
        )),
        "{warnings:?}"
    );

    // More text variables and data sets than Load Variable Library reads: the first 256 and the
    // first 1,000 are written, each with a warning, and the file opens with them.
    let mut many = session();
    {
        let vars = &mut std::sync::Arc::make_mut(&mut many.doc_mut().unwrap().doc).variables;
        vars.variables = (0..300).map(|i| vectorcraft_doc::Variable { name: format!("V{i}"), kind: vectorcraft_doc::VariableKind::Text }).collect();
        vars.datasets = (0..1_100)
            .map(|i| vectorcraft_doc::DataSet {
                name: format!("D{i}"),
                values: [("V0".to_string(), vectorcraft_doc::DataValue::Text(format!("{i}")))].into_iter().collect(),
            })
            .collect();
    }
    let (capped, warnings) = svg_export(&mut many, json!({"variableData": true}));
    for w in [
        "Text variables past the first 256, which Load Variable Library reads, were left out of the SVG's variable data",
        "Data sets past the first 1,000, which Load Variable Library reads, were left out of the SVG's variable data",
    ] {
        assert!(warnings.contains(&json!(w)), "{warnings:?}");
    }
    let (o, warnings) = svg_opened(&capped, "many.svg");
    assert!(warnings.is_empty(), "{warnings:?}");
    let vars = &o.doc().unwrap().doc.variables;
    assert_eq!((vars.variables.len(), vars.datasets.len()), (256, 1_000));
    assert_eq!(vars.datasets[999].values["V0"], vectorcraft_doc::DataValue::Text("999".into()));

    // Text that only looks like variable data, in a comment, a CDATA section, a processing
    // instruction or the document type declaration, is skipped for the element itself.
    let library = "<variableSets><variableSet><variables><variable varName=\"A\" trait=\"textcontent\"/></variables></variableSet></variableSets>";
    let decoys = format!(
        "<!DOCTYPE svg [<!-- > <variableSets> -->]>{head}<!-- a > <variableSets> --><metadata><![CDATA[ a > <variableSets> ]]></metadata><?pi a > <variableSets> ?>{library}<!-- </variableSets> -->{art}"
    );
    let (o, warnings) = svg_opened(&decoys, "decoys.svg");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(o.doc().unwrap().doc.variables.variables.len(), 1);

    // A variable without a `trait` is of unknown kind: the SVG leaves it out like the other kinds
    // that aren't text.
    let (o, warnings) = svg_opened(&untraited, "untraited.svg");
    assert!(warnings.contains(&json!("variables that aren't text were left out: Unknown (1)")), "{warnings:?}");
    assert!(o.doc().unwrap().doc.variables.variables.is_empty());
    assert_eq!(o.doc().unwrap().import_losses, ["variables that aren't text were left out: Unknown (1)"], "a save over the file asks");
    // The values of the other kinds aren't read, so one that Load Variable Library would refuse
    // leaves the text variables and their values as they open.
    let (o, warnings) = svg_opened(&relative, "relative.svg");
    assert!(warnings.contains(&json!("variables that aren't text were left out: Linked File (1)")), "{warnings:?}");
    let vars = &o.doc().unwrap().doc.variables;
    assert_eq!(vars.variables.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["T"]);
    assert_eq!(vars.dataset("D").map(|d| d.values.clone()), Some([("T".to_string(), vectorcraft_doc::DataValue::Text("kept".into()))].into()));

    let (o, warnings) = svg_opened(&growing, "broken.svg");
    let why = "entities expand to more than";
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("variable data wasn't read") && w.contains(why))), "{warnings:?}");
    let [loss] = o.doc().unwrap().import_losses.as_slice() else { panic!("{warnings:?}") };
    assert!(loss.contains(why), "{loss}");
    let d = &o.doc().unwrap().doc;
    assert!(d.variables.variables.is_empty());
    assert_eq!(vectorcraft_testkit::svg_shapes(&vectorcraft_svg::export(d, &Default::default())), 1, "the art opens");
}

/// The warning about an SVG's variables that aren't text names each kind once, in the order it
/// first comes, with its count: Visibility, Linked File and Graph Data for the traits VectorCraft
/// reads, Unknown for a variable without a `trait`, and any other `trait` as the file writes it, in
/// backticks with each backtick in it doubled, so a `trait` that looks like a kind or a list entry
/// stays one entry of its own.
#[test]
fn svg_variable_data_warning_names_each_kind_left_out() {
    let variables = [
        ("V1", Some("visibility")),
        ("I1", Some("fileref")),
        ("V2", Some("visibility")),
        ("T", Some("textcontent")),
        ("G1", Some("graphdata")),
        ("U1", None),
        ("X1", Some("unknown")),
        ("X2", Some("a`b (1), c")),
        ("X3", Some("Visibility")),
        ("I2", Some("fileref")),
        ("U2", None),
    ];
    let declared: String = variables
        .iter()
        .map(|(name, t)| match t {
            Some(t) => format!("<variable varName=\"{name}\" trait=\"{t}\"/>"),
            None => format!("<variable varName=\"{name}\"/>"),
        })
        .collect();
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><variableSets><variableSet><variables>{declared}</variables></variableSet></variableSets><rect x=\"1\" y=\"1\" width=\"5\" height=\"5\"/></svg>"
    );
    let (o, warnings) = svg_opened(&svg, "kinds.svg");
    let warning = "variables that aren't text were left out: Visibility (2), Linked File (2), Graph Data (1), Unknown (2), `unknown` (1), `a``b (1), c` (1), `Visibility` (1)";
    assert!(warnings.contains(&json!(warning)), "{warnings:?}");
    assert_eq!(o.doc().unwrap().doc.variables.variables.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["T"]);
}

/// Five variables of three kinds, defined out of every order: `beta` (text, on type named Mike),
/// `Alpha` (visibility, on a rectangle named apple), `gamma` (image, bound to nothing), `Delta`
/// (visibility, on two rectangles) and `Echo` (text, on type named Bravo).
fn sortable_variables() -> Session {
    let mut s = session();
    let mike = text(&mut s, "m");
    let bravo = text(&mut s, "b");
    let apple = rect(&mut s);
    let (r1, r2) = (rect(&mut s), rect(&mut s));
    for (id, name) in [(mike, "Mike"), (bravo, "Bravo"), (apple, "apple")] {
        s.execute("layer.setProps", &json!({"id": id.0, "name": name})).unwrap();
    }
    for (name, kind, ids) in [
        ("beta", "text", vec![mike]),
        ("Alpha", "visibility", vec![apple]),
        ("gamma", "image", vec![]),
        ("Delta", "visibility", vec![r1, r2]),
        ("Echo", "text", vec![bravo]),
    ] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        if !ids.is_empty() {
            s.execute("variable.bind", &json!({"variable": name, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
        }
    }
    s
}

fn listed_names(s: &mut Session) -> Vec<String> {
    let list = s.execute("variable.list", &json!({})).unwrap();
    list["variables"].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap().to_string()).collect()
}

/// `variable.sort` orders the Variables panel's list, which `variable.list` follows, by each
/// column: names without regard to case; by object, unbound first and several objects last; by
/// type, text, image, graph, visibility. `descending` reverses each order, and `none` goes back
/// to the order the variables were defined in.
#[test]
fn variable_sort_orders_the_list_by_each_column() {
    let mut s = sortable_variables();
    let defined = ["beta", "Alpha", "gamma", "Delta", "Echo"];
    assert_eq!(listed_names(&mut s), defined);
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["sort"], json!({"by": "none", "descending": false}));
    for (by, order) in [
        ("name", ["Alpha", "beta", "Delta", "Echo", "gamma"]),
        ("object", ["gamma", "Alpha", "Echo", "beta", "Delta"]),
        ("type", ["beta", "Echo", "gamma", "Alpha", "Delta"]),
        ("none", defined),
    ] {
        let r = s.execute("variable.sort", &json!({"by": by})).unwrap();
        assert_eq!(r, json!({"by": by, "descending": false}));
        assert_eq!(listed_names(&mut s), order, "{by}");
        s.execute("variable.sort", &json!({"by": by, "descending": true})).unwrap();
        let reversed: Vec<&str> = order.iter().rev().copied().collect();
        assert_eq!(listed_names(&mut s), reversed, "{by}, descending");
        assert_eq!(s.execute("variable.list", &json!({})).unwrap()["sort"], json!({"by": by, "descending": true}));
    }
}

#[test]
fn variable_library_attributes_keep_their_namespace() {
    let mut s = session();
    let xml = library(&[("Name", "textcontent")], &[("A", &[("Name", &["x"])])])
        .replace("varName=\"Name\"", "xmlns:m=\"urn:metadata\" m:varName=\"Other\" varName=\"Name\"");
    let loaded = s.execute("variable.loadLibrary", &json!({"xml": xml})).unwrap();
    assert_eq!(loaded["variables"], json!(["Name"]));
    let sets = s.execute("dataset.list", &json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"], json!({"Name": {"text": "x"}}));
}

/// The sort is panel state: it is not an undo step and does not count as a change to save, and
/// setting the order the list already has does not redraw anything. A bad `by` or `descending`
/// is an error that leaves the order as it was.
#[test]
fn variable_sort_refuses_bad_params_and_is_not_an_undo_step() {
    let mut s = sortable_variables();
    let steps = s.doc().unwrap().history.undo.len();
    let dirty = s.doc().unwrap().is_dirty();
    s.execute("variable.sort", &json!({"by": "name", "descending": true})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "no undo step");
    assert_eq!(s.doc().unwrap().is_dirty(), dirty);
    let revision = s.doc().unwrap().revision;
    s.execute("variable.sort", &json!({"by": "name", "descending": true})).unwrap();
    assert_eq!(s.doc().unwrap().revision, revision, "the same order changes nothing");

    for (p, error) in [
        (json!({}), "missing `by`"),
        (json!({"by": null}), "`by` must be one of name, object, type, none"),
        (json!({"by": "name", "descending": null}), "`descending` must be true or false"),
        (json!({"by": "size"}), "`by` must be one of name, object, type, none"),
        (json!({"by": "Name"}), "`by` must be one of name, object, type, none"),
        (json!({"by": 1}), "`by` must be one of name, object, type, none"),
        (json!({"by": "type", "descending": "yes"}), "`descending` must be true or false"),
    ] {
        let e = s.execute("variable.sort", &p).unwrap_err().to_string();
        assert!(e.contains(error), "{p}: {e}");
    }
    let sort = s.doc().unwrap().variables_sort;
    assert_eq!((sort.by, sort.descending), (crate::cmd::VariableSortKey::Name, true), "errors leave the order alone");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

#[test]
fn review_restricted_dataset_replay_keeps_the_original_image() {
    let dir = Folder::new("restricted-dataset-replay");
    let red = dir.file("red.png");
    let blue = dir.file("blue.png");
    write(&red, &png(40, 30, RED));
    write(&blue, &png(80, 60, BLUE));
    for combined in [false, true] {
        let mut s = session();
        let id = place(&mut s, &red);
        s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
        s.execute("variable.bind", &json!({"variable": "Photo", "ids": [id.0]})).unwrap();
        s.execute("dataset.new", &json!({"name": "Blue", "values": {"Photo": blue}})).unwrap();
        let params = json!({"commands": [{"command": "dataset.select", "params": {"name": "Blue"}}], "fileAccess": false});
        if combined {
            s.begin_interaction("Data set").unwrap();
            s.preview("command.batch", &params).unwrap();
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            s.commit_interaction().unwrap();
        } else {
            let step = json!({"command": "dataset.select", "params": {"name": "Blue"}, "fileAccess": false});
            s.execute("command.batch", &json!({"commands": [step]})).unwrap();
        }
        assert_eq!(image(&s, id).link.as_ref().unwrap().path, red);
        let mut replay = Session::new();
        for (command, params) in s.journal.since(0) {
            replay.replay(command, params).unwrap();
        }
        assert_eq!(image(&replay, id).link.as_ref().unwrap().path, red);
        replay.execute("dataset.select", &json!({"name": "Blue"})).unwrap();
        assert_eq!(image(&replay, id).link.as_ref().unwrap().path, blue, "the available image changes without the restriction");
    }
}
