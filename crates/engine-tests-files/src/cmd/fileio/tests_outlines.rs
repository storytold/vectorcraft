//! A document opened or placed with its type as outlines holds no live type in its opacity masks
//! and definitions either, and draws as it did.

use std::sync::Arc;

use super::*;
use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, OpacityMask, Symbol, TextObject};

include!("../../../../engine/src/tests/support/cmd/fileio/tests_outlines.rs");

/// A `.ai` saved without PDF compatibility placed with its type as outlines brings no live type
/// in the opacity masks and symbols it uses.
#[test]
fn an_ai_without_pdf_part_places_its_masks_and_symbols_with_type_as_outlines() {
    let mut d = Document::new(200.0, 200.0);
    let art = label(&mut d, "Hi", (0.0, 40.0), Color::BLACK);
    add_symbol(&mut d, "Word", art);
    let word = instance(&mut d, "Word", 20.0, 20.0);
    add(&mut d, word);
    let art = label(&mut d, "MASK", (20.0, 170.0), Color::WHITE);
    let block = square(&mut d, Rect::new(0.0, 100.0, 200.0, 200.0), Color::BLACK);
    add(&mut d, masked(block, art));
    let file = encode_all(&d, "ai", &json!({"pdfCompatible": false})).unwrap().files.remove(0).1;
    let data = vectorcraft_format::base64_encode(&file);

    let place = |text_as: &str| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let r = s.execute("file.place", &json!({"name": "word.ai", "dataBase64": data, "link": false, "textAs": text_as})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let doc = Document::clone(&s.doc().unwrap().doc);
        assert!(doc.node(id).is_some(), "{r}");
        doc
    };
    assert_eq!(count(&place("text"), is_type), 2);
    let placed = place("outlines");
    assert_eq!(count(&placed, is_type), 0, "no type left");
    assert_eq!(count(&placed, |n| n.extras().type_outlines), 2, "the outlines are there");
    assert!(placed.symbols.iter().any(|s| s.name == "Word"), "the symbol is still a definition");
}
