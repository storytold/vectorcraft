//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AreaFit, CharStyle, Document, GraphDesign, GraphicStyle, InlineArt, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol,
    TextKind, TextObject, TextRun, TextStyleDef, TextWrap, WrapShape,
};

use crate::cmd::typecmd::MEASURED;
use crate::*;

include!("support/library_type.rs");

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

/// The width of the wrap shape that a file stores for the type of [`wrapped_art`].
const STORED: f64 = 150.0;

/// Area type below point type that it wraps around, with the shape that a wider font gave it.
fn wrapped_art(id: u64) -> Vec<Arc<Node>> {
    let mut area = type_object("words around a label");
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)) };
    let path = shapes::rectangle(Rect::new(0.0, -16.0, STORED, 8.0));
    area.wrap = vec![WrapShape { path, member_ends: vec![], wrap: TextWrap::default() }];
    let mut label = Node::new(NodeId(id + 1), NodeKind::Text(Box::new(type_object(NARROW))));
    label.extras_mut().wrap = Some(TextWrap::default());
    vec![node(id, area), Arc::new(label)]
}

/// The area type of [`wrapped_art`] wraps around the label as it is laid out, not in the shape stored.
fn assert_wraps_now(art: &[Arc<Node>]) {
    let label = text_of(&art[1]);
    assert_laid_out(label);
    let wrap = &text_of(&art[0]).wrap;
    assert_eq!(wrap.len(), 1);
    let (shape, label) = (wrap[0].path.bounds().unwrap(), label.bounds().unwrap());
    assert!((shape.width() - label.width()).abs() < 1e-6 && shape.width() < STORED - 1.0, "{shape:?} around {label:?}");
}

fn first_column(graph: &Node) -> &Node {
    let series = graph.children().unwrap().iter().find(|n| n.extras().series_index == Some(0)).unwrap();
    &series.children().unwrap()[0]
}

fn graph_with_saved_wrap(s: &mut Session) -> Clipboard {
    let id =
        run(s, "graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 150, "height": 120, "rows": [[4], [8]]}))["id"].as_u64().unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.graph_designs.push(GraphDesign { name: "Bar".into(), art: Arc::new(Node::group(NodeId(3000), wrapped_art(3001))) });
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "graph.column", json!({"design": "Bar"}));
    let column = first_column(doc(s).node(NodeId(id)).unwrap()).id;
    // A name on the generated column distinguishes a redraw from a copy of the saved art.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(column).unwrap().name = Some("Saved column".into());
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "edit.copy", json!({}));
    assert_eq!(first_column(&s.clipboard.nodes[0]).name.as_deref(), Some("Saved column"));
    s.clipboard.clone()
}

fn assert_column_is_redrawn(s: &Session, placed: &Value) {
    let id = placed["ids"][0].as_u64().unwrap();
    let graph = doc(s).node(NodeId(id)).unwrap();
    assert_ne!(first_column(graph).name.as_deref(), Some("Saved column"));
}

#[test]
fn a_pasted_graph_draws_with_the_wrap_shapes_resolved_by_private_decode() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let read = Clipboard::from_private(&clip.to_private()).unwrap();
    let read = Clipboard::from_private(&read.to_private()).unwrap();
    assert_wraps_now(read.graph_designs[0].art.children().unwrap());
    assert_eq!(first_column(&read.nodes[0]).name.as_deref(), Some("Saved column"));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    s.clipboard = read;
    let pasted = run(&mut s, "edit.pasteInPlace", json!({}));
    assert_column_is_redrawn(&s, &pasted);
}

#[test]
fn a_pasted_graph_draws_with_the_wrap_shapes_of_the_design_already_held() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    s.clipboard = clip.clone();
    let pasted = run(&mut s, "edit.pasteInPlace", json!({}));
    assert_column_is_redrawn(&s, &pasted);
    let held = doc(&s).graph_designs[0].art.children().unwrap();
    assert_wraps_now(held);
    assert_ne!(text_of(&clip.graph_designs[0].art.children().unwrap()[0]).wrap, text_of(&held[0]).wrap);
    s.clipboard = clip;
    let pasted = run(&mut s, "edit.pasteInPlace", json!({}));
    assert_column_is_redrawn(&s, &pasted);
    assert_eq!(doc(&s).graph_designs.len(), 1);
}

#[test]
fn a_library_graphic_redraws_columns_with_the_design_wrapped_now() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let source = clip.document_in(doc(&s).color_mode);
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    assert!(doc(&s).graph_designs.is_empty());
    let placed = run(&mut s, "library.use", json!({"kind": "graphic", "recorded": {"data": data}}));
    let designs = &doc(&s).graph_designs;
    assert_eq!(designs.len(), 1);
    assert_wraps_now(designs[0].art.children().unwrap());
    assert_column_is_redrawn(&s, &placed);
}

/// A library symbol's type wraps around the type above it as the fonts here draw that, and the symbol
/// is not added twice.
#[test]
fn a_library_symbols_type_wraps_in_the_fonts_of_the_session() {
    let mut s = session();
    let card = Symbol { name: "Card".into(), art: Arc::new(Node::group(NodeId(1000), wrapped_art(1001))), dynamic: false };
    let lib = load_symbols(&mut s, "Cards", vec![card]);
    run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Card"}));
    let added = doc(&s).symbols.clone();
    assert_eq!(added.len(), 1);
    assert_wraps_now(added[0].art.children().unwrap());
    lay_out_again(&mut s);
    assert_eq!(doc(&s).symbols, added);
    assert_all_are_known(&mut s, &lib, &json!(["Card"]));
}

/// Art whose wrap shapes would copy too many outlines.
fn art_past_the_wrap_limit() -> Vec<Arc<Node>> {
    let mut parts = vec![];
    for id in 0..100 {
        parts.push(Arc::new(Node::new(NodeId(1100 + id), wrapped_art(1000)[0].kind.clone())));
    }
    let mut path = shapes::rectangle(Rect::new(0.0, -16.0, 40.0, 8.0));
    path.subpaths.resize(4100, path.subpaths[0].clone());
    // Grouped with type, whose outline fonts change.
    let outline = Arc::new(Node::path(NodeId(1300), path, Appearance::default()));
    let mut object = Node::group(NodeId(1302), vec![outline, node(1301, type_object(NARROW))]);
    object.extras_mut().wrap = Some(TextWrap::default());
    parts.push(Arc::new(object));
    parts
}

/// A library symbol whose wrap shapes would copy too many outlines is added with the shapes it is
/// stored with, and the reply says so.
#[test]
fn a_library_symbol_past_the_wrap_limit_is_added_with_a_warning() {
    let mut s = session();
    let heavy = Symbol { name: "Heavy".into(), art: Arc::new(Node::group(NodeId(1000), art_past_the_wrap_limit())), dynamic: false };
    let lib = load_symbols(&mut s, "Heavy", vec![heavy]);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib, "name": "Heavy"}));
    assert_eq!(r["added"], json!(["Heavy"]), "{r}");
    assert!(r["warning"].as_str().unwrap().contains("Text Wrap"), "{r}");
    let children = doc(&s).symbols[0].art.children().unwrap();
    let widths: Vec<f64> = children[..100].iter().map(|n| text_of(n).wrap[0].path.bounds().unwrap().width()).collect();
    assert_eq!(widths, [STORED; 100]);
}

/// [`art_past_the_wrap_limit`] with an inline graphic of symbol "Bar" in the type of its wrap object.
fn art_past_the_wrap_limit_showing_a_bar() -> Vec<Arc<Node>> {
    let mut art = art_past_the_wrap_limit();
    let object = Arc::make_mut(art.last_mut().unwrap());
    object.children_mut().unwrap()[1] = node(1301, showing(type_object(NARROW), "Bar"));
    art
}

/// The type in `art`, [`art_past_the_wrap_limit_showing_a_bar`] added to `d`, has the wrap shapes it was
/// stored with, and its inline graphic has the size of the symbol of `d`.
fn assert_keeps_shapes_and_sizes_the_bar(d: &Document, art: &[Arc<Node>]) {
    let widths: Vec<f64> = art[..100].iter().map(|n| text_of(n).wrap[0].path.bounds().unwrap().width()).collect();
    assert_eq!(widths, [STORED; 100]);
    let label = text_of(&art[100].children().unwrap()[1]);
    let sizes: Vec<Option<Rect>> = label.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.bounds).collect();
    assert_eq!(sizes, [Some(d.inline_art_bounds("Bar").unwrap())]);
    assert_eq!(label.cached_bounds, Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), label).bounds));
}

/// A group `id` of [`wrapped_art`], which fits in the wrap limit, with an inline graphic of symbol "Bar" in
/// its label.
fn light_art_showing_a_bar(id: u64) -> Node {
    let mut art = wrapped_art(id + 1);
    if let NodeKind::Text(label) = &mut Arc::make_mut(&mut art[1]).kind {
        **label = showing(type_object("a"), "Bar");
    }
    Node::group(NodeId(id), art)
}

