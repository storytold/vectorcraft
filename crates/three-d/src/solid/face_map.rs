//! Where the points of a planar face's own plane land on the page: the map a graphic drawn on
//! Extrude & Bevel's caps, on a plane or on a cut face of Revolve's partial sweep goes through, with
//! the same rotation, twist, taper and perspective as the face itself.

use craft_geom::{Affine, Point, Rect};

use super::build::{Camera, Placing, Turn, check_bounds};
use super::{Extrude, PlanarFace, Revolve, V3, View};

/// A planar face's map from the art's plane (document coordinates before the 3D effect) to the
/// page: a projective map, affine without perspective.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceMap {
    /// Rows of the map in homogeneous coordinates: a point `p` goes to `origin + (r0 · q, r1 · q) /
    /// (r2 · q)` with `q = (p.x, p.y, 1)`.
    rows: [[f64; 3]; 3],
    origin: Point,
    /// The eye's distance in front of the view's center; `None` without perspective.
    eye: Option<f64>,
    /// The face is turned toward the viewer. A plane, seen from either side, always is.
    pub visible: bool,
}

/// The smallest share of the eye's distance a point of the face may lie in front of the eye at:
/// the same limit [`crate::perspective_scale`] holds parts reaching past the eye to.
const NEAREST: f64 = 1e-3;

impl FaceMap {
    fn new(camera: &Camera, placing: &Placing, visible: bool) -> Self {
        Self::of_frame(placing.frame(), camera.center_and_eye(), visible)
    }

    /// The map of the plane whose art point `p` lies at `x · p.x + y · p.y + c` in view space, drawn
    /// about `origin` with the eye `eye` in front of it.
    fn of_frame((x, y, c): (V3, V3, V3), (origin, eye): (Point, Option<f64>), visible: bool) -> Self {
        let rows = match eye {
            Some(e) => [[e * x.0, e * y.0, e * c.0], [e * x.1, e * y.1, e * c.1], [-x.2, -y.2, e - c.2]],
            None => [[x.0, y.0, c.0], [x.1, y.1, c.1], [0.0, 0.0, 1.0]],
        };
        Self { rows, origin, eye, visible }
    }

    fn homogeneous(&self, p: Point) -> [f64; 3] {
        self.rows.map(|r| r[0] * p.x + r[1] * p.y + r[2])
    }

    /// The homogeneous depth a mapped point must lie beyond: the eye's distance times [`NEAREST`]
    /// with perspective, 0 without.
    fn nearest(&self) -> f64 {
        self.eye.map_or(0.0, |e| e * NEAREST)
    }

    /// Where art point `p` lands on the page. `None` when it lies at or behind the eye, or the
    /// result is not finite.
    pub fn to_page(&self, p: Point) -> Option<Point> {
        let [u, v, w] = self.homogeneous(p);
        if w.is_nan() || w <= self.nearest() {
            return None;
        }
        let q = Point::new(self.origin.x + u / w, self.origin.y + v / w);
        (q.x.is_finite() && q.y.is_finite()).then_some(q)
    }

    /// The art point that lands on page point `q`. `None` when the face is seen edge-on there, the
    /// point lies beyond the face's horizon, or it lies nearer the eye than [`FaceMap::to_page`]
    /// maps.
    pub fn to_art(&self, q: Point) -> Option<Point> {
        let (u, v) = (q.x - self.origin.x, q.y - self.origin.y);
        let [r0, r1, r2] = self.rows;
        let (a, b, c) = (r0[0] - u * r2[0], r0[1] - u * r2[1], -(r0[2] - u * r2[2]));
        let (d, e, f) = (r1[0] - v * r2[0], r1[1] - v * r2[1], -(r1[2] - v * r2[2]));
        let det = a * e - b * d;
        let scale = (a.abs() + b.abs()).max(d.abs() + e.abs());
        if det.is_nan() || det.abs() <= 1e-12 * scale * scale {
            return None;
        }
        let p = Point::new((c * e - b * f) / det, (a * f - c * d) / det);
        // A point of the plane behind the eye projects to the same page point as one in front, and
        // `to_page` maps no point nearer the eye than its limit.
        (p.x.is_finite() && p.y.is_finite() && self.homogeneous(p)[2] > self.nearest()).then_some(p)
    }

