//! The parts of a surface that the opaque art drawn with one of its faces covers, each through the
//! map of the face it lies on.
//!
//! [`Edges::reach`] moves the map of a face out past its edges, so that its art covers the strip that
//! its seam stroke takes from the faces beside it. A [`Patch`] holds the face and the faces beside it
//! as far as the lap goes, and the art on each of them goes through its own map. It is used where the
//! next face is seen at another scale, where the face's map would put the art of the strip off its
//! place, and around a face that was cut where it passes through another one.

use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::kurbo::{Join, PathEl, Stroke};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Vec2, shapes};
use vectorcraft_doc::color::Paint;
use vectorcraft_three_d::FacetCut;

use super::super::map_art::{Mapper, box_of, clip_convex};
use super::super::{MAX_SURFACE_CUTS, MAX_SURFACE_POINTS, SURFACE_TOLERANCE, Unrolled, anchors, takes_lap, worked};
use super::{
    Beside, Corner, Cuts, EDGE_TOLERANCE, Edge, Edges, Face, MAX_FACES_PER_SIDE, SURFACE_LAP, UNDER_LAP, WHOLE, beside, bridged, clip_side, convex,
    corner, edge_key, inside, joined, normalized, points_in, spans_within, turn,
};
use crate::revolve::{MAX_PAINT_COPIES, paint_bytes};

/// The least area of a part of a face that takes art, in square points.
const LEAST_AREA: f64 = 1e-9;

/// How far the outline of a piece may run from the line it was cut along, in points.
const CUT_TOLERANCE: f64 = 1e-3;

/// How far the ends of an [`Edge`] may lie from the corners it was made from, in points.
const CORNER_STEP: f64 = 2e-5;

/// The most parts of faces in one patch, the most faces looked at for it, and the most walls that it
/// goes around.
const MAX_TILES: usize = 128;
const MAX_STEPS: usize = 256;
const MAX_WALLS: usize = 16;

/// The most parts of faces looked at for the patches of one object's surfaces, the most points that
/// they cut, the most that they draw, and the most steps that their sweeps take.
const MAX_PATCH_STEPS: usize = 500_000;
const MAX_PATCH_CUTS: usize = MAX_SURFACE_CUTS / 4;
const MAX_PATCH_POINTS: usize = MAX_SURFACE_POINTS / 4;
const MAX_PATCH_SWEEPS: usize = MAX_SURFACE_CUTS / 2;

/// The most parts of one patch that take a copy of a gradient of their own ([`Tint`]).
const MAX_TINTS: usize = 16;
/// The allowance in bytes for tint paint copies, on top of [`MAX_PAINT_COPIES`].
const MAX_PATCH_PAINTS: usize = MAX_PAINT_COPIES / 16;

/// How far a patch goes, in points on the page.
#[derive(Clone, Copy)]
pub(in super::super) struct Laps {
    /// Past the face, over its own surface.
    pub(in super::super) own: f64,
    /// Past the face, over another surface.
    between: f64,
    /// Past the diagonal of the face, for a patch of one of its two triangles.
    diagonal: f64,
}

impl Laps {
    /// The laps of a face drawn with a seam stroke `seam` wide, for a part on its own and for one
    /// under art that is not opaque, as [`Edges::reach`] has them.
    pub(in super::super) fn of(seam: f64, highlighted: bool) -> [Self; 2] {
        let half = seam / 2.0;
        let most = half + if highlighted { 0.0 } else { SURFACE_LAP };
        let between = if seam > 0.0 { half } else { UNDER_LAP };
        [most, most.min(half.max(UNDER_LAP))].map(|own| Self { own, between: between.min(own), diagonal: 0.0 })
    }

    /// The same laps, with `diagonal` past the diagonal of the face.
    pub(in super::super) fn with_diagonal(self, diagonal: f64) -> Self {
        Self { diagonal, ..self }
    }
}

/// How the art on a part of a face is placed on the page.
#[derive(Clone)]
pub(in super::super) struct Place {
    pub(in super::super) map: Mapper,
    /// The map that places its gradients.
    pub(in super::super) paint: Affine,
}

/// A part of a face that one map takes onto the page.
pub(in super::super) struct Part {
    /// Which part of the face it is.
    pub(in super::super) number: usize,
    /// Its corners on the unrolled surface.
    pub(in super::super) uv: Vec<Point>,
    pub(in super::super) place: Place,
}

/// What the patches of one object's surfaces have taken, against limits of their own.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct PatchWork {
    steps: usize,
    cuts: usize,
    points: usize,
    sweeps: usize,
    /// The bytes used by tints under [`MAX_PATCH_PAINTS`].
    paints: usize,
}

impl PatchWork {
    /// Is there none left for another patch?
    pub(in super::super) fn spent(&self) -> bool {
        self.steps > MAX_PATCH_STEPS || self.cuts > MAX_PATCH_CUTS || self.points > MAX_PATCH_POINTS
    }

    /// Count `parts` parts of faces looked at. `None` past the limit.
    fn look(&mut self, parts: usize) -> Option<()> {
        self.steps = self.steps.saturating_add(parts);
        worked(parts);
        (self.steps <= MAX_PATCH_STEPS).then_some(())
    }

