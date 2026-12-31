//! Snap Moved Objects by Nearest Point (Preferences › Smart Guides): a selection dragged from inside
//! its art lands its nearest anchor or edge on the other art's paths, wherever it was grabbed
//! ([`Targets::snap_moved_art`]). With Snap Moved Objects Tangent to Paths its outline also lands
//! tangent to them, however it was grabbed ([`Targets::touch_moved`]).

use vectorcraft_doc::SymbolBoxes;
use vectorcraft_doc::hit::AncestorClips;

use super::targets::{BUDGET, Kind, Visited, box_corners, segment_target, straight, with_bounds, with_drawn_children, within};
use super::touch::Outline;
use super::{Arc, HashSet, Line, Node, NodeId, NodeKind, Overlay, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Targets, ToolContext, Vec2};
use crate::drawn::shown_selection;

/// How much work one pass over pairs of moved art and targets does at most, in comparisons of a point
/// with a point or with a segment's bounds. A pointer move makes at most eleven passes: points with
/// points, outlines with outlines and what follows the ends of their arcs, points with segments and
/// segments with points, for landing anywhere ([`Targets::snap_moved_art`]) and then along the axis that
/// lining up leaves free ([`Targets::snap_moved_art_along`]), where outlines that meet along the axis
/// take one more. One in line on both axes makes the two passes of outlines where it lined up
/// ([`Targets::moved_art_touching`]) instead of those along an axis.
pub(super) const WORK: usize = 200_000;

/// What measuring from a point to a segment costs of [`WORK`].
const MEASURE: usize = 100;

/// How many anchors, and as many segments, of each moved path are looked at. Those a clipping mask hides
/// take no room among the [`BUDGET`] gathered, but each is measured against it.
const LOOKED_AT: usize = 3 * BUDGET;

/// How much nearer (document units) than lining up the art must be to land: closer than that, they are
/// as near.
const TIE: f64 = 1e-6;

/// The anchors and path segments of the art a move carries, where they stood when it began,
/// gathered once for the whole move.
#[derive(Default)]
pub(crate) struct MovedArt {
    /// The anchors of its paths and the corners of its images, placed files, type and symbol
    /// instances, ascending by x.
    points: Vec<(Point, Kind)>,
    /// The segments of its paths, with their control bounds.
    segments: Vec<(Rect, PathSeg)>,
    /// The parts of those segments, for landing tangent; empty when the art does not.
    outline: Outline,
    /// The box round the points and segments; None without any.
    bounds: Option<Rect>,
    /// This art without its guide objects, for when the guides are hidden during the move; None when
    /// it holds none.
    without_guides: Option<Box<MovedArt>>,
    /// This art without the guide objects selected themselves, for when the guides are locked during
    /// the move: Lock Guides deselects those, so they stay behind, while one inside a selected group
    /// still moves with it. None when it holds none.
    without_locked: Option<Box<MovedArt>>,
}

impl MovedArt {
    /// The visible art of the selection of `cx` as the canvas shows it, at most [`BUDGET`] points and
    /// as many segments, with its outline for landing `tangent`. The contents of an envelope are left
    /// out, as the canvas shows them bent, and so is what a clipping mask that moves with the art hides.
    /// Art that moves under a mask that stays behind counts whole: what shows of it changes on the way.
    pub(crate) fn of(cx: &ToolContext, tangent: bool) -> Self {
        let doc = shown_selection(cx.doc, cx.selection);
        let selected: HashSet<NodeId> = cx.selection.objects.iter().copied().collect();
        let symbols = doc.symbol_boxes();
        let (view, unmasked) = (cx.hit_options(), AncestorClips::default());
        let gather = |selected: &HashSet<NodeId>, guides: bool| {
            let (mut art, mut held) = (Self::default(), HashSet::new());
            let shown = |n: &Node| n.visible && !n.hidden_by_view(cx.hide_templates, !guides);
            each_selected(&doc.layers, None, selected, &shown, &mut |visited| {
                held.extend(visited.node.is_guide().then_some(visited.node.id));
                if !visited.node.is_container() {
                    art.push(visited.node, &symbols, visited.masks(&doc, view).as_deref().unwrap_or(&unmasked));
                }
            });
            if tangent {
                art.outline = Outline::of(&art.segments);
            }
            (art.index(), held)
        };
        let (mut art, guides) = gather(&selected, true);
        let unlocked: HashSet<NodeId> = selected.difference(&guides).copied().collect();
        art.without_guides = (!guides.is_empty()).then(|| Box::new(gather(&selected, false).0));
        art.without_locked = (unlocked.len() < selected.len()).then(|| Box::new(gather(&unlocked, true).0));
        art
    }

    /// This art as `cx` moves and shows it: without its guide objects while the guides are hidden, and
    /// without the ones selected themselves while the guides are locked. Each preview of the move starts
    /// from the selection the drag began with, so once the guides are unlocked those move again.
    pub(crate) fn shown(&self, cx: &ToolContext) -> &Self {
        let left_out = match (cx.guides_visible, cx.guides_pickable) {
            (false, _) => &self.without_guides,
            (true, false) => &self.without_locked,
            (true, true) => &None,
        };
        left_out.as_deref().unwrap_or(self)
    }

    /// Sort the points for searching, and measure the box round everything.
    fn index(mut self) -> Self {
        self.points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let points = self.points.iter().map(|(p, _)| Rect::from_points(*p, *p));
        self.bounds = points.chain(self.segments.iter().map(|(b, _)| *b)).reduce(|a, b| a.union(b));
        self
    }

