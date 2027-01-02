//! What the clipping masks around a Live Paint group show of its faces and edges.

use std::borrow::Cow;

use kurbo::{Line, ParamCurve, PathSeg};
use vectorcraft_doc::GapOptions;
use vectorcraft_doc::hit::{AncestorClips, HitOptions, WHOLE_SEGMENT};

use super::clipped::{lines_of, try_shown};
use super::fill_area::Masks;
use super::lookup::{edges_along, faces_of, lp_segments};
use super::*;

/// How far (pt) the end of a drag's stretch lies inside the mask that ends it, so that a face or edge
/// that only touches the mask from outside is not crossed.
const INSIDE: f64 = 1e-6;

/// The clipping masks around `group`, following hit testing in outline view and on layers whose
/// Preview is off. Masks the view does not draw hide nothing.
pub fn live_paint_masks(doc: &Document, group: NodeId, isolation: Option<NodeId>, outline: bool) -> AncestorClips {
    masks_around(doc, group, HitOptions { scope: isolation, outline, ..Default::default() })
}

/// The clipping masks around object `id` in the view `opt`. Type in a mask clips by its glyph outlines, as
/// it is drawn, so the hole of a letter shows nothing.
pub fn masks_around(doc: &Document, id: NodeId, opt: HitOptions) -> AncestorClips {
    AncestorClips::by_type_outlines(doc, id, opt, vectorcraft_effects::clip_outline)
}

/// What decides which clipping masks are around an object ([`masks_key`]).
pub type MasksKey = (Option<NodeId>, bool, bool);

/// The key of the clipping masks around object `id` in the view `opt`: objects with one key have the same
/// masks. It holds the container, whether the object is its clipping path, which the container does not
/// clip, and whether the object is the isolated one, which is drawn in Preview in a layer whose Preview is
/// off.
pub fn masks_key(doc: &Document, id: NodeId, opt: HitOptions) -> MasksKey {
    let parent = doc.parent_of(id);
    let clips = parent.and_then(|p| doc.node(p)).and_then(Node::clipping_path).is_some_and(|m| m.id == id);
    (parent, clips, opt.scope == Some(id))
}

/// The face of `group` under `p` (front-most) among its faces that are not hidden, where `masks`
/// ([`live_paint_masks`]) show `p`. A point on the edge of a mask counts by the rule that puts a
/// point on the line between two faces in one of them, so a face that only meets the mask there is
/// not found.
pub fn shown_face_at<'a>(group: &'a Node, masks: &AncestorClips, p: Point) -> Option<&'a Arc<Node>> {
    visible_face_at(group, p).filter(|_| masks.contains(p))
}

/// Checks before making or merging a Live Paint group from `roots` (back to front) whether masks hide
/// the face at `p` in the view `opt`. Returns `Ok(false)` where the masks around the object whose place
/// the group takes hide `p`. Elsewhere it returns `Ok(true)` also when the paths enclose nothing or a path
/// cannot be cut to a mask in its object. The caller still has to look for the face in the group it makes.
/// Returns an error when the visibility map exceeds its limits, also where the paths enclose nothing.
pub fn made_face_shows(doc: &Document, roots: &[NodeId], p: Point, opt: HitOptions) -> Result<bool, po::TooManyPieces> {
    MadeFaces::new(doc, roots, opt).shows(p)
}

/// The paths that object `n` gives a Live Paint group made or merged from it, as the clipping masks in
/// it show them ([`shown_paths`]): its source paths when it is a Live Paint group.
pub(super) fn made_paths<'a>(doc: &Document, n: &'a Node, out: &mut Vec<ShownPath<'a>>) {
    if !is_live_paint(n) {
        return shown_paths(doc, n, out);
    }
    for s in sources(n).and_then(|g| g.children()).into_iter().flatten() {
        shown_paths(doc, s, out);
    }
}

/// Does path `path` alone enclose `p`? Only its closed subpaths do.
pub(super) fn closed_part_holds(path: &PathData, rule: FillRule, p: Point) -> bool {
    let closed = PathData::new(path.subpaths.iter().filter(|sp| sp.closed && sp.anchors.len() >= 2).cloned().collect());
    !closed.is_empty() && path_contains(&closed, rule, p)
}

/// What the faces at a point count of a path that a Live Paint group is made from.
#[derive(Clone, PartialEq)]
enum Counted {
    /// All of it: the masks around its object show the point.
    Whole,
    /// The parts of its outline that the masks show, which hide the point. The closed subpaths with these
    /// indices, in ascending order, are left out: each encloses the point by itself, where it is hidden.
    ShownParts(Vec<usize>),
}

/// A path that a Live Paint group is made from.
struct MadeSource {
    /// The index of its object in [`MadeFaces::masks`].
    root: usize,
    path: PathData,
    rule: FillRule,
}

/// Which faces of a Live Paint group show before the group is made or merged from objects. Reads the
/// masks and the paths once for any number of points.
pub(super) struct MadeFaces {
    /// The masks around each object, back to front.
    masks: Vec<AncestorClips>,
    /// The index in `masks` of the object whose place the group takes: the first Live Paint group, else
    /// the front-most object.
    target: usize,
    /// The paths of the objects; empty when nothing masks them.
    sources: Vec<MadeSource>,
    /// Whether a path could not be cut to a mask in its object, which the command reports.
    uncut: bool,
    /// The widest gap that paint stops at in the group ([`GapOptions::max_gap`]).
    max_gap: Option<f64>,
    /// The faces at the points asked for last, with what they count of each source, the latest first, at
    /// most [`Self::MAPS_KEPT`].
    shown: Vec<(Vec<Counted>, Result<BuilderMap, po::TooManyPieces>)>,
}

impl MadeFaces {
    /// How many maps are kept: the pointer crosses from face to face and back.
    const MAPS_KEPT: usize = 8;

    /// Prepares the objects `roots` (back to front) in the view `opt`.
    pub(super) fn new(doc: &Document, roots: &[NodeId], opt: HitOptions) -> Self {
        let masks: Vec<_> = roots.iter().map(|r| masks_around(doc, *r, opt)).collect();
        let first_live = roots.iter().position(|r| doc.node(*r).is_some_and(is_live_paint));
        let target = first_live.unwrap_or(roots.len().saturating_sub(1));
        let (mut found, mut uncut) = (vec![], false);
        if !masks.iter().all(AncestorClips::is_empty) {
            for (root, n) in roots.iter().enumerate().filter_map(|(i, r)| Some((i, doc.node(*r)?))) {
                let mut paths = vec![];
                made_paths(doc, n, &mut paths);
                uncut |= paths.iter().any(|s| s.uncut);
                found.extend(paths.into_iter().map(|s| MadeSource { root, path: s.path, rule: s.rule }));
            }
        }
        let live: Vec<_> = roots.iter().filter_map(|r| doc.node(*r)).filter(|n| is_live_paint(n)).map(Node::gap_options).collect();
        let max_gap = GapOptions::merged(&live).max_gap();
        Self { masks, target, sources: found, uncut, max_gap, shown: vec![] }
    }

