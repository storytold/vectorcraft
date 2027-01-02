//! Character strokes of outlined type under the type's transform ([`paint_type_piece`]): a live
//! stroke with a scaled weight under a similarity, otherwise the area the stroke paints in text
//! space, placed by the transform and filled.

use craft_geom::{Affine, FillRule, PathData, Rect, Shape, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Dash, FillLayer, LineCap, LineJoin, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer};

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

/// `text` in the font of [`vectorcraft_text::test_fonts::overlap_type`] outlined with the object's
/// own `items`: the path of its one run, that of its rows over the characters when it has any, and
/// the outlines of its glyphs as laid out.
fn outlined(text: &str, style: CharStyle, items: Vec<AppearanceItem>) -> (PathData, Option<PathData>, PathData) {
    let t = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, text, CharStyle { size: 100.0, ..style }).unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let mut laid = kurbo::BezPath::new();
    layout.glyphs.iter().for_each(|g| laid.extend(g.outline.iter()));
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    n.appearance.items = items;
    let art = outline_text(&n).unwrap();
    let paths: Vec<PathData> = art.children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
    (paths[0].clone(), paths.get(1).cloned(), PathData::from_bezpath(&laid))
}

#[test]
fn a_stroked_letter_of_overlapping_contours_is_outlined_as_its_outside() {
    let plain = || CharStyle { fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let (run, rows, laid) = outlined("H", style(4.0), vec![]);
    assert_eq!((laid.subpaths.len(), run.subpaths.len()), (3, 1), "the stems and the crossbar are one contour");
    assert!(rows.is_none());
    // Two stems of 13 × 70 pt and the 28 × 14 pt of the crossbar between them.
    let covered = craft_pathops::area(&run, FillRule::NonZero).abs();
    assert!((covered - 2212.0).abs() < 1.0, "{covered}");
    // Without a stroke, and under a fill of the object's own, the contours stay.
    let (run, rows, laid) = outlined("H", plain(), vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(red())))]);
    assert_eq!((&run, rows.as_ref()), (&laid, Some(&laid)));
    // A stroke of the object's own follows the outside, and the run without one keeps its contours.
    let (run, rows, laid) = outlined("H", plain(), vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0))]);
    assert_eq!(run, laid);
    assert_eq!(rows.unwrap().subpaths.len(), 1);
}

/// The fills of clipping type keep the weights of strokes that are not painted, for an Outline Stroke
/// effect to take ([`vectorcraft_doc::NodeExtras::hidden_text_strokes`]). That effect outlines the
/// outside of the letter too.
#[test]
fn a_hidden_stroke_follows_the_outside_of_overlapping_contours() {
    let hidden = CharStyle { size: 100.0, stroke: Paint::None, ..style(4.0) };
    let t = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, "H", hidden).unwrap();
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    for (kept, contours) in [(false, 3), (true, 1)] {
        n.extras_mut().hidden_text_strokes = kept;
        let art = outline_text(&n).unwrap();
        let pieces = art.children().unwrap();
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].path_data().unwrap().subpaths.len(), contours, "hidden strokes kept: {kept}");
    }
}

/// Beside characters written as text, the fill is drawn on the contours of the font, and the
/// strokes of the characters and of the object on the outside of the letter.
#[test]
fn strokes_beside_text_follow_the_outside_of_overlapping_contours() {
    let t = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, "H", CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let n = Node::new(NodeId(7), NodeKind::Text(Box::new(t.clone())));
    let own = [AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0))];
    let pieces = type_beside_text(&n, &t, &layout, &own, &mut |_, _, _| false);
    let contours = |art: &Node| -> Vec<usize> { art.children().unwrap().iter().map(|c| c.path_data().unwrap().subpaths.len()).collect() };
    assert_eq!(contours(&pieces.placed), [3, 1], "the fill and the object's stroke");
    assert_eq!(contours(&pieces.in_type.unwrap()), [1], "the characters' stroke");
}

/// Fonts of both kinds of outlines draw their contours, one clockwise and one counterclockwise. A
/// letter's outside runs as its contours do, so a letter that overlaps it in the same path adds to
/// a nonzero fill.
#[test]
fn the_outside_of_a_letter_runs_the_way_its_contours_do() {
    let bars = |x: f64| [Rect::new(x, 0.0, x + 10.0, 40.0), Rect::new(x + 5.0, 10.0, x + 30.0, 20.0)];
    let mut letter = kurbo::BezPath::new();
    bars(0.0).iter().for_each(|r| letter.extend(r.to_path(0.1)));
    for glyph in [letter.clone(), letter.reverse_subpaths()] {
        let outside = type_outline(&glyph, true).into_owned();
        assert_eq!(PathData::from_bezpath(&outside).subpaths.len(), 1);
        assert!((outside.area().abs() - 600.0).abs() < 0.01, "{}", outside.area());
        assert_eq!(outside.area() > 0.0, glyph.area() > 0.0);
    }
}

#[test]
fn stroked_letters_with_counters_and_separate_parts_keep_their_contours() {
    for text in ["O", "i"] {
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0));
        let (run, rows, laid) = outlined(text, style(4.0), vec![stroke]);
        assert_eq!(laid.subpaths.len(), 2, "{text}");
        assert_eq!((&run, rows.as_ref()), (&laid, Some(&laid)), "{text}");
    }
}

/// Of each path of outlined type: how many contours it has, and which of its rows are fills.
type Painted = Vec<(usize, Vec<bool>)>;

fn painted(pieces: &[std::sync::Arc<Node>]) -> Painted {
    let rows = |piece: &Node| piece.appearance.items.iter().map(AppearanceItem::is_fill).collect();
    pieces.iter().map(|piece| (piece.path_data().unwrap().subpaths.len(), rows(piece))).collect()
}

fn painted_paths(art: &Node) -> Painted {
    let mut pieces = vec![];
    art.walk(&mut |n| {
        if n.path_data().is_some() {
            pieces.push(std::sync::Arc::new(n.clone()));
        }
    });
    painted(&pieces)
}