    /// Count `points` points cut, or as many pieces looked at. `None` past the limit.
    pub(in super::super) fn cut(&mut self, points: usize) -> Option<()> {
        self.cuts = self.cuts.saturating_add(points);
        worked(points);
        (self.cuts <= MAX_PATCH_CUTS).then_some(())
    }

    /// Count `points` points drawn. `None` past the limit.
    fn draw(&mut self, points: usize) -> Option<()> {
        self.points = self.points.saturating_add(points);
        worked(points);
        (self.points <= MAX_PATCH_POINTS).then_some(())
    }

    /// Count a sweep of `points` points, by their square. `None` for one that does not fit, which is
    /// not counted.
    fn sweep(&mut self, points: usize) -> Option<()> {
        let steps = points.saturating_mul(points);
        let next = self.sweeps.saturating_add(steps);
        if next > MAX_PATCH_SWEEPS {
            return None;
        }
        self.sweeps = next;
        worked(steps);
        Some(())
    }

    /// Count a tint's copy of `paint` if it fits [`MAX_PATCH_PAINTS`]. Return `false` without counting it otherwise.
    pub(in super::super) fn copy(&mut self, paint: &Paint) -> bool {
        let paints = self.paints.saturating_add(paint_bytes(paint));
        if paints > MAX_PATCH_PAINTS {
            return false;
        }
        self.paints = paints;
        true
    }
}

/// A line on the page, and how far past it a patch may go.
#[derive(Clone, Copy)]
struct Limit {
    at: Point,
    /// The way across the line, of length one.
    out: Vec2,
    by: f64,
}

impl Limit {
    /// The line through `a` and `b`. `None` when they are one point.
    fn along([a, b]: [Point; 2]) -> Option<Self> {
        let along = (b - a) / a.distance(b);
        along.is_finite().then(|| Self { at: a, out: Vec2::new(-along.y, along.x), by: 0.0 })
    }

    /// How far `p` is from where the patch ends: negative past it.
    fn room(&self, p: Point) -> f64 {
        self.by - (p - self.at).dot(self.out)
    }

    /// The same end for a patch on the other side of it.
    fn flipped(&self) -> Self {
        Self { at: self.at, out: -self.out, by: -self.by }
    }

    /// Does a patch that ends there hold all of `page`, up to how far an outline may run from a cut?
    fn leaves(&self, page: &[Point]) -> bool {
        page.iter().all(|p| self.room(*p) > -CUT_TOLERANCE)
    }
}

/// A face that another one was cut at, between the two pieces of that one.
#[derive(Clone, Copy)]
struct Wall {
    /// The line of the cut, which leaves the side of one of the pieces.
    line: Limit,
    /// The lines at the two ends of the wall, which leave what lies past them.
    ends: [Limit; 2],
    /// The part of the line of the cut that the wall covers.
    part: [Point; 2],
}

impl Wall {
    fn new(cut: &FacetCut) -> Option<Self> {
        let [from, to] = cut.line;
        let [first, second] = cut.ends;
        // The wall lies between each of its ends and the other end of the line.
        let past = |end: [Point; 2], wall: Point| Limit::along(end).map(|end| if end.room(wall) < 0.0 { end } else { end.flipped() });
        Some(Self { line: Limit::along(cut.line)?, ends: [past(first, to)?, past(second, from)?], part: cut.wall })
    }

    /// The wall with the line of the cut leaving the side that the face with the outline `page` is on.
    /// `None` for a face on both sides of that line: it lies past an end of the wall.
    fn beside(&self, page: &[Point]) -> Option<Self> {
        let line = [self.line, self.line.flipped()].into_iter().find(|line| line.leaves(page))?;
        Some(Self { line, ..*self })
    }

    /// The limits of the parts of the convex `page` within `limits` that are not behind the wall: on
    /// the near side of the cut, or past an end of the wall. No part lies over another.
    fn parts(&self, page: &[Point], limits: Vec<Limit>) -> Vec<Vec<Limit>> {
        let shown = within(page, &limits);
        let (far, [first, second]) = (self.line.flipped(), self.ends);
        if [self.line, first, second].iter().any(|free| free.leaves(&shown)) {
            return vec![limits];
        }
        let mut ways = vec![vec![far, first], vec![far, first.flipped(), second]];
        if !far.leaves(&shown) {
            ways.push(vec![self.line]);
        }
        ways.into_iter().map(|way| [limits.as_slice(), &way].concat()).collect()
    }
}

/// The lines that end a patch around the convex `page`, wound with its inside on the positive side of
/// each edge: `lap` past each edge, by its ends, and as far past each corner.
fn around(page: &[Point], lap: &dyn Fn(Point, Point) -> f64) -> Vec<Limit> {
    let sides = page.iter().zip(page.iter().cycle().skip(1)).filter(|(a, b)| a.distance(**b) > EDGE_TOLERANCE);
    let sides: Vec<Limit> = sides
        .map(|(&a, &b)| {
            let along = (b - a) / a.distance(b);
            Limit { at: b, out: Vec2::new(along.y, -along.x), by: lap(a, b) }
        })
        .collect();
    let corners = sides.iter().zip(sides.iter().cycle().skip(1)).filter_map(|(one, next)| {
        let out = one.out + next.out;
        let length = out.hypot();
        // Where the page hardly turns, the lines along the edges meet at the lap.
        (one.out.dot(next.out) < 0.99 && length > EDGE_TOLERANCE).then(|| Limit { at: one.at, out: out / length, by: one.by.max(next.by) })
    });
    let corners: Vec<Limit> = corners.collect();
    sides.into_iter().chain(corners).collect()
}