    /// Whether the masks around the place where the group goes show `p`.
    fn target_shows(&self, p: Point) -> bool {
        self.masks.get(self.target).is_none_or(|m| m.contains(p))
    }

    /// Whether the face at `p` shows ([`Self::shows_face`]). Also true where the masks around the place
    /// where the group goes show `p` and the paths enclose nothing: the command then gives its own error.
    pub(super) fn shows(&mut self, p: Point) -> Result<bool, po::TooManyPieces> {
        if self.shows_face(p)? {
            return Ok(true);
        }
        let whole = vec![Counted::Whole; self.sources.len()];
        Ok(self.target_shows(p) && self.map_of(&whole)?.region_at(p).is_none())
    }

    /// Whether the face at `p`, a point that the paths enclose, shows. The masks around the place where
    /// the group goes must show `p`, and what the masks show of the paths must enclose it: the paths of
    /// the objects whose masks show `p`, with the parts that show of the other paths, except a subpath that
    /// encloses `p` by itself where it is hidden. True when a path could not be cut to a mask in its
    /// object, which the command reports.
    pub(super) fn shows_face(&mut self, p: Point) -> Result<bool, po::TooManyPieces> {
        if !self.target_shows(p) {
            return Ok(false);
        }
        // The mask decides at the point, as for a closed path and for the faces of a Live Paint group, also
        // where it hides the lines around the point.
        let shown: Vec<bool> = self.masks.iter().map(|m| m.contains(p)).collect();
        if self.uncut || shown.iter().all(|s| *s) {
            return Ok(true);
        }
        let (mut counted, mut enclosed) = (vec![], false);
        for s in &self.sources {
            let whole = shown.get(s.root) != Some(&false);
            // A hole of the path is a face as well.
            let holds = |sp: &SubPath| closed_part_holds(&PathData::single(sp.clone()), FillRule::NonZero, p);
            if whole {
                enclosed |= s.path.subpaths.iter().any(holds);
                counted.push(Counted::Whole);
            } else {
                let holding = s.path.subpaths.iter().enumerate().filter(|(_, sp)| holds(sp)).map(|(i, _)| i);
                counted.push(Counted::ShownParts(holding.collect()));
            }
        }
        if enclosed { Ok(true) } else { self.encloses(counted, p) }
    }

    /// Whether what `counted` names of each source encloses `p`.
    fn encloses(&mut self, counted: Vec<Counted>, p: Point) -> Result<bool, po::TooManyPieces> {
        let kept = match self.shown.iter().position(|(read, _)| *read == counted) {
            Some(i) => self.shown.remove(i),
            None => {
                let map = self.map_of(&counted);
                (counted, map)
            }
        };
        let encloses = kept.1.as_ref().map(|map| map.region_at(p).is_some()).map_err(|e| *e);
        self.shown.insert(0, kept);
        self.shown.truncate(Self::MAPS_KEPT);
        encloses
    }

    /// The faces of what `counted` names of each source.
    fn map_of(&self, counted: &[Counted]) -> Result<BuilderMap, po::TooManyPieces> {
        let mut left = po::SHAPE_BUILDER_MAX_MAP_EDGES;
        let mut shapes = vec![];
        for (s, c) in self.sources.iter().zip(counted) {
            let path = match c {
                Counted::Whole => s.path.clone(),
                Counted::ShownParts(hidden) => {
                    let Some(masks) = self.masks.get(s.root) else { continue };
                    let kept = s.path.subpaths.iter().enumerate().filter(|(i, _)| hidden.binary_search(i).is_err());
                    take_shown_outline(masks, &PathData::new(kept.map(|(_, sp)| sp.clone()).collect()), &mut left)?
                }
            };
            if !path.is_empty() {
                shapes.push(po::Shape::new(path, s.rule, shapes.len() as u64));
            }
        }
        if shapes.is_empty() {
            return Ok(BuilderMap::default());
        }
        let regions = match self.max_gap {
            Some(gap) => po::try_live_paint_with_gaps(&shapes, gap)?.0,
            None => po::try_live_paint(&shapes)?.0,
        };
        Ok(BuilderMap { regions: faces_of(regions), ..Default::default() })
    }
}

/// The outline that `masks` show, charging each visible segment to the map's remaining budget `left`.
fn take_shown_outline(masks: &AncestorClips, pd: &PathData, left: &mut usize) -> Result<PathData, po::TooManyPieces> {
    let mut subpaths = vec![];
    for sp in &pd.subpaths {
        let mut whole = true;
        let mut shown = outline_segments(sp).flat_map(|seg| {
            let ranges = masks.shown_ranges(&seg);
            whole &= ranges == [WHOLE_SEGMENT];
            ranges.into_iter().map(move |(from, to)| if (from, to) == WHOLE_SEGMENT { seg } else { seg.subsegment(from..to) })
        });
        let outline = BezPath::from_path_segments(shown.by_ref().take(*left).inspect(|_| *left -= 1));
        if shown.next().is_some() {
            return Err(po::TooManyPieces);
        }
        if whole {
            subpaths.push(sp.clone());
        } else {
            subpaths.extend(PathData::from_bezpath(&outline).subpaths);
        }
    }
    Ok(PathData::new(subpaths))
}

/// The segments of `sp`, each one without handles as a line. A piece cut from a line is then a line too.
/// Cut from the curve that [`SubPath::segment`] gives, the piece gets a handle at one end, and the planar
/// map of that piece and a line in the same place can miss the faces along them.
fn outline_segments(sp: &SubPath) -> impl Iterator<Item = PathSeg> {
    (0..sp.segment_count()).map(move |i| {
        let c = sp.segment(i);
        if sp.segment_is_line(i) { PathSeg::Line(Line::new(c.p0, c.p3)) } else { PathSeg::Cubic(c) }
    })
}

/// The segments of the outline of `pd` that `masks` show, in path order.
fn shown_outline(masks: &AncestorClips, pd: &PathData) -> impl Iterator<Item = PathSeg> {
    pd.subpaths.iter().flat_map(outline_segments).flat_map(move |seg| {
        masks.shown_ranges(&seg).into_iter().map(move |(from, to)| if (from, to) == WHOLE_SEGMENT { seg } else { seg.subsegment(from..to) })
    })
}

/// The edge of `group` whose part that `masks` ([`live_paint_masks`]) show is nearest to `p`, within
/// `tol`, with its distance. Only the edges that are not hidden and that `takes` accepts count, and
/// the first one wins a tie.
pub fn shown_edge_near<'a>(
    group: &'a Node,
    masks: &AncestorClips,
    p: Point,
    tol: f64,
    takes: impl Fn(NodeId) -> bool,
) -> Option<(&'a Arc<Node>, f64)> {
    let distance = |pd: &PathData| {
        if masks.is_empty() {
            return pd.nearest(p).map(|(.., d)| d).filter(|d| *d <= tol);
        }
        let shown = lp_segments(pd).into_iter().filter_map(|c| crate::direct::nearest_shown(Some(masks), c, p, tol));
        shown.map(|(_, d)| d).min_by(f64::total_cmp)
    };
    let near = edges(group).into_iter().filter(|e| e.visible && takes(e.id)).filter_map(|e| Some((e, distance(e.path_data()?)?)));
    near.min_by(|a, b| a.1.total_cmp(&b.1))
}

