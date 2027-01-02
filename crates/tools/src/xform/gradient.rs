//! Gradient tool (G) and the gradient annotator.
//!
//! Drag across selected objects to set the gradient vector of the paint behind the active proxy
//! (fill or stroke; type objects' runs or selected type paths), a solid paint becoming the default gradient. With nothing
//! selected, the press targets the object under the
//! pointer; a click inside selected art applies the gradient from that point.
//!
//! The annotator is a bar from a round start handle to a square end handle. Drag the start handle
//! (or the bar) to move the gradient, the end handle to change its length, and just past the end
//! to rotate it. The dragged end stays on the bar's line, never nearer the start than
//! `MIN_LENGTH`; Alt-drag the end handle to change the length and angle together. A vector drawn
//! on the art, a click that applies one, and the dragged handles snap as drawn points do (the
//! anchors and paths of the art, and with Snap to Glyph the guides of live type; the end handle
//! without Alt only onto points on the bar's line); Shift keeps the end of a drawn vector, the
//! Alt-dragged end handle or the start handle at 45° steps from the Constrain Angle preference,
//! snapping along that step. Colour stops sit under the bar: click the bar to add
//! one, drag one to move it (Alt drags a copy), drag it off the bar to delete it, and drag a
//! diamond above the bar to move a midpoint. Double-clicking a stop opens its popover. The
//! selected stop (`gradient.selectStop`) is shared with the Gradient and Color panels: Delete or
//! Backspace removes it (never below two stops) and the arrow keys nudge it.
//!
//! A radial gradient also shows its extent: a dashed ellipse around the centre (the start, a
//! ring). Drag the dot on the ellipse across the bar to change the aspect ratio and the ellipse
//! elsewhere to rotate it; the end handle sets the radius. The dot inside the centre ring is the
//! focal point (where the first stop sits): drag it to make the gradient off-centre, back onto
//! the centre to centre it.
//!
//! A conic gradient shows the same extent ellipse, aspect handle and center ring, without a focal
//! dot: the bar runs from the center to where the sweep starts, its stops along it by their share
//! of the turn.
//!
//! A diamond gradient shows its square instead of the ellipse, a corner at the end of the bar,
//! with the same aspect handle and center ring and no focal dot: drag the dot across the bar to
//! stretch the square into a rhombus, and the square elsewhere to rotate it.
//!
//! Dragging the aspect handle of a radial or diamond gradient whose file gave it a negative
//! aspect starts from its size (the aspect's magnitude); only a conic's negative aspect mirrors
//! it.
//!
//! On a freeform gradient the tool edits its points instead (see `freeform`).

use std::borrow::Cow;
use std::collections::HashSet;

use craft_geom::{Affine, Point, Shape, Vec2, constrain_angle_from};
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_color::gradient::{duplicate_stop, insert_stop, midpoint_from_pos, midpoint_pos, move_stop, remove_stop};
use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientStop, Paint};
use vectorcraft_doc::appearance::SharedStack;
use vectorcraft_doc::hit::hit_test;
use vectorcraft_doc::{ColorMode, Document, Node, NodeId, NodeKind, Selection};

use super::freeform::{self, Annotator as FreeformAnnotator};
use crate::direct::{shared_to_stored, to_stored};
use crate::guides::{DrawSnap, Leave};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

const BAR: [u8; 3] = [0x20, 0x20, 0x20];
const LIGHT: [u8; 3] = [0xf0, 0xf0, 0xf0];

// Annotator layout and hit radii, in screen pixels.
/// Start and end handles.
const HANDLE: f64 = 5.0;
/// The end handle dragged without Alt stays at least this far from the start (or at the vector's
/// own length when that is shorter).
const MIN_LENGTH: f64 = 2.0 * HANDLE;
/// The rotate zone reaches this far past the end handle.
const ROTATE: f64 = 14.0;
/// Stop chips sit this far below the bar.
const STOP_GAP: f64 = 10.0;
const STOP_HIT: f64 = 6.0;
/// Midpoint diamonds sit this far above the bar.
const MID_GAP: f64 = 7.0;
const MID_HIT: f64 = 5.0;
/// The bar (where a click adds a stop) reaches this far above it, and down through the stop row.
const BAR_HIT: f64 = 4.0;
/// A radial's focal dot, and the centre ring around it (the start handle).
const FOCAL_HIT: f64 = 3.0;
const CENTRE: f64 = 4.5;
const CENTRE_HIT: f64 = 8.0;
/// A stop dragged farther than this from the bar is deleted on release.
const OFF_BAR: f64 = 24.0;
/// Half the length of the ticks across the bar where the runs of a repeating gradient meet.
const TICK: f64 = 5.0;
/// A press becomes a drag after this much movement.
const DRAG_START: f64 = 3.0;
/// The longest gap between presses that still count as one multi-click (the host's double-click
/// time, `craft::behavior::press::MULTI_CLICK_TIME`), in seconds.
pub const MULTI_CLICK_TIME: f64 = 0.3;
/// Arrow-key nudges of the selected stop (Shift: the big step).
const NUDGE: f32 = 0.01;
const NUDGE_BIG: f32 = 0.1;

/// The gradient annotator: the linear or radial gradient behind the active proxy of the first
/// selected object that has one, placed in document coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotator {
    pub geom: GradientGeom,
    pub gradient: Gradient,
}

/// A part of the annotator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Stop(usize),
    /// The midpoint diamond after stop `i`.
    Mid(usize),
    Start,
    End,
    /// Just past the end (or a radial's extent ellipse): rotates the vector about the start.
    Rotate,
    /// A radial's focal point.
    Focal,
    /// The handle on a radial's extent ellipse, across the bar: the aspect ratio.
    Aspect,
    /// The bar at an offset (0..1): a click adds a stop there.
    Bar(f32),
}

