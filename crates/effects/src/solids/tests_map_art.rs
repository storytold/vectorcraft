use craft_geom::{BezPath, shapes};
use serde_json::json;
use vectorcraft_doc::color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
use vectorcraft_doc::{StrokeLayer, Symbol};

use super::super::super::tests::side_face;
use super::super::super::{
    CLASSIC_EXTRUDE, CLASSIC_ROTATE, MapSurface, map_surfaces_at, map_surfaces_at_checked, solid_art_in, validate_three_d_at_in, validate_three_d_in,
};
use super::*;
use crate::CLASSIC_REVOLVE;

#[path = "tests_map_runs.rs"]
mod runs;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const GREEN: Color = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

#[test]
fn a_collapsed_cells_window_keeps_the_lap_on_its_shared_edge() {
    let [a, b, c, d, e] = [(10.0, 10.0), (0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0)].map(Point::from);
    let cell = MapCell { surface: 0, page: vec![a, b, c, a], uv: vec![a, b, c, a] };
    let page = [c, d, e, a];
    let face = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: None, highlighted: false };
    let mut edges = lap::Edges::default();
    edges.add(face);
    edges.add(lap::Face { surface: 0, uv: &page, page: &page, outline: None, highlighted: false });
    let [alone, _] = edges.reach(face, 0.75);
    // The shared edge runs from c to the second copy of a and moves right by 0.375 + 0.5.
    for window in [[a, b, c], [c, b, a]] {
        let past = window_past(&window, &cell, &alone.past);
        let grown = lap::lapped(&window, &past).unwrap();
        let right = grown.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        assert!((right - 10.875).abs() < 1e-9, "{grown:?}");
    }
}

fn square(id: u64, r: Rect, c: Color) -> Node {
    Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

/// A document with symbol "Mark", a red 10 × 10 square, and symbol "Corner", 30 × 30: a red square
/// at its top left, a blue one to the right of it and a green one below it.
fn document() -> Document {
    let mut d = Document::new(1000.0, 1000.0);
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(square(0, Rect::new(500.0, 500.0, 510.0, 510.0), RED)) });
    let corner = Node::group(
        NodeId(0),
        vec![
            Arc::new(square(0, Rect::new(0.0, 0.0, 10.0, 10.0), RED)),
            Arc::new(square(0, Rect::new(20.0, 0.0, 30.0, 10.0), BLUE)),
            Arc::new(square(0, Rect::new(0.0, 20.0, 10.0, 30.0), GREEN)),
        ],
    );
    d.symbols.push(Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(corner) });
    d
}

/// A gray 100 × 100 square at (0, 0) with effect `id`, its parameters `params` over a view
/// straight on with No Shading.
fn object(id: &str, params: Value) -> Node {
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "surface": "none"});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), params.as_object()) {
        p.extend(extra.clone());
    }
    let mut n = square(7, Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(0.5, 0.5, 0.5));
    n.appearance.effects.push(crate::new_effect(id, &p).unwrap());
    n
}

/// The paths of `art` filled with color `c`, in drawing order.
fn filled(art: &Node, c: Color) -> Vec<PathData> {
    let mut out = vec![];
    art.walk(&mut |n| {
        let fill = n.appearance.items.iter().find_map(|i| match i {
            AppearanceItem::Fill(f) => f.paint.color(),
            AppearanceItem::Stroke(_) => None,
        });
        if fill.is_some_and(|f| f.to_rgb().iter().zip(c.to_rgb()).all(|(a, b)| (a - b).abs() < 1e-4))
            && let Some(p) = n.path_data()
        {
            out.push(p.clone());
        }
    });
    out
}

fn bounds_of(paths: &[PathData]) -> Rect {
    paths.iter().filter_map(|p| p.bounds()).reduce(|a, b| a.union(b)).unwrap()
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() < 1e-6)
}

fn surfaces(n: &Node) -> Vec<MapSurface> {
    map_surfaces_at(Some(&document()), n, None, 0).unwrap()
}

/// Which way round the "Corner" symbol reads in `art`: positive when its blue square is to the
/// right of its red one and its green one below, as the symbol is drawn, at any turn; negative
/// when it is mirrored.
fn handedness(art: &Node) -> f64 {
    let at = |c: Color| bounds_of(&filled(art, c)).center();
    (at(BLUE) - at(RED)).cross(at(GREEN) - at(RED))
}

#[test]
fn the_surfaces_are_the_caps_then_each_wall_then_each_bevel() {
    let kinds = |n: &Node| surfaces(n).iter().map(|s| s.kind).collect::<Vec<_>>();
    let (front, back) = (SurfaceKind::End(PlanarFace::Front), SurfaceKind::End(PlanarFace::Back));
    let solid = object(CLASSIC_EXTRUDE, json!({}));
    assert_eq!(kinds(&solid), [vec![front, back], vec![SurfaceKind::Wall; 4]].concat());
    // Each wall runs from corner to corner of the square and is as deep as the solid.
    for wall in surfaces(&solid).iter().skip(2) {
        assert!((wall.width - 100.0).abs() < 1e-6 && (wall.height - 50.0).abs() < 1e-6, "{wall:?}");
    }
    assert_eq!(kinds(&object(CLASSIC_EXTRUDE, json!({"cap": false}))), vec![SurfaceKind::Wall; 4]);
    let beveled = object(CLASSIC_EXTRUDE, json!({"bevel": "classic"}));
    assert_eq!(kinds(&beveled), [vec![front, back], vec![SurfaceKind::Wall; 4], vec![SurfaceKind::Bevel; 4]].concat());
    // With no depth the art is a plane, which has its front only.
    assert_eq!(kinds(&object(CLASSIC_EXTRUDE, json!({"depth": 0}))), vec![front]);
    // An outline with no corner has one wall.
    let mut round = Node::path(NodeId(7), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    round.appearance.effects.push(crate::new_effect(CLASSIC_EXTRUDE, &json!({})).unwrap());
    assert_eq!(kinds(&round), vec![front, back, SurfaceKind::Wall]);
    // Rotate (Classic) takes no maps.
    assert_eq!(map_surfaces_at(Some(&document()), &object(CLASSIC_ROTATE, json!({})), None, 0), None);
    // Seen straight on, only the front cap is turned toward the viewer.
    let seen: Vec<bool> = surfaces(&solid).iter().map(|s| s.visible).collect();
    assert_eq!(seen, [true, false, false, false, false, false]);
}

#[test]
fn a_bevel_as_deep_as_the_solid_leaves_no_walls_and_its_bevels_take_their_maps() {
    let (front, back) = (SurfaceKind::End(PlanarFace::Front), SurfaceKind::End(PlanarFace::Back));
    let solid = |maps: Value| object(CLASSIC_EXTRUDE, json!({"depth": 10, "bevel": "classic", "bevelHeight": 10, "mapArt": maps}));
    let kinds: Vec<SurfaceKind> = surfaces(&solid(json!([]))).iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [vec![front, back], vec![SurfaceKind::Bevel; 4]].concat());
    // Seen straight on, the front bevels draw the art mapped onto them.
    let bevels: Vec<Value> = (3..=6).map(|k| json!({"surface": k, "symbol": "Mark"})).collect();
    let art = solid_art_in(Some(&document()), &solid(json!(bevels))).unwrap();
    assert!(!filled(&art, RED).is_empty());
}

#[test]
fn a_map_on_the_front_cap_draws_the_symbol_at_its_offset_scales_and_turn() {
    let d = document();
    let map = |m: Value| solid_art_in(Some(&d), &object(CLASSIC_EXTRUDE, json!({"mapArt": [m]}))).unwrap();
    // Without a map nothing red is drawn.
    assert!(filled(&solid_art_in(Some(&d), &object(CLASSIC_EXTRUDE, json!({}))).unwrap(), RED).is_empty());
    // The art's center is at the center of the cap, its size the symbol's own.
    let centered = filled(&map(json!({"surface": 1, "symbol": "Mark"})), RED);
    assert!(close(bounds_of(&centered), Rect::new(45.0, 45.0, 55.0, 55.0)), "{:?}", bounds_of(&centered));
    // An offset moves it, and each scale sizes one side.
    let moved = filled(&map(json!({"surface": 1, "symbol": "Mark", "x": 10, "y": -5, "scaleX": 200, "scaleY": 300})), RED);
    assert!(close(bounds_of(&moved), Rect::new(50.0, 30.0, 70.0, 60.0)), "{:?}", bounds_of(&moved));
    // A quarter turn swaps the sides.
    let turned = filled(&map(json!({"surface": 1, "symbol": "Mark", "scaleX": 200, "rotation": 90})), RED);
    assert!(close(bounds_of(&turned), Rect::new(45.0, 40.0, 55.0, 60.0)), "{:?}", bounds_of(&turned));
    // The art is clipped to the cap.
    let past = filled(&map(json!({"surface": 1, "symbol": "Mark", "x": 50})), RED);
    assert_eq!(past.len(), 1);
    let art = map(json!({"surface": 1, "symbol": "Mark", "x": 50}));
    let mut clipped = false;
    art.walk(&mut |n| clipped |= matches!(&n.kind, NodeKind::Group { clip: true, .. }));
    assert!(clipped);
}

#[test]
fn a_map_on_a_side_wall_reads_the_right_way_round_from_outside() {
    let d = document();
    let all_walls: Vec<Value> = (3..=6).map(|k| json!({"surface": k, "symbol": "Corner"})).collect();
    for turn in [-90.0, 90.0] {
        // Seen from one side, one wall faces the viewer: it alone carries its map.
        let n = object(CLASSIC_EXTRUDE, json!({"rotationY": turn, "mapArt": all_walls}));
        let art = solid_art_in(Some(&d), &n).unwrap();
        assert_eq!(filled(&art, RED).len(), 1, "one wall is seen at {turn}");
        // The wall is 100 along the outline and 50 deep: the art keeps its size at its middle.
        let whole = bounds_of(&[filled(&art, RED), filled(&art, BLUE), filled(&art, GREEN)].concat());
        assert!((whole.width() - 30.0).abs() < 1e-6 && (whole.height() - 30.0).abs() < 1e-6, "{whole:?}");
        assert!((whole.center().x - 50.0).abs() < 1e-6 && (whole.center().y - 50.0).abs() < 1e-6, "{whole:?}");
        assert!(handedness(&art) > 0.0, "the art is mirrored at {turn}");
    }
    // The walls seen from above and below read the right way round too.
    for turn in [-90.0, 90.0] {
        let n = object(CLASSIC_EXTRUDE, json!({"rotationX": turn, "mapArt": all_walls}));
        assert!(handedness(&solid_art_in(Some(&d), &n).unwrap()) > 0.0, "the art is mirrored at {turn}");
    }
}

#[test]
fn a_wall_beside_a_bevel_is_laid_out_at_its_own_length() {
    let d = document();
    // A bevel 10 wide added around the square sets each wall 10 out, so each wall is 120 long; a
    // bevel takes the length of the wall it sits above. Carved in, the walls are the square's own.
    for (inside, length) in [(false, 120.0), (true, 100.0)] {
        let solid = object(CLASSIC_EXTRUDE, json!({"bevel": "classic", "bevelHeight": 10, "bevelInside": inside}));
        for side in surfaces(&solid).iter().skip(2) {
            assert!((side.width - length).abs() < 1e-6, "inside {inside}: {side:?}");
        }
        // Seen from one side, the art on the wall that faces the viewer keeps its size.
        let walls: Vec<Value> = (3..=6).map(|k| json!({"surface": k, "symbol": "Corner"})).collect();
        let n = object(CLASSIC_EXTRUDE, json!({"bevel": "classic", "bevelHeight": 10, "bevelInside": inside, "rotationY": 90, "mapArt": walls}));
        let art = solid_art_in(Some(&d), &n).unwrap();
        let whole = bounds_of(&[filled(&art, RED), filled(&art, BLUE), filled(&art, GREEN)].concat());
        assert!((whole.width() - 30.0).abs() < 1e-6 && (whole.height() - 30.0).abs() < 1e-6, "inside {inside}: {whole:?}");
    }
}

#[test]
fn art_on_a_facet_with_a_curved_edge_is_clipped_to_that_edge() {
    let quad = vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
    // The facet's top edge follows a curve that bows into the quad, down to y = 2.
    let mut curved = BezPath::new();
    curved.move_to((0.0, 0.0));
    curved.curve_to((10.0 / 3.0, 8.0 / 3.0), (20.0 / 3.0, 8.0 / 3.0), (10.0, 0.0));
    curved.line_to((10.0, 10.0));
    curved.line_to((0.0, 10.0));
    curved.close_path();
    let facet = Facet {
        contours: vec![quad.clone()],
        depth: 0.0,
        brightness: 1.0,
        illumination: [1.0; 3],
        normal: [0.0, 0.0, 1.0],
        rgb_gradient: None,
        highlight: None,
        outline: Some(PathData::from_bezpath(&curved)),
        side: true,
        away: false,
        end: None,
        plane: None,
        surface: None,
        membrane: None,
        cell: None,
        cuts: vec![],
    };
    let cell = MapCell { surface: 0, page: quad.clone(), uv: quad.clone() };
    let whole = Rect::new(0.0, 0.0, 10.0, 10.0);
    let art = Unrolled {
        polygons: vec![quad],
        boxes: vec![whole],
        bounds: whole,
        rule: FillRule::NonZero,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    };
    let (mut budget, mut copies) = (MapBudget::default(), 0);
    let out = cell_art(NodeId(1), &[art], (&cell, &Default::default()), &facet, &|c| c, &mut budget, &mut copies).unwrap();
    let area: f64 = out.iter().filter_map(|n| n.path_data()).map(|p| craft_geom::kurbo::Shape::area(&p.to_bezpath()).abs()).sum();
    let want = craft_geom::kurbo::Shape::area(&curved).abs();
    assert!((area - want).abs() < 1e-2, "{area} drawn, {want} inside the curved edge");
}