/// The area type in `art`, [`light_art_showing_a_bar`] added to a document, wraps around the label as it is
/// laid out, not in the shape stored.
fn assert_wraps_around_the_bar(art: &[Arc<Node>]) {
    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    let wrap = &text_of(&art[0]).wrap;
    assert!((wrap[0].path.bounds().unwrap().width() - STORED).abs() > 1.0, "the type follows the label");
    assert_eq!(wrap, &text_of(&expected.layers[0].children().unwrap()[0]).wrap);
}

/// Sizing the inline graphic in the wrap object does not wrap the type around it past the limit. A
/// symbol added with it that fits is wrapped around its own inline graphic.
#[test]
fn a_library_symbol_past_the_wrap_limit_with_an_inline_graphic_is_added_with_a_warning() {
    let mut s = session();
    let art = Arc::new(Node::group(NodeId(1000), art_past_the_wrap_limit_showing_a_bar()));
    let light = Symbol { name: "Light".into(), art: Arc::new(light_art_showing_a_bar(3000)), dynamic: false };
    let lib = load_symbols(&mut s, "Heavy", vec![bar(2000), Symbol { name: "Heavy".into(), art, dynamic: false }, light]);
    let steps = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(r["added"], json!(["Bar", "Heavy", "Light"]), "{r}");
    assert!(r["warning"].as_str().unwrap().contains("Text Wrap"), "{r}");
    assert_eq!(undo_len(&s), steps + 1, "one undo step");
    let d = doc(&s);
    let heavy = d.symbols.iter().find(|x| x.name == "Heavy").unwrap();
    assert_keeps_shapes_and_sizes_the_bar(d, heavy.art.children().unwrap());
    assert_wraps_around_the_bar(d.symbols.iter().find(|x| x.name == "Light").unwrap().art.children().unwrap());
}

