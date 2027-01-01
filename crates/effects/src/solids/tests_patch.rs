use craft_geom::CubicBez;
use craft_geom::Shape;
use craft_geom::kurbo::{Line, ParamCurve, ParamCurveDeriv, ParamCurveNearest};
use vectorcraft_doc::color::{BlendMode, Color, Gradient, GradientPaint, Paint};

use super::super::super::triangle_map;
use super::*;

const SEAM: f64 = 0.75;
/// How far opaque art on its own goes past a face with that seam stroke.
const LAP: f64 = SEAM / 2.0 + SURFACE_LAP;

/// The corners of `r`, from its top left, clockwise on the page.
fn corners(r: Rect) -> Vec<Point> {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from).to_vec()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Add the face of `surface` with corners `page`, laid out at `uv`, with a map for each of its two
/// triangles.
fn add(edges: &mut Edges, surface: usize, at: (&[Point], &[Point]), outline: Option<&PathData>) -> usize {
    add_piece(edges, surface, at, outline, &[])
}

/// The same for the piece within `outline` of a face with those corners that was cut along `cuts`.
fn add_piece(edges: &mut Edges, surface: usize, (uv, page): (&[Point], &[Point]), outline: Option<&PathData>, cuts: &[FacetCut]) -> usize {
    let parts = [[0, 1, 2], [0, 2, 3]].into_iter().enumerate().map(|(number, corners)| {
        let [from, to] = [uv, page].map(|of| corners.map(|k: usize| of[k]));
        let map = triangle_map(&from, &to).unwrap();
        Part { number, uv: from.to_vec(), place: Place { map: Mapper::Affine(map), paint: map } }
    });
    edges.add_mapped(Face { surface, uv, page, outline, highlighted: false }, parts.collect(), cuts)
}

/// Faces of the surfaces given, each over one box of its unrolled surface and one of the page.
fn edges_of(faces: &[(usize, Rect, Rect)]) -> Edges {
    let mut edges = Edges::default();
    for (surface, uv, page) in faces {
        add(&mut edges, *surface, (&corners(*uv), &corners(*page)), None);
    }
    edges
}

const LEFT: Rect = Rect::new(0.0, 0.0, 10.0, 10.0);

/// [`LEFT`] and to its right a face of `surface`, 2 wide on the page and `width` on its surface.
fn pair(surface: usize, width: f64) -> Edges {
    edges_of(&[(0, LEFT, LEFT), (surface, Rect::new(10.0, 0.0, 10.0 + width, 10.0), Rect::new(10.0, 0.0, 12.0, 10.0))])
}

/// Opaque art with the contours `polygons`.
fn art(polygons: Vec<Vec<Point>>, rule: FillRule) -> Unrolled {
    let boxes: Vec<Rect> = polygons.iter().filter_map(|p| box_of(p)).collect();
    let bounds = boxes.iter().copied().reduce(|a, b| a.union(b)).unwrap();
    let paint = Paint::solid(Color::BLACK);
    Unrolled { polygons, boxes, bounds, rule, paint, opacity: 1.0, blend: BlendMode::Normal, place: Affine::IDENTITY }
}

fn plate(r: Rect) -> Unrolled {
    art(vec![corners(r)], FillRule::NonZero)
}

/// The laps of opaque art on its own, half a point past the diagonal of its face.
fn laps() -> Laps {
    Laps::of(SEAM, false)[0].with_diagonal(SURFACE_LAP)
}

fn patch_of(edges: &Edges, id: usize, part: Option<usize>) -> Patch {
    let [alone, under] = edges.patches(id, part, [Some(laps()), None], &mut PatchWork::default()).unwrap();
    assert!(under.is_none());
    alone.unwrap()
}

/// The part of `piece` on `patch`.
fn part_on(patch: &Patch, piece: &Unrolled) -> (BezPath, FillRule) {
    let Shown { path, rule, .. } = patch.art(piece, &mut PatchWork::default()).unwrap();
    (path.to_bezpath(), rule)
}

