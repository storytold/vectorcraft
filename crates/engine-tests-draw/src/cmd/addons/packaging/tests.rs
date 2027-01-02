//! Tests for Packaging Tools: fold line roles, their swatches and the role table.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vectorcraft_engine_test_support::{calls::undo_len, clip::id_of};

use crate::*;

fn session(mode: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400, "colorMode": mode})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn set_role(s: &mut Session, p: Value) -> Value {
    s.execute("addon.packaging.setRole", &p).unwrap()
}

fn err(s: &mut Session, cmd: &str, p: Value) -> String {
    s.execute(cmd, &p).unwrap_err().to_string()
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// The `roles` query's counts, in role order.
fn counts(s: &mut Session, p: Value) -> Vec<u64> {
    let r = s.execute("addon.packaging.roles", &p).unwrap();
    r["roles"].as_array().unwrap().iter().map(|r| r["count"].as_u64().unwrap()).collect()
}

#[test]
fn set_role_makes_the_spot_swatch_and_links_the_top_stroke() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    assert!(s.doc().unwrap().doc.swatch("Cut").is_none());
    let before = undo_len(&s);
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert_eq!((r["changed"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(0)));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    let d = &s.doc().unwrap().doc;
    let sw = d.swatch("Cut").unwrap();
    assert!(sw.global && sw.spot, "{sw:?}");
    assert_eq!(sw.paint, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), "100% magenta in a CMYK document");
    let st = node(&s, a).appearance.stroke().cloned().unwrap();
    assert!(matches!(&st.paint, Paint::Solid { swatch: Some(n), tint, .. } if n == "Cut" && *tint == 1.0), "{:?}", st.paint);
    assert!(st.overprint, "role strokes overprint by default");
    // Again: nothing changes, and no undo step is recorded.
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert_eq!(r["changed"].as_u64(), Some(0));
    assert_eq!(undo_len(&s), before + 1);
    // Undo takes the swatch away with the role.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.swatch("Cut").is_none());
}

#[test]
fn each_role_gets_its_own_swatch_color_in_the_document_s_mode() {
    let mut s = session("rgb");
    for (i, role) in ["cut", "crease", "partialCut", "perforation"].into_iter().enumerate() {
        let id = rect(&mut s, 20.0 + 60.0 * i as f64);
        set_role(&mut s, json!({"role": role, "ids": [id.0]}));
    }
    let d = &s.doc().unwrap().doc;
    let colors: Vec<Color> = ["Cut", "Crease", "Partial Cut", "Perforation"].iter().map(|n| d.swatch(n).unwrap().paint.color().unwrap()).collect();
    assert!(colors.iter().all(|c| matches!(c, Color::Rgb { .. })), "an RGB document's swatches are RGB: {colors:?}");
    assert_eq!(colors.iter().map(|c| c.to_hex()).collect::<BTreeSet<_>>().len(), 4, "four colors: {colors:?}");
}

#[test]
fn a_path_without_a_stroke_gets_one_and_overprint_can_be_left_off() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.edit("strip", |d, _| {
        let n = d.node_mut(a).unwrap();
        n.appearance.items.retain(AppearanceItem::is_fill);
        Ok(())
    })
    .unwrap();
    assert!(node(&s, a).appearance.stroke().is_none());
    set_role(&mut s, json!({"role": "crease", "ids": [a.0], "overprint": false}));
    let st = node(&s, a).appearance.stroke().cloned().unwrap();
    assert_eq!(st.width, 1.0, "a 1 pt stroke");
    assert!(!st.overprint);
    assert!(matches!(&st.paint, Paint::Solid { swatch: Some(n), .. } if n == "Crease"));
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "cut", "ids": [a.0], "overprint": "yes"})).contains("overprint"));
}

#[test]
fn none_takes_the_role_away_and_keeps_the_color() {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 100.0));
    set_role(&mut s, json!({"role": "perforation", "ids": [a.0]}));
    let shown = node(&s, a).appearance.stroke().unwrap().paint.color().unwrap();
    let before = undo_len(&s);
    let r = set_role(&mut s, json!({"role": "none", "ids": [a.0, b.0]}));
    assert_eq!(r["changed"].as_u64(), Some(1), "the plain rectangle has no role to take away");
    assert_eq!(undo_len(&s), before + 1);
    let st = node(&s, a).appearance.stroke().cloned().unwrap();
    assert_eq!(st.paint, Paint::solid(shown));
    assert!(!st.overprint);
    assert_eq!(counts(&mut s, json!({"ids": [a.0, b.0]})), [0, 0, 0, 0]);
    // Nothing left with a role: no undo step.
    set_role(&mut s, json!({"role": "none", "ids": [a.0, b.0]}));
    assert_eq!(undo_len(&s), before + 1);
}

#[test]
fn bad_roles_and_targets_are_refused() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "fold", "ids": [a.0]})).contains("unknown role"));
    assert!(err(&mut s, "addon.packaging.setRole", json!({"ids": [a.0]})).contains("role"));
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": 3, "ids": [a.0]})).contains("role"));
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("addon.packaging.setRole", &json!({"role": "cut"})).is_err(), "nothing selected");
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 200, "text": "Lid", "size": 20})).unwrap());
    let before = undo_len(&s);
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "cut", "ids": [t.0]})).contains("select a path"));
    assert_eq!(undo_len(&s), before);
    assert!(s.doc().unwrap().doc.swatch("Cut").is_none(), "a refused run makes no swatch");
    // Text beside a path is skipped and counted.
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0, t.0]}));
    assert_eq!((r["changed"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(1)));
}

#[test]
fn groups_are_walked_and_their_locked_and_hidden_members_left_out() {
    let mut s = session("cmyk");
    let (a, b, c) = (rect(&mut s, 20.0), rect(&mut s, 100.0), rect(&mut s, 180.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0, c.0]})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.edit("lock", |d, _| {
        d.node_mut(b).unwrap().locked = true;
        d.node_mut(c).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    let r = set_role(&mut s, json!({"role": "crease", "ids": [g.0]}));
    assert_eq!(r["ids"], json!([a.0]));
    assert_eq!(r["skipped"].as_u64(), Some(2), "the locked and the hidden member");
    assert_eq!(counts(&mut s, json!({"ids": [g.0]})), [0, 1, 0, 0]);
    // Named directly, a locked or hidden path is left out too.
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0, b.0, c.0]}));
    assert_eq!((r["ids"].clone(), r["skipped"].as_u64()), (json!([a.0]), Some(2)));
    let before = undo_len(&s);
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "cut", "ids": [b.0]})).contains("locked"));
    assert_eq!(undo_len(&s), before);
    assert_eq!(counts(&mut s, json!({"ids": [b.0, c.0]})), [0, 0, 0, 0]);
}

#[test]
fn a_clip_group_s_clipping_path_is_skipped_and_counted() {
    let mut s = session("cmyk");
    let (art, mask) = (rect(&mut s, 20.0), rect(&mut s, 30.0));
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    let g = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    let r = set_role(&mut s, json!({"role": "cut", "ids": [g.0]}));
    assert_eq!((r["ids"].clone(), r["skipped"].as_u64()), (json!([art.0]), Some(1)), "the clipping path is left out and counted");
}

#[test]
fn a_group_and_its_member_count_once_and_locked_lines_count_in_every_scope() {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 100.0));
    set_role(&mut s, json!({"role": "cut", "ids": [b.0]}));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let r = set_role(&mut s, json!({"role": "crease", "ids": [g.0, a.0]}));
    assert_eq!(r["ids"], json!([a.0, b.0]), "each path once");
    assert_eq!(counts(&mut s, json!({"ids": [g.0, a.0]})), [0, 2, 0, 0]);
    set_role(&mut s, json!({"role": "cut", "ids": [b.0]}));
    s.edit("lock", |d, _| {
        d.node_mut(b).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    // A locked line keeps its role and is counted, whether its group is selected or not.
    assert_eq!(counts(&mut s, json!({"ids": [g.0]})), [1, 1, 0, 0]);
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(counts(&mut s, json!({})), [1, 1, 0, 0]);
}

#[test]
fn a_process_swatch_named_like_a_role_swatch_keeps_its_name() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.execute("swatch.new", &json!({"name": "Cut", "color": "#ff0000"})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.unknown.get("packagingRoles").unwrap()["cut"], json!("Cut 2"));
    assert!(d.swatch("Cut 2").is_some_and(|w| w.spot), "the role swatch is made beside it");
    assert!(d.swatch("Cut").is_some_and(|w| !w.global), "the process swatch is left as it was");
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [1, 0, 0, 0]);
}

#[test]
fn the_free_role_swatch_name_is_searched_past_ten_thousand() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    let taken = std::iter::once("Cut".to_string()).chain((2..10_000).map(|i| format!("Cut {i}"))).chain(["Cut 10004".to_string()]);
    let process = |name: String| vectorcraft_color::Swatch { name, paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: false, spot: false };
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.extend(taken.map(process));
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.unknown.get("packagingRoles").unwrap()["cut"], json!("Cut 10000"));
    assert!(d.swatch("Cut 10000").is_some_and(|w| w.spot), "the role swatch is made under the first free name");
    assert!(d.swatch("Cut 10004").is_some_and(|w| !w.global), "a taken name is left as it was");
}

#[test]
fn a_merged_role_swatch_hands_its_role_to_the_kept_swatch() {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 100.0));
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    set_role(&mut s, json!({"role": "crease", "ids": [b.0]}));
    s.execute("swatch.new", &json!({"name": "Die", "color": {"model": "cmyk", "c": 0, "m": 0.8, "y": 0.2, "k": 0}, "spot": true})).unwrap();
    s.execute("swatch.merge", &json!({"names": ["Die", "Cut"]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("packagingRoles").unwrap()["cut"], json!("Die"));
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [1, 0, 0, 0], "the cut line is still a cut line");
    // A kept swatch that already carries a role keeps it; the merged role's lines take it.
    s.execute("swatch.merge", &json!({"names": ["Crease", "Die"]})).unwrap();
    let table = s.doc().unwrap().doc.unknown.get("packagingRoles").cloned().unwrap();
    assert_eq!((&table["cut"], &table["crease"]), (&json!("Die"), &json!("Crease")), "{table}");
    assert_eq!(counts(&mut s, json!({"ids": [a.0, b.0]})), [0, 2, 0, 0]);
    // The next Make Cut Line makes the Cut role's swatch again.
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert!(s.doc().unwrap().doc.swatch("Die").is_some_and(|w| w.spot));
    assert_eq!(counts(&mut s, json!({"ids": [a.0, b.0]})), [1, 1, 0, 0]);
}

