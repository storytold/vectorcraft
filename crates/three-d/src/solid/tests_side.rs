use craft_geom::{BezPath, FillRule, PathData, Point, Rect};

use super::super::{Bevel, BevelShape, Extrude, SurfaceKind, View, extrude, extrude_side_size, extrude_surfaces};
use super::{across_steps, along_ring, longest};
use crate::mesh::{MeshPart, extrude_meshed};

fn square(r: Rect, hole: Option<Rect>) -> PathData {
    let mut b = BezPath::new();
    b.move_to((r.x0, r.y0));
    b.line_to((r.x1, r.y0));
    b.line_to((r.x1, r.y1));
    b.line_to((r.x0, r.y1));
    b.close_path();
    if let Some(h) = hole {
        b.move_to((h.x0, h.y0));
        b.line_to((h.x0, h.y1));
        b.line_to((h.x1, h.y1));
        b.line_to((h.x1, h.y0));
        b.close_path();
    }
    PathData::from_bezpath(&b)
}

/// The bevel surfaces of an upright hole are as high as the bevel is deep, without the flat parts
/// of a Step bevel that only the outline has, and the cells of the hole's faces fill them.
#[test]
fn the_bevel_surfaces_of_an_upright_hole_leave_out_its_flat_parts() {
    let (bounds, hole) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(49.0, 25.0, 51.0, 75.0));
    let path = square(bounds, Some(hole));
    let bevel = Bevel { shape: BevelShape::Step, width: 6.0, height: 4.0, inside: true, ..Bevel::default() };
    let o = Extrude { depth: 40.0, bevel: Some(bevel), map_surfaces: true, upright_holes: 2.0, ..Extrude::default() };
    let surfaces = extrude_surfaces(&path, FillRule::NonZero, bounds, o).unwrap();
    // Two caps, then a wall for each side of the outline and of the hole, then their bevels.
    assert_eq!(surfaces.len(), 18);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(surfaces[10..14].iter().all(|s| near(s.height, 10.0)), "{surfaces:?}");
    assert!(surfaces[14..18].iter().all(|s| near(s.height, 4.0)), "{surfaces:?}");
    // Turned so that a wall of the hole and its bevel face the viewer.
    let view = View { rotation_x: 0.0, rotation_y: 40.0, rotation_z: 0.0, perspective: 0.0, ..View::default() };
    let faces = extrude(&path, FillRule::NonZero, bounds, Extrude { hidden: true, ..o }, view).unwrap();
    let down = faces.iter().filter_map(|f| f.cell.as_ref()).filter(|c| c.surface >= 14).flat_map(|c| &c.uv).map(|q| q.y).fold(0.0, f64::max);
    assert!(near(down, 4.0), "{down}");
}

#[test]
fn an_upright_hole_with_flat_bevels_has_numbered_side_walls() {
    let (bounds, hole) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(49.0, 25.0, 51.0, 75.0));
    let path = square(bounds, Some(hole));
    let bevel = Bevel { width: 6.0, height: 0.0, inside: true, both_sides: true, ..Bevel::default() };
    let o = Extrude { depth: 40.0, bevel: Some(bevel), map_surfaces: true, upright_holes: 2.0, ..Extrude::default() };
    let view = View { rotation_x: 0.0, rotation_y: 0.0, rotation_z: 0.0, perspective: 0.0, ..View::default() };
    let surfaces = extrude_surfaces(&path, FillRule::NonZero, bounds, o).unwrap();
    let (mesh, cells) = extrude_meshed(&path, FillRule::NonZero, bounds, o, view).unwrap().mesh_numbered().unwrap();
    assert_eq!(mesh.triangles.len(), cells.len());
    let mut wall = 0;
    for ((triangle, part), cell) in mesh.triangles.iter().zip(&mesh.parts).zip(&cells) {
        let points = triangle.map(|i| mesh.positions[i as usize]);
        if points.iter().all(|q| (q[0] + 1.0).abs() < 1e-6) && points.iter().any(|q| q[2] < 0.0) && points.iter().any(|q| q[2] > 0.0) {
            wall += 1;
            assert_eq!(*part, MeshPart::Side);
            let (surface, uv) = cell.as_ref().expect("the hole's wall has map cells");
            assert_eq!(surfaces[*surface].kind, SurfaceKind::Wall);
            assert!((surfaces[*surface].height - o.depth).abs() < 1e-6);
            assert!(uv.iter().any(|p| p.y.abs() < 1e-6) && uv.iter().any(|p| (p.y - o.depth).abs() < 1e-6));
        }
    }
    assert!(wall > 0);
}

