//! The Selection tool (V): click/shift-click, marquee (Shift-drag toggles the objects it reaches:
//! the selected ones are deselected, the others selected), move (Alt copies, Shift constrains; Smart
//! Guides, or with them off View › Snap to Point, snap it),
//! bounding-box scale (Shift proportional, Alt from center; Snap to Grid, Snap to Pixel, Smart
//! Guides and Snap to Point snap what the handle moves; a Cmd/Ctrl pressed during a move or a scale
//! suspends its snapping until it is let go, while one held since the press does not) and rotate
//! (outside corners, Alt down at the release rotates a copy and leaves the original, as
//! an Alt-drag move does),
//! shear (outside a straight edge, Alt around the center),
//! drag a live rectangle's or polygon's corner widget to round its corners (Alt-click cycles their kind,
//! double-click shows the Transform panel), drag a live ellipse's pie widgets to set its pie angles
//! (double-click makes it whole again: [`crate::pie`]), double-click a group or an object to enter isolation
//! mode (Double Click To Isolate), Cmd/Ctrl-click to select the object behind (Command Click to Select Objects Behind),
//! click or drag a ruler guide ([`crate::rulerguide`]), Cmd/Ctrl+Shift-double-click a ruler guide or
//! a guide path to release it ([`release_guide_at`]), drag the brackets of type on a path
//! ([`crate::pathtype`]), double-click the type widget to convert point type to area type and back
//! ([`crate::typewidget`]), click a Shaper Group's mode widget to switch between Face Selection and
//! Construction mode ([`crate::shaperwidget`]), drag the 9-slice guides of the symbol being edited
//! in symbol editing mode ([`crate::nineslice`]).
//! Shift constrains rotation to the steps set by `rotationShiftStep`.
//! The bounding box stands at the selection's own angle after a rotation, so its handles scale
//! along the objects' axes. A handle drag resizes area type's frame (the type area) instead of
//! scaling its type: the text reflows at its size.
//! Marquee Selection defaults to touched objects, with fully enclosed and screen drag-direction
//! alternatives. E reverses the rule for the current drag. The overlay reports the effective rule.
//! Escape during a drag (a move or an Alt-drag copy, a scale, a rotation, a shear, a marquee, a widget or
//! bracket drag) cancels it: the art returns to its state at the press.
//! Selected area type and type on a path show an in port and an out port. A click on the out port
//! loads the pointer with the text ([`Cursor::LoadedText`]): the next click threads it into the
//! closed path, area type or type on a path under the pointer, where the pointer shows the link
//! cursor ([`Cursor::LoadedTextLink`]), or into a new frame of the same
//! kind, shape and size at the click on empty canvas, and a drag draws a rectangle for the new
//! frame (`text.thread.add`), which comes after the clicked one in its thread. A click on the in
//! port does the same with the new frame put before it: the story then starts there and flows on
//! into the clicked one. Escape drops the loaded text. A double-click on a port where the frame is
//! threaded splits the thread at that port (`text.thread.break`), as the archived help section on
//! threading describes
//! (<https://web.archive.org/web/20220127090642/https://helpx.adobe.com/illustrator/using/creating-text.html>).
//! With Smart Guides and Invoke Distance Guides on, Alt/Option held over another object shows how
//! far the selection is from it, and over an empty part of an artboard how far it is from the
//! artboard's edges ([`crate::guides::distance_guides`]).
//! While Global Edit is on, a Shift-click on a highlighted object of it, or on an object inside
//! one, leaves that object out of the edit (`select.globalEditExclude`).

use std::cell::RefCell;
use std::collections::HashMap;

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{
    Hit, HitKind, HitOptions, compound_part_hit, drawn_document, drawn_object, drawn_transform, hit_test, hit_test_in_unfilled_interiors,
    hit_test_noting_unfilled_interiors, hit_test_with_unfilled_interior_origin, leaves_at, marquee_in_view, outermost, painted_stroke_hit,
    placed_within, selected_hidden_at,
};
use vectorcraft_doc::objects_on_path::is_objects_on_path;
use vectorcraft_doc::{Node, NodeId, NodeKind, OrientedBox, Scaling, Selection};
use vectorcraft_effects::preview::{BrushBoxes, Measure, bounds_of_with, box_bounds_with, placed_image_areas, shown_bounds_in_with};

use crate::bbox::{Handle, in_rotate_zone, move_delta, rotate_for_drag_ticked, scale_for_drag, slide_along};
use crate::blendwidget::{self, BlendWidgetDrag};
use crate::corners::{self, CornerDrag, over_widget};
use crate::drawn::{shown_selection, transform_on_canvas};
use crate::fit_text::DistanceDrag;
use crate::guides::level::LevelSnap;
use crate::guides::ticks::{TickSnap, rotation_ticks};
use crate::guides::{
    ArtWithoutGuides, Landing, MovedArt, PIXEL_ALIGNED, PointSnap, RotationEdges, Search, ShownTargets, Targets, distance_guides, hold_on_path,
    is_whole,
};
use crate::mockupwidget::{self, MockupDrag};
use crate::objects_on_path::{MemberDrag, MoveAllDrag, RotateAllDrag, SpaceDrag, WidgetDrag, WidgetKind, member_hover, widget_at};
use crate::pathtype::{self, BracketDrag, over_bracket};
use crate::pie::{self, PieDrag};
use crate::rulerguide::GuideEdit;

use crate::sidewidget::{self, SideDrag};
use crate::text::{LoadedText, double_click_port};
use crate::typewidget;
use crate::xform::{shear_angle, shear_cursor, shear_for_side};
use crate::{Action, Cursor, Mods, Overlay, PixelOp, PointerEvent, PointerKind, PressCmd, Tool, ToolContext, ToolKey, json_ids};

mod each;

use each::{EachDrag, shown_transform_box};
pub(crate) use each::{as_one, by_key, mark_each, transform_page_box, transform_selection_bounds};
pub use each::{transform_key, transform_selection_box};

/// Whether a selected container can give way to its members when a member is deselected.
pub fn opens_for_deselection(n: &Node) -> bool {
    match n.kind {
        NodeKind::Group { .. } => {
            let extras = n.extras();
            !is_objects_on_path(n)
                && !crate::builder::is_live_paint(n)
                && !n.is_compound_shape()
                && extras.graph.is_none()
                && extras.dimension.is_none()
                && extras.flare.is_none()
                && extras.trace.is_none()
                && extras.generated.is_none()
        }
        NodeKind::Compound { .. } => true,
        _ => false,
    }
}

/// The release of the widget drag `d`: released away from the last press or drag (`away`), it is
/// dragged there first (`drag`); then it ends (`finish`).
fn released<D>(mut d: D, away: bool, drag: impl FnOnce(&mut D) -> Vec<Action>, finish: impl FnOnce(D) -> Vec<Action>) -> Vec<Action> {
    let mut out = if away { drag(&mut d) } else { vec![] };
    out.extend(finish(d));
    out
}

/// Direction is read on screen, even in a turned view. Within three pixels of the press's
/// horizontal position, retain the previous rule so hand jitter does not flip it.
fn marquee_direction(cx: &ToolContext, start: Point, cur: Point, previous: bool) -> bool {
    let dx = cx.screen.and_then(|f| Some(f.to_screen(cur)?.0 - f.to_screen(start)?.0)).unwrap_or((cur.x - start.x) * cx.zoom);
    if dx > 3.0 {
        true
    } else if dx < -3.0 {
        false
    } else {
        previous
    }
}

/// The same effective rule drives artwork, ruler guides and the visible feedback.
fn marquee_enclosed(cx: &ToolContext, inverted: bool, directional_inside: bool) -> bool {
    let inside = match cx.marquee_mode {
        crate::MarqueeMode::Touching => false,
        crate::MarqueeMode::Enclosed => true,
        crate::MarqueeMode::Directional => directional_inside,
    };
    inside != inverted
}

/// What a press took the selection by, which decides what that point snaps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grip {
    /// A center or the pressed point: it lands on anchors and centers, or the bounds line up.
    Point,
    /// One of its anchors: it also lands on paths and where they cross ([`MoveSnap::by_anchor`]).
    Anchor,
    /// A point of a path's stroke, outline or edge ([`hold_point`]): it also lands on paths and
    /// where they cross, and along a straight path the bounds still line up ([`MoveSnap::by_edge`]).
    Edge,
}

#[derive(Clone, Debug, Default)]
enum State {
    #[default]
    Idle,
    /// Pressed on an object; becomes Moving after the drag threshold.
    Moving {
        start: Point,
        /// Where the pointer went down: the drag threshold counts from there, not from `start`,
        /// which may be an anchor or centre the press grabbed a few pixels away (#3716).
        press: Point,
        /// The point that snaps, moving with the pointer: `start`, or where a press on a path's
        /// stroke or beside its edge took hold of the path ([`hold_point`]).
        hold: Point,
        /// What the press took the selection by: an anchor (`start`), a point of a path's edge
        /// (`hold`), or neither.
        grip: Grip,
        began: bool,
        /// Shift-pressed on this selected object: released without a drag, it leaves the
        /// selection.
        deselect: Option<NodeId>,
        /// Pressed (no modifier) on this object of a selection of several, or of one with ruler
        /// guides: released without a drag, it becomes the key object that Align aligns to if
        /// `can_be_key` allows it (the key again: no key).
        key: Option<NodeId>,
        /// Shift-pressed on this highlighted object of the Global Edit, and the object the press
        /// hit: released without a drag, the first leaves the Global Edit
        /// (`select.globalEditExclude`); a drag selects the second and moves it with the
        /// selection.
        exclude: Option<(NodeId, NodeId)>,
    },
    Scaling {
        handle: Handle,
        bx: OrientedBox,
        /// How far the handle lies from where the press found it ([`Tool::press_shown`]): the drag keeps that offset.
        offset: Vec2,
        /// Area type is selected: its frame resizes (`typeAreas`), its type keeps its size.
        areas: bool,
    },
    Rotating {
        center: Point,
        start: Point,
        /// How far the corner pressed by lies from where the press found it ([`Tool::press_shown`]); `start` counts it.
        offset: Vec2,
    },
    Shearing {
        handle: Handle,
        bx: OrientedBox,
        start: Point,
        press: PointerEvent,
        /// Document revision at the edge press, before the shear interaction begins.
        revision: (u64, u64),
    },
    Marquee {
        start: Point,
        cur: Point,
        /// Shift: the objects inside leave the selection if selected, else join it.
        toggle: bool,
        /// E pressed an odd number of times during the drag: reverse the chosen rule.
        enclosed: bool,
        /// Last horizontal direction outside the 3 screen-pixel dead zone at the press.
        directional_inside: bool,
        /// The pointer has gone past the drag threshold since the press: the box and its label show.
        dragged: bool,
    },
    /// Dragging a Live Corners widget.
    Corner(CornerDrag),
    /// Dragging a live ellipse's pie widget.
    Pie(PieDrag),
    /// Dragging a live polygon's side widget.
    Sides(SideDrag),
    /// Dragging a selected blend's Appearance or Easing widget.
    BlendWidget(BlendWidgetDrag),
    /// Dragging a handle of a selected Mockup.
    Mockup(Box<MockupDrag>),
    /// Dragging an Objects on Path group's Rotate All widget.
    RotateAll(RotateAllDrag),
    /// Dragging an Objects on Path group's Space widget.
    Space(SpaceDrag),
    /// Dragging an Objects on Path group's Move All widget.
    MoveAll(MoveAllDrag),
    /// Pressing or dragging the Select/Move widget of an object of an Objects on Path group.
    Member(MemberDrag),
    /// Dragging a bracket of type on a path.
    Bracket(BracketDrag),
    /// Loaded with the text of area type or type on a path by a click on one of its ports.
    Loaded(LoadedText),
}

/// Temporary pattern transformation mode for a Selection gesture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PatternMode {
    #[default]
    Preference,
    Together,
    Only,
}

impl PatternMode {
    fn of(ev: &PointerEvent) -> Self {
        if ev.backquote {
            Self::Only
        } else if ev.mods.ctrl && ev.mods.shift {
            Self::Together
        } else {
            Self::Preference
        }
    }

    fn apply(self, params: &mut Value) {
        if let Some(map) = params.as_object_mut() {
            map.remove("objects");
            map.remove("patterns");
            if self != Self::Preference {
                map.insert("patterns".into(), json!(true));
            }
            if self == Self::Only {
                map.insert("objects".into(), json!(false));
            }
        }
    }

    fn matches(self, params: &Value) -> bool {
        params.get("patterns").is_some() == (self != Self::Preference) && params.get("objects").is_some() == (self == Self::Only)
    }
}

#[derive(Default)]
pub struct SelectionTool {
    state: State,
    measure: Option<(Point, String)>,
    guides: Vec<Overlay>,
    rotation_edges: Option<RotationEdges>,
    /// The levels a bounding-box rotation snaps to (Level Guides While Rotating).
    rotation_level: Option<LevelSnap>,
    /// With Transform Each, the levels of the whole selection, which an Alt drag copies and turns as one.
    copy_level: Option<LevelSnap>,
    /// With Transform Each, the key object and the whole selection at the press on the bounding box.
    each: Option<EachDrag>,
    /// What a bounding-box handle being dragged snaps to.
    targets: Option<PointSnap>,
    moving: Option<MoveSnap>,
    /// The params of the move's last preview: in Shaper's Construction mode the move ends with
    /// them and `releaseOutside` ([`construction`]).
    last_move: Option<Value>,
    /// How far the move's last preview carried the selection ([`Tool::readout`]).
    moved: Option<Vec2>,
    /// The move drags text that follows a path, which changes its distance from the path.
    distance_drag: Option<DistanceDrag>,
    /// The move's last preview showed a copy ([`ToolContext::drag_copies`]).
    move_copies: bool,
    /// Pattern mode used for the most recent bounding-box preview.
    last_pattern_mode: PatternMode,
    /// Whether the most recent rotation preview showed a copy ([`ToolContext::drag_copies`]), or
    /// Alt was held for the most recent shear preview.
    last_box_alt: bool,
    /// Pointer position used for the most recent bounding-box preview. For shear, this stays
    /// `None` until the pointer crosses the drag threshold, so small movements remain clicks.
    last_box_pos: Option<Point>,
    /// What a press beside the box's edge does released as a click, found when the press was made on art shown before
    /// an edit it entered ([`Tool::press_shown`]).
    edge_click: Option<(State, Vec<Action>)>,
    /// How far the widget of an Objects on Path group being dragged lies from where the press found it
    /// ([`Tool::press_shown`]).
    path_widget_offset: Vec2,
    /// The move snapped to a point or a guide at its last step: the arrow turns hollow.
    snapped: bool,
    guide: GuideEdit,
    /// Smart Guides: an object center or nearby anchor and its label.
    hover: Option<(Point, &'static str)>,
    /// Distance Guides: what Alt held over it measures the selection to ([`distance_target`]).
    distance: Option<DistanceTo>,
    /// The last hover had Alt held: what it measures depends on what lies under the pointer
    /// ([`Tool::wants_rehover`]).
    alt_hover: bool,
    /// The text the pointer was loaded with when the button went down: a dropped press loads it
    /// again.
    loaded_at_press: Option<LoadedText>,
    /// Where the pointer last hovered: the type on a path bracket under it draws thicker.
    bracket_hover: Option<Point>,
    /// Where the pointer was at the last press or drag: a widget drag released anywhere else is
    /// dragged there before it ends.
    held_at: Option<Point>,
    /// Where the last press that selected the object behind (Cmd/Ctrl-click) was released: a
    /// double-click there that follows it is that press clicked again, not a double-click that
    /// isolates or edits. It holds the document's revision at the release too (None until then),
    /// and an edit or a selection change after it ends it.
    pressed_behind: Option<(Point, Option<(u64, u64)>)>,
    /// Whether the Cmd/Ctrl held during a drag was down since the press, or lent this tool for
    /// one gesture (`lentByCmd`): only one pressed after the press suspends snapping.
    cmd: PressCmd,
}

/// What Distance Guides measure the selection to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DistanceTo {
    Object(NodeId),
    /// The artboard at this index.
    Artboard(usize),
}

/// Distance Guides: with Smart Guides and Smart Guides → Invoke Distance Guides on, something
/// selected and Alt held (`m`), the object under `p` unless it or selected art inside it is under
/// `p` ([`selected_under`]), or over no object the artboard `p` is on.
fn distance_target(cx: &ToolContext, p: Point, m: Mods) -> Option<DistanceTo> {
    if !(cx.smart_guides && cx.distance_guides && m.alt) || cx.selection.objects.is_empty() {
        return None;
    }
    match hit_under(cx, p).map(|h| (h.top_object(cx.isolation), h)) {
        Some((id, h)) => selected_under(cx, &h, id).is_none().then_some(DistanceTo::Object(id)),
        None => cx.doc.artboard_at(p).map(DistanceTo::Artboard),
    }
}

/// The Distance Guides from the selection to `to` ([`distance_guides`]); none once either is gone.
fn distance_overlays(cx: &ToolContext, to: DistanceTo) -> Vec<Overlay> {
    let Some(from) = selection_bounds(cx) else { return vec![] };
    match to {
        DistanceTo::Object(id) if !cx.selection.contains(id) => object_bounds(cx, id).map(|r| distance_guides(cx, from, r, false)),
        DistanceTo::Object(_) => None,
        DistanceTo::Artboard(i) => cx.doc.artboards.get(i).map(|a| distance_guides(cx, from, a.rect, true)),
    }
    .unwrap_or_default()
}

/// Snapping for the selection moved as a whole, its targets gathered when the move begins: View →
/// Snap to Grid lands its edges on the grid (#740), taking over from the rest; otherwise Smart
/// Guides line its bounds up with the other art, and with them off, View → Snap to Point lands the
/// point it was grabbed by (an anchor pressed near, else the pressed point) on an anchor or a ruler
/// guide. Snap to Pixel puts its top-left on whole pixels while its While Moving option is on, and
/// Smart Guides then show what its bounds line up with there. A copy (Alt, which can go down or up
/// at any time during the drag) leaves the original behind, so it snaps to the original too.
pub(crate) struct MoveSnap {
    bounds: Option<Rect>,
    /// The selection's geometric bounds, which Smart Guides line up with the other art's geometric
    /// bounds and space evenly between them, whether Use Preview Bounds is on or off (#6436).
    edges: Option<Rect>,
    /// The geometric bounds whose guides show once Snap to Pixel has put the move on whole pixels
    /// ([`pixel_guides`]): as `edges`, but with Measure Type by Glyph Bounds on, point type by its ink,
    /// which is what goes to whole pixels ([`ToolContext::edges_measure`]). They pull nothing.
    pixel_edges: Option<Rect>,
    targets: Option<ShownTargets>,
    points: Option<ShownTargets>,
    /// The targets and points for a copy, gathered with the others before the previews move the
    /// original.
    copy_targets: Option<ShownTargets>,
    copy_points: Option<ShownTargets>,
    /// With Smart Guides on, the ruler guides View › Snap to Point still pulls the grabbed point
    /// onto (#1534), and lines the bounds up with (#5746), within the Snapping Tolerance as drawing
    /// does; `points` holds them with Smart Guides off.
    rulers: Option<Targets>,
    /// What the selection was grabbed by ([`Self::new`], [`Self::by_anchor`], [`Self::by_edge`]).
    grip: Grip,
    /// The moved art, which lands on the other art's paths ([`Self::land_art`]): None when Smart Guides
    /// › Snap Moved Objects by Nearest Point and Snap Moved Objects Tangent to Paths did not apply as
    /// the move began.
    moved: Option<MovedArt>,
    /// Paths that change with the move without being selected, which are no targets for it ([`Self::with_neighbors`]).
    neighbors: Vec<NodeId>,
    /// The state all of this was gathered from ([`gathered_from`]); None for [`Self::grid_only`].
    gathered_from: Option<(u64, bool)>,
}

/// What the art a move snaps by and to is gathered from: the revision its previews start from
/// ([`ToolContext::interaction_base`]; before the first of them, the document's), and whether Outline
/// view shows what clipping masks hide.
fn gathered_from(cx: &ToolContext) -> (u64, bool) {
    (cx.interaction_base.map_or(cx.revision.1, |(_, revision)| revision), cx.outline)
}

/// What the point a selection was grabbed by sits on once the move is in line ([`MoveSnap::line_up`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// No anchor, center or path.
    Free,
    /// Somewhere along a path.
    Path,
    /// An anchor, a corner, a center, a crossing or the middle of a segment.
    Exact,
}

/// The guides of a selection in line, without their labels and the lines that `met` draws too, and
/// `met`, those where its art meets other art.
fn with_touch(mut lined_up: Vec<Overlay>, met: Vec<Overlay>) -> Vec<Overlay> {
    lined_up.retain(|o| !matches!(o, Overlay::Label { .. }) && !met.iter().any(|m| runs_along(o, m)));
    lined_up.extend(met);
    lined_up
}

/// Does the line `o` lie on the upright or level line `along`, between its ends?
fn runs_along(o: &Overlay, along: &Overlay) -> bool {
    let (Overlay::Line { a, b, .. }, Overlay::Line { a: c, b: d, .. }) = (o, along) else { return false };
    let on = Rect::from_points(*c, *d).inflate(PIXEL_ALIGNED, PIXEL_ALIGNED);
    (c.x == d.x || c.y == d.y) && on.contains(*a) && on.contains(*b)
}

/// Do Smart Guides snap moved art tangent to other paths? Snap to Tangent and Snap Moved Objects
/// Tangent to Paths are both on.
fn moves_touch(cx: &ToolContext) -> bool {
    cx.snap_tangent && cx.snap_moved_tangent
}

impl MoveSnap {
    /// Snapping for a selection grabbed inside its art or by a center. With Smart Guides › Snap Moved
    /// Objects by Nearest Point (on by default), its nearest anchor or edge also lands on the other
    /// art's paths ([`Self::land_art`]), wherever it was grabbed. However it was grabbed, with Snap
    /// Moved Objects Tangent to Paths (on by default) its outline also lands tangent to them.
    pub(crate) fn new(cx: &ToolContext) -> Self {
        Self::gather(cx, Grip::Point, vec![])
    }

    /// [`Self::by_edge`] with `edge`, else [`Self::new`], for a move that takes points of the paths `neighbors` along:
    /// the move does not snap to those paths, and a copy, which leaves them in place, does.
    pub(crate) fn with_neighbors(cx: &ToolContext, edge: bool, neighbors: Vec<NodeId>) -> Self {
        Self::gather(cx, if edge { Grip::Edge } else { Grip::Point }, neighbors)
    }

    /// [`Self::new`] for a selection grabbed by one of its anchors: with Smart Guides, that anchor
    /// also lands on the other art's paths and where they cross (#7411), as Direct Selection lands
    /// an anchor it drags.
    pub(crate) fn by_anchor(cx: &ToolContext) -> Self {
        Self::gather(cx, Grip::Anchor, vec![])
    }

    /// [`Self::by_anchor`] for a selection held by a point of a path's stroke, outline or edge
    /// (#8568): that point also lands on the other art's paths and where they cross, and on a
    /// straight path the bounds still line up, sliding along it ([`Targets::snap_held_onto_path`]).
    pub(crate) fn by_edge(cx: &ToolContext) -> Self {
        Self::gather(cx, Grip::Edge, vec![])
    }

