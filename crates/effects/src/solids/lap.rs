//! How far the art mapped onto one face of a surface reaches over the faces beside it.
//!
//! A surface draws its faces one after the other, each with the art that falls on it. A face's seam
//! stroke covers a strip of the faces beside it, and the art on that strip when its face was drawn
//! before. The art on a face is cut past each edge it shares with another on the page, so that the
//! later one's covers the strip again, whichever of the two that is. Only an edge between two faces
//! is moved, so the art still ends where the surfaces do. Beside a face seen at another scale, and
//! beside a cut, the strip takes its art through the maps of the faces it lies on ([`Patch`]).

use std::collections::HashMap;

use craft_geom::kurbo::{Cap, Circle, Join, Line, ParamCurve, ParamCurveNearest, PathEl, Shape, Stroke, flatten};
use craft_geom::{BezPath, CubicBez, FillRule, PathData, Point, Vec2};
use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean};

use super::{MAX_SURFACE_CUTS, SURFACE_TOLERANCE};

#[path = "patch.rs"]
mod patch;

#[cfg(test)]
pub(super) use patch::MAX_PATCH_PAINTS;
use patch::{CORNER_STEP, CUT_TOLERANCE, Mapped};
pub(super) use patch::{Laps, Part, Patch, PatchWork, Place, Shown, Strips, patched};

/// How far past the strip that a face's seam covers its art reaches, in points: about half a pixel
/// at 100%, where the antialiased edges of the two would otherwise show the face between them.
pub(super) const SURFACE_LAP: f64 = 0.5;

/// [`SURFACE_LAP`] for an opaque part under art that is not opaque. The art over it ends at the
/// edge of the face, so the part covers that art on the face beside it for as far as it reaches.
pub(super) const UNDER_LAP: f64 = 0.15;

/// The most a partial shared span laps, in points. Its strip is a rectangle, which may pass a face
/// beside it that draws in there by up to this much.
const MAX_PARTIAL_LAP: f64 = 0.15;

/// A quantized corner, in steps of a hundred-thousandth of a point.
type Corner = (i64, i64);
type Edge = (Corner, Corner);

fn corner(p: Point) -> Corner {
    ((p.x * 1e5).round() as i64, (p.y * 1e5).round() as i64)
}

fn edge_key(from: Point, to: Point) -> Option<Edge> {
    let (a, b) = (corner(from), corner(to));
    let length = from.distance(to);
    (a != b && length > 1e-9 && length.is_finite()).then_some((a.min(b), a.max(b)))
}

/// The two ends of a quantized edge on the page.
fn ends_of(edge: Edge) -> [Point; 2] {
    [edge.0, edge.1].map(|(x, y)| Point::new(x as f64 / 1e5, y as f64 / 1e5))
}

/// Does `part` lie along `edge`, between its ends?
fn edge_contains(edge: Edge, part: Edge) -> bool {
    let [a, b] = ends_of(edge);
    let length = a.distance(b);
    let along = (b - a) / length;
    ends_of(part).into_iter().all(|p| {
        let v = p - a;
        along.cross(v).abs() <= CORNER_STEP && (-CORNER_STEP..=length + CORNER_STEP).contains(&along.dot(v))
    })
}

/// One face of a surface: its corners on the unrolled surface and on the page, and its outline on
/// the page when it is not the polygon of those corners.
#[derive(Clone, Copy)]
pub(super) struct Face<'a> {
    pub(super) surface: usize,
    pub(super) uv: &'a [Point],
    pub(super) page: &'a [Point],
    pub(super) outline: Option<&'a PathData>,
    /// Whether a material's highlight lies over the face, its seam stroke and the art on it.
    pub(super) highlighted: bool,
}

impl Face<'_> {
    /// The thickness of the cell, limited by its outline.
    fn across(self) -> f64 {
        let cell = thickness(self.page);
        self.outline.and_then(|outline| outline_thickness(&outline.to_bezpath())).map_or(cell, |outline| cell.min(outline))
    }
}

/// An interval along an edge, as fractions of its length.
type Span = [f64; 2];

const WHOLE: Span = [0.0, 1.0];
const EDGE_TOLERANCE: f64 = 1e-6;

/// The maximum number of faces stored on each side of a page edge.
const MAX_FACES_PER_SIDE: usize = 16;
/// The most faces in a row that a lap is measured across, and the most looked at for one lap.
const MAX_ROOM_FACES: usize = 32;
const MAX_ROOM_STEPS: usize = 64;

/// What lies along one side of an edge.
struct Beside {
    /// The index of the face in `Edges::faces`.
    face: usize,
    surface: usize,
    /// Which side of the edge the face lies on, on the page.
    side: bool,
    /// The sorted corners of the edge on the unrolled surface.
    uv: [Corner; 2],
    /// Surviving spans from the lower corner to the higher.
    spans: Vec<Span>,
    /// The outline run when the whole edge is curved.
    curve: Option<BezPath>,
    /// About how thick the face is on the page ([`thickness`]).
    across: f64,
    /// How far the face goes on from the edge at the end where it is narrower, at most `across`.
    depth: f64,
    /// Half of how far the face goes on from the edge, at most `across`.
    half: f64,
    /// The directions on the page in which the face goes on from the edge's lower and higher corner.
    ends: [Option<Vec2>; 2],
}

/// The faces at a page corner.
struct Around {
    /// Their angles there, added up.
    angle: f64,
    /// The least distance to an edge of theirs that does not meet the corner.
    clear: f64,
}

/// The faces along each page edge and at each page corner.
#[derive(Default)]
pub(super) struct Edges {
    edges: HashMap<Edge, Vec<Beside>>,
    corners: HashMap<Corner, Around>,
    boundary: Vec<Edge>,
    /// The faces, in the order they were added.
    faces: Vec<Mapped>,
}

