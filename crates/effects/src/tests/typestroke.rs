//! Character strokes of outlined type under the type's transform ([`paint_type_piece`]): a live
//! stroke with a scaled weight under a similarity, otherwise the area the stroke paints in text
//! space, placed by the transform and filled.

use craft_geom::{Affine, FillRule, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Dash, LineCap, LineJoin, Node, NodeId, StrokeAlign};

use crate::*;

const BOX: Rect = Rect::new(0.0, 0.0, 10.0, 10.0);

fn red() -> Color {
    Color::rgb(1.0, 0.0, 0.0)
}

/// A black run with a red stroke of `width` and round joins.
fn style(width: f64) -> CharStyle {
    CharStyle {
        fill: Paint::solid(Color::BLACK),
        stroke: Paint::solid(red()),
        stroke_width: width,
        stroke_join: LineJoin::Round,
        ..CharStyle::default()
    }
}

/// A 10 x 10 square in text space standing in for a glyph.
fn square() -> Node {
    Node::path(NodeId(7), shapes::rectangle(BOX), Appearance::default())
}

fn area(n: &Node) -> f64 {
    craft_pathops::area(n.path_data().unwrap(), FillRule::NonZero).abs()
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 0.05)
}

#[test]
fn an_uneven_scale_fills_the_stroke_the_canvas_paints() {
    let mut piece = square();
    let stroke = paint_type_piece(&mut piece, &style(4.0), BOX, Affine::scale_non_uniform(3.0, 1.0)).expect("a filled stroke");
    assert!(piece.appearance.stroke().is_none(), "the piece keeps only its fill");
    assert_eq!(piece.appearance.fill_paint(), Paint::solid(Color::BLACK));
    assert_eq!(piece.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 30.0, 10.0));
    assert!(stroke.appearance.stroke().is_none());
    assert_eq!(stroke.appearance.fill_paint(), Paint::solid(red()));
    assert_eq!(stroke.id, NodeId(7));
    // 4 pt across in text space: 12 pt across the upright sides and 4 pt across the level ones.
    let b = stroke.geometric_bounds().unwrap();
    assert!(near(b, Rect::new(-6.0, -2.0, 36.0, 12.0)), "{b:?}");
    // The ring of a 10 pt square stroked 4 pt with round joins (180 + 4π outside, 36 inside), 3 times as wide.
    let ring = 180.0 + 4.0 * std::f64::consts::PI - 36.0;
    assert!((area(&stroke) - 3.0 * ring).abs() < 0.5, "{}", area(&stroke));
}

#[test]
fn a_similarity_keeps_the_live_stroke_with_a_scaled_weight() {
    for (xf, weight) in [
        (Affine::translate((5.0, 5.0)), 4.0),
        (Affine::scale(2.0), 8.0),
        (Affine::rotate(0.5) * Affine::scale(2.0), 8.0),
        (Affine::scale_non_uniform(-2.0, 2.0), 8.0),
    ] {
        let mut piece = square();
        assert!(paint_type_piece(&mut piece, &style(4.0), BOX, xf).is_none(), "{xf:?}");
        let st = piece.appearance.stroke().expect("a live stroke");
        assert!((st.width - weight).abs() < 1e-9, "{xf:?}: {}", st.width);
        assert_eq!(st.join, LineJoin::Round);
    }
}

#[test]
fn shears_and_flattening_transforms_fill_the_stroke() {
    // A shear keeps the area.
    let mut piece = square();
    let stroke = paint_type_piece(&mut piece, &style(4.0), BOX, Affine::skew(0.5, 0.0)).expect("a filled stroke");
    let ring = 180.0 + 4.0 * std::f64::consts::PI - 36.0;
    assert!((area(&stroke) - ring).abs() < 0.5, "{}", area(&stroke));
    // Flattened to a line or a point: no division by the determinant, nothing non-finite.
    for xf in [Affine::scale_non_uniform(2.0, 0.0), Affine::scale(0.0)] {
        let mut piece = square();
        let stroke = paint_type_piece(&mut piece, &style(4.0), BOX, xf).expect("a filled stroke");
        assert!(piece.appearance.stroke().is_none());
        if let Some(b) = stroke.geometric_bounds() {
            assert!([b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) && b.height().abs() < 1e-9, "{xf:?}: {b:?}");
        }
    }
}

