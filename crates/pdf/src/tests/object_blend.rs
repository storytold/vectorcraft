//! The blend mode of an object applies to the object as a whole, as on the canvas: its fills and
//! strokes, or the parts of a symbol, don't blend with each other.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Arrowhead, CharStyle, Document, Node, NodeId, NodeKind, StrokeLayer, Symbol, TextObject};
use vectorcraft_testkit::raster::render_artboard;

use crate::*;

const YELLOW: [u8; 3] = [240, 176, 32];
const BLUE: [u8; 3] = [32, 64, 208];

fn solid(c: [u8; 3]) -> Paint {
    Paint::solid(Color::rgb8(c[0], c[1], c[2]))
}

/// A square from (30, 30) to (70, 70) with a 20 pt stroke when `stroked`.
fn square(fill: Paint, stroked: bool) -> Node {
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), Appearance::basic(fill, Paint::None, 0.0));
    if stroked {
        n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(solid(BLUE), 20.0)));
    }
    n
}

/// `n` with blend mode `mode` over a light green page.
fn over_page(mut d: Document, mut n: Node, mode: BlendMode) -> Document {
    n.blend = mode;
    let green = Appearance::basic(solid([200, 240, 200]), Paint::None, 0.0);
    let page = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), green);
    let l = d.layers[0].id;
    for (i, mut n) in [page, n].into_iter().enumerate() {
        n.id = d.alloc_id();
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

fn page() -> Document {
    Document::new(100.0, 100.0)
}

/// The file's text with spaces removed (content streams uncompressed).
fn text(d: &Document) -> String {
    let bytes = export(d, &PdfOptions::uncompressed()).unwrap();
    String::from_utf8_lossy(&bytes).replace(' ', "")
}

/// An instance of a symbol whose art is `parts`, in place.
fn instance(d: &mut Document, parts: Vec<Node>) -> Node {
    let art = Node::group(NodeId(0), parts.into_iter().map(Arc::new).collect());
    d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY })
}

fn type_node(stroked: bool) -> Node {
    let mut style = CharStyle { size: 60.0, fill: solid(YELLOW), ..Default::default() };
    if stroked {
        (style.stroke, style.stroke_width) = (solid(BLUE), 5.0);
    }
    Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 70.0), "R", style))))
}

fn diamond() -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind: GradientKind::Diamond, ..Default::default() })))
}

/// Where two objects of a symbol overlap, the upper one shows the color it shows beside the lower
/// one, on the canvas and in the file read back, in every blend mode.
#[test]
fn the_objects_of_a_symbol_do_not_blend_with_each_other() {
    for mode in BlendMode::ALL {
        let mut upper = square(solid(BLUE), false);
        upper.transform(Affine::translate((20.0, 0.0)), false);
        let mut d = page();
        let n = instance(&mut d, vec![square(solid(YELLOW), false), upper]);
        let d = over_page(d, n, mode);
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        for (what, drawn) in [("canvas", render_artboard(&d)), ("file", render_artboard(&back))] {
            let (over, beside) = (drawn.over_white(60, 50), drawn.over_white(80, 50));
            let off = [0, 1, 2].map(|i| over[i].abs_diff(beside[i]));
            assert!(off.into_iter().max() <= Some(3), "{mode:?}, {what}: {over:?}, not {beside:?}");
        }
    }
}

/// A fill with a blend mode of its own keeps it, and the object's mode applies on top of it: a
/// Multiply fill in a Screen object doesn't lose the Screen.
#[test]
fn a_fill_with_a_blend_mode_keeps_the_mode_of_its_object() {
    let mut n = square(solid(YELLOW), false);
    if let Some(f) = n.appearance.fill_mut() {
        f.blend = BlendMode::Multiply;
    }
    let t = text(&over_page(page(), n, BlendMode::Screen));
    assert!(t.contains("/BM/Screen") && t.contains("/BM/Multiply"), "{t}");
    // Not isolated: the fill blends with the page.
    assert!(!t.contains("/Itrue"), "{t}");
}

