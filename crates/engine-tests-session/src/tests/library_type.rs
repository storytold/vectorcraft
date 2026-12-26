//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::{
    Appearance, AreaFit, CharStyle, Document, InlineArt, Justify, Node, NodeId, NodeKind, ParaStyle, Symbol, TextKind, TextObject, TextRun,
};

use crate::*;

include!("../../../engine/src/tests/support/library_type.rs");

/// Fitting a frame scales it about its top edge, which can round that edge.
#[test]
fn library_symbols_with_frames_at_any_height_are_not_added_twice() {
    let mut s = session();
    let labels = (0..32).map(|i| {
        let top = 0.1 + 33.3 * f64::from(i);
        let mut t = unfitted_label(NARROW);
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, top, 190.0, top + 284.26)) };
        (format!("Label {i}"), t)
    });
    let lib = symbol_library(&mut s, labels.collect());
    let first = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(first["added"].as_array().unwrap().len(), 32, "{first}");
    let steps = undo_len(&s);
    let again = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &first["added"]), "{again}");
    assert_eq!((undo_len(&s), doc(&s).symbols.len()), (steps, 32));
}

/// Block gives each line a size of its own, which splits the run the library has.
#[test]
fn a_library_symbol_with_block_type_is_not_added_twice() {
    let mut s = session();
    let lib = symbol_library(&mut s, vec![("Label".into(), unfitted_block("illicit\nillicit illicit"))]);
    let first = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(first["added"], json!(["Label"]), "{first}");
    let sizes: Vec<f64> = text_of(&doc(&s).symbols[0].art).runs.iter().map(|r| r.style.size).collect();
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!(sizes[0] > sizes[1] + 1.0, "the short line is larger: {sizes:?}");
    assert_all_are_known(&mut s, &lib, &first["added"]);
}

/// A file can hold fewer paragraph styles than paragraphs, and laying the type out fills them in.
#[test]
fn a_library_symbol_whose_paragraph_styles_were_filled_in_is_not_added_twice() {
    let mut s = session();
    let mut t = type_object("illicit\nillicit");
    t.paras = vec![ParaStyle { justify: Justify::Center, ..t.para.clone() }];
    let lib = symbol_library(&mut s, vec![("Label".into(), t)]);
    let first = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(first["added"], json!(["Label"]), "{first}");
    assert_eq!(text_of(&doc(&s).symbols[0].art).paras.len(), 2);
    assert_all_are_known(&mut s, &lib, &first["added"]);
}

/// The same with a symbol between the two that is sent before the one its own type shows: the tile
/// is as large as the pattern's art is once the edit has ended.
#[test]
fn a_patched_patterns_tile_holds_a_symbol_sent_before_the_one_it_shows() {
    let mut s = session();
    let bar = serde_json::to_value(&*bar(5000).art).unwrap();
    let label = serde_json::to_value(&*node(5001, showing(type_object("a"), "Bar"))).unwrap();
    let row = serde_json::to_value(&*node(5002, showing(type_object("b"), "Label"))).unwrap();
    let symbols = json!([{"name": "Label", "art": label}, {"name": "Bar", "art": bar}]);
    patch(&mut s, json!({"symbols": symbols, "patterns": [{"name": "Rows", "art": [row]}]}));
    let d = doc(&s);
    let size = d.inline_art_bounds("Label").unwrap();
    assert_eq!(text_of(&d.patterns[0].art[0]).runs[1].inline.as_ref().unwrap().bounds, Some(size));
    // The graphic is as high as the type's size, 20 points.
    let wide = 20.0 * size.width() / size.height();
    let tile = d.patterns[0].tile;
    assert!(wide > 60.0 && tile.width() > wide, "{tile:?} around a graphic {wide} wide");
    let mut fitted = d.patterns[0].clone();
    fitted.fit_tile_to_art();
    assert_eq!(tile, fitted.tile);
}
