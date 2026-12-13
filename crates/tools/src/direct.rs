//! Direct Selection (A) and Group Selection tools.
//!
//! Direct Selection: click an anchor to select it (Shift toggles), click a segment to select the
//! segment independently of its endpoint anchors, drag to move selected anchors (the one pressed on snaps to
//! anchors, segments and Smart Guides, or with them off Snap to Point; Shift keeps the move at 45°
//! steps; Alt on an anchor or a segment picks the whole path and Alt-drag copies it; an Alt-click
//! on a path selected whole adds its group, and each further Alt-click adds the next group up, as
//! Group Selection's clicks do), drag a direction handle to
//! reshape (Shift keeps it at 45° steps round its anchor, Alt moves it alone; smart guides snap
//! it), click a direction handle to pick it (Shift-click adds or removes it, Escape lets the picked
//! handles go) and drag one of several picked handles to move them all by the same offset in one
//! undo step, marquee to select anchors (Shift-drag toggles them: the selected ones inside are
//! deselected, the others selected; with Alt held at the press, as Group Selection for the drag,
//! it selects every object it touches, whole), drag a corner widget of any path (a star, a pen
//! path) to round its corners
//! (the selected ones when anchors are selected; Alt-click cycles their kind, double-click opens
//! the Corners dialog).
//! Group Selection: click selects the leaf; each further click on it adds the next enclosing group;
//! its marquee selects every object it touches (members of groups too), whole, and E pressed during
//! the drag makes it select only the objects entirely inside it, whole.
//! In isolation mode both pick only the isolated object and what is inside it: anchors, segments,
//! paths and groups outside it stay put.
//! An object inside a selected group counts as selected whole: a click on its fill keeps the group
//! selected, a drag from its fill or one of its anchors moves the group whole, and a click on an
//! anchor or a segment selects that anchor or segment alone. With Group Selection a click there
//! adds the next group up, if any.
//! A Cmd/Ctrl pressed during an anchor or object move suspends its snapping until it is let go
//! (a Cmd/Ctrl already held at the press does not); handle drags keep snapping, since Cmd/Ctrl
//! there mirrors the opposite handle.
//! Both move objects selected as a whole as the Selection tool does, snapping alike. When the
//! selection also holds direct-selected anchors or segments, a drag from an object moves those
//! anchors and the objects selected whole, as an anchor drag does, and while Alt is held it
//! copies the selected objects.
//! Both pick the key objects of a blend, and click or drag ruler guides ([`crate::rulerguide`]).
//! A Cmd/Ctrl+Shift double-click with either one releases the ruler guide or guide path under the
//! pointer ([`release_guide_at`]).
//! Direct Selection also deletes a segment with Cmd/Ctrl+Alt-click and straightens it with
//! Shift+Alt-click on a curve. Straight edges keep their Shift+Alt selection gesture.
//! Direct Selection also edits a blend's spine: drag its points (Shift-click and, on a selected
//! blend, the marquee pick several, which drag together; a key object on a point moves with it)
//! and, once a point is clicked, its
//! handles; and the points of selected gradient meshes
//! and of mesh and warp envelopes and their handles ([`MeshEdit`]): Shift-clicks and the marquee pick several,
//! a click on a gradient mesh's line picks its two ends and one inside a patch the four points
//! around it, a drag of picked points moves them all, the arrow keys nudge them, and a solid fill
//! colour or the Transparency panel's opacity goes to a gradient mesh's picked points. Dragging a
//! corner or an edge of area
//! type's frame reshapes the type area (`text.reshapeArea`): the text reflows at its size. A click
//! on a frame anchor or a marquee selects frame anchors (Shift toggles them). While the selection
//! holds only area type with selected frame anchors, those show filled, a drag of one of them moves
//! them all, and the arrow keys nudge them; otherwise the type is selected whole. Dragging an anchor of type on
//! a path's path reshapes the path (`text.reshapePath`): the text reflows along it.
//! Dragging the brackets of selected type on a path moves or flips it ([`crate::pathtype`]).
//! A press on a selected object's centre point (Attributes panel › Show Center) selects the object
//! whole, and a drag from it moves the object.
//! A click on an instance of a dynamic symbol selects the object of the symbol's art under the
//! pointer (`symbol.instance.selectPart`), outlined: the solid color Fill, Stroke, Color, Swatches
//! and Eyedropper changes then go to that object for this instance only, and a drag moves nothing.
//! The engine refuses any object but a path, compound path or type. Alt and Shift pick the instance
//! whole, as for other objects.
//!
//! A press on the stroke of a path that isn't selected as a whole selects that segment's two anchors
//! (the fill, or Alt, selects the whole path); dragging the segment bends it if it's curved, else
//! moves its anchors.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use craft_geom::{Anchor, BezPath, PathData, PathSeg, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{Hit, HitKind, compound_part_at, hit_test, selected_hidden_at, symbol_part_at, symbol_part_outline_in_view};
use vectorcraft_doc::{AnchorRef, Node, NodeId, NodeKind, Selection, symbol_overrides};

use crate::bbox::move_delta;
use crate::corners::{self, CornerDrag};
use crate::guides::{HandleSnap, Leave, PointSnap, Targets};
use crate::meshedit::{MeshEdit, grid_of};
use crate::pathtype::{self, BracketDrag, near_bracket};
use crate::rulerguide::GuideEdit;
use crate::select::{MoveSnap, held_on_path, hit_center, hold_point, is_area_type, is_path_type, matrix_json, release_guide_at, selection_bounds};
use crate::{Action, Cursor, Mods, Overlay, PixelOp, PointerEvent, PointerKind, PressCmd, Tool, ToolContext, ToolKey};

/// An ordinary path's handle drag keeps its owner across previews, which each start at Begin.
#[derive(Clone, Debug)]
struct HandleDrag {
    at: Point,
    last: Point,
    handle: Point,
    offset: Vec2,
    space: bool,
    independent: bool,
    /// The opposite handle mirrors this one ([`DirectSelectionTool::mirrors`]).
    symmetric: bool,
    translated: bool,
}

/// A direction handle of a path: (subpath, anchor, outgoing).
type HandleRef = (usize, usize, bool);

/// The picked direction handles, each path with its handles.
type PickedHandles = BTreeMap<NodeId, BTreeSet<HandleRef>>;

/// What [`DirectSelectionTool::notify`] hears after a press picked direction handles or a drag
/// moved them: the picks stay at the revision that follows.
const HANDLES_PICKED: &str = "handles";

/// A press on a direction handle's end of an ordinary path, kept until its release: a release
/// without a drag picks the handle ([`DirectSelectionTool::handles`]).
#[derive(Clone, Debug)]
struct HandlePress {
    handle: (NodeId, HandleRef),
    at: Point,
    shift: bool,
    /// The pointer went past the drag distance from `at`.
    moved: bool,
    /// The picked handles when the press began.
    picked: PickedHandles,
    /// A mirroring Cmd/Ctrl press on one of several picked handles: they stay picked after its drag.
    keeps_picks: bool,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    /// A modified press can edit a segment on a click or use ordinary selection on a drag.
    SegmentEdit {
        press: PointerEvent,
        target: SegmentEdit,
    },
    /// Dragging one of several picked direction handles: every picked handle moves by the same
    /// offset (`path.moveHandles`). `from` is where the pressed handle was, the point that snaps.
    Handles {
        handle: (NodeId, HandleRef),
        from: Point,
        start: Point,
        items: Vec<(NodeId, HandleRef)>,
        began: bool,
    },
    /// Dragging the selected anchors, which move alike: `grab` is where the anchor pressed on (or
    /// the point of a straight segment nearest the pointer pressed on it, `segment`) was, the
    /// point that snaps. With Snap to Grid or Snap to Pixel, a segment's drag snaps its anchors
    /// instead (#3835).
    MoveAnchors {
        start: Point,
        grab: Point,
        began: bool,
        segment: bool,
    },
    /// Moving (Alt: copying) the selected objects; `grab`: the anchor an Alt-press picked the
    /// path by, which snaps as a dragged anchor does; else `hold`, where the press took hold of
    /// the object ([`hold_point`]), snaps as the Selection tool's does.
    MoveObject {
        start: Point,
        grab: Option<Point>,
        hold: Point,
        /// `hold` is a point of the path's stroke, outline or edge: it also lands on the other
        /// art's paths, as with the Selection tool ([`MoveSnap::by_edge`]).
        edge: bool,
        began: bool,
        /// Group Selection: Shift-click on a selected object toggles it off on release.
        deselect: Option<NodeId>,
    },
    /// Dragging a curved segment: it follows the pointer (`path.reshapeSegment`).
    Segment {
        id: NodeId,
        si: usize,
        seg: usize,
        t: f64,
        start: Point,
        began: bool,
    },
    Handle {
        id: NodeId,
        si: usize,
        ai: usize,
        out: bool,
        drag: Option<HandleDrag>,
    },
    Marquee {
        start: Point,
        cur: Point,
        /// Shift: the anchors inside leave the selection if selected, else join it.
        toggle: bool,
        /// Group Selection, E pressed an odd number of times during the drag: the marquee selects
        /// only the objects that lie entirely inside it, whole.
        enclosed: bool,
        /// Direct Selection with Alt held at the press, which makes it the Group Selection tool
        /// for the drag: the marquee selects every object it touches, whole (#4890).
        whole: bool,
    },
    Corner(CornerDrag),
    /// Dragging a bracket of type on a path.
    Bracket(BracketDrag),
    /// Dragging a point of a blend's spine from `from`.
    SpinePoint {
        id: NodeId,
        anchor: usize,
        from: Point,
        start: Point,
        began: bool,
    },
    /// Dragging a curved segment of a selected blend's spine: it follows the pointer
    /// (`object.blend.spine.reshapeSegment`, #1111).
    SpineSegment {
        id: NodeId,
        seg: usize,
        t: f64,
        start: Point,
        began: bool,
    },
    /// Dragging a handle of the clicked spine point.
    SpineHandle {
        id: NodeId,
        anchor: usize,
        out: bool,
    },
    /// Dragging a mesh point or handle ([`MeshEdit`]).
    Mesh,
    /// Dragging anchors of area type's frames (a corner, the two ends of an edge, or the selected
    /// frame anchors), or an anchor of type on a path's path: each object with its anchors.
    TypeArea {
        items: FrameAnchors,
        /// Base-anchor identities of selected anchors on cut area frames, before a preview recuts them.
        corners: BTreeMap<NodeId, BTreeSet<usize>>,
        start: Point,
        began: bool,
    },
}

/// Anchors of the frames of area type (or of the path of type on a path), each object with its
/// anchors.
type FrameAnchors = Vec<(NodeId, Vec<AnchorRef>)>;

fn frame_layout_keeps_drawn_picks(before: &[Vec<usize>], after: &[Vec<usize>]) -> bool {
    // Materializing a cut splits its source into two. It preserves drawn order; a new cut
    // spanning different old sources does not, even if the total anchor count stayed equal.
    let mut sources = BTreeMap::new();
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(old, new)| *sources.entry(*new).or_insert(*old) == *old))
}

fn replace_participating_frame_picks(
    mut frames: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    updated: impl IntoIterator<Item = (NodeId, Vec<AnchorRef>)>,
) -> (BTreeMap<NodeId, BTreeSet<AnchorRef>>, Vec<NodeId>) {
    let mut emptied = vec![];
    for (id, refs) in updated {
        let refs: BTreeSet<_> = refs.into_iter().collect();
        if refs.is_empty() {
            frames.remove(&id);
            emptied.push(id);
        } else {
            frames.insert(id, refs);
        }
    }
    (frames, emptied)
}

fn frame_source_ids(cx: &ToolContext, items: &FrameAnchors) -> BTreeMap<NodeId, BTreeSet<usize>> {
    items
        .iter()
        .filter_map(|(id, refs)| {
            let node = cx.doc.node(*id)?;
            if !matches!(&node.kind, NodeKind::Text(t) if t.frame_corners.is_some()) {
                return None;
            }
            let live = vectorcraft_doc::LiveCorners::of(node).filter(|live| live.is_cut())?;
            let picked: BTreeSet<_> = refs.iter().filter_map(|(si, ai)| live.sources().get(*si)?.get(*ai).copied()).collect();
            (!picked.is_empty()).then_some((*id, picked))
        })
        .collect()
}

/// What [`DirectSelectionTool::notify`] hears after a press or a marquee selected frame anchors:
/// the selected objects to keep them with.
const FRAME_PICKED: &str = "frameAnchors";

/// The params of `text.reshapeArea` or `text.reshapePath` moving `items` by `d`.
fn reshape_params(items: &[(NodeId, Vec<AnchorRef>)], d: Vec2) -> Value {
    match items {
        [(id, anchors)] => json!({"id": id.0, "anchors": anchors_json(anchors), "dx": d.x, "dy": d.y}),
        _ => {
            let items: Vec<Value> = items.iter().map(|(id, v)| json!({"id": id.0, "anchors": anchors_json(v)})).collect();
            json!({"items": items, "dx": d.x, "dy": d.y})
        }
    }
}

/// How far (pt) a snap must move a dragged point for the arrow to say it snapped.
const SNAPPED: f64 = 1e-9;

/// Whether a drag step snapped: the snapped move `d` left where the pointer alone put it
/// (`unsnapped`). With Shift the constraint (General › Constrain Angle) moves it too, so only a
/// smart-guide snap changes the arrow then. Dotted grid marks do not affect the cursor.
fn snapped(d: Vec2, unsnapped: Vec2, shift: bool, guides: &[Overlay]) -> bool {
    if shift { guides.iter().any(|guide| !matches!(guide, Overlay::GridSnapGuide { .. })) } else { (d - unsnapped).hypot() > SNAPPED }
}

pub struct DirectSelectionTool {
    group: bool,
    state: State,
    /// How far the move's last preview carried the anchors or the objects ([`Tool::readout`]).
    moved: Option<Vec2>,
    /// The spine point last clicked (blend, anchor): its handles show and can be dragged.
    spine: Option<(NodeId, usize)>,
    /// Other points of that spine picked with it (Shift-click adds or takes one away, and a
    /// marquee picks those inside it); dragging
    /// a picked point moves them all (#5285).
    spine_more: Vec<usize>,
    mesh: MeshEdit,
    /// Smart guides of the handle, anchors or objects being dragged.
    guides: Vec<Overlay>,
    /// What the dragged anchors snap to, gathered when the drag begins.
    anchor_snap: Option<PointSnap>,
    /// With one open path's end anchor dragged along a straight segment, that segment's other end:
    /// the dragged end may land square to a straight path or grazing a curve (Smart Guides ›
    /// Geometric Guides). Set when the drag begins.
    line_end: Option<Leave>,
    /// What the anchor holding paths moved whole snaps to while Alt makes a copy: the original left
    /// behind too. Gathered with [`Self::anchor_snap`], before the previews move the original.
    copy_snap: Option<PointSnap>,
    /// With Smart Guides › Snap to Last Location, for paths selected whole that an anchor holds
    /// while they move: the targets that put the move back where it began, and the bounds it began
    /// with. Set when the move begins.
    last_location: Option<(Targets, Option<Rect>)>,
    /// What the dragged handle snaps to.
    handle_snap: HandleSnap,
    /// What the objects being moved snap to, gathered when the move begins.
    move_snap: Option<MoveSnap>,
    /// What the point holding a move of objects snaps to while the move takes direct-selected
    /// anchors along (`path.moveAnchors`): each move of objects sets it when it begins, to the
    /// targets of an anchor drag when anchors are selected, else to `None`.
    partial_snap: Option<PointSnap>,
    /// With Snap to Grid or Snap to Pixel on, what such a move from a fill snaps instead of the
    /// point it holds: the box around the selected anchors and the objects selected whole.
    partial_grid: Option<MoveSnap>,
    /// The drag snapped to a point or a guide at its last step: the arrow turns hollow.
    snapped: bool,
    /// The anchor under the pointer (Highlight anchors on mouse over): its path, where it is.
    hover: Option<(NodeId, Point)>,
    segment_hover: Option<SegmentEdit>,
    guide: GuideEdit,
    /// The already selected anchor the press landed on: a click (no drag) selects it alone, as a
    /// drag moves every selected anchor with it.
    click: Option<(NodeId, usize, usize)>,
    /// A click on a whole path picks the segment on release; a drag still moves the whole path.
    click_segment: Option<(NodeId, usize, usize)>,
    /// A Group Selection click, or an Alt-click on a path selected whole, adds this enclosing
    /// group on release. A drag keeps the selection; an Alt-drag still copies it.
    click_group: Option<NodeId>,
    /// The selected anchors of area type's frames, picked by a click or a marquee: they show
    /// filled, a drag of one moves them all, and the arrow keys nudge them. They stay selected
    /// while the document and its selection are at `frame_revision`, the revision after they were
    /// picked or the tool last moved them.
    frame: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    frame_revision: (u64, u64),
    /// Source points to remap only after a deferred preview has been committed.
    pending_frame_sources: BTreeMap<NodeId, BTreeSet<usize>>,
    /// Original-source map returned by the area handle command, after it closes and recuts.
    pending_frame_source_mapping: BTreeMap<NodeId, Vec<Vec<usize>>>,
    /// Drawn-to-source layout at the press, preserving exact picks until topology changes.
    frame_layouts: BTreeMap<NodeId, Vec<Vec<usize>>>,
    pending_handle_layout: Option<(NodeId, Vec<Vec<usize>>)>,
    /// Valid frame picks at the start of a corner interaction, restored if Escape cancels it.
    corner_frame_before: Option<BTreeMap<NodeId, BTreeSet<AnchorRef>>>,
    /// The already selected frame anchor the press landed on without Shift: a click (no drag)
    /// selects it alone, as a drag moves every selected frame anchor with it.
    frame_click: Option<(NodeId, AnchorRef)>,
    /// Direction handles of ordinary paths picked by a click (Shift-click adds one or takes it
    /// away): they show ringed, and a drag of one of two or more moves them all. They stay picked
    /// while the document and its selection are at `handles_revision`, the revision after they were
    /// picked or the tool last moved them, and while their handles show.
    handles: PickedHandles,
    handles_revision: (u64, u64),
    /// The press on a handle in progress.
    handle_press: Option<HandlePress>,
    /// Where the pointer last hovered: the type on a path bracket under it draws thicker.
    bracket_hover: Option<Point>,
    /// The Cmd/Ctrl press that lent this tool for one gesture (`lentByCmd`) is still
    /// held: it does not mirror a dragged handle. Once Cmd/Ctrl is let go, pressing it again does.
    /// A Cmd/Ctrl held since the press, lent or not, does not suspend a move's snapping either.
    cmd: PressCmd,
}

