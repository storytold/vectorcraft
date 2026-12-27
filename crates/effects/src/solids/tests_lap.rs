use craft_geom::{ParamCurve, Rect, Shape};

use super::*;

/// The corners of `r`, from its top left, clockwise on the page.
fn corners(r: Rect) -> Vec<Point> {
    vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

const SEAM: f64 = 0.75;

/// The face of surface `surface` with corners `page`, whose unrolled surface is the page.
fn face(surface: usize, page: &[Point]) -> Face<'_> {
    Face { surface, uv: page, page, outline: None, highlighted: false }
}

fn edges_of(faces: &[Face<'_>]) -> Edges {
    let mut edges = Edges::default();
    faces.iter().for_each(|f| edges.add(*f));
    edges
}

fn laps(reach: &Reach) -> Vec<f64> {
    reach.past.iter().map(|p| p.lap).collect()
}

/// Edges that move out by `laps`, with nothing known of the faces beside them.
fn by<const N: usize>(laps: [f64; N]) -> [Past; N] {
    laps.map(|lap| Past { lap, ..Past::default() })
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn each_of_two_faces_reaches_past_the_edge_they_share() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let edges = edges_of(&[face(0, &left), face(0, &right)]);
    for (page, shared) in [(&left, 1), (&right, 3)] {
        for (seam, under_lap) in [(SEAM, SEAM / 2.0), (0.0, UNDER_LAP)] {
            let [alone, under] = edges.reach(face(0, page), seam);
            assert_eq!(under.diagonal, UNDER_LAP);
            for (reach, lap) in [(alone, seam / 2.0 + SURFACE_LAP), (under, under_lap)] {
                let mut want = [0.0; 4];
                want[shared] = lap;
                assert_eq!(laps(&reach), want);
                assert!(near(turn(&reach.page.unwrap()), 2.0 * 10.0 * (10.0 + lap)));
            }
        }
    }
}

#[test]
fn retraced_edges_keep_the_lap_with_the_opposite_face() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let (left_face, right_face) = (face(0, &left), face(0, &right));
    let mut edges = Edges::default();
    for _ in 0..2 * MAX_FACES_PER_SIDE {
        edges.add(left_face);
    }
    edges.add(right_face);

    let shared = (corner(left[1]), corner(left[2]));
    assert_eq!(edges.edges[&shared].len(), MAX_FACES_PER_SIDE + 1);
    let lap = SEAM / 2.0 + SURFACE_LAP;
    assert_eq!(laps(&edges.reach(left_face, SEAM)[0]), [0.0, lap, 0.0, 0.0]);
    assert_eq!(laps(&edges.reach(right_face, SEAM)[0]), [0.0, 0.0, 0.0, lap]);
}

#[test]
fn an_edge_between_surfaces_limits_the_lap() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let faces = [face(0, &left), face(1, &right)];
    let edges = edges_of(&faces);
    // Without a seam stroke, the art of the two still overlaps.
    for (seam, lap) in [(SEAM, SEAM / 2.0), (0.0, UNDER_LAP)] {
        for reach in edges.reach(faces[0], seam) {
            assert_eq!(laps(&reach), [0.0, lap, 0.0, 0.0]);
        }
        for reach in edges.reach(faces[1], seam) {
            assert_eq!(laps(&reach), [0.0, 0.0, 0.0, lap]);
        }
    }
}

#[test]
fn a_cut_in_the_unrolled_surface_limits_the_lap_on_the_page() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let unrolled = corners(Rect::new(-10.0, 0.0, 0.0, 10.0));
    for (uv, lap) in [(&right, SEAM / 2.0 + SURFACE_LAP), (&unrolled, SEAM / 2.0)] {
        let faces = [face(0, &left), Face { uv, ..face(0, &right) }];
        let edges = edges_of(&faces);
        assert_eq!(laps(&edges.reach(faces[0], SEAM)[0]), [0.0, lap, 0.0, 0.0]);
        assert_eq!(laps(&edges.reach(faces[1], SEAM)[0]), [0.0, 0.0, 0.0, lap]);
    }
}

#[test]
fn a_face_with_faces_all_around_reaches_past_every_edge() {
    let at = |k: u32| f64::from(k) * 10.0;
    let grid: Vec<Vec<Point>> = (0..9).map(|k| corners(Rect::new(at(k % 3), at(k / 3), at(k % 3) + 10.0, at(k / 3) + 10.0))).collect();
    let edges = edges_of(&grid.iter().map(|page| face(0, page)).collect::<Vec<_>>());
    let [reach, _] = edges.reach(face(0, &grid[4]), SEAM);
    assert_eq!(laps(&reach), [SEAM / 2.0 + SURFACE_LAP; 4]);
    let side = 10.0 + 2.0 * reach.most();
    assert!(near(turn(&reach.page.unwrap()), 2.0 * side * side));
}

#[test]
fn a_thin_outer_face_limits_the_seam_lap() {
    let left = corners(Rect::new(0.0, 0.0, 0.125, 0.5));
    let right = corners(Rect::new(0.125, 0.0, 0.25, 0.5));
    let edges = edges_of(&[face(0, &left), face(0, &right)]);
    for (page, shared) in [(&left, 1), (&right, 3)] {
        assert!(near(thickness(page), 0.1));
        for reach in edges.reach(face(0, page), SEAM) {
            assert!(near(reach.past[shared].lap, 0.1));
        }
        for reach in edges.reach(face(0, page), 0.0) {
            assert!(near(reach.past[shared].lap, 0.125 / 2.0));
        }
    }
}

#[test]
fn a_seam_sets_a_minimum_lap_across_a_row_of_thin_faces() {
    let pages = [(0.0, 10.0), (10.0, 10.2), (10.2, 10.3), (10.3, 10.4)].map(|(a, b)| corners(Rect::new(a, 0.0, b, 10.0)));
    let faces = pages.each_ref().map(|page| face(0, page));
    // Twice the area over the perimeter gives 4/20.4 and 2/20.2 for the two widths.
    let first = 4.0 / 20.4;
    let second = 2.0 / 20.2;
    for (count, want) in [(2, first), (3, first + second), (4, SEAM / 2.0)] {
        let edges = edges_of(&faces[..count]);
        for reach in edges.reach(faces[0], SEAM) {
            assert!(near(reach.past[1].lap, want), "{count} faces: {}", reach.past[1].lap);
        }
    }
}

