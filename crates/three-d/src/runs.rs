//! Revolve's side as numbered surfaces: one for each run of the profile between corner anchors, then
//! the two cut faces of a partial sweep ([`Revolve::map_runs`]).
//!
//! The order, the seam and the directions are VectorCraft's own. The runs are numbered contour by
//! contour, from a contour's first anchor along the path, so reversing a path reverses them. Each run
//! is laid out flat as wide as the sweep at the run's largest distance from the axis and as high as
//! the run is long. Its left and right edges are where the sweep starts and ends, on the plane of the
//! profile. At each distance from the axis a run keeps its own width there, about the middle of the
//! sweep, so art is never stretched around the axis. Seen from outside the solid the art is not
//! mirrored, and it stands upright on a run that climbs or falls on the page. Art runs on unbroken
//! along a whole run: where another contour crosses a run, so that part of it faces the other way,
//! the longer part reads the right way round.

use std::collections::BTreeMap;

use craft_geom::kurbo::ParamCurveArclen;
use craft_geom::{Anchor, AnchorKind, FillRule, ParamCurve, PathData, Point, Rect, Shape, SubPath};

use crate::{Edge, HoleSearch, PlanarFace, Revolve, SolidSurface, SurfaceKind};

/// How far from the axis every control point of a segment that lies on it may be.
const ON_AXIS: f64 = 1e-9;

/// One run of a profile between corner anchors.
#[derive(Clone, Copy, Debug)]
struct Run {
    /// The contour segment where the run starts.
    start: usize,
    /// Its length along the profile.
    length: f64,
    /// Its largest distance from the axis.
    radius: f64,
}

/// The runs of a profile, numbered from 0.
pub(crate) struct Runs {
    /// For each contour, the run each of its segments lies on; `None` for a segment that sweeps no
    /// surface.
    of: Vec<Vec<Option<usize>>>,
    runs: Vec<Run>,
    /// The sweep in radians.
    sweep: f64,
}

/// The number of segments of `sp`, as the sweep takes them.
pub(crate) fn segments_of(sp: &SubPath) -> usize {
    if sp.closed { sp.anchors.len() } else { sp.anchors.len().saturating_sub(1) }
}

impl Runs {
    /// The runs of `path` swept through `sweep` radians about `axis`. A run starts at each corner
    /// anchor, at an open contour's first anchor, and after a part that lies on the axis, which
    /// sweeps nothing. On a closed contour whose first anchor is smooth, the run across it is the
    /// first one.
    pub(crate) fn of(path: &PathData, axis: f64, sweep: f64) -> Self {
        let mut out = Self { of: Vec::with_capacity(path.subpaths.len()), runs: vec![], sweep };
        for sp in &path.subpaths {
            let on = if sweep > 0.0 { out.contour(sp, axis) } else { vec![None; segments_of(sp)] };
            out.of.push(on);
        }
        out
    }

    fn contour(&mut self, sp: &SubPath, axis: f64) -> Vec<Option<usize>> {
        let corner = |i: usize| sp.anchors.get(i).is_some_and(|a| a.kind == AnchorKind::Corner);
        let mut on = Vec::with_capacity(segments_of(sp));
        let mut current: Option<usize> = None;
        let mut first_at_seam = 0;
        for i in 0..segments_of(sp) {
            let starts_at_corner = corner(i);
            if starts_at_corner {
                current = None;
            }
            let c = sp.segment(i);
            let away = [c.p0, c.p1, c.p2, c.p3].iter().map(|p| (p.x - axis).abs()).fold(0.0, f64::max);
            let length = ParamCurveArclen::arclen(&c, 1e-3);
            let sweeps = away > ON_AXIS && away.is_finite() && length.is_finite();
            if !sweeps {
                current = None;
            } else if length > 0.0 {
                let run = *current.get_or_insert_with(|| {
                    self.runs.push(Run { start: i, length: 0.0, radius: 0.0 });
                    self.runs.len() - 1
                });
                let b = c.bounding_box();
                if let Some(run) = self.runs.get_mut(run) {
                    run.length += length;
                    run.radius = run.radius.max((b.x0 - axis).abs()).max((b.x1 - axis).abs());
                }
            } else if i == first_at_seam && !starts_at_corner {
                first_at_seam += 1;
            }
            on.push(current);
        }
        // Merge across a smooth seam, skipping zero-length segments off the axis.
        if sp.closed
            && !corner(first_at_seam)
            && let (Some(first), Some(last)) = (on.get(first_at_seam).copied().flatten(), current)
            && first != last
            && let Some(end) = self.runs.pop()
        {
            if let Some(run) = self.runs.get_mut(first) {
                run.start = end.start;
                run.length += end.length;
                run.radius = run.radius.max(end.radius);
            }
            on.iter_mut().filter(|r| **r == Some(last)).for_each(|r| *r = Some(first));
        }
        on
    }

