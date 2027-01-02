//! `document.exportPdf`, `document.pdfSettings` and the PDF options of every PDF export.

use super::*;
use serde_json::json;

include!("../../tests/support/cmd/fileio/tests_pdf.rs");

/// Blend steps that baking left out of the art of a Repeat or an envelope count only on the pages that
/// show that object.
#[test]
fn omitted_blend_steps_count_where_the_live_object_around_them_shows() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, EnvelopeKind, Node, NodeId, NodeKind, RepeatSpec, live::EnvelopeOptions};

    let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = || Arc::new(Node::path(NodeId(901), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), fill.clone()));
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![square()],
        kind: Box::new(warp),
        frame: Box::new(Affine::IDENTITY),
        options: EnvelopeOptions::default(),
        fidelity: 50.0,
        editing: false,
    };
    let lost = std::collections::HashSet::from([NodeId(900)]);
    for (what, kind) in [("a Grid Repeat", NodeKind::Repeat(RepeatSpec::grid(vec![square()], 0.0, 0.0))), ("an envelope", envelope)] {
        let mut doc = Document::new(400.0, 400.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, Node::new(NodeId(900), kind)).unwrap();
        let shows = |x: f64| shows_blend_left_out(&doc, &[Rect::new(x, 0.0, x + 40.0, 40.0)], HiddenArtwork::Omitted, &lost);
        assert!(shows(0.0), "the page with {what}");
        assert!(!shows(5_000.0), "a page without {what}");
    }
}

/// Type that an effect moves, whose first inline graphic holds a wide non-printing layer, keeps its
/// layout when the page of the art's bounds leaves that layer out: the graphic after it, which ends the
/// type, stays where the file draws it.
#[test]
fn a_page_of_the_arts_bounds_keeps_the_layout_of_inline_graphics_with_non_printing_layers() {
    use craft_geom::{Point, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, InlineArt, LayerColor, Node, NodeKind, Symbol, TextObject, TextRun};

    let mut doc = Document::new(400.0, 400.0);
    let square = |doc: &mut Document, x: f64| {
        let shape = shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0));
        Arc::new(Node::path(doc.alloc_id(), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let (near, far, dot) = (square(&mut doc, 0.0), square(&mut doc, 180.0), square(&mut doc, 0.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut notes.kind {
        *printable = false;
        children.push(far);
    }
    let art = Arc::new(Node::group(doc.alloc_id(), vec![near, Arc::new(notes)]));
    doc.symbols.push(Symbol { name: "Mixed".into(), art, dynamic: false });
    doc.symbols.push(Symbol { name: "Dot".into(), art: dot, dynamic: false });
    let mut text = TextObject::point(Point::new(50.0, 50.0), "", CharStyle::default());
    text.runs = ["Mixed", "Dot"].map(|name| TextRun::inline(InlineArt::new(name), CharStyle { size: 20.0, ..Default::default() })).to_vec();
    let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    text.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0}), visible: true });
    doc.insert(doc.default_layer(), usize::MAX, text).unwrap();
    doc.resolve_inline_art();

    let bounds = |include: bool| {
        let p = json!({"useArtboards": false, "includeNonPrinting": include, "createLayers": false});
        super::pdf::art_page("document.exportPdf", &doc, &p, Default::default()).unwrap().unwrap().0.artboards[0].rect
    };
    let (printed, all) = (bounds(false), bounds(true));
    assert!(all.width() > 210.0, "{all:?}");
    assert!((printed.x1 - all.x1).abs() < 1e-6, "{printed:?} ends where {all:?} ends");
}

/// A non-printing layer in symbol art stays out of the PDF page bounds when an instance has a
/// geometry effect of its own.
#[test]
fn a_page_of_the_arts_bounds_leaves_out_non_printing_layers_in_symbols() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind, Symbol};

    let mut doc = Document::new(400.0, 400.0);
    let square = |doc: &mut Document, rect| {
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let near = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0));
    let far = square(&mut doc, Rect::new(300.0, 300.0, 320.0, 320.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut notes.kind {
        *printable = false;
        children.push(far);
    }
    let art = Arc::new(Node::group(doc.alloc_id(), vec![near, Arc::new(notes)]));
    doc.symbols.push(Symbol { name: "Mixed".into(), art, dynamic: false });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mixed".into(), xf: Affine::IDENTITY });
    let id = instance.id;
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(instance));

    let bounds = |doc: &Document, include: bool| {
        let p = json!({"useArtboards": false, "includeNonPrinting": include, "createLayers": false});
        super::pdf::art_page("document.exportPdf", doc, &p, Default::default()).unwrap().unwrap().0.artboards[0].rect
    };
    let printed = bounds(&doc, false);
    assert!(printed.width() < 50.0 && printed.height() < 50.0, "{printed:?}");
    doc.node_mut(id).unwrap().appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true });
    let printed = bounds(&doc, false);
    assert!(printed.width() < 50.0 && printed.height() < 50.0, "{printed:?}");
    let all = bounds(&doc, true);
    assert!(all.width() > 290.0 && all.height() > 290.0, "{all:?}");

    // Scale about the center of the whole symbol, then crop to the printing path.
    doc.node_mut(id).unwrap().appearance.effects[0].params = json!({"scaleH": 200.0});
    let printing = Rect::new(-145.0, 10.0, -105.0, 30.0);
    assert_eq!(bounds(&doc, false), printing);
    assert_eq!(bounds(&doc, true), Rect::new(-145.0, 10.0, 475.0, 320.0));
    assert_eq!(super::export_art_bounds(&doc, "hpgl"), Some(printing));
    doc.node_mut(id).unwrap().appearance.effects[0].params = json!({"moveH": 0.0});

    // With 9-slice guides too.
    doc.set_symbol_nine_slice("Mixed", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let printed = bounds(&doc, false);
    assert!(printed.width() < 50.0 && printed.height() < 50.0, "9-slice guides: {printed:?}");
    let all = bounds(&doc, true);
    assert!(all.width() > 290.0 && all.height() > 290.0, "9-slice guides: {all:?}");
}

