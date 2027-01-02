//! The Gradient tool on a freeform gradient.
//!
//! The annotator shows each point as a colour chip, the lines through them and, around the
//! selected point, its spread: a dashed ring with a handle. Click a point to select it
//! (`paint.freeform.selectPoint`; the Gradient and Color panels edit the selected point), drag it
//! to move it, drag it out of the object to remove it, and double-click it for its popover. Drag
//! the ring or its handle to change the spread. Click a line to add a point on it.
//!
//! Points mode (the Gradient panel's Draw toggle): a click inside the selected art adds a point
//! there, coloured as the gradient is there. Lines mode: successive clicks draw a smooth line
//! through the points they add; a click on an existing point starts the line from it or, with the
//! line open, joins it to that point and continues from there, until Escape, a click off the art or
//! moving the pointer out of the object ends it. Delete or Backspace removes the selected point.

use craft_geom::{Point, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::freeform::LineHit;
use vectorcraft_color::{Color, Freeform, FreeformMode, FreeformPoint};
use vectorcraft_doc::hit::{HitOptions, hit_test_visible_skipping};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::{Action, Cursor, Overlay, ToolContext, ToolKey};

const LINE: [u8; 3] = [0x20, 0x20, 0x20];
/// Hit radius of a point's chip and of a line, screen pixels.
pub(super) const POINT_HIT: f64 = 7.0;
const LINE_HIT: f64 = 4.0;
/// Hit distance of the spread ring and its handle, screen pixels.
const RING_HIT: f64 = 4.0;
/// The spread handle sits at least this far from its point (so a spread of 0 can be dragged
/// out), screen pixels.
const RING_MIN: f64 = 16.0;
/// A press becomes a drag after this much movement, screen pixels.
const DRAG_START: f64 = 3.0;

/// The freeform annotator uses the first editable gradient in selection order if it is freeform.
/// It stores points in document coordinates and a scale for converting spreads to document units.
pub(super) struct Annotator {
    /// The object it paints.
    pub id: NodeId,
    pub item: Option<usize>,
    pub freeform: Freeform,
    pub scale: f64,
}

impl Annotator {
    pub fn of(cx: &ToolContext) -> Option<Self> {
        Self::of_paint(cx, !cx.fill_active)
    }

    /// Resolve the selected paint regardless of which Fill/Stroke proxy has focus.
    pub(super) fn of_paint(cx: &ToolContext, stroke: bool) -> Option<Self> {
        Self::of_paint_item(cx, stroke, super::gradient::paint_item(cx))
    }

    /// Resolve a paint row regardless of which Appearance row is active now: a press keeps the row it
    /// captured across an appearance row change.
    pub(super) fn of_paint_item(cx: &ToolContext, stroke: bool, item: Option<usize>) -> Option<Self> {
        let (n, item) = super::gradient::annotatable_gradient_source(cx.doc, cx.selection, stroke, item)?;
        let (freeform, scale) = n.proxy_freeform(stroke, item)?;
        Some(Self { id: n.id, item, freeform, scale })
    }

    /// Which document, object, paint row and Fill/Stroke this annotator shows, so an active
    /// line recorded on one paint is not taken for a line of another.
    pub(super) fn owner(&self, cx: &ToolContext) -> LineOwner {
        LineOwner { doc: cx.revision.0, id: self.id, item: self.item, stroke: !cx.fill_active }
    }

    pub(super) fn owner_on(&self, cx: &ToolContext, stroke: bool) -> LineOwner {
        LineOwner { doc: cx.revision.0, id: self.id, item: self.item, stroke }
    }

    /// The point under `p` (the topmost chip where chips overlap).
    fn point_at(&self, cx: &ToolContext, p: Point) -> Option<usize> {
        (0..self.freeform.points.len()).rev().find(|i| self.freeform.points[*i].at.distance(p) <= cx.tol(POINT_HIT))
    }

    /// The spot on a line under `p`.
    fn line_at(&self, cx: &ToolContext, p: Point) -> Option<LineHit> {
        self.freeform.nearest_on_lines(p).filter(|h| h.distance <= cx.tol(LINE_HIT))
    }

    /// The selected point, if it exists.
    fn selected(&self, cx: &ToolContext) -> Option<usize> {
        cx.freeform_point.filter(|i| *i < self.freeform.points.len())
    }

    /// Point `i`'s spread radius (document units) and where its spread handle sits: on the ring,
    /// to the right of the point (at least [`RING_MIN`] pixels out).
    fn ring(&self, cx: &ToolContext, i: usize) -> (f64, Point) {
        let pt = &self.freeform.points[i];
        let r = pt.spread as f64 * self.scale;
        (r, pt.at + Vec2::new(r.max(cx.tol(RING_MIN)), 0.0))
    }

    /// The selected point when `p` is on its spread ring or handle.
    fn ring_at(&self, cx: &ToolContext, p: Point) -> Option<usize> {
        let i = self.selected(cx)?;
        let (r, handle) = self.ring(cx, i);
        let on_ring = r > 0.0 && (self.freeform.points[i].at.distance(p) - r).abs() <= cx.tol(RING_HIT);
        (on_ring || handle.distance(p) <= cx.tol(RING_HIT)).then_some(i)
    }

    /// Is a line being drawn from the selected point (Lines mode)?
    fn line_open(&self, cx: &ToolContext, lines: &Lines) -> Option<usize> {
        self.selected(cx).filter(|_| lines.open && self.freeform.mode == FreeformMode::Lines)
    }

    /// The first line that ends or starts at point `i` (in the order [`Freeform::connect`]
    /// extends them).
    fn line_at_point(&self, i: usize) -> Option<usize> {
        self.freeform.lines.iter().position(|l| l.last() == Some(&i)).or_else(|| self.freeform.lines.iter().position(|l| l.first() == Some(&i)))
    }

    /// The line that directly joins points `a` and `b`: when there is a valid active `line`, only
    /// that line; otherwise the first line that directly joins them.
    fn direct_line(&self, a: usize, b: usize, line: Option<usize>) -> Option<usize> {
        let direct = |l: &Vec<usize>| l.windows(2).any(|w| (w[0] == a && w[1] == b) || (w[0] == b && w[1] == a));
        if let Some(l) = line.filter(|l| *l < self.freeform.lines.len()) {
            return direct(&self.freeform.lines[l]).then_some(l);
        }
        self.freeform.line_between(a, b)
    }

    /// The line index, active line and full topology after connecting `to` at `from` on `line`
    /// (the engine's `connect_on`), or `None` when the connection is not valid.
    fn line_joining(&self, from: usize, to: usize, line: Option<usize>) -> Option<(usize, LineTopology)> {
        let mut f = self.freeform.clone();
        let next = f.connect_on(from, to, line)?;
        Some((next, LineTopology { point_count: f.points.len(), lines: f.lines }))
    }

    /// The line index and points after adding a point joined at `from` on `line`.
    fn line_adding(&self, from: usize, line: Option<usize>) -> Option<(usize, Vec<usize>)> {
        let mut f = self.freeform.clone();
        let to = f.add_point(FreeformPoint::new(Point::new(0.0, 0.0), Color::BLACK));
        let next = f.connect_on(from, to, line)?;
        Some((next, f.lines[next].clone()))
    }

    /// The line a connection or joined point at `from` extends or creates: the active `line`
    /// when it is one of the gradient's lines (a new line when `from` is not its end), else the
    /// first line ending or starting at `from`, else a new line. Returns the line index to pass
    /// when `line` is valid, and the resulting line's index.
    fn connect_target(&self, from: usize, line: Option<usize>) -> (Option<usize>, usize) {
        let next = self.freeform.lines.len();
        let Some(l) = line.filter(|l| *l < next) else {
            return (None, self.line_at_point(from).unwrap_or(next));
        };
        let ends = self.freeform.lines[l].first() == Some(&from) || self.freeform.lines[l].last() == Some(&from);
        (Some(l), if ends { l } else { next })
    }

    pub fn overlays(&self, cx: &ToolContext, lines: &Lines) -> Vec<Overlay> {
        let f = &self.freeform;
        let mut o: Vec<Overlay> =
            (0..f.lines.len()).map(|l| Overlay::Path { path: f.line_path(l), color: LINE, width: 1.0, dashed: false }).collect();
        // The line being drawn, on to the pointer.
        if let (Some(from), Some(hover)) = (self.line_open(cx, lines), lines.hover) {
            o.push(Overlay::Path { path: rubber_band(f, from, hover, lines.line), color: LINE, width: 1.0, dashed: true });
        }
        if let Some(i) = self.selected(cx) {
            let (r, handle) = self.ring(cx, i);
            if r > 0.0 {
                let path = craft_geom::kurbo::Circle::new(f.points[i].at, r).to_path(cx.tol(0.25));
                o.push(Overlay::Path { path, color: LINE, width: 1.0, dashed: true });
            }
            o.push(Overlay::Handle { p: handle, color: LINE });
        }
        o.extend(f.points.iter().enumerate().map(|(i, pt)| Overlay::Swatch {
            p: pt.at,
            color: pt.color.to_rgba8(pt.opacity),
            selected: cx.freeform_point == Some(i),
        }));
        o
    }
}

/// The segment a click at `to` would add to the line drawn from point `from`, extending the
/// active `line` when it is given.
fn rubber_band(f: &Freeform, from: usize, to: Point, line: Option<usize>) -> craft_geom::BezPath {
    let mut f = f.clone();
    let i = f.add_point(FreeformPoint::new(to, Color::BLACK));
    let line = line.filter(|l| *l < f.lines.len());
    let mut bp = craft_geom::BezPath::new();
    if let Some(c) = f.connect_on(from, i, line).and_then(|l| f.segments(l).into_iter().find(|c| c.p0 == to || c.p3 == to)) {
        bp.move_to(c.p0);
        bp.curve_to(c.p1, c.p2, c.p3);
    }
    bp
}

/// Which document, object, paint row and Fill/Stroke a freeform active line belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LineOwner {
    doc: u64,
    id: NodeId,
    item: Option<usize>,
    stroke: bool,
}

impl LineOwner {
    pub(super) fn stroke(self) -> bool {
        self.stroke
    }

    pub(super) fn item(self) -> Option<usize> {
        self.item
    }
}

/// A freeform's point count and complete line topology at a known point in the gesture.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LineTopology {
    point_count: usize,
    lines: Vec<Vec<usize>>,
}

/// The Gradient tool's freeform state between gestures: the line Lines mode is drawing.
#[derive(Debug, Default)]
pub(super) struct Lines {
    /// A line is being drawn from the selected point: the next click on the art extends it.
    pub(super) open: bool,
    /// The line the open drawing extends, when known: continuing through a point shared with
    /// another line extends this line instead of the older one.
    line: Option<usize>,
    /// The points of `line` as the tool last left it. When the gradient's line at `line` is not
    /// these points (an outside edit removed, added or reordered lines, or Undo), `line` is
    /// cleared so the next click picks the line there again.
    line_points: Option<Vec<usize>>,
    /// Point count and all lines when the active line was last synchronized. A point deletion can
    /// leave the active line's index and points unchanged while moving it onto another line.
    topology: Option<LineTopology>,
    /// The paint `line` and `line_points` were last seen on; a different paint clears the active
    /// line even when its point indices happen to match.
    line_owner: Option<LineOwner>,
    /// History moved outside the tool since its last event: check `line` against the gradient on
    /// the next event.
    history_moved: bool,
    /// Where the pointer hovers over the art (the line's rubber band runs there).
    hover: Option<Point>,
}

impl Lines {
    pub(super) fn hover_ended(&mut self) {
        self.hover = None;
    }

    fn clear_line(&mut self) {
        self.line = None;
        self.line_points = None;
        self.topology = None;
        self.line_owner = None;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.clear_line();
        self.history_moved = false;
    }

    fn restart(&mut self, owner: LineOwner, line: Option<usize>, points: Option<Vec<usize>>, topology: Option<LineTopology>) {
        self.open = true;
        self.line = line;
        self.line_points = points;
        self.topology = topology;
        self.line_owner = line.map(|_| owner);
        self.history_moved = false;
    }

    pub(super) fn mark_history_moved(&mut self) {
        self.history_moved = true;
    }

    /// Is a line being drawn (open) or recorded as the active line?
    pub(super) fn active(&self) -> bool {
        self.open || self.line.is_some()
    }

    pub(super) fn owner(&self) -> Option<LineOwner> {
        self.line_owner
    }

    /// Clear the active line when the selected point is not on it: the next addition then
    /// continues the selected point's own line instead of the line left active before.
    pub(super) fn keep_selected(&mut self, selected: Option<usize>) {
        if self.line_points.as_ref().is_some_and(|points| selected.is_none_or(|i| !points.contains(&i))) {
            self.clear_line();
        }
    }