fn covers((path, rule): &(BezPath, FillRule), p: impl Into<Point>) -> bool {
    let winding = path.winding(p.into());
    if *rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 }
}

#[test]
fn the_art_past_an_edge_goes_through_the_map_of_the_next_face() {
    let edges = pair(0, 20.0);
    for (id, art, want) in [
        (0, (2.0, 10.5), (2.0, 10.05)),
        (0, (2.0, 18.0), (2.0, 10.8)),
        (0, (2.0, 25.0), (2.0, 10.0 + LAP)),
        (1, (9.5, 20.0), (9.5, 11.0)),
        (1, (2.0, 20.0), (10.0 - LAP, 11.0)),
    ] {
        let shown = part_on(&patch_of(&edges, id, None), &plate(Rect::new(art.0, 2.0, art.1, 8.0))).0.bounding_box();
        assert!(near(shown.x0, want.0) && near(shown.x1, want.1), "art from {} to {} beside face {id}: {shown:?}", art.0, art.1);
        assert!(near(shown.y0, 2.0) && near(shown.y1, 8.0), "{shown:?}");
    }
}

/// The distance from `p` to the convex `polygon`, 0 inside it.
fn distance(polygon: &[Point], p: Point) -> f64 {
    let sides = || polygon.iter().zip(polygon.iter().cycle().skip(1));
    if sides().all(|(a, b)| (*b - *a).cross(p - *a) >= 0.0) {
        return 0.0;
    }
    sides().map(|(a, b)| Line::new(*a, *b).nearest(p, 1e-9).distance_sq.sqrt()).fold(f64::INFINITY, f64::min)
}

