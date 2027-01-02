use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;
use std::sync::OnceLock;

use vectorcraft_doc::SymbolBoxes;
use vectorcraft_doc::hit::{AncestorClips, drawn_transform, placed_keys, placed_within};

use super::snap::{Leave, meeting, seg_direction, touch_params};
use super::{
    Affine, Arc, BezPath, Document, FontDb, GlyphSnap, GuideStyle, Handle, HashSet, HitOptions, Line, Node, NodeId, NodeKind, OrientedBox, Overlay,
    ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Ruler, Selection, Shape, SubPath, ToolContext, Vec2, layout_text,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Anchor,
    Center,
    /// A corner of the box of an image, placed file, type or symbol instance, as it is drawn
    /// ([`box_corners`]).
    Corner,
    Edge,
    Artboard,
    Bleed,
    /// A user slice's edge, with Snap to Slices on.
    Slice,
    Guide,
    Glyph,
}

impl Kind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Kind::Anchor => "anchor",
            Kind::Center => "center",
            Kind::Corner => "corner",
            Kind::Edge => "path",
            Kind::Artboard => "artboard",
            Kind::Bleed => "bleed",
            Kind::Slice => "slice",
            Kind::Guide => "guide",
            Kind::Glyph => "glyph",
        }
    }
}

/// Which entries of the [`Targets`] lists of the same names come from guide objects (paths made into
/// guides).
#[derive(Clone)]
pub(super) struct GuideObjects {
    points: Copies<PointKey>,
    xs: Copies<LineKey>,
    ys: Copies<LineKey>,
    segments: Copies<[[u64; 2]; 4]>,
    sides: Copies<[[u64; 2]; 4]>,
}

/// By the key of an entry, which of the entries with that key are meant: 0 for the first, in
/// ascending order. Art and a guide object may give entries alike, and sorting a list by what its
/// keys hold keeps the order of those.
type Copies<K> = HashMap<K, Vec<usize>>;
type PointKey = ([u64; 2], Kind);
type LineKey = (u64, [u64; 2], Kind);
/// The anchors that a drag moved, by object, subpath and index, and the one place they are at.
type MovedAnchors<'a> = (&'a HashSet<(NodeId, usize, usize)>, Point);

/// Targets gathered for a gesture, with a copy without the guides made once they are hidden.
pub(crate) struct ShownTargets {
    pub(super) all: Targets,
    without_hidden: OnceLock<Targets>,
}

impl ShownTargets {
    pub(crate) fn new(all: Targets) -> Self {
        Self { all, without_hidden: OnceLock::new() }
    }

    pub(crate) fn of(&self, cx: &ToolContext) -> &Targets {
        if !self.all.holds_hidden_guides(cx) {
            return &self.all;
        }
        self.without_hidden.get_or_init(|| {
            let mut t = self.all.clone();
            t.forget_hidden_guides(cx);
            t
        })
    }
}

/// A snapped point, its guides, its held axes, and its owner.
pub(super) type SnapHit = (Point, Vec<Overlay>, [bool; 2], Option<NodeId>);

/// Snap targets gathered from the document (excluding the objects being edited).
#[derive(Clone, Default)]
pub struct Targets {
    pub(super) points: Vec<(Point, Kind)>,
    pub(super) xs: Vec<(f64, Point, Kind)>,
    pub(super) ys: Vec<(f64, Point, Kind)>,
    /// Path segments and their control bounds, which a point lands on ("path"): gathered only for
    /// dragged anchors ([`Self::for_anchor_drag`]), drawn points ([`Self::for_drawing`]), selections
    /// moved by an anchor or landing by their nearest one ([`Self::for_move_by_anchor`]) and a
    /// transform tool's reference point ([`Self::near`], [`Self::for_reference_point`]).
    pub(super) segments: Vec<(Rect, PathSeg)>,
    /// The pieces among them of segments that clipping masks cut, by where they are in that list, with the
    /// middle of the whole segment ([`halfway`]) when it shows: a piece's own middle is no target.
    pub(super) cut: HashMap<usize, Option<Point>>,
    /// The corners of boxes that are not turned ([`box_corners`]), which only moved art lands on
    /// ([`Self::snap_moved_art`]), at most [`BUDGET`]: any other snap lines up with their edges.
    pub(super) upright_corners: Vec<Point>,
    /// Segments whose middle alone is a target ([`Self::midpoint`]), with their control bounds: the
    /// sides of a turned box ([`box_corners`]), and the path segments for a measurement and a
    /// dragged direction handle ([`Gather::Midpoints`]).
    pub(super) sides: Vec<(Rect, PathSeg)>,
    /// Artwork lines for angle guides, retaining whether each is a guide path.
    pub(super) angle_segments: Vec<(Line, bool)>,
    /// Built on the first request for matching edges during a gesture.
    pub(super) straight_angles: std::sync::OnceLock<Vec<(f64, Line, bool)>>,
    /// Ruler guides, which pull a point into line where they run (Snap to Point).
    pub(super) rulers: Vec<Ruler>,
    /// Angled ruler guides, as the guide and the stretch of its line it runs along (None: edge to
    /// edge): a point lands on the nearest ([`Self::on_ruler_line`]).
    pub(super) ruler_lines: Vec<(vectorcraft_doc::Guide, Option<(f64, f64)>)>,
    /// The bounds of the objects a moved selection spaces itself evenly with (Spacing Guides):
    /// gathered only for moves ([`Self::for_move`]).
    pub(super) boxes: Vec<Rect>,
    /// What [`Self::boxes`] becomes once the guides are hidden: none when no guide object is among
    /// them.
    pub(super) boxes_without_guides: Option<Vec<Rect>>,
    /// What [`Self::forget_hidden_guides`] takes out once the guides are hidden: none when no guide
    /// object gave a target.
    pub(super) guide_objects: Option<Box<GuideObjects>>,
    /// Line Extension: the lines a single dragged anchor keeps to, along the straight segments
    /// it ends, as the end that stays put and the unit direction towards the dragged one
    /// ([`Self::for_anchor_drag`]).
    pub(super) extensions: Vec<(Point, Vec2)>,
    /// Snap to Glyph's guides that run at an angle (in rotated type, or along a glyph's slanted
    /// segments), as a point on each and its unit direction: a drawn point lands on the nearest
    /// ([`Self::for_drawing`]).
    pub(super) angled: Vec<(Point, Vec2)>,
    /// Snap to Tangent and Snap to Perpendicular: a drawn line from an anchor lands where it
    /// grazes a curve, or meets a segment square ([`Self::touching`]).
    pub(super) tangent: bool,
    pub(super) perpendicular: bool,
    /// How the guides these targets produce look.
    pub(super) style: GuideStyle,
    /// Grid spacing, half the guide length and the color of resize feedback.
    pub(super) grid_resize_mark: Option<(f64, f64, [u8; 3])>,
    /// Smart Guides › Snap to Last Location: a move goes back to where it began when it comes near
    /// ([`Self::snap_back`]). Set only for moving the selection itself ([`Self::for_move`]).
    pub(super) last_location: bool,
    /// Whether [`BUDGET`] ran out while the art's anchors and segments were gathered, so that some can
    /// be missing.
    pub(super) cut_short: bool,
    /// Owners of points, path segments, and box sides.
    pub(super) owners: Option<Box<TargetOwners>>,
}

/// Points hold the owner of each target point, in the same order; none for a point of an artboard, a
/// bleed or a slice. Segments and sides hold ordered index ranges into their target lists.
#[derive(Clone, Default)]
pub(super) struct TargetOwners {
    points: Vec<Option<NodeId>>,
    segments: Vec<(Range<usize>, NodeId)>,
    sides: Vec<(Range<usize>, NodeId)>,
}

/// The owner of the segment at `index`.
fn owner_of(spans: &[(Range<usize>, NodeId)], index: usize) -> Option<NodeId> {
    let (span, id) = spans.get(spans.partition_point(|(r, _)| r.end <= index))?;
    span.contains(&index).then_some(*id)
}

/// Move owner spans to the new positions of the retained entries.
fn remap_owners(spans: &mut Vec<(Range<usize>, NodeId)>, kept: impl Iterator<Item = usize>) {
    if spans.is_empty() {
        return;
    }
    let mut remapped: Vec<(Range<usize>, NodeId)> = Vec::new();
    for (i, old) in kept.enumerate() {
        if let Some(id) = owner_of(spans, old) {
            if let Some((r, last)) = remapped.last_mut()
                && r.end == i
                && *last == id
            {
                r.end += 1;
            } else {
                remapped.push((i..i + 1, id));
            }
        }
    }
    *spans = remapped;
}

/// How near a whole pixel a target lies, and how near a target rounded art lies, for the two to
/// count as aligned on the pixel grid (in points: the slack is rounding error only).
pub(crate) const PIXEL_ALIGNED: f64 = 1e-6;

/// Whether `v` is on a whole pixel, to within [`PIXEL_ALIGNED`].
pub(crate) fn is_whole(v: f64) -> bool {
    (v - v.round()).abs() <= PIXEL_ALIGNED
}

/// How many anchors, how many segments, and how many pieces of segments that clipping masks cut, the
/// targets gather at most.
pub(super) const BUDGET: usize = 20_000;

/// What [`Targets::collect_inner`] gathers from each path besides its anchors and bounds.
#[derive(Clone, Copy, PartialEq)]
enum Gather {
    /// Nothing more: a moved or resized selection lines up with bounds.
    Bounds,
    /// The middles of its segments: the end of a measurement and a dragged direction handle land on
    /// them, but not elsewhere along the path.
    Midpoints,
    /// Its segments, which a dragged anchor lands on.
    Segments,
    /// Its straight edges, clipped to the artwork visible through ancestor masks.
    AngleEdges,
    /// Its segments, and its anchors as lines too: a drawn point lines up with them.
    Drawing,
}

/// The entries of `sorted` (ascending by `key`) whose key is within `tol` of `v`, found by
/// bisection.
pub(super) fn within<T>(sorted: &[T], key: impl Fn(&T) -> f64, v: f64, tol: f64) -> &[T] {
    let lo = sorted.partition_point(|e| key(e) < v - tol);
    let hi = sorted.partition_point(|e| key(e) <= v + tol);
    sorted.get(lo..hi).unwrap_or_default()
}

/// The entries of `all` at `ranges` (ascending), as [`Copies`].
fn copies<T, K: Eq + Hash>(all: &[T], ranges: impl Iterator<Item = Range<usize>> + Clone, key: impl Fn(&T) -> K) -> Copies<K> {
    let mut out: Copies<K> = ranges.clone().flatten().map(|i| (key(&all[i]), vec![])).collect();
    let mut seen: HashMap<K, usize> = HashMap::new();
    let mut meant = ranges.flatten().peekable();
    for (i, e) in all.iter().enumerate() {
        let meant = meant.next_if_eq(&i).is_some();
        if let Some(which) = out.get_mut(&key(e)) {
            let nth = seen.entry(key(e)).or_default();
            if meant {
                which.push(*nth);
            }
            *nth += 1;
        }
    }
    out
}

/// Take the entries `gone` means out of `all`. The rest keep their order.
fn take_out<T, K: Eq + Hash>(all: &mut Vec<T>, gone: &Copies<K>, key: impl Fn(&T) -> K) {
    let mut seen: HashMap<K, usize> = HashMap::new();
    all.retain(|e| {
        let Some(which) = gone.get(&key(e)) else { return true };
        let nth = seen.entry(key(e)).or_default();
        *nth += 1;
        which.binary_search(&(*nth - 1)).is_err()
    });
}

/// The exact coordinates of `p`.
fn point_bits(p: Point) -> [u64; 2] {
    [p.x.to_bits(), p.y.to_bits()]
}

/// The key of an entry of [`Targets::points`].
fn point_key(&(p, kind): &(Point, Kind)) -> PointKey {
    (point_bits(p), kind)
}

/// The key of an entry of [`Targets::xs`] or [`Targets::ys`].
fn line_key(&(v, p, kind): &(f64, Point, Kind)) -> LineKey {
    (v.to_bits(), point_bits(p), kind)
}

/// The key of an entry of [`Targets::segments`] or [`Targets::sides`].
fn segment_key((_, seg): &(Rect, PathSeg)) -> [[u64; 2]; 4] {
    let c = seg.to_cubic();
    [c.p0, c.p1, c.p2, c.p3].map(point_bits)
}

/// Whether any part of a line lies inside or on the viewport, including crossing lines.
pub(super) fn line_visible(line: Line, rect: Rect) -> bool {
    let d = line.p1 - line.p0;
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for (start, delta, low, high) in [(line.p0.x, d.x, rect.x0, rect.x1), (line.p0.y, d.y, rect.y0, rect.y1)] {
        if delta == 0.0 {
            if start < low || start > high {
                return false;
            }
        } else {
            let (a, b) = ((low - start) / delta, (high - start) / delta);
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
    }
    enter <= leave
}

/// Pass the children of `n` to `f` where the canvas draws them when `n` is drawn where it stands:
/// the keys of a blend where the blend draws them ([`placed_keys`]). A Shaper Group's original
/// shapes, its first child, are not shown and are left out. Nothing for a node without children.
pub(super) fn with_drawn_children(n: &Node, f: impl FnOnce(&[Arc<Node>])) {
    let placed = placed_keys(n);
    if let Some(ch) = placed.as_deref().unwrap_or(n).children() {
        f(ch.get(usize::from(n.extras().shaper.is_some())..).unwrap_or_default());
    }
}

/// Visit `nodes` and everything inside them where the canvas draws it ([`with_drawn_children`]),
/// but the nodes in `skip`, the hidden nodes and everything inside those: one pass, however many
/// are skipped.
pub(super) fn walk_but<F: FnMut(&Node)>(nodes: &[Arc<Node>], skip: &HashSet<NodeId>, f: &mut F) {
    walk_visiting(nodes, None, skip, &HashSet::new(), &mut |visited| f(visited.node));
}

/// A node of a walk where the canvas draws it, and the containers the walk came through.
pub(super) struct Visited<'a> {
    pub(super) node: &'a Node,
    holder: Option<&'a Visited<'a>>,
    /// Whether the clipping mask of this container counts for what it holds ([`Self::masks`]).
    masks_children: bool,
    /// What masks its children but the clipping path, once one of them asked.
    over_children: OnceCell<Option<Rc<AncestorClips>>>,
    /// What masks this node when the view isolates it, once it or something in it asked.
    over_isolated: OnceCell<Option<Rc<AncestorClips>>>,
}

impl<'a> Visited<'a> {
    pub(super) fn new(node: &'a Node, holder: Option<&'a Visited<'a>>, masks_children: bool) -> Self {
        Self { node, holder, masks_children, over_children: OnceCell::new(), over_isolated: OnceCell::new() }
    }

    /// This node and the containers that hold it, the node first.
    fn outward(&self) -> impl Iterator<Item = &Visited<'a>> {
        std::iter::successors(Some(self), |v| v.holder)
    }

    /// The clipping masks round the node, one of `doc`, that count in the view `view`: the ones of the
    /// containers that hold it, as hit testing applies them. None when nothing clips it. A container's
    /// masks are prepared once for all it holds.
    pub(super) fn masks(&self, doc: &Document, view: HitOptions) -> Option<Rc<AncestorClips>> {
        let holder = self.holder?;
        // Layers round the isolated node that are shown in outline do not lift the masks from it, as they
        // do from the art beside it, so it shares none with that.
        let isolated = view.scope == Some(self.node.id);
        let is_mask = || holder.node.clips_by(self.node);
        if !isolated && (!holder.masks_children || !holder.node.clips() || is_mask()) {
            return holder.masks(doc, view);
        }
        let prepare = || {
            let mut lineage: Vec<&Node> = self.outward().map(|v| v.node).collect();
            lineage.reverse();
            let counts = |n: &Node| self.outward().any(|v| v.masks_children && v.node.id == n.id);
            let masks = AncestorClips::of_lineage_where(doc, &lineage, view, counts);
            (!masks.is_empty()).then(|| Rc::new(masks))
        };
        let kept = if isolated { &self.over_isolated } else { &holder.over_children };
        kept.get_or_init(prepare).clone()
    }
}

/// Is `n` or anything inside it in `ids`?
fn holds_any(n: &Node, ids: &HashSet<NodeId>) -> bool {
    ids.contains(&n.id) || n.children().is_some_and(|c| c.iter().any(|c| holds_any(c, ids)))
}

/// Does the clipping mask of `n` stay put while the nodes in `moving` are dragged? One that is moved,
/// resized or reshaped hides nothing: where it stood is not where it will be.
fn mask_stays(n: &Node, moving: &HashSet<NodeId>) -> bool {
    moving.is_empty() || n.clipping_path().is_none_or(|mask| !holds_any(mask, moving))
}

/// [`walk_but`] from the children of `holder` (`None` for the layers), with the containers of each node,
/// while the nodes in `moving` are dragged ([`mask_stays`]).
fn walk_visiting<F: FnMut(&Visited)>(nodes: &[Arc<Node>], holder: Option<&Visited>, skip: &HashSet<NodeId>, moving: &HashSet<NodeId>, f: &mut F) {
    for n in nodes.iter().filter(|n| n.visible && !skip.contains(&n.id)) {
        let visited = Visited::new(n, holder, mask_stays(n, moving));
        f(&visited);
        with_drawn_children(n, |ch| walk_visiting(ch, Some(&visited), skip, moving, f));
    }
}

/// [`walk_visiting`] in reverse paint order, the topmost node first.
fn walk_but_topmost_first<F: FnMut(&Visited)>(
    nodes: &[Arc<Node>],
    holder: Option<&Visited>,
    skip: &HashSet<NodeId>,
    moving: &HashSet<NodeId>,
    f: &mut F,
) {
    for n in nodes.iter().rev().filter(|n| n.visible && !skip.contains(&n.id)) {
        let visited = Visited::new(n, holder, mask_stays(n, moving));
        with_drawn_children(n, |ch| walk_but_topmost_first(ch, Some(&visited), skip, moving, f));
        f(&visited);
    }
}

/// The lines of `lines` (sorted by where they run) within `tol` of `v`.
pub(super) fn lines_near(lines: &[(f64, Point, Kind)], v: f64, tol: f64) -> &[(f64, Point, Kind)] {
    within(lines, |l| l.0, v, tol)
}

/// `r`'s extent along the x axis (`x`) or the y axis.
pub(super) fn span(r: &Rect, x: bool) -> (f64, f64) {
    if x { (r.x0, r.x1) } else { (r.y0, r.y1) }
}

/// Is `v` square to the direction `d` (both nonzero)?
fn square_to(v: Vec2, d: Vec2) -> bool {
    let scale = v.hypot() * d.hypot();
    scale > 1e-18 && v.dot(d).abs() <= 1e-9 * scale
}

/// Do the directions `a` and `b` (both nonzero) run the same way?
fn parallel(a: Vec2, b: Vec2) -> bool {
    let scale = a.hypot() * b.hypot();
    scale > 1e-18 && a.dot(b) > 0.0 && a.cross(b).abs() <= 1e-6 * scale
}

/// `seg` as a line from its start to its end when it runs straight: a line, or a curve whose
/// control points lie on that line and that stays between its ends (a straight path with its
/// handles drawn out along it).
pub(super) fn straight(seg: PathSeg) -> Option<Line> {
    use craft_geom::kurbo::ParamCurveExtrema;
    let (l, ctrl) = match seg {
        PathSeg::Line(l) => return Some(l),
        PathSeg::Quad(q) => (Line::new(q.p0, q.p2), [q.p1, q.p1]),
        PathSeg::Cubic(c) => (Line::new(c.p0, c.p3), [c.p1, c.p2]),
    };
    let d = l.p1 - l.p0;
    let len2 = d.hypot2();
    if !len2.is_finite() || len2 <= 1e-18 || !ctrl.into_iter().all(|p| d.cross(p - l.p0).abs() <= 1e-9 * len2) {
        return None;
    }
    // The curve's own bounds, not its control points', must stay within the ends' box.
    let (b, ends) = (ParamCurveExtrema::bounding_box(&seg), Rect::from_points(l.p0, l.p1));
    let eps = 1e-9 * len2.sqrt();
    (b.x0 >= ends.x0 - eps && b.x1 <= ends.x1 + eps && b.y0 >= ends.y0 - eps && b.y1 <= ends.y1 + eps).then_some(l)
}

/// The point halfway along `seg` by length, or None for a segment without a length.
fn halfway(seg: &PathSeg) -> Option<Point> {
    use craft_geom::kurbo::ParamCurveArclen;
    // A curve can run along a straight line and still double back on it, so only a line's middle is
    // that of its ends.
    if let PathSeg::Line(l) = seg {
        return Some(l.p0.midpoint(l.p1)).filter(|q| l.p0 != l.p1 && q.is_finite());
    }
    let len = seg.arclen(1e-6);
    (len.is_finite() && len > 0.0).then(|| seg.eval(seg.inv_arclen(len / 2.0, 1e-6))).filter(|q| q.is_finite())
}

/// The corners of the box that an image, a placed file, type or a symbol instance is drawn in, in
/// order round it: the box turns, slants and takes perspective with the object. `None` for other
/// objects and for a box that is not finite.
pub(super) fn box_corners(n: &Node, symbols: &SymbolBoxes) -> Option<[Point; 4]> {
    let corners = match &n.kind {
        NodeKind::Image(_) => n.image_corners()?,
        NodeKind::PlacedDocument(p) => p.corners(),
        NodeKind::Text(t) if n.projection().is_none() => t.placed_corners()?,
        _ => n.drawn_corners(symbols)?,
    };
    corners.iter().all(|c| c.is_finite()).then_some(corners)
}

/// `bounds` grown to hold `corners`: the box of turned round art or type reaches past the bounds of
/// what it holds.
fn with_corners(bounds: Rect, corners: Option<[Point; 4]>) -> Rect {
    corners.into_iter().flatten().fold(bounds, |r, c| r.union_pt(c))
}

/// The sides of the box with `corners`, in order.
fn box_sides(corners: [Point; 4]) -> [Line; 4] {
    let [a, b, c, d] = corners;
    [(a, b), (b, c), (c, d), (d, a)].map(|(p, q)| Line::new(p, q))
}

/// Do `masks` show some of `l`?
fn shows_line(masks: &AncestorClips, l: Line) -> bool {
    !masks.clip_segment(PathSeg::Line(l)).is_empty()
}

/// Do `masks` show some of the outline of the box with `corners`, or its middle?
fn shows_box(masks: &AncestorClips, corners: [Point; 4]) -> bool {
    masks.contains_inclusive(corners[0].midpoint(corners[2])) || box_sides(corners).into_iter().any(|l| shows_line(masks, l))
}

/// Whether a side of the box with `corners` runs neither across nor down the page. The corners and
/// the middles of the sides of a box that is not turned lie where the lines of its edges and center
/// meet, which are targets already.
fn turned(corners: [Point; 4]) -> bool {
    box_sides(corners).iter().any(|l| {
        let d = l.p1 - l.p0;
        d.x.abs().min(d.y.abs()) > 1e-9 * d.hypot()
    })
}

