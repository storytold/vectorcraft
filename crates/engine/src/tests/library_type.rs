//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AreaFit, CharStyle, Document, GraphDesign, InlineArt, Justify, Node, NodeId, NodeKind, OpacityMask, ParaStyle, PatternDef, Symbol,
    TextKind, TextObject, TextRun,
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
    let name = objects[0].1.plain_text().lines().next().unwrap().to_string();
    let symbols = objects.into_iter().enumerate().map(|(i, (name, t))| Symbol { name, art: node(1000 + i as u64, t), dynamic: false });
    load_symbols(s, &name, symbols.collect())
}

/// `symbols` loaded into `s` as a library from a file named `name` → the library's id.
fn load_symbols(s: &mut Session, name: &str, symbols: Vec<Symbol>) -> Value {
    let name = format!("{name}.vectorcraft");
    let bytes = file(|d| d.symbols.extend(symbols));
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

/// Area type `text` with Block on, in a frame 180 points wide its lines were not sized to.
fn unfitted_block(text: &str) -> TextObject {
    let mut t = type_object(text);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)) };
    t.dynamic_text = true;
    t
}

/// Adds every symbol of library `lib` again: each is one the document has, and nothing changes.
fn assert_all_are_known(s: &mut Session, lib: &Value, names: &Value) {
    let (steps, symbols) = (undo_len(s), doc(s).symbols.clone());
    let again = run(s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), names), "{again}");
    assert_eq!(undo_len(s), steps);
    assert_eq!(doc(s).symbols, symbols);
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

/// Comparing Block type lays it out only when the characters are the same but for what Block sets.
#[test]
fn block_type_of_another_look_is_told_apart_without_laying_it_out() {
    let mut s = session();
    let plain = unfitted_block("illicit\nillicit illicit");
    let (mut red, mut tracked) = (plain.clone(), plain.clone());
    red.runs[0].style.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    tracked.runs[0].style.tracking = 50.0;
    for (t, name) in [(plain, "Label"), (red, "Label 2"), (tracked, "Label 3")] {
        let lib = symbol_library(&mut s, vec![("Label".into(), t)]);
        MEASURED.with_borrow_mut(Vec::clear);
        let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
        assert_eq!(MEASURED.take(), ["illicit\nillicit illicit"], "{name}: laid out once, as it is added");
        assert_eq!(r["added"], json!([name]), "{r}");
    }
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

/// `t` with an inline graphic of symbol `symbol` after its first run.
fn showing(mut t: TextObject, symbol: &str) -> TextObject {
    let style = t.runs[0].style.clone();
    t.runs.insert(1, TextRun::inline(InlineArt::new(symbol), style));
    t
}

/// An inline graphic takes its size from its symbol, so the type around it is laid out when the
/// symbol is there, once, and the size does not make the symbol another one.
#[test]
fn library_symbols_showing_a_symbol_inline_are_laid_out_once_and_not_added_twice() {
    let mut s = session();
    let mut auto = unfitted_label("auto ");
    // Too narrow for the text beside a graphic 5 em wide, and wide enough beside one of 1 em.
    auto.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 150.0)) };
    let mut block = showing(unfitted_block("block "), "Bar");
    block.runs.push(TextRun::new("\nillicit", block.runs[0].style.clone()));
    let labels = [("Point", showing(type_object("point "), "Bar")), ("Auto", showing(auto, "Bar")), ("Block", block)];
    let mut symbols = vec![bar(1000)];
    symbols.extend(labels.into_iter().zip(1001..).map(|((name, t), id)| Symbol { name: name.into(), art: node(id, t), dynamic: false }));
    let lib = load_symbols(&mut s, "Marks", symbols);

    MEASURED.with_borrow_mut(Vec::clear);
    let first = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(first["added"].as_array().unwrap().len(), 4, "{first}");
    let mut laid = MEASURED.take();
    laid.sort();
    assert_eq!(laid, ["auto \u{fffc}", "block \u{fffc}\nillicit", "point \u{fffc}"]);
    let d = doc(&s);
    let size = d.inline_art_bounds("Bar").unwrap();
    assert!(size.width() > size.height() * 4.0, "{size:?}");
    for name in ["Point", "Auto", "Block"] {
        let t = text_of(&d.symbols.iter().find(|x| x.name == name).unwrap().art);
        let graphics: Vec<_> = t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.bounds).collect();
        assert_eq!(graphics, [Some(size)], "{name}");
        assert_eq!(t.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds), "{name}");
    }
    assert_all_are_known(&mut s, &lib, &first["added"]);
}

