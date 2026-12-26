#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../tests/support/cmd/effectcmd/graphics/tests.rs");

#[test]
fn a_graphic_added_after_a_delete_stays_off_the_objects_that_name_the_deleted_one() {
    let (mut s, id) = setup("threeD.extrude");
    let art = |s: &mut Session| s.execute("path.create", &json!({"d":"M0 0L30 0L30 30L0 30Z"})).unwrap()["id"].clone();
    let add = |s: &mut Session| {
        let ids = json!([art(s)]);
        s.execute("threeD.addGraphic", &json!({"ids": ids})).unwrap()["name"].as_str().unwrap().to_string()
    };
    let deleted = add(&mut s);
    s.execute("threeD.mapGraphic", &json!({"symbol": deleted, "ids": [id.0]})).unwrap();
    // A second 3D object, with the graphic in the art of a symbol that nothing places.
    let held = art(&mut s);
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
    s.execute("threeD.mapGraphic", &json!({"symbol": deleted, "ids": [held]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Holder", "ids": [held], "keepArt": true})).unwrap();
    let clear = |s: &mut Session, id: Value| {
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
    };
    clear(&mut s, held);
    s.execute("symbol.delete", &json!({"name": deleted})).unwrap();
    assert_eq!(graphics(&s, id)[0]["symbol"], json!(deleted), "the object keeps its place for the graphic");
    assert_ne!(add(&mut s), deleted);
    s.execute("edit.undo", &json!({})).unwrap();
    // The name stays taken while only the symbol's art holds it.
    clear(&mut s, json!(id.0));
    assert_ne!(add(&mut s), deleted);
    s.execute("symbol.delete", &json!({"name": "Holder"})).unwrap();
    assert_eq!(add(&mut s), deleted, "the name is free once nothing holds it");
}

#[test]
fn type_that_shows_a_graphic_uses_it_and_keeps_its_name_after_a_delete() {
    let (mut s, id) = setup("threeD.extrude");
    let add = |s: &mut Session| {
        let art = s.execute("path.create", &json!({"d":"M0 0L30 0L30 30L0 30Z"})).unwrap()["id"].clone();
        s.execute("threeD.addGraphic", &json!({"ids": [art]})).unwrap()["name"].as_str().unwrap().to_string()
    };
    let unused = |s: &mut Session| s.execute("symbol.unused", &json!({})).unwrap()["names"].clone();
    let (inline, framed) = (add(&mut s), add(&mut s));
    assert_eq!((inline.as_str(), framed.as_str()), ("Graphic", "Graphic 2"));
    assert_eq!(unused(&mut s), json!(["Mark", "Graphic", "Graphic 2"]));
    // One graphic is inline in area type, and the other is on the 3D effect of the type's frame.
    let area = json!({"x": 20, "y": 20, "area": {"width": 160, "height": 120}, "text": "Hi"});
    let text = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": inline})).unwrap();
    s.execute("threeD.mapGraphic", &json!({"symbol": framed, "ids": [id.0]})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let solid = (*d.node(id).unwrap().appearance).clone();
    let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("not text") };
    t.type_path_paint = Some(Box::new(solid));
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(unused(&mut s), json!(["Mark"]), "the type shows both graphics");
    // Only the type names the two deleted graphics now.
    s.execute("symbol.delete", &json!({"names": [inline, framed]})).unwrap();
    assert_eq!(add(&mut s), "Graphic 3");
}