    /// Add the points and segments of `n`, which is no container, that `masks` show, as far as there is
    /// room for them among the first [`LOOKED_AT`].
    fn push(&mut self, n: &Node, symbols: &SymbolBoxes, masks: &AncestorClips) {
        let room = BUDGET.saturating_sub(self.points.len());
        let shows = |(p, _): &(Point, Kind)| p.is_finite() && masks.contains_inclusive(*p);
        if let NodeKind::Path { path, .. } = &n.kind {
            self.points.extend(path.anchors().map(|(_, _, a)| (a.p, Kind::Anchor)).take(LOOKED_AT).filter(shows).take(room));
            let segments = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(move |seg| segment_target(sp, seg).1));
            // A mask can cut a segment into many pieces, so those count.
            let room = BUDGET.saturating_sub(self.segments.len());
            let pieces = segments.take(LOOKED_AT).flat_map(|seg| masks.clip_segment(seg)).map(with_bounds);
            self.segments.extend(pieces.filter(|(b, _)| b.is_finite()).take(room));
        } else if let Some(corners) = box_corners(n, symbols) {
            self.points.extend(corners.map(|c| (c, Kind::Corner)).into_iter().filter(shows).take(room));
        }
    }
}

/// Gathers anchors from the first `most` anchors of selected paths and reports whether there are
/// more. Each anchor carries the id of its path or the compound path that holds it.
/// As in [`MovedArt::of`], this skips envelope contents and anchors hidden by a clipping mask
/// inside the selection. When a path is selected on its own inside an unselected clipping group,
/// its clipped-out anchors are included because the canvas marks all its points.
pub(crate) fn selected_anchors(cx: &ToolContext, most: usize) -> (Vec<(NodeId, Point)>, bool) {
    let doc = shown_selection(cx.doc, cx.selection);
    let selected: HashSet<NodeId> = cx.selection.objects.iter().copied().collect();
    let view = cx.hit_options();
    let shown = |n: &Node| n.visible && !n.hidden_by_view(cx.hide_templates, !cx.guides_visible);
    let mut anchors: Vec<(NodeId, Point)> = Vec::new();
    let mut left = most;
    let mut more = false;
    each_selected(&doc.layers, None, &selected, &shown, &mut |visited| {
        let NodeKind::Path { path, .. } = &visited.node.kind else { return };
        let count = path.anchor_count();
        more |= count > left;
        if left == 0 {
            return;
        }
        let masks = visited.masks(&doc, view);
        let shows = |p: &Point| p.is_finite() && masks.as_deref().is_none_or(|m| m.contains_inclusive(*p));
        let id = crate::xform::paint_owner(&doc, visited.node.id);
        // Anchors that a mask hides count too: each is tested against it.
        anchors.extend(path.anchors().take(left).map(|(_, _, a)| a.p).filter(shows).map(|p| (id, p)));
        left = left.saturating_sub(count);
    });
    (anchors, more)
}

/// Pass each node of `nodes`, the children of `holder` (`None` for the layers), that is `selected`, and
/// everything inside it, to `f` once: only what is `shown`, and not the contents of envelopes. Only the
/// masks that are selected or inside selected art count for the nodes.
fn each_selected<S: Fn(&Node) -> bool, F: FnMut(&Visited)>(
    nodes: &[Arc<Node>],
    holder: Option<&Visited>,
    selected: &HashSet<NodeId>,
    shown: &S,
    f: &mut F,
) {
    for n in nodes.iter().filter(|n| shown(n)) {
        if selected.contains(&n.id) {
            each_shown(n, holder, shown, f);
        } else if let Some(children) = n.children() {
            let mask_moves = n.clipping_path().is_some_and(|mask| selected.contains(&mask.id));
            each_selected(children, Some(&Visited::new(n, holder, mask_moves)), selected, shown, f);
        }
    }
}

/// Pass `n` and everything inside it that is `shown` to `f`, but the contents of envelopes.
fn each_shown<S: Fn(&Node) -> bool, F: FnMut(&Visited)>(n: &Node, holder: Option<&Visited>, shown: &S, f: &mut F) {
    if !shown(n) {
        return;
    }
    let visited = Visited::new(n, holder, true);
    f(&visited);
    if !matches!(n.kind, NodeKind::Envelope { .. }) {
        with_drawn_children(n, |children| children.iter().for_each(|c| each_shown(c, Some(&visited), shown, f)));
    }
}

/// How moved art lands on other art.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Landing {
    /// Snap Moved Objects by Nearest Point: one of its anchors or edges meets a path or an anchor.
    pub(crate) nearest: bool,
    /// Snap Moved Objects Tangent to Paths: its outline becomes tangent to a path
    /// ([`Targets::touch_moved`]).
    pub(crate) tangent: bool,
}

/// The search of one pointer move for where the moved art lands.
pub(crate) struct Search {
    /// The Snapping Tolerance, in document units.
    tol: f64,
    landing: Landing,
    /// What is left of the work of the pass being made.
    left: usize,
    /// The work of all passes so far.
    used: usize,
}

impl Search {
    /// A search within `tol` for the ways to land `landing` asks for.
    pub(crate) fn new(tol: f64, landing: Landing) -> Self {
        Self { tol, landing, left: 0, used: 0 }
    }

