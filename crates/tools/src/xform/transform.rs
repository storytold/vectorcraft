//! Rotate (R), Reflect (O), Scale (S) and Shear tools.
//!
//! The reference point defaults to the center of the selection. A click sets it and shows a cyan
//! target. A drag transforms around it with a live preview. Shift turns Rotate in steps of `rotationShiftStep`,
//! constrains Reflect's axis to 45° steps, and makes Scale uniform.
//! Alt at release makes a copy ([`ToolContext::drag_copies`]). Alt-click (the release of a click made with Alt) sets the
//! point and opens the tool's dialog; double-click or Return opens the dialog too. A clicked or
//! Alt-clicked point snaps to the nearest anchor or centre (Snap to Point / Smart Guides), else to a
//! ruler guide or, with Smart Guides, a path (#12859), labelled while hovering, so transforms pivot
//! exactly on a corner or an edge. A drag starts from the point it grabbed snapped to an anchor or
//! centre, and the pointer snaps as a drawn point does (Smart Guides: the other
//! objects' anchors, centres and edges; or the grid, pixels, Snap to Point), so a corner dragged
//! onto another object's anchor scales exactly onto it. Scale stretches along the page's axes,
//! Reflect's default axis is the page's vertical one, and Shift constrains a drawn axis to 45° steps
//! from them, also while the bounding box is turned with rotated objects. Shear slants along the
//! box's own width or height, whichever the drag follows, until Reset Bounding Box.
//! With the Reflect tool, a click also sets the first point of an axis, and a second click
//! reflects the selection across the line through both points (Alt on it reflects a copy, and Shift
//! turns the line to the nearest 45° step, as the dashed line shows while hovering); a drag from
//! there draws the axis from that first point. The dashed line of a Rotate or Reflect drag follows
//! the turn or the axis the preview uses. While rotating, Ctrl locks the line from the reference
//! point to the pointer to the nearest horizontal or vertical direction (the four axis directions
//! 0°, 90°, 180° and 270°) and the selection turns with it.
//!
//! B during a Rotate drag turns only the selection's bounding box and leaves the art as it was, and
//! B again turns the art (#5954). Every drag starts by turning the art.
//!
//! A drag that starts on the reference point moves the point instead of transforming the
//! selection (#11020): the pointer shows a move cursor over it, the dragged point snaps as a drawn
//! point does (the selection's own anchors, center and paths, and the ruler guides, included), and
//! the release sets the point there without changing the document.
//!
//! With [`ToolContext::reflect_drag_draws_axis`] on, a drag with the Reflect tool draws the whole axis: its
//! first point is the pressed one, snapped as a clicked reference point is, also on the reference
//! point or with an axis waiting for its second point. The axis crosses the view, the host outlines the
//! art as it was until the release ([`Tool::shows_original`]), and the reference point then goes back to its default.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, NodeId, OrientedBox, SegmentRef};

use super::target_overlays;
use crate::bbox::{axis_snap_point, rotate_for_drag_axis, rotate_for_drag_ticked};
use crate::drawn::transform_on_canvas;
use crate::guides::level::{LevelSettings, LevelSnap, LevelTurn};
use crate::guides::ticks::{TickSnap, rotation_ticks};
use crate::guides::{GuideStyle, PointSnap, SnappedObject, Targets, snap_pick, snap_reference_point, snap_reference_point_onto};
use crate::select::{
    as_one, by_key, mark_each, matrix_json, past_mark, transform_key, transform_page_box, transform_selection_bounds, transform_selection_box,
};
use crate::{Action, Cursor, HoverTarget, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Readout, Tool, ToolContext, ToolKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformKind {
    Rotate,
    Reflect,
    Scale,
    Shear,
}

impl TransformKind {
    pub fn id(self) -> &'static str {
        match self {
            TransformKind::Rotate => "rotate",
            TransformKind::Reflect => "reflect",
            TransformKind::Scale => "scale",
            TransformKind::Shear => "shear",
        }
    }
    fn label(self) -> &'static str {
        match self {
            TransformKind::Rotate => "Rotate",
            TransformKind::Reflect => "Reflect",
            TransformKind::Scale => "Scale",
            TransformKind::Shear => "Shear",
        }
    }
    /// Dialog fields (kinds/keys match the UI dialogs).
    fn dialog_fields(self, origin: Point) -> Value {
        let o = json!([origin.x, origin.y]);
        match self {
            TransformKind::Rotate => json!({ "angle": 0, "origin": o }),
            TransformKind::Reflect => json!({ "axis": "vertical", "origin": o }),
            TransformKind::Scale => json!({ "sx": 100, "sy": 100, "origin": o }),
            TransformKind::Shear => json!({ "angle": 0, "axis": "horizontal", "origin": o }),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    start: Point,
    /// The pressed point snapped to an anchor or centre ([`snap_pick`]): where a drag starts from.
    pick: Point,
    /// The pressed point snapped as the hover shows it ([`snap_reference_point`]), to a path or a
    /// ruler guide too: the reference point, or a Reflect axis's second point, on a click.
    point: Point,
    /// What the drag acts about; with Transform Each, for a drag that transforms each object itself.
    reference: Reference,
    /// With Transform Each, what the drag acts about while it copies or turns only pattern tiles, which
    /// transform the selection as one. `None` when one transform takes the selection anyway.
    whole: Option<Reference>,
    began: bool,
    /// Alt was down at the press: a click opens the dialog, a drag transforms a copy.
    alt: bool,
    /// The last preview, excluding Reflect samples that draw no line, asked for a copy
    /// ([`ToolContext::drag_copies`]).
    copies: bool,
    /// The snapped pointer, Shift and Ctrl at the last drag event, to work out the transform again
    /// when the Alt state at the release changes what it transforms. Ctrl while rotating locks the
    /// line from the reference point to the pointer to the nearest horizontal or vertical
    /// direction.
    pointer: Point,
    /// The raw pointer at the last drag event, before snapping: compared with the raw release
    /// position so a snap does not make the release work the turn out again.
    raw_pointer: Point,
    shift: bool,
    /// Ctrl while rotating locks the line from the reference point to the pointer to the nearest
    /// horizontal or vertical direction.
    ctrl: bool,
    /// Shift's step for Rotate (degrees) at the last drag event ([`ToolContext::rotation_shift_step`]).
    shift_step: f64,
    /// The selection has a bounding box that can turn on its own ([`box_ids`]).
    boxed: bool,
    /// The Rotate drag turns only the bounding box ([`TransformTool::toggle_box_only`]).
    box_only: bool,
    /// The angle turned at the last drag event, in degrees counter-clockwise (Rotate).
    turned: f64,
    /// The transform was last worked out for a press of B, with the modifiers held then, which can
    /// differ from those of the last drag event.
    by_key: bool,
    /// The pointer's own movement since the press, before snapping: a snapped press can turn a
    /// level drag diagonal, so Scale's Shift-drag uses this to pick an axis (#6324).
    moved: Vec2,
    last: Affine,
    /// The document revision at the press: a press whose document or selection changes before it
    /// becomes a drag is dropped, so its reference point is never applied to other objects.
    revision: (u64, u64),
    /// The press was on the reference point: a drag moves the point and transforms nothing.
    pivot: bool,
    /// The drag draws a Reflect axis from the pressed point ([`TransformTool::draws_axis`]).
    draws_axis: bool,
    /// How the last drag event snapped to the angle ticks, to work out the transform again at the
    /// release.
    ticks: TickSnap,
    /// Stores the last drag sample's level snapping distances if level guides were on at that sample.
    level_settings: Option<LevelSettings>,
    /// Smart Guides, the grid or pixels pulled the pointer at the last drag event, which keeps the
    /// levels ([`TransformTool::level`]) from pulling the turn, to work out the transform again at
    /// the release.
    pulled: bool,
    /// The backquote key was down at the last drag event: the drag turned only pattern tiles, which
    /// the levels do not pull.
    backquote: bool,
}

/// How near (in screen pixels) a press must be to the reference point to drag the point itself.
const GRAB_REFERENCE_POINT: f64 = 6.0;

impl Drag {
    /// A drag that transforms the selection has begun, so ending it early cancels an interaction.
    fn transforming(&self) -> bool {
        self.began && !self.pivot
    }

    /// What the drag acts about when it copies (`copy`) or not, and turns only pattern tiles (`patterns_only`,
    /// the backquote key) or not. The bounding box alone turns for the selection as one.
    fn reference_for(&self, copy: bool, patterns_only: bool) -> Reference {
        self.whole.filter(|_| copy || patterns_only || self.box_only).unwrap_or(self.reference)
    }

    /// The reference point of the last drag event.
    fn origin(&self) -> Point {
        self.reference_for(self.copies, self.backquote).origin
    }

    /// Acts about `origin`, whatever the drag transforms.
    fn act_about(&mut self, origin: Point) {
        self.reference.origin = origin;
        if let Some(whole) = &mut self.whole {
            whole.origin = origin;
        }
    }

    /// A Reflect drag draws no line when either the raw or the snapped pointer is back at its start.
    fn draws_no_line(&self, cx: &ToolContext) -> bool {
        let tolerance = cx.tol(3.0);
        self.began && self.draws_axis && (self.moved.hypot() < tolerance || self.pointer.distance(self.origin()) < tolerance)
    }
}

/// What a drag acts about: the selection, or the key object with Transform Each.
#[derive(Clone, Copy, Debug)]
struct Reference {
    origin: Point,
    bounds: Rect,
    axes: BoxAxes,
}

impl Reference {
    /// The reference for a press of `tool`, about `axis`, the first point of a waiting Reflect axis, when there is
    /// one. `None` without anything to transform.
    fn of(tool: &TransformTool, cx: &ToolContext, axis: Option<Point>) -> Option<Self> {
        let bounds = tool.bounds(cx)?;
        let origin = axis.or_else(|| tool.reference_point(cx)).unwrap_or(bounds.center());
        Some(Self { origin, bounds, axes: BoxAxes::of(cx, tool.kind) })
    }
}

/// The axes a drag acts along: those of the selection's bounding box for Shear, and the page's for
/// the other tools.
#[derive(Clone, Copy, Debug)]
struct BoxAxes {
    /// The angle of the selection's bounding box for Shear ([`TransformTool::matrix_in`]), and 0 for
    /// the other tools.
    angle: f64,
    /// The selection's bounding box in the frame turned by `angle` ([`OrientedBox::rect`]).
    rect: Rect,
    /// Anchors are selected with Direct Selection: they transform alone, with Shear along the page's
    /// axes, and a copy or a pattern-only transform takes the whole objects, with Shear along the
    /// box ([`BoxAxes::angle_for`]).
    anchors: bool,
}

impl BoxAxes {
    /// The axes the tool `kind` acts along for the current selection.
    fn of(cx: &ToolContext, kind: TransformKind) -> Self {
        let turned = if kind == TransformKind::Shear { transform_selection_box(cx) } else { None };
        let OrientedBox { angle, rect } = turned.unwrap_or(OrientedBox::aligned(Rect::ZERO));
        Self { angle, rect, anchors: vectorcraft_effects::preview::anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure()).is_some() }
    }

    /// The angle the tool acts along, for a drag that copies (`copy`) or not, and that transforms
    /// only pattern tiles (`patterns_only`, the backquote key) or not.
    fn angle_for(&self, copy: bool, patterns_only: bool) -> f64 {
        if self.anchors && !copy && !patterns_only { 0.0 } else { self.angle }
    }

    /// What a drag along the axes at `angle` ([`Self::angle_for`]) transforms, in the frame turned
    /// by it: `page`, the bounds on the page, when it is square to the page, otherwise the box.
    fn bounds_for(&self, angle: f64, page: Rect) -> Rect {
        if angle == 0.0 { page } else { self.rect }
    }
}

/// The pointer drag [`TransformTool::solve`] turns into a transform.
#[derive(Clone, Copy)]
struct SolveDrag<'a> {
    start: Point,
    p: Point,
    /// The pointer's own movement since the press, before snapping (#6324).
    moved: Vec2,
    shift: bool,
    /// The degrees of one step of a Rotate drag with `shift`; the other tools do not read it.
    shift_step: f64,
    /// The selection's bounds in the frame Shear acts in ([`BoxAxes::bounds_for`]); only Shear reads
    /// them.
    bounds: Rect,
    /// How a Rotate drag snaps to the angle ticks ([`rotate_for_drag_ticked`]).
    ticks: TickSnap,
    /// The levels a Rotate drag snaps to ([`rotate_for_drag_ticked`]); `None` snaps to none.
    level: Option<LevelTurn<'a>>,
    /// Ctrl while rotating: the line from the pivot to the pointer locks to the nearest horizontal
    /// or vertical direction ([`rotate_for_drag_axis`]); Shift, the ticks and the levels give way.
    ctrl: bool,
}

/// What [`TransformTool::solve_sample`] worked out for a drag sample.
struct Solved {
    /// The angle the tool acts along ([`BoxAxes::angle_for`]).
    angle: f64,
    /// The two readout values of [`TransformTool::solve`].
    a: f64,
    b: f64,
    /// The drag transforms a copy.
    copy: bool,
}

/// The first point of a Reflect axis set by a click, waiting for the second point, with the
/// selection and the document revision it was set for.
#[derive(Clone, Debug)]
struct Axis {
    first: Point,
    objects: Vec<NodeId>,
    anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    revision: (u64, u64),
}

/// The selection (objects, anchors, segments and guides) whose bounding box stays shown after a
/// `B`-toggle Rotate drag commits.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShownBox {
    objects: Vec<NodeId>,
    anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    segments: BTreeMap<NodeId, BTreeSet<SegmentRef>>,
    guides: Vec<NodeId>,
}

pub struct TransformTool {
    kind: TransformKind,
    /// Custom reference point and the selection it was set for.
    origin: Option<(Point, Vec<NodeId>)>,
    /// Reflect: the axis whose second point the next click sets.
    axis: Option<Axis>,
    /// Where the dashed line of an axis waiting for its second point ends while hovering: the snapped
    /// pointer, or with Shift its place on the nearest 45° step ([`axis_vector`]).
    axis_to: Option<Point>,
    drag: Option<Drag>,
    /// Where the dashed line from the reference point ends during a Rotate or Reflect drag
    /// ([`TransformTool::guide_end`]).
    guide: Option<Point>,
    measure: Option<(Point, String)>,
    /// What the Info panel shows for the drag in progress.
    readout: Option<Readout>,
    /// Snap feedback while hovering (an "anchor", "center", "path" or guide label), and for the
    /// dragged pointer.
    hover: Vec<Overlay>,
    /// The object the hovering pointer or the dragged reference point snapped to
    /// ([`Tool::hover_object`]).
    snapped: SnappedObject,
    /// What the dragged pointer snaps to, gathered when the drag begins.
    snap: Option<PointSnap>,
    /// What the dragged reference point snaps to, and the options it was gathered for
    /// ([`TransformTool::snap_dragged_point`]).
    point_snap: Option<(PointSnapOptions, PointSnap)>,
    /// The levels a Rotate drag snaps to (Level Guides While Rotating), gathered when the drag
    /// begins from the anchors it turns.
    level: Option<LevelSnap>,
    /// With anchors selected with Direct Selection, the levels of the whole objects, which an Alt
    /// drag copies and turns.
    copy_level: Option<LevelSnap>,
    /// Selected objects and anchors whose bounding box stays shown after a `B`-toggle Rotate drag commits.
    shown_box: Option<ShownBox>,
}

/// The options a dragged reference point's targets are gathered with
/// ([`TransformTool::snap_dragged_point`]).
#[derive(Clone, Copy, PartialEq)]
struct PointSnapOptions {
    /// Smart Guides, Snap to Point, the grid and pixels snapping, the guides shown and the templates
    /// hidden.
    view: [bool; 7],
    /// The Smart Guides and the Snap to Point distance.
    tolerances: [f64; 2],
    /// How the lines and labels that show where it lands are drawn.
    style: GuideStyle,
}

/// The selected objects and ruler guides, which a reference point set by a click belongs to.
fn selected_ids(cx: &ToolContext) -> Vec<NodeId> {
    cx.selection.objects.iter().chain(&cx.selection.guides).copied().collect()
}

fn about(o: Point, a: Affine) -> Affine {
    Affine::translate(o.to_vec2()) * a * Affine::translate(-o.to_vec2())
}

/// The transform `m` of the selection (of a copy with `copy`): of the anchors selected with Direct
/// Selection alone, when there are some. A shear keeps the boxes' angles (it slants the axes
/// instead of turning them). `each`: Transform Each applied at the press, so without `copy` and
/// `backquote`, `m` is the key object's transform.
fn preview(cx: &ToolContext, kind: TransformKind, m: Affine, copy: bool, backquote: bool, each: bool) -> Action {
    let mut params = json!({ "matrix": matrix_json(m), "copy": copy });
    if each && !copy && !backquote {
        mark_each(&mut params);
    } else {
        params["anchors"] = json!(true);
    }
    if backquote {
        params["objects"] = json!(false);
        params["patterns"] = json!(true);
    }
    if kind == TransformKind::Shear {
        params["keepBoxAngle"] = json!(true);
    }
    Action::Preview("object.transform".into(), transform_on_canvas(cx, params))
}

/// The largest turn (degrees) of a bounding box that counts as none.
const NO_TURN: f64 = 1e-6;

/// The turn of only the selection's bounding box by `deg` (counter-clockwise degrees). With no turn
/// the document stays as it is: `object.rotateBoundingBox` gives every object the angle of the
/// selection's box, so it would change objects whose boxes have other angles.
fn preview_box(cx: &ToolContext, deg: f64) -> Action {
    if deg.abs() <= NO_TURN {
        return preview(cx, TransformKind::Rotate, Affine::IDENTITY, false, false, false);
    }
    Action::Preview("object.rotateBoundingBox".into(), json!({ "angle": deg }))
}

/// The selected objects whose boxes `object.rotateBoundingBox` turns: no layers, and none with an
/// object of a symbol instance's art selected.
fn box_ids(cx: &ToolContext) -> Vec<NodeId> {
    if cx.selection.symbol_part.is_some() {
        return vec![];
    }
    let objects: Vec<NodeId> = cx.selection.objects.iter().copied().filter(|&id| cx.doc.node(id).is_some_and(|n| !n.is_layer())).collect();
    vectorcraft_doc::hit::outermost(cx.doc, &objects)
}

/// The bounding box of the selected objects turned by `deg` from its angle before the drag. It is
/// measured on the document as it was then, which has the angle also with Real-time Drawing off.
fn turned_box(cx: &ToolContext, deg: f64) -> Option<OrientedBox> {
    let ids = box_ids(cx);
    let before = cx.interaction_doc.unwrap_or(cx.doc);
    let mut drawn = vectorcraft_doc::hit::drawn_document(before, cx.selection.objects.iter().copied());
    if deg.abs() > NO_TURN {
        let angle = craft_geom::normalize_deg(drawn.bbox_angle(&ids) + deg);
        for &id in &ids {
            if let Some(node) = drawn.to_mut().node_mut(id) {
                node.bbox_angle = angle;
            }
        }
    }
    vectorcraft_effects::preview::box_bounds_with(&drawn, &ids, cx.bounds_measure(), false)
}

/// The dashed outline of `obox` with hollow handles at its corners and the middles of its sides.
fn box_overlays(obox: OrientedBox) -> Vec<Overlay> {
    let color = super::CYAN;
    let corners = obox.corners();
    let middles = [0, 1, 2, 3].map(|i: usize| corners[i].midpoint(corners[(i + 1) % 4]));
    let mut path = craft_geom::BezPath::new();
    path.move_to(corners[0]);
    for corner in &corners[1..] {
        path.line_to(*corner);
    }
    path.close_path();
    let handles = corners.into_iter().chain(middles).map(|p| Overlay::Anchor { p, color, filled: false, size: 6.0 });
    std::iter::once(Overlay::Path { path, color, width: 1.5, dashed: true }).chain(handles).collect()
}

/// Reflection across the line through the origin at angle `theta` (radians, screen space).
pub fn reflect_matrix(o: Point, theta: f64) -> Affine {
    about(o, Affine::rotate(theta) * Affine::scale_non_uniform(1.0, -1.0) * Affine::rotate(-theta))
}

/// The page angle (counter-clockwise degrees) of the horizontal or vertical axis of a bounding box
/// turned by `angle`, as `object.shear` takes its `axis`: 0 and 90 for a box square to the page.
fn shear_axis(angle: f64, horizontal: bool) -> f64 {
    craft_geom::normalize_deg(if horizontal { angle } else { angle + 90.0 })
}

/// The Reflect axis drawn along `v` (from its first point to the pointer). With `shift` it turns, at
/// the same length, to the nearest 45° step from the page's axes.
fn axis_vector(v: Vec2, shift: bool) -> Vec2 {
    if shift { craft_geom::constrain_angle(v, 45.0) } else { v }
}

/// The direction of the Reflect axis drawn along `v` ([`axis_vector`]): the page's vertical one while
/// the pointer is on the first point.
fn axis_direction(v: Vec2) -> Vec2 {
    if v.hypot() < 1e-9 { Vec2::new(0.0, 1.0) } else { v }
}

/// How far (in screen pixels) the line of an axis drawn with one drag runs from its first point each
/// way: past the edges of any view.
const AXIS_REACH: f64 = 100_000.0;

/// The notice a one-drag axis that drew no line sends itself after its cancel ([`Action::Notify`]), so
/// that the axis an earlier click started keeps waiting.
const AXIS_DRAG_CANCELED: &str = "axisDragCanceled";

impl TransformTool {
    pub fn new(kind: TransformKind) -> Self {
        Self {
            kind,
            origin: None,
            axis: None,
            axis_to: None,
            drag: None,
            guide: None,
            measure: None,
            readout: None,
            hover: vec![],
            snapped: SnappedObject::default(),
            snap: None,
            point_snap: None,
            level: None,
            copy_level: None,
            shown_box: None,
        }
    }

    /// The first point of the Reflect axis waiting for its second point, when it was set for the
    /// current selection (objects and anchors) and nothing in the document or the selection has
    /// changed since, so a selection changed and then changed back does not bring it back.
    fn axis_first(&self, cx: &ToolContext) -> Option<Point> {
        self.axis
            .as_ref()
            .filter(|a| !a.objects.is_empty() && a.revision == cx.revision && a.objects == cx.selection.objects && a.anchors == cx.selection.anchors)
            .map(|a| a.first)
    }

    /// Drops the Reflect axis waiting for its second point.
    fn drop_axis(&mut self) {
        self.axis = None;
        self.axis_to = None;
    }

