//! The solids of the 3D effects as triangle meshes, for files that other 3D apps open (OBJ, glTF,
//! USD). A mesh holds the faces the effect builds before they are projected onto the page: every
//! face, those turned away from the viewer included, at the turn the effect gives the art.
//!
//! Coordinates are points with y up and z toward the viewer, about the point the solid turns about
//! (the centre of the art's bounds; for Revolve, the axis at the profile's middle). Each face keeps
//! its own corners. A corner takes its face's normal, with two exceptions. On a bevel, the corners
//! two bands of one bevel share take the mean of the bands' normals, unless the bevel turns there
//! by 60° or more or one of the bands lies flat toward the front or back. On Inflate's puffed
//! front and back, each corner takes the surface's own normal. Planar faces with holes (caps and
//! the turned plane) are cut into triangles: each hole is joined to its outline by a bridge, then
//! the outline is cut by ear clipping.
//!
//! Every corner has texture coordinates from 0 to 1 each way, u to the right and v down, and every
//! triangle names the part of the solid it belongs to ([`MeshPart`]):
//!
//! - Caps, Rotate's plane and Inflate's front and back take each corner's point in the art, before
//!   any twist or taper, within the art's bounds. The back is not mirrored.
//! - Extrude & Bevel's bevels and walls, and Inflate's walls, take u along each contour of the
//!   outline from its first point (its distance over the contour's length, so its first point is
//!   at both 0 and 1) and v across the side from the front cap's edge to the back cap's.
//! - Revolve's side takes u around the sweep from its start and v along each contour of the
//!   profile from its first point. Its end caps span the disk they close, and its cut sides take
//!   each corner's profile point within the bounds of the profile.
//!
//! An axis with no extent (a contour of no length, art of no width) takes 0.5.

use std::collections::HashMap;

use craft_geom::{FillRule, PathData, Point, Rect};

use crate::solid::{Attrs, Face3, Keep, extrude_faces, extrude_surface_faces, inflate_faces, plane_faces};
use crate::{Extrude, Facet, Inflate, Revolve, V3, View};

/// Most steps the triangulation of one solid may take: a face's ears and bridges each test the
/// face's other corners.
const MAX_WORK: usize = 400_000_000;

/// The part of a solid a triangle of its mesh belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeshPart {
    /// Extrude & Bevel's front cap, Rotate's plane, and Inflate's front.
    Front,
    /// Extrude & Bevel's back cap, and Inflate's back, puffed or flat.
    Back,
    /// The walls of Extrude & Bevel and Inflate, and the side Revolve sweeps.
    Side,
    /// Extrude & Bevel's bevel between the front cap and the walls.
    FrontBevel,
    /// Extrude & Bevel's bevel between the walls and the back cap, with the bevel on both sides.
    BackBevel,
    /// A disk or sector closing an end of Revolve's profile.
    Cap,
    /// A flat side closing a Revolve sweep of less than 360°.
    Cut,
}

/// A triangle mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    /// Corner positions in points: x right, y up, z toward the viewer.
    pub positions: Vec<[f64; 3]>,
    /// One unit normal for each position: the normal of the face the corner belongs to, or a
    /// smoothed one (see the module's description).
    pub normals: Vec<[f64; 3]>,
    /// Texture coordinates for each position, each from 0 to 1: u to the right, v down.
    pub uvs: Vec<[f64; 2]>,
    /// Corner indices, counterclockwise seen from the side the normals point to.
    pub triangles: Vec<[u32; 3]>,
    /// The part of the solid each triangle belongs to.
    pub parts: Vec<MeshPart>,
}

impl Mesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// Whether the lists match and hold numbers: a normal and texture coordinates for each
    /// position, a part for each triangle, every corner index naming a position, and every
    /// position, normal and texture coordinate finite.
    pub fn is_consistent(&self) -> bool {
        let n = self.positions.len();
        let finite = self.positions.iter().chain(&self.normals).flatten().chain(self.uvs.iter().flatten()).all(|v| v.is_finite());
        self.normals.len() == n
            && self.uvs.len() == n
            && self.parts.len() == self.triangles.len()
            && self.triangles.iter().flatten().all(|&i| usize::try_from(i).is_ok_and(|i| i < n))
            && finite
    }

    /// An error when the mesh cannot be written as it is ([`Mesh::is_consistent`]).
    pub fn check(&self) -> Result<(), String> {
        if self.is_consistent() { Ok(()) } else { Err("The 3D object's mesh is incomplete or holds a value that is not a number".into()) }
    }

    /// The smallest and largest coordinate on each axis; `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        let first = *self.positions.first()?;
        Some(self.positions.iter().fold((first, first), |(lo, hi), p| {
            ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
        }))
    }

    /// The meshes of `parts` as one, in order. An error when a mesh cannot be written as it is
    /// ([`Mesh::check`]) or the corners would pass what a `u32` index can name.
    pub fn join(parts: impl IntoIterator<Item = Mesh>) -> Result<Mesh, String> {
        let mut out = Mesh::default();
        for m in parts {
            m.check()?;
            let base = u32::try_from(out.positions.len()).map_err(|_| too_complex())?;
            // Every index of `m` is below its count of positions, so the shifted indices fit too.
            base.checked_add(u32::try_from(m.positions.len()).map_err(|_| too_complex())?).ok_or_else(too_complex)?;
            out.positions.extend(m.positions);
            out.normals.extend(m.normals);
            out.uvs.extend(m.uvs);
            out.triangles.extend(m.triangles.into_iter().map(|t| t.map(|i| i + base)));
            out.parts.extend(m.parts);
        }
        Ok(out)
    }
}

