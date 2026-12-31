//! The blend mode of an object applies to the object as a whole, as on the canvas: its fills and
//! strokes, or the parts of a symbol, don't blend with each other.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::live::{GradientMesh, MeshAppearance};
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

/// How many transparency groups of art the file's text `t` has: the isolated ones, and all of them. One
/// that does not isolate is drawn through a constant alpha mask, whose own group is left out.
fn groups_of_art(t: &str) -> (usize, usize) {
    let count = |key: &str| t.matches(key).count();
    (count("/Itrue"), count("/S/Transparency") - count("/S/Alpha"))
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
/// is one isolated group, whatever its paints are, unless a blend mode in it reaches the page.
#[test]
fn only_an_object_that_paints_several_times_is_a_group() {
    // An open path, as a closed one has no arrowheads.
    let stroke = |st: StrokeLayer| super::stroke::line_doc(st).1;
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
    // Too thin to be united with its arrowhead.
    let thin = StrokeLayer { end_arrow: Some(Arrowhead::Triangle), ..StrokeLayer::new(solid(BLUE), 0.005) };
    let mesh = GradientMesh::for_path(&shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)), 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0);
    let cases = [
        ("a fill", page(), one, 0),
        ("a stroke", page(), stroke(line.clone()), 0),
        ("a fill and a hidden stroke", page(), hidden, 0),
        ("type", page(), type_node(false), 0),
        ("a symbol of one object that paints", single_doc, single, 0),
        ("a fill and a stroke", page(), square(solid(YELLOW), true), 1),
        ("an arrow", page(), stroke(StrokeLayer { end_arrow: Some(Arrowhead::Triangle), ..line }), 0),
        ("a line and an arrowhead apart from it", page(), stroke(thin), 1),
        ("a diamond gradient", page(), square(diamond(), false), 1),
        ("a gradient mesh", page(), Node::new(NodeId(0), NodeKind::Mesh(mesh.unwrap())), 1),
        ("type with a stroke", page(), type_node(true), 1),
        ("a symbol of two objects", pair_doc, pair, 1),
    ];
    for (what, d, n, groups) in cases {
        let t = text(&over_page(d, n, BlendMode::Multiply));
        assert_eq!((t.matches("/Itrue").count(), t.contains("/SMask")), (groups, false), "{what}: {t}");
    }
    let t = text(&over_page(blending_doc, blending, BlendMode::Multiply));
    assert_eq!(groups_of_art(&t), (0, 1), "a symbol of an object that blends: {t}");
}

/// A line and its separate arrowhead take the stroke's blend mode together. Overprint keeps the
/// inks below the stroke in the group. The form that sets the overprint around it is a group too.
#[test]
fn a_blending_stroke_groups_its_separate_arrowhead() {
    for (blend, overprint, groups, isolated) in
        [(BlendMode::Normal, false, 0, 0), (BlendMode::Difference, false, 1, 1), (BlendMode::Difference, true, 2, 0)]
    {
        let stroke = StrokeLayer {
            blend,
            overprint,
            end_arrow: Some(Arrowhead::Triangle),
            ..StrokeLayer::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), 0.005)
        };
        let (_, line) = super::stroke::line_doc(stroke);
        let t = text(&over_page(page(), line, BlendMode::Normal));
        assert_eq!(groups_of_art(&t), (isolated, groups), "{blend:?}, overprint {overprint}: {t}");
        assert_eq!(t.contains("/BM/Difference"), blend == BlendMode::Difference, "{t}");
        assert_eq!(t.contains("/OPtrue"), overprint, "{t}");
    }
}

/// Pattern `Far` in `d`, whose tile holds `art` where it is on the page. Its period is past the coordinates
/// a file holds, so the tile is drawn as its objects.
fn far_pattern(d: &mut Document, art: Vec<Node>) -> Paint {
    let tile = Rect::new(0.0, 0.0, 2e9, 2e9);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Far", art.into_iter().map(Arc::new).collect()) });
    Paint::Pattern { pattern: "Far".into(), xf: Affine::IDENTITY }
}