/// The `x` of the test font runs against the letter it crosses, so the fill keeps the contours of
/// the font on a path of its own and the stroke follows the outside on another.
#[test]
fn a_fill_keeps_its_contours_where_opposite_letters_overlap() {
    let size = |style: CharStyle| CharStyle { size: 100.0, ..style };
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, size(style(4.0))).unwrap();
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let art = outline_text_to_paint(&n).unwrap();
    assert_eq!(painted(art.children().unwrap()), [(4, vec![true]), (2, vec![false])]);
    // An effect that reshapes the type reshapes one path with both, and a solid is made from one.
    for id in ["path.outlineStroke", solids::EXTRUDE] {
        n.appearance.effects = vec![Effect { id: id.into(), params: serde_json::json!({}), visible: true }];
        let art = outline_text_to_paint(&n).unwrap();
        assert_eq!(painted(art.children().unwrap()), [(2, vec![true, false])], "{id}");
    }
    assert_eq!(solids::solid_paints(&n).len(), 2, "the fill and the stroke of the characters");
    // A Transform effect moves two paths alike, unless it makes copies or another effect reshapes them.
    let transform = |params| Effect { id: "distort.transform".into(), params, visible: true };
    let moved = transform(serde_json::json!({"moveH": 30.0, "rotate": 20.0}));
    let offset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2.0}), visible: true };
    let (apart, together) = (vec![(4, vec![true]), (2, vec![false])], vec![(2, vec![true, false])]);
    for (what, effects, want) in [
        ("moved", vec![moved.clone()], &apart),
        ("copied", vec![transform(serde_json::json!({"moveH": 30.0, "copies": 1}))], &together),
        ("moved, then offset", vec![moved, offset], &together),
    ] {
        n.appearance.effects = effects;
        let art = outline_text_to_paint(&n).unwrap();
        assert_eq!(&painted(art.children().unwrap()), want, "{what}");
        if want == &apart {
            // An effect gives a compound path, whose paths have no fills and strokes of their own.
            let mut reshaped = Painted::new();
            crate::reshape(None, &n, None).unwrap().walk(&mut |piece| {
                if let NodeKind::Compound { children, .. } = &piece.kind {
                    reshaped.push((children.len(), piece.appearance.items.iter().map(AppearanceItem::is_fill).collect()));
                }
            });
            assert_eq!(&reshaped, want, "{what}, with its effects applied");
        }
    }
    n.appearance.effects.clear();
    // An effect on a group around the type reshapes one path, from which Outline Stroke takes the
    // stroke of the letters.
    let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(n.clone())]);
    let widths = |group: &Node| {
        let later = raster::LaterGroups::enter(group);
        let art = outline_text_to_paint(&group.children().unwrap()[0]).unwrap();
        drop(later);
        art.children().unwrap().iter().map(|piece| GeomContext::of(piece).stroke.map(|stroke| stroke.width)).collect::<Vec<_>>()
    };
    assert_eq!(widths(&group), [None, Some(4.0)]);
    for id in ["path.outlineStroke", "path.outlineObject"] {
        group.appearance.effects = vec![Effect { id: id.into(), params: serde_json::json!({}), visible: true }];
        assert_eq!(widths(&group), [Some(4.0)], "{id}");
    }
    let mut hidden = FillLayer::new(Paint::solid(red()));
    hidden.visible = false;
    hidden.effects.push(Effect { id: solids::EXTRUDE.into(), params: serde_json::json!({}), visible: true });
    n.appearance.items.push(AppearanceItem::Fill(hidden));
    let art = outline_text_to_paint(&n).unwrap();
    let visible: Vec<_> = art.children().unwrap().iter().filter(|piece| piece.appearance.items.iter().any(crate::paints)).cloned().collect();
    assert_eq!(painted(&visible), [(4, vec![true]), (2, vec![false])]);

    // Two fonts under fills and strokes of the object's own, in their order.
    let plain = size(CharStyle { fill: Paint::solid(Color::BLACK), ..CharStyle::default() });
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, true, plain).unwrap();
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let stroke = || AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0));
    let fill = || AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    n.appearance.items = vec![stroke(), fill(), fill(), stroke()];
    let art = outline_text_to_paint(&n).unwrap();
    let pieces = art.children().unwrap();
    let characters = [(3, vec![true]), (1, vec![true])];
    assert_eq!(painted(pieces), [&characters[..], &[(2, vec![false]), (4, vec![true, true]), (2, vec![false])]].concat());
    assert_eq!(pieces_of_rows(pieces, &n.appearance.items), 3);
    // The art drawn beside type that a file keeps as text holds the same rows.
    let NodeKind::Text(t) = &n.kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let beside = type_beside_text(&n, t, &layout, &n.appearance.items, &mut |_, _, _| true);
    assert_eq!(painted(beside.placed.children().unwrap()), [(2, vec![false]), (4, vec![true, true]), (2, vec![false])]);

    // Outline Stroke on the object's fill reads the neighboring stroke's settings.
    n.appearance.items = vec![fill(), stroke()];
    n.appearance.items[0].effects_mut().push(Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true });
    let art = outline_text_to_paint(&n).unwrap();
    let pieces = art.children().unwrap();
    assert_eq!(painted(pieces), [&characters[..], &[(2, vec![true, false])]].concat());
    let piece = pieces.last().unwrap();
    let ctx = GeomContext::of(piece).item(&piece.appearance.items[0]);
    assert_eq!(ctx.stroke.map(|stroke| stroke.width), Some(4.0));
    // A plug-in on one of the rows is given all of them.
    n.appearance.items = vec![fill(), stroke()];
    n.appearance.items[1].effects_mut().push(Effect { id: "plugin.test".into(), params: serde_json::json!({}), visible: true });
    let art = outline_text_to_paint(&n).unwrap();
    assert_eq!(painted(art.children().unwrap()), [&characters[..], &[(2, vec![true, false])]].concat());
}

/// Type whose fills need contours of their own copies an outline for each run of fills or strokes while
/// the copies fit. Past the limit they share the outline that strokes follow, and none is left out.
#[test]
fn many_fills_and_strokes_of_type_share_an_outline_past_the_copy_limit() {
    let plain = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, true, plain).unwrap();
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0));
    n.appearance.items = (0..20).flat_map(|_| [fill.clone(), stroke.clone()]).collect();
    let outlined = |room: usize| {
        let (art, made) = vectorcraft_doc::live::with_copy_room(room, || outline_text_to_paint(&n).unwrap());
        assert!(!made.cut, "nothing is left out with room for {room}");
        painted(art.children().unwrap())
    };
    let characters = [(3, vec![true]), (1, vec![true])];
    let copied: Painted = (0..20).flat_map(|_| [(4, vec![true]), (2, vec![false])]).collect();
    assert_eq!(outlined(1_000_000), [&characters[..], &copied].concat());
    let rows = (0..20).flat_map(|_| [true, false]).collect();
    assert_eq!(outlined(100), [&characters[..], &[(2, rows)]].concat());
}

/// The fills and strokes drawn beside type that a file keeps as text share the outline that strokes
/// follow past the same limit.
#[test]
fn many_fills_and_strokes_beside_text_share_an_outline_past_the_copy_limit() {
    let plain = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, true, plain).unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0));
    let items: Vec<_> = (0..20).flat_map(|_| [fill.clone(), stroke.clone()]).collect();
    let n = Node::new(NodeId(7), NodeKind::Text(Box::new(t.clone())));
    let beside = |room: usize| {
        let (pieces, made) = vectorcraft_doc::live::with_copy_room(room, || type_beside_text(&n, &t, &layout, &items, &mut |_, _, _| true));
        assert!(!made.cut, "nothing is left out with room for {room}");
        painted(pieces.placed.children().unwrap())
    };
    let copied: Painted = (0..20).flat_map(|_| [(4, vec![true]), (2, vec![false])]).collect();
    assert_eq!(beside(1_000_000), copied);
    let rows = (0..20).flat_map(|_| [true, false]).collect();
    assert_eq!(beside(100), [(2, rows)]);
    // Without a fill that paints, the strokes share one outline and nothing is copied.
    let hide = |item: &AppearanceItem| match item {
        AppearanceItem::Fill(fill) => AppearanceItem::Fill(FillLayer { visible: false, ..fill.clone() }),
        stroke => stroke.clone(),
    };
    let hidden: Vec<_> = items.iter().map(hide).collect();
    let all = whole_type_outline(&layout, &[], &items);
    let fits = |items: &[AppearanceItem]| vectorcraft_doc::live::with_copy_room(100, || take_row_copies(&all, &[items])).0;
    assert_eq!((all.rows(&hidden).len(), fits(&hidden), fits(&items)), (1, true, false));
    // Hidden fills and strokes go on the outlines of those that draw, and copy none of their own.
    let hidden_stroke = AppearanceItem::Stroke(StrokeLayer { visible: false, ..StrokeLayer::new(Paint::solid(red()), 4.0) });
    let between: Vec<_> = (0..20).flat_map(|_| [hide(&fill), hidden_stroke.clone()]).collect();
    let mixed = [&between[..], std::slice::from_ref(&fill), &between, std::slice::from_ref(&stroke), &between].concat();
    let rows: Vec<_> = all.rows(&mixed).into_iter().map(|(path, row)| (path == all.fill(), row.len())).collect();
    assert_eq!(rows, [(true, 81), (false, 41)]);
    let elements = all.fill().elements().len() + all.stroke().elements().len();
    let fits_in = |room: usize| vectorcraft_doc::live::with_copy_room(room, || take_row_copies(&all, &[&mixed])).0;
    assert_eq!([elements - 1, elements].map(fits_in), [false, true], "two outlines of {elements} elements in all");
}

