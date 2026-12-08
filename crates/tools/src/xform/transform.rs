//! Rotate (R), Reflect (O), Scale (S) and Shear tools.
//!
//! The reference point defaults to the centre of the selection. A click sets it (shown as a cyan
//! target); a drag transforms about it with a live preview (Shift constrains to 45° / uniform, Alt
//! at release makes a copy: Alt-drag). Alt-click (the release of a click made with Alt) sets the
//! point and opens the tool's dialog; double-click or Return opens the dialog too. A clicked or
//! Alt-clicked point snaps to the nearest anchor or centre (Snap to Point / Smart Guides), labelled
//! while hovering, so transforms pivot exactly on a corner. A drag starts from the point it grabbed
//! snapped the same way, and the pointer snaps as a drawn point does (Smart Guides: the other
//! objects' anchors, centres and edges; or the grid, pixels, Snap to Point), so a corner dragged
//! onto another object's anchor scales exactly onto it. Scale stretches along the bounding box's
//! own width and height, turned with rotated objects until Reset Bounding Box; Reflect's default
//! axis is the box's vertical one, and Shift constrains a drawn axis to 45° steps from the box.
//! With the Reflect tool, a click also sets the first point of an axis, and a second click
//! reflects the selection across the line through both points (Alt on it reflects a copy); a
//! drag from there draws the axis from that first point.
//!
//! A drag that starts on the reference point moves the point instead of transforming the
//! selection (#11020): the pointer shows a move cursor over it, the dragged point snaps as a drawn
//! point does (the selection's own anchors and center included), and the release sets the point
//! there without changing the document.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, NodeId, OrientedBox};

use super::target_overlays;
use crate::bbox::rotate_for_drag;
use crate::guides::{ContactDomain, DomainRect, PickSnap, PointSnap, Targets};
use crate::select::{matrix_json, selection_bounds, selection_box};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Readout, Tool, ToolContext, ToolKey};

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
    /// The pressed point snapped to an anchor or centre: the reference point on a click, where a
    /// drag starts from.
    pick: Point,
    origin: Point,
    began: bool,
    /// Alt was down at the press: a click opens the dialog, a drag transforms a copy.
    alt: bool,
    bounds: Rect,
    /// The angle of the selection's bounding box: Scale and Reflect act along its axes
    /// ([`TransformTool::matrix_in`]).
    angle: f64,
    /// Anchors are selected with Direct Selection: they transform alone along the page's axes,
    /// and a copy or a pattern-only drag transforms the whole objects along the box
    /// ([`Drag::angle_for`]).
    anchors: bool,
    /// The snapped pointer and Shift at the last drag event, to work out the transform again
    /// when the Alt state at the release changes what it transforms.
    pointer: Point,
    /// The solver frame that accepted the last snapped pointer.
    last_angle: f64,
    shift: bool,
    /// The pointer's own movement since the press, before snapping: a snapped press can turn a
    /// level drag diagonal, so Scale's Shift-drag uses this to pick an axis (#6324).
    moved: Vec2,
    last: Affine,
    /// The document revision at the press: a press whose document or selection changes before it
    /// becomes a drag is dropped, so its reference point is never applied to other objects.
    revision: (u64, u64),
    /// The press was on the reference point: a drag moves the point and transforms nothing.
    pivot: bool,
}

/// How near (in screen pixels) a press must be to the reference point to drag the point itself.
const GRAB_REFERENCE_POINT: f64 = 6.0;

impl Drag {
    /// A drag that transforms the selection has begun, so ending it early cancels an interaction.
    fn transforming(&self) -> bool {
        self.began && !self.pivot
    }

    /// The angle Scale and Reflect act along, for a drag that copies (`copy`) or not, and that
    /// transforms only pattern tiles (`patterns_only`, the backquote key) or not.
    fn angle_for(&self, copy: bool, patterns_only: bool) -> f64 {
        if self.anchors && !copy && !patterns_only { 0.0 } else { self.angle }
    }
}

/// The pointer drag [`TransformTool::solve`] turns into a transform.
struct SolveDrag {
    start: Point,
    p: Point,
    /// The pointer's own movement since the press, before snapping (#6324).
    moved: Vec2,
    shift: bool,
    bounds: Rect,
}

#[derive(Clone, Copy)]
enum ScaleAxis {
    X,
    Y,
}