impl Annotator {
    /// The first selected vector gradient, reading the frame paint when only type paths are selected.
    pub fn of(cx: &ToolContext) -> Option<Self> {
        let stroke = !cx.fill_active;
        let (n, item) = vector_gradient_source(cx.doc, cx.selection, stroke, paint_item(cx))?;
        let (g, geom) = n.proxy_gradient(stroke, item)?;
        Some(Self { geom, gradient: g.gradient.clone() })
    }
    /// An annotator showing `stops` on `geom` (the state a drag started from).
    fn with(geom: GradientGeom, stops: &[GradientStop]) -> Self {
        Self { geom, gradient: Gradient::new(GradientKind::Linear, stops.to_vec()) }
    }
    /// Placed by a center and an extent ellipse (radial and conic) or square (diamond)?
    fn radial(&self) -> bool {
        self.gradient.kind.is_centered()
    }
    /// Has a focal point to drag (radial only)?
    fn focal(&self) -> bool {
        self.gradient.kind == GradientKind::Radial
    }
    /// A radial's (or conic's) aspect handle: on the extent ellipse, across the bar from the
    /// stops (a mirrored conic's too: its negative aspect only turns the sweep the other way).
    pub fn aspect_point(&self) -> Point {
        self.geom.start - self.normal() * (self.vector().hypot() * self.geom.aspect.abs())
    }
    /// How far `p` is from a radial's extent ellipse, or a diamond's square (approximately, along
    /// the ray from the center).
    fn off_ellipse(&self, p: Point) -> Option<f64> {
        let m = self.geom.unit_frame()?;
        let q = (m.inverse() * p).to_vec2();
        let rho = if self.gradient.kind == GradientKind::Diamond { q.x.abs() + q.y.abs() } else { q.hypot() };
        (rho > 1e-12).then(|| p.distance(self.geom.start) * (1.0 - 1.0 / rho).abs())
    }
    fn vector(&self) -> Vec2 {
        self.geom.end - self.geom.start
    }
    /// The point at offset `t` along the bar.
    pub fn at(&self, t: f64) -> Point {
        self.geom.start + self.vector() * t
    }
    /// Unit normal to the bar, towards the stop row.
    fn normal(&self) -> Vec2 {
        let v = self.vector();
        let len = v.hypot();
        if len < 1e-12 { Vec2::new(0.0, 1.0) } else { Vec2::new(-v.y, v.x) / len }
    }
    /// Where stop `i`'s chip sits.
    pub fn stop_point(&self, cx: &ToolContext, i: usize) -> Option<Point> {
        let s = self.gradient.stops.get(i)?;
        Some(self.at(s.offset as f64) + self.normal() * cx.tol(STOP_GAP))
    }
    /// Where the midpoint diamond after stop `i` sits.
    pub fn mid_point(&self, cx: &ToolContext, i: usize) -> Option<Point> {
        Some(self.at(midpoint_pos(&self.gradient.stops, i)? as f64) - self.normal() * cx.tol(MID_GAP))
    }
    /// `p` as (offset along the bar, signed distance from it towards the stop row).
    fn project(&self, p: Point) -> (f64, f64) {
        let v = self.vector();
        let l2 = v.hypot2();
        let d = p - self.geom.start;
        if l2 < 1e-18 {
            return (0.0, d.hypot());
        }
        (d.dot(v) / l2, d.dot(self.normal()))
    }
    /// The part under `p`: stops, then midpoints, the handles, the rotate zone and the bar.
    pub fn hit(&self, cx: &ToolContext, p: Point) -> Option<Part> {
        let near = |q: Option<Point>, r: f64| q.is_some_and(|q| q.distance(p) <= cx.tol(r));
        let n = self.gradient.stops.len();
        // The topmost (last drawn) chip wins where chips overlap.
        if let Some(i) = (0..n).rev().find(|i| near(self.stop_point(cx, *i), STOP_HIT)) {
            return Some(Part::Stop(i));
        }
        if let Some(i) = (0..n.saturating_sub(1)).find(|i| near(self.mid_point(cx, *i), MID_HIT)) {
            return Some(Part::Mid(i));
        }
        if near(Some(self.geom.end), HANDLE) {
            return Some(Part::End);
        }
        let radial = self.radial();
        if self.focal() && near(Some(self.geom.focal_point()), FOCAL_HIT) {
            return Some(Part::Focal);
        }
        if near(Some(self.geom.start), if radial { CENTRE_HIT } else { HANDLE }) {
            return Some(Part::Start);
        }
        if radial && near(Some(self.aspect_point()), HANDLE) {
            return Some(Part::Aspect);
        }
        let (t, d) = self.project(p);
        if t > 1.0 && near(Some(self.geom.end), ROTATE) {
            return Some(Part::Rotate);
        }
        let across = -cx.tol(BAR_HIT)..=cx.tol(STOP_GAP + STOP_HIT);
        if self.vector().hypot() > 1e-12 && (0.0..=1.0).contains(&t) && across.contains(&d) {
            return Some(Part::Bar(t as f32));
        }
        if radial && self.off_ellipse(p).is_some_and(|d| d <= cx.tol(BAR_HIT)) {
            return Some(Part::Rotate);
        }
        None
    }
}