    /// [`Self::new`] for the slices `ids` dragged by the Slice Selection tool, which snap by the box
    /// around their rectangles, an object slice's being its object's geometric bounds, where the
    /// object is stored: `object.slice.move` moves it there. Neither those slices nor the objects of
    /// the object slices among them, with the crop marks that move along, are targets. The tool makes
    /// no copies, so none are gathered.
    pub(crate) fn of_slices(cx: &ToolContext, ids: &[NodeId]) -> Self {
        // What moves, for Spacing Guides. A user slice's id names no object.
        let moved: Vec<NodeId> = ids.iter().map(|id| cx.doc.slice_group(*id).unwrap_or(*id)).collect();
        let moving = Selection { objects: moved.clone(), ..Default::default() };
        let cx = &ToolContext { selection: &moving, ..*cx };
        let guides = cx.smart_guides && !cx.grid_overrides_snap_targets();
        let objects: Vec<NodeId> = ids.iter().copied().filter(|id| cx.doc.slice(*id).is_none()).collect();
        let art = bounds_of_with(cx.doc, &objects, Measure::default());
        let bounds = ids.iter().filter_map(|id| Some(cx.doc.slice(*id)?.rect)).chain(art).reduce(|a, b| a.union(b));
        Self {
            edges: bounds.filter(|_| guides),
            targets: guides.then(|| ShownTargets::new(Targets::for_move(cx, &moved).with_slices(cx, ids))),
            points: if cx.grid_overrides_snap_targets() { None } else { Targets::snap_to_point(cx, &moved).map(ShownTargets::new) },
            rulers: (guides && cx.snap_to_point).then(|| Targets::rulers(cx)),
            ..Self::grid_only(bounds, bounds.filter(|_| guides))
        }
    }

    fn gather(cx: &ToolContext, grip: Grip, neighbors: Vec<NodeId>) -> Self {
        let guides = cx.smart_guides && !cx.grid_overrides_snap_targets();
        let lands = guides && ((grip == Grip::Point && cx.snap_moved_nearest) || moves_touch(cx));
        let for_move = if grip == Grip::Point && !lands { Targets::for_move } else { Targets::for_move_by_anchor };
        let points =
            |exclude: &[NodeId]| if cx.grid_overrides_snap_targets() { None } else { Targets::snap_to_point(cx, exclude).map(ShownTargets::new) };
        let measured = |by: Measure| guides.then(|| bounds_of_with(&shown_selection(cx.doc, cx.selection), &measurement_ids(cx), by)).flatten();
        let edges = measured(Measure::default());
        // A neighbor locked or hidden during the move stays in place.
        let editable = cx.doc.editable();
        let moving: Vec<NodeId> = cx.selection.objects.iter().chain(neighbors.iter().filter(|id| editable(**id))).copied().collect();
        Self {
            bounds: selection_bounds(cx),
            edges,
            pixel_edges: if cx.glyph_bounds && cx.snaps_to_pixel(PixelOp::Moving) { measured(cx.edges_measure()) } else { edges },
            targets: guides.then(|| ShownTargets::new(for_move(cx, &moving).with_slices(cx, &[]))),
            points: points(&moving),
            copy_targets: guides.then(|| ShownTargets::new(for_move(cx, &[]).with_slices(cx, &[]))),
            copy_points: points(&[]),
            rulers: (guides && cx.snap_to_point).then(|| Targets::rulers(cx)),
            grip,
            moved: lands.then(|| MovedArt::of(cx, moves_touch(cx))),
            neighbors,
            gathered_from: Some(gathered_from(cx)),
        }
    }

    /// Gather again when a command run during the move changed the document or the selection its previews
    /// start from, such as one that deletes, hides or locks an object, and when Outline view was turned
    /// on or off.
    fn refresh(&mut self, cx: &ToolContext) {
        if self.gathered_from.is_none_or(|from| from == gathered_from(cx)) {
            return;
        }
        if let (Some(doc), Some((selection, _))) = (cx.interaction_doc, cx.interaction_base) {
            // The measurements kept for `cx` are those of the preview on show.
            let neighbors = std::mem::take(&mut self.neighbors);
            *self = Self::gather(&ToolContext { doc, selection, preview_memo: None, ..*cx }, self.grip, neighbors);
        }
    }

    /// Snap to Grid and Snap to Pixel alone, for a move whose box is `bounds` and whose geometric
    /// box is `edges`: the grid lands an edge of the box on a gridline, and pixels put its top-left
    /// on whole pixels.
    pub(crate) fn grid_only(bounds: Option<Rect>, edges: Option<Rect>) -> Self {
        Self {
            bounds,
            edges: None,
            pixel_edges: edges,
            targets: None,
            points: None,
            copy_targets: None,
            copy_points: None,
            rulers: None,
            grip: Grip::Point,
            moved: None,
            neighbors: vec![],
            gathered_from: None,
        }
    }

    /// A [`Self::grid_only`] move by `d` held at `start`, snapped (with `shift` along its line), and
    /// its guides: on whole pixels, those of the targets and ruler guides `points` gathered
    /// ([`pixel_guides`]).
    pub(crate) fn snap_grid_only(&mut self, cx: &ToolContext, points: &PointSnap, start: Point, d: Vec2, shift: bool) -> (Vec2, Vec<Overlay>) {
        let (d, guides) = if shift { self.snap_along(cx, start, d, false) } else { self.snap(cx, start, d, false) };
        match self.bounds.filter(|_| cx.snaps_to_pixel(PixelOp::Moving)) {
            Some(b) => {
                let targets = points.pixel_targets(cx);
                (d, pixel_guides(targets.zip(self.pixel_edges.map(|e| e + d)), targets, b + d, start + d))
            }
            None => (d, guides),
        }
    }

    /// The moved art and how it lands on other art: by its nearest anchor or edge when it was grabbed
    /// inside and Snap Moved Objects by Nearest Point is on, and tangent when Snap Moved Objects Tangent
    /// to Paths is on ([`moves_touch`]) and the point it was grabbed by is not `held` exactly. None when
    /// neither applies, and with Snap to Pixel, which puts moves on whole pixels instead.
    fn landing_art(&self, cx: &ToolContext, held: Held) -> Option<(&MovedArt, Landing)> {
        let landing = Landing { nearest: self.grip == Grip::Point && cx.snap_moved_nearest, tangent: moves_touch(cx) && held != Held::Exact };
        let applies = (landing.nearest || landing.tangent) && !cx.snaps_to_pixel(PixelOp::Moving);
        self.moved.as_ref().filter(|_| applies).map(|art| (art.shown(cx), landing))
    }

    /// The move by `d` of the selection grabbed at `start`, put in line by the point it is held by, its
    /// bounds and the ruler guides of `rulers`: the move, its guides, the axes (x, y) that are in
    /// line, and what the point it is held by sits on.
    fn line_up(
        &self,
        cx: &ToolContext,
        targets: Option<&Targets>,
        rulers: Option<&Targets>,
        start: Point,
        mut d: Vec2,
    ) -> (Vec2, Vec<Overlay>, [bool; 2], Held) {
        let mut guides = vec![];
        let mut taken = [false; 2];
        let mut held_on = Held::Free;
        if let (Some(t), Some(b)) = (targets, self.edges) {
            // The point the selection was grabbed by, near another object's anchor, box corner or
            // centre, lands on it, rather than the bounds lining up a little beside it (#955).
            if let Some((q, ov)) = t.snap_held_point(start + d, b + d, cx.snap_tol()) {
                d = q - start;
                guides = ov;
                taken = [true; 2];
                held_on = Held::Exact;
            } else {
                // Grabbed by an anchor ([`Self::by_anchor`]), it lands on a path near it, the middle
                // of a segment, or where the path crosses another or a ruler guide, instead of lining the bounds up. Held
                // by its edge ([`Self::by_edge`]), along a straight path the bounds still line up.
                // Grabbed inside its art ([`Self::new`]), the pressed point lands on no path.
                let held = start + d;
                let landed = match self.grip {
                    Grip::Point => None,
                    Grip::Edge => t.snap_held_onto_path(held, b + d, cx.snap_tol(), rulers),
                    Grip::Anchor => t.snap_onto_path(held, b + d, cx.snap_tol(), rulers),
                };
                if let Some((q, ov)) = landed {
                    // A ruler guide does not pull it off the path.
                    let on = if t.is_crossing_or_midpoint(q, cx.snap_tol(), rulers) { Held::Exact } else { Held::Path };
                    return (q - start, ov, [true; 2], on);
                }
                let (adj, ov, axes) = t.snap_rects_axes(&[b + d], cx.snap_tol());
                d += adj;
                guides = ov;
                taken = axes;
            }
        }
        // A ruler guide within reach of the grabbed point wins over lining the bounds up; on an
        // axis without one that Smart Guides left free, the bounds line up with the ruler guides
        // (#5746), alongside the Smart Guides.
        if let Some(t) = rulers {
            let (adj, ov, held, axes) = t.snap_moved_to_rulers(start + d, self.bounds.map(|b| b + d), cx.snap_tol(), taken);
            taken = [taken[0] || axes[0], taken[1] || axes[1]];
            if adj != Vec2::ZERO {
                d += adj;
                if held {
                    guides = ov;
                } else {
                    guides.extend(ov);
                }
            }
            if held && t.is_crossing(start + d, cx.snap_tol()) {
                held_on = Held::Exact;
            }
        }
        (d, guides, taken, held_on)
    }

    /// Where the move by `d` of the selection grabbed at `start` lands its art on other art, and the
    /// guides, given where [`Self::line_up`] puts it (the move, its guides, the axes in line and what
    /// the held point sits on). The nearer of the two wins, and lining up does when they are as near,
    /// but a point of an edge held somewhere along a path gives way to the art landing tangent: which
    /// point of the edge was pressed means less than an anchor does. When lining up puts both axes in
    /// line where the art is tangent to other art, it goes there however near another touch is: two
    /// circles side by side end up level with each other, also held by the edge between them. With Snap Moved Objects by Nearest Point, an
    /// anchor of the art nearer another anchor still lands on it. When lining up puts one axis in line,
    /// the art also slides along the other until it meets other art. None when the move stays where it
    /// lined up.
    fn land_art(
        &self,
        cx: &ToolContext,
        targets: Option<&Targets>,
        rulers: Option<&Targets>,
        start: Point,
        d: Vec2,
        (to, guides, axes, held): (Vec2, &[Overlay], [bool; 2], Held),
    ) -> Option<(Vec2, Vec<Overlay>)> {
        let ((art, landing), t, b) = (self.landing_art(cx, held)?, targets?, self.edges?);
        let mut search = Search::new(cx.snap_tol(), landing);
        let by_edge = (held, self.grip) == (Held::Path, Grip::Edge);
        let lined_up = axes.contains(&true) && !by_edge;
        let reach = search.reach(lined_up.then(|| (to - d).hypot()));
        if landing.tangent
            && held == Held::Free
            && axes == [true; 2]
            && let Some(met) = t.moved_art_touching(art, to, &mut search)
        {
            return Some(match t.snap_moved_anchor(art, d, b + d, reach, &mut search) {
                Some((way, ov)) => (d + way, ov),
                None => (to, with_touch(guides.to_vec(), met)),
            });
        }
        if landing.tangent && by_edge {
            // The bounds were not measured, as the point of the edge landed on a path.
            let (adj, ov, axes) = t.snap_rects_axes(&[b + d], cx.snap_tol());
            if axes == [true; 2]
                && let Some(met) = t.moved_art_touching(art, d + adj, &mut search)
            {
                return Some((d + adj, with_touch(ov, met)));
            }
        }
        if let Some((way, ov)) = t.snap_moved_art(art, d, b + d, reach, rulers, &mut search) {
            return Some((d + way, ov));
        }
        let free = match axes {
            [true, false] => Vec2::new(0.0, 1.0),
            [false, true] => Vec2::new(1.0, 0.0),
            _ => return None,
        };
        let (way, met) = t.snap_moved_art_along(art, to, Some(b + to), free, cx.snap_tol(), &mut search)?;
        let landed = to + way;
        // The guides reach to where the selection ends up, unless it would line up elsewhere from there.
        let (again, ov, ..) = self.line_up(cx, targets, rulers, start, landed);
        let ov = if (again - landed).hypot() <= 1e-9 { ov } else { guides.to_vec() };
        Some((landed, with_touch(ov, met)))
    }

    /// The move (`copy`: the copy) by `d` of the selection grabbed at `start`, snapped, and its
    /// guides. With Smart Guides › Snap Moved Objects by Nearest Point, art grabbed inside also lands
    /// on other art, and with Snap Moved Objects Tangent to Paths its outline lands tangent to it
    /// ([`Self::land_art`]). With Smart Guides › Snap to Last Location, a move within Snapping
    /// Tolerance of where it began goes back there before anything else snaps ([`Targets::snap_back`]).
    pub(crate) fn snap(&mut self, cx: &ToolContext, start: Point, mut d: Vec2, copy: bool) -> (Vec2, Vec<Overlay>) {
        self.refresh(cx);
        let (targets, points) = if copy { (&self.copy_targets, &self.copy_points) } else { (&self.targets, &self.points) };
        let smart = cx.smart_guides && !cx.grid_overrides_snap_targets();
        let point = cx.snap_to_point && !cx.smart_guides && !cx.grid_overrides_snap_targets();
        let targets = targets.as_ref().filter(|_| smart).map(|t| t.of(cx));
        let points = points.as_ref().filter(|_| point).map(|t| t.of(cx));
        let rulers = self.rulers.as_ref().filter(|_| smart && cx.snap_to_point && cx.guides_visible);
        if let Some(ov) = targets.and_then(|t| t.snap_back(self.bounds, d, cx.snap_tol())) {
            return (Vec2::ZERO, ov);
        }
        let mut guides = vec![];
        let unsnapped = d;
        if let Some(t) = points {
            let (q, ov, hit) = t.snap_hit(start + d, None, cx.tol(cx.snap_tolerance));
            if hit && cx.snap_to_grid && !cx.snaps_to_pixel(PixelOp::Moving) {
                return (q - start, ov);
            }
            if hit {
                d = q - start;
                guides = ov;
            }
        }
        // The axes (x, y) Smart Guides or a ruler guide put in line.
        let mut taken = [false; 2];
        if smart {
            let held;
            (d, guides, taken, held) = self.line_up(cx, targets, rulers, start, d);
            if let Some((landed, ov)) = self.land_art(cx, targets, rulers, start, unsnapped, (d, &guides, taken, held)) {
                d = landed;
                guides = ov;
                taken = [true; 2];
            }
        }
        if cx.snap_to_grid
            && d == unsnapped
            && guides.is_empty()
            && !taken.contains(&true)
            && let Some(b) = self.bounds
        {
            let pull = grid_pull(b + d, cx.grid_step());
            d += Vec2::new(cx.grid_adjustment(pull.x), cx.grid_adjustment(pull.y));
        }
        if cx.snaps_to_pixel(PixelOp::Moving)
            && let Some(b) = self.bounds
        {
            d = Vec2::new((b.x0 + d.x).round() - b.x0, (b.y0 + d.y).round() - b.y0);
            guides = pixel_guides(targets.zip(self.pixel_edges.map(|e| e + d)), rulers, b + d, start + d);
        } else if let Some(b) = self.bounds.filter(|_| cx.snap_to_grid && guides.is_empty()) {
            guides.extend(crate::guides::grid_move_guides(cx, b + d, start + d));
        }
        (d, guides)
    }

    /// [`Self::snap`] for a move Shift keeps to its line (the line through `start` along `d`):
    /// every snap slides the move along that line. With Snap to Grid or Snap to Pixel, the move
    /// slides along the line by the shorter of the two distances that put it on a gridline or a
    /// whole pixel on either axis (the one axis of a level or upright line). In proximity mode,
    /// grid candidates must be within reach on their axis before conversion to travel. The bounds line up
    /// with the other art ([`Targets::snap_rects_along`]) and the grabbed point lands where the line
    /// passes an anchor or crosses a ruler guide ([`Targets::snap_point_along`]). With Snap Moved
    /// Objects by Nearest Point or Snap Moved Objects Tangent to Paths, the art slides until it meets
    /// other art or is tangent to it ([`Targets::snap_moved_art_along`]) when that is nearer than all
    /// of these, and a grabbed point that landed on an anchor or where two ruler guides cross stays there
    /// rather than the art landing tangent. A move of zero length does not snap, and Snap to Last
    /// Location goes back to where the move began first, as in [`Self::snap`].
    pub(crate) fn snap_along(&mut self, cx: &ToolContext, start: Point, mut d: Vec2, copy: bool) -> (Vec2, Vec<Overlay>) {
        let len = d.hypot();
        if !len.is_finite() || len <= 1e-9 {
            return (d, vec![]);
        }
        self.refresh(cx);
        let u = d / len;
        let along = |pull: Vec2| slide_along(pull, u);
        let (targets, points) = if copy { (&self.copy_targets, &self.copy_points) } else { (&self.targets, &self.points) };
        let smart = cx.smart_guides && !cx.grid_overrides_snap_targets();
        let point = cx.snap_to_point && !cx.smart_guides && !cx.grid_overrides_snap_targets();
        let targets = targets.as_ref().filter(|_| smart).map(|t| t.of(cx));
        let points = points.as_ref().filter(|_| point).map(|t| t.of(cx));
        let rulers = self.rulers.as_ref().filter(|_| smart && cx.snap_to_point && cx.guides_visible);
        if let Some(ov) = targets.and_then(|t| t.snap_back(self.bounds, d, cx.snap_tol())) {
            return (Vec2::ZERO, ov);
        }
        let mut guides = vec![];
        let mut held_target = false;
        // Whether the bounds are in line, also when their guides do not show.
        let mut lined_up = false;
        // Whether the grabbed point is where two ruler guides cross.
        let mut on_crossing = false;
        let unsnapped = d;
        if let Some(t) = points {
            let from = start + d;
            let tol = cx.tol(cx.snap_tolerance);
            let (q, ov, hit) = t.snap_point_along_hit(from, None, u, tol);
            if hit {
                if cx.snap_to_grid && !cx.snaps_to_pixel(PixelOp::Moving) {
                    return (q - start, ov);
                }
                d = q - start;
                guides = ov;
            }
        }
        if let (Some(t), Some(b)) = (targets, self.edges) {
            if t.has_point_near(start + d, cx.snap_tol()) {
                let (q, ov) = t.snap_point_along(start + d, Some(b + d), u, cx.snap_tol());
                held_target = true;
                d = q - start;
                guides = ov;
            } else {
                let (adj, ov, hit) = t.slide_rects_along(&[b + d], u, cx.snap_tol(), (f64::NEG_INFINITY, f64::INFINITY));
                (held_target, lined_up) = (hit, hit);
                d += adj;
                guides = ov;
            }
        }
        if let Some(t) = rulers {
            let (q, ov, hit) = t.snap_point_along_hit(start + d, None, u, cx.snap_tol());
            lined_up |= hit;
            if hit {
                on_crossing = t.is_crossing(q, cx.snap_tol());
                // A ruler guide the point is already on keeps the guides that lined the bounds up.
                if q != start + d || guides.is_empty() {
                    d = q - start;
                    guides = ov;
                }
                held_target = true;
            } else if !held_target && let Some(b) = self.bounds {
                // Nothing else lined up: the bounds slide along the line onto a ruler guide, as
                // they do without Shift (#4312).
                let (adj, ov, hit) = t.slide_moved_along_to_rulers(start + d, b + d, u, cx.snap_tol(), (f64::NEG_INFINITY, f64::INFINITY));
                d += adj;
                guides = ov;
                held_target |= hit;
                lined_up |= hit;
            }
        }
        if let Some(t) = targets {
            // An anchor beside the grabbed point that the line only passes by, and that leaves the
            // move where it was, holds nothing.
            let held = if on_crossing || t.has_point_near(start + d, 1e-6) { Held::Exact } else { Held::Free };
            if let Some((art, landing)) = self.landing_art(cx, held) {
                let snapped = lined_up || d != unsnapped || held == Held::Exact;
                let mut search = Search::new(cx.snap_tol(), landing);
                let reach = search.reach(snapped.then(|| (d - unsnapped).hypot()));
                if let Some((way, met)) = t.snap_moved_art_along(art, unsnapped, self.edges.map(|e| e + unsnapped), u, reach, &mut search) {
                    held_target = true;
                    d = unsnapped + way;
                    guides = met;
                }
            }
        }
        if cx.snap_to_grid
            && !held_target
            && guides.is_empty()
            && let Some(b) = self.bounds
        {
            d += u * cx.grid_adjustment_along(grid_pull(b + d, cx.grid_step()), u);
        }
        if cx.snaps_to_pixel(PixelOp::Moving)
            && let Some(b) = self.bounds
        {
            let at = Point::new(b.x0, b.y0) + d;
            d += u * along(Vec2::new(at.x.round() - at.x, at.y.round() - at.y));
            guides = pixel_guides(targets.zip(self.pixel_edges.map(|e| e + d)), rulers, b + d, start + d);
        } else if let Some(b) = self.bounds.filter(|_| cx.snap_to_grid && guides.is_empty()) {
            guides.extend(crate::guides::grid_move_guides(cx, b + d, start + d));
        }
        (d, guides)
    }
}

/// The Smart Guides of a selection that Snap to Pixel has put on whole pixels: the label of the anchor,
/// corner or center among `targets` that the point `at` it was grabbed by lies on, and the lines through
/// it. Without one, or when neither shows, the lines on whole pixels that its geometric bounds line up with among
/// `targets`, and those its `bounds`, or `at`, line up with among the ruler guides. A geometric edge
/// between pixels lines up as well where the edge of `bounds` beside it (Use Preview Bounds) is on
/// one. They move nothing.
fn pixel_guides(targets: Option<(&Targets, Rect)>, rulers: Option<&Targets>, bounds: Rect, at: Point) -> Vec<Overlay> {
    let (mut guides, mut taken) = (vec![], [false; 2]);
    if let Some((t, g)) = targets {
        let beside = |v: f64, sides: [(f64, f64); 2]| sides.iter().any(|(g, b)| (g - v).abs() <= PIXEL_ALIGNED && is_whole(*b));
        let t = t.on_pixels_or(|v| beside(v, [(g.x0, bounds.x0), (g.x1, bounds.x1)]), |v| beside(v, [(g.y0, bounds.y0), (g.y1, bounds.y1)]));
        if let Some((_, held)) = t.snap_held_point(at, g, PIXEL_ALIGNED).filter(|(_, held)| !held.is_empty()) {
            return held;
        }
        (_, guides, taken) = t.snap_rects_axes(&[g], PIXEL_ALIGNED);
    }
    if let Some(t) = rulers {
        guides.extend(t.on_pixels().snap_moved_to_rulers(at, Some(bounds), PIXEL_ALIGNED, taken).1);
    }
    guides
}

/// The shift that lands `r` on the grid (a gridline every `step`), on each axis by whichever of its
/// two edges is nearest a gridline, however far that is. The center does not snap (#1816).
fn grid_pull(r: Rect, step: f64) -> Vec2 {
    let pull =
        |vs: [f64; 2]| vs.iter().map(|v| craft_geom::snap::snap_to_grid(*v, step, 0.0) - v).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
    Vec2::new(pull([r.x0, r.x1]), pull([r.y0, r.y1]))
}

pub fn matrix_json(a: Affine) -> Value {
    let c = a.as_coeffs();
    json!([c[0], c[1], c[2], c[3], c[4], c[5]])
}

/// The bounds the selection tools measured for one state of an open document: [`selection_bounds`],
/// [`selection_box`] and the objects' bounds that Smart Guides find centers in while hovering
/// ([`object_bounds`]). With Use Preview Bounds on, each measurement evaluates the geometry effects
/// of the objects (Offset Path, Pathfinder, Outline Object, blends), and the canvas asks for the
/// cursor on every hover frame. The session keeps one memo ([`ToolContext::preview_memo`]), as the
/// UI keeps one for `VectorcraftApp::selection_box`. The memo holds the measurements for one key
/// (the document's uid and revision, the selected objects and Use Preview Bounds), and a new key
/// replaces them.
#[derive(Default)]
pub struct PreviewMemo(RefCell<MemoState>);

