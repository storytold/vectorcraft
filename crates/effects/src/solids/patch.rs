//! The parts of a surface that the opaque art drawn with one of its faces covers, each through the
//! map of the face it lies on.
//!
//! [`Edges::reach`] moves the map of a face out past its edges, so that its art covers the strip that
//! its seam stroke takes from the faces beside it. A [`Patch`] holds the face and the faces beside it
//! as far as the lap goes, and the art on each of them goes through its own map. Past the outline of
//! those faces it is placed as on the face itself. A patch is used where the face's map would put the art
//! of the strip off its place, because the next face is seen at another scale or is laid out elsewhere on
//! the surface, and around a face that was cut where it passes through another one.

use std::cmp::Reverse;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::kurbo::{Join, PathEl, Shape, Stroke};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Vec2, shapes};
use vectorcraft_doc::color::Paint;
use vectorcraft_three_d::FacetCut;

use super::super::map_art::{Mapper, beyond, box_of, clip_convex};
use super::super::{MAX_SURFACE_CUTS, MAX_SURFACE_POINTS, SURFACE_TOLERANCE, Unrolled, anchors, takes_lap, worked};
use super::{
    Beside, Corner, Cuts, EDGE_TOLERANCE, Edge, Edges, Face, Reach, SURFACE_LAP, UNDER_LAP, WHOLE, beside, bridged, clip_side, convex, corner,
    edge_key, ends_of, inside, joined, normalized, points_in, turn, without,
};
use crate::revolve::{MAX_PAINT_COPIES, paint_bytes};
use crate::solids::{MAX_FACE_CUTS, passes, rects_overlap};

/// The least area of a part of a face that takes art, in square points.
const LEAST_AREA: f64 = 1e-9;

/// The least overlap between tiles to cut away, in square points.
const OVERLAP_AREA: f64 = 1e-4;

/// How far the outline of a piece may run from the line it was cut along, in points.
pub(super) const CUT_TOLERANCE: f64 = 1e-3;

/// How far the ends of an [`Edge`] may lie from the corners it was made from, in points.
pub(super) const CORNER_STEP: f64 = 2e-5;

/// The most parts of faces in one patch, the most faces looked at for it, and the most walls that it
/// goes around.
const MAX_TILES: usize = 128;
const MAX_STEPS: usize = 256;
const MAX_WALLS: usize = MAX_FACE_CUTS;

/// The most parts of faces looked at for the patches that share a [`PatchWork`], the most points that
/// they cut, the most that they draw, and the most steps that their sweeps take.
const MAX_PATCH_STEPS: usize = 500_000;
const MAX_PATCH_CUTS: usize = MAX_SURFACE_CUTS / 4;
const MAX_PATCH_POINTS: usize = MAX_SURFACE_POINTS / 4;
const MAX_PATCH_SWEEPS: usize = MAX_SURFACE_CUTS / 2;

/// The most parts of one patch that take a copy of a gradient of their own ([`Tint`]).
const MAX_TINTS: usize = 16;
/// The allowance in bytes for the tints on all surfaces of one object, on top of [`MAX_PAINT_COPIES`].
pub(in super::super) const MAX_PATCH_PAINTS: usize = MAX_PAINT_COPIES / 16;

/// How far a patch goes, in points on the page.
#[derive(Clone, Copy)]
pub(in super::super) struct Laps<'a> {
    /// Past the face, over its own surface.
    pub(in super::super) own: f64,
    /// Past the face, over another surface.
    between: f64,
    /// Past the diagonal of the face, for a patch of one of its two triangles.
    diagonal: f64,
    /// Half the width of the face's seam stroke.
    seam: f64,
    /// The laps of the face's edges.
    reach: &'a Reach,
}

impl<'a> Laps<'a> {
    /// The most that a face drawn with a seam stroke `seam` wide laps, for a part on its own and for
    /// one under art that is not opaque, as [`Edges::reach`] has them.
    pub(in super::super) fn of(seam: f64, highlighted: bool, [alone, under]: &'a [Reach; 2]) -> [Self; 2] {
        let half = seam / 2.0;
        let most = half + if highlighted { 0.0 } else { SURFACE_LAP };
        let between = if seam > 0.0 { half } else { UNDER_LAP };
        [(most, alone), (most.min(half.max(UNDER_LAP)), under)].map(|(own, reach)| Self {
            own,
            between: between.min(own),
            diagonal: 0.0,
            seam: half,
            reach,
        })
    }

    /// The same laps, with `diagonal` past the diagonal of the face.
    pub(in super::super) fn with_diagonal(self, diagonal: f64) -> Self {
        Self { diagonal, ..self }
    }

    /// The laps away from the edges of a face about as thick as `across`: at most half of that, with a
    /// floor of half the seam, and at most as far as the face reaches past a shared curve.
    fn middle(self, across: f64) -> Self {
        let own = self.own.min((across / 2.0).max(self.seam));
        let own = if self.reach.curves.is_empty() { own } else { own.min(self.reach.curved_most()) };
        self.limited_to(own)
    }

    /// The laps past `edge`, or `middle` past a line that is not an edge of the face.
    fn at(self, edge: Option<Edge>, middle: Self) -> Self {
        edge.and_then(|edge| self.reach.past_edge(edge)).map_or(middle, |own| self.limited_to(own))
    }