/// The bounds that `n`, which is no container, gives as targets: a symbol instance's are those of
/// its art, as the bounds of a moved selection are.
fn leaf_bounds(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) { n.geometric_bounds_with(symbols) } else { n.geometric_bounds() }
}

/// Does the curve `seg` run around `center` the whole way, as an arc of a circle about it drawn
/// with curves does: nearly square to the center all along, and its distance from the center
/// varying by no more than 0.03%? A circle drawn with four curves ([`craft_geom::shapes::ellipse`])
/// strays outward from its radius by up to 0.0273%, so an ellipse whose axes differ by less than
/// that cannot be told from one. A circle around the center then lies along the curve.
fn runs_round(seg: &PathSeg, center: Point) -> bool {
    const SAMPLES: [f64; 9] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0];
    if matches!(seg, PathSeg::Line(_)) {
        return false;
    }
    let (mut lo, mut hi) = (f64::INFINITY, 0.0_f64);
    for t in SAMPLES {
        let (v, d) = (seg.eval(t) - center, seg_direction(seg, t));
        if v.dot(d).abs() > 2e-3 * v.hypot() * d.hypot() {
            return false;
        }
        (lo, hi) = (lo.min(v.hypot()), hi.max(v.hypot()));
    }
    hi - lo <= 3e-4 * hi
}

/// Whether a segment of `segs` other than the `i`th carries on past the end `at` of the `i`th
/// (its start when `at_start`) in the same direction: it has an end at `at` and runs away from
/// it the way the `i`th runs out through it, so the two join smoothly there rather than overlap.
fn continues_smoothly(segs: &[&PathSeg], i: usize, at: Point, at_start: bool) -> bool {
    let Some(seg) = segs.get(i) else { return false };
    let d = end_direction(seg, at_start);
    let out = if at_start { -d } else { d };
    let close = 1e-9 * (1.0 + at.x.abs().max(at.y.abs()));
    segs.iter().enumerate().filter(|(j, _)| *j != i).any(|(_, s)| {
        [(true, s.start()), (false, s.end())].into_iter().any(|(start, end)| {
            let d = end_direction(s, start);
            end.distance(at) <= close && parallel(if start { d } else { -d }, out)
        })
    })
}

/// The direction `seg` runs at its start (`at_start`) or its end. Where a curve's handle lies on
/// its anchor the derivative there is zero, so the direction is taken toward the next control
/// point that differs from the anchor, the direction the curve leaves the anchor in.
fn end_direction(seg: &PathSeg, at_start: bool) -> Vec2 {
    let mut points: Vec<Point> = match seg {
        PathSeg::Line(l) => vec![l.p0, l.p1],
        PathSeg::Quad(q) => vec![q.p0, q.p1, q.p2],
        PathSeg::Cubic(c) => vec![c.p0, c.p1, c.p2, c.p3],
    };
    if !at_start {
        points.reverse();
    }
    let Some((&anchor, rest)) = points.split_first() else { return Vec2::ZERO };
    let away = rest.iter().map(|q| *q - anchor).find(|v| v.hypot2() > 0.0).unwrap_or(Vec2::ZERO);
    if at_start { away } else { -away }
}

/// The points inside `seg` where the line from `center` meets it square, where a circle round
/// `center` touches it, with the segment's direction there. A straight segment has at most one, its
/// foot of the perpendicular. On a curve, besides the sign changes [`touch_params`] finds, a sample
/// where the line is square exactly counts too: a center straight out from a symmetric curve's
/// middle meets it square at t = 0.5.
fn radial_touches(seg: &PathSeg, center: Point) -> Vec<(Point, Vec2)> {
    /// The samples checked for an exact square meeting, as [`touch_params`] samples the curve.
    const STEPS: u32 = 24;
    if let PathSeg::Line(l) = seg {
        let d = l.p1 - l.p0;
        let t = (center - l.p0).dot(d) / d.hypot2();
        return if t.is_finite() && t > 0.0 && t < 1.0 { vec![(l.p0 + d * t, d)] } else { vec![] };
    }
    let sampled = (1..STEPS).map(|i| f64::from(i) / f64::from(STEPS)).filter(|&t| square_to(seg.eval(t) - center, seg_direction(seg, t)));
    sampled.chain(touch_params(seg, center, true)).map(|t| (seg.eval(t), seg_direction(seg, t))).collect()
}

/// Preferences › Smart Guides › Snapping Scope: which art gives snap targets. The default, no
/// limit, is the whole document. Ruler guides and the grid are never limited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapScope {
    /// Snap Only to the Active Artboard: only art and slices whose bounds touch this artboard (an
    /// index into the document's artboards) give targets, and of the artboards only this one.
    pub artboard: Option<usize>,
    /// Snap Only Inside the Isolated Group: only art inside this node (the isolated group, layer or
    /// object in isolation mode) gives targets, and no slice does.
    pub isolated: Option<NodeId>,
}

/// The art snap targets are gathered from: a document, limited to `scope`. A bare `&Document` is
/// all of it in Preview; a tool's is [`ToolContext::snap_art`].
#[derive(Clone, Copy)]
pub struct SnapArt<'a> {
    pub doc: &'a Document,
    pub scope: SnapScope,
    /// The view and isolation scope that decide which clipping masks hide art ([`AncestorClips`]). What
    /// a mask hides gives no targets; Outline view shows it.
    pub masks: HitOptions,
}

impl<'a> From<&'a Document> for SnapArt<'a> {
    fn from(doc: &'a Document) -> Self {
        Self { doc, scope: SnapScope::default(), masks: HitOptions::default() }
    }
}

impl<'a> SnapArt<'a> {
    /// The isolated node the targets are limited to and the nodes that hold it, the layer first.
    /// Empty without that limit, or when the node is not in the document.
    fn isolated_ancestry(&self) -> Vec<NodeId> {
        self.scope.isolated.and_then(|id| self.doc.ancestry(id)).unwrap_or_default()
    }

    /// The nodes a walk from the document's layers skips to reach only the isolated node: the ones
    /// beside it and beside each node that holds it. None without that limit.
    pub(super) fn outside(&self) -> HashSet<NodeId> {
        let ancestry = self.isolated_ancestry();
        let parents = std::iter::once(None).chain(ancestry.iter().copied().map(Some));
        parents
            .zip(&ancestry)
            .flat_map(|(parent, kept)| self.doc.children(parent).into_iter().flatten().map(|n| n.id).filter(move |id| id != kept))
            .collect()
    }

    /// [`Self::outside`] and `exclude`.
    fn skipping(&self, exclude: &[NodeId]) -> HashSet<NodeId> {
        let mut skip = self.outside();
        skip.extend(exclude);
        skip
    }

    /// The nodes that hold the isolated node. A walk passes through them, but they are outside the art.
    fn above(&self) -> HashSet<NodeId> {
        let mut ancestry = self.isolated_ancestry();
        ancestry.pop();
        ancestry.into_iter().collect()
    }

    /// The rect of the artboard the targets are limited to, if any.
    fn board(&self) -> Option<Rect> {
        self.scope.artboard.and_then(|i| self.doc.artboards.get(i)).map(|a| a.rect)
    }

    /// Whether node `id` is in the art: with an isolation limit (to a node found in the document),
    /// that node or one inside it.
    pub(super) fn holds(&self, id: NodeId) -> bool {
        match self.scope.isolated.filter(|iso| self.doc.ancestry(*iso).is_some()) {
            Some(iso) => self.doc.ancestry(id).is_some_and(|a| a.contains(&iso)),
            None => true,
        }
    }

    /// Whether art with bounds `b` gives targets: with an artboard limit, `b` touches it (on its
    /// edge counts, so a line along the edge does).
    pub(super) fn keeps(&self, b: Rect) -> bool {
        self.board().is_none_or(|a| b.x0 <= a.x1 && b.x1 >= a.x0 && b.y0 <= a.y1 && b.y1 >= a.y0)
    }

    /// Whether snapping is limited to an isolated node (one found in the document).
    fn isolating(&self) -> bool {
        self.scope.isolated.is_some_and(|id| self.doc.ancestry(id).is_some())
    }

    /// Whether artboard `i` gives targets: none does while snapping is limited to an isolated node,
    /// as the artboards are outside it.
    fn keeps_artboard(&self, i: usize) -> bool {
        !self.isolating() && (self.board().is_none() || self.scope.artboard == Some(i))
    }
}

/// The objects a moved selection (`moving`) spaces itself evenly with, by their bounds: each
/// visible object on a layer as a whole (a group too), and inside a group holding some of the
/// moving objects its other objects, but a Shaper Group's original shapes. At most [`BUDGET`].
/// The keys of a blend count where the blend draws them, also in a group ([`placed_within`]). With
/// `skip_guides`, guide objects are left out, and an object that holds some is measured without them
/// ([`ArtWithoutGuides`]). A symbol instance is measured by its art, as in the bounds of the
/// selection.
pub(super) fn object_boxes<'a>(scope: impl Into<SnapArt<'a>>, moving: &[NodeId], skip_guides: bool) -> Vec<Rect> {
    fn push(
        (scope, symbols): (&SnapArt, &SymbolBoxes),
        nodes: &[Arc<Node>],
        skip: &HashSet<NodeId>,
        holders: &HashSet<NodeId>,
        mut art: Option<&mut ArtWithoutGuides>,
        out: &mut Vec<Rect>,
    ) {
        for n in nodes.iter().filter(|n| n.visible && !skip.contains(&n.id)) {
            if art.is_some() && n.is_guide() {
                continue;
            }
            if out.len() >= BUDGET {
                return;
            }
            match n.children() {
                Some(_) if n.is_layer() || holders.contains(&n.id) => {
                    with_drawn_children(n, |ch| push((scope, symbols), ch, skip, holders, art.as_deref_mut(), out));
                }
                _ => {
                    let without_guides = art.as_deref_mut().and_then(|art| art.of(n));
                    let shown = without_guides.as_ref().unwrap_or(n);
                    out.extend(placed_within(shown).as_ref().unwrap_or(shown).geometric_bounds_with(symbols).filter(|b| scope.keeps(*b)));
                }
            }
        }
    }
    let scope = scope.into();
    let mut holders: HashSet<NodeId> = moving.iter().filter_map(|id| scope.doc.ancestry(*id)).flatten().collect();
    holders.extend(scope.above());
    let mut out = vec![];
    let mut art = skip_guides.then(|| ArtWithoutGuides::new(scope.doc));
    push((&scope, &scope.doc.symbol_boxes()), &scope.doc.layers, &scope.skipping(moving), &holders, art.as_mut(), &mut out);
    out
}

/// Whether `nodes` hold a guide at any depth, invisible ones too: an invisible member counts in the
/// bounds of its group.
fn holds_guide(nodes: &[Arc<Node>]) -> bool {
    nodes.iter().any(|n| n.is_guide() || n.children().is_some_and(|ch| holds_guide(ch)))
}

/// Takes the guide objects out of objects of `doc` ([`Node::without_guides`]), for measuring the art
/// around them. A blend, envelope or repeat that holds a guide object still draws its other art as
/// the guide shapes it, such as a blend's steps toward a key made into a guide, so it is replaced by
/// the art it draws, while the art drawn so far stays within [`BUDGET`] objects. Distort Appearance
/// is left out: [`Node::geometric_bounds`] counts no strokes or effects of an envelope's contents.
pub(crate) struct ArtWithoutGuides<'a> {
    doc: &'a Document,
    /// The generated objects left to make.
    left: usize,
}

impl<'a> ArtWithoutGuides<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self { doc, left: BUDGET }
    }

    /// `n` without the guide objects in it. `None` when `n` holds none to leave out, or only in
    /// blends, envelopes and repeats that draw more than the budget has left.
    pub(crate) fn of(&mut self, n: &Node) -> Option<Node> {
        if !holds_guide(n.children()?) {
            return None;
        }
        match self.drawn_out(n) {
            Some(art) => Some(art.without_guides().unwrap_or(art)),
            None => n.without_guides(),
        }
    }

    /// `n` with the blends, envelopes and repeats in it that hold guides replaced by the art they
    /// draw. `None` when there are none, or the budget is spent.
    fn drawn_out(&mut self, n: &Node) -> Option<Node> {
        let mut out = if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
            let outline = |n: &Node| vectorcraft_effects::outline_object(Some(self.doc), n);
            let hooks = vectorcraft_doc::live::Hooks { outline: Some(&outline), symbols: Some(self.doc), ..Default::default() };
            Some(vectorcraft_doc::live::expanded_group_charged(n, hooks, &mut self.left)?.0)
        } else {
            None
        };
        let members = out.as_ref().unwrap_or(n).children()?;
        let drawn: Vec<(usize, Node)> = members
            .iter()
            .enumerate()
            .filter(|(_, c)| c.children().is_some_and(|ch| holds_guide(ch)))
            .filter_map(|(i, c)| Some((i, self.drawn_out(c)?)))
            .collect();
        if !drawn.is_empty() {
            let members = out.get_or_insert_with(|| n.clone()).children_mut()?;
            for (i, art) in drawn {
                if let Some(c) = members.get_mut(i) {
                    *c = Arc::new(art);
                }
            }
        }
        out
    }
}

/// [`object_boxes`] with the guide objects, and what is left of them
/// while the guides are hidden ([`Targets::boxes_without_guides`]).
fn spacing_boxes(cx: &ToolContext, moving: &[NodeId]) -> (Vec<Rect>, Option<Vec<Rect>>) {
    let without = holds_guide(&cx.doc.layers).then(|| object_boxes(cx.snap_art(), moving, true));
    (object_boxes(cx.snap_art(), moving, false), without)
}