/// Extrude & Bevel's solid ([`crate::extrude`]) as a mesh.
pub fn extrude_mesh(path: &PathData, rule: FillRule, bounds: Rect, options: Extrude, view: View) -> Result<Mesh, String> {
    extrude_faces(path, rule, bounds, options, view, Keep::Faces).and_then(|(_, faces, _)| mesh(&faces?))
}

/// Rotate's plane ([`crate::plane`]) as a mesh.
pub fn plane_mesh(path: &PathData, rule: FillRule, bounds: Rect, view: View) -> Result<Mesh, String> {
    plane_meshed(path, rule, bounds, view).map(|(mesh, _)| mesh)
}

/// [`plane_mesh`] with the projection its faces are drawn with ([`MeshProjection`]).
pub fn plane_meshed(path: &PathData, rule: FillRule, bounds: Rect, view: View) -> Result<(Mesh, Option<MeshProjection>), String> {
    let (_, faces, projection) = plane_faces(path, rule, bounds, view, Keep::Faces)?;
    Ok((mesh(&faces?)?, projection.map(MeshProjection::of)))
}

/// Where the points of a mesh land on the page, as the effect projects the faces it draws: the
/// page point the mesh's origin draws at, and the eye's distance in front of it (`None` without
/// perspective). A point `z` in front of the origin is scaled by `eye / (eye − z)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshProjection {
    pub origin: Point,
    pub eye: Option<f64>,
}

impl MeshProjection {
    pub(crate) fn of(p: crate::shadow::Projection) -> Self {
        Self { origin: p.origin, eye: p.eye }
    }

    /// The page point mesh point `p` (x right, y up, z toward the viewer) draws at.
    pub fn project(&self, p: [f64; 3]) -> Point {
        let f = crate::perspective_scale(self.eye, p[2]);
        Point::new(self.origin.x + p[0] * f, self.origin.y - p[1] * f)
    }
}

/// The projection Revolve's mesh ([`revolve_mesh`]) of a profile with bounds `bounds` is drawn with.
pub fn revolve_mesh_projection(bounds: Rect, options: Revolve) -> MeshProjection {
    MeshProjection::of(crate::revolve_projection(bounds, options.sanitized()))
}

/// Inflate's solids for several shapes of one object ([`crate::inflate_together`]) as meshes, one
/// result for each shape, in order. Each mesh is cut as the iterator reaches it.
pub fn inflate_meshes(
    shapes: &[(&PathData, FillRule)],
    bounds: Rect,
    options: Inflate,
    view: View,
) -> impl Iterator<Item = Result<Mesh, String>> + use<> {
    inflate_faces(shapes, bounds, options, view, Keep::Faces).map(|r| r.and_then(|(_, faces, _)| mesh(&faces?)))
}

/// One solid built once for both its drawing and its mesh: the facets [`crate::extrude`] or
/// [`crate::inflate_each`] gives, and the faces before projection that [`MeshedSolid::mesh`] cuts
/// into the mesh [`extrude_mesh`] or [`inflate_meshes`] gives.
#[derive(Clone, Debug)]
pub struct MeshedSolid {
    pub facets: Vec<Facet>,
    /// The faces before projection, or the error the mesh alone gives when there are too many.
    faces: Result<Vec<Face3>, String>,
    /// Where the corners of the faces of Extrude & Bevel's side lie on it unrolled, and on its
    /// numbered surfaces; empty for a solid built without [`Extrude::map_surface`] and
    /// [`Extrude::map_surfaces`].
    surface: crate::LaidOut,
    projection: Option<MeshProjection>,
}

/// A solid with no facets and an empty mesh.
impl Default for MeshedSolid {
    fn default() -> Self {
        Self { facets: vec![], faces: Ok(vec![]), surface: crate::LaidOut::default(), projection: None }
    }
}

impl MeshedSolid {
    /// The solid as a mesh. The faces are cut into triangles on each call.
    pub fn mesh(&self) -> Result<Mesh, String> {
        mesh(self.faces.as_ref().map_err(String::clone)?)
    }

    /// [`MeshedSolid::mesh`], with where each corner of each triangle of Extrude & Bevel's side lies
    /// on the side unrolled ([`crate::SurfaceCell`]), as the effect places a graphic mapped onto the
    /// side: one entry for each triangle, in order, `None` for a triangle of a cap or of a contour
    /// other than the longest. The list is empty for a solid that lays out no side: one built
    /// without [`Extrude::map_surface`] or with a depth of 0, and Inflate's.
    pub fn mesh_surface(&self) -> Result<SurfaceMesh, String> {
        let surface = Some(self.surface.side.as_slice()).filter(|s| !s.is_empty());
        mesh_on(self.faces.as_ref().map_err(String::clone)?, surface)
    }

