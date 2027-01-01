//! The parts of graphics where the faces they lie on meet: past a corner of the side, across its
//! bevels, beside its outline, and where a face is cut because it passes through another one.

use craft_geom::kurbo::{ParamCurve, ParamCurveNearest};
use craft_geom::shapes;
use serde_json::json;
use vectorcraft_doc::color::{Color, Gradient};
use vectorcraft_three_d::SurfaceCell;

use super::super::tests::{drawn_parts, facet_contains, side_face};
use super::super::{EXTRUDE, INFLATE, cut_through, graphic_frame, solid_art_in};
use super::tests_side::{document, is_red, object};
use super::*;

/// [`document`] with symbol "Ring", a red 40 × 10 plate with a 20 × 6 hole in its middle, symbol
/// "Layers", a red 10 × 10 square under a half clear blue one, and symbol "Blend", a 10 × 10 square
/// with a gradient from left to right.
fn symbols() -> Document {
    let filled = |svg: &str, paint: Paint, opacity: f32| {
        let mut n = Node::path(NodeId(0), PathData::from_bezpath(&BezPath::from_svg(svg).unwrap()), Appearance::default());
        let mut fill = FillLayer::new(paint);
        fill.opacity = opacity;
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        n
    };
    let (red, blue) = (Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let ring = filled("M0 0H40V10H0Z M10 2V8H30V2Z", red.clone(), 1.0);
    let square = "M0 0H10V10H0Z";
    let layers = vec![Arc::new(filled(square, red, 1.0)), Arc::new(filled(square, blue, 0.5))];
    let mut across = GradientPaint::new(Gradient::default());
    across.pin(Rect::new(0.0, 0.0, 10.0, 10.0));
    let blend = filled(square, Paint::Gradient(Box::new(across)), 1.0);
    let mut d = document();
    for (name, art) in [("Ring", ring), ("Layers", Node::group(NodeId(0), layers)), ("Blend", blend)] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    d
}

/// One fill or stroke of drawn art.
struct Layer {
    path: BezPath,
    bounds: Rect,
    rule: FillRule,
    /// Half the width of a stroke. `None` for a fill.
    half: Option<f64>,
    red: bool,
}

impl Layer {
    fn covers(&self, p: Point) -> bool {
        self.bounds.contains(p)
            && match self.half {
                Some(half) => self.path.segments().any(|s| s.nearest(p, 1e-9).distance_sq < half * half),
                None if self.rule == FillRule::EvenOdd => self.path.winding(p) % 2 != 0,
                None => self.path.winding(p) != 0,
            }
    }
}

/// The fills and strokes of `art`, the one drawn last first.
fn layers(art: &Node) -> Vec<Layer> {
    let mut out = vec![];
    art.walk(&mut |n| {
        let NodeKind::Path { path, rule, .. } = &n.kind else { return };
        let path = path.to_bezpath();
        for item in &n.appearance.items {
            let (half, paint) = match item {
                AppearanceItem::Fill(f) => (None, &f.paint),
                AppearanceItem::Stroke(s) => (Some(s.width / 2.0), &s.paint),
            };
            let reach = half.unwrap_or(0.0);
            let bounds = path.bounding_box().inflate(reach, reach);
            out.push(Layer { path: path.clone(), bounds, rule: *rule, half, red: is_red(paint) });
        }
    });
    out.reverse();
    out
}

/// Is the top one of `layers` at `p` red?
fn shows_red(layers: &[Layer], p: Point) -> bool {
    layers.iter().find(|l| l.covers(p)).is_some_and(|l| l.red)
}

/// Where the offset `x`, `y` on the side of `n` lies on the page.
fn on_side(d: &Document, n: &Node, (x, y): (f64, f64)) -> Point {
    let g = MappedGraphic::from_value(&json!({"symbol": "Mark", "face": "side", "x": x, "y": y})).unwrap();
    graphic_frame(Some(d), n, None).unwrap().handle(&g).unwrap().0
}

/// The points of a grid of `steps` over `area` of the page where the side of `n` does not show its
/// graphics as `covers` says for the offset there. Left out are the points within `margin` of where
/// that changes, and those within `border` of the end of the side as the viewer sees it.
fn misplaced(
    (d, n): (&Document, &Node),
    (area, steps): (Rect, (u32, u32)),
    (margin, border): (f64, f64),
    covers: &dyn Fn(f64, f64) -> bool,
) -> Vec<Point> {
    let frame = graphic_frame(Some(d), n, None).unwrap();
    let layers = layers(&solid_art_in(Some(d), n).unwrap());
    let at = |p: Point| frame.offset_at(PlanarFace::Side, p).map(|(x, y)| covers(x, y));
    let around = |p: Point, by: f64| [(by, 0.0), (-by, 0.0), (0.0, by), (0.0, -by)].map(|(x, y)| at(p + Vec2::new(x, y)));
    let step = |k: u32, of: u32| (f64::from(k) + 0.5) / f64::from(of);
    let mut looked = [0usize; 2];
    let mut wrong = vec![];
    for (i, j) in (0..steps.0).flat_map(|i| (0..steps.1).map(move |j| (i, j))) {
        let p = Point::new(area.x0 + area.width() * step(i, steps.0), area.y0 + area.height() * step(j, steps.1));
        let Some(want) = at(p) else { continue };
        if around(p, border).contains(&None) || around(p, margin).iter().any(|near| *near != Some(want)) {
            continue;
        }
        looked[usize::from(want)] += 1;
        if shows_red(&layers, p) != want {
            wrong.push(p);
        }
    }
    assert!(looked.iter().all(|n| *n > 10), "points without and with art: {looked:?}");
    wrong
}

/// A graphic that ends just past a corner ends at its place on the next wall, here seen at a tenth of
/// its width, and both walls show it up to there.
#[test]
fn a_graphic_ends_at_its_place_just_past_a_corner_of_the_side() {
    let d = document();
    for (turn, side) in [(6.0, -1.0), (-6.0, 1.0)] {
        // The corner is 50 from the middle. The art ends 0.5, 0.85, 2 and 20 past it.
        for (center, half) in [(45.5, 5.0), (45.85, 5.0), (47.0, 5.0), (50.0, 20.0)] {
            let center = side * center;
            let n = object(json!({"rotationY": turn, "graphics": [{"symbol": "Mark", "face": "side", "x": center, "scale": 20.0 * half}]}));
            let area = Rect::from_center_size(on_side(&d, &n, (side * 50.0, 0.0)), (5.0, 12.0));
            let covers = |x: f64, y: f64| (x - center).abs() < half && y.abs() < half;
            let wrong = misplaced((&d, &n), (area, (200, 12)), (0.01, 0.01), &covers);
            assert!(wrong.is_empty(), "turned {turn}, art about {center}: {} points, first {:?}", wrong.len(), wrong.first());
        }
    }
}

/// A hole that starts just past a corner stays open, and the art around it goes on.
#[test]
fn a_hole_just_past_a_corner_of_the_side_stays_open() {
    let d = symbols();
    for (turn, side) in [(6.0, -1.0), (-6.0, 1.0)] {
        for past in [0.5, 0.85, 2.0] {
            let center = side * (60.0 + past);
            let n = object(json!({"rotationY": turn, "graphics": [{"symbol": "Ring", "face": "side", "x": center}]}));
            let area = Rect::from_center_size(on_side(&d, &n, (side * 50.0, 0.0)), (8.0, 12.0));
            let covers = |x: f64, y: f64| {
                let (x, y) = ((x - center).abs(), y.abs());
                x < 20.0 && y < 5.0 && !(x < 10.0 && y < 3.0)
            };
            let wrong = misplaced((&d, &n), (area, (200, 24)), (0.01, 0.01), &covers);
            assert!(wrong.is_empty(), "turned {turn}, a hole {past} past the corner: {} points, first {:?}", wrong.len(), wrong.first());
        }
    }
}

/// Two walls meet on the page where the one between them is seen edge-on. A graphic that ends on that one
/// ends at the edge, and one that goes on past it is in its place on both of the others.
#[test]
fn a_graphic_that_ends_on_a_wall_seen_edge_on_ends_at_the_edge() {
    let d = document();
    // Two steps, seen from above. The wall between them is 50 long and lies at x = 50.
    let steps = |center: f64, half: f64| {
        let mut n = object(json!({"graphics": [{"symbol": "Mark", "face": "side", "x": center, "scale": 20.0 * half}]}));
        if let NodeKind::Path { path, .. } = &mut n.kind {
            *path = PathData::from_bezpath(&BezPath::from_svg("M0 0H50V50H100V100H0Z").unwrap());
        }
        n
    };
    let frame = graphic_frame(Some(&d), &steps(0.0, 1.0), None).unwrap();
    let [left, right] = [49.0, 51.0].map(|x| frame.offset_at(PlanarFace::Side, Point::new(x, 50.0)).unwrap().0);
    assert!(((right - left).abs() - 52.0).abs() < 1e-6, "{left} and {right}");
    for ((from, way), past) in [(left, right - left), (right, left - right)].into_iter().flat_map(|from| [20.0, 50.5, 51.5].map(|past| (from, past)))
    {
        // The art comes from one of the steps and ends `past` the edge.
        let (half, center) = (35.0, from + way.signum() * (1.0 + past - 35.0));
        let n = steps(center, half);
        let area = Rect::from_center_size((50.0, 50.0), (4.0, 12.0));
        let wrong = misplaced((&d, &n), (area, (200, 4)), (0.01, 0.01), &|x, _| (x - center).abs() < half);
        assert!(wrong.is_empty(), "from {from} to {past} past the edge: {} points, first {:?}", wrong.len(), wrong.first());
    }
}

/// On a beveled side that narrows toward the back, each face has a scale and a slant of its own.
/// Around the corner where two walls and their bevels meet, a graphic goes on in its place.
#[test]
fn a_graphic_keeps_its_place_across_the_faces_of_a_beveled_side() {
    let d = symbols();
    for (x, y, size) in [(-62.0, -20.0, 1.0), (-38.0, -17.0, 1.5), (-51.0, -12.0, 2.0), (-50.0, 0.0, 3.0)] {
        let ring = json!({"symbol": "Ring", "face": "side", "x": x, "y": y, "scale": 100.0 * size});
        let view = json!({"rotationX": -50.0, "rotationY": 35.0, "bevel": "classic", "bevelWidth": 8.0, "bevelHeight": 6.0, "taper": 60.0});
        let mut params = view;
        params["graphics"] = json!([ring]);
        let n = object(params);
        let area = Rect::from_center_size(on_side(&d, &n, (-50.0, -16.0)), (26.0, 26.0));
        let covers = |u: f64, v: f64| {
            let (u, v) = ((u - x).abs() / size, (v - y).abs() / size);
            u < 20.0 && v < 5.0 && !(u < 10.0 && v < 3.0)
        };
        // The strokes of the front and of the faces turned away cover the last 0.375 of the side.
        let wrong = misplaced((&d, &n), (area, (90, 90)), (0.06, 0.45), &covers);
        assert!(wrong.is_empty(), "a ring at {x}, {y}: {} points, first {:?}", wrong.len(), wrong.first());
    }
}

/// Near the outline of a round side each face is seen narrower than the one before it. A graphic that
/// ends there ends at its place.
#[test]
fn a_graphic_ends_at_its_place_near_the_outline_of_a_round_side() {
    let d = document();
    for (end, side) in [64.0, 65.7, 67.4, 69.1, 70.8].into_iter().flat_map(|end| [(end, -1.0), (end, 1.0)]) {
        let center = side * (end - 20.0);
        let mut n = object(json!({"graphics": [{"symbol": "Mark", "face": "side", "x": center, "scale": 400.0}]}));
        if let NodeKind::Path { path, .. } = &mut n.kind {
            *path = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        }
        let area = Rect::from_center_size(on_side(&d, &n, (side * end, 0.0)), (3.0, 12.0));
        let wrong = misplaced((&d, &n), (area, (90, 8)), (0.08, 0.08), &|x, _| (x - center).abs() < 20.0);
        assert!(wrong.is_empty(), "art to {}: {} points, first {:?}", side * end, wrong.len(), wrong.first());
    }
}

/// A shaded solid of revolution is drawn in triangles, and the seam strokes of those at its outline
/// reach past it. A graphic covers them there beside its end as it does far from it.
#[test]
fn a_graphic_covers_the_seams_past_the_outline_of_a_shaded_solid_beside_its_end() {
    let d = document();
    // Ten bands of faces, one over the other.
    let side: String = (0..=10).map(|k| format!("L50 {}", 20 * k)).collect();
    let profile = PathData::from_bezpath(&BezPath::from_svg(&format!("M0 0{side}L0 200")).unwrap());
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    // All around the solid, and 40 high where it turns away from the viewer on either side.
    for (scale, x, sides) in [(4000.0, 0.0, [-1.0, 1.0]), (400.0, -78.5, [-1.0; 2]), (400.0, 78.5, [1.0; 2])] {
        let mut n = Node::path(NodeId(7), profile.clone(), Appearance::basic(gray.clone(), Paint::None, 0.0));
        let view = json!({
            "rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "segments": 90, "ambient": 100,
            "graphics": [{"symbol": "Mark", "x": x, "scale": scale}]
        });
        n.appearance.effects.push(crate::new_effect(crate::revolve::REVOLVE, &view).unwrap());
        let layers = layers(&crate::revolve_art_in(Some(&d), &n).unwrap());
        for (side, past) in sides.into_iter().flat_map(|side| [-0.2, 0.05, 0.2].map(|past| (side, past))) {
            let shows = |y: f64| shows_red(&layers, Point::new(side * (50.0 + past), y));
            let bare: Vec<u32> = (81..120).filter(|y| !shows(f64::from(*y))).collect();
            assert!(bare.is_empty(), "art {scale} at {x}: bare {past} past the outline at {bare:?}");
            assert_eq!([79.0, 121.0].map(shows), [scale > 400.0; 2], "art {scale} at {x}: {past} past the outline");
        }
    }
}

/// The parts of a graphic across the walls and bands of a rounded bevel stay close to their faces.
#[test]
fn a_graphic_on_a_rounded_bevel_stays_within_the_lap_of_its_face() {
    let mut d = symbols();
    let blend = Arc::make_mut(&mut d.symbols.iter_mut().find(|s| s.name == "Blend").unwrap().art);
    if let NodeKind::Path { path, .. } = &mut blend.kind {
        *path = shapes::rectangle(Rect::new(0.0, 0.0, 4000.0, 500.0));
    }
    let params = json!({
        "rotationX": -50.0, "rotationY": 35.0, "rotationZ": 0.0, "depth": 100.0, "shade": false,
        "bevel": "rounded", "bevelWidth": 55.0, "bevelHeight": 15.0,
        "graphics": [{"symbol": "Blend", "face": "side"}]
    });
    let mut n = object(params.clone());
    if let NodeKind::Path { path, .. } = &mut n.kind {
        *path = shapes::ellipse(Rect::new(0.0, 0.0, 960.0, 640.0));
    }
    let faces: Vec<_> = drawn_parts(&n, EXTRUDE, &params).into_iter().map(|(face, ..)| face).collect();
    let graphics = mapped_graphics(&params);
    let shade = |_: &Facet, c: Color| Paint::solid(c);
    let parts = surface_parts(&mut SymbolArt::new(Some(&d)), n.id, (&graphics, PlanarFace::Side), &faces, &shade, &mut 0).unwrap();
    assert_eq!(parts.len(), faces.len());
    let (edges, _) = surface_edges(&faces, false);
    let (mut curved_neighbors, mut patched_past) = (0, 0);
    for (k, (face, parts)) in faces.iter().zip(&parts).enumerate() {
        let Some(cell) = drawn_cell(face) else {
            assert_eq!(parts.len(), 0, "face {k}");
            continue;
        };
        assert!(!parts.is_empty(), "no art on face {k}");
        let curved = face.curved();
        let highlighted = crate::lighting::shows_highlight(face.highlight());
        let own = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: curved.as_deref(), highlighted };
        let reach = edges.reach(own, face.seam());
        let curved_edge = !reach[0].curves.is_empty();
        curved_neighbors += usize::from(curved_edge);
        let patched = parts.len() > triangles(cell).iter().flatten().count();
        let lap = lap::Laps::of(face.seam(), highlighted, &reach)[0].own;
        let outline = face.path().to_bezpath();
        assert!(outline.segments().count() >= 3, "face {k}");
        let mut farthest = 0.0f64;
        for part in parts {
            let path = part.path_data().unwrap().to_bezpath();
            assert!(path.segments().count() >= 3, "part of face {k}");
            for p in path.segments().flat_map(|seg| (0..=8).map(move |i| seg.eval(f64::from(i) / 8.0))) {
                if outline.winding(p) == 0 {
                    let far = outline.segments().map(|seg| seg.nearest(p, 1e-8).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
                    farthest = farthest.max(far);
                }
            }
        }
        assert!(farthest <= lap * std::f64::consts::SQRT_2 + SURFACE_TOLERANCE, "face {k} reaches {farthest} with lap {lap}");
        if curved_edge && patched {
            if cell.page.len() == 3 {
                assert!(farthest <= lap + SURFACE_TOLERANCE, "patch at curved face {k} reaches {farthest} with lap {lap}");
            }
            patched_past += usize::from(farthest > SURFACE_TOLERANCE);
        }
    }
    assert!(curved_neighbors > 1, "{curved_neighbors} faces with shared curves");
    assert!(patched_past > 0, "{patched_past} patches reaching past faces with shared curves");
}

/// A face over `page`, laid out over `uv`, in the plane with `normal` and `offset`.
fn laid_out(page: Rect, uv: Rect, normal: [f64; 3], offset: f64) -> Facet {
    let corners = |r: Rect| [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from).to_vec();
    Facet { surface: Some(SurfaceCell { surface: 0, page: corners(page), uv: corners(uv), outward: true }), ..side_face(page, normal, offset) }
}

/// Facing the viewer.
const FLAT: [f64; 3] = [0.0, 0.0, 1.0];

/// The outlines of the red parts of `graphics` on each of `faces`.
fn parts_on(faces: &[Facet], graphics: &Value) -> Vec<Vec<BezPath>> {
    let d = symbols();
    let graphics = mapped_graphics(&json!({"graphics": graphics}));
    let shade = |_: &Facet, c: Color| Paint::solid(c);
    let parts = surface_parts(&mut SymbolArt::new(Some(&d)), NodeId(0), (&graphics, PlanarFace::Side), faces, &shade, &mut 0).unwrap();
    let red = |n: &Node| n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if is_red(&f.paint)));
    parts.iter().map(|on| on.iter().filter(|n| red(n)).filter_map(|n| n.path_data().map(PathData::to_bezpath)).collect()).collect()
}

