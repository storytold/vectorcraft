//! The Pen tool (P).
//!
//! Click adds a corner anchor; click-drag adds a smooth anchor with symmetric handles (Alt breaks
//! them: the incoming handle stays where it was when Alt went down and only the outgoing one
//! follows the pointer; Cmd/Ctrl pressed during the drag keeps the incoming handle too, and only the
//! length of the outgoing one follows the pointer, in line with it ([`PulledHandles`]); Space held
//! moves the anchor, handles and all); Shift constrains to 45°.
//! A press on the first anchor closes the path, the drag shaping the closing curve: the anchor's
//! incoming handle mirrors the pointer (a click leaves it retracted and the anchor a corner, so the
//! closing segment comes in straight). Its outgoing handle stays where it is on a corner, so the first segment keeps its
//! shape, and on a smooth anchor turns to stay in line at its own length; Alt makes the anchor a
//! corner, leaving the outgoing handle where it was when Alt went down; Space held moves the
//! anchor, handles and all. Clicking the
//! last one retracts its outgoing handle, so the next segment leaves it as a corner; dragging from
//! it pulls a new one out on its own.
//! Alt held over a handle end, an anchor or a segment of a selected path (the one being drawn too)
//! works as the Anchor Point tool: dragging a handle moves it alone, clicking a smooth anchor makes
//! it a corner, dragging an anchor pulls out new symmetric handles and dragging a segment reshapes
//! it. Cmd held at a press lends the selection tool used last for a drag (the engine's
//! `Session::pointer`); the path being drawn goes on afterwards while it stays selected.
//! Enter/Esc (or switching tools) ends the path. Clicking an end of an open path continues it
//! (selecting it); while drawing, clicking an end of another open path joins the two into one
//! (#776). The rubber-band preview shows the next segment (Enable Rubber Band for Pen Tool). Auto Add/Delete: between paths, a click on a
//! segment of a selected path adds an anchor there and a click on one of its anchors deletes it
//! (Shift held or General → Disable Auto Add/Delete starts a new path instead). On a selected
//! blend's spine a click adds a point (on a point no key object sits on: deletes it).
//! The pointer shows the new-path asterisk where a click starts a new path. While a path is being
//! drawn it shows no badge, except where a click closes the path, joins another open path or
//! converts an anchor.
//! Each anchor placed snaps to Smart Guides ([`DrawSnap`]): onto the anchors, centres and paths of
//! the other art and of the path being drawn, into line with them, onto the construction guides
//! through the last anchor; with Shift held it slides along its 45° step into line. Hovering shows
//! where the next one would go.
//! While a drag pulls a handle out, the Info panel shows it from the anchor to the handle's end.

use std::collections::HashSet;

use craft_geom::{Anchor, BezPath, Point, Vec2};
use serde_json::json;
use vectorcraft_doc::hit::{HitOptions, ancestor_clips_show_anchor, click_reaches, hit_test_hiding_art, hit_test_passing, still_hides, walk_drawn};
use vectorcraft_doc::{AnchorRef, Node, NodeId, NodeKind, Selection};

use crate::direct::{Masks, above, hit_handle_over, paint_order};
use crate::draw2::{AnchorTool, editable_anchor_owners, shown_anchor_owners, shown_paths};
use crate::drawn::on_canvas;
use crate::guides::{DrawSnap, Leave};
use crate::select::past_mark;
use crate::{Action, Cursor, DrawingSelection, HoverTarget, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Default)]
pub struct PenTool {
    /// A path is being drawn...
    drawing: bool,
    /// ...this one, once the engine made it: another path selected meanwhile isn't drawn on.
    path: Option<NodeId>,
    /// The subpath of `path` being drawn or continued.
    subpath: Option<usize>,
    /// The anchor a press placed, while the drag shapes its handles.
    drag: Option<Place>,
    hover: Option<Point>,
    /// The pointer at the last hover before snapping: a press picks anchors there first.
    hover_raw: Option<Point>,
    /// The handle the Alt-borrowed Anchor Point tool would edit in the current view and revision.
    handle_hover: Option<crate::guides::HandleHover>,
    /// The modifiers at the last hover: with Alt a press may go to the Anchor Point tool.
    hover_mods: Mods,
    /// The handles of the anchor being placed, as the drag shapes them.
    pulled: PulledHandles,
    /// The first anchor, as it was when a press on it began closing the path, and its outgoing
    /// handle as the closing drag last left it: Alt pressed mid-drag keeps the handle there.
    first: Option<(Anchor, Point)>,
    /// The pointer at the last button-down or drag: Space held moves the anchor as far as it moves.
    last: Point,
    /// Where the button went down: the drag threshold is measured from it.
    pressed: Point,
    /// The pointer has moved past the drag threshold since the press: a press released inside it
    /// is a click, so the anchor stays a corner without handles.
    dragged: bool,
    /// The handle a drag past the threshold is pulling out, from the anchor it shapes to the
    /// handle's end as last previewed (the outgoing handle, or the incoming one of the first
    /// anchor closing the path): what the Info panel shows ([`Tool::readout`]).
    vector: Option<Vec2>,
    /// The last anchor of the path being drawn, while a click retracts its outgoing handle or a
    /// drag pulls a new one out: (path, subpath, anchor, its position).
    handle: Option<(NodeId, usize, usize, Point)>,
    /// The Anchor Point tool, while an Alt gesture on a selected path's handle or anchor lasts.
    convert: Option<AnchorTool>,
    /// Smart Guides for the anchors placed (and the pointer hovering).
    snap: DrawSnap,
    /// What was selected when the press that started the new path being drawn came, selected again
    /// when the path is finished while Select Newly Drawn Objects is off
    /// ([`crate::reselect_after_drawing`]). None while a path is continued.
    before: Option<DrawingSelection>,
    /// The selection when the closing press came, before the preview clears the Layers target.
    closing_selection: Option<Selection>,
}

/// Screen pixels the pointer must move after a press before it shapes handles instead of clicking.
const DRAG_THRESHOLD: f64 = 3.0;

/// An anchor being placed, as the press decided: where it is, the path it goes on (none: the
/// first anchor of a new path) and whether it closes that path (the press was on its first
/// anchor). The drag only shapes its handles, whatever the path looks like meanwhile: a closing
/// preview leaves the path closed, so no longer one the pen draws on. `moved`: Space held has
/// moved the anchor from where the press found it.
#[derive(Clone, Copy)]
struct Place {
    at: Point,
    path: Option<NodeId>,
    subpath: Option<usize>,
    closing: bool,
    moved: bool,
}

/// The handles of an anchor being placed, as the drag that pulls them out shapes them, for the Pen
/// and the Smart Pen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PulledHandles {
    /// The incoming handle, as last previewed.
    pub(crate) incoming: Point,
    /// While Cmd/Ctrl is held: whether the incoming handle was out when it went down, so that it
    /// stays as it was.
    keeps: Option<bool>,
}

impl PulledHandles {
    /// The handles of an anchor just pressed at `at`: none yet.
    pub(crate) fn at(at: Point) -> Self {
        Self { incoming: at, keeps: None }
    }

    /// Move the handles with their anchor (Space held).
    pub(crate) fn translate(&mut self, d: Vec2) {
        self.incoming += d;
    }

    /// Cmd/Ctrl was let go: the next drag with it held keeps the incoming handle as it is then, also
    /// when no drag came in between.
    pub(crate) fn release_cmd(&mut self) {
        self.keeps = None;
    }