/// Letters of one font run one way and overlap without a hole: a fill and a stroke stay one path.
#[test]
fn overlapping_letters_of_one_font_stay_one_path() {
    let tight = CharStyle { size: 100.0, tracking: -600.0, ..style(4.0) };
    let t = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, "HH", tight).unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [first, second] = [0, 1].map(|i| layout.glyphs[i].outline.bounding_box());
    assert!(second.x0 < first.x1, "the letters overlap: {first:?}, {second:?}");
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 4.0));
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(red()))), stroke];
    let art = outline_text_to_paint(&n).unwrap();
    assert_eq!(painted(art.children().unwrap()), [(2, vec![true, false]), (2, vec![true, false])]);
    assert_eq!(pieces_of_rows(art.children().unwrap(), &n.appearance.items), 1);
}

/// What takes the outlines of type as shapes is given a path with the fill and the stroke: a
/// Pathfinder operation, whose result has the paints of its front shape, and a 3D effect on a group,
/// which builds from the type what it builds from a path with the same outline and paints.
#[test]
fn an_effect_around_type_takes_its_fill_and_stroke_from_one_path() {
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let group = |member: &Node, id: &str| {
        let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(member.clone())]);
        group.appearance.effects = vec![Effect { id: id.into(), params: serde_json::json!({}), visible: true }];
        group
    };
    let art = outline_text(&n).unwrap();
    let pieces = art.children().unwrap();
    assert_eq!(painted(pieces), [(2, vec![true, false])]);
    let to_paint = |around: &Node| {
        let _shapes = TypeOnOnePath::in_members_of(around);
        painted(outline_text_to_paint(&n).unwrap().children().unwrap())
    };
    for id in ["path.outlineStroke", "pathfinder.add", solids::EXTRUDE, REVOLVE] {
        assert_eq!(to_paint(&group(&n, id)), [(2, vec![true, false])], "{id}");
    }
    assert_eq!(to_paint(&group(&n, "blur.gaussian")), [(4, vec![true]), (2, vec![false])], "a blur takes no paths");
    let repeat = vectorcraft_doc::RepeatSpec::grid(vec![std::sync::Arc::new(n.clone())], 10.0, 10.0);
    let repeat = Node::new(NodeId(8), NodeKind::Repeat(repeat));
    assert_eq!(to_paint(&repeat), [(4, vec![true]), (2, vec![false])], "a plain repeat takes no paths");

    let united = pathfinder_children(None, &group(&n, "pathfinder.add"), Some(&outline_text)).unwrap();
    let mut rows = vec![];
    united.iter().for_each(|shape| shape.walk(&mut |c| rows.extend(c.appearance.items.iter().map(AppearanceItem::is_fill))));
    assert_eq!(rows, [true, false], "the shape has the fill and the stroke");

    let faces = |member: &Node, id: &str| {
        let group = group(member, id);
        let art = if id == REVOLVE { revolve_art(&group) } else { solid_art(&group) };
        let mut paints = vec![];
        art.unwrap().walk(&mut |c| paints.extend(c.appearance.items.iter().map(|item| (c.geometric_bounds(), item.paint().clone()))));
        paints
    };
    for id in [solids::EXTRUDE, REVOLVE] {
        let (of_type, of_path) = (faces(&n, id), faces(&pieces[0], id));
        assert!(!of_path.is_empty(), "{id}");
        assert!(of_type == of_path, "{id}: {} and {} faces", of_type.len(), of_path.len());
    }
    // The faces of the stroke are red, and those of the fill are gray.
    let is_red = |(_, paint): &(Option<Rect>, Paint)| matches!(paint, Paint::Solid { color, .. } if color.to_rgb()[0] > color.to_rgb()[1] + 0.1);
    assert!(faces(&n, solids::EXTRUDE).iter().any(is_red), "the stroke has faces");
}

#[test]
fn type_in_a_plain_symbol_keeps_its_painted_contours() {
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let text = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let instance = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });

    let art = outline_art(None, &instance, Some(&text)).unwrap();
    assert_eq!(painted(art.children().unwrap()[0].children().unwrap()), [(4, vec![true]), (2, vec![false])]);
    let art = instance_as_art(None, &instance, Some(&text)).unwrap();
    assert_eq!(painted_paths(&art), [(4, vec![true]), (2, vec![false])]);
}

#[test]
fn type_in_a_blurred_repeat_keeps_its_painted_contours() {
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let text = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![std::sync::Arc::new(text)], 10.0, 10.0);
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a grid") };
    (*rows, *cols) = (1, 1);
    let mut repeat = Node::new(NodeId(8), NodeKind::Repeat(grid));
    repeat.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 4.0}), visible: true }];

    let art = outline_art(None, &repeat, None).unwrap();
    assert_eq!(painted_paths(&art), [(4, vec![true]), (2, vec![false])]);
}

#[test]
fn type_in_a_projected_symbol_keeps_its_painted_contours() {
    use vectorcraft_doc::PerspectiveAttachment;

    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let text = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let mut instance = Node::new(NodeId(8), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
    let projection = [1.0, 0.0, 40.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0];
    instance.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection), ..Default::default() }));

    let art = reshape(None, &instance, Some(&text)).unwrap();
    assert_eq!(painted(art.children().unwrap()[0].children().unwrap()), [(4, vec![true]), (2, vec![false])]);
}

