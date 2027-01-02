//! What this version can't read of a document's stored brushes and symbol settings, such as a brush of a type that a
//! later version adds, stays when a command writes them again.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_brush::DOC_KEY;
use vectorcraft_doc::{Document, NodeId, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE, SYMBOL_PIXEL_ALIGNED, SYMBOL_REGISTRATION, SYMBOL_SIZES};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn doc_mut(s: &mut Session) -> &mut Document {
    Arc::make_mut(&mut s.doc_mut().unwrap().doc)
}

fn rect(s: &mut Session, x: f64) -> Value {
    run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 60, "height": 20}))["id"].clone()
}

/// A stored brush of a type that this version doesn't have.
fn later(name: &str) -> Value {
    json!({"name": name, "type": "later", "settings": {"flow": 0.5}})
}

/// Gives the active document the brushes "Wave", "Nib", "Leaf", "Leaf copy" and "Pen" in place of the default ones. This
/// version can't read Wave and Leaf copy. Nib and Pen are calligraphic. Leaf is an art brush, which a stroke uses, of a
/// rectangle and of type in the character style "Label". Its entry, its art and that type have a field that this version
/// doesn't have ([`marks`]). The type and another rectangle are selected.
fn store_brushes(s: &mut Session) {
    let plate = rect(s, 10.0);
    let text = run(s, "text.create", json!({"x": 10, "y": 60, "text": "Ink"}))["id"].clone();
    run(s, "charStyle.new", json!({"name": "Label", "attrs": {"size": 20}}));
    run(s, "charStyle.apply", json!({"name": "Label", "id": text}));
    run(s, "brush.new", json!({"type": "calligraphic", "name": "Nib"}));
    run(s, "brush.new", json!({"type": "art", "name": "Leaf", "ids": [plate, text]}));
    run(s, "brush.new", json!({"type": "calligraphic", "name": "Pen"}));
    run(s, "brush.apply", json!({"name": "Leaf", "ids": [plate]}));
    let other = rect(s, 200.0);
    run(s, "select.set", json!({"ids": [text, other]}));

    let entries = doc_mut(s).unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut).unwrap();
    entries.retain(|entry| ["Nib", "Leaf", "Pen"].iter().any(|name| entry["name"] == *name));
    let leaf = &mut entries[1];
    leaf["mark"] = json!(1);
    leaf["art"]["mark"] = json!(2);
    leaf["art"]["kind"]["children"][1]["mark"] = json!(3);
    entries.insert(2, later("Leaf copy"));
    entries.insert(0, later("Wave"));
}

fn stored_session() -> Session {
    let mut s = session();
    store_brushes(&mut s);
    s
}

fn entries(s: &Session) -> &[Value] {
    doc(s).unknown[DOC_KEY].as_array().unwrap()
}

fn names(s: &Session) -> Vec<&str> {
    entries(s).iter().map(|entry| entry["name"].as_str().unwrap()).collect()
}

/// How many objects in `v` have the field that [`store_brushes`] adds.
fn marks(v: &Value) -> usize {
    match v {
        Value::Object(fields) => usize::from(fields.contains_key("mark")) + fields.values().map(marks).sum::<usize>(),
        Value::Array(items) => items.iter().map(marks).sum(),
        _ => 0,
    }
}

