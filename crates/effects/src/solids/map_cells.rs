//! The facets of a bevel with Map Art, divided in an export so that the picture of the bevel lies on
//! them where the canvas draws the art.
//!
//! A facet of a wall or a bevel is a rectangle on the surface laid out flat, and the canvas maps the
//! rectangle onto it by one projective map (`quad_mapper` in `map_art.rs`). A file stretches the
//! picture over each triangle on its own, which gives the same places only when the opposite edges are
//! equally long, as on a wall. A bevel's facet is divided into cells whose corners lie where the
//! projective map puts them, small enough that the triangles stray little from it. Revolve's side needs
//! no cells: its facets are not rectangles laid out flat, and the canvas maps each triangle on its own.

use craft_geom::{Point, Rect};
use vectorcraft_three_d::{Mesh, PlanarFace};

use super::{MAX_MESH_TRIANGLES, SolidMesh};

/// About how far, in points, art on a divided facet may lie from where the canvas draws it.
const TOLERANCE: f64 = 0.25;

/// How far apart, in points, the diagonals of a facet may pass each other when its corners are in one
/// plane: the rounding of the mesh, which moves no surface by more than that.
const FLAT: f64 = 1e-3;

/// The most cells a facet is divided into along each of its edges.
const MAX_CUTS: usize = 64;

/// The most triangles the divided facets add to the meshes of one 3D asset.
const MAX_ADDED: usize = 65_536;

/// Divide the facets of the walls and bevels among `parts`, the meshes of one 3D asset, that show a
/// picture of their Map Art. `uvs` holds, for each part, the place of each position in that picture, or
/// `None` for a part without one, which stays as it is: a part whose map draws nothing shows its own
/// paint, whose places follow the facet's positions. At most 65,536 triangles are added, and none past the 2,000,000 of one
/// asset: the facets are divided less where that runs short.
pub fn divide_mapped<'a>(parts: &mut [SolidMesh], uvs: impl IntoIterator<Item = Option<&'a mut Vec<[f64; 2]>>>) {
    let mut spare = mapped_spare(&*parts);
    for (part, uv) in parts.iter_mut().zip(uvs) {
        let Some(g) = part.graphics.as_mut().filter(|g| g.map.is_some() && g.face == PlanarFace::Side) else { continue };
        let Some(uv) = uv else { continue };
        if let Some((mesh, art, places)) = divided(&part.mesh, &g.art, uv, &mut spare) {
            (part.mesh, g.art, *uv) = (mesh, art, places);
        }
    }
}

/// How many triangles [`divide_mapped`] may add to `parts`, the meshes of one 3D asset.
pub fn mapped_spare<'a>(parts: impl IntoIterator<Item = &'a SolidMesh>) -> usize {
    let total: usize = parts.into_iter().map(|p| p.mesh.triangles.len()).sum();
    MAX_MESH_TRIANGLES.saturating_sub(total).min(MAX_ADDED)
}

/// Triangles, and for each of their corners its point of the surface laid out flat and the point of the
/// art it is made from.
pub type MappedFacets = (Vec<[u32; 3]>, Vec<Point>, Vec<Point>);

/// The facets of `part` as [`divide_mapped`] divides them. `art` holds a point of the art for each
/// position of the part. A point moves with its position, so a cell's corner has the one of its place on
/// the facet. `spare` holds how many triangles may still be added: [`mapped_spare`] for the first part of
/// an asset, and what one part that shows its Map Art leaves for the next. `None` for a part without Map
/// Art on a wall or a bevel, and for one whose facets stay whole.
pub fn mapped_facets(part: &SolidMesh, art: &[Point], spare: &mut usize) -> Option<MappedFacets> {
    let flat = mapped_side(part)?;
    if art.len() != part.mesh.positions.len() {
        return None;
    }
    // The texture coordinates of a corner move with its position too.
    let mesh = Mesh { uvs: art.iter().map(|p| [p.x, p.y]).collect(), ..part.mesh.clone() };
    let (mesh, on, _) = divided(&mesh, flat, &mesh.uvs, spare)?;
    Some((mesh.triangles, on, mesh.uvs.into_iter().map(|[x, y]| Point::new(x, y)).collect()))
}