impl DirectSelectionTool {
    fn segment_edit_at(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<SegmentEdit> {
        let point = cx.point_tol();
        if self.group
            || self.cmd.lent
            || SegmentOperation::from_mods(mods).is_none()
            || hit_handle(cx, p, point).is_some()
            || hit_anchor(cx, p, point).is_some()
            || hit_center(cx, p, point).is_some()
        {
            return None;
        }
        // Match the controls that take Down before an ordinary path segment. This also
        // keeps Cmd/Ctrl borrowing consistent with the preview.
        let ev = PointerEvent::new(PointerKind::Down, p.x, p.y).with_mods(mods);
        if CornerDrag::hit(cx, &ev, true)
            .is_some_and(|c| !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w, &self.frame_anchors(cx)))))
            || (!over_path_type_anchor(cx, p) && BracketDrag::hit_any(cx, &ev).is_some())
            || self.spine.filter(|(id, _)| cx.selection.contains(*id)).and_then(|sel| hit_spine_handle(cx, sel, p, point)).is_some()
            || self.mesh.hit(cx, &cx.selection.objects, p).is_some()
            || hit_spine_point(cx, p, point).is_some()
            || hit_frame_edge(cx, p, cx.pick_tol()).is_some()
            || hit_spine_segment(cx, p, cx.pick_tol()).is_some_and(|(_, _, _, straight)| !straight)
            || crate::rulerguide::guide_at(cx, p).is_some()
        {
            return None;
        }
        let hit = hit_test(cx.doc, p, cx.selection_hit_options())?;
        SegmentEdit::at(cx, &hit, p, mods)
    }

    /// Whether a handle drag with `ev`'s modifiers mirrors the opposite handle: Cmd/Ctrl held
    /// without Alt, unless it is still the press that lent this tool for one gesture while another
    /// tool, such as the Pen, is chosen.
    fn mirrors(&self, ev: &PointerEvent) -> bool {
        ev.mods.cmd && !ev.mods.alt && !self.cmd.lent
    }

    pub fn new(group: bool) -> Self {
        Self {
            group,
            state: State::Idle,
            moved: None,
            spine: None,
            spine_more: vec![],
            mesh: MeshEdit::default(),
            guides: vec![],
            anchor_snap: None,
            line_end: None,
            copy_snap: None,
            last_location: None,
            handle_snap: HandleSnap::default(),
            move_snap: None,
            partial_snap: None,
            partial_grid: None,
            snapped: false,
            hover: None,
            segment_hover: None,
            guide: GuideEdit::default(),
            click: None,
            click_segment: None,
            click_group: None,
            frame: BTreeMap::new(),
            frame_revision: (0, 0),
            pending_frame_sources: BTreeMap::new(),
            pending_frame_source_mapping: BTreeMap::new(),
            frame_layouts: BTreeMap::new(),
            pending_handle_layout: None,
            corner_frame_before: None,
            frame_click: None,
            handles: BTreeMap::new(),
            handles_revision: (0, 0),
            handle_press: None,
            bracket_hover: None,
            cmd: PressCmd::default(),
        }
    }

    /// The picked direction handles that still apply, each path with its handles: those of
    /// ordinary paths whose handles show ([`handle_anchors`]), while nothing else changed the
    /// document or the selection since they were picked (a drag of them changes it as it goes).
    fn picked_handles(&self, cx: &ToolContext) -> PickedHandles {
        let dragging = matches!(self.state, State::Handles { began: true, .. });
        if self.group || self.handles.is_empty() || (!dragging && cx.revision != self.handles_revision) {
            return BTreeMap::new();
        }
        let mut v = PickedHandles::new();
        for (id, si, ai, a) in handle_anchors(cx) {
            let Some(set) = self.handles.get(&id) else { continue };
            if !cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })) {
                continue;
            }
            for (out, has) in [(false, a.has_in()), (true, a.has_out())] {
                if has && set.contains(&(si, ai, out)) {
                    v.entry(id).or_default().insert((si, ai, out));
                }
            }
        }
        v
    }

    fn frame_picks_valid(&self, selection: &Selection, revision: (u64, u64)) -> bool {
        let dragging = matches!(self.state, State::TypeArea { began: true, .. })
            || matches!(self.state, State::Handle { id, .. } if self.frame.contains_key(&id))
            || matches!(self.state, State::Corner(ref c) if c.adjusting());
        !self.group
            && !self.frame.is_empty()
            && (dragging || revision == self.frame_revision)
            && selection.anchors.is_empty()
            && selection.guides.is_empty()
            && self.frame.len() == selection.objects.len()
            && self.frame.keys().all(|id| selection.contains(*id))
    }

    /// The selected frame anchors that still apply, each object with its anchors. They apply while
    /// nothing else changed the document or the selection since they were picked (a drag of them
    /// changes it as it goes), and only while the selection holds nothing else: every selected
    /// object is editable area type with selected frame anchors, and no path anchors or ruler
    /// guides are selected. Otherwise the type is selected whole.
    fn frame_anchors(&self, cx: &ToolContext) -> FrameAnchors {
        if !self.frame_picks_valid(cx.selection, cx.revision) {
            return vec![];
        }
        let editable = cx.doc.editable();
        let corner_preview = self.corner_preview(cx.doc);
        let v: FrameAnchors = self
            .frame
            .iter()
            .filter_map(|(id, set)| {
                cx.doc.node(*id).filter(|n| cx.selection.contains(*id) && is_area_type(n) && editable(*id) && in_scope(cx.doc, cx.isolation, *id))?;
                let v = self.preview_frame_picks(cx.doc, *id, set, &corner_preview);
                (!v.is_empty()).then_some((*id, v))
            })
            .collect();
        if v.len() == cx.selection.objects.len() { v } else { vec![] }
    }

    /// Resolve drawn anchor references against the current preview without changing saved picks.
    fn corner_preview(&self, doc: &vectorcraft_doc::Document) -> BTreeMap<NodeId, Vec<AnchorRef>> {
        match &self.state {
            State::Corner(corner) if corner.adjusting() => corner.frame_anchors(doc).into_iter().collect(),
            _ => BTreeMap::new(),
        }
    }

    fn preview_frame_picks(
        &self,
        doc: &vectorcraft_doc::Document,
        id: NodeId,
        set: &BTreeSet<AnchorRef>,
        corner_preview: &BTreeMap<NodeId, Vec<AnchorRef>>,
    ) -> Vec<AnchorRef> {
        if let Some(refs) = corner_preview.get(&id) {
            return refs.clone();
        }
        let Some(n) = doc.node(id) else { return vec![] };
        let Some(frame) = editable_path(n) else { return vec![] };
        let sources = match &self.state {
            State::Handle { id: active, .. } if *active == id => self.pending_frame_sources.get(&id),
            State::TypeArea { corners, .. } => corners.get(&id),
            _ => None,
        };
        let live = vectorcraft_doc::LiveCorners::of(n);
        let layout_changed = live.as_ref().is_some_and(|lc| self.frame_layouts.get(&id).is_some_and(|before| before != lc.sources()));
        // A handle edit can bake a cut's endpoints into the base without changing drawn
        // anchor order. Its source IDs change, but the exact drawn picks still apply.
        let same_handle_anchors = matches!(self.state, State::Handle { id: active, .. } if active == id)
            && live.as_ref().is_some_and(|lc| self.frame_layouts.get(&id).is_some_and(|before| frame_layout_keeps_drawn_picks(before, lc.sources())));
        if let Some(sources) = sources.filter(|_| layout_changed && !same_handle_anchors) {
            doc.node(id)
                .and_then(vectorcraft_doc::LiveCorners::of)
                .map(|live| {
                    let mapping = if matches!(self.state, State::Handle { id: active, .. } if active == id) {
                        self.pending_frame_source_mapping.get(&id)
                    } else {
                        None
                    };
                    live.sources()
                        .iter()
                        .enumerate()
                        .flat_map(|(si, refs)| {
                            refs.iter().enumerate().filter_map(move |(ai, source)| {
                                let original = mapping.and_then(|mapping| mapping.get(si)?.get(ai).copied()).unwrap_or(*source);
                                sources.contains(&original).then_some((si, ai))
                            })
                        })
                        .filter(|(si, ai)| frame.subpaths.get(*si).is_some_and(|sp| *ai < sp.anchors.len()))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            set.iter().copied().filter(|(si, ai)| frame.subpaths.get(*si).is_some_and(|sp| *ai < sp.anchors.len())).collect()
        }
    }

    fn update_anchor_hover(&mut self, cx: &ToolContext, p: Point) {
        self.hover = if self.group || !cx.highlight_anchors { None } else { hovered_anchor(cx, p) };
    }

    fn remember_frame_layouts(&mut self, cx: &ToolContext) {
        self.frame_layouts = cx
            .selection
            .objects
            .iter()
            .filter_map(|id| {
                let lc = vectorcraft_doc::LiveCorners::of(cx.doc.node(*id)?)?;
                Some((*id, lc.sources().to_vec()))
            })
            .collect();
    }

    fn remember_area_handle_mapping(&mut self, cx: &ToolContext, id: NodeId, anchor: (usize, usize), out: bool, pos: Point, modifiers: (bool, bool)) {
        let (independent, symmetric) = modifiers;
        let original = cx.interaction_doc.unwrap_or(cx.doc);
        let Some(NodeKind::Text(text)) = original.node(id).map(|node| &node.kind) else { return };
        let mut text = text.as_ref().clone();
        let mut mapping = None;
        if text.set_area_handle_with_mapping(anchor, (out, pos), None, independent, symmetric, &mut mapping) {
            text.close_area_frame_with_mapping(&mut mapping);
            if let Some(mapping) = mapping {
                self.pending_frame_source_mapping.insert(id, mapping);
            }
        }
    }

    /// The move an arrow key nudges the selected frame anchors by (General › Keyboard Increment,
    /// ten times with Shift, along General › Constrain Angle's axes), with those anchors.
    fn frame_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<(FrameAnchors, Vec2)> {
        if !matches!(self.state, State::Idle) {
            return None;
        }
        let d = cx.arrow_nudge(key, mods)?;
        let items = self.frame_anchors(cx);
        (!items.is_empty()).then_some((items, d))
    }

    /// An arrow key's nudge of the picked points of the selected meshes.
    fn mesh_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Vec<Action>> {
        if !matches!(self.state, State::Idle) {
            return None;
        }
        self.mesh.nudge(cx, key, mods, &|id| cx.selection.contains(id))
    }

    /// Is `key` the E that Group Selection takes while a marquee is being dragged? Direct
    /// Selection takes no letter.
    fn claims_letter(&self, key: ToolKey) -> bool {
        self.group && key == ToolKey::Letter('e') && matches!(self.state, State::Marquee { .. })
    }
}

/// Whether `id` may be picked while `scope` is isolated: it is that object, or it sits inside it.
/// With no isolation, everything may be picked.
pub(crate) fn in_scope(doc: &vectorcraft_doc::Document, scope: Option<NodeId>, id: NodeId) -> bool {
    crate::in_isolation(doc, scope, id)
}

/// Visit the nodes Direct Selection may pick. In isolation mode that is the isolated object and
/// its contents; art around it is locked and the walk does not reach it. A Shaper Group's original
/// shapes, its first child, are left out unless they are the isolated object (Construction mode),
/// as clicks leave them out.
fn walk_pickable<'a>(doc: &'a vectorcraft_doc::Document, scope: Option<NodeId>, mut f: impl FnMut(&'a Node)) {
    if let Some(id) = scope
        && let Some(n) = doc.node(id)
    {
        walk_pickable_from(n, &mut f);
    } else if scope.is_none() {
        for l in &doc.layers {
            walk_pickable_from(l, &mut f);
        }
    }
}

/// Visit `n` and the nodes inside it that Direct Selection may pick: a Shaper Group's original
/// shapes are left out ([`walk_pickable`]).
fn walk_pickable_from<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(n);
    for c in n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some())) {
        walk_pickable_from(c, f);
    }
}

/// The spines of the editable blends, topmost first: (blend, spine).
pub(crate) fn spines(cx: &ToolContext) -> Vec<(NodeId, PathData)> {
    let mut v = vec![];
    walk_pickable(cx.doc, cx.isolation, |n| {
        if let NodeKind::Blend { children, spec } = &n.kind
            && let Some((path, _)) = vectorcraft_doc::live::blend_spine(children, spec)
        {
            v.push((n.id, path));
        }
    });
    v.reverse();
    let editable = cx.doc.editable();
    v.retain(|(id, _)| editable(*id));
    v
}

/// [`spines`] of the blends that are themselves selected, topmost first. When no selected object
/// is a blend, it returns an empty list without walking the document or building any spine.
pub(crate) fn selected_spines(cx: &ToolContext) -> Vec<(NodeId, PathData)> {
    let is_blend = |id: &NodeId| cx.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }));
    if !cx.selection.objects.iter().any(is_blend) {
        return vec![];
    }
    let mut v = spines(cx);
    v.retain(|(id, _)| cx.selection.contains(*id));
    v
}

/// The spine point under `p`: (blend, anchor, where it is).
fn hit_spine_point(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, Point)> {
    spines(cx).into_iter().find_map(|(id, path)| {
        let (_, ai, a) = path.anchors().find(|(_, _, a)| a.p.distance(p) <= tol)?;
        Some((id, ai, a.p))
    })
}

/// The segment of a selected blend's spine passing within `tol` of `p`: (blend, segment, t, whether
/// it is straight).
pub(crate) fn hit_spine_segment(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, f64, bool)> {
    spine_segment_in(&selected_spines(cx), p, tol)
}

/// [`hit_spine_segment`] over spines already built.
fn spine_segment_in(spines: &[(NodeId, PathData)], p: Point, tol: f64) -> Option<(NodeId, usize, f64, bool)> {
    spines.iter().find_map(|&(id, ref path)| {
        let (si, seg, t, _, dist) = path.nearest(p)?;
        (dist <= tol).then(|| (id, seg, t, path.subpaths.get(si).is_some_and(|sp| sp.segment_is_line(seg))))
    })
}

/// The spine point `sel` and whether `p` is on its outgoing handle's end (`Some(true)`) or its
/// incoming one's.
fn hit_spine_handle(cx: &ToolContext, sel: (NodeId, usize), p: Point, tol: f64) -> Option<bool> {
    let a = spine_anchor(cx, sel)?;
    if a.has_out() && a.h_out.distance(p) <= tol {
        return Some(true);
    }
    (a.has_in() && a.h_in.distance(p) <= tol).then_some(false)
}

/// Anchor `sel.1` of blend `sel.0`'s spine.
fn spine_anchor(cx: &ToolContext, (id, ai): (NodeId, usize)) -> Option<craft_geom::Anchor> {
    spine_path(cx, id)?.subpaths.first()?.anchors.get(ai).copied()
}

/// Preview a drag of the clicked blend-spine direction handle.
/// `symmetric`: the opposite handle mirrors the dragged one ([`DirectSelectionTool::mirrors`]).
fn drag_spine_handle(cx: &ToolContext, ev: &PointerEvent, (id, anchor, out): (NodeId, usize, bool), p: Point, symmetric: bool) -> Vec<Action> {
    let q = if symmetric && ev.mods.shift {
        spine_anchor(cx, (id, anchor)).map_or(p, |a| a.p + craft_geom::constrain_angle_from(p - a.p, 45.0, cx.constrain_angle))
    } else {
        p
    };
    let mut params = json!({"id": id.0, "anchor": anchor, "handle": if out {"out"} else {"in"}, "x": q.x, "y": q.y, "independent": ev.mods.alt});
    if symmetric {
        params["symmetric"] = json!(true);
    }
    vec![Action::Preview("object.blend.spine.moveAnchor".into(), params)]
}

/// Blend `id`'s spine, built once for callers that look up several of its points.
fn spine_path(cx: &ToolContext, id: NodeId) -> Option<PathData> {
    match &cx.doc.node(id)?.kind {
        NodeKind::Blend { children, spec } => Some(vectorcraft_doc::live::blend_spine(children, spec)?.0),
        _ => None,
    }
}

/// The anchors Direct Selection edits on `n`, in document space: a path's, area type's frame or
/// type on a path's path.
fn editable_path(n: &Node) -> Option<Cow<'_, PathData>> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(Cow::Borrowed(path)),
        NodeKind::Text(t) => t.area_frame().or_else(|| t.type_path()).map(Cow::Owned),
        _ => None,
    }
}

/// Whether Direct Selection takes the anchors of `n`: a path, area type or type on a path.
fn edits_anchors_of(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. }) || is_area_type(n) || is_path_type(n)
}

