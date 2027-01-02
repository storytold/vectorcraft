use super::clipped::{clip_inputs, is_masked, lines_of};
use super::lookup::{Face, GAP_SEARCHES, MAPS_BUILT, MERGES_COMPUTED, faces_of, fill_closes, node_outline, outline_snap, shape_builder_shapes};
use super::*;

/// Shape Builder hover hatch colour (neutral grey) and Live Paint highlight red.
pub const HATCH: [u8; 3] = [0x80, 0x80, 0x80];

pub const HIGHLIGHT_RED: [u8; 3] = [0xff, 0x2a, 0x2a];

/// How many Shape Builder maps ([`BuilderMap::of_shapes`]) this thread has built, for tests that
/// count them.
pub fn maps_built() -> usize {
    MAPS_BUILT.with(std::cell::Cell::get)
}

/// How many Shape Builder merges ([`merge_geometry`]) this thread has computed, for tests that
/// count them.
pub fn merges_computed() -> usize {
    MERGES_COMPUTED.with(std::cell::Cell::get)
}

/// How many gap searches this thread has run, for tests that count them.
pub fn gap_searches() -> usize {
    GAP_SEARCHES.with(std::cell::Cell::get)
}

/// The Shape Builder's planar map of a selection.
#[derive(Default)]
pub struct BuilderMap {
    /// The inputs, back → front (see [`po::shape_builder`]).
    pub shapes: Vec<po::Shape>,
    pub regions: Vec<Face>,
    /// Pieces of the open paths that cut regions (see [`BuilderMap::new`]), keyed by input index,
    /// with their bounds.
    pub lines: Vec<(po::Shape, Rect)>,
    /// Pieces of the other inputs' outlines (cut wherever paths meet), keyed by input index, with
    /// their bounds: the edges erasing deletes. Only in a map made `with_edges`.
    pub edges: Vec<(po::Shape, Rect)>,
    /// Input indices of clip groups whose edges are excluded, in paint order.
    pub clip_inputs: Vec<usize>,
    /// The Gap Detection distance the map closes gaps up to (0: off).
    pub gap: f64,
    /// Whether the gap search over `shapes` with `gap` passes its work limit.
    pub gaps_limited: std::sync::OnceLock<bool>,
    /// The exact gap bridges used to build this arrangement, when made by its constructors.
    pub gap_report: Option<po::GapSearchReport>,
    /// The sweep of the filled areas that the map's constructors made it from, which the merges of
    /// its regions reuse. It can take more memory than the rest of the map. It is empty when the
    /// map was made without one that fits `shapes` (as with open paths or closed gaps) or has let
    /// go of it to save memory, and a merge then makes the sweep it needs itself.
    pub filled_sweep: po::FilledSweep,
}

/// Does the gap search that [`po::shape_builder_with_gap`] runs over `shapes` with `gap` pass its
/// work limit ([`po::try_find_gaps`])? The map then closes only some of the gaps up to `gap`.
/// For maps built by their constructors, [`BuilderMap::gaps_limited`] already has this answer.
pub fn gap_search_limited(shapes: &[po::Shape], gap: f64) -> bool {
    let segments: usize = shapes.iter().flat_map(|s| &s.path.subpaths).map(|sp| sp.segment_count()).sum();
    if !(gap.is_finite() && gap > 0.0 && segments <= po::SHAPE_BUILDER_MAX_SEGMENTS) {
        return false;
    }
    GAP_SEARCHES.with(|n| n.set(n.get() + 1));
    po::try_find_gaps(shapes, gap.min(po::SHAPE_BUILDER_MAX_GAP)).is_err()
}

/// What a Shape Builder gesture touches at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Region(usize),
    Line(usize),
    Edge(usize),
}

/// The piece of `pieces` nearest `p` within `tol`, with its distance.
fn piece_near(pieces: &[(po::Shape, Rect)], p: Point, tol: f64) -> Option<(f64, usize)> {
    let mut best: Option<(f64, usize)> = None;
    for (i, (l, b)) in pieces.iter().enumerate() {
        if b.inflate(tol, tol).contains(p)
            && let Some((.., d)) = l.path.nearest(p)
            && d <= tol
            && best.is_none_or(|b| d < b.0)
        {
            best = Some((d, i));
        }
    }
    best
}