/// Take from `spare` the triangles that [`divide_mapped`] adds to `part`, which shows its Map Art,
/// without dividing its facets.
pub fn spend_mapped(part: &SolidMesh, spare: &mut usize) {
    if let Some(flat) = mapped_side(part).filter(|flat| flat.len() == part.mesh.positions.len()) {
        // The number of cells does not depend on the places.
        let _ = cells(&Source { mesh: &part.mesh, art: flat, places: &vec![[0.0; 2]; flat.len()] }, spare);
    }
}

/// The points of the flat surface of `part`, when it is a wall or a bevel with Map Art.
fn mapped_side(part: &SolidMesh) -> Option<&[Point]> {
    part.graphics.as_ref().filter(|g| g.map.is_some() && g.face == PlanarFace::Side).map(|g| g.art.as_slice())
}

/// A corner of a facet: its position, normal, texture coordinates, point of the flat surface and place
/// in the picture.
#[derive(Clone, Copy)]
struct Corner {
    at: [f64; 3],
    normal: [f64; 3],
    uv: [f64; 2],
    point: Point,
    place: [f64; 2],
}

/// A facet of two triangles that is a rectangle on the flat surface: its corners in order around the
/// rectangle from its origin along x, and the weight of each in the projective map.
struct Quad {
    corners: [Corner; 4],
    weights: [f64; 4],
    /// The triangles run around the rectangle in the order of `corners`.
    forward: bool,
}

/// `mesh`, whose positions show the points `art` of a flat surface and the places `places` of its
/// picture, with its facets divided, or `None` when they need no division. The cells of a facet with two
/// parallel edges cut its other edges into equal lengths, and all facets are divided into as many cells,
/// so facets side by side share the corners along their common edge. `spare` holds how many triangles
/// may still be added.
pub(super) fn divided(mesh: &Mesh, art: &[Point], places: &[[f64; 2]], spare: &mut usize) -> Option<(Mesh, Vec<Point>, Vec<[f64; 2]>)> {
    if art.len() != mesh.positions.len() || places.len() != art.len() {
        return None;
    }
    let source = Source { mesh, art, places };
    let (quads, across, along) = cells(&source, spare)?;
    let (mut out, mut points, mut pictured) = (Mesh::default(), vec![], vec![]);
    let mut k = 0;
    for quad in quads {
        let part = *mesh.parts.get(k)?;
        let mut push = |triangle: [Corner; 3]| {
            let base = out.positions.len() as u32;
            for c in triangle {
                out.positions.push(c.at);
                out.normals.push(c.normal);
                out.uvs.push(c.uv);
                points.push(c.point);
                pictured.push(c.place);
            }
            out.triangles.push([base, base + 1, base + 2]);
            out.parts.push(part);
        };
        let Some(quad) = quad else {
            push(source.triangle(k)?);
            k += 1;
            continue;
        };
        k += 2;
        for j in 0..along {
            for i in 0..across {
                let at = |i: usize, j: usize| quad.at(i as f64 / across as f64, j as f64 / along as f64);
                let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                for [a, b, c] in [[a, b, c], [a, c, d]] {
                    push(if quad.forward { [a, b, c] } else { [a, c, b] });
                }
            }
        }
    }
    Some((out, points, pictured))
}

