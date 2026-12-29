use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../tests/support/cmd/compositefonts/tests.rs");

/// A document's composite font named like an installed font is kept when the file opens: its type
/// draws in the composite font, a note names it, and a save, a revert and an undo step leave it
/// as it was.
#[test]
fn an_opened_composite_font_keeps_the_name_of_an_installed_font() {
    const NAME: &str = "CF Clash Open";
    let (bytes, id, width) = full_roman_file(NAME);
    let defined = vectorcraft_format::load(&bytes).unwrap().composite_fonts;
    install(NAME);
    let mut s = session();
    let reply = open_bytes(&mut s, &bytes);
    assert_eq!(*s.doc().unwrap().doc.composite_fonts, *defined, "the definition is kept as it was saved");
    let note = format!("{}: {NAME}", super::INSTALLED_NAMES_NOTE);
    assert!(reply["warnings"].as_array().unwrap().iter().any(|w| *w == json!(note)), "{reply}");
    let shown = text(&s, id);
    assert!((shown.cached_bounds.unwrap().width() - width).abs() < 1e-6, "measured in the composite font");
    // "Ab" in JetBrains Mono, not in the installed font (Inter's glyphs).
    let apart = |family: &str| {
        let (ours, theirs) = (advances(&shown), advances(&set_in(&shown, family)));
        (ours[0] - theirs[0]).abs() + (ours[1] - theirs[1]).abs()
    };
    assert!(apart("Inter") > 1e-3, "not drawn in the installed font");
    assert!(apart("JetBrains Mono") < 1e-6, "drawn in the composite font");
    // Saved again, as opened and after an edit.
    s.execute("object.move", &json!({"ids": [id], "dx": 5, "dy": 0})).unwrap();
    let saved = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert_eq!(*saved.composite_fonts, *defined);
    let Some(NodeKind::Text(t)) = saved.node(NodeId(id)).map(|n| &n.kind) else { panic!("text") };
    assert_eq!(t.runs[0].style.font_family, NAME);
    // A document read again in its tab (Revert) keeps it too.
    let index = s.documents().len() - 1;
    assert!(s.replace_document(index, vectorcraft_format::load(&bytes).unwrap()));
    assert_eq!(*s.doc().unwrap().doc.composite_fonts, *defined);
}

/// A document without composite fonts whose type names the installed font keeps drawing it there
/// while the other document is open, and opens without a note.
#[test]
fn a_composite_font_of_an_installed_name_stays_in_its_own_document() {
    const NAME: &str = "CF Clash Apart";
    let (bytes, id, _) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    let plain = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    let plain_file = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let width = text(&s, plain).cached_bounds.unwrap().width();
    open_bytes(&mut s, &bytes);
    let composite = text(&s, id).cached_bounds.unwrap().width();
    assert!((composite - width).abs() > 1e-6, "the composite font draws otherwise than the installed font of its name");
    // Read while the composite font is in use in front.
    let reply = open_bytes(&mut s, &plain_file);
    assert!(!reply.to_string().contains(super::INSTALLED_NAMES_NOTE), "{reply}");
    assert!((text(&s, plain).cached_bounds.unwrap().width() - width).abs() < 1e-6, "drawn in the installed font");
    assert!(vectorcraft_text::FontDb::global().composite_font(NAME).is_none());
}

/// The pages of a PDF that File › Place and `clipboard.importPdf` read, and the SVG that
/// `clipboard.importSvg` reads, are read in the installed fonts they name, also when the front
/// document has a composite font of such a name.
#[test]
fn imported_pages_and_svg_are_read_in_installed_fonts_not_the_front_documents() {
    const NAME: &str = "CF Clash Imported";
    let (bytes, _, _) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": NAME})).unwrap();
    let pdf = vectorcraft_pdf::export(&s.doc().unwrap().doc, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    let opened = vectorcraft_pdf::open_pdf(&pdf, None).unwrap();
    let opts = crate::cmd::fileio::LoadOptions::default();
    // The family of the type read, and the version it names: only a version that the family and
    // style don't lead to.
    let fonts = |doc: &vectorcraft_doc::Document| {
        let mut found = vec![];
        doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                found.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_version.clone())));
            }
        });
        found.dedup();
        found
    };
    let page = || fonts(&crate::cmd::fileio::page_document(&pdf, 0, &opts).unwrap().0);
    let opened_page = || fonts(&crate::cmd::fileio::opened_page_document(&pdf, &opened, 0, &opts).unwrap().0);
    // A clip's type with a clip rule is read as outlines.
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300"><clipPath id="c"><text x="20" y="150" font-size="100" clip-rule="evenodd" font-family="{NAME}">Ab</text></clipPath><rect width="400" height="300" clip-path="url(#c)"/></svg>"##
    );
    let outlines = || {
        let doc = crate::cmd::fileio::import_svg(&svg, None).unwrap().0;
        assert!(fonts(&doc).is_empty(), "CONTROL: the clip is outlines");
        vectorcraft_svg::export(&doc, &vectorcraft_svg::ExportOptions::default())
    };
    let installed = vec![(NAME.to_string(), None)];
    assert_eq!(page(), installed, "CONTROL: read with no composite font of the name");
    let drawn = outlines();
    open_bytes(&mut s, &bytes);
    assert!(vectorcraft_text::FontDb::global().composite_font(NAME).is_some(), "CONTROL: the front document has the composite font");
    assert_eq!(page(), installed);
    assert_eq!(opened_page(), installed);
    assert_eq!(outlines(), drawn);
}

