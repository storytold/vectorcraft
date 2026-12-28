use serde_json::{Value, json};
use vectorcraft_doc::{Kinsoku, NodeId, NodeKind};

use crate::Session;

include!("../../tests/support/cmd/kinsokusets/tests.rs");

/// A paragraph style that gives only a built-in Kinsoku Set replaces a custom set on the paragraphs
/// it is applied to: the style keeps Kinsoku Set's custom set with its built-in choice. One whose
/// attributes give only a custom set (written by hand into a file) brings Hard with it.
#[test]
fn a_style_with_a_built_in_kinsoku_set_replaces_a_custom_set() {
    let mut s = session();
    s.execute("type.kinsokuSets.set", &json!({"sets": [tight()]})).unwrap();
    let id = type_object(&mut s);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (style, kinsoku, name) in [("Soft Only", "soft", "Soft"), ("None Only", "none", "None"), ("Hard Only", "hard", "Hard")] {
        s.execute("text.setFormat", &json!({"kinsoku": "Tight"})).unwrap();
        assert_eq!(text(&s, id).para_at(0).kinsoku_name(), "Tight");
        s.execute("paraStyle.new", &json!({"name": style, "attrs": {"kinsoku": kinsoku}})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": style, "id": id})).unwrap();
        let t = text(&s, id);
        assert_eq!((t.para_at(0).kinsoku_name(), t.para_at(1).kinsoku_name()), (name, name), "{style}");
    }
    s.execute("text.setFormat", &json!({"kinsoku": "soft"})).unwrap();
    let only_set = serde_json::Map::from_iter([("kinsoku_set".to_string(), tight_set(&s))]);
    let def = vectorcraft_doc::TextStyleDef::new("Set Only", only_set);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).para_styles.push(def);
    s.execute("paraStyle.apply", &json!({"name": "Set Only", "id": id})).unwrap();
    assert_eq!(text(&s, id).para_at(0).kinsoku_name(), "Tight");
}

