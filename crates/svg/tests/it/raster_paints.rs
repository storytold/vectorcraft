//! Paints SVG can't express: freeform gradients fill and stroke objects as an `<image>` of their
//! colour field clipped to the shape (or the stroke's outline), and the SVG reads back looking as
//! the canvas paints it.

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use std::sync::Arc;
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, LineJoin, Node, NodeId, NodeKind, OpacityMask, PatternDef, StrokeAlign, Symbol, TextKind,
    TextObject,
};
use vectorcraft_svg::{ExportOptions, ImageMode, SHARED_IMAGE_SIZE, export_full, import};
use vectorcraft_testkit::format::base64_decode;
use vectorcraft_testkit::raster::{assert_similar, channel_diff, render_artboard, render_region};

/// Red at the top left, blue at the bottom right, a half-transparent green at the top right.
fn freeform() -> Paint {
    let p = |x, y, c, opacity| FreeformPoint { opacity, spread: 0.1, ..FreeformPoint::new(Point::new(x, y), c) };
    let f = Freeform {
        points: vec![
            p(30.0, 30.0, Color::rgb(1.0, 0.0, 0.0), 1.0),
            p(170.0, 130.0, Color::rgb(0.0, 0.0, 1.0), 1.0),
            p(170.0, 30.0, Color::rgb(0.0, 1.0, 0.0), 0.5),
        ],
        ..Default::default()
    };
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(f);
    Paint::Gradient(Box::new(g))
}

/// A 200 × 160 document holding `n`.
fn doc_with(mut n: Node) -> Document {
    let mut d = Document::new(200.0, 160.0);
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The data of the one embedded PNG.
fn png_of(svg: &str) -> image::RgbaImage {
    let data = svg.split("data:image/png;base64,").nth(1).expect("an embedded PNG").split('"').next().unwrap();
    let decoded = craft_image_codecs::decode(&base64_decode(data).unwrap()).unwrap();
    image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap()
}

#[test]
fn freeform_points_that_share_a_model_are_written_as_their_mix() {
    let mid = |a: Color, b: Color| {
        let p = |x, c| FreeformPoint::new(Point::new(x, 80.0), c);
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform = Some(Freeform { points: vec![p(40.0, a), p(160.0, b)], ..Default::default() });
        let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
        let d = doc_with(Node::path(NodeId(0), shape, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)));
        let png = png_of(&export_full(&d, &ExportOptions::default(), None).svg);
        png.get_pixel(png.width() / 2, png.height() / 2).0
    };
    let near = |got: [u8; 4], want: [u8; 4]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3);
    let got = mid(Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let want = Color::cmyk(0.5, 0.0, 0.0, 0.5).to_rgba8(1.0);
    assert!(near(got, want), "CMYK: {got:?} vs {want:?}");
    let got = mid(Color::lab(90.0, -60.0, 40.0), Color::lab(30.0, 60.0, -40.0));
    let want = Color::lab(60.0, 0.0, 0.0).to_rgba8(1.0);
    assert!(near(got, want), "Lab: {got:?} vs {want:?}");
    let got = mid(Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    let want = Color::rgb(0.5, 0.0, 0.5).to_rgba8(1.0);
    assert!(near(got, want), "RGB: {got:?} vs {want:?}");
}

#[test]
fn a_freeform_fill_is_an_image_clipped_to_the_shape() {
    let shape = shapes::ellipse(Rect::new(20.0, 20.0, 180.0, 140.0));
    let d = doc_with(Node::path(NodeId(0), shape, Appearance::basic(freeform(), Paint::None, 0.0)));
    let o = export_full(&d, &ExportOptions::default(), None);
    let svg = &o.svg;
    assert!(!svg.contains("linearGradient"), "{svg}");
    assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
    assert!(svg.contains("<clipPath") && svg.contains("<g clip-path=\"url(#clip-path-1)\">"), "{svg}");
    assert!(o.warnings.iter().any(|w| w.contains("freeform")), "{:?}", o.warnings);
    // The image is the colour field over the shape's box, straight alpha: the green point is
    // half transparent.
    let png = png_of(svg);
    let (w, h) = png.dimensions();
    assert!((8..=256).contains(&w) && (8..=256).contains(&h), "{w}×{h}");
    let b = Rect::new(20.0, 20.0, 180.0, 140.0);
    let Paint::Gradient(g) = freeform() else { panic!("a gradient") };
    let field = g.freeform.unwrap().field(spread_scale(b));
    for (x, y) in [(2, 2), (w / 2, h / 2), (w - 3, 2), (w - 3, h - 3)] {
        let at = Point::new(b.x0 + (x as f64 + 0.5) * b.width() / w as f64, b.y0 + (y as f64 + 0.5) * b.height() / h as f64);
        let ([r, g, bl], a) = field.sample(at);
        let want = [r, g, bl, a].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as i32);
        let got = png.get_pixel(x, y).0.map(i32::from);
        assert!(want.iter().zip(got).all(|(w, g)| (w - g).abs() <= 1), "({x}, {y}): {got:?} vs {want:?}");
    }
    // Read back, it looks as the canvas paints the gradient.
    let back = import(svg).unwrap();
    let mut images = 0;
    back.walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 1, "the image comes back (in its clip group)");
    assert_similar(&render_artboard(&d), &render_artboard(&back), 12.0, 0.01);
}

#[test]
fn a_freeform_stroke_is_an_image_clipped_to_the_stroke_outline() {
    // An outside stroke's outer half lies past the box the gradient is placed on.
    for align in [StrokeAlign::Center, StrokeAlign::Inside, StrokeAlign::Outside] {
        let shape = shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 120.0));
        let mut ap = Appearance::basic(Paint::solid(Color::WHITE), freeform(), 16.0);
        if let Some(AppearanceItem::Stroke(s)) = ap.items.get_mut(1) {
            (s.opacity, s.align) = (0.8, align);
        }
        let region = vectorcraft_effects::stroke::outline_region(&shape, FillRule::NonZero, ap.stroke().unwrap());
        let d = doc_with(Node::path(NodeId(0), shape, ap));
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(svg.matches("<image ").count(), 1, "{align:?}: {svg}");
        assert!(svg.contains("opacity=\"0.8\"") && !svg.contains("linearGradient"), "{align:?}: {svg}");
        // The outline is already on its side: no second clip or mask for the alignment.
        assert_eq!((svg.matches("<clipPath").count(), svg.matches("<mask").count()), (1, 0), "{align:?}: {svg}");
        let back = import(&svg).unwrap();
        // The clip, which paints nothing itself, is the one clean path that Outline Stroke makes.
        let mut clip = vec![];
        back.walk(|n| {
            if let (Some(path), true) = (n.path_data(), n.appearance.items.iter().all(|i| i.paint().is_none())) {
                clip.extend(path.subpaths.iter().map(|s| s.anchors.len()));
            }
        });
        assert_eq!(clip, region.subpaths.iter().map(|s| s.anchors.len()).collect::<Vec<_>>(), "{align:?}: {svg}");
        assert_similar(&render_artboard(&d), &render_artboard(&back), 12.0, 0.01);
    }
}

