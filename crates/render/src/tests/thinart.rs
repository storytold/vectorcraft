//! Art thinner than a pixel of a supersampled export: it shows wherever it lies, no darker than a hairline.

use super::*;
use vectorcraft_color::{GradientKind, GradientStop};
use vectorcraft_doc::text::{CharStyle, TypeAntiAlias};
use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, StrokeGradientMode, StrokeLayer};

/// A 100×100 page with `n` on white, exported at one pixel a point.
fn exported(path: craft_geom::PathData, appearance: Appearance, opts: &RenderOptions) -> Rendered {
    let mut d = Document::new(100.0, 100.0);
    let n = Node::path(d.alloc_id(), path, appearance);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, opts)
}

fn smooth() -> RenderOptions {
    RenderOptions { background: Some([255; 4]), precise: true, supersample: true, ..Default::default() }
}

/// How dark column `x` is from row 10 to row 90, in fully black pixels.
fn ink(r: &Rendered, x: u32) -> f64 {
    (10..90).map(|y| f64::from(255 - r.pixel(x, y)[0]) / 255.0).sum()
}

/// The lightest and the darkest of the columns 35 to 65.
fn range(r: &Rendered) -> (f64, f64) {
    (35..=65).map(|x| ink(r, x)).fold((f64::INFINITY, 0.0), |(least, most), v| (least.min(v), most.max(v)))
}

fn black() -> Paint {
    Paint::solid(Color::BLACK)
}

fn across() -> craft_geom::PathData {
    shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0))
}

/// Every column of a line thinner than a quarter of a point shows, on the edge between two rows of
/// pixels too, as a fill, a stroke, a gradient along a stroke, brush art and a fill moved by an effect.
#[test]
fn a_thin_line_shows_in_a_supersampled_export() {
    let sliver = || shapes::rectangle(Rect::new(20.0, 49.9, 80.0, 50.1));
    let stroke = |width: f64| Appearance::basic(Paint::None, black(), width);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let gradient = Gradient::new(GradientKind::Linear, stops);
    let mut along = StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient))), 0.1);
    along.gradient_mode = StrokeGradientMode::Along;
    let mut brushed = StrokeLayer::new(black(), 0.05);
    brushed.brush = Some("3 pt. Round".into());
    let only = |st: StrokeLayer| Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
    let mut moved = Appearance::basic(black(), Paint::None, 0.0);
    moved.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": 5 }), visible: true });
    // The bottom edge of the tall shape with this stroke lies below the page.
    let inside = || {
        let mut st = StrokeLayer::new(black(), 0.15);
        st.align = StrokeAlign::Inside;
        only(st)
    };
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let contour = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let cases = [
        ("fill", sliver(), Appearance::basic(black(), Paint::None, 0.0)),
        ("contour gradient", sliver(), Appearance::basic(contour, Paint::None, 0.0)),
        ("inside stroke", shapes::rectangle(Rect::new(20.0, 49.93, 80.0, 150.0)), inside()),
        ("inside stroke of a sliver", sliver(), inside()),
        ("stroke", across(), stroke(0.1)),
        ("wider stroke", across(), stroke(0.2)),
        ("gradient along a stroke", across(), only(along)),
        ("brush", across(), only(brushed)),
        ("effect", sliver(), moved),
    ];
    for (what, path, appearance) in cases {
        let (least, most) = range(&exported(path, appearance, &smooth()));
        assert!(least > 0.1, "{what}: a column has {least} of a pixel of ink");
        assert!(most < 0.6, "{what}: a column has {most} of a pixel of ink");
    }
}

/// A thin fill that lies at an angle shows along its whole length.
#[test]
fn a_thin_fill_at_an_angle_has_no_gaps() {
    let mut path = BezPath::new();
    path.move_to((20.0, 30.0));
    path.line_to((80.0, 70.0));
    path.line_to((80.0, 70.1));
    path.line_to((20.0, 30.1));
    path.close_path();
    let (least, most) = range(&exported(craft_geom::PathData::from_bezpath(&path), Appearance::basic(black(), Paint::None, 0.0), &smooth()));
    assert!(least > 0.1 && most < 0.6, "between {least} and {most} of a pixel in a column");
}