/// The inline graphic has its final size when the symbol is added also when its symbol holds a stretched
/// instance of a symbol with 9-slice guides, so the end of the edit does not wrap the art again.
#[test]
fn a_library_symbol_past_the_wrap_limit_shows_art_with_nine_slice_guides_inline() {
    let mut s = session();
    let bytes = file(|d| {
        let round = Node::path(NodeId(2000), shapes::ellipse(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        let xf = craft_geom::rotate_deg(45.0) * Affine::scale_non_uniform(3.0, 1.0);
        let turned = Node::new(NodeId(2001), NodeKind::SymbolInstance { symbol: "Button".into(), xf });
        let heavy = Node::group(NodeId(1000), art_past_the_wrap_limit_showing_a_bar());
        for (name, art) in [("Button", round), ("Bar", turned), ("Heavy", heavy)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        // Both vertical guides lie past the right edge of the art, which then keeps its width.
        d.set_symbol_nine_slice("Button", vectorcraft_doc::SymbolNineSlice::new(1.5, 0.25, -1.0, 0.25));
    });
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Heavy.vectorcraft"});
    let lib = run(&mut s, "symbol.loadLibrary", p)["library"].clone();
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": lib}));
    assert_eq!(r["added"], json!(["Button", "Bar", "Heavy"]), "{r}");
    assert!(r["warning"].as_str().unwrap().contains("Text Wrap"), "{r}");
    let d = doc(&s);
    let mut unsliced = d.clone();
    unsliced.set_symbol_nine_slice("Button", None);
    assert_ne!(d.inline_art_bounds("Bar"), unsliced.inline_art_bounds("Bar"), "the guides change the size");
    assert_keeps_shapes_and_sizes_the_bar(d, d.symbols.iter().find(|x| x.name == "Heavy").unwrap().art.children().unwrap());
}

/// A graph design past the limit keeps its saved shapes. The designs added with it that fit are wrapped
/// around their inline graphics, in an opacity mask too, and the graphs that use them are drawn again.
#[test]
fn a_files_graph_design_past_the_wrap_limit_leaves_the_others_wrapped_around_their_inline_graphics() {
    let bytes = file(|d| {
        d.symbols.push(bar(2000));
        let mut masked = Node::path(NodeId(5000), shapes::rectangle(Rect::new(0.0, 0.0, 180.0, 150.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(light_art_showing_a_bar(4000), true)));
        let heavy = Node::group(NodeId(1000), art_past_the_wrap_limit_showing_a_bar());
        for (name, art) in [("Heavy", heavy), ("Light", light_art_showing_a_bar(3000)), ("Masked", masked)] {
            d.graph_designs.push(GraphDesign { name: name.into(), art: Arc::new(art) });
        }
    });
    let src = vectorcraft_format::load(&bytes).unwrap();
    let mut d = Document::new(200.0, 200.0);
    let names = ["Heavy", "Light", "Masked"].map(String::from);
    let imported = cmd::clipboard::resources::import_graph_designs(&src, &mut d, &names).unwrap();
    assert_eq!(imported.warnings, [cmd::textwrap::KEPT_SHAPES]);
    let rewrapped: Vec<&str> = imported.kept_designs.iter().map(String::as_str).collect();
    assert_eq!(rewrapped, ["Light", "Masked"]);
    let art = |name: &str| &d.graph_designs.iter().find(|g| g.name == name).unwrap().art;
    assert_keeps_shapes_and_sizes_the_bar(&d, art("Heavy").children().unwrap());
    assert_wraps_around_the_bar(art("Light").children().unwrap());
    assert_wraps_around_the_bar(art("Masked").extras().mask.as_ref().unwrap().art.children().unwrap());
}

/// Past the limit too, a design is measured once, around symbols at the sizes their wrap leaves them.
#[test]
fn a_files_graph_design_is_measured_after_a_symbol_added_past_the_wrap_limit_is_wrapped() {
    let bytes = file(|d| {
        // The area frame shrinks as the wrap shape gets shorter.
        let mut light = light_art_showing_a_bar(3000);
        let NodeKind::Text(area) = &mut Arc::make_mut(&mut light.children_mut().unwrap()[0]).kind else { panic!("expected text") };
        area.area.fit = AreaFit::AutoHeight;
        area.wrap[0].path = shapes::rectangle(Rect::new(0.0, -16.0, 180.0, 90.0));
        let heavy = Node::group(NodeId(1000), art_past_the_wrap_limit());
        d.symbols.push(bar(2000));
        for (name, art) in [("Heavy", heavy), ("Light", light)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let coin = showing(showing(type_object("coin"), "Heavy"), "Light");
        d.graph_designs.push(GraphDesign { name: "Coin".into(), art: node(5000, coin) });
    });
    let src = vectorcraft_format::load(&bytes).unwrap();
    let mut d = Document::new(200.0, 200.0);
    MEASURED.with_borrow_mut(Vec::clear);
    let imported = cmd::clipboard::resources::import_graph_designs(&src, &mut d, &["Coin".to_string()]).unwrap();
    let laid = MEASURED.take();
    assert_eq!(imported.warnings, [cmd::textwrap::KEPT_SHAPES]);
    assert_eq!(laid.iter().filter(|text| text.starts_with("coin")).count(), 1, "the design is measured once");
    let light = d.symbols.iter().find(|x| x.name == "Light").unwrap().art.children().unwrap();
    assert!(text_of(&light[0]).wrap[0].path.bounds().unwrap().height() < 80.0, "the type follows the label");
    let graphics: Vec<_> = text_of(&d.graph_designs[0].art).runs.iter().filter_map(|r| r.inline.as_ref()).collect();
    assert_eq!(graphics.len(), 2);
    for graphic in graphics {
        assert_eq!(graphic.bounds, Some(d.inline_art_bounds(&graphic.symbol).unwrap()), "{}", graphic.symbol);
    }
}

#[test]
fn a_library_pattern_past_the_wrap_limit_with_an_inline_graphic_is_added_with_its_swatch() {
    let mut s = session();
    let bytes = file(|d| {
        d.symbols.push(bar(3000));
        push_pattern(d, "Heavy");
        d.patterns[0].art = art_past_the_wrap_limit_showing_a_bar();
    });
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Heavy.vectorcraft"});
    let lib = run(&mut s, "swatch.library.load", p)["library"].clone();
    let steps = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": lib, "names": ["Heavy"]}));
    assert!(r["warning"].as_str().unwrap().contains("Text Wrap"), "{r}");
    assert_eq!(undo_len(&s), steps + 1, "one undo step");
    let d = doc(&s);
    assert_eq!(d.patterns.len(), 1);
    assert_eq!(d.swatches.iter().filter(|w| w.name == "Heavy").count(), 1);
    assert_keeps_shapes_and_sizes_the_bar(d, &d.patterns[0].art);
}

#[test]
fn library_use_reports_a_pattern_past_the_wrap_limit() {
    let bytes = file(|d| {
        push_pattern(d, "Heavy");
        d.patterns[0].art = art_past_the_wrap_limit();
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Heavy"));
        let layer = d.layers[0].id;
        let path = Node::path(NodeId(2000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance);
        d.insert(Some(layer), 0, path).unwrap();
    });
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&bytes);
    let r = run(&mut s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Heavy", "data": data}}));
    assert_eq!(r["pattern"], "Heavy");
    assert!(r["warning"].as_str().unwrap().contains("Text Wrap"), "{r}");
}

#[test]
fn library_use_reports_a_graphic_mask_past_the_wrap_limit_once() {
    let bytes = file(|d| {
        let art = Node::group(NodeId(1000), art_past_the_wrap_limit());
        let mut path = Node::path(NodeId(2000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
        path.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        d.insert(Some(d.layers[0].id), 0, path).unwrap();
    });
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&bytes);
    let placed = run(&mut s, "library.use", json!({"kind": "graphic", "recorded": {"data": data}}));
    let warnings = placed["warnings"].as_array().unwrap();
    let wrap_warnings = warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("Text Wrap"))).count();
    assert_eq!(wrap_warnings, 1, "{placed}");
}

/// The type in the tile of a library graphic style wraps in the fonts here, and the style and its
/// pattern are not added twice, also when the document's tile has shapes that yet other fonts made.
#[test]
fn a_library_graphic_style_with_wrapped_type_is_not_added_twice() {
    let bytes = file(|d| {
        push_pattern(d, "Letters");
        d.patterns[0].art = wrapped_art(2000);
        let mut appearance = Appearance::default();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Letters"));
        d.graphic_styles.push(GraphicStyle::new("Lettered", appearance));
    });
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&bytes);
    let lib = run(&mut s, "graphicStyle.loadLibrary", json!({"dataBase64": data, "name": "kit.vectorcraft"}))["library"].clone();
    let p = json!({"library": lib, "name": "Lettered"});
    assert_eq!(run(&mut s, "graphicStyle.addFromLibrary", p.clone())["added"], json!(["Lettered"]));
    assert_eq!(doc(&s).patterns.len(), 1);
    assert_wraps_now(&doc(&s).patterns[0].art);
    let styles = doc(&s).graphic_styles.len();
    for other_fonts in [false, true] {
        if other_fonts {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let NodeKind::Text(area) = &mut Arc::make_mut(&mut d.patterns[0].art[0]).kind else { panic!("expected area type") };
            area.wrap[0].path = shapes::rectangle(Rect::new(0.0, -16.0, STORED + 10.0, 8.0));
        }
        let r = run(&mut s, "graphicStyle.addFromLibrary", p.clone());
        assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Lettered"])), "{r}");
        assert_eq!((doc(&s).patterns.len(), doc(&s).graphic_styles.len()), (1, styles), "other fonts: {other_fonts}");
    }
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

#[test]
fn an_imported_design_measures_a_symbols_wrap_after_its_inline_graphic() {
    let (chart, graph) = bar_graph();
    for with_graph in [false, true] {
        let mut source = if with_graph { chart.clone() } else { Document::new(200.0, 200.0) };
        let mut d = Document::new(200.0, 200.0);
        if with_graph {
            d.graph_designs.push(bar_design(2));
        }
        source.symbols.push(bar(4000));
        let mut art = wrapped_art(2000);
        let NodeKind::Text(label) = &mut Arc::make_mut(&mut art[1]).kind else { panic!("expected text") };
        **label = showing(type_object(NARROW), "Bar");
        if with_graph {
            // The area frame shrinks as the wrap shape gets shorter, and extends below the graph.
            let NodeKind::Text(area) = &mut Arc::make_mut(&mut art[0]).kind else { panic!("expected text") };
            area.area.fit = AreaFit::AutoHeight;
            area.wrap[0].path = shapes::rectangle(Rect::new(0.0, -16.0, 180.0, 90.0));
            for node in &mut art {
                Arc::make_mut(node).transform(Affine::translate((0.0, 200.0)), true);
            }
            art.push(graph.clone());
        }
        source.symbols.push(Symbol { name: "Label".into(), art: Arc::new(Node::group(NodeId(1999), art)), dynamic: false });
        source.graph_designs.push(GraphDesign { name: "Coin".into(), art: node(3100, showing(type_object("b"), "Label")) });
        let source = vectorcraft_format::load(&vectorcraft_format::save_file(&source)).unwrap();
        cmd::clipboard::resources::import_graph_designs(&source, &mut d, &["Coin".into()]).unwrap();
        let art = d.symbols.iter().find(|s| s.name == "Label").unwrap().art.children().unwrap();
        let shape = text_of(&art[0]).wrap[0].path.bounds().unwrap();
        let sized = cmd::inline::symbols_sized(&d);
        let label = sized.symbols.iter().find(|s| s.name == "Label").unwrap().art.children().unwrap();
        let bounds = text_of(&label[1]).bounds().unwrap();
        assert!((shape.width() - bounds.width()).abs() < 1e-6, "{shape:?} around {bounds:?}");
        if with_graph {
            assert_eq!(column_parts(&art[2]), 2);
        }
        let coin = d.graph_designs.iter().find(|g| g.name == "Coin").unwrap();
        assert_eq!(text_of(&coin.art).runs[1].inline.as_ref().unwrap().bounds, sized.inline_art_bounds("Label"), "{with_graph}");
    }
}

#[test]
fn library_text_redraws_the_graph_in_its_inline_symbol() {
    check_library_text_symbol_redraw("copy");
}

#[test]
fn library_text_put_into_a_frame_redraws_the_graph_in_its_inline_symbol() {
    check_library_text_symbol_redraw("inline");
}

fn check_library_text_symbol_redraw(place: &str) {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let id = source.layers[0].children().unwrap()[0].id;
    let mut graph = source.remove(id).unwrap();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let area = wrapped_art(9200).remove(0);
    let art = Arc::new(Node::group(NodeId(9300), vec![area, graph]));
    source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
    let text = Node::new(NodeId(9000), NodeKind::Text(Box::new(showing(type_object("Chart"), "Chart"))));
    source.insert(Some(source.layers[0].id), 0, text).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.insert(Some(d.layers[0].id), 0, (*node(9100, type_object("Target"))).clone()).unwrap();
    run(&mut s, "library.use", json!({"kind": "text", "place": place, "id": 9100, "recorded": {"data": data}}));
    let chart = doc(&s).symbols.iter().find(|s| s.name == "Chart").unwrap();
    let art = chart.art.children().unwrap();
    assert_ne!(first_column(&art[1]).name.as_deref(), Some("Saved column"));
    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    assert!(!text_of(&art[0]).wrap.is_empty());
    assert_eq!(text_of(&art[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap);
}

#[test]
fn an_added_pattern_redraws_the_graph_in_its_tile() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let graph = source.layers[0].children().unwrap()[0].clone();
    source.patterns.push(PatternDef::new("Chart tile", vec![graph]));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Chart tile"));
    let painted = Node::path(NodeId(9000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance);
    source.insert(Some(source.layers[0].id), 0, painted).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    run(&mut s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Chart tile", "data": data}}));
    assert_ne!(first_column(&doc(&s).patterns[0].art[0]).name.as_deref(), Some("Saved column"));
    run(&mut s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Chart tile", "data": data}}));
    assert_eq!(doc(&s).patterns.len(), 1);
}

#[test]
fn an_added_patterns_area_type_wraps_around_its_redrawn_graph() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let mut graph = source.layers[0].children().unwrap()[0].clone();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let area = wrapped_art(9001).remove(0);
    source.patterns.push(PatternDef::new("Chart tile", vec![area, graph]));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Chart tile"));
    source.insert(Some(source.layers[0].id), 0, Node::path(NodeId(9000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance)).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    run(&mut s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Chart tile", "data": data}}));
    let art = &doc(&s).patterns[0].art;
    assert_ne!(first_column(&art[1]).name.as_deref(), Some("Saved column"));
    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.clone()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    let resolved = expected.layers[0].children().unwrap();
    assert!(!text_of(&art[0]).wrap.is_empty());
    assert_eq!(text_of(&art[0]).wrap, text_of(&resolved[0]).wrap);
}

/// Area type in an added symbol wraps around the symbol's graph as it is drawn again: with a design
/// that wraps differently in the fonts now, and with the document's own design of that name.
#[test]
fn an_added_symbols_area_type_wraps_around_its_redrawn_graph() {
    for own_design in [false, true] {
        let mut s = session();
        let clip = graph_with_saved_wrap(&mut s);
        let mut source = clip.document_in(doc(&s).color_mode);
        let mut graph = source.layers[0].children().unwrap()[0].clone();
        let saved = Arc::make_mut(&mut graph);
        saved.extras_mut().wrap = Some(TextWrap::default());
        // The saved graph has no columns, so its outline is not that of the graph drawn again.
        saved.children_mut().unwrap().retain(|n| n.extras().series_index != Some(0));
        let art = Arc::new(Node::group(NodeId(9300), vec![wrapped_art(9200).remove(0), graph]));
        source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
        let instance = Node::new(NodeId(9000), NodeKind::SymbolInstance { symbol: "Chart".into(), xf: Affine::IDENTITY });
        source.insert(Some(source.layers[0].id), 0, instance).unwrap();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        if own_design {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.graph_designs.push(GraphDesign { name: "Bar".into(), art: node(8000, type_object("Own column")) });
        }
        s.clipboard = Clipboard::from_document(&source);
        run(&mut s, "edit.pasteInPlace", json!({}));
        let chart = doc(&s).symbols.iter().find(|s| s.name == "Chart").unwrap();
        let art = chart.art.children().unwrap();
        // The columns are drawn again.
        first_column(&art[1]);
        let mut expected = Document::new(200.0, 200.0);
        expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
        vectorcraft_doc::text::resolve_wrap(None, &mut expected);
        assert!(!text_of(&art[0]).wrap.is_empty());
        assert_eq!(text_of(&art[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap, "own design: {own_design}");
    }
}

/// Use Profile Defaults binds the fonts its file carries as it reads the file and as it adds the art,
/// and reports a font it can't use once.
#[test]
fn profile_defaults_report_a_file_font_that_cannot_be_used_once() {
    let dir = vectorcraft_testkit::TempDir::new("profile-default-fonts");
    let bytes = file(|d| {
        let mut t = type_object("sign");
        t.runs[0].style.font_family = "No Such Family".into();
        let font = vectorcraft_doc::FileFont { family: "No Such Family".into(), style: t.runs[0].style.font_style.clone(), key: "missing".into() };
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
        d.patterns.push(PatternDef::new("Signs", vec![node(2000, t)]));
        let mut appearance = Appearance::default_art();
        appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Signs"));
        d.graphic_styles.retain(|g| g.name != "Default Graphic Style");
        d.graphic_styles.insert(0, GraphicStyle::new("Default Graphic Style", appearance));
    });
    std::fs::write(dir.join("Print.vectorcraft"), bytes).unwrap();
    let mut s = session();
    s.attach_new_doc_profiles(dir.to_path_buf());
    let reply = run(&mut s, "file.newProfiles.applyDefaults", json!({"name": "Print"}));
    assert_eq!(doc(&s).patterns.len(), 1, "the pattern comes with the style: {reply}");
    let warnings = reply["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("No Such Family"))).count(), 1, "{reply}");
}

#[test]
fn library_text_put_into_a_frame_reports_read_wrap_warnings_once() {
    let mut s = session();
    let mut source = Document::new(200.0, 200.0);
    source.symbols.push(Symbol { name: "Heavy".into(), art: Arc::new(Node::group(NodeId(1000), art_past_the_wrap_limit())), dynamic: false });
    source.insert(Some(source.layers[0].id), 0, (*node(9000, showing(type_object("Heavy"), "Heavy"))).clone()).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.insert(Some(d.layers[0].id), 0, (*node(9100, type_object("Target"))).clone()).unwrap();
    let reply = run(&mut s, "library.use", json!({"kind": "text", "place": "inline", "id": 9100, "recorded": {"data": data}}));
    assert_eq!(reply["warning"].as_str().unwrap().matches("Text Wrap").count(), 1, "{reply}");
}

#[test]
fn clipboard_font_refresh_keeps_one_wrap_warning_until_another_copy() {
    if !crate::tests::in_own_process("tests::library_type::clipboard_font_refresh_keeps_one_wrap_warning_until_another_copy") {
        return;
    }
    let mut s = session();
    let mut path = Node::path(NodeId(2000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    path.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(1000), art_past_the_wrap_limit()), true)));
    let mut source = Document::new(200.0, 200.0);
    source.insert(Some(source.layers[0].id), 0, path).unwrap();
    for art in &mut source.layers {
        crate::session::remeasure_tree(art);
    }
    {
        let masked = Arc::make_mut(&mut source.layers[0]).children_mut().unwrap();
        let mut extras = Arc::make_mut(&mut masked[0]).extras_mut();
        let art = &mut extras.mask.as_mut().unwrap().art;
        let object = Arc::make_mut(art).children_mut().unwrap().last_mut().unwrap();
        let label = Arc::make_mut(object).children_mut().unwrap().last_mut().unwrap();
        if let NodeKind::Text(t) = &mut Arc::make_mut(label).kind {
            t.cached_bounds = Some(Rect::new(0.0, 0.0, 1.0, 1.0));
        }
    }
    s.clipboard = Clipboard::from_document(&source);
    run(&mut s, "text.rescanFonts", json!({}));
    assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.contains("Text Wrap")).count(), 1);
    run(&mut s, "text.rescanFonts", json!({}));
    assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.contains("Text Wrap")).count(), 1);
    let pasted = run(&mut s, "edit.pasteInPlace", json!({}));
    let warnings = pasted["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("Text Wrap"))).count(), 1);
    let mut smaller = s.clipboard.measuring_document();
    let mask = Arc::make_mut(&mut smaller.layers[0]).children_mut().unwrap();
    Arc::make_mut(&mut mask[0]).extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(1000), wrapped_art(1001)), true)));
    for art in &mut smaller.layers {
        crate::session::remeasure_tree(art);
    }
    s.clipboard = s.clipboard.with_type_of(smaller);
    for _ in 0..3 {
        run(&mut s, "text.rescanFonts", json!({}));
        assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.contains("Text Wrap")).count(), 1);
    }
    assert_new_copy_clears_wrap_warning(&mut s);
}

/// A tile that fits one wrap refresh spends that work once after its graph redraws.
#[test]
fn a_redrawn_added_tile_spends_wrap_work_once() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let graph = source.layers[0].children().unwrap()[0].clone();
    let mut art = art_past_the_wrap_limit();
    art.drain(0..50);
    art.push(graph);
    source.patterns.push(PatternDef::new("Heavy tile", art));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Heavy tile"));
    source.insert(Some(source.layers[0].id), 0, Node::path(NodeId(9000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance)).unwrap();
    s.clipboard = Clipboard::from_document(&source);
    let reply = run(&mut s, "edit.pasteInPlace", json!({}));
    assert!(reply["warnings"].as_array().is_none_or(|warnings| warnings.is_empty()), "{reply}");
    assert!(!text_of(&doc(&s).patterns[0].art[0]).wrap.is_empty());
    assert_ne!(first_column(doc(&s).patterns[0].art.last().unwrap()).name.as_deref(), Some("Saved column"));
}

/// A symbol whose art fits one wrap refresh spends that work once, after its graph redraws.
#[test]
fn a_redrawn_added_symbol_spends_wrap_work_once() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let graph = source.layers[0].children().unwrap()[0].clone();
    let mut art = art_past_the_wrap_limit();
    art.drain(0..50);
    // The type stores a shape for each wrap object above it, the outline and the labels of the graph's two columns:
    // type stored with another number of shapes keeps them.
    for text in &mut art {
        if let NodeKind::Text(text) = &mut Arc::make_mut(text).kind {
            text.wrap = vec![text.wrap[0].clone(); 3];
        }
    }
    art.push(graph);
    source.symbols.push(Symbol { name: "Heavy".into(), art: Arc::new(Node::group(NodeId(1000), art)), dynamic: false });
    let instance = Node::new(NodeId(9000), NodeKind::SymbolInstance { symbol: "Heavy".into(), xf: Affine::IDENTITY });
    source.insert(Some(source.layers[0].id), 0, instance).unwrap();
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    s.clipboard = Clipboard::from_document(&source);
    let reply = run(&mut s, "edit.pasteInPlace", json!({}));
    assert!(reply["warnings"].as_array().is_none_or(|warnings| warnings.is_empty()), "{reply}");
    let heavy = doc(&s).symbols.iter().find(|s| s.name == "Heavy").unwrap().art.children().unwrap();
    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), heavy.to_vec()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    assert!(!text_of(&heavy[0]).wrap.is_empty());
    assert_eq!(text_of(&heavy[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap);
    assert_ne!(first_column(heavy.last().unwrap()).name.as_deref(), Some("Saved column"));
}

/// Numbered candidates share the incoming graph redraw during a pattern reuse check.
#[test]
fn numbered_pattern_candidates_share_the_incoming_redraw() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let graph = source.layers[0].children().unwrap()[0].clone();
    source.patterns.push(PatternDef::new("Chart tile", vec![graph]));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Chart tile"));
    source.insert(Some(source.layers[0].id), 0, Node::path(NodeId(9000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance)).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    let mut counts = vec![];
    for candidates in [1, 4] {
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.graph_designs = source.graph_designs.clone();
        d.graph_designs[0].art = node(8000, type_object("Destination column"));
        for i in 0..candidates {
            let name = if i == 0 { "Chart tile".into() } else { format!("Chart tile {}", i + 1) };
            d.patterns.push(PatternDef { name, art: vec![], ..source.patterns[0].clone() });
        }
        MEASURED.with_borrow_mut(Vec::clear);
        run(&mut s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Chart tile", "data": data}}));
        counts.push(MEASURED.take().len());
        assert_eq!(doc(&s).patterns.len(), candidates + 1);
    }
    assert!(counts[0] > 0);
    assert_eq!(counts[0], counts[1], "extra candidates do not measure the incoming graph again");
}

/// Graph design "Bar" of `parts` rectangles side by side.
fn bar_design(parts: u8) -> GraphDesign {
    let part = |i: u8| {
        let x = 6.0 * f64::from(i);
        Arc::new(Node::path(NodeId(3001 + u64::from(i)), shapes::rectangle(Rect::new(x, 0.0, x + 4.0, 20.0)), Appearance::default_art()))
    };
    GraphDesign { name: "Bar".into(), art: Arc::new(Node::group(NodeId(3000), (0..parts).map(part).collect())) }
}

/// A document that holds [`bar_design`] of one part, and a graph whose columns draw with it.
fn bar_graph() -> (Document, Arc<Node>) {
    let mut s = session();
    let graph = json!({"type": "column", "x": 20, "y": 20, "width": 100, "height": 80, "rows": [[4], [8]]});
    let id = run(&mut s, "graph.create", graph)["id"].as_u64().unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(1));
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "graph.column", json!({"design": "Bar"}));
    let mut d = doc(&s).clone();
    let graph = d.remove(NodeId(id)).unwrap();
    assert_eq!(column_parts(&graph), 1);
    (d, graph)
}

/// The paths in the first column of graph `graph`: the parts of the design it draws with.
fn column_parts(graph: &Node) -> usize {
    let mut paths = 0;
    first_column(graph).walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    paths
}

/// [`bar_graph`]'s graph as the tile of pattern "Chart tile", and object 9000 painted with it.
fn chart_tile_document() -> Document {
    let (mut d, graph) = bar_graph();
    d.patterns.push(PatternDef::new("Chart tile", vec![graph]));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Chart tile"));
    let painted = Node::path(NodeId(9000), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance);
    d.insert(Some(d.layers[0].id), 0, painted).unwrap();
    d
}

/// The document's patterns by name, with the parts of the design that each tile's graph draws with.
fn chart_tiles(s: &Session) -> Vec<(String, usize)> {
    doc(s).patterns.iter().map(|p| (p.name.clone(), column_parts(&p.art[0]))).collect()
}

/// Bring "Chart tile" of `source` into the active document as a paste or a use of a library pattern.
fn bring_chart_tile(s: &mut Session, source: &Document, route: &str) {
    if route == "paste" {
        s.clipboard = Clipboard::from_document(source);
        run(s, "edit.pasteInPlace", json!({}));
    } else {
        let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(source, false));
        run(s, "library.use", json!({"kind": "fillPattern", "recorded": {"pattern": "Chart tile", "data": data}}));
    }
}