/// What a press grabbed.
#[derive(Clone, Debug, PartialEq)]
enum Grab {
    /// The art (or empty canvas): a click applies the gradient from there, a drag draws a vector.
    Art,
    /// The start handle or the bar: a drag moves the gradient (a click on the bar adds a stop).
    Move {
        geom: GradientGeom,
        bar: Option<f32>,
    },
    End(GradientGeom),
    /// Rotates the vector, by the pointer's turn about the start from `from` (radians).
    Rotate {
        geom: GradientGeom,
        from: f64,
    },
    Focal(GradientGeom),
    Aspect(GradientGeom),
    Stop {
        index: usize,
        from: Annotator,
        copy: bool,
    },
    Mid {
        index: usize,
        from: Annotator,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Gesture {
    grab: Grab,
    /// Where the press happened.
    at: Point,
    /// Where a vector drawn on the art starts: the press, snapped.
    start: Point,
    /// Moved past the drag threshold (an interaction is open).
    began: bool,
    /// The vector drawn so far (Art drags).
    vector: Option<(Point, Point)>,
    /// Where a dragged stop ends up (selected on release): its index, or None while it is dragged
    /// off the bar.
    stop: Option<Option<usize>>,
}

/// A point join held in an undo interaction until the next input distinguishes a click from a
/// double-click that opens the point's colour popover.
#[derive(Clone, Copy, Debug)]
struct FreeClick {
    at: Point,
    /// The presses after the release that made the join: the first can be the second click of a
    /// double-click, the second means a later double-click and commits the join.
    presses: u8,
    /// Seconds passed since the joining release, counted by [`Tool::tick`]; once the double-click
    /// time has passed, the join commits on its own.
    waited: f64,
    /// The first host tick can include time from before the release (for example a long pointer
    /// rest followed by a click in one UI pass), so only later ticks count toward the timeout.
    skip_first_tick: bool,
}

#[derive(Default)]
pub struct GradientTool {
    gesture: Option<Gesture>,
    /// A press on a freeform gradient's annotator.
    free: Option<freeform::Gesture>,
    /// A point join held in an undo interaction until the next input, a dialog or panel edit, the
    /// pointer leaving the canvas, or the double-click time passing commits it.
    free_click: Option<FreeClick>,
    /// The line Lines mode is drawing on a freeform gradient.
    pub(super) lines: freeform::Lines,
    /// Smart Guides for the vector being drawn or the handle being dragged, and for the pointer
    /// hovering over the art.
    snap: DrawSnap,
}

/// Overlays of an annotator: the bar, the handles, the midpoint diamonds and a chip per stop; a
/// radial's extent ellipse (a diamond's square) with its aspect handle, center ring and focal dot.
fn annotator_overlays(cx: &ToolContext, a: &Annotator) -> Vec<Overlay> {
    let (s, e) = (a.geom.start, a.geom.end);
    let shade = Vec2::new(0.0, cx.tol(1.0));
    let mut o = vec![];
    if let Some(m) = a.geom.unit_frame().filter(|_| a.radial()) {
        // Dark dashes over a light line: readable on any art.
        let path = if a.gradient.kind == GradientKind::Diamond {
            // A diamond's extent is its square, a corner at the end of the vector.
            super::polygon(&[m * Point::new(1.0, 0.0), m * Point::new(0.0, 1.0), m * Point::new(-1.0, 0.0), m * Point::new(0.0, -1.0)], true)
        } else {
            craft_geom::kurbo::Ellipse::from_affine(m).to_path(cx.tol(0.25))
        };
        o.push(Overlay::Path { path: path.clone(), color: LIGHT, width: 1.0, dashed: false });
        o.push(Overlay::Path { path, color: BAR, width: 1.0, dashed: true });
        o.push(Overlay::Handle { p: a.aspect_point(), color: BAR });
        let ring = craft_geom::kurbo::Circle::new(s, cx.tol(CENTRE)).to_path(cx.tol(0.25));
        o.push(Overlay::Path { path: ring, color: BAR, width: 1.5, dashed: false });
    }
    o.extend([
        Overlay::Line { a: s, b: e, color: BAR, dashed: false },
        Overlay::Line { a: s + shade, b: e + shade, color: LIGHT, dashed: false },
        Overlay::Handle { p: if a.focal() { a.geom.focal_point() } else { s }, color: BAR },
        Overlay::Anchor { p: e, color: BAR, filled: true, size: 7.0 },
    ]);
    let len = a.vector().hypot();
    if len < 1e-12 {
        return o;
    }
    o.extend(run_ticks(cx, a));
    let r = cx.tol(4.0);
    let (along, across) = (a.vector() / len * r, a.normal() * r);
    for i in 0..a.gradient.stops.len().saturating_sub(1) {
        let Some(c) = a.mid_point(cx, i) else { continue };
        let path = super::polygon(&[c - along, c - across, c + along, c + across], true);
        o.push(Overlay::Path { path, color: BAR, width: 1.0, dashed: false });
    }
    for (i, st) in a.gradient.stops.iter().enumerate() {
        let Some(p) = a.stop_point(cx, i) else { continue };
        o.push(Overlay::Line { a: a.at(st.offset as f64), b: p, color: BAR, dashed: false });
        o.push(Overlay::Swatch { p, color: st.color.to_rgba8(st.opacity), selected: cx.gradient_stop == Some(i) });
    }
    o
}

/// Where each run of the stops of a gradient that repeats or reflects meets the next: a tick across
/// the bar at each such place along the vector, or, for a conic, a tick across its extent ellipse
/// at each such turn. None for a gradient that pads.
fn run_ticks(cx: &ToolContext, a: &Annotator) -> Vec<Overlay> {
    if !a.gradient.is_spread() {
        return vec![];
    }
    let n = a.gradient.repeat_count();
    let conic = a.gradient.kind == GradientKind::Conic;
    let frame = a.geom.conic_frame();
    let tick = a.normal() * cx.tol(TICK);
    (1..n)
        .flat_map(|k| {
            let t = f64::from(k) / f64::from(n);
            let (p, q) = if conic {
                let (sin, cos) = (t * std::f64::consts::TAU).sin_cos();
                (frame * Point::new(0.9 * cos, 0.9 * sin), frame * Point::new(1.1 * cos, 1.1 * sin))
            } else {
                (a.at(t) - tick, a.at(t) + tick)
            };
            [Overlay::Line { a: p, b: q, color: LIGHT, dashed: false }, Overlay::Line { a: p, b: q, color: BAR, dashed: true }]
        })
        .collect()
}

/// Where the end handle dragged to `p` lands when only the length changes: `p` projected onto the
/// line of `geom`'s vector, on the side of its end and no nearer the start than `min` (or the
/// vector's own length when that is shorter). None for a vector of no length.
fn along_bar(geom: &GradientGeom, p: Point, min: f64) -> Option<Point> {
    let v = geom.end - geom.start;
    let len = v.hypot();
    if len < 1e-12 {
        return None;
    }
    let u = v / len;
    Some(geom.start + u * (p - geom.start).dot(u).max(min.min(len)))
}

/// Finds the requested gradient for the Gradient tool's annotator and paint proxies.
/// Returns the paint owner and the resolved Appearance row. `None` means the topmost paint.
pub fn gradient_source<'a>(
    doc: &'a Document,
    sel: &Selection,
    stroke: bool,
    item: Option<usize>,
    freeform: bool,
) -> Option<(Cow<'a, Node>, Option<usize>)> {
    gradient_source_matching(doc, sel, stroke, item, |kind| (kind == GradientKind::Freeform) == freeform)
}

/// Finds the paint owner and appearance row for the Gradient tool's vector annotator.
pub fn vector_gradient_source<'a>(doc: &'a Document, sel: &Selection, stroke: bool, item: Option<usize>) -> Option<(Cow<'a, Node>, Option<usize>)> {
    gradient_source_matching(doc, sel, stroke, item, |kind| !matches!(kind, GradientKind::Freeform | GradientKind::Contour))
}

/// Finds the first editable vector or freeform gradient in selection order and returns its owner and appearance row.
pub fn annotatable_gradient_source<'a>(
    doc: &'a Document,
    sel: &Selection,
    stroke: bool,
    item: Option<usize>,
) -> Option<(Cow<'a, Node>, Option<usize>)> {
    gradient_source_matching(doc, sel, stroke, item, |kind| kind != GradientKind::Contour)
}

fn gradient_source_matching<'a>(
    doc: &'a Document,
    sel: &Selection,
    stroke: bool,
    item: Option<usize>,
    matches_kind: impl Fn(GradientKind) -> bool,
) -> Option<(Cow<'a, Node>, Option<usize>)> {
    first_paint(doc, sel, stroke, item, |n, row| matches!(n.proxy_paint_only(stroke, row), Some(Paint::Gradient(g)) if matches_kind(g.gradient.kind)))
}

/// The editable paint owner under a Gradient tool gesture.
fn editable_hit_owner(cx: &ToolContext, p: Point) -> Option<NodeId> {
    let h = hit_test(cx.doc, p, cx.hit_options())?;
    Some(editable_paint_owner(cx.doc, cx.selection, h.leaf)?.id)
}

fn editable_paint_owner<'a>(doc: &'a Document, sel: &Selection, id: NodeId) -> Option<&'a Node> {
    if doc.is_graph_design_art(id) {
        return None;
    }
    let n = doc.node(id)?;
    let owner = if sel.target == Some(id) || sel.is_type_paths() { n } else { doc.appearance_owner(n) };
    (owner.id == id || !doc.is_graph_design_art(owner.id)).then_some(owner)
}