impl BuilderMap {
    /// The map of `roots` (sorted back → front), with the leaves the inputs came from; the outline
    /// edges only `with_edges`. With `open_filled_as_closed` (Consider Open Filled Paths as
    /// Closed), a filled open path bounds a region as if an invisible edge closed it; without it,
    /// the path cuts like a line.
    pub fn new<'a>(doc: &'a Document, roots: &[NodeId], with_edges: bool, open_filled_as_closed: bool) -> (Self, Vec<&'a Node>) {
        Self::with_gap(doc, roots, with_edges, open_filled_as_closed, 0.0)
    }

    /// The same arrangement with Gap Detection, using the shared Live Paint gap finder.
    pub fn with_gap<'a>(doc: &'a Document, roots: &[NodeId], with_edges: bool, open_filled_as_closed: bool, gap: f64) -> (Self, Vec<&'a Node>) {
        let (shapes, leaves) = shape_builder_shapes(doc, roots, open_filled_as_closed);
        (Self::of_shapes(shapes, with_edges, gap).without_clip_edges(clip_inputs(doc, &leaves)), leaves)
    }

    /// The map of `shapes` (the inputs, back → front, as [`shape_builder_shapes`] gives them), with
    /// the outline edges only `with_edges`, closing gaps up to `gap`.
    pub fn of_shapes(shapes: Vec<po::Shape>, with_edges: bool, gap: f64) -> Self {
        if shapes.is_empty() {
            return Self::default();
        }
        let made = po::shape_builder_with_sweep(&shapes, with_edges, gap);
        Self::from_arrangement(shapes, gap, made)
    }

    fn from_arrangement(
        shapes: Vec<po::Shape>,
        gap: f64,
        (arr, report, filled_sweep): (po::BuilderArrangement, po::GapSearchReport, po::FilledSweep),
    ) -> Self {
        MAPS_BUILT.with(|n| n.set(n.get() + 1));
        if report.searched {
            GAP_SEARCHES.with(|n| n.set(n.get() + 1));
        }
        let bounded = |pieces: Vec<po::Shape>| {
            pieces
                .into_iter()
                .filter_map(|l| {
                    let b = l.path.bounds()?;
                    Some((l, b))
                })
                .collect()
        };
        // A line keeps its pieces under the outline of a closed path or along a line in front of
        // it, so a merge or an erase removes them as it does the rest of the line. The pieces in
        // front come first, so a hit where pieces lie on each other takes the one in front.
        let lines = arr.lines.into_iter().chain(arr.lines_under).collect();
        Self {
            shapes,
            regions: faces_of(arr.regions),
            lines: bounded(lines),
            edges: bounded(arr.edges),
            clip_inputs: vec![],
            gap,
            gaps_limited: std::sync::OnceLock::from(report.is_limited()),
            gap_report: Some(report),
            filled_sweep,
        }
    }

    /// [`BuilderMap::of_shapes`] for a command, which stops when the gap search passes its work
    /// limit: the search runs first, and past the limit the map holds only `shapes`, with no
    /// regions, lines or edges, and [`BuilderMap::gaps_limited`] is true.
    pub fn checked(shapes: Vec<po::Shape>, with_edges: bool, gap: f64) -> Self {
        if shapes.is_empty() {
            return Self::default();
        }
        match po::try_shape_builder_with_sweep(&shapes, with_edges, gap) {
            Ok(made) => Self::from_arrangement(shapes, gap, made),
            Err(_) => {
                GAP_SEARCHES.with(|n| n.set(n.get() + 1));
                Self { shapes, gap, gaps_limited: std::sync::OnceLock::from(true), ..Default::default() }
            }
        }
    }

    /// Keep clip group outlines in the regions and exclude them from edge hits by sorted input index.
    pub fn without_clip_edges(mut self, clip_inputs: Vec<usize>) -> Self {
        if !clip_inputs.is_empty() {
            self.edges.retain(|(edge, _)| clip_inputs.binary_search(&(edge.key as usize)).is_err());
        }
        self.clip_inputs = clip_inputs;
        self
    }

    /// Whether either search that built this map exceeded its work budget. A manually
    /// assembled map without a recorded result checks its inputs the first time it is asked.
    pub fn gaps_limited(&self) -> bool {
        *self.gaps_limited.get_or_init(|| gap_search_limited(&self.shapes, self.gap))
    }

    /// Reuse the same bridges and the same sweep for faces from this map. A caller asking for a
    /// different gap length retains the independent search behavior.
    pub(super) fn face_merger(&self, gap: f64) -> po::FaceMerger {
        match &self.gap_report {
            Some(report) if gap == self.gap => po::FaceMerger::with_sweep(&self.shapes, report, &self.filled_sweep),
            _ => po::FaceMerger::with_gap(&self.shapes, gap),
        }
    }

    /// Drops the sweep kept for the face merger. The merges stay the same, and each
    /// [`Self::face_merger`] made after this sweeps the shapes again.
    pub(super) fn release_sweep(&mut self) {
        self.filled_sweep = po::FilledSweep::default();
    }

    /// Whether the map holds a sweep for its face merger. The sweep shows it only in its debug text.
    #[cfg(test)]
    pub(super) fn holds_sweep(&self) -> bool {
        format!("{:?}", self.filled_sweep) != format!("{:?}", po::FilledSweep::default())
    }

    /// The region containing `p`.
    pub fn region_at(&self, p: Point) -> Option<usize> {
        self.regions.iter().position(|(_, bp, b)| b.contains(p) && bp.winding(p) != 0)
    }

    /// The regions a rectangular marquee from `from` (where the drag started) to `to` touches: each
    /// region whose outline crosses the rectangle or has an anchor inside it, and the region the
    /// whole rectangle lies in. Of those, the region under `from` comes first, then the one under
    /// `to`, then the others in map order. A marquee of no size touches the region under `from`.
    pub fn regions_in_marquee(&self, from: Point, to: Point) -> Vec<usize> {
        let r = Rect::from_points(from, to);
        if r.width() <= 0.0 && r.height() <= 0.0 {
            return self.region_at(from).into_iter().collect();
        }
        let c = r.center();
        let touches = |(reg, bp, b): &Face| (b.contains(c) && bp.winding(c) != 0) || craft_geom::hit::intersects_rect(&reg.path, r);
        let mut out: Vec<usize> = self.regions.iter().enumerate().filter(|(_, f)| touches(f)).map(|(i, _)| i).collect();
        for p in [to, from] {
            if let Some(k) = self.region_at(p).and_then(|i| out.iter().position(|&j| j == i)) {
                let i = out.remove(k);
                out.insert(0, i);
            }
        }
        out
    }

    /// What a gesture at `p` touches: with `piece_tol` (erasing), the line piece or edge that
    /// close, else the region under it.
    pub fn hit(&self, p: Point, piece_tol: Option<f64>) -> Option<Hit> {
        self.piece_hit(p, piece_tol).or_else(|| self.region_at(p).map(Hit::Region))
    }

    /// The line piece or edge within `piece_tol` of `p` that [`Self::hit`] gives (None without
    /// `piece_tol`). Where a line lies under an edge, the one in front is hit.
    fn piece_hit(&self, p: Point, piece_tol: Option<f64>) -> Option<Hit> {
        let key = |pieces: &[(po::Shape, Rect)], i: usize| pieces.get(i).map(|(s, _)| s.key);
        piece_tol.and_then(|t| match (piece_near(&self.lines, p, t), piece_near(&self.edges, p, t)) {
            (Some(l), Some(e)) if e.0 < l.0 - 1e-6 * t || (e.0 <= l.0 + 1e-6 * t && key(&self.edges, e.1) > key(&self.lines, l.1)) => {
                Some(Hit::Edge(e.1))
            }
            (Some(l), _) => Some(Hit::Line(l.1)),
            (None, e) => e.map(|e| Hit::Edge(e.1)),
        })
    }

    /// The stroke a click at `p` splits with In Merge Mode, Clicking Stroke Splits the Path: the
    /// line piece or edge nearest `p` within `tol` (as [`BuilderMap::hit`] finds it), from the
    /// anchor or crossing point before `p` to the one after it on the path it lies on. `outlines`
    /// are the inputs' outlines as they are drawn (a filled open path without the edge that closes
    /// it in the map). Returns the input's index and the run, going the way the path goes; None
    /// when no piece is that close, when the run is not on the outline as drawn, when it would be a
    /// whole closed subpath, when it is too short to cut out (see [`po::cut_out`]), or when it is
    /// all of the path (a lone line) or leaves no more of it than [`outline_snap`], which leaves
    /// nothing to split off.
    pub fn stroke_at(&self, outlines: &[PathData], p: Point, tol: f64) -> Option<(usize, SubPath)> {
        use kurbo::ParamCurve as _;
        let piece = match self.hit(p, Some(tol))? {
            Hit::Line(i) => self.lines.get(i),
            Hit::Edge(i) => self.edges.get(i),
            Hit::Region(_) => None,
        }?;
        let i = piece.0.key as usize;
        let drawn = outlines.get(i)?;
        let stops: Vec<Point> = drawn.anchors().map(|(.., a)| a.p).collect();
        let snap = outline_snap(drawn);
        let mut run = po::run_around(piece.0.path.subpaths.first()?, &stops, p, snap)?;
        let n = run.segment_count();
        if n == 0 {
            return None;
        }
        let mid = run.segment(n / 2).eval(0.5);
        drawn.nearest(mid).filter(|n| n.4 <= snap)?;
        // A run that cannot be cut out, or that is all of the path (such as a lone line) or all
        // but a speck of it, leaves nothing to split off.
        if !po::cut_out(drawn, &run, false, snap).is_some_and(|rest| rest.length() > snap) {
            return None;
        }
        // Reverse the run when the path's parameter goes down along it.
        let seg = run.segment(n / 2);
        if let (Some(a), Some(b)) = (drawn.nearest(seg.eval(0.25)), drawn.nearest(seg.eval(0.75)))
            && a.0 == b.0
            && (b.1 as f64 + b.2) < (a.1 as f64 + a.2)
        {
            run.reverse();
        }
        Some((i, run))
    }

    /// What a Shape Builder gesture at `p` touches: [`Self::hit`], except that while erasing, a
    /// point in a region that is no more than `2 * piece_tol` across there (see
    /// [`Self::narrow_at`]) touches the region and not the line piece or edge beside it.
    pub fn builder_hit(&self, p: Point, piece_tol: Option<f64>) -> Option<Hit> {
        match (piece_tol, self.piece_hit(p, piece_tol)) {
            (Some(tol), Some(piece)) => Some(match self.region_at(p) {
                Some(r) if self.narrow_at(r, p, tol) => Hit::Region(r),
                _ => piece,
            }),
            (_, piece) => piece.or_else(|| self.region_at(p).map(Hit::Region)),
        }
    }

    /// Is region `r` no more than `2 * tol` across at `p`, measured from a point of its outline
    /// within `tol` of `p`, through `p`, to its outline on the other side? Every point on that line
    /// is then within `tol` of the outline. The points tried are the point of the outline nearest
    /// `p` and each point of a segment where the segment is square to the line to `p`, so a
    /// point near the end of a thin bar measures across the bar from its sides as well as along it
    /// from the end, and splitting a segment in two does not change the answer. False when `p` is
    /// on the outline or more than `tol` from it.
    fn narrow_at(&self, r: usize, p: Point, tol: f64) -> bool {
        use kurbo::{ParamCurve as _, ParamCurveNearest as _};
        let Some((_, bp, _)) = self.regions.get(r) else { return false };
        // Each segment with the parameter, point and distance of its point nearest `p`.
        let near: Vec<(kurbo::PathSeg, f64, Point, f64)> = bp
            .segments()
            .map(|seg| {
                let n = seg.nearest(p, 1e-6);
                (seg, n.t, seg.eval(n.t), n.distance_sq.sqrt())
            })
            .collect();
        if !near.iter().all(|&(.., d)| d.is_finite() && d > 1e-9) {
            return false;
        }
        let closest = near.iter().map(|&(.., d)| d).fold(f64::INFINITY, f64::min);
        // A line from `p` no longer than `2 * tol` only meets segments that close to `p`.
        let reach: Vec<kurbo::PathSeg> = near.iter().filter(|&&(.., d)| d <= 2.0 * tol).map(|&(seg, ..)| seg).collect();
        // A segment's end is its nearest point when the segment turns away from `p` or stops
        // short of the point square to it; there, only the nearest point of all the outline and
        // an end where the segment is square to the line to `p` count.
        let square = |seg: kurbo::PathSeg, t: f64, n: Point| {
            use kurbo::ParamCurveDeriv as _;
            let dir = match seg {
                kurbo::PathSeg::Line(l) => l.p1 - l.p0,
                kurbo::PathSeg::Quad(q) => q.deriv().eval(t).to_vec2(),
                kurbo::PathSeg::Cubic(c) => c.deriv().eval(t).to_vec2(),
            };
            let v = p - n;
            dir.hypot() > 1e-12 && dir.dot(v).abs() <= 1e-6 * dir.hypot() * v.hypot()
        };
        let from =
            |&&(seg, t, n, d): &&(kurbo::PathSeg, f64, Point, f64)| d <= tol && (d == closest || (t > 1e-9 && t < 1.0 - 1e-9) || square(seg, t, n));
        near.iter().filter(from).any(|&(_, _, n, d)| {
            let line = kurbo::Line::new(p, p + (p - n) * ((2.0 * tol - d) / d));
            reach.iter().any(|seg| seg.intersect_line(line).iter().any(|x| x.line_t > 1e-9 && x.line_t <= 1.0))
        })
    }

    /// What a gesture along the polyline `pts` touches, in order: [`Self::hit`] at each vertex and
    /// at the points [`Self::probes`] picks between them, so it touches every region it crosses,
    /// however narrow.
    pub fn hits_along(&self, pts: &[Point], piece_tol: Option<f64>) -> Touched {
        self.along(pts, piece_tol, Self::hit)
    }

    /// What a Shape Builder gesture along the polyline `pts` touches: [`Self::hits_along`] with
    /// [`Self::builder_hit`], so an erasing gesture also touches each region it goes into where the
    /// region is no more than `2 * piece_tol` across.
    pub fn builder_hits_along(&self, pts: &[Point], piece_tol: Option<f64>) -> Touched {
        self.along(pts, piece_tol, Self::builder_hit)
    }

    fn along(&self, pts: &[Point], piece_tol: Option<f64>, hit: fn(&Self, Point, Option<f64>) -> Option<Hit>) -> Touched {
        let mut touched = Touched::default();
        let mut last: Option<Point> = None;
        for &p in pts {
            if let Some(a) = last {
                for q in self.probes(a, p, piece_tol) {
                    touched.add(hit(self, q, piece_tol));
                }
            }
            touched.add(hit(self, p, piece_tol));
            last = Some(p);
        }
        touched
    }

    /// The points strictly between `a` and `b`, in order, that [`Self::hits_along`] tests: the
    /// middle of each stretch between two places where the segment crosses a region's outline, and
    /// with `piece_tol` (erasing) those crossings, the places where it crosses a line piece or an
    /// edge, and points `piece_tol / 2` apart (at most 4,000 per segment), so the line pieces and
    /// edges the segment crosses or passes close to are touched too.
    fn probes(&self, a: Point, b: Point, piece_tol: Option<f64>) -> Vec<Point> {
        let len = a.distance(b);
        if !(len.is_finite() && len > 0.0) {
            return vec![];
        }
        let line = kurbo::Line::new(a, b);
        let lb = Rect::from_points(a, b);
        let mut cross: Vec<f64> = vec![];
        for (_, bp, rb) in &self.regions {
            if rb.x0 > lb.x1 || rb.x1 < lb.x0 || rb.y0 > lb.y1 || rb.y1 < lb.y0 {
                continue;
            }
            for seg in bp.segments() {
                cross.extend(seg.intersect_line(line).iter().map(|x| x.line_t));
            }
        }
        cross.retain(|t| t.is_finite() && *t > 0.0 && *t < 1.0);
        cross.sort_by(f64::total_cmp);
        // Crossings closer than this along the segment are one place.
        let gap = 1e-9 / len;
        let mut ts: Vec<f64> = vec![];
        let mut from = 0.0;
        for &t in cross.iter().chain([1.0].iter()) {
            if t - from > gap {
                ts.push((from + t) / 2.0);
                from = t;
            }
        }
        if let Some(tol) = piece_tol {
            ts.extend(cross.iter().copied());
            for (piece, pb) in self.lines.iter().chain(&self.edges) {
                if pb.x0 > lb.x1 || pb.x1 < lb.x0 || pb.y0 > lb.y1 || pb.y1 < lb.y0 {
                    continue;
                }
                for seg in piece.path.to_bezpath().segments() {
                    ts.extend(seg.intersect_line(line).iter().map(|x| x.line_t).filter(|t| t.is_finite() && *t > 0.0 && *t < 1.0));
                }
            }
            ts.extend(tolerance_steps(len, tol));
            ts.sort_by(f64::total_cmp);
        }
        ts.into_iter().map(|t| a.lerp(b, t)).collect()
    }

    /// The regions just either side of the middle of `piece` (None: outside every region).
    pub fn sides(&self, piece: &po::Shape) -> [Option<usize>; 2] {
        let Some(sp) = piece.path.subpaths.first() else { return [None; 2] };
        let n = sp.segment_count();
        if n == 0 {
            return [None; 2];
        }
        let c = sp.segment(n / 2);
        use kurbo::{ParamCurve as _, ParamCurveDeriv as _};
        let (m, d) = (c.eval(0.5), c.deriv().eval(0.5).to_vec2());
        let len = d.hypot();
        if !(len.is_finite() && len > 0.0) {
            return [None; 2];
        }
        // A little to each side: inside the faces next to it, which share it exactly.
        let off = d.turn_90() * (0.05f64.min(0.05 * c.p0.distance(c.p3)).max(1e-6) / len);
        [m + off, m - off].map(|q| self.region_at(q))
    }

    /// Does line piece `i` run between two different regions of `regions` (an edge that merging or
    /// deleting them removes)? A piece with the same region on both sides, such as the end of a
    /// line inside a shape, bounds nothing and stays.
    pub fn line_between(&self, i: usize, regions: &[usize]) -> bool {
        self.lines.get(i).is_some_and(|(l, _)| matches!(self.sides(l), [Some(a), Some(b)] if a != b && regions.contains(&a) && regions.contains(&b)))
    }

    /// The edges `touched` deletes: those that bound none of its regions (deleting a region takes
    /// its edges with it, so an erase drag that crosses an edge into a region deletes the region).
    pub fn erased_edges(&self, touched: &Touched) -> Vec<usize> {
        let bounds_one = |(e, _): &(po::Shape, Rect)| self.sides(e).iter().any(|r| r.is_some_and(|r| touched.regions.contains(&r)));
        touched.edges.iter().copied().filter(|&k| self.edges.get(k).is_some_and(|e| !bounds_one(e))).collect()
    }

    /// What `shapeBuilder.merge` touches: the regions the marquee from `marquee.0` to `marquee.1`
    /// reaches, then what the drag along `pts` touches ([`Self::builder_hits_along`]), and the
    /// edges that deletes ([`Self::erased_edges`]).
    pub fn merge_touched(&self, pts: &[Point], marquee: Option<(Point, Point)>, piece_tol: Option<f64>) -> Touched {
        let mut touched = Touched { regions: marquee.map(|(a, b)| self.regions_in_marquee(a, b)).unwrap_or_default(), ..Default::default() };
        touched.extend(&self.builder_hits_along(pts, piece_tol));
        touched.edges = self.erased_edges(&touched);
        touched
    }
}