impl Edges {
    /// The edge of `face` from its corner `k` to the next one, and what the face is to it. `None`
    /// for one with no length and one that is not on the face's outline.
    fn of(face: Face<'_>, k: usize, across: f64, sign: f64) -> Option<(Edge, Beside)> {
        let from = *face.page.get(k)?;
        let n = face.page.len();
        let next = (k + 1) % n;
        let to = *face.page.get(next)?;
        let edge = edge_key(from, to)?;
        let forward = corner(from) == edge.0;
        let mut uv = [corner(*face.uv.get(k)?), corner(*face.uv.get(next)?)];
        uv.sort_unstable();
        let (low, high) = if forward { (from, to) } else { (to, from) };
        let mut spans = face.outline.map_or_else(|| vec![WHOLE], |o| edge_spans(o, low, high));
        let curve = if spans.is_empty() {
            let curve = curved_edge(face.outline?, face.page, low, high)?;
            spans.push(WHOLE);
            Some(curve)
        } else {
            None
        };
        let way = |from: Point, k: usize, backward: bool| {
            (1..n).find_map(|step| {
                let i = if backward { (k + n - step) % n } else { (k + step) % n };
                let v = *face.page.get(i)? - from;
                let length = v.hypot();
                (length > 1e-9).then(|| v / length)
            })
        };
        let side = (sign > 0.0) == forward;
        let along = (to - from) / from.distance(to);
        // A cut face goes on along its outline from an end of the edge that it keeps.
        let kept = |p: Point| if p == low { spans.first().is_some_and(|s| s[0] <= 0.0) } else { spans.last().is_some_and(|s| s[1] >= 1.0) };
        let cut_way = |p: Point| face.outline.filter(|_| curve.is_none() && kept(p)).and_then(|o| leaving(o, p, along));
        let mut ends = [cut_way(from).or_else(|| way(from, k, true)), cut_way(to).or_else(|| way(to, next, false))];
        if !forward {
            ends.reverse();
        }
        // How far from the edge, or from its curve, the far corners are.
        let far = [(k + 2) % n, (k + 3) % n].map(|i| {
            let Some(p) = face.page.get(i) else { return 0.0 };
            let Some(curve) = &curve else { return along.cross(*p - from).abs() };
            curve.segments().map(|s| s.nearest(*p, 1e-6).distance_sq.sqrt()).fold(f64::INFINITY, f64::min)
        });
        // A cut face ends before a far corner of its cell, and goes on at least to the nearest
        // corner of its outline off the edge. A triangle has no far edge.
        let on = |o: &PathData, i: usize| {
            face.page.get(i).is_some_and(|p| o.subpaths.iter().flat_map(|s| &s.anchors).any(|a| a.p.distance(*p) <= EDGE_TOLERANCE))
        };
        let cut = face.outline.filter(|o| n == 4 && !(on(o, (k + 2) % n) && on(o, (k + 3) % n)));
        let (depth, half) = match cut {
            Some(o) if curve.is_none() => {
                let off = turns(o).into_iter().map(|p| along.cross(p - from).abs()).filter(|d| *d > EDGE_TOLERANCE);
                (off.fold(across, f64::min), across / 2.0)
            }
            None if n == 4 => (across.min(far[0]).min(far[1]), across.min((far[0] + far[1]) / 4.0)),
            _ => (across, across / 2.0),
        };
        Some((edge, Beside { face: 0, surface: face.surface, side, uv, spans, curve, across, depth, half, ends }))
    }