/// A centered stroke's miter reaches past the box a freeform gradient is placed on (the path's box
/// grown by half the weight): the image covers the tip in the colors the canvas gives it, those at
/// the box's edge, also when a point lies past the box.
#[test]
fn a_freeform_stroke_is_painted_to_the_tip_of_its_miter() {
    let p = |y, c| FreeformPoint::new(Point::new(100.0, y), c);
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.freeform = Some(Freeform { points: vec![p(20.0, Color::rgb(0.0, 1.0, 0.0)), p(60.0, Color::rgb(1.0, 0.0, 0.0))], ..Default::default() });
    let mut ap = Appearance::basic(Paint::None, Paint::Gradient(Box::new(g)), 8.0);
    for item in &mut ap.items {
        if let AppearanceItem::Stroke(s) = item {
            s.miter_limit = 10.0;
        }
    }
    // The miter's tip runs up to y 23.5 and the gradient's box starts at y 36, so row 30 of pixel
    // column 100 is inside the tip and past the box.
    let peak = craft_geom::SubPath::polyline(&[Point::new(85.0, 100.0), Point::new(100.0, 40.0), Point::new(115.0, 100.0)], false);
    let d = doc_with(Node::path(NodeId(0), craft_geom::PathData::single(peak), ap));
    let back = import(&export_full(&d, &ExportOptions::default(), None).svg).unwrap();
    let (want, got) = (render_artboard(&d).over_white(100, 30), render_artboard(&back).over_white(100, 30));
    assert!(want[2] < 40, "the canvas paints the tip: {want:?}");
    assert!(want.iter().zip(got).all(|(w, g)| w.abs_diff(g) <= 16), "{got:?} vs {want:?}");
}

/// The canvas draws a pattern's tile as an image whose scale is a power of two, and the edge of a
/// freeform gradient has the colors of the cells that size asks for. The image in the `<pattern>` has
/// them too, in a tile drawn larger or smaller than its own size.
#[test]
fn a_freeform_gradient_in_a_tile_has_the_edge_colors_of_the_size_the_canvas_draws() {
    // The gradient's box is 40 units wide from 8, and the center of its first cell on the canvas is
    // halfway between the points. At 1.5 times its size the canvas draws the tile at 4 pixels a unit,
    // so the box is 64 cells wide, and at a quarter of its size at half a pixel a unit, so the box is 8
    // cells wide. At the tile's own size it would be 32 cells wide.
    for (scale, red, y, (px, py)) in [(1.5, 8.625, 28.625, (18, 86)), (0.25, 13.0, 25.5, (3, 12))] {
        let points = [(8.0, Color::rgb(0.0, 1.0, 0.0)), (red, Color::rgb(1.0, 0.0, 0.0))];
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform = Some(Freeform { points: points.map(|(x, c)| FreeformPoint::new(Point::new(x, y), c)).to_vec(), ..Default::default() });
        let mut ap = Appearance::basic(Paint::None, Paint::Gradient(Box::new(g)), 8.0);
        for item in &mut ap.items {
            if let AppearanceItem::Stroke(s) = item {
                s.align = StrokeAlign::Outside;
            }
        }
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(12.0, 12.0, 44.0, 44.0)), ap);
        let tiles = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(scale) };
        let mut d = doc_with(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)), Appearance::basic(tiles, Paint::None, 0.0)));
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
        d.patterns.push(def);
        let back = import(&export_full(&d, &ExportOptions::default(), None).svg).unwrap();
        // In the stroke's outer band, past the box, two pixels a point.
        let [want, got] = [&d, &back].map(|d| render_region(d, d.artboards[0].rect, 2.0).over_white(px, py));
        assert!(want[0] > 80 && want[1] > 80, "{scale}: the canvas mixes both points there: {want:?}");
        assert!((0..3).all(|i| got[i].abs_diff(want[i]) <= 24), "{scale}: {got:?}, not {want:?}");
    }
}

/// A symbol at its own size in a tile uses the same freeform pixels as art painted directly.
#[test]
fn a_freeform_fill_in_a_tile_keeps_its_pixels_when_placed_in_a_symbol() {
    // The tile's pixel cap gives the gradient 32 canvas cells across. Rounding the tile scale up
    // to 1 would give it 64 and move the first cell's center between the two points.
    let [direct, symbol] = [false, true].map(|in_symbol| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let points = [(0.0, Color::rgb(0.0, 1.0, 0.0)), (1.25, Color::rgb(1.0, 0.0, 0.0))];
        g.freeform = Some(Freeform { points: points.map(|(x, c)| FreeformPoint::new(Point::new(x, 40.0), c)).to_vec(), ..Default::default() });
        let shape = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0));
        let art = Node::path(NodeId(0), shape, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        let tiles = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let mut doc = doc_with(small_square(tiles));
        let art = if in_symbol {
            doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
            Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })
        } else {
            art
        };
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        // The art is away from the edges: the box of an instance, taken without its symbol, would
        // otherwise reach into the next tiles, which are then written too.
        def.tile = Rect::new(-700.0, -700.0, 800.0, 800.0);
        doc.patterns.push(def);
        let svg = export_full(&doc, &ExportOptions::default(), None).svg;
        assert_eq!(svg.matches("<use ").count(), usize::from(in_symbol));
        assert_eq!(svg.matches("<image ").count(), 1);
        png_of(&svg)
    });
    assert!(direct == symbol, "direct and symbol fills have different PNG pixels");
}

/// A pattern inside the tiles of another is written again for each size the canvas draws it at when
/// its images depend on that size, up to a limit, and once when they don't.
#[test]
fn a_nested_tile_with_a_freeform_gradient_is_written_for_each_size_it_is_drawn_at() {
    let square = |side: f64, paint: Paint| {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::basic(paint, Paint::None, 0.0))
    };
    // How many tiles are written for a page with a square of the outer pattern at each of `scales`, and
    // whether the export warns that one stands in for another size.
    let written = |inner: Node, scales: &[f64]| {
        let mut d = Document::new(200.0, 160.0);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(square(20.0, freeform())) });
        let outer = square(40.0, Paint::Pattern { pattern: "Inner".into(), xf: Affine::IDENTITY });
        for (name, art, side) in [("Inner", inner, 20.0), ("Outer", outer, 40.0)] {
            let mut def = PatternDef::new(name, vec![Arc::new(art)]);
            def.tile = Rect::new(0.0, 0.0, side, side);
            d.patterns.push(def);
        }
        for (i, &scale) in scales.iter().enumerate() {
            // Each placement is one of its own, also at the same scale.
            let xf = Affine::translate((i as f64, 0.0)) * Affine::scale(scale);
            let mut n = square(100.0, Paint::Pattern { pattern: "Outer".into(), xf });
            n.id = d.alloc_id();
            d.insert(d.default_layer(), 0, n).unwrap();
        }
        let out = export_full(&d, &ExportOptions::default(), None);
        (out.svg.matches("<pattern ").count(), out.warnings.iter().any(|w| w == SHARED_IMAGE_SIZE))
    };
    assert_eq!(written(square(20.0, freeform()), &[1.0, 4.0]), (2 + 2, false));
    assert_eq!(written(square(20.0, freeform()), &[1.0, 1.0]), (2 + 1, false), "both show the inner tile at one size");
    assert_eq!(written(square(20.0, Paint::solid(Color::BLACK)), &[1.0, 4.0]), (2 + 1, false));
    // A symbol that holds the gradient makes the tile depend on the size too.
    let mark = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    assert_eq!(written(mark, &[1.0, 4.0]), (2 + 2, false));
    let many: Vec<f64> = (-6..=3).map(|k| 2f64.powi(k)).collect();
    assert_eq!(written(square(20.0, freeform()), &many), (10 + 8, true));
}

