//! Clipped art beside art that blends with what is below it, in a clipping layer or in a clip group. The clip is then a
//! clip path that cuts each fill, stroke, image and effect on its own. Each of them still fades once along the edge of
//! the clip, as it does where the clip cuts the finished art.

use super::clip::with_effect;
use super::meshwarp::png_of;
use crate::geometry::{EDGE_ELEMENTS_READ, FillEdge};
use crate::group::{CLIPS_PUSHED_AGAIN, ClipPath, PIECE_LAYERS};
use crate::kept_paths::RUN;
use crate::*;
use craft_geom::{PathData, Point, SubPath, Vec2, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::live::mesh_warp_image;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Arrowhead, ImageBlob, ImageObject, LayerColor, StrokeAlign, StrokeGradientMode, StrokeLayer, Symbol,
};

/// The box of the circle that clips the art. Its edge runs through pixels.
const CIRCLE: Rect = Rect::new(25.4, 24.6, 75.4, 74.6);
/// The box of a circle that holds the whole page.
const AROUND: Rect = Rect::new(-100.0, -100.0, 200.0, 200.0);
/// A square that holds [`CIRCLE`].
const SQUARE: Rect = Rect::new(10.0, 10.0, 90.0, 90.0);

/// Makes the art to clip. A clip group in it also holds a small square drawn with the blend mode.
type Art = fn(&mut Document, BlendMode) -> Node;

/// A page whose layer clips what `art` makes, and a small black square over it drawn with `blend`, to the ellipse in
/// `clip`. A square that multiplies makes the clip a clip path of each object. With a square in Normal mode the clip
/// cuts the finished art.
fn page(art: Art, blend: BlendMode, clip: Rect) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.setup.outline_images = true;
    let clip = Node::path(d.alloc_id(), shapes::ellipse(clip), Appearance::default());
    let children = [clip, art(&mut d, blend), small_square(&mut d, blend)].map(Arc::new);
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.children_mut().unwrap().extend(children);
    layer.set_clips(true);
    d
}

/// Render `d` over white on `threads` worker threads, or on the calling thread alone when there are none.
fn render(d: &Document, view: Affine, threads: u16) -> Rendered {
    render_with(d, view, threads, &RenderOptions::default())
}

/// Render as [`render`] does, with the anti-aliasing and the supersampling that `edges` sets.
fn render_with(d: &Document, view: Affine, threads: u16, edges: &RenderOptions) -> Rendered {
    let mut r = Renderer::new();
    r.threads = threads;
    let options = RenderOptions { background: Some([255, 255, 255, 255]), mark_undecoded_images: true, ..edges.clone() };
    r.render(d, 100, 100, view, &options)
}

/// The most that a value of a pixel differs between `a` and `b`, and the place of that pixel.
fn most_apart(a: &Rendered, b: &Rendered) -> (u8, (u32, u32)) {
    let places = (0..a.height).flat_map(|y| (0..a.width).map(move |x| (x, y)));
    let apart = |(x, y)| (0..4).map(|c| a.pixel(x, y)[c].abs_diff(b.pixel(x, y)[c])).max().unwrap();
    places.map(|at| (apart(at), at)).max().unwrap()
}

/// A rectangle over `area` filled with `color`.
fn filled(d: &mut Document, area: Rect, color: Color) -> Node {
    super::rect_node(d, area, Paint::solid(color), Paint::None, 0.0)
}

/// A small black square in the middle of the page drawn with `blend`.
fn small_square(d: &mut Document, blend: BlendMode) -> Node {
    let mut n = filled(d, Rect::new(48.0, 48.0, 52.0, 52.0), Color::BLACK);
    n.blend = blend;
    n
}

/// A group that clips `art` to `clip`.
fn clip_group(d: &mut Document, clip: PathData, art: Vec<Node>) -> Node {
    let clip = Node::path(d.alloc_id(), clip, Appearance::default());
    let children = std::iter::once(clip).chain(art).map(Arc::new).collect();
    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
}