    /// The Snapping Tolerance, in document units.
    pub(super) fn tolerance(&self) -> f64 {
        self.tol
    }

    /// The work of all passes so far.
    #[cfg(test)]
    pub(super) fn used(&self) -> usize {
        self.used
    }

    /// How far the art may go to land: up to the tolerance, and when the selection lines up by moving
    /// `lined_up`, only nearer than that. Negative when it lines up where it is.
    pub(crate) fn reach(&self, lined_up: Option<f64>) -> f64 {
        lined_up.map_or(self.tol, |way| (way - TIE).min(self.tol))
    }

    /// Begin a pass, with `work` to do at most.
    pub(super) fn pass(&mut self, work: usize) -> &mut Self {
        self.left = work;
        self
    }

    /// Use `cost` of what is left of the pass: false when that is not enough, which ends the pass.
    pub(super) fn spend(&mut self, cost: usize) -> bool {
        let Some(left) = self.left.checked_sub(cost) else {
            self.left = 0;
            return false;
        };
        self.left = left;
        self.used += cost;
        true
    }
}

/// Does moved art land on a target of `kind`? A center or a glyph's guide is no part of a path.
fn lands_on(kind: Kind) -> bool {
    matches!(kind, Kind::Anchor | Kind::Corner)
}

/// How far `p` is from the rectangle `b`: 0 inside it.
fn outside(b: Rect, p: Point) -> f64 {
    Vec2::new((b.x0 - p.x).max(p.x - b.x1).max(0.0), (b.y0 - p.y).max(p.y - b.y1).max(0.0)).hypot()
}

/// The targets in reach of the box of the moved art.
struct Nearby {
    /// The anchors and corners, ascending by x.
    points: Vec<(Point, Kind)>,
    segments: Vec<(Rect, PathSeg)>,
}

impl Nearby {
    /// The points and segments of `t` within `reach` of `b` on each axis. None without any.
    fn of(t: &Targets, b: Rect, reach: f64) -> Option<Self> {
        let b = b.inflate(reach, reach);
        let points = within(&t.points, |p| p.0.x, b.center().x, b.width() / 2.0);
        let mut points: Vec<_> = points.iter().filter(|(p, kind)| lands_on(*kind) && (b.y0..=b.y1).contains(&p.y)).copied().collect();
        let corners = t.upright_corners.iter().filter(|p| (b.x0..=b.x1).contains(&p.x) && (b.y0..=b.y1).contains(&p.y));
        points.extend(corners.map(|p| (*p, Kind::Corner)));
        points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        let meets = |s: &Rect| s.x0 <= b.x1 && b.x0 <= s.x1 && s.y0 <= b.y1 && b.y0 <= s.y1;
        let segments: Vec<_> = t.segments.iter().filter(|(s, _)| meets(s)).copied().collect();
        (!points.is_empty() || !segments.is_empty()).then_some(Self { points, segments })
    }
}

/// The shortest way from one of `moved`, carried by `d`, to one of `targets` (ascending by x) that is
/// at most `reach` long and that `accept` allows, with the target.
fn between_points(
    moved: &[(Point, Kind)],
    targets: &[(Point, Kind)],
    d: Vec2,
    reach: f64,
    search: &mut Search,
    accept: impl Fn(Vec2) -> bool,
) -> Option<(Vec2, Point, Kind)> {
    let mut best: Option<(Vec2, Point, Kind)> = None;
    if targets.is_empty() {
        return best;
    }
    for p in moved.iter().map(|(p, _)| *p + d) {
        if !search.spend(1) {
            return best;
        }
        for &(q, kind) in within(targets, |t| t.0.x, p.x, reach) {
            if !search.spend(1) {
                return best;
            }
            let way = q - p;
            if way.hypot() <= reach && best.is_none_or(|b| way.hypot() < b.0.hypot()) && accept(way) {
                best = Some((way, q, kind));
            }
        }
    }
    best
}

/// A point near a segment.
#[derive(Clone, Copy)]
struct Contact {
    /// How far the point is from where it meets the segment.
    distance: f64,
    /// The point, where it was gathered.
    point: Point,
    /// Whether the point is an anchor or a corner.
    kind: Kind,
    /// Where the point meets the segment, on the segment where it was gathered.
    on: Point,
    /// The segment, where it was gathered.
    segment: PathSeg,
}

/// The one of `points` (ascending by x) nearest one of `segments` carried by `by`, at most `reach`
/// from it, as `meet` measures from a segment to a point: how far, and where on the segment. `meet`
/// works where the segments stand, and never gives less than the straight distance.
fn contact(
    points: &[(Point, Kind)],
    segments: &[(Rect, PathSeg)],
    by: Vec2,
    reach: f64,
    search: &mut Search,
    meet: impl Fn(&PathSeg, Point) -> Option<(f64, Point)>,
) -> Option<Contact> {
    let mut best: Option<Contact> = None;
    if points.is_empty() {
        return best;
    }
    for (bounds, segment) in segments {
        if !search.spend(1) {
            return best;
        }
        let b = *bounds + by;
        for &(point, kind) in within(points, |p| p.0.x, b.center().x, b.width() / 2.0 + reach) {
            if !search.spend(1) {
                return best;
            }
            // The segment is no nearer than its bounds.
            if outside(b, point) > best.map_or(reach, |c| c.distance) {
                continue;
            }
            if !search.spend(MEASURE) {
                return best;
            }
            if let Some((distance, on)) = meet(segment, point - by).filter(|(distance, _)| *distance <= reach)
                && best.is_none_or(|c| distance < c.distance)
            {
                best = Some(Contact { distance, point, kind, on: on + by, segment: *segment });
            }
        }
    }
    best
}