/// The selected object's appearance owner. A targeted object keeps its own appearance.
/// While only type paths are selected, use their frame paint and document-space geometry,
/// including frames that have no paint yet.
pub(super) fn paint_node<'a>(cx: &ToolContext<'a>, id: NodeId) -> Option<Cow<'a, Node>> {
    let n = editable_paint_owner(cx.doc, cx.selection, id)?;
    if cx.selection.is_type_paths() {
        if let Some(frame) = n.type_path_shape() {
            return Some(Cow::Owned(frame));
        }
        let NodeKind::Text(t) = &n.kind else { return None };
        return Some(Cow::Owned(Node::path(id, t.type_path_outline()?, t.type_path_paint.as_deref().cloned().unwrap_or_default())));
    }
    Some(Cow::Borrowed(n))
}

/// The targeted object or layer while one of its own rows of the active kind is the active Appearance row.
fn active_target<'a>(cx: &ToolContext<'a>) -> Option<&'a NodeId> {
    let own_row = |id: &NodeId| {
        !cx.doc.is_graph_design_art(*id) && cx.doc.node(*id).is_some_and(|n| n.appearance.item_of_kind(cx.appearance_item, cx.fill_active).is_some())
    };
    cx.selection.target.as_ref().filter(|id| own_row(id))
}

/// The object whose paint a click at `p` changes when it hits selected art: the targeted object or layer whose own
/// row is active, which any art in the selected objects stands for, else the appearance owner of the art hit.
/// An ordinary member selection also selects the compound's paint for this purpose.
pub(super) fn selected_paint_at<'a>(cx: &ToolContext<'a>, p: Point) -> Option<Cow<'a, Node>> {
    selected_paint_at_in(cx, p, cx.hit_options())
}

/// [`selected_paint_at`] counting the art as painted: an Outline view, a layer in Outline mode and
/// the path-only selection preferences do not hide its fill. Freeform points sit on the painted
/// fill, so its annotator adds one wherever the fill is.
pub(super) fn selected_paint_at_painted<'a>(cx: &ToolContext<'a>, p: Point) -> Option<Cow<'a, Node>> {
    let options =
        vectorcraft_doc::hit::HitOptions { outline: false, path_only: false, type_path_only: false, ignore_layer_preview: true, ..cx.hit_options() };
    selected_paint_at_in(cx, p, options)
}

fn selected_paint_at_in<'a>(cx: &ToolContext<'a>, p: Point, options: vectorcraft_doc::hit::HitOptions) -> Option<Cow<'a, Node>> {
    let tol = options.tol;
    let hit = hit_test(cx.doc, p, options)?;
    let objects = &cx.selection.objects;
    let target = active_target(cx);
    let owner = editable_paint_owner(cx.doc, cx.selection, hit.leaf)?;
    let selected = objects.contains(&owner.id)
        || (vectorcraft_doc::owns_members_appearance(owner)
            && objects.iter().any(|id| editable_paint_owner(cx.doc, cx.selection, *id).is_some_and(|o| o.id == owner.id)))
        || target.is_some_and(|&id| {
            vectorcraft_doc::owns_members_appearance(owner) && vectorcraft_doc::hit::compound_part_hit(cx.doc, owner.id, p, tol) == Some(id)
        })
        || (target.is_some() && cx.doc.ancestry(hit.leaf)?.iter().any(|id| objects.contains(id)));
    if !selected {
        return None;
    }
    paint_node(cx, target.copied().unwrap_or(owner.id))
}

/// Match the engine's implicit row fallback for frame annotators and graph design art.
pub(super) fn paint_item(cx: &ToolContext) -> Option<usize> {
    paint_item_for(cx, &cx.selection.objects)
}

fn paint_item_for(cx: &ToolContext, objects: &[NodeId]) -> Option<usize> {
    cx.appearance_item.filter(|index| {
        let generated = cx.selection.subjects().first().is_some_and(|id| cx.doc.is_graph_design_art(*id));
        !generated
            && (!cx.selection.is_type_paths()
                || objects.iter().filter(|id| !cx.doc.is_graph_design_art(**id)).all(|id| {
                    cx.doc.node(*id).is_some_and(|n| {
                        matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_ref().and_then(|ap| ap.items.get(*index))
                            .is_some_and(|it| it.is_fill() == cx.fill_active))
                    })
                }))
    })
}

/// The first selected object's appearance owner, whose stack the active Appearance row is in.
fn first_selected_paint<'a>(cx: &ToolContext<'a>) -> Option<Cow<'a, Node>> {
    paint_node(cx, *cx.selection.subjects().first()?)
}

/// Where row `item` of `first`'s stack is in `n`'s: the row equal to it there, else the same index.
fn match_row(first: Option<&Node>, item: Option<usize>, n: &Node) -> Option<usize> {
    match (first, item) {
        (Some(first), Some(i)) if first.id != n.id && first.appearance.items != n.appearance.items => {
            Some(SharedStack::of(&[&first.appearance, &n.appearance]).item_in(i, 1).unwrap_or(i))
        }
        _ => item,
    }
}

/// Match the clicked object's row against the first selected stack. A type path uses its own index.
fn click_row(cx: &ToolContext, n: &Node) -> Option<usize> {
    if cx.selection.is_type_paths() {
        return paint_item_for(cx, &[n.id]);
    }
    let first = first_selected_paint(cx);
    let item = first.as_ref().and_then(|n| n.appearance.item_of_kind(cx.appearance_item, cx.fill_active));
    match_row(first.as_deref(), item, n)
}

/// The first matching paint in selection order, with its owner and active Appearance row. If the first
/// selected owner is covered by a selected ancestor or is a layer, use the first eligible owner in
/// paint order as the row reference. Type paths share an index resolved for the editable frames.
fn first_paint<'a>(
    doc: &'a Document,
    sel: &Selection,
    stroke: bool,
    item: Option<usize>,
    matches: impl Fn(&Node, Option<usize>) -> bool,
) -> Option<(Cow<'a, Node>, Option<usize>)> {
    let objects = &sel.objects;
    let matching = |n: &'a Node, row| {
        let row = n.appearance.item_of_kind(row, !stroke);
        matches(n, row).then_some((Cow::Borrowed(n), row))
    };
    if sel.is_type_paths() {
        return objects.iter().find_map(|&id| {
            let frame = editable_paint_owner(doc, sel, id)?.type_path_shape()?;
            matches(&frame, item).then_some((Cow::Owned(frame), item))
        });
    }
    let first = item.and_then(|_| editable_paint_owner(doc, sel, *sel.subjects().first()?));
    let Some((first, row)) = first.and_then(|n| n.appearance.item_of_kind(item, !stroke).map(|row| (n, row))) else {
        let mut seen = HashSet::new();
        return objects.iter().find_map(|&id| {
            let n = editable_paint_owner(doc, sel, id)?;
            // A gradient edit of a blend, like one of a group, goes to the objects in it.
            let stands_for_contents =
                matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. }) && !n.is_compound_shape();
            if stands_for_contents || crate::builder::is_live_paint(n) || !seen.insert(n.id) {
                return None;
            }
            matching(n, None)
        });
    };
    let item = Some(row);
    if sel.target.is_some() {
        return matching(first, item);
    }

    let mut selected = None;
    let mut eligible = |id| {
        objects.len() == 1
            || doc.ancestry(id).is_some_and(|up| {
                // A proper ancestor of the outermost paint owner is its own owner.
                let selected = selected.get_or_insert_with(|| objects.iter().copied().collect::<HashSet<_>>());
                up.iter().all(|a| *a == id || !selected.contains(a))
            })
    };
    let mut candidates = objects.iter().skip(1).filter_map(|&id| editable_paint_owner(doc, sel, id)).filter(|n| n.id != first.id && !n.is_layer());
    let reference = if !first.is_layer() && eligible(first.id) {
        if let Some(found) = matching(first, item) {
            return Some(found);
        }
        // The first owner can supply the row reference even when its paint does not match.
        first
    } else {
        candidates
            .clone()
            .filter(|n| eligible(n.id))
            .filter_map(|n| Some((doc.index_path(n.id)?, n)))
            .min_by(|(a, _), (b, _)| a.cmp(b))
            .map(|(_, n)| n)?
    };
    let mut seen = HashSet::new();
    candidates.find_map(|n| {
        if !seen.insert(n.id) || !eligible(n.id) {
            return None;
        }
        matching(n, match_row(Some(reference), item, n))
    })
}