    /// Clear the active line when it belongs to another paint or the gradient's lines are not the
    /// ones the tool last left.
    pub(super) fn sync(&mut self, owner: LineOwner, point_count: usize, lines: &[Vec<usize>]) {
        let moved = std::mem::take(&mut self.history_moved);
        let Some(l) = self.line else {
            self.clear_line();
            return;
        };
        // A line index and its point indices are only unique within one paint; do not carry an
        // active line across a document, object, paint row or Fill/Stroke change.
        if self.line_owner.is_some_and(|seen| seen != owner) {
            self.clear_line();
            return;
        }
        if self.line_owner.is_none() {
            self.line_owner = Some(owner);
        }
        let current = lines.get(l);
        let same = match (&self.line_points, current) {
            (Some(seen), Some(cur)) => seen == cur,
            // A line set without recorded points (tests, or no edit yet): take it now unless an
            // outside history change makes its identity unknown.
            (None, Some(cur)) if !moved => {
                self.line_points = Some(cur.clone());
                true
            }
            _ => false,
        };
        if !same {
            self.clear_line();
            return;
        }
        let topology = LineTopology { point_count, lines: lines.to_vec() };
        if self.topology.as_ref().is_some_and(|seen| seen != &topology) {
            self.clear_line();
            return;
        }
        self.topology = Some(topology);
    }
}

/// What a press on a freeform annotator does.
#[derive(Clone, Debug, PartialEq)]
enum Grab {
    /// A point: a drag moves it, out of the object removes it.
    Point(usize),
    /// The selected point's spread ring: a drag resizes it from radius `r` (the press `d` from
    /// the point at `at`).
    Spread { index: usize, at: Point, r: f64, d: f64, scale: f64 },
    /// A line: a click adds a point there.
    Line(LineHit),
    /// Inside selected art: a click adds a point there.
    Add,
    /// Elsewhere: a click leaves no point selected.
    Clear,
}

/// A Lines-mode connection of two existing points, prepared at press time on the paint the press
/// was on: a focus switch between press and release cannot redirect it.
#[derive(Clone, Debug, PartialEq)]
struct Join {
    from: usize,
    to: usize,
    /// The line to extend at `from` (None: the engine extends the line ending or starting at it).
    line: Option<usize>,
    /// The line that continues after the release.
    next: usize,
    /// The points of the line that continues after the release, checked against the gradient on
    /// the next event.
    active: Option<Vec<usize>>,
    /// The point count and all lines after this connection, recorded before outside edits can
    /// renumber the points and make a different line look like `active`.
    topology: Option<LineTopology>,
    /// A line already joins the two points directly: the release only selects and continues from
    /// it, without `connectPoints`.
    direct: bool,
    /// The selected start point was added to several gradients at once: its index and the line
    /// index can differ in each, so `connectPoints` finds both endpoints by their coordinates.
    each: bool,
    /// Document coordinate of the neighbor of `from` on `line`, so each gradient can find the
    /// active line when several gradients are edited.
    prev_at: Option<Point>,
    /// Whether `line` is the line the engine picks automatically at `from` when `line` is omitted.
    line_default: bool,
    /// Whether the connection starts a new line from `from` instead of extending a line there.
    new_line: bool,
}

/// A Lines-mode join of a new point (a click on the art while a line is open), prepared at press
/// time on the paint the press was on.
#[derive(Clone, Debug, PartialEq)]
struct AddJoin {
    /// The selected point the press starts the line from; `addPoint line: true` joins the new point
    /// at the selected point when it runs on release, so an outside selection change drops the press.
    from: usize,
    /// The start point was added to several gradients at once, where its index can differ: the join
    /// leaves out `from` and `lineIndex` so each gradient finds its own start point.
    from_added: bool,
    /// The join edits more than one gradient, where the start point can be at another index: an
    /// existing start point is sent in document coordinates (`fromAt`) together with `from`.
    each: bool,
    /// The line to extend at the selected point (None: the engine picks the line there).
    line: Option<usize>,
    /// Document coordinate of the neighbor of `from` on `line`, so each gradient can find the
    /// active line when several gradients are edited.
    prev_at: Option<Point>,
    /// Whether `line` is the line the engine picks automatically at `from` when `lineIndex` is omitted.
    line_default: bool,
    /// Whether the new point starts a new line at `from` instead of extending a line there.
    new_line: bool,
    /// The line that continues after the new point joins it.
    next: usize,
    /// The points of the line that continues after the new point joins it.
    active: Option<Vec<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gesture {
    grab: Grab,
    /// The gradient's mode at the press.
    mode: FreeformMode,
    /// In Lines mode, a click on another existing point with a line open joins the two: the
    /// connection prepared at press time.
    join: Option<Join>,
    /// In Lines mode, a click inside the art with a line open joins the new point to it: the
    /// connection prepared at press time.
    add_join: Option<AddJoin>,
    /// In Lines mode, a click on a point that joins nothing: the line open at press, or the line
    /// that starts at the clicked point (`Some(None)`: a new line).
    point_line: Option<Option<usize>>,
    /// The points of the line `point_line` names, checked against the gradient on the next event.
    point_line_active: Option<Vec<usize>>,
    /// The line was open at press: a press that continues it, not one that starts it. Escape
    /// while the button is held ends it, and its release leaves it closed.
    was_open: bool,
    /// The object whose gradient it edits at the press.
    id: NodeId,
    /// The points the press saw, checked against the gradient on a command from outside the tool.
    points: Vec<FreeformPoint>,
    item: Option<usize>,
    /// The paint the press was on (true: stroke), kept for edits made on release.
    stroke: bool,
    /// The document, object, paint row and Fill/Stroke the press was on, kept for the line the
    /// release leaves active.
    owner: LineOwner,
    /// The gradient's lines at the press, checked against it on a command from outside the tool.
    lines: Vec<Vec<usize>>,
    frame: bool,
    /// The dragged point was added to several gradients at once ([`ToolContext::freeform_point_added`]).
    added: bool,
    at: Point,
    began: bool,
    /// A dragged point is out of the object (releasing removes it); `left`: it has been.
    out: bool,
    left: bool,
}

impl Gesture {
    pub(super) fn owner(&self) -> LineOwner {
        self.owner
    }
}

impl Gesture {
    /// Has the press become a drag (an interaction is open)?
    pub fn began(&self) -> bool {
        self.began
    }

    /// May a press that has not become a drag join the open line (a point or the art)?
    pub(super) fn may_join(&self) -> bool {
        !self.began && matches!(self.grab, Grab::Point(_) | Grab::Add)
    }

    /// Is a drag that has begun still on the paint it edits: the same object, paint row, draw
    /// mode, point count and lines? A colour, spread or selection change does not renumber the
    /// points or lines the drag captured, so the drag goes on.
    pub(super) fn still_drags(&self, a: &Annotator, owner: LineOwner) -> bool {
        self.owner == owner && self.mode == a.freeform.mode && self.points.len() == a.freeform.points.len() && self.lines == a.freeform.lines
    }

    /// Is the gradient the press saw still the annotator's: the same object and paint row, draw
    /// mode, points and lines? A command from outside the tool that changed any of them may have
    /// renumbered the points or lines the press captured, so the press is dropped. A click inside
    /// the art also joins from the selected point at press, so the selection must still be that one.
    pub(super) fn still_matches(&self, cx: &ToolContext, a: &Annotator, owner: LineOwner) -> bool {
        self.owner == owner
            && self.mode == a.freeform.mode
            && self.points == a.freeform.points
            && self.lines == a.freeform.lines
            && self.add_join.as_ref().is_none_or(|j| {
                // Check the start point on the pressed paint: a Fill/Stroke or Appearance row change
                // hides it from `cx.freeform_point` but does not move the selection on that paint.
                cx.freeform_point_on(self.id, self.item, self.stroke).filter(|i| *i < a.freeform.points.len()) == Some(j.from)
            })
    }
}

/// `params` aimed at the paint behind the active proxy.
fn on_proxy(cx: &ToolContext, id: NodeId, item: Option<usize>, mut params: Value) -> Value {
    params["stroke"] = json!(!cx.fill_active);
    if cx.selection.is_type_paths() {
        params["typePath"] = json!(id.0);
        params["item"] = json!(item);
    } else if cx.selection.symbol_part.is_none() {
        let direct_member = cx.selection.target == Some(id) && cx.doc.node(id).is_some_and(|n| cx.doc.appearance_owner(n).id != id);
        if cx.selection.objects.len() > 1 || direct_member {
            params["ids"] = json!([id.0]);
            params["item"] = json!(item);
            if direct_member && item.is_none() {
                params["target"] = json!("contents");
            }
        }
    }
    params
}

/// [`on_proxy`] with the paint the gesture pressed on: a focus change between press and release
/// does not redirect the edit to the other paint. The row is named explicitly (null for the
/// topmost item of the kind), so an appearance active-item change does not either.
fn on_press_proxy(cx: &ToolContext, g: &Gesture, params: Value) -> Value {
    let mut params = on_proxy(cx, g.id, g.item, params);
    params["stroke"] = json!(g.stroke);
    params["item"] = json!(g.item);
    params
}

/// Whether an edit of the selected point goes to each gradient the point was added to: [`on_proxy`] then names neither
/// an object nor a type path, and the edit gives no index, since the point's index can differ in each gradient.
fn edits_each(cx: &ToolContext, id: NodeId) -> bool {
    let named = on_proxy(cx, id, None, json!({}));
    cx.freeform_point_added && named.get("ids").is_none() && named.get("typePath").is_none()
}

/// Whether a join or extension of the shown gradient edits more than one gradient: either the
/// selected point was added to several gradients, or the edit targets whole type with several
/// runs, whose points can be at other indices in each run. Indices are then omitted or the
/// endpoints are given in document coordinates.
fn joins_each(cx: &ToolContext, id: NodeId, item: Option<usize>) -> bool {
    let named = on_proxy(cx, id, item, json!({}));
    if named.get("typePath").is_some() {
        return false;
    }
    if cx.freeform_point_added && named.get("ids").is_none() {
        return true;
    }
    item.is_none()
        && cx.doc.node(id).is_some_and(|n| match &n.kind {
            NodeKind::Text(t) => t.proxy_styles().count() > 1,
            _ => false,
        })
}

/// `params` aimed at point `index` of the paint behind the active proxy, or with `added` at the selected point of each
/// gradient ([`edits_each`]).
fn on_point(cx: &ToolContext, id: NodeId, item: Option<usize>, index: usize, added: bool, params: Value) -> Value {
    let mut params = on_proxy(cx, id, item, params);
    if !added {
        params["index"] = json!(index);
    }
    params
}

/// [`on_press_proxy`] aimed at point `index`, or at the selected point of each gradient the gesture's point was added
/// to ([`edits_each`]).
fn on_press_point(cx: &ToolContext, g: &Gesture, index: usize, params: Value) -> Value {
    let mut params = on_press_proxy(cx, g, params);
    if !g.added {
        params["index"] = json!(index);
    }
    params
}

fn select(i: Option<usize>) -> Action {
    Action::Exec("paint.freeform.selectPoint".into(), json!({ "index": i }))
}

/// Restore a point on the same frame and row after a preview removes it.
fn select_gesture(g: &Gesture, index: usize) -> Action {
    if g.frame {
        Action::Exec("paint.freeform.selectPoint".into(), json!({"index": index, "typePath": g.id.0, "item": g.item}))
    } else {
        select(Some(index))
    }
}

/// Whether the pressed paint is still the paint shown now: the same object, row and Fill/Stroke.
/// Compare with the annotator shown now rather than the raw Appearance row: an active row of the
/// other kind falls back to the displayed paint's row.
fn pressed_paint_shown(cx: &ToolContext, g: &Gesture) -> bool {
    Annotator::of(cx).is_some_and(|a| g.owner == a.owner(cx))
}

/// Select the gesture's point only while the pressed paint still has the focus: `selectPoint` acts
/// on the focused paint, so after a Fill/Stroke focus switch or an Appearance row change it would
/// select the other paint's or row's point.
fn select_focused(cx: &ToolContext, g: &Gesture, index: usize) -> Option<Action> {
    pressed_paint_shown(cx, g).then(|| select_gesture(g, index))
}

/// Is `p` on selected art or on the object whose points the annotator shows, such as the compound
/// path of a selected member (where a click adds a point)? The art counts as painted: points sit
/// on the fill also in Outline view, on a layer in Outline mode and with path-only selection.
fn on_art(cx: &ToolContext, p: Point) -> bool {
    super::gradient::selected_paint_at_painted(cx, p).is_some()
}

/// A live compound shape's filled area after combining its members' shape modes.
fn compound_area_contains(cx: &ToolContext, n: &vectorcraft_doc::Node, p: Point) -> Option<bool> {
    if !n.is_compound_shape() {
        return None;
    }
    let outline = |member: &vectorcraft_doc::Node| vectorcraft_effects::outline_object(Some(cx.doc), member);
    vectorcraft_effects::compound_shape_area(Some(cx.doc), n, Some(&outline))
        .map(|area| craft_geom::hit::fill_contains(&area.to_bezpath(), craft_geom::FillRule::NonZero, p))
}

/// Is `p` on object `id`: inside its path's area (where a dragged point stays) and every clipping
/// mask above it, or on its own art where a click hits it with the art lying over it left out (a
/// stroke, type's glyphs)?
fn on_object(cx: &ToolContext, id: NodeId, p: Point) -> bool {
    let Some(n) = cx.doc.node(id) else { return false };
    let ancestry = cx.doc.ancestry(id).unwrap_or_default();
    let contains =
        |shapes: &[(craft_geom::BezPath, craft_geom::FillRule)]| shapes.iter().any(|(bp, rule)| craft_geom::hit::fill_contains(bp, *rule, p));
    // Rendering's region preserves glyph counters and evaluates mask geometry effects.
    let inside_mask = |clip: &vectorcraft_doc::Node| vectorcraft_effects::clip_outline(clip).is_some_and(|region| contains(&[region]));
    let unmasked = || {
        ancestry.iter().filter_map(|a| cx.doc.node(*a).and_then(vectorcraft_doc::Node::clipping_path)).all(|clip| clip.id == id || inside_mask(clip))
    };
    // An ancestor's effects can move both its mask and its art. In that case neither the
    // original path nor the mask on its own locates the painted region; use the hit test below.
    let plain_ancestors = ancestry
        .iter()
        .filter_map(|a| cx.doc.node(*a))
        .all(|a| !a.appearance.effects.iter().any(|e| e.visible) && !a.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible)));
    if plain_ancestors {
        if !unmasked() {
            return false;
        }
        if compound_area_contains(cx, n, p).unwrap_or_else(|| contains(&n.clip_shapes(None))) {
            return true;
        }
    }
    let mut keep = std::collections::HashSet::new();
    n.walk(&mut |c| {
        keep.insert(c.id);
    });
    keep.extend(ancestry);
    let hit_options = cx.hit_options();
    // The art as painted, whatever the view, the layers' Preview and the path-only selection
    // preferences. A compound shape is tested without the selection tolerance, and without the
    // isolation scope when that scope is the compound shape or one of its members, so a point inside
    // a cutout stays off the object even when the cutout is narrower than the tolerance or the
    // compound shape is isolated.
    let edits_compound = |s: &NodeId| n.is_compound_shape() && (*s == n.id || n.children().is_some_and(|c| c.iter().any(|c| c.id == *s)));
    let opt = HitOptions {
        outline: false,
        path_only: false,
        type_path_only: false,
        ignore_layer_preview: true,
        tol: if n.is_compound_shape() { 0.0 } else { cx.pick_tol() },
        scope: hit_options.scope.filter(|s| !edits_compound(s)),
        ..hit_options
    };
    hit_test_visible_skipping(cx.doc, p, opt, &|n| !keep.contains(&n)).is_some_and(|h| h.leaf == id || h.ancestry.contains(&id))
}