/// The part of the convex `polygon` that `limits` leave.
fn within(polygon: &[Point], limits: &[Limit]) -> Vec<Point> {
    let mut part = polygon.to_vec();
    for limit in limits {
        if part.iter().any(|p| limit.room(*p) < 0.0) {
            part = clip_side(&part, |p| limit.room(p));
        }
    }
    part.dedup_by(|a, b| a.distance(*b) <= EDGE_TOLERANCE);
    while part.len() > 1 && part.first().zip(part.last()).is_some_and(|(a, b)| a.distance(*b) <= EDGE_TOLERANCE) {
        part.pop();
    }
    part
}

/// Does a point of the line from `a` to `b` lie within `limits`, up to the rounding of an [`Edge`]?
fn crosses([a, b]: [Point; 2], limits: &[Limit]) -> bool {
    let (mut start, mut end) = (0.0f64, 1.0f64);
    for limit in limits {
        let (at_a, at_b) = (limit.room(a) + CORNER_STEP, limit.room(b) + CORNER_STEP);
        if at_a < 0.0 && at_b < 0.0 {
            return false;
        }
        if at_a < 0.0 {
            start = start.max(at_a / (at_a - at_b));
        } else if at_b < 0.0 {
            end = end.min(at_a / (at_a - at_b));
        }
    }
    start <= end
}

/// The least length on the page of a line that is 1 long before `map`.
fn least_scale(map: Affine) -> f64 {
    let [a, b, c, d, ..] = map.as_coeffs();
    let (half, det) = ((a * a + b * b + c * c + d * d) / 2.0, (a * d - b * c).abs());
    let most = (half + (half * half - det * det).max(0.0).sqrt()).sqrt();
    if most > 0.0 { det / most } else { 0.0 }
}

/// Are two places on the page for the same art farther than [`SURFACE_TOLERANCE`] from each other?
fn apart(one: Point, other: Point) -> bool {
    let off = one.distance(other);
    off.is_nan() || off > SURFACE_TOLERANCE
}

/// A part of a face as a patch uses it.
struct Region {
    number: usize,
    /// Its corners on the page.
    corners: Vec<Point>,
    /// What the face covers on the page within those corners, or a convex polygon around that, wound
    /// with its inside on the positive side of each edge.
    page: Vec<Point>,
    /// The box of its corners on the unrolled surface.
    uv: Rect,
    place: Place,
    /// The [`least_scale`] of the map at its middle.
    scale: f64,
    /// The outline of the face, when `page` goes past it.
    rim: Option<Arc<PathData>>,
}

impl Region {
    /// Its corners at the ends of `edge`. `None` when it does not have that edge.
    fn ends(&self, edge: Edge) -> Option<[Point; 2]> {
        let at = |c: Corner| {
            self.corners.iter().copied().find(|p| {
                let (x, y) = corner(*p);
                x.abs_diff(c.0) <= 1 && y.abs_diff(c.1) <= 1
            })
        };
        Some([at(edge.0)?, at(edge.1)?])
    }

    /// The unit normal to the edge pointing away from this region.
    fn outward(&self, [a, b]: [Point; 2]) -> Vec2 {
        let along = (b - a) / a.distance(b);
        let normal = Vec2::new(along.y, -along.x);
        let inward: f64 = self.corners.iter().map(|p| normal.dot(*p - a)).sum();
        if inward > 0.0 { -normal } else { normal }
    }

    /// Does this region's map put art `reach` past the chord farther than [`SURFACE_TOLERANCE`]
    /// from where the region on the other side has it?
    fn drifts(&self, beside: &Region, [a, b]: [Point; 2], reach: f64) -> bool {
        let out = self.outward([a, b]) * reach;
        let (own, next) = (&self.place.map, &beside.place.map);
        let back = |p: Point| own.back(p).filter(|q| own.holds(*q) && next.holds(*q));
        [a + out, b + out].into_iter().any(|p| back(p).is_none_or(|q| apart(p, next.at(q))))
    }
}

/// How far the curve's control points reach past the edge's chord.
fn curve_reach(curve: &BezPath, start: Point, out: Vec2) -> f64 {
    curve
        .iter()
        .filter_map(|el| match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => Some([p; 3]),
            PathEl::QuadTo(p, q) => Some([p, q, q]),
            PathEl::CurveTo(p, q, r) => Some([p, q, r]),
            PathEl::ClosePath => None,
        })
        .flatten()
        .map(|p| out.dot(p - start))
        .fold(0.0, f64::max)
}

/// A face added to [`Edges`], with what a patch needs of it.
pub(super) struct Mapped {
    surface: usize,
    /// The range of its edges in `Edges::boundary`.
    pub(super) boundary: Range<usize>,
    /// What it covers on the page, as in [`Region::page`].
    page: Vec<Point>,
    /// The ends of the line between its two parts.
    diagonal: Option<(Point, Point)>,
    /// Empty for a face added without maps, and for one that is not convex.
    regions: Vec<Region>,
    /// For a piece of a face that was cut, the faces it was cut at, and the parts of the cuts past
    /// those, as edges, where it may have another piece beside it.
    walls: Vec<Wall>,
    joins: Vec<Edge>,
}

