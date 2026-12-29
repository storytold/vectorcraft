//! What the clipping masks around Shaper art show of it. A gesture reaches only what shows, while the
//! Shaper Group is still made from its whole original shapes.
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};

use craft_geom::{BezPath, PathData, Point, Rect, Shape as _};
use kurbo::{Line, ParamCurve as _, PathSeg};
use vectorcraft_doc::hit::{AncestorClips, HitOptions};
use vectorcraft_doc::{Document, Node, NodeId};
use vectorcraft_tools::builder::{self as b, BuilderMap, Touched};

use super::{Result, bad, close_filled_subpaths};

/// The maximum number of parts in a clipped outline or scribble.
const MAX_PARTS: usize = 65_536;
const TOO_MANY_PARTS: &str = "a clipping mask cuts the scribble into too many parts";
const TOO_MANY_OUTLINE_PARTS: &str = "a clipping mask cuts the outline into too many parts";

/// How far, in points, a stretch of a gesture that a mask cuts ends inside the mask, so it does not touch
/// a hidden shape that starts at the edge of the mask.
const INSIDE: f64 = 1e-6;

/// The options that masks are read with: in outline view (`outline`) they hide nothing, and neither do
/// those in a layer whose Preview is off.
pub(super) fn options(isolation: Option<NodeId>, outline: bool) -> HitOptions {
    HitOptions { scope: isolation, outline, ..Default::default() }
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
    /// Does the gesture, whose parts that `masks` show are `stretches`, cross `path` where it shows, or
    /// does `path` show within the tolerance of a sample?
    fn nears_outline(&self, masks: &AncestorClips, path: &PathData, stretches: &[Vec<Point>]) -> Result<bool> {
        if crosses_outline(path, self.area, stretches) {
            return Ok(true);
        }
        let path = shown_path(masks, path, self.area, "shaper.scribble")?;
        let Some(near) = path.bounds().map(|r| r.inflate(self.tolerance, self.tolerance)) else { return Ok(false) };
        Ok(self
            .samples
            .iter()
            .any(|p| near.overlaps(Rect::from_points(*p, *p)) && path.nearest(*p).is_some_and(|(.., distance)| distance <= self.tolerance)))
    }
}

/// Does one of `stretches`, the parts of a gesture that show, cross `path`? `area` is the box around the
/// gesture. A crossing shows, as the stretch does.
fn crosses_outline(path: &PathData, area: Rect, stretches: &[Vec<Point>]) -> bool {
    let lines: Vec<_> =
        stretches.iter().flat_map(|s| s.iter().zip(s.iter().skip(1))).map(|(&a, &b)| (Line::new(a, b), Rect::from_points(a, b))).collect();
    !lines.is_empty()
        && path.to_bezpath().segments().any(|seg| {
            let bounds = seg.bounding_box();
            bounds.overlaps(area)
                && lines
                    .iter()
                    .any(|(line, rect)| bounds.overlaps(*rect) && seg.intersect_line(*line).iter().any(|hit| (0.0..=1.0).contains(&hit.segment_t)))
        })
}

/// The clipping masks around objects of a document, read once for all the objects of one container.
pub(super) struct MasksAround<'a> {
    doc: &'a Document,
    opt: HitOptions,
    masks: Vec<AncestorClips>,
    /// The index in `masks` for a container, whether the object is its clipping path, which the
    /// container does not clip, and whether the object is the isolated one, which is drawn in Preview
    /// in a layer whose Preview is off.
    at: HashMap<(Option<NodeId>, bool, bool), usize>,
    /// What each of `masks` shows of the one gesture given to [`Self::show_near`].
    stretches: HashMap<usize, Vec<Vec<Point>>>,
}

impl<'a> MasksAround<'a> {
    pub(super) fn new(doc: &'a Document, opt: HitOptions) -> Self {
        Self { doc, opt, masks: vec![], at: HashMap::new(), stretches: HashMap::new() }
    }

    fn index(&mut self, id: NodeId) -> usize {
        let parent = self.doc.parent_of(id);
        let clips = parent.and_then(|p| self.doc.node(p)).and_then(Node::clipping_path).is_some_and(|m| m.id == id);
        *self.at.entry((parent, clips, self.opt.scope == Some(id))).or_insert_with(|| {
            self.masks.push(AncestorClips::new(self.doc, id, self.opt));
            self.masks.len() - 1
        })
    }

    pub(super) fn of(&mut self, id: NodeId) -> Option<&AncestorClips> {
        let i = self.index(id);
        self.masks.get(i)
    }