#[test]
fn a_global_process_swatch_can_carry_a_role() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.execute("swatch.new", &json!({"name": "Die", "color": {"model": "cmyk", "c": 0, "m": 0.8, "y": 0.2, "k": 0}, "global": true})).unwrap();
    s.execute("addon.packaging.setRoleSwatch", &json!({"role": "partialCut", "swatch": "Die"})).unwrap();
    set_role(&mut s, json!({"role": "partialCut", "ids": [a.0]}));
    assert!(matches!(&node(&s, a).appearance.stroke().unwrap().paint, Paint::Solid { swatch: Some(n), .. } if n == "Die"));
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [0, 0, 1, 0]);
}

#[test]
fn roles_counts_the_selection_or_the_whole_document() {
    let mut s = session("cmyk");
    let (a, b, c) = (rect(&mut s, 20.0), rect(&mut s, 100.0), rect(&mut s, 180.0));
    set_role(&mut s, json!({"role": "cut", "ids": [a.0, b.0]}));
    set_role(&mut s, json!({"role": "partialCut", "ids": [c.0]}));
    s.execute("select.set", &json!({"ids": [a.0, c.0]})).unwrap();
    let r = s.execute("addon.packaging.roles", &json!({})).unwrap();
    assert_eq!((r["scope"].as_str(), r["selected"].as_u64()), (Some("selection"), Some(2)));
    assert_eq!(counts(&mut s, json!({})), [1, 0, 1, 0]);
    s.execute("select.none", &json!({})).unwrap();
    let r = s.execute("addon.packaging.roles", &json!({})).unwrap();
    assert_eq!((r["scope"].as_str(), r["selected"].as_u64()), (Some("document"), Some(0)));
    assert_eq!(counts(&mut s, json!({})), [2, 0, 1, 0]);
    let rows = r["roles"].as_array().unwrap();
    assert_eq!(rows[0], json!({"role": "cut", "name": "Cut", "swatch": "Cut", "exists": true, "count": 2}));
    assert_eq!(rows[1]["exists"], json!(false), "no Crease swatch yet");
}

#[test]
fn role_swatches_maps_a_role_to_another_swatch() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    s.execute("swatch.new", &json!({"name": "Die", "color": {"model": "cmyk", "c": 0, "m": 0.8, "y": 0.2, "k": 0}, "spot": true})).unwrap();
    let before = undo_len(&s);
    let r = s.execute("addon.packaging.setRoleSwatch", &json!({"role": "cut", "swatch": "Die"})).unwrap();
    assert_eq!(r["changed"], json!(true));
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.doc().unwrap().doc.unknown.get("packagingRoles").unwrap()["cut"], json!("Die"));
    // The old swatch's objects keep their color and lose the role.
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [0, 0, 0, 0]);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert!(matches!(&node(&s, a).appearance.stroke().unwrap().paint, Paint::Solid { swatch: Some(n), .. } if n == "Die"));
    // The same mapping again changes nothing.
    let steps_now = undo_len(&s);
    let r = s.execute("addon.packaging.setRoleSwatch", &json!({"role": "cut", "swatch": "Die"})).unwrap();
    assert_eq!((r["changed"].clone(), undo_len(&s)), (json!(false), steps_now));
}

#[test]
fn a_renamed_role_swatch_keeps_its_role() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "crease", "ids": [a.0]}));
    s.execute("swatch.edit", &json!({"name": "Crease", "newName": "Score"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("packagingRoles").unwrap()["crease"], json!("Score"));
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [0, 1, 0, 0]);
    // A swatch that carries no role leaves the table alone.
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
    s.execute("swatch.edit", &json!({"name": "Ink", "newName": "Red Ink"})).unwrap();
    let table = s.doc().unwrap().doc.unknown.get("packagingRoles").cloned().unwrap();
    assert_eq!(table, json!({"cut": "Cut", "crease": "Score", "partialCut": "Partial Cut", "perforation": "Perforation"}));
    // Undo puts the old name back in the table with the swatch.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.unknown.get("packagingRoles").is_none());
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [0, 1, 0, 0]);
}

#[test]
fn a_role_swatch_renamed_to_another_role_s_name_leaves_each_role_its_own_swatch() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    // No Crease swatch exists yet, so the name is free for the Cut swatch.
    s.execute("swatch.edit", &json!({"name": "Cut", "newName": "Crease"})).unwrap();
    let table = s.doc().unwrap().doc.unknown.get("packagingRoles").cloned().unwrap();
    assert_eq!((&table["cut"], &table["crease"]), (&json!("Crease"), &json!("Crease 2")), "{table}");
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [1, 0, 0, 0], "the line is still a cut line");
}

#[test]
fn a_role_swatch_that_stops_being_global_hands_its_role_to_a_new_swatch() {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 100.0));
    set_role(&mut s, json!({"role": "perforation", "ids": [a.0]}));
    s.execute("swatch.edit", &json!({"name": "Perforation", "spot": false, "global": false})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("packagingRoles").unwrap()["perforation"], json!("Perforation 2"));
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [0, 0, 0, 0], "the unlinked stroke has no role");
    set_role(&mut s, json!({"role": "perforation", "ids": [b.0]}));
    assert!(s.doc().unwrap().doc.swatch("Perforation 2").is_some_and(|w| w.spot));
    assert_eq!(counts(&mut s, json!({"ids": [b.0]})), [0, 0, 0, 1]);
}