/// The editable objects `f` accepts, topmost first.
fn anchor_owners(cx: &ToolContext, f: fn(&Node) -> bool) -> Vec<NodeId> {
    let mut v = vec![];
    walk_pickable(cx.doc, cx.isolation, |n| {
        if f(n) {
            v.push(n.id)
        }
    });
    v.reverse();
    let editable = cx.doc.editable();
    v.retain(|id| editable(*id));
    v
}

/// Where a line's end anchor `grab`bed for a drag leaves from, when it is one: the only anchor
/// selected, the end of an open subpath whose one segment is straight, and no other art moving
/// with it. That segment's other end stays put, so the end snaps square to straight paths and
/// grazing curves; mid-line anchors and ends of curved segments do not (Illustrator limits Snap
/// to Tangent and Snap to Perpendicular to line endpoints).
fn line_end_leave(cx: &ToolContext, grab: Point) -> Option<Leave> {
    let sel = cx.selection;
    if !sel.segments.is_empty() || sel.anchors.len() != 1 {
        return None;
    }
    let (&id, set) = sel.anchors.iter().next()?;
    if set.len() != 1 || sel.objects.iter().any(|o| *o != id) {
        return None;
    }
    let &(si, ai) = set.iter().next()?;
    let sp = cx.doc.node(id)?.path_data()?.subpaths.get(si)?;
    let n = sp.anchors.len();
    if sp.closed || ai >= n || sp.anchors[ai].p.distance(grab) > 1e-6 {
        return None;
    }
    let (other, seg) = if n < 2 {
        return None;
    } else if ai == 0 {
        (1, 0)
    } else if ai == n - 1 {
        (n - 2, n - 2)
    } else {
        return None;
    };
    sp.segment_is_line(seg).then(|| Leave::contact(sp.anchors[other].p))
}

/// The anchor within `tol` of `p` nearest to it, of the topmost selected path or area type frame
/// that has one, else of the topmost visible one: (id, si, ai, where it is). Selected objects come
/// first so an object above can't take the press from the one being edited (#1508), as
/// [`hovered_anchor`] marks it. In normal viewmode, an opaque fill in front occludes unselected
/// objects behind it (#3405).
fn hit_anchor(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, Point)> {
    let mut owners = picked_anchor_owners(cx);
    // The members of a selected group count as selected.
    let selected = in_selection_all(cx);
    owners.sort_by_key(|id| !selected.contains(id));

    // 1. Check selected objects first. Selected objects are NEVER occluded (#1508).
    let mut unselected_idx = owners.len();
    for (i, &id) in owners.iter().enumerate() {
        if !selected.contains(&id) {
            unselected_idx = i;
            break;
        }
        if let Some(pd) = cx.doc.node(id).and_then(editable_path)
            && let Some((si, ai, a)) = nearest_anchor(&pd, p, tol, cx.selection.partial(id))
        {
            return Some((id, si, ai, a));
        }
    }

    // 2. For unselected objects: in normal viewmode, an opaque fill in front occludes
    // unselected objects behind it (#3405).
    let unselected = &owners[unselected_idx..];
    if unselected.is_empty() {
        return None;
    }

    let filter: Option<Box<dyn Fn(NodeId) -> bool>> = if !cx.outline
        && let Some(h) = hit_test(cx.doc, p, cx.selection_hit_options())
        && matches!(h.kind, HitKind::Fill)
    {
        let leaf = h.leaf;
        let ancestry = h.ancestry.clone();
        let part = cx.doc.node(leaf).and_then(|n| compound_part_at(n, p, tol));
        Some(Box::new(move |id| id == leaf || ancestry.contains(&id) || part == Some(id)))
    } else {
        None
    };

    unselected.iter().copied().find_map(|id| {
        if let Some(f) = &filter
            && !f(id)
        {
            return None;
        }
        let pd = cx.doc.node(id).and_then(editable_path)?;
        nearest_anchor(&pd, p, tol, None).map(|(si, ai, a)| (id, si, ai, a))
    })
}

/// Is `p` on a point of a selected object that Direct Selection edits: a gradient mesh point, a
/// blend's spine point or segment, an anchor or the end of a direction handle, within the
/// selection tolerance? A selected group or compound path counts through the editable paths
/// inside it. A path's segments do not count: a Cmd press there with Select Behind on selects
/// the object behind, which a stroke-only path can only be pressed on.
pub fn over_selected_part(cx: &ToolContext, p: Point) -> bool {
    if cx.selection.objects.is_empty() {
        return false;
    }
    let tol = cx.point_tol();
    let seg_tol = cx.pick_tol();
    if hit_handle(cx, p, tol).is_some() || MeshEdit::default().hit(cx, &cx.selection.objects, p).is_some() {
        return true;
    }
    // The selected blends' spines are built once for both of their checks.
    let spines = selected_spines(cx);
    if spines.iter().any(|(_, path)| path.anchors().any(|(_, _, a)| a.p.distance(p) <= tol)) || spine_segment_in(&spines, p, seg_tol).is_some() {
        return true;
    }
    selected_part_boxes(cx).iter().any(|&(id, b)| {
        b.inflate(tol, tol).contains(p)
            && cx.doc.node(id).and_then(editable_path).is_some_and(|pd| {
                #[cfg(test)]
                MEASURED_PARTS.set(MEASURED_PARTS.get() + 1);
                nearest_anchor(&pd, p, tol, None).is_some()
            })
    })
}

/// The editable paths of the selected objects and inside them (a selected group's members), with
/// their control bounds, topmost first across the whole document: the order [`hit_anchor`] tries
/// them in. The list is made once per document state and selection; a hover measures only the
/// paths whose bounds it is near.
fn selected_part_boxes(cx: &ToolContext) -> std::sync::Arc<[(NodeId, craft_geom::Rect)]> {
    crate::select::selected_part_boxes(cx, || {
        let editable = cx.doc.editable();
        let mut v = vec![];
        for root in cx.selection.objects.iter().filter_map(|&id| cx.doc.node(id)) {
            walk_pickable_from(root, &mut |n| {
                if editable(n.id)
                    && let Some(b) = editable_path(n).and_then(|pd| pd.control_bounds())
                {
                    v.push((n.id, b));
                }
            });
        }
        // The paint order of every node, a Shaper Group's original shapes included (isolation can
        // select them); the topmost path comes first.
        fn walk_all(n: &Node, order: &mut std::collections::HashMap<NodeId, usize>) {
            let i = order.len();
            order.insert(n.id, i);
            for c in n.children().into_iter().flatten() {
                walk_all(c, order);
            }
        }
        let mut order = std::collections::HashMap::new();
        for l in &cx.doc.layers {
            walk_all(l, &mut order);
        }
        v.sort_by_key(|(id, _)| std::cmp::Reverse(order.get(id).copied()));
        v.into()
    })
}