/// A black square clipped to [`SQUARE`].
fn clipped_square(d: &mut Document) -> Node {
    let art = filled(d, SQUARE.inflate(5.0, 5.0), Color::BLACK);
    clip_group(d, shapes::rectangle(SQUARE), vec![art])
}

/// `path` with the stroke `st` and no fill.
fn stroked(d: &mut Document, path: PathData, st: StrokeLayer) -> Node {
    Node::path(d.alloc_id(), path, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() })
}

/// An image of `side` by `side` pixels placed by `xf`, whose file is `png`.
fn image(d: &mut Document, png: Vec<u8>, side: u32, xf: Affine) -> Node {
    d.images.insert("pic".into(), ImageBlob::png(png));
    let im = ImageObject { key: "pic".into(), width: side, height: side, xf, link: None, placement: Default::default(), pixels: None };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
}

/// A black image, every pixel `alpha` opaque, distorted over the page.
fn distorted(d: &mut Document, alpha: u8) -> Node {
    let mut n = image(d, png_of(32, [0, 0, 0, alpha]), 32, Affine::IDENTITY);
    n.set_image_corners([(-20.0, 3.3), (97.0, 0.0), (90.0, 95.0), (10.0, 99.5)].map(|(x, y)| Point::new(x, y))).unwrap();
    n
}

/// A layer that holds `n` and whose Preview is off.
fn outlined(d: &mut Document, n: Node) -> Node {
    let mut layer = Node::layer(d.alloc_id(), "Outlined", LayerColor::Preset(0));
    let NodeKind::Layer { children, preview, .. } = &mut layer.kind else { panic!("a layer") };
    children.push(Arc::new(n));
    *preview = false;
    layer
}

/// `n` with a glow that is black in its middle.
fn glowing(n: Node) -> Node {
    with_effect(n, "stylize.innerGlow", json!({"source": "center", "blur": 4, "opacity": 100, "color": "#000000", "mode": "normal"}))
}

/// An instance of a new symbol `name` that shows `art`. Its black shadow lies `x` to the right of it and is blurred by `blur`.
fn shadowed_instance(d: &mut Document, name: &str, art: Node, (x, blur): (f64, f64)) -> Node {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    with_effect(n, "stylize.dropShadow", json!({"x": x, "y": 0, "blur": blur, "opacity": 100, "color": "#000000", "mode": "normal"}))
}

/// Make a path with a black stroke outside it. The stroke crosses the left side of [`CIRCLE`], and the rest of that
/// circle lies inside the path.
fn stroke_outside(d: &mut Document) -> Node {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    st.align = StrokeAlign::Outside;
    stroked(d, shapes::rectangle(Rect::new(30.0, 10.0, 90.0, 90.0)), st)
}

/// Make a line across the left side of [`CIRCLE`] that ends inside it, with the arrowhead `end`. The gradient of its
/// stroke runs from black to blue, along or across the line as `mode` says.
fn gradient_line(d: &mut Document, mode: StrokeGradientMode, width: f64, end: Option<Arrowhead>) -> Node {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(gradient)), width);
    st.gradient_mode = mode;
    st.end_arrow = end;
    stroked(d, PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(70.0, 50.0)], false)), st)
}

/// Make an instance of a symbol that shows a black square inside [`CIRCLE`]. The blurred shadow of the instance lies on
/// the left side of that circle.
fn square_with_shadow(d: &mut Document) -> Node {
    let art = filled(d, Rect::new(45.0, 35.0, 65.0, 65.0), Color::BLACK);
    shadowed_instance(d, "Square", art, (-30.0, 2.5))
}