/// The vector a click applies to `n`: the current gradient of its `row`, else the default fit on its box.
fn click_vector(cx: &ToolContext, n: &Node, row: Option<usize>) -> Option<Vec2> {
    let stroke = !cx.fill_active;
    if let Some((_, g)) = n.proxy_gradient(stroke, row) {
        return Some(g.end - g.start);
    }
    let (to_doc, b) = match n.proxy_paint(stroke, row) {
        Some((_, a, b)) => (a, b),
        None => (Affine::IDENTITY, n.geometric_bounds()?),
    };
    let mut g = GradientGeom::fit(GradientKind::Linear, b, 0.0);
    g.transform(to_doc, GradientKind::Linear);
    Some(g.end - g.start)
}

impl GradientTool {
    fn geom_params(cx: &ToolContext, start: Point, end: Point) -> Value {
        json!({ "start": [start.x, start.y], "end": [end.x, end.y], "stroke": !cx.fill_active })
    }
    /// The stops the tool sends carry the gradient's own colors or samples of it, so they keep
    /// their models (`keepModel`), in a CMYK document too. The bar shows a vector gradient, so the
    /// edit leaves selected freeform art and its points unchanged (`skipFreeform`).
    fn stops_params(cx: &ToolContext, stops: &[GradientStop]) -> Value {
        json!({ "stops": crate::params::stops_json(stops), "stroke": !cx.fill_active, "keepModel": true, "skipFreeform": true })
    }
    /// The params that set `field` (`offset` or `midpoint`) of stop `index` to `value`. Each selected gradient changes its
    /// own stop with that index and keeps its other stops; freeform art stays, as with [`Self::stops_params`].
    fn stop_params(cx: &ToolContext, index: usize, field: &str, value: f32) -> Value {
        json!({ "stop": { "index": index, field: value, "skipFreeform": true }, "stroke": !cx.fill_active, "keepModel": true })
    }
    fn select_stop(i: usize) -> Action {
        Action::Exec("gradient.selectStop".into(), json!({ "index": i }))
    }

    fn press(&mut self, cx: &ToolContext, p: Point, mods: Mods) -> Vec<Action> {
        let annotator = Annotator::of(cx);
        let mut out = vec![];
        let grab = match annotator.as_ref().and_then(|a| a.hit(cx, p).map(|part| (a, part))) {
            Some((a, Part::Stop(index))) => {
                out.push(Self::select_stop(index));
                Grab::Stop { index, from: a.clone(), copy: mods.alt }
            }
            Some((a, Part::Mid(index))) => Grab::Mid { index, from: a.clone() },
            Some((a, Part::Start)) => Grab::Move { geom: a.geom, bar: None },
            Some((a, Part::Bar(t))) => Grab::Move { geom: a.geom, bar: Some(t) },
            Some((a, Part::End)) => Grab::End(a.geom),
            Some((a, Part::Rotate)) => Grab::Rotate { geom: a.geom, from: (p - a.geom.start).atan2() - a.vector().atan2() },
            Some((a, Part::Focal)) => Grab::Focal(a.geom),
            // Only a conic's negative aspect means a mirror (a file's other kinds draw as its size).
            Some((a, Part::Aspect)) if a.gradient.kind == GradientKind::Conic => Grab::Aspect(a.geom),
            Some((a, Part::Aspect)) => Grab::Aspect(GradientGeom { aspect: a.geom.aspect.abs(), ..a.geom }),
            None => {
                if cx.selection.is_empty() {
                    let Some(id) = editable_hit_owner(cx, p) else {
                        self.snap.clear();
                        return out;
                    };
                    out.push(Action::Exec("select.set".into(), json!({ "ids": [id.0] })));
                } else if cx.selection.objects.iter().all(|id| cx.doc.is_graph_design_art(*id)) {
                    return out;
                }
                Grab::Art
            }
        };
        // The targets are gathered for a drag that snaps. A vector drawn on the art starts on the
        // snapped point; the drag threshold still counts from the press.
        let snaps = matches!(grab, Grab::Art | Grab::Move { .. } | Grab::End(_));
        let snapped = if snaps { self.snap.press(cx, p, &[], None) } else { p };
        let start = if grab == Grab::Art { snapped } else { p };
        if grab != Grab::Art {
            self.snap.clear();
        }
        self.gesture = Some(Gesture { grab, at: p, start, began: false, vector: None, stop: None });
        out
    }

    /// Snap the pointer hovering where a press would draw a vector (anywhere with art selected,
    /// over art with nothing selected), to show where the vector starts; no guides over the
    /// annotator, elsewhere with nothing selected, or during a press.
    fn hover(&mut self, cx: &ToolContext, p: Point) {
        let on_annotator = || Annotator::of(cx).is_some_and(|a| a.hit(cx, p).is_some());
        let off_art = || cx.selection.is_empty() && editable_hit_owner(cx, p).is_none();
        if self.gesture.is_some() || self.free.is_some() || FreeformAnnotator::of(cx).is_some() || on_annotator() || off_art() {
            self.snap.clear();
        } else {
            self.snap.hover(cx, p, &[], None);
        }
    }

