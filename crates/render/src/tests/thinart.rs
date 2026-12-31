//! Art thinner than a pixel of a supersampled export can be drawn as dark as its area.

use super::*;
use vectorcraft_color::{ContourDirection, ContourGradient, GradientKind, GradientStop};
use vectorcraft_doc::text::{CharStyle, TypeAntiAlias};
use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, StrokeGradientMode, StrokeLayer, WidthProfile};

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

/// The share of ink on a 100×100 page of `nodes` exported at `scale` pixels a point.
fn tone(nodes: Vec<Node>, scale: f64) -> f64 {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    for (i, mut n) in nodes.into_iter().enumerate() {
        n.id = d.alloc_id();
        d.insert(Some(layer), i, n).unwrap();
    }
    let side = (100.0 * scale).round() as u32;
    let r = Renderer::new().render(&d, side, side, Affine::scale(scale), &smooth());
    let ink: f64 = r.pixels.chunks(4).map(|p| f64::from(255 - p[0]) / 255.0).sum();
    ink / f64::from(side).powi(2)
}

/// A node filled black.
fn filled(shape: impl Shape) -> Node {
    Node::path(vectorcraft_doc::NodeId(0), craft_geom::PathData::from_bezpath(&shape.to_path(1e-3)), Appearance::basic(black(), Paint::None, 0.0))
}

/// A black line of this `width` down the page at `x`.
fn stroked(x: f64, width: f64) -> Node {
    let path = shapes::line(Point::new(x, 0.0), Point::new(x, 100.0));
    Node::path(vectorcraft_doc::NodeId(0), path, Appearance::basic(Paint::None, black(), width))
}

/// Where the copies of a shape start that are repeated every `step` points over a page of 100 points.
fn places(step: f64) -> impl Iterator<Item = f64> + Clone {
    (0..(100.0 / step) as u32).map(move |i| (f64::from(i) + 0.31) * step)
}

/// Make eight lines of body text for comparing exports at different scales.
fn body_text() -> Vec<Node> {
    (0..8)
        .map(|i| {
            let style = CharStyle { size: 10.0, font_family: "Source Sans 3".into(), fill: black(), ..Default::default() };
            let t = TextObject::point(Point::new(2.0, 12.0 + 12.0 * f64::from(i)), "quick brown foxes jump", style);
            Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t)))
        })
        .collect()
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
        ("fill", sliver(), Appearance::basic(black(), Paint::None, 0.0), 0.2),
        ("contour gradient", sliver(), Appearance::basic(contour, Paint::None, 0.0), 0.2),
        ("inside stroke", shapes::rectangle(Rect::new(20.0, 49.93, 80.0, 150.0)), inside(), 0.15),
        ("inside stroke of a sliver", sliver(), inside(), 0.2),
        ("stroke", across(), stroke(0.1), 0.1),
        ("wider stroke", across(), stroke(0.2), 0.2),
        ("gradient along a stroke", across(), only(along), 0.1),
        ("brush", across(), only(brushed), 0.15),
        ("effect", sliver(), moved, 0.2),
    ];
    for (what, path, appearance, width) in cases {
        assert_as_wide(range(&exported(path, appearance, &smooth())), width, what);
    }
}

/// Every column has as much ink, in pixels, as a line of this `width` covers.
fn assert_as_wide((least, most): (f64, f64), width: f64, what: &str) {
    assert!(least > 0.8 * width && most < 1.2 * width, "{what}: between {least} and {most} of a pixel in a column, for {width}");
}

/// A thin line is as dark wherever it lies between the pixels.
#[test]
fn a_thin_line_is_as_dark_in_every_place() {
    for i in 0..16 {
        let y = 50.0 + f64::from(i) / 16.0;
        let sliver = exported(shapes::rectangle(Rect::new(20.0, y, 80.0, y + 0.1)), Appearance::basic(black(), Paint::None, 0.0), &smooth());
        assert_as_wide(range(&sliver), 0.1, &format!("a fill at {y}"));
        let path = shapes::line(Point::new(20.0, y), Point::new(80.0, y));
        assert_as_wide(range(&exported(path, Appearance::basic(Paint::None, black(), 0.1), &smooth())), 0.1, &format!("a stroke at {y}"));
    }
}

