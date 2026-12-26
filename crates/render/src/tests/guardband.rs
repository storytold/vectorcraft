//! Shapes that reach far past the view are cut to the guard band before they draw (`guard`):
//! their edges land on the right pixels at a deep zoom, strokes laid out along the whole path keep
//! their dashes where they are as the view pans, and a stroke drawn along the cut path is outlined
//! again after a pan rather than taken from the stroke cache.

use craft_geom::{FillRule, PathData, Point};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Dash, Effect, FillLayer, Node, StrokeLayer};

use crate::renderer::SHAPES_CUT;
use crate::*;

const SIZE: u32 = 100;
/// The closest zoom (64,000%).
const ZOOM: f64 = 640.0;

/// A document holding `path` painted with `items`.
fn doc_with(path: &BezPath, items: Vec<AppearanceItem>) -> Document {
    let mut d = Document::new(1000.0, 1000.0);
    let n = Node::path(d.alloc_id(), PathData::from_bezpath(path), Appearance { items, ..Default::default() });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The view that shows `at` in the middle of the frame at [`ZOOM`].
fn view_at(at: Point) -> Affine {
    let half = f64::from(SIZE) / 2.0;
    Affine::translate((half, half)) * Affine::scale(ZOOM) * Affine::translate((-at.x, -at.y))
}

fn render(r: &mut Renderer, d: &Document, at: Point, outline: bool) -> Rendered {
    r.render(d, SIZE, SIZE, view_at(at), &RenderOptions { background: Some([255, 255, 255, 255]), outline, ..Default::default() })
}

fn rgba(img: &Rendered, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    [img.pixels[i], img.pixels[i + 1], img.pixels[i + 2], img.pixels[i + 3]]
}

fn inked(img: &Rendered, x: u32, y: u32) -> bool {
    rgba(img, x, y)[0] < 64
}

fn blank(img: &Rendered) -> bool {
    img.pixels.as_chunks::<4>().0.iter().all(|[r, g, b, _]| *r > 250 && *g > 250 && *b > 250)
}

#[test]
fn an_infinite_canvas_draws_a_large_solid_fill_at_maximum_zoom() {
    use crate::kurbo::Shape as _;
    let path = Rect::new(0.0, 0.0, 1_000_000.0, 1_000_000.0).to_path(0.1);
    let mut doc = doc_with(&path, vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))]);
    doc.canvas = vectorcraft_doc::CanvasKind::Infinite;
    let center = 500_000.0;
    let view = Affine::translate((50.0, 50.0)) * Affine::scale(100_000.0) * Affine::translate((-center, -center));
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let rendered = Renderer::new().render(&doc, SIZE, SIZE, view, &opts);
    assert!(inked(&rendered, 50, 50));
}

/// A horizontal line from x = -`reach` to `reach` at y = 0.
fn line(reach: f64) -> BezPath {
    let mut bp = BezPath::new();
    bp.move_to((-reach, 0.0));
    bp.line_to((reach, 0.0));
    bp
}

/// The top of a black circle 3,000,000 pt in radius, seen at the closest zoom: the rim crosses the
/// middle row of the frame, black below it and white above. Its far side is 3.8 billion pixels
/// away. The circle is drawn to a tenth of a pixel and turned, so the top lies inside one of its
/// curves rather than at an anchor.
#[test]
fn the_rim_of_a_huge_circle_lands_on_its_pixel_row() {
    let r = 3.0e6;
    let mut circle = kurbo::Circle::new((0.0, 0.0), r).to_path(1e-4);
    circle.apply_affine(Affine::rotate(0.01));
    let d = doc_with(&circle, vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))]);
    let img = render(&mut Renderer::new(), &d, Point::new(0.0, -r), false);
    let mid = SIZE / 2;
    for x in [10, mid, SIZE - 10] {
        assert!(!inked(&img, x, mid - 2), "({x}, {}) above the rim: {:?}", mid - 2, rgba(&img, x, mid - 2));
        assert!(inked(&img, x, mid + 2), "({x}, {}) below the rim: {:?}", mid + 2, rgba(&img, x, mid + 2));
    }
}