/// An object that paints once takes its blend mode without a group. One that paints several times
/// is one isolated group, whatever its paints are.
#[test]
fn only_an_object_that_paints_several_times_is_a_group() {
    let stroke = |st: StrokeLayer| {
        let mut n = square(Paint::None, false);
        n.appearance.items = vec![AppearanceItem::Stroke(st)];
        n
    };
    let line = StrokeLayer::new(solid(BLUE), 4.0);
    let mut hidden = square(solid(YELLOW), true);
    if let Some(AppearanceItem::Stroke(st)) = hidden.appearance.items.last_mut() {
        st.visible = false;
    }
    let (one, two) = (square(solid(YELLOW), false), square(solid(BLUE), false));
    let mut symbols = [page(), page(), page()];
    let single = instance(&mut symbols[0], vec![one.clone(), square(Paint::None, false)]);
    let pair = instance(&mut symbols[1], vec![one.clone(), two]);
    let mut screen = one.clone();
    screen.blend = BlendMode::Screen;
    let blending = instance(&mut symbols[2], vec![screen]);
    let [single_doc, pair_doc, blending_doc] = symbols;
    let cases = [
        ("a fill", page(), one, 0),
        ("a stroke", page(), stroke(line.clone()), 0),
        ("a fill and a hidden stroke", page(), hidden, 0),
        ("type", page(), type_node(false), 0),
        ("a symbol of one object that paints", single_doc, single, 0),
        ("a fill and a stroke", page(), square(solid(YELLOW), true), 1),
        ("an arrow", page(), stroke(StrokeLayer { end_arrow: Some(Arrowhead::Triangle), ..line }), 0),
        ("a diamond gradient", page(), square(diamond(), false), 1),
        ("type with a stroke", page(), type_node(true), 1),
        ("a symbol of two objects", pair_doc, pair, 1),
    ];
    for (what, d, n, groups) in cases {
        let t = text(&over_page(d, n, BlendMode::Multiply));
        assert_eq!((t.matches("/Itrue").count(), t.contains("/SMask")), (groups, false), "{what}: {t}");
    }
    // Blending in the art of a symbol reaches the art below the instance.
    let t = text(&over_page(blending_doc, blending, BlendMode::Multiply));
    assert_eq!((t.matches("/Itrue").count(), t.contains("/SMask")), (0, true), "a symbol of an object that blends: {t}");
}

/// An overprint starts from the inks below the object, so an object with one is drawn in a group
/// that does not isolate.
#[test]
fn an_object_that_overprints_is_no_isolated_group() {
    for in_symbol in [false, true] {
        let mut d = page();
        let mut n = square(solid(YELLOW), true);
        for i in &mut n.appearance.items {
            *i.overprint_mut() = true;
        }
        if in_symbol {
            n = instance(&mut d, vec![n]);
        }
        let t = text(&over_page(d, n, BlendMode::Difference));
        assert!(t.contains("/OPtrue") && t.contains("/S/Transparency"), "{t}");
        assert!(!t.contains("/Itrue"), "in a symbol: {in_symbol}: {t}");
    }
}

/// A blending object in a placed document with a blend mode reaches the page, as on the canvas and as
/// in a group: the document's art is drawn in a group that does not isolate.
#[test]
fn a_blending_object_in_a_blended_placed_document_reaches_the_page() {
    use vectorcraft_doc::placed_document::prime;
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};

    let mut inner = square(solid(YELLOW), false);
    (inner.id, inner.blend) = (NodeId(1), BlendMode::Multiply);
    let placed = PlacedDocument {
        link: LinkInfo::new("blended-placed-document.vectorcraft"),
        key: "blended-placed-document".into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![1, 4, 6, 7, 2]);
    let art = Node::group(NodeId(0), vec![Arc::new(inner)]);
    prime(&placed, blob.bytes.clone(), (page(), art, Rect::new(0.0, 0.0, 100.0, 100.0)));
    let mut d = page();
    d.images.insert(placed.key.clone(), blob);
    let d = over_page(d, Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed))), BlendMode::Multiply);
    let t = text(&d);
    assert_eq!((t.matches("/Itrue").count(), t.contains("/SMask")), (0, true), "{t}");
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let (canvas, file) = (render_artboard(&d).over_white(50, 50), render_artboard(&back).over_white(50, 50));
    let off = [0, 1, 2].map(|i| canvas[i].abs_diff(file[i]));
    assert!(off.into_iter().max() <= Some(3), "{file:?}, on the canvas {canvas:?}");
}