fn covered(parts: &[BezPath], x: f64, y: f64) -> bool {
    parts.iter().any(|p| p.winding(Point::new(x, y)) != 0)
}

/// A face, and to its right one that is seen at a tenth of its width.
fn beside_a_narrow_one() -> [Facet; 2] {
    [
        laid_out(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0), FLAT, 0.0),
        laid_out(Rect::new(10.0, 0.0, 12.0, 10.0), Rect::new(10.0, 0.0, 30.0, 10.0), FLAT, 0.0),
    ]
}

/// A gradient in the strip past an edge is placed as on the face there. Only the parts on the
/// faces count against their allowance.
#[test]
fn a_gradient_past_an_edge_is_placed_as_on_the_next_face() {
    let d = symbols();
    // From -15 to 25, which is at 11.5 on the page.
    let graphics = mapped_graphics(&json!({"graphics": [{"symbol": "Blend", "face": "side", "x": 5.0, "y": 5.0, "scale": 400.0}]}));
    let mut faces = beside_a_narrow_one();
    // Each face is a triangle with one edge along the seam.
    for (face, corners) in faces.iter_mut().zip([[0, 1, 2], [0, 2, 3]]) {
        let cell = face.surface.as_mut().unwrap();
        let pick = |points: &[Point]| corners.map(|k| points[k]).to_vec();
        cell.page = pick(&cell.page);
        cell.uv = pick(&cell.uv);
        face.contours = vec![cell.page.clone()];
    }
    let shade = |_: &Facet, c: Color| Paint::solid(c);
    let draw =
        |copies: &mut usize| surface_parts(&mut SymbolArt::new(Some(&d)), NodeId(0), (&graphics, PlanarFace::Side), &faces, &shade, copies).unwrap();
    let mut copies = 0;
    let parts = draw(&mut copies);
    assert_eq!(parts.len(), 2);
    let mut bytes = 0;
    let mut strips = [0, 0];
    for (k, on) in parts.iter().enumerate() {
        for n in on {
            let (bounds, paint) = (n.path_data().unwrap().bounds().unwrap(), &n.appearance.fill().unwrap().paint);
            let Paint::Gradient(g) = paint else { panic!("a gradient, not {paint:?}") };
            // The parts over the other face are all on the other side of the edge.
            let over = if k == 0 { bounds.x0 > 10.0 - 1e-6 } else { bounds.x1 < 10.0 + 1e-6 };
            strips[k] += usize::from(over);
            if !over {
                bytes += crate::revolve::paint_bytes(paint);
            }
            let want = if (k == 0) == over { 11.5 } else { 25.0 };
            let end = g.geom.unwrap().end.x;
            assert!((end - want).abs() < 1e-6, "face {k}, over the other one: {over}, the gradient ends at {end}");
        }
    }
    assert!(strips[0] > 0 && strips[1] > 0, "{strips:?}");
    let bytes_per_face = crate::revolve::paint_bytes(&parts[0][0].appearance.fill().unwrap().paint);
    assert_eq!(bytes, 2 * bytes_per_face);
    assert_eq!(copies, bytes);
    let full = crate::revolve::MAX_PAINT_COPIES;
    let mut tight = full - bytes;
    let limited = draw(&mut tight);
    assert_eq!(tight, full);
    assert_eq!(limited.len(), parts.len());
    for (on, expected) in limited.iter().zip(&parts) {
        assert_eq!(on.len(), expected.len());
        for (part, expected) in on.iter().zip(expected) {
            assert_eq!(part.path_data(), expected.path_data());
            assert_eq!(part.appearance.fill().unwrap().paint, expected.appearance.fill().unwrap().paint);
        }
    }
}

