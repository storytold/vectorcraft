//! Type copied out of a document whose font names are still as its file gave them
//! ([`Document::unresolved_fonts`]): the copy gets the fonts, and the document keeps the names.

use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, CompositeFont, TextObject, TextRun};

use crate::cmd::clipboard::Clipboard;
use crate::*;

/// The PostScript names of two bundled fonts, each with the family and style it stands for.
const SEMIBOLD: (&str, (&str, &str)) = ("SourceSans3-Semibold", ("Source Sans 3", "Semibold"));
const ITALIC: (&str, (&str, &str)) = ("SourceSans3-It", ("Source Sans 3", "Italic"));

/// `text` in the font named `name`, in the style `style`.
fn run(text: &str, name: &str, style: &str) -> TextRun {
    TextRun::new(text, CharStyle { font_family: name.into(), font_style: style.into(), ..Default::default() })
}

/// A document with one selected type object, and an interaction open in it, which holds back looking
/// up font names. The type is in the two fonts by the names of a file, and at its end in one of
/// those names with a style that is not to be looked up.
fn held() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = NodeId(s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Held"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.begin_interaction("Fill Color").unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not type") };
    t.runs = vec![run("One ", SEMIBOLD.0, "Regular"), run("two ", ITALIC.0, "Regular"), run("three", SEMIBOLD.0, "Bold")];
    doc.unresolved_fonts = [SEMIBOLD.0, ITALIC.0].map(|name| (name.to_string(), "Regular".to_string())).into();
    (s, id)
}

/// The family and style of each run.
fn fonts(runs: &[TextRun]) -> Vec<(&str, &str)> {
    runs.iter().map(|r| (r.style.font_family.as_str(), r.style.font_style.as_str())).collect()
}

/// Type object `n`.
fn type_in(n: &NodeKind) -> &TextObject {
    let NodeKind::Text(t) = n else { panic!("not type") };
    t
}

#[test]
fn objects_copied_while_an_interaction_is_open_have_their_fonts() {
    let (mut s, id) = held();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(fonts(&type_in(&s.clipboard.nodes[0].kind).runs), [SEMIBOLD.1, ITALIC.1, (SEMIBOLD.0, "Bold")]);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.unresolved_fonts.len(), 2, "the open document still has its names to look up");
    assert_eq!(type_in(&doc.node(id).unwrap().kind).runs[0].style.font_family, SEMIBOLD.0);
    assert!(s.in_interaction());

    // The copy has the bounds of its fonts, not those of the document's type. It is laid out in the
    // composite fonts copied with it (none), not in those that another test of the process registered.
    let copied = type_in(&s.clipboard.nodes[0].kind);
    let db = vectorcraft_text::FontDb::global();
    let laid_out = {
        let _fonts = db.lend_document_composite_fonts(&s.clipboard.composite_fonts);
        vectorcraft_text::layout(db, copied)
    };
    assert_eq!(copied.cached_bounds, Some(laid_out.bounds));
    assert_ne!(copied.cached_bounds, type_in(&s.doc().unwrap().doc.node(id).unwrap().kind).cached_bounds);
}

/// Its composite font has the name of the default font, so it runs in a process of its own: the font
/// database would set the type of the tests beside it in that font.
#[test]
fn copied_type_carries_and_uses_the_composite_font_of_the_resolved_family() {
    if !super::in_own_process("tests::unresolved_fonts::copied_type_carries_and_uses_the_composite_font_of_the_resolved_family") {
        return;
    }
    let (mut s, _) = held();
    let (family, _) = SEMIBOLD.1;
    let mut font = CompositeFont::new(family, "JetBrains Mono", "Regular");
    font.parts.roman.size = 200.0;
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).composite_fonts.push(font.clone());

    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(s.clipboard.composite_fonts, [font]);
    let copied = type_in(&s.clipboard.nodes[0].kind);
    assert_eq!(fonts(&copied.runs)[0], SEMIBOLD.1);

    let db = vectorcraft_text::FontDb::global();
    let plain = {
        let _fonts = db.lend_document_composite_fonts(&[]);
        vectorcraft_text::layout(db, copied).bounds
    };
    let _fonts = db.lend_document_composite_fonts(&s.clipboard.composite_fonts);
    let composite = vectorcraft_text::layout(db, copied).bounds;
    assert!(composite.width() > plain.width());
    assert_eq!(copied.cached_bounds, Some(composite));
}

#[test]
fn characters_copied_from_type_have_their_fonts() {
    let (s, id) = held();
    let clip = Clipboard::of_type(s.doc().unwrap(), id, Some(0..8)).unwrap();
    assert_eq!(fonts(&type_in(&clip.nodes[0].kind).runs), [SEMIBOLD.1, ITALIC.1]);
    assert_eq!(fonts(&clip.type_range.unwrap().runs), [SEMIBOLD.1, ITALIC.1], "for a paste into type");
}