#[derive(Default)]
struct MemoState {
    entry: Option<Measured>,
    /// How many measurements the memo has made.
    measurements: u64,
    /// How many times the memo has checked its key.
    checks: u64,
    /// The last hit [`selection_hit`] found.
    hit: Option<KeptHit>,
    /// How many times [`selection_hit`] hit-tested the document.
    hit_tests: u64,
}

/// What a hit of the selection tools depends on: the document as it is, what live art reads outside
/// it, the point and the hit options (isolation, the tolerance at the view's zoom, Outline mode, the
/// path-only preferences, and whether guides show and are locked).
#[derive(PartialEq)]
struct HitKey {
    revision: (u64, u64),
    /// [`outside_inputs`].
    outside: (u64, u64),
    at: Point,
    /// With `unfilled_interiors` off; [`KeptHit::hit`] answers with and without them.
    options: HitOptions,
}

/// The hit at one [`HitKey`].
struct KeptHit {
    key: HitKey,
    hit: KeptArt,
}

/// What lies under the point of a [`KeptHit`].
enum KeptArt {
    /// The hit with and without the insides of unfilled closed paths.
    Either(Option<Hit>),
    /// Nothing, and whether an unfilled closed path holds the point was not noted.
    Unnoted,
    /// Nothing but an unfilled closed path holding the point, whose inside was not looked in.
    Unlooked,
    /// The hit inside an unfilled closed path, where nothing else is hit.
    Interior(Hit),
}

impl KeptArt {
    /// What [`selection_hit`] answers, with or without the insides of unfilled closed paths. None
    /// when `interiors` asks for a look inside not yet made.
    fn answer(&self, interiors: bool) -> Option<(Option<Hit>, bool)> {
        match self {
            Self::Either(hit) => Some((hit.clone(), false)),
            Self::Interior(hit) if interiors => Some((Some(hit.clone()), true)),
            Self::Unnoted | Self::Unlooked if interiors => None,
            Self::Interior(_) | Self::Unnoted | Self::Unlooked => Some((None, false)),
        }
    }
}

/// What a measurement or a hit depends on besides the document as it is: the fonts, hyphenation
/// exceptions, plug-ins and stroke trimming ([`vectorcraft_doc::hit::live_inputs`]), and the placed
/// files read and allowed to be read ([`vectorcraft_doc::placed_document::reads_state`]).
pub(crate) fn outside_inputs() -> (u64, u64) {
    #[cfg(test)]
    if let Some(held) = crate::testutil::HELD_OUTSIDE_INPUTS.get() {
        return held;
    }
    (vectorcraft_doc::hit::live_inputs(), vectorcraft_doc::placed_document::reads_state())
}

/// [`outside_inputs`] without which files the calling thread may read: what a tool keeps the art found
/// for its hover by. The pointer events of automation and the canvas that shows the hover can have
/// different access to files.
pub(crate) fn hover_inputs() -> (u64, u64) {
    #[cfg(test)]
    if let Some(held) = crate::testutil::HELD_OUTSIDE_INPUTS.get() {
        return held;
    }
    (vectorcraft_doc::hit::live_inputs(), vectorcraft_doc::placed_document::reads_revision())
}

/// The measurements for one key; a slot holds `None` until it is measured.
struct Measured {
    revision: (u64, u64),
    /// What live art and placed files are drawn and hit with ([`outside_inputs`]).
    outside: (u64, u64),
    objects: Vec<NodeId>,
    key: Option<NodeId>,
    measure: vectorcraft_effects::preview::Measure,
    /// [`ToolContext::square_box`].
    square_box: bool,
    bounds: Option<Option<Rect>>,
    /// [`selection_page_box`].
    page_box: Option<Option<Rect>>,
    oriented: Option<Option<OrientedBox>>,
    /// [`stored_selection_box`].
    stored_oriented: Option<Option<OrientedBox>>,
    /// [`transform_key`] with the switch on.
    transform_key: Option<Option<NodeId>>,
    /// [`transform_selection_bounds`], [`transform_page_box`] and [`transform_selection_box`] of the key object.
    key_bounds: Option<Option<Rect>>,
    key_page_box: Option<Option<Rect>>,
    key_oriented: Option<Option<OrientedBox>>,
    by_object: HashMap<NodeId, Option<Option<Rect>>>,
    /// Temporarily placed selection used by the raster-margin hit test for turned keys.
    raster_doc: Option<Option<Box<vectorcraft_doc::Document>>>,
    /// Visual source bounds by node address and optional appearance item, independent of Use Preview Bounds.
    raster_sources: HashMap<(usize, Option<usize>), Option<Rect>>,
    /// Evaluated container art for raster margins, before measuring its potentially shared ids.
    raster_art: HashMap<usize, Option<std::sync::Arc<Node>>>,
    /// [`painted_bounds`] in Preview and in Outline view.
    painted: [Option<Option<Rect>>; 2],
    /// [`selected_part_boxes`].
    part_boxes: Option<std::sync::Arc<[(NodeId, Rect)]>>,
    anchor_boxes: Option<ScopedAnchorBoxes>,
    lone_anchors: Option<ScopedAnchors>,
    /// The anchors [`SelectionTool::nearby_guide_anchor`] has checked.
    anchor_coverage: Option<AnchorCoverage>,
    /// [`selects_behind_at`]'s last answer, with the point and settings it was for.
    behind: Option<(BehindKey, bool)>,
    /// The last guide point used by Selection's pointer, cursor, or press at the same position.
    hover_point: Option<MeasuredHoverPoint>,
}

type HoverPoint = Option<(Point, &'static str)>;
type HoverPoints = (HoverPoint, HoverPoint);
type ScopedAnchors = (Option<NodeId>, std::sync::Arc<[(NodeId, Point)]>);
type ScopedAnchorBoxes = (Option<NodeId>, std::sync::Arc<[(NodeId, Rect)]>);

/// Whether each anchor checked so far has no art above it covering it, by its path and its
/// position. The answers hold for one set of hit-test options and for the [`Measured`] they are kept
/// in: one document state and the placed files read so far, whose art can cover an anchor. Also for
/// the images found not to decode so far, which cover none.
struct AnchorCoverage {
    options: vectorcraft_doc::hit::HitOptions,
    /// [`vectorcraft_doc::hit::image_decodes_revision`] before the first answer.
    images: u64,
    uncovered: HashMap<(NodeId, u64, u64), bool>,
}

impl AnchorCoverage {
    /// How many answers are kept at most. One hover looks at no more than [`ANCHOR_BUDGET`]
    /// anchors, so the answers for pointer positions near each other fit together.
    const KEPT: usize = 4 * ANCHOR_BUDGET;

    fn new(options: vectorcraft_doc::hit::HitOptions) -> Self {
        Self { options, images: vectorcraft_doc::hit::image_decodes_revision(), uncovered: HashMap::new() }
    }

    /// The kept answer for the anchor of `owner` at `at`, else `check`'s, which is then kept. Once
    /// [`Self::KEPT`] answers are kept, a new one drops them.
    fn uncovered(&mut self, owner: NodeId, at: Point, check: impl FnOnce() -> bool) -> bool {
        let key = (owner, at.x.to_bits(), at.y.to_bits());
        if let Some(kept) = self.uncovered.get(&key) {
            return *kept;
        }
        let answer = check();
        if self.uncovered.len() >= Self::KEPT {
            self.uncovered.clear();
        }
        self.uncovered.insert(key, answer);
        answer
    }
}

struct MeasuredHoverPoint {
    key: HoverPointKey,
    points: HoverPoints,
}

#[derive(PartialEq)]
struct HoverPointKey {
    at: Point,
    reach: f64,
    pick_tol: f64,
    point_tol: f64,
    scope: Option<NodeId>,
    outline: bool,
    path_only: bool,
    painted_live_art_only: bool,
    type_path_only: bool,
    unfilled_interiors: bool,
    skip_guides: bool,
    smart_guides: bool,
}

/// What [`selects_behind_at`] answers for besides the document and the selection: the point, the
/// tolerances (the zoom and the preferences) and the hit-test settings.
#[derive(Clone, Copy, PartialEq)]
struct BehindKey {
    at: Point,
    pick_tol: f64,
    point_tol: f64,
    scope: Option<NodeId>,
    outline: bool,
    path_only: bool,
    painted_live_art_only: bool,
    unfilled_interiors: bool,
    type_path_only: bool,
    skip_guides: bool,
    handles_multiple: bool,
    /// The zoom, which sets the mesh points' and the box handles' reach.
    zoom: f64,
    show_bbox: bool,
    /// [`ToolContext::transform_key_object_each`], which decides whose box has the handles.
    transform_each: bool,
    handle_reach: f64,
    screen_axes: Option<(Vec2, Vec2)>,
}

impl BehindKey {
    fn of(cx: &ToolContext, at: Point) -> Self {
        let opt = cx.selection_hit_options();
        Self {
            at,
            pick_tol: cx.pick_tol(),
            point_tol: cx.point_tol(),
            scope: cx.isolation,
            outline: opt.outline,
            path_only: opt.path_only,
            painted_live_art_only: opt.painted_live_art_only,
            unfilled_interiors: opt.unfilled_interiors,
            type_path_only: opt.type_path_only,
            skip_guides: opt.skip_guides,
            handles_multiple: cx.handles_multiple,
            zoom: cx.zoom,
            show_bbox: cx.show_bbox,
            transform_each: cx.transform_key_object_each,
            handle_reach: bbox_handle_reach(cx),
            screen_axes: cx.screen.map(|screen| (screen.right, screen.down)),
        }
    }
}

impl Measured {
    fn is_for(&self, cx: &ToolContext) -> bool {
        self.revision == cx.revision
            && self.outside == outside_inputs()
            && self.measure == cx.bounds_measure()
            && self.square_box == cx.square_box
            && self.objects == cx.selection.objects
            && self.key == cx.selection.key
    }
}

impl PreviewMemo {
    /// How many measurements the memo has made: each one it could not answer from the measurements
    /// for the document as it is.
    pub fn measurements(&self) -> u64 {
        self.0.try_borrow().map_or(0, |st| st.measurements)
    }

    /// How many times the memo has checked its key against the document. A check compares the whole
    /// selection, so a hover has to make the same few however many objects are selected.
    pub fn checks(&self) -> u64 {
        self.0.try_borrow().map_or(0, |st| st.checks)
    }

    /// How many times [`selection_hit`] hit-tested the document: each hit it could not answer from
    /// the last one. A look inside unfilled closed paths that finishes the last one is part of it.
    pub fn hit_tests(&self) -> u64 {
        self.0.try_borrow().map_or(0, |st| st.hit_tests)
    }

    /// The measurements for the state `cx` shows, after the ones for any other state are dropped.
    fn current<'m>(st: &'m mut MemoState, cx: &ToolContext) -> &'m mut Measured {
        st.checks += 1;
        let fresh = || Measured {
            revision: cx.revision,
            outside: outside_inputs(),
            objects: cx.selection.objects.clone(),
            key: cx.selection.key,
            measure: cx.bounds_measure(),
            square_box: cx.square_box,
            bounds: None,
            page_box: None,
            oriented: None,
            stored_oriented: None,
            transform_key: None,
            key_bounds: None,
            key_page_box: None,
            key_oriented: None,
            by_object: HashMap::new(),
            raster_doc: None,
            raster_sources: HashMap::new(),
            raster_art: HashMap::new(),
            painted: [None, None],
            part_boxes: None,
            anchor_boxes: None,
            lone_anchors: None,
            anchor_coverage: None,
            behind: None,
            hover_point: None,
        };
        if !st.entry.as_ref().is_some_and(|m| m.is_for(cx)) {
            st.entry = Some(fresh());
        }
        st.entry.get_or_insert_with(fresh)
    }

    /// The value `slot` holds for the state `cx` shows, else `measure`'s, which `slot` then holds.
    fn remember<T: Clone>(&self, cx: &ToolContext, slot: impl Fn(&mut Measured) -> &mut Option<T>, measure: impl FnOnce() -> T) -> T {
        if let Ok(mut st) = self.0.try_borrow_mut()
            && let Some(v) = slot(Self::current(&mut st, cx)).clone()
        {
            return v;
        }
        let outside = outside_inputs();
        let v = measure();
        // Inputs that changed while it measured leave the value unkept: only the entry for the
        // inputs it was measured with takes it.
        if let Ok(mut st) = self.0.try_borrow_mut() {
            st.measurements += 1;
            let m = Self::current(&mut st, cx);
            if m.outside == outside {
                *slot(m) = Some(v.clone());
            }
        }
        v
    }
}

/// `measure`'s value, kept in the session's [`PreviewMemo`] in the slot `slot` picks; measured
/// every time without a memo.
fn remembered<T: Clone>(cx: &ToolContext, slot: impl Fn(&mut Measured) -> &mut Option<T>, measure: impl FnOnce() -> T) -> T {
    match cx.preview_memo {
        Some(memo) => memo.remember(cx, slot, measure),
        None => measure(),
    }
}

/// The topmost editable object of `doc` under `p` with `options`, and whether it was hit only inside
/// an unfilled closed path ([`hit_test_with_unfilled_interior_origin`]). `memo` keeps the last hit, so
/// the tool's hover, its cursor and the canvas's hover outline hit-test the document once for a point
/// and not again while the pointer rests. `revision` is [`ToolContext::revision`]; without a memo, or
/// once anything in the key changes, the document is hit-tested. With `note_interiors`, for callers
/// whose point Smart Guides may look inside unfilled closed paths at next, a hit asked for without the
/// insides of those paths notes whether one holds `p`. One asked for with them then finishes that hit
/// test: it makes only the second walk, which looks inside those paths, and only when one holds `p`.
pub fn selection_hit(
    memo: Option<&PreviewMemo>,
    doc: &vectorcraft_doc::Document,
    revision: (u64, u64),
    p: Point,
    options: HitOptions,
    note_interiors: bool,
) -> (Option<Hit>, bool) {
    let Some(memo) = memo else { return hit_test_with_unfilled_interior_origin(doc, p, options) };
    let interiors = options.unfilled_interiors;
    let outside = outside_inputs();
    let key = HitKey { revision, outside, at: p, options: HitOptions { unfilled_interiors: false, ..options } };
    let mut begun = false;
    if let Ok(st) = memo.0.try_borrow()
        && let Some(kept) = st.hit.as_ref().filter(|kept| kept.key == key)
    {
        match kept.hit.answer(interiors) {
            Some(answer) => return answer,
            None => begun = matches!(kept.hit, KeptArt::Unlooked),
        }
    }
    let hit = if !begun && !interiors && !note_interiors {
        hit_test(doc, p, options).map_or(KeptArt::Unnoted, |hit| KeptArt::Either(Some(hit)))
    } else {
        let (painted, passed_interior) = if begun { (None, true) } else { hit_test_noting_unfilled_interiors(doc, p, options) };
        if !passed_interior {
            KeptArt::Either(painted)
        } else if interiors {
            hit_test_in_unfilled_interiors(doc, p, options).map_or(KeptArt::Either(None), KeptArt::Interior)
        } else {
            KeptArt::Unlooked
        }
    };
    let answer = hit.answer(interiors).unwrap_or_default();
    if let Ok(mut st) = memo.0.try_borrow_mut() {
        st.hit_tests += u64::from(!begun);
        // Inputs that changed during the test leave the hit unkept.
        if outside_inputs() == outside {
            st.hit = Some(KeptHit { key, hit });
        }
    }
    answer
}

/// The object a press of the selection tools at `p` would hit ([`selection_hit`]).
fn hit_under(cx: &ToolContext, p: Point) -> Option<Hit> {
    selection_hit(cx.preview_memo, cx.doc, cx.revision, p, cx.selection_hit_options(), cx.smart_guides).0
}

/// Selection bounds used for the bounding box: visual bounds as drawn with Use Preview Bounds
/// ([`vectorcraft_effects::preview`]), else geometric bounds, with point type measured by its
/// glyphs with Measure Type by Glyph Bounds ([`ToolContext::bounds_measure`]). A key that a blend
/// turns or moves is measured where the canvas shows it ([`shown_selection`]).
pub fn selection_bounds(cx: &ToolContext) -> Option<Rect> {
    remembered(cx, |m| &mut m.bounds, || bounds_of_with(&shown_selection(cx.doc, cx.selection), &measurement_ids(cx), cx.bounds_measure()))
}

/// The selection's box square to the page whatever angle the objects keep, measured as
/// [`selection_box`] is and as `object.scale` and `object.reflect` measure the bounds they act about.
/// [`selection_bounds`] can be larger: it takes the boxes that a Repeater's template copies are fitted
/// to, and this takes the art in them.
pub(crate) fn selection_page_box(cx: &ToolContext) -> Option<Rect> {
    let measure = || box_bounds_with(&shown_selection(cx.doc, cx.selection), &measurement_ids(cx), cx.bounds_measure(), true).map(|b| b.rect);
    remembered(cx, |m| &mut m.page_box, measure)
}

/// [`selection_bounds`] square to the selection's own angle: the bounding box the Selection tool
/// shows and drags (rotated after a rotation). With [`ToolContext::square_box`] it is square to the
/// page.
pub fn selection_box(cx: &ToolContext) -> Option<OrientedBox> {
    let measure = || box_bounds_with(&shown_selection(cx.doc, cx.selection), &measurement_ids(cx), cx.bounds_measure(), cx.square_box);
    remembered(cx, |m| &mut m.oriented, measure)
}

/// The params of the `object.setBounds` that gives [`selection_box`] the size of `rect`, a box in
/// its frame, with its reference point `reference` kept in place. With [`ToolContext::square_box`],
/// objects that keep an angle are sized on the page. A preview runs on the document as the drag
/// began, so the angle the objects had there decides: a preview can change that of some of them.
pub(crate) fn box_size_params(cx: &ToolContext, rect: Rect, reference: usize) -> Value {
    let mut params = json!({ "width": rect.width(), "height": rect.height(), "reference": reference, "copy": false });
    let began = cx.interaction_doc.unwrap_or(cx.doc);
    if cx.square_box && shown_selection(began, cx.selection).bbox_angle(&outermost(began, &cx.selection.objects)) != 0.0 {
        params["basis"] = json!("page");
    }
    params
}

/// The selected objects that are not inside another one, which measures them ([`outermost`]).
pub(crate) fn measurement_ids(cx: &ToolContext) -> Vec<NodeId> {
    outermost(cx.doc, &cx.selection.objects)
}

/// The width and height of [`selection_box`], in its frame `angle`, after `object.transform` scales
/// the selection in proportion by `k`: the strokes and effects scale as the preferences say. `None`
/// when the measurement had to stop at an estimate.
pub(crate) fn scaled_box_size(cx: &ToolContext, angle: f64, k: f64) -> Option<[f64; 2]> {
    let doc = shown_selection(cx.doc, cx.selection);
    let symbols = doc.symbol_boxes().with_exact_geometry();
    let to_local = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    let scaling = Scaling {
        strokes: cx.scale_strokes,
        effects: cx.scale_strokes.then_some(vectorcraft_effects::scale_effect),
        keep_type_strokes: !cx.scale_strokes,
        symbol_art_strokes: cx.scale_strokes && cx.scale_symbol_art_strokes,
        ..Scaling::default()
    };
    let brushes = BrushBoxes::default();
    let size = measurement_ids(cx).iter().filter_map(|id| doc.node(*id)).fold(None, |acc, n| {
        let mut n = n.clone();
        n.transform(Affine::scale(k), scaling);
        craft_geom::union_opt(acc, shown_bounds_in_with(&symbols, &brushes, &n, to_local, cx.bounds_measure()))
    })?;
    (!symbols.bounds_work_limit_hit() && !brushes.spent()).then(|| [size.width(), size.height()])
}

/// [`selection_box`] where the selection is stored, also for a key that a blend turns: the frame of
/// the on-canvas controls of a repeat, whose drags change the repeat in stored coordinates.
pub fn stored_selection_box(cx: &ToolContext) -> Option<OrientedBox> {
    remembered(cx, |m| &mut m.stored_oriented, || box_bounds_with(cx.doc, &cx.selection.objects, cx.bounds_measure(), cx.square_box))
}

/// The bounds a hit test can find the objects in that a click selects for the selected art
/// ([`top_holder`]): their reach (a blend's spine included), their visual bounds as drawn
/// (strokes and effects included, whatever Use Preview Bounds says, and brushed strokes by their
/// width, as a hit test finds them) and their geometric bounds (where Outline view hits the paths),
/// together, kept for each view mode.
fn painted_bounds(cx: &ToolContext) -> Option<Rect> {
    let outline = cx.selection_hit_options().outline;
    remembered(
        cx,
        |m| &mut m.painted[usize::from(outline)],
        || {
            let mut seen = std::collections::HashSet::new();
            let tops: Vec<NodeId> = cx.selection.objects.iter().map(|&id| top_holder(cx, id)).filter(|id| seen.insert(*id)).collect();
            // A layer or group above them with visible effects of its own that draw art (not raster
            // effects, which a hit test leaves out, nor color adjustments) can draw (and hit) them
            // anywhere. Outline view hits the paths where they are.
            let moves_art = |e: &vectorcraft_doc::Effect| {
                e.visible && !outline && !vectorcraft_effects::is_raster(&e.id) && !vectorcraft_effects::is_adjustment(&e.id)
            };
            let above_has_effects = tops.iter().any(|id| {
                cx.doc.ancestry(*id).is_some_and(|a| {
                    a.iter().take_while(|n| *n != id).any(|n| cx.doc.node(*n).is_some_and(|n| n.appearance.effects.iter().any(moves_art)))
                })
            });
            if above_has_effects {
                return Some(Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY));
            }
            let symbols = cx.doc.symbol_boxes();
            let (plain, mapped): (Vec<_>, Vec<_>) =
                tops.into_iter().map(|id| (id, drawn_transform(cx.doc, id))).partition(|(_, m)| *m == Affine::IDENTITY);
            let plain: Vec<_> = plain.into_iter().map(|(id, _)| id).collect();
            let reach = plain.iter().filter_map(|id| cx.doc.node(*id)).filter_map(|n| n.reach_bounds_with(&symbols));
            let drawn = vectorcraft_effects::preview::hit_bounds_of(cx.doc, &plain);
            let geometric = vectorcraft_effects::preview::bounds_of(cx.doc, &plain, false);
            let mapped = mapped.into_iter().filter_map(|(id, m)| {
                let node = cx.doc.node(id)?;
                use vectorcraft_effects::preview::{Measure, bounds_in_with};
                let reach = node.reach_bounds_with(&symbols).map(|b| m.transform_rect_bbox(b));
                let drawn = bounds_in_with(&symbols, node, m, Measure { preview: true, glyphs: false });
                let geometric = bounds_in_with(&symbols, node, m, Measure { preview: false, glyphs: false });
                reach.into_iter().chain(drawn).chain(geometric).reduce(|a, b| a.union(b))
            });
            reach.chain(drawn).chain(geometric).chain(mapped).reduce(|a, b| a.union(b))
        },
    )
}

/// `measure`'s list of the selected objects' editable paths with their control bounds, kept in the
/// session's [`PreviewMemo`] while the document and the selection stay as they are
/// ([`crate::direct::over_selected_part`]).
pub(crate) fn selected_part_boxes(cx: &ToolContext, measure: impl FnOnce() -> std::sync::Arc<[(NodeId, Rect)]>) -> std::sync::Arc<[(NodeId, Rect)]> {
    remembered(cx, |m| &mut m.part_boxes, measure)
}