/// Make an instance of a symbol that holds a clip group of `object` and a small square drawn with `blend`. Its blurred
/// shadow spreads onto the left side of the page from `object`, which lies across that side. Left of the page, the clip
/// covers a half of each pixel in the columns 2 to 21, so art that it cuts twice is half as dark as art cut once.
fn shadowed_bars(d: &mut Document, blend: BlendMode, object: Node) -> Node {
    // Each bar covers a half of two columns. The last rectangle holds the small square.
    let bars = (1..=10).map(|i| -2.0 * f64::from(i)).map(|x| Rect::new(x - 0.5, 0.0, x + 0.5, 100.0));
    let rects = bars.chain([Rect::new(40.0, 40.0, 60.0, 60.0)]);
    let clip = PathData::new(rects.flat_map(|r| shapes::rectangle(r).subpaths).collect());
    let art = vec![small_square(d, blend), object];
    let group = clip_group(d, clip, art);
    shadowed_instance(d, "Bars", group, (0.0, 10.0))
}

/// Each kind of object that is drawn in clipped layers or blurred fades once along the edge of a clip, whether the
/// clip is a clip path of the object or cuts the finished art, also in a turned view and with worker threads.
#[test]
fn an_object_fades_once_along_the_edge_of_a_clip() {
    let rows: [(&str, Art); _] = [
        ("a distorted image", |d, _| distorted(d, 255)),
        ("a distorted image that is partly transparent", |d, _| distorted(d, 160)),
        ("a distorted image in a layer whose Preview is off", |d, _| {
            let image = distorted(d, 255);
            outlined(d, image)
        }),
        ("an image in a mesh warp", |d, _| {
            let flat = image(d, png_of(32, [0, 0, 0, 160]), 32, Affine::translate((10.0, 10.0)) * Affine::scale(2.5));
            let NodeKind::Image(object) = &flat.kind else { panic!("an image") };
            mesh_warp_image(&flat, object, &|p| p, 4, false, false)
        }),
        ("a clip group", |d, _| clipped_square(d)),
        ("a clip group with an edge in the same pixels", |d, _| {
            // The left side of this clip lies beside that of the circle, in the same column of pixels.
            let art = filled(d, SQUARE, Color::BLACK);
            clip_group(d, shapes::rectangle(Rect::new(25.6, 48.0, 60.0, 51.0)), vec![art])
        }),
        ("a clip group in a clip group", |d, blend| {
            let art = vec![clipped_square(d), small_square(d, blend)];
            clip_group(d, shapes::ellipse(Rect::new(5.4, 24.6, 65.4, 84.6)), art)
        }),
        ("a clipping layer", |d, _| {
            let mut group = clipped_square(d);
            let mut layer = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(0));
            layer.children_mut().unwrap().append(group.children_mut().unwrap());
            layer.set_clips(true);
            layer
        }),
        ("a stroke inside its path", |d, _| {
            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 60.0);
            st.align = StrokeAlign::Inside;
            stroked(d, shapes::rectangle(SQUARE), st)
        }),
        ("a stroke outside its path", |d, _| stroke_outside(d)),
        ("a gradient along a line with an arrowhead", |d, _| gradient_line(d, StrokeGradientMode::Along, 6.0, Some(Arrowhead::Triangle))),
        ("a gradient across a line", |d, _| gradient_line(d, StrokeGradientMode::Across, 20.0, None)),
        // The objects that glow are as white as the page, so that only the glow shows.
        ("an inner glow of a path", |d, _| glowing(filled(d, SQUARE, Color::WHITE))),
        ("an inner glow of an image", |d, _| glowing(image(d, png_of(32, [255; 4]), 32, Affine::translate((10.0, 10.0)) * Affine::scale(2.5)))),
        ("a shadow of a symbol instance", |d, _| square_with_shadow(d)),
        ("a shadow at half strength that multiplies", |d, _| {
            // A cyan shadow that multiplies darkens the red square below it. It adds no green and no blue.
            let below = filled(d, SQUARE, Color::rgb(1.0, 0.0, 0.0));
            let mut above = square_with_shadow(d);
            let shadow = &mut above.appearance.effects[0].params;
            for (name, value) in [("color", json!("#00ffff")), ("mode", json!("multiply")), ("opacity", json!(50))] {
                shadow[name] = value;
            }
            Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(below), Arc::new(above)], clip: false })
        }),
        ("the mark of an image that can't be decoded", |d, _| {
            // The lines from corner to corner cross in the pixel (25, 49).
            let n = image(d, vec![1, 2, 3], 200, Affine::translate((-74.5, -50.5)));
            clip_group(d, shapes::rectangle(SQUARE), vec![n])
        }),
    ];
    let middle = Affine::translate((50.0, 50.0));
    let turned = middle * craft_geom::rotate_deg(30.0) * Affine::scale(1.2) * middle.inverse();
    for (what, art) in rows {
        // The circle covers a part of the pixel (25, 49), and the art covers all or a part of it.
        let [cut, whole] = [CIRCLE, AROUND].map(|clip| render(&page(art, BlendMode::Normal, clip), Affine::IDENTITY, 0).pixel(25, 49)[0]);
        assert!(whole.saturating_add(20) < cut && cut < 235, "{what}: {cut} at the edge of the circle, {whole} inside a clip");
        for (view, threads) in [(Affine::IDENTITY, 0), (Affine::IDENTITY, 2), (turned, 0)] {
            let [each, finished] = [BlendMode::Multiply, BlendMode::Normal].map(|blend| render(&page(art, blend, CIRCLE), view, threads));
            let (most, at) = most_apart(&each, &finished);
            assert!(most <= 6, "{what}, {threads} threads, {view:?}: {most} levels apart at {at:?}");
        }
    }
}