/// x is 0 at the top of the middle line and grows clockwise on the page; the side is cut at the
/// anchor nearest half way around (the first of two equally near).
#[test]
fn x_runs_clockwise_from_the_top_middle() {
    let ring = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
    assert_eq!(along_ring(&ring).unwrap(), vec![[-5.0, 5.0], [5.0, 15.0], [-25.0, -15.0], [-15.0, -5.0]]);
    // The same outline run the other way gives each point the same x, apart from the seam, which
    // is now at (0, 10), its first anchor of the two equally near.
    let back: Vec<Point> = ring.iter().rev().copied().collect();
    let x = along_ring(&back).unwrap();
    assert_eq!(x, vec![[25.0, 15.0], [15.0, 5.0], [5.0, -5.0], [-5.0, -15.0]]);
    assert_eq!(along_ring(&[Point::ZERO, Point::ZERO]), None);
}

#[test]
fn y_runs_across_the_steps_from_their_middle() {
    // A 4 × 3 pt bevel step, then 20 pt of wall, on a solid 30 pt deep.
    let y = across_steps(&[(0.0, 0.0), (-4.0, 0.1), (-4.0, 0.1 + 20.0 / 30.0)], 30.0);
    let expected = [-12.5, -7.5, 12.5];
    for (a, b) in y.iter().zip(expected) {
        assert!((a - b).abs() < 1e-9, "{y:?}");
    }
}

/// With graphics on the side, every piece of the walls of the longest contour carries its place on
/// the side unrolled, and no other facet does: x along the outline and y from the front to the back.
#[test]
fn the_longest_contours_walls_carry_their_place_on_the_side() {
    let (outer, inner) = (Rect::new(0.0, 0.0, 100.0, 60.0), Rect::new(30.0, 20.0, 70.0, 40.0));
    let path = square(outer, Some(inner));
    let o = Extrude { depth: 40.0, map_surface: true, ..Extrude::default() };
    // Seen from above: the top wall faces the viewer and keeps its x on the page.
    let top = View { rotation_x: -90.0, ..View::default() };
    let facets = extrude(&path, FillRule::NonZero, outer, o, top).unwrap();
    let cells: Vec<_> = facets.iter().filter_map(|f| f.surface.as_ref().map(|c| (f, c))).collect();
    assert!(!cells.is_empty());
    assert!(cells.iter().all(|(f, c)| f.side && f.end.is_none() && c.uv.len() == 4 && c.page.len() == 4));
    let seen: Vec<_> = cells.iter().filter(|(_, c)| c.outward).collect();
    assert_eq!(seen.len(), 1, "only the top wall of the outline faces the viewer");
    for (_, c) in seen {
        for (uv, page) in c.uv.iter().zip(&c.page) {
            assert!((page.x - (50.0 + uv.x)).abs() < 1e-6, "{uv:?} {page:?}");
            assert!(uv.y.abs() <= 20.0 + 1e-9);
        }
    }
    // Only the outline's top wall is drawn (the walls seen edge-on have no area on the page, and the
    // bottom wall faces away); the hole's walls carry none. Without graphics no facet carries one.
    assert_eq!(cells.len(), 1);
    let turned = View { rotation_x: -60.0, rotation_y: 30.0, ..View::default() };
    let hollow = extrude(&path, FillRule::NonZero, outer, Extrude { cap: false, ..o }, turned).unwrap();
    let hollow: Vec<_> = hollow.iter().filter_map(|f| f.surface.as_ref()).collect();
    // A hollow solid shows the insides of its far walls: they carry a cell that is not outward.
    assert!(hollow.iter().any(|c| c.outward) && hollow.iter().any(|c| !c.outward), "{}", hollow.len());
    let plain = extrude(&path, FillRule::NonZero, outer, Extrude { map_surface: false, ..o }, top).unwrap();
    assert!(plain.iter().all(|f| f.surface.is_none()));
    assert_eq!(plain.len(), facets.len());
}