#[test]
fn art_on_a_facet_whose_curved_edge_bows_out_covers_the_whole_facet() {
    let quad = vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
    // The facet's top edge follows a curve that bows out of the quad, up to y = -2.
    let mut curved = BezPath::new();
    curved.move_to((0.0, 0.0));
    curved.curve_to((10.0 / 3.0, -8.0 / 3.0), (20.0 / 3.0, -8.0 / 3.0), (10.0, 0.0));
    curved.line_to((10.0, 10.0));
    curved.line_to((0.0, 10.0));
    curved.close_path();
    let facet = Facet {
        contours: vec![quad.clone()],
        depth: 0.0,
        brightness: 1.0,
        illumination: [1.0; 3],
        normal: [0.0, 0.0, 1.0],
        rgb_gradient: None,
        highlight: None,
        outline: Some(PathData::from_bezpath(&curved)),
        side: true,
        away: false,
        end: None,
        plane: None,
        surface: None,
        membrane: None,
        cell: None,
        cuts: vec![],
    };
    let cell = MapCell { surface: 0, page: quad.clone(), uv: quad };
    // Art that covers the facet and more.
    let cover = vec![Point::new(-5.0, -5.0), Point::new(15.0, -5.0), Point::new(15.0, 15.0), Point::new(-5.0, 15.0)];
    let whole = Rect::new(-5.0, -5.0, 15.0, 15.0);
    let art = Unrolled {
        polygons: vec![cover],
        boxes: vec![whole],
        bounds: whole,
        rule: FillRule::NonZero,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    };
    let (mut budget, mut copies) = (MapBudget::default(), 0);
    let out = cell_art(NodeId(1), std::slice::from_ref(&art), (&cell, &Default::default()), &facet, &|c| c, &mut budget, &mut copies).unwrap();
    let area: f64 = out.iter().filter_map(|n| n.path_data()).map(|p| craft_geom::kurbo::Shape::area(&p.to_bezpath()).abs()).sum();
    let want = craft_geom::kurbo::Shape::area(&curved).abs();
    assert!((area - want).abs() < 1e-2, "{area} drawn, {want} inside the curved edge");

    // A facet that has its cell's corners and a hole leaves the art out of the hole.
    let hole = [(4.0, 4.0), (4.0, 6.0), (6.0, 6.0), (6.0, 4.0)].map(Point::from).to_vec();
    let pierced = Facet { contours: vec![cell.page.clone(), hole], outline: None, ..facet.clone() };
    let out = cell_art(NodeId(1), std::slice::from_ref(&art), (&cell, &Default::default()), &pierced, &|c| c, &mut budget, &mut copies).unwrap();
    let area: f64 = out.iter().filter_map(|n| n.path_data()).map(|p| craft_geom::kurbo::Shape::area(&p.to_bezpath()).abs()).sum();
    assert!((area - 96.0).abs() < 1e-6, "{area} drawn");

    // The projective cell maps normalized u to x = 8u / (1 + u). The outline reaches x = 5.
    let page = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 8.0)].map(Point::from);
    let uv = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(Point::from);
    let neighbor = [(-8.0, 0.0), (0.0, 0.0), (0.0, 8.0), (-8.0, 8.0)].map(Point::from);
    let outline = PathData::from_bezpath(&BezPath::from_svg("M0 0H5V3L0 8Z").unwrap());
    let face = lap::Face { surface: 0, page: &page, uv: &uv, outline: Some(&outline), highlighted: false };
    let mut edges = lap::Edges::default();
    edges.add(face);
    edges.add(lap::Face { surface: 1, page: &neighbor, uv: &neighbor, outline: None, highlighted: false });
    // Half the seam is 0.875. Growing for that lap crosses the map's horizon.
    let reaching = edges.reach(face, 1.75);
    assert_eq!(reaching[0].most(), 0.875);
    let facet = Facet { contours: vec![page.to_vec()], outline: Some(outline), ..facet };
    let cell = MapCell { surface: 0, page: page.to_vec(), uv: uv.to_vec() };
    let mut art = art;
    for opacity in [1.0, 0.5] {
        art.opacity = opacity;
        let out = cell_art(NodeId(1), std::slice::from_ref(&art), (&cell, &reaching), &facet, &|c| c, &mut MapBudget::default(), &mut 0).unwrap();
        assert_eq!(out.len(), 1);
        let right = out[0].path_data().unwrap().bounds().unwrap().x1;
        assert!((right - 5.0).abs() < 1e-6, "{opacity}: {right}");
    }
}

#[test]
fn the_bounds_tests_of_contours_away_from_a_cell_count_as_cuts() {
    let quad = vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
    let facet = Facet {
        contours: vec![quad.clone()],
        depth: 0.0,
        brightness: 1.0,
        illumination: [1.0; 3],
        normal: [0.0, 0.0, 1.0],
        rgb_gradient: None,
        highlight: None,
        outline: None,
        side: true,
        away: false,
        end: None,
        plane: None,
        surface: None,
        membrane: None,
        cell: None,
        cuts: vec![],
    };
    let cell = MapCell { surface: 0, page: quad.clone(), uv: quad };
    // Small contours on either side of the cell: the piece's bounds reach across it, but no
    // contour's own bounds do.
    let polygons: Vec<Vec<Point>> = (0..2000)
        .map(|k| {
            let x = if k % 2 == 0 { -1000.0 } else { 1000.0 };
            vec![Point::new(x, 0.0), Point::new(x + 1.0, 0.0), Point::new(x + 1.0, 1.0)]
        })
        .collect();
    let boxes: Vec<Rect> = polygons.iter().filter_map(|p| box_of(p)).collect();
    let art = Unrolled {
        polygons,
        boxes,
        bounds: Rect::new(-1000.0, 0.0, 1001.0, 1.0),
        rule: FillRule::NonZero,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    };
    let mut budget = MapBudget { cuts: MAX_SURFACE_CUTS - 10, ..MapBudget::default() };
    assert!(cell_art(NodeId(1), &[art], (&cell, &Default::default()), &facet, &|c| c, &mut budget, &mut 0).is_none());
}

#[test]
fn a_bridged_part_still_draws_when_the_sweep_budget_is_nearly_used() {
    use craft_geom::kurbo::{ParamCurve, Shape};

    let quad = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(Point::from).to_vec();
    let facet = Facet {
        contours: vec![quad.clone()],
        depth: 0.0,
        brightness: 1.0,
        illumination: [1.0; 3],
        normal: [0.0, 0.0, 1.0],
        rgb_gradient: None,
        highlight: None,
        outline: None,
        side: true,
        away: false,
        end: None,
        plane: None,
        surface: None,
        membrane: None,
        cell: None,
        cuts: vec![],
    };
    let cell = MapCell { surface: 0, page: quad.clone(), uv: quad };
    let bounds = Rect::new(-2.0, -2.0, 12.0, 12.0);
    let hole = Rect::new(-1.0, 3.0, 11.0, 7.0);
    let corners = |r: Rect| [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from).to_vec();
    let art = [Unrolled {
        polygons: vec![corners(bounds), corners(hole)],
        boxes: vec![bounds, hole],
        bounds,
        rule: FillRule::EvenOdd,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    }];
    for (start, cleared, rule) in [(MAX_SURFACE_CUTS - 1, false, FillRule::EvenOdd), (0, true, FillRule::NonZero)] {
        let mut budget = MapBudget { clear_work: start, ..MapBudget::default() };
        let before = crate::graphics_work();
        let drawn = cell_art(NodeId(1), &art, (&cell, &Default::default()), &facet, &|c| c, &mut budget, &mut 0).unwrap();
        assert_eq!(crate::graphics_work() - before, if cleared { 8 * 8 } else { 0 });
        assert_eq!(drawn.len(), 1);
        let NodeKind::Path { rule: actual, .. } = &drawn[0].kind else { panic!("expected a path") };
        assert_eq!(*actual, rule);
        let path = drawn[0].path_data().unwrap().to_bezpath();
        let bridges = path.segments().any(|s| (s.start().y.min(s.end().y) <= 3.0) && (s.start().y.max(s.end().y) >= 7.0));
        assert_eq!(bridges, !cleared, "{path:?}");
        // Both cut contours wind the same way. Clearing replaces them with two filled bands.
        let signed_area = if cleared { 60.0 } else { 140.0 };
        assert!((path.area().abs() - signed_area).abs() < 1e-6, "{path:?}");
        // Two clipped rectangles have four points each.
        assert_eq!(budget.clear_work, if cleared { 8 * 8 } else { start });
        assert_eq!(budget.cuts, 2 + 8);
    }

    let face = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: None, highlighted: false };
    let neighbor = corners(Rect::new(10.0, 0.0, 20.0, 10.0));
    let partial = PathData::from_bezpath(&Rect::new(10.0, 0.0, 20.0, 2.0).to_path(0.1));
    let mut edges = lap::Edges::default();
    edges.add(face);
    edges.add(lap::Face { surface: 0, uv: &neighbor, page: &neighbor, outline: Some(&partial), highlighted: false });
    let reaching = edges.reach(face, 0.75);
    let rim = lap::with_strips(None, &cell.page, &reaching[0]).unwrap();
    let steps = (8 + anchors(&rim)).pow(2);
    for (start, swept) in [(MAX_SURFACE_CUTS - steps + 1, false), (MAX_SURFACE_CUTS - steps, true)] {
        let mut budget = MapBudget { clear_work: start, ..MapBudget::default() };
        let before = crate::graphics_work();
        let drawn = cell_art(NodeId(1), &art, (&cell, &reaching), &facet, &|c| c, &mut budget, &mut 0).unwrap();
        // Without the cut to the shared span, the part is cut to the cell again and cleared.
        let charged = if swept { steps } else { 8 * 8 };
        assert_eq!(budget.clear_work, start + charged);
        assert_eq!(crate::graphics_work() - before, charged as u64);
        assert_eq!(budget.cuts, 2 + 8 + if swept { 0 } else { 8 });
        let path = drawn[0].path_data().unwrap().to_bezpath();
        let covers = |x: f64, y: f64| path.winding(Point::new(x, y)) != 0;
        assert_eq!(covers(10.1, 1.0), swept, "{path:?}");
        assert!(covers(9.9, 1.0) && covers(9.9, 9.0), "{path:?}");
        assert!(!covers(9.9, 5.0) && !covers(10.1, 9.0), "{path:?}");
    }
    // The points cut again count against the limit on cuts.
    let mut budget = MapBudget { cuts: MAX_SURFACE_CUTS - (2 + 8), clear_work: MAX_SURFACE_CUTS, ..MapBudget::default() };
    assert!(cell_art(NodeId(1), &art, (&cell, &reaching), &facet, &|c| c, &mut budget, &mut 0).is_none());
}

/// Opaque red art that fills the polygons with the corners `polygons` under Even-odd.
fn red(polygons: &[[(f64, f64); 4]]) -> Unrolled {
    let polygons: Vec<Vec<Point>> = polygons.iter().map(|p| p.map(Point::from).to_vec()).collect();
    let boxes: Vec<Rect> = polygons.iter().map(|p| box_of(p).unwrap()).collect();
    Unrolled {
        bounds: boxes.iter().copied().reduce(|a, b| a.union(b)).unwrap(),
        polygons,
        boxes,
        rule: FillRule::EvenOdd,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    }
}

/// Two cells of one surface beside each other on the page, 10 and 2 wide, of which the second one shows
/// 20 of the surface. With `collapsed`, one of the two triangles of the first cell has no area there.
fn cells_at_two_scales(collapsed: bool) -> [Facet; 2] {
    let mut left = side_face(Rect::new(0.0, 0.0, 10.0, 10.0), [0.0, 0.0, 1.0], 0.0);
    let mut right = side_face(Rect::new(10.0, 0.0, 12.0, 10.0), [0.0, 0.0, 1.0], 0.0);
    let mut page = left.contours[0].clone();
    let mut uv = page.clone();
    if collapsed {
        page = [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from).to_vec();
        uv = page.clone();
        uv[1].y = -2.0;
        left.contours = vec![page.clone()];
    }
    left.cell = Some(Box::new(MapCell { surface: 0, page, uv }));
    let page = right.contours[0].clone();
    let uv = page.iter().map(|p| Point::new(10.0 + 10.0 * (p.x - 10.0), p.y)).collect();
    right.cell = Some(Box::new(MapCell { surface: 0, page, uv }));
    [left, right]
}

/// The strips beside the first of `facets`, if it has any, and how far its art reaches, with its patch.
fn patched_reach(facets: &[Facet]) -> (Option<lap::Strips>, [lap::Reach; 2]) {
    let (edges, ids) = cell_edges(facets, 0..facets.len());
    let cell = facets[0].cell.as_deref().unwrap();
    let face = lap::Face { surface: 0, uv: &cell.uv, page: &cell.page, outline: facets[0].outline.as_ref(), highlighted: false };
    let (at, mut reaching) = (ids[&0], edges.reach(face, 0.75));
    let [laps, _] = lap::Laps::of(0.75, false, &reaching);
    let strips = edges.strips(at, laps);
    let patches = edges.patches(at, None, [Some(laps), None], &mut lap::PatchWork::default());
    let [patch, _] = patches.expect("the patch fits the limits");
    reaching[0].patch = patch;
    (strips, reaching)
}

/// Each piece looked at to find out whether a cell needs a patch counts against the limits of the
/// patches, and nothing is looked at past them.
#[test]
fn the_classic_patch_search_counts_pieces_it_rejects() {
    let (strips, _) = patched_reach(&cells_at_two_scales(false));
    let strips = strips.unwrap();
    let mut piece = Unrolled { opacity: 0.5, ..red(&[[(2.0, 2.0), (12.0, 2.0), (12.0, 8.0), (2.0, 8.0)]]) };
    let mut budget = MapBudget::default();
    let mut once = budget.patches.clone();
    once.cut(1).unwrap();
    assert!(!budget.takes_patch(&strips, std::slice::from_ref(&piece)));
    assert_eq!(budget.patches, once);
    piece.opacity = 1.0;
    assert!(budget.takes_patch(&strips, std::slice::from_ref(&piece)));
    while budget.patches.cut(1 << 20).is_some() {}
    let spent = budget.patches.clone();
    assert!(!budget.takes_patch(&strips, &[piece]));
    assert_eq!(budget.patches, spent);
}

/// A triangle of a cell that has no area on the page takes no part of a patch: art that ends 2 past the
/// edge of the surface ends 0.2 past it on the next cell, which shows the surface at a tenth of its size.
#[test]
fn a_classic_cell_with_one_collapsed_triangle_keeps_its_patch() {
    let facets = cells_at_two_scales(true);
    let (strips, reaching) = patched_reach(&facets);
    assert!(strips.is_some() && reaching[0].patch.is_some());
    let (art, cell) = ([red(&[[(8.0, 2.0), (12.0, 2.0), (12.0, 4.0), (8.0, 4.0)]])], facets[0].cell.as_deref().unwrap());
    let out = cell_art(NodeId(1), &art, (cell, &reaching), &facets[0], &|c| c, &mut MapBudget::default(), &mut 0).unwrap();
    assert_eq!(out.len(), 1);
    let end = out[0].path_data().unwrap().bounds().unwrap().x1;
    assert!((end - 10.2).abs() < 1e-9, "{end}");
}