#[test]
fn the_lap_at_an_open_corner_ends_at_the_seam() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let right = corners(Rect::new(10.0, 0.0, 20.0, 10.0));
    let below = corners(Rect::new(0.0, 10.0, 10.0, 20.0));
    let far = corners(Rect::new(10.0, 10.0, 20.0, 20.0));
    let corner = square[2];
    let page = face(0, &square);
    let cuts = [Rect::new(10.0, 0.0, 20.0, 5.0), Rect::new(10.0, 5.0, 20.0, 10.0)].map(|r| PathData::from_bezpath(&r.to_path(0.1)));
    let [top, bottom] = cuts.each_ref().map(|outline| Face { outline: Some(outline), ..face(0, &right) });
    let mut edges = edges_of(&[page, top, bottom, face(0, &below)]);
    for seam in [0.0, SEAM] {
        let [reach, _] = edges.reach(page, seam);
        let triangle = lapped(&square[..3], &[reach.past[0], reach.past[1], Past::default()]).unwrap();
        let grown_triangle = reach.clip_corners(triangle, &square[..3], &square);
        let grown_face = reach.page.unwrap();
        assert!(turn(&grown_triangle) > turn(&square[..3]));
        assert!(turn(&grown_face) > turn(&square));
        for grown in [grown_triangle, grown_face] {
            assert!(!grown.iter().any(|p| (p.x - corner.x) + (p.y - corner.y) > seam / 2.0 + 1e-9), "{grown:?}");
        }
    }
    edges.add(face(1, &far));
    for seam in [0.0, SEAM] {
        let [reach, _] = edges.reach(page, seam);
        let lap = reach.most();
        // Each of the two triangles of the face reaches over all four faces at the corner too.
        let first = lapped(&square[..3], &[reach.past[0], reach.past[1], Past::default()]).unwrap();
        let second = lapped(&[square[0], square[2], square[3]], &[Past::default(), reach.past[2], reach.past[3]]).unwrap();
        for grown in [reach.page.unwrap(), first, second] {
            assert!(grown.iter().any(|p| near(p.x - corner.x, lap) && near(p.y - corner.y, lap)), "{grown:?}");
        }
    }
}

#[test]
fn a_lap_stays_within_the_faces_on_either_side() {
    let (thin, wide) = (corners(Rect::new(10.0, 0.0, 10.4, 10.0)), corners(Rect::new(0.0, 0.0, 10.0, 10.0)));
    // Twice its area over its perimeter.
    let across = 8.0 / 20.8;
    let edges = edges_of(&[face(0, &wide), face(0, &thin)]);
    let of = edges.reach(face(0, &thin), SEAM / 2.0)[0].most();
    assert!(near(of, 0.2), "half of the thin face itself: {of}");
    let of = edges.reach(face(0, &wide), SEAM)[0].most();
    assert!(near(of, across), "all of the thin face beside it: {of}");
}

#[test]
fn art_under_a_highlight_reaches_as_far_as_the_highlight() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let edges = edges_of(&[face(0, &left), face(0, &right)]);
    let of = edges.reach(Face { highlighted: true, ..face(0, &left) }, SEAM)[0].most();
    assert!(near(of, SEAM / 2.0), "{of}");
}

#[test]
fn a_lap_beside_a_face_in_two_pieces_stays_within_the_thinner_one() {
    let (square, cell) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let outline = |r: Rect| PathData::from_bezpath(&r.to_path(0.1));
    let (upper, thin) = (outline(Rect::new(10.0, 0.0, 20.0, 5.0)), outline(Rect::new(10.0, 5.0, 10.4, 10.0)));
    // A rounding error below the upper piece.
    let lower = outline(Rect::new(10.0, 5.0 + 5e-10, 20.0, 10.0));
    // Twice its area over its perimeter.
    for (other, want) in [(&thin, 4.0 / 10.8), (&lower, SEAM / 2.0 + SURFACE_LAP)] {
        for pieces in [[&upper, other], [other, &upper]] {
            let [a, b] = pieces.map(|outline| Face { outline: Some(outline), ..face(0, &cell) });
            let of = edges_of(&[face(0, &square), a, b]).reach(face(0, &square), SEAM)[0].most();
            assert!(near(of, want), "{of} {want}");
        }
    }
}

#[test]
fn a_lap_goes_around_a_corner_no_farther_than_the_thinnest_face_there() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let right = corners(Rect::new(10.0, 0.0, 20.0, 10.0));
    let below = corners(Rect::new(0.0, 10.0, 10.0, 20.0));
    // It ends 0.28 from the corner, less than the seam stroke goes.
    let thin = [(10.0, 10.0), (10.4, 10.0), (10.0, 10.4)].map(Point::from);
    let edges = edges_of(&[face(0, &square), face(0, &right), face(0, &below), face(0, &thin)]);
    let grown = edges.reach(face(0, &square), SEAM)[0].page.clone().unwrap();
    let past = |p: &Point| ((p.x - 10.0) + (p.y - 10.0)) / 2f64.sqrt();
    assert!(near(grown.iter().map(past).fold(0.0, f64::max), SEAM / 2.0), "{grown:?}");
    assert!(near(grown.iter().map(|p| p.x).fold(0.0, f64::max), 10.0 + SEAM / 2.0 + SURFACE_LAP), "{grown:?}");
}