/// The sizes in pixels of the embedded images of `svg`, in file order.
fn image_sizes(svg: &str) -> Vec<(u32, u32)> {
    svg.split("<image ").skip(1).filter(|image| image.contains("data:image/png")).map(|image| png_of(image).dimensions()).collect()
}

/// Black to blue inward from the outline.
fn contour() -> Paint {
    let stops = vec![vectorcraft_color::GradientStop::new(0.0, Color::BLACK), vectorcraft_color::GradientStop::new(1.0, Color::rgb(0.0, 0.5, 1.0))];
    let settings = vectorcraft_color::ContourGradient { distance: 5.0, ..Default::default() };
    Paint::Gradient(Box::new(GradientPaint { contour: Some(settings), ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) }))
}

/// An inside-aligned contour stroke paints nothing when its even-odd interior is empty.
#[test]
fn an_empty_contour_stroke_outline_writes_no_first_stop_path() {
    let mut shape = shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0));
    shape.subpaths.extend(shape.subpaths.clone());
    let mut appearance = Appearance::basic(Paint::None, contour(), 4.0);
    appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
    let mut art = Node::path(NodeId(0), shape, appearance);
    let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
    *rule = FillRule::EvenOdd;

    let out = export_full(&doc_with(art), &ExportOptions::default(), None);
    assert!(!out.svg.contains("<image"), "{}", out.svg);
    assert!(!out.warnings.iter().any(|w| w.contains("first color stop")), "{:?}", out.warnings);
}

/// A square of 20 units filled with `paint`.
fn small_square(paint: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0))
}

/// The gradients drawn as pixels in an enlarged tile have the pixels of their size on the page, so
/// dither's noise is as fine there as outside of tiles. A tile that is not enlarged keeps the pixels of
/// its own size.
#[test]
fn gradient_images_in_a_tile_are_sampled_for_the_size_on_the_page() {
    use vectorcraft_color::GradientMethod;
    let images = |art: Node, xf: Affine| {
        let tiles = Paint::Pattern { pattern: "Tile".into(), xf };
        let mut d = doc_with(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)), Appearance::basic(tiles, Paint::None, 0.0)));
        d.raster_effects_ppi = 72.0;
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(small_square(shallow(true))) });
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 40.0, 40.0);
        d.patterns.push(def);
        image_sizes(&export_full(&d, &ExportOptions::default(), None).svg)
    };
    let mark = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    for art in [small_square(shallow(true)), small_square(blue_yellow(GradientMethod::Perceptual)), mark()] {
        assert_eq!(images(art.clone(), Affine::IDENTITY), [(20, 20)]);
        assert_eq!(images(art.clone(), Affine::scale(0.5)), [(20, 20)]);
        assert_eq!(images(art.clone(), Affine::scale(8.0)), [(160, 160)]);
        assert_eq!(images(art, Affine::scale_non_uniform(4.0, 1.0)), [(80, 20)]);
    }
    let [own, enlarged] = [1.0, 8.0].map(|scale| images(small_square(contour()), Affine::scale(scale)));
    let ([(own, _)], [(enlarged, _)]) = (own.as_slice(), enlarged.as_slice()) else { panic!("one image each: {own:?}, {enlarged:?}") };
    assert!(*enlarged >= own * 6, "{enlarged} pixels across at 8 times the size, {own} at its own");

    // The whole stroke is inside the tile, so one instance shows it.
    let outlined = Appearance::basic(Paint::None, blue_yellow(GradientMethod::Perceptual), 4.0);
    let stroke = Node::path(NodeId(0), shapes::rectangle(Rect::new(6.0, 6.0, 26.0, 26.0)), outlined);
    let [own, enlarged] = [1.0, 8.0].map(|scale| images(stroke.clone(), Affine::scale(scale)));
    let ([(own, _)], [(enlarged, _)]) = (own.as_slice(), enlarged.as_slice()) else { panic!("one image each: {own:?}, {enlarged:?}") };
    assert!(enlarged.abs_diff(own * 8) <= 8, "{enlarged} pixels across at 8 times the size, {own} at its own");
}

/// An enlarged tile retries a contour at its own density when page sampling exceeds the edge limit.
#[test]
fn a_contour_image_in_an_enlarged_tile_retries_at_its_own_density() {
    use vectorcraft_effects::contour::ContourRaster;

    let tiles = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(64.0) };
    let mut doc = doc_with(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)), Appearance::basic(tiles, Paint::None, 0.0)));
    doc.raster_effects_ppi = 72.0;

    // Across 99 pt, these 300 four-cubic circles need 19,200 edges at 0.25/64 pt,
    // 9,600 at the coarse tolerance of 99/4096 pt, and 2,400 at their own 0.25 pt.
    let mut shape = craft_geom::PathData::default();
    for row in 0..15 {
        for col in 0..20 {
            let (x, y) = (1.0 + 5.0 * f64::from(col), 1.0 + 5.0 * f64::from(row));
            shape.subpaths.extend(shapes::ellipse(Rect::new(x, y, x + 4.0, y + 4.0)).subpaths);
        }
    }
    let art = Node::path(doc.alloc_id(), shape, Appearance::basic(contour(), Paint::None, 0.0));
    let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 102.0, 77.0);
    doc.patterns.push(def);

    let out = export_full(&doc, &ExportOptions::default(), None);
    let enlarged = image_sizes(&out.svg);
    assert_eq!(enlarged.len(), 1);
    assert!(out.warnings.iter().any(|w| w == ContourRaster::REDUCED_WARNING), "{:?}", out.warnings);

    let fill = doc.node_mut_at(&[0, 0]).unwrap().appearance.fill_mut().unwrap();
    let Paint::Pattern { xf, .. } = &mut fill.paint else { panic!("expected a pattern") };
    *xf = Affine::IDENTITY;
    let own = export_full(&doc, &ExportOptions::default(), None);
    assert_eq!(enlarged, image_sizes(&own.svg));
}

/// A tile inside another is written again when the outer one is shown at another size, also where that
/// one shrinks what the inner one enlarges, and where two slants stretch the inner one along other axes.
#[test]
fn gradient_images_in_a_nested_tile_follow_the_size_of_the_outer_tile() {
    let images = |inner: Affine, placements: [Affine; 2]| {
        let page = |pattern: &str, xf: Affine| {
            let paint = Paint::Pattern { pattern: pattern.into(), xf };
            Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)), Appearance::basic(paint, Paint::None, 0.0))
        };
        let mut d = doc_with(page("Outer", placements[0]));
        d.raster_effects_ppi = 72.0;
        let mut second = page("Outer", placements[1]);
        second.id = d.alloc_id();
        d.insert(d.default_layer(), 1, second).unwrap();
        for (name, art, tile) in [
            ("Inner", small_square(shallow(true)), Rect::new(0.0, 0.0, 40.0, 40.0)),
            ("Outer", page("Inner", inner), Rect::new(0.0, 0.0, 200.0, 160.0)),
        ] {
            let mut def = PatternDef::new(name, vec![Arc::new(art)]);
            def.tile = tile;
            d.patterns.push(def);
        }
        let mut sizes = image_sizes(&export_full(&d, &ExportOptions::default(), None).svg);
        sizes.sort_unstable();
        sizes
    };
    assert_eq!(images(Affine::scale(8.0), [Affine::scale(0.25), Affine::IDENTITY]), [(40, 40), (160, 160)]);
    let diagonal = std::f64::consts::FRAC_1_SQRT_2;
    let turned = Affine::new([diagonal, diagonal, -diagonal, diagonal, 0.0, 0.0]);
    let slant = |across: f64| Affine::new([1.0, 0.0, across, 1.0, 0.0, 0.0]);
    assert_eq!(images(turned, [slant(1.0), slant(-1.0)]), [(20, 32), (32, 20)]);
}