/// The corners of glyph `g`'s bounding box in text space, clockwise from its top left as drawn:
/// the box of its outline in its own frame (font units), through `g.xf`, so it turns, slants and
/// scales with the glyph. `bb` is the outline's box in text space, used as it is for a glyph bent
/// along a path or with a frame that can't be undone.
fn glyph_box(g: &vectorcraft_text::PositionedGlyph, bb: &Rect) -> [Point; 4] {
    let corners = |r: Rect| [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
    let det = g.xf.determinant();
    if g.bend.is_some() || !(det.is_finite() && det.abs() > 1e-12) {
        return corners(*bb);
    }
    let local = (g.xf.inverse() * g.outline.clone()).bounding_box();
    if !(local.is_finite() && local.width() > 0.0 && local.height() > 0.0) {
        return corners(*bb);
    }
    corners(local).map(|p| g.xf * p)
}

/// Segment `seg` of `sp` as a target ([`Targets::segments`]): its control bounds, and a straight
/// one as a line, so a point lands on it exactly.
pub(super) fn segment_target(sp: &SubPath, seg: usize) -> (Rect, PathSeg) {
    let c = sp.segment(seg);
    with_bounds(if sp.segment_is_line(seg) { PathSeg::Line(Line::new(c.p0, c.p3)) } else { PathSeg::Cubic(c) })
}

/// `seg` with its control bounds.
pub(super) fn with_bounds(seg: PathSeg) -> (Rect, PathSeg) {
    let c = seg.to_cubic();
    (Rect::from_points(c.p0, c.p1).union_pt(c.p2).union_pt(c.p3), seg)
}

/// The corners of `r`, in order round it.
fn rect_corners(r: Rect) -> [Point; 4] {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// At a shallow angle the projections in [`meeting`] can approach the crossing too slowly.
/// Intersect the two tangents to refine both parameters, accepting only a meeting on both curves.
fn shallow_crossing(a: &PathSeg, b: &PathSeg, p: Point) -> Option<Point> {
    let mut s = a.nearest(p, 1e-9).t;
    let mut t = b.nearest(p, 1e-9).t;
    for _ in 0..8 {
        let q = a.eval(s);
        let gap = b.eval(t) - q;
        if gap.hypot() <= 1e-9 {
            return Some(q);
        }
        let (da, db) = (seg_direction(a, s), seg_direction(b, t));
        let det = da.cross(db);
        if det.abs() <= 1e-12 * da.hypot() * db.hypot() {
            return None;
        }
        s += gap.cross(db) / det;
        t += gap.cross(da) / det;
        if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&t) {
            return None;
        }
    }
    None
}

/// Crossings of two segments, preferring the one near `p` for two curves.
fn crossings(a: &PathSeg, b: &PathSeg, p: Point) -> Vec<Point> {
    // A copy in place runs along the curve and crosses it nowhere.
    if a == b || *a == b.reverse() {
        return vec![];
    }
    // Alternating projections can miss shallow crossings even when both curves run straight.
    let (line, curve) = if let Some(l) = straight(*a) {
        (l, b)
    } else if let Some(l) = straight(*b) {
        (l, a)
    } else {
        return meeting(a, b, p).or_else(|| shallow_crossing(a, b, p)).into_iter().collect();
    };
    curve.intersect_line(line).iter().map(|x| line.eval(x.line_t)).collect()
}

impl Targets {
    pub fn collect<'a>(art: impl Into<SnapArt<'a>>, exclude: &[NodeId], visible: Option<Rect>) -> Self {
        Self::collect_inner(art.into(), exclude, &[], visible, Gather::Bounds)
    }

    /// Targets for moving the selection of `cx`: [`Self::collect`]'s but `exclude` (the selection,
    /// or nothing for a copy, which leaves it behind), styled as `cx` asks, and with Smart Guides ›
    /// Spacing Guides the objects it spaces itself evenly with ([`Self::snap_rect`]). With Smart
    /// Guides › Snap to Last Location, a move (not a copy, which has nothing in `exclude`) goes back
    /// to where it began when it comes near ([`Self::snap_back`]), unless Snap to Pixel snaps moves.
    pub fn for_move(cx: &ToolContext, exclude: &[NodeId]) -> Self {
        Self::moving(cx, exclude, Gather::Bounds)
    }

    /// [`Self::for_move`]'s targets for a selection moved by one of its anchors (#7411) or by a
    /// point of a path's stroke or outline (#8568): the path segments of the art but `exclude` too,
    /// which that point lands on ([`Self::snap_onto_path`]), as a dragged anchor does with Direct
    /// Selection. With Smart Guides › Snap Moved Objects by Nearest Point or Snap Moved Objects Tangent
    /// to Paths, also for a selection grabbed inside its art ([`Self::snap_moved_art`]).
    pub fn for_move_by_anchor(cx: &ToolContext, exclude: &[NodeId]) -> Self {
        Self::moving(cx, exclude, Gather::Segments)
    }

    fn moving(cx: &ToolContext, exclude: &[NodeId], gather: Gather) -> Self {
        let mut t = Self::collect_inner(cx.snap_art(), exclude, &[], None, gather).styled(cx);
        if cx.spacing_guides {
            // The neighbors that change with the move are in `exclude` too.
            let moving: Vec<NodeId> = cx.selection.objects.iter().chain(exclude).copied().collect();
            (t.boxes, t.boxes_without_guides) = spacing_boxes(cx, &moving);
        }
        t.last_location = cx.snap_to_last_location && !cx.snaps_to_pixel(crate::PixelOp::Moving) && !exclude.is_empty();
        t
    }

    /// Smart Guides › Snap to Last Location: a move by `d` that is no farther than `tol` from
    /// where it began goes back there. Returns the guides for it, a "last location" label at the
    /// center of `from` (the moved bounds when the move began), or None when the move stays where
    /// it is: the option is off, the targets are for a copy, or `d` is longer than `tol`.
    pub fn snap_back(&self, from: Option<Rect>, d: Vec2, tol: f64) -> Option<Vec<Overlay>> {
        (self.last_location && d.hypot() <= tol).then(|| from.and_then(|r| self.label(r.center(), "last location")).into_iter().collect())
    }

    /// Targets that hold nothing but Smart Guides › Snap to Last Location ([`Self::snap_back`]),
    /// styled as `cx` asks: for a move of the selection whose other snaps come from other targets,
    /// such as paths selected whole that Direct Selection moves held by an anchor. Snap to Pixel
    /// snapping moves turns it off, as it does every Smart Guides snap.
    pub fn last_location(cx: &ToolContext) -> Self {
        Self { last_location: cx.snap_to_last_location && !cx.snaps_to_pixel(crate::PixelOp::Moving), ..Self::default() }.styled(cx)
    }

    /// Capture spacing targets before a new shape produces any previews. Existing selected art
    /// is eligible because it stays in place during the drawing gesture.
    pub(crate) fn for_drawing_spacing(cx: &ToolContext) -> Self {
        let (mut boxes, mut boxes_without_guides) = spacing_boxes(cx, &[]);
        for b in std::iter::once(&mut boxes).chain(&mut boxes_without_guides) {
            b.retain(|r| r.is_finite() && r.width().is_finite() && r.height().is_finite());
        }
        Self { boxes, boxes_without_guides, ..Self::default() }.styled(cx)
    }

    /// Targets for scaling the selection: the other art, styled as `cx` asks, and with Smart Guides ›
    /// Spacing Guides the neighbours whose gaps the moving edge should match ([`Self::snap_scale`]).
    pub fn for_scale(cx: &ToolContext) -> Self {
        Self { last_location: false, ..Self::for_move(cx, &cx.selection.objects) }
    }

    /// Targets for a drawn point: the art in `visible` (all of it for None) but `exclude`, its
    /// anchors, centres, edges and path segments, its anchors in line too. The anchors and
    /// segments of `exclude` (the path being drawn, whose bounds grow with it) stay targets. With
    /// `glyphs` (Snap to Glyph on), live text gives the guides those options ask for.
    pub fn for_drawing<'a>(art: impl Into<SnapArt<'a>>, exclude: &[NodeId], visible: Option<Rect>, glyphs: Option<GlyphSnap>) -> Self {
        let art = art.into();
        let mut t = Self::collect_inner(art, exclude, &[], visible, Gather::Drawing);
        t.push_paths(art.doc, exclude, true, None, |_| AncestorClips::default(), true);
        if let Some(o) = glyphs {
            t.push_glyphs(art, exclude, visible, o);
        }
        t.index()
    }

    /// Edges from the fixed artwork currently in view. A rotation can refresh the targets when the
    /// view changes while the tool preview moves or copies objects in the shown document.
    pub(crate) fn for_angle_guides(cx: &ToolContext, exclude: &[NodeId]) -> Self {
        let fixed = SnapArt { doc: cx.interaction_doc.unwrap_or(cx.doc), ..cx.snap_art() };
        Self::collect_inner(fixed, exclude, &[], super::snap::visible(cx), Gather::AngleEdges).styled(cx)
    }

    /// Mark the tested straight line and its nearest artwork edge with the same direction.
    pub(crate) fn parallel_edge(&self, cx: &ToolContext, a: Point, b: Point) -> Option<(f64, [Overlay; 2])> {
        use std::f64::consts::PI;
        const ANGLE_TOLERANCE: f64 = PI / 360.0;
        let minimum_length = cx.tol(5.0);
        let d = b - a;
        if !cx.smart_guides || !cx.alignment_guides || !self.style.lines || d.hypot() < minimum_length {
            return None;
        }
        let dir = |v: Vec2| v.y.atan2(v.x).rem_euclid(PI);
        let angle = dir(d);
        // Existing horizontal and vertical alignment guides already cover the page axes.
        if angle.min(PI - angle) <= ANGLE_TOLERANCE || (angle - PI / 2.0).abs() <= ANGLE_TOLERANCE {
            return None;
        }
        let indexed = self.straight_angles.get_or_init(|| {
            let mut lines: Vec<_> = self
                .angle_segments
                .iter()
                .filter(|(line, _)| (line.p1 - line.p0).hypot2() > 1e-12)
                .map(|(line, guide)| (dir(line.p1 - line.p0), *line, *guide))
                .collect();
            lines.sort_by(|a, b| a.0.total_cmp(&b.0));
            lines
        });
        let midpoint = a.midpoint(b);
        let visible = super::snap::visible(cx);
        let (distance, nearest) = within(indexed, |(angle, _, _)| *angle, angle, ANGLE_TOLERANCE)
            .iter()
            .filter(|(_, _, guide)| !guide || cx.guides_visible)
            .map(|(_, line, _)| *line)
            .filter(|line| visible.is_none_or(|v| line_visible(*line, v)))
            .filter(|line| (line.p1 - line.p0).hypot() >= minimum_length)
            .map(|line| (line.nearest(midpoint, 1e-6).distance_sq, line))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))?;
        let color = self.style.color;
        Some((distance, [Overlay::Line { a, b, color, dashed: false }, Overlay::Line { a: nearest.p0, b: nearest.p1, color, dashed: false }]))
    }

    /// Targets for the ends of a measurement: [`Self::collect`]'s, the middles of the path segments,
    /// and with `glyphs` (Snap to Glyph on) the guides those options ask for from the live text in
    /// `visible` (all of it for None), without the outlines' anchor points, which Anchor Point gives
    /// the Pen and moved objects.
    pub fn for_measure<'a>(art: impl Into<SnapArt<'a>>, visible: Option<Rect>, glyphs: Option<GlyphSnap>) -> Self {
        let art = art.into();
        let mut t = Self::collect_inner(art, &[], &[], None, Gather::Midpoints);
        if let Some(o) = glyphs {
            t.push_glyphs(art, &[], visible, GlyphSnap { anchors: false, ..o });
        }
        t.index()
    }

    /// Targets for a dragged direction handle of path `id`: the other art, and the anchors of `id`
    /// (its bounds and the segments through the handle move with it, so they would chase it).
    pub fn for_handle<'a>(art: impl Into<SnapArt<'a>>, id: NodeId) -> Self {
        let art = art.into();
        Self::for_handle_at(art, art.doc, &[id], None)
    }

    /// Handle targets with the dragged anchors at their current position. `ids` are the paths with a handle
    /// that moves, the dragged one's first. An anchor of the others gives a target where its clipping masks show it.
    pub(super) fn for_handle_at(art: SnapArt<'_>, path_doc: &Document, ids: &[NodeId], moved: Option<MovedAnchors<'_>>) -> Self {
        let mut t = Self::collect_inner(art, ids, &[], None, Gather::Midpoints);
        let masks = |id: NodeId| if ids.first() == Some(&id) { AncestorClips::default() } else { AncestorClips::as_drawn(path_doc, id, art.masks) };
        t.push_paths(path_doc, ids, false, moved, masks, false);
        t.index()
    }

    /// The anchors of the paths `ids` that `masks` show as targets, on them and in line, and their segments
    /// too when `segments`. With `track_owners`, record each path's targets. The moved anchors share one
    /// target even beyond the usual budget.
    fn push_paths(
        &mut self,
        doc: &Document,
        ids: &[NodeId],
        segments: bool,
        moved: Option<MovedAnchors<'_>>,
        masks: impl Fn(NodeId) -> AncestorClips,
        track_owners: bool,
    ) {
        let (mut anchors, mut segment_budget) = (BUDGET, if segments { BUDGET } else { 0 });
        let mut moved_target = moved.map(|(_, at)| at);
        for (id, path) in ids.iter().filter_map(|&id| Some((id, crate::drawn::path(doc, id)?))) {
            let before = [self.points.len(), self.segments.len(), self.sides.len()];
            let masks = masks(id);
            for (si, sp) in path.subpaths.iter().enumerate() {
                for (ai, a) in sp.anchors.iter().take(anchors).enumerate() {
                    if moved.is_some_and(|(keys, _)| keys.contains(&(id, si, ai))) {
                        if let Some(at) = moved_target.take() {
                            self.push_anchor(at);
                        }
                    } else if masks.contains_inclusive(a.p) {
                        self.push_anchor(a.p);
                    }
                    anchors -= 1;
                }
                self.push_segments(sp, |_| false, &mut segment_budget);
            }
            if track_owners {
                self.record_owner(id, before);
            }
        }
        if let Some(at) = moved_target {
            self.push_anchor(at);
        }
        self.cut_short |= anchors == 0 || (segments && segment_budget == 0);
    }

    /// Sort the targets so that [`within`] finds those near a point by bisection: the anchors
    /// and centres by x, the lines by where they run. Every constructor ends with it (the sort
    /// is stable: of targets alike, the first gathered still wins).
    fn index(mut self) -> Self {
        if let Some(owners) = &mut self.owners {
            owners.points.resize(self.points.len(), None);
            // The same stable sort as the points' own keeps each owner with its point.
            let mut owned: Vec<(f64, Option<NodeId>)> = self.points.iter().map(|(p, _)| p.x).zip(owners.points.drain(..)).collect();
            owned.sort_by(|a, b| a.0.total_cmp(&b.0));
            owners.points = owned.into_iter().map(|(_, id)| id).collect();
        }
        self.points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        self.xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        self.ys.sort_by(|a, b| a.0.total_cmp(&b.0));
        self
    }

    /// Record the owner of the new points, segments, and sides.
    fn record_owner(&mut self, id: NodeId, [points, segments, sides]: [usize; 3]) {
        if [points, segments, sides] == [self.points.len(), self.segments.len(), self.sides.len()] {
            return;
        }
        let owners = self.owners.get_or_insert_with(Box::default);
        // The points gathered since the last owner have none.
        owners.points.resize(points, None);
        owners.points.resize(self.points.len(), Some(id));
        if segments < self.segments.len() {
            owners.segments.push((segments..self.segments.len(), id));
        }
        if sides < self.sides.len() {
            owners.sides.push((sides..self.sides.len(), id));
        }
    }

    /// Anchor `a` as a target: a point lands on it and lines up with it.
    fn push_anchor(&mut self, a: Point) {
        self.points.push((a, Kind::Anchor));
        self.xs.push((a.x, a, Kind::Anchor));
        self.ys.push((a.y, a, Kind::Anchor));
    }

    /// A glyph guide through `at` along `dir` (on the page): a line the art lines up with when it
    /// runs across or down the page, else (with `angular`, Angular Guides) an angled line a point
    /// lands on.
    fn push_glyph_line(&mut self, at: Point, dir: Vec2, angular: bool) {
        let len = dir.hypot();
        if !(len.is_finite() && len > 1e-12 && at.is_finite()) {
            return;
        }
        let d = dir / len;
        if d.y.abs() <= 1e-9 {
            self.ys.push((at.y, at, Kind::Glyph));
        } else if d.x.abs() <= 1e-9 {
            self.xs.push((at.x, at, Kind::Glyph));
        } else if angular {
            self.angled.push((at, d));
        }
    }

    /// Live text as View › Snap to Glyph shows it: the glyph bounds of every text object, and for
    /// a single line of type also its baseline and x-height, the proximity guides at the edges of
    /// each character's advance width, and its glyphs' anchor points. In rotated type these
    /// guides run at its angle (angular guides), and type of one glyph also has angular guides
    /// along the glyph's slanted straight segments. Each kind of guide is there only while its
    /// option `o` is on.
    fn push_glyphs(&mut self, art: SnapArt, exclude: &[NodeId], visible: Option<Rect>, o: GlyphSnap) {
        let skip = art.skipping(exclude);
        let db = FontDb::global();
        let kind = Kind::Glyph;
        let mut budget = BUDGET / 4;
        let (mut anchors, mut angular) = (BUDGET, BUDGET / 4);
        let unmasked = AncestorClips::default();
        walk_visiting(&art.doc.layers, None, &skip, &exclude.iter().copied().collect(), &mut |visited| {
            let n = visited.node;
            if budget == 0 || !n.visible {
                return;
            }
            let NodeKind::Text(t) = &n.kind else { return };
            let lay = layout_text(db, t);
            let ink = t.xf.transform_rect_bbox(lay.bounds);
            if !ink.is_finite() || ink.width() <= 0.0 || ink.height() <= 0.0 {
                return;
            }
            // In scope by the same bounds as its edges and centre ([`Self::collect_inner`]).
            if !n.geometric_bounds().is_some_and(|b| art.keeps(b)) {
                return;
            }
            if let Some(v) = visible
                && ink.intersect(v).area() <= 0.0
                && !v.contains(ink.center())
            {
                return;
            }
            let clipped = visited.masks(art.doc, art.masks);
            let masks = clipped.as_deref().unwrap_or(&unmasked);
            if !masks.may_show(ink) {
                return;
            }
            // A paragraph shows glyph bounds only.
            let single = lay.lines.len() == 1;
            // Angular guides along a glyph's slanted segments: type of one glyph only.
            let one_glyph = lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).count() == 1;
            // Text space → the page, and a direction in text space → one on the page.
            let to_doc = |p: Point| t.xf * p;
            let along = |m: Affine, v: Vec2| (m * v.to_point()) - (m * Point::ZERO);
            if single && o.baseline {
                let line_doc = t.xf * lay.line_xf;
                for line in &lay.lines {
                    self.push_glyph_line(line_doc * Point::new(line.x0, line.baseline), along(line_doc, Vec2::new(1.0, 0.0)), o.angular);
                }
            }
            // The last x-height pushed, to push each run of glyphs alike once.
            let mut last_x_height: Option<(Point, Vec2)> = None;
            let first_point = self.points.len();
            for g in &lay.glyphs {
                if budget == 0 {
                    break;
                }
                // Glyphs that draw nothing (spaces) give no guides.
                let bb = g.outline.bounding_box();
                if !(bb.width() > 0.0 && bb.height() > 0.0) {
                    continue;
                }
                budget -= 1;
                // Nor do glyphs that a clipping mask hides: neither the box nor the outline shows.
                let outlined = || g.outline.segments().any(|seg| !masks.clip_segment(t.xf * seg).is_empty());
                if !masks.is_empty() && !shows_box(masks, glyph_box(g, &bb).map(to_doc)) && !outlined() {
                    continue;
                }
                // Horizontal type and type on a path: the baseline runs from where the pen stood
                // along the glyph's angle (not the glyph's own drawing, which Character Rotation
                // turns), up being to its left.
                if single
                    && !lay.vertical
                    && let Some(face) = db.face_by_id(g.font_id)
                {
                    let ahead = Vec2::new(g.angle.cos(), g.angle.sin());
                    let up = Vec2::new(ahead.y, -ahead.x);
                    let dir = along(t.xf, ahead);
                    // The x-height of the glyph as placed without its Character Rotation (raised or
                    // lowered by its baseline shift), measured across the baseline.
                    let top = g.xf * g.unturned * Point::new(0.0, -face.x_height());
                    let at = to_doc(g.origin + up * (top - g.origin).dot(up));
                    let same = last_x_height.is_some_and(|(a, d)| {
                        let (l, k) = (d.hypot(), dir.hypot());
                        l > 1e-12 && k > 1e-12 && (d / l - dir / k).hypot() <= 1e-9 && ((at - a).cross(d / l)).abs() <= 1e-6
                    });
                    if o.x_height && face.x_height() > 0.0 && !same {
                        self.push_glyph_line(at, dir, o.angular);
                        last_x_height = Some((at, dir));
                    }
                    // Proximity guides: across the baseline at both edges of the width the layout
                    // gives the character (its advance with tracking and kerning).
                    if o.proximity {
                        for e in [g.origin, g.origin + ahead * g.advance] {
                            self.push_glyph_line(to_doc(e), along(t.xf, up), o.angular);
                        }
                    }
                }
                if single {
                    for seg in g.outline.segments() {
                        if o.anchors && anchors > 0 {
                            let at = to_doc(seg.start());
                            self.points.extend(masks.contains_inclusive(at).then_some((at, Kind::Anchor)));
                            anchors -= 1;
                        }
                        if o.angular
                            && one_glyph
                            && angular > 0
                            && let PathSeg::Line(l) = seg
                        {
                            let (p, q) = (to_doc(l.p0), to_doc(l.p1));
                            let d = q - p;
                            let len = d.hypot();
                            if len > 1e-6 && d.x.abs() > 1e-9 * len && d.y.abs() > 1e-9 * len && shows_line(masks, Line::new(p, q)) {
                                self.push_glyph_line(p, d, true);
                                angular -= 1;
                            }
                        }
                    }
                }
                if o.bounds {
                    // The glyph's box in its own frame (font units), placed as the glyph is: its
                    // corners are points to land on, even where the outline curves (the right of
                    // `B`), and its edges guides, which turn with rotated or slanted type.
                    for l in box_sides(glyph_box(g, &bb).map(to_doc)) {
                        if masks.contains_inclusive(l.p0) {
                            self.points.push((l.p0, kind));
                        }
                        if shows_line(masks, l) {
                            self.push_glyph_line(l.p0, l.p1 - l.p0, o.angular);
                        }
                    }
                }
            }
            self.record_owner(n.id, [first_point, self.segments.len(), self.sides.len()]);
        });
    }

    /// The same targets drawing their guides as the Smart Guides preferences in `cx` ask
    /// ([`GuideStyle::of`]).
    pub fn styled(mut self, cx: &ToolContext) -> Self {
        self.style = GuideStyle::of(cx);
        self
    }

    /// An alignment line from `a` to `b`, unless Alignment Guides are off.
    pub(super) fn line(&self, a: Point, b: Point) -> Option<Overlay> {
        self.style.lines.then_some(Overlay::Line { a, b, color: self.style.color, dashed: false })
    }

    /// A label `text` at `p`, unless Anchor/Path Labels are off.
    pub(super) fn label(&self, p: Point, text: &str) -> Option<Overlay> {
        self.style.labels.then(|| Overlay::Label { p, text: text.into(), color: self.style.color })
    }

    /// The guides of a point that went to `at` for the target `q`, an anchor, a box corner, a center, a
    /// crossing or the middle of a segment: the label `text` on `q`, and the alignment lines `at` lies on
    /// with it ([`Self::lines_through`]).
    pub(super) fn landed_on(&self, q: Point, text: &str, at: Point, moved: Option<Rect>) -> Vec<Overlay> {
        self.label(q, text).into_iter().chain(self.lines_through(q, at, moved).into_iter().flatten()).collect()
    }

    /// The upright and the level alignment line through `q`, each where targets line up there and `at`
    /// lies on it too: `at` can be beside `q` where a point is kept to its way. A line runs across the
    /// targets in line, `at` and `moved`, the box that moves along with the point.
    fn lines_through(&self, q: Point, at: Point, moved: Option<Rect>) -> [Option<Overlay>; 2] {
        if !self.style.lines {
            return [None, None];
        }
        let through = |upright: bool| {
            let (lines, v, on) = if upright { (&self.xs, q.x, at.x) } else { (&self.ys, q.y, at.y) };
            let in_line = lines_near(lines, v, PIXEL_ALIGNED);
            if in_line.is_empty() || (on - v).abs() > PIXEL_ALIGNED {
                return None;
            }
            let along = |p: Point| if upright { p.y } else { p.x };
            let from = moved.map_or((along(at), along(at)), |r| span(&r, !upright));
            let ends = in_line.iter().map(|(_, p, _)| along(*p)).chain([along(at)]);
            let (lo, hi) = ends.fold(from, |(lo, hi), v| (lo.min(v), hi.max(v)));
            if hi - lo <= PIXEL_ALIGNED {
                return None;
            }
            let end = |w: f64| if upright { Point::new(v, w) } else { Point::new(w, v) };
            self.line(end(lo), end(hi))
        };
        [through(true), through(false)]
    }

    /// Targets for dragging the artboards `moving`: everything except those artboards and `exclude`
    /// (the art that moves along with them). The Snapping Scope preferences don't limit them: an
    /// artboard lines up with the others.
    pub fn for_artboards<'a>(art: impl Into<SnapArt<'a>>, moving: &[usize], exclude: &[NodeId]) -> Self {
        let art = SnapArt { scope: SnapScope::default(), ..art.into() };
        Self::collect_inner(art, exclude, moving, None, Gather::Bounds)
    }

    /// Targets for dragging the direct-selected anchors of `sel` (and its objects selected as a
    /// whole): the other art, its path segments too, and the anchors and segments that stay put on
    /// the paths being reshaped (their bounds move along, so they are no targets). A selected segment
    /// changes with the drag and is no target either. A single anchor also keeps to the extensions of
    /// the straight segments it ends (#2120).
    pub fn for_anchor_drag<'a>(art: impl Into<SnapArt<'a>>, sel: &Selection) -> Self {
        let art = art.into();
        let doc = art.doc;
        let moving = sel.objects.iter().chain(sel.anchors.keys()).copied().collect();
        let mut t = Self::collect_moving(art, &sel.objects, &moving, &[], None, Gather::Segments);
        let (mut anchors, mut segments) = (BUDGET, BUDGET);
        // With several anchors moving, the one under the pointer is not known here, and the
        // others' extensions don't run through it.
        let with_moving = sel.objects.iter().filter(|id| sel.anchors.get(id).is_none_or(|set| !set.is_empty())).count();
        let single = with_moving <= 1 && sel.anchors.values().map(|s| s.len()).sum::<usize>() == 1;
        // A path inside another selected object, such as a path in a selected group, moves whole
        // with that object, so none of its anchors or segments stay put.
        let selected: HashSet<NodeId> = sel.objects.iter().copied().collect();
        let inside_selected = |id: NodeId| doc.ancestry(id).is_some_and(|a| a.iter().rev().skip(1).any(|p| selected.contains(p)));
        for (id, set) in sel.anchors.iter().filter(|(id, _)| !inside_selected(**id)) {
            let Some(path) = crate::drawn::path(doc, *id) else { continue };
            for (si, sp) in path.subpaths.iter().enumerate() {
                let moving = |ai: usize| set.contains(&(si, ai));
                let picked = |seg: usize| sel.segments.get(id).is_some_and(|picked| picked.contains(&(si, seg)));
                for a in sp.anchors.iter().enumerate().filter(|(ai, _)| !moving(*ai)).map(|(_, a)| a.p).take(anchors) {
                    t.push_anchor(a);
                    anchors -= 1;
                }
                t.push_segments(sp, |seg| picked(seg) || moving(seg) || moving((seg + 1) % sp.anchors.len()), &mut segments);
                if single {
                    t.push_extensions(sp, moving);
                }
            }
        }
        t.index()
    }

    /// The extensions of the straight segments of `sp` with one end among the anchors `moving`
    /// accepts and the other staying put. Horizontal and vertical ones are left out: lining up
    /// with the other end already keeps the point on them, and says "align".
    fn push_extensions(&mut self, sp: &SubPath, moving: impl Fn(usize) -> bool) {
        let n = sp.anchors.len();
        for seg in (0..sp.segment_count()).filter(|&seg| moving(seg) != moving((seg + 1) % n) && sp.segment_is_line(seg)) {
            let c = sp.segment(seg);
            let (fixed, dragged) = if moving(seg) { (c.p3, c.p0) } else { (c.p0, c.p3) };
            let d = dragged - fixed;
            let len = d.hypot();
            if len.is_finite() && d.x.abs() > 1e-9 * len && d.y.abs() > 1e-9 * len {
                self.extensions.push((fixed, d / len));
            }
        }
    }

    /// The segments of `sp` that stay put, those that `changes` does not accept, as targets, at most `budget` of them
    /// (counted down).
    fn push_segments(&mut self, sp: &SubPath, changes: impl Fn(usize) -> bool, budget: &mut usize) {
        for seg in 0..sp.segment_count() {
            if *budget == 0 {
                return;
            }
            if changes(seg) {
                continue;
            }
            self.segments.push(segment_target(sp, seg));
            *budget -= 1;
        }
    }

    /// The sides of the box with `corners` as targets for their middles, where `masks` show those.
    fn push_box_sides(&mut self, corners: [Point; 4], masks: &AncestorClips) {
        let shown = box_sides(corners).into_iter().filter(|l| masks.contains_inclusive(l.p0.midpoint(l.p1)));
        self.sides.extend(shown.map(|l| with_bounds(PathSeg::Line(l))));
    }

    /// The `corners` of a turned box that `masks` show, and the sides `gather` asks for.
    fn push_turned_box(&mut self, corners: [Point; 4], masks: &AncestorClips, gather: Gather) {
        for c in corners.into_iter().filter(|c| masks.contains_inclusive(*c)) {
            self.points.push((c, Kind::Corner));
            if gather == Gather::Drawing {
                self.xs.push((c.x, c, Kind::Corner));
                self.ys.push((c.y, c, Kind::Corner));
            }
        }
        if matches!(gather, Gather::Midpoints | Gather::Segments | Gather::Drawing) {
            self.push_box_sides(corners, masks);
        }
    }

    /// The `pieces` of `seg`, among those that `masks` show, as targets.
    fn push_pieces(&mut self, seg: PathSeg, pieces: &[PathSeg], masks: &AncestorClips) {
        if !pieces.is_empty() && pieces != [seg] {
            let middle = halfway(&seg).filter(|p| masks.contains_inclusive(*p));
            let first = self.segments.len();
            self.cut.extend((first..first + pieces.len()).map(|at| (at, middle)));
        }
        self.segments.extend(pieces.iter().map(|piece| with_bounds(*piece)));
    }

    /// The anchors and segments of `path` that `masks` show, as `gather` asks, taking what it goes
    /// through from the first two budgets `left`, whether it shows or not, and the pieces of the segments
    /// that a mask cuts from the third, as it can cut one into many: those leave the whole segments behind
    /// them their own. Returns the box round what shows when something masks the path, or round the whole
    /// path when one of the first two ran out before its end.
    fn push_path(
        &mut self,
        path: &craft_geom::PathData,
        masks: &AncestorClips,
        gather: Gather,
        guide: bool,
        left: &mut (usize, usize, usize),
    ) -> Option<Rect> {
        let count: usize = if masks.is_empty() { 0 } else { path.subpaths.iter().map(|sp| sp.segment_count()).sum() };
        let past_budget = !masks.is_empty() && (count > left.1 || path.anchors().nth(left.0).is_some());
        let mut extent: Option<Rect> = None;
        let mut reaches = |r: Rect| extent = Some(extent.map_or(r, |e| e.union(r)));
        for (_, _, a) in path.anchors() {
            // Each anchor under a mask is measured against it, so those past the budget are left out.
            if left.0 == 0 && !masks.is_empty() {
                break;
            }
            left.0 = left.0.saturating_sub(1);
            if !masks.contains_inclusive(a.p) {
                continue;
            }
            reaches(Rect::from_points(a.p, a.p));
            if gather == Gather::Drawing {
                self.push_anchor(a.p);
            } else {
                self.points.push((a.p, Kind::Anchor));
            }
        }
        if gather == Gather::Bounds && masks.is_empty() {
            return None;
        }
        let segments = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(move |seg| segment_target(sp, seg)));
        for (bounds, seg) in segments.take(left.1) {
            left.1 -= 1;
            let mut pieces = masks.clip_segment(seg);
            if !masks.is_empty() {
                pieces.iter().for_each(|piece| reaches(piece.bounding_box()));
            }
            match gather {
                Gather::Bounds => {}
                Gather::Midpoints => {
                    if masks.is_empty() || halfway(&seg).is_some_and(|p| masks.contains_inclusive(p)) {
                        self.sides.push((bounds, seg));
                    }
                }
                Gather::Segments | Gather::AngleEdges | Gather::Drawing => {
                    if pieces != [seg] {
                        pieces.truncate(left.2);
                        left.2 -= pieces.len();
                    }
                    self.push_pieces(seg, &pieces, masks);
                }
            }
            if matches!(gather, Gather::AngleEdges | Gather::Drawing) {
                self.angle_segments.extend(pieces.iter().filter_map(|piece| if let PathSeg::Line(l) = piece { Some((*l, guide)) } else { None }));
            }
        }
        if past_budget { path.bounds() } else { extent.filter(|_| !masks.is_empty()) }
    }

    /// The edges of `r` as targets of `kind` a point lines up with and, but for a bleed, its center,
    /// which a point lands on too.
    fn push_rect(&mut self, r: Rect, kind: Kind) {
        for p in rect_corners(r) {
            self.xs.push((p.x, p, kind));
            self.ys.push((p.y, p, kind));
        }
        // A bleed shares its artboard's center.
        if kind != Kind::Bleed {
            self.push_center(r.center(), Some(r));
        }
    }

    /// The center `c` of some art as a target: a point lands on it and lines up with it. Its lines also
    /// hold where they leave `extent`, the box of the art that shows, so that they can be drawn across
    /// the art ([`Self::lines_through`]). The center comes first: of targets alike, the first wins.
    fn push_center(&mut self, c: Point, extent: Option<Rect>) {
        let r = extent.unwrap_or(Rect::from_points(c, c));
        self.points.push((c, Kind::Center));
        self.xs.extend([c.y, r.y0, r.y1].map(|y| (c.x, Point::new(c.x, y), Kind::Center)));
        self.ys.extend([c.x, r.x0, r.x1].map(|x| (c.y, Point::new(x, c.y), Kind::Center)));
    }

    /// [`Self::push_rect`] for art with the bounds `r` of which `masks` show what lies in the box
    /// `extent`: only the edges that show, and the center when it does.
    fn push_shown_rect(&mut self, r: Rect, extent: Option<Rect>, masks: &AncestorClips) {
        let on = |v: f64, edges: [f64; 2]| edges.into_iter().any(|e| (v - e).abs() <= 1e-6);
        for p in extent.into_iter().flat_map(rect_corners) {
            if on(p.x, [r.x0, r.x1]) {
                self.xs.push((p.x, p, Kind::Edge));
            }
            if on(p.y, [r.y0, r.y1]) {
                self.ys.push((p.y, p, Kind::Edge));
            }
        }
        if masks.contains_inclusive(r.center()) {
            self.push_center(r.center(), extent);
        }
    }

    /// These targets and, with Snap to Slices on ([`ToolContext::snap_to_slices`]), the edges and
    /// centers of the user slices as drawn but `skip` (the slices being moved or resized), at most
    /// [`BUDGET`] of them. The Snapping Scope preferences limit them: like art, a slice must touch the
    /// artboard the targets are limited to, and like the artboards it is outside an isolated node. An
    /// object slice adds none, since its object is a target already.
    pub(crate) fn with_slices(self, cx: &ToolContext, skip: &[NodeId]) -> Self {
        let art = cx.snap_art();
        if !cx.snap_to_slices || art.isolating() {
            return self;
        }
        let skip: HashSet<NodeId> = skip.iter().copied().collect();
        let kept = cx.doc.user_slices_laid_out().filter(|(id, r)| !skip.contains(id) && art.keeps(*r));
        self.with_slice_rects(cx, kept.map(|(_, r)| r))
    }

    /// [`Self::with_slices`] for a copied artboard: all the slices as drawn, since the Snapping Scope
    /// preferences don't limit a dragged artboard ([`Self::for_artboards`]).
    pub(crate) fn with_all_slices(self, cx: &ToolContext) -> Self {
        self.with_slice_rects(cx, cx.doc.user_slices_laid_out().map(|(_, r)| r))
    }

    /// [`Self::with_all_slices`] for a moved or resized artboard: the slices' whole rectangles, since the box
    /// Clip to Artboard clips them to moves with the artboard, and its old edge would hold it.
    pub(crate) fn with_whole_slices(self, cx: &ToolContext) -> Self {
        self.with_slice_rects(cx, cx.doc.slices.iter().map(|s| s.rect))
    }

    /// These targets and, with Snap to Slices on, the first [`BUDGET`] finite `rects`, sorted in.
    fn with_slice_rects(mut self, cx: &ToolContext, rects: impl Iterator<Item = Rect>) -> Self {
        if !cx.snap_to_slices || cx.doc.slices.is_empty() {
            return self;
        }
        for r in rects.filter(|r| r.is_finite()).take(BUDGET) {
            self.push_rect(r, Kind::Slice);
        }
        self.index()
    }

    fn collect_inner(art: SnapArt, exclude: &[NodeId], skip_artboards: &[usize], visible: Option<Rect>, gather: Gather) -> Self {
        Self::collect_moving(art, exclude, &exclude.iter().copied().collect(), skip_artboards, visible, gather)
    }

    /// [`Self::collect_inner`] while the nodes in `moving` are dragged: `exclude`, and those that stay
    /// targets in part ([`mask_stays`]).
    fn collect_moving(
        art: SnapArt,
        exclude: &[NodeId],
        moving: &HashSet<NodeId>,
        skip_artboards: &[usize],
        visible: Option<Rect>,
        gather: Gather,
    ) -> Self {
        let doc = art.doc;
        let mut t = Targets::default();
        for (_, ab) in doc.artboards.iter().enumerate().filter(|(i, _)| !skip_artboards.contains(i) && art.keeps_artboard(*i)) {
            t.push_rect(ab.rect, Kind::Artboard);
            if doc.setup.has_bleed() {
                t.push_rect(doc.setup.bleed_rect(ab.rect), Kind::Bleed);
            }
        }
        // The anchors and segments left to go through, and the pieces of segments that masks cut and the
        // corners of turned boxes left to gather, of the art and of the guide objects: each has its own
        // budget, so guides that are hidden use up none of the art's, and turned boxes none of the paths'.
        let budgets = ((BUDGET, BUDGET, BUDGET), BUDGET);
        let (mut art_budgets, mut guide_budgets) = (budgets, budgets);
        // Where the targets of each guide object lie in the points, xs, ys, segments and sides.
        let mut from_guides: Vec<(NodeId, [Range<usize>; 5])> = vec![];
        let symbols = doc.symbol_boxes();
        let above = art.above();
        let unmasked = AncestorClips::default();
        // Topmost first, so when the budgets run out the objects in front, the newest, keep
        // their anchors, edges and centre (#8531).
        walk_but_topmost_first(&doc.layers, None, &art.skipping(exclude), moving, &mut |visited| {
            let n = visited.node;
            let (path_budgets, corner_budget) = if n.is_guide() { &mut guide_budgets } else { &mut art_budgets };
            let boxes = gather != Gather::AngleEdges && *corner_budget != 0;
            // Behind the last anchors gathered, only the corners of boxes and the sides of turned ones are left.
            let anchors_left = path_budgets.0 != 0;
            let nothing_left = !anchors_left && (!boxes || matches!(n.kind, NodeKind::Path { .. }));
            if nothing_left || n.is_container() || !n.visible || above.contains(&n.id) {
                return;
            }
            let Some(b) = leaf_bounds(n, &symbols).filter(|b| art.keeps(*b)) else { return };
            let all_corners = boxes.then(|| box_corners(n, &symbols)).flatten();
            if !anchors_left && all_corners.is_none() {
                return;
            }
            let corners = all_corners.filter(|c| turned(*c));
            let reach = with_corners(b, corners);
            if visible.is_some_and(|v| reach.intersect(v).area() <= 0.0 && !v.contains(reach.center())) {
                return;
            }
            // Art that lies outside its clipping masks takes nothing from the budgets.
            let clipped = visited.masks(art.doc, art.masks);
            let masks = clipped.as_deref().unwrap_or(&unmasked);
            if !masks.may_show(reach) {
                return;
            }
            let before = [t.points.len(), t.xs.len(), t.ys.len(), t.segments.len(), t.sides.len()];
            let mut extent = None;
            if let NodeKind::Path { path, .. } = &n.kind {
                extent = t.push_path(path, masks, gather, n.is_guide(), path_budgets);
            } else {
                if let Some(corners) = corners {
                    t.push_turned_box(corners, masks, gather);
                    *corner_budget = corner_budget.saturating_sub(corners.len());
                } else if let Some(corners) = all_corners
                    && gather == Gather::Segments
                    && t.upright_corners.len() < BUDGET
                {
                    t.upright_corners.extend(corners.into_iter().filter(|c| masks.contains_inclusive(*c)));
                }
                if !masks.is_empty() {
                    // Turned art reaches its edges at its corners, not along the sides of the box round it.
                    let held = |c: &[Point; 4]| c.iter().fold(Rect::from_points(c[0], c[0]), |r, p| r.union_pt(*p));
                    let same = |r: Rect| (r.origin() - b.origin()).hypot() <= 1e-6 && (r.size() - b.size()).to_vec2().hypot() <= 1e-6;
                    let drawn = corners.filter(|c| same(held(c))).unwrap_or(rect_corners(b));
                    let sides = box_sides(drawn).into_iter().flat_map(|l| masks.clip_segment(PathSeg::Line(l)));
                    extent = sides.map(|piece| piece.bounding_box()).reduce(|a, b| a.union(b));
                }
            }
            if anchors_left && masks.is_empty() {
                t.push_rect(b, Kind::Edge);
            } else if anchors_left {
                t.push_shown_rect(b, extent, masks);
            }
            let [points, xs, ys, segments, sides] = before;
            t.record_owner(n.id, [points, segments, sides]);
            if n.is_guide() {
                from_guides.push((n.id, [points..t.points.len(), xs..t.xs.len(), ys..t.ys.len(), segments..t.segments.len(), sides..t.sides.len()]));
            }
        });
        t.cut_short = [art_budgets.0, guide_budgets.0].into_iter().any(|(anchors, segments, pieces)| anchors == 0 || segments == 0 || pieces == 0);
        if !from_guides.is_empty() {
            let list = |k: usize| from_guides.iter().map(move |(_, r)| r[k].clone());
            t.guide_objects = Some(Box::new(GuideObjects {
                points: copies(&t.points, list(0), point_key),
                xs: copies(&t.xs, list(1), line_key),
                ys: copies(&t.ys, list(2), line_key),
                segments: copies(&t.segments, list(3), segment_key),
                sides: copies(&t.sides, list(4), segment_key),
            }));
        }
        t.index()
    }

    /// Of the points, only the anchors stay, each with its owner.
    fn keep_anchors(&mut self) {
        if let Some(owners) = &mut self.owners {
            owners.points.resize(self.points.len(), None);
            let mut kinds = self.points.iter().map(|(_, kind)| *kind);
            owners.points.retain(|_| kinds.next() == Some(Kind::Anchor));
        }
        self.points.retain(|(_, k)| *k == Kind::Anchor);
    }

    /// Only these targets' anchors pull (View → Snap to Point).
    pub(crate) fn anchors_only(mut self) -> Self {
        self.keep_anchors();
        if let Some(owners) = &mut self.owners {
            owners.segments.clear();
            owners.sides.clear();
        }
        self.xs.clear();
        self.ys.clear();
        self.segments.clear();
        self.cut.clear();
        self.sides.clear();
        self.extensions.clear();
        self.angled.clear();
        self
    }

    /// Only these targets' anchors and path segments pull, the middles of the segments, and where
    /// segments cross: no centers, bounds, turned boxes, lines up, extensions or glyph guides.
    pub(super) fn anchors_and_paths(mut self) -> Self {
        self.keep_anchors();
        if let Some(owners) = &mut self.owners {
            owners.sides.clear();
        }
        self.xs.clear();
        self.ys.clear();
        self.sides.clear();
        self.rulers.clear();
        self.ruler_lines.clear();
        self.boxes.clear();
        self.boxes_without_guides = None;
        self.extensions.clear();
        self.angled.clear();
        self
    }

    /// View → Snap to Point: only these targets' anchors pull, and the ruler guides shown, locked
    /// or not, pull the pointer into line where they run. It snaps without Smart Guides, so it
    /// draws none of their labels and lines.
    pub(super) fn for_snap_to_point(mut self, cx: &ToolContext) -> Self {
        self.style = GuideStyle { lines: false, labels: false, ..GuideStyle::of(cx) };
        self.anchors_only().with_rulers(cx)
    }

    /// These targets and the ruler guides, when they are shown: they pull a point into line where
    /// they run, and onto an angled one. Lock Guides keeps them from being picked, not from pulling.
    pub(super) fn with_rulers(mut self, cx: &ToolContext) -> Self {
        if cx.guides_visible {
            let (angled, square): (Vec<_>, Vec<_>) =
                cx.doc.ruler_guides().into_iter().filter(|g| cx.doc.guide_shown(g)).partition(|g| g.slant().is_some());
            self.rulers = square.iter().map(|g| Ruler { vertical: g.vertical, pos: g.pos, span: cx.doc.guide_effective_span(g) }).collect();
            self.ruler_lines = angled
                .into_iter()
                .map(|g| {
                    let span = cx.doc.guide_effective_span(&g);
                    (g, span)
                })
                .collect();
        }
        self
    }

    /// These targets without the ruler guides, once they stop showing during the drag they were
    /// gathered for (#8363).
    pub(crate) fn forget_rulers(&mut self) {
        self.rulers.clear();
        self.ruler_lines.clear();
    }

    /// These targets' points, lines and ruler guides that lie on whole pixels, for the guides of
    /// art Snap to Pixel has rounded: it lines up with them within [`PIXEL_ALIGNED`]. Paths and
    /// even spacing are left out.
    pub(crate) fn on_pixels(&self) -> Self {
        self.on_pixels_or(|_| false, |_| false)
    }

    /// [`Self::on_pixels`] with the targets whose x satisfies `x` or whose y satisfies `y` as well:
    /// with Use Preview Bounds on, art whose drawn edge is on a whole pixel has its geometric edge
    /// beside it, half a stroke away.
    pub(crate) fn on_pixels_or(&self, x: impl Fn(f64) -> bool, y: impl Fn(f64) -> bool) -> Self {
        let x = |v: f64| is_whole(v) || x(v);
        let y = |v: f64| is_whole(v) || y(v);
        Self {
            points: self.points.iter().filter(|(p, _)| x(p.x) && y(p.y)).copied().collect(),
            xs: self.xs.iter().filter(|(v, ..)| x(*v)).copied().collect(),
            ys: self.ys.iter().filter(|(v, ..)| y(*v)).copied().collect(),
            rulers: self.rulers.iter().filter(|r| if r.vertical { x(r.pos) } else { y(r.pos) }).cloned().collect(),
            style: self.style,
            ..Self::default()
        }
    }

    /// Whether [`Self::forget_hidden_guides`] has anything to take out.
    fn holds_hidden_guides(&self, cx: &ToolContext) -> bool {
        let rulers = !self.rulers.is_empty() || !self.ruler_lines.is_empty();
        !cx.guides_visible && (rulers || self.guide_objects.is_some() || self.boxes_without_guides.is_some())
    }

    /// These targets without the ruler guides and the guide objects (paths made into guides) once
    /// the guides are hidden. Locked guides stay, and so do the anchors and segments of a guide
    /// object being reshaped or drawn.
    pub(crate) fn forget_hidden_guides(&mut self, cx: &ToolContext) {
        if cx.guides_visible {
            return;
        }
        self.forget_rulers();
        if let Some(boxes) = self.boxes_without_guides.take() {
            self.boxes = boxes;
        }
        if let Some(g) = self.guide_objects.take() {
            let mut points: Vec<_> = std::mem::take(&mut self.points).into_iter().enumerate().collect();
            take_out(&mut points, &g.points, |(_, p)| point_key(p));
            take_out(&mut self.xs, &g.xs, line_key);
            take_out(&mut self.ys, &g.ys, line_key);
            // Each piece that stays keeps its middle and owner at its new index.
            let mut segments: Vec<_> = std::mem::take(&mut self.segments).into_iter().enumerate().collect();
            take_out(&mut segments, &g.segments, |(_, s)| segment_key(s));
            self.cut = segments.iter().enumerate().filter_map(|(at, (old, _))| self.cut.remove(old).map(|m| (at, m))).collect();
            let mut sides: Vec<_> = std::mem::take(&mut self.sides).into_iter().enumerate().collect();
            take_out(&mut sides, &g.sides, |(_, s)| segment_key(s));
            if let Some(owners) = &mut self.owners {
                owners.points = points.iter().map(|(old, _)| owners.points.get(*old).copied().flatten()).collect();
                remap_owners(&mut owners.segments, segments.iter().map(|&(old, _)| old));
                remap_owners(&mut owners.sides, sides.iter().map(|&(old, _)| old));
            }
            self.points = points.into_iter().map(|(_, p)| p).collect();
            self.segments = segments.into_iter().map(|(_, s)| s).collect();
            self.sides = sides.into_iter().map(|(_, s)| s).collect();
        }
    }

    /// The point of an angled ruler guide ([`Self::ruler_lines`]) nearest `p`, within `tol` of it,
    /// where it runs.
    fn on_ruler_line(&self, p: Point, tol: f64) -> Option<Point> {
        self.ruler_lines
            .iter()
            .filter(|(g, span)| g.offset(p).abs() <= tol && span.is_none_or(|(a, b)| (a - tol..=b + tol).contains(&g.along(p))))
            .min_by(|a, b| a.0.offset(p).abs().total_cmp(&b.0.offset(p).abs()))
            .map(|(g, _)| g.point_at(g.along(p)))
    }

    /// The ruler guides alone ([`Self::with_rulers`]): what a dragged selection's grabbed point
    /// still snaps to with View → Snap to Point when Smart Guides line the selection up.
    pub(crate) fn rulers(cx: &ToolContext) -> Self {
        Self::default().styled(cx).with_rulers(cx)
    }

    /// What a dragged selection's grabbed point snaps to with View → Snap to Point and Smart
    /// Guides off: the anchors of the art but `exclude` and the ruler guides.
    pub fn snap_to_point(cx: &ToolContext, exclude: &[NodeId]) -> Option<Self> {
        (cx.snap_to_point && !cx.smart_guides).then(|| Self::collect(cx.snap_art(), exclude, None).for_snap_to_point(cx))
    }

    /// The gridlines (one every `step` from the page's origin, as
    /// [`craft_geom::snap::snap_to_grid`] places them) at and either side of the nearest one
    /// to each of `points`, as lines to line up with.
    pub(super) fn grid_lines(points: impl IntoIterator<Item = Point>, step: f64, mark: Option<(f64, [u8; 3])>) -> Self {
        let mut t = Targets {
            style: GuideStyle { lines: false, labels: false, ..Default::default() },
            grid_resize_mark: mark.map(|(reach, color)| (step, reach, color)),
            ..Default::default()
        };
        let line = |v: f64, k: i32| craft_geom::snap::snap_to_grid(v, step, 0.0) + f64::from(k) * step;
        for p in points {
            for k in -1..=1 {
                let (x, y) = (line(p.x, k), line(p.y, k));
                t.xs.push((x, Point::new(x, p.y), Kind::Guide));
                t.ys.push((y, Point::new(p.x, y), Kind::Guide));
            }
        }
        t.index()
    }

    /// Targets for a transform tool's dragged reference point: all the art, the selection included
    /// (it stays where it is), its path segments too, and the ruler guides. Guide objects count
    /// unless the guides are hidden, and art on template layers unless the templates are hidden.
    pub(crate) fn for_reference_point(cx: &ToolContext) -> Self {
        let mut hidden = vec![];
        if cx.hide_templates || !cx.guides_visible {
            let left_out = |n: &Node| n.hidden_by_view(cx.hide_templates, !cx.guides_visible);
            walk_but(&cx.doc.layers, &HashSet::new(), &mut |n| hidden.extend(left_out(n).then_some(n.id)));
        }
        Self::collect_inner(cx.snap_art(), &hidden, &[], None, Gather::Segments).with_rulers(cx)
    }

    /// Anchors, box corners ([`box_corners`], turned or not) and centres of the visible leaves under
    /// `roots` (the roots included) whose bounds or box reach into `near`, of the art `art` keeps, and
    /// with `segments` the path segments that may reach into it and the sides of those boxes, for
    /// their middles. A leaf under two of the roots counts once, so its segments do not cross
    /// themselves. What a clipping mask hides does not count. Nothing inside a hidden group or layer
    /// counts, nor with `skip_guides` the guide objects, nor with `skip_templates` anything on a
    /// template layer.
    pub(super) fn near<'a>(
        art: impl Into<SnapArt<'a>>,
        roots: &[NodeId],
        near: Rect,
        segments: bool,
        skip_guides: bool,
        skip_templates: bool,
    ) -> Self {
        let art = art.into();
        let doc = art.doc;
        let mut templates = HashSet::new();
        let mut layers: Vec<_> = if skip_templates { doc.layers.iter().collect() } else { vec![] };
        while let Some(l) = layers.pop() {
            if l.is_template() {
                templates.insert(l.id);
            } else {
                layers.extend(l.children().into_iter().flatten().filter(|c| c.is_layer()));
            }
        }
        let on_template = |id: NodeId| !templates.is_empty() && doc.ancestry(id).is_some_and(|a| a.iter().any(|l| templates.contains(l)));
        let mut t = Targets::default();
        let symbols = doc.symbol_boxes();
        let mut seen = HashSet::new();
        let mut prepared: HashMap<NodeId, Rc<AncestorClips>> = HashMap::new();
        let reaches = |b: &Rect| b.x0 <= near.x1 && b.x1 >= near.x0 && b.y0 <= near.y1 && b.y1 >= near.y0;
        let mut push = |c: &Node| {
            if c.is_container() || (skip_guides && c.is_guide()) || !seen.insert(c.id) {
                return;
            }
            let Some(b) = leaf_bounds(c, &symbols).filter(|b| art.keeps(*b)) else { return };
            let corners = box_corners(c, &symbols);
            if !reaches(&with_corners(b, corners)) {
                return;
            }
            let before = [t.points.len(), t.segments.len(), t.sides.len()];
            // The masks are prepared once for all the art of a container, but for its clipping path and for
            // the isolated object, which is masked on its own.
            let lineage = doc.ancestry(c.id).unwrap_or_default();
            let holder = lineage.iter().rev().nth(1).and_then(|id| doc.node(*id));
            let is_mask = holder.is_some_and(|h| h.clips_by(c));
            let prepare = || Rc::new(AncestorClips::as_drawn(doc, c.id, art.masks));
            let masks = match holder {
                Some(h) if !is_mask && art.masks.scope != Some(c.id) => prepared.entry(h.id).or_insert_with(prepare).clone(),
                _ => prepare(),
            };
            let shows = |p: &Point| masks.contains_inclusive(*p);
            if let NodeKind::Path { path, .. } = &c.kind {
                t.points.extend(path.anchors().map(|(_, _, a)| a.p).filter(shows).map(|p| (p, Kind::Anchor)));
                if segments {
                    let of =
                        |sp: &SubPath| (0..sp.segment_count()).map(|seg| segment_target(sp, seg)).filter(|(b, _)| reaches(b)).collect::<Vec<_>>();
                    for (_, seg) in path.subpaths.iter().flat_map(of) {
                        // A mask can cut a segment into many pieces, few of them near.
                        let pieces = masks.clip_segment(seg).into_iter().filter(|piece| reaches(&with_bounds(*piece).0));
                        t.push_pieces(seg, &pieces.collect::<Vec<_>>(), &masks);
                    }
                }
            } else if let Some(corners) = corners {
                t.points.extend(corners.into_iter().filter(shows).map(|c| (c, Kind::Corner)));
                if segments {
                    t.push_box_sides(corners, &masks);
                }
            }
            t.points.extend(Some(b.center()).filter(shows).map(|c| (c, Kind::Center)));
            t.record_owner(c.id, before);
        };
        for n in roots.iter().filter(|id| art.holds(**id) && doc.is_visible(**id) && !on_template(**id)).filter_map(|id| doc.node(*id)) {
            let m = drawn_transform(doc, n.id);
            let root = if m == Affine::IDENTITY {
                Cow::Borrowed(n)
            } else {
                let mut root = n.clone();
                root.transform(m, false);
                Cow::Owned(root)
            };
            push(&root);
            with_drawn_children(&root, |ch| walk_but(ch, &templates, &mut push));
        }
        t.index()
    }

    /// The owner of the target point at `index`. None for one of an artboard, a bleed or a slice.
    fn point_owner(&self, index: usize) -> Option<NodeId> {
        self.owners.as_ref()?.points.get(index).copied().flatten()
    }

    /// The owner of the path segment at `index`.
    fn path_owner(&self, index: usize) -> Option<NodeId> {
        owner_of(&self.owners.as_ref()?.segments, index)
    }

    /// The owner of the box side (`side`) or path segment at `index` whose middle a point landed on.
    fn midpoint_owner(&self, index: usize, side: bool) -> Option<NodeId> {
        let owners = self.owners.as_ref()?;
        owner_of(if side { &owners.sides } else { &owners.segments }, index)
    }

    /// The owner of the target that a point slid to `q` sits right on, in the order of
    /// [`Self::lined_up`]. None for a point only in line with a target.
    fn owner_on(&self, q: Point) -> Option<NodeId> {
        let on = |at: Point| at.distance(q) <= PIXEL_ALIGNED;
        if let Some((index, _)) = self.point_source(q, 1e-9) {
            return self.point_owner(index);
        }
        if let Some((_, segment)) = self.crossing_source(q, 0.01, self).filter(|(at, _)| on(*at)) {
            return self.path_owner(segment?);
        }
        let (_, index, side) = self.midpoint_source(q, 0.01).filter(|(at, ..)| on(*at))?;
        self.midpoint_owner(index, side)
    }

    /// Snap to the nearest anchor, box corner or center if one is in reach. Otherwise, try a
    /// crossing, a segment midpoint, the nearest segment, or alignment with targets, in that order.
    /// Returns the snapped point and guide overlays. A line shows only where targets line up
    /// through the point and Alignment Guides is on.
    pub fn snap_point(&self, p: Point, tol: f64) -> (Point, Vec<Overlay>) {
        self.snap_from(p, None, tol)
    }

    /// Snap a drawn point `p` as [`Self::snap_point`] does, and when it leaves `from` (the anchor
    /// before it, a shape's start): with Shift held it keeps to its angles round it, sliding along
    /// that way into line with the nearest target; else, before lining up, it lands on a
    /// construction guide through it, where a target's line crosses the guide if one does nearby.
    pub fn snap_from(&self, p: Point, from: Option<&Leave>, tol: f64) -> (Point, Vec<Overlay>) {
        let (q, guides, _) = self.snap_hit(p, from, tol);
        (q, guides)
    }

    /// [`Self::snap_from`], and whether `p` landed on a target (an anchor, box corner or center, a
    /// crossing, a midpoint, a segment, a construction guide or a target's line), whether or not its
    /// guides show. A point Shift kept to its angle without lining up with a target landed on none.
    pub(crate) fn snap_hit(&self, p: Point, from: Option<&Leave>, tol: f64) -> (Point, Vec<Overlay>, bool) {
        let (q, guides, held, _) = self.snap_result(p, from, tol, tol, true);
        (q, guides, held.contains(&true))
    }

    /// The snapped point, its guides, the axes it holds, and the object it lands on.
    pub(super) fn drawing_hit(&self, p: Point, from: Option<&Leave>, tol: f64) -> SnapHit {
        self.snap_result(p, from, tol, tol, false)
    }

    /// The guides of what a drawn point on a whole pixel, `q`, lies on or lines up with. `reach` is
    /// the snapping tolerance in document units, which sizes the square corner mark.
    pub(super) fn guides_at(&self, q: Point, from: Option<&Leave>, reach: f64) -> Vec<Overlay> {
        self.snap_result(q, from, PIXEL_ALIGNED, reach, false).1
    }

    /// Snap `p` within `tol` and report the winning target's owner. `mark` sizes the corner mark.
    fn snap_result(&self, p: Point, from: Option<&Leave>, tol: f64, mark: f64, construction_target: bool) -> SnapHit {
        if let Some(f) = from
            && let Some(q) = f.constrained(p)
        {
            return match self.slide(f.at, q - f.at, q, tol, true) {
                Some((q, target)) => (q, self.lined_up(q, target, None), [true; 2], self.owner_on(q)),
                None => (q, vec![], [false; 2], None),
            };
        }
        if let Some((index, (q, k))) = self.point_source(p, tol) {
            return (q, self.landed_on(q, k.label(), q, None), [true; 2], self.point_owner(index));
        }
        if let Some((q, segment)) = self.crossing_source(p, tol, self) {
            return (q, self.landed_on(q, "intersect", q, None), [true; 2], segment.and_then(|i| self.path_owner(i)));
        }
        if let Some(f) = from.filter(|f| f.contact)
            && let Some((q, perpendicular, dir, segment)) = self.touching(f.at, p, tol)
        {
            return (q, self.touch_guides(f.at, q, perpendicular, dir, mark), [true; 2], self.path_owner(segment));
        }
        if let Some((q, index, side)) = self.midpoint_source(p, tol) {
            return (q, self.landed_on(q, "midpoint", q, None), [true; 2], self.midpoint_owner(index, side));
        }
        if let Some((index, _, q)) = self.segment_source(p, tol) {
            return (q, self.label(q, Kind::Edge.label()).into_iter().collect(), [true; 2], self.path_owner(index));
        }
        if let Some(q) = self.on_ruler_line(p, tol) {
            let (out, ov, held) = self.snap_line_up(p, tol, &[], &[]);
            if held.contains(&true) {
                return (out, ov, [true; 2], None);
            }
            return (q, self.label(q, Kind::Guide.label()).into_iter().collect(), [true; 2], None);
        }
        // A construction guide through the point it leaves, else a dragged segment's extension:
        // it lands on the guide, sliding into line with a target crossing it nearby.
        if let Some((at, dir, q, own_construction)) = from
            .and_then(|f| f.construction(p, tol).map(|(dir, q)| (f.at, dir, q, true)))
            .or_else(|| self.extension(p, tol).map(|(at, dir, q)| (at, dir, q, false)))
            .or_else(|| self.on_angled(p, tol).map(|(at, dir, q)| (at, dir, q, false)))
        {
            let construction = |q: Point| Overlay::Line { a: at, b: q, color: self.style.color, dashed: false };
            return match self.slide(at, dir, q, tol, false) {
                Some((q, target)) => {
                    let guides = std::iter::once(construction(q)).chain(self.lined_up(q, target, None)).collect();
                    (q, guides, [true; 2], self.owner_on(q))
                }
                None => (q, vec![construction(q)], [construction_target || !own_construction; 2], None),
            };
        }
        let (q, guides, held) = self.snap_line_up(p, tol, &self.xs, &self.ys);
        (q, guides, held, None)
    }

    /// `p` lined up with the nearest of the lines `xs` (upright) and `ys` (level) and the
    /// vertical and horizontal ruler guides running past it, each axis within `tol`: where it
    /// goes, the guides showing it, and whether it lined up on each axis (x, y).
    fn snap_line_up(&self, p: Point, tol: f64, xs: &[(f64, Point, Kind)], ys: &[(f64, Point, Kind)]) -> (Point, Vec<Overlay>, [bool; 2]) {
        let mut out = p;
        let mut ov = vec![];
        // The targets' lines along one axis and the ruler guides running past `p`, the nearest
        // within reach of `v`.
        let nearest = |lines: &[(f64, Point, Kind)], vertical: bool, v: f64| {
            let rulers = self.rulers.iter().filter(|r| r.vertical == vertical).filter_map(|r| r.line_at(p, tol));
            lines_near(lines, v, tol)
                .iter()
                .copied()
                .chain(rulers)
                .filter(|(t, ..)| (t - v).abs() <= tol)
                .min_by(|a, b| (a.0 - v).abs().total_cmp(&(b.0 - v).abs()))
        };
        let mut aligned = [false; 2];
        if let Some((x, from, _)) = nearest(xs, true, p.x) {
            out.x = x;
            aligned[0] = true;
            ov.extend(self.line(from, Point::new(x, p.y)));
        }
        if let Some((y, from, _)) = nearest(ys, false, p.y) {
            out.y = y;
            aligned[1] = true;
            ov.extend(self.line(from, Point::new(p.x, y)));
        }
        if aligned.contains(&true) {
            ov.extend(self.label(out, "align"));
        }
        (out, ov, aligned)
    }

    /// Where a line from `at` through a point near `p` touches a target segment: square to it
    /// (`perpendicular`, the foot of the perpendicular from `at`) or just grazing a curve
    /// (`tangent`), within `tol` of `p`. The point, whether it is the perpendicular one, and the
    /// segment's direction and index. Targets gather segments for drawn points and dragged anchors only.
    pub(super) fn touching(&self, at: Point, p: Point, tol: f64) -> Option<(Point, bool, Vec2, usize)> {
        if !(self.tangent || self.perpendicular) || ![at.x, at.y, p.x, p.y, tol].iter().all(|v| v.is_finite()) {
            return None;
        }
        let mut best: Option<(f64, Point, bool, Vec2, usize)> = None;
        // Every segment in reach is tried: their order is the document's, not the distance.
        for (index, (_, seg)) in self.segments.iter().enumerate().filter(|(_, (b, _))| b.inflate(tol, tol).contains(p)) {
            let curved = !matches!(seg, PathSeg::Line(_));
            for (perpendicular, wanted) in [(true, self.perpendicular && !curved), (false, self.tangent && curved)] {
                if !wanted {
                    continue;
                }
                for t in touch_params(seg, at, perpendicular) {
                    let (q, d) = (seg.eval(t), seg_direction(seg, t));
                    let dist = q.distance(p);
                    if dist <= tol && q.distance(at) > tol && best.is_none_or(|b| dist < b.0) {
                        best = Some((dist, q, perpendicular, d, index));
                    }
                }
            }
        }
        best.map(|(_, q, perpendicular, d, index)| (q, perpendicular, d, index))
    }

    /// The guides of a point landed where the line from `at` touches a segment at `q` running
    /// along `dir`: the line itself, a square corner mark for the perpendicular, and the label.
    fn touch_guides(&self, at: Point, q: Point, perpendicular: bool, dir: Vec2, tol: f64) -> Vec<Overlay> {
        let mut out: Vec<Overlay> = self.line(at, q).into_iter().collect();
        let (u, v) = (at - q, dir);
        if perpendicular && self.style.lines && u.hypot2() > 1e-18 && v.hypot2() > 1e-18 {
            let (u, v) = (u / u.hypot(), v / v.hypot());
            let s = tol * 1.5;
            let mut mark = BezPath::new();
            mark.move_to(q + u * s);
            mark.line_to(q + u * s + v * s);
            mark.line_to(q + v * s);
            out.push(Overlay::Path { path: mark, color: self.style.color, width: 1.0, dashed: false });
        }
        out.extend(self.label(q, if perpendicular { "perpendicular" } else { "tangent" }));
        out
    }

    /// Snap to Tangent for a circle drawn around `center` with radius `r`: the radius nearest `r`,
    /// within `tol` of it, at which the circle touches a target segment (where the line from
    /// `center` meets the path square, at a point the path runs smoothly through), and the guides
    /// showing it. None with an anchor, a center or a crossing within `tol` of the pointer `p`, or
    /// at `corner`, where the drawn point snapped to: those win as they do for a drawn point. At
    /// most 256 segments are measured, the ones nearest `p` when more cross the ring round
    /// `center` at radius `r`.
    pub(super) fn tangent_radius(&self, center: Point, p: Point, corner: Point, r: f64, tol: f64) -> Option<(f64, Vec<Overlay>)> {
        /// How many segments one pointer move measures at most.
        const MAX_SEGMENTS: usize = 256;
        let finite = [center.x, center.y, p.x, p.y, corner.x, corner.y, r, tol].iter().all(|v| v.is_finite());
        if !self.tangent || !finite || r < 0.0 || tol <= 0.0 {
            return None;
        }
        if self.has_point_near(p, tol) || self.crossing(p, tol).is_some() {
            return None;
        }
        // The corner snapped onto a point or a crossing: it lies on one, not merely near.
        let on = |q: Point| q.distance(corner) <= 1e-9 * (1.0 + corner.x.abs().max(corner.y.abs()));
        if self.nearest_point(corner, tol).is_some_and(|(q, _)| on(q)) || self.crossing(corner, tol).is_some_and(on) {
            return None;
        }
        let (lo, hi) = (r - tol, r + tol);
        // A segment can touch the circle only if part of its control bounds lies within the ring
        // between `lo` and `hi` around the center.
        let in_ring = |b: &Rect| {
            let near = Point::new(center.x.clamp(b.x0, b.x1), center.y.clamp(b.y0, b.y1)).distance(center);
            let far = (center.x - b.x0).abs().max((center.x - b.x1).abs()).hypot((center.y - b.y0).abs().max((center.y - b.y1).abs()));
            near <= hi && far >= lo
        };
        let mut best: Option<(f64, Point, Vec2)> = None;
        let mut offer = |q: Point, d: Vec2| {
            let rho = q.distance(center);
            if rho > tol && (rho - r).abs() <= tol && best.is_none_or(|(b, ..)| (rho - r).abs() < (b - r).abs()) {
                best = Some((rho, q, d));
            }
        };
        let mut ring: Vec<&(Rect, PathSeg)> = self.segments.iter().filter(|(b, _)| in_ring(b)).collect();
        if ring.len() > MAX_SEGMENTS {
            let from_p = |b: &Rect| Point::new(p.x.clamp(b.x0, b.x1), p.y.clamp(b.y0, b.y1)).distance(p);
            ring.select_nth_unstable_by(MAX_SEGMENTS, |a, b| from_p(&a.0).total_cmp(&from_p(&b.0)));
            ring.truncate(MAX_SEGMENTS);
        }
        let near: Vec<&PathSeg> = ring.into_iter().map(|(_, s)| s).collect();
        for (i, seg) in near.iter().enumerate() {
            // A circle around the same center lies along such a curve rather than touching it.
            if runs_round(seg, center) {
                continue;
            }
            for (q, d) in radial_touches(seg, center) {
                offer(q, d);
            }
            // At an end square to the center the circle touches the path only where the next
            // segment carries on in the same direction: at a corner or an open end it meets it.
            // That segment ends on the circle too, so it is in the ring; when more than
            // MAX_SEGMENTS segments are in the ring and it is not among those kept, the end is not
            // offered.
            for (at_start, end) in [(true, seg.start()), (false, seg.end())] {
                let d = end_direction(seg, at_start);
                if square_to(end - center, d) && continues_smoothly(&near, i, end, at_start) {
                    offer(end, d);
                }
            }
        }
        let (rho, q, d) = best?;
        Some((rho, self.touch_guides(center, q, false, d, tol)))
    }

    /// The segment extension nearest `p`, within `tol` of it (and `p` farther than that from the
    /// end it starts at): that end, its direction and where `p` lands on it. Where `p` is nearer
    /// the horizontal or the vertical through that end there is none: lining up with it ("align")
    /// is what straightens a segment that is nearly level or upright.
    fn extension(&self, p: Point, tol: f64) -> Option<(Point, Vec2, Point)> {
        self.extensions
            .iter()
            .filter(|(at, _)| at.distance(p) > tol)
            .map(|&(at, d)| (at, d, at + d * (p - at).dot(d)))
            .map(|(at, d, q)| (at, d, q, q.distance(p)))
            .filter(|(at, .., dist)| *dist <= tol && (p.x - at.x).abs().min((p.y - at.y).abs()) > *dist)
            .min_by(|a, b| a.3.total_cmp(&b.3))
            .map(|(at, d, q, _)| (at, d, q))
    }

    /// The angled glyph guide ([`Self::angled`]) nearest `p`, within `tol` of it: a point on it, its
    /// direction and where `p` lands on it.
    fn on_angled(&self, p: Point, tol: f64) -> Option<(Point, Vec2, Point)> {
        self.angled
            .iter()
            .map(|&(at, d)| (at, d, at + d * (p - at).dot(d)))
            .map(|(at, d, q)| (at, d, q, q.distance(p)))
            .filter(|(.., dist)| *dist <= tol)
            .min_by(|a, b| a.3.total_cmp(&b.3))
            .map(|(at, d, q, _)| (at, d, q))
    }

    /// Is a target point (an anchor, a box corner, a centre) within `tol` of `p`?
    pub(crate) fn has_point_near(&self, p: Point, tol: f64) -> bool {
        within(&self.points, |q| q.0.x, p.x, tol).iter().any(|(q, _)| q.distance(p) <= tol)
    }

    /// Is a segment of one of the paths that `counts` among the targets within `tol` of `p`?
    pub(super) fn has_segment_near(&self, p: Point, tol: f64, counts: impl Fn(NodeId) -> bool) -> bool {
        self.segments.iter().enumerate().any(|(i, (b, seg))| {
            b.inflate(tol, tol).contains(p) && seg.nearest(p, 1e-6).distance_sq <= tol * tol && self.path_owner(i).is_none_or(&counts)
        })
    }

    /// The point `p` a selection is held by, its bounds now `r`, on the anchor, box corner or center
    /// nearest it within `tol`, and its guides ([`Self::landed_on`]). None when none is in reach.
    pub(crate) fn snap_held_point(&self, p: Point, r: Rect, tol: f64) -> Option<(Point, Vec<Overlay>)> {
        let (q, k) = self.nearest_point(p, tol)?;
        Some((q, self.landed_on(q, k.label(), q, Some(r + (q - p)))))
    }

    /// The anchor, box corner or centre nearest `p`, within `tol`.
    pub(super) fn nearest_point(&self, p: Point, tol: f64) -> Option<(Point, Kind)> {
        self.point_source(p, tol).map(|(_, hit)| hit)
    }

    /// [`Self::nearest_point`], with its index among the points.
    fn point_source(&self, p: Point, tol: f64) -> Option<(usize, (Point, Kind))> {
        // Where the points that `within` returns start.
        let first = self.points.partition_point(|q| q.0.x < p.x - tol);
        within(&self.points, |q| q.0.x, p.x, tol)
            .iter()
            .enumerate()
            .filter_map(|(i, &hit)| {
                let distance = hit.0.distance(p);
                (distance <= tol).then_some(((first + i, hit), distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(hit, _)| hit)
    }

    /// Slide `q`, on the line through `at` along `dir` (beyond `at` only, for a `ray`), to where
    /// the nearest target line crosses it, at most twice `tol` away. Returns the crossing and the
    /// target's own point.
    fn slide(&self, at: Point, dir: Vec2, q: Point, tol: f64, ray: bool) -> Option<(Point, Point)> {
        if !dir.hypot2().is_finite() || dir.hypot2() <= 1e-18 {
            return None;
        }
        let reach = 2.0 * tol;
        let mut best: Option<(f64, Point, Point)> = None;
        for (vertical, lines, d, a, v) in [(true, &self.xs, dir.x, at.x, q.x), (false, &self.ys, dir.y, at.y, q.y)] {
            if d.abs() <= 1e-9 {
                continue;
            }
            // The ruler guides that way count as lines too (#812).
            let rulers = self.rulers.iter().filter(|r| r.vertical == vertical).filter_map(|r| r.line_at(q, reach));
            // A line that far across the way crosses it at least that far along.
            for (t, from, _) in lines_near(lines, v, reach).iter().copied().chain(rulers) {
                let s = (t - a) / d;
                // Exactly on the line, whatever the rounding along the way.
                let hit = if vertical { Point::new(t, at.y + dir.y * s) } else { Point::new(at.x + dir.x * s, t) };
                let moved = hit.distance(q);
                if moved <= reach && (!ray || s > 0.0) && best.is_none_or(|b| moved < b.0) {
                    best = Some((moved, hit, from));
                }
            }
        }
        let glyphs = self.angled.iter().map(|&(on, e)| (on, e, None));
        let rulers = self.ruler_lines.iter().map(|(g, span)| (g.point_at(0.0), g.direction(), *span));
        for (on, e, span) in glyphs.chain(rulers) {
            let across = dir.cross(e);
            if across.abs() <= 1e-9 * dir.hypot() {
                continue;
            }
            let s = (on - at).cross(e) / across;
            let hit = at + dir * s;
            if span.is_some_and(|(lo, hi)| !(lo..=hi).contains(&e.dot(hit.to_vec2()))) {
                continue;
            }
            let moved = hit.distance(q);
            if moved <= reach && (!ray || s > 0.0) && best.is_none_or(|b| moved < b.0) {
                best = Some((moved, hit, on));
            }
        }
        best.map(|(_, hit, from)| (hit, from))
    }

    /// The guides of a point `q` slid into line with the target at `from`: the line from it and
    /// "align", or the guides of the target `q` sits right on ([`Self::landed_on`], with `moved`).
    fn lined_up(&self, q: Point, from: Point, moved: Option<Rect>) -> Vec<Overlay> {
        if !self.style.lines && !self.style.labels {
            return Vec::new();
        }
        // Within 0.01 pt the pieces of ruler guides are long enough to cross, and a guide that ends
        // beside `q` is out of reach.
        let on = |hit: Option<Point>| hit.filter(|on| on.distance(q) <= PIXEL_ALIGNED);
        let target = self
            .nearest_point(q, 1e-9)
            .map(|(on, k)| (on, k.label()))
            .or_else(|| on(self.crossing(q, 0.01)).map(|on| (on, "intersect")))
            .or_else(|| on(self.midpoint(q, 0.01)).map(|on| (on, "midpoint")));
        if let Some((on, text)) = target {
            let mut guides = self.landed_on(on, text, q, moved);
            if self.style.lines && from.distance(q) > PIXEL_ALIGNED && !guides.iter().any(|guide| matches!(guide, Overlay::Line { .. })) {
                guides.extend(self.line(from, q));
            }
            return guides;
        }
        self.line(from, q).into_iter().chain(self.label(q, "align")).collect()
    }

    /// A point `p` near no target anchor, box corner or center landed where two target paths cross
    /// ("intersect"), else on the middle of a segment or of a turned box's side ("midpoint"), else on
    /// the nearest target path ("path"), within `tol`: the point and its guides, as
    /// [`Self::snap_point`] lands it, the lines running across the moved bounds too, which are `r` with
    /// the point at `p`. The ruler guides of `rulers` count as paths that cross
    /// ([`Self::rulers`]) when the targets hold segments. None when nothing is in reach.
    pub(crate) fn snap_onto_path(&self, p: Point, r: Rect, tol: f64, rulers: Option<&Targets>) -> Option<(Point, Vec<Overlay>)> {
        if !self.segments.is_empty()
            && let Some(q) = self.crossing_with(p, tol, rulers.unwrap_or(self))
        {
            return Some((q, self.landed_on(q, "intersect", q, Some(r + (q - p)))));
        }
        if let Some(q) = self.midpoint(p, tol) {
            return Some((q, self.landed_on(q, "midpoint", q, Some(r + (q - p)))));
        }
        let q = self.on_segment(p, tol)?;
        Some((q, self.label(q, Kind::Edge.label()).into_iter().collect()))
    }

    /// [`Self::snap_onto_path`] for a selection held by a point `p` of a path's edge, its bounds
    /// now `r` (#8568). Where paths cross, or on a curved segment, the point lands as
    /// `snap_onto_path` lands it. On a straight segment, the selection then slides along that
    /// segment, so the point stays on it, into line ([`Self::slide_into_line`]), at most twice `tol`
    /// and not past the segment's ends. With nothing in line to slide to, the point lands on the segment's
    /// middle when that is in reach. Returns where the point goes and the guides.
    pub(crate) fn snap_held_onto_path(&self, p: Point, r: Rect, tol: f64, rulers: Option<&Targets>) -> Option<(Point, Vec<Overlay>)> {
        let straight_at = self.nearest_segment(p, tol).and_then(|(seg, q)| {
            let l = straight(seg)?;
            let len = (l.p1 - l.p0).hypot();
            (len.is_finite() && len > 1e-9).then_some((l, len, q))
        });
        let Some((l, len, q)) = straight_at.filter(|_| self.crossing_with(p, tol, rulers.unwrap_or(self)).is_none()) else {
            return self.snap_onto_path(p, r, tol, rulers);
        };
        let u = (l.p1 - l.p0) / len;
        // How far the point may slide each way: twice `tol`, and not past the segment's ends.
        let at = (q - l.p0).dot(u);
        let within = ((-at).max(-2.0 * tol), (len - at).min(2.0 * tol));
        let Some((s, mut ov)) = self.slide_into_line(q, r + (q - p), u, tol, within, rulers) else { return self.snap_onto_path(p, r, tol, rulers) };
        let q = q + s;
        ov.extend(self.label(q, Kind::Edge.label()));
        Some((q, ov))
    }

    /// Slide a selection that touches a straight segment at `q`, its bounds now `r`, along the
    /// segment's unit direction `u` by a way of `within` (the least and the most), until its bounds
    /// line up with the other art or are spaced evenly with it ([`Self::snap_rects_along`]), else until
    /// they line up with a ruler guide of `rulers` ([`Self::snap_moved_along_to_rulers`]). Returns the
    /// slide and its lines, without a label, or None with nothing in line to slide to.
    pub(super) fn slide_into_line(
        &self,
        q: Point,
        r: Rect,
        u: Vec2,
        tol: f64,
        within: (f64, f64),
        rulers: Option<&Targets>,
    ) -> Option<(Vec2, Vec<Overlay>)> {
        let (s, mut ov, _) = Some(self.slide_rects_along(&[r], u, tol, within))
            .filter(|(.., hit)| *hit)
            .or_else(|| rulers.map(|t| t.slide_moved_along_to_rulers(q, r, u, tol, within)).filter(|(.., hit)| *hit))?;
        ov.retain(|o| !matches!(o, Overlay::Label { .. }));
        Some((s, ov))
    }

    /// Does `q`, where a point within `tol` of a path landed ([`Self::snap_onto_path`],
    /// [`Self::snap_held_onto_path`]), sit where paths or the ruler guides of `rulers` cross, or on the
    /// middle of a segment, rather than somewhere along a path?
    pub(crate) fn is_crossing_or_midpoint(&self, q: Point, tol: f64, rulers: Option<&Targets>) -> bool {
        self.midpoint(q, 1e-3 * tol).is_some() || self.is_crossing_with(q, tol, rulers.unwrap_or(self))
    }

    /// Does `q`, where a point within `tol` of these targets landed, sit where two of them cross? Of the
    /// ruler guides alone ([`Self::rulers`]), where two ruler guides cross.
    pub(crate) fn is_crossing(&self, q: Point, tol: f64) -> bool {
        self.is_crossing_with(q, tol, self)
    }

    /// [`Self::is_crossing`] with the ruler guides from `rulers`. The lines right at `q` come first, as
    /// only so many are paired. At a high zoom those pieces of guides are so short that
    /// [`PathSeg::intersect_line`] takes them for parallel, so the longer ones within `tol` come next.
    fn is_crossing_with(&self, q: Point, tol: f64, rulers: &Targets) -> bool {
        let near = 1e-3 * tol;
        [near, tol].into_iter().any(|reach| self.crossing_with(q, reach, rulers).is_some_and(|c| c.distance(q) <= near))
    }

    /// The middle of a target segment ([`halfway`], of the whole segment where a mask cut it) nearest `p`,
    /// within `tol`. Of the path segments a point lands on, only the one nearest `p` counts, so the
    /// middle of another path does not pull `p` off the path it is on. The middles of [`Self::sides`]
    /// all count.
    fn midpoint(&self, p: Point, tol: f64) -> Option<Point> {
        self.midpoint_source(p, tol).map(|(q, ..)| q)
    }

    /// The midpoint, its index, and whether it belongs to a box side.
    fn midpoint_source(&self, p: Point, tol: f64) -> Option<(Point, usize, bool)> {
        // How far each segment in reach is, where it is in `list`, and the segment.
        let in_reach = |list: &[(Rect, PathSeg)]| -> Vec<(f64, usize, PathSeg)> {
            list.iter()
                .enumerate()
                .filter(|(_, (b, _))| b.inflate(tol, tol).contains(p))
                .map(|(at, (_, s))| (s.nearest(p, 1e-6).distance_sq.sqrt(), at, *s))
                .filter(|(distance, ..)| *distance <= tol)
                .collect()
        };
        let paths = in_reach(&self.segments);
        let nearest = paths.iter().map(|(distance, ..)| *distance).fold(f64::INFINITY, f64::min);
        paths
            .into_iter()
            .filter(|(distance, ..)| *distance <= nearest + 1e-6)
            .filter_map(|(_, at, s)| self.cut.get(&at).copied().unwrap_or_else(|| halfway(&s)).map(|q| (q, at, false)))
            .chain(in_reach(&self.sides).into_iter().filter_map(|(_, at, s)| halfway(&s).map(|q| (q, at, true))))
            .map(|(q, at, side)| (q.distance(p), q, at, side))
            .filter(|(distance, ..)| *distance <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, q, at, side)| (q, at, side))
    }

    /// The nearest point within `tol` of `p` on a target segment.
    fn on_segment(&self, p: Point, tol: f64) -> Option<Point> {
        self.nearest_segment(p, tol).map(|(_, q)| q)
    }

    /// [`Self::on_segment`], with the segment the point is on.
    fn nearest_segment(&self, p: Point, tol: f64) -> Option<(PathSeg, Point)> {
        self.segment_source(p, tol).map(|(_, seg, q)| (seg, q))
    }

    /// The nearest segment's index, geometry, and point.
    fn segment_source(&self, p: Point, tol: f64) -> Option<(usize, PathSeg, Point)> {
        self.segments
            .iter()
            .enumerate()
            .filter(|(_, (b, _))| b.inflate(tol, tol).contains(p))
            .map(|(i, (_, c))| (i, c, c.nearest(p, 1e-6)))
            .filter(|(_, _, n)| n.distance_sq <= tol * tol)
            .min_by(|a, b| a.2.distance_sq.total_cmp(&b.2.distance_sq))
            .map(|(i, c, n)| (i, *c, c.eval(n.t)))
    }

    /// Other visible paths a width point or its handles can land on. Locked paths count,
    /// but the edited stroke (including all members of a compound) cannot attract itself.
    pub(crate) fn for_width(cx: &ToolContext, owner: NodeId) -> Self {
        let art = cx.snap_art();
        let visible = super::snap::visible(cx);
        // Include zero-area bounds, such as a straight path along an edge of the window.
        let shown = |b: Rect| visible.is_none_or(|v| b.x0 <= v.x1 && b.x1 >= v.x0 && b.y0 <= v.y1 && b.y1 >= v.y0);
        let skip = art.skipping(&[owner]);
        let moving = HashSet::new();
        let mut targets = Self::default();
        let (mut budget, mut pieces_left) = (BUDGET, BUDGET);
        walk_but_topmost_first(&art.doc.layers, None, &skip, &moving, &mut |v| {
            let NodeKind::Path { path, guide, .. } = &v.node.kind else { return };
            if budget == 0 || (*guide && !cx.guides_visible) || (cx.hide_templates && v.outward().any(|ancestor| ancestor.node.is_template())) {
                return;
            }
            let clipped = v.masks(art.doc, art.masks);
            if (visible.is_some() || art.scope.artboard.is_some() || clipped.is_some())
                && !v
                    .node
                    .geometric_bounds()
                    .is_some_and(|bounds| shown(bounds) && art.keeps(bounds) && clipped.as_ref().is_none_or(|masks| masks.may_show(bounds)))
            {
                return;
            }
            let segments = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(move |seg| segment_target(sp, seg)));
            for (bounds, seg) in segments.filter(|(bounds, _)| shown(*bounds)).take(budget) {
                budget -= 1;
                let Some(masks) = &clipped else {
                    targets.segments.push((bounds, seg));
                    continue;
                };
                let mut pieces = masks.clip_segment(seg);
                if pieces == [seg] {
                    targets.segments.push((bounds, seg));
                } else {
                    pieces.truncate(pieces_left);
                    pieces_left -= pieces.len();
                    targets.segments.extend(pieces.into_iter().map(with_bounds));
                }
            }
        });
        targets
    }

    /// Unlike a free point, a width point must stay on its stroke and a handle on its normal.
    /// Test only that segment against nearby paths, with the same limit as [`Self::crossing`].
    /// For a handle, `except` is its own width point at the center of the stroke.
    pub(crate) fn crossing_on(&self, along: PathSeg, p: Point, tol: f64, except: Option<Point>) -> Option<Point> {
        // A center reconstructed from an arc-length fraction can miss its original crossing.
        const CENTER_EPS: f64 = 1e-3;
        self.segments
            .iter()
            .filter(|(b, c)| b.inflate(tol, tol).contains(p) && c.nearest(p, 1e-6).distance_sq <= tol * tol)
            .take(32)
            // A segment passing through the reconstructed center can solve to a crossing
            // just past the center exclusion below; skip it before solving, so the next
            // legitimate crossing is preserved within the bounded search. The take above
            // bounds the proximity candidates first, so this screen cannot widen the window.
            .filter(|(_, c)| except.is_none_or(|center| c.nearest(center, 1e-6).distance_sq > CENTER_EPS * CENTER_EPS))
            .flat_map(|(_, c)| crossings(&along, c, p))
            .filter(|q| q.distance(p) <= tol && except.is_none_or(|center| q.distance(center) > CENTER_EPS))
            .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    }

    /// Where two target paths, a path and a ruler guide, or two ruler guides cross, the crossing
    /// nearest `p` within `tol` ("intersect", #1602).
    pub(super) fn crossing(&self, p: Point, tol: f64) -> Option<Point> {
        self.crossing_with(p, tol, self)
    }

    /// [`Self::crossing`] with the axis-aligned and angled ruler guides from `rulers`.
    fn crossing_with(&self, p: Point, tol: f64, rulers: &Targets) -> Option<Point> {
        self.crossing_source(p, tol, rulers).map(|(q, _)| q)
    }

    /// The nearest crossing and the index of its nearest path, if any.
    fn crossing_source(&self, p: Point, tol: f64, rulers: &Targets) -> Option<(Point, Option<usize>)> {
        // A ruler guide running past, as a short line through the reach of `p`.
        let ruler = |r: &Ruler| {
            let (pos, ..) = r.line_at(p, tol)?;
            let (across, along) = if r.vertical { (p.x, p.y) } else { (p.y, p.x) };
            let (a, b) = (along - tol, along + tol);
            ((pos - across).abs() <= tol)
                .then(|| PathSeg::Line(if r.vertical { Line::new((pos, a), (pos, b)) } else { Line::new((a, pos), (b, pos)) }))
        };
        let near: Vec<_> = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, (b, _))| b.inflate(tol, tol).contains(p))
            .filter_map(|(i, (_, c))| {
                let d = c.nearest(p, 1e-6).distance_sq;
                (d <= tol * tol).then_some((*c, Some((i, d))))
            })
            .chain(rulers.rulers.iter().filter_map(ruler).map(|seg| (seg, None)))
            // Clip angled rulers to both the pointer's reach and their actual artboard span.
            .chain(rulers.ruler_lines.iter().filter_map(|(g, span)| {
                if g.offset(p).abs() > tol {
                    return None;
                }
                let along = g.along(p);
                let (mut lo, mut hi) = (along - tol, along + tol);
                if let Some((a, b)) = span {
                    lo = lo.max(*a);
                    hi = hi.min(*b);
                }
                (lo <= hi).then(|| (PathSeg::Line(Line::new(g.point_at(lo), g.point_at(hi))), None))
            }))
            // shortcut: the first 32 lines in reach are paired, raise it if busier crossings matter
            .take(32)
            .collect();
        let mut best: Option<(Point, Option<usize>)> = None;
        for (i, (a, first)) in near.iter().enumerate() {
            for (b, second) in near.iter().skip(i + 1) {
                let hits: Vec<Point> = match (a, b) {
                    (PathSeg::Line(l), c) | (c, PathSeg::Line(l)) => c.intersect_line(*l).iter().map(|x| l.eval(x.line_t)).collect(),
                    // A copy in place runs along the curve and crosses it nowhere.
                    _ if a == b || *a == b.reverse() => vec![],
                    _ => meeting(a, b, p).into_iter().collect(),
                };
                for q in hits {
                    if q.distance(p) <= tol && best.is_none_or(|(b, _)| q.distance(p) < b.distance(p)) {
                        let path = match (first, second) {
                            (Some((_, da)), Some((ib, db))) if db < da => Some(*ib),
                            _ => first.or(*second).map(|(i, _)| i),
                        };
                        best = Some((q, path));
                    }
                }
            }
        }
        best
    }

    /// Snap a ruler guide at `v` (the x of a vertical one, the y of a horizontal one) into line
    /// with the nearest edge, centre or anchor within `tol`: where it goes, and a label there.
    #[cfg(test)]
    pub fn snap_guide(&self, vertical: bool, v: f64, tol: f64) -> (f64, Vec<Overlay>) {
        self.snap_guide_hit(vertical, v, tol).unwrap_or((v, vec![]))
    }

    pub(crate) fn snap_guide_hit(&self, vertical: bool, v: f64, tol: f64) -> Option<(f64, Vec<Overlay>)> {
        let along = |q: &Point| if vertical { q.x } else { q.y };
        let lines = if vertical { &self.xs } else { &self.ys };
        let best = lines_near(lines, v, tol)
            .iter()
            .map(|(t, from, k)| (*t, *from, *k))
            .chain(self.points.iter().map(|(q, k)| (along(q), *q, *k)))
            .filter(|(t, ..)| (t - v).abs() <= tol)
            .min_by(|a, b| (a.0 - v).abs().total_cmp(&(b.0 - v).abs()));
        best.map(|(t, from, k)| (t, self.label(from, k.label()).into_iter().collect()))
    }

    /// Snap a dragged point that carries others along at `offsets` (a resize handle and the
    /// bleed edge beyond it): onto an anchor or centre near the point itself, otherwise into line
    /// with targets, each axis on whichever of them comes nearest.
    pub fn snap_point_with(&self, p: Point, offsets: &[Vec2], tol: f64) -> (Point, Vec<Overlay>) {
        if self.has_point_near(p, tol) {
            return self.snap_point(p, tol);
        }
        let rects: Vec<Rect> = std::iter::once(Vec2::ZERO).chain(offsets.iter().copied()).map(|o| Rect::from_points(p + o, p + o)).collect();
        let (adj, mut ov, aligned) = self.align_rects(&rects, tol);
        let out = p + adj;
        if aligned.contains(&true) {
            ov.extend(self.label(out, "align"));
        }
        (out, ov)
    }

    /// Snap a moving rectangle (selection bounds after a move by `d`): tries its corners/edges/centre.
    pub fn snap_rect(&self, r: Rect, tol: f64) -> (Vec2, Vec<Overlay>) {
        self.snap_rects(&[r], tol)
    }

    /// Snap a point that may only move along `dir` (the grabbed point of a move Shift keeps to its
    /// line): onto the point of that line nearest an anchor or center within `tol` of `p`, labeled
    /// at the anchor or center, with the alignment lines the point lies on there, else to where the
    /// nearest target line or ruler guide crosses the line, at most twice `tol` away ([`Self::slide`]).
    /// `r` is the bounds that move along, with the point at `p`. Returns where it goes and the guides.
    pub(crate) fn snap_point_along(&self, p: Point, r: Option<Rect>, dir: Vec2, tol: f64) -> (Point, Vec<Overlay>) {
        let (q, guides, _) = self.snap_point_along_hit(p, r, dir, tol);
        (q, guides)
    }

    /// [`Self::snap_point_along`], and whether the point landed on a target, also when it was
    /// already there and its guides do not show.
    pub(crate) fn snap_point_along_hit(&self, p: Point, r: Option<Rect>, dir: Vec2, tol: f64) -> (Point, Vec<Overlay>, bool) {
        let l2 = dir.hypot2();
        if !l2.is_finite() || l2 <= 1e-18 {
            return (p, vec![], false);
        }
        let moved = |to: Point| r.map(|r| r + (to - p));
        if let Some((q, k)) = self.nearest_point(p, tol) {
            let at = p + dir * ((q - p).dot(dir) / l2);
            return (at, self.landed_on(q, k.label(), at, moved(at)), true);
        }
        match self.slide(p, dir, p, tol, false) {
            Some((q, from)) => (q, self.lined_up(q, from, moved(q)), true),
            None => (p, vec![], false),
        }
    }

    /// [`Self::snap_rects`] for rectangles that may only move along `dir` (a move Shift keeps to
    /// its line): they slide along it until the edge or center of one of them is in line with a
    /// target, within `tol` of it on that axis, the target that needs the shortest way along the
    /// line winning. Lining up with nothing, a single rectangle with Spacing Guides slides to where
    /// it is spaced evenly along an axis the line runs along. Returns the shift (along `dir`) and
    /// the guides.
    pub(crate) fn snap_rects_along(&self, rects: &[Rect], dir: Vec2, tol: f64) -> (Vec2, Vec<Overlay>) {
        let (s, ov, _) = self.slide_rects_along(rects, dir, tol, (f64::NEG_INFINITY, f64::INFINITY));
        (s, ov)
    }

    /// [`Self::snap_rects_along`] for a slide of `within` (the least and the most way along
    /// `dir`), also saying whether anything lined up or was spaced evenly.
    pub(crate) fn slide_rects_along(&self, rects: &[Rect], dir: Vec2, tol: f64, (lo, hi): (f64, f64)) -> (Vec2, Vec<Overlay>, bool) {
        let len = dir.hypot();
        if !len.is_finite() || len <= 1e-9 {
            return (Vec2::ZERO, vec![], false);
        }
        let u = dir / len;
        // The axes the line runs along: the x axis (`true`) and the y axis, and how far a step of
        // one along the line goes on that axis.
        let axes = [(true, u.x), (false, u.y)].into_iter().filter(|(_, c)| c.abs() > 1e-9);
        // The way along the line, the target line it lines up with, where that line starts, and
        // its axis.
        let mut best: Option<(f64, f64, Point, bool)> = None;
        for (x, c) in axes.clone() {
            let lines = if x { &self.xs } else { &self.ys };
            for r in rects {
                let vs = if x { [r.x0, r.center().x, r.x1] } else { [r.y0, r.center().y, r.y1] };
                for v in vs {
                    for (t, from, _) in lines_near(lines, v, tol).iter().filter(|(t, ..)| (t - v).abs() <= tol) {
                        let s = (t - v) / c;
                        if (lo..=hi).contains(&s) && best.is_none_or(|b| s.abs() < b.0.abs()) {
                            best = Some((s, *t, *from, x));
                        }
                    }
                }
            }
        }
        if let Some((s, t, from, x)) = best {
            let ov = rects.iter().map(|r| *r + u * s).reduce(|a, b| a.union(b)).and_then(|m| {
                if x {
                    self.line(Point::new(t, from.y.min(m.y0)), Point::new(t, from.y.max(m.y1)))
                } else {
                    self.line(Point::new(from.x.min(m.x0), t), Point::new(from.x.max(m.x1), t))
                }
            });
            return (u * s, ov.into_iter().collect(), true);
        }
        let [r] = rects else { return (Vec2::ZERO, vec![], false) };
        if self.boxes.is_empty() {
            return (Vec2::ZERO, vec![], false);
        }
        // The slide that spaces it evenly along each axis, within `lo..=hi` along the line. A slide
        // along a slanted line also moves it across, so the gaps must still be equal where it ends
        // up.
        let spaced = axes
            .filter_map(|(x, c)| {
                // A level or upright slide along that axis keeps its row.
                let level = (if x { u.y } else { u.x }).abs() <= 1e-9;
                // At most 8 slides are checked where they end up, to bound the work per pointer move.
                let checked = std::cell::Cell::new(0_usize);
                let fits = |shift: f64| {
                    let s = shift / c;
                    if !(lo..=hi).contains(&s) {
                        return false;
                    }
                    if level {
                        return true;
                    }
                    if checked.get() >= 8 {
                        return false;
                    }
                    checked.set(checked.get() + 1);
                    self.even_spacing(*r + u * s, x, tol).is_some_and(|(rest, _)| rest.abs() <= 1e-6)
                };
                self.even_spacing_by(*r, x, tol, Some(&fits)).map(|(shift, _)| (shift / c, x))
            })
            .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        let Some((s, x)) = spaced else { return (Vec2::ZERO, vec![], false) };
        let gaps = self.even_spacing(*r + u * s, x, tol).map(|(_, gaps)| gaps).unwrap_or_default();
        (u * s, gaps.into_iter().flat_map(|g| self.gap_marks(g, x, tol)).collect(), true)
    }

    /// Snap rectangles that move together (an artboard and its bleed): the edge or centre of any
    /// of them nearest a target, per axis. A single moved selection with Spacing Guides
    /// ([`Self::for_move`]) is spaced evenly along an axis that lines up with nothing
    /// ([`Self::even_spacing`]). Returns the shift and the guides.
    pub fn snap_rects(&self, rects: &[Rect], tol: f64) -> (Vec2, Vec<Overlay>) {
        let (d, ov, _) = self.snap_rects_axes(rects, tol);
        (d, ov)
    }

    /// [`Self::snap_rects`], also saying which axes (x, y) lined up or were spaced evenly.
    pub(crate) fn snap_rects_axes(&self, rects: &[Rect], tol: f64) -> (Vec2, Vec<Overlay>, [bool; 2]) {
        let (mut d, mut ov, aligned) = self.align_rects(rects, tol);
        let mut taken = aligned;
        if let [r] = rects
            && !self.boxes.is_empty()
        {
            let moved = *r + d;
            let mut spaced = false;
            for (x, lined_up) in [true, false].into_iter().zip(aligned) {
                if !lined_up && let Some((shift, _)) = self.even_spacing(moved, x, tol) {
                    *(if x { &mut d.x } else { &mut d.y }) += shift;
                    taken[usize::from(!x)] = true;
                    spaced = true;
                }
            }
            // The equal gaps, marked where the rectangle ends up.
            if spaced {
                let done = *r + d;
                for (x, lined_up) in [true, false].into_iter().zip(aligned) {
                    let gaps = if lined_up { None } else { self.even_spacing(done, x, tol) };
                    ov.extend(gaps.into_iter().flat_map(|(_, gaps)| gaps).flat_map(|g| self.gap_marks(g, x, tol)));
                }
            }
        }
        (d, ov, taken)
    }

    /// Spacing Guides along the x axis (`x`) or the y axis for the moved rectangle `r`, among the
    /// objects of its row (column): the shift (within `tol`) that leaves it as far from its
    /// neighbour before or after it as two other objects of the row are apart, or as far from both
    /// neighbours; and the equal gaps then, as (start, end, where across) along that axis.
    fn even_spacing(&self, r: Rect, x: bool, tol: f64) -> Option<(f64, Vec<[f64; 3]>)> {
        self.even_spacing_by(r, x, tol, None)
    }

    /// [`Self::even_spacing`] for the nearest shift along that axis that `accept` takes (any shift
    /// when `None`).
    fn even_spacing_by(&self, r: Rect, x: bool, tol: f64, accept: Option<&dyn Fn(f64) -> bool>) -> Option<(f64, Vec<[f64; 3]>)> {
        self.spacing_shift(r, x, tol, None, accept)
    }

    /// Equal gaps for a translation, or for moving only the given minimum or maximum edge.
    fn spacing_shift(
        &self,
        r: Rect,
        x: bool,
        tol: f64,
        moving_min: Option<bool>,
        accept: Option<&dyn Fn(f64) -> bool>,
    ) -> Option<(f64, Vec<[f64; 3]>)> {
        let (r0, r1) = span(&r, x);
        let len = r1 - r0;
        let (c0, c1) = span(&r, !x);
        // The objects beside it, before or after, overlapping it across, by where they start.
        let mut row: Vec<(Rect, f64, f64)> = self
            .boxes
            .iter()
            .map(|b| (*b, span(b, x).0, span(b, x).1))
            .filter(|(b, a0, a1)| span(b, !x).0 < c1 && span(b, !x).1 > c0 && (*a1 <= r0 + tol || *a0 >= r1 - tol))
            .collect();
        row.sort_by(|a, b| a.1.total_cmp(&b.1));
        // Where two boxes overlap across: the middle of that (or of the space between them).
        let mid = |a: &Rect, b: &Rect| (span(a, !x).0.max(span(b, !x).0) + span(a, !x).1.min(span(b, !x).1)) / 2.0;
        // Each object and the nearest one after it, unless the moved rectangle sits between them.
        let pairs: Vec<(f64, [f64; 3])> = row
            .iter()
            .filter_map(|(p, _, p1)| {
                let next = row.partition_point(|(_, a0, _)| *a0 < *p1);
                let (q, q0, _) = row.get(next)?;
                let straddles = *p1 <= r0 + tol && *q0 >= r1 - tol;
                (*q0 > *p1 && !straddles).then(|| (q0 - p1, [*p1, *q0, mid(p, q)]))
            })
            .collect();
        let before = row.iter().filter(|(_, _, a1)| *a1 <= r0 + tol).max_by(|a, b| a.2.total_cmp(&b.2));
        let after = row.iter().filter(|(_, a0, _)| *a0 >= r1 - tol).min_by(|a, b| a.1.total_cmp(&b.1));
        // The candidate position of the moving edge (the minimum edge for translation)
        // and the gap it repeats (None: equal gaps to both neighbours).
        let edge = if moving_min == Some(false) { r1 } else { r0 };
        let mut starts: Vec<(f64, Option<f64>)> = vec![];
        let mut propose = |start: f64, gap| {
            if (start - edge).abs() <= tol {
                starts.push((start, gap));
            }
        };
        if let (Some(a), Some(b)) = (before, after)
            && b.1 - a.2 > len
        {
            let centered = match moving_min {
                Some(true) => a.2 + (b.1 - r1),
                Some(false) => b.1 - (r0 - a.2),
                None => (a.2 + b.1 - len) / 2.0,
            };
            if moving_min.is_none() || (a.2 < r0 && r1 < b.1) {
                propose(centered, None);
            }
        }
        for (g, _) in &pairs {
            if moving_min != Some(false)
                && let Some(a) = before
            {
                propose(a.2 + g, Some(*g));
            }
            if moving_min != Some(true)
                && let Some(b) = after
            {
                let width = if moving_min.is_none() { len } else { 0.0 };
                propose(b.1 - g - width, Some(*g));
            }
        }
        let nearer = |a: &(f64, Option<f64>), b: &(f64, Option<f64>)| (a.0 - edge).abs().total_cmp(&(b.0 - edge).abs());
        let (start, repeats) = match accept {
            // The nearest start, the first proposed among equally near ones.
            None => starts.into_iter().min_by(nearer)?,
            Some(accept) => {
                // Nearest first; the sort is stable, so equally near starts keep the order they
                // were proposed in. Starts as near as each other are at most two shifts (one each
                // way), so the shifts refused at the current distance are few, and each is asked
                // about once.
                starts.sort_by(nearer);
                let mut refused: Vec<f64> = vec![];
                let mut at = f64::NAN;
                starts.into_iter().find(|(t, _)| {
                    let shift = t - edge;
                    if shift.abs() != at {
                        at = shift.abs();
                        refused.clear();
                    }
                    if refused.contains(&shift) {
                        return false;
                    }
                    let ok = accept(shift);
                    if !ok {
                        refused.push(shift);
                    }
                    ok
                })?
            }
        };
        let shift = start - edge;
        let (start, end) = match moving_min {
            Some(true) => (start, r1),
            Some(false) => (r0, start),
            None => (start, start + len),
        };
        let mut gaps = vec![];
        if let Some((a, _, a1)) = before
            && repeats.is_none_or(|g| (start - a1 - g).abs() <= 1e-9)
        {
            gaps.push([*a1, start, mid(a, &r)]);
        }
        if let Some((b, b0, _)) = after
            && repeats.is_none_or(|g| (b0 - end - g).abs() <= 1e-9)
        {
            gaps.push([end, *b0, mid(b, &r)]);
        }
        if let Some(g) = repeats {
            gaps.extend(pairs.iter().filter(|(pg, _)| (pg - g).abs() <= 1e-9).map(|(_, gap)| *gap));
        }
        Some((shift, gaps))
    }

    /// Space a new, axis-aligned box by moving its dragged corner. The press and any axis
    /// already held by the drawing snap stay fixed.
    pub(crate) fn snap_spacing_corner(&self, start: Point, corner: Point, held: [bool; 2], tol: f64) -> (Point, Vec<Overlay>) {
        let r = Rect::from_points(start, corner);
        if self.boxes.is_empty() || held == [true; 2] || !r.is_finite() || !tol.is_finite() || tol <= 0.0 {
            return (corner, vec![]);
        }
        if ![r.width(), r.height()].into_iter().all(|len| len.is_finite() && len > 0.0) {
            return (corner, vec![]);
        }
        let solve = |at: Point, x: bool| {
            let (fixed, moving) = if x { (start.x, at.x) } else { (start.y, at.y) };
            let min = moving < fixed;
            let fits = |shift: f64| {
                let edge = moving + shift;
                edge.is_finite() && (edge - fixed).is_finite() && if min { edge < fixed } else { edge > fixed }
            };
            self.spacing_shift(Rect::from_points(start, at), x, tol, Some(min), Some(&fits))
        };
        let mut x = (!held[0]).then(|| solve(corner, true)).flatten();
        let mut out = Point::new(corner.x + x.as_ref().map_or(0.0, |(shift, _)| *shift), corner.y);
        let mut y = (!held[1]).then(|| solve(out, false)).flatten();
        if let Some((shift, _)) = &y {
            out.y += shift;
            // The second snap can change which boxes still overlap the first axis's row.
            if x.is_some() && *shift != 0.0 {
                if let Some(hit) = solve(out, true).filter(|(shift, _)| shift.abs() <= 1e-9) {
                    x = Some(hit);
                } else {
                    out.y = corner.y;
                    y = None;
                }
            }
        }
        let guides = [(true, x), (false, y)]
            .into_iter()
            .flat_map(|(x, hit)| hit.into_iter().flat_map(move |(_, gaps)| gaps.into_iter().flat_map(move |g| self.gap_marks(g, x, tol))))
            .collect();
        (out, guides)
    }

    /// A Spacing Guides mark: a line across the gap (start, end, where across) along the x axis
    /// (`x`) or the y axis, with a tick `tick` long either side of it at each end.
    fn gap_marks(&self, [u0, u1, c]: [f64; 3], x: bool, tick: f64) -> [Overlay; 3] {
        let pt = |u: f64, c: f64| if x { Point::new(u, c) } else { Point::new(c, u) };
        let line = |a: Point, b: Point| Overlay::Line { a, b, color: self.style.color, dashed: false };
        [line(pt(u0, c), pt(u1, c)), line(pt(u0, c - tick), pt(u0, c + tick)), line(pt(u1, c - tick), pt(u1, c + tick))]
    }

    /// [`Self::snap_rects`] before Spacing Guides, also saying whether each axis (x, y) lined up
    /// (even with Alignment Guides off, or already in line, when there is no line or shift to
    /// tell).
    fn align_rects(&self, rects: &[Rect], tol: f64) -> (Vec2, Vec<Overlay>, [bool; 2]) {
        let nearest = |targets: &[(f64, Point, Kind)], along: fn(&Rect) -> [f64; 3]| {
            rects
                .iter()
                .flat_map(|r| along(r).into_iter().map(move |v| (v, *r)))
                .flat_map(|(v, r)| lines_near(targets, v, tol).iter().map(move |(t, from, _)| (t - v, *from, v, r)))
                .filter(|(d, ..)| d.abs() <= tol)
                .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
        };
        let best_x = nearest(&self.xs, |r| [r.x0, r.center().x, r.x1]);
        let best_y = nearest(&self.ys, |r| [r.y0, r.center().y, r.y1]);
        let mut d = Vec2::ZERO;
        let mut ov = vec![];
        if let Some((dx, from, x, r)) = best_x {
            d.x = dx;
            let x = x + dx;
            let (y0, y1) = (from.y.min(r.y0), from.y.max(r.y1));
            ov.extend(self.line(Point::new(x, y0), Point::new(x, y1)));
        }
        if let Some((dy, from, y, r)) = best_y {
            d.y = dy;
            let y = y + dy;
            let (x0, x1) = (from.x.min(r.x0), from.x.max(r.x1));
            ov.extend(self.line(Point::new(x0, y), Point::new(x1, y)));
        }
        (d, ov, [best_x.is_some(), best_y.is_some()])
    }

    /// Snap a selection grabbed at `p` and moved as a whole, its bounds now `r`, to the ruler
    /// guides: the grabbed point goes into line with a vertical or horizontal guide running within
    /// `tol` of it, else onto an angled guide within `tol` of it, and on an axis where none does
    /// and that is not `taken` (x, y) already, the edge or centre of `r` nearest a guide running
    /// past it within `tol` goes onto it (#5746). Returns the shift, the guides (none when nothing
    /// lines up), whether a guide held the grabbed point, and the axes (x, y) a guide put in line.
    pub(crate) fn snap_moved_to_rulers(&self, p: Point, r: Option<Rect>, tol: f64, taken: [bool; 2]) -> (Vec2, Vec<Overlay>, bool, [bool; 2]) {
        let (q, mut ov, held) = self.snap_line_up(p, tol, &[], &[]);
        // The grabbed point near an angled ruler guide lands on it.
        if !held.contains(&true)
            && let Some(q) = self.on_ruler_line(p, tol)
        {
            return (q - p, self.label(q, Kind::Guide.label()).into_iter().collect(), true, [true; 2]);
        }
        let mut d = q - p;
        let Some(r) = r.map(|r| r + d) else { return (d, ov, held.contains(&true), held) };
        // The guide upright (`vertical`) or level nearest one of `vs`, running past `r` across.
        let nearest = |vertical: bool, vs: [f64; 3]| {
            let (c, half) =
                if vertical { (Point::new(0.0, r.center().y), r.height() / 2.0) } else { (Point::new(r.center().x, 0.0), r.width() / 2.0) };
            self.rulers
                .iter()
                .filter(|g| g.vertical == vertical)
                .filter_map(|g| g.line_at(c, tol + half))
                .flat_map(|(t, from, _)| vs.into_iter().map(move |v| (t - v, t, from)))
                .filter(|(s, ..)| s.abs() <= tol)
                .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
        };
        let hx = if held[0] || taken[0] { None } else { nearest(true, [r.x0, r.center().x, r.x1]) };
        let hy = if held[1] || taken[1] { None } else { nearest(false, [r.y0, r.center().y, r.y1]) };
        let shift = Vec2::new(hx.map_or(0.0, |h| h.0), hy.map_or(0.0, |h| h.0));
        let (r, lined) = (r + shift, hx.is_some() || hy.is_some());
        d += shift;
        if let Some((_, x, from)) = hx {
            ov.extend(self.line(Point::new(x, from.y.min(r.y0)), Point::new(x, from.y.max(r.y1))));
        }
        if let Some((_, y, from)) = hy {
            ov.extend(self.line(Point::new(from.x.min(r.x0), y), Point::new(from.x.max(r.x1), y)));
        }
        if lined && !held.contains(&true) {
            ov.extend(self.label(p + d, "align"));
        }
        (d, ov, held.contains(&true), [held[0] || hx.is_some(), held[1] || hy.is_some()])
    }

    /// [`Self::snap_moved_to_rulers`] for a selection a move Shift keeps to its line (through the
    /// grabbed point `p`, along `dir`), its bounds now `r`: the edge or centre of `r` that a ruler
    /// guide runs past within `tol` goes onto it by sliding along the line, the way needing the
    /// shortest slide winning and at most twice `tol` (a line nearly parallel to a guide would
    /// carry the selection far to meet it). Returns the shift along the line and the guides.
    #[cfg(test)]
    pub(crate) fn snap_moved_along_to_rulers(&self, p: Point, r: Rect, dir: Vec2, tol: f64) -> (Vec2, Vec<Overlay>) {
        let (s, ov, _) = self.slide_moved_along_to_rulers(p, r, dir, tol, (f64::NEG_INFINITY, f64::INFINITY));
        (s, ov)
    }

    /// [`Self::snap_moved_along_to_rulers`] for a slide of `within` (the least and the most way
    /// along `dir`), also saying whether the bounds lined up with a guide.
    pub(crate) fn slide_moved_along_to_rulers(&self, p: Point, r: Rect, dir: Vec2, tol: f64, (lo, hi): (f64, f64)) -> (Vec2, Vec<Overlay>, bool) {
        let len = dir.hypot();
        if !len.is_finite() || len <= 1e-9 {
            return (Vec2::ZERO, vec![], false);
        }
        let u = dir / len;
        // The way along the line, where the guide is and where it starts, and whether it is upright.
        let mut best: Option<(f64, f64, Point, bool)> = None;
        for (vertical, c) in [(true, u.x), (false, u.y)] {
            if c.abs() <= 1e-9 {
                continue;
            }
            let vs = if vertical { [r.x0, r.center().x, r.x1] } else { [r.y0, r.center().y, r.y1] };
            let (mid, half) =
                if vertical { (Point::new(0.0, r.center().y), r.height() / 2.0) } else { (Point::new(r.center().x, 0.0), r.width() / 2.0) };
            for g in self.rulers.iter().filter(|g| g.vertical == vertical) {
                for v in vs {
                    let s = (g.pos - v) / c;
                    if (g.pos - v).abs() > tol || s.abs() > 2.0 * tol || !(lo..=hi).contains(&s) || best.is_some_and(|b| s.abs() >= b.0.abs()) {
                        continue;
                    }
                    // The guide runs past the bounds: for a slide held to `within`, where the slide
                    // puts them; for a Shift move, where the move put them.
                    let at = if lo.is_finite() || hi.is_finite() { r.center() + u * s } else { mid };
                    if let Some((t, from, _)) = g.line_at(at, tol + half) {
                        best = Some((s, t, from, vertical));
                    }
                }
            }
        }
        let Some((s, t, from, vertical)) = best else { return (Vec2::ZERO, vec![], false) };
        let moved = r + u * s;
        let line = if vertical {
            self.line(Point::new(t, from.y.min(moved.y0)), Point::new(t, from.y.max(moved.y1)))
        } else {
            self.line(Point::new(from.x.min(moved.x0), t), Point::new(from.x.max(moved.x1), t))
        };
        let mut ov: Vec<Overlay> = line.into_iter().collect();
        ov.extend(self.label(p + u * s, "align"));
        (u * s, ov, true)
    }

    /// Snap a bounding-box resize. `a` is the scale [`crate::bbox::scale_for_drag`] gave for
    /// dragging `handle` of the box `bx` (about the centre when `from_center`), in the box's own
    /// frame, and so is the result. The handle lands on an anchor or centre within `tol` on the page
    /// (labelled as [`Self::snap_point`] does), else the corners and the side it moves line up with
    /// the nearest target or ruler guide ("align"), whatever the box's angle. A handle with one way
    /// to go (a side, or a proportional corner) slides along it until one of them is on a target.
    pub fn snap_scale(&self, bx: &OrientedBox, handle: Handle, a: Affine, proportional: bool, from_center: bool, tol: f64) -> (Affine, Vec<Overlay>) {
        self.snap_scale_edges(bx, None, handle, a, proportional, from_center, tol)
    }

    /// [`Self::snap_scale`], with the edges of `edges` landing on the targets in place of the
    /// edges of `bx`. `edges` is a box in `bx`'s frame, such as the selection's geometric bounds
    /// inside the visual bounds that Use Preview Bounds shows. With its `true`, the margins between
    /// the two boxes keep their size as `bx` scales, as `object.setBounds` keeps them with Scale
    /// Strokes & Effects off; with `false` they scale with it, as `object.transform` scales them. The scale stays one of `bx`.
    #[allow(clippy::too_many_arguments)]
    pub fn snap_scale_edges(
        &self,
        bx: &OrientedBox,
        edges: Option<(Rect, bool)>,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
        tol: f64,
    ) -> (Affine, Vec<Overlay>) {
        let (out, guides, _) = self.snap_scale_edges_hit(bx, edges, handle, a, proportional, from_center, tol);
        (out, guides)
    }

    /// [`Self::snap_scale_edges`], and whether the resize landed on a target, also when it was already
    /// there and its guides do not show.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn snap_scale_edges_hit(
        &self,
        bx: &OrientedBox,
        edges: Option<(Rect, bool)>,
        handle: Handle,
        a: Affine,
        proportional: bool,
        from_center: bool,
        tol: f64,
    ) -> (Affine, Vec<Overlay>, bool) {
        type Hit = Option<(f64, Point)>;
        // Where a snap lands: in line with a target's x and/or y, or on an anchor or centre.
        type Snap = (Hit, Hit, Option<(Point, Kind)>, Handle);
        let r = bx.rect;
        let origin = if from_center { r.center() } else { handle.opposite().pos(r) };
        let (d0, [sx, _, _, sy, _, _]) = (handle.pos(r) - origin, a.as_coeffs());
        // Margins that keep their size are only measured on a box that does not flip.
        let edges = edges.filter(|(g, keep)| g.is_finite() && (!keep || (sx > 0.0 && sy > 0.0)));
        let lands = |h: Handle| scale_lands(r, edges, origin, h);
        let at = |nx: f64, ny: f64, h: Handle| {
            let (v, off) = lands(h);
            origin + Vec2::new(nx * v.x, ny * v.y) + off
        };
        let landed = |out: Affine| scale_landed(bx, edges, out);
        let (to_doc, to_local) = (bx.to_doc(), bx.to_doc().inverse());
        // A scale that collapses or flips the box is no snap.
        let valid = |n: f64, s: f64| n.is_finite() && n * s > 0.0;
        // The target line along the x axis (`x`: a vertical line) or the y axis nearest `p`, the
        // ruler guides running past it included.
        let nearest = |p: Point, x: bool| -> Hit {
            let (v, ts) = if x { (p.x, &self.xs) } else { (p.y, &self.ys) };
            let rulers = self.rulers.iter().filter(|r| r.vertical == x).filter_map(|r| r.line_at(p, tol));
            lines_near(ts, v, tol)
                .iter()
                .copied()
                .chain(rulers)
                .map(|(t, from, _)| (t, from))
                .filter(|(t, _)| (t - v).abs() <= tol)
                .min_by(|p, q| (p.0 - v).abs().total_cmp(&(q.0 - v).abs()))
        };
        // For a side or proportional corner, one parameter `s` gives scale `c + s·e` on each axis.
        let (ax, _) = handle.axes();
        let (e, c, s0) = match (handle.is_corner(), ax, proportional) {
            (true, _, _) => ((sx.signum(), sy.signum()), (0.0, 0.0), sx.abs()),
            (false, true, true) => ((1.0, sx.signum()), (0.0, 0.0), sx),
            (false, true, false) => ((1.0, 0.0), (0.0, 1.0), sx),
            (false, false, true) => ((sy.signum(), 1.0), (0.0, 0.0), sy),
            (false, false, false) => ((0.0, 1.0), (1.0, 0.0), sy),
        };
        // The points that may land on a target: the handle, and the two ends of its side.
        let i = handle as usize;
        let ends = if handle.is_corner() { [None, None] } else { [Handle::ALL.get((i + 1) % 8), Handle::ALL.get((i + 7) % 8)] };
        let (mut nx, mut ny) = (sx, sy);
        let mut snap: Snap = (None, None, None, handle);
        if handle.is_corner() && !proportional {
            // The corner goes anywhere: onto an anchor or centre, else it takes the target's x, its
            // y, or both.
            let (v, off) = lands(handle);
            let p = to_doc * at(sx, sy, handle);
            let (hx, hy) = (nearest(p, true), nearest(p, false));
            let on = self.nearest_point(p, tol).map(|(q, k)| (Some((q.x, q)), Some((q.y, q)), Some((q, k))));
            for (tx, ty, at) in on.into_iter().chain([(hx, hy, None), (hx, None, None), (None, hy, None)]) {
                if tx.is_none() && ty.is_none() {
                    continue;
                }
                let q = to_local * Point::new(tx.map_or(p.x, |h| h.0), ty.map_or(p.y, |h| h.0));
                let (mut cx, mut cy) = ((q.x - off.x - origin.x) / v.x, (q.y - off.y - origin.y) / v.y);
                // Square to the page, the axis without a target stays exactly where it was.
                if bx.angle == 0.0 {
                    (cx, cy) = (if tx.is_some() { cx } else { sx }, if ty.is_some() { cy } else { sy });
                }
                if valid(cx, sx) && valid(cy, sy) {
                    (nx, ny, snap) = (cx, cy, (tx, ty, at, handle));
                    break;
                }
            }
        } else {
            // How far the handle travels per unit of `s`: a snap may not drag it far from the
            // pointer, as it would for a target the side runs almost along.
            let travel = (e.0 * d0.x).hypot(e.1 * d0.y);
            // The snap so far: its `s`, whether it only lines up (an anchor or centre comes first),
            // how far it moves the handle, and where it lands.
            let mut best: Option<(f64, bool, f64, Snap)> = None;
            let mut consider = |s: f64, in_line: bool, found: Snap| {
                let moved = (s - s0).abs() * travel;
                if valid(s, s0) && moved <= 2.0 * tol && best.as_ref().is_none_or(|k| (in_line, moved) < (k.1, k.2)) {
                    best = Some((s, in_line, moved, found));
                }
            };
            for h in std::iter::once(handle).chain(ends.into_iter().flatten().copied()) {
                let (v, off) = lands(h);
                let base = to_doc * (origin + Vec2::new(c.0 * v.x, c.1 * v.y) + off);
                let dir = (to_doc * Point::new(e.0 * v.x, e.1 * v.y)).to_vec2();
                let p = base + dir * s0;
                // An anchor or centre beside its way: it stops at the nearest point of the way.
                let l2 = dir.hypot2();
                if l2 > 1e-18
                    && let Some((q, k)) = self.nearest_point(p, tol)
                {
                    consider((q - base).dot(dir) / l2, false, (None, None, Some((q, k)), h));
                }
                for (is_x, b, d) in [(true, base.x, dir.x), (false, base.y, dir.y)] {
                    if d.abs() <= 1e-9 {
                        continue;
                    }
                    let Some(hit) = nearest(p, is_x) else { continue };
                    consider((hit.0 - b) / d, true, if is_x { (Some(hit), None, None, h) } else { (None, Some(hit), None, h) });
                }
            }
            if let Some((s, _, _, found)) = best {
                (nx, ny, snap) = (c.0 + s * e.0, c.1 + s * e.1, found);
            }
        }
        let mut out = Affine::translate(origin.to_vec2()) * Affine::scale_non_uniform(nx, ny) * Affine::translate(-origin.to_vec2());
        let (hit_x, hit_y, on, snapped_handle) = snap;
        let mut hit = hit_x.is_some() || hit_y.is_some() || on.is_some();
        if let Some((step, reach, color)) = self.grid_resize_mark {
            let point = to_doc * at(nx, ny, snapped_handle);
            // The one-parameter solver records one winning axis. Its other candidates can
            // reach gridlines at the same scale, including a side's endpoints.
            let check_intersection = proportional && (hit_x.is_some() || hit_y.is_some());
            let aligned = |hit: Hit, is_x: bool| {
                if let Some((line, _)) = hit {
                    return Some(if is_x { Point::new(line, point.y) } else { Point::new(point.x, line) });
                }
                if !check_intersection {
                    return None;
                }
                std::iter::once(snapped_handle).chain(std::iter::once(handle)).chain(ends.into_iter().flatten().copied()).find_map(|h| {
                    let p = to_doc * at(nx, ny, h);
                    // Movement per unit of scale, rather than displacement from the original
                    // point: snapping back to scale one still reaches an intersection.
                    let dir = to_doc * at(e.0, e.1, h) - to_doc * at(0.0, 0.0, h);
                    let (value, movement) = if is_x { (p.x, dir.x) } else { (p.y, dir.y) };
                    (movement.abs() > 1e-9)
                        .then_some(value)
                        .and_then(|n| super::snap::aligned_grid_line(n, step))
                        .map(|line| if is_x { Point::new(line, p.y) } else { Point::new(p.x, line) })
                })
            };
            let marks = [aligned(hit_x, true).map(|p| (p, Vec2::new(0.0, reach))), aligned(hit_y, false).map(|p| (p, Vec2::new(reach, 0.0)))];
            return (out, marks.into_iter().flatten().map(|(p, arm)| Overlay::GridSnapGuide { a: p - arm, b: p + arm, color }).collect(), hit);
        }
        if let Some((q, k)) = on {
            // A handle kept to its way can stop beside the target, in line with it at most.
            return (out, self.landed_on(q, k.label(), to_doc * at(nx, ny, snapped_handle), Some(landed(out))), true);
        }
        let mut marks = vec![];
        if !self.boxes.is_empty() && !from_center {
            let resize = Resize { bx, edges, origin, handle, proportional };
            let ([x, y], spaced) = self.space_resize(&resize, [nx, ny], [hit_x.is_some(), hit_y.is_some()], tol);
            if !spaced.is_empty() {
                hit = true;
                (nx, ny, out) = (x, y, resize.scale([x, y]));
                marks.extend(spaced.into_iter().flat_map(|(page_x, gaps)| gaps.into_iter().flat_map(move |g| self.gap_marks(g, page_x, tol))));
            }
        }
        // The lines run from the target's own point across the resized box, on the page.
        let nr = landed(out);
        let mut ov = vec![];
        if let Some((x, from)) = hit_x {
            ov.extend(self.line(Point::new(x, from.y.min(nr.y0)), Point::new(x, from.y.max(nr.y1))));
        }
        if let Some((y, from)) = hit_y {
            ov.extend(self.line(Point::new(from.x.min(nr.x0), y), Point::new(from.x.max(nr.x1), y)));
        }
        if hit_x.is_some() || hit_y.is_some() {
            ov.extend(self.label(to_doc * at(nx, ny, handle), "align"));
        }
        ov.extend(marks);
        (out, ov, hit)
    }

    /// Spacing Guides for the resize `to` at the scale `n`: on each page axis (x, y) not already
    /// `lined_up`, the dragged edge goes where it leaves equal gaps. A proportional resize has one
    /// scale for both axes, so the first axis lined up or spaced sets it. Returns the scale, and
    /// the axes spaced.
    fn space_resize(&self, to: &Resize, mut n: [f64; 2], lined_up: [bool; 2], tol: f64) -> ([f64; 2], Vec<SpacedAxis>) {
        let mut spaced: Vec<SpacedAxis> = vec![];
        for (page_x, taken) in [(true, lined_up[0]), (false, lined_up[1])] {
            if taken || (to.proportional && (lined_up.contains(&true) || !spaced.is_empty())) {
                continue;
            }
            let Some((m, gaps)) = self.space_resized_axis(to, n, page_x, tol) else { continue };
            // The second spacing can change which boxes overlap the first axis's row.
            if let Some((first_x, first)) = spaced.first_mut() {
                let Some(held) = self.resize_gaps(to, m, *first_x, tol) else { continue };
                *first = held;
            }
            n = m;
            spaced.push((page_x, gaps));
        }
        (n, spaced)
    }

    /// The scale that carries the dragged edge of `to` from where the scale `n` puts it to equal
    /// gaps along the page's x axis (`page_x`) or y axis, and those gaps. Of the shifts within
    /// `tol`, the nearest that keeps the edge on its side of the other one and leaves the box with
    /// equal gaps wins; one may not, as when the other edge moves too.
    fn space_resized_axis(&self, to: &Resize, n: [f64; 2], page_x: bool, tol: f64) -> Option<([f64; 2], Vec<[f64; 3]>)> {
        let axis = to.axis(page_x)?;
        let (edge, still) = to.edge(n, axis, page_x);
        let scale = |shift: f64| {
            let f = (edge + shift - still) / (edge - still);
            let mut m = n;
            m[axis] *= f;
            if to.proportional {
                m[1 - axis] *= f;
            }
            (f.is_finite() && f > 0.0).then_some(m)
        };
        let holds = |shift: f64| scale(shift).is_some_and(|m| self.resize_gaps(to, m, page_x, tol).is_some());
        let (shift, _) = self.resize_shift(to.landed(n), page_x, edge < still, tol, &holds)?;
        let m = scale(shift)?;
        Some((m, self.resize_gaps(to, m, page_x, tol)?))
    }

    /// The equal gaps that the box of `to` already has at the scale `n`.
    fn resize_gaps(&self, to: &Resize, n: [f64; 2], page_x: bool, tol: f64) -> Option<Vec<[f64; 3]>> {
        let (edge, still) = to.edge(n, to.axis(page_x)?, page_x);
        self.resize_shift(to.landed(n), page_x, edge < still, tol, &|shift| shift.abs() <= 1e-6).map(|(_, gaps)| gaps)
    }

    /// How far to move only the minimum (`moves_min`) or the maximum edge of the resized box `r`
    /// along one page axis for equal gaps, and the gaps then. Of the shifts within `tol`, the
    /// nearest that keeps the edge on its side of the other one and that `accept` takes wins.
    fn resize_shift(&self, r: Rect, page_x: bool, moves_min: bool, tol: f64, accept: &dyn Fn(f64) -> bool) -> Option<(f64, Vec<[f64; 3]>)> {
        let (lo, hi) = span(&r, page_x);
        let fits = |shift: f64| (if moves_min { lo + shift < hi } else { hi + shift > lo }) && accept(shift);
        self.spacing_shift(r, page_x, tol, Some(moves_min), Some(&fits))
    }
}