/// A document and an object in it with one fill or stroke that the file draws in pieces: brush art, the
/// slices of a gradient along the stroke, tiles or the quadrants of a diamond gradient.
fn in_pieces(what: &str) -> (Document, Node) {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let mut d = page();
    let n = match what {
        "brush art" | "brush art that blends" => {
            let mut look = Appearance::basic(solid(YELLOW), Paint::None, 0.0);
            if let Some(f) = look.fill_mut().filter(|_| what != "brush art") {
                f.blend = BlendMode::Multiply;
            }
            let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let stroke = StrokeLayer { brush: Some("Art".into()), ..StrokeLayer::new(solid(BLUE), 1.0) };
            let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
            look.items = vec![AppearanceItem::Stroke(stroke)];
            Node::path(NodeId(0), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look)
        }
        "slices" => {
            let mut n = square(Paint::None, true);
            if let Some(st) = n.appearance.stroke_mut() {
                st.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
                st.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
            }
            n
        }
        "tiles" => {
            let paint = far_pattern(&mut d, vec![square(solid(YELLOW), true)]);
            square(paint, false)
        }
        "quadrants" => square(diamond(), false),
        _ => panic!("no fill or stroke named {what}"),
    };
    (d, n)
}

/// The pieces of one fill or stroke take its blend mode as one group, which is its opacity group below 100%.
/// Overprint keeps the inks below in the group, except where the tiles of a blending fill knock out.
#[test]
fn the_pieces_of_a_blending_fill_or_stroke_are_one_group() {
    for what in ["brush art", "slices", "tiles", "quadrants"] {
        for (blend, opacity, overprint, isolated, open) in [
            (BlendMode::Normal, 1.0, false, 0, false),
            (BlendMode::Difference, 1.0, false, 1, false),
            (BlendMode::Difference, 0.5, false, 1, false),
            (BlendMode::Difference, 1.0, true, usize::from(what == "tiles"), what != "tiles"),
        ] {
            let (d, mut n) = in_pieces(what);
            for item in &mut n.appearance.items {
                *item.overprint_mut() = overprint;
                match item {
                    AppearanceItem::Fill(f) => (f.blend, f.opacity) = (blend, opacity),
                    AppearanceItem::Stroke(st) => (st.blend, st.opacity) = (blend, opacity),
                }
            }
            let t = text(&over_page(d, n, BlendMode::Normal));
            let case = format!("{what}, {blend:?}, {opacity}, overprint {overprint}");
            assert_eq!((t.matches("/Itrue").count(), t.contains("/S/Alpha")), (isolated, open), "{case}: {t}");
            assert_eq!(t.contains("/BM/Difference"), blend == BlendMode::Difference, "{case}: {t}");
        }
    }
}

/// The group of an overprinting stroke isolates as that of another stroke in a file that discards overprints,
/// and where its brush art blends: that would reach the art below the stroke.
#[test]
fn the_group_of_an_overprinting_stroke_isolates_without_overprint_or_with_blending_art() {
    let mut discard = PdfOptions::uncompressed();
    discard.settings.advanced.overprint = Overprint::Discard;
    for (what, options) in [("brush art", discard), ("brush art that blends", PdfOptions::uncompressed())] {
        let (d, mut n) = in_pieces(what);
        if let Some(st) = n.appearance.stroke_mut() {
            (st.blend, st.overprint) = (BlendMode::Difference, true);
        }
        let bytes = export(&over_page(d, n, BlendMode::Normal), &options).unwrap();
        let t = String::from_utf8_lossy(&bytes).replace(' ', "");
        assert_eq!((t.matches("/Itrue").count(), t.contains("/S/Alpha")), (1, false), "{what}: {t}");
    }
}