/// What a merge needs of each input besides the map: its outline as drawn ([`merge_inputs`]) and
/// whether its fill closes its open subpaths (Consider Open Filled Paths as Closed, and a fill row
/// that draws there, [`fill_closes`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MergeInput {
    pub outline: Option<PathData>,
    pub fill_closes: bool,
}

/// The [`MergeInput`] of each of `leaves`, the objects of `doc` that `shapes` came from
/// ([`shape_builder_shapes`]). A clip group, and an object that a clipping mask around it cuts, has
/// the outline of its shape: what the masks show of it.
pub fn merge_inputs(doc: &Document, leaves: &[&Node], shapes: &[po::Shape], open_filled_as_closed: bool) -> Vec<MergeInput> {
    // Closing an open subpath as its fill does keeps its anchors but for the handles past its ends, and
    // cutting it to a mask does not.
    let same = |a: &PathData, b: &PathData| {
        let alike = |a: &SubPath, b: &SubPath| a.anchors == b.anchors || !a.closed && a.closed_for_fill() == *b;
        a.subpaths.len() == b.subpaths.len() && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| alike(a, b))
    };
    let lines = lines_of(doc, leaves);
    leaves
        .iter()
        .zip(shapes)
        .zip(&lines)
        .map(|((l, s), line)| MergeInput {
            outline: node_outline(l).map(|o| o.0).filter(|o| !is_masked(doc, line) || same(o, &s.path)).or_else(|| Some(s.path.clone())),
            fill_closes: open_filled_as_closed && !is_clip_input(doc, l) && fill_closes(doc, l),
        })
        .collect()
}