/// The type in an opacity mask only paints it: its fill keeps the contours of the font, unless the
/// group it is in takes its paths.
#[test]
fn a_projected_mask_uses_the_contours_that_type_paints() {
    use std::sync::Arc;
    use vectorcraft_doc::{Document, OpacityMask};

    let doc = Document::new(200.0, 200.0);
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let text = Arc::new(Node::new(NodeId(7), NodeKind::Text(Box::new(t))));
    let group = Node::group(NodeId(8), vec![Arc::clone(&text)]);
    let mut shape_group = group.clone();
    shape_group.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(red()))));
    let map = craft_geom::Homography([[1.0, 0.0, 40.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let split = [(4, vec![true]), (2, vec![false])];
    let joined = [(2, vec![true, false])];
    let _shapes = TypeOnOnePath::enter();
    for (mask, expected) in [(&*text, &split[..]), (&group, &split[..]), (&shape_group, &joined[..])] {
        let mut path = Node::path(NodeId(10), shapes::rectangle(BOX), Appearance::default_art());
        path.extras_mut().mask = Some(Box::new(OpacityMask::new(mask.clone(), true)));
        for reserving in [false, true] {
            let mut projected = Node::group(NodeId(11), vec![Arc::new(path.clone())]);
            if reserving {
                assert!(project_leaves_reserving(&mut projected, &map, Some(&doc), &|_| true));
            } else {
                project_leaves(&mut projected, &map, Some(&doc));
            }
            let mask = &projected.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
            let mut pieces = vec![];
            mask.walk(&mut |n| {
                if n.path_data().is_some() {
                    pieces.push(Arc::new(n.clone()));
                }
            });
            assert_eq!(painted(&pieces).as_slice(), expected, "mask {}, reserving {reserving}", mask.id.0);
        }
    }
}

/// The contours and rows ([`Painted`]) of the paths and compound paths in `art`, at any depth of its groups.
fn painted_leaves(art: &Node) -> Painted {
    let Some((path, _)) = reshape::leaf_geometry(art) else {
        return art.children().into_iter().flatten().flat_map(|c| painted_leaves(c)).collect();
    };
    vec![(path.subpaths.len(), art.appearance.items.iter().map(AppearanceItem::is_fill).collect())]
}

/// Type `t` with id 7 in a group with id 8 that has `items` and `effects` of its own.
fn grouped(t: vectorcraft_doc::TextObject, items: Vec<AppearanceItem>, effects: Vec<Effect>) -> Node {
    let text = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(text)]);
    group.appearance.items = items;
    group.appearance.effects = effects;
    group
}

/// The letter H of three contours that overlap, with a fill and no stroke.
fn unstroked_letter() -> vectorcraft_doc::TextObject {
    let plain = CharStyle { size: 100.0, stroke: Paint::None, ..style(0.0) };
    vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, "H", plain).unwrap()
}

/// Type without a stroke, outlined in a group with an own stroke, keeps the contours of the font where
/// opposite letters overlap, and has the outside of a letter that covers the same area.
#[test]
fn a_shared_group_stroke_preserves_the_fill_region_of_unstroked_type() {
    let plain = CharStyle { size: 100.0, stroke: Paint::None, ..style(0.0) };
    let crossed = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, plain).unwrap();
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    for (text, contours) in [(crossed, 4), (unstroked_letter(), 1)] {
        let group = grouped(text, vec![stroke.clone()], vec![]);
        let _paths = TypeOnOnePath::in_members_of(&group);
        let member = &group.children().unwrap()[0];
        let art = outline_text_to_paint(member).unwrap();
        assert_eq!(painted(art.children().unwrap()), [(contours, vec![true])]);
    }
}

/// The own stroke of a group goes around the outside of a letter whose contours overlap, in type, in
/// clipping type and in a repeat. The own fill paints the contours of the font, including when a
/// Transform effect moves the group. Offset Path reshapes the outside for both rows.
#[test]
fn the_stroke_of_a_group_follows_the_outside_of_overlapping_contours() {
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let own = |group: &Node| -> Painted {
        let art = evaluate_container(None, group).unwrap();
        art.children().unwrap().iter().filter(|c| c.id == group.id).flat_map(|c| painted_leaves(c)).collect()
    };
    let both = || vec![fill.clone(), stroke.clone()];
    let group = grouped(unstroked_letter(), both(), vec![]);
    assert_eq!(own(&group), [(3, vec![true]), (1, vec![false])]);
    assert_eq!(own(&grouped(unstroked_letter(), vec![stroke.clone()], vec![])), [(1, vec![false])]);
    let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20.0}), visible: true };
    assert_eq!(own(&grouped(unstroked_letter(), both(), vec![moved.clone()])), [(3, vec![true]), (1, vec![false])]);
    let offset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2.0}), visible: true };
    assert_eq!(own(&grouped(unstroked_letter(), both(), vec![offset])), [(1, vec![true]), (1, vec![false])]);

    let mut clip = group.clone();
    if let NodeKind::Group { children, clip } = &mut clip.kind {
        children.push(std::sync::Arc::new(square()));
        *clip = true;
    }
    assert_eq!(own(&clip), [(3, vec![true]), (1, vec![false])]);
    clip.appearance.effects.push(moved.clone());
    assert_eq!(own(&clip), [(3, vec![true]), (1, vec![false])], "the clip group moves");
    // Two letters that overlap stay two shapes for the stroke, also when the clip group or its type moves.
    let tight = CharStyle { size: 100.0, stroke: Paint::None, tracking: -600.0, ..style(0.0) };
    let letters = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::ZERO, "HH", tight).unwrap();
    let mut clip = grouped(letters, vec![stroke.clone()], vec![]);
    if let NodeKind::Group { children, clip } = &mut clip.kind {
        children.push(std::sync::Arc::new(square()));
        *clip = true;
    }
    assert_eq!(own(&clip), [(2, vec![false])]);
    let mut moved_group = clip.clone();
    moved_group.appearance.effects.push(moved.clone());
    assert_eq!(own(&moved_group), [(2, vec![false])], "the clip group moves");
    let children = clip.children_mut().unwrap();
    std::sync::Arc::make_mut(&mut children[0]).appearance.effects.push(moved);
    assert_eq!(own(&clip), [(2, vec![false])], "the type moves");

    let mut live = group;
    let copies = vectorcraft_doc::RepeatSpec::grid(live.children().unwrap().clone(), 10.0, 10.0);
    *live.children_mut().unwrap() = vec![std::sync::Arc::new(Node::new(NodeId(9), NodeKind::Repeat(copies)))];
    let shapes = own_paint_shapes(None, &live, draws);
    for (row, contours) in [(&fill, 3), (&stroke, 1)] {
        let mut counts: Vec<usize> = shapes.of(row).iter().map(|(path, _)| path.subpaths.len()).collect();
        counts.dedup();
        assert_eq!(counts, [contours], "each copy");
    }
}

/// The own stroke of a moved group goes around its members with their own effects when the limit on visited
/// members leaves just enough room to draw these effects once.
#[test]
fn the_own_stroke_of_a_moved_group_takes_no_member_visits() {
    use std::sync::Arc;

    let moved = |x: f64| Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": x}), visible: true };
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let mut group = grouped(unstroked_letter(), vec![stroke], vec![moved(20.0)]);
    let mut beside = Node::path(NodeId(9), shapes::rectangle(BOX), Appearance::basic(Paint::solid(red()), Paint::None, 0.0));
    beside.appearance.effects.push(moved(300.0));
    group.children_mut().unwrap().push(Arc::new(beside));
    // The members and the own stroke as they are drawn with room for `visits` members.
    let drawn = |visits: u64| -> (Vec<Arc<Node>>, Vec<Arc<Node>>) {
        let art = crate::group::with_members_left(visits, || evaluate_container(None, &group)).unwrap();
        art.children().unwrap().iter().cloned().partition(|c| c.id != group.id)
    };
    let (members, own) = drawn(100);
    assert!(!members.is_empty() && !own.is_empty());
    let least = (0..100).find(|&visits| drawn(visits).0 == members).unwrap();
    assert!(least > 0, "the square beside the type is visited");
    assert_eq!(drawn(least).1, own);
}