impl Mapped {
    /// A face of `surface` with the edges `boundary`, without maps.
    pub(super) fn new(surface: usize, boundary: Range<usize>) -> Self {
        Self { surface, boundary, page: vec![], diagonal: None, regions: vec![], walls: vec![], joins: vec![] }
    }

    /// Take the maps of `parts`, the parts of `face`.
    fn map(&mut self, face: Face<'_>, parts: Vec<Part>) {
        let (page, rim) = match face.outline {
            None => (face.page.to_vec(), None),
            Some(outline) => straight(outline).map_or_else(|| (hull(outline), Some(Arc::new(outline.clone()))), |polygon| (polygon, None)),
        };
        self.page = page;
        if turn(&self.page) < 0.0 {
            self.page.reverse();
        }
        if !convex(face.page, turn(face.page).signum()) || !convex(&self.page, 1.0) {
            return;
        }
        self.diagonal = face.page.first().copied().zip(face.page.get(2).copied()).filter(|_| parts.len() > 1);
        self.regions = parts.into_iter().filter_map(|part| self.region(part, rim.as_ref())).collect();
    }

    /// The region of the face that `part` maps.
    fn region(&self, Part { number, uv, place }: Part, rim: Option<&Arc<PathData>>) -> Option<Region> {
        let corners: Vec<Point> = uv.iter().map(|p| place.map.at(*p)).collect();
        let page = match self.diagonal {
            Some((a, b)) => {
                let off = |p: &Point| (b - a).cross(*p - a).abs();
                let own = corners.iter().copied().max_by(|p, q| off(p).total_cmp(&off(q)))?;
                beside(&self.page, (a, b, own))
            }
            None => self.page.clone(),
        };
        let uv = box_of(&uv)?;
        let scale = least_scale(place.map.local(uv));
        Some(Region { number, corners, page, uv, place, scale, rim: rim.cloned() })
    }

    /// Does the line from `a` to `b` run along the line between the two parts?
    fn along_diagonal(&self, a: Point, b: Point) -> bool {
        self.diagonal.is_some_and(|(p, q)| {
            let along = (q - p) / p.distance(q);
            [a, b].iter().all(|e| along.cross(*e - p).abs() <= EDGE_TOLERANCE)
        })
    }
}

/// The corners of `outline` when it is one convex polygon.
fn straight(outline: &PathData) -> Option<Vec<Point>> {
    let [sp] = outline.subpaths.as_slice() else { return None };
    let points: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    ((0..sp.segment_count()).all(|k| sp.segment_is_line(k)) && convex(&points, turn(&points).signum())).then_some(points)
}

/// A convex polygon around `outline`, wound with its inside on the positive side of each edge.
fn hull(outline: &PathData) -> Vec<Point> {
    let curves = outline.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|k| sp.segment(k)));
    shapes::convex_hull(curves.flat_map(|c| [c.p0, c.p1, c.p2, c.p3]).collect())
}

/// The strips beside a face whose own map would put some art on them off its place.
pub(in super::super) struct Strips {
    /// A box on the unrolled surface that holds the face and the strips.
    pub(in super::super) area: Rect,
    /// Is the face, or one beside it, a piece of a face that was cut?
    cut: bool,
}

impl Strips {
    /// Does opaque art meeting the area need a [`Patch`]? It does beside a cut, when it has a
    /// gradient, or when an edge runs through the area. Return `false` past the work limits.
    pub(in super::super) fn take(&self, piece: &Unrolled, work: &mut PatchWork) -> bool {
        takes_lap(piece)
            && piece.bounds.overlaps(self.area)
            && !work.spent()
            && (self.cut || matches!(piece.paint, Paint::Gradient(_)) || runs_through(piece, self.area, work))
    }
}

/// A face beside another one.
struct Crossing {
    face: usize,
    /// The edge or the cut between them, and the part of it that they share.
    edge: Edge,
    line: [Point; 2],
}

/// The part of the edge between `own` and `next` that they share, from its first point to its last.
fn shared(edge: Edge, own: &Beside, next: &Beside) -> [Point; 2] {
    let both = own.spans.iter().flat_map(|a| next.spans.iter().map(move |b| [a[0].max(b[0]), a[1].min(b[1])]));
    let [start, end] = both.filter(|[start, end]| start < end).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]).unwrap_or(WHOLE);
    let [a, b] = [edge.0, edge.1].map(|(x, y)| Point::new(x as f64 / 1e5, y as f64 / 1e5));
    [a.lerp(b, start), a.lerp(b, end)]
}

impl Edges {
    /// Add `face` with the maps of its `parts`, and with `cuts`, those of the face that it is a piece of
    /// ([`vectorcraft_three_d::Facet::cuts`]). Returns the index of the face, for [`Self::patches`].
    pub(in super::super) fn add_mapped(&mut self, face: Face<'_>, parts: Vec<Part>, cuts: &[FacetCut]) -> usize {
        let id = self.faces.len();
        self.add(face);
        let past = cuts.iter().flat_map(|cut| [[cut.line[0], cut.wall[0]], [cut.wall[1], cut.line[1]]]);
        let joins = past.filter_map(|join| self.add_join(face, id, join)).collect();
        if let Some(added) = self.faces.get_mut(id) {
            added.walls = cuts.iter().filter_map(Wall::new).collect();
            added.joins = joins;
            added.map(face, parts);
        }
        id
    }