/// A stroke outside a thin fill leaves the fill's own pixels to it, and an inner glow lies on them.
#[test]
fn an_outside_stroke_and_an_inner_glow_follow_a_thin_fill() {
    let sliver = || shapes::rectangle(Rect::new(20.0, 49.9, 80.0, 50.1));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let darkest = |r: &Rendered, channel: usize| (40..60).map(|y| r.pixel(50, y)[channel]).min();

    let mut look = Appearance::basic(red.clone(), black(), 1.0);
    for item in &mut look.items {
        if let AppearanceItem::Stroke(st) = item {
            st.align = StrokeAlign::Outside;
        }
    }
    let r = exported(sliver(), look, &smooth());
    let reddest = (40..60).map(|y| r.pixel(50, y)).map(|p| i32::from(p[0]) - i32::from(p[1])).max();
    assert!(reddest > Some(30), "the red fill shows between the black sides: {reddest:?}");

    let plain = Appearance::basic(red, Paint::None, 0.0);
    assert_eq!(darkest(&exported(sliver(), plain.clone(), &smooth()), 0), Some(255), "a red line on white");
    for source in ["edge", "center"] {
        let mut look = plain.clone();
        look.effects.push(Effect {
            id: "stylize.innerGlow".into(),
            params: serde_json::json!({ "mode": "normal", "opacity": 100, "blur": 1, "color": "#000000", "source": source }),
            visible: true,
        });
        let glowing = exported(sliver(), look, &smooth());
        assert!(darkest(&glowing, 0) < Some(255), "the glow from the {source} darkens it");
    }
}

/// Feather on a thin fill and on a thin stroke fades each from the edges it is drawn with. (On an object
/// it fades from the outline of the path, and an open line has no area.)
#[test]
fn a_feathered_thin_line_shows() {
    let opts = RenderOptions { supersample_by: Some(2), ..smooth() };
    let sliver = shapes::rectangle(Rect::new(20.0, 49.9, 80.0, 50.1));
    let lines = [("fill", sliver, Appearance::basic(black(), Paint::None, 0.0)), ("stroke", across(), Appearance::basic(Paint::None, black(), 0.2))];
    for (what, path, mut look) in lines {
        let feather = Effect { id: "stylize.feather".into(), params: serde_json::json!({ "radius": 0.5 }), visible: true };
        look.items.iter_mut().for_each(|item| item.effects_mut().push(feather.clone()));
        let (least, most) = range(&exported(path, look, &opts));
        assert!(least > 0.0 && most < 1.0, "{what}: between {least} and {most} of a pixel in a column");
    }
}

/// Feather cuts the image that Rasterize made of a thin fill to the fill's own edges, also when an
/// effect that shows nothing comes after it. The fill is just thinner than a pixel of the larger frame
/// and covers half of one row of them. Drawn a pixel thick it would cover half of two.
#[test]
fn a_feathered_image_of_a_thin_fill_keeps_its_edges_with_a_hidden_glow() {
    let opts = RenderOptions { supersample_by: Some(2), ..smooth() };
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let image = effect("rasterize", serde_json::json!({ "background": "transparent", "resolution": 72, "useDocumentResolution": false }));
    let feather = effect("stylize.feather", serde_json::json!({ "radius": 0.5 }));
    let glow = effect("stylize.innerGlow", serde_json::json!({ "opacity": 0, "blur": 5 }));
    let drawn = |effects: Vec<Effect>| {
        let look = Appearance { effects, ..Appearance::basic(black(), Paint::None, 0.0) };
        exported(shapes::rectangle(Rect::new(20.0, 49.7575, 80.0, 50.2525)), look, &opts)
    };
    let expected = drawn(vec![image.clone(), feather.clone()]);
    assert!(range(&expected).0 > 0.0, "the feathered image shows");
    let actual = drawn(vec![image, feather, glow]);
    assert!(actual.pixels == expected.pixels, "{:?} {:?}", range(&actual), range(&expected));
}