    /// The effective reference point: the custom one if it belongs to the current selection,
    /// otherwise the center of its bounds square to the page (Scale and Reflect, as in their menu
    /// commands) or of its bounding box, rotated with rotated objects (Rotate and Shear). With ruler
    /// guides selected, it is the center of the page bounds and the guides' lines together. With
    /// Transform Each it is the center of the key object's bounds or box. The
    /// Rotate tool turns a single selected live shape about the center it was drawn about
    /// ([`crate::select::single_shape_center`]).
    pub fn reference_point(&self, cx: &ToolContext) -> Option<Point> {
        if let Some((p, ids)) = &self.origin
            && *ids == selected_ids(cx)
            && !ids.is_empty()
        {
            return Some(*p);
        }
        if self.kind == TransformKind::Rotate
            && let Some(c) = crate::select::single_shape_center(cx.doc, cx.selection)
        {
            return Some(c);
        }
        // Anchors selected with Direct Selection transform alone, about their own centre.
        if let Some(b) = vectorcraft_effects::preview::drawn_anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure()) {
            return Some(b.center());
        }
        if self.acts_on_page() || !self.guide_lines(cx).is_empty() {
            self.bounds(cx).map(|b| b.center())
        } else {
            transform_selection_box(cx).map(|b| b.center())
        }
    }

    /// Does the tool act along the page's axes about the center of the page bounds, also while the
    /// bounding box is turned?
    fn acts_on_page(&self) -> bool {
        matches!(self.kind, TransformKind::Scale | TransformKind::Reflect)
    }

    /// [`Self::reference_point`] for the dialog, whose command transforms the selection as one.
    fn dialog_point(&self, cx: &ToolContext) -> Option<Point> {
        as_one(cx, |cx| self.reference_point(cx))
    }

    /// The selected ruler guides the tool transforms, as the boxes of the lines they stand for
    /// ([`vectorcraft_doc::Document::guide_line`]): those that can be edited, with objects
    /// selected, and with the Rotate tool also without.
    fn guide_lines(&self, cx: &ToolContext) -> Vec<Rect> {
        if cx.selection.is_empty() && self.kind != TransformKind::Rotate {
            return vec![];
        }
        let d = cx.doc;
        let guides = cx.selection.guides.iter().filter_map(|id| d.ruler_guide(*id)).filter(|g| d.guide_editable(g));
        guides.filter_map(|g| d.guide_line(&g)).map(|(a, b)| Rect::from_points(a, b)).collect()
    }

    /// The bounds on the page of the selected objects and the lines of the guides the tool
    /// transforms: for Scale and Reflect, the bounds they act about ([`transform_page_box`]). With
    /// Transform Each, those of the key object.
    fn bounds(&self, cx: &ToolContext) -> Option<Rect> {
        let objects = if self.acts_on_page() { transform_page_box(cx) } else { transform_selection_bounds(cx) };
        self.guide_lines(cx).into_iter().fold(objects, |acc, r| Some(acc.map_or(r, |acc| acc.union(r))))
    }

    /// Gathers the levels a Rotate drag snaps to: of the anchors it turns, and of the whole objects that a copy
    /// takes when those are others. With Transform Each the drag levels the key object, and a copy the selection.
    fn begin_levels(&mut self, cx: &ToolContext, anchors: bool) {
        if self.kind != TransformKind::Rotate {
            (self.level, self.copy_level) = (None, None);
            return;
        }
        let key = transform_key(cx);
        self.level = match key {
            Some(key) => by_key(cx, key, |cx| LevelSnap::begin(cx, true)),
            None => LevelSnap::begin(cx, true),
        };
        self.copy_level = if anchors || key.is_some() { LevelSnap::begin(cx, false) } else { None };
    }

    /// Is there anything selected for the tool to transform?
    fn has_target(&self, cx: &ToolContext) -> bool {
        !cx.selection.is_empty() || !self.guide_lines(cx).is_empty()
    }

    /// Transform for dragging from `start` to `p` about `o`; returns the matrix and a readout. `shift`
    /// turns Rotate in steps of 45°.
    pub fn matrix_for(&self, o: Point, start: Point, p: Point, shift: bool, bounds: Rect) -> (Affine, String) {
        self.matrix_in(0.0, o, start, p, shift, bounds)
    }

    /// [`TransformTool::matrix_for`] with the bounding box turned by `angle` (counter-clockwise
    /// degrees) and `bounds` in that turned frame: Shear slants along the box's own width or height.
    /// The other tools do not read `angle`: Scale stretches along the page's axes, and Reflect's
    /// default axis and Shift's 45° steps start from them.
    pub fn matrix_in(&self, angle: f64, o: Point, start: Point, p: Point, shift: bool, bounds: Rect) -> (Affine, String) {
        let shift_step = crate::rotation_step::DEFAULT_SHIFT;
        let drag = SolveDrag { start, p, moved: p - start, shift, shift_step, bounds, ticks: TickSnap::NONE, level: None, ctrl: false };
        let (m, a, b) = self.solve(angle, o, drag);
        (m, self.label(angle, a, b))
    }

    /// The canvas label for the two values [`Self::solve`] gives with the bounding box turned by
    /// `angle`.
    fn label(&self, angle: f64, a: f64, b: f64) -> String {
        match self.kind {
            TransformKind::Rotate => format!("{:.1}°", -a),
            TransformKind::Reflect => format!("{a:.1}°"),
            TransformKind::Scale => format!("W: {:.1}%\nH: {:.1}%", a * 100.0, b * 100.0),
            TransformKind::Shear => format!("{:.1}°", if a == shear_axis(angle, true) { b } else { -b }),
        }
    }

    /// What the Info panel shows for the transform `m` of a selection with `bounds`, with the two
    /// values [`Self::solve`] gives.
    fn readout_of(&self, m: Affine, a: f64, b: f64, bounds: Rect) -> Readout {
        let center = m * bounds.center();
        match self.kind {
            TransformKind::Rotate => Readout::Rotate { center, angle: a },
            TransformKind::Reflect => Readout::Reflect { center, angle: a },
            TransformKind::Scale => Readout::Scale { sx: a, sy: b },
            TransformKind::Shear => Readout::Shear { center, axis: a, angle: b },
        }
    }

    /// [`TransformTool::matrix_in`]'s transform, with the two values of its readout: the angle
    /// turned, in degrees counter-clockwise as `object.rotate` takes it (Rotate), the angle of the
    /// axis in degrees counter-clockwise (Reflect), the horizontal and vertical scale on the page
    /// (Scale), or the angle of the shear axis on the page ([`shear_axis`]) and the shear angle, as
    /// `object.shear` takes them (Shear).
    fn solve(&self, angle: f64, o: Point, d: SolveDrag) -> (Affine, f64, f64) {
        let SolveDrag { start, p, moved, shift, shift_step, bounds, ticks, level, ctrl } = d;
        match self.kind {
            TransformKind::Rotate => {
                let (a, deg) = if ctrl {
                    // Ctrl locks the line from the pivot to the pointer to the nearest horizontal
                    // or vertical direction; the selection turns with it. Shift, the angle ticks
                    // and the level guides give way to it.
                    let (a, deg, _) = rotate_for_drag_axis(o, start, p);
                    (a, deg)
                } else {
                    rotate_for_drag_ticked(o, start, p, shift.then_some(shift_step), ticks, level)
                };
                (a, deg, 0.0)
            }
            TransformKind::Reflect => {
                let v = axis_direction(axis_vector(p - o, shift));
                let theta = v.y.atan2(v.x);
                (reflect_matrix(o, theta), craft_geom::normalize_deg(-theta.to_degrees()), 0.0)
            }
            TransformKind::Scale => {
                let d0 = start - o;
                let d1 = p - o;
                let ratio = |a: f64, b: f64| if a.abs() > 1e-6 { b / a } else { 1.0 };
                let (mut sx, mut sy) = (ratio(d0.x, d1.x), ratio(d0.y, d1.y));
                // Shift: a drag within 22.5° of an axis scales along that axis alone, a diagonal
                // one uniformly (#6324). The pointer's own movement decides; a snapped press can
                // otherwise turn a level drag diagonal. A drag that starts level with the reference
                // point on that axis has nothing to scale it by, so it stays uniform.
                let axis_angle = moved.y.abs().atan2(moved.x.abs()).to_degrees();
                let along = moved.hypot() > 1e-9;
                if shift && along && axis_angle <= 22.5 && d0.x.abs() > 1e-6 {
                    sy = 1.0;
                } else if shift && along && axis_angle >= 67.5 && d0.y.abs() > 1e-6 {
                    sx = 1.0;
                } else if shift {
                    let l2 = d0.hypot2();
                    let k = if l2 > 1e-12 { d1.dot(d0) / l2 } else { 1.0 };
                    sx = k;
                    sy = k;
                }
                let clamp = |s: f64| if s.abs() < 1e-4 { 1e-4f64.copysign(s) } else { s };
                let (sx, sy) = (clamp(sx), clamp(sy));
                (about(o, Affine::scale_non_uniform(sx, sy)), sx, sy)
            }
            TransformKind::Shear => {
                // The shear axis is the box axis nearest the drag direction. Shift keeps the drag on
                // that axis and locks the box's width (vertical shear) or height (horizontal shear).
                let frame = OrientedBox { angle, rect: Rect::ZERO };
                let (o, start, p) = (frame.to_local(o), frame.to_local(start), frame.to_local(p));
                let mut d = p - start;
                if shift {
                    if d.x.abs() >= d.y.abs() {
                        d.y = 0.0;
                    } else {
                        d.x = 0.0;
                    }
                }
                let horizontal = d.x.abs() >= d.y.abs();
                let lever = |a: f64, fallback: f64| if a.abs() > 1e-3 { a } else { fallback.max(1.0) };
                let shear_k = |horizontal: bool| {
                    if horizontal { d.x / lever(start.y - o.y, bounds.height() / 2.0) } else { d.y / lever(start.x - o.x, bounds.width() / 2.0) }
                };
                let mut k = shear_k(horizontal);
                let mut m = if horizontal {
                    about(o, Affine::new([1.0, 0.0, k, 1.0, 0.0, 0.0]))
                } else {
                    about(o, Affine::new([1.0, k, 0.0, 1.0, 0.0, 0.0]))
                };
                if shift {
                    let (size0, size1) = if horizontal {
                        (bounds.height(), m.transform_rect_bbox(bounds).height())
                    } else {
                        (bounds.width(), m.transform_rect_bbox(bounds).width())
                    };
                    if size1 > 1e-9 && (size1 - size0).abs() > 1e-6 {
                        k *= size0 / size1;
                        m = if horizontal {
                            about(o, Affine::new([1.0, 0.0, k, 1.0, 0.0, 0.0]))
                        } else {
                            about(o, Affine::new([1.0, k, 0.0, 1.0, 0.0, 0.0]))
                        };
                    }
                }
                let slant = if horizontal { -k.atan() } else { k.atan() };
                (frame.conjugate(m), shear_axis(angle, horizontal), slant.to_degrees())
            }
        }
    }

    /// Where the dashed line from the reference point `o` ends for the drag `d`, where `a` is the
    /// first of the two readout values [`Self::solve`] gives for it: as far from `o` as the pointer,
    /// along the axis the selection reflects across (Reflect), or along the pressed direction turned
    /// as the selection turns (Rotate). With the pointer on `o` the line has no length. Scale and
    /// Shear draw no such line.
    fn guide_end(&self, o: Point, d: SolveDrag, a: f64) -> Option<Point> {
        match self.kind {
            TransformKind::Reflect => Some(o + axis_vector(d.p - o, d.shift)),
            TransformKind::Rotate => Some(o + Vec2::from_angle((d.start - o).atan2() - a.to_radians()) * d.p.distance(o)),
            TransformKind::Scale | TransformKind::Shear => None,
        }
    }

    /// Ends the drag, its snapping and readouts with it.
    fn end_drag(&mut self) -> Option<Drag> {
        self.guide = None;
        self.measure = None;
        self.readout = None;
        self.snap = None;
        self.point_snap = None;
        (self.level, self.copy_level) = (None, None);
        self.clear_hover();
        self.drag.take()
    }

    /// Drops the snap feedback, with the object it outlines.
    fn clear_hover(&mut self) {
        self.hover.clear();
        self.snapped = SnappedObject::default();
    }

    /// The pointer hovers at `p`: the guides of what a click there snaps to, and where it snaps.
    fn hover_at(&mut self, cx: &ToolContext, p: Point) -> Point {
        self.clear_hover();
        if !self.has_target(cx) {
            return p;
        }
        let (point, guides, owner) = snap_reference_point_onto(cx, p);
        self.hover = guides;
        self.snapped = SnappedObject::new(cx, p, owner);
        point
    }

    /// Snap a dragged reference point and refresh the targets when the snap options change.
    fn snap_dragged_point(&mut self, cx: &ToolContext, p: Point) -> (Point, Vec<Overlay>, Option<NodeId>) {
        let pixels = cx.snaps_to_pixel(PixelOp::Drawing);
        let options = PointSnapOptions {
            view: [
                cx.smart_guides,
                cx.snap_to_point,
                cx.snap_to_grid,
                cx.grid_overrides_snap_targets(),
                pixels,
                cx.guides_visible,
                cx.hide_templates,
            ],
            tolerances: [cx.snapping_tolerance, cx.snap_tolerance],
            style: GuideStyle::of(cx),
        };
        if self.point_snap.as_ref().is_none_or(|(o, _)| *o != options) {
            self.point_snap = Some((options, PointSnap::reference_point(cx)));
        }
        self.point_snap.as_ref().map_or((p, vec![], None), |(_, s)| s.snap_onto(cx, p))
    }

    fn dialog(&self, o: Point) -> Action {
        Action::Dialog(self.kind.id().into(), self.kind.dialog_fields(o))
    }

    /// Is `p` on the reference point, close enough for a press there to drag the point? Not with a tool
    /// whose drags draw an axis from where they start ([`Self::draws_axis`]).
    fn on_reference_point(&self, cx: &ToolContext, p: Point) -> bool {
        !self.draws_axis(cx) && self.reference_point(cx).is_some_and(|r| p.distance(r) <= cx.tol(GRAB_REFERENCE_POINT))
    }

    /// Does a drag draw a Reflect axis from the point it starts on
    /// ([`ToolContext::reflect_drag_draws_axis`])?
    fn draws_axis(&self, cx: &ToolContext) -> bool {
        self.kind == TransformKind::Reflect && cx.reflect_drag_draws_axis
    }

    /// Ends the axis the finished drag `d` drew, or one that was waiting for its second point. After
    /// an axis drawn from the pressed point the reference point is the default one again.
    fn use_up_axis(&mut self, d: &Drag) {
        self.drop_axis();
        if d.draws_axis {
            self.origin = None;
        }
    }

    /// The dashed line of the drag `d` to `to` ([`Self::guide_end`]), and for an axis drawn from the
    /// pressed point the line across the view, dashed from that point each way.
    fn guide_overlays(&self, cx: &ToolContext, d: &Drag, to: Point) -> Vec<Overlay> {
        let origin = d.origin();
        let line = |b: Point| Overlay::Line { a: origin, b, color: super::CYAN, dashed: true };
        if !d.draws_axis {
            return vec![line(to)];
        }
        let reach = axis_direction(to - origin).normalize() * cx.tol(AXIS_REACH);
        vec![line(origin + reach), line(origin - reach)]
    }

    /// When Rotate's Ctrl axis lock is on, a release whose raw position or Ctrl state differs from
    /// the last drag is one more drag: run the same snapping and solving as the drag branch before
    /// `end_drag` clears the snap state. Letting go of Ctrl gives the free angle, and a drag that
    /// snapped to an anchor keeps that snap when the up is at a slightly different position. The
    /// same goes for a release with Ctrl that changes the pivot ([`Drag::reference_for`]), whose line
    /// locks about the new one, and for a Shift let go or pressed since B worked the turn out
    /// ([`Drag::by_key`]).
    fn release_as_drag(&mut self, cx: &ToolContext, ev: &PointerEvent, p: Point) -> bool {
        let Some(mut d) = self.drag else { return false };
        if !d.began || d.pivot || d.draws_no_line(cx) {
            return false;
        }
        let lock_on = self.kind == TransformKind::Rotate && cx.smart_guides && cx.rotation_ctrl_axis_lock;
        let ctrl = lock_on && ev.mods.ctrl;
        let origin = d.reference_for(cx.drag_copies(ev.mods.alt, d.copies), ev.backquote).origin;
        let pivot_changed = ctrl && origin != d.origin();
        let lock_changed = lock_on && (p != d.raw_pointer || ctrl != d.ctrl || pivot_changed);
        let shift_changed = d.by_key && ev.mods.shift != d.shift;
        if !lock_changed && !shift_changed {
            return false;
        }
        let raw = p;
        let moved = raw - d.start;
        let (snapped, guides, hit) = if ctrl {
            (axis_snap_point(origin, raw).unwrap_or(raw), vec![], true)
        } else {
            self.snap.as_ref().map_or((raw, vec![], false), |s| s.snap_hit(cx, raw))
        };
        (d.pointer, d.raw_pointer, d.moved, d.ctrl, d.pulled) = (snapped, raw, moved, ctrl, hit);
        self.hover = guides;
        self.solve_sample(cx, ev, &mut d);
        self.drag = Some(d);
        true
    }

    /// Works out the transform of `d`, whose pointer is where `ev` has it, with the keys of `ev`, and
    /// adds the level guides and the dashed line that show it.
    fn solve_sample(&mut self, cx: &ToolContext, ev: &PointerEvent, d: &mut Drag) -> Solved {
        // A bounding box is not copied. The art's own state is kept for when B turns the art again.
        let copy = !d.box_only && cx.drag_copies(ev.mods.alt, d.copies);
        if !d.box_only {
            d.copies = copy;
        }
        let Reference { origin, bounds, axes } = d.reference_for(copy, ev.backquote);
        // A pointer on a point, a pixel or the grid keeps that place: the angle ticks pull
        // only a pointer nothing else has.
        d.ticks = if d.pulled { TickSnap::NONE } else { TickSnap::rotation(cx) };
        // The levels do not pull such a pointer either, but their lines still show when the
        // turn lies level. A backquote drag, which turns only pattern tiles, and a drag that turns
        // only the bounding box get neither. With anchors selected, an Alt drag turns a copy of the
        // whole objects.
        let levels = if copy && (axes.anchors || d.whole.is_some()) { self.copy_level.as_ref() } else { self.level.as_ref() };
        let shown = levels.filter(|_| !ev.backquote && !d.box_only);
        // Release can change which anchors turn or switch from pattern tiles to artwork.
        let sample = levels.or(self.level.as_ref()).or(self.copy_level.as_ref()).and_then(|l| l.at(cx));
        d.level_settings = sample.map(LevelTurn::settings);
        let angle = axes.angle_for(copy, ev.backquote);
        (d.shift, d.shift_step, d.backquote) = (ev.mods.shift, cx.rotation_shift_step, ev.backquote);
        let drag = SolveDrag {
            start: d.pick,
            p: d.pointer,
            moved: d.moved,
            shift: d.shift,
            shift_step: d.shift_step,
            bounds: axes.bounds_for(angle, bounds),
            ticks: d.ticks,
            level: sample.filter(|_| shown.is_some() && !d.pulled),
            ctrl: d.ctrl,
        };
        let (m, a, b) = self.solve(angle, origin, drag);
        if let (TransformKind::Rotate, Some(level)) = (self.kind, shown.filter(|_| !d.ctrl)) {
            self.hover.extend(level.overlays(cx, origin, a));
        }
        self.guide = self.guide_end(origin, drag, a);
        (d.last, d.turned) = (m, a);
        Solved { angle, a, b, copy }
    }

    /// B switches a Rotate drag between turning the bounding box and turning the artwork.
    /// It does nothing during a reference point drag, with only ruler guides selected, or with
    /// an object of a symbol instance's art selected.
    fn toggle_box_only(&mut self, cx: &ToolContext, mods: Mods) -> Vec<Action> {
        let Some(d) = self.drag.as_mut().filter(|d| !d.pivot && d.boxed) else { return vec![] };
        d.box_only = !d.box_only;
        if !d.began {
            return vec![];
        }
        let ev = PointerEvent { kind: PointerKind::Drag, pos: d.raw_pointer, mods, backquote: d.backquote, pressure: 1.0, pen: None };
        let actions = self.pointer(cx, &ev);
        if let Some(d) = &mut self.drag {
            d.by_key = true;
        }
        actions
    }

    /// Whether the kept post-release bounding box belongs to the current selection (objects, anchors, segments and guides).
    fn shown_box_matches(&self, cx: &ToolContext) -> bool {
        self.shown_box.as_ref().is_some_and(|shown| {
            shown.objects == cx.selection.objects
                && shown.anchors == cx.selection.anchors
                && shown.segments == cx.selection.segments
                && shown.guides == cx.selection.guides
                && cx.selection.symbol_part.is_none()
                && cx.selection.objects.iter().any(|&id| cx.doc.node(id).is_some_and(|n| !n.is_layer()))
        })
    }

    /// Forgets the kept post-release bounding box once the selection differs from it.
    fn drop_stale_shown_box(&mut self, cx: &ToolContext) {
        if self.shown_box.is_some() && !self.shown_box_matches(cx) {
            self.shown_box = None;
        }
    }

    /// Commits the drag when the button goes up, at `ev.pos`.
    fn pointer_up(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        // A dragged reference point lands where the pointer is released, snapped as during
        // the drag, so the release position is snapped before the drag's snap state ends.
        let released = match self.drag {
            Some(d) if d.began && d.pivot => Some(self.snap_dragged_point(cx, p).0),
            _ => None,
        };
        // A one-drag axis ends where the button goes up, with Shift as it is then.
        let axis_end = self.drag.filter(|d| d.began && d.draws_axis).map(|_| self.snap.as_ref().map_or(p, |s| s.snap_hit(cx, p).0));
        // With Rotate's Ctrl axis lock on, a release whose position or Ctrl state changed
        // is one more drag with the same snapping as the drag branch, before end_drag
        // clears the snap state. So is one whose Shift changed since B was pressed.
        let release_drag = self.release_as_drag(cx, ev, p);
        // The levels end with the drag, but its release may work out the turn again.
        let (level, copy_level) = (self.level.take(), self.copy_level.take());
        let Some(mut d) = self.end_drag() else { return vec![] };
        if let Some(end) = axis_end {
            (d.pointer, d.moved, d.shift) = (end, p - d.start, ev.mods.shift);
        }
        if let Some(released) = released {
            // The reference point dragged to a new place, for the selection as it is. A
            // Reflect axis waiting from the old point is dropped, as a new point drops it.
            if d.revision == cx.revision {
                self.origin = Some((released, selected_ids(cx)));
                self.drop_axis();
            }
            vec![]
        } else if d.draws_no_line(cx) {
            let mut actions = vec![Action::Cancel];
            // The baseline revision changes when an outside command edits the document or selection.
            if cx.interaction_base.is_some_and(|(_, revision)| (cx.revision.0, revision) == d.revision)
                && self.axis.as_ref().is_some_and(|axis| axis.revision == d.revision)
            {
                actions.push(Action::Notify(AXIS_DRAG_CANCELED.into()));
            } else {
                self.drop_axis();
            }
            actions
        } else if d.began && d.box_only {
            // Alt makes no copy of a bounding box, and a box that did not turn records no undo step.
            if d.turned.abs() > NO_TURN {
                self.shown_box = Some(ShownBox {
                    objects: cx.selection.objects.clone(),
                    anchors: cx.selection.anchors.clone(),
                    segments: cx.selection.segments.clone(),
                    guides: cx.selection.guides.clone(),
                });
                vec![preview_box(cx, d.turned), Action::Commit]
            } else {
                vec![Action::Cancel]
            }
        } else if d.began {
            self.shown_box = None;
            // The Alt and backquote states at release decide whether the result is a copy
            // or moves only pattern tiles, and with anchors selected, whether Shear acts
            // along the box or the page and which levels pull Rotate's turn. A backquote
            // state that changed at the release changes whether the levels pull it, so the
            // turn is worked out again.
            let copy = cx.drag_copies(ev.mods.alt, d.copies);
            let level_changed = level.is_some() && !d.pulled && d.backquote != ev.backquote;
            // With Transform Each, they also change what the drag acts about.
            let Reference { origin, bounds, axes } = d.reference_for(copy, ev.backquote);
            let each = d.whole.is_some();
            let levels = if copy && (axes.anchors || each) { copy_level.as_ref() } else { level.as_ref() };
            let level = levels.filter(|_| !d.pulled && !ev.backquote);
            let m = if release_drag {
                d.last
            } else if axes.anchors || each || level_changed || axis_end.is_some() {
                let angle = axes.angle_for(copy, ev.backquote);
                self.solve(
                    angle,
                    origin,
                    SolveDrag {
                        start: d.pick,
                        p: d.pointer,
                        moved: d.moved,
                        shift: d.shift,
                        shift_step: d.shift_step,
                        bounds: axes.bounds_for(angle, bounds),
                        ticks: d.ticks,
                        level: level.zip(d.level_settings).map(|(l, settings)| l.with_settings(settings)),
                        ctrl: d.ctrl,
                    },
                )
                .0
            } else {
                d.last
            };
            // A drag draws a Reflect axis to its end, so it uses up an axis waiting for
            // its second point.
            self.use_up_axis(&d);
            vec![preview(cx, self.kind, m, copy, ev.backquote, each), Action::Commit]
        } else if d.revision != cx.revision {
            // The document or the selection changed since the press, as for a drag: the
            // release sets no reference point or Reflect axis.
            vec![]
        } else if let (TransformKind::Reflect, Some(first)) = (self.kind, self.axis_first(cx)) {
            // The second point of a Reflect axis: the selection (with Alt at the release, as
            // for a drag, a copy) reflects across the line through both points, as one undo
            // step. A click on the first point does not define a line, so the axis keeps
            // waiting.
            if d.point.distance(first) < cx.tol(3.0) {
                return vec![];
            }
            self.drop_axis();
            let copy = ev.mods.alt;
            let (m, _, _) = self.solve(
                d.reference.axes.angle,
                first,
                SolveDrag {
                    start: first,
                    p: d.point,
                    moved: d.point - first,
                    shift: ev.mods.shift,
                    shift_step: d.shift_step,
                    bounds: d.reference.bounds,
                    ticks: TickSnap::NONE,
                    level: None,
                    ctrl: false,
                },
            );
            let mirrored = preview(cx, self.kind, m, copy, ev.backquote, false);
            vec![Action::Begin(self.kind.label().into()), mirrored, Action::Commit]
        } else {
            // A click sets the reference point; with Alt, it opens the dialog too. With the
            // Reflect tool, a plain click also sets the first point of an axis.
            self.origin = Some((d.point, selected_ids(cx)));
            self.drop_axis();
            if d.alt {
                vec![self.dialog(d.point)]
            } else {
                if self.kind == TransformKind::Reflect {
                    self.axis = Some(Axis {
                        first: d.point,
                        objects: cx.selection.objects.clone(),
                        anchors: cx.selection.anchors.clone(),
                        revision: cx.revision,
                    });
                }
                vec![]
            }
        }
    }
}