    /// Add the edges and corner angles of `face`.
    pub(super) fn add(&mut self, face: Face<'_>) {
        let across = face.across();
        let winding = turn(face.page);
        let start = self.boundary.len();
        self.boundary.extend(face.page.iter().zip(face.page.iter().cycle().skip(1)).filter_map(|(&a, &b)| edge_key(a, b)));
        let id = self.faces.len();
        self.faces.push(Mapped::new(face.surface, start..self.boundary.len(), across));
        for (edge, mut beside) in (0..face.page.len()).filter_map(|k| Self::of(face, k, across, winding)) {
            beside.face = id;
            let faces = self.edges.entry(edge).or_default();
            if faces.iter().filter(|face| face.side == beside.side).count() < MAX_FACES_PER_SIDE {
                faces.push(beside);
            }
        }
        let sign = winding.signum();
        let previous = face.page.last().into_iter().chain(face.page);
        for ((&p, &prev), &next) in face.page.iter().zip(previous).zip(face.page.iter().cycle().skip(1)) {
            let (a, b) = (next - p, prev - p);
            if a.hypot() > 0.0
                && b.hypot() > 0.0
                && sign != 0.0
                && face.outline.is_none_or(|o| o.subpaths.iter().any(|s| s.anchors.iter().any(|a| a.p.distance(p) <= EDGE_TOLERANCE)))
            {
                let angle = (a.cross(b) * sign).atan2(a.dot(b)).rem_euclid(std::f64::consts::TAU);
                let sides =
                    face.page.iter().zip(face.page.iter().cycle().skip(1)).filter(|(a, b)| corner(**a) != corner(p) && corner(**b) != corner(p));
                let clear = sides.map(|(a, b)| Line::new(*a, *b).nearest(p, 1e-6).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
                let around = self.corners.entry(corner(p)).or_insert(Around { angle: 0.0, clear });
                around.angle += angle;
                // The outline of a cut face may be much thinner than its cell.
                around.clear = around.clear.min(clear).min(if face.outline.is_some() { across } else { clear });
            }
        }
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
        let across = self.faces.get(id).map_or(0.0, |face| face.across);
        let (depth, half) = (across, across / 2.0);
        faces.push(Beside { face: id, surface: piece.surface, side: side > 0.0, uv, spans, curve: None, across, depth, half, ends: [None; 2] });
        Some(edge)
    }

    /// What face `id` is to `edge`, and the faces on the other side of it that share a part of it.
    fn across(&self, edge: Edge, id: usize) -> Option<(&Beside, impl Iterator<Item = &Beside>)> {
        let faces = self.edges.get(&edge)?;
        let own = faces.iter().find(|own| own.face == id)?;
        let shares = move |next: &&Beside| own.side != next.side && same_run(&own.curve, &next.curve) && overlap(&own.spans, &next.spans);
        Some((own, faces.iter().filter(shares)))
    }

    /// How much of `limit` fits through `face` and the faces beyond it, away from `edge`: with
    /// `whole` along all of the edge, and otherwise by how thick the faces are.
    fn room(&self, edge: Edge, face: &Beside, limit: f64, whole: bool) -> f64 {
        let mut steps = MAX_ROOM_STEPS;
        self.room_past(edge, face, limit, whole, &mut vec![], &mut steps)
    }

    /// [`Self::room`] past the faces in `path`, in at most `steps` more steps.
    fn room_past(&self, (a, b): Edge, face: &Beside, limit: f64, whole: bool, path: &mut Vec<usize>, steps: &mut usize) -> f64 {
        let id = face.face;
        let across = if whole { face.depth } else { face.across };
        if across >= limit || path.contains(&id) {
            return limit;
        }
        // Only the faces looked at are known to go on.
        if path.len() >= MAX_ROOM_FACES || *steps == 0 {
            return across;
        }
        *steps -= 1;
        path.push(id);
        let mut room = limit;
        for &(c, d) in self.faces.get(id).and_then(|face| self.boundary.get(face.boundary.clone())).into_iter().flatten() {
            if c == a || c == b || d == a || d == b {
                continue;
            }
            let (own, beyond): (Option<&Beside>, Vec<&Beside>) =
                self.across((c, d), id).map_or((None, vec![]), |(own, beyond)| (Some(own), beyond.collect()));
            let covered = || {
                own.is_some_and(|own| covers(own.spans.clone(), &[WHOLE]))
                    && covers(beyond.iter().flat_map(|next| next.spans.iter().copied()).collect(), &[WHOLE])
            };
            if beyond.is_empty() || (whole && !covered()) {
                room = room.min(across);
                break;
            }
            for next in beyond {
                room = room.min(across + self.room_past((c, d), next, room - across, whole, path, steps));
            }
        }
        path.pop();
        room
    }

    /// How far the opaque art on `face`, drawn with a seam stroke `seam` wide, reaches past the
    /// edges it shares with the faces added, on its own and under translucent art. The lap is half
    /// the seam plus [`SURFACE_LAP`], limited to half of how far the face goes on from the edge, to
    /// the neighbor's thickness and to the room along all of the edge, with a floor of half the
    /// seam capped by how thick the faces beyond the edge are. Where the neighbor draws in, the lap
    /// leaves at least half the edge. Under translucent art and across an unrolled cut, the lap is
    /// at most the greater of half the seam and [`UNDER_LAP`]. Between surfaces it is at most half
    /// the seam, or [`UNDER_LAP`] without one. On a highlighted face it is at most half the seam,
    /// as far as the highlight goes. Beside several faces the least lap applies. A partial shared
    /// span laps at most [`MAX_PARTIAL_LAP`].
    pub(super) fn reach(&self, face: Face<'_>, seam: f64) -> [Reach; 2] {
        let winding = turn(face.page);
        let sign = winding.signum();
        let under = (seam / 2.0).max(UNDER_LAP);
        let across = face.across();
        let mut curves = vec![];
        let (past, partial): (Vec<_>, Vec<_>) = face
            .page
            .iter()
            .zip(face.page.iter().cycle().skip(1))
            .enumerate()
            .map(|(k, (from, to))| {
                let length = from.distance(*to);
                let Some((edge, own)) = Self::of(face, k, across, winding) else {
                    return (Past::default(), vec![]);
                };
                let still = Past { edge: Some(edge), patch: seam / 2.0, ..Past::default() };
                let mut shared = vec![];
                let mut others: Vec<&Beside> = vec![];
                let mut cut = false;
                let mut between_surfaces = false;
                for neighbor in self.edges.get(&edge).into_iter().flatten().filter(|b| b.side != own.side && same_run(&own.curve, &b.curve)) {
                    for &[a, b] in &own.spans {
                        let spans = &neighbor.spans;
                        let first = spans.partition_point(|&[_, end]| end <= a);
                        for &[c, d] in spans.iter().skip(first).take_while(|span| span[0] < b) {
                            let (start, end) = (a.max(c), b.min(d));
                            if end > start {
                                shared.push([start, end]);
                                if !others.last().is_some_and(|last| std::ptr::eq(*last, neighbor)) {
                                    others.push(neighbor);
                                }
                                between_surfaces |= own.surface != neighbor.surface;
                                cut |= own.uv != neighbor.uv;
                            }
                        }
                    }
                }
                // The faces at the two ends of the edge, of those beside it.
                let start = |b: &&&Beside| b.spans.first().map_or(1.0, |s| s[0]);
                let end = |b: &&&Beside| b.spans.last().map_or(0.0, |s| s[1]);
                let first = others.iter().min_by(|a, b| start(a).total_cmp(&start(b)));
                let last = others.iter().min_by(|a, b| end(b).total_cmp(&end(a)));
                let Some((first, last)) = first.zip(last) else { return (still, vec![]) };
                let (a, b) = edge;
                let mut around = [a, b].map(|p| self.corners.get(&p).map_or(0.0, |c| c.clear));
                let mut limits = [a, b].map(|p| {
                    let angle = self.corners.get(&p).map_or(0.0, |c| c.angle);
                    (angle < std::f64::consts::TAU - 1e-3).then_some(seam / 2.0)
                });
                let mut ends = [first.ends[0], last.ends[1]];
                // From the start of this edge to its end.
                if corner(*from) != a {
                    ends.reverse();
                    limits.reverse();
                    around.reverse();
                    for [start, end] in &mut shared {
                        (*start, *end) = (1.0 - *end, 1.0 - *start);
                    }
                }
                let shared = merge_spans(shared);
                let along = (*to - *from) / length;
                let out = Vec2::new(along.y, -along.x) * sign;
                // The corners limit only a span that reaches them: the strip along another ends with it.
                let [start, end] = ends;
                let ends =
                    [start.filter(|_| shared.first().is_some_and(|s| s[0] <= 0.0)), end.filter(|_| shared.last().is_some_and(|s| s[1] >= 1.0))];
                // How far the face beside draws in at the open ends, for each point across it.
                let open = ends.into_iter().zip(limits).map(|(v, limit)| v.filter(|_| limit.is_some()));
                let cutback: f64 = open.zip([-along, along]).filter_map(|(v, along)| v.map(|v| (-slope(v, along, out)).max(0.0))).sum();
                let most = (seam / 2.0 + if face.highlighted { 0.0 } else { SURFACE_LAP }).min(own.half);
                let within = |other: &&Beside| {
                    let floor = self.room(edge, other, seam / 2.0, false);
                    self.room(edge, other, most.min(other.across), true).max(floor)
                };
                let lap = others.iter().map(within).fold(f64::INFINITY, f64::min);
                let lap = if cutback > 0.0 { lap.min(length / 2.0 / cutback) } else { lap };
                let patch = if between_surfaces { lap.min(if seam > 0.0 { seam / 2.0 } else { UNDER_LAP }) } else { lap };
                let lap = if cut { patch.min(under) } else { patch };
                let past = Past { edge: Some(edge), lap, patch, ends, limits, around, seam };
                if let Some(curve) = own.curve {
                    curves.push((curve, if corner(*from) == a { past } else { past.reversed() }));
                    return (Past::default(), vec![]);
                }
                let partial = if shared == [WHOLE] { vec![] } else { shared };
                let past = if partial.is_empty() { past } else { Past { lap: past.lap.min(MAX_PARTIAL_LAP), ..past } };
                (past, partial)
            })
            .unzip();
        [(seam / 2.0 + SURFACE_LAP, SURFACE_LAP), (under, UNDER_LAP)].map(|(limit, diagonal)| {
            let limited = |p: &Past| Past { lap: p.lap.min(limit), patch: p.patch.min(limit), ..*p };
            let past: Vec<Past> = past.iter().map(limited).collect();
            let curves = curves.iter().map(|(curve, p)| (curve.clone(), limited(p))).collect();
            let page = reached(face.page, &past);
            // The cut along a partial span needs the grown polygon: without it the edge stays.
            let stays = |spans: &[Span]| page.is_none() && !spans.is_empty();
            let past = past.into_iter().zip(&partial).map(|(p, spans)| if stays(spans) { Past { lap: 0.0, ..p } } else { p }).collect();
            Reach { page, past, partial: partial.clone(), curves, diagonal, patch: None }
        })
    }
}

/// How far a part reaches past one edge of its face, in points, and the directions in which the
/// face beside it goes on from the start and the end of the edge.
#[derive(Clone, Copy, Default)]
pub(super) struct Past {
    /// The edge. `None` for one without a length, and in [`Reach::past`] for a curved one.
    edge: Option<Edge>,
    pub(super) lap: f64,
    /// How far a [`Patch`] reaches past it: farther than `lap` across an unrolled cut and where only a
    /// part of the edge is shared, and half the seam where none of it is.
    patch: f64,
    ends: [Option<Vec2>; 2],
    /// The seam reach at each open end.
    limits: [Option<f64>; 2],
    /// How far the faces at each end go on from it, at least ([`Around::clear`]).
    around: [f64; 2],
    /// The width of the face's own seam stroke.
    seam: f64,
}

impl Past {
    /// The same for the edge run the other way.
    pub(super) fn reversed(mut self) -> Self {
        self.ends.reverse();
        self.limits.reverse();
        self.around.reverse();
        self
    }
}

/// How far the art on a face reaches.
#[derive(Default)]
pub(super) struct Reach {
    /// The face's corners on the page, with the edges it reaches past moved out. `None` when they
    /// do not make a convex polygon: each of the face's triangles is then moved out on its own.
    pub(super) page: Option<Vec<Point>>,
    /// How far it reaches past each edge.
    pub(super) past: Vec<Past>,
    /// The shared spans in page order, empty for edges that are whole or have no lap.
    partial: Vec<Vec<Span>>,
    /// The shared curves and their laps on the page.
    pub(super) curves: Vec<(BezPath, Past)>,
    /// How far the parts of the face's two triangles reach over each other.
    pub(super) diagonal: f64,
    /// What the art goes through instead, where moving the edges out would put it off its place.
    pub(super) patch: Option<Patch>,
}

impl Reach {
    /// How far it reaches past the edge it reaches farthest past.
    pub(super) fn most(&self) -> f64 {
        self.past.iter().map(|p| p.lap).fold(self.curved_most(), f64::max)
    }