    /// [`MeshedSolid::mesh`], with the numbered wall or bevel each triangle lies on and where its
    /// corners lie on that surface laid out flat ([`crate::MapCell`]), as the effect places a symbol
    /// mapped onto it: one entry for each triangle, in order, `None` for a triangle of a cap or of a
    /// side that is not numbered. The list is empty for a solid with no numbered walls or bevels:
    /// one built without [`Extrude::map_surfaces`], with a depth of 0, a twist or a taper, and
    /// Inflate's.
    pub fn mesh_numbered(&self) -> Result<NumberedMesh, String> {
        let listed = Some(self.surface.numbered.as_slice()).filter(|s| !s.is_empty());
        numbered_mesh(self.faces.as_ref().map_err(String::clone)?, listed, &self.surface.surfaces)
    }

    /// The projection the solid's facets are drawn with, which takes its mesh's points to the page;
    /// `None` for a solid with no faces.
    pub fn projection(&self) -> Option<MeshProjection> {
        self.projection
    }
}

/// Extrude & Bevel's solid ([`crate::extrude`]) and its mesh ([`extrude_mesh`]) from one build. An
/// error where [`crate::extrude`] gives one.
pub fn extrude_meshed(path: &PathData, rule: FillRule, bounds: Rect, options: Extrude, view: View) -> Result<MeshedSolid, String> {
    let mut surface = crate::LaidOut::default();
    let (facets, faces, projection) = extrude_surface_faces(path, rule, bounds, options, view, Keep::Both, Some(&mut surface))?;
    Ok(MeshedSolid { facets, faces, surface, projection: projection.map(MeshProjection::of) })
}

/// Inflate's solids for several shapes of one object ([`crate::inflate_each`]) and their meshes
/// ([`inflate_meshes`]), each solid built once, as the iterator reaches it. An error where
/// [`crate::inflate_each`] gives one.
pub fn inflate_meshed(
    shapes: &[(&PathData, FillRule)],
    bounds: Rect,
    options: Inflate,
    view: View,
) -> impl Iterator<Item = Result<MeshedSolid, String>> + use<> {
    inflate_faces(shapes, bounds, options, view, Keep::Both).map(|r| {
        r.map(|(facets, faces, projection)| {
            let (surface, projection) = (crate::LaidOut::default(), projection.map(MeshProjection::of));
            MeshedSolid { facets, faces, surface, projection }
        })
    })
}