/// The commands that write the brush library again keep the brushes that can't be read, in their places, and the
/// fields that this version doesn't have. A copy of a brush has them too, and new art has none, also when it is made of
/// an object that the art before was made of.
#[test]
fn commands_keep_what_they_cant_read_of_the_brushes() {
    const SAME: &[&str] = &["Wave", "Nib", "Leaf", "Leaf copy", "Pen"];
    // The command, its parameters, the brushes that the document then stores and the number of fields.
    let cases: [(&str, Value, &[&str], usize); _] = [
        ("brush.new", json!({"type": "calligraphic", "name": "Fan"}), &["Wave", "Nib", "Leaf", "Leaf copy", "Pen", "Fan"], 3),
        ("brush.duplicate", json!({"name": "Leaf"}), &["Wave", "Nib", "Leaf", "Leaf copy", "Pen", "Leaf copy 2"], 6),
        ("brush.move", json!({"name": "Pen", "to": 0}), &["Wave", "Pen", "Nib", "Leaf copy", "Leaf"], 3),
        ("brush.options", json!({"name": "Leaf", "params": {"width": 50}}), SAME, 3),
        ("brush.options", json!({"name": "Leaf", "newName": "Petal"}), &["Wave", "Nib", "Petal", "Leaf copy", "Pen"], 3),
        ("brush.delete", json!({"name": "Nib"}), &["Wave", "Leaf", "Leaf copy", "Pen"], 3),
        ("brush.delete", json!({"name": "Nib", "expandStrokes": true}), &["Wave", "Leaf", "Leaf copy", "Pen"], 3),
        ("brush.replaceArt", json!({"name": "Leaf"}), SAME, 1),
        ("brush.replaceArt", json!({"name": "Leaf", "applyToStrokes": false}), &["Wave", "Nib", "Leaf", "Leaf copy", "Leaf copy 2", "Pen"], 4),
        ("file.documentColorMode", json!({"mode": "cmyk"}), SAME, 3),
        ("charStyle.rename", json!({"name": "Label", "to": "Tag"}), SAME, 3),
    ];
    for (command, params, stored, fields) in cases {
        let mut s = stored_session();
        let before = entries(&s).to_vec();
        run(&mut s, command, params.clone());
        assert_ne!(entries(&s), before, "{command} {params} changes the brushes");
        assert_eq!(names(&s), stored, "{command} {params}");
        let unread: Vec<&Value> = entries(&s).iter().filter(|entry| entry["type"] == "later").collect();
        assert_eq!(unread, [&later("Wave"), &later("Leaf copy")], "{command} {params}");
        assert_eq!(entries(&s).iter().map(marks).sum::<usize>(), fields, "{command} {params}");
    }
}

/// Replace Brush Art puts in art without those fields, also when the brush was made of the same art. The other tiles of a
/// pattern brush keep theirs, and so do those of a copy that the command adds.
#[test]
fn replaced_art_keeps_nothing_of_equal_art_before() {
    let mut s = session();
    let tile = rect(&mut s, 10.0);
    run(&mut s, "brush.new", json!({"type": "pattern", "name": "Rope", "ids": [tile]}));
    let other = rect(&mut s, 200.0);
    run(&mut s, "brush.apply", json!({"name": "Rope", "ids": [other]}));
    let list = doc_mut(&mut s).unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut).unwrap();
    let entry = list.last_mut().unwrap();
    entry["start"] = entry["side"].clone();
    entry["side"]["mark"] = json!(1);
    entry["start"]["mark"] = json!(2);
    let stored = entry.clone();
    let mut replaced = stored.clone();
    replaced["side"].as_object_mut().unwrap().remove("mark");
    let mut copy = replaced.clone();
    copy["name"] = json!("Rope copy");

    run(&mut s, "brush.replaceArt", json!({"name": "Rope", "ids": [tile], "applyToStrokes": false}));
    assert!(entries(&s).ends_with(&[stored, copy.clone()]), "{:?}", names(&s));
    run(&mut s, "brush.replaceArt", json!({"name": "Rope", "ids": [tile]}));
    assert!(entries(&s).ends_with(&[replaced, copy]), "{:?}", names(&s));
}

/// A new brush gets a number when a stored brush that can't be read has its name, and a brush can't be renamed to it.
#[test]
fn a_brush_does_not_take_the_name_of_one_that_cant_be_read() {
    let mut s = stored_session();
    assert_eq!(run(&mut s, "brush.new", json!({"type": "calligraphic", "name": "Wave"}))["name"], "Wave 2");
    let before = entries(&s).to_vec();
    let refused = s.execute("brush.options", &json!({"name": "Nib", "newName": "Wave"})).unwrap_err().to_string();
    assert!(refused.contains("`Wave` that this version can't read"), "{refused}");
    assert_eq!(entries(&s), before);
}