/// The sizes of symbols inside one another multiply, and rounding each of them up to a power of two
/// does not.
#[test]
fn a_gradient_image_in_nested_symbols_is_not_much_larger_than_shown() {
    let mut d = Document::new(200.0, 160.0);
    d.raster_effects_ppi = 72.0;
    let mut art = small_square(shallow(true));
    for name in ["A", "B", "C", "D", "E", "F"] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::scale(1.04) });
    }
    d.insert(d.default_layer(), 0, art).unwrap();
    let sizes = image_sizes(&export_full(&d, &ExportOptions::default(), None).svg);
    let [(across, _)] = sizes.as_slice() else { panic!("one image: {sizes:?}") };
    // The square is 25 points wide on the page.
    assert!((26..=80).contains(across), "{across} pixels across");
}

/// The canvas can draw a tile at another scale along x than along y. A symbol that turns the art in such
/// a tile by a right angle swaps the two, also for the symbol inside it.
#[test]
fn a_freeform_gradient_in_a_symbol_turned_in_a_tile_has_the_pixels_of_its_own_axes() {
    let mut d = Document::new(200.0, 160.0);
    d.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(small_square(freeform())) });
    let child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::scale(0.5) });
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(child) });
    let turned = Affine::new([0.0, 2.0, -2.0, 0.0, 60.0, 20.0]);
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: turned });
    // At 8 times its size the tile would be 32,768 pixels wide. The canvas draws it 2,048 wide, half a
    // point across for each of its units and 8 points down.
    let mut def = PatternDef::new("Tile", vec![Arc::new(instance)]);
    def.tile = Rect::new(0.0, 0.0, 2048.0, 64.0);
    d.patterns.push(def);
    let mut art = small_square(Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(8.0) });
    art.id = d.alloc_id();
    d.insert(d.default_layer(), 0, art).unwrap();
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    assert_eq!(svg.matches("<symbol ").count(), 2, "{svg}");
    // 8 points across the page for each unit of the square's width: 128 cells, 16 for its height.
    assert_eq!(image_sizes(&svg), [(128, 16)]);
}

/// Outlined type drawn at 4 times its size keeps the pixels of that size in a tile drawn at a quarter.
#[test]
fn a_freeform_fill_of_enlarged_outlined_type_keeps_its_pixels_in_a_reduced_tile() {
    let sizes = |in_tile: bool| {
        let mut t = TextObject::point(Point::ZERO, "Type", CharStyle { fill: freeform(), ..Default::default() });
        t.xf = Affine::translate((10.0, 60.0)) * Affine::scale(4.0);
        let text = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        let d = if in_tile {
            let tiles = Paint::Pattern { pattern: "Tile".into(), xf: Affine::scale(0.25) };
            let mut d = doc_with(small_square(tiles));
            let mut def = PatternDef::new("Tile", vec![Arc::new(text)]);
            def.tile = Rect::new(-200.0, -200.0, 400.0, 400.0);
            d.patterns.push(def);
            d
        } else {
            doc_with(text)
        };
        image_sizes(&export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None).svg)
    };
    let direct = sizes(false);
    assert_eq!(direct.len(), 1);
    assert_eq!(sizes(true), direct);
}

/// Shrinking the outer symbol cancels the inner symbol's enlargement for page sampling.
#[test]
fn a_gradient_image_in_a_shrunk_outer_symbol_uses_the_combined_scale() {
    let mut doc = Document::new(200.0, 160.0);
    doc.raster_effects_ppi = 72.0;
    doc.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(small_square(shallow(true))) });
    let child = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::scale(64.0) });
    doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(child) });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::scale(1.0 / 64.0) });
    doc.insert(doc.default_layer(), 0, instance).unwrap();

    assert_eq!(image_sizes(&export_full(&doc, &ExportOptions::default(), None).svg), [(20, 20)]);
}

/// An outer shear cancels the child's inverse shear, while an outer scale enlarges the sheared child
/// along both axes. Each image has enough pixels for the resulting placement.
#[test]
fn gradient_images_in_nested_symbols_follow_the_placed_axes() {
    let shear = Affine::new([1.0, 0.0, 2.0, 1.0, 0.0, 0.0]);
    let mut d = Document::new(300.0, 160.0);
    d.raster_effects_ppi = 72.0;
    d.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(small_square(shallow(true))) });
    let child = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: shear.inverse() });
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(child) });
    for (index, xf) in [shear, Affine::translate((180.0, 40.0)) * Affine::scale(4.0)].into_iter().enumerate() {
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf });
        d.insert(d.default_layer(), index, instance).unwrap();
    }
    let sizes = image_sizes(&export_full(&d, &ExportOptions::default(), None).svg);
    let [unslanted, (across, down)] = sizes.as_slice() else { panic!("one image per placement: {sizes:?}") };
    assert_eq!(*unslanted, (20, 20));
    assert!(*across >= 80 && f64::from(*down) >= 80.0 * 5f64.sqrt(), "{across} × {down} pixels for the scaled shear");
}

/// Instances of a symbol share its definition where its images fit their sizes: a gradient drawn as
/// pixels gets another for each power of two that instances are enlarged by, up to a limit.
#[test]
fn gradient_images_in_a_symbol_are_sampled_for_the_sizes_of_its_instances() {
    let export = |paint: Paint, xfs: &[Affine], options: &ExportOptions| {
        let mut d = Document::new(200.0, 160.0);
        d.raster_effects_ppi = 72.0;
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(small_square(paint)) });
        for &xf in xfs {
            let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        let out = export_full(&d, options, None);
        assert_eq!(out.svg.matches("<use ").count(), xfs.len(), "{}", out.svg);
        (out.svg.matches("<symbol ").count(), image_sizes(&out.svg), out.warnings.iter().any(|w| w == SHARED_IMAGE_SIZE))
    };
    let options = ExportOptions::default();
    // Turned, moved and shrunk instances use the one of the symbol's own size, and 3 and 3.5 times share
    // the one of 4 times.
    let turned = Affine::new([0.6, 0.8, -0.8, 0.6, 90.0, 40.0]);
    let xfs = [Affine::IDENTITY, Affine::scale(3.0), Affine::scale(0.5), turned, Affine::scale(3.5)];
    assert_eq!(export(shallow(true), &xfs, &options), (2, vec![(20, 20), (80, 80)], false));
    // The canvas draws a shrunk freeform gradient on fewer cells, which changes the colors at its edges.
    let (symbols, sizes, _) = export(freeform(), &xfs, &options);
    let [(own, _), (enlarged, _), (shrunk, _)] = sizes.as_slice() else { panic!("three images: {sizes:?}") };
    assert_eq!((symbols, *enlarged, shrunk), (3, own * 4, own));
    // A gradient that stays a vector gradient needs no second definition.
    assert_eq!(export(shallow(false), &xfs, &options), (1, vec![], false));
    // The SVG that the editor reads back holds each symbol once.
    let markers = ExportOptions { editor_markers: true, ..Default::default() };
    assert_eq!(export(shallow(true), &xfs, &markers), (1, vec![(20, 20)], false));
    let many: Vec<Affine> = (0..10).map(|k| Affine::scale_non_uniform(2f64.powi(k), 1.0)).collect();
    let (symbols, _, shares) = export(shallow(true), &many, &options);
    assert_eq!((symbols, shares), (8, true));
}