/// The shapes for the own stroke of a group with an own fill take nothing more from what distorted
/// Repeaters may generate: a Repeater in the group fits in the room that it takes for the fill alone.
#[test]
fn a_repeater_counts_once_for_the_own_fill_and_stroke_of_its_group() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec, live, repeater::BoundaryDistortion};

    let boundary = Node::path(NodeId(10), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
    let mut spec = RepeatSpec::repeater(vec![std::sync::Arc::new(square())], std::sync::Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20.0}), visible: true };
    grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![moved] }));
    let repeater = std::sync::Arc::new(Node::new(NodeId(9), NodeKind::Repeat(spec)));
    // Whether the Repeater fits in `room`, and what it takes from it.
    let taken = |items: Vec<AppearanceItem>, room: usize| {
        let mut group = Node::group(NodeId(8), vec![repeater.clone()]);
        group.appearance.items = items;
        let mut left = room;
        let shapes = live::with_distorted_repeater_work(&mut left, |_| false, false, || own_paint_shapes(None, &group, draws));
        (shapes.is_some(), room - left)
    };
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let (fits, alone) = taken(vec![fill.clone()], live::MAX_GENERATED);
    assert!(fits && alone > 0, "{fits} {alone}");
    assert_eq!(taken(vec![fill, stroke], alone), (true, alone));
}

/// In a moved group with an own stroke, the fills of crossed type and of the group keep all four
/// font contours.
#[test]
fn the_fills_of_crossed_type_in_a_moved_stroked_group_keep_the_font_contours() {
    let plain = CharStyle { size: 100.0, stroke: Paint::None, ..style(0.0) };
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, plain).unwrap();
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20.0}), visible: true };
    let art = evaluate_container(None, &grouped(t, vec![fill, stroke], vec![moved])).unwrap();
    let fills: Painted = painted_leaves(&art).into_iter().filter(|(_, rows)| rows.as_slice() == [true]).collect();
    assert_eq!(fills, [(4, vec![true]), (4, vec![true])]);
}

/// In a moved group with a fill or stroke of its own, type with a stroke has its fill on the contours of
/// the font and its stroke on the outside of the letters. The own fill paints one shape for the type, with
/// all four contours, also where its letters have two fonts, or a stretch gives its stroke a path of its
/// own. The own stroke goes along the outside.
#[test]
fn a_moved_group_with_own_paint_keeps_the_painted_contours_of_stroked_type() {
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let (own_fill, own_stroke) = ((4, vec![true]), (2, vec![false]));
    let moved = || vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20.0}), visible: true }];
    let crossed =
        |two_fonts: bool| vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, two_fonts, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let rows = [
        (vec![fill.clone()], vec![own_fill.clone()]),
        (vec![stroke.clone()], vec![own_stroke.clone()]),
        (vec![fill.clone(), stroke], vec![own_fill.clone(), own_stroke]),
    ];
    for (items, painted) in rows {
        let art = evaluate_container(None, &grouped(crossed(false), items, moved())).unwrap();
        assert_eq!(painted_leaves(&art), [vec![(4, vec![true]), (2, vec![false])], painted].concat());
    }
    let mut stretched = crossed(false);
    stretched.xf = Affine::scale_non_uniform(1.2, 1.0);
    for text in [crossed(true), stretched] {
        let art = evaluate_container(None, &grouped(text, vec![fill.clone()], moved())).unwrap();
        let own: Painted = art.children().unwrap().iter().filter(|c| c.id == NodeId(8)).flat_map(|c| painted_leaves(c)).collect();
        assert_eq!(own, std::slice::from_ref(&own_fill));
    }
}

/// The id and the box of each path and compound path in `art`, at any depth of its groups.
fn leaf_boxes(art: &Node) -> Vec<(NodeId, Rect)> {
    match reshape::leaf_geometry(art) {
        Some((path, _)) => path.bounds().map(|bounds| (art.id, bounds)).into_iter().collect(),
        None => art.children().into_iter().flatten().flat_map(|c| leaf_boxes(c)).collect(),
    }
}

/// Transform effects around stretched type measure it with its stroke, which is a path of its own there.
/// The own fill of a moved group stays on the letters that a group in it scales about a corner of its box.
#[test]
fn the_own_fill_of_a_moved_group_follows_type_that_a_group_in_it_scales() {
    let effect = |params: serde_json::Value| vec![Effect { id: "distort.transform".into(), params, visible: true }];
    let mut t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(20.0) }).unwrap();
    t.xf = Affine::scale_non_uniform(1.2, 1.0);
    let mut scaled = grouped(t, vec![], effect(serde_json::json!({"scaleH": 50.0, "reference": 0})));
    scaled.id = NodeId(9);
    let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(scaled)]);
    group.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(red())))];
    group.appearance.effects = effect(serde_json::json!({"moveH": 20.0}));
    let art = evaluate_container(None, &group).unwrap();
    let (own, letters): (Vec<_>, Vec<_>) = leaf_boxes(&art).into_iter().partition(|(id, _)| *id == NodeId(8));
    let ([(_, own)], [(_, letters), _]) = (&own[..], &letters[..]) else { panic!("the own fill, and the letters and their stroke") };
    let apart = (own.x0 - letters.x0).abs().max((own.x1 - letters.x1).abs());
    assert!(apart < 1e-6, "{own:?} and {letters:?}");
}

/// The own fill and stroke of a group go along the letters of type with a painted frame or an inline graphic
/// alone, in place and when a Transform effect moves the group.
#[test]
fn the_own_paint_of_a_moved_group_leaves_out_the_frame_and_the_graphics_of_type() {
    use vectorcraft_doc::{Document, InlineArt, Symbol, TextKind, TextRun};

    let mut doc = Document::new(400.0, 400.0);
    let dot = Node::path(doc.alloc_id(), shapes::rectangle(BOX), Appearance::default_art());
    doc.symbols.push(Symbol { name: "Dot".into(), art: std::sync::Arc::new(dot), dynamic: false });
    let crossed = || vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let mut framed = crossed();
    framed.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0)) };
    framed.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(red()), Paint::None, 0.0)));
    let mut with_graphic = crossed();
    with_graphic.runs.push(TextRun::inline(InlineArt::new("Dot"), CharStyle::default()));

    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let effect = |params: serde_json::Value| vec![Effect { id: "distort.transform".into(), params, visible: true }];
    let moved = effect(serde_json::json!({"moveH": 20.0}));
    for (what, text) in [("a frame", &framed), ("a graphic", &with_graphic)] {
        for effects in [vec![], moved.clone()] {
            let art = evaluate_container(Some(&doc), &grouped(text.clone(), vec![fill.clone(), stroke.clone()], effects)).unwrap();
            let own: Painted = art.children().unwrap().iter().filter(|c| c.id == NodeId(8)).flat_map(|c| painted_leaves(c)).collect();
            assert_eq!(own, [(4, vec![true]), (2, vec![false])], "{what}");
        }
        // An effect of the type keeps its letters on one path, whose stroke goes around the outside.
        let mut group = grouped(text.clone(), vec![fill.clone(), stroke.clone()], moved.clone());
        let roughen = Effect { id: "distort.roughen".into(), params: serde_json::json!({"size": 1}), visible: true };
        let roughened = std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]);
        roughened.appearance.effects.push(roughen);
        let art = evaluate_container(Some(&doc), &group).unwrap();
        let own: Painted = art.children().unwrap().iter().filter(|c| c.id == NodeId(8)).flat_map(|c| painted_leaves(c)).collect();
        assert_eq!(own, [(2, vec![true]), (2, vec![false])], "{what} beside roughened letters");
    }

    // A group between them that scales about a corner of its box measures the type with its frame.
    let mut scaled = grouped(framed, vec![], effect(serde_json::json!({"scaleH": 50.0, "reference": 0})));
    scaled.id = NodeId(9);
    let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(scaled)]);
    group.appearance.items = vec![fill];
    group.appearance.effects = moved;
    let art = evaluate_container(Some(&doc), &group).unwrap();
    let (own, text): (Vec<_>, Vec<_>) = leaf_boxes(&art).into_iter().partition(|(id, _)| *id == NodeId(8));
    let ([(_, own)], [_, (_, letters), _]) = (&own[..], &text[..]) else { panic!("the own fill, and the frame, the letters and their stroke") };
    let apart = (own.x0 - letters.x0).abs().max((own.x1 - letters.x1).abs());
    assert!(apart < 1e-6, "{own:?} and {letters:?}");
}