#[test]
fn the_triangles_of_a_face_that_is_not_convex_reach_past_its_edges() {
    let page = NOTCHED.map(Point::from);
    let above = corners(Rect::new(0.0, -10.0, 10.0, 0.0));
    let [reach, _] = edges_of(&[face(0, &page), face(0, &above)]).reach(face(0, &page), SEAM);
    assert!(reach.page.is_none());
    let lap = SEAM / 2.0 + SURFACE_LAP;
    let first = reach.triangle(&page, [0, 1, 2], 0.0).unwrap();
    assert!(near(first.iter().map(|p| p.y).fold(0.0, f64::min), -lap), "{first:?}");
    assert!(near(first.iter().map(|p| p.x).fold(f64::INFINITY, f64::min), 0.0), "{first:?}");

    // An edge shared in part stays: only the grown polygon of a convex face is cut to its spans.
    let part = PathData::from_bezpath(&Rect::new(0.0, -10.0, 5.0, 0.0).to_path(0.1));
    let above = Face { outline: Some(&part), ..face(0, &above) };
    let [reach, _] = edges_of(&[face(0, &page), above]).reach(face(0, &page), SEAM);
    assert!(near(reach.most(), 0.0), "{:?}", laps(&reach));
    assert!(reach.triangle(&page, [0, 1, 2], 0.0).is_none());
}

/// A face that turns inward at its third corner. Its diagonal runs along x = y.
const NOTCHED: [(f64, f64); 4] = [(0.0, 0.0), (10.0, 0.0), (4.0, 4.0), (0.0, 10.0)];

#[test]
fn the_overlap_across_the_diagonal_stays_on_the_surface() {
    let across = |points: &[Point]| points.iter().map(|p| (p.x - p.y) / 2f64.sqrt()).fold(0.0, f64::max);
    let area = |points: &[Point]| {
        let mut path = BezPath::new();
        contour(&mut path, points, 1.0);
        path
    };
    let page = NOTCHED.map(Point::from);
    for (beside, reaches) in [
        (None, 0.5),
        // Past the edge that only the other triangle has.
        (Some([(0.0, 0.0), (10.0, 0.0), (10.0, -10.0), (-10.0, -10.0)]), 0.5),
        // Past an edge of this triangle, with less room at the corner than the diagonal leaves.
        (Some([(0.0, 0.0), (0.0, 10.0), (-10.0, 10.0), (-10.0, 4.0)]), 0.5),
        (Some([(4.0, 4.0), (0.0, 10.0), (5.0, 20.0), (8.0, 14.0)]), 0.5),
        // Where the face turns in, this one ends past the diagonal but does not fill the corner.
        (Some([(4.0, 4.0), (0.0, 10.0), (10.0, 20.0), (14.0, 8.0)]), 0.0),
    ] {
        let beside = beside.map(|p| p.map(Point::from));
        let mut edges = edges_of(&[face(0, &page)]);
        let mut surface = area(&page);
        if let Some(beside) = &beside {
            edges.add(face(0, beside));
            surface.extend(area(beside));
        }
        let second = edges.reach(face(0, &page), SEAM)[0].triangle(&page, [0, 2, 3], 0.5).unwrap();
        assert!(near(across(&second), reaches), "{beside:?} {second:?}");
        let within = inside(&area(&second), FillRule::NonZero, &PathData::from_bezpath(&surface)).unwrap();
        assert!((within.area().abs() - area(&second).area().abs()).abs() < 1e-6, "{beside:?} {second:?}");
    }

    // With faces all around, the overlap goes on over them.
    let outer = [(-10.0, -10.0), (20.0, -10.0), (20.0, 20.0), (-10.0, 20.0)].map(Point::from);
    let ring: Vec<[Point; 4]> = (0..4).map(|k| [page[k], page[(k + 1) % 4], outer[(k + 1) % 4], outer[k]]).collect();
    let mut edges = edges_of(&[face(0, &page)]);
    ring.iter().for_each(|f| edges.add(face(0, f)));
    let [reach, _] = edges.reach(face(0, &page), SEAM);
    let second = reach.triangle(&page, [0, 2, 3], 0.5).unwrap();
    assert!(near(across(&second), 0.5), "{second:?}");
    // The corner the face turns in at does not cut off the far end of a triangle.
    let first = reach.triangle(&page, [0, 1, 2], 0.0).unwrap();
    assert!(first.iter().any(|p| p.x >= 10.0), "{first:?}");

    // The line of the cut at the open corner (10, 0) runs through the triangle that ends at (20, 30),
    // and through the lap of the one that ends at (13.6, 30). Neither triangle has that corner.
    for end in [(20.0, 30.0), (13.6, 30.0)] {
        let long = [(0.0, 0.0), (10.0, 0.0), (2.0, 2.0), end].map(Point::from);
        let [near_b, near_d] = [(30.0, 5.0), (30.0, 25.0)].map(Point::from);
        let faces = [[long[1], long[0], outer[0], outer[1]], [long[2], long[1], near_b, near_d], [long[3], long[2], near_b, near_d]];
        let mut edges = edges_of(&[face(0, &long)]);
        faces.iter().for_each(|f| edges.add(face(0, f)));
        let [reach, _] = edges.reach(face(0, &long), SEAM);
        assert!(reach.past[..3].iter().all(|p| p.lap > 0.0), "{:?}", laps(&reach));
        let far = reach.triangle(&long, [0, 2, 3], 0.0).unwrap();
        let uncut = lapped(&[long[0], long[2], long[3]], &[Past::default(), reach.past[2], Past::default()]).unwrap();
        assert!(near(turn(&far), turn(&uncut)), "{far:?} {uncut:?}");
    }

    // This face turns inward off the diagonal, which runs outside it.
    let [a, b, c, d] = page;
    let turned = [d, a, b, c];
    let [reach, _] = edges_of(&[face(0, &turned)]).reach(face(0, &turned), SEAM);
    assert!(reach.page.is_none());
    assert!(reach.triangle(&turned, [0, 2, 3], 0.5).is_none());
}

#[test]
fn a_face_as_wide_as_it_is_tall_reaches_half_its_width() {
    // Twice its area over its perimeter is 0.8, half its width.
    let page = |x: f64| corners(Rect::new(x, 0.0, x + 1.6, 1.6));
    let (left, right) = (page(0.0), page(1.6));
    let edges = edges_of(&[face(0, &left), face(0, &right)]);
    let of = edges.reach(face(0, &left), SEAM)[0].most();
    assert!(near(of, 0.8), "{of}");
}