/// A thin stroke inside or outside a closed path is as dark wherever the edge of the path lies.
#[test]
fn a_thin_aligned_stroke_is_as_dark_in_every_place() {
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        for i in 0..16 {
            // The bottom edge of the shape lies below the page.
            let y = 50.0 + f64::from(i) / 64.0;
            for (weight, multiplier) in [(0.05, 1.0), (1.0, 0.1)] {
                let mut st = StrokeLayer::new(black(), weight);
                st.align = align;
                if multiplier < 1.0 {
                    st.profile = Some(WidthProfile { points: vec![(0.0, multiplier, multiplier), (1.0, multiplier, multiplier)] });
                }
                let look = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
                for right in [80.0, 400_000.0] {
                    let r = exported(shapes::rectangle(Rect::new(20.0, y, right, 150.0)), look.clone(), &smooth());
                    // Alignment doubles the stroke before clipping, so the remaining side has this width.
                    assert_as_wide(range(&r), weight * multiplier, &format!("{align:?}, weight {weight}, at {y}, ending at {right}"));
                }
            }
        }
    }
}

/// An inside stroke of a canceled fill has no region and draws through the ordinary stroke clip.
#[test]
fn an_empty_aligned_region_falls_back_to_the_stroke_clip() {
    let rect = Rect::new(20.0, 50.0, 80.0, 85.0).to_path(0.0);
    let mut doubled = rect.clone();
    doubled.extend(rect);
    let path = craft_geom::PathData::from_bezpath(&doubled);
    let mut st = StrokeLayer::new(black(), 0.1);
    st.align = StrokeAlign::Inside;
    let region = vectorcraft_doc::stroke_geometry::contour_region_placed(&path, FillRule::EvenOdd, &st, Affine::scale(4.0)).unwrap();
    assert!(region.is_empty());
    let mut d = Document::new(100.0, 100.0);
    let look = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
    let mut n = Node::path(d.alloc_id(), path, look);
    if let NodeKind::Path { rule, .. } = &mut n.kind {
        *rule = FillRule::EvenOdd;
    }
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut r = Renderer::new();
    r.threads = 0;
    let before = crate::renderer::STROKES_OUTLINED.get();
    let img = r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { supersample_by: Some(4), ..smooth() });
    assert!(crate::renderer::STROKES_OUTLINED.get() > before, "the ordinary stroke outline is used");
    assert_eq!(range(&img), (0.0, 0.0));
}

/// Check the tone of aligned strokes with gradients at different positions between pixels.
#[test]
fn a_thin_aligned_stroke_with_a_gradient_along_it_is_as_dark_in_every_place() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let width = 0.1;
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        for i in 0..16 {
            let y = 50.0 + f64::from(i) / 64.0;
            let mut st = StrokeLayer::new(gradient.clone(), width);
            st.gradient_mode = StrokeGradientMode::Along;
            st.align = align;
            let look = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
            for bottom in [150.0, 400_000.0] {
                let r = exported(shapes::rectangle(Rect::new(20.0, y, 80.0, bottom)), look.clone(), &smooth());
                assert_as_wide(range(&r), width, &format!("{align:?} gradient at {y}, ending at {bottom}"));
            }
        }
    }
}

/// Small type has the share of ink that it has in a large export.
#[test]
fn small_type_is_as_dark_as_large_type() {
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec());
    let large = tone(body_text(), 8.0);
    assert!(large > 0.05, "the page has type: {large}");
    for scale in [0.1, 0.15, 0.2, 0.3, 0.5] {
        let small = tone(body_text(), scale);
        assert!((small / large - 1.0).abs() < 0.1, "{small} at {scale} pixels a point, {large} at 8");
    }
}