/// With room for one more tint, the first surface of an object takes it, and a second surface with the
/// same art is drawn without one.
#[test]
fn surfaces_of_one_object_share_the_tint_allowance() {
    let d = symbols();
    let graphics = mapped_graphics(&json!({"graphics": [{"symbol": "Blend", "face": "side", "x": 5.0, "y": 5.0, "scale": 400.0}]}));
    let faces = beside_a_narrow_one();
    let mut symbols = SymbolArt::new(Some(&d));
    let pieces = symbols.pieces("Blend").unwrap().unwrap();
    let bytes = crate::revolve::paint_bytes(&pieces[0].paint);
    symbols.tint_bytes = lap::MAX_PATCH_PAINTS - bytes;
    let draw = |symbols: &mut SymbolArt<'_>| {
        surface_parts(symbols, NodeId(0), (&graphics, PlanarFace::Side), &faces, &|_, c| Paint::solid(c), &mut 0).unwrap()
    };
    let first = draw(&mut symbols);
    assert_eq!(symbols.tint_bytes, lap::MAX_PATCH_PAINTS);
    let second = draw(&mut symbols);
    assert_eq!(symbols.tint_bytes, lap::MAX_PATCH_PAINTS);
    assert_eq!(first.iter().map(Vec::len).sum::<usize>(), 5);
    assert_eq!(second.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
}