    /// Add the part of a cut beside piece `id` from `from` to `to` as an edge, for the piece across it
    /// to find. `None` for one without a length and when the outline of the piece does not follow it.
    fn add_join(&mut self, piece: Face<'_>, id: usize, [from, to]: [Point; 2]) -> Option<Edge> {
        let edge = edge_key(from, to).filter(|_| from.distance(to) > CORNER_STEP)?;
        let (low, high) = if corner(from) == edge.0 { (from, to) } else { (to, from) };
        let outline = piece.outline?;
        let spans = spans_within(outline, (low, high), CUT_TOLERANCE);
        let faces = self.edges.entry(edge).or_default();
        if spans.is_empty() || faces.len() >= 2 * MAX_FACES_PER_SIDE {
            return None;
        }
        let side: f64 = outline.subpaths.iter().flat_map(|sp| &sp.anchors).map(|a| (high - low).cross(a.p - low)).sum();
        let uv = [edge.0, edge.1];
        let (across, depth, half) = (0.0, 0.0, 0.0);
        faces.push(Beside { face: id, surface: piece.surface, side: side > 0.0, uv, spans, curve: None, across, depth, half, ends: [None; 2] });
        Some(edge)
    }

    /// The strips as far as `laps` go beside face `id`, and past the line between its two parts. `None`
    /// where moving the edges of the face out puts all art within [`SURFACE_TOLERANCE`] of its place.
    pub(in super::super) fn strips(&self, id: usize, laps: Laps) -> Option<Strips> {
        let face = self.faces.get(id).filter(|face| laps.own > 0.0 && !face.regions.is_empty())?;
        let mut cut = !face.walls.is_empty();
        // The second part of the face goes over the first one.
        let mut drifts = match (face.regions.as_slice(), face.diagonal) {
            ([first, second], Some((a, b))) => second.drifts(first, [a, b], laps.diagonal),
            _ => false,
        };
        let mut scale = face.regions.iter().map(|r| r.scale).fold(f64::INFINITY, f64::min);
        let mut extra = 0.0f64;
        for &edge in self.boundary.get(face.boundary.clone())? {
            let Some((side, beyond)) = self.across(edge, id) else { continue };
            for next in beyond {
                let Some(other) = self.faces.get(next.face) else { continue };
                cut |= !other.walls.is_empty();
                // Across an unrolled cut and between surfaces, the strip holds no art of the neighbor.
                if other.surface != face.surface || side.uv != next.uv {
                    continue;
                }
                let own = face.regions.iter().filter_map(|r| Some((r, r.ends(edge)?)));
                for (region, line) in own {
                    let past = side.curve.as_ref().map_or(0.0, |curve| curve_reach(curve, line[0], region.outward(line)));
                    for beside in other.regions.iter().filter(|r| r.ends(edge).is_some()) {
                        scale = scale.min(beside.scale);
                        extra = extra.max(past);
                        drifts |= region.drifts(beside, line, laps.own + past);
                    }
                }
            }
        }
        if !cut && !drifts {
            return None;
        }
        // The strips on the unrolled surface, with room for faces farther out that are narrower still.
        let reach = (4.0 * laps.own + extra) / scale;
        let uv = face.regions.iter().map(|r| r.uv).reduce(|a, b| a.union(b))?;
        Some(Strips { area: uv.inflate(reach, reach), cut })
    }

    /// The patches of part `part` of face `id`, or of all of it, for each of `laps`: those of opaque art
    /// on its own, and of opaque art under art that is not, or `None` for one that no art takes. `None`
    /// when a face that a patch meets has no maps, a map does not reach as far, or a patch takes more
    /// than [`MAX_TILES`] parts, and past the limits of `work`.
    pub(in super::super) fn patches(
        &self,
        id: usize,
        part: Option<usize>,
        laps: [Option<Laps>; 2],
        work: &mut PatchWork,
    ) -> Option<[Option<Patch>; 2]> {
        let mut patch = |laps: Option<Laps>| laps.map_or(Some(None), |laps| self.patch(id, part, laps, work).map(Some));
        let [alone, under] = laps;
        Some([patch(alone)?, patch(under)?])
    }

