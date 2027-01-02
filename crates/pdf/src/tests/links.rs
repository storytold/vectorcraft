//! Objects with a URL (Window › Attributes) export as link annotations over their bounds that
//! open it; hidden ones and PDF/X files have none.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Dict, Name};
use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{add, doc, rect_node};
use crate::*;

/// A rectangle over `r` linking to `url`.
pub(super) fn linked(r: Rect, url: &str) -> Node {
    let mut n = rect_node(r, Color::rgb(1.0, 0.0, 0.0));
    n.edit_attrs(|a| a.url = url.into());
    n
}

/// Each link annotation of each page: its URI and its rectangle (PDF space, y up).
pub(super) fn links(pdf: &[u8]) -> Vec<Vec<(String, [f32; 4])>> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    file.pages()
        .iter()
        .map(|page| {
            let Some(annots) = page.raw().get::<Array<'_>>(b"Annots") else { return vec![] };
            annots
                .iter::<Dict<'_>>()
                .filter(|a| a.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Link"))
                .map(|a| {
                    let action = a.get::<Dict<'_>>(b"A").unwrap();
                    assert_eq!(action.get::<Name<'_>>(b"S").unwrap().as_ref(), b"URI");
                    let uri = action.get::<craft::pdf::syntax::object::String<'_>>(b"URI").unwrap().as_bytes().to_vec();
                    let r: Vec<f32> = a.get::<Array<'_>>(b"Rect").unwrap().iter::<f32>().collect();
                    (String::from_utf8(uri).unwrap(), [r[0], r[1], r[2], r[3]])
                })
                .collect()
        })
        .collect()
}

pub(super) fn near(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

#[test]
fn a_linked_object_exports_a_link_over_its_bounds() {
    let mut d = doc(200.0, 100.0);
    add(&mut d, rect_node(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgb(0.0, 0.0, 1.0)));
    add(&mut d, linked(Rect::new(10.0, 10.0, 50.0, 30.0), "https://example.com/a b"));
    for bytes in [export(&d, &PdfOptions::default()).unwrap(), export(&d, &PdfOptions::uncompressed()).unwrap()] {
        let pages = links(&bytes);
        assert_eq!(pages.len(), 1);
        let [(uri, rect)] = pages[0].as_slice() else { panic!("one link: {pages:?}") };
        // In ASCII, as a PDF URI is (the space percent-encoded).
        assert_eq!(uri, "https://example.com/a%20b");
        // y up from the page's bottom edge: 100 − 30 to 100 − 10.
        assert!(near(*rect, [10.0, 70.0, 50.0, 90.0]), "{rect:?}");
    }
}

#[test]
fn hidden_and_unprinted_objects_have_no_links_and_clipping_trims_them() {
    let mut d = doc(200.0, 100.0);
    let mut hidden = linked(Rect::new(10.0, 10.0, 50.0, 30.0), "https://example.com/hidden");
    hidden.visible = false;
    add(&mut d, hidden);
    // Clipped to x 20…40: the link covers only what shows.
    let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 0.0, 40.0, 100.0)), Default::default());
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(linked(Rect::new(0.0, 40.0, 200.0, 60.0), "https://example.com/clipped"))]);
    group.set_clips(true);
    let group = d.reid(&group);
    add(&mut d, group);
    // Off the artboard: nothing to click.
    add(&mut d, linked(Rect::new(300.0, 10.0, 350.0, 30.0), "https://example.com/off"));
    let pages = links(&export(&d, &PdfOptions::default()).unwrap());
    let [(uri, rect)] = pages[0].as_slice() else { panic!("one link: {pages:?}") };
    assert_eq!(uri, "https://example.com/clipped");
    assert!(near(*rect, [20.0, 40.0, 40.0, 60.0]), "{rect:?}");

    // A layer that doesn't print leaves its links out with its art.
    let mut d = doc(200.0, 100.0);
    add(&mut d, linked(Rect::new(10.0, 10.0, 50.0, 30.0), "https://example.com/"));
    if let vectorcraft_doc::NodeKind::Layer { printable, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *printable = false;
    }
    assert_eq!(links(&export(&d, &PdfOptions::default()).unwrap()), vec![Vec::<(String, [f32; 4])>::new()]);
}

