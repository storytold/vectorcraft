use std::ops::Deref;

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

/// Mapped faces and the geometry used to measure their reaches.
#[derive(Default)]
struct TestEdges {
    edges: Edges,
    inputs: Vec<TestFace>,
}

struct TestFace {
    surface: usize,
    uv: Vec<Point>,
    page: Vec<Point>,
    outline: Option<PathData>,
}

impl Deref for TestEdges {
    type Target = Edges;

    fn deref(&self) -> &Edges {
        &self.edges
    }
}

impl TestEdges {
    fn remember(&mut self, face: Face<'_>) {
        self.inputs.push(TestFace { surface: face.surface, uv: face.uv.to_vec(), page: face.page.to_vec(), outline: face.outline.cloned() });
    }

    fn add(&mut self, face: Face<'_>) {
        self.remember(face);
        self.edges.add(face);
    }

    fn add_mapped(&mut self, face: Face<'_>, parts: Vec<Part>, cuts: &[FacetCut]) -> usize {
        self.remember(face);
        self.edges.add_mapped(face, parts, cuts)
    }

    fn reaches(&self, id: usize, seam: f64, highlighted: bool) -> [Reach; 2] {
        let TestFace { surface, uv, page, outline } = &self.inputs[id];
        self.reach(Face { surface: *surface, uv, page, outline: outline.as_ref(), highlighted }, seam)
    }

    fn patch_at(&self, id: usize, part: Option<usize>, work: &mut PatchWork) -> Option<Patch> {
        self.patch(id, part, laps(&self.reaches(id, SEAM, false)), work)
    }

    fn strips_at(&self, id: usize) -> Option<Strips> {
        self.strips(id, laps(&self.reaches(id, SEAM, false)))
    }
}

/// Add the face of `surface` with corners `page`, laid out at `uv`, with a map for each of its two
/// triangles.
fn add(edges: &mut TestEdges, surface: usize, at: (&[Point], &[Point]), outline: Option<&PathData>) -> usize {
    add_piece(edges, surface, at, outline, &[])
}

/// The same for the piece within `outline` of a face with those corners that was cut along `cuts`.
fn add_piece(edges: &mut TestEdges, surface: usize, (uv, page): (&[Point], &[Point]), outline: Option<&PathData>, cuts: &[FacetCut]) -> usize {
    let parts = [[0, 1, 2], [0, 2, 3]].into_iter().enumerate().map(|(number, corners)| {
        let [from, to] = [uv, page].map(|of| corners.map(|k: usize| of[k]));
        let map = triangle_map(&from, &to).unwrap();
        Part { number, uv: from.to_vec(), place: Place { map: Mapper::Affine(map), paint: map } }
    });
    edges.add_mapped(Face { surface, uv, page, outline, highlighted: false }, parts.collect(), cuts)
}

/// Faces of the surfaces given, each over one box of its unrolled surface and one of the page.
fn edges_of(faces: &[(usize, Rect, Rect)]) -> TestEdges {
    let mut edges = TestEdges::default();
    for (surface, uv, page) in faces {
        add(&mut edges, *surface, (&corners(*uv), &corners(*page)), None);
    }
    edges
}

const LEFT: Rect = Rect::new(0.0, 0.0, 10.0, 10.0);

/// [`LEFT`] and to its right a face of `surface`, 2 wide on the page and `width` on its surface.
fn pair(surface: usize, width: f64) -> TestEdges {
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
fn laps(reaching: &[Reach; 2]) -> Laps<'_> {
    Laps::of(SEAM, false, reaching)[0].with_diagonal(SURFACE_LAP)
}

fn patch_of(edges: &TestEdges, id: usize, part: Option<usize>) -> Patch {
    let [alone, under] = edges.patches(id, part, [Some(laps(&edges.reaches(id, SEAM, false))), None], &mut PatchWork::default()).unwrap();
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
    let mut edges = TestEdges::default();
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
        // Past each side a patch goes as far as the face reaches there, and past one at the outline of
        // the mesh as far as the seam stroke. The triangles of a face reach less far over each other.
        let reaching = edges.reaches(id, SEAM, false);
        let past = sides(&faces[id].1).map(|[a, b]| reaching[0].past_edge(edge_key(a, b).unwrap()).unwrap());
        let (least, most) = past.fold((if part.is_some() { SURFACE_LAP } else { LAP }, 0.0f64), |(least, most), lap| (least.min(lap), most.max(lap)));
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
            assert!(!shows || far < most * std::f64::consts::SQRT_2 + 1e-6, "face {id}, part {part:?}: art at {p:?}, {far} away");
            looked += usize::from(shows);
        }
        assert!(looked > 20, "face {id}, part {part:?}: {looked} points with art");
    }
}