/// Revolve's surface ([`crate::revolve`]) as a mesh. As the effect draws it, a sweep of less than
/// 360° caps its ends with sectors and closes its two cut sides with flat faces ([`Revolve::cap_ends`]).
/// The walls of holes under `rule`, such as the counter of an O, face into the hole, and the cut
/// sides leave those holes open.
pub fn revolve_mesh(path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<Mesh, String> {
    crate::RevolveBudget::default().mesh(path, rule, bounds, options)
}

/// [`revolve_mesh`], with where each corner of each triangle of the side lies on the side surface
/// unrolled ([`crate::SurfaceCell`]), as the effect places a graphic mapped onto the side: one
/// entry for each triangle, in order, `None` for a triangle of an end cap, of a cut side or of a
/// contour other than the one that carries the graphics. Only a sweep with
/// [`Revolve::map_surface`] lays out its side; without it every entry is `None`.
pub fn revolve_mesh_surface(path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<SurfaceMesh, String> {
    let (mut faces, mut surface) = (vec![], crate::LaidOut::default());
    crate::revolve_surface_faces(path, rule, bounds, options, &mut faces, &mut surface, &mut crate::RevolveBudget::default())?;
    mesh_on(&faces, Some(&surface.side))
}

/// [`revolve_mesh`], with the numbered run of the profile each triangle of the side lies on and where
/// its corners lie on that run laid out flat ([`crate::revolve_surfaces`]), as the effect places a
/// symbol mapped onto it: one entry for each triangle, in order, `None` for a triangle of an end cap
/// or of a cut face. Only a sweep with [`Revolve::map_runs`] numbers its side; without it every entry
/// is `None`.
pub fn revolve_mesh_numbered(path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<NumberedMesh, String> {
    crate::RevolveBudget::default().mesh_numbered(path, rule, bounds, options)
}

impl crate::RevolveBudget {
    /// Build a profile's mesh against the shared budget.
    pub fn mesh(&mut self, path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<Mesh, String> {
        mesh(&self.mesh_faces(path, rule, bounds, options)?)
    }

    /// Charge a profile's mesh faces to the shared budget without triangulating them.
    pub fn charge_mesh(&mut self, path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<(), String> {
        self.mesh_faces(path, rule, bounds, options).map(drop)
    }

    fn mesh_faces(&mut self, path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<Vec<Face3>, String> {
        let mut faces = vec![];
        crate::revolve_sweep(path, rule, bounds, options, (false, self), Some(&mut faces), None)?;
        Ok(faces)
    }

    /// Build a profile's numbered mesh against the shared budget.
    pub fn mesh_numbered(&mut self, path: &PathData, rule: FillRule, bounds: Rect, options: Revolve) -> Result<NumberedMesh, String> {
        let (mut faces, mut surface) = (vec![], crate::LaidOut::default());
        crate::revolve_surface_faces(path, rule, bounds, options, &mut faces, &mut surface, self)?;
        numbered_mesh(&faces, Some(&surface.numbered), &surface.surfaces)
    }
}

/// `faces` as a mesh, with the surface of each triangle: `listed` as [`mesh_listed`] takes it, and
/// `surfaces` the surface each of its entries lies on.
fn numbered_mesh(faces: &[Face3], listed: Option<&[(usize, [Point; 4])]>, surfaces: &[usize]) -> Result<NumberedMesh, String> {
    let (mesh, on) = mesh_listed(faces, listed)?;
    let numbered = |(entry, points): (usize, [Point; 3])| Some((*surfaces.get(entry)?, points));
    Ok((mesh, on.into_iter().map(|at| at.and_then(numbered)).collect()))
}

/// A mesh with, for each of its triangles, the surface point of each corner, or `None`
/// ([`revolve_mesh_surface`], [`MeshedSolid::mesh_surface`]).
pub type SurfaceMesh = (Mesh, Vec<Option<[Point; 3]>>);

/// A mesh with, for each of its triangles, the numbered surface it lies on and the point of that
/// surface at each corner, or `None` ([`MeshedSolid::mesh_numbered`], [`revolve_mesh_numbered`]).
pub type NumberedMesh = (Mesh, Vec<Option<(usize, [Point; 3])>>);

/// The area-weighted normal of `contours` (Newell's method).
pub(crate) fn newell(contours: &[Vec<V3>]) -> V3 {
    let mut n = V3::default();
    for c in contours {
        for (a, b) in c.iter().zip(c.iter().cycle().skip(1)).take(c.len()) {
            let x = a.cross(*b);
            n = V3(n.0 + x.0, n.1 + x.1, n.2 + x.2);
        }
    }
    n
}

/// The exact position of `v`, as a key ([`Face3::corner`] matches corners exactly).
fn key(v: V3) -> [u64; 3] {
    [v.0.to_bits(), v.1.to_bits(), v.2.to_bits()]
}

/// From the effects' view space (y down) to the mesh's (y up).
fn up(v: V3) -> [f64; 3] {
    [v.0, -v.1, v.2]
}

/// `faces` (view space) as one mesh, each cut into triangles turned to its normal, which is written
/// at unit length whatever length it is given (a face given no normal takes its corners' own).
fn mesh(faces: &[Face3]) -> Result<Mesh, String> {
    mesh_on(faces, None).map(|(mesh, _)| mesh)
}

/// [`mesh`], with for each triangle where its corners lie on a surface: `surface` lists faces by
/// their index in `faces` (in increasing order) with a surface point for each corner of the face's
/// one contour, and a triangle of such a face takes its corners' points. `None` for a triangle of
/// any other face. Without `surface` the list is empty.
fn mesh_on(faces: &[Face3], surface: Option<&[(usize, [Point; 4])]>) -> Result<SurfaceMesh, String> {
    let (mesh, on) = mesh_listed(faces, surface)?;
    Ok((mesh, on.into_iter().map(|at| at.map(|(_, points)| points)).collect()))
}

/// [`mesh_on`], with the index in `surface` of the entry of each triangle's face.
fn mesh_listed(faces: &[Face3], surface: Option<&[(usize, [Point; 4])]>) -> Result<NumberedMesh, String> {
    let track = surface.is_some();
    let surface = surface.unwrap_or_default();
    let mut out = Mesh::default();
    let mut on = vec![];
    let mut work = 0usize;
    let mut cells = surface.iter().enumerate().peekable();
    for (k, face) in faces.iter().enumerate() {
        let (contours, normal) = (&face.contours, &face.normal);
        while cells.next_if(|(_, (i, _))| *i < k).is_some() {}
        let cell = cells.next_if(|(_, (i, _))| *i == k).map(|(entry, (_, uv))| (entry, uv));
        // The surface point of a corner of a triangle: the point of the face's corner it is.
        let point = |v: V3| {
            let corners = contours.first()?;
            corners.iter().zip(cell?.1).find(|(c, _)| c.0 == v.0 && c.1 == v.1 && c.2 == v.2).map(|(_, p)| *p)
        };
        let geometric = newell(contours);
        let given = normal.unit();
        let n = if given.dot(given) > 0.5 { given } else { geometric.unit() };
        if n.dot(n) < 0.5 {
            continue;
        }
        let [nx, ny, nz] = up(n);
        // A face on the surface is cut along its diagonal from corner 0 to corner 2, as the canvas
        // cuts it to place the graphics: the surface's layout of a quad whose ends lie at different
        // distances from the axis is not one affine map, so the other diagonal would move them.
        let quad = match contours.as_slice() {
            [only] if cell.is_some() => <[V3; 4]>::try_from(only.as_slice()).ok(),
            _ => None,
        };
        let triangles = match quad {
            Some([v0, v1, v2, v3]) => vec![[v0, v1, v2], [v0, v2, v3]],
            None => triangulate(contours, geometric, &mut work)?,
        };
        // A face with many listed corners looks each one up by its position.
        let listed = match &face.attrs {
            Attrs::Corners(list) if list.iter().map(Vec::len).sum::<usize>() > 16 => {
                let mut map = HashMap::new();
                for (c, l) in contours.iter().zip(list) {
                    for (v, data) in c.iter().zip(l) {
                        map.entry(key(*v)).or_insert(*data);
                    }
                }
                Some(map)
            }
            _ => None,
        };
        for [a, b, c] in triangles {
            let (pa, pb, pc) = (up(a), up(b), up(c));
            let cross = V3(pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]).cross(V3(pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]));
            if cross.dot(cross) < 1e-24 {
                continue;
            }
            let turned = cross.dot(V3(nx, ny, nz)) < 0.0;
            let (pb, pc) = if turned { (pc, pb) } else { (pb, pc) };
            let (b, c) = if turned { (c, b) } else { (b, c) };
            let base = u32::try_from(out.positions.len()).map_err(|_| "The 3D object is too complex to export".to_string())?;
            base.checked_add(2).ok_or_else(too_complex)?;
            out.positions.extend([pa, pb, pc]);
            for v in [a, b, c] {
                let (uv, own) = match &listed {
                    Some(map) => map.get(&key(v)).copied().unwrap_or(([0.5, 0.5], None)),
                    None => face.corner(v),
                };
                // A corner's own normal, when it has a usable one, else the face's.
                let own = own.map(V3::unit).filter(|m| m.dot(*m) > 0.5 && [m.0, m.1, m.2].iter().all(|x| x.is_finite()));
                out.normals.push(own.map_or([nx, ny, nz], up));
                out.uvs.push(uv);
            }
            out.triangles.push([base, base + 1, base + 2]);
            out.parts.push(face.part);
            if track {
                let points = point(a).zip(point(b)).zip(point(c)).map(|((a, b), c)| [a, b, c]);
                on.push(cell.map(|(entry, _)| entry).zip(points));
            }
        }
    }
    Ok((out, on))
}

/// A corner of a face: its position on the plane the face is cut in, and in 3D.
#[derive(Clone, Copy)]
struct Corner {
    x: f64,
    y: f64,
    v: V3,
}

fn area(ring: &[Corner]) -> f64 {
    ring.iter().zip(ring.iter().cycle().skip(1)).take(ring.len()).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0
}

fn inside(ring: &[Corner], x: f64, y: f64) -> bool {
    let mut odd = false;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)).take(ring.len()) {
        if (a.y > y) != (b.y > y) && x < a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x) {
            odd = !odd;
        }
    }
    odd
}

fn too_complex() -> String {
    "The 3D object is too complex to export".to_string()
}

fn crossing_hole() -> String {
    "The 3D object has a hole that crosses its outline or another hole".to_string()
}

/// Count `steps` of work against [`MAX_WORK`].
fn spend(work: &mut usize, steps: usize) -> Result<(), String> {
    *work = work.saturating_add(steps);
    if *work > MAX_WORK { Err(too_complex()) } else { Ok(()) }
}

/// The triangles covering one face: `contours` (outlines one way round, holes the other) on the
/// plane across `normal` (its Newell normal).
pub(crate) fn triangulate(contours: &[Vec<V3>], normal: V3, work: &mut usize) -> Result<Vec<[V3; 3]>, String> {
    triangulate_keeping(contours, normal, work, false)
}

/// [`triangulate`], keeping the corners that lie straight between their neighbors as triangle
/// corners when `keep_straight` is set.
fn triangulate_keeping(contours: &[Vec<V3>], normal: V3, work: &mut usize, keep_straight: bool) -> Result<Vec<[V3; 3]>, String> {
    // Cut the face on the coordinate plane it is least slanted to, turned so outlines run
    // counterclockwise.
    let (ax, ay, az) = (normal.0.abs(), normal.1.abs(), normal.2.abs());
    let flat = |v: V3| -> (f64, f64) {
        if az >= ax && az >= ay {
            if normal.2 >= 0.0 { (v.0, v.1) } else { (v.1, v.0) }
        } else if ax >= ay {
            if normal.0 >= 0.0 { (v.1, v.2) } else { (v.2, v.1) }
        } else if normal.1 >= 0.0 {
            (v.2, v.0)
        } else {
            (v.0, v.2)
        }
    };
    let mut outlines: Vec<(Vec<Corner>, f64)> = vec![];
    let mut holes: Vec<Vec<Corner>> = vec![];
    for c in contours {
        let mut ring: Vec<Corner> = c
            .iter()
            .map(|v| {
                let (x, y) = flat(*v);
                Corner { x, y, v: *v }
            })
            .collect();
        ring.dedup_by(|a, b| (a.x - b.x).hypot(a.y - b.y) < 1e-9);
        while ring.len() > 1 && ring.first().zip(ring.last()).is_some_and(|(a, b)| (a.x - b.x).hypot(a.y - b.y) < 1e-9) {
            ring.pop();
        }
        if ring.len() < 3 {
            continue;
        }
        let a = area(&ring);
        if a > 1e-12 {
            outlines.push((ring, a));
        } else if a < -1e-12 {
            holes.push(ring);
        }
    }
    // Each hole goes to the smallest outline around it.
    let mut held: Vec<Vec<Vec<Corner>>> = vec![vec![]; outlines.len()];
    for hole in holes {
        let corners: usize = outlines.iter().map(|(o, _)| o.len()).sum();
        spend(work, corners.saturating_mul(hole.len() + 1))?;
        // A hole that crosses an outline can't be cut out of it; leaving it would fill it.
        let edges = |r: &[Corner]| r.iter().zip(r.iter().cycle().skip(1)).take(r.len()).map(|(p, q)| ((p.x, p.y), (q.x, q.y))).collect::<Vec<_>>();
        let sides = edges(&hole);
        if outlines.iter().any(|(o, _)| edges(o).iter().any(|(c, d)| sides.iter().any(|(a, b)| crosses(*a, *b, *c, *d)))) {
            return Err(crossing_hole());
        }
        let Some(first) = hole.first() else { continue };
        let owner =
            outlines.iter().enumerate().filter(|(_, (o, _))| inside(o, first.x, first.y)).min_by(|a, b| a.1.1.total_cmp(&b.1.1)).map(|(i, _)| i);
        if let Some(i) = owner
            && let Some(h) = held.get_mut(i)
        {
            h.push(hole);
        }
    }
    let mut out = vec![];
    for ((outline, _), mut holes) in outlines.into_iter().zip(held) {
        // The rightmost hole first, as each bridge then reaches the outline past the others.
        holes.sort_by(|a, b| {
            let right = |h: &[Corner]| h.iter().map(|c| c.x).fold(f64::NEG_INFINITY, f64::max);
            right(b).total_cmp(&right(a))
        });
        let mut ring = outline;
        for k in 0..holes.len() {
            let (hole, rest) = holes[k..].split_first().ok_or_else(too_complex)?;
            ring = bridge(ring, hole, rest, work)?;
        }
        clip(&ring, &mut out, work, keep_straight)?;
    }
    Ok(out)
}

/// The triangles covering `rings`, a flat face in the art's plane (outlines with a positive signed
/// area, holes negative), cut as a mesh's faces are: each hole bridged to the outline around it,
/// then ear clipped. Every corner of the rings that lies straight between its neighbors (a corner
/// a neighboring cell shares) stays a triangle corner. Each triangle runs the way its outline does,
/// and a triangle with no area that way round is left out. The steps add to `work`, and the cut
/// stops as soon as `work` passes `budget`. `None` when a hole crosses an outline or another hole,
/// or when `work` passes `budget`.
pub(crate) fn flat_triangles(rings: &[Vec<Point>], work: &mut usize, budget: usize) -> Option<Vec<[Point; 3]>> {
    let contours: Vec<Vec<V3>> = rings.iter().map(|r| r.iter().map(|q| V3(q.x, q.y, 0.0)).collect()).collect();
    // Counted up from MAX_WORK less the budget, the cut's own checks stop it at the budget.
    let start = MAX_WORK - budget.min(MAX_WORK);
    let mut spent = start.saturating_add(*work);
    let triangles = triangulate_keeping(&contours, V3(0.0, 0.0, 1.0), &mut spent, true);
    *work = spent.saturating_sub(start);
    let triangles = triangles.ok()?;
    let triangles = triangles.into_iter().map(|t| t.map(|v| Point::new(v.0, v.1)));
    Some(triangles.filter(|[a, b, c]| (*b - *a).cross(*c - *a) > 0.0).collect())
}

/// Do segments `a`–`b` and `c`–`d` cross (touching at a shared end does not count)?
fn crosses(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let same = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).hypot(p.1 - q.1) < 1e-9;
    if same(a, c) || same(a, d) || same(b, c) || same(b, d) {
        return false;
    }
    let side = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0);
    let (d1, d2, d3, d4) = (side(c, d, a), side(c, d, b), side(a, b, c), side(a, b, d));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// Does point `p` lie on segment `a`–`b`, short of its ends?