#[test]
fn points_added_by_the_facet_outline_cut_count_against_the_budget() {
    let quad = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(Point::from).to_vec();
    let outline = BezPath::from_svg("M0 0H10V10H0Z").unwrap();
    let facet = Facet {
        contours: vec![quad.clone()],
        depth: 0.0,
        brightness: 1.0,
        illumination: [1.0; 3],
        normal: [0.0, 0.0, 1.0],
        rgb_gradient: None,
        highlight: None,
        outline: Some(PathData::from_bezpath(&outline)),
        side: true,
        away: false,
        end: None,
        plane: None,
        surface: None,
        membrane: None,
        cell: None,
        cuts: vec![],
    };
    let cell = MapCell { surface: 0, page: quad.clone(), uv: quad };
    let polygons: Vec<Vec<Point>> = [[(1.0, 4.0), (9.0, 4.0), (9.0, 6.0), (1.0, 6.0)], [(4.0, 1.0), (6.0, 1.0), (6.0, 9.0), (4.0, 9.0)]]
        .map(|p| p.map(Point::from).to_vec())
        .into();
    let cut_points = polygons.iter().map(Vec::len).sum::<usize>();
    let art = [Unrolled {
        boxes: polygons.iter().map(|p| box_of(p).unwrap()).collect(),
        polygons,
        bounds: Rect::new(1.0, 1.0, 9.0, 9.0),
        rule: FillRule::EvenOdd,
        paint: Paint::solid(RED),
        opacity: 1.0,
        blend: Default::default(),
        place: Affine::IDENTITY,
    }];
    let draw = |budget: &mut MapBudget| cell_art(NodeId(1), &art, (&cell, &Default::default()), &facet, &|c| c, budget, &mut 0);
    let out = draw(&mut MapBudget::default()).unwrap();
    let drawn: usize = out.iter().filter_map(|n| n.path_data()).map(anchors).sum();
    assert!(drawn > cut_points);
    let mut budget = MapBudget { points: MAX_SURFACE_POINTS - cut_points, ..MapBudget::default() };
    assert!(draw(&mut budget).is_none());
}

/// The cut of a patch to a curved outline breaks a cross of two bars where they meet, and the points that
/// this adds count against the limit of the surface.
#[test]
fn points_added_by_a_patch_count_against_the_classic_surface_budget() {
    let mut facet = side_face(Rect::new(0.0, 0.0, 10.0, 10.0), [0.0, 0.0, 1.0], 0.0);
    let page = facet.contours[0].clone();
    facet.cell = Some(Box::new(MapCell { surface: 0, uv: page.clone(), page }));
    facet.outline = Some(PathData::from_bezpath(&BezPath::from_svg("M0 0Q5 -1 10 0V10H0Z").unwrap()));
    let (_, reaching) = patched_reach(std::slice::from_ref(&facet));
    assert!(reaching[0].patch.is_some());
    let cell = facet.cell.as_deref().unwrap();
    let art = [red(&[[(1.0, 4.0), (9.0, 4.0), (9.0, 6.0), (1.0, 6.0)], [(4.0, 1.0), (6.0, 1.0), (6.0, 9.0), (4.0, 9.0)]])];
    let draw = |budget: &mut MapBudget| cell_art(NodeId(1), &art, (cell, &reaching), &facet, &|c| c, budget, &mut 0);
    let mut budget = MapBudget::default();
    let out = draw(&mut budget).unwrap();
    let drawn: usize = out.iter().filter_map(|node| node.path_data()).map(anchors).sum();
    assert!(drawn > 8);
    assert_eq!(budget.points, drawn);
    let mut budget = MapBudget { points: MAX_SURFACE_POINTS - 8, ..MapBudget::default() };
    assert!(draw(&mut budget).is_none());
}

#[test]
fn a_map_on_the_back_cap_reads_the_right_way_round_from_behind() {
    let d = document();
    let n = object(CLASSIC_EXTRUDE, json!({"rotationY": 180, "mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 2, "symbol": "Corner"}]}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    // Only the back cap is seen, and it carries its own map's art.
    assert_eq!(filled(&art, RED).len(), 1);
    assert_eq!((filled(&art, BLUE).len(), filled(&art, GREEN).len()), (1, 1));
    assert!(handedness(&art) > 0.0);
}

#[test]
fn art_past_the_shared_limits_leaves_out_the_mapped_art_of_every_solid() {
    let mut d = document();
    // A zigzag of half the straight sides one 3D effect's mapped art may draw.
    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    for i in 1..=MAX_ELEMENTS / 2 {
        b.line_to((i as f64 * 0.00005, (i % 2) as f64));
    }
    b.close_path();
    let half = Node::path(NodeId(0), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Half".into(), art: Arc::new(half) });
    let gray = Color::rgb(0.5, 0.5, 0.5);
    // A group of two squares: the first solid's front is surface 1, the second's surface 7.
    let group = || {
        let members =
            vec![Arc::new(square(8, Rect::new(0.0, 0.0, 100.0, 100.0), gray)), Arc::new(square(9, Rect::new(200.0, 0.0, 300.0, 100.0), gray))];
        Node::group(NodeId(7), members)
    };
    let params = |maps: Value, invisible: bool| json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "mapInvisible": invisible, "mapArt": maps});
    let art = |maps: Value, invisible: bool| {
        let mut g = group();
        g.appearance.effects.push(crate::new_effect(CLASSIC_EXTRUDE, &params(maps, invisible)).unwrap());
        solid_art_in(Some(&d), &g).unwrap()
    };
    let check = |maps: Value| validate_three_d_in(Some(&d), &group(), CLASSIC_EXTRUDE, &params(maps, false));
    // One solid's art fits.
    let one = json!([{"surface": 1, "symbol": "Half"}]);
    assert_eq!(check(one.clone()), Ok(()));
    assert!(!filled(&art(one, false), RED).is_empty());
    // Both together are past the limit: commands refuse them, no solid draws its art, and with Invisible
    // Geometry every solid's faces draw.
    let both = json!([{"surface": 1, "symbol": "Half"}, {"surface": 7, "symbol": "Half"}]);
    let refused = check(both.clone()).unwrap_err();
    assert!(refused.contains("too complex for this surface"), "{refused}");
    assert!(filled(&art(both.clone(), false), RED).is_empty());
    let hidden = art(both, true);
    assert!(filled(&hidden, RED).is_empty());
    let faces = bounds_of(&filled(&hidden, gray));
    assert!(faces.x0 < 1.0 && faces.x1 > 299.0, "{faces:?}");
}

#[test]
fn a_wall_under_a_perspective_maps_its_art_whole() {
    let d = document();
    let all_walls: Vec<Value> = (3..=6).map(|k| json!({"surface": k, "symbol": "Mark"})).collect();
    let n = object(CLASSIC_EXTRUDE, json!({"rotationY": -60, "perspectiveAngle": 90, "mapArt": all_walls}));
    let art = solid_art_in(Some(&d), &n).unwrap();
    // The wall is one flat face: the square maps onto it as one four-cornered area, not as two
    // pieces that meet along the face's diagonal.
    let marks = filled(&art, RED);
    assert_eq!(marks.len(), 1);
    let mark = &marks[0];
    assert_eq!((mark.subpaths.len(), mark.subpaths[0].anchors.len()), (1, 4), "{mark:?}");
    // Nearer the viewer the square's side is longer.
    let side = |i: usize| mark.subpaths[0].anchors[i].p.distance(mark.subpaths[0].anchors[(i + 1) % 4].p);
    let uneven = (side(0) - side(2)).abs().max((side(1) - side(3)).abs());
    assert!(uneven > 0.05, "{} {} {} {}", side(0), side(1), side(2), side(3));
}

#[test]
fn shade_artwork_and_invisible_geometry_change_what_is_drawn() {
    let d = document();
    let params = |extra: Value| {
        let mut p = json!({"surface": "diffuse", "rotationY": -60, "lightIntensity": 0, "ambient": 20, "mapArt": [{"surface": 1, "symbol": "Mark"}]});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        solid_art_in(Some(&d), &object(CLASSIC_EXTRUDE, p)).unwrap()
    };
    // Unshaded, the art keeps its own color on a shaded face.
    assert_eq!(filled(&params(json!({})), RED).len(), 1);
    // Shaded, it darkens toward black with its face.
    let shaded = params(json!({"mapShade": true}));
    assert!(filled(&shaded, RED).is_empty());
    let mut darkest = 1.0f32;
    shaded.walk(&mut |n| {
        for item in &n.appearance.items {
            if let AppearanceItem::Fill(f) = item
                && let Some([r, g, b]) = f.paint.color().map(|c| c.to_rgb())
                && g < 1e-4
                && b < 1e-4
                && r > 0.0
            {
                darkest = darkest.min(r);
            }
        }
    });
    assert!(darkest < 0.999, "the art is as dark as its face: {darkest}");
    // With Invisible Geometry only the art is drawn.
    let count = |art: &Node| {
        let mut paths = 0;
        art.walk(&mut |n| paths += usize::from(n.path_data().is_some() && !n.appearance.items.is_empty()));
        paths
    };
    assert!(count(&params(json!({}))) > 1);
    assert_eq!(count(&params(json!({"mapInvisible": true}))), 1);
    // A file can store the switches as numbers.
    assert_eq!(count(&params(json!({"mapInvisible": 1}))), 1);
    assert_eq!([0, 1].map(|shade| filled(&params(json!({"mapShade": shade})), RED).len()), [1, 0]);
    // Without a map Invisible Geometry leaves the solid as it is, and Wireframe draws no art.
    let plain = object(CLASSIC_EXTRUDE, json!({"mapInvisible": true}));
    assert!(count(&solid_art_in(Some(&d), &plain).unwrap()) > 0);
    assert!(filled(&params(json!({"surface": "wireframe"})), RED).is_empty());
}

#[test]
fn a_map_past_the_surfaces_draws_nothing_and_a_missing_symbol_is_left_out() {
    let d = document();
    let art = |maps: Value| solid_art_in(Some(&d), &object(CLASSIC_EXTRUDE, json!({"mapArt": maps}))).unwrap();
    assert!(filled(&art(json!([{"surface": 7, "symbol": "Mark"}])), RED).is_empty());
    assert!(filled(&art(json!([{"surface": 1, "symbol": "Gone"}])), RED).is_empty());
    // A hollow solid's first surface is its first wall, so the cap's map draws nothing there.
    let hollow = object(CLASSIC_EXTRUDE, json!({"cap": false, "mapArt": [{"surface": 1, "symbol": "Mark"}]}));
    assert!(filled(&solid_art_in(Some(&d), &hollow).unwrap(), RED).is_empty());
    assert_eq!(missing(&d, &json!({"mapArt": [{"surface": 1, "symbol": "Gone"}]})), Some("Gone".to_string()));
    assert_eq!(missing(&d, &json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]})), None);
}

/// Only an effect that draws a symbol of the document on a face the viewer sees counts, on the object,
/// on its fill or on its type path.
#[test]
fn an_object_draws_mapped_symbols_only_where_its_effect_draws_them() {
    let mut d = document();
    d.symbols.push(Symbol { dynamic: false, name: "Empty".into(), art: Arc::new(Node::group(NodeId(0), vec![])) });
    let map = |surface: usize, symbol: &str| json!([{"surface": surface, "symbol": symbol}]);
    let front = || object(CLASSIC_EXTRUDE, json!({"mapArt": map(1, "Mark")}));
    let cases = [
        (CLASSIC_EXTRUDE, json!({"mapArt": map(1, "Mark")}), true),
        (CLASSIC_EXTRUDE, json!({"mapArt": map(2, "Mark")}), false),
        (CLASSIC_EXTRUDE, json!({"mapArt": map(99, "Mark")}), false),
        (CLASSIC_EXTRUDE, json!({"mapArt": map(1, "Gone")}), false),
        (CLASSIC_EXTRUDE, json!({"mapArt": map(1, "Empty")}), false),
        (CLASSIC_EXTRUDE, json!({"mapArt": map(1, "Mark"), "surface": "wireframe"}), false),
        (CLASSIC_REVOLVE, json!({"mapArt": map(1, "Mark")}), true),
        (CLASSIC_REVOLVE, json!({"mapArt": map(99, "Mark")}), false),
        (crate::EXTRUDE, json!({"graphics": [{"symbol": "Mark"}]}), true),
        (crate::EXTRUDE, json!({"graphics": [{"symbol": "Gone"}]}), false),
        (crate::EXTRUDE, json!({"graphics": [{"symbol": "Mark"}], "render": {"mode": "wireframe"}}), false),
    ];
    for (id, params, drawn) in cases {
        let n = object(id, params);
        assert_eq!(crate::draws_mapped_symbols(&d, &n), drawn, "{id} {}", n.appearance.effects[0].params);
    }
    let blank = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default());
    d.patterns.push(vectorcraft_doc::PatternDef::new("Blank", vec![Arc::new(blank)]));
    let pattern = Paint::Pattern { pattern: "Blank".into(), xf: Affine::IDENTITY };
    let stops = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, RED) });
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
    let graphics = json!([{"symbol": "Mark"}]);
    let classic = [CLASSIC_EXTRUDE, CLASSIC_REVOLVE].map(|id| (id, json!({"mapArt": map(1, "Mark")}), false));
    let modern = [crate::EXTRUDE, crate::INFLATE, crate::ROTATE, crate::REVOLVE].into_iter().flat_map(|id| {
        [
            (id, json!({"graphics": graphics, "shade": false}), true),
            (id, json!({"graphics": graphics, "shade": true, "material": {"roughness": 0.5}}), false),
            (id, json!({"graphics": graphics, "shade": true, "lightColor": "#ff0000"}), id == crate::REVOLVE),
        ]
    });
    for (id, params, gradient_draws) in classic.into_iter().chain(modern) {
        let mut n = object(id, params);
        n.appearance.set_fill(pattern.clone());
        assert!(crate::draws_mapped_symbols(&d, &n), "{id} with a blank pattern, {}", n.appearance.effects[0].params);
        n.appearance.set_fill(gradient.clone());
        assert_eq!(crate::draws_mapped_symbols(&d, &n), gradient_draws, "{id} with a clear gradient, {}", n.appearance.effects[0].params);
    }
    for (x, drawn) in [(52.0, true), (60.0, false)] {
        let cases = [
            (CLASSIC_EXTRUDE, json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": x}]})),
            (CLASSIC_EXTRUDE, json!({"rotationY": 180, "mapArt": [{"surface": 2, "symbol": "Mark", "x": x}]})),
            (CLASSIC_REVOLVE, json!({"angle": 180, "rotationY": 180, "mapRuns": true, "mapArt": [{"surface": 4, "symbol": "Mark", "x": x}]})),
            (crate::EXTRUDE, json!({"graphics": [{"symbol": "Mark", "x": x}]})),
            (crate::EXTRUDE, json!({"rotationY": 180, "graphics": [{"symbol": "Mark", "x": x, "face": "back"}]})),
            (crate::INFLATE, json!({"volume": 0, "graphics": [{"symbol": "Mark", "x": x}]})),
            (crate::ROTATE, json!({"graphics": [{"symbol": "Mark", "x": x}]})),
        ];
        for (id, params) in cases {
            let n = object(id, params);
            assert_eq!(crate::draws_mapped_symbols(&d, &n), drawn, "{id} {}", n.appearance.effects[0].params);
            assert_eq!(crate::shown_graphic_symbols(&d, &n), ["Mark"]);
        }
    }
    // On a curved surface or a wall, a graphic or map counts wherever its offset puts it.
    let off = json!([{"symbol": "Mark", "x": 1000}]);
    let cases = [
        (CLASSIC_REVOLVE, json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": 1000}]})),
        (crate::REVOLVE, json!({"graphics": off})),
        (crate::INFLATE, json!({"volume": 50, "graphics": off})),
        (crate::EXTRUDE, json!({"rotationX": -30, "rotationY": -40, "graphics": [{"symbol": "Mark", "x": 1000, "face": "side"}]})),
    ];
    for (id, params) in cases {
        let n = object(id, params);
        assert!(crate::draws_mapped_symbols(&d, &n), "{id} {}", n.appearance.effects[0].params);
    }
    let mut hidden = front();
    hidden.appearance.effects[0].visible = false;
    assert!(!crate::draws_mapped_symbols(&d, &hidden), "a hidden effect");
    let mut clear = front();
    clear.appearance.fill_mut().unwrap().opacity = 0.0;
    assert!(!crate::draws_mapped_symbols(&d, &clear), "a clear fill");
    let mut on_fill = front();
    let effects = std::mem::take(&mut on_fill.appearance.effects);
    on_fill.appearance.fill_mut().unwrap().effects = effects.clone();
    assert!(crate::draws_mapped_symbols(&d, &on_fill), "the effect on the fill");
    let mut frame = Appearance::basic(Paint::solid(GREEN), Paint::None, 0.0);
    frame.effects = effects;
    let mut text = vectorcraft_doc::TextObject::point(Point::new(0.0, 0.0), "", vectorcraft_doc::CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)) };
    text.type_path_paint = Some(Box::new(frame));
    let mut text = Node::new(NodeId(8), NodeKind::Text(Box::new(text)));
    assert!(crate::draws_mapped_symbols(&d, &text), "the effect on the type path");
    let NodeKind::Text(t) = &mut text.kind else { panic!("type fixture") };
    t.type_path_paint.as_mut().unwrap().effects.clear();
    for (surface, drawn) in [(1, true), (2, false), (99, false)] {
        text.appearance.effects = object(CLASSIC_EXTRUDE, json!({"mapArt": map(surface, "Mark")})).appearance.effects.clone();
        assert_eq!(crate::draws_mapped_symbols(&d, &text), drawn, "the effect on the type with a painted path, surface {surface}");
    }
}