/// The nearest of a moved point to a target segment (`onto`) and a target point to a moved segment
/// (`under`): the first when they are as near ([`TIE`]), as where two straight edges run side by side.
fn nearer(onto: Option<Contact>, under: Option<Contact>) -> (Option<Contact>, Option<Contact>) {
    match (onto, under) {
        (Some(o), Some(u)) if u.distance < o.distance - TIE => (None, Some(u)),
        (Some(o), _) => (Some(o), None),
        (None, u) => (None, u),
    }
}

/// The new position of moved art and the guide artwork for that contact.
pub(crate) struct LandedArt {
    pub(crate) shift: Vec2,
    pub(crate) guides: Vec<Overlay>,
    anchor: AnchorContact,
}

enum AnchorContact {
    TargetPoint,
    Path(Point),
    None,
}

impl LandedArt {
    /// An exact anchor contact holds the move even when its guide label is hidden.
    pub(crate) fn holds_anchor(&self, targets: &Targets, tol: f64, rulers: Option<&Targets>) -> bool {
        match self.anchor {
            AnchorContact::TargetPoint => true,
            AnchorContact::Path(q) => targets.has_point_near(q, 1e-6) || targets.is_crossing_or_midpoint(q, tol, rulers),
            AnchorContact::None => false,
        }
    }
}

impl Targets {
    /// The shift that lands the nearest anchor or edge of `art`, carried by `d`, on these targets or
    /// makes its outline tangent to them, as the search's [`Landing`] asks, and its guides. `r` is the
    /// bounds of the selection carried by `d`. In this order, within `reach` ([`Search::reach`]):
    /// - an anchor or corner of the art goes onto an anchor or corner;
    /// - the outline of the art becomes tangent to a path, or to two at once
    ///   ([`Self::touch_moved`]);
    /// - an anchor or corner of the art goes onto a path, as a selection held there does
    ///   ([`Self::snap_held_onto_path`]), or an edge of the art goes onto an anchor or corner, whichever
    ///   is nearer. Along a straight edge the bounds then still line up ([`Self::slide_into_line`]).
    ///
    /// `reach` limits how far the art is from what it meets, not the slide along it, or the way to a
    /// crossing or midpoint on it, that follows within the tolerance.
    ///
    /// None when nothing is in reach.
    pub(crate) fn snap_moved_art(
        &self,
        art: &MovedArt,
        d: Vec2,
        r: Rect,
        reach: f64,
        rulers: Option<&Targets>,
        search: &mut Search,
    ) -> Option<LandedArt> {
        if reach < 0.0 {
            return None;
        }
        let near = Nearby::of(self, art.bounds? + d, reach)?;
        if let Some((shift, guides)) = self.anchor_landing(art, &near, d, r, reach, search) {
            return Some(LandedArt { shift, guides, anchor: AnchorContact::TargetPoint });
        }
        if search.landing.tangent
            && let Some((shift, guides)) = self.touch_moved(&art.outline, &near.segments, d, None, reach, search)
        {
            return Some(LandedArt { shift, guides, anchor: AnchorContact::None });
        }
        if !search.landing.nearest {
            return None;
        }
        let meet = |s: &PathSeg, p: Point| {
            let near = s.nearest(p, 1e-6);
            Some((near.distance_sq.sqrt(), s.eval(near.t)))
        };
        let onto = contact(&art.points, &near.segments, -d, reach, search.pass(WORK), meet);
        let under = contact(&near.points, &art.segments, d, reach, search.pass(WORK), meet);
        let (onto, under) = nearer(onto, under);
        let tol = search.tol;
        if let Some(c) = onto {
            let p = c.point + d;
            return self.snap_held_onto_path(p, r, tol, rulers).map(|(q, guides)| LandedArt { shift: q - p, guides, anchor: AnchorContact::Path(q) });
        }
        let c = under?;
        let mut way = c.point - c.on;
        let mut ov = vec![];
        // The target stays on the edge while the selection slides along it.
        if let Some(l) = straight(c.segment) {
            let (along, len) = (l.p1 - l.p0, (l.p1 - l.p0).hypot());
            if len.is_finite() && len > 1e-9 {
                let u = along / len;
                let at = (c.on - d - l.p0).dot(u);
                let within = ((at - len).max(-2.0 * tol), at.min(2.0 * tol));
                if let Some((s, lines)) = self.slide_into_line(c.point, r + way, u, tol, within, rulers) {
                    way += s;
                    ov = lines;
                }
            }
        }
        ov.extend(self.label(c.point, c.kind.label()));
        Some(LandedArt { shift: way, guides: ov, anchor: AnchorContact::None })
    }

    /// The shift of at most `reach` that lands the nearest anchor or corner of `art`, carried by `d`, on an
    /// anchor or corner of `near`, and its guides, `r` being the bounds of the selection carried by `d`.
    /// None when the search's [`Landing`] does not ask for the nearest point.
    fn anchor_landing(&self, art: &MovedArt, near: &Nearby, d: Vec2, r: Rect, reach: f64, search: &mut Search) -> Option<(Vec2, Vec<Overlay>)> {
        if !search.landing.nearest {
            return None;
        }
        let (way, q, kind) = between_points(&art.points, &near.points, d, reach, search.pass(WORK), |_| true)?;
        Some((way, self.landed_on(q, kind.label(), q, Some(r + way))))
    }