/// Where two objects of a tile drawn as its objects overlap in a fill with a blend mode, the file shows the
/// color of the upper one beside the lower one.
#[test]
fn the_objects_of_a_tile_in_a_blending_fill_do_not_blend_with_each_other() {
    let mut d = page();
    let mut upper = square(solid(BLUE), false);
    upper.transform(Affine::translate((20.0, 0.0)), false);
    let mut lower = square(solid(YELLOW), false);
    lower.transform(Affine::translate((-10.0, 0.0)), false);
    let mut n = square(far_pattern(&mut d, vec![lower, upper]), false);
    if let Some(f) = n.appearance.fill_mut() {
        f.blend = BlendMode::Difference;
    }
    let file = export(&over_page(d, n, BlendMode::Normal), &PdfOptions::default()).unwrap();
    let drawn = render_artboard(&import(&file).unwrap());
    // Yellow ends at 60 and blue starts at 50.
    let (over, beside) = (drawn.over_white(55, 50), drawn.over_white(65, 50));
    let off = [0, 1, 2].map(|i| over[i].abs_diff(beside[i]));
    assert!(off.into_iter().max() <= Some(3), "{over:?}, not {beside:?}");
    // Blue over the light green page in Difference.
    assert!(beside[0].abs_diff(200 - BLUE[0]) <= 3 && beside[1].abs_diff(240 - BLUE[1]) <= 3, "{beside:?}");
}

/// A paint below 100% opacity that is drawn in pieces is a group already, which takes the mode of
/// the object once.
#[test]
fn a_see_through_paint_in_pieces_needs_no_second_group() {
    let mut fill = square(diamond(), false);
    let mut along = square(Paint::None, true);
    if let Some(st) = along.appearance.stroke_mut() {
        st.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        st.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
    }
    let mut groups = vec![];
    for opacity in [1.0, 0.5] {
        if let Some(f) = fill.appearance.fill_mut() {
            f.opacity = opacity;
        }
        if let Some(st) = along.appearance.stroke_mut() {
            st.opacity = opacity;
        }
        groups.extend([&fill, &along].map(|n| isolated_groups(page(), n.clone())));
    }
    assert_eq!(groups, [1; 4], "a fill and a stroke at 100% and 50%");
}

/// Each line of type is drawn by itself, and so is each letter along a curve, so those that overlap are a
/// group.
#[test]
fn letters_of_type_drawn_apart_that_overlap_are_a_group() {
    for (letters, leading, curved, groups) in
        [("RR", 48.0, false, 0), ("R\nR", 48.0, false, 0), ("R\nR", 10.0, false, 1), ("R\n\nR", 5.0, false, 1), ("RR", 48.0, true, 1)]
    {
        let style = CharStyle { size: 40.0, fill: solid(YELLOW), leading: Some(leading), ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 50.0), letters, style);
        if curved {
            // A valley: the letters on its two sides lean into each other.
            let sides = [Point::new(30.0, 40.0), Point::new(50.0, 60.0), Point::new(70.0, 40.0)];
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&sides, false));
            (text.kind, text.xf) = (vectorcraft_doc::TextKind::OnPath { path, start: 0.0, end: None }, Affine::IDENTITY);
        }
        let found = isolated_groups(page(), Node::new(NodeId(0), NodeKind::Text(Box::new(text))));
        assert_eq!(found, groups, "{letters:?}, leading {leading}, along a curve: {curved}");
    }
}

/// The process inks and each spot ink of an image from a PSD file are images of their own.
#[test]
fn an_image_with_a_spot_plate_is_a_group() {
    use vectorcraft_doc::ImageObject;
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let plate = |name: &str, cmyk| InkPlate { name: name.into(), cmyk, data: vec![128] };
    let inks = vec![plate("Black", [0.0, 0.0, 0.0, 1.0]), plate("Varnish", [0.0; 4])];
    let mut d = page();
    d.images.insert("psd".into(), vectorcraft_doc::ImageBlob::psd_separated_tiff(&Separated::new(1, 1, inks).unwrap(), None, None, None).unwrap());
    d.swatches.push(vectorcraft_color::Swatch { name: "Varnish".into(), paint: solid(BLUE), global: true, spot: true });
    let image =
        ImageObject { key: "psd".into(), width: 1, height: 1, xf: Affine::scale(40.0), link: None, placement: Default::default(), pixels: None };
    assert_eq!(isolated_groups(d, Node::new(NodeId(0), NodeKind::Image(Box::new(image)))), 1);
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
        assert!(t.contains("/OPtrue"), "{t}");
        assert_eq!(groups_of_art(&t), (0, 1), "in a symbol: {in_symbol}: {t}");
    }
}

