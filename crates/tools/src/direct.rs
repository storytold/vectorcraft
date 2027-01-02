//! Direct Selection (A), Group Selection and Shared Points tools.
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
//! undo step (with Arrow Keys Move Selected Handles on, [`ToolContext::arrow_keys_move_handles`],
//! the arrow keys nudge the picked handles too), marquee to select anchors (Shift-drag toggles them: the selected ones inside are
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
//! there mirrors the opposite handle, except with Cmd/Ctrl-Drag Scales Both Handles in Proportion
//! on ([`ToolContext::cmd_drag_scales_handles`]), where it scales both handles on their lines.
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
//! blend, the marquee pick several, which drag together, and which the arrow keys nudge while
//! only that blend is selected; a key object on a point moves with it),
//! drag its segments (a straight one moves its two points, a curved one bends) and, once a
//! point is clicked, its handles; and the points of selected gradient meshes
//! and of mesh and warp envelopes, and the anchors of a top object envelope's outline, and their
//! handles ([`MeshEdit`]): Shift-clicks and the marquee pick several,
//! a click on a gradient mesh's line picks its two ends and one inside a patch the four points
//! around it, a drag of picked points moves them all, with the anchors and objects picked together
//! with them, as a drag of those does, the arrow keys nudge them, and a solid fill
//! colour or the Transparency panel's opacity goes to a gradient mesh's picked points. Dragging a
//! corner or an edge of area
//! type's frame reshapes the type area (`text.reshapeArea`): the text reflows at its size. A click
//! on a frame anchor or a marquee selects frame anchors (Shift toggles them). While the selection
//! holds only area type with selected frame anchors, those show filled, a drag of one of them moves
//! them all, and the arrow keys nudge them; otherwise the type is selected whole. Dragging an anchor of type on
//! a path's path reshapes the path (`text.reshapePath`): the text reflows along it. A press on the
//! frame of area type, or on an anchor of its frame or of a path type's path, selects the type
//! path (`select.typePath`; Shift adds it) unless that type is already selected (for an area's
//! anchor, the one object selected), and so does Group
//! Selection's click on the frame: the fill and stroke commands then paint the type path.
//! Dragging the brackets of selected type on a path moves or flips it ([`crate::pathtype`]).
//! A press on a selected object's centre point (Attributes panel › Show Center) selects the object
//! whole, and a drag from it moves the object.
//! A click on an instance of a dynamic symbol selects the object of the symbol's art under the
//! pointer (`symbol.instance.selectPart`), outlined: the solid color Fill, Stroke, Color, Swatches
//! and Eyedropper changes then go to that object for this instance only, and a drag moves nothing.
//! A symbol instance nested in the art is picked the same way, for `symbol.replace`. The engine
//! refuses any object but a path, compound path, type or symbol instance. Alt and Shift pick the
//! instance whole, as for other objects.
//!
//! A press on the stroke of a path that isn't selected as a whole selects that segment's two anchors
//! (the fill, or Alt, selects the whole path); dragging the segment bends it if it's curved, else
//! moves its anchors. When both ends of a straight segment, of an edge of area type's frame or of a
//! gradient mesh's line are selected points already, the press keeps the selected points: a drag moves
//! them all, and a click selects the segment or the line's ends, or lets the frame's points go, on
//! release.
//!
//! Shared Points works as Direct Selection does, and a press on an anchor or a segment also picks
//! the anchors or segments of other visible, unlocked paths that lie on it, and a drag moves or bends
//! them together ([`crate::shared`]). Dragging a direction handle moves matching handles. Alt adds
//! anchors and Cmd (Ctrl elsewhere) deletes them where clipping masks show them. Alt held during a
//! drag of whole objects by one of their anchors or edges copies them without their neighbors.
//!
//! With Shared Points, a press on a fill, or on type or an image, picks nothing. A drag from it moves the selected
//! anchors, edges and objects, wherever it starts, and never copies them; with nothing selected it moves nothing. A
//! click there lets the selection go, as one on the empty canvas does, and a Shift-click keeps it
//! ([`DirectSelectionTool::press_fill`]). The edges that a press at the pointer would act on are marked in every shape,
//! and selected edges have a thicker line.

use std::borrow::Cow;
use std::cell::{Cell, LazyCell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Anchor, BezPath, CubicBez, ParamCurve, PathData, PathSeg, Point, Rect, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{
    AncestorClips, Hit, HitKind, HitOptions, WHOLE_SEGMENT, compound_part_hit, drawn_object, drawn_transform, hit_test, painted_stroke_hit,
    selected_hidden_at, symbol_part_at, symbol_part_outline_in_view, walk_drawn,
};
use vectorcraft_doc::live::SpineNumbering;
use vectorcraft_doc::segment_length::segment_length;
use vectorcraft_doc::{
    AnchorRef, Dash, Document, LineCap, Node, NodeId, NodeKind, SegmentRef, Selection, StrokeAlign, StrokeLayer, WidthProfile, symbol_overrides,
};

use crate::bbox::move_delta;
use crate::corners::{self, CornerDrag};
use crate::distort::perspective::PerspectiveGrid;
use crate::fit_text::{TrackingDrag, tracking_overlays};
use crate::guides::{HandleHover, HandleSnap, HoverScope, Leave, PointSnap, Targets};
use crate::meshedit::{EditPoints, LetGo, MeshEdit, is_gradient_mesh, moved_grid_at};
use crate::pathtype::{self, BracketDrag};
use crate::rulerguide::GuideEdit;
use crate::select::{
    MoveSnap, center_still_held, edge_still_held, held_on_path, hit_center, hold_point, is_area_type, is_path_type, matrix_json,
    opens_for_deselection, release_guide_at, selection_bounds, unselected_center_at,
};
use crate::shared::{self, EdgeHover, EdgePress, Followers, Joined, PointEdit, SharedSegment, TakenAlong, Twins};
use crate::{Action, Cursor, Mods, Overlay, PixelOp, PointerEvent, PointerKind, PressCmd, ScreenFrame, Tool, ToolContext, ToolKey, drawn, marks};

/// An ordinary path's handle drag keeps its owner across previews, which each start at Begin.
#[derive(Clone, Debug)]
struct HandleDrag {
    at: Point,
    last: Point,
    handle: Point,
    offset: Vec2,
    /// From the pointer to the handle's end, without any snap: where the press took hold of it when
    /// the drag begins with Space held, which carries the end along, and nothing when it begins as
    /// an ordinary drag, which puts the end on the pointer. None before the first drag, unless the press
    /// also resized the path ([`Tool::press_shown`]): the drag then keeps the end as far from the pointer.
    grab: Option<Vec2>,
    space: bool,
    independent: bool,
    /// How the opposite handle goes with this one ([`DirectSelectionTool::pairing`]).
    pairing: Option<Pairing>,
    translated: bool,
}

/// What a Cmd/Ctrl drag of a direction handle does with the opposite one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pairing {
    /// It mirrors the dragged handle.
    Mirror,
    /// Both keep their lines and scale by one factor ([`ToolContext::cmd_drag_scales_handles`]).
    Scale,
}

impl Pairing {
    /// The param of the commands that place a handle which asks for it.
    fn param(self) -> &'static str {
        match self {
            Self::Mirror => "symmetric",
            Self::Scale => "proportional",
        }
    }
}

/// A direction handle of a path: (subpath, anchor, outgoing).
pub(crate) type HandleRef = (usize, usize, bool);

/// The picked direction handles, each path with its handles.
pub(crate) type PickedHandles = BTreeMap<NodeId, BTreeSet<HandleRef>>;

/// What [`DirectSelectionTool::notify`] hears after a press picked direction handles or a drag
/// moved them: the picks stay at the revision that follows.
const HANDLES_PICKED: &str = "handles";

/// `picked` as a list, each handle with its path.
fn listed_handles(picked: &PickedHandles) -> Vec<(NodeId, HandleRef)> {
    picked.iter().flat_map(|(id, set)| set.iter().map(|h| (*id, *h))).collect()
}

/// The params of `path.moveHandles` moving `items` by `d` on the canvas; `independent` makes each
/// of their anchors a corner, and `shared` keeps the anchors that share a place alike.
/// The handles of the anchors `follow` follow those that turn.
fn move_handles_params(cx: &ToolContext, items: &[(NodeId, HandleRef)], follow: &Followers, d: Vec2, independent: bool, shared: bool) -> Value {
    let mut params = json!({"handles": handles_json(items), "dx": d.x, "dy": d.y, "independent": independent});
    if shared {
        params["shared"] = json!(true);
    }
    let params = shared::with_followers(params, follow);
    drawn::on_canvas(cx, items.iter().map(|(id, _)| *id).chain(follow.paths()), params)
}

/// What [`DirectSelectionTool::notify`] hears after the release of a drag that copies objects while mesh points
/// are picked: once the copies are selected, the points picked on the originals are let go.
const MESHES_COPIED: &str = "meshesCopied";

/// A press on a direction handle's end of an ordinary path, kept until its release: a release
/// without a drag picks the handle ([`DirectSelectionTool::handles`]).
#[derive(Clone, Debug)]
struct HandlePress {
    /// The pressed handle, then the same handle of the anchors that share its place
    /// ([`shared::handles_with`]): a click picks them all.
    handles: Vec<(NodeId, HandleRef)>,
    at: Point,
    shift: bool,
    /// The pointer went past the drag distance from `at`.
    moved: bool,
    /// The picked handles when the press began.
    picked: PickedHandles,
    /// A pairing Cmd/Ctrl press ([`DirectSelectionTool::pairs`]) on one of several picked handles:
    /// they stay picked after its drag.
    keeps_picks: bool,
}

#[derive(Clone, Debug)]
enum State {
    Idle,
    /// A fill press while only ruler guides are selected.
    FillWithGuide {
        start: Point,
    },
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
        /// The segments of other paths that bend with it ([`shared::segments_with`]).
        with: Vec<SharedSegment>,
    },
    Handle {
        id: NodeId,
        si: usize,
        ai: usize,
        out: bool,
        drag: Option<HandleDrag>,
        /// The same handle of other anchors, which moves with it ([`shared::handles_with`]).
        with: Vec<(NodeId, HandleRef)>,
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
    /// The round handle at the end of text that follows a path.
    Tracking(Box<TrackingDrag>),
    /// Dragging a point of a blend's spine from `from`, by itself or by a straight segment that
    /// starts at it, with the other picked points.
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
        origin: Point,
    },
    /// Dragging a mesh point or handle ([`MeshEdit`]).
    Mesh,
    /// Dragging anchors of area type's frames (a corner, the two ends of an edge, or the selected
    /// frame anchors), or an anchor of type on a path's path: each object with its anchors.
    TypeArea {
        items: FrameAnchors,
        start: Point,
        began: bool,
        deselect: Option<NodeId>,
    },
}

/// Anchors of the frames of area type (or of the path of type on a path), each object with its
/// anchors.
type FrameAnchors = Vec<(NodeId, Vec<AnchorRef>)>;

/// What [`DirectSelectionTool::notify`] hears after a press or a marquee selected frame anchors:
/// the selected objects to keep them with.
const FRAME_PICKED: &str = "frameAnchors";

/// The params of `text.reshapeArea` or `text.reshapePath` moving `items` by `d` on the canvas.
fn reshape_params(cx: &ToolContext, items: &[(NodeId, Vec<AnchorRef>)], d: Vec2) -> Value {
    let params = match items {
        [(id, anchors)] => json!({"id": id.0, "anchors": anchors_json(anchors), "dx": d.x, "dy": d.y}),
        _ => {
            let items: Vec<Value> = items.iter().map(|(id, v)| json!({"id": id.0, "anchors": anchors_json(v)})).collect();
            json!({"items": items, "dx": d.x, "dy": d.y})
        }
    };
    drawn::on_canvas(cx, items.iter().map(|(id, _)| *id), params)
}

/// The params of `text.reshapeArea` moving the selected frame anchors `items` by `d` on the canvas
/// and the selected ruler guides by `guides`.
fn picked_frame_params(cx: &ToolContext, items: &[(NodeId, Vec<AnchorRef>)], d: Vec2, guides: Vec2) -> Value {
    let mut params = reshape_params(cx, items, d);
    if !cx.selection.guides.is_empty() {
        params["guides"] = json!([guides.x, guides.y]);
    }
    params
}

/// The preview of a drag that moves the direct-selected anchors, the ones in `joined` with them, and
/// the objects selected whole by `d` on the canvas; of the meshes `points` lists, only those points.
fn move_selected_anchors(cx: &ToolContext, d: Vec2, joined: &Joined, points: &[Value]) -> Action {
    let mut params = json!({"dx": d.x, "dy": d.y});
    if !points.is_empty() {
        params["meshPoints"] = json!(points);
    }
    if !joined.is_empty() {
        params["with"] = joined.items().into();
    }
    let mesh_ids = points.iter().filter_map(|item| item.get("id")?.as_u64().map(NodeId));
    let selection = cx.interaction_base.map_or(cx.selection, |(selection, _)| selection);
    let moving = selection.objects.iter().chain(selection.anchors.keys()).copied().chain(joined.paths()).chain(mesh_ids);
    Action::Preview("path.moveAnchors".into(), drawn::on_canvas(cx, moving, params))
}

/// How far (pt) a snap must move a dragged point for the arrow to say it snapped.
const SNAPPED: f64 = 1e-9;
/// The radius in screen points of the ring drawn by Highlight anchors on mouse over.
/// The ring clears the corners of the largest anchor square (9 screen points wide at
/// Selection & Anchor Display › Size 7).
const HOVER_RING: f64 = 7.0;

/// Whether a drag step snapped: the snapped move `d` left where the pointer alone put it
/// (`unsnapped`). With Shift the constraint (General › Constrain Angle) moves it too, so only a
/// smart-guide snap changes the arrow then. Dotted grid marks do not affect the cursor.
fn snapped(d: Vec2, unsnapped: Vec2, shift: bool, guides: &[Overlay]) -> bool {
    if shift { guides.iter().any(|guide| !matches!(guide, Overlay::GridSnapGuide { .. })) } else { (d - unsnapped).hypot() > SNAPPED }
}

/// The anchor or mesh point a hover can mark.
#[derive(Clone, Copy)]
struct HoverPoint {
    /// The object that owns the point.
    owner: NodeId,
    /// What the owner was selected with when the point was picked ([`selected_with`]).
    selected_with: Option<NodeId>,
    /// Where the masks around the owner counted from then ([`masks_from`]).
    masks_from: Option<NodeId>,
    /// The position of the marked point.
    point: Point,
    /// The pointer position in document coordinates.
    pointer: Point,
    /// The modifier keys held then.
    mods: Mods,
    /// The view frame in which the tool picks the point.
    screen: Option<ScreenFrame>,
    /// Outline view, the isolated object and stroke trimming when the point was picked.
    scope: HoverScope,
}

/// What decides whether a press still takes a marked point ([`DirectSelectionTool::still_picked`]).
#[derive(Clone, Copy, PartialEq)]
struct HoverCheck {
    revision: (u64, u64),
    /// Where the masks around the point's owner count from ([`masks_from`]).
    masks_from: Option<NodeId>,
    /// What a press can hit, such as guides, and how far it reaches.
    options: HitOptions,
    /// How far a press reaches for a point.
    point_tol: f64,
    /// Whether several selected anchors show their handles, whose ends take a press first.
    handles_multiple: bool,
}

pub struct DirectSelectionTool {
    group: bool,
    /// The Shared Points tool: a press picks, and a drag moves, the anchors and segments of other
    /// paths that lie on the pressed one ([`crate::shared`]).
    shared: bool,
    state: State,
    /// How far the handle of a type path or of a blend's spine being dragged lies from where the press found it
    /// ([`Tool::press_shown`]).
    handle_offset: Vec2,
    /// How far the move's last preview carried the anchors or the objects ([`Tool::readout`]).
    moved: Option<Vec2>,
    /// The spine point last clicked (blend, anchor): its handles show and can be dragged.
    spine: Option<(NodeId, usize)>,
    /// Other points of that spine picked with it (Shift-click adds or takes one away, and a
    /// marquee picks those inside it); dragging
    /// a picked point moves them all (#5285).
    spine_more: Vec<usize>,
    /// What the numbers of that spine's points stood for when they were picked, or those of the spine with the
    /// pressed segment ([`DirectSelectionTool::spine_renumbered`]).
    spine_numbers: Option<SpineNumbers>,
    /// The document and the revision under its preview at which the pressed spine's numbers last held
    /// ([`DirectSelectionTool::pressed_spine_renumbered`]).
    spine_checked: Option<(u64, u64)>,
    spine_pin: Option<SpinePin>,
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
    /// The last preview of the drag of whole objects showed a copy ([`ToolContext::drag_copies`]).
    move_copies: bool,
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
    hover: Option<HoverPoint>,
    /// What [`Self::still_picked`] found for `hover`.
    hover_checked: Cell<Option<(HoverCheck, bool)>>,
    /// A visible direction-handle tip that would take a press, with its view and revision.
    handle_hover: Option<HandleHover>,
    segment_hover: Option<SegmentEdit>,
    /// With Shared Points, the edges a press at the pointer acts on.
    edge_hover: Option<EdgeHover>,
    /// What a drag from a modified segment press starts, found when the press was made on art shown before an edit it
    /// entered ([`Tool::press_shown`]).
    segment_drag: Option<(State, Vec<Action>)>,
    guide: GuideEdit,
    /// The already selected anchor the press landed on: a click (no drag) selects it alone, as a
    /// drag moves every selected anchor with it.
    click: Option<(NodeId, usize, usize)>,
    /// What a click on the anchor `click` does, found when the press was made on art shown before an edit it entered
    /// ([`Tool::press_shown`]), and the document's revision after that edit.
    shown_click: Option<((u64, u64), Vec<Action>)>,
    /// A click on a segment of a whole path, or on a straight one between two selected anchors, picks
    /// the segment on release; a drag moves the whole path, or everything selected.
    click_segment: Option<(NodeId, usize, usize)>,
    /// The revision `click_segment` counts at: a change between the press and the release can number
    /// the segments anew, and the click then selects nothing.
    click_revision: (u64, u64),
    /// The anchors that joined the move in progress as it began ([`shared::take_along`]).
    joined: Joined,
    /// The other anchors at the places of the anchors whose handles the drag in progress moves or turns, and those on
    /// the edges it changes ([`shared::handles_with`], [`shared::beside_segments`]).
    follow: Followers,
    /// The paths with anchors or segments selected when the move began.
    moving_paths: BTreeSet<NodeId>,
    /// The mesh points that move with the selection in the move in progress, as they were when it began
    /// ([`MeshEdit::moving_with_selection`]): while Alt copies, the selection is the copies.
    moving_points: Vec<Value>,
    /// An Alt-press keeps mesh picks available until it ends as a click or copy.
    alt_move_press: bool,
    /// A Group Selection click, or an Alt-click on a path selected whole, adds this enclosing
    /// group on release. A drag keeps the selection; an Alt-drag still copies it.
    click_group: Option<NodeId>,
    /// The press in progress was made with Shared Points on a fill ([`Self::press_fill`]), and whether a click there keeps
    /// the selection.
    fill_press: Option<bool>,
    /// The selected anchors of area type's frames, picked by a click or a marquee: they show
    /// filled, a drag of one moves them all, and the arrow keys nudge them. They stay selected
    /// while the document and its selection are at `frame_revision`, the revision after they were
    /// picked or the tool last moved them.
    frame: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    frame_revision: (u64, u64),
    /// The already selected frame anchor the press landed on without Shift: a click (no drag)
    /// selects it alone, as a drag moves every selected frame anchor with it.
    frame_click: Option<(NodeId, AnchorRef)>,
    /// The press landed on a frame edge between two selected frame anchors: a click (no drag) lets the
    /// selected frame anchors go, as a drag moves them all.
    frame_edge_click: bool,
    /// The mesh points picked before the press, without Shift: a press on a mesh line or patch whose
    /// points are all among them keeps them ([`Self::press_mesh_part`]).
    mesh_picks: Option<LetGo>,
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
    /// held: it does not take a dragged handle's opposite one along. Once Cmd/Ctrl is let go,
    /// pressing it again does.
    /// A Cmd/Ctrl held since the press, lent or not, does not suspend a move's snapping either.
    cmd: PressCmd,
}

impl DirectSelectionTool {
    fn segment_edit_at(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<SegmentEdit> {
        if self.group || self.cmd.lent || SegmentOperation::from_mods(mods).is_none() || self.press_comes_before_segment(cx, p, mods) {
            return None;
        }
        let hit = hit_test(cx.doc, p, cx.selection_hit_options())?;
        SegmentEdit::at(cx, &hit, p, mods)
    }

    /// Whether one of the controls that take a press before an ordinary path segment is at `p`. This also
    /// keeps Cmd/Ctrl borrowing consistent with the preview.
    fn press_comes_before_segment(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        let point = cx.point_tol();
        self.press_comes_before_edge_edit(cx, p, mods)
            || hit_center(cx, p, point).is_some()
            || hit_spine_point(cx, p, point).is_some()
            || hit_frame_edge(cx, p, cx.pick_tol()).is_some()
            || spine_segment_drag(cx, p, mods, self.spine_pick(cx), &self.spine_more, || hit_test(cx.doc, p, cx.selection_hit_options())).is_some()
            || crate::rulerguide::guide_at(cx, p).is_some()
    }

    /// Whether a handle, an anchor or another control takes an Alt-press of Shared Points at `p` before an edge.
    fn press_comes_before_edge_edit(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        let point = cx.point_tol();
        hit_handle(cx, p, point).is_some()
            || hit_anchor(cx, p, point).is_some()
            || self.press_comes_before_mesh_point(cx, p, mods)
            || self.mesh.hit(cx, &cx.selection.objects, p).is_some()
    }

    /// The edge a press at `p` acts on, and what it does there: Shared Points marks it in every shape that has it.
    /// `edit`: the segment that a click deletes or straightens.
    fn edge_under(&self, cx: &ToolContext, p: Point, mods: Mods, edit: Option<SegmentEdit>) -> Option<((NodeId, SegmentRef), EdgePress)> {
        if !self.shared {
            return None;
        }
        if let Some(edit) = edit {
            return Some(((edit.id, (edit.subpath, edit.segment)), EdgePress::Edit));
        }
        match self.point_edit(mods) {
            Some(PointEdit::Delete) => None,
            Some(PointEdit::Add) => {
                let (id, si, seg, t) = edge_at(cx, p).filter(|(id, ..)| shared::applies(cx, *id))?;
                (!self.press_comes_before_edge_edit(cx, p, mods)).then_some(((id, (si, seg)), EdgePress::Add(t)))
            }
            None if mods.alt || mods.cmd && !self.cmd.lent && !self.keeps_cmd_press(cx, p, mods) => None,
            None => {
                let hit = hit_test(cx.doc, p, cx.selection_hit_options()).filter(|h| matches!(h.kind, HitKind::Stroke | HitKind::Outline))?;
                let id = compound_part_hit(cx.doc, hit.leaf, p, cx.pick_tol()).unwrap_or(hit.leaf);
                let s = segment_at(cx, id, p)?;
                (!self.press_comes_before_segment(cx, p, mods)).then_some(((id, (s.si, s.seg)), EdgePress::Pick))
            }
        }
    }

    /// The marks of Shared Points on edges: the selected ones, and those a press at the pointer acts on. None with
    /// the edges hidden (View › Hide Edges).
    fn edge_overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.shared || !cx.edges {
            return vec![];
        }
        let mut out = shared::selected_edges(cx);
        if matches!(self.state, State::Idle) {
            out.extend(self.edge_hover.iter().flat_map(|hover| hover.overlays(cx)));
        }
        out
    }

    /// Whether a handle drag with `ev`'s modifiers takes the opposite handle along: Cmd/Ctrl held
    /// without Alt, unless it is still the press that lent this tool for one gesture while another
    /// tool, such as the Pen, is chosen.
    fn pairs(&self, ev: &PointerEvent) -> bool {
        ev.mods.cmd && !ev.mods.alt && !self.cmd.lent
    }

    /// How a handle drag with `ev`'s modifiers takes the opposite handle along ([`Self::pairs`]):
    /// mirrored, or scaled with it when [`ToolContext::cmd_drag_scales_handles`] is on.
    fn pairing(&self, cx: &ToolContext, ev: &PointerEvent) -> Option<Pairing> {
        self.pairs(ev).then_some(if cx.cmd_drag_scales_handles { Pairing::Scale } else { Pairing::Mirror })
    }

    /// Where the handle of anchor `handle` (path, subpath, anchor) goes with the pointer at `p`: snapped, or `p` itself with no
    /// guides while both handles scale, which stay on their lines whatever is near them.
    fn snap_handle(&mut self, cx: &ToolContext, handle: (NodeId, usize, usize), p: Point, shift: bool, pairing: Option<Pairing>) -> Point {
        if pairing == Some(Pairing::Scale) {
            self.snapped = false;
            self.guides.clear();
            return p;
        }
        let (q, guides) = self.handle_snap.snap(cx, handle, p, shift);
        self.snapped = snapped(q.to_vec2(), p.to_vec2(), shift, &guides);
        self.guides = guides;
        q
    }

    /// The Shared Points tool.
    pub fn shared_points() -> Self {
        Self { shared: true, ..Self::new(false) }
    }