/// A role that this version doesn't have stays in the role table when a command changes the table. It follows its swatch
/// to a new name and into the swatch that it is merged into, and no other role gets that swatch or its name.
#[test]
fn a_role_that_this_version_does_not_have_keeps_its_swatch() {
    const SET_ROLE_SWATCH: &str = "addon.packaging.setRoleSwatch";
    let mut s = session("cmyk");
    let add = |s: &mut Session, name: &str| {
        s.execute("swatch.new", &json!({"name": name, "color": {"model": "cmyk", "c": 0, "m": 0.8, "y": 0.2, "k": 0}, "spot": true})).unwrap();
    };
    for name in ["Score", "Die", "Ink"] {
        add(&mut s, name);
    }
    let store = |s: &mut Session, table: Value| {
        s.edit("roles", |d, _| {
            d.unknown.insert("packagingRoles".into(), table);
            Ok(())
        })
        .unwrap();
    };
    // The swatches of the role "score", which a later version could have, and of this version's role `id`.
    let swatches = |s: &Session, id: &str| {
        let table = &s.doc().unwrap().doc.unknown["packagingRoles"];
        ["score", id].map(|id| table[id].as_str().unwrap().to_string())
    };
    store(&mut s, json!({"score": "Score"}));
    s.execute(SET_ROLE_SWATCH, &json!({"role": "cut", "swatch": "Die"})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Score", "Die"]);
    let refused = err(&mut s, SET_ROLE_SWATCH, json!({"role": "crease", "swatch": "Score"}));
    assert!(refused.contains("`Score` already carries a role"), "{refused}");
    s.execute("swatch.edit", &json!({"name": "Score", "newName": "Groove"})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Groove", "Die"]);
    s.execute("swatch.merge", &json!({"names": ["Ink", "Groove"]})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Ink", "Die"]);
    // A kept swatch that carries such a role keeps it.
    s.execute("swatch.merge", &json!({"names": ["Ink", "Die"]})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Ink", "Die"]);
    // Another role's swatch takes the name that it has without a swatch, so it gets a name of its own.
    store(&mut s, json!({"cut": "Ink", "score": "Groove"}));
    s.execute("swatch.edit", &json!({"name": "Ink", "newName": "Groove"})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Groove 2", "Groove"]);
    // That name is not the one that the swatch had.
    s.execute("swatch.edit", &json!({"name": "Groove", "newName": "Groove 2"})).unwrap();
    store(&mut s, json!({"cut": "Groove 2", "score": "Groove"}));
    s.execute("swatch.edit", &json!({"name": "Groove 2", "newName": "Groove"})).unwrap();
    assert_eq!(swatches(&s, "cut"), ["Groove 3", "Groove"]);

    // Cut's swatch gets a name that is free, and "Cut 2" is not: the other role has it.
    store(&mut s, json!({"score": "Cut 2"}));
    s.execute("swatch.new", &json!({"name": "Cut", "color": "#ff0000"})).unwrap();
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert_eq!(swatches(&s, "cut"), ["Cut 2", "Cut 3"]);

    // The entries of the roles that keep their swatches stay, also one that can't be read. Crease is read as "Crease 2",
    // since Cut has its name.
    store(&mut s, json!({"cut": "Crease", "crease": {"swatch": "Fold"}, "partialCut": "", "score": "Groove"}));
    add(&mut s, "Ink");
    s.execute(SET_ROLE_SWATCH, &json!({"role": "perforation", "swatch": "Ink"})).unwrap();
    assert_eq!(
        s.doc().unwrap().doc.unknown["packagingRoles"],
        json!({"cut": "Crease", "crease": {"swatch": "Fold"}, "partialCut": "", "perforation": "Ink", "score": "Groove"})
    );
    // Once Cut has another swatch, Crease would be read as "Crease", so its entry is written too.
    add(&mut s, "Die 2");
    s.execute(SET_ROLE_SWATCH, &json!({"role": "cut", "swatch": "Die 2"})).unwrap();
    assert_eq!(
        s.doc().unwrap().doc.unknown["packagingRoles"],
        json!({"cut": "Die 2", "crease": "Crease 2", "partialCut": "Partial Cut", "perforation": "Ink", "score": "Groove"})
    );

    // A swatch that stops being global takes no role along to its new name.
    s.execute("swatch.edit", &json!({"name": "Groove", "newName": "Line", "spot": false, "global": false})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown["packagingRoles"]["score"], "Groove");
}

#[test]
fn a_color_group_named_like_a_role_swatch_keeps_its_name() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.execute("swatch.newGroup", &json!({"name": "Cut", "colors": ["#ff0000"]})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.unknown.get("packagingRoles").unwrap()["cut"], json!("Cut 2"));
    assert!(d.swatch("Cut 2").is_some_and(|w| w.spot) && d.swatch("Cut").is_none());
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [1, 0, 0, 0]);
}

#[test]
fn set_role_makes_a_deleted_role_swatch_again_for_strokes_that_still_name_it() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    s.execute("swatch.delete", &json!({"name": "Cut", "unlink": false})).unwrap();
    assert!(s.doc().unwrap().doc.swatch("Cut").is_none());
    let before = undo_len(&s);
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert_eq!(r["changed"].as_u64(), Some(0), "the stroke already names the swatch");
    assert!(s.doc().unwrap().doc.swatch("Cut").is_some_and(|w| w.spot), "the swatch is back");
    assert_eq!(undo_len(&s), before + 1, "as one undo step");
}

#[test]
fn a_hidden_stroke_is_shown_when_it_takes_a_role() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.edit("hide", |d, _| {
        if let Some(AppearanceItem::Stroke(st)) = d.node_mut(a).unwrap().appearance.items.iter_mut().find(|i| !i.is_fill()) {
            st.visible = false;
        }
        Ok(())
    })
    .unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert!(node(&s, a).appearance.stroke().unwrap().visible);
}

#[test]
fn revealed_ring_strokes_keep_their_row_order_apart_from_the_paint_winner() {
    for include_front in [false, true] {
        let (mut s, id) = graph("radar");
        let rings: Vec<_> = axis_lines(&s, id).into_iter().filter(|n| matches!(&n.kind, NodeKind::Path { path, .. } if path.is_closed())).collect();
        assert!(rings.len() > 1);
        let back = rings[0].id;
        let front = rings.last().unwrap().id;
        s.execute("paint.setFill", &json!({"ids": [front.0], "color": "#123456"})).unwrap();
        s.edit("hide ring stroke", |d, _| {
            let n = d.node_mut(back).unwrap();
            n.appearance.set_fill(Paint::solid(Color::rgb(1.0, 1.0, 1.0)));
            n.appearance.items.sort_by_key(|item| item.is_fill());
            n.appearance.stroke_mut().unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let ids = if include_front { vec![front.0, back.0] } else { vec![back.0] };
        set_role(&mut s, json!({"role": "cut", "ids": ids}));
        let spec = node(&s, id).extras().graph.as_ref().unwrap().clone();
        assert!(spec.label_styles.ring_rows.as_ref().unwrap().stroke_under);
        redraw(&mut s, id);
        for n in axis_lines(&s, id).iter().filter(|n| matches!(&n.kind, NodeKind::Path { path, .. } if path.is_closed())) {
            let items = &n.appearance.items;
            assert!(items.iter().rposition(|item| !item.is_fill()).unwrap() < items.iter().rposition(|item| item.is_fill()).unwrap());
            assert!(n.appearance.stroke().unwrap().visible);
        }
    }
}

#[test]
fn ordinary_paths_in_former_series_groups_keep_roles_without_a_warning() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let mark = marks(&s, id, 0)[0].id;
    s.execute("object.ungroup", &json!({"ids": [id.0]})).unwrap();
    let result = set_role(&mut s, json!({"role": "cut", "ids": [mark.0]}));
    assert!(result.get("notKept").is_none());
    assert!(result.get("warning").is_none());
    assert_eq!(role_strokes(&[node(&s, mark)]), vec![("Cut".to_string(), true)]);
}

#[test]
fn role_swatches_refuses_swatches_that_cannot_carry_a_role() {
    let mut s = session("cmyk");
    let ramp = json!({"type": "linear", "stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]});
    s.execute("swatch.new", &json!({"name": "Ramp", "gradient": ramp})).unwrap();
    s.execute("swatch.new", &json!({"name": "Plain", "color": "#336699"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"model": "cmyk", "c": 0, "m": 1, "y": 1, "k": 0}, "spot": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink Tint", "swatch": "Ink", "tint": 0.5})).unwrap();
    s.execute("swatch.new", &json!({"name": "Crease", "color": {"model": "cmyk", "c": 1, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    let before = undo_len(&s);
    for (swatch, says) in [
        ("Nope", "no swatch"),
        ("Ramp", "isn't a color swatch"),
        ("Plain", "process color"),
        ("Ink Tint", "tint swatch"),
        ("[None]", "can't carry a role"),
        ("[Registration]", "can't carry a role"),
        ("Crease", "already carries the Crease role"),
    ] {
        let e = err(&mut s, "addon.packaging.setRoleSwatch", json!({"role": "cut", "swatch": swatch}));
        assert!(e.contains(says), "{swatch}: {e}");
    }
    assert!(err(&mut s, "addon.packaging.setRoleSwatch", json!({"role": "none", "swatch": "Ink"})).contains("unknown role"));
    assert!(err(&mut s, "addon.packaging.setRoleSwatch", json!({"role": "cut"})).contains("swatch"));
    assert_eq!(undo_len(&s), before, "no refusal records an undo step");
}

#[test]
fn a_damaged_role_table_reads_as_the_defaults() {
    let mut s = session("cmyk");
    s.edit("damage", |d, _| {
        d.unknown.insert("packagingRoles".into(), json!({"cut": 5, "crease": "", "partialCut": null, "extra": "x"}));
        Ok(())
    })
    .unwrap();
    let r = s.execute("addon.packaging.roles", &json!({})).unwrap();
    let swatches: Vec<&str> = r["roles"].as_array().unwrap().iter().map(|r| r["swatch"].as_str().unwrap()).collect();
    assert_eq!(swatches, ["Cut", "Crease", "Partial Cut", "Perforation"]);
    s.edit("not an object", |d, _| {
        d.unknown.insert("packagingRoles".into(), json!("Cut"));
        Ok(())
    })
    .unwrap();
    let a = rect(&mut s, 20.0);
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    assert_eq!(counts(&mut s, json!({"ids": [a.0]})), [1, 0, 0, 0]);
    // One swatch named for two roles: the later role takes its own default.
    s.edit("duplicate", |d, _| {
        d.unknown.insert("packagingRoles".into(), json!({"cut": "Crease", "crease": "Crease", "partialCut": "Cut"}));
        Ok(())
    })
    .unwrap();
    let r = s.execute("addon.packaging.roles", &json!({})).unwrap();
    let swatches: Vec<&str> = r["roles"].as_array().unwrap().iter().map(|r| r["swatch"].as_str().unwrap()).collect();
    assert_eq!(swatches, ["Crease", "Crease 2", "Cut", "Perforation"]);
    let b = rect(&mut s, 100.0);
    set_role(&mut s, json!({"role": "crease", "ids": [b.0]}));
    assert_eq!(counts(&mut s, json!({"ids": [b.0]})), [0, 1, 0, 0], "the crease line is a crease line");
}

#[test]
fn native_save_and_open_keep_the_role_table_and_the_roles() {
    let mut s = session("cmyk");
    let a = rect(&mut s, 20.0);
    s.execute("swatch.new", &json!({"name": "Die", "color": {"model": "cmyk", "c": 0, "m": 0.8, "y": 0.2, "k": 0}, "spot": true})).unwrap();
    s.execute("addon.packaging.setRoleSwatch", &json!({"role": "cut", "swatch": "Die"})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap();
    s.execute("document.open", &json!({"name": "box.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.unknown.get("packagingRoles").unwrap()["cut"], json!("Die"));
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(counts(&mut s, json!({})), [1, 0, 0, 0]);
}

/// A document with one rectangle of each of Cut and Crease.
fn two_roles() -> Session {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 100.0));
    set_role(&mut s, json!({"role": "cut", "ids": [a.0]}));
    set_role(&mut s, json!({"role": "crease", "ids": [b.0]}));
    s
}

fn export(s: &mut Session, format: &str) -> String {
    String::from_utf8_lossy(&b64(&s.execute("document.export", &json!({"format": format})).unwrap())).into_owned()
}

#[test]
fn pdf_prints_each_role_on_its_swatch_s_separation_and_overprints_it() {
    let mut s = two_roles();
    let c = rect(&mut s, 180.0);
    set_role(&mut s, json!({"role": "partialCut", "ids": [c.0]}));
    let bytes = vectorcraft_pdf::export(
        &s.doc().unwrap().doc,
        &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() },
    )
    .unwrap();
    let pdf = String::from_utf8_lossy(&bytes);
    assert!(pdf.contains("/Separation/Cut"), "the Cut line prints on the Cut plate");
    assert!(pdf.contains("/Separation/Crease"));
    assert!(pdf.contains("/Separation/Partial#20Cut"), "a name with a space");
    assert!(pdf.contains("/OP true"), "the role strokes overprint");
    // Without overprint, nothing in the file overprints.
    let mut plain = session("cmyk");
    let (a, b) = (rect(&mut plain, 20.0), rect(&mut plain, 100.0));
    set_role(&mut plain, json!({"role": "cut", "ids": [a.0], "overprint": false}));
    set_role(&mut plain, json!({"role": "crease", "ids": [b.0], "overprint": false}));
    let bytes = vectorcraft_pdf::export(
        &plain.doc().unwrap().doc,
        &vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() },
    )
    .unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/OP true"));
    assert!(!export(&mut s, "pdf").is_empty());
}

#[test]
fn svg_dxf_and_hpgl_keep_the_default_role_swatches_apart() {
    let mut s = two_roles();
    let svg = export(&mut s, "svg");
    let strokes: BTreeSet<&str> = svg.split("stroke=\"").skip(1).filter_map(|t| t.split('"').next()).filter(|c| c.starts_with('#')).collect();
    let strokes = if strokes.is_empty() {
        svg.split("stroke:").skip(1).filter_map(|t| t.split([';', '"', '}']).next()).filter(|c| c.starts_with('#')).collect()
    } else {
        strokes
    };
    assert_eq!(strokes.len(), 2, "two stroke colors: {svg}");
    let dxf = export(&mut s, "dxf");
    let lines: Vec<&str> = dxf.lines().map(str::trim).collect();
    // The rectangles' white fills come out as true colors too.
    let colors: BTreeSet<&str> = lines.windows(2).filter(|w| w[0] == "420" && w[1] != "16777215").map(|w| w[1]).collect();
    assert_eq!(colors.len(), 2, "two stroke true colors: {colors:?}");
    let plot = s.execute("document.export", &json!({"format": "hpgl", "hpglVersion": "hpgl2"})).unwrap();
    let plot = String::from_utf8_lossy(&b64(&plot)).into_owned();
    assert!(plot.contains("SP1") && plot.contains("SP2"), "a pen per role swatch color: {plot}");
}

#[test]
fn compound_paths_carry_a_role() {
    let mut s = session("cmyk");
    let (a, b) = (rect(&mut s, 20.0), rect(&mut s, 30.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let c = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    assert!(matches!(node(&s, c).kind, NodeKind::Compound { .. }));
    let r = set_role(&mut s, json!({"role": "cut", "ids": [c.0]}));
    assert_eq!(r["ids"], json!([c.0]));
    assert_eq!(counts(&mut s, json!({"ids": [c.0]})), [1, 0, 0, 0]);
    // A member named by id gives its compound the role.
    let r = set_role(&mut s, json!({"role": "crease", "ids": [a.0, b.0]}));
    assert_eq!((r["ids"].clone(), r["changed"].as_u64()), (json!([c.0]), Some(1)));
    assert_eq!(counts(&mut s, json!({"ids": [c.0]})), [0, 1, 0, 0]);
    // A locked member named by id is skipped, and its compound keeps its role.
    s.edit("Test", |d, _| {
        if let Some(n) = d.node_mut(a) {
            n.locked = true;
        }
        Ok(())
    })
    .unwrap();
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "cut", "ids": [a.0]})).contains("neither locked nor hidden"));
    // The same with the locked path selected.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert!(err(&mut s, "addon.packaging.setRole", json!({"role": "cut"})).contains("neither locked nor hidden"));
    assert_eq!(counts(&mut s, json!({"ids": [c.0]})), [0, 1, 0, 0]);
    // Named twice, it is skipped once.
    let r = set_role(&mut s, json!({"role": "cut", "ids": [a.0, a.0, b.0]}));
    assert_eq!((r["ids"].clone(), r["skipped"].as_u64()), (json!([c.0]), Some(1)), "{r}");
}

/// A CMYK document with a graph of type `ty` that has two series over three categories.
fn graph(ty: &str) -> (Session, NodeId) {
    let mut s = session("cmyk");
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,1,6";
    let p = json!({"type": ty, "x": 100, "y": 50, "width": 300, "height": 200, "csv": csv});
    let id = id_of(&s.execute("graph.create", &p).unwrap());
    (s, id)
}

/// Changes the data of graph `id`, which draws it again.
fn redraw(s: &mut Session, id: NodeId) {
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,4,2\nQ2,1,4\nQ3,2,6"})).unwrap();
}

/// The objects directly in the group of series `index` of graph `id`: its marks, the legend swatch last.
fn marks(s: &Session, id: NodeId, index: u32) -> Vec<Node> {
    let n = node(s, id);
    let group = n.children().unwrap().iter().find(|c| c.extras().series_index == Some(index)).unwrap();
    group.children().unwrap().iter().map(|c| (**c).clone()).collect()
}

/// The axis lines and tick marks of graph `id`.
fn axis_lines(s: &Session, id: NodeId) -> Vec<Node> {
    let n = node(s, id);
    let axes = n.children().unwrap().iter().find(|c| c.name.as_deref() == Some("Axes")).unwrap();
    axes.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Path { .. })).map(|c| (**c).clone()).collect()
}

/// The swatch the top stroke of each of `nodes` is linked to (empty without one), and whether that stroke overprints.
fn role_strokes(nodes: &[Node]) -> Vec<(String, bool)> {
    let look = |n: &Node| match n.appearance.stroke() {
        Some(st) => match &st.paint {
            Paint::Solid { swatch: Some(name), .. } => (name.clone(), st.overprint),
            _ => (String::new(), st.overprint),
        },
        None => (String::new(), false),
    };
    nodes.iter().map(look).collect()
}

#[test]
fn a_graph_keeps_the_role_of_a_series_mark_when_it_is_drawn_again() {
    let (mut s, id) = graph("column");
    let mark = marks(&s, id, 0)[0].id;
    let before = undo_len(&s);
    assert_eq!(set_role(&mut s, json!({"role": "cut", "ids": [mark.0]}))["changed"], json!(1));
    set_role(&mut s, json!({"role": "cut", "ids": [mark.0]}));
    assert_eq!(undo_len(&s), before + 1, "one undo step, and none when nothing changes");
    redraw(&mut s, id);
    assert_eq!(role_strokes(&marks(&s, id, 0)), vec![("Cut".to_string(), true); 4], "three columns and the legend swatch");
    assert_eq!(role_strokes(&marks(&s, id, 1)), vec![(String::new(), false); 4], "the other series");

    // Taken away, it stays away, and the color stays.
    let mark = marks(&s, id, 0)[0].id;
    let color = node(&s, mark).appearance.stroke_paint().color().unwrap();
    set_role(&mut s, json!({"role": "none", "ids": [mark.0]}));
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    assert_eq!(role_strokes(&drawn), vec![(String::new(), false); 4]);
    assert_eq!(drawn.iter().map(|n| n.appearance.stroke_paint()).collect::<Vec<_>>(), vec![Paint::solid(color); 4]);
}

#[test]
fn a_role_a_series_mark_already_shows_sets_what_its_graph_keeps() {
    let (mut s, id) = graph("column");
    let ids: Vec<NodeId> = marks(&s, id, 0).iter().map(|n| n.id).collect();
    set_role(&mut s, json!({"role": "cut", "ids": [ids[0].0]}));
    // The second column shows Crease now, which the graph keeps for the series.
    set_role(&mut s, json!({"role": "crease", "ids": [ids[1].0], "overprint": false}));
    let before = undo_len(&s);
    assert_eq!(set_role(&mut s, json!({"role": "cut", "ids": [ids[0].0]}))["changed"], json!(0), "no object looks different");
    assert_eq!(undo_len(&s), before + 1, "the graph keeps another role");
    set_role(&mut s, json!({"role": "cut", "ids": [ids[0].0]}));
    assert_eq!(undo_len(&s), before + 1);
    redraw(&mut s, id);
    assert_eq!(role_strokes(&marks(&s, id, 0)), vec![("Cut".to_string(), true); 4]);

    // The whole series group, without overprint.
    let group = s.doc().unwrap().doc.parent_of(marks(&s, id, 1)[0].id).unwrap();
    let r = set_role(&mut s, json!({"role": "perforation", "ids": [group.0], "overprint": false}));
    assert_eq!(r["changed"], json!(4));
    redraw(&mut s, id);
    assert_eq!(role_strokes(&marks(&s, id, 1)), vec![("Perforation".to_string(), false); 4]);
}

#[test]
fn a_graph_keeps_the_role_of_an_axis_line_when_it_is_drawn_again() {
    let (mut s, id) = graph("column");
    let line = axis_lines(&s, id)[0].clone();
    let before = undo_len(&s);
    set_role(&mut s, json!({"role": "crease", "ids": [line.id.0]}));
    assert_eq!(undo_len(&s), before + 1);
    redraw(&mut s, id);
    let lines = axis_lines(&s, id);
    assert!(lines.len() > 3, "axes and tick marks: {}", lines.len());
    assert_eq!(role_strokes(&lines), vec![("Crease".to_string(), true); lines.len()]);
    assert_eq!(lines[0].appearance.stroke_width(), line.appearance.stroke_width(), "the weight stays");
    set_role(&mut s, json!({"role": "none", "ids": [lines[0].id.0]}));
    redraw(&mut s, id);
    let lines = axis_lines(&s, id);
    assert!(lines.len() > 3, "axes and tick marks: {}", lines.len());
    assert_eq!(role_strokes(&lines), vec![(String::new(), false); lines.len()]);
}

/// A hidden stroke that a role shows sets the stroke opacity its series or its kind of line keeps, also an opaque one after
/// another mark or line was made translucent.
#[test]
fn a_hidden_stroke_keeps_its_opacity_with_a_role() {
    for (own, other) in [(50, 100), (100, 50)] {
        for series in [true, false] {
            let (mut s, id) = graph("column");
            let parts = |s: &Session| if series { marks(s, id, 0) } else { axis_lines(s, id) };
            let ids: Vec<NodeId> = parts(&s).iter().map(|n| n.id).collect();
            s.execute("paint.setStroke", &json!({"ids": [ids[0].0], "color": "#ff0000", "opacity": own})).unwrap();
            let row = node(&s, ids[0]).appearance.items.iter().rposition(|it| !it.is_fill()).unwrap();
            s.execute("appearance.setItem", &json!({"ids": [ids[0].0], "index": row, "visible": false})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [ids[1].0], "color": "#00ff00", "opacity": other})).unwrap();
            set_role(&mut s, json!({"role": "cut", "ids": [ids[0].0]}));
            redraw(&mut s, id);
            let drawn = parts(&s);
            assert!(drawn.len() > 3, "{}", drawn.len());
            assert_eq!(role_strokes(&drawn), vec![("Cut".to_string(), true); drawn.len()], "{own} {series}");
            let opacities: Vec<f32> = drawn.iter().map(|n| n.appearance.stroke().unwrap().opacity).collect();
            assert_eq!(opacities, vec![own as f32 / 100.0; drawn.len()], "{own} {series}");
        }
    }
}

/// A role that first paints a series mark's stroke sets the series' stroke opacity to the mark's opacity on redraw.
#[test]
fn a_role_keeps_the_opacity_of_a_newly_painted_series_stroke() {
    let (mut s, id) = graph("column");
    let ids: Vec<NodeId> = marks(&s, id, 0).iter().map(|n| n.id).collect();
    let row = node(&s, ids[0]).appearance.items.iter().rposition(|it| !it.is_fill()).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [ids[0].0], "index": row, "opacity": 0})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [ids[1].0]}));
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    assert_eq!(drawn.len(), 4);
    assert_eq!(role_strokes(&drawn), vec![("Cut".to_string(), true); 4]);
    let opacities: Vec<_> = drawn.iter().map(|n| n.appearance.stroke().unwrap().opacity).collect();
    assert_eq!(opacities, vec![1.0; 4]);
}