/// Stroked type in a group with a fill, a stroke or both of its own has its fill on the contours of the font
/// and its stroke on the outside of the letters when a Transform effect moves a group around that one, and
/// the own fill and stroke keep these shapes too. Under Scale Strokes & Effects, and in art taken
/// for its shapes, the group keeps its own fill live.
#[test]
fn a_painted_group_in_a_moved_group_keeps_the_painted_contours_of_stroked_type() {
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(red()), 2.0));
    let moved = |params: serde_json::Value| vec![Effect { id: "distort.transform".into(), params, visible: true }];
    let step = serde_json::json!({"moveH": 20.0});
    let around = |inner: Node, params: serde_json::Value| {
        let between = Node::group(NodeId(9), vec![std::sync::Arc::new(inner)]);
        let mut outer = Node::group(NodeId(10), vec![std::sync::Arc::new(between)]);
        outer.appearance.effects = moved(params);
        evaluate_container(None, &outer).unwrap()
    };
    let text = || vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let (fills, strokes) = ((4, vec![true]), (2, vec![false]));
    for (items, own) in [
        (vec![fill.clone()], vec![fills.clone()]),
        (vec![stroke.clone()], vec![strokes.clone()]),
        (vec![fill.clone(), stroke], vec![fills.clone(), strokes.clone()]),
    ] {
        for effects in [vec![], moved(step.clone())] {
            let art = around(grouped(text(), items.clone(), effects), step.clone());
            assert_eq!(painted_leaves(&art), [vec![fills.clone(), strokes.clone()], own.clone()].concat());
        }
    }
    // The number of own fills and strokes left on the inner group.
    let kept = |params: serde_json::Value| {
        let mut kept = vec![];
        around(grouped(text(), vec![fill.clone()], vec![]), params).walk(&mut |n| {
            if n.id == NodeId(8) {
                kept.push(n.appearance.items.len());
            }
        });
        kept
    };
    assert_eq!(kept(serde_json::json!({"scaleH": 200.0, "strokes": true})), [1]);
    let _shapes = reshape::PathShapes::enter();
    assert_eq!(kept(step), [1], "art taken for its shapes");
}

/// Each copy that a Transform effect makes of a group holds the type of a painted group in it, with its fill
/// on the contours of the font and its stroke on the outside, and then the own fill. So does each copy that
/// carries a raster effect, and each copy of a group in a moved group.
#[test]
fn copies_of_a_painted_group_keep_the_painted_contours_of_stroked_type() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let copies = || effect("distort.transform", serde_json::json!({"moveH": 300.0, "copies": 1}));
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 2}));
    let moved = effect("distort.transform", serde_json::json!({"moveH": 20.0}));
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    for (what, on_outer, on_between) in
        [("copies", vec![copies()], vec![]), ("copies with a shadow", vec![shadow, copies()], vec![]), ("moved copies", vec![moved], vec![copies()])]
    {
        let text = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
        let mut between = Node::group(NodeId(9), vec![std::sync::Arc::new(grouped(text, vec![fill.clone()], vec![]))]);
        between.appearance.effects = on_between;
        let mut outer = Node::group(NodeId(10), vec![std::sync::Arc::new(between)]);
        outer.appearance.effects = on_outer;
        let copy = [(4, vec![true]), (2, vec![false]), (4, vec![true])];
        assert_eq!(painted_leaves(&evaluate_container(None, &outer).unwrap()), [copy.clone(), copy].concat(), "{what}");
    }
}

/// A painted group keeps its own fill live in the copies of a group that has a fill of its own, and in copies
/// that Scale Strokes & Effects scales.
#[test]
fn copies_with_own_paint_or_scaled_strokes_keep_the_paint_of_a_group_in_them() {
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    // The different numbers of own fills and strokes that the objects with the id of the inner group have.
    let kept = |own: Vec<AppearanceItem>, params: serde_json::Value| {
        let text = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
        let between = Node::group(NodeId(9), vec![std::sync::Arc::new(grouped(text, vec![fill.clone()], vec![]))]);
        let mut outer = Node::group(NodeId(10), vec![std::sync::Arc::new(between)]);
        outer.appearance.items = own;
        outer.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
        let mut kept = std::collections::BTreeSet::new();
        evaluate_container(None, &outer).unwrap().walk(&mut |n| {
            if n.id == NodeId(8) {
                kept.insert(n.appearance.items.len());
            }
        });
        kept.into_iter().collect::<Vec<_>>()
    };
    // A group that is drawn first has no own fill left, and what the fill paints is a path with one.
    assert_eq!(kept(vec![], serde_json::json!({"moveH": 300.0, "copies": 1})), [0, 1], "plain copies");
    assert_eq!(kept(vec![fill.clone()], serde_json::json!({"moveH": 300.0, "copies": 1})), [1], "an own fill around them");
    assert_eq!(kept(vec![], serde_json::json!({"moveH": 300.0, "copies": 1, "strokes": true})), [1], "Scale Strokes & Effects");
}