/// The equal gaps of a page axis that a resize spaced (`true`: x).
type SpacedAxis = (bool, Vec<[f64; 3]>);

/// A resize of the box `bx` by `handle` about `origin`, whose `edges` line up in its place
/// ([`Targets::snap_scale_edges`]). A scale is one along the box's own x and y.
struct Resize<'a> {
    bx: &'a OrientedBox,
    edges: Option<(Rect, bool)>,
    origin: Point,
    handle: Handle,
    proportional: bool,
}

impl Resize<'_> {
    /// The scale `n` in the box's own frame.
    fn scale(&self, [x, y]: [f64; 2]) -> Affine {
        Affine::translate(self.origin.to_vec2()) * Affine::scale_non_uniform(x, y) * Affine::translate(-self.origin.to_vec2())
    }

    /// The box whose edges line up, on the page, at the scale `n`.
    fn landed(&self, n: [f64; 2]) -> Rect {
        scale_landed(self.bx, self.edges, self.scale(n))
    }

    /// The box's own axis (0: x, 1: y) that runs along the page's x axis (`page_x`) or y axis.
    /// None when the handle does not drag an edge along it, and for a box turned to neither, whose
    /// bounds on the page follow both of its axes.
    fn axis(&self, page_x: bool) -> Option<usize> {
        let [a, b, c, d, _, _] = self.bx.to_doc().as_coeffs();
        let along = if page_x { [a, c] } else { [b, d] };
        let axis = match along.map(|v| v.abs() > 1e-9) {
            [true, false] => 0,
            [false, true] => 1,
            _ => return None,
        };
        let (ax, ay) = self.handle.axes();
        [ax, ay][axis].then_some(axis)
    }

    /// Where the edge that the handle drags is along the page's x axis (`page_x`) or y axis at the
    /// scale `n`, and where a scale of 0 along the box's `axis` puts it: the edge is on one side of
    /// that place, and on the other once the drag has flipped the box.
    fn edge(&self, n: [f64; 2], axis: usize, page_x: bool) -> (f64, f64) {
        let (v, off) = scale_lands(self.bx.rect, self.edges, self.origin, self.handle);
        let along = |[x, y]: [f64; 2]| {
            let p = self.bx.to_doc() * (self.origin + Vec2::new(x * v.x, y * v.y) + off);
            if page_x { p.x } else { p.y }
        };
        let mut still = n;
        still[axis] = 0.0;
        (along(n), along(still))
    }
}

