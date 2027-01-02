//! Add Anchor Point (+), Delete Anchor Point (−), Anchor Point (Shift+C) and Scissors (C).
//!
//! Add: click a segment to insert an anchor without changing the shape (Alt = delete).
//! Delete: click an anchor to remove it, re-fitting the neighbouring curve (Alt = add).
//! Anchor Point: click a smooth anchor → corner; drag an anchor → pull out smooth handles (Shift
//! pressed once the drag is under way: at 45° steps round the anchor); click a
//! handle end → retract that handle only (#2267); drag a handle → move it independently (Shift: at
//! 45° steps round its anchor; Alt: link it with the opposite handle, the anchor made smooth, except
//! when the Pen lends the tool); drag a segment → reshape the curve, a selected blend's spine's too,
//! straight or curved (#1111; Shift: its handles at right angles to the line between its anchors,
//! at one length). Shift held at the press on an anchor moves it instead, handles and all (Shift
//! still held: at 45° steps from where it was). Space held during a convert- or handle-drag moves
//! the anchor with its handles as shaped so far, and shaping goes on from there once it is let go,
//! as while drawing with the Pen. Blend spine points and handles follow the same conversions (#2544).
//! Scissors: hover and click snap as the Pen does; click a path to split it there (Alt = add,
//! as the Add Anchor Point tool does; Shift+Alt = split it and also split/rotate its
//! variable-width stroke profile so widths stay in place). While hovering, the point
//! a click would cut is marked; with Highlight Nearest Scissors Cut Point on, the nearest point a
//! click could cut is also highlighted while the pointer is not on it.
//! Add, Delete and Anchor Point edit the path of selected type on a path outside perspective as
//! they edit a path's (#10862); Delete leaves it two anchors at least, and Scissors does not cut it.

use std::cell::{LazyCell, RefCell};