/// The document's tile holds the same graph art, drawn with another design than the one the document
/// has under that name: the tile that comes in draws with the document's, under a name of its own.
#[test]
fn a_tile_with_a_graph_is_not_reused_when_its_design_differs_here() {
    let source = chart_tile_document();
    for route in ["paste", "library"] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.patterns = source.patterns.clone();
        d.graph_designs.push(bar_design(2));
        let own = d.patterns[0].clone();
        for _ in 0..2 {
            bring_chart_tile(&mut s, &source, route);
            assert_eq!(chart_tiles(&s), [("Chart tile".to_string(), 1), ("Chart tile 2".to_string(), 2)], "{route}");
        }
        assert_eq!(doc(&s).patterns[0], own, "{route}");
        assert_eq!(doc(&s).graph_designs, [bar_design(2)], "{route}");
    }
}

#[test]
fn a_tile_with_a_graph_is_reused_when_its_design_is_the_same_here() {
    let source = chart_tile_document();
    for route in ["paste", "library"] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.patterns = source.patterns.clone();
        d.graph_designs.push(bar_design(1));
        for _ in 0..2 {
            bring_chart_tile(&mut s, &source, route);
            assert_eq!(chart_tiles(&s), [("Chart tile".to_string(), 1)], "{route}");
        }
    }
}