    fn drag(&mut self, cx: &ToolContext, p: Point, mods: Mods) -> Vec<Action> {
        let Some(g) = &mut self.gesture else { return vec![] };
        let mut out = vec![];
        if !g.began {
            if p.distance(g.at) < cx.tol(DRAG_START) {
                return out;
            }
            g.began = true;
            out.push(Action::Begin("Gradient".into()));
        }
        let constrain = |v: Vec2| constrain_angle_from(v, 45.0, cx.constrain_angle);
        // Where a handle dragged to `to` lands: it snaps as a drawn segment's end leaving `from`
        // does, Shift keeping it at 45° steps from `from` (keeping the guides to show).
        let snap = &mut self.snap;
        snap.clear();
        let mut place = |from: Point, to: Point| snap.drag(cx, to, Some(&Leave::segment(cx, from, mods.shift)));
        let (cmd, params) = match &g.grab {
            Grab::Art => {
                let end = place(g.start, p);
                g.vector = Some((g.start, end));
                // One vector goes to every selected object, in their stored coordinates.
                let stored = shared_to_stored(cx, cx.selection.objects.iter().copied());
                ("paint.setGradientGeom", Self::geom_params(cx, stored * g.start, stored * end))
            }
            Grab::Move { geom, .. } => {
                // The start handle snaps; Shift constrains the move.
                let start = place(geom.start, geom.start + (p - g.at));
                ("paint.setGradientGeom", Self::geom_params(cx, start, start + (geom.end - geom.start)))
            }
            // Alt (or a vector of no length, which has no direction to keep) moves the end freely.
            Grab::End(geom) if mods.alt || geom.length() < 1e-12 => {
                ("paint.setGradientGeom", Self::geom_params(cx, geom.start, place(geom.start, p)))
            }
            Grab::End(geom) => {
                // Only the length changes: the end slides along the bar's line. It snaps only to a
                // target on that line; elsewhere it follows the pointer, with no guides.
                let min = cx.tol(MIN_LENGTH);
                let q = snap.drag(cx, p, Some(&Leave::segment(cx, geom.start, false)));
                let end = match along_bar(geom, q, min) {
                    Some(e) if e.distance(q) <= cx.tol(0.5) => e,
                    _ => {
                        snap.clear();
                        along_bar(geom, p, min).unwrap_or(geom.end)
                    }
                };
                ("paint.setGradientGeom", Self::geom_params(cx, geom.start, end))
            }
            Grab::Rotate { geom, from } => {
                let dir = (Affine::rotate(-from) * (p - geom.start).to_point()).to_vec2();
                let dir = if mods.shift { constrain(dir) } else { dir };
                let len = dir.hypot();
                let end = if len < 1e-12 { geom.end } else { geom.start + dir * (geom.length() / len) };
                ("paint.setGradientGeom", Self::geom_params(cx, geom.start, end))
            }
            Grab::Focal(geom) => {
                // Dropped back on the centre it centres.
                let f = geom.focal_point() + (p - g.at);
                let mut params = Self::geom_params(cx, geom.start, geom.end);
                params["focal"] = if f.distance(geom.start) <= cx.tol(FOCAL_HIT) { Value::Null } else { json!([f.x, f.y]) };
                ("paint.setGradientGeom", params)
            }
            Grab::Aspect(geom) => {
                // The pointer's distance across the bar, as a fraction of the radius; a mirrored
                // conic (negative aspect) stays mirrored.
                let across = Annotator::with(*geom, &[]).project(p).1.abs();
                let mut params = Self::geom_params(cx, geom.start, geom.end);
                let sign = if geom.is_mirrored() { -1.0 } else { 1.0 };
                params["aspect"] = json!(sign * across / geom.length().max(1e-12) * 100.0);
                ("paint.setGradientGeom", params)
            }
            Grab::Stop { index, from, copy } => {
                let (t, d) = from.project(p);
                let t = t.clamp(0.0, 1.0) as f32;
                let stops = &from.gradient.stops;
                let removed = (!copy && d.abs() > cx.tol(OFF_BAR)).then(|| remove_stop(stops, *index)).flatten();
                let (params, at) = match removed {
                    Some(v) => (Self::stops_params(cx, &v), None),
                    None if *copy => {
                        let (v, i) = duplicate_stop(stops, *index, t);
                        (Self::stops_params(cx, &v), Some(i))
                    }
                    None => (Self::stop_params(cx, *index, "offset", t), Some(move_stop(stops, *index, t).1)),
                };
                g.stop = Some(at);
                ("paint.editGradient", params)
            }
            Grab::Mid { index, from } => {
                let stops = &from.gradient.stops;
                let m = midpoint_from_pos(stops, *index, from.project(p).0.clamp(0.0, 1.0) as f32).unwrap_or(0.5);
                ("paint.editGradient", Self::stop_params(cx, *index, "midpoint", m))
            }
        };
        out.push(Action::Preview(cmd.into(), params));
        out
    }

    /// Commit a drag or apply a click to the hit object, keeping type path clicks on that path alone.
    fn release(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        self.snap.clear();
        let Some(g) = self.gesture.take() else { return vec![] };
        if g.began {
            let mut out = vec![Action::Commit];
            match (g.grab, g.stop) {
                (Grab::Stop { .. }, Some(Some(i))) => out.push(Self::select_stop(i)),
                // Dragged off the bar: the stop that slid into its place is selected.
                (Grab::Stop { index, from, .. }, Some(None)) => out.push(Self::select_stop(index.min(from.gradient.stops.len() - 2))),
                _ => {}
            }
            return out;
        }
        match g.grab {
            // A click on the bar adds a stop there.
            Grab::Move { bar: Some(t), .. } => {
                let Some(a) = Annotator::of(cx) else { return vec![] };
                let sample_shown = || {
                    let shown = vectorcraft_doc::inks::shown_gradient(cx.doc, &a.gradient)?;
                    Some(insert_stop(&a.gradient, t, Some(&shown), cx.doc.color_mode == ColorMode::Cmyk))
                };
                let mixed = match super::eyedropper::doc_inks(cx.doc) {
                    Some(cms) => cms::with_active(cms, sample_shown),
                    None => sample_shown(),
                };
                let (stops, i) = mixed.unwrap_or_else(|| insert_stop(&a.gradient, t, None, false));
                vec![Action::Exec("paint.editGradient".into(), Self::stops_params(cx, &stops)), Self::select_stop(i)]
            }
            // A click inside selected art applies the gradient from that point, snapped.
            Grab::Art => {
                let Some(n) = selected_paint_at(cx, p) else { return vec![] };
                let row = click_row(cx, &n);
                let Some(v) = click_vector(cx, &n, row) else { return vec![] };
                // The gradient is stored with the object, which a blend may draw moved and turned.
                let start = to_stored(cx, n.id) * g.start;
                let mut params = Self::geom_params(cx, start, start + v);
                // Without `ids`, the engine refuses the gradient while an object of a dynamic symbol
                // instance's art is selected.
                if cx.selection.symbol_part.is_some() {
                    return vec![Action::Exec("paint.setGradientGeom".into(), params)];
                }
                if cx.selection.is_type_paths() {
                    params["typePath"] = json!(n.id.0);
                    params["item"] = json!(row);
                    return vec![Action::Exec("paint.setGradientGeom".into(), params)];
                }
                params["ids"] = json!([n.id.0]);
                // With `ids` the engine edits the topmost fill or stroke unless an item is named.
                if let Some(i) = n.appearance.item_of_kind(row, cx.fill_active) {
                    params["item"] = json!(i);
                }
                vec![Action::Exec("paint.setGradientGeom".into(), params)]
            }
            _ => vec![],
        }
    }
}