#[test]
fn removing_a_role_from_a_stale_mark_or_line_clears_the_kept_role() {
    for lines in [false, true] {
        let (mut s, id) = graph("column");
        let targets = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        set_role(&mut s, json!({"role": "cut", "ids": [targets[0].id.0]}));
        let color = targets[1].appearance.stroke_paint();
        set_role(&mut s, json!({"role": "none", "ids": [targets[1].id.0]}));
        redraw(&mut s, id);
        let drawn = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        assert_eq!(drawn.len(), targets.len());
        assert_eq!(role_strokes(&drawn), vec![(String::new(), false); targets.len()]);
        assert!(drawn.iter().all(|n| n.appearance.stroke_paint() == color));
    }
}

#[test]
fn a_role_on_filled_line_bands_reports_the_targets_that_lose_it() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let mark = marks(&s, id, 0)[0].id;
    let result = set_role(&mut s, json!({"role": "cut", "ids": [mark.0]}));
    assert_eq!(result["notKept"], json!([mark.0]));
    assert_eq!(result["changed"], json!(1));
    assert!(result["warning"].as_str().is_some_and(|warning| warning.contains("Filled Lines")));
    assert_eq!(role_strokes(&[node(&s, mark)]), vec![("Cut".to_string(), true)]);
    redraw(&mut s, id);
    assert!(role_strokes(&marks(&s, id, 0)).iter().all(|(name, _)| name.is_empty()));
}

/// A graph stores no stroke for a Filled Lines band, so it keeps no part of a role given to one.
#[test]
fn a_role_on_filled_line_bands_leaves_the_series_stroke_as_it_is() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let band = marks(&s, id, 0)[0].id;
    let kept = |s: &Session| {
        let paints = node(s, id).extras().graph.as_ref().unwrap().series_paints.clone();
        paints.first().map(|p| (p.stroke.clone(), p.stroke_overprint)).unwrap_or_default()
    };
    set_role(&mut s, json!({"role": "cut", "ids": [band.0]}));
    assert_eq!(kept(&s), (None, false));
    // An overprint set on the outline stays through a role that does not overprint.
    s.execute("object.setOverprint", &json!({"ids": [band.0], "stroke": true})).unwrap();
    assert_eq!(kept(&s), (None, true));
    set_role(&mut s, json!({"role": "crease", "ids": [band.0], "overprint": false}));
    assert_eq!(kept(&s), (None, true));
}