    /// Leaves out of `near`, objects with the part of the box around each that `gesture` comes near, those
    /// in a container where the gesture reaches nothing that shows. Where it reaches one object, the
    /// others can be shapes that cut it.
    pub(super) fn reached(&mut self, near: Vec<(NodeId, Rect)>, gesture: &Gesture<'_>) -> Result<Vec<NodeId>> {
        let mut containers = HashSet::new();
        for (id, part) in &near {
            let parent = self.doc.parent_of(*id);
            if !containers.contains(&parent)
                && let Some(n) = self.doc.node(*id)
                && self.show_near(n, *part, gesture)?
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
    fn show_near(&mut self, n: &Node, near: Rect, gesture: &Gesture<'_>) -> Result<bool> {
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
                if reaches_source(source, masks, gesture, stretches)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        reaches_source(n, masks, gesture, stretches)
    }

    /// The masks around source shapes, given the object of the document that each one comes from.
    pub(super) fn of_sources(mut self, owners: &[NodeId]) -> SourceMasks {
        let of = owners.iter().map(|id| self.index(*id)).collect();
        SourceMasks { masks: self.masks, of }
    }
}

/// Tests the source fill and outline against the gesture.
fn reaches_source(source: &Node, masks: &AncestorClips, gesture: &Gesture<'_>, stretches: &[Vec<Point>]) -> Result<bool> {
    // test-lint: allow uncut-outline the stretches are visible and the sample test clips the outline
    let Some((path, _)) = b::node_outline(source) else { return Ok(false) };
    if holds_any(source, &path, stretches) {
        return Ok(true);
    }
    gesture.nears_outline(masks, &path, stretches)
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
        let map = shown.as_ref().unwrap_or(map);
        let mut hits = map.hits_along(gesture.points, Some(gesture.tolerance));
        for point in gesture.samples {
            hits.add(map.hit(*point, Some(gesture.tolerance)));
        }
        Ok(hits)
    }

    /// Clips lines and edges, preserving their indices.
    fn shown_strokes(&self, map: &BuilderMap, area: Rect) -> Result<BuilderMap> {
        let cut = |pieces: &[(craft_pathops::Shape, Rect)]| -> Result<_> {
            let mut pieces = pieces.to_vec();
            for (piece, _) in &mut pieces {
                if let Some(masks) = self.of.get(piece.key as usize).and_then(|k| self.masks.get(*k)) {
                    piece.path = shown_path(masks, &piece.path, area, "shaper.scribble")?;
                }
            }
            Ok(pieces)
        };
        Ok(BuilderMap { lines: cut(&map.lines)?, edges: cut(&map.edges)?, ..Default::default() })
    }
}

/// The parts of `path` that `masks` show, each an open subpath, from its segments whose box meets `area`.
/// More than [`MAX_PARTS`] are an error of `command`. Without masks it is the whole path.
fn shown_path(masks: &AncestorClips, path: &PathData, area: Rect, command: &str) -> Result<PathData> {
    if masks.is_empty() {
        return Ok(path.clone());
    }
    let mut shown = BezPath::new();
    let parts = path.to_bezpath();
    let parts = parts.segments().filter(|seg| seg.bounding_box().overlaps(area)).flat_map(|seg| masks.clip_segment(seg));
    for (index, part) in parts.enumerate() {
        if index >= MAX_PARTS {
            return Err(bad(command, TOO_MANY_OUTLINE_PARTS));
        }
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

/// Tests whether the source encloses a point of a visible stretch.
fn holds_any(source: &Node, path: &PathData, stretches: &[Vec<Point>]) -> bool {
    if stretches.is_empty() {
        return false;
    }
    let mut path = path.clone();
    close_filled_subpaths(source, &mut path);
    let Some(bounds) = path.bounds() else { return false };
    let path = path.to_bezpath();
    stretches.iter().flatten().any(|p| bounds.contains(*p) && path.winding(*p) != 0)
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
    Ok(distance(&shown_path(masks, &path, area, "shaper.select")?))
}

/// Whether `point`, which the masks around the Shaper Group show, lies in source shape `source`.
pub(super) fn covers(source: &Node, point: Point) -> bool {
    // test-lint: allow uncut-outline the caller has found that the masks show the point
    b::node_outline(source).is_some_and(|(path, _)| path.to_bezpath().winding(point) != 0)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::SubPath;
    use vectorcraft_doc::NodeKind;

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
        assert!(shown_path(&masks, &path, far, "shaper.select").unwrap().subpaths.is_empty());
        let near = Rect::new(45.0, 45.0, 55.0, 55.0);
        let refused = shown_path(&masks, &path, near, "shaper.select").unwrap_err();
        assert!(refused.to_string().contains(TOO_MANY_OUTLINE_PARTS), "{refused}");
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
}