    /// Each run laid out flat, in order.
    fn surfaces(&self) -> impl Iterator<Item = SolidSurface> + '_ {
        self.runs.iter().map(|r| SolidSurface { kind: SurfaceKind::Wall, width: self.sweep * r.radius, height: r.length, center: None })
    }

    /// Where the pieces of contour `contour`'s sampled `profile` lie on their runs. `segments` names
    /// the segment each piece was sampled from and `walled` how much of its length walls a hole;
    /// `turn` is positive when the profile runs with the region it sweeps on the side that keeps art
    /// laid out along it unmirrored. The side more than half of a run's length faces decides for the
    /// run, so a profile cut into other pieces is laid out the same way.
    pub(crate) fn layout(&self, contour: usize, profile: &[Point], segments: &[usize], walled: &[f64], turn: f64) -> RunLayout {
        /// What one run's pieces add up to, in order along the run.
        struct Walk {
            length: f64,
            from: f64,
            to: f64,
            walled: f64,
        }
        let of = self.of.get(contour).map_or(&[][..], Vec::as_slice);
        let runs: Vec<Option<usize>> = segments.iter().map(|s| of.get(*s).copied().flatten()).collect();
        let n = runs.len().min(profile.len().saturating_sub(1));
        // On a closed contour the first run may start at one of the last pieces.
        let start =
            runs.iter().find_map(|&i| i).and_then(|i| self.runs.get(i)).and_then(|run| segments.iter().position(|&s| s == run.start)).unwrap_or(0);
        let mut walks: BTreeMap<usize, Walk> = BTreeMap::new();
        let mut along = vec![None; n];
        for k in (0..n).map(|step| (start + step) % n) {
            let (Some(Some(run)), Some(a), Some(b)) = (runs.get(k).copied(), profile.get(k), profile.get(k + 1)) else { continue };
            let piece = a.distance(*b);
            let walk = walks.entry(run).or_insert(Walk { length: 0.0, from: a.y, to: a.y, walled: 0.0 });
            if let Some(slot) = along.get_mut(k) {
                *slot = Some((run, [walk.length, walk.length + piece]));
            }
            walk.length += piece;
            walk.to = b.y;
            walk.walled += walled.get(k).copied().unwrap_or_default();
        }
        let pieces = along
            .into_iter()
            .map(|at| {
                let (index, ends) = at?;
                let (walk, run) = (walks.get(&index)?, self.runs.get(index)?);
                if walk.length <= 0.0 {
                    return None;
                }
                // A run that walls a hole along exactly half of its length faces out, whatever the
                // rounding of its pieces.
                let unmirrored = (turn > 0.0) != (walk.walled > (0.5 + 1e-6) * walk.length);
                let falls = walk.to - walk.from;
                // Whether the flat surface's y runs the way the profile does. It runs down the page,
                // and on a run whose ends are level the way that leaves the art unturned.
                let with = if falls.abs() <= 1e-6 * walk.length { unmirrored } else { falls > 0.0 };
                let scale = run.length / walk.length;
                Some(RunPiece {
                    run: index,
                    middle: self.sweep * run.radius / 2.0,
                    along: ends.map(|s| if with { s * scale } else { run.length - s * scale }),
                    around: if with == unmirrored { 1.0 } else { -1.0 },
                })
            })
            .collect();
        RunLayout { pieces, sweep: self.sweep }
    }
}