/// On a flat face, a symbol wholly inside a hole of the face draws nothing. One that reaches the painted
/// part does, whichever way the hole's outline runs.
#[test]
fn an_object_draws_no_mapped_symbol_in_a_hole_of_a_flat_face() {
    let d = document();
    let same_way = "M0 0L100 0L100 100L0 100Z M30 30L70 30L70 70L30 70Z";
    let against = "M0 0L100 0L100 100L0 100Z M30 30L30 70L70 70L70 30Z";
    let holed = [(same_way, FillRule::EvenOdd), (against, FillRule::EvenOdd), (against, FillRule::NonZero)]
        .map(|(d, rule)| (PathData::from_bezpath(&BezPath::from_svg(d).unwrap()), rule));
    // The symbol is 10 pt wide and goes to the center of the object moved by `x`.
    for (x, in_ring) in [(0.0, false), (14.0, false), (18.0, true), (35.0, true)] {
        let cases = [
            (CLASSIC_EXTRUDE, json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": x}]})),
            (CLASSIC_EXTRUDE, json!({"rotationY": 180, "mapArt": [{"surface": 2, "symbol": "Mark", "x": x}]})),
            (crate::EXTRUDE, json!({"graphics": [{"symbol": "Mark", "x": x}]})),
            (crate::INFLATE, json!({"volume": 0, "graphics": [{"symbol": "Mark", "x": x}]})),
            (crate::ROTATE, json!({"graphics": [{"symbol": "Mark", "x": x}]})),
        ];
        for (id, params) in cases {
            let mut n = object(id, params);
            assert!(crate::draws_mapped_symbols(&d, &n), "{id} without a hole, moved by {x}");
            for (path, rule) in &holed {
                set_outline(&mut n, path, *rule);
                assert_eq!(crate::draws_mapped_symbols(&d, &n), in_ring, "{id}, {rule:?}, {path:?}, moved by {x}");
            }
        }
    }
}

/// Gives path object `n` the outline `outline`, filled by `fill`.
fn set_outline(n: &mut Node, outline: &PathData, fill: FillRule) {
    let NodeKind::Path { path, rule, .. } = &mut n.kind else { panic!("a path fixture") };
    *path = outline.clone();
    *rule = fill;
}

/// Without the outline of one stroke, a graphic in a hole of the known area counts as drawn. So does one on
/// a stroke of Rotate that reaches past the frame. One past all of these does not.
#[test]
fn an_empty_stroke_outline_keeps_mapped_symbols_within_the_frame() {
    let d = document();
    let mut unknown = StrokeLayer::new(Paint::solid(GREEN), 10.0);
    // Each contour lies inside one dash gap.
    unknown.dash = Some(vectorcraft_doc::Dash { pattern: vec![10.0, 4096.0], offset: 512.0, align_corners: false });
    let wide = StrokeLayer::new(Paint::solid(GREEN), 40.0);
    let holed = PathData::from_bezpath(&BezPath::from_svg("M0 0L100 0L100 100L0 100Z M30 30L70 30L70 70L30 70Z").unwrap());
    let cases = [
        (crate::EXTRUDE, None, 0.0, true),
        (crate::EXTRUDE, None, 1000.0, false),
        (crate::ROTATE, None, 0.0, true),
        (crate::ROTATE, None, 60.0, false),
        (crate::ROTATE, Some(&wide), 60.0, true),
        (crate::ROTATE, Some(&wide), 1000.0, false),
    ];
    for (id, known, x, drawn) in cases {
        let mut n = object(id, json!({"graphics": [{"symbol": "Mark", "x": x}]}));
        set_outline(&mut n, &holed, FillRule::EvenOdd);
        assert_eq!(crate::stroke::outline_region(&holed, FillRule::EvenOdd, &unknown).subpaths.len(), 0);
        n.appearance.items.extend(known.into_iter().chain([&unknown]).cloned().map(AppearanceItem::Stroke));
        assert_eq!(crate::draws_mapped_symbols(&d, &n), drawn, "{id}, with a known stroke: {}, moved by {x}", known.is_some());
    }
}

/// A group of two squares, one above the other, one of them at 0% opacity: the symbol on that one does not
/// show. A graphic of Revolve goes on the upper square, the first of two of one height.
#[test]
fn a_member_at_zero_opacity_shows_no_mapped_symbol() {
    let d = document();
    let gray = Color::rgb(0.5, 0.5, 0.5);
    let group = |id: &str, params: Value, clear: Option<usize>| {
        let mut members = [(1, 0.0), (2, 200.0)].map(|(id, y)| square(id, Rect::new(0.0, y, 100.0, y + 100.0), gray));
        if let Some(n) = clear.and_then(|k| members.get_mut(k)) {
            n.opacity = 0.0;
        }
        let mut g = Node::group(NodeId(9), members.map(Arc::new).to_vec());
        g.appearance.effects.clone_from(&object(id, params).appearance.effects);
        g
    };
    let shown = |id: &str, params: &Value| [None, Some(0), Some(1)].map(|clear| crate::draws_mapped_symbols(&d, &group(id, params.clone(), clear)));
    // The symbol goes to the center of the upper square, then of the lower one.
    for (y, drawn) in [(-100.0, [true, false, true]), (100.0, [true, true, false])] {
        let params = json!({"volume": 0, "graphics": [{"symbol": "Mark", "y": y}]});
        for id in [crate::EXTRUDE, crate::INFLATE, crate::ROTATE] {
            assert_eq!(shown(id, &params), drawn, "{id}, moved by {y}");
        }
    }
    assert_eq!(shown(crate::REVOLVE, &json!({"graphics": [{"symbol": "Mark"}]})), [true, false, true]);
    for (id, mut params) in [(CLASSIC_EXTRUDE, json!({})), (CLASSIC_REVOLVE, json!({"mapRuns": true}))] {
        // The surfaces of the upper square come first, as many as those of the lower one.
        let listed = surfaces(&group(id, params.clone(), None));
        let half = listed.len() / 2;
        let seen = |from: usize| 1 + from + listed[from..].iter().position(|s| s.visible).unwrap();
        let (upper, lower) = (seen(0), seen(half));
        assert!(upper <= half, "{id}: {listed:?}");
        for (surface, drawn) in [(upper, [true, false, true]), (lower, [true, true, false])] {
            params["mapArt"] = json!([{"surface": surface, "symbol": "Mark"}]);
            assert_eq!(shown(id, &params), drawn, "{id}, surface {surface}");
        }
    }
}

/// Classic Extrude and flat Inflate apply each solid's mask to the graphics that reach its face.
/// Extrude and Rotate can share graphics across the fill and stroke under the last solid's mask.
#[test]
fn a_clear_gradient_hides_the_mapped_symbols_on_its_face_beside_a_visible_stroke() {
    let d = document();
    let stops = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, RED) });
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
    let stroked = |id: &str, params: Value| {
        let mut n = object(id, params);
        n.appearance.items = Appearance::basic(gradient.clone(), Paint::solid(GREEN), 10.0).items;
        n
    };
    let map = |surface: usize, x: f64| json!({"mapArt": [{"surface": surface, "symbol": "Mark", "x": x}]});
    let kinds: Vec<SurfaceKind> = surfaces(&stroked(CLASSIC_EXTRUDE, json!({}))).iter().map(|s| s.kind).collect();
    let fronts: Vec<usize> = (1..).zip(&kinds).filter(|(_, k)| **k == SurfaceKind::End(PlanarFace::Front)).map(|(at, _)| at).collect();
    let [fill, stroke] = fronts[..] else { panic!("the fronts of the fill and the stroke: {kinds:?}") };
    for (surface, x, drawn) in [(fill, 0.0, false), (fill, 48.0, false), (stroke, 0.0, false), (stroke, 48.0, true)] {
        let n = stroked(CLASSIC_EXTRUDE, map(surface, x));
        assert_eq!(crate::draws_mapped_symbols(&d, &n), drawn, "surface {surface}, moved by {x}");
        assert_eq!(crate::shown_graphic_symbols(&d, &n), ["Mark"]);
    }
    // Extrude and Rotate share graphics here when the fill and stroke have the same opacity. Inflate's
    // clear fill hides its own graphic, so only the graphic that reaches the stroke shows.
    let cases = [
        ("a stroke over the fill", 1.0, false, [true, true]),
        ("a fill over the stroke", 1.0, true, [false, false]),
        ("a stroke at another opacity", 0.5, false, [false, true]),
        ("a fill over a stroke at another opacity", 0.5, true, [false, true]),
    ];
    for id in [crate::EXTRUDE, crate::INFLATE, crate::ROTATE] {
        for (what, opacity, fill_last, shared_drawn) in cases {
            let shown = |shade: bool, x: f64| {
                let params = json!({"volume": 0, "graphics": [{"symbol": "Mark", "x": x}], "shade": shade, "material": {"roughness": 0.5}});
                let mut n = stroked(id, params);
                if let Some(s) = n.appearance.stroke_mut() {
                    s.opacity = opacity;
                }
                if fill_last {
                    n.appearance.items.reverse();
                }
                crate::draws_mapped_symbols(&d, &n)
            };
            let drawn = if id == crate::INFLATE { [false, true] } else { shared_drawn };
            assert_eq!([0.0, 48.0].map(|x| shown(true, x)), drawn, "{id}, {what}");
            assert!(shown(false, 0.0), "{id}, {what}, without shading");
        }
    }
    // The fill of a straight line has no face, so it does not hide what is on the face of the stroke.
    let params = json!({"graphics": [{"symbol": "Mark"}], "shade": true, "material": {"roughness": 0.5}});
    let mut line = stroked(crate::ROTATE, params);
    line.appearance.items.reverse();
    if let NodeKind::Path { path, .. } = &mut line.kind {
        *path = shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 40.0));
    }
    assert!(crate::draws_mapped_symbols(&d, &line));
}

#[test]
fn the_points_drawn_on_earlier_surfaces_leave_the_next_symbol_its_own_allowance() {
    let d = document();
    let art = MapArt::of(Some(&d), CLASSIC_EXTRUDE, &json!({"mapArt": [{"surface": 3, "symbol": "Mark"}]})).unwrap();
    let wall = SolidSurface { kind: SurfaceKind::Wall, width: 100.0, height: 50.0, center: None };
    // Earlier surfaces drew more points on their faces than one symbol may take cut into pieces.
    let mut budget = MapBudget { points: MAX_ELEMENTS + 1, ..MapBudget::default() };
    let pieces = art.unrolled(&art.maps[0], &wall, &mut budget).expect("the symbol is cut into pieces");
    assert_eq!(pieces.len(), 1);
}

#[test]
fn art_past_the_paint_copies_allowance_leaves_the_allowance_to_later_art() {
    let d = document();
    let mut b = BezPath::new();
    b.move_to((100.0, 0.0));
    b.line_to((100.0, 100.0));
    let path = PathData::from_bezpath(&b);
    let gray = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let n = Node::path(NodeId(7), path.clone(), Appearance::basic(Paint::None, gray.clone(), 1.0));
    let p = crate::merged_params(
        CLASSIC_REVOLVE,
        &json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "offset": 40, "mapArt": [{"surface": 1, "symbol": "Mark"}]}),
    );
    let art = MapArt::of(Some(&d), CLASSIC_REVOLVE, &p).unwrap();
    let bounds = path.bounds().unwrap();
    let options = vectorcraft_three_d::Revolve { map_surface: true, ..crate::revolve::options_of(CLASSIC_REVOLVE, &p) };
    let (width, height) = vectorcraft_three_d::revolve_surface_size(&path, bounds, options).unwrap();
    let layout = SolidLayout { first: 0, surfaces: vec![SolidSurface { kind: SurfaceKind::Side, width, height, center: None }], ends: None };
    let facets = vectorcraft_three_d::revolve_facets(&path, bounds, options).unwrap();
    // The side's art, with the copies of its paint and its points counted from `copies` and
    // `budget` already used.
    let draw = |copies: &mut usize, budget: &mut MapBudget| {
        let mapped = crate::solids::classic::Mapped { art: &art, layout: &layout, budget, copies };
        let blend = vectorcraft_doc::color::BlendMode::Normal;
        crate::solids::classic::surface(&n, &facets, &gray, (1.0, blend), &p, Some(mapped)).0
    };
    let (mut copies, mut budget) = (0, MapBudget::default());
    assert!(!filled(&draw(&mut copies, &mut budget), RED).is_empty());
    assert!(copies > 0 && budget != MapBudget::default());
    // With the allowance used up, the art is left out, and so are the copies and the points it
    // would have taken.
    let full = crate::revolve::MAX_PAINT_COPIES;
    let (mut copies, mut budget) = (full, MapBudget::default());
    assert!(filled(&draw(&mut copies, &mut budget), RED).is_empty());
    assert_eq!(copies, full);
    assert_eq!(budget, MapBudget::default());
}

struct FadingMappedArt {
    doc: Document,
    faces: [Facet; 2],
    layout: SolidLayout,
    paint_bytes: usize,
}