#[test]
fn a_cached_lab_tile_makes_its_outer_tile_depend_on_mask_context() {
    let tile = Rect::new(0.0, 0.0, 160.0, 160.0);
    let square = |paint| Node::path(NodeId(0), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0));
    let tiled = |name: &str| square(Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY });
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    let points = [(0.0, Color::lab(0.0, 0.0, 0.0)), (2.0, Color::lab(100.0, 0.0, 0.0))];
    g.freeform = Some(Freeform { points: points.map(|(x, c)| FreeformPoint::new(Point::new(x, 80.0), c)).to_vec(), ..Default::default() });
    let mut d = doc_with(tiled("Inner"));
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    for (name, art) in [("Inner", square(Paint::Gradient(Box::new(g)))), ("Outer", tiled("Inner"))] {
        let mut def = PatternDef::new(name, vec![Arc::new(art)]);
        def.tile = tile;
        d.patterns.push(def);
    }
    let mut outer = tiled("Outer");
    outer.id = d.alloc_id();
    d.insert(d.default_layer(), 1, outer).unwrap();
    let patterns = |d: &Document| export_full(d, &ExportOptions::default(), None).svg.matches("<pattern ").count();
    assert_eq!(patterns(&d), 2);

    let mut masked = square(Paint::solid(Color::BLACK));
    masked.id = d.alloc_id();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(tiled("Outer"), true)));
    d.insert(d.default_layer(), 2, masked).unwrap();
    assert_eq!(patterns(&d), 4);
}

/// Live type carries its scale on the `<text>`, so a pattern that fills its characters at two scales is
/// written for both when its images depend on the size, in type on a path too.
#[test]
fn a_freeform_tile_in_scaled_live_type_is_written_for_the_size_of_the_type() {
    let written = |on_path: bool, tile: Paint| {
        let mut d = Document::new(200.0, 160.0);
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(tile, Paint::None, 0.0));
        let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        for scale in [2.0, 4.0] {
            let fill = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
            let mut t = TextObject::point(Point::ZERO, "Type", CharStyle { fill, ..Default::default() });
            if on_path {
                t.kind = TextKind::OnPath { path: shapes::line(Point::ZERO, Point::new(60.0, 0.0)), start: 0.0, end: None };
            }
            t.xf = Affine::translate((20.0, 60.0)) * Affine::scale(scale);
            let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            d.insert(d.default_layer(), 0, n).unwrap();
        }
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(svg.matches("<text ").count(), 2, "the type stays live: {svg}");
        svg.matches("<pattern ").count()
    };
    for on_path in [false, true] {
        assert_eq!(written(on_path, freeform()), 2, "on a path: {on_path}");
        assert_eq!(written(on_path, Paint::solid(Color::BLACK)), 1, "on a path: {on_path}");
    }
}

#[test]
fn turned_type_on_a_path_shares_a_freeform_tile_at_the_same_size() {
    let mut d = Document::new(200.0, 160.0);
    let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let art = Node::path(NodeId(0), shapes::rectangle(tile), Appearance::basic(freeform(), Paint::None, 0.0));
    let mut def = PatternDef::new("Tile", vec![Arc::new(art)]);
    def.tile = tile;
    d.patterns.push(def);
    for turn in [-1.0, 1.0] {
        let rotation = Affine::new([0.0, turn, -turn, 0.0, 0.0, 0.0]);
        // Undo each quarter turn in the fill so both texts place the pattern at the same transform.
        let fill = Paint::Pattern { pattern: "Tile".into(), xf: rotation.inverse() };
        let mut t = TextObject::point(Point::ZERO, "Type", CharStyle { fill, ..Default::default() });
        t.kind = TextKind::OnPath { path: shapes::line(Point::ZERO, Point::new(60.0, 0.0)), start: 0.0, end: None };
        t.xf = Affine::translate((100.0, 80.0)) * rotation;
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(d.default_layer(), 0, n).unwrap();
    }
    let svg = export_full(&d, &ExportOptions::default(), None).svg;
    assert_eq!(svg.matches("<pattern ").count(), 1);
}

/// A rectangle filled with a freeform gradient of `colors`, from left to right.
fn freeform_between(colors: [Color; 2]) -> Node {
    let points = [40.0, 160.0].into_iter().zip(colors).map(|(x, c)| FreeformPoint::new(Point::new(x, 80.0), c)).collect();
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
    g.set_freeform(Freeform { points, ..Default::default() });
    let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
    Node::path(NodeId(0), shape, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0))
}

/// The canvas of a CMYK document draws the colors of a freeform gradient in the inks they separate
/// into, and so do the pixels of its image.
#[test]
fn a_freeform_gradient_of_a_cmyk_document_looks_as_on_the_canvas() {
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    for colors in
        [[red, blue], [Color::gray(0.5), blue], [Color::gray(0.2), Color::gray(0.7)], [Color::lab(50.0, 60.0, 40.0), Color::lab(60.0, -40.0, 30.0)]]
    {
        let mut d = doc_with(freeform_between(colors));
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let written = render_artboard(&import(&export_full(&d, &ExportOptions::default(), None).svg).unwrap());
        let canvas = render_artboard(&d);
        for x in [44, 100, 156] {
            let (got, want) = (written.pixel(x, 80), canvas.pixel(x, 80));
            assert!(channel_diff(got, want) <= 12, "{colors:?} at {x}: {got:?}, not {want:?}");
        }
    }
}

/// The SVG of a CMYK document with a symbol of `art` on the page and in an opacity mask.
fn svg_of_cmyk_symbol_on_page_and_in_mask(art: Node) -> String {
    let mark = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let mut d = doc_with(mark.clone());
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0));
    let mut masked = Node::path(d.alloc_id(), page, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mark, true)));
    d.insert(d.default_layer(), 1, masked).unwrap();
    export_full(&d, &ExportOptions::default(), None).svg
}

/// The page and mask use separate definitions for a freeform Gray fill and share one for a CMYK fill.
#[test]
fn a_symbol_with_a_freeform_gradient_is_written_in_inks_and_in_screen_colors() {
    let gray = Color::gray(0.5);
    let ink = Color::cmyk(0.2, 0.6, 0.0, 0.1);
    for (color, shown) in [(gray, vec![gray.separated(), gray]), (ink, vec![ink])] {
        let svg = svg_of_cmyk_symbol_on_page_and_in_mask(freeform_between([color; 2]));
        let pixels: Vec<_> = svg.split("<symbol ").skip(1).map(|s| png_of(s).get_pixel(10, 10).0).collect();
        assert_eq!(pixels.len(), shown.len(), "{color:?}");
        for (got, want) in pixels.into_iter().zip(shown) {
            assert!(channel_diff(got, want.to_rgba8(1.0)) <= 1, "{color:?}: {got:?}, not {want:?}");
        }
    }
}

/// An outside stroke reaches past the box of its freeform gradient, where the cells at the box's edge
/// mix in inks on the page and in screen colors in a mask, so CMYK colors get two definitions too.
#[test]
fn a_symbol_with_an_outside_stroke_between_cmyk_colors_is_written_for_the_page_and_the_mask() {
    let mut art = freeform_between([Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)]);
    art.appearance = Appearance::basic(Paint::None, art.appearance.fill_paint(), 20.0).into();
    for item in &mut art.appearance.items {
        if let AppearanceItem::Stroke(s) = item {
            s.align = StrokeAlign::Outside;
        }
    }
    let svg = svg_of_cmyk_symbol_on_page_and_in_mask(art);
    assert_eq!(svg.matches("<symbol ").count(), 2, "{svg}");
}