/// Each piece looked at to find out whether a face needs a patch counts against the limits of the
/// patches, and nothing is looked at past them.
#[test]
fn the_search_for_art_that_needs_a_patch_is_limited() {
    let d = symbols();
    let faces = beside_a_narrow_one();
    let graphics = mapped_graphics(&json!({"graphics": [{"symbol": "Mark", "face": "side", "x": 5.0, "y": 5.0, "scale": 200.0}]}));
    let listed = |opacity: f32| {
        let mut pieces = unrolled(&mut SymbolArt::new(Some(&d)), &graphics, PlanarFace::Side).unwrap();
        pieces.iter_mut().for_each(|piece| piece.opacity = opacity);
        Listed::new(pieces).unwrap()
    };
    let (edges, ids) = surface_edges(&faces, true);
    let cell = drawn_cell(&faces[0]).unwrap();
    let face = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: None, highlighted: false };
    let reach = edges.reach(face, 0.75);
    let strips = edges.strips(ids[0].unwrap(), lap::Laps::of(0.75, false, &reach)[0]).unwrap();
    let mut work = lap::PatchWork::default();
    assert!(listed(1.0).take_patch(&strips, &mut work), "opaque art with an end in the strip");
    let mut work = lap::PatchWork::default();
    assert!(!listed(0.5).take_patch(&strips, &mut work), "clear art");
    assert_ne!(work, lap::PatchWork::default(), "the piece looked at is not counted");
    while work.cut(1 << 20).is_some() {}
    assert!(work.spent());
    assert!(!listed(1.0).take_patch(&strips, &mut work), "nothing left to look with");
}