    /// How far a [`Patch`] reaches past `edge`, one of the edges of the face or a part of a straight one.
    /// `None` for a line that is neither.
    fn past_edge(&self, edge: Edge) -> Option<f64> {
        let exact = self.past.iter().chain(self.curves.iter().map(|(_, past)| past)).find(|past| past.edge == Some(edge));
        exact.or_else(|| self.past.iter().find(|past| past.edge.is_some_and(|whole| edge_contains(whole, edge)))).map(|past| past.patch)
    }

    /// The largest lap along a curved edge.
    fn curved_most(&self) -> f64 {
        self.curves.iter().map(|(_, past)| past.lap).fold(0.0, f64::max)
    }

    /// How far the art reaches past the other edges of the face `page` that meet the shared curve
    /// `curve` at its end `p`: the least of them, or 0 when none is shared.
    fn beside_curve(&self, curve: &BezPath, p: Point, page: &[Point]) -> f64 {
        let near = |q: Point| p.distance(q) <= EDGE_TOLERANCE;
        let straight = page.iter().zip(page.iter().cycle().skip(1)).zip(&self.past).filter(|((a, b), _)| near(**a) || near(**b));
        // Without a grown polygon the straight edges are not moved.
        let straight = straight.map(|(_, past)| if self.page.is_some() { past.lap } else { 0.0 }).filter(|lap| *lap > 0.0);
        let curved = self.curves.iter().filter(|(other, _)| other != curve);
        let curved =
            curved.filter(|(other, _)| other.segments().next().zip(other.segments().last()).is_some_and(|(a, b)| near(a.start()) || near(b.end())));
        straight.chain(curved.map(|(_, past)| past.lap)).reduce(f64::min).unwrap_or(0.0)
    }

    /// The triangle of `face`, which cannot be moved out as a whole, with the corners `corners`, by
    /// the laps of the edges it has of the face and by `diagonal` over the face's other triangle.
    /// `None` when nothing moves. An edge shared in part stays, and so does the diagonal where the
    /// overlap would leave the face and those beside it ([`Self::diagonal_limits`]).
    pub(super) fn triangle(&self, face: &[Point], corners: [usize; 3], diagonal: f64) -> Option<Vec<Point>> {
        let page = corners.iter().map(|k| face.get(*k).copied()).collect::<Option<Vec<Point>>>()?;
        let limits = if diagonal > 0.0 { self.diagonal_limits(face, corners) } else { None };
        let diagonal = if limits.is_some() { diagonal } else { 0.0 };
        let [a, b, c] = corners;
        let past = [(a, b), (b, c), (c, a)].map(|(from, to)| {
            if (from + 1) % face.len() == to { self.past.get(from).copied().unwrap_or_default() } else { Past { lap: diagonal, ..Past::default() } }
        });
        let grown = lapped(&page, &past)?;
        let grown = limits.into_iter().flatten().fold(grown, |grown, (p, out, by)| clip_side(&grown, |q| by - (q - p).dot(out)));
        Some(self.clip_corners(grown, &page, face))
    }

    /// The lines that the triangle of the quad `face` with the corners `corners` ends at where it
    /// reaches past the diagonal: for each, a point on it, the way out and how far past it the
    /// triangle may go. `None` where it may not reach past the diagonal: the other triangle is not on
    /// the far side, or the overlap would pass the end of the face beside an open corner.
    fn diagonal_limits(&self, face: &[Point], corners: [usize; 3]) -> Option<Vec<(Point, Vec2, f64)>> {
        let n = face.len();
        let other = (0..n).find(|k| !corners.contains(k))?;
        let [before, after, far] = [n - 1, 1, 2].map(|step| (other + step) % n);
        let [q, a, b, f] = [other, before, after, far].map(|k| face.get(k).copied().unwrap_or_default());
        if turn(&[a, q, b]) * turn(&[a, b, f]) <= 0.0 {
            return None;
        }
        // The unit normal of `v` on the side that `from` does not point to.
        let away = |v: Vec2, from: Vec2| {
            let normal = Vec2::new(-v.y, v.x) / v.hypot();
            if normal.dot(from) > 0.0 { -normal } else { normal }
        };
        let mut limits = vec![];
        // Each end of the diagonal with the edge of this triangle there and the other triangle's, as
        // the index of the edge and which of its ends it is.
        for (p, end, (own, at), (beyond, tip)) in [(a, b, (far, 1), (before, 0)), (b, a, (after, 0), (other, 1))] {
            let (own, beyond) = (self.past.get(own)?, self.past.get(beyond)?);
            // The way out of the other triangle past its edge. Where the face turns inward, this
            // triangle goes past the line along that edge.
            let out = away(q - p, end - p);
            let inward = (f - p).dot(out) > EDGE_TOLERANCE;
            let open = own.lap > 0.0 && own.limits.get(at).is_some_and(Option::is_some);
            if !inward {
                let around = beyond.limits.get(tip).is_some_and(Option::is_none);
                limits.push((p, out, if around || own.lap > 0.0 { beyond.lap } else { 0.0 }));
            }
            if open && (inward || beyond.lap <= 0.0) {
                // The face beside this triangle's edge ends along `v`.
                let line = own.ends.get(at).copied().flatten().map(|v| away(v, f - p));
                match line.filter(|line| (end - p).dot(*line) <= EDGE_TOLERANCE) {
                    Some(line) => limits.push((p, line, 0.0)),
                    None if inward => return None,
                    None => {}
                }
            }
        }
        Some(limits)
    }