/// Source control boxes are enough to reject paths whose anchors cannot be near the pointer.
/// Measuring them never evaluates geometry effects or clipping regions.
fn source_anchor_boxes(cx: &ToolContext) -> std::sync::Arc<[(NodeId, Rect)]> {
    use vectorcraft_doc::{Node, NodeKind};

    fn collect(n: &Node, boxes: &mut Vec<(NodeId, Rect)>) {
        if !n.visible || n.locked || n.is_template() {
            return;
        }
        match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Text(_) => {
                if let Some(bounds) = n.anchor_path().and_then(|path| path.control_bounds()) {
                    boxes.push((n.id, bounds));
                }
            }
            NodeKind::Layer { .. }
            | NodeKind::Group { .. }
            | NodeKind::Compound { .. }
            | NodeKind::Intertwine { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { editing: true, .. } => {
                for child in n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some())) {
                    collect(child, boxes);
                }
            }
            _ => {}
        }
    }

    remembered(
        cx,
        |m| {
            if m.anchor_boxes.as_ref().is_some_and(|(scope, _)| *scope != cx.isolation) {
                m.anchor_boxes = None;
            }
            &mut m.anchor_boxes
        },
        || {
            let mut boxes = Vec::new();
            if let Some(scope) = cx.isolation {
                if let Some(node) = cx.doc.node(scope) {
                    collect(node, &mut boxes);
                }
            } else {
                for layer in cx.doc.layers.iter().filter(|layer| cx.doc.pattern_edit.as_ref().is_none_or(|edit| edit.layer == layer.id)) {
                    collect(layer, &mut boxes);
                }
            }
            (cx.isolation, boxes.into())
        },
    )
    .1
}

/// The positions of anchors on one-point subpaths, sorted by x for a small hover search.
pub(crate) fn lone_anchors(cx: &ToolContext, read: impl FnOnce() -> std::sync::Arc<[(NodeId, Point)]>) -> std::sync::Arc<[(NodeId, Point)]> {
    remembered(
        cx,
        |m| {
            if m.lone_anchors.as_ref().is_some_and(|(scope, _)| *scope != cx.isolation) {
                m.lone_anchors = None;
            }
            &mut m.lone_anchors
        },
        || (cx.isolation, read()),
    )
    .1
}

/// [`selection_box`] while the canvas shows it (View › Show Bounding Box, and no anchors selected
/// on their own): its handles take a press only then. A path the Pen is drawing keeps its end
/// anchor selected, so Cmd/Ctrl lending the Selection tool doesn't scale it by hidden handles (#4980).
/// The shape tools press it too (#5477).
pub(crate) fn shown_box(cx: &ToolContext) -> Option<OrientedBox> {
    // Smart connectors show their own handles in place of the box.
    (cx.show_bbox && cx.selection.anchors.is_empty() && !crate::connector_edit::only_connectors(cx.doc, cx.selection))
        .then(|| selection_box(cx))
        .flatten()
}

/// The selected object whose centre point (Attributes panel › Show Center), drawn while it is
/// selected, is within `tol` of `p`: (object, where the point is). A press there grabs the object
/// by that point — it moves the selection even where no art is painted (an unfilled shape) — as
/// Direct Selection's does (#4891).
pub fn hit_center(cx: &ToolContext, p: Point, tol: f64) -> Option<(NodeId, Point)> {
    iter_shown_centers(cx).find(|(_, c)| c.distance(p) <= tol)
}

/// The selected objects whose centre point is drawn and takes a press ([`hit_center`]), with where it is.
pub fn shown_centers(cx: &ToolContext) -> Vec<(NodeId, Point)> {
    iter_shown_centers(cx).collect()
}

fn iter_shown_centers<'a>(cx: &'a ToolContext<'_>) -> impl Iterator<Item = (NodeId, Point)> + 'a {
    let (boxes, editable) = (cx.doc.node_boxes(), cx.doc.editable());
    cx.selection.objects.iter().copied().filter_map(move |id| shown_center_of(cx, id, &boxes, &editable).map(|c| (id, c)))
}

/// Where object `id`'s center point is drawn, when it shows one (Attributes panel › Show Center)
/// and a press in the current scope may move it.
fn shown_center_of(cx: &ToolContext, id: NodeId, boxes: &vectorcraft_doc::NodeBoxes, editable: &impl Fn(NodeId) -> bool) -> Option<Point> {
    cx.doc.node(id).filter(|n| n.shows_center())?;
    // After the center: on a locked artboard it measures the art of the layer object holding `id`.
    if !crate::direct::in_scope(cx.doc, cx.isolation, id) || !editable(id) {
        return None;
    }
    let drawn = vectorcraft_doc::hit::drawn_object(cx.doc, id)?;
    drawn.center_point_with(boxes.of(&drawn))
}

/// The unselected object whose center point (Attributes panel › Show Center) is within `tol` of
/// `p`, where a press finds no painted art: the topmost of the objects whose unfilled interiors
/// hold `p` ([`leaves_at`]) that shows its center point there, with where that point is. An
/// interior above it whose own center point is hidden or out of reach does not hide it. `leaf`
/// takes the path itself (Direct Selection) rather than the outermost object holding it
/// (Selection). A press there selects the object and drags it by that point; a press elsewhere in
/// the unfilled interior still starts a marquee (#13042). With Object Selection by Path Only or in
/// Outline view, where unfilled interiors take no press, this finds nothing. A center point outside
/// its object's own area (in the notch of a concave path) takes a press only once the object is
/// selected ([`hit_center`]); the shapes that show their center by default are drawn about it.
pub(crate) fn unselected_center_at(cx: &ToolContext, p: Point, tol: f64, leaf: bool) -> Option<(NodeId, Point)> {
    unselected_center_with_fallback(cx, p, tol, tol, leaf)
}

/// [`unselected_center_at`] within `tol`, else the topmost such center point within the wider
/// `reach`, from one walk of the art under `p`: Smart Guides label the point a press takes first.
fn unselected_center_with_fallback(cx: &ToolContext, p: Point, tol: f64, reach: f64, leaf: bool) -> Option<(NodeId, Point)> {
    let options = HitOptions { unfilled_interiors: true, ..cx.selection_hit_options() };
    if options.path_only || options.outline {
        return None;
    }
    let (boxes, editable) = (cx.doc.node_boxes(), cx.doc.editable());
    let mut seen = Vec::new();
    let mut fallback = None;
    let pressable = leaves_at(cx.doc, p, options).into_iter().find_map(|hit| {
        let id = if leaf { hit.leaf } else { hit.top_object(cx.isolation) };
        if seen.contains(&id) || cx.selection.contains(id) {
            return None;
        }
        seen.push(id);
        let center = shown_center_of(cx, id, &boxes, &editable)?;
        let distance = center.distance(p);
        if distance <= tol {
            return Some((id, center));
        }
        if fallback.is_none() && distance <= reach {
            fallback = Some((id, center));
        }
        None
    });
    pressable.or(fallback)
}

/// The bounds of object `id`, measured as [`selection_bounds`] measures the selection.
fn object_bounds(cx: &ToolContext, id: NodeId) -> Option<Rect> {
    with_object_bounds(cx, |bounds| bounds(id))
}

/// Runs `walk` with a lookup of [`object_bounds`]. The lookups share one check of the memo's key,
/// which compares the whole selection: a walk of every selected object checking it each time takes
/// time in the square of their number.
fn with_object_bounds<R>(cx: &ToolContext, walk: impl FnOnce(&mut dyn FnMut(NodeId) -> Option<Rect>) -> R) -> R {
    let mut measure = |id: NodeId| bounds_of_with(&drawn_document(cx.doc, [id]), &[id], cx.bounds_measure());
    let Some(mut st) = cx.preview_memo.and_then(|memo| memo.0.try_borrow_mut().ok()) else {
        return walk(&mut measure);
    };
    let mut measured = 0;
    let by_object = &mut PreviewMemo::current(&mut st, cx).by_object;
    let out = walk(&mut |id| {
        *by_object.entry(id).or_insert(None).get_or_insert_with(|| {
            measured += 1;
            measure(id)
        })
    });
    st.measurements += measured;
    out
}

/// The objects of `ids` that lie entirely inside marquee `r`, edges included, measured by their
/// geometric bounds with symbol instances measured by their art
/// ([`vectorcraft_doc::Node::geometric_bounds_with`]), and the keys of blends where the blends draw
/// them.
pub(crate) fn inside(cx: &ToolContext, r: Rect, ids: Vec<NodeId>) -> Vec<NodeId> {
    let boxes = cx.doc.node_boxes();
    let within = |b: Rect| r.min_x() <= b.min_x() && b.max_x() <= r.max_x() && r.min_y() <= b.min_y() && b.max_y() <= r.max_y();
    // Locked or hidden guides, which the marquee leaves out, don't count toward the box of the object
    // that holds them (#8538).
    let mut without_guides = (!cx.guides_pickable).then(|| ArtWithoutGuides::new(cx.doc));
    let mut measure = |id: NodeId| {
        let n = cx.doc.node(id)?;
        let art = without_guides.as_mut().and_then(|art| art.of(n));
        let n = art.as_ref().unwrap_or(n);
        // Turned first and its own blends placed after, in the order the canvas draws it.
        let m = drawn_transform(cx.doc, id);
        let turned = (m != Affine::IDENTITY).then(|| {
            let mut c = n.clone();
            c.transform(m, false);
            c
        });
        let n = turned.as_ref().unwrap_or(n);
        let placed = placed_within(n);
        let n = placed.as_ref().unwrap_or(n);
        n.bounds_in_frame(boxes.of(n), Affine::IDENTITY, false)
    };
    ids.into_iter().filter(|id| measure(*id).is_some_and(within)).collect()
}

/// What of the bounding box is under the pointer.
enum BoxHit {
    Handle(Handle),
    /// Just outside a corner.
    Rotate,
}

/// How far (screen points) outside a corner of the bounding box a press turns the selection: the
/// Selection tool's rotate zone, and the shape tools' (#5477).
pub(crate) const ROTATE_ZONE: f64 = 18.0;

/// Where a press at `p` just outside a corner of box `b` turns the selection about its centre, as
/// the Selection tool's rotate zone does: [`rotate_pivot`]. None on a handle, on the corner itself
/// or away from every corner.
pub(crate) fn rotate_zone(cx: &ToolContext, b: &OrientedBox, p: Point) -> Option<Point> {
    let reach = bbox_handle_reach(cx);
    (handle_within(cx, b, p, reach).is_none() && in_rotate_zone(b.rect, b.to_local(p), cx.tol(reach), cx.tol(ROTATE_ZONE)).is_some())
        .then(|| rotate_pivot(cx, b))
}

/// How far the corner of box `old` nearest `p` lies from the same corner of `new`: a press by it that also resized the box
/// turns the box there is now from as near its corner.
pub(crate) fn corner_travel(old: &OrientedBox, new: &OrientedBox, p: Point) -> Vec2 {
    let near = old.corners().into_iter().zip(new.corners()).min_by(|(a, _), (b, _)| a.distance(p).total_cmp(&b.distance(p)));
    near.map_or(Vec2::ZERO, |(from, to)| to - from)
}

/// The point a drag in the rotate zone of the selection's box `b` turns the selection about: the
/// center a single selected live shape was drawn about ([`vectorcraft_doc::LiveShape::center`],
/// where its center point is drawn), else the centre of `b`.
pub(crate) fn rotate_pivot(cx: &ToolContext, b: &OrientedBox) -> Point {
    single_shape_center(cx.doc, cx.selection).unwrap_or_else(|| b.center())
}

/// The levels a rotation by the bounding box snaps to: with Transform Each those of the key object, as each other
/// object turns about its own center, and then those of the whole selection, for a copy.
fn rotation_levels(cx: &ToolContext) -> (Option<LevelSnap>, Option<LevelSnap>) {
    let whole = LevelSnap::begin(cx, false);
    match transform_key(cx) {
        Some(key) => (by_key(cx, key, |cx| LevelSnap::begin(cx, false)), whole),
        None => (whole, None),
    }
}

/// The center a live rectangle, ellipse, polygon or star was drawn about
/// ([`vectorcraft_doc::LiveShape::center`]) when it is the only selected object, with no anchors
/// or ruler guides selected: the default point the rotate tools turn it about, where the canvas
/// shows the shape.
pub fn single_shape_center(doc: &vectorcraft_doc::Document, selection: &vectorcraft_doc::Selection) -> Option<Point> {
    let [id] = selection.objects.as_slice() else { return None };
    if !selection.anchors.is_empty() || !selection.guides.is_empty() {
        return None;
    }
    drawn_object(doc, *id)?.live_shape()?.center().filter(|c| c.x.is_finite() && c.y.is_finite())
}

/// The smallest reach (screen points, along each screen axis) from a bounding-box handle's centre
/// within which a Selection tool press takes the handle, however small the handle is drawn:
/// VectorCraft's own value.
const BOX_HANDLE_REACH: f64 = 5.0;

/// How far (screen points, along each screen axis) from a bounding-box handle's centre a Selection
/// tool press takes the handle: [`BOX_HANDLE_REACH`], or half the drawn handle square
/// ([`ToolContext::box_handle_side`]) when that is larger, so a press anywhere on the drawn handle
/// takes it. The rotate zone starts past it.
pub fn bbox_handle_reach(cx: &ToolContext) -> f64 {
    BOX_HANDLE_REACH.max(cx.box_handle_side() / 2.0)
}

/// A document offset `d` in screen points: across and down the window.
pub(crate) fn screen_offset(cx: &ToolContext, d: Vec2) -> (f64, f64) {
    match cx.screen {
        Some(s) if s.right.hypot2() > 0.0 && s.down.hypot2() > 0.0 => (d.dot(s.right) / s.right.hypot2(), d.dot(s.down) / s.down.hypot2()),
        _ => (d.x * cx.zoom, d.y * cx.zoom),
    }
}

/// How far a drag's label moves right and down on screen to clear the mark beside the crosshair.
const PAST_MARK_PX: f64 = 12.0;

/// Where the label beside `p` goes: [`PAST_MARK_PX`] right and down on screen, also in a turned view.
/// For a label that belongs to the pointer, `p` is where the pointer is, not the point that snapping
/// or Shift moved it to, so that the pointer and the mark beside its crosshair do not cover the label.
pub(crate) fn past_mark(cx: &ToolContext, p: Point) -> Point {
    match cx.screen {
        Some(s) if s.right.hypot2() > 0.0 && s.down.hypot2() > 0.0 => p + (s.right + s.down) * PAST_MARK_PX,
        _ => p + Vec2::new(cx.tol(PAST_MARK_PX), cx.tol(PAST_MARK_PX)),
    }
}

/// Where the label of box `r` goes: [`past_mark`] of the corner that shows farthest right and down on
/// screen, so the label stays outside the box in a turned view too. In a view that is not turned
/// that is the box's bottom-right corner. The view alone picks the corner, so the label keeps to it
/// while the box changes size, also where two corners show equally far, in a view turned 135°.
pub(crate) fn past_box(cx: &ToolContext, r: Rect) -> Point {
    /// How far right and down a side must lead, as a part of its screen length, to count: more than
    /// the rounding of a side that leads neither way.
    const LEADS: f64 = 1e-9;
    let leads = |side: Vec2| {
        let (x, y) = screen_offset(cx, side);
        (x + y) / x.hypot(y)
    };
    let x = if leads(Vec2::new(1.0, 0.0)) > LEADS { r.max_x() } else { r.min_x() };
    let y = if leads(Vec2::new(0.0, 1.0)) < -LEADS { r.min_y() } else { r.max_y() };
    past_mark(cx, Point::new(x, y))
}

/// The handle of box `b` whose centre is within `reach` screen points of `p` along each screen
/// axis. The canvas draws each handle as a square that stays square to the screen when the box or
/// the view is turned, so the reach is measured on the screen too.
pub(crate) fn handle_within(cx: &ToolContext, b: &OrientedBox, p: Point, reach: f64) -> Option<Handle> {
    Handle::ALL.into_iter().find(|h| {
        let (x, y) = screen_offset(cx, p - b.to_doc() * h.pos(b.rect));
        x.abs() <= reach && y.abs() <= reach
    })
}

/// The bounding-box handle or rotate zone under `p`.
fn box_hit(cx: &ToolContext, b: &OrientedBox, p: Point) -> Option<BoxHit> {
    let reach = bbox_handle_reach(cx);
    if let Some(h) = handle_within(cx, b, p, reach) {
        return Some(BoxHit::Handle(h));
    }
    in_rotate_zone(b.rect, b.to_local(p), cx.tol(reach), cx.tol(ROTATE_ZONE)).map(|_| BoxHit::Rotate)
}

/// A strip just outside each straight edge. The resize handle and the corner rotation zone
/// are tested first, so an edge drag never takes their existing targets.
fn shear_edge(cx: &ToolContext, b: &OrientedBox, p: Point, mods: Mods) -> Option<Handle> {
    if mods.cmd || mods.ctrl || mods.shift || mods.space || b.rect.is_zero_area() {
        return None;
    }
    shear_strip(cx, b, p).filter(|_| !over_raster_margin(cx, p))
}

/// Raster-effect margins keep ordinary art picking and marquee behavior.
fn over_raster_margin(cx: &ToolContext, p: Point) -> bool {
    let symbols = cx.doc.symbol_boxes();
    over_raster_margin_with(cx, p, |n| vectorcraft_effects::preview::visual_bounds(&symbols, n))
}

fn over_raster_margin_with(cx: &ToolContext, p: Point, mut measure: impl FnMut(&Node) -> Option<Rect>) -> bool {
    let symbols = cx.doc.symbol_boxes();
    // A Rasterize image that Transform effects place is over the pointer where they put it.
    let evaluate = |n: &Node| {
        let drawn = || vectorcraft_effects::drawn_container(Some(cx.doc), n);
        let placed = || placed_image_areas(&symbols, n);
        if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) { placed().or_else(drawn) } else { drawn().or_else(placed) }
    };
    over_raster_margin_with_evaluator(cx, p, &mut measure, evaluate)
}

fn over_raster_margin_with_evaluator(
    cx: &ToolContext,
    p: Point,
    mut measure: impl FnMut(&Node) -> Option<Rect>,
    mut evaluate: impl FnMut(&Node) -> Option<Node>,
) -> bool {
    let mut source = |n: &Node, item| raster_source(n, item, &mut measure);
    let place = || {
        let ids = measurement_ids(cx);
        let paths = cx.doc.index_paths(ids.iter().copied());
        let mut shown = drawn_document(cx.doc, ids);
        for path in paths.values() {
            if let Some(placed) = shown.node_at(path).and_then(placed_within)
                && let Some(node) = shown.to_mut().node_mut_at(path)
            {
                *node = placed;
            }
        }
        shown
    };
    let Some(mut st) = cx.preview_memo.and_then(|memo| memo.0.try_borrow_mut().ok()) else {
        return raster_margin_walk(cx, &place(), p, source, |n| evaluate(n).map(std::sync::Arc::new));
    };
    // Check the selection/revision key once per query, as with_object_bounds does.
    let (mut measured, mut evaluated) = (0, 0);
    let entry = PreviewMemo::current(&mut st, cx);
    let shown = entry.raster_doc.get_or_insert_with(|| match place() {
        std::borrow::Cow::Owned(doc) => Some(Box::new(doc)),
        std::borrow::Cow::Borrowed(_) => None,
    });
    let over = raster_margin_walk(
        cx,
        shown.as_deref().unwrap_or(cx.doc),
        p,
        |n, item| {
            *entry.raster_sources.entry((n as *const Node as usize, item)).or_insert_with(|| {
                measured += 1;
                source(n, item)
            })
        },
        |n| {
            entry
                .raster_art
                .entry(n as *const Node as usize)
                .or_insert_with(|| {
                    evaluated += 1;
                    evaluate(n).map(std::sync::Arc::new)
                })
                .clone()
        },
    );
    st.measurements += measured + evaluated;
    over
}

/// Measure one independent appearance source, keeping its geometry effects.
fn raster_source(n: &Node, item: Option<usize>, measure: &mut impl FnMut(&Node) -> Option<Rect>) -> Option<Rect> {
    if let Some(index) = item {
        let mut part = n.clone();
        part.appearance.items = vec![n.appearance.items[index].clone()];
        measure(&part)
    } else {
        measure(n)
    }
}

/// Qualify raster rectangles against painted path geometry. Hard shadows follow their offsets;
/// soft effects, brushed strokes, 3D effects, unevaluated live art and intrinsic contents retain conservative support bounds.
fn raster_coverage(
    cx: &ToolContext,
    n: &Node,
    p: Point,
    budget: &mut usize,
    evaluate: &mut dyn FnMut(&Node) -> Option<std::sync::Arc<Node>>,
) -> bool {
    use craft_geom::Shape;
    use vectorcraft_effects::RasterFx;
    if *budget == 0 {
        return true;
    }
    *budget -= 1;
    if !n.visible || n.opacity <= 0.0 {
        return false;
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled)
        && crate::xform::eyedropper::sample_mask_value(cx, mask, p).is_some_and(|v| v <= 0.0)
    {
        return false;
    }
    // These children describe source art, not the distorted, interpolated or repeated result.
    // Until that result is evaluated, its source silhouettes cannot establish a hole.
    if matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::Blend { .. } | NodeKind::Repeat(_)) {
        return true;
    }
    // Visual bounds project 3D faces, while geometry evaluation leaves 3D effects on the
    // source art. Its unprojected path cannot establish a hole in the painted result.
    let projects = |effects: &[vectorcraft_doc::Effect]| effects.iter().any(|e| e.visible && vectorcraft_effects::is_three_d(&e.id));
    if projects(&n.appearance.effects) || n.appearance.items.iter().any(|i| projects(i.effects())) {
        return true;
    }
    if vectorcraft_effects::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| vectorcraft_effects::has_geometry(i.effects())) {
        return match evaluate(n) {
            Some(art) => raster_coverage(cx, &art, p, budget, evaluate),
            None => true,
        };
    }
    fn stack(fx: &[RasterFx], p: Point, budget: &mut usize, source: &mut dyn FnMut(Point, &mut usize) -> bool) -> bool {
        let Some((last, rest)) = fx.split_last() else {
            return source(p, budget);
        };
        if *budget == 0 {
            return true;
        }
        *budget -= 1;
        match last {
            RasterFx::DropShadow { dx, dy, blur, opacity, .. } if *blur == 0.0 => {
                stack(rest, p, budget, source) || (*opacity > 0.0 && stack(rest, p - Vec2::new(*dx, *dy), budget, source))
            }
            // The broad phase has already restricted these effects to their support bounds.
            _ => true,
        }
    }
    let fx = vectorcraft_effects::raster_effects_of(&n.appearance.effects, n.id.0);
    stack(&fx, p, budget, &mut |p, budget| {
        if !matches!(n.kind, NodeKind::Compound { .. })
            && let Some(children) = n.children()
        {
            let clipped = !n.clips()
                || n.clipping_path().and_then(|c| vectorcraft_effects::clip_outline(c)).is_some_and(|(bp, rule)| {
                    let w = bp.winding(p);
                    match rule {
                        craft_geom::FillRule::NonZero => w != 0,
                        craft_geom::FillRule::EvenOdd => w % 2 != 0,
                    }
                });
            if clipped && children.iter().any(|c| raster_coverage(cx, c, p, budget, evaluate)) {
                return true;
            }
        }
        let Some(bp) = n.stroke_path() else {
            // Intrinsic content and container appearances need their existing conservative bounds.
            return n.children().is_none() || n.appearance.items.iter().any(|i| i.visible() && i.opacity() > 0.0 && !i.paint().is_none());
        };
        let rule = match &n.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
            _ => craft_geom::FillRule::NonZero,
        };
        n.appearance.items.iter().any(|item| {
            if !item.visible() || item.opacity() <= 0.0 || item.paint().is_none() {
                return false;
            }
            stack(&vectorcraft_effects::raster_effects_of(item.effects(), n.id.0), p, budget, &mut |p, _| match item {
                vectorcraft_doc::AppearanceItem::Fill(_) => {
                    let w = bp.winding(p);
                    match rule {
                        craft_geom::FillRule::NonZero => w != 0,
                        craft_geom::FillRule::EvenOdd => w % 2 != 0,
                    }
                }
                // Brush pieces can paint beyond the ordinary stroke. The broad phase still
                // limits their coverage to the source/effect bounds.
                vectorcraft_doc::AppearanceItem::Stroke(stroke) => stroke.brush.is_some() || painted_stroke_hit(stroke, &bp, rule, p, 0.0),
            })
        })
    })
}