#[test]
fn a_lap_stays_inside_the_narrow_end_of_the_outer_face() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    // 1 wide at the top and 0.4 at the bottom.
    let outer = [(10.0, 0.0), (11.0, 0.0), (10.4, 10.0), (10.0, 10.0)].map(Point::from);
    let mut edges = edges_of(&[face(0, &square), face(0, &outer)]);
    let of = edges.reach(face(0, &square), SEAM)[0].most();
    assert!(near(of, 0.4), "{of}");
    // The same face as what is left of a wider one.
    let wide = corners(Rect::new(10.0, 0.0, 20.0, 10.0));
    // A point along its side does not make it narrower.
    let wedge = PathData::from_bezpath(&BezPath::from_svg("M10 0L10.01 0L11 0L10.4 10L10 10Z").unwrap());
    let of = edges_of(&[face(0, &square), Face { outline: Some(&wedge), ..face(0, &wide) }]).reach(face(0, &square), SEAM)[0].most();
    assert!(near(of, 0.4), "{of}");
    // A face beyond it that is cut off above the narrow end does not make room there.
    let beyond = [(11.0, 0.0), (13.0, 0.0), (12.4, 10.0), (10.4, 10.0)].map(Point::from);
    let upper = PathData::from_bezpath(&BezPath::from_svg("M11 0L13 0L12.7 5L10.7 5Z").unwrap());
    let mut cut = edges_of(&[face(0, &square), face(0, &outer)]);
    cut.add(Face { outline: Some(&upper), ..face(0, &beyond) });
    let of = cut.reach(face(0, &square), SEAM)[0].most();
    assert!(near(of, 0.4), "{of}");
    // Nor does one beyond an outer face whose own far side is cut off below its middle.
    let notched = PathData::from_bezpath(&BezPath::from_svg("M10 0L11 0L10.7 5L10.5 5L10.4 10L10 10Z").unwrap());
    let part = edges_of(&[face(0, &square), Face { outline: Some(&notched), ..face(0, &outer) }, Face { outline: Some(&upper), ..face(0, &beyond) }]);
    let of = part.reach(face(0, &square), SEAM)[0].most();
    assert!(near(of, 0.4), "{of}");
    // With the lower part there as well, a rounding error away from the upper one, or with the face
    // in one piece, the lap goes past the narrow end.
    let lower = PathData::from_bezpath(&BezPath::from_svg("M10.6999999997 5.000000005L12.7 5L12.4 10L10.4 10Z").unwrap());
    cut.add(Face { outline: Some(&lower), ..face(0, &beyond) });
    edges.add(face(0, &beyond));
    for edges in [cut, edges] {
        let of = edges.reach(face(0, &square), SEAM)[0].most();
        assert!(near(of, thickness(&outer)) && of > 0.6, "{of}");
    }
}

#[test]
fn a_lap_is_at_least_half_the_seam_beside_a_face_that_narrows_to_a_sliver() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let outer = [(10.0, 0.0), (10.95, 0.0), (10.05, 10.0), (10.0, 10.0)].map(Point::from);
    let of = edges_of(&[face(0, &square), face(0, &outer)]).reach(face(0, &square), SEAM)[0].most();
    assert!(near(of, SEAM / 2.0), "{of}");
}

#[test]
fn the_width_of_a_face_past_a_long_arc_is_that_of_the_ring() {
    // A third of a ring 5 wide. The chords of its two arcs are 2.5 apart.
    let (x, s) = (8.660254037844386, 4.330127018922193);
    let page = [(-x, 5.0), (x, 5.0), (s, 2.5), (-s, 2.5)].map(Point::from);
    let outline = format!("M{} 5A10 10 0 0 0 {x} 5L{s} 2.5A5 5 0 0 1 {} 2.5Z", -x, -s);
    let outline = PathData::from_bezpath(&BezPath::from_svg(&outline).unwrap());
    let own = Edges::of(Face { outline: Some(&outline), ..face(0, &page) }, 0, 10.0, 1.0).unwrap().1;
    assert!(own.curve.is_some());
    // The curves follow the arc within 0.1.
    assert!((own.depth - 5.0).abs() < 0.1 && (own.half - 2.5).abs() < 0.05, "{} {}", own.depth, own.half);
}

#[test]
fn a_lap_respects_the_width_of_a_split_faces_outline() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let outline = PathData::from_bezpath(&Rect::new(10.0, 0.0, 10.4, 10.0).to_path(0.1));
    let faces = [face(0, &left), Face { outline: Some(&outline), ..face(0, &right) }];
    let edges = edges_of(&faces);
    let across: f64 = 8.0 / 20.8;
    for seam in [SEAM / 2.0, SEAM] {
        for (face, width_limit) in faces.into_iter().zip([across, across / 2.0]) {
            let [reach, _] = edges.reach(face, seam);
            let lap = reach.most();
            assert!(near(lap, width_limit.max(seam / 2.0)), "{lap}");
        }
    }
}

#[test]
fn a_lap_ends_where_the_face_beside_it_draws_in() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    // Its top and bottom edges draw in by 1 for each 2 from the edge the faces share.
    let beside = [(10.0, 0.0), (18.0, 4.0), (18.0, 6.0), (10.0, 10.0)].map(Point::from);
    let mut back = square.clone();
    back.reverse();
    for page in [&square, &back] {
        let [reach, _] = edges_of(&[face(0, page), face(0, &beside)]).reach(face(0, page), SEAM);
        let grown = reach.page.unwrap();
        let out = |p: &Point| p.x > 10.0 && ((p.y - 5.0).abs() > 5.0 - (p.x - 10.0) / 2.0 + 1e-9);
        assert!(!grown.iter().any(out), "{grown:?}");
        let far = grown.iter().map(|p| p.x).fold(0.0, f64::max);
        assert!(near(far, 10.0 + SEAM / 2.0 + SURFACE_LAP), "{grown:?}");
    }
}