/// A role given to a marker or to the legend swatch beside a Filled Lines band is there when the graph is drawn again, the
/// band keeps its fill, and the series' line takes the stroke when Filled Lines is turned off.
#[test]
fn a_role_on_a_marker_or_swatch_beside_a_filled_line_band_is_kept() {
    let cut = || ("Cut".to_string(), true);
    // The series' second mark is a marker, and its last one is the legend swatch.
    for at in [1, 4] {
        let (mut s, id) = graph("line");
        s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
        let was = marks(&s, id, 0);
        assert_eq!(was.len(), 5, "a band, three markers and the legend swatch");
        let looks = |s: &Session| marks(s, id, 0).iter().map(|n| n.appearance.clone()).collect::<Vec<_>>();
        let before = undo_len(&s);
        let kept = |s: &Session| node(s, id).extras().graph.as_ref().unwrap().series_paints.clone();
        let kept_before = kept(&s);
        let result = set_role(&mut s, json!({"role": "cut", "ids": [was[at].id.0]}));
        assert!(result.get("notKept").is_none(), "mark {at}: {result}");
        assert_eq!(result["storedChanged"], true);
        assert_eq!(set_role(&mut s, json!({"role": "cut", "ids": [was[at].id.0]}))["storedChanged"], false);
        assert_eq!(undo_len(&s), before + 1, "one undo step, and none when nothing changes");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(kept(&s), kept_before, "the undo takes back what the graph keeps");
        s.execute("edit.redo", &json!({})).unwrap();
        redraw(&mut s, id);
        let drawn = marks(&s, id, 0);
        let strokes = role_strokes(&drawn);
        assert_eq!(strokes[1..], vec![cut(); 4], "mark {at}");
        assert_eq!(strokes[0], (String::new(), false), "the band keeps its knockout outline");
        assert_eq!(drawn[0].appearance.fill_paint(), was[0].appearance.fill_paint(), "the band keeps its fill");
        assert_eq!(role_strokes(&marks(&s, id, 1)), vec![(String::new(), false); 5], "the other series");

        s.execute("graph.setType", &json!({"id": id.0, "filledLines": false})).unwrap();
        assert_eq!(role_strokes(&marks(&s, id, 0)), vec![cut(); 5], "the line and its marks, mark {at}");
        s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
        assert_eq!(looks(&s), drawn.iter().map(|n| n.appearance.clone()).collect::<Vec<_>>(), "filled again");
    }
}

#[test]
fn an_overprinting_band_keeps_its_outline_when_a_marker_gets_a_knockout_role() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let was = marks(&s, id, 0);
    s.execute("object.setOverprint", &json!({"ids": [was[0].id.0], "stroke": true})).unwrap();
    set_role(&mut s, json!({"role": "crease", "ids": [was[1].id.0], "overprint": false}));
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    let strokes = role_strokes(&drawn);
    assert_eq!(strokes[0], (String::new(), true), "the band keeps overprinting");
    assert_eq!(strokes[1..], vec![("Crease".to_string(), false); 4]);

    s.execute("object.setOverprint", &json!({"ids": [drawn[0].id.0], "stroke": false})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [drawn[1].id.0], "stroke": true})).unwrap();
    s.execute("graph.setData", &json!({"id": id.0, "rows": [[3, 2], [5, 4], [1, 6]]})).unwrap();
    let strokes = role_strokes(&marks(&s, id, 0));
    assert_eq!(strokes[0], (String::new(), false), "the explicit band edit clears its saved overprint");
    assert_eq!(strokes[1..], vec![("Crease".to_string(), true); 4], "the explicit marker edit overprints its series' markers and swatch");
}

#[test]
fn overprint_on_a_band_leaves_its_markers_and_swatch_knocking_out() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let parts = marks(&s, id, 0);
    assert_eq!(role_strokes(&parts)[0], (String::new(), false), "the band starts with a knockout outline");
    set_role(&mut s, json!({"role": "crease", "ids": [parts[1].id.0], "overprint": false}));
    let spec = node(&s, id).extras().graph.clone().unwrap();
    assert_eq!(spec.series_paints[0].band_overprint, None);
    s.execute("object.setOverprint", &json!({"ids": [parts[0].id.0], "stroke": true})).unwrap();
    redraw(&mut s, id);

    let strokes = role_strokes(&marks(&s, id, 0));
    assert_eq!(strokes[0], (String::new(), true), "the band overprints");
    assert_eq!(strokes[1..], vec![("Crease".to_string(), false); 4], "the markers and swatch keep their knockout strokes");
}

#[test]
fn a_thin_line_recolor_keeps_the_band_outline_overprint() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let parts = marks(&s, id, 0);
    let cyan = json!({"model": "cmyk", "c": 1, "m": 0, "y": 0, "k": 0});
    s.execute("paint.setStroke", &json!({"ids": [parts[1].id.0], "color": cyan})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [parts[0].id.0], "stroke": true})).unwrap();

    s.execute("graph.setType", &json!({"id": id.0, "filledLines": false})).unwrap();
    let line = marks(&s, id, 0)[0].id;
    let magenta = json!({"model": "cmyk", "c": 0, "m": 1, "y": 0, "k": 0});
    s.execute("paint.setStroke", &json!({"ids": [line.0], "color": magenta})).unwrap();
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();

    let parts = marks(&s, id, 0);
    let overprints: Vec<bool> = parts.iter().map(|part| part.appearance.stroke().unwrap().overprint).collect();
    assert_eq!(overprints, [true, false, false, false, false], "the band, three markers and the legend swatch");
    assert_eq!(parts[0].appearance.fill_paint(), Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
}

#[test]
fn overprint_black_on_a_band_leaves_colored_markers_and_swatch_knocking_out() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let parts = marks(&s, id, 0);
    let marker = parts[1].id;
    let color = json!({"model": "cmyk", "c": 1, "m": 0, "y": 0, "k": 0});
    s.execute("paint.setStroke", &json!({"ids": [marker.0], "color": color})).unwrap();
    let marker_stroke = node(&s, marker).appearance.stroke().unwrap().clone();
    assert!(!marker_stroke.overprint);
    let band_overprint = |s: &Session| node(s, id).extras().graph.as_ref().unwrap().series_paints[0].band_overprint;
    assert_eq!(band_overprint(&s), None);

    s.execute("edit.colors.overprintBlack", &json!({"ids": [parts[0].id.0], "stroke": true})).unwrap();
    assert_eq!(band_overprint(&s), Some(true));
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    assert_eq!(drawn.len(), 5, "a band, three markers and the legend swatch");
    assert!(drawn[0].appearance.stroke().unwrap().overprint);
    for part in &drawn[1..] {
        let stroke = part.appearance.stroke().unwrap();
        assert_eq!(stroke.paint, marker_stroke.paint);
        assert!(!stroke.overprint);
    }

    s.execute("edit.colors.overprintBlack", &json!({"ids": [drawn[0].id.0], "stroke": true, "remove": true})).unwrap();
    redraw(&mut s, id);
    let overprints: Vec<bool> = marks(&s, id, 0).iter().map(|part| part.appearance.stroke().unwrap().overprint).collect();
    assert_eq!(overprints, [false; 5]);
}

/// What a role or stroke command says about the marks of a Filled Lines graph with drop shadows is what drawing it again
/// does: `notKept` lists the bands and the shadows, and the other parts have the role.
#[test]
fn not_kept_lists_the_parts_that_have_no_role_when_the_graph_is_drawn_again() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true, "dropShadow": true})).unwrap();
    let graph = node(&s, id);
    let shadows = graph.children().unwrap().iter().find(|n| n.name.as_deref() == Some("Drop Shadow")).unwrap();
    let tags: Vec<Option<bool>> = shadows.children().unwrap().iter().map(|n| n.extras().filled_line).collect();
    assert_eq!(tags, [None, None], "the shadows of the two bands");
    let paths = |s: &Session| {
        let mut out: Vec<Node> = vec![];
        node(s, id).walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                out.push(n.clone());
            }
        });
        out
    };
    let was: Vec<u64> = paths(&s).iter().map(|n| n.id.0).collect();
    let result = set_role(&mut s, json!({"role": "cut", "ids": [id.0]}));
    redraw(&mut s, id);
    let drawn = role_strokes(&paths(&s));
    assert_eq!(drawn.len(), was.len(), "the new data draws as many parts");
    let lost: Vec<u64> = was.iter().zip(&drawn).filter(|(_, (name, _))| name.is_empty()).map(|(id, _)| *id).collect();
    assert_eq!(lost.len(), 4, "two bands and their shadows");
    assert_eq!(result["notKept"], json!(lost));
}

/// Taking the stroke off a marker beside a Filled Lines band takes the kept stroke away and leaves the band its fill.
#[test]
fn a_stroke_taken_off_a_marker_beside_a_filled_line_band_stays_off() {
    let (mut s, id) = graph("line");
    let line = marks(&s, id, 0)[0].id;
    s.execute("paint.setStroke", &json!({"ids": [line.0], "color": "#3366cc"})).unwrap();
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let was = marks(&s, id, 0);
    assert!(!was[1].appearance.stroke_paint().is_none(), "the markers have the line's stroke");
    s.execute("paint.setStroke", &json!({"ids": [was[1].id.0], "none": true})).unwrap();
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    assert_eq!(drawn.len(), 5);
    assert!(drawn[1..].iter().all(|n| n.appearance.stroke_paint().is_none()));
    assert_eq!(drawn[0].appearance.fill_paint(), was[0].appearance.fill_paint(), "the band keeps the line's color");
}