    /// Clip `region`, the polygon `page` on `face` moved out, at the corners of the face that it has.
    pub(super) fn clip_corners(&self, region: Vec<Point>, page: &[Point], face: &[Point]) -> Vec<Point> {
        clip_corners(region, page, moved_edges(face, &self.past, turn(face).signum()))
    }
}

/// The edges of a polygon with their outward normals and laps.
fn moved_edges<'a>(page: &'a [Point], past: &'a [Past], sign: f64) -> impl Iterator<Item = Moved> + Clone + 'a {
    page.iter().zip(page.iter().cycle().skip(1)).zip(past).filter_map(move |((a, b), past)| {
        let length = a.distance(*b);
        let along = (*b - *a) / length;
        let out = Vec2::new(along.y, -along.x) * sign;
        (length > 1e-9 && length.is_finite()).then_some(Moved { from: *a, to: *b, along, out, past: *past })
    })
}

/// Clip `grown`, the polygon `page` moved out, at its corners where both edges of its face move: at
/// the seam where the corner is open, and within the faces around it where it is not. A face that is
/// not convex goes on past the lines that such cuts follow, so a corner where it turns inward and one
/// that `page` does not have are left.
fn clip_corners(mut grown: Vec<Point>, page: &[Point], edges: impl Iterator<Item = Moved> + Clone) -> Vec<Point> {
    for (e1, e2) in edges.clone().zip(edges.cycle().skip(1)) {
        if e1.past.lap <= 0.0 || e2.past.lap <= 0.0 || e1.out.dot(e2.along) > -1e-9 {
            continue;
        }
        if !page.iter().any(|p| p.distance(e1.to) <= EDGE_TOLERANCE) {
            continue;
        }
        let out = e1.out + e2.out;
        let offset = if let Some(limit) = e1.past.limits[1].zip(e2.past.limits[0]).map(|(a, b)| a.min(b)) {
            // Equal distances along the unit normals have the same projection onto their sum.
            (e1.out * limit).dot(out)
        } else {
            // Faces surround the corner. The stroke goes around it, and the art no farther past the
            // corner than the thinnest of them goes on.
            let clear = e1.past.around[1].min(e2.past.around[0]);
            if clear <= 0.0 {
                continue;
            }
            clear.max(e1.past.seam / 2.0) * out.hypot()
        };
        grown = clip_side(&grown, |p| offset - (p - e1.to).dot(out));
    }
    grown
}

/// About how thick the polygon `page` is across: twice its area over its perimeter.
pub(super) fn thickness(page: &[Point]) -> f64 {
    let around: f64 = page.iter().zip(page.iter().cycle().skip(1)).map(|(a, b)| a.distance(*b)).sum();
    if around > 0.0 { turn(page).abs() / around } else { 0.0 }
}

/// Twice the outline's area over its perimeter.
fn outline_thickness(outline: &BezPath) -> Option<f64> {
    let across = 2.0 * outline.area().abs() / outline.perimeter(SURFACE_TOLERANCE);
    (across.is_finite() && across > 0.0).then_some(across)
}

/// The anchors of `outline`, without those on the straight line between the ones beside them.
fn turns(outline: &PathData) -> Vec<Point> {
    let mut out = vec![];
    for sp in &outline.subpaths {
        let mut points: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
        points.dedup_by(|a, b| a.distance(*b) <= EDGE_TOLERANCE);
        if points.len() > 1 && points.first().zip(points.last()).is_some_and(|(a, b)| a.distance(*b) <= EDGE_TOLERANCE) {
            points.pop();
        }
        let before = points.last().into_iter().chain(&points);
        for ((&p, &prev), &next) in points.iter().zip(before).zip(points.iter().cycle().skip(1)) {
            if (p - prev).cross(next - p).abs() > EDGE_TOLERANCE * prev.distance(next) {
                out.push(p);
            }
        }
    }
    out
}

/// The least distance in points that a segment goes out from an edge for its direction to limit a lap
/// there. One that goes out less may end before the lap does, and does not show where the face goes on.
const MIN_LEAVING: f64 = 2.0 * SURFACE_LAP;

/// The direction in which `outline` leaves its corner `p`, the end of an edge in direction `along`,
/// on a straight segment after that edge. `None` where no contour has both the edge and a segment
/// that goes out at least [`MIN_LEAVING`] from it.
fn leaving(outline: &PathData, p: Point, along: Vec2) -> Option<Vec2> {
    outline.subpaths.iter().find_map(|sp| {
        let mut at_corner = (0..sp.segment_count()).filter(|&i| sp.segment_is_line(i)).filter_map(|i| {
            let s = sp.segment(i);
            let v = if s.p0.distance(p) <= EDGE_TOLERANCE {
                s.p3 - s.p0
            } else if s.p3.distance(p) <= EDGE_TOLERANCE {
                s.p0 - s.p3
            } else {
                return None;
            };
            (v.hypot() > EDGE_TOLERANCE).then_some(v)
        });
        let follows = at_corner.clone().any(|v| along.cross(v).abs() <= EDGE_TOLERANCE);
        let v = at_corner.find(|v| along.cross(*v).abs() >= MIN_LEAVING).filter(|_| follows)?;
        Some(v / v.hypot())
    })
}

/// The spans of the edge from `a` to `b` that straight segments of `outline` follow.
fn edge_spans(outline: &PathData, a: Point, b: Point) -> Vec<Span> {
    spans_within(outline, (a, b), EDGE_TOLERANCE)
}

/// The spans of the edge from `a` to `b` that straight segments of `outline` follow within `tolerance`.
fn spans_within(outline: &PathData, (a, b): (Point, Point), tolerance: f64) -> Vec<Span> {
    let length = a.distance(b);
    if length <= EDGE_TOLERANCE || !length.is_finite() {
        return vec![];
    }
    let along = (b - a) / length;
    let mut spans = vec![];
    for sp in &outline.subpaths {
        for i in (0..sp.segment_count()).filter(|&i| sp.segment_is_line(i)) {
            let s = sp.segment(i);
            let (p, q) = (s.p0 - a, s.p3 - a);
            if along.cross(p).abs() <= tolerance && along.cross(q).abs() <= tolerance {
                let (p, q) = (along.dot(p), along.dot(q));
                let (start, end) = (p.min(q).max(0.0), p.max(q).min(length));
                if end - start > EDGE_TOLERANCE {
                    let start = if start <= EDGE_TOLERANCE { 0.0 } else { start / length };
                    let end = if length - end <= EDGE_TOLERANCE { 1.0 } else { end / length };
                    spans.push([start, end]);
                }
            }
        }
    }
    merge_spans(spans)
}

/// The outline run from `a` to `b` with no other cell corner along it.
fn curved_edge(outline: &PathData, page: &[Point], a: Point, b: Point) -> Option<BezPath> {
    let near = |p: Point, q: Point| p.distance(q) <= EDGE_TOLERANCE;
    if near(a, b) {
        return None;
    }
    for sp in &outline.subpaths {
        let count = sp.segment_count();
        for start in 0..count {
            let from = sp.segment(start).p0;
            let to = if near(from, a) {
                b
            } else if near(from, b) {
                a
            } else {
                continue;
            };
            let mut run = BezPath::new();
            run.move_to(from);
            let end = if sp.closed { start + count } else { count };
            for i in start..end {
                let k = i % count;
                let seg = sp.segment(k);
                if sp.segment_is_line(k) {
                    run.line_to(seg.p3);
                } else {
                    run.curve_to(seg.p1, seg.p2, seg.p3);
                }
                if near(seg.p3, to) {
                    return Some(if near(from, a) { run } else { run.reverse_subpaths() });
                }
                if page.iter().any(|&p| near(seg.p3, p)) {
                    break;
                }
            }
        }
    }
    None
}

/// Whether two runs are both straight or follow the same curved segments in page order.
fn same_run(a: &Option<BezPath>, b: &Option<BezPath>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let near = |p: Point, q: Point| p.distance(q) <= EDGE_TOLERANCE;
            a.elements().len() == b.elements().len()
                && a.iter().zip(b.iter()).all(|(a, b)| match (a, b) {
                    (PathEl::MoveTo(a), PathEl::MoveTo(b)) | (PathEl::LineTo(a), PathEl::LineTo(b)) => near(a, b),
                    (PathEl::CurveTo(a, b, c), PathEl::CurveTo(d, e, f)) => near(a, d) && near(b, e) && near(c, f),
                    _ => false,
                })
        }
        _ => false,
    }
}

/// Do two sorted lists of spans overlap?
fn overlap(own: &[Span], other: &[Span]) -> bool {
    own.iter().any(|&[start, end]| {
        let first = other.partition_point(|&[_, to]| to <= start);
        other.get(first).is_some_and(|&[from, _]| from < end)
    })
}