    /// One of the [`Self::patches`].
    fn patch(&self, id: usize, part: Option<usize>, laps: Laps, work: &mut PatchWork) -> Option<Patch> {
        let face = self.faces.get(id)?;
        let (own, rest): (Vec<&Region>, Vec<&Region>) = face.regions.iter().partition(|r| part.is_none_or(|part| r.number == part));
        let page = if rest.is_empty() { &face.page } else { &own.first()?.page };
        let [near, between] = [laps.own, laps.between].map(|lap| {
            let split = |a: Point, b: Point| !rest.is_empty() && face.along_diagonal(a, b);
            around(page, &|a, b| if split(a, b) { laps.diagonal.min(lap) } else { lap })
        });
        let first = own.first()?;
        let rim = first.rim.as_deref().filter(|_| self.has_curved_neighbor(id, face));
        let band = |lap, work: &mut PatchWork| match rim.filter(|_| lap > 0.0) {
            Some(outline) => outline_band(outline, lap, work).map(Some),
            None => Some(None),
        };
        let [near_band, between_band] = if laps.own == laps.between {
            let band = band(laps.own, work)?;
            [band.clone(), band]
        } else {
            [band(laps.own, work)?, band(laps.between, work)?]
        };
        let mut tiles = vec![];
        own.iter().try_for_each(|region| lay(&mut tiles, region, TileReach { limits: &[], band: None }, None, work))?;
        let (kept, paint) = (tiles.len(), first.place.paint);
        rest.iter().try_for_each(|region| lay(&mut tiles, region, TileReach { limits: &near, band: None }, None, work))?;
        let reaches = [TileReach { limits: &near, band: near_band.as_ref() }, TileReach { limits: &between, band: between_band.as_ref() }];
        self.walk((id, page), reaches, &mut tiles, work)?;
        for tile in tiles.iter_mut().skip(kept) {
            tile.off = tile.window.iter().any(|q| apart(paint * *q, tile.place.paint * *q));
        }
        let bounds = tiles.iter().map(|t| t.bounds).reduce(|a, b| a.union(b))?;
        Some(Patch { tiles, bounds })
    }

    /// Does this face share a curved edge with another face?
    fn has_curved_neighbor(&self, id: usize, face: &Mapped) -> bool {
        self.boundary
            .get(face.boundary.clone())
            .into_iter()
            .flatten()
            .any(|&edge| self.across(edge, id).is_some_and(|(own, mut beyond)| own.curve.is_some() && beyond.next().is_some()))
    }

    /// Add what `near` leaves of the faces around face `id`, or around the part `page` of it, to `tiles`:
    /// from one to the next across the edges they share within it, and nothing behind the walls that
    /// they were cut at. What `between` leaves of other surfaces comes last, with the art placed as on
    /// the face that the patch comes from there.
    fn walk(&self, (id, page): (usize, &[Point]), [near, between]: [TileReach<'_>; 2], tiles: &mut Vec<Tile>, work: &mut PatchWork) -> Option<()> {
        let surface = self.faces.get(id)?.surface;
        // Each piece of a cut face has the walls of all its cuts, so the same one may come more than once.
        let (mut walls, mut known): (Vec<Wall>, HashSet<Option<Edge>>) = Default::default();
        let mut seen = HashSet::new();
        let mut steps: VecDeque<(usize, Option<Place>)> = VecDeque::from([(id, None)]);
        let mut others = VecDeque::new();
        while let Some((at, place)) = steps.pop_front().or_else(|| others.pop_front()) {
            if !seen.insert(at) {
                continue;
            }
            work.look(1)?;
            if seen.len() > MAX_STEPS {
                return None;
            }
            let face = self.faces.get(at)?;
            for wall in face.walls.iter().filter_map(|wall| wall.beside(page)).filter(|wall| crosses(wall.part, near.limits)) {
                if known.insert(edge_key(wall.part[0], wall.part[1])) {
                    walls.push(wall);
                }
            }
            if walls.len() > MAX_WALLS {
                return None;
            }
            let around = if place.is_some() { between } else { near };
            let mut parts = vec![around.limits.to_vec()];
            if at != id {
                for wall in &walls {
                    work.look(parts.len())?;
                    parts = parts.into_iter().flat_map(|limits| wall.parts(&face.page, limits)).collect();
                }
                parts = cover(face, parts, around.band, place.as_ref(), tiles, work)?;
            }
            for next in self.beyond(at, face).filter(|next| parts.iter().any(|limits| crosses(next.line, limits))) {
                let Some(other) = self.faces.get(next.face) else { continue };
                if other.surface != surface {
                    let from = face.regions.iter().find(|r| r.ends(next.edge).is_some());
                    others.extend(place.as_ref().or(from.map(|r| &r.place)).map(|place| (next.face, Some(place.clone()))));
                } else if place.is_none() {
                    steps.push_back((next.face, None));
                }
            }
        }
        Some(())
    }

    /// The faces beside `face`, the one with index `id`: across its edges, and across its cuts.
    fn beyond<'e>(&'e self, id: usize, face: &'e Mapped) -> impl Iterator<Item = Crossing> + 'e {
        let edges = self.boundary.get(face.boundary.clone()).into_iter().flatten().chain(&face.joins);
        edges
            .filter_map(move |edge| Some((*edge, self.across(*edge, id)?)))
            .flat_map(|(edge, (own, beyond))| beyond.map(move |next| Crossing { face: next.face, edge, line: shared(edge, own, next) }))
    }
}

/// The area of the outline and its round stroke, to fill under Non-zero.
fn outline_band(outline: &PathData, lap: f64, work: &mut PatchWork) -> Option<Arc<PathData>> {
    let points = anchors(outline);
    let path = outline.to_bezpath();
    let style = Stroke::new(2.0 * lap).with_join(Join::Round);
    work.sweep(points)?;
    let stroke = crate::stroke::expand(&path, &style, SURFACE_TOLERANCE);
    if !stroke.is_finite() || stroke.elements().is_empty() {
        return None;
    }
    // Normalizing both areas gives their outer contours the same winding.
    work.sweep(points)?;
    let mut band = normalized(&path, FillRule::NonZero)?;
    work.sweep(stroke.elements().len())?;
    band.extend(normalized(&stroke, FillRule::NonZero)?);
    Some(Arc::new(PathData::from_bezpath(&band)))
}

/// The limits of a tile and the band that clips its outline.
#[derive(Clone, Copy)]
struct TileReach<'a> {
    limits: &'a [Limit],
    band: Option<&'a Arc<PathData>>,
}

