//! Paints SVG can't express: freeform gradients fill and stroke objects as an `<image>` of their
//! colour field clipped to the shape (or the stroke's outline), and the SVG reads back looking as
//! the canvas paints it.

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use vectorcraft_color::freeform::spread_scale;
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, LineJoin, Node, NodeId, NodeKind, StrokeAlign, TextObject};
use vectorcraft_svg::{ExportOptions, ImageMode, export_full, import};
use vectorcraft_testkit::format::base64_decode;
use vectorcraft_testkit::raster::{assert_similar, render_artboard};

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