/// The stretches of the polylines `chunks` that `masks` ([`live_paint_masks`]) show, in order. A
/// chunk that a mask cuts gives one polyline for each part of it that shows.
pub fn shown_stretches<'a>(masks: &AncestorClips, chunks: &'a [Vec<Point>]) -> Cow<'a, [Vec<Point>]> {
    if masks.is_empty() {
        return Cow::Borrowed(chunks);
    }
    Cow::Owned(chunks.iter().flat_map(|chunk| stretches_of(masks, chunk, false)).collect())
}

/// The visible edges of `group` whose shown parts the shown stretches of `chunks` reach.
pub fn shown_edges_along<'a>(group: &'a Node, masks: &AncestorClips, chunks: &[Vec<Point>]) -> Vec<&'a Arc<Node>> {
    if masks.is_empty() {
        return visible_edges_along(group, chunks);
    }
    let stretches: Vec<_> = chunks.iter().flat_map(|chunk| stretches_of(masks, chunk, true)).collect();
    edges_along(group, &stretches, |pd| {
        lp_segments(pd).into_iter().flat_map(|c| masks.clip_segment(PathSeg::Cubic(c))).map(|s| s.to_cubic()).collect()
    })
}

/// Cuts the polyline to the fill for faces and includes the mask boundary for strokes.
fn stretches_of(masks: &AncestorClips, pts: &[Point], include_boundary: bool) -> Vec<Vec<Point>> {
    let contains = |p| if include_boundary { masks.contains_inclusive(p) } else { masks.contains(p) };
    let mut out: Vec<Vec<Point>> = vec![];
    // The stretch that reaches the current point of the polyline.
    let mut open: Vec<Point> = vec![];
    for pair in pts.windows(2) {
        let &[a, b] = pair else { continue };
        let line = kurbo::Line::new(a, b);
        let len = a.distance(b);
        if len == 0.0 {
            continue;
        }
        let seg = PathSeg::Line(line);
        let ranges = if include_boundary { masks.shown_ranges(&seg) } else { masks.filled_ranges(&seg) };
        if ranges.first().is_none_or(|(from, _)| *from > WHOLE_SEGMENT.0) {
            out.extend(take_stretch(&mut open));
        }
        for (from, to) in ranges {
            let inside = (INSIDE / len).min((to - from) / 4.0);
            if open.is_empty() {
                open.push(if from == WHOLE_SEGMENT.0 && contains(a) { a } else { line.eval(from + inside) });
            }
            if to == WHOLE_SEGMENT.1 && contains(b) {
                open.push(b);
            } else {
                open.push(line.eval(to - inside));
                out.extend(take_stretch(&mut open));
            }
        }
    }
    out.extend(take_stretch(&mut open));
    // A drag that has not moved is the point of its press.
    if out.is_empty()
        && let Some(&first) = pts.first()
        && contains(first)
    {
        out.push(vec![first]);
    }
    out
}

/// The points of `open`, which is empty afterward. None when it has none.
fn take_stretch(open: &mut Vec<Point>) -> Option<Vec<Point>> {
    (!open.is_empty()).then(|| std::mem::take(open))
}

/// Finds what a marquee touches of the parts of one Live Paint group where the clipping masks around
/// the group show them.
pub(super) struct ShownParts<'a> {
    doc: &'a Document,
    masks: AncestorClips,
    /// The group with the containers around it whose masks count.
    line: Vec<NodeId>,
    areas: Masks,
}

impl<'a> ShownParts<'a> {
    /// Prepares the masks around `group` for marquee hit testing in the view `opt`.
    pub(super) fn new(doc: &'a Document, group: &Node, opt: HitOptions) -> Self {
        let masks = masks_around(doc, group.id, opt);
        let mut line = vec![];
        if !masks.is_empty() {
            line = lines_of(doc, &[group]).pop().unwrap_or_default();
            // Outline view, and a layer whose Preview is off, leave out some masks.
            line.retain(|id| *id == group.id || !AncestorClips::as_drawn_where(doc, group.id, opt, |n| n.id == *id).is_empty());
        }
        Self { doc, masks, line, areas: Masks::new() }
    }

    /// Whether marquee `r` touches the path `pd` of a face (`face`) or an edge where it shows.
    pub(super) fn touched(&mut self, pd: &PathData, face: bool, r: Rect) -> bool {
        let holds_center = |pd: &PathData, rule: FillRule| face && path_contains(pd, rule, r.center());
        if !craft_geom::hit::intersects_rect(pd, r) && !holds_center(pd, FillRule::NonZero) {
            return false;
        }
        if self.masks.is_empty() {
            return true;
        }
        if !self.masks.may_show(r) {
            return false;
        }
        if !face {
            return self.outline_shows(pd, r);
        }
        let whole = po::Shape::new(pd.clone(), FillRule::NonZero, 0);
        match try_shown(self.doc, &self.line, whole, &mut self.areas) {
            Ok(Some(part)) => craft_geom::hit::intersects_rect(&part.path, r) || holds_center(&part.path, part.rule),
            Ok(None) => false,
            Err(_) => self.uncut_face_shows(pd, r),
        }
    }

    /// Whether a part of the outline `pd` that the masks show lies in `r` or crosses its sides.
    fn outline_shows(&self, pd: &PathData, r: Rect) -> bool {
        let outline = BezPath::from_path_segments(shown_outline(&self.masks, pd));
        craft_geom::hit::intersects_rect(&PathData::from_bezpath(&outline), r)
    }