/// A linked symbol instance whose art has a live effect links over the art where the effect draws it.
#[test]
fn a_linked_instance_keeps_its_link_when_its_art_has_effects() {
    let mut art = rect_node(Rect::new(10.0, 40.0, 20.0, 50.0), Color::rgb(0.0, 0.0, 1.0));
    art.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 100.0}),
        visible: true,
    });
    let mut d = doc(200.0, 100.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
    let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
    instance.edit_attrs(|a| a.url = "https://example.com/symbol".into());
    add(&mut d, instance);
    let pages = links(&export(&d, &PdfOptions::default()).unwrap());
    let [(uri, rect)] = pages[0].as_slice() else { panic!("one link: {pages:?}") };
    assert_eq!(uri, "https://example.com/symbol");
    // x 110…120 after the 100 pt move; y up: 100 − 50 to 100 − 40.
    assert!(near(*rect, [110.0, 50.0, 120.0, 60.0]), "{rect:?}");
}

/// A linked symbol instance with a geometry effect of its own links over the art where the effect
/// draws it.
#[test]
fn a_linked_instance_keeps_its_link_under_its_own_effect() {
    let art = rect_node(Rect::new(10.0, 40.0, 20.0, 50.0), Color::rgb(0.0, 0.0, 1.0));
    let mut d = doc(200.0, 100.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    instance.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 100.0}),
        visible: true,
    });
    instance.edit_attrs(|a| a.url = "https://example.com/symbol".into());
    add(&mut d, instance);
    let pages = links(&export(&d, &PdfOptions::default()).unwrap());
    let [(uri, rect)] = pages[0].as_slice() else { panic!("one link: {pages:?}") };
    assert_eq!(uri, "https://example.com/symbol");
    // x 110…120 after the 100 pt move; y up: 100 − 50 to 100 − 40.
    assert!(near(*rect, [110.0, 50.0, 120.0, 60.0]), "{rect:?}");
}

/// The copies that a Transform effect makes of a linked path or compound path have one link around all
/// of them, when they are written as one path and when each is a path of its own.
#[test]
fn a_linked_objects_copies_share_one_link() {
    let one = |fills: usize| {
        let mut n = linked(Rect::new(10.0, 10.0, 30.0, 30.0), "https://example.com/copies");
        let fill = n.appearance.items[0].clone();
        // Two fills paint the copies apart.
        n.appearance.items = vec![fill; fills];
        n
    };
    let compound = {
        let mut n = one(2);
        let mut path = rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb(1.0, 0.0, 0.0));
        path.id = NodeId(1);
        n.kind = NodeKind::Compound { children: vec![Arc::new(path)], rule: craft_geom::FillRule::NonZero };
        n
    };
    for (what, mut n) in [("one path", one(1)), ("a path for each copy", one(2)), ("compound path", compound)] {
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 40.0, "copies": 2}),
            visible: true,
        });
        let mut d = doc(200.0, 100.0);
        let n = d.reid(&n);
        add(&mut d, n);
        let pages = links(&export(&d, &PdfOptions::default()).unwrap());
        let [(uri, rect)] = pages[0].as_slice() else { panic!("{what}: one link: {pages:?}") };
        assert_eq!(uri, "https://example.com/copies", "{what}");
        assert!(near(*rect, [10.0, 70.0, 110.0, 90.0]), "{what}: {rect:?}");
    }
}

/// A linked blend, envelope, repeat and symbol instance link once each in a group with a geometry
/// effect, as they do without one.
#[test]
fn linked_live_objects_keep_their_links_in_a_group_with_an_effect() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, EnvelopeKind, RepeatSpec, live::EnvelopeOptions};

    for offset in [None, Some(1.0)] {
        let mut d = doc(200.0, 200.0);
        let mut square = |x: f64, y: f64| Arc::new(d.reid(&rect_node(Rect::new(x, y, x + 10.0, y + 10.0), Color::BLACK)));
        let art = square(20.0, 150.0);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = NodeKind::Blend { children: vec![square(20.0, 20.0), square(80.0, 20.0)], spec };
        let envelope = NodeKind::Envelope {
            content: vec![square(20.0, 60.0)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        };
        let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![square(20.0, 100.0)], 5.0, 5.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art });
        let instance = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY };
        let members = [("blend", blend), ("envelope", envelope), ("repeat", repeat), ("instance", instance)].map(|(name, kind)| {
            let mut n = Node::new(d.alloc_id(), kind);
            n.edit_attrs(|a| a.url = format!("https://example.com/{name}"));
            Arc::new(n)
        });
        let mut group = Node::group(NodeId(0), members.into());
        group.appearance.effects.extend(offset.map(|offset| vectorcraft_doc::Effect {
            id: "path.offsetPath".into(),
            params: serde_json::json!({"offset": offset}),
            visible: true,
        }));
        add(&mut d, group);
        let pages = links(&export(&d, &PdfOptions::default()).unwrap());
        let urls: Vec<&str> = pages[0].iter().map(|(uri, _)| uri.as_str()).collect();
        let want = ["blend", "envelope", "repeat", "instance"].map(|name| format!("https://example.com/{name}"));
        assert_eq!(urls, want, "offset {offset:?}");
    }
}