/// Add each of `parts` of `face` to `tiles`, with the art placed as `place` says or as on the face.
/// Return the parts that hold some art, or `None` if one cannot be added.
fn cover(
    face: &Mapped,
    parts: Vec<Vec<Limit>>,
    band: Option<&Arc<PathData>>,
    place: Option<&Place>,
    tiles: &mut Vec<Tile>,
    work: &mut PatchWork,
) -> Option<Vec<Vec<Limit>>> {
    if face.page.is_empty() {
        return None;
    }
    // A face seen edge-on has no area but may lie between two that do.
    let flat = turn(&face.page).abs() <= 2.0 * LEAST_AREA;
    let holds = |part: &[Point]| if flat { part.len() > 1 } else { turn(part).abs() > 2.0 * LEAST_AREA };
    let parts: Vec<Vec<Limit>> = parts.into_iter().filter(|limits| holds(&within(&face.page, limits))).collect();
    if flat || parts.is_empty() {
        return Some(parts);
    }
    if face.regions.is_empty() {
        return None;
    }
    parts.iter().try_for_each(|limits| face.regions.iter().try_for_each(|region| lay(tiles, region, TileReach { limits, band }, place, work)))?;
    Some(parts)
}

/// Add the part of `region` within `reach` to `tiles`, with the art placed as `place` says or as on
/// the region. Return `None` when the map does not reach, a cut fails, or the work exceeds its limits.
fn lay(tiles: &mut Vec<Tile>, region: &Region, reach: TileReach<'_>, place: Option<&Place>, work: &mut PatchWork) -> Option<()> {
    let page = within(&region.page, reach.limits);
    if page.len() < 3 || turn(&page) <= 2.0 * LEAST_AREA {
        return Some(());
    }
    if tiles.len() >= MAX_TILES {
        return None;
    }
    let place = place.unwrap_or(&region.place).clone();
    let mut window = page.iter().map(|p| place.map.back(*p).filter(|q| place.map.holds(*q))).collect::<Option<Vec<Point>>>()?;
    if turn(&window) < 0.0 {
        window.reverse();
    }
    let bounds = box_of(&window)?;
    let rim = match (&region.rim, reach.band) {
        (Some(rim), Some(band)) => {
            work.sweep(anchors(rim).saturating_add(anchors(band)))?;
            let cut = inside(&rim.to_bezpath(), FillRule::NonZero, band)?;
            if cut.elements().is_empty() {
                return Some(());
            }
            Some(Arc::new(PathData::from_bezpath(&cut)))
        }
        (rim, band) => rim.as_ref().or(band).cloned(),
    };
    tiles.push(Tile { window, bounds, place, off: false, rim });
    Some(())
}

/// A part of a face in a patch.
struct Tile {
    /// The part on the unrolled surface, wound as [`clip_convex`] reads its window.
    window: Vec<Point>,
    bounds: Rect,
    place: Place,
    /// Would a gradient placed as on the patch's own face be off its place on some of the part?
    off: bool,
    /// The outline that the art is cut to on the page, when the window goes past it.
    rim: Option<Arc<PathData>>,
}

impl Tile {
    /// The contours of `piece` cut to the window. `None` past the limits of `work`.
    fn contours(&self, piece: &Unrolled, work: &mut PatchWork) -> Option<Vec<Vec<Point>>> {
        // Each contour's bounds test counts as one point cut.
        work.cut(piece.boxes.len())?;
        let mut out = vec![];
        for (polygon, _) in piece.polygons.iter().zip(&piece.boxes).filter(|(_, bounds)| bounds.overlaps(self.bounds)) {
            work.cut(polygon.len())?;
            let cut = clip_convex(polygon, &self.window);
            if !cut.is_empty() {
                work.draw(cut.len())?;
                out.push(cut);
            }
        }
        Some(out)
    }
}

/// The part of `piece` on `tiles`, on the page, and the rule to fill it under. `None` past the limits
/// of `work` and where a cut to an outline fails.
fn drawn(tiles: &[Tile], piece: &Unrolled, work: &mut PatchWork) -> Option<(PathData, FillRule)> {
    let (mut cuts, mut maps) = (vec![], vec![]);
    let mut trimmed = BezPath::new();
    for tile in tiles {
        let cut = Cuts { contours: tile.contours(piece, work)?, window: &tile.window, own: &tile.window };
        if cut.contours.is_empty() {
            continue;
        }
        let Some(rim) = tile.rim.as_deref() else {
            cuts.push(cut);
            maps.push(&tile.place.map);
            continue;
        };
        let cut = [cut];
        work.sweep(points_in(&cut).saturating_add(anchors(rim)))?;
        trimmed.extend(inside(&joined(&cut, &|_, p| tile.place.map.at(p)), piece.rule, rim)?.iter());
    }
    let plain = joined(&cuts, &|k, p| maps.get(k).map_or(p, |map| map.at(p)));
    if trimmed.elements().is_empty() && !cuts.iter().any(|cut| bridged(&cut.contours, cut.window, piece.rule)) {
        return plain.is_finite().then(|| (PathData::from_bezpath(&plain), piece.rule));
    }
    // The contours cut to an outline all wind one way, and so do the others once they are swept.
    if !plain.elements().is_empty() {
        work.sweep(points_in(&cuts))?;
        trimmed.extend(normalized(&plain, piece.rule)?.iter());
    }
    trimmed.is_finite().then(|| (PathData::from_bezpath(&trimmed), FillRule::NonZero))
}