#[test]
fn the_art_of_a_graph_design_takes_no_role() {
    let (mut s, id) = graph("column");
    let (a, b) = (rect(&mut s, 440.0), rect(&mut s, 500.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("graph.design", &json!({"new": "Squares"})).unwrap();
    s.execute("graph.column", &json!({"id": id.0, "seriesIndexes": [0], "design": "Squares"})).unwrap();
    let copy = marks(&s, id, 0)[0].clone();
    assert!(matches!(copy.kind, NodeKind::Group { .. }), "a copy of the design");
    let before = undo_len(&s);
    let refused = err(&mut s, "addon.packaging.setRole", json!({"role": "cut", "ids": [copy.id.0]}));
    assert!(refused.contains("drawn again from the design"), "{refused}");
    assert_eq!(undo_len(&s), before);
    assert!(s.doc().unwrap().doc.swatch("Cut").is_none(), "no swatch is made for art that takes no role");
    // With a column of the other series, that column takes the role and the art is skipped.
    let column = marks(&s, id, 1)[0].id;
    let r = set_role(&mut s, json!({"role": "cut", "ids": [copy.id.0, column.0]}));
    assert_eq!((r["ids"].clone(), r["changed"].clone()), (json!([column.0]), json!(1)), "{r}");
    assert!(r["skipped"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(node(&s, copy.id), copy);
}

/// A role on an axis line shows on every line of its kind after another line was given a weight of 0; a weight above 0 that
/// the kind keeps stays.
#[test]
fn an_axis_line_role_replaces_a_kept_weight_of_0_only() {
    for (stored, zero_target) in [(0.0, false), (3.0, false), (3.0, true)] {
        let (mut s, id) = graph("column");
        let lines = axis_lines(&s, id);
        assert!(lines.len() > 3, "axes and tick marks: {}", lines.len());
        let weight = lines[1].appearance.stroke_width();
        assert!(weight > 0.0);
        assert_ne!(weight, stored);
        if zero_target {
            s.execute("stroke.set", &json!({"ids": [lines[1].id.0], "weight": 0})).unwrap();
        }
        s.execute("stroke.set", &json!({"ids": [lines[0].id.0], "weight": stored})).unwrap();
        let before = undo_len(&s);
        let role = json!({"role": "crease", "ids": [lines[1].id.0]});
        set_role(&mut s, role.clone());
        assert_eq!(undo_len(&s), before + 1);
        set_role(&mut s, role);
        assert_eq!(undo_len(&s), before + 1);
        redraw(&mut s, id);
        let drawn = axis_lines(&s, id);
        assert!(drawn.len() > 3);
        assert_eq!(role_strokes(&drawn), vec![("Crease".to_string(), true); drawn.len()]);
        let weights: Vec<_> = drawn.iter().map(|n| n.appearance.stroke_width()).collect();
        assert_eq!(weights, vec![if stored == 0.0 { weight } else { stored }; drawn.len()]);
    }
}

/// A role on a zero-weight axis line preserves the default weight for all axis lines on redraw.
#[test]
fn an_axis_line_role_preserves_the_default_weight() {
    let (mut s, id) = graph("column");
    let lines = axis_lines(&s, id);
    let weight = lines[1].appearance.stroke_width();
    s.execute("stroke.set", &json!({"ids": [lines[0].id.0], "weight": 0})).unwrap();
    s.execute("stroke.set", &json!({"ids": [lines[1].id.0], "weight": weight})).unwrap();
    set_role(&mut s, json!({"role": "crease", "ids": [lines[0].id.0]}));
    redraw(&mut s, id);
    let drawn = axis_lines(&s, id);
    assert!(drawn.len() > 3);
    let weights: Vec<_> = drawn.iter().map(|n| n.appearance.stroke_width()).collect();
    assert_eq!(weights, vec![weight; drawn.len()]);
}

/// A role on multiple axis lines uses the frontmost line's weight when their kind keeps a weight of 0.
#[test]
fn an_axis_line_role_keeps_the_frontmost_weight_when_replacing_zero() {
    let (mut s, id) = graph("column");
    let lines = axis_lines(&s, id);
    let back = lines[0].id;
    let front = lines.last().unwrap().id;
    s.execute("stroke.set", &json!({"ids": [front.0], "weight": 0.25})).unwrap();
    let weight = node(&s, front).appearance.stroke_width();
    assert!(weight > 0.0);
    assert_ne!(weight, 1.0);
    s.execute("stroke.set", &json!({"ids": [back.0], "weight": 0})).unwrap();
    set_role(&mut s, json!({"role": "crease", "ids": [back.0, front.0]}));
    redraw(&mut s, id);
    let drawn = axis_lines(&s, id);
    assert!(drawn.len() > 3);
    let weights: Vec<_> = drawn.iter().map(|n| n.appearance.stroke_width()).collect();
    assert_eq!(weights, vec![weight; drawn.len()]);
}

#[test]
fn removing_a_kept_role_preserves_a_stale_marks_spot_stroke() {
    let (mut s, id) = graph("column");
    let targets = marks(&s, id, 0);
    let stale = targets[1].id;
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#123456", "spot": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [stale.0], "swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [stale.0], "stroke": true})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [targets[0].id.0]}));
    let appearance = node(&s, stale).appearance;
    set_role(&mut s, json!({"role": "none", "ids": [stale.0]}));
    assert_eq!(node(&s, stale).appearance, appearance);
    redraw(&mut s, id);
    assert!(role_strokes(&marks(&s, id, 0)).iter().all(|(name, _)| name != "Cut"));
}

#[test]
fn removing_a_role_keeps_a_shown_roles_color_ahead_of_stale_strokes() {
    for lines in [false, true] {
        let (mut s, id) = graph("column");
        let targets = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        set_role(&mut s, json!({"role": "cut", "ids": [targets[0].id.0]}));
        let color = node(&s, targets[0].id).appearance.stroke_paint().color().unwrap();
        let ids: Vec<u64> = targets.iter().map(|n| n.id.0).collect();
        set_role(&mut s, json!({"role": "none", "ids": ids}));
        redraw(&mut s, id);
        let drawn = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        assert_eq!(drawn.len(), targets.len());
        assert!(drawn.iter().all(|n| n.appearance.stroke_paint() == Paint::solid(color)));
        assert_eq!(role_strokes(&drawn), vec![(String::new(), false); targets.len()]);
    }
}

#[test]
fn removing_shown_and_stale_axis_roles_preserves_a_painted_zero_weight() {
    let (mut s, id) = graph("column");
    let targets = axis_lines(&s, id);
    let shown = targets[0].id;
    let stale = targets[1].id;
    s.execute("paint.setStroke", &json!({"ids": [stale.0], "none": true})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [shown.0]}));
    assert!(node(&s, shown).appearance.stroke_width() > 0.0);
    s.execute("stroke.set", &json!({"ids": [stale.0], "weight": 0})).unwrap();
    assert!(node(&s, stale).appearance.stroke_paint().is_none());
    set_role(&mut s, json!({"role": "none", "ids": [shown.0, stale.0]}));
    redraw(&mut s, id);
    let drawn = axis_lines(&s, id);
    assert_eq!(drawn.len(), targets.len());
    assert!(drawn.iter().all(|n| n.appearance.stroke_width() == 0.0));
}

#[test]
fn removing_a_stored_role_reports_storage_without_counting_unchanged_targets() {
    for lines in [false, true] {
        let (mut s, id) = graph("column");
        let targets = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        set_role(&mut s, json!({"role": "cut", "ids": [targets[0].id.0]}));
        let stale = targets[1].id;
        let appearance = node(&s, stale).appearance;
        let before = undo_len(&s);
        let result = set_role(&mut s, json!({"role": "none", "ids": [stale.0]}));
        assert_eq!(result["changed"], 0);
        assert_eq!(result["storedChanged"], true);
        assert_eq!(node(&s, stale).appearance, appearance);
        assert_eq!(undo_len(&s), before + 1);
        let result = set_role(&mut s, json!({"role": "none", "ids": [stale.0]}));
        assert_eq!(result["storedChanged"], false);
        assert_eq!(undo_len(&s), before + 1);
    }
}

#[test]
fn removing_two_stale_axis_roles_preserves_a_painted_zero_weight() {
    let (mut s, id) = graph("column");
    let targets = axis_lines(&s, id);
    let back = targets[0].id;
    let front = targets.last().unwrap().id;
    s.execute("paint.setStroke", &json!({"ids": [back.0], "none": true})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [targets[1].id.0]}));
    s.execute("stroke.set", &json!({"ids": [back.0], "weight": 0})).unwrap();
    assert!(node(&s, back).appearance.stroke_paint().is_none());
    assert!(node(&s, front).appearance.stroke_width() > 0.0);
    let paint = node(&s, front).appearance.stroke_paint();
    set_role(&mut s, json!({"role": "none", "ids": [front.0, back.0]}));
    redraw(&mut s, id);
    let drawn = axis_lines(&s, id);
    assert!(drawn.len() > 3);
    assert!(drawn.iter().all(|n| n.appearance.stroke_paint() == paint));
    assert!(drawn.iter().all(|n| n.appearance.stroke_width() == 0.0));
}

#[test]
fn removing_roles_reports_no_storage_change_when_the_final_stroke_matches() {
    for lines in [false, true] {
        let (mut s, id) = graph("column");
        let targets = if lines { axis_lines(&s, id) } else { marks(&s, id, 0) };
        let back = targets[0].id;
        let front = targets.last().unwrap().id;
        set_role(&mut s, json!({"role": "cut", "ids": [back.0]}));
        set_role(&mut s, json!({"role": "crease", "ids": [front.0]}));
        let color = node(&s, front).appearance.stroke_paint().color().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [targets[1].id.0], "color": color})).unwrap();
        s.execute("object.setOverprint", &json!({"ids": [targets[1].id.0], "stroke": false})).unwrap();
        let stored = node(&s, id).extras().graph.as_ref().unwrap().clone();
        let result = set_role(&mut s, json!({"role": "none", "ids": [front.0, back.0]}));
        assert_eq!(result["changed"], 2);
        assert_eq!(result["storedChanged"], false);
        let now = node(&s, id).extras().graph.as_ref().unwrap().clone();
        assert_eq!(now.series_paints, stored.series_paints);
        assert_eq!(now.label_styles, stored.label_styles);
    }
}

/// `notKept` lists the bands a graph draws from its data: one for each run of values a blank cell splits a line into, and
/// one for a scatter or radar series.
#[test]
fn each_band_of_a_filled_lines_series_is_told_from_its_markers() {
    for (ty, csv, bands, parts) in
        [("line", ",a\nQ1,1\nQ2,2\nQ3,\nQ4,3\nQ5,4", 2, 7), ("radar", ",a\nQ1,1\nQ2,2\nQ3,3", 1, 5), ("scatter", "y,x\n1,1\n2,2\n3,3", 1, 5)]
    {
        let mut s = session("cmyk");
        let p = json!({"type": ty, "x": 100, "y": 50, "width": 300, "height": 200, "csv": csv});
        let id = id_of(&s.execute("graph.create", &p).unwrap());
        s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
        let ids: Vec<u64> = marks(&s, id, 0).iter().map(|n| n.id.0).collect();
        assert_eq!(ids.len(), parts, "{ty}");
        let result = set_role(&mut s, json!({"role": "cut", "ids": ids}));
        assert_eq!(result["notKept"], json!(ids[..bands]), "{ty}");
        s.execute("graph.setData", &json!({"id": id.0, "csv": csv})).unwrap();
        let without: Vec<bool> = role_strokes(&marks(&s, id, 0)).iter().map(|(name, _)| name.is_empty()).collect();
        let want: Vec<bool> = (0..parts).map(|at| at < bands).collect();
        assert_eq!(without, want, "{ty}");
    }
}