/// The Shift-axis rule, read from raw pointer motion. The solver and stroke contact search
/// must use the same trajectory; a proposed painted contact must not choose a different axis.
fn shift_scale_axis(from: Vec2, moved: Vec2) -> Option<ScaleAxis> {
    let angle = moved.y.abs().atan2(moved.x.abs()).to_degrees();
    let along = moved.hypot() > 1e-9;
    if along && angle <= 22.5 && from.x.abs() > 1e-6 {
        Some(ScaleAxis::X)
    } else if along && angle >= 67.5 && from.y.abs() > 1e-6 {
        Some(ScaleAxis::Y)
    } else {
        None
    }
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

pub struct TransformTool {
    kind: TransformKind,
    /// Custom reference point and the selection it was set for.
    origin: Option<(Point, Vec<NodeId>)>,
    /// Reflect: the axis whose second point the next click sets.
    axis: Option<Axis>,
    /// The snapped pointer while hovering with an axis waiting, where its dashed line ends.
    axis_to: Option<Point>,
    drag: Option<Drag>,
    measure: Option<(Point, String)>,
    /// What the Info panel shows for the drag in progress.
    readout: Option<Readout>,
    /// Snap feedback while hovering ("anchor" / "center" label), and for the dragged pointer.
    hover: Vec<Overlay>,
    /// What the dragged pointer snaps to, gathered when the drag begins.
    snap: Option<PointSnap>,
    pick_snap: PickSnap,
}

/// The selected objects and ruler guides, which a reference point set by a click belongs to.
fn selected_ids(cx: &ToolContext) -> Vec<NodeId> {
    cx.selection.objects.iter().chain(&cx.selection.guides).copied().collect()
}

fn about(o: Point, a: Affine) -> Affine {
    Affine::translate(o.to_vec2()) * a * Affine::translate(-o.to_vec2())
}

/// The transform `m` of the selection (of a copy with `copy`): of the anchors selected with Direct
/// Selection alone, when there are some.
fn preview(m: Affine, copy: bool, backquote: bool) -> Action {
    let mut params = json!({ "matrix": matrix_json(m), "copy": copy, "anchors": true });
    if backquote {
        params["objects"] = json!(false);
        params["patterns"] = json!(true);
    }
    Action::Preview("object.transform".into(), params)
}

/// Reflection across the line through the origin at angle `theta` (radians, screen space).
pub fn reflect_matrix(o: Point, theta: f64) -> Affine {
    about(o, Affine::rotate(theta) * Affine::scale_non_uniform(1.0, -1.0) * Affine::rotate(-theta))
}

impl TransformTool {
    pub fn new(kind: TransformKind) -> Self {
        Self {
            kind,
            origin: None,
            axis: None,
            axis_to: None,
            drag: None,
            measure: None,
            readout: None,
            hover: vec![],
            snap: None,
            pick_snap: PickSnap::default(),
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
    /// otherwise the centre of its bounding box (rotated with rotated objects). With ruler guides
    /// selected, it is the center of the objects' box and the guides' lines together.
    pub fn reference_point(&self, cx: &ToolContext) -> Option<Point> {
        if let Some((p, ids)) = &self.origin
            && *ids == selected_ids(cx)
            && !ids.is_empty()
        {
            return Some(*p);
        }
        // Anchors selected with Direct Selection transform alone, about their own centre.
        vectorcraft_effects::preview::anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure())
            .map(|b| b.center())
            .or_else(|| if self.guide_lines(cx).is_empty() { selection_box(cx).map(|b| b.center()) } else { self.bounds(cx).map(|b| b.center()) })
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

    /// The bounding box of the selected objects and the lines of the guides the tool transforms.
    fn bounds(&self, cx: &ToolContext) -> Option<Rect> {
        self.guide_lines(cx).into_iter().fold(selection_bounds(cx), |acc, r| Some(acc.map_or(r, |acc| acc.union(r))))
    }

    /// Is there anything selected for the tool to transform?
    fn has_target(&self, cx: &ToolContext) -> bool {
        !cx.selection.is_empty() || !self.guide_lines(cx).is_empty()
    }

    /// Transform for dragging from `start` to `p` about `o`; returns the matrix and a readout.
    pub fn matrix_for(&self, o: Point, start: Point, p: Point, shift: bool, bounds: Rect) -> (Affine, String) {
        self.matrix_in(0.0, o, start, p, shift, bounds)
    }

    /// [`TransformTool::matrix_for`] with the bounding box turned by `angle` (counter-clockwise
    /// degrees): Scale stretches along the box's own width and height, and Reflect's default axis
    /// and Shift's 45° steps start from the box's axes. A Reflect axis drawn by the drag is the
    /// line the pointer draws on the page.
    pub fn matrix_in(&self, angle: f64, o: Point, start: Point, p: Point, shift: bool, bounds: Rect) -> (Affine, String) {
        let (m, a, b) = self.solve(angle, o, SolveDrag { start, p, moved: p - start, shift, bounds });
        (m, self.label(a, b))
    }

    /// The canvas label for the two values [`Self::solve`] gives.
    fn label(&self, a: f64, b: f64) -> String {
        match self.kind {
            TransformKind::Rotate => format!("{:.1}°", -a),
            TransformKind::Reflect => format!("{a:.1}°"),
            TransformKind::Scale => format!("W: {:.1}%\nH: {:.1}%", a * 100.0, b * 100.0),
            TransformKind::Shear => format!("{:.1}°", if a == 0.0 { b } else { -b }),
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
    /// axis in degrees counter-clockwise (Reflect), the scale along the box's width and height
    /// (Scale), or the angle of the shear axis (0 horizontal, 90 vertical) and the shear angle as
    /// `object.shear` takes it (Shear).
    fn solve(&self, angle: f64, o: Point, d: SolveDrag) -> (Affine, f64, f64) {
        let SolveDrag { start, p, moved, shift, bounds } = d;
        let frame = OrientedBox { angle, rect: Rect::ZERO };
        let local = |v: Vec2| frame.to_doc().inverse() * v.to_point();
        match self.kind {
            TransformKind::Rotate => {
                let (a, deg) = rotate_for_drag(o, start, p, shift);
                (a, deg, 0.0)
            }
            TransformKind::Reflect => {
                let mut v = p - o;
                if v.hypot() < 1e-9 {
                    v = (frame.to_doc() * Point::new(0.0, 1.0)).to_vec2();
                } else if shift {
                    v = (frame.to_doc() * craft_geom::constrain_angle(local(v).to_vec2(), 45.0).to_point()).to_vec2();
                }
                let theta = v.y.atan2(v.x);
                (reflect_matrix(o, theta), craft_geom::normalize_deg(-theta.to_degrees()), 0.0)
            }
            TransformKind::Scale => {
                let d0 = local(start - o).to_vec2();
                let d1 = local(p - o).to_vec2();
                let ratio = |a: f64, b: f64| if a.abs() > 1e-6 { b / a } else { 1.0 };
                let (mut sx, mut sy) = (ratio(d0.x, d1.x), ratio(d0.y, d1.y));
                // Shift: a drag within 22.5° of an axis scales along that axis alone, a diagonal
                // one uniformly (#6324). The pointer's own movement decides, in the box's axes; a
                // snapped press can otherwise turn a level drag diagonal. A drag that starts level
                // with the reference point on that axis has nothing to scale it by, so it stays uniform.
                let moved_local = local(moved).to_vec2();
                if shift {
                    match shift_scale_axis(d0, moved_local) {
                        Some(ScaleAxis::X) => sy = 1.0,
                        Some(ScaleAxis::Y) => sx = 1.0,
                        None => {
                            let l2 = d0.hypot2();
                            let k = if l2 > 1e-12 { d1.dot(d0) / l2 } else { 1.0 };
                            sx = k;
                            sy = k;
                        }
                    }
                }
                let clamp = |s: f64| if s.abs() < 1e-4 { 1e-4f64.copysign(s) } else { s };
                let (sx, sy) = (clamp(sx), clamp(sy));
                (about(o, frame.conjugate(Affine::scale_non_uniform(sx, sy))), sx, sy)
            }
            TransformKind::Shear => {
                // The shear axis follows the dominant drag direction. Shift keeps the drag on that
                // axis and locks the object's width (vertical shear) or height (horizontal shear).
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
                if horizontal { (m, 0.0, (-k.atan()).to_degrees()) } else { (m, 90.0, k.atan().to_degrees()) }
            }
        }
    }

    /// Keep new Scale contacts on the path its solver can actually place the grabbed point on.
    fn snap_pointer(&self, cx: &ToolContext, d: Drag, ev: &PointerEvent) -> (Point, Vec<Overlay>) {
        let Some(snap) = &self.snap else { return (ev.pos, vec![]) };
        if self.kind != TransformKind::Scale {
            return snap.snap(cx, ev.pos);
        }
        let angle = d.angle_for(ev.mods.alt, ev.backquote);
        snap.snap_scale_pointer(
            cx,
            ev.pos,
            || {
                let direction = d.pick - d.origin;
                let frame = OrientedBox { angle, rect: Rect::ZERO }.to_doc();
                let local = frame.inverse() * direction.to_point();
                if ev.mods.shift {
                    let moved = frame.inverse() * (ev.pos - d.start).to_point();
                    return Some(match shift_scale_axis(local.to_vec2(), moved.to_vec2()) {
                        Some(ScaleAxis::X) => (frame * Point::new(1.0, 0.0)).to_vec2(),
                        Some(ScaleAxis::Y) => (frame * Point::new(0.0, 1.0)).to_vec2(),
                        None => direction,
                    });
                }
                match (local.x.abs() <= 1e-6, local.y.abs() <= 1e-6) {
                    (true, true) => Some(Vec2::ZERO),
                    (true, false) => Some((frame * Point::new(0.0, 1.0)).to_vec2()),
                    (false, true) => Some((frame * Point::new(1.0, 0.0)).to_vec2()),
                    (false, false) => None,
                }
            },
            || {
                let frame = OrientedBox { angle, rect: Rect::ZERO }.to_doc();
                let to_local = frame.inverse() * Affine::translate(-d.origin.to_vec2());
                let from = frame.inverse() * (d.pick - d.origin).to_point();
                // Shift uses one axis or a projected uniform factor, as the solver does.
                // A fixed solver has no supplemental interval to search.
                if ev.mods.shift && from.to_vec2().hypot2() <= 1e-12 {
                    return None;
                }
                let ranges = |lever: f64| {
                    let active = if ev.mods.shift { lever != 0.0 } else { lever.abs() > 1e-6 };
                    if active {
                        let minimum = lever.abs() * 1e-4;
                        vec![(f64::NEG_INFINITY, -minimum), (minimum, f64::INFINITY)]
                    } else {
                        vec![(f64::NEG_INFINITY, f64::INFINITY)]
                    }
                };
                // Both solver signs remain reachable on every active axis; an
                // inactive grabbed coordinate adds no bound of its own.
                let ys = ranges(from.y);
                let regions = ranges(from.x)
                    .into_iter()
                    .flat_map(|(x0, x1)| ys.iter().map(move |&(y0, y1)| DomainRect { bounds: Rect::new(x0, y0, x1, y1), open: [false; 4] }))
                    .collect();
                Some(ContactDomain { to_local, regions })
            },
            |p| {
                self.solve(angle, d.origin, SolveDrag { start: d.pick, p, moved: ev.pos - d.start, shift: ev.mods.shift, bounds: d.bounds }).0
                    * d.pick
            },
        )
    }

    /// Ends the drag, its snapping and readouts with it.
    fn end_drag(&mut self) -> Option<Drag> {
        self.measure = None;
        self.readout = None;
        self.snap = None;
        self.hover.clear();
        self.drag.take()
    }

    fn dialog(&self, o: Point) -> Action {
        Action::Dialog(self.kind.id().into(), self.kind.dialog_fields(o))
    }

    /// Is `p` on the reference point, close enough for a press there to drag the point?
    fn on_reference_point(&self, cx: &ToolContext, p: Point) -> bool {
        self.reference_point(cx).is_some_and(|r| p.distance(r) <= cx.tol(GRAB_REFERENCE_POINT))
    }
}

impl Tool for TransformTool {
    fn id(&self) -> &'static str {
        self.kind.id()
    }

    fn busy(&self) -> bool {
        self.drag.is_some_and(|d| d.began)
    }

    fn readout(&self, _cx: &ToolContext) -> Option<Readout> {
        self.readout.clone()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Down => {
                let Some(bounds) = self.bounds(cx) else { return vec![] };
                self.hover.clear();
                let (pick, _) = self.pick_snap.snap(cx, p);
                // Alt: decided on release. A click sets the point and opens the dialog; a drag
                // transforms a copy about the reference point as it was. With a Reflect axis waiting
                // for its second point, a drag draws the axis from its first point.
                self.axis_to = None;
                let pivot = self.on_reference_point(cx, p);
                let origin = self.axis_first(cx).or_else(|| self.reference_point(cx)).unwrap_or(bounds.center());
                let anchors = vectorcraft_effects::preview::anchor_bounds_with(cx.selection, cx.doc, cx.bounds_measure()).is_some();
                let angle = selection_box(cx).map_or(0.0, |b| b.angle);
                self.drag = Some(Drag {
                    start: p,
                    pick,
                    origin,
                    began: false,
                    alt: ev.mods.alt,
                    bounds,
                    angle,
                    anchors,
                    pointer: p,
                    last_angle: angle,
                    shift: false,
                    moved: Vec2::ZERO,
                    last: Affine::IDENTITY,
                    revision: cx.revision,
                    pivot,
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
                    if d.pivot {
                        // The selection stays where it is, so its own anchors and center are
                        // targets for the point too.
                        self.snap = Some(PointSnap::new(cx, || Targets::collect(cx.doc, &[], None)));
                    } else {
                        // The selection moves, so only the other objects are targets. The Scale tool's
                        // drag scales; the others move the art about the reference point.
                        let targets = || {
                            let targets = Targets::collect(cx.doc, &cx.selection.objects, None);
                            // Scale validates the solved grab. Other transform trajectories retain
                            // ordinary targets instead of reporting an unreachable painted contact.
                            if self.kind == TransformKind::Scale { targets.with_stroke_edges(cx, &cx.selection.objects, None) } else { targets }
                        };
                        self.snap =
                            Some(if self.kind == TransformKind::Scale { PointSnap::scaling(cx, targets) } else { PointSnap::moving(cx, targets) });
                        out.push(Action::Begin(self.kind.label().into()));
                    }
                }
                if d.pivot {
                    // Dragging the reference point moves it and records nothing in the document.
                    let (p, guides) = self.snap.as_ref().map_or((p, vec![]), |s| s.snap(cx, p));
                    self.hover = guides;
                    d.pointer = p;
                    self.drag = Some(d);
                    return out;
                }
                let moved = p - d.start;
                let (p, guides) = self.snap_pointer(cx, d, ev);
                self.hover = guides;
                let angle = d.angle_for(ev.mods.alt, ev.backquote);
                let (m, a, b) = self.solve(angle, d.origin, SolveDrag { start: d.pick, p, moved, shift: ev.mods.shift, bounds: d.bounds });
                (d.last, d.pointer, d.last_angle, d.shift, d.moved) = (m, p, angle, ev.mods.shift, moved);
                self.drag = Some(d);
                self.measure = Some((p, self.label(a, b)));
                self.readout = Some(self.readout_of(m, a, b, d.bounds));
                out.push(preview(m, ev.mods.alt, ev.backquote));
                out
            }
            PointerKind::Up => {
                // A dragged reference point lands where the pointer is released, snapped as during
                // the drag, so the release position is snapped before the drag's snap state ends.
                let released = match self.drag {
                    Some(d) if d.began && d.pivot => Some(self.snap.as_ref().map_or(p, |s| s.snap(cx, p).0)),
                    _ => None,
                };
                // A changed anchor/copy frame must accept its own painted contact. Keep the
                // last raw position and Shift, as release has always used the last drag.
                let release_pointer = self
                    .drag
                    .filter(|d| {
                        d.began
                            && !d.pivot
                            && d.anchors
                            && self.kind == TransformKind::Scale
                            && cx.snap_to_stroke_edges
                            && d.last_angle != d.angle_for(ev.mods.alt, ev.backquote)
                    })
                    .map(|d| {
                        let release = PointerEvent { pos: d.start + d.moved, mods: Mods { shift: d.shift, ..ev.mods }, ..*ev };
                        self.snap_pointer(cx, d, &release).0
                    });
                let Some(d) = self.end_drag() else { return vec![] };
                if let Some(released) = released {
                    // The reference point dragged to a new place, for the selection as it is. A
                    // Reflect axis waiting from the old point is dropped, as a new point drops it.
                    if d.revision == cx.revision {
                        self.origin = Some((released, selected_ids(cx)));
                        self.drop_axis();
                    }
                    vec![]
                } else if d.began {
                    // The Alt and backquote states at release decide whether the result is a copy
                    // or moves only pattern tiles, and with anchors selected, whether it acts
                    // along the box or the page.
                    let m = if d.anchors {
                        self.solve(
                            d.angle_for(ev.mods.alt, ev.backquote),
                            d.origin,
                            SolveDrag { start: d.pick, p: release_pointer.unwrap_or(d.pointer), moved: d.moved, shift: d.shift, bounds: d.bounds },
                        )
                        .0
                    } else {
                        d.last
                    };
                    // A drag draws a Reflect axis to its end, so it uses up an axis waiting for
                    // its second point.
                    self.drop_axis();
                    vec![preview(m, ev.mods.alt, ev.backquote), Action::Commit]
                } else if d.revision != cx.revision {
                    // The document or the selection changed since the press, as for a drag: the
                    // release sets no reference point or Reflect axis.
                    vec![]
                } else if let (TransformKind::Reflect, Some(first)) = (self.kind, self.axis_first(cx)) {
                    // The second point of a Reflect axis: the selection (with Alt at the release, as
                    // for a drag, a copy) reflects across the line through both points, as one undo
                    // step. A click on the first point does not define a line, so the axis keeps
                    // waiting.
                    if d.pick.distance(first) < cx.tol(3.0) {
                        return vec![];
                    }
                    self.drop_axis();
                    let copy = ev.mods.alt;
                    let (m, _, _) = self.solve(
                        d.angle_for(copy, ev.backquote),
                        first,
                        SolveDrag { start: first, p: d.pick, moved: d.pick - first, shift: false, bounds: d.bounds },
                    );
                    vec![Action::Begin(self.kind.label().into()), preview(m, copy, ev.backquote), Action::Commit]
                } else {
                    // A click sets the reference point; with Alt, it opens the dialog too. With the
                    // Reflect tool, a plain click also sets the first point of an axis.
                    self.origin = Some((d.pick, selected_ids(cx)));
                    self.drop_axis();
                    if d.alt {
                        vec![self.dialog(d.pick)]
                    } else {
                        if self.kind == TransformKind::Reflect {
                            self.axis = Some(Axis {
                                first: d.pick,
                                objects: cx.selection.objects.clone(),
                                anchors: cx.selection.anchors.clone(),
                                revision: cx.revision,
                            });
                        }
                        vec![]
                    }
                }
            }
            PointerKind::DoubleClick => {
                self.end_drag();
                self.drop_axis();
                match self.reference_point(cx) {
                    Some(o) => vec![self.dialog(o)],
                    None => vec![],
                }
            }
            PointerKind::TripleClick => vec![],
            PointerKind::Move => {
                if self.drag.is_none() {
                    let (pick, hover) = if self.has_target(cx) { self.pick_snap.snap(cx, p) } else { (p, vec![]) };
                    self.hover = hover;
                    self.axis_to = self.axis_first(cx).map(|_| pick);
                }
                vec![]
            }
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        match key {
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
                self.reference_point(cx).map(|o| vec![self.dialog(o)]).unwrap_or_default()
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
            Some(d) => Some(d.origin),
            None => self.reference_point(cx),
        };
        if let Some(r) = reference {
            o.extend(target_overlays(r, cx.tol(8.0)));
        }
        o.extend(self.hover.iter().cloned());
        if let (Some(d), TransformKind::Reflect | TransformKind::Rotate) = (self.drag, self.kind)
            && d.began
            && let Some((p, _)) = &self.measure
        {
            o.push(Overlay::Line { a: d.origin, b: *p, color: super::CYAN, dashed: true });
        }
        // A Reflect axis waiting for its second point: a dashed line from its first point to the
        // pointer.
        if self.drag.is_none()
            && let (Some(a), Some(b)) = (self.axis_first(cx), self.axis_to)
        {
            o.push(Overlay::Line { a, b, color: super::CYAN, dashed: true });
        }
        if let (Some((p, t)), true) = (&self.measure, cx.transform_tools_guides) {
            o.push(Overlay::Measure { p: *p + Vec2::new(cx.tol(12.0), cx.tol(12.0)), text: t.clone() });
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

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.drop_axis();
        if self.end_drag().is_some_and(|d| d.transforming()) { vec![Action::Cancel] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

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
        t.pointer(&c, &ev(PointerKind::Move, 175.0, 120.0));
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { .. })));
        // Snapping off: the point stays where it was clicked.
        c.snap_to_point = false;
        c.smart_guides = false;
        t.pointer(&c, &ev(PointerKind::Down, 102.0, 98.0).with_mods(alt()));
        let a = t.pointer(&c, &ev(PointerKind::Up, 102.0, 98.0).with_mods(alt()));
        assert!(matches!(&a[0], Action::Dialog(_, v) if v["origin"] == json!([102.0, 98.0])));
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
        matrix(&a[1])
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
        // Shift on a plain second click does not constrain the line.
        assert!(click(&mut t, &c, 100.0, 100.0, none).is_empty());
        let shift = Mods { shift: true, ..Default::default() };
        let m = reflected(&click(&mut t, &c, 210.0, 190.0, shift), false);
        assert!((m * Point::new(210.0, 190.0)).distance(Point::new(210.0, 190.0)) < 1e-9, "{m:?}");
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

    /// After a click sets the first point, a drag draws the axis from it (Shift in 45° steps from a
    /// turned box), and its release uses the axis up. With the selection turned, two clicks still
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
        // Shift: a pointer a few degrees off the box's vertical axis steps onto it.
        let frame = OrientedBox { angle: 30.0, rect: Rect::ZERO };
        let along = |x: f64, y: f64| Point::new(100.0, 100.0) + (frame.to_doc() * Point::new(x, y)).to_vec2();
        let to = along(3.0, 50.0);
        let a = t.pointer(&c, &ev(PointerKind::Drag, to.x, to.y).with_mods(Mods { shift: true, ..Default::default() }));
        assert!((matrix(&a[0]) * along(0.0, 50.0)).distance(along(0.0, 50.0)) < 1e-9, "{a:?}");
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

    /// With the selection turned by 30°, a Scale drag stretches along the box's own sides, and
    /// Reflect's default axis and Shift steps start from the box's axes while a drawn axis stays
    /// the line drawn on the page.
    #[test]
    fn scale_and_reflect_drags_follow_a_turned_bounding_box() {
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
        // The right side's middle dragged out to twice its distance: the width doubles along the
        // box, and the height stays.
        let mut t = TransformTool::new(TransformKind::Scale);
        let (from, to) = (along(50.0, 0.0), along(100.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
        let m = matrix(&a[1]);
        assert!((m * along(50.0, 50.0)).distance(along(100.0, 50.0)) < 1e-9, "{m:?}");
        assert!((m * along(0.0, 50.0)).distance(along(0.0, 50.0)) < 1e-9, "{m:?}");
        assert!(a.iter().any(|x| matches!(x, Action::Preview(..))));

        let t = TransformTool::new(TransformKind::Reflect);
        // No axis drawn: the box's vertical axis.
        let (m, _) = t.matrix_in(30.0, c, c, c, false, Rect::ZERO);
        assert!((m * along(40.0, 10.0)).distance(along(-40.0, 10.0)) < 1e-9, "{m:?}");
        // Shift: 39° from the box's horizontal axis steps to 45° from it.
        let (m, text) = t.matrix_in(30.0, c, c, along(10.0, 8.0), true, Rect::ZERO);
        assert!((m * along(10.0, 0.0)).distance(along(0.0, 10.0)) < 1e-9, "{m:?}");
        assert_eq!(text, "-15.0°");
        // A drawn axis is the line on the page.
        let (m, _) = t.matrix_in(30.0, c, c, c + Vec2::new(0.0, -50.0), false, Rect::ZERO);
        assert!((m * Point::new(100.0, 120.0)).distance(Point::new(200.0, 120.0)) < 1e-9, "{m:?}");

        // Anchors selected with Direct Selection scale alone along the page's axes; Alt at the
        // release copies the whole object, which scales along its box.
        let mut s = s.clone();
        s.anchors.insert(id, [(0, 0), (0, 1)].into());
        let mut cx = crate::testutil::cx(&d, &s, &p);
        (cx.smart_guides, cx.snap_to_point) = (false, false);
        let page_axes = |m: Affine| m.as_coeffs()[1].abs() < 1e-9 && m.as_coeffs()[2].abs() < 1e-9;
        let (from, to) = (along(50.0, 0.0), along(100.0, 30.0));
        for copy in [false, true] {
            let mut t = TransformTool::new(TransformKind::Scale);
            t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
            let a = t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y));
            assert!(page_axes(matrix(&a[1])), "{a:?}");
            let up = t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y).with_mods(if copy { alt() } else { Mods::default() }));
            assert_eq!(page_axes(matrix(&up[0])), !copy, "copy {copy}: {up:?}");
        }
        // With the backquote key the drag moves only the whole objects' pattern tiles, which
        // scale along the box, both while dragging and at the release.
        let mut t = TransformTool::new(TransformKind::Scale);
        t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y));
        let a = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, to.x, to.y) });
        assert!(!page_axes(matrix(&a[1])), "{a:?}");
        let up = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Up, to.x, to.y) });
        assert!(!page_axes(matrix(&up[0])), "{up:?}");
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
    /// A free stroke snap must not turn into false feedback after uniform-scale projection.
    #[test]
    fn stroke_review_scale_constraint_contact() {
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, selected) = doc_with_rect();
        let layer = d.layers[0].id;
        let target = d.alloc_id();
        let mut appearance = Appearance::default_art();
        appearance.set_fill(vectorcraft_color::Paint::None);
        appearance.stroke_mut().unwrap().width = 10.0;
        // Endpoints and center stay outside the 4 pt reach of every probe, so legacy
        // point/alignment targets cannot stand in for the visible vertical edge at x=205.
        d.insert(Some(layer), 1, Node::path(target, craft_geom::shapes::line(Point::new(210.0, 80.0), Point::new(210.0, 340.0)), appearance))
            .unwrap();
        assert_eq!(d.node(target).unwrap().appearance.stroke_width(), 10.0);
        assert!(!d.node(target).unwrap().appearance.stroke_paint().is_none());
        let mut selection = Selection::default();
        selection.add(selected);
        let paint = paint();
        let document_before = d.clone();
        let selection_before = selection.clone();
        let origin = Point::new(0.0, 0.0);
        let grab = Point::new(100.0, 100.0);
        // Legitimate controls first, then the two ON+Shift cases. Collect all real
        // gestures before assertions, so a failing first ON case cannot hide the second.
        let cases = [
            (false, true, Point::new(202.0, 198.0), Point::new(200.0, 200.0), None),
            (true, false, Point::new(202.0, 198.0), Point::new(205.0, 198.0), Some(Point::new(205.0, 198.0))),
            // Uniform pointer is (200,200); contour contact (205,205) is >4 pt away.
            (true, true, Point::new(202.0, 198.0), Point::new(200.0, 200.0), None),
            // Uniform pointer is (203.5,203.5); (205,205) is within 4 pt along its path.
            (true, true, Point::new(205.0, 202.0), Point::new(205.0, 205.0), Some(Point::new(205.0, 205.0))),
        ];
        let mut observed = Vec::new();
        for (on, shift, raw, _, _) in cases {
            let mut c = cx(&d, &selection, &paint);
            c.snap_to_stroke_edges = on;
            c.snapping_tolerance = 4.0;
            c.smart_guides = true;
            c.snap_to_point = false;
            c.snap_to_grid = false;
            c.snap_to_pixel = false;
            c.snap_to_glyph = false;
            c.snap_tangent = false;
            c.snap_perpendicular = false;
            c.guides = false;
            c.alignment_guides = false;
            c.construction_angles = &[];
            c.anchor_path_labels = true;
            c.measurement_labels = false;
            c.transform_tools_guides = false;
            let mut tool = TransformTool::new(TransformKind::Scale);
            assert!(tool.pointer(&c, &ev(PointerKind::Down, origin.x, origin.y)).is_empty());
            assert!(tool.pointer(&c, &ev(PointerKind::Up, origin.x, origin.y)).is_empty());
            assert_eq!(tool.reference_point(&c), Some(origin), "set the real reference point by clicking");
            assert!(tool.pointer(&c, &ev(PointerKind::Down, grab.x, grab.y)).is_empty());
            assert_eq!(tool.drag.unwrap().pick, grab, "the actual pressed selection corner is the scale grab");
            let mods = Mods { shift, ..Mods::default() };
            let drag = tool.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y).with_mods(mods));
            assert!(
                matches!(drag.as_slice(), [Action::Begin(label), Action::Preview(command, _)] if label == "Scale" && command == "object.transform"),
                "{drag:?}"
            );
            let m = matrix(&drag[1]);
            let labels: Vec<Point> = tool
                .overlays(&c)
                .iter()
                .filter_map(|overlay| match overlay {
                    Overlay::Label { p, text, .. } if text == "stroke edge" => Some(*p),
                    _ => None,
                })
                .collect();
            let up = tool.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y).with_mods(mods));
            assert!(matches!(up.as_slice(), [Action::Preview(_, _), Action::Commit]), "{up:?}");
            assert_eq!(matrix(&up[0]), m, "release retains the actual constrained preview");
            assert!(!tool.busy());
            assert!(!tool.overlays(&c).iter().any(|overlay| matches!(overlay, Overlay::Label { text, .. } if text == "stroke edge")));
            observed.push((m, m * grab, labels));
        }
        assert_eq!(d, document_before, "the tool's preview must not edit the source document");
        assert_eq!(selection, selection_before);
        for ((on, shift, raw, expected, label), (m, actual, labels)) in cases.into_iter().zip(observed) {
            assert!(
                actual.distance(expected) < 1e-9,
                "on={on}, shift={shift}, raw={raw:?}: actual grabbed corner {actual:?}, expected {expected:?}; stroke feedback {labels:?}"
            );
            assert!((m * origin).distance(origin) < 1e-9);
            let coefficients = m.as_coeffs();
            if shift {
                assert!((coefficients[0] - coefficients[3]).abs() < 1e-9, "the real preview must remain uniform: {m:?}");
            }
            match label {
                Some(contact) => {
                    assert_eq!(labels.len(), 1, "on={on}, shift={shift}: {labels:?}");
                    assert!(
                        labels[0].distance(contact) < 1e-9 && labels[0].distance(actual) < 1e-9,
                        "feedback must be at the final solver's actual contact: actual={actual:?}, labels={labels:?}"
                    );
                }
                None => assert!(labels.is_empty(), "no false stroke-edge contact after constraint: {labels:?}"),
            }
        }
    }

    /// Locked Scale axes and the minimum-scale clamp must describe the final grab, not a free snap.
    #[test]
    fn stroke_review_scale_axis_and_clamp_contact() {
        use vectorcraft_doc::{Appearance, Node};

        let cases = [
            (
                "locked axis misses",
                Point::new(100.0, 0.0),
                Point::new(115.0, 80.0),
                Point::new(115.0, 340.0),
                Point::new(107.0, 198.0),
                false,
                Point::new(100.0, 198.0),
                None,
            ),
            (
                "locked axis contacts",
                Point::new(100.0, 0.0),
                Point::new(20.0, 210.0),
                Point::new(400.0, 210.0),
                Point::new(107.0, 202.0),
                false,
                Point::new(100.0, 205.0),
                Some(Point::new(100.0, 205.0)),
            ),
            (
                "clamp rejects unreachable edge",
                Point::ORIGIN,
                Point::new(5.005, -100.0),
                Point::new(5.005, 400.0),
                Point::new(0.001, 0.001),
                true,
                Point::new(0.01, 0.01),
                None,
            ),
            (
                "clamp keeps reachable edge",
                Point::ORIGIN,
                Point::new(5.01, -100.0),
                Point::new(5.01, 400.0),
                Point::new(0.001, 0.001),
                true,
                Point::new(0.01, 0.01),
                Some(Point::new(0.01, 0.01)),
            ),
        ];
        let grab = Point::new(100.0, 100.0);
        let mut observed = Vec::new();
        for (_, origin, from, to, raw, shift, _, _) in cases {
            let (mut d, selected) = doc_with_rect();
            // Keep the ordinary artboard's corners, edges and center away from clamp probes.
            d.artboards[0].rect = Rect::new(-500.0, -300.0, 700.0, 600.0);
            let layer = d.layers[0].id;
            let target = d.alloc_id();
            let mut appearance = Appearance::default_art();
            appearance.set_fill(vectorcraft_color::Paint::None);
            appearance.stroke_mut().unwrap().width = 10.0;
            d.insert(Some(layer), 1, Node::path(target, craft_geom::shapes::line(from, to), appearance)).unwrap();
            assert_eq!(d.node(target).unwrap().appearance.stroke_width(), 10.0);
            let mut selection = Selection::default();
            selection.add(selected);
            let paint = paint();
            let before = d.clone();
            let mut c = cx(&d, &selection, &paint);
            c.snap_to_stroke_edges = true;
            c.snapping_tolerance = 4.0;
            c.smart_guides = false;
            c.snap_to_point = false;
            c.snap_to_grid = false;
            c.snap_to_pixel = false;
            c.snap_to_glyph = false;
            c.snap_tangent = false;
            c.snap_perpendicular = false;
            c.guides = false;
            c.alignment_guides = false;
            c.construction_angles = &[];
            c.anchor_path_labels = true;
            c.measurement_labels = false;
            c.transform_tools_guides = false;
            let mut tool = TransformTool::new(TransformKind::Scale);
            // A normal pre-gesture Smart Guides toggle permits an exact reference click beside
            // the clamp scene's stroke; every observed drag still has the new option and guides ON.
            assert!(tool.pointer(&c, &ev(PointerKind::Down, origin.x, origin.y)).is_empty());
            assert!(tool.pointer(&c, &ev(PointerKind::Up, origin.x, origin.y)).is_empty());
            c.smart_guides = true;
            assert_eq!(tool.reference_point(&c), Some(origin));
            assert!(tool.pointer(&c, &ev(PointerKind::Down, grab.x, grab.y)).is_empty());
            assert_eq!(tool.drag.unwrap().pick, grab);
            let mods = Mods { shift, ..Mods::default() };
            let drag = tool.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y).with_mods(mods));
            assert!(
                matches!(drag.as_slice(), [Action::Begin(label), Action::Preview(command, _)] if label == "Scale" && command == "object.transform"),
                "{drag:?}"
            );
            let m = matrix(&drag[1]);
            let labels: Vec<Point> = tool
                .overlays(&c)
                .iter()
                .filter_map(|overlay| match overlay {
                    Overlay::Label { p, text, .. } if text == "stroke edge" => Some(*p),
                    _ => None,
                })
                .collect();
            let up = tool.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y).with_mods(mods));
            assert!(matches!(up.as_slice(), [Action::Preview(_, _), Action::Commit]), "{up:?}");
            assert_eq!(matrix(&up[0]), m);
            assert!(!tool.busy());
            assert_eq!(d, before);
            observed.push((m, m * grab, labels));
        }
        for ((name, origin, _, _, _, shift, expected, label), (m, actual, labels)) in cases.into_iter().zip(observed) {
            assert!(actual.distance(expected) < 1e-9, "{name}: actual={actual:?}, expected={expected:?}, feedback={labels:?}");
            assert!((m * origin).distance(origin) < 1e-9, "{name}");
            let coefficients = m.as_coeffs();
            if shift {
                assert!((coefficients[0] - 1e-4).abs() < 1e-12 && (coefficients[3] - 1e-4).abs() < 1e-12, "{name}: {m:?}");
            } else {
                assert!((coefficients[0] - 1.0).abs() < 1e-12, "the local x axis stays locked: {name}: {m:?}");
            }
            match label {
                Some(contact) => {
                    assert_eq!(labels.len(), 1, "{name}: {labels:?}");
                    assert!(
                        labels[0].distance(contact) < 1e-8 && labels[0].distance(actual) < 1e-8,
                        "{name}: feedback must describe the actual final grabbed point: actual={actual:?}, labels={labels:?}"
                    );
                }
                None => assert!(labels.is_empty(), "{name}: infeasible contact must have no stroke-edge feedback: {labels:?}"),
            }
        }
    }
    #[test]
    fn review_7909_rotate_keeps_ordinary_contacts_without_false_paint() {
        use vectorcraft_doc::{Appearance, Node};

        for legacy_anchor in [false, true] {
            let (mut d, selected) = doc_with_rect();
            let target = d.alloc_id();
            let mut appearance = Appearance::default_art();
            appearance.set_fill(vectorcraft_color::Paint::None);
            appearance.stroke_mut().unwrap().width = 10.0;
            d.insert(
                Some(d.layers[0].id),
                1,
                Node::path(target, craft_geom::shapes::line(Point::new(180.0, 197.0), Point::new(320.0, 197.0)), appearance),
            )
            .unwrap();
            if legacy_anchor {
                let id = d.alloc_id();
                d.insert(
                    Some(d.layers[0].id),
                    2,
                    Node::path(id, craft_geom::shapes::line(Point::new(250.0, 192.0), Point::new(400.0, 300.0)), Appearance::default()),
                )
                .unwrap();
            }
            let original = d.clone();
            let mut selection = Selection::default();
            selection.add(selected);
            let paint = paint();
            let grab = Point::new(250.0, 150.0);
            let mut results = Vec::new();
            for on in [false, true] {
                let mut c = cx(&d, &selection, &paint);
                c.snap_to_stroke_edges = on;
                c.alignment_guides = false;
                c.construction_angles = &[];
                c.transform_tools_guides = false;
                let mut tool = TransformTool::new(TransformKind::Rotate);
                assert!(tool.pointer(&c, &ev(PointerKind::Down, grab.x, grab.y)).is_empty());
                assert_eq!(tool.drag.unwrap().origin, Point::new(150.0, 150.0));
                let mods = Mods { shift: true, ..Mods::default() };
                let drag = tool.pointer(&c, &ev(PointerKind::Drag, 250.0, 190.0).with_mods(mods));
                assert!(matches!(drag.as_slice(), [Action::Begin(_), Action::Preview(_, _)]));
                let m = matrix(&drag[1]);
                assert!(
                    !tool.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "stroke edge")),
                    "Rotate must not label an unreachable free painted contact"
                );
                let up = tool.pointer(&c, &ev(PointerKind::Up, 250.0, 190.0).with_mods(mods));
                assert!(matches!(up.as_slice(), [Action::Preview(_, _), Action::Commit]));
                assert_eq!(matrix(&up[0]), m);
                assert!(!tool.busy());
                results.push(m);
            }
            assert_eq!(results[0], results[1], "optical targets cannot change this ordinary constrained rotation");
            let expected = if legacy_anchor { Point::new(150.0 + 100.0 / 2.0_f64.sqrt(), 150.0 + 100.0 / 2.0_f64.sqrt()) } else { grab };
            assert!((results[1] * grab).distance(expected) < 1e-9, "ordinary legacy anchor priority is retained");
            assert_eq!(d, original);
        }
    }

    /// Release revalidates a painted Scale contact only when the anchor/copy frame changes.
    #[test]
    fn review_7909_scale_release_rechecks_changed_anchor_frame() {
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, selected) = doc_with_rect();
        let origin = Point::new(150.0, 150.0);
        d.node_mut(selected).unwrap().transform(about(origin, Affine::rotate(-30f64.to_radians())), false);
        let target = d.alloc_id();
        let mut appearance = Appearance::default_art();
        appearance.set_fill(vectorcraft_color::Paint::None);
        appearance.stroke_mut().unwrap().width = 10.0;
        d.insert(
            Some(d.layers[0].id),
            1,
            Node::path(target, craft_geom::shapes::line(Point::new(40.0, 150.0), Point::new(400.0, 150.0)), appearance),
        )
        .unwrap();
        let mut selection = Selection::default();
        selection.add(selected);
        selection.anchors.insert(selected, [(0, 0), (0, 1)].into());
        let paint = paint();
        let before = d.clone();
        let selection_before = selection.clone();
        let frame = OrientedBox { angle: 30.0, rect: Rect::ZERO }.to_doc();
        // Press inside the selected stroke, beyond its optical tolerance, so the actual
        // Smart Guides pick keeps this lever in both page and box solver frames.
        let grab = origin + (frame * Point::new(40.0, 0.0)).to_vec2();
        let raw = Point::new(240.0, 142.0);
        let contact = Point::new(raw.x, 145.0);
        // The centerline is eight points from the pointer, but its painted edge is three.
        // Its endpoints/center are farther away than the four-point snapping tolerance.
        for (on, drag_alt, release_alt) in [(true, false, false), (true, false, true), (true, true, false), (true, true, true), (false, false, true)]
        {
            let mut observed = Vec::new();
            // The second gesture supplies the real final preview in the release frame.
            for preview_alt in [drag_alt, release_alt] {
                let mut c = cx(&d, &selection, &paint);
                c.snap_to_stroke_edges = on;
                c.snapping_tolerance = 4.0;
                c.smart_guides = false;
                c.snap_to_point = false;
                c.snap_to_grid = false;
                c.snap_to_pixel = false;
                c.snap_to_glyph = false;
                c.snap_tangent = false;
                c.snap_perpendicular = false;
                c.guides = false;
                c.alignment_guides = false;
                c.construction_angles = &[];
                c.anchor_path_labels = true;
                c.measurement_labels = false;
                c.transform_tools_guides = false;
                let mut tool = TransformTool::new(TransformKind::Scale);
                assert!(tool.pointer(&c, &ev(PointerKind::Down, origin.x, origin.y)).is_empty());
                assert!(tool.pointer(&c, &ev(PointerKind::Up, origin.x, origin.y)).is_empty());
                assert_eq!(tool.reference_point(&c), Some(origin));
                c.smart_guides = true;
                assert!(tool.pointer(&c, &ev(PointerKind::Down, grab.x, grab.y)).is_empty());
                let d = tool.drag.unwrap();
                assert!(d.anchors && (d.angle - 30.0).abs() < 1e-9);
                assert!(d.pick.distance(grab) < 1e-9);
                let drag = tool.pointer(&c, &ev(PointerKind::Drag, raw.x, raw.y).with_mods(Mods { alt: preview_alt, ..Mods::default() }));
                assert!(
                    matches!(drag.as_slice(), [Action::Begin(label), Action::Preview(command, _)] if label == "Scale" && command == "object.transform")
                );
                let preview = matrix(&drag[1]);
                let contacts: Vec<Point> = tool
                    .overlays(&c)
                    .iter()
                    .filter_map(|overlay| match overlay {
                        Overlay::Label { p, text, .. } if text == "stroke edge" => Some(*p),
                        _ => None,
                    })
                    .collect();
                if on && !preview_alt {
                    assert_eq!(contacts.len(), 1);
                    assert!(contacts[0].distance(contact) < 1e-9 && (preview * grab).distance(contact) < 1e-9);
                } else {
                    assert!(contacts.is_empty(), "the turned frame cannot reach this painted edge: {contacts:?}");
                }
                let up = tool.pointer(&c, &ev(PointerKind::Up, raw.x, raw.y).with_mods(Mods { alt: release_alt, ..Mods::default() }));
                assert!(
                    matches!(up.as_slice(), [Action::Preview(command, v), Action::Commit] if command == "object.transform" && v["copy"] == release_alt)
                );
                let committed = matrix(&up[0]);
                if preview_alt == release_alt {
                    assert_eq!(committed, preview, "an unchanged frame retains the exact preview");
                }
                assert!((committed * origin).distance(origin) < 1e-9);
                assert!(!tool.busy());
                assert!(!tool.overlays(&c).iter().any(|overlay| matches!(overlay, Overlay::Label { text, .. } if text == "stroke edge")));
                observed.push((preview, committed));
            }
            let actual = observed[0].1;
            let expected = observed[1].0;
            assert!(
                actual.as_coeffs().into_iter().zip(expected.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-10),
                "on={on}, Alt {drag_alt}->{release_alt}: release must match a contact accepted by its own frame: actual={actual:?}, expected={expected:?}"
            );
            if on && !release_alt {
                assert!((actual * grab).distance(contact) < 1e-9);
            }
        }
        assert_eq!(d, before, "previews and release do not edit source art");
        assert_eq!(selection, selection_before);
    }
}