/// Give the design "Bar" of the active document other art, which its graphs are drawn with again: a rectangle at
/// the back that takes the size of a column, and an ellipse 40 times as wide.
fn make_a_wide_bar_design(s: &mut Session) {
    run(s, "graph.design", json!({"delete": "Bar"}));
    let r = run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10}))["id"].clone();
    let e = run(s, "shape.ellipse", json!({"x": -95, "y": 100, "width": 400, "height": 10}))["id"].clone();
    run(s, "select.set", json!({"ids": [r, e]}));
    // The document's fill can be the tile, and a design painted with the tile that draws it is refused.
    run(s, "paint.setFill", json!({"color": "#000000"}));
    run(s, "graph.design", json!({"new": "Bar"}));
}

/// Put `art` into the first pattern of `d` with Size Tile to Art on, the tile `margin` larger on each side than fits it.
fn size_first_tile_to(d: &mut Document, art: Arc<Node>, margin: f64) {
    let mut def = d.patterns[0].clone();
    def.art = vec![art];
    def.size_tile_to_art = true;
    def.fit_tile_to_art(d);
    def.tile = def.tile.inflate(margin, margin);
    d.patterns[0] = def;
}

/// A tile that shows a symbol with a graph in it is found again after the document made the graph's design anew,
/// which drew the symbol again and fitted the tile to it.
#[test]
fn a_tile_fitted_to_a_symbol_with_a_redrawn_graph_is_reused() {
    let mut source = chart_tile_document();
    source.symbols.push(Symbol { name: "Chart".into(), art: source.patterns[0].art[0].clone(), dynamic: false });
    let instance = Node::new(NodeId(9500), NodeKind::SymbolInstance { symbol: "Chart".into(), xf: Affine::IDENTITY });
    size_first_tile_to(&mut source, Arc::new(instance), 0.0);
    for route in ["paste", "library"] {
        let mut s = session();
        bring_chart_tile(&mut s, &source, route);
        make_a_wide_bar_design(&mut s);
        let own = doc(&s).patterns[0].clone();
        assert!(own.tile.width() > source.patterns[0].tile.width() * 2.0, "{route}: {:?}", own.tile);
        bring_chart_tile(&mut s, &source, route);
        assert_eq!(doc(&s).patterns, [own], "{route}");
        assert_eq!(doc(&s).symbols.len(), 1, "{route}");
    }
}