/// Where one piece of a profile lies on its run: the run, the x of the run's middle, the y of the
/// piece's ends, and which way x grows against the sweep.
#[derive(Clone, Copy, Debug)]
struct RunPiece {
    run: usize,
    middle: f64,
    along: [f64; 2],
    around: f64,
}

impl RunPiece {
    /// The surface point at angle `angle` of a sweep of `sweep` radians, `r` from the axis, `y` down.
    fn at(&self, sweep: f64, angle: f64, r: f64, y: f64) -> Point {
        Point::new(self.middle + self.around * (sweep / 2.0 - angle) * r, y)
    }
}

/// Where the pieces of one contour's profile lie on their runs ([`Runs::layout`]).
pub(crate) struct RunLayout {
    pieces: Vec<Option<RunPiece>>,
    sweep: f64,
}

impl RunLayout {
    /// The run piece `piece` lies on and where the corners of the quad that its line from `a` to `b`
    /// sweeps between the angles `t0` and `t1` lie on it, in the quad's order: `a` and `b` at `t0`,
    /// then `b` and `a` at `t1`. `None` for a piece that sweeps no surface.
    pub(crate) fn corners(&self, piece: usize, [a, b]: [Point; 2], axis: f64, [t0, t1]: [f64; 2]) -> Option<(usize, [Point; 4])> {
        let p = self.pieces.get(piece).copied().flatten()?;
        let ([ya, yb], (ra, rb)) = (p.along, ((a.x - axis).abs(), (b.x - axis).abs()));
        let at = |angle: f64, r: f64, y: f64| p.at(self.sweep, angle, r, y);
        Some((p.run, [at(t0, ra, ya), at(t0, rb, yb), at(t1, rb, yb), at(t1, ra, ya)]))
    }
}

/// Which way a profile that turns as `turn` says round the region it sweeps lies out unmirrored: the
/// sweep turns the profile toward the viewer about an axis on its left and away about one on its
/// right.
pub(crate) fn unmirrored(turn: f64, edge: Edge) -> f64 {
    if edge == Edge::Left { turn } else { -turn }
}

/// The kinds of the cut faces where the sweep starts and where it ends. The one whose outside shows
/// the profile as it lies on the page is the front.
pub(crate) fn cut_kinds(edge: Edge) -> [PlanarFace; 2] {
    if edge == Edge::Left { [PlanarFace::Back, PlanarFace::Front] } else { [PlanarFace::Front, PlanarFace::Back] }
}

/// The bounds, in the profile's plane, of the region the cut faces of a partial sweep with sanitized
/// options `o` close, as the sweep closes them: what its fill rule fills of the closed contours of
/// `path` together, the parts a closed contour alone goes round, and the area between each open
/// contour and `axis`. `None` for a sweep with no cut faces and for a profile that fills nothing.
pub(crate) fn cut_area(path: &PathData, axis: f64, o: Revolve) -> Option<Rect> {
    if !(o.cap_ends && o.angle > 0.0 && o.angle < 360.0) {
        return None;
    }
    let closed: Vec<SubPath> = path.subpaths.iter().filter(|sp| sp.closed).cloned().collect();
    let rule = if closed.len() < 2 { FillRule::NonZero } else { o.fill_rule };
    let open = path.subpaths.iter().filter(|sp| !sp.closed).filter_map(|sp| filled_bounds(vec![closed_along(sp, axis)?], FillRule::NonZero));
    filled_bounds(closed, rule).into_iter().chain(open).reduce(|a, b| a.union(b))
}