/// In a CMYK document the canvas draws a gradient of Lab points in larger cells, so its colors past
/// the box come from farther in, but not in an opacity mask, whose art it draws in screen colors.
#[test]
fn lab_points_past_the_box_take_the_larger_cells_of_a_cmyk_document() {
    let art = {
        // The gradient's box is 512 points wide from x 40: the center of its first cell is halfway
        // between the points in cells of 8 points, and beside the black one in cells of 2.
        let points = [(40.0, 0.0), (48.0, 100.0)].map(|(x, l)| FreeformPoint::new(Point::new(x, 296.0), Color::lab(l, 0.0, 0.0)));
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform = Some(Freeform { points: points.to_vec(), ..Default::default() });
        let mut ap = Appearance::basic(Paint::None, Paint::Gradient(Box::new(g)), 40.0);
        for item in &mut ap.items {
            if let AppearanceItem::Stroke(s) = item {
                s.align = StrokeAlign::Outside;
            }
        }
        Node::path(NodeId(0), shapes::rectangle(Rect::new(60.0, 60.0, 532.0, 532.0)), ap)
    };
    let masked = |art: Node| {
        let page = shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 600.0));
        let mut n = Node::path(NodeId(0), page, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        n
    };
    let svg = |mut d: Document| {
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d.artboards[0].rect = Rect::new(0.0, 0.0, 600.0, 600.0);
        export_full(&d, &ExportOptions::default(), None).svg
    };
    let past_the_box = |svg: &str| {
        let png = png_of(svg);
        png.get_pixel(0, png.height() / 2).0
    };
    let mixed = Color::lab(50.0, 0.0, 0.0).to_rgba8(1.0);
    let art_pixel = past_the_box(&svg(doc_with(art.clone())));
    let mask_pixel = past_the_box(&svg(doc_with(masked(art.clone()))));
    assert!((0..3).all(|i| art_pixel[i].abs_diff(mixed[i]) <= 24), "{art_pixel:?}, not {mixed:?}");
    assert!(mask_pixel[..3].iter().all(|&v| v < 60), "beside the black point: {mask_pixel:?}");

    let mark = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let symbol = Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) };
    let symbol_doc = |n| {
        let mut d = doc_with(n);
        d.symbols.push(symbol.clone());
        d
    };
    let symbol_pixels = |svg: &str| svg.split("<symbol ").skip(1).map(|def| past_the_box(def.split_once("</symbol>").unwrap().0)).collect::<Vec<_>>();
    assert_eq!(symbol_pixels(&svg(symbol_doc(mark.clone()))), [art_pixel]);
    assert_eq!(symbol_pixels(&svg(symbol_doc(masked(mark.clone())))), [mask_pixel]);

    let mut d = symbol_doc(mark.clone());
    let mut mask = masked(mark);
    mask.id = d.alloc_id();
    d.insert(d.default_layer(), 1, mask).unwrap();
    let pixels = symbol_pixels(&svg(d.clone()));
    assert_eq!(pixels.len(), 2);
    assert!(pixels.contains(&art_pixel) && pixels.contains(&mask_pixel), "{pixels:?}");

    d.symbols[0].art = Arc::new(masked((*d.symbols[0].art).clone()));
    assert_eq!(svg(d).matches("<symbol ").count(), 1);
}

/// An outside stroke paints the hole of an even-odd path. When the hole is too narrow for the clean
/// outline to keep, the image is clipped to the line's outline and masked to the stroke's side.
#[test]
fn a_freeform_outside_stroke_keeps_its_mask_when_the_outline_drops_a_hole() {
    let mut shape = shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 120.0));
    shape.subpaths.extend(shapes::rectangle(Rect::new(60.0, 80.0, 140.0, 80.004)).subpaths);
    let mut ap = Appearance::basic(Paint::solid(Color::WHITE), freeform(), 16.0);
    if let Some(AppearanceItem::Stroke(s)) = ap.items.get_mut(1) {
        s.align = StrokeAlign::Outside;
    }
    let mut art = Node::path(NodeId(0), shape, ap);
    let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
    *rule = FillRule::EvenOdd;
    let svg = export_full(&doc_with(art), &ExportOptions::default(), None).svg;
    assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
    assert_eq!(svg.matches("<mask").count(), 1, "the stroke is masked to its side: {svg}");
}

#[test]
fn a_stretched_freeform_character_stroke_covers_the_whole_outline() {
    use craft_svg::tree::draw::resvg;
    let bounds = |paint| {
        let style =
            CharStyle { size: 40.0, fill: Paint::None, stroke: paint, stroke_width: 12.0, stroke_join: LineJoin::Round, ..Default::default() };
        let mut text = TextObject::point(Point::new(15.0, 95.0), "H", style);
        text.xf = Affine::scale_non_uniform(3.0, 0.5) * text.xf;
        let d = doc_with(Node::new(NodeId(0), NodeKind::Text(Box::new(text))));
        let svg = export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(200, 160).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let painted = |x| (0..pixmap.height()).any(|y| pixmap.pixel(x, y).is_some_and(|pixel| pixel.alpha() > 32));
        ((0..pixmap.width()).find(|&x| painted(x)).unwrap(), (0..pixmap.width()).rfind(|&x| painted(x)).unwrap())
    };
    let solid = bounds(Paint::solid(Color::BLACK));
    let gradient = bounds(freeform());
    assert!(solid.0.abs_diff(gradient.0) <= 1 && solid.1.abs_diff(gradient.1) <= 1, "{solid:?} vs {gradient:?}");
}

/// The images of gradients on small type that is enlarged have the pixels of the size the type is
/// shown at, and cover the type there, whether or not the type has a stroke.
#[test]
fn gradient_images_on_enlarged_type_are_sampled_for_the_shown_size() {
    use vectorcraft_color::{ContourGradient, GradientMethod, GradientStop};
    let shown = |size: f64, height: f64, contour: bool, stroke: bool| {
        let paint = if contour {
            let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.5, 1.0))];
            Paint::Gradient(Box::new(GradientPaint {
                contour: Some(ContourGradient { distance: 0.05 * size, ..Default::default() }),
                ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
            }))
        } else {
            blue_yellow(GradientMethod::Perceptual)
        };
        let style = CharStyle {
            size,
            fill: paint,
            stroke: if stroke { Paint::solid(Color::BLACK) } else { Paint::None },
            stroke_width: 0.02 * size,
            ..Default::default()
        };
        let mut text = TextObject::point(Point::new(40.0, 120.0), "H", style);
        text.xf *= Affine::scale_non_uniform(120.0 / size, height / size);
        let mut d = doc_with(Node::new(NodeId(0), NodeKind::Text(Box::new(text))));
        d.raster_effects_ppi = 144.0;
        export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None).svg
    };
    for (contour, stroke) in [(false, false), (false, true), (true, false), (true, true)] {
        for height in [120.0, 60.0] {
            let case = format!("contour {contour}, stroke {stroke}, {height} pt tall");
            let (tiny, full) = (shown(0.012, height, contour, stroke), shown(120.0, height, contour, stroke));
            let (small, large) = (png_of(&tiny), png_of(&full));
            let (few, many) = (small.width(), large.width());
            // The letter is over 50 pt wide where it is shown, at 144 ppi.
            assert!(many > 100 && few.abs_diff(many) <= 2, "{case}: {few} pixels across, {many} at the shown size");
            if !contour {
                // The full size type is only shrunk downward, so its image has the pixels of 120 pt.
                let down = f64::from(large.height()) * height / 120.0;
                assert!((f64::from(small.height()) - down).abs() <= 2.0, "{case}: {} pixels down, not {down}", small.height());
            }
            assert_similar(&render_artboard(&import(&full).unwrap()), &render_artboard(&import(&tiny).unwrap()), 40.0, 0.01);
        }
    }
}

