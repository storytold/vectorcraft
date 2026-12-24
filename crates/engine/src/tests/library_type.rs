//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AreaFit, CharStyle, Document, GraphDesign, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol, TextKind, TextObject,
};

use crate::cmd::typecmd::MEASURED;
use crate::*;

/// Narrow letters: the estimate for type without a layout is about twice as wide as they are.
const NARROW: &str = "illicit illicit";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Point type `text` in a font the app holds, without a layout.
fn type_object(text: &str) -> TextObject {
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 20.0, ..CharStyle::default() };
    TextObject::point(Point::ZERO, text, style)
}

fn node(id: u64, t: TextObject) -> Arc<Node> {
    Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
}

fn text_of(n: &Node) -> &TextObject {
    match &n.kind {
        NodeKind::Text(t) => t,
        other => panic!("not type: {other:?}"),
    }
}

/// The bytes of a file holding a document that `fill` filled.
fn file(fill: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut d = Document::new(200.0, 200.0);
    fill(&mut d);
    vectorcraft_format::save_file(&d)
}

/// A symbol of each name of `objects` holding that type, loaded into `s` as a library from a file
/// named after the first one's text → the library's id.
fn symbol_library(s: &mut Session, objects: Vec<(String, TextObject)>) -> Value {
    let name = format!("{}.vectorcraft", objects[0].1.plain_text());
    let bytes = file(|d| {
        for (i, (name, t)) in objects.into_iter().enumerate() {
            d.symbols.push(Symbol { name, art: node(1000 + i as u64, t), dynamic: false });
        }
    });
    run(s, "symbol.loadLibrary", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": name}))["library"].clone()
}

/// Add pattern `name`, a tile of type, and its swatch to `d`.
fn push_pattern(d: &mut Document, name: &str) {
    let tile = Rect::new(0.0, -20.0, 100.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new(name, vec![node(2000, type_object(NARROW))]) });
    let paint = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
    d.swatches.push(Swatch { name: name.into(), paint, global: false, spot: false });
}

/// Lay out all the type of the active document again, as bringing it to the front does for type
/// without a layout.
fn lay_out_again(s: &mut Session) {
    let i = s.active_index().unwrap();
    s.refresh_document_text_bounds(i, |_| true);
}

/// `t` has a layout, and it is far from the estimate that stands in for one.
fn assert_laid_out(t: &TextObject) {
    let (laid, estimate) = (t.cached_bounds.expect("the type is laid out"), t.estimate_bounds());
    assert!(laid.width() > 1.0 && laid.width() < estimate.width() * 0.8, "{laid:?} beside the estimate {estimate:?}");
}

#[test]
fn a_library_symbols_type_is_laid_out_in_the_step_that_adds_it() {
    let mut s = session();
    let lib = symbol_library(&mut s, vec![("Sign".into(), type_object(NARROW))]);
    let steps = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Sign", "place": true, "x": 100, "y": 100}));
    let placed = NodeId(r["placed"].as_u64().unwrap());
    let look = |s: &Session| {
        let d = doc(s);
        let shown = d.node(placed).unwrap().geometric_bounds_with(&d.symbol_boxes());
        (d.symbols.clone(), d.symbol_art_bounds("Sign"), shown)
    };
    let added = look(&s);
    assert_eq!(added.0.len(), 1);
    assert_laid_out(text_of(&added.0[0].art));
    assert!(added.1.is_some() && added.2.is_some(), "{added:?}");
    lay_out_again(&mut s);
    assert_eq!(look(&s), added, "laying the document out again changes nothing");

    assert_eq!(undo_len(&s), steps + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).symbols.is_empty() && doc(&s).node(placed).is_none());
}

#[test]
fn only_the_library_symbols_added_are_laid_out_and_each_once() {
    let mut s = session();
    let signs = (0..40).map(|i| (format!("Sign {i}"), type_object(&format!("type of sign {i}")))).collect();
    let lib = symbol_library(&mut s, signs);
    MEASURED.with_borrow_mut(Vec::clear);
    run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "names": ["Sign 7", "Sign 30"]}));
    let mut laid = MEASURED.take();
    laid.sort();
    assert_eq!(laid, ["type of sign 30", "type of sign 7"]);
    // One added again is the document's, and the other's layout is kept.
    run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "names": ["Sign 7", "Sign 8"]}));
    assert_eq!(MEASURED.take(), ["type of sign 8"]);
    assert_eq!(doc(&s).symbols.len(), 3);
}

/// Auto Size area type `text`, in a frame 150 points high that was not fitted to it.
fn unfitted_label(text: &str) -> TextObject {
    let mut t = type_object(text);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)) };
    t.area.fit = AreaFit::AutoHeight;
    t
}

/// Comparing a library's symbol with others of its name lays out no type when they differ in more
/// than the height of an Auto Size frame.
#[test]
fn symbols_of_other_type_are_told_apart_without_laying_it_out() {
    let mut s = session();
    let labels: Vec<Value> =
        ["first", "second", "third"].into_iter().map(|t| symbol_library(&mut s, vec![("Label".into(), unfitted_label(t))])).collect();
    MEASURED.with_borrow_mut(Vec::clear);
    for lib in &labels {
        run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Label"}));
    }
    assert_eq!(MEASURED.take(), ["first", "second", "third"]);
    let names: Vec<&str> = doc(&s).symbols.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["Label", "Label 2", "Label 3"]);
}