/// On a mesh whose faces differ in size, slant and scale, one column and one row of them thinner than
/// the lap, each point of a patch shows what the face there has of a ring: nothing is off its place,
/// nothing is missing as far as the lap goes, and nothing goes far past a corner.
#[test]
fn a_patch_shows_what_the_faces_around_it_have() {
    let (columns, rows) = ([0.0, 6.0, 6.4, 12.0], [0.0, 5.0, 11.0, 11.5]);
    let at = |i: usize, j: usize| {
        let (x, y): (f64, f64) = (columns[i], rows[j]);
        (Point::new(10.0 * i as f64, 10.0 * j as f64), Point::new(x + 0.15 * y, y + 0.1 * x + 0.01 * x * y))
    };
    let faces = (0..9).map(|k| (k % 3, k / 3)).map(|(i, j)| [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
    let faces: Vec<(Vec<Point>, Vec<Point>)> = faces.map(|face| face.into_iter().unzip()).collect();
    let mut edges = Edges::default();
    faces.iter().for_each(|(uv, page)| {
        add(&mut edges, 0, (uv, page), None);
    });
    // Each triangle of the mesh on the page, with the map from there back to the surface.
    let half = |k: usize, of: &[Point]| if k == 0 { vec![of[0], of[1], of[2]] } else { vec![of[0], of[2], of[3]] };
    let triangles: Vec<(Vec<Point>, Affine)> =
        faces.iter().flat_map(|(uv, page)| [0, 1].map(|k| (half(k, page), triangle_map(&half(k, page), &half(k, uv)).unwrap()))).collect();
    let (outer, hole) = (Rect::new(4.0, 4.0, 27.0, 26.0), Rect::new(12.0, 7.0, 22.0, 19.0));
    let ring = art(vec![corners(outer), corners(hole)], FillRule::EvenOdd);
    let has = |p: Point| {
        let on = triangles.iter().find(|(page, _)| distance(page, p) == 0.0).map(|(_, back)| *back * p);
        on.is_some_and(|q| outer.contains(q) && !hole.contains(q))
    };
    for (id, part) in (0..9).flat_map(|id| [(id, None), (id, Some(0)), (id, Some(1))]) {
        let page = part.map_or_else(|| faces[id].1.clone(), |k| half(k, &faces[id].1));
        // The triangles of a face reach less far over each other.
        let least = if part.is_some() { SURFACE_LAP } else { LAP };
        let shown = part_on(&patch_of(&edges, id, part), &ring);
        let area = box_of(&page).unwrap().inflate(1.5, 1.5);
        let mut looked = 0;
        for (i, j) in (0..60).flat_map(|i| (0..60).map(move |j| (i, j))) {
            let step = |k: i32| (f64::from(k) + 0.41) / 60.0;
            let p = Point::new(area.x0 + area.width() * step(i), area.y0 + area.height() * step(j));
            let (shows, far) = (covers(&shown, p), distance(&page, p));
            assert!(!shows || has(p), "face {id}, part {part:?}: art off its place at {p:?}");
            assert!(shows || !has(p) || far > least - 1e-6, "face {id}, part {part:?}: no art at {p:?}, {far} away");
            // Two lines at the lap, at right angles at the most, meet no farther from a corner.
            assert!(!shows || far < LAP * std::f64::consts::SQRT_2 + 1e-6, "face {id}, part {part:?}: art at {p:?}, {far} away");
            looked += usize::from(shows);
        }
        assert!(looked > 20, "face {id}, part {part:?}: {looked} points with art");
    }
}

#[test]
fn a_patch_goes_as_far_as_the_edges_of_the_face_move() {
    for (seam, highlighted) in [(SEAM, false), (SEAM, true), (0.2, false), (0.0, false)] {
        for surface in [0, 1] {
            let page = corners(LEFT);
            let face = Face { surface: 0, uv: &page, page: &page, outline: None, highlighted };
            let edges = edges_of(&[(0, LEFT, LEFT), (surface, Rect::new(10.0, 0.0, 20.0, 10.0), Rect::new(10.0, 0.0, 20.0, 10.0))]);
            for (reach, laps) in edges.reach(face, seam).iter().zip(Laps::of(seam, highlighted)) {
                let lap = if surface == 0 { laps.own } else { laps.between };
                assert!(near(reach.past[1].lap, lap), "seam {seam}, highlight {highlighted}, surface {surface}: {} or {lap}", reach.past[1].lap);
            }
        }
    }
}

#[test]
fn only_art_with_an_edge_beside_a_face_at_another_scale_takes_a_patch() {
    // At 2.1 on the surface for 2 on the page the art of the strip is 0.04 off its place, and at 2.2
    // it is 0.08 off.
    for (width, off) in [(2.0, false), (2.1, false), (2.2, true), (20.0, true)] {
        let edges = pair(0, width);
        assert_eq!([0, 1].map(|id| edges.strips(id, laps()).is_some()), [off; 2], "2 on the page and {width} on the surface");
    }
    // Another surface, and a part of this one laid out elsewhere, have art of their own past the edge.
    let elsewhere = (0, Rect::new(-30.0, 0.0, -10.0, 10.0), Rect::new(10.0, 0.0, 12.0, 10.0));
    for edges in [pair(1, 20.0), edges_of(&[(0, LEFT, LEFT), elsewhere])] {
        assert!(edges.strips(0, laps()).is_none());
    }
    let strips = pair(0, 20.0).strips(0, laps()).unwrap();
    let area = strips.area;
    let takes = |piece: &Unrolled| strips.take(piece, &mut PatchWork::default());
    assert!(takes(&plate(Rect::new(2.0, 2.0, 12.0, 8.0))), "an end in the strip");
    assert!(!takes(&plate(area.inflate(1.0, 1.0))), "art over all of it");
    assert!(!takes(&plate(Rect::new(area.x1 + 1.0, 0.0, area.x1 + 2.0, 10.0))), "art past it");
    let clear = Unrolled { opacity: 0.5, ..plate(Rect::new(2.0, 2.0, 12.0, 8.0)) };
    assert!(!takes(&clear), "clear art");
    // A frame around all of it has its box over it, and no edge in it.
    let frame = art(vec![corners(area.inflate(2.0, 2.0)), corners(area.inflate(1.0, 1.0))], FillRule::EvenOdd);
    assert!(!takes(&frame), "a frame around it");
    let filled = Unrolled { paint: gradient(), ..plate(area.inflate(1.0, 1.0)) };
    let clear = Unrolled { opacity: 0.5, paint: gradient(), ..plate(filled.bounds) };
    let away = Unrolled { paint: gradient(), ..plate(Rect::new(area.x1 + 1.0, 0.0, area.x1 + 2.0, 10.0)) };
    assert_eq!([&filled, &clear, &away].map(takes), [true, false, false], "gradients opaque over, clear over and outside the area");
}

#[test]
fn a_part_of_the_surface_laid_out_elsewhere_has_its_own_art_in_the_patch() {
    let right = Rect::new(10.0, 0.0, 20.0, 10.0);
    let edges = edges_of(&[(0, LEFT, LEFT), (0, Rect::new(-10.0, 0.0, 0.0, 10.0), right)]);
    let patch = patch_of(&edges, 0, None);
    let [own, beyond] = [LEFT, Rect::new(-10.0, 0.0, -1.0, 10.0)].map(|r| part_on(&patch, &plate(r)).0.bounding_box());
    assert!(near(own.x0, 0.0) && near(own.x1, 10.0), "{own:?}");
    assert!(near(beyond.x0, 10.0) && near(beyond.x1, 10.0 + LAP), "{beyond:?}");
}

#[test]
fn over_another_surface_the_art_goes_on_as_far_as_the_seam() {
    let edges = pair(1, 20.0);
    for (end, at) in [(10.2, 10.2), (15.0, 10.0 + SEAM / 2.0)] {
        let shown = part_on(&patch_of(&edges, 0, None), &plate(Rect::new(2.0, 2.0, end, 8.0))).0.bounding_box();
        assert!(near(shown.x1, at), "art to {end}: {shown:?}");
    }
}

#[test]
fn a_patch_ends_at_the_curved_outline_of_the_next_face() {
    let page = corners(Rect::new(10.0, 0.0, 12.0, 10.0));
    // The top edge curves down from the corner they share: it is at y = 1.24 where x = 10.5.
    let outline = PathData::from_bezpath(&BezPath::from_svg("M10 0C10 1 11 2 12 2L12 10L10 10Z").unwrap());
    let mut edges = edges_of(&[(0, LEFT, LEFT)]);
    add(&mut edges, 0, (&corners(Rect::new(10.0, 0.0, 30.0, 10.0)), &page), Some(&outline));
    let whole = plate(Rect::new(0.0, 0.0, 30.0, 10.0));
    let hole = art(vec![corners(Rect::new(0.0, 0.0, 30.0, 10.0)), corners(Rect::new(8.0, 4.0, 14.0, 6.0))], FillRule::EvenOdd);
    for (piece, holed) in [(&whole, false), (&hole, true)] {
        let shown = part_on(&patch_of(&edges, 0, None), piece);
        assert_eq!([1.1, 1.4, 9.9].map(|y| covers(&shown, (10.5, y))), [false, true, true], "hole: {holed}");
        assert_eq!([9.9, 10.1, 10.3].map(|x| covers(&shown, (x, 5.0))), [!holed, !holed, !holed], "hole: {holed}");
        assert!(covers(&shown, (10.6, 5.0)) && !covers(&shown, (10.9, 5.0)) && covers(&shown, (5.0, 5.0)), "hole: {holed}");
    }
}

/// Two faces that share a curve that bends to the left of its chord.
fn curved_pair(surface: usize, left_first: bool) -> Edges {
    let outlines = ["M0 0L10 0C8 3 8 7 10 10L0 10Z", "M10 0L20 0L20 10L10 10C8 7 8 3 10 0Z"];
    let mut edges = Edges::default();
    let right = Rect::new(10.0, 0.0, 20.0, 10.0);
    let cells = [(0, LEFT, LEFT), (surface, Rect::new(10.0, 0.0, 30.0, 10.0), right)];
    let order = if left_first { [0, 1] } else { [1, 0] };
    for k in order {
        let (svg, (surface, uv, page)) = (outlines[k], cells[k]);
        let outline = PathData::from_bezpath(&BezPath::from_svg(svg).unwrap());
        add(&mut edges, surface, (&corners(uv), &corners(page)), Some(&outline));
    }
    edges
}

/// The patch reaches by `lap` from the shared curve at its middle and near both ends.
fn check_curved_lap(edges: &Edges, way: f64, lap: f64) {
    let curve = CubicBez::new((10.0, 0.0), (8.0, 3.0), (8.0, 7.0), (10.0, 10.0));
    let piece = plate(Rect::new(-5.0, -5.0, 35.0, 15.0));
    let shown = part_on(&patch_of(edges, 0, None), &piece);
    for t in [0.125, 0.5, 0.875] {
        let p = curve.eval(t);
        let along = curve.deriv().eval(t).to_vec2();
        let out = Vec2::new(along.y, -along.x) * (way / along.hypot());
        let covered = [-0.06, lap - 0.06, lap + 0.06].map(|d| covers(&shown, p + out * d));
        assert_eq!(covered, [true, true, false], "direction {way}, at {p:?}, lap {lap}");
    }
}

#[test]
fn a_patch_follows_a_shared_curve_on_either_side() {
    let edges = curved_pair(0, true);
    check_curved_lap(&edges, 1.0, LAP);
    check_curved_lap(&curved_pair(0, false), -1.0, LAP);
    let mut work = PatchWork { sweeps: MAX_PATCH_SWEEPS, ..PatchWork::default() };
    assert!(edges.patch(0, None, laps(), &mut work).is_none(), "the outline stroke exceeds the sweep budget");
}

#[test]
fn a_patch_follows_a_shared_curve_at_the_lap_between_surfaces() {
    check_curved_lap(&curved_pair(1, true), 1.0, SEAM / 2.0);
}

#[test]
fn a_strip_search_reaches_past_an_outward_curve() {
    let edges = curved_pair(0, true);
    let laps = Laps { own: 0.01, between: 0.0, diagonal: 0.0 };
    assert!(edges.strips(0, laps).is_none(), "the map on the left drifts less than the tolerance");
    let area = edges.strips(1, laps).unwrap().area;
    let reach = (4.0 * laps.own + 2.0) / 0.5;
    assert!(near(area.x0, 10.0 - reach) && near(area.x1, 30.0 + reach), "{area:?}");
}

/// [`LEFT`] and the same to its right, the two pieces of a face that was cut along `cuts`.
fn pieces(cuts: &[FacetCut]) -> Edges {
    let whole = corners(Rect::new(0.0, 0.0, 20.0, 10.0));
    let mut edges = Edges::default();
    for half in [LEFT, Rect::new(10.0, 0.0, 20.0, 10.0)] {
        add_piece(&mut edges, 0, (&whole, &whole), Some(&shapes::rectangle(half)), cuts);
    }
    edges
}

/// The cut between those pieces, with a wall from `top` to `bottom` that ends on the line from there to
/// the point of `tips`.
fn cut_at(top: f64, bottom: f64, tips: [(f64, f64); 2]) -> FacetCut {
    let [from, top, bottom, to] = [0.0, top, bottom, 10.0].map(|y| Point::new(10.0, y));
    FacetCut { line: [from, to], wall: [top, bottom], ends: [[top, tips[0].into()], [tips[1].into(), bottom]] }
}

/// The patch of a piece goes around a wall that covers the middle of the cut: it holds what lies past
/// either end of the wall, and what lies past both of them once. An even-odd rule would leave a hole
/// where two of its parts overlap.
#[test]
fn a_patch_goes_around_both_ends_of_a_wall() {
    // The wall narrows to a tip 0.5 past the cut.
    let edges = pieces(&[cut_at(4.0, 6.0, [(10.5, 5.0); 2])]);
    let whole = art(vec![corners(Rect::new(-5.0, -5.0, 25.0, 15.0))], FillRule::EvenOdd);
    let past_cut = |id: usize, points: &[(f64, f64, bool)]| {
        let shown = part_on(&patch_of(&edges, id, None), &whole);
        for &(x, y, want) in points {
            assert_eq!(covers(&shown, (x, y)), want, "piece {id} at {x}, {y}");
        }
    };
    let beside = [(10.05, 4.5, false), (10.05, 5.5, false), (10.3, 5.0, false), (10.3, 4.2, true), (10.3, 5.8, true), (10.7, 5.0, true)];
    past_cut(0, &beside);
    past_cut(0, &[(9.95, 5.0, true), (10.85, 2.0, true), (10.9, 2.0, false), (10.85, 8.0, true), (10.9, 8.0, false)]);
    // On the other side of the cut the lines at the two ends run apart.
    past_cut(
        1,
        &[(10.05, 5.0, true), (9.95, 5.0, false), (9.7, 3.6, false), (9.7, 3.2, true), (9.7, 6.4, false), (9.7, 6.8, true), (9.1, 1.0, false)],
    );
}

fn gradient() -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))
}