#[test]
fn a_lap_stays_inside_a_sharply_tapered_neighbor() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let neighbor = [(10.0, 0.0), (10.5, 7.5), (10.0, 10.0)].map(Point::from);
    let repeated = [(10.0, 0.0), (10.0, 0.0), (18.0, 8.0), (10.0, 10.0)].map(Point::from);
    for neighbor in [neighbor.as_slice(), repeated.as_slice()] {
        let edges = edges_of(&[face(0, &square), face(0, neighbor)]);
        for reach in edges.reach(face(0, &square), SEAM) {
            let lap = reach.most();
            assert!(lap > 0.0);
            let triangle = lapped(&square[..3], &[reach.past[0], reach.past[1], Past::default()]).unwrap();
            for grown in [reach.page.unwrap(), triangle] {
                let outside =
                    |p: &Point| p.x > 10.0 && neighbor.iter().zip(neighbor.iter().cycle().skip(1)).any(|(&a, &b)| (b - a).cross(*p - a) < -1e-9);
                assert!(!grown.iter().any(outside), "{grown:?}");
                let far = grown.iter().map(|p| p.x).fold(0.0, f64::max);
                assert!(near(far, 10.0 + lap), "{grown:?}");
            }
        }
    }
}

#[test]
fn a_lap_leaves_room_for_cutbacks_along_the_shared_edge() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let neighbor = [(10.0, 0.0), (11.0, 20.0), (11.0, 50.0), (10.0, 10.0)].map(Point::from);
    let [reach, _] = edges_of(&[face(0, &square), face(0, &neighbor)]).reach(face(0, &square), SEAM);
    let cutback = 20.0 * reach.most();
    assert!(cutback > 0.0 && cutback <= 5.0 + 1e-9, "{cutback}");
}

#[test]
fn a_small_face_far_from_the_origin_keeps_its_thickness_and_lap() {
    let at = 99_000_000.0;
    let left = corners(Rect::new(at, at, at + 1.0, at + 1.0));
    let right = corners(Rect::new(at + 1.0, at, at + 2.0, at + 1.0));
    assert!(near(turn(&left), 2.0));
    assert!(near(thickness(&left), 0.5));
    let [reach, _] = edges_of(&[face(0, &left), face(0, &right)]).reach(face(0, &left), SEAM);
    assert!(reach.most() > 0.0);
    assert!(turn(&reach.page.unwrap()) > turn(&left));
}

#[test]
fn outlines_share_only_edges_that_coincide() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    // Outlines whose shared side is the straight edge, a curve and a line cut back from it.
    let side = |d: &str| PathData::from_bezpath(&BezPath::from_svg(d).unwrap());
    for (outline, shared) in
        [(side("M10 0L20 0L20 10L10 10Z"), true), (side("M10 0L20 0L20 10L10 10C12 7 12 3 10 0Z"), false), (side("M11 0L20 0L20 10L11 10Z"), false)]
    {
        let cut = Face { outline: Some(&outline), ..face(0, &right) };
        let edges = edges_of(&[face(0, &left), cut]);
        assert_eq!(edges.reach(face(0, &left), SEAM)[0].most() > 0.0, shared, "{outline:?}");
        assert_eq!(edges.reach(cut, SEAM)[0].most() > 0.0, shared, "{outline:?}");
    }

    let left_outline = side("M0 0L10 0C11 3 11 7 10 10L0 10Z");
    let right_outline = side("M10 0L20 0L20 10L10 10C12 7 12 3 10 0Z");
    let faces = [Face { outline: Some(&left_outline), ..face(0, &left) }, Face { outline: Some(&right_outline), ..face(0, &right) }];
    let edges = edges_of(&faces);
    for face in faces {
        assert_eq!(edges.reach(face, SEAM)[0].most(), 0.0);
    }
}

#[test]
fn laps_follow_only_the_shared_curve() {
    let point = |(x, y)| Point::new(x, y);
    let inner = [(5.0, 0.0), (10.0, 0.0), (0.0, 10.0), (0.0, 5.0)].map(point);
    let outer = [(10.0, 0.0), (15.0, 0.0), (0.0, 15.0), (0.0, 10.0)].map(point);
    let outline = |d| BezPath::from_svg(d).unwrap();
    let paths = [
        outline("M5 0L10 0C10 5.52285 5.52285 10 0 10L0 5C2.76142 5 5 2.76142 5 0Z"),
        outline("M10 0L15 0C15 8.28427 8.28427 15 0 15L0 10C5.52285 10 10 5.52285 10 0Z"),
    ];
    let data = paths.each_ref().map(PathData::from_bezpath);
    let faces = [Face { outline: Some(&data[0]), ..face(0, &inner) }, Face { outline: Some(&data[1]), ..face(0, &outer) }];
    let edges = edges_of(&faces);
    let all = Rect::new(-2.0, -2.0, 17.0, 17.0).to_path(0.1);
    for (k, face) in faces.into_iter().enumerate() {
        let [reach, _] = edges.reach(face, SEAM);
        let lap = SEAM / 2.0 + SURFACE_LAP;
        assert!(near(reach.most(), lap));
        assert_eq!(laps(&reach), [0.0; 4]);
        let area = with_strips(face.outline, face.page, &reach).unwrap();
        let across = inside(&paths[1 - k], FillRule::NonZero, &area).unwrap().area().abs();
        // The quarter arc is 5π long. Its offset changes the strip area by about π · lap² / 4.
        let expected = std::f64::consts::FRAC_PI_4 * lap * (20.0 + if k == 0 { lap } else { -lap });
        let flatten_error = SURFACE_TOLERANCE * std::f64::consts::FRAC_PI_2 * (10.0 + lap);
        assert!((across - expected).abs() < 0.5 + flatten_error, "{across} versus {expected}");
        let added = inside(&all, FillRule::NonZero, &area).unwrap().area().abs() - paths[k].area().abs();
        assert!((added - across).abs() < 0.05, "{added} versus {across}");

        let [alone, _] = edges_of(&[face]).reach(face, SEAM);
        assert_eq!(alone.most(), 0.0);
        assert_eq!(with_strips(face.outline, face.page, &alone).as_ref(), face.outline);
    }
}