#[cfg(test)]
thread_local! {
    /// How many paths [`over_selected_part`] has measured on this thread.
    static MEASURED_PARTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Is `p` within a press's reach of an anchor of type on a path's path? The anchor wins over a
/// bracket standing on it (the end bracket on the last anchor, #3980); the bracket's stem above it
/// still drags the bracket.
fn over_path_type_anchor(cx: &ToolContext, p: Point) -> bool {
    hit_anchor(cx, p, cx.point_tol()).is_some_and(|(id, ..)| cx.doc.node(id).is_some_and(is_path_type))
}

/// The anchor of `pd` within `tol` of `p` nearest to it: (subpath, anchor, where it is). Of anchors
/// on top of each other, such as the two ends a cut leaves, one in `picked` comes first.
fn nearest_anchor(pd: &PathData, p: Point, tol: f64, picked: Option<&BTreeSet<AnchorRef>>) -> Option<(usize, usize, Point)> {
    let unpicked = |si: usize, ai: usize| !picked.is_some_and(|set| set.contains(&(si, ai)));
    pd.anchors()
        .map(|(si, ai, a)| (si, ai, a.p))
        .filter(|(.., a)| a.distance(p) <= tol)
        .min_by(|x, y| x.2.distance(p).total_cmp(&y.2.distance(p)).then_with(|| unpicked(x.0, x.1).cmp(&unpicked(y.0, y.1))))
}

/// An edge of an area type frame under `p`, topmost first: (text, the edge's two anchors).
fn hit_frame_edge(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, Vec<AnchorRef>)> {
    anchor_owners(cx, is_area_type).into_iter().find_map(|id| {
        let frame = cx.doc.node(id).and_then(editable_path)?;
        let (si, seg, _, _, d) = frame.nearest(p)?;
        let n = frame.subpaths.get(si)?.anchors.len();
        (d <= tol && n > 0).then(|| (id, vec![(si, seg % n), (si, (seg + 1) % n)]))
    })
}

/// The anchors whose direction handles show, and drag, with the tools that edit anchors
/// ([`crate::catalog::edits_anchors`]): the direct-selected anchors of a path, every anchor of a
/// path selected as a whole. Selection & Anchor Display → Show handles when multiple anchors are
/// selected off, none while more than one anchor is selected.
fn handle_anchors(cx: &ToolContext) -> Vec<(NodeId, usize, usize, Anchor)> {
    handle_anchors_frames(cx, &[])
}

fn handle_anchors_frames(cx: &ToolContext, frames: &[(NodeId, Vec<AnchorRef>)]) -> Vec<(NodeId, usize, usize, Anchor)> {
    handle_anchors_frames_if(cx, frames, |_| true)
}

fn handle_anchors_frames_if(
    cx: &ToolContext,
    frames: &[(NodeId, Vec<AnchorRef>)],
    eligible: impl Fn(NodeId) -> bool,
) -> Vec<(NodeId, usize, usize, Anchor)> {
    let mut v = vec![];
    for &id in &cx.selection.objects {
        if !eligible(id) {
            continue;
        }
        let Some(pd) = cx.doc.node(id).and_then(Node::anchor_path) else { continue };
        let shown = cx.selection.partial(id);
        let frame: Option<BTreeSet<_>> = frames.iter().find(|(frame_id, _)| *frame_id == id).map(|(_, refs)| refs.iter().copied().collect());
        let limit = if cx.handles_multiple { usize::MAX } else { 2usize.saturating_sub(v.len()) };
        v.extend(
            pd.anchors()
                .filter(|(si, ai, _)| {
                    frame.as_ref().map_or_else(|| shown.is_none_or(|set| set.contains(&(*si, *ai))), |refs| refs.contains(&(*si, *ai)))
                })
                .map(|(si, ai, a)| {
                    let mut a = *a;
                    if let Some(sp) = pd.subpaths.get(si) {
                        let (inside, outside) = cx.selection.handle_sides(id, si, ai, sp);
                        if !inside {
                            a.h_in = a.p;
                        }
                        if !outside {
                            a.h_out = a.p;
                        }
                    }
                    (id, si, ai, a)
                })
                .take(limit),
        );
        if !cx.handles_multiple && v.len() > 1 {
            return vec![];
        }
    }
    if !cx.handles_multiple && v.len() > 1 {
        v.clear();
    }
    v
}

/// The direction handles of selected area text and type on a path ([`handle_anchors`]), drawn by the tool:
/// the canvas draws only a path's own (#3565).
fn type_path_handles_frames(cx: &ToolContext, frames: &[(NodeId, Vec<AnchorRef>)]) -> Vec<Overlay> {
    type_path_handles_scoped(cx, frames, true)
}

fn type_path_handles_scoped(cx: &ToolContext, frames: &[(NodeId, Vec<AnchorRef>)], area: bool) -> Vec<Overlay> {
    let mut out = vec![];
    for (id, _, _, a) in handle_anchors_frames_if(cx, frames, |id| area || !cx.doc.node(id).is_some_and(is_area_type)) {
        if !cx.doc.node(id).is_some_and(crate::select::is_threadable) {
            continue;
        }
        let color = cx.doc.layer_color(id);
        for h in [a.h_in, a.h_out].into_iter().filter(|h| h.distance(a.p) > 1e-6) {
            out.push(Overlay::Line { a: a.p, b: h, color, dashed: false });
            out.push(Overlay::Handle { p: h, color });
        }
    }
    out
}

/// The anchors and direction handles of selected, editable text paths and frames, for the tools
/// that edit them besides Direct Selection (the Anchor Point, Add and Delete Anchor Point tools and
/// the Pen, #10862): the canvas draws only a path's own. `area` includes frames for the Pen
/// and its lent Anchor Point tool; standalone anchor tools include only type on a path.
pub(crate) fn type_path_overlays(cx: &ToolContext, area: bool) -> Vec<Overlay> {
    let editable = cx.doc.editable();
    let mut out = vec![];
    for &id in &cx.selection.objects {
        let Some(path) =
            cx.doc.node(id).filter(|n| crate::select::is_threadable(n) && (area || !is_area_type(n)) && editable(id)).and_then(editable_path)
        else {
            continue;
        };
        let color = cx.doc.layer_color(id);
        out.extend(path.anchors().map(|(_, _, a)| Overlay::Anchor { p: a.p, color, filled: false, size: 5.0 }));
    }
    if !out.is_empty() {
        out.extend(type_path_handles_scoped(cx, &[], area));
    }
    out
}

/// A press at `p` on a corner widget centered at `widget` whose corner is not picked goes to a
/// direction handle end within point tolerance, or to an anchor no farther from `p` than the
/// widget's center, instead; so do the cursor and a double-click (#1232).
fn yields_to_point(cx: &ToolContext, p: Point, widget: Point, frames: &[(NodeId, Vec<AnchorRef>)]) -> bool {
    hit_handle_frames(cx, p, cx.point_tol(), frames).is_some() || hit_anchor(cx, p, cx.point_tol().min(widget.distance(p))).is_some()
}

/// The end of a shown direction handle ([`handle_anchors`]) nearest to `p` within `tol`, and
/// nearer to it than the handle's anchor (a short handle leaves its anchor to be picked): (path,
/// subpath, anchor, is_out). The canvas paints the anchors of the selected objects over the
/// handle ends, so an end with one of those anchors that [`hit_anchor`] picks no farther from
/// `p` is left to the anchor; a press nearer to the end than to that anchor still takes the end.
pub(crate) fn hit_handle(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, bool)> {
    hit_handle_over(cx, p, tol, || picked_anchor_owners(cx))
}

fn hit_handle_frames(cx: &ToolContext, p: Point, tol: f64, frames: &[(NodeId, Vec<AnchorRef>)]) -> Option<(NodeId, usize, usize, bool)> {
    hit_handle_over_frames(cx, p, tol, frames, || picked_anchor_owners(cx))
}

/// The objects whose anchors [`hit_anchor`] picks, topmost first: the editable paths, area type
/// frames and type on a path within isolation mode's scope.
fn picked_anchor_owners(cx: &ToolContext) -> Vec<NodeId> {
    anchor_owners(cx, edits_anchors_of)
}

/// [`hit_handle`] for a tool whose anchor hit takes the anchors of the objects `owners` lists:
/// only the anchors of those among the selected objects (members of a selected group included)
/// leave a handle end to the anchor. Owners are gathered lazily to scope area-frame candidates
/// or compare a nearby handle with the anchors eligible for this tool.
pub(crate) fn hit_handle_over(cx: &ToolContext, p: Point, tol: f64, owners: impl FnOnce() -> Vec<NodeId>) -> Option<(NodeId, usize, usize, bool)> {
    hit_handle_over_frames(cx, p, tol, &[], owners)
}

fn hit_handle_over_frames(
    cx: &ToolContext,
    p: Point,
    tol: f64,
    frames: &[(NodeId, Vec<AnchorRef>)],
    owners: impl FnOnce() -> Vec<NodeId>,
) -> Option<(NodeId, usize, usize, bool)> {
    // A geometric miss must not initialize the active tool's scoped owner walk.
    let near = cx.selection.objects.iter().any(|id| {
        cx.doc.node(*id).and_then(Node::anchor_path).is_some_and(|path| {
            path.anchors().any(|(_, _, a)| {
                [(a.has_in(), a.h_in), (a.has_out(), a.h_out)]
                    .into_iter()
                    .any(|(has, handle)| has && handle.distance(p) <= tol && handle.distance(p) < a.p.distance(p))
            })
        })
    });
    if !near {
        return None;
    }
    let owners = std::cell::LazyCell::new(owners);
    let mut best: Option<((NodeId, usize, usize, bool), f64)> = None;
    for (id, si, ai, a) in handle_anchors_frames_if(cx, frames, |id| !cx.doc.node(id).is_some_and(is_area_type) || owners.contains(&id)) {
        for (out, has, h) in [(true, a.has_out(), a.h_out), (false, a.has_in(), a.h_in)] {
            let d = h.distance(p);
            if has && d <= tol && d < a.p.distance(p) && best.is_none_or(|b| d < b.1) {
                best = Some(((id, si, ai, out), d));
            }
        }
    }
    let (handle, d) = best?;
    (!selected_anchor_within(cx, p, d, &owners)).then_some(handle)
}

/// Whether an anchor of one of `owners` that is selected (a member of a selected group included)
/// lies no farther than `d` from `p`.
fn selected_anchor_within(cx: &ToolContext, p: Point, d: f64, owners: &[NodeId]) -> bool {
    let selected = in_selection_all(cx);
    owners
        .iter()
        .copied()
        .filter(|id| selected.contains(id))
        .any(|id| cx.doc.node(id).and_then(editable_path).is_some_and(|pd| pd.anchors().any(|(.., a)| a.p.distance(p) <= d)))
}

fn anchors_json(v: &[AnchorRef]) -> Value {
    Value::Array(v.iter().map(|(s, a)| json!([s, a])).collect())
}

/// The segments of `path` that marquee `r` crosses with neither of their anchors inside it, as
/// (subpath, segment) pairs: the reference app selects a segment that a marquee is dragged "over
/// part of" (<http://web.archive.org/web/20211230015528/https://helpx.adobe.com/illustrator/using/selecting-objects.html>).
/// Each segment is judged as `hit::intersects_rect` judges a path of that segment alone. A segment
/// whose anchors and handles all lie past one side of `r` is skipped without the exact test.
fn crossed_segments(path: &PathData, r: Rect) -> Vec<AnchorRef> {
    let (x0, x1, y0, y1) = (r.min_x(), r.max_x(), r.min_y(), r.max_y());
    let edges = [
        craft_geom::Line::new((r.x0, r.y0), (r.x1, r.y0)),
        craft_geom::Line::new((r.x1, r.y0), (r.x1, r.y1)),
        craft_geom::Line::new((r.x1, r.y1), (r.x0, r.y1)),
        craft_geom::Line::new((r.x0, r.y1), (r.x0, r.y0)),
    ];
    let degenerate = |x: Rect| x.width() == 0.0 || x.height() == 0.0;
    let mut out = vec![];
    for (si, sp) in path.subpaths.iter().enumerate() {
        let n = sp.anchors.len();
        let count = if sp.closed { n } else { n.saturating_sub(1) };
        for seg in 0..count {
            let (Some(a), Some(b)) = (sp.anchors.get(seg), sp.anchors.get((seg + 1) % n)) else { continue };
            if r.contains(a.p) || r.contains(b.p) {
                continue;
            }
            // A segment with no handles is drawn as a line, as `SubPath::to_bezpath_into` draws it.
            let line = !a.has_out() && !b.has_in();
            let pts = if line { [a.p, b.p, b.p, b.p] } else { [a.p, a.h_out, b.h_in, b.p] };
            // A segment lies within the box of its anchors and handles. The comparisons are false
            // for a NaN coordinate, so such a segment goes on to the exact test.
            if pts.iter().all(|p| p.x < x0) || pts.iter().all(|p| p.x > x1) || pts.iter().all(|p| p.y < y0) || pts.iter().all(|p| p.y > y1) {
                continue;
            }
            let piece = if line {
                PathSeg::Line(craft_geom::Line::new(a.p, b.p))
            } else {
                PathSeg::Cubic(craft_geom::CubicBez::new(a.p, a.h_out, b.h_in, b.p))
            };
            let bounds = craft_geom::path::segment_bounds(piece);
            if bounds.intersect(r).area() <= 0.0 && !degenerate(bounds) && !degenerate(r) {
                continue;
            }
            if edges.iter().any(|e| !piece.intersect_line(*e).is_empty()) {
                out.push((si, seg));
            }
        }
    }
    out
}

/// A segment of a path under the pointer.
struct SegmentHit {
    si: usize,
    seg: usize,
    t: f64,
    curved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SegmentOperation {
    Delete,
    Straighten,
}

impl SegmentOperation {
    fn from_mods(mods: Mods) -> Option<Self> {
        match mods {
            Mods { alt: true, cmd: true, shift: false, space: false, .. } => Some(Self::Delete),
            Mods { alt: true, cmd: false, ctrl: false, shift: true, space: false } => Some(Self::Straighten),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SegmentEdit {
    id: NodeId,
    subpath: usize,
    segment: usize,
    operation: SegmentOperation,
    revision: (u64, u64),
}

impl SegmentEdit {
    fn at(cx: &ToolContext, h: &Hit, p: Point, mods: Mods) -> Option<Self> {
        let operation = SegmentOperation::from_mods(mods)?;
        if !matches!(h.kind, HitKind::Stroke | HitKind::Outline) {
            return None;
        }
        let tol = cx.pick_tol();
        let id = cx.doc.node(h.leaf).and_then(|node| compound_part_at(node, p, tol)).unwrap_or(h.leaf);
        if !cx.doc.is_editable(id) || !matches!(cx.doc.node(id)?.kind, NodeKind::Path { .. }) {
            return None;
        }
        let (_, subpath, segment, _) = crate::draw2::segment_in(cx, [id], p, tol)?;
        // Straight edges keep the existing Shift+Alt selection gesture.
        let sp = cx.doc.node(id)?.path_data()?.subpaths.get(subpath)?;
        if operation == SegmentOperation::Straighten && sp.segment_is_line(segment) {
            return None;
        }
        Some(Self { id, subpath, segment, operation, revision: cx.revision })
    }

    fn action(self) -> Action {
        let operation = match self.operation {
            SegmentOperation::Delete => "delete",
            SegmentOperation::Straighten => "straighten",
        };
        Action::Exec("path.editSegment".into(), json!({"id": self.id.0, "subpath": self.subpath, "segment": self.segment, "operation": operation}))
    }

    fn overlay(self, cx: &ToolContext) -> Option<Overlay> {
        if self.revision != cx.revision {
            return None;
        }
        let sp = cx.doc.node(self.id)?.path_data()?.subpaths.get(self.subpath)?;
        if self.segment >= sp.segment_count() {
            return None;
        }
        let a = &sp.anchors[self.segment];
        let b = &sp.anchors[(self.segment + 1) % sp.anchors.len()];
        let mut path = BezPath::new();
        path.move_to(a.p);
        path.curve_to(a.h_out, b.h_in, b.p);
        Some(Overlay::Path { path, color: cx.doc.layer_color(self.id), width: 2.5, dashed: false })
    }
}

/// The group a Group Selection click on a selected object adds, given the object's `ancestry`
/// (its layer and sublayers first, the object last). It walks up from the object and returns the
/// first ancestor below the layer and its sublayers that is not yet selected. The walk stops at the
/// isolated object, since the next group up is outside isolation mode, and at any layer or
/// sublayer, including one inside a group.
fn next_group(cx: &ToolContext, ancestry: &[NodeId]) -> Option<NodeId> {
    // Skip the layer and its sublayers: they are not objects.
    let layers = ancestry.iter().take_while(|id| cx.doc.node(**id).is_some_and(Node::is_layer)).count().max(1);
    let chain: Vec<NodeId> = ancestry
        .iter()
        .skip(layers)
        .rev()
        .copied()
        .take_while(|id| in_scope(cx.doc, cx.isolation, *id) && !cx.doc.node(*id).is_some_and(Node::is_layer))
        .collect();
    // The groups inside a selected group are selected with it: the next one is above the outermost
    // selected one.
    let outermost = chain.iter().rposition(|id| cx.selection.contains(*id));
    chain.get(outermost.map_or(0, |i| i + 1)).copied()
}

/// Is `id` selected as an object: itself, or inside a selected group or other selected object? A
/// press on a member of a selected group keeps the group selected, and a drag moves the group
/// whole, as for a path that is itself selected.
pub(crate) fn in_selection(cx: &ToolContext, id: NodeId) -> bool {
    !cx.selection.objects.is_empty()
        && (cx.selection.contains(id) || cx.doc.ancestry(id).is_some_and(|a| a.iter().any(|x| cx.selection.contains(*x))))
}

/// The selected objects and the objects inside them that Direct Selection may pick: the objects
/// among those [`walk_pickable`] visits that [`in_selection`] accepts.
fn in_selection_all(cx: &ToolContext) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    for root in cx.selection.objects.iter().filter_map(|&id| cx.doc.node(id)) {
        walk_pickable_from(root, &mut |n| {
            set.insert(n.id);
        });
    }
    set
}

/// Is an object of instance `id`'s art selected ([`vectorcraft_doc::Selection::symbol_part`]),
/// rather than the instance whole?
fn part_picked(cx: &ToolContext, id: NodeId) -> bool {
    cx.selection.symbol_part.as_ref().is_some_and(|sp| sp.instance == id)
}

/// Whether multiple anchor points are selected (across one or more paths) with Direct Selection.
fn has_multiple_selected_anchors(cx: &ToolContext) -> bool {
    let direct_count: usize = cx.selection.anchors.values().map(|s| s.len()).sum();
    if direct_count >= 2 {
        return true;
    }
    if direct_count >= 1 {
        let has_whole_path = cx.selection.objects.iter().any(|id| {
            !cx.selection.anchors.contains_key(id) && cx.doc.node(*id).and_then(|n| n.path_data()).is_some_and(|p| p.anchors().next().is_some())
        });
        if has_whole_path {
            return true;
        }
    }
    false
}

/// The segment of path `id` nearest to `p`, where the hit test found its stroke.
fn segment_at(cx: &ToolContext, id: NodeId, p: Point) -> Option<SegmentHit> {
    let pd = cx.doc.node(id)?.path_data()?;
    let (si, seg, t, ..) = pd.nearest(p)?;
    let sp = pd.subpaths.get(si)?;
    let n = sp.anchors.len();
    let (i0, i1) = (seg.checked_rem(n)?, (seg + 1).checked_rem(n)?);
    let (a, b) = (sp.anchors.get(i0)?, sp.anchors.get(i1)?);
    Some(SegmentHit { si, seg, t, curved: a.has_out() || b.has_in() })
}

/// With General › Double-Click Adds Anchor Points on, a plain
/// double-click on a path segment adds an anchor there, the new anchor alone selected. The path is
/// the one whose stroke or outline a press at `p` hits, a clipping path included. An anchor or a
/// center point under the pointer comes first, so nothing is added (the caller has already given
/// way to the handles, mesh points and blend spine points a press takes first). The path's own
/// line must pass within the pick tolerance of `p`: a click on a wide stroke or on the drawn
/// outline of an effect farther from the path adds nothing.
fn add_anchor_at(cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<Action> {
    let m = ev.mods;
    if !cx.double_click_adds_anchor || m.shift || m.alt || m.cmd || m.ctrl {
        return None;
    }
    let (tol, point) = (cx.pick_tol(), cx.point_tol());
    if hit_anchor(cx, p, point).is_some() || hit_center(cx, p, point).is_some() {
        return None;
    }
    let h = hit_test(cx.doc, p, cx.selection_hit_options()).filter(|h| matches!(h.kind, HitKind::Stroke | HitKind::Outline))?;
    let id = cx.doc.node(h.leaf).and_then(|n| compound_part_at(n, p, tol)).unwrap_or(h.leaf);
    if !cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })) {
        return None;
    }
    let (id, si, seg, t) = crate::draw2::segment_in(cx, [id], p, tol)?;
    Some(Action::Exec("path.insertAnchor".into(), json!({"id": id.0, "subpath": si, "segment": seg, "t": t, "selectAnchor": true})))
}

impl Tool for DirectSelectionTool {
    fn interaction_abandoned(&mut self) {
        // Commands outside a gesture can replace its contour. The session abandons that
        // interaction; discard the tool's saved drawn indices with it.
        let group = self.group;
        *self = Self::new(group);
    }

    fn interaction_anchor_paths(&self) -> Vec<NodeId> {
        match &self.state {
            State::Handle { id, .. } => vec![*id],
            State::Handles { items, .. } => items.iter().map(|(id, _)| *id).collect::<BTreeSet<_>>().into_iter().collect(),
            State::TypeArea { items, .. } => items.iter().map(|(id, _)| *id).collect(),
            State::Corner(corner) => corner.anchor_paths(),
            _ => vec![],
        }
    }

    /// The pointer hovers nothing for the tool: no bracket is highlighted.
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.bracket_hover = None;
        self.segment_hover = None;
    }

    fn id(&self) -> &'static str {
        if self.group { "groupSelection" } else { "directSelection" }
    }
    fn busy(&self) -> bool {
        !matches!(self.state, State::Idle) || self.guide.busy()
    }
    fn edits_on_release(&self) -> bool {
        !matches!(self.state, State::Marquee { .. })
    }
    fn readout(&self, _cx: &ToolContext) -> Option<crate::Readout> {
        let moving = matches!(self.state, State::MoveAnchors { began: true, .. } | State::MoveObject { began: true, .. });
        self.moved.filter(|_| moving).map(crate::Readout::drag)
    }
    fn options(&self) -> Value {
        self.mesh.options()
    }
    /// Direct Selection picks the gradient mesh points the tool chosen before held (`meshPoints`); Group
    /// Selection, which selects whole objects, does not.
    /// The session sets `lentByCmd` on the tool Cmd/Ctrl lends for one gesture
    /// ([`DirectSelectionTool::mirrors`], [`PressCmd`]).
    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "meshPoints" && !self.group {
            self.mesh.set_options(value);
        }
        if key == "lentByCmd" {
            self.cmd.lent = value.as_bool().unwrap_or(false);
        }
    }
    /// A Cmd/Ctrl press without Alt on the end of a shown direction handle (a path's, type on a
    /// path's or a selected blend spine anchor's) stays with Direct Selection, so the drag mirrors
    /// the opposite handle ([`DirectSelectionTool::mirrors`]). A press on a handle of the bounding
    /// box the lent Selection tool shows still goes to that tool, and so does a press anywhere else,
    /// including one that a press of the tool gives to something it checks before the handles (a
    /// corner widget, a bracket of type on a path, a gradient mesh point).
    /// Cmd/Ctrl+Alt keeps a press on a segment for deletion.
    fn keeps_cmd_press(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        if mods.alt {
            return self.segment_edit_at(cx, p, mods).is_some();
        }
        if self.group || crate::select::bbox_handle_at(cx, p) {
            return false;
        }
        let point = cx.point_tol();
        // The order of the checks is the order `pointer` tries them in on a press.
        let ev = PointerEvent::new(PointerKind::Down, p.x, p.y).with_mods(mods);
        if CornerDrag::hit_frames(cx, &ev, true, &self.frame_anchors(cx))
            .is_some_and(|c| !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w, &self.frame_anchors(cx)))))
        {
            return false;
        }
        if !over_path_type_anchor(cx, p) && BracketDrag::hit_any(cx, &ev).is_some() {
            return false;
        }
        if self.spine.filter(|(id, _)| cx.selection.contains(*id)).and_then(|sel| hit_spine_handle(cx, sel, p, point)).is_some() {
            return true;
        }
        if self.mesh.hit(cx, &cx.selection.objects, p).is_some() {
            return false;
        }
        hit_handle_frames(cx, p, point, &self.frame_anchors(cx)).is_some()
    }
    /// Escape during a drag (anchors, handles, segments, objects, type areas, blend spines, mesh
    /// points, corner widgets, the brackets of type on a path, a marquee) cancels it: what it moved
    /// goes back and the tool waits for the next press (#1743).
    /// With Group Selection, E during a marquee drag makes the marquee select only the objects
    /// entirely inside it, whole, and E pressed again makes it select what it selects by default.
    /// The arrow keys nudge the selected frame anchors of area type.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        // Up and Down while a corner widget is pressed: the corners' kind (#2898).
        if let (ToolKey::Up | ToolKey::Down, State::Corner(c)) = (key, &mut self.state) {
            return c.step_kind(key == ToolKey::Up);
        }
        if let Some(out) = self.mesh_nudge(cx, key, mods) {
            return out;
        }
        if let Some((items, d)) = self.frame_nudge(cx, key, mods) {
            self.remember_frame_layouts(cx);
            self.pending_frame_sources = frame_source_ids(cx, &items);
            return vec![Action::Exec("text.reshapeArea".into(), reshape_params(&items, d)), Action::Notify(FRAME_PICKED.into())];
        }
        if self.claims_letter(key)
            && let State::Marquee { enclosed, .. } = &mut self.state
        {
            *enclosed = !*enclosed;
            return vec![];
        }
        if key == ToolKey::Escape && self.guide.busy() {
            return self.guide.cancel();
        }
        // Escape with direction handles picked lets them go.
        if key == ToolKey::Escape && matches!(self.state, State::Idle) && !self.picked_handles(cx).is_empty() {
            self.handles.clear();
            return vec![];
        }
        if key == ToolKey::Escape && matches!(self.state, State::Idle) && cx.selection.key_anchor.is_some() {
            return vec![Action::Exec("select.key".into(), json!({}))];
        }
        if key != ToolKey::Escape || matches!(self.state, State::Idle) {
            return vec![];
        }
        // A mesh point drag ends here too; the `Action::Cancel` below undoes it.
        self.mesh.cancel();
        // The frame anchors or handles a cancelled drag held stay selected.
        if matches!(self.state, State::Corner(_)) {
            self.frame = self.corner_frame_before.take().unwrap_or_default();
        }
        let frame = (matches!(self.state, State::TypeArea { .. } | State::Corner(_))
            || matches!(self.state, State::Handle { id, .. } if cx.doc.node(id).is_some_and(is_area_type)))
            && !self.frame.is_empty();
        self.pending_frame_sources.clear();
        self.pending_handle_layout = None;
        let kept = self.handle_press.take().filter(|press| press.keeps_picks && matches!(self.state, State::Handle { .. }));
        let handles = matches!(self.state, State::Handles { .. }) || kept.is_some();
        if let Some(press) = kept {
            self.handles = press.picked;
        }
        self.state = State::Idle;
        self.guides.clear();
        (self.anchor_snap, self.copy_snap, self.move_snap) = (None, None, None);
        self.last_location = None;
        (self.click, self.click_segment, self.click_group, self.frame_click) = (None, None, None, None);
        match (frame, handles) {
            (true, _) => vec![Action::Cancel, Action::Notify(FRAME_PICKED.into())],
            (_, true) => vec![Action::Cancel, Action::Notify(HANDLES_PICKED.into())],
            _ => vec![Action::Cancel],
        }
    }
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        (matches!(self.state, State::Corner(_)) && matches!(key, ToolKey::Up | ToolKey::Down))
            || self.claims_letter(key)
            || self.mesh_nudge(cx, key, Mods::default()).is_some()
            || self.frame_nudge(cx, key, Mods::default()).is_some()
            || (key == ToolKey::Escape
                && (cx.selection.key_anchor.is_some() || !matches!(self.state, State::Idle) || !self.picked_handles(cx).is_empty()))
    }
    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if what == FRAME_PICKED {
            let handle_layout = self.pending_handle_layout.take();
            for (id, selected) in std::mem::take(&mut self.pending_frame_sources) {
                if let Some(live) = cx.doc.node(id).and_then(vectorcraft_doc::LiveCorners::of) {
                    if handle_layout.as_ref().is_some_and(|(active, before)| *active == id && frame_layout_keeps_drawn_picks(before, live.sources()))
                    {
                        continue;
                    }
                    if !handle_layout.as_ref().is_some_and(|(active, _)| *active == id)
                        && self.frame.contains_key(&id)
                        && self.frame_layouts.get(&id).is_some_and(|before| before == live.sources())
                    {
                        continue;
                    }
                    let mapping = self.pending_frame_source_mapping.get(&id).map(Vec::as_slice).unwrap_or(live.sources());
                    let mapped = if !handle_layout.as_ref().is_some_and(|(active, _)| *active == id)
                        && let Some((before, picked)) = self.frame_layouts.get(&id).zip(self.frame.get(&id))
                    {
                        vectorcraft_doc::corners::remap_drawn_refs(before, mapping, picked)
                    } else {
                        mapping
                            .iter()
                            .enumerate()
                            .flat_map(|(si, row)| {
                                let selected = &selected;
                                row.iter().enumerate().filter_map(move |(ai, source)| selected.contains(source).then_some((si, ai)))
                            })
                            .collect()
                    };
                    self.frame.insert(id, mapped);
                }
            }
            self.pending_frame_source_mapping.clear();
            self.frame_revision = cx.revision;
        }
        if what == HANDLES_PICKED {
            self.handles_revision = cx.revision;
        }
    }
    fn pointer_cmd_released(&mut self) {
        self.cmd.release();
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.bracket_hover = (ev.kind == PointerKind::Move).then_some(ev.pos);
        // The session takes Cmd/Ctrl off the press it lends the tool for, while the drags after it
        // still carry it.
        self.cmd.note(ev);
        if let Some(out) = self.guide.pointer(cx, ev) {
            return out;
        }
        let p = ev.pos;
        // Anchors and handle ends are picked from a little further than segments and objects.
        let (tol, point) = (cx.pick_tol(), cx.point_tol());
        match (ev.kind, self.state.clone()) {
            (PointerKind::Down, _) if self.group => self.press_group(cx, ev, p, tol),
            (PointerKind::DoubleClick, _) if self.group => release_guide_at(cx, p, ev.mods).into_iter().collect(),
            (PointerKind::DoubleClick, _) if !self.group => self.double_click(cx, ev, p),
            (PointerKind::Move, State::Idle) => {
                self.update_anchor_hover(cx, p);
                self.segment_hover = self.segment_edit_at(cx, p, ev.mods);
                vec![]
            }
            (PointerKind::Down, _) => {
                self.segment_hover = None;
                self.pending_frame_sources.clear();
                self.pending_frame_source_mapping.clear();
                self.pending_handle_layout = None;
                // A press anywhere but on a handle lets the picked handles go.
                let picks = self.picked_handles(cx);
                self.handles.clear();
                self.handle_press = None;
                self.click = None;
                self.click_segment = None;
                self.click_group = None;
                self.frame_click = None;
                self.corner_frame_before = None;
                let frame_picks = self.frame_anchors(cx);
                if let Some(c) = CornerDrag::hit_frames(cx, ev, true, &frame_picks)
                    && !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w, &self.frame_anchors(cx))))
                {
                    self.corner_frame_before = Some(frame_picks.into_iter().map(|(id, refs)| (id, refs.into_iter().collect())).collect());
                    self.state = State::Corner(c);
                    return vec![];
                }
                if !over_path_type_anchor(cx, p)
                    && let Some(b) = BracketDrag::hit_any(cx, ev)
                {
                    self.state = State::Bracket(b);
                    return vec![];
                }
                if let Some(sel) = self.spine.filter(|(id, _)| cx.selection.contains(*id))
                    && let Some(out) = hit_spine_handle(cx, sel, p, point)
                {
                    self.state = State::SpineHandle { id: sel.0, anchor: sel.1, out };
                    return vec![Action::Begin("Reshape Spine".into())];
                }
                let held = self.spine.take().filter(|(id, _)| cx.selection.contains(*id));
                let more = std::mem::take(&mut self.spine_more);
                self.snapped = false;
                if let Some(g) = self.mesh.hit(cx, &cx.selection.objects, p) {
                    self.state = State::Mesh;
                    return self.mesh.press(cx, &cx.selection.objects, g, p, ev.mods.shift);
                }
                // Shift keeps the picked mesh points: it adds to the selection.
                if !ev.mods.shift {
                    self.mesh.unfocus();
                }
                if let Some(handle) = hit_handle_frames(cx, p, point, &self.frame_anchors(cx)) {
                    self.frame = frame_picks.iter().map(|(id, refs)| (*id, refs.iter().copied().collect())).collect();
                    self.frame_revision = cx.revision;
                    return self.press_handle(cx, ev, p, handle, picks);
                }
                if let Some((id, anchor, from)) = hit_spine_point(cx, p, point) {
                    // The points of this spine picked before: Shift-click adds the point or takes
                    // it away; a plain click on one of them keeps them all, to drag together.
                    let mut picked: Vec<usize> =
                        held.filter(|(h, _)| *h == id).map(|(_, a)| more.into_iter().chain([a]).collect()).unwrap_or_default();
                    if ev.mods.shift
                        && let Some(k) = picked.iter().position(|a| *a == anchor)
                    {
                        picked.remove(k);
                        self.spine = picked.pop().map(|a| (id, a));
                        self.spine_more = picked;
                        return vec![];
                    }
                    if !ev.mods.shift && !picked.contains(&anchor) {
                        picked.clear();
                    }
                    picked.retain(|a| *a != anchor);
                    self.spine = Some((id, anchor));
                    self.spine_more = picked;
                    self.state = State::SpinePoint { id, anchor, from, start: p, began: false };
                    return if cx.selection.contains(id) { vec![] } else { vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))] };
                }
                if let Some((id, si, ai, grab)) = hit_anchor(cx, p, point) {
                    return self.press_anchor(cx, ev, p, (id, si, ai, grab));
                }
                if let Some((id, center)) = hit_center(cx, p, point) {
                    return self.press_center(cx, ev, p, id, center);
                }
                if let Some((id, anchors)) = hit_frame_edge(cx, p, tol) {
                    self.frame.clear();
                    return self.press_type_area(cx, id, vec![(id, anchors)], p, ev.mods.shift);
                }
                // A curved segment of a selected blend's spine reshapes, as a path's does.
                if let Some((id, seg, t, false)) = hit_spine_segment(cx, p, tol) {
                    self.state = State::SpineSegment { id, seg, t, start: p, began: false };
                    return vec![];
                }
                if let Some(out) = self.guide.press(cx, ev) {
                    self.state = State::Idle;
                    return out;
                }
                if let Some(h) = hit_test(cx.doc, p, cx.selection_hit_options()) {
                    return self.press_segment_or_object(cx, ev, tol, h);
                }
                if let Some(out) = self.press_hidden(cx, ev, p) {
                    return out;
                }
                // The spine points picked before stay picked while the marquee is drawn: its
                // release replaces them (with Shift, toggles them), and Escape keeps them.
                self.spine = held;
                self.spine_more = if held.is_some() { more } else { vec![] };
                self.state = State::Marquee { start: p, cur: p, toggle: ev.mods.shift, enclosed: false, whole: ev.mods.alt };
                vec![]
            }
            (_, State::SegmentEdit { press, target }) => self.continue_segment_edit(cx, ev, press, target),
            (PointerKind::Drag, State::MoveAnchors { start, grab, began, segment }) => {
                self.drag_move_anchors(cx, ev, p, (start, grab, began, segment))
            }
            (PointerKind::Drag, State::Segment { id, si, seg, t, start, began }) => {
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin("Reshape".into()));
                    self.state = State::Segment { id, si, seg, t, start, began: true };
                }
                let d = p - start;
                out.push(Action::Preview(
                    "path.reshapeSegment".into(),
                    json!({"id": id.0, "subpath": si, "segment": seg, "t": t, "dx": d.x, "dy": d.y, "perpendicular": ev.mods.shift}),
                ));
                out
            }
            (PointerKind::Drag, State::MoveObject { start, grab, hold, edge, began, .. }) => {
                self.drag_move_object(cx, ev, p, (start, grab, hold, edge, began))
            }
            (PointerKind::Drag, State::TypeArea { items, corners, start, began }) => {
                let mut out = vec![];
                let on_path = items.first().and_then(|(id, _)| cx.doc.node(*id)).is_some_and(is_path_type);
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin(if on_path { "Reshape Type Path" } else { "Reshape Type Area" }.into()));
                }
                let d = move_delta(start, p, ev.mods.shift, cx.constrain_angle);
                let cmd = if on_path { "text.reshapePath" } else { "text.reshapeArea" };
                out.push(Action::Preview(cmd.into(), reshape_params(&items, d)));
                self.state = State::TypeArea { items, corners, start, began: true };
                out
            }
            (PointerKind::Drag, State::Handles { handle, from, start, items, began }) => {
                self.drag_handles(cx, ev, p, handle, (from, start, began), items)
            }
            (PointerKind::Up, State::Handles { handle, began, .. }) => self.release_handles(handle, began),
            (PointerKind::Drag, State::Handle { id, si, ai, out, drag: Some(drag) }) => self.drag_handle(cx, ev, p, (id, si, ai, out), drag),
            (PointerKind::Drag, State::Handle { id, si, ai, out, drag: None }) => {
                let (q, guides) = self.handle_snap.snap(cx, (id, si, ai), p, ev.mods.shift);
                self.snapped = snapped(q.to_vec2(), p.to_vec2(), ev.mods.shift, &guides);
                self.guides = guides;
                let cmd = if cx.doc.node(id).is_some_and(is_path_type) { "text.setPathHandle" } else { "path.setHandle" };
                let mut params = json!({"id": id.0, "subpath": si, "anchor": ai, "which": if out {"out"} else {"in"}, "x": q.x, "y": q.y, "independent": ev.mods.alt});
                if self.mirrors(ev) {
                    params["symmetric"] = json!(true);
                }
                if cx.doc.node(id).is_some_and(is_area_type) {
                    self.remember_area_handle_mapping(cx, id, (si, ai), out, q, (ev.mods.alt, self.mirrors(ev)));
                }
                vec![Action::Preview(cmd.into(), params)]
            }
            (PointerKind::Drag, State::SpinePoint { id, anchor, from, start, began }) => {
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin("Reshape Spine".into()));
                    self.state = State::SpinePoint { id, anchor, from, start, began: true };
                }
                let q = from + move_delta(start, p, ev.mods.shift, cx.constrain_angle);
                let mut params = json!({"id": id.0, "anchor": anchor, "x": q.x, "y": q.y});
                let spine = spine_path(cx, id);
                let count = spine.as_ref().and_then(|sp| sp.subpaths.first()).map_or(0, |sp| sp.anchors.len());
                let with: Vec<usize> = self.spine_more.iter().copied().filter(|a| *a < count).collect();
                if !with.is_empty() {
                    params["with"] = json!(with);
                }
                out.push(Action::Preview("object.blend.spine.moveAnchor".into(), params));
                out
            }
            (PointerKind::Drag, State::SpineSegment { id, seg, t, start, began }) => {
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin("Reshape Spine".into()));
                    self.state = State::SpineSegment { id, seg, t, start, began: true };
                }
                let d = p - start;
                out.push(Action::Preview(
                    "object.blend.spine.reshapeSegment".into(),
                    json!({"id": id.0, "segment": seg, "t": t, "dx": d.x, "dy": d.y, "perpendicular": ev.mods.shift}),
                ));
                out
            }
            (PointerKind::Drag, State::SpineHandle { id, anchor, out }) => drag_spine_handle(cx, ev, (id, anchor, out), p, self.mirrors(ev)),
            (PointerKind::Drag, State::Mesh) => self.mesh.drag_to(p).unwrap_or_default(),
            (PointerKind::Up, State::Mesh) => {
                self.state = State::Idle;
                self.mesh.release(cx).unwrap_or_default()
            }
            (PointerKind::Drag, State::Marquee { start, toggle, enclosed, whole, .. }) => {
                self.state = State::Marquee { start, cur: p, toggle, enclosed, whole };
                vec![]
            }
            (PointerKind::Drag, State::Corner(mut c)) => {
                let out = c.drag(cx, p);
                self.state = State::Corner(c);
                out
            }
            (PointerKind::Up, State::Corner(c)) => self.release_corner(cx, c),
            (PointerKind::Drag, State::Bracket(mut b)) => {
                let out = b.drag(cx, p, ev.mods.cmd);
                self.state = State::Bracket(b);
                out
            }
            (PointerKind::Up, State::Bracket(b)) => {
                self.state = State::Idle;
                b.finish()
            }
            (
                PointerKind::Up,
                State::MoveAnchors { began, .. }
                | State::MoveObject { began, .. }
                | State::Segment { began, .. }
                | State::SpinePoint { began, .. }
                | State::SpineSegment { began, .. }
                | State::TypeArea { began, .. },
            ) => self.release_move(cx, began),
            (PointerKind::Up, State::Handle { id, .. } | State::SpineHandle { id, .. }) => self.release_single_handle(cx, id),
            (PointerKind::Up, State::Marquee { start, toggle, enclosed, whole, .. }) => self.release_marquee(cx, p, (start, toggle, enclosed, whole)),
            _ => vec![],
        }
    }
    fn frame_corner_picks(&self, doc: &vectorcraft_doc::Document, selection: &Selection, revision: (u64, u64)) -> Vec<(NodeId, Vec<(usize, usize)>)> {
        if !self.frame_picks_valid(selection, revision) {
            return vec![];
        }
        let corner_preview = self.corner_preview(doc);
        self.frame.iter().map(|(id, refs)| (*id, self.preview_frame_picks(doc, *id, refs, &corner_preview))).collect()
    }

    fn base_frame_corner_picks(
        &self,
        _doc: &vectorcraft_doc::Document,
        selection: &Selection,
        revision: (u64, u64),
    ) -> Vec<(NodeId, Vec<(usize, usize)>)> {
        if !self.frame_picks_valid(selection, revision) {
            return vec![];
        }
        self.corner_frame_before.as_ref().unwrap_or(&self.frame).iter().map(|(id, refs)| (*id, refs.iter().copied().collect())).collect()
    }

    fn set_frame_corner_picks(&mut self, cx: &ToolContext, picks: Vec<(NodeId, Vec<(usize, usize)>)>) {
        // A press on an anchor has saved indices even before it begins a host interaction.
        // A property edit that restores picks must also discard that obsolete press.
        if !matches!(self.state, State::Idle) && cx.interaction_doc.is_none() {
            self.interaction_abandoned();
        }
        if matches!(self.state, State::Idle) {
            self.frame = picks.into_iter().map(|(id, refs)| (id, refs.into_iter().collect())).collect();
            self.frame_revision = cx.revision;
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        match &self.state {
            State::Marquee { start, cur, .. } => vec![Overlay::Marquee(Rect::from_points(*start, *cur))],
            State::Corner(c) => c.overlays(cx),
            _ => {
                let mut out = self.spine_overlays(cx);
                out.extend(self.mesh.overlays(cx, &|id| cx.selection.contains(id)));
                if !self.group {
                    if let Some(sp) = &cx.selection.symbol_part
                        && let Some(path) = cx.doc.node(sp.instance).and_then(|n| symbol_part_outline_in_view(cx.doc, n, &sp.path, cx.hit_options()))
                    {
                        out.push(Overlay::Path { path, color: cx.doc.layer_color(sp.instance), width: 1.0, dashed: false });
                    }
                    out.extend(frame_overlays(cx, &self.frame_anchors(cx)));
                    out.extend(type_path_handles_frames(cx, &self.frame_anchors(cx)));
                    out.extend(picked_handle_overlays(cx, &self.picked_handles(cx)));
                    let drag = if let State::Bracket(b) = &self.state { Some(b) } else { None };
                    out.extend(pathtype::overlays(cx, self.bracket_hover, drag));
                }
                if matches!(self.state, State::Handle { .. } | State::Handles { .. } | State::MoveAnchors { .. } | State::MoveObject { .. }) {
                    out.extend(self.guides.iter().cloned());
                }
                if let Some((id, p)) = self.hover.filter(|_| matches!(self.state, State::Idle)) {
                    out.push(Overlay::Anchor { p, color: cx.doc.layer_color(id), filled: false, size: 8.0 });
                }
                if let Some(target) = self.segment_hover.filter(|_| matches!(self.state, State::Idle)).and_then(|target| target.overlay(cx)) {
                    out.push(target);
                }
                out.extend(self.guide.overlays(cx));
                out
            }
        }
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        if !self.group
            && (matches!(self.state, State::Corner(_))
                || corners::widget_at_frames(cx, p, true, &self.frame_anchors(cx))
                    .is_some_and(|(picked, w)| picked || !yields_to_point(cx, p, w, &self.frame_anchors(cx))))
        {
            return Cursor::CornerRadius;
        }
        if !self.group && (matches!(self.state, State::Bracket(_)) || near_bracket(cx, p) && !over_path_type_anchor(cx, p)) {
            return Cursor::PathBracket;
        }
        let rest = if self.group { Cursor::GroupSelection } else { Cursor::ArrowHollow };
        if !self.group {
            match self.state {
                // Alt-dragging leaves a copy behind.
                State::MoveObject { began: true, .. } if m.alt => return Cursor::SelectionCopy,
                // An Alt-marquee is Group Selection's until it is released.
                State::Marquee { whole: true, .. } => return Cursor::GroupSelection,
                // Bending a segment keeps the cursor that offered it.
                State::Segment { began: true, .. } | State::SpineSegment { began: true, .. } => return Cursor::ReshapeSegment,
                // A drag shows the filled arrow, hollow while it snaps to a point or a guide.
                State::Handle { .. }
                | State::Handles { began: true, .. }
                | State::SpineHandle { .. }
                | State::SpinePoint { began: true, .. }
                | State::TypeArea { began: true, .. }
                | State::MoveAnchors { began: true, .. }
                | State::MoveObject { began: true, .. } => {
                    return if self.snapped { Cursor::ArrowHollow } else { Cursor::Arrow };
                }
                // Alt makes it the Group Selection tool for the next press, unless the press takes
                // a handle, a mesh or spine point, a type frame's edge or a ruler guide.
                State::Idle if m.alt => {
                    let other = self.takes_point(cx, p)
                        || hovered_anchor(cx, p).is_none() && (hit_frame_edge(cx, p, cx.pick_tol()).is_some() || self.guide.cursor(cx, p).is_some());
                    if !other {
                        return Cursor::GroupSelection;
                    }
                }
                State::Idle => {
                    if let Some(c) = self.part_under(cx, p, m) {
                        return c;
                    }
                }
                _ => {}
            }
        }
        // A press on the highlighted anchor picks it, not the guide.
        self.guide.cursor(cx, p).filter(|_| self.hover.is_none() || self.guide.busy()).unwrap_or(rest)
    }
}