/// Open contour `sp` closed along `axis`, from its last end back to its first. One whose ends meet
/// closes there.
fn closed_along(sp: &SubPath, axis: f64) -> Option<SubPath> {
    let mut anchors: Vec<Anchor> = sp.anchors.iter().copied().collect();
    // The sides that close it are straight.
    let first = anchors.first_mut()?;
    first.h_in = first.p;
    let start = first.p;
    let last = anchors.last_mut()?;
    last.h_out = last.p;
    let end = last.p;
    if start.distance(end) > 1e-10 {
        anchors.extend([Anchor::corner(Point::new(axis, end.y)), Anchor::corner(Point::new(axis, start.y))]);
    }
    Some(SubPath::new(anchors, true))
}

/// The bounds of what `rule` fills of the closed `contours` together; `None` when it fills nothing.
fn filled_bounds(contours: Vec<SubPath>, rule: FillRule) -> Option<Rect> {
    let bounds = |of: &[SubPath]| of.iter().filter_map(enclosed_bounds).reduce(|a, b| a.union(b));
    // Contours that each lie on one line fill nothing together.
    let outer = bounds(&contours)?;
    match craft_pathops::try_unite_all_with(&[(&PathData::new(contours), rule)], 1e-6) {
        Ok(region) => bounds(&region.subpaths),
        // Past the boolean's limits the sweep keeps a contour as it is drawn.
        Err(_) => Some(outer),
    }
}

/// The bounds of closed contour `sp`; `None` when all of it lies on one line.
fn enclosed_bounds(sp: &SubPath) -> Option<Rect> {
    let first = sp.anchors.first()?.p;
    let curves: Vec<_> = (0..segments_of(sp)).map(|i| sp.segment(i)).collect();
    let points: Vec<Point> = curves.iter().flat_map(|c| [c.p0, c.p1, c.p2, c.p3]).collect();
    let bounds = curves.iter().map(|c| c.bounding_box()).reduce(|a, b| a.union(b))?;
    let far = points.iter().copied().max_by(|a, b| a.distance(first).total_cmp(&b.distance(first)))?;
    let line = far - first;
    let wide = line.hypot();
    let encloses = wide > 1e-9 && points.iter().any(|p| (line.cross(*p - first) / wide).abs() > 1e-9);
    (encloses && bounds.is_finite()).then_some(bounds)
}

/// The numbered surfaces of the side Revolve sweeps `path` into with [`Revolve::map_runs`], in order:
/// one [`SurfaceKind::Wall`] for each run of the profile between corner anchors, then for a sweep of
/// less than 360° with [`Revolve::cap_ends`] the cut faces where the sweep starts and ends
/// ([`SurfaceKind::End`], with the center of the closed region in the profile's plane). A part of the
/// profile on the axis is left out. No face is built. Empty for bounds that are not finite.
pub fn revolve_surfaces(path: &PathData, bounds: Rect, options: Revolve) -> Vec<SolidSurface> {
    if !bounds.is_finite() {
        return vec![];
    }
    let o = options.sanitized();
    let axis = crate::revolve_projection(bounds, o).origin.x;
    let mut out: Vec<SolidSurface> = Runs::of(path, axis, o.angle.to_radians()).surfaces().collect();
    if let Some(area) = cut_area(path, axis, o) {
        out.extend(cut_kinds(o.edge).map(|face| SolidSurface {
            kind: SurfaceKind::End(face),
            width: area.width(),
            height: area.height(),
            center: Some(area.center()),
        }));
    }
    out
}