fn touches(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1e-9 {
        return false;
    }
    let along = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len;
    let off = ((p.1 - a.1) * dx - (p.0 - a.0) * dy).abs() / len;
    off < 1e-9 && along > 1e-9 && along < len - 1e-9
}

/// `ring` with `hole` joined to it: from the hole's rightmost corner to the nearest corner of the
/// ring that a straight bridge reaches inside the face: it crosses no edge of the ring, the hole or
/// the `others`, passes through none of their other corners, and its middle is inside the ring and
/// outside the holes. The bridge runs there and back, so the result is one ring.
fn bridge(ring: Vec<Corner>, hole: &[Corner], others: &[Vec<Corner>], work: &mut usize) -> Result<Vec<Corner>, String> {
    let Some(m) = (0..hole.len()).max_by(|a, b| hole[*a].x.total_cmp(&hole[*b].x)) else { return Ok(ring) };
    let at = (hole[m].x, hole[m].y);
    let mut order: Vec<usize> = (0..ring.len()).collect();
    order.sort_by(|a, b| {
        let d = |i: usize| (ring[i].x - at.0).hypot(ring[i].y - at.1);
        d(*a).total_cmp(&d(*b))
    });
    let edges = |r: &[Corner]| r.iter().zip(r.iter().cycle().skip(1)).take(r.len()).map(|(p, q)| ((p.x, p.y), (q.x, q.y))).collect::<Vec<_>>();
    let mut walls = edges(&ring);
    walls.extend(edges(hole));
    for o in others {
        walls.extend(edges(o));
    }
    let to = order.into_iter().find(|&i| {
        let p = (ring[i].x, ring[i].y);
        *work = work.saturating_add(2 * walls.len());
        if *work > MAX_WORK || walls.iter().any(|(c, d)| crosses(at, p, *c, *d) || touches(*c, at, p)) {
            return false;
        }
        let mid = ((at.0 + p.0) / 2.0, (at.1 + p.1) / 2.0);
        inside(&ring, mid.0, mid.1) && !inside(hole, mid.0, mid.1) && !others.iter().any(|o| inside(o, mid.0, mid.1))
    });
    if *work > MAX_WORK {
        return Err(too_complex());
    }
    // A hole no bridge reaches (one that crosses another hole) can't be cut out; leaving it would
    // fill it.
    let Some(i) = to else { return Err(crossing_hole()) };
    let mut out = Vec::with_capacity(ring.len() + hole.len() + 2);
    out.extend_from_slice(&ring[..=i]);
    out.extend(hole[m..].iter().chain(&hole[..=m]).copied());
    out.extend_from_slice(&ring[i..]);
    Ok(out)
}

