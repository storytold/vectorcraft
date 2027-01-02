//! What the clipping masks around Shaper art show of it. A gesture reaches only what shows, while the
//! Shaper Group is still made from its whole original shapes.
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape as _};
use kurbo::{Line, ParamCurve as _, PathSeg};
use vectorcraft_doc::hit::{AncestorClips, HitOptions};
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_tools::builder::{self as b, BuilderMap, Touched};

use super::{Result, bad, close_filled_subpaths, source_fits};

/// The maximum number of parts in a clipped outline or scribble.
const MAX_PARTS: usize = 65_536;
/// The maximum number of times one scribble tests a segment of the masked artwork near it. This is more than
/// the vertices and lines of the longest scribble need for the largest composition.
const MAX_CHECKS: usize = 1 << 26;
const TOO_MANY_PARTS: &str = "a clipping mask cuts the scribble into too many parts";
const TOO_MANY_OUTLINE_PARTS: &str = "a clipping mask cuts the outline into too many parts";
const TOO_MANY_CROSSINGS: &str = "the scribble crosses the outlines of masked artwork too many times";

/// How far, in points, a stretch of a gesture that a mask cuts ends inside the mask, so it does not touch
/// a hidden shape that starts at the edge of the mask.
const INSIDE: f64 = 1e-6;

/// The options that masks are read with: in outline view (`outline`) they hide nothing, and neither do
/// those in a layer whose Preview is off.
pub(super) fn options(isolation: Option<NodeId>, outline: bool) -> HitOptions {
    HitOptions { scope: isolation, outline, ..Default::default() }
}

/// What finding the masked artwork that one scribble reaches has taken so far, over all the objects near it.
#[derive(Default)]
struct Work {
    /// The parts of outlines and the places between crossings, at most [`MAX_PARTS`].
    parts: usize,
    /// The tests of a segment against a point or a line, at most [`MAX_CHECKS`].
    checks: usize,
}

impl Work {
    /// Counts `checks` tests that are about to run, an error when they go past [`MAX_CHECKS`].
    fn check(&mut self, checks: usize) -> Result<()> {
        self.checks = self.checks.saturating_add(checks);
        if self.checks > MAX_CHECKS { Err(bad("shaper.scribble", TOO_MANY_CROSSINGS)) } else { Ok(()) }
    }
}

/// A scribble.
pub(super) struct Gesture<'a> {
    /// The vertices of its polyline.
    pub(super) points: &'a [Point],
    /// Points along it, less than `tolerance` apart unless that is very small.
    pub(super) samples: &'a [Point],
    /// How far, in points, it reaches a stroke.
    pub(super) tolerance: f64,
    /// The gesture bounds expanded by its tolerance.
    pub(super) area: Rect,
}