pub(super) fn press(cx: &ToolContext, a: &Annotator, lines: &Lines, p: Point) -> (Vec<Action>, Gesture) {
    let mut out = vec![];
    // A click on a point that joins the open line selects it only when the connection runs (or
    // the press becomes a drag): until then the point the line starts from stays selected, so
    // Undo of the connection selects that point.
    let mut select_on_press = None;
    let grab = if let Some(i) = a.point_at(cx, p) {
        if cx.freeform_point != Some(i) {
            select_on_press = Some(i);
        }
        Grab::Point(i)
    } else if let Some(index) = a.ring_at(cx, p) {
        let at = a.freeform.points[index].at;
        Grab::Spread { index, at, r: a.ring(cx, index).0, d: at.distance(p), scale: a.scale }
    } else if let Some(h) = a.line_at(cx, p) {
        Grab::Line(h)
    } else if on_art(cx, p) {
        Grab::Add
    } else {
        Grab::Clear
    };
    let added = match grab {
        Grab::Point(i) | Grab::Spread { index: i, .. } => cx.freeform_point == Some(i) && edits_each(cx, a.id),
        _ => false,
    };
    let added_each = edits_each(cx, a.id);
    let each = joins_each(cx, a.id, a.item);
    let mode = a.freeform.mode;
    let was_open = mode == FreeformMode::Lines && lines.open;
    // In Lines mode, a click on another existing point joins it to the open line: prepare the
    // connection here, on the gradient and line the press sees, before the press selects the
    // clicked point.
    let (join, point_line, point_line_active) = match &grab {
        Grab::Point(i) if mode == FreeformMode::Lines => {
            let i = *i;
            if let Some(from) = was_open.then(|| a.selected(cx)).flatten().filter(|from| *from != i) {
                let direct = a.direct_line(from, i, lines.line);
                let (line, next) = match direct {
                    Some(l) => (None, l),
                    None => a.connect_target(from, lines.line),
                };
                let (active, topology) = match direct {
                    Some(l) => (
                        a.freeform.lines.get(l).cloned(),
                        Some(LineTopology { point_count: a.freeform.points.len(), lines: a.freeform.lines.clone() }),
                    ),
                    None => match a.line_joining(from, i, line) {
                        Some((l, topology)) => {
                            debug_assert_eq!(l, next);
                            (topology.lines.get(l).cloned(), Some(topology))
                        }
                        None => (None, None),
                    },
                };
                let prev_at = line.and_then(|l| {
                    let pts = a.freeform.lines.get(l)?;
                    let neighbor = if pts.len() >= 2 && pts[pts.len() - 1] == from {
                        pts[pts.len() - 2]
                    } else if pts.len() >= 2 && pts[0] == from {
                        pts[1]
                    } else {
                        return None;
                    };
                    a.freeform.points.get(neighbor).map(|p| p.at)
                });
                let line_default = line.is_none() || a.line_at_point(from) == line;
                let new_line = line.is_some_and(|l| {
                    let pts = &a.freeform.lines[l];
                    pts.first() != Some(&from) && pts.last() != Some(&from)
                });
                (
                    Some(Join { from, to: i, line, next, active, topology, direct: direct.is_some(), each, prev_at, line_default, new_line }),
                    None,
                    None,
                )
            } else {
                // Continuing an open line keeps its active line; otherwise the line at the clicked
                // point (when it lies on one) is the one a new line extends.
                let line = if was_open { lines.line } else { a.line_at_point(i) };
                let active = line.and_then(|l| a.freeform.lines.get(l).cloned());
                (None, Some(line), active)
            }
        }
        _ => (None, None, None),
    };
    let add_join = match &grab {
        Grab::Add if was_open => a.line_open(cx, lines).map(|from| {
            let (line, predicted) = a.connect_target(from, lines.line);
            let (next, active) = match a.line_adding(from, line) {
                Some((next, points)) => (next, Some(points)),
                None => (predicted, None),
            };
            let prev_at = line.and_then(|l| {
                let pts = a.freeform.lines.get(l)?;
                let neighbor = if pts.len() >= 2 && pts[pts.len() - 1] == from {
                    pts[pts.len() - 2]
                } else if pts.len() >= 2 && pts[0] == from {
                    pts[1]
                } else {
                    return None;
                };
                a.freeform.points.get(neighbor).map(|p| p.at)
            });
            let line_default = line.is_none() || a.line_at_point(from) == line;
            let new_line = line.is_some_and(|l| {
                let pts = &a.freeform.lines[l];
                pts.first() != Some(&from) && pts.last() != Some(&from)
            });
            AddJoin { from, from_added: added_each, each, line, prev_at, line_default, new_line, next, active }
        }),
        _ => None,
    };
    if let Some(i) = select_on_press
        && join.is_none()
    {
        let mut params = json!({"index": i});
        if cx.selection.is_type_paths() {
            params["typePath"] = json!(a.id.0);
            params["item"] = json!(a.item);
        }
        out.push(Action::Exec("paint.freeform.selectPoint".into(), params));
    }
    (
        out,
        Gesture {
            added,
            grab,
            mode,
            join,
            add_join,
            point_line,
            point_line_active,
            was_open,
            id: a.id,
            points: a.freeform.points.clone(),
            item: a.item,
            stroke: !cx.fill_active,
            owner: a.owner(cx),
            lines: a.freeform.lines.clone(),
            frame: cx.selection.is_type_paths(),
            at: p,
            began: false,
            out: false,
            left: false,
        },
    )
}

pub(super) fn drag(cx: &ToolContext, g: &mut Gesture, p: Point) -> Vec<Action> {
    let (Grab::Point(index) | Grab::Spread { index, .. }) = g.grab else { return vec![] };
    if g.added {
        // A previewed removal clears the selection. Another selection, or none, leaves the last preview in place.
        let still_selected = cx.freeform_point_removed || (cx.freeform_point_added && cx.freeform_point == Some(index));
        if !still_selected {
            return vec![];
        }
    }
    let mut out = vec![];
    if !g.began {
        if p.distance(g.at) < cx.tol(DRAG_START) {
            return out;
        }
        g.began = true;
        // A click that would have joined the open line selects its point now that it is a drag.
        if g.join.is_some()
            && let Grab::Point(i) = g.grab
            && let Some(a) = select_focused(cx, g, i)
        {
            out.push(a);
        }
        out.push(Action::Begin("Gradient".into()));
    }
    let (cmd, index, params) = match g.grab {
        Grab::Point(index) => {
            // Out of the object the point goes (never the last one).
            g.out = g.points.len() > 1
                && if cx.selection.is_type_paths() {
                    super::gradient::paint_node(cx, g.id).is_some_and(|n| {
                        !n.contains_fn()(p)
                            && !n.path_data().is_some_and(|path| n.appearance.stroke_hit(&path.to_bezpath(), craft_geom::FillRule::NonZero, p, 0.0))
                    })
                } else {
                    super::gradient::paint_node(cx, g.id).is_some_and(|n| !compound_area_contains(cx, &n, p).unwrap_or_else(|| n.contains_fn()(p)))
                };
            g.left |= g.out;
            if g.out { ("paint.freeform.deletePoint", index, json!({})) } else { ("paint.freeform.setPoint", index, json!({ "at": [p.x, p.y] })) }
        }
        Grab::Spread { index, at, r, d, scale } => {
            let spread = if scale > 0.0 { ((r + at.distance(p) - d) / scale).clamp(0.0, 1.0) } else { 0.0 };
            ("paint.freeform.setPoint", index, json!({ "spread": spread }))
        }
        // Checked above.
        _ => return out,
    };
    let params = on_press_point(cx, g, index, params);
    out.push(Action::Preview(cmd.into(), params));
    out
}

/// Release the press: a click acts on the press-time paint and line state, so a Fill/Stroke
/// focus switch between press and release cannot redirect it to the other paint.
pub(super) fn release(cx: &ToolContext, g: Gesture, lines: &mut Lines) -> Vec<Action> {
    if g.began {
        let mut out = vec![Action::Commit];
        // A point dragged out and back is selected again, since the removal its drag previewed deselected it. A point
        // added to several gradients is selected in each of them once that removal is undone, and an index here would
        // select it in one.
        if let Grab::Point(i) = g.grab
            && g.left
            && !g.out
            && !g.added
            && let Some(a) = select_focused(cx, &g, i)
        {
            out.push(a);
        }
        if g.out {
            lines.close();
        } else if let Grab::Point(i) = g.grab
            && lines.line_points.as_ref().is_some_and(|points| !points.contains(&i))
        {
            // The dragged point is not on the active line: the next addition continues the
            // dragged point's own line, not the line left active before the drag. A shared point
            // keeps the active line.
            lines.clear_line();
        }
        return out;
    }
    match g.grab {
        // In Lines mode a line can start from an existing point, and a click on another existing
        // point joins the open line to it; the line continues from the clicked point. Escape
        // while the button is held ended the line: the release joins nothing and leaves it
        // closed.
        Grab::Point(_) => {
            if let Some(j) = g.join.as_ref() {
                if !lines.open {
                    return vec![];
                }
                lines.restart(g.owner, Some(j.next), j.active.clone(), j.topology.clone());
                if j.direct {
                    return select_focused(cx, &g, j.to).into_iter().collect();
                }
                let mut params = json!({ "to": j.to });
                let same_paint = pressed_paint_shown(cx, &g);
                if j.each {
                    // Each edited gradient can have both points at another index, and the active
                    // line at another line index: give the points in document coordinates together
                    // with the clicked indices and the neighbor on the active line.
                    params["from"] = json!(j.from);
                    params["fromAt"] = json!([g.points[j.from].at.x, g.points[j.from].at.y]);
                    params["toAt"] = json!([g.points[j.to].at.x, g.points[j.to].at.y]);
                    if j.new_line {
                        params["newLine"] = json!(true);
                    } else if let Some(prev) = j.prev_at {
                        params["prevAt"] = json!([prev.x, prev.y]);
                    }
                } else {
                    if !same_paint || cx.freeform_point != Some(j.from) {
                        params["from"] = json!(j.from);
                    }
                    if !j.line_default
                        && let Some(l) = j.line
                    {
                        params["line"] = json!(l);
                    }
                }
                let params = on_press_proxy(cx, &g, params);
                vec![Action::Exec("paint.freeform.connectPoints".into(), params)]
            } else {
                if g.mode != FreeformMode::Lines {
                    lines.close();
                } else if !(g.was_open && !lines.open) {
                    lines.restart(
                        g.owner,
                        g.point_line.flatten(),
                        g.point_line_active.clone(),
                        Some(LineTopology { point_count: g.points.len(), lines: g.lines.clone() }),
                    );
                }
                vec![]
            }
        }
        Grab::Spread { .. } => vec![],
        Grab::Line(h) => {
            lines.close();
            let params = on_press_proxy(cx, &g, json!({ "line": h.line, "segment": h.segment, "t": h.t }));
            vec![Action::Exec("paint.freeform.splitLine".into(), params)]
        }
        Grab::Add => {
            let at = json!([g.at.x, g.at.y]);
            // Points mode, or Escape while the button was held (ending the open line): the
            // point is added unjoined and the line stays closed.
            if g.mode != FreeformMode::Lines || (g.was_open && !lines.open) {
                lines.close();
                let params = on_press_proxy(cx, &g, json!({ "at": at, "line": false }));
                return vec![Action::Exec("paint.freeform.addPoint".into(), params)];
            }
            let Some(j) = g.add_join.as_ref() else {
                // The first click of a line: the new point starts one.
                lines.restart(g.owner, None, None, None);
                let params = on_press_proxy(cx, &g, json!({ "at": at, "line": false }));
                return vec![Action::Exec("paint.freeform.addPoint".into(), params)];
            };
            // The start point is the one the press saw selected on its paint, passed explicitly so
            // the join stays on that paint after a Fill/Stroke or Appearance row change. A point
            // added to several gradients has another index in each: leave the indices out so each
            // gradient finds its own start point by the selection tag and its own line there.
            let mut params = json!({ "at": at, "line": true });
            let same_paint = pressed_paint_shown(cx, &g);
            if j.each && (!j.from_added || cx.freeform_point != Some(j.from)) {
                // The start point exists at another index in each gradient: find it by position,
                // preferring `from` when points share the place, and find the active line by its
                // neighbor at `prevAt`.
                let from = g.points[j.from].at;
                params["from"] = json!(j.from);
                params["fromAt"] = json!([from.x, from.y]);
                if j.new_line {
                    params["newLine"] = json!(true);
                } else if let Some(prev) = j.prev_at {
                    params["prevAt"] = json!([prev.x, prev.y]);
                }
            } else if !j.from_added {
                if !same_paint || cx.freeform_point != Some(j.from) {
                    params["from"] = json!(j.from);
                }
                if !j.line_default
                    && let Some(l) = j.line
                {
                    params["lineIndex"] = json!(l);
                }
            }
            let params = on_press_proxy(cx, &g, params);
            lines.restart(g.owner, Some(j.next), j.active.clone(), None);
            vec![Action::Exec("paint.freeform.addPoint".into(), params)]
        }
        Grab::Clear => {
            lines.close();
            if cx.freeform_point.is_some() { vec![select(None)] } else { vec![] }
        }
    }
}