/// The slot of an inline graphic whose symbol is missing stays empty, and the type is laid out.
#[test]
fn a_library_symbol_showing_a_missing_symbol_inline_is_laid_out() {
    let mut s = session();
    let lib = symbol_library(&mut s, vec![("Label".into(), showing(type_object(NARROW), "Nowhere"))]);
    MEASURED.with_borrow_mut(Vec::clear);
    let first = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(first["added"], json!(["Label"]), "{first}");
    assert_eq!(MEASURED.take(), [format!("{NARROW}\u{fffc}")]);
    let t = text_of(&doc(&s).symbols[0].art);
    assert_eq!(t.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds));
    assert_all_are_known(&mut s, &lib, &first["added"]);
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

/// The active document saved to a file and loaded into `s` as a graphic style library → the
/// library's id. Its pattern tiles can hold type, which a `.vcstyles` library refuses.
fn own_style_library(s: &mut Session) -> Value {
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(doc(s)));
    run(s, "graphicStyle.loadLibrary", json!({"dataBase64": data, "name": "kit.vectorcraft"}))["library"].clone()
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
    let lib = own_style_library(&mut s);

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

/// Symbol "Bar": a bar about six times as wide as it is high.
fn bar(id: u64) -> Symbol {
    let art = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 10.0)), Appearance::default_art());
    Symbol { name: "Bar".into(), art: Arc::new(art), dynamic: false }
}

/// The inline graphics in the tile of a library graphic style's pattern take the size of the
/// document's symbol before the type is laid out, so it is laid out once.
#[test]
fn a_library_graphic_styles_pattern_shows_the_documents_symbol_inline() {
    let mut s = session();
    let with_bar = |s: &mut Session| {
        s.edit("Symbol", |d, _| {
            d.symbols.push(bar(3000));
            Ok(())
        })
        .unwrap();
    };
    with_bar(&mut s);
    s.edit("Pattern", |d, _| {
        push_pattern(d, "Letters");
        d.patterns[0].art = vec![node(2000, showing(unfitted_block("block "), "Bar"))];
        Ok(())
    })
    .unwrap();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Letters"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Lettered", "id": id}));
    let lib = own_style_library(&mut s);

    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    with_bar(&mut s);
    MEASURED.with_borrow_mut(Vec::clear);
    run(&mut s, "graphicStyle.addFromLibrary", json!({"library": lib, "name": "Lettered"}));
    assert_eq!(MEASURED.take(), ["block \u{fffc}"]);
    let d = doc(&s);
    assert_eq!(d.patterns.len(), 1);
    let graphics: Vec<_> = text_of(&d.patterns[0].art[0]).runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.bounds).collect();
    assert_eq!(graphics, [Some(d.inline_art_bounds("Bar").unwrap())]);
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

/// A graph drawn in the edit that brings a design in scales it by the box of its art, so its type
/// is laid out as it comes in, around the inline graphics at the sizes their symbols have.
#[test]
fn a_files_graph_design_showing_a_symbol_inline_is_laid_out_as_it_comes_in() {
    let bytes = file(|d| {
        d.symbols.push(bar(3001));
        d.graph_designs.push(GraphDesign { name: "Coin".into(), art: node(3000, showing(type_object(NARROW), "Bar")) });
    });
    let src = vectorcraft_format::load(&bytes).unwrap();
    let mut d = Document::new(200.0, 200.0);
    MEASURED.with_borrow_mut(Vec::clear);
    cmd::clipboard::resources::import_graph_designs(&src, &mut d, &["Coin".to_string()]).unwrap();
    assert_eq!(MEASURED.take(), [format!("{NARROW}\u{fffc}")]);
    assert_eq!((d.symbols.len(), d.graph_designs.len()), (1, 1));
    let t = text_of(&d.graph_designs[0].art);
    let size = d.inline_art_bounds("Bar");
    assert!(size.is_some());
    assert_eq!(t.runs[1].inline.as_ref().unwrap().bounds, size);
    assert_eq!(t.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds));
}