/// Where a point `h` of the box `r` scaled about `origin` goes when the box `edges` lines up in
/// its place ([`Targets::snap_scale_edges`]): to `origin + scale·v + off` for the `(v, off)` given.
fn scale_lands(r: Rect, edges: Option<(Rect, bool)>, origin: Point, h: Handle) -> (Vec2, Vec2) {
    match edges {
        Some((g, true)) => (h.pos(r) - origin, h.pos(g) - h.pos(r)),
        Some((g, false)) => (h.pos(g) - origin, Vec2::ZERO),
        None => (h.pos(r) - origin, Vec2::ZERO),
    }
}

/// The box whose edges line up ([`Targets::snap_scale_edges`]), on the page, after the scale `out`
/// of `bx`.
fn scale_landed(bx: &OrientedBox, edges: Option<(Rect, bool)>, out: Affine) -> Rect {
    let r = bx.rect;
    match edges {
        Some((g, true)) => {
            let n = out.transform_rect_bbox(r);
            bx.to_doc().transform_rect_bbox(Rect::new(n.x0 + g.x0 - r.x0, n.y0 + g.y0 - r.y0, n.x1 - (r.x1 - g.x1), n.y1 - (r.y1 - g.y1)))
        }
        Some((g, false)) => (bx.to_doc() * out).transform_rect_bbox(g),
        None => (bx.to_doc() * out).transform_rect_bbox(r),
    }
}