impl FadingMappedArt {
    fn draw(&self, classic: bool, with_clipped_piece: bool, copies: &mut usize) -> Option<SurfaceArt> {
        use super::super::{mapped_graphics, surface_art};

        // The second piece shifts the symbol's center, so offset it to keep the first in place.
        let (symbol, x) = if with_clipped_piece { ("Fade with extra", 50.0) } else { ("Fade", 0.0) };
        let id = NodeId(0);
        if classic {
            let mut map = MapArt::of(Some(&self.doc), CLASSIC_EXTRUDE, &json!({"mapArt": [{"surface": 1, "symbol": symbol, "x": x}]})).unwrap();
            map.layered = true;
            map.art_on(id, &self.faces, &self.layout, &|_, c| c, &mut MapBudget::default(), copies)
        } else {
            let graphics = mapped_graphics(&json!({"graphics": [{"symbol": symbol, "face": "side", "x": 10.0 + x, "y": 5.0}]}));
            surface_art(&mut SymbolArt::new(Some(&self.doc)), id, (&graphics, PlanarFace::Side), &self.faces, &|_, c| Paint::solid(c), copies, true)
        }
    }

    fn layers(&self, mut art: SurfaceArt) -> Vec<Arc<Node>> {
        let over = art.over(self.faces.iter().map(outline).collect());
        layers::drawn_over(NodeId(0), &[over], &[(0, 0), (0, 1)])
    }
}

fn fading_mapped_art() -> FadingMappedArt {
    use vectorcraft_three_d::SurfaceCell;

    let stops = [(0.0, 1.0), (1.0, 0.0)].map(|(at, opacity)| GradientStop { opacity, ..GradientStop::new(at, RED) });
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
    let paint_bytes = crate::revolve::paint_bytes(&paint);
    let mut doc = Document::new(100.0, 100.0);
    let piece =
        |x| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 8.0)), Appearance::basic(paint.clone(), Paint::None, 0.0)));
    doc.symbols.push(Symbol { dynamic: false, name: "Fade".into(), art: piece(0.0) });
    let both = Node::group(NodeId(0), vec![piece(0.0), piece(100.0)]);
    doc.symbols.push(Symbol { dynamic: false, name: "Fade with extra".into(), art: Arc::new(both) });

    // Both facets carry the same piece, and the gap between them needs no seam strips.
    let faces = [Rect::new(0.0, 0.0, 9.0, 10.0), Rect::new(11.0, 0.0, 20.0, 10.0)].map(|rect| {
        let mut face = side_face(rect, [0.0, 0.0, 1.0], 0.0);
        face.contours[0].truncate(3);
        let page = face.contours[0].clone();
        face.cell = Some(Box::new(MapCell { surface: 0, page: page.clone(), uv: page.clone() }));
        face.surface = Some(SurfaceCell { surface: 0, uv: page.clone(), page, outward: true });
        face
    });
    let wall = SolidSurface { kind: SurfaceKind::Wall, width: 20.0, height: 10.0, center: None };
    let layout = SolidLayout { first: 0, surfaces: vec![wall], ends: None };
    FadingMappedArt { doc, faces, layout, paint_bytes }
}

#[test]
fn fading_mapped_art_reserves_one_backing_paint_across_its_faces() {
    let fixture = fading_mapped_art();
    for classic in [false, true] {
        let mut copies = 0;
        let draw = |copies: &mut usize| fixture.draw(classic, false, copies);
        let layers = fixture.layers(draw(&mut copies).unwrap());
        let [layer] = layers.as_slice() else { panic!("one fading layer") };
        let mask = layer.extras().mask.as_ref().unwrap();
        let parts = mask.art.children().unwrap().len();
        assert!(parts >= 2, "both faces contribute coverage");
        let expected = (3 * parts + 1) * fixture.paint_bytes;
        assert_eq!(copies, expected, "one fill, rim and coverage per part and one backing per piece");
        let mut tight = crate::revolve::MAX_PAINT_COPIES - expected;
        assert!(draw(&mut tight).is_some());
        let mut short = crate::revolve::MAX_PAINT_COPIES - expected + 1;
        assert!(draw(&mut short).is_none());
    }
}

#[test]
fn clipped_fading_mapped_art_leaves_the_budget_for_visible_parts() {
    let fixture = fading_mapped_art();
    let limit = crate::revolve::MAX_PAINT_COPIES;
    for classic in [false, true] {
        let mut visible_bytes = 0;
        let visible = fixture.layers(fixture.draw(classic, false, &mut visible_bytes).unwrap());
        assert_eq!(visible.len(), 1);
        let mut copies = limit - visible_bytes;
        let drawn = fixture.draw(classic, true, &mut copies).expect("the clipped piece has no backing to charge");
        let layers = fixture.layers(drawn);
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].children().map(Vec::len), visible[0].children().map(Vec::len));
        assert_eq!(copies, limit);
    }
}

fn missing(d: &Document, p: &Value) -> Option<String> {
    super::super::missing_symbol(d, p, None)
}

#[test]
fn revolve_classic_wraps_its_map_around_the_side() {
    let d = document();
    let mut b = BezPath::new();
    b.move_to((100.0, 0.0));
    b.line_to((100.0, 100.0));
    let mut n = Node::path(NodeId(7), PathData::from_bezpath(&b), Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.5, 0.5, 0.5)), 1.0));
    let view =
        json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "offset": 40, "mapArt": [{"surface": 1, "symbol": "Corner"}]});
    n.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &view).unwrap());
    let art = crate::revolve_art_in(Some(&d), &n).unwrap();
    // The art is drawn at the middle of the side that faces the viewer, the right way round.
    assert!(!filled(&art, RED).is_empty());
    assert!(handedness(&art) > 0.0);
    let whole = bounds_of(&[filled(&art, RED), filled(&art, BLUE), filled(&art, GREEN)].concat());
    assert!((whole.center().y - 50.0).abs() < 1.0, "{whole:?}");
    // A map of another surface draws nothing.
    n.appearance.effects[0].params["mapArt"] = json!([{"surface": 2, "symbol": "Corner"}]);
    assert!(filled(&crate::revolve_art_in(Some(&d), &n).unwrap(), RED).is_empty());
}

/// Symbol "Ring" of one red path filled under `rule`: a 40 × 40 square around a 24 × 24 hole. The
/// inner contour runs against the outer one under Non-zero. Under Even-odd both are one contour
/// that runs the same way round twice, so the hole is where the path overlaps itself.
fn ring(rule: FillRule) -> Symbol {
    let d = match rule {
        FillRule::NonZero => "M0 0L40 0L40 40L0 40Z M8 8L8 32L32 32L32 8Z",
        FillRule::EvenOdd => "M0 0L40 0L40 40L0 40L0 0L8 8L32 8L32 32L8 32L8 8Z",
    };
    let path = PathData::from_bezpath(&BezPath::from_svg(d).unwrap());
    let mut art = Node::path(NodeId(0), path, Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    if let NodeKind::Path { rule: r, .. } = &mut art.kind {
        *r = rule;
    }
    Symbol { dynamic: false, name: "Ring".into(), art: Arc::new(art) }
}

/// The parts of [`ring`] mapped onto a revolved side that narrows toward its middle, so its faces
/// are cut across as well as down, with or without the faces themselves.
fn ring_on_a_waist(rule: FillRule, invisible: bool) -> Vec<PathData> {
    let profile = BezPath::from_svg("M100 0C93 30 90 40 90 50C90 60 93 70 100 100").unwrap();
    let mut n = Node::path(NodeId(7), PathData::from_bezpath(&profile), Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.5, 0.5, 0.5)), 1.0));
    let mut view =
        json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "offset": 40, "mapArt": [{"surface": 1, "symbol": "Ring"}]});
    view[MAP_INVISIBLE] = json!(invisible);
    n.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &view).unwrap());
    let mut d = Document::new(1000.0, 1000.0);
    d.symbols.push(ring(rule));
    filled(&crate::revolve_art_in(Some(&d), &n).unwrap(), RED)
}

#[test]
fn mapped_art_without_its_faces_overlaps_less() {
    let area = |invisible: bool| {
        let drawn = ring_on_a_waist(FillRule::NonZero, invisible);
        drawn.iter().map(|p| craft_geom::kurbo::Shape::area(&p.to_bezpath()).abs()).sum::<f64>()
    };
    let (over_faces, alone) = (area(false), area(true));
    assert!(alone > 0.0 && over_faces > alone + 1.0, "{over_faces} {alone}");
}

#[test]
fn no_edge_of_a_mapped_ring_crosses_its_hole() {
    use craft_geom::kurbo::ParamCurve;
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let drawn = ring_on_a_waist(rule, false);
        assert!(drawn.len() > 8, "the ring falls on many faces: {}", drawn.len());
        let hole = Rect::from_center_size(bounds_of(&drawn).center(), (12.0, 12.0));
        let inside = |s: craft_geom::PathSeg| (0..=40).any(|k| hole.contains(s.eval(f64::from(k) / 40.0)));
        for path in &drawn {
            assert!(!path.to_bezpath().segments().any(inside), "{rule:?}: {path:?}");
        }
    }
}

/// Art that ends on a part of a wall seen at a tenth of the scale of the part beside it ends at its
/// place there, drawn with either part.
#[test]
fn mapped_art_ends_at_its_place_on_a_face_seen_at_another_scale() {
    let corners = |r: Rect| [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from).to_vec();
    let facet = |page: Rect, uv: Rect| Facet {
        cell: Some(Box::new(MapCell { surface: 0, page: corners(page), uv: corners(uv) })),
        ..side_face(page, [0.0, 0.0, 1.0], 0.0)
    };
    let wide = Rect::new(0.0, 0.0, 10.0, 10.0);
    let facets = [facet(wide, wide), facet(Rect::new(10.0, 0.0, 12.0, 10.0), Rect::new(10.0, 0.0, 30.0, 10.0))];
    let wall = SolidSurface { kind: SurfaceKind::Wall, width: 30.0, height: 10.0, center: None };
    let layout = SolidLayout { first: 0, surfaces: vec![wall], ends: None };
    let d = document();
    for (end, at) in [(10.5, 10.05), (13.0, 10.3), (18.0, 10.8)] {
        // The symbol is 10 wide, and the middle of the wall is at 15.
        let map = json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": end - 20.0}]});
        let art = MapArt::of(Some(&d), CLASSIC_EXTRUDE, &map).unwrap();
        let mut budget = MapBudget::default();
        let parts = art.parts(NodeId(0), &facets, &layout, &|_, c| c, &mut budget, &mut 0).unwrap();
        let [wide, narrow] = parts.as_slice() else { panic!("a list for each face") };
        // Over the wide face, the part of the narrow one starts 0.875 before their edge.
        for (on, start) in [(wide, end - 10.0), (narrow, 9.125)] {
            let drawn = bounds_of(&on.iter().filter_map(|n| n.path_data().cloned()).collect::<Vec<_>>());
            assert!(close(drawn, Rect::new(start, 0.0, at, 10.0)), "art to {end}: {drawn:?}");
        }
        // The four corners of the art on each face, or more where the line between its triangles cuts it.
        assert!(budget.points >= 8, "art to {end}: {} points counted", budget.points);
    }
}

/// In the strip past an edge, a gradient is placed as in the art drawn with the face there, which
/// takes the map at the middle of that face for it. Only the parts on the faces count against their
/// allowance.
#[test]
fn a_mapped_gradient_past_an_edge_is_placed_as_on_the_next_face() {
    let wall = SolidSurface { kind: SurfaceKind::Wall, width: 30.0, height: 10.0, center: None };
    let layout = SolidLayout { first: 0, surfaces: vec![wall], ends: None };
    let mut d = document();
    let mark = Arc::make_mut(&mut d.symbols.iter_mut().find(|s| s.name == "Mark").unwrap().art);
    let mut blend = GradientPaint::new(Gradient::default());
    blend.pin(mark.path_data().and_then(PathData::bounds).unwrap());
    let blend = Paint::Gradient(Box::new(blend));
    let bytes = crate::revolve::paint_bytes(&blend);
    mark.appearance = Appearance::basic(blend, Paint::None, 0.0).into();
    // The art goes from 3 to 13 on the wall, whose two parts meet at 10.
    let art = MapArt::of(Some(&d), CLASSIC_EXTRUDE, &json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": -7.0}]})).unwrap();
    let facet = |page: [(f64, f64); 4], (from, to): (f64, f64)| {
        let [page, uv] = [page, [(from, 0.0), (to, 0.0), (to, 10.0), (from, 10.0)]].map(|corners| corners.map(Point::from).to_vec());
        Facet {
            contours: vec![page.clone()],
            cell: Some(Box::new(MapCell { surface: 0, page, uv })),
            ..side_face(Rect::new(0.0, 0.0, 10.0, 10.0), [0.0, 0.0, 1.0], 0.0)
        }
    };
    // How much lower the top of the wall lies on the page where the two parts meet and at its far end:
    // without a perspective and with one.
    for (middle, end) in [(0.0, 0.0), (1.0, 2.5)] {
        let wide = facet([(0.0, 0.0), (10.0, middle), (10.0, 10.0 - middle), (0.0, 10.0)], (0.0, 10.0));
        let narrow = facet([(10.0, middle), (12.0, end), (12.0, 10.0 - end), (10.0, 10.0 - middle)], (10.0, 30.0));
        let faces = [wide, narrow];
        let draw = |copies: &mut usize| art.parts(NodeId(0), &faces, &layout, &|_, c| c, &mut MapBudget::default(), copies).unwrap();
        let mut copies = 0;
        let parts = draw(&mut copies);
        let full = crate::revolve::MAX_PAINT_COPIES;
        let mut tight = full - 2 * bytes;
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
        let placed = |on: &Vec<Arc<Node>>| -> Vec<GradientGeom> {
            let gradient = |n: &Arc<Node>| match &n.appearance.fill().unwrap().paint {
                Paint::Gradient(g) => g.geom.unwrap(),
                other => panic!("a gradient, not {other:?}"),
            };
            on.iter().map(gradient).collect()
        };
        let [wide, narrow] = [&parts[0], &parts[1]].map(placed);
        assert_eq!((wide.len(), narrow.len()), (2, 2), "the part on the face and the one in the strip");
        assert_eq!([wide[0], wide[1]], [narrow[1], narrow[0]], "{middle} lower where the parts meet");
        assert_eq!(copies, 2 * bytes);
        if middle == 0.0 {
            assert!((wide[0].end.x - 13.0).abs() < 1e-6 && (wide[1].end.x - 10.3).abs() < 1e-6, "{wide:?}");
        } else {
            assert_ne!(wide[0], wide[1]);
        }
    }
}

#[test]
fn invisible_geometry_leaves_out_every_member_of_a_revolved_group() {
    let d = document();
    let gray = Color::rgb(0.5, 0.5, 0.5);
    let line = |id: u64, x: f64, height: f64| {
        let mut b = BezPath::new();
        b.move_to((x, 0.0));
        b.line_to((x, height));
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&b), Appearance::basic(Paint::None, Paint::solid(gray), 1.0)))
    };
    // The map goes on the side of the longer member; the shorter one has none.
    let art = |extra: Value| {
        let mut p =
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "offset": 40, "mapArt": [{"surface": 1, "symbol": "Mark"}]});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let mut g = Node::group(NodeId(7), vec![line(8, 100.0, 100.0), line(9, 140.0, 30.0)]);
        g.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &p).unwrap());
        crate::revolve_art_in(Some(&d), &g).unwrap()
    };
    let shown = art(json!({}));
    assert!(!filled(&shown, RED).is_empty() && !filled(&shown, gray).is_empty());
    let hidden = art(json!({"mapInvisible": true}));
    assert!(!filled(&hidden, RED).is_empty());
    assert!(filled(&hidden, gray).is_empty(), "no member's faces are drawn");
    // On Wireframe the members are drawn as they are without a map.
    let wire = art(json!({"mapInvisible": true, "surface": "wireframe"}));
    let mut strokes = 0;
    wire.walk(&mut |n| strokes += usize::from(n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(_)))));
    assert!(strokes > 0);
}