    /// Shape the handles of the anchor at `anchor` with the pointer at `pos`, or at `turned` once
    /// Shift has turned it to a 45° step → the outgoing handle.
    ///
    /// Without a modifier the two mirror each other. Alt keeps the incoming handle, and the outgoing
    /// one follows the pointer. Cmd/Ctrl (without Alt) keeps the incoming handle as it was when the key
    /// went down, and the outgoing one stays in line with it at the length the pointer gives along that
    /// line, retracted while the pointer is on the incoming side. Shift has no effect on that length.
    /// With no incoming handle out when the key went down, there is no line to keep: the two go on
    /// mirroring each other until it is pressed again, also once Alt was held along with it.
    pub(crate) fn drag(&mut self, anchor: Point, pos: Point, turned: Point, mods: Mods) -> Point {
        if !mods.cmd {
            self.release_cmd();
        }
        if mods.alt {
            return turned;
        }
        let line = anchor - self.incoming;
        let len = line.x.hypot(line.y);
        if mods.cmd && *self.keeps.get_or_insert(len > 1e-9) {
            let dir = line / len;
            return anchor + dir * (pos - anchor).dot(dir).max(0.0);
        }
        self.incoming = anchor - (turned - anchor);
        turned
    }
}

/// The open path the pen is extending: the single selected open path, or the single open path of a
/// single selected compound path.
pub(crate) fn active_path(cx: &ToolContext) -> Option<(NodeId, usize, Point, Point, Point)> {
    if cx.selection.objects.len() != 1 {
        return None;
    }
    let id = cx.selection.objects.first().copied()?;
    let n = cx.doc.node(id)?;
    let path_node = match &n.kind {
        NodeKind::Path { .. } => Some(n),
        NodeKind::Compound { children, .. } => {
            let mut open = children.iter().filter(|c| c.path_data().is_some_and(|pd| pd.subpaths.iter().any(|sp| !sp.closed)));
            let only = open.next()?;
            if open.next().is_some() { None } else { Some(only.as_ref()) }
        }
        _ => None,
    }?;
    let path = path_node.path_data()?;
    let mut open_subs = path.subpaths.iter().enumerate().filter(|(_, s)| !s.closed);
    let (si, _) = open_subs.next()?;
    if open_subs.next().is_some() {
        return None;
    }
    let sp = crate::drawn::subpath(cx.doc, path_node.id, si)?;
    let first = sp.anchors.first()?.p;
    let last = sp.anchors.last()?;
    Some((path_node.id, si, first, last.p, last.h_out))
}

/// An end of an open subpath (path, subpath, whether it is the first anchor) and its distance.
type PathEndAt = ((NodeId, usize, bool), f64);

/// The end of an open subpath of the editable path `id` nearest to `p`, within `tol`, and its distance. An
/// end that `masks` hide is passed over. Where a subpath's two ends are equally near, its last one wins.
fn endpoint_on(masks: &Masks, id: NodeId, p: Point, tol: f64) -> Option<PathEndAt> {
    let cx = masks.cx;
    if !cx.doc.is_editable(id) || cx.doc.node(id).is_some_and(|n| matches!(&n.kind, NodeKind::Path { guide: true, .. })) {
        return None;
    }
    let pd = crate::drawn::path(cx.doc, id)?;
    let shows = masks.show(id);
    let mut best: Option<((NodeId, usize, bool), f64)> = None;
    for (si, sp) in pd.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed) {
        for (end, at_first) in [(sp.anchors.last(), false), (sp.anchors.first(), true)] {
            let Some(at) = end.map(|a| a.p) else { continue };
            let dist = p.distance(at);
            if dist <= tol && best.is_none_or(|(_, d)| dist < d) && shows(at) {
                best = Some(((id, si, at_first), dist));
            }
        }
    }
    best
}

/// The object a press of the Quick Pen or Curvature tool acts on where it shows `cursor`: the path that
/// it `continues`, or for a new point the object it is `snapped` to. None for any other press.
pub(crate) fn placed_or_continued(cursor: Cursor, snapped: Option<HoverTarget>, continues: impl FnOnce() -> Option<NodeId>) -> Option<HoverTarget> {
    match cursor {
        Cursor::PenContinue => continues().map(HoverTarget::object),
        Cursor::QuickPen | Cursor::Curvature => snapped,
        _ => None,
    }
}

/// An end of an open path (any editable path, including inside groups and compound paths, not `except`)
/// under `p`, within `tol`: the path the Pen continues or, with the subpath being drawn as `except`, joins to
/// ([`end_to_join`]), and whether it's the path's first anchor. An end that a clipping mask hides is passed
/// over ([`Masks`]).
pub(crate) fn open_end_at(cx: &ToolContext, p: Point, tol: f64, except: Option<(NodeId, usize)>) -> Option<(NodeId, usize, bool)> {
    open_end_where(cx, p, tol, except, &|_| true)
}

/// [`open_end_at`] among the paths that `takes` allows: one it refuses does not hide the end of another at
/// the same place.
pub(crate) fn open_end_where(
    cx: &ToolContext,
    p: Point,
    tol: f64,
    except: Option<(NodeId, usize)>,
    takes: &dyn Fn(NodeId) -> bool,
) -> Option<(NodeId, usize, bool)> {
    if let Some(drawn) = except {
        return end_to_join(cx, p, tol, drawn, takes);
    }
    let masks = Masks::new(cx);
    let nearest = |ids: &[NodeId]| {
        let ends = ids.iter().filter_map(|id| endpoint_on(&masks, *id, p, tol));
        ends.fold(None, |best: Option<PathEndAt>, end| if best.is_some_and(|(_, d)| d <= end.1) { best } else { Some(end) })
    };
    // 1. Shown paths (anchors visible because object, group, or compound path is selected).
    let shown: Vec<NodeId> = shown_paths(cx).into_iter().filter(|id| takes(*id)).collect();
    if let Some((end, _)) = nearest(&shown) {
        return Some(end);
    }
    // 2. Hit-tested object (clicked directly on an unselected path, group, or compound path), or the one below
    // it when its end here is of a path that is not taken. A blend is hit all over its box once its keys are
    // passed over, so the one that holds such a path is passed over with it.
    let mut passed: Vec<NodeId> = vec![];
    loop {
        let leaf = hit_test_passing(cx.doc, p, cx.hit_options(), &|id| passed.contains(&id))?.leaf;
        if passed.contains(&leaf) || !cx.doc.is_editable(leaf) {
            return None;
        }
        if passed.iter().any(|id| cx.doc.ancestry(*id).is_some_and(|held_by| held_by.contains(&leaf))) {
            passed.push(leaf);
            continue;
        }
        let ids: Vec<NodeId> = match cx.doc.node(leaf).map(|n| &n.kind) {
            Some(NodeKind::Compound { children, .. }) => children.iter().map(|c| c.id).collect(),
            _ => vec![leaf],
        };
        let (taken, refused): (Vec<NodeId>, Vec<NodeId>) = ids.into_iter().partition(|id| takes(*id));
        if let Some((end, _)) = nearest(&taken) {
            return Some(end);
        }
        nearest(&refused)?;
        passed.push(leaf);
    }
}