#[test]
fn linked_images_write_the_gradient_next_to_the_svg_and_characters_stay_linear() {
    let d = doc_with(Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0)), Appearance::basic(freeform(), Paint::None, 0.0)));
    let o = export_full(&d, &ExportOptions { images: ImageMode::Link, ..Default::default() }, None);
    assert_eq!(o.linked.len(), 1);
    assert!(o.linked[0].name.ends_with(".png") && o.svg.contains(&format!("xlink:href=\"{}\"", o.linked[0].name)), "{}", o.svg);
    // Characters keep a (linear) gradient paint, with a warning.
    let style = vectorcraft_doc::CharStyle { size: 30.0, fill: freeform(), ..Default::default() };
    let t = vectorcraft_doc::TextObject::point(Point::new(20.0, 60.0), "Hi", style);
    let o = export_full(&doc_with(Node::new(NodeId(0), NodeKind::Text(Box::new(t)))), &ExportOptions::default(), None);
    assert!(o.svg.contains("linearGradient") && !o.svg.contains("<image"), "{}", o.svg);
    assert!(o.warnings.iter().any(|w| w.contains("characters")), "{:?}", o.warnings);
}

/// A shallow grey ramp, dithered or not.
fn shallow(dither: bool) -> Paint {
    let stops = vec![
        vectorcraft_color::GradientStop::new(0.0, Color::rgb8(0x40, 0x40, 0x40)),
        vectorcraft_color::GradientStop::new(1.0, Color::rgb8(0x4a, 0x4a, 0x4a)),
    ];
    let mut g = Gradient::new(GradientKind::Linear, stops);
    g.dither = dither;
    Paint::Gradient(Box::new(GradientPaint::new(g)))
}

/// Illustrator's documentation describes dither as the gradient converted to pixels with subtle
/// noise, at the Document Raster Effects resolution
/// (https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-dither-in-gradients.html):
/// a dithered fill is written as an image of the gradient with its noise, clipped to the shape; a
/// stroke (dither applies to fills only) and an undithered fill stay vector gradients.
#[test]
fn a_dithered_fill_is_an_image_at_the_raster_effects_resolution() {
    let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
    let mut d = doc_with(Node::path(NodeId(0), shape.clone(), Appearance::basic(shallow(true), shallow(true), 4.0)));
    d.raster_effects_ppi = 144.0;
    let o = export_full(&d, &ExportOptions::default(), None);
    let svg = &o.svg;
    assert_eq!(svg.matches("<image ").count(), 1, "the fill: {svg}");
    assert_eq!(svg.matches("<linearGradient").count(), 1, "the stroke keeps its gradient: {svg}");
    assert!(o.warnings.iter().any(|w| w.contains("drawn as pixels are written as images")), "{:?}", o.warnings);
    // Two pixels a point at 144 ppi, the levels around the ramp's, with noise along each row.
    let png = png_of(svg);
    assert_eq!(png.dimensions(), (320, 240));
    let row: Vec<u8> = (0..320).map(|x| png.get_pixel(x, 120).0[0]).collect();
    let longest = row.chunk_by(|a, b| a == b).map(<[_]>::len).max().unwrap();
    assert!(longest <= 12, "no bands: longest run {longest}");
    assert!(row.iter().all(|v| (0x3f..=0x4b).contains(v)), "{row:?}");
    // Undithered: a vector gradient, no image.
    let plain = doc_with(Node::path(NodeId(0), shape, Appearance::basic(shallow(false), Paint::None, 0.0)));
    let svg = export_full(&plain, &ExportOptions::default(), None).svg;
    assert!(!svg.contains("<image ") && svg.contains("<linearGradient"), "{svg}");
}

/// Blue to yellow, left to right, mixed `method`'s way.
fn blue_yellow(method: vectorcraft_color::GradientMethod) -> Paint {
    let stops = vec![
        vectorcraft_color::GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)),
        vectorcraft_color::GradientStop::new(1.0, Color::rgb(1.0, 1.0, 0.0)),
    ];
    let mut g = Gradient::new(GradientKind::Linear, stops);
    g.method = method;
    Paint::Gradient(Box::new(GradientPaint::new(g)))
}

/// Illustrator's documentation: perceptual gradients aren't supported in SVG exports, and are
/// rasterised when saved that way
/// (https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-perceptual-interpolation-in-gradients.html).
/// A Perceptual fill and stroke are written as images of the gradient (at the raster effects
/// resolution, clipped to the shape and the stroke's outline) mixed as the canvas mixes them; a
/// Classic gradient stays a vector gradient.
#[test]
fn perceptual_gradients_are_images_and_classic_ones_stay_vector() {
    use vectorcraft_color::GradientMethod;
    let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
    let p = blue_yellow(GradientMethod::Perceptual);
    let mut d = doc_with(Node::path(NodeId(0), shape.clone(), Appearance::basic(p.clone(), p, 4.0)));
    d.raster_effects_ppi = 144.0;
    let o = export_full(&d, &ExportOptions::default(), None);
    let svg = &o.svg;
    assert_eq!(svg.matches("<image ").count(), 2, "the fill and the stroke: {svg}");
    assert!(!svg.contains("<linearGradient"), "{svg}");
    assert!(o.warnings.iter().any(|w| w.contains("drawn as pixels are written as images")), "{:?}", o.warnings);
    // The fill's image: two pixels a point at 144 ppi, the middle a blue-grey (OKLab), not the
    // mid grey a display RGB mix gives.
    let png = png_of(svg);
    assert_eq!(png.dimensions(), (320, 240));
    let [r, g, b, a] = png.get_pixel(160, 120).0.map(i32::from);
    assert_eq!(a, 255);
    assert!(b > r + 20 && b > g + 10, "a blue-grey: {:?}", [r, g, b]);
    let Paint::Gradient(want) = blue_yellow(GradientMethod::Perceptual) else { panic!("a gradient") };
    let [wr, wg, wb] = want.gradient.sample(160.5 / 320.0).0.to_rgb().map(|v| (v * 255.0).round() as i32);
    assert!((r - wr).abs() <= 1 && (g - wg).abs() <= 1 && (b - wb).abs() <= 1, "{:?} vs {:?}", [r, g, b], [wr, wg, wb]);
    // Read back, it looks as the canvas paints it.
    let back = import(svg).unwrap();
    assert_similar(&render_artboard(&d), &render_artboard(&back), 12.0, 0.01);
    // Classic: a vector gradient, no image.
    let c = blue_yellow(GradientMethod::Classic);
    let plain = doc_with(Node::path(NodeId(0), shape, Appearance::basic(c.clone(), c, 4.0)));
    let svg = export_full(&plain, &ExportOptions::default(), None).svg;
    assert!(!svg.contains("<image ") && svg.matches("<linearGradient").count() == 2, "{svg}");
}