/// So does a brush that comes with pasted or placed art, with a graphic style or from a brush library.
#[test]
fn a_brush_from_elsewhere_does_not_take_the_name_of_one_that_cant_be_read() {
    const WITH_WAVE: [&str; 6] = ["Wave", "Nib", "Leaf", "Leaf copy", "Pen", "Wave 2"];
    let stroke_brushes = |s: &Session, id: &Value| {
        let mut names = vec![];
        let node = doc(s).node(NodeId(id.as_u64().unwrap())).unwrap();
        node.walk(&mut |n| names.extend(n.appearance.stroke().and_then(|stroke| stroke.brush.clone())));
        names
    };
    let mut source = session();
    run(&mut source, "brush.new", json!({"type": "calligraphic", "name": "Wave", "params": {"size": 12}}));
    let art = rect(&mut source, 10.0);
    run(&mut source, "brush.apply", json!({"name": "Wave", "ids": [art]}));
    run(&mut source, "graphicStyle.new", json!({"name": "Inked", "id": art}));
    let styles = run(&mut source, "graphicStyle.saveLibrary", json!({"names": ["Inked"], "name": "Inks"}))["data"].clone();
    let file = run(&mut source, "document.serialize", json!({"format": "vectorcraft"}))["dataBase64"].clone();
    run(&mut source, "select.set", json!({"ids": [art]}));
    run(&mut source, "edit.copy", json!({}));

    run(&mut source, "file.new", json!({"width": 400, "height": 300}));
    store_brushes(&mut source);
    let pasted = run(&mut source, "edit.paste", json!({}));
    assert_eq!(stroke_brushes(&source, &pasted["ids"][0]), ["Wave 2"]);
    assert_eq!(names(&source), WITH_WAVE);

    let mut s = stored_session();
    let placed = run(&mut s, "file.place", json!({"name": "art.vectorcraft", "dataBase64": file, "crop": "bounding"}));
    assert_eq!(stroke_brushes(&s, &placed["ids"][0]), ["Wave 2"]);
    assert_eq!(names(&s), WITH_WAVE);

    let mut s = stored_session();
    let library = run(&mut s, "graphicStyle.loadLibrary", json!({"data": styles, "name": "inks.vcstyles"}))["library"].clone();
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(doc(&s).graphic_style("Inked").unwrap().brushes().collect::<Vec<_>>(), ["Wave 2"]);
    assert_eq!(names(&s), WITH_WAVE);

    let mut s = stored_session();
    let added = run(&mut s, "brush.addFromLibrary", json!({"library": "art-ribbons", "name": "Wave"}));
    assert_eq!(added["added"], json!(["Wave 2"]));
    assert_eq!(names(&s), WITH_WAVE);
}

/// The document's style of the same name and look as one of a library is another style when its brush can't be read, so
/// the library's style comes in with its own brush.
#[test]
fn a_style_with_a_brush_that_cant_be_read_is_not_the_one_of_a_library() {
    let mut s = session();
    run(&mut s, "brush.new", json!({"type": "calligraphic", "name": "Wave"}));
    let art = rect(&mut s, 10.0);
    run(&mut s, "brush.apply", json!({"name": "Wave", "ids": [art]}));
    run(&mut s, "graphicStyle.new", json!({"name": "Inked", "id": art}));
    let styles = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Inked"], "name": "Inks"}))["data"].clone();
    let library = run(&mut s, "graphicStyle.loadLibrary", json!({"data": styles, "name": "inks.vcstyles"}))["library"].clone();
    let add = |s: &mut Session| run(s, "graphicStyle.addFromLibrary", json!({"library": library}))["added"].clone();
    assert_eq!(add(&mut s), json!([]), "the style with its brush is the same");
    doc_mut(&mut s).unknown.insert(DOC_KEY.into(), json!([later("Wave")]));
    assert_eq!(add(&mut s), json!(["Inked 2"]));
    let brushes = |name: &str| doc(&s).graphic_style(name).unwrap().brushes().collect::<Vec<_>>();
    assert_eq!((brushes("Inked"), brushes("Inked 2")), (vec!["Wave"], vec!["Wave 2"]));
    assert_eq!(names(&s), ["Wave", "Wave 2"]);
}

/// The settings of a symbol follow it to its new name as they are stored, those that this version can't read included.
#[test]
fn a_renamed_symbol_keeps_settings_that_cant_be_read() {
    let keys = [SYMBOL_SIZES, SYMBOL_REGISTRATION, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE, SYMBOL_PIXEL_ALIGNED];
    for options in [
        json!({"name": "Mark", "newName": "Badge"}),
        json!({"name": "Mark", "newName": "Badge", "registration": 4, "exportType": "movieClip", "nineSlice": false, "alignToPixelGrid": false}),
    ] {
        let mut s = session();
        let art = rect(&mut s, 10.0);
        run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [art]}));
        for key in keys {
            doc_mut(&mut s).unknown.insert(key.into(), json!({"Mark": ["later", key]}));
        }
        run(&mut s, "symbol.options", options);
        for key in keys {
            assert_eq!(doc(&s).unknown.get(key), Some(&json!({"Badge": ["later", key]})), "{key}");
        }
    }
}