impl GradientTool {
    /// Is a held press on a point or the art waiting to join the open line?
    fn holds_line_press(&self) -> bool {
        self.lines.open && self.free.as_ref().is_some_and(freeform::Gesture::may_join)
    }
}

impl Tool for GradientTool {
    fn id(&self) -> &'static str {
        "gradient"
    }

    fn busy(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.began) || self.free.as_ref().is_some_and(freeform::Gesture::began)
    }

    fn hover_object(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Option<crate::HoverTarget> {
        if !cx.selection.is_empty() && cx.selection.objects.iter().all(|id| cx.doc.is_graph_design_art(*id)) {
            return None;
        }
        self.snap.hover_object(cx, p)
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        if self.gesture.is_none() && self.free.is_none() {
            self.snap.clear();
            self.lines.hover_ended();
        }
    }

    /// The vector a drag on the art has drawn so far.
    fn readout(&self, _cx: &ToolContext) -> Option<crate::Readout> {
        let (start, end) = self.gesture.as_ref().filter(|g| g.began)?.vector?;
        Some(crate::Readout::drag(end - start))
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let mut out = vec![];
        if let Some(mut click) = self.free_click {
            let near = ev.pos.distance(click.at) <= cx.tol(freeform::POINT_HIT);
            if ev.kind == PointerKind::DoubleClick && near {
                self.free_click = None;
                if let Some(a) = FreeformAnnotator::of(cx) {
                    let mut actions = vec![Action::Cancel];
                    actions.extend(freeform::double_click(cx, &a, ev.pos, &mut self.lines));
                    return actions;
                }
                self.lines.close();
                return vec![Action::Cancel];
            }
            if ev.kind == PointerKind::Down && near {
                if click.presses == 0 {
                    // The first press after the joining release can be the second click of the
                    // double-click that cancels the join.
                    click.presses = 1;
                    self.free_click = Some(click);
                } else {
                    // A second press is a later double-click: commit the join.
                    self.free_click = None;
                    out.push(Action::Commit);
                }
            } else if !near || matches!(ev.kind, PointerKind::Drag | PointerKind::TripleClick) {
                self.free_click = None;
                out.push(Action::Commit);
            }
        }
        // A freeform gradient: its points instead of the bar.
        match (ev.kind, &mut self.free) {
            (PointerKind::Down, _) => {
                if let Some(a) = FreeformAnnotator::of(cx) {
                    self.lines.sync(a.owner(cx), a.freeform.points.len(), &a.freeform.lines);
                    let (actions, g) = freeform::press(cx, &a, &self.lines, ev.pos);
                    self.free = Some(g);
                    out.extend(actions);
                    return out;
                }
            }
            (PointerKind::Drag, Some(g)) => {
                out.extend(freeform::drag(cx, g, ev.pos));
                return out;
            }
            (PointerKind::Up, Some(_)) => {
                if let Some(a) = FreeformAnnotator::of(cx) {
                    self.lines.sync(a.owner(cx), a.freeform.points.len(), &a.freeform.lines);
                }
                if let Some(g) = self.free.take() {
                    let actions = freeform::release(cx, g, &mut self.lines);
                    let held = self.free_click.take();
                    // A release that runs another edit commits the held join first, so the two
                    // edits undo one at a time.
                    if held.is_some() && actions.iter().any(|a| matches!(a, Action::Exec(..))) {
                        out.push(Action::Commit);
                    } else {
                        self.free_click = held;
                    }
                    if self.free_click.is_none() && actions.iter().any(|a| matches!(a, Action::Exec(cmd, _) if cmd == "paint.freeform.connectPoints"))
                    {
                        self.free_click = Some(FreeClick { at: ev.pos, presses: 0, waited: 0.0, skip_first_tick: true });
                        out.push(Action::Begin("Gradient".into()));
                    }
                    out.extend(actions);
                    return out;
                }
            }
            (PointerKind::Move, None) => {
                if let Some(a) = FreeformAnnotator::of(cx) {
                    self.lines.sync(a.owner(cx), a.freeform.points.len(), &a.freeform.lines);
                }
                freeform::hover(cx, &mut self.lines, ev.pos);
            }
            (PointerKind::DoubleClick, _) => {
                if let Some(a) = FreeformAnnotator::of(cx) {
                    out.extend(freeform::double_click(cx, &a, ev.pos, &mut self.lines));
                    return out;
                }
            }
            _ => {}
        }
        if matches!(ev.kind, PointerKind::Move) {
            self.hover(cx, ev.pos);
        }
        out.extend(match ev.kind {
            PointerKind::Down => self.press(cx, ev.pos, ev.mods),
            PointerKind::Drag => self.drag(cx, ev.pos, ev.mods),
            PointerKind::Up => self.release(cx, ev.pos),
            PointerKind::DoubleClick => {
                let Some(a) = Annotator::of(cx) else { return vec![] };
                let Some(Part::Stop(i)) = a.hit(cx, ev.pos) else { return vec![] };
                let at = a.stop_point(cx, i).unwrap_or(ev.pos);
                vec![Self::select_stop(i), Action::Dialog("gradientStop".into(), json!({ "index": i, "x": at.x, "y": at.y }))]
            }
            PointerKind::Move | PointerKind::TripleClick => vec![],
        });
        out
    }

    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        if key == ToolKey::Escape && self.holds_line_press() {
            return true;
        }
        if let Some(a) = FreeformAnnotator::of(cx) {
            return freeform::claims_key(cx, &a, &self.lines, key);
        }
        matches!(key, ToolKey::Delete | ToolKey::Backspace | ToolKey::Left | ToolKey::Right)
            && cx.gradient_stop.is_some_and(|i| Annotator::of(cx).is_some_and(|a| i < a.gradient.stops.len()))
    }

    /// Counts the time since a joining release while no press is held: once the double-click time
    /// has passed, a later press cannot be the second click of a double-click, so the join commits.
    fn tick(&mut self, _cx: &ToolContext, dt: f64) -> Vec<Action> {
        if !dt.is_finite() || dt <= 0.0 {
            return vec![];
        }
        let Some(click) = self.free_click.as_mut().filter(|_| self.free.is_none() && self.gesture.is_none()) else {
            return vec![];
        };
        if click.skip_first_tick {
            click.skip_first_tick = false;
            return vec![];
        }
        click.waited += dt;
        if click.waited < MULTI_CLICK_TIME {
            return vec![];
        }
        self.free_click = None;
        vec![Action::Commit]
    }

    fn wants_ticks(&self) -> bool {
        self.free_click.is_some() && self.free.is_none() && self.gesture.is_none()
    }

    fn wants_ticks_without_press(&self) -> bool {
        self.wants_ticks()
    }

    /// A dropped drag is canceled as by Escape. A dropped click does nothing, and the line Lines
    /// mode is drawing stays open.
    fn drop_press(&mut self, cx: &ToolContext) -> Vec<Action> {
        if self.busy() {
            return self.key(cx, ToolKey::Escape, Mods::default());
        }
        (self.gesture, self.free) = (None, None);
        self.snap.clear();
        if self.free_click.take().is_some() { vec![Action::Commit] } else { vec![] }
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.snap.clear();
        if self.free_click.take().is_some() { vec![Action::Commit] } else { vec![] }
    }

    fn history_moved(&mut self) {
        // External edits and Undo may move the gradient's lines. The active line is checked
        // against the gradient on the next event; clearing here would drop the line even when
        // the external edit left it as the tool left it.
        self.lines.mark_history_moved();
    }

    /// An open line or a held press names freeform points and lines by index, which a command
    /// from outside the tool can renumber ([`Self::after_command`]).
    fn holds_numbered_points(&self) -> bool {
        self.free.is_some() || self.lines.active() || self.free_click.is_some()
    }

    /// A command from outside the tool commits the held joined click first, as its own undo step,
    /// so the join is kept and Undo takes back the command and the join one at a time.
    fn take_held_interaction_commit(&mut self) -> bool {
        self.free_click.take().is_some()
    }

    /// A command from outside the tool may have changed the gradient a held press captured its
    /// point and line indices on: drop the press so its release connects nothing stale. The
    /// active line is checked against the gradient as well.
    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        let mut out = vec![];
        // A proxy focus or Appearance row command changes cx.fill_active/appearance_item without
        // changing the paint a held press captured. Check the original paint so that these changes
        // do not discard that press.
        let captured = self.free.as_ref().map(freeform::Gesture::owner).or_else(|| self.lines.owner());
        let stroke = captured.map_or(!cx.fill_active, |owner| owner.stroke());
        let item = captured.map_or_else(|| paint_item(cx), |owner| owner.item());
        if let Some(a) = FreeformAnnotator::of_paint_item(cx, stroke, item) {
            let owner = a.owner_on(cx, stroke);
            let mismatched = self.free.as_ref().is_some_and(|g| if g.began() { !g.still_drags(&a, owner) } else { !g.still_matches(cx, &a, owner) });
            if mismatched {
                // A drag that cannot continue ends its interaction as it is dropped.
                if self.free.take().is_some_and(|g| g.began()) {
                    out.push(Action::Cancel);
                }
            }
            self.lines.sync(owner, a.freeform.points.len(), &a.freeform.lines);
            // A command can select a point that is not on the active line: the next addition then
            // continues the selected point's own line, as after a drag release.
            self.lines.keep_selected(cx.freeform_point_on(a.id, a.item, stroke));
        } else if self.free.take().is_some_and(|g| g.began()) {
            out.push(Action::Cancel);
        }
        if self.free_click.take().is_some() {
            out.push(Action::Commit);
        }
        out
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.holds_line_press() {
            self.lines.close();
            return vec![];
        }
        if key == ToolKey::Escape && self.busy() {
            self.gesture = None;
            self.snap.clear();
            return self.free.take().map_or_else(|| vec![Action::Cancel], |g| freeform::cancel(cx, &g));
        }
        if self.busy() || !self.claims_key(cx, key) {
            return vec![];
        }
        // A key acts on the document after a joined click: commit the held join first as its own
        // undo step, as outside commands do, instead of folding the key's edit into the join.
        let commit_click = self.free_click.take().is_some();
        if let Some(a) = FreeformAnnotator::of(cx) {
            self.lines.sync(a.owner(cx), a.freeform.points.len(), &a.freeform.lines);
            // A held click on a point prepared a join with the point indices it saw. A key that
            // deletes a point before the release would leave the captured indices pointing at the
            // points after it: cancel the press, so the release dispatches nothing.
            if matches!(key, ToolKey::Delete | ToolKey::Backspace) {
                self.free = None;
            }
            let mut out: Vec<Action> = commit_click.then(|| Action::Commit).into_iter().collect();
            out.extend(freeform::key(cx, &a, &mut self.lines, key));
            return out;
        }
        let (Some(a), Some(i)) = (Annotator::of(cx), cx.gradient_stop) else { return commit_click.then_some(Action::Commit).into_iter().collect() };
        let stops = &a.gradient.stops;
        let (params, sel) = match key {
            // Never below two stops: Delete then does nothing.
            ToolKey::Delete | ToolKey::Backspace => match remove_stop(stops, i) {
                Some(v) => (Self::stops_params(cx, &v), i.min(v.len() - 1)),
                None => return commit_click.then_some(Action::Commit).into_iter().collect(),
            },
            _ => {
                let step = if mods.shift { NUDGE_BIG } else { NUDGE };
                let offset = (stops[i].offset + if key == ToolKey::Left { -step } else { step }).clamp(0.0, 1.0);
                (Self::stop_params(cx, i, "offset", offset), move_stop(stops, i, offset).1)
            }
        };
        let mut out: Vec<Action> = commit_click.then(|| Action::Commit).into_iter().collect();
        out.extend([Action::Exec("paint.editGradient".into(), params), Self::select_stop(sel)]);
        out
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if let Some(a) = FreeformAnnotator::of(cx) {
            return a.overlays(cx, &self.lines);
        }
        let mut o = match (Annotator::of(cx), self.gesture.as_ref().and_then(|g| g.vector)) {
            (Some(a), _) => annotator_overlays(cx, &a),
            // A vector drawn on a paint that isn't a gradient yet.
            (None, Some((s, e))) => {
                annotator_overlays(cx, &Annotator::with(GradientGeom { start: s, end: e, aspect: 1.0, focal: None }, &Gradient::default().stops))
            }
            _ => vec![],
        };
        o.extend(self.snap.guides().iter().cloned());
        o
    }

    fn cursor(&self, cx: &ToolContext, p: Point, _m: Mods) -> Cursor {
        if let Some(a) = FreeformAnnotator::of(cx) {
            return freeform::cursor(cx, &a, self.free.as_ref(), p);
        }
        if let Some(g) = &self.gesture {
            return match (&g.grab, g.stop) {
                (Grab::Stop { .. }, Some(None)) => Cursor::RemoveStop,
                (Grab::Rotate { .. }, _) => Cursor::Rotate,
                (Grab::Art, _) => Cursor::Crosshair,
                _ => Cursor::Move,
            };
        }
        match Annotator::of(cx).and_then(|a| a.hit(cx, p)) {
            Some(Part::Bar(_)) => Cursor::AddStop,
            Some(Part::Rotate) => Cursor::Rotate,
            Some(_) => Cursor::Move,
            None => Cursor::Crosshair,
        }
    }

    fn options(&self) -> Value {
        Value::Null
    }
}

#[cfg(test)]
mod tests;