#[test]
fn a_curved_lap_goes_around_the_corners_that_faces_surround() {
    let inner = [(5.0, 0.0), (10.0, 0.0), (0.0, 10.0), (0.0, 5.0)].map(Point::from);
    let outer = [(10.0, 0.0), (15.0, 0.0), (0.0, 15.0), (0.0, 10.0)].map(Point::from);
    let outlines = [
        "M5 0L10 0C10 5.52285 5.52285 10 0 10L0 5C2.76142 5 5 2.76142 5 0Z",
        "M10 0L15 0C15 8.28427 8.28427 15 0 15L0 10C5.52285 10 10 5.52285 10 0Z",
    ]
    .map(|d| BezPath::from_svg(d).unwrap());
    // Two rings, each of four quarters.
    let quarters: Vec<([Point; 4], PathData)> = (0..4)
        .flat_map(|k| {
            let turned = craft_geom::Affine::rotate(f64::from(k) * std::f64::consts::FRAC_PI_2);
            [
                (inner.map(|p| turned * p), PathData::from_bezpath(&(turned * &outlines[0]))),
                (outer.map(|p| turned * p), PathData::from_bezpath(&(turned * &outlines[1]))),
            ]
        })
        .collect();
    let faces: Vec<Face> = quarters.iter().map(|(page, outline)| Face { outline: Some(outline), ..face(0, page) }).collect();
    // Past each end of the curve, on the outer quarter beside the one that shares it.
    // The seam stroke ends 0.375 from the corner, and the straight edges' laps at 0.875.
    let near_the_ends = [Point::new(10.25, -0.1), Point::new(-0.1, 10.25), Point::new(10.7, -0.1), Point::new(-0.1, 10.7)];
    // Farther than the laps go.
    let far_from_the_ends = [Point::new(11.0, -0.1), Point::new(-0.1, 11.0)];
    for (count, seam, covered) in [(faces.len(), SEAM, true), (faces.len(), 0.0, false), (2, SEAM, false)] {
        let [reach, _] = edges_of(&faces[..count]).reach(faces[0], seam);
        let area = with_strips(faces[0].outline, faces[0].page, &reach).unwrap().to_bezpath();
        for p in near_the_ends {
            assert_eq!(area.winding(p) != 0, covered, "{p:?} with {count} faces and seam {seam}");
        }
        for p in far_from_the_ends {
            assert_eq!(area.winding(p), 0, "{p:?} with {count} faces and seam {seam}");
        }
    }
    // Past the end on the right, a face 0.5 wide lies across the corner: only its stroke is covered.
    let thin = [(0.0, -10.0), (0.0, -10.5), (10.5, 0.0), (10.0, 0.0)].map(Point::from);
    let outline = "M0 -10L0 -10.5C5.79899 -10.5 10.5 -5.79899 10.5 0L10 0C10 -5.52285 5.52285 -10 0 -10Z";
    let outline = PathData::from_bezpath(&BezPath::from_svg(outline).unwrap());
    let mut faces = faces;
    faces[7] = Face { outline: Some(&outline), ..face(0, &thin) };
    let [reach, _] = edges_of(&faces).reach(faces[0], SEAM);
    let area = with_strips(faces[0].outline, faces[0].page, &reach).unwrap().to_bezpath();
    assert_eq!(near_the_ends.map(|p| area.winding(p) != 0), [true, true, false, true]);
}

#[test]
fn a_curved_lap_ends_at_the_neighbors_outer_edges() {
    let left = [(10.0, 0.0), (10.0, 10.0), (2.0, 6.0), (2.0, 4.0)].map(Point::from);
    let right = [(10.0, 0.0), (18.0, 4.0), (18.0, 6.0), (10.0, 10.0)].map(Point::from);
    let outlines = ["M10 0C10.5 3 10.5 7 10 10L2 6L2 4Z", "M10 0L18 4L18 6L10 10C10.5 7 10.5 3 10 0Z"]
        .map(|d| PathData::from_bezpath(&BezPath::from_svg(d).unwrap()));
    let faces = [Face { outline: Some(&outlines[0]), ..face(0, &left) }, Face { outline: Some(&outlines[1]), ..face(0, &right) }];
    let edges = edges_of(&faces);
    for (face, direction) in [(faces[0], 1.0), (faces[1], -1.0)] {
        let [reach, _] = edges.reach(face, SEAM);
        assert!(near(reach.most(), SEAM / 2.0 + SURFACE_LAP));
        let area = with_strips(face.outline, face.page, &reach).unwrap();
        assert_ne!(Some(&area), face.outline);
        for subpath in &area.subpaths {
            assert!(!subpath.anchors.iter().any(|a| {
                let cutback = direction * (a.p.x - 10.0) / 2.0;
                a.p.y < cutback - 1e-9 || a.p.y > 10.0 - cutback + 1e-9
            }));
        }
    }
}

#[test]
fn laps_only_cover_the_shared_spans_of_cut_faces() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let left_cut = PathData::from_bezpath(&Rect::new(0.0, 2.0, 10.0, 7.0).to_path(0.1));
    let right_cut = PathData::from_bezpath(&BezPath::from_svg("M10 1H20V5H10Z M10 6H20V9H10Z").unwrap());
    let reach_left = Rect::new(10.0, -5.0, 25.0, 15.0).to_path(0.1);
    let reach_right = Rect::new(-5.0, -5.0, 10.0, 15.0).to_path(0.1);
    for (outline, spans) in [(None, [(1.0, 5.0), (6.0, 9.0)]), (Some(&left_cut), [(2.0, 5.0), (6.0, 7.0)])] {
        let left = Face { outline, ..face(0, &left) };
        let right = Face { outline: Some(&right_cut), ..face(0, &right) };
        let edges = edges_of(&[left, right]);
        let length: f64 = spans.iter().map(|(a, b)| b - a).sum();
        for (face, outside) in [(left, &reach_left), (right, &reach_right)] {
            for reach in edges.reach(face, SEAM) {
                assert!(near(reach.most(), MAX_PARTIAL_LAP));
                let area = with_strips(face.outline, face.page, &reach).unwrap();
                let strips = inside(outside, FillRule::NonZero, &area).unwrap();
                assert!((strips.area().abs() - MAX_PARTIAL_LAP * length).abs() < 1e-6, "{strips:?}");
                assert!(
                    !strips.segments().any(|s| {
                        let (a, b) = (s.start().y, s.end().y);
                        !spans.iter().any(|&(lo, hi)| a.min(b) >= lo - 1e-6 && a.max(b) <= hi + 1e-6)
                    }),
                    "{strips:?}"
                );
            }
        }
    }
}