/// A square 10 pt wide on the page before a 3 x 1 stretch, set `scale` times smaller in text space
/// and enlarged by the type's transform, with a stroke of `width` pt and dashes and gaps of `dash`
/// pt at the enlarged size.
fn tiny_type_stroke(scale: f64, width: f64, dash: Option<f64>, align: StrokeAlign) -> Option<Node> {
    let bounds = Rect::new(0.0, 0.0, 10.0 / scale, 10.0 / scale);
    let mut piece = Node::path(NodeId(7), shapes::rectangle(bounds), Appearance::default());
    let dash = dash.map(|d| Dash { pattern: vec![d / scale; 2], ..Default::default() });
    let style = CharStyle { stroke_dash: dash, stroke_align: align, ..style(width / scale) };
    paint_type_piece(&mut piece, &style, bounds, Affine::scale_non_uniform(3.0, 1.0) * Affine::scale(scale))
}

#[test]
fn tiny_type_enlarged_unevenly_keeps_its_thin_stroke() {
    // 0.004 pt across in text space, 4 pt across the level sides on the page.
    let stroke = tiny_type_stroke(1000.0, 4.0, None, StrokeAlign::Center).expect("a filled stroke");
    let b = stroke.geometric_bounds().unwrap();
    assert!(near(b, Rect::new(-6.0, -2.0, 36.0, 12.0)), "{b:?}");
    let ring = 180.0 + 4.0 * std::f64::consts::PI - 36.0;
    assert!((area(&stroke) - 3.0 * ring).abs() < 0.5, "{}", area(&stroke));
    // Alignment keeps the stroke on its side of the path at that size too.
    let inside = tiny_type_stroke(1000.0, 4.0, None, StrokeAlign::Inside).expect("a filled stroke");
    assert!(near(inside.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 30.0, 10.0)), "{:?}", inside.geometric_bounds());
    assert!((area(&inside) - 3.0 * (100.0 - 4.0)).abs() < 0.5, "{}", area(&inside));
}

#[test]
fn tiny_type_enlarged_unevenly_keeps_its_dashes() {
    let dashed = |scale| tiny_type_stroke(scale, 1.0, Some(2.0), StrokeAlign::Center).expect("dashes");
    // 0.002 pt dashes in text space are the dashes of the same type set at its size on the page.
    let (tiny, ordinary) = (dashed(1000.0), dashed(1.0));
    let count = |n: &Node| n.path_data().unwrap().subpaths.len();
    assert!(count(&tiny) > 1, "the stroke is cut into dashes");
    assert_eq!(count(&tiny), count(&ordinary));
    assert!((area(&tiny) - area(&ordinary)).abs() < 0.5, "{} and {}", area(&tiny), area(&ordinary));
    // Dashes too fine for text space are a solid ring, as on the canvas.
    let solid = tiny_type_stroke(1000.0, 4.0, Some(0.0005), StrokeAlign::Center).expect("a solid stroke");
    let ring = 180.0 + 4.0 * std::f64::consts::PI - 36.0;
    assert!((area(&solid) - 3.0 * ring).abs() < 0.5, "{}", area(&solid));
}

#[test]
fn a_shear_that_enlarges_tiny_type_keeps_its_stroke() {
    let bounds = Rect::new(0.0, 0.0, 0.01, 0.01);
    let mut piece = Node::path(NodeId(7), shapes::rectangle(bounds), Appearance::default());
    let xf = Affine::skew(0.5, 0.0) * Affine::scale(1000.0);
    let stroke = paint_type_piece(&mut piece, &style(0.004), bounds, xf).expect("a filled stroke");
    // A shear keeps the area.
    let ring = 180.0 + 4.0 * std::f64::consts::PI - 36.0;
    assert!((area(&stroke) - ring).abs() < 0.5, "{}", area(&stroke));
}