/// The end of an open path that the subpath `drawn` joins at `p`: the nearest within `tol` that a click
/// there reaches and that nothing hides, whatever lies above its path. An end of a path that shows its
/// anchors ([`shown_paths`]) needs no click on it, and art above does not hide it, but the clipping mask of a
/// selected group does ([`Masks`]). One of another member of the compound path being drawn on needs no click
/// on it. The clipping path of a group or layer is not joined, nor a path that `takes` refuses. Where two are equally near,
/// a shown path comes first, then the one drawn on top ([`paint_order`]).
///
/// An end is hidden where a clipping mask that holds its path cuts it off, or where art above the path
/// covers it ([`hit_test_hiding_art`]), locked art included. Strokes do not cover: an end often lies on a
/// line that crosses it. Nor does art with an opacity below 100%, a blend mode other than Normal or an
/// opacity mask, which shows the end, except in a knockout group that holds the end too. A gradient with a
/// stop or a point below 100% opacity never covers, nor does an image without pixels to show. A template
/// layer covers while the view shows it, whatever its Preview. The path being drawn and its compound path do
/// not count, nor does art outside the isolated object or the pattern being edited. Outline view hides nothing.
fn end_to_join(cx: &ToolContext, p: Point, tol: f64, drawn: (NodeId, usize), takes: &dyn Fn(NodeId) -> bool) -> Option<(NodeId, usize, bool)> {
    let scope = cx.isolation.or_else(|| cx.doc.pattern_edit.as_ref().map(|edit| edit.layer));
    let open = |n: &Node| matches!(&n.kind, NodeKind::Path { path, guide: false, .. } if path.subpaths.iter().any(|sp| !sp.closed));
    // Each end with its distance, where it is drawn and where a blend that moves its path stores it.
    let mut ends = vec![];
    walk_drawn(cx.doc, scope, open, |n, at_drawn, moved| {
        for (si, sp) in at_drawn.path_data().into_iter().flat_map(|pd| pd.subpaths.iter().enumerate().rev()) {
            if sp.closed || (n.id, si) == drawn {
                continue;
            }
            for (anchor, first) in [(sp.anchors.first(), true), (sp.anchors.last(), false)] {
                if let Some((at, d)) = anchor.map(|a| (a.p, p.distance(a.p))).filter(|(_, d)| *d <= tol) {
                    ends.push((d, at, moved.inverse() * at, (n.id, si, first)));
                }
            }
        }
    });
    // The usual hover, with no other end near, needs no hit test.
    if ends.is_empty() {
        return None;
    }
    let shown: HashSet<NodeId> = shown_paths(cx).into_iter().collect();
    // Ends at one place in the paint order (of one path) keep the order of the walk, the last first.
    // The tiers of an Intertwine group are stored with its members, so they are looked up where the end is.
    // Distances are compared in steps of 1e-6, so rounding in a turned path's points decides nothing.
    let mut ends: Vec<_> = ends
        .into_iter()
        .rev()
        .map(|(d, at, stored, end)| ((d / 1e-6).round(), shown.contains(&end.0), paint_order(cx.doc, stored, end.0), at, stored, end))
        .collect();
    ends.sort_by(|(d, on, order, ..), (e, other_on, other, ..)| d.total_cmp(e).then_with(|| other_on.cmp(on)).then_with(|| other.cmp(order)));

    let editable = cx.doc.editable();
    let compound = |id: NodeId| cx.doc.parent_of(id).filter(|up| matches!(cx.doc.node(*up).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
    let around = compound(drawn.0);
    let holders = scope.and_then(|id| cx.doc.ancestry(id)).unwrap_or_default();
    let passed = |id: NodeId| id == drawn.0 || Some(id) == around || !holders.contains(&id) && !crate::in_isolation(cx.doc, scope, id);
    let opt = HitOptions { hide_templates: cx.hide_templates, ..cx.hit_options() };
    // The art that covered the ends looked at so far, and the art on top at the last one, for the paths of
    // its container. Ends this near each other mostly share their cover, so many of them take few hit tests.
    let mut covers: Vec<NodeId> = vec![];
    let mut top: Option<(Point, Option<NodeId>, Option<NodeId>)> = None;
    let mut hidden = |id: NodeId, at: Point, stored: Point| {
        if cx.outline {
            return false;
        }
        if !ancestor_clips_show_anchor(cx.doc, id, at, opt)
            || covers.iter().any(|c| above(cx, stored, *c, id) && still_hides(cx.doc, *c, id, at, opt))
        {
            return true;
        }
        let holder = cx.doc.parent_of(id);
        let cover = match top {
            Some((q, up, cover)) if q == at && up == holder => cover,
            _ => hit_test_hiding_art(cx.doc, id, at, opt, &passed).map(|h| h.leaf),
        };
        top = Some((at, holder, cover));
        let over = cover.filter(|cover| above(cx, stored, *cover, id));
        covers.extend(over.filter(|cover| !covers.contains(cover)));
        over.is_some()
    };
    let masks = Masks::new(cx);
    let found = ends.into_iter().find(|&(.., at, stored, (id, ..))| {
        let whole = compound(id);
        // A join removes the path it takes, and a group without its clipping path would clip to other art.
        if cx.doc.join_takes_clipping_path(drawn.0, id) || !editable(id) || !takes(id) {
            return false;
        }
        if shown.contains(&id) {
            return masks.show(id)(at);
        }
        !hidden(id, at, stored) && (whole.is_some() && whole == around || click_reaches(cx.doc, whole.unwrap_or(id), p, opt))
    });
    found.map(|(.., end)| end)
}

/// The last anchor of `id`'s subpath: (subpath, anchor).
fn last_anchor(cx: &ToolContext, id: NodeId, subpath: Option<usize>) -> Option<(usize, usize)> {
    let pd = cx.doc.node(id)?.path_data()?;
    let si = match subpath {
        Some(si) if si < pd.subpaths.len() => si,
        _ => pd.subpaths.len().checked_sub(1)?,
    };
    let ai = pd.subpaths.get(si)?.anchors.len().checked_sub(1)?;
    Some((si, ai))
}

/// The anchor a drag is adding to `id`'s subpath. None while the preview that adds it is not applied
/// (Real-time Drawing and Editing off, or an edit refused): the last anchor is then the one the new
/// segment starts from, as the document held it when the drag began.
pub(crate) fn placed_anchor(cx: &ToolContext, id: NodeId, subpath: Option<usize>) -> Option<(NodeId, usize, usize)> {
    let (si, ai) = last_anchor(cx, id, subpath)?;
    let before = cx.interaction_doc?.node(id)?.path_data()?.subpaths.get(si)?;
    (ai >= before.anchors.len()).then_some((id, si, ai))
}

/// Return the endpoint if the Pen selected it when appending an anchor.
fn appended_anchor(cx: &ToolContext, id: NodeId, subpath: Option<usize>) -> Option<AnchorRef> {
    let (path, anchor) = cx.selection.pen_endpoint.0?;
    (path == id && Some(anchor) == last_anchor(cx, id, subpath)).then_some(anchor)
}

/// The action that keeps the selection whole while clearing the automatic endpoint pick the Pen
/// left on the path it drew. None when no automatic pick is there, or explicit anchors or segments
/// were picked.
fn clear_pen_endpoint_pick(cx: &ToolContext) -> Option<Action> {
    let (path, anchor) = cx.selection.pen_endpoint.0?;
    let picks = cx.selection.anchors.get(&path)?;
    if cx.selection.anchors.len() != 1 || picks.len() != 1 || !picks.contains(&anchor) || !cx.selection.segments.is_empty() {
        return None;
    }
    let whole = cx.selection.objects.as_slice() == [path]
        || cx.doc.parent_of(path).is_some_and(|parent| {
            cx.selection.objects.as_slice() == [parent] && cx.doc.node(parent).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
        });
    whole.then(|| Action::Exec("select.set".into(), json!({"ids": crate::json_ids(&cx.selection.objects)})))
}

fn reselect_after_close(cx: &ToolContext, before: DrawingSelection, id: NodeId, subpath: Option<usize>, at_press: &Selection) -> Option<Action> {
    let path = cx.doc.node(id)?.path_data()?;
    let closing = subpath.and_then(|si| path.subpaths.get(si)).or_else(|| path.subpaths.last())?;
    let mut expected = at_press.clone();
    if closing.closed {
        // The live close preview selects the path or its compound path whole.
        let top = cx.doc.parent_of(id).filter(|p| matches!(cx.doc.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))).unwrap_or(id);
        expected.set([top]);
    }
    if *cx.selection != expected || cx.selection.pen_endpoint.0 != expected.pen_endpoint.0 {
        return None;
    }
    let at_press = ToolContext { selection: at_press, ..*cx };
    crate::reselect_after_drawing(&at_press, before, id, appended_anchor(&at_press, id, subpath))
}

/// Alt held over a handle end, an anchor or a segment of a selected path (or of one inside a
/// selected group or compound path, whose anchors show too): the Anchor Point tool's gesture,
/// within its tolerance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endpoint {
    First,
    Last,
}
/// Pick the closest eligible endpoint at `p`. The caller supplies the historical
/// tie choice: closing prefers the first end, resuming prefers the last. A one-anchor path has
/// no eligible closing end.
fn pick_endpoint(first: Option<Point>, last: Point, p: Point, tol: f64, tie: Endpoint) -> Option<Endpoint> {
    let first_distance = first.map(|a| p.distance(a)).filter(|d| *d <= tol);
    let last_distance = p.distance(last);
    let last_distance = (last_distance <= tol).then_some(last_distance);
    match (first_distance, last_distance) {
        (Some(f), Some(l)) if f < l => Some(Endpoint::First),
        (Some(f), Some(l)) if l < f => Some(Endpoint::Last),
        (Some(_), Some(_)) => Some(tie),
        (Some(_), None) => Some(Endpoint::First),
        (None, Some(_)) => Some(Endpoint::Last),
        (None, None) => None,
    }
}
/// Alt held over a handle end, an anchor or a segment of a selected path, or of selected type on a
/// path's path: the Anchor Point tool's gesture, within its tolerance.
fn alt_converts(cx: &ToolContext, p: Point, m: Mods) -> bool {
    let point = cx.point_tol();
    m.alt
        && (hit_handle_over(cx, p, point, || shown_anchor_owners(cx)).is_some()
            || crate::draw2::anchor_in(cx, shown_anchor_owners(cx), p, point).is_some()
            || crate::draw2::segment_in(cx, shown_anchor_owners(cx), p, cx.pick_tol()).is_some())
}