/// Type can have another size in the fonts another document was measured in, so a tile of the same type that fits it
/// here is used for one with another rectangle. The same path with another rectangle, drawn by the tile or by a symbol
/// it shows, is another tile.
#[test]
fn a_fitted_tile_of_type_is_reused_for_one_with_another_rectangle() {
    let square = Node::path(NodeId(2000), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    let symbol = Symbol { name: "Square".into(), art: Arc::new(square.clone()), dynamic: false };
    let instance = Node::new(NodeId(2001), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    for (art, tiles) in [(node(2000, type_object(NARROW)), 1), (Arc::new(square), 2), (Arc::new(instance), 2)] {
        let mut source = chart_tile_document();
        source.symbols.push(symbol.clone());
        size_first_tile_to(&mut source, art, 0.0);
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.symbols.push(symbol.clone());
        d.patterns = source.patterns.clone();
        lay_out_again(&mut s);
        let art = source.patterns[0].art[0].clone();
        size_first_tile_to(&mut source, art, 5.0);
        let known = cmd::patternlib::existing_pattern(doc(&s), &source, "Chart tile");
        assert_eq!(known.is_some(), tiles == 1, "as a library pattern, {tiles}");
        assert_eq!(cmd::patternlib::has_candidate(doc(&s), &source, "Chart tile"), tiles == 1, "{tiles}");
        bring_chart_tile(&mut s, &source, "paste");
        assert_eq!(doc(&s).patterns.len(), tiles);
        assert_eq!(doc(&s).symbols.len(), 1);
    }
}

/// A paste paints with the tile of the copied rectangle before one of the same type that the document fitted to it.
#[test]
fn a_tile_with_the_copied_rectangle_is_reused_before_a_fitted_one() {
    let mut source = chart_tile_document();
    size_first_tile_to(&mut source, node(2000, type_object(NARROW)), 0.0);
    let fitted = source.patterns[0].clone();
    size_first_tile_to(&mut source, fitted.art[0].clone(), 5.0);
    let copied = PatternDef { name: "Chart tile 2".into(), ..source.patterns[0].clone() };
    let mut s = session();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).patterns = vec![fitted, copied];
    lay_out_again(&mut s);
    let known = cmd::patternlib::existing_pattern(doc(&s), &source, "Chart tile");
    assert_eq!(known.as_deref(), Some("Chart tile 2"), "as a library pattern");
    bring_chart_tile(&mut s, &source, "paste");
    assert_eq!(doc(&s).patterns.len(), 2);
    assert_eq!(patterns_painted(&s), ["Chart tile 2"]);
}

/// The patterns that the objects in the layers are painted with.
fn patterns_painted(s: &Session) -> Vec<String> {
    let mut painted = vec![];
    doc(s).walk(|n| {
        painted.extend(n.appearance.items.iter().filter_map(|it| match it.paint() {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    painted
}

/// The same for a tile of type set in a character style that paints with the tile's own pattern. A document can hold
/// that loop, and none of symbols and patterns that draw each other.
#[test]
fn a_loop_with_the_copied_rectangle_is_reused_before_a_fitted_one() {
    let accent = |name: &str, pattern: &str| {
        let fill = serde_json::to_value(vectorcraft_doc::pattern::pattern_paint(pattern)).unwrap();
        TextStyleDef::new(name, serde_json::Map::from_iter([("fill".to_string(), fill)]))
    };
    let set_in = |style: &str| {
        let mut t = type_object(NARROW);
        t.runs[0].style.style_name = Some(style.into());
        node(2001, t)
    };
    let mut source = chart_tile_document();
    source.char_styles = vec![accent("Accent", "Chart tile")].into();
    size_first_tile_to(&mut source, set_in("Accent"), 0.0);
    let fitted = source.patterns[0].clone();
    size_first_tile_to(&mut source, set_in("Accent"), 5.0);
    let copied = PatternDef { name: "Chart tile 2".into(), art: vec![set_in("Accent 2")], ..source.patterns[0].clone() };
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.patterns = vec![fitted, copied];
    d.char_styles = vec![accent("Accent", "Chart tile"), accent("Accent 2", "Chart tile 2")].into();
    lay_out_again(&mut s);
    let styles = doc(&s).char_styles.clone();
    bring_chart_tile(&mut s, &source, "paste");
    assert_eq!(doc(&s).patterns.len(), 2);
    assert_eq!(doc(&s).char_styles, styles);
    assert_eq!(patterns_painted(&s), ["Chart tile 2"]);
}

/// Measuring type again fits the tiles that fitted it, in a tile's own art and in a symbol the tile shows. A tile
/// that had another rectangle, as one of a file made with other fonts can, keeps it.
#[test]
fn measuring_type_again_fits_the_tiles_that_fitted_it() {
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.symbols.push(Symbol { name: "Label".into(), art: node(2100, type_object(NARROW)), dynamic: false });
    let instance = Node::new(NodeId(2200), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
    for (name, art) in [("Type", node(2000, type_object(NARROW))), ("Symbol", Arc::new(instance))] {
        let mut def = PatternDef::new(name, vec![art]);
        def.size_tile_to_art = true;
        def.fit_tile_to_art(d);
        let other = PatternDef { name: format!("{name}, other"), tile: def.tile.inflate(5.0, 5.0), ..def.clone() };
        d.patterns.extend([def, other]);
    }
    let before: Vec<Rect> = d.patterns.iter().map(|p| p.tile).collect();
    lay_out_again(&mut s);
    let d = doc(&s);
    let now: Vec<Rect> = d.patterns.iter().map(|p| p.tile).collect();
    let fitted: Vec<Rect> = d
        .patterns
        .iter()
        .map(|p| {
            let mut p = p.clone();
            p.fit_tile_to_art(d);
            p.tile
        })
        .collect();
    assert!(fitted[0].width() < before[0].width() * 0.8, "the estimate {:?} is wider than the type {:?}", before[0], fitted[0]);
    assert!(fitted[2].width() < before[2].width() * 0.8, "the estimate {:?} is wider than the type {:?}", before[2], fitted[2]);
    assert_eq!(now, [fitted[0], before[1], fitted[2], before[3]]);
}

/// The pattern that canceling pattern editing brings back fits a symbol whose type was measured again during the
/// editing, also when Size Tile to Art was turned off there and no other pattern has it on.
#[test]
fn canceling_pattern_editing_brings_back_a_tile_that_fits_type_measured_again() {
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.symbols.push(Symbol { name: "Label".into(), art: node(2100, type_object(NARROW)), dynamic: false });
    let instance = Node::new(NodeId(2200), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
    let mut def = PatternDef::new("Labels", vec![Arc::new(instance)]);
    def.size_tile_to_art = true;
    def.fit_tile_to_art(d);
    let before = def.tile;
    d.patterns.push(def);
    run(&mut s, "object.pattern.edit", json!({"name": "Labels"}));
    run(&mut s, "pattern.options", json!({"name": "Labels", "sizeTileToArt": false}));
    lay_out_again(&mut s);
    run(&mut s, "object.pattern.cancel", json!({}));
    let now = doc(&s).pattern("Labels").unwrap();
    let mut fitted = now.clone();
    fitted.fit_tile_to_art(doc(&s));
    assert!(now.size_tile_to_art);
    assert!(now.tile.width() < before.width() * 0.8, "the estimate {before:?} is wider than the type {:?}", now.tile);
    assert_eq!(now.tile, fitted.tile);
}

/// The copied tile follows its type too when that is measured in fonts that changed since it was copied.
#[test]
fn a_copied_tile_fits_its_type_once_that_is_measured_again() {
    let mut source = chart_tile_document();
    let mut wide = type_object(NARROW);
    wide.cached_bounds = Some(Rect::new(0.0, -20.0, 900.0, 10.0));
    size_first_tile_to(&mut source, node(2000, wide), 0.0);
    let mut s = session();
    s.clipboard = Clipboard::from_document(&source);
    s.clipboard.type_measured.set(u64::MAX);
    s.poll_fonts();
    let now = &s.clipboard.patterns[0];
    assert!(now.tile.width() < 450.0, "{:?}", now.tile);
    let mut fitted = now.clone();
    fitted.fit_tile_to_art(&source);
    assert_eq!(now.tile, fitted.tile);
}

/// A tile sized to its art that came in before is found again after the document made its design anew, which
/// drew the tile's graph again and fitted the tile to it.
#[test]
fn a_tile_fitted_to_its_redrawn_graph_is_reused() {
    let mut source = chart_tile_document();
    let mut tile = source.patterns[0].clone();
    tile.size_tile_to_art = true;
    tile.fit_tile_to_art(&source);
    source.patterns[0] = tile;
    for route in ["paste", "library"] {
        let mut s = session();
        bring_chart_tile(&mut s, &source, route);
        make_a_wide_bar_design(&mut s);
        let own = doc(&s).patterns[0].clone();
        assert!(own.tile.width() > source.patterns[0].tile.width() * 2.0, "{route}: {:?}", own.tile);
        bring_chart_tile(&mut s, &source, route);
        assert_eq!(doc(&s).patterns, [own], "{route}");
    }
}

/// A tile sized to its art that came in keeps the rectangle it was copied with, so the same art with another
/// rectangle comes in as a tile of its own.
#[test]
fn a_tile_that_does_not_fit_its_redrawn_graph_is_reused_only_with_its_rectangle() {
    let [near, wide] = [5.0, 10.0].map(|margin| {
        let mut source = chart_tile_document();
        let mut tile = source.patterns[0].clone();
        tile.size_tile_to_art = true;
        tile.fit_tile_to_art(&source);
        tile.tile = tile.tile.inflate(margin, margin);
        source.patterns[0] = tile;
        source
    });
    for route in ["paste", "library"] {
        let mut s = session();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(2));
        for source in [&near, &wide, &near, &wide] {
            bring_chart_tile(&mut s, source, route);
        }
        let tiles: Vec<_> = doc(&s).patterns.iter().map(|p| (p.name.as_str(), p.tile)).collect();
        assert_eq!(tiles, [("Chart tile", near.patterns[0].tile), ("Chart tile 2", wide.patterns[0].tile)], "{route}");
    }
}

/// A paste within one document paints with its tile, also after the design of the tile's graph changed.
#[test]
fn a_paste_within_one_document_reuses_a_tile_with_a_graph() {
    let mut s = session();
    *Arc::make_mut(&mut s.doc_mut().unwrap().doc) = chart_tile_document();
    run(&mut s, "select.set", json!({"ids": [9000]}));
    run(&mut s, "edit.copy", json!({}));
    for parts in [1, 2] {
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs = vec![bar_design(parts)];
        run(&mut s, "edit.pasteInPlace", json!({}));
        assert_eq!(chart_tiles(&s), [("Chart tile".to_string(), 1)], "{parts}");
    }
}

/// The design that the clipboard has for the tile's graph shows a symbol that is painted with the tile.
/// The document has another design of that name, which doesn't, so the two are no loop and the
/// document's tile is used.
#[test]
fn a_design_the_document_does_not_take_leaves_its_tile_in_use() {
    let mut source = chart_tile_document();
    // The saved graph has no columns, so only its design names what they show.
    Arc::make_mut(&mut source.patterns[0].art[0]).children_mut().unwrap().retain(|n| n.extras().series_index.is_none());
    let mut s = session();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(2));
    bring_chart_tile(&mut s, &source, "paste");
    assert_eq!(chart_tiles(&s), [("Chart tile".to_string(), 2)]);
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Chart tile"));
    let badge = Node::path(NodeId(9100), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
    source.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(badge), dynamic: false });
    let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
    source.graph_designs = vec![GraphDesign { name: "Bar".into(), art: Arc::new(instance(3000)) }];
    source.insert(Some(source.layers[0].id), 0, instance(9001)).unwrap();
    bring_chart_tile(&mut s, &source, "paste");
    assert_eq!(chart_tiles(&s), [("Chart tile".to_string(), 2)]);
    assert_eq!(doc(&s).symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Badge"]);
}

/// A symbol whose type wraps around a graph comes into a document with another design of that name:
/// the type wraps around the graph as the document's design draws it, and the symbol comes in once.
#[test]
fn an_added_symbols_type_wraps_around_its_graph_drawn_with_the_documents_design() {
    let (mut source, mut graph) = bar_graph();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let art = Arc::new(Node::group(NodeId(9300), vec![wrapped_art(9200).remove(0), graph]));
    source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
    source.insert(Some(source.layers[0].id), 0, (*node(9000, showing(type_object("Chart"), "Chart"))).clone()).unwrap();
    for route in ["paste", "library"] {
        let mut s = session();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(2));
        let bytes = vectorcraft_format::save_file(&source);
        let lib = run(&mut s, "symbol.loadLibrary", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Charts.vectorcraft"}));
        for _ in 0..2 {
            if route == "paste" {
                s.clipboard = Clipboard::from_document(&source);
                run(&mut s, "edit.pasteInPlace", json!({}));
            } else {
                run(&mut s, "symbol.addFromLibrary", json!({"library": lib["library"], "name": "Chart"}));
            }
            assert_eq!(doc(&s).symbols.len(), 1, "{route}");
        }
        let art = doc(&s).symbols[0].art.children().unwrap();
        assert_eq!(column_parts(&art[1]), 2, "{route}");
        let mut expected = Document::new(200.0, 200.0);
        expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
        vectorcraft_doc::text::resolve_wrap(None, &mut expected);
        assert!(!text_of(&art[0]).wrap.is_empty(), "{route}");
        assert_eq!(text_of(&art[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap, "{route}");
    }
}

/// Type in the art of the document's own symbols, pattern tiles and brushes wraps around a graph there as a new design
/// draws it.
#[test]
fn stored_type_wraps_around_a_graph_that_a_new_design_draws_again() {
    let mut s = session();
    let (mut source, mut graph) = bar_graph();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let art = Arc::new(Node::group(NodeId(9300), vec![wrapped_art(9200).remove(0), graph]));
    let art = vectorcraft_doc::text::resolve_symbol_wrap(&art, true, |_| {}).unwrap();
    source.graph_designs.clear();
    source.patterns.push(PatternDef::new("Chart tile", art.children().unwrap().clone()));
    let brush = vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art: (*art).clone(), ..Default::default() });
    vectorcraft_brush::append(&mut source, &[vectorcraft_brush::Brush { name: "Chart".into(), kind: brush }]);
    source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
    *Arc::make_mut(&mut s.doc_mut().unwrap().doc) = source;
    let stored = |s: &Session| [doc(s).symbols[0].art.children().unwrap().clone(), doc(s).patterns[0].art.clone()];
    let in_brush = |s: &Session| vectorcraft_brush::find(doc(s), "Chart").unwrap().art()[0].children().unwrap().clone();
    let (was, was_in_brush) = (stored(&s), in_brush(&s));

    // The second rectangle reaches past the column to its right.
    let mut ids = vec![];
    for x in [0, 6] {
        ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 0, "width": 4, "height": 20}))["id"].clone());
    }
    run(&mut s, "select.set", json!({"ids": ids}));
    run(&mut s, "graph.design", json!({"new": "Bar"}));
    for (was, art) in was.iter().zip(&stored(&s)) {
        assert_eq!(column_parts(&art[1]), 2);
        let mut expected = Document::new(200.0, 200.0);
        expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.clone()))];
        vectorcraft_doc::text::resolve_wrap(None, &mut expected);
        assert_ne!(text_of(&art[0]).wrap, text_of(&was[0]).wrap);
        assert_eq!(text_of(&art[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap);
    }
    // A brush does not store the measured bounds of the labels, so its shapes are compared with those in the symbol.
    let (brush, [symbol, _]) = (in_brush(&s), stored(&s));
    assert_eq!(column_parts(&brush[1]), 2);
    assert_ne!(text_of(&brush[0]).wrap, text_of(&was_in_brush[0]).wrap);
    let outlines = |art: &[Arc<Node>]| -> Vec<Rect> { text_of(&art[0]).wrap.iter().map(|shape| shape.path.bounds().unwrap()).collect() };
    let (shown, drawn) = (outlines(&brush), outlines(&symbol));
    assert!(!shown.is_empty());
    assert_eq!(shown.len(), drawn.len());
    for (a, b) in shown.iter().zip(&drawn) {
        let apart = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().fold(0.0, |most: f64, by| most.max(by.abs()));
        assert!(apart < 1e-3, "{a:?} in the brush, {b:?} in the symbol");
    }
}

/// A radar graph with no category names and no legend is made only of paths, whose outline the document's
/// design changes.
#[test]
fn an_added_symbols_type_wraps_around_a_redrawn_graph_of_paths_only() {
    let mut s = session();
    let graph = json!({"type": "radar", "x": 20, "y": 20, "width": 100, "height": 80, "rows": [[4], [6], [8]]});
    let id = run(&mut s, "graph.create", graph)["id"].as_u64().unwrap();
    run(&mut s, "graph.setType", json!({"id": id, "legend": false, "connectPoints": false}));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(1));
    run(&mut s, "graph.marker", json!({"id": id, "design": "Bar"}));
    let mut source = doc(&s).clone();
    let mut graph = source.remove(NodeId(id)).unwrap();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let art = Arc::new(Node::group(NodeId(9300), vec![wrapped_art(9200).remove(0), graph]));
    let art = vectorcraft_doc::text::resolve_symbol_wrap(&art, true, |_| {}).unwrap();
    let source_wrap = text_of(&art.children().unwrap()[0]).wrap.clone();
    assert!(!source_wrap.is_empty());
    source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
    source.insert(Some(source.layers[0].id), 0, (*node(9000, showing(type_object("Chart"), "Chart"))).clone()).unwrap();

    let mut s = session();
    // The first path fills the marker box, and the second extends the wrap outline to its right.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(2));
    s.clipboard = Clipboard::from_document(&source);
    run(&mut s, "edit.pasteInPlace", json!({}));
    let art = doc(&s).symbols[0].art.children().unwrap();
    art[1].walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(first_column(&art[1]).children().unwrap().len(), 2);

    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    let wrap = &text_of(&art[0]).wrap;
    assert_eq!(*wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap);
    assert!(!wrap.is_empty());
    assert_ne!(*wrap, source_wrap);
}