/// What is left of an input a merge or a delete changes: its faces not touched, united except
/// across its own edges (`united`), or its own outline, with the deleted edges cut out of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rest {
    pub path: PathData,
    pub united: bool,
    /// Open contours left out of the planar map, kept with the input's fill rule.
    pub fallback_open: PathData,
}

/// The new shapes of a Shape Builder merge or delete ([`merge_geometry`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeGeometry {
    /// The union of the touched regions (empty when none is touched).
    pub union: PathData,
    /// For each closed input, what goes in its place when the gesture changes it.
    pub rests: Vec<Option<Rest>>,
    /// Whether a rest loses its own edges at the winding level limit.
    pub winding_limited: bool,
}

/// The new shapes of a gesture over `map` that touched `touched`, closing gaps up to `gap`: the
/// union of the touched regions, and for each closed input that has a touched region or a deleted
/// edge, what is left of it. An input a touched region covers keeps its other faces, united (they
/// share their edges with the merged faces exactly, where subtracting the merged shape left
/// slivers of the outline along them, #569; a sliver goes in only where the input covers it and
/// the merged shape does not take it in) except across its own edges ([`by_winding`]); then each
/// deleted edge is cut out of it. Inputs with pieces of open paths (`map.lines`) are left to the
/// caller.
pub fn merge_geometry(map: &BuilderMap, touched: &Touched, gap: f64, inputs: &[MergeInput]) -> MergeGeometry {
    MERGES_COMPUTED.with(|n| n.set(n.get() + 1));
    let cuts: Vec<&SubPath> = touched.edges.iter().filter_map(|&k| map.edges.get(k)?.0.path.subpaths.first()).collect();
    let picked: Vec<&po::Region> = touched.regions.iter().filter_map(|&i| map.regions.get(i).map(|r| &r.0)).collect();
    let faces = map.face_merger(gap);
    let union = if picked.is_empty() { PathData::default() } else { faces.merge(&picked) };
    let mut winding_limited = false;
    let rests = map
        .shapes
        .iter()
        .enumerate()
        .map(|(i, sh)| {
            let input = inputs.get(i)?;
            let in_union = picked.iter().any(|r| r.sources.contains(&i));
            let cuts = if map.clip_inputs.binary_search(&i).is_ok() { &[][..] } else { cuts.as_slice() };
            let has_line_pieces = map.lines.iter().any(|(line, _)| line.key == i as u64);
            if (has_line_pieces && !sh.path.subpaths.iter().any(|sp| sp.closed)) || (!in_union && cuts.is_empty()) {
                return None;
            }
            let mut parts: Vec<PathData> = if in_union {
                let kept: Vec<&po::Region> = map
                    .regions
                    .iter()
                    .enumerate()
                    .filter(|(k, (r, ..))| r.sources.contains(&i) && !touched.regions.contains(k))
                    .map(|(_, (r, ..))| r)
                    .collect();
                let (groups, limited) = by_winding(sh, &kept);
                winding_limited |= limited;
                // One union alone keeps the way round it comes back.
                let one = groups.len() == 1;
                groups
                    .into_iter()
                    .map(|(count, group)| {
                        let path = faces.merge_rest(i, &group, &picked);
                        if one { path } else { turned(path, count) }
                    })
                    .collect()
            } else {
                let mut outline = input.outline.clone().unwrap_or_else(|| sh.path.clone());
                if has_line_pieces {
                    // The caller retains separately tracked open pieces.
                    outline.subpaths.retain(|sp| sp.closed || input.fill_closes && po::encloses_area(sp));
                }
                vec![outline]
            };
            let mut fallback_open = if in_union && !has_line_pieces {
                // Without split line pieces, keep open contours separate from the NonZero faces.
                let drawn = input.outline.as_ref().unwrap_or(&sh.path);
                PathData::new(
                    sh.path
                        .subpaths
                        .iter()
                        .enumerate()
                        .filter(|(_, sp)| !sp.closed)
                        .map(|(k, sp)| drawn.subpaths.get(k).filter(|s| !s.closed).unwrap_or(sp).clone())
                        .collect(),
                )
            } else {
                PathData::default()
            };
            // Edges come back from the planar map within a few hundredths of the outlines they
            // follow, whatever else is selected.
            let cut_tol = outline_snap(&sh.path);
            let mut cut = false;
            // An edge can be on the outline of several unions, and is cut out of each.
            for part in parts.iter_mut().chain(std::iter::once(&mut fallback_open)) {
                for piece in cuts {
                    if let Some(r) = po::cut_out(part, piece, input.fill_closes, cut_tol) {
                        *part = r;
                        cut = true;
                    }
                }
            }
            let path = PathData::new(parts.into_iter().flat_map(|p| p.subpaths).collect());
            (in_union || cut).then_some(Rest { path, united: in_union, fallback_open })
        })
        .collect();
    MergeGeometry { union, rests, winding_limited }
}