/// The cursor where [`alt_converts`]: Alt lends the Anchor Point tool, so its caret over a handle
/// end or an anchor, the Reshape Segment cursor over a segment.
fn alt_cursor(cx: &ToolContext, p: Point) -> Cursor {
    let point = cx.point_tol();
    if hit_handle_over(cx, p, point, || shown_anchor_owners(cx)).is_some() || crate::draw2::anchor_in(cx, shown_anchor_owners(cx), p, point).is_some()
    {
        Cursor::AnchorPoint
    } else {
        Cursor::ReshapeSegment
    }
}

/// Preview the outgoing handle of anchor `ai` of subpath `si` at `h`, the incoming one left alone.
fn set_out_handle(cx: &ToolContext, id: NodeId, si: usize, ai: usize, h: Point) -> Action {
    let params = json!({"id": id.0, "subpath": si, "anchor": ai, "which": "out", "x": h.x, "y": h.y, "independent": true});
    Action::Preview("path.setHandle".into(), on_canvas(cx, [id], params))
}

impl Tool for PenTool {
    fn id(&self) -> &'static str {
        "pen"
    }
    fn busy(&self) -> bool {
        self.drag.is_some() || self.handle.is_some() || self.convert.is_some()
    }
    /// A path being drawn: Escape ends it.
    fn ends_on_escape(&self, cx: &ToolContext) -> bool {
        self.active(cx).is_some()
    }
    /// The handle a drag is pulling out of the anchor it shapes: the outgoing handle of a new or
    /// added anchor or of the last anchor, or the incoming handle of the first anchor closing the
    /// path. None for a click, a hover or an Alt gesture.
    fn readout(&self, _cx: &ToolContext) -> Option<crate::Readout> {
        self.vector.filter(|_| self.dragged && (self.drag.is_some() || self.handle.is_some())).map(crate::Readout::drag)
    }
    fn pointer_cmd_released(&mut self) {
        self.pulled.release_cmd();
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.handle_hover = None;
        let tol = cx.tol(5.0).max(cx.point_tol());
        // A live preview selects the new path before release.
        if self.drawing
            && self.path.is_none()
            && let Some(a) = active_path(cx)
            && self.is_new_path(cx, a.0)
        {
            self.path = Some(a.0);
            self.subpath = Some(a.1);
        }
        let active = self.active(cx);
        if self.drawing && active.is_none() && ev.kind == PointerKind::Down {
            self.stop();
            self.before = None;
        }
        // The path being drawn moves its bounds as it grows: only its anchors and segments pull.
        let drawn = active.map(|a| a.0);

        let from = active.map(|(_, _, _, last, handle)| {
            let leave = Leave::segment(cx, last, ev.mods.shift);
            if handle == last { leave } else { leave.without_contact() }
        });

        let p = match ev.kind {
            PointerKind::Move => self.snap.hover(cx, ev.pos, drawn.as_slice(), from.as_ref()),
            PointerKind::Down => self.snap.press(cx, ev.pos, drawn.as_slice(), from.as_ref()),
            _ => ev.pos,
        };
        // A press on an anchor takes it, not the whole pixel beside it.
        if matches!(ev.kind, PointerKind::Move | PointerKind::Down)
            && cx.smart_guides
            && cx.snaps_to_pixel(PixelOp::Drawing)
            && let Some(at) = anchor_under(cx, active, (ev.pos, p), ev.mods, tol)
        {
            self.snap.label(at, "anchor");
        }
        match ev.kind {
            PointerKind::Move => {
                self.hover = Some(p);
                self.hover_raw = Some(ev.pos);
                self.hover_mods = ev.mods;
                self.update_handle_hover(cx, ev, active, tol);
                vec![]
            }
            PointerKind::Down => {
                self.last = ev.pos;
                self.pressed = ev.pos;
                self.dragged = false;
                self.vector = None;
                if let Some((id, si, first, last, _)) = active {
                    let end = last_anchor(cx, id, Some(si));
                    let closing_end = end.filter(|(_, ai)| *ai > 0).map(|_| first);
                    let picked = pick_endpoint(closing_end, last, ev.pos, tol, Endpoint::First);
                    // Pick at the raw pointer before snapping or constraining a new point.
                    // A one-anchor path doesn't close on itself: its anchor is the last one too.
                    if picked == Some(Endpoint::First) {
                        return self.begin_close(cx, id, si, first);
                    }
                    // Alt uses Anchor Point behavior at the terminal anchor too.
                    if let Some(acts) = self.alt_convert(cx, ev) {
                        return acts;
                    }
                    if picked == Some(Endpoint::Last)
                        && let Some((si, ai)) = end
                    {
                        self.handle = Some((id, si, ai, last));
                        return vec![Action::Begin("Convert Anchor Point".into()), set_out_handle(cx, id, si, ai, last)];
                    }
                    let raw_other = open_end_at(cx, ev.pos, tol, Some((id, si)));
                    if raw_other.is_none() && p != ev.pos {
                        let snapped = pick_endpoint(closing_end, last, p, tol, Endpoint::First);
                        if snapped == Some(Endpoint::First) {
                            return self.begin_close(cx, id, si, first);
                        }
                        if snapped == Some(Endpoint::Last)
                            && let Some((si, ai)) = end
                        {
                            self.handle = Some((id, si, ai, last));
                            return vec![Action::Begin("Convert Anchor Point".into()), set_out_handle(cx, id, si, ai, last)];
                        }
                    }
                    // An end of another open path: the two become one, and the path is finished.
                    if let Some((other, other_si, at_first)) =
                        raw_other.or_else(|| if p != ev.pos { open_end_at(cx, p, tol, Some((id, si))) } else { None })
                    {
                        self.stop();
                        let end = if at_first { "first" } else { "last" };
                        let mut params = json!({"ids": [id.0, other.0], "ends": ["last", end], "drawing": true});
                        params["subpaths"] = json!([si, other_si]);
                        let reselect =
                            self.before.take().and_then(|before| crate::reselect_after_drawing(cx, before, id, appended_anchor(cx, id, Some(si))));
                        return std::iter::once(Action::Exec("path.join".into(), params)).chain(reselect).collect();
                    }
                    self.drag = Some(Place { at: p, path: Some(id), subpath: Some(si), closing: false, moved: false });
                    self.pulled = PulledHandles::at(p);
                    let params = on_canvas(cx, [id], json!({"id": id.0, "x": p.x, "y": p.y, "subpath": si}));
                    return vec![Action::Begin("Pen".into()), Action::Preview("path.appendAnchor".into(), params)];
                }
                if let Some(acts) = self.alt_convert(cx, ev) {
                    return acts;
                }
                if let Some(acts) = spine_click(cx, p, tol) {
                    return acts;
                }
                // A raw endpoint anywhere wins before either snapped continuation route.
                for at in std::iter::once(ev.pos).chain((p != ev.pos).then_some(p)) {
                    // Continue a selected open path when clicking on one of its ends.
                    if let Some((id, si, first, last, _)) = active_path(cx)
                        && let Some(picked) = pick_endpoint(Some(first), last, at, tol, Endpoint::Last)
                    {
                        self.drawing = true;
                        self.path = Some(id);
                        self.subpath = Some(si);
                        self.before = None;
                        if picked == Endpoint::First {
                            let p =
                                if cx.selection.objects.as_slice() == [id] { json!({"subpath": si}) } else { json!({"ids": [id.0], "subpath": si}) };
                            return vec![Action::Exec("path.reverse".into(), p)];
                        }
                        return vec![];
                    }
                    // Continue any other open path from the end clicked, selecting it.
                    if let Some((id, si, at_first)) = open_end_at(cx, at, tol, None) {
                        (self.drawing, self.path, self.subpath) = (true, Some(id), Some(si));
                        self.before = None;
                        return continue_from(cx, id, si, at_first);
                    }
                }
                if let Some(act) = auto_add_delete(cx, ev.pos, ev.mods, tol) {
                    return vec![act];
                }
                (self.drawing, self.path, self.subpath) = (true, None, None);
                self.before = Some(DrawingSelection::new(cx.doc, cx.selection.clone()));
                self.drag = Some(Place { at: p, path: None, subpath: None, closing: false, moved: false });
                self.pulled = PulledHandles::at(p);
                vec![Action::Begin("Pen".into()), Action::Preview("path.create".into(), json!({"anchors": [{"x": p.x, "y": p.y}]}))]
            }
            PointerKind::Drag => {
                if let Some(t) = &mut self.convert {
                    return t.pointer(cx, ev);
                }
                // Illustrator treats a press as a drag only past a few screen pixels. `last` follows the
                // pointer meanwhile, so Space pressed before the threshold moves the anchor by the
                // next move only.
                if !self.dragged {
                    if ev.pos.distance(self.pressed) < cx.tol(DRAG_THRESHOLD) {
                        self.last = ev.pos;
                        return vec![];
                    }
                    self.dragged = true;
                }
                if let Some((id, si, ai, a)) = self.handle {
                    let mut h = ev.pos;
                    if ev.mods.shift {
                        h = a + craft_geom::constrain_angle_from(ev.pos - a, 45.0, cx.constrain_angle);
                    }
                    self.vector = Some(h - a);
                    return vec![set_out_handle(cx, id, si, ai, h)];
                }
                let Some(Place { at: mut a, path, subpath, closing, mut moved }) = self.drag else { return vec![] };
                // Space held moves the anchor being placed, handles and all; while closing, the
                // first anchor, with the outgoing handle a closing drag keeps.
                if ev.mods.space {
                    let d = ev.pos - self.last;
                    a += d;
                    self.pulled.translate(d);
                    if closing && let Some((anchor, out)) = &mut self.first {
                        anchor.translate(d);
                        *out += d;
                    }
                    moved |= d != Vec2::ZERO;
                    self.drag = Some(Place { at: a, path, subpath, closing, moved });
                }
                self.last = ev.pos;
                let mut out_h = ev.pos;
                if ev.mods.shift {
                    out_h = a + craft_geom::constrain_angle_from(ev.pos - a, 45.0, cx.constrain_angle);
                }
                if closing && let Some(id) = path {
                    // A closing drag shapes the first anchor's incoming handle, which mirrors the pointer.
                    self.vector = Some(a - out_h);
                    return vec![close_drag(cx, id, subpath, moved.then_some(a), a - (out_h - a), ev.mods.alt, self.first.as_mut())];
                }
                // Alt and Cmd/Ctrl pressed mid-drag keep the curve already shaped into the anchor. With
                // Alt held from the start, the incoming handle stays retracted.
                let out_h = self.pulled.drag(a, ev.pos, out_h, ev.mods);
                let in_h = self.pulled.incoming;
                self.vector = Some(out_h - a);
                let Some(id) = path else {
                    // First anchor of a new path: re-issue create with handles.
                    return vec![Action::Preview(
                        "path.create".into(),
                        json!({"anchors": [{"x": a.x, "y": a.y, "out": [out_h.x, out_h.y], "in": [in_h.x, in_h.y]}]}),
                    )];
                };
                let mut params = json!({"id": id.0, "x": a.x, "y": a.y, "in": [in_h.x, in_h.y], "out": [out_h.x, out_h.y]});
                if let Some(si) = subpath {
                    params["subpath"] = json!(si);
                }
                vec![Action::Preview("path.appendAnchor".into(), on_canvas(cx, [id], params))]
            }
            PointerKind::Up => {
                self.snap.clear();
                self.vector = None;
                if let Some(mut t) = self.convert.take() {
                    return t.pointer(cx, ev);
                }
                if self.handle.take().is_some() {
                    return vec![Action::Commit];
                }
                let Some(place) = self.drag.take() else { return vec![] };
                let mut out = vec![Action::Commit];
                if place.closing {
                    self.first = None;
                    let selection = self.closing_selection.take();
                    self.stop();
                    // Closing finishes the path.
                    if let (Some(before), Some(id), Some(selection)) = (self.before.take(), place.path, selection.as_ref()) {
                        out.extend(reselect_after_close(cx, before, id, place.subpath, selection));
                    }
                }
                out
            }
            PointerKind::DoubleClick | PointerKind::TripleClick => vec![],
        }
    }
    fn key(&mut self, cx: &ToolContext, key: ToolKey, _m: Mods) -> Vec<Action> {
        match key {
            ToolKey::Enter | ToolKey::Escape => self.deactivate(cx),
            _ => vec![],
        }
    }
    fn drew(&mut self, _cx: &ToolContext, id: NodeId) {
        if self.drawing && self.before.is_some() && self.path.is_none() {
            self.path = Some(id);
            self.subpath = Some(0);
        }
    }
    /// Choosing the Pen again (P, its toolbar button, `tool.select`) ends the path being drawn as
    /// Escape does: the path stays open, the Pen stays chosen, and the next click starts a new
    /// path. With no path being drawn it changes nothing.
    fn chosen_again(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.deactivate(cx)
    }
    /// A dropped press drops only the anchor it was placing, a handle it was dragging or the
    /// close it was making: the path being drawn goes on with the next click.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.handle_hover = None;
        self.drag = None;
        self.first = None;
        self.closing_selection = None;
        self.handle = None;
        self.convert = None;
        self.vector = None;
        self.snap.clear();
        vec![]
    }
    /// Deactivate the pen tool, committing in-flight operations and restoring compound path selection.
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.handle_hover = None;
        // A live preview can show the new path before the first release.
        let place = self.drag.take();
        let first_press = place.is_some_and(|p| p.path.is_none());
        let path = match (self.path, first_press) {
            (None, true) => active_path(cx).map(|a| a.0).filter(|&id| self.is_new_path(cx, id)),
            (path, _) => path,
        };
        let subpath = self.subpath;
        let closing_selection = self.closing_selection.take();
        self.stop();
        self.snap.clear();
        self.first = None;
        let handling = self.handle.take().is_some();
        self.vector = None;
        // Finish the preview as it stands; clearing state alone leaves its transaction open.
        let mut acts = self.convert.take().map(|mut t| t.deactivate(cx)).unwrap_or_default();
        if place.is_some() || handling {
            acts.push(Action::Commit);
        }
        // Ending the new path selects again what was selected before it, with the preference off.
        let reselect = self.before.take().and_then(|before| {
            if !cx.select_new_art && first_press && cx.selection.objects == before.selection.objects {
                // The first press still shows the prior selection. Restore it after the commit.
                Some(Action::Reselect(Box::new(before)))
            } else {
                path.and_then(|id| {
                    if let Some(selection) = &closing_selection {
                        reselect_after_close(cx, before, id, subpath, selection)
                    } else {
                        crate::reselect_after_drawing(cx, before, id, appended_anchor(cx, id, subpath))
                    }
                })
            }
        });
        if let Some(reselect) = reselect {
            acts.push(reselect);
            return acts;
        }
        if let Some(id) = path
            && cx.selection.objects.as_slice() == [id]
            && let Some(parent) = cx.doc.parent_of(id)
            && cx.doc.node(parent).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
        {
            acts.push(Action::Exec("select.set".into(), json!({"ids": [parent.0]})));
            return acts;
        }
        if let Some(action) = clear_pen_endpoint_pick(cx) {
            acts.push(action);
        }
        acts
    }
    /// The path a press joins or continues, by an end at the pointer or else where the snap puts it,
    /// otherwise the object a new anchor snaps to. None where a press closes the path being drawn, or
    /// edits an anchor or a segment, the spine of a selected blend included, and during a press.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<HoverTarget> {
        if self.busy() || alt_converts(cx, p, mods) {
            return None;
        }
        let tol = cx.tol(5.0).max(cx.point_tol());
        let snapped = self.snap.hover_object(cx, p);
        let landed = self.snap.landed(cx, p);
        let cursor = self.cursor(cx, p, mods);
        let active = self.active(cx);
        // A press looks for a spine where the snap puts the point, before any path end.
        if active.is_none() && spine_click(cx, landed.unwrap_or(p), tol).is_some() {
            return None;
        }
        let end = |at: Point| {
            let near = self.snap.may_have_anchor_near(cx, at, tol);
            let found = near.then(|| open_end_at(cx, at, tol, active.map(|(id, si, ..)| (id, si)))).flatten();
            found.map(|(id, ..)| HoverTarget::object(id))
        };
        match cursor {
            Cursor::PenJoin | Cursor::PenContinue => end(p),
            Cursor::PenDrawing => {
                let (id, si, first, last, _) = active?;
                let closing_end = last_anchor(cx, id, Some(si)).filter(|(_, ai)| *ai > 0).map(|_| first);
                if pick_endpoint(closing_end, last, landed?, tol, Endpoint::First).is_some() {
                    return None;
                }
                end(landed?).or(snapped)
            }
            Cursor::Pen => end(landed?).or(snapped),
            // An end comes before the anchor or segment at the pointer, or the spine the snap leads away from.
            Cursor::PenAdd | Cursor::PenDelete => end(p).or_else(|| end(landed?)),
            _ => None,
        }
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.handle_hover = None;
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if let Some(t) = &self.convert {
            return t.overlays(cx);
        }
        // Pen + Alt and Auto Add/Delete edit selected type on a path's path, so its anchors show.
        let mut o = crate::direct::type_path_overlays(cx);
        // The anchor a drag shapes: the first one closing the path, else the last one.
        let shaped = match (self.handle, self.drag) {
            (Some((id, si, ai, _)), _) => Some((id, si, ai)),
            (None, Some(Place { path: Some(id), subpath: Some(si), closing: true, .. })) => Some((id, si, 0)),
            (None, Some(Place { path: Some(id), subpath, closing: false, .. })) => placed_anchor(cx, id, subpath),
            _ => None,
        };
        if let Some((id, si, ai)) = shaped.filter(|_| self.dragged) {
            crate::direct::show_shaped_handles(&mut o, cx, id, si, ai);
        }
        let snapping = cx.smart_guides || cx.snap_to_point || cx.snap_to_grid || cx.snaps_to_pixel(PixelOp::Drawing);
        // The rubber band preference hides only the preview segment; Measurement Labels decides the readout.
        if self.drag.is_none()
            && self.handle.is_none()
            && let (Some((id, si, first, last, out)), Some(h)) = (self.active(cx), self.hover)
        {
            // The segment a click at `h` adds, if any: it leaves the last anchor along its outgoing
            // handle and arrives at the anchor the click ends it on, with that anchor's handle.
            let raw = self.hover_raw.unwrap_or(h);
            let h = if snapping {
                h
            } else {
                let leave = Leave::segment(cx, last, self.hover_mods.shift);
                let leave = if out == last { leave } else { leave.without_contact() };
                DrawSnap::default().hover(cx, raw, &[id], Some(&leave))
            };
            let angle_guides = cx.smart_guides && cx.alignment_guides;
            let segment = if cx.pen_rubber_band || cx.measurement_labels || angle_guides {
                click_end(cx, (id, si, first, last), raw, h, self.hover_mods)
            } else {
                None
            };
            if cx.pen_rubber_band
                && let Some((end, end_h)) = segment
            {
                let mut bp = BezPath::new();
                bp.move_to(last);
                if out.distance(last) > 1e-9 || end_h.distance(end) > 1e-9 {
                    bp.curve_to(out, end_h, end);
                } else {
                    bp.line_to(end);
                }
                o.push(Overlay::Path { path: bp, color: cx.doc.layer_color(id), width: 1.0, dashed: false });
            }
            if angle_guides
                && let Some((end, end_handle)) = segment
                && out.distance(last) <= 1e-9
                && end_handle.distance(end) <= 1e-9
                && let Some(lines) = self.snap.parallel_edge(cx, last, end)
            {
                o.extend(lines);
            }
            if cx.measurement_labels
                && let Some((end, _)) = segment
                && last.distance(end) > 1e-9
            {
                o.push(Overlay::Measure { p: past_mark(cx, raw), text: cx.segment_measure_label(last, end) });
            }
        }
        if !self.busy()
            && let Some(label) = self.handle_hover.and_then(|hover| hover.label(cx))
        {
            if snapping {
                o.extend(self.snap.guides().iter().filter(|o| !matches!(o, Overlay::Label { .. })).cloned());
            }
            o.push(label);
        } else if snapping {
            o.extend_from_slice(self.snap.guides());
        }
        o
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        // An Alt gesture under way keeps the Anchor Point tool's cursor.
        if let Some(t) = &self.convert {
            return t.cursor(cx, p, m);
        }
        let tol = cx.tol(5.0).max(cx.point_tol());
        let active = self.active(cx);
        if let Some((id, si, first, last, _)) = active {
            let closing_end = last_anchor(cx, id, Some(si)).filter(|(_, ai)| *ai > 0).map(|_| first);
            match pick_endpoint(closing_end, last, p, tol, Endpoint::First) {
                Some(Endpoint::First) => return Cursor::PenClose,
                Some(Endpoint::Last) => return Cursor::PenConvert,
                None => {}
            }
            if !alt_converts(cx, p, m) && open_end_at(cx, p, tol, Some((id, si))).is_some() {
                return Cursor::PenJoin;
            }
        }
        if alt_converts(cx, p, m) {
            return alt_cursor(cx, p);
        }
        // These show whenever no path is being drawn, also after another path was selected while
        // the Pen was drawing.
        if active.is_none() {
            match spine_click(cx, p, tol).as_deref() {
                Some([Action::Exec(c, _)]) if c == "object.blend.spine.removeAnchor" => return Cursor::PenDelete,
                Some([_]) => return Cursor::PenAdd,
                _ => {}
            }
            if open_end_at(cx, p, tol, None).is_some() {
                return Cursor::PenContinue;
            }
            match auto_add_delete(cx, p, m, tol) {
                Some(Action::Exec(c, _)) if c == "path.removeAnchor" => return Cursor::PenDelete,
                Some(_) => return Cursor::PenAdd,
                None => {}
            }
        }
        // The new-path asterisk shows only while a click starts a new path.
        if active.is_some() { Cursor::PenDrawing } else { Cursor::Pen }
    }
}