fn raster_margin_walk(
    cx: &ToolContext,
    shown: &vectorcraft_doc::Document,
    p: Point,
    mut measure: impl FnMut(&Node, Option<usize>) -> Option<Rect>,
    mut evaluate: impl FnMut(&Node) -> Option<std::sync::Arc<Node>>,
) -> bool {
    fn add_region(regions: &mut Vec<Rect>, mut b: Rect) {
        let contains = |a: Rect, b: Rect| a.x0 <= b.x0 && a.y0 <= b.y0 && a.x1 >= b.x1 && a.y1 >= b.y1;
        let mut i = 0;
        while i < regions.len() {
            let r = regions[i];
            if contains(r, b) {
                return;
            }
            // A bounding box preserves the union only for containment or matching spans.
            let rectangular =
                (b.x0 == r.x0 && b.x1 == r.x1 && b.y0 <= r.y1 && r.y0 <= b.y1) || (b.y0 == r.y0 && b.y1 == r.y1 && b.x0 <= r.x1 && r.x0 <= b.x1);
            if contains(b, r) || rectangular {
                b = b.union(regions.swap_remove(i));
                i = 0;
            } else {
                i += 1;
            }
        }
        regions.push(b);
        // Repeated displaced shadows can double the regions. Beyond 32, conservatively use
        // their bounding box; blank corners may stop shearing at this complexity limit.
        if regions.len() > 32 {
            let bounds = regions.iter().copied().fold(b, |a, r| a.union(r));
            regions.clear();
            regions.push(bounds);
        }
    }

    fn spread(fx: &[vectorcraft_effects::RasterFx], mut regions: Vec<Rect>, ppi: f64) -> Vec<Rect> {
        use vectorcraft_effects::RasterFx;
        // Later shadows cast from the source plus earlier effects (Renderer::raster_fx).
        for fx in fx {
            let mut next = Vec::new();
            for b in regions {
                match fx {
                    RasterFx::DropShadow { dx, dy, blur, .. } => {
                        add_region(&mut next, b);
                        add_region(&mut next, (b + Vec2::new(*dx, *dy)).inflate(1.5 * blur, 1.5 * blur));
                    }
                    _ => add_region(&mut next, fx.at_document_ppi(ppi).spread(b, 72.0 / ppi)),
                }
            }
            regions = next;
        }
        regions
    }

    fn has_raster(n: &Node) -> bool {
        let raster = |effects: &[vectorcraft_doc::Effect]| effects.iter().any(|e| e.visible && vectorcraft_effects::is_raster(&e.id));
        raster(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| raster(i.effects()))
            || n.children().is_some_and(|children| children.iter().any(|child| has_raster(child)))
            || n.extras().mask.as_deref().is_some_and(|mask| has_raster(&mask.art))
    }

    fn walk(
        cx: &ToolContext,
        n: &Node,
        p: Point,
        need_source: bool,
        measure: &mut dyn FnMut(&Node, Option<usize>) -> Option<Rect>,
        evaluate: &mut dyn FnMut(&Node) -> Option<std::sync::Arc<Node>>,
    ) -> (Vec<Rect>, bool) {
        use vectorcraft_effects::RasterFx;

        // These states suppress the whole subtree. Empty group appearances still paint children.
        if !n.visible || n.opacity <= 0.0 {
            return (Vec::new(), false);
        }
        if !need_source && !has_raster(n) {
            return (Vec::new(), false);
        }
        // Node addresses distinguish evaluated copies that share ids but occupy different boxes.
        // The memo retains their root art and drops all measurements on a revision change.
        if (vectorcraft_effects::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| vectorcraft_effects::has_geometry(i.effects())))
            && let Some(art) = evaluate(n)
        {
            let (painted, over) = walk(cx, &art, p, need_source, measure, evaluate);
            // As for an object that no effect moves, only what is painted outside its own art is margin.
            let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
            let over = over && (container || !measure(n, None).is_some_and(|b| b.contains(p)));
            return (painted, over);
        }
        let effects = |e: &[vectorcraft_doc::Effect]| {
            vectorcraft_effects::raster_effects_of(e, n.id.0)
                .into_iter()
                .filter(|fx| {
                    !matches!(fx, RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } | RasterFx::InnerGlow { opacity, .. } if *opacity <= 0.0)
                })
                .collect::<Vec<_>>()
        };
        let own = effects(&n.appearance.effects);
        let items: Vec<_> = n
            .appearance
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.visible() && i.opacity() > 0.0 && !i.paint().is_none())
            .map(|(index, i)| (index, effects(i.effects())))
            .collect();
        let has_fx = !own.is_empty() || items.iter().any(|(_, fx)| !fx.is_empty());
        // Effect-free branches need bounds only when supplying an ancestor's raster source.
        // Containers supply their children's regions and their own painted appearance items,
        // never the aggregate box spanning the gaps between members.
        let container = n.children().is_some();
        // Paths render only their painted appearance items. Intrinsic contents such as images
        // and text can still render without object-level fill or stroke items.
        let paints_source = !items.is_empty() || !matches!(n.kind, NodeKind::Path { .. });
        let b = ((need_source || has_fx) && !container && paints_source).then(|| measure(n, None)).flatten();
        let mut painted = Vec::new();
        if let Some(b) = b {
            add_region(&mut painted, b);
        }
        let ppi = cx.doc.raster_ppi();
        // Each appearance item has an independent stack.
        for (index, fx) in &items {
            if (!fx.is_empty() || (container && (need_source || !own.is_empty())))
                && let Some(source) = measure(n, Some(*index))
            {
                for region in spread(fx, vec![source], ppi) {
                    add_region(&mut painted, region);
                }
            }
        }
        let mut over = false;
        let mut children = Vec::new();
        for child in n.children().into_iter().flatten() {
            let (regions, child_over) = walk(cx, child, p, need_source || !own.is_empty(), measure, evaluate);
            over |= child_over;
            for region in regions {
                add_region(&mut children, region);
            }
        }
        // The renderer's clip_of uses clip_outline (render/src/renderer/nodes.rs).
        // Clip the source before the outer stack can cast a shadow from hidden child effects.
        if n.clips() {
            let clip = n.clipping_path().and_then(|c| vectorcraft_effects::preview::clip_region_box(c));
            children = children.into_iter().filter_map(|b| clip.map(|clip| b.intersect(clip)).filter(|b| !b.is_zero_area())).collect();
        }
        for region in children {
            add_region(&mut painted, region);
        }
        // Outside a mask is black precisely when clip != invert (mask_value in render/src/blobs.rs).
        let mask =
            n.extras().mask.as_deref().filter(|m| !m.disabled && m.clip != m.invert).map(|mask| walk(cx, &mask.art, p, true, measure, evaluate).0);
        // A group's outer stack wraps rendered children, including their raster effects:
        // raster_fx in render/src/fx/renderer.rs and draw_content in render/src/renderer/nodes.rs.
        let mut painted = spread(&own, painted, ppi);
        // Opacity masks wrap the completed stack (draw_masked_arc in render/src/renderer/nodes.rs).
        // Restrict both outgoing sources and the hits inherited from masked descendants.
        if let Some(regions) = &mask {
            painted = painted.into_iter().flat_map(|b| regions.iter().map(move |mask| b.intersect(*mask))).filter(|b| !b.is_zero_area()).collect();
            over &= regions.iter().any(|b| b.contains(p));
        }
        // Ancestor clips still constrain the hit after this node's outer stack.
        over |= has_fx
            && !b.is_some_and(|b| b.contains(p))
            && vectorcraft_doc::hit::ancestor_clips_contain(cx.doc, n.id, p, cx.selection_hit_options())
            && painted.iter().any(|b| b.contains(p));
        (painted, over)
    }

    cx.selection.objects.iter().any(|id| {
        !vectorcraft_doc::hit::object_outline(cx.doc, *id, cx.selection_hit_options())
            && shown
                .node(*id)
                .is_some_and(|n| walk(cx, n, p, false, &mut measure, &mut evaluate).1 && raster_coverage(cx, n, p, &mut 4096, &mut evaluate))
    })
}

fn shear_strip(cx: &ToolContext, b: &OrientedBox, p: Point) -> Option<Handle> {
    let p = b.to_local(p);
    let r = b.rect;
    let inside_span = |at, min, max| min < at && at < max;
    let outside = |distance| distance > cx.tol(5.0) && distance <= cx.tol(12.0);
    if inside_span(p.x, r.x0, r.x1) {
        if outside(r.y0 - p.y) {
            return Some(Handle::Top);
        }
        if outside(p.y - r.y1) {
            return Some(Handle::Bottom);
        }
    }
    if inside_span(p.y, r.y0, r.y1) {
        if outside(r.x0 - p.x) {
            return Some(Handle::Left);
        }
        if outside(p.x - r.x1) {
            return Some(Handle::Right);
        }
    }
    None
}

/// Whether the current selection's bounding-box handle is under `p`, using the same geometry as
/// the Selection tool's press handling.
pub fn bbox_handle_at(cx: &ToolContext, p: Point) -> bool {
    shown_transform_box(cx).is_some_and(|b| matches!(box_hit(cx, &b, p), Some(BoxHit::Handle(_))))
}

/// Where the shown bounding box's handles are, in document points: the places [`bbox_handle_at`] answers around.
pub fn bbox_handle_points(cx: &ToolContext) -> Vec<Point> {
    shown_transform_box(cx).map(|b| crate::bbox::Handle::ALL.map(|h| b.to_doc() * h.pos(b.rect)).to_vec()).unwrap_or_default()
}

/// How near (screen points) the pointer must come to an object's centre or anchor for Smart Guides
/// to label it while hovering.
const HOVER_REACH: f64 = 6.0;

/// How many anchors [`anchor_near`] looks at in one object, at most.
const ANCHOR_BUDGET: usize = 20_000;

/// The anchor of `n` nearest `p` within `reach`: of a path or of type on a path, or of the
/// visible paths inside a group, a clip group or a compound path, at any depth (#11235). Guides
/// and a Shaper Group's original shapes do not count, and neither does the object `skip` (one
/// already searched). Looks at no more than `budget` anchors, and takes each anchor it looks at
/// off `budget`.
fn anchor_near(n: &vectorcraft_doc::Node, p: Point, reach: f64, budget: &mut usize, skip: Option<NodeId>) -> Option<Point> {
    anchor_near_where(n, p, reach, budget, skip, |_, _| true)
}

fn anchor_near_where(
    n: &vectorcraft_doc::Node,
    p: Point,
    reach: f64,
    budget: &mut usize,
    skip: Option<NodeId>,
    mut accepts: impl FnMut(NodeId, Point) -> bool,
) -> Option<Point> {
    use vectorcraft_doc::NodeKind;
    let mut best: Option<(Point, f64)> = None;
    let mut nearest_squared = None;
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if *budget == 0 {
            break;
        }
        if Some(n.id) == skip {
            continue;
        }
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
                let shown = children.get(usize::from(n.extras().shaper.is_some())..).unwrap_or_default();
                stack.extend(shown.iter().rev().filter(|c| c.visible).map(|c| &**c));
            }
            NodeKind::Path { guide: true, .. } => {}
            _ => {
                let Some(path) = n.anchor_path() else { continue };
                for sp in &path.subpaths {
                    for a in sp.anchors.iter().take(*budget) {
                        *budget -= 1;
                        let squared = (a.p - p).hypot2();
                        if squared.is_nan() || nearest_squared.is_some_and(|nearest| squared >= nearest) {
                            continue;
                        }
                        // Only closer squared distances need a square root. Compare the rounded
                        // distance to preserve the inclusive reach and keep the first anchor on a tie.
                        let distance = squared.sqrt();
                        if distance <= reach && best.is_none_or(|(_, previous)| distance < previous) && accepts(n.id, a.p) {
                            nearest_squared = Some(squared);
                            best = Some((a.p, distance));
                        }
                    }
                }
            }
        }
    }
    best.map(|(point, _)| point)
}

/// Where a press at `p` holds the object it hit (`h`) for a move: the nearest point of the path
/// hit, when the press is on its stroke or outline or within [`HOVER_REACH`] of it, else `p`
/// ([`hold_on_path`]). That point snaps, so the path itself lands on a ruler guide (#3701).
pub(crate) fn hold_point(cx: &ToolContext, h: &Hit, p: Point) -> Point {
    held_on_path(cx, h, p).unwrap_or(p)
}

/// [`hold_point`]'s point of the path hit, None when the press holds no point of it.
pub(crate) fn held_on_path(cx: &ToolContext, h: &Hit, p: Point) -> Option<Point> {
    let reach = if matches!(h.kind, HitKind::Stroke | HitKind::Outline) { f64::INFINITY } else { cx.tol(HOVER_REACH) };
    let pd = cx.doc.node(h.leaf).and_then(|n| n.path_data())?;
    // The path as stored, and the point back where the path is drawn, for a key its blend moves.
    hold_on_path(pd, crate::direct::to_stored(cx, h.leaf) * p, reach).map(|q| drawn_transform(cx.doc, h.leaf) * q)
}

/// Does a press at `p` hold the same object's shown centre point ([`hit_center`]), in the same place, on the art `shown`
/// and on the art there is `now`?
pub(crate) fn center_still_held(shown: &ToolContext, now: &ToolContext, p: Point) -> bool {
    let held = |cx: &ToolContext| hit_center(cx, p, cx.point_tol());
    held(shown).zip(held(now)).is_some_and(|((was, a), (is, b))| was == is && a.distance(b) <= now.tol(0.01))
}

/// Does a press at `p` hold the same point of the same path's stroke, outline or edge ([`held_on_path`]) on the art
/// `shown` and on the art there is `now`?
pub(crate) fn edge_still_held(shown: &ToolContext, now: &ToolContext, p: Point) -> bool {
    let held = |cx: &ToolContext| {
        let h = hit_test(cx.doc, p, cx.selection_hit_options())?;
        Some((h.leaf, held_on_path(cx, &h, p)?))
    };
    held(shown).zip(held(now)).is_some_and(|((was, a), (is, b))| was == is && a.distance(b) <= now.tol(0.01))
}

/// While an opacity mask or a pattern is edited, a Shaper double-click selects a Shaper Group's
/// original shape without isolating the group's original shapes. A press at `p` on a selected
/// original shape holds it for a move: the hit inside its Shaper Group's original shapes, and that
/// container. Each selected original shape's Shaper Group is checked, front to back, and an object
/// in front of that group at `p` keeps the press. None otherwise.
fn selected_source_hit(cx: &ToolContext, p: Point) -> Option<(Hit, NodeId)> {
    if cx.doc.mask_edit.is_none() && cx.doc.pattern_edit.is_none() {
        return None;
    }
    let is_sources = |g: &NodeId| cx.doc.node(*g).is_some_and(|n| n.name.as_deref() == Some(vectorcraft_doc::shaper::SOURCES));
    let mut containers = cx.doc.paint_order(cx.selection.objects.iter().filter_map(|id| cx.doc.parent_of(*id)).filter(is_sources));
    containers.dedup();
    let front = hit_under(cx, p);
    containers.into_iter().rev().find_map(|sources| {
        let group = cx.doc.parent_of(sources)?;
        if let Some(f) = &front
            && f.leaf != group
            && !f.ancestry.contains(&group)
            && cx.doc.paint_order([group, f.leaf]).last() == Some(&f.leaf)
        {
            return None;
        }
        let h = hit_test(cx.doc, p, vectorcraft_doc::hit::HitOptions { scope: Some(sources), ..cx.selection_hit_options() })?;
        cx.selection.contains(h.top_object(Some(sources))).then_some((h, sources))
    })
}

impl SelectionTool {
    fn drag_threshold(cx: &ToolContext) -> f64 {
        cx.tol(3.0)
    }

    /// Whether a marquee of size `r` is small enough that its release counts as a click.
    fn within_click(cx: &ToolContext, r: Rect) -> bool {
        r.width() < Self::drag_threshold(cx) && r.height() < Self::drag_threshold(cx)
    }

    /// The anchor of an object near `p` (the one under the pointer, else a selected one when a
    /// press would keep the selection), or with Smart Guides on its centre, and its label,
    /// "anchor" or "center", as Illustrator shows them while hovering with Smart Guides (#812). A
    /// press there grabs the object by that point, so with Smart Guides or View → Snap to Point
    /// that point is the one that snaps (#1274).
    fn hover_point(cx: &ToolContext, p: Point) -> HoverPoint {
        Self::hover_points(cx, p).0
    }

    /// The point and label to show while the pointer moves. With Select Inside Unfilled Shapes off,
    /// this can include the center of an unfilled shape: a press there takes the shape only when it
    /// shows its center point ([`unselected_center_at`]).
    fn hover_label_point(cx: &ToolContext, p: Point) -> HoverPoint {
        Self::hover_points(cx, p).1
    }

    /// Measure the press target and display label together so their hit walk and bounds are shared.
    fn hover_points(cx: &ToolContext, p: Point) -> HoverPoints {
        if !cx.smart_guides && !cx.snap_to_point {
            return (None, None);
        }
        let reach = cx.tol(HOVER_REACH);
        let Some(memo) = cx.preview_memo else {
            return Self::measure_hover_point(cx, p, reach);
        };
        let opt = cx.selection_hit_options();
        let key = HoverPointKey {
            at: p,
            reach,
            pick_tol: opt.tol,
            point_tol: cx.point_tol(),
            scope: opt.scope,
            outline: opt.outline,
            path_only: opt.path_only,
            painted_live_art_only: opt.painted_live_art_only,
            type_path_only: opt.type_path_only,
            unfilled_interiors: opt.unfilled_interiors,
            skip_guides: opt.skip_guides,
            smart_guides: cx.smart_guides,
        };
        if let Ok(mut state) = memo.0.try_borrow_mut()
            && let Some(kept) = &PreviewMemo::current(&mut state, cx).hover_point
            && kept.key == key
        {
            return kept.points;
        }
        let outside = outside_inputs();
        let points = Self::measure_hover_point(cx, p, reach);
        if let Ok(mut state) = memo.0.try_borrow_mut() {
            let entry = PreviewMemo::current(&mut state, cx);
            if entry.outside == outside {
                entry.hover_point = Some(MeasuredHoverPoint { key, points });
            }
        }
        points
    }

    /// Find the press target and optional display-only unfilled center when relevant state changed.
    fn measure_hover_point(cx: &ToolContext, p: Point, reach: f64) -> HoverPoints {
        #[cfg(test)]
        tests::HOVER_POINTS_MEASURED.with(|count| count.set(count.get() + 1));
        let options = cx.selection_hit_options();
        let probe_unfilled = cx.smart_guides && !options.unfilled_interiors && !options.path_only && !options.outline;
        // The hit and the object that a press at `p` moves, found as the press finds them: a
        // selected Shaper original shape while a mask or a pattern is edited
        // ([`selected_source_hit`]), else the art under `p`.
        let (hit, scope, interior_only) = match selected_source_hit(cx, p) {
            Some((h, sources)) => (Some(h), Some(sources), false),
            None if probe_unfilled => {
                let options = HitOptions { unfilled_interiors: true, ..options };
                let (hit, interior_only) = selection_hit(cx.preview_memo, cx.doc, cx.revision, p, options, true);
                (hit, cx.isolation, interior_only)
            }
            None => (hit_under(cx, p), cx.isolation, false),
        };
        let label_only_center = if interior_only { hit.as_ref().map(|h| h.top_object(scope)) } else { None };
        let hit = if interior_only { None } else { hit };
        let under = hit.as_ref().map(|h| h.top_object(scope));
        // The anchor of `n` (object `id`) near `p`: the hit path's first, when it is inside `id`,
        // then any of the other paths `id` holds.
        let anchor_of = |id: NodeId, n: &vectorcraft_doc::Node| {
            let mut budget = ANCHOR_BUDGET;
            let leaf = hit.as_ref().filter(|h| h.leaf != id && h.ancestry.contains(&id)).and_then(|h| cx.doc.node(h.leaf));
            // A key its blend moves is measured as stored, and its anchor is where it is drawn.
            let mut drawn_near = |n: &vectorcraft_doc::Node, skip| {
                let at = crate::direct::to_stored(cx, n.id) * p;
                anchor_near(n, at, reach, &mut budget, skip).map(|q| drawn_transform(cx.doc, n.id) * q)
            };
            leaf.and_then(|l| drawn_near(l, None)).or_else(|| drawn_near(n, leaf.map(|l| l.id)))
        };
        // A press on an unselected object selects it alone: the selected ones stay behind. A press
        // on selected art inside it keeps the selection, and that art is the object grabbed.
        let kept = hit.as_ref().zip(under).and_then(|(h, u)| selected_under(cx, h, u));
        let under = kept.or(under);
        let selected = if hit.is_none() || kept.is_some() { &cx.selection.objects[..] } else { &[] };
        // Inside unfilled art, label the center a press would select before considering centers
        // within the wider hover reach.
        let shown_center =
            label_only_center.and_then(|_| unselected_center_with_fallback(cx, p, cx.point_tol(), reach, false)).map(|(_, c)| (c, "center"));
        with_object_bounds(cx, |bounds| {
            let point = under.into_iter().chain(selected.iter().copied()).find_map(|id| {
                let n = cx.doc.node(id)?;
                let anchor = anchor_of(id, n);
                anchor.map(|q| (q, "anchor")).or_else(|| {
                    if !cx.smart_guides {
                        return None;
                    }
                    let c = bounds(id)?.center();
                    (c.distance(p) <= reach).then_some((c, "center"))
                })
            });
            let label = point.or(shown_center).or_else(|| {
                // Otherwise the middle of the topmost object's bounds, unless that object shows
                // its center point elsewhere.
                label_only_center.and_then(|id| {
                    if shown_center_of(cx, id, &cx.doc.node_boxes(), &cx.doc.editable()).is_some() {
                        return None;
                    }
                    let center = bounds(id)?.center();
                    (center.distance(p) <= reach).then_some((center, "center"))
                })
            });
            (point, label)
        })
    }