/// The part of a piece on a face, on the page, and the rule to fill it under.
pub(in super::super) struct Shown {
    pub(in super::super) path: PathData,
    pub(in super::super) rule: FillRule,
    /// For a gradient, the parts to draw over it on faces seen at another scale if their paint
    /// copies fit their separate allowance ([`MAX_PATCH_PAINTS`]).
    pub(in super::super) tints: Vec<Tint>,
}

impl From<(PathData, FillRule)> for Shown {
    fn from((path, rule): (PathData, FillRule)) -> Self {
        Self { path, rule, tints: vec![] }
    }
}

/// The part of a piece with a gradient on one face, and the map that places the gradient there.
pub(in super::super) struct Tint {
    pub(in super::super) path: PathData,
    pub(in super::super) rule: FillRule,
    pub(in super::super) map: Affine,
}

/// A face, or one of its two triangles, and the strips beside it that its opaque art covers. Its parts
/// do not overlap.
pub(in super::super) struct Patch {
    tiles: Vec<Tile>,
    bounds: Rect,
}

impl Patch {
    /// The box of the unrolled surface that holds all of its parts.
    pub(in super::super) fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Could art with the bounds `bounds` on the unrolled surface fall on it?
    pub(in super::super) fn meets(&self, bounds: Rect) -> bool {
        self.tiles.iter().any(|tile| tile.bounds.overlaps(bounds))
    }

    /// The part of `piece` that falls on it. `None` past the limits of `work` and where a cut to an
    /// outline fails.
    fn art(&self, piece: &Unrolled, work: &mut PatchWork) -> Option<Shown> {
        let (path, rule) = drawn(&self.tiles, piece, work)?;
        Some(Shown { path, rule, tints: self.tints(piece, work) })
    }

    /// The parts of `piece`, when it has a gradient, on the faces where the gradient of the patch's own
    /// face would be off its place. None on more than [`MAX_TINTS`] of them, and no more past the limits
    /// of `work`.
    fn tints(&self, piece: &Unrolled, work: &mut PatchWork) -> Vec<Tint> {
        let off: Vec<&Tile> = self.tiles.iter().filter(|tile| tile.off).collect();
        if !matches!(piece.paint, Paint::Gradient(_)) || off.len() > MAX_TINTS {
            return vec![];
        }
        let tint = |tile: &Tile| {
            let (path, rule) = drawn(std::slice::from_ref(tile), piece, work).filter(|(path, _)| !path.is_empty())?;
            Some(Tint { path, rule, map: tile.place.paint })
        };
        off.into_iter().filter_map(tint).collect()
    }
}

/// The part of each of `pieces` on the patch that its number names, in order, and `None` for a piece
/// without a number. `None` for all of them when one does not fit the limits of `work`: the parts of
/// one face reach equally far, so that none shows past the one over it.
pub(in super::super) fn patched<'p>(
    patches: [Option<&Patch>; 2],
    pieces: impl Iterator<Item = (&'p Unrolled, Option<usize>)>,
    work: &mut PatchWork,
) -> Option<Vec<Option<Shown>>> {
    pieces
        .map(|(piece, level)| match level.and_then(|level| patches.get(level).copied().flatten()) {
            Some(patch) => patch.art(piece, work).map(Some),
            None => Some(None),
        })
        .collect()
}

/// Does an edge of `piece` run through `area` of the unrolled surface? No past the limits of `work`.
fn runs_through(piece: &Unrolled, area: Rect, work: &mut PatchWork) -> bool {
    if work.cut(piece.boxes.len()).is_none() {
        return false;
    }
    piece.polygons.iter().zip(&piece.boxes).filter(|(_, bounds)| bounds.overlaps(area)).any(|(polygon, _)| {
        work.cut(polygon.len()).is_some() && polygon.iter().zip(polygon.iter().cycle().skip(1)).any(|(a, b)| passes(*a, *b, area))
    })
}

/// Does the line from `a` to `b` pass through `area`?
fn passes(a: Point, b: Point, area: Rect) -> bool {
    let d = b - a;
    let sides = [(area.x0, area.y0), (area.x1, area.y0), (area.x1, area.y1), (area.x0, area.y1)].map(|c| d.cross(Point::from(c) - a));
    Rect::from_points(a, b).overlaps(area) && !sides.iter().all(|s| *s > 0.0) && !sides.iter().all(|s| *s < 0.0)
}

#[cfg(test)]
#[path = "tests_patch.rs"]
mod tests;
