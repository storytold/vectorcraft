//! Type in art that comes from a library or another file (symbols, patterns, graphic styles, graph
//! designs, opacity masks, `document.patch`): it is laid out in the same step that adds it, so its
//! bounds are those it has once the whole document is laid out again.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AreaFit, CharStyle, Document, GraphDesign, GraphicStyle, InlineArt, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol,
    TextKind, TextObject, TextRun, TextWrap, WrapShape,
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
    let id = run(s, "graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 150, "height": 120, "rows": [[4], [8]]}))["id"]
        .as_u64()
        .unwrap();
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