    /// Whether `r` touches a face `pd` that could not be cut to a mask: its outline shows in `r`, or it
    /// shows at the center of `r`.
    fn uncut_face_shows(&self, pd: &PathData, r: Rect) -> bool {
        self.outline_shows(pd, r) || self.masks.contains(r.center()) && path_contains(pd, FillRule::NonZero, r.center())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cx, paint};
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Selection};

    /// The parts of [`masked_doc`].
    struct Parts {
        /// The group below the clip group, and its one face.
        below: NodeId,
        below_face: NodeId,
        /// The group in the clip group.
        masked: NodeId,
        left: NodeId,
        right: NodeId,
        middle_edge: NodeId,
        level_edge: NodeId,
        right_edge: NodeId,
    }

    /// Adds to `kids` a part of a Live Paint group with path `pd`, and returns its id.
    fn add(d: &mut Document, kids: &mut Vec<Arc<Node>>, name: &str, pd: PathData) -> NodeId {
        let mut part = Node::path(d.alloc_id(), pd, Appearance::default());
        part.name = Some(name.into());
        let id = part.id;
        kids.push(Arc::new(part));
        id
    }

    /// The Live Paint group of `kids`, with an empty sources group.
    fn live(d: &mut Document, mut kids: Vec<Arc<Node>>) -> Node {
        let mut hidden = Node::group(d.alloc_id(), vec![]);
        hidden.name = Some(SOURCES_NAME.into());
        hidden.visible = false;
        kids.insert(0, Arc::new(hidden));
        let mut group = Node::group(d.alloc_id(), kids);
        group.name = Some(LIVE_PAINT_NAME.into());
        group
    }

    fn clipped(d: &mut Document, group: Node, mask: PathData) {
        let clip = Node::path(d.alloc_id(), mask, Appearance::default());
        clipped_by(d, group, clip);
    }

    /// Adds a clip group of `group` and its clipping path `clip`.
    fn clipped_by(d: &mut Document, group: Node, mut clip: Node) {
        clip.set_clipping_path(true);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(group), Arc::new(clip)]);
        around.set_clips(true);
        d.insert(Some(d.layers[0].id), usize::MAX, around).unwrap();
    }

    /// The hole of a letter in a mask of type shows nothing of the group, and a drag across the letter
    /// has a stretch for each side of it.
    #[test]
    fn a_mask_of_type_hides_the_hole_of_a_letter() {
        use vectorcraft_doc::{CharStyle, TextObject};

        let mut d = Document::new(500.0, 500.0);
        let style = CharStyle { size: 200.0, ..Default::default() };
        let letter = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 300.0), "O", style))));
        let (outline, rule) = vectorcraft_effects::clip_outline(&letter).expect("the letter has an outline");
        let r = outline.bounding_box();
        let (hole, ink) = (r.center(), Point::new(r.x0 + 0.02 * r.width(), r.center().y));
        let holds = |p| path_contains(&PathData::from_bezpath(&outline), rule, p);
        assert!(!holds(hole) && holds(ink), "the letter is a ring in {r:?}");
        let mut kids = vec![];
        let face = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(0.0, 0.0, 500.0, 500.0)));
        let group = live(&mut d, kids);
        let id = group.id;
        clipped_by(&mut d, group, letter);
        let masks = live_paint_masks(&d, id, None, false);
        let group = d.node(id).unwrap();
        assert!(shown_face_at(group, &masks, hole).is_none());
        assert_eq!(shown_face_at(group, &masks, ink).map(|f| f.id), Some(face));
        assert_eq!([hole, ink].map(|p| live_paint_at(&d, p)), [None, Some(id)]);
        assert_eq!(shown_stretches(&masks, &[vec![ink, Point::new(r.x1, ink.y)]]).len(), 2);
        assert!(live_paint_masks(&d, id, None, true).contains(hole), "Outline view has no mask");

        let sel = Selection::default();
        let paint = paint();
        let cx = cx(&d, &sel, &paint);
        let mut t = LivePaintSelectionTool::default();
        assert_eq!(drag(&mut t, &cx, ink.into(), ink.into()), set(&[face]));
        let mut t = LivePaintSelectionTool::default();
        assert_ne!(drag(&mut t, &cx, hole.into(), hole.into()), set(&[face]));
    }

    /// Adds the lines `ends`, each `[x0, y0, x1, y1]`, in a clip group that shows `mask`, or in the layer
    /// without one. Returns their ids.
    fn lines(d: &mut Document, ends: &[[f64; 4]], mask: Option<Rect>) -> Vec<NodeId> {
        let layer = d.layers[0].id;
        let made: Vec<Node> = ends
            .iter()
            .map(|[x0, y0, x1, y1]| Node::path(d.alloc_id(), shapes::line(Point::new(*x0, *y0), Point::new(*x1, *y1)), Appearance::default()))
            .collect();
        let ids = made.iter().map(|n| n.id).collect();
        let Some(mask) = mask else {
            for n in made {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            return ids;
        };
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(mask), Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(d.alloc_id(), made.into_iter().chain([clip]).map(Arc::new).collect());
        around.set_clips(true);
        d.insert(Some(layer), usize::MAX, around).unwrap();
        ids
    }

    /// Lines that cross at (10, 10), (90, 10) and (50, 90), the level one last.
    const TRIANGLE: [[f64; 4]; 3] = [[5.0, 0.0, 55.0, 100.0], [95.0, 0.0, 45.0, 100.0], [0.0, 10.0, 100.0, 10.0]];

    /// The face that open paths enclose together shows where the parts that the masks show enclose it.
    #[test]
    fn a_face_made_from_lines_shows_where_what_is_shown_encloses_it() {
        let p = Point::new(50.0, 30.0);
        let away = Rect::new(-20.0, -20.0, 20.0, 120.0);
        let [left, right, level] = TRIANGLE;
        // The lines with the mask of each, and whether the face at `p` shows. The group takes the place of
        // the last line.
        type Case<'a> = (&'a str, &'a [([f64; 4], Option<Rect>)], bool);
        let beside = [200.0, 0.0, 200.0, 50.0];
        let beside_mask = Some(Rect::new(190.0, -5.0, 210.0, 55.0));
        let cases: [Case; 6] = [
            ("the place of the group is hidden", &[(left, None), (right, None), (level, None), (beside, beside_mask)], false),
            ("no masks", &[(left, None), (right, None), (level, None)], true),
            ("all hidden", &[(left, Some(away)), (right, Some(away)), (level, Some(away)), (beside, None)], false),
            ("one hidden", &[(level, Some(away)), (left, None), (right, None)], false),
            ("its mask shows the line", &[(level, Some(Rect::new(-20.0, 0.0, 120.0, 20.0))), (left, None), (right, None)], true),
            ("nothing encloses", &[(level, Some(away)), (left, None), (beside, None)], true),
        ];
        for (name, made, shows) in cases {
            let mut d = Document::new(500.0, 500.0);
            let roots: Vec<_> = made.iter().flat_map(|(ends, mask)| lines(&mut d, &[*ends], *mask)).collect();
            assert_eq!(made_face_shows(&d, &roots, p, HitOptions::default()), Ok(shows), "{name}");
            let outline = HitOptions { outline: true, ..Default::default() };
            assert_eq!(made_face_shows(&d, &roots, p, outline), Ok(true), "{name}: Outline view has no masks");
        }
    }

    /// Lines that show enclose a face also with lines in the same place that a mask cuts, below or above.
    #[test]
    fn shown_lines_enclose_a_face_over_cut_lines_in_the_same_place() {
        let cut = Some(Rect::new(-20.0, -20.0, 20.0, 120.0));
        let [left, _, level] = TRIANGLE;
        for (name, hidden) in [("left", &[left][..]), ("level", &[level]), ("all", &TRIANGLE)] {
            for below in [true, false] {
                let mut d = Document::new(500.0, 500.0);
                let mut roots = if below { lines(&mut d, hidden, cut) } else { vec![] };
                roots.extend(lines(&mut d, &TRIANGLE, None));
                if !below {
                    roots.extend(lines(&mut d, hidden, cut));
                    // The group takes the place of the front-most object, which shows.
                    roots.extend(lines(&mut d, &[[200.0, 0.0, 200.0, 50.0]], None));
                }
                let mut faces = MadeFaces::new(&d, &roots, HitOptions::default());
                assert_eq!(faces.shows_face(Point::new(50.0, 30.0)), Ok(true), "{name}, below: {below}");
                assert_eq!(faces.shows_face(Point::new(150.0, 30.0)), Ok(false), "{name}, below: {below}: beside the triangle");
            }
        }
    }

    /// What a mask shows of a line is a line without handles; what it shows of a curve is a curve.
    #[test]
    fn a_piece_cut_from_a_line_is_a_line() {
        let mut d = Document::new(500.0, 500.0);
        let [x0, y0, x1, y1] = TRIANGLE[0];
        let mut path = shapes::line(Point::new(x0, y0), Point::new(x1, y1));
        let curve = kurbo::CubicBez::new((5.0, 0.0), (10.0, 40.0), (30.0, 70.0), (55.0, 100.0));
        path.subpaths.extend(PathData::from_bezpath(&BezPath::from_path_segments([PathSeg::Cubic(curve)].into_iter())).subpaths);
        let node = Node::path(d.alloc_id(), path.clone(), Appearance::default());
        let id = node.id;
        clipped(&mut d, node, shapes::rectangle(Rect::new(-20.0, -20.0, 20.0, 120.0)));
        let masks = masks_around(&d, id, HitOptions::default());

        let taken = take_shown_outline(&masks, &path, &mut 10).unwrap();
        assert_eq!(taken.subpaths.iter().map(|sp| (sp.segment_count(), sp.segment_is_line(0))).collect::<Vec<_>>(), [(1, true), (1, false)]);
        let end = taken.subpaths[0].segment(0).p3;
        assert!(end.distance(Point::new(20.0, 30.0)) < 1e-3, "{end:?}");
        assert_eq!(shown_outline(&masks, &path).map(|seg| matches!(seg, PathSeg::Line(_))).collect::<Vec<_>>(), [true, false]);
    }

    /// Lines that show enclose a face together, also where a closed path that is hidden there encloses it.
    #[test]
    fn shown_lines_enclose_a_face_over_a_hidden_path() {
        let mut d = Document::new(500.0, 500.0);
        let hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default());
        let mut roots = vec![hidden.id];
        clipped(&mut d, hidden, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 100.0)));
        roots.extend(lines(&mut d, &TRIANGLE, None));
        let mut faces = MadeFaces::new(&d, &roots, HitOptions::default());
        assert_eq!(faces.shows(Point::new(50.0, 30.0)), Ok(true), "in the triangle");
        assert_eq!(faces.shows(Point::new(150.0, 30.0)), Ok(false), "only the hidden path encloses it");
        assert_eq!(faces.shows(Point::new(50.0, 30.0)), Ok(true), "asked again");
        faces.uncut = true;
        assert_eq!(faces.shows(Point::new(150.0, 30.0)), Ok(true), "the command reports a path that was not cut");
    }

    /// An open subpath that shows still encloses a face with other lines when a closed subpath of the same path
    /// encloses the point where it is hidden.
    #[test]
    fn a_shown_line_counts_beside_a_hidden_outline_of_its_path() {
        let [left, right, [x0, y0, x1, y1]] = TRIANGLE;
        for (with_line, shows) in [(true, true), (false, false)] {
            let mut d = Document::new(500.0, 500.0);
            let mut path = shapes::rectangle(Rect::new(-50.0, -50.0, 200.0, 150.0));
            if with_line {
                path.subpaths.extend(shapes::line(Point::new(x0, y0), Point::new(x1, y1)).subpaths);
            }
            let node = Node::path(d.alloc_id(), path, Appearance::default());
            let mut roots = vec![node.id];
            clipped(&mut d, node, shapes::rectangle(Rect::new(-20.0, 0.0, 120.0, 20.0)));
            roots.extend(lines(&mut d, &[left, right], None));
            let mut faces = MadeFaces::new(&d, &roots, HitOptions::default());
            assert_eq!(faces.shows_face(Point::new(50.0, 30.0)), Ok(shows), "with the line: {with_line}");
            assert_eq!(faces.shows_face(Point::new(150.0, 30.0)), Ok(false), "only the hidden outline encloses it");
        }
    }

    /// The hole of a ring does not show where a mask hides it, also when the mask shows the ring around it.
    #[test]
    fn a_masked_ring_does_not_show_its_hole() {
        let mut d = Document::new(500.0, 500.0);
        let ring = |outer: Rect, hole: Rect| {
            let (mut path, mut hole) = (shapes::rectangle(outer), shapes::rectangle(hole));
            hole.subpaths.iter_mut().for_each(SubPath::reverse);
            path.subpaths.extend(hole.subpaths);
            path
        };
        let path = ring(Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(30.0, 30.0, 70.0, 70.0));
        let node = Node::path(d.alloc_id(), path, Appearance::default());
        let mut roots = vec![node.id];
        clipped(&mut d, node, ring(Rect::new(-10.0, -10.0, 110.0, 110.0), Rect::new(40.0, 40.0, 60.0, 60.0)));
        roots.extend(lines(&mut d, &[[200.0, 0.0, 200.0, 50.0]], None));
        let mut faces = MadeFaces::new(&d, &roots, HitOptions::default());
        assert_eq!(faces.shows_face(Point::new(50.0, 50.0)), Ok(false), "the mask hides the middle of the hole");
        assert_eq!(faces.shows_face(Point::new(35.0, 50.0)), Ok(true), "the mask shows the side of the hole");
    }

    /// Separate parts of a mask can each spend a piece of the same map budget on one segment.
    #[test]
    fn clipped_outlines_share_the_piece_budget() {
        let mut d = Document::new(100.0, 100.0);
        let path = shapes::line(Point::new(0.0, 10.0), Point::new(100.0, 10.0));
        let line = Node::path(d.alloc_id(), path.clone(), Appearance::default());
        let id = line.id;
        let mut mask = shapes::rectangle(Rect::new(10.0, 0.0, 20.0, 20.0));
        mask.subpaths.extend(shapes::rectangle(Rect::new(30.0, 0.0, 40.0, 20.0)).subpaths);
        clipped(&mut d, line, mask);
        let masks = masks_around(&d, id, HitOptions::default());
        let mut left = 3;
        assert_eq!(take_shown_outline(&masks, &path, &mut left).unwrap().subpaths.len(), 2);
        assert_eq!(take_shown_outline(&masks, &path, &mut left), Err(po::TooManyPieces));
    }

    /// A closed subpath stays closed if all of it shows and becomes open where a mask cuts it.
    #[test]
    fn shown_outlines_keep_whole_contours_closed() {
        let mut d = Document::new(100.0, 100.0);
        let whole = shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
        let cut = shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
        let mut path = whole.clone();
        path.subpaths.extend(cut.subpaths);
        let node = Node::path(d.alloc_id(), path.clone(), Appearance::default());
        let id = node.id;
        clipped(&mut d, node, shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 50.0)));
        let masks = masks_around(&d, id, HitOptions::default());
        let mut left = whole.subpaths[0].segment_count();
        assert_eq!(take_shown_outline(&masks, &whole, &mut left), Ok(whole.clone()));
        assert_eq!(left, 0);
        let shown = take_shown_outline(&masks, &path, &mut 10).unwrap();
        assert_eq!(shown.subpaths[0], whole.subpaths[0]);
        assert!(!shown.subpaths[1..].is_empty());
        assert!(shown.subpaths[1..].iter().all(|sp| !sp.closed));
    }

    /// Hidden lines with a gap enclose a face when the Live Paint group they merge into stops paint at the
    /// gap.
    #[test]
    fn a_face_closed_by_gap_detection_is_hidden_with_its_lines() {
        for detect in [true, false] {
            let mut d = Document::new(500.0, 500.0);
            let ends = [[0.0, 0.0, 100.0, 0.0], [100.0, 0.0, 100.0, 60.0], [100.0, 60.0, 0.0, 60.0], [0.0, 60.0, 0.0, 2.0]];
            let mut roots = lines(&mut d, &ends, Some(Rect::new(-5.0, -5.0, 5.0, 65.0)));
            let mut target = live(&mut d, vec![]);
            target.extras_mut().live_paint_gaps = Some(Box::new(GapOptions { detect, ..Default::default() }));
            roots.push(target.id);
            d.insert(Some(d.layers[0].id), usize::MAX, target).unwrap();
            let shows = made_face_shows(&d, &roots, Point::new(50.0, 30.0), HitOptions::default());
            assert_eq!(shows, Ok(!detect), "without Gap Detection there is no face to hide");
        }
    }

    /// The Bucket makes no group from lines that are hidden where they enclose the click, and reads the
    /// masks again after an edit.
    #[test]
    fn the_bucket_skips_a_face_of_hidden_lines() {
        let masked = |mask: Rect| {
            let mut d = Document::new(500.0, 500.0);
            let mut roots = lines(&mut d, &TRIANGLE, Some(mask));
            roots.extend(lines(&mut d, &[[200.0, 0.0, 200.0, 50.0]], None));
            (d, roots)
        };
        let fills = |acts: Vec<Action>| acts.iter().any(|a| matches!(a, Action::Exec(id, _) | Action::Preview(id, _) if id == "livePaint.fill"));
        let (mut d, roots) = masked(Rect::new(-20.0, -20.0, 20.0, 120.0));
        let mut sel = Selection::default();
        sel.set(roots.clone());
        let paint = paint();
        let mut t = LivePaintBucketTool::default();
        assert_eq!(drag(&mut t, &cx(&d, &sel, &paint), (50.0, 30.0), (50.0, 30.0)), vec![]);
        let outline = ToolContext { outline: true, ..cx(&d, &sel, &paint) };
        assert!(fills(drag(&mut t, &outline, (50.0, 30.0), (50.0, 30.0))), "Outline view has no mask");
        assert_eq!(drag(&mut t, &cx(&d, &sel, &paint), (50.0, 30.0), (50.0, 30.0)), vec![]);

        // The same objects in the same document, with a wider mask.
        let (edited, ids) = masked(Rect::new(-20.0, -20.0, 120.0, 120.0));
        assert_eq!(ids, roots);
        d = edited;
        let after = ToolContext { revision: (1, 0), ..cx(&d, &sel, &paint) };
        assert!(fills(drag(&mut t, &after, (50.0, 30.0), (50.0, 30.0))), "the wider mask shows the face");
    }

    /// A marquee and a click find a face in a letter that an inline graphic in the mask moves.
    #[test]
    fn a_mask_of_type_counts_with_its_inline_graphics() {
        use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextObject, TextRun};

        let mut d = Document::new(500.0, 500.0);
        // A graphic that is not measured is as wide as it is tall, so one twice as wide moves the letter.
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Appearance::default());
        d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(bar) });
        let style = CharStyle { size: 200.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(100.0, 300.0), "O", style.clone());
        text.runs.insert(0, TextRun::inline(InlineArt::new("Bar"), style));
        let letter = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))));
        let holds =
            |mask: &Node, p| vectorcraft_effects::clip_outline(mask).is_some_and(|(bp, rule)| path_contains(&PathData::from_bezpath(&bp), rule, p));
        let resolved = d.inline_resolved_art(&letter).expect("the bounds are not read yet");
        let r = vectorcraft_effects::clip_outline(&resolved).expect("the type has an outline").0.bounding_box();
        // On the right side of the letter, in the middle of its height.
        let ink = Point::new(r.x1 - 5.0, 230.0);
        assert!(holds(&resolved, ink) && !holds(&letter, ink), "the graphic moves the letter to {r:?}");
        let mut kids = vec![];
        let whole = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 500.0));
        let face = add(&mut d, &mut kids, FACE_NAME, whole.clone());
        let group = live(&mut d, kids);
        let id = group.id;
        clipped_by(&mut d, group, Arc::unwrap_or_clone(letter));
        let masks = live_paint_masks(&d, id, None, false);
        let group = d.node(id).unwrap();
        assert_eq!(shown_face_at(group, &masks, ink).map(|f| f.id), Some(face));
        let marquee = Rect::new(ink.x - 0.5, ink.y - 0.5, ink.x + 0.5, ink.y + 0.5);
        assert!(ShownParts::new(&d, group, HitOptions::default()).touched(&whole, true, marquee));
    }

    /// A Live Paint group of one face from x 65 to 100, 50 pt tall. In front of it, in a clip group
    /// that shows the left 60 pt, one with two faces 50 pt wide, a level edge at y 40 across both,
    /// and upright edges at x 50 and x 100.
    fn masked_doc() -> (Document, Parts) {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let mut kids = vec![];
        let below_face = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(65.0, 0.0, 100.0, 50.0)));
        let group = live(&mut d, kids);
        let below = group.id;
        d.insert(Some(layer), usize::MAX, group).unwrap();
        let mut kids = vec![];
        let left = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)));
        let right = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 50.0)));
        let line = |x0: f64, y0: f64, x1: f64, y1: f64| shapes::line(Point::new(x0, y0), Point::new(x1, y1));
        let middle_edge = add(&mut d, &mut kids, EDGE_NAME, line(50.0, 0.0, 50.0, 50.0));
        let level_edge = add(&mut d, &mut kids, EDGE_NAME, line(0.0, 40.0, 100.0, 40.0));
        let right_edge = add(&mut d, &mut kids, EDGE_NAME, line(100.0, 0.0, 100.0, 50.0));
        let group = live(&mut d, kids);
        let masked = group.id;
        clipped(&mut d, group, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)));
        (d, Parts { below, below_face, masked, left, right, middle_edge, level_edge, right_edge })
    }

    fn drag(t: &mut dyn Tool, cx: &ToolContext, from: (f64, f64), to: (f64, f64)) -> Vec<Action> {
        let mut acts = t.pointer(cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        if from != to {
            acts.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1)));
        }
        acts.extend(t.pointer(cx, &PointerEvent::new(PointerKind::Up, to.0, to.1)));
        acts
    }

    fn set(ids: &[NodeId]) -> Vec<Action> {
        vec![Action::Exec("select.set".into(), json!({ "ids": json_ids(ids) }))]
    }

    #[test]
    fn layer_preview_and_template_control_live_paint_masks() {
        let (mut d, parts) = masked_doc();
        let hidden = Point::new(90.0, 20.0);
        assert!(!live_paint_masks(&d, parts.masked, None, false).contains(hidden));

        let layer = d.layers[0].id;
        let NodeKind::Layer { preview, .. } = &mut d.node_mut(layer).unwrap().kind else { panic!("expected a layer") };
        *preview = false;
        assert!(live_paint_masks(&d, parts.masked, None, false).is_empty());

        let NodeKind::Layer { preview, template, .. } = &mut d.node_mut(layer).unwrap().kind else { panic!("expected a layer") };
        *preview = true;
        *template = true;
        let masks = live_paint_masks(&d, parts.masked, None, true);
        assert!(masks.contains(Point::new(25.0, 20.0)));
        assert!(!masks.contains(hidden));
    }

    /// A click where the mask hides the group reaches the group below. An edge is reached by its
    /// part that shows, also from outside the mask. In outline view the mask hides nothing.
    #[test]
    fn selection_clicks_reach_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        for ((x, y), part) in [
            ((25.0, 20.0), parts.left),
            ((55.0, 20.0), parts.right),
            ((51.0, 20.0), parts.middle_edge),
            ((90.0, 20.0), parts.below_face),
            ((99.0, 20.0), parts.below_face),
            ((63.0, 40.0), parts.level_edge),
            ((70.0, 40.0), parts.below_face),
        ] {
            assert_eq!(drag(&mut t, &cx, (x, y), (x, y)), set(&[part]), "({x}, {y})");
        }
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, (90.0, 20.0), (90.0, 20.0)), set(&[parts.right]));
        assert_eq!(drag(&mut t, &cx, (99.0, 20.0), (99.0, 20.0)), set(&[parts.right_edge]));
    }

    /// A marquee takes the faces and edges that show in it.
    #[test]
    fn a_selection_marquee_takes_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        assert_eq!(drag(&mut t, &cx, (65.0, 5.0), (95.0, 45.0)), set(&[parts.below_face]));
        assert_eq!(drag(&mut t, &cx, (52.0, 5.0), (90.0, 20.0)), set(&[parts.below_face, parts.right]));
        let shown = [parts.below_face, parts.left, parts.right, parts.middle_edge, parts.level_edge];
        assert_eq!(drag(&mut t, &cx, (-10.0, -10.0), (200.0, 100.0)), set(&shown));
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, (65.0, 5.0), (95.0, 45.0)), set(&[parts.below_face, parts.right, parts.level_edge]));
    }

    #[test]
    fn a_marquee_inside_a_mask_hole_skips_the_face_in_it() {
        let mut d = Document::new(500.0, 500.0);
        let mut kids = vec![];
        let face = add(&mut d, &mut kids, FACE_NAME, shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0)));
        let group = live(&mut d, kids);
        let mask = BezPath::from_svg("M0 0 H100 V100 H0 Z M20 20 V80 H80 V20 Z").unwrap();
        clipped(&mut d, group, PathData::from_bezpath(&mask));
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintSelectionTool::default();
        let (from, to) = ((25.0, 25.0), (75.0, 75.0));
        assert_eq!(drag(&mut t, &cx, from, to), [Action::Exec("select.none".into(), json!({}))]);
        cx.outline = true;
        assert_eq!(drag(&mut t, &cx, from, to), set(&[face]));
    }

    /// The Live Paint Bucket paints the group below where the mask hides the group in front, and
    /// tells the command when the view is in outline.
    #[test]
    fn the_bucket_paints_what_a_mask_shows() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        let mut pressed = |cx: &ToolContext, x: f64| {
            let acts = drag(&mut t, cx, (x, 20.0), (x, 20.0));
            let [Action::Begin(_), Action::Preview(id, params), Action::Commit] = acts.as_slice() else { panic!("{acts:?}") };
            assert_eq!(id, "livePaint.fill");
            (params["group"].as_u64(), params.get("outline").cloned())
        };
        assert_eq!(pressed(&cx, 25.0), (Some(parts.masked.0), None));
        assert_eq!(pressed(&cx, 90.0), (Some(parts.below.0), None));
        cx.outline = true;
        assert_eq!(pressed(&cx, 90.0), (Some(parts.masked.0), Some(json!(true))));
    }

    #[test]
    fn bucket_stroke_gestures_use_the_shown_edges() {
        let (d, parts) = masked_doc();
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        let ev = |kind, x, y| PointerEvent::new(kind, x, y).with_mods(Mods { shift: true, ..Default::default() });
        for (kind, x, y) in [
            (PointerKind::Down, 50.0, 20.0),
            (PointerKind::Up, 50.0, 20.0),
            (PointerKind::Down, 50.0, 20.0),
            (PointerKind::Drag, 55.0, 40.0),
            (PointerKind::Drag, 100.0, 40.0),
            (PointerKind::Up, 50.0, 20.0),
        ] {
            t.pointer(&cx, &ev(kind, x, y));
        }
        let acts = t.pointer(&cx, &ev(PointerKind::DoubleClick, 50.0, 20.0));
        let [Action::Exec(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["group"], json!(parts.masked.0));
        assert_eq!(params["through"], json!([parts.level_edge.0]));

        cx.outline = true;
        let acts = t.pointer(&cx, &ev(PointerKind::Down, 100.0, 20.0));
        let [Action::Begin(_), Action::Preview(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["outline"], json!(true));
        t.pointer(&cx, &ev(PointerKind::Up, 100.0, 20.0));
        let acts = t.pointer(&cx, &ev(PointerKind::DoubleClick, 100.0, 20.0));
        let [Action::Exec(id, params)] = acts.as_slice() else { panic!("{acts:?}") };
        assert_eq!(id, "livePaint.strokeEdge");
        assert_eq!(params["outline"], json!(true));
    }

    /// Over the hidden part of a selected path in a clip group, the Bucket highlights no region and a
    /// press makes no group.
    #[test]
    fn the_bucket_makes_no_group_where_a_mask_hides_the_selected_path() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default_art());
        let id = art.id;
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)), Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(clip)]);
        around.set_clips(true);
        d.insert(Some(layer), usize::MAX, around).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.set([id]);
        let cx = cx(&d, &s, &p);
        let mut t = LivePaintBucketTool::default();
        for (x, cursor, presses) in [(30.0, Cursor::LivePaintBucketFace, true), (90.0, Cursor::LivePaintBucket, false)] {
            t.pointer(&cx, &PointerEvent::new(PointerKind::Move, x, 20.0));
            assert_eq!(matches!(t.hover, LpHover::Region(_)), presses, "{x}");
            assert_eq!(t.cursor(&cx, Point::new(x, 20.0), Mods::default()), cursor, "{x}");
            let acts = drag(&mut t, &cx, (x, 20.0), (x, 20.0));
            assert_eq!(matches!(acts.as_slice(), [Action::Begin(_), Action::Preview(..), Action::Commit]), presses, "{acts:?}");
        }
    }

    /// A point on the edge of the mask that runs along the line between two faces is in neither the
    /// face the mask hides nor an edge that only meets the mask there.
    #[test]
    fn a_face_and_an_edge_that_only_meet_the_mask_are_not_reached() {
        let (d, parts) = masked_doc();
        let group = d.node(parts.masked).unwrap();
        let mask = |x0: f64, x1: f64| {
            let mut clip = Node::path(NodeId(9000), shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), Appearance::default());
            clip.set_clipping_path(true);
            let mut around = Node::group(NodeId(9001), vec![Arc::new(group.clone()), Arc::new(clip)]);
            around.set_clips(true);
            AncestorClips::of_lineage(&[&around, group], HitOptions::default())
        };
        let seam = Point::new(50.0, 20.0);
        assert!(shown_face_at(group, &mask(0.0, 50.0), seam).is_none());
        assert_eq!(shown_face_at(group, &mask(0.0, 51.0), seam).map(|f| f.id), Some(parts.right));
        // The level edge starts where the mask on its left ends.
        let left = vec![vec![Point::new(-10.0, 40.0), Point::new(0.0, 40.0)]];
        assert_eq!(visible_edges_along(group, &left).iter().map(|e| e.id).collect::<Vec<_>>(), [parts.level_edge]);
        assert!(shown_edges_along(group, &mask(-20.0, 0.0), &left).is_empty());
    }

    /// A mask with a lower edge at `y` that steps down to 50 pt at x 80.
    fn stepped_mask(group: &Node, y: f64) -> AncestorClips {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for p in [(100.0, 0.0), (100.0, 50.0), (80.0, 50.0), (80.0, y), (0.0, y)] {
            path.line_to(p);
        }
        path.close_path();
        let mut clip = Node::path(NodeId(9000), PathData::from_bezpath(&path), Appearance::default());
        clip.set_clipping_path(true);
        let mut around = Node::group(NodeId(9001), vec![Arc::new(group.clone()), Arc::new(clip)]);
        around.set_clips(true);
        AncestorClips::of_lineage(&[&around, group], HitOptions::default())
    }

    #[test]
    fn a_drag_only_reaches_the_shown_part_of_an_edge() {
        let (d, parts) = masked_doc();
        let group = d.node(parts.masked).unwrap();
        let masks = stepped_mask(group, 40.0 - 0.00005);
        let y = 39.99994;
        let drag = |a, b| vec![vec![Point::new(a, y), Point::new(b, y)]];
        let near = drag(10.0, 20.0);
        assert_eq!(visible_edges_along(group, &near)[0].id, parts.level_edge);
        assert!(shown_edges_along(group, &masks, &near).is_empty());
        assert_eq!(shown_edges_along(group, &masks, &drag(85.0, 95.0))[0].id, parts.level_edge);
    }

    #[test]
    fn a_drag_down_the_right_mask_boundary_reaches_both_edges() {
        let mut d = Document::new(500.0, 500.0);
        let mut kids = vec![];
        let edge = |y0, y1| shapes::line(Point::new(60.0, y0), Point::new(60.0, y1));
        let top = add(&mut d, &mut kids, EDGE_NAME, edge(0.0, 25.0));
        let bottom = add(&mut d, &mut kids, EDGE_NAME, edge(25.0, 50.0));
        let group = live(&mut d, kids);
        let id = group.id;
        clipped(&mut d, group, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0)));
        let masks = live_paint_masks(&d, id, None, false);
        let path = [vec![Point::new(60.0, 5.0), Point::new(60.0, 45.0)]];
        let reached = shown_edges_along(d.node(id).unwrap(), &masks, &path);
        assert_eq!(reached.iter().map(|e| e.id).collect::<Vec<_>>(), [top, bottom]);
    }

    #[test]
    fn a_drag_along_an_excluded_boundary_keeps_its_inside_stretch() {
        let (d, parts) = masked_doc();
        let masks = stepped_mask(d.node(parts.masked).unwrap(), 40.0);
        let path = [vec![Point::new(10.0, 40.0), Point::new(90.0, 40.0)]];
        let cut = shown_stretches(&masks, &path);
        let [inside] = cut.as_ref() else { panic!("{cut:?}") };
        let [start, end] = inside.as_slice() else { panic!("{inside:?}") };
        assert!(start.x > 80.0 && start.distance(Point::new(80.0, 40.0)) < 1e-5, "{start:?}");
        assert_eq!(*end, path[0][1]);
    }

    /// A face that cannot be cut to its mask counts by its outline and by the center of the marquee,
    /// each where it shows.
    #[test]
    fn a_face_that_cannot_be_cut_counts_where_it_shows() {
        let (d, parts) = masked_doc();
        let shown = ShownParts::new(&d, d.node(parts.masked).unwrap(), HitOptions::default());
        let right = d.node(parts.right).and_then(Node::path_data).unwrap();
        assert!(!shown.uncut_face_shows(right, Rect::new(70.0, 10.0, 110.0, 30.0)), "its outline is hidden there");
        assert!(!shown.uncut_face_shows(right, Rect::new(70.0, 10.0, 90.0, 30.0)), "its inside is hidden there");
        assert!(shown.uncut_face_shows(right, Rect::new(45.0, 10.0, 80.0, 30.0)), "its left side shows");
        assert!(shown.uncut_face_shows(right, Rect::new(52.0, 10.0, 58.0, 30.0)), "its inside shows");
    }

    /// A drag that leaves the mask and comes back gives a stretch for each part that shows.
    #[test]
    fn a_drag_is_cut_to_the_stretches_a_mask_shows() {
        let (d, parts) = masked_doc();
        let masks = live_paint_masks(&d, parts.masked, None, false);
        let chunk = |pts: &[(f64, f64)]| vec![pts.iter().map(|&p| Point::from(p)).collect::<Vec<_>>()];
        let path = chunk(&[(25.0, 20.0), (90.0, 20.0), (90.0, 10.0), (30.0, 10.0), (20.0, 10.0)]);
        let cut = shown_stretches(&masks, &path);
        let [out, back] = cut.as_ref() else { panic!("{cut:?}") };
        let near = |got: &[Point], want: &[(f64, f64)]| {
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!(g.distance(Point::from(*w)) < 1e-5, "{got:?}");
            }
        };
        near(out, &[(25.0, 20.0), (60.0, 20.0)]);
        near(back, &[(60.0, 10.0), (30.0, 10.0), (20.0, 10.0)]);
        assert!(out[1].x < 60.0 && back[0].x < 60.0, "the ends lie inside the mask: {cut:?}");
        // A press that has not moved is a point.
        let press = chunk(&[(25.0, 20.0)]);
        assert_eq!(shown_stretches(&masks, &press).as_ref(), press);
        assert_eq!(shown_stretches(&masks, &chunk(&[(90.0, 20.0)])).as_ref(), Vec::<Vec<Point>>::new());
        // A drag that ends on the edge of the mask stops inside it, and one along that edge is not
        // in the art inside it.
        let cut = shown_stretches(&masks, &chunk(&[(25.0, 20.0), (60.0, 20.0), (60.0, 30.0)])).into_owned();
        let [out] = cut.as_slice() else { panic!("{cut:?}") };
        near(out, &[(25.0, 20.0), (60.0, 20.0)]);
        assert!(out[1].x < 60.0, "{out:?}");
        // Without masks, the path stays as it is.
        assert_eq!(shown_stretches(&AncestorClips::default(), &path).as_ref(), path);
    }
}