use craft_geom::{CubicBez, ParamCurve, PathSeg, Point, SubPath, Vec2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_doc::hit::WHOLE_SEGMENT;

use super::{FEEDBACK, anchor_owners, hit_owner_anchor, hit_owner_segment, insert_anchor, remove_anchor};
use crate::direct::{Masks, hit_handle_over, may_reach, nearest_shown};
use crate::guides::{DrawSnap, HandleSnap, SnappedObject};
use crate::{Action, Cursor, HoverTarget, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Tool, ToolContext, ToolKey, drawn};
use craft_geom::constrain_angle_from;

#[derive(Clone, Copy, Debug)]
enum State {
    Idle,
    Convert {
        id: NodeId,
        si: usize,
        ai: usize,
        start: Point,
        began: bool,
    },
    Handle {
        id: NodeId,
        si: usize,
        ai: usize,
        out: bool,
        start: Point,
        began: bool,
    },
    /// Shift-dragging an anchor (`from`, where it was): it moves, handles and all.
    Move {
        id: NodeId,
        si: usize,
        ai: usize,
        from: Point,
        start: Point,
        began: bool,
    },
    /// Shift-dragging a selected blend's spine point: it moves, handles and all.
    SpineMove {
        id: NodeId,
        ai: usize,
        from: Point,
        start: Point,
        began: bool,
    },
    /// Dragging a selected blend's spine point into a symmetric smooth point.
    SpineConvert {
        id: NodeId,
        ai: usize,
        start: Point,
        began: bool,
    },
    /// Dragging or retracting one of a selected blend's spine handles.
    SpineHandle {
        id: NodeId,
        ai: usize,
        out: bool,
        start: Point,
        began: bool,
    },
    /// Bending a segment: a path's, or (`spine`) a selected blend's spine's.
    Reshape {
        id: NodeId,
        si: usize,
        seg: usize,
        t: f64,
        start: Point,
        began: bool,
        spine: bool,
    },
}

/// Space moves the anchor with its handles. Each preview applies the full move to the original document.
#[derive(Clone, Copy, Debug, Default)]
struct SpaceMove {
    /// The pointer at the last button-down or drag.
    last: Point,
    /// How far the anchor has moved since the press.
    by: Vec2,
    /// Space was held at the last drag.
    held: bool,
    /// The pointer is still where Space was released.
    carried: bool,
    /// The drag has shaped the handles. Until then Space moves the anchor with the handles it has.
    shaped: bool,
    /// Offset from the pointer after snapping to guides.
    snapped: Vec2,
    /// Guide snap offset carried through a Space move. Shift clears it.
    grab: Vec2,
}

/// The object whose anchor, handle or segment a [`State`] names by number.
struct Held {
    id: NodeId,
    /// The object is a blend, and the numbers are those of its spine.
    spine: bool,
    began: bool,
}

impl State {
    fn held(&self) -> Option<Held> {
        match *self {
            Self::Idle => None,
            Self::Convert { id, began, .. } | Self::Handle { id, began, .. } | Self::Move { id, began, .. } => Some(Held { id, spine: false, began }),
            Self::SpineMove { id, began, .. } | Self::SpineConvert { id, began, .. } | Self::SpineHandle { id, began, .. } => {
                Some(Held { id, spine: true, began })
            }
            Self::Reshape { id, began, spine, .. } => Some(Held { id, spine, began }),
        }
    }
}

/// How near the click a segment counts as exactly at it. Covers curve-meeting roundoff.
const SCISSORS_EXACT: f64 = 1e-6;

/// A cut chosen with the same anchor/segment priority for preview and press.
#[derive(Clone, Copy)]
enum ScissorsCut {
    Anchor { id: NodeId, si: usize, ai: usize },
    Segment { id: NodeId, si: usize, seg: usize, t: f64 },
}

impl ScissorsCut {
    fn subpath(&self) -> (NodeId, usize) {
        match *self {
            Self::Anchor { id, si, .. } | Self::Segment { id, si, .. } => (id, si),
        }
    }

    /// Where the cut points on the canvas, using the path's own anchor for canonicalized segment
    /// ends.
    fn location(&self, cx: &ToolContext) -> Option<Point> {
        let (id, si) = self.subpath();
        let sp = drawn::subpath(cx.doc, id, si)?;
        match *self {
            Self::Anchor { ai, .. } => sp.anchors.get(ai).map(|a| a.p),
            Self::Segment { seg, t, .. } => {
                if seg >= sp.segment_count() || !(0.0..=1.0).contains(&t) {
                    None
                } else if t <= 1e-6 {
                    sp.anchors.get(seg).map(|a| a.p)
                } else if t >= 1.0 - 1e-6 {
                    sp.anchors.get((seg + 1) % sp.anchors.len()).map(|a| a.p)
                } else {
                    Some(sp.segment(seg).eval(t))
                }
            }
        }
    }

    fn point(&self, cx: &ToolContext) -> Option<Point> {
        let (id, si) = self.subpath();
        let sp = drawn::subpath(cx.doc, id, si)?;
        self.point_on(&sp)
    }

    /// [`Self::point`] on `sp`, the cut's subpath as [`drawn::subpath`] reads it.
    fn point_on(&self, sp: &SubPath) -> Option<Point> {
        if sp.anchors.len() < 2 {
            return None;
        }
        let ai = match *self {
            Self::Anchor { ai, .. } => ai,
            Self::Segment { seg, t, .. } => {
                if seg >= sp.segment_count() || !(0.0..=1.0).contains(&t) {
                    return None;
                }
                // path.split canonicalizes cuts near segment ends to the existing anchor.
                if t <= 1e-6 {
                    seg
                } else if t >= 1.0 - 1e-6 {
                    (seg + 1) % sp.anchors.len()
                } else {
                    return Some(sp.segment(seg).eval(t));
                }
            }
        };
        let anchor = sp.anchors.get(ai)?;
        // An open path cannot be split at either of its existing end points.
        (sp.closed || (ai > 0 && ai + 1 < sp.anchors.len())).then_some(anchor.p)
    }
}

#[cfg(test)]
thread_local! {
    /// How many candidates the nearest search has validated (tests count calls, not time).
    pub(crate) static CLICK_CUTS_AT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether a Scissors click at `p` cuts at `p` itself, through the same snap-and-target
/// calculation a press makes (on a fresh snap, so the live hover state is untouched),
/// rather than at an anchor it picks instead of `p` (which may refuse the cut), or nowhere.
/// While Snap to Pixel rounds the press, Smart Guides do not move it, so none are gathered.
fn click_cuts_at(cx: &ToolContext, p: Point) -> bool {
    #[cfg(test)]
    CLICK_CUTS_AT_CALLS.with(|calls| calls.set(calls.get() + 1));
    let unguided = ToolContext { smart_guides: cx.smart_guides && !cx.snaps_to_pixel(PixelOp::Drawing), ..*cx };
    let snapped = DrawSnap::default().press(&unguided, p, &[], None);
    let (_, cut, _) = AnchorTool::scissors_target(cx, p, snapped);
    cut.and_then(|cut| cut.point(cx)).is_some_and(|q| q.distance(p) < 1e-6)
}

/// Whether the click's snapping would move `p` (past curve-evaluation error), following
/// the click precedence in [`snap_adjusted`]: pixel snapping wins when both snaps are on.
/// Such a candidate is dropped before any path search: a click there lands on the moved
/// point, not on `p`.
fn snap_moves(cx: &ToolContext, p: Point) -> bool {
    snap_adjusted(cx, p).distance(p) > 1e-9
}

/// Where pixel or grid snapping puts `p` (arithmetically; target snapping is separate).
fn snap_adjusted(cx: &ToolContext, p: Point) -> Point {
    if cx.snaps_to_pixel(crate::PixelOp::Drawing) {
        Point::new(p.x.round(), p.y.round())
    } else if cx.snap_to_grid {
        cx.snap_grid_point(p)
    } else {
        p
    }
}

/// The whole-pixel points around `p`; a segment can cross one near its projection even
/// when the rounded projection itself leaves it.
fn pixel_points_near(p: Point) -> Vec<Point> {
    let mut points = Vec::with_capacity(25);
    for dy in -2..=2 {
        for dx in -2..=2 {
            points.push(Point::new(p.x + f64::from(dx), p.y + f64::from(dy)));
        }
    }
    points
}

/// A piece of a candidate segment that no clipping mask hides, for [`scissors_nearest_point`].
struct ScissorsPiece {
    id: NodeId,
    si: usize,
    seg: usize,
    /// Where the piece starts and ends on the segment.
    from: f64,
    to: f64,
    /// The whole segment, and the piece itself.
    whole: CubicBez,
    c: CubicBez,
    /// The point of the piece nearest to the pointer, and its squared distance from it.
    t: f64,
    dist_sq: f64,
}

/// The nearest point to `raw` that a Scissors click could cut, on any candidate path, however
/// far the pointer is from it: with Highlight Nearest Scissors Cut Point on, the point the
/// hover highlights while the pointer is not itself on a cut. A point only counts when a cut
/// can be made there, so an open path's end, which a click cannot split, is passed over: the
/// segment's nearest eligible point is just inside that end instead. A segment that clipping masks
/// cut counts by the pieces of it that show ([`Masks`]).
fn scissors_nearest_point(cx: &ToolContext, raw: Point) -> Option<Point> {
    use craft_geom::kurbo::{ParamCurveArclen, ParamCurveNearest};
    // First, every segment's nearest distance, so candidate validation below runs from the
    // nearest segment outward and can stop as soon as no remaining segment can be nearer.
    let mut segments: Vec<ScissorsPiece> = Vec::new();
    let masks = Masks::new(cx);
    for id in super::candidate_paths(cx) {
        let Some(path) = drawn::path(cx.doc, id) else { continue };
        let masks = masks.around(id);
        for (si, sp) in path.subpaths.iter().enumerate() {
            for seg in 0..sp.segment_count() {
                let whole = sp.segment(seg);
                let piece = |(from, to): (f64, f64)| {
                    let c = if (from, to) == WHOLE_SEGMENT { whole } else { whole.subsegment(from..to) };
                    let near = c.nearest(raw, 1e-6);
                    ScissorsPiece { dist_sq: near.distance_sq, id, si, seg, from, to, whole, c, t: near.t }
                };
                match &masks {
                    Some(masks) => segments.extend(masks.shown_ranges(&PathSeg::Cubic(whole)).into_iter().map(piece)),
                    None => segments.push(piece(WHOLE_SEGMENT)),
                }
            }
        }
    }
    segments.sort_by(|a, b| a.dist_sq.total_cmp(&b.dist_sq));
    // A validated candidate lies on its segment, or where snapping moved it by at most this.
    let allowance = cx.snapping_tolerance.max(cx.grid_step() * std::f64::consts::FRAC_1_SQRT_2);
    let mut best: Option<(f64, Point)> = None;
    for ScissorsPiece { dist_sq, id, si, seg, from, to, whole, c, t } in segments {
        if let Some((best_sq, _)) = best
            && dist_sq.sqrt() - allowance >= best_sq.sqrt()
        {
            break;
        }
        // Where the nearest point is an end a click cannot split, the segment's nearest
        // point that can be split is just inside that end.
        let cut_at = |t: f64| ScissorsCut::Segment { id, si, seg, t }.point(cx);
        let eligible = |t: f64| {
            let t = from + t * (to - from);
            cut_at(t).or_else(|| cut_at(t.clamp(2e-6, 1.0 - 2e-6)))
        };
        let mut samples: Vec<Point> = Vec::new();
        samples.extend(eligible(t));
        // When the nearest point cannot be clicked (an anchor takes the click, or snapping
        // moves it), search the segment's click-eligible interval: just past either end's
        // anchor hit region and the arclength middle; under grid snapping, also stepped
        // along the segment by the grid spacing (bounded), so a diagonal reaches the grid
        // points it crosses. Where snapping puts each sample is a candidate too.
        let total = c.arclen(1e-3);
        let want = cx.point_tol() + cx.tol(0.5);
        let mut ts = vec![c.inv_arclen(total / 2.0, 1e-3)];
        if total > want {
            ts.push(c.inv_arclen(want, 1e-3));
            ts.push(c.inv_arclen(total - want, 1e-3));
        }
        // Where a mask cuts the segment there is no anchor to take the click, so the piece's own ends
        // count. An anchor at the segment's end can still take the clicks on the start of a piece
        // that lies apart from it: look just past its hit region too, where the piece holds that.
        if (from, to) != WHOLE_SEGMENT {
            ts.extend([0.0, 1.0]);
            let length = whole.arclen(1e-3);
            if length > want {
                let past = [want, length - want].map(|s| whole.inv_arclen(s, 1e-3));
                ts.extend(past.into_iter().filter(|t| (from..=to).contains(t)).map(|t| (t - from) / (to - from)));
            }
        }
        if cx.snap_to_grid {
            let stride = cx.grid_step().max(total / 256.0);
            let mut s = want;
            #[allow(clippy::while_float, reason = "`stride` is at least 1/256 of the length")]
            while s <= total - want {
                ts.push(c.inv_arclen(s, 1e-3));
                s += stride;
            }
        }
        samples.extend(ts.into_iter().filter_map(eligible));
        let adjusted: Vec<Point> = samples.iter().map(|q| snap_adjusted(cx, *q)).filter(|q| !samples.contains(q)).collect();
        samples.extend(adjusted);
        // With pixel snapping, also search the whole-pixel points around the projection:
        // the rounded projection can leave the segment while a nearby pixel point crosses it.
        if cx.snaps_to_pixel(PixelOp::Drawing) {
            samples.extend(pixel_points_near(snap_adjusted(cx, c.eval(t))));
        }
        samples.sort_by(|a, b| a.distance(raw).total_cmp(&b.distance(raw)));
        samples.dedup_by(|a, b| a.distance(*b) < 1e-9);
        for q in samples {
            // A candidate pixel or grid snapping moves is dropped before any path search.
            if snap_moves(cx, q) {
                continue;
            }
            if click_cuts_at(cx, q) {
                let d = q.distance(raw);
                if best.is_none_or(|(best_sq, _)| d * d < best_sq) {
                    best = Some((d * d, q));
                }
                break;
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The cursor reuses the last hover's point, with DrawSnap checking its target inputs. The
/// Scissors-only inputs also bind the resolved point to the current cut eligibility.
struct ScissorsHover {
    raw: Point,
    shared: Point,
    snapped: Point,
    zoom: f64,
    isolation: Option<NodeId>,
    selection_tolerance: f64,
    anchor_size: u32,
}

impl ScissorsHover {
    /// Whether a click reaches as far for a path and for an anchor as when the pointer hovered.
    fn same_reach(&self, cx: &ToolContext) -> bool {
        self.selection_tolerance == cx.selection_tolerance && self.anchor_size == cx.anchor_size
    }
}

/// What the nearest-point search's result depends on, beyond the hover itself: a redraw with
/// the same key reuses the kept result instead of searching again.
#[derive(Clone, Copy, PartialEq)]
struct NearestKey {
    raw: Point,
    revision: (u64, u64),
    screen: Option<crate::ScreenFrame>,
    isolation: Option<NodeId>,
    zoom: f64,
    selection_tolerance: f64,
    anchor_size: u32,
    snapping_tolerance: f64,
    snap_tolerance: f64,
    snap: [bool; 7],
    /// Outline view shows what clipping masks hide.
    outline: bool,
    /// What a clipping path's live art reads outside the document, which changes what its mask shows.
    live: u64,
}

impl NearestKey {
    fn of(cx: &ToolContext, raw: Point) -> Self {
        Self {
            raw,
            revision: cx.revision,
            screen: cx.screen,
            isolation: cx.isolation,
            zoom: cx.zoom,
            selection_tolerance: cx.selection_tolerance,
            anchor_size: cx.anchor_size,
            snapping_tolerance: cx.snapping_tolerance,
            snap_tolerance: cx.snap_tolerance,
            snap: [
                cx.smart_guides,
                cx.snap_to_point,
                cx.snaps_to_pixel(crate::PixelOp::Drawing),
                cx.snap_to_grid,
                cx.force_snap_to_grid,
                cx.snap_tangent,
                cx.snap_perpendicular,
            ],
            outline: cx.outline,
            live: vectorcraft_doc::hit::live_inputs(),
        }
    }
}

pub struct AnchorTool {
    id: &'static str,
    state: State,
    /// The visible direction handle under the pointer in the current document and view.
    handle_hover: Option<crate::guides::HandleHover>,
    /// Smart guides of the handle being dragged, and what it snaps to.
    guides: Vec<Overlay>,
    snap: HandleSnap,
    /// Scissors uses the drawing tools' targets; Anchor Point keeps its own handle snap above.
    scissors_snap: DrawSnap,
    scissors_hover: Option<ScissorsHover>,
    /// The path that the click of the last Scissors hover or press cuts.
    scissors_object: SnappedObject,
    /// Cursor snaps keep their targets without changing the hover or its guides.
    scissors_cursor_snap: RefCell<DrawSnap>,
    /// The nearest-point search's last result, kept for redraws of the same hover.
    scissors_nearest_cache: RefCell<Option<(NearestKey, Option<Point>)>>,
    /// How far an anchor or spine point has moved (pointer, delta), while a Shift-drag or held Space
    /// moves it.
    measure: Option<(Point, f64, f64)>,
    /// How far held Space has moved the anchor whose handles are being shaped.
    space: SpaceMove,
    /// How the drag that converts a point of a blend's spine numbers the spine's points.
    spine_pin: Option<vectorcraft_doc::blend::EditableSpine>,
    /// Lent by the Pen for its Alt gestures: Alt-dragging a handle moves it independently, as
    /// without Alt, instead of linking it with the opposite handle.
    lent: bool,
}

impl AnchorTool {
    fn update_handle_hover(&mut self, cx: &ToolContext, p: Point) {
        if matches!(self.state, State::Idle)
            && cx.smart_guides
            && cx.anchor_path_labels
            && let Some(q) = Self::hovered_handle(cx, p)
        {
            self.handle_hover = Some(crate::guides::HandleHover::new(cx, q));
        }
    }

    pub fn new(id: &str) -> Self {
        let id: &'static str = match id {
            "deleteAnchor" => "deleteAnchor",
            "anchorPoint" => "anchorPoint",
            "scissors" => "scissors",
            _ => "addAnchor",
        };
        Self {
            id,
            state: State::Idle,
            handle_hover: None,
            guides: vec![],
            snap: HandleSnap::default(),
            scissors_snap: DrawSnap::default(),
            scissors_hover: None,
            scissors_object: SnappedObject::default(),
            scissors_cursor_snap: RefCell::new(DrawSnap::default()),
            scissors_nearest_cache: RefCell::new(None),
            measure: None,
            space: SpaceMove::default(),
            spine_pin: None,
            lent: false,
        }
    }

    fn clear_scissors_snap(&mut self) {
        self.scissors_snap.clear();
        self.scissors_hover = None;
        self.scissors_object = SnappedObject::default();
        *self.scissors_nearest_cache.get_mut() = None;
    }

    fn current_scissors_hover(&self, cx: &ToolContext) -> Option<&ScissorsHover> {
        self.scissors_hover.as_ref().filter(|h| {
            h.zoom == cx.zoom
                && h.isolation == cx.isolation
                && h.selection_tolerance == cx.selection_tolerance
                && self.scissors_snap.is_current(cx, &[])
        })
    }

    /// The point and the cut a Scissors click from `raw`, snapped to `snapped`, makes, and whether
    /// the snap gave way. A shared art snap stays unless no cut can be made there and one can be
    /// made at the raw pointer on a subpath that has no open end at the snapped point. Outside art
    /// still supplies alignment and intersection guides; pixel and grid snapping keep precedence.
    /// The press, the hover marker and the cursor all use the cut returned here.
    fn scissors_target(cx: &ToolContext, raw: Point, snapped: Point) -> (Point, Option<ScissorsCut>, bool) {
        let snapped_cut = Self::scissors_cut(cx, snapped, &[]);
        let snap_can_give_way = (cx.smart_guides || cx.snap_to_point) && !cx.snaps_to_pixel(PixelOp::Drawing) && !cx.snap_to_grid && snapped != raw;
        if snap_can_give_way && snapped_cut.and_then(|cut| cut.point(cx)).is_none() {
            let excluded = Self::scissors_fallback_exclusions(cx, snapped, snapped_cut);
            if let Some(cut) = Self::scissors_cut(cx, raw, &excluded)
                && let Some(p) = cut.point(cx)
            {
                // Keep the target: picking again at its point could choose the excluded subpath.
                return (p, Some(cut), true);
            }
        }
        (snapped, snapped_cut, false)
    }

    /// All ends rejected at the shared snap stay excluded from a cut at the raw pointer.
    fn scissors_fallback_exclusions(cx: &ToolContext, snapped: Point, snapped_cut: Option<ScissorsCut>) -> Vec<(NodeId, usize)> {
        let mut excluded: Vec<_> = snapped_cut.map(|cut| cut.subpath()).into_iter().collect();
        let masks = Masks::new(cx);
        for id in super::candidate_paths(cx) {
            let Some(path) = drawn::path(cx.doc, id) else { continue };
            let shows = masks.show(id);
            for (si, sp) in path.subpaths.iter().enumerate() {
                if excluded.contains(&(id, si)) {
                    continue;
                }
                let mut anchors = sp.anchors.iter().enumerate();
                let uncut_anchor = anchors.any(|(ai, a)| a.p == snapped && (ScissorsCut::Anchor { id, si, ai }).point_on(sp).is_none());
                // A segment can represent an open end even when its stored anchor is not
                // exactly at the snap. Exclude every such subpath, not just the chosen hit. An end
                // that a clipping mask hides is none.
                if (uncut_anchor || Self::scissors_canonical_end(cx, (id, si), sp, snapped).is_some()) && shows(snapped) {
                    excluded.push((id, si));
                }
            }
        }
        excluded
    }

    /// A segment hit exactly at `p` that the split command treats as an open end. `sp` is subpath
    /// `si` of path `id` where the canvas draws it.
    fn scissors_canonical_end(cx: &ToolContext, (id, si): (NodeId, usize), sp: &SubPath, p: Point) -> Option<ScissorsCut> {
        use craft_geom::kurbo::ParamCurveNearest;
        if sp.closed || sp.segment_count() == 0 {
            return None;
        }
        let tol = cx.pick_tol().min(SCISSORS_EXACT);
        [0, sp.segment_count() - 1].into_iter().find_map(|seg| {
            let near = sp.segment(seg).nearest(p, 1e-6);
            let cut = ScissorsCut::Segment { id, si, seg, t: near.t };
            (near.distance_sq <= tol * tol && cut.point_on(sp).is_none()).then_some(cut)
        })
    }

    fn resolve_scissors_snap(&mut self, cx: &ToolContext, raw: Point, shared: Point) -> Option<ScissorsCut> {
        let (snapped, cut, fallback) = Self::scissors_target(cx, raw, shared);
        if fallback {
            self.scissors_snap.clear();
        }
        self.scissors_hover = Some(ScissorsHover {
            raw,
            shared,
            snapped,
            zoom: cx.zoom,
            isolation: cx.isolation,
            selection_tolerance: cx.selection_tolerance,
            anchor_size: cx.anchor_size,
        });
        let owner = cut.filter(|cut| cut.point(cx).is_some()).map(|cut| cut.subpath().0);
        self.scissors_object = SnappedObject::new(cx, raw, owner);
        cut
    }

    /// The cut path `id` offers at `p`, from every subpath except `excluded`: an anchor exactly at
    /// `p` that can be cut, otherwise the nearest segment hit within `segment_tol` (no segment when
    /// `None`) when that can be cut. A segment that can be cut within [`SCISSORS_EXACT`] of `p`
    /// comes before a nearer hit that cannot. A subpath with an anchor at `p` that cannot be cut
    /// offers no cuttable segment, including when a segment hit canonicalizes to an open end.
    /// When nothing can be cut, the anchor at `p`, else the nearest segment hit, so `path.split`
    /// reports why. What `masks` hide of the path takes no cut.
    fn scissors_path_cut(masks: &Masks, id: NodeId, p: Point, segment_tol: Option<f64>, excluded: &[(NodeId, usize)]) -> Option<ScissorsCut> {
        let path = drawn::path(masks.cx.doc, id)?;
        let clips = LazyCell::new(|| masks.around(id));
        let shows = |a: Point| clips.as_deref().is_none_or(|clips| clips.contains_inclusive(a));
        let cuttable = |cut: &ScissorsCut| path.subpaths.get(cut.subpath().1).is_some_and(|sp| cut.point_on(sp).is_some());
        let mut excluded = excluded.to_vec();
        let mut anchor = None;
        for (si, ai, a) in path.anchors() {
            if a.p != p || excluded.contains(&(id, si)) || !shows(a.p) {
                continue;
            }
            let cut = ScissorsCut::Anchor { id, si, ai };
            if cuttable(&cut) {
                return Some(cut);
            }
            anchor = anchor.or(Some(cut));
        }
        // An end passes the click on to another subpath, never to a segment of its own.
        excluded.extend(path.anchors().filter(|(_, _, a)| a.p == p && shows(a.p)).map(|(si, _, _)| (id, si)));

        let mut segment: Option<(ScissorsCut, (bool, f64))> = None;
        if let Some(tol) = segment_tol {
            for (si, sp) in path.subpaths.iter().enumerate().filter(|(si, _)| !excluded.contains(&(id, *si))) {
                let mut subpath_segment: Option<(ScissorsCut, (bool, f64))> = None;
                for seg in 0..sp.segment_count() {
                    let c = sp.segment(seg);
                    // Before the masks are prepared, for a path with no segment in reach.
                    if !may_reach(c, p, tol) {
                        continue;
                    }
                    let Some((t, d)) = nearest_shown(clips.as_deref(), c, p, tol) else { continue };
                    let cut = ScissorsCut::Segment { id, si, seg, t };
                    // A cut that can be made at `p` itself ranks before every other hit.
                    let rank = (d > SCISSORS_EXACT || !cuttable(&cut), d);
                    // Canonicalized open ends at `p` exclude their whole subpath, even when a
                    // different segment was nearer or was visited before this one.
                    if d <= SCISSORS_EXACT && !cuttable(&cut) {
                        subpath_segment = Some((cut, rank));
                        break;
                    }
                    if subpath_segment.as_ref().is_none_or(|(_, best)| rank < *best) {
                        subpath_segment = Some((cut, rank));
                    }
                }
                if let Some((cut, rank)) = subpath_segment
                    && segment.as_ref().is_none_or(|(_, best)| rank < *best)
                {
                    segment = Some((cut, rank));
                }
            }
        }
        let segment = segment.map(|(cut, _)| cut);
        segment.filter(cuttable).or(anchor).or(segment)
    }

    fn scissors_press(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        if scissors_adds(ev.mods) {
            return Self::add(cx, p);
        }
        let cut_vsw = ev.mods.alt && ev.mods.shift;
        let snapped = self.scissors_snap.press(cx, p, &[], None);
        let mut params = match self.resolve_scissors_snap(cx, p, snapped) {
            Some(ScissorsCut::Anchor { id, si, ai }) => json!({"id": id.0, "subpath": si, "anchor": ai}),
            Some(ScissorsCut::Segment { id, si, seg, t }) => json!({"id": id.0, "subpath": si, "segment": seg, "t": t}),
            None => return vec![],
        };
        if cut_vsw {
            params["cutWidthProfile"] = json!(true);
        }
        vec![Action::Exec("path.split".into(), params)]
    }

    /// The cut exactly at `p`. With `selected_first`, a selected path's anchor or segment comes
    /// first, then the other paths' anchors, then their segments; otherwise any path's anchor
    /// comes before any path's segment. A cut that can be made wins; otherwise the first hit.
    fn scissors_exact_cut(masks: &Masks, paths: &[NodeId], p: Point, excluded: &[(NodeId, usize)], selected_first: bool) -> Option<ScissorsCut> {
        let cx = masks.cx;
        let tol = cx.pick_tol();
        let selection: std::collections::HashSet<NodeId> = cx.selection.objects.iter().copied().collect();
        let selected = if selected_first { paths.iter().take_while(|id| selection.contains(id)).count() } else { 0 };
        let mut first = None;
        let mut segment = None;
        for (index, &id) in paths.iter().enumerate() {
            // After saving a deferred segment, only an exact anchor can win.
            let segment_tol = segment.is_none().then_some(tol.min(SCISSORS_EXACT));
            let Some(cut) = Self::scissors_path_cut(masks, id, p, segment_tol, excluded) else { continue };
            if cut.point(cx).is_some() {
                if index < selected || matches!(cut, ScissorsCut::Anchor { .. }) {
                    return Some(cut);
                }
                // A deferred segment waits for the remaining cuttable anchors.
                segment = segment.or(Some(cut));
            }
            first = first.or(Some(cut));
        }
        segment.or(first)
    }

    /// The cut a click at `p` makes. Paths are tried selected first, then top-most first. An
    /// anchor that cannot be cut, such as an open path's end, passes the click on to a cut that
    /// can be made at its point (#11788); when there is none, the anchor is returned so
    /// `path.split` reports why.
    ///
    /// While snapping, the paths exactly at `p` come first ([`Self::scissors_exact_cut`], the
    /// selected paths first), and a hit there that cannot be cut passes the click on. Without
    /// snapping, the first path with an anchor within the anchor radius offers its nearest one.
    /// Otherwise the first path with a segment within the pick radius offers its cut. A hit that
    /// cannot be cut passes the click on only to a cut exactly at `p` or exactly where the hit
    /// points ([`Self::scissors_pass_on`]). The parts of a path that a clipping mask hides count for
    /// none of these ([`Masks`]).
    fn scissors_cut(cx: &ToolContext, p: Point, excluded: &[(NodeId, usize)]) -> Option<ScissorsCut> {
        let tol = cx.pick_tol();
        let snapping = cx.smart_guides || cx.snap_to_point || cx.snaps_to_pixel(PixelOp::Drawing) || cx.snap_to_grid;
        let paths = super::candidate_paths(cx);
        let masks = &Masks::new(cx);
        if snapping && let Some(cut) = Self::scissors_exact_cut(masks, &paths, p, excluded, true) {
            return Some(Self::scissors_pass_on(masks, &paths, p, cut, excluded));
        }
        // Only a snap that gives way excludes subpaths, so `excluded` is empty without snapping.
        if !snapping && let Some((id, si, ai)) = super::anchor_in(cx, paths.iter().copied(), p, cx.point_tol()) {
            return Some(Self::scissors_pass_on(masks, &paths, p, ScissorsCut::Anchor { id, si, ai }, excluded));
        }
        // The first path within the pick radius decides, as for the anchors above.
        let hit = paths.iter().find_map(|&id| Self::scissors_path_cut(masks, id, p, Some(tol), excluded));
        hit.map(|cut| Self::scissors_pass_on(masks, &paths, p, cut, excluded))
    }

    /// `hit` when it can be cut. Otherwise a cut that can be made exactly at `p`, or exactly where
    /// `hit` points, on a subpath other than `hit`'s (anchors first); otherwise `hit`, so
    /// `path.split` reports why it cannot be cut.
    fn scissors_pass_on(masks: &Masks, paths: &[NodeId], p: Point, hit: ScissorsCut, excluded: &[(NodeId, usize)]) -> ScissorsCut {
        let cx = masks.cx;
        if hit.point(cx).is_some() {
            return hit;
        }
        let mut excluded = excluded.to_vec();
        excluded.push(hit.subpath());
        let passed_on = |q: Point| Self::scissors_exact_cut(masks, paths, q, &excluded, false).filter(|cut| cut.point(cx).is_some());
        passed_on(p).or_else(|| hit.location(cx).and_then(passed_on)).unwrap_or(hit)
    }

    /// The Anchor Point tool as the Pen lends it with Alt held: an Alt-drag on a handle moves only
    /// that handle.
    pub(crate) fn lent_by_pen() -> Self {
        Self { lent: true, ..Self::new("anchorPoint") }
    }

    /// The handle-drag params: Alt held on the chosen Anchor Point tool links the handle with the
    /// opposite one, making the anchor smooth; otherwise the handle moves independently.
    fn handle_mode(&self, mut params: serde_json::Value, alt: bool) -> serde_json::Value {
        params[if alt && !self.lent { "link" } else { "independent" }] = json!(true);
        params
    }

    fn anchor_pos(cx: &ToolContext, id: NodeId, si: usize, ai: usize) -> Option<Point> {
        drawn::anchor(cx.doc, id, si, ai).map(|a| a.p)
    }

    /// Where anchor `ai` is in the document a preview edits: the document as the interaction
    /// began, since each preview runs on that, otherwise the document `cx` shows.
    fn began_anchor_pos(cx: &ToolContext, id: NodeId, si: usize, ai: usize) -> Option<Point> {
        drawn::anchor(cx.interaction_doc.unwrap_or(cx.doc), id, si, ai).map(|a| a.p)
    }

    /// The displayed spine point from before the gesture changed the spine's topology.
    fn spine_pos(cx: &ToolContext, id: NodeId, ai: usize) -> Option<Point> {
        let d = cx.interaction_doc.unwrap_or(cx.doc);
        match d.node(id).map(|n| &n.kind) {
            Some(vectorcraft_doc::NodeKind::Blend { children, spec }) => {
                let (path, _) = vectorcraft_doc::live::blend_spine(children, spec)?;
                path.subpaths.first()?.anchors.get(ai).map(|a| a.p)
            }
            _ => None,
        }
    }

    /// Where handles pulled out of an anchor to `p` go: with Shift held, at 45° steps round the
    /// anchor (`anchor` finds it) from General › Constrain Angle, as the Pen pulls handles out;
    /// otherwise, or when the anchor is gone, `p`.
    fn pulled_out(cx: &ToolContext, p: Point, shift: bool, anchor: impl FnOnce() -> Option<Point>) -> Point {
        if !shift {
            return p;
        }
        anchor().map_or(p, |a| a + constrain_angle_from(p - a, 45.0, cx.constrain_angle))
    }

    /// Nearest point of this eligible spine, in document coordinates.
    fn spine_point(path: &craft_geom::PathData, p: Point, tol: f64) -> Option<usize> {
        path.subpaths
            .first()?
            .anchors
            .iter()
            .enumerate()
            .map(|(ai, a)| (ai, a.p.distance(p)))
            .filter(|(_, distance)| *distance <= tol)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(ai, _)| ai)
    }

    /// Nearest shown handle, only when closer than its own anchor (short handles).
    fn spine_handle(cx: &ToolContext, path: &craft_geom::PathData, p: Point, tol: f64) -> Option<(usize, bool)> {
        let anchors = &path.subpaths.first()?.anchors;
        if !cx.handles_multiple && anchors.len() > 1 {
            return None;
        }
        let mut best: Option<((usize, bool), f64)> = None;
        for (ai, a) in anchors.iter().enumerate() {
            for (out, has, h) in [(true, a.has_out(), a.h_out), (false, a.has_in(), a.h_in)] {
                let d = h.distance(p);
                if has && d <= tol && d < a.p.distance(p) && best.is_none_or(|b| d < b.1) {
                    best = Some(((ai, out), d));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// Preserve Path hit semantics; compare Path and Blend owners by selection and stacking.
    /// Hover and pointer-down share the same decision.
    fn press_target(cx: &ToolContext, p: Point) -> State {
        let (point, tol) = (cx.point_tol(), cx.pick_tol());
        let mut target = if let Some((id, si, ai, out)) = hit_handle_over(cx, p, point, || anchor_owners(cx)) {
            State::Handle { id, si, ai, out, start: p, began: false }
        } else if let Some((id, si, ai)) = hit_owner_anchor(cx, p, point) {
            State::Convert { id, si, ai, start: p, began: false }
        } else if let Some((id, si, seg, t)) = hit_owner_segment(cx, p, tol) {
            State::Reshape { id, si, seg, t, start: p, began: false, spine: false }
        } else {
            State::Idle
        };
        let rank = |state| match state {
            State::Idle => None,
            State::Move { id, .. } | State::SpineMove { id, .. } => Some((cx.selection.contains(id), cx.doc.index_path(id))),
            State::Convert { id, .. }
            | State::Handle { id, .. }
            | State::SpineConvert { id, .. }
            | State::SpineHandle { id, .. }
            | State::Reshape { id, .. } => Some((cx.selection.contains(id), cx.doc.index_path(id))),
        };
        for (id, path) in crate::direct::selected_spines(cx) {
            let candidate = if let Some((ai, out)) = Self::spine_handle(cx, &path, p, point) {
                State::SpineHandle { id, ai, out, start: p, began: false }
            } else if let Some(ai) = Self::spine_point(&path, p, point) {
                State::SpineConvert { id, ai, start: p, began: false }
            } else if let Some((_, seg, t, _, dist)) = path.nearest(p) {
                if dist > tol {
                    continue;
                }
                State::Reshape { id, si: 0, seg, t, start: p, began: false, spine: true }
            } else {
                continue;
            };
            if rank(candidate) > rank(target) {
                target = candidate;
            }
        }
        target
    }

    /// Only the handle that Anchor Point would actually edit gets the hover label. Avoid a full
    /// path hit-test when the pointer is not near any shown handle.
    pub(crate) fn hovered_handle(cx: &ToolContext, p: Point) -> Option<Point> {
        let point = cx.point_tol();
        let spines = crate::direct::selected_spines(cx);
        if hit_handle_over(cx, p, point, || anchor_owners(cx)).is_none()
            && !spines.iter().any(|(_, path)| Self::spine_handle(cx, path, p, point).is_some())
        {
            return None;
        }
        let (a, out) = match Self::press_target(cx, p) {
            State::Handle { id, si, ai, out, .. } => (drawn::anchor(cx.doc, id, si, ai)?, out),
            State::SpineHandle { id, ai, out, .. } => {
                (spines.iter().find(|(blend, _)| *blend == id)?.1.subpaths.first()?.anchors.get(ai).copied()?, out)
            }
            _ => return None,
        };
        Some(if out { a.h_out } else { a.h_in })
    }

    /// Unlike Direct Selection, Anchor Point has no remembered focus after a
    /// tool switch. Show the handles on selected blends so they stay editable.
    /// A spine of several points shows only those of the point being converted while the handles of
    /// several anchors are hidden.
    fn spine_overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        for (id, path) in crate::direct::selected_spines(cx) {
            let Some(sp) = path.subpaths.first() else { continue };
            let anchors = &sp.anchors;
            let one = !cx.handles_multiple && anchors.len() > 1;
            let converted = if one { self.converted_spine_point(id, anchors.len()) } else { None };
            let copy = if converted == Some(0) { self.closing_copy(sp) } else { None };
            let color = cx.doc.layer_color(id);
            for (_, a) in anchors.iter().enumerate().filter(|(ai, _)| !one || converted == Some(*ai) || copy == Some(*ai)) {
                for h in [a.h_in, a.h_out].into_iter().filter(|h| h.distance(a.p) > 1e-6) {
                    out.push(Overlay::Line { a: a.p, b: h, color, dashed: false });
                    out.push(Overlay::Handle { p: h, color });
                }
            }
        }
        out
    }

    /// The end of the spine `sp` that a drag on its first point shapes too: the first change to a
    /// closed spine opens it there, with a copy of the point at the end whose handles shape the
    /// closing segment. None while the two lie at one place, and before the drag has shaped them.
    fn closing_copy(&self, sp: &SubPath) -> Option<usize> {
        let opened = !sp.closed && self.spine_pin.as_ref().is_some_and(|pin| pin.displayed.closed);
        let apart = sp.anchors.first()?.p.distance(sp.anchors.last()?.p) > 1e-6;
        sp.anchors.len().checked_sub(1).filter(|_| self.space.shaped && opened && apart)
    }

    /// Where the point of blend `id`'s spine that a drag converts is among the `count` points shown:
    /// the first change to a replaced spine gives it a point at each key object, which numbers the
    /// ones after them anew.
    fn converted_spine_point(&self, id: NodeId, count: usize) -> Option<usize> {
        let State::SpineConvert { id: blend, ai, began: true, .. } = self.state else { return None };
        let pinned = self.spine_pin.as_ref().filter(|pin| pin.path.subpaths.first().is_some_and(|sp| sp.anchors.len() == count));
        (blend == id).then(|| pinned.map_or(ai, |pin| vectorcraft_doc::blend::pinned_anchor(ai, &pin.splits)))
    }

    /// How the first change to the spine of blend `id` numbers its points.
    fn spine_pin(cx: &ToolContext, id: NodeId) -> Option<vectorcraft_doc::blend::EditableSpine> {
        let vectorcraft_doc::NodeKind::Blend { children, spec } = &cx.doc.node(id)?.kind else { return None };
        vectorcraft_doc::blend::pin_spine_for_edit(children, spec)
    }

    /// The press on an anchor (or a selected blend's spine point) with Shift held moves it
    /// instead of converting it. Any other press is kept.
    fn moving(cx: &ToolContext, st: State) -> State {
        match st {
            State::Convert { id, si, ai, start, .. } => match Self::anchor_pos(cx, id, si, ai) {
                Some(from) => State::Move { id, si, ai, from, start, began: false },
                None => st,
            },
            State::SpineConvert { id, ai, start, .. } => {
                match crate::direct::spines(cx)
                    .into_iter()
                    .find(|(blend, _)| *blend == id)
                    .and_then(|(_, path)| path.subpaths.first()?.anchors.get(ai).map(|a| a.p))
                {
                    Some(from) => State::SpineMove { id, ai, from, start, began: false },
                    None => st,
                }
            }
            _ => st,
        }
    }

    /// Where the anchor whose handles are being shaped goes: where it was at the press, moved as far
    /// as held Space has moved it. None when no handles are being shaped or the anchor is gone.
    fn shaped_anchor(&self, cx: &ToolContext) -> Option<Point> {
        let from = match self.state {
            State::Convert { id, si, ai, .. } | State::Handle { id, si, ai, .. } => Self::began_anchor_pos(cx, id, si, ai),
            State::SpineConvert { id, ai, .. } | State::SpineHandle { id, ai, .. } => Self::spine_pos(cx, id, ai),
            _ => None,
        }?;
        Some(from + self.space.by)
    }

    /// `params` of a command that shapes the anchor's handles, with where the anchor goes first
    /// when Space has moved it.
    fn placed(&self, cx: &ToolContext, mut params: serde_json::Value) -> serde_json::Value {
        if self.space.by != Vec2::ZERO
            && let Some(at) = self.shaped_anchor(cx)
        {
            params["at"] = json!([at.x, at.y]);
        }
        params
    }

    /// Move the anchor whose handles are being shaped as far as the pointer went to `p` with Space
    /// held.
    fn space_move(&mut self, p: Point) {
        if !self.space.held {
            self.space.grab = self.space.snapped;
        }
        self.space.held = true;
        self.space.by += p - self.space.last;
        self.space.last = p;
        self.measure = Some((p, self.space.by.x, self.space.by.y));
        self.guides.clear();
    }

    /// The preview of the move held Space has made while the drag has not shaped the handles yet: the
    /// anchor moves with the ones it has. Once it has, the shaping previews carry the move
    /// ([`Self::placed`]).
    fn space_preview(&self, cx: &ToolContext) -> Option<Action> {
        let q = self.shaped_anchor(cx)?;
        match self.state {
            State::Convert { id, si, ai, .. } | State::Handle { id, si, ai, .. } => {
                let params = json!({"id": id.0, "subpath": si, "anchor": ai, "x": q.x, "y": q.y});
                Some(Action::Preview("path.moveAnchor".into(), drawn::on_canvas(cx, [id], params)))
            }
            State::SpineConvert { id, ai, .. } | State::SpineHandle { id, ai, .. } => {
                Some(Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": id.0, "anchor": ai, "x": q.x, "y": q.y})))
            }
            _ => None,
        }
    }

    /// Place the dragged path handle and update its snap guides.
    fn drag_handle(&mut self, cx: &ToolContext, key: (NodeId, usize, usize), p: Point, shift: bool) -> Point {
        self.guides.clear();
        if shift {
            self.space.grab = Vec2::ZERO;
            self.space.snapped = Vec2::ZERO;
            return Self::pulled_out(cx, p, true, || self.shaped_anchor(cx));
        }
        let grab = self.space.grab;
        if self.space.held || self.space.carried {
            return p + grab;
        }
        let (q, guides) = self.snap.snap(cx, key, p + grab, false);
        self.guides = guides;
        self.space.snapped = q - p;
        q
    }

    /// Track Space translation and return whether to preview handle shaping.
    fn update_shape_drag(&mut self, cx: &ToolContext, p: Point, space: bool) -> bool {
        if !matches!(self.state, State::Convert { .. } | State::Handle { .. } | State::SpineConvert { .. } | State::SpineHandle { .. }) {
            return true;
        }
        if space {
            self.space_move(p);
            return self.space.shaped;
        }
        let still = self.space.last == p;
        let carried = still && (self.space.held || self.space.carried);
        if self.space.held {
            let at = self.shaped_anchor(cx);
            self.snap.reset_at(at);
            self.measure = None;
        }
        let shaped = self.space.shaped || !still;
        self.space = SpaceMove { last: p, held: false, carried, shaped, ..self.space };
        shaped
    }

    /// Starts a move of an anchor or a spine point from where a command from outside the drag left it. Did one move it
    /// since the last preview?
    fn follow_moved_anchor(&mut self, cx: &ToolContext) -> bool {
        let now = match self.state {
            State::Move { id, si, ai, .. } => Self::began_anchor_pos(cx, id, si, ai),
            State::SpineMove { id, ai, .. } => Self::spine_pos(cx, id, ai),
            _ => None,
        };
        match (&mut self.state, now) {
            (State::Move { from, began: true, .. } | State::SpineMove { from, began: true, .. }, Some(now)) => std::mem::replace(from, now) != now,
            _ => false,
        }
    }

    fn anchor_drag(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        let mut out = vec![];
        let (began, far) = match self.state {
            State::Idle => return out,
            State::Convert { began, start, .. }
            | State::Move { began, start, .. }
            | State::SpineMove { began, start, .. }
            | State::Handle { began, start, .. }
            | State::SpineConvert { began, start, .. }
            | State::SpineHandle { began, start, .. }
            | State::Reshape { began, start, .. } => (began, p.distance(start) >= cx.tol(2.0)),
        };
        if !began {
            if !far {
                // Space pressed before the drag begins moves the anchor by the next move only.
                self.space.last = p;
                return out;
            }
            if let State::SpineConvert { id, .. } = self.state {
                self.spine_pin = Self::spine_pin(cx, id);
            }
            out.push(Action::Begin(
                match self.state {
                    State::Convert { .. } | State::SpineConvert { .. } => "Convert Anchor Point",
                    State::Move { .. } | State::SpineMove { .. } => "Move",
                    _ => "Reshape",
                }
                .into(),
            ));
            if let State::Convert { began, .. }
            | State::Move { began, .. }
            | State::SpineMove { began, .. }
            | State::Handle { began, .. }
            | State::SpineConvert { began, .. }
            | State::SpineHandle { began, .. }
            | State::Reshape { began, .. } = &mut self.state
            {
                *began = true;
            }
        }
        if !self.update_shape_drag(cx, p, ev.mods.space) {
            out.extend(self.space_preview(cx));
            return out;
        }
        self.follow_moved_anchor(cx);
        let preview = match self.state {
            State::Idle => return out,
            State::Convert { id, si, ai, .. } => {
                // Shift pressed once the drag is under way keeps the pulled-out handles at
                // 45° steps; Shift at the press moved the anchor instead (`moving`).
                let q = Self::pulled_out(cx, p, ev.mods.shift, || self.shaped_anchor(cx));
                let params = json!({"id": id.0, "subpath": si, "anchor": ai, "to": "smooth", "x": q.x, "y": q.y});
                Action::Preview("path.convertAnchor".into(), drawn::on_canvas(cx, [id], self.placed(cx, params)))
            }
            State::Move { id, si, ai, from, start, .. } => {
                let d = Self::move_delta(cx, start, p, ev.mods.shift);
                self.measure = Some((p, d.x, d.y));
                let q = from + d;
                let params = json!({"id": id.0, "subpath": si, "anchor": ai, "x": q.x, "y": q.y});
                Action::Preview("path.moveAnchor".into(), drawn::on_canvas(cx, [id], params))
            }
            State::SpineMove { id, ai, from, start, .. } => {
                let d = Self::move_delta(cx, start, p, ev.mods.shift);
                self.measure = Some((p, d.x, d.y));
                let q = from + d;
                Action::Preview("object.blend.spine.moveAnchor".into(), json!({"id": id.0, "anchor": ai, "x": q.x, "y": q.y}))
            }
            State::SpineConvert { id, ai, .. } => {
                let q = Self::pulled_out(cx, p, ev.mods.shift, || self.shaped_anchor(cx));
                let params = json!({"id": id.0, "anchor": ai, "to": "smooth", "x": q.x, "y": q.y});
                Action::Preview("object.blend.spine.convertAnchor".into(), self.placed(cx, params))
            }
            State::SpineHandle { id, ai, out, .. } => {
                let q = Self::pulled_out(cx, p, ev.mods.shift, || self.shaped_anchor(cx));
                let params = json!({"id": id.0, "anchor": ai, "handle": if out { "out" } else { "in" }, "x": q.x, "y": q.y});
                Action::Preview("object.blend.spine.moveAnchor".into(), self.placed(cx, self.handle_mode(params, ev.mods.alt)))
            }
            State::Handle { id, si, ai, out, .. } => {
                let q = self.drag_handle(cx, (id, si, ai), p, ev.mods.shift);
                let params = json!({"id": id.0, "subpath": si, "anchor": ai, "which": if out { "out" } else { "in" }, "x": q.x, "y": q.y});
                let params = self.placed(cx, self.handle_mode(params, ev.mods.alt));
                Action::Preview("path.setHandle".into(), drawn::on_canvas(cx, [id], params))
            }
            State::Reshape { id, seg, t, start, spine: true, .. } => Action::Preview(
                "object.blend.spine.reshapeSegment".into(),
                json!({"id": id.0, "segment": seg, "t": t, "dx": p.x - start.x, "dy": p.y - start.y, "perpendicular": ev.mods.shift}),
            ),
            State::Reshape { id, si, seg, t, start, .. } => {
                let d = p - start;
                let params = json!({"id": id.0, "subpath": si, "segment": seg, "t": t, "dx": d.x, "dy": d.y, "perpendicular": ev.mods.shift});
                Action::Preview("path.reshapeSegment".into(), drawn::on_canvas(cx, [id], params))
            }
        };
        out.push(preview);
        out
    }

    /// How far a Shift-dragged anchor has gone: Shift still held keeps it at 45° steps.
    fn move_delta(cx: &ToolContext, start: Point, p: Point, shift: bool) -> Vec2 {
        if shift { constrain_angle_from(p - start, 45.0, cx.constrain_angle) } else { p - start }
    }

    fn add(cx: &ToolContext, p: Point) -> Vec<Action> {
        hit_owner_segment(cx, p, cx.pick_tol()).map(insert_anchor).into_iter().collect()
    }

    fn delete(cx: &ToolContext, p: Point) -> Vec<Action> {
        hit_owner_anchor(cx, p, cx.point_tol()).map(remove_anchor).into_iter().collect()
    }
}

impl Tool for AnchorTool {
    fn id(&self) -> &'static str {
        self.id
    }
    fn busy(&self) -> bool {
        !matches!(self.state, State::Idle)
    }
    fn dragged_spine(&self) -> Option<NodeId> {
        self.state.held().filter(|held| held.began && held.spine).map(|held| held.id)
    }
    fn dragged_paths(&self) -> Vec<NodeId> {
        self.state.held().filter(|held| held.began && !held.spine).map(|held| held.id).into_iter().collect()
    }
    fn pressed_art(&self) -> Vec<NodeId> {
        self.state.held().filter(|held| !held.began).map(|held| held.id).into_iter().collect()
    }
    /// Escape during an Anchor Point drag (an anchor pulled into a smooth point or moved, a
    /// handle, a segment, a blend spine's point, handle or segment) cancels it: what it moved goes
    /// back and the release does nothing. Escape after a press that has not moved yet drops the
    /// press, so its release converts nothing.
    fn key(&mut self, _: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if self.id == "scissors" && (key == ToolKey::Escape || scissors_adds(mods)) {
            self.clear_scissors_snap();
        }
        if key != ToolKey::Escape || matches!(self.state, State::Idle) {
            return vec![];
        }
        let began = matches!(
            self.state,
            State::Convert { began: true, .. }
                | State::Move { began: true, .. }
                | State::SpineMove { began: true, .. }
                | State::Handle { began: true, .. }
                | State::SpineConvert { began: true, .. }
                | State::SpineHandle { began: true, .. }
                | State::Reshape { began: true, .. }
        );
        self.state = State::Idle;
        self.guides.clear();
        self.measure = None;
        self.space = SpaceMove::default();
        if began { vec![Action::Cancel] } else { vec![] }
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.handle_hover = None;
        let p = ev.pos;
        if self.id == "scissors" && scissors_adds(ev.mods) {
            self.clear_scissors_snap();
        }
        match (self.id, ev.kind) {
            ("addAnchor", PointerKind::Down) => {
                if ev.mods.alt {
                    Self::delete(cx, p)
                } else {
                    Self::add(cx, p)
                }
            }
            ("deleteAnchor", PointerKind::Down) => {
                if ev.mods.alt {
                    Self::add(cx, p)
                } else {
                    Self::delete(cx, p)
                }
            }
            ("scissors", PointerKind::Move) => {
                if !scissors_adds(ev.mods) {
                    let snapped = self.scissors_snap.hover(cx, p, &[], None);
                    let _ = self.resolve_scissors_snap(cx, p, snapped);
                }
                vec![]
            }
            ("scissors", PointerKind::Up) => {
                self.clear_scissors_snap();
                vec![]
            }
            ("scissors", PointerKind::Down) => self.scissors_press(cx, ev),
            ("anchorPoint", PointerKind::Move) => {
                self.update_handle_hover(cx, p);
                vec![]
            }
            ("anchorPoint", PointerKind::Down) => {
                self.space = SpaceMove { last: p, ..SpaceMove::default() };
                self.state = Self::press_target(cx, p);
                if ev.mods.shift {
                    self.state = Self::moving(cx, self.state);
                }
                self.spine_pin = None;
                if matches!(self.state, State::Handle { .. }) {
                    self.snap = HandleSnap::default();
                }
                vec![]
            }
            ("anchorPoint", PointerKind::Drag) => self.anchor_drag(cx, ev),
            ("anchorPoint", PointerKind::Up) => {
                // The last preview put the anchor where it was before a command moved it.
                let outdated = cx.interaction_doc.is_some() && self.follow_moved_anchor(cx);
                let last = if outdated { self.anchor_drag(cx, ev) } else { vec![] };
                self.guides.clear();
                self.measure = None;
                self.space = SpaceMove::default();
                let st = std::mem::replace(&mut self.state, State::Idle);
                match st {
                    State::Convert { began: true, .. }
                    | State::Move { began: true, .. }
                    | State::SpineMove { began: true, .. }
                    | State::Handle { began: true, .. }
                    | State::SpineConvert { began: true, .. }
                    | State::SpineHandle { began: true, .. }
                    | State::Reshape { began: true, .. } => last.into_iter().chain([Action::Commit]).collect(),
                    State::Convert { id, si, ai, began: false, .. } => {
                        let has_handles = cx
                            .doc
                            .node(id)
                            .and_then(|n| n.anchor_path())
                            .and_then(|pd| pd.subpaths.get(si)?.anchors.get(ai).copied())
                            .is_some_and(|a| a.has_in() || a.has_out());
                        if has_handles {
                            let params = json!({"id": id.0, "subpath": si, "anchor": ai, "to": "corner"});
                            vec![Action::Exec("path.convertAnchor".into(), drawn::on_canvas(cx, [id], params))]
                        } else {
                            vec![]
                        }
                    }
                    State::SpineConvert { id, ai, began: false, .. } => {
                        let has_handles = crate::direct::spines(cx)
                            .into_iter()
                            .find(|(blend, _)| *blend == id)
                            .and_then(|(_, path)| path.subpaths.first()?.anchors.get(ai).copied())
                            .is_some_and(|a| a.has_in() || a.has_out());
                        if has_handles {
                            vec![Action::Exec("object.blend.spine.convertAnchor".into(), json!({"id": id.0, "anchor": ai, "to": "corner"}))]
                        } else {
                            vec![]
                        }
                    }
                    State::SpineHandle { id, ai, out, began: false, .. } => {
                        let Some(a) = crate::direct::spines(cx)
                            .into_iter()
                            .find(|(blend, _)| *blend == id)
                            .and_then(|(_, path)| path.subpaths.first()?.anchors.get(ai).copied())
                        else {
                            return vec![];
                        };
                        vec![Action::Exec(
                            "object.blend.spine.moveAnchor".into(),
                            json!({"id": id.0, "anchor": ai, "handle": if out { "out" } else { "in" }, "x": a.p.x, "y": a.p.y, "independent": true}),
                        )]
                    }
                    State::Handle { id, si, ai, out, began: false, .. } => {
                        let Some(a) = drawn::anchor(cx.doc, id, si, ai) else { return vec![] };
                        let which = if out { "out" } else { "in" };
                        let params = json!({"id": id.0, "subpath": si, "anchor": ai, "which": which, "x": a.p.x, "y": a.p.y, "independent": true});
                        vec![Action::Exec("path.setHandle".into(), drawn::on_canvas(cx, [id], params))]
                    }
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.handle_hover = None;
        self.clear_scissors_snap();
    }
    /// The path that a Scissors click at `p` cuts. None where it cuts none, while Alt adds an anchor, and
    /// after the selection tolerance or the anchor size changed, until the pointer moves.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<HoverTarget> {
        let same_reach = self.scissors_hover.as_ref().is_some_and(|hover| hover.same_reach(cx));
        if self.id != "scissors" || scissors_adds(mods) || !same_reach {
            return None;
        }
        self.scissors_object.at(cx, p).map(HoverTarget::object)
    }
    fn wants_rehover(&self) -> bool {
        self.id == "scissors" && self.scissors_hover.is_some()
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.handle_hover = None;
        self.clear_scissors_snap();
        self.measure = None;
        self.space = SpaceMove::default();
        let st = std::mem::replace(&mut self.state, State::Idle);
        match st {
            State::Convert { began: true, .. }
            | State::Move { began: true, .. }
            | State::SpineMove { began: true, .. }
            | State::Handle { began: true, .. }
            | State::SpineConvert { began: true, .. }
            | State::SpineHandle { began: true, .. }
            | State::Reshape { began: true, .. } => vec![Action::Commit],
            _ => vec![],
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = if self.id == "anchorPoint" { self.spine_overlays(cx) } else { vec![] };
        if self.id != "scissors" {
            // These tools edit selected type on a path's path, whose anchors the canvas leaves out.
            out.extend(crate::direct::type_path_overlays(cx));
        }
        if let State::Convert { id, si, ai, began: true, .. } = self.state {
            crate::direct::show_shaped_handles(&mut out, cx, id, si, ai);
        }
        if matches!(self.state, State::Handle { .. }) {
            out.extend(self.guides.iter().cloned());
        }
        if matches!(self.state, State::Idle)
            && let Some(label) = self.handle_hover.and_then(|hover| hover.label(cx))
        {
            out.push(label);
        }
        if self.id == "scissors"
            && let Some(h) = self.current_scissors_hover(cx)
        {
            // Selection priority can change without changing DrawSnap's geometry key.
            let (p, cut, _) = Self::scissors_target(cx, h.raw, h.shared);
            if p == h.snapped {
                out.extend_from_slice(self.scissors_snap.guides());
            }
            if let Some(p) = cut.and_then(|cut| cut.point(cx)) {
                // The point the click would cut keeps its hollow mark.
                out.push(Overlay::Anchor { p, color: FEEDBACK, filled: false, size: 7.0 });
            } else if cx.highlight_nearest_scissors_cut {
                // With the preference on, the nearest point that could be cut is highlighted
                // with a solid mark instead — unless a hit within the click's reach is one
                // the click is refused (an open path's end), which marks nothing.
                let refused =
                    cut.is_some_and(|cut| cut.point(cx).is_none()) || Self::scissors_cut(cx, h.raw, &[]).is_some_and(|cut| cut.point(cx).is_none());
                if !refused {
                    // The search runs once per hover state; redraws reuse its result.
                    let key = NearestKey::of(cx, h.raw);
                    let mut cache = self.scissors_nearest_cache.borrow_mut();
                    let point = match *cache {
                        Some((kept, point)) if kept == key => point,
                        _ => {
                            let point = scissors_nearest_point(cx, h.raw);
                            *cache = Some((key, point));
                            point
                        }
                    };
                    if let Some(p) = point {
                        out.push(Overlay::Anchor { p, color: FEEDBACK, filled: true, size: 7.0 });
                    }
                }
            }
        }
        if cx.measurement_labels
            && let Some((p, dx, dy)) = self.measure
        {
            out.push(Overlay::Measure { p, text: cx.offset_label(dx, dy) });
        }
        out
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        match self.id {
            "addAnchor" if !m.alt => Cursor::PenAdd,
            "addAnchor" => Cursor::PenDelete,
            "deleteAnchor" if !m.alt => Cursor::PenDelete,
            "deleteAnchor" => Cursor::PenAdd,
            "scissors" if scissors_adds(m) => Cursor::PenAdd,
            "scissors" => {
                let cut = self.current_scissors_hover(cx).filter(|h| h.raw == p).map_or_else(
                    || {
                        let snapped = self.scissors_cursor_snap.borrow_mut().press(cx, p, &[], None);
                        Self::scissors_target(cx, p, snapped).1
                    },
                    |h| Self::scissors_target(cx, h.raw, h.shared).1,
                );
                if cut.and_then(|cut| cut.point(cx)).is_some() { Cursor::Scissors } else { Cursor::ScissorsNotAllowed }
            }
            _ => match self.state {
                State::Reshape { .. } => Cursor::ReshapeSegment,
                // A Shift-drag moving an anchor shows the filled arrow, as Direct Selection's does.
                State::Move { began: true, .. } | State::SpineMove { began: true, .. } => Cursor::Arrow,
                State::Move { .. } | State::SpineMove { .. } => Cursor::AnchorPoint,
                State::Idle => press_cursor(cx, p),
                _ if self.space.held => Cursor::Arrow,
                State::Convert { .. } | State::Handle { .. } | State::SpineConvert { .. } | State::SpineHandle { .. } => Cursor::AnchorPoint,
            },
        }
    }
}

/// Whether `mods` temporarily switches the Scissors tool to Add Anchor Point: Alt does, and Shift+Alt
/// cuts the path and its width profile instead.
fn scissors_adds(mods: Mods) -> bool {
    mods.alt && !mods.shift
}

/// The Anchor Point tool's cursor for a press at `p`: the Reshape Segment cursor where it takes a
/// segment (a path's or a selected blend's spine's), else its caret. Handles and anchors win
/// over the segments through them, as the press has it.
pub(crate) fn press_cursor(cx: &ToolContext, p: Point) -> Cursor {
    if matches!(AnchorTool::press_target(cx, p), State::Reshape { .. }) { Cursor::ReshapeSegment } else { Cursor::AnchorPoint }
}

#[cfg(test)]
mod tests;