/// The type of a graph design from a file is laid out in the composite font that comes with it,
/// which the fonts in use before the import do not hold.
#[test]
fn a_files_graph_design_is_measured_in_the_composite_font_it_brings() {
    const NAME: &str = "CF File Design";
    let (bytes, id, width) = full_roman_file(NAME);
    let mut src = vectorcraft_format::load(&bytes).unwrap();
    let art = std::sync::Arc::new(src.node(NodeId(id)).unwrap().clone());
    src.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Coin".into(), art });
    let db = vectorcraft_text::FontDb::global();
    let _fonts = db.lend_document_composite_fonts(&[]);
    let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
    crate::cmd::clipboard::resources::import_graph_designs(&src, &mut d, &["Coin".to_string()]).unwrap();
    assert_eq!((d.composite_fonts.len(), d.graph_designs.len()), (1, 1));
    let NodeKind::Text(t) = &d.graph_designs[0].art.kind else { panic!("not text") };
    let without = vectorcraft_text::layout(db, t).bounds.width();
    assert!((without - width).abs() > 1e-6, "CONTROL: without the composite font the type is as wide: {without}");
    let measured = t.cached_bounds.unwrap().width();
    assert!((measured - width).abs() < 1e-6, "{measured} beside {width}");
}

/// The type of a symbol from a file that shows another symbol inline is laid out as the edit ends,
/// in the composite font that comes with it.
#[test]
fn a_files_symbol_with_an_inline_graphic_is_measured_in_the_composite_font_it_brings() {
    const NAME: &str = "CF File Inline";
    let (bytes, id, _) = full_roman_file(NAME);
    let mut src = vectorcraft_format::load(&bytes).unwrap();
    let mut label = src.node(NodeId(id)).unwrap().clone();
    let NodeKind::Text(t) = &mut label.kind else { panic!("not text") };
    let style = t.runs[0].style.clone();
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Bar"), style.clone()));
    let bar = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 60.0, 10.0));
    let bar = vectorcraft_doc::Node::path(NodeId(9000), bar, vectorcraft_doc::Appearance::default_art());
    for (name, art) in [("Bar", bar), ("Label", label)] {
        src.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: std::sync::Arc::new(art), dynamic: false });
    }
    // A design that shows the label inline brings both symbols.
    let mut coin = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "x", style.clone());
    coin.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Label"), style));
    let coin = vectorcraft_doc::Node::new(NodeId(9001), NodeKind::Text(Box::new(coin)));
    src.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Coin".into(), art: std::sync::Arc::new(coin) });

    let mut s = session();
    let db = vectorcraft_text::FontDb::global();
    let _fonts = db.lend_document_composite_fonts(&[]);
    s.edit("Design", |d, _| crate::cmd::clipboard::resources::import_graph_designs(&src, d, &["Coin".to_string()]).map(|_| ((), false))).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.composite_fonts.len(), d.symbols.len()), (1, 2));
    let NodeKind::Text(t) = &d.symbols.iter().find(|x| x.name == "Label").unwrap().art.kind else { panic!("not text") };
    assert_eq!(t.runs.last().unwrap().inline.as_ref().unwrap().bounds, d.inline_art_bounds("Bar"));
    let without = vectorcraft_text::layout(db, t).bounds;
    let _own = db.lend_document_composite_fonts(&d.composite_fonts);
    let with = vectorcraft_text::layout(db, t).bounds;
    assert!((without.width() - with.width()).abs() > 1e-6, "CONTROL: without the composite font the type is as wide: {without:?}");
    assert_eq!(t.cached_bounds, Some(with));
}
