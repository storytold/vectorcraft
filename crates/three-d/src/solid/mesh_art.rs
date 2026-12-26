//! Where the corners of a solid's mesh ([`crate::Mesh`]) lie in the art the solid is built from, so
//! that the art's own paint can be laid over the whole solid. Extrude & Bevel, Inflate and Rotate
//! give each corner the point of the art it is moved back from, its twist and taper undone; Revolve
//! gives it the point of the profile that sweeps through it.

use craft_geom::{Point, Rect};

use super::build::Turn;
use super::{Extrude, Inflate, Revolve, V3, View};
use crate::mesh::{Mesh, MeshPart};
use crate::revolve_projection;

/// The directions the art's x, y and depth axes take in a mesh turned by a view.
struct Axes([V3; 3]);

impl Axes {
    fn new(view: Revolve) -> Self {
        Self([V3(1.0, 0.0, 0.0), V3(0.0, 1.0, 0.0), V3(0.0, 0.0, 1.0)].map(|v| view.rotate(v)))
    }

    /// Mesh point `m` (y up) before the turn, y down as in the art.
    fn before(&self, m: [f64; 3]) -> V3 {
        let v = V3(m[0], -m[1], m[2]);
        let [x, y, z] = self.0;
        V3(v.dot(x), v.dot(y), v.dot(z))
    }
}

/// The point of the art each position of `mesh`, Extrude & Bevel's solid built with `bounds`,
/// `options` and `view` ([`crate::extrude_mesh`]), shows: on the walls and the bevels, the point of
/// the art straight in front of it before the twist and taper.
pub fn extrude_mesh_art(mesh: &Mesh, bounds: Rect, options: Extrude, view: View) -> Vec<Point> {
    let o = options.sanitized();
    // With no depth the art is a plane, which has no twist or taper.
    if o.depth <= 0.0 {
        return plane_mesh_art(mesh, bounds, view);
    }
    turned_art(mesh, bounds, view, (o.depth, o.twist, o.taper))
}

/// [`extrude_mesh_art`] for the plane [`crate::plane_mesh`] turns the art into.
pub fn plane_mesh_art(mesh: &Mesh, bounds: Rect, view: View) -> Vec<Point> {
    turned_art(mesh, bounds, view, (0.0, 0.0, 1.0))
}

/// [`extrude_mesh_art`] for one of Inflate's solids ([`crate::inflate_meshes`]), its puffed front
/// and back included.
pub fn inflate_mesh_art(mesh: &Mesh, bounds: Rect, options: Inflate, view: View) -> Vec<Point> {
    let o = options.sanitized();
    turned_art(mesh, bounds, view, (o.depth, o.twist, o.taper))
}

/// The art points of a solid `depth` deep whose back is turned by `twist` and scaled by `taper`.
fn turned_art(mesh: &Mesh, bounds: Rect, view: View, (depth, twist, taper): (f64, f64, f64)) -> Vec<Point> {
    let axes = Axes::new(view.revolve());
    let mut art = vec![bounds.center(); mesh.positions.len()];
    for (triangle, part) in mesh.triangles.iter().zip(&mesh.parts) {
        for &i in triangle {
            let i = i as usize;
            let (Some(m), Some(out)) = (mesh.positions.get(i), art.get_mut(i)) else { continue };
            let p = axes.before(*m);
            // How deep the corner lies, from the front (0) to the back (1). A puffed front or back
            // reaches past the depth and keeps the twist and taper of its end.
            let t = match part {
                MeshPart::Front => 0.0,
                MeshPart::Back => 1.0,
                _ if depth > 0.0 => ((depth / 2.0 - p.2) / depth).clamp(0.0, 1.0),
                _ => 0.0,
            };
            *out = Turn::new(bounds, twist, taper, t).undo(p.0, p.1);
        }
    }
    art
}

/// The point of the profile that sweeps through each position of `mesh`, Revolve's surface about the
/// axis of `bounds` with `options` ([`crate::revolve_mesh`]). Every corner of an end cap takes the
/// end of the profile the cap closes, so a cap shows the paint of the rim around it.
pub fn revolve_mesh_art(mesh: &Mesh, bounds: Rect, options: Revolve) -> Vec<Point> {
    let o = options.sanitized();
    let axes = Axes::new(o);
    let origin = revolve_projection(bounds, o).origin;
    let away = if o.edge == crate::Edge::Left { 1.0 } else { -1.0 };
    let mut art = vec![origin; mesh.positions.len()];
    for (triangle, part) in mesh.triangles.iter().zip(&mesh.parts) {
        let corners = triangle.map(|i| {
            let p = mesh.positions.get(i as usize).map(|m| axes.before(*m)).unwrap_or_default();
            (p.0.hypot(p.2), p.1)
        });
        let rim = corners.iter().fold(0.0f64, |r, c| r.max(c.0));
        for (&i, (radius, y)) in triangle.iter().zip(corners) {
            let radius = if *part == MeshPart::Cap { rim } else { radius };
            if let Some(out) = art.get_mut(i as usize) {
                *out = Point::new(origin.x + away * radius, origin.y + y);
            }
        }
    }
    art
}

#[cfg(test)]
#[path = "tests_mesh_art.rs"]
mod tests;