#[test]
fn a_revolved_group_past_its_shared_limits_lists_no_surface() {
    let gray = Color::rgb(0.5, 0.5, 0.5);
    // Profiles of five anchors each; one alone fits Revolve's limits.
    let profile = |id: u64, x: f64| {
        let mut b = BezPath::new();
        b.move_to((x, 0.0));
        for i in 1..5 {
            b.line_to((x + f64::from(i % 2), f64::from(i) * 10.0));
        }
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&b), Appearance::basic(Paint::None, Paint::solid(gray), 1.0)))
    };
    let group = |count: u64| {
        let mut g = Node::group(NodeId(7), (0..count).map(|k| profile(k + 8, 100.0 + k as f64 * 0.01)).collect());
        g.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &json!({})).unwrap());
        g
    };
    let d = document();
    // Four straight parts each.
    assert_eq!(map_surfaces_at(Some(&d), &group(2), None, 0).map(|s| s.len()), Some(8));
    // The 20,000 anchors exceed the shared profile limit.
    let past = group(4000);
    assert!(map_surfaces_at(Some(&d), &past, None, 0).is_none());
    assert_eq!(map_surfaces_at_checked(Some(&d), &past, None, 0).unwrap().unwrap_err(), "Revolve profile is too complex");
}

#[test]
fn an_extruded_group_past_the_faces_of_one_object_lists_no_surface() {
    // Polygons of 1,000 corners: each solid alone has about 1,000 faces.
    let polygon = |id: u64, x: f64| {
        let mut b = BezPath::new();
        for i in 0..1000 {
            let a = f64::from(i) * std::f64::consts::TAU / 1000.0;
            let p = (x + 40.0 * a.cos(), 40.0 * a.sin());
            if i == 0 { b.move_to(p) } else { b.line_to(p) }
        }
        b.close_path();
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0)))
    };
    let group = |count: u64| {
        let mut g = Node::group(NodeId(7), (0..count).map(|k| polygon(k + 8, k as f64 * 100.0)).collect());
        g.appearance.effects.push(crate::new_effect(CLASSIC_EXTRUDE, &json!({"drawHiddenFaces": true})).unwrap());
        g
    };
    let d = document();
    assert!(map_surfaces_at(Some(&d), &group(2), None, 0).is_some());
    // 200 of them together have more faces than one object draws.
    assert!(map_surfaces_at(Some(&d), &group(200), None, 0).is_none());
}

fn meshes(n: &Node) -> Vec<crate::SolidMesh> {
    crate::three_d_meshes_in(Some(&document()), n).unwrap()
}

/// The number of the mapped surface each mesh carries.
fn mapped_surfaces(meshes: &[crate::SolidMesh]) -> Vec<Option<usize>> {
    meshes.iter().map(|m| m.graphics.as_ref().and_then(|g| g.map.as_ref()).map(|m| m.surface)).collect()
}

/// The maps of the "Corner" symbol on `surfaces`.
fn corners_on(surfaces: &[usize]) -> Value {
    surfaces.iter().map(|k| json!({"surface": k, "symbol": "Corner"})).collect()
}

/// The front, the back, a wall and a bevel with a map are each a mesh of their own after the rest of
/// the solid, with the art drawn where the canvas maps it: the back's mirrored in the art's plane.
#[test]
fn each_mapped_surface_is_a_mesh_of_its_own() {
    let d = document();
    let triangles = |list: &[crate::SolidMesh]| list.iter().map(|m| m.mesh.triangles.len()).sum::<usize>();
    let n = object(CLASSIC_EXTRUDE, json!({"bevel": "classic", "mapArt": corners_on(&[7, 1, 3, 2])}));
    let split = meshes(&n);
    assert_eq!(mapped_surfaces(&split), [None, Some(1), Some(2), Some(3), Some(7)]);
    // Without a document the solid is one mesh, of the same triangles.
    let whole = crate::three_d_meshes(&n).unwrap();
    assert_eq!((mapped_surfaces(&whole), triangles(&whole)), (vec![None], triangles(&split)));
    let front = |n: &Node, k: usize| meshes(n)[k].graphics.clone().unwrap();
    let art = |g: &super::super::MeshGraphics| {
        let art = super::super::mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(1), g).unwrap().unwrap();
        (bounds_of(&[filled(&art, RED), filled(&art, BLUE), filled(&art, GREEN)].concat()), handedness(&art))
    };
    // A plain solid: each cap is 100 × 100, and each wall 100 × 50, measured from its corner.
    let map = |k: usize| json!([{"surface": k, "symbol": "Corner", "x": 10}]);
    for (surface, face, bounds, middle, mirrored) in [
        (1, PlanarFace::Front, Rect::new(0.0, 0.0, 100.0, 100.0), Point::new(60.0, 50.0), false),
        (2, PlanarFace::Back, Rect::new(0.0, 0.0, 100.0, 100.0), Point::new(40.0, 50.0), true),
        (4, PlanarFace::Side, Rect::new(0.0, 0.0, 100.0, 50.0), Point::new(60.0, 25.0), false),
    ] {
        let g = front(&object(CLASSIC_EXTRUDE, json!({"mapArt": map(surface)})), 1);
        assert_eq!((g.face, g.unrolled), (face, face == PlanarFace::Side));
        assert!(close(g.art_bounds().unwrap(), bounds), "{surface}: {:?}", g.art_bounds());
        let (drawn, turn) = art(&g);
        assert!(close(drawn, Rect::from_center_size(middle, (30.0, 30.0))), "{surface}: {drawn:?}");
        assert_eq!(turn < 0.0, mirrored, "{surface}");
    }
    // Without the caps the walls come first.
    let hollow = meshes(&object(CLASSIC_EXTRUDE, json!({"cap": false, "mapArt": corners_on(&[1])})));
    assert_eq!(hollow[1].graphics.as_ref().map(|g| g.face), Some(PlanarFace::Side));
}

/// Invert Colors on the object also inverts the symbol that Map Art puts on a face of its meshes.
#[test]
fn map_art_on_a_mesh_takes_the_adjustments_of_the_object() {
    let d = document();
    let colors = |n: &Node| {
        let parts = meshes(n);
        let mapped = parts.iter().filter_map(|m| m.graphics.as_ref()).find(|g| g.map.is_some()).expect("a mapped face");
        let art = super::super::mesh_graphics_art(&mut SymbolArt::new(Some(&d)), NodeId(1), mapped).unwrap().unwrap();
        let mut out = std::collections::HashSet::new();
        art.walk(&mut |c| out.extend(c.appearance.items.iter().filter_map(|i| i.paint().color()).map(|c| c.to_hex())));
        out
    };
    let plain = object(CLASSIC_EXTRUDE, json!({"mapArt": corners_on(&[1])}));
    let mut inverted = plain.clone();
    inverted.appearance.effects.push(crate::new_effect(crate::addons::color::INVERT, &json!({})).unwrap());
    let (plain, inverted) = (colors(&plain), colors(&inverted));
    for (color, opposite) in [("#ff0000", "#00ffff"), ("#0000ff", "#ffff00"), ("#00ff00", "#ff00ff")] {
        assert!(plain.contains(color) && !plain.contains(opposite), "{plain:?}");
        assert!(inverted.contains(opposite) && !inverted.contains(color), "{inverted:?}");
    }
}

/// The walls of a mapped ring share the full painted outline, including the hole. The caps take
/// their paint in the plane of the art.
#[test]
fn the_unrolled_walls_of_a_ring_share_its_outline() {
    let all: Vec<_> = (1..=10).collect();
    let mut n = object(CLASSIC_EXTRUDE, json!({"cap": true, "mapArt": corners_on(&all)}));
    let outline = craft_geom::BezPath::from_svg("M0 0L100 0L100 100L0 100Z M30 30L30 70L70 70L70 30Z").unwrap();
    *n.path_data_mut().unwrap() = PathData::from_bezpath(&outline);
    n.appearance.set_fill(Paint::Pattern { pattern: "x".into(), xf: craft_geom::Affine::IDENTITY });

    let mut walls = 0;
    let mut caps = 0;
    let mut shared = None;
    for mesh in meshes(&n) {
        let Some(graphics) = mesh.graphics else { continue };
        let paint = mesh.paint.unwrap();
        if graphics.unrolled {
            let area = paint.area.unwrap();
            let path = area.path_data().unwrap();
            assert_eq!(path.bounds(), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
            assert_eq!(path.to_bezpath().elements().iter().filter(|el| matches!(el, craft_geom::PathEl::MoveTo(_))).count(), 2);
            assert!(std::sync::Arc::ptr_eq(&area, shared.get_or_insert_with(|| area.clone())));
            walls += 1;
        } else {
            assert!(matches!(graphics.face, PlanarFace::Front | PlanarFace::Back));
            assert!(paint.area.is_none());
            caps += 1;
        }
    }
    assert_eq!((walls, caps), (8, 2));
}

/// The triangles that a bevel's facets take are counted without dividing them, with room for all of
/// them, for some and for none, and the paint is laid out on that many.
#[test]
fn the_triangles_of_a_divided_bevel_are_counted_as_they_are_added() {
    let mut n = object(CLASSIC_EXTRUDE, json!({"bevel": "classic", "bevelHeight": 10, "mapArt": corners_on(&[7])}));
    n.appearance.set_fill(Paint::Pattern { pattern: "x".into(), xf: craft_geom::Affine::IDENTITY });
    let split = meshes(&n);
    let part = split.iter().find(|m| m.graphics.as_ref().is_some_and(|g| g.unrolled)).unwrap();
    for (room, divides) in [(65_536, true), (7, true), (0, false)] {
        let (mut spent, mut left) = (room, room);
        crate::spend_mapped(part, &mut spent);
        let facets = crate::mapped_facets(part, &part.paint.as_ref().unwrap().art, &mut left);
        assert_eq!((facets.is_some(), spent < room), (divides, divides), "{room}");
        let triangles = facets.as_ref().map_or(part.mesh.triangles.len(), |(triangles, _, _)| triangles.len());
        assert_eq!(triangles - part.mesh.triangles.len(), room - spent, "{room}");
        assert_eq!(spent, left, "{room}");
        if let Some((_, on, art)) = facets {
            assert_eq!((on.len(), art.len()), (3 * triangles, 3 * triangles));
        }
    }
}

/// How far, at most, the triangles of the mapped surfaces in `meshes` hold their middles from where the
/// canvas places the same point of the surface: by the maps of the cells of `facets`.
fn strays(meshes: &[crate::SolidMesh], facets: &[Facet]) -> f64 {
    let cells: Vec<_> = facets.iter().filter_map(|f| f.cell.as_deref()).flat_map(|c| regions(c).into_iter().map(|r| (c.surface + 1, r))).collect();
    let (mut most, mut found) = (0.0f64, 0);
    for m in meshes {
        let Some((g, map)) = m.graphics.as_ref().and_then(|g| Some((g, g.map.as_ref()?))) else { continue };
        for t in &m.mesh.triangles {
            let [a, b, c] = t.map(|i| (m.mesh.positions[i as usize], g.art[i as usize].to_vec2()));
            let flat = ((a.1 + b.1 + c.1) / 3.0).to_point();
            let on = |surface: usize, window: &[Point]| surface == map.surface && beyond(window, flat, &|_, _| true) <= 1e-9;
            let Some((_, (_, mapper))) = cells.iter().find(|(surface, (window, _))| on(*surface, window)) else { continue };
            let page = m.projection.unwrap().project([0, 1, 2].map(|k| (a.0[k] + b.0[k] + c.0[k]) / 3.0));
            most = most.max(page.distance(mapper.at(flat)));
            found += 1;
        }
    }
    assert!(found > 0);
    most
}

/// [`crate::divide_mapped`] for `meshes`, all of them with a picture whose places are twice the points
/// of the surface.
fn divided(mut meshes: Vec<crate::SolidMesh>) -> Vec<crate::SolidMesh> {
    let twice = |m: &crate::SolidMesh| m.graphics.as_ref().map(|g| g.art.iter().map(|p| [p.x * 2.0, p.y * 2.0]).collect::<Vec<_>>());
    let mut places: Vec<_> = meshes.iter().map(twice).collect();
    crate::divide_mapped(&mut meshes, places.iter_mut().map(Option::as_mut));
    for (m, places) in meshes.iter().zip(places) {
        let Some(expected) = twice(m) else { continue };
        let places = places.unwrap();
        assert!(m.mesh.is_consistent() && places.len() == m.mesh.positions.len() && places.len() == expected.len());
        assert!(places.iter().flatten().zip(expected.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-6));
    }
    meshes
}

/// The opposite edges of a bevel's facet differ in length. The art on it lies in the file where the
/// canvas draws it, at any turn and perspective, once its facet is divided. A wall's facet and one of
/// Revolve's side, a cone here, keep their triangles, which match the canvas as they are.
#[test]
fn art_on_a_bevel_is_exported_where_the_canvas_draws_it() {
    let params = |n: &Node| crate::merged_params(&n.appearance.effects[0].id, &n.appearance.effects[0].params);
    let count = |list: &[crate::SolidMesh]| list.iter().map(|m| m.mesh.triangles.len()).collect::<Vec<_>>();
    let turned = json!({"rotationX": 20, "rotationY": -15, "rotationZ": 10, "perspectiveAngle": 60});
    for view in [json!({}), turned] {
        let with = |more: Value| {
            let mut p = view.clone();
            p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            p
        };
        let n = object(CLASSIC_EXTRUDE, with(json!({"bevel": "classic", "bevelHeight": 10, "mapArt": corners_on(&[3, 7, 8, 9, 10])})));
        let (p, path) = (params(&n), n.path_data().unwrap());
        let (options, view) = (crate::solids::classic_extrude_options(&p), crate::solids::view_options(&p));
        let facets = vectorcraft_three_d::extrude(path, FillRule::NonZero, path.bounds().unwrap(), options, view).unwrap();
        let whole = meshes(&n);
        assert!(strays(&whole, &facets) > 1.0);
        let cut = divided(whole.clone());
        assert!(strays(&cut, &facets) < 0.4, "{} away", strays(&cut, &facets));
        assert_eq!(count(&whole)[1..], [2; 5]);
        assert_eq!(count(&cut)[..2], count(&whole)[..2], "the plain part and the wall");
        assert_eq!(count(&cut)[2..].iter().filter(|n| **n > 2).count(), 4, "the four bevels");
    }
    let mut slope = BezPath::new();
    slope.move_to((20.0, 0.0));
    slope.line_to((60.0, 100.0));
    let mut n = object(CLASSIC_REVOLVE, json!({"rotationX": 20, "offset": 10, "mapArt": corners_on(&[1])}));
    n.kind = Node::path(NodeId(7), PathData::from_bezpath(&slope), Appearance::default()).kind;
    let (p, path) = (params(&n), n.path_data().unwrap());
    let options = vectorcraft_three_d::Revolve { map_surface: true, ..crate::revolve_options(&p) };
    let facets = vectorcraft_three_d::revolve_facets(path, path.bounds().unwrap(), options).unwrap();
    let whole = meshes(&n);
    assert!(strays(&whole, &facets) < 1e-6);
    assert_eq!(count(&divided(whole.clone())), count(&whole));
}

/// A facet with parallel edges of 100 pt and 60 pt is divided into cells that cover it, face the same
/// way and cut its slanted edges into equal lengths, within the triangles left for it. A facet with
/// equal edges or a corner off the plane of the others keeps its two triangles, and so does any facet
/// when none are left.
#[test]
fn an_uneven_facet_is_divided_within_the_triangles_left() {
    use crate::solids::map_cells;
    // The facet, 50 pt high with its far edge between the two given places, and the points of the
    // surface its corners show.
    let facet = |far: [f64; 2]| {
        let (at, flat) = ([[0.0, 0.0], [100.0, 0.0], [far[1], 50.0], [far[0], 50.0]], [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)]);
        let (mut mesh, mut art) = (vectorcraft_three_d::Mesh::default(), vec![]);
        for half in [[0, 1, 2], [0, 2, 3]] {
            let base = mesh.positions.len() as u32;
            for i in half {
                mesh.positions.push([at[i][0], at[i][1], 0.0]);
                mesh.normals.push([0.0, 0.0, 1.0]);
                mesh.uvs.push([0.5; 2]);
                art.push(Point::from(flat[i]));
            }
            mesh.triangles.push([base, base + 1, base + 2]);
            mesh.parts.push(vectorcraft_three_d::MeshPart::FrontBevel);
        }
        let places = vec![[0.5; 2]; art.len()];
        (mesh, art, places)
    };
    let area = |mesh: &vectorcraft_three_d::Mesh| {
        let part = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| Point::new(mesh.positions[i as usize][0], mesh.positions[i as usize][1]));
            (b - a).cross(c - a) / 2.0
        };
        assert!(mesh.triangles.iter().all(|t| part(t) > 0.0), "a triangle faces away");
        mesh.triangles.iter().map(part).sum::<f64>()
    };
    let (mesh, art, places) = facet([0.0, 60.0]);
    let mut before = usize::MAX;
    for room in [1000, 20, 2] {
        let mut spare = room;
        let (cut, points, _) = map_cells::divided(&mesh, &art, &places, &mut spare).unwrap();
        let count = cut.triangles.len();
        assert!(cut.is_consistent() && points.len() == cut.positions.len());
        assert!(count > 2 && count < before, "{count} triangles with {room} to add");
        assert_eq!(room - spare, count - 2);
        assert!((area(&cut) - 4000.0).abs() < 1e-6);
        let rows = count as f64 / 2.0;
        assert!(cut.positions.iter().map(|p| p[1] * rows / 50.0).all(|row| (row - row.round()).abs() < 1e-6));
        before = count;
    }
    assert!(map_cells::divided(&mesh, &art, &places, &mut 0).is_none());
    // Rounding in the mesh does not count as a bend.
    for (off, bends) in [(5.0, true), (0.1, true), (1e-6, false)] {
        let mut bent = mesh.clone();
        bent.positions[5][2] = off;
        assert_eq!(map_cells::divided(&bent, &art, &places, &mut 1000).is_none(), bends, "a corner {off} pt off the plane of the others");
    }
    let (even, art, places) = facet([0.0, 100.0]);
    assert!(map_cells::divided(&even, &art, &places, &mut 1000).is_none());
}