impl DirectSelectionTool {
    /// A press at `p` takes a mesh point or handle, a direction handle's end, the clicked spine
    /// point's handle or a spine point, before any anchor or segment.
    fn takes_point(&self, cx: &ToolContext, p: Point) -> bool {
        let point = cx.point_tol();
        self.mesh.hit(cx, &cx.selection.objects, p).is_some()
            || hit_handle_frames(cx, p, point, &self.frame_anchors(cx)).is_some()
            || self.spine.is_some_and(|sel| hit_spine_handle(cx, sel, p, point).is_some())
            || hit_spine_point(cx, p, point).is_some()
    }

    /// The cursor for the path part a press at `p` takes, in the press's order: an anchor (its
    /// square filled when its path is selected), then a curved segment a drag reshapes (a path's
    /// not selected whole, or a selected blend's spine's). Handles, mesh and spine points, frame
    /// edges, ruler guides, straight segments and fills keep the plain cursor.
    fn part_under(&self, cx: &ToolContext, p: Point, m: Mods) -> Option<Cursor> {
        let tol = cx.pick_tol();
        if self.takes_point(cx, p) {
            return None;
        }
        // A selected path's anchors or the anchors of the path under the pointer, as Highlight
        // anchors on mouse over finds them: walking every path on each hover is too slow.
        let hit = hit_test(cx.doc, p, cx.selection_hit_options());
        if let Some((id, _)) = hovered_anchor_with_hit(cx, p, hit.as_ref()) {
            return Some(if in_selection(cx, id) { Cursor::DirectAnchorSelected } else { Cursor::DirectAnchor });
        }
        if hit_frame_edge(cx, p, tol).is_some() {
            return None;
        }
        if matches!(hit_spine_segment(cx, p, tol), Some((.., false))) {
            return Some(Cursor::ReshapeSegment);
        }
        if m.shift || self.guide.cursor(cx, p).is_some() {
            return None;
        }
        let h = hit?;
        let whole = in_selection(cx, h.leaf) && cx.selection.partial(h.leaf).is_none();
        let curved = matches!(h.kind, HitKind::Stroke | HitKind::Outline) && segment_at(cx, h.leaf, p).is_some_and(|s| s.curved);
        (!whole && curved).then_some(Cursor::ReshapeSegment)
    }
}