/// A linked image with moved corners has one link, alone and in a group with a Transform effect, which
/// moves the link with the image.
#[test]
fn a_linked_distorted_image_has_one_link() {
    for moved in [None, Some(20.0)] {
        let mut d = doc(200.0, 100.0);
        let mut n = super::missing_image(Affine::translate((20.0, 30.0)) * Affine::scale(10.0));
        n.set_image_corners([(20.0, 30.0), (70.0, 30.0), (60.0, 50.0), (20.0, 50.0)].map(|(x, y)| Point::new(x, y))).unwrap();
        n.edit_attrs(|a| a.url = "https://example.com/picture".into());
        if let Some(by) = moved {
            n = Node::group(NodeId(0), vec![Arc::new(d.reid(&n))]);
            n.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": by}),
                visible: true,
            });
        }
        add(&mut d, n);
        let pages = links(&export(&d, &PdfOptions::default()).unwrap());
        let [(uri, rect)] = pages[0].as_slice() else { panic!("one link, moved by {moved:?}: {pages:?}") };
        assert_eq!(uri, "https://example.com/picture");
        let by = moved.unwrap_or_default() as f32;
        // y up: 100 − 50 to 100 − 30.
        assert!(near(*rect, [20.0 + by, 50.0, 70.0 + by, 70.0]), "moved by {moved:?}: {rect:?}");
    }
}

#[test]
fn each_page_links_its_own_artboard_objects() {
    let mut d = doc(200.0, 100.0);
    let mut second = d.artboards[0].clone();
    second.id = 2;
    second.rect = Rect::new(300.0, 0.0, 400.0, 100.0);
    d.artboards.push(second);
    add(&mut d, linked(Rect::new(310.0, 20.0, 330.0, 40.0), "mailto:a@example.com"));
    let pages = links(&export(&d, &PdfOptions::default()).unwrap());
    assert_eq!(pages[0], vec![]);
    let [(uri, rect)] = pages[1].as_slice() else { panic!("one link: {pages:?}") };
    assert_eq!(uri, "mailto:a@example.com");
    assert!(near(*rect, [10.0, 60.0, 30.0, 80.0]), "{rect:?}");
}

/// The writer of a PDF 1.4 file refuses a longer array of links.
#[test]
fn a_pdf_14_page_leaves_out_the_links_past_8191() {
    let mut d = doc(200.0, 100.0);
    for i in 0..8192u32 {
        let x = f64::from(i % 190);
        add(&mut d, linked(Rect::new(x, 10.0, x + 5.0, 30.0), "https://example.com/"));
    }
    // The left edges of the first link and of the last one written.
    for (compatibility, written, edges) in [("1.4", 8191, [0.0, 20.0]), ("1.7", 8192, [0.0, 21.0])] {
        let settings = serde_json::from_value(serde_json::json!({"compatibility": compatibility})).unwrap();
        let report = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
        let pages = links(&report.bytes);
        assert_eq!(pages[0].len(), written, "{compatibility}");
        let (first, last) = (pages[0][0].1, pages[0][written - 1].1);
        assert!(near(first, [edges[0], 70.0, edges[0] + 5.0, 90.0]), "{compatibility}: {first:?}");
        assert!(near(last, [edges[1], 70.0, edges[1] + 5.0, 90.0]), "{compatibility}: {last:?}");
        let warnings = report.warnings.iter().filter(|w| *w == crate::export::TOO_MANY_LINKS).count();
        assert_eq!(warnings, usize::from(written < 8192), "{compatibility}");
    }
}