/// Cut `ring` (counterclockwise, possibly joined to its holes by bridges) into triangles by ear
/// clipping. A corner in line with its neighbors goes without a triangle, unless `keep_straight`
/// is set and it lies straight between them: it then stays a corner of the triangles beside it. If
/// no ear is left (a ring that crosses itself), the rest is cut as a fan.
fn clip(ring: &[Corner], out: &mut Vec<[V3; 3]>, work: &mut usize, keep_straight: bool) -> Result<(), String> {
    let grid = if ring.len() > GRID_CORNERS { Grid::new(ring) } else { None };
    cut(ring, out, work, keep_straight, grid.as_ref()).map(|_| ())
}

/// Rings with more corners than this are sorted into a [`Grid`] before they are cut.
const GRID_CORNERS: usize = 64;

/// The corners of a ring sorted into square cells, so that the test of an ear looks only at the
/// corners in the cells its triangle covers, widened by `margin`.
struct Grid {
    x: f64,
    y: f64,
    size: f64,
    cols: usize,
    rows: usize,
    /// Where each cell's corners start in `corners`, row by row, with the end of the last cell
    /// after them.
    start: Vec<usize>,
    corners: Vec<usize>,
    /// How far outside a triangle the cells looked at reach: far more than the rounding of the
    /// tests of a corner against the triangle's edges, at the size and distance from the origin of
    /// the ring.
    margin: f64,
}