    /// Labels also reach an anchor just outside its path, including a path with only one point.
    /// The session's [`PreviewMemo`] keeps which anchors are covered, so moves over the same area
    /// test each anchor for covering art once while the document and the hit-test options stay as
    /// they are.
    fn nearby_guide_anchor(cx: &ToolContext, p: Point) -> HoverPoint {
        if !cx.smart_guides || !cx.anchor_path_labels {
            return None;
        }
        let reach = cx.tol(HOVER_REACH);
        let opt = cx.selection_hit_options();
        let boxes = source_anchor_boxes(cx);
        let mut nearby =
            boxes.iter().rev().filter(|(_, b)| p.x >= b.x0 - reach && p.x <= b.x1 + reach && p.y >= b.y0 - reach && p.y <= b.y1 + reach).peekable();
        nearby.peek()?;
        let editable = cx.doc.editable();
        let mut budget = ANCHOR_BUDGET;
        let mut visibility = vectorcraft_doc::hit::SourceAnchorVisibility::new(cx.doc, opt, ANCHOR_BUDGET);
        let cover = vectorcraft_doc::hit::HitOptions { hide_templates: cx.hide_templates, ..opt };
        let outside = outside_inputs();
        let mut coverage = cx
            .preview_memo
            .and_then(|memo| PreviewMemo::current(&mut *memo.0.try_borrow_mut().ok()?, cx).anchor_coverage.take())
            .filter(|kept| kept.options == cover && kept.images == vectorcraft_doc::hit::image_decodes_revision())
            .unwrap_or_else(|| AnchorCoverage::new(cover));
        let mut found = None;
        for &(id, _) in nearby {
            if budget == 0 {
                break;
            }
            let Some(node) = cx.doc.node(id).filter(|_| editable(id)) else { continue };
            let anchor = anchor_near_where(node, p, reach, &mut budget, None, |owner, anchor| {
                visibility.shows(owner, anchor)
                    && coverage.uncovered(owner, anchor, || {
                        #[cfg(test)]
                        tests::COVERING_ART_TESTS.with(|count| count.set(count.get() + 1));
                        vectorcraft_doc::hit::hit_test_covering_art(cx.doc, anchor, cover)
                            .is_none_or(|h| !crate::direct::above(cx, anchor, h.leaf, owner))
                    })
            });
            if let Some(anchor) = anchor {
                found = Some((anchor, "anchor"));
                break;
            }
        }
        if let Some(Ok(mut state)) = cx.preview_memo.map(|memo| memo.0.try_borrow_mut()) {
            let entry = PreviewMemo::current(&mut state, cx);
            if entry.outside == outside {
                entry.anchor_coverage = Some(coverage);
            }
        }
        found
    }

    /// The point a press `ev` grabs the selection by ([`Self::hover_point`]), and whether it is an
    /// anchor. Nothing for other pointer events.
    fn grabbed_at(cx: &ToolContext, ev: &PointerEvent) -> (Option<Point>, bool) {
        match ev.kind {
            PointerKind::Down => Self::hover_point(cx, ev.pos).map_or((None, false), |(q, label)| (Some(q), label == "anchor")),
            _ => (None, false),
        }
    }

    /// On a press, notes the text the pointer is loaded with ([`Self::loaded_at_press`]); a
    /// release clears it.
    fn note_loaded_at_press(&mut self, kind: PointerKind) {
        match kind {
            PointerKind::Down => {
                self.loaded_at_press = match self.state {
                    State::Loaded(text) => Some(text.unpressed()),
                    _ => None,
                }
            }
            PointerKind::Up => self.loaded_at_press = None,
            _ => {}
        }
    }

    /// The document changed after a press on a box edge or a Mockup's handle and before its drag
    /// began, so what the press kept of the art is out of date.
    fn press_is_stale(&self, cx: &ToolContext) -> bool {
        match &self.state {
            State::Shearing { revision, .. } => self.last_box_pos.is_none() && *revision != cx.revision,
            State::Mockup(d) => d.stale(cx),
            _ => false,
        }
    }

    /// Each press, whatever takes it, starts with no Select Behind of its own, and the double-click
    /// that follows one comes where that press is released, with the document as the release left
    /// it, before the pointer moves away; a press that drags or is released away is not a click
    /// ([`Self::pressed_behind`]).
    fn note_pressed_behind(&mut self, cx: &ToolContext, ev: &PointerEvent) {
        match ev.kind {
            PointerKind::Down => self.pressed_behind = None,
            PointerKind::Move | PointerKind::Drag => {
                if self.pressed_behind.is_some_and(|(at, _)| at.distance(ev.pos) > cx.tol(1.0)) {
                    self.pressed_behind = None;
                }
            }
            PointerKind::Up => {
                self.pressed_behind = self.pressed_behind.filter(|(at, _)| at.distance(ev.pos) <= cx.tol(1.0)).map(|_| (ev.pos, Some(cx.revision)));
            }
            _ => {}
        }
    }

    /// Notes where a press or a drag last held the pointer, and says whether a release lands
    /// somewhere else.
    fn note_held_at(&mut self, ev: &PointerEvent) -> bool {
        let released_away = ev.kind == PointerKind::Up && self.held_at != Some(ev.pos);
        if matches!(ev.kind, PointerKind::Down | PointerKind::Drag) {
            self.held_at = Some(ev.pos);
        }
        released_away
    }
}

impl Tool for SelectionTool {
    fn id(&self) -> &'static str {
        "selection"
    }

    fn busy(&self) -> bool {
        !matches!(self.state, State::Idle) || self.guide.busy()
    }

    fn holds_loaded_text(&self) -> bool {
        matches!(self.state, State::Loaded(text) if !text.pressed()) && !self.guide.busy()
    }

    /// Text loaded from a port drops when its source type is gone, locked or hidden.
    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        if matches!(self.state, State::Loaded(text) if !text.has_source(cx)) {
            self.state = State::Idle;
        }
        vec![]
    }

    fn keeps_cmd_press(&self, cx: &ToolContext, p: Point, mods: Mods) -> bool {
        pattern_link_press(cx, p, mods)
    }

    fn edits_on_release(&self) -> bool {
        !matches!(self.state, State::Marquee { .. })
    }

    /// The session sets `lentByCmd` on the tool Cmd/Ctrl lends for one gesture ([`PressCmd`]).
    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "lentByCmd" {
            self.cmd.lent = value.as_bool().unwrap_or(false);
        }
    }

    /// E during a marquee drag switches the marquee between the objects it touches and only the
    /// objects inside it. Escape during a drag (a move or an Alt-drag copy, a bounding-box scale or
    /// rotation, a marquee, a corner widget, a pie widget, a polygon's side widget, a blend widget, the Rotate All, Space, Move All or Select/Move widget, the brackets of type on a path,
    /// a ruler guide) cancels it: what it changed goes back, no copy
    /// is left, and the tool waits for the next press. With the pointer loaded with text, Escape
    /// drops the text.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        // Up and Down while a corner widget is pressed: the corners' kind (#2898).
        if let (ToolKey::Up | ToolKey::Down, State::Corner(c)) = (key, &mut self.state) {
            return c.step_kind(key == ToolKey::Up);
        }
        // The arrows while a blend widget is pressed: its value, by one (Shift: ten).
        if let (ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right, State::BlendWidget(d)) = (key, &mut self.state) {
            return d.step(cx, matches!(key, ToolKey::Up | ToolKey::Right), mods.shift);
        }
        // The arrows while a Mockup's handle is pressed: its place, by one pixel (Shift: ten).
        if let State::Mockup(d) = &mut self.state {
            match key {
                ToolKey::Left => return d.step(cx, (-1.0, 0.0), mods.shift),
                ToolKey::Right => return d.step(cx, (1.0, 0.0), mods.shift),
                ToolKey::Up => return d.step(cx, (0.0, -1.0), mods.shift),
                ToolKey::Down => return d.step(cx, (0.0, 1.0), mods.shift),
                _ => {}
            }
        }
        if key == ToolKey::Letter('e')
            && let State::Marquee { enclosed, .. } = &mut self.state
        {
            *enclosed = !*enclosed;
            return vec![];
        }
        if key == ToolKey::Escape
            && matches!(self.state, State::Sides(_))
            && let State::Sides(d) = std::mem::take(&mut self.state)
        {
            return d.cancel();
        }

        if key == ToolKey::Escape && matches!(self.state, State::Loaded(_)) {
            self.state = State::Idle;
            return vec![];
        }
        if key == ToolKey::Escape && !matches!(self.state, State::Idle) {
            let pending_shear = matches!(self.state, State::Shearing { .. }) && self.last_box_pos.is_none();
            self.state = State::Idle;
            self.measure = None;
            self.guides.clear();
            (self.rotation_edges, self.rotation_level) = (None, None);
            (self.targets, self.moving, self.snapped) = (None, None, false);
            return if pending_shear { vec![] } else { vec![Action::Cancel] };
        }
        if key == ToolKey::Escape { self.guide.cancel() } else { vec![] }
    }

    /// A dropped press is canceled as by Escape, so a dropped press on a port loads no text. With
    /// the pointer loaded with text, the press threads nothing and the text stays loaded for the
    /// next click, a press on the port that loaded it included.
    fn drop_press(&mut self, cx: &ToolContext) -> Vec<Action> {
        let loaded = self.loaded_at_press.take();
        let placing = matches!(self.state, State::Loaded(text) if text.pressed());
        let out = if placing { vec![] } else { self.key(cx, ToolKey::Escape, Mods::default()) };
        if let Some(text) = loaded {
            self.state = State::Loaded(text);
        }
        out
    }

    /// Switching tools during a drag of a widget (a blend, corner, pie or side widget, an Objects on
    /// Path widget or a bracket of type on a path) cancels it, as Escape does: its value goes back.
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        match std::mem::take(&mut self.state) {
            State::BlendWidget(d) if d.adjusting() => vec![Action::Cancel],
            State::Mockup(d) if d.adjusting() => vec![Action::Cancel],
            State::Corner(c) if c.adjusting() => vec![Action::Cancel],
            State::Pie(d) if d.adjusting() => vec![Action::Cancel],
            State::RotateAll(d) if d.adjusting() => vec![Action::Cancel],
            State::Space(d) if d.adjusting() => vec![Action::Cancel],
            State::MoveAll(d) if d.adjusting() => vec![Action::Cancel],
            State::Member(d) if d.adjusting() => vec![Action::Cancel],
            State::Bracket(b) if b.adjusting() => vec![Action::Cancel],
            State::Sides(d) => d.cancel(),
            State::BlendWidget(_)
            | State::Mockup(_)
            | State::Corner(_)
            | State::Pie(_)
            | State::RotateAll(_)
            | State::Space(_)
            | State::MoveAll(_)
            | State::Member(_)
            | State::Bracket(_) => vec![],
            other => {
                self.state = other;
                vec![]
            }
        }
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        match self.state {
            State::Marquee { .. } => key == ToolKey::Letter('e'),
            State::Corner(_) => matches!(key, ToolKey::Up | ToolKey::Down),
            State::BlendWidget(_) | State::Mockup(_) => matches!(key, ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right),
            State::Loaded(_) => key == ToolKey::Escape,
            _ => false,
        }
    }

    /// The pointer hovers nothing for the tool: its Smart Guides label and its Distance Guides go.
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
        self.distance = None;
        self.alt_hover = false;
        self.bracket_hover = None;
    }

    fn wants_rehover(&self) -> bool {
        self.alt_hover
    }

    fn resizing(&self) -> bool {
        matches!(self.state, State::Scaling { .. })
    }

    fn moving(&self) -> bool {
        matches!(self.state, State::Moving { began: true, .. })
    }

    fn readout(&self, _cx: &ToolContext) -> Option<crate::Readout> {
        self.moved.filter(|_| self.moving()).map(crate::Readout::drag)
    }

    fn transforming(&self) -> bool {
        match &self.state {
            State::Moving { began: true, .. } | State::Scaling { .. } | State::Rotating { .. } | State::Shearing { .. } => true,
            State::Corner(c) => c.adjusting(),
            State::Pie(d) => d.adjusting(),
            State::Sides(d) => d.adjusting(),
            State::BlendWidget(d) => d.adjusting(),
            State::Mockup(d) => d.adjusting(),
            State::RotateAll(d) => d.adjusting(),
            State::Space(d) => d.adjusting(),
            State::MoveAll(d) => d.adjusting(),
            State::Member(d) => d.adjusting(),
            State::Bracket(b) => b.adjusting(),

            _ => false,
        }
    }

    /// A press lent to another tool is not a Select Behind press of this tool.
    fn press_elsewhere(&mut self) {
        self.pressed_behind = None;
    }

    fn pointer_cmd_released(&mut self) {
        self.cmd.release();
    }

    fn press_shown(&mut self, shown: &ToolContext, now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let out = self.pointer(shown, ev);
        self.settle_press(shown, now, ev, &out);
        out
    }

    /// A press takes the selection's widgets, a ruler guide, a selected object's centre point or
    /// the art; the drags then move, scale, rotate, shear, marquee or drag what it took.
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        // An external edit can change the box before this press has begun an interaction.
        // Drop the whole pending gesture, including release-only drags, without canceling edits.
        if matches!(ev.kind, PointerKind::Drag | PointerKind::Up) && self.press_is_stale(cx) {
            self.state = State::Idle;
            return vec![];
        }
        self.cmd.note(ev);
        self.note_loaded_at_press(ev.kind);
        self.note_pressed_behind(cx, ev);
        let released_away = self.note_held_at(ev);
        let hovering = ev.kind == PointerKind::Move && matches!(self.state, State::Idle);
        self.bracket_hover = hovering.then_some(ev.pos);
        self.alt_hover = hovering && ev.mods.alt;
        self.distance = hovering.then(|| distance_target(cx, ev.pos, ev.mods)).flatten();
        if let State::Loaded(text) = self.state {
            let (text, out) = text.pointer(cx, ev);
            self.state = text.map_or(State::Idle, State::Loaded);
            if let Some(out) = out {
                return out;
            }
        }
        if let Some(out) = self.guide.pointer(cx, ev) {
            return out;
        }
        let on_path_widget = matches!(self.state, State::RotateAll(_) | State::Space(_) | State::MoveAll(_) | State::Member(_));
        let p = if on_path_widget && ev.kind != PointerKind::Down { ev.pos + self.path_widget_offset } else { ev.pos };
        let m = ev.mods;
        self.hover = None;
        if matches!(ev.kind, PointerKind::Move) && matches!(self.state, State::Idle) {
            self.hover = Self::hover_point(cx, p).or_else(|| Self::nearby_guide_anchor(cx, p)).or_else(|| Self::hover_label_point(cx, p));
        }
        match (ev.kind, self.state.clone()) {
            (PointerKind::DoubleClick, _) => self.double_click(cx, p, m),
            (PointerKind::Down, _) => {
                if let Some(out) = self.press_widgets(cx, ev, p) {
                    return out;
                }
                // 2. Ruler guides (over the art, as they are drawn).
                if let Some(out) = self.guide.press(cx, ev) {
                    self.state = State::Idle;
                    return out;
                }
                if let Some(out) = self.press_shear_edge(cx, ev) {
                    return out;
                }
                self.press_art(cx, ev)
            }
            (PointerKind::Drag, State::Moving { start, press, hold, grip, began, exclude, .. }) => {
                self.drag_moving(cx, p, m, PatternMode::of(ev), (start, press, hold, grip, began), exclude)
            }
            (PointerKind::Drag, State::Scaling { handle, bx, offset, areas }) => {
                self.last_pattern_mode = PatternMode::of(ev);
                self.last_box_pos = Some(p);
                // Scale in the box's own frame: along the objects' axes when it is rotated.
                let mut a = scale_for_drag(bx.rect, handle, bx.to_local(p + offset), m.shift, m.alt);
                self.guides.clear();
                if !self.cmd.suspends_snapping(m)
                    && let Some(t) = &self.targets
                {
                    (a, self.guides) = t.snap_scale(cx, &bx, handle, a, m.shift, m.alt);
                }
                let nr = a.transform_rect_bbox(bx.rect);
                let (w, h) = bx.shown_size(nr);
                self.measure = cx.transform_tools_guides.then(|| (p, cx.size_label(w, h)));
                // With Use Preview Bounds the box is the visual box, whose margins around the art
                // (strokes, geometry effects) scale with it or stay. `object.setBounds` then gives the
                // visual box the dragged size and keeps its opposite handle (with Alt, its center)
                // where it is. A drag that flips the box scales by the matrix.
                let [sx, _, _, sy, _, _] = a.as_coeffs();
                let (cmd, mut params) = if !ev.backquote && cx.preview_bounds && cx.selection.anchors.is_empty() && sx > 0.0 && sy > 0.0 {
                    let reference = if m.alt { 4 } else { handle.opposite().reference() };
                    let params = self.each.map_or_else(|| box_size_params(cx, nr, reference), |each| each.size_params(cx, nr, reference));
                    ("object.setBounds", params)
                } else {
                    let matrix = self.box_matrix(bx.conjugate(a), handle, m.alt);
                    ("object.transform", json!({ "matrix": matrix_json(matrix), "copy": false }))
                };
                if self.transforms_each(false) {
                    mark_each(&mut params);
                }
                if areas {
                    params["typeAreas"] = json!(true);
                }
                self.last_pattern_mode.apply(&mut params);
                vec![Action::Preview(cmd.into(), transform_on_canvas(cx, params))]
            }
            (PointerKind::Drag, State::Rotating { center, start, offset }) => {
                let to = p + offset;
                self.last_pattern_mode = PatternMode::of(ev);
                self.last_box_pos = Some(p);
                let copy = cx.drag_copies(m.alt, self.last_box_alt);
                self.last_box_alt = copy;
                let suspended = self.cmd.suspends_snapping(m);
                let ticks = if suspended { TickSnap::NONE } else { TickSnap::rotation(cx) };
                // A backquote drag turns only pattern tiles, which have no anchors to level.
                let levels = if copy && self.each.is_some() { &self.copy_level } else { &self.rotation_level };
                let level = levels.as_ref().filter(|_| !suspended && !ev.backquote);
                let (a, deg) = rotate_for_drag_ticked(center, start, to, cx.shift_turn(m.shift), ticks, level.and_then(|l| l.at(cx)));
                self.measure = cx.transform_tools_guides.then(|| (p, format!("{:.1}°", -deg)));
                self.guides = rotation_ticks(cx, center, start, to, cx.rotation_tick_step);
                // The selection as one turns as far, about its own pivot.
                let whole = self.each.filter(|_| !self.transforms_each(copy));
                let (a, pivot) = whole.map_or((a, center), |each| (each.turned_whole(a), each.pivot()));
                self.guides.extend(level.map(|l| l.overlays(cx, pivot, deg)).unwrap_or_default());
                let edges = self.rotation_edges.as_mut().filter(|_| !ev.backquote).and_then(|edges| edges.overlays(cx, a, copy));
                self.guides.extend(edges.into_iter().flatten());
                // Alt rotates a copy, which follows Draw Behind as an Alt-drag move's copy does.
                let mut params = json!({ "matrix": matrix_json(a), "copy": copy });
                if self.transforms_each(copy) {
                    mark_each(&mut params);
                }
                if copy {
                    params["drawBehind"] = json!(true);
                }
                self.last_pattern_mode.apply(&mut params);
                vec![Action::Preview("object.transform".into(), transform_on_canvas(cx, params))]
            }
            (PointerKind::Drag, State::Shearing { handle, bx, start, press, .. }) => {
                if self.last_box_pos.is_none() && p.distance(press.pos) < Self::drag_threshold(cx) {
                    return vec![];
                }
                let mut out = vec![];
                if self.last_box_pos.is_none() {
                    // A pending press owns no preview. Leave another interaction intact.
                    if cx.interaction_doc.is_some() {
                        return out;
                    }
                    out.push(Action::Begin("Shear".into()));
                }
                self.last_pattern_mode = PatternMode::of(ev);
                self.last_box_alt = m.alt;
                let delta = bx.to_local(p) - start;
                self.last_box_pos = Some(p);
                let a = shear_for_side(bx.rect, handle, delta, m.alt);
                self.measure = cx.transform_tools_guides.then(|| (p, format!("{:.1}°", shear_angle(handle, a))));
                let mut params = json!({"matrix": matrix_json(self.box_matrix(bx.conjugate(a), handle, m.alt)), "copy": false});
                if self.transforms_each(false) {
                    mark_each(&mut params);
                }
                // The committed shear keeps the boxes' angles (a shear slants the axes).
                params["keepBoxAngle"] = json!(true);
                self.last_pattern_mode.apply(&mut params);
                out.push(Action::Preview("object.transform".into(), transform_on_canvas(cx, params)));
                out
            }
            (PointerKind::Drag, State::Marquee { start, toggle, enclosed, directional_inside, dragged, .. }) => {
                self.state = State::Marquee {
                    start,
                    cur: p,
                    toggle,
                    enclosed,
                    directional_inside: marquee_direction(cx, start, p, directional_inside),
                    dragged: dragged || !Self::within_click(cx, Rect::from_points(start, p)),
                };
                vec![]
            }
            (PointerKind::Drag, State::Corner(mut c)) => {
                let out = c.drag(cx, p);
                self.state = State::Corner(c);
                out
            }
            (PointerKind::Up, State::Corner(c)) => {
                self.state = State::Idle;
                released(c, released_away, |c| c.drag(cx, p), CornerDrag::finish)
            }
            (PointerKind::Drag, State::Pie(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::Pie(d);
                out
            }
            (PointerKind::Up, State::Pie(d)) => {
                self.state = State::Idle;
                d.finish(cx, p)
            }
            (PointerKind::Drag, State::Sides(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::Sides(d);
                out
            }
            (PointerKind::Up, State::Sides(mut d)) => {
                self.state = State::Idle;
                let mut out = d.drag(cx, p);
                out.extend(d.finish());
                out
            }
            (PointerKind::Drag, State::BlendWidget(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::BlendWidget(d);
                out
            }
            (PointerKind::Up, State::BlendWidget(d)) => {
                self.state = State::Idle;
                released(d, released_away, |d| d.drag(cx, p), BlendWidgetDrag::finish)
            }
            (PointerKind::Drag, State::Mockup(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::Mockup(d);
                out
            }
            (PointerKind::Up, State::Mockup(d)) => {
                self.state = State::Idle;
                released(*d, released_away, |d| d.drag(cx, p), MockupDrag::finish)
            }
            (PointerKind::Drag, State::RotateAll(mut d)) => {
                let out = d.drag(cx, p, m.shift);
                self.state = State::RotateAll(d);
                out
            }
            (PointerKind::Up, State::RotateAll(d)) => {
                self.state = State::Idle;
                released(d, released_away, |d| d.drag(cx, p, m.shift), RotateAllDrag::finish)
            }
            (PointerKind::Drag, State::Space(mut d)) => {
                let out = d.drag(cx, p, m.alt);
                self.state = State::Space(d);
                out
            }
            (PointerKind::Up, State::Space(d)) => {
                self.state = State::Idle;
                released(d, released_away, |d| d.drag(cx, p, m.alt), SpaceDrag::finish)
            }
            (PointerKind::Drag, State::MoveAll(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::MoveAll(d);
                out
            }
            (PointerKind::Up, State::MoveAll(d)) => {
                self.state = State::Idle;
                released(d, released_away, |d| d.drag(cx, p), MoveAllDrag::finish)
            }
            (PointerKind::Drag, State::Member(mut d)) => {
                let out = d.drag(cx, p);
                self.state = State::Member(d);
                out
            }
            (PointerKind::Up, State::Member(d)) => {
                self.state = State::Idle;
                released(d, released_away, |d| d.drag(cx, p), MemberDrag::finish)
            }
            (PointerKind::Drag, State::Bracket(mut b)) => {
                let out = b.drag(cx, p, m.cmd);
                self.state = State::Bracket(b);
                out
            }
            (PointerKind::Up, State::Bracket(b)) => {
                self.state = State::Idle;
                released(b, released_away, |b| b.drag(cx, p, m.cmd), BracketDrag::finish)
            }
            (PointerKind::Up, State::Moving { began, deselect, key, exclude, .. }) => {
                self.release_move(cx, PatternMode::of(ev), began, deselect, key, exclude)
            }
            (PointerKind::Up, State::Scaling { .. } | State::Rotating { .. } | State::Shearing { .. }) => self.finish_box_transform(cx, ev),
            (PointerKind::Up, State::Marquee { start, toggle, enclosed, directional_inside, .. }) => {
                self.state = State::Idle;
                let r = Rect::from_points(start, p);
                if Self::within_click(cx, r) {
                    return if toggle { vec![] } else { vec![Action::Exec("select.none".into(), json!({}))] };
                }
                // A connector's label is reached through its connector.
                let touched =
                    crate::connector_edit::owners_for_labels(cx, marquee_in_view(cx.doc, r, cx.isolation, false, cx.outline, !cx.guides_pickable));
                let enclosed = marquee_enclosed(cx, enclosed, marquee_direction(cx, start, p, directional_inside));
                let ids = if enclosed { inside(cx, r, touched) } else { touched };
                let art = Action::Exec(if toggle { "select.toggle" } else { "select.set" }.into(), json!({ "ids": json_ids(&ids) }));
                std::iter::once(art).chain(crate::rulerguide::marquee_select(cx, r, enclosed)).collect()
            }
            _ => vec![],
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        // Highlighted only where a press would take the bracket, not a nearer port.
        let drag = if let State::Bracket(b) = &self.state { Some(b) } else { None };
        let mut o = pathtype::overlays(cx, self.bracket_hover.filter(|p| over_bracket(cx, *p)), drag);
        if let Some(source) = cx.isolation.and_then(|id| cx.doc.node(id)).filter(|n| n.name.as_deref() == Some(vectorcraft_doc::shaper::SOURCES)) {
            for n in source.children().into_iter().flatten() {
                if let Some(path) = n.path_data() {
                    o.push(Overlay::Path { path: path.to_bezpath(), color: [0x80, 0x80, 0x80], width: 1.0, dashed: true });
                }
            }
        }
        match &self.state {
            State::Marquee { start, cur, enclosed, directional_inside, dragged: true, .. } => o.push(Overlay::SelectionMarquee {
                rect: Rect::from_points(*start, *cur),
                enclosed: marquee_enclosed(cx, *enclosed, *directional_inside),
                pointer: *cur,
            }),
            State::Corner(c) => o.extend(c.overlays(cx)),
            State::Pie(d) => o.extend(d.overlays(cx)),
            State::Sides(d) => o.extend(d.overlays(cx)),
            State::BlendWidget(d) => o.extend(d.overlays(cx)),
            State::RotateAll(d) => o.extend(self.by_the_pointer(d.overlays(cx))),
            State::Space(d) => o.extend(self.by_the_pointer(d.overlays(cx))),
            State::MoveAll(d) => o.extend(self.by_the_pointer(d.overlays(cx))),
            State::Loaded(text) => o.extend(text.outline()),
            _ => {}
        }
        if let (Some(p), State::Idle) = (self.bracket_hover, &self.state) {
            o.extend(member_hover(cx, p));
        }
        o.extend(self.guides.iter().cloned());
        o.extend(self.guide.overlays(cx));
        if let (Some((q, label)), State::Idle, true) = (self.hover, &self.state, cx.smart_guides) {
            let style = crate::guides::GuideStyle::of(cx);
            if style.labels {
                o.push(Overlay::Label { p: q, text: label.into(), color: style.color });
            }
        }
        if let (Some(to), State::Idle, true, true) = (self.distance, &self.state, cx.smart_guides, cx.distance_guides) {
            o.extend(distance_overlays(cx, to));
        }
        if let Some((p, t)) = &self.measure {
            o.push(Overlay::Measure { p: *p, text: t.clone() });
        }
        o
    }

    /// The pointer for the drag in progress, else the one for what a press would take: a widget,
    /// a ruler guide, the box's handles or rotate zone, a selected object's centre point or the art.
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        match self.state {
            State::Rotating { center, .. } => return Cursor::rotate_about_in_view(center, p, cx.view_angle()),
            State::Scaling { handle, bx, .. } => return handle_cursor(handle, bx.angle - cx.view_angle()),
            State::Shearing { handle, bx, .. } => return shear_cursor(handle, bx.angle - cx.view_angle()),
            // Alt-dragging leaves a copy behind; otherwise the filled arrow, hollow while the move
            // snaps to a point or a guide.
            State::Moving { began: true, .. } if self.distance_drag.is_none() && cx.drag_copies(m.alt, self.move_copies) => {
                return Cursor::SelectionCopy;
            }
            State::Moving { began: true, .. } => return if self.snapped { Cursor::ArrowHollow } else { Cursor::Arrow },
            State::Corner(_) => return Cursor::CornerRadius,
            State::Pie(_) | State::Sides(_) | State::BlendWidget(_) => return Cursor::ArrowHollow,
            State::RotateAll(_) => return Cursor::Rotate,
            State::Space(_) => return Cursor::ArrowHollow,
            State::MoveAll(_) | State::Member(_) | State::Mockup(_) => return Cursor::Move,
            State::Bracket(_) => return Cursor::PathBracket,
            State::Loaded(text) => return text.cursor(cx, p),
            _ => {}
        }
        if self.guide.busy() {
            return self.guide.cursor(cx, p).unwrap_or_default();
        }
        // Corner widgets sit inside selected art, and pie widgets extend at most 17 screen
        // pixels beyond it. A distant pointer cannot take either one, so avoid building their
        // widgets for every selected object on each cursor move.
        let near_selected = cx.selection.objects.len() <= 128
            || cx.preview_bounds
            || selection_bounds(cx).is_none_or(|b| b.inflate(cx.tol(32.0), cx.tol(32.0)).contains(p));
        if near_selected && over_widget(cx, p, false) {
            return Cursor::CornerRadius;
        }
        if near_selected && pie::over_widget(cx, p) {
            return Cursor::ArrowHollow;
        }
        if sidewidget::over_widget(cx, p) {
            return Cursor::ArrowHollow;
        }
        if blendwidget::over_widget(cx, p) {
            return Cursor::ArrowHollow;
        }
        if mockupwidget::over_widget(cx, p) {
            return Cursor::Move;
        }
        match widget_at(cx, p) {
            Some(WidgetKind::RotateAll) => return Cursor::Rotate,
            Some(WidgetKind::Space) => return Cursor::ArrowHollow,
            Some(WidgetKind::MoveAll | WidgetKind::Member) => return Cursor::Move,
            None => {}
        }
        if over_bracket(cx, p) {
            return Cursor::PathBracket;
        }
        if typewidget::over_widget(cx, p) {
            return Cursor::TypeWidget;
        }
        let bx = shown_transform_box(cx);
        if let Some(bx) = bx {
            match box_hit(cx, &bx, p) {
                Some(BoxHit::Handle(h)) => return handle_cursor(h, bx.angle - cx.view_angle()),
                Some(BoxHit::Rotate) => return Cursor::rotate_about_in_view(rotate_pivot(cx, &bx), p, cx.view_angle()),
                None => {}
            }
        }
        if let Some(c) = self.guide.cursor(cx, p) {
            return c;
        }
        if let Some(bx) = bx
            && let Some(handle) = shear_edge(cx, &bx, p, m)
        {
            return shear_cursor(handle, bx.angle - cx.view_angle());
        }
        // A selected object's centre point (Show Center): a press there moves it, where the art
        // may not reach. The box's handles and the ruler guides take a press before it, so they
        // take the pointer too (on a thin box the centre lies within a handle's reach), and with
        // Cmd/Ctrl held the press selects the object behind instead.
        if near_selected && hit_center(cx, p, cx.point_tol()).is_some() && (!m.cmd || pattern_link_press(cx, p, m)) {
            return Cursor::SelectionMove;
        }
        // View → Snap to Point: over an anchor a press would grab the object by, the arrow turns
        // hollow.
        if cx.snap_to_point && matches!(Self::hover_point(cx, p), Some((_, "anchor"))) {
            return Cursor::ArrowHollow;
        }
        if selected_source_hit(cx, p).is_some() {
            return Cursor::SelectionMove;
        }
        // A plain arrow is the same over art and empty space when nothing is selected.
        if (m.alt || !cx.selection.objects.is_empty())
            && let Some(h) = hit_under(cx, p)
            && (selected_under(cx, &h, h.top_object(cx.isolation)).is_some() || m.alt)
        {
            return Cursor::SelectionMove;
        }
        Cursor::Arrow
    }
}

impl SelectionTool {
    /// The ordinary artwork press, also used when an edge press ends as a click.
    fn press_art(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        let m = ev.mods;
        let link_press = m.cmd && pattern_link_press(cx, p, m);
        let (grabbed, by_anchor) = Self::grabbed_at(cx, ev);
        let grab = grabbed.unwrap_or(p);
        // 2b. A selected object's centre point (Attributes › Show Center), drawn while it
        // is selected: a drag from it moves the selection, also where no art is painted
        // (an unfilled shape), which a press there would otherwise take for a marquee. A
        // click there is a click on that object: it makes it the key object of several,
        // and a Shift-click takes it out of the selection on release.
        if (!m.cmd || link_press)
            && let Some((id, center)) = hit_center(cx, p, cx.point_tol())
        {
            let several = cx.selection.objects.len() > 1 || !cx.selection.guides.is_empty();
            let (deselect, key) = if m.shift { (Some(id), None) } else { (None, several.then_some(id)) };
            self.state = State::Moving { start: p, press: p, hold: center, grip: Grip::Point, began: false, deselect, key, exclude: None };
            return vec![];
        }
        // 3. Objects: once armed, Cmd/Ctrl-click selects the one under the selected one
        // (cycling).
        if m.cmd
            && !link_press
            && cx.select_behind
            && cx.behind_armed
            && let Some(behind) = object_behind(cx, p)
        {
            self.state = State::Moving { start: p, press: p, hold: p, grip: Grip::Point, began: false, deselect: None, key: None, exclude: None };
            self.pressed_behind = Some((p, None));
            return vec![Action::Exec("select.set".into(), json!({ "ids": [behind.0] }))];
        }
        let (hit, scope) = match selected_source_hit(cx, p) {
            Some((h, sources)) => (Some(h), Some(sources)),
            // A press on a connector's label is a press on its connector, until a double-click selects the label.
            None => (hit_test(cx.doc, p, cx.selection_hit_options()).map(|h| crate::connector_edit::hit_for_label(cx, h)), cx.isolation),
        };
        match hit {
            Some(h) => {
                let top = h.top_object(scope);
                let mut out = vec![];
                let (mut deselect, mut key, mut exclude) = (None, None, None);
                if m.shift {
                    (deselect, exclude) = shift_press(cx, &h, top, &mut out);
                } else if let Some(picked) = selected_under(cx, &h, top) {
                    if (cx.selection.objects.len() > 1 || !cx.selection.guides.is_empty()) && !m.cmd {
                        key = Some(picked);
                    }
                } else {
                    out.push(Action::Exec("select.set".into(), json!({ "ids": [top.0] })));
                }
                // Grabbed by no anchor or centre, a press on a path's stroke or beside its
                // edge holds the path there, and that point of it snaps (#3701). Like a
                // grabbed anchor, that point also lands on the other art's paths (#8568).
                let (hold, grip) = match grabbed {
                    Some(_) => (grab, if by_anchor { Grip::Anchor } else { Grip::Point }),
                    None => held_on_path(cx, &h, p).map_or((p, Grip::Point), |q| (q, Grip::Edge)),
                };
                self.state = State::Moving { start: grab, press: p, hold, grip, began: false, deselect, key, exclude };
                out
            }
            None => {
                self.press_nothing(cx, p, grab, by_anchor, m);
                // An unselected object's center point (Show Center) where no art is painted (an
                // unfilled shape): the press selects that object and holds it by the point. A
                // press elsewhere in its interior keeps the marquee.
                if matches!(self.state, State::Marquee { .. })
                    && !m.shift
                    && !m.cmd
                    && let Some((id, center)) = unselected_center_at(cx, p, cx.point_tol(), false)
                {
                    self.state =
                        State::Moving { start: p, press: p, hold: center, grip: Grip::Point, began: false, deselect: None, key: None, exclude: None };
                    return vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))];
                }
                vec![]
            }
        }
    }

    fn press_shear_edge(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        let bx = shown_transform_box(cx)?;
        let handle = shear_edge(cx, &bx, ev.pos, ev.mods)?;
        self.last_pattern_mode = PatternMode::Preference;
        self.last_box_alt = false;
        self.last_box_pos = None;
        self.edge_click = None;
        self.each = EachDrag::begin(cx);
        self.state = State::Shearing { handle, bx, start: bx.to_local(ev.pos), press: *ev, revision: cx.revision };
        Some(vec![])
    }

    /// The readouts of an Objects on Path widget's drag next to the pointer: the drag counts the pointer's positions
    /// [`Self::path_widget_offset`] away from where they are.
    fn by_the_pointer(&self, readouts: Vec<Overlay>) -> impl Iterator<Item = Overlay> {
        let offset = self.path_widget_offset;
        readouts.into_iter().map(move |readout| match readout {
            Overlay::Measure { p, text } => Overlay::Measure { p: p - offset, text },
            other => other,
        })
    }

    /// Holds the widget of an Objects on Path group that `d` drags, `offset` from where the pointer is.
    fn hold_path_widget(&mut self, d: WidgetDrag, offset: Vec2) {
        self.path_widget_offset = offset;
        self.state = match d {
            WidgetDrag::RotateAll(d) => State::RotateAll(d),
            WidgetDrag::Space(d) => State::Space(d),
            WidgetDrag::MoveAll(d) => State::MoveAll(d),
            WidgetDrag::Member(d) => State::Member(d),
        };
    }

    /// Moves what the press `ev` took on `shown` to the art as it is `now`: a box drag works on the box there is now, and
    /// a move of selected art, which can lie elsewhere now, snaps by the pointer. The side widget and the blend widgets
    /// read their shape or blend again as their drag begins, whichever tool drags them. `out`: what the press asked for.
    fn settle_press(&mut self, shown: &ToolContext, now: &ToolContext, ev: &PointerEvent, out: &[Action]) {
        self.guide.on_moved(now);
        let path_widget = match &self.state {
            State::RotateAll(d) => Some(WidgetDrag::RotateAll(d.clone())),
            State::Space(d) => Some(WidgetDrag::Space(d.clone())),
            State::MoveAll(d) => Some(WidgetDrag::MoveAll(d.clone())),
            State::Member(d) => Some(WidgetDrag::Member(d.clone())),
            _ => None,
        };
        if let Some(d) = path_widget {
            let (d, offset) = d.on_resized(now, ev);
            return self.hold_path_widget(d, offset);
        }
        match &mut self.state {
            // The press picked no other art, so it holds the selection, by the same point where that has stayed in place.
            State::Moving { start, hold, grip, .. } if out.is_empty() => {
                let still = match grip {
                    Grip::Edge => edge_still_held(shown, now, ev.pos),
                    Grip::Anchor => crate::direct::anchor_still_at(shown, now, *hold),
                    Grip::Point => {
                        // A center point, or the center Smart Guides mark on the object pressed.
                        let leaf = |cx: &ToolContext| hit_test(cx.doc, ev.pos, cx.selection_hit_options()).map(|h| h.leaf);
                        let marked = |cx: &ToolContext| Self::hover_point(cx, ev.pos).is_some_and(|(at, _)| at.distance(*hold) <= now.tol(0.01));
                        center_still_held(shown, now, ev.pos) || (marked(shown) && marked(now) && leaf(shown) == leaf(now))
                    }
                };
                if still {
                    return;
                }
                (*start, *hold, *grip) = (ev.pos, ev.pos, Grip::Point);
            }
            State::Scaling { handle, bx, offset, .. } => {
                if let Some(new) = shown_transform_box(now) {
                    *offset = new.to_doc() * handle.pos(new.rect) - bx.to_doc() * handle.pos(bx.rect);
                    *bx = new;
                }
                self.each = EachDrag::begin(now);
                let snap = PointSnap::scaling_transform_box(now);
                self.targets = Some(if now.selection.anchors.is_empty() { snap } else { snap.by_matrix() });
            }
            State::Rotating { center, start, offset } => {
                if let (Some(old), Some(new)) = (shown_transform_box(shown), shown_transform_box(now)) {
                    *center = rotate_pivot(now, &new);
                    *offset = corner_travel(&old, &new, ev.pos);
                    *start += *offset;
                }
                self.each = EachDrag::begin(now);
                self.rotation_edges = RotationEdges::begin(now);
                (self.rotation_level, self.copy_level) = rotation_levels(now);
            }
            State::Shearing { bx, start, revision, .. } => {
                if let Some(new) = shown_transform_box(now) {
                    (*bx, *start) = (new, new.to_local(ev.pos));
                }
                self.each = EachDrag::begin(now);
                *revision = now.revision;
                let shear = self.state.clone();
                let click = self.press_art(shown, ev);
                self.settle_press(shown, now, ev, &click);
                self.edge_click = Some((std::mem::replace(&mut self.state, shear), click));
            }
            State::Corner(c) => *c = c.on_resized(now, ev, false),
            State::Bracket(b) => *b = b.clone().on_resized(now),
            State::Pie(d) => *d = d.clone().on_resized(now),
            State::Mockup(d) => {
                if !d.settle(now) {
                    self.state = State::Idle;
                }
            }
            State::Loaded(text) => *text = text.pressed_on(shown),
            _ => {}
        }
    }

    /// Does the box drag transform each selected object about its own center: Transform Each applied at the press,
    /// and the last sample transforms the objects themselves, not a copy (`copy`) or pattern tiles alone?
    fn transforms_each(&self, copy: bool) -> bool {
        self.each.is_some() && !copy && self.last_pattern_mode != PatternMode::Only
    }

    /// The matrix `m` of a drag of `handle` of the bounding box, about the whole selection's box when a drag of the
    /// key object's box acts on the selection as one.
    fn box_matrix(&self, m: Affine, handle: Handle, from_center: bool) -> Affine {
        let whole = self.each.filter(|_| !self.transforms_each(false));
        whole.map_or(m, |each| each.about_whole(m, handle, from_center))
    }

    fn finish_box_transform(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        // An edge press below the drag threshold is an ordinary click at the original press,
        // with its modifiers. No transform interaction has begun, so none is canceled.
        if let State::Shearing { press, .. } = self.state
            && self.last_box_pos.is_none()
            && ev.pos.distance(press.pos) < Self::drag_threshold(cx)
        {
            self.state = State::Idle;
            let mut out = match self.edge_click.take() {
                Some((state, out)) => {
                    self.state = state;
                    out
                }
                None => self.press_art(cx, &press),
            };
            out.extend(self.pointer(cx, ev));
            return out;
        }
        // A release-only drag also must leave another interaction's preview intact.
        if matches!(self.state, State::Shearing { .. }) && self.last_box_pos.is_none() && cx.interaction_doc.is_some() {
            self.state = State::Idle;
            return vec![];
        }
        // Direct callers can release without a final drag. Shear uses the release position
        // and modifiers; the other box transforms retain their existing modifier replay.
        let alt_changed = match self.state {
            State::Rotating { .. } => cx.drag_copies(ev.mods.alt, self.last_box_alt) != self.last_box_alt,
            State::Shearing { .. } => ev.mods.alt != self.last_box_alt,
            _ => false,
        };
        let replay_pos = if matches!(self.state, State::Shearing { .. }) && self.last_box_pos != Some(ev.pos) {
            Some(ev.pos)
        } else if PatternMode::of(ev) != PatternMode::Preference || self.last_pattern_mode != PatternMode::Preference || alt_changed {
            self.last_box_pos
        } else {
            None
        };
        let mut out = replay_pos.map_or_else(Vec::new, |pos| self.pointer(cx, &PointerEvent { kind: PointerKind::Drag, pos, ..*ev }));
        self.last_pattern_mode = PatternMode::Preference;
        self.last_box_alt = false;
        self.last_box_pos = None;
        self.state = State::Idle;
        self.measure = None;
        self.guides.clear();
        (self.rotation_edges, self.rotation_level) = (None, None);
        self.targets = None;
        out.push(Action::Commit);
        out
    }
}