impl Tool for TransformTool {
    fn id(&self) -> &'static str {
        self.kind.id()
    }

    fn busy(&self) -> bool {
        self.drag.is_some_and(|d| d.began)
    }

    fn rotating_box_only(&self) -> Option<bool> {
        self.drag.filter(|d| d.boxed && d.transforming()).map(|d| d.box_only)
    }

    /// A one-drag Reflect sample shows the original while it moves the art.
    fn shows_original(&self) -> bool {
        self.drag.is_some_and(|d| d.draws_axis && d.last != Affine::IDENTITY && !d.copies && !d.backquote)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.drag.is_none() {
            self.clear_hover();
            self.axis_to = None;
        }
    }

    /// The object the hovered or dragged reference point lands on.
    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<HoverTarget> {
        self.snapped.at(cx, p).map(HoverTarget::object)
    }

    fn readout(&self, _cx: &ToolContext) -> Option<Readout> {
        self.readout.clone()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        // A transforming Alt drag temporarily selects its preview copy; wait until it ends or cancels.
        if !self.drag.is_some_and(|d| d.transforming()) {
            self.drop_stale_shown_box(cx);
        }
        let p = ev.pos;
        match ev.kind {
            PointerKind::Down => {
                let axis = self.axis_first(cx);
                let Some(reference) = Reference::of(self, cx, axis) else { return vec![] };
                self.clear_hover();
                let ((pick, _), (point, _)) = (snap_pick(cx, p), snap_reference_point(cx, p));
                // Alt: decided on release. A click sets the point and opens the dialog; a drag
                // transforms a copy about the reference point as it was. With a Reflect axis waiting
                // for its second point, a drag draws the axis from its first point.
                self.axis_to = None;
                let pivot = self.on_reference_point(cx, p);
                let whole = transform_key(cx).and_then(|_| as_one(cx, |cx| Reference::of(self, cx, axis)));
                self.drag = Some(Drag {
                    start: p,
                    pick,
                    point,
                    reference,
                    whole,
                    began: false,
                    alt: ev.mods.alt,
                    copies: false,
                    pointer: p,
                    raw_pointer: p,
                    shift: false,
                    ctrl: false,
                    shift_step: cx.rotation_shift_step,
                    boxed: self.kind == TransformKind::Rotate && !box_ids(cx).is_empty(),
                    box_only: false,
                    turned: 0.0,
                    by_key: false,
                    moved: Vec2::ZERO,
                    last: Affine::IDENTITY,
                    revision: cx.revision,
                    pivot,
                    draws_axis: self.draws_axis(cx),
                    ticks: TickSnap::NONE,
                    level_settings: None,
                    pulled: false,
                    backquote: false,
                });
                vec![]
            }
            PointerKind::Drag => {
                let Some(mut d) = self.drag else { return vec![] };
                let mut out = vec![];
                if !d.began {
                    if p.distance(d.start) < cx.tol(3.0) {
                        return out;
                    }
                    // The document or the selection changed since the press: its reference point
                    // (or Reflect axis) belongs to the selection as it was, so the press is dropped.
                    if d.revision != cx.revision {
                        self.end_drag();
                        return out;
                    }
                    d.began = true;
                    if d.draws_axis {
                        d.act_about(d.point);
                    }
                    if !d.pivot {
                        // The selection moves, so only the other objects are targets. The Scale tool's
                        // drag scales; the others move the art about the reference point.
                        let targets = || Targets::collect(cx.snap_art(), &cx.selection.objects, None);
                        self.snap =
                            Some(if self.kind == TransformKind::Scale { PointSnap::scaling(cx, targets) } else { PointSnap::moving(cx, targets) });
                        self.begin_levels(cx, d.reference.axes.anchors);
                        out.push(Action::Begin(self.kind.label().into()));
                    }
                }
                if d.pivot {
                    // Dragging the reference point moves it and records nothing in the document.
                    let (point, guides, owner) = self.snap_dragged_point(cx, p);
                    self.hover = guides;
                    self.snapped = SnappedObject::new(cx, p, owner);
                    d.pointer = point;
                    self.drag = Some(d);
                    return out;
                }
                let raw = p;
                let moved = raw - d.start;
                // Ctrl while rotating locks the line from the pivot to the pointer to the nearest
                // horizontal or vertical direction: the pointer is pulled onto that axis and the
                // smart-guide pointer snap, the angle ticks and the level guides give way to it.
                // Gated by Smart Guides › Ctrl Locks the Rotation Line to an Axis (off by default).
                // With Transform Each, a copy, a pattern-only turn and a turn of only the bounding box have
                // another pivot than the drag.
                let ctrl = self.kind == TransformKind::Rotate && cx.smart_guides && cx.rotation_ctrl_axis_lock && ev.mods.ctrl;
                let copy = cx.drag_copies(ev.mods.alt, d.copies);
                let Reference { origin, bounds: page, .. } = d.reference_for(copy, ev.backquote);
                let (p, guides, hit) = if ctrl {
                    (axis_snap_point(origin, raw).unwrap_or(raw), vec![], true)
                } else {
                    self.snap.as_ref().map_or((raw, vec![], false), |s| s.snap_hit(cx, raw))
                };
                (d.pointer, d.raw_pointer, d.moved, d.ctrl, d.pulled) = (p, raw, moved, ctrl, hit);
                self.hover = guides;
                if d.draws_no_line(cx) {
                    d.last = Affine::IDENTITY;
                    self.drag = Some(d);
                    (self.guide, self.measure, self.readout) = (None, None, None);
                    out.push(preview(cx, self.kind, d.last, false, false, d.whole.is_some()));
                    return out;
                }
                let Solved { angle, a, b, copy } = self.solve_sample(cx, ev, &mut d);
                d.by_key = false;
                self.drag = Some(d);
                self.measure = Some((ev.pos, self.label(angle, a, b)));
                // The art keeps its place while only the bounding box turns.
                let (m, action) = if d.box_only {
                    (Affine::IDENTITY, preview_box(cx, a))
                } else {
                    (d.last, preview(cx, self.kind, d.last, copy, ev.backquote, d.whole.is_some()))
                };
                self.readout = Some(self.readout_of(m, a, b, page));
                out.push(action);
                out
            }
            PointerKind::Up => self.pointer_up(cx, ev),
            PointerKind::DoubleClick => {
                self.end_drag();
                self.drop_axis();
                match self.dialog_point(cx) {
                    Some(o) => vec![self.dialog(o)],
                    None => vec![],
                }
            }
            PointerKind::TripleClick => vec![],
            PointerKind::Move => {
                if self.drag.is_none() {
                    let point = self.hover_at(cx, p);
                    // The line shown is the one a click here reflects across.
                    self.axis_to = self.axis_first(cx).map(|first| first + axis_vector(point - first, ev.mods.shift));
                    // Shift can turn the axis off the object the point snapped to.
                    if self.axis_to.is_some_and(|to| to.distance(point) > cx.tol(0.5)) {
                        self.snapped = SnappedObject::default();
                    }
                }
                vec![]
            }
        }
    }

    /// Keeps the waiting axis current after cancel restores the document and advances its revision.
    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if what == AXIS_DRAG_CANCELED
            && let Some(axis) = &mut self.axis
        {
            axis.revision = cx.revision;
        }
    }

    /// Rotate takes B from the press on, so B chooses the Paintbrush only between its drags.
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.kind == TransformKind::Rotate && self.drag.is_some() && key == ToolKey::Letter('b')
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Letter('b') if self.kind == TransformKind::Rotate => self.toggle_box_only(cx, mods),
            // Escape cancels a drag, and drops the Reflect axis the drag was drawing from too.
            // Escape while dragging the reference point leaves the point where it was.
            ToolKey::Escape if self.busy() => {
                let transforming = self.end_drag().is_some_and(|d| d.transforming());
                self.drop_axis();
                if transforming { vec![Action::Cancel] } else { vec![] }
            }
            // Escape drops a Reflect axis waiting for its second point, and a press not yet
            // released with it, so the release sets no point; the reference point stays.
            ToolKey::Escape if self.axis.is_some() => {
                self.end_drag();
                self.drop_axis();
                vec![]
            }
            // Enter opens the dialog. A press not yet a drag ends with it, so its release sets no
            // reference point or Reflect axis behind the dialog.
            ToolKey::Enter => {
                if !self.busy() {
                    self.end_drag();
                }
                self.drop_axis();
                self.dialog_point(cx).map(|o| vec![self.dialog(o)]).unwrap_or_default()
            }
            _ => vec![],
        }
    }

    /// A dropped press ends whether or not it became a drag, so the release the engine sends after
    /// it sets no reference point or Reflect axis; a Reflect axis waiting for its second point is
    /// dropped too, as with Escape.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.drop_axis();
        if self.end_drag().is_some_and(|d| d.transforming()) { vec![Action::Cancel] } else { vec![] }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = vec![];
        let reference = match self.drag {
            Some(d) if d.began && d.pivot => Some(d.pointer),
            Some(d) => Some(d.origin()),
            None => self.reference_point(cx),
        };
        // A drag that turns only the bounding box shows the turned box in place of the reference point;
        // once it commits, keep drawing the live bounding box until the selection changes, a normal
        // artwork drag commits, or the tool deactivates.
        if let Some(d) = self.drag.filter(|d| d.transforming() && d.box_only) {
            o.extend(turned_box(cx, d.turned).map(box_overlays).unwrap_or_default());
        } else {
            if let Some(r) = reference {
                o.extend(target_overlays(r, cx.tol(8.0)));
            }
            if !self.drag.is_some_and(|d| d.transforming()) && self.shown_box_matches(cx) {
                o.extend(cx.show_bbox.then(|| crate::select::selection_box(cx)).flatten().map(box_overlays).unwrap_or_default());
            }
        }
        o.extend(self.hover.iter().cloned());
        // Show the ring while the last drag event let the angle ticks pull the turn: Smart Guides
        // and the preference were on, and no point, pixel or grid snap pulled the pointer.
        if let (Some(d), TransformKind::Rotate) = (self.drag, self.kind)
            && d.transforming()
            && d.ticks != TickSnap::NONE
        {
            o.extend(rotation_ticks(cx, d.origin(), d.pick, d.pointer, d.ticks.step()));
        }
        if let (Some(d), Some(to)) = (self.drag, self.guide) {
            o.extend(self.guide_overlays(cx, &d, to));
        }
        // A Reflect axis waiting for its second point: a dashed line from its first point along the
        // axis a click would set.
        if self.drag.is_none()
            && let (Some(a), Some(b)) = (self.axis_first(cx), self.axis_to)
        {
            o.push(Overlay::Line { a, b, color: super::CYAN, dashed: true });
        }
        if let (Some((p, t)), true) = (&self.measure, cx.transform_tools_guides) {
            o.push(Overlay::Measure { p: past_mark(cx, *p), text: t.clone() });
        }
        o
    }

    fn cursor(&self, cx: &ToolContext, p: Point, _m: Mods) -> Cursor {
        if !self.has_target(cx) {
            return Cursor::NotAllowed;
        }
        // Over the reference point, and while dragging it: a drag there moves the point.
        let moving_point = match self.drag {
            Some(d) => d.pivot,
            None => self.on_reference_point(cx, p),
        };
        if moving_point {
            return Cursor::Move;
        }
        match self.kind {
            TransformKind::Rotate if self.busy() => Cursor::Rotate,
            _ => Cursor::Crosshair,
        }
    }

    fn options(&self) -> Value {
        match &self.origin {
            Some((p, _)) => json!({ "origin": [p.x, p.y] }),
            None => json!({ "origin": null }),
        }
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "origin" {
            self.origin = value.as_array().and_then(|a| Some((Point::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?), vec![])));
            self.drop_axis();
        }
    }

    fn ends_on_escape(&self, cx: &ToolContext) -> bool {
        self.axis_first(cx).is_some()
    }

    /// An edit, Undo or Redo made outside the tool, or another document, drops a Reflect axis
    /// waiting for its second point.
    fn history_moved(&mut self) {
        self.drop_axis();
    }

    /// `origin` is `[x, y]`, or null to clear it.
    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        if key != "origin" {
            return Err(crate::option_check::unknown(key));
        }
        let point = value.as_array().is_some_and(|a| a.len() == 2 && a.iter().all(|n| n.as_f64().is_some_and(f64::is_finite)));
        if point || value.is_null() { Ok(()) } else { Err("`origin` must be [x, y] with finite numbers, or null".into()) }
    }

    fn holds_shown_box(&self) -> bool {
        self.shown_box.is_some()
    }

    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.drop_stale_shown_box(cx);
        vec![]
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.drop_axis();
        self.shown_box = None;
        if self.end_drag().is_some_and(|d| d.transforming()) { vec![Action::Cancel] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::{selection_bounds, selection_box};
    use crate::testutil::*;
    use vectorcraft_doc::{Appearance, Node, Selection};

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }
    #[test]
    fn backquote_drag_previews_and_commits_pattern_only_for_each_transform_tool() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        for kind in [TransformKind::Rotate, TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 170.0));
            let drag = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 290.0, 210.0) });
            assert!(
                matches!(drag.as_slice(), [Action::Begin(_), Action::Preview(c, v)] if c == "object.transform" && v["objects"] == false && v["patterns"] == true),
                "{kind:?}: {drag:?}"
            );
            assert_ne!(matrix(&drag[1]), Affine::IDENTITY, "{kind:?}");
            let up = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Up, 290.0, 210.0) });
            assert!(
                matches!(up.as_slice(), [Action::Preview(_, v), Action::Commit] if v["objects"] == false && v["patterns"] == true),
                "{kind:?}: {up:?}"
            );
            let mut t = TransformTool::new(kind);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 170.0));
            t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 290.0, 210.0) });
            let up = t.pointer(&cx, &ev(PointerKind::Up, 290.0, 210.0));
            assert!(
                matches!(up.as_slice(), [Action::Preview(_, v), Action::Commit] if v.get("objects").is_none() && v.get("patterns").is_none()),
                "{kind:?}: {up:?}"
            );
            let mut t = TransformTool::new(kind);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 170.0));
            t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 290.0, 210.0) });
            assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
            assert!(t.pointer(&cx, &ev(PointerKind::Up, 290.0, 210.0)).is_empty());
        }
        let mut t = TransformTool::new(TransformKind::Scale);
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 170.0));
        let mods = Mods { alt: true, shift: true, ..Default::default() };
        let drag = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 290.0, 210.0).with_mods(mods) });
        assert!(matches!(&drag[1], Action::Preview(_, v) if v["copy"] == true && v["objects"] == false && v["patterns"] == true));
        let c = matrix(&drag[1]).as_coeffs();
        assert!((c[0] - c[3]).abs() < 1e-9);
        let up = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Up, 290.0, 210.0).with_mods(mods) });
        assert!(matches!(&up[0], Action::Preview(_, v) if v["copy"] == true && v["objects"] == false));
    }
    fn alt() -> Mods {
        Mods { alt: true, ..Default::default() }
    }

    fn matrix(a: &Action) -> Affine {
        let Action::Preview(c, v) = a else { panic!("not a preview: {a:?}") };
        assert_eq!(c, "object.transform");
        let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]])
    }

    #[test]
    fn rotate_drag_about_center_single_undo() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0)).is_empty());
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 250.0));
        assert_eq!(a[0], Action::Begin("Rotate".into()));
        // Centre (150,150) is fixed; (250,150) → (150,250).
        let m = matrix(&a[1]);
        assert!((m * Point::new(150.0, 150.0)).distance(Point::new(150.0, 150.0)) < 1e-9);
        assert!((m * Point::new(250.0, 150.0)).distance(Point::new(150.0, 250.0)) < 1e-9);
        let up = t.pointer(&cx, &ev(PointerKind::Up, 150.0, 250.0));
        assert_eq!(up.last(), Some(&Action::Commit));
    }

    #[test]
    fn transform_tool_drags_use_key_object_box_and_origin_when_enabled() {
        let (mut d, key) = doc_with_rect();
        let second = d.alloc_id();
        d.insert(
            Some(d.layers[0].id),
            1,
            Node::path(second, craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), Appearance::default_art()),
        )
        .unwrap();
        let mut s = Selection::default();
        s.set([key, second]);
        s.key = Some(key);
        let p = paint();
        let c = ToolContext { transform_key_object_each: true, smart_guides: false, snap_to_point: false, snap_to_grid: false, ..cx(&d, &s, &p) };
        let key_center = Point::new(150.0, 150.0);

        for kind in [TransformKind::Rotate, TransformKind::Scale, TransformKind::Shear, TransformKind::Reflect] {
            let mut tool = TransformTool::new(kind);
            assert_eq!(tool.reference_point(&c), Some(key_center), "{kind:?}");
            assert!(tool.pointer(&c, &ev(PointerKind::Down, 180.0, 150.0)).is_empty(), "{kind:?}");
            let drag = tool.pointer(&c, &ev(PointerKind::Drag, 160.0, 180.0));
            assert!(
                matches!(drag.as_slice(), [Action::Begin(_), Action::Preview(command, _)] if command == "object.transform"),
                "{kind:?}: {drag:?}"
            );
            assert!((matrix(&drag[1]) * key_center).distance(key_center) < 1e-8, "{kind:?}: {:?}", matrix(&drag[1]));
        }
    }

    /// With Transform Each, a drag that copies or turns only pattern tiles previews what it previews with the switch off,
    /// also when Alt or the backquote key changes during the drag or at its release. The dialogs take the reference
    /// point of the whole selection, and two Reflect clicks reflect it across the chosen axis.
    #[test]
    fn copies_pattern_drags_and_dialogs_act_on_the_whole_selection() {
        let (mut d, key) = doc_with_rect();
        let second = d.alloc_id();
        let other = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
        d.insert(Some(d.layers[0].id), 1, Node::path(second, other, Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([key, second]);
        s.key = Some(key);
        let p = paint();
        let one = ToolContext { smart_guides: false, snap_to_point: false, snap_to_grid: false, ..cx(&d, &s, &p) };
        let each = ToolContext { transform_key_object_each: true, ..one };
        let drag = ev(PointerKind::Drag, 160.0, 180.0);
        let backquote = PointerEvent { backquote: true, ..drag };
        for kind in [TransformKind::Rotate, TransformKind::Scale, TransformKind::Shear, TransformKind::Reflect] {
            let run = |c: &ToolContext, events: &[PointerEvent]| {
                let mut t = TransformTool::new(kind);
                t.pointer(c, &ev(PointerKind::Down, 180.0, 150.0));
                events
                    .iter()
                    .map(|e| t.pointer(c, e).into_iter().filter(|a| matches!(a, Action::Preview(..))).collect::<Vec<_>>())
                    .collect::<Vec<_>>()
            };
            for as_one in [drag.with_mods(alt()), backquote] {
                let release = |e: PointerEvent| PointerEvent { kind: PointerKind::Up, ..e };
                let events = [as_one, drag, as_one, drag, release(as_one)];
                let (with, without) = (run(&each, &events), run(&one, &events));
                for i in [0, 2, 4] {
                    assert_eq!(with[i], without[i], "{kind:?}, event {i}");
                }
                for i in [1, 3] {
                    let [Action::Preview(_, v)] = with[i].as_slice() else { panic!("{kind:?}: {:?}", with[i]) };
                    assert_eq!(v["keyObjectEach"], true, "{kind:?}, event {i}");
                    let center = Point::new(150.0, 150.0);
                    assert!((matrix(&with[i][0]) * center).distance(center) < 1e-8, "{kind:?}, event {i}");
                }
            }
            let double_click = |c: &ToolContext| TransformTool::new(kind).pointer(c, &ev(PointerKind::DoubleClick, 180.0, 150.0));
            assert_eq!(double_click(&each), double_click(&one), "{kind:?}");
            let enter = |c: &ToolContext| TransformTool::new(kind).key(c, ToolKey::Enter, Mods::default());
            assert_eq!(enter(&each), enter(&one), "{kind:?}");
        }
        let reflect = |c: &ToolContext| {
            let mut t = TransformTool::new(TransformKind::Reflect);
            let mods = Mods::default();
            assert!(click(&mut t, c, 100.0, 200.0, mods).is_empty());
            click(&mut t, c, 400.0, 200.0, mods)
        };
        let actions = reflect(&each);
        assert_eq!(actions, reflect(&one));
        assert!((reflected(&actions, false) * Point::new(150.0, 150.0)).distance(Point::new(150.0, 250.0)) < 1e-8);
    }

    /// With Transform Each, Ctrl locks the Rotate line about the key object's center, and about the center of the
    /// selection for a copy or a pattern-only turn, also when Alt or the backquote key changes only at the release.
    #[test]
    fn ctrl_locks_the_rotate_line_about_what_transform_each_acts_about() {
        let (mut d, key) = doc_with_rect();
        let second = d.alloc_id();
        let other = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
        d.insert(Some(d.layers[0].id), 1, Node::path(second, other, Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([key, second]);
        s.key = Some(key);
        let p = paint();
        let one = ToolContext { smart_guides: true, rotation_ctrl_axis_lock: true, ..cx(&d, &s, &p) };
        let each = ToolContext { transform_key_object_each: true, ..one };
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let run = |c: &ToolContext, events: &[PointerEvent]| {
            let mut t = TransformTool::new(TransformKind::Rotate);
            t.pointer(c, &ev(PointerKind::Down, 450.0, 180.0));
            let mut actions: Vec<Action> = events.iter().flat_map(|e| t.pointer(c, e)).collect();
            assert_eq!(actions.pop(), Some(Action::Commit));
            actions.pop().unwrap()
        };
        let drag = ev(PointerKind::Drag, 170.0, 420.0).with_mods(ctrl);
        let up = PointerEvent { kind: PointerKind::Up, ..drag };
        // Straight down from the key object's center, which stays in place.
        let turned = matrix(&run(&each, &[drag, up]));
        let center = Point::new(150.0, 150.0);
        assert!((turned * center).distance(center) < 1e-8, "{turned:?}");
        let line = turned * Point::new(450.0, 180.0) - center;
        assert!(line.x.abs() < 1e-8 && line.y > 0.0, "{line:?}");
        for whole in [up.with_mods(Mods { alt: true, ..ctrl }), PointerEvent { backquote: true, ..up }] {
            let dragged = PointerEvent { kind: PointerKind::Drag, ..whole };
            let expected = run(&one, &[dragged, whole]);
            assert_eq!(run(&each, &[dragged, whole]), expected);
            assert_eq!(run(&each, &[drag, whole]), expected);
            assert_eq!(run(&each, &[dragged, up]), run(&each, &[drag, up]));
        }
    }

    /// Ctrl while rotating locks the dashed line from the pivot to the pointer to the nearest
    /// horizontal or vertical direction: the pointer is pulled onto that axis and the selection
    /// turns with the line, whichever quadrant the pointer is in.
    #[test]
    fn ctrl_locks_the_rotate_line_to_horizontal_and_vertical() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point, c.rotation_ctrl_axis_lock) = (true, false, true);
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let mut t = TransformTool::new(TransformKind::Rotate);
        // First click sets the pivot at (100, 150); the second press is level to its right.
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Up, 100.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 150.0));
        let off = |deg: f64| {
            let t = deg.to_radians();
            Point::new(100.0 + 150.0 * t.cos(), 150.0 + 150.0 * t.sin())
        };
        // 10° down-right with Ctrl: the dashed line snaps level and the selection stays put.
        let q = off(10.0);
        let a = t.pointer(&c, &ev(PointerKind::Drag, q.x, q.y).with_mods(ctrl));
        assert_eq!(a[0], Action::Begin("Rotate".into()));
        let m = matrix(&a[1]);
        assert!((m * Point::new(250.0, 150.0)).distance(Point::new(250.0, 150.0)) < 1e-9, "{m:?}");
        assert!(
            t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { a, b, dashed: true, .. }
                if a.distance(Point::new(100.0, 150.0)) < 1e-9 && (b.y - 150.0).abs() < 1e-9 && (b.x - 250.0).abs() < 1e-9)),
            "{:?}",
            t.overlays(&c)
        );
        // 80° down: the line snaps upright (90°) and the selection turns 90° with it.
        let q = off(80.0);
        let a = t.pointer(&c, &ev(PointerKind::Drag, q.x, q.y).with_mods(ctrl));
        let m = matrix(&a[0]);
        assert!((m * Point::new(250.0, 150.0)).distance(Point::new(100.0, 300.0)) < 1e-9, "{m:?}");
        // Without Ctrl the line is free again.
        let q = off(30.0);
        let a = t.pointer(&c, &ev(PointerKind::Drag, q.x, q.y));
        assert!((matrix(&a[0]) * Point::new(250.0, 150.0)).distance(q) < 1e-6, "{a:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, q.x, q.y));
        assert_eq!(up.last(), Some(&Action::Commit));
    }

    /// With the preference off, Ctrl does not lock the rotation line and the turn stays free.
    #[test]
    fn ctrl_does_not_lock_rotation_when_the_preference_is_off() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point, c.rotation_ctrl_axis_lock) = (true, false, false);
        // Smart Guides are on so only the preference gates the lock, with no pointer pull.
        c.snapping_tolerance = 0.0;
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Up, 100.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 150.0));
        let q = Point::new(100.0 + 150.0 * 10.0_f64.to_radians().cos(), 150.0 + 150.0 * 10.0_f64.to_radians().sin());
        let a = t.pointer(&c, &ev(PointerKind::Drag, q.x, q.y).with_mods(ctrl));
        let m = matrix(&a[1]);
        // Free rotation follows the pointer (as before this feature), not the horizontal axis.
        assert!((m * Point::new(250.0, 150.0)).distance(q) < 1e-6, "{m:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, q.x, q.y).with_mods(ctrl));
        assert_eq!(up.last(), Some(&Action::Commit));
    }

    /// With only a ruler guide selected, the Rotate tool drags about the middle of the guide's
    /// line, and Alt-click opens its dialog; the Scale tool still needs objects.
    #[test]
    fn the_rotate_tool_turns_a_selected_ruler_guide_alone() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert_eq!(t.reference_point(&cx), Some(Point::new(100.0, 250.0)));
        assert_ne!(t.cursor(&cx, Point::ZERO, Mods::default()), Cursor::NotAllowed);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 200.0, 250.0)).is_empty());
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 100.0, 350.0));
        assert_eq!(a[0], Action::Begin("Rotate".into()));
        let m = matrix(&a[1]);
        assert!((m * Point::new(100.0, 250.0)).distance(Point::new(100.0, 250.0)) < 1e-9);
        assert!((m * Point::new(200.0, 250.0)).distance(Point::new(100.0, 350.0)) < 1e-9);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 100.0, 350.0)).last(), Some(&Action::Commit));
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 60.0).with_mods(alt()));
        let up = t.pointer(&cx, &ev(PointerKind::Up, 50.0, 60.0).with_mods(alt()));
        assert!(matches!(up.as_slice(), [Action::Dialog(id, _)] if id == "rotate"), "{up:?}");
        let mut scale = TransformTool::new(TransformKind::Scale);
        assert_eq!(scale.reference_point(&cx), None);
        assert!(scale.pointer(&cx, &ev(PointerKind::Down, 200.0, 250.0)).is_empty());
        assert!(scale.pointer(&cx, &ev(PointerKind::Drag, 100.0, 350.0)).is_empty());
    }

    /// The turn a rotation preview `a` makes, in degrees clockwise on the canvas.
    fn turn_of(a: &Action) -> f64 {
        let [a, b, ..] = matrix(a).as_coeffs();
        b.atan2(a).to_degrees()
    }

    /// The smart guide lines among `o`: the angle ticks.
    fn tick_count(o: &[Overlay], cx: &ToolContext) -> usize {
        o.iter().filter(|o| matches!(o, Overlay::Line { color, dashed: false, .. } if *color == cx.smart_guide_color)).count()
    }

    /// The Rotate tool turning a selected ruler guide 100 pt from its pivot, by dragging to `deg`
    /// degrees (clockwise on the canvas), with Shift held for `shift`: the preview's turn and the
    /// ticks the tool shows, and the release's actions.
    fn turn_guide(cx: &ToolContext, deg: f64, shift: bool) -> (f64, usize, Vec<Action>) {
        let pivot = Point::new(100.0, 250.0);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert_eq!(t.reference_point(cx), Some(pivot));
        let mods = Mods { shift, ..Mods::default() };
        assert!(t.pointer(cx, &ev(PointerKind::Down, 200.0, 250.0)).is_empty());
        let to = pivot + Vec2::from_angle(deg.to_radians()) * 100.0;
        let a = t.pointer(cx, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods));
        assert_eq!(a[0], Action::Begin("Rotate".into()));
        assert!((matrix(&a[1]) * pivot).distance(pivot) < 1e-9);
        let ticks = tick_count(&t.overlays(cx), cx);
        let up = t.pointer(cx, &ev(PointerKind::Up, to.x, to.y).with_mods(mods));
        assert_eq!(tick_count(&t.overlays(cx), cx), 0);
        (turn_of(&a[1]), ticks, up)
    }

    /// #12272: with Smart Guides › Angle Ticks While Rotating on, the Rotate tool turning a ruler
    /// guide shows a tick every 5° around the pivot and a turn near a tick takes its angle, at the
    /// release too; one between two ticks, beyond Snapping Tolerance of both, stays. Off, or with
    /// Smart Guides off, the turn follows the pointer and no tick shows. Shift turns in 45° steps by default.
    #[test]
    fn the_rotate_tool_snaps_a_ruler_guide_turn_to_angle_ticks() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
        let (turn, ticks, up) = turn_guide(&on, 31.0, false);
        assert!((turn - 30.0).abs() < 1e-9, "{turn}");
        assert_eq!(ticks, 72);
        assert!((turn_of(&up[0]) - 30.0).abs() < 1e-9, "{up:?}");
        assert_eq!(up.last(), Some(&Action::Commit));
        // 2.5° from either tick is 4.36 pt away at 100 pt, beyond the 4 px tolerance at 100%.
        assert!((turn_guide(&on, 32.5, false).0 - 32.5).abs() < 1e-9);
        assert!((turn_guide(&on, 31.0, true).0 - 45.0).abs() < 1e-9, "Shift steps by 45° by default");
        for off in [ToolContext { rotation_angle_ticks: false, ..cx(&d, &s, &p) }, ToolContext { smart_guides: false, ..on }] {
            let (turn, ticks, _) = turn_guide(&off, 31.0, false);
            assert!((turn - 31.0).abs() < 1e-9, "{turn}");
            assert_eq!(ticks, 0);
        }
    }

    /// #973: the Rotate tool turns a ruler guide in the steps of Smart Guides › Shift Step While
    /// Rotating with Shift held, and shows and snaps to the ticks of Angle Tick Step without it. The
    /// release makes the turn the drag showed.
    #[test]
    fn the_rotate_tool_turns_in_the_steps_of_the_preferences() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let c = ToolContext { rotation_angle_ticks: true, rotation_tick_step: 30.0, rotation_shift_step: 15.0, ..cx(&d, &s, &p) };
        for (deg, shift, want) in [(16.0, true, 15.0), (46.0, false, 46.0), (31.0, false, 30.0)] {
            let (turn, ticks, up) = turn_guide(&c, deg, shift);
            assert!((turn - want).abs() < 1e-9, "{deg}: {turn}");
            assert!((turn_of(&up[0]) - want).abs() < 1e-9, "{deg}: {up:?}");
            assert_eq!(ticks, 12, "{deg}");
        }
    }

    #[test]
    fn a_rotate_drag_updates_its_ticks_on_the_next_pointer_move() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let mut c = ToolContext { rotation_angle_ticks: true, rotation_tick_step: 30.0, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Rotate);
        let pivot = t.reference_point(&c).unwrap();
        let from = pivot + Vec2::new(100.0, 0.0);
        let drag = |deg: f64| {
            let to = pivot + Vec2::from_angle(deg.to_radians()) * 100.0;
            ev(PointerKind::Drag, to.x, to.y)
        };
        t.pointer(&c, &ev(PointerKind::Down, from.x, from.y));
        let first = t.pointer(&c, &drag(31.0));
        assert!((turn_of(first.last().unwrap()) - 30.0).abs() < 1e-9);
        assert_eq!(tick_count(&t.overlays(&c), &c), 12);

        c.rotation_tick_step = 20.0;
        assert_eq!(tick_count(&t.overlays(&c), &c), 12);
        let next = t.pointer(&c, &drag(21.0));
        assert!((turn_of(next.last().unwrap()) - 20.0).abs() < 1e-9);
        assert_eq!(tick_count(&t.overlays(&c), &c), 18);
    }

    /// Selected anchors keep the previewed turn when the Shift step changes before release.
    #[test]
    fn a_shift_rotate_drag_of_selected_anchors_keeps_its_step_on_release() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let p = paint();
        let mut c = ToolContext { rotation_shift_step: 20.0, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Rotate);
        let pivot = t.reference_point(&c).unwrap();
        let from = pivot + Vec2::new(100.0, 0.0);
        let to = pivot + Vec2::from_angle(31f64.to_radians()) * 100.0;
        let shift = Mods { shift: true, ..Mods::default() };
        assert!(t.pointer(&c, &ev(PointerKind::Down, from.x, from.y)).is_empty());
        let drag = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(shift));
        assert!((turn_of(&drag[1]) - 40.0).abs() < 1e-9, "{drag:?}");
        c.rotation_shift_step = 45.0;
        let up = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y).with_mods(shift));
        assert_eq!(matrix(&up[0]), matrix(&drag[1]));
        assert_eq!(up.last(), Some(&Action::Commit));
    }

    /// #12272: a Rotate drag whose pointer Smart Guides pull onto another object's anchor keeps
    /// that anchor's angle and hides the angle ticks.
    #[test]
    fn a_rotate_drag_pulled_onto_an_anchor_keeps_it_with_angle_ticks_on() {
        use vectorcraft_doc::{Appearance, Node};
        let pivot = Point::new(100.0, 250.0);
        let anchor = pivot + Vec2::from_angle(31f64.to_radians()) * 100.0;
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let r = Rect::from_origin_size(anchor, (40.0, 40.0));
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
        // Pulled onto the anchor, and on it already.
        for to in [anchor + Vec2::new(0.5, -0.5), anchor] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            assert_eq!(t.reference_point(&on), Some(pivot));
            assert!(t.pointer(&on, &ev(PointerKind::Down, 200.0, 250.0)).is_empty());
            let a = t.pointer(&on, &ev(PointerKind::Drag, to.x, to.y));
            assert!((turn_of(&a[1]) - 31.0).abs() < 1e-9, "{to:?}: {}", turn_of(&a[1]));
            // The only guide lines are the upright and the level one through the anchor, no angle ticks.
            let overlays = t.overlays(&on);
            assert_eq!(tick_count(&overlays, &on), 2, "{to:?}: {overlays:?}");
            let through = |a: Point, b: Point| {
                let upright = (a.x - anchor.x).abs() < 1e-9 && (b.x - anchor.x).abs() < 1e-9;
                let level = (a.y - anchor.y).abs() < 1e-9 && (b.y - anchor.y).abs() < 1e-9;
                (upright, level)
            };
            for (upright, level) in [(true, false), (false, true)] {
                let found = overlays.iter().any(
                    |o| matches!(o, Overlay::Line { a, b, color, dashed: false } if *color == on.smart_guide_color && through(*a, *b) == (upright, level)),
                );
                assert!(found, "{to:?}: {overlays:?}");
            }
            let up = t.pointer(&on, &ev(PointerKind::Up, to.x, to.y));
            assert!((turn_of(&up[0]) - 31.0).abs() < 1e-9, "{to:?}: {up:?}");
        }
    }

    /// Snap to Grid sets the pointer's angle when rotating a selected ruler guide and hides the
    /// angle ticks, even when the grid point is close enough to an angle tick to snap to it.
    #[test]
    fn a_rotate_drag_uses_the_grid_with_angle_ticks_on() {
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        d.grid.spacing = 5.0;
        d.grid.subdivisions = 1;
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let on = ToolContext { snap_to_grid: true, rotation_angle_ticks: true, ..cx(&d, &s, &p) };
        let (turn, ticks, _) = turn_guide(&on, 31.0, false);
        let grid_turn = (Point::new(185.0, 300.0) - Point::new(100.0, 250.0)).atan2().to_degrees();
        assert!((turn - grid_turn).abs() < 1e-9, "{turn}");
        assert_eq!(ticks, 0);
    }

    /// A rotation of direct-selected anchors uses the same tick snap in the drag and release
    /// previews.
    #[test]
    fn a_rotate_drag_keeps_the_snapped_turn_on_release_for_selected_anchors() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let p = paint();
        let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Rotate);
        let pivot = t.reference_point(&on).unwrap();
        let from = pivot + Vec2::new(100.0, 0.0);
        let to = pivot + Vec2::from_angle(31f64.to_radians()) * 100.0;
        assert!(t.pointer(&on, &ev(PointerKind::Down, from.x, from.y)).is_empty());
        let drag = t.pointer(&on, &ev(PointerKind::Drag, to.x, to.y));
        assert_eq!(drag[0], Action::Begin("Rotate".into()));
        assert!((turn_of(&drag[1]) - 30.0).abs() < 1e-9, "{drag:?}");
        let up = t.pointer(&on, &ev(PointerKind::Up, to.x, to.y));
        assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
        assert!((turn_of(&up[0]) - 30.0).abs() < 1e-9, "{up:?}");
    }

    /// #13044: with Smart Guides › Level Guides While Rotating on, a Rotate drag that comes near
    /// putting a side of the selected triangle level takes that turn and shows a line through the
    /// side, at the release too, the release of direct-selected anchors included. Off, the turn
    /// follows the pointer and no line shows.
    #[test]
    fn a_rotate_drag_snaps_to_a_level_with_the_preference_on() {
        let (d, id) = doc_with_tilted_triangle();
        let p = paint();
        let level = -(30f64.atan2(100.0).to_degrees());
        let whole = {
            let mut s = Selection::default();
            s.add(id);
            s
        };
        let mut anchors = whole.clone();
        anchors.anchors.insert(id, [(0, 0), (0, 1), (0, 2)].into());
        for (s, on, want, lines) in [(&whole, true, level, 1), (&anchors, true, level, 1), (&whole, false, -16.0, 0)] {
            let c = ToolContext { rotation_level_guides: on, ..cx(&d, s, &p) };
            let mut t = TransformTool::new(TransformKind::Rotate);
            let pivot = t.reference_point(&c).unwrap_or_else(|| panic!("a reference point"));
            let (from, to) = (pivot + Vec2::new(80.0, 0.0), pivot + Vec2::from_angle(-16f64.to_radians()) * 80.0);
            assert!(t.pointer(&c, &ev(PointerKind::Down, from.x, from.y)).is_empty());
            let drag = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(drag[0], Action::Begin("Rotate".into()));
            assert!((turn_of(&drag[1]) - want).abs() < 1e-9, "{on}: {drag:?}");
            assert_eq!(tick_count(&t.overlays(&c), &c), lines, "{on}");
            let up = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y));
            assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
            assert!((turn_of(&up[0]) - want).abs() < 1e-9, "{on}: {up:?}");
            assert_eq!(tick_count(&t.overlays(&c), &c), 0, "{on}");
        }
        // With one anchor selected, a drag turns that anchor alone, which has nothing to level; an
        // Alt drag turns a copy of the whole triangle, whose sides level, at the release too.
        let mut one = whole.clone();
        one.anchors.insert(id, [(0, 1)].into());
        let c = ToolContext { rotation_level_guides: true, ..cx(&d, &one, &p) };
        for (alt, want) in [(false, -16.0), (true, level)] {
            let mods = Mods { alt, ..Mods::default() };
            let mut t = TransformTool::new(TransformKind::Rotate);
            let pivot = t.reference_point(&c).unwrap_or_else(|| panic!("a reference point"));
            let (from, to) = (pivot + Vec2::new(80.0, 0.0), pivot + Vec2::from_angle(-16f64.to_radians()) * 80.0);
            assert!(t.pointer(&c, &ev(PointerKind::Down, from.x, from.y)).is_empty());
            let drag = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods));
            assert!((turn_of(&drag[1]) - want).abs() < 1e-9, "{alt}: {drag:?}");
            let up = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y).with_mods(mods));
            assert!((turn_of(&up[0]) - want).abs() < 1e-9, "{alt}: {up:?}");
        }
        // The backquote key turns only pattern tiles, which the levels do not pull: pressed or let
        // go at the release, it decides the turn the release applies.
        let c = ToolContext { rotation_level_guides: true, ..cx(&d, &whole, &p) };
        for (drag_backquote, want) in [(false, -16.0), (true, level)] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            let pivot = t.reference_point(&c).unwrap_or_else(|| panic!("a reference point"));
            let (from, to) = (pivot + Vec2::new(80.0, 0.0), pivot + Vec2::from_angle(-16f64.to_radians()) * 80.0);
            assert!(t.pointer(&c, &ev(PointerKind::Down, from.x, from.y)).is_empty());
            t.pointer(&c, &PointerEvent { backquote: drag_backquote, ..ev(PointerKind::Drag, to.x, to.y) });
            let up = t.pointer(&c, &PointerEvent { backquote: !drag_backquote, ..ev(PointerKind::Up, to.x, to.y) });
            assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
            assert!((turn_of(&up[0]) - want).abs() < 1e-9, "{drag_backquote}: {up:?}");
        }
    }

    /// A release that works the turn out again snaps with the zoom and preferences of the last drag
    /// sample: a zoom at the release keeps the level, and guides off at the sample keep it off.
    #[test]
    fn rotate_release_reuses_the_last_drag_sample_level_settings() {
        let (d, id) = doc_with_tilted_triangle();
        let p = paint();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1), (0, 2)].into());
        let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        let off = ToolContext { rotation_level_guides: false, ..cx(&d, &s, &p) };
        let zoomed = ToolContext { rotation_level_guides: true, zoom: 10.0, ..cx(&d, &s, &p) };
        let level = -30f64.atan2(100.0).to_degrees();
        for (sample, release, want) in [(&on, &zoomed, level), (&off, &on, -16.0)] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            let pivot = t.reference_point(&on).unwrap();
            let from = pivot + Vec2::new(80.0, 0.0);
            let to = pivot + Vec2::from_angle(-16f64.to_radians()) * 80.0;
            t.pointer(&on, &ev(PointerKind::Down, from.x, from.y));
            t.pointer(&on, &ev(PointerKind::Drag, to.x, to.y));
            let drag = t.pointer(sample, &ev(PointerKind::Drag, to.x, to.y));
            let up = t.pointer(release, &ev(PointerKind::Up, to.x, to.y));
            assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
            assert!((turn_of(&drag[0]) - want).abs() < 1e-9, "{drag:?}");
            assert!((turn_of(&up[0]) - want).abs() < 1e-9, "{up:?}");
        }
    }

    /// #11385: the Rotate tool turns a single live triangle about the point it was drawn about,
    /// where its centre point is, not about the middle of its bounding box (15 pt higher). The
    /// Scale tool keeps the box's middle.
    #[test]
    fn the_rotate_tool_turns_a_live_triangle_about_its_centre_point() {
        let (d, id) = doc_with_live_triangle();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let drawn_about = Point::new(200.0, 200.0);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(t.reference_point(&cx).is_some_and(|r| r.distance(drawn_about) < 1e-9), "{:?}", t.reference_point(&cx));
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0)).is_empty());
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 300.0));
        let m = matrix(&a[1]);
        assert!((m * drawn_about).distance(drawn_about) < 1e-9, "{m:?}");
        let scale = TransformTool::new(TransformKind::Scale);
        assert!(scale.reference_point(&cx).is_some_and(|r| r.distance(Point::new(200.0, 185.0)) < 1e-9));
    }

    #[test]
    fn click_sets_reference_point_then_drag_uses_it() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Scale);
        t.pointer(&cx, &ev(PointerKind::Down, 100.0, 100.0));
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 100.0, 100.0)).is_empty());
        assert_eq!(t.reference_point(&cx), Some(Point::new(100.0, 100.0)));
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Line { a, .. } if a.y == 100.0)));
        t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 250.0));
        let m = matrix(&a[1]);
        assert!((m * Point::new(100.0, 100.0)).distance(Point::new(100.0, 100.0)) < 1e-9);
        assert!((m * Point::new(200.0, 200.0)).distance(Point::new(300.0, 250.0)) < 1e-9);
    }

    /// A drag that starts on the reference point moves the point (#11020): the pointer shows the
    /// move cursor there, the drag changes nothing in the document, the point snaps onto the
    /// selection's anchor, and the next drag elsewhere transforms about the moved point as one
    /// undo step.
    #[test]
    fn dragging_the_reference_point_moves_it_and_the_next_drag_turns_about_it() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let none = Mods::default();
        for kind in [TransformKind::Rotate, TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            assert_eq!(t.cursor(&cx, Point::new(151.0, 149.0), none), Cursor::Move, "{kind:?}");
            assert_ne!(t.cursor(&cx, Point::new(250.0, 150.0), none), Cursor::Move, "{kind:?}");
            assert!(t.pointer(&cx, &ev(PointerKind::Down, 151.0, 149.0)).is_empty(), "{kind:?}");
            // Near the bottom-right corner: the point snaps onto it, and nothing is transformed.
            assert!(t.pointer(&cx, &ev(PointerKind::Drag, 198.0, 203.0)).is_empty(), "{kind:?}");
            assert_eq!(t.cursor(&cx, Point::new(198.0, 203.0), none), Cursor::Move, "{kind:?}");
            let target = target_overlays(Point::new(200.0, 200.0), cx.tol(8.0));
            assert!(target.iter().all(|o| t.overlays(&cx).contains(o)), "{kind:?}: {:?}", t.overlays(&cx));
            assert!(t.pointer(&cx, &ev(PointerKind::Up, 198.0, 203.0)).is_empty(), "{kind:?}");
            assert_eq!(t.reference_point(&cx), Some(Point::new(200.0, 200.0)), "{kind:?}");
        }
        // A Rotate drag from the top-right corner now turns about the bottom-right one.
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
        t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0));
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 200.0, 100.0)).is_empty());
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 100.0, 200.0));
        assert_eq!(a[0], Action::Begin("Rotate".into()));
        let m = matrix(&a[1]);
        assert!((m * Point::new(200.0, 200.0)).distance(Point::new(200.0, 200.0)) < 1e-9, "{m:?}");
        assert!((m * Point::new(200.0, 100.0)).distance(Point::new(100.0, 200.0)) < 1e-9, "{m:?}");
        let up = t.pointer(&cx, &ev(PointerKind::Up, 100.0, 200.0));
        assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
    }

    /// With snapping off the dragged reference point lands where the pointer leaves it. Escape, or
    /// a press the engine drops, ends the drag with the point where it was and nothing to cancel,
    /// and a Reflect axis waiting from the old point is dropped when the point moves.
    #[test]
    fn a_dragged_reference_point_lands_unsnapped_and_escape_keeps_the_old_one() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let center = Point::new(150.0, 150.0);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 173.0, 121.0)).is_empty());
        assert!(t.key(&c, ToolKey::Escape, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 173.0, 121.0)).is_empty());
        assert_eq!(t.reference_point(&c), Some(center));
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Drag, 173.0, 121.0));
        assert!(t.drop_press(&c).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 173.0, 121.0)).is_empty());
        assert_eq!(t.reference_point(&c), Some(center));
        // A release away from the last drag position sets the point where the pointer is released.
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Drag, 173.0, 121.0));
        assert!(t.pointer(&c, &ev(PointerKind::Up, 181.0, 127.0)).is_empty());
        assert_eq!(t.reference_point(&c), Some(Point::new(181.0, 127.0)));

        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(t.ends_on_escape(&c));
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 120.0, 180.0)).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 120.0, 180.0)).is_empty());
        assert!(!t.ends_on_escape(&c));
        assert_eq!(t.reference_point(&c), Some(Point::new(120.0, 180.0)));
    }

    #[test]
    fn scale_shift_is_uniform() {
        let t = TransformTool::new(TransformKind::Scale);
        let (m, _) = t.matrix_for(Point::new(150.0, 150.0), Point::new(200.0, 200.0), Point::new(250.0, 240.0), true, Rect::ZERO);
        let c = m.as_coeffs();
        assert!((c[0] - c[3]).abs() < 1e-9 && c[0] > 1.0);
    }

    /// A Shift-drag along one axis scales along that axis alone, and a diagonal one scales
    /// uniformly (#6324): the drag's own direction decides, within 22.5° of an axis.
    #[test]
    fn scale_shift_follows_the_drag_direction() {
        let t = TransformTool::new(TransformKind::Scale);
        let o = Point::new(100.0, 100.0);
        let scales = |p: Point| {
            let c = t.matrix_for(o, Point::new(150.0, 140.0), p, true, Rect::ZERO).0.as_coeffs();
            (c[0], c[3])
        };
        // Sideways, a little off the level: width only.
        let (sx, sy) = scales(Point::new(200.0, 145.0));
        assert!((sx - 2.0).abs() < 1e-9 && (sy - 1.0).abs() < 1e-9, "{sx} {sy}");
        // Up or down: height only.
        let (sx, sy) = scales(Point::new(148.0, 180.0));
        assert!((sx - 1.0).abs() < 1e-9 && (sy - 2.0).abs() < 1e-9, "{sx} {sy}");
        // Diagonal: both, by the same factor.
        let (sx, sy) = scales(Point::new(200.0, 180.0));
        assert!((sx - sy).abs() < 1e-9 && sx > 1.0, "{sx} {sy}");
        // A drag that starts straight above (beside) the reference point has no width (height) to
        // scale, so a sideways (up or down) Shift-drag from there scales uniformly, as before.
        let from = |start: Point, p: Point| {
            let c = t.matrix_for(o, start, p, true, Rect::ZERO).0.as_coeffs();
            (c[0], c[3])
        };
        let (sx, sy) = from(Point::new(100.0, 150.0), Point::new(150.0, 160.0));
        assert!((sx - sy).abs() < 1e-9 && (sx - 1.2).abs() < 1e-9, "{sx} {sy}");
        let (sx, sy) = from(Point::new(150.0, 100.0), Point::new(160.0, 150.0));
        assert!((sx - sy).abs() < 1e-9 && (sx - 1.2).abs() < 1e-9, "{sx} {sy}");
    }

    /// The axis of a Shift-drag comes from the pointer's own movement: a press near a corner
    /// snaps to it, and a level drag from there still scales the width alone.
    #[test]
    fn scale_shift_axis_follows_the_pointer_not_the_snapped_press() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let shift = Mods { shift: true, ..Default::default() };
        let mut t = TransformTool::new(TransformKind::Scale);
        t.pointer(&cx, &ev(PointerKind::Down, 198.0, 203.0).with_mods(shift));
        let drag = t.pointer(&cx, &ev(PointerKind::Drag, 205.0, 203.0).with_mods(shift));
        let c = matrix(drag.last().expect("a preview")).as_coeffs();
        assert!((c[0] - 1.1).abs() < 1e-9 && (c[3] - 1.0).abs() < 1e-9, "the width alone: {c:?}");
    }

    #[test]
    fn alt_click_opens_dialog_and_alt_release_copies() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Reflect);
        // The release decides: a click with Alt opens the dialog…
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 120.0, 130.0).with_mods(alt())), vec![]);
        let a = t.pointer(&cx, &ev(PointerKind::Up, 120.0, 130.0).with_mods(alt()));
        assert_eq!(a, vec![Action::Dialog("reflect".into(), json!({"axis": "vertical", "origin": [120.0, 130.0]}))]);
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 120.0, 200.0));
        let up = t.pointer(&cx, &ev(PointerKind::Up, 120.0, 200.0).with_mods(alt()));
        assert!(matches!(&up[0], Action::Preview(_, v) if v["copy"] == true));
        assert_eq!(up[1], Action::Commit);
        let mut t = TransformTool::new(TransformKind::Shear);
        assert!(
            matches!(&t.pointer(&cx, &ev(PointerKind::DoubleClick, 0.0, 0.0))[0], Action::Dialog(k, v) if k == "shear" && v["axis"] == "horizontal")
        );
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(matches!(&t.key(&cx, ToolKey::Enter, Mods::default())[0], Action::Dialog(k, v) if k == "rotate" && v["angle"] == 0));
    }

    #[test]
    fn alt_drag_transforms_a_copy_and_leaves_the_dialog_shut() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        for kind in [TransformKind::Rotate, TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            // Alt down at the press, then a drag: no dialog, and the preview and the release copy.
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 260.0, 150.0).with_mods(alt())), vec![], "{kind:?}");
            let a = t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 180.0).with_mods(alt()));
            assert_eq!(a[0], Action::Begin(kind.label().into()), "{kind:?}");
            assert!(matches!(&a[1], Action::Preview(c, v) if c == "object.transform" && v["copy"] == true), "{kind:?}: {a:?}");
            let up = t.pointer(&cx, &ev(PointerKind::Up, 300.0, 180.0).with_mods(alt()));
            assert!(matches!(&up[0], Action::Preview(_, v) if v["copy"] == true), "{kind:?}: {up:?}");
            assert_eq!(up[1], Action::Commit);
            // The reference point is the one it was (the centre), not the press point.
            assert_eq!(t.reference_point(&cx), Some(Point::new(150.0, 150.0)), "{kind:?}");
        }
    }

    /// Whether Alt let go before the mouse button keeps the copy follows
    /// [`ToolContext::alt_drag_keeps_copy`], in the preview and at the release alike; the next drag
    /// starts afresh.
    #[test]
    fn alt_let_go_first_keeps_the_copy_with_the_preference_on() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let copies = |a: &[Action]| a.iter().find_map(|a| if let Action::Preview(_, v) = a { v["copy"].as_bool() } else { None });
        for keeps in [false, true] {
            let cx = ToolContext { alt_drag_keeps_copy: keeps, ..cx(&d, &s, &p) };
            for kind in [TransformKind::Rotate, TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear] {
                let mut t = TransformTool::new(kind);
                t.pointer(&cx, &ev(PointerKind::Down, 260.0, 150.0));
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Drag, 290.0, 170.0))), Some(false), "{kind:?}: no Alt yet");
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 180.0).with_mods(alt()))), Some(true), "{kind:?}");
                // Alt let go as the button comes up, then in another drag before that.
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Up, 300.0, 180.0))), Some(keeps), "{kind:?}: at the release");
                t.pointer(&cx, &ev(PointerKind::Down, 260.0, 150.0).with_mods(alt()));
                t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 180.0).with_mods(alt()));
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Drag, 310.0, 180.0))), Some(keeps), "{kind:?}: during the drag");
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Up, 310.0, 180.0))), Some(keeps), "{kind:?}");
                t.pointer(&cx, &ev(PointerKind::Down, 260.0, 150.0));
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 180.0))), Some(false), "{kind:?}: the next drag");
                assert_eq!(copies(&t.pointer(&cx, &ev(PointerKind::Up, 300.0, 180.0))), Some(false), "{kind:?}: the next drag");
            }
        }
    }

    #[test]
    fn alt_click_and_click_snap_the_reference_point_to_anchors_and_centres() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        // Alt-click 3 px from the top-left corner: the reflect pivots exactly on the corner.
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&c, &ev(PointerKind::Down, 102.0, 98.0).with_mods(alt()));
        let a = t.pointer(&c, &ev(PointerKind::Up, 102.0, 98.0).with_mods(alt()));
        assert_eq!(a, vec![Action::Dialog("reflect".into(), json!({"axis": "vertical", "origin": [100.0, 100.0]}))]);
        // A plain click near the bottom-right corner, then near the centre.
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&c, &ev(PointerKind::Down, 198.0, 203.0));
        t.pointer(&c, &ev(PointerKind::Up, 198.0, 203.0));
        assert_eq!(t.reference_point(&c), Some(Point::new(200.0, 200.0)));
        t.pointer(&c, &ev(PointerKind::Down, 151.0, 148.0));
        t.pointer(&c, &ev(PointerKind::Up, 151.0, 148.0));
        assert_eq!(t.reference_point(&c), Some(Point::new(150.0, 150.0)));
        // Hovering a corner labels it before the click.
        t.pointer(&c, &ev(PointerKind::Move, 199.0, 101.0));
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, p, .. } if text == "anchor" && *p == Point::new(200.0, 100.0))));
        t.hover_ended(&c);
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })), "idle anchor labels clear off canvas");
        assert_eq!(t.reference_point(&c), Some(Point::new(150.0, 150.0)), "the chosen reference remains");
        t.pointer(&c, &ev(PointerKind::Move, 199.0, 101.0));
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })), "anchor labels return on reentry");
        t.pointer(&c, &ev(PointerKind::Move, 175.0, 120.0));
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })));
        // Snapping off: the point stays where it was clicked.
        c.snap_to_point = false;
        c.smart_guides = false;
        t.pointer(&c, &ev(PointerKind::Down, 102.0, 98.0).with_mods(alt()));
        let a = t.pointer(&c, &ev(PointerKind::Up, 102.0, 98.0).with_mods(alt()));
        assert!(matches!(&a[0], Action::Dialog(_, v) if v["origin"] == json!([102.0, 98.0])));
    }

    const KINDS: [TransformKind; 4] = [TransformKind::Rotate, TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear];

    /// A selected rectangle and circle, and unselected: a slanted line, a guide object and three
    /// ruler guides, one upright, one level (across the slanted line) and one at 45°.
    fn doc_with_paths_and_guides() -> (vectorcraft_doc::Document, Selection) {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, Guide, Node, NodeKind};
        let (mut d, rect) = doc_with_rect();
        let l = d.layers[0].id;
        let mut add = |path, guide: bool| {
            let id = d.alloc_id();
            let mut n = Node::path(id, path, Appearance::default_art());
            if let NodeKind::Path { guide: flag, .. } = &mut n.kind {
                *flag = guide;
            }
            d.insert(Some(l), 0, n).unwrap();
            id
        };
        let circle = add(shapes::ellipse(Rect::new(100.0, 250.0, 200.0, 350.0)), false);
        add(shapes::line(Point::new(300.0, 100.0), Point::new(400.0, 200.0)), false);
        add(shapes::line(Point::new(320.0, 470.0), Point::new(430.0, 470.0)), true);
        d.add_ruler_guide(&Guide::new(true, 450.0));
        d.add_ruler_guide(&Guide::new(false, 140.0));
        let mut slanted = Guide { angle: 45.0, ..Guide::new(false, 0.0) };
        slanted.pos = slanted.normal().dot(Vec2::new(270.0, 430.0));
        d.add_ruler_guide(&slanted);
        let mut s = Selection::default();
        s.add(rect);
        s.add(circle);
        (d, s)
    }

    /// The label texts a tool shows.
    fn labels(t: &TransformTool, cx: &ToolContext) -> Vec<String> {
        t.overlays(cx).into_iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text) } else { None }).collect()
    }

    /// Where a click at `at` with a fresh tool of `kind` puts the reference point.
    fn clicked(kind: TransformKind, cx: &ToolContext, at: Point) -> Point {
        let mut t = TransformTool::new(kind);
        click(&mut t, cx, at.x, at.y, Mods::default());
        t.reference_point(cx).unwrap()
    }

    /// Where dragging the reference point of a fresh tool of `kind` to `at` puts it, and the labels
    /// shown before the release.
    fn dragged(kind: TransformKind, cx: &ToolContext, at: Point) -> (Point, Vec<String>) {
        let mut t = TransformTool::new(kind);
        let from = t.reference_point(cx).unwrap();
        t.pointer(cx, &ev(PointerKind::Down, from.x, from.y));
        assert!(t.pointer(cx, &ev(PointerKind::Drag, at.x, at.y)).is_empty(), "{kind:?}");
        let shown = labels(&t, cx);
        t.pointer(cx, &ev(PointerKind::Up, at.x, at.y));
        (t.reference_point(cx).unwrap(), shown)
    }

    /// #12859: with Smart Guides on, the reference point lands on the paths of the selection and of
    /// the object under the pointer and on ruler guides, the same way for a hover, a click, an
    /// Alt-click and a drag of the point, with each of the four tools.
    #[test]
    fn the_reference_point_snaps_to_paths_and_ruler_guides() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        // Smart Guides alone, without Snap to Point.
        let cx = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
        let center = Point::new(150.0, 300.0);
        // Away from the middle of the quarter of the circle, and through it.
        let (slanted, diagonal) = (Vec2::from_angle(std::f64::consts::FRAC_PI_6), Vec2::from_angle(std::f64::consts::FRAC_PI_4));
        for (what, at, want, label) in [
            ("a straight edge of the selection", Point::new(120.0, 102.0), Point::new(120.0, 100.0), "path"),
            ("a curve of the selection", center + slanted * 52.0, center + slanted * 50.0, "path"),
            ("the middle of that curve", center + diagonal * 52.0, center + diagonal * 50.0, "midpoint"),
            ("another object's slanted line", Point::new(331.0, 129.0), Point::new(330.0, 130.0), "path"),
            ("where a ruler guide crosses that line", Point::new(341.5, 140.5), Point::new(340.0, 140.0), "intersect"),
            ("a guide object", Point::new(350.0, 472.0), Point::new(350.0, 470.0), "path"),
            ("an upright ruler guide", Point::new(452.0, 320.0), Point::new(450.0, 320.0), "align"),
            ("a slanted ruler guide", Point::new(271.0, 431.0), Point::new(270.0, 430.0), "guide"),
        ] {
            for kind in KINDS {
                // The circle's curves are within 0.02 of a true circle of this size.
                let lands = |q: Point| q.distance(want) < 0.05;
                let mut t = TransformTool::new(kind);
                t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y));
                assert_eq!(labels(&t, &cx), [label], "{what}, {kind:?}");
                let q = clicked(kind, &cx, at);
                assert!(lands(q), "{what}, {kind:?}: {q:?}");
                let dialog = click(&mut t, &cx, at.x, at.y, alt());
                assert!(matches!(dialog.as_slice(), [Action::Dialog(_, v)] if v["origin"] == json!([q.x, q.y])), "{what}, {kind:?}: {dialog:?}");
                let (q, shown) = dragged(kind, &cx, at);
                assert!(lands(q), "{what}, {kind:?}, dragged: {q:?}");
                assert_eq!(shown, [label], "{what}, {kind:?}, dragged");
            }
        }
        // An anchor in reach wins over the nearer edge it ends.
        let near_corner = Point::new(103.0, 101.0);
        assert_eq!(clicked(TransformKind::Rotate, &cx, near_corner), Point::new(100.0, 100.0));
        assert_eq!(dragged(TransformKind::Rotate, &cx, near_corner).0, Point::new(100.0, 100.0));
    }

    /// The object a hover, or a drag of the reference point, names for Object Highlighting is the one
    /// whose anchor, center or path the point lands on, selected or not, and none for a ruler guide,
    /// empty canvas, a press or a drag of the selection.
    #[test]
    fn the_hover_object_is_the_one_the_reference_point_lands_on() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let cx = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
        let (rect, circle) = (s.objects[0], s.objects[1]);
        let unselected = |guide: bool| {
            let mut shown = d.layers[0].children().unwrap().iter().filter(|n| !s.contains(n.id) && n.is_guide() == guide);
            shown.next().unwrap().id
        };
        let (line, guide) = (unselected(false), unselected(true));
        let named = |t: &TransformTool, cx: &ToolContext, at: Point| t.hover_object(cx, at, Mods::default()).map(|h| h.id);
        for (what, at, want) in [
            ("an edge of the selection", Point::new(120.0, 102.0), Some(rect)),
            ("an anchor", Point::new(103.0, 101.0), Some(rect)),
            ("a center", Point::new(151.0, 301.0), Some(circle)),
            ("another object's line", Point::new(331.0, 129.0), Some(line)),
            ("where a ruler guide crosses it", Point::new(341.5, 140.5), Some(line)),
            ("a guide object", Point::new(350.0, 472.0), Some(guide)),
            ("an upright ruler guide", Point::new(452.0, 320.0), None),
            ("a slanted ruler guide", Point::new(271.0, 431.0), None),
            ("empty canvas", Point::new(250.0, 230.0), None),
        ] {
            for kind in KINDS {
                let mut t = TransformTool::new(kind);
                assert_eq!(named(&t, &cx, at), None, "{what}, {kind:?}: before the hover");
                t.pointer(&cx, &ev(PointerKind::Move, at.x, at.y));
                assert_eq!(named(&t, &cx, at), want, "{what}, {kind:?}");
                t.hover_ended(&cx);
                assert_eq!(named(&t, &cx, at), None, "{what}, {kind:?}: the pointer gone");
                let from = t.reference_point(&cx).unwrap();
                t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
                t.pointer(&cx, &ev(PointerKind::Drag, at.x, at.y));
                assert_eq!(named(&t, &cx, at), want, "{what}, {kind:?}: the reference point dragged");
            }
        }
        let on_line = Point::new(331.0, 129.0);
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&cx, &ev(PointerKind::Move, on_line.x, on_line.y));
        let edited = ToolContext { revision: (cx.revision.0, cx.revision.1 + 1), ..cx };
        assert_eq!(named(&t, &edited, on_line), None, "the document changed since the hover");
        assert_eq!(named(&t, &cx, Point::new(341.0, 139.0)), None, "the pointer elsewhere");
        // The first click on the line sets the axis's first point, and the second point lands on it too.
        click(&mut t, &cx, on_line.x, on_line.y, Mods::default());
        assert!(t.axis_first(&cx).unwrap().distance(Point::new(330.0, 130.0)) < 1e-6);
        let second = Point::new(381.0, 179.0);
        t.pointer(&cx, &ev(PointerKind::Move, second.x, second.y));
        assert_eq!(named(&t, &cx, second), Some(line), "the axis waiting for its second point");
        let shift = Mods { shift: true, ..Mods::default() };
        t.pointer(&cx, &ev(PointerKind::Move, second.x, second.y).with_mods(shift));
        assert_eq!(named(&t, &cx, second), Some(line), "Shift keeps an axis that lies at 45°");
        let edge = Point::new(180.0, 101.0);
        t.pointer(&cx, &ev(PointerKind::Move, edge.x, edge.y));
        assert_eq!(named(&t, &cx, edge), Some(rect));
        t.pointer(&cx, &ev(PointerKind::Move, edge.x, edge.y).with_mods(shift));
        assert_eq!(named(&t, &cx, edge), None, "Shift turns the axis off the edge");
        t.pointer(&cx, &ev(PointerKind::Down, second.x, second.y));
        assert_eq!(named(&t, &cx, second), None, "pressed");
        t.pointer(&cx, &ev(PointerKind::Drag, on_line.x, on_line.y));
        assert_eq!(named(&t, &cx, on_line), None, "a drag of the selection");
    }

    /// #13040: Smart Guides find the center of an unselected, unfilled circle even when a
    /// selection press inside it would miss. The start of a transform drag stays where pressed.
    #[test]
    fn the_reference_point_snaps_to_the_center_of_an_unfilled_circle() {
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, rect) = doc_with_rect();
        let bounds = Rect::new(300.0, 100.0, 400.0, 200.0);
        let mut circle = Node::path(d.alloc_id(), craft_geom::shapes::ellipse(bounds), Appearance::default_art());
        circle.appearance.set_fill(vectorcraft_color::Paint::None);
        d.insert(Some(d.layers[0].id), 1, circle).unwrap();
        let s = Selection { objects: vec![rect], ..Default::default() };
        let p = paint();
        let smart = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
        let center = bounds.center();
        let at = center + Vec2::new(1.0, 0.0);
        for kind in KINDS {
            let mut t = TransformTool::new(kind);
            t.pointer(&smart, &ev(PointerKind::Move, at.x, at.y));
            assert_eq!(labels(&t, &smart), ["center"], "{kind:?}");
            assert_eq!(clicked(kind, &smart, at), center, "{kind:?}");
            let dialog = click(&mut t, &smart, at.x, at.y, alt());
            assert!(matches!(dialog.as_slice(), [Action::Dialog(_, v)] if v["origin"] == json!([center.x, center.y])), "{kind:?}");
        }
        assert_eq!(snap_pick(&smart, at).0, at);
        let points = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        assert_eq!(clicked(TransformKind::Rotate, &points, at), at);
        assert_eq!(clicked(TransformKind::Rotate, &ToolContext { unfilled_interiors: true, ..points }, at), at);

        // A painted line behind the circle still wins, even with its anchor farther away.
        let end = center + Vec2::new(3.0, 0.0);
        let line = craft_geom::shapes::line(Point::new(310.0, center.y), end);
        let under = Node::path(d.alloc_id(), line, Appearance::default_art());
        d.insert(Some(d.layers[0].id), 0, under).unwrap();
        assert_eq!(clicked(TransformKind::Rotate, &cx(&d, &s, &p), at), end);
    }

    /// Snap to Point alone pulls the reference point onto ruler guides and not onto paths. Locked
    /// guides pull it too. Hidden guides do not, nor does anything with both options off.
    #[test]
    fn the_snap_options_and_hidden_guides_decide_what_pulls_the_reference_point() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let smart = cx(&d, &s, &p);
        let (edge, guide_object) = (Point::new(120.0, 101.0), Point::new(350.0, 471.0));
        let (upright, slanted) = (Point::new(451.0, 320.0), Point::new(270.5, 430.5));
        let stays = |cx: &ToolContext, at: Point| {
            for q in [clicked(TransformKind::Rotate, cx, at), dragged(TransformKind::Rotate, cx, at).0] {
                assert_eq!(q, at);
            }
        };
        let moves = |cx: &ToolContext, at: Point, to: Point| {
            for q in [clicked(TransformKind::Rotate, cx, at), dragged(TransformKind::Rotate, cx, at).0] {
                assert!(q.distance(to) < 1e-6, "{at:?}: {q:?}");
            }
        };
        let points = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        moves(&points, upright, Point::new(450.0, 320.0));
        moves(&points, slanted, Point::new(270.0, 430.0));
        stays(&points, edge);
        stays(&points, guide_object);
        let off = ToolContext { snap_to_point: false, ..points };
        for at in [edge, guide_object, upright, slanted] {
            stays(&off, at);
        }
        let locked = ToolContext { guides_pickable: false, ..cx(&d, &s, &p) };
        moves(&locked, guide_object, Point::new(350.0, 470.0));
        moves(&locked, upright, Point::new(450.0, 320.0));
        moves(&locked, slanted, Point::new(270.0, 430.0));
        let hidden = ToolContext { guides_pickable: false, guides_visible: false, ..smart };
        for at in [guide_object, upright, slanted] {
            stays(&hidden, at);
        }
        moves(&hidden, edge, Point::new(120.0, 100.0));
        // A guide object still selected when the guides are hidden.
        let mut with_guide = s.clone();
        let guide = d.layers[0].children().into_iter().flatten().find(|n| n.is_guide() && !n.is_ruler_guide()).unwrap();
        with_guide.add(guide.id);
        stays(&ToolContext { selection: &with_guide, ..hidden }, guide_object);
    }

    /// Guides hidden while the reference point is dragged stop pulling it, at the release too, and
    /// pull it again once shown. Locked guides keep pulling it, and switching Smart Guides off lets
    /// go of the paths.
    #[test]
    fn view_options_changed_during_a_reference_point_drag_take_effect() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let shown = cx(&d, &s, &p);
        let hidden = ToolContext { guides_pickable: false, guides_visible: false, ..cx(&d, &s, &p) };
        let locked = ToolContext { guides_pickable: false, ..cx(&d, &s, &p) };
        let points = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        let (guide_object, ruler) = (Point::new(350.0, 471.0), Point::new(451.0, 320.0));
        for (at, on_guide, when_points) in
            [(guide_object, Point::new(350.0, 470.0), guide_object), (ruler, Point::new(450.0, 320.0), Point::new(450.0, 320.0))]
        {
            let mut t = TransformTool::new(TransformKind::Rotate);
            let from = t.reference_point(&shown).unwrap();
            t.pointer(&shown, &ev(PointerKind::Down, from.x, from.y));
            for (cx, want) in [(&shown, on_guide), (&hidden, at), (&locked, on_guide), (&hidden, at), (&shown, on_guide), (&points, when_points)] {
                t.pointer(cx, &ev(PointerKind::Drag, at.x, at.y));
                assert_eq!(t.drag.unwrap().pointer, want);
            }
            t.pointer(&hidden, &ev(PointerKind::Up, at.x, at.y));
            assert_eq!(t.reference_point(&hidden), Some(at));
        }
        // Begun with the grid or pixels snapping instead, then switched off.
        let grid = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
        let pixels = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
        for start in [&grid, &pixels] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            let from = t.reference_point(start).unwrap();
            t.pointer(start, &ev(PointerKind::Down, from.x, from.y));
            t.pointer(start, &ev(PointerKind::Drag, 350.0, 471.0));
            assert_ne!(t.drag.unwrap().pointer, Point::new(350.0, 470.0));
            t.pointer(&shown, &ev(PointerKind::Drag, 350.0, 471.0));
            assert_eq!(t.drag.unwrap().pointer, Point::new(350.0, 470.0));
        }
    }

    /// A snapping distance changed while the reference point is dragged counts from the next move on,
    /// at the release too: the Smart Guides tolerance, and Snap to Point's with Smart Guides off. So
    /// does Anchor/Path Labels.
    #[test]
    fn snapping_preferences_changed_during_a_reference_point_drag_take_effect() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let smart = cx(&d, &s, &p);
        let points = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        // 6 px from the upright ruler guide.
        let (at, on_guide) = (Point::new(456.0, 320.0), Point::new(450.0, 320.0));
        for (near, far) in [
            (&smart, &ToolContext { snapping_tolerance: 8.0, ..cx(&d, &s, &p) }),
            (&points, &ToolContext { smart_guides: false, snap_tolerance: 8.0, ..cx(&d, &s, &p) }),
        ] {
            for (last, want) in [(near, at), (far, on_guide)] {
                let mut t = TransformTool::new(TransformKind::Rotate);
                let from = t.reference_point(near).unwrap();
                t.pointer(near, &ev(PointerKind::Down, from.x, from.y));
                for (cx, want) in [(near, at), (far, on_guide), (near, at), (far, on_guide)] {
                    t.pointer(cx, &ev(PointerKind::Drag, at.x, at.y));
                    assert_eq!(t.drag.unwrap().pointer, want);
                }
                t.pointer(last, &ev(PointerKind::Up, at.x, at.y));
                assert_eq!(t.reference_point(last), Some(want));
            }
        }
        let unlabeled = ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Rotate);
        let from = t.reference_point(&smart).unwrap();
        t.pointer(&smart, &ev(PointerKind::Down, from.x, from.y));
        for (cx, want) in [(&smart, vec!["path"]), (&unlabeled, vec![]), (&smart, vec!["path"])] {
            t.pointer(cx, &ev(PointerKind::Drag, 120.0, 102.0));
            assert_eq!(labels(&t, cx), want);
        }
    }

    /// A ruler guide locked on its own, or on a locked layer, still pulls the reference point, as it
    /// pulls the points of the other tools.
    #[test]
    fn a_ruler_guide_locked_on_its_own_pulls_the_reference_point() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let (at, on_guide) = (Point::new(451.0, 320.0), Point::new(450.0, 320.0));
        let guide = d.ruler_guides().iter().find(|g| g.vertical).and_then(|g| g.id).unwrap();
        for id in [guide, d.layers[0].id] {
            let mut d = d.clone();
            d.node_mut(id).unwrap().locked = true;
            assert!(!d.guide_editable(&d.ruler_guide(guide).unwrap()));
            let cx = cx(&d, &s, &p);
            assert_eq!(clicked(TransformKind::Rotate, &cx, at), on_guide);
            assert_eq!(dragged(TransformKind::Rotate, &cx, at).0, on_guide);
        }
    }

    /// A click takes a locked object under the pointer as a target, as a drag of the point does: a
    /// path, a guide object, or one on a locked layer. The object it covers stays a target.
    #[test]
    fn the_reference_point_snaps_to_locked_art() {
        use vectorcraft_doc::{Appearance, Node};
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let (line, guide_object) = ((Point::new(331.0, 129.0), Point::new(330.0, 130.0)), (Point::new(350.0, 471.0), Point::new(350.0, 470.0)));
        let art: Vec<NodeId> = d.layers[0].children().into_iter().flatten().filter(|n| !n.is_ruler_guide()).map(|n| n.id).collect();
        for locked in [art, vec![d.layers[0].id]] {
            let mut d = d.clone();
            for id in locked {
                d.node_mut(id).unwrap().locked = true;
            }
            let cx = cx(&d, &s, &p);
            for (at, want) in [line, guide_object] {
                for q in [clicked(TransformKind::Rotate, &cx, at), dragged(TransformKind::Rotate, &cx, at).0] {
                    assert!(q.distance(want) < 1e-6, "{at:?}: {q:?}");
                }
            }
        }
        // A locked rectangle over the line.
        let mut d = d.clone();
        let mut cover = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(280.0, 80.0, 420.0, 220.0)), Appearance::default_art());
        cover.locked = true;
        d.insert(Some(d.layers[0].id), usize::MAX, cover).unwrap();
        let cx = cx(&d, &s, &p);
        assert!(clicked(TransformKind::Rotate, &cx, line.0).distance(line.1) < 1e-6);
        assert!(clicked(TransformKind::Rotate, &cx, Point::new(281.0, 170.0)).distance(Point::new(280.0, 170.0)) < 1e-6);
    }

    /// Art on a template layer pulls the reference point while templates are shown, and not while
    /// View › Hide Template hides them, also when they are hidden during a drag of the point.
    #[test]
    fn art_on_a_hidden_template_does_not_pull_the_reference_point() {
        use vectorcraft_doc::{Appearance, Node, NodeKind};
        let (mut d, _) = doc_with_paths_and_guides();
        let p = paint();
        if let NodeKind::Layer { template, .. } = &mut d.node_mut(d.layers[0].id).unwrap().kind {
            *template = true;
        }
        // The selection is on a layer of its own.
        let layer = d.add_layer(None);
        let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(600.0, 600.0, 700.0, 700.0)), Appearance::default_art());
        let mut s = Selection::default();
        s.add(square.id);
        d.insert(Some(layer), 0, square).unwrap();
        let shown = cx(&d, &s, &p);
        let hidden = ToolContext { hide_templates: true, ..cx(&d, &s, &p) };
        let (at, on_line) = (Point::new(331.0, 129.0), Point::new(330.0, 130.0));
        let lands = |what: &str, q: Point, want: Point| assert!(q.distance(want) < 1e-6, "{what}: {q:?}");
        for (cx, want) in [(&shown, on_line), (&hidden, at)] {
            lands("clicked", clicked(TransformKind::Rotate, cx, at), want);
            lands("dragged", dragged(TransformKind::Rotate, cx, at).0, want);
        }
        let mut t = TransformTool::new(TransformKind::Rotate);
        let from = t.reference_point(&shown).unwrap();
        t.pointer(&shown, &ev(PointerKind::Down, from.x, from.y));
        for (cx, want) in [(&shown, on_line), (&hidden, at), (&shown, on_line)] {
            t.pointer(cx, &ev(PointerKind::Drag, at.x, at.y));
            lands("switched during a drag", t.drag.unwrap().pointer, want);
        }
        // Selected: the art on the template, and a layer with the template as its sublayer.
        let template = d.remove(d.layers.iter().find(|l| l.is_template()).unwrap().id).unwrap();
        let line =
            template.children().into_iter().flatten().find(|n| n.geometric_bounds() == Some(Rect::new(300.0, 100.0, 400.0, 200.0))).unwrap().id;
        d.insert(Some(layer), 0, (*template).clone()).unwrap();
        for id in [line, layer] {
            let mut s = Selection::default();
            s.add(id);
            let shown = cx(&d, &s, &p);
            lands("selected", clicked(TransformKind::Rotate, &shown, at), on_line);
            lands("selected, hidden", clicked(TransformKind::Rotate, &ToolContext { hide_templates: true, ..shown }, at), at);
        }
    }

    /// A transform drag pressed beside an edge or a ruler guide still starts from the pressed
    /// point: only an anchor or a center takes hold of it.
    #[test]
    fn a_transform_drag_does_not_start_from_a_path_or_a_ruler_guide() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let cx = cx(&d, &s, &p);
        for start in [Point::new(120.0, 102.0), Point::new(452.0, 320.0)] {
            let mut t = TransformTool::new(TransformKind::Scale);
            t.pointer(&cx, &ev(PointerKind::Down, start.x, start.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, start.x - 17.0, start.y + 60.0));
            let to = t.drag.unwrap().pointer;
            assert!((matrix(&a[1]) * start).distance(to) < 1e-9, "{start:?}: {a:?}");
        }
    }

    /// The second point of a Reflect axis lands on a path, where the hovered line shows it.
    #[test]
    fn the_second_point_of_a_reflect_axis_snaps_to_a_path() {
        let (d, s) = doc_with_paths_and_guides();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Reflect);
        click(&mut t, &cx, 100.0, 100.0, Mods::default());
        t.pointer(&cx, &ev(PointerKind::Move, 331.0, 129.0));
        let on_line = Point::new(330.0, 130.0);
        assert!(t.axis_to.is_some_and(|q| q.distance(on_line) < 1e-6), "{:?}", t.axis_to);
        let m = reflected(&click(&mut t, &cx, 331.0, 129.0, Mods::default()), false);
        assert!((m * on_line).distance(on_line) < 1e-6, "{m:?}");
    }

    /// Smart Guides while a transform tool drags (#482): the drag starts from the selection's
    /// anchor it grabbed and the pointer lands on another object's anchor, so the scale is exact.
    #[test]
    fn scale_drag_snaps_from_an_anchor_onto_another_objects_anchor() {
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        d.insert(Some(l), 1, Node::path(other, craft_geom::shapes::rectangle(Rect::new(300.0, 260.0, 340.0, 300.0)), Appearance::default_art()))
            .unwrap();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Scale);
        // The reference point on the top-left corner, then a drag from near the bottom-right one
        // to near the other rect's top-left corner.
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
        t.pointer(&c, &ev(PointerKind::Up, 100.0, 100.0));
        t.pointer(&c, &ev(PointerKind::Down, 199.0, 198.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, 302.0, 262.0));
        let m = matrix(&a[1]);
        assert!((m * Point::new(200.0, 200.0)).distance(Point::new(300.0, 260.0)) < 1e-9, "{m:?}");
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, p, .. } if text == "anchor" && *p == Point::new(300.0, 260.0))));
        t.pointer(&c, &ev(PointerKind::Up, 302.0, 262.0));
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })));
        // Smart Guides and Snap to Point off: the pointer is where it is.
        (c.smart_guides, c.snap_to_point) = (false, false);
        t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, 302.0, 262.0));
        assert!((matrix(&a[1]) * Point::new(200.0, 200.0)).distance(Point::new(302.0, 262.0)) < 1e-9);
    }

    /// Sends a click (a press and a release, with `mods`) at `(x, y)` and returns the release's actions.
    fn click(t: &mut TransformTool, cx: &ToolContext, x: f64, y: f64, mods: Mods) -> Vec<Action> {
        assert!(t.pointer(cx, &ev(PointerKind::Down, x, y).with_mods(mods)).is_empty());
        t.pointer(cx, &ev(PointerKind::Up, x, y).with_mods(mods))
    }

    /// Returns the matrix of a two-click reflection: a Begin, one `object.transform` preview with
    /// `copy`, and a Commit.
    fn reflected(a: &[Action], copy: bool) -> Affine {
        assert!(
            matches!(a, [Action::Begin(l), Action::Preview(c, v), Action::Commit] if l == "Reflect" && c == "object.transform" && v["copy"] == copy),
            "{a:?}"
        );
        let m = matrix(&a[1]);
        assert!((m.determinant() + 1.0).abs() < 1e-9, "not a reflection: {m:?}");
        m
    }

    /// The Reflect tool: a click sets the first point of an axis, and a second click reflects the
    /// selection across the line through both points, as one interaction. The next click starts a
    /// new axis.
    #[test]
    fn a_second_reflect_click_reflects_across_the_line_through_both_points() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert_eq!(t.reference_point(&c), Some(Point::new(100.0, 100.0)));
        assert!(t.ends_on_escape(&c));
        // Hovering draws the axis from the first point to the pointer.
        t.pointer(&c, &ev(PointerKind::Move, 200.0, 260.0));
        let line = Overlay::Line { a: Point::new(100.0, 100.0), b: Point::new(200.0, 260.0), color: super::super::CYAN, dashed: true };
        assert!(t.overlays(&c).contains(&line), "{:?}", t.overlays(&c));
        t.hover_ended(&c);
        assert!(!t.overlays(&c).contains(&line), "the axis preview disappears off canvas");
        assert!(t.ends_on_escape(&c), "the first click still establishes an unfinished axis");
        t.pointer(&c, &ev(PointerKind::Move, 200.0, 260.0));
        assert!(t.overlays(&c).contains(&line), "the preview returns on reentry");
        let m = reflected(&click(&mut t, &c, 200.0, 200.0, none), false);
        for fixed in [Point::new(100.0, 100.0), Point::new(200.0, 200.0), Point::new(300.0, 300.0)] {
            assert!((m * fixed).distance(fixed) < 1e-9, "{m:?}");
        }
        assert!((m * Point::new(200.0, 100.0)).distance(Point::new(100.0, 200.0)) < 1e-9, "{m:?}");
        // The axis is used up; the first point stays the reference point.
        assert!(!t.ends_on_escape(&c));
        assert!(!t.overlays(&c).contains(&line));
        assert_eq!(t.reference_point(&c), Some(Point::new(100.0, 100.0)));
        // The next click starts a new axis, and the one after it reflects across a vertical line.
        assert!(click(&mut t, &c, 120.0, 50.0, none).is_empty());
        let m = reflected(&click(&mut t, &c, 120.0, 250.0, none), false);
        assert!((m * Point::new(150.0, 130.0)).distance(Point::new(90.0, 130.0)) < 1e-9, "{m:?}");
    }

    /// #12853: with Shift held, the line from a clicked first point steps by 45° from the page's axes
    /// while hovering, also with the bounding box turned, and the second click reflects across that
    /// line. Shift counts as it is at the hover and at the click's release; Alt with it reflects a
    /// copy across the same line.
    #[test]
    fn shift_steps_a_clicked_reflect_axis_for_the_hovered_line_and_the_second_click() {
        let shift = Mods { shift: true, ..Default::default() };
        for turn in [0.0, 30.0] {
            let (mut d, id) = doc_with_rect();
            d.node_mut(id).unwrap().transform(about(Point::new(150.0, 150.0), Affine::rotate(-f64::to_radians(turn))), false);
            let mut s = Selection::default();
            s.add(id);
            let p = paint();
            let mut c = cx(&d, &s, &p);
            (c.smart_guides, c.snap_to_point) = (false, false);
            let first = Point::new(60.0, 60.0);
            // A few degrees off the page's vertical axis, which is the nearest step.
            let to = first + Vec2::new(5.0, 200.0);
            let hover = |t: &mut TransformTool, mods: Mods| {
                assert!(t.pointer(&c, &ev(PointerKind::Move, to.x, to.y).with_mods(mods)).is_empty());
                let (a, b) = dashed_line(t, &c).unwrap();
                assert!(a.distance(first) < 1e-9, "{a:?}");
                b
            };
            let mut t = TransformTool::new(TransformKind::Reflect);
            for mods in [shift, Mods { alt: true, ..shift }] {
                click(&mut t, &c, first.x, first.y, Mods::default());
                assert!(hover(&mut t, Mods::default()).distance(to) < 1e-9);
                let end = hover(&mut t, mods);
                assert!(end.distance(first + Vec2::new(0.0, to.distance(first))) < 1e-9, "box at {turn}°: {end:?}");
                let m = reflected(&click(&mut t, &c, to.x, to.y, mods), mods.alt);
                assert!((m * end).distance(end) < 1e-9, "the click reflects across another line: {m:?}");
            }
            // Shift let go before the release: the line through the clicked points.
            click(&mut t, &c, first.x, first.y, Mods::default());
            t.pointer(&c, &ev(PointerKind::Down, to.x, to.y).with_mods(shift));
            let m = reflected(&t.pointer(&c, &ev(PointerKind::Up, to.x, to.y)), false);
            assert!((m * to).distance(to) < 1e-9, "{m:?}");
        }
    }

    /// Anchors of a turned object selected with Direct Selection reflect alone across steps from the
    /// page's axes, as do the whole object's copy with Alt and its pattern tiles with the backquote
    /// key: the hovered line is the one the click reflects across.
    #[test]
    fn a_shift_hovered_reflect_axis_follows_what_the_second_click_transforms() {
        let (mut d, id) = doc_with_rect();
        d.node_mut(id).unwrap().transform(about(Point::new(150.0, 150.0), Affine::rotate(-30f64.to_radians())), false);
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let (first, to) = (Point::new(60.0, 60.0), Point::new(65.0, 260.0));
        for (alt, backquote) in [(false, false), (true, false), (false, true)] {
            let mods = Mods { shift: true, alt, ..Default::default() };
            let mut t = TransformTool::new(TransformKind::Reflect);
            click(&mut t, &c, first.x, first.y, Mods::default());
            let mut send = |kind| t.pointer(&c, &PointerEvent { backquote, ..ev(kind, to.x, to.y).with_mods(mods) });
            assert!(send(PointerKind::Move).is_empty() && send(PointerKind::Down).is_empty());
            let m = reflected(&send(PointerKind::Up), alt);
            click(&mut t, &c, first.x, first.y, Mods::default());
            t.pointer(&c, &PointerEvent { backquote, ..ev(PointerKind::Move, to.x, to.y).with_mods(mods) });
            let (_, end) = dashed_line(&t, &c).unwrap();
            assert!((m * end).distance(end) < 1e-9, "alt {alt}, backquote {backquote}: {m:?}");
            assert!((end.x - first.x).abs() < 1e-9, "alt {alt}, backquote {backquote}: {end:?} is off the page's vertical axis");
        }
    }

    /// Alt on the second click reflects a copy and opens no dialog; Alt on a first click still opens
    /// the dialog and starts no axis.
    #[test]
    fn alt_on_the_second_reflect_click_reflects_a_copy() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(click(&mut t, &c, 250.0, 100.0, Mods::default()).is_empty());
        let m = reflected(&click(&mut t, &c, 250.0, 200.0, alt()), true);
        assert!((m * Point::new(150.0, 150.0)).distance(Point::new(350.0, 150.0)) < 1e-9, "{m:?}");
        // As for a drag, Alt at the release decides: held only at the press, the original reflects;
        // pressed during the click, a copy does.
        for (press, release) in [(alt(), Mods::default()), (Mods::default(), alt())] {
            assert!(click(&mut t, &c, 250.0, 100.0, Mods::default()).is_empty());
            assert!(t.pointer(&c, &ev(PointerKind::Down, 250.0, 200.0).with_mods(press)).is_empty());
            reflected(&t.pointer(&c, &ev(PointerKind::Up, 250.0, 200.0).with_mods(release)), release.alt);
        }
        // Alt on a first click: the dialog, and the click after it is a first click again.
        assert_eq!(
            click(&mut t, &c, 120.0, 130.0, alt()),
            vec![Action::Dialog("reflect".into(), json!({"axis": "vertical", "origin": [120.0, 130.0]}))]
        );
        assert!(!t.ends_on_escape(&c));
        assert!(click(&mut t, &c, 130.0, 160.0, Mods::default()).is_empty());
        assert!(t.ends_on_escape(&c));
    }

    /// A second click on the first point does not define a line: nothing happens and the axis keeps
    /// waiting. Escape, Enter, a double-click, a changed selection, an edit made outside the tool,
    /// a new reference point and switching tools drop the axis, so the next click starts a new one.
    #[test]
    fn a_reflect_axis_waits_through_a_click_on_its_first_point_and_drops_on_escape_or_a_new_selection() {
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        d.insert(
            Some(l),
            1,
            vectorcraft_doc::Node::path(
                other,
                craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 340.0, 340.0)),
                vectorcraft_doc::Appearance::default_art(),
            ),
        )
        .unwrap();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let mut t = TransformTool::new(TransformKind::Reflect);
        click(&mut t, &c, 100.0, 100.0, none);
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(click(&mut t, &c, 101.0, 102.0, none).is_empty());
        assert!(click(&mut t, &c, 101.0, 102.0, Mods { shift: true, ..none }).is_empty());
        assert!(t.ends_on_escape(&c));
        reflected(&click(&mut t, &c, 100.0, 200.0, none), false);

        // Each way of dropping the axis, then a click that only starts a new one.
        type DropAxis = fn(&mut TransformTool, &ToolContext);
        let drops: [(&str, DropAxis); 6] = [
            ("escape", |t, c| assert!(t.key(c, ToolKey::Escape, Mods::default()).is_empty())),
            ("enter", |t, c| assert!(matches!(t.key(c, ToolKey::Enter, Mods::default()).as_slice(), [Action::Dialog(..)]))),
            ("double-click", |t, c| assert!(matches!(t.pointer(c, &ev(PointerKind::DoubleClick, 100.0, 100.0)).as_slice(), [Action::Dialog(..)]))),
            ("history", |t, _| t.history_moved()),
            ("origin", |t, _| t.set_option("origin", &json!([10.0, 10.0]))),
            ("deactivate", |t, c| assert!(t.deactivate(c).is_empty())),
        ];
        for (name, drop) in drops {
            click(&mut t, &c, 100.0, 100.0, none);
            assert!(t.ends_on_escape(&c), "{name}");
            drop(&mut t, &c);
            assert!(!t.ends_on_escape(&c), "{name}");
            assert!(click(&mut t, &c, 100.0, 200.0, none).is_empty(), "{name}");
            assert!(t.ends_on_escape(&c), "{name}");
            t.key(&c, ToolKey::Escape, Mods::default());
        }

        // A double-click elsewhere arrives as two clicks and then the double-click: its first click
        // sets the second point and reflects, its second click starts a new axis, and the
        // double-click drops that axis and opens the dialog there.
        click(&mut t, &c, 100.0, 100.0, none);
        reflected(&click(&mut t, &c, 100.0, 200.0, none), false);
        assert!(click(&mut t, &c, 100.0, 200.0, none).is_empty());
        let a = t.pointer(&c, &ev(PointerKind::DoubleClick, 100.0, 200.0));
        assert_eq!(a, vec![Action::Dialog("reflect".into(), json!({"axis": "vertical", "origin": [100.0, 200.0]}))]);
        assert!(!t.ends_on_escape(&c));

        // The selection changed and changed back (or the document edited) moves the revision: the
        // axis set before it does not come back.
        click(&mut t, &c, 100.0, 100.0, none);
        let mut moved = cx(&d, &s, &p);
        (moved.smart_guides, moved.snap_to_point) = (false, false);
        moved.revision = (c.revision.0, c.revision.1 + 1);
        assert!(!t.ends_on_escape(&moved));
        assert!(click(&mut t, &moved, 100.0, 200.0, none).is_empty());
        reflected(&click(&mut t, &moved, 200.0, 200.0, none), false);

        // Another object selected, then nothing selected: the axis set for the first selection
        // does not reflect them.
        click(&mut t, &c, 100.0, 100.0, none);
        let mut s2 = Selection::default();
        s2.add(other);
        let mut c2 = cx(&d, &s2, &p);
        (c2.smart_guides, c2.snap_to_point) = (false, false);
        assert!(!t.ends_on_escape(&c2));
        assert!(click(&mut t, &c2, 100.0, 200.0, none).is_empty());
        let empty = Selection::default();
        let c3 = cx(&d, &empty, &p);
        assert!(t.pointer(&c3, &ev(PointerKind::Down, 100.0, 300.0)).is_empty());
        assert!(t.pointer(&c3, &ev(PointerKind::Up, 100.0, 300.0)).is_empty());
        // Anchors selected with Direct Selection make a different selection too.
        let mut s4 = s.clone();
        s4.anchors.insert(id, [(0, 0), (0, 1)].into());
        let mut c4 = cx(&d, &s4, &p);
        (c4.smart_guides, c4.snap_to_point) = (false, false);
        click(&mut t, &c, 100.0, 100.0, none);
        assert!(!t.ends_on_escape(&c4));
        assert!(click(&mut t, &c4, 100.0, 200.0, none).is_empty());
        // With those anchors selected, the second click reflects them, across the line y = 200.
        let m = reflected(&click(&mut t, &c4, 200.0, 200.0, none), false);
        assert!((m * Point::new(150.0, 150.0)).distance(Point::new(150.0, 250.0)) < 1e-9, "{m:?}");

        // The other transform tools only move the reference point on a second click.
        for kind in [TransformKind::Rotate, TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty(), "{kind:?}");
            assert!(click(&mut t, &c, 100.0, 200.0, none).is_empty(), "{kind:?}");
            assert!(!t.ends_on_escape(&c), "{kind:?}");
            assert_eq!(t.reference_point(&c), Some(Point::new(100.0, 200.0)), "{kind:?}");
        }
    }

    /// Escape pressed between the press and the release of the second click drops the axis and the
    /// press with it: the release starts no new axis and moves no reference point, so the click
    /// after it starts an axis and reflects nothing. Escape during a drag from the first point
    /// cancels the drag and drops the axis too.
    #[test]
    fn escape_during_the_second_reflect_click_cancels_that_click() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert!(t.key(&c, ToolKey::Escape, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert!(!t.ends_on_escape(&c));
        assert_eq!(t.reference_point(&c), Some(Point::new(100.0, 100.0)));
        assert!(click(&mut t, &c, 150.0, 300.0, none).is_empty());
        assert!(t.ends_on_escape(&c));
        // A drag from the first point, then Escape.
        assert!(t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0)).is_empty());
        assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, 100.0, 250.0))[0], Action::Begin("Reflect".into()));
        assert_eq!(t.key(&c, ToolKey::Escape, none), vec![Action::Cancel]);
        assert!(!t.ends_on_escape(&c));
        assert!(t.pointer(&c, &ev(PointerKind::Up, 100.0, 250.0)).is_empty());
        assert!(click(&mut t, &c, 200.0, 200.0, none).is_empty());
    }

    /// Enter between the press and the release of the second click opens the dialog at the first
    /// point and ends the press: the release sets no point and starts no axis. A press the engine
    /// drops ends the same way, with or without an axis waiting, and a dropped drag is canceled. A
    /// press whose document or selection changes before it becomes a drag is dropped.
    #[test]
    fn enter_or_a_dropped_press_during_a_reflect_click_ends_that_press() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let first = Point::new(100.0, 100.0);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert_eq!(t.key(&c, ToolKey::Enter, none), vec![Action::Dialog("reflect".into(), json!({"axis": "vertical", "origin": [100.0, 100.0]}))]);
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert!(!t.ends_on_escape(&c));
        assert_eq!(t.reference_point(&c), Some(first));

        // A dropped first press: its release sets no point and starts no axis.
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert!(t.drop_press(&c).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert!(!t.ends_on_escape(&c));
        assert_eq!(t.reference_point(&c), Some(first));
        // A dropped second press drops the axis too, so the next click is a first click.
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert!(t.drop_press(&c).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert!(!t.ends_on_escape(&c));
        assert!(click(&mut t, &c, 150.0, 300.0, none).is_empty());
        // A dropped drag is canceled, and its release commits nothing.
        assert!(t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0)).is_empty());
        assert_eq!(t.pointer(&c, &ev(PointerKind::Drag, 100.0, 250.0))[0], Action::Begin("Reflect".into()));
        assert_eq!(t.drop_press(&c), vec![Action::Cancel]);
        assert!(t.pointer(&c, &ev(PointerKind::Up, 100.0, 250.0)).is_empty());
        assert!(!t.ends_on_escape(&c));

        // The selection changes between the press and the first drag event: the press is dropped,
        // and neither the drag nor its release transforms anything.
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        let mut moved = cx(&d, &s, &p);
        (moved.smart_guides, moved.snap_to_point) = (false, false);
        moved.revision = (c.revision.0, c.revision.1 + 1);
        assert!(t.pointer(&moved, &ev(PointerKind::Drag, 100.0, 250.0)).is_empty());
        assert!(!t.busy());
        assert!(t.pointer(&moved, &ev(PointerKind::Up, 100.0, 250.0)).is_empty());
    }

    /// A press whose document or selection changes before a release that is not a drag sets no
    /// reference point and starts no Reflect axis, so the next click is a first click.
    #[test]
    fn a_reflect_press_released_after_the_document_changed_sets_nothing() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let mut moved = cx(&d, &s, &p);
        (moved.smart_guides, moved.snap_to_point) = (false, false);
        moved.revision = (c.revision.0, c.revision.1 + 1);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert!(t.pointer(&moved, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert!(!t.ends_on_escape(&moved));
        assert_ne!(t.reference_point(&moved), Some(Point::new(200.0, 200.0)));
        assert!(click(&mut t, &moved, 150.0, 300.0, none).is_empty());
        // The other transform tools set no reference point either.
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0)).is_empty());
        assert!(t.pointer(&moved, &ev(PointerKind::Up, 200.0, 200.0)).is_empty());
        assert_ne!(t.reference_point(&moved), Some(Point::new(200.0, 200.0)));
    }

    /// After a click sets the first point, a drag draws the axis from it (Shift in 45° steps from the
    /// page's axes), and its release uses the axis up. With the selection turned, two clicks still
    /// reflect across the line through the clicked points on the page.
    #[test]
    fn a_drag_after_a_reflect_click_draws_the_axis_from_the_first_point() {
        let (mut d, id) = doc_with_rect();
        let c0 = Point::new(150.0, 150.0);
        d.node_mut(id).unwrap().transform(about(c0, Affine::rotate(-30f64.to_radians())), false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        let none = Mods::default();
        let mut t = TransformTool::new(TransformKind::Reflect);
        click(&mut t, &c, 100.0, 100.0, none);
        t.pointer(&c, &ev(PointerKind::Down, 300.0, 300.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, 100.0, 250.0));
        assert_eq!(a[0], Action::Begin("Reflect".into()));
        let m = matrix(&a[1]);
        assert!((m * Point::new(100.0, 180.0)).distance(Point::new(100.0, 180.0)) < 1e-9, "{m:?}");
        assert!((m * Point::new(150.0, 150.0)).distance(Point::new(50.0, 150.0)) < 1e-9, "{m:?}");
        // Shift: a pointer a few degrees off the page's vertical axis steps onto it.
        let (to, on_axis) = (Point::new(103.0, 150.0), Point::new(100.0, 150.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Default::default() }));
        assert!((matrix(&a[0]) * on_axis).distance(on_axis) < 1e-9, "{a:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, to.x, to.y));
        assert_eq!(up.last(), Some(&Action::Commit));
        assert!(!t.ends_on_escape(&c));
        assert!(click(&mut t, &c, 100.0, 300.0, none).is_empty());
        // Two clicks with the box turned: the line through the clicked points on the page.
        let m = reflected(&click(&mut t, &c, 300.0, 300.0, none), false);
        assert!((m * Point::new(200.0, 250.0)).distance(Point::new(200.0, 350.0)) < 1e-9, "{m:?}");
        // A drag with no axis waiting still draws it from the reference point.
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 50.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, 150.0, 20.0));
        assert!((matrix(&a[1]) * Point::new(100.0, 120.0)).distance(Point::new(200.0, 120.0)) < 1e-9);
    }

    #[test]
    fn reflect_vertical_axis_mirrors_x() {
        let t = TransformTool::new(TransformKind::Reflect);
        let o = Point::new(150.0, 150.0);
        let (m, _) = t.matrix_for(o, Point::new(150.0, 100.0), Point::new(150.0, 50.0), false, Rect::ZERO);
        assert!((m * Point::new(100.0, 120.0)).distance(Point::new(200.0, 120.0)) < 1e-9);
    }

    /// The context of `cx` with [`ToolContext::reflect_drag_draws_axis`] set to `on` and nothing to snap to.
    fn one_drag<'a>(d: &'a vectorcraft_doc::Document, s: &'a Selection, p: &'a crate::PaintDefaults, on: bool) -> ToolContext<'a> {
        ToolContext { reflect_drag_draws_axis: on, smart_guides: false, snap_to_point: false, ..cx(d, s, p) }
    }

    /// Whether the preview `a` asks for a copy.
    fn copies(a: &Action) -> bool {
        let Action::Preview(_, v) = a else { panic!("not a preview: {a:?}") };
        v["copy"] == json!(true)
    }

    /// With the preference on, one drag draws the axis from the pressed point to the pointer: the
    /// art as it was shows during the drag, and the release adds no copy. That holds with an axis waiting from a click, which the drag uses up, and the reference point is the
    /// center again after it. With the preference off, the axis runs from the reference point.
    #[test]
    fn with_the_preference_on_one_drag_draws_the_reflect_axis_from_the_press() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let press = Point::new(250.0, 50.0);
        let corner = Point::new(100.0, 120.0);
        // Straight up, to the right, and along the line y = x - 200.
        for (to, lands) in
            [((250.0, 20.0), Point::new(400.0, 120.0)), ((300.0, 50.0), Point::new(100.0, -20.0)), ((300.0, 100.0), Point::new(320.0, -100.0))]
        {
            for clicked in [false, true] {
                let mut t = TransformTool::new(TransformKind::Reflect);
                if clicked {
                    click(&mut t, &c, 100.0, 100.0, Mods::default());
                    assert!(t.ends_on_escape(&c));
                }
                t.pointer(&c, &ev(PointerKind::Down, press.x, press.y));
                let drag = t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1));
                assert_eq!(drag[0], Action::Begin("Reflect".into()));
                let m = matrix(&drag[1]);
                assert!((m * press).distance(press) < 1e-9 && (m * corner).distance(lands) < 1e-9, "{to:?}: {m:?}");
                assert!(!copies(&drag[1]) && t.shows_original());
                let up = t.pointer(&c, &ev(PointerKind::Up, to.0, to.1));
                assert_eq!((up.len(), up.last()), (2, Some(&Action::Commit)));
                assert_eq!(matrix(&up[0]), m);
                assert!(!copies(&up[0]) && !t.shows_original(), "a release without Alt adds no copy");
                assert_eq!(t.reference_point(&c), Some(Point::new(150.0, 150.0)));
                assert!(!t.ends_on_escape(&c), "no axis waits");
            }
        }
        let off = one_drag(&d, &s, &p, false);
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&off, &ev(PointerKind::Down, press.x, press.y));
        let drag = t.pointer(&off, &ev(PointerKind::Drag, 150.0, 20.0));
        assert!((matrix(&drag[1]) * corner).distance(Point::new(200.0, 120.0)) < 1e-9, "{drag:?}");
        assert!(!copies(&drag[1]) && !t.shows_original());
    }

    /// A one-drag Reflect axis pulled onto another object's anchor keeps that angle at the release,
    /// where the button goes up at the raw pointer position.
    #[test]
    fn a_snapped_one_drag_reflect_axis_keeps_the_snapped_angle_on_release() {
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let target = d.alloc_id();
        let anchor = Point::new(300.0, 110.0);
        d.insert(
            Some(l),
            1,
            Node::path(target, craft_geom::shapes::rectangle(Rect::from_origin_size(anchor, (40.0, 40.0))), Appearance::default_art()),
        )
        .unwrap();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = ToolContext { reflect_drag_draws_axis: true, smart_guides: true, snap_to_point: true, ..cx(&d, &s, &p) };
        let press = Point::new(250.0, 50.0);
        let raw = Point::new(300.6, 110.6);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(t.pointer(&c, &ev(PointerKind::Down, press.x, press.y)).is_empty());
        let drag = t.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y));
        let m = matrix(&drag[1]);
        assert!((m * press).distance(press) < 1e-9 && (m * anchor).distance(anchor) < 1e-9, "{m:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y));
        assert_eq!((up.len(), up.last()), (2, Some(&Action::Commit)));
        assert_eq!(matrix(&up[0]), m);
    }

    /// The same snapped one-drag Reflect axis with direct-selected anchors, which work out the
    /// transform again at the release.
    #[test]
    fn a_snapped_one_drag_reflect_axis_with_direct_selected_anchors_keeps_the_snapped_angle_on_release() {
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let target = d.alloc_id();
        let anchor = Point::new(300.0, 110.0);
        d.insert(
            Some(l),
            1,
            Node::path(target, craft_geom::shapes::rectangle(Rect::from_origin_size(anchor, (40.0, 40.0))), Appearance::default_art()),
        )
        .unwrap();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let p = paint();
        let c = ToolContext { reflect_drag_draws_axis: true, smart_guides: true, snap_to_point: true, ..cx(&d, &s, &p) };
        let press = Point::new(250.0, 50.0);
        let raw = Point::new(300.6, 110.6);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert!(t.pointer(&c, &ev(PointerKind::Down, press.x, press.y)).is_empty());
        let drag = t.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y));
        let m = matrix(&drag[1]);
        assert!((m * press).distance(press) < 1e-9 && (m * anchor).distance(anchor) < 1e-9, "{m:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y));
        assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
        assert_eq!(matrix(&up[0]), m);
    }

    /// A snapped Scale drag with direct-selected anchors works the transform out again at the
    /// release: with the button going up at the raw pointer position, it keeps the snap of the last
    /// drag preview instead of using the unsnapped release position.
    #[test]
    fn a_snapped_scale_drag_with_direct_selected_anchors_keeps_the_snap_on_release() {
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        d.insert(Some(l), 1, Node::path(other, craft_geom::shapes::rectangle(Rect::new(300.0, 260.0, 340.0, 300.0)), Appearance::default_art()))
            .unwrap();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let p = paint();
        let c = ToolContext { smart_guides: true, snap_to_point: true, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Scale);
        assert!(t.pointer(&c, &ev(PointerKind::Down, 199.0, 198.0)).is_empty());
        let raw = Point::new(302.0, 262.0);
        let drag = t.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y));
        let m = matrix(&drag[1]);
        assert!((m * Point::new(200.0, 200.0)).distance(Point::new(300.0, 260.0)) < 1e-9, "{m:?}");
        let up = t.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y));
        assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
        assert_eq!(matrix(&up[0]), m);
    }

    /// With the preference on, Alt at the release of the drag, whether or not it was down before,
    /// keeps the original and adds the reflected copy.
    #[test]
    fn alt_at_the_release_of_a_one_drag_reflect_axis_copies() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        for (during, release) in [(false, true), (true, true), (true, false)] {
            let mods = |on| if on { alt() } else { Mods::default() };
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0).with_mods(mods(during)));
            t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0).with_mods(mods(during)));
            let up = t.pointer(&c, &ev(PointerKind::Up, 250.0, 20.0).with_mods(mods(release)));
            assert_eq!(copies(&up[0]), release, "Alt during the drag: {during}, at the release: {release}");
            assert!((matrix(&up[0]) * Point::new(100.0, 120.0)).distance(Point::new(400.0, 120.0)) < 1e-9);
        }
    }

    #[test]
    fn a_one_drag_reflect_axis_cancels_near_the_raw_press_with_forced_grid_snapping() {
        let (mut d, id) = doc_with_rect();
        d.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = ToolContext { snap_to_grid: true, force_snap_to_grid: true, ..one_drag(&d, &s, &p, true) };
        for (press, to) in [
            (Point::new(253.0, 53.0), Point::new(253.0, 53.0)),
            (Point::new(253.0, 53.0), Point::new(254.0, 53.0)),
            (Point::new(240.0, 40.0), Point::new(247.0, 47.0)),
        ] {
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, press.x, press.y));
            let drag = t.pointer(&c, &ev(PointerKind::Drag, 300.0, 20.0));
            assert_eq!(drag[0], Action::Begin("Reflect".into()));
            let sample = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(matrix(&sample[0]), Affine::IDENTITY);
            assert!(!t.shows_original());
            let overlays = t.overlays(&c);
            assert!(!overlays.iter().any(|o| matches!(o, Overlay::Line { dashed: true, color, .. } if *color == super::super::CYAN)));
            assert!(!overlays.iter().any(|o| matches!(o, Overlay::Measure { .. })));
            assert_eq!(t.pointer(&c, &ev(PointerKind::Up, to.x, to.y)), vec![Action::Cancel]);

            t.pointer(&c, &ev(PointerKind::Down, press.x, press.y));
            t.pointer(&c, &ev(PointerKind::Drag, 300.0, 20.0));
            assert_eq!(t.pointer(&c, &ev(PointerKind::Up, to.x, to.y)), vec![Action::Cancel]);
        }
    }

    /// A release somewhere else than the last drag sample ends the axis there, with Shift as it is then.
    #[test]
    fn a_one_drag_reflect_axis_ends_where_the_button_goes_up() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let shift = Mods { shift: true, ..Mods::default() };
        for (last, to, mods) in
            [((250.0, 20.0), (300.0, 50.0), Mods::default()), ((250.0, 20.0), (300.0, 55.0), shift), ((300.0, 55.0), (300.0, 55.0), shift)]
        {
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
            t.pointer(&c, &ev(PointerKind::Drag, last.0, last.1));
            let up = t.pointer(&c, &ev(PointerKind::Up, to.0, to.1).with_mods(mods));
            assert_eq!(up.last(), Some(&Action::Commit));
            // The axis is horizontal, through y = 50.
            assert!((matrix(&up[0]) * Point::new(120.0, 80.0)).distance(Point::new(120.0, 20.0)) < 1e-9, "{to:?}");
        }
    }

    #[test]
    fn a_sample_that_draws_no_reflect_axis_leaves_the_copy_latch_alone() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mods = |on| if on { alt() } else { Mods::default() };
        for latched in [false, true] {
            let c = ToolContext { alt_drag_keeps_copy: true, ..one_drag(&d, &s, &p, true) };
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
            let drag = t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0).with_mods(mods(latched)));
            assert_eq!(copies(&drag[1]), latched);
            let c = ToolContext { copy_shown: latched, ..c };
            let back = t.pointer(&c, &ev(PointerKind::Drag, 250.0, 50.0).with_mods(mods(!latched)));
            assert_eq!(matrix(&back[0]), Affine::IDENTITY);
            assert!(!copies(&back[0]));
            let drag = t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0));
            assert_eq!(copies(&drag[0]), latched);
            let up = t.pointer(&c, &ev(PointerKind::Up, 250.0, 20.0));
            assert_eq!(up.last(), Some(&Action::Commit));
            assert_eq!(copies(&up[0]), latched);
        }
    }

    #[test]
    fn canceling_a_one_drag_reflect_axis_keeps_the_first_click() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let mut t = TransformTool::new(TransformKind::Reflect);
        let none = Mods::default();
        assert!(click(&mut t, &c, 120.0, 50.0, none).is_empty());
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
        assert!(t.ends_on_escape(&c));
        t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0));
        assert!(t.ends_on_escape(&c));
        t.pointer(&c, &ev(PointerKind::Drag, 250.0, 50.0));
        let previewed = ToolContext { revision: (c.revision.0, c.revision.1 + 2), interaction_base: Some((&s, c.revision.1)), ..c };
        let up = t.pointer(&previewed, &ev(PointerKind::Up, 250.0, 50.0));
        let [Action::Cancel, Action::Notify(what)] = up.as_slice() else { panic!("{up:?}") };
        // Cancel restores the document at a new revision before delivering the notification.
        let restored = ToolContext { revision: (c.revision.0, c.revision.1 + 3), ..c };
        t.notify(&restored, what);
        let m = reflected(&click(&mut t, &restored, 120.0, 250.0, none), false);
        assert!((m * Point::new(150.0, 130.0)).distance(Point::new(90.0, 130.0)) < 1e-9);
    }

    /// With the preference on, a press on the reference point draws the axis too, and does not show the
    /// move cursor. A press let go before it becomes a drag is a click, and Escape during the drag
    /// leaves the reference point where a click put it.
    #[test]
    fn a_one_drag_reflect_axis_starts_on_the_reference_point_and_leaves_clicks_and_escape_alone() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let mut t = TransformTool::new(TransformKind::Reflect);
        assert_eq!(t.cursor(&c, Point::new(150.0, 150.0), Mods::default()), Cursor::Crosshair);
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
        let drag = t.pointer(&c, &ev(PointerKind::Drag, 200.0, 150.0));
        assert!((matrix(&drag[1]) * Point::new(100.0, 120.0)).distance(Point::new(100.0, 180.0)) < 1e-9, "{drag:?}");
        t.pointer(&c, &ev(PointerKind::Up, 200.0, 150.0));
        // A move of 1 pixel is a click.
        let clicked = Point::new(120.0, 80.0);
        t.pointer(&c, &ev(PointerKind::Down, clicked.x, clicked.y));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 121.0, 80.0)).is_empty());
        assert!(t.pointer(&c, &ev(PointerKind::Up, 121.0, 80.0)).is_empty());
        assert_eq!(t.reference_point(&c), Some(clicked));
        assert!(t.ends_on_escape(&c), "the click also sets the first point of an axis");
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
        t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0));
        assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert!(t.pointer(&c, &ev(PointerKind::Up, 250.0, 20.0)).is_empty());
        assert_eq!(t.reference_point(&c), Some(clicked));
        // A drag let go back on the pressed point has drawn no line, so it changes nothing.
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
        for y in [20.0, 51.0] {
            t.pointer(&c, &ev(PointerKind::Drag, 250.0, y));
        }
        assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 250.0, 51.0)), vec![Action::Cancel]);
        assert_eq!(t.reference_point(&c), Some(clicked));
    }

    /// With the preference on, the axis is dashed across the view through the pressed point, on the
    /// line the preview reflects across, on a 45° step with Shift.
    #[test]
    fn a_one_drag_reflect_axis_crosses_the_view_through_the_press() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let press = Point::new(250.0, 50.0);
        let shift = Mods { shift: true, ..Default::default() };
        for (to, mods, along) in [((300.0, 95.0), shift, Vec2::new(1.0, 1.0)), ((290.0, 80.0), Mods::default(), Vec2::new(4.0, 3.0))] {
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, press.x, press.y));
            t.pointer(&c, &ev(PointerKind::Drag, 400.0, 60.0));
            let drag = t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(mods));
            let on_axis = press + along * 10.0;
            assert!((matrix(&drag[0]) * on_axis).distance(on_axis) < 1e-6, "{to:?}: {drag:?}");
            let ends: Vec<Vec2> = t
                .overlays(&c)
                .iter()
                .filter_map(|o| match o {
                    Overlay::Line { a, b, dashed: true, .. } if *a == press => Some(*b - press),
                    _ => None,
                })
                .collect();
            let [one, other] = ends[..] else { panic!("{to:?}: not two halves: {ends:?}") };
            assert!(one.dot(along) > 0.0 && other.dot(along) < 0.0, "{to:?}: {ends:?}");
            for end in [one, other] {
                assert!(end.hypot() > 10_000.0 && end.normalize().cross(along.normalize()).abs() < 1e-9, "{to:?}: {end:?}");
            }
        }
    }

    /// With the preference on, the art as it was shows while the drag moves it, and not while Alt keeps
    /// it beside the copy or a backquote drag reflects only the pattern tiles.
    #[test]
    fn a_one_drag_reflect_axis_shows_the_original_only_while_the_drag_moves_it() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = one_drag(&d, &s, &p, true);
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&c, &ev(PointerKind::Down, 250.0, 50.0));
        assert!(!t.shows_original(), "a press moves nothing");
        t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0));
        assert!(t.shows_original());
        t.pointer(&c, &ev(PointerKind::Drag, 250.0, 20.0).with_mods(alt()));
        assert!(!t.shows_original(), "with Alt");
        t.pointer(&c, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 250.0, 20.0) });
        assert!(!t.shows_original(), "pattern tiles alone");
    }

    /// With the preference on, the first point of the axis snaps as a clicked reference point does: a
    /// press near a corner of the art starts the axis on the corner.
    #[test]
    fn a_one_drag_reflect_axis_starts_on_the_anchor_near_the_press() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = ToolContext { reflect_drag_draws_axis: true, ..cx(&d, &s, &p) };
        let corner = Point::new(200.0, 100.0);
        assert_eq!(clicked(TransformKind::Reflect, &c, Point::new(201.0, 101.0)), corner);
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&c, &ev(PointerKind::Down, 201.0, 101.0));
        let drag = t.pointer(&c, &ev(PointerKind::Drag, 260.0, 37.0));
        assert!((matrix(&drag[1]) * corner).distance(corner) < 1e-9, "{drag:?}");
    }

    /// The ends of the dashed line the tool draws from its reference point, if it draws one.
    fn dashed_line(t: &TransformTool, cx: &ToolContext) -> Option<(Point, Point)> {
        t.overlays(cx).iter().find_map(|o| match o {
            Overlay::Line { a, b, dashed: true, .. } => Some((*a, *b)),
            _ => None,
        })
    }

    /// #12853: with Shift, the dashed line of a Reflect drag is the axis the preview reflects
    /// across, on a 45° step from the page's axes, also with the bounding box turned, and as long as
    /// the pointer is far; without Shift it ends at the pointer. It goes away at the release.
    #[test]
    fn a_reflect_drags_dashed_line_is_the_axis_the_preview_reflects_across() {
        for turn in [0.0, 30.0] {
            let (mut d, id) = doc_with_rect();
            let o = Point::new(150.0, 150.0);
            d.node_mut(id).unwrap().transform(about(o, Affine::rotate(-f64::to_radians(turn))), false);
            let mut s = Selection::default();
            s.add(id);
            let p = paint();
            let mut c = cx(&d, &s, &p);
            (c.smart_guides, c.snap_to_point) = (false, false);
            // 30° from the page's vertical axis: the nearest step is the diagonal.
            let to = o + Vec2::new(50.0, -50.0 * 3f64.sqrt());
            let mut t = TransformTool::new(TransformKind::Reflect);
            t.pointer(&c, &ev(PointerKind::Down, 250.0, 170.0));
            t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y));
            let (a, b) = dashed_line(&t, &c).unwrap();
            assert!(a.distance(o) < 1e-9 && b.distance(to) < 1e-9, "{a:?} {b:?}");
            let drag = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Default::default() }));
            let (a, b) = dashed_line(&t, &c).unwrap();
            assert!(a.distance(o) < 1e-9, "{a:?}");
            assert!((matrix(&drag[0]) * b).distance(b) < 1e-9, "the line is not the axis: {b:?}");
            let step = o + Vec2::new(1.0, -1.0).normalize() * 100.0;
            assert!(b.distance(step) < 1e-9, "box at {turn}°: {b:?} is not {step:?}");
            t.pointer(&c, &ev(PointerKind::Up, to.x, to.y));
            assert_eq!(dashed_line(&t, &c), None);
        }
    }

    /// #12853: the dashed line of a Rotate drag turns from the pressed direction by the turn the
    /// preview makes: Shift's steps, the angle ticks, or the pointer's own. Scale and Shear
    /// draw none.
    #[test]
    fn a_rotate_drags_dashed_line_turns_as_the_preview_does() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let (o, press) = (Point::new(150.0, 150.0), Point::new(150.0, 250.0));
        // The pointer is farther from the center than the press, and the line is as long as that.
        // Smart Guides have nothing to pull it to there.
        let reach = 1.1;
        let to = o + (about(o, Affine::rotate(31f64.to_radians())) * press - o) * reach;
        let free = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let ticked = ToolContext { smart_guides: true, rotation_angle_ticks: true, snap_to_point: false, ..cx(&d, &s, &p) };
        for (c, shift, turn) in [(&free, false, 31.0), (&free, true, 45.0), (&ticked, false, 30.0)] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            t.pointer(c, &ev(PointerKind::Down, press.x, press.y));
            let drag = t.pointer(c, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift, ..Default::default() }));
            assert!((turn_of(&drag[1]) - turn).abs() < 1e-9, "{drag:?}");
            let (a, b) = dashed_line(&t, c).unwrap();
            assert!(a.distance(o) < 1e-9, "{a:?}");
            let end = o + (matrix(&drag[1]) * press - o) * reach;
            assert!(b.distance(end) < 1e-9, "{b:?} is not {end:?} for a turn of {turn}°");
        }
        for kind in [TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            t.pointer(&free, &ev(PointerKind::Down, press.x, press.y));
            t.pointer(&free, &ev(PointerKind::Drag, to.x, to.y));
            assert_eq!(dashed_line(&t, &free), None, "{kind:?}");
        }
    }

    /// Without a click first, Scale and Reflect act about the center of the bounds square to the page,
    /// for a selection turned by 30° too, and give their dialogs that center. Rotate and Shear act
    /// about the center of the turned box, which lies elsewhere for a triangle.
    #[test]
    fn scale_and_reflect_act_about_the_center_of_the_page_bounds_of_a_turned_selection() {
        let (mut d, id) = doc_with_tilted_triangle();
        d.node_mut(id).unwrap().transform(about(Point::new(150.0, 150.0), Affine::rotate(-30f64.to_radians())), false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let c = cx(&d, &s, &p);
        let page = d.bounds_of(&[id], false).unwrap().center();
        let turned = selection_box(&c).unwrap().center();
        assert!(page.distance(turned) > 1.0, "the two centers differ: {page:?} {turned:?}");
        for (kind, want) in
            [(TransformKind::Scale, page), (TransformKind::Reflect, page), (TransformKind::Rotate, turned), (TransformKind::Shear, turned)]
        {
            let mut t = TransformTool::new(kind);
            let at = t.reference_point(&c).unwrap();
            assert!(at.distance(want) < 1e-9, "{kind:?}: {at:?}, not {want:?}");
            let opened = t.key(&c, ToolKey::Enter, Mods::default());
            assert!(matches!(&opened[..], [Action::Dialog(_, v)] if v["origin"] == json!([at.x, at.y])), "{kind:?}: {opened:?}");
        }
        // An upright ruler guide selected with the object counts toward the center. Its line runs
        // the height of the 500 pt artboard.
        let left = d.bounds_of(&[id], false).unwrap().x0;
        let want = Point::new((left + 400.0) / 2.0, 250.0);
        s.guides.push(d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 400.0)));
        let c = cx(&d, &s, &p);
        for kind in [TransformKind::Scale, TransformKind::Reflect] {
            let at = TransformTool::new(kind).reference_point(&c).unwrap();
            assert!(at.distance(want) < 1e-9, "{kind:?}: {at:?}, not {want:?}");
        }
    }

    /// A Repeater whose turned template tiles hold triangles: Scale and Reflect act about the center of
    /// the triangles as drawn, as `object.scale` does, and not of the boxes the tiles are fitted to. A
    /// reflection about it leaves the center that the Info panel shows where it is.
    #[test]
    fn scale_and_reflect_act_about_the_drawn_art_of_a_template_repeater() {
        use std::sync::Arc;
        use vectorcraft_doc::repeater::RepeaterGeometry;
        use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
        use vectorcraft_doc::{Appearance, Node, NodeKind, RepeatKind, RepeatSpec};
        let corners = [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true));
        let (mut d, _) = doc_with_rect();
        let (l, ids) = (d.layers[0].id, [d.alloc_id(), d.alloc_id(), d.alloc_id()]);
        let mut source = Node::path(ids[0], path, Appearance::default_art());
        source.name = Some("Tile".into());
        let boundary = Node::path(ids[1], craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)), Appearance::default());
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
        (grid.geometry, grid.clipped, grid.angle) = (RepeaterGeometry::Template, false, 30.0);
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
        let drawn = {
            let symbols = d.symbol_boxes().with_exact_geometry();
            repeat.expand(Some(&d)).iter().filter_map(|n| n.geometric_bounds_with(&symbols)).reduce(|a, b| a.union(b)).unwrap().center()
        };
        d.insert(Some(l), 0, Node::new(ids[2], NodeKind::Repeat(repeat))).unwrap();
        let mut s = Selection::default();
        s.add(ids[2]);
        let p = paint();
        let mut c = cx(&d, &s, &p);
        (c.smart_guides, c.snap_to_point) = (false, false);
        assert!(selection_bounds(&c).unwrap().center().distance(drawn) > 1e-3, "the fitted boxes have another center");
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&c, &ev(PointerKind::Down, drawn.x + 60.0, drawn.y + 40.0));
        t.pointer(&c, &ev(PointerKind::Drag, drawn.x + 60.0, drawn.y + 80.0));
        let shown = t.readout(&c);
        assert!(matches!(shown, Some(Readout::Reflect { center, .. }) if center.distance(drawn) < 1e-6), "{shown:?}, not {drawn:?}");
        for kind in [TransformKind::Scale, TransformKind::Reflect] {
            let at = TransformTool::new(kind).reference_point(&c).unwrap();
            assert!(at.distance(drawn) < 1e-6, "{kind:?}: {at:?}, not {drawn:?}");
        }
    }

    /// With the selection turned by 30°, a Scale drag stretches along the page's axes, with Shift
    /// along one of them alone, and Reflect's default axis and Shift steps start from the page's.
    /// Whole objects, anchors, an Alt copy and a backquote drag all act so.
    #[test]
    fn scale_and_reflect_drags_follow_the_page_with_a_turned_bounding_box() {
        let (mut d, id) = doc_with_rect();
        let c = Point::new(150.0, 150.0);
        d.node_mut(id).unwrap().transform(about(c, Affine::rotate(-30f64.to_radians())), false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut whole = cx(&d, &s, &p);
        (whole.smart_guides, whole.snap_to_point) = (false, false);
        assert!(selection_box(&whole).unwrap().angle > 29.0, "the box is turned");
        // From (40, 40) beside the center to twice as far across and 10 further down.
        let (from, to) = (c + Vec2::new(40.0, 40.0), c + Vec2::new(80.0, 50.0));
        for (shift, sy) in [(false, 1.25), (true, 1.0)] {
            let mut t = TransformTool::new(TransformKind::Scale);
            t.pointer(&whole, &ev(PointerKind::Down, from.x, from.y));
            let a = t.pointer(&whole, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift, ..Mods::default() }));
            let m = matrix(&a[1]);
            let (at, want) = (c + Vec2::new(10.0, 20.0), c + Vec2::new(20.0, 20.0 * sy));
            assert!((m * at).distance(want) < 1e-9, "shift {shift}: {m:?}");
            assert!(matches!(t.readout(&whole), Some(Readout::Scale { sx, sy: y }) if (sx - 2.0).abs() < 1e-9 && (y - sy).abs() < 1e-9));
        }

        // Shift: a drag 10° off the page's horizontal reflects across it.
        let mut t = TransformTool::new(TransformKind::Reflect);
        t.pointer(&whole, &ev(PointerKind::Down, 250.0, 170.0));
        let to = c + Vec2::from_angle(10f64.to_radians()) * 80.0;
        let a = t.pointer(&whole, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Mods::default() }));
        assert!((matrix(&a[1]) * Point::new(120.0, 100.0)).distance(Point::new(120.0, 200.0)) < 1e-9, "{a:?}");
        // The pointer back on the reference point draws no axis: the page's vertical one.
        let a = t.pointer(&whole, &ev(PointerKind::Drag, c.x, c.y));
        assert!((matrix(&a[0]) * Point::new(120.0, 100.0)).distance(Point::new(180.0, 100.0)) < 1e-9, "{a:?}");

        let mut s = s.clone();
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let mut anchors = crate::testutil::cx(&d, &s, &p);
        (anchors.smart_guides, anchors.snap_to_point) = (false, false);
        let page_axes = |m: Affine| m.as_coeffs()[1].abs() < 1e-9 && m.as_coeffs()[2].abs() < 1e-9;
        let (from, to) = (Point::new(250.0, 250.0), Point::new(300.0, 270.0));
        for (copy, backquote) in [(false, false), (true, false), (false, true)] {
            let mods = if copy { alt() } else { Mods::default() };
            let mut t = TransformTool::new(TransformKind::Scale);
            t.pointer(&anchors, &ev(PointerKind::Down, from.x, from.y));
            let a = t.pointer(&anchors, &PointerEvent { backquote, ..ev(PointerKind::Drag, to.x, to.y) });
            let m = matrix(&a[1]);
            assert!(page_axes(m) && m.as_coeffs()[0] > 1.1 && m.as_coeffs()[3] > 1.1, "backquote {backquote}: {a:?}");
            let up = t.pointer(&anchors, &PointerEvent { backquote, ..ev(PointerKind::Up, to.x, to.y).with_mods(mods) });
            assert_eq!(matrix(&up[0]), m, "copy {copy}, backquote {backquote}");
            let Action::Preview(_, params) = &up[0] else { panic!("no preview: {up:?}") };
            let patterns_only = params["patterns"] == json!(true) && params["objects"] == json!(false);
            assert!(params["copy"] == json!(copy) && patterns_only == backquote, "copy {copy}, backquote {backquote}: {params}");
        }
    }

    /// With the selection turned by 30°, a Shear drag slides its art along the side of the box it
    /// follows, the lever of a press level with the reference point is half the box's own height, and
    /// the readout's axis is that side's angle on the page.
    #[test]
    fn shear_drags_follow_a_turned_bounding_box() {
        let (mut d, id) = doc_with_rect();
        let c = Point::new(150.0, 150.0);
        d.node_mut(id).unwrap().transform(about(c, Affine::rotate(-30f64.to_radians())), false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        (cx.smart_guides, cx.snap_to_point) = (false, false);
        let frame = OrientedBox { angle: 30.0, rect: Rect::ZERO };
        let along = |x: f64, y: f64| c + (frame.to_doc() * Point::new(x, y)).to_vec2();
        // Each drag, two points of the box with where they go, and the axis the readout names: the
        // top side slid along itself, the right side slid along itself, and a press level with the
        // reference point.
        let drags = [
            ((0.0, -50.0), (20.0, -50.0), [((50.0, 50.0), (30.0, 50.0)), ((50.0, 0.0), (50.0, 0.0))], 30.0, 21.801),
            ((50.0, 0.0), (50.0, 20.0), [((50.0, 50.0), (50.0, 70.0)), ((0.0, 50.0), (0.0, 50.0))], 120.0, 21.801),
            ((30.0, 0.0), (50.0, 0.0), [((0.0, 50.0), (20.0, 50.0)), ((50.0, 0.0), (50.0, 0.0))], 30.0, -21.801),
        ];
        for (from, to, moves, axis, angle) in drags {
            for shift in [false, true] {
                let mut t = TransformTool::new(TransformKind::Shear);
                let (from, to) = (along(from.0, from.1), along(to.0, to.1));
                t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
                let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift, ..Mods::default() }));
                let m = matrix(&a[1]);
                for (at, want) in moves {
                    assert!((m * along(at.0, at.1)).distance(along(want.0, want.1)) < 1e-6, "{at:?} shift {shift}: {m:?}");
                }
                let Some(Readout::Shear { axis: x, angle: k, .. }) = t.readout(&cx) else { panic!("no shear readout") };
                assert!((x - axis).abs() < 1e-6 && (k - angle).abs() < 1e-3, "axis {x}, angle {k}");
            }
        }
        // The label beside the pointer keeps its signs: positive along the width, negative along the
        // height, as on a box square to the page.
        let t = TransformTool::new(TransformKind::Shear);
        let b = Rect::new(-50.0, -50.0, 50.0, 50.0);
        for turn in [0.0, 30.0, -90.0] {
            let to_doc = OrientedBox { angle: turn, rect: Rect::ZERO }.to_doc();
            let at = |x: f64, y: f64| to_doc * Point::new(x, y);
            assert_eq!(t.matrix_in(turn, Point::ZERO, at(0.0, -50.0), at(20.0, -50.0), false, b).1, "21.8°", "{turn}");
            assert_eq!(t.matrix_in(turn, Point::ZERO, at(50.0, 0.0), at(50.0, 20.0), false, b).1, "-21.8°", "{turn}");
        }

        // Anchors selected with Direct Selection shear alone along the page's axes; Alt at the
        // release copies the whole object, which shears along its box.
        let mut s = s.clone();
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let mut cx = crate::testutil::cx(&d, &s, &p);
        (cx.smart_guides, cx.snap_to_point) = (false, false);
        let page_axes = |m: Affine| m.as_coeffs()[1].abs() < 1e-9 || m.as_coeffs()[2].abs() < 1e-9;
        let (from, to) = (along(50.0, 0.0), along(50.0, 30.0));
        for copy in [false, true] {
            let mut t = TransformTool::new(TransformKind::Shear);
            t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
            assert!(page_axes(matrix(&a[1])), "{a:?}");
            let up = t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y).with_mods(if copy { alt() } else { Mods::default() }));
            assert_eq!(page_axes(matrix(&up[0])), !copy, "copy {copy}: {up:?}");
        }
    }

    #[test]
    fn shear_horizontal_keeps_origin_row() {
        let t = TransformTool::new(TransformKind::Shear);
        let o = Point::new(150.0, 200.0);
        let (m, _) = t.matrix_for(o, Point::new(150.0, 100.0), Point::new(200.0, 100.0), false, Rect::new(100.0, 100.0, 200.0, 200.0));
        assert!((m * Point::new(100.0, 200.0)).distance(Point::new(100.0, 200.0)) < 1e-9);
        assert!((m * Point::new(150.0, 100.0)).distance(Point::new(200.0, 100.0)) < 1e-9);
    }

    #[test]
    fn shear_shift_vertical_preserves_width() {
        let b = Rect::new(100.0, 100.0, 200.0, 200.0);
        let o = Point::new(150.0, 200.0);
        let t = TransformTool::new(TransformKind::Shear);
        let start = Point::new(100.0, 100.0);
        let p = Point::new(100.0, 190.0);
        let (m, _) = t.matrix_for(o, start, p, true, b);
        assert!((m.transform_rect_bbox(b).width() - b.width()).abs() < 1e-6);
    }

    #[test]
    fn shear_shift_horizontal_preserves_height() {
        let b = Rect::new(100.0, 100.0, 200.0, 200.0);
        let o = Point::new(150.0, 200.0);
        let t = TransformTool::new(TransformKind::Shear);
        let start = Point::new(100.0, 100.0);
        let p = Point::new(190.0, 130.0);
        let (m, _) = t.matrix_for(o, start, p, true, b);
        assert!((m.transform_rect_bbox(b).height() - b.height()).abs() < 1e-6);
    }

    #[test]
    fn nothing_selected_does_nothing() {
        let (d, _) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 150.0)).is_empty());
        assert_eq!(t.cursor(&cx, Point::ZERO, Mods::default()), Cursor::NotAllowed);
    }

    const B: ToolKey = ToolKey::Letter('b');
    const BOX: &str = "object.rotateBoundingBox";
    const ART: &str = "object.transform";
    const ALT: Mods = Mods { shift: false, alt: true, cmd: false, ctrl: false, space: false };
    const SHIFT: Mods = Mods { shift: true, alt: false, cmd: false, ctrl: false, space: false };

    /// The command and the parameters of the only preview in `actions`.
    fn previewed(actions: &[Action]) -> (&str, &Value) {
        let previews: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Preview(command, params) => Some((command.as_str(), params)),
                _ => None,
            })
            .collect();
        let [preview] = previews[..] else { panic!("one preview: {actions:?}") };
        preview
    }

    /// The angle of the bounding box turn that `actions` previews.
    fn box_turn(actions: &[Action]) -> f64 {
        let (command, params) = previewed(actions);
        assert_eq!(command, BOX);
        params["angle"].as_f64().unwrap()
    }

    /// B is Rotate's from the press to the release. It switches what the drag turns, by the same angle, and the next
    /// drag turns the art again.
    #[test]
    fn b_switches_a_rotate_drag_to_the_bounding_box_and_back() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        assert!(!t.claims_key(&cx, B), "with no press B chooses the Paintbrush");
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        assert!(t.claims_key(&cx, B));
        let art = t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
        assert_eq!(previewed(&art).0, ART);
        assert_eq!(t.rotating_box_only(), Some(false));

        let turned = box_turn(&t.key(&cx, B, Mods::default()));
        assert!((turned - t.drag.unwrap().turned).abs() < 1e-9 && turned.abs() > 1.0, "{turned}");
        assert_eq!(t.rotating_box_only(), Some(true));
        assert_eq!(previewed(&t.key(&cx, B, Mods::default())), previewed(&art), "B again turns the art by the same angle");

        t.key(&cx, B, Mods::default());
        let up = t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0));
        assert_eq!(box_turn(&up), turned);
        assert!(matches!(up.last(), Some(Action::Commit)), "{up:?}");
        assert_eq!((t.claims_key(&cx, B), t.rotating_box_only()), (false, None));

        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        assert_eq!(previewed(&t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0))).0, ART);
    }

    /// With Transform Each the art turns about the key object, and the box, which turns for the selection as one, about
    /// the center of the selection.
    #[test]
    fn a_box_only_turn_with_transform_each_acts_about_the_selection() {
        let (mut d, key) = doc_with_rect();
        let second = d.alloc_id();
        let other = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
        d.insert(Some(d.layers[0].id), 1, Node::path(second, other, Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([key, second]);
        s.key = Some(key);
        let p = paint();
        let one = cx(&d, &s, &p);
        let each = ToolContext { transform_key_object_each: true, ..one };
        let start = |c: &ToolContext| {
            let mut t = TransformTool::new(TransformKind::Rotate);
            t.pointer(c, &ev(PointerKind::Down, 450.0, 180.0));
            let art = t.pointer(c, &ev(PointerKind::Drag, 170.0, 420.0));
            (t, art)
        };
        let (mut t, art) = start(&each);
        assert_eq!(previewed(&art).1["keyObjectEach"], true);
        let turned = box_turn(&t.key(&each, B, Mods::default()));
        assert_eq!(turned, box_turn(&start(&one).0.key(&one, B, Mods::default())));
        assert!((turned.abs() - turn_of(&art[1]).abs()).abs() > 1.0, "{turned} {art:?}");
        assert_eq!(previewed(&t.key(&each, B, Mods::default())), previewed(&art));
        t.key(&each, B, Mods::default());
        assert_eq!(box_turn(&t.pointer(&each, &ev(PointerKind::Up, 170.0, 420.0))), turned);
    }

    /// B between the press and the first move applies to the drag, and Reflect, Scale and Shear do not take B.
    #[test]
    fn b_before_the_first_move_applies_to_the_rotate_drag() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        assert!(t.key(&cx, B, Mods::default()).is_empty());
        assert!(box_turn(&t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0))).abs() > 1.0);
        for kind in [TransformKind::Reflect, TransformKind::Scale, TransformKind::Shear] {
            let mut t = TransformTool::new(kind);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
            t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
            assert!(!t.claims_key(&cx, B), "{kind:?}");
            assert!(t.key(&cx, B, Mods::default()).is_empty(), "{kind:?}");
        }
    }

    /// Shift turns the box in steps, with the state it has at each event: also when it goes down with B or comes up
    /// after it and the pointer does not move.
    #[test]
    fn a_box_only_turn_follows_shift() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let steps_off = |deg: f64| (deg / 45.0 - (deg / 45.0).round()).abs() * 45.0;
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 235.0, 205.0));
        let free = box_turn(&t.key(&cx, B, Mods::default()));
        assert!(steps_off(free) > 0.1, "{free}");
        let stepped = box_turn(&t.pointer(&cx, &PointerEvent { mods: SHIFT, ..ev(PointerKind::Drag, 235.0, 205.0) }));
        assert!(steps_off(stepped) < 1e-6 && stepped.abs() > 1.0, "{stepped}");

        // Shift goes down with B, and comes up before the button, with the pointer still.
        for box_only in [true, false] {
            let mut t = TransformTool::new(TransformKind::Rotate);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
            let art = t.pointer(&cx, &ev(PointerKind::Drag, 235.0, 205.0));
            if !box_only {
                t.key(&cx, B, Mods::default());
            }
            t.key(&cx, B, SHIFT);
            assert!((t.drag.unwrap().turned - stepped).abs() < 1e-6, "box only {box_only}");
            let up = t.pointer(&cx, &ev(PointerKind::Up, 235.0, 205.0));
            if box_only {
                assert!((box_turn(&up) - free).abs() < 1e-6, "{up:?}");
            } else {
                assert_eq!(previewed(&up), previewed(&art));
            }
        }
    }

    /// The Ctrl axis lock turns the box to the axis nearest the pointer, and the release commits that angle.
    #[test]
    fn a_box_only_turn_follows_the_ctrl_axis_lock() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        (cx.smart_guides, cx.rotation_ctrl_axis_lock) = (true, true);
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 230.0));
        t.key(&cx, B, Mods::default());
        let locked = box_turn(&t.pointer(&cx, &PointerEvent { mods: ctrl, ..ev(PointerKind::Drag, 165.0, 230.0) }));
        let d = t.drag.unwrap();
        let (_, expected, _) = rotate_for_drag_axis(d.origin(), d.pick, Point::new(165.0, 230.0));
        assert!((locked - expected).abs() < 1e-9 && locked.abs() > 1.0, "{locked} {expected}");
        let up = t.pointer(&cx, &PointerEvent { mods: ctrl, ..ev(PointerKind::Up, 165.0, 231.0) });
        assert!((box_turn(&up) - expected).abs() < 1e-6, "{up:?}");
    }

    /// The level edges of the art pull a turn of the art, and not a turn of its box alone.
    #[test]
    fn a_box_only_turn_leaves_out_the_level_edges() {
        let (d, id) = doc_with_tilted_triangle();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
        let mut t = TransformTool::new(TransformKind::Rotate);
        let pivot = t.reference_point(&cx).unwrap();
        let to = pivot + Vec2::from_angle(-16f64.to_radians()) * 80.0;
        t.pointer(&cx, &ev(PointerKind::Down, pivot.x + 80.0, pivot.y));
        let art = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
        let level = 30f64.atan2(100.0).to_degrees();
        assert!((turn_of(&art[1]).abs() - level).abs() < 1e-9, "{art:?}");
        assert!((box_turn(&t.key(&cx, B, Mods::default())).abs() - 16.0).abs() < 1e-9);
        assert_eq!(tick_count(&t.overlays(&cx), &cx), 0);
        assert_eq!(previewed(&t.key(&cx, B, Mods::default())), previewed(&art));
        assert_eq!(tick_count(&t.overlays(&cx), &cx), 1);
    }

    /// Alt copies the art and never the box: B leaves the copy out and brings it back, also a copy kept after Alt was
    /// let go.
    #[test]
    fn a_box_only_turn_makes_no_copy_and_keeps_the_arts_copy() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.alt_drag_keeps_copy = true;
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &PointerEvent { mods: ALT, ..ev(PointerKind::Down, 250.0, 150.0) });
        assert_eq!(previewed(&t.pointer(&cx, &PointerEvent { mods: ALT, ..ev(PointerKind::Drag, 200.0, 200.0) })).1["copy"], json!(true));
        assert!(box_turn(&t.key(&cx, B, ALT)).abs() > 1.0);
        t.pointer(&cx, &ev(PointerKind::Drag, 210.0, 200.0));
        let art = t.key(&cx, B, Mods::default());
        assert_eq!((previewed(&art).0, &previewed(&art).1["copy"]), (ART, &json!(true)), "the copy is kept with Alt up");
        t.key(&cx, B, ALT);
        let up = t.pointer(&cx, &PointerEvent { mods: ALT, ..ev(PointerKind::Up, 210.0, 200.0) });
        assert!(box_turn(&up).abs() > 1.0);
    }

    /// B does nothing during a drag of a ruler guide, a symbol part, a layer or the reference point.
    #[test]
    fn b_does_nothing_without_a_box_to_turn() {
        use vectorcraft_doc::{Appearance, Node, NodeKind, Symbol};

        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let g = d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 100.0));
        let mut s = Selection::default();
        s.guides.push(g);
        let p = paint();
        let guide = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&guide, &ev(PointerKind::Down, 200.0, 250.0));
        t.pointer(&guide, &ev(PointerKind::Drag, 100.0, 350.0));
        assert!(t.key(&guide, B, Mods::default()).is_empty());
        assert_eq!(previewed(&t.pointer(&guide, &ev(PointerKind::Up, 100.0, 350.0))).0, ART);

        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let rect = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
        let art = Node::group(NodeId(0), vec![rect.into()]);
        d.symbols.push(Symbol { dynamic: true, name: "One".into(), art: art.into() });
        let instance = d.alloc_id();
        let kind = NodeKind::SymbolInstance { symbol: "One".into(), xf: Affine::IDENTITY };
        d.insert(Some(d.layers[0].id), 0, Node::new(instance, kind)).unwrap();
        s.set_symbol_part(instance, vec![0]);
        let part = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&part, &ev(PointerKind::Down, 250.0, 150.0));
        t.pointer(&part, &ev(PointerKind::Drag, 200.0, 200.0));
        assert!(t.key(&part, B, Mods::default()).is_empty());
        assert_eq!(previewed(&t.pointer(&part, &ev(PointerKind::Up, 200.0, 200.0))).0, ART);

        // A layer has no box of its own.
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(d.layers[0].id);
        let layer = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&layer, &ev(PointerKind::Down, 250.0, 150.0));
        t.pointer(&layer, &ev(PointerKind::Drag, 200.0, 200.0));
        assert!(t.key(&layer, B, Mods::default()).is_empty());
        assert_eq!(t.rotating_box_only(), None);

        let mut s = Selection::default();
        s.add(id);
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        let at = t.reference_point(&cx).unwrap();
        t.pointer(&cx, &ev(PointerKind::Down, at.x, at.y));
        t.pointer(&cx, &ev(PointerKind::Drag, at.x + 30.0, at.y));
        assert!(t.claims_key(&cx, B) && t.key(&cx, B, Mods::default()).is_empty());
        assert_eq!(t.rotating_box_only(), None);
        assert!(t.pointer(&cx, &ev(PointerKind::Up, at.x + 30.0, at.y)).is_empty());
    }

    /// With the pointer back at the angle it started from, the objects keep the angles of their own boxes, and the
    /// release records nothing.
    #[test]
    fn a_box_only_drag_that_turned_nothing_changes_nothing() {
        let (mut d, first) = doc_with_rect();
        let mut node = d.node(first).unwrap().clone();
        let second = d.alloc_id();
        node.id = second;
        d.node_mut(first).unwrap().bbox_angle = 15.0;
        node.bbox_angle = -25.0;
        d.insert(Some(d.layers[0].id), 1, node).unwrap();
        let mut s = Selection::default();
        s.add(first);
        s.add(second);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = TransformTool::new(TransformKind::Rotate);
        let at = t.reference_point(&cx).unwrap();
        t.pointer(&cx, &ev(PointerKind::Down, at.x + 100.0, at.y));
        // Straight away from the reference point.
        t.pointer(&cx, &ev(PointerKind::Drag, at.x + 150.0, at.y));
        let still = t.key(&cx, B, Mods::default());
        assert_eq!((previewed(&still).0, &previewed(&still).1["matrix"]), (ART, &matrix_json(Affine::IDENTITY)));
        let drawn = turned_box(&cx, 0.0).unwrap();
        let before = vectorcraft_effects::preview::box_bounds_with(&d, &[first, second], cx.bounds_measure(), false).unwrap();
        assert_eq!((drawn.angle, drawn.rect), (before.angle, before.rect));
        let up = t.pointer(&cx, &ev(PointerKind::Up, at.x + 150.0, at.y));
        assert!(matches!(up[..], [Action::Cancel]), "{up:?}");
    }

    /// The dashed box is drawn at the pointer's angle in place of the reference point. The document of the context has
    /// the box at its old angle, as with Real-time Drawing off.
    #[test]
    fn a_box_only_drag_draws_the_turned_box() {
        let (d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.interaction_doc = Some(&d);
        let mut t = TransformTool::new(TransformKind::Rotate);
        t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
        let target = target_overlays(t.reference_point(&cx).unwrap(), cx.tol(8.0));
        let shows_target = |shown: &[Overlay]| shown.iter().any(|o| format!("{o:?}") == format!("{:?}", target[0]));
        assert!(shows_target(&t.overlays(&cx)));
        let turned = box_turn(&t.key(&cx, B, Mods::default()));
        let shown = t.overlays(&cx);
        assert!(!shows_target(&shown));
        let outline = shown
            .iter()
            .find_map(|o| match o {
                Overlay::Path { path, dashed: true, .. } => Some(path),
                _ => None,
            })
            .unwrap();
        let first = outline.elements()[0];
        let expected = turned_box(&cx, turned).unwrap();
        assert!((expected.angle - turned).abs() < 1e-6, "the box of the art was square to the page");
        assert_eq!(first, craft_geom::PathEl::MoveTo(expected.corners()[0]));
        assert_eq!(shown.iter().filter(|o| matches!(o, Overlay::Anchor { filled: false, .. })).count(), 8, "a handle at each corner and side");
    }

    /// After releasing a `B`-toggle Rotate drag that turned the box, the Rotate tool keeps showing
    /// the selection's live bounding box (`select::shown_box`) from `cx.doc` — respecting
    /// `cx.show_bbox` and ignoring any earlier `interaction_doc` — until the selection changes
    /// (forgetting the stored IDs so re-selecting does not bring it back) or the tool deactivates.
    #[test]
    fn a_box_only_drag_keeps_showing_the_turned_box_after_release() {
        let (mut d, id) = doc_with_rect();
        let before = d.clone();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut t = TransformTool::new(TransformKind::Rotate);
        let turned = {
            let cx = cx(&d, &s, &p);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
            t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
            let turned = box_turn(&t.key(&cx, B, Mods::default()));
            let up = t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0));
            assert!(matches!(up.last(), Some(Action::Commit)), "{up:?}");
            turned
        };
        d.node_mut(id).unwrap().bbox_angle = craft_geom::normalize_deg(turned);

        let after_cx = cx(&d, &s, &p);
        let shown = t.overlays(&after_cx);
        let outline = shown
            .iter()
            .find_map(|o| match o {
                Overlay::Path { path, dashed: true, .. } => Some(path),
                _ => None,
            })
            .expect("the turned bounding box stays visible after release");
        let expected = crate::select::shown_box(&after_cx).unwrap();
        assert!((expected.angle - craft_geom::normalize_deg(turned)).abs() < 1e-6);
        assert_eq!(outline.elements()[0], craft_geom::PathEl::MoveTo(expected.corners()[0]));
        assert_eq!(shown.iter().filter(|o| matches!(o, Overlay::Anchor { filled: false, .. })).count(), 8);

        // An earlier interaction_doc (e.g. during a Rotate dialog preview) must not override cx.doc.
        let mut preview_cx = cx(&d, &s, &p);
        preview_cx.interaction_doc = Some(&before);
        let preview_outline = t
            .overlays(&preview_cx)
            .into_iter()
            .find_map(|o| match o {
                Overlay::Path { path, dashed: true, .. } => Some(path),
                _ => None,
            })
            .expect("the box still shows while interaction_doc is set");
        assert_eq!(preview_outline.elements()[0], craft_geom::PathEl::MoveTo(expected.corners()[0]));

        // Respect View > Hide Bounding Box / Hide Edges (cx.show_bbox == false).
        let mut hidden_cx = cx(&d, &s, &p);
        hidden_cx.show_bbox = false;
        assert!(t.overlays(&hidden_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "show_bbox=false hides the box");

        // Changing selection forgets the stored IDs so re-selecting the same object does not bring the box back.
        let empty = Selection::default();
        let other_cx = cx(&d, &empty, &p);
        t.after_command(&other_cx);
        assert!(t.overlays(&other_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "clearing selection hides the box");
        assert!(
            t.overlays(&after_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })),
            "re-selecting the object after a selection change does not bring the box back"
        );

        // Selecting an anchor of the same path counts as a selection change too.
        let mut anchor_sel = Selection::default();
        anchor_sel.add(id);
        anchor_sel.anchors.insert(id, [(0, 0)].into());
        let anchor_cx = cx(&d, &anchor_sel, &p);
        t.shown_box = Some(ShownBox { objects: vec![id], anchors: BTreeMap::new(), segments: BTreeMap::new(), guides: vec![] });
        assert!(t.overlays(&anchor_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "selecting an anchor hides the box");
        t.after_command(&anchor_cx);
        assert!(
            t.overlays(&after_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })),
            "re-selecting the whole path after an anchor selection does not bring the box back"
        );

        // Selecting a segment between the same anchors counts as a selection change too.
        let mut seg_sel = anchor_sel.clone();
        seg_sel.anchors.insert(id, [(0, 0), (0, 1)].into());
        let mut two_anchors = seg_sel.clone();
        seg_sel.segments.insert(id, [(0, 0)].into());
        two_anchors.segments.clear();
        let two_anchor_cx = cx(&d, &two_anchors, &p);
        let seg_cx = cx(&d, &seg_sel, &p);
        t.shown_box = Some(ShownBox { objects: vec![id], anchors: two_anchors.anchors.clone(), segments: BTreeMap::new(), guides: vec![] });
        assert!(t.overlays(&seg_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "selecting a segment hides the box");
        t.after_command(&seg_cx);
        assert!(
            t.overlays(&two_anchor_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })),
            "returning to the same anchors after a segment selection does not bring the box back"
        );

        // Adding or removing a selected guide counts as a selection change too.
        let mut guide_sel = Selection::default();
        guide_sel.add(id);
        guide_sel.guides.push(NodeId(99));
        let guide_cx = cx(&d, &guide_sel, &p);
        t.shown_box = Some(ShownBox { objects: vec![id], anchors: BTreeMap::new(), segments: BTreeMap::new(), guides: vec![] });
        assert!(t.overlays(&guide_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "selecting a guide hides the box");
        t.after_command(&guide_cx);
        assert!(
            t.overlays(&after_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })),
            "removing the guide from the selection does not bring the box back"
        );

        // Adding a descendant of a selected group counts as a selection change even when box_ids stays the same.
        let mut gd = vectorcraft_doc::Document::new(500.0, 500.0);
        let child_id = gd.alloc_id();
        let group_id = gd.alloc_id();
        let child = Node::path(child_id, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
        let group = Node::group(group_id, vec![child.into()]);
        gd.insert(Some(gd.layers[0].id), 0, group).unwrap();
        let mut only_group = Selection::default();
        only_group.add(group_id);
        let mut with_child = only_group.clone();
        with_child.add(child_id);
        let group_cx = cx(&gd, &only_group, &p);
        let with_child_cx = cx(&gd, &with_child, &p);
        assert_eq!(box_ids(&group_cx), vec![group_id]);
        assert_eq!(box_ids(&with_child_cx), vec![group_id]);
        t.shown_box = Some(ShownBox { objects: vec![group_id], anchors: BTreeMap::new(), segments: BTreeMap::new(), guides: vec![] });
        assert!(t.overlays(&with_child_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "adding a descendant hides the box");
        t.after_command(&with_child_cx);
        assert!(
            t.overlays(&group_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })),
            "removing the descendant does not bring the box back"
        );

        // Deactivate also clears it.
        t.shown_box = Some(ShownBox { objects: vec![id], anchors: BTreeMap::new(), segments: BTreeMap::new(), guides: vec![] });
        t.deactivate(&after_cx);
        assert!(t.overlays(&after_cx).iter().all(|o| !matches!(o, Overlay::Path { dashed: true, .. })), "deactivate hides the box");
    }

    /// A `B`-toggle Rotate drag performed while an anchor is selected keeps drawing the bounding
    /// box after release (`select::selection_box`, since `select::shown_box` hides it for anchors).
    #[test]
    fn a_box_only_drag_with_an_anchor_selected_keeps_showing_the_box_after_release() {
        let (mut d, id) = doc_with_rect();
        let mut s = Selection::default();
        s.add(id);
        s.anchors.insert(id, [(0, 0)].into());
        let p = paint();
        let mut t = TransformTool::new(TransformKind::Rotate);
        let turned = {
            let cx = cx(&d, &s, &p);
            t.pointer(&cx, &ev(PointerKind::Down, 250.0, 150.0));
            t.pointer(&cx, &ev(PointerKind::Drag, 200.0, 200.0));
            let turned = box_turn(&t.key(&cx, B, Mods::default()));
            let up = t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0));
            assert!(matches!(up.last(), Some(Action::Commit)), "{up:?}");
            turned
        };
        d.node_mut(id).unwrap().bbox_angle = craft_geom::normalize_deg(turned);

        let after_cx = cx(&d, &s, &p);
        assert!(crate::select::shown_box(&after_cx).is_none());
        let expected = crate::select::selection_box(&after_cx).unwrap();
        let shown = t.overlays(&after_cx);
        let outline = shown
            .iter()
            .find_map(|o| match o {
                Overlay::Path { path, dashed: true, .. } => Some(path),
                _ => None,
            })
            .expect("the turned bounding box stays visible after release with an anchor selected");
        assert_eq!(outline.elements()[0], craft_geom::PathEl::MoveTo(expected.corners()[0]));
    }
}