    /// The laps past a side past which the face reaches as far as `own` over its own surface.
    fn limited_to(self, own: f64) -> Self {
        Self { own, between: self.between.min(own), diagonal: self.diagonal.min(own), ..self }
    }
}

/// How the art on a part of a face is placed on the page.
#[derive(Clone)]
pub(in super::super) struct Place {
    /// The map that places the shape on the page.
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
    /// The maps that place the shape and its gradients.
    pub(in super::super) place: Place,
}

/// What patches have taken, against limits of their own: the patches of one surface with graphics, or
/// those of all surfaces with mapped art of an object with a Classic effect.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct PatchWork {
    steps: usize,
    cuts: usize,
    points: usize,
    sweeps: usize,
    /// The bytes of the tints on all surfaces of the object ([`MAX_PATCH_PAINTS`]).
    paints: usize,
}

impl PatchWork {
    /// None taken yet but `paints`, the bytes of the tints on the object's other surfaces.
    pub(in super::super) fn with_paints(paints: usize) -> Self {
        Self { paints, ..Self::default() }
    }

    /// The bytes of the object's tints so far.
    pub(in super::super) fn paints(&self) -> usize {
        self.paints
    }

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

    /// Count a tint's copy of `paint` if it fits [`MAX_PATCH_PAINTS`]. Return `false` without counting
    /// it otherwise.
    fn copy(&mut self, paint: &Paint) -> bool {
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

    /// The same end for a patch on the side of it where `page` lies, or most of it.
    fn beside(self, page: &[Point]) -> Self {
        let room: f64 = page.iter().map(|p| self.room(*p)).sum();
        if room < 0.0 { self.flipped() } else { self }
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
    /// The wall of `cut`. `None` when it covers no part of the line.
    fn new(cut: &FacetCut) -> Option<Self> {
        Limit::along(cut.wall)?;
        let [from, to] = cut.line;
        let [first, second] = cut.ends;
        // The wall lies between each of its ends and the other end of the line.
        let past = |end: [Point; 2], wall: Point| Limit::along(end).map(|end| end.beside(&[wall]).flipped());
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

/// The sides of the polygon `page` that have a length.
fn sides(page: &[Point]) -> impl Iterator<Item = [Point; 2]> + '_ {
    page.iter().zip(page.iter().cycle().skip(1)).map(|(a, b)| [*a, *b]).filter(|[a, b]| a.distance(*b) > EDGE_TOLERANCE)
}

/// The lines that end a patch around the convex `page`, wound with its inside on the positive side of
/// each edge: as far past each of its [`sides`] as `laps` say, and as far past each corner as past the
/// side there that it goes farther past.
fn around(page: &[Point], laps: impl Iterator<Item = f64>) -> Vec<Limit> {
    let sides: Vec<Limit> = sides(page)
        .zip(laps)
        .map(|([a, b], by)| {
            let along = (b - a) / a.distance(b);
            Limit { at: b, out: Vec2::new(along.y, -along.x), by }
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

/// Does `polygon` have an area?
fn has_area(polygon: &[Point]) -> bool {
    turn(polygon).abs() > 2.0 * LEAST_AREA
}

/// The parts of the convex `polygon` outside the convex `other`, which is wound with its inside on the
/// positive side of each edge: all of it where the two do not meet. No part lies over another.
fn outside(polygon: Vec<Point>, other: &[Point]) -> Vec<Vec<Point>> {
    let (mut rest, mut parts) = (polygon.clone(), vec![]);
    for (&a, &b) in other.iter().zip(other.iter().cycle().skip(1)) {
        parts.push(clip_side(&rest, |p| (b - a).cross(a - p)));
        rest = clip_side(&rest, |p| (b - a).cross(p - a));
    }
    if !has_area(&rest) {
        return vec![polygon];
    }
    parts.retain(|part| has_area(part));
    parts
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

    /// The area and placement of the region on the page.
    fn area(&self) -> Area<'_> {
        Area { page: &self.page, rim: self.rim.as_ref(), place: &self.place }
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
    /// About how thick it is on the page ([`Beside::across`]).
    pub(super) across: f64,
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
    /// Is this a piece of a face with cuts?
    cut: bool,
}

impl Mapped {
    /// A face of `surface` with the edges `boundary`, about as thick as `across`, without maps.
    pub(super) fn new(surface: usize, boundary: Range<usize>, across: f64) -> Self {
        Self { surface, boundary, across, page: vec![], diagonal: None, regions: vec![], walls: vec![], joins: vec![], cut: false }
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
        if self.diagonal.is_some()
            && let [region] = self.regions.as_mut_slice()
        {
            self.diagonal = None;
            region.page.clone_from(&self.page);
        }
    }

    /// The region of the face that `part` maps. `None` for one without an area on the page.
    fn region(&self, Part { number, uv, place }: Part, rim: Option<&Arc<PathData>>) -> Option<Region> {
        let corners: Vec<Point> = uv.iter().map(|p| place.map.at(*p)).collect();
        if !has_area(&corners) {
            return None;
        }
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
    /// Does all art on the area take a [`Patch`]? It does where the face or one beside it is a piece of
    /// a face that was cut, and where one beside it is laid out elsewhere on the surface.
    all: bool,
}

impl Strips {
    /// Does `piece` take a [`Patch`]? Opaque art on the area does where all of it does, when it has a
    /// [`placed_gradient`], and when one of its edges runs through the area. Past the limits of `work` no
    /// piece does.
    pub(in super::super) fn take(&self, piece: &Unrolled, work: &mut PatchWork) -> bool {
        takes_lap(piece)
            && piece.bounds.overlaps(self.area)
            && !work.spent()
            && (self.all || placed_gradient(&piece.paint) || runs_through(piece, self.area, work))
    }
}

/// Is `paint` a gradient that lies at a place of its own? One without a place is fitted to each part
/// that it fills.
fn placed_gradient(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(gradient) if gradient.is_positioned())
}

/// A face beside another one.
struct Crossing {
    face: usize,
    /// The edge or the cut between them, and the part of it that they share.
    edge: Edge,
    line: [Point; 2],
}

/// What [`Edges::walk`] met.
#[derive(Default)]
struct Walk {
    faces: Vec<usize>,
    /// The walls that the faces were cut at.
    walls: Vec<Wall>,
    /// Does an edge that no other face lies across run as near as the patch goes?
    open: bool,
}

impl Walk {
    /// The limits of the parts of the convex `page` within `limits` that are behind none of the walls.
    /// No part lies over another. `None` past the limits of `work`.
    fn before_walls(&self, page: &[Point], limits: &[Limit], work: &mut PatchWork) -> Option<Vec<Vec<Limit>>> {
        let mut parts = vec![limits.to_vec()];
        for wall in &self.walls {
            work.look(parts.len())?;
            parts = parts.into_iter().flat_map(|limits| wall.parts(page, limits)).collect();
        }
        Some(parts)
    }
}

/// The part of the edge between `own` and `next` that they share, from its first point to its last.
fn shared(edge: Edge, own: &Beside, next: &Beside) -> [Point; 2] {
    let both = own.spans.iter().flat_map(|a| next.spans.iter().map(move |b| [a[0].max(b[0]), a[1].min(b[1])]));
    let [start, end] = both.filter(|[start, end]| start < end).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]).unwrap_or(WHOLE);
    let [a, b] = ends_of(edge);
    [a.lerp(b, start), a.lerp(b, end)]
}

impl Edges {
    /// Add a face and its cuts, with maps only when the cuts fit [`MAX_WALLS`].
    /// Return the face's index for [`Self::patches`].
    pub(in super::super) fn add_mapped(&mut self, face: Face<'_>, parts: Vec<Part>, cuts: &[FacetCut]) -> usize {
        let id = self.faces.len();
        self.add(face);
        let past = cuts.iter().flat_map(|cut| [[cut.line[0], cut.wall[0]], [cut.wall[1], cut.line[1]]]);
        let joins = past.filter_map(|join| self.add_join(face, id, join)).collect();
        if let Some(added) = self.faces.get_mut(id) {
            added.cut = !cuts.is_empty();
            added.walls = cuts.iter().filter_map(Wall::new).collect();
            added.joins = joins;
            if cuts.len() <= MAX_WALLS {
                added.map(face, parts);
            }
        }
        id
    }

    /// The strips as far as `laps` go beside face `id`, and past the line between its two parts. `None`
    /// where moving the edges out puts the art within [`SURFACE_TOLERANCE`] of its place, unless the
    /// face or a face beside it was cut, or a face beside it is laid out elsewhere: past a cut of the
    /// unrolled surface, or past a face seen edge-on, which is not drawn.
    pub(in super::super) fn strips(&self, id: usize, laps: Laps<'_>) -> Option<Strips> {
        let face = self.faces.get(id).filter(|face| laps.own > 0.0 && !face.regions.is_empty())?;
        let middle = laps.middle(face.across);
        let (mut cut, mut elsewhere) = (face.cut, None);
        // The second part of the face goes over the first one.
        let mut drifts = match (face.regions.as_slice(), face.diagonal) {
            ([first, second], Some((a, b))) => second.drifts(first, [a, b], middle.diagonal),
            _ => false,
        };
        let mut scale = face.regions.iter().map(|r| r.scale).fold(f64::INFINITY, f64::min);
        let mut most = sides(&face.page).map(|[a, b]| laps.at(edge_key(a, b), middle).own).fold(middle.diagonal, f64::max);
        let mut extra = 0.0f64;
        for &edge in self.boundary.get(face.boundary.clone())? {
            let Some((side, beyond)) = self.across(edge, id) else { continue };
            let lap = laps.at(Some(edge), middle).own;
            most = most.max(lap);
            let own: Vec<(&Region, [Point; 2])> = face.regions.iter().filter_map(|r| Some((r, r.ends(edge)?))).collect();
            for next in beyond {
                let Some(other) = self.faces.get(next.face) else { continue };
                cut |= other.cut;
                // Over another surface the art of the face goes on.
                if other.surface != face.surface {
                    continue;
                }
                if side.uv != next.uv {
                    elsewhere = other.regions.iter().map(|r| r.uv).chain(elsewhere).reduce(|a, b| a.union(b));
                    scale = other.regions.iter().map(|r| r.scale).fold(scale, f64::min);
                    continue;
                }
                let others: Vec<&Region> = other.regions.iter().filter(|r| r.ends(edge).is_some()).collect();
                if own.is_empty() || others.is_empty() {
                    // One of the two is seen edge-on there, and art may end anywhere on it.
                    (scale, drifts) = (0.0, true);
                }
                for &(region, line) in &own {
                    let past = side.curve.as_ref().map_or(0.0, |curve| curve_reach(curve, line[0], region.outward(line)));
                    extra = extra.max(past);
                    for beside in &others {
                        scale = scale.min(beside.scale);
                        drifts |= region.drifts(beside, line, lap + past);
                    }
                }
            }
        }
        if !cut && !drifts && elsewhere.is_none() {
            return None;
        }
        // The strips on the unrolled surface, with room for faces farther out that are narrower still.
        let reach = (4.0 * most + extra) / scale;
        let uv = face.regions.iter().map(|r| r.uv).chain(elsewhere).reduce(|a, b| a.union(b))?;
        Some(Strips { area: uv.inflate(reach, reach), all: cut || elsewhere.is_some() })
    }

    /// The patches of part `part` of face `id`, or of all of it, for each of `laps`: those of opaque art
    /// on its own, and of opaque art under art that is not, or `None` for one that no art takes. `None`
    /// when a face that a patch meets has no maps, a map does not reach as far, or a patch takes more
    /// than [`MAX_TILES`] parts, and past the limits of `work`.
    pub(in super::super) fn patches(
        &self,
        id: usize,
        part: Option<usize>,
        laps: [Option<Laps<'_>>; 2],
        work: &mut PatchWork,
    ) -> Option<[Option<Patch>; 2]> {
        let mut patch = |laps: Option<Laps<'_>>| laps.map_or(Some(None), |laps| self.patch(id, part, laps, work).map(Some));
        let [alone, under] = laps;
        Some([patch(alone)?, patch(under)?])
    }

    /// One of the [`Self::patches`].
    fn patch(&self, id: usize, part: Option<usize>, laps: Laps<'_>, work: &mut PatchWork) -> Option<Patch> {
        let face = self.faces.get(id)?;
        let (own, rest): (Vec<&Region>, Vec<&Region>) = face.regions.iter().partition(|r| part.is_none_or(|part| r.number == part));
        let first = own.first()?;
        let page = if rest.is_empty() { &face.page } else { &first.page };
        // A patch of one part goes as far past the edges of the face as one of all of it, on the part's
        // side of the line between the two.
        let split = face.diagonal.and_then(|(a, b)| Limit::along([a, b]));
        let middle = laps.middle(face.across);
        let sides: Vec<Laps<'_>> = sides(&face.page).map(|[a, b]| laps.at(edge_key(a, b), middle)).collect();
        let limits = |lap: fn(&Laps<'_>) -> f64| -> Vec<Limit> {
            let split = split.filter(|_| !rest.is_empty()).map(|line| Limit { by: middle.diagonal.min(lap(&middle)), ..line.beside(page) });
            around(&face.page, sides.iter().map(lap)).into_iter().chain(split).collect()
        };
        let (near, between) = (limits(|laps| laps.own), limits(|laps| laps.between));
        let rim = first.rim.as_deref().filter(|_| self.has_curved_neighbor(id, face));
        let band = |lap, work: &mut PatchWork| match rim.filter(|_| lap > 0.0) {
            Some(outline) => outline_band(outline, lap, work).map(Some),
            None => Some(None),
        };
        let [near_band, between_band] = if middle.own == middle.between {
            let band = band(middle.own, work)?;
            [band.clone(), band]
        } else {
            [band(middle.own, work)?, band(middle.between, work)?]
        };
        let (mut areas, paint) = (vec![], first.place.paint);
        for (regions, limits, own) in [(own.as_slice(), [].as_slice(), true), (rest.as_slice(), near.as_slice(), false)] {
            for region in regions {
                collect_area(&mut areas, region.area(), TileReach { limits, band: None }, (id, own), None)?;
            }
        }
        let reaches = [(&near, &near_band), (&between, &between_band)].map(|(limits, band)| TileReach { limits, band: band.as_ref() });
        let walk = self.walk((id, page), reaches, &mut areas, work)?;
        let mut tiles = self.lay_areas(&areas, id, paint, work)?;
        for strip in self.past_outline(laps.reach.page.as_deref().unwrap_or_default(), &near, &walk, work)? {
            for region in &own {
                // On each side of the line between the two parts, the art is placed as on the part there.
                let side = split.filter(|_| own.len() > 1).map(|line| line.beside(&region.page));
                let reach = TileReach { limits: side.as_slice(), band: near_band.as_ref() };
                let area = Area { page: &strip, rim: None, place: &region.place };
                if let Some(part) = area.clipped(reach, (id, false), None) {
                    part.lay(&mut tiles, &part.page, part.outline(work)?, paint)?;
                }
            }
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

    /// Add what `near` leaves of the faces around face `id`, or around the part `page` of it, to `areas`:
    /// from one to the next across the edges they share within it, and nothing behind the walls that
    /// they were cut at. What `between` leaves of other surfaces comes last, with the art placed as on
    /// the face that the patch comes from there. `None` when one of the faces has no maps, and past the
    /// limits of `work` and of one patch.
    fn walk<'a>(
        &'a self,
        (id, page): (usize, &[Point]),
        [near, between]: [TileReach<'a>; 2],
        areas: &mut Vec<Covered<'a>>,
        work: &mut PatchWork,
    ) -> Option<Walk> {
        let surface = self.faces.get(id)?.surface;
        // The pieces on both sides of a cut have its wall, so the same one may come more than once.
        let (mut walk, mut known): (Walk, HashSet<Option<Edge>>) = Default::default();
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
            walk.faces.push(at);
            for wall in face.walls.iter().filter_map(|wall| wall.beside(page)).filter(|wall| crosses(wall.part, near.limits)) {
                if known.insert(edge_key(wall.part[0], wall.part[1])) {
                    walk.walls.push(wall);
                }
            }
            if walk.walls.len() > MAX_WALLS {
                return None;
            }
            walk.open = walk.open || self.borders(at, face).any(|line| crosses(line, near.limits));
            let around = if place.is_some() { between } else { near };
            let mut parts = vec![around.limits.to_vec()];
            if at != id {
                parts = cover((at, face), walk.before_walls(&face.page, around.limits, work)?, around, place.as_ref(), areas)?;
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
        Some(walk)
    }

    /// The tiles of a patch of face `id` on `areas`. Where two of them cover the same part of the page, the
    /// one on the face itself is kept, then one on its own surface, and of two faces of one kind the one
    /// drawn last. `None` past the limits of `work` and of one patch, and where a map does not reach.
    fn lay_areas(&self, areas: &[Covered<'_>], id: usize, paint: Affine, work: &mut PatchWork) -> Option<Vec<Tile>> {
        let surface = self.faces.get(id)?.surface;
        let mut order: Vec<_> = areas.iter().enumerate().collect();
        order.sort_by_key(|(_, area)| {
            let other = self.faces.get(area.face).is_some_and(|face| face.surface != surface);
            (area.face != id, other, Reverse(area.face))
        });
        let (mut tiles, mut positions, mut ahead) = (vec![], vec![], vec![]);
        for (index, area) in order {
            let rim = area.outline(work)?;
            let pages = if rim.is_some() { vec![area.page.clone()] } else { area.visible(&ahead, work)? };
            for page in pages {
                let mut laid = Laid { bounds: box_of(&page)?, page, rim: rim.clone(), shape: None };
                let cut = laid.outline_past(&mut ahead, work)?;
                area.lay(&mut tiles, &laid.page, cut, paint)?;
                ahead.push(laid);
            }
            positions.resize(tiles.len(), index);
        }
        // The tiles come in the order of the areas.
        let mut placed: Vec<_> = positions.into_iter().zip(tiles).collect();
        placed.sort_by_key(|(index, _)| *index);
        Some(placed.into_iter().map(|(_, tile)| tile).collect())
    }

    /// The edges of `face`, the one with index `id`, that no other face lies across.
    fn borders<'e>(&'e self, id: usize, face: &'e Mapped) -> impl Iterator<Item = [Point; 2]> + 'e {
        let edges = self.boundary.get(face.boundary.clone()).into_iter().flatten();
        edges.filter(move |edge| self.across(**edge, id).is_some_and(|(_, mut beyond)| beyond.next().is_none())).map(|edge| ends_of(*edge))
    }

    /// The parts of `grown`, a face with its edges moved out, past the outline of the faces of `walk`, as
    /// far as `near` leaves them. No part lies over another. The seam strokes of triangles at the outline
    /// of a solid lie there, and a lap over a triangle does not end at the outline ([`Self::room`]).
    /// `None` past the limits of `work`.
    fn past_outline(&self, grown: &[Point], near: &[Limit], walk: &Walk, work: &mut PatchWork) -> Option<Vec<Vec<Point>>> {
        if !walk.open {
            return Some(vec![]);
        }
        let mut grown = grown.to_vec();
        if turn(&grown) < 0.0 {
            grown.reverse();
        }
        let ways = walk.before_walls(&grown, near, work)?;
        let mut parts: Vec<Vec<Point>> = ways.iter().map(|limits| within(&grown, limits)).filter(|part| has_area(part)).collect();
        for face in walk.faces.iter().filter_map(|at| self.faces.get(*at)) {
            work.look(parts.len())?;
            parts = parts.into_iter().flat_map(|part| outside(part, &face.page)).collect();
            if parts.len() > MAX_TILES {
                return None;
            }
        }
        Some(parts)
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

/// Add each of `parts` of `face`, the one with index `id`, to `areas`, as far as the band of `reach`, with
/// the art placed as `place` says or as on the face. Return the parts that hold some art, or `None` when
/// the face has no maps and past [`MAX_TILES`].
fn cover<'a>(
    (id, face): (usize, &'a Mapped),
    parts: Vec<Vec<Limit>>,
    reach: TileReach<'a>,
    place: Option<&Place>,
    areas: &mut Vec<Covered<'a>>,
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
    for limits in &parts {
        for region in &face.regions {
            collect_area(areas, region.area(), TileReach { limits, ..reach }, (id, false), place)?;
        }
    }
    Some(parts)
}

/// What a tile is cut from: the convex polygon that holds it on the page, the outline that the art is
/// cut to there, and how the art is placed.
#[derive(Clone, Copy)]
struct Area<'a> {
    page: &'a [Point],
    rim: Option<&'a Arc<PathData>>,
    place: &'a Place,
}

impl<'a> Area<'a> {
    /// The part inside the straight limits of the patch.
    fn clipped(self, reach: TileReach<'_>, (face, own): (usize, bool), place: Option<&Place>) -> Option<Covered<'a>> {
        let page = within(self.page, reach.limits);
        if page.len() < 3 || turn(&page) <= 2.0 * LEAST_AREA {
            return None;
        }
        Some(Covered {
            face,
            own,
            bounds: box_of(&page)?,
            page,
            rim: self.rim,
            band: reach.band.cloned(),
            place: place.unwrap_or(self.place).clone(),
            limits: reach.limits.to_vec(),
        })
    }
}

/// What a patch covers of one area: the part of it within the limits, convex on the page.
struct Covered<'a> {
    /// The index of the face that it is on.
    face: usize,
    /// As in [`Tile::own`].
    own: bool,
    page: Vec<Point>,
    bounds: Rect,
    /// The outline of the face and the band around that of the patch's face, where the art is cut to them.
    rim: Option<&'a Arc<PathData>>,
    band: Option<Arc<PathData>>,
    place: Place,
    limits: Vec<Limit>,
}

/// Add what `reach` leaves of `area`, on the face with the index and [`Tile::own`] in `face`, to `areas`,
/// with the art placed as in `place` or as on the face. `None` past [`MAX_TILES`].
fn collect_area<'a>(areas: &mut Vec<Covered<'a>>, area: Area<'a>, reach: TileReach<'_>, face: (usize, bool), place: Option<&Place>) -> Option<()> {
    if let Some(part) = area.clipped(reach, face, place) {
        if areas.len() >= MAX_TILES {
            return None;
        }
        areas.push(part);
    }
    Some(())
}

/// What a tile covers on the page, alone or together with the tiles that come before it in
/// [`Edges::lay_areas`].
struct Laid {
    /// The convex polygon that holds it, and the box of that.
    page: Vec<Point>,
    bounds: Rect,
    /// The outline that it ends at within the polygon. One without an outline covers all of that.
    rim: Option<Arc<PathData>>,
    /// The area that it covers, to fill under Non-zero, once [`Self::shape`] has worked it out.
    shape: Option<PathData>,
}

impl Laid {
    /// The area that it covers. `None` past the limits of `work` and where the cut to its outline fails.
    fn shape(&mut self, work: &mut PatchWork) -> Option<&PathData> {
        if self.shape.is_none() {
            let sides = self.page.iter().enumerate().map(|(k, p)| if k == 0 { PathEl::MoveTo(*p) } else { PathEl::LineTo(*p) });
            let mut shape: BezPath = sides.chain([PathEl::ClosePath]).collect();
            if let Some(rim) = self.rim.as_deref() {
                work.sweep(self.page.len().saturating_add(anchors(rim)))?;
                shape = inside(&shape, FillRule::NonZero, rim)?;
            }
            self.shape = Some(PathData::from_bezpath(&shape));
        }
        self.shape.as_ref()
    }

    /// The outline that the art on it is cut to: its own, or that of what is left of it where it lies over
    /// the ones `ahead` by more than [`OVERLAP_AREA`]. Two without outlines do not overlap
    /// ([`Covered::visible`]). `None` past the limits of `work` and where a cut fails.
    fn outline_past(&mut self, ahead: &mut [Laid], work: &mut PatchWork) -> Option<Option<Arc<PathData>>> {
        let mut left: Option<BezPath> = None;
        for other in ahead {
            let curved = self.rim.is_some() || other.rim.is_some();
            if !curved || !rects_overlap(self.bounds, other.bounds) || turn(&clip_convex(&self.page, &other.page)) <= 2.0 * OVERLAP_AREA {
                continue;
            }
            let from = match left.take() {
                Some(left) => left,
                None => self.shape(work)?.to_bezpath(),
            };
            let cover = other.shape(work)?;
            work.sweep(from.elements().len().saturating_add(anchors(cover)))?;
            let rest = without(&from, cover)?;
            let gone = rest.elements().is_empty();
            left = Some(rest);
            if gone {
                break;
            }
        }
        let Some(left) = left else { return Some(self.rim.clone()) };
        let over = self.shape(work)?.to_bezpath().area().abs() - left.area().abs();
        Some(if over > OVERLAP_AREA { Some(Arc::new(PathData::from_bezpath(&left))) } else { self.rim.clone() })
    }
}

impl Covered<'_> {
    /// The outline that the art on it is cut to, within the polygon. `None` past the limits of `work` and
    /// where the cut of the one to the other fails.
    fn outline(&self, work: &mut PatchWork) -> Option<Option<Arc<PathData>>> {
        let (Some(rim), Some(band)) = (self.rim, self.band.as_ref()) else {
            return Some(self.rim.or(self.band.as_ref()).cloned());
        };
        work.sweep(anchors(rim).saturating_add(anchors(band)))?;
        let cut = inside(&rim.to_bezpath(), FillRule::NonZero, band)?;
        Some(Some(Arc::new(PathData::from_bezpath(&cut))))
    }

    /// The parts of it that lie over none of the polygons `ahead` without an outline by more than
    /// [`OVERLAP_AREA`]. `None` past the limits of `work` and for more than [`MAX_TILES`] parts.
    fn visible(&self, ahead: &[Laid], work: &mut PatchWork) -> Option<Vec<Vec<Point>>> {
        let mut parts = vec![self.page.clone()];
        for Laid { page: other, bounds, .. } in ahead.iter().filter(|laid| laid.rim.is_none() && rects_overlap(laid.bounds, self.bounds)) {
            let mut next = vec![];
            for part in parts {
                if rects_overlap(box_of(&part)?, *bounds) && turn(&clip_convex(&part, other)) > 2.0 * OVERLAP_AREA {
                    work.look(1)?;
                    next.extend(outside(part, other));
                } else {
                    next.push(part);
                }
            }
            if next.len() > MAX_TILES {
                return None;
            }
            parts = next;
        }
        Some(parts)
    }

    /// Add a tile on the part `page` of it, cut to the outline `rim` there, to `tiles`, in a patch whose own
    /// face places gradients by `paint`. `None` for more than [`MAX_TILES`] and where the map does not
    /// reach.
    fn lay(&self, tiles: &mut Vec<Tile>, page: &[Point], rim: Option<Arc<PathData>>, paint: Affine) -> Option<()> {
        if rim.as_ref().is_some_and(|rim| rim.is_empty()) {
            return Some(());
        }
        if tiles.len() >= MAX_TILES {
            return None;
        }
        let place = &self.place;
        let unrolled = |page: &[Point]| {
            let mut window = page.iter().map(|p| place.map.back(*p).filter(|q| place.map.holds(*q))).collect::<Option<Vec<Point>>>()?;
            if turn(&window) < 0.0 {
                window.reverse();
            }
            Some(window)
        };
        let window = unrolled(page)?;
        let bounds = box_of(&window)?;
        let under = if window.iter().any(|q| apart(paint * *q, place.paint * *q)) {
            let half: Vec<Limit> = self.limits.iter().map(|limit| Limit { by: limit.by / 2.0, ..*limit }).collect();
            Some(unrolled(&within(page, &half))?)
        } else {
            None
        };
        tiles.push(Tile { own: self.own, window, bounds, place: place.clone(), under, rim });
        Some(())
    }
}

/// A part of a face in a patch.
struct Tile {
    /// Is it on the part of a face that the patch is for, and not on a strip beside it?
    own: bool,
    /// The part on the unrolled surface, wound as [`clip_convex`] reads its window.
    window: Vec<Point>,
    bounds: Rect,
    place: Place,
    /// Where a gradient placed as on the patch's own face would be off its place on some of the part,
    /// the window of the half of the strip beside that face. The gradient goes that far under the
    /// [`Tint`] of the part, and none of it shows at the end of the strip.
    under: Option<Vec<Point>>,
    /// The outline that the art is cut to on the page, when the window goes past it.
    rim: Option<Arc<PathData>>,
}

impl Tile {
    /// The contours of `piece` cut to `window`, the tile's own or the one under its tint. `None` past
    /// the limits of `work`.
    fn contours(&self, piece: &Unrolled, window: &[Point], work: &mut PatchWork) -> Option<Vec<Vec<Point>>> {
        if window.len() < 3 {
            return Some(vec![]);
        }
        // Each contour's bounds test counts as one point cut.
        work.cut(piece.boxes.len())?;
        let mut out = vec![];
        for (polygon, _) in piece.polygons.iter().zip(&piece.boxes).filter(|(_, bounds)| bounds.overlaps(self.bounds)) {
            work.cut(polygon.len())?;
            let cut = clip_convex(polygon, window);
            if !cut.is_empty() {
                work.draw(cut.len())?;
                out.push(cut);
            }
        }
        Some(out)
    }
}

/// The part of `piece` within the windows of `tiles`, without tints. `None` past the limits of `work`
/// and where a cut to an outline fails.
fn drawn<'t>(tiles: impl IntoIterator<Item = (&'t Tile, &'t [Point])>, piece: &Unrolled, work: &mut PatchWork) -> Option<Shown> {
    let (mut cuts, mut maps, mut own_tiles) = (vec![], vec![], vec![]);
    let (mut trimmed, mut own, mut plain_own) = (BezPath::new(), 0, 0);
    for (tile, window) in tiles {
        let cut = Cuts { contours: tile.contours(piece, window, work)?, window, own: window };
        if cut.contours.is_empty() {
            continue;
        }
        let points = points_in(std::slice::from_ref(&cut));
        if tile.own {
            own += points;
        }
        if let Some(rim) = tile.rim.as_deref() {
            let cut = [cut];
            work.sweep(points.saturating_add(anchors(rim)))?;
            let path = inside(&joined(&cut, &|_, p| tile.place.map.at(p)), piece.rule, rim)?;
            let added = anchors(&PathData::from_bezpath(&path)).saturating_sub(points);
            work.draw(added)?;
            own += if tile.own { added } else { 0 };
            trimmed.extend(path);
        } else {
            if tile.own {
                plain_own += points;
                own_tiles.push((tile, window));
            }
            cuts.push(cut);
            maps.push(&tile.place.map);
        }
    }
    let plain = joined(&cuts, &|k, p| maps.get(k).map_or(p, |map| map.at(p)));
    let (path, rule) = if trimmed.elements().is_empty() && !cuts.iter().any(|cut| bridged(&cut.contours, cut.window, piece.rule)) {
        (plain, piece.rule)
    } else {
        if !plain.elements().is_empty() {
            let points = points_in(&cuts);
            work.sweep(points)?;
            let swept = normalized(&plain, piece.rule)?;
            let swept_path = PathData::from_bezpath(&swept);
            work.draw(anchors(&swept_path).saturating_sub(points))?;
            own += swept_own(&swept_path, &own_tiles).saturating_sub(plain_own);
            trimmed.extend(swept);
        }
        (trimmed, FillRule::NonZero)
    };
    path.is_finite().then(|| Shown { own, ..Shown::from((PathData::from_bezpath(&path), rule)) })
}

/// How many anchors of the swept `path` lie in the windows of `tiles`.
fn swept_own(path: &PathData, tiles: &[(&Tile, &[Point])]) -> usize {
    path.subpaths
        .iter()
        .flat_map(|sp| &sp.anchors)
        .filter(|a| tiles.iter().any(|(tile, window)| tile.place.map.back(a.p).is_some_and(|q| beyond(window, q, &|_, _| true) <= EDGE_TOLERANCE)))
        .count()
}

/// The part of a piece on a face, on the page, and the rule to fill it under.
pub(in super::super) struct Shown {
    /// The shape on the page, before tints are drawn over it.
    pub(in super::super) path: PathData,
    /// The fill rule of the shape.
    pub(in super::super) rule: FillRule,
    /// For a gradient, the parts to draw over it on faces seen at another scale.
    pub(in super::super) tints: Vec<Tint>,
    /// For a part on a [`Patch`], how many points the cut at the face itself made. They count against
    /// the limits of the surface like those of a part without a patch.
    pub(in super::super) own: usize,
}

impl Shown {
    /// Does nothing of the piece show?
    pub(in super::super) fn is_empty(&self) -> bool {
        self.path.is_empty() && self.tints.is_empty()
    }

    /// The parts to draw, the one that is drawn first at the front, each with the map that places a
    /// gradient on it: `map` for that of the piece itself.
    pub(in super::super) fn parts(self, map: Affine) -> impl Iterator<Item = (PathData, FillRule, Affine)> {
        let own = (!self.path.is_empty()).then_some((self.path, self.rule, map));
        own.into_iter().chain(self.tints.into_iter().map(|tint| (tint.path, tint.rule, tint.map)))
    }
}

impl From<(PathData, FillRule)> for Shown {
    fn from((path, rule): (PathData, FillRule)) -> Self {
        Self { path, rule, tints: vec![], own: 0 }
    }
}

/// The part of a piece with a gradient on one face, and the map that places the gradient there.
pub(in super::super) struct Tint {
    /// The shape of the tint on the page.
    pub(in super::super) path: PathData,
    /// The fill rule of the tint.
    pub(in super::super) rule: FillRule,
    /// The map that places the tint's gradient.
    pub(in super::super) map: Affine,
}

/// A face, or one of its two triangles, and the strips beside it that its opaque art covers.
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
        let tints = self.tints(piece, work);
        let windows = self.tiles.iter().enumerate().map(|(k, tile)| {
            let under = tile.under.as_deref().filter(|_| tints.get(k).is_some_and(Option::is_some));
            (tile, under.unwrap_or(&tile.window))
        });
        let shown = drawn(windows, piece, work)?;
        Some(Shown { tints: tints.into_iter().flatten().collect(), ..shown })
    }

    /// For each tile, the part of `piece` on it where the [`placed_gradient`] of the piece would be off
    /// its place as on the patch's own face. Empty for another paint and for more than [`MAX_TINTS`] of
    /// those tiles, and without the parts that do not fit the limits of `work`.
    fn tints(&self, piece: &Unrolled, work: &mut PatchWork) -> Vec<Option<Tint>> {
        if !placed_gradient(&piece.paint) || self.tiles.iter().filter(|tile| tile.under.is_some()).count() > MAX_TINTS {
            return vec![];
        }
        let tint = |tile: &Tile| {
            tile.under.as_ref()?;
            let Shown { path, rule, .. } = drawn([(tile, tile.window.as_slice())], piece, work).filter(|shown| !shown.is_empty())?;
            work.copy(&piece.paint).then_some(Tint { path, rule, map: tile.place.paint })
        };
        self.tiles.iter().map(tint).collect()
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
    let paints = work.paints;
    let shown: Option<Vec<_>> = pieces
        .map(|(piece, level)| match level.and_then(|level| patches.get(level).copied().flatten()) {
            Some(patch) => patch.art(piece, work).map(Some),
            None => Some(None),
        })
        .collect();
    if shown.is_none() {
        work.paints = paints;
    }
    shown
}

/// Does an edge of `piece` run through `area` of the unrolled surface? Past the limits of `work` the
/// answer is no.
fn runs_through(piece: &Unrolled, area: Rect, work: &mut PatchWork) -> bool {
    if work.cut(piece.boxes.len()).is_none() {
        return false;
    }
    piece.polygons.iter().zip(&piece.boxes).filter(|(_, bounds)| bounds.overlaps(area)).any(|(polygon, _)| {
        work.cut(polygon.len()).is_some() && polygon.iter().zip(polygon.iter().cycle().skip(1)).any(|(a, b)| passes(*a, *b, area))
    })
}

#[cfg(test)]
#[path = "tests_patch.rs"]
mod tests;