/// The anchor within a press's reach of `p` ([`ToolContext::point_tol`]), of a selected path or the
/// path under `p`: what Highlight anchors on mouse over marks (a press there picks it).
fn hovered_anchor(cx: &ToolContext, p: Point) -> Option<(NodeId, Point)> {
    let hit = hit_test(cx.doc, p, cx.selection_hit_options());
    hovered_anchor_with_hit(cx, p, hit.as_ref())
}

fn hovered_anchor_with_hit(cx: &ToolContext, p: Point, hit: Option<&Hit>) -> Option<(NodeId, Point)> {
    let tol = cx.point_tol();
    let under = hit.map(|h| cx.doc.node(h.leaf).and_then(|n| compound_part_at(n, p, tol)).unwrap_or(h.leaf));
    // The paths inside a selected group come before an object above them, as a press takes them
    // ([`hit_anchor`]).
    let selected = if cx.selection.objects.is_empty() { None } else { Some(selected_part_boxes(cx)) };
    let near = selected.iter().flat_map(|boxes| boxes.iter()).filter(|(_, b)| b.inflate(tol, tol).contains(p)).map(|&(id, _)| id);
    near.filter(|id| in_scope(cx.doc, cx.isolation, *id)).chain(under).find_map(|id| {
        let path = cx.doc.node(id).and_then(editable_path)?;
        nearest_anchor(&path, p, tol, None).map(|(.., a)| (id, a))
    })
}

/// The frame anchors of the selected area type and the path anchors of the selected type on a
/// path, which Direct Selection drags; the `selected` frame anchors are filled.
/// A ring around the end of each picked direction handle.
fn picked_handle_overlays(cx: &ToolContext, picked: &PickedHandles) -> Vec<Overlay> {
    let mut out = vec![];
    for (id, set) in picked {
        let Some(pd) = cx.doc.node(*id).and_then(Node::path_data) else { continue };
        let color = cx.doc.layer_color(*id);
        for &(si, ai, h) in set {
            if let Some(a) = pd.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)) {
                out.push(Overlay::CurvePoint { p: if h { a.h_out } else { a.h_in }, color, filled: false, size: 10.0 });
            }
        }
    }
    out
}

fn frame_overlays(cx: &ToolContext, selected: &[(NodeId, Vec<AnchorRef>)]) -> Vec<Overlay> {
    let mut out = vec![];
    for id in &cx.selection.objects {
        let Some(frame) = cx.doc.node(*id).filter(|n| is_area_type(n) || is_path_type(n)).and_then(editable_path) else { continue };
        let color = cx.doc.layer_color(*id);
        let picked = selected.iter().find(|(s, _)| s == id).map(|(_, v)| v.as_slice()).unwrap_or_default();
        out.extend(frame.anchors().map(|(si, ai, a)| Overlay::Anchor { p: a.p, color, filled: picked.contains(&(si, ai)), size: 5.0 }));
    }
    out
}

impl DirectSelectionTool {
    /// Press on a frame anchor of area type: Shift toggles it among the selected frame anchors;
    /// without Shift, one not among them becomes the only one, and one among them becomes the only
    /// one when the press is released without a drag. A drag moves them all.
    fn press_frame_anchor(&mut self, cx: &ToolContext, id: NodeId, anchor: AnchorRef, p: Point, shift: bool) -> Vec<Action> {
        self.pending_frame_sources.clear();
        self.pending_frame_source_mapping.clear();
        self.pending_handle_layout = None;
        let mut picked: BTreeMap<NodeId, BTreeSet<AnchorRef>> =
            self.frame_anchors(cx).into_iter().map(|(id, v)| (id, v.into_iter().collect())).collect();
        let on = picked.get(&id).is_some_and(|set| set.contains(&anchor));
        if shift {
            let set = picked.entry(id).or_default();
            if on {
                set.remove(&anchor);
            } else {
                set.insert(anchor);
            }
            if set.is_empty() {
                picked.remove(&id);
            }
        } else if !on {
            picked = BTreeMap::from([(id, BTreeSet::from([anchor]))]);
        }
        // The selected objects follow: the type is selected while it has selected frame anchors,
        // and a click that picks a new anchor without Shift selects that type alone.
        let mut out = vec![];
        let any = picked.contains_key(&id);
        if !shift && !on && cx.selection.objects != [id] {
            out.push(Action::Exec("select.set".into(), json!({"ids": [id.0]})));
        } else if shift && cx.selection.contains(id) != any {
            out.push(Action::Exec("select.toggle".into(), json!({"id": id.0})));
        }
        let items: FrameAnchors = picked.iter().map(|(id, set)| (*id, set.iter().copied().collect())).collect();
        self.state = if items.is_empty() {
            State::Idle
        } else {
            self.frame_layouts =
                items.iter().filter_map(|(id, _)| Some((*id, vectorcraft_doc::LiveCorners::of(cx.doc.node(*id)?)?.sources().to_vec()))).collect();
            let corners = frame_source_ids(cx, &items);
            State::TypeArea { items, corners, start: p, began: false }
        };
        self.frame = picked;
        self.frame_click = (on && !shift).then_some((id, anchor));
        out.push(Action::Notify(FRAME_PICKED.into()));
        out
    }

    /// Press on area type's frame anchors (a corner, or an edge's two ends) or an anchor of type
    /// on a path's path, of `id`: select the text and get ready to drag `items`.
    fn press_type_area(&mut self, cx: &ToolContext, id: NodeId, items: FrameAnchors, p: Point, shift: bool) -> Vec<Action> {
        self.pending_frame_sources.clear();
        self.pending_frame_source_mapping.clear();
        self.pending_handle_layout = None;
        self.remember_frame_layouts(cx);
        let corners = frame_source_ids(cx, &items);
        self.state = State::TypeArea { items, corners, start: p, began: false };
        if cx.selection.contains(id) {
            vec![]
        } else if shift {
            vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))]
        } else {
            vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]
        }
    }

    /// The clicked spine point, filled, with its handles.
    fn spine_overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(sel) = self.spine.filter(|(id, _)| cx.selection.contains(*id)) else { return vec![] };
        let Some(spine) = spine_path(cx, sel.0) else { return vec![] };
        let Some(points) = spine.subpaths.first().map(|sp| &sp.anchors) else { return vec![] };
        let Some(a) = points.get(sel.1).copied() else { return vec![] };
        let color = cx.doc.layer_color(sel.0);
        let mut out = vec![];
        for h in [a.h_in, a.h_out].into_iter().filter(|h| h.distance(a.p) > 1e-6) {
            out.push(Overlay::Line { a: a.p, b: h, color, dashed: false });
            out.push(Overlay::Handle { p: h, color });
        }
        out.push(Overlay::Anchor { p: a.p, color, filled: true, size: 5.0 });
        out.extend(self.spine_more.iter().filter_map(|i| points.get(*i)).map(|m| Overlay::Anchor { p: m.p, color, filled: true, size: 5.0 }));
        out
    }
}

#[cfg(test)]
mod tests;

impl DirectSelectionTool {
    /// Delay a modified segment click until release; other presses select normally.
    fn press_segment_or_object(&mut self, cx: &ToolContext, ev: &PointerEvent, tol: f64, hit: Hit) -> Vec<Action> {
        if !self.cmd.lent
            && let Some(target) = SegmentEdit::at(cx, &hit, ev.pos, ev.mods)
        {
            self.state = State::SegmentEdit { press: *ev, target };
            return vec![];
        }
        self.press_object(cx, ev, ev.pos, tol, hit)
    }

    /// Keep a modified press as a click until it moves beyond the normal drag threshold.
    fn continue_segment_edit(&mut self, cx: &ToolContext, ev: &PointerEvent, press: PointerEvent, target: SegmentEdit) -> Vec<Action> {
        // Segment indices and the fallback selection belong to the press snapshot.
        if target.revision != cx.revision {
            self.state = State::Idle;
            return vec![];
        }
        let distance = ev.pos.distance(press.pos);
        let threshold = cx.tol(3.0);
        match ev.kind {
            PointerKind::Drag if distance >= threshold => self.drag_pending_segment(cx, ev, press, target.operation),
            PointerKind::Up => {
                self.state = State::Idle;
                if distance < threshold && SegmentOperation::from_mods(ev.mods) == Some(target.operation) { vec![target.action()] } else { vec![] }
            }
            _ => vec![],
        }
    }

    /// A segment press that becomes a drag follows the underlying selection gesture, including
    /// its first movement. Gather snap targets for the selection that the fallback press will set.
    fn drag_pending_segment(&mut self, cx: &ToolContext, ev: &PointerEvent, press: PointerEvent, operation: SegmentOperation) -> Vec<Action> {
        self.state = State::Idle;
        let tol = cx.pick_tol();
        let mut out = if operation == SegmentOperation::Delete {
            self.press_group(cx, &press, press.pos, tol)
        } else if let Some(hit) = hit_test(cx.doc, press.pos, cx.selection_hit_options()) {
            self.press_object(cx, &press, press.pos, tol, hit)
        } else {
            vec![]
        };
        let State::MoveObject { start, grab, hold, edge, began, .. } = self.state else { return out };
        let mut selection = cx.selection.clone();
        for action in &out {
            match action {
                Action::Exec(cmd, args) if cmd == "select.set" => {
                    let ids = args["ids"].as_array().into_iter().flatten().filter_map(|id| id.as_u64().map(NodeId));
                    selection.set(ids);
                }
                Action::Exec(cmd, args) if cmd == "select.toggle" => {
                    selection.toggle_all(args["id"].as_u64().map(NodeId));
                }
                _ => {}
            }
        }
        let adjusted = ToolContext { selection: &selection, ..*cx };
        out.extend(self.drag_move_object(&adjusted, ev, ev.pos, (start, grab, hold, edge, began)));
        out
    }