#[test]
fn a_square_filled_line_band_does_not_keep_a_role() {
    for tagged in [true, false] {
        let mut s = session("cmyk");
        let p = json!({"type": "line", "x": 100, "y": 50, "width": 300, "height": 200, "csv": ",a\nQ1,2\nQ2,2"});
        let id = id_of(&s.execute("graph.create", &p).unwrap());
        let thin = marks(&s, id, 0);
        let tags: Vec<Option<bool>> = thin.iter().map(|n| n.extras().filled_line).collect();
        assert_eq!(tags, [None; 4], "a line, two markers and the legend swatch");
        let length = thin[0].geometric_bounds().unwrap().width();
        assert!((0.01..=1000.0).contains(&length));
        s.execute("graph.setType", &json!({"id": id.0, "filledLines": true, "lineWidth": length})).unwrap();
        let parts = marks(&s, id, 0);
        let bounds = parts[0].geometric_bounds().unwrap();
        assert!((bounds.width() - bounds.height()).abs() < 1e-6);
        if !tagged {
            s.edit("Clear Filled Lines tags", |d, _| {
                for n in &parts {
                    d.node_mut(n.id).unwrap().extras_mut().filled_line = None;
                }
                Ok(())
            })
            .unwrap();
        }
        let result = set_role(&mut s, json!({"role": "cut", "ids": [parts[0].id.0, parts[1].id.0]}));
        assert_eq!(result["notKept"], json!([parts[0].id.0]));
        assert!(result["warning"].is_string());
        s.execute("graph.setData", &json!({"id": id.0, "csv": ",a\nQ1,3\nQ2,3"})).unwrap();
        let drawn = role_strokes(&marks(&s, id, 0));
        assert!(drawn[0].0.is_empty());
        assert_eq!(drawn[1..], vec![("Cut".to_string(), true); 3]);
    }
}

#[test]
fn a_scatter_band_still_loses_its_role_after_the_thin_line_before_it_is_deleted() {
    let mut s = session("cmyk");
    let csv = ",y,x\nA,1,1\nB,1,1\nGap,,\nC,2,2\nD,3,3";
    let p = json!({"type": "scatter", "x": 100, "y": 50, "width": 300, "height": 200, "csv": csv});
    let id = id_of(&s.execute("graph.create", &p).unwrap());
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let was = marks(&s, id, 0);
    assert_eq!(was.len(), 7, "a thin line, a band, four markers and a swatch");
    let (thin, band, marker) = (was[0].id, was[1].id, was[2].id);
    s.execute("edit.clear", &json!({"ids": [thin.0]})).unwrap();
    assert_eq!(marks(&s, id, 0)[0].id, band);
    let result = set_role(&mut s, json!({"role": "cut", "ids": [band.0, marker.0]}));
    assert_eq!(result["notKept"], json!([band.0]));
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",y,x\nA,1,1\nB,1,1\nGap,,\nC,2,2\nD,4,4"})).unwrap();
    let strokes = role_strokes(&marks(&s, id, 0));
    assert_eq!(strokes[1], (String::new(), false), "the band");
    assert_eq!(strokes[2..], vec![("Cut".to_string(), true); 5]);
}

fn set_angle(s: &mut Session, p: Value) -> Value {
    s.execute("addon.packaging.setFoldAngle", &p).unwrap()
}

/// The fold angle in the data of each of `nodes`, as text.
fn angles(nodes: &[Node]) -> Vec<Option<String>> {
    let own = |n: &Node| n.extras().attrs.as_deref()?.data.iter().find(|(key, _)| key == "vc-fold-angle").map(|(_, angle)| angle.clone());
    nodes.iter().map(own).collect()
}

/// A graph of type `ty` whose marks and lines are all creases.
fn creased(ty: &str) -> (Session, NodeId) {
    let (mut s, id) = graph(ty);
    set_role(&mut s, json!({"role": "crease", "ids": [id.0]}));
    (s, id)
}

/// The fold angle set on one mark is its series' and the one set on an axis line is that of every axis line and tick mark
/// when the graph is drawn again, and so is taking them away.
#[test]
fn a_graph_keeps_the_fold_angle_of_a_mark_and_of_an_axis_line() {
    let (mut s, id) = creased("column");
    let (bar, line) = (marks(&s, id, 0)[0].id, axis_lines(&s, id)[0].id);
    let before = undo_len(&s);
    let result = set_angle(&mut s, json!({"angle": 45, "ids": [bar.0]}));
    assert_eq!(result, json!({"ids": [bar.0], "changed": 1, "storedChanged": true, "skipped": 0}));
    let result = set_angle(&mut s, json!({"angle": 45, "ids": [bar.0]}));
    assert_eq!(result, json!({"ids": [bar.0], "changed": 0, "storedChanged": false, "skipped": 0}));
    assert_eq!(undo_len(&s), before + 1, "one undo step, and none when nothing changes");
    set_angle(&mut s, json!({"angle": -30, "ids": [line.0]}));
    redraw(&mut s, id);
    assert_eq!(angles(&marks(&s, id, 0)), vec![Some("45".to_string()); 4], "three columns and the legend swatch");
    assert_eq!(angles(&marks(&s, id, 1)), vec![None; 4], "the other series");
    let lines = angles(&axis_lines(&s, id));
    assert!(lines.len() > 1);
    assert_eq!(lines, vec![Some("-30".to_string()); lines.len()]);
    let bar = marks(&s, id, 0)[0].id;
    let read = s.execute("addon.packaging.roles", &json!({"ids": [bar.0]})).unwrap();
    assert_eq!((&read["foldAngle"], &read["ownAngles"]), (&json!(45.0), &json!(1)));

    let line = axis_lines(&s, id)[0].id;
    set_angle(&mut s, json!({"reset": true, "ids": [bar.0, line.0]}));
    redraw(&mut s, id);
    assert_eq!(angles(&marks(&s, id, 0)), vec![None; 4]);
    assert_eq!(angles(&axis_lines(&s, id)), vec![None; lines.len()]);
}

#[test]
fn renaming_the_axes_group_keeps_fold_angles_editable() {
    for tagged in [true, false] {
        let (mut s, id) = creased("column");
        let line = axis_lines(&s, id)[0].id;
        let axes = s.doc().unwrap().doc.parent_of(line).unwrap();
        if !tagged {
            s.edit("Clear axes tag", |d, _| {
                d.node_mut(axes).unwrap().extras_mut().graph_axes = false;
                Ok(())
            })
            .unwrap();
        }
        s.execute("object.setProps", &json!({"ids": [axes.0], "name": "Plot axes"})).unwrap();
        let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap();
        s.execute("document.open", &json!({"name": "plot.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
        assert_eq!(node(&s, axes).name.as_deref(), Some("Plot axes"));
        let result = set_angle(&mut s, json!({"angle": -30, "ids": [line.0]}));
        assert_eq!(result, json!({"ids": [line.0], "changed": 1, "storedChanged": true, "skipped": 0}));
        assert_eq!(angles(&[node(&s, line)]), [Some("-30".to_string())]);
        redraw(&mut s, id);
        let lines = angles(&axis_lines(&s, id));
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|angle| angle.as_deref() == Some("-30")));
    }
}

/// A whole series takes the angle through its group. A mark drawn before the angle was set has none of its own, and a
/// reset of that mark still takes the angle its graph keeps away, as one undo step.
#[test]
fn a_reset_of_a_stale_mark_takes_the_kept_fold_angle_away() {
    let (mut s, id) = creased("column");
    let series = s.doc().unwrap().doc.parent_of(marks(&s, id, 0)[0].id).unwrap();
    let result = set_angle(&mut s, json!({"angle": 45, "ids": [series.0]}));
    assert_eq!((&result["changed"], &result["storedChanged"]), (&json!(4), &json!(true)));
    redraw(&mut s, id);
    assert_eq!(angles(&marks(&s, id, 0)), vec![Some("45".to_string()); 4]);

    let other: Vec<NodeId> = marks(&s, id, 1).iter().map(|n| n.id).collect();
    set_angle(&mut s, json!({"angle": 60, "ids": [other[0].0]}));
    let (before, kept) = (undo_len(&s), node(&s, id).extras().graph.clone());
    let result = set_angle(&mut s, json!({"reset": true, "ids": [other[1].0]}));
    assert_eq!((&result["changed"], &result["storedChanged"]), (&json!(0), &json!(true)));
    assert_eq!(undo_len(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).extras().graph, kept, "the undo gives the graph its angle back");
    s.execute("edit.redo", &json!({})).unwrap();
    redraw(&mut s, id);
    assert_eq!(angles(&marks(&s, id, 1)), vec![None; 4]);
}

/// The rings of a radar graph keep a fold angle of their own, apart from its spokes.
#[test]
fn radar_rings_and_spokes_keep_their_own_fold_angles() {
    let (mut s, id) = creased("radar");
    let split = |s: &Session| {
        let is_ring = |n: &Node| matches!(&n.kind, NodeKind::Path { path, .. } if path.is_closed());
        axis_lines(s, id).into_iter().partition::<Vec<Node>, _>(is_ring)
    };
    let (rings, spokes) = split(&s);
    assert!(rings.len() > 1 && spokes.len() == 3);
    set_angle(&mut s, json!({"angle": 20, "ids": [rings[0].id.0]}));
    set_angle(&mut s, json!({"angle": 70, "ids": [spokes[0].id.0]}));
    redraw(&mut s, id);
    let (drawn_rings, drawn_spokes) = split(&s);
    assert_eq!(angles(&drawn_rings), vec![Some("20".to_string()); rings.len()]);
    assert_eq!(angles(&drawn_spokes), vec![Some("70".to_string()); 3]);
}

/// Set Fold Angle leaves out the drop shadows of a graph, which are drawn again without an angle: the lines it says it
/// changed are the ones that have the angle afterward.
#[test]
fn a_fold_angle_skips_the_drop_shadows_of_a_graph() {
    let (mut s, id) = graph("column");
    s.execute("graph.setType", &json!({"id": id.0, "dropShadow": true})).unwrap();
    set_role(&mut s, json!({"role": "crease", "ids": [id.0]}));
    let shadows = |s: &Session| -> Vec<Node> {
        let n = node(s, id);
        let groups = n.children().unwrap().iter().filter(|c| c.name.as_deref() == Some("Drop Shadow"));
        groups.flat_map(|g| g.children().unwrap().iter().map(|c| (**c).clone())).collect()
    };
    let shadow = shadows(&s)[0].id;
    let refused = err(&mut s, "addon.packaging.setFoldAngle", json!({"angle": 45, "ids": [shadow.0]}));
    assert!(refused.contains("select a crease"), "{refused}");
    let lines = 8 + axis_lines(&s, id).len();
    let read = s.execute("addon.packaging.roles", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(read["foldLines"], json!(lines), "two series of three columns and a swatch, and the axis lines");
    let result = set_angle(&mut s, json!({"angle": 45, "ids": [id.0]}));
    assert_eq!(result["ids"].as_array().unwrap().len(), lines);
    let shadow_count = shadows(&s).len();
    assert_eq!(shadow_count, 6);
    assert!(result["skipped"].as_u64().unwrap() >= shadow_count as u64);
    redraw(&mut s, id);
    assert_eq!(angles(&shadows(&s)), vec![None; 6]);
    let mut drawn = [marks(&s, id, 0), marks(&s, id, 1), axis_lines(&s, id)].concat();
    assert_eq!(drawn.len(), lines);
    drawn.retain(|n| angles(std::slice::from_ref(n)) != [Some("45".to_string())]);
    assert!(drawn.is_empty(), "every line it counted has the angle");
}

/// A drop shadow that has a fold angle in a file, which the fold uses, can be given no other one, and a reset takes it away.
#[test]
fn a_reset_takes_the_fold_angle_of_a_drop_shadow_away() {
    let (mut s, id) = graph("column");
    s.execute("graph.setType", &json!({"id": id.0, "dropShadow": true})).unwrap();
    let n = node(&s, id);
    let shadow = n.children().unwrap().iter().find(|c| c.name.as_deref() == Some("Drop Shadow")).unwrap().children().unwrap()[0].id;
    set_role(&mut s, json!({"role": "crease", "ids": [shadow.0]}));
    s.edit("Angle", |d, _| {
        d.node_mut(shadow).unwrap().edit_attrs(|a| a.data.push(("vc-fold-angle".into(), "45".into())));
        Ok(())
    })
    .unwrap();
    let refused = err(&mut s, "addon.packaging.setFoldAngle", json!({"angle": 60, "ids": [shadow.0]}));
    assert!(refused.contains("select a crease"), "{refused}");
    s.execute("select.set", &json!({"ids": [shadow.0]})).unwrap();
    assert!(crate::cmd::selection_fold_lines(&s).is_err(), "no line for the options to give an angle");
    let selection = crate::cmd::selection_fold_angles(&s);
    assert_eq!((selection.settable, selection.stored), (0, 1));
    let read = s.execute("addon.packaging.roles", &json!({"ids": [shadow.0]})).unwrap();
    assert_eq!((&read["foldLines"], &read["storedAngles"]), (&json!(1), &json!(1)));
    let result = set_angle(&mut s, json!({"reset": true, "ids": [shadow.0]}));
    assert_eq!(result, json!({"ids": [shadow.0], "changed": 1, "storedChanged": false, "skipped": 0}));
    assert_eq!(angles(&[node(&s, shadow)]), vec![None]);
}

#[test]
fn a_stale_mark_or_axis_line_counts_the_angle_its_graph_keeps_until_reset() {
    let (mut s, id) = creased("column");
    let bars = marks(&s, id, 0);
    let axes = axis_lines(&s, id);
    let (bar, stale_bar, axis, stale_axis) = (bars[0].id, bars[1].id, axes[0].id, axes[1].id);
    set_angle(&mut s, json!({"angle": 45, "ids": [bar.0, axis.0]}));
    assert_eq!(angles(&[node(&s, stale_bar), node(&s, stale_axis)]), vec![None; 2]);
    let ids = [stale_bar.0, stale_axis.0];
    let read = s.execute("addon.packaging.roles", &json!({"ids": ids})).unwrap();
    assert_eq!((&read["foldLines"], &read["ownAngles"], &read["storedAngles"]), (&json!(2), &json!(0), &json!(2)));
    let result = set_angle(&mut s, json!({"reset": true, "ids": ids}));
    assert_eq!(result["changed"], 0);
    assert_eq!(result["storedChanged"], true);
    let read = s.execute("addon.packaging.roles", &json!({"ids": ids})).unwrap();
    assert_eq!(read["storedAngles"], 0);
    redraw(&mut s, id);
    let drawn = [marks(&s, id, 0), axis_lines(&s, id)].concat();
    assert!(drawn.len() > 4, "the series and the axis lines");
    assert_eq!(angles(&drawn), vec![None; drawn.len()]);
}

/// A band moved to the front of its series is still the part that loses a role, and the marker now at the back keeps one.
#[test]
fn a_filled_line_band_moved_to_the_front_is_still_told_from_its_markers() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let band = marks(&s, id, 0)[0].id;
    s.execute("object.arrange.bringToFront", &json!({"ids": [band.0]})).unwrap();
    let moved = marks(&s, id, 0);
    assert_eq!(moved.last().unwrap().id, band);
    let result = set_role(&mut s, json!({"role": "cut", "ids": [band.0, moved[0].id.0]}));
    assert_eq!(result["notKept"], json!([band.0]));
    redraw(&mut s, id);
    let drawn = role_strokes(&marks(&s, id, 0));
    assert!(drawn[0].0.is_empty(), "the band");
    assert_eq!(drawn[1..], vec![("Cut".to_string(), true); 4]);
}

/// A stretched marker keeps its role after the band beside it is deleted, and the band comes back with its own fill.
#[test]
fn a_stretched_marker_keeps_its_role_after_the_band_beside_it_is_deleted() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let was = marks(&s, id, 0);
    let (band, fill) = (was[0].id, was[0].appearance.fill_paint());
    s.execute("edit.clear", &json!({"ids": [band.0]})).unwrap();
    let left = marks(&s, id, 0);
    assert_eq!(left.len(), 4, "three markers and the legend swatch");
    let marker = left[0].id;
    s.execute("object.transform", &json!({"ids": [marker.0], "matrix": [2, 0, 0, 1, 0, 0]})).unwrap();
    let bounds = node(&s, marker).geometric_bounds().unwrap();
    assert!(bounds.width() > bounds.height());
    let result = set_role(&mut s, json!({"role": "cut", "ids": [marker.0]}));
    assert!(result.get("notKept").is_none(), "{result}");
    redraw(&mut s, id);
    let drawn = marks(&s, id, 0);
    assert_eq!(drawn[0].appearance.fill_paint(), fill);
    assert_eq!(role_strokes(&drawn)[1..], vec![("Cut".to_string(), true); 4]);
}