/// Do `spans` together cover all of `own`?
fn covers(mut spans: Vec<Span>, own: &[Span]) -> bool {
    spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    own.iter().all(|&[start, end]| {
        let reached = spans.iter().fold(start, |at, &[from, to]| if from <= at + EDGE_TOLERANCE { at.max(to) } else { at });
        reached >= end - EDGE_TOLERANCE
    })
}

/// Join spans that overlap or touch.
fn merge_spans(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    spans.dedup_by(|next, prev| {
        if next[0] <= prev[1] + EDGE_TOLERANCE {
            prev[1] = prev[1].max(next[1]);
            true
        } else {
            false
        }
    });
    spans
}

/// Twice the signed area of the polygon `points`.
pub(super) fn turn(points: &[Point]) -> f64 {
    let Some((&first, rest)) = points.split_first() else { return 0.0 };
    rest.iter().zip(rest.iter().skip(1)).map(|(a, b)| (*a - first).cross(*b - first)).sum()
}

/// The distance along an edge per unit of outward travel in direction `v`.
fn slope(v: Vec2, along: Vec2, out: Vec2) -> f64 {
    let across = v.dot(out);
    if across > 0.0 { v.dot(along) / across } else { f64::NEG_INFINITY }
}

/// An edge of a polygon to move out.
struct Moved {
    from: Point,
    to: Point,
    /// The directions along the edge and out of the polygon.
    along: Vec2,
    out: Vec2,
    past: Past,
}

impl Moved {
    /// Where the moved edge ends when the face beside it draws in from an open corner there more than
    /// the polygon's own edge, which would go on in direction `on`. `end` tells the corner at the
    /// end of the edge from the one at its start. `None` where faces surround the corner.
    fn drawn_in(&self, end: bool, on: Vec2) -> Option<Point> {
        let Past { lap, ends, limits, .. } = self.past;
        let (corner, along, beside, open) =
            if end { (self.to, self.along, ends[1], limits[1]) } else { (self.from, -self.along, ends[0], limits[0]) };
        open?;
        let beside = slope(beside?, along, self.out);
        (beside < slope(on, along, self.out)).then(|| corner + self.out * lap + along * (beside * lap))
    }
}

/// The convex polygon `page` with each edge moved out by its lap in `past`, wound as it was. A
/// sharp corner is cut off, so that it reaches little farther than the edges do, and so is one past
/// the end of the face beside the edge. `None` when no edge moves, and when the moved edges do not
/// make a convex polygon.
pub(super) fn lapped(page: &[Point], past: &[Past]) -> Option<Vec<Point>> {
    if !past.iter().any(|p| p.lap > 0.0) {
        return None;
    }
    let sign = turn(page).signum();
    let edges = moved_edges(page, past, sign);
    let mut grown = Vec::with_capacity(page.len() * 2);
    for (e1, e2) in edges.clone().zip(edges.clone().cycle().skip(1)) {
        let (l1, l2) = (e1.past.lap, e2.past.lap);
        // One of the two edges at the corner stays, on the edge of the surface or of its outline.
        if l1 > 0.0
            && l2 == 0.0
            && let Some(p) = e1.drawn_in(true, -e2.along)
        {
            grown.extend([p, e1.to]);
            continue;
        }
        if l1 == 0.0
            && l2 > 0.0
            && let Some(p) = e2.drawn_in(false, e1.along)
        {
            grown.extend([e1.to, p]);
            continue;
        }
        let (p1, p2) = (e1.to + e1.out * l1, e2.from + e2.out * l2);
        let cross = e1.along.cross(e2.along);
        if cross.abs() < 1e-9 {
            grown.extend([p1, p2]);
            continue;
        }
        // The lines meet `ahead` beyond the end of the first edge and `back` before the second.
        let ahead = (p2 - p1).cross(e2.along) / cross;
        let back = -(p2 - p1).cross(e1.along) / cross;
        let most = l1.max(l2);
        if ahead >= 0.0 && back >= 0.0 && ahead.max(back) > 1.5 * most {
            grown.extend([p1 + e1.along * ahead.min(most), p2 - e2.along * back.min(most)]);
        } else {
            grown.push(p1 + e1.along * ahead);
        }
    }
    let grown = clip_corners(grown, page, edges);
    convex(&grown, sign).then_some(grown)
}

/// Is the polygon `points`, wound with the sign `sign`, convex?
fn convex(points: &[Point], sign: f64) -> bool {
    let corner = |k: usize| points.get(k % points.len()).copied().unwrap_or(Point::ZERO);
    points.len() >= 3
        && points.iter().all(|p| p.is_finite())
        && (0..points.len()).all(|k| {
            let (a, b) = (corner(k + 1) - corner(k), corner(k + 2) - corner(k + 1));
            a.cross(b) * sign >= -1e-9 * (1.0 + a.hypot() * b.hypot())
        })
}

/// The polygon `page` as far as a part on it reaches: [`lapped`], or `page` itself when no edge
/// moves. `None` when that is not convex.
fn reached(page: &[Point], past: &[Past]) -> Option<Vec<Point>> {
    if past.iter().any(|p| p.lap > 0.0) { lapped(page, past) } else { convex(page, turn(page).signum()).then(|| page.to_vec()) }
}

/// The line through `a` and `b` moved by `by` away from `toward`, and `toward`.
pub(super) fn moved((a, b, toward): (Point, Point, Point), by: f64) -> (Point, Point, Point) {
    let length = a.distance(b);
    if length <= 0.0 {
        return (a, b, toward);
    }
    let d = (b - a) / length;
    let away = Vec2::new(-d.y, d.x) * if d.cross(toward - a) > 0.0 { -by } else { by };
    (a + away, b + away, toward)
}

/// The part of the convex `polygon` on the side of the line through `a` and `b` that `toward` is on.
pub(super) fn beside(polygon: &[Point], (a, b, toward): (Point, Point, Point)) -> Vec<Point> {
    let sign = (b - a).cross(toward - a).signum();
    clip_side(polygon, |p| (b - a).cross(p - a) * sign)
}

/// Clip a polygon to the nonnegative side.
fn clip_side(polygon: &[Point], side: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut out = Vec::with_capacity(polygon.len() + 1);
    for (&p, &q) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let (sp, sq) = (side(p), side(q));
        if sp >= 0.0 {
            out.push(p);
        }
        if (sp >= 0.0) != (sq >= 0.0) {
            out.push(p.lerp(q, sp / (sp - sq)));
        }
    }
    out
}