/// Opaque art under clear art reaches past its face only as far as the seam stroke of the face, and
/// ends at its place there too.
#[test]
fn a_part_under_clear_art_ends_at_its_place_past_the_edge() {
    let faces = beside_a_narrow_one();
    for (symbol, end, at) in [("Layers", 12.0, 10.2), ("Layers", 25.0, 10.375), ("Mark", 12.0, 10.2), ("Mark", 25.0, 10.875)] {
        let parts = parts_on(&faces, &json!([{"symbol": symbol, "face": "side", "x": end - 20.0, "y": 5.0, "scale": 400.0}]));
        let [first, _] = parts.as_slice() else { panic!("a list for each face") };
        assert!(covered(first, 9.9, 5.0), "{symbol} to {end}");
        assert_eq!([at - 0.01, at + 0.01].map(|x| covered(first, x, 5.0)), [true, false], "{symbol} to {end}");
    }
}

/// Beside faces much thinner than the lap, which show the art at a tenth of the scale of the first face,
/// the part on that face ends at its place on the thin ones, however many follow.
#[test]
fn a_part_beside_many_thin_faces_ends_at_its_place() {
    let thin = |k: u32| {
        let (x, u) = (10.0 + 0.004 * f64::from(k), 10.0 + 0.04 * f64::from(k));
        laid_out(Rect::new(x, 0.0, x + 0.004, 10.0), Rect::new(u, 0.0, u + 0.04, 10.0), FLAT, 0.0)
    };
    let first = laid_out(Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0), FLAT, 0.0);
    // The art ends 0.005 past the edge at the scale of the thin faces. Eight of them are 0.032 wide, and
    // the part reaches no farther past the edge than that.
    let graphics = json!([{"symbol": "Mark", "face": "side", "x": -9.95, "y": 5.0, "scale": 400.0}]);
    for (count, off) in [(8, 0.03), (40, 1e-9), (400, 1e-9)] {
        let faces: Vec<Facet> = std::iter::once(first.clone()).chain((0..count).map(thin)).collect();
        let parts = parts_on(&faces, &graphics);
        assert!(covered(&parts[0], 9.9, 5.0), "{count} thin faces");
        let end = parts[0].iter().map(|path| path.bounding_box().x1).fold(f64::NEG_INFINITY, f64::max);
        assert!((end - 10.005).abs() < off, "{count} thin faces: {end}");
    }
}