    /// Does every point of the cubic Bézier curve with control points `c` lie far enough in front
    /// of the eye for [`FaceMap::to_page`] to map it? Its control points need not.
    pub fn maps_curve(&self, c: [Point; 4]) -> bool {
        let [w0, w1, w2, w3] = c.map(|p| self.homogeneous(p)[2]);
        let depth = |t: f64| {
            let s = 1.0 - t;
            s * s * s * w0 + 3.0 * s * s * t * w1 + 3.0 * s * t * t * w2 + t * t * t * w3
        };
        // The depth is least at an end or where its derivative, a t² + b t + k (times 3), is 0.
        let (a, b, k) = (w3 - 3.0 * w2 + 3.0 * w1 - w0, 2.0 * (w2 - 2.0 * w1 + w0), w1 - w0);
        // A missing root is NaN, which the range check leaves out.
        let mut at = [0.0, 1.0, f64::NAN, f64::NAN];
        if a.abs() > 1e-12 {
            let root = (b * b - 4.0 * a * k).sqrt();
            at[2] = (-b + root) / (2.0 * a);
            at[3] = (-b - root) / (2.0 * a);
        } else if b.abs() > 1e-12 {
            at[2] = -k / b;
        }
        let limit = self.nearest();
        at.into_iter().filter(|t| (0.0..=1.0).contains(t)).all(|t| depth(t) > limit)
    }

    /// The part of rectangle `r` of the face's plane whose points [`FaceMap::to_page`] maps, kept
    /// back from the eye by twice its nearest distance, as a convex polygon: all of `r` without
    /// perspective. `None` when no part of `r` maps.
    pub fn mapped_part(&self, r: Rect) -> Option<Vec<Point>> {
        let corners = vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
        let Some(e) = self.eye else { return Some(corners) };
        let [a, b, c] = self.rows[2];
        let limit = 2.0 * e * NEAREST;
        let side = |p: Point| a * p.x + b * p.y + c - limit;
        // The polygon cut by the line where `side` is 0 (one step of Sutherland and Hodgman's clip).
        let mut out = vec![];
        for (k, &p) in corners.iter().enumerate() {
            let q = corners[(k + 1) % corners.len()];
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                out.push(p.lerp(q, sp / (sp - sq)));
            }
        }
        (out.len() >= 3 && out.iter().all(|p| p.x.is_finite() && p.y.is_finite())).then_some(out)
    }

    /// Without perspective, the map is affine.
    pub fn is_affine(&self) -> bool {
        self.eye.is_none()
    }

    /// The affine map nearest the face's map around art point `p` (exact without perspective):
    /// what a gradient or a stroke on a graphic is drawn with. `None` where [`FaceMap::to_page`]
    /// has no point.
    pub fn local_affine(&self, p: Point) -> Option<Affine> {
        let at = self.to_page(p)?;
        let [u, v, w] = self.homogeneous(p);
        let [r0, r1, r2] = self.rows;
        // The derivatives of u / w and v / w along x and y.
        let d = |r: [f64; 3], n: f64, k: usize| (r[k] * w - n * r2[k]) / (w * w);
        let (a, b, c, e) = (d(r0, u, 0), d(r1, v, 0), d(r0, u, 1), d(r1, v, 1));
        let m = Affine::new([a, b, c, e, at.x - a * p.x - c * p.y, at.y - b * p.x - e * p.y]);
        m.as_coeffs().iter().all(|v| v.is_finite()).then_some(m)
    }
}

/// The map of Extrude & Bevel's cap `face` for a solid built with `bounds`, `options` and `view`,
/// as [`super::extrude`] builds it. With a depth of 0 the art is a plane, whose only face is the
/// front. `None` for a hollow solid (no caps), for the back of a plane, for the side (which is not
/// planar), and for invalid bounds.
pub fn extrude_face_map(bounds: Rect, options: Extrude, view: View, face: PlanarFace) -> Option<FaceMap> {
    check_bounds(bounds).ok()?;
    let o = options.sanitized();
    if o.depth <= 0.0 {
        return (face == PlanarFace::Front).then(|| plane_face_map(bounds, view)).flatten();
    }
    if !o.cap {
        return None;
    }
    let camera = Camera::new(view, bounds, o.depth);
    let (t, side) = match face {
        PlanarFace::Front => (0.0, 1.0),
        PlanarFace::Back => (1.0, -1.0),
        PlanarFace::Side => return None,
    };
    let placing = Placing::new(&camera, bounds.center(), Turn::new(bounds, o.twist, o.taper, t), o.depth / 2.0 - o.depth * t);
    let at = placing.place(bounds.center());
    let visible = camera.facing(at, camera.rotate(V3(0.0, 0.0, side))) > 0.0;
    Some(FaceMap::new(&camera, &placing, visible))
}