/// The corners of the mesh's walls carry their point of the side unrolled: x along the outline from
/// its top's middle, clockwise as the front is seen, y from the front to the back. The caps' and the
/// hole's triangles carry none.
#[test]
fn a_mesh_lays_out_the_walls_of_its_longest_contour() {
    let outer = Rect::new(0.0, 0.0, 100.0, 60.0);
    let path = square(outer, Some(Rect::new(30.0, 20.0, 70.0, 40.0)));
    let o = Extrude { depth: 40.0, map_surface: true, ..Extrude::default() };
    let front = View { rotation_x: 0.0, rotation_y: 0.0, rotation_z: 0.0, ..View::default() };
    let solid = extrude_meshed(&path, FillRule::NonZero, outer, o, front).unwrap();
    let (mesh, on) = solid.mesh_surface().unwrap();
    assert_eq!(on.len(), mesh.triangles.len());
    assert_eq!(mesh.triangles.len(), solid.mesh().unwrap().triangles.len());
    let mut laid = 0;
    for ((t, points), part) in mesh.triangles.iter().zip(&on).zip(&mesh.parts) {
        // About the solid's center, y up and z toward the viewer.
        let corners = t.map(|i| mesh.positions[i as usize]);
        let on_outline = |q: &[f64; 3]| (q[0].abs() - 50.0).abs() < 1e-9 || (q[1].abs() - 30.0).abs() < 1e-9;
        let outline = *part == MeshPart::Side && corners.iter().all(on_outline);
        assert_eq!(points.is_some(), outline, "{corners:?}");
        let Some(points) = points else { continue };
        laid += 1;
        for (q, p) in corners.iter().zip(points) {
            assert!((p.y + q[2]).abs() < 1e-9, "{q:?} {p:?}");
            // The top, the right, the bottom and the left wall, 320 pt around together.
            let around = if (q[1] - 30.0).abs() < 1e-9 {
                q[0]
            } else if (q[0] - 50.0).abs() < 1e-9 {
                80.0 - q[1]
            } else if (q[1] + 30.0).abs() < 1e-9 {
                160.0 - q[0]
            } else {
                q[1] - 80.0
            };
            let off = (p.x - around).rem_euclid(320.0);
            assert!(off < 1e-6 || off > 320.0 - 1e-6, "{q:?} {p:?}");
        }
        // No triangle reaches across the side's cut.
        let (lo, hi) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
        assert!(hi - lo < 100.0 + 1e-6, "{points:?}");
    }
    assert_eq!(laid, 8, "two triangles for each wall of the outline");
    // A solid with no side to lay out gives its mesh alone.
    for plain in [Extrude { map_surface: false, ..o }, Extrude { depth: 0.0, ..o }] {
        let (mesh, on) = extrude_meshed(&path, FillRule::NonZero, outer, plain, front).unwrap().mesh_surface().unwrap();
        assert!(!mesh.is_empty() && on.is_empty(), "{plain:?}");
    }
}

/// Every triangle of the mesh's side takes the corners, in space and on the side unrolled, that the
/// canvas cuts the drawn faces into to place the graphics, with bevels, twisted, tapered and hollow.
#[test]
fn a_meshs_side_matches_the_faces_the_canvas_draws() {
    let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
    let mut subpaths = craft_geom::shapes::ellipse(bounds).subpaths;
    subpaths.extend(square(Rect::new(30.0, 20.0, 70.0, 40.0), None).subpaths);
    let path = PathData::new(subpaths);
    let view = View { rotation_x: -25.0, rotation_y: 35.0, rotation_z: 10.0, perspective: 60.0, ..View::default() };
    let bevel = Bevel { shape: BevelShape::Rounded, width: 6.0, height: 5.0, both_sides: true, ..Bevel::default() };
    // `hidden` draws the faces turned away too, so the canvas has a face for each of the mesh's.
    let o = Extrude { depth: 40.0, map_surface: true, hidden: true, ..Extrude::default() };
    let round = |v: f64| (v * 1e6).round() as i64;
    for o in [
        o,
        Extrude { bevel: Some(bevel), ..o },
        Extrude { bevel: Some(Bevel { inside: true, both_sides: false, ..bevel }), cap: false, ..o },
        Extrude { taper: 0.5, ..o },
        Extrude { twist: 90.0, taper: 0.6, bevel: Some(bevel), ..o },
    ] {
        let solid = extrude_meshed(&path, FillRule::EvenOdd, bounds, o, view).unwrap();
        let mut drawn: Vec<[[i64; 5]; 3]> = vec![];
        for f in &solid.facets {
            let Some(cell) = &f.surface else { continue };
            assert_eq!((cell.uv.len(), f.view[0].len()), (4, 4));
            for t in [[0, 1, 2], [0, 2, 3]] {
                let mut corners = t.map(|i| {
                    let (uv, v) = (cell.uv[i], f.view[0][i]);
                    [round(uv.x), round(uv.y), round(v.0), round(-v.1), round(v.2)]
                });
                corners.sort_unstable();
                drawn.push(corners);
            }
        }
        let (mesh, on) = solid.mesh_surface().unwrap();
        assert_eq!(on.len(), mesh.triangles.len());
        let mut made: Vec<[[i64; 5]; 3]> = vec![];
        for (t, points) in mesh.triangles.iter().zip(&on) {
            let Some(points) = points else { continue };
            let mut corners = [0, 1, 2].map(|k| {
                let ([x, y, z], uv) = (mesh.positions[t[k] as usize], points[k]);
                [round(uv.x), round(uv.y), round(x), round(y), round(z)]
            });
            corners.sort_unstable();
            made.push(corners);
        }
        assert!(!made.is_empty(), "{o:?}");
        drawn.sort_unstable();
        made.sort_unstable();
        assert_eq!(made, drawn, "{o:?}");
    }
}