/// The edge of a contour gradient on a shape of millions of points lands on its pixels at the
/// closest zoom, at slopes where a rounded far point would move it by tens of pixels: the rim of a
/// circle for an inward one, and the outer edge past a turned rectangle for an outward one.
#[test]
fn the_edge_of_a_huge_contour_gradient_lands_on_its_pixels() {
    use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

    let r = 3.0e6;
    let shapes = [0.3, 0.8, 1.2].into_iter().flat_map(|angle| {
        let turn = Affine::rotate(angle);
        let circle = kurbo::Circle::new((0.0, 0.0), r).to_path(1e-4);
        let block = turn * kurbo::Rect::new(-r, 0.0, r, 2.0 * r).to_path(0.1);
        [
            (angle, circle, ContourDirection::Inward, 1000.0, turn * Point::new(0.0, -r)),
            (angle, block, ContourDirection::Outward, 10.0, turn * Point::new(1234.5, -10.0)),
        ]
    });
    for (angle, path, direction, distance, edge) in shapes {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb8(40, 40, 40))];
        let paint = GradientPaint {
            contour: Some(ContourGradient { direction, distance, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        };
        let d = doc_with(&path, vec![AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(paint))))]);
        let mut renderer = Renderer::new();
        let img = render(&mut renderer, &d, edge, false);
        assert_eq!(renderer.stats.contour_fallbacks, 0, "{direction:?}: the gradient is drawn");
        for along in [-40.0, 0.0, 40.0] {
            // The pixel `out` pixels past the edge.
            let at = |out: f64| {
                let p = Affine::rotate(angle) * Point::new(along, -out) + kurbo::Vec2::splat(f64::from(SIZE) / 2.0);
                (p.x as u32, p.y as u32)
            };
            let (outside, inside) = (at(4.0), at(-4.0));
            assert!(!inked(&img, outside.0, outside.1), "{direction:?} at {angle}: {outside:?} is outside the edge");
            assert!(inked(&img, inside.0, inside.1), "{direction:?} at {angle}: {inside:?} is inside the edge");
        }
    }
}

/// How many shapes a render of `d` at `at` cut to the guard band.
fn cuts(d: &Document, at: Point, zoom: f64) -> usize {
    SHAPES_CUT.with(|c| c.set(0));
    let half = f64::from(SIZE) / 2.0;
    let view = Affine::translate((half, half)) * Affine::scale(zoom) * Affine::translate((-at.x, -at.y));
    Renderer::new().render(d, SIZE, SIZE, view, &RenderOptions::default());
    SHAPES_CUT.with(std::cell::Cell::get)
}

/// Only a shape that reaches far past the view is cut: a letter-sized page's art is not, at a fit
/// zoom or at the closest one, and a stroked circle 3,000,000 pt in radius is, at the closest zoom.
#[test]
fn only_shapes_far_past_the_view_are_cut() {
    let stroke = || vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.05))];
    let page = doc_with(&kurbo::Rect::new(36.0, 36.0, 576.0, 756.0).to_path(0.1), stroke());
    assert_eq!(cuts(&page, Point::new(306.0, 396.0), 1.0), 0);
    assert_eq!(cuts(&page, Point::new(36.0, 36.0), ZOOM), 0);
    let r = 3.0e6;
    let circle = doc_with(&kurbo::Circle::new((0.0, 0.0), r).to_path(0.1), stroke());
    assert_eq!(cuts(&circle, Point::new(0.0, -r), ZOOM), 1);
}

#[test]
fn a_live_transformed_fill_uses_the_visible_band_without_moving_its_edge() {
    let bp = kurbo::Rect::new(0.0, 0.0, 4000.0, 4000.0).to_path(0.1);
    let mut d = doc_with(&bp, vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))]);
    let layer = d.layers[0].id;
    std::sync::Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]).appearance.effects.push(Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 10}),
        visible: true,
    });
    let at = Point::new(10.0, 20.0);
    assert!(cuts(&d, at, ZOOM) > 0, "the effected fill is cut near the view");
    let img = render(&mut Renderer::new(), &d, at, false);
    let mid = SIZE / 2;
    assert!(!inked(&img, mid - 1, mid));
    assert!(inked(&img, mid, mid));
}

/// A dashed line 8,000 pt long, 3 pt on and 2 pt off from its start, at the closest zoom: the
/// gap ends at x = 100 and the dash after it ends at x = 103, wherever the view is.
#[test]
fn dashes_stay_in_place_as_the_view_pans() {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.05);
    st.dash = Some(Dash { pattern: vec![3.0, 2.0], ..Default::default() });
    let d = doc_with(&line(4000.0), vec![AppearanceItem::Stroke(st)]);
    let mut r = Renderer::new();
    let (left, right, mid) = (10, SIZE - 10, SIZE / 2);
    let at_100 = render(&mut r, &d, Point::new(100.0, 0.0), false);
    assert!(!inked(&at_100, left, mid) && inked(&at_100, right, mid), "a gap, then a dash from x = 100");
    let at_103 = render(&mut r, &d, Point::new(103.0, 0.0), false);
    assert!(inked(&at_103, left, mid) && !inked(&at_103, right, mid), "a dash, then a gap from x = 103");
}

#[test]
fn a_live_transformed_stroke_uses_the_visible_band_after_a_pan() {
    let mut d = doc_with(&line(4000.0), vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.05))]);
    let layer = d.layers[0].id;
    std::sync::Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]).appearance.effects.push(Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 20}),
        visible: true,
    });
    let at = Point::new(100.0, 20.0);
    assert!(cuts(&d, at, ZOOM) > 0, "the effected stroke is cut near the view");
    let mut r = Renderer::new();
    let first = render(&mut r, &d, at, false);
    let mid = SIZE / 2;
    assert!(inked(&first, 10, mid) && inked(&first, SIZE - 10, mid));
    assert!(!inked(&first, mid, mid - 20) && !inked(&first, mid, mid + 20));
    let next = Point::new(500.0, 20.0);
    assert_eq!(render(&mut r, &d, next, false).pixels, first.pixels, "panning along the stroke preserves its placement");
}