/// A paste brings a tile past the wrap limit and a symbol whose graph is drawn again: the type in the
/// symbol is wrapped first, and only the tile keeps its shapes.
#[test]
fn a_pasted_tile_past_the_wrap_limit_leaves_a_redrawn_symbol_wrapped() {
    let (mut source, mut graph) = bar_graph();
    Arc::make_mut(&mut graph).extras_mut().wrap = Some(TextWrap::default());
    let art = Arc::new(Node::group(NodeId(9300), vec![wrapped_art(9200).remove(0), graph]));
    source.symbols.push(Symbol { name: "Chart".into(), art, dynamic: false });
    source.patterns.push(PatternDef::new("Heavy", art_past_the_wrap_limit()));
    let mut appearance = Appearance::default_art();
    appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Heavy"));
    let layer = source.layers[0].id;
    source.insert(Some(layer), 0, Node::path(NodeId(9001), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), appearance)).unwrap();
    source.insert(Some(layer), 0, (*node(9000, showing(type_object("Chart"), "Chart"))).clone()).unwrap();
    let mut s = session();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.push(bar_design(2));
    s.clipboard = Clipboard::from_document(&source);
    let reply = run(&mut s, "edit.pasteInPlace", json!({}));
    let warnings = reply["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("Text Wrap"))).count(), 1, "{reply}");
    assert_eq!(text_of(&doc(&s).patterns[0].art[0]).wrap[0].path.bounds().unwrap().width(), STORED);
    let art = doc(&s).symbols[0].art.children().unwrap();
    assert_eq!(column_parts(&art[1]), 2);
    let mut expected = Document::new(200.0, 200.0);
    expected.layers = vec![Arc::new(Node::group(NodeId(9999), art.to_vec()))];
    vectorcraft_doc::text::resolve_wrap(None, &mut expected);
    assert!(!text_of(&art[0]).wrap.is_empty());
    assert_eq!(text_of(&art[0]).wrap, text_of(&expected.layers[0].children().unwrap()[0]).wrap);
}

/// Inline graphs reserve label space in the composite fonts imported with the text.
#[test]
fn library_inline_graphs_measure_labels_in_the_imported_composite_font() {
    let mut s = session();
    let clip = graph_with_saved_wrap(&mut s);
    let mut source = clip.document_in(doc(&s).color_mode);
    let mut font = vectorcraft_doc::CompositeFont::new("Wide graph labels", "sans-serif", "Regular");
    font.parts.numerals.h_scale = 400.0;
    source.composite_fonts = vec![font].into();
    let id = source.layers[0].children().unwrap()[0].id;
    let mut graph = source.remove(id).unwrap();
    let values = CharStyle { font_family: "Wide graph labels".into(), ..Default::default() };
    Arc::make_mut(&mut graph).extras_mut().graph.as_deref_mut().unwrap().label_styles.values = Some(values);
    source.symbols.push(Symbol { name: "Chart".into(), art: graph, dynamic: false });
    source.insert(Some(source.layers[0].id), 0, (*node(9000, showing(type_object("Chart"), "Chart"))).clone()).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&source, false));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.insert(Some(d.layers[0].id), 0, (*node(9100, type_object("Target"))).clone()).unwrap();
    run(&mut s, "library.use", json!({"kind": "text", "place": "inline", "id": 9100, "recorded": {"data": data}}));
    let mut expected = doc(&s).clone();
    assert_eq!(expected.composite_fonts.len(), 1);
    let before = first_column(&expected.symbols.iter().find(|s| s.name == "Chart").unwrap().art).geometric_bounds();
    let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&expected.composite_fonts);
    cmd::graph::redraw_symbols_with_designs(&mut expected, &["Chart".into()].into(), &["Bar".into()].into());
    let after = first_column(&expected.symbols.iter().find(|s| s.name == "Chart").unwrap().art).geometric_bounds();
    assert!(before.is_some());
    assert_eq!(before, after, "redrawing in the imported font keeps the plot placement");
}

