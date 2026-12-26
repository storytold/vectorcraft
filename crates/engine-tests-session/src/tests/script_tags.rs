//! Tags on page items: `PageItem.tags`, `Document.tags`, `Tag`, and the `object.tag.*` commands
//! they run.

use serde_json::{Value, json};
use vectorcraft_doc::{MAX_TAG_TEXT, ObjectTag};

use crate::*;

include!("../../../engine/src/tests/support/script_tags.rs");

/// `PageItem.tags` and `Document.tags` read with a name give the tag `getByName` gives, the first of
/// that name, an empty one included, and a name no tag has throws as it does and is not `in` them.
#[test]
fn tags_read_with_a_name_give_the_first_tag_of_that_name() {
    let (mut s, a, b) = doc();
    for (id, name, value) in [(a, "size", "XL"), (a, "size", "S"), (a, "", "blank"), (a, "-1", "minus"), (b, "ink", "black")] {
        s.execute("object.tag.add", &json!({"id": id.0, "name": name, "value": value})).unwrap();
    }
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.pageItems[1].tags, m = [];\
         vc.log([t['size'].value, t[''].value, t['-1'].value, t[-1].value, d.tags['size'].value, d.tags['ink'].value]);\
         vc.log(['size' in t, '' in t, 'ink' in t, 'ink' in d.tags, t['1.5'] === undefined, t['1'].value]);\
         try { t['ink']; } catch (e) { m.push(e.message); }\
         try { d.tags['no such']; } catch (e) { m.push(e.message); }\
         try { t['ink'] = 1; } catch (e) { m.push(e.message); }\
         vc.log(m);",
    );
    assert_eq!(
        out,
        [
            json!(["XL", "blank", "minus", "minus", "XL", "black"]),
            json!([true, true, false, true, true, "S"]),
            json!(["Not found", "Not found", "Not found"])
        ]
    );
}

#[test]
fn a_tag_goes_stale_when_it_or_its_item_is_deleted() {
    let (mut s, a, b) = doc();
    s.execute("object.tag.add", &json!({"id": a.0, "name": "x"})).unwrap();
    s.execute("object.tag.add", &json!({"id": b.0, "name": "y"})).unwrap();
    let e = failure(&mut s, "var t = app.activeDocument.pageItems[0].tags[0]; t.remove(); t.name;");
    assert!(e.contains("Stale tag"), "{e}");
    // `typename` throws too, on a deleted tag and on the tags of a deleted item (each failed run
    // put the document back).
    let e = failure(&mut s, "var t = app.activeDocument.pageItems[0].tags[0]; t.remove(); t.typename;");
    assert!(e.contains("Stale tag"), "{e}");
    let e = failure(&mut s, "var i = app.activeDocument.pageItems[1], all = i.tags; i.remove(); all.typename;");
    assert!(e.contains("Stale page item"), "{e}");
    let e = failure(&mut s, "var i = app.activeDocument.pageItems[1], t = i.tags[0], all = i.tags; i.remove(); all.length;");
    assert!(e.contains("Stale page item"), "{e}");
    let e = failure(&mut s, "var i = app.activeDocument.pageItems[1], t = i.tags[0]; i.remove(); t.value;");
    assert!(e.contains("Stale page item"), "{e}");
    // A tag added after another was deleted does not take the deleted one's place.
    let e = failure(&mut s, "var all = app.activeDocument.pageItems[0].tags, t = all[0]; t.remove(); all.add(); t.name;");
    assert!(e.contains("Stale tag"), "{e}");
    // Nor after the run undoes the add: the undone document's next id does not give the tag's id
    // out again.
    let e = failure(&mut s, "var all = app.activeDocument.pageItems[0].tags, t = all.add(); vc.run('edit.undo'); all.add().name = 'u'; t.name;");
    assert!(e.contains("Stale tag"), "{e}");
    // Nor when the deleted tag's id was ahead of the document's next id (a tag pasted from
    // another document).
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let ahead = d.peek_next_id() + 2;
    d.node_mut(a).unwrap().edit_attrs(|at| at.tags = vec![ObjectTag { id: ahead, name: "p".into(), value: String::new() }]);
    let e = failure(&mut s, "var all = app.activeDocument.pageItems[0].tags, t = all[0]; t.remove(); all.add(); all.add(); all.add(); t.name;");
    assert!(e.contains("Stale tag"), "{e}");
}

#[test]
fn tag_commands_check_their_params_and_skip_unchanged_edits() {
    let (mut s, a, _) = doc();
    let tag = s.execute("object.tag.add", &json!({"id": a.0, "name": "k"})).unwrap()["tag"].as_u64().unwrap();
    let before = undo_steps(&s);
    assert_eq!(s.execute("object.tag.set", &json!({"id": a.0, "tag": tag, "name": "k"})).unwrap()["changed"], false);
    assert_eq!(s.execute("object.tag.removeAll", &json!({"ids": []})).unwrap()["changed"], 0);
    assert_eq!(undo_steps(&s), before);
    let too_long = "x".repeat(MAX_TAG_TEXT + 1);
    for (id, p) in [
        ("object.tag.add", json!({"id": a.0, "name": too_long})),
        ("object.tag.add", json!({"id": a.0, "value": 3})),
        ("object.tag.add", json!({"id": a.0, "name": null})),
        ("object.tag.set", json!({"id": a.0, "tag": tag, "name": null, "value": "updated"})),
        ("object.tag.set", json!({"id": a.0, "tag": tag, "value": null})),
        ("object.tag.add", json!({"id": 999_999})),
        ("object.tag.add", json!({"id": "1"})),
        ("object.tag.set", json!({"id": a.0, "tag": tag})),
        ("object.tag.set", json!({"id": a.0, "tag": tag + 1, "name": "n"})),
        ("object.tag.remove", json!({"id": a.0, "tag": -1})),
        ("object.tag.removeAll", json!({"ids": [999_999]})),
        ("object.tags", json!({})),
    ] {
        assert!(s.execute(id, &p).is_err(), "{id} {p}");
    }
    let layer = s.active().unwrap().doc.layers[0].id;
    assert!(s.execute("object.tag.add", &json!({"id": layer.0})).is_err());
    assert_eq!(undo_steps(&s), before);
    assert_eq!(s.execute("object.tags", &json!({"id": a.0})).unwrap(), json!({"tags": [{"tag": tag, "name": "k", "value": ""}]}));
}