/// Rows of dots and lines thinner than a pixel of the larger frame are as dark as the area they cover.
#[test]
fn fine_patterns_are_as_dark_as_the_area_they_cover() {
    let size = 0.2;
    let at = places(1.0);
    let n = at.clone().count() as f64;
    let dot = |x: f64, y: f64| filled(craft_geom::kurbo::Circle::new((x, y), size / 2.0));
    let line = |x: f64| filled(Rect::new(x, 0.0, x + size, 100.0));
    let stroke = |x: f64| stroked(x, size);
    let dots = at.clone().flat_map(|x| at.clone().map(move |y| dot(x, y))).collect();
    let cases: [(&str, Vec<Node>, f64); 3] = [
        ("dots", dots, std::f64::consts::FRAC_PI_4 * (size * n / 100.0).powi(2)),
        ("fills", at.clone().map(line).collect(), size * n / 100.0),
        ("strokes", at.clone().map(stroke).collect(), size * n / 100.0),
    ];
    for (what, nodes, area) in cases {
        let drawn = tone(nodes, 1.0);
        assert!((drawn / area - 1.0).abs() < 0.1, "{what}: {drawn} of the page, for {area}");
    }
}

/// Strokes that a small export makes far thinner than a pixel stay as light as they are.
#[test]
fn strokes_side_by_side_do_not_darken_a_small_export() {
    let strokes: Vec<Node> = (0..25).map(|i| stroked(4.0 * f64::from(i) + 2.0, 1.0)).collect();
    for scale in [0.05, 0.1, 0.2] {
        let drawn = tone(strokes.clone(), scale);
        assert!((drawn / 0.25 - 1.0).abs() < 0.1, "{drawn} of the page at {scale} pixels a point, for a quarter");
    }
}

/// Thin shapes that meet, as the steps of an expanded gradient do, let nothing show between them, in a
/// layer of many objects too.
#[test]
fn thin_strips_that_meet_leave_no_gap() {
    for width in [0.05, 0.1, 0.2] {
        let strip = |i: u32| filled(Rect::new(10.0 + f64::from(i) * width, 0.0, 10.0 + f64::from(i + 1) * width, 100.0));
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for i in 0..(80.0 / width) as u32 {
            let mut n = strip(i);
            n.id = d.alloc_id();
            d.insert(Some(layer), i as usize, n).unwrap();
        }
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &smooth());
        let lightest = (12..88).map(|x| r.pixel(x, 50)[0]).max();
        assert_eq!(lightest, Some(0), "strips {width} wide");

        let mut d = Document::new(100.0, 100.0);
        let mut first = strip(0);
        first.id = d.alloc_id();
        let mut second = strip(1);
        second.id = d.alloc_id();
        let nested = Node::group(d.alloc_id(), vec![Arc::new(first)]);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(nested), Arc::new(second)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { supersample_by: Some(4), ..smooth() });
        assert!(r.pixel(10, 50)[0] <= 192, "knockout strips {width} wide cover a whole sample");
    }
}

/// A fill past the device limit keeps its tone when cut, or covers a sample row beside another strip.
#[test]
fn an_infinite_canvas_keeps_thin_fills_that_reach_past_the_device_limit() {
    let opts = RenderOptions { supersample_by: Some(4), ..smooth() };
    for beside in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        d.canvas = vectorcraft_doc::CanvasKind::Infinite;
        for i in 0..(1 + usize::from(beside)) {
            let y = 50.08 + i as f64 * 0.05;
            let mut n = filled(Rect::new(20.0, y, 20_000_000_000.0, y + 0.05));
            n.id = d.alloc_id();
            d.insert(Some(d.layers[0].id), i, n).unwrap();
        }
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert_as_wide(range(&r), if beside { 0.25 } else { 0.05 }, "thin fills past the device limit");
    }
}