impl PenTool {
    fn update_handle_hover(&mut self, cx: &ToolContext, ev: &PointerEvent, active: Option<(NodeId, usize, Point, Point, Point)>, tol: f64) {
        if !self.busy()
            && ev.mods.alt
            && cx.smart_guides
            && cx.anchor_path_labels
            && active.is_none_or(|(id, si, first, last, _)| {
                let closing_end = last_anchor(cx, id, Some(si)).filter(|(_, ai)| *ai > 0).map(|_| first);
                pick_endpoint(closing_end, last, ev.pos, tol, Endpoint::First) != Some(Endpoint::First)
            })
            && alt_converts(cx, ev.pos, ev.mods)
            && let Some(q) = AnchorTool::hovered_handle(cx, ev.pos)
        {
            self.handle_hover = Some(crate::guides::HandleHover::new(cx, q));
        }
    }

    /// Whether the selected open path can be the one the first press created.
    fn is_new_path(&self, cx: &ToolContext, id: NodeId) -> bool {
        self.before.as_ref().is_none_or(|before| {
            !before.selection.contains(id)
                && !cx.doc.parent_of(id).is_some_and(|parent| {
                    before.selection.contains(parent) && cx.doc.node(parent).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))
                })
        })
    }

    /// The open path being drawn: the one the pen made or went on with, while it is the single
    /// selected open path.
    fn active(&self, cx: &ToolContext) -> Option<(NodeId, usize, Point, Point, Point)> {
        if self.drawing
            && let Some(pid) = self.path
            && (cx.selection.objects.as_slice() == [pid]
                || cx.doc.parent_of(pid).is_some_and(|parent| {
                    cx.selection.objects.as_slice() == [parent] && cx.doc.node(parent).is_some_and(|pn| matches!(pn.kind, NodeKind::Compound { .. }))
                }))
            && cx.doc.is_editable(pid)
            && let Some(pd) = crate::drawn::path(cx.doc, pid)
        {
            let (si, sp) = match self.subpath {
                Some(si) => pd.subpaths.get(si).filter(|s| !s.closed).map(|s| (si, s))?,
                None => pd.subpaths.iter().enumerate().rev().find(|(_, s)| !s.closed)?,
            };
            let first = sp.anchors.first()?.p;
            let last = sp.anchors.last()?;
            return Some((pid, si, first, last.p, last.h_out));
        }
        active_path(cx).filter(|(id, si, ..)| self.drawing && self.path.is_none_or(|p| p == *id) && self.subpath.is_none_or(|s| s == *si))
    }

    /// The path is finished.
    fn stop(&mut self) {
        (self.drawing, self.path, self.subpath) = (false, None, None);
        self.closing_selection = None;
    }

    /// A press on the first anchor (at `at`) of subpath `si` of the path being drawn: close it, the
    /// anchor a corner with its incoming handle retracted until a drag pulls it out, as a click on
    /// the last anchor retracts its outgoing one ([`set_out_handle`]).
    fn begin_close(&mut self, cx: &ToolContext, id: NodeId, si: usize, at: Point) -> Vec<Action> {
        self.drag = Some(Place { at, path: Some(id), subpath: Some(si), closing: true, moved: false });
        self.first = first_anchor(cx, id, si).map(|a| (a, a.h_out));
        self.closing_selection = Some(cx.selection.clone());
        let params = on_canvas(cx, [id], json!({"id": id.0, "subpath": si, "in": [at.x, at.y], "independent": true}));
        vec![Action::Begin("Close Path".into()), Action::Preview("path.close".into(), params)]
    }

    /// Hand an Alt press on a selected path's handle, anchor or segment to the Anchor Point tool.
    fn alt_convert(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        if !alt_converts(cx, ev.pos, ev.mods) {
            return None;
        }
        let mut t = AnchorTool::lent_by_pen();
        let acts = t.pointer(cx, ev);
        if !t.busy() {
            return None;
        }
        self.convert = Some(t);
        Some(acts)
    }
}