#[cfg(test)]
mod angled_crossing_tests {
    use super::*;
    use vectorcraft_doc::Guide;

    #[test]
    fn shallow_curved_crossing_stays_on_both_segments() {
        use craft_geom::kurbo::QuadBez;
        let arc = |y0, y1, y2| PathSeg::Quad(QuadBez::new((0.0, y0), (50.0, y1), (100.0, y2)));
        let a = arc(2.5, -2.5, 2.5);
        let b = arc(-7.5, -2.5, 12.5);
        let p = a.eval(0.52);
        let mut paths = Targets::default();
        paths.segments.push((Rect::new(0.0, -7.5, 100.0, 12.5), b));
        assert!(paths.crossing_on(a, p, 4.0, None).unwrap().distance(Point::new(50.0, 0.0)) < 1e-6);
        assert!(paths.crossing_on(a, p, 1.0, None).is_none());
        assert!(crossings(&a, &arc(3.5, -1.5, 3.5), p).is_empty(), "separated arcs");
        assert!(crossings(&a, &arc(2.7, 7.7, 22.7), a.eval(0.01)).is_empty(), "the extensions meet beyond the endpoints");
    }

    #[test]
    fn shallow_crossing_of_straight_cubics_respects_snap_distance() {
        let flat = Line::new((0.0, 0.0), (120.0, 0.0));
        let slope = Line::new((0.0, -12.0), (120.0, 12.0));
        let along = PathSeg::Cubic(PathSeg::Line(flat).to_cubic());
        let mut paths = Targets::default();
        paths.segments.push((slope.bounding_box(), PathSeg::Cubic(PathSeg::Line(slope).to_cubic())));
        let p = Point::new(62.0, 0.0);
        let hit = Point::new(60.0, 0.0);
        assert!(paths.crossing_on(along, p, 4.0, None).unwrap().distance(hit) < 1e-6);
        assert!(paths.crossing_on(along, p, 1.0, None).is_none());
        paths.segments.push((flat.bounding_box(), along));
        assert!(paths.crossing(p, 4.0).unwrap().distance(hit) < 1e-6);
    }