#[test]
fn a_filled_lines_graph_without_tags_still_tells_its_band_from_its_markers() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let parts = marks(&s, id, 0);
    let other = marks(&s, id, 1);
    s.edit("Clear Filled Lines tags", |d, _| {
        for n in parts.iter().chain(&other) {
            d.node_mut(n.id).unwrap().extras_mut().filled_line = None;
        }
        Ok(())
    })
    .unwrap();
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap();
    s.execute("document.open", &json!({"name": "untagged.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
    let tags: Vec<Option<bool>> = marks(&s, id, 0).iter().map(|n| n.extras().filled_line).collect();
    assert_eq!(tags, [None; 5]);
    let result = set_role(&mut s, json!({"role": "cut", "ids": [parts[0].id.0, parts[1].id.0]}));
    assert_eq!(result["notKept"], json!([parts[0].id.0]));
    redraw(&mut s, id);
    let drawn = role_strokes(&marks(&s, id, 0));
    assert!(drawn[0].0.is_empty(), "the band");
    assert_eq!(drawn[1..], vec![("Cut".to_string(), true); 4]);
}

/// Taking the overprint off a marker that still shows its earlier black stroke leaves the overprint of the role the
/// series keeps.
#[test]
fn a_stale_marker_beside_a_band_leaves_the_kept_role_overprinting() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let shown = marks(&s, id, 0);
    s.execute("paint.setStroke", &json!({"ids": [shown[1].id.0], "color": {"model": "cmyk", "c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    s.execute("object.setOverprint", &json!({"ids": [shown[1].id.0], "stroke": true})).unwrap();
    set_role(&mut s, json!({"role": "cut", "ids": [shown[2].id.0]}));
    s.execute("edit.colors.overprintBlack", &json!({"ids": [shown[1].id.0], "remove": true, "stroke": true})).unwrap();
    assert!(!node(&s, shown[1].id).appearance.stroke().unwrap().overprint, "the edit changed the marker");
    redraw(&mut s, id);
    let drawn = role_strokes(&marks(&s, id, 0));
    assert_eq!(drawn[1..], vec![("Cut".to_string(), true); 4]);
}

/// The graph saves its fold angles and its bands' fill and outline overprint when it keeps them.
#[test]
fn a_graph_saves_its_fold_angles_and_band_appearance() {
    let (mut s, id) = graph("line");
    s.execute("graph.setType", &json!({"id": id.0, "filledLines": true})).unwrap();
    let (marker, line) = (marks(&s, id, 0)[1].id, axis_lines(&s, id)[0].id);
    set_role(&mut s, json!({"role": "crease", "ids": [marker.0, line.0]}));
    set_angle(&mut s, json!({"angle": 45, "ids": [marker.0]}));
    set_angle(&mut s, json!({"angle": -30, "ids": [line.0]}));
    let spec = node(&s, id).extras().graph.clone().unwrap();
    assert_eq!(spec.series_paints[0].fold_angle, Some(45.0));
    assert!(spec.series_paints[0].band_fill.is_some());
    assert_eq!(serde_json::to_value(&spec.series_paints[0]).unwrap()["bandOverprint"], false);
    assert_eq!((spec.label_styles.axis_fold_angle, spec.label_styles.ring_fold_angle), (Some(-30.0), None));
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap();
    s.execute("document.open", &json!({"name": "chart.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
    let opened = node(&s, id).extras().graph.clone().unwrap();
    assert_eq!((opened.series_paints, opened.label_styles), (spec.series_paints, spec.label_styles));
    let tags: Vec<Option<bool>> = marks(&s, id, 0).iter().map(|n| n.extras().filled_line).collect();
    assert_eq!(tags, [Some(true), Some(false), Some(false), Some(false), Some(false)]);
    redraw(&mut s, id);
    assert!(!marks(&s, id, 0)[0].appearance.stroke().unwrap().overprint);
    assert_eq!(angles(&marks(&s, id, 0)[1..]), vec![Some("45".to_string()); 4]);
    assert_eq!(angles(&axis_lines(&s, id)[..1]), vec![Some("-30".to_string())]);

    let (plain, styles) = (vectorcraft_doc::SeriesPaint::default(), vectorcraft_doc::LabelStyles::default());
    assert_eq!(serde_json::to_string(&plain).unwrap(), "{}");
    assert_eq!(serde_json::to_string(&styles).unwrap(), "{}");
    assert_eq!(serde_json::from_str::<vectorcraft_doc::SeriesPaint>("{}").unwrap(), plain);
    assert_eq!(serde_json::from_str::<vectorcraft_doc::LabelStyles>("{}").unwrap(), styles);
}

/// An angle in a file that is not one from -180 to 180 is left out of the marks and lines the graph draws.
#[test]
fn a_kept_fold_angle_out_of_range_is_not_drawn() {
    let (mut s, id) = creased("column");
    s.edit("angles", |d, _| {
        let mut extras = d.node_mut(id).unwrap().extras_mut();
        let g = extras.graph.as_deref_mut().unwrap();
        g.series_paints[0].fold_angle = Some(500.0);
        g.label_styles.axis_fold_angle = Some(-400.0);
        Ok(())
    })
    .unwrap();
    redraw(&mut s, id);
    assert_eq!(angles(&marks(&s, id, 0)), vec![None; 4]);
    let lines = angles(&axis_lines(&s, id));
    assert!(!lines.is_empty());
    assert_eq!(lines, vec![None; lines.len()]);
}