/// Every triangle on a numbered wall or bevel takes the surface and the corners, in space and on the
/// surface laid out flat, of the cell the canvas places a mapped symbol in. The caps carry none, and
/// neither does a solid without numbered walls.
#[test]
fn a_meshs_numbered_surfaces_match_the_cells_the_canvas_draws() {
    let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
    let mut subpaths = square(bounds, None).subpaths;
    subpaths.extend(craft_geom::shapes::ellipse(Rect::new(30.0, 20.0, 70.0, 40.0)).subpaths);
    let path = PathData::new(subpaths);
    let view = View { rotation_x: -25.0, rotation_y: 35.0, rotation_z: 10.0, perspective: 60.0, ..View::default() };
    let bevel = Bevel { shape: BevelShape::Rounded, width: 6.0, height: 5.0, ..Bevel::default() };
    // `hidden` draws the faces turned away too, so the canvas has a face for each of the mesh's.
    let o = Extrude { depth: 40.0, map_surfaces: true, hidden: true, ..Extrude::default() };
    let round = |v: f64| (v * 1e6).round() as i64;
    for o in [o, Extrude { bevel: Some(bevel), ..o }, Extrude { bevel: Some(Bevel { inside: true, ..bevel }), cap: false, ..o }] {
        let solid = extrude_meshed(&path, FillRule::EvenOdd, bounds, o, view).unwrap();
        let mut drawn: Vec<(usize, [[i64; 5]; 3])> = vec![];
        for f in &solid.facets {
            let Some(cell) = &f.cell else { continue };
            assert_eq!((cell.uv.len(), f.view[0].len()), (4, 4));
            for t in [[0, 1, 2], [0, 2, 3]] {
                let mut corners = t.map(|i| {
                    let (uv, v) = (cell.uv[i], f.view[0][i]);
                    [round(uv.x), round(uv.y), round(v.0), round(-v.1), round(v.2)]
                });
                corners.sort_unstable();
                drawn.push((cell.surface, corners));
            }
        }
        let (mesh, on) = solid.mesh_numbered().unwrap();
        assert_eq!(on.len(), mesh.triangles.len());
        assert_eq!(mesh.triangles, solid.mesh().unwrap().triangles);
        let mut made: Vec<(usize, [[i64; 5]; 3])> = vec![];
        for ((t, at), part) in mesh.triangles.iter().zip(&on).zip(&mesh.parts) {
            let Some((surface, points)) = at else { continue };
            assert!(!matches!(part, MeshPart::Front | MeshPart::Back), "a cap has no numbered wall");
            let mut corners = [0, 1, 2].map(|k| {
                let ([x, y, z], uv) = (mesh.positions[t[k] as usize], points[k]);
                [round(uv.x), round(uv.y), round(x), round(y), round(z)]
            });
            corners.sort_unstable();
            made.push((*surface, corners));
        }
        assert!(!made.is_empty(), "{o:?}");
        drawn.sort_unstable();
        made.sort_unstable();
        assert_eq!(made, drawn, "{o:?}");
        // The numbers run through every wall and bevel of the solid, after its caps.
        let mut numbers: Vec<usize> = made.iter().map(|(surface, _)| *surface).collect();
        numbers.dedup();
        let caps = if o.cap { 2 } else { 0 };
        let surfaces = extrude_surfaces(&path, FillRule::EvenOdd, bounds, o).unwrap().len();
        assert_eq!(numbers, (caps..surfaces).collect::<Vec<_>>(), "{o:?}");
    }
    for plain in [Extrude { map_surfaces: false, ..o }, Extrude { depth: 0.0, ..o }, Extrude { twist: 30.0, ..o }] {
        let (mesh, on) = extrude_meshed(&path, FillRule::EvenOdd, bounds, plain, view).unwrap().mesh_numbered().unwrap();
        assert!(!mesh.is_empty() && on.is_empty(), "{plain:?}");
    }
}