    /// `cx` as the tool reads it ([`shared::tool_context`] for Shared Points).
    fn context<'a>(&self, cx: &ToolContext<'a>) -> ToolContext<'a> {
        if self.shared { shared::tool_context(cx) } else { ToolContext { ..*cx } }
    }

    /// The segments of other paths that lie on segment `segment` of path `id` and go with it. None but for Shared Points.
    fn segments_with(&self, cx: &ToolContext, id: NodeId, segment: (usize, usize)) -> Vec<SharedSegment> {
        if self.shared { shared::segments_with(cx, id, segment) } else { vec![] }
    }

    /// The handles that are the same as one of `handles` in other anchors, those `picked` on their own anchor included,
    /// and the other anchors there ([`shared::handles_with`]). None but for Shared Points.
    fn handles_with(&self, cx: &ToolContext, handles: &[(NodeId, HandleRef)], picked: &PickedHandles) -> Twins {
        if self.shared { shared::handles_with(cx, handles, picked) } else { Twins::default() }
    }

    /// The anchor edit available to Shared Points when it is the active tool.
    fn point_edit(&self, mods: Mods) -> Option<PointEdit> {
        PointEdit::from_mods(mods).filter(|_| self.shared && !self.cmd.lent)
    }

    /// The anchor edit a press at `p` makes ([`Self::point_edit`]). None over a control that takes the press before it.
    fn edits_points_at(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<PointEdit> {
        self.point_edit(mods).filter(|_| {
            !self.press_comes_before_mesh_point(cx, p, mods)
                && self.mesh.hit(cx, &cx.selection.objects, p).is_none()
                && hit_handle(cx, p, cx.point_tol()).is_none()
        })
    }

    /// Add or delete shared anchors in one undo step. Return no action if there is nothing to edit.
    fn press_point_edit(cx: &ToolContext, p: Point, edit: PointEdit) -> Option<Action> {
        let anchor = hit_anchor(cx, p, cx.point_tol()).map(|(id, si, ai, _)| (id, (si, ai)));
        match (edit, anchor) {
            (_, Some((id, _))) if !shared::applies(cx, id) => None,
            (PointEdit::Delete, Some((id, anchor))) => Some(shared::remove_anchors(cx, id, anchor)),
            (PointEdit::Delete, None) => None,
            (PointEdit::Add, Some((id, anchor))) => shared::add_at_anchor(cx, id, anchor),
            (PointEdit::Add, None) => edge_at(cx, p).filter(|(id, ..)| shared::applies(cx, *id)).map(|edge| shared::add_anchor(cx, edge)),
        }
    }

    /// The anchors that join a move of the selected ones as it begins ([`shared::take_along`]). None but for Shared Points.
    fn take_along(&self, cx: &ToolContext) -> TakenAlong {
        if self.shared {
            return shared::take_along(cx);
        }
        TakenAlong { joined: Joined::default(), selection: cx.selection.clone(), changing: cx.selection.clone() }
    }

    /// Direct Selection, or Group Selection with `group`. [`Self::shared_points`] makes the Shared Points tool.
    pub fn new(group: bool) -> Self {
        Self {
            group,
            shared: false,
            state: State::Idle,
            handle_offset: Vec2::ZERO,
            moved: None,
            spine: None,
            spine_more: vec![],
            spine_numbers: None,
            spine_checked: None,
            spine_pin: None,
            mesh: MeshEdit::default(),
            guides: vec![],
            anchor_snap: None,
            line_end: None,
            copy_snap: None,
            move_copies: false,
            last_location: None,
            handle_snap: HandleSnap::default(),
            move_snap: None,
            partial_snap: None,
            partial_grid: None,
            snapped: false,
            hover: None,
            hover_checked: Cell::default(),
            handle_hover: None,
            segment_hover: None,
            edge_hover: None,
            segment_drag: None,
            guide: GuideEdit::default(),
            click: None,
            shown_click: None,
            click_segment: None,
            click_revision: (0, 0),
            joined: Joined::default(),
            follow: Followers::default(),
            moving_paths: BTreeSet::new(),
            moving_points: vec![],
            alt_move_press: false,
            click_group: None,
            fill_press: None,
            frame: BTreeMap::new(),
            frame_revision: (0, 0),
            frame_click: None,
            frame_edge_click: false,
            mesh_picks: None,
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
    /// With [`ToolContext::arrow_keys_move_handles`] on, those a move left on their own anchor too:
    /// the next arrow key takes them off it again, and their ring shows there until then.
    fn picked_handles(&self, cx: &ToolContext) -> PickedHandles {
        let dragging = matches!(self.state, State::Handles { began: true, .. });
        if self.group || self.handles.is_empty() || (!dragging && cx.revision != self.handles_revision) {
            return BTreeMap::new();
        }
        let mut v = PickedHandles::new();
        for (id, si, ai, a) in handle_anchors(cx) {
            let Some(set) = self.handles.get(&id) else { continue };
            let Some(NodeKind::Path { path, .. }) = cx.doc.node(id).map(|n| &n.kind) else { continue };
            for (out, has) in [(false, a.has_in()), (true, a.has_out())] {
                let handle = (si, ai, out);
                if set.contains(&handle) && (has || cx.arrow_keys_move_handles && shown_on_anchor(cx, id, path, handle)) {
                    v.entry(id).or_default().insert(handle);
                }
            }
        }
        v
    }

    /// An arrow key's nudge of the picked direction handles, with
    /// [`ToolContext::arrow_keys_move_handles`] on: the params of the `path.moveHandles` that a drag
    /// of them by the same offset sends. `None` with Alt, which nudges a copy of the selection.
    fn handle_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Value> {
        if !cx.arrow_keys_move_handles || mods.alt || !matches!(self.state, State::Idle) {
            return None;
        }
        let d = cx.arrow_nudge(key, mods)?;
        let mut items = listed_handles(&self.picked_handles(cx));
        if items.is_empty() {
            return None;
        }
        let twins = self.handles_with(cx, &items, &self.handles);
        items.extend(twins.handles);
        Some(move_handles_params(cx, &items, &twins.follow, d, false, self.shared))
    }

    /// What an arrow key does to the points and handles this tool picked. `None` when it moves none of them.
    fn nudge_picked(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Vec<Action>> {
        if let Some(params) = self.handle_nudge(cx, key, mods) {
            return Some(vec![Action::Exec("path.moveHandles".into(), params), Action::Notify(HANDLES_PICKED.into())]);
        }
        if let Some(out) = self.mesh_nudge(cx, key, mods) {
            return Some(out);
        }
        if let Some(nudge) = self.selection_nudge(cx, key, mods) {
            return Some(vec![nudge]);
        }
        if let Some((items, d)) = self.frame_nudge(cx, key, mods) {
            // The guides keep to the page's axes, as `object.nudge` moves them.
            let guides = ToolContext { constrain_angle: 0.0, ..*cx }.arrow_nudge(key, mods).unwrap_or(d);
            let params = picked_frame_params(cx, &items, d, guides);
            return Some(vec![Action::Exec("text.reshapeArea".into(), params), Action::Notify(FRAME_PICKED.into())]);
        }
        let (id, params) = self.spine_nudge(cx, key, mods)?;
        self.spine_pin = None;
        self.remember_spine_pin(cx, id, true);
        let mut out = vec![Action::Exec("object.blend.spine.moveAnchor".into(), params)];
        out.extend(self.spine_pin_notification());
        Some(out)
    }

    /// The selected frame anchors that still apply, each object with its anchors. They apply while
    /// nothing else changed the document or the selection since they were picked (a drag of them
    /// changes it as it goes), and only while no other object is selected: every selected object is
    /// editable area type with selected frame anchors, and no path anchors are selected. Otherwise
    /// the type is selected whole. Selected ruler guides move with the anchors
    /// ([`picked_frame_params`]).
    fn frame_anchors(&self, cx: &ToolContext) -> FrameAnchors {
        let dragging = matches!(self.state, State::TypeArea { began: true, .. });
        if self.group || self.frame.is_empty() || (!dragging && cx.revision != self.frame_revision) || !cx.selection.anchors.is_empty() {
            return vec![];
        }
        let editable = cx.doc.editable();
        let v: FrameAnchors = self
            .frame
            .iter()
            .filter_map(|(id, set)| {
                let n = cx
                    .doc
                    .node(*id)
                    .filter(|n| cx.selection.contains(*id) && is_area_type(n) && editable(*id) && in_scope(cx.doc, cx.isolation, *id))?;
                let frame = editable_path(n)?;
                let v: Vec<AnchorRef> =
                    set.iter().copied().filter(|(si, ai)| frame.subpaths.get(*si).is_some_and(|sp| *ai < sp.anchors.len())).collect();
                (!v.is_empty()).then_some((*id, v))
            })
            .collect();
        if v.len() == cx.selection.objects.len() { v } else { vec![] }
    }

    /// The params of a drag that moves the frame or type path anchors `items` by `d` on the canvas:
    /// selected frame anchors carry the selected ruler guides along.
    fn drag_frame_params(&self, cx: &ToolContext, items: &[(NodeId, Vec<AnchorRef>)], d: Vec2) -> Value {
        if self.frame_anchors(cx).is_empty() { reshape_params(cx, items, d) } else { picked_frame_params(cx, items, d, d) }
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

    /// An arrow key's nudge of the picked points of the selected meshes. `None` when they move with the rest of the
    /// selection, which the window nudges with them ([`Tool::nudged_mesh_points`]).
    fn mesh_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Vec<Action>> {
        if !matches!(self.state, State::Idle) || self.mesh.takes_selection_along(cx) {
            return None;
        }
        self.mesh.nudge(cx, key, mods, &|id| cx.selection.contains(id))
    }

    /// The nudge of the selection by an arrow key when picked mesh points move with it, as the app's window runs it.
    /// The tool leaves the key to the window ([`Self::mesh_nudge`]), and gets it only without one. Alt copies whole
    /// objects, so no point moves then.
    fn selection_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Action> {
        let points = self.nudged_mesh_points(cx);
        if points.is_empty() {
            return None;
        }
        let (dx, dy) = match key {
            ToolKey::Left => (-1, 0),
            ToolKey::Right => (1, 0),
            ToolKey::Up => (0, -1),
            ToolKey::Down => (0, 1),
            _ => return None,
        };
        let mut params = json!({"dx": dx, "dy": dy, "big": mods.shift, "fine": mods.cmd, "copy": mods.alt});
        let anchors = !cx.selection.anchors.is_empty();
        if !mods.alt || anchors {
            params["meshPoints"] = points.into();
        }
        let along = if !mods.alt || anchors { self.nudged_along(cx) } else { vec![] };
        if !along.is_empty() {
            params["with"] = along.into();
        }
        Some(Action::Exec("object.nudge".into(), drawn::transform_on_canvas(cx, params)))
    }

    /// An arrow key's nudge of the picked points of the selected blend's spine: the blend and the
    /// params of `object.blend.spine.moveAnchor`. `None` when more than that blend is selected
    /// (another object, anchors or a ruler guide), and the arrow keys then move the selection.
    /// `None` with Alt too, which nudges a copy of the selection.
    fn spine_nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<(NodeId, Value)> {
        if mods.alt || !matches!(self.state, State::Idle) {
            return None;
        }
        let d = cx.arrow_nudge(key, mods)?;
        let (id, anchor) = self.spine_pick(cx)?;
        let alone = cx.selection.objects == [id] && cx.selection.anchors.is_empty() && cx.selection.guides.is_empty();
        if !alone || !cx.editable_in_isolation()(id) {
            return None;
        }
        let from = spine_anchor(cx, (id, anchor))?.p;
        Some((id, self.move_spine_params(cx, id, anchor, from + d)))
    }

    /// The params of `object.blend.spine.moveAnchor` moving point `anchor` of blend `id`'s spine to
    /// `to`, with the other picked points.
    fn move_spine_params(&self, cx: &ToolContext, id: NodeId, anchor: usize, to: Point) -> Value {
        let mut params = json!({"id": id.0, "anchor": anchor, "x": to.x, "y": to.y});
        let spine = spine_path(cx, id);
        let count = spine.as_ref().and_then(|sp| sp.subpaths.first()).map_or(0, |sp| sp.anchors.len());
        let with: Vec<usize> = self.spine_more.iter().copied().filter(|a| *a < count).collect();
        if !with.is_empty() {
            params["with"] = json!(with);
        }
        params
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

/// The spine point under `p` that no mask hides ([`Masks`]): (blend, anchor, where it is). While one
/// of a blend's key objects is selected, the canvas marks its whole spine, so each point of it counts;
/// for a key that is itself a blend, the canvas marks that blend's spine instead.
///
/// The spine stays at the blend's own place, also where geometry effects draw the blend elsewhere
/// ([`drawn_by_effects`]). The canvas shows only the spine of a blend that is selected or has a
/// selected key, so any other blend that such effects draw takes the press only where its art is
/// drawn frontmost under `p`, whatever the preferences for selecting objects are.
fn hit_spine_point(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, Point)> {
    let masks = Masks::new(cx);
    let is_blend = |id: NodeId| cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }));
    let under = std::cell::LazyCell::new(|| {
        let drawn = vectorcraft_doc::hit::HitOptions { path_only: false, type_path_only: false, painted_live_art_only: true, ..cx.hit_options() };
        hit_test(cx.doc, p, drawn)
    });
    let shows_spine = |id: NodeId| cx.selection.contains(id) || cx.selection.objects.iter().any(|key| cx.doc.parent_of(*key) == Some(id));
    let takes =
        |id: NodeId| shows_spine(id) || !drawn_by_effects(cx, id) || under.as_ref().is_some_and(|hit| hit.leaf == id || hit.ancestry.contains(&id));
    spines(cx).into_iter().find_map(|(id, path)| {
        let shows = masks.show(id);
        let marked = || cx.selection.objects.iter().any(|key| cx.doc.parent_of(*key) == Some(id) && !is_blend(*key));
        let (_, ai, a) = path.anchors().find(|(_, _, a)| a.p.distance(p) <= tol && (shows(drawn_transform(cx.doc, id) * a.p) || marked()))?;
        takes(id).then_some((id, ai, a.p))
    })
}

/// Do geometry effects of object `id`, or of a group or layer that holds it, reshape or move it on the
/// canvas? Outline view draws no effects, nor does a layer whose Preview is off, on itself or inside it.
fn drawn_by_effects(cx: &ToolContext, id: NodeId) -> bool {
    let Some(chain) = cx.doc.ancestry(id).filter(|_| !cx.outline) else { return false };
    let nodes = chain.iter().filter_map(|a| cx.doc.node(*a));
    nodes.take_while(|n| !matches!(n.kind, NodeKind::Layer { preview: false, .. })).any(|n| vectorcraft_effects::has_geometry(&n.appearance.effects))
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

/// How the drag under way pins the spine of blend `id`.
struct SpinePin {
    id: NodeId,
    edit: vectorcraft_doc::blend::EditableSpine,
    /// The drag moves the picked points, and not a handle.
    moves_points: bool,
}

impl SpinePin {
    /// The spine points picked before the drag, `focus` and `more`, on the pinned spine.
    fn picks(&self, focus: usize, more: &[usize]) -> (usize, Vec<usize>) {
        if self.moves_points {
            return pinned_picks(&self.edit, focus, more);
        }
        let renumber = |i| vectorcraft_doc::blend::pinned_anchor(i, &self.edit.splits);
        (renumber(focus), more.iter().copied().map(renumber).collect())
    }

    /// How many points the pinned spine has.
    fn count(&self) -> usize {
        self.edit.path.subpaths.first().map_or(0, |sp| sp.anchors.len())
    }
}

/// The picked points `focus` and `more` after a move that pins the spine: with a segment between two
/// of them go the points `pin` puts on it.
fn pinned_picks(pin: &vectorcraft_doc::blend::EditableSpine, focus: usize, more: &[usize]) -> (usize, Vec<usize>) {
    let picked = more.iter().copied().chain([focus]).collect();
    let count = pin.path.subpaths.first().map_or(0, |sp| sp.anchors.len());
    let mut all = vectorcraft_doc::blend::pinned_anchors(&picked, &pin.splits, &pin.displayed, count);
    let focus = vectorcraft_doc::blend::pinned_anchor(focus, &pin.splits);
    all.remove(&focus);
    (focus, all.into_iter().collect())
}

/// What Direct Selection drags by a segment of a selected blend's spine.
#[derive(Debug, PartialEq)]
enum SpineSegmentDrag {
    /// A curved segment bends, held at parameter `t`.
    Bend { id: NodeId, seg: usize, t: f64 },
    /// A straight one moves: the point it starts at, which is at `from`, and `with` it the point it
    /// ends at, or all the picked points when both of its ends are picked.
    Move { id: NodeId, anchor: usize, from: Point, with: Vec<usize> },
}

/// The spine segment drag at `p`, with `focus` and `more` already picked.
/// A straight segment yields to Shift or Alt. If every spine point would move,
/// a hit on the blend or its contents moves the whole blend.
fn spine_segment_drag(
    cx: &ToolContext,
    p: Point,
    mods: Mods,
    focus: Option<(NodeId, usize)>,
    more: &[usize],
    hit: impl FnOnce() -> Option<Hit>,
) -> Option<SpineSegmentDrag> {
    let spines = selected_spines(cx);
    let (id, seg, t, straight) = spine_segment_in(&spines, p, cx.pick_tol())?;
    if !straight {
        return Some(SpineSegmentDrag::Bend { id, seg, t });
    }
    if mods.shift || mods.alt {
        return None;
    }
    let anchors = &spines.iter().find(|(blend, _)| *blend == id)?.1.subpaths.first()?.anchors;
    let from = anchors.get(seg)?.p;
    let end = if seg + 1 < anchors.len() { seg + 1 } else { 0 };
    let picked: BTreeSet<usize> = focus
        .filter(|(blend, _)| *blend == id)
        .map(|(_, a)| more.iter().copied().chain([a]).filter(|a| *a < anchors.len()).collect())
        .unwrap_or_default();
    let mut with = if picked.contains(&seg) && picked.contains(&end) { picked } else { BTreeSet::from([seg, end]) };
    if with.len() == anchors.len() && hit().is_some_and(|hit| hit.leaf == id || hit.ancestry.contains(&id)) {
        return None;
    }
    with.remove(&seg);
    Some(SpineSegmentDrag::Move { id, anchor: seg, from, with: with.into_iter().collect() })
}

/// The spine point `sel` and whether `p` is on its outgoing handle's end (`Some(true)`) or its
/// incoming one's.
fn hit_spine_handle(cx: &ToolContext, sel: (NodeId, usize), p: Point, tol: f64) -> Option<(bool, Point)> {
    let a = spine_anchor(cx, sel)?;
    if a.has_out() && a.h_out.distance(p) <= tol {
        return Some((true, a.p));
    }
    (a.has_in() && a.h_in.distance(p) <= tol).then_some((false, a.p))
}

/// Anchor `sel.1` of blend `sel.0`'s spine.
fn spine_anchor(cx: &ToolContext, (id, ai): (NodeId, usize)) -> Option<craft_geom::Anchor> {
    spine_path(cx, id)?.subpaths.first()?.anchors.get(ai).copied()
}

/// [`spine_anchor`] in the document that each preview of a drag runs on, else in the document `cx` shows.
fn began_spine_anchor(cx: &ToolContext, sel: (NodeId, usize)) -> Option<craft_geom::Anchor> {
    spine_anchor(&ToolContext { doc: cx.interaction_doc.unwrap_or(cx.doc), ..*cx }, sel)
}

/// Preview a drag of the clicked blend-spine direction handle.
/// `pairing`: how the opposite handle goes with it ([`DirectSelectionTool::pairing`]).
fn drag_spine_handle(
    cx: &ToolContext,
    ev: &PointerEvent,
    (id, anchor, out, origin): (NodeId, usize, bool, Point),
    p: Point,
    pairing: Option<Pairing>,
) -> Vec<Action> {
    let q = if pairing == Some(Pairing::Mirror) && ev.mods.shift {
        // A command from outside the drag can have moved the point since the press.
        let origin = began_spine_anchor(cx, (id, anchor)).map_or(origin, |a| a.p);
        origin + craft_geom::constrain_angle_from(p - origin, 45.0, cx.constrain_angle)
    } else {
        p
    };
    let mut params = json!({"id": id.0, "anchor": anchor, "handle": if out {"out"} else {"in"}, "x": q.x, "y": q.y, "independent": ev.mods.alt});
    if let Some(pairing) = pairing {
        params[pairing.param()] = json!(true);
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

/// Whether `n` is a smart connector. Its route is generated, so Direct Selection takes it whole, as the Selection
/// tool does: it has no anchors, segments or direction handles to pick, and shows its own handles once selected
/// ([`crate::connector_edit`]).
fn is_connector(n: &Node) -> bool {
    n.extras().connector.is_some()
}

/// What the numbers of the points of a blend's spine stand for.
pub struct SpineNumbers {
    /// How many points the spine has.
    count: usize,
    numbering: SpineNumbering,
}

impl SpineNumbers {
    /// Those of blend `id` in `doc`; `None` when it is gone or has no spine.
    pub fn of(doc: &Document, id: NodeId) -> Option<Self> {
        let NodeKind::Blend { children, spec } = &doc.node(id)?.kind else { return None };
        let count = vectorcraft_doc::live::blend_spine(children, spec)?.0.subpaths.first()?.anchors.len();
        Some(Self { count, numbering: spec.spine_numbering })
    }

    /// Does each number still stand for the same point on the spine as it is `now`? False also when only some of
    /// them stand for others.
    pub fn hold(&self, now: &Self) -> bool {
        self.count == now.count && self.numbering.is(now.numbering)
    }
}

/// The anchors Direct Selection edits on `n`, in document space: a path's, area type's frame or
/// type on a path's path. A smart connector has none.
pub fn editable_path(n: &Node) -> Option<Cow<'_, PathData>> {
    match &n.kind {
        NodeKind::Path { .. } if is_connector(n) => None,
        NodeKind::Path { path, .. } => Some(Cow::Borrowed(path)),
        NodeKind::Text(t) => t.area_frame().or_else(|| t.type_path()).map(Cow::Owned),
        _ => None,
    }
}

/// The anchors Direct Selection edits on object `id` ([`editable_path`]) where the canvas draws
/// them.
fn drawn_editable_path<'a>(cx: &ToolContext<'a>, id: NodeId) -> Option<Cow<'a, PathData>> {
    drawn::drawn_part(cx.doc, id, editable_path)
}

/// Whether Direct Selection takes the anchors of `n`: a path, area type or type on a path.
fn edits_anchors_of(n: &Node) -> bool {
    !is_connector(n) && (matches!(n.kind, NodeKind::Path { .. }) || is_area_type(n) || is_path_type(n))
}

/// `handles` as the commands that move several list them.
fn handles_json(handles: &[(NodeId, HandleRef)]) -> Vec<Value> {
    let which = |out: bool| if out { "out" } else { "in" };
    handles.iter().map(|(id, (si, ai, out))| json!({"id": id.0, "subpath": si, "anchor": ai, "which": which(*out)})).collect()
}

/// Where the anchor of a direction handle of path `id` and the handle's end are drawn.
fn handle_ends(cx: &ToolContext, id: NodeId, (si, ai, out): HandleRef) -> Option<(Point, Point)> {
    let path = drawn::path(cx.doc, id)?;
    let a = path.subpaths.get(si)?.anchors.get(ai)?;
    Some((a.p, if out { a.h_out } else { a.h_in }))
}

/// The editable objects `f` accepts, topmost first.
fn anchor_owners(cx: &ToolContext, f: impl Fn(&Node) -> bool) -> Vec<NodeId> {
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

/// The clipping masks that keep a press from taking a point they hide, as a click on the art itself
/// misses there. A point on a mask's edge shows. The masks around an object that is itself selected
/// (picked in the Layers panel, say, or with some of its anchors selected) do not count, since the
/// canvas marks its points whole; inside a selected clip group that group's mask does. In isolation
/// mode only the masks inside the isolated container count, and in Outline view none do.
///
/// One value serves one query: objects behind the same masks share them, prepared once.
pub(crate) struct Masks<'a, 'd> {
    pub(crate) cx: &'a ToolContext<'d>,
    /// No mask counts, so every point shows.
    lifted: bool,
    /// By the innermost clipping container that counts, and whether the object is in its clipping
    /// path, which that container's own mask leaves whole.
    prepared: RefCell<HashMap<(NodeId, bool), Arc<AncestorClips>>>,
}

impl<'a, 'd> Masks<'a, 'd> {
    pub(crate) fn new(cx: &'a ToolContext<'d>) -> Self {
        Self { cx, lifted: false, prepared: RefCell::default() }
    }

    /// The masks that count for object `id`, or `None` when none does.
    pub(crate) fn around(&self, id: NodeId) -> Option<Arc<AncestorClips>> {
        if self.lifted {
            return None;
        }
        let doc = self.cx.doc;
        let chain = doc.ancestry(id)?;
        let counted = chain.get(counted_from(self.cx, &chain)..)?;
        let key = counted.windows(2).rev().find_map(|pair| clipping_child(doc, pair))?;
        // Outline view leaves out the masks it does not draw, which can be all of them.
        let any = |masks: Arc<AncestorClips>| (!masks.is_empty()).then_some(masks);
        if let Some(masks) = self.prepared.borrow().get(&key) {
            return any(masks.clone());
        }
        let masks = Arc::new(AncestorClips::as_drawn_where(doc, id, self.cx.selection_hit_options(), |n| counted.contains(&n.id)));
        self.prepared.borrow_mut().insert(key, masks.clone());
        any(masks)
    }

    /// Whether a press may take a point of object `id`, given where it is drawn. The masks are looked
    /// up for the first point asked about.
    pub(crate) fn show(&self, id: NodeId) -> impl Fn(Point) -> bool {
        let masks = OnceCell::new();
        move |a| masks.get_or_init(|| self.around(id)).as_ref().is_none_or(|masks| masks.contains_inclusive(a))
    }

    /// The segment of `path`, the drawn path of object `id`, whose shown part comes nearest to `p`,
    /// within `tol`, with the nearest point's place on it and its distance from `p`: (subpath,
    /// segment, t, distance). Of segments at the same distance, the first one wins.
    pub(crate) fn nearest_segment(&self, id: NodeId, path: &PathData, p: Point, tol: f64) -> Option<(usize, usize, f64, f64)> {
        let nearest @ (si, seg, t, _) = path.nearest(p).map(|(si, seg, t, _, d)| (si, seg, t, d)).filter(|(.., d)| *d <= tol)?;
        let Some(masks) = self.around(id) else { return Some(nearest) };
        // The nearest point of the whole path is the nearest shown one when its segment shows there.
        let c = path.subpaths.get(si)?.segment(seg);
        if masks.shown_ranges(&PathSeg::Cubic(c)).iter().any(|(from, to)| (*from..=*to).contains(&t)) {
            return Some(nearest);
        }
        let segments = path.subpaths.iter().enumerate().flat_map(|(si, sp)| (0..sp.segment_count()).map(move |seg| (si, seg, sp.segment(seg))));
        let shown = segments.filter_map(|(si, seg, c)| nearest_shown(Some(&masks), c, p, tol).map(|(t, d)| (si, seg, t, d)));
        shown.min_by(|a, b| a.3.total_cmp(&b.3))
    }
}

/// Where in `chain`, an object's ancestry down to itself, the innermost selected object is.
fn innermost_picked(cx: &ToolContext, chain: &[NodeId]) -> Option<usize> {
    let sel = cx.selection;
    chain.iter().rposition(|id| sel.contains(*id) || sel.anchors.contains_key(id) || sel.segments.contains_key(id))
}

/// The selected object that object `id` is selected with: itself, else the innermost selected
/// container around it.
fn selected_with(cx: &ToolContext, id: NodeId) -> Option<NodeId> {
    let chain = cx.doc.ancestry(id)?;
    chain.get(innermost_picked(cx, &chain)?).copied()
}

/// Where in `chain`, an object's ancestry down to itself, the containers whose clipping masks count
/// begin ([`Masks`]): at the innermost selected object, and inside the isolated container.
fn counted_from(cx: &ToolContext, chain: &[NodeId]) -> usize {
    let inside = cx.isolation.and_then(|scope| chain.iter().position(|id| *id == scope)).map_or(0, |i| i + 1);
    innermost_picked(cx, chain).unwrap_or(0).max(inside)
}

/// The outermost container of object `id` whose clipping mask would count ([`counted_from`]).
fn masks_from(cx: &ToolContext, id: NodeId) -> Option<NodeId> {
    let chain = cx.doc.ancestry(id)?;
    chain.get(counted_from(cx, &chain)).copied()
}

/// Whether a clipping mask around object `id` counts now that did not when they counted from
/// `before` ([`masks_from`]). It reads no mask's shape.
fn masks_return(cx: &ToolContext, id: NodeId, before: Option<NodeId>) -> bool {
    let chain = cx.doc.ancestry(id).unwrap_or_default();
    let before = chain.iter().position(|id| Some(*id) == before).unwrap_or(0);
    let returned = chain.get(counted_from(cx, &chain)..=before).unwrap_or_default();
    !cx.outline && returned.windows(2).filter_map(|pair| clipping_child(cx.doc, pair)).any(|(_, own)| !own)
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
    let sp = drawn::subpath(cx.doc, id, si)?;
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

/// Does the anchor of the art `shown` at `p` stand there in the art there is `now` too? For the
/// Selection tool, which also holds a move by an anchor that a clipping mask hides.
pub(crate) fn anchor_still_at(shown: &ToolContext, now: &ToolContext, p: Point) -> bool {
    anchor_stands(&Masks { lifted: true, ..Masks::new(shown) }, now, p)
}

/// Does the anchor that `masks` show at `p` stand there in the art there is `now` too?
fn anchor_stands(masks: &Masks, now: &ToolContext, p: Point) -> bool {
    let tol = now.tol(0.01);
    hit_anchor_past(masks, p, tol)
        .and_then(|(id, si, ai, _)| drawn::subpath(now.doc, id, si)?.anchors.get(ai).copied())
        .is_some_and(|a| a.p.distance(p) <= tol)
}

/// The anchor within `tol` of `p` nearest to it, of the topmost selected path or area type frame
/// that has one, else of the topmost visible one: (id, si, ai, where it is). Selected objects come
/// first so an object above can't take the press from the one being edited (#1508), as
/// [`hovered_anchor`] marks it. In normal viewmode, an opaque fill in front occludes unselected
/// objects behind it (#3405). An anchor that a clipping mask hides is passed over ([`Masks`]).
fn hit_anchor(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, Point)> {
    hit_anchor_past(&Masks::new(cx), p, tol)
}

/// [`hit_anchor`] of the anchors that `masks` show.
fn hit_anchor_past(masks: &Masks, p: Point, tol: f64) -> Option<(NodeId, usize, usize, Point)> {
    let cx = masks.cx;
    let mut owners = picked_anchor_owners(cx);
    // The members of a selected group count as selected.
    let selected = in_selection_all(cx.doc, cx.selection);
    owners.sort_by_key(|id| !selected.contains(id));

    // 1. Check selected objects first. Selected objects are NEVER occluded (#1508).
    let mut unselected_idx = owners.len();
    for (i, &id) in owners.iter().enumerate() {
        if !selected.contains(&id) {
            unselected_idx = i;
            break;
        }
        if let Some(pd) = drawn_editable_path(cx, id)
            && let Some((si, ai, a)) = nearest_anchor(masks, id, &pd, p, tol)
        {
            return Some((id, si, ai, a));
        }
    }

    // 2. A fill can hide an unselected anchor below it. A nearby lone anchor in front of the
    // fill opens the foreground to anchors on paths without a painted hit, as in hover.
    let unselected = &owners[unselected_idx..];
    if unselected.is_empty() {
        return None;
    }
    let hit = (!cx.outline).then(|| hit_test(cx.doc, p, cx.selection_hit_options())).flatten();
    let fill = hit.as_ref().filter(|h| anchor_occluding_fill(cx, h));
    // A guide is pickable without painting a fill. A stroke can also be in front of a fill
    // that covers a lone anchor.
    let guide_hit = hit.as_ref().is_some_and(|h| cx.doc.node(h.leaf).is_some_and(|node| node.is_guide()));
    let covered = if fill.is_none() && hit.is_some() && (guide_hit || lone_anchor_near(cx, p, tol, None)) {
        vectorcraft_doc::hit::hit_test_fill(cx.doc, p, cx.selection_hit_options())
    } else {
        None
    };
    let check_foreground = covered.is_some() || fill.is_some_and(|h| lone_anchor_near(cx, p, tol, Some(h)));
    let fill = fill.or(covered.as_ref());
    let mut candidates = unselected.iter().copied().filter_map(|id| {
        let pd = drawn_editable_path(cx, id)?;
        let (si, ai, a) = nearest_anchor(masks, id, &pd, p, tol)?;
        fill.is_none_or(|h| (check_foreground && above(cx, p, id, h.leaf)) || anchor_in_fill(cx, id, p, tol, h)).then_some((id, si, ai, a))
    });
    let first = candidates.next()?;
    // Only an Intertwine ancestor can lift a later candidate above the first hit.
    let intertwines = cx
        .doc
        .ancestry(first.0)
        .is_some_and(|ancestors| ancestors.into_iter().any(|id| cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Intertwine { .. }))));
    if !intertwines {
        return Some(first);
    }
    Some(candidates.fold(first, |front, part| if above(cx, p, part.0, front.0) { part } else { front }))
}

/// Compare the two branches at their first different child. Intertwine can lift a branch only
/// inside a tier's area, so its paint order depends on the pointer position.
pub(crate) fn above(cx: &ToolContext, p: Point, id: NodeId, other: NodeId) -> bool {
    let Some((a, b)) = cx.doc.index_path(id).zip(cx.doc.index_path(other)) else { return false };
    let Some(at) = a.iter().zip(&b).position(|(a, b)| a != b) else { return false };
    if at > 0
        && let Some(parent) = cx.doc.node_at(&a[..at])
        && let NodeKind::Intertwine { children } = &parent.kind
    {
        let order = |i: usize| (vectorcraft_doc::intertwine::tier_at(&children[i], p), i);
        return order(a[at]) > order(b[at]);
    }
    a[at] > b[at]
}

/// Where in the paint order `id` is at `p`, a point as `doc` stores it (not where a blend draws it), for
/// sorting many objects: greater for what lies on top, by the same rule as [`above`]. For each object from its layer down, the tier an Intertwine group draws it at there
/// (0 in other containers) and its index. Empty for an object that is not in the document.
pub(crate) fn paint_order(doc: &vectorcraft_doc::Document, p: Point, id: NodeId) -> Vec<(usize, usize)> {
    let (mut siblings, mut tiered, mut order) = (Some(&doc.layers), false, vec![]);
    for i in doc.index_path(id).unwrap_or_default() {
        let Some(n) = siblings.and_then(|s| s.get(i)) else { break };
        order.push((if tiered { vectorcraft_doc::intertwine::tier_at(n, p) } else { 0 }, i));
        (siblings, tiered) = (n.children(), matches!(n.kind, NodeKind::Intertwine { .. }));
    }
    order
}

fn anchor_in_fill(cx: &ToolContext, id: NodeId, p: Point, tol: f64, fill: &Hit) -> bool {
    id == fill.leaf || fill.ancestry.contains(&id) || compound_part_hit(cx.doc, fill.leaf, p, tol) == Some(id)
}

/// Is `p` on a point of a selected object that Direct Selection edits: a gradient mesh or envelope
/// point, a blend's spine point or segment, an anchor or the end of a direction handle, within the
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
    let masks = Masks::new(cx);
    selected_part_boxes(cx).iter().any(|&(id, b)| {
        b.inflate(tol, tol).contains(p)
            && drawn_editable_path(cx, id).is_some_and(|pd| {
                #[cfg(test)]
                MEASURED_PARTS.set(MEASURED_PARTS.get() + 1);
                nearest_anchor(&masks, id, &pd, p, tol).is_some()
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
        for &root in &cx.selection.objects {
            let reads = |n: &Node| edits_anchors_of(n) && editable(n.id);
            walk_drawn(cx.doc, Some(root), reads, |n, drawn, _| {
                if let Some(b) = editable_path(drawn).and_then(|pd| pd.control_bounds()) {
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
    /// How many times [`DirectSelectionTool::still_picked`] has looked a mark up on this thread.
    static MARKS_CHECKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Is `p` within a press's reach of an anchor of type on a path's path? The anchor wins over a
/// bracket standing on it (the end bracket on the last anchor, #3980); the bracket's stem above it
/// still drags the bracket.
fn over_path_type_anchor(cx: &ToolContext, p: Point) -> bool {
    hit_anchor(cx, p, cx.point_tol()).is_some_and(|(id, ..)| cx.doc.node(id).is_some_and(is_path_type))
}

/// The drag that a press of `ev` starts on a bracket or on the tracking handle of selected type on
/// a path, whichever is nearer.
fn path_type_drag(cx: &ToolContext, ev: &PointerEvent) -> Option<State> {
    let bracket = pathtype::bracket_distance(cx, ev.pos);
    let state = match TrackingDrag::hit(cx, ev.pos) {
        Some((handle, away)) if bracket.is_none_or(|d| away < d) => State::Tracking(Box::new(handle)),
        _ => State::Bracket(BracketDrag::hit_any(cx, ev)?),
    };
    (!over_path_type_anchor(cx, ev.pos)).then_some(state)
}

/// The anchor of `pd`, the drawn path of object `id`, within `tol` of `p` nearest to it: (subpath,
/// anchor, where it is). Anchors that a clipping mask hides are left out ([`Masks`]). Of anchors
/// on top of each other, such as the two ends a cut leaves, a direct-selected one comes first.
fn nearest_anchor(masks: &Masks, id: NodeId, pd: &PathData, p: Point, tol: f64) -> Option<(usize, usize, Point)> {
    let picked = masks.cx.selection.partial(id);
    let unpicked = |si: usize, ai: usize| !picked.is_some_and(|set| set.contains(&(si, ai)));
    let shows = masks.show(id);
    pd.anchors()
        .map(|(si, ai, a)| (si, ai, a.p))
        .filter(|(.., a)| a.distance(p) <= tol && shows(*a))
        .min_by(|x, y| x.2.distance(p).total_cmp(&y.2.distance(p)).then_with(|| unpicked(x.0, x.1).cmp(&unpicked(y.0, y.1))))
}

/// Whether segment `c` may pass within `tol` of `p`: it lies inside its control points' box, so one
/// whose box is farther away does not.
pub(crate) fn may_reach(c: CubicBez, p: Point, tol: f64) -> bool {
    let reach = Rect::from_points(c.p0, c.p3).union_pt(c.p1).union_pt(c.p2).inflate(tol, tol);
    (reach.x0..=reach.x1).contains(&p.x) && (reach.y0..=reach.y1).contains(&p.y)
}

#[cfg(test)]
thread_local! {
    /// How many segments [`nearest_shown`] has looked for the nearest point of on this thread.
    static MEASURED_SEGMENTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The point nearest to `p`, within `tol`, of the parts of segment `c` that `masks` show: (its place
/// on the segment, its distance from `p`). With no masks, of the whole segment. A segment out of
/// reach ([`may_reach`]) is not measured.
pub(crate) fn nearest_shown(masks: Option<&AncestorClips>, c: CubicBez, p: Point, tol: f64) -> Option<(f64, f64)> {
    use craft_geom::kurbo::ParamCurveNearest;
    if !may_reach(c, p, tol) {
        return None;
    }
    #[cfg(test)]
    MEASURED_SEGMENTS.set(MEASURED_SEGMENTS.get() + 1);
    let near = c.nearest(p, 1e-6);
    let whole = Some((near.t, near.distance_sq.sqrt())).filter(|(_, d)| *d <= tol)?;
    let Some(masks) = masks else { return Some(whole) };
    let of_part = |(from, to): (f64, f64)| {
        if (from, to) == WHOLE_SEGMENT {
            return whole;
        }
        let near = c.subsegment(from..to).nearest(p, 1e-6);
        (from + near.t * (to - from), near.distance_sq.sqrt())
    };
    let parts = masks.shown_ranges(&PathSeg::Cubic(c)).into_iter().map(of_part);
    parts.filter(|(_, d)| *d <= tol).min_by(|a, b| a.1.total_cmp(&b.1))
}

/// `select.typePath` for `id` in `mode` (set, add or toggle).
fn select_type_path(id: NodeId, mode: &str) -> Action {
    Action::Exec("select.typePath".into(), json!({"ids": [id.0], "mode": mode}))
}

/// An edge of an area type frame under `p`, topmost first: (text, the edge's two anchors). Only the
/// parts of the edges that no clipping mask hides count ([`Masks`]).
fn hit_frame_edge(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, Vec<AnchorRef>)> {
    let masks = Masks::new(cx);
    anchor_owners(cx, is_area_type).into_iter().find_map(|id| {
        let frame = drawn_editable_path(cx, id)?;
        let (si, seg, ..) = masks.nearest_segment(id, &frame, p, tol)?;
        let n = frame.subpaths.get(si)?.anchors.len();
        (n > 0).then(|| (id, vec![(si, seg % n), (si, (seg + 1) % n)]))
    })
}

/// The most anchors whose direction handles show and drag ([`handles_shown`]). The canvas's marks
/// of the selected paths have the same limit ([`marked_anchors`]).
pub const MAX_MARKED_ANCHORS: usize = 20_000;

/// The selected anchors of the selected paths, and of selected type's paths, as (object, subpath,
/// anchor, the anchor as drawn): the direct-selected anchors of a path, every anchor of a path
/// selected as a whole. None when there are more than [`MAX_MARKED_ANCHORS`]. The canvas marks
/// these on a selection with too many points to mark whole, and the anchors of [`handles_shown`].
pub fn marked_anchors(doc: &Document, selection: &Selection) -> Vec<(NodeId, usize, usize, Anchor)> {
    let mut v = vec![];
    for &id in &selection.objects {
        let Some(pd) = drawn::drawn_part(doc, id, handle_path) else { continue };
        let shown = selection.partial(id);
        // The picked anchors are looked up, so that a few of a long path do not take a pass over all of it.
        let every = shown.is_none().then(|| pd.anchors()).into_iter().flatten();
        let named = shown.into_iter().flatten().filter_map(|&(si, ai)| Some((si, ai, pd.subpaths.get(si)?.anchors.get(ai)?)));
        let picked = every.chain(named);
        // One past the limit is enough to know that there are too many.
        v.extend(picked.take(MAX_MARKED_ANCHORS + 1 - v.len()).map(|(si, ai, a)| (id, si, ai, *a)));
        if v.len() > MAX_MARKED_ANCHORS {
            return vec![];
        }
    }
    v
}

/// The anchors whose direction handles show, and drag, with the tools that edit anchors
/// ([`crate::catalog::edits_anchors`]), a handle that does not show drawn back into its anchor. A
/// selected segment shows the two handles that shape it. A direct-selected anchor shows its own and
/// the facing ones of the anchors next to it, and a path selected as a whole shows all of them.
/// Selection & Anchor Display → Show handles when multiple anchors are selected off, only the
/// segments' show while several points are selected ([`several_points_selected`]).
fn handle_anchors(cx: &ToolContext) -> Vec<(NodeId, usize, usize, Anchor)> {
    handles_shown(cx.doc, cx.selection, cx.handles_multiple || !several_points_selected(cx.doc, cx.selection))
}

/// The anchors of [`handle_anchors`], as (object, subpath, anchor, the anchor as drawn); `of_anchors`
/// is whether selected anchors show their handles, and not only selected segments. None when there
/// are more than [`MAX_MARKED_ANCHORS`].
pub fn handles_shown(doc: &Document, selection: &Selection, of_anchors: bool) -> Vec<(NodeId, usize, usize, Anchor)> {
    let mut v = vec![];
    for &id in &selection.objects {
        if !of_anchors && !selection.segments.contains_key(&id) {
            continue;
        }
        let Some(pd) = drawn::drawn_part(doc, id, handle_path) else { continue };
        // The anchors near what is picked are looked up, so that a few of a long path do not take a pass over all of it.
        let near = near_picked(selection, id, &pd);
        let every = near.is_none().then(|| pd.anchors()).into_iter().flatten();
        let named = near.iter().flatten().filter_map(|&(si, ai)| Some((si, ai, pd.subpaths.get(si)?.anchors.get(ai)?)));
        for (si, ai, a) in every.chain(named) {
            let Some(sp) = pd.subpaths.get(si) else { continue };
            let (inside, outside) = shown_sides(selection, id, si, ai, sp, of_anchors);
            if !inside && !outside {
                continue;
            }
            let mut a = *a;
            if !inside {
                a.h_in = a.p;
            }
            if !outside {
                a.h_out = a.p;
            }
            v.push((id, si, ai, a));
            if v.len() > MAX_MARKED_ANCHORS {
                return vec![];
            }
        }
    }
    v
}

/// The anchors of `pd`, the path of selected object `id`, that can show a handle ([`shown_sides`]): the ends of its
/// selected segments, or its direct-selected anchors and the ones next to them. `None` for a path selected as a whole.
fn near_picked(selection: &Selection, id: NodeId, pd: &PathData) -> Option<BTreeSet<AnchorRef>> {
    let segments = selection.segments.get(&id);
    if segments.is_none() && selection.partial(id).is_none() {
        return None;
    }
    let count = |si: usize| pd.subpaths.get(si).map_or(0, |sp| sp.anchors.len());
    let mut near = BTreeSet::new();
    let mut add = |si: usize, ai: usize, before: bool| {
        let n = count(si);
        if ai < n {
            near.extend([(si, ai), (si, (ai + 1) % n)]);
            if before {
                near.insert((si, (ai + n - 1) % n));
            }
        }
    };
    match segments {
        Some(segments) => segments.iter().for_each(|&(si, seg)| add(si, seg, false)),
        None => selection.partial(id).into_iter().flatten().for_each(|&(si, ai)| add(si, ai, true)),
    }
    Some(near)
}

/// Which direction handles (in, out) of anchor `ai` of `sp`, subpath `si` of selected object `id`,
/// show, by the rule of [`handle_anchors`]; `of_anchors` is whether selected anchors show theirs.
fn shown_sides(selection: &Selection, id: NodeId, si: usize, ai: usize, sp: &craft_geom::SubPath, of_anchors: bool) -> (bool, bool) {
    if selection.segments.contains_key(&id) {
        return selection.handle_sides(id, si, ai, sp);
    }
    if !of_anchors {
        return (false, false);
    }
    selection.partial(id).map_or((true, true), |picked| sides_beside(picked, si, ai, sp))
}

/// Whether the handle lies on its document anchor and its side shows for the selection.
fn shown_on_anchor(cx: &ToolContext, id: NodeId, path: &PathData, (si, ai, out): HandleRef) -> bool {
    let Some(sp) = path.subpaths.get(si) else { return false };
    let on_anchor = sp.anchors.get(ai).is_some_and(|a| if out { !a.has_out() } else { !a.has_in() });
    let of_anchors = cx.handles_multiple || !several_points_selected(cx.doc, cx.selection);
    let (inside, outside) = shown_sides(cx.selection, id, si, ai, sp, of_anchors);
    on_anchor && if out { outside } else { inside }
}

/// Which direction handles (in, out) of anchor `ai` of `sp`, subpath `si`, show for the `picked`
/// anchors: both of a picked one, and the one that faces a picked anchor next to it.
fn sides_beside(picked: &BTreeSet<AnchorRef>, si: usize, ai: usize, sp: &craft_geom::SubPath) -> (bool, bool) {
    if picked.contains(&(si, ai)) {
        return (true, true);
    }
    let n = sp.anchors.len();
    let before = sp.has_segment(ai, false) && picked.contains(&(si, (ai + n - 1) % n));
    let after = sp.has_segment(ai, true) && picked.contains(&(si, (ai + 1) % n));
    (before, after)
}

/// Whether more than one point is selected on the paths whose direction handles show, type on a
/// path's included: a selected segment, two direct-selected anchors, or a path of several anchors
/// selected as a whole. Type on a path selected on its own counts as one point, as a press on one
/// of its anchors selects all of them. The canvas and the tools read it for Selection & Anchor
/// Display → Show handles when multiple anchors are selected. Direction Handles makes selected
/// anchors show their handles unless there is a segment selection.
pub fn several_points_selected(doc: &vectorcraft_doc::Document, selection: &Selection) -> bool {
    if selection.segments.values().any(|segments| !segments.is_empty()) {
        return true;
    }
    if selection.direction_handles {
        return false;
    }
    if let [id] = selection.objects[..]
        && doc.node(id).is_some_and(is_path_type)
    {
        return false;
    }
    let mut points = 0;
    selection.objects.iter().any(|&id| {
        let path = match doc.node(id).map(|n| (n, &n.kind)) {
            Some((_, NodeKind::Path { path, .. })) => path,
            Some((n, NodeKind::Text(t))) if is_path_type(n) => match &t.kind {
                vectorcraft_doc::TextKind::OnPath { path, .. } => path,
                _ => return false,
            },
            _ => return false,
        };
        let exists = |&&(si, ai): &&AnchorRef| path.subpaths.get(si).is_some_and(|sp| ai < sp.anchors.len());
        points += match selection.partial(id) {
            Some(picked) => picked.iter().filter(exists).take(2).count(),
            None => path.anchors().take(2).count(),
        };
        points > 1
    })
}

/// Draw the direction handles of the anchor being shaped, on a path or type on a path, that do not
/// show for the selection ([`handle_anchors`]): while several points are selected, or when the path
/// is not selected itself, as inside a selected compound path. Blend spines have their own overlays.
pub(crate) fn show_shaped_handles(out: &mut Vec<Overlay>, cx: &ToolContext, id: NodeId, si: usize, ai: usize) {
    let Some(pd) = drawn::drawn_part(cx.doc, id, handle_path) else { return };
    let Some(sp) = pd.subpaths.get(si) else { return };
    let Some(a) = sp.anchors.get(ai) else { return };
    let (show_in, show_out) = if cx.selection.contains(id) {
        shown_sides(cx.selection, id, si, ai, sp, cx.handles_multiple || !several_points_selected(cx.doc, cx.selection))
    } else {
        (false, false)
    };
    let color = cx.doc.layer_color(id);
    for (h, shown) in [(a.h_in, show_in), (a.h_out, show_out)] {
        if !shown && h.distance(a.p) > 1e-6 {
            out.push(Overlay::Line { a: a.p, b: h, color, dashed: false });
            out.push(Overlay::Handle { p: h, color });
        }
    }
}

/// The path whose direction handles Direct Selection shows and drags on `n` once it is selected:
/// a path's, or type on a path's path (#3565), in document space.
fn handle_path(n: &Node) -> Option<Cow<'_, PathData>> {
    match &n.kind {
        NodeKind::Path { .. } if is_connector(n) => None,
        NodeKind::Path { path, .. } => Some(Cow::Borrowed(path)),
        NodeKind::Text(t) if is_path_type(n) => t.type_path().map(Cow::Owned),
        _ => None,
    }
}

/// The direction handles of selected type on a path ([`handle_anchors`]), drawn by the tool:
/// the canvas draws only a path's own (#3565).
fn type_path_handles(cx: &ToolContext) -> Vec<Overlay> {
    let mut out = vec![];
    for (id, _, _, a) in handle_anchors(cx) {
        if !cx.doc.node(id).is_some_and(is_path_type) {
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

/// The anchors and direction handles of selected, editable type on a path's path, for the tools
/// that edit them besides Direct Selection (the Anchor Point, Add and Delete Anchor Point tools and
/// the Pen, #10862): the canvas draws only a path's own.
pub(crate) fn type_path_overlays(cx: &ToolContext) -> Vec<Overlay> {
    let editable = cx.doc.editable();
    let mut out = vec![];
    for &id in &cx.selection.objects {
        if !cx.doc.node(id).is_some_and(is_path_type) || !editable(id) {
            continue;
        }
        let Some(path) = drawn_editable_path(cx, id) else { continue };
        let color = cx.doc.layer_color(id);
        out.extend(path.anchors().map(|(_, _, a)| Overlay::Anchor { p: a.p, color, filled: false, size: 5.0 }));
    }
    if !out.is_empty() {
        out.extend(type_path_handles(cx));
    }
    out
}

/// A press at `p` on a corner widget centered at `widget` whose corner is not picked goes to a
/// direction handle end within point tolerance, or to an anchor no farther from `p` than the
/// widget's center, instead; so do the cursor and a double-click (#1232).
fn yields_to_point(cx: &ToolContext, p: Point, widget: Point) -> bool {
    hit_handle(cx, p, cx.point_tol()).is_some() || hit_anchor(cx, p, cx.point_tol().min(widget.distance(p))).is_some()
}

/// The end of a shown direction handle ([`handle_anchors`]) nearest to `p` within `tol`, and
/// nearer to it than the handle's anchor (a short handle leaves its anchor to be picked): (path,
/// subpath, anchor, is_out). The canvas paints the anchors of the selected objects over the
/// handle ends, so an end with one of those anchors that [`hit_anchor`] picks no farther from
/// `p` is left to the anchor; a press nearer to the end than to that anchor still takes the end.
/// Anchors that the canvas does not mark leave the end to the press ([`shown_path_anchors`]).
pub(crate) fn hit_handle(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, usize, usize, bool)> {
    hit_handle_over(cx, p, tol, || picked_anchor_owners(cx))
}

/// The objects whose anchors [`hit_anchor`] picks, topmost first: the editable paths, area type
/// frames and type on a path within isolation mode's scope.
fn picked_anchor_owners(cx: &ToolContext) -> Vec<NodeId> {
    anchor_owners(cx, |n| edits_anchors_of(n) && (cx.guides_pickable || !n.is_guide()))
}

/// [`hit_handle`] for a tool whose anchor hit takes the anchors of the objects `owners` lists:
/// only the anchors of those among the selected objects (members of a selected group included)
/// leave a handle end to the anchor, and only where no clipping mask hides them ([`Masks`]).
/// `owners` runs only when a handle end is within reach.
pub(crate) fn hit_handle_over(cx: &ToolContext, p: Point, tol: f64, owners: impl FnOnce() -> Vec<NodeId>) -> Option<(NodeId, usize, usize, bool)> {
    let mut best: Option<((NodeId, usize, usize, bool), f64)> = None;
    for (id, si, ai, a) in handle_anchors(cx) {
        for (out, has, h) in [(true, a.has_out(), a.h_out), (false, a.has_in(), a.h_in)] {
            let d = h.distance(p);
            if has && d <= tol && d < a.p.distance(p) && best.is_none_or(|b| d < b.1) {
                best = Some(((id, si, ai, out), d));
            }
        }
    }
    let (handle, d) = best?;
    (!selected_anchor_within(cx, p, d, owners())).then_some(handle)
}

/// The anchors of paths that the canvas marks when the selection has too many points for it to mark
/// them all ([`marked_anchors`] and [`handle_anchors`], as (path, subpath, anchor)). None when it
/// marks every anchor.
fn shown_path_anchors(cx: &ToolContext) -> Option<HashSet<(NodeId, usize, usize)>> {
    let hides = marks::ViewHides { templates: cx.hide_templates, guides: !cx.guides_visible };
    let selected = cx.selection.objects.iter().filter_map(|&id| cx.doc.node(id));
    marks::over_limit(selected, |_| 0, hides, MAX_MARKED_ANCHORS).then(|| {
        let marked = marked_anchors(cx.doc, cx.selection).into_iter().chain(handle_anchors(cx));
        marked.map(|(id, si, ai, _)| (id, si, ai)).collect()
    })
}

/// Whether an anchor of one of `owners` that is selected (a member of a selected group included),
/// that the canvas or the tool marks ([`shown_path_anchors`]) and that no clipping mask hides lies
/// no farther than `d` from `p`.
fn selected_anchor_within(cx: &ToolContext, p: Point, d: f64, owners: Vec<NodeId>) -> bool {
    let selected = in_selection_all(cx.doc, cx.selection);
    let masks = Masks::new(cx);
    // Counted only once an anchor lies within reach.
    let shown = LazyCell::new(|| shown_path_anchors(cx));
    owners.into_iter().filter(|id| selected.contains(id)).any(|id| {
        let shows = masks.show(id);
        // The tools mark the anchors of type themselves, however many points are selected.
        let by_tool = !cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }));
        let marked = |si, ai| by_tool || (*shown).as_ref().is_none_or(|set| set.contains(&(id, si, ai)));
        drawn_editable_path(cx, id).is_some_and(|pd| pd.anchors().any(|(si, ai, a)| a.p.distance(p) <= d && shows(a.p) && marked(si, ai)))
    })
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
    /// The anchors it runs between.
    ends: [AnchorRef; 2],
    /// Its shown point nearest to the pointer, where a clipping mask hides a nearer part of the path.
    past_hidden: Option<Point>,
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
    /// Outline view, the isolated object and stroke trimming in the hit test that found this segment.
    scope: HoverScope,
}

impl SegmentEdit {
    fn at(cx: &ToolContext, h: &Hit, p: Point, mods: Mods) -> Option<Self> {
        let operation = SegmentOperation::from_mods(mods)?;
        if !matches!(h.kind, HitKind::Stroke | HitKind::Outline) {
            return None;
        }
        let tol = cx.pick_tol();
        let id = compound_part_hit(cx.doc, h.leaf, p, tol).unwrap_or(h.leaf);
        if !cx.doc.is_editable(id) || !matches!(cx.doc.node(id)?.kind, NodeKind::Path { .. }) || is_connector(cx.doc.node(id)?) {
            return None;
        }
        let (_, subpath, segment, _) = crate::draw2::segment_in(cx, [id], p, tol)?;
        // Straight edges keep the existing Shift+Alt selection gesture.
        let sp = cx.doc.node(id)?.path_data()?.subpaths.get(subpath)?;
        if operation == SegmentOperation::Straighten && sp.segment_is_line(segment) {
            return None;
        }
        Some(Self { id, subpath, segment, operation, revision: cx.revision, scope: HoverScope::of(cx) })
    }

    /// Whether the document, the selection and the [`HoverScope`] are still those this segment was found in.
    fn stands(self, cx: &ToolContext) -> bool {
        self.revision == cx.revision && self.scope == HoverScope::of(cx)
    }

    /// The edit of the segment, and of the segments `shared` that lie on it.
    fn action(self, shared: &[shared::SharedSegment]) -> Action {
        let operation = match self.operation {
            SegmentOperation::Delete => "delete",
            SegmentOperation::Straighten => "straighten",
        };
        let params = json!({"id": self.id.0, "subpath": self.subpath, "segment": self.segment, "operation": operation});
        Action::Exec("path.editSegment".into(), shared::with_segments(params, shared))
    }

    fn overlay(self, cx: &ToolContext) -> Option<Overlay> {
        if !self.stands(cx) {
            return None;
        }
        // Where the segment is drawn, under the pointer.
        let sp = drawn::subpath(cx.doc, self.id, self.subpath)?;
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
    cx.selection.contains_object(cx.doc, id)
}

/// The selected objects and the objects inside them that Direct Selection may pick: the objects
/// among those [`walk_pickable`] visits that [`in_selection`] accepts.
pub(crate) fn in_selection_all(doc: &Document, selection: &Selection) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    for root in selection.objects.iter().filter_map(|&id| doc.node(id)) {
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

/// The transform from canvas points to the stored coordinates of object `id`, the inverse of
/// [`drawn_transform`]: the identity unless a blend moves the key that holds the object.
pub(crate) fn to_stored(cx: &ToolContext, id: NodeId) -> Affine {
    let m = drawn_transform(cx.doc, id);
    if m == Affine::IDENTITY { m } else { m.inverse() }
}

/// The transform [`to_stored`] gives every object of `ids`, for one point or offset sent for them
/// all: the identity when they do not share it.
pub(crate) fn shared_to_stored(cx: &ToolContext, ids: impl IntoIterator<Item = NodeId>) -> Affine {
    let mut each = ids.into_iter().map(|id| to_stored(cx, id));
    let Some(first) = each.next() else { return Affine::IDENTITY };
    if each.all(|m| m == first) { first } else { Affine::IDENTITY }
}

/// Snap to Grid and Snap to Pixel for the box round the selected anchors and the objects selected
/// whole, each where it is drawn: as Use Preview Bounds says for where it goes, and their geometric
/// bounds for its Smart Guides.
fn partial_grid(cx: &ToolContext) -> MoveSnap {
    let bounds = |m| vectorcraft_effects::preview::drawn_anchor_bounds_with(cx.selection, cx.doc, m);
    MoveSnap::grid_only(bounds(cx.bounds_measure()), bounds(cx.edges_measure()))
}

/// The segment of path `id` nearest to `p`, where the hit test found its stroke. Where a clipping
/// mask hides its nearest point ([`Masks`]), it is the one whose shown part comes nearest within the
/// selection tolerance; where none does, the hidden one if its stroke paints `p` ([`stroke_paints`]).
fn segment_at(cx: &ToolContext, id: NodeId, p: Point) -> Option<SegmentHit> {
    let masks = Masks::new(cx);
    let pd = drawn::path(cx.doc, id)?;
    let (si, seg, t, at, _) = pd.nearest(p)?;
    let hidden = !masks.show(id)(at);
    let shown = if hidden { masks.nearest_segment(id, &pd, p, cx.pick_tol()) } else { None };
    if hidden && shown.is_none() && !stroke_paints(cx, id, p, (&pd, si, seg, at)) {
        return None;
    }
    let (si, seg, t) = shown.map_or((si, seg, t), |(si, seg, t, _)| (si, seg, t));
    let sp = pd.subpaths.get(si)?;
    let n = sp.anchors.len();
    let (i0, i1) = (seg.checked_rem(n)?, (seg + 1).checked_rem(n)?);
    let (a, b) = (sp.anchors.get(i0)?, sp.anchors.get(i1)?);
    let past_hidden = shown.map(|_| sp.segment(seg).eval(t));
    Some(SegmentHit { si, seg, t, curved: a.has_out() || b.has_in(), ends: [(si, i0), (si, i1)], past_hidden })
}

/// Whether anchor `(si, ai)` of path `id` is selected, by itself or with the whole path. An end of a picked
/// segment is not: it only moves with the segment.
pub(crate) fn anchor_picked(cx: &ToolContext, id: NodeId, (si, ai): AnchorRef) -> bool {
    in_selection(cx, id) && cx.selection.partial(id).is_none_or(|set| set.contains(&(si, ai))) && !ends_picked_segment(cx, id, (si, ai))
}

/// Whether anchor `(si, ai)` of path `id` is an end of a picked segment.
fn ends_picked_segment(cx: &ToolContext, id: NodeId, (si, ai): AnchorRef) -> bool {
    cx.selection.segments.get(&id).is_some_and(|picked| {
        let count = cx.doc.node(id).and_then(Node::path_data).and_then(|path| path.subpaths.get(si)).map_or(0, |sp| sp.anchors.len());
        let before = if ai == 0 { count.checked_sub(1) } else { Some(ai - 1) };
        picked.contains(&(si, ai)) || before.is_some_and(|seg| picked.contains(&(si, seg)))
    })
}

/// Do `actions`, what a Shift-press or a Shift marquee does, select an object, anchor, segment or ruler guide that is
/// not selected in `cx`? False when they only take away.
fn selects_more(cx: &ToolContext, actions: &[Action]) -> bool {
    let own: LazyCell<HashSet<NodeId>, _> = LazyCell::new(|| cx.selection.objects.iter().copied().collect());
    // A toggle takes an object out of the selected groups and compound paths round it. It adds a key of a selected
    // blend, which stays whole.
    let selected = |id: NodeId| {
        own.contains(&id)
            || cx.doc.ancestry(id).is_some_and(|mut around| {
                around.pop();
                let top = around.iter().position(|a| own.contains(a));
                top.is_some_and(|top| around[top..].iter().all(|a| cx.doc.node(*a).is_some_and(opens_for_deselection)))
            })
    };
    // `select.anchors` picks just the anchor of a path selected whole beside other art, unless the path is in a group.
    let picks_one = |id: NodeId| {
        let beside = cx.selection.objects.len() > 1 || !cx.selection.anchors.is_empty();
        let in_group = || cx.doc.parent_of(id).and_then(|p| cx.doc.node(p)).is_some_and(|n| !n.is_layer());
        beside && own.contains(&id) && cx.selection.partial(id).is_none() && !in_group()
    };
    let id_of = |v: &Value| v["id"].as_u64().map(NodeId);
    let refs = |v: &Value| serde_json::from_value::<Vec<AnchorRef>>(v.clone()).unwrap_or_default();
    // Does toggling the anchors that `v` lists, or its whole object when it lists none, only take away?
    let takes_away = |v: &Value| {
        let picked = |id: NodeId, r: AnchorRef| cx.selection.partial(id).is_none_or(|set| set.contains(&r)) && !ends_picked_segment(cx, id, r);
        id_of(v).is_some_and(|id| selected(id) && refs(&v["anchors"]).into_iter().all(|r| picked(id, r)))
    };
    // A segment picked on a path selected whole takes the path's place in the selection.
    let segments = |v: &Value| {
        let held = |id: NodeId, r: &AnchorRef| cx.selection.segments.get(&id).is_some_and(|set| set.contains(r));
        id_of(v).is_some_and(|id| refs(&v["segments"]).iter().any(|r| !held(id, r)))
    };
    let guides = |v: &Value| {
        let listed = cx.doc.ruler_guides();
        let picks: Vec<usize> = serde_json::from_value(v["indexes"].clone()).unwrap_or_default();
        picks.iter().filter_map(|i| listed.get(*i)?.id).any(|id| !cx.selection.guides.contains(&id))
    };
    actions.iter().any(|action| {
        let Action::Exec(cmd, params) = action else { return false };
        match cmd.as_str() {
            "select.toggle" => !id_of(params).is_some_and(|id| own.contains(&id)),
            "select.add" => params["ids"].as_array().into_iter().flatten().any(|id| !id.as_u64().is_some_and(|id| own.contains(&NodeId(id)))),
            "select.anchors" => !takes_away(params) || id_of(params).is_some_and(picks_one),
            "select.anchorsMany" => {
                let mut items = params["items"].as_array().into_iter().flatten();
                match params["mode"].as_str() {
                    Some("subtract") => false,
                    Some("toggle") => items.any(|v| !takes_away(v)),
                    _ => items.next().is_some(),
                }
            }
            "select.segments" => segments(params),
            "guide.select" => guides(params),
            _ => false,
        }
    })
}

/// Whether both ends of a segment of path `id`, which isn't selected whole, are selected anchors.
fn ends_picked(cx: &ToolContext, id: NodeId, ends: [AnchorRef; 2]) -> bool {
    cx.selection.partial(id).is_some() && ends.iter().all(|end| anchor_picked(cx, id, *end))
}

/// Checks whether a press at `p` grabs the same point on the same segment in `shown` and `now`.
/// If a nearer part of the path is hidden, the grab uses the nearest visible point on the segment.
/// Otherwise it uses the point from [`held_on_path`].
fn segment_still_held(shown: &ToolContext, now: &ToolContext, p: Point) -> bool {
    let held = |cx: &ToolContext| {
        let mut h = hit_test(cx.doc, p, cx.selection_hit_options())?;
        h.leaf = compound_part_hit(cx.doc, h.leaf, p, cx.pick_tol()).unwrap_or(h.leaf);
        let segment = segment_at(cx, h.leaf, p)?;
        let grab = segment.past_hidden.or_else(|| held_on_path(cx, &h, p))?;
        Some(((h.leaf, segment.si, segment.seg), grab))
    };
    held(shown).zip(held(now)).is_some_and(|((was, a), (is, b))| was == is && a.distance(b) <= now.tol(0.01))
}

/// Whether a stroke of path `id`, or of the compound path it is a part of, paints `p` itself. Segment
/// `seg` of subpath `si` of its path `pd` comes nearest to `p`, at `at`. The stroke along that segment,
/// and along those that meet it at a corner at `at`, has to paint `p`, and not only the stroke along
/// another part of the path: a butt cap leaves the spot past an open end bare, and a width profile can
/// make the stroke too narrow to reach `p` there.
fn stroke_paints(cx: &ToolContext, id: NodeId, p: Point, (pd, si, seg, at): (&PathData, usize, usize, Point)) -> bool {
    /// How far the nearest point and the end may be apart, and `p` and the paint (document units).
    const NEAR: f64 = 1e-6;
    let hit = hit_test(cx.doc, p, HitOptions { tol: 0.0, ..cx.selection_hit_options() });
    let Some(hit) = hit.filter(|h| h.kind == HitKind::Stroke && cx.doc.ancestry(id).is_some_and(|chain| chain.contains(&h.leaf))) else {
        return false;
    };
    let Some(sp) = pd.subpaths.get(si) else { return false };
    // The part of the subpath around `at`: segment `seg` and, where `at` is a corner, the segments that
    // meet it there. It is `len` segments from `start`, past the last one round a closed subpath.
    let segments = sp.segment_count();
    let meets = |a: Point| at.distance(a) <= NEAR;
    let (mut start, mut len) = (seg, 1);
    while len < segments && (sp.closed || start > 0) && meets(sp.segment(start).p0) {
        start = (start + segments - 1) % segments;
        len += 1;
    }
    while len < segments && (sp.closed || start + len < segments) && meets(sp.segment((start + len - 1) % segments).p3) {
        len += 1;
    }
    // Which of the part's two ends are open ends of the subpath, with a cap of their own.
    let open_ends = [!sp.closed && start == 0, !sp.closed && start + len == segments];
    let Some(n) = drawn_object(cx.doc, hit.leaf) else { return false };
    // The stroke runs along every path of a compound path, one after another.
    let (paths, rule): (Vec<(NodeId, &PathData)>, _) = match &n.kind {
        NodeKind::Path { path, rule, .. } => (vec![(n.id, path)], *rule),
        NodeKind::Compound { children, rule } => (children.iter().filter_map(|c| Some((c.id, c.path_data()?))).collect(), *rule),
        _ => return true,
    };
    let Some(before) = paths.iter().position(|(of, _)| *of == id) else { return true };
    // Which of the subpaths that arrowheads are placed among this one is, and whether the last of all
    // is closed, which decides how an aligned stroke is drawn.
    let lines = |subs: &[craft_geom::SubPath]| subs.iter().filter(|sp| sp.anchors.len() > usize::from(!sp.closed)).count();
    let index = paths[..before].iter().map(|(_, path)| lines(&path.subpaths)).sum::<usize>() + lines(&pd.subpaths[..si]);
    let count = paths.iter().map(|(_, path)| lines(&path.subpaths)).sum();
    let closed = vectorcraft_doc::stroke_geometry::ends_closed(paths.iter().map(|(_, path)| *path));
    // All of a closed subpath keeps the join where it closes.
    let round = sp.closed && len == segments;
    let own =
        if round { sp.clone() } else { craft_geom::SubPath::new((0..=len).map(|k| sp.anchors[(start + k) % sp.anchors.len()]).collect(), false) };
    let own = PathData::single(own).to_bezpath();
    // Where the part starts and ends along the subpath, as fractions of its length.
    let span = LazyCell::new(|| {
        let lengths: Vec<f64> = (0..segments).map(|k| segment_length(&PathSeg::Cubic(sp.segment(k)), NEAR)).collect();
        let total = lengths.iter().sum::<f64>().max(1e-12);
        let from = lengths[..start].iter().sum::<f64>() / total;
        (from, from + (start..start + len).map(|k| lengths[k % segments]).sum::<f64>() / total)
    });
    let paints = |s: &StrokeLayer, path: &BezPath| painted_stroke_hit(s, path, rule, p, NEAR);
    // A live effect can draw the stroke elsewhere: then no stroke along the path itself paints `p`.
    let Some(whole) = n.stroke_path() else { return true };
    let mut painting = n.appearance.painted_strokes().filter(|s| paints(s, &whole)).peekable();
    if painting.peek().is_none() {
        return true;
    }
    // Does `s`, which is the stroke `of` the path as the part has it, paint `p` along the part?
    let along_part = |s: &StrokeLayer, of: &StrokeLayer| {
        // Two anchors in one place at an end give it no direction: the next segment does.
        let drawn = |k: &usize| craft_geom::bez::has_length(&PathSeg::Cubic(sp.segment(*k % segments)));
        let ends = [(start..start + len).find(drawn), (start..start + len).rfind(drawn)];
        let capped = |((end, open), at_start): ((Option<usize>, bool), bool)| {
            let line = end.filter(|_| open).and_then(|k| end_cap_line(s, of.cap, sp.segment(k % segments), at_start, p));
            line.is_some_and(|(s, line)| paints(&s, &line))
        };
        paints(s, &own) || s.cap != of.cap && ends.into_iter().zip(open_ends).zip([true, false]).any(capped)
    };
    painting.any(|s| {
        let mut alone = s.clone();
        if !round {
            alone.profile = s.profile.as_ref().map(|profile| profile_of_part(s, profile, sp.closed, *span));
        }
        // The hit test takes the gaps between dashes for paint, and a dash can end anywhere along the part.
        // Only the projecting caps of the dashes make a difference, so without them the stroke is solid.
        if s.cap == LineCap::Butt || !s.dash.as_ref().is_some_and(Dash::is_dashed) {
            alone.dash = None;
            // Where the part is cut from the rest of the path it has no cap, so a cap is tested by itself.
            if open_ends != [true; 2] {
                alone.cap = LineCap::Butt;
            }
        }
        if sp.closed || start > 0 || index != 0 {
            alone.start_arrow = None;
        }
        if sp.closed || start + len < segments || index != s.end_arrow_index(count) {
            alone.end_arrow = None;
        }
        alone.end_arrow_subpath = None;
        if !closed && s.brush.is_none() {
            // Where the whole path ends open the stroke is centered along its closed subpaths too.
            alone.align = StrokeAlign::Center;
        }
        let mut on_own = along_part(&alone, s);
        if !on_own && s.brush.is_none() && s.body(closed).1.is_some() {
            // The body is drawn twice as wide and cut to one side by the fill of the whole path.
            (alone.start_arrow, alone.end_arrow) = (None, None);
            (alone.align, alone.width) = (StrokeAlign::Center, 2.0 * s.width);
            on_own = along_part(&alone, s);
        }
        on_own
    })
}

/// Stroke `s` with the cap `cap` and the line to draw it along so that past the line's end it paints only
/// the cap of an open path at one end: the start (`at_start`) or the end of its first or last segment
/// `seg`. The cap is as wide as `s` is at that end. `None` where `p` is not past that end.
fn end_cap_line(s: &StrokeLayer, cap: LineCap, seg: CubicBez, at_start: bool, p: Point) -> Option<(StrokeLayer, BezPath)> {
    /// How long the line is (document units).
    const LINE: f64 = 1e-3;
    let (at, t) = if at_start { (seg.p0, 0.0) } else { (seg.p3, 1.0) };
    let along = craft_geom::bez::tangent(&PathSeg::Cubic(seg), t);
    let out = if at_start { -along } else { along };
    if (p - at).dot(out) < 0.0 {
        return None;
    }
    let inner = at - out * LINE;
    let line = craft_geom::SubPath::polyline(&if at_start { [at, inner] } else { [inner, at] }, false);
    let profile = s.profile.as_ref().map(|profile| {
        let (l, r) = if at_start { profile.drawn_around(0.0).1 } else { profile.drawn_around(1.0).0 };
        WidthProfile { points: vec![(0.0, l, r), (1.0, l, r)] }
    });
    Some((StrokeLayer { cap, profile, start_arrow: None, end_arrow: None, ..s.clone() }, PathData::single(line).to_bezpath()))
}

/// The width profile that draws an open path, which is the part of a subpath between the fractions
/// `from` and `to` of its length, as wide as `profile` of stroke `s` draws that part of the subpath.
/// `to` is above 1 for a part that runs past the start of a `closed` subpath.
fn profile_of_part(s: &StrokeLayer, profile: &WidthProfile, closed: bool, (from, to): (f64, f64)) -> WidthProfile {
    /// How close two points of a profile are to make a step.
    const STEP: f64 = 1e-7;
    let points = &profile.points;
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return profile.clone() };
    let looped = profile.smooth_seam();
    let mut lap: Vec<(f64, f64, f64)> = if looped {
        // The seam pair only follows the curve through the other points.
        points[1..points.len() - 1].to_vec()
    } else {
        // The width stays the same before the first point and after the last. Each point given twice is a
        // step, so the curve between the points keeps its shape.
        let (start, end) = ((0.0, first.1, first.2), (1.0, last.1, last.2));
        [start, first].into_iter().chain(points.iter().copied()).chain([last, end]).collect()
    };
    // On a short part the points move apart, so the two points of a step go to one place first.
    for i in 1..lap.len() {
        if lap[i].0 - lap[i - 1].0 <= STEP {
            lap[i].0 = lap[i - 1].0;
        }
    }
    let seam = if closed { s.profile_start_norm() } else { 0.0 };
    // Round a closed subpath, the turns before and after it as well.
    let turns = if closed || looped { -2..=2 } else { 0..=0 };
    let place = |t: f64, turn: i32| (t + f64::from(turn) + seam - from) / (to - from).max(1e-12);
    let points = turns.flat_map(|turn| lap.iter().map(move |&(t, l, r)| (t, turn, l, r))).map(|(t, turn, l, r)| (place(t, turn), l, r)).collect();
    WidthProfile { points }
}

/// With General › Double-Click Adds Anchor Points on, a plain
/// double-click on a path segment adds an anchor there, the new anchor alone selected: the path, its
/// subpath and segment, and where on the segment. The path is
/// the one whose stroke or outline a press at `p` hits, a clipping path included. An anchor or a
/// center point under the pointer comes first, so nothing is added (the caller has already given
/// way to the handles, mesh points and blend spine points a press takes first). The path's own
/// line must pass within the pick tolerance of `p`: a click on a wide stroke or on the drawn
/// outline of an effect farther from the path adds nothing.
fn add_anchor_at(cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<(NodeId, usize, usize, f64)> {
    let m = ev.mods;
    if !cx.double_click_adds_anchor || m.shift || m.alt || m.cmd || m.ctrl {
        return None;
    }
    let point = cx.point_tol();
    if hit_anchor(cx, p, point).is_some() || hit_center(cx, p, point).is_some() {
        return None;
    }
    edge_at(cx, p)
}

/// The path whose stroke or outline a press at `p` hits, its subpath and segment, and where on the
/// segment. The path's own line must pass within the pick tolerance of `p`.
fn edge_at(cx: &ToolContext, p: Point) -> Option<(NodeId, usize, usize, f64)> {
    let tol = cx.pick_tol();
    let h = hit_test(cx.doc, p, cx.selection_hit_options()).filter(|h| matches!(h.kind, HitKind::Stroke | HitKind::Outline))?;
    let id = compound_part_hit(cx.doc, h.leaf, p, tol).unwrap_or(h.leaf);
    if !cx.doc.is_editable(id) || !cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. }) && !is_connector(n)) {
        return None;
    }
    crate::draw2::segment_in(cx, [id], p, tol)
}

/// The editable segment under a stroke or outline hit.
fn hit_segment(cx: &ToolContext, hit: &Hit, leaf: NodeId, p: Point) -> Option<SegmentHit> {
    if matches!(hit.kind, HitKind::Stroke | HitKind::Outline) { segment_at(cx, leaf, p) } else { None }
}

impl Tool for DirectSelectionTool {
    /// The pointer hovers nothing for the tool.
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
        self.handle_hover = None;
        self.bracket_hover = None;
        self.segment_hover = None;
        self.edge_hover = None;
    }

    fn id(&self) -> &'static str {
        match (self.group, self.shared) {
            (true, _) => "groupSelection",
            (false, true) => shared::ID,
            (false, false) => "directSelection",
        }
    }
    fn busy(&self) -> bool {
        !matches!(self.state, State::Idle) || self.guide.busy()
    }
    fn dragged_meshes(&self) -> Vec<NodeId> {
        let mut meshes = self.mesh.dragged_meshes();
        // Points picked on a mesh that is not selected stay where they are.
        if matches!(self.state, State::MoveAnchors { began: true, .. } | State::MoveObject { began: true, .. }) {
            meshes.extend(self.moving_points.iter().filter_map(|m| m["id"].as_u64()).map(NodeId));
        }
        meshes
    }
    fn dragged_spine(&self) -> Option<NodeId> {
        self.pressed_spine().filter(|_| self.drags_spine())
    }
    fn dragged_paths(&self) -> Vec<NodeId> {
        match &self.state {
            State::MoveAnchors { began: true, .. } | State::MoveObject { began: true, .. } => {
                self.joined.paths().union(&self.moving_paths).copied().collect()
            }
            State::Segment { id, began: true, with, .. } => {
                std::iter::once(*id).chain(with.iter().map(|s| s.id)).chain(self.follow.paths()).collect()
            }
            State::Handle { id, with, .. } => std::iter::once(*id).chain(with.iter().map(|(id, _)| *id)).chain(self.follow.paths()).collect(),
            State::Handles { began: true, items, .. } => items.iter().map(|(id, _)| *id).chain(self.follow.paths()).collect(),
            State::TypeArea { began: true, items, .. } => items.iter().map(|(id, _)| *id).collect(),
            _ => vec![],
        }
    }
    /// A press on a spine follows its numbers in the tool ([`Self::pressed_spine_renumbered`]), and one on a segment
    /// to edit does in [`Self::continue_segment_edit`].
    fn pressed_art(&self) -> Vec<NodeId> {
        match &self.state {
            State::Segment { id, began: false, with, .. } => std::iter::once(*id).chain(with.iter().map(|s| s.id)).collect(),
            State::Handles { began: false, items, .. } => items.iter().map(|(id, _)| *id).chain(self.follow.paths()).collect(),
            State::TypeArea { began: false, items, .. } => items.iter().map(|(id, _)| *id).collect(),
            _ => vec![],
        }
    }
    fn nudged_along(&self, cx: &ToolContext) -> Vec<Value> {
        if self.shared && matches!(self.state, State::Idle) { shared::nudged_along(cx) } else { vec![] }
    }
    fn nudged_mesh_points(&self, cx: &ToolContext) -> Vec<Value> {
        let along = matches!(self.state, State::Idle) && self.mesh.takes_selection_along(cx);
        if along { self.mesh.moving_with_selection(cx) } else { vec![] }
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
    fn mesh_point_selection(&self) -> Option<&crate::meshedit::MeshPointSelection> {
        Some(self.mesh.selection())
    }
    fn keep_mesh_points(&mut self, picked: crate::meshedit::MeshPointSelection) {
        self.mesh.keep(picked);
    }
    fn mesh_points_join_selection(&self) -> bool {
        self.mesh.joins_selection()
    }
    fn set_mesh_points_join_selection(&mut self, join: bool) {
        self.mesh.set_joins_selection(join);
    }
    /// Direct Selection and Shared Points pick the gradient mesh points the tool chosen before held (`meshPoints`); Group
    /// Selection, which selects whole objects, does not.
    /// The session sets `lentByCmd` on the tool Cmd/Ctrl lends for one gesture
    /// ([`DirectSelectionTool::pairs`], [`PressCmd`]).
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
    /// or scales the opposite handle ([`DirectSelectionTool::pairing`]). A press on a handle of the
    /// bounding box the lent Selection tool shows still goes to that tool, and so does a press
    /// anywhere else, including one that a press of the tool gives to something it checks before the
    /// handles (a corner widget, a bracket of type on a path, a gradient mesh point).
    /// Cmd/Ctrl+Alt keeps a press on a segment for deletion. Shared Points keeps every press with Cmd/Ctrl
    /// alone, which deletes the anchors under the pointer.
    fn keeps_cmd_press(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        if self.point_edit(mods) == Some(PointEdit::Delete) {
            return true;
        }
        let cx = &self.context(cx);
        if mods.alt {
            return self.segment_edit_at(cx, p, mods).is_some();
        }
        if self.group || crate::select::bbox_handle_at(cx, p) {
            return false;
        }
        let point = cx.point_tol();
        // The order of the checks is the order `pointer` tries them in on a press.
        let ev = PointerEvent::new(PointerKind::Down, p.x, p.y).with_mods(mods);
        if CornerDrag::hit(cx, &ev, true).is_some_and(|c| !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w)))) {
            return false;
        }
        if path_type_drag(cx, &ev).is_some() {
            return false;
        }
        if self.spine_pick(cx).and_then(|sel| hit_spine_handle(cx, sel, p, point)).is_some() {
            return true;
        }
        if self.mesh.hit(cx, &cx.selection.objects, p).is_some() {
            return false;
        }
        hit_handle(cx, p, point).is_some()
    }
    /// Escape during a drag (anchors, handles, segments, objects, type areas, blend spines, mesh
    /// points, corner widgets, the brackets of type on a path, a marquee) cancels it: what it moved
    /// goes back and the tool waits for the next press (#1743).
    /// With Group Selection, E during a marquee drag makes the marquee select only the objects
    /// entirely inside it, whole, and E pressed again makes it select what it selects by default.
    /// The arrow keys nudge picked mesh points, selected frame anchors of area type and the picked
    /// points of a blend's spine while only that blend is selected, and before those, with
    /// [`ToolContext::arrow_keys_move_handles`] on, picked direction handles.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        let cx = &self.context(cx);
        // Up and Down while a corner widget is pressed: the corners' kind (#2898).
        if let (ToolKey::Up | ToolKey::Down, State::Corner(c)) = (key, &mut self.state) {
            return c.step_kind(key == ToolKey::Up);
        }
        if let Some(out) = self.nudge_picked(cx, key, mods) {
            self.hover = None;
            return out;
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
        let frame = matches!(self.state, State::TypeArea { .. }) && !self.frame.is_empty();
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
        self.frame_edge_click = false;
        self.fill_press = None;
        match (frame, handles) {
            (true, _) => vec![Action::Cancel, Action::Notify(FRAME_PICKED.into())],
            (_, true) => vec![Action::Cancel, Action::Notify(HANDLES_PICKED.into())],
            _ => vec![Action::Cancel],
        }
    }
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        self.claims_key_with(cx, key, Mods::default())
    }
    /// Alt with an arrow key copies the selection, so picked spine points and direction handles leave it to the window.
    fn claims_key_with(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> bool {
        let cx = &self.context(cx);
        (matches!(self.state, State::Corner(_)) && matches!(key, ToolKey::Up | ToolKey::Down))
            || self.claims_letter(key)
            || self.handle_nudge(cx, key, mods).is_some()
            || self.mesh_nudge(cx, key, Mods::default()).is_some()
            || self.frame_nudge(cx, key, Mods::default()).is_some()
            || self.spine_nudge(cx, key, mods).is_some()
            || (key == ToolKey::Escape
                && (cx.selection.key_anchor.is_some() || !matches!(self.state, State::Idle) || !self.picked_handles(cx).is_empty()))
    }
    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if what == "blendSpinePinned"
            && let Some(pin) = self.spine_pin.take()
            && let Some(numbers) = SpineNumbers::of(cx.doc, pin.id)
            && pin.count() == numbers.count
            && let Some((_, anchor)) = self.spine.as_mut().filter(|(held, _)| *held == pin.id)
        {
            self.spine_numbers = Some(numbers);
            (*anchor, self.spine_more) = pin.picks(*anchor, &self.spine_more);
        }
        if what == FRAME_PICKED {
            self.frame_revision = cx.revision;
        }
        if what == HANDLES_PICKED {
            self.handles_revision = cx.revision;
        }
        // The copies are selected now. A copy that failed leaves the originals selected and their points picked.
        if what == MESHES_COPIED && !self.mesh.picked_meshes().any(|id| cx.selection.contains(id)) {
            self.mesh.unfocus();
        }
    }
    /// An edit, Undo or Redo the tool did not make (an arrow-key nudge of path anchors among them)
    /// may have moved the highlighted point: the highlight goes until the next hover. The picked points of a
    /// spine stay while their numbers hold ([`Self::after_command`]).
    fn history_moved(&mut self) {
        self.hover = None;
        self.edge_hover = None;
    }
    fn holds_numbered_points(&self) -> bool {
        self.numbered_spine().is_some()
    }
    /// A command that numbered the points of the spine with picked points anew, or removed the blend, lets the
    /// picks go ([`Self::spine_renumbered`]) and ends the press on that spine. The session ends a drag of it
    /// ([`Self::dragged_spine`]), and the next event of that drag drops the rest.
    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        if self.spine_renumbered(cx) {
            if self.drags_spine() {
                (self.spine, self.spine_more, self.spine_pin) = (None, vec![], None);
            } else {
                self.let_spine_go();
            }
        }
        vec![]
    }
    fn pointer_cmd_released(&mut self) {
        self.cmd.release();
    }

    /// The press picks on `shown`; a move held by a point that is no longer where it was snaps by the pointer.
    fn press_shown(&mut self, shown: &ToolContext, now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let (shown, now) = (&self.context(shown), &self.context(now));
        let out = self.pointer(shown, ev);
        let (shown, now) = (&self.context(shown), &self.context(now));
        self.guide.on_moved(now);
        self.click_revision = now.revision;
        self.shown_click = self.click.map(|anchor| (now.revision, self.click_on_picked_anchor(shown, anchor)));
        if let State::SegmentEdit { press, target } = self.state {
            // What a drag does with the press is picked now, while the art shown under it is at hand.
            let picked = self.press_under_segment(shown, &press, target.operation);
            self.settle_press(shown, now, ev, &picked);
            (self.click_segment, self.click_group) = (None, None);
            let target = SegmentEdit { revision: now.revision, ..target };
            self.segment_drag = Some((std::mem::replace(&mut self.state, State::SegmentEdit { press, target }), picked));
        } else {
            self.settle_press(shown, now, ev, &out);
        }
        out
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let cx = &self.context(cx);
        self.handle_hover = None;
        self.bracket_hover = (ev.kind == PointerKind::Move).then_some(ev.pos);
        // The session takes Cmd/Ctrl off the press it lends the tool for, while the drags after it
        // still carry it.
        self.cmd.note(ev);
        if ev.kind == PointerKind::Down {
            (self.segment_drag, self.shown_click) = (None, None);
        }
        if let Some(out) = self.guide.pointer(cx, ev) {
            return out;
        }
        let p = ev.pos;
        // Anchors and handle ends are picked from a little further than segments and objects.
        let (tol, point) = (cx.pick_tol(), cx.point_tol());
        // A press may move the highlighted point: the next hover marks it again.
        self.hover = self.hover.filter(|_| ev.kind == PointerKind::Move);
        self.spine_pin = self.spine_pin.take().filter(|_| ev.kind != PointerKind::Down);
        if self.pressed_spine_renumbered(cx, ev.kind) {
            return self.let_spine_go();
        }
        if self.pressed_mesh_part_lost(ev.kind) {
            self.state = State::Idle;
            return vec![];
        }
        match (ev.kind, self.state.clone()) {
            (PointerKind::Down, _) if self.group => self.press_group(cx, ev, p, tol),
            (PointerKind::DoubleClick, _) if self.group => release_guide_at(cx, p, ev.mods).into_iter().collect(),
            (PointerKind::DoubleClick, _) if !self.group => self.double_click(cx, ev, p),
            (PointerKind::Move, State::Idle) => {
                self.update_hover(cx, p, ev.mods);
                vec![]
            }
            (PointerKind::Down, _) => {
                self.handle_offset = Vec2::ZERO;
                self.segment_hover = None;
                self.edge_hover = None;
                self.fill_press = None;
                // A press anywhere but on a handle lets the picked handles go.
                let picks = self.picked_handles(cx);
                self.handles.clear();
                self.handle_press = None;
                self.click = None;
                self.click_segment = None;
                self.click_revision = cx.revision;
                self.click_group = None;
                self.alt_move_press = false;
                self.frame_click = None;
                self.frame_edge_click = false;
                self.mesh_picks = None;
                if let Some(c) = CornerDrag::hit(cx, ev, true)
                    && !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w)))
                {
                    self.state = State::Corner(c);
                    return vec![];
                }
                if let Some(drag) = path_type_drag(cx, ev) {
                    self.state = drag;
                    return vec![];
                }
                if let Some(sel) = self.spine_pick(cx)
                    && let Some((out, origin)) = hit_spine_handle(cx, sel, p, point)
                {
                    self.state = State::SpineHandle { id: sel.0, anchor: sel.1, out, origin };
                    self.remember_spine_pin(cx, sel.0, false);
                    return vec![Action::Begin("Reshape Spine".into())];
                }
                let held = self.spine_pick(cx);
                let spine = self.spine.take();
                let more = std::mem::take(&mut self.spine_more);
                self.snapped = false;
                if let Some(out) = self.press_mesh(cx, ev, p) {
                    return out;
                }
                // Shift keeps the picked mesh points: it adds to the selection. A press that moves the
                // selection gives them back ([`Self::settle_mesh_points`]).
                let points = (!ev.mods.shift).then(|| self.mesh.let_go());
                self.mesh_picks = points.clone();
                if let Some(handle) = hit_handle(cx, p, point) {
                    // The selection stays as it is, and so do the points picked with it.
                    if let Some(points) = points {
                        self.mesh.take_back(cx, points);
                    }
                    return self.press_handle(cx, ev, p, handle, picks);
                }
                if let Some(edit) = self.point_edit(ev.mods) {
                    if let Some(points) = points {
                        self.mesh.take_back(cx, points);
                    }
                    self.state = State::Idle;
                    let action = Self::press_point_edit(cx, p, edit);
                    if action.is_none() {
                        self.handles = picks;
                        if edit == PointEdit::Add && Self::fill_press_target(cx, ev, p, tol) {
                            // It adds nothing there, and a drag moves the selection as one without Alt does.
                            self.press_fill(cx, true, p);
                            self.hold_spine_points(cx, p, held, more);
                        } else {
                            (self.spine, self.spine_more) = (spine, more);
                        }
                    }
                    return action.into_iter().collect();
                }
                if let Some(hit) = hit_spine_point(cx, p, point) {
                    // The points of this spine picked before.
                    let picked = held.filter(|(h, _)| *h == hit.0).map(|(_, a)| more.into_iter().chain([a]).collect()).unwrap_or_default();
                    return self.press_spine_point(cx, ev, p, hit, picked);
                }
                if let Some((id, si, ai, grab)) = hit_anchor(cx, p, point) {
                    let out = self.press_anchor(cx, ev, p, (id, si, ai, grab));
                    self.settle_mesh_points(cx, ev, points, None, &out);
                    return out;
                }
                if let Some((id, center)) = hit_center(cx, p, point) {
                    let out = self.press_center(cx, ev, p, id, center);
                    self.settle_mesh_points(cx, ev, points, Some(&[id]), &out);
                    return out;
                }
                if let Some((id, anchors)) = hit_frame_edge(cx, p, tol) {
                    let out = self.press_frame_edge(cx, id, anchors, p, ev.mods.shift);
                    self.settle_mesh_points(cx, ev, points, None, &out);
                    return out;
                }
                if let Some(drag) = spine_segment_drag(cx, p, ev.mods, held, &more, || hit_test(cx.doc, p, cx.selection_hit_options())) {
                    self.press_spine_segment(cx, p, drag);
                    return vec![];
                }
                if let Some(out) = self.guide.press(cx, ev) {
                    self.state = State::Idle;
                    return out;
                }
                if let Some((out, pressed)) = self.press_moved_grid_or_drawn(cx, ev, p, tol) {
                    let pressed = self.fill_press.is_none().then_some(&pressed[..]);
                    self.settle_mesh_points(cx, ev, points, pressed, &out);
                    self.hold_spine_points(cx, p, held, more);
                    return out;
                }
                if let Some((out, id)) = self.press_hidden(cx, ev, p) {
                    let pressed = [id];
                    let pressed = self.fill_press.is_none().then_some(&pressed[..]);
                    self.settle_mesh_points(cx, ev, points, pressed, &out);
                    self.hold_spine_points(cx, p, held, more);
                    return out;
                }
                if let Some(out) = self.press_unselected_center(cx, ev, p, point) {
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
            (PointerKind::Drag, State::Segment { id, si, seg, t, start, began, with }) => {
                self.drag_segment(cx, ev, p, (id, si, seg, t), (start, began), with)
            }
            (PointerKind::Drag, State::MoveObject { start, grab, hold, edge, began, .. }) => {
                self.drag_move_object(cx, ev, p, (start, grab, hold, edge, began))
            }
            (PointerKind::Drag, State::TypeArea { items, start, began, deselect }) => self.drag_type_area(cx, ev, p, items, (start, began), deselect),
            (PointerKind::Drag, State::Handles { handle, from, start, items, began }) => {
                self.drag_handles(cx, ev, p, handle, (from, start, began), items)
            }
            (PointerKind::Up, State::Handles { handle, began, .. }) => self.release_handles(handle, began),
            (PointerKind::Drag, State::Handle { id, si, ai, out, drag: Some(drag), with }) => {
                self.drag_handle(cx, ev, p, (id, (si, ai, out)), drag, with)
            }
            (PointerKind::Drag, State::Handle { id, si, ai, out, drag: None, .. }) => {
                let pairing = self.pairing(cx, ev);
                let q = self.snap_handle(cx, (id, si, ai), p + self.handle_offset, ev.mods.shift, pairing);
                let cmd = if cx.doc.node(id).is_some_and(is_path_type) { "text.setPathHandle" } else { "path.setHandle" };
                let mut params = json!({"id": id.0, "subpath": si, "anchor": ai, "which": if out {"out"} else {"in"}, "x": q.x, "y": q.y, "independent": ev.mods.alt});
                if let Some(pairing) = pairing {
                    params[pairing.param()] = json!(true);
                }
                vec![Action::Preview(cmd.into(), drawn::on_canvas(cx, [id], params))]
            }
            (PointerKind::Drag, State::SpinePoint { id, anchor, from, start, began }) => {
                self.drag_spine_point(cx, ev, (id, anchor), from, (start, began))
            }
            (PointerKind::Drag, State::SpineSegment { id, seg, t, start, began }) => {
                let mut out = vec![];
                if !began {
                    if p.distance(start) < cx.tol(3.0) {
                        return out;
                    }
                    out.push(Action::Begin("Reshape Spine".into()));
                    self.state = State::SpineSegment { id, seg, t, start, began: true };
                    self.remember_spine_pin(cx, id, false);
                }
                let d = p - start;
                out.push(Action::Preview(
                    "object.blend.spine.reshapeSegment".into(),
                    json!({"id": id.0, "segment": seg, "t": t, "dx": d.x, "dy": d.y, "perpendicular": ev.mods.shift}),
                ));
                out
            }
            (PointerKind::Drag, State::SpineHandle { id, anchor, out, origin }) => {
                drag_spine_handle(cx, ev, (id, anchor, out, origin), p + self.handle_offset, self.pairing(cx, ev))
            }
            (PointerKind::Drag, State::Mesh) => self.mesh.drag_to(cx, p, ev.mods.alt).unwrap_or_default(),
            (PointerKind::Up, State::Mesh) => {
                self.state = State::Idle;
                self.mesh.release().unwrap_or_default()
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
            (PointerKind::Up, State::Corner(c)) => {
                self.state = State::Idle;
                c.finish()
            }
            (PointerKind::Drag, State::Bracket(mut b)) => {
                let out = b.drag(cx, p, ev.mods.cmd);
                self.state = State::Bracket(b);
                out
            }
            (PointerKind::Up, State::Bracket(b)) => {
                self.state = State::Idle;
                b.finish()
            }
            (PointerKind::Drag, State::Tracking(mut t)) => {
                let out = t.drag(cx, p);
                self.state = State::Tracking(t);
                out
            }
            (PointerKind::Up, State::Tracking(t)) => {
                self.state = State::Idle;
                t.finish()
            }
            (
                PointerKind::Up,
                State::MoveAnchors { began, .. } | State::MoveObject { began, .. } | State::Segment { began, .. } | State::TypeArea { began, .. },
            ) => {
                let moves = matches!(self.state, State::MoveAnchors { .. } | State::MoveObject { .. });
                let copies = began && matches!(self.state, State::MoveObject { .. }) && self.move_copies;
                let alt_click = std::mem::take(&mut self.alt_move_press) && !began;
                let on_point = self.mesh.end_press_with_selection(began);
                let mut out = self.release_move(cx, began);
                // A click that selects something else lets the picked mesh points go; one that makes an anchor
                // the key anchor keeps the selection.
                let changes_selection = out.iter().any(|a| matches!(a, Action::Exec(cmd, _) if cmd.starts_with("select.") && cmd != "select.key"));
                if alt_click || (moves && !on_point && changes_selection) {
                    self.mesh.unfocus();
                }
                if copies && !self.mesh.selection().is_empty() {
                    out.push(Action::Notify(MESHES_COPIED.into()));
                }
                out
            }
            (PointerKind::Drag, State::FillWithGuide { start }) if p.distance(start) >= cx.tol(3.0) => {
                self.fill_press = None;
                vec![]
            }
            (PointerKind::Up, State::FillWithGuide { .. }) => self.release_move(cx, false),
            (PointerKind::Up, State::SpinePoint { began, .. } | State::SpineSegment { began, .. }) => {
                let mut actions = self.outdated_spine_drag(cx, ev);
                actions.extend(self.release_move(cx, began));
                actions.extend(self.spine_pin_notification());
                actions
            }
            (PointerKind::Up, State::Handle { .. } | State::SpineHandle { .. }) => {
                self.state = State::Idle;
                self.guides.clear();
                let mut out = vec![Action::Commit];
                out.extend(self.pick_clicked_handle());
                out.extend(self.spine_pin_notification());
                out
            }
            (PointerKind::Up, State::Marquee { start, toggle, enclosed, whole, .. }) => self.release_marquee(cx, p, (start, toggle, enclosed, whole)),
            _ => vec![],
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let cx = &self.context(cx);
        match &self.state {
            State::Marquee { start, cur, .. } => {
                let mut out = self.edge_overlays(cx);
                out.push(Overlay::Marquee(Rect::from_points(*start, *cur)));
                out
            }
            State::Corner(c) => c.overlays(cx),
            _ => {
                let mut out = self.edge_overlays(cx);
                out.extend(self.spine_overlays(cx));
                out.extend(self.mesh.overlays(cx, &|id| cx.selection.contains(id)));
                if !self.group {
                    if let Some(sp) = &cx.selection.symbol_part
                        && let Some(mut path) =
                            cx.doc.node(sp.instance).and_then(|n| symbol_part_outline_in_view(cx.doc, n, &sp.path, cx.hit_options()))
                    {
                        path.apply_affine(drawn_transform(cx.doc, sp.instance));
                        out.push(Overlay::Path { path, color: cx.doc.layer_color(sp.instance), width: 1.0, dashed: false });
                    }
                    out.extend(frame_overlays(cx, &self.frame_anchors(cx)));
                    out.extend(type_path_handles(cx));
                    out.extend(picked_handle_overlays(cx, &self.picked_handles(cx)));
                    let drag = if let State::Bracket(b) = &self.state { Some(b) } else { None };
                    out.extend(pathtype::overlays(cx, self.bracket_hover, drag));
                    let drag = if let State::Tracking(t) = &self.state { Some(&**t) } else { None };
                    out.extend(tracking_overlays(cx, drag));
                }
                if matches!(self.state, State::Handle { .. } | State::Handles { .. } | State::MoveAnchors { .. } | State::MoveObject { .. }) {
                    out.extend(self.guides.iter().cloned());
                }
                if let Some((id, p)) = self.hover_mark(cx) {
                    let color = cx.doc.layer_color(id);
                    // A picked mesh point keeps its filled square; the ring marks it.
                    if !out.iter().any(|o| matches!(o, Overlay::Anchor { p: q, filled: true, .. } if *q == p)) {
                        out.push(Overlay::Anchor { p, color, filled: false, size: 8.0 });
                    }
                    // The canvas draws every anchor square at the Size preference, so the ring
                    // tells the marked point from the points around it.
                    let ring = craft_geom::kurbo::Circle::new(p, cx.tol(HOVER_RING)).to_path(cx.tol(0.25));
                    out.push(Overlay::Path { path: ring, color, width: 1.0, dashed: false });
                }
                if let Some(target) = self.segment_hover.filter(|_| matches!(self.state, State::Idle)).and_then(|target| target.overlay(cx)) {
                    out.push(target);
                }
                if matches!(self.state, State::Idle)
                    && let Some(label) = self.handle_hover.and_then(|hover| hover.label(cx))
                    && !self.bracket_hover.is_some_and(|pointer| {
                        if cx.plane_widget.is_none() {
                            return false;
                        }
                        let grid = PerspectiveGrid::current(cx.doc);
                        grid.visible && grid.widget_hit_cx(cx, pointer).is_some()
                    })
                {
                    out.push(label);
                }
                out.extend(self.guide.overlays(cx));
                out
            }
        }
    }
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        let cx = &self.context(cx);
        if self.shared { self.shared_cursor(cx, p, m) } else { self.direct_cursor(cx, p, m) }
    }
}

impl DirectSelectionTool {
    /// Show the anchor edit cursor or badge the Direct Selection cursor where appropriate.
    fn shared_cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        // An anchor edit takes priority over finding shared segments for the selection cursor.
        if matches!(self.state, State::Idle)
            && !self.guide.busy()
            && let Some(edit) = self.edits_points_at(cx, p, m)
        {
            return match edit {
                PointEdit::Add => Cursor::SharedPointsAdd,
                PointEdit::Delete => Cursor::SharedPointsDelete,
            };
        }
        let direct = self.direct_cursor(cx, p, m);
        if matches!(
            self.state,
            State::Handle { .. }
                | State::Handles { .. }
                | State::SpineHandle { .. }
                | State::SpinePoint { .. }
                | State::SpineSegment { .. }
                | State::TypeArea { .. }
        ) {
            return direct;
        }
        match direct {
            Cursor::ArrowHollow
                if matches!(self.state, State::Idle)
                    && matches!(
                        spine_segment_drag(cx, p, m, self.spine_pick(cx), &self.spine_more, || hit_test(cx.doc, p, cx.selection_hit_options())),
                        Some(SpineSegmentDrag::Move { .. })
                    ) =>
            {
                direct
            }
            Cursor::ArrowHollow => Cursor::SharedPoints,
            Cursor::DirectAnchor => Cursor::SharedPointsAnchor,
            Cursor::DirectAnchorSelected => Cursor::SharedPointsAnchorSelected,
            Cursor::ReshapeSegment if !matches!(self.state, State::Idle) || !on_spine_curve(cx, p) => Cursor::SharedPointsSegment,
            Cursor::Arrow => Cursor::SharedPointsMove,
            Cursor::SelectionCopy => Cursor::SharedPointsCopy,
            other => other,
        }
    }

    /// The cursor of Direct Selection, or of Group Selection, at `p`.
    fn direct_cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        if !self.group
            && (matches!(self.state, State::Corner(_))
                || corners::widget_at(cx, p, true).is_some_and(|(picked, w)| picked || !yields_to_point(cx, p, w)))
        {
            return Cursor::CornerRadius;
        }
        if !self.group {
            let hover = || path_type_drag(cx, &PointerEvent::new(PointerKind::Move, p.x, p.y));
            match &self.state {
                State::Bracket(_) => return Cursor::PathBracket,
                State::Tracking(_) => return Cursor::ArrowHollow,
                _ => match hover() {
                    Some(State::Bracket(_)) => return Cursor::PathBracket,
                    Some(_) => return Cursor::ArrowHollow,
                    None => {}
                },
            }
        }
        let rest = if self.group { Cursor::GroupSelection } else { Cursor::ArrowHollow };
        if !self.group {
            match self.state {
                // Alt-dragging leaves a copy behind.
                State::MoveObject { began: true, .. } if self.fill_press.is_none() && cx.drag_copies(m.alt, self.move_copies) => {
                    return Cursor::SelectionCopy;
                }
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
                State::Idle if !self.guide.busy() => {
                    if let Some(c) = self.part_under(cx, p, m) {
                        return c;
                    }
                }
                _ => {}
            }
        }
        // A marked point takes a new press before a guide does.
        self.guide
            .cursor(cx, p)
            .filter(|_| self.guide.busy() || (!self.over_focused_spine_handle(cx, p) && self.hover_mark(cx).is_none()))
            .unwrap_or(rest)
    }

    /// The handle of a focused spine point, while its blend is selected, takes a press before other points.
    fn over_focused_spine_handle(&self, cx: &ToolContext, p: Point) -> bool {
        self.spine_pick(cx).and_then(|sel| hit_spine_handle(cx, sel, p, cx.point_tol())).is_some()
    }

    /// A press at `p` takes a mesh point or handle, a direction handle's end, the clicked spine
    /// point's handle or a spine point, before any anchor or segment.
    fn takes_point(&self, cx: &ToolContext, p: Point) -> bool {
        let point = cx.point_tol();
        self.mesh.hit(cx, &cx.selection.objects, p).is_some()
            || hit_handle(cx, p, point).is_some()
            || self.over_focused_spine_handle(cx, p)
            || hit_spine_point(cx, p, point).is_some()
    }

    /// The cursor for the path part a press at `p` takes, in the press's order: an anchor (its
    /// square filled when its path is selected), then a curved segment a drag reshapes (a path's
    /// not selected whole, or a selected blend's spine's). A straight spine segment a press moves
    /// shows the plain arrow before ruler guides and the art below it. Handles, mesh and spine
    /// points, frame edges, ruler guides, straight segments, a shared edge that is straight in
    /// another shape and fills keep the plain cursor.
    fn part_under(&self, cx: &ToolContext, p: Point, m: Mods) -> Option<Cursor> {
        let tol = cx.pick_tol();
        if self.takes_point(cx, p) {
            return None;
        }
        // Use the same anchor cue as Highlight anchors on mouse over.
        let hit = hit_test(cx.doc, p, cx.selection_hit_options());
        if let Some((id, _)) = hovered_anchor_with_hit(cx, p, hit.as_ref(), || !self.press_comes_before_mesh_point(cx, p, m)) {
            return Some(if in_selection(cx, id) { Cursor::DirectAnchorSelected } else { Cursor::DirectAnchor });
        }
        if hit_frame_edge(cx, p, tol).is_some() {
            return None;
        }
        match spine_segment_drag(cx, p, m, self.spine_pick(cx), &self.spine_more, || hit.clone()) {
            Some(SpineSegmentDrag::Bend { .. }) => return Some(Cursor::ReshapeSegment),
            // A press takes it before a ruler guide or the art below it, which have cursors of their own.
            Some(SpineSegmentDrag::Move { .. }) => return Some(Cursor::ArrowHollow),
            None => {}
        }
        if m.shift || self.guide.cursor(cx, p).is_some() {
            return None;
        }
        let h = hit?;
        let whole = in_selection(cx, h.leaf) && cx.selection.partial(h.leaf).is_none();
        let curve = Some(&h)
            .filter(|h| matches!(h.kind, HitKind::Stroke | HitKind::Outline) && !cx.doc.node(h.leaf).is_some_and(is_connector))
            .and_then(|h| segment_at(cx, h.leaf, p))
            .filter(|s| s.curved)?;
        // On a straight edge of another shape, the two move instead of bending.
        // The document is searched for it only where the answer can matter.
        let segment = (curve.si, curve.seg);
        let search = whole || self.shared && shared::nearly_straight(cx, h.leaf, segment);
        let with = if search { self.segments_with(cx, h.leaf, segment) } else { vec![] };
        if with.iter().any(|s| s.straight) {
            return None;
        }
        // A press on an edge a shape selected whole shares picks the edge, as on one not selected.
        (!whole || shared::parts_segment(cx, &with)).then_some(Cursor::ReshapeSegment)
    }
}

/// Whether `p` is on a curved segment of a selected blend's spine.
fn on_spine_curve(cx: &ToolContext, p: Point) -> bool {
    matches!(hit_spine_segment(cx, p, cx.pick_tol()), Some((.., false)))
}

/// The anchor within a press's reach of `p` ([`ToolContext::point_tol`]): what Highlight anchors
/// on mouse over marks. An anchor of the selection comes first. On a clipping path's edge, and where a
/// mask hides the anchor of the art hit there, it is else the one [`hit_anchor`] picks, which can be
/// another path's. In each of these cases it is none where a press takes a handle or another control first.
fn hovered_anchor(cx: &ToolContext, p: Point) -> Option<(NodeId, Point)> {
    let hit = hit_test(cx.doc, p, cx.selection_hit_options());
    hovered_anchor_with_hit(cx, p, hit.as_ref(), || {
        let tol = cx.point_tol();
        hit_handle(cx, p, tol).is_none() && hit_spine_point(cx, p, tol).is_none()
    })
}

fn hovered_anchor_with_hit(cx: &ToolContext, p: Point, hit: Option<&Hit>, can_expand: impl Fn() -> bool) -> Option<(NodeId, Point)> {
    let tol = cx.point_tol();
    let masks = Masks::new(cx);
    let drawn = |id: NodeId| {
        if !cx.guides_pickable && cx.doc.node(id)?.is_guide() {
            return None;
        }
        drawn_editable_path(cx, id)
    };
    // The paths inside a selected group come before an object above them, as a press takes them.
    if !cx.selection.objects.is_empty()
        && let Some(anchor) = selected_part_boxes(cx)
            .iter()
            .filter(|(id, b)| b.inflate(tol, tol).contains(p) && in_scope(cx.doc, cx.isolation, *id))
            .find_map(|&(id, _)| {
                let path = drawn(id)?;
                nearest_anchor(&masks, id, &path, p, tol).map(|(.., a)| (id, a))
            })
    {
        return can_expand().then_some(anchor);
    }
    // A normal path can have an anchor in front of the lone anchor even without a painted hit.
    // Use the press picker for the same target when their tolerances overlap.
    if lone_anchor_near(cx, p, tol, hit) {
        return hit_anchor(cx, p, tol).map(|(id, .., a)| (id, a));
    }
    // An unselected anchor's click radius can extend beyond the artwork's ordinary
    // selection tolerance. Look for nearby art at that radius before using the
    // press picker, so empty canvas does not require another full anchor walk.
    if hit.is_none()
        && tol > cx.pick_tol()
        && hit_test(cx.doc, p, vectorcraft_doc::hit::HitOptions { tol, ..cx.selection_hit_options() }).is_some()
        && can_expand()
    {
        return hit_anchor(cx, p, tol).map(|(id, .., a)| (id, a));
    }
    let hit = hit?;
    let id = compound_part_hit(cx.doc, hit.leaf, p, tol).unwrap_or(hit.leaf);
    let path = drawn(id);
    let anchor = path.as_deref().and_then(|path| nearest_anchor(&masks, id, path, p, tol)).map(|(.., a)| (id, a));
    // A clipping path is hit before the art drawn over it, but a press takes the anchors of that art
    // first, and passes over an anchor a mask hides to one of another path.
    if at_a_mask(cx, id, path.as_deref().filter(|_| anchor.is_none()), p, tol) {
        return if can_expand() { hit_anchor(cx, p, tol).map(|(id, .., a)| (id, a)) } else { None };
    }
    anchor
}

/// Whether object `id` is part of a clipping path, or is clipped and `path` has an anchor within `tol`
/// of `p`. `path`: its drawn path, when no anchor of it near `p` shows.
fn at_a_mask(cx: &ToolContext, id: NodeId, path: Option<&PathData>, p: Point, tol: f64) -> bool {
    let chain = cx.doc.ancestry(id).unwrap_or_default();
    let mut around = chain.windows(2).filter_map(|pair| clipping_child(cx.doc, pair)).peekable();
    around.peek().is_some() && (around.any(|(_, clips)| clips) || path.is_some_and(|path| path.anchors().any(|(.., a)| a.p.distance(p) <= tol)))
}

/// For `pair`, a container and its child: the container when it clips, and whether the child is its
/// clipping path.
fn clipping_child(doc: &vectorcraft_doc::Document, pair: &[NodeId]) -> Option<(NodeId, bool)> {
    let &[holder, child] = pair else { return None };
    let holder = doc.node(holder).filter(|n| n.clips())?;
    Some((holder.id, holder.clipping_path()?.id == child))
}

fn anchor_occluding_fill(cx: &ToolContext, hit: &Hit) -> bool {
    hit.kind == HitKind::Fill && cx.doc.node(hit.leaf).is_none_or(|node| !node.is_guide())
}

/// A lone anchor has no segment for the painted hit test to pick. Cache positions and check
/// visibility only for the anchors within the pointer's reach.
fn lone_anchor_near(cx: &ToolContext, p: Point, tol: f64, hit: Option<&Hit>) -> bool {
    let lone = crate::select::lone_anchors(cx, || {
        let mut points = vec![];
        let editable = cx.doc.editable();
        let reads = |n: &Node| editable(n.id) && n.path_data().is_some_and(|path| path.subpaths.iter().any(|part| part.anchors.len() == 1));
        walk_drawn(cx.doc, cx.isolation, reads, |node, drawn, _| {
            if let Some(path) = drawn.path_data() {
                points.extend(path.subpaths.iter().filter(|part| part.anchors.len() == 1).map(|part| (node.id, part.anchors[0].p)));
            }
        });
        points.sort_unstable_by(|a, b| a.1.x.total_cmp(&b.1.x));
        points.into()
    });
    let first = lone.partition_point(|(_, a)| a.x.total_cmp(&(p.x - tol)).is_lt());
    let last = lone.partition_point(|(_, a)| !a.x.total_cmp(&(p.x + tol)).is_gt());
    let fill = hit.filter(|h| !cx.outline && anchor_occluding_fill(cx, h));
    let masks = Masks::new(cx);
    lone[first..last].iter().any(|&(id, a)| {
        a.distance(p) <= tol
            && (cx.guides_pickable || cx.doc.node(id).is_some_and(|n| !n.is_guide()))
            && fill.is_none_or(|h| above(cx, p, id, h.leaf) || anchor_in_fill(cx, id, p, tol, h))
            && masks.show(id)(a)
    })
}

/// The frame anchors of the selected area type and the path anchors of the selected type on a
/// path, which Direct Selection drags; the `selected` frame anchors are filled.
/// A ring around the end of each picked direction handle.
fn picked_handle_overlays(cx: &ToolContext, picked: &PickedHandles) -> Vec<Overlay> {
    let mut out = vec![];
    for (id, set) in picked {
        let Some(pd) = drawn::path(cx.doc, *id) else { continue };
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
        if !cx.doc.node(*id).is_some_and(|n| is_area_type(n) || is_path_type(n)) {
            continue;
        }
        let Some(frame) = drawn_editable_path(cx, *id) else { continue };
        let color = cx.doc.layer_color(*id);
        let picked = selected.iter().find(|(s, _)| s == id).map(|(_, v)| v.as_slice()).unwrap_or_default();
        out.extend(frame.anchors().map(|(si, ai, a)| Overlay::Anchor { p: a.p, color, filled: picked.contains(&(si, ai)), size: 5.0 }));
    }
    out
}

impl DirectSelectionTool {
    fn update_hover(&mut self, cx: &ToolContext, p: Point, mods: Mods) {
        if !self.group && cx.smart_guides && cx.anchor_path_labels {
            self.handle_hover = self.hovered_handle(cx, p, mods).map(|point| HandleHover::new(cx, point));
        }
        self.hover_checked.take();
        self.hover = if self.group || !cx.highlight_anchors || self.handle_hover.is_some() {
            None
        } else {
            self.hovered_point(cx, p, mods).map(|(owner, point)| HoverPoint {
                owner,
                selected_with: selected_with(cx, owner),
                masks_from: masks_from(cx, owner),
                point,
                pointer: p,
                mods,
                screen: cx.screen,
                scope: HoverScope::of(cx),
            })
        };
        self.segment_hover = self.segment_edit_at(cx, p, mods);
        let edge = cx.edges.then(|| self.edge_under(cx, p, mods, self.segment_hover)).flatten();
        let before = self.edge_hover.take();
        self.edge_hover = match edge {
            Some((edge, press)) => Some(EdgeHover::at(cx, edge, press, before)),
            None => self.dragged_anchor_under(cx, p, mods).map(|anchor| EdgeHover::at_anchor(cx, anchor, before)),
        };
    }

    /// The anchor that a drag from `p` moves with Shared Points, whose edges the hover marks. None with the edges
    /// hidden, and with a modifier that gives the press another meaning.
    fn dragged_anchor_under(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<(NodeId, AnchorRef)> {
        if !self.shared || !cx.edges || mods.alt || mods.cmd || self.press_comes_before_mesh_point(cx, p, mods) {
            return None;
        }
        if hit_handle(cx, p, cx.point_tol()).is_some() || self.mesh.hit(cx, &cx.selection.objects, p).is_some() {
            return None;
        }
        // A drag of a shape selected whole moves it as one.
        let alone = |id: NodeId| cx.selection.partial(id).is_some() || !in_selection(cx, id);
        hit_anchor(cx, p, cx.point_tol()).filter(|(id, ..)| alone(*id)).map(|(id, si, ai, _)| (id, (si, ai)))
    }

    /// The direction-handle tip a press at `p` takes, after controls with higher priority.
    pub fn hovered_handle(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<Point> {
        let cx = &self.context(cx);
        if cx.plane_widget.is_some() {
            let grid = PerspectiveGrid::current(cx.doc);
            if grid.visible && grid.widget_hit_cx(cx, p).is_some() {
                return None;
            }
        }
        let (id, si, ai, out) = hit_handle(cx, p, cx.point_tol())?;
        if (mods.cmd && !self.keeps_cmd_press(cx, p, mods))
            || self.press_comes_before_mesh_point(cx, p, mods)
            || self.mesh.hit(cx, &cx.selection.objects, p).is_some()
        {
            return None;
        }
        let path = drawn::drawn_part(cx.doc, id, handle_path)?;
        let anchor = path.subpaths.get(si)?.anchors.get(ai)?;
        Some(if out { anchor.h_out } else { anchor.h_in })
    }

    /// Whether [`Self::hovered_point`] still finds the point `hover` marks where the pointer rests. Looked
    /// up once for what a [`HoverCheck`] names.
    fn still_picked(&self, cx: &ToolContext, hover: &HoverPoint) -> bool {
        let now = HoverCheck {
            revision: cx.revision,
            masks_from: masks_from(cx, hover.owner),
            options: cx.selection_hit_options(),
            point_tol: cx.point_tol(),
            handles_multiple: cx.handles_multiple,
        };
        if let Some((_, picked)) = self.hover_checked.get().filter(|(at, _)| *at == now) {
            return picked;
        }
        #[cfg(test)]
        MARKS_CHECKED.set(MARKS_CHECKED.get() + 1);
        let picked = self.hovered_point(cx, hover.pointer, hover.mods) == Some((hover.owner, hover.point));
        self.hover_checked.set(Some((now, picked)));
        picked
    }

    /// The mark to show now: none once the view, the [`HoverScope`] or whether its owner is selected
    /// differs from when the point was picked, or once a clipping mask that did not count then does
    /// ([`masks_return`]) and a press no longer takes the point ([`Self::still_picked`]). A visible Plane
    /// Switching Widget takes priority at the cached pointer position, even if it appears after the
    /// pointer comes to rest.
    fn hover_mark(&self, cx: &ToolContext) -> Option<(NodeId, Point)> {
        let hover = self.hover.filter(|h| h.screen == cx.screen && cx.highlight_anchors && matches!(self.state, State::Idle))?;
        if hover.scope != HoverScope::of(cx) {
            return None;
        }
        let picked = selected_with(cx, hover.owner);
        let itself = Some(hover.owner);
        if picked != hover.selected_with && (picked == itself || hover.selected_with == itself) {
            return None;
        }
        if masks_return(cx, hover.owner, hover.masks_from) && !self.still_picked(cx, &hover) {
            return None;
        }
        if self.over_focused_spine_handle(cx, hover.pointer) {
            return None;
        }
        if cx.plane_widget.is_some() {
            let grid = PerspectiveGrid::current(cx.doc);
            if grid.visible && grid.widget_hit_cx(cx, hover.pointer).is_some() {
                return None;
            }
        }
        Some((hover.owner, hover.point))
    }

    /// The candidate for Highlight anchors on mouse over at `p`: a point of a selected gradient mesh,
    /// an envelope or its top object's outline ([`MeshEdit::hit`]); else the path anchor [`hovered_anchor`]
    /// finds; else the point of the unselected gradient mesh under `p` that a press picks
    /// ([`crate::meshedit::part_points`]). A mesh point is not marked where a press takes something
    /// else first (the focused point's handle, a corner widget, a bracket, a spine control, and for
    /// an unselected mesh also Alt, a handle, a center, a frame edge or a ruler guide); a path
    /// anchor a press takes first is the candidate instead. A press Cmd (Ctrl elsewhere) lends to
    /// Selection or Group Selection leaves no candidate ([`Tool::keeps_cmd_press`]).
    fn hovered_point(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<(NodeId, Point)> {
        if mods.cmd && !self.keeps_cmd_press(cx, p, mods) {
            return None;
        }
        if let Some(g) = self.mesh.hit(cx, &cx.selection.objects, p) {
            if g.handle.is_some() || self.press_comes_before_mesh_point(cx, p, mods) {
                return None;
            }
            return EditPoints::drawn(cx.doc, g.id).and_then(|points| points.get(g.index)).map(|(q, _)| (g.id, q));
        }
        let hit = hit_test(cx.doc, p, cx.selection_hit_options());
        hovered_anchor_with_hit(cx, p, hit.as_ref(), || !self.takes_point(cx, p) && !self.press_comes_before_mesh_point(cx, p, mods)).or_else(|| {
            if mods.alt {
                return None;
            }
            let id = hit.as_ref()?.leaf;
            let NodeKind::Mesh(m) = &cx.doc.node(id)?.kind else { return None };
            let (tol, point) = (cx.pick_tol(), cx.point_tol());
            let q = drawn_transform(cx.doc, id) * m.points.get(m.point_near(to_stored(cx, id) * p, point)?)?.p;
            if self.press_comes_before_mesh_point(cx, p, mods) || hit_handle(cx, p, point).is_some() || hit_spine_point(cx, p, point).is_some() {
                return None;
            }
            if let Some((id, .., anchor)) = hit_anchor(cx, p, point) {
                return Some((id, anchor));
            }
            if hit_center(cx, p, point).is_some()
                || hit_frame_edge(cx, p, tol).is_some()
                || spine_segment_drag(cx, p, mods, self.spine_pick(cx), &self.spine_more, || hit.clone()).is_some()
                || crate::rulerguide::guide_at(cx, p).is_some()
            {
                return None;
            }
            Some((id, q))
        })
    }

    /// Does a corner widget, type on a path bracket or focused spine handle take a press at `p`
    /// before it reaches the points of a selected mesh?
    fn press_comes_before_mesh_point(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        let ev = PointerEvent::new(PointerKind::Down, p.x, p.y).with_mods(mods);
        CornerDrag::hit(cx, &ev, true).is_some_and(|c| !(c.on_unpicked() && c.widget_center().is_some_and(|w| yields_to_point(cx, p, w))))
            || path_type_drag(cx, &ev).is_some()
            || self.over_focused_spine_handle(cx, p)
    }

    /// Press on a frame anchor of area type: Shift toggles it among the selected frame anchors;
    /// without Shift, one not among them becomes the only one, and one among them becomes the only
    /// one when the press is released without a drag. A drag moves them all.
    fn press_frame_anchor(&mut self, cx: &ToolContext, id: NodeId, anchor: AnchorRef, p: Point, shift: bool) -> Vec<Action> {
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
        // The selected objects follow: the type is selected while it has selected frame anchors, and
        // a click that picks a new anchor without Shift selects that type's type path alone unless
        // the type is the only thing selected. Shift adds or takes away a type path among selected
        // type paths, and the type itself among other selected objects (a marquee's).
        let mut out = vec![];
        let any = picked.contains_key(&id);
        if !shift && !on && (cx.selection.objects != [id] || !cx.selection.guides.is_empty()) {
            out.push(select_type_path(id, "set"));
        } else if shift && cx.selection.contains(id) != any {
            out.push(if cx.selection.is_empty() || cx.selection.is_type_paths() {
                select_type_path(id, "toggle")
            } else {
                Action::Exec("select.toggle".into(), json!({"id": id.0}))
            });
        }
        let items: FrameAnchors = picked.iter().map(|(id, set)| (*id, set.iter().copied().collect())).collect();
        self.state = if items.is_empty() { State::Idle } else { State::TypeArea { items, start: p, began: false, deselect: None } };
        self.frame = picked;
        self.frame_click = (on && !shift).then_some((id, anchor));
        out.push(Action::Notify(FRAME_PICKED.into()));
        out
    }

    /// Press on the edge between the frame anchors `ends` of area type `id`. When both are selected
    /// frame anchors, a drag without Shift moves every selected one, and a click lets them go. Any
    /// other press lets them go at once, and a drag moves the edge alone.
    fn press_frame_edge(&mut self, cx: &ToolContext, id: NodeId, ends: Vec<AnchorRef>, p: Point, shift: bool) -> Vec<Action> {
        let items = self.frame_anchors(cx);
        let held = !shift && items.iter().any(|(owner, picked)| *owner == id && ends.iter().all(|end| picked.contains(end)));
        if !held {
            self.frame.clear();
            return self.press_type_area(cx, id, vec![(id, ends)], p, shift);
        }
        self.frame = items.iter().map(|(id, picked)| (*id, picked.iter().copied().collect())).collect();
        self.state = State::TypeArea { items, start: p, began: false, deselect: None };
        self.frame_edge_click = true;
        vec![Action::Notify(FRAME_PICKED.into())]
    }

    /// Press on area type's frame anchors (a corner, or an edge's two ends) or an anchor of type
    /// on a path's path, of `id`: select its type path (Shift adds it to the selected type paths, or
    /// the type to other selected objects) and get ready to drag `items`. Type already selected
    /// keeps the selection on a plain click. A Shift-click removes a selected type path on release;
    /// dragging keeps it selected and reshapes it.
    fn press_type_area(&mut self, cx: &ToolContext, id: NodeId, items: FrameAnchors, p: Point, shift: bool) -> Vec<Action> {
        let deselect = (shift && cx.selection.is_type_paths() && cx.selection.contains(id)).then_some(id);
        self.state = State::TypeArea { items, start: p, began: false, deselect };
        if cx.selection.contains(id) {
            vec![]
        } else if shift && !cx.selection.is_empty() && !cx.selection.is_type_paths() {
            vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))]
        } else {
            vec![select_type_path(id, if shift { "add" } else { "set" })]
        }
    }

    /// Pick the point `focus` (blend, anchor) of a spine, and `more` of its points with it.
    fn pick_spine_points(&mut self, cx: &ToolContext, focus: Option<(NodeId, usize)>, more: Vec<usize>) {
        self.spine_numbers = focus.and_then(|(id, _)| SpineNumbers::of(cx.doc, id));
        (self.spine, self.spine_more) = (focus, more);
    }

    /// A press on an unselected object's center point (Show Center) where no art is painted (an
    /// unfilled shape) selects the whole object and moves it by the point. Shift and Alt keep their
    /// marquees.
    fn press_unselected_center(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, point: f64) -> Option<Vec<Action>> {
        if ev.mods.shift || ev.mods.alt {
            return None;
        }
        let (id, center) = unselected_center_at(cx, p, point, true)?;
        self.state = State::MoveObject { start: p, grab: None, hold: center, edge: false, began: false, deselect: None };
        self.frame.clear();
        Some(vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))])
    }

    /// A drag of a curved segment: it follows the pointer, with the segments of other paths that bend with it.
    fn drag_segment(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, si, seg, t): (NodeId, usize, usize, f64),
        (start, began): (Point, bool),
        with: Vec<SharedSegment>,
    ) -> Vec<Action> {
        let mut out = vec![];
        if !began {
            if p.distance(start) < cx.tol(3.0) {
                return out;
            }
            out.push(Action::Begin("Reshape".into()));
            self.follow = if self.shared { shared::beside_segments(cx, (id, si, seg), &with) } else { Followers::default() };
        }
        let d = p - start;
        let params = json!({"id": id.0, "subpath": si, "segment": seg, "t": t, "dx": d.x, "dy": d.y, "perpendicular": ev.mods.shift});
        let params = shared::with_followers(shared::with_segments(params, &with), &self.follow);
        let ids = std::iter::once(id).chain(with.iter().map(|s| s.id)).chain(self.follow.paths());
        out.push(Action::Preview("path.reshapeSegment".into(), drawn::on_canvas(cx, ids, params)));
        self.state = State::Segment { id, si, seg, t, start, began: true, with };
        out
    }

    /// A drag of area type's frame anchors, or of an anchor of type on a path's path.
    fn drag_type_area(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        items: FrameAnchors,
        (start, began): (Point, bool),
        deselect: Option<NodeId>,
    ) -> Vec<Action> {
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
        out.push(Action::Preview(cmd.into(), self.drag_frame_params(cx, &items, d)));
        self.state = State::TypeArea { items, start, began: true, deselect };
        out
    }

    /// A press at `p` on a segment of a selected blend's spine: a curved one reshapes, as a path's
    /// does, and a straight one moves.
    fn press_spine_segment(&mut self, cx: &ToolContext, p: Point, drag: SpineSegmentDrag) {
        self.state = match drag {
            SpineSegmentDrag::Bend { id, seg, t } => {
                self.spine_numbers = SpineNumbers::of(cx.doc, id);
                State::SpineSegment { id, seg, t, start: p, began: false }
            }
            SpineSegmentDrag::Move { id, anchor, from, with } => {
                self.pick_spine_points(cx, Some((id, anchor)), with);
                State::SpinePoint { id, anchor, from, start: p, began: false }
            }
        };
    }

    /// A drag of spine point `sel`, pressed at `start` and last at `from`, with the other picked points. It goes on from
    /// where a command from outside the drag left the point.
    fn drag_spine_point(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        sel: (NodeId, usize),
        from: Point,
        (start, began): (Point, bool),
    ) -> Vec<Action> {
        let mut out = vec![];
        let (id, anchor) = sel;
        let from = began_spine_anchor(cx, sel).map_or(from, |a| a.p);
        if !began {
            if ev.pos.distance(start) < cx.tol(3.0) {
                return out;
            }
            out.push(Action::Begin("Reshape Spine".into()));
            self.remember_spine_pin(cx, id, true);
        }
        self.state = State::SpinePoint { id, anchor, from, start, began: true };
        let q = from + move_delta(start, ev.pos, ev.mods.shift, cx.constrain_angle);
        out.push(Action::Preview("object.blend.spine.moveAnchor".into(), self.move_spine_params(cx, id, anchor, q)));
        out
    }

    /// At the release `ev` of a spine point, its drag once more when a command moved the point after the last preview,
    /// which put it where it was before.
    fn outdated_spine_drag(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let State::SpinePoint { id, anchor, from, start, began: true } = self.state else { return vec![] };
        let moved = cx.interaction_doc.is_some() && began_spine_anchor(cx, (id, anchor)).is_some_and(|a| a.p != from);
        if moved { self.drag_spine_point(cx, ev, (id, anchor), from, (start, true)) } else { vec![] }
    }

    /// The blend whose spine the press or drag under way holds by a point, a handle or a segment.
    fn pressed_spine(&self) -> Option<NodeId> {
        match self.state {
            State::SpinePoint { id, .. } | State::SpineSegment { id, .. } | State::SpineHandle { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Whether a drag of a spine has begun its interaction. A press on a handle begins it at once.
    fn drags_spine(&self) -> bool {
        matches!(self.state, State::SpinePoint { began: true, .. } | State::SpineSegment { began: true, .. } | State::SpineHandle { .. })
    }

    /// The blend whose spine points the tool holds by number, pressed or picked ([`Self::spine_numbers`]).
    fn numbered_spine(&self) -> Option<NodeId> {
        self.pressed_spine().or(self.spine.map(|(id, _)| id))
    }

    /// Let the picked points of a spine go and end the press or drag that holds one. A drag is canceled:
    /// its preview names the points by the numbers they had.
    fn let_spine_go(&mut self) -> Vec<Action> {
        let dragged = self.drags_spine();
        if self.pressed_spine().is_some() {
            self.state = State::Idle;
        }
        (self.spine, self.spine_more, self.spine_numbers, self.spine_pin) = (None, vec![], None, None);
        if dragged { vec![Action::Cancel] } else { vec![] }
    }

    /// The picked point if its blend is selected and its numbering still holds, ignoring the tool's own drag preview.
    fn spine_pick(&self, cx: &ToolContext) -> Option<(NodeId, usize)> {
        let base = cx.interaction_doc.filter(|_| self.drags_spine());
        self.spine.filter(|(id, _)| cx.selection.contains(*id) && !self.spine_renumbered_in(base.unwrap_or(cx.doc)))
    }

    /// Whether the held numbering changed, ignoring any preview while the spine is pressed or dragged.
    fn spine_renumbered(&self, cx: &ToolContext) -> bool {
        let base = cx.interaction_doc.filter(|_| self.pressed_spine().is_some());
        self.spine_renumbered_in(base.unwrap_or(cx.doc))
    }

    /// Whether the held spine is missing or its numbering changed in `doc`.
    fn spine_renumbered_in(&self, doc: &Document) -> bool {
        let (Some(id), Some(numbers)) = (self.numbered_spine(), &self.spine_numbers) else { return false };
        SpineNumbers::of(doc, id).is_none_or(|now| !numbers.hold(&now))
    }

    /// On drag or release, recheck the pressed spine when the document under the preview changes.
    fn pressed_spine_renumbered(&mut self, cx: &ToolContext, kind: PointerKind) -> bool {
        if kind == PointerKind::Down {
            self.spine_checked = None;
        }
        if !matches!(kind, PointerKind::Drag | PointerKind::Up) || self.pressed_spine().is_none() {
            return false;
        }
        let base = (cx.revision.0, cx.interaction_base.map_or(cx.revision.1, |(_, revision)| revision));
        self.spine_checked != Some(base) && {
            self.spine_checked = Some(base);
            self.spine_renumbered(cx)
        }
    }

    /// Whether a command unpicked the mesh points that the press holds the selection by, before its drag began.
    /// A drag then moves nothing.
    fn pressed_mesh_part_lost(&mut self, kind: PointerKind) -> bool {
        kind == PointerKind::Drag
            && matches!(self.state, State::MoveAnchors { began: false, .. } | State::MoveObject { began: false, .. })
            && self.mesh.lost_press_with_selection()
    }

    fn spine_pin_notification(&self) -> Option<Action> {
        self.spine_pin.as_ref().map(|_| Action::Notify("blendSpinePinned".into()))
    }

    /// Remember how pinning changes the picked spine points for this gesture or arrow key.
    /// `moves_points`: it moves the picked points, and not a handle or a segment's curve.
    fn remember_spine_pin(&mut self, cx: &ToolContext, id: NodeId, moves_points: bool) {
        if self.spine.is_some_and(|(held, _)| held == id)
            && let Some(NodeKind::Blend { children, spec }) = cx.doc.node(id).map(|n| &n.kind)
            && let Some(edit) = vectorcraft_doc::blend::pin_spine_for_edit(children, spec)
            && edit.path.subpaths.first().is_some_and(|pinned| pinned.anchors.len() != edit.displayed.anchors.len())
        {
            self.spine_pin = Some(SpinePin { id, edit, moves_points });
        }
    }

    /// The clicked spine point, filled, with its handles.
    fn spine_overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(sel) = self.spine_pick(cx) else { return vec![] };
        let Some(spine) = spine_path(cx, sel.0) else { return vec![] };
        let Some(points) = spine.subpaths.first().map(|sp| &sp.anchors) else { return vec![] };
        let (focus, more) = self
            .spine_pin
            .as_ref()
            .filter(|pin| pin.id == sel.0 && pin.edit.path.subpaths.first().is_some_and(|p| p.anchors.len() == points.len()))
            .map_or_else(|| (sel.1, self.spine_more.clone()), |pin| pin.picks(sel.1, &self.spine_more));
        let Some(a) = points.get(focus).copied() else { return vec![] };
        let color = cx.doc.layer_color(sel.0);
        let mut out = vec![];
        for h in [a.h_in, a.h_out].into_iter().filter(|h| h.distance(a.p) > 1e-6) {
            out.push(Overlay::Line { a: a.p, b: h, color, dashed: false });
            out.push(Overlay::Handle { p: h, color });
        }
        out.push(Overlay::Anchor { p: a.p, color, filled: true, size: 5.0 });
        out.extend(more.iter().filter_map(|i| points.get(*i)).map(|m| Overlay::Anchor { p: m.p, color, filled: true, size: 5.0 }));
        out
    }
}

#[cfg(test)]
mod tests;

impl DirectSelectionTool {
    /// Moves what the press `ev` took on `shown` to the art as it is `now`. A move held by a point that is no longer
    /// where it was snaps by the pointer. `picked`: what the press asked for.
    fn settle_press(&mut self, shown: &ToolContext, now: &ToolContext, ev: &PointerEvent, picked: &[Action]) {
        let still = |at: Point| anchor_stands(&Masks::new(shown), now, at);
        let mesh_point = self.mesh.pressed_with_selection(now);
        match &mut self.state {
            // Held by a mesh point, or by the pointer when the edit moved the point.
            State::MoveAnchors { start, grab, segment: false, .. } if let Some(at) = mesh_point => {
                *grab = if at.distance(*grab) <= now.tol(0.01) { at } else { *start };
            }
            State::MoveObject { start, grab: Some(grab), hold, .. } if let Some(at) = mesh_point => {
                *grab = if at.distance(*grab) <= now.tol(0.01) { at } else { *start };
                *hold = *grab;
            }
            State::MoveAnchors { start, grab, segment, .. } => {
                if !(if *segment { segment_still_held(shown, now, ev.pos) } else { still(*grab) }) {
                    *grab = *start;
                }
            }
            // A press on an object that was not selected holds art the edit left alone.
            State::MoveObject { start, grab, hold, edge, .. } => {
                let held = if *edge { edge_still_held(shown, now, ev.pos) } else { center_still_held(shown, now, ev.pos) };
                if grab.map_or(picked.is_empty() && !held, |at| !still(at)) {
                    (*grab, *hold, *edge) = (None, *start, false);
                }
            }
            State::Corner(c) => *c = c.on_resized(now, ev, true),
            State::Bracket(b) => *b = b.clone().on_resized(now),
            State::Tracking(t) => **t = (**t).clone().on_resized(now),
            State::Mesh => self.mesh.on_resized(now),
            State::Handle { id, si, ai, out, drag: Some(drag), .. } => {
                if let Some((at, handle)) = handle_ends(now, *id, (*si, *ai, *out)) {
                    (drag.at, drag.handle, drag.offset) = (at, handle, handle - ev.pos);
                    // A drag that scales both handles takes the pointer by `grab` instead of `offset`.
                    drag.grab = Some(drag.offset);
                }
            }
            State::Handle { id, si, ai, out, drag: None, .. } => {
                let end = |cx: &ToolContext| {
                    let path = drawn::drawn_part(cx.doc, *id, handle_path)?;
                    path.subpaths.get(*si)?.anchors.get(*ai).map(|a| if *out { a.h_out } else { a.h_in })
                };
                if let (Some(was), Some(is)) = (end(shown), end(now)) {
                    self.handle_offset = is - was;
                }
            }
            State::SpinePoint { id, anchor, from, .. } => {
                if let Some(a) = spine_anchor(now, (*id, *anchor)) {
                    *from = a.p;
                }
            }
            State::SpineHandle { id, anchor, out, origin } => {
                if let (Some(was), Some(is)) = (spine_anchor(shown, (*id, *anchor)), spine_anchor(now, (*id, *anchor))) {
                    *origin = is.p;
                    self.handle_offset = if *out { is.h_out - was.h_out } else { is.h_in - was.h_in };
                }
            }
            State::Handles { handle: (id, handle), from, .. } => {
                if let Some((_, end)) = handle_ends(now, *id, *handle) {
                    *from = end;
                }
            }
            _ => {}
        }
    }

    /// The ordinary press under a modified segment press, which a drag from it follows.
    fn press_under_segment(&mut self, cx: &ToolContext, press: &PointerEvent, operation: SegmentOperation) -> Vec<Action> {
        self.state = State::Idle;
        let tol = cx.pick_tol();
        if operation == SegmentOperation::Delete && !self.shared {
            self.press_group(cx, press, press.pos, tol)
        } else if let Some(hit) = hit_test(cx.doc, press.pos, cx.selection_hit_options()) {
            self.press_object(cx, press, press.pos, tol, hit)
        } else {
            vec![]
        }
    }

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
        if !target.stands(cx) {
            self.state = State::Idle;
            return vec![];
        }
        let distance = ev.pos.distance(press.pos);
        let threshold = cx.tol(3.0);
        match ev.kind {
            PointerKind::Drag if distance >= threshold => self.drag_pending_segment(cx, ev, press, target.operation),
            PointerKind::Up => {
                self.state = State::Idle;
                if distance >= threshold || SegmentOperation::from_mods(ev.mods) != Some(target.operation) {
                    return vec![];
                }
                vec![target.action(&self.segments_with(cx, target.id, (target.subpath, target.segment)))]
            }
            _ => vec![],
        }
    }

    /// A segment press that becomes a drag follows the underlying selection gesture, including
    /// its first movement. Gather snap targets for the selection that the fallback press will set.
    fn drag_pending_segment(&mut self, cx: &ToolContext, ev: &PointerEvent, press: PointerEvent, operation: SegmentOperation) -> Vec<Action> {
        let mut out = match self.segment_drag.take() {
            Some((state, picked)) => {
                self.state = state;
                picked
            }
            None => self.press_under_segment(cx, &press, operation),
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
    /// elsewhere, and with Shift (a marquee then adds to the selection). The object comes with what
    /// the press does.
    fn press_hidden(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<(Vec<Action>, NodeId)> {
        let id = Self::hidden_press_target(cx, ev, p)?;
        if self.shared {
            return Some((self.press_fill(cx, ev.mods.shift, p), id));
        }
        self.state = State::MoveObject { start: p, grab: None, hold: p, edge: false, began: false, deselect: None };
        Some((vec![], id))
    }

    /// Whether the press hits an object without a segment, or selected art hidden by a mask.
    fn fill_press_target(cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64) -> bool {
        hit_test(cx.doc, p, cx.selection_hit_options()).is_some_and(|hit| {
            let leaf = compound_part_hit(cx.doc, hit.leaf, p, tol).unwrap_or(hit.leaf);
            hit_segment(cx, &hit, leaf, p).is_none()
        }) || Self::hidden_press_target(cx, ev, p).is_some()
    }

    /// Selected art that a clipping mask hides at a press without Shift.
    fn hidden_press_target(cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<NodeId> {
        if ev.mods.shift {
            return None;
        }
        selected_hidden_at(cx.doc, p, cx.selection_hit_options(), &cx.selection.objects)
    }

    /// The mesh points picked before belong to the selection once `out`, what a Shift-press or a Shift marquee
    /// does, adds to it. They stay as they were picked when it only takes away.
    fn join_if_adding(&mut self, cx: &ToolContext, out: &[Action]) {
        if !self.mesh.selection().is_empty() && selects_more(cx, out) {
            self.mesh.join_selection();
        }
    }
    /// Restore mesh picks when a press keeps the selection, even if Alt is down.
    /// Shift keeps the picks throughout. A press on a mesh with picks leaves them cleared.
    fn settle_mesh_points(&mut self, cx: &ToolContext, ev: &PointerEvent, points: Option<LetGo>, pressed: Option<&[NodeId]>, out: &[Action]) {
        // A press on a type frame or path reshapes that type and moves no selection.
        let reshapes_type = matches!(self.state, State::TypeArea { .. });
        if !reshapes_type && !matches!(self.state, State::MoveAnchors { .. } | State::MoveObject { .. } | State::Segment { .. }) {
            return;
        }
        let Some(points) = points else { return self.join_if_adding(cx, out) };
        if !reshapes_type && out.is_empty() && !pressed.is_some_and(|ids| points.picks_any(ids)) {
            self.mesh.take_back(cx, points);
            self.alt_move_press = ev.mods.alt && !self.mesh.selection().is_empty();
        }
    }
    /// Pick a member or its enclosing group. Shift adds an area frame's type path among selected
    /// type paths, or the whole type object among other selected objects.
    fn press_group(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64) -> Vec<Action> {
        self.click_group = None;
        if let Some(out) = self.guide.press(cx, ev) {
            self.state = State::Idle;
            return out;
        }
        let Some(mut h) = hit_test(cx.doc, p, cx.selection_hit_options()).map(|h| crate::connector_edit::hit_for_label(cx, h)) else {
            if let Some((out, _)) = self.press_hidden(cx, ev, p) {
                return out;
            }
            self.state = State::Marquee { start: p, cur: p, toggle: ev.mods.shift, enclosed: false, whole: false };
            return vec![];
        };
        // A compound path's paths are picked one at a time, below the compound path (#2441).
        if let Some(part) = compound_part_hit(cx.doc, h.leaf, p, tol) {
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
            } else if (cx.selection.is_empty() || cx.selection.is_type_paths()) && hit_frame_edge(cx, p, tol).is_some_and(|(id, _)| id == h.leaf) {
                out.push(select_type_path(h.leaf, "add"));
            } else {
                out.push(Action::Exec("select.toggle".into(), json!({"id": h.leaf.0})));
            }
        } else if !inside && hit_frame_edge(cx, p, tol).is_some_and(|(id, _)| id == h.leaf) {
            // A click on the frame of area type picks its type path, as with Direct Selection.
            out.push(select_type_path(h.leaf, "set"));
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
        if let Some(a) = corners::double_click_unless(cx, p, true, |w| yields_to_point(cx, p, w)) {
            return vec![a];
        }
        if let Some(a) = release_guide_at(cx, p, ev.mods) {
            return vec![a];
        }
        if crate::rulerguide::guide_at(cx, p).is_some() {
            return vec![];
        }
        // Each press of a double-click has added or deleted anchors already.
        if self.point_edit(ev.mods).is_some() {
            return vec![];
        }
        if let Some((id, si, seg, t)) = add_anchor_at(cx, ev, p).filter(|_| !self.takes_point(cx, p)) {
            if self.shared {
                // An anchor in one shape alone would leave the edge no longer shared.
                return vec![shared::add_anchor(cx, (id, si, seg, t))];
            }
            let params = json!({"id": id.0, "subpath": si, "segment": seg, "t": t, "selectAnchor": true});
            return vec![Action::Exec("path.insertAnchor".into(), params)];
        }
        // A double-click edits what is drawn: not a clipping path's outline.
        let hit = hit_test(cx.doc, p, cx.double_click_hit_options());
        // A connector's label that is not selected: the double-click selects it, as with the Selection tool.
        if let Some(connector) = hit.as_ref().and_then(|h| crate::connector_edit::label_owner(cx, h.leaf)) {
            return vec![Action::Exec("connector.label".into(), json!({ "id": connector.0 }))];
        }
        if hit.as_ref().and_then(|h| cx.doc.node(h.leaf)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))) {
            return vec![Action::SwitchTool("type".into())];
        }
        // A smart connector takes its label, as with the Selection tool.
        if let Some(id) = hit.as_ref().map(|h| h.leaf).filter(|id| cx.doc.node(*id).is_some_and(is_connector)) {
            return crate::connector_edit::label_at(cx, id, p);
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
            self.frame.clear();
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
        let already = anchor_picked(cx, id, (si, ai))
            // With Shared Points, a point of a shape selected whole is picked in every shape, not held to
            // move that shape away from the others.
            && !(self.shared && !ev.mods.shift && shared::parts_anchor(cx, id, (si, ai)));
        // Paths all selected whole move as objects, held by this anchor, so Alt can turn
        // the copy on and off during the drag as with the Selection tool.
        self.state = if already && cx.selection.anchors.is_empty() {
            State::MoveObject { start: p, grab: Some(grab), hold: grab, edge: false, began: false, deselect: None }
        } else {
            State::MoveAnchors { start: p, grab, began: false, segment: false }
        };
        if ev.mods.shift {
            let toggle = Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "toggle"}));
            return if self.shared { shared::toggle_anchors(cx, id, (si, ai), toggle) } else { vec![toggle] };
        }
        // Pressed among other selected anchors: a click selects this one alone (the
        // drag, which moves them all, keeps them).
        self.click = already.then_some((id, si, ai));
        if !already {
            return self.select_anchor(cx, id, (si, ai));
        }
        vec![]
    }
    /// Select anchor `(si, ai)` of path `id` alone; with Shared Points, the anchors that share its place too.
    fn select_anchor(&self, cx: &ToolContext, id: NodeId, (si, ai): AnchorRef) -> Vec<Action> {
        let select = Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[si, ai]], "mode": "set"}));
        let others = if self.shared { shared::pick_anchors(cx, id, (si, ai)) } else { None };
        std::iter::once(select).chain(others).collect()
    }
    /// What a click without modifiers on the picked anchor `ai` of subpath `si` of path `id` does: among several picked
    /// anchors, it makes the anchor the key anchor, or cancels the key when it is that already. Shared Points selects
    /// anchors picked at one place again, as they show as one point.
    fn click_on_picked_anchor(&self, cx: &ToolContext, (id, si, ai): (NodeId, usize, usize)) -> Vec<Action> {
        // The key anchor is on a path selected itself (`select.key`); a click on an anchor of a path inside a selected
        // group, or of one with picked segments, selects that anchor alone.
        let one_point = || self.shared && shared::one_point_selected(cx, id, (si, ai));
        let may_be_key = cx.selection.contains(id) && !cx.selection.segments.contains_key(&id) && has_multiple_selected_anchors(cx);
        if !may_be_key || one_point() {
            return self.select_anchor(cx, id, (si, ai));
        }
        let is_key = cx.selection.key_anchor == Some((id, (si, ai)));
        vec![Action::Exec("select.key".into(), if is_key { json!({}) } else { json!({"id": id.0, "anchor": [si, ai]}) })]
    }
    /// Select segment `seg` of subpath `si` of path `id` alone, with the segments `with` that lie on it.
    fn select_segment(id: NodeId, (si, seg): (usize, usize), with: &[SharedSegment]) -> Vec<Action> {
        let select = Action::Exec("select.segments".into(), json!({"id": id.0, "segments": [[si, seg]]}));
        std::iter::once(select).chain(shared::pick_segments(with)).collect()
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
    /// A press on the grid of a selected gradient mesh that its own effects draw elsewhere
    /// ([`moved_grid_at`]) edits the grid ([`DirectSelectionTool::press_mesh_part`]). A press anywhere
    /// else goes to the object drawn at `p`. `None` where nothing is drawn, else what the press does, with the object
    /// it is on and those around it.
    fn press_moved_grid_or_drawn(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64) -> Option<(Vec<Action>, Vec<NodeId>)> {
        let opt = cx.selection_hit_options();
        let hit = hit_test(cx.doc, p, opt);
        let leaf = hit.as_ref().map(|h| h.leaf);
        if let Some(id) = moved_grid_at(cx.doc, cx.selection, p, opt, leaf, is_gradient_mesh)
            && let Some(out) = self.press_mesh_part(cx, ev, p, tol, id)
        {
            return Some((out, vec![id]));
        }
        // A press on a connector's label is a press on its connector, until a double-click selects it.
        let hit = crate::connector_edit::hit_for_label(cx, hit?);
        let pressed = hit.ancestry.iter().copied().chain([hit.leaf]).collect();
        Some((self.press_segment_or_object(cx, ev, tol, hit), pressed))
    }
    /// A press on a point or handle of a selected mesh, when there is one under `p`.
    fn press_mesh(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<Vec<Action>> {
        let g = self.mesh.hit(cx, &cx.selection.objects, p)?;
        // A point picked with the rest of the selection drags it all, as a selected anchor does.
        if !ev.mods.shift
            && let Some(grab) = self.mesh.press_with_selection(cx, g)
        {
            // As on a path's anchor: Alt copies whole objects, and can go down during the drag when
            // no anchors are selected.
            self.state = if ev.mods.alt || cx.selection.anchors.is_empty() {
                State::MoveObject { start: p, grab: Some(grab), hold: grab, edge: false, began: false, deselect: None }
            } else {
                State::MoveAnchors { start: p, grab, began: false, segment: false }
            };
            return Some(vec![]);
        }
        self.state = State::Mesh;
        Some(self.mesh.press(cx, &cx.selection.objects, g, p, ev.mods.shift))
    }
    /// A press on gradient mesh `id` picks the point, the mesh line's two ends or the four points
    /// around the patch under it (Shift toggles them), and selects the mesh; a drag moves the picked
    /// points. When all of them were picked before, the other picked points stay picked too, a drag
    /// also moves the selection picked with them, and a click picks the pressed ones alone. `None`
    /// with Alt, off the mesh's grid and on any other object.
    fn press_mesh_part(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64, id: NodeId) -> Option<Vec<Action>> {
        if ev.mods.alt {
            return None;
        }
        let NodeKind::Mesh(m) = &cx.doc.node(id)?.kind else { return None };
        let points = crate::meshedit::part_points(m, to_stored(cx, id) * p, cx.point_tol(), tol)?;
        let mut out = match (ev.mods.shift, cx.selection.contains(id)) {
            (true, false) => vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))],
            (false, false) => vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))],
            _ => vec![],
        };
        self.frame.clear();
        if let Some(before) = self.mesh_picks.take().filter(|before| cx.selection.contains(id) && before.picks_all(id, &points)) {
            self.mesh.pick_again(before);
            // Points picked with the rest of the selection drag it all, as a press on one of them does.
            if self.mesh.press_part_with_selection(cx, id, &points) {
                self.state = if cx.selection.anchors.is_empty() {
                    State::MoveObject { start: p, grab: None, hold: p, edge: false, began: false, deselect: None }
                } else {
                    State::MoveAnchors { start: p, grab: p, began: false, segment: true }
                };
                return Some(out);
            }
        }
        out.extend(self.mesh.press_points(cx, &cx.selection.objects, id, &points, p, ev.mods.shift));
        self.state = State::Mesh;
        Some(out)
    }
    fn press_object(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point, tol: f64, mut h: vectorcraft_doc::hit::Hit) -> Vec<Action> {
        if let Some(part) = compound_part_hit(cx.doc, h.leaf, p, tol) {
            h.ancestry.push(part);
            h.leaf = part;
        }
        let edge = hit_segment(cx, &h, h.leaf, p);
        // On an instance of a dynamic symbol a click picks the object of its art under the pointer;
        // a drag from it moves nothing (`object.transform` refuses while it is selected).
        if !self.shared
            && !ev.mods.alt
            && !ev.mods.shift
            && let Some(n) = cx.doc.node(h.leaf)
            && let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(sym) = cx.doc.symbols.iter().find(|s| s.name == *symbol && s.dynamic)
            && let Some(path) = symbol_part_at(cx.doc, n, to_stored(cx, h.leaf) * p, cx.selection_hit_options())
        {
            self.frame.clear();
            // The engine refuses any other object with a status message, and the selection stays,
            // so a drag from the press does not move it.
            if symbol_overrides::part(&sym.art, &path).is_some_and(symbol_overrides::selectable_part) {
                self.state = Self::move_object(cx, &h, p, None);
            }
            if cx.selection.symbol_part.as_ref().is_some_and(|sp| sp.instance == h.leaf && sp.path == path) {
                return vec![];
            }
            return vec![Action::Exec("symbol.instance.selectPart".into(), json!({"id": h.leaf.0, "path": path}))];
        }
        if let Some(out) = self.press_mesh_part(cx, ev, p, tol, h.leaf) {
            return out;
        }
        if self.shared && edge.is_none() {
            return self.press_fill(cx, ev.mods.shift, p);
        }
        // A segment pick keeps its endpoints available for movement without selecting
        // the anchors themselves. Dragging reshapes a curve, else moves it. Alt picks
        // the whole path (and Alt-drag copies it), as with Group Selection.
        let whole = in_selection(cx, h.leaf) && cx.selection.partial(h.leaf).is_none() && !part_picked(cx, h.leaf);
        if let Some(s) = edge.filter(|_| !ev.mods.alt && !cx.doc.node(h.leaf).is_some_and(is_connector)) {
            let with = self.segments_with(cx, h.leaf, (s.si, s.seg));
            if whole && !ev.mods.shift && !shared::parts_segment(cx, &with) {
                self.click_segment = Some((h.leaf, s.si, s.seg));
            } else {
                let selected = cx.selection.segments.get(&h.leaf).is_some_and(|sel| sel.contains(&(s.si, s.seg)));
                // A curve that lies on a straight segment is as good as straight: both move, as a
                // straight segment bends unlike a curve.
                let curved = s.curved && !with.iter().any(|s| s.straight);
                let out = if ev.mods.shift {
                    let toggle = Action::Exec("select.segments".into(), json!({"id": h.leaf.0, "segments": [[s.si, s.seg]], "mode": "toggle"}));
                    std::iter::once(toggle).chain(shared::toggle_segments(cx, h.leaf, &with, selected)).collect()
                } else if let Some(held) = shared::hold_segment(cx, h.leaf, (s.si, s.seg), &with) {
                    // Picked in one path alone, as by Direct Selection, the segment is picked in the others too.
                    held
                } else if !curved && ends_picked(cx, h.leaf, s.ends) {
                    // A drag moves everything selected; a click selects the segment on release.
                    self.click_segment = Some((h.leaf, s.si, s.seg));
                    vec![]
                } else {
                    Self::select_segment(h.leaf, (s.si, s.seg), &with)
                };
                self.state = if curved && !ev.mods.shift {
                    State::Segment { id: h.leaf, si: s.si, seg: s.seg, t: s.t, start: p, began: false, with }
                } else {
                    // Held by the segment itself, so the segment is what lands on a
                    // ruler guide or lines up, not the pressed spot beside it (#3701).
                    let grab = s.past_hidden.unwrap_or_else(|| hold_point(cx, &h, p));
                    State::MoveAnchors { start: p, grab, began: false, segment: true }
                };
                return out;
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
    /// A press of Shared Points at `p` where there is no edge, anchor or other control to pick: on a fill, type, an
    /// image or art that a clipping mask hides. It picks nothing. A drag moves the selection, held by its anchor nearest
    /// to `p`, or by `p` with whole objects only; selected frame anchors of area type move alone when nothing else is
    /// selected. The release of a click lets the selection go ([`Self::release_move`]), unless it `keeps` it.
    fn press_fill(&mut self, cx: &ToolContext, keeps: bool, p: Point) -> Vec<Action> {
        self.fill_press = Some(keeps);
        self.state = State::Idle;
        if cx.selection.is_empty() {
            if !cx.selection.guides.is_empty() {
                self.state = State::FillWithGuide { start: p };
            }
            return vec![];
        }
        let items = self.frame_anchors(cx);
        if !items.is_empty() && cx.selection.objects.iter().all(|id| items.iter().any(|(owner, _)| owner == id)) {
            self.state = State::TypeArea { items, start: p, began: false, deselect: None };
            return vec![];
        }
        let anchors = cx.selection.anchors.iter().filter_map(|(id, set)| Some((drawn::path(cx.doc, *id)?, set)));
        let points = anchors.flat_map(|(path, set)| {
            let at = |&(si, ai): &AnchorRef| Some(path.subpaths.get(si)?.anchors.get(ai)?.p);
            set.iter().filter_map(at).collect::<Vec<_>>()
        });
        let hold = points.min_by(|a, b| a.distance(p).total_cmp(&b.distance(p))).unwrap_or(p);
        self.state = State::MoveObject { start: p, grab: None, hold, edge: false, began: false, deselect: None };
        vec![]
    }

    /// After a press on a fill ([`Self::press_fill`]), the spine points picked before it stay picked: `held`, and `more`
    /// of the same spine. When only their blend is selected, and no ruler guide, a drag moves them instead of the blend.
    fn hold_spine_points(&mut self, cx: &ToolContext, p: Point, held: Option<(NodeId, usize)>, more: Vec<usize>) {
        let Some(sel) = held.filter(|_| self.fill_press.is_some()) else { return };
        self.pick_spine_points(cx, held, more);
        if cx.selection.objects == [sel.0]
            && cx.selection.guides.is_empty()
            && matches!(self.state, State::MoveObject { .. })
            && let Some(a) = spine_anchor(cx, sel)
        {
            self.state = State::SpinePoint { id: sel.0, anchor: sel.1, from: a.p, start: p, began: false };
        }
    }

    /// Update one ordinary-path handle preview, retaining its Space translation phase.
    fn drag_handle(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, (si, ai, out)): (NodeId, HandleRef),
        mut drag: HandleDrag,
        with: Vec<(NodeId, HandleRef)>,
    ) -> Vec<Action> {
        if self.waits_for_drag(cx, p) {
            return vec![];
        }
        // Alt and Cmd/Ctrl take effect on every event, while Space is held too.
        drag.independent = ev.mods.alt;
        drag.pairing = self.pairing(cx, ev);
        let delta = p - drag.last;
        let grab = *drag.grab.get_or_insert(if ev.mods.space { drag.handle - drag.last } else { Vec2::ZERO });
        if ev.mods.space {
            drag.at += delta;
            drag.handle += delta;
            if delta != Vec2::ZERO {
                drag.translated = true;
                // Handle targets include this path's anchors, which just moved.
                self.handle_snap.reset_at(None);
            }
            self.snapped = false;
            self.guides.clear();
        } else {
            if drag.space {
                // Resume at the accepted handle even when it was snapped away from the pointer.
                drag.offset = drag.handle - drag.last;
                self.handle_snap.reset_at(drag.translated.then_some(drag.at));
                self.snapped = false;
                self.guides.clear();
            }
            // Releasing Space without moving must not reshape the translated handles.
            if !drag.space || delta != Vec2::ZERO {
                drag.handle = self.snap_handle(cx, (id, si, ai), p + drag.offset, ev.mods.shift, drag.pairing);
            }
        }
        // Scaling takes the pointer, moved by `grab`, whatever snap the ordinary drag carries in `offset`
        // or `handle`. Space moves the anchor as far as the pointer, so the factor stays the same.
        let to = if drag.pairing == Some(Pairing::Scale) { p + grab } else { drag.handle };
        drag.last = p;
        drag.space = ev.mods.space;
        let mut params = json!({
            "id": id.0, "subpath": si, "anchor": ai, "which": if out { "out" } else { "in" },
            "x": to.x, "y": to.y, "independent": drag.independent,
        });
        if let Some(pairing) = drag.pairing {
            params[pairing.param()] = json!(true);
        }
        if drag.translated {
            params["at"] = json!([drag.at.x, drag.at.y]);
        }
        if !with.is_empty() {
            params["with"] = handles_json(&with).into();
        }
        let params = shared::with_followers(params, &self.follow);
        let ids = std::iter::once(id).chain(with.iter().map(|(id, _)| *id)).chain(self.follow.paths());
        let preview = Action::Preview("path.setHandle".into(), drawn::on_canvas(cx, ids, params));
        self.state = State::Handle { id, si, ai, out, drag: Some(drag), with };
        vec![preview]
    }
    /// A press on the spine point `(id, anchor, from)` with the points `picked` of that spine: Shift-click adds the
    /// point or takes it away; a plain click on one of them keeps them all, to drag together.
    fn press_spine_point(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, anchor, from): (NodeId, usize, Point),
        mut picked: Vec<usize>,
    ) -> Vec<Action> {
        if ev.mods.shift
            && let Some(k) = picked.iter().position(|a| *a == anchor)
        {
            picked.remove(k);
            let focus = picked.pop().map(|a| (id, a));
            self.pick_spine_points(cx, focus, picked);
            return vec![];
        }
        if !ev.mods.shift && !picked.contains(&anchor) {
            picked.clear();
        }
        picked.retain(|a| *a != anchor);
        self.pick_spine_points(cx, Some((id, anchor)), picked);
        self.state = State::SpinePoint { id, anchor, from, start: p, began: false };
        if cx.selection.contains(id) { vec![] } else { vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))] }
    }

    /// A press on the end of the direction handle `(id, si, ai, out)`. Without Shift or a pairing
    /// Cmd/Ctrl ([`Self::pairs`]) on one of two or more picked handles (`picks`, as they were
    /// before the press), a drag moves them all; any other press drags that handle alone, as before
    /// handles could be picked, so a Cmd/Ctrl drag mirrors or scales its opposite handle. The picked
    /// handles stay picked after such a Cmd/Ctrl or Cmd/Ctrl+Shift drag of one of them. With Shared
    /// Points, the same handle of the anchors that share its place goes with it, and they count as one.
    fn press_handle(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (id, si, ai, out): (NodeId, usize, usize, bool),
        picks: PickedHandles,
    ) -> Vec<Action> {
        let drag = handle_ends(cx, id, (si, ai, out)).map(|(at, handle)| HandleDrag {
            at,
            last: p,
            handle,
            offset: Vec2::ZERO,
            grab: None,
            space: false,
            independent: false,
            pairing: None,
            translated: false,
        });
        self.handle_snap = HandleSnap::default();
        self.follow = Followers::default();
        // Only an ordinary path's handles are picked.
        let Some(from) = drag.as_ref().map(|d| d.handle) else {
            self.state = State::Handle { id, si, ai, out, drag, with: vec![] };
            return vec![Action::Begin("Reshape".into())];
        };
        let handle = (id, (si, ai, out));
        let Twins { handles: with, follow } = self.handles_with(cx, &[handle], &picks);
        self.follow = follow;
        let handles: Vec<_> = std::iter::once(handle).chain(with.iter().copied()).collect();
        self.handle_snap = HandleSnap::along(with.iter().map(|&(id, (si, ai, _))| (id, si, ai)).collect());
        let on = picks.get(&id).is_some_and(|set| set.contains(&handle.1));
        let one_of_several = on && picks.iter().any(|(id, set)| set.iter().any(|h| !handles.contains(&(*id, *h))));
        let among_several = one_of_several && !ev.mods.shift;
        // A pairing drag keeps the picks with Shift held too.
        let keeps_picks = one_of_several && self.pairs(ev);
        let begin = if among_several && !keeps_picks {
            let mut items = listed_handles(&picks);
            let twins = self.handles_with(cx, &items, &picks);
            items.extend(twins.handles);
            self.follow = twins.follow;
            self.state = State::Handles { handle, from, start: p, items, began: false };
            self.handles = picks.clone();
            // The drag begins its undo step once it moves: a click picks the handle alone.
            vec![]
        } else {
            self.state = State::Handle { id, si, ai, out, drag, with };
            vec![Action::Begin("Reshape".into())]
        };
        self.handle_press = Some(HandlePress { handles, at: p, shift: ev.mods.shift, moved: false, picked: picks, keeps_picks });
        begin
    }
    /// The release of a press on one of several picked handles: a drag commits, and the picked
    /// handles stay picked; a click picks the pressed handle alone.
    fn release_handles(&mut self, handle: (NodeId, HandleRef), began: bool) -> Vec<Action> {
        self.state = State::Idle;
        self.guides.clear();
        let press = self.handle_press.take();
        if began {
            return vec![Action::Commit, Action::Notify(HANDLES_PICKED.into())];
        }
        self.handles = PickedHandles::new();
        for (id, h) in press.map_or_else(|| vec![handle], |press| press.handles) {
            self.handles.entry(id).or_default().insert(h);
        }
        vec![Action::Notify(HANDLES_PICKED.into())]
    }
    /// After the release of a press on a handle: a click picks the handle alone, and a Shift-click
    /// adds it to the picked handles or takes it away. A pairing drag ([`Self::pairs`]) of one of
    /// several picked handles leaves them all picked.
    fn pick_clicked_handle(&mut self) -> Option<Action> {
        let press = self.handle_press.take()?;
        if press.moved {
            if !press.keeps_picks {
                return None;
            }
            self.handles = press.picked;
            return Some(Action::Notify(HANDLES_PICKED.into()));
        }
        let mut picked = if press.shift { press.picked } else { BTreeMap::new() };
        // The pressed handle, the first, decides whether they are all taken away.
        let take = press.handles.first().is_some_and(|(id, h)| picked.get(id).is_some_and(|set| set.contains(h)));
        for (id, h) in press.handles {
            let set = picked.entry(id).or_default();
            if take {
                set.remove(&h);
            } else {
                set.insert(h);
            }
        }
        picked.retain(|_, set| !set.is_empty());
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
        out.push(Action::Preview("path.moveHandles".into(), move_handles_params(cx, &items, &self.follow, d, ev.mods.alt, self.shared)));
        self.state = State::Handles { handle, from, start, items, began: true };
        out
    }

    /// [`partial_grid`] for a drag of the selection of `moving`, without the meshes that move only by their picked
    /// points.
    fn partial_grid_of(&self, moving: &ToolContext) -> MoveSnap {
        if self.moving_points.is_empty() {
            return partial_grid(moving);
        }
        let mut selection = moving.selection.clone();
        selection.objects.retain(|id| !self.mesh.picks(*id));
        // The measurements kept for `moving` are those of its own selection.
        let cx = ToolContext { selection: &selection, preview_memo: None, ..*moving };
        if selection.anchors.is_empty() {
            return MoveSnap::grid_only(selection_bounds(&cx), selection_bounds(&ToolContext { preview_bounds: false, ..cx }));
        }
        partial_grid(&cx)
    }

    fn drag_move_anchors(
        &mut self,
        cx: &ToolContext,
        ev: &PointerEvent,
        p: Point,
        (start, grab, began, segment): (Point, Point, bool, bool),
    ) -> Vec<Action> {
        if !began && p.distance(start) < cx.tol(3.0) {
            return vec![];
        }
        let mut out = vec![];
        if !began {
            // With Shared Points, the anchors that share a place with a moving one move with it.
            let along = self.take_along(cx);
            let moving = ToolContext { selection: &along.selection, ..*cx };
            out.push(Action::Begin("Move".into()));
            self.state = State::MoveAnchors { start, grab, began: true, segment };
            self.anchor_snap = Some(PointSnap::moving(&moving, || Targets::for_anchor_drag(moving.snap_art(), &along.changing)));
            self.line_end = line_end_leave(&moving, grab);
            // A segment held by a point along it lands its anchors on the grid (the box round
            // them, an edge on a gridline on each axis), not that point (#3835).
            let grid = segment && (cx.snap_to_grid || cx.snaps_to_pixel(PixelOp::Moving));
            self.moving_points = self.mesh.moving_with_selection(cx);
            self.partial_grid = grid.then(|| self.partial_grid_of(&moving));
            self.joined = along.joined;
            self.moving_paths = cx.selection.anchors.keys().chain(cx.selection.segments.keys()).copied().collect();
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
            && let Some(snap) = &self.anchor_snap
        {
            let shift = ev.mods.shift.then(|| Leave::segment(cx, grab, true));
            if let Some((q, guides)) = snap.preferred_target(cx, grab + (p - start), shift.as_ref().or(self.line_end.as_ref())) {
                (d, self.guides) = (q - grab, guides);
            } else {
                (d, self.guides) = grid.snap_grid_only(cx, snap, grab, d, ev.mods.shift);
            }
        } else if !free && let Some(snap) = &self.anchor_snap {
            let shift = ev.mods.shift.then(|| Leave::segment(cx, grab, true));
            let (q, guides) = snap.snap_from(cx, grab + (p - start), shift.as_ref().or(self.line_end.as_ref()));
            (d, self.guides) = (q - grab, guides);
        }
        self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
        self.moved = Some(d);
        out.push(move_selected_anchors(cx, d, &self.joined, &self.moving_points));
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
        if !began && p.distance(start) < cx.tol(3.0) {
            return vec![];
        }
        let mut out = vec![];
        let copy = self.fill_press.is_none() && cx.drag_copies(ev.mods.alt, began && self.move_copies);
        if !began {
            // With Shared Points, the anchors that share a place with a moving one move with it; a copy
            // (Alt, which can go down or up at any time) leaves them out.
            let along = self.take_along(cx);
            let moving = ToolContext { selection: &along.selection, ..*cx };
            // With direct-selected anchors or segments in the selection, or mesh points picked with
            // it, the drag moves them and the objects selected whole (`path.moveAnchors`), as an
            // anchor drag does, while it makes no copy; the other anchors of a partly selected path
            // and the other points of a mesh stay in place. The history names the move or the copy at
            // the end.
            self.moving_points = self.mesh.moving_with_selection(cx);
            self.partial_snap = (!cx.selection.anchors.is_empty() || !self.moving_points.is_empty())
                .then(|| PointSnap::moving(&moving, || Targets::for_anchor_drag(moving.snap_art(), &along.changing)));
            let grid = self.partial_snap.is_some() && grab.is_none() && (cx.snap_to_grid || cx.snaps_to_pixel(PixelOp::Moving));
            self.partial_grid = grid.then(|| self.partial_grid_of(&moving));
            self.joined = along.joined;
            self.moving_paths = cx.selection.anchors.keys().chain(cx.selection.segments.keys()).copied().collect();
            let moves_objects = self.partial_snap.is_none() && self.joined.is_empty();
            out.push(Action::Begin(if copy && moves_objects { "Copy".into() } else { "Move".into() }));
            self.state = State::MoveObject { start, grab, hold, edge, began: true, deselect: None };
            if grab.is_some() {
                // Alt can go down or up at any time: gather both while nothing has moved.
                self.anchor_snap = Some(PointSnap::moving(&moving, || Targets::for_anchor_drag(moving.snap_art(), &along.changing)));
                self.copy_snap = Some(PointSnap::moving(cx, || Targets::for_anchor_drag(cx.snap_art(), &Selection::default())));
                // As a move with the Selection tool does ([`MoveSnap::new`]).
                let back = cx.smart_guides && !cx.grid_overrides_snap_targets() && cx.snap_to_last_location;
                self.last_location = back.then(|| (Targets::last_location(cx), selection_bounds(cx)));
            } else {
                // The neighbors that change with the move are no targets.
                self.move_snap = Some(MoveSnap::with_neighbors(cx, edge, self.joined.paths().into_iter().collect()));
            }
        }
        let mut d = move_delta(start, p, ev.mods.shift, cx.constrain_angle);
        let unsnapped = d;
        self.guides.clear();
        // A Cmd/Ctrl pressed during the drag suspends snapping until it is let go: the grid, Smart
        // Guides, Snap to Point and Snap to Last Location alike.
        let free = self.cmd.suspends_snapping(ev.mods);
        self.move_copies = copy;
        if !copy && let Some(snap) = &self.partial_snap {
            let held = grab.unwrap_or(hold);
            if !free {
                let shift = ev.mods.shift.then(|| Leave::segment(cx, held, true));
                let raw = held + (p - start);
                if let Some(grid) = &mut self.partial_grid {
                    (d, self.guides) = if let Some((q, guides)) = snap.preferred_target(cx, raw, shift.as_ref()) {
                        (q - held, guides)
                    } else {
                        grid.snap_grid_only(cx, snap, held, d, ev.mods.shift)
                    };
                } else {
                    let (q, guides) = snap.snap_from(cx, raw, shift.as_ref());
                    (d, self.guides) = (q - held, guides);
                }
            }
            self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
            self.moved = Some(d);
            out.push(move_selected_anchors(cx, d, &self.joined, &self.moving_points));
            return out;
        }
        let snap = if copy { &self.copy_snap } else { &self.anchor_snap };
        let back = self
            .last_location
            .as_ref()
            .filter(|_| cx.smart_guides && !cx.grid_overrides_snap_targets() && cx.snap_to_last_location && !copy && !free)
            .and_then(|(t, from)| t.snap_back(*from, d, cx.snap_tol()));
        if let (Some(_), Some(ov)) = (grab, back) {
            (d, self.guides) = (Vec2::ZERO, ov);
        } else if !free && let (Some(grab), Some(snap)) = (grab, snap) {
            let shift = ev.mods.shift.then(|| Leave::segment(cx, grab, true));
            let (q, guides) = snap.snap_from(cx, grab + (p - start), shift.as_ref());
            (d, self.guides) = (q - grab, guides);
        } else if !free && let Some(snap) = &mut self.move_snap {
            (d, self.guides) = if ev.mods.shift { snap.snap_along(cx, hold, d, copy) } else { snap.snap(cx, hold, d, copy) };
        }
        self.snapped = snapped(d, unsnapped, ev.mods.shift, &self.guides);
        self.moved = Some(d);
        if !copy && !self.joined.is_empty() {
            out.push(move_selected_anchors(cx, d, &self.joined, &self.moving_points));
            return out;
        }
        let mut params = json!({"matrix": matrix_json(craft_geom::Affine::translate(d)), "copy": copy});
        // An Alt-drag copy follows Draw Behind.
        if copy {
            params["drawBehind"] = json!(true);
        }
        out.push(Action::Preview("object.transform".into(), drawn::transform_on_canvas(cx, params)));
        out
    }
    /// Commit a drag or finish a click, preserving type path selection when Shift removes a path.
    fn release_move(&mut self, cx: &ToolContext, began: bool) -> Vec<Action> {
        let deselect = match self.state {
            State::MoveObject { deselect, .. } | State::TypeArea { deselect, .. } => deselect,
            _ => None,
        };
        if std::mem::take(&mut self.frame_edge_click) && !began {
            self.frame.clear();
        }
        // The frame anchors a drag moved stay selected.
        let frame = matches!(self.state, State::TypeArea { .. }) && !self.frame.is_empty();
        self.state = State::Idle;
        self.guides.clear();
        (self.anchor_snap, self.copy_snap, self.move_snap) = (None, None, None);
        self.last_location = None;
        if let (false, Some(keeps)) = (began, self.fill_press.take()) {
            if keeps {
                return vec![];
            }
            self.frame.clear();
            (self.spine, self.spine_more) = (None, vec![]);
            return vec![Action::Exec("select.none".into(), json!({}))];
        }
        let group = self.click_group.take();
        // A click on one of several selected frame anchors selects it alone.
        if let (false, Some((id, anchor))) = (began, self.frame_click.take()) {
            self.frame = BTreeMap::from([(id, BTreeSet::from([anchor]))]);
            let mut out = vec![];
            if cx.selection.objects != [id] || !cx.selection.guides.is_empty() {
                out.push(select_type_path(id, "set"));
            }
            out.push(Action::Notify(FRAME_PICKED.into()));
            return out;
        }
        let click_segment = self.click_segment.take().filter(|_| cx.revision == self.click_revision);
        match (began, deselect, self.click.take(), click_segment) {
            (true, ..) if frame => vec![Action::Commit, Action::Notify(FRAME_PICKED.into())],
            (true, ..) => vec![Action::Commit],
            (false, Some(id), _, _) if cx.selection.is_type_paths() => vec![select_type_path(id, "toggle")],
            (false, Some(id), _, _) => vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))],
            (false, None, Some(anchor), _) => {
                let shown = self.shown_click.take().filter(|(revision, _)| *revision == cx.revision);
                shown.map_or_else(|| self.click_on_picked_anchor(cx, anchor), |(_, click)| click)
            }
            (false, None, None, Some((id, si, seg))) => Self::select_segment(id, (si, seg), &self.segments_with(cx, id, (si, seg))),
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
            let mut touched = vectorcraft_doc::hit::marquee_in_view(cx.doc, r, cx.isolation, true, cx.outline, !cx.guides_pickable);
            let editable = cx.doc.editable();
            touched.retain(|id| editable(*id));
            let touched = crate::connector_edit::owners_for_labels(cx, touched);
            let picked = if enclosed { crate::select::inside(cx, r, touched) } else { touched };
            let ids: Vec<Value> = picked.into_iter().map(|id| json!(id.0)).collect();
            let art = Action::Exec(if toggle { "select.toggle" } else { "select.set" }.into(), json!({ "ids": ids }));
            return std::iter::once(art).chain(crate::rulerguide::marquee_select(cx, r, enclosed)).collect();
        }
        // Anchors inside the rect, on editable paths inside isolation mode.
        let mut sel: Vec<(NodeId, Vec<AnchorRef>)> = vec![];
        // Guide paths only while guides can be picked: not while they are locked or hidden (#8538).
        // A smart connector has no anchors to pick: the marquee selects it whole, below.
        let pickable = |n: &Node| matches!(n.kind, NodeKind::Path { guide, .. } if cx.guides_pickable || !guide) && !is_connector(n);
        walk_drawn(cx.doc, cx.isolation, pickable, |n, drawn, _| {
            if let Some(path) = drawn.path_data() {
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
            walk_drawn(cx.doc, cx.isolation, is_area_type, |n, drawn, _| {
                if let Some(frame) = editable_path(drawn) {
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
            let meshes = |n: &Node| EditPoints::may_be_on(n) && editable(n.id);
            walk_drawn(cx.doc, cx.isolation, meshes, |n, _, m| {
                if let Some(points) = EditPoints::drawn_by(n, m) {
                    inside.extend(points.filter(|q| r.contains(q)).into_iter().map(|i| (n.id, i)));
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
                    let held = self.spine_pick(cx).filter(|(h, _)| toggle && *h == id);
                    let before: BTreeSet<usize> = held.map(|(_, a)| self.spine_more.iter().copied().chain([a]).collect()).unwrap_or_default();
                    let picked: BTreeSet<usize> = if toggle { before.symmetric_difference(&inside).copied().collect() } else { inside };
                    let focus = held.map(|(_, a)| a).filter(|a| picked.contains(a)).or_else(|| picked.last().copied());
                    let more = picked.into_iter().filter(|a| Some(*a) != focus).collect();
                    self.pick_spine_points(cx, focus.map(|a| (id, a)), more);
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
        // Objects without anchors to pick (type, images, symbols, smart connectors…) are selected
        // whole when the marquee touches them, as with the Selection tool (#927).
        let mut taken: HashSet<NodeId> = sel.iter().map(|(s, _)| *s).chain(framed.iter().map(|(f, _)| *f)).chain(spined).collect();
        // Neither is a blend that has one of these meshes as a key: selected whole, it would drop the key's picks.
        taken.extend(meshed.iter().flat_map(|id| cx.doc.ancestry(*id).unwrap_or_else(|| vec![*id])));
        let touched = vectorcraft_doc::hit::marquee_in_view(cx.doc, r, cx.isolation, true, cx.outline, !cx.guides_pickable);
        // A connector's label is reached through its connector.
        for id in crate::connector_edit::owners_for_labels(cx, touched) {
            let whole = cx.doc.node(id).is_some_and(|n| !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || is_connector(n));
            if whole && taken.insert(id) {
                sel.push((id, vec![]));
            }
        }
        sel.retain(|(id, _)| editable(*id));
        joined.retain(|id| editable(*id));
        // Direct Selection: a segment the marquee crosses with neither of its anchors inside it is
        // selected, as a click on it selects it (#4654).
        let mut crossed: Vec<(NodeId, Vec<AnchorRef>)> = vec![];
        if !self.group {
            let paths = |n: &Node| pickable(n) && editable(n.id);
            walk_drawn(cx.doc, cx.isolation, paths, |n, drawn, _| {
                if let Some(path) = drawn.path_data() {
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
        if toggle {
            self.join_if_adding(cx, &out);
        }
        if only_pages {
            out.push(Action::Status(crate::xform::LINKED_PAGE.into()));
        }
        if !self.frame.is_empty() {
            out.push(Action::Notify(FRAME_PICKED.into()));
        }
        out
    }
}