/// Where a click ends the next segment of subpath `si` of path `id` (first anchor `first`, last
/// anchor `last`), and the incoming handle it arrives with, for a pointer at `raw` that snaps to
/// `h`. The anchors are picked in the order a press picks them: at `raw` first, then at `h`. On the
/// first anchor the path closes, with that anchor's incoming handle retracted
/// ([`PenTool::begin_close`]). On an end of another open path the two join, and the segment arrives
/// with that end's own handle on the joining side. Anywhere else the click adds a corner anchor at `h`.
/// None where the click adds no segment: on the last anchor (its outgoing handle retracts), with
/// Alt over the path (the Anchor Point tool takes the press, [`alt_converts`]), and on an end of
/// another path that lies on the last anchor (`path.join` merges the two ends into one anchor).
fn click_end(cx: &ToolContext, (id, si, first, last): (NodeId, usize, Point, Point), raw: Point, h: Point, m: Mods) -> Option<(Point, Point)> {
    let tol = cx.tol(5.0).max(cx.point_tol());
    let closing_end = last_anchor(cx, id, Some(si)).filter(|(_, ai)| *ai > 0).map(|_| first);
    match pick_endpoint(closing_end, last, raw, tol, Endpoint::First) {
        Some(Endpoint::First) => return Some((first, first)),
        Some(Endpoint::Last) => return None,
        None => {}
    }
    if alt_converts(cx, raw, m) {
        return None;
    }
    let raw_other = open_end_at(cx, raw, tol, Some((id, si)));
    if raw_other.is_none() && h != raw {
        match pick_endpoint(closing_end, last, h, tol, Endpoint::First) {
            Some(Endpoint::First) => return Some((first, first)),
            Some(Endpoint::Last) => return None,
            None => {}
        }
    }
    let other = raw_other.or_else(|| if h != raw { open_end_at(cx, h, tol, Some((id, si))) } else { None });
    let joined = other.and_then(|(other, osi, at_first)| {
        let sp = crate::drawn::subpath(cx.doc, other, osi)?;
        if at_first { sp.anchors.first().map(|a| (a.p, a.h_in)) } else { sp.anchors.last().map(|a| (a.p, a.h_out)) }
    });
    match joined {
        Some((end, _)) if end.distance(last) < 1e-6 => None,
        Some(joined) => Some(joined),
        None => Some((h, h)),
    }
}