/// A blending object in a placed document meets the page, as on the canvas: the group of the placed
/// document starts from the page.
#[test]
fn a_blending_object_in_a_blended_placed_document_is_in_no_isolated_group() {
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
    let t = text(&over_page(d, Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed))), BlendMode::Screen));
    assert_eq!(groups_of_art(&t), (0, 1), "{t}");
    assert!(t.contains("/BM/Screen") && t.contains("/BM/Multiply"), "{t}");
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

/// A blending object in a translucent group of a symbol meets the art below that group and, as on the
/// canvas, the page below the instance. With an isolated group of its own it meets neither.
#[test]
fn a_blending_object_in_a_translucent_group_reaches_below_its_symbol() {
    let groups = [false, true].map(|isolate| {
        let mut inner = square(solid(YELLOW), false);
        inner.blend = BlendMode::Multiply;
        let mut group = Node::group(NodeId(0), vec![Arc::new(inner)]);
        (group.opacity, group.isolate) = (0.5, isolate);
        let mut d = page();
        let n = instance(&mut d, vec![group, square(solid(BLUE), false)]);
        isolated_groups(d, n)
    });
    assert_eq!(groups, [0, 2], "the instance's group and that in the symbol");
}

/// Type at `x` of the color bitmap glyph `count` times, painted with `fill`. Each bitmap is 40 pt wide,
/// and the next one starts after about half of it.
fn bitmap_glyphs(x: f64, count: usize, fill: Paint) -> Node {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};

    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(true).unwrap());
    let style = CharStyle { font_family: colour_bitmap_family(true).into(), size: 40.0, fill, ..Default::default() };
    let glyphs = COLOUR_CHAR.to_string().repeat(count);
    Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 70.0), &glyphs, style))))
}

/// Color bitmap glyphs of one type object that overlap take its blend mode once, on the canvas and in
/// the file read back. One glyph is one image, without a group.
#[test]
fn overlapping_bitmap_glyphs_take_the_blend_mode_of_their_type_once() {
    for fill in [Paint::None, solid(BLUE)] {
        assert_eq!([1, 2].map(|count| isolated_groups(page(), bitmap_glyphs(20.0, count, fill.clone()))), [0, 1], "{fill:?}");
    }
    let d = over_page(page(), bitmap_glyphs(20.0, 2, Paint::None), BlendMode::Difference);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    for (what, drawn) in [("canvas", render_artboard(&d)), ("file", render_artboard(&back))] {
        // Taken twice, the mode would give the page's color back where both glyphs are.
        let (once, both) = (drawn.over_white(30, 50), drawn.over_white(50, 50));
        assert_ne!(once, [200, 240, 200], "{what}: the first glyph shows");
        let off = [0, 1, 2].map(|i| once[i].abs_diff(both[i]));
        assert!(off.into_iter().max() <= Some(3), "{what}: {both:?}, not {once:?}");
    }
}

/// Each type object with one color bitmap glyph paints once when its fill shows nothing.
/// A symbol that holds two such objects needs a group to blend them together.
#[test]
fn bitmap_glyphs_in_separate_type_objects_paint_apart() {
    let empty = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![]))));
    for fill in [Paint::None, empty] {
        let glyph = |x: f64| bitmap_glyphs(x, 1, fill.clone());
        let groups = [vec![glyph(20.0)], vec![glyph(20.0), glyph(40.0)]].map(|glyphs| {
            let mut d = page();
            let n = instance(&mut d, glyphs);
            isolated_groups(d, n)
        });
        assert_eq!(groups, [0, 1], "{fill:?}");
    }
}