impl Grid {
    /// The grid of `ring`, about one corner to a cell. `None` for a ring with a corner that is not
    /// finite or with no extent.
    fn new(ring: &[Corner]) -> Option<Grid> {
        if !ring.iter().all(|c| c.x.is_finite() && c.y.is_finite()) {
            return None;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for c in ring {
            (x0, y0, x1, y1) = (x0.min(c.x), y0.min(c.y), x1.max(c.x), y1.max(c.y));
        }
        let extent = (x1 - x0).max(y1 - y0);
        let size = extent / (ring.len() as f64).sqrt().ceil();
        if !(size > 0.0 && size.is_finite()) {
            return None;
        }
        let (cols, rows) = (((x1 - x0) / size) as usize + 1, ((y1 - y0) / size) as usize + 1);
        let cells = cols.checked_mul(rows)?;
        let reach = x0.abs().max(x1.abs()).max(y0.abs()).max(y1.abs());
        let margin = (extent + reach) * 1e-6 + 1e-8;
        let mut grid = Grid { x: x0, y: y0, size, cols, rows, start: vec![], corners: vec![], margin };
        let mut start = vec![0usize; cells + 1];
        for c in ring {
            start[grid.cell(c) + 1] += 1;
        }
        for k in 1..start.len() {
            start[k] += start[k - 1];
        }
        let mut fill = start.clone();
        let mut corners = vec![0; ring.len()];
        for (k, c) in ring.iter().enumerate() {
            let at = &mut fill[grid.cell(c)];
            corners[*at] = k;
            *at += 1;
        }
        (grid.start, grid.corners) = (start, corners);
        Some(grid)
    }

    fn col(&self, x: f64) -> usize {
        (((x - self.x) / self.size).max(0.0) as usize).min(self.cols - 1)
    }

    fn row(&self, y: f64) -> usize {
        (((y - self.y) / self.size).max(0.0) as usize).min(self.rows - 1)
    }

    fn cell(&self, c: &Corner) -> usize {
        self.row(c.y) * self.cols + self.col(c.x)
    }

    /// Whether `blocks` holds for a corner in a cell that triangle `t` covers, widened by the
    /// margin. Every corner within the margin of the triangle is in such a cell.
    fn any_near(&self, t: [&Corner; 3], mut blocks: impl FnMut(usize) -> bool) -> bool {
        let m = self.margin;
        let low = t.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let high = t.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        for r in self.row(low - m)..=self.row(high + m) {
            // The triangle's extent across the row's band, widened by the margin each way.
            let top = self.y + r as f64 * self.size;
            let (from, to) = ((top - m).clamp(low, high), (top + self.size + m).clamp(low, high));
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            for (p, q) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (p, q) = if p.y <= q.y { (p, q) } else { (q, p) };
                if q.y < from || p.y > to {
                    continue;
                }
                let xs = if q.y > p.y {
                    let at = |y: f64| p.x + (y - p.y) / (q.y - p.y) * (q.x - p.x);
                    [at(from.max(p.y)), at(to.min(q.y))]
                } else {
                    [p.x, q.x]
                };
                for x in xs {
                    (left, right) = (left.min(x), right.max(x));
                }
            }
            if left > right {
                continue;
            }
            for col in self.col(left - m)..=self.col(right + m) {
                let cell = r * self.cols + col;
                if self.corners[self.start[cell]..self.start[cell + 1]].iter().any(|&k| blocks(k)) {
                    return true;
                }
            }
        }
        false
    }
}