/// A dot far smaller than a pixel shows in the corner between four of them.
#[test]
fn a_tiny_dot_shows_between_pixels() {
    let r = exported(shapes::rectangle(Rect::new(49.95, 49.95, 50.05, 50.05)), Appearance::basic(black(), Paint::None, 0.0), &smooth());
    assert!(ink(&r, 49) + ink(&r, 50) > 0.1);
}

/// A thin translucent fill is painted once.
#[test]
fn a_thin_translucent_fill_is_half_as_dark() {
    let sliver = |opacity: f32| {
        let mut look = Appearance::basic(black(), Paint::None, 0.0);
        if let Some(AppearanceItem::Fill(fill)) = look.items.first_mut() {
            fill.opacity = opacity;
        }
        ink(&exported(shapes::rectangle(Rect::new(20.0, 49.9, 80.0, 50.1)), look, &smooth()), 50)
    };
    let (full, half) = (sliver(1.0), sliver(0.5));
    assert!(half > 0.0 && (half * 2.0 - full).abs() < 0.05, "{half} at half opacity, {full} at full");
}

/// Hard edges that the export asked for keep their rule: a pixel is painted when a shape covers at least
/// half of it.
#[test]
fn a_thin_fill_stays_out_of_an_export_with_hard_edges() {
    let hard = RenderOptions { anti_alias: AntiAlias::None, ..smooth() };
    let sliver = |y: f64, height: f64| {
        let path = shapes::rectangle(Rect::new(20.0, y, 80.0, y + height));
        ink(&exported(path, Appearance::basic(black(), Paint::None, 0.0), &hard), 50)
    };
    assert_eq!(sliver(49.9, 0.2), 0.0);
    assert_eq!(sliver(50.1, 0.8), 1.0);
}

#[test]
fn a_blurred_thin_fill_is_widened_after_a_hard_edged_render() {
    let mut d = Document::new(100.0, 100.0);
    let path = shapes::rectangle(Rect::new(20.0, 49.9, 80.0, 50.1));
    let mut appearance = Appearance::basic(black(), Paint::None, 0.0);
    appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({ "radius": 1 }), visible: true });
    let n = Node::path(d.alloc_id(), path, appearance);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();

    // Both draws rasterize the blur at two pixels per point.
    let art = RenderOptions { supersample_by: Some(2), ..smooth() };
    let hard = RenderOptions { anti_alias: AntiAlias::None, supersample: false, ..art.clone() };
    let mut renderer = Renderer::new();
    renderer.render(&d, 200, 200, Affine::scale(2.0), &hard);
    assert_eq!(renderer.pixel_fx.len(), 1, "the hard-edged frame caches the blur");
    let warm = renderer.render(&d, 100, 100, Affine::IDENTITY, &art);
    let fresh = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &art);
    assert!(ink(&fresh, 50) > 0.0, "the blurred fill is visible");
    assert!(warm.pixels == fresh.pixels);
}

/// Stretch a bundled underscore into a thin strip centered between rows.
fn thin_type(method: TypeAntiAlias, fill: Paint, object_fill: bool) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let mut t = TextObject::point(
        Point::ZERO,
        "_",
        CharStyle {
            size: 40.0,
            font_family: "Source Sans 3".into(),
            fill: if object_fill { Paint::None } else { fill.clone() },
            ..Default::default()
        },
    );
    t.anti_alias = method;
    let b = crate::text_geom(&t).run(0).bounding_box();
    assert!(b.width() > 0.0 && b.height() > 0.0);
    t.xf = Affine::translate((20.0, 49.9)) * Affine::scale_non_uniform(60.0 / b.width(), 0.2 / b.height()) * Affine::translate(-b.origin().to_vec2());
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    if object_fill {
        n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(fill)));
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