/// The symbol a design shows inline can show another one inline: the design's type is laid out around
/// a symbol of its final size, once, and the document's symbols wait for the end of the edit.
#[test]
fn a_files_graph_design_showing_a_symbol_that_shows_another_is_laid_out_after_both() {
    let bytes = file(|d| {
        let label = Symbol { name: "Label".into(), art: node(3002, showing(type_object("a"), "Bar")), dynamic: false };
        d.symbols.extend([label, bar(3001)]);
        d.graph_designs.push(GraphDesign { name: "Coin".into(), art: node(3000, showing(type_object("b"), "Label")) });
    });
    let src = vectorcraft_format::load(&bytes).unwrap();
    let mut d = Document::new(200.0, 200.0);
    MEASURED.with_borrow_mut(Vec::clear);
    cmd::clipboard::resources::import_graph_designs(&src, &mut d, &["Coin".to_string()]).unwrap();
    assert_eq!(MEASURED.take(), ["a\u{fffc}", "b\u{fffc}"]);
    let label = text_of(&d.symbols.iter().find(|x| x.name == "Label").unwrap().art);
    assert_eq!((label.cached_bounds, label.runs[1].inline.as_ref().unwrap().bounds), (None, None));
    // The end of an edit does this.
    d.resolve_inline_art_with(&mut cmd::typecmd::refresh_bounds);
    assert_eq!(MEASURED.take(), ["a\u{fffc}"]);
    let coin = text_of(&d.graph_designs[0].art);
    let size = d.inline_art_bounds("Label").unwrap();
    assert!(size.width() > size.height() * 3.0, "{size:?} holds the bar");
    assert_eq!(coin.runs[1].inline.as_ref().unwrap().bounds, Some(size));
    assert_eq!(coin.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), coin).bounds));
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

/// Runs `document.patch` with `p` on the document as it is.
fn patch(s: &mut Session, mut p: Value) {
    let base = run(s, "document.inspect", json!({}));
    for key in ["uid", "revision", "identity"] {
        p[key] = base[key].clone();
    }
    run(s, "document.patch", p);
}

/// The tile of a new pattern has room for a symbol the same patch brings, shown inline in its type.
#[test]
fn a_patched_patterns_tile_holds_the_symbol_its_type_shows_inline() {
    let mut s = session();
    let bar = serde_json::to_value(&*bar(5000).art).unwrap();
    let row = serde_json::to_value(&*node(5001, showing(type_object("a"), "Bar"))).unwrap();
    MEASURED.with_borrow_mut(Vec::clear);
    patch(&mut s, json!({"symbols": [{"name": "Bar", "art": bar}], "patterns": [{"name": "Rows", "art": [row]}]}));
    assert_eq!(MEASURED.take(), ["a\u{fffc}"]);
    let d = doc(&s);
    assert_eq!(d.patterns.len(), 1);
    let size = d.inline_art_bounds("Bar").unwrap();
    // The graphic is as high as the type's size, 20 points.
    let wide = 20.0 * size.width() / size.height();
    let tile = d.patterns[0].tile;
    assert!(wide > 80.0 && tile.width() > wide, "{tile:?} around a graphic {wide} wide");
    let mut fitted = d.patterns[0].clone();
    fitted.fit_tile_to_art(d);
    assert_eq!(tile, fitted.tile);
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

/// Size Tile to Art without new art fits the tile to the stored art's own type once it is laid out
/// around a symbol, shown inline, that the same patch makes wider. The type is laid out once.
#[test]
fn a_patched_symbol_shown_inline_in_stored_art_widens_the_tile() {
    let mut s = session();
    let small = serde_json::to_value(&*bar(5000).art).unwrap();
    let row = serde_json::to_value(&*node(5001, showing(type_object("a"), "Bar"))).unwrap();
    patch(&mut s, json!({"symbols": [{"name": "Bar", "art": small}], "patterns": [{"name": "Rows", "art": [row]}]}));
    let before = doc(&s).pattern("Rows").unwrap().tile.width();
    let wide = Node::path(NodeId(5002), shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 10.0)), Appearance::default_art());
    let wide = serde_json::to_value(wide).unwrap();
    MEASURED.with_borrow_mut(Vec::clear);
    patch(&mut s, json!({"symbols": [{"name": "Bar", "art": wide}], "patterns": [{"name": "Rows", "sizeTileToArt": true}]}));
    assert_eq!(MEASURED.take(), ["a\u{fffc}"]);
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

/// The definitions `document.patch` brings hold type without a layout, and a new pattern's tile
/// is as large as its art.
#[test]
fn patched_symbols_and_patterns_have_their_type_laid_out() {
    let mut s = session();
    let art = serde_json::to_value(&*node(5000, type_object(NARROW))).unwrap();
    patch(&mut s, json!({"symbols": [{"name": "Sign", "art": art}], "patterns": [{"name": "Letters", "art": [art]}]}));
    let d = doc(&s);
    let (symbols, patterns) = (d.symbols.clone(), d.patterns.clone());
    assert_eq!((symbols.len(), patterns.len()), (1, 1));
    assert_laid_out(text_of(&symbols[0].art));
    assert_laid_out(text_of(&patterns[0].art[0]));
    lay_out_again(&mut s);
    assert_eq!((&doc(&s).symbols, &doc(&s).patterns), (&symbols, &patterns));
    let mut fitted = patterns[0].clone();
    fitted.fit_tile_to_art(doc(&s));
    assert_eq!(patterns[0].tile, fitted.tile, "the tile is the laid out type's size");
}