impl Gesture<'_> {
    /// Tests the polyline and its samples against the map with the same tolerance. The further places that it
    /// tests along [`Self::coarse_lines`] count in `work` before they are tested, each as the lines and edges
    /// of the map and the segments of those near it. So do the segments that it compares with those lines.
    fn hits(&self, map: &BuilderMap, work: &mut Work) -> Result<Touched> {
        let tolerance = Some(self.tolerance);
        let mut hits = map.hits_along(self.points, tolerance);
        for point in self.samples {
            hits.add(map.hit(*point, tolerance));
        }
        // Each line and edge with the box that a place near it is in and the number of its segments.
        let pieces: Vec<_> = (map.lines.iter().chain(&map.edges))
            .map(|(piece, bounds)| {
                let segments: usize = piece.path.subpaths.iter().map(craft_geom::SubPath::segment_count).sum();
                (piece, bounds.inflate(self.tolerance, self.tolerance), segments)
            })
            .collect();
        let tests = |p: Point| pieces.len() + pieces.iter().filter(|(_, near, _)| near.contains(p)).map(|(.., segments)| segments).sum::<usize>();
        for line in self.coarse_lines() {
            let along = Rect::from_points(line.p0, line.p1);
            for (piece, _, segments) in pieces.iter().filter(|(_, near, _)| near.overlaps(along)) {
                work.check(*segments)?;
                for seg in piece.path.to_bezpath().segments() {
                    let mut places = self.approaches(line, &seg);
                    places.sort_by(|a, b| line.p0.distance(*a).total_cmp(&line.p0.distance(*b)));
                    // Other pieces can be nearer at those places, and this one between them.
                    let between: Vec<Point> = places.iter().zip(places.iter().skip(1)).map(|(a, b)| a.midpoint(*b)).collect();
                    for point in places.into_iter().chain(between) {
                        work.check(tests(point))?;
                        hits.add(map.hit(point, tolerance));
                    }
                }
            }
        }
        Ok(hits)
    }

    /// The lines of the polyline that are too long for samples less than the tolerance apart.
    fn coarse_lines(&self) -> impl Iterator<Item = Line> {
        let lines = self.points.iter().zip(self.points.iter().skip(1)).map(|(from, to)| Line::new(*from, *to));
        lines.filter(|line| b::steps_are_coarse(line.p0.distance(line.p1), self.tolerance))
    }

    /// The places on `line`, a line of the polyline, that lie within the tolerance of an end of `seg` or of
    /// a place where `seg` runs along the line. Where the two do not cross, the closest place to `seg` is
    /// one of them or an end of the line.
    fn approaches(&self, line: Line, seg: &PathSeg) -> Vec<Point> {
        let along = line.p1 - line.p0;
        // The distance from the line, times its length, is the y coordinate of the turned segment.
        let turned = Affine::new([along.x, -along.y, along.y, along.x, 0.0, 0.0]) * *seg;
        let place = |t: f64| {
            let p = seg.eval(t);
            let on_line = line.p0.lerp(line.p1, ((p - line.p0).dot(along) / along.hypot2()).clamp(0.0, 1.0));
            (p.distance(on_line) <= self.tolerance).then_some(on_line)
        };
        [0.0, 1.0].into_iter().chain(kurbo::ParamCurveExtrema::extrema(&turned)).filter_map(place).collect()
    }

    /// Whether the gesture reaches the part of the outline that the masks show, as [`Self::hits`] finds it.
    /// It stops at the first place it reaches, and counts each test in `work` before it runs.
    fn nears_outline(&self, masks: &AncestorClips, path: &PathData, work: &mut Work) -> Result<bool> {
        let path = shown_path(masks, path, self.area, "shaper.scribble", &mut work.parts)?;
        let Some(bounds) = path.bounds() else { return Ok(false) };
        let near = bounds.inflate(self.tolerance, self.tolerance);
        let outline: Vec<PathSeg> = path.to_bezpath().segments().collect();
        let reaches = |p: Point, work: &mut Work| -> Result<bool> {
            if !near.contains(p) {
                return work.check(1).map(|()| false);
            }
            work.check(outline.len())?;
            Ok(path.nearest(p).is_some_and(|(.., distance)| distance <= self.tolerance))
        };
        for p in self.points.iter().chain(self.samples) {
            if reaches(*p, work)? {
                return Ok(true);
            }
        }
        let lines = self.points.iter().zip(self.points.iter().skip(1));
        for (from, to) in lines.filter(|(from, to)| from != to && near.overlaps(Rect::from_points(**from, **to))) {
            work.check(outline.len())?;
            let line = Line::new(*from, *to);
            if outline.iter().any(|seg| seg.intersect_line(line).iter().any(|crossing| (0.0..=1.0).contains(&crossing.line_t))) {
                return Ok(true);
            }
            for t in [0.5].into_iter().chain(b::tolerance_steps(from.distance(*to), self.tolerance)) {
                if reaches(from.lerp(*to, t), work)? {
                    return Ok(true);
                }
            }
            if b::steps_are_coarse(from.distance(*to), self.tolerance) {
                work.check(outline.len())?;
                if outline.iter().any(|seg| !self.approaches(line, seg).is_empty()) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

/// The clipping masks around objects of a document, read once for all the objects of one container.
pub(super) struct MasksAround<'a> {
    doc: &'a Document,
    opt: HitOptions,
    masks: Vec<AncestorClips>,
    /// The index in `masks` for the key of an object's masks ([`b::masks_key`]).
    at: HashMap<b::MasksKey, usize>,
    /// What each of `masks` shows of the one gesture given to [`Self::show_near`].
    stretches: HashMap<usize, Vec<Vec<Point>>>,
}

impl<'a> MasksAround<'a> {
    /// Prepares to look up clipping masks in `doc` with the given hit options.
    pub(super) fn new(doc: &'a Document, opt: HitOptions) -> Self {
        Self { doc, opt, masks: vec![], at: HashMap::new(), stretches: HashMap::new() }
    }

    fn index(&mut self, id: NodeId) -> usize {
        *self.at.entry(b::masks_key(self.doc, id, self.opt)).or_insert_with(|| {
            self.masks.push(b::masks_around(self.doc, id, self.opt));
            self.masks.len() - 1
        })
    }

    /// Returns the masks around `id`, empty when nothing clips the object.
    pub(super) fn of(&mut self, id: NodeId) -> Option<&AncestorClips> {
        let i = self.index(id);
        self.masks.get(i)
    }

    /// Leaves out of `near`, objects with the part of the box around each that `gesture` comes near, those
    /// in a container where the gesture reaches nothing that shows. Where it reaches one object, the
    /// others can be shapes that cut it.
    pub(super) fn reached(&mut self, near: Vec<(NodeId, Rect)>, gesture: &Gesture<'_>) -> Result<Vec<NodeId>> {
        let mut containers = HashSet::new();
        let mut work = Work::default();
        for (id, part) in &near {
            let parent = self.doc.parent_of(*id);
            if !containers.contains(&parent)
                && let Some(n) = self.doc.node(*id)
                && self.show_near(n, *part, gesture, &mut work)?
            {
                containers.insert(parent);
            }
        }
        Ok(near.into_iter().map(|(id, _)| id).filter(|id| containers.contains(&self.doc.parent_of(*id))).collect())
    }

    /// Does `gesture` reach a part of `n` that shows: does a stretch of it that the masks show run in a
    /// shape of `n`, or does an outline of `n` show within its tolerance? `near` is the part of the box
    /// around `n` that the gesture comes near. The gesture has to be the same in each call. Without
    /// masks the answer is yes.
    fn show_near(&mut self, n: &Node, near: Rect, gesture: &Gesture<'_>, work: &mut Work) -> Result<bool> {
        let i = self.index(n.id);
        let Some(masks) = self.masks.get(i).filter(|m| !m.is_empty()) else { return Ok(true) };
        if !masks.may_show(near) {
            return Ok(false);
        }
        let stretches = match self.stretches.entry(i) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => new.insert(shown_stretches(masks, gesture.points)?),
        };
        if let Some(sources) = super::source_group(n).and_then(Node::children) {
            for source in sources {
                if reaches_source(source, masks, gesture, stretches, work)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        reaches_source(n, masks, gesture, stretches, work)
    }

    /// The masks around source shapes, given the object of the document that each one comes from.
    pub(super) fn of_sources(mut self, owners: &[NodeId]) -> SourceMasks {
        let of = owners.iter().map(|id| self.index(*id)).collect();
        SourceMasks { masks: self.masks, of }
    }
}

/// Tests the source fill and outline against the gesture.
fn reaches_source(source: &Node, masks: &AncestorClips, gesture: &Gesture<'_>, stretches: &[Vec<Point>], work: &mut Work) -> Result<bool> {
    // test-lint: allow uncut-outline the stretches are visible and the stroke test clips the outline
    let Some((path, rule)) = b::node_outline(source) else { return Ok(false) };
    // Keep oversized sources so the planar map can report the size error.
    if !source_fits(&path, &mut 0) || holds_any(source, &path, rule, stretches, work)? {
        return Ok(true);
    }
    gesture.nears_outline(masks, &path, work)
}

/// The clipping masks around the source shapes of a planar map.
pub(super) struct SourceMasks {
    masks: Vec<AncestorClips>,
    /// For each source shape, the index of its masks in `masks`.
    of: Vec<usize>,
}

impl SourceMasks {
    /// Do the masks at index `k` lie around a source of region `i` of `map`? For a region with no
    /// source, a gap between shapes, all masks do.
    fn around_region(&self, map: &BuilderMap, i: usize, k: usize) -> bool {
        map.regions.get(i).is_some_and(|(r, ..)| r.sources.is_empty() || r.sources.iter().any(|s| self.of.get(*s) == Some(&k)))
    }

    /// The region of `map` that shows at `p`.
    pub(super) fn region_at(&self, map: &BuilderMap, p: Point) -> Option<usize> {
        map.region_at(p).filter(|i| self.masks.iter().enumerate().any(|(k, masks)| self.around_region(map, *i, k) && masks.contains_inclusive(p)))
    }

    /// The regions of `map` that the polyline `pts` crosses where they show, however narrow they are.
    pub(super) fn regions_along(&self, map: &BuilderMap, pts: &[Point]) -> Result<BTreeSet<usize>> {
        let mut found = BTreeSet::new();
        for (k, masks) in self.masks.iter().enumerate() {
            for stretch in shown_stretches(masks, pts)? {
                found.extend(map.hits_along(&stretch, None).regions.into_iter().filter(|i| self.around_region(map, *i, k)));
            }
        }
        Ok(found)
    }

    /// The lines and edges of `map` that `gesture` crosses where they show, or that show within its
    /// tolerance.
    pub(super) fn strokes_along(&self, map: &BuilderMap, gesture: &Gesture<'_>) -> Result<Touched> {
        let shown = (!self.masks.iter().all(AncestorClips::is_empty)).then(|| self.shown_strokes(map, gesture.area)).transpose()?;
        gesture.hits(shown.as_ref().unwrap_or(map), &mut Work::default())
    }

    /// Clips lines and edges, preserving their indices.
    fn shown_strokes(&self, map: &BuilderMap, area: Rect) -> Result<BuilderMap> {
        let mut parts = 0;
        let mut cut = |pieces: &[(craft_pathops::Shape, Rect)]| -> Result<_> {
            let mut pieces = pieces.to_vec();
            for (piece, _) in &mut pieces {
                if let Some(masks) = self.of.get(piece.key as usize).and_then(|k| self.masks.get(*k)) {
                    piece.path = shown_path(masks, &piece.path, area, "shaper.scribble", &mut parts)?;
                }
            }
            Ok(pieces)
        };
        Ok(BuilderMap { lines: cut(&map.lines)?, edges: cut(&map.edges)?, ..Default::default() })
    }
}

/// The parts of `path` that `masks` show, each an open subpath, from its segments whose box meets `area`.
/// Counts the parts toward a shared limit of [`MAX_PARTS`]. Without masks it returns the whole path.
fn shown_path(masks: &AncestorClips, path: &PathData, area: Rect, command: &str, count: &mut usize) -> Result<PathData> {
    if masks.is_empty() {
        return Ok(path.clone());
    }
    let mut shown = BezPath::new();
    let parts = path.to_bezpath();
    let parts = parts.segments().filter(|seg| seg.bounding_box().overlaps(area)).flat_map(|seg| masks.clip_segment(seg));
    for part in parts {
        if *count >= MAX_PARTS {
            return Err(bad(command, TOO_MANY_OUTLINE_PARTS));
        }
        *count += 1;
        shown.move_to(part.start());
        shown.push(part.as_path_el());
    }
    Ok(PathData::from_bezpath(&shown))
}

/// The stretches of the polyline `pts` that `masks` show, in order. An end that a mask cuts lies
/// [`INSIDE`] the mask. More than [`MAX_PARTS`] are an error.
fn shown_stretches(masks: &AncestorClips, pts: &[Point]) -> Result<Vec<Vec<Point>>> {
    if masks.is_empty() {
        return Ok(vec![pts.to_vec()]);
    }
    let mut pts = pts.to_vec();
    pts.dedup();
    if let [p] = pts[..] {
        return Ok(if masks.contains_inclusive(p) { vec![vec![p]] } else { vec![] });
    }
    let mut stretches: Vec<Vec<Point>> = vec![];
    // Whether the last stretch goes on at the next vertex.
    let mut goes_on = false;
    for (a, b) in pts.iter().zip(pts.iter().skip(1)) {
        let shown = masks.shown_ranges(&PathSeg::Line(Line::new(*a, *b)));
        let reaches_end = shown.last().is_some_and(|(_, to)| *to >= 1.0);
        for (from, to) in shown {
            match stretches.last_mut().filter(|_| goes_on && from <= 0.0) {
                Some(last) => last.push(a.lerp(*b, to)),
                None => stretches.push(vec![a.lerp(*b, from), a.lerp(*b, to)]),
            }
        }
        goes_on = reaches_end;
        if stretches.len() > MAX_PARTS {
            return Err(bad("shaper.scribble", TOO_MANY_PARTS));
        }
    }
    for stretch in &mut stretches {
        pull_in(stretch, pts.first());
        stretch.reverse();
        pull_in(stretch, pts.last());
        stretch.reverse();
    }
    Ok(stretches)
}

/// Tests whether a visible stretch runs in the source fill, also where it only crosses the fill between
/// two of its points. Counts the places it tests between them, and before each test of a point or a line
/// the segments of the source, toward the limits of `work`.
fn holds_any(source: &Node, path: &PathData, rule: FillRule, stretches: &[Vec<Point>], work: &mut Work) -> Result<bool> {
    if stretches.is_empty() || source.appearance.fill_paint().is_none() {
        return Ok(false);
    }
    let mut path = path.clone();
    close_filled_subpaths(source, &mut path);
    let Some(bounds) = path.bounds().map(|b| b.inflate(1e-6, 1e-6)) else { return Ok(false) };
    let path = path.to_bezpath();
    let outline: Vec<_> = path.segments().map(|seg| (seg, seg.bounding_box())).collect();
    let filled = |p: Point, work: &mut Work| -> Result<bool> {
        work.check(outline.len())?;
        let winding = path.winding(p);
        Ok(if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 })
    };
    for p in stretches.iter().flatten().filter(|p| bounds.contains(**p)) {
        if filled(*p, work)? {
            return Ok(true);
        }
    }
    let lines = stretches.iter().flat_map(|stretch| stretch.iter().zip(stretch.iter().skip(1)));
    for (a, b) in lines.filter(|(a, b)| bounds.overlaps(Rect::from_points(**a, **b))) {
        work.check(outline.len())?;
        let middles = between_crossings(&outline, *a, *b);
        work.parts = work.parts.saturating_add(middles.len());
        if work.parts > MAX_PARTS {
            return Err(bad("shaper.scribble", TOO_MANY_CROSSINGS));
        }
        for middle in middles {
            if filled(middle, work)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The middle of each part of the line from `a` to `b` that the segments of `outline`, each with the box
/// around it, divide the line into; none when they do not cross it. Crossings closer than 1e-9 points are
/// one place.
fn between_crossings(outline: &[(PathSeg, Rect)], a: Point, b: Point) -> Vec<Point> {
    let line = Line::new(a, b);
    let area = Rect::from_points(a, b);
    let mut crossings: Vec<f64> = outline
        .iter()
        .filter(|(_, bounds)| bounds.overlaps(area))
        .flat_map(|(seg, _)| seg.intersect_line(line))
        .map(|crossing| crossing.line_t)
        .filter(|t| (0.0..=1.0).contains(t))
        .collect();
    if crossings.is_empty() {
        return vec![];
    }
    crossings.extend([0.0, 1.0]);
    crossings.sort_by(f64::total_cmp);
    let gap = 1e-9 / a.distance(b);
    let parts = crossings.iter().zip(crossings.iter().skip(1));
    parts.filter(|(from, to)| *to - *from > gap).map(|(from, to)| a.lerp(b, (from + to) / 2.0)).collect()
}

/// Move the first point of `stretch` [`INSIDE`] along it, unless it is `end`, an end of the whole polyline.
fn pull_in(stretch: &mut [Point], end: Option<&Point>) {
    if let [first, next, ..] = stretch
        && end != Some(&*first)
    {
        *first = first.lerp(*next, (INSIDE / first.distance(*next).max(INSIDE)).min(0.25));
    }
}

/// How far `point` is from the outline of source shape `source` where `masks`, the masks around its
/// Shaper Group, show it, as far as it is within `tolerance`; a larger distance can be any that is
/// larger. The parts of the outline that the group's own result leaves out count too.
pub(super) fn outline_distance(masks: &AncestorClips, source: &Node, point: Point, tolerance: f64) -> Result<f64> {
    // test-lint: allow uncut-outline the masks around the group cut the outline below
    let Some((path, _)) = b::node_outline(source) else { return Ok(f64::INFINITY) };
    let distance = |path: &PathData| path.nearest(point).map_or(f64::INFINITY, |(.., distance)| distance);
    if masks.is_empty() {
        return Ok(distance(&path));
    }
    let area = Rect::from_points(point, point).inflate(tolerance, tolerance);
    let mut parts = 0;
    Ok(distance(&shown_path(masks, &path, area, "shaper.select", &mut parts)?))
}

/// Whether `point`, which the masks around the Shaper Group show, lies in source shape `source`. A fill
/// closes an open subpath.
pub(super) fn covers(source: &Node, point: Point) -> bool {
    // test-lint: allow uncut-outline the caller has found that the masks show the point
    b::node_outline(source).is_some_and(|(mut path, rule)| {
        close_filled_subpaths(source, &mut path);
        b::path_contains(&path, rule, point)
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::SubPath;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeKind};

    use super::*;

    /// The masks around a path in a clip group with clipping path `mask`.
    fn masked_by(mask: PathData) -> AncestorClips {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let ids = [d.alloc_id(), d.alloc_id(), d.alloc_id()];
        let mut mask = Node::path(ids[1], mask, Default::default());
        mask.set_clipping_path(true);
        let art = Node::path(ids[0], square(50.0), Default::default());
        let children = vec![Arc::new(art), Arc::new(mask)];
        d.insert(Some(layer), 0, Node::new(ids[2], NodeKind::Group { children, clip: true })).unwrap();
        AncestorClips::new(&d, ids[0], options(None, false))
    }

    fn square(x: f64) -> PathData {
        craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0))
    }

    /// A black fill without a stroke.
    fn filled() -> Appearance {
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0)
    }

    /// The fill of an open bow tie covers the lobe that the closing edge bounds, although the signed areas
    /// of its lobes cancel.
    #[test]
    fn a_filled_open_bow_tie_covers_both_lobes() {
        let corners = [(0.0, 0.0), (100.0, 100.0), (100.0, 0.0), (0.0, 100.0)].map(Point::from);
        let mut source = Node::path(NodeId(1), PathData::single(SubPath::polyline(&corners, false)), filled());
        let lobes = [Point::new(10.0, 50.0), Point::new(90.0, 50.0)];
        assert_eq!(lobes.map(|p| covers(&source, p)), [true, true]);
        assert!(!covers(&source, Point::new(50.0, 10.0)), "a point between the lobes");
        // Without a fill nothing closes the path.
        source.appearance.set_fill(Paint::None);
        assert!(!covers(&source, lobes[0]));
    }

    /// A scribble that a mask cuts into more stretches than the limit is refused.
    #[test]
    fn a_scribble_cut_into_too_many_parts_is_refused() {
        let teeth: Vec<Point> = (0..=2_000).map(|k| Point::new(f64::from(k), f64::from(k % 2))).collect();
        let masks = masked_by(PathData::single(SubPath::polyline(&teeth, true)));
        let passes = |n: i32| (0..=n).map(|k| Point::new(if k % 2 == 0 { -1.0 } else { 2_001.0 }, 0.5)).collect::<Vec<_>>();
        // Each pass crosses 1,000 teeth.
        assert_eq!(shown_stretches(&masks, &passes(2)).unwrap().len(), 2_000);
        let refused = shown_stretches(&masks, &passes(66)).unwrap_err();
        assert!(refused.to_string().contains(TOO_MANY_PARTS), "{refused}");
    }

    /// An outline that a mask cuts into more parts than the limit is refused near the pointer, and one
    /// that is not near it is not cut.
    #[test]
    fn an_outline_cut_into_too_many_parts_is_refused() {
        let masks = masked_by(square(0.0));
        let points: Vec<_> = (0..=MAX_PARTS + 1).map(|i| Point::new(if i % 2 == 0 { -5.0 } else { 105.0 }, 50.0)).collect();
        let path = PathData::single(SubPath::polyline(&points, false));
        let far = Rect::new(45.0, 55.0, 55.0, 65.0);
        assert!(shown_path(&masks, &path, far, "shaper.select", &mut 0).unwrap().subpaths.is_empty());
        let near = Rect::new(45.0, 45.0, 55.0, 55.0);
        let refused = shown_path(&masks, &path, near, "shaper.select", &mut 0).unwrap_err();
        assert!(refused.to_string().contains(TOO_MANY_OUTLINE_PARTS), "{refused}");
    }

    /// Lines and edges of one scribble share the limit on clipped outline parts.
    #[test]
    fn clipped_strokes_share_the_outline_part_limit() {
        let masks = SourceMasks { masks: vec![masked_by(square(0.0))], of: vec![0] };
        let points: Vec<_> = (0..=MAX_PARTS / 3 + 1).map(|i| Point::new(if i % 2 == 0 { -5.0 } else { 105.0 }, 50.0)).collect();
        let path = PathData::single(SubPath::polyline(&points, false));
        let bounds = path.bounds().unwrap();
        let piece = (craft_pathops::Shape::new(path, FillRule::NonZero, 0), bounds);
        let map = BuilderMap { lines: vec![piece.clone(), piece.clone()], edges: vec![piece], ..Default::default() };
        let area = Rect::new(45.0, 45.0, 55.0, 55.0);
        let Err(refused) = masks.shown_strokes(&map, area) else { panic!("the strokes exceed the shared limit") };
        assert!(refused.to_string().contains(TOO_MANY_OUTLINE_PARTS), "{refused}");
    }

    /// A scribble that crosses the fill between two of its points is in it, and the places tested between
    /// the points count toward the shared limit.
    #[test]
    fn a_crossed_fill_is_found_within_the_limit() {
        let source = Node::path(NodeId(1), square(0.0), filled());
        let across = [vec![Point::new(-10.0, 50.0), Point::new(110.0, 50.0)]];
        let holds = |stretches: &[Vec<Point>], work: &mut Work| holds_any(&source, &square(0.0), FillRule::NonZero, stretches, work);
        let mut work = Work { parts: MAX_PARTS - 3, checks: 0 };
        assert!(holds(&across, &mut work).unwrap());
        assert_eq!(work.parts, MAX_PARTS, "before, in and after the square");
        let refused = holds(&across, &mut work).unwrap_err();
        assert!(refused.to_string().contains(TOO_MANY_CROSSINGS), "{refused}");
        let above = [vec![Point::new(-10.0, -10.0), Point::new(110.0, -10.0)]];
        assert!(!holds(&above, &mut Work::default()).unwrap());
    }

    /// A black Even-Odd compound path, a square with a square hole from 25 to 75.
    fn ring() -> Node {
        let inner = craft_geom::shapes::rectangle(Rect::new(25.0, 25.0, 75.0, 75.0));
        let children =
            vec![Arc::new(Node::path(NodeId(2), square(0.0), Default::default())), Arc::new(Node::path(NodeId(3), inner, Default::default()))];
        let mut ring = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::EvenOdd });
        ring.appearance = filled().into();
        ring
    }

    /// The tests of the scribble's vertices and lines against the outlines of several sources count toward
    /// one limit before they run.
    #[test]
    fn fill_tests_of_several_sources_share_a_limit() {
        let source = ring();
        let (path, rule) = b::node_outline(&source).unwrap();
        let in_hole = [vec![Point::new(45.0, 50.0), Point::new(55.0, 50.0)]];
        let holds = |work: &mut Work| holds_any(&source, &path, rule, &in_hole, work);
        // Two vertices and one line, each against eight segments.
        let mut work = Work { parts: 0, checks: MAX_CHECKS - 48 };
        assert!(!holds(&mut work).unwrap());
        assert!(!holds(&mut work).unwrap());
        assert_eq!((work.parts, work.checks), (0, MAX_CHECKS));
        for left in [0, 8, 16] {
            let mut work = Work { parts: 0, checks: MAX_CHECKS - left };
            let refused = holds(&mut work).unwrap_err();
            assert!(refused.to_string().contains(TOO_MANY_CROSSINGS), "{refused}");
            assert_eq!(work.checks, MAX_CHECKS + 8, "refused at the first test past the limit");
        }
    }

    /// The tests of the scribble against a visible outline count toward the same limit, and an outline that
    /// is not near takes none.
    #[test]
    fn outline_tests_count_toward_the_limit() {
        let masks = masked_by(square(0.0));
        let points = [Point::new(50.0, 40.0), Point::new(50.0, 60.0)];
        let area = Rect::from_points(points[0], points[1]).inflate(1.0, 1.0);
        let gesture = Gesture { points: &points, samples: &points, tolerance: 1.0, area };
        let line = |x: f64, y: f64| PathData::single(SubPath::polyline(&[Point::new(x, y), Point::new(90.0, y)], false));
        let nears = |x: f64, y: f64, work: &mut Work| gesture.nears_outline(&masks, &line(x, y), work);
        let mut work = Work::default();
        assert!(!nears(10.0, 90.0, &mut work).unwrap());
        assert_eq!(work.checks, 0);
        // The two vertices and the two samples, then the line, which crosses the outline.
        assert!(nears(10.0, 50.0, &mut work).unwrap());
        assert_eq!(work.checks, 5);
        // The scribble passes half a point from the end of this outline, so points along it are tested too.
        let mut work = Work::default();
        assert!(nears(50.5, 50.0, &mut work).unwrap());
        assert!(work.checks > 5, "{} tests", work.checks);
        assert!(!nears(51.5, 50.0, &mut Work::default()).unwrap(), "past the tolerance");
        for left in [3, 4] {
            let refused = nears(10.0, 50.0, &mut Work { parts: 0, checks: MAX_CHECKS - left }).unwrap_err();
            assert!(refused.to_string().contains(TOO_MANY_CROSSINGS), "{refused}");
        }
    }

    /// A scribble line too long for samples less than the tolerance apart still reaches a piece that it passes
    /// within the tolerance, by the end of the piece or by the top of its curve.
    #[test]
    fn a_long_scribble_line_reaches_what_it_passes() {
        let masks = masked_by(square(0.0));
        let points = [Point::new(0.0, 50.0), Point::new(10_000.0, 50.0)];
        assert!(b::steps_are_coarse(10_000.0, 0.1) && !b::steps_are_coarse(200.0, 0.1));
        let area = Rect::from_points(points[0], points[1]).inflate(0.1, 0.1);
        let gesture = Gesture { points: &points, samples: &points, tolerance: 0.1, area };
        // Halfway between two of the places along the line, which are 2.5 points apart.
        let upright = |top: f64| SubPath::polyline(&[Point::new(51.25, top), Point::new(51.25, 90.0)], false);
        let arch = |top: f64| {
            let mut arch = SubPath::polyline(&[Point::new(50.5, 62.0), Point::new(52.0, 62.0)], false);
            // The middle of the curve is 3/4 of the way from its ends to its handles.
            let handles = 62.0 + (top - 62.0) * 4.0 / 3.0;
            arch.anchors[0].h_out = Point::new(51.0, handles);
            arch.anchors[1].h_in = Point::new(51.5, handles);
            arch
        };
        for (outline, reached) in [(upright(50.05), true), (arch(50.05), true), (upright(50.15), false), (arch(50.15), false)] {
            let path = PathData::single(outline);
            assert_eq!(gesture.nears_outline(&masks, &path, &mut Work::default()).unwrap(), reached, "{path:?}");
            let bounds = path.bounds().unwrap();
            let pieces = vec![(craft_pathops::Shape::new(path, FillRule::NonZero, 0), bounds)];
            let hits = gesture.hits(&BuilderMap { lines: pieces.clone(), ..Default::default() }, &mut Work::default()).unwrap();
            assert_eq!((hits.lines.len(), hits.edges.len()), (usize::from(reached), 0), "a line: {bounds:?}");
            let hits = gesture.hits(&BuilderMap { edges: pieces, ..Default::default() }, &mut Work::default()).unwrap();
            assert_eq!((hits.lines.len(), hits.edges.len()), (0, usize::from(reached)), "an edge: {bounds:?}");
        }

        // The first line runs along the scribble, and two others are nearer at its ends.
        let level = |from: f64, to: f64, y: f64| {
            let path = PathData::single(SubPath::polyline(&[Point::new(from, y), Point::new(to, y)], false));
            let bounds = path.bounds().unwrap();
            (craft_pathops::Shape::new(path, FillRule::NonZero, 0), bounds)
        };
        let map = BuilderMap { lines: vec![level(51.0, 51.8, 50.08), level(50.9, 51.1, 50.04), level(51.7, 51.9, 50.04)], ..Default::default() };
        let mut hits = gesture.hits(&map, &mut Work::default()).unwrap();
        hits.lines.sort_unstable();
        assert_eq!(hits.lines, [0, 1, 2]);
        let Err(refused) = gesture.hits(&map, &mut Work { parts: 0, checks: MAX_CHECKS }) else { panic!("the tests exceed the limit") };
        assert!(refused.to_string().contains(TOO_MANY_CROSSINGS), "{refused}");
    }

    /// A place tested along a long scribble line counts each piece of the map and the segments of the pieces near it,
    /// and the line counts the segments of the pieces that it passes.
    #[test]
    fn places_along_a_long_scribble_line_count_the_segments_near_them() {
        let points = [Point::new(0.0, 50.0), Point::new(10_000.0, 50.0)];
        let area = Rect::from_points(points[0], points[1]).inflate(0.1, 0.1);
        let gesture = Gesture { points: &points, samples: &points, tolerance: 0.1, area };
        let piece = |outline: &[Point]| {
            let path = PathData::single(SubPath::polyline(outline, false));
            let bounds = path.bounds().unwrap();
            (craft_pathops::Shape::new(path, FillRule::NonZero, 0), bounds)
        };
        // Only the first end of these three segments is near the line. The other piece is far from it.
        let passed = piece(&[Point::new(51.25, 50.05), Point::new(51.25, 90.0), Point::new(60.0, 90.0), Point::new(60.0, 95.0)]);
        let far = piece(&[Point::new(51.25, 150.0), Point::new(51.25, 190.0), Point::new(60.0, 190.0)]);
        let in_lines = BuilderMap { lines: vec![passed.clone(), far.clone()], ..Default::default() };
        let in_edges = BuilderMap { lines: vec![far], edges: vec![passed], ..Default::default() };
        for (map, found) in [(in_lines, (1, 0)), (in_edges, (0, 1))] {
            // The three segments against the line, then one place against two pieces and three segments.
            let mut work = Work { parts: 0, checks: MAX_CHECKS - 8 };
            let hits = gesture.hits(&map, &mut work).unwrap();
            assert_eq!((hits.lines.len(), hits.edges.len()), found);
            assert_eq!(work.checks, MAX_CHECKS);
            for left in [2, 7] {
                let Err(refused) = gesture.hits(&map, &mut Work { parts: 0, checks: MAX_CHECKS - left }) else { panic!("{left} tests left") };
                assert!(refused.to_string().contains(TOO_MANY_CROSSINGS), "{refused}");
            }
        }
    }

    /// A scribble inside the hole of a masked Even-Odd compound path misses its fill and outline.
    #[test]
    fn a_scribble_in_a_masked_even_odd_hole_misses() {
        let masks = masked_by(square(0.0));
        let source = ring();
        let points = [Point::new(45.0, 50.0), Point::new(55.0, 50.0)];
        let area = Rect::from_points(points[0], points[1]).inflate(0.1, 0.1);
        let gesture = Gesture { points: &points, samples: &points, tolerance: 0.1, area };
        let stretches = shown_stretches(&masks, &points).unwrap();
        assert_eq!(stretches, [points.to_vec()]);
        assert!(!reaches_source(&source, &masks, &gesture, &stretches, &mut Work::default()).unwrap());
        assert!(!covers(&source, points[0]));
        assert!(covers(&source, Point::new(10.0, 50.0)));
    }

    /// A polyline that leaves a mask and comes back gives a stretch for each part that shows. The ends
    /// at the mask lie inside it, and the polyline's own ends stay where they are.
    #[test]
    fn a_polyline_is_split_where_a_mask_hides_it() {
        let masks = masked_by(square(0.0));
        let pts = [(60.0, 20.0), (90.0, 20.0), (120.0, 20.0), (120.0, 40.0), (80.0, 40.0)].map(Point::from);
        let stretches = shown_stretches(&masks, &pts).unwrap();
        let [out, back] = &stretches[..] else { panic!("two stretches: {stretches:?}") };
        assert_eq!((out[0], out[1], back[1]), (pts[0], pts[1], pts[4]));
        for edge in [out[2], back[0]] {
            assert!(edge.x < 100.0 && edge.x > 99.99, "the cut end lies just inside the mask: {edge:?}");
        }
        assert_eq!(shown_stretches(&AncestorClips::default(), &pts).unwrap(), [pts.to_vec()]);
    }

    /// The fill of an open path ends at the straight line between its ends, whatever handles they carry.
    #[test]
    fn handles_past_the_ends_of_an_open_path_do_not_bend_its_fill() {
        let mut outline = SubPath::polyline(&[(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)].map(Point::from), false);
        outline.anchors.first_mut().unwrap().h_in = Point::new(-80.0, 0.0);
        outline.anchors.last_mut().unwrap().h_out = Point::new(-80.0, 100.0);
        let source = Node::path(NodeId(1), PathData::single(outline), filled());
        assert!(covers(&source, Point::new(10.0, 50.0)));
        assert!(!covers(&source, Point::new(-10.0, 50.0)));
    }
}