/// Two shapes of one size with the same gradient drawn as pixels, linear or contour, have the
/// same pixels: the file holds one image, and each shape draws it where it is.
#[test]
fn shapes_with_the_same_gradient_pixels_share_one_image() {
    use vectorcraft_color::{ContourGradient, GradientMethod, GradientStop};
    let contour = GradientPaint {
        contour: Some(ContourGradient::default()),
        ..GradientPaint::new(Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]))
    };
    for paint in [blue_yellow(GradientMethod::Perceptual), Paint::Gradient(Box::new(contour))] {
        let square = |x: f64| {
            let shape = shapes::rectangle(Rect::new(x, 32.0, x + 64.0, 96.0));
            Node::path(NodeId(0), shape, Appearance::basic(paint.clone(), Paint::None, 0.0))
        };
        // One pixel a point, so both squares sample the gradient at exactly the same places.
        let mut d = doc_with(square(16.0));
        d.raster_effects_ppi = 72.0;
        let mut second = square(112.0);
        second.id = d.alloc_id();
        d.insert(d.default_layer(), 1, second).unwrap();
        let svg = export_full(&d, &ExportOptions { artboard: Some(0), ..Default::default() }, None).svg;
        assert_eq!((svg.matches("<image ").count(), svg.matches("<use x=").count()), (1, 2), "{svg}");
        let back = import(&svg).unwrap();
        assert_similar(&render_artboard(&d), &render_artboard(&back), 12.0, 0.01);
    }
}

/// The image of a dithered or contour gradient between two spot inks shows them printed over each
/// other, as the canvas draws it; with a process color at one end the two mix evenly.
#[test]
fn an_image_of_a_gradient_between_two_spot_inks_prints_them_over_each_other() {
    use vectorcraft_color::{ContourGradient, GradientStop, Swatch};
    let colors = [("Warm", Color::rgb(1.0, 0.3, 0.0)), ("Ink", Color::BLACK)];
    let halfway = |kind: GradientKind, spot: bool| {
        let stops = colors.iter().zip([0.0, 1.0]).map(|((name, c), at)| GradientStop { swatch: Some((*name).into()), ..GradientStop::new(at, *c) });
        let mut g = GradientPaint::new(Gradient { dither: kind == GradientKind::Linear, ..Gradient::new(kind, stops.collect()) });
        g.contour = (kind == GradientKind::Contour).then_some(ContourGradient { distance: 40.0, ..Default::default() });
        let shape = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut d = doc_with(Node::path(NodeId(0), shape, Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)));
        d.raster_effects_ppi = 72.0;
        for (name, color) in colors {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: spot || name == "Warm" });
        }
        let png = png_of(&export_full(&d, &ExportOptions::default(), None).svg);
        // Halfway across, or halfway from the edge to the contour's 40 points.
        let x = if kind == GradientKind::Contour { png.width() / 5 } else { png.width() / 2 };
        png.get_pixel(x, png.height() / 2).0
    };
    let near = |got: [u8; 4], want: [u8; 4]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 8);
    for kind in [GradientKind::Linear, GradientKind::Contour] {
        // Half of each ink lets half of the red through, 0.65 × 0.5 of the green and 0.5 × 0.5 of
        // the blue.
        let (over, even) = (halfway(kind, true), halfway(kind, false));
        assert!(near(over, [128, 83, 64, 255]), "{kind:?} between spot inks: {over:?}");
        assert!(near(even, [128, 38, 0, 255]), "{kind:?} to a process color: {even:?}");
    }
}

/// SVG gradients mix linearly: a fill and a stroke mixed around the hue wheel are written as
/// images of the gradient, as the canvas mixes them. Red to blue passes through green one way
/// around the wheel and through magenta the other way.
#[test]
fn hue_wheel_gradients_are_images_of_the_turn_around_the_wheel() {
    use vectorcraft_color::GradientMethod;
    let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
    for (method, middle) in [(GradientMethod::HueCounterclockwise, [0, 255, 0]), (GradientMethod::HueClockwise, [255, 0, 255])] {
        let stops = vec![
            vectorcraft_color::GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)),
            vectorcraft_color::GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0)),
        ];
        let mut g = Gradient::new(GradientKind::Linear, stops);
        g.method = method;
        let p = Paint::Gradient(Box::new(GradientPaint::new(g)));
        let mut d = doc_with(Node::path(NodeId(0), shape.clone(), Appearance::basic(p.clone(), p, 4.0)));
        d.raster_effects_ppi = 144.0;
        let o = export_full(&d, &ExportOptions::default(), None);
        let svg = &o.svg;
        assert_eq!(svg.matches("<image ").count(), 2, "{method:?}: the fill and the stroke: {svg}");
        assert!(!svg.contains("<linearGradient"), "{method:?}: {svg}");
        assert!(o.warnings.iter().any(|w| w.contains("drawn as pixels are written as images")), "{method:?}: {:?}", o.warnings);
        let png = png_of(svg);
        assert_eq!(png.dimensions(), (320, 240));
        let [r, gr, b, a] = png.get_pixel(160, 120).0.map(i32::from);
        assert_eq!(a, 255);
        let off = [r, gr, b].iter().zip(middle).map(|(x, y)| (x - y).abs()).max().unwrap_or(0);
        assert!(off <= 4, "{method:?}: the middle is {:?}, not {middle:?}", [r, gr, b]);
        let back = import(svg).unwrap();
        assert_similar(&render_artboard(&d), &render_artboard(&back), 12.0, 0.01);
    }
}

/// A dithered Perceptual gradient: its fill is an image of the perceptual mix with dither's noise
/// (within a colour level or so of the mix, and not the undithered pixels), its stroke an image of
/// the perceptual mix without noise (dither applies to fills only).
#[test]
fn a_dithered_perceptual_fill_is_the_perceptual_mix_with_noise() {
    use vectorcraft_color::GradientMethod;
    let paint = |dither| {
        let Paint::Gradient(mut g) = blue_yellow(GradientMethod::Perceptual) else { panic!("a gradient") };
        g.gradient.dither = dither;
        Paint::Gradient(g)
    };
    let png = |dither, stroke: bool| {
        let shape = shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 140.0));
        let (fill, stroke) = if stroke { (Paint::None, paint(dither)) } else { (paint(dither), Paint::None) };
        let mut d = doc_with(Node::path(NodeId(0), shape, Appearance::basic(fill, stroke, 4.0)));
        d.raster_effects_ppi = 144.0;
        let svg = export_full(&d, &ExportOptions::default(), None).svg;
        assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
        assert!(!svg.contains("<linearGradient"), "{svg}");
        png_of(&svg)
    };
    let (dithered, plain) = (png(true, false), png(false, false));
    assert_eq!(dithered.dimensions(), (320, 240));
    let Paint::Gradient(want) = paint(false) else { panic!("a gradient") };
    let mut noisy = 0;
    for x in 0..320 {
        let (p, q) = (dithered.get_pixel(x, 120).0, plain.get_pixel(x, 120).0);
        let w = want.gradient.sample((x as f32 + 0.5) / 320.0).0.to_rgb();
        for k in 0..3 {
            let off = (f32::from(p[k]) - w[k].clamp(0.0, 1.0) * 255.0).abs();
            assert!(off <= 2.0, "column {x}, channel {k}: {p:?} vs {w:?}");
        }
        noisy += usize::from(p != q);
    }
    assert!(noisy > 100, "dither's noise: {noisy} of 320 pixels differ");
    assert_eq!(png(true, true), png(false, true), "a stroke has no dither");
}