/// Type pasted into another document brings its custom sets: a missing set is added, the
/// document's set of that name with the same characters is used, and one with other characters
/// keeps its own and the pasted set comes in under a free name, so editing the document's set
/// leaves the pasted paragraphs alone. A paragraph style that comes along takes the same set. A
/// document with no room for another set gives the pasted paragraphs Hard.
#[test]
fn pasted_type_brings_its_kinsoku_sets() {
    let mut s = session();
    s.execute("type.kinsokuSets.set", &json!({"sets": [tight()]})).unwrap();
    let id = type_object(&mut s);
    s.execute("paraStyle.new", &json!({"name": "Tight Body", "attrs": {"kinsoku_set": tight_set(&s)}})).unwrap();
    s.execute("paraStyle.apply", &json!({"name": "Tight Body", "id": id})).unwrap();
    let source = s.doc().unwrap().doc.kinsoku_sets[0].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let pasted = |s: &mut Session| -> (vectorcraft_doc::TextObject, Value) {
        let v = s.execute("edit.paste", &json!({})).unwrap();
        (text(s, v["ids"][0].as_u64().unwrap()), v)
    };
    let style_set = |s: &Session| s.doc().unwrap().doc.para_styles.iter().find(|st| st.name == "Tight Body").unwrap().attrs["kinsoku_set"].clone();

    // Pasted back after the set was edited: the document's set as it is now, laid out anew.
    s.execute("type.kinsokuSets.set", &json!({"sets": [{"name": "Tight", "cannotStart": "いうかきく"}]})).unwrap();
    let (t, _) = pasted(&mut s);
    let now = s.doc().unwrap().doc.kinsoku_sets[0].clone();
    assert_eq!(t.para_at(0).kinsoku_set.as_deref(), Some(&now));
    let mut fresh = t.clone();
    crate::cmd::typecmd::refresh_bounds(&mut fresh);
    assert!(fresh == t, "the pasted type is laid out with the document's set");

    // A document without the set.
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let (t, _) = pasted(&mut s);
    assert_eq!(names(&s), ["Tight"]);
    assert_eq!(t.para_at(1).kinsoku_set.as_deref(), Some(&source));
    assert_eq!(style_set(&s), json!(source));
    let (_, again) = pasted(&mut s);
    assert_eq!((again["added"].clone(), names(&s)), (json!(0), vec!["Tight".to_string()]), "a second paste uses the set the first added");

    // A document whose set of that name has other characters.
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("type.kinsokuSets.set", &json!({"sets": [{"name": "TIGHT", "cannotStart": "ー"}]})).unwrap();
    let (t, v) = pasted(&mut s);
    assert_eq!(names(&s), ["TIGHT", "Tight 2"]);
    let p = t.para_at(0);
    assert_eq!((p.kinsoku_name(), p.kinsoku_set.as_deref().map(|k| &k.cannot_start)), ("Tight 2", Some(&source.cannot_start)));
    assert_eq!(style_set(&s)["name"], "Tight 2");
    assert!(v["renamed"].as_array().unwrap().contains(&json!({"kind": "kinsokuSet", "from": "Tight", "to": "Tight 2"})), "{v}");
    let kept = json!(s.doc().unwrap().doc.kinsoku_sets[1]);
    s.execute("type.kinsokuSets.set", &json!({"sets": [{"name": "TIGHT", "cannotStart": "ッ"}, kept]})).unwrap();
    let users = s.execute("type.kinsokuSets.list", &json!({})).unwrap();
    assert_eq!(users["sets"][0]["paragraphs"], 0, "editing the document's own set leaves the pasted paragraphs alone: {users}");

    // A document with no room for another set.
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let full: Vec<Value> = (0..256).map(|i| json!({"name": format!("Set {i}")})).collect();
    s.execute("type.kinsokuSets.set", &json!({"sets": full})).unwrap();
    let (t, _) = pasted(&mut s);
    assert_eq!(names(&s).len(), 256);
    let p = t.para_at(0);
    assert_eq!((p.kinsoku_set.is_none(), p.kinsoku), (true, Kinsoku::Hard));
    assert_eq!(style_set(&s), Value::Null);
}

/// Type pasted back after its set was edited breaks its lines by the set as it is now: with B in
/// Cannot End Line the first line of `A B C` ends at A, and once the set holds nothing, it ends at B.
#[test]
fn pasted_type_relayouts_after_its_kinsoku_set_was_edited() {
    let mut s = session();
    s.execute("type.kinsokuSets.set", &json!({"sets": [{"name": "Tight", "cannotEnd": "B"}]})).unwrap();
    let create = json!({"x": 10, "y": 10, "text": "A B C", "size": 20, "font": "JetBrains Mono", "area": {"width": 40, "height": 120}});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("text.setFormat", &json!({"kinsoku": "Tight"})).unwrap();
    let lines = |t: &vectorcraft_doc::TextObject| t.baselines().collect::<Vec<_>>();
    let first_width = |t: &vectorcraft_doc::TextObject| t.baselines().next().map(|(a, b)| b.x - a.x).unwrap_or_default();
    let copied = text(&s, id);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("type.kinsokuSets.set", &json!({"sets": [{"name": "Tight"}]})).unwrap();
    // The set's edit lays the type in the document out anew, and its first line takes B.
    let edited = text(&s, id);
    assert_eq!(lines(&edited).len(), 2);
    assert!(first_width(&edited) > first_width(&copied), "{:?} against {:?}", lines(&edited), lines(&copied));

    let v = s.execute("edit.paste", &json!({})).unwrap();
    let t = text(&s, v["ids"][0].as_u64().unwrap());
    let now = s.doc().unwrap().doc.kinsoku_sets[0].clone();
    assert_eq!(t.para_at(0).kinsoku_set.as_deref(), Some(&now));
    let mut fresh = t.clone();
    crate::cmd::typecmd::refresh_bounds(&mut fresh);
    assert_eq!(lines(&t), lines(&fresh), "the pasted type is laid out with the edited set");
    assert_eq!(first_width(&t), first_width(&edited));
}