#[test]
fn a_huge_stretch_still_outlines_the_stroke() {
    // The dashes of the circle are cut at arc lengths along its curves.
    let circle = Node::path(NodeId(7), shapes::ellipse(BOX), Appearance::default());
    let dash = Dash { pattern: vec![3.0, 1.0], ..Default::default() };
    for (mut piece, style) in [(square(), style(4.0)), (circle, CharStyle { stroke_dash: Some(dash), ..style(4.0) })] {
        let stroke = paint_type_piece(&mut piece, &style, BOX, Affine::scale_non_uniform(1e70, 1.0)).expect("a filled stroke");
        let b = stroke.geometric_bounds().unwrap();
        assert!(b.y0 >= -2.05 && b.y0 < -1.0 && b.y1 <= 12.05 && b.y1 > 11.0, "{b:?}");
    }
}

/// With Trim Inner Stroke Lobes on Tight Curves, the canvas decides the lobes of character strokes
/// in text space, where a lobe of tiny type is too short to trim.
#[test]
fn enlarged_tiny_type_keeps_the_lobes_the_canvas_keeps() {
    use kurbo::Shape;
    // A three-quarter arc of radius 30 under a 150 pt stroke, 3 times as wide on the page: the lobe
    // past its center shows in the quarter between the caps.
    let mut arc = craft_geom::BezPath::new();
    arc.move_to((30.0, 0.0));
    kurbo::Arc::new((0.0, 0.0), (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let paints_lobe = |scale: f64, trim: bool| {
        let small = Affine::scale(scale.recip()) * &arc;
        let mut piece = Node::path(NodeId(7), craft_geom::PathData::from_bezpath(&small), Appearance::default());
        let st = CharStyle { stroke_cap: LineCap::Butt, ..style(150.0 / scale) };
        let stretch = Affine::scale_non_uniform(3.0, 1.0);
        let filled = stroke::with_trim_inner_lobes(trim, || paint_type_piece(&mut piece, &st, BOX, stretch * Affine::scale(scale)));
        filled.expect("a filled stroke").path_data().unwrap().to_bezpath().winding(stretch * kurbo::Point::new(14.0, -14.0)) != 0
    };
    assert!(paints_lobe(1.0, false), "strokes keep their lobes with trimming off");
    assert!(!paints_lobe(1.0, true), "type at its size loses the lobe");
    assert!(paints_lobe(200_000.0, true), "tiny type keeps it");
}

/// Each turn of a run is decided on its own: one that is trimmed does not trim the others.
#[test]
fn enlarged_tiny_type_trims_only_the_turns_the_canvas_trims() {
    use kurbo::Shape;
    // Three-quarter arcs around the origin and (0.2, 0) under a 0.04 pt stroke. Along each quarter
    // turn, a curve of its own, their inner sides run backward by 0.022 and 0.003 pt: past the
    // cutoff of 0.01 pt, and not past it.
    let mut run = craft_geom::BezPath::new();
    for (x, r) in [(0.0, 0.006), (0.2, 0.018)] {
        run.move_to((x + r, 0.0));
        kurbo::Arc::new((x, 0.0), (r, r), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(1e-5, |a, b, c| run.curve_to(a, b, c));
    }
    let st = CharStyle { stroke_cap: LineCap::Butt, ..style(0.04) };
    let xf = Affine::scale_non_uniform(3000.0, 1000.0);
    let outlined = |trim: bool| {
        let mut piece = Node::path(NodeId(7), craft_geom::PathData::from_bezpath(&run), Appearance::default());
        let filled = stroke::with_trim_inner_lobes(trim, || paint_type_piece(&mut piece, &st, BOX, xf));
        filled.expect("a filled stroke").path_data().unwrap().to_bezpath()
    };
    // The lobes past the arcs' centers show in the quarters between their caps.
    let (tight, wide) = (xf * kurbo::Point::new(0.004, -0.004), xf * kurbo::Point::new(0.2006, -0.0006));
    let (swept, trimmed) = (outlined(false), outlined(true));
    assert!(swept.winding(tight) != 0 && swept.winding(wide) != 0, "with trimming off both lobes are painted");
    assert_eq!(trimmed.winding(tight), 0, "the lobe of the tight arc is trimmed");
    assert_ne!(trimmed.winding(wide), 0, "that of the wide arc stays");
}

/// A thin stroke of tiny type that is too complex to outline at the size it is shown at is an error
/// where outlines must be complete. It does not vanish as a sliver of its own size.
#[test]
fn an_enlarged_stroke_past_the_outline_budget_is_reported() {
    // Every edge of the repeated triangle meets the others, so the alignment clip is past the budget.
    let corners = [(0.0, 0.0), (0.1, 0.0), (0.0, 0.1)].map(craft_geom::Point::from);
    let triangle = craft_geom::SubPath::polyline(&corners.repeat(1024), true);
    let mut piece = Node::path(NodeId(7), craft_geom::PathData::single(triangle), Appearance::default());
    // One dash on the first edge.
    let dash = Dash { pattern: vec![0.02, 1000.0], ..Default::default() };
    let st = CharStyle { stroke_dash: Some(dash), stroke_align: StrokeAlign::Inside, stroke_cap: LineCap::Butt, ..style(0.004) };
    let xf = Affine::scale_non_uniform(1000.0, 500.0);
    assert!(try_live_outlines(|| paint_type_piece(&mut piece, &st, BOX, xf)).is_err());
}

#[test]
fn the_stroke_options_shape_the_filled_stroke_in_text_space() {
    let xf = Affine::scale_non_uniform(3.0, 1.0);
    let filled = |st: CharStyle| paint_type_piece(&mut square(), &st, BOX, xf);
    // No stroke, or no weight: nothing is filled.
    assert!(filled(style(0.0)).is_none());
    assert!(filled(CharStyle { stroke: Paint::None, ..style(4.0) }).is_none());
    // Inside and outside alignment are kept to their side of the square before it is scaled.
    let inside = filled(CharStyle { stroke_align: StrokeAlign::Inside, ..style(4.0) }).unwrap();
    assert!(near(inside.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 30.0, 10.0)));
    assert!((area(&inside) - 3.0 * (100.0 - 4.0)).abs() < 0.5, "{}", area(&inside));
    let outside = filled(CharStyle { stroke_align: StrokeAlign::Outside, ..style(4.0) }).unwrap();
    assert!(near(outside.geometric_bounds().unwrap(), Rect::new(-12.0, -4.0, 42.0, 14.0)), "{:?}", outside.geometric_bounds());
    // Dashes are laid out along the square in text space: half of each 10 pt is painted.
    let solid = area(&filled(style(1.0)).unwrap());
    let dash = Dash { pattern: vec![5.0, 5.0], ..Default::default() };
    let dashed = area(&filled(CharStyle { stroke_dash: Some(dash), ..style(1.0) }).unwrap());
    assert!(dashed < 0.7 * solid && dashed > 0.3 * solid, "{dashed} of {solid}");
}

#[test]
fn a_gradient_on_the_stroke_stays_where_the_stroke_had_it() {
    let stops = vec![GradientStop::new(0.0, red()), GradientStop::new(1.0, Color::BLACK)];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut piece = square();
    let stroke = paint_type_piece(&mut piece, &CharStyle { stroke: ramp, ..style(4.0) }, BOX, Affine::scale_non_uniform(3.0, 1.0)).unwrap();
    let Paint::Gradient(g) = stroke.appearance.fill_paint() else { panic!("a gradient fill") };
    // Fitted across the stroke's box in text space (the square grown by half the weight), then scaled.
    let geom = g.geom.expect("placed");
    assert!((geom.start.x + 6.0).abs() < 1e-6 && (geom.end.x - 36.0).abs() < 1e-6, "{geom:?}");
}