    /// A press where a clipping mask hides the art of a selected object (picked in the Layers
    /// panel, say) grabs the selection by it, as a press on its visible part does; `None`
    /// elsewhere, and with Shift (a marquee then adds to the selection).
    fn press_hidden(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<Vec<Action>> {
        if ev.mods.shift {
            return None;
        }
        selected_hidden_at(cx.doc, p, cx.selection_hit_options(), &cx.selection.objects)?;
        self.state = State::MoveObject { start: p, grab: None, hold: p, edge: false, began: false, deselect: None };
        Some(vec![])
    }
    fn press_group(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64) -> Vec<Action> {
        self.click_group = None;
        if let Some(out) = self.guide.press(cx, ev) {
            self.state = State::Idle;
            return out;
        }
        let Some(mut h) = hit_test(cx.doc, p, cx.selection_hit_options()) else {
            if let Some(out) = self.press_hidden(cx, ev, p) {
                return out;
            }
            self.state = State::Marquee { start: p, cur: p, toggle: ev.mods.shift, enclosed: false, whole: false };
            return vec![];
        };
        // A compound path's paths are picked one at a time, below the compound path (#2441).
        if let Some(part) = cx.doc.node(h.leaf).and_then(|n| compound_part_at(n, p, tol)) {
            h.ancestry.push(part);
            h.leaf = part;
        }
        // On an object selected itself or inside a selected group, a click adds the next group up,
        // and keeps the selection when the outermost group is selected already.
        let inside = in_selection(cx, h.leaf);
        let mut deselect = None;
        let mut out = vec![];
        if ev.mods.shift {
            // Shift on a selected member deselects what was hit (a compound path's part),
            // not the next ancestor a plain click would add (#2441).
            if cx.selection.contains(h.leaf) {
                deselect = Some(h.leaf);
            } else {
                out.push(Action::Exec("select.toggle".into(), json!({"id": h.leaf.0})));
            }
        } else if !inside {
            out.push(Action::Exec("select.set".into(), json!({"ids": [h.leaf.0]})));
        } else if let Some(target) = next_group(cx, &h.ancestry) {
            // A completed click climbs the group; a drag moves only the selected art.
            self.click_group = Some(target);
        }
        self.state = Self::move_object(cx, &h, p, deselect);
        out
    }
    fn double_click(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> Vec<Action> {
        self.state = State::Idle;
        // As with a press, a handle end or a nearer anchor takes the double-click from a widget that
        // is not picked.
        if let Some(a) =
            corners::double_click_unless_frames(cx, p, true, &self.frame_anchors(cx), |w| yields_to_point(cx, p, w, &self.frame_anchors(cx)))
        {
            return vec![a];
        }
        if let Some(a) = release_guide_at(cx, p, ev.mods) {
            return vec![a];
        }
        if crate::rulerguide::guide_at(cx, p).is_some() {
            return vec![];
        }
        if let Some(a) = add_anchor_at(cx, ev, p).filter(|_| !self.takes_point(cx, p)) {
            return vec![a];
        }
        // A double-click edits what is drawn: not a clipping path's outline.
        let hit = hit_test(cx.doc, p, cx.hit_options());
        if hit.as_ref().and_then(|h| cx.doc.node(h.leaf)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))) {
            return vec![Action::SwitchTool("type".into())];
        }
        // Outside the isolated art it runs Exit Isolation Mode, as with the Selection tool (#4466).
        if hit.is_none() && cx.isolation.is_some() {
            return vec![Action::Exec("object.exitIsolation".into(), json!({}))];
        }
        vec![]
    }
    fn press_anchor(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, (id, si, ai, grab): (NodeId, usize, usize, Point)) -> Vec<Action> {
        if cx.doc.node(id).is_some_and(is_area_type) {
            return self.press_frame_anchor(cx, id, (si, ai), p, ev.mods.shift);
        }
        if cx.doc.node(id).is_some_and(is_path_type) {
            return self.press_type_area(cx, id, vec![(id, vec![(si, ai)])], p, ev.mods.shift);
        }
        // Alt picks the whole path (and Alt-drag copies it), as on a segment. On a path
        // already selected whole, an Alt-click adds the next enclosing group on release.
        if ev.mods.alt {
            self.state = State::MoveObject { start: p, grab: Some(grab), hold: grab, edge: false, began: false, deselect: None };
            let whole = in_selection(cx, id) && cx.selection.partial(id).is_none();
            if whole && !ev.mods.shift {
                self.click_group = cx.doc.ancestry(id).and_then(|a| next_group(cx, &a));
            }
            return if whole { vec![] } else { vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))] };
        }
        // A path with all its anchors selected is stored whole (no partial entry), and so is each
        // path inside a selected group.
        let already =
            in_selection(cx, id) && !cx.selection.segments.contains_key(&id) && cx.selection.partial(id).is_none_or(|s| s.contains(&(si, ai)));
        // Paths all selected whole move as objects, held by this anchor, so Alt can turn
        // the copy on and off during the drag as with the Selection tool.
        self.state = if already && cx.selection.anchors.is_empty() {
            State::MoveObject { start: p, grab: Some(grab), hold: grab, edge: false, began: false, deselect: None }
        } else {
            State::MoveAnchors { start: p, grab, began: false, segment: false }
        };
        if ev.mods.shift {
            return vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "toggle"}))];
        }
        // Pressed among other selected anchors: a click selects this one alone (the
        // drag, which moves them all, keeps them).
        self.click = already.then_some((id, si, ai));
        if !already {
            return vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "set"}))];
        }
        vec![]
    }
    /// Press on the centre point of object `id`: it selects the object whole (Shift toggles it),
    /// as a press on its fill does, and a drag moves it held by that point (#4891).
    fn press_center(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, id: NodeId, center: Point) -> Vec<Action> {
        self.state = State::MoveObject { start: p, grab: None, hold: center, edge: false, began: false, deselect: None };
        self.frame.clear();
        if ev.mods.shift {
            return vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))];
        }
        if cx.selection.partial(id).is_some() || cx.selection.segments.contains_key(&id) || part_picked(cx, id) {
            return vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
        }
        vec![]
    }
    /// A Shift-press on the fill of object `id` toggles it. On an object inside a selected group or
    /// other selected object, it deselects the object and keeps the rest of that group selected
    /// (`select.remove`), and a drag from the press moves nothing.
    fn shift_press(&mut self, cx: &ToolContext, id: NodeId) -> Vec<Action> {
        let around = cx.doc.ancestry(id).is_some_and(|a| a.iter().rev().skip(1).any(|x| cx.selection.contains(*x)));
        if around {
            self.state = State::Idle;
            return vec![Action::Exec("select.remove".into(), json!({"id": id.0}))];
        }
        vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))]
    }
    fn press_object(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64, mut h: vectorcraft_doc::hit::Hit) -> Vec<Action> {
        if let Some(part) = cx.doc.node(h.leaf).and_then(|n| compound_part_at(n, p, tol)) {
            h.ancestry.push(part);
            h.leaf = part;
        }
        // On an instance of a dynamic symbol a click picks the object of its art under the pointer;
        // a drag from it moves nothing (`object.transform` refuses while it is selected).
        if !ev.mods.alt
            && !ev.mods.shift
            && let Some(n) = cx.doc.node(h.leaf)
            && let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(sym) = cx.doc.symbols.iter().find(|s| s.name == *symbol && s.dynamic)
            && let Some(path) = symbol_part_at(cx.doc, n, p, cx.selection_hit_options())
        {
            self.frame.clear();
            // The engine refuses any other object with a status message, and the selection stays,
            // so a drag from the press does not move it.
            if symbol_overrides::part(&sym.art, &path).is_some_and(symbol_overrides::takes_part_paint) {
                self.state = Self::move_object(cx, &h, p, None);
            }
            if cx.selection.symbol_part.as_ref().is_some_and(|sp| sp.instance == h.leaf && sp.path == path) {
                return vec![];
            }
            return vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": h.leaf.0, "path": path}))];
        }
        // On a gradient mesh a click picks the point, the mesh line's two ends or the four points
        // around the patch under it (Shift toggles them), and selects the mesh; a drag moves the
        // picked points.
        if !ev.mods.alt
            && let Some(NodeKind::Mesh(m)) = cx.doc.node(h.leaf).map(|n| &n.kind)
            && let Some(points) = crate::meshedit::part_points(m, p, cx.point_tol(), tol)
        {
            let id = h.leaf;
            let mut out = match (ev.mods.shift, cx.selection.contains(id)) {
                (true, false) => vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))],
                (false, false) => vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))],
                _ => vec![],
            };
            self.frame.clear();
            self.state = State::Mesh;
            out.extend(self.mesh.press_points(cx, &cx.selection.objects, id, &points, p, ev.mods.shift));
            return out;
        }
        // A segment pick keeps its endpoints available for movement without selecting
        // the anchors themselves. Dragging reshapes a curve, else moves it. Alt picks
        // the whole path (and Alt-drag copies it), as with Group Selection.
        let whole = in_selection(cx, h.leaf) && cx.selection.partial(h.leaf).is_none() && !part_picked(cx, h.leaf);
        if !ev.mods.alt
            && matches!(h.kind, HitKind::Stroke | HitKind::Outline)
            && let Some(s) = segment_at(cx, h.leaf, p)
        {
            if whole && !ev.mods.shift {
                self.click_segment = Some((h.leaf, s.si, s.seg));
            } else {
                let selected = cx.selection.segments.get(&h.leaf).is_some_and(|sel| sel.contains(&(s.si, s.seg)));
                self.state = if s.curved && !ev.mods.shift {
                    State::Segment { id: h.leaf, si: s.si, seg: s.seg, t: s.t, start: p, began: false }
                } else {
                    // Held by the segment itself, so the segment is what lands on a
                    // ruler guide or lines up, not the pressed spot beside it (#3701).
                    State::MoveAnchors { start: p, grab: hold_point(cx, &h, p), began: false, segment: true }
                };
                if ev.mods.shift {
                    return vec![Action::Exec("select.segments".into(), json!({"id": h.leaf.0, "segments": [[s.si, s.seg]], "mode": "toggle"}))];
                }
                if selected {
                    return vec![];
                }
                return vec![Action::Exec("select.segments".into(), json!({"id": h.leaf.0, "segments": [[s.si, s.seg]]}))];
            }
        }
        // Clicking the fill selects the whole leaf path (all anchors). With Alt, a click
        // on a path already selected whole adds the next enclosing group on release,
        // as Group Selection's click does; each further Alt-click climbs one level.
        self.state = Self::move_object(cx, &h, p, None);
        if ev.mods.alt && whole && !ev.mods.shift {
            self.click_group = next_group(cx, &h.ancestry);
        }
        if ev.mods.shift {
            return self.shift_press(cx, h.leaf);
        }
        self.frame.clear();
        // A press inside a selected group keeps the group: a drag moves it whole.
        if !whole {
            return vec![Action::Exec("select.set".into(), json!({"ids": [h.leaf.0]}))];
        }
        vec![]
    }
    /// Update one ordinary-path handle preview, retaining its Space translation phase.
    fn drag_handle(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, si, ai, out): (NodeId, usize, usize, bool),
        mut drag: HandleDrag,
    ) -> Vec<Action> {
        if self.waits_for_drag(cx, p) {
            return vec![];
        }
        let delta = p - drag.last;
        if ev.mods.space {
            drag.at += delta;
            drag.handle += delta;
            if delta != Vec2::ZERO {
                drag.translated = true;
                // Handle targets include this path's anchors, which just moved.
                self.handle_snap = HandleSnap::default();
            }
            self.snapped = false;
            self.guides.clear();
        } else {
            if drag.space {
                // Resume at the accepted handle even when it was snapped away from the pointer.
                drag.offset = drag.handle - drag.last;
                self.handle_snap = HandleSnap::default();
                self.snapped = false;
                self.guides.clear();
            }
            // Releasing Space without moving must not reshape the translated handles.
            if !drag.space || delta != Vec2::ZERO {
                let input = p + drag.offset;
                let (q, guides) = self.handle_snap.snap_at(cx, (id, si, ai), input, ev.mods.shift, Some(drag.at));
                self.snapped = snapped(q.to_vec2(), input.to_vec2(), ev.mods.shift, &guides);
                self.guides = guides;
                drag.handle = q;
            }
        }
        // Alt and Cmd/Ctrl take effect on every event, while Space is held too.
        drag.independent = ev.mods.alt;
        drag.symmetric = self.mirrors(ev);
        drag.last = p;
        drag.space = ev.mods.space;
        let mut params = json!({
            "id": id.0, "subpath": si, "anchor": ai, "which": if out { "out" } else { "in" },
            "x": drag.handle.x, "y": drag.handle.y, "independent": drag.independent,
        });
        if drag.symmetric {
            params["symmetric"] = json!(true);
        }
        if drag.translated {
            params["at"] = json!([drag.at.x, drag.at.y]);
        }
        self.state = State::Handle { id, si, ai, out, drag: Some(drag) };
        vec![Action::Preview("path.setHandle".into(), params)]
    }
    /// A press on the end of the direction handle `(id, si, ai, out)`. Without Shift or a mirroring
    /// Cmd/Ctrl ([`Self::mirrors`]) on one of two or more picked handles (`picks`, as they were
    /// before the press), a drag moves them all; any other press drags that handle alone, as before
    /// handles could be picked, so a Cmd/Ctrl drag mirrors its opposite handle. The picked handles
    /// stay picked after such a Cmd/Ctrl or Cmd/Ctrl+Shift drag of one of them.
    fn press_handle(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, si, ai, out): (NodeId, usize, usize, bool),
        picks: PickedHandles,
    ) -> Vec<Action> {
        if cx.doc.node(id).is_some_and(is_area_type) {
            self.remember_frame_layouts(cx);
            self.pending_frame_source_mapping.remove(&id);
            self.pending_frame_sources = frame_source_ids(cx, &self.frame_anchors(cx));
            self.pending_handle_layout = self.frame_layouts.get(&id).cloned().map(|layout| (id, layout));
        }
        let drag = cx.doc.node(id).and_then(|n| match &n.kind {
            NodeKind::Path { path, .. } => {
                let a = path.subpaths.get(si)?.anchors.get(ai)?;
                Some(HandleDrag {
                    at: a.p,
                    last: p,
                    handle: if out { a.h_out } else { a.h_in },
                    offset: Vec2::ZERO,
                    space: false,
                    independent: false,
                    symmetric: false,
                    translated: false,
                })
            }
            _ => None,
        });
        self.handle_snap = HandleSnap::default();
        // Only an ordinary path's handles are picked.
        let Some(from) = drag.as_ref().map(|d| d.handle) else {
            self.state = State::Handle { id, si, ai, out, drag };
            return vec![Action::Begin("Reshape".into())];
        };
        let handle = (id, (si, ai, out));
        let on = picks.get(&id).is_some_and(|set| set.contains(&handle.1));
        let one_of_several = on && picks.values().map(BTreeSet::len).sum::<usize>() > 1;
        let among_several = one_of_several && !ev.mods.shift;
        // A mirroring drag keeps the picks with Shift held too.
        let keeps_picks = one_of_several && self.mirrors(ev);
        let begin = if among_several && !keeps_picks {
            let items = picks.iter().flat_map(|(id, set)| set.iter().map(|h| (*id, *h))).collect();
            self.state = State::Handles { handle, from, start: p, items, began: false };
            self.handles = picks.clone();
            // The drag begins its undo step once it moves: a click picks the handle alone.
            vec![]
        } else {
            self.state = State::Handle { id, si, ai, out, drag };
            vec![Action::Begin("Reshape".into())]
        };
        self.handle_press = Some(HandlePress { handle, at: p, shift: ev.mods.shift, moved: false, picked: picks, keeps_picks });
        begin
    }
    /// The release of a press on one of several picked handles: a drag commits, and the picked
    /// handles stay picked; a click picks the pressed handle alone.
    fn release_handles(&mut self, handle: (NodeId, HandleRef), began: bool) -> Vec<Action> {
        self.state = State::Idle;
        self.guides.clear();
        self.handle_press = None;
        if began {
            return vec![Action::Commit, Action::Notify(HANDLES_PICKED.into())];
        }
        self.handles = BTreeMap::from([(handle.0, BTreeSet::from([handle.1]))]);
        vec![Action::Notify(HANDLES_PICKED.into())]
    }
    /// After the release of a press on a handle: a click picks the handle alone, and a Shift-click
    /// adds it to the picked handles or takes it away. A mirroring drag of one of several picked
    /// handles leaves them all picked.
    fn pick_clicked_handle(&mut self) -> Option<Action> {
        let press = self.handle_press.take()?;
        if press.moved {
            if !press.keeps_picks {
                return None;
            }
            self.handles = press.picked;
            return Some(Action::Notify(HANDLES_PICKED.into()));
        }
        let (id, h) = press.handle;
        let mut picked = if press.shift { press.picked } else { BTreeMap::new() };
        let set = picked.entry(id).or_default();
        if !set.remove(&h) {
            set.insert(h);
        }
        if set.is_empty() {
            picked.remove(&id);
        }
        self.handles = picked;
        Some(Action::Notify(HANDLES_PICKED.into()))
    }
    /// Note whether the pointer of a press on a handle went past the drag distance. True while a
    /// Shift-press has not: it may be a Shift-click that picks the handle, and moves nothing.
    fn waits_for_drag(&mut self, cx: &ToolContext, p: Point) -> bool {
        let Some(press) = &mut self.handle_press else { return false };
        if !press.moved && p.distance(press.at) >= cx.tol(3.0) {
            press.moved = true;
        }
        press.shift && !press.moved
    }
    /// Preview a drag of one of several picked handles: every picked handle moves by the offset the
    /// pressed one moves by, which snaps as a single handle's drag does (Shift: along General ›
    /// Constrain Angle's directions). Alt makes each of their anchors a corner.
    fn drag_handles(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        handle: (NodeId, HandleRef),
        (from, start, began): (Point, Point, bool),
        items: Vec<(NodeId, HandleRef)>,
    ) -> Vec<Action> {
        let mut out = vec![];
        if !began {
            if p.distance(start) < cx.tol(3.0) {
                return out;
            }
            if let Some(press) = &mut self.handle_press {
                press.moved = true;
            }
            out.push(Action::Begin("Reshape".into()));
        }
        let (id, (si, ai, _)) = handle;
        let input = from + (p - start);
        let (q, guides) = self.handle_snap.snap(cx, (id, si, ai), input, ev.mods.shift);
        self.snapped = snapped(q.to_vec2(), input.to_vec2(), ev.mods.shift, &guides);
        self.guides = guides;
        let d = q - from;
        let handles: Vec<Value> = items
            .iter()
            .map(|(id, (si, ai, out))| json!({"id": id.0, "subpath": si, "anchor": ai, "which": if *out { "out" } else { "in" }}))
            .collect();
        out.push(Action::Preview("path.moveHandles".into(), json!({"handles": handles, "dx": d.x, "dy": d.y, "independent": ev.mods.alt})));
        self.state = State::Handles { handle, from, start, items, began: true };
        out
    }

    fn drag_move_anchors(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (start, grab, began, segment): (Point, Point, bool, bool),
    ) -> Vec<Action> {
        let mut out = vec![];
        if !began {
            if p.distance(start) < cx.tol(3.0) {
                return out;
            }
            out.push(Action::Begin("Move".into()));
            self.state = State::MoveAnchors { start, grab, began: true, segment };
            self.anchor_snap = Some(PointSnap::moving(cx, || Targets::for_anchor_drag(cx.doc, cx.selection)));
            self.line_end = line_end_leave(cx, grab);
            // A segment held by a point along it lands its anchors on the grid (the box round
            // them, an edge on a gridline on each axis), not that point (#3835).
            let grid = segment && (cx.snap_to_grid || cx.snaps_to_pixel(PixelOp::Moving));
            self.partial_grid =
                grid.then(|| MoveSnap::grid_only(vectorcraft_effects::preview::anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure())));
        }
        let mut d = move_delta(start, p, ev.mods.shift, cx.constrain_angle);
        let unsnapped = d;
        // The grabbed anchor snaps and the others follow it. Shift keeps the move at its
        // angle, and the anchor slides along it onto what Smart Guides find there (#886). A
        // Cmd/Ctrl pressed during the drag suspends snapping until it is let go.
        self.guides.clear();
        let free = self.cmd.suspends_snapping(ev.mods);
        if !free
            && segment
            && let Some(grid) = &mut self.partial_grid
        {
            (d, self.guides) = if ev.mods.shift { grid.snap_along(cx, grab, d, false) } else { grid.snap(cx, grab, d, false) };
        } else if !free && let Some(snap) = &self.anchor_snap {
            let shift = ev.mods.shift.then(|| Leave::segment(cx, grab, true));
            let (q, guides) = snap.snap_from(cx, grab + (p - start), shift.as_ref().or(self.line_end.as_ref()));
            (d, self.guides) = (q - grab, guides);
        }
        self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
        self.moved = Some(d);
        out.push(Action::Preview("path.moveAnchors".into(), json!({"dx": d.x, "dy": d.y})));
        out
    }
    /// A press at `p` on the object hit (`h`) that moves the selection, held where the press took
    /// hold of it ([`hold_point`]): a point of the path's stroke, outline or edge also lands on
    /// the other art's paths (#8568).
    fn move_object(cx: &ToolContext, h: &Hit, p: Point, deselect: Option<NodeId>) -> State {
        let (hold, edge) = held_on_path(cx, h, p).map_or((p, false), |q| (q, true));
        State::MoveObject { start: p, grab: None, hold, edge, began: false, deselect }
    }
    fn drag_move_object(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (start, grab, hold, edge, began): (Point, Option<Point>, Point, bool, bool),
    ) -> Vec<Action> {
        let mut out = vec![];
        if !began {
            if p.distance(start) < cx.tol(3.0) {
                return out;
            }
            // With direct-selected anchors or segments in the selection, the drag moves
            // them and the objects selected whole (`path.moveAnchors`), as an anchor drag
            // does, while Alt is up; the other anchors of a partly selected path stay in
            // place. The history names the move or the copy at the end.
            self.partial_snap = (!cx.selection.anchors.is_empty()).then(|| PointSnap::moving(cx, || Targets::for_anchor_drag(cx.doc, cx.selection)));
            let grid = self.partial_snap.is_some() && grab.is_none() && (cx.snap_to_grid || cx.snaps_to_pixel(PixelOp::Moving));
            self.partial_grid =
                grid.then(|| MoveSnap::grid_only(vectorcraft_effects::preview::anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure())));
            let copy = ev.mods.alt && self.partial_snap.is_none();
            out.push(Action::Begin(if copy { "Copy".into() } else { "Move".into() }));
            self.state = State::MoveObject { start, grab, hold, edge, began: true, deselect: None };
            if grab.is_some() {
                // Alt can go down or up at any time: gather both while nothing has moved.
                self.anchor_snap = Some(PointSnap::moving(cx, || Targets::for_anchor_drag(cx.doc, cx.selection)));
                self.copy_snap = Some(PointSnap::moving(cx, || Targets::for_anchor_drag(cx.doc, &Selection::default())));
                // As a move with the Selection tool does ([`MoveSnap::new`]).
                let back = cx.smart_guides && !cx.snap_to_grid && cx.snap_to_last_location;
                self.last_location = back.then(|| (Targets::last_location(cx), selection_bounds(cx)));
            } else {
                self.move_snap = Some(if edge { MoveSnap::by_edge(cx) } else { MoveSnap::new(cx) });
            }
        }
        let mut d = move_delta(start, p, ev.mods.shift, cx.constrain_angle);
        let unsnapped = d;
        self.guides.clear();
        // A Cmd/Ctrl pressed during the drag suspends snapping until it is let go: the grid, Smart
        // Guides, Snap to Point and Snap to Last Location alike.
        let free = self.cmd.suspends_snapping(ev.mods);
        if !ev.mods.alt
            && let Some(snap) = &self.partial_snap
        {
            let held = grab.unwrap_or(hold);
            if !free && let Some(grid) = &mut self.partial_grid {
                (d, self.guides) = if ev.mods.shift { grid.snap_along(cx, held, d, false) } else { grid.snap(cx, held, d, false) };
            } else if !free {
                let shift = ev.mods.shift.then(|| Leave::segment(cx, held, true));
                let (q, guides) = snap.snap_from(cx, held + (p - start), shift.as_ref());
                (d, self.guides) = (q - held, guides);
            }
            self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
            self.moved = Some(d);
            out.push(Action::Preview("path.moveAnchors".into(), json!({"dx": d.x, "dy": d.y})));
            return out;
        }
        let snap = if ev.mods.alt { &self.copy_snap } else { &self.anchor_snap };
        let back = self.last_location.as_ref().filter(|_| !ev.mods.alt && !free).and_then(|(t, from)| t.snap_back(*from, d, cx.snap_tol()));
        if let (Some(_), Some(ov)) = (grab, back) {
            (d, self.guides) = (Vec2::ZERO, ov);
        } else if !free && let (Some(grab), Some(snap)) = (grab, snap) {
            let shift = ev.mods.shift.then(|| Leave::segment(cx, grab, true));
            let (q, guides) = snap.snap_from(cx, grab + (p - start), shift.as_ref());
            (d, self.guides) = (q - grab, guides);
        } else if !free && let Some(snap) = &mut self.move_snap {
            (d, self.guides) = if ev.mods.shift { snap.snap_along(cx, hold, d, ev.mods.alt) } else { snap.snap(cx, hold, d, ev.mods.alt) };
        }
        self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
        self.moved = Some(d);
        let mut params = json!({"matrix": matrix_json(craft_geom::Affine::translate(d)), "copy": ev.mods.alt});
        // An Alt-drag copy follows Draw Behind.
        if ev.mods.alt {
            params["drawBehind"] = json!(true);
        }
        out.push(Action::Preview("object.transform".into(), params));
        out
    }
    fn release_corner(&mut self, cx: &ToolContext, corner: CornerDrag) -> Vec<Action> {
        self.state = State::Idle;
        let before = self.corner_frame_before.take().unwrap_or_default();
        if !corner.adjusting()
            && corner
                .frame_layouts()
                .iter()
                .any(|(id, layout)| cx.doc.node(*id).and_then(vectorcraft_doc::LiveCorners::of).is_none_or(|live| live.sources() != layout))
        {
            return vec![];
        }
        let mut out = vec![];
        if corner.adjusting() {
            self.pending_frame_sources = corner.frame_sources();
            self.frame_layouts = corner.frame_layouts();
            let (frames, _) = replace_participating_frame_picks(before, corner.initial_frame_anchors());
            // Notify compares the committed layout with the saved one. Before Commit a deferred
            // preview still shows the original contour, so it cannot decide whether to remap.
            self.frame = frames;
        } else {
            let set_frame = corner.frame_set_selection();
            if let Some(id) = set_frame
                && cx.selection.objects != [id]
            {
                out.push(Action::Exec("select.set".into(), json!({"ids": [id.0]})));
            }
            let (mut frames, emptied) = replace_participating_frame_picks(before, corner.participating_frame_anchors(cx.doc));
            if let Some(id) = set_frame {
                frames.retain(|frame_id, _| *frame_id == id);
            }
            for id in emptied {
                if set_frame.is_none() && cx.selection.contains(id) {
                    out.push(Action::Exec("select.toggle".into(), json!({"id": id.0})));
                }
            }
            self.frame = frames;
        }
        out.extend(corner.finish());
        if !self.frame.is_empty() || !self.pending_frame_sources.is_empty() {
            out.push(Action::Notify(FRAME_PICKED.into()));
        }
        out
    }

    fn release_single_handle(&mut self, cx: &ToolContext, id: NodeId) -> Vec<Action> {
        let frame = cx.doc.node(id).is_some_and(is_area_type) && !self.frame.is_empty();
        self.state = State::Idle;
        self.guides.clear();
        let mut out = vec![Action::Commit];
        out.extend(self.pick_clicked_handle());
        if frame {
            out.push(Action::Notify(FRAME_PICKED.into()));
        }
        out
    }

    fn release_move(&mut self, cx: &ToolContext, began: bool) -> Vec<Action> {
        let deselect = match self.state {
            State::MoveObject { deselect, .. } => deselect,
            _ => None,
        };
        // The frame anchors a drag moved stay selected.
        let frame = matches!(self.state, State::TypeArea { .. }) && !self.frame.is_empty();
        let corners = match &self.state {
            State::TypeArea { corners, .. } if began => corners.clone(),
            _ => BTreeMap::new(),
        };
        self.pending_frame_sources = if frame { corners } else { BTreeMap::new() };
        self.state = State::Idle;
        self.guides.clear();
        (self.anchor_snap, self.copy_snap, self.move_snap) = (None, None, None);
        self.last_location = None;
        let group = self.click_group.take();
        // A click on one of several selected frame anchors selects it alone.
        if let (false, Some((id, anchor))) = (began, self.frame_click.take()) {
            self.frame = BTreeMap::from([(id, BTreeSet::from([anchor]))]);
            let mut out = vec![];
            if cx.selection.objects != [id] {
                out.push(Action::Exec("select.set".into(), json!({"ids": [id.0]})));
            }
            out.push(Action::Notify(FRAME_PICKED.into()));
            return out;
        }
        match (began, deselect, self.click.take(), self.click_segment.take()) {
            (true, ..) if frame => vec![Action::Commit, Action::Notify(FRAME_PICKED.into())],
            (true, ..) => vec![Action::Commit],
            (false, Some(id), _, _) => vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))],
            (false, None, Some((id, si, ai)), _) => {
                // The key anchor is on a path selected itself (`select.key`); a click on an anchor of
                // a path inside a selected group selects that anchor alone.
                if cx.selection.contains(id) && has_multiple_selected_anchors(cx) {
                    if cx.selection.key_anchor == Some((id, (si, ai))) {
                        vec![Action::Exec("select.key".into(), json!({}))]
                    } else {
                        vec![Action::Exec("select.key".into(), json!({"id": id.0, "anchor": [si, ai]}))]
                    }
                } else {
                    vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "set"}))]
                }
            }
            (false, None, None, Some((id, si, seg))) => {
                vec![Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[si, seg]]}))]
            }
            (false, None, None, None) => group.map(|g| Action::Exec("select.add".into(), json!({"ids": [g.0]}))).into_iter().collect(),
        }
    }
    fn release_marquee(&mut self, cx: &ToolContext, p: Point, (start, toggle, enclosed, whole): (Point, bool, bool, bool)) -> Vec<Action> {
        self.state = State::Idle;
        let r = Rect::from_points(start, p);
        if r.width() < cx.tol(3.0) && r.height() < cx.tol(3.0) {
            if toggle {
                return vec![];
            }
            self.frame.clear();
            (self.spine, self.spine_more) = (None, vec![]);
            return vec![Action::Exec("select.none".into(), json!({}))];
        }
        // With Group Selection's enclosed marquee, the tool selects the objects inside it
        // (members of groups too), each whole, as a click selects one; with Group Selection's
        // marquee or an Alt-marquee, every object it touches, each whole (#8047).
        if enclosed || whole || self.group {
            (self.spine, self.spine_more) = (None, vec![]);
            let mut touched = vectorcraft_doc::hit::marquee_in_view(cx.doc, r, cx.isolation, true, cx.outline, !cx.guides);
            let editable = cx.doc.editable();
            touched.retain(|id| editable(*id));
            let picked = if enclosed { crate::select::inside(cx, r, touched) } else { touched };
            let ids: Vec<Value> = picked.into_iter().map(|id| json!(id.0)).collect();
            let art = Action::Exec(if toggle { "select.toggle" } else { "select.set" }.into(), json!({ "ids": ids }));
            return std::iter::once(art).chain(crate::rulerguide::marquee_select(cx, r, enclosed)).collect();
        }
        // Anchors inside the rect, on editable paths inside isolation mode.
        let mut sel: Vec<(NodeId, Vec<AnchorRef>)> = vec![];
        // Guide paths only while guides can be picked: not while they are locked or hidden (#8538).
        walk_pickable(cx.doc, cx.isolation, |n| {
            if let NodeKind::Path { path, guide, .. } = &n.kind
                && (cx.guides || !*guide)
            {
                let v: Vec<AnchorRef> = path.anchors().filter(|(_, _, a)| r.contains(a.p)).map(|(s, i, _)| (s, i)).collect();
                if !v.is_empty() {
                    sel.push((n.id, v));
                }
            }
        });
        let editable = cx.doc.editable();
        // Direct Selection: the frame anchors of area type inside the rect are selected
        // (with Shift, toggled), and the type with them, whole.
        let mut framed: Vec<(NodeId, BTreeSet<AnchorRef>)> = vec![];
        if !self.group {
            walk_pickable(cx.doc, cx.isolation, |n| {
                if is_area_type(n)
                    && let Some(frame) = editable_path(n)
                {
                    let inside: BTreeSet<AnchorRef> = frame.anchors().filter(|(_, _, a)| r.contains(a.p)).map(|(s, i, _)| (s, i)).collect();
                    if !inside.is_empty() {
                        framed.push((n.id, inside));
                    }
                }
            });
            framed.retain(|(id, _)| editable(*id));
        }
        // Direct Selection: the mesh points inside the rect are picked (with Shift, toggled), and
        // their meshes selected whole; with Shift a mesh is toggled only when it gains its first
        // picked point or loses its last one.
        let mut meshed: Vec<NodeId> = vec![];
        // With Shift, the objects inside a selected group that gain their first picked point:
        // toggling one would take it out of the group's selection, so each is added instead.
        let mut joined: Vec<NodeId> = vec![];
        let joins = |id: NodeId, any: bool| toggle && any && !cx.selection.contains(id) && in_selection(cx, id);
        if !self.group {
            let mut inside: Vec<(NodeId, usize)> = vec![];
            walk_pickable(cx.doc, cx.isolation, |n| {
                if editable(n.id)
                    && let Some(grid) = grid_of(n)
                {
                    inside.extend(grid.points.iter().enumerate().filter(|(_, q)| r.contains(q.p)).map(|(i, _)| (n.id, i)));
                }
            });
            for (id, any) in self.mesh.marquee(&inside, toggle) {
                meshed.push(id);
                if joins(id, any) {
                    joined.push(id);
                } else if !toggle || cx.selection.contains(id) != any {
                    sel.push((id, vec![]));
                }
            }
        }
        // Direct Selection: the points of a selected blend's spine inside the rect are picked, on
        // the topmost such blend; with Shift they are toggled. The blend stays selected. A plain
        // marquee that holds none of them drops the points picked before.
        let mut spined: Option<NodeId> = None;
        let mut hit_spine = false;
        if !self.group {
            let found = selected_spines(cx).into_iter().find_map(|(id, path)| {
                let inside: BTreeSet<usize> = path.anchors().filter(|(s, _, a)| *s == 0 && r.contains(a.p)).map(|(_, i, _)| i).collect();
                (!inside.is_empty()).then_some((id, inside))
            });
            match found {
                Some((id, inside)) => {
                    hit_spine = true;
                    let held = self.spine.filter(|(h, _)| toggle && *h == id);
                    let before: BTreeSet<usize> = held.map(|(_, a)| self.spine_more.iter().copied().chain([a]).collect()).unwrap_or_default();
                    let picked: BTreeSet<usize> = if toggle { before.symmetric_difference(&inside).copied().collect() } else { inside };
                    let focus = held.map(|(_, a)| a).filter(|a| picked.contains(a)).or_else(|| picked.last().copied());
                    self.spine = focus.map(|a| (id, a));
                    self.spine_more = picked.into_iter().filter(|a| Some(*a) != focus).collect();
                    spined = Some(id);
                    if !toggle {
                        sel.push((id, vec![]));
                    }
                }
                None if !toggle => (self.spine, self.spine_more) = (None, vec![]),
                // With Shift, the blend holding the picked points stays selected with them.
                None => spined = self.spine.map(|(id, _)| id),
            }
        }
        let mut marked: BTreeMap<NodeId, BTreeSet<AnchorRef>> =
            if toggle { self.frame_anchors(cx).into_iter().map(|(id, v)| (id, v.into_iter().collect())).collect() } else { BTreeMap::new() };
        for (id, inside) in &framed {
            let set = marked.entry(*id).or_default();
            *set = if toggle { set.symmetric_difference(inside).copied().collect() } else { inside.clone() };
            let any = !set.is_empty();
            if !any {
                marked.remove(id);
            }
            // With Shift the type is toggled only when it gains its first selected frame
            // anchor or loses its last one.
            if joins(*id, any) {
                joined.push(*id);
            } else if !toggle || cx.selection.contains(*id) != any {
                sel.push((*id, vec![]));
            }
        }
        // Objects without anchors to pick (type, images, symbols…) are selected whole when
        // the marquee touches them, as with the Selection tool (#927).
        for id in vectorcraft_doc::hit::marquee_in_view(cx.doc, r, cx.isolation, true, cx.outline, !cx.guides) {
            let whole = cx.doc.node(id).is_some_and(|n| !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
            if whole && !sel.iter().any(|(s, _)| *s == id) && !framed.iter().any(|(f, _)| *f == id) && !meshed.contains(&id) && spined != Some(id) {
                sel.push((id, vec![]));
            }
        }
        sel.retain(|(id, _)| editable(*id));
        joined.retain(|id| editable(*id));
        // Direct Selection: a segment the marquee crosses with neither of its anchors inside it is
        // selected, as a click on it selects it (#4654).
        let mut crossed: Vec<(NodeId, Vec<AnchorRef>)> = vec![];
        if !self.group {
            walk_pickable(cx.doc, cx.isolation, |n| {
                if let NodeKind::Path { path, guide, .. } = &n.kind
                    && (cx.guides || !*guide)
                    && editable(n.id)
                {
                    let segs = crossed_segments(path, r);
                    if !segs.is_empty() {
                        crossed.push((n.id, segs));
                    }
                }
            });
        }
        self.frame = marked;
        let items: Vec<Value> = sel.iter().map(|(id, v)| json!({"id": id.0, "anchors": anchors_json(v)})).collect();
        let art = Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": if toggle { "toggle" } else { "set" }}));
        let joined: Vec<Value> = joined.iter().map(|id| json!({"id": id.0, "anchors": []})).collect();
        let join = (!joined.is_empty()).then(|| Action::Exec("select.anchorsMany".into(), json!({"items": joined, "mode": "add"})));
        let mode = if toggle { "toggle" } else { "add" };
        let segments = crossed
            .iter()
            .map(|(id, segs)| Action::Exec("select.segments".into(), json!({"id": id.0, "segments": anchors_json(segs), "mode": mode})));
        let guides = crate::rulerguide::marquee_select(cx, r, false);
        // Direct Selection: a marquee that reaches only linked PDF pages, which it selects whole,
        // says why it picks no anchor points.
        let only_pages = !self.group
            && !sel.is_empty()
            && sel.iter().all(|(id, v)| v.is_empty() && crate::xform::is_linked_page(cx, *id))
            && joined.is_empty()
            && crossed.is_empty()
            && meshed.is_empty()
            && framed.is_empty()
            && !hit_spine
            && guides.is_none();
        let mut out: Vec<Action> = std::iter::once(art).chain(join).chain(segments).chain(guides).collect();
        if only_pages {
            out.push(Action::Status(crate::xform::LINKED_PAGE.into()));
        }
        if !self.frame.is_empty() {
            out.push(Action::Notify(FRAME_PICKED.into()));
        }
        out
    }
}