/// A distorted image takes a clip path off its context, and pushes it again, only where an edge of the clip runs through
/// the image on the page. The layers of its pieces cover the pieces alone in each case.
#[test]
fn a_distorted_image_leaves_a_clip_path_without_an_edge_in_it_on_the_context() {
    let rows: [(&str, Art); _] = [
        ("in the preview", |d, _| distorted(d, 255)),
        ("in a layer whose Preview is off", |d, _| {
            let image = distorted(d, 255);
            outlined(d, image)
        }),
    ];
    for (what, art) in rows {
        for (edge, clip, pushes) in [
            ("around the image", AROUND, false),
            ("through the image beside the page", Rect::new(-10.0, -100.0, 210.0, 200.0), false),
            ("through the image on the page", CIRCLE, true),
        ] {
            PIECE_LAYERS.with_borrow_mut(Vec::clear);
            CLIPS_PUSHED_AGAIN.set(0);
            render(&page(art, BlendMode::Multiply, clip), Affine::IDENTITY, 0);
            let pushed = CLIPS_PUSHED_AGAIN.get();
            assert_eq!(pushed > 0, pushes, "{what}, the edge of the clip {edge}: {pushed} clip paths pushed again");
            let areas = PIECE_LAYERS.with_borrow(Vec::clone);
            let (covered, whole) = (areas.iter().sum::<f64>(), 100.0 * 100.0 * areas.len() as f64);
            assert!(covered > 0.0 && covered < 0.5 * whole, "{what}, the edge of the clip {edge}: {covered} pixels in {} layers", areas.len());
        }
    }
}

/// A clip path with hard edges shows all or nothing of each pixel, so it stays on its context for an object that is drawn
/// in a clipped layer. A supersampled picture is averaged from a larger one with hard edges. Only a blur takes such a
/// clip path off. Each object is cut as it is where the clip cuts the finished art.
#[test]
fn a_clip_path_with_hard_edges_stays_on_the_context() {
    let rows: [(&str, Art, bool); _] = [
        ("a distorted image", |d, _| distorted(d, 160), false),
        ("a clip group", |d, _| clipped_square(d), false),
        ("a stroke outside its path", |d, _| stroke_outside(d), false),
        ("a shadow of a symbol instance", |d, _| square_with_shadow(d), true),
    ];
    let frames = [
        ("smooth edges", RenderOptions::default(), true),
        ("hard edges", RenderOptions { anti_alias: AntiAlias::None, ..Default::default() }, false),
        ("a supersampled picture", RenderOptions { supersample: true, ..Default::default() }, false),
    ];
    for (what, art, blurred) in rows {
        for (edges, options, smooth) in &frames {
            let [(each, pushed), (finished, _)] = [BlendMode::Multiply, BlendMode::Normal].map(|blend| {
                CLIPS_PUSHED_AGAIN.set(0);
                let picture = render_with(&page(art, blend, CIRCLE), Affine::IDENTITY, 0, options);
                (picture, CLIPS_PUSHED_AGAIN.get())
            });
            assert_eq!(pushed > 0, *smooth || blurred, "{what}, {edges}: {pushed} clip paths pushed again");
            let (most, at) = most_apart(&each, &finished);
            assert!(most <= 6, "{what}, {edges}: {most} levels apart at {at:?}");
        }
    }
}