#[test]
fn clipboard_font_refresh_keeps_the_warning_for_layers_past_the_wrap_limit() {
    if !crate::tests::in_own_process("tests::library_type::clipboard_font_refresh_keeps_the_warning_for_layers_past_the_wrap_limit") {
        return;
    }
    let mut s = session();
    let mut source = Document::new(200.0, 200.0);
    source.layers = vec![Arc::new(Node::group(NodeId(9999), art_past_the_wrap_limit()))];
    for art in &mut source.layers {
        crate::session::remeasure_tree(art);
    }
    s.clipboard = Clipboard::from_document(&source);
    s.clipboard.read_warnings.push(cmd::textwrap::KEPT_SHAPES.into());
    for _ in 0..2 {
        run(&mut s, "text.rescanFonts", json!({}));
        assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES).count(), 1);
    }
    let mut smaller = s.clipboard.measuring_document();
    smaller.layers = vec![Arc::new(Node::group(NodeId(9999), wrapped_art(1001)))];
    for art in &mut smaller.layers {
        crate::session::remeasure_tree(art);
    }
    s.clipboard = s.clipboard.with_type_of(smaller);
    for _ in 0..3 {
        run(&mut s, "text.rescanFonts", json!({}));
        assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES).count(), 1);
    }
    assert_new_copy_clears_wrap_warning(&mut s);
}

/// Area type in the layers that keeps its stored wrap shapes when the fonts change, because wrapping it again
/// takes too much work, gives a warning once: in the reply of Refresh Font List, or for the status bar when
/// the document is laid out by itself. Type that is wrapped again gives none.
#[test]
fn layers_past_the_wrap_limit_warn_when_the_fonts_change() {
    if !crate::tests::in_own_process("tests::library_type::layers_past_the_wrap_limit_warn_when_the_fonts_change") {
        return;
    }
    for (art, warning) in [(art_past_the_wrap_limit(), Some(cmd::textwrap::KEPT_SHAPES)), (wrapped_art(1000), None)] {
        for by_command in [true, false] {
            let mut s = session();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().clone_from(&art);
            d.drop_lookup_cache();
            d.type_measured.set(0);
            let mut given = || {
                if by_command {
                    let reply = run(&mut s, "text.rescanFonts", json!({}));
                    assert!(reply.get("warningDetails").is_none(), "{reply}");
                    reply["warning"].as_str().map(String::from)
                } else {
                    assert_eq!(s.poll_fonts_with_warning().1, None, "no selection was lost");
                    s.take_type_wrap_warning().map(String::from)
                }
            };
            assert_eq!([given(), given()], [warning.map(String::from), None], "by command: {by_command}");
            let shown = text_of(&doc(&s).layers[0].children().unwrap()[0]).wrap[0].path.bounds().unwrap().width();
            assert_eq!(shown < STORED - 1.0, warning.is_none(), "by command: {by_command}");
        }
    }
}

/// A warning about kept wrap shapes waits while other type changes. It goes once the type is wrapped again,
/// and with the art when a Revert replaces the document, unless the batch of the Revert fails.
#[test]
fn a_wrap_warning_waits_until_its_shapes_or_its_document_change() {
    if !crate::tests::in_own_process("tests::library_type::a_wrap_warning_waits_until_its_shapes_or_its_document_change") {
        return;
    }
    let pending = || {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().clone_from(&art_past_the_wrap_limit());
        d.drop_lookup_cache();
        d.type_measured.set(0);
        assert_eq!(s.poll_fonts_with_warning().1, None, "no selection was lost");
        s
    };
    // Measures the document again with `art` on a second layer or, with `replace`, on the first.
    let measure_with = |s: &mut Session, art: Vec<Arc<Node>>, replace: bool| {
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if !replace {
            d.layers.push(Arc::new(Node::layer(NodeId(5000), "Label", vectorcraft_doc::LayerColor::Preset(1))));
        }
        Arc::make_mut(&mut d.layers[usize::from(!replace)]).children_mut().unwrap().clone_from(&art);
        d.drop_lookup_cache();
        d.type_measured.set(0);
        let before = s.doc().unwrap().doc.clone();
        s.poll_fonts_with_warning();
        assert!(!Arc::ptr_eq(&before.layers[usize::from(!replace)], &s.doc().unwrap().doc.layers[usize::from(!replace)]), "CONTROL: measured");
    };
    let kept = Some(cmd::textwrap::KEPT_SHAPES);
    let mut s = pending();
    measure_with(&mut s, vec![node(5001, type_object(NARROW))], false);
    assert_eq!([s.take_type_wrap_warning(), s.take_type_wrap_warning()], [kept, None], "other type changed");

    let mut s = pending();
    measure_with(&mut s, wrapped_art(1000), true);
    assert_eq!(s.take_type_wrap_warning(), None, "the type is wrapped again");

    let folder = vectorcraft_testkit::TempDir::new("wrap-warning-revert");
    let path = folder.join("saved.vectorcraft").to_string_lossy().into_owned();
    run(&mut session(), "document.save", json!({"path": path}));
    for (fails, warning) in [(false, None), (true, kept)] {
        let mut s = pending();
        s.doc_mut().unwrap().path = Some(path.clone());
        let last = if fails { json!({"command": "shape.rectangle", "params": {"width": "wide"}}) } else { json!({"command": "select.none"}) };
        let batch = s.execute("command.batch", &json!({"commands": [{"command": "file.revert"}, last]}));
        assert_eq!(batch.is_err(), fails, "{batch:?}");
        assert_eq!(batch.unwrap_or_default()["warning"], Value::Null, "fails: {fails}");
        assert_eq!(s.take_type_wrap_warning(), warning, "fails: {fails}");
    }
}

#[test]
fn added_wrap_without_inline_art_leaves_unrelated_symbol_type_unmeasured() {
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { name: "Unrelated".into(), art: node(8000, showing(type_object("Unrelated"), "Missing")), dynamic: false });
    d.patterns.push(PatternDef::new("Card", wrapped_art(1001)));
    for art in &mut d.patterns[0].art {
        crate::session::remeasure_tree(art);
    }
    MEASURED.with_borrow_mut(Vec::clear);
    cmd::textwrap::AddedWrap::new().resolve(&mut d, |d, visit| {
        for art in &mut d.patterns[0].art {
            visit(art);
        }
    });
    assert!(!MEASURED.take().iter().any(|text| text.contains("Unrelated")));
    assert_wraps_now(&d.patterns[0].art);
}

#[test]
fn clipboard_font_refresh_keeps_warnings_for_unchanged_oversized_definitions() {
    if !crate::tests::in_own_process("tests::library_type::clipboard_font_refresh_keeps_warnings_for_unchanged_oversized_definitions") {
        return;
    }
    for kind in ["symbol", "pattern", "design"] {
        let mut s = session();
        let mut source = Document::new(200.0, 200.0);
        let mut label = node(9000, type_object("Clipboard label"));
        crate::session::remeasure_tree(&mut label);
        source.insert(Some(source.layers[0].id), 0, (*label).clone()).unwrap();
        let mut art = Arc::new(Node::group(NodeId(1000), art_past_the_wrap_limit()));
        crate::session::remeasure_tree(&mut art);
        match kind {
            "symbol" => source.symbols.push(Symbol { name: "Heavy".into(), art, dynamic: false }),
            "pattern" => source.patterns.push(PatternDef::new("Heavy", art.children().unwrap().to_vec())),
            _ => source.graph_designs.push(GraphDesign { name: "Heavy".into(), art }),
        }
        s.clipboard = Clipboard::from_document(&source);
        s.clipboard.read_warnings.push(cmd::textwrap::KEPT_SHAPES.into());
        for _ in 0..2 {
            run(&mut s, "text.rescanFonts", json!({}));
            assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES).count(), 1, "{kind}");
        }
        let mut smaller = s.clipboard.measuring_document();
        smaller.symbols.clear();
        smaller.patterns.clear();
        smaller.graph_designs.clear();
        s.clipboard = s.clipboard.with_type_of(smaller);
        for _ in 0..3 {
            run(&mut s, "text.rescanFonts", json!({}));
            assert_eq!(s.clipboard.read_warnings.iter().filter(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES).count(), 1, "{kind}");
        }
        assert_new_copy_clears_wrap_warning(&mut s);
    }
}

fn assert_new_copy_clears_wrap_warning(s: &mut Session) {
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.insert(Some(d.layers[0].id), 0, (*node(99000, type_object("New clipboard text"))).clone()).unwrap();
    run(s, "select.set", json!({"ids": [99000]}));
    run(s, "edit.copy", json!({}));
    assert!(!s.clipboard.read_warnings.iter().any(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES));
    run(s, "text.rescanFonts", json!({}));
    assert!(!s.clipboard.read_warnings.iter().any(|w| w.as_str() == cmd::textwrap::KEPT_SHAPES));
}