#[test]
fn a_lap_stays_inside_a_neighbor_cut_along_a_slant() {
    let (square, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    // It keeps the whole of the shared edge.
    let slant = PathData::from_bezpath(&BezPath::from_svg("M10 0L20 10H10Z").unwrap());
    let edges = edges_of(&[face(0, &square), Face { outline: Some(&slant), ..face(0, &right) }]);
    for reach in edges.reach(face(0, &square), SEAM) {
        let lap = reach.most();
        let grown = reach.page.unwrap();
        assert!(lap > 0.0 && near(grown.iter().map(|p| p.x).fold(0.0, f64::max), 10.0 + lap), "{grown:?}");
        assert!(!grown.iter().any(|p| p.x > 10.0 && p.y < p.x - 10.0 - 1e-9), "{grown:?}");
    }
}

#[test]
fn a_tip_of_a_neighbor_off_the_shared_span_does_not_shrink_the_lap() {
    let (square, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let [plain, tipped] = ["M10 2H20V8H10Z", "M10 2H20V8H10Z M10 0L10.001 1L10.1 1Z"].map(|d| PathData::from_bezpath(&BezPath::from_svg(d).unwrap()));
    let [want, lap] = [&plain, &tipped].map(|outline| {
        let edges = edges_of(&[face(0, &square), Face { outline: Some(outline), ..face(0, &right) }]);
        edges.reach(face(0, &square), SEAM)[0].most()
    });
    assert!(near(want, MAX_PARTIAL_LAP) && near(lap, want), "{lap} {want}");

    // Nor does a corner that the face itself does not reach, where the neighbor is narrow.
    let own = PathData::from_bezpath(&BezPath::from_svg("M0 2H10V8H0Z").unwrap());
    let narrow = PathData::from_bezpath(&BezPath::from_svg("M10 0L10.02 1.5L20 1.6V10H10Z").unwrap());
    let own = Face { outline: Some(&own), ..face(0, &square) };
    let edges = edges_of(&[own, Face { outline: Some(&narrow), ..face(0, &right) }]);
    let [reach, _] = edges.reach(own, SEAM);
    assert!(near(reach.most(), MAX_PARTIAL_LAP), "{}", reach.most());

    // Nor does a bevel at the end of the edge that goes out less than the lap.
    for bevel in ["M10 0L10.002 0.2H20V10H10Z", "M10 0L10.02 2H20V10H10Z"] {
        let bevel = PathData::from_bezpath(&BezPath::from_svg(bevel).unwrap());
        let edges = edges_of(&[face(0, &square), Face { outline: Some(&bevel), ..face(0, &right) }]);
        let lap = edges.reach(face(0, &square), SEAM)[0].most();
        assert!(lap >= SEAM / 2.0 - 1e-9, "{lap}");
    }
}

#[test]
fn a_cut_face_goes_on_along_the_contour_that_has_the_edge() {
    let [edge, hole] = ["M10 0L20 10H10Z", "M10 0L11 5L12 5Z"].map(|d| BezPath::from_svg(d).unwrap());
    for contours in [[&edge, &hole], [&hole, &edge]] {
        let outline = PathData::from_bezpath(&contours.into_iter().flat_map(|c| c.iter()).collect());
        let way = leaving(&outline, Point::new(10.0, 0.0), Vec2::new(0.0, 1.0)).unwrap();
        assert!(near(way.x, way.y) && way.x > 0.0, "{way:?}");
        // No contour has an edge along the page's top there.
        assert_eq!(leaving(&outline, Point::new(10.0, 0.0), Vec2::new(1.0, 0.0)), None);
    }
}

#[test]
fn a_lap_past_more_faces_than_are_looked_at_stays_on_them() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let rows = |count: u32, width: f64| -> Vec<Vec<Point>> {
        (0..count).map(|k| corners(Rect::new(10.0 + f64::from(k) * width, 0.0, 10.0 + f64::from(k + 1) * width, 10.0))).collect()
    };
    for (count, width, least, most) in [(40, 0.005, 0.1, 0.2), (20, 0.02, SEAM / 2.0 - 1e-9, 0.4)] {
        let pages = rows(count, width);
        let mut edges = edges_of(&[face(0, &square)]);
        pages.iter().for_each(|page| edges.add(face(0, page)));
        let lap = edges.reach(face(0, &square), SEAM)[0].most();
        assert!(lap >= least && lap <= most, "{count} faces: {lap}");
    }
}

#[test]
fn a_part_past_the_sweep_budget_is_still_cut_to_the_outline_of_its_face() {
    let (left, right) = (corners(Rect::new(0.0, 0.0, 10.0, 10.0)), corners(Rect::new(10.0, 0.0, 20.0, 10.0)));
    let own = PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 8.0).to_path(0.1));
    let cut = Face { outline: Some(&own), ..face(0, &left) };
    let [reach, _] = edges_of(&[cut, face(0, &right)]).reach(cut, SEAM);
    let rim = with_strips(Some(&own), &left, &reach).unwrap();
    let window = corners(Rect::new(-5.0, -5.0, 15.0, 15.0));
    let steps = (window.len() + super::super::anchors(&rim)).pow(2);
    for (start, rim, laps, charged) in [
        (MAX_SURFACE_CUTS - steps, &rim, true, steps),
        (MAX_SURFACE_CUTS - steps + 1, &rim, false, 0),
        // The cut to the outline alone does not count.
        (0, &own, false, 0),
    ] {
        let cuts = vec![Cuts { contours: vec![window.clone()], window: &window, own: &left }];
        let (mut points, mut work) = (0, start);
        let (path, _) = part(cuts, &|_, p| p, FillRule::NonZero, (Some(rim), Some(&own)), (&mut points, &mut work)).unwrap();
        let covers = |x: f64, y: f64| path.winding(Point::new(x, y)) != 0;
        assert_eq!((covers(10.1, 4.0), work - start, points), (laps, charged, 0), "{path:?}");
        assert!(covers(9.9, 4.0) && !covers(9.9, 9.0) && !covers(10.1, 9.0), "{path:?}");
    }
}