/// The map of the plane [`super::plane`] turns art with `bounds` into, with `view`.
pub fn plane_face_map(bounds: Rect, view: View) -> Option<FaceMap> {
    check_bounds(bounds).ok()?;
    let camera = Camera::new(view, bounds, 0.0);
    let placing = Placing::new(&camera, bounds.center(), Turn::new(bounds, 0.0, 1.0, 0.0), 0.0);
    Some(FaceMap::new(&camera, &placing, true))
}

/// A planar face in its solid's mesh ([`crate::Mesh`]): where the points of the art's plane lie
/// before projection, in the mesh's coordinates (y up), and the face's outward normal there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshFace {
    /// An art point `p` lies at `x · (p.x - centre.x) + y · (p.y - centre.y) + at`, with the art's
    /// center at `at`.
    x: V3,
    y: V3,
    centre: Point,
    at: V3,
    normal: V3,
    /// A plane's mesh turns its normal toward the viewer, so its triangles face either way.
    either_side: bool,
    /// For a cut face of Revolve, the x of the axis in the profile's plane and the side of it the
    /// profile lies on (1 right, -1 left): after half a turn the two cut faces share one plane, and
    /// each ends at the axis.
    beyond: Option<(f64, f64)>,
}

/// From the effects' view space (y down) to the mesh's (y up).
fn mesh_space(v: V3) -> V3 {
    V3(v.0, -v.1, v.2)
}

impl MeshFace {
    fn new(camera: &Camera, placing: &Placing, centre: Point, side: f64, either_side: bool) -> Self {
        let (x, y, _) = placing.frame();
        let at = mesh_space(placing.place(centre));
        let normal = mesh_space(camera.rotate(V3(0.0, 0.0, side))).unit();
        Self { x: mesh_space(x), y: mesh_space(y), centre, at, normal, either_side, beyond: None }
    }

    /// The art point that mesh point `m` shows, when `m` lies on the face's plane and a triangle
    /// with unit normal `n` there belongs to the face. `None` otherwise, when the face has no
    /// area (a taper of 0 at the back), and across the axis from a cut face of Revolve.
    pub fn art_point(&self, m: [f64; 3], n: [f64; 3]) -> Option<Point> {
        let facing = self.normal.dot(V3(n[0], n[1], n[2]));
        let facing = if self.either_side { facing.abs() } else { facing };
        // A NaN normal faces no way.
        let faces = facing > 1.0 - 1e-6;
        if !faces {
            return None;
        }
        // Measured from the art's center, so the tolerance follows the solid's size and not where
        // the art lies on the page.
        let d = V3(m[0], m[1], m[2]).sub(self.at);
        let (xx, xy, yy) = (self.x.dot(self.x), self.x.dot(self.y), self.y.dot(self.y));
        let det = xx * yy - xy * xy;
        let spans = xx > 1e-24 && yy > 1e-24 && det >= 1e-12 * xx * yy;
        if !spans {
            return None;
        }
        let (bx, by) = (self.x.dot(d), self.y.dot(d));
        let (px, py) = ((bx * yy - by * xy) / det, (xx * by - xy * bx) / det);
        let on = V3(self.x.0 * px + self.y.0 * py, self.x.1 * px + self.y.1 * py, self.x.2 * px + self.y.2 * py);
        let off = d.sub(on);
        let size = 1.0 + d.dot(d).sqrt();
        let p = Point::new(self.centre.x + px, self.centre.y + py);
        if self.beyond.is_some_and(|(axis, side)| (p.x - axis) * side < -1e-6 * size) {
            return None;
        }
        (p.x.is_finite() && p.y.is_finite() && off.dot(off).sqrt() <= 1e-6 * size).then_some(p)
    }
}

/// Extrude & Bevel's cap `face` in the solid's mesh ([`MeshFace`]), for a solid built with
/// `bounds`, `options` and `view`, as [`extrude_face_map`] maps it on the page. With a depth of 0
/// the art is a plane ([`plane_mesh_face`]). `None` for a hollow solid, for the back of a plane,
/// for the side, and for invalid bounds.
pub fn extrude_mesh_face(bounds: Rect, options: Extrude, view: View, face: PlanarFace) -> Option<MeshFace> {
    check_bounds(bounds).ok()?;
    let o = options.sanitized();
    if o.depth <= 0.0 {
        return (face == PlanarFace::Front).then(|| plane_mesh_face(bounds, view)).flatten();
    }
    if !o.cap {
        return None;
    }
    let camera = Camera::new(view, bounds, o.depth);
    let (t, side) = match face {
        PlanarFace::Front => (0.0, 1.0),
        PlanarFace::Back => (1.0, -1.0),
        PlanarFace::Side => return None,
    };
    let placing = Placing::new(&camera, bounds.center(), Turn::new(bounds, o.twist, o.taper, t), o.depth / 2.0 - o.depth * t);
    Some(MeshFace::new(&camera, &placing, bounds.center(), side, false))
}