/// Check that neighboring contour fills cover a full sample row, including when cut or drawn with the first stop.
#[test]
fn contour_gradients_widen_thin_strips_that_meet() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let opts = RenderOptions { supersample_by: Some(4), ..smooth() };
    for right in [80.0, 400_000.0] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for i in 0..2 {
            let y = 50.08 + i as f64 * 0.05;
            let path = shapes::rectangle(Rect::new(20.0, y, right, 50.08 + (i + 1) as f64 * 0.05));
            let n = Node::path(d.alloc_id(), path, Appearance::basic(paint.clone(), Paint::None, 0.0));
            d.insert(Some(layer), i, n).unwrap();
        }
        let render = || Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert_as_wide(range(&render()), 0.25, "contour strips");
        let before = crate::contour_fallbacks();
        let fallback = crate::with_contour_work_limit(0, render);
        assert!(crate::contour_fallbacks() > before, "the contour uses its first stop");
        assert_as_wide(range(&fallback), 0.25, "contour strips using the first stop");
    }
}

/// An outward contour that is still thin after expansion keeps its tone as it moves across sample rows.
#[test]
fn a_thin_outward_contour_keeps_its_tone() {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::BLACK)];
    let mut paint = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
    let distance = 0.04;
    paint.contour = Some(ContourGradient { distance, direction: ContourDirection::Outward, ..Default::default() });
    let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
    let opts = RenderOptions { supersample_by: Some(4), ..smooth() };
    for offset in [0.0, 0.0625, 0.125, 0.1875] {
        let y = 50.0 + offset;
        let path = shapes::rectangle(Rect::new(20.0, y, 80.0, y + 0.1));
        let r = exported(path, look.clone(), &opts);
        assert_as_wide(range(&r), 0.1 + 2.0 * distance, &format!("outward contour at {y}"));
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
    let r = exported(craft_geom::PathData::from_bezpath(&path), Appearance::basic(black(), Paint::None, 0.0), &smooth());
    assert_as_wide(range(&r), 0.1, "a slanted fill");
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
    assert!(reddest > Some(5), "the red fill shows between the black sides: {reddest:?}");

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

/// Check that an in-place inner glow leaves hard edges enabled for later shapes.
#[test]
fn an_inner_glow_on_a_thin_fill_keeps_later_edges_hard() {
    let draw = |glow| {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        if glow {
            look.effects.push(Effect {
                id: "stylize.innerGlow".into(),
                params: serde_json::json!({ "mode": "normal", "opacity": 100, "blur": 1, "color": "#000000", "source": "center" }),
                visible: true,
            });
        }
        let sliver = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 19.9, 80.0, 20.1)), look);
        d.insert(Some(layer), 0, sliver).unwrap();
        let mut thick = filled(Rect::new(20.0, 60.0625, 80.0, 80.0));
        thick.id = d.alloc_id();
        d.insert(Some(layer), 1, thick).unwrap();
        let mut renderer = Renderer::new();
        renderer.threads = 0;
        let opts = RenderOptions { supersample_by: Some(4), ..smooth() };
        renderer.render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let plain = draw(false);
    let glowing = draw(true);
    assert!(glowing.pixel(50, 20)[0] < plain.pixel(50, 20)[0], "the glow darkens the sliver");
    assert_eq!(plain.pixel(50, 60), [0, 0, 0, 255], "the hard edge fills the first row");
    for y in 59..=80 {
        for x in 19..=80 {
            assert_eq!(glowing.pixel(x, y), plain.pixel(x, y), "the rectangle at ({x}, {y})");
        }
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

/// A dot smaller than a pixel of the larger frame shows in the corner between four of them.
#[test]
fn a_tiny_dot_shows_between_pixels() {
    let r = exported(shapes::rectangle(Rect::new(49.9, 49.9, 50.1, 50.1)), Appearance::basic(black(), Paint::None, 0.0), &smooth());
    let drawn = ink(&r, 49) + ink(&r, 50);
    assert!((drawn - 0.04).abs() < 0.01, "{drawn} of a pixel, for 0.04");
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
    assert!(half > 0.08 && (half * 2.0 - full).abs() < 0.03, "{half} at half opacity, {full} at full");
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
            assert_as_wide(range(&rendered), 0.2, &format!("object fill {object_fill}"));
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