/// The red parts on a face from `top` to `bottom`, which a wall from 0 to 10 cuts along x = 8, and on
/// the face above it: on its nearer piece, right of the cut, on its farther one, and above both.
fn parts_around_a_wall(top: f64, bottom: f64) -> [Vec<BezPath>; 3] {
    let r = std::f64::consts::FRAC_1_SQRT_2;
    let wall = side_face(Rect::new(0.0, 0.0, 10.0, 10.0), FLAT, 0.0);
    // z = x - 8.
    let slanted = |y0: f64, y1: f64| laid_out(Rect::new(5.0, y0, 15.0, y1), Rect::new(0.0, y0, 10.0, y1), [-r, 0.0, r], -8.0 * r);
    let mut faces = vec![slanted(top, bottom)];
    cut_through(std::slice::from_ref(&wall), &mut faces, &mut 10, &mut 0);
    faces.push(slanted(top - 10.0, top));
    let parts = parts_on(&faces, &json!([{"symbol": "Mark", "face": "side", "x": 5.0, "scale": 800.0}]));
    parts.try_into().expect("two pieces and the face above them")
}

/// Past the edges of the wall that a face was cut at, its two pieces lie side by side. The parts on
/// each of them, and on the face above both, cover the strip that a seam stroke takes from the faces
/// beside it. Beside the wall, which is drawn between the two pieces, their parts end at the cut.
#[test]
fn the_parts_on_the_pieces_of_a_cut_face_overlap_past_the_wall() {
    let [near, far, above] = parts_around_a_wall(-5.0, 15.0);
    // The seam stroke covers 0.375 of a strip, and the art 0.5 more.
    for (name, piece, way) in [("nearer", near, -1.0), ("farther", far, 1.0)] {
        // Each piece is drawn in two parts. The line between them meets the cut at y = 1.
        for y in (1..50).map(|k| f64::from(k) * 0.1).flat_map(|d| [-d, 10.0 + d]) {
            assert!(covered(&piece, 8.0 + way * 0.85, y), "the {name} piece 0.85 past the cut at y = {y}");
        }
        for (past, y, want) in [
            (0.85, -2.5, true),
            (0.9, -2.5, false),
            (0.85, -0.02, true),
            (0.02, 0.02, false),
            (0.02, 5.0, false),
            (-0.02, 5.0, true),
            (0.02, 9.98, false),
            (0.85, 10.02, true),
            (0.85, 12.5, true),
            (0.9, 12.5, false),
            (-1.0, -5.85, true),
            (-1.0, -5.9, false),
            (0.5, -5.5, true),
        ] {
            assert_eq!(covered(&piece, 8.0 + way * past, y), want, "the {name} piece {past} past the cut at y = {y}");
        }
    }
    for (x, y, want) in [(6.0, -4.15, true), (7.99, -4.15, true), (8.01, -4.15, true), (12.0, -4.15, true), (7.99, -4.1, false), (12.0, -4.1, false)]
    {
        assert_eq!(covered(&above, x, y), want, "the face above at {x}, {y}");
    }
}