#[test]
fn a_patch_goes_as_far_as_the_edges_of_the_face_move() {
    let right = Rect::new(10.0, 0.0, 20.0, 10.0);
    for (seam, highlighted) in [(SEAM, false), (SEAM, true), (0.2, false), (0.0, false)] {
        for (surface, width) in [0, 1].into_iter().flat_map(|surface| [10.0, 1.0, 0.3].map(|width| (surface, width))) {
            let left = Rect::new(10.0 - width, 0.0, 10.0, 10.0);
            let page = corners(left);
            let edges = edges_of(&[(0, left, left), (surface, right, right)]);
            let reaching = edges.reaches(0, seam, highlighted);
            for (reach, laps) in reaching.iter().zip(Laps::of(seam, highlighted, &reaching)) {
                let edge = edge_key(page[1], page[2]);
                let (laps, moved) = (laps.at(edge, laps.middle(width)), reach.past[1].lap);
                let lap = if surface == 0 { laps.own } else { laps.between };
                let case = format!("{width} wide, seam {seam}, highlight {highlighted}, surface {surface}");
                assert!(moved > 0.0 && near(lap, moved), "{case}: {moved} or {lap}");
            }
        }
    }
    let thin = (0, Rect::new(10.0, 0.0, 20.0, 10.0), Rect::new(10.0, 0.0, 10.2, 10.0));
    let beyond = (0, Rect::new(20.0, 0.0, 30.0, 10.0), Rect::new(10.2, 0.0, 20.2, 10.0));
    let whole = plate(Rect::new(-2.0, -2.0, 32.0, 12.0));
    for (neighbors, end) in [(&[thin, beyond][..], 10.375), (&[][..], 10.0)] {
        let faces: Vec<_> = std::iter::once((0, LEFT, LEFT)).chain(neighbors.iter().copied()).collect();
        let edges = edges_of(&faces);
        let [reach, _] = edges.reaches(0, SEAM, false);
        let moved = box_of(&reach.page.unwrap()).unwrap();
        let shown = part_on(&patch_of(&edges, 0, None), &whole).0.bounding_box();
        assert!(near(moved.x1, end) && near(shown.x1, end), "{moved:?}, {shown:?}");
        assert!(near(shown.y0, 0.0) && near(shown.y1, 10.0), "{shown:?}");
    }
}

/// A thin face goes half its width past its long sides, and farther past its short ones.
#[test]
fn a_patch_goes_past_each_side_by_how_far_the_face_goes_on_from_there() {
    let thin = Rect::new(0.0, 0.0, 10.0, 1.0);
    let edges = edges_of(&[
        (0, thin, thin),
        (0, thin + Vec2::new(10.0, 0.0), thin + Vec2::new(10.0, 0.0)),
        (0, LEFT + Vec2::new(0.0, 1.0), LEFT + Vec2::new(0.0, 1.0)),
    ]);
    let shown = part_on(&patch_of(&edges, 0, None), &plate(Rect::new(-5.0, -5.0, 30.0, 30.0)));
    for (x, y, want) in [(10.0 + LAP - 0.01, 0.5, true), (10.0 + LAP + 0.01, 0.5, false), (5.0, 1.49, true), (5.0, 1.51, false)] {
        assert_eq!(covers(&shown, (x, y)), want, "at {x}, {y}");
    }
}