#[test]
fn half_of_a_lapped_face_ends_at_the_moved_diagonal_and_at_the_face() {
    let face = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let toward = face[3];
    let line = moved((face[0], face[2], toward), 0.5f64.sqrt());
    let half = beside(&face, line);
    // The diagonal moves by 1 along each side: the triangle it cuts off has sides of 9.
    assert!(near(turn(&half).abs(), 200.0 - 81.0), "{half:?}");
    assert!(!half.iter().any(|p| p.x < 0.0 || p.y < 0.0 || p.x > 10.0 || p.y > 10.0), "{half:?}");
    // The other half, from the other side of the line as it was, meets it there.
    let other = beside(&face, moved((face[0], face[2], face[1]), 0.0));
    assert!(near(turn(&other).abs(), 100.0), "{other:?}");
}

#[test]
fn a_lapped_polygon_moves_its_edges_out_and_cuts_off_its_sharp_corners() {
    let square = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(lapped(&square, &by([0.0; 4])), None);
    // Either way round, the last edge is the left one, and it moves out by 1.
    let mut back = square.clone();
    back.reverse();
    for page in [&square, &back] {
        let grown = lapped(page, &by([0.0, 0.0, 0.0, 1.0])).unwrap();
        assert!(near(turn(&grown), turn(page) * 1.1), "{grown:?}");
        assert!(!grown.iter().any(|p| p.x < -1.0 - 1e-9 || p.x > 10.0 + 1e-9), "{grown:?}");
    }
    // The long edges of a wedge of 1 in 10 would meet 20 past its tip.
    let wedge = [Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 10.0)];
    let grown = lapped(&wedge, &by([1.0, 0.0, 1.0])).unwrap();
    let reach = grown.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    assert!(reach < 0.0 && reach > -2.0, "{grown:?}");
}

#[test]
fn the_strips_join_the_outline_they_lie_beside() {
    let page = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    let reach = Reach { page: lapped(&page, &by([0.0, 0.0, 0.0, 1.0])), ..Reach::default() };
    // The right side of the outline bows out of the polygon by an area of its own.
    let bowed = BezPath::from_svg("M0 0L10 0C12 3 12 7 10 10L0 10Z").unwrap();
    let all = Rect::new(-5.0, -5.0, 20.0, 20.0).to_path(0.1);
    for outline in [&bowed, &bowed.reverse_subpaths()] {
        let area = with_strips(Some(&PathData::from_bezpath(outline)), &page, &reach).unwrap();
        let filled = inside(&all, FillRule::NonZero, &area).unwrap().area().abs();
        assert!((filled - bowed.area().abs() - 10.0).abs() < 1e-3, "{filled}");
    }
}

#[test]
fn edges_with_nothing_beside_them_are_found_and_cleared() {
    let window = corners(Rect::new(0.0, 0.0, 10.0, 10.0));
    // A band across the window that is a hole in it, one way round and the other.
    let hole = corners(Rect::new(0.0, 3.0, 10.0, 7.0));
    let mut back = hole.clone();
    back.reverse();
    let ring = [window.clone(), back];
    assert!(bridged(&ring, &window, FillRule::NonZero));
    assert!(bridged(&[window.clone(), hole.clone()], &window, FillRule::EvenOdd));
    // Under Non-zero the same band the same way round is filled, and one contour has no hole.
    assert!(!bridged(&[window.clone(), hole], &window, FillRule::NonZero));
    assert!(!bridged(std::slice::from_ref(&window), &window, FillRule::EvenOdd));
    // One contour with two arms that meet outside the window runs over itself along the side.
    let arms = [(-5.0, 0.0), (10.0, 0.0), (10.0, 3.0), (-2.0, 3.0), (-2.0, 7.0), (10.0, 7.0), (10.0, 10.0), (-5.0, 10.0)].map(Point::from);
    assert!(bridged(&[super::super::map_art::clip_convex(&arms, &window)], &window, FillRule::NonZero));

    let mut path = BezPath::new();
    ring.iter().for_each(|c| contour(&mut path, c, turn(c).signum()));
    let (clear, rule) = cleared(path, FillRule::NonZero);
    assert_eq!(rule, FillRule::NonZero);
    assert!((clear.area().abs() - 60.0).abs() < 1e-3);
    let across = |p: Point| p.y > 3.1 && p.y < 6.9;
    assert!(!clear.segments().any(|s| (0..=10).any(|i| across(s.eval(f64::from(i) / 10.0)))), "{clear:?}");
}

#[test]
fn edges_that_run_back_over_the_one_before_are_left_out() {
    let of = |d: &str| without_spurs(&PathData::from_bezpath(&BezPath::from_svg(d).unwrap()));
    for (spurs, plain) in [
        // From a corner and from the middle of a side, and one in two steps.
        ("M0 0L10 0L15 0L10 0L10 10Z", "M0 0L10 0L10 10Z"),
        ("M0 0L10 0L10 5L15 5L10 5L10 10Z", "M0 0L10 0L10 5L10 10Z"),
        ("M0 0L10 0L15 5L15 9L15 5L10 0L10 10Z", "M0 0L10 0L10 10Z"),
        // Where the contour starts.
        ("M-5 0L0 0L10 0L10 10L0 0Z", "M0 0L10 0L10 10Z"),
        // A curve is no part of a spur.
        ("M0 0L10 0C12 3 12 7 10 10L15 10L10 10Z", "M0 0L10 0C12 3 12 7 10 10Z"),
        // Nothing but a spur.
        ("M0 0L10 0L5 0Z", ""),
    ] {
        assert_eq!(of(spurs).to_svg(), of(plain).to_svg(), "{spurs}");
    }
    assert_eq!(of("M0 0L10 0L10 10Z").area().abs(), 50.0);
}

#[test]
fn a_path_past_working_out_keeps_its_rule() {
    let mut path = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    path.move_to((0.0, 0.0));
    path.line_to((f64::NAN, 0.0));
    assert_eq!(cleared(path, FillRule::EvenOdd).1, FillRule::EvenOdd);
}