/// A Template Repeater places an instance by the box of its symbol's whole art, and the bounds of a
/// PDF page leave the non-printing layer in that art out of the copy, unless `includeNonPrinting`
/// keeps it.
#[test]
fn a_page_of_the_arts_bounds_leaves_out_non_printing_layers_in_repeated_symbols() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind, RepeatKind, RepeatSpec, Symbol};

    let mut doc = Document::new(400.0, 400.0);
    let square = |doc: &mut Document, rect| {
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let near = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
    let far = square(&mut doc, Rect::new(90.0, 90.0, 100.0, 100.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut notes.kind {
        *printable = false;
        children.push(far);
    }
    let art = Arc::new(Node::group(doc.alloc_id(), vec![near, Arc::new(notes)]));
    doc.symbols.push(Symbol { name: "Mixed".into(), art, dynamic: false });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mixed".into(), xf: Affine::IDENTITY });
    let area = Rect::new(0.0, 0.0, 200.0, 200.0);
    let boundary = square(&mut doc, area);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(instance)], boundary);
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.clipped = false;
    grid.geometry = RepeaterGeometry::Template;
    grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Mixed".into(), bounds: area }]).map(Box::new);
    let mut placed = None;
    for copy in spec.expand(Some(&doc)) {
        copy.walk(&mut |n| {
            if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
                placed = Some(*xf);
            }
        });
    }
    let placed = placed.expect("the Template draws the instance");
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(repeat));

    for (include, art) in [(false, Rect::new(0.0, 0.0, 10.0, 10.0)), (true, Rect::new(0.0, 0.0, 100.0, 100.0))] {
        let p = json!({"useArtboards": false, "includeNonPrinting": include, "createLayers": false});
        let b = super::pdf::art_page("document.exportPdf", &doc, &p, Default::default()).unwrap().unwrap().0.artboards[0].rect;
        let e = placed.transform_rect_bbox(art);
        let exact = [(b.x0, e.x0), (b.y0, e.y0), (b.x1, e.x1), (b.y1, e.y1)].iter().all(|(a, e)| (a - e).abs() < 1e-6);
        assert!(exact, "includeNonPrinting: {include}: {b:?}, {e:?}");
    }
}

/// A symbol that holds only a non-printing layer stays out of the bounds of a PDF page and of a
/// plot when an instance of it is in a group with a geometry effect.
#[test]
fn the_arts_bounds_leave_out_a_non_printing_symbol_in_a_group_with_an_effect() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind, Symbol};

    let mut doc = Document::new(400.0, 400.0);
    let square = |doc: &mut Document, rect| {
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let near = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0));
    let far = square(&mut doc, Rect::new(300.0, 300.0, 320.0, 320.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut notes.kind {
        *printable = false;
        children.push(far);
    }
    let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(notes)]));
    doc.symbols.push(Symbol { name: "Notes".into(), art, dynamic: false });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Notes".into(), xf: Affine::IDENTITY });
    let mut group = Node::group(doc.alloc_id(), vec![near, Arc::new(instance)]);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 0.0}), visible: true });
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

    let p = json!({"useArtboards": false, "includeNonPrinting": false, "createLayers": false});
    let page = super::pdf::art_page("document.exportPdf", &doc, &p, Default::default()).unwrap().unwrap().0.artboards[0].rect;
    let plot = super::export_art_bounds(&doc, "hpgl").unwrap();
    for (format, b) in [("pdf", page), ("hpgl", plot)] {
        assert!(b.x1 < 50.0 && b.y1 < 50.0, "{format}: {b:?}");
    }
}

#[test]
fn a_canceled_pdf_draws_no_page_thumbnail() {
    use vectorcraft_doc::cancel;

    let s = session(2);
    let doc = &s.doc().unwrap().doc;
    let token = cancel::CancelToken::new();
    let opts = vectorcraft_pdf::PdfOptions::default();
    let thumbnails = || cancel::scope(&token, None, || pdf::thumbnails(doc, &opts));
    assert_eq!(thumbnails().unwrap().len(), 2);
    token.cancel();
    assert!(matches!(thumbnails(), Err(vectorcraft_pdf::PdfError::Cancelled)));
}

#[test]
fn a_canceled_pdf_does_not_write_its_editing_data() {
    use vectorcraft_doc::cancel;

    let s = session(2);
    let doc = &s.doc().unwrap().doc;
    let token = cancel::CancelToken::new();
    let wrote = std::sync::atomic::AtomicBool::new(false);
    let encode = || {
        let native = || {
            wrote.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(vectorcraft_format::save(doc, false))
        };
        cancel::scope(&token, None, || pdf::encode_carrying("document.exportPdf", doc, &json!({}), native, || Ok(None)))
    };
    encode().unwrap();
    assert!(wrote.swap(false, std::sync::atomic::Ordering::Relaxed), "the default preset embeds the editing data");
    token.cancel();
    assert!(matches!(encode(), Err(EngineError::Cancelled)));
    assert!(!wrote.load(std::sync::atomic::Ordering::Relaxed), "the editing data is not written");
}