/// The own fills and strokes of a group leave out the frame and the graphics of plain type and of type with
/// an effect that reshapes its letters or its own fill. They take those of type with an effect that makes
/// pieces of its own.
#[test]
fn own_paint_takes_the_letters_alone_of_type_without_pieces_of_its_own() {
    use crate::type_paths::LettersAlone;

    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let none = || serde_json::json!({});
    let on_type = |effects: Vec<Effect>| {
        let text = vectorcraft_doc::TextObject::point(kurbo::Point::ZERO, "H", style(4.0));
        let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(text)));
        n.appearance.effects = effects;
        n
    };
    let mut on_fill = on_type(vec![]);
    let mut fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    fill.effects_mut().push(effect("distort.roughen", serde_json::json!({"size": 1})));
    on_fill.appearance.items = vec![fill];
    // The last two columns: in the outlines for the own paint alone, and in those that are drawn.
    for (what, n, for_paint, drawn) in [
        ("plain", on_type(vec![]), true, false),
        ("Roughen", on_type(vec![effect("distort.roughen", serde_json::json!({"size": 1}))]), true, true),
        ("Roughen on an own fill", on_fill, true, false),
        ("a 3D effect", on_type(vec![effect(EXTRUDE, none())]), false, false),
        ("Revolve", on_type(vec![effect(REVOLVE, none())]), false, false),
        ("Vector Bevel", on_type(vec![effect(vector_bevel::VECTOR_BEVEL, none())]), false, false),
        ("a plug-in", on_type(vec![effect("plugin.test.effects.absent", none())]), false, false),
        ("an effect on the drawn art", on_type(vec![effect("path.outlineStroke", serde_json::json!({"onArt": true}))]), false, false),
    ] {
        let group = Node::group(NodeId(8), vec![std::sync::Arc::new(n.clone())]);
        let letters = LettersAlone::enter(&group);
        assert_eq!(LettersAlone::takes(&n), drawn, "{what}, drawn");
        {
            let _filled = TypeOnOnePath::filled();
            assert_eq!(LettersAlone::takes(&n), for_paint, "{what}, for the own paint");
        }
        drop(letters);
    }
}

/// The groups that keep their own fill where the type around them is about to be outlined: one that is a
/// clipping path, one with an effect on the fill, and one whose own Transform effect makes copies.
#[test]
fn a_clipping_group_and_ones_with_an_effect_on_the_fill_or_copies_keep_their_own_paint() {
    let text = || vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let plain = AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let mut roughened = plain.clone();
    roughened.effects_mut().push(Effect { id: "distort.roughen".into(), params: serde_json::json!({"size": 1}), visible: true });
    let copies = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 300.0, "copies": 1}), visible: true };
    for (what, item, effects, clips, kept) in [
        ("two plain groups", &plain, vec![], false, [0, 0]),
        ("the first one clips", &plain, vec![], true, [1, 0]),
        ("an effect on the fill of the first one", &roughened, vec![], false, [1, 0]),
        ("copies of the first one", &plain, vec![copies], false, [1, 0]),
    ] {
        let mut first = grouped(text(), vec![item.clone()], effects);
        first.set_clipping_path(clips);
        let mut second = grouped(text(), vec![plain.clone()], vec![]);
        second.id = NodeId(9);
        let mut around = Node::group(NodeId(10), vec![std::sync::Arc::new(first), std::sync::Arc::new(second)]);
        around.set_clips(clips);
        assert!(group::paint_groups_of_type(None, &mut around), "{what}: no limit refuses the art");
        let items: Vec<usize> = around.children().unwrap().iter().map(|c| c.appearance.items.len()).collect();
        assert_eq!(items, kept, "{what}");
    }
}

/// The type in a group that a Transform effect only moves keeps the contours of the font on a path for
/// its fill. An effect that reshapes the group takes the fill and the stroke from one path.
#[test]
fn a_moved_group_keeps_the_painted_contours_of_its_type() {
    let evaluated = |id: &str, params: serde_json::Value| {
        let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
        let effect = Effect { id: id.into(), params, visible: true };
        painted_leaves(&evaluate_container(None, &grouped(t, vec![], vec![effect])).unwrap())
    };
    assert_eq!(evaluated("distort.transform", serde_json::json!({"moveH": 20.0})), [(4, vec![true]), (2, vec![false])]);
    let rows: Vec<Vec<bool>> = evaluated("path.offsetPath", serde_json::json!({"offset": 2.0})).into_iter().map(|(_, rows)| rows).collect();
    assert_eq!(rows, [vec![true, false]]);
}

/// The type in an inline graphic keeps the contours of the font where the outlines of the type around
/// it only paint, and is one path where they are shapes.
#[test]
fn inline_type_uses_the_purpose_of_the_host_outlines() {
    use std::sync::Arc;
    use vectorcraft_doc::{Document, InlineArt, Symbol, TextObject, TextRun};

    let mut doc = Document::new(200.0, 200.0);
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, false, CharStyle { size: 100.0, ..style(4.0) }).unwrap();
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.symbols.push(Symbol { name: "Type".into(), art: Arc::new(text), dynamic: false });
    let host_type = |symbol: &str| {
        let mut t = TextObject::point(kurbo::Point::ZERO, "", CharStyle::default());
        t.runs = vec![TextRun::inline(InlineArt::new(symbol), CharStyle::default())];
        t
    };
    let nested = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(host_type("Type"))));
    doc.symbols.push(Symbol { name: "Nested".into(), art: Arc::new(nested), dynamic: false });
    for symbol in ["Type", "Nested"] {
        let host = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(host_type(symbol))));
        let split = [(4, vec![true]), (2, vec![false])];
        assert_eq!(painted_paths(&outline_text_with_graphics(&doc, &host).unwrap()), split, "{symbol}");
        assert_eq!(painted_paths(&outline_art(Some(&doc), &host, None).unwrap()), split, "{symbol}");
        let _shapes = TypeOnOnePath::enter();
        assert_eq!(painted_paths(&outline_art(Some(&doc), &host, None).unwrap()), [(2, vec![true, false])], "{symbol}");
    }
}