/// The numbers run on from one solid of the object to the next.
#[test]
fn the_meshes_of_a_group_count_their_surfaces_together() {
    let member = |id: u64, x: f64| Arc::new(square(id, Rect::new(x, 0.0, x + 100.0, 100.0), BLUE));
    let mut g = Node::group(NodeId(7), vec![member(8, 0.0), member(9, 200.0)]);
    let view = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "mapArt": corners_on(&[7])});
    g.appearance.effects.push(crate::new_effect(CLASSIC_EXTRUDE, &view).unwrap());
    let list = meshes(&g);
    // The front of the second member, after the six surfaces of the first.
    assert_eq!(mapped_surfaces(&list), [None, None, Some(7)]);
    assert!(close(list[2].graphics.as_ref().unwrap().art_bounds().unwrap(), Rect::new(200.0, 0.0, 300.0, 100.0)));
}

/// With Invisible Geometry the meshes are the mapped surfaces alone, in a clear color and without a
/// paint on a wall; without art to draw nothing is left to export. Wireframe draws no mapped art, and
/// a symbol the document does not have maps none.
#[test]
fn invisible_geometry_exports_the_mapped_surfaces_alone() {
    let solid = |extra: Value| {
        let mut p = json!({"mapArt": corners_on(&[1, 3])});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        object(CLASSIC_EXTRUDE, p)
    };
    let shown = meshes(&solid(json!({})));
    assert_eq!(mapped_surfaces(&shown), [None, Some(1), Some(3)]);
    assert_eq!(shown.iter().map(|m| m.color[3]).collect::<Vec<_>>(), [1.0; 3]);
    let bare = meshes(&solid(json!({"mapInvisible": true})));
    assert_eq!(mapped_surfaces(&bare), [Some(1), Some(3)]);
    assert_eq!(bare.iter().map(|m| (m.color[3], m.graphics.as_ref().unwrap().object)).collect::<Vec<_>>(), [(0.0, 1.0); 2]);
    // A wall in a gradient takes none of it.
    let mut n = solid(json!({"mapInvisible": true}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.paint = Paint::Gradient(Box::new(vectorcraft_doc::color::GradientPaint::new(vectorcraft_doc::color::Gradient::default())));
    }
    assert_eq!(meshes(&n).iter().map(|m| m.paint.is_some()).collect::<Vec<_>>(), [true, false]);
    let past = solid(json!({"mapInvisible": true, "mapArt": corners_on(&[40])}));
    let refused = crate::three_d_meshes_in(Some(&document()), &past).unwrap_err();
    assert!(refused.contains("Invisible Geometry"), "{refused}");
    let missing = json!([{"surface": 1, "symbol": "Gone"}]);
    for plain in [json!({"surface": "wireframe"}), json!({"surface": "wireframe", "mapInvisible": true}), json!({"mapArt": missing})] {
        assert_eq!(mapped_surfaces(&meshes(&solid(plain.clone()))), [None], "{plain}");
    }
}

/// With Invisible Geometry, a surface whose art lies past it, or whose symbol paints nothing, is not
/// written, and an object left with no surface is refused.
#[test]
fn invisible_geometry_refuses_maps_without_art_on_their_surface() {
    let mut d = document();
    let clear = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Clear".into(), art: Arc::new(clear) });
    // A red square with no opacity in its fill, and one whose two equal contours cancel each other.
    let mut faint = square(0, Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    if let Some(AppearanceItem::Fill(f)) = faint.appearance.items.first_mut() {
        f.opacity = 0.0;
    }
    d.symbols.push(Symbol { dynamic: false, name: "Faint".into(), art: Arc::new(faint) });
    let mut twice = square(0, Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    if let NodeKind::Path { path, rule, .. } = &mut twice.kind {
        *path = PathData::from_bezpath(&BezPath::from_svg("M0 0L10 0L10 10L0 10Z M0 0L10 0L10 10L0 10Z").unwrap());
        *rule = FillRule::EvenOdd;
    }
    d.symbols.push(Symbol { dynamic: false, name: "Twice".into(), art: Arc::new(twice) });
    // Patterns whose tile holds a square without a paint, one with a gradient that is clear all
    // over, a hidden one, and a group of a hidden one. And three that draw: a gradient with one
    // clear end, a brush, whose art draws under a clear gradient, and a square of the pattern
    // itself, which draws gray inside itself.
    let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
    let tile = |paint: Paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(paint, Paint::None, 0.0));
    let fade = |end: f32| {
        let stops = [(0.0, 0.0), (1.0, end)].map(|(offset, opacity)| GradientStop { opacity, ..GradientStop::new(offset, RED) });
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))))
    };
    let hidden = Node { visible: false, ..tile(Paint::solid(RED)) };
    let line = Appearance::basic(Paint::None, fade(0.0), 1.0);
    let mut brushed = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), line);
    if let Some(AppearanceItem::Stroke(s)) = brushed.appearance.items.iter_mut().find(|i| !i.is_fill()) {
        s.brush = Some("Leaves".into());
    }
    let tiles = [
        ("Brushed", brushed),
        ("Blank", tile(Paint::None)),
        ("Veiled", tile(fade(0.0))),
        ("Hidden", hidden.clone()),
        ("Tucked", Node::group(NodeId(0), vec![Arc::new(hidden)])),
        ("Fading", tile(fade(1.0))),
        ("Nested", tile(pattern("Nested"))),
    ];
    for (name, tile) in tiles {
        d.patterns.push(vectorcraft_doc::PatternDef::new(name, vec![Arc::new(tile)]));
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(pattern(name), Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    let exported = |id: &str, maps: Value| crate::three_d_meshes_in(Some(&d), &object(id, json!({"mapInvisible": true, "mapArt": maps})));
    for id in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        let unseen = ["Clear", "Faint", "Twice", "Blank", "Veiled", "Hidden", "Tucked"].map(|symbol| json!({"surface": 1, "symbol": symbol}));
        for map in [json!({"surface": 1, "symbol": "Mark", "x": 5000})].into_iter().chain(unseen) {
            let refused = exported(id, json!([map])).unwrap_err();
            assert!(refused.contains("Invisible Geometry"), "{id} {map}: {refused}");
        }
        for symbol in ["Mark", "Fading", "Brushed", "Nested"] {
            assert_eq!(mapped_surfaces(&exported(id, json!([{"surface": 1, "symbol": symbol}])).unwrap()), [Some(1)], "{id} {symbol}");
        }
    }
    let maps = json!([{"surface": 1, "symbol": "Mark", "x": 5000}, {"surface": 2, "symbol": "Mark"}]);
    assert_eq!(mapped_surfaces(&exported(CLASSIC_EXTRUDE, maps).unwrap()), [Some(2)]);
}

/// With Invisible Geometry, art that lies in a hole of a cap shows nowhere, so the cap is not
/// written until the art reaches past the hole's edge.
#[test]
fn invisible_geometry_leaves_out_a_cap_whose_art_lies_in_its_hole() {
    let holed = "M0 0L100 0L100 100L0 100Z M40 40L40 60L60 60L60 40Z";
    let exported = |x: f64| {
        let mut n = object(CLASSIC_EXTRUDE, json!({"mapInvisible": true, "mapArt": [{"surface": 1, "symbol": "Mark", "x": x}]}));
        if let NodeKind::Path { path, .. } = &mut n.kind {
            *path = PathData::from_bezpath(&BezPath::from_svg(holed).unwrap());
        }
        crate::three_d_meshes_in(Some(&document()), &n)
    };
    // The hole reaches 10 pt from the center of the cap, and the art 5 pt from its own.
    let refused = exported(0.0).unwrap_err();
    assert!(refused.contains("Invisible Geometry"), "{refused}");
    assert_eq!(mapped_surfaces(&exported(8.0).unwrap()), [Some(1)]);
}

/// The opacity of the fill applies to a face and the art mapped onto it together.
#[test]
fn a_mapped_surface_takes_the_opacity_of_its_fill() {
    let mut n = object(CLASSIC_EXTRUDE, json!({"mapArt": corners_on(&[1, 3])}));
    if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
        f.opacity = 0.5;
    }
    let list = meshes(&n);
    let opacities: Vec<_> = list.iter().filter_map(|m| m.graphics.as_ref().map(|g| (m.color[3], g.opacity, g.object))).collect();
    assert_eq!(opacities, [(0.5, 1.0, 0.5); 2]);
}

/// Revolve (Classic) maps its one surface, its side; in a group that of the longest member, and
/// Invisible Geometry leaves the other members out.
#[test]
fn a_revolved_side_exports_its_map() {
    let line = |id: u64, x: f64, height: f64| {
        let mut b = BezPath::new();
        b.move_to((x, 0.0));
        b.line_to((x, height));
        let paint = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
        Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&b), Appearance::basic(Paint::None, paint, 1.0)))
    };
    let revolved = |n: &Node, surface: usize, invisible: bool| {
        let mut n = n.clone();
        let view = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "surface": "none", "offset": 40, "mapInvisible": invisible,
            "mapArt": corners_on(&[surface])});
        n.appearance.effects.push(crate::new_effect(CLASSIC_REVOLVE, &view).unwrap());
        n
    };
    let group = Node::group(NodeId(7), vec![line(9, 140.0, 30.0), line(8, 100.0, 100.0)]);
    for n in [&*line(8, 100.0, 100.0), &group] {
        let shown = meshes(&revolved(n, 1, false));
        let on: Vec<_> = shown.iter().filter_map(|m| m.graphics.as_ref()).collect();
        assert_eq!(on.len(), 1);
        assert_eq!((on[0].face, on[0].unrolled, on[0].center), (PlanarFace::Front, true, Point::ZERO));
        // The side of the 100 pt line, about its middle.
        let across = on[0].art_bounds().unwrap();
        assert!((across.y0 + 50.0).abs() < 1e-6 && (across.y1 - 50.0).abs() < 1e-6, "{across:?}");
        let bare = meshes(&revolved(n, 1, true));
        assert_eq!(mapped_surfaces(&bare), [Some(1)]);
        assert_eq!(bare[0].color[3], 0.0);
        // A map of another surface draws nothing.
        let unmapped = mapped_surfaces(&meshes(&revolved(n, 2, false)));
        assert_eq!((unmapped.is_empty(), unmapped.iter().flatten().count()), (false, 0));
        assert!(crate::three_d_meshes_in(Some(&document()), &revolved(n, 2, true)).is_err());
    }
    assert!(meshes(&revolved(&group, 1, false)).len() > 1, "the other member's surface");
}