/// The links cover the objects of `links_from` where their live effects draw them, also when the exported
/// document holds other art in their place, and the objects' own page has them.
#[test]
fn links_cover_the_objects_of_another_document() {
    let mut from = doc(200.0, 100.0);
    let mut moved = linked(Rect::new(10.0, 40.0, 20.0, 50.0), "https://example.com/moved");
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 100.0}), visible: true };
    moved.appearance.effects.push(effect);
    add(&mut from, moved);
    let mut flat = doc(200.0, 100.0);
    add(&mut flat, linked(Rect::new(110.0, 40.0, 115.0, 50.0), "https://example.com/piece"));
    let mut o = PdfOptions { links_from: Some(from), ..Default::default() };
    let pages = links(&export(&flat, &o).unwrap());
    let [(uri, rect)] = pages[0].as_slice() else { panic!("one link: {pages:?}") };
    assert_eq!(uri, "https://example.com/moved");
    assert!(near(*rect, [110.0, 50.0, 120.0, 60.0]), "{rect:?}");

    // A PDF/X file warns about the links of those objects.
    (o.settings.standard, o.settings.compatibility) = (Standard::PdfX4, Standard::PdfX4.version());
    o.created = Some(1_700_000_000);
    let report = export_with_report(&doc(200.0, 100.0), &o).unwrap();
    assert_eq!(links(&report.bytes), vec![Vec::<(String, [f32; 4])>::new()]);
    assert!(report.warnings.iter().any(|w| w.contains("URLs aren't clickable")), "{:?}", report.warnings);
}

/// The links of another document's type cover it in the composite fonts of that document, on the layers
/// and in a symbol: also when the exported document has none, or another one of the same name.
#[test]
fn links_cover_the_type_of_another_document_in_its_composite_fonts() {
    use vectorcraft_doc::{CharStyle, CompositeFont, CompositePart, CompositeParts, Symbol, TextObject};
    let font = |size: f64| {
        let part = CompositePart { size, ..CompositePart::new(vectorcraft_text::FALLBACK_FAMILY, "Regular") };
        CompositeFont { name: "Sized parts".into(), parts: CompositeParts::all(part), custom: Vec::new() }
    };
    let typed = |y: f64| {
        let style = CharStyle { size: 24.0, font_family: "Sized parts".into(), ..CharStyle::default() };
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, y), "Hello", style))));
        n.edit_attrs(|a| a.url = "https://example.com/type".into());
        n
    };
    let mut from = doc(300.0, 100.0);
    from.composite_fonts.push(font(300.0));
    add(&mut from, typed(40.0));
    from.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(typed(80.0)) });
    let mut placed = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
    placed.edit_attrs(|a| a.url = "https://example.com/symbol".into());
    add(&mut from, placed);
    let own = links(&export(&from, &PdfOptions::default()).unwrap());
    assert!(own[0].len() >= 2, "{own:?}");
    for fonts in [vec![], vec![font(50.0)]] {
        let mut flat = doc(300.0, 100.0);
        flat.composite_fonts = fonts.into();
        let o = PdfOptions { links_from: Some(from.clone()), ..Default::default() };
        let found = links(&export(&flat, &o).unwrap());
        assert_eq!(found, own, "with {} composite fonts in the exported document", flat.composite_fonts.len());
    }
}

#[test]
fn pdfx_files_have_no_links() {
    let mut d: Document = doc(200.0, 100.0);
    add(&mut d, linked(Rect::new(10.0, 10.0, 50.0, 30.0), "https://example.com/"));
    let mut o = PdfOptions::default();
    (o.settings.standard, o.settings.compatibility) = (Standard::PdfX4, Standard::PdfX4.version());
    o.created = Some(1_700_000_000);
    let report = export_with_report(&d, &o).unwrap();
    assert_eq!(links(&report.bytes), vec![Vec::<(String, [f32; 4])>::new()]);
    assert!(report.warnings.iter().any(|w| w.contains("URLs aren't clickable")), "{:?}", report.warnings);
    // Without links, no such warning.
    assert!(!export_with_report(&doc(200.0, 100.0), &o).unwrap().warnings.iter().any(|w| w.contains("URLs")));
}