/// The facets of `source` in order, `None` for a triangle that is not half of one, and the cells each
/// facet is divided into along its edges and across them, whose triangles are taken from `spare`. `None`
/// when the facets stay whole.
fn cells(source: &Source, spare: &mut usize) -> Option<(Vec<Option<Quad>>, usize, usize)> {
    let mut quads = vec![];
    let mut k = 0;
    while k < source.mesh.triangles.len() {
        let quad = source.quad(k);
        k += if quad.is_some() { 2 } else { 1 };
        quads.push(quad);
    }
    let count = quads.iter().flatten().count();
    let (mut across, mut along) = quads.iter().flatten().map(Quad::cuts).fold((1, 1), |a, b| (a.0.max(b.0), a.1.max(b.1)));
    let added = |across: usize, along: usize| count.saturating_mul(2 * (across * along - 1));
    while added(across, along) > *spare {
        if across > along { across = across.div_ceil(2) } else { along = along.div_ceil(2) }
    }
    if (across, along) == (1, 1) {
        return None;
    }
    *spare -= added(across, along);
    Some((quads, across, along))
}

/// A mesh with the point of the flat surface and the place in the picture of each position.
struct Source<'a> {
    mesh: &'a Mesh,
    art: &'a [Point],
    places: &'a [[f64; 2]],
}

impl Source<'_> {
    /// The corners of triangle `k`.
    fn triangle(&self, k: usize) -> Option<[Corner; 3]> {
        let corner = |i: u32| {
            let i = i as usize;
            Some(Corner {
                at: *self.mesh.positions.get(i)?,
                normal: *self.mesh.normals.get(i)?,
                uv: *self.mesh.uvs.get(i)?,
                point: *self.art.get(i)?,
                place: *self.places.get(i)?,
            })
        };
        let [a, b, c] = *self.mesh.triangles.get(k)?;
        Some([corner(a)?, corner(b)?, corner(c)?])
    }

    /// The facet that triangles `k` and `k + 1` are the halves of, when it is a rectangle on the flat
    /// surface with a projective map onto the facet.
    fn quad(&self, k: usize) -> Option<Quad> {
        let halves = [self.triangle(k)?, self.triangle(k + 1)?];
        let mut all = halves.iter().flatten().map(|c| c.point);
        let first = all.next()?;
        let flat = all.fold(Rect::from_points(first, first), |r, p| r.union_pt(p));
        if flat.width() <= 1e-9 || flat.height() <= 1e-9 {
            return None;
        }
        let ends = [(flat.x0, flat.y0), (flat.x1, flat.y0), (flat.x1, flat.y1), (flat.x0, flat.y1)].map(Point::from);
        // Where each half's corners lie around the rectangle, and the corner each half leaves out.
        let mut around = [[0usize; 3]; 2];
        for (half, around) in halves.iter().zip(&mut around) {
            for (corner, end) in half.iter().zip(around) {
                *end = ends.iter().position(|p| *p == corner.point)?;
            }
        }
        let left_out =
            |half: &[usize; 3]| (0..4).find(|p| !half.contains(p)).filter(|_| half[0] != half[1] && half[1] != half[2] && half[0] != half[2]);
        let (first, second) = (left_out(&around[0])?, left_out(&around[1])?);
        if (first + 2) % 4 != second {
            return None;
        }
        // A half runs around the rectangle in the order of `ends` when, from the corner after the one
        // it leaves out, its next corner is the one after that.
        let forward = |half: &[usize; 3], left: usize| {
            let start = half.iter().position(|p| *p == (left + 1) % 4)?;
            Some(half[(start + 1) % 3] == (left + 2) % 4)
        };
        let turned = forward(&around[0], first)?;
        if forward(&around[1], second)? != turned {
            return None;
        }
        let corner = |end: Point| {
            let mut found = halves.iter().flatten().filter(|c| c.point == end);
            let one = *found.next()?;
            found.all(|c| c.at == one.at).then_some(one)
        };
        let corners = [corner(ends[0])?, corner(ends[1])?, corner(ends[2])?, corner(ends[3])?];
        Some(Quad { weights: weights(corners.map(|c| c.at))?, corners, forward: turned })
    }
}