/// The outline of a long clip path is read once to find the objects on its edge, however many objects lie inside it.
#[test]
fn a_long_clip_path_is_read_once_for_all_its_objects() {
    const LINES: usize = 2000;
    let art: Art = |d, blend| {
        let corner = |i: usize| Point::new(50.0, 50.0) + Vec2::from_angle((360.0 * i as f64 / LINES as f64).to_radians()) * 45.0;
        let clip = PathData::single(SubPath::polyline(&(0..LINES).map(corner).collect::<Vec<_>>(), true));
        // Each stroke is drawn in a layer that its path clips. Twenty paths lie in the middle of the clip, and the last one lies
        // across its left side.
        let inside = (0..20).map(|i| Rect::new(30.0 + f64::from(i), 40.0, 40.0 + f64::from(i), 60.0));
        let mut art = vec![small_square(d, blend)];
        for path in inside.chain([Rect::new(0.0, 45.0, 10.0, 55.0)]) {
            let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
            st.align = StrokeAlign::Inside;
            art.push(stroked(d, shapes::rectangle(path), st));
        }
        clip_group(d, clip, art)
    };
    EDGE_ELEMENTS_READ.set(0);
    CLIPS_PUSHED_AGAIN.set(0);
    render(&page(art, BlendMode::Multiply, AROUND), Affine::IDENTITY, 0);
    assert_eq!(CLIPS_PUSHED_AGAIN.get(), 1, "the clip paths that the strokes take off the context");
    let read = EDGE_ELEMENTS_READ.get();
    assert!(read < 2 * LINES, "{read} path elements read for 21 strokes");
}

/// An object that lies inside a clip is a few pixels from its edge. A glow from the sides of the object is as strong there
/// as it is where the clip cuts the finished art.
#[test]
fn a_glow_is_whole_beside_the_edge_of_a_clip() {
    let art: Art = |d, _| {
        let glow = json!({"source": "edge", "blur": 10, "opacity": 100, "color": "#000000", "mode": "normal"});
        with_effect(filled(d, Rect::new(29.0, 46.0, 71.0, 54.0), Color::WHITE), "stylize.innerGlow", glow)
    };
    let [each, finished] = [BlendMode::Multiply, BlendMode::Normal].map(|blend| render(&page(art, blend, CIRCLE), Affine::IDENTITY, 0));
    let side = finished.pixel(29, 50)[0];
    assert!(side < 150, "the glow darkens the side of the object: {side}");
    let (most, at) = most_apart(&each, &finished);
    assert!(most <= 6, "{most} levels apart at {at:?}");
}