/// The outline with strips added along shared spans and curves, to fill under Non-zero. A partial span
/// on a face without its own outline uses `page`. `None` when no outline is needed.
pub(super) fn with_strips(outline: Option<&PathData>, page: &[Point], reach: &Reach) -> Option<PathData> {
    let grown = reach.page.as_deref().filter(|grown| *grown != page);
    if grown.is_none() && reach.curves.is_empty() {
        return outline.cloned();
    }
    let partial = reach.partial.iter().any(|spans| !spans.is_empty());
    if outline.is_none() && !partial {
        return None;
    }
    let mut out = outline.map_or_else(
        || {
            let mut path = BezPath::new();
            contour(&mut path, page, 1.0);
            path
        },
        PathData::to_bezpath,
    );
    let sign = if out.area() < 0.0 { -1.0 } else { 1.0 };
    if let Some(grown) = grown {
        straight_strips(&mut out, page, reach, grown, partial, sign);
    }
    for (curve, past) in &reach.curves {
        // The face's own seam stroke goes around the ends of the curve, over the art of the faces
        // drawn before it. At an end that faces surround, a disk covers the stroke. It goes as far
        // past it as both edges that meet there do and all of the faces there go on.
        let Some((first, last)) = curve.segments().next().zip(curve.segments().last()) else { continue };
        for ((p, limit), clear) in [first.start(), last.end()].into_iter().zip(past.limits).zip(past.around) {
            let most = reach.beside_curve(curve, p, page).min(clear).max(past.seam / 2.0);
            let radius = past.lap.min(most);
            if limit.is_none() && past.seam > 0.0 && radius > 0.0 {
                let disk = Circle::new(p, radius).to_path(SURFACE_TOLERANCE);
                out.extend(if disk.area() * sign < 0.0 { disk.reverse_subpaths() } else { disk });
            }
        }
        let style = Stroke::new(2.0 * past.lap).with_caps(Cap::Butt).with_join(Join::Round);
        let band = crate::stroke::expand(curve, &style, SURFACE_TOLERANCE);
        if past.limits.iter().any(Option::is_some) {
            clip_band(&mut out, &band, curve, *past, sign);
        } else {
            let band = if band.area() * sign < 0.0 { band.reverse_subpaths() } else { band };
            out.extend(band.iter());
        }
    }
    Some(PathData::from_bezpath(&out))
}

/// Add the flattened band clipped at the open ends of the curve.
fn clip_band(out: &mut BezPath, band: &BezPath, curve: &BezPath, past: Past, sign: f64) {
    let mut segments = curve.segments();
    let Some(first) = segments.next() else { return };
    let last = segments.last().unwrap_or(first);
    let (a, b) = (first.start(), last.end());
    let cuts = [(a, b, first), (b, a, last)].into_iter().zip(past.ends).zip(past.limits).filter_map(|(((p, q, segment), dir), limit)| {
        let dir = dir?;
        limit?;
        let chord = dir.cross(q - p);
        let side = if chord.abs() > EDGE_TOLERANCE { chord } else { dir.cross(segment.eval(0.5) - p) };
        Some((p, dir * side.signum()))
    });
    let mut points = vec![];
    flatten(band.iter(), SURFACE_TOLERANCE, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => points.push(p),
        PathEl::ClosePath => {
            let clipped = cuts.clone().fold(std::mem::take(&mut points), |points, (p, dir)| clip_side(&points, |q| dir.cross(q - p)));
            contour(out, &clipped, sign);
        }
        _ => {}
    });
}

/// Add the strips along straight edges to `out`.
fn straight_strips(out: &mut BezPath, page: &[Point], reach: &Reach, grown: &[Point], partial: bool, sign: f64) {
    // Clip the strips to the grown polygon, including its open corner cuts.
    let clip = |strip: Vec<Point>| {
        if !partial {
            return strip;
        }
        let winding = turn(grown).signum();
        grown.iter().zip(grown.iter().cycle().skip(1)).fold(strip, |area, (&a, &b)| clip_side(&area, |p| (b - a).cross(p - a) * winding))
    };
    let whole = if partial {
        let past: Vec<_> = reach.past.iter().zip(&reach.partial).map(|(p, spans)| if spans.is_empty() { *p } else { Past::default() }).collect();
        lapped(page, &past).map(clip)
    } else {
        Some(grown.to_vec())
    };
    if let Some(whole) = whole {
        // Subtract the original polygon to leave just the strips and their corners.
        contour(out, &whole, sign);
        contour(out, page, -sign);
    }
    for (((&from, &to), past), spans) in page.iter().zip(page.iter().cycle().skip(1)).zip(&reach.past).zip(&reach.partial) {
        if spans.is_empty() || past.lap <= 0.0 {
            continue;
        }
        let along = (to - from) / from.distance(to);
        let offset = Vec2::new(along.y, -along.x) * (turn(page).signum() * past.lap);
        for &[start, end] in spans {
            let a = from.lerp(to, start);
            let b = from.lerp(to, end);
            contour(out, &clip(vec![a, b, b + offset, a + offset]), sign);
        }
    }
}

/// Add the closed polygon `points` to `out`, wound with the sign `sign`.
fn contour(out: &mut BezPath, points: &[Point], sign: f64) {
    let mut points = points.to_vec();
    if turn(&points) * sign < 0.0 {
        points.reverse();
    }
    let Some((first, rest)) = points.split_first() else { return };
    out.move_to(*first);
    rest.iter().for_each(|p| out.line_to(*p));
    out.close_path();
}

/// Do edges of `cuts`, the contours of one piece cut to the convex `window`, run over each other
/// along a side of the window with no area of the piece beside them? The cut contours of a ring
/// both follow the side across the hole: they enclose nothing there under `rule`, but a line is
/// drawn over them where such edges are drawn thin.
pub(super) fn bridged(cuts: &[Vec<Point>], window: &[Point], rule: FillRule) -> bool {
    window.iter().zip(window.iter().cycle().skip(1)).any(|(&a, &b)| {
        let length = a.distance(b);
        if length <= 0.0 {
            return false;
        }
        let d = (b - a) / length;
        let near = 1e-9 * (length + a.to_vec2().hypot());
        // The stretches of the side that edges follow, each with the way it runs.
        let mut along: Vec<(f64, f64, bool)> = cuts
            .iter()
            .flat_map(|cut| cut.iter().zip(cut.iter().cycle().skip(1)))
            .filter(|(p, q)| d.cross(**p - a).abs() <= near && d.cross(**q - a).abs() <= near)
            .map(|(p, q)| ((*p - a).dot(d), (*q - a).dot(d)))
            .map(|(s, t)| (s.min(t), s.max(t), t > s))
            .collect();
        along.sort_by(|p, q| p.0.total_cmp(&q.0));
        // How far the stretches before reach, for each way.
        let mut reach = [f64::NEG_INFINITY; 2];
        along.into_iter().any(|(from, to, forward)| {
            let [ahead, back] = reach;
            let other = if forward { back } else { ahead };
            let over = if rule == FillRule::EvenOdd { ahead.max(back) } else { other };
            reach = if forward { [ahead.max(to), back] } else { [ahead, back.max(to)] };
            to.min(over) - from > near
        })
    })
}

/// The contours of a piece cut to one window of a face, on the unrolled surface.
pub(super) struct Cuts<'a> {
    pub(super) contours: Vec<Vec<Point>>,
    /// The convex window they are cut to, with the laps of the face.
    pub(super) window: &'a [Point],
    /// The window without the laps.
    pub(super) own: &'a [Point],
}