#[test]
fn bad_maps_are_refused() {
    let d = document();
    let check = |id: &str, p: Value| {
        let n = object(id, json!({}));
        validate_three_d_in(Some(&d), &n, id, &crate::merged_params(id, &p))
    };
    assert_eq!(check(CLASSIC_EXTRUDE, json!({"mapArt": [{"surface": 3, "symbol": "Mark", "scaleX": 50}]})), Ok(()));
    assert_eq!(check(CLASSIC_REVOLVE, json!({"mapArt": [{"surface": 1, "symbol": "Mark"}], "mapShade": true})), Ok(()));
    for (p, error) in [
        (json!({"mapArt": {}}), "`mapArt` must be an array"),
        (json!({"mapArt": [7]}), "each of `mapArt` must be an object"),
        (json!({"mapArt": [{"symbol": "Mark"}]}), "needs `surface`"),
        (json!({"mapArt": [{"surface": 0, "symbol": "Mark"}]}), "needs `surface`"),
        (json!({"mapArt": [{"surface": 1.5, "symbol": "Mark"}]}), "needs `surface`"),
        (json!({"mapArt": [{"surface": 100001, "symbol": "Mark"}]}), "needs `surface`"),
        (json!({"mapArt": [{"surface": 1}]}), "needs `symbol`"),
        (json!({"mapArt": [{"surface": 1, "symbol": "Mark", "face": "front"}]}), "not `face`"),
        (json!({"mapArt": [{"surface": 1, "symbol": "Mark", "scaleX": 0}]}), "scaleX must be a number from 1 to 10000"),
        (json!({"mapArt": [{"surface": 1, "symbol": "Mark", "rotation": 361}]}), "rotation must be a number from -360 to 360"),
        (json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": "left"}]}), "x must be a number"),
        (json!({"mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 1, "symbol": "Corner"}]}), "maps surface 1 more than once"),
        (json!({"mapShade": 1}), "`mapShade` must be true or false"),
        (json!({"mapInvisible": "yes"}), "`mapInvisible` must be true or false"),
    ] {
        for id in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
            let e = check(id, p.clone()).unwrap_err();
            assert!(e.contains(error), "{id} {p}: {e}");
        }
    }
    let many: Vec<Value> = (1..=65).map(|k| json!({"surface": k, "symbol": "Mark"})).collect();
    assert!(check(CLASSIC_EXTRUDE, json!({"mapArt": many})).unwrap_err().contains("at most 64 maps"));
    // Rotate (Classic) has no surface to map onto.
    let e = check(CLASSIC_ROTATE, json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]})).unwrap_err();
    assert!(e.contains(MAP_ART_NOT_TAKEN), "{e}");
}

#[test]
fn a_mapped_symbol_past_the_limits_of_a_graphics_art_is_refused() {
    let mut d = document();
    // A zigzag of more straight sides than one 3D effect's graphics may draw.
    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    for i in 1..=MAX_ELEMENTS {
        b.line_to((i as f64 * 0.001, (i % 2) as f64));
    }
    b.close_path();
    let dense = Node::path(NodeId(0), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Dense".into(), art: Arc::new(dense) });
    for id in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        let p = crate::merged_params(id, &json!({"mapArt": [{"surface": 1, "symbol": "Dense"}]}));
        let e = validate_three_d_in(Some(&d), &object(id, json!({})), id, &p).unwrap_err();
        assert!(e.contains("too complex"), "{id}: {e}");
    }
    // On a fill, as on the object.
    let plain = square(7, Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(0.5, 0.5, 0.5));
    let p = crate::merged_params(CLASSIC_REVOLVE, &json!({"mapArt": [{"surface": 1, "symbol": "Dense"}]}));
    let e = validate_three_d_at_in(Some(&d), &plain, CLASSIC_REVOLVE, &p, (Some(0), 0)).unwrap_err();
    assert!(e.contains("too complex"), "{e}");
}

/// [`document`] with symbols "Loop", a large circle, and "Loops", 400 of them: a few curves each,
/// but many straight pieces once they are cut.
fn looped() -> Document {
    let mut d = document();
    let loops = |name: &str, count: usize| {
        let mut b = BezPath::new();
        for k in 0..count {
            let r = 1e5;
            let circle = craft_geom::kurbo::Circle::new((k as f64 * 2.1 * r, 0.0), r);
            b.extend(craft_geom::kurbo::Shape::path_elements(&circle, 0.1));
        }
        let art = Node::path(NodeId(0), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
        Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }
    };
    d.symbols.push(loops("Loop", 1));
    d.symbols.push(loops("Loops", 400));
    d
}

/// Art past the limits of a wall or of Revolve's side leaves the exported solid without mapped art.
/// A cap takes curves that a wall cuts into too many pieces.
#[test]
fn meshes_leave_out_mapped_art_past_its_limits() {
    let mut d = looped();
    // Over a third of the straight sides one 3D effect's graphics may draw.
    let mut b = BezPath::new();
    b.move_to((0.0, 0.0));
    for i in 1..=MAX_ELEMENTS * 3 / 8 {
        b.line_to((i as f64 * 0.001, (i % 2) as f64));
    }
    b.close_path();
    // Triangles with fewer corners than the limit, and more path elements once their closes count.
    let mut triangles = BezPath::new();
    for i in 0..MAX_ELEMENTS / 5 + 1000 {
        let x = i as f64 * 0.001;
        triangles.move_to((x, 0.0));
        triangles.line_to((x + 0.001, 0.0));
        triangles.line_to((x, 1.0));
        triangles.close_path();
    }
    for (name, b) in [("Third", b), ("Triangles", triangles)] {
        let art = Node::path(NodeId(0), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    let mapped = |id: &str, maps: Value| mapped_surfaces(&crate::three_d_meshes_in(Some(&d), &object(id, json!({"mapArt": maps}))).unwrap());
    let thirds = |surfaces: &[usize]| surfaces.iter().map(|k| json!({"surface": k, "symbol": "Third"})).collect::<Value>();
    // The caps have a limit apart from the walls', and a map past the object's surfaces counts in
    // neither.
    assert_eq!(mapped(CLASSIC_EXTRUDE, thirds(&[1, 2, 3, 4, 40])), [None, Some(1), Some(2), Some(3), Some(4)]);
    assert_eq!(mapped(CLASSIC_EXTRUDE, thirds(&[3, 4, 5])), [None]);
    let surfaces = |id: &str, surface: usize, symbol: &str| mapped(id, json!([{"surface": surface, "symbol": symbol}]));
    for (id, surface) in [(CLASSIC_EXTRUDE, 3), (CLASSIC_REVOLVE, 1)] {
        assert_eq!(surfaces(id, surface, "Loop").iter().flatten().count(), 1, "{id}");
        assert_eq!(surfaces(id, surface, "Loops"), [None], "{id}");
        assert_eq!(surfaces(id, surface, "Triangles"), [None], "{id}");
    }
    assert_eq!(surfaces(CLASSIC_EXTRUDE, 1, "Loops"), [None, Some(1)]);
}

/// [`document`] with symbol "Full", a zigzag that takes as many path elements, and points once it is
/// cut, as the maps of one object may draw, and "Over", which takes one more of each.
fn zigzags() -> Document {
    let mut d = document();
    let zigzag = |name: &str, corners: usize| {
        let mut b = BezPath::new();
        b.move_to((0.0, 0.0));
        for i in 1..corners {
            b.line_to((i as f64 * 0.0001, (i % 2) as f64));
        }
        let art = Node::path(NodeId(0), PathData::from_bezpath(&b), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
        Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }
    };
    // What a zigzag takes past its corners, measured on a short one.
    d.symbols.push(zigzag("Short", 10));
    let taken = |name: &str, d: &Document| {
        let pieces = SymbolArt::new(Some(d)).pieces(name).unwrap().unwrap();
        let mut points = 0;
        for piece in pieces.iter() {
            assert!(straight_pieces(&piece.path.to_bezpath(), &mut points).is_some());
        }
        pieces.iter().map(|p| super::super::drawn_elements(&p.path, 1)).sum::<usize>().max(points)
    };
    let more = taken("Short", &d) - 10;
    d.symbols.push(zigzag("Full", MAX_ELEMENTS - more));
    d.symbols.push(zigzag("Over", MAX_ELEMENTS - more + 1));
    assert_eq!(taken("Full", &d), MAX_ELEMENTS);
    d
}

/// The numbers of the mapped surfaces an export of `nodes` writes, and whether it left mapped art out.
fn exported(d: &Document, nodes: &[Node]) -> Result<(Vec<Option<usize>>, bool), String> {
    crate::three_d_meshes_to_export(d, nodes).map(|(meshes, left_out)| (mapped_surfaces(&meshes), left_out))
}

/// An export reports mapped art that it leaves out past the limits, on a cap, a wall or Revolve's
/// side, and for any of its objects. Art at the limit is written, and a map that draws nothing on the
/// canvas, because its symbol or its surface is missing, is not reported.
#[test]
fn an_export_reports_mapped_art_left_out_past_its_limits() {
    let d = zigzags();
    let map = |id: &str, surface: usize, symbol: &str| object(id, json!({"mapArt": [{"surface": surface, "symbol": symbol}]}));
    for (id, surface) in [(CLASSIC_EXTRUDE, 1), (CLASSIC_EXTRUDE, 3), (CLASSIC_REVOLVE, 1)] {
        let (surfaces, left_out) = exported(&d, &[map(id, surface, "Full")]).unwrap();
        assert_eq!((surfaces.into_iter().flatten().collect::<Vec<_>>(), left_out), (vec![surface], false), "{id} {surface}");
        assert_eq!(exported(&d, &[map(id, surface, "Over")]), Ok((vec![None], true)), "{id} {surface}");
        assert_eq!(exported(&d, &[map(id, surface, "Gone")]), Ok((vec![None], false)), "{id} {surface}");
        assert_eq!(exported(&d, &[map(id, 40, "Over")]), Ok((vec![None], false)), "{id} {surface}");
    }
    let (over, mark) = (map(CLASSIC_EXTRUDE, 1, "Over"), map(CLASSIC_EXTRUDE, 1, "Mark"));
    assert_eq!(exported(&d, &[over.clone(), mark.clone()]), Ok((vec![None, None, Some(1)], true)));
    assert_eq!(exported(&d, &[mark, over.clone()]), Ok((vec![None, Some(1), None], true)));
    assert_eq!(exported(&d, &[over.clone(), over]), Ok((vec![None, None], true)));
}

/// With Invisible Geometry, mapped art past the limits takes its surfaces with it: the faces it hides
/// are not written in its place, and an object with nothing else to write is refused for that reason.
#[test]
fn invisible_geometry_writes_no_faces_for_mapped_art_past_its_limits() {
    let d = zigzags();
    let hidden = |symbol: &str, surface: usize| json!({"mapInvisible": true, "mapArt": [{"surface": surface, "symbol": symbol}]});
    for id in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE] {
        let refused = exported(&d, &[object(id, hidden("Over", 1))]).unwrap_err();
        assert!(refused.contains("past the drawing limits"), "{id}: {refused}");
    }
    // A fill whose art is past the limits is left out beside one whose art is written.
    let mut n = object(CLASSIC_EXTRUDE, hidden("Mark", 1));
    n.appearance.effects.clear();
    n.appearance.items = ["Over", "Mark"]
        .map(|symbol| {
            let mut f = FillLayer::new(Paint::solid(BLUE));
            f.effects.push(crate::new_effect(CLASSIC_EXTRUDE, &hidden(symbol, 1)).unwrap());
            AppearanceItem::Fill(f)
        })
        .to_vec();
    assert_eq!(exported(&d, &[n]), Ok((vec![Some(1)], true)));
    // The reason an object is refused is its own, whatever an earlier one left out.
    let over = object(CLASSIC_EXTRUDE, json!({"mapArt": [{"surface": 1, "symbol": "Over"}]}));
    let refused = exported(&d, &[over, object(CLASSIC_EXTRUDE, hidden("Mark", 40))]).unwrap_err();
    assert!(refused.contains("no mapped art draws"), "{refused}");
}

#[test]
fn a_mapped_symbol_whose_curves_cut_into_too_many_pieces_is_refused() {
    let d = looped();
    let check = |id: &str, surface: usize, symbol: &str| {
        let p = crate::merged_params(id, &json!({"mapArt": [{"surface": surface, "symbol": symbol}]}));
        validate_three_d_in(Some(&d), &object(id, json!({})), id, &p)
    };
    // Extrude & Bevel's surface 3 is a wall, and Revolve's surface 1 its side.
    for (id, surface) in [(CLASSIC_EXTRUDE, 3), (CLASSIC_REVOLVE, 1)] {
        assert_eq!(check(id, surface, "Loop"), Ok(()), "{id}");
        let e = check(id, surface, "Loops").unwrap_err();
        assert!(e.contains("too complex"), "{id}: {e}");
    }
    // A cap draws the curves as they are, without cutting them.
    assert_eq!(check(CLASSIC_EXTRUDE, 1, "Loops"), Ok(()));
}

#[test]
fn maps_are_set_cleared_and_renamed_with_their_symbols() {
    let p = json!({"depth": 20});
    let map =
        |surface: usize, symbol: &str| SurfaceMap { surface, symbol: symbol.into(), x: 0.0, y: 0.0, scale_x: 100.0, scale_y: 100.0, rotation: 0.0 };
    let p = with_surface_map(&p, 4, Some(&map(4, "Mark")));
    let p = with_surface_map(&p, 2, Some(&map(2, "Corner")));
    let p = with_surface_map(&p, 4, Some(&map(4, "Corner")));
    // One map for a surface, in the order of the surfaces; the other parameters stay.
    assert_eq!(surface_maps(&p), vec![map(2, "Corner"), map(4, "Corner")]);
    assert_eq!(p["depth"], json!(20));
    assert_eq!(surface_maps(&with_surface_map(&p, 2, None)), vec![map(4, "Corner")]);
    // A file's maps: entries that are not valid and a surface's second map are left out.
    let loaded = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 1, "symbol": "Corner"}, {"surface": 0, "symbol": "Mark"}, 3]});
    assert_eq!(surface_maps(&loaded), vec![map(1, "Mark")]);
    // Renaming a symbol renames it in the maps of the effects that take them.
    let n = object(CLASSIC_EXTRUDE, json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]}));
    assert_eq!(super::super::graphic_symbols(&n), vec!["Mark".to_string()]);
    let renamed = super::super::with_symbol_renamed(&n, "Mark", "Logo", None).unwrap();
    assert_eq!(surface_maps(&renamed.appearance.effects[0].params)[0].symbol, "Logo");
    assert!(super::super::with_symbol_renamed(&n, "Corner", "Logo", None).is_none(), "nothing in the object names it");
    // Scale to Fit fills the surface: each side by its own scale when the art is square to it.
    assert_eq!(map(1, "Mark").fitting_scales(Rect::new(0.0, 0.0, 10.0, 10.0), (100.0, 50.0)), Some((1000.0, 500.0)));
    let turned = SurfaceMap { rotation: 90.0, ..map(1, "Mark") };
    assert_eq!(turned.fitting_scales(Rect::new(0.0, 0.0, 10.0, 20.0), (100.0, 50.0)), Some((500.0, 500.0)));
    let aslant = SurfaceMap { rotation: 45.0, ..map(1, "Mark") };
    let (sx, sy) = aslant.fitting_scales(Rect::new(0.0, 0.0, 10.0, 10.0), (100.0, 50.0)).unwrap();
    assert!((sx - sy).abs() < 1e-9 && (sx - 50.0 / (20.0 * 0.5f64.sqrt()) * 100.0).abs() < 1e-6, "{sx} {sy}");
    assert_eq!(map(1, "Mark").fitting_scales(Rect::new(0.0, 0.0, 0.0, 10.0), (100.0, 50.0)), None);
}