/// The clip of a group in a symbol cuts each object of the group once in the shadow of an instance as well. The blur of
/// that shadow also reads the objects beside the page.
#[test]
fn art_in_the_source_of_a_shadow_is_cut_once_by_a_clip() {
    // Each row names a pixel in the shadow and the lightest that it can be.
    let rows: [(&str, Art, (u32, u32), u8); _] = [
        (
            "a shadow beside the page",
            |d, blend| {
                // The inner shadow lies left of the page, from -30 to -1. The blur of the outer one spreads it onto the page.
                let square = filled(d, Rect::new(60.0, 10.0, 89.0, 90.0), Color::BLACK);
                let art = vec![small_square(d, blend), shadowed_instance(d, "Square", square, (-90.0, 2.5))];
                let group = clip_group(d, shapes::rectangle(Rect::new(-40.0, 14.5, 95.0, 85.5)), art);
                shadowed_instance(d, "Group", group, (0.0, 20.0))
            },
            (2, 50),
            190,
        ),
        (
            "a stroke outside its path",
            |d, blend| {
                let art = vec![small_square(d, blend), stroke_outside(d)];
                let group = clip_group(d, shapes::ellipse(CIRCLE), art);
                shadowed_instance(d, "Group", group, (12.0, 1.0))
            },
            (39, 50),
            30,
        ),
        (
            "a clip group across the side of the page",
            |d, blend| {
                let art = filled(d, Rect::new(-40.0, 0.0, 15.0, 100.0), Color::BLACK);
                let object = clip_group(d, shapes::rectangle(Rect::new(-30.0, 10.0, 5.0, 90.0)), vec![art]);
                shadowed_bars(d, blend, object)
            },
            (0, 50),
            225,
        ),
        (
            "a stroke outside its path across the side of the page",
            |d, blend| {
                // The left part of the stroke lies from -21 to 1.
                let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 22.0);
                st.align = StrokeAlign::Outside;
                let object = stroked(d, shapes::rectangle(Rect::new(1.0, 10.0, 15.0, 90.0)), st);
                shadowed_bars(d, blend, object)
            },
            (0, 50),
            225,
        ),
    ];
    for (what, art, (x, y), lightest) in rows {
        for threads in [0, 2] {
            let [each, finished] = [BlendMode::Multiply, BlendMode::Normal].map(|blend| render(&page(art, blend, AROUND), Affine::IDENTITY, threads));
            let shown = finished.pixel(x, y)[0];
            assert!(shown < lightest, "{what}, {threads} threads: the shadow is {shown} at ({x}, {y})");
            let (most, at) = most_apart(&each, &finished);
            assert!(most <= 6, "{what}, {threads} threads: {most} levels apart at {at:?}");
        }
    }
}

/// A filter blurs evenly, also in a view that stretches the page across and squeezes it down. The blur left and right of
/// an object is as dark there as in an even view, up to where it ends. That holds in a clip with an edge near the object
/// and in one without, with and without worker threads.
#[test]
fn a_blur_in_an_uneven_view_is_drawn_to_its_end() {
    fn shadowed_bar(d: &mut Document, blur: f64) -> Node {
        let bar = filled(d, Rect::new(40.0, 20.0, 60.0, 80.0), Color::BLACK);
        shadowed_instance(d, "Bar", bar, (0.0, blur))
    }
    // The mean of both scales of the second view is 4.0625, so each shadow is blurred by 16.25 pixels.
    let rows: [(Art, Affine); 2] =
        [(|d, _| shadowed_bar(d, 16.25), Affine::IDENTITY), (|d, _| shadowed_bar(d, 4.0), Affine::scale_non_uniform(8.0, 0.125))];
    for (clip, threads) in [(CIRCLE, 0), (CIRCLE, 2), (AROUND, 0), (AROUND, 2)] {
        let [even, uneven] = rows.map(|(art, view)| {
            let mut d = page(art, BlendMode::Multiply, clip);
            // The art lies in the same place of each picture. The blur keeps its size in the document.
            Arc::make_mut(&mut d.layers[0]).transform(view.inverse(), false);
            render(&d, view, threads)
        });
        let side = even.pixel(30, 50)[0];
        assert!(side < 240, "{clip:?}, {threads} threads: the blur is {side} ten pixels beside the bar");
        let (most, x) = (0..100).map(|x| (uneven.pixel(x, 50)[0].abs_diff(even.pixel(x, 50)[0]), x)).max().unwrap();
        assert!(most <= 6, "{clip:?}, {threads} threads: {most} levels apart at ({x}, 50)");
    }
}