/// [`clip`], looking up the corners an ear's test needs in `grid` when there is one, for a triangle
/// whose every angle has a sine of at least 1e-6: a corner that passes the test then lies within
/// the grid's margin of the triangle. Other ears test every corner left. Returns the number of
/// corners tested against ears.
fn cut(ring: &[Corner], out: &mut Vec<[V3; 3]>, work: &mut usize, keep_straight: bool, grid: Option<&Grid>) -> Result<usize, String> {
    let n = ring.len();
    if n < 3 {
        return Ok(0);
    }
    let mut next: Vec<usize> = (1..=n).map(|i| i % n).collect();
    let mut prev: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut gone = vec![false; n];
    let (mut left, mut i, mut tried, mut tested) = (n, 0usize, 0usize, 0usize);
    let cross = |a: &Corner, b: &Corner, c: &Corner| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let same = |a: &Corner, b: &Corner| (a.x - b.x).hypot(a.y - b.y) < 1e-12;
    while left > 3 {
        let (a, c) = (prev[i], next[i]);
        let (pa, pb, pc) = (&ring[a], &ring[i], &ring[c]);
        let turn = cross(pa, pb, pc);
        let (ab, bc) = ((pb.x - pa.x).hypot(pb.y - pa.y), (pc.x - pb.x).hypot(pc.y - pb.y));
        let scale = ab * bc;
        let mut ear = false;
        let flat = turn.abs() <= 1e-12 * scale.max(1e-300);
        let straight = keep_straight && flat && (pb.x - pa.x) * (pc.x - pb.x) + (pb.y - pa.y) * (pc.y - pb.y) > 0.0;
        let drop = flat && !straight;
        if !flat && turn > 0.0 {
            spend(work, left)?;
            // A corner inside the ear, or a kept corner on the ear's new edge, which would be
            // left off every triangle.
            let mut blocks = |k: usize| {
                if k == a || k == i || k == c || gone[k] {
                    return false;
                }
                tested += 1;
                let p = &ring[k];
                (cross(pa, pb, p) > 0.0 && cross(pb, pc, p) > 0.0 && cross(pc, pa, p) > 0.0 && !same(p, pa) && !same(p, pb) && !same(p, pc))
                    || (keep_straight && touches((p.x, p.y), (pc.x, pc.y), (pa.x, pa.y)))
            };
            let ca = (pa.x - pc.x).hypot(pa.y - pc.y);
            let blocked = match grid {
                Some(grid) if turn >= 1e-6 * (ab * bc).max(ab * ca).max(bc * ca) => grid.any_near([pa, pb, pc], &mut blocks),
                _ => {
                    let mut k = next[c];
                    let mut found = false;
                    while k != a && !found {
                        found = blocks(k);
                        k = next[k];
                    }
                    found
                }
            };
            ear = !blocked;
        }
        if !ear && !drop && tried > left {
            // No ear anywhere: cut what is left as a fan.
            let start = i;
            let mut k = next[start];
            while next[k] != start {
                out.push([ring[start].v, ring[k].v, ring[next[k]].v]);
                k = next[k];
            }
            return Ok(tested);
        }
        if ear || drop {
            if ear {
                out.push([pa.v, pb.v, pc.v]);
            }
            next[a] = c;
            prev[c] = a;
            gone[i] = true;
            left -= 1;
            i = a;
            tried = 0;
        } else {
            i = c;
            tried += 1;
        }
    }
    let (a, c) = (prev[i], next[i]);
    out.push([ring[a].v, ring[i].v, ring[c].v]);
    Ok(tested)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_attributes;