/// The limit on unions of the faces an input keeps, with one extra allowed to keep both winding
/// directions ([`by_winding`]).
pub(super) const MAX_LEVELS: usize = 256;

/// `faces`, faces of input `shape`, by how many times its outline winds round each: for each
/// count found, the faces it winds round that many times or more that way round (negative counts
/// are the other way), from the nearest to 0 out. Crossing one of the input's own edges changes
/// the count, so the outline of each group's union runs along the input's edges between its faces,
/// such as where its outline crosses itself (#12847), and not along other inputs' edges. The
/// unions lie over each other, all turning the way their count says ([`turned`]), so that the
/// remnant winds round its faces as differently as the input did, and the next gesture finds them
/// divided by the same edges. The edge that closes a filled open path counts as one of its edges,
/// as it does round the outside of its faces. A face with no count goes with those nearest to 0.
/// Only closed subpaths contribute to the winding counts.
/// Each group merges over the whole map, so only the first [`MAX_LEVELS`] levels are kept, plus
/// the first level in either direction if needed to cover every face. The second result says
/// whether any levels are dropped.
pub(super) fn by_winding<'a>(shape: &po::Shape, faces: &[&'a po::Region]) -> (Vec<(i32, Vec<&'a po::Region>)>, bool) {
    let points: Vec<Option<Point>> = faces.iter().map(|f| po::interior_point(&f.path)).collect();
    let mut closed = BezPath::new();
    for sp in shape.path.subpaths.iter().filter(|sp| sp.closed) {
        sp.to_bezpath_into(&mut closed);
    }
    let counts: Vec<Option<i32>> = windings(&closed, &points).into_iter().map(|w| w.filter(|w| *w != 0)).collect();
    let mut levels: Vec<i32> = counts.iter().flatten().copied().collect();
    levels.sort_unstable_by_key(|w| (w.abs(), -w));
    levels.dedup();
    // The first each way round stays, so that every face is in a group.
    let (mut seen, mut met) = (0, [false; 2]);
    levels.retain(|w| {
        seen += 1;
        !std::mem::replace(&mut met[usize::from(*w > 0)], true) || seen <= MAX_LEVELS
    });
    let limited = levels.len() < seen;
    let nearest = levels.first().copied().unwrap_or(1);
    let counts: Vec<i32> = counts.into_iter().map(|w| w.unwrap_or(nearest)).collect();
    if levels.is_empty() && !faces.is_empty() {
        levels.push(nearest);
    }
    let in_level = |w: i32, level: i32| w.signum() == level.signum() && w.abs() >= level.abs();
    let groups =
        levels.into_iter().map(|level| (level, faces.iter().zip(&counts).filter(|(_, w)| in_level(**w, level)).map(|(f, _)| *f).collect())).collect();
    (groups, limited)
}

/// How many times `path` winds round each of `points`, summed over its contours. Each closed
/// contour tests the smaller of the points in its x and y ranges, and each open contour tests
/// the points in its y range. A sweep measures the points inside those bounds against the
/// contour's segments level with them.
pub(super) fn windings(path: &BezPath, points: &[Option<Point>]) -> Vec<Option<i32>> {
    use kurbo::{ParamCurve as _, PathEl};
    let mut counts: Vec<_> = points.iter().map(|p| p.map(|_| 0)).collect();
    let mut by_y: Vec<(usize, Point)> = points.iter().enumerate().filter_map(|(i, p)| Some((i, (*p)?))).collect();
    // Non-finite coordinates cannot be searched by bounds.
    let finite_path = path.is_finite();
    by_y.retain(|(i, p)| {
        let finite = finite_path && p.is_finite();
        if !finite {
            #[cfg(test)]
            WINDING_SEGMENTS.with(|n| n.set(n.get() + path.segments().count()));
            counts[*i] = Some(path.winding(*p));
        }
        finite
    });
    if by_y.is_empty() {
        return counts;
    }
    by_y.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    let mut by_x = by_y.clone();
    by_x.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    for contour in path.elements().chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_))) {
        let mut segments: Vec<_> = kurbo::segments(contour.iter().copied()).map(|s| (s.bounding_box(), s)).collect();
        let Some(((first_bounds, first), (_, last))) = segments.first().zip(segments.last()) else { continue };
        let closed = first.start() == last.end();
        let bounds = segments.iter().fold(*first_bounds, |bounds, (b, _)| bounds.union(*b));
        // Open contours can have nonzero winding outside their x bounds.
        let ys = &by_y[by_y.partition_point(|(_, p)| p.y < bounds.y0)..];
        let ys = &ys[..ys.partition_point(|(_, p)| p.y <= bounds.y1)];
        let mut candidates = ys;
        let mut x_order = false;
        if closed {
            let xs = &by_x[by_x.partition_point(|(_, p)| p.x < bounds.x0)..];
            let xs = &xs[..xs.partition_point(|(_, p)| p.x <= bounds.x1)];
            if xs.len() < ys.len() {
                candidates = xs;
                x_order = true;
            }
        }
        #[cfg(test)]
        WINDING_SEGMENTS.with(|n| n.set(n.get() + candidates.len()));
        let mut candidates: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|(_, p)| bounds.y0 <= p.y && p.y <= bounds.y1 && (!closed || (bounds.x0 <= p.x && p.x <= bounds.x1)))
            .collect();
        if x_order {
            candidates.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        }
        segments.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0));
        let mut segments = segments.into_iter().peekable();
        let mut level = vec![];
        for (i, p) in candidates {
            while let Some((b, s)) = segments.next_if(|(b, _)| b.y0 <= p.y) {
                level.push((b, s));
            }
            #[cfg(test)]
            WINDING_SEGMENTS.with(|n| n.set(n.get() + level.len()));
            level.retain(|(b, _)| b.y1 >= p.y);
            let winding = BezPath::from_path_segments(level.iter().map(|(_, s)| *s)).winding(p);
            counts[i] = counts[i].map(|w| w + winding);
        }
    }
    counts
}