/// The weights of the corners of a quadrilateral in the projective map from a rectangle onto it: how
/// far along each diagonal the other crosses it, and the rest of the way. `None` for a corner on the
/// line through its neighbors, for a quadrilateral that is not convex, which has no such map, and for
/// one whose corners are not in one plane (a bevel at a sharp corner), whose cells would bend it.
fn weights([a, b, c, d]: [[f64; 3]; 4]) -> Option<[f64; 4]> {
    let (ac, bd, ab) = (minus(c, a), minus(d, b), minus(b, a));
    let normal = cross(ac, bd);
    let size = dot(normal, normal);
    // How far apart the diagonals pass each other.
    if (dot(ab, normal) / size.sqrt()).abs() > FLAT {
        return None;
    }
    let s = dot(cross(ab, bd), normal) / size;
    let t = dot(cross(ab, ac), normal) / size;
    let weights = [1.0 - s, 1.0 - t, s, t];
    weights.iter().all(|w| w.is_finite() && *w > 1e-6).then_some(weights)
}

impl Quad {
    /// The corner of a cell at share `s` of the facet's edges along the rectangle and share `t` of those
    /// across it.
    fn at(&self, s: f64, t: f64) -> Corner {
        let [a, b, c, d] = self.weights;
        // The shares of the rectangle that the map takes there: exact where opposite edges have weights in
        // one ratio, as on a facet with two parallel edges.
        let back = |s: f64, near: f64, far: f64| s * near / (s * near + (1.0 - s) * far);
        let (u, v) = (back(s, a + d, b + c), back(t, a + b, d + c));
        let flat = [(1.0 - u) * (1.0 - v), u * (1.0 - v), u * v, (1.0 - u) * v];
        let total = flat[0] * a + flat[1] * b + flat[2] * c + flat[3] * d;
        let mapped = [flat[0] * a / total, flat[1] * b / total, flat[2] * c / total, flat[3] * d / total];
        let sum = |shares: [f64; 4], value: &dyn Fn(&Corner) -> f64| self.corners.iter().zip(shares).map(|(c, s)| value(c) * s).sum::<f64>();
        let normal = [0, 1, 2].map(|k| sum(mapped, &|c| c.normal[k]));
        let length = dot(normal, normal).sqrt();
        Corner {
            at: [0, 1, 2].map(|k| sum(mapped, &|c| c.at[k])),
            normal: if length > 1e-9 { normal.map(|n| n / length) } else { self.corners[0].normal },
            uv: [0, 1].map(|k| sum(mapped, &|c| c.uv[k])),
            point: Point::new(sum(flat, &|c| c.point.x), sum(flat, &|c| c.point.y)),
            place: [0, 1].map(|k| sum(flat, &|c| c.place[k])),
        }
    }

    /// How many cells the facet needs along the rectangle and across it.
    fn cuts(&self) -> (usize, usize) {
        let [a, b, c, d] = self.weights;
        let [pa, pb, pc, pd] = self.corners.map(|c| c.at);
        let edge = |p: [f64; 3], q: [f64; 3]| dot(minus(q, p), minus(q, p)).sqrt();
        let (wide, tall) = (edge(pa, pb).max(edge(pd, pc)), edge(pa, pd).max(edge(pb, pc)));
        // The weights of two opposite edges are as their lengths. With `n` cells in a row from one of
        // them to the other, `along` apart, the middle of a cell is off by about
        // `across * (long - short) / long / 4n` along those edges and at most
        // `along * (long - short) / short / 4n²` from one to the other.
        let count = |(p, q): (f64, f64), across: f64, along: f64| {
            let (long, short) = (p.max(q), p.min(q));
            let sideways = across * (long - short) / long / (4.0 * TOLERANCE);
            let forward = along * (long - short) / short / (4.0 * TOLERANCE);
            (sideways.max(forward.sqrt()).ceil() as usize).clamp(1, MAX_CUTS)
        };
        (count((a, b), tall, wide).max(count((d, c), tall, wide)), count((a, d), wide, tall).max(count((b, c), wide, tall)))
    }
}

fn minus(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