/// The tiles of a pattern that can't be a PDF pattern are drawn one by one, so an overprint in them
/// keeps the inks below the object, as it does in the art of a symbol.
#[test]
fn an_overprint_in_tiles_drawn_one_by_one_is_in_no_isolated_group() {
    for overprints in [false, true] {
        let mut tile = square(solid(YELLOW), false);
        if let Some(f) = tile.appearance.fill_mut() {
            f.overprint = overprints;
        }
        let mut d = page();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Far", vec![Arc::new(tile)]));
        if let Some(def) = d.patterns.last_mut() {
            // A period past the coordinates a file holds.
            (def.tile.x1, def.tile.y1) = (2e9, 2e9);
        }
        let n = square(Paint::Pattern { pattern: "Far".into(), xf: Affine::IDENTITY }, false);
        let t = text(&over_page(d, n, BlendMode::Difference));
        assert_eq!((t.contains("/OPtrue"), t.contains("/Itrue")), (overprints, !overprints), "{t}");
    }
}

/// How many isolated groups the file of `n` in Difference over the page has.
fn isolated_groups(d: Document, n: Node) -> usize {
    text(&over_page(d, n, BlendMode::Difference)).matches("/Itrue").count()
}

/// An opacity mask doesn't isolate, so an overprint in a masked object of a symbol keeps the inks
/// below the instance, as it does without the mask.
#[test]
fn an_overprint_behind_an_opacity_mask_is_in_no_isolated_group() {
    let groups = [false, true].map(|overprints| {
        let mut masked = square(solid(YELLOW), false);
        if let Some(f) = masked.appearance.fill_mut() {
            f.overprint = overprints;
        }
        let mask = vectorcraft_doc::OpacityMask::new(square(solid([255; 3]), false), true);
        let mut d = page();
        let n = instance(&mut d, vec![masked.with_mask(Some(Box::new(mask))), square(solid(BLUE), false)]);
        isolated_groups(d, n)
    });
    assert_eq!(groups, [1, 0], "the instance's group isolates only without the overprint");
}

/// A blending object in a translucent group of a symbol reaches the art below the instance, as on the
/// canvas, so the instance's group does not isolate, also when another object of the symbol overprints.
#[test]
fn a_blending_object_in_a_translucent_group_reaches_below_its_symbol() {
    let mut inner = square(solid(YELLOW), false);
    inner.blend = BlendMode::Multiply;
    let mut group = Node::group(NodeId(0), vec![Arc::new(inner)]);
    group.opacity = 0.5;
    let mut other = square(solid(BLUE), false);
    if let Some(f) = other.appearance.fill_mut() {
        f.overprint = true;
    }
    let mut d = page();
    let n = instance(&mut d, vec![group, other]);
    assert_eq!(isolated_groups(d, n), 0);
}

/// Two type objects without a fill, each with one color bitmap glyph, paint twice: a symbol that
/// holds both is a group, and one that holds one is not.
#[test]
fn bitmap_glyphs_in_separate_type_objects_paint_apart() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};

    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(true).unwrap());
    let glyph = |x: f64| {
        let style = CharStyle { font_family: colour_bitmap_family(true).into(), size: 40.0, fill: Paint::None, ..Default::default() };
        Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 70.0), &COLOUR_CHAR.to_string(), style))))
    };
    let groups = [vec![glyph(20.0)], vec![glyph(20.0), glyph(40.0)]].map(|glyphs| {
        let mut d = page();
        let n = instance(&mut d, glyphs);
        isolated_groups(d, n)
    });
    assert_eq!(groups, [0, 1]);
}