/// `path`, the outline of a union, turning the way that winds round its inside `count` times the
/// same sign.
fn turned(mut path: PathData, count: i32) -> PathData {
    if path.to_bezpath().area() * f64::from(count) < 0.0 {
        path.reverse();
    }
    path
}

/// The regions, line pieces and edges a Shape Builder gesture has touched, in the order touched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Touched {
    pub regions: Vec<usize>,
    pub lines: Vec<usize>,
    pub edges: Vec<usize>,
}

impl Touched {
    pub fn add(&mut self, hit: Option<Hit>) {
        let (list, i) = match hit {
            Some(Hit::Region(i)) => (&mut self.regions, i),
            Some(Hit::Line(i)) => (&mut self.lines, i),
            Some(Hit::Edge(i)) => (&mut self.edges, i),
            None => return,
        };
        if !list.contains(&i) {
            list.push(i);
        }
    }

    /// Adds what `other` touched, in its order.
    pub fn extend(&mut self, other: &Touched) {
        let regions = other.regions.iter().map(|&i| Hit::Region(i));
        for hit in regions.chain(other.lines.iter().map(|&i| Hit::Line(i))).chain(other.edges.iter().map(|&i| Hit::Edge(i))) {
            self.add(Some(hit));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty() && self.lines.is_empty() && self.edges.is_empty()
    }
}

/// Selected roots sorted back → front in document order.
pub fn sorted_roots(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut v: Vec<(Vec<usize>, NodeId)> = ids.iter().filter_map(|id| doc.index_path(*id).map(|p| (p, *id))).collect();
    v.sort();
    v.dedup_by(|a, b| a.1 == b.1);
    v.into_iter().map(|(_, id)| id).collect()
}

/// [`whole_roots`] for the Shape Builder, which replaces the objects: a path of a compound path in
/// which any path is hidden, locked, or on a locked artboard is left out, as `shapeBuilder.merge` and
/// `shapeBuilder.regions` leave it out.
pub(super) fn builder_roots(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let editable = std::cell::LazyCell::new(|| doc.editable());
    let paths = doc.index_paths(ids.iter().copied());
    let mut whole: std::collections::HashMap<&[usize], bool> = std::collections::HashMap::new();
    let taken: Vec<NodeId> = paths
        .iter()
        .filter(|(_, path)| {
            let Some((_, up)) = path.split_last() else { return true };
            *whole.entry(up).or_insert_with(|| match doc.node_at(up).map(|n| &n.kind) {
                Some(NodeKind::Compound { children, .. }) => children.iter().all(|c| (*editable)(c.id)),
                _ => true,
            })
        })
        .map(|(id, _)| *id)
        .collect();
    whole_roots(doc, &taken)
}

/// The objects `livePaint.fill` makes a Live Paint group from when it gets `ids`, back → front. Layers
/// are left out, a path of a compound path stands for the compound path, and an object inside another
/// one of them is left out.
pub(super) fn whole_roots(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let paths = doc.index_paths(ids.iter().copied());
    let mut placed: Vec<(&[usize], NodeId)> = paths
        .iter()
        .filter(|(_, path)| doc.node_at(path).is_some_and(|n| !n.is_layer()))
        .map(|(id, path)| match path.split_last().and_then(|(_, up)| Some((up, doc.node_at(up)?))) {
            Some((up, n)) if matches!(n.kind, NodeKind::Compound { .. }) => (up, n.id),
            _ => (path.as_slice(), *id),
        })
        .collect();
    placed.sort_unstable();
    let mut roots: Vec<(&[usize], NodeId)> = vec![];
    for (path, id) in placed {
        // In tree order, what an object holds comes right after it.
        if roots.last().is_none_or(|(held, _)| !path.starts_with(held)) {
            roots.push((path, id));
        }
    }
    roots.into_iter().map(|(_, id)| id).collect()
}

/// The places along a line `len` long, as fractions of it, that divide it into steps of `piece_tol / 2` or
/// less, at most 4,000 of them, without its ends: where [`BuilderMap::hits_along`] tests for pieces close by.
pub fn tolerance_steps(len: f64, piece_tol: f64) -> impl Iterator<Item = f64> {
    let n = (wanted_steps(len, piece_tol) as usize).min(MAX_TOLERANCE_STEPS);
    (1..n).map(move |k| k as f64 / n as f64)
}

/// Whether a line `len` long is too long for [`tolerance_steps`] to divide it as finely as `piece_tol` asks,
/// so a piece within the tolerance can lie between two of its places.
pub fn steps_are_coarse(len: f64, piece_tol: f64) -> bool {
    wanted_steps(len, piece_tol) > MAX_TOLERANCE_STEPS as f64
}

/// The most steps that [`tolerance_steps`] divides a line into.
const MAX_TOLERANCE_STEPS: usize = 4000;

/// How many steps of `piece_tol / 2` or less a line `len` long takes.
fn wanted_steps(len: f64, piece_tol: f64) -> f64 {
    (len / (piece_tol / 2.0).max(1e-3)).ceil()
}

/// Sample points along a polyline every `step` units (always including the vertices).
pub fn sample_polyline(pts: &[Point], step: f64) -> Vec<Point> {
    let mut out = vec![];
    let step = step.max(1e-3);
    for (i, &p) in pts.iter().enumerate() {
        if i > 0 {
            let a = pts[i - 1];
            let n = ((a.distance(p) / step).ceil() as usize).min(4000);
            for k in 1..n {
                out.push(a.lerp(p, k as f64 / n as f64));
            }
        }
        out.push(p);
    }
    out
}

#[cfg(test)]
thread_local! {
    /// The edges [`hatch`] has tested against a scanline on this thread.
    pub(super) static HATCH_EDGE_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The candidate points and active segments [`windings`] examines on this thread.
    pub(super) static WINDING_SEGMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A region's edges in [`hatch`]'s rotated space, met in order of rising scanline. Each line tests
/// only the edges that span it, and the edges with a NaN or infinite end height.
pub(super) struct EdgeSweep {
    /// The edges with finite, unequal end heights, by lower end.
    edges: Vec<(Point, Point)>,
    /// How many of `edges` have reached the active list.
    next: usize,
    /// The edges whose lower end is at or below the last line and whose upper end is above it.
    active: Vec<(Point, Point)>,
    /// The edges with a NaN or infinite end height.
    loose: Vec<(Point, Point)>,
}

impl EdgeSweep {
    pub(super) fn new(mut edges: Vec<(Point, Point)>) -> Self {
        let mut loose = vec![];
        edges.retain(|&(a, c)| {
            let finite = a.y.is_finite() && c.y.is_finite();
            if !finite {
                loose.push((a, c));
            }
            // An edge with equal end heights never crosses a scanline.
            finite && a.y != c.y
        });
        edges.sort_unstable_by(|(a, c), (b, d)| a.y.min(c.y).total_cmp(&b.y.min(d.y)));
        EdgeSweep { edges, next: 0, active: vec![], loose }
    }

    /// Pushes the x of each edge crossing the scanline at `y` onto `xs`, in no particular order.
    /// `y` is not NaN and never decreases from one call to the next.
    pub(super) fn crossings(&mut self, y: f64, xs: &mut Vec<f64>) {
        while let Some(&(a, c)) = self.edges.get(self.next).filter(|(a, c)| a.y.min(c.y) <= y) {
            self.active.push((a, c));
            self.next += 1;
        }
        self.active.retain(|(a, c)| a.y.max(c.y) > y);
        #[cfg(test)]
        HATCH_EDGE_TESTS.with(|n| n.set(n.get() + self.active.len() + self.loose.len()));
        for (a, c) in self.active.iter().chain(&self.loose) {
            if (a.y <= y) != (c.y <= y) {
                xs.push(a.x + (y - a.y) / (c.y - a.y) * (c.x - a.x));
            }
        }
    }
}

/// Diagonal hatch lines filling `path` (the Shape Builder's grey mesh highlight), `gap` apart.
pub fn hatch(path: &BezPath, gap: f64) -> BezPath {
    let mut out = BezPath::new();
    let b = path.bounding_box();
    if b.width() <= 0.0 || b.height() <= 0.0 {
        return out;
    }
    // Rotate by -45° so the hatch lines become horizontal scanlines.
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let rot = |p: Point| Point::new((p.x + p.y) * s, (p.y - p.x) * s);
    let unrot = |p: Point| Point::new((p.x - p.y) * s, (p.x + p.y) * s);
    let mut edges: Vec<(Point, Point)> = vec![];
    let mut first = Point::ZERO;
    let mut last = Point::ZERO;
    kurbo::flatten(path.iter(), gap.max(1e-3) * 0.1, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if last != first {
                edges.push((rot(last), rot(first)));
            }
            first = p;
            last = p;
        }
        kurbo::PathEl::LineTo(p) => {
            edges.push((rot(last), rot(p)));
            last = p;
        }
        kurbo::PathEl::ClosePath => {
            if last != first {
                edges.push((rot(last), rot(first)));
            }
            last = first;
        }
        _ => {}
    });
    if last != first {
        edges.push((rot(last), rot(first)));
    }
    let (mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY);
    for (a, c) in &edges {
        y0 = y0.min(a.y.min(c.y));
        y1 = y1.max(a.y.max(c.y));
    }
    let gap = gap.max((y1 - y0) / 400.0).max(1e-6);
    let start = (y0 / gap).floor() * gap + gap * 0.5;
    let mut sweep = EdgeSweep::new(edges);
    let mut xs: Vec<f64> = vec![];
    // Counted, not summed: far from the origin `y + gap` can round back to `y`. The gap is at least
    // a 400th of the height, so 402 lines cover it.
    for i in 0..402u32 {
        let y = start + f64::from(i) * gap;
        if y.partial_cmp(&y1) != Some(std::cmp::Ordering::Less) {
            break;
        }
        xs.clear();
        sweep.crossings(y, &mut xs);
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            out.move_to(unrot(Point::new(pair[0], y)));
            out.line_to(unrot(Point::new(pair[1], y)));
        }
    }
    out
}