/// Whether Ctrl+Shift reserves this press for a whole-object pattern transform. Other
/// Cmd/Ctrl selection gestures still lend the user's last part-selection tool.
fn pattern_link_press(cx: &ToolContext, p: Point, mods: Mods) -> bool {
    if !(mods.ctrl && mods.shift) || mods.alt || mods.space {
        return false;
    }
    let patterned = |id| cx.doc.node(id).is_some_and(vectorcraft_doc::pattern::uses_pattern_with_linked_masks);
    let selected_pattern = || cx.selection.objects.iter().copied().any(patterned);
    if shown_transform_box(cx).is_some_and(|b| box_hit(cx, &b, p).is_some()) || hit_center(cx, p, cx.point_tol()).is_some() {
        return selected_pattern();
    }
    let (hit, scope) = match selected_source_hit(cx, p) {
        Some((hit, sources)) => (Some(hit), Some(sources)),
        None => (hit_test(cx.doc, p, cx.selection_hit_options()), cx.isolation),
    };
    hit.is_some_and(|hit| {
        let top = hit.top_object(scope);
        if selected_under(cx, &hit, top).is_some() { selected_pattern() } else { patterned(top) }
    })
}

/// Does a Cmd/Ctrl press at `p` with the Selection tool select behind: is Select Behind on and
/// armed by an earlier Cmd/Ctrl press ([`ToolContext::behind_armed`]), and is an object under the
/// pointer ([`leaves_at`]) selected or inside a selected object (a member of a selected group),
/// with another object under the pointer too, away from the anchors, handles, mesh points and
/// spine Direct Selection edits ([`crate::direct::over_selected_part`])? Elsewhere Cmd lends the
/// press to Direct Selection or Group Selection.
pub fn selects_behind_at(cx: &ToolContext, p: Point) -> bool {
    if !cx.select_behind || !cx.behind_armed {
        return false;
    }
    let tol = cx.pick_tol();
    // The answer is kept for the document and the selection as they are: the cursor, the canvas
    // marks and a press at the same point ask again without walking the document again.
    let key = BehindKey::of(cx, p);
    if let Some(memo) = cx.preview_memo
        && let Ok(mut st) = memo.0.try_borrow_mut()
        && let Some((k, v)) = PreviewMemo::current(&mut st, cx).behind
        && k == key
    {
        return v;
    }
    // The painted bounds of the objects holding the selection come first: away from them, no
    // document walk is needed. They take in a wide stroke's outer half, which the bounding box
    // leaves out without Use Preview Bounds, and a group's members that are not selected. With no
    // other object under the pointer there is nothing to select behind: the press is lent.
    // A shown bounding box's handles and rotate zones are not passed to Select Behind: the press
    // there is lent.
    let outside = outside_inputs();
    let behind = painted_bounds(cx).is_some_and(|b| b.inflate(tol, tol).contains(p))
        && !shown_transform_box(cx).is_some_and(|b| box_hit(cx, &b, p).is_some())
        && {
            let stack = under_pointer(cx, p);
            stack.len() > 1 && lowest_selected(&stack).is_some()
        }
        && !crate::direct::over_selected_part(cx, p);
    if let Some(memo) = cx.preview_memo
        && let Ok(mut st) = memo.0.try_borrow_mut()
    {
        st.measurements += 1;
        // Only the entry for the inputs it was found with keeps the answer.
        let m = PreviewMemo::current(&mut st, cx);
        if m.outside == outside {
            m.behind = Some((key, behind));
        }
    }
    behind
}

/// The objects under `p` that Select Behind steps through, topmost first: for each object a Direct
/// Selection click picks there ([`leaves_at`]; in a compound path, the path under the pointer), the
/// object and whether it is selected or inside a selected object.
fn under_pointer(cx: &ToolContext, p: Point) -> Vec<(NodeId, bool)> {
    let tol = cx.pick_tol();
    leaves_at(cx.doc, p, cx.selection_hit_options())
        .into_iter()
        .map(|h| {
            let part = compound_part_hit(cx.doc, h.leaf, p, tol);
            let picked = h.ancestry.iter().copied().chain(std::iter::once(h.leaf)).chain(part).any(|id| cx.selection.contains(id));
            (part.unwrap_or(h.leaf), picked)
        })
        .collect()
}

/// The index in `stack` ([`under_pointer`]) of the lowest object that is selected or inside a
/// selected object.
fn lowest_selected(stack: &[(NodeId, bool)]) -> Option<usize> {
    stack.iter().rposition(|(_, picked)| *picked)
}