/// A wall that ends where the face cut at it does leaves no part of the cut with a piece on each side.
/// The part on a piece goes on over the next face, around the end of the wall, but not from there to
/// the other piece, which is behind the wall.
#[test]
fn the_parts_on_the_pieces_of_a_cut_face_do_not_go_around_the_end_of_the_wall() {
    let [near, far, above] = parts_around_a_wall(0.0, 10.0);
    for (name, piece, way) in [("nearer", near, -1.0), ("farther", far, 1.0)] {
        for (past, y, want) in
            [(-0.02, 5.0, true), (0.02, 5.0, false), (0.5, 0.3, false), (0.02, 0.02, false), (-1.0, -0.85, true), (0.5, -0.5, true)]
        {
            assert_eq!(covered(&piece, 8.0 + way * past, y), want, "the {name} piece {past} past the cut at y = {y}");
        }
    }
    for (x, y, want) in [(6.0, 0.85, true), (7.9, 0.5, true), (8.1, 0.5, true), (12.0, 0.85, true), (12.0, 0.9, false)] {
        assert_eq!(covered(&above, x, y), want, "the face above at {x}, {y}");
    }
}

/// The faces of an inflated stroke pass through those of its fill and are cut there. A graphic over all
/// of the front covers the strips on both sides of each cut where the two pieces of a face show.
#[test]
fn a_graphic_covers_the_cuts_of_faces_that_pass_through_each_other() {
    let d = document();
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let mut n = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gray.clone(), gray, 30.0));
    let params = json!({
        "depth": 20, "volume": 60, "rotationX": 25, "rotationY": -20, "rotationZ": 0, "shade": false,
        "graphics": [{"symbol": "Mark", "scale": 1600.0}]
    });
    let faces = drawn_parts(&n, INFLATE, &params);
    n.appearance.effects.push(crate::new_effect(INFLATE, &params).unwrap());
    let layers = layers(&solid_art_in(Some(&d), &n).unwrap());
    let top = |p: Point| faces.iter().rposition(|(f, ..)| facet_contains(f, p));
    let cut = |k: Option<usize>| k.and_then(|k| faces.get(k)).is_some_and(|(f, ..)| !f.cuts.is_empty());
    // The parts of each cut past the two ends of the wall.
    let cuts = faces.iter().flat_map(|(f, ..)| &f.cuts);
    let past = cuts.flat_map(|cut| [[cut.line[0], cut.wall[0]], [cut.wall[1], cut.line[1]]]).filter(|[a, b]| a.distance(*b) > 1e-6);
    let (mut looked, mut bare) = (0, vec![]);
    for ([a, b], t) in past.flat_map(|past| [0.1, 0.3, 0.5, 0.7, 0.9].map(|t| (past, t))) {
        let (at, across) = (a.lerp(b, t), Vec2::new(a.y - b.y, b.x - a.x) / a.distance(b));
        let sides = [1e-4, -1e-4].map(|off| top(at + across * off));
        if !sides.into_iter().all(cut) {
            continue;
        }
        for p in [0.01, 0.05, 0.1, 0.2, 0.3].into_iter().flat_map(|off| [at + across * off, at - across * off]) {
            if sides.contains(&top(p)) {
                looked += 1;
                bare.extend(Some(p).filter(|p| !shows_red(&layers, *p)));
            }
        }
    }
    assert!(looked > 100, "{looked} points beside cuts");
    assert!(bare.is_empty(), "{} of {looked} points show the surface, first {:?}", bare.len(), bare.first());
}