/// Where the first (`at_first`) or last anchor of subpath `si` of path `id` is, as [`open_end_at`] gives
/// an end.
pub(crate) fn end_point(cx: &ToolContext, (id, si, at_first): (NodeId, usize, bool)) -> Option<Point> {
    let sp = crate::drawn::subpath(cx.doc, id, si)?;
    let end = if at_first { sp.anchors.first() } else { sp.anchors.last() };
    end.map(|a| a.p)
}

/// Where the anchor that a press at `raw`, which the snap puts at `snapped`, takes is, within `tol`, in
/// the order the press looks: the first anchor of the path being drawn (`active`), which closes it;
/// with Alt an anchor the Anchor Point tool converts, or none when it takes a handle end or a segment
/// ([`alt_converts`]); a path end ([`end_under`]); or while no path is drawn a point of a selected
/// blend's spine ([`spine_click`]) or an anchor Auto Add/Delete deletes ([`auto_add_delete`]).
fn anchor_under(
    cx: &ToolContext,
    active: Option<(NodeId, usize, Point, Point, Point)>,
    (raw, snapped): (Point, Point),
    m: Mods,
    tol: f64,
) -> Option<Point> {
    let at = |(id, si, ai)| crate::drawn::anchor(cx.doc, id, si, ai).map(|a| a.p);
    if let Some((id, si, first, last, _)) = active {
        let closing_end = last_anchor(cx, id, Some(si)).filter(|(_, ai)| *ai > 0).map(|_| first);
        if pick_endpoint(closing_end, last, raw, tol, Endpoint::First) == Some(Endpoint::First) {
            return Some(first);
        }
    }
    if alt_converts(cx, raw, m) {
        let point = cx.point_tol();
        let anchor = || crate::draw2::anchor_in(cx, shown_anchor_owners(cx), raw, point).and_then(at);
        return if hit_handle_over(cx, raw, point, || shown_anchor_owners(cx)).is_some() { None } else { anchor() };
    }
    if let Some(end) = [raw, snapped].into_iter().find_map(|at| end_under(cx, active, at, tol)) {
        return Some(end);
    }
    if active.is_some() {
        return None;
    }
    for (_, spine) in crate::direct::selected_spines(cx) {
        if let Some((_, _, a)) = spine.anchors().find(|(_, _, a)| a.p.distance(snapped) <= tol) {
            return Some(a.p);
        }
    }
    let deletes = cx.auto_add_delete && !m.shift;
    deletes.then(|| crate::draw2::anchor_in(cx, editable_anchor_owners(cx), raw, tol)).flatten().and_then(at)
}