/// Type in the art of a symbol goes with the instance that is copied.
#[test]
fn a_copied_symbol_has_the_fonts_of_its_type() {
    let (mut s, id) = held();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = Arc::new(doc.node(id).unwrap().clone());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
    doc.node_mut(id).unwrap().kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Default::default() };
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(fonts(&type_in(&s.clipboard.symbols[0].art.kind).runs)[..2], [SEMIBOLD.1, ITALIC.1]);
}

/// Its composite font has the name of the default font, so it runs in a process of its own.
#[test]
fn a_copied_scatter_brush_has_the_fonts_of_its_type() {
    if !super::in_own_process("tests::unresolved_fonts::a_copied_scatter_brush_has_the_fonts_of_its_type") {
        return;
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let text = s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Lettering"})).unwrap()["id"].as_u64().unwrap();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Lettering", "ids": [text]})).unwrap();
    let stroke = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 80, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("brush.apply", &json!({"name": "Lettering", "ids": [stroke]})).unwrap();
    s.execute("select.set", &json!({"ids": [stroke]})).unwrap();
    s.begin_interaction("Fill Color").unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut brushes = vectorcraft_brush::library(doc);
    let brush = brushes.iter_mut().find(|brush| brush.name == "Lettering").unwrap();
    let vectorcraft_brush::BrushKind::Scatter(scatter) = &mut brush.kind else { panic!("not a scatter brush") };
    let NodeKind::Text(t) = &mut scatter.art.kind else { panic!("not type") };
    t.runs = vec![run("Lettering", SEMIBOLD.0, "Regular")];
    vectorcraft_brush::store(doc, &brushes);
    let stored = doc.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap().as_array_mut().unwrap();
    let entry = stored.iter_mut().find(|entry| entry["name"] == "Lettering").unwrap();
    let future_art_data = json!({"enabled": true});
    entry["art"]["futureArtData"] = future_art_data.clone();
    doc.unresolved_fonts.insert((SEMIBOLD.0.into(), "Regular".into()));
    let (family, _) = SEMIBOLD.1;
    let mut font = CompositeFont::new(family, "JetBrains Mono", "Regular");
    font.parts.roman.size = 200.0;
    doc.composite_fonts.push(font.clone());

    s.execute("edit.copy", &json!({})).unwrap();
    let brush = s.clipboard.brushes.iter().find(|brush| brush.name == "Lettering").unwrap();
    let vectorcraft_brush::BrushKind::Scatter(scatter) = &brush.kind else { panic!("not a scatter brush") };
    let copied = type_in(&scatter.art.kind);
    assert_eq!(fonts(&copied.runs), [SEMIBOLD.1]);
    assert_eq!(s.clipboard.composite_fonts, [font]);
    let brush = vectorcraft_brush::find(&s.doc().unwrap().doc, "Lettering").unwrap();
    assert_eq!(fonts(&type_in(&brush.art()[0].kind).runs), [(SEMIBOLD.0, "Regular")]);

    s.commit_interaction().unwrap();
    vectorcraft_text::FontDb::global().wait_for_installed();
    s.doc().unwrap().doc.type_measured.set(0);
    s.poll_fonts();
    let doc = &s.doc().unwrap().doc;
    let brush = vectorcraft_brush::find(doc, "Lettering").unwrap();
    assert!(doc.unresolved_fonts.is_empty());
    assert_eq!(fonts(&type_in(&brush.art()[0].kind).runs), [SEMIBOLD.1]);
    let stored = doc.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap();
    let entry = stored.iter().find(|entry| entry["name"] == "Lettering").unwrap();
    assert_eq!(entry["art"]["futureArtData"], future_art_data);
}

#[test]
fn copied_symbols_pick_the_source_artboard_after_their_type_is_measured() {
    let (mut s, id) = held();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let board = doc.artboards[0].rect;
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not type") };
    t.cached_bounds = t.cached_bounds.map(|b| b + craft_geom::Vec2::new(2.0 * board.width(), 0.0));
    let art = Arc::new(doc.node(id).unwrap().clone());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
    let instance = doc.node_mut(id).unwrap();
    instance.kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Default::default() };
    let stale = doc.node(id).unwrap().visual_bounds_with(&doc.symbol_boxes()).unwrap();
    assert!(doc.artboard_for_bounds(stale).is_none());

    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(s.clipboard.source_artboard, Some(board));
}

/// A text item of a library is measured and stored in the fonts.
#[test]
fn type_added_to_a_library_has_its_fonts() {
    let (mut s, id) = held();
    let mut run = |command: &str, params: Value| s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    run("library.create", json!({"name": "Held"}));
    let item = run("library.add", json!({"kind": "text", "ids": [id.0]}))["name"].clone();
    run("file.new", json!({"width": 400, "height": 300}));
    let placed = run("library.use", json!({"kind": "text", "item": item}))["ids"][0].as_u64().unwrap();
    let t = type_in(&s.doc().unwrap().doc.node(NodeId(placed)).unwrap().kind);
    assert_eq!(fonts(&t.runs)[..2], [SEMIBOLD.1, ITALIC.1]);
}