#[test]
fn only_art_with_an_edge_beside_a_face_at_another_scale_takes_a_patch() {
    // At 2.1 on the surface for 2 on the page the art of the strip is 0.04 off its place, and at 2.2
    // it is 0.08 off.
    for (width, off) in [(2.0, false), (2.1, false), (2.2, true), (20.0, true)] {
        let edges = pair(0, width);
        assert_eq!([0, 1].map(|id| edges.strips_at(id).is_some()), [off; 2], "2 on the page and {width} on the surface");
    }
    // Over another surface the art of the face goes on. Beside a part of this one that is laid out elsewhere,
    // 2 on the page for 20 on the surface, all opaque art on the face, on that part and within the strip
    // past it takes a patch.
    assert!(pair(1, 20.0).strips_at(0).is_none());
    let elsewhere = Rect::new(-30.0, 0.0, -10.0, 10.0);
    let strips = edges_of(&[(0, LEFT, LEFT), (0, elsewhere, Rect::new(10.0, 0.0, 12.0, 10.0))]).strips_at(0).unwrap();
    let (past, away) = (Rect::new(-50.0, 0.0, -40.0, 10.0), Rect::new(90.0, 0.0, 95.0, 10.0));
    for (r, takes) in [(LEFT, true), (elsewhere, true), (past, true), (elsewhere.inflate(500.0, 500.0), true), (away, false)] {
        assert_eq!(strips.take(&plate(r), &mut PatchWork::default()), takes, "{r:?}");
    }
    let strips = pair(0, 20.0).strips_at(0).unwrap();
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
    let fitted = Unrolled { paint: fitted_gradient(), ..plate(filled.bounds) };
    assert!(!takes(&fitted), "a gradient without a place over all of it");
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

/// Three faces, one over the other, and to the right of them those at the outline of the solid: a row of
/// triangles that show 30 of the surface on the 0.1 to 0.2 from x = 10 to the outline, which bends at
/// y = 2.5, or one face with four corners beside each.
fn beside_the_outline(triangles: bool) -> TestEdges {
    let left = [0.0, -5.0, 5.0].map(|y| Rect::new(0.0, y, 10.0, y + 5.0));
    let mut edges = edges_of(&left.map(|r| (0, r, r)));
    if !triangles {
        left.iter().for_each(|r| {
            let [uv, page] = [40.0, 10.1].map(|x| corners(Rect::new(10.0, r.y0, x, r.y1)));
            add(&mut edges, 0, (&uv, &page), None);
        });
        return edges;
    }
    let (inner, outer) = ([-5.0, 0.0, 5.0, 10.0].map(|y| (10.0, y)), [(10.1, -2.5), (10.2, 2.5), (10.1, 7.5)]);
    let across = (0..3).map(|k| [inner[k], outer[k], inner[k + 1]]);
    for page in across.chain((0..2).map(|k| [inner[k + 1], outer[k], outer[k + 1]])) {
        let page = page.map(Point::from);
        let uv = page.map(|p| Point::new(if p.x > 10.0 { 40.0 } else { 10.0 }, p.y));
        let map = triangle_map(&uv, &page).unwrap();
        let part = Part { number: 0, uv: uv.to_vec(), place: Place { map: Mapper::Affine(map), paint: map } };
        edges.add_mapped(Face { surface: 0, uv: &uv, page: &page, outline: None, highlighted: false }, vec![part], &[]);
    }
    edges
}

/// The seam strokes of triangles at the outline go past it. A patch covers them as far as the face with
/// its edges moved out does, with the art placed as on that face. No two of its parts overlap there: an
/// even-odd rule would leave a hole.
#[test]
fn past_the_outline_a_patch_covers_what_the_face_with_its_edges_moved_out_does() {
    let page = corners(Rect::new(0.0, 0.0, 10.0, 5.0));
    let turned: Vec<Point> = page.iter().rev().copied().collect();
    let patch = |edges: &Edges, page: &[Point], work: &mut PatchWork| {
        let reaching = edges.reach(Face { surface: 0, uv: page, page, outline: None, highlighted: false }, SEAM);
        edges.patches(0, None, [Some(laps(&reaching)), None], work).and_then(|[patch, _]| patch)
    };
    let shown = |edges: &Edges, page: &[Point], piece: &Unrolled| part_on(&patch(edges, page, &mut PatchWork::default()).unwrap(), piece);
    let whole = art(vec![corners(Rect::new(-50.0, -50.0, 90.0, 60.0))], FillRule::EvenOdd);
    let edges = beside_the_outline(true);
    for (order, page) in [("one way", &page), ("the other way", &turned)] {
        let over = shown(&edges, page, &whole);
        for y in (0..40).map(|k| 0.52 + 0.1 * f64::from(k)) {
            let ends = (0..100).map(|k| 9.9 + 0.00501 * f64::from(k)).filter(|x| !covers(&over, (*x, y))).fold(f64::INFINITY, f64::min);
            assert!((ends - (10.0 + SEAM / 2.0)).abs() < 0.006, "corners {order} around: at y = {y} the art ends at {ends}");
        }
    }
    // The art ends at 10.25 on the face and, at the scale of the triangles, just past their first edge.
    let short = shown(&edges, &page, &plate(Rect::new(0.0, 0.0, 10.25, 5.0)));
    let at = [9.99, 10.01, 10.19, 10.24, 10.26].map(|x| covers(&short, (x, 2.5)));
    assert_eq!(at, [true, false, false, true, false], "the end of the art");
    // Without the moved edges, and past a face with four corners, a patch ends at the outline.
    let fours = shown(&beside_the_outline(false), &page, &whole);
    let mut reaching = edges.reaches(0, SEAM, false);
    reaching[0].page = None;
    let without_outline = |work: &mut PatchWork| edges.patch(0, None, laps(&reaching), work);
    let unmoved = part_on(&without_outline(&mut PatchWork::default()).unwrap(), &whole);
    for (name, shown, end) in [("not moved", unmoved, 10.2), ("four corners", fours, 10.1)] {
        assert_eq!([-0.01, 0.01].map(|x| covers(&shown, (end + x, 2.5))), [true, false], "{name}");
    }
    // The parts past the outline take steps of their own.
    let (mut ends, mut goes_on) = (PatchWork::default(), PatchWork::default());
    assert!(without_outline(&mut ends).is_some() && patch(&edges, &page, &mut goes_on).is_some());
    for (steps, fits) in [(ends.steps, false), (goes_on.steps, true)] {
        let mut work = PatchWork { steps: MAX_PATCH_STEPS - steps, ..PatchWork::default() };
        assert_eq!(patch(&edges, &page, &mut work).is_some(), fits, "room for {steps} steps");
    }
}

/// What is left of a polygon outside another one falls into parts that do not overlap.
#[test]
fn a_polygon_outside_another_one_falls_into_parts() {
    let area = |parts: &[Vec<Point>]| parts.iter().map(|part| turn(part) / 2.0).sum::<f64>();
    let whole = corners(LEFT);
    for (name, other, count, left) in [
        ("in its middle", Rect::new(2.0, 2.0, 5.0, 5.0), 4, 91.0),
        ("over a corner", Rect::new(8.0, 8.0, 12.0, 12.0), 2, 96.0),
        ("over all of it", Rect::new(-1.0, -1.0, 11.0, 11.0), 0, 0.0),
        ("beside it", Rect::new(10.0, 0.0, 20.0, 10.0), 1, 100.0),
    ] {
        let parts = outside(whole.clone(), &corners(other));
        assert_eq!(parts.len(), count, "{name}: {parts:?}");
        assert!(near(area(&parts), left), "{name}: {parts:?}");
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
fn curved_pair(surface: usize, left_first: bool) -> TestEdges {
    let outlines = ["M0 0L10 0C8 3 8 7 10 10L0 10Z", "M10 0L20 0L20 10L10 10C8 7 8 3 10 0Z"];
    let mut edges = TestEdges::default();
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
fn check_curved_lap(edges: &TestEdges, way: f64, lap: f64) {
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
    assert!(edges.patch_at(0, None, &mut work).is_none(), "the outline stroke exceeds the sweep budget");
}

#[test]
fn a_patch_follows_a_shared_curve_at_the_lap_between_surfaces() {
    check_curved_lap(&curved_pair(1, true), 1.0, SEAM / 2.0);
}

#[test]
fn a_strip_search_reaches_past_an_outward_curve() {
    let edges = curved_pair(0, true);
    let strips = |id| edges.strips(id, Laps::of(0.02, true, &edges.reaches(id, 0.02, true))[0]);
    assert!(strips(0).is_none(), "the map on the left drifts less than the tolerance");
    let area = strips(1).unwrap().area;
    let reach = (4.0 * 0.01 + 2.0) / 0.5;
    assert!(near(area.x0, 10.0 - reach) && near(area.x1, 30.0 + reach), "{area:?}");
}

/// [`LEFT`] and the same to its right, the two pieces of a face that was cut along `cuts`.
fn pieces(cuts: &[FacetCut]) -> TestEdges {
    let whole = corners(Rect::new(0.0, 0.0, 20.0, 10.0));
    let mut edges = TestEdges::default();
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

/// Past the outline, as beside it, no part of a patch lies behind a wall or over a face.
#[test]
fn past_the_outline_a_patch_goes_around_walls_and_faces() {
    let (face, grown) = (corners(LEFT), corners(Rect::new(0.0, 0.0, 11.0, 10.0)));
    let limits = around(&face, [LAP; 4].into_iter());
    // The area beside the face, with faces 0.1 × 0.05 in size there.
    let area = |faces: u32, walls: Vec<Wall>| {
        let small = (0..faces).map(|k| 0.1 * f64::from(k)).map(|y| Rect::new(10.2, y, 10.3, y + 0.05));
        let all: Vec<(usize, Rect, Rect)> = std::iter::once(LEFT).chain(small).map(|r| (0, r, r)).collect();
        let walk = Walk { faces: (0..all.len()).collect(), walls, open: true };
        let parts = edges_of(&all).past_outline(&grown, &limits, &walk, &mut PatchWork::default())?;
        Some(parts.iter().map(|part| turn(part) / 2.0).sum::<f64>())
    };
    // The wall covers a triangle 2 long and 0.5 deep.
    let wall = Wall::new(&cut_at(4.0, 6.0, [(10.5, 5.0); 2])).and_then(|wall| wall.beside(&face)).unwrap();
    for (name, faces, walls, want) in [("nothing", 0, vec![], 8.75), ("a wall", 0, vec![wall], 8.25), ("ten faces", 10, vec![], 8.7)] {
        let left = area(faces, walls);
        assert!(left.is_some_and(|left| near(left, want)), "beside {name}: {left:?}");
    }
    assert_eq!(area(90, vec![]), None, "more parts than a patch has");
}

/// A gradient that is fitted to each part that it fills.
fn fitted_gradient() -> Paint {
    Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))
}

/// A gradient that goes from left to right from 2 to 22.
fn gradient() -> Paint {
    let mut gradient = GradientPaint::new(Gradient::default());
    gradient.pin(Rect::new(2.0, 2.0, 22.0, 8.0));
    Paint::Gradient(Box::new(gradient))
}

/// What shows of a plate from `from` to 22 filled with `paint` on the left face and past its edge, where
/// the next face shows `width` of the surface on 2 of the page, in two triangles.
fn filled_plate((from, width): (f64, f64), paint: Paint, work: &mut PatchWork) -> Shown {
    let piece = Unrolled { paint, ..plate(Rect::new(from, 2.0, 22.0, 8.0)) };
    patch_of(&pair(0, width), 0, None).art(&piece, work).unwrap()
}

/// A gradient is placed as on the face it lies on, like the shape it fills. The one placed as on the
/// patch's own face ends under that one.
#[test]
fn a_gradient_past_an_edge_is_placed_as_on_the_next_face() {
    let shown = |from: f64, width: f64, paint: Paint| filled_plate((from, width), paint, &mut PatchWork::default());
    let past = shown(2.0, 20.0, gradient());
    assert!(near(past.path.bounds().unwrap().x1, 10.0 + LAP / 2.0), "{:?}", past.path.bounds());
    assert_eq!(past.tints.len(), 2);
    for Tint { path, map, .. } in &past.tints {
        assert!((*map * Point::new(12.0, 5.0)).distance(Point::new(10.2, 5.0)) < 1e-9, "{map:?}");
        let bounds = path.bounds().unwrap();
        assert!(bounds.x0 > 10.0 - 1e-9 && near(bounds.x1, 10.0 + LAP), "{bounds:?}");
    }
    for (name, width, paint) in [
        ("a solid color", 20.0, Paint::solid(Color::BLACK)),
        ("a gradient without a place", 20.0, fitted_gradient()),
        ("a face at the same scale", 2.0, gradient()),
    ] {
        let whole = shown(2.0, width, paint);
        assert!(whole.tints.is_empty(), "{name}");
        assert!(near(whole.path.bounds().unwrap().x1, 10.0 + LAP), "{name}: {:?}", whole.path.bounds());
    }
    // 15 on the surface is 10.5 on the page, past the half of the strip that the left face's own takes.
    let far: Vec<Rect> = shown(15.0, 20.0, gradient()).parts(Affine::IDENTITY).map(|(path, ..)| path.bounds().unwrap()).collect();
    assert_eq!(far.len(), 2, "the two tints");
    assert!(far.iter().all(|bounds| near(bounds.x0, 10.5)), "{far:?}");
    assert!(shown(21.0, 20.0, gradient()).is_empty(), "past the strip");
}

/// The tints of an object have an allowance of their own. Where one does not fit, the gradient placed as
/// on the patch's own face goes as far as the strip.
#[test]
fn a_tint_that_does_not_fit_is_left_out_and_not_counted() {
    let bytes = paint_bytes(&gradient());
    for (room, copies, reach) in [(0, 0, LAP), (bytes, 1, LAP), (2 * bytes - 1, 1, LAP), (2 * bytes, 2, LAP / 2.0)] {
        let mut work = PatchWork { paints: MAX_PATCH_PAINTS - room, ..PatchWork::default() };
        let shown = filled_plate((2.0, 20.0), gradient(), &mut work);
        assert_eq!(shown.tints.len(), copies, "room for {room}");
        assert_eq!(work.paints, MAX_PATCH_PAINTS - room + copies * bytes, "room for {room}");
        assert!(near(shown.path.bounds().unwrap().x1, 10.0 + reach), "room for {room}: {:?}", shown.path.bounds());
    }
}

/// A face seen almost edge-on lies between two others. It is wider than the rounding of its corners, or
/// too narrow to take art. Art that goes on past it shows in the strip, and art that ends in its middle,
/// far from both of the others, does not.
#[test]
fn a_patch_goes_on_past_a_face_seen_almost_edge_on() {
    for thin in [1e-4, 1e-11] {
        let (between, right) = (Rect::new(10.0, 0.0, 10.0 + thin, 10.0), Rect::new(10.0 + thin, 0.0, 20.0, 10.0));
        let edges = edges_of(&[(0, LEFT, LEFT), (0, Rect::new(10.0, 0.0, 50.0, 10.0), between), (0, Rect::new(50.0, 0.0, 60.0, 10.0), right)]);
        let strips = edges.strips_at(0).expect("the art on the thin face is off its place");
        for (end, want) in [(51.0, 10.375), (30.0, 10.0 + thin / 2.0)] {
            let piece = plate(Rect::new(2.0, 2.0, end, 8.0));
            assert!(strips.take(&piece, &mut PatchWork::default()), "art that ends at {end} beside {thin}");
            let shown = part_on(&patch_of(&edges, 0, None), &piece).0.bounding_box();
            assert!(near(shown.x1, want), "art that ends at {end} beside {thin}: {shown:?}");
        }
    }
}

#[test]
fn a_patch_without_a_map_for_each_face_or_past_its_limits_is_left_out() {
    let patches = |edges: &TestEdges, work: &mut PatchWork| edges.patch_at(0, None, work).is_some();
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
    let reflected = |k| {
        let (surface, uv, page) = thin(k);
        let flip = |r: Rect| Rect::new(10.0 - r.x1, r.y0, 10.0 - r.x0, r.y1);
        (surface, flip(uv), flip(page))
    };
    let many: Vec<_> = std::iter::once((0, LEFT, LEFT)).chain((0..90).map(thin)).chain((0..90).map(reflected)).collect();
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

    let mut overflow = edges_of(&[(0, LEFT, LEFT)]);
    let right = corners(Rect::new(10.0, 0.0, 12.0, 10.0));
    // None of these 17 walls reaches the strip beside the first face.
    let outside = vec![cut_at(40.0, 40.2, [(11.0, 40.0), (11.0, 40.2)]); 17];
    let id = add_piece(&mut overflow, 0, (&right, &right), None, &outside);
    assert!(overflow.strips_at(0).is_some());
    assert!(!patches(&overflow, &mut PatchWork::default()), "a patch cannot go over a face with 17 cuts");
    assert!(overflow.patch_at(id, None, &mut PatchWork::default()).is_none(), "a face with 17 cuts cannot start a patch");

    // One piece past the limits leaves out all of them, and a piece without a number has no part.
    let (patch, piece) = (patch_of(&edges, 0, None), plate(Rect::new(2.0, 2.0, 12.0, 8.0)));
    let parts = |mut work: PatchWork| patched([Some(&patch), None], [(&piece, Some(0)), (&piece, None), (&piece, Some(1))].into_iter(), &mut work);
    assert_eq!(parts(PatchWork::default()).unwrap().iter().map(Option::is_some).collect::<Vec<_>>(), [true, false, false]);
    for full in [PatchWork { cuts: MAX_PATCH_CUTS, ..PatchWork::default() }, PatchWork { points: MAX_PATCH_POINTS, ..PatchWork::default() }] {
        assert!(parts(full.clone()).is_none(), "{full:?}");
    }
    let strips = edges.strips_at(0).unwrap();
    assert!(!strips.take(&piece, &mut PatchWork { cuts: MAX_PATCH_CUTS, ..PatchWork::default() }), "nothing left to look with");
    // A ring cut at a side of a face is swept once, within the limit.
    let ring = art(vec![corners(Rect::new(-2.0, -2.0, 30.0, 12.0)), corners(Rect::new(-1.0, 3.0, 29.0, 7.0))], FillRule::EvenOdd);
    assert!(patch.art(&ring, &mut PatchWork::default()).is_some());
    assert!(patch.art(&ring, &mut PatchWork { sweeps: MAX_PATCH_SWEEPS, ..PatchWork::default() }).is_none(), "past the sweeps");
}

/// Where two faces beside an edge cover the same part of the page, a strip shows the art on the one that is
/// drawn last, under either fill rule, and nothing is left out where the two overlap.
#[test]
fn overlapping_faces_in_a_patch_show_the_last_face() {
    let page = corners(Rect::new(10.0, 0.0, 12.0, 10.0));
    let wide = corners(Rect::new(10.0, 0.0, 30.0, 10.0));
    for rule in [FillRule::EvenOdd, FillRule::NonZero] {
        let mirrored = rule == FillRule::NonZero;
        let narrow: Vec<_> = page.iter().map(|p| Point::new(10.0 + (if mirrored { -2.0 } else { 2.0 }) * (p.x - 10.0), p.y)).collect();
        for narrow_last in [false, true] {
            let mut edges = edges_of(&[(0, LEFT, LEFT)]);
            let order = if narrow_last { [&wide, &narrow] } else { [&narrow, &wide] };
            for uv in order {
                add(&mut edges, 0, (uv, &page), None);
            }
            let patch = patch_of(&edges, 0, None);
            let whole = art(vec![corners(Rect::new(-2.0, -2.0, 32.0, 12.0))], rule);
            let shown = part_on(&patch, &whole);
            assert_eq!([9.8, 10.2, 10.4, 10.8, 10.9].map(|x| covers(&shown, (x, 5.0))), [true, true, true, true, false]);
            let (from, to) = if mirrored { (9.1, 9.3) } else { (10.7, 10.9) };
            let mark = art(vec![corners(Rect::new(from, 4.0, to, 6.0))], rule);
            let shown = part_on(&patch, &mark);
            assert_eq!(covers(&shown, (10.4, 5.0)), narrow_last, "{rule:?}");
        }
    }
}

/// Where one of two such faces ends at a curve, or both do, a strip shows the art on the one that is drawn
/// last up to its outline, and the art on the other one past that.
#[test]
fn a_face_in_a_patch_shows_up_to_the_curve_of_the_one_drawn_after_it() {
    let page = corners(Rect::new(10.0, 0.0, 12.0, 10.0));
    let [narrow, wide] = [14.0, 30.0].map(|x| corners(Rect::new(10.0, 0.0, x, 10.0)));
    // The top edge curves down from the corner at the left: it is at y = 1.12 where x = 10.4.
    let curve = PathData::from_bezpath(&BezPath::from_svg("M10 0C10 1 11 2 12 2L12 10L10 10Z").unwrap());
    for rule in [FillRule::EvenOdd, FillRule::NonZero] {
        for (first, last) in [(None, Some(&curve)), (Some(&curve), None), (Some(&curve), Some(&curve))] {
            let mut edges = edges_of(&[(0, LEFT, LEFT)]);
            add(&mut edges, 0, (&narrow, &page), first);
            add(&mut edges, 0, (&wide, &page), last);
            let patch = patch_of(&edges, 0, None);
            // Inside the curve, and above it.
            let shown = |from: f64, to: f64| {
                let shown = part_on(&patch, &art(vec![corners(Rect::new(from, -2.0, to, 12.0))], rule));
                [5.0, 0.5].map(|y| covers(&shown, (10.4, y)))
            };
            let case = format!("{rule:?}, curves: {} {}", first.is_some(), last.is_some());
            // The first two show at x = 10.4 on one of the faces alone.
            assert_eq!(shown(13.8, 14.2), [true, last.is_none()], "on the last one, {case}");
            assert_eq!(shown(10.7, 10.9), [false, last.is_some() && first.is_none()], "on the first one, {case}");
            assert_eq!(shown(-2.0, 32.0), [true, first.is_none() || last.is_none()], "on both, {case}");
        }
    }
}

/// Two bars that cross get points where they meet when a patch cuts them to a curved outline, and when it
/// sweeps them along with a ring cut at a side of the face. Those points count as drawn, and as points of
/// the face itself.
#[test]
fn points_added_by_a_patch_count_against_its_budget() {
    let outline = PathData::from_bezpath(&BezPath::from_svg("M0 0Q5 -1 10 0V10H0Z").unwrap());
    let cross = [Rect::new(2.0, 4.0, 9.0, 6.0), Rect::new(4.0, 1.0, 6.0, 9.0)];
    let ring = [Rect::new(-2.0, 1.0, 0.8, 9.0), Rect::new(-1.0, 3.0, 0.4, 7.0)];
    for (outline, boxes) in [(Some(&outline), cross.to_vec()), (None, [cross, ring].concat())] {
        let page = corners(LEFT);
        let place = Place { map: Mapper::Affine(Affine::IDENTITY), paint: Affine::IDENTITY };
        let mut edges = TestEdges::default();
        let face = Face { surface: 0, uv: &page, page: &page, outline, highlighted: false };
        edges.add_mapped(face, vec![Part { number: 0, uv: page.clone(), place }], &[]);
        let patch = patch_of(&edges, 0, None);
        let piece = art(boxes.iter().map(|r| corners(*r)).collect(), FillRule::EvenOdd);
        let (cut, mut work) = (4 * boxes.len(), PatchWork::default());
        let shown = patch.art(&piece, &mut work).unwrap();
        let drawn = anchors(&shown.path);
        assert!(drawn > cut, "{drawn} points of {cut}");
        assert_eq!((shown.own, work.points), (drawn, drawn));
        assert!(patch.art(&piece, &mut PatchWork { points: MAX_PATCH_POINTS - cut, ..PatchWork::default() }).is_none(), "room for {cut} points");
    }
}

/// The pieces on a face reach equally far, so when one of them does not fit the limits, all of them are
/// drawn without the patch. The tints that it took for the others are then not counted.
#[test]
fn an_abandoned_patch_restores_its_tint_allowance() {
    let patch = patch_of(&pair(0, 20.0), 0, None);
    let tinted = Unrolled { paint: gradient(), ..plate(Rect::new(2.0, 2.0, 22.0, 8.0)) };
    let later = plate(Rect::new(3.0, 2.0, 21.0, 8.0));
    let mut first = PatchWork::default();
    assert_eq!(patch.art(&tinted, &mut first).unwrap().tints.len(), 2);
    assert!(first.paints > 0 && first.points > 0);
    let points = MAX_PATCH_POINTS - first.points;
    let mut work = PatchWork { paints: 1, points, ..PatchWork::default() };
    let shown = patched([Some(&patch), None], [(&tinted, Some(0)), (&later, Some(0))].into_iter(), &mut work);
    assert!(shown.is_none());
    assert_eq!(work.paints, 1);
    assert!(work.points > MAX_PATCH_POINTS && work.cuts > first.cuts);
}

/// Beside more faces than may take a tint each, a gradient goes on over the strip as on the face itself.
#[test]
fn a_strip_with_too_many_tints_keeps_the_gradient_of_its_own_face() {
    let thin = (0..10).map(|k| {
        let (x, u) = (10.0 + 0.04 * f64::from(k), 10.0 + f64::from(k));
        (0, Rect::new(u, 0.0, u + 1.0, 10.0), Rect::new(x, 0.0, x + 0.04, 10.0))
    });
    let faces: Vec<_> = std::iter::once((0, LEFT, LEFT)).chain(thin).collect();
    let patch = patch_of(&edges_of(&faces), 0, None);
    assert!(patch.tiles.iter().filter(|tile| tile.under.is_some()).count() > MAX_TINTS);
    let piece = Unrolled { paint: gradient(), ..plate(Rect::new(2.0, 2.0, 22.0, 8.0)) };
    let mut work = PatchWork::default();
    let shown = patch.art(&piece, &mut work).unwrap();
    assert!(shown.tints.is_empty());
    assert_eq!(work.paints, 0);
    let parts: Vec<_> = shown.parts(Affine::IDENTITY).collect();
    assert_eq!(parts.len(), 1);
    let (path, rule, map) = &parts[0];
    assert_eq!(*map, Affine::IDENTITY);
    assert!(near(path.bounds().unwrap().x1, 10.375));
    let contour = (path.to_bezpath(), *rule);
    for x in (0..37).map(|k| 10.005 + 0.01 * f64::from(k)) {
        assert!(covers(&contour, (x, 5.0)), "{x}");
    }
}