/// A fill needs a path of its own only beside a letter that a stroke draws as its outside, and
/// only where the boxes of letters that run against each other, or of one with parts that do, meet.
#[test]
fn letters_fill_alike_unless_opposite_ones_meet() {
    let bars = |rects: &[Rect]| -> kurbo::BezPath { rects.iter().flat_map(|r| r.to_path(0.1)).collect() };
    let letter = bars(&[Rect::new(0.0, 0.0, 10.0, 40.0), Rect::new(5.0, 10.0, 30.0, 20.0)]);
    let bar = |x: f64| bars(&[Rect::new(x, 0.0, x + 4.0, 40.0)]);
    let ring = |x: f64| {
        let mut ring = bars(&[Rect::new(x, 0.0, x + 20.0, 40.0)]);
        ring.extend(bars(&[Rect::new(x + 5.0, 5.0, x + 15.0, 35.0)]).reverse_subpaths());
        ring
    };
    let mut parts = bar(20.0);
    parts.extend(bars(&[Rect::new(20.0, 50.0, 23.0, 60.0)]).reverse_subpaths());
    // A bracket open to the left, with a part in its opening that runs against it.
    let corners = [(8.0, 0.0), (30.0, 0.0), (30.0, 40.0), (8.0, 40.0), (8.0, 35.0), (25.0, 35.0), (25.0, 5.0), (8.0, 5.0)];
    let mut bracket = kurbo::BezPath::new();
    bracket.move_to(corners[0]);
    corners[1..].iter().for_each(|&corner| bracket.line_to(corner));
    bracket.close_path();
    assert!(bracket.area() > 0.0);
    let mut notched = bracket.clone();
    notched.extend(bars(&[Rect::new(9.0, 12.0, 20.0, 18.0)]).reverse_subpaths());
    let mut twice = ring(6.0);
    twice.extend(bars(&[Rect::new(12.0, 6.0, 20.0, 34.0)]).reverse_subpaths());
    // Two lobes that wind both ways and cancel out.
    let mut crossed = bar(6.0);
    crossed.extend(kurbo::BezPath::from_svg("M6 5 L14 15 L14 5 L6 15 Z").unwrap());
    let unequal = kurbo::BezPath::from_svg("M6 5 L14 15 L14 5 L6 19 Z").unwrap();
    assert!(unequal.area() > 0.0);
    let curved = kurbo::BezPath::from_svg("M6 0 Q14 20 6 40 L2 40 L2 0 L6 0 L6 0 Z").unwrap();
    let alike = |outlines: [&kurbo::BezPath; 2], stroked: bool| {
        let mut paths = TypePaths::default();
        outlines.iter().for_each(|outline| paths.push(outline, stroked));
        paths.fills_alike()
    };
    assert!(alike([&letter, &bar(6.0)], true), "one way");
    assert!(alike([&letter, &curved], true), "a simple curve with duplicate closing points");
    assert!(alike([&letter, &ring(6.0)], true), "a counter");
    assert!(alike([&letter, &bar(40.0).reverse_subpaths()], true), "apart");
    assert!(alike([&bar(0.0), &bar(2.0).reverse_subpaths()], true), "neither has an outside");
    assert!(alike([&letter, &bar(6.0).reverse_subpaths()], false), "no stroke");
    assert!(!alike([&letter, &bar(6.0).reverse_subpaths()], true), "opposite");
    assert!(!alike([&letter.reverse_subpaths(), &bar(6.0)], true), "opposite, the letter backward");
    assert!(!alike([&letter, &parts], true), "a part runs against the rest");
    assert!(alike([&letter, &bracket], true), "a bracket");
    assert!(!alike([&letter, &notched], true), "a part in the opening of a bracket");
    assert!(!alike([&letter, &twice], true), "counters that overlap");
    assert!(!alike([&letter, &crossed], true), "lobes that cancel out");
    assert!(!alike([&letter, &unequal], true), "lobes of unequal area");
    // The top side of a square of 1000 units with a loop 0.15 units high that runs against it.
    let square = |top: &str| kurbo::BezPath::from_svg(&format!("M6 0 L1006 0 L1006 1000 {top} L6 1000 Z")).unwrap();
    assert!(alike([&letter, &square("L500 1000")], true), "a plain square");
    assert!(!alike([&letter, &square("L500 1000 C499.8 1000.2 500.2 1000.2 500 1000")], true), "a small loop");

    // On paths of their own, letters fill what they fill on one path, unless opposite ones meet.
    let alone = |outlines: [&kurbo::BezPath; 2]| {
        let mut paths = TypePaths::default();
        outlines.iter().for_each(|outline| paths.push(outline, false));
        paths.letters_fill_alone()
    };
    assert!(alone([&letter, &bar(6.0)]), "one way");
    assert!(alone([&letter, &bar(40.0).reverse_subpaths()]), "apart");
    assert!(!alone([&bar(0.0), &bar(2.0).reverse_subpaths()]), "opposite");
}

/// A stroke follows the outside of a letter where two contours that run one way overlap, wherever they
/// lie among the others.
#[test]
fn contours_overlap_as_their_boxes_do() {
    let mut seed = 1_u32;
    let mut below = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from((seed >> 16) % n)
    };
    let mut met = 0;
    for case in 0..200 {
        let boxes: Vec<Rect> = (0..4)
            .map(|_| {
                let (x, y) = (below(60), below(60));
                Rect::new(x, y, x + 5.0 + below(15), y + 5.0 + below(15))
            })
            .collect();
        let overlap = boxes.iter().enumerate().any(|(i, a)| boxes[i + 1..].iter().any(|b| a.intersect(*b).area() > 0.0));
        let glyph: kurbo::BezPath = boxes.iter().flat_map(|b| b.to_path(0.1)).collect();
        assert_eq!(stroke_boundary(&glyph).is_some(), overlap, "case {case}: {boxes:?}");
        met += usize::from(overlap);
    }
    assert!((1..200).contains(&met), "{met} cases overlap");
    // The part in the opening of a frame runs against it.
    let mut frame: kurbo::BezPath = Rect::new(0.0, 0.0, 40.0, 40.0).to_path(0.1);
    frame.extend(Rect::new(10.0, 10.0, 30.0, 30.0).to_path(0.1).reverse_subpaths());
    assert!(stroke_boundary(&frame).is_none());
}

/// A stroke at 0% opacity shows nothing, so the fill beside it keeps the contours of the fonts. An
/// Outline Stroke effect on the type, around it or on its fill takes the outside of the letters for the
/// top stroke, also at 0% opacity or hidden beside the separated fill.
#[test]
fn a_stroke_that_shows_nothing_counts_only_for_outline_stroke() {
    let plain = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::ZERO, true, plain).unwrap();
    let mut n = Node::new(NodeId(7), NodeKind::Text(Box::new(t)));
    let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
    let stroke = |opacity| AppearanceItem::Stroke(StrokeLayer { opacity, ..StrokeLayer::new(Paint::solid(red()), 4.0) });
    let fill = || AppearanceItem::Fill(FillLayer::new(Paint::solid(red())));
    let own = |n: &Node| painted(outline_text_to_paint(n).unwrap().children().unwrap()).pop().unwrap();
    let (fonts, outside) = ((4, vec![true, false]), (2, vec![true, false]));

    for (opacity, id, want) in [(1.0, "path.offsetPath", &outside), (0.0, "path.offsetPath", &fonts), (0.0, "path.outlineStroke", &outside)] {
        n.appearance.items = vec![fill(), stroke(opacity)];
        n.appearance.effects = vec![effect(id)];
        assert_eq!(&own(&n), want, "{id} on the type, the stroke at {opacity}");
        n.appearance.effects.clear();
        let mut group = Node::group(NodeId(8), vec![std::sync::Arc::new(n.clone())]);
        group.appearance.effects = vec![effect(id)];
        let _later = raster::LaterGroups::enter(&group);
        assert_eq!(&own(&n), want, "{id} around the type, the stroke at {opacity}");
    }

    n.appearance.items = vec![fill(), stroke(1.0)];
    n.appearance.items[0].effects_mut().push(effect("path.outlineStroke"));
    let fills = n.only_fills();
    assert!(fills.appearance.stroke().is_some_and(|stroke| !stroke.visible), "the separated fill keeps the stroke hidden");
    assert_eq!(own(&fills), outside, "the fill alone");

    // The effect of a fill that shows nothing does not count.
    let mut clear = FillLayer { opacity: 0.0, ..FillLayer::new(Paint::solid(red())) };
    clear.effects.push(effect("path.outlineStroke"));
    n.appearance.items = vec![fill(), AppearanceItem::Fill(clear), stroke(0.0)];
    assert_eq!(own(&n), (4, vec![true, true, false]), "a clear fill");

    // A fill below the characters is on a path of its own, apart from a stroke above them.
    n.appearance.items = vec![fill(), fill(), stroke(1.0)];
    n.appearance.contents_index = Some(1);
    n.appearance.effects = vec![effect("path.offsetPath")];
    let art = outline_text_to_paint(&n).unwrap();
    let rows = painted(art.children().unwrap());
    assert_eq!([rows.first(), rows.last()], [Some(&(4, vec![true])), Some(&outside)]);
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