/// Once a layer with a clip is closed, the clip paths of its context cut what is drawn next, in the transform and with
/// the fill rule that were set last. While the layer is open, the first clip path that may have an edge in the pixels of
/// the layer's clip is off the context with those pushed after it, and the others stay. The pixels beside the context
/// count only in the source of a filter.
#[test]
fn a_closed_layer_leaves_the_clip_paths_on_its_context() {
    let middle = Affine::translate((50.0, 50.0));
    let turned = middle * craft_geom::rotate_deg(20.0) * middle.inverse();
    // Both squares run the same way around: only the even-odd rule makes the smaller one a hole.
    let with_hole = |square: Rect, hole: Rect| {
        let mut path = shapes::rectangle(square).to_bezpath();
        path.extend(shapes::rectangle(hole).to_bezpath().iter());
        path
    };
    let clip_paths = vec![
        ClipPath::new(with_hole(Rect::new(20.0, 20.0, 80.0, 80.0), Rect::new(55.0, 55.0, 65.0, 65.0)), FillRule::EvenOdd, turned, AntiAlias::Art),
        ClipPath::new(shapes::ellipse(CIRCLE).to_bezpath(), FillRule::NonZero, Affine::IDENTITY, AntiAlias::Art),
        ClipPath::new(shapes::rectangle(Rect::new(0.5, -50.0, 60.25, 150.0)).to_bezpath(), FillRule::NonZero, Affine::IDENTITY, AntiAlias::Art),
    ];
    let art = with_hole(SQUARE, Rect::new(40.0, 50.0, 50.0, 60.0));
    let drawn = |layer: Option<(Rect, bool)>| {
        let mut r = Renderer::new();
        let mut ctx = crate::single_threaded_context(100, 100);
        r.clip_paths.clone_from(&clip_paths);
        r.push_clip_paths(&mut ctx);
        ctx.set_transform(turned);
        let taken = layer.map(|(area, in_filter)| {
            let clip = shapes::rectangle(area).to_bezpath();
            r.held.filter_layer = in_filter;
            r.push_clipped_layer(&mut ctx, Some((&clip, FillRule::NonZero)), peniko::BlendMode::default(), 1.0)
        });
        let open = r.clip_paths.len();
        ctx.set_fill_rule(peniko::Fill::EvenOdd);
        if let Some(taken) = taken {
            r.pop_clipped_layer(&mut ctx, taken);
        }
        ctx.set_paint(peniko::Color::BLACK);
        ctx.fill_path(&art);
        let pixels = r.finish(&mut ctx, Default::default()).data().to_vec();
        (pixels, [open, r.clip_paths.len()])
    };
    let (alone, _) = drawn(None);
    let places = [(45, 42), (55, 62), (70, 45)].map(|(x, y)| alone[y * 100 + x].a);
    assert_eq!(places, [255, 0, 0], "the art inside the clip paths, in the hole of the first, and right of the third");
    let above = Rect::new(-13.0, -47.0, 7.0, -27.0);
    for (what, layer, in_filter, clip_paths) in [
        ("a layer over the edges of the hole in the first", Rect::new(45.0, 45.0, 70.0, 70.0), false, [0, 3]),
        ("a layer over the edge of the second", Rect::new(25.0, 47.0, 27.0, 51.0), false, [1, 3]),
        ("a layer over the edge of the third", Rect::new(-6.0, 47.0, 0.0, 53.0), false, [2, 3]),
        ("a layer between the edges", Rect::new(40.0, 40.0, 48.0, 48.0), false, [3, 3]),
        ("a layer left of the context, near the edge of the third", Rect::new(-15.0, 47.0, -9.0, 53.0), false, [3, 3]),
        ("a layer above the context, over the edge of the third", above, false, [3, 3]),
        ("the layer above the context in the source of a filter", above, true, [2, 3]),
    ] {
        let (after, counts) = drawn(Some((layer, in_filter)));
        assert_eq!(counts, clip_paths, "{what}: the clip paths on the context while it is open and after it");
        assert!(after == alone, "{what}: the art drawn after it");
    }
}

