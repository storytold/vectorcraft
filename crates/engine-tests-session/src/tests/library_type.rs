//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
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

/// The tile of a pattern whose art is an instance of a symbol the same patch brings is as large as
/// the art the instance draws, and Size Tile to Art fits it to that art.
#[test]
fn a_patched_patterns_tile_is_the_size_of_a_symbol_instances_art() {
    let mut s = session();
    let bar = serde_json::to_value(&*bar(5000).art).unwrap();
    let instance = Node::new(NodeId(5001), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::translate((100.0, 50.0)) });
    let art = serde_json::to_value(instance).unwrap();
    patch(&mut s, json!({"symbols": [{"name": "Bar", "art": bar}], "patterns": [{"name": "Rows", "art": [art]}]}));
    assert_eq!(doc(&s).pattern("Rows").unwrap().tile, Rect::new(100.0, 50.0, 160.0, 60.0));
    patch(&mut s, json!({"patterns": [{"name": "Rows", "sizeTileToArt": true, "hSpacing": 4, "vSpacing": 6}]}));
    assert_eq!(doc(&s).pattern("Rows").unwrap().tile, Rect::new(98.0, 47.0, 162.0, 63.0));
}

/// Size Tile to Art without new art fits the tile to a symbol instance whose symbol shows, inline in
/// its type, a symbol the same patch makes wider.
#[test]
fn a_patched_symbol_shown_inside_a_symbol_instance_widens_the_tile() {
    let mut s = session();
    let small = serde_json::to_value(&*bar(5000).art).unwrap();
    let label = serde_json::to_value(&*node(5001, showing(type_object("a"), "Bar"))).unwrap();
    let instance = Node::new(NodeId(5002), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
    let art = serde_json::to_value(instance).unwrap();
    let symbols = json!([{"name": "Bar", "art": small}, {"name": "Label", "art": label}]);
    patch(&mut s, json!({"symbols": symbols, "patterns": [{"name": "Rows", "art": [art]}]}));
    let before = doc(&s).pattern("Rows").unwrap().tile.width();
    let wide = Node::path(NodeId(5003), shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 10.0)), Appearance::default_art());
    let wide = serde_json::to_value(wide).unwrap();
    patch(&mut s, json!({"symbols": [{"name": "Bar", "art": wide}], "patterns": [{"name": "Rows", "sizeTileToArt": true}]}));
    let d = doc(&s);
    let rows = d.pattern("Rows").unwrap();
    assert!(rows.tile.width() > before + 50.0, "{} from {before}", rows.tile.width());
    let mut fitted = rows.clone();
    fitted.fit_tile_to_art(d);
    assert_eq!(rows.tile, fitted.tile, "the size of the art once the edit has ended");
}

/// When the pattern's type shows a symbol that is sent before the one its own type shows, the tile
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
    fitted.fit_tile_to_art(d);
    assert_eq!(tile, fitted.tile);
}