/// Escape during a drag: the point a drag-out deselected is selected again, also when the drag
/// came back inside the object.
pub(super) fn cancel(cx: &ToolContext, g: &Gesture) -> Vec<Action> {
    match g.grab {
        Grab::Point(i) if g.left && !g.added => std::iter::once(Action::Cancel).chain(select_focused(cx, g, i)).collect(),
        _ => vec![Action::Cancel],
    }
}

/// Double-clicking a point opens its popover beside it.
pub(super) fn double_click(cx: &ToolContext, a: &Annotator, p: Point, lines: &mut Lines) -> Vec<Action> {
    lines.close();
    let Some(i) = a.point_at(cx, p) else { return vec![] };
    let at = a.freeform.points[i].at;
    let mut out = if cx.freeform_point != Some(i) { vec![select(Some(i))] } else { vec![] };
    out.push(Action::Dialog("gradientStop".into(), json!({ "index": i, "x": at.x, "y": at.y })));
    out
}

/// Pointer moves: Lines mode's rubber band follows the pointer over the art (where a click
/// extends the line). Moving out of the object ends the line, so the next click on the object
/// starts another; the object's own art counts (its fill, stroke or glyphs), also where other art
/// lies over it.
pub(super) fn hover(cx: &ToolContext, lines: &mut Lines, p: Point) {
    if lines.open && Annotator::of(cx).is_some_and(|a| !on_object(cx, a.id, p)) {
        lines.close();
    }
    lines.hover = (lines.open && on_art(cx, p)).then_some(p);
}

/// Delete / Backspace remove the selected point (never the last one); Escape ends the line being
/// drawn.
pub(super) fn claims_key(cx: &ToolContext, a: &Annotator, lines: &Lines, key: ToolKey) -> bool {
    match key {
        ToolKey::Delete | ToolKey::Backspace => a.selected(cx).is_some() && a.freeform.points.len() > 1,
        ToolKey::Escape => a.line_open(cx, lines).is_some(),
        _ => false,
    }
}

pub(super) fn key(cx: &ToolContext, a: &Annotator, lines: &mut Lines, key: ToolKey) -> Vec<Action> {
    if !claims_key(cx, a, lines, key) {
        return vec![];
    }
    if key == ToolKey::Escape {
        lines.close();
        return vec![];
    }
    let Some(index) = a.selected(cx) else { return vec![] };
    vec![Action::Exec("paint.freeform.deletePoint".into(), on_point(cx, a.id, a.item, index, edits_each(cx, a.id), json!({})))]
}

pub(super) fn cursor(cx: &ToolContext, a: &Annotator, g: Option<&Gesture>, p: Point) -> Cursor {
    match g.filter(|g| g.began).map(|g| (&g.grab, g.out)) {
        Some((Grab::Point(_), true)) => return Cursor::RemoveStop,
        Some((Grab::Spread { .. }, _)) => return Cursor::ResizeH.turned(cx.view_angle()),
        Some(_) => return Cursor::Move,
        None => {}
    }
    if a.point_at(cx, p).is_some() {
        Cursor::Move
    } else if a.ring_at(cx, p).is_some() {
        Cursor::ResizeH.turned(cx.view_angle())
    } else if a.line_at(cx, p).is_some() || on_art(cx, p) {
        Cursor::AddStop
    } else {
        Cursor::Crosshair
    }
}

#[cfg(test)]
mod tests {
    use super::super::GradientTool;
    use super::*;
    use crate::testutil::*;
    use crate::{PointerEvent, PointerKind, Tool};
    use vectorcraft_color::{FreeformPoint, Gradient, GradientKind, GradientPaint, Paint};
    use vectorcraft_doc::{Document, Selection};

