use craft_geom::{BezPath, FillRule, PathData, Point, Rect};

use super::super::{Extrude, Inflate, Revolve, View};
use super::{extrude_mesh_art, inflate_mesh_art, plane_mesh_art, revolve_mesh_art};
use crate::mesh::MeshPart;
use crate::{Edge, extrude_mesh, inflate_meshes, plane_mesh, revolve_mesh};

/// A 60 × 40 rectangle, 10 pt right and 20 pt down.
fn rectangle() -> (PathData, Rect) {
    let mut b = BezPath::new();
    b.move_to((10.0, 20.0));
    b.line_to((70.0, 20.0));
    b.line_to((70.0, 60.0));
    b.line_to((10.0, 60.0));
    b.close_path();
    (PathData::from_bezpath(&b), Rect::new(10.0, 20.0, 70.0, 60.0))
}

fn turned() -> View {
    View { rotation_x: -30.0, rotation_y: 40.0, rotation_z: 10.0, perspective: 60.0, ..View::default() }
}

/// How far `p` is from the outline of `r`.
fn off_outline(p: Point, r: Rect) -> f64 {
    let inside = (p.x - r.x0).min(r.x1 - p.x).min(p.y - r.y0).min(r.y1 - p.y);
    inside.abs()
}

/// The art point of each corner of the triangles of `mesh` on `part`.
fn on_part(mesh: &crate::Mesh, art: &[Point], part: MeshPart) -> Vec<Point> {
    assert_eq!(art.len(), mesh.positions.len());
    mesh.triangles.iter().zip(&mesh.parts).filter(|(_, p)| **p == part).flat_map(|(t, _)| t.map(|i| art[i as usize])).collect()
}

/// The walls and the back of a twisted and tapered solid show the outline they are built from.
#[test]
fn an_extruded_solids_corners_lie_on_the_outline_of_its_art() {
    let (path, bounds) = rectangle();
    let options = Extrude { depth: 80.0, twist: 50.0, taper: 0.4, bevel: None, ..Extrude::default() };
    let mesh = extrude_mesh(&path, FillRule::NonZero, bounds, options, turned()).unwrap();
    let art = extrude_mesh_art(&mesh, bounds, options, turned());
    for part in [MeshPart::Front, MeshPart::Back, MeshPart::Side] {
        let points = on_part(&mesh, &art, part);
        assert!(!points.is_empty(), "{part:?}");
        for p in points {
            assert!(off_outline(p, bounds) < 1e-6, "{part:?} {p:?}");
        }
    }
}

#[test]
fn a_turned_plane_shows_its_art_and_a_solid_without_depth_is_that_plane() {
    let (path, bounds) = rectangle();
    let mesh = plane_mesh(&path, FillRule::NonZero, bounds, turned()).unwrap();
    let flat = Extrude { depth: 0.0, twist: 50.0, taper: 0.4, ..Extrude::default() };
    let art = plane_mesh_art(&mesh, bounds, turned());
    assert_eq!(art, extrude_mesh_art(&mesh, bounds, flat, turned()));
    let front = on_part(&mesh, &art, MeshPart::Front);
    assert_eq!(front.len(), 6);
    for p in front {
        assert!(off_outline(p, bounds) < 1e-6, "{p:?}");
    }
}

/// A puffed front reaches past the solid's depth, and shows the art straight behind it.
#[test]
fn an_inflated_solids_corners_lie_inside_its_art() {
    let (path, bounds) = rectangle();
    let options = Inflate { depth: 30.0, volume: 60.0, both_sides: true, twist: 40.0, taper: 0.5, ..Inflate::default() };
    let mesh = inflate_meshes(&[(&path, FillRule::NonZero)], bounds, options, turned()).next().unwrap().unwrap();
    let art = inflate_mesh_art(&mesh, bounds, options, turned());
    let grown = bounds.inflate(1e-6, 1e-6);
    for part in [MeshPart::Front, MeshPart::Back, MeshPart::Side] {
        let points = on_part(&mesh, &art, part);
        assert!(!points.is_empty(), "{part:?}");
        for p in points {
            assert!(grown.contains(p), "{part:?} {p:?}");
        }
    }
}

/// Every corner of the side shows the profile that sweeps through it, whichever edge the axis
/// stands by.
#[test]
fn a_revolved_sides_corners_lie_on_the_outline_of_its_profile() {
    let (path, bounds) = rectangle();
    for edge in [Edge::Left, Edge::Right] {
        let options = Revolve { angle: 200.0, offset: 15.0, edge, rotation_x: 25.0, rotation_y: -35.0, rotation_z: 5.0, ..Revolve::default() };
        let mesh = revolve_mesh(&path, FillRule::NonZero, bounds, options).unwrap();
        let art = revolve_mesh_art(&mesh, bounds, options);
        for part in [MeshPart::Side, MeshPart::Cut] {
            let points = on_part(&mesh, &art, part);
            assert!(!points.is_empty(), "{edge:?} {part:?}");
            for p in points {
                assert!(off_outline(p, bounds) < 1e-6, "{edge:?} {part:?} {p:?}");
            }
        }
    }
}

#[test]
fn a_revolves_end_cap_shows_the_end_of_the_profile_it_closes() {
    let mut line = BezPath::new();
    line.move_to((50.0, 0.0));
    line.line_to((50.0, 100.0));
    let bounds = Rect::new(50.0, 0.0, 50.0, 100.0);
    let options = Revolve { offset: 30.0, rotation_x: 25.0, ..Revolve::default() };
    let mesh = revolve_mesh(&PathData::from_bezpath(&line), FillRule::NonZero, bounds, options).unwrap();
    let caps = on_part(&mesh, &revolve_mesh_art(&mesh, bounds, options), MeshPart::Cap);
    assert!(!caps.is_empty());
    for p in &caps {
        let end = if p.y < 50.0 { 0.0 } else { 100.0 };
        assert!((p.x - 50.0).abs() < 1e-6 && (p.y - end).abs() < 1e-6, "{p:?}");
    }
    assert!(caps.iter().any(|p| p.y < 50.0) && caps.iter().any(|p| p.y > 50.0), "both ends are closed");
}