/// Laying out Auto Size type fits its frame, which the library's own art does not show.
#[test]
fn a_library_symbol_whose_frame_was_fitted_is_not_added_twice() {
    let mut s = session();
    let lib = symbol_library(&mut s, vec![("Label".into(), unfitted_label(NARROW))]);
    run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Label"}));
    let added = doc(&s).symbols.clone();
    assert_eq!(added.len(), 1);
    let height = text_of(&added[0].art).bounds().unwrap().height();
    assert!(height > 1.0 && height < 75.0, "one line, in a frame that was 150 high: {height}");
    lay_out_again(&mut s);
    assert_eq!(doc(&s).symbols, added);

    let steps = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Label"}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Label"])), "{r}");
    assert_eq!((undo_len(&s), doc(&s).symbols.len()), (steps, 1));
}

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

#[test]
fn a_library_patterns_type_is_laid_out_when_its_swatch_is_added() {
    let mut s = session();
    let bytes = file(|d| push_pattern(d, "Letters"));
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Letters.vectorcraft"});
    let lib = run(&mut s, "swatch.library.load", p)["library"].clone();
    let steps = undo_len(&s);
    MEASURED.with_borrow_mut(Vec::clear);
    run(&mut s, "swatch.library.add", json!({"library": lib, "names": ["Letters"]}));
    assert_eq!(MEASURED.take(), [NARROW]);
    assert_eq!(undo_len(&s), steps + 1, "one undo step");
    let added = doc(&s).patterns.clone();
    assert_eq!(added.len(), 1);
    assert_laid_out(text_of(&added[0].art[0]));
    lay_out_again(&mut s);
    assert_eq!(doc(&s).patterns, added);
}

#[test]
fn a_library_graphic_styles_pattern_has_its_type_laid_out() {
    let mut s = session();
    s.edit("Pattern", |d, _| {
        push_pattern(d, "Letters");
        Ok(())
    })
    .unwrap();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Letters"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Lettered", "id": id}));
    let data = run(&mut s, "graphicStyle.saveLibrary", json!({"names": ["Lettered"]}))["data"].clone();
    let lib = run(&mut s, "graphicStyle.loadLibrary", json!({"data": data, "name": "kit.vcstyles"}))["library"].clone();

    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": lib, "name": "Lettered"}));
    let added = doc(&s).patterns.clone();
    assert_eq!(added.len(), 1);
    assert_laid_out(text_of(&added[0].art[0]));
    lay_out_again(&mut s);
    assert_eq!(doc(&s).patterns, added);
    // Adding the style again uses the pattern the document has.
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": lib, "name": "Lettered"}));
    assert_eq!(r["existing"], json!(["Lettered"]), "{r}");
    assert_eq!(doc(&s).patterns.len(), 1);
}

#[test]
fn a_files_graph_design_has_its_type_laid_out() {
    let bytes = file(|d| {
        for name in ["Coin", "Bar"] {
            d.graph_designs.push(GraphDesign { name: name.into(), art: node(3000, type_object(NARROW)) });
        }
    });
    let src = vectorcraft_format::load(&bytes).unwrap();
    let mut d = Document::new(200.0, 200.0);
    MEASURED.with_borrow_mut(Vec::clear);
    cmd::clipboard::resources::import_graph_designs(&src, &mut d, &["Coin".to_string()]).unwrap();
    assert_eq!(MEASURED.take().len(), 1, "the design that is not used is not laid out");
    assert_eq!(d.graph_designs.len(), 1);
    let t = text_of(&d.graph_designs[0].art);
    assert_laid_out(t);
    assert_eq!(t.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds));
}

#[test]
fn type_in_an_opacity_mask_is_laid_out_with_the_object_it_masks() {
    let mut d = Document::new(200.0, 200.0);
    let id = d.alloc_id();
    let mut masked = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    let mask = OpacityMask { art: node(4000, type_object(NARROW)), clip: true, invert: false, disabled: false, linked: true };
    masked.extras_mut().mask = Some(Box::new(mask));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, masked).unwrap();
    cmd::typecmd::refresh_bounds_of(&mut d, &[id]);
    let mask = d.node(id).unwrap().extras().mask.as_deref().unwrap();
    assert_laid_out(text_of(&mask.art));
}

/// The definitions `document.patch` brings hold type without a layout, and a new pattern's tile
/// is as large as its art.
#[test]
fn patched_symbols_and_patterns_have_their_type_laid_out() {
    let mut s = session();
    let art = serde_json::to_value(&*node(5000, type_object(NARROW))).unwrap();
    let mut p = json!({"symbols": [{"name": "Sign", "art": art}], "patterns": [{"name": "Letters", "art": [art]}]});
    let base = run(&mut s, "document.inspect", json!({}));
    for key in ["uid", "revision", "identity"] {
        p[key] = base[key].clone();
    }
    run(&mut s, "document.patch", p);
    let d = doc(&s);
    let (symbols, patterns) = (d.symbols.clone(), d.patterns.clone());
    assert_eq!((symbols.len(), patterns.len()), (1, 1));
    assert_laid_out(text_of(&symbols[0].art));
    assert_laid_out(text_of(&patterns[0].art[0]));
    lay_out_again(&mut s);
    assert_eq!((&doc(&s).symbols, &doc(&s).patterns), (&symbols, &patterns));
    let mut fitted = patterns[0].clone();
    fitted.fit_tile_to_art();
    assert_eq!(patterns[0].tile, fitted.tile, "the tile is the laid out type's size");
}