#[test]
fn native_text_keeps_its_hard_edges_and_cached_pixels() {
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
    let d = thin_type(TypeAntiAlias::None, black(), false);
    let native = RenderOptions { anti_alias: AntiAlias::None, supersample: false, ..smooth() };
    let art = smooth();
    let (expected, fresh, warm, reused) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let mut renderer = Renderer::new();
        let expected = renderer.render(&d, 100, 100, Affine::IDENTITY, &native);
        assert_eq!(renderer.stats.type_edges, 1);
        let warm = renderer.render(&d, 100, 100, Affine::IDENTITY, &art);
        let reused = renderer.stats.type_edges == 0;
        let mut renderer = Renderer::new();
        let fresh = renderer.render(&d, 100, 100, Affine::IDENTITY, &art);
        assert_eq!(renderer.stats.type_edges, 1);
        (expected, fresh, warm, reused)
    });
    assert_eq!(ink(&expected, 50), 0.0);
    assert!(fresh.pixels == expected.pixels);
    assert!(warm.pixels == expected.pixels && reused);
}

/// The type of a blend counts as made art when its pixels are used again, as when they are drawn.
#[test]
fn kept_type_pixels_count_their_live_art_again() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
    let mut d = thin_type(TypeAntiAlias::None, black(), false);
    let layer = d.layers[0].id;
    let key = d.layers[0].children().unwrap()[0].clone();
    let plain = d.clone();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![key.clone(), key], spec });
    *d.children_mut(Some(layer)).unwrap() = vec![Arc::new(blend)];
    let opts = RenderOptions { anti_alias: AntiAlias::None, supersample: false, ..smooth() };
    let drawn = |renderer: &mut Renderer, d: &Document| {
        renderer.render(d, 100, 100, Affine::IDENTITY, &opts);
        (renderer.stats.type_edges, renderer.made_drawn)
    };
    let (first, second, alone, blended) = crate::tests_fontchange::with_fonts_unchanged(|| {
        let (mut renderer, mut other) = (Renderer::new(), Renderer::new());
        (drawn(&mut renderer, &d), drawn(&mut renderer, &d), drawn(&mut other, &plain), drawn(&mut other, &d))
    });
    assert!(first.0 > 0 && first.1 > 0, "{first:?}");
    assert_eq!(second, (0, first.1));
    // The pixels of the same type outside a blend count nothing.
    assert_eq!((alone, blended.1), ((1, 0), first.1));
}

#[test]
fn thin_live_text_fills_show_on_the_supersampled_grid() {
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    for object_fill in [false, true] {
        for fill in [black(), gradient.clone()] {
            let d = thin_type(TypeAntiAlias::Sharp, fill, object_fill);
            let rendered = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &smooth());
            let (least, most) = range(&rendered);
            assert!(least > 0.1 && most < 0.6, "object fill {object_fill}: {least} to {most} pixels of ink");
        }
    }
}

#[test]
fn rasterize_with_hard_edges_keeps_its_pixels_when_supersampled() {
    let mut path = Rect::new(20.0, 20.0, 80.0, 24.0).to_path(0.1);
    path.extend(Rect::new(20.0, 49.9, 80.0, 50.1).to_path(0.1));
    let path = craft_geom::PathData::from_bezpath(&path);
    let mut appearance = Appearance::basic(black(), Paint::None, 0.0);
    appearance.effects.push(Effect {
        id: "rasterize".into(),
        params: serde_json::json!({ "antiAlias": "none", "background": "transparent", "resolution": 72, "useDocumentResolution": false }),
        visible: true,
    });
    let native = RenderOptions { supersample: false, ..smooth() };
    let expected = exported(path.clone(), appearance.clone(), &native);
    let actual = exported(path, appearance, &smooth());
    assert_eq!(expected.pixel(50, 22), [0, 0, 0, 255]);
    assert_eq!(expected.pixel(50, 50), [255; 4]);
    assert!(actual.pixels == expected.pixels);
}