/// The selected object `id` and the objects holding it, outermost first, from the object a click
/// with the Selection tool selects for it ([`Hit::top_object`]): below its layers, the isolated
/// object and an envelope whose contents are edited.
fn holder_chain(cx: &ToolContext, id: NodeId) -> Vec<NodeId> {
    let Some(a) = cx.doc.ancestry(id) else { return vec![id] };
    let isolated = cx.isolation.and_then(|s| a.iter().position(|n| *n == s));
    let contents =
        a.iter().rposition(|n| cx.doc.node(*n).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Envelope { editing: true, .. })));
    // Below the isolated object or the envelope, the child holding `id` is the top object, a
    // sublayer included; elsewhere layers and sublayers are skipped.
    let chain: Vec<NodeId> = match isolated.max(contents) {
        Some(i) => a.iter().skip(i + 1).copied().collect(),
        None => a.iter().copied().skip_while(|n| cx.doc.node(*n).is_some_and(|n| n.is_layer())).collect(),
    };
    if chain.is_empty() { vec![id] } else { chain }
}

/// The object a click with the Selection tool selects for the selected object `id`
/// ([`holder_chain`]).
fn top_holder(cx: &ToolContext, id: NodeId) -> NodeId {
    holder_chain(cx, id).first().copied().unwrap_or(id)
}

/// Select Behind: of the objects under `p` ([`under_pointer`], topmost first, members of groups
/// one by one), the one below the lowest one that is selected or inside a selected object, back to
/// the topmost after the bottom one; the topmost when none is.
fn object_behind(cx: &ToolContext, p: Point) -> Option<NodeId> {
    let stack = under_pointer(cx, p);
    let next = lowest_selected(&stack).map_or(0, |i| i + 1);
    stack.get(next).or(stack.first()).map(|(id, _)| *id)
}

/// The selected object a press on `h` lands on: `top` when it is selected, else the outermost
/// object selected whole between it and the art under the pointer, such as members of a group
/// picked with Group Selection. A press there keeps the selection and a drag moves it (#8047). A
/// member with only some anchors or segments selected does not count: the press selects `top`.
/// A member with every anchor selected (as `select.anchors` and `select.key` leave a path) counts.
fn selected_under(cx: &ToolContext, h: &Hit, top: NodeId) -> Option<NodeId> {
    selected_under_in(cx.doc, cx.selection, h, top)
}

/// [`selected_under`] in `doc` with `selection`: the selected object a Selection tool press on
/// `h` lands on, where `top` is the object the press would select. The canvas's hover outline
/// outlines nothing where this finds an object.
pub fn selected_under_in(doc: &vectorcraft_doc::Document, selection: &vectorcraft_doc::Selection, h: &Hit, top: NodeId) -> Option<NodeId> {
    if selection.contains(top) {
        return Some(top);
    }
    let every_anchor = |id: NodeId| {
        selection
            .partial(id)
            .is_none_or(|picked| doc.node(id).and_then(|n| n.path_data()).is_some_and(|p| p.anchors().all(|(s, i, _)| picked.contains(&(s, i)))))
    };
    let whole = |id: NodeId| selection.contains(id) && every_anchor(id) && !selection.segments.contains_key(&id);
    let below = h.ancestry.iter().position(|id| *id == top).map_or(&[][..], |i| h.ancestry.get(i..).unwrap_or_default());
    below.iter().copied().chain(std::iter::once(h.leaf)).find(|id| whole(*id))
}

/// A Shift-press on `top` (hit by `h`): a Shift-click takes a selected object, or the selected art
/// inside it that the press lands on ([`selected_under`]), out of the selection when it is
/// released, and a Shift-drag moves the selection, constrained. On an object of the
/// Global Edit that is highlighted, the release leaves that object out of the edit instead, and a
/// drag selects `top` when it starts. Returns the object to deselect and the object to leave out
/// on release (with `top`); adds to `out` the action that selects `top` at once.
fn shift_press(cx: &ToolContext, h: &Hit, top: NodeId, out: &mut Vec<Action>) -> (Option<NodeId>, Option<(NodeId, NodeId)>) {
    if let Some(member) = global_edit_member(cx, h) {
        (None, Some((member, top)))
    } else if let Some(picked) = selected_under(cx, h, top) {
        (Some(picked), None)
    } else {
        out.push(Action::Exec("select.toggle".into(), json!({ "id": top.0 })));
        (None, None)
    }
}

/// The object of the Global Edit in progress that the click `h` lands on or inside, when it is
/// highlighted: neither the object the edit started from nor one that is selected, holds a
/// selected object or sits inside a selected object (`select.globalEditExclude` leaves it out of
/// the edit).
fn global_edit_member(cx: &ToolContext, h: &Hit) -> Option<NodeId> {
    let others = cx.global_edit.get(1..)?;
    let member = h.ancestry.iter().chain([&h.leaf]).find(|id| others.iter().any(|(m, _)| m == *id)).copied()?;
    let holds = cx.selection.objects.iter().any(|s| cx.doc.ancestry(*s).is_some_and(|a| a.contains(&member)));
    let inside = cx.doc.ancestry(member).is_some_and(|a| a.iter().any(|id| cx.selection.contains(*id)));
    (!holds && !inside).then_some(member)
}

/// Can a click make `id` the key object? `select.key` takes only a selected top-level object. In
/// isolation mode a click can pick a sublayer (inside an isolated layer), a compound-path member
/// (inside an isolated compound path) or an object inside another selected object (inside an
/// isolated group that is also selected), and `select.key` returns an error for all three.
fn can_be_key(cx: &ToolContext, id: NodeId) -> bool {
    let inside_selected = cx.doc.ancestry(id).unwrap_or_default().iter().any(|a| *a != id && cx.selection.contains(*a));
    // `paint_owner` returns a compound-path member's compound path.
    let member = crate::xform::paint_owner(cx.doc, id) != id;
    cx.doc.node(id).is_some_and(|n| !n.is_layer()) && !inside_selected && !member
}

/// Shaper's Construction mode: a Shaper Group's original shapes are isolated.
fn construction(cx: &ToolContext) -> bool {
    cx.isolation.and_then(|id| cx.doc.node(id)).is_some_and(|n| n.name.as_deref() == Some(vectorcraft_doc::shaper::SOURCES))
}

/// Is `n` area type (text in a frame) whose frame the tools reshape? Type in perspective isn't:
/// it transforms whole.
pub(crate) fn is_area_type(n: &vectorcraft_doc::Node) -> bool {
    n.extras().perspective.is_none()
        && matches!(&n.kind, vectorcraft_doc::NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }))
}

/// Is `n` type on a path outside perspective (Direct Selection drags its path's anchors)?
pub(crate) fn is_path_type(n: &vectorcraft_doc::Node) -> bool {
    n.extras().perspective.is_none()
        && matches!(&n.kind, vectorcraft_doc::NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. }) && t.fitted.is_none())
}

/// Can `n` be a frame of a thread: area type or type on a path, outside perspective?
pub(crate) fn is_threadable(n: &vectorcraft_doc::Node) -> bool {
    n.extras().perspective.is_none() && matches!(&n.kind, vectorcraft_doc::NodeKind::Text(t) if !matches!(t.kind, vectorcraft_doc::TextKind::Point))
}

/// Object kinds isolated by the Control bar's Isolate Selected Object button and the Selection
/// tool's general double-click handler. Live blends and repeats enter isolation through the
/// tool's separate live-object handler. Envelopes and symbol instances have their own editing
/// modes.
pub fn isolates(kind: &vectorcraft_doc::NodeKind) -> bool {
    use vectorcraft_doc::NodeKind as K;
    matches!(kind, K::Group { .. } | K::Compound { .. } | K::Path { .. } | K::Image(_) | K::Mesh(_) | K::PlacedDocument(_))
}

/// A Cmd/Ctrl+Shift double-click at `p` with a selection tool releases the guide there: the ruler
/// guide under the pointer (`view.guides.release {index}`), else the guide path hit there
/// (`view.guides.release {ids}`). It returns None without both keys, while guides are hidden or
/// locked, or when no guide is at `p`.
pub(crate) fn release_guide_at(cx: &ToolContext, p: Point, m: Mods) -> Option<Action> {
    if !(m.cmd && m.shift && cx.guides_pickable) {
        return None;
    }
    if let Some(i) = crate::rulerguide::guide_at(cx, p) {
        return Some(Action::Exec("view.guides.release".into(), json!({ "index": i })));
    }
    let leaf = hit_test(cx.doc, p, cx.double_click_hit_options())?.leaf;
    let guide = cx.doc.node(leaf).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { guide: true, .. }));
    guide.then(|| Action::Exec("view.guides.release".into(), json!({ "ids": [leaf.0] })))
}

/// The resize cursor for handle `h` of a box turned by `angle` (counter-clockwise degrees): the
/// handle that sits where `h` appears on screen, in 45° steps. In a turned view, `angle` is the
/// box's own angle less [`ToolContext::view_angle`].
pub(crate) fn handle_cursor(h: Handle, angle: f64) -> Cursor {
    match screen_handle(h, angle) {
        Handle::Top | Handle::Bottom => Cursor::ResizeV,
        Handle::Left | Handle::Right => Cursor::ResizeH,
        Handle::TopLeft | Handle::BottomRight => Cursor::ResizeNwSe,
        Handle::TopRight | Handle::BottomLeft => Cursor::ResizeNeSw,
    }
}

/// The handle of an upright box that sits where handle `h` of a box turned by `angle`
/// (counter-clockwise degrees) appears, in 45° steps.
pub(crate) fn screen_handle(h: Handle, angle: f64) -> Handle {
    let steps = if angle.is_finite() { (angle / 45.0).round() as i64 } else { 0 };
    Handle::ALL.get((h as i64 - steps).rem_euclid(8) as usize).copied().unwrap_or(h)
}

#[cfg(test)]
mod tests;

impl SelectionTool {
    fn release_move(
        &mut self,
        cx: &ToolContext,
        pattern_mode: PatternMode,
        began: bool,
        deselect: Option<NodeId>,
        key: Option<NodeId>,
        exclude: Option<(NodeId, NodeId)>,
    ) -> Vec<Action> {
        self.state = State::Idle;
        self.measure = None;
        self.guides.clear();
        self.moving = None;
        // A Shift-click (no drag) on a highlighted object of the Global Edit leaves it out.
        if let (false, Some((id, _))) = (began, exclude) {
            self.last_move = None;
            return vec![Action::Exec("select.globalEditExclude".into(), json!({ "id": id.0 }))];
        }
        let changed_mode = self.last_move.as_ref().is_some_and(|params| !pattern_mode.matches(params));
        let last = self.last_move.take().map(|mut params| {
            pattern_mode.apply(&mut params);
            params
        });
        match (began, deselect, key) {
            // In Construction mode, an original shape dropped wholly outside the group's
            // bounds leaves the group, in the move's undo step (`releaseOutside`).
            (true, ..)
                if pattern_mode != PatternMode::Preference
                    || changed_mode
                    || (construction(cx) && last.as_ref().is_some_and(|p| p["copy"] != json!(true))) =>
            {
                match last {
                    Some(mut params) => {
                        if construction(cx) && params["copy"] != json!(true) && pattern_mode != PatternMode::Only {
                            params["releaseOutside"] = json!(true);
                        }
                        vec![Action::Preview("object.transform".into(), params), Action::Commit]
                    }
                    None => vec![Action::Commit],
                }
            }
            (true, ..) => vec![Action::Commit],
            (false, Some(id), _) => vec![Action::Exec("select.toggle".into(), json!({ "id": id.0 }))],
            // A click on the key object again: no key.
            (false, None, Some(id)) if cx.selection.key == Some(id) => vec![Action::Exec("select.key".into(), json!({}))],
            (false, None, Some(id)) if can_be_key(cx, id) => vec![Action::Exec("select.key".into(), json!({ "id": id.0 }))],
            (false, None, _) => vec![],
        }
    }

    fn double_click(&mut self, cx: &ToolContext, p: Point, m: Mods) -> Vec<Action> {
        self.state = State::Idle;
        // Quick Cmd-clicks that select behind keep what the last one selected, before the widgets
        // of that object answer, also when Cmd is let go before the release. Cmd+Shift on a guide
        // still releases it. A double-click elsewhere, or after an edit or a selection change, is a
        // double-click of its own. A press whose release has not come yet (both in one frame)
        // still counts.
        if self.pressed_behind.take().is_some_and(|(at, rev)| at.distance(p) <= cx.tol(1.0) && rev.is_none_or(|r| r == cx.revision)) {
            return release_guide_at(cx, p, m).into_iter().collect();
        }
        // A threaded port: the thread breaks there. Any other port takes the double-click
        // too, so it neither edits the type nor isolates.
        if let Some(out) = double_click_port(cx, p) {
            return out;
        }
        // A corner widget of a selected live shape shows the Transform panel, as with the shape
        // tools; the tool and the selection stay as they are. Direct Selection opens Corners.
        if corners::over_widget(cx, p, false) {
            return vec![Action::Panel("transform".into())];
        }
        if let Some(a) = pie::double_click(cx, p).or_else(|| typewidget::double_click(cx, p)) {
            return vec![a];
        }
        if let Some(a) = release_guide_at(cx, p, m) {
            return vec![a];
        }
        // A selected blend's widget and a selected Mockup's handle take a plain double-click: the
        // artwork under them is neither edited nor isolated.
        if blendwidget::over_widget(cx, p) || mockupwidget::over_widget(cx, p) {
            return vec![];
        }
        // A live polygon's side widget takes a plain double-click the same way.
        if sidewidget::over_widget(cx, p) {
            return vec![];
        }
        if crate::rulerguide::guide_at(cx, p).is_some() {
            return vec![];
        }
        // A double-click edits what is drawn: not a clipping path's outline.
        if let Some(h) = hit_test(cx.doc, p, cx.double_click_hit_options()) {
            let top = h.top_object(cx.isolation);
            // A connector's label that is not selected: the double-click selects it, to move, scale or edit. One
            // more on the selected label edits its text, as on any type.
            if let Some(connector) = crate::connector_edit::label_owner(cx, top) {
                return vec![Action::Exec("connector.label".into(), json!({ "id": connector.0 }))];
            }
            if cx.doc.node(top).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Text(_))) {
                return vec![Action::SwitchTool("type".into())];
            }
            // A smart connector's path is the app's to route: there are no anchors of it to edit in isolation. A
            // double-click gives it its label where it was clicked, and the Type tool, which takes the click
            // again, edits the label there. A connector that has its label has it selected.
            if cx.doc.node(top).is_some_and(|n| n.extras().connector.is_some()) {
                return crate::connector_edit::label_at(cx, top, p);
            }
            if cx.doc.node(top).is_some_and(
                |n| matches!(&n.kind, vectorcraft_doc::NodeKind::Repeat(spec) if matches!(spec.kind, vectorcraft_doc::RepeatKind::Repeater(_))),
            ) && m == Mods::default()
            {
                return vec![Action::Dialog("repeaterOptions".into(), json!({ "id": top.0 }))];
            }
            // A symbol instance: its symbol is edited in symbol editing mode, except one inside
            // the art of a symbol already being edited.
            if cx.doc.node(top).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::SymbolInstance { .. })) {
                return if cx.doc.symbol_edit.is_some() { vec![] } else { vec![Action::Exec("symbol.edit".into(), json!({ "id": top.0 }))] };
            }
            // A blend's keys (#6618) and a repeat's source art (#5054) are edited in isolation
            // mode, exposing their existing source objects for selection and editing.
            if cx.double_click_isolate
                && cx.doc.node(top).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Blend { .. } | vectorcraft_doc::NodeKind::Repeat(_)))
                && cx.isolation != Some(top)
            {
                return vec![Action::Exec("object.isolate".into(), json!({ "id": top.0 }))];
            }
            // An object that [`isolates`], not the one already isolated.
            if cx.double_click_isolate && cx.doc.node(top).is_some_and(|n| isolates(&n.kind)) && cx.isolation != Some(top) {
                return vec![Action::Exec("object.isolate".into(), json!({ "id": top.0 }))];
            }
        } else if cx.isolation.is_some() {
            return vec![Action::Exec("object.exitIsolation".into(), json!({}))];
        }
        vec![]
    }

    fn press_widgets(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> Option<Vec<Action>> {
        // 0. A port of selected area type or type on a path: the pointer takes its text,
        // to thread on from the out port or back from the in port.
        if let Some(text) = LoadedText::at_port(cx, p).filter(|_| !over_bracket(cx, p)) {
            self.state = State::Loaded(text);
            return Some(vec![]);
        }
        // 1. Live Corners widgets, pie widgets, a polygon's side widget, blend widgets, the Rotate All, Space, Move All and Select/Move widgets and type on a path's brackets, then the
        // bounding-box handles of the current selection.
        if let Some(c) = CornerDrag::hit(cx, ev, false) {
            self.state = State::Corner(c);
            return Some(vec![]);
        }
        if let Some(d) = PieDrag::hit(cx, ev) {
            self.state = State::Pie(d);
            return Some(vec![]);
        }
        if let Some(d) = SideDrag::hit(cx, ev) {
            self.state = State::Sides(d);
            return Some(vec![]);
        }
        if let Some(d) = BlendWidgetDrag::hit(cx, ev) {
            self.state = State::BlendWidget(d);
            return Some(vec![]);
        }
        if let Some(d) = MockupDrag::hit(cx, ev) {
            self.state = State::Mockup(Box::new(d));
            return Some(vec![]);
        }
        if let Some(d) = WidgetDrag::hit(cx, ev) {
            self.hold_path_widget(d, Vec2::ZERO);
            return Some(vec![]);
        }
        if let Some(b) = BracketDrag::hit(cx, ev) {
            self.state = State::Bracket(b);
            return Some(vec![]);
        }
        // The type widget answers a double-click only: its clicks neither drag nor deselect.
        if typewidget::over_widget(cx, p) {
            self.state = State::Idle;
            return Some(vec![]);
        }
        if let Some(bx) = shown_transform_box(cx) {
            match box_hit(cx, &bx, p) {
                Some(BoxHit::Handle(handle)) => {
                    let is_area = |id: &NodeId| cx.doc.node(*id).is_some_and(is_area_type);
                    let areas = cx.selection.objects.iter().any(is_area);
                    // Only area type: the step resizes type areas; anything else scales.
                    let label = if areas && cx.selection.objects.iter().all(is_area) { "Resize Type Area" } else { "Scale" };
                    // What the handle moves snaps as a dragged point does: to pixels or the
                    // grid, else with Smart Guides to the other objects, else with Snap to
                    // Point to their anchors; the ruler guides with Snap to Point.
                    let snap = PointSnap::scaling_transform_box(cx);
                    // Selected anchors scale by a matrix, with Use Preview Bounds on too.
                    self.targets = Some(if cx.selection.anchors.is_empty() { snap } else { snap.by_matrix() });
                    self.each = EachDrag::begin(cx);
                    self.last_pattern_mode = PatternMode::Preference;
                    self.last_box_pos = None;
                    self.state = State::Scaling { handle, bx, offset: Vec2::ZERO, areas };
                    return Some(vec![Action::Begin(label.into())]);
                }
                Some(BoxHit::Rotate) => {
                    self.last_pattern_mode = PatternMode::Preference;
                    self.last_box_alt = false;
                    self.last_box_pos = None;
                    self.each = EachDrag::begin(cx);
                    self.rotation_edges = RotationEdges::begin(cx);
                    (self.rotation_level, self.copy_level) = rotation_levels(cx);
                    self.state = State::Rotating { center: rotate_pivot(cx, &bx), start: p, offset: Vec2::ZERO };
                    return Some(vec![Action::Begin("Rotate".into())]);
                }
                None => {}
            }
        }
        None
    }
}

impl SelectionTool {
    /// A press at `p` that hits no object starts a marquee, except where a clipping mask hides
    /// the art of a selected object (picked in the Layers panel, say): there, without Shift, it
    /// grabs the selection by that art (at `grab`), as a press on its visible part does.
    /// `by_anchor`: `grab` is an anchor of it.
    fn press_nothing(&mut self, cx: &ToolContext, p: Point, grab: Point, by_anchor: bool, m: Mods) {
        self.state = if !m.shift && selected_hidden_at(cx.doc, p, cx.selection_hit_options(), &cx.selection.objects).is_some() {
            State::Moving {
                start: grab,
                press: p,
                hold: grab,
                grip: if by_anchor { Grip::Anchor } else { Grip::Point },
                began: false,
                deselect: None,
                key: None,
                exclude: None,
            }
        } else {
            State::Marquee { start: p, cur: p, toggle: m.shift, enclosed: false, directional_inside: false, dragged: false }
        };
    }

    fn drag_moving(
        &mut self,
        cx: &ToolContext,
        p: Point,
        m: Mods,
        pattern_mode: PatternMode,
        (start, press, hold, grip, began): (Point, Point, Point, Grip, bool),
        exclude: Option<(NodeId, NodeId)>,
    ) -> Vec<Action> {
        let mut out = vec![];
        let copy = cx.drag_copies(m.alt, began && self.move_copies);
        if !began {
            if p.distance(press) < Self::drag_threshold(cx) {
                return out;
            }
            self.distance_drag = if copy || exclude.is_some() { None } else { DistanceDrag::at(cx, press) };
            if self.distance_drag.is_some() {
                out.push(Action::Begin("Path Text Distance".into()));
            }
        }
        if let Some(drag) = &mut self.distance_drag {
            let (preview, distance) = drag.drag(cx, p);
            self.measure = cx.measurement_labels.then_some((p, distance));
            (self.last_move, self.moved, self.move_copies, self.snapped) = (None, None, false, false);
            self.state = State::Moving { start, press, hold, grip, began: true, deselect: None, key: None, exclude: None };
            out.extend(preview);
            return out;
        }
        if !began {
            let gather = match grip {
                Grip::Point => MoveSnap::new,
                Grip::Anchor => MoveSnap::by_anchor,
                Grip::Edge => MoveSnap::by_edge,
            };
            // A Shift-drag from a highlighted object of the Global Edit selects it and moves it
            // with the selection: its snap targets are gathered for the selection with it.
            self.moving = Some(match exclude {
                Some((_, top)) => {
                    out.push(Action::Exec("select.toggle".into(), json!({ "id": top.0 })));
                    let mut selection = cx.selection.clone();
                    selection.add(top);
                    gather(&ToolContext { selection: &selection, ..*cx })
                }
                None => gather(cx),
            });
            out.push(Action::Begin(if copy { "Copy".into() } else { "Move".into() }));
        }
        self.move_copies = copy;
        let mut d = move_delta(start, p, m.shift, cx.constrain_angle);
        let unsnapped = d;
        // A Cmd/Ctrl pressed during the move suspends snapping until it is let go.
        if self.cmd.suspends_snapping(m) {
            self.guides.clear();
        } else if let Some(snap) = &mut self.moving {
            (d, self.guides) = if m.shift { snap.snap_along(cx, hold, d, copy) } else { snap.snap(cx, hold, d, copy) };
        }
        // Shift has already constrained `d`: any change is a snap.
        self.snapped = (d - unsnapped).hypot() > 1e-9;
        self.state = State::Moving { start, press, hold, grip, began: true, deselect: None, key: None, exclude: None };
        self.measure = cx.measurement_labels.then(|| (p, cx.offset_label(d.x, d.y)));
        let mut params = json!({ "matrix": matrix_json(Affine::translate(d)), "copy": copy });
        // An Alt-drag copy follows Draw Behind.
        if copy {
            params["drawBehind"] = json!(true);
        }
        pattern_mode.apply(&mut params);
        let params = transform_on_canvas(cx, params);
        self.last_move = Some(params.clone());
        self.moved = Some(d);
        out.push(Action::Preview("object.transform".into(), params));
        out
    }
}