#[test]
fn the_side_measures_around_the_outline_and_across_the_bevels() {
    let outer = Rect::new(0.0, 0.0, 100.0, 60.0);
    let path = square(outer, None);
    let plain = Extrude { depth: 40.0, ..Extrude::default() };
    // The cut is at a bottom corner, 110 pt each way from the top's middle: 220 pt about x = 0
    // stay clear of it.
    assert_eq!(extrude_side_size(&path, FillRule::NonZero, outer, plain), Some((320.0, 40.0, 220.0)));
    // A 3 × 4 pt classic bevel outside adds its 5 pt slant and takes 4 pt of the wall.
    let bevel = Extrude { bevel: Some(Bevel { width: 3.0, height: 4.0, ..Bevel::default() }), ..plain };
    let (w, h, span) = extrude_side_size(&path, FillRule::NonZero, outer, bevel).unwrap();
    assert!((w - 320.0).abs() < 1e-9 && (h - 41.0).abs() < 1e-9 && (span - 220.0).abs() < 1e-9, "{w} {h} {span}");
    assert_eq!(extrude_side_size(&path, FillRule::NonZero, outer, Extrude { depth: 0.0, ..plain }), None);
    let rings = [&[Point::ZERO, Point::new(1.0, 0.0), Point::new(0.0, 1.0)][..], &[Point::ZERO, Point::new(5.0, 0.0), Point::new(0.0, 5.0)][..]];
    assert_eq!(longest(&rings), Some(1));
}

/// A hole with a longer outline than the shape around it takes no graphics: the side is that of the
/// outer walls, and the hole's walls stay plain.
#[test]
fn a_hole_longer_than_its_outline_is_not_the_side() {
    let outer = Rect::new(0.0, 0.0, 100.0, 100.0);
    // Teeth 60 pt high along the hole's top.
    let mut teeth: Vec<Point> = (0..=20).map(|k| Point::new(10.0 + 4.0 * f64::from(k), if k % 2 == 0 { 10.0 } else { 70.0 })).collect();
    teeth.extend([Point::new(90.0, 90.0), Point::new(10.0, 90.0)]);
    let mut subpaths = square(outer, None).subpaths;
    subpaths.push(craft_geom::SubPath::polyline(&teeth, true));
    let path = PathData::new(subpaths);
    let o = Extrude { depth: 40.0, map_surface: true, ..Extrude::default() };
    let (width, height, _) = extrude_side_size(&path, FillRule::EvenOdd, outer, o).unwrap();
    assert!((width - 400.0).abs() < 1e-6 && (height - 40.0).abs() < 1e-6, "{width} {height}");
    let front = View { rotation_x: 0.0, rotation_y: 0.0, rotation_z: 0.0, ..View::default() };
    let (mesh, on) = extrude_meshed(&path, FillRule::EvenOdd, outer, o, front).unwrap().mesh_surface().unwrap();
    let laid: Vec<_> = mesh.triangles.iter().zip(&on).filter(|(_, points)| points.is_some()).map(|(t, _)| *t).collect();
    assert_eq!(laid.len(), 8, "two triangles for each outer wall");
    for i in laid.into_iter().flatten() {
        let [x, y, _] = mesh.positions[i as usize];
        assert!((x.abs().max(y.abs()) - 50.0).abs() < 1e-6, "{x} {y}");
    }
}

#[test]
fn the_surfaces_of_a_solid_past_the_face_limit_are_refused_as_its_side_is() {
    // A star of `n` thin spikes: a bevel outside cuts each sharp tip square, adding a corner there.
    let star = |n: usize| {
        let mut b = BezPath::new();
        for i in 0..2 * n {
            let a = i as f64 * std::f64::consts::PI / n as f64;
            let r = if i % 2 == 0 { 1000.0 } else { 100.0 };
            if i == 0 { b.move_to((r * a.cos(), r * a.sin())) } else { b.line_to((r * a.cos(), r * a.sin())) }
        }
        b.close_path();
        PathData::from_bezpath(&b)
    };
    let bounds = Rect::new(-1000.0, -1000.0, 1000.0, 1000.0);
    let o = Extrude { depth: 40.0, bevel: Some(Bevel { width: 1.0, height: 1.0, ..Bevel::default() }), ..Extrude::default() };
    let fits = |n: usize| extrude_side_size(&star(n), FillRule::NonZero, bounds, o).is_some();
    // The fewest spikes past the limits, as the side's size counts them.
    let (mut lo, mut hi) = (3usize, 100_000usize);
    assert!(fits(lo) && !fits(hi));
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if fits(mid) { lo = mid } else { hi = mid }
    }
    assert!(extrude_surfaces(&star(lo), FillRule::NonZero, bounds, o).is_ok());
    assert!(extrude_surfaces(&star(hi), FillRule::NonZero, bounds, o).is_err(), "{hi} spikes");
}