/// Where the path end that a click at `p` takes is, within `tol`: an end of the path being drawn
/// (`active`), or while none is drawn of the selected path, else an end of another open path
/// ([`open_end_at`]). Of two ends as near, the click closes the path being drawn at its first one and
/// continues a selected path from its last one.
fn end_under(cx: &ToolContext, active: Option<(NodeId, usize, Point, Point, Point)>, p: Point, tol: f64) -> Option<Point> {
    let tie = if active.is_some() { Endpoint::First } else { Endpoint::Last };
    if let Some((_, _, first, last, _)) = active.or_else(|| active_path(cx))
        && let Some(end) = pick_endpoint(Some(first), last, p, tol, tie)
    {
        return Some(if end == Endpoint::First { first } else { last });
    }
    end_point(cx, open_end_at(cx, p, tol, active.map(|a| (a.0, a.1)))?)
}

/// The first anchor of subpath `si` of path `id`, where the canvas draws it.
pub(crate) fn first_anchor(cx: &ToolContext, id: NodeId, si: usize) -> Option<Anchor> {
    crate::drawn::subpath(cx.doc, id, si)?.anchors.first().copied()
}

/// The preview of a closing drag that puts the first anchor's incoming handle at `in_h`, the anchor
/// first moved to `at` when given (Space held). `first` holds that anchor as it was when the press
/// began closing the path (moved with it), and its outgoing handle as the drag last left it: a
/// smooth anchor turns that handle to stay in line, and Alt (`alt`), which makes the anchor a
/// corner, keeps it there.
pub(crate) fn close_drag(
    cx: &ToolContext,
    id: NodeId,
    subpath: Option<usize>,
    at: Option<Point>,
    in_h: Point,
    alt: bool,
    first: Option<&mut (Anchor, Point)>,
) -> Action {
    let mut params = json!({"id": id.0, "in": [in_h.x, in_h.y], "independent": alt});
    if let Some(at) = at {
        params["at"] = json!([at.x, at.y]);
    }
    if let Some((anchor, out)) = first {
        if alt {
            params["out"] = json!([out.x, out.y]);
        } else {
            let mut a = *anchor;
            a.set_handle(false, in_h, false);
            *out = a.h_out;
        }
    }
    if let Some(si) = subpath {
        params["subpath"] = json!(si);
    }
    Action::Preview("path.close".into(), on_canvas(cx, [id], params))
}

/// Go on drawing subpath `si` of open path `id` from its last anchor, or from its first
/// (`at_first`, the subpath reversed so that it is the last): the path (its compound path) is
/// selected.
pub(crate) fn continue_from(cx: &ToolContext, id: NodeId, si: usize, at_first: bool) -> Vec<Action> {
    let top = cx.doc.parent_of(id).filter(|p| matches!(cx.doc.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))).unwrap_or(id);
    let mut out = vec![];
    if cx.selection.objects.as_slice() != [top] {
        out.push(Action::Exec("select.set".into(), json!({"ids": [top.0]})));
    }
    if at_first {
        // Name the path: the `select.set` above may have just put its compound parent in the
        // selection, and a reverse addressed through the selection would flip this subpath of
        // every member of it.
        out.push(Action::Exec("path.reverse".into(), json!({"ids": [id.0], "subpath": si})));
    }
    out
}

/// Auto Add/Delete: what a click at `p` does to a selected path, or to selected type on a path's
/// path. On one of its anchors it deletes it; else, where one of its segments passes within `tol`,
/// it adds an anchor. None when the preference turns it off, Shift is held, or no selected path is
/// there.
fn auto_add_delete(cx: &ToolContext, p: Point, m: Mods, tol: f64) -> Option<Action> {
    if !cx.auto_add_delete || m.shift {
        return None;
    }
    let anchor = crate::draw2::anchor_in(cx, editable_anchor_owners(cx), p, tol).map(crate::draw2::remove_anchor);
    anchor.or_else(|| crate::draw2::segment_in(cx, editable_anchor_owners(cx), p, tol).map(crate::draw2::insert_anchor))
}

/// A click on a selected blend's spine: delete the point under `p` when no key object sits on it
/// (a key's point does nothing), else add one where the spine passes within `tol`.
fn spine_click(cx: &ToolContext, p: Point, tol: f64) -> Option<Vec<Action>> {
    for (id, path) in crate::direct::selected_spines(cx) {
        let Some(NodeKind::Blend { children, spec }) = cx.doc.node(id).map(|n| &n.kind) else { continue };
        let keys = vectorcraft_doc::live::blend_spine(children, spec).and_then(|(_, a)| a).unwrap_or_default();
        if let Some((_, ai, _)) = path.anchors().find(|(_, _, a)| a.p.distance(p) <= tol) {
            if keys.contains(&ai) {
                return Some(vec![]);
            }
            return Some(vec![Action::Exec("object.blend.spine.removeAnchor".into(), json!({"id": id.0, "anchor": ai}))]);
        }
        if path.nearest(p).is_some_and(|n| n.4 <= tol) {
            return Some(vec![Action::Exec("object.blend.spine.addAnchor".into(), json!({"id": id.0, "x": p.x, "y": p.y}))]);
        }
    }
    None
}

#[cfg(test)]
mod tests;