/// The plane [`super::plane`] turns art with `bounds` into, with `view`, in its mesh
/// ([`MeshFace`]).
pub fn plane_mesh_face(bounds: Rect, view: View) -> Option<MeshFace> {
    check_bounds(bounds).ok()?;
    let camera = Camera::new(view, bounds, 0.0);
    let placing = Placing::new(&camera, bounds.center(), Turn::new(bounds, 0.0, 1.0, 0.0), 0.0);
    Some(MeshFace::new(&camera, &placing, bounds.center(), 1.0, true))
}

/// A cut face of Revolve's partial sweep in view space: the frame of the profile's plane turned to it
/// (an art point `p` lies at `x · p.x + y · p.y + c`), its outward normal, the sweep's projection, and
/// the side of the axis the profile lies on.
struct CutFace {
    frame: (V3, V3, V3),
    normal: V3,
    projection: crate::shadow::Projection,
    side: f64,
}

impl CutFace {
    /// Cut face `face` ([`crate::runs::cut_kinds`]) of a sweep of a profile with `bounds`; `None` for
    /// a sweep with no cut faces, for the side, and for invalid bounds.
    fn new(bounds: Rect, options: Revolve, face: PlanarFace) -> Option<Self> {
        check_bounds(bounds).ok()?;
        let o = options.sanitized();
        if !(o.cap_ends && o.angle > 0.0 && o.angle < 360.0) {
            return None;
        }
        let projection = crate::revolve_projection(bounds, o);
        let (axis, center_y) = (projection.origin.x, projection.origin.y);
        let at = crate::Sweeping { o, axis, center_y, sweep: o.angle.to_radians(), steps: o.steps() };
        let (step, normal) = crate::cut_sides(&at).into_iter().zip(crate::runs::cut_kinds(o.edge)).find(|(_, f)| *f == face)?.0;
        let (s, cos) = (at.sweep * step as f64 / at.steps as f64).sin_cos();
        let (x, y) = (o.rotate(V3(cos, 0.0, s)), o.rotate(V3(0.0, 1.0, 0.0)));
        // The axis at the middle height lies at the view's origin.
        let c = V3(-x.0 * axis - y.0 * center_y, -x.1 * axis - y.1 * center_y, -x.2 * axis - y.2 * center_y);
        let side = if o.edge == crate::Edge::Left { 1.0 } else { -1.0 };
        Some(Self { frame: (x, y, c), normal: o.rotate(normal), projection, side })
    }
}

/// The map of cut face `face` of Revolve's sweep of a profile with `bounds` and `options`
/// ([`crate::revolve_surfaces`] names the two) from the profile's plane to the page. `None` for a
/// sweep with no cut faces, for the side, and for invalid bounds.
pub fn revolve_face_map(bounds: Rect, options: Revolve, face: PlanarFace) -> Option<FaceMap> {
    let cut = CutFace::new(bounds, options, face)?;
    let (x, y, _) = cut.frame;
    let (origin, eye) = (cut.projection.origin, cut.projection.eye);
    // The middle of the profile on the face, from which the viewer is seen.
    let (dx, dy) = (bounds.center().x - origin.x, bounds.center().y - origin.y);
    let at = V3(x.0 * dx + y.0 * dy, x.1 * dx + y.1 * dy, x.2 * dx + y.2 * dy);
    let toward = eye.map_or(V3(0.0, 0.0, 1.0), |e| V3(-at.0, -at.1, e - at.2));
    Some(FaceMap::of_frame(cut.frame, (origin, eye), cut.normal.dot(toward) > 0.0))
}

/// Cut face `face` of Revolve's sweep in its mesh ([`MeshFace`]), as [`revolve_face_map`] maps it on
/// the page.
pub fn revolve_mesh_face(bounds: Rect, options: Revolve, face: PlanarFace) -> Option<MeshFace> {
    let cut = CutFace::new(bounds, options, face)?;
    let ((x, y, _), centre) = (cut.frame, cut.projection.origin);
    Some(MeshFace {
        x: mesh_space(x),
        y: mesh_space(y),
        // The axis at the middle height is the mesh's origin.
        centre,
        at: V3::default(),
        normal: mesh_space(cut.normal).unit(),
        either_side: false,
        beyond: Some((centre.x, cut.side)),
    })
}

#[cfg(test)]
#[path = "tests_face_map.rs"]
mod tests;
