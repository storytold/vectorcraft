//! Keep the generated faces outside the engine unit tests' shared font database.

use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, named_copy};
use vectorcraft_text::{FontDb, layout};

#[test]
fn retype_keeps_the_position_of_right_to_left_point_text() {
    let db = FontDb::global();
    let latin = "Retype Placement Latin";
    assert!(db.add_font(joining_alternates_font().unwrap()) > 0);
    assert!(db.add_font(named_copy(true, (latin, "Regular", "Version 1.000", "RetypePlacementLatin-Regular")).unwrap()) > 0);

    for (font, text, rtl) in [(JOINING_ALTERNATES_FAMILY, "\u{0628}", true), (latin, "A", false)] {
        for rotation in [0.0, 0.41_f64.to_degrees()] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
            let created = session
                .execute(
                    "text.create",
                    &json!({"x": 400, "y": 130, "text": text, "size": 48, "font": font,
                    "style": "Regular", "rotation": rotation}),
                )
                .unwrap();
            let created_id = NodeId(created["id"].as_u64().unwrap());
            let created = session.doc().unwrap().doc.node(created_id).unwrap();
            let NodeKind::Text(original) = &created.kind else { panic!("expected point text") };
            let original_xf = original.xf;
            let original_layout = layout(db, original);
            assert_eq!(original_layout.lines[0].rtl, rtl);
            let expected = original_layout.glyphs.iter().find(|g| !g.outline.elements().is_empty()).unwrap();
            assert_eq!(db.face(font, "Regular").unwrap().id(), expected.font_id);
            session.execute("select.set", &json!({"ids": [created_id.0]})).unwrap();
            let outlines = session.execute("type.createOutlines", &json!({})).unwrap();
            let original_outlines = session.doc().unwrap().doc.clone();
            session.execute("select.set", &json!({"ids": outlines["ids"]})).unwrap();

            let output = session.execute("type.retype", &json!({"fonts": [font], "installed": false, "tolerance": 0})).unwrap();
            assert_eq!(output["texts"], json!([text]), "{font} at {rotation}");
            assert_eq!(output["unmatched"], json!([]));
            let id = NodeId(output["ids"][0].as_u64().unwrap());
            let restored = session.doc().unwrap().doc.node(id).unwrap();
            let NodeKind::Text(restored) = &restored.kind else { panic!("expected editable type") };
            assert_eq!(restored.plain_text(), text);
            let rebuilt = layout(db, restored);
            assert_eq!(rebuilt.lines[0].rtl, rtl);
            let mut glyphs = rebuilt.glyphs.iter().filter(|g| !g.outline.elements().is_empty());
            let got = glyphs.next().unwrap();
            assert!(glyphs.next().is_none());
            assert_eq!((got.font_id, got.gid), (expected.font_id, expected.gid));
            for (actual, original) in (restored.xf * got.xf).as_coeffs().into_iter().zip((original_xf * expected.xf).as_coeffs()) {
                assert!((actual - original).abs() < 1e-6, "glyph pose for {font} at {rotation}: {actual} vs {original}");
            }

            session.execute("edit.undo", &json!({})).unwrap();
            assert!(session.doc().unwrap().doc == original_outlines);
            session.execute("edit.redo", &json!({})).unwrap();
            assert!(matches!(session.doc().unwrap().doc.node(id).map(|node| &node.kind), Some(NodeKind::Text(_))));
        }
    }
}
