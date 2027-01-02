use craft_geom::{BezPath, FillRule, PathData, Point, Rect};

use super::super::{Extrude, Facet, PlanarFace, View, extrude, plane};
use super::{FaceMap, MeshFace, NEAREST, extrude_face_map, extrude_mesh_face, plane_face_map, plane_mesh_face, revolve_face_map};

fn square() -> (PathData, Rect) {
    let mut b = BezPath::new();
    b.move_to((10.0, 20.0));
    b.line_to((70.0, 20.0));
    b.line_to((70.0, 60.0));
    b.line_to((10.0, 60.0));
    b.close_path();
    let p = PathData::from_bezpath(&b);
    let r = p.bounds().unwrap();
    (p, r)
}

fn turned(perspective: f64) -> View {
    View { rotation_x: -30.0, rotation_y: 40.0, rotation_z: 10.0, perspective, ..View::default() }
}

fn corners(r: Rect) -> [Point; 4] {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// Every corner of `face` is where the map takes one of the art's corners.
fn lands_on(face: &Facet, map: &FaceMap, art: [Point; 4]) {
    for c in face.contours.iter().flatten() {
        let near = art.iter().filter_map(|p| map.to_page(*p)).map(|q| q.distance(*c)).fold(f64::INFINITY, f64::min);
        assert!(near < 1e-6, "facet corner {c:?} is {near} from every mapped corner");
    }
}

fn end(facets: &[Facet], end: PlanarFace) -> Option<&Facet> {
    facets.iter().find(|f| f.end == Some(end))
}

#[test]
fn the_front_cap_is_where_the_map_takes_the_art() {
    let (path, bounds) = square();
    for perspective in [0.0, 60.0, 140.0] {
        let view = turned(perspective);
        let facets = extrude(&path, FillRule::NonZero, bounds, Extrude::default(), view).unwrap();
        let map = extrude_face_map(bounds, Extrude::default(), view, PlanarFace::Front).unwrap();
        let front = end(&facets, PlanarFace::Front).unwrap();
        assert!(map.visible && !front.away);
        lands_on(front, &map, corners(bounds));
        assert_eq!(map.is_affine(), perspective == 0.0);
    }
}

#[test]
fn the_back_cap_follows_the_twist_and_taper() {
    let (path, bounds) = square();
    let options = Extrude { twist: 35.0, taper: 0.5, ..Extrude::default() };
    // Seen from behind, the back cap faces the viewer and the front does not.
    let view = View { rotation_y: 160.0, perspective: 50.0, ..turned(0.0) };
    let facets = extrude(&path, FillRule::NonZero, bounds, options, view).unwrap();
    let back = end(&facets, PlanarFace::Back).unwrap();
    let map = extrude_face_map(bounds, options, view, PlanarFace::Back).unwrap();
    assert!(map.visible);
    assert!(!extrude_face_map(bounds, options, view, PlanarFace::Front).unwrap().visible);
    assert!(end(&facets, PlanarFace::Front).is_none_or(|f| f.away));
    lands_on(back, &map, corners(bounds));
}

#[test]
fn a_plane_has_only_a_front_and_a_hollow_solid_none() {
    let (path, bounds) = square();
    let view = turned(80.0);
    let facets = plane(&path, FillRule::NonZero, bounds, view).unwrap();
    let map = plane_face_map(bounds, view).unwrap();
    lands_on(end(&facets, PlanarFace::Front).unwrap(), &map, corners(bounds));
    let flat = Extrude { depth: 0.0, ..Extrude::default() };
    assert_eq!(extrude_face_map(bounds, flat, view, PlanarFace::Front), Some(map));
    assert_eq!(extrude_face_map(bounds, flat, view, PlanarFace::Back), None);
    let hollow = Extrude { cap: false, ..Extrude::default() };
    assert_eq!(extrude_face_map(bounds, hollow, view, PlanarFace::Front), None);
    let facets = extrude(&path, FillRule::NonZero, bounds, hollow, view).unwrap();
    // A hollow extrusion still draws its sides, and none of them is an end.
    assert!(!facets.is_empty() && facets.iter().all(|f| f.end.is_none()));
}

/// The two cut faces of a partial sweep lie where their maps take the region between the profile and
/// the axis, and each is seen when its map says so. A full or hollow sweep has none.
#[test]
fn the_cut_faces_of_a_sweep_are_where_their_maps_take_the_profile() {
    use crate::{Edge, Revolve, revolve_facets};
    let mut b = BezPath::new();
    b.move_to((30.0, 0.0));
    b.line_to((30.0, 50.0));
    let (path, bounds) = (PathData::from_bezpath(&b), Rect::new(10.0, 0.0, 50.0, 50.0));
    for edge in [Edge::Left, Edge::Right] {
        let axis = if edge == Edge::Left { bounds.x0 } else { bounds.x1 };
        let region = Rect::new(axis.min(30.0), 0.0, axis.max(30.0), 50.0);
        let mut seen = [0; 2];
        for (rotation_y, perspective) in [(0.0, 0.0), (50.0, 0.0), (160.0, 80.0), (-60.0, 60.0)] {
            let o = Revolve { map_runs: true, edge, angle: 200.0, rotation_x: -20.0, rotation_y, perspective, ..Revolve::default() };
            let facets = revolve_facets(&path, bounds, o).unwrap();
            for (count, face) in seen.iter_mut().zip([PlanarFace::Front, PlanarFace::Back]) {
                let map = revolve_face_map(bounds, o, face).unwrap();
                lands_on(end(&facets, face).unwrap(), &map, corners(region));
                // Seen, the front shows the profile the way round it is drawn, and the back mirrored.
                let on_page = corners(region).map(|p| map.to_page(p).unwrap());
                let drawn_way = (on_page[1] - on_page[0]).cross(on_page[2] - on_page[0]) > 0.0;
                assert_eq!(map.visible, drawn_way == (face == PlanarFace::Front), "{edge:?} {face:?} at {rotation_y}");
                *count += usize::from(map.visible);
            }
        }
        assert!(seen.iter().all(|n| *n > 0), "{edge:?}: {seen:?}");
    }
    let whole = Revolve::default();
    let hollow = Revolve { angle: 200.0, cap_ends: false, ..whole };
    assert!([whole, hollow].iter().all(|o| revolve_face_map(bounds, *o, PlanarFace::Front).is_none()));
}

#[test]
fn page_points_map_back_to_the_art() {
    let (_, bounds) = square();
    for perspective in [0.0, 120.0] {
        let map = extrude_face_map(bounds, Extrude::default(), turned(perspective), PlanarFace::Front).unwrap();
        for p in [Point::new(10.0, 20.0), Point::new(45.0, 33.0), Point::new(-200.0, 400.0)] {
            let q = map.to_page(p).unwrap();
            let back = map.to_art(q).unwrap();
            assert!(back.distance(p) < 1e-6, "{p:?} came back as {back:?}");
        }
    }
}

#[test]
fn the_local_affine_map_matches_the_face_near_its_point() {
    let (_, bounds) = square();
    let flat = extrude_face_map(bounds, Extrude::default(), turned(0.0), PlanarFace::Front).unwrap();
    let m = flat.local_affine(Point::new(40.0, 40.0)).unwrap();
    for p in corners(bounds) {
        assert!((m * p).distance(flat.to_page(p).unwrap()) < 1e-9);
    }
    let deep = extrude_face_map(bounds, Extrude::default(), turned(120.0), PlanarFace::Front).unwrap();
    let at = Point::new(40.0, 40.0);
    let [a, b, c, d, ..] = deep.local_affine(at).unwrap().as_coeffs();
    let h = 1e-4;
    let slope = |dx: f64, dy: f64| {
        let (p, q) = (deep.to_page(Point::new(at.x + dx, at.y + dy)).unwrap(), deep.to_page(Point::new(at.x - dx, at.y - dy)).unwrap());
        ((p.x - q.x) / (2.0 * h), (p.y - q.y) / (2.0 * h))
    };
    let ((ax, bx), (cy, dy)) = (slope(h, 0.0), slope(0.0, h));
    for (got, want) in [(a, ax), (b, bx), (c, cy), (d, dy)] {
        assert!((got - want).abs() < 1e-6, "{got} against {want}");
    }
    assert!((deep.local_affine(at).unwrap() * at).distance(deep.to_page(at).unwrap()) < 1e-9);
}

#[test]
fn a_point_behind_the_eye_has_no_page_point() {
    let (_, bounds) = square();
    // Seen almost edge-on at the widest perspective, far points of the plane pass behind the eye.
    let view = View { rotation_x: -89.0, perspective: 160.0, ..turned(0.0) };
    let map = plane_face_map(bounds, view).unwrap();
    assert!(map.to_page(Point::new(40.0, -1e6)).is_none() || map.to_page(Point::new(40.0, 1e6)).is_none());
}

#[test]
fn a_page_point_nearer_the_eye_than_the_page_map_allows_has_no_art_point() {
    let (_, bounds) = square();
    let view = View { rotation_x: -89.0, perspective: 160.0, ..turned(0.0) };
    let map = plane_face_map(bounds, view).unwrap();
    let limit = map.eye.unwrap() * NEAREST;
    // An art point in front of the eye, but at half the nearest depth `to_page` maps.
    let [a, b, c] = map.rows[2];
    let p0 = bounds.center();
    let t = (limit / 2.0 - (a * p0.x + b * p0.y + c)) / (a * a + b * b);
    let p = Point::new(p0.x + t * a, p0.y + t * b);
    let [u, v, w] = map.homogeneous(p);
    assert!(w > 0.0 && w < limit, "{w}");
    assert_eq!(map.to_page(p), None);
    let q = Point::new(map.origin.x + u / w, map.origin.y + v / w);
    assert_eq!(map.to_art(q), None, "the inverse map takes {q:?} back to an art point the page map has no point for");
}

/// The art point of every corner of each triangle of `mesh` that `face` takes, and how many
/// triangles it takes.
fn mesh_art(mesh: &crate::Mesh, face: &MeshFace) -> (Vec<Point>, usize) {
    let (mut points, mut taken) = (vec![], 0);
    for t in &mesh.triangles {
        let corners: Option<Vec<Point>> = t.iter().map(|&i| face.art_point(mesh.positions[i as usize], mesh.normals[i as usize])).collect();
        if let Some(c) = corners {
            points.extend(c);
            taken += 1;
        }
    }
    (points, taken)
}

#[test]
fn a_caps_mesh_corners_go_back_to_the_art_they_were_made_from() {
    let (path, bounds) = square();
    let bevel = crate::Bevel { width: 4.0, height: 4.0, ..Default::default() };
    let options = Extrude { twist: 30.0, taper: 0.5, bevel: Some(bevel), ..Extrude::default() };
    let view = turned(40.0);
    let mesh = crate::extrude_mesh(&path, FillRule::NonZero, bounds, options, view).unwrap();
    // The bevel's width sets the walls, and the back cap, out from the front's outline.
    let outset = bounds.inflate(4.0, 4.0);
    for (face, cap) in [(PlanarFace::Front, bounds), (PlanarFace::Back, outset)] {
        let mesh_face = extrude_mesh_face(bounds, options, view, face).unwrap();
        let (points, taken) = mesh_art(&mesh, &mesh_face);
        // A square cap is two triangles, and none of the bevel's or the walls' triangles are
        // taken. The art points undo the back's twist and taper.
        assert_eq!(taken, 2, "{face:?}");
        for p in points {
            let near = corners(cap).iter().map(|c| c.distance(p)).fold(f64::INFINITY, f64::min);
            assert!(near < 1e-6, "{face:?}: {p:?} is {near} from the cap's corners");
        }
    }
    // A hollow solid has no caps, and a plane's mesh has only the front, facing either way.
    assert_eq!(extrude_mesh_face(bounds, Extrude { cap: false, ..options }, view, PlanarFace::Front), None);
    let plane = crate::plane_mesh(&path, FillRule::NonZero, bounds, view).unwrap();
    let (points, taken) = mesh_art(&plane, &plane_mesh_face(bounds, view).unwrap());
    assert_eq!(taken, plane.triangles.len());
    assert!(points.iter().all(|p| corners(bounds).iter().any(|c| c.distance(*p) < 1e-6)), "{points:?}");
    assert_eq!(extrude_mesh_face(bounds, Extrude { depth: 0.0, ..options }, view, PlanarFace::Back), None);
}

#[test]
fn a_cap_far_from_the_page_origin_takes_none_of_a_step_bevels_treads() {
    let (path, bounds) = square();
    let far = craft_geom::kurbo::Affine::translate((1e7, 1e7));
    let path = PathData::from_bezpath(&(far * path.to_bezpath()));
    let bounds = far.transform_rect_bbox(bounds);
    let bevel = crate::Bevel { width: 4.0, height: 4.0, shape: crate::BevelShape::Step, ..Default::default() };
    let options = Extrude { bevel: Some(bevel), ..Extrude::default() };
    let view = turned(0.0);
    let mesh = crate::extrude_mesh(&path, FillRule::NonZero, bounds, options, view).unwrap();
    let mesh_face = extrude_mesh_face(bounds, options, view, PlanarFace::Front).unwrap();
    let (points, taken) = mesh_art(&mesh, &mesh_face);
    // The treads face the same way as the cap, a few points behind it: only the cap's two
    // triangles are taken, wherever the art lies on the page.
    assert_eq!(taken, 2);
    for p in points {
        let near = corners(bounds).iter().map(|c| c.distance(p)).fold(f64::INFINITY, f64::min);
        assert!(near < 1e-6, "{p:?} is {near} from the cap's corners");
    }
}

#[test]
fn the_mapped_part_of_a_rectangle_stops_before_the_eye() {
    let (_, bounds) = square();
    let view = View { rotation_x: -89.0, perspective: 160.0, ..turned(0.0) };
    let map = plane_face_map(bounds, view).unwrap();
    let r = Rect::new(-1e6, -1e6, 1e6, 1e6);
    let part = map.mapped_part(r).unwrap();
    // Some of the rectangle passes behind the eye, and every corner of what is left maps.
    assert!((3..=5).contains(&part.len()));
    assert!(part.iter().all(|p| map.to_page(*p).is_some()), "{part:?}");
    assert!(corners(r).iter().any(|p| !part.contains(p)));
    // Without perspective, all of it maps.
    let flat = plane_face_map(bounds, View { perspective: 0.0, ..view }).unwrap();
    assert_eq!(flat.mapped_part(r).map(|p| p.len()), Some(4));
}