/// A gradient is placed as on the face it lies on, like the shape it fills.
#[test]
fn a_gradient_past_an_edge_is_placed_as_on_the_next_face() {
    let filled = |paint: Paint| Unrolled { paint, ..plate(Rect::new(2.0, 2.0, 22.0, 8.0)) };
    let tints = |width: f64, paint: Paint| patch_of(&pair(0, width), 0, None).art(&filled(paint), &mut PatchWork::default()).unwrap().tints;
    // The next face shows 20 of the surface on 2 of the page, in two triangles.
    let past = tints(20.0, gradient());
    assert_eq!(past.len(), 2);
    for Tint { path, map, .. } in &past {
        assert!((*map * Point::new(12.0, 5.0)).distance(Point::new(10.2, 5.0)) < 1e-9, "{map:?}");
        let bounds = path.bounds().unwrap();
        assert!(bounds.x0 > 10.0 - 1e-9 && near(bounds.x1, 10.0 + LAP), "{bounds:?}");
    }
    for (name, tints) in [("a solid color", tints(20.0, Paint::solid(Color::BLACK))), ("a face at the same scale", tints(2.0, gradient()))] {
        assert!(tints.is_empty(), "{name}: {}", tints.len());
    }
}

/// A tint fits only within its own allowance and the combined limit for paint copies.
#[test]
fn a_copy_of_a_gradient_that_does_not_fit_is_left_out_and_not_counted() {
    let (paint, bytes) = (gradient(), paint_bytes(&gradient()));
    for (paints, others, fits) in [
        (0, 100, true),
        (MAX_PATCH_PAINTS - bytes, MAX_PAINT_COPIES - MAX_PATCH_PAINTS, true),
        (MAX_PATCH_PAINTS - bytes, MAX_PAINT_COPIES - MAX_PATCH_PAINTS + 1, false),
        (MAX_PATCH_PAINTS - bytes + 1, 0, false),
        (0, MAX_PAINT_COPIES - bytes + 1, false),
    ] {
        let mut work = PatchWork { paints, ..PatchWork::default() };
        assert_eq!(work.copy(&paint, others), fits, "{paints} for tints, {others} on faces");
        let more = if fits { bytes } else { 0 };
        assert_eq!(work.paints, paints + more);
    }
}