/// A long plain stroke seen at one place, then at another past the guard band at the same zoom:
/// the second view draws the line where it is, as a new renderer does.
#[test]
fn a_cut_stroke_is_drawn_again_after_a_pan_past_the_band() {
    let st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.05);
    let d = doc_with(&line(4000.0), vec![AppearanceItem::Stroke(st)]);
    let mut r = Renderer::new();
    let first = render(&mut r, &d, Point::new(0.0, 0.0), false);
    assert!(inked(&first, SIZE / 2, SIZE / 2));
    let far = Point::new(1000.0, 0.0);
    let panned = render(&mut r, &d, far, false);
    let fresh = render(&mut Renderer::new(), &d, far, false);
    assert!(inked(&fresh, 10, SIZE / 2) && inked(&fresh, SIZE - 10, SIZE / 2), "the line crosses the view");
    assert_eq!(panned.pixels, fresh.pixels);
}

/// An Outside stroke on a path whose last subpath is open strokes centered, as on the whole path,
/// also when the cut leaves out that open subpath and only a closed one is left near the view.
#[test]
fn an_aligned_stroke_follows_the_whole_paths_closure() {
    let mut bp = kurbo::Rect::new(0.0, -4000.0, 8000.0, 4000.0).to_path(0.1);
    bp.move_to((-3000.0, 3000.0));
    bp.line_to((-2000.0, 3000.0));
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 0.05);
    st.align = vectorcraft_doc::StrokeAlign::Outside;
    let d = doc_with(&bp, vec![AppearanceItem::Stroke(st)]);
    let img = render(&mut Renderer::new(), &d, Point::ZERO, false);
    // The square's left edge is the middle column; the stroke reaches 16 px to each side.
    let mid = SIZE / 2;
    assert!(inked(&img, mid - 8, mid) && inked(&img, mid + 8, mid), "{:?} {:?}", rgba(&img, mid - 8, mid), rgba(&img, mid + 8, mid));
}

/// An open V whose arms lie far from the view, in Outline view at the closest zoom: the line that
/// would close it runs through the view, and the view stays empty.
#[test]
fn outline_view_does_not_close_a_cut_open_path() {
    let mut v = BezPath::new();
    v.move_to((-4000.0, 0.0));
    v.line_to((0.0, -4000.0));
    v.line_to((4000.0, 0.0));
    let d = doc_with(&v, vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 1.0))]);
    let img = render(&mut Renderer::new(), &d, Point::ZERO, true);
    assert!(blank(&img));
}

/// The path a live effect draws in Outline view is cut to the guard band too, and its hairline
/// lands where the effect moved it.
#[test]
fn outline_view_cuts_the_path_drawn_by_a_live_effect() {
    let mut d = Document::new(1000.0, 1000.0);
    let bp = line(4000.0);
    let mut n = Node::path(d.alloc_id(), PathData::from_bezpath(&bp), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    let moved_y = 0.03125;
    n.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": moved_y}), visible: true });

    let symbols = d.symbol_boxes().quick();
    let opts = RenderOptions { outline: true, ..Default::default() };
    // Center the moved hairline on a pixel, so its color is unambiguous with antialiasing.
    let view = view_at(Point::new(0.0, moved_y - 0.5 / ZOOM));
    let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)));
    let f = Frame {
        mt: false,
        exact_pans: true,
        patch: None,
        doc: &d,
        brush_plate: None,
        symbols: &symbols,
        view,
        visible,
        px: 1.0 / ZOOM,
        coarser: 1.0,
        opts: &opts,
        hidden_inputs: Frame::hidden_inputs(&opts),
        ink: crate::ink::Ink::Display,
        output: view,
        plates: None,
        unseparated: None,
        bitmap_source: None,
        mask_source: None,
        unseparated_art: None,
        neutral_editor_marks: false,
        editor_reference: 255,
        editor_marks: None,
        blended_editor_marks: None,
        blending_editor_marks: false,
        editor_probe: None,
    };
    let mut r = Renderer::new();
    let mut ctx = f.offscreen_context(SIZE as u16, SIZE as u16);
    SHAPES_CUT.with(|c| c.set(0));
    // The document's Outline traversal strips effects. Exercise the live-effect drawing route directly.
    r.draw_shape_fx(&mut ctx, &f, &n, &bp, FillRule::NonZero);
    assert_eq!(SHAPES_CUT.with(std::cell::Cell::get), 1);
    ctx.flush();
    let mut pm = vello_cpu::Pixmap::new(SIZE as u16, SIZE as u16);
    ctx.render(&mut pm, &mut r.resources);
    let mid = SIZE / 2;
    let pixel = pm.data()[(mid * SIZE + mid) as usize];
    assert!(pixel.a > 191 && pixel.r < 64, "the moved hairline inks the center pixel");
}