/// The part of a piece, filled under `rule`, that `cuts` hold, as a path on the page and the rule to
/// fill it under. `at` takes a point of the cuts with that index onto the page. The part is cut to
/// `rim`, the outline with its strips, within the sweep budget `work`. Where that does not hold the
/// cut or the cut fails, the part is cut to `outline`, the face's own when that is not the polygon of
/// its corners. On a face without one, it then ends at the windows without the laps: the lap along an
/// edge shared in part would go past the surface. The points cut again there add to `cut_points`: `None`
/// past [`MAX_SURFACE_CUTS`].
pub(super) fn part(
    mut cuts: Vec<Cuts<'_>>,
    at: &dyn Fn(usize, Point) -> Point,
    rule: FillRule,
    (rim, outline): (Option<&PathData>, Option<&PathData>),
    (cut_points, work): (&mut usize, &mut usize),
) -> Option<(BezPath, FillRule)> {
    let mut path = joined(&cuts, at);
    if path.elements().is_empty() {
        return Some((path, rule));
    }
    if let Some(rim) = rim {
        let points = points_in(&cuts).saturating_add(super::anchors(rim));
        // The cut to the face's own outline is made at any cost, and one with strips within the budget.
        let strips = outline != Some(rim);
        let cut = if strips && charge_sweep(points, work) { inside(&path, rule, rim) } else { None };
        let cut = cut.or_else(|| outline.and_then(|own| inside(&path, rule, own)));
        if let Some(cut) = cut {
            return Some((cut, FillRule::NonZero));
        }
        if outline.is_some() {
            return Some((BezPath::new(), rule));
        }
        *cut_points = cut_points.saturating_add(points_in(&cuts));
        if *cut_points > MAX_SURFACE_CUTS {
            return None;
        }
        for cut in &mut cuts {
            cut.contours = cut.contours.iter().map(|c| super::map_art::clip_convex(c, cut.own)).filter(|c| !c.is_empty()).collect();
            cut.window = cut.own;
        }
        path = joined(&cuts, at);
    }
    if cuts.iter().any(|cut| bridged(&cut.contours, cut.window, rule)) {
        return Some(clear_within_budget(path, rule, points_in(&cuts), work));
    }
    Some((path, rule))
}

/// How many points the contours of `cuts` have.
fn points_in(cuts: &[Cuts<'_>]) -> usize {
    cuts.iter().flat_map(|cut| &cut.contours).map(Vec::len).sum()
}

/// The contours of `cuts` on the page, where `at` takes them.
fn joined(cuts: &[Cuts<'_>], at: &dyn Fn(usize, Point) -> Point) -> BezPath {
    let mut path = BezPath::new();
    for (k, cut) in cuts.iter().enumerate() {
        for contour in &cut.contours {
            let Some((first, rest)) = contour.split_first() else { continue };
            path.move_to(at(k, *first));
            rest.iter().for_each(|p| path.line_to(at(k, *p)));
            path.close_path();
        }
    }
    path
}

/// Charge a sweep's squared point count if it fits within the budget.
pub(super) fn charge_sweep(points: usize, work: &mut usize) -> bool {
    let steps = points.saturating_mul(points);
    let next = work.saturating_add(steps);
    if next > MAX_SURFACE_CUTS {
        return false;
    }
    *work = next;
    super::worked(steps);
    true
}

/// Clear bridged edges within the sweep budget.
fn clear_within_budget(path: BezPath, rule: FillRule, points: usize, work: &mut usize) -> (BezPath, FillRule) {
    if charge_sweep(points, work) { cleared(path, rule) } else { (path, rule) }
}

/// `path`, filled under `rule`, without the edges that have no area beside them ([`bridged`]), with
/// the rule to fill it under. The path as it is where its area cannot be worked out.
pub(super) fn cleared(path: BezPath, rule: FillRule) -> (BezPath, FillRule) {
    match normalized(&path, rule) {
        Some(clear) => (clear, FillRule::NonZero),
        None => (path, rule),
    }
}

/// The area of `path`, filled under `rule`, as contours that do not cross, all outer ones wound the
/// same way, to fill under Non-zero. `None` where it cannot be worked out.
fn normalized(path: &BezPath, rule: FillRule) -> Option<BezPath> {
    craft_pathops::try_normalize(&PathData::from_bezpath(path), rule).ok().map(|clear| without_spurs(&clear))
}

/// The part of `path`, filled under `rule`, inside `area`, filled under Non-zero: a path to fill
/// under Non-zero, or `None` if the intersection fails.
pub(super) fn inside(path: &BezPath, rule: FillRule, area: &PathData) -> Option<BezPath> {
    combined(path, rule, area, BoolOp::Intersect)
}

/// The part of `path` outside `area`, both filled under Non-zero: a path to fill under Non-zero, or
/// `None` if the cut fails.
fn without(path: &BezPath, area: &PathData) -> Option<BezPath> {
    combined(path, FillRule::NonZero, area, BoolOp::Difference)
}

fn combined(path: &BezPath, rule: FillRule, area: &PathData, op: BoolOp) -> Option<BezPath> {
    let cut = try_boolean(&PathData::from_bezpath(path), rule, area, FillRule::NonZero, op, DEFAULT_PRECISION);
    cut.ok().map(|cut| without_spurs(&cut))
}

/// How far apart two points may lie to count as one, in points on the page.
const SPUR: f64 = 1e-5;

/// The contours of `path`, closed, without the straight edges that run back over the edge before
/// them: the contours worked out from shapes that share edges may keep such a spur, which encloses
/// nothing.
fn without_spurs(path: &PathData) -> BezPath {
    let mut out = BezPath::new();
    for sp in &path.subpaths {
        let mut kept: Vec<Side> = Vec::with_capacity(sp.segment_count() + 1);
        for k in 0..sp.segment_count() {
            fold_in(&mut kept, Side { curve: sp.segment(k), straight: sp.segment_is_line(k) });
        }
        if let (false, Some(first), Some(last)) = (sp.closed, sp.anchors.first(), sp.anchors.last()) {
            fold_in(&mut kept, Side::line(last.p, first.p));
        }
        // The last edge of a contour comes before its first one. Each turn takes an edge away.
        while let (Some(first), Some(last)) = (kept.first().copied(), kept.last().copied()) {
            if kept.len() < 2 || folded(&last, &first).is_none() {
                break;
            }
            kept.remove(0);
            fold_in(&mut kept, first);
        }
        if kept.len() < 3 && kept.iter().all(|s| s.straight) {
            continue;
        }
        let Some(first) = kept.first() else { continue };
        out.move_to(first.curve.p0);
        for s in &kept {
            if s.straight {
                out.line_to(s.curve.p3);
            } else {
                out.curve_to(s.curve.p1, s.curve.p2, s.curve.p3);
            }
        }
        out.close_path();
    }
    out
}

/// One edge of a contour.
#[derive(Clone, Copy)]
struct Side {
    curve: CubicBez,
    straight: bool,
}

impl Side {
    fn line(a: Point, b: Point) -> Self {
        Side { curve: CubicBez::new(a, a, b, b), straight: true }
    }
}

/// Add `side` after the edges `kept` of a contour. When it runs back over the last of them, one
/// straight edge from the start of that one to the end of `side` takes the place of both.
fn fold_in(kept: &mut Vec<Side>, mut side: Side) {
    while let Some(last) = kept.last() {
        let Some(joined) = folded(last, &side) else { break };
        side = joined;
        kept.pop();
    }
    if !side.straight || side.curve.p0.distance(side.curve.p3) > SPUR {
        kept.push(side);
    }
}

/// The straight edge that takes the place of `a` and `b`, two edges one after the other, when both
/// are straight and `b` runs back over `a`.
fn folded(a: &Side, b: &Side) -> Option<Side> {
    let (u, v) = (a.curve.p3 - a.curve.p0, b.curve.p3 - b.curve.p0);
    let longest = u.hypot().max(v.hypot());
    (a.straight && b.straight && u.dot(v) < 0.0 && u.cross(v).abs() <= SPUR * longest).then(|| Side::line(a.curve.p0, b.curve.p3))
}

#[cfg(test)]
#[path = "tests_lap.rs"]
mod tests;