/// A face seen edge-on lies between two others without taking any of the page.
#[test]
fn a_patch_goes_on_past_a_face_seen_edge_on() {
    let mut edges = edges_of(&[(0, LEFT, LEFT)]);
    let line = [(10.0, 0.0), (10.0, 0.0), (10.0, 10.0), (10.0, 10.0)].map(Point::from);
    let uv = corners(Rect::new(10.0, 0.0, 20.0, 10.0));
    edges.add_mapped(Face { surface: 0, uv: &uv, page: &line, outline: None, highlighted: false }, vec![], &[]);
    let right = Rect::new(10.0, 0.0, 20.0, 10.0);
    add(&mut edges, 0, (&corners(Rect::new(20.0, 0.0, 30.0, 10.0)), &corners(right)), None);
    let shown = part_on(&patch_of(&edges, 0, None), &plate(Rect::new(2.0, 2.0, 20.5, 8.0))).0.bounding_box();
    assert!(near(shown.x1, 10.5), "{shown:?}");
}

#[test]
fn a_patch_without_a_map_for_each_face_or_past_its_limits_is_left_out() {
    let patches = |edges: &Edges, work: &mut PatchWork| edges.patches(0, None, [Some(laps()), None], work).is_some();
    let edges = pair(0, 20.0);
    assert!(patches(&edges, &mut PatchWork::default()));
    assert!(!patches(&edges, &mut PatchWork { steps: MAX_PATCH_STEPS, ..PatchWork::default() }), "past the steps");
    // A next face that was added without maps, one that is not convex, and more than a patch takes.
    let mut bare = edges_of(&[(0, LEFT, LEFT)]);
    let page = corners(Rect::new(10.0, 0.0, 12.0, 10.0));
    bare.add(Face { surface: 0, uv: &page, page: &page, outline: None, highlighted: false });
    let mut notched = edges_of(&[(0, LEFT, LEFT)]);
    let page = [(10.0, 0.0), (20.0, 0.0), (13.0, 3.0), (10.0, 10.0)].map(Point::from);
    add(&mut notched, 0, (&page, &page), None);
    let thin = |k: u32| {
        let (x, u) = (10.0 + 0.01 * f64::from(k), 10.0 + 0.1 * f64::from(k));
        (0, Rect::new(u, 0.0, u + 0.1, 10.0), Rect::new(x, 0.0, x + 0.01, 10.0))
    };
    let many: Vec<(usize, Rect, Rect)> = std::iter::once((0, LEFT, LEFT)).chain((0..90).map(thin)).collect();
    // Walls 0.2 long, 0.5 from one to the next, along one cut.
    let walls = |count: u32| -> Vec<FacetCut> {
        let wall = |k: u32| {
            let y = 0.5 * f64::from(k) + 0.1;
            cut_at(y, y + 0.2, [(11.0, y), (11.0, y + 0.2)])
        };
        (0..count).map(wall).collect()
    };
    assert!(patches(&pieces(&walls(16)), &mut PatchWork::default()), "as many walls as a patch goes around");
    for (name, edges) in [("without maps", bare), ("not convex", notched), ("too many", edges_of(&many)), ("too many walls", pieces(&walls(17)))] {
        assert!(!patches(&edges, &mut PatchWork::default()), "{name}");
    }

    // One piece past the limits leaves out all of them, and a piece without a number has no part.
    let (patch, piece) = (patch_of(&edges, 0, None), plate(Rect::new(2.0, 2.0, 12.0, 8.0)));
    let parts = |mut work: PatchWork| patched([Some(&patch), None], [(&piece, Some(0)), (&piece, None), (&piece, Some(1))].into_iter(), &mut work);
    assert_eq!(parts(PatchWork::default()).unwrap().iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, false]);
    for full in [PatchWork { cuts: MAX_PATCH_CUTS, ..PatchWork::default() }, PatchWork { points: MAX_PATCH_POINTS, ..PatchWork::default() }] {
        assert!(parts(full.clone()).is_none(), "{full:?}");
    }
    let strips = edges.strips(0, laps()).unwrap();
    assert!(!strips.take(&piece, &mut PatchWork { cuts: MAX_PATCH_CUTS, ..PatchWork::default() }), "nothing left to look with");
    // A ring cut at a side of a face is swept once, within the limit.
    let ring = art(vec![corners(Rect::new(-2.0, -2.0, 30.0, 12.0)), corners(Rect::new(-1.0, 3.0, 29.0, 7.0))], FillRule::EvenOdd);
    assert!(patch.art(&ring, &mut PatchWork::default()).is_some());
    assert!(patch.art(&ring, &mut PatchWork { sweeps: MAX_PATCH_SWEEPS, ..PatchWork::default() }).is_none(), "past the sweeps");
}