    /// The test rectangle (100..200) with three points; `lines` mode joins new ones.
    fn doc(mode: FreeformMode) -> (Document, Selection) {
        let (mut d, id) = doc_with_rect();
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let pt = |x, y| FreeformPoint { spread: 0.2, ..FreeformPoint::new(Point::new(x, y), vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)) };
        let points = vec![pt(120.0, 120.0), pt(180.0, 120.0), pt(150.0, 180.0)];
        g.freeform = Some(Freeform { points, lines: vec![vec![0, 1]], mode, ..Default::default() });
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
        let mut s = Selection::default();
        s.add(id);
        (d, s)
    }

    /// The test rectangle with `points` as a Lines-mode freeform gradient made of `lines`.
    fn lines_doc(points: &[Point], lines: Vec<Vec<usize>>) -> (Document, Selection) {
        let (mut d, id) = doc_with_rect();
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let points = points.iter().map(|p| FreeformPoint { spread: 0.2, ..FreeformPoint::new(*p, Color::rgb(1.0, 0.0, 0.0)) }).collect();
        g.freeform = Some(Freeform { points, lines, mode: FreeformMode::Lines, ..Default::default() });
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(g)));
        let mut s = Selection::default();
        s.add(id);
        (d, s)
    }

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    fn set_freeform_lines(d: &mut Document, id: NodeId, lines: Vec<Vec<usize>>) {
        let Some(Paint::Gradient(g)) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()).map(|f| &mut f.paint) else { panic!("freeform fill") };
        g.freeform.as_mut().unwrap().lines = lines;
    }

    fn click(t: &mut GradientTool, cx: &ToolContext, x: f64, y: f64) -> Vec<Action> {
        let mut a = t.pointer(cx, &ev(PointerKind::Down, x, y));
        a.extend(t.pointer(cx, &ev(PointerKind::Up, x, y)));
        a
    }

    /// A click that joins points is held open in an undo interaction (`Begin`) so that a
    /// double-click can cancel it.
    fn joined(action: Action) -> Vec<Action> {
        vec![Action::Begin("Gradient".into()), action]
    }

    #[test]
    fn clicks_select_points_add_points_and_split_lines() {
        let (d, s) = doc(FreeformMode::Points);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        assert_eq!(click(&mut t, &cx, 151.0, 181.0), vec![select(Some(2))]);
        cx.freeform_point = Some(2);
        // Inside the art: a point there (Points mode: not joined).
        let a = click(&mut t, &cx, 140.0, 150.0);
        assert_eq!(
            a,
            vec![Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 150.0], "line": false, "stroke": false, "item": null}))]
        );
        // On the line: a point on it.
        let a = click(&mut t, &cx, 150.0, 122.0);
        let Action::Exec(c, v) = &a[0] else { panic!("{a:?}") };
        assert_eq!((c.as_str(), &v["line"], &v["segment"]), ("paint.freeform.splitLine", &json!(0), &json!(0)));
        // Off the art: the point selection clears.
        assert_eq!(click(&mut t, &cx, 400.0, 400.0), vec![select(None)]);
        // The overlays: a chip per point (the selected one ringed), the line and the spread.
        let o = t.overlays(&cx);
        assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count(), 3);
        assert!(o.iter().any(|o| matches!(o, Overlay::Swatch { selected: true, p, .. } if p == &Point::new(150.0, 180.0))));
        assert_eq!(o.iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count(), 1, "the spread circle");
    }

    /// Also in Outline view, on a layer with Preview off and with path-only selection, a click
    /// inside the fill adds a point in Points mode and extends the line in Lines mode, and the
    /// rubber band follows the pointer over the fill. A click off the painted art still clears
    /// the selection or ends the line.
    #[test]
    fn clicks_inside_the_fill_add_points_in_outline_view() {
        let no_preview = |d: &mut Document| {
            let l = d.layers[0].id;
            if let vectorcraft_doc::NodeKind::Layer { preview, .. } = &mut d.node_mut(l).unwrap().kind {
                *preview = false;
            }
        };
        let add = |x: f64, y: f64, line: bool, from: Option<usize>| {
            let mut params = json!({"at": [x, y], "line": line, "stroke": false, "item": null});
            if let Some(from) = from {
                params["from"] = json!(from);
            }
            Action::Exec("paint.freeform.addPoint".into(), params)
        };
        for (outline, path_only) in [(true, false), (false, true), (false, false)] {
            let case = format!("outline {outline}, path only {path_only}");
            let (mut d, s) = doc(FreeformMode::Points);
            no_preview(&mut d);
            let p = paint();
            let mut cx = cx(&d, &s, &p);
            (cx.outline, cx.path_only, cx.type_path_only) = (outline, path_only, path_only);
            let mut t = GradientTool::default();
            cx.freeform_point = Some(2);
            assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false, None)], "{case}");
            assert_eq!(click(&mut t, &cx, 400.0, 400.0), vec![select(None)], "{case}");
            // Lines mode: a line starts at the selected point, the rubber band follows the
            // pointer over the fill and a click there extends the line.
            let (mut d, s) = doc(FreeformMode::Lines);
            no_preview(&mut d);
            let mut cx = crate::testutil::cx(&d, &s, &p);
            (cx.outline, cx.path_only, cx.type_path_only) = (outline, path_only, path_only);
            cx.freeform_point = Some(2);
            let mut t = GradientTool::default();
            assert!(click(&mut t, &cx, 150.0, 180.0).is_empty(), "{case}");
            t.pointer(&cx, &ev(PointerKind::Move, 140.0, 150.0));
            let dashed = t.overlays(&cx).iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count();
            assert_eq!(dashed, 2, "the rubber band and the spread ring, {case}");
            assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, true, None)], "{case}");
            assert_eq!(click(&mut t, &cx, 400.0, 400.0), vec![select(None)], "{case}");
            assert!(!t.claims_key(&cx, ToolKey::Escape), "off the painted art the line ended, {case}");
        }
    }

    #[test]
    fn lines_mode_joins_new_points_and_drags_move_points() {
        let (d, s) = doc(FreeformMode::Lines);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(1);
        let mut t = GradientTool::default();
        // Clicking the selected point starts a line from it; a click on the art extends it.
        // The selected point is the end of line 0, so the new point joins that line.
        assert!(click(&mut t, &cx, 180.0, 120.0).is_empty());
        let a = click(&mut t, &cx, 190.0, 190.0);
        assert_eq!(
            a,
            vec![Action::Exec("paint.freeform.addPoint".into(), json!({"at": [190.0, 190.0], "line": true, "stroke": false, "item": null}))]
        );
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 121.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[0], select(Some(0)), "the drag selects the point the press would have joined");
        assert_eq!(a[1], Action::Begin("Gradient".into()));
        assert_eq!(a[2], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [130.0, 140.0], "stroke": false, "item": null})));
        assert_eq!(t.cursor(&cx, Point::new(130.0, 140.0), Default::default()), Cursor::Move);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 130.0, 140.0)), vec![Action::Commit]);
        // Delete removes the selected point.
        assert!(t.claims_key(&cx, ToolKey::Delete));
        assert_eq!(
            t.key(&cx, ToolKey::Delete, Default::default()),
            vec![Action::Exec("paint.freeform.deletePoint".into(), json!({"index": 1, "stroke": false}))]
        );
    }

    /// In Lines mode, clicking another existing point joins the open line to it and the line
    /// continues from the clicked point. A drag still moves the point, and Points mode never joins.
    #[test]
    fn lines_mode_connects_existing_points() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        set_freeform_lines(&mut d, id, vec![]);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        // A click on the first point starts a line from it.
        cx.freeform_point = Some(2);
        assert!(click(&mut t, &cx, 150.0, 180.0).is_empty());
        // A click on a second point connects it: it is selected and the line continues from it.
        assert_eq!(
            click(&mut t, &cx, 120.0, 120.0),
            joined(Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 0, "stroke": false, "item": null})))
        );
        cx.freeform_point = Some(0);
        assert!(t.claims_key(&cx, ToolKey::Escape));
        // The rubber band follows the pointer from the point just connected.
        t.pointer(&cx, &ev(PointerKind::Move, 140.0, 150.0));
        let dashed = |t: &GradientTool, cx: &ToolContext| t.overlays(cx).iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count();
        assert_eq!(dashed(&t, &cx), 2, "the rubber band and the selected point's spread ring");
        // A click inside the art adds a new point joined from it.
        let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 150.0], "line": true, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add]);
        // Clicking the selected point again joins nothing.
        cx.freeform_point = Some(1);
        assert!(click(&mut t, &cx, 180.0, 120.0).is_empty());
        assert!(t.claims_key(&cx, ToolKey::Escape), "the line stays open from it");
        // Dragging a point selects and moves it, without joining it to the line.
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 121.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[0], select(Some(0)), "a drag selects the point");
        assert_eq!(a[1], Action::Begin("Gradient".into()));
        assert!(a.iter().all(|action| !matches!(action, Action::Exec(cmd, _) if cmd == "paint.freeform.connectPoints")));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 130.0, 140.0)), vec![Action::Commit]);
        // Points mode only selects the second point.
        let (d, s) = doc(FreeformMode::Points);
        let mut cx = crate::testutil::cx(&d, &s, &p);
        let mut t = GradientTool::default();
        cx.freeform_point = Some(2);
        assert!(click(&mut t, &cx, 150.0, 180.0).is_empty());
        assert_eq!(click(&mut t, &cx, 120.0, 120.0), vec![select(Some(0))]);
    }

    /// The line the drawing is on stays active through a point shared with an older line:
    /// with [X, B] present, A → B → C extends [A, B] to [A, B, C] and leaves [X, B] as it is.
    #[test]
    fn lines_mode_extends_its_own_line_through_a_shared_point() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        {
            let Some(Paint::Gradient(g)) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()).map(|f| &mut f.paint) else {
                panic!("freeform fill")
            };
            let f = g.freeform.as_mut().unwrap();
            let pt = |x, y| FreeformPoint { spread: 0.2, ..FreeformPoint::new(Point::new(x, y), Color::rgb(1.0, 0.0, 0.0)) };
            // A, B, C and X, apart from each other and from the line through X and B.
            f.points = vec![pt(120.0, 120.0), pt(190.0, 120.0), pt(160.0, 190.0), pt(115.0, 170.0)];
            f.lines = vec![vec![3, 1]];
        }
        let p = paint();
        let mut t = GradientTool::default();
        {
            let mut cx = cx(&d, &s, &p);
            // Click A (not yet on a line): the line starts there.
            cx.freeform_point = Some(0);
            assert!(click(&mut t, &cx, 120.0, 120.0).is_empty());
            // Click B: A and B make a new line, not an extension of [X, B].
            assert_eq!(
                click(&mut t, &cx, 190.0, 120.0),
                joined(Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 1, "stroke": false, "item": null})))
            );
        }
        // The engine creates line 1 ([A, B]); keep the document in step with it.
        set_freeform_lines(&mut d, id, vec![vec![3, 1], vec![0, 1]]);
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(1);
            // Click C: the active line is extended, not the older [X, B] that also ends at B.
            assert_eq!(
                click(&mut t, &cx, 160.0, 190.0),
                vec![
                    Action::Commit,
                    Action::Begin("Gradient".into()),
                    Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 2, "line": 1, "stroke": false, "item": null}))
                ]
            );
        }
        set_freeform_lines(&mut d, id, vec![vec![3, 1], vec![0, 1, 2]]);
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(2);
        // A click on the art joins the new point to the active line too.
        let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 140.0], "line": true, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 140.0, 140.0), vec![Action::Commit, add]);
    }

    /// The active line at a shared point is the line the drawing extends, for a join and for a
    /// point added on the art: [B, X] stays active where [A, B] also ends at B.
    #[test]
    fn lines_mode_extends_the_active_line_where_another_line_ends() {
        let (d, s) = lines_doc(
            &[Point::new(120.0, 120.0), Point::new(190.0, 120.0), Point::new(160.0, 190.0), Point::new(115.0, 170.0)],
            vec![vec![1, 3], vec![0, 1]],
        );
        let p = paint();
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(1);
            let mut t = GradientTool::default();
            t.lines.open = true;
            t.lines.line = Some(0);
            // Click C: extends line 0 at B, not [A, B] that also ends there.
            assert_eq!(
                click(&mut t, &cx, 160.0, 190.0),
                joined(Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 2, "line": 0, "stroke": false, "item": null})))
            );
        }
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(1);
            let mut t = GradientTool::default();
            t.lines.open = true;
            t.lines.line = Some(0);
            // Click empty art: adds the point on line 0, not [A, B].
            assert_eq!(
                click(&mut t, &cx, 140.0, 140.0),
                vec![Action::Exec(
                    "paint.freeform.addPoint".into(),
                    json!({"at": [140.0, 140.0], "line": true, "lineIndex": 0, "stroke": false, "item": null})
                )]
            );
        }
    }

    /// With an active line [A, B] and another line [B, C], clicking C from B extends the active
    /// line to [A, B, C]; it does not switch to the other line that ends at B.
    #[test]
    fn lines_mode_extends_the_active_line_instead_of_switching_to_a_neighbor_line() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        set_freeform_lines(&mut d, id, vec![vec![0, 1], vec![1, 2]]);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        let connect = Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 2, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 150.0, 180.0), joined(connect));
    }

    /// An outside edit that removes a line before the active one shifts its index onto another
    /// line: the active line is cleared, so the next click extends the line at the point again.
    #[test]
    fn an_external_line_removal_clears_the_active_line() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        {
            let Some(Paint::Gradient(g)) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()).map(|f| &mut f.paint) else {
                panic!("freeform fill")
            };
            let f = g.freeform.as_mut().unwrap();
            let pt = |x, y| FreeformPoint { spread: 0.2, ..FreeformPoint::new(Point::new(x, y), Color::rgb(1.0, 0.0, 0.0)) };
            // X, Y, A, B, Z, C: [X, Y], [A, B], [Z, B].
            f.points = vec![pt(110.0, 110.0), pt(190.0, 110.0), pt(120.0, 160.0), pt(180.0, 160.0), pt(110.0, 180.0), pt(160.0, 190.0)];
            f.lines = vec![vec![0, 1], vec![2, 3], vec![4, 3]];
        }
        let p = paint();
        let mut t = GradientTool::default();
        // Start drawing on line 1 ([A, B]) at B, which records the line the tool left.
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(3);
            t.lines.open = true;
            t.lines.line = Some(1);
            t.pointer(&cx, &ev(PointerKind::Move, 150.0, 160.0));
        }
        // An outside deletePoint of X drops [X, Y] and moves [A, B] to index 0; index 1 is now
        // [Z, B]. B remains selected at index 2, and C moves to index 4.
        {
            let Some(Paint::Gradient(g)) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()).map(|f| &mut f.paint) else {
                panic!("freeform fill")
            };
            let f = g.freeform.as_mut().unwrap();
            f.points.remove(0);
            f.lines = vec![vec![1, 2], vec![3, 2]];
        }
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(2);
        t.history_moved();
        // Clicking C extends [A, B] (index 0) at B, not the stale index 1 ([Z, B]).
        let connect = Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 4, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 160.0, 190.0), joined(connect));
    }

    /// Clicking a neighboring point in Lines mode only selects it and continues from the line
    /// that already joins them: no segment is drawn twice.
    #[test]
    fn lines_mode_clicking_a_neighbor_selects_without_connecting() {
        let (d, s) = doc(FreeformMode::Lines);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        // [A, B] is drawn and B is selected (the line stays open while its points are clicked).
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        assert_eq!(click(&mut t, &cx, 120.0, 120.0), vec![select(Some(0))], "only the selection: no connectPoints");
        assert!(t.claims_key(&cx, ToolKey::Escape), "the line stays open");
        // Continuing from A extends [A, B] at A.
        cx.freeform_point = Some(0);
        let connect = Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 2, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 150.0, 180.0), joined(connect));
    }

    /// With two lines directly joining neighboring points, the active line is the one that
    /// continues.
    #[test]
    fn lines_mode_prefers_the_active_line_when_two_join_a_neighbor() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        set_freeform_lines(&mut d, id, vec![vec![0, 1], vec![1, 0]]);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        cx.freeform_point = Some(0);
        t.lines.open = true;
        t.lines.line = Some(1);
        assert_eq!(click(&mut t, &cx, 180.0, 120.0), vec![select(Some(1))], "selects the neighbor on the active line");
        cx.freeform_point = Some(1);
        let connect = Action::Exec("paint.freeform.connectPoints".into(), json!({"to": 2, "line": 1, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 150.0, 180.0), joined(connect));
    }

    /// Escape while the button is held ends the line: the release joins nothing and leaves the
    /// line closed.
    #[test]
    fn escape_during_a_held_press_cancels_the_join() {
        let (d, s) = doc(FreeformMode::Lines);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        // A press on C prepares the join from B to C on line 0, keeping B selected.
        let down = t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0));
        assert!(down.is_empty(), "the press keeps the point the line starts from selected");
        // Escape ends the open line.
        cx.freeform_point = Some(2);
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert!(!t.claims_key(&cx, ToolKey::Escape), "Escape ended the line");
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 180.0)).is_empty(), "the release joins nothing");
        assert!(!t.claims_key(&cx, ToolKey::Escape), "the release leaves the line closed");
        // Escape while the button is held over the art adds the point unjoined.
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        t.pointer(&cx, &ev(PointerKind::Down, 140.0, 150.0));
        cx.freeform_point = Some(2);
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert_eq!(
            t.pointer(&cx, &ev(PointerKind::Up, 140.0, 150.0)),
            vec![Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 150.0], "line": false, "stroke": false, "item": null}))]
        );
        assert!(!t.claims_key(&cx, ToolKey::Escape), "the line stays closed");
        // Escape while the button is held on the selected point closes it for the release too.
        t.lines.open = true;
        t.lines.line = Some(0);
        t.pointer(&cx, &ev(PointerKind::Down, 180.0, 120.0));
        cx.freeform_point = Some(1);
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 180.0, 120.0)).is_empty());
        assert!(!t.claims_key(&cx, ToolKey::Escape), "the line stays closed");
        // Escape while the button is held on a point after the focus moves to a stroke that is
        // not a freeform gradient ends the line, so the release joins nothing.
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        d.node_mut(id).unwrap().appearance.set_stroke(Paint::solid(Color::BLACK));
        let p = paint();
        let mut cx = crate::testutil::cx(&d, &s, &p);
        let mut t = GradientTool::default();
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0));
        cx.fill_active = false;
        assert!(t.claims_key(&cx, ToolKey::Escape), "the held press keeps Escape");
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 180.0)).is_empty(), "the release joins nothing after the focus switch");
        cx.fill_active = true;
        assert!(!t.claims_key(&cx, ToolKey::Escape), "the line is closed");
    }

    /// Deleting a point while the button is held cancels the pending join: the release must
    /// not connect the indices it captured before the delete shifted them.
    #[test]
    fn delete_during_a_held_press_cancels_the_join() {
        let (mut d, s) = lines_doc(&[Point::new(120.0, 120.0), Point::new(180.0, 120.0), Point::new(150.0, 180.0)], vec![]);
        let p = paint();
        let mut t = GradientTool::default();
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(0);
            t.lines.open = true;
            // Press on B prepares the join from A to B, keeping A selected.
            assert!(t.pointer(&cx, &ev(PointerKind::Down, 180.0, 120.0)).is_empty());
            assert_eq!(
                t.key(&cx, ToolKey::Delete, Default::default()),
                vec![Action::Exec("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false}))]
            );
        }
        // The engine deletes A: B moves down to index 0 and C to index 1, and a stale join from
        // 0 to 1 would connect B to C.
        {
            let Some(Paint::Gradient(g)) = d.node_mut(s.objects[0]).and_then(|n| n.appearance.fill_mut()).map(|f| &mut f.paint) else {
                panic!("freeform fill")
            };
            g.freeform.as_mut().unwrap().points.remove(0);
        }
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = None;
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 180.0, 120.0)).is_empty(), "the cancelled press dispatches no connectPoints");
    }

    /// A Fill/Stroke focus switch between press and release keeps the pending join and edits on
    /// the paint the press was on, also when both paints have freeform gradients.
    #[test]
    fn a_focus_switch_between_press_and_release_keeps_the_press_paint() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        let pt = |x, y| FreeformPoint::new(Point::new(x, y), Color::rgb(0.0, 0.0, 1.0));
        g.freeform = Some(Freeform {
            points: vec![pt(120.0, 120.0), pt(180.0, 120.0), pt(150.0, 180.0)],
            lines: vec![vec![0, 1]],
            mode: FreeformMode::Lines,
            ..Default::default()
        });
        d.node_mut(id).unwrap().appearance.set_stroke(Paint::Gradient(Box::new(g)));
        let p = paint();
        let mut t = GradientTool::default();
        {
            let mut cx = cx(&d, &s, &p);
            // Press on C with Fill active: the join from B to C extends fill line 0.
            cx.fill_active = true;
            cx.freeform_point = Some(1);
            t.lines.open = true;
            t.lines.line = Some(0);
            assert!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0)).is_empty());
            // Focus switches to Stroke before the release.
            cx.fill_active = false;
            cx.freeform_point = Some(2);
            assert_eq!(
                t.pointer(&cx, &ev(PointerKind::Up, 150.0, 180.0)),
                joined(Action::Exec("paint.freeform.connectPoints".into(), json!({"from": 1, "to": 2, "stroke": false, "item": null})))
            );
        }
        // The same holds for a new point joined to the open line. (The engine has extended fill
        // line 0 to [0, 1, 2], as the release set the tool's active line.)
        set_freeform_lines(&mut d, id, vec![vec![0, 1, 2]]);
        let mut cx = crate::testutil::cx(&d, &s, &p);
        cx.fill_active = true;
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        t.pointer(&cx, &ev(PointerKind::Down, 140.0, 150.0));
        cx.fill_active = false;
        cx.freeform_point = Some(2);
        assert_eq!(
            t.pointer(&cx, &ev(PointerKind::Up, 140.0, 150.0)),
            vec![Action::Exec(
                "paint.freeform.addPoint".into(),
                json!({"at": [140.0, 150.0], "line": true, "from": 1, "lineIndex": 0, "stroke": false, "item": null})
            )]
        );
        // A click on a directly joined neighbor selects its point only while the pressed paint
        // still has the focus: it selects it while the focus stays, and selects no point of the
        // other paint after a focus switch.
        let mut cx = crate::testutil::cx(&d, &s, &p);
        cx.fill_active = true;
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0)).is_empty());
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0)), vec![select(Some(0))], "the neighbor is selected on the pressed paint");
        cx.fill_active = true;
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(0);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0)).is_empty());
        cx.fill_active = false;
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0)).is_empty(), "no selectPoint on the other paint");
    }

    /// Dragging a point outside the active line clears that active line; the next addition extends
    /// the dragged point's own line.
    #[test]
    fn dragging_a_point_off_the_active_line_extends_the_dragged_points_line() {
        let points = [Point::new(120.0, 120.0), Point::new(180.0, 120.0), Point::new(150.0, 180.0), Point::new(110.0, 180.0)];
        let (d, s) = lines_doc(&points, vec![vec![0, 1], vec![2, 3]]);
        let p = paint();
        let mut t = GradientTool::default();
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(1);
            t.lines.open = true;
            t.lines.line = Some(0);
            t.pointer(&cx, &ev(PointerKind::Move, 150.0, 150.0));
            // Drag point 3 (on line 1, not the active line 0) inside the object.
            t.pointer(&cx, &ev(PointerKind::Down, 110.0, 180.0));
            cx.freeform_point = Some(3);
            t.pointer(&cx, &ev(PointerKind::Drag, 115.0, 175.0));
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 115.0, 175.0)), vec![Action::Commit]);
        }
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(3);
        let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [150.0, 150.0], "line": true, "stroke": false, "item": null}));
        assert_eq!(click(&mut t, &cx, 150.0, 150.0), vec![add]);
    }

    /// Dragging a point shared with the active line keeps that line active.
    #[test]
    fn dragging_a_shared_point_keeps_the_active_line() {
        let points = [Point::new(110.0, 120.0), Point::new(180.0, 120.0), Point::new(110.0, 180.0), Point::new(180.0, 180.0)];
        let (d, s) = lines_doc(&points, vec![vec![2, 1], vec![1, 3]]);
        let p = paint();
        let mut t = GradientTool::default();
        {
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(1);
            t.lines.open = true;
            t.lines.line = Some(1);
            t.pointer(&cx, &ev(PointerKind::Move, 150.0, 160.0));
            t.pointer(&cx, &ev(PointerKind::Down, 180.0, 120.0));
            t.pointer(&cx, &ev(PointerKind::Drag, 176.0, 124.0));
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 176.0, 124.0)), vec![Action::Commit]);
        }
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(1);
        let add = Action::Exec(
            "paint.freeform.addPoint".into(),
            json!({"at": [150.0, 160.0], "line": true, "lineIndex": 1, "stroke": false, "item": null}),
        );
        assert_eq!(click(&mut t, &cx, 150.0, 160.0), vec![add]);
    }

    /// An active line belongs to one document, object, paint row and Fill/Stroke; the same point
    /// indices on another paint do not make it that paint's active line.
    #[test]
    fn an_active_line_does_not_cross_its_paint() {
        let owner = LineOwner { doc: 1, id: NodeId(2), item: Some(0), stroke: false };
        let lines = vec![vec![2, 1], vec![0, 1]];
        let mut state = Lines::default();
        state.restart(owner, Some(1), Some(vec![0, 1]), Some(LineTopology { point_count: 3, lines: lines.clone() }));
        state.sync(owner, 3, &lines);
        assert_eq!(state.line, Some(1));
        for other in [
            LineOwner { doc: 2, ..owner },
            LineOwner { id: NodeId(3), ..owner },
            LineOwner { item: Some(1), ..owner },
            LineOwner { stroke: true, ..owner },
        ] {
            state.sync(other, 3, &lines);
            assert_eq!(state.line, None, "another paint clears the active line ({other:?})");
            state.restart(owner, Some(1), Some(vec![0, 1]), Some(LineTopology { point_count: 3, lines: lines.clone() }));
            state.sync(owner, 3, &lines);
            assert_eq!(state.line, Some(1));
        }
    }

    /// Switching from Fill to Stroke does not inherit an active Fill line whose point indices match
    /// a Stroke line; clicking Stroke's point 1 continues the default line at it.
    #[test]
    fn a_paint_switch_does_not_carry_the_active_line() {
        let points = [Point::new(120.0, 120.0), Point::new(180.0, 120.0), Point::new(150.0, 180.0)];
        let (mut d, s) = lines_doc(&points, vec![vec![2, 1], vec![0, 1]]);
        let id = s.objects[0];
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Default::default() });
        g.freeform = Some(Freeform {
            points: points.iter().map(|p| FreeformPoint::new(*p, Color::rgb(0.0, 0.0, 1.0))).collect(),
            lines: vec![vec![2, 1], vec![0, 1]],
            mode: FreeformMode::Lines,
            ..Default::default()
        });
        d.node_mut(id).unwrap().appearance.set_stroke(Paint::Gradient(Box::new(g)));
        let p = paint();
        let mut t = GradientTool::default();
        let mut cx = cx(&d, &s, &p);
        cx.fill_active = true;
        cx.freeform_point = Some(1);
        t.lines.open = true;
        t.lines.line = Some(1);
        t.pointer(&cx, &ev(PointerKind::Move, 140.0, 150.0));
        // The engine clears the selected point on switching to Stroke.
        cx.fill_active = false;
        cx.freeform_point = None;
        assert_eq!(click(&mut t, &cx, 180.0, 120.0), vec![select(Some(1))]);
        assert_eq!(t.lines.line, None, "the Fill line is not inherited by Stroke");
        cx.freeform_point = Some(1);
        let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 150.0], "line": true, "stroke": true, "item": null}));
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add], "no stale lineIndex from Fill");
    }

    /// Edits of the selected point give no index when it was added to several gradients, and a drag out and back selects
    /// no point by its index. Another point, or an edit that names one of several objects, keeps the index.
    #[test]
    fn edits_of_a_point_added_to_several_gradients_give_no_index() {
        let (d, s) = doc(FreeformMode::Points);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        (cx.freeform_point, cx.freeform_point_added) = (Some(2), true);
        let mut t = GradientTool::default();
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0)).is_empty());
        let moved = |x: f64, y: f64| Action::Preview("paint.freeform.setPoint".into(), json!({"at": [x, y], "stroke": false, "item": null}));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 170.0))[1..], [moved(160.0, 170.0)]);
        let removed = Action::Preview("paint.freeform.deletePoint".into(), json!({"stroke": false, "item": null}));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 400.0, 400.0)), [removed]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 140.0, 150.0)), [moved(140.0, 150.0)]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 140.0, 150.0)), [Action::Commit]);
        let delete = Action::Exec("paint.freeform.deletePoint".into(), json!({"stroke": false}));
        assert_eq!(t.key(&cx, ToolKey::Delete, Default::default()), [delete]);

        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0)), [select(Some(0))]);
        cx.freeform_point_added = false;
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[1], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [130.0, 140.0], "stroke": false, "item": null})));

        // Another point selected during a drag leaves the last preview in place for release.
        let mut t = GradientTool::default();
        (cx.freeform_point, cx.freeform_point_added) = (Some(2), true);
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 170.0));
        (cx.freeform_point, cx.freeform_point_added) = (Some(0), false);
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 140.0, 150.0)).is_empty());
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 140.0, 150.0)), [Action::Commit]);

        // A drag goes on after its own preview removed the point, and stops once a command deselects the point.
        for (removed, previews) in [(true, 1), (false, 0)] {
            let mut t = GradientTool::default();
            (cx.freeform_point, cx.freeform_point_added, cx.freeform_point_removed) = (Some(2), true, false);
            t.pointer(&cx, &ev(PointerKind::Down, 150.0, 180.0));
            t.pointer(&cx, &ev(PointerKind::Drag, 400.0, 400.0));
            (cx.freeform_point, cx.freeform_point_added, cx.freeform_point_removed) = (None, false, removed);
            assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 140.0, 150.0)).len(), previews, "removed by the preview: {removed}");
        }

        let (mut d, mut s) = doc(FreeformMode::Points);
        let id = s.objects[0];
        let other = d.alloc_id();
        let mut copy = d.node(id).unwrap().clone();
        copy.id = other;
        d.insert(Some(d.layers[0].id), 1, copy).unwrap();
        s.set([id, other]);
        let mut cx = crate::testutil::cx(&d, &s, &p);
        (cx.freeform_point, cx.freeform_point_added) = (Some(2), true);
        let a = GradientTool::default().key(&cx, ToolKey::Delete, Default::default());
        let Action::Exec(_, v) = &a[0] else { panic!("{a:?}") };
        assert_eq!((&v["index"], &v["ids"]), (&json!(2), &json!([id.0])));
    }

    #[test]
    fn successive_clicks_draw_a_line_until_escape() {
        let (d, s) = doc(FreeformMode::Lines);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        let add = |x: f64, y: f64, line: bool, from: Option<usize>| {
            let mut params = json!({"at": [x, y], "line": line, "stroke": false, "item": null});
            if let Some(from) = from {
                params["from"] = json!(from);
            }
            Action::Exec("paint.freeform.addPoint".into(), params)
        };
        // The first click starts a line; the engine selects each new point, which the next joins.
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false, None)]);
        // (The engine selects the new point; any existing one stands in for it here.)
        cx.freeform_point = Some(2);
        assert!(t.claims_key(&cx, ToolKey::Escape));
        // The rubber band follows the pointer from the line's end.
        t.pointer(&cx, &ev(PointerKind::Move, 170.0, 160.0));
        let dashed = |t: &GradientTool, cx: &ToolContext| t.overlays(cx).iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count();
        assert_eq!(dashed(&t, &cx), 2, "the rubber band and the selected point's spread ring");
        t.hover_ended(&cx);
        assert_eq!(dashed(&t, &cx), 1, "leaving the canvas hides only the rubber band");
        assert!(t.claims_key(&cx, ToolKey::Escape), "the unfinished line stays open");
        t.pointer(&cx, &ev(PointerKind::Move, 170.0, 160.0));
        assert_eq!(dashed(&t, &cx), 2, "the rubber band returns with the pointer");
        // A click inside the object extends the line.
        assert_eq!(click(&mut t, &cx, 170.0, 160.0), vec![add(170.0, 160.0, true, None)]);
        // Escape ends the line: the next click starts another.
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert!(!t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(dashed(&t, &cx), 1);
        assert_eq!(click(&mut t, &cx, 130.0, 170.0), vec![add(130.0, 170.0, false, None)]);
        // Points mode never joins.
        let (d, s) = doc(FreeformMode::Points);
        let mut cx = crate::testutil::cx(&d, &s, &p);
        cx.freeform_point = Some(0);
        let mut t = GradientTool::default();
        click(&mut t, &cx, 120.0, 120.0);
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false, None)]);
        assert!(!t.claims_key(&cx, ToolKey::Escape));
    }

    /// Moving the pointer out of the object and back ends Lines mode's line: the next click on
    /// the object starts another. Moves inside the object, also over other art on top of it, keep
    /// the line open.
    #[test]
    fn leaving_the_object_ends_the_line() {
        let (mut d, s) = doc(FreeformMode::Lines);
        // Unselected art over the object's lower right corner and past it.
        let (l, top) = (d.layers[0].id, d.alloc_id());
        let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(160.0, 160.0, 230.0, 230.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(top, rect, vectorcraft_doc::Appearance::default_art())).unwrap();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        let add = |x: f64, y: f64, line: bool, from: Option<usize>| {
            let mut params = json!({"at": [x, y], "line": line, "stroke": false, "item": null});
            if let Some(from) = from {
                params["from"] = json!(from);
            }
            Action::Exec("paint.freeform.addPoint".into(), params)
        };
        let dashed = |t: &GradientTool, cx: &ToolContext| t.overlays(cx).iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count();
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false, None)]);
        cx.freeform_point = Some(2);
        // Inside the object, over the other art as well, the line stays open.
        t.pointer(&cx, &ev(PointerKind::Move, 130.0, 130.0));
        t.pointer(&cx, &ev(PointerKind::Move, 180.0, 190.0));
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(click(&mut t, &cx, 150.0, 140.0), vec![add(150.0, 140.0, true, None)]);
        // Out of the object (here still over the other art) and back: the line has ended.
        t.pointer(&cx, &ev(PointerKind::Move, 210.0, 210.0));
        assert!(!t.claims_key(&cx, ToolKey::Escape), "no line is left for Escape to end");
        t.pointer(&cx, &ev(PointerKind::Move, 170.0, 130.0));
        assert_eq!(dashed(&t, &cx), 1, "only the spread ring: no rubber band");
        assert_eq!(click(&mut t, &cx, 170.0, 130.0), vec![add(170.0, 130.0, false, None)]);
        // The next click joins the new line.
        assert_eq!(click(&mut t, &cx, 130.0, 170.0), vec![add(130.0, 170.0, true, None)]);
        // Out past an edge with no other art there ends it too.
        t.pointer(&cx, &ev(PointerKind::Move, 60.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Move, 140.0, 160.0));
        assert_eq!(click(&mut t, &cx, 140.0, 160.0), vec![add(140.0, 160.0, false, None)]);
    }

    /// The object's stroke is part of the object: moving onto it past the filled area keeps the
    /// line open, and moving past the stroke ends it. The same holds on a layer with Preview off.
    #[test]
    fn the_stroke_counts_as_the_object() {
        for preview in [true, false] {
            let (mut d, s) = doc(FreeformMode::Lines);
            let id = s.objects[0];
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().width = 20.0;
            let l = d.layers[0].id;
            if let vectorcraft_doc::NodeKind::Layer { preview: p, .. } = &mut d.node_mut(l).unwrap().kind {
                *p = preview;
            }
            let p = paint();
            let mut cx = cx(&d, &s, &p);
            let mut t = GradientTool::default();
            cx.freeform_point = Some(2);
            // The line starts from the existing point.
            assert!(click(&mut t, &cx, 150.0, 180.0).is_empty());
            t.pointer(&cx, &ev(PointerKind::Move, 206.0, 150.0));
            assert!(t.claims_key(&cx, ToolKey::Escape), "on the stroke the line stays open (Preview {preview})");
            if preview {
                let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [160.0, 150.0], "line": true, "stroke": false, "item": null}));
                assert_eq!(click(&mut t, &cx, 160.0, 150.0), vec![add]);
            }
            t.pointer(&cx, &ev(PointerKind::Move, 230.0, 150.0));
            assert!(!t.claims_key(&cx, ToolKey::Escape), "past the stroke the line has ended (Preview {preview})");
        }
    }

    /// In a clipping mask, the part of the object the mask hides is outside it: moving there ends
    /// the line.
    #[test]
    fn the_part_a_mask_hides_is_off_the_object() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node, NodeKind};
        let (d0, s0) = doc(FreeformMode::Lines);
        let mut obj = d0.node(s0.objects[0]).unwrap().clone();
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let (group, clip, id) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        obj.id = id;
        let mut mask = Node::path(clip, craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 100.0, 160.0, 200.0)), Appearance::default_art());
        mask.set_clipping_path(true);
        d.insert(Some(l), 0, Node::new(group, NodeKind::Group { children: vec![Arc::new(obj), Arc::new(mask)], clip: true })).unwrap();
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(2);
        let mut t = GradientTool::default();
        assert!(click(&mut t, &cx, 150.0, 180.0).is_empty());
        t.pointer(&cx, &ev(PointerKind::Move, 130.0, 150.0));
        assert!(t.claims_key(&cx, ToolKey::Escape), "inside the mask the line stays open");
        t.pointer(&cx, &ev(PointerKind::Move, 185.0, 150.0));
        assert!(!t.claims_key(&cx, ToolKey::Escape), "where the mask hides the object the line has ended");
    }

    /// Container effects move both the clipping region and its art, including on an ancestor.
    #[test]
    fn transformed_clip_art_keeps_the_line_open() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Effect, Node, NodeKind};
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        for ancestor in [false, true] {
            let (mut d, s) = doc(FreeformMode::Lines);
            let obj = d.remove(s.objects[0]).unwrap();
            let mask =
                Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 100.0, 160.0, 200.0)), Appearance::default_art());
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), obj], clip: true });
            if ancestor {
                group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
            }
            let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 100}), visible: true };
            group.appearance.effects.push(effect);
            let group_id = group.id;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            let p = paint();
            let cx = cx(&d, &s, &p);
            let mut lines = Lines { open: true, ..Default::default() };
            hover(&cx, &mut lines, Point::new(230.0, 150.0));
            assert!(lines.open, "painted art keeps the line open (ancestor {ancestor})");
            hover(&cx, &mut lines, Point::new(285.0, 150.0));
            assert!(!lines.open, "the moved mask still clips the art");
            lines.open = true;
            hover(&cx, &mut lines, Point::new(130.0, 150.0));
            assert!(!lines.open, "the original placement no longer paints art");
            let n = d.node_mut(group_id).unwrap();
            n.appearance.effects[0].visible = false;
            let cx = crate::testutil::cx(&d, &s, &p);
            lines.open = true;
            hover(&cx, &mut lines, Point::new(230.0, 150.0));
            assert!(!lines.open, "hidden effects do not move the art");
            lines.open = true;
            hover(&cx, &mut lines, Point::new(130.0, 150.0));
            assert!(lines.open, "without the effect the original art counts");
        }
    }

    /// Moving into a text counter closes a line, even though the text frame contains it.
    #[test]
    fn review_group_text_mask_counter_ends_the_line() {
        use std::sync::Arc;
        use vectorcraft_doc::{CharStyle, Node, NodeKind, TextObject};
        let (mut d, s) = doc(FreeformMode::Lines);
        let id = s.objects[0];
        let obj = d.remove(id).unwrap();
        let text = TextObject::point(Point::new(105.0, 195.0), "O", CharStyle { size: 100.0, ..Default::default() });
        let mut text_node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        if let NodeKind::Text(t) = &mut text_node.kind {
            t.cached_bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ink_bounds();
        }
        let (bp, rule) = vectorcraft_effects::clip_outline(&text_node).unwrap();
        let mid = bp.bounding_box().center();
        let ring = (100..200).map(|x| Point::new(f64::from(x), mid.y)).find(|p| craft_geom::hit::fill_contains(&bp, rule, *p)).unwrap();
        assert!(!craft_geom::hit::fill_contains(&bp, rule, mid));
        let rect = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0)), Default::default());
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(text_node), Arc::new(rect)]);
        mask.extras_mut().clip_intersect = true;
        let mask_id = mask.id;
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), obj], clip: true });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, group).unwrap();
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(2);
        let mut lines = Lines { open: true, ..Default::default() };
        hover(&cx, &mut lines, ring);
        assert!(lines.open, "visible glyph keeps the line open");
        hover(&cx, &mut lines, mid);
        assert!(!lines.open, "the counter ends the line");
        lines.open = true;
        hover(&cx, &mut lines, Point::new(250.0, 250.0));
        assert!(!lines.open, "outside the mask ends it too");
        d.node_mut(mask_id).unwrap().children_mut().unwrap().clear();
        let cx = crate::testutil::cx(&d, &s, &p);
        lines.open = true;
        hover(&cx, &mut lines, ring);
        assert!(!lines.open, "a mask without any region ends the line");
    }

    /// Outline view, a layer with Preview off and Object Selection by Path Only don't shrink the
    /// object to its path: a line started from a point stays open over the object's fill.
    #[test]
    fn the_fill_counts_in_outline_view_and_with_path_only_selection() {
        let (mut d, s) = doc(FreeformMode::Lines);
        let l = d.layers[0].id;
        if let vectorcraft_doc::NodeKind::Layer { preview, .. } = &mut d.node_mut(l).unwrap().kind {
            *preview = false;
        }
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        (cx.outline, cx.path_only, cx.type_path_only) = (true, true, true);
        cx.freeform_point = Some(2);
        let mut t = GradientTool::default();
        assert!(click(&mut t, &cx, 150.0, 180.0).is_empty());
        t.pointer(&cx, &ev(PointerKind::Move, 140.0, 150.0));
        assert!(t.claims_key(&cx, ToolKey::Escape), "over the fill the line stays open");
        t.pointer(&cx, &ev(PointerKind::Move, 240.0, 150.0));
        assert!(!t.claims_key(&cx, ToolKey::Escape), "off the object the line has ended");
    }

    /// A dropped click adds no point and leaves the line being drawn open: the next click still
    /// joins it. A dropped drag of a point is canceled as by Escape.
    #[test]
    fn a_dropped_click_keeps_the_line_open() {
        let (d, s) = doc(FreeformMode::Lines);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        let mut t = GradientTool::default();
        let add = |x: f64, y: f64, line: bool, from: Option<usize>| {
            let mut params = json!({"at": [x, y], "line": line, "stroke": false, "item": null});
            if let Some(from) = from {
                params["from"] = json!(from);
            }
            Action::Exec("paint.freeform.addPoint".into(), params)
        };
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false, None)]);
        cx.freeform_point = Some(2);
        assert!(t.claims_key(&cx, ToolKey::Escape));
        // The engine sends the release after the drop.
        t.pointer(&cx, &ev(PointerKind::Down, 170.0, 160.0));
        assert!(t.drop_press(&cx).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 160.0)).is_empty(), "the dropped click adds no point");
        assert!(t.claims_key(&cx, ToolKey::Escape), "the line stays open");
        assert_eq!(click(&mut t, &cx, 160.0, 140.0), vec![add(160.0, 140.0, true, None)]);
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 121.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[0], select(Some(0)), "the drag selects the point the press would have joined");
        assert_eq!(a[1], Action::Begin("Gradient".into()));
        assert_eq!(t.drop_press(&cx), vec![Action::Cancel]);
        assert!(!t.busy());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 130.0, 140.0)).is_empty());
    }

    #[test]
    fn a_point_dragged_out_of_the_object_is_removed() {
        let (d, s) = doc(FreeformMode::Points);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(0);
        let mut t = GradientTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0));
        assert_eq!(a[1], Action::Preview("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false, "item": null})));
        assert_eq!(t.cursor(&cx, Point::new(60.0, 60.0), Default::default()), Cursor::RemoveStop);
        // Back inside it moves again.
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 110.0, 110.0));
        assert_eq!(a[0], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [110.0, 110.0], "stroke": false, "item": null})));
        // Released there it is selected again (the removal previewed on the way deselected it).
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 110.0, 110.0)), vec![Action::Commit, select(Some(0))]);
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 60.0, 60.0)), vec![Action::Commit]);
        // Escape mid-drag restores the point and its selection.
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0));
        assert_eq!(t.key(&cx, ToolKey::Escape, Default::default()), vec![Action::Cancel, select(Some(0))]);
        // Also after the drag came back inside.
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 110.0, 110.0));
        assert_eq!(t.key(&cx, ToolKey::Escape, Default::default()), vec![Action::Cancel, select(Some(0))]);
    }

    /// A 100 by 100 point compound shape with a `width` by 20 point hole at its center.
    fn compound_shape_with_cutout(mode: FreeformMode, width: f64) -> (Document, Selection) {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node, ShapeMode};

        let (mut doc, mut selection) = doc(mode);
        let outer = doc.remove(selection.objects[0]).unwrap();
        let hole = craft_geom::shapes::rectangle(craft_geom::Rect::new(150.0 - width / 2.0, 140.0, 150.0 + width / 2.0, 160.0));
        let mut cutout = Node::path(doc.alloc_id(), hole, Appearance::default_art());
        cutout.extras_mut().shape_mode = ShapeMode::Subtract;
        let id = doc.alloc_id();
        let appearance = outer.appearance.clone();
        let mut compound = Node::group(id, vec![outer, Arc::new(cutout)]);
        compound.extras_mut().compound_shape = true;
        compound.appearance = appearance;
        doc.insert(Some(doc.layers[0].id), 0, compound).unwrap();
        selection.set([id]);
        (doc, selection)
    }

    #[test]
    fn dragging_a_freeform_point_into_a_compound_shape_cutout_removes_it() {
        let (doc, selection) = compound_shape_with_cutout(FreeformMode::Points, 20.0);
        let defaults = paint();
        let mut cx = cx(&doc, &selection, &defaults);
        cx.freeform_point = Some(0);
        let mut tool = GradientTool::default();
        tool.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
        let cutout = tool.pointer(&cx, &ev(PointerKind::Drag, 150.0, 150.0));
        assert_eq!(cutout[1], Action::Preview("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false, "item": null})));
        assert_eq!(tool.cursor(&cx, Point::new(150.0, 150.0), Default::default()), Cursor::RemoveStop);

        let painted = tool.pointer(&cx, &ev(PointerKind::Drag, 170.0, 150.0));
        assert_eq!(
            painted[0],
            Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [170.0, 150.0], "stroke": false, "item": null}))
        );
        assert_eq!(tool.pointer(&cx, &ev(PointerKind::Up, 170.0, 150.0)), vec![Action::Commit, select(Some(0))]);
    }

    #[test]
    fn moving_the_pointer_into_a_compound_shape_cutout_ends_the_freeform_line() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let (doc, selection) = compound_shape_with_cutout(FreeformMode::Lines, 20.0);
        let defaults = paint();
        let mut cx = cx(&doc, &selection, &defaults);
        cx.freeform_point = Some(0);
        let mut tool = GradientTool::default();
        assert!(click(&mut tool, &cx, 120.0, 120.0).is_empty());
        tool.pointer(&cx, &ev(PointerKind::Move, 170.0, 150.0));
        assert!(tool.claims_key(&cx, ToolKey::Escape), "the painted area keeps the line open");
        tool.pointer(&cx, &ev(PointerKind::Move, 150.0, 150.0));
        assert!(!tool.claims_key(&cx, ToolKey::Escape), "the cutout ends the line");
    }

    #[test]
    fn freeform_line_ends_inside_a_cutout_narrower_than_the_selection_tolerance() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        for (width, x) in [(4.0, 150.0), (20.0, 141.0)] {
            let (doc, selection) = compound_shape_with_cutout(FreeformMode::Lines, width);
            let defaults = paint();
            let mut cx = cx(&doc, &selection, &defaults);
            cx.selection_tolerance = 5.0;
            cx.freeform_point = Some(0);
            let mut tool = GradientTool::default();
            assert!(click(&mut tool, &cx, 120.0, 120.0).is_empty());
            tool.pointer(&cx, &ev(PointerKind::Move, 149.0 - width / 2.0, 150.0));
            assert!(tool.claims_key(&cx, ToolKey::Escape), "the filled side of the edge keeps the line open");
            tool.pointer(&cx, &ev(PointerKind::Move, x, 150.0));
            assert!(!tool.claims_key(&cx, ToolKey::Escape), "the cutout ends the line within the tolerance of its edges");
        }
    }

    #[test]
    fn freeform_line_ends_inside_a_cutout_of_an_isolated_compound_shape() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let (doc, selection) = compound_shape_with_cutout(FreeformMode::Lines, 20.0);
        let defaults = paint();
        let mut cx = cx(&doc, &selection, &defaults);
        cx.isolation = Some(selection.objects[0]);
        cx.freeform_point = Some(0);
        let mut tool = GradientTool::default();
        assert!(click(&mut tool, &cx, 120.0, 120.0).is_empty());
        tool.pointer(&cx, &ev(PointerKind::Move, 170.0, 150.0));
        assert!(tool.claims_key(&cx, ToolKey::Escape), "the painted area keeps the line open");
        tool.pointer(&cx, &ev(PointerKind::Move, 150.0, 150.0));
        assert!(!tool.claims_key(&cx, ToolKey::Escape), "the cutout ends the line");
    }

    #[test]
    fn freeform_line_ends_inside_a_cutout_when_a_compound_member_is_isolated() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        let (doc, selection) = compound_shape_with_cutout(FreeformMode::Lines, 20.0);
        let member = doc.node(selection.objects[0]).and_then(|n| n.children()).and_then(|c| c.first()).map(|c| c.id);
        assert!(member.is_some());
        let defaults = paint();
        let mut cx = cx(&doc, &selection, &defaults);
        cx.isolation = member;
        cx.freeform_point = Some(0);
        let mut tool = GradientTool::default();
        assert!(click(&mut tool, &cx, 120.0, 120.0).is_empty());
        tool.pointer(&cx, &ev(PointerKind::Move, 170.0, 150.0));
        assert!(tool.claims_key(&cx, ToolKey::Escape), "the painted area keeps the line open");
        tool.pointer(&cx, &ev(PointerKind::Move, 150.0, 150.0));
        assert!(!tool.claims_key(&cx, ToolKey::Escape), "the cutout ends the line");
    }

    /// Frame points use the selected paint geometry for removal and restore selection on return.
    #[test]
    fn type_path_review_freeform_drag_out_uses_frame_geometry() {
        use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
        for on_path in [false, true] {
            let (mut d, mut s) = doc(FreeformMode::Points);
            let id = *s.objects.first().unwrap();
            let node = d.node_mut(id).unwrap();
            let frame = node.path_data().unwrap().clone();
            let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
            text.kind = if on_path { TextKind::OnPath { path: frame, start: 0.0, end: None } } else { TextKind::Area { frame } };
            text.type_path_paint = Some(Box::new((*node.appearance).clone()));
            node.kind = NodeKind::Text(Box::new(text));
            node.appearance = Default::default();
            s.set_type_paths([id]);
            let p = paint();
            let mut cx = cx(&d, &s, &p);
            cx.freeform_point = Some(0);
            assert!(on_object(&cx, id, Point::new(150.0, 150.0)), "empty type still has its frame interior");
            assert!(!on_object(&cx, id, Point::new(60.0, 60.0)));
            let mut t = GradientTool::default();
            t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0));
            let outside = t.pointer(&cx, &ev(PointerKind::Drag, 60.0, 60.0));
            assert!(outside.contains(&Action::Preview(
                "paint.freeform.deletePoint".into(),
                json!({"index": 0, "stroke": false, "typePath": id.0, "item": null})
            )));
            assert_eq!(t.cursor(&cx, Point::new(60.0, 60.0), Default::default()), Cursor::RemoveStop);
            let inside = t.pointer(&cx, &ev(PointerKind::Drag, 140.0, 140.0));
            assert!(inside.contains(&Action::Preview(
                "paint.freeform.setPoint".into(),
                json!({"index": 0, "at": [140.0, 140.0], "stroke": false, "typePath": id.0, "item": null})
            )));
            assert_eq!(
                t.pointer(&cx, &ev(PointerKind::Up, 140.0, 140.0)),
                vec![Action::Commit, Action::Exec("paint.freeform.selectPoint".into(), json!({"index": 0, "typePath": id.0, "item": null}))]
            );
        }
    }

    /// Stroke paint keeps dragged frame points, including an open type path, until they leave the stroke.
    #[test]
    fn review6_frame_freeform_gesture_targets_owner_and_stroke() {
        for open in [false, true] {
            let (mut d, mut selection) = doc(FreeformMode::Points);
            let id = selection.objects[0];
            let node = d.node_mut(id).unwrap();
            let mut frame = node.path_data().unwrap().clone();
            if open {
                frame.subpaths[0].closed = false;
            }
            let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "", vectorcraft_doc::CharStyle::default());
            text.kind = vectorcraft_doc::TextKind::OnPath { path: frame, start: 0.0, end: None };
            let mut ap = (*node.appearance).clone();
            ap.set_stroke(Paint::solid(Color::BLACK));
            ap.stroke_mut().unwrap().width = 30.0;
            text.type_path_paint = Some(Box::new(ap));
            node.kind = vectorcraft_doc::NodeKind::Text(Box::new(text));
            selection.set_type_paths([id]);
            let paint = paint();
            let cx = cx(&d, &selection, &paint);
            let a = Annotator::of(&cx).unwrap();
            let (_, mut g) = press(&cx, &a, &Lines::default(), Point::new(120.0, 120.0));
            let actions = drag(&cx, &mut g, Point::new(150.0, 95.0));
            assert!(!g.out, "painted stroke retains a point outside the fill");
            assert!(actions.iter().any(|a| matches!(a, Action::Preview(cmd,p) if cmd == "paint.freeform.setPoint" && p["typePath"] == id.0)));
            drag(&cx, &mut g, Point::new(150.0, 50.0));
            assert!(g.out);
        }
    }

    #[test]
    fn the_spread_ring_drags_the_spread() {
        let (d, s) = doc(FreeformMode::Points);
        let p = paint();
        let mut cx = cx(&d, &s, &p);
        cx.freeform_point = Some(2);
        let mut t = GradientTool::default();
        // Spread 0.2 of half the 100 pt box: a 10 pt ring around (150, 180), its handle on it.
        assert_eq!(t.cursor(&cx, Point::new(150.0, 170.0), Default::default()), Cursor::ResizeH);
        assert!(t.overlays(&cx).contains(&Overlay::Handle { p: Point::new(166.0, 180.0), color: LINE }), "at least 16 px out");
        // In a view turned 90° the handle shows below the point and drags up and down on screen.
        let mut turned = crate::testutil::cx(&d, &s, &p);
        turned.freeform_point = Some(2);
        turned.screen = turned_view(90.0);
        assert_eq!(t.cursor(&turned, Point::new(166.0, 180.0), Default::default()), Cursor::ResizeV);
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 160.0, 180.0)).is_empty());
        let spread = |a: &[Action]| match a.last() {
            Some(Action::Preview(c, v)) if c == "paint.freeform.setPoint" && v["index"] == 2 => (v["spread"].as_f64().unwrap() * 1e4).round() / 1e4,
            a => panic!("{a:?}"),
        };
        assert_eq!(spread(&t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 180.0))), 0.4);
        // Dragged in, it shrinks with the pointer's distance.
        assert_eq!(spread(&t.pointer(&cx, &ev(PointerKind::Drag, 145.0, 180.0))), 0.1);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 145.0, 180.0)), vec![Action::Commit]);
        // Grabbed by the handle (16 px out), it reaches no spread before the pointer reaches the point.
        t.pointer(&cx, &ev(PointerKind::Down, 166.0, 180.0));
        assert_eq!(spread(&t.pointer(&cx, &ev(PointerKind::Drag, 152.0, 180.0))), 0.0);
        t.pointer(&cx, &ev(PointerKind::Up, 152.0, 180.0));
        // The handle of a point without spread drags one out.
        let mut d0 = d.clone();
        let n = d0.node_mut(s.objects[0]).unwrap();
        let Paint::Gradient(mut g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        g.freeform.as_mut().unwrap().points[2].spread = 0.0;
        n.appearance.set_fill(Paint::Gradient(g));
        let mut cx = crate::testutil::cx(&d0, &s, &p);
        cx.freeform_point = Some(2);
        t.pointer(&cx, &ev(PointerKind::Down, 166.0, 180.0));
        assert_eq!(spread(&t.pointer(&cx, &ev(PointerKind::Drag, 176.0, 180.0))), 0.2);
    }

    #[test]
    fn double_clicking_a_point_opens_its_popover() {
        let (d, s) = doc(FreeformMode::Points);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let a = GradientTool::default().pointer(&cx, &ev(PointerKind::DoubleClick, 181.0, 119.0));
        assert_eq!(a, vec![select(Some(1)), Action::Dialog("gradientStop".into(), json!({"index": 1, "x": 180.0, "y": 120.0}))]);
        assert!(GradientTool::default().pointer(&cx, &ev(PointerKind::DoubleClick, 140.0, 150.0)).is_empty());
    }

    /// Delete binds a displayed frame point to that frame and row; no mark claims no key.
    #[test]
    fn review11_delete_targets_displayed_frame() {
        let (mut d, mut selection) = doc(FreeformMode::Points);
        let id = selection.objects[0];
        let node = d.node_mut(id).unwrap();
        let frame = node.path_data().unwrap().clone();
        let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "", vectorcraft_doc::CharStyle::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame };
        text.type_path_paint = Some(Box::new((*node.appearance).clone()));
        node.kind = vectorcraft_doc::NodeKind::Text(Box::new(text));
        selection.set_type_paths([id]);
        let p = paint();
        let mut cx = cx(&d, &selection, &p);
        let a = Annotator::of(&cx).unwrap();
        let mut lines = Lines::default();
        assert!(key(&cx, &a, &mut lines, ToolKey::Delete).is_empty());
        cx.freeform_point = Some(0);
        for k in [ToolKey::Delete, ToolKey::Backspace] {
            assert_eq!(
                key(&cx, &a, &mut lines, k),
                vec![Action::Exec("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false, "typePath": id.0, "item": null}))]
            );
        }
    }
}