/// The edge of a shape lies in a box that its outline runs through, also in a shape with a long outline. It does not
/// lie in a box that is inside the shape, outside it, or only in the bounds of one of its segments.
#[test]
fn the_edge_of_a_shape_lies_where_its_outline_runs() {
    // The lines of a long arc. With the MoveTo at its start, the elements of its path fill six runs.
    const LINES: usize = 6 * RUN - 1;
    let at = |x: f64, y: f64| Rect::new(x - 2.0, y - 2.0, x + 2.0, y + 2.0);
    let corners = [(50.0, 0.0), (100.0, 50.0), (50.0, 100.0), (0.0, 50.0)].map(|(x, y)| Point::new(x, y));
    let path = |points: &[Point], closed: bool| PathData::single(SubPath::polyline(points, closed)).to_bezpath();
    let (circle, diamond, open) = (shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath(), path(&corners, true), path(&corners, false));
    let mut two = open.clone();
    two.extend(shapes::rectangle(Rect::new(200.0, 0.0, 300.0, 100.0)).to_bezpath().iter());
    for (what, shape, area, expected) in [
        ("the middle of a circle", &circle, at(50.0, 50.0), false),
        ("the left side of a circle", &circle, at(0.0, 50.0), true),
        ("a corner of a circle's bounds", &circle, at(6.0, 6.0), false),
        ("a place beside a circle", &circle, at(-20.0, 50.0), false),
        ("a box around a circle", &circle, at(50.0, 50.0).inflate(60.0, 60.0), true),
        ("the middle of a diamond", &diamond, at(50.0, 50.0), false),
        ("a side of a diamond", &diamond, at(75.0, 25.0), true),
        ("a corner of a diamond's bounds", &diamond, at(90.0, 10.0), false),
        // A fill closes the path from its last point to its first.
        ("the open side of a diamond", &open, at(25.0, 25.0), true),
        ("the middle of an open diamond", &open, at(50.0, 50.0), false),
        ("the open side of a diamond beside a square", &two, at(25.0, 25.0), true),
        ("the way from the diamond to the square", &two, at(150.0, 12.5), false),
        ("a path without points", &BezPath::new(), at(0.0, 0.0), false),
    ] {
        assert_eq!(FillEdge::new(shape).may_meet(shape, area), expected, "{what}");
    }
    // The arc covers three quarters of a circle. A fill closes it with a line from the top to the right side. That line lies
    // in the run after those of the arc.
    let corner = |i: usize| Point::new(500.0, 500.0) + Vec2::from_angle((270.0 * i as f64 / LINES as f64).to_radians()) * 500.0;
    let arc: Vec<Point> = (0..=LINES).map(corner).collect();
    let open_arc = path(&arc, false);
    let (mut closed_arc, mut arc_and_square) = (open_arc.clone(), open_arc.clone());
    closed_arc.close_path();
    arc_and_square.extend(shapes::rectangle(Rect::new(2000.0, 0.0, 3000.0, 1000.0)).to_bezpath().iter());
    for (what, shape) in [("an open arc", open_arc), ("a closed arc", closed_arc), ("an arc beside a square", arc_and_square)] {
        let edge = FillEdge::new(&shape);
        let meets = |p: Point| edge.may_meet(&shape, Rect::from_center_size(p, (1.0, 1.0)));
        let missed = arc.windows(2).position(|line| !meets(line[0].midpoint(line[1])));
        assert_eq!(missed, None, "{what}: the lines along the arc");
        let others = [(750.0, 250.0), (500.0, 500.0), (900.0, 100.0)].map(|(x, y)| meets(Point::new(x, y)));
        assert_eq!(others, [true, false, false], "{what}: the line that closes it, the middle of the circle, and a place beyond that line");
    }
}