/// Where the point `at` of Revolve's side as one surface ([`crate::SurfaceCell`], from its middle)
/// lies once the side is split into runs: the run's index among [`revolve_surfaces`], and the point's
/// offset from the middle of that run. A point past a sweep edge or an open profile end stays as
/// far past it. The edges of a full turn's side lie inside its runs, and a point past one is as far
/// from that place on the run. On a closed contour the whole side is cut inside a run, so a point past the cut
/// continues on the same run.
/// `None` when the profile sweeps no surface or its holes are too complex to search.
pub fn revolve_split(path: &PathData, bounds: Rect, options: Revolve, at: Point) -> Option<(usize, Point)> {
    if !(bounds.is_finite() && at.x.is_finite() && at.y.is_finite()) {
        return None;
    }
    let o = options.sanitized();
    let (axis, sweep) = (crate::revolve_projection(bounds, o).origin.x, o.angle.to_radians());
    let contour = crate::longest_contour(path, axis)?;
    let sp = path.subpaths.get(contour)?;
    let samples = match o.curve_samples {
        Some(samples) => samples.clamp(1, crate::CURVE_SAMPLES),
        None => crate::revolve_curve_samples([path], o).ok()?,
    };
    let (mut profile, mut segments) = (vec![sp.anchors.first()?.p], vec![]);
    for i in 0..segments_of(sp) {
        let (curve, pieces) = (sp.segment(i), if sp.segment_is_line(i) { 1 } else { samples });
        for k in 1..=pieces {
            profile.push(curve.eval(k as f64 / pieces as f64));
            segments.push(i);
        }
    }
    let turn = crate::turn_of(&profile, sp.closed, axis);
    if sp.closed
        && let Some((k, t)) = crate::ring_cut(&profile, axis)
        && let (Some(a), Some(b), Some(segment)) = (profile.get(k).copied(), profile.get(k + 1).copied(), segments.get(k).copied())
    {
        profile.insert(k + 1, a.lerp(b, t));
        segments.insert(k + 1, segment);
    }
    let mut search = HoleSearch::new(path, o.fill_rule).ok()?;
    // Keep the whole side's sampled edges for its coordinates. The walled lengths account for
    // crossings within each edge when laying out the runs.
    let walled = profile.windows(2).map(|w| search.walled(contour, w[0], w[1])).collect::<Result<Vec<_>, _>>().ok()?;
    let layout = Runs::of(path, axis, sweep).layout(contour, &profile, &segments, &walled, unmirrored(turn, o.edge));
    // The piece whose part of the whole side holds the point, or comes nearest to it.
    let (piece, ends) = crate::along_profile(&profile, axis, sp.closed)
        .into_iter()
        .enumerate()
        .filter(|(k, _)| layout.pieces.get(*k).is_some_and(Option::is_some))
        .map(|(k, [a, b])| (k, [a, b], (a.min(b) - at.y).max(at.y - a.max(b)).max(0.0)))
        .reduce(|best, next| if next.2 < best.2 { next } else { best })
        .map(|(k, ends, _)| (k, ends))?;
    let run = layout.pieces.get(piece).copied().flatten()?;
    let share = if ends[1] == ends[0] { 0.5 } else { (at.y - ends[0]) / (ends[1] - ends[0]) };
    let r = (profile.get(piece)?.lerp(*profile.get(piece + 1)?, share.clamp(0.0, 1.0)).x - axis).abs();
    let middle = crate::surface_middle(sweep, o.edge);
    let y = run.along[0] + (run.along[1] - run.along[0]) * share;
    let height = revolve_surfaces(path, bounds, options).get(run.run)?.height;
    let x = if o.angle < 360.0 {
        run.around * (at.x - (middle - sweep / 2.0) * r)
    } else if r <= ON_AXIS {
        run.around * at.x
    } else {
        // The run's edges are at another angle of the full turn than the whole side's, so a point past
        // one of these is measured from where that edge lies on the run.
        let half = (sweep / 2.0) * r;
        let near = at.x.clamp(-half, half);
        let angle = (middle - near / r).rem_euclid(sweep);
        run.at(sweep, angle, r, y).x - run.middle + run.around * (at.x - near)
    };
    Some((run.run, Point::new(x, y - height / 2.0)))
}