    #[test]
    fn a_width_handle_can_choose_the_next_crossing_beyond_its_center() {
        let mut targets = Targets::default();
        for y in [0.0, 6.0] {
            targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, y), (8.0, y)))));
        }
        let center = Point::ORIGIN;
        let normal = PathSeg::Line(Line::new(center, (0.0, 7.0)));
        let p = Point::new(0.0, 2.5);
        assert_eq!(targets.crossing_on(normal, p, 4.0, None), Some(center));
        let crossing = targets.crossing_on(normal, p, 4.0, Some(center)).unwrap();
        assert!(crossing.distance(Point::new(0.0, 6.0)) < 1e-6);
    }

    #[test]
    fn the_centre_screen_keeps_the_32_segment_window() {
        let along = PathSeg::Line(Line::new((0.0, 0.0), (0.0, 6.0)));
        let p = Point::new(0.0, 2.0);
        let build = |intervening: usize| {
            let mut targets = Targets::default();
            targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, 0.0), (8.0, 0.0)))));
            for i in 0..intervening {
                let y = 3.0 + 0.01 * i as f64;
                targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, y), (8.0, y)))));
            }
            targets
        };
        // 31 intervening lines fill the window with the centre segment; y=2 is the 33rd
        // proximity candidate and stays outside, so the nearest in-window crossing wins.
        let mut targets = build(31);
        targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, 2.0), (8.0, 2.0)))));
        assert_eq!(targets.crossing_on(along, p, 3.0, Some(Point::ORIGIN)), Some(Point::new(0.0, 3.0)));
        // With 30 intervening lines, y=2 is the 32nd candidate: the centre screen drops
        // only the centre segment and the later crossing is preserved.
        let mut targets = build(30);
        targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, 2.0), (8.0, 2.0)))));
        assert_eq!(targets.crossing_on(along, p, 3.0, Some(Point::ORIGIN)), Some(Point::new(0.0, 2.0)));
        // A shallow slanted crossing in range, as the 32nd candidate, is likewise retained.
        let mut targets = build(30);
        targets.segments.push(with_bounds(PathSeg::Line(Line::new((-8.0, 1.5), (8.0, 3.5)))));
        assert_eq!(targets.crossing_on(along, p, 3.0, Some(Point::ORIGIN)), Some(Point::new(0.0, 2.5)));
    }

    #[test]
    fn offscreen_paths_do_not_spend_the_width_target_budget() {
        use crate::testutil::{cx, paint};
        use craft_geom::PathData;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(500.0, 500.0);
        let layer = doc.layers[0].id;
        let mut add = |points: &[Point]| {
            let id = doc.alloc_id();
            let path = PathData::single(SubPath::polyline(points, false));
            doc.insert(Some(layer), usize::MAX, Node::path(id, path, Appearance::default_art())).unwrap();
            id
        };
        let owner = add(&[Point::new(100.0, 200.0), Point::new(200.0, 200.0)]);
        let guide = add(&[Point::new(140.0, 100.0), Point::new(140.0, 300.0)]);
        let offscreen: Vec<_> = (0..=BUDGET).map(|i| Point::new(1000.0 + (i % 2) as f64, 1000.0 + i as f64)).collect();
        add(&offscreen);
        doc.node_mut(guide).unwrap().locked = true;

        let (selection, defaults) = (Selection::default(), paint());
        let c = cx(&doc, &selection, &defaults);
        let screen = crate::ScreenFrame {
            origin: Point::new(140.0, 190.0),
            right: Vec2::new(1.0, 0.0),
            down: Vec2::new(0.0, 1.0),
            size: (20.0, 20.0),
            bars: (0.0, 0.0),
        };
        let visible = ToolContext { screen: Some(screen), ..c };
        let along = PathSeg::Line(Line::new((100.0, 200.0), (200.0, 200.0)));
        let p = Point::new(142.0, 200.0);
        assert!(Targets::for_width(&c, owner).crossing_on(along, p, 4.0, None).is_none(), "headless collection spends its normal cap");
        let targets = Targets::for_width(&visible, owner);
        assert_eq!(targets.segments.len(), 1);
        let crossing = targets.crossing_on(along, p, 4.0, None).unwrap();
        assert!(crossing.distance(Point::new(140.0, 200.0)) < 1e-6, "a locked segment crosses the window edge");
    }

    #[test]
    fn angled_rulers_snap_to_crossings_within_their_span() {
        let hit = Point::new(400.0, 200.0);
        let p = Point::new(401.0, 200.5);
        let mut g = Guide { angle: 45.0, ..Guide::new(false, 0.0) };
        g.pos = g.normal().dot(hit.to_vec2());
        let line = Line::new((300.0, 200.0), (500.0, 200.0));
        let mut paths = Targets::default();
        paths.segments.push((line.bounding_box(), PathSeg::Line(line)));
        for span in [None, Some((g.along(hit) - 10.0, g.along(hit) + 10.0))] {
            let mut rulers = Targets::default();
            rulers.ruler_lines.push((g.clone(), span));
            let (q, _) = paths.snap_onto_path(p, Rect::new(390.0, 190.0, 410.0, 210.0), 2.0, Some(&rulers)).unwrap();
            assert!(q.distance(hit) < 1e-8, "separate ruler targets: {q:?}");
            let (q, _) = paths.snap_held_onto_path(p, Rect::new(390.0, 190.0, 410.0, 210.0), 2.0, Some(&rulers)).unwrap();
            assert!(q.distance(hit) < 1e-8, "held point: {q:?}");
            paths.ruler_lines = rulers.ruler_lines;
            assert!(paths.snap_point(p, 2.0).0.distance(hit) < 1e-8);
            // Anchors keep priority over a crossing.
            paths.points.push((p, Kind::Anchor));
            assert_eq!(paths.snap_point(p, 2.0).0, p);
            paths.points.clear();
        }
        paths.ruler_lines = vec![(g.clone(), Some((g.along(hit) + 0.2, g.along(hit) + 10.0)))];
        assert!(paths.crossing(p, 2.0).is_none(), "the crossing is outside the clipped span");
        paths.ruler_lines = vec![(g.clone(), Some((1.0, 0.0)))];
        assert!(paths.crossing(p, 2.0).is_none(), "a guide missing its artboard has no crossing");
        paths.ruler_lines = vec![(g, None)];
        let away = Point::new(450.0, 201.0);
        assert_eq!(paths.snap_point(away, 2.0).0, Point::new(450.0, 200.0), "path projection away from the crossing");
        paths.segments.clear();
        paths.rulers.push(Ruler { vertical: true, pos: hit.x, span: None });
        assert!(paths.crossing(p, 2.0).unwrap().distance(hit) < 1e-8, "an angled and an axis-aligned ruler");
        paths.rulers.clear();
        let mut other = Guide { angle: -45.0, ..Guide::new(false, 0.0) };
        other.pos = other.normal().dot(hit.to_vec2());
        paths.ruler_lines.push((other, None));
        assert!(paths.crossing(p, 2.0).unwrap().distance(hit) < 1e-8, "two angled rulers");
        assert!(paths.crossing(away, 2.0).is_none(), "no nearby crossing");
        paths.forget_rulers();
        assert!(paths.crossing(p, 2.0).is_none(), "hidden rulers stop contributing");
    }
}