    /// [`Self::snap_moved_art`] for landing an anchor or corner of the art on an anchor or corner alone.
    pub(crate) fn snap_moved_anchor(&self, art: &MovedArt, d: Vec2, r: Rect, reach: f64, search: &mut Search) -> Option<(Vec2, Vec<Overlay>)> {
        if reach < 0.0 {
            return None;
        }
        let near = Nearby::of(self, art.bounds? + d, reach)?;
        self.anchor_landing(art, &near, d, r, reach, search)
    }

    /// The guides where the outline of `art`, carried by `d`, is tangent to these targets already
    /// ([`Self::touch_moved`]). None when it is not.
    pub(crate) fn moved_art_touching(&self, art: &MovedArt, d: Vec2, search: &mut Search) -> Option<Vec<Overlay>> {
        let near = Nearby::of(self, art.bounds? + d, TIE)?;
        self.touch_moved(&art.outline, &near.segments, d, None, TIE, search).map(|(_, guides)| guides)
    }

    /// [`Self::snap_moved_art`] for a move kept to a line along the unit direction `u`, such as one Shift
    /// keeps to its own: the art slides at most `reach` along it until one of its anchors or corners
    /// meets an anchor or corner, else until its outline is tangent to a path, else until an anchor or
    /// corner meets a path or an edge meets an anchor or corner, whichever is nearer. `r` is the bounds
    /// of the selection carried by `d`. Returns the slide and the guides where they meet.
    pub(crate) fn snap_moved_art_along(
        &self,
        art: &MovedArt,
        d: Vec2,
        r: Option<Rect>,
        u: Vec2,
        reach: f64,
        search: &mut Search,
    ) -> Option<LandedArt> {
        if reach < 0.0 {
            return None;
        }
        let near = Nearby::of(self, art.bounds? + d, reach)?;
        let on_line = |way: Vec2| way.cross(u).abs() <= TIE;
        if search.landing.nearest
            && let Some((way, q, kind)) = between_points(&art.points, &near.points, d, reach, search.pass(WORK), on_line)
        {
            let slide = u * way.dot(u);
            let guides = self.landed_on(q, kind.label(), q, r.map(|r| r + slide));
            return Some(LandedArt { shift: slide, guides, anchor: AnchorContact::TargetPoint });
        }
        if search.landing.tangent
            && let Some((shift, guides)) = self.touch_moved(&art.outline, &near.segments, d, Some(u), reach, search)
        {
            return Some(LandedArt { shift, guides, anchor: AnchorContact::None });
        }
        if !search.landing.nearest {
            return None;
        }
        let meet = |s: &PathSeg, p: Point| {
            let line = Line::new(p - u * reach, p + u * reach);
            let hits = s.intersect_line(line);
            hits.iter().map(|x| line.eval(x.line_t)).map(|q| (q.distance(p), q)).min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let onto = contact(&art.points, &near.segments, -d, reach, search.pass(WORK), meet);
        let under = contact(&near.points, &art.segments, d, reach, search.pass(WORK), meet);
        let (way, at, text, anchor) = match nearer(onto, under) {
            (Some(c), _) => (c.on - c.point, c.on + d, Kind::Edge.label(), AnchorContact::Path(c.on + d)),
            (None, Some(c)) => (c.point - c.on, c.point, c.kind.label(), AnchorContact::None),
            (None, None) => return None,
        };
        let guides = self.label(at, text).into_iter().collect();
        Some(LandedArt { shift: u * way.dot(u), guides, anchor })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most passes one pointer move makes ([`WORK`]).
    const PASSES: usize = 11;

    const BOTH: Landing = Landing { nearest: true, tangent: true };

    fn anchors(points: impl IntoIterator<Item = Point>) -> Vec<(Point, Kind)> {
        points.into_iter().map(|p| (p, Kind::Anchor)).collect()
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> (Rect, PathSeg) {
        let l = Line::new(a, b);
        (Rect::from_points(l.p0, l.p1), PathSeg::Line(l))
    }

    /// The moved art is the anchors and edges of the visible paths in the selection, compound paths
    /// and groups included, and the corners of an image. A hidden path in it, a guide object while the
    /// guides are hidden, the bent contents of an envelope and art that is not selected are left out.
    #[test]
    fn moved_art_is_what_the_selection_shows() {
        use crate::testutil::{cx, paint};
        use vectorcraft_doc::live::EnvelopeKind;
        use vectorcraft_doc::{Appearance, Document, ImageObject, Selection};

        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let square = |d: &mut Document, x: f64| {
            let path = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(d.alloc_id(), path, Appearance::default_art())
        };
        let ring = {
            let mut path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            path.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(3.0, 3.0, 7.0, 7.0)).subpaths);
            Node::path(d.alloc_id(), path, Appearance::default_art())
        };
        let mut hidden = square(&mut d, 100.0);
        hidden.visible = false;
        let bent = Node::new(
            d.alloc_id(),
            NodeKind::Envelope {
                content: vec![Arc::new(square(&mut d, 200.0))],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.5, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::default(),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            },
        );
        let xf = craft_geom::Affine::translate((300.0, 0.0));
        let image = ImageObject { key: "k".into(), width: 20, height: 10, xf, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        let mut guide = square(&mut d, 150.0);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let group = Node::group(d.alloc_id(), [ring, hidden, bent, image, guide].map(Arc::new).to_vec());
        let id = group.id;
        d.insert(Some(l), 0, group).unwrap();
        let other = square(&mut d, 400.0);
        d.insert(Some(l), 1, other).unwrap();

        let (mut s, p) = (Selection::default(), paint());
        s.add(id);
        let size = |art: &MovedArt| (art.points.len(), art.segments.len());
        let (on, off) = (cx(&d, &s, &p), ToolContext { guides_pickable: false, guides_visible: false, ..cx(&d, &s, &p) });
        let shown = MovedArt::of(&on, false);
        assert_eq!(size(shown.shown(&on)), (16, 12), "the guide object too");
        assert_eq!(size(shown.shown(&off)), (12, 8), "the guides are hidden during the move");
        let outlined = MovedArt::of(&on, true);
        assert_eq!([&on, &off].map(|c| outlined.shown(c).outline.len()), [12, 8], "the outline for landing tangent follows");
        assert_eq!(shown.outline.len(), 0);
        let art = MovedArt::of(&off, false);
        assert_eq!(size(art.shown(&on)), (16, 12), "the guides are shown during the move");
        let art = art.shown(&off);
        let mut points: Vec<_> = art.points.iter().map(|(p, k)| (p.x, p.y, k.label())).collect();
        points.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (a, c) = ("anchor", "corner");
        let ring = [(0.0, 0.0, a), (0.0, 10.0, a), (3.0, 3.0, a), (3.0, 7.0, a), (7.0, 3.0, a), (7.0, 7.0, a), (10.0, 0.0, a), (10.0, 10.0, a)];
        let image = [(300.0, 0.0, c), (300.0, 10.0, c), (320.0, 0.0, c), (320.0, 10.0, c)];
        assert_eq!(points, [&ring[..], &image[..]].concat());
        assert_eq!(art.segments.len(), 8, "the edges of the compound path alone");
        assert_eq!(art.bounds, Some(Rect::new(0.0, 0.0, 320.0, 10.0)));
    }

    /// The pieces that a mask cuts the segments of a moved clip group into count for the most gathered.
    #[test]
    fn the_pieces_a_mask_cuts_of_moved_art_stay_within_the_budget() {
        use crate::testutil::{cx, paint};
        use vectorcraft_doc::Selection;

        let (d, [group, _]) = super::super::tests::cut_by_strips();
        let (mut s, p) = (Selection::default(), paint());
        s.add(group);
        assert_eq!(MovedArt::of(&cx(&d, &s, &p), false).segments.len(), BUDGET);
    }

    /// What a clipping mask hides of a moved path takes no room from what shows of it after that, within
    /// the first anchors and segments looked at. A path in front is gathered either way.
    #[test]
    fn what_a_mask_hides_of_moved_art_takes_no_room() {
        use crate::testutil::{cx, paint};
        use vectorcraft_doc::Selection;

        let mask = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
        // The mask's 4 anchors and sides, the line that shows after the hidden art, and the line in front.
        for (name, hidden, gathered) in [("within", BUDGET + 10, (8, 6)), ("past", LOOKED_AT + 10, (6, 5))] {
            let zigzag: Vec<Point> = (0..=hidden).map(|i| Point::new(60.0 + (i % 2) as f64 * 10.0, 10.0 + i as f64 * 1e-4)).collect();
            let mut art = craft_geom::PathData::single(craft_geom::SubPath::polyline(&zigzag, false));
            let line = craft_geom::shapes::line(Point::new(10.0, 10.0), Point::new(40.0, 40.0));
            art.subpaths.extend(line.subpaths.clone());
            let (mut d, id) = super::super::tests::masked_by(mask.clone(), Node::path(NodeId(0), art, Default::default()).kind);
            let front = Node::path(d.alloc_id(), line, Default::default());
            let (mut s, p) = (Selection::default(), paint());
            s.add(d.ancestry(id).unwrap()[1]);
            s.add(front.id);
            d.insert(Some(d.layers[0].id), 1, front).unwrap();
            let found = MovedArt::of(&cx(&d, &s, &p), false);
            assert_eq!((found.points.len(), found.segments.len()), gathered, "{name}");
        }
    }

    /// What a clipping mask hides of a moved clip group is no part of the moved art, and its edges are cut
    /// where the mask cuts them. Outline view shows all of it. Art moved out from under a mask that stays
    /// behind counts whole; with the mask selected too, it does not. The mask can be below or above the art.
    #[test]
    fn a_mask_that_moves_along_hides_moved_art() {
        use crate::testutil::{cx, paint};
        use vectorcraft_doc::{Appearance, Document, Selection};

        for on_top in [false, true] {
            let mut d = Document::new(500.0, 500.0);
            let l = d.layers[0].id;
            let square = |d: &mut Document, r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::default_art());
            let mut mask = square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0));
            mask.set_clipping_path(true);
            let masked = square(&mut d, Rect::new(20.0, 20.0, 80.0, 80.0));
            let (mask_id, masked_id) = (mask.id, masked.id);
            let mut children = vec![Arc::new(mask), Arc::new(masked)];
            if on_top {
                children.reverse();
            }
            let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            let id = group.id;
            d.insert(Some(l), 0, group).unwrap();
            let p = paint();
            let (whole, shown) = (Rect::new(0.0, 0.0, 80.0, 80.0), Rect::new(0.0, 0.0, 50.0, 50.0));
            let hidden = Rect::new(20.0, 20.0, 80.0, 80.0);
            for (name, ids, outline, anchors, segments, bounds) in [
                ("the clip group", vec![id], false, 5, 6, shown),
                ("the clip group in Outline view", vec![id], true, 8, 8, whole),
                ("the art alone", vec![masked_id], false, 4, 4, hidden),
                ("the art and its mask", vec![mask_id, masked_id], false, 5, 6, shown),
            ] {
                let name = format!("{name}, the mask on top: {on_top}");
                let mut s = Selection::default();
                ids.into_iter().for_each(|id| s.add(id));
                let art = MovedArt::of(&ToolContext { outline, ..cx(&d, &s, &p) }, false);
                assert_eq!((art.points.len(), art.segments.len()), (anchors, segments), "{name}");
                let b = art.bounds.unwrap();
                assert!((b.origin() - bounds.origin()).hypot() < 1e-6 && (b.size() - bounds.size()).to_vec2().hypot() < 1e-6, "{name}: {b:?}");
            }
        }
    }

    /// Group members name their paths, and anchors of a compound path name the compound path.
    /// A selected group's mask hides its clipped-out anchors. The limit can also leave anchors out.
    #[test]
    fn the_selected_anchors_name_their_objects() {
        use crate::testutil::{cx, paint};
        use vectorcraft_doc::{Appearance, Document, Selection};

        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let square = |d: &mut Document, r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::default_art());
        let mask = square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0));
        let masked = square(&mut d, Rect::new(20.0, 20.0, 80.0, 80.0));
        let part = square(&mut d, Rect::new(100.0, 100.0, 110.0, 110.0));
        let mut hidden = square(&mut d, Rect::new(200.0, 200.0, 210.0, 210.0));
        hidden.visible = false;
        let (mask_id, masked_id, compound) = (mask.id, masked.id, d.alloc_id());
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(masked)], clip: true });
        let whole = Node::new(compound, NodeKind::Compound { children: vec![Arc::new(part)], rule: Default::default() });
        let group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(whole), Arc::new(hidden)]);
        let id = group.id;
        d.insert(Some(l), 0, group).unwrap();
        let beside = square(&mut d, Rect::new(300.0, 300.0, 310.0, 310.0));
        d.insert(Some(l), 1, beside).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.add(id);
        let group_cx = cx(&d, &s, &p);
        let (all, more) = selected_anchors(&group_cx, 100);
        let of = |id: NodeId| all.iter().filter(|(owner, _)| *owner == id).map(|(_, p)| *p).collect::<Vec<_>>();
        assert_eq!((of(mask_id).len(), of(compound).len(), all.len(), more), (4, 4, 9, false));
        assert_eq!(of(masked_id), [Point::new(20.0, 20.0)], "the mask hides its other corners");
        // The three anchors that the mask hides count toward the limit.
        assert_eq!(selected_anchors(&group_cx, 12), (all.clone(), false), "as many as there are");
        let (some, more) = selected_anchors(&group_cx, 11);
        assert_eq!((some.as_slice(), more), (&all[..8], true));

        s.clear();
        s.add(masked_id);
        assert!(selected_anchors(&cx(&d, &s, &p), 100).0.contains(&(masked_id, Point::new(80.0, 80.0))));
    }

    /// Of a corner near a path and an edge near an anchor, the nearer lands; as near, the corner does.
    #[test]
    fn the_nearer_of_an_anchor_and_an_edge_lands() {
        let at = |distance: f64| {
            let (_, segment) = line((0.0, 0.0), (1.0, 0.0));
            Some(Contact { distance, point: Point::ZERO, kind: Kind::Anchor, on: Point::ZERO, segment })
        };
        let picked = |onto, under| {
            let (o, u) = nearer(onto, under);
            (o.map(|c| c.distance), u.map(|c| c.distance))
        };
        assert_eq!(picked(at(2.0), at(1.0)), (None, Some(1.0)));
        assert_eq!(picked(at(1.0), at(2.0)), (Some(1.0), None));
        assert_eq!(picked(at(1.0 + TIE / 2.0), at(1.0)), (Some(1.0 + TIE / 2.0), None));
        assert_eq!(picked(None, at(1.0)), (None, Some(1.0)));
        assert_eq!(picked(None, None), (None, None));
    }

    /// Dense art ends a pass when its work is spent, with the nearest pair found so far, and points
    /// out of a segment's reach are not measured against it.
    #[test]
    fn a_pass_stops_when_its_work_is_spent() {
        let measured = std::cell::Cell::new(0);
        let meet = |s: &PathSeg, p: Point| {
            measured.set(measured.get() + 1);
            let near = s.nearest(p, 1e-6);
            Some((near.distance_sq.sqrt(), s.eval(near.t)))
        };
        // Each point is nearer the line than the one before it, so none is ruled out by its bounds.
        let points = anchors((0..100).map(|i| Point::new(f64::from(i), 3.0 - f64::from(i) * 0.01)));
        let segments = [line((-10.0, 0.0), (110.0, 0.0))];
        let found = |work: usize| contact(&points, &segments, Vec2::ZERO, 4.0, Search::new(4.0, BOTH).pass(work), meet).map(|c| c.point.x);
        assert_eq!(found(WORK), Some(99.0));
        assert_eq!(measured.replace(0), 100);
        assert_eq!(found(1 + 10 * (1 + MEASURE)), Some(9.0));
        assert_eq!(measured.replace(0), 10);
        assert_eq!(found(0), None);

        let far = anchors((0..100).map(|i| Point::new(f64::from(i), 50.0)));
        assert!(contact(&far, &segments, Vec2::ZERO, 4.0, Search::new(4.0, BOTH).pass(WORK), meet).is_none());
        assert_eq!(measured.get(), 0);

        let targets = anchors((0..100).map(|i| Point::new(0.0, 3.0 - f64::from(i) * 0.01)));
        let nearest = |work: usize| {
            let origin = anchors([Point::ZERO]);
            between_points(&origin, &targets, Vec2::ZERO, 4.0, Search::new(4.0, BOTH).pass(work), |_| true).map(|(way, ..)| way.y)
        };
        assert_eq!(nearest(WORK), Some(targets[99].0.y));
        assert_eq!(nearest(11), Some(targets[9].0.y));
    }

    type Points = Vec<(Point, Kind)>;
    type Segments = Vec<(Rect, PathSeg)>;

    /// The points and edges of a `cols` by `rows` field of 10 pt squares, 20 pt apart from `at`.
    fn field(at: (f64, f64), cols: u32, rows: u32) -> (Points, Segments) {
        let (mut points, mut segments) = (vec![], vec![]);
        for (col, row) in (0..cols).flat_map(|c| (0..rows).map(move |r| (c, r))) {
            let (x, y) = (at.0 + f64::from(col) * 20.0, at.1 + f64::from(row) * 20.0);
            let corners = [(x, y), (x + 10.0, y), (x + 10.0, y + 10.0), (x, y + 10.0)];
            points.extend(anchors(corners.map(Point::from)));
            segments.extend((0..4).map(|i| line(corners[i], corners[(i + 1) % 4])));
        }
        (points, segments)
    }

    fn art((points, segments): (Points, Segments)) -> MovedArt {
        let outline = Outline::of(&segments);
        MovedArt { points, segments, outline, ..MovedArt::default() }.index()
    }

    fn targets((mut points, segments): (Points, Segments)) -> Targets {
        points.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
        Targets { points, segments, ..Targets::default() }
    }

    /// The work of one pointer move of `moved` over `t`, landing anywhere and then along an axis, and
    /// whether each landed.
    fn work(t: &Targets, moved: &MovedArt, d: Vec2) -> (usize, [bool; 2]) {
        let mut search = Search::new(4.0, BOTH);
        let reach = search.reach(None);
        let landed = t.snap_moved_art(moved, d, moved.bounds.unwrap() + d, reach, None, &mut search).is_some();
        let along = t.snap_moved_art_along(moved, d, None, Vec2::new(0.0, 1.0), reach, &mut search).is_some();
        (search.used, [landed, along])
    }

    /// Nothing is compared while no target is near the moved art's box, however much art there is on
    /// either side of it, and nothing when the selection already lines up where it is.
    #[test]
    fn a_move_with_no_target_near_compares_nothing() {
        let moved = art(field((0.0, 0.0), 20, 20));
        let (mut points, mut segments) = field((-5000.0, 0.0), 40, 40);
        let (right, more) = field((5000.0, 0.0), 40, 40);
        points.extend(right);
        segments.extend(more);
        let t = targets((points, segments));
        assert_eq!(work(&t, &moved, Vec2::ZERO), (0, [false; 2]));

        let near = targets(field((0.0, 0.0), 20, 20));
        let mut search = Search::new(4.0, BOTH);
        let reach = search.reach(Some(0.0));
        assert!(near.snap_moved_art(&moved, Vec2::ZERO, moved.bounds.unwrap(), reach, None, &mut search).is_none());
        assert_eq!(search.used, 0);
    }

    /// A small object among much other art is compared only with the art near its box.
    #[test]
    fn a_small_object_is_compared_only_with_the_art_near_it() {
        let moved = art(field((103.0, 102.0), 1, 1));
        let (few, landed) = work(&targets(field((0.0, 0.0), 10, 10)), &moved, Vec2::ZERO);
        assert_eq!(landed, [true, true]);
        assert_eq!(work(&targets(field((0.0, 0.0), 60, 60)), &moved, Vec2::ZERO).0, few);
    }

    /// Large paths over large paths stay within the work of one pointer move: where they land at once
    /// and where every edge is measured in vain.
    #[test]
    fn large_paths_stay_within_the_work_of_a_pointer_move() {
        let moved = art(field((0.0, 0.0), 70, 70));
        let t = targets(field((0.0, 0.0), 70, 70));
        let (used, landed) = work(&t, &moved, Vec2::new(1.0, 1.0));
        assert_eq!(landed, [true, true]);
        assert!(used <= PASSES * WORK, "{used}");

        // Long slanted edges whose bounds hold every moved point, all 28 pt or more from any.
        let slope = |i: u32| line((-10_000.0, 10_100.0 + f64::from(i)), (10_100.0, -10_000.0 + f64::from(i)));
        let fan = targets((vec![], (0..2000).map(slope).collect()));
        let small = art(field((0.0, 0.0), 2, 2));
        let (used, landed) = work(&fan, &small, Vec2::ZERO);
        assert_eq!(landed, [false; 2]);
        assert!(used > WORK && used <= PASSES * WORK, "{used}");
    }
}
