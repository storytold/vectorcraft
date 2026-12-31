//! The Repeater tool and a selected Repeater's on-canvas handles.
//!
//! The Repeater tool (not in the toolbar: `object.repeater.tool` and the Repeater panel choose it)
//! makes a Repeater from the selection: with the shapes to repeat selected, a click on a path,
//! compound path, text object or image runs `object.repeater.make` with that object as the boundary, then goes back to
//! the tool before. Esc or Enter goes back without making one.
//!
//! [`RepeaterHandles`] are the controls the Selection tool shows on a single selected Repeater:
//! one in the gap between the center cell and its neighbor down and across sets the spacing, one on
//! the center cell's neighbor below sets Shift X and one on its neighbor to the right sets
//! Shift Y. A drag previews `object.repeater.options` and commits as one undo step. With Shift held,
//! the spacing control changes both spacings by the same distance, each down to its own shortest
//! step. The controls are not shown with Fixed Tile Count on, where the steps follow the
//! boundary's size.
use std::{cell::RefCell, sync::Arc};

use craft_geom::{BezPath, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::repeater::{MAX_REPEATER_SHIFT, RepeaterGeometry, RepeaterGrid};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, RepeatKind, RepeatSpec, Selection};

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The Repeater tool's id.
pub const ID: &str = "repeater";

/// How near (screen points) a press must come to a handle to take it.
pub const REACH: f64 = 8.0;

/// The shortest step from one cell to the next a spacing drag leaves, in points.
const MIN_STEP: f64 = 0.01;

/// A control of [`RepeaterHandles`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeaterPart {
    /// In the gap after the center cell: the spacing across and down.
    Spacing,
    /// On the center cell's neighbor below: how far every other row moves across.
    ShiftX,
    /// On the center cell's neighbor to the right: how far every other column moves down.
    ShiftY,
}

/// The controls of a selected Repeater, in document space.
#[derive(Clone, Debug)]
pub struct RepeaterHandles {
    pub id: NodeId,
    /// The grid dimensions, spacing and shift percentages at the time the handles were measured.
    extent: Vec2,
    space: Vec2,
    shift: Vec2,
    step: Vec2,
    /// Grid coordinates to the document.
    frame: craft_geom::Affine,
    pub spacing_at: Point,
    pub shift_x_at: Point,
    pub shift_y_at: Point,
    separate_shifts: bool,
}

impl RepeaterHandles {
    /// The controls of a single editable Repeater selected whole, with valid options and a
    /// boundary that has an area, and Fixed Tile Count off.
    pub fn of(doc: &Document, selection: &Selection) -> Option<Self> {
        Self::with_drag(doc, selection, None)
    }

    /// Whether the selection is a Repeater that gets controls. This leaves out the boundary's
    /// measurement, which [`Self::of`] adds.
    pub fn offered(doc: &Document, selection: &Selection) -> bool {
        Self::selected(doc, selection).is_some()
    }

    /// The single editable grid Repeater selected whole, with valid options and Fixed Tile Count off.
    fn selected<'a>(doc: &'a Document, selection: &Selection) -> Option<(NodeId, &'a RepeatSpec, &'a RepeaterGrid)> {
        let [id] = selection.objects.as_slice() else { return None };
        if !selection.anchors.is_empty() || !selection.segments.is_empty() {
            return None;
        }
        let n = doc.node(*id)?;
        let NodeKind::Repeat(spec) = &n.kind else { return None };
        let RepeatKind::Repeater(grid) = &spec.kind else { return None };
        let shown = grid.geometry == RepeaterGeometry::Grid && grid.valid() && !grid.fixed_tile_count && doc.is_editable(*id);
        shown.then_some((*id, spec, grid))
    }

    /// The current controls, keeping their press-time separation during a shift drag.
    pub fn with_drag(doc: &Document, selection: &Selection, drag: Option<&RepeaterDrag>) -> Option<Self> {
        let (id, spec, grid) = Self::selected(doc, selection)?;
        let frame = spec.repeater_frame()?;
        let step = grid.step();
        let mut shift_x = Point::new(grid.shift_x / 100.0 * step.x, step.y);
        let mut shift_y = Point::new(step.x, grid.shift_y / 100.0 * step.y);
        let separate_shifts = drag
            .filter(|d| d.handles.id == id && matches!(d.part, RepeaterPart::ShiftX | RepeaterPart::ShiftY))
            .map_or_else(|| (frame * shift_x).distance(frame * shift_y) < 1e-9, |d| d.handles.separate_shifts);
        if separate_shifts {
            shift_x.x -= step.x / 4.0;
            shift_y.y -= step.y / 4.0;
        }
        let h = Self {
            id,
            extent: Vec2::new(grid.extent_w, grid.extent_h),
            space: Vec2::new(grid.space_x, grid.space_y),
            shift: Vec2::new(grid.shift_x, grid.shift_y),
            step,
            frame,
            spacing_at: frame * Point::new(step.x / 2.0, step.y / 2.0),
            shift_x_at: frame * shift_x,
            shift_y_at: frame * shift_y,
            separate_shifts,
        };
        h.parts().iter().all(|(_, p)| finite(*p)).then_some(h)
    }

    /// Every control with where it is.
    pub fn parts(&self) -> [(RepeaterPart, Point); 3] {
        [(RepeaterPart::Spacing, self.spacing_at), (RepeaterPart::ShiftX, self.shift_x_at), (RepeaterPart::ShiftY, self.shift_y_at)]
    }

    /// The control under `p` (the nearest within reach), unless a bounding-box handle or a shown
    /// center point is there.
    fn hit(cx: &ToolContext, p: Point) -> Option<(Self, RepeaterPart)> {
        if !cx.show_bbox || !finite(p) {
            return None;
        }
        let h = Self::of(cx.doc, cx.selection)?;
        let reach = cx.tol(REACH);
        let (part, _) =
            h.parts().into_iter().map(|(part, q)| (part, q.distance(p))).filter(|(_, d)| *d <= reach).min_by(|a, b| a.1.total_cmp(&b.1))?;
        // A shown center point (Attributes › Show Center) keeps its press: it moves the Repeater.
        (!crate::select::bbox_handle_at(cx, p) && crate::select::hit_center(cx, p, cx.point_tol()).is_none()).then_some((h, part))
    }

    /// The options that dragging `part` by `d` (document points) from the press gives.
    pub fn options(&self, part: RepeaterPart, d: Vec2) -> Value {
        let g = self.along_grid(d);
        let step = self.step;
        let id = [self.id.0];
        match part {
            RepeaterPart::Spacing => self.spacing_options(g, hundredths),
            RepeaterPart::ShiftX => {
                json!({ "ids": id, "shiftX": hundredths((self.shift.x + g.x / step.x * 100.0).clamp(-MAX_REPEATER_SHIFT, MAX_REPEATER_SHIFT)) })
            }
            RepeaterPart::ShiftY => {
                json!({ "ids": id, "shiftY": hundredths((self.shift.y + g.y / step.y * 100.0).clamp(-MAX_REPEATER_SHIFT, MAX_REPEATER_SHIFT)) })
            }
        }
    }

    /// The options a drag of the spacing handle by `d` (document points) gives with Shift held: both
    /// spacings change by the same distance, twice the move along the grid axis the drag moved further
    /// along (across in a tie), rounded to 0.01 pt. Each axis still stops at its own shortest step.
    fn even_spacing_options(&self, d: Vec2) -> Value {
        let g = self.along_grid(d);
        let by = if g.x.abs() >= g.y.abs() { g.x } else { g.y };
        // Rounding each spacing to 0.01 pt could change the two by different distances.
        self.spacing_options(Vec2::new(by, by), |sum| sum)
    }

    /// `d` (document points) measured along the grid's own axes; zero when that is not finite.
    fn along_grid(&self, d: Vec2) -> Vec2 {
        let g = self.frame.inverse() * Point::new(d.x, d.y) - self.frame.inverse() * Point::ZERO;
        if finite(Point::new(g.x, g.y)) { g } else { Vec2::ZERO }
    }

    /// The spacings that moving the spacing handle by `g`, measured along the grid's own axes, gives:
    /// the change is rounded to 0.01 pt, and `round` gives the spacing to use for each sum, which it
    /// may return as it is. The handle sits halfway across the gap, so each spacing changes by twice
    /// the move. Both spacings stay when either change is past what an `f64` holds.
    fn spacing_options(&self, g: Vec2, round: fn(f64) -> f64) -> Value {
        let change = Vec2::new(hundredths(2.0 * g.x), hundredths(2.0 * g.y));
        let change = if change.x.is_finite() && change.y.is_finite() { change } else { Vec2::ZERO };
        let spacing = |space: f64, extent: f64, adjustment: f64| {
            // An axis the drag does not move keeps its spacing unrounded.
            if adjustment == 0.0 {
                return space;
            }
            let rounded = round(space + adjustment);
            let value = if extent + rounded < MIN_STEP { rounded.max((MIN_STEP - extent).next_up()) } else { rounded };
            let step = extent + value;
            if value.is_finite() && step.is_finite() && step >= MIN_STEP { value } else { space }
        };
        let x = spacing(self.space.x, self.extent.x, change.x);
        let y = spacing(self.space.y, self.extent.y, change.y);
        json!({ "ids": [self.id.0], "spaceX": x, "spaceY": y })
    }
}

/// `v` rounded to the nearest 0.01.
fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

/// The cursor over a Repeater's control at `p`, if one is there.
pub fn cursor(cx: &ToolContext, p: Point) -> Option<Cursor> {
    RepeaterHandles::hit(cx, p).map(|_| Cursor::Move)
}

/// A drag of one of a Repeater's controls.
#[derive(Clone, Debug)]
pub struct RepeaterDrag {
    handles: RepeaterHandles,
    part: RepeaterPart,
    start: Point,
    from: Value,
    last: Option<Value>,
}

impl RepeaterDrag {
    pub fn hit(cx: &ToolContext, p: Point, mods: Mods) -> Option<Self> {
        if mods.cmd || mods.ctrl || mods.alt {
            return None;
        }
        let (handles, part) = RepeaterHandles::hit(cx, p)?;
        let from = handles.options(part, Vec2::ZERO);
        Some(Self { handles, part, start: p, from, last: None })
    }

    /// Whether the drag has changed the Repeater (and so previews it).
    pub fn adjusting(&self) -> bool {
        self.last.is_some()
    }

    pub fn part(&self) -> RepeaterPart {
        self.part
    }

    /// Preview the options the pointer at `p` gives, when they change; the first change opens
    /// the undo step. With Shift held in `mods`, the spacing handle changes both spacings by the
    /// same distance, each down to its own shortest step; Shift is read on each call and the other handles ignore it.
    pub fn drag(&mut self, p: Point, mods: Mods) -> Vec<Action> {
        if !finite(p) {
            return vec![];
        }
        let d = p - self.start;
        let v =
            if mods.shift && self.part == RepeaterPart::Spacing { self.handles.even_spacing_options(d) } else { self.handles.options(self.part, d) };
        if self.last.as_ref().unwrap_or(&self.from) == &v {
            return vec![];
        }
        let mut out = vec![];
        if self.last.is_none() {
            out.push(Action::Begin("Repeater Options".into()));
        }
        out.push(Action::Preview("object.repeater.options".into(), v.clone()));
        self.last = Some(v);
        out
    }

    /// Commit the drag; one that ends where it began leaves no undo step.
    pub fn finish(self) -> Vec<Action> {
        match self.last {
            Some(v) if v == self.from => vec![Action::Cancel],
            Some(_) => vec![Action::Commit],
            None => vec![],
        }
    }

    pub fn cancel(self) -> Vec<Action> {
        if self.last.is_some() { vec![Action::Cancel] } else { vec![] }
    }
}

// ---------- the tool ----------

#[cfg(test)]
thread_local! {
    static BOUNDARY_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn boundary_rule(n: &Node) -> Option<craft_geom::FillRule> {
    match n.kind {
        NodeKind::Path { rule, guide: false, .. } | NodeKind::Compound { rule, .. } => Some(rule),
        NodeKind::Text(_) | NodeKind::Image(_) => Some(craft_geom::FillRule::NonZero),
        _ => None,
    }
}

/// The outline of an eligible boundary of `doc`: a path's or compound path's own, the letters of type, or an
/// image's frame.
fn outline(doc: &Document, n: &Node, rule: craft_geom::FillRule) -> Option<BezPath> {
    let bounds = n.geometric_bounds()?;
    if !bounds.is_finite() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let path = match n.kind {
        NodeKind::Text(_) => vectorcraft_effects::outline_clip_glyphs(n, Some(&doc.inline_bounds()))?.stroke_path()?,
        NodeKind::Image(_) => n.image_frame()?,
        _ => n.stroke_path()?,
    };
    #[cfg(test)]
    BOUNDARY_VALIDATIONS.with(|n| n.set(n.get() + 1));
    vectorcraft_doc::repeater::boundary_has_area(&path, rule).then_some(path)
}

struct BoundaryOutline {
    node: Arc<Node>,
    /// The generation of the fonts that letters were outlined in.
    fonts: u64,
    path: Option<BezPath>,
}

/// The Repeater tool (not in the toolbar).
#[derive(Default)]
pub struct RepeaterTool {
    /// The tool to go back to.
    prev: Option<String>,
    /// The boundary a click at the pointer would pick.
    hover: Option<NodeId>,
    /// The last boundary candidate's validation and outline, including a refused candidate.
    boundary: RefCell<Option<BoundaryOutline>>,
    /// Where the press went down.
    down: Option<Point>,
    dragged: bool,
}

impl RepeaterTool {
    /// The object a click at `p` makes the boundary: the top object there, when it is a path,
    /// compound path, text object or image that is not selected and something else is.
    fn boundary_at(&self, cx: &ToolContext, p: Point) -> Option<NodeId> {
        if cx.selection.objects.is_empty() {
            return None;
        }
        let h = vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options())?;
        let top = h.top_object(cx.isolation);
        self.with_boundary(cx, top, |_| top)
    }

    fn with_boundary<T>(&self, cx: &ToolContext, id: NodeId, use_path: impl FnOnce(&BezPath) -> T) -> Option<T> {
        if cx.selection.objects.is_empty() || cx.selection.objects.contains(&id) {
            return None;
        }
        let node = cx.doc.node_arc(id)?;
        let rule = boundary_rule(node)?;
        if !cx.doc.is_editable(id) {
            return None;
        }
        let mut cached = self.boundary.borrow_mut();
        let fonts = vectorcraft_text::FontDb::global().generation();
        if cached.as_ref().is_none_or(|old| old.fonts != fonts || !Arc::ptr_eq(&old.node, node)) {
            *cached = Some(BoundaryOutline { node: Arc::clone(node), fonts, path: outline(cx.doc, node, rule) });
        }
        cached.as_ref()?.path.as_ref().map(use_path)
    }

    fn back(&self) -> Action {
        Action::SwitchTool(self.prev.clone().unwrap_or_else(|| "selection".into()))
    }
}

impl Tool for RepeaterTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Move | PointerKind::Drag => {
                self.dragged |= self.down.is_some_and(|start| start.distance(p) >= cx.tol(3.0));
                self.hover = if ev.kind == PointerKind::Move && self.down.is_none() { self.boundary_at(cx, p) } else { None };
                vec![]
            }
            PointerKind::Down => {
                self.down = Some(p);
                self.dragged = false;
                self.hover = None;
                vec![]
            }
            PointerKind::Up => {
                self.hover = None;
                let Some(start) = self.down.take() else { return vec![] };
                // Only a click picks: a drag that left the press does nothing.
                if self.dragged || start.distance(p) >= cx.tol(3.0) {
                    return vec![];
                }
                let Some(boundary) = self.boundary_at(cx, p) else {
                    return vec![Action::Status("Click a path, compound path, text object or image to fill with the selected shapes".into())];
                };
                *self.boundary.get_mut() = None;
                let mut ids: Vec<u64> = cx.selection.objects.iter().map(|id| id.0).collect();
                ids.push(boundary.0);
                vec![Action::Exec("object.repeater.make".into(), json!({ "ids": ids, "boundary": boundary.0 })), self.back()]
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Escape | ToolKey::Enter => {
                self.down = None;
                self.hover = None;
                *self.boundary.get_mut() = None;
                vec![self.back()]
            }
            _ => vec![],
        }
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Escape | ToolKey::Enter)
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.hover
            .and_then(|id| self.with_boundary(cx, id, BezPath::clone))
            .map(|path| Overlay::Path { path, color: crate::builder::HIGHLIGHT_RED, width: 2.0, dashed: false })
            .into_iter()
            .collect()
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Arrow
    }

    fn options(&self) -> Value {
        json!({ "prev": self.prev })
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        if self.check_option(key, value).is_ok() {
            self.prev = value.as_str().map(str::to_string);
        }
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        if key != "prev" {
            return Err(crate::option_check::unknown(key));
        }
        crate::option_check::string_or_null(key, value)?;
        if value.as_str() == Some(ID) {
            return Err("prev must name another tool".into());
        }
        Ok(())
    }

    fn busy(&self) -> bool {
        self.down.is_some()
    }
}

pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    (id == ID).then(|| Box::new(RepeaterTool::default()) as Box<dyn Tool>)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::Appearance;

    use super::*;
    use crate::testutil::{cx, paint};

    fn eligible_outline(n: &Node) -> Option<BezPath> {
        outline(&Document::new(100.0, 100.0), n, boundary_rule(n)?)
    }

    fn path(d: &mut Document, r: Rect) -> Node {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art())
    }

    fn grid_of(doc: &Document, id: NodeId) -> &RepeaterGrid {
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("repeater") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("grid") };
        grid
    }

    /// A document with a 10 point square and a 100 point boundary, and the Repeater of them
    /// selected with 20 point steps.
    fn with_repeater() -> (Document, Selection, NodeId) {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let (shape, boundary) = (path(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0)), path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0)));
        let mut spec = RepeatSpec::repeater(vec![Arc::new(shape)], Arc::new(boundary));
        if let RepeatKind::Repeater(g) = &mut spec.kind {
            (g.space_x, g.space_y) = (10.0, 10.0);
        }
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::new(id, NodeKind::Repeat(spec))).unwrap();
        let mut s = Selection::default();
        s.set([id]);
        (d, s, id)
    }

    #[test]
    fn review_shift_targets_are_independent() {
        let (mut d, s, id) = with_repeater();
        let NodeKind::Repeat(r) = &mut d.node_mut(id).unwrap().kind else { panic!("repeat") };
        let RepeatKind::Repeater(g) = &mut r.kind else { panic!("grid") };
        g.shift_x = 100.0;
        g.shift_y = 100.0;
        let h = RepeaterHandles::of(&d, &s).unwrap();
        let paint = paint();
        let c = cx(&d, &s, &paint);
        for (p, part) in [(h.shift_x_at, RepeaterPart::ShiftX), (h.shift_y_at, RepeaterPart::ShiftY)] {
            assert_eq!(RepeaterHandles::hit(&c, p).unwrap().1, part);
            assert_eq!(h.options(part, Vec2::ZERO)[if part == RepeaterPart::ShiftX { "shiftX" } else { "shiftY" }], json!(100.0));
        }
    }

    #[test]
    fn review_spacing_rounding_keeps_minimum_pitch() {
        let (mut d, s, id) = with_repeater();
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("repeater") };
        let RepeatKind::Repeater(g) = &mut spec.kind else { panic!("grid") };
        g.extent_w = 10.006;
        let h = RepeaterHandles::of(&d, &s).unwrap();
        for delta in [-100.0, 1.0] {
            let v = h.options(RepeaterPart::Spacing, Vec2::new(delta, 0.0));
            assert!(h.extent.x + v["spaceX"].as_f64().unwrap() >= MIN_STEP);
        }
    }

    #[test]
    fn review_spacing_preserves_idle_axes() {
        let (mut d, s, id) = with_repeater();
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("repeater") };
        let RepeatKind::Repeater(g) = &mut spec.kind else { panic!("grid") };
        g.space_y = 1.234;
        g.space_x = 2.345;
        let h = RepeaterHandles::of(&d, &s).unwrap();
        assert_eq!(h.options(RepeaterPart::Spacing, Vec2::new(1.0, 0.0))["spaceY"], json!(1.234));
        assert_eq!(h.options(RepeaterPart::Spacing, Vec2::new(0.0, 1.0))["spaceX"], json!(2.345));
        assert_ne!(h.options(RepeaterPart::Spacing, Vec2::new(1.0, 1.0))["spaceY"], json!(1.234));
        assert_ne!(h.options(RepeaterPart::Spacing, Vec2::new(1.0, 1.0))["spaceX"], json!(2.345));
        assert_eq!(h.options(RepeaterPart::Spacing, Vec2::new(f64::INFINITY, 0.0))["spaceX"], json!(2.345));
    }

    #[test]
    fn review_self_return_is_rejected_without_losing_previous_tool() {
        let mut tool = RepeaterTool::default();
        tool.set_option("prev", &json!("pen"));
        assert!(tool.check_option("prev", &json!(ID)).is_err());
        tool.set_option("prev", &json!(ID));
        tool.set_option("prev", &json!(4));
        assert_eq!(tool.back(), Action::SwitchTool("pen".into()));
        assert!(tool.check_option("prev", &Value::Null).is_ok());
        tool.set_option("prev", &Value::Null);
        assert_eq!(tool.back(), Action::SwitchTool("selection".into()));
        assert!(tool.check_option("prev", &json!(4)).is_err());
    }

    #[test]
    fn review_flat_boundary_is_not_offered() {
        let (mut d, mut s, _) = with_repeater();
        let layer = d.layers[0].id;
        let source = path(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0));
        s.set([source.id]);
        d.insert(Some(layer), 1, source).unwrap();
        let line = path(&mut d, Rect::new(200.0, 200.0, 250.0, 200.0));
        d.insert(Some(layer), 2, line).unwrap();
        let paint = paint();
        let c = cx(&d, &s, &paint);
        assert!(RepeaterTool::default().boundary_at(&c, Point::new(225.0, 200.0)).is_none());
        let diagonal = Node::path(NodeId(900), shapes::line(Point::new(200.0, 200.0), Point::new(250.0, 250.0)), Appearance::default_art());
        assert!(eligible_outline(&diagonal).is_none());
        assert!(eligible_outline(d.node(s.objects[0]).unwrap()).is_some());
    }

    #[test]
    fn handles_sit_on_the_gap_and_the_neighbor_cells() {
        let (d, s, _) = with_repeater();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        assert_eq!(h.spacing_at, Point::new(60.0, 60.0));
        assert_eq!(h.shift_x_at, Point::new(50.0, 70.0));
        assert_eq!(h.shift_y_at, Point::new(70.0, 50.0));
    }

    #[test]
    fn dragging_the_spacing_handle_keeps_it_under_the_pointer() {
        let (d, s, id) = with_repeater();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        // 5 points right moves the gap's middle by 5: the gap grows by 10.
        assert_eq!(h.options(RepeaterPart::Spacing, Vec2::new(5.0, -2.0)), json!({ "ids": [id.0], "spaceX": 20.0, "spaceY": 6.0 }));
        // Far left, the step stops at the smallest representable allowed pitch.
        let space = h.options(RepeaterPart::Spacing, Vec2::new(-100.0, 0.0))["spaceX"].as_f64().unwrap();
        let pitch = h.extent.x + space;
        assert!(pitch >= MIN_STEP && pitch - MIN_STEP <= h.extent.x.next_up() - h.extent.x);
        // Half a step across is a 50% shift.
        assert_eq!(h.options(RepeaterPart::ShiftX, Vec2::new(10.0, 3.0)), json!({ "ids": [id.0], "shiftX": 50.0 }));
        assert_eq!(h.options(RepeaterPart::ShiftY, Vec2::new(0.0, -20.0)), json!({ "ids": [id.0], "shiftY": -100.0 }));
    }

    #[test]
    fn a_spacing_drag_keeps_the_spacing_of_the_axis_it_does_not_move() {
        let (mut d, s, id) = with_repeater();
        if let Some(NodeKind::Repeat(spec)) = d.node_mut(id).map(|n| &mut n.kind)
            && let RepeatKind::Repeater(g) = &mut spec.kind
        {
            (g.space_x, g.space_y) = (10.5678, 10.5678);
        }
        let h = RepeaterHandles::of(&d, &s).unwrap();
        let options = h.options(RepeaterPart::Spacing, Vec2::new(5.0, 0.0));
        assert_eq!(options["spaceY"], json!(10.5678));
        assert_eq!(options["spaceX"], json!(20.57));
    }

    #[test]
    fn shift_drags_stop_at_both_limits_with_valid_options() {
        let (d, s, id) = with_repeater();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        for limit in [-MAX_REPEATER_SHIFT, MAX_REPEATER_SHIFT] {
            for (part, key) in [(RepeaterPart::ShiftX, "shiftX"), (RepeaterPart::ShiftY, "shiftY")] {
                let options = h.options(part, Vec2::new(limit * 100.0, limit * 100.0));
                let value = options[key].as_f64().unwrap();
                assert_eq!(value, limit, "{part:?} stops at the shift limit");
                let mut grid = grid_of(&d, id).clone();
                match part {
                    RepeaterPart::ShiftX => grid.shift_x = value,
                    RepeaterPart::ShiftY => grid.shift_y = value,
                    RepeaterPart::Spacing => panic!("only shift handles are dragged here"),
                }
                assert!(grid.valid(), "{part:?} leaves valid options");
            }
        }
    }

    #[test]
    fn extreme_spacing_drags_leave_finite_positive_steps() {
        let (d, s, id) = with_repeater();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        for delta in [-f64::MAX, f64::MAX / 4.0, f64::MAX] {
            let options = h.options(RepeaterPart::Spacing, Vec2::new(delta, delta));
            let mut grid = grid_of(&d, id).clone();
            grid.space_x = options["spaceX"].as_f64().unwrap();
            grid.space_y = options["spaceY"].as_f64().unwrap();
            assert!(grid.valid(), "a spacing drag by {delta} leaves valid options");
        }
    }

    #[test]
    fn a_drag_previews_once_per_change_and_commits_one_step() {
        let (d, s, _) = with_repeater();
        let p = paint();
        let c = cx(&d, &s, &p);
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        let mut drag = RepeaterDrag::hit(&c, at, Mods::default()).expect("the spacing handle");
        assert_eq!(drag.part(), RepeaterPart::Spacing);
        assert!(drag.drag(at, Mods::default()).is_empty(), "no change, no preview");
        let first = drag.drag(at + Vec2::new(5.0, 0.0), Mods::default());
        assert_eq!(first.first(), Some(&Action::Begin("Repeater Options".into())));
        assert_eq!(drag.drag(at + Vec2::new(5.0, 0.0), Mods::default()), vec![], "the same options again");
        assert_eq!(drag.clone().finish(), vec![Action::Commit]);
        // Dragged back to the start, the drag leaves no step.
        drag.drag(at, Mods::default());
        assert_eq!(drag.finish(), vec![Action::Cancel]);
    }

    const SHIFT: Mods = Mods { shift: true, cmd: false, ctrl: false, alt: false, space: false };

    /// The spacings the last preview in `actions` sets.
    fn previewed(actions: &[Action]) -> (f64, f64) {
        let Some(Action::Preview(id, v)) = actions.last() else { panic!("a preview: {actions:?}") };
        assert_eq!(id, "object.repeater.options");
        (v["spaceX"].as_f64().unwrap(), v["spaceY"].as_f64().unwrap())
    }

    /// The selected Repeater with the spacings `space` and the grid turned by `angle` degrees.
    fn with_spacing(space: (f64, f64), angle: f64) -> (Document, Selection, NodeId) {
        let (mut d, s, id) = with_repeater();
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.space_x, grid.space_y, grid.angle) = (space.0, space.1, angle);
        (d, s, id)
    }

    #[test]
    fn shift_adds_the_same_distance_to_unequal_spacings() {
        let (d, s, _) = with_spacing((10.0, 4.0), 0.0);
        let p = paint();
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), at, SHIFT).expect("a press with Shift takes the handle");
        // The axis the pointer moved further along sets the change of both, in either direction.
        assert_eq!(previewed(&drag.drag(at + Vec2::new(5.0, -2.0), SHIFT)), (20.0, 14.0));
        assert_eq!(previewed(&drag.drag(at + Vec2::new(1.0, 3.0), SHIFT)), (16.0, 10.0));
        assert_eq!(previewed(&drag.drag(at + Vec2::new(-1.5, 0.5), SHIFT)), (7.0, 1.0));
        // A move whose change rounds to nothing keeps both.
        assert_eq!(previewed(&drag.drag(at + Vec2::new(0.001, 0.0), SHIFT)), (10.0, 4.0));
    }

    #[test]
    fn shift_takes_the_change_across_in_a_tie() {
        let (d, s, _) = with_spacing((10.0, 4.0), 0.0);
        // Measured from an identity frame, the two axes tie exactly.
        let mut h = RepeaterHandles::of(&d, &s).unwrap();
        h.frame = craft_geom::Affine::IDENTITY;
        let v = h.even_spacing_options(Vec2::new(3.0, -3.0));
        assert_eq!((v["spaceX"].as_f64(), v["spaceY"].as_f64()), (Some(16.0), Some(10.0)));
    }

    #[test]
    fn shift_keeps_a_difference_finer_than_the_rounding() {
        let (d, s, _) = with_spacing((10.004, 4.0000001), 0.0);
        let p = paint();
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), at, SHIFT).expect("the spacing handle");
        let (x, y) = previewed(&drag.drag(at + Vec2::new(5.0, 0.0), SHIFT));
        assert!((x - 20.004).abs() < 1e-9 && (y - 14.0000001).abs() < 1e-9, "both grow by 10: {x}, {y}");
    }

    #[test]
    fn shift_measures_a_turned_grid_along_its_own_axes() {
        let (d, s, _) = with_spacing((10.0, 4.0), 30.0);
        let p = paint();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        let to_document = |g: Vec2| h.frame * g.to_point() - h.frame * Point::ZERO;
        let across = to_document(Vec2::new(5.0, 4.0));
        assert!(across.y.abs() > across.x.abs(), "in the document the drag goes further down than across");
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), h.spacing_at, SHIFT).expect("the spacing handle");
        assert_eq!(previewed(&drag.drag(h.spacing_at + across, SHIFT)), (20.0, 14.0));
    }

    #[test]
    fn shift_pressed_or_released_during_a_drag_applies_without_a_move() {
        let (d, s, _) = with_spacing((10.0, 4.0), 0.0);
        let p = paint();
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), at, Mods::default()).expect("the spacing handle");
        let to = at + Vec2::new(5.0, 0.0);
        assert_eq!(previewed(&drag.drag(to, Mods::default())), (20.0, 4.0));
        let pressed = drag.drag(to, SHIFT);
        assert_eq!(pressed.len(), 1, "the open undo step goes on: {pressed:?}");
        assert_eq!(previewed(&pressed), (20.0, 14.0));
        assert_eq!(previewed(&drag.drag(to, Mods::default())), (20.0, 4.0));
        // Back at the press with Shift held, both spacings are the first ones and no step is left.
        assert_eq!(previewed(&drag.drag(at, SHIFT)), (10.0, 4.0));
        assert_eq!(drag.finish(), vec![Action::Cancel]);
    }

    #[test]
    fn shift_stops_each_axis_at_its_own_shortest_step() {
        let (d, s, _) = with_spacing((10.0, -5.0), 0.0);
        let p = paint();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), h.spacing_at, SHIFT).expect("the spacing handle");
        let (x, y) = previewed(&drag.drag(h.spacing_at + Vec2::new(-4.0, 0.0), SHIFT));
        assert_eq!(x, 2.0, "the wider axis takes the whole change");
        let step = h.extent.y + y;
        assert!((MIN_STEP..2.0 * MIN_STEP).contains(&step), "the narrower axis stops at the shortest step: {step}");
    }

    #[test]
    fn shift_leaves_the_shift_x_and_shift_y_handles_alone() {
        let (d, s, _) = with_repeater();
        let p = paint();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        for (part, at) in [(RepeaterPart::ShiftX, h.shift_x_at), (RepeaterPart::ShiftY, h.shift_y_at)] {
            let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), at, SHIFT).expect("the handle");
            assert_eq!(drag.part(), part);
            let to = at + Vec2::new(4.0, 7.0);
            assert_ne!(drag.drag(to, SHIFT), vec![], "{part:?} still follows the pointer");
            assert_eq!(drag.drag(to, Mods::default()), vec![], "{part:?} gives the same options without Shift");
        }
    }

    #[test]
    fn controls_are_offered_only_for_a_repeater_that_shows_them() {
        let (mut d, s, id) = with_repeater();
        assert!(RepeaterHandles::offered(&d, &s));
        assert!(!RepeaterHandles::offered(&d, &Selection::default()));
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.fixed_tile_count = true;
        assert!(!RepeaterHandles::offered(&d, &s));
    }

    #[test]
    fn modifiers_and_bounding_box_handles_keep_their_own_presses() {
        let (mut d, s, id) = with_repeater();
        let p = paint();
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        assert!(RepeaterDrag::hit(&cx(&d, &s, &p), at, Mods::default()).is_some());
        for mods in [Mods { cmd: true, ..Mods::default() }, Mods { ctrl: true, ..Mods::default() }, Mods { alt: true, ..Mods::default() }] {
            assert!(RepeaterDrag::hit(&cx(&d, &s, &p), at, mods).is_none());
        }
        let NodeKind::Repeat(spec) = &mut d.node_mut(id).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.space_y = 40.0;
        let c = cx(&d, &s, &p);
        let at = RepeaterHandles::of(&d, &s).unwrap().shift_x_at;
        assert!(crate::select::bbox_handle_at(&c, at), "the shift control meets a bounding-box handle");
        assert!(RepeaterDrag::hit(&c, at, Mods::default()).is_none());
    }

    #[test]
    fn a_shown_center_keeps_its_press() {
        let (mut d, s, id) = with_repeater();
        let n = d.node_mut(id).unwrap();
        n.edit_attrs(|a| a.show_center = Some(true));
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (1.0, 1.0, 0.5, 0.5);
        let p = paint();
        let c = cx(&d, &s, &p);
        let [(_, center)] = crate::select::shown_centers(&c)[..] else { panic!("one shown center") };
        let h = RepeaterHandles::of(&d, &s).unwrap();
        assert!(h.spacing_at.distance(center) <= c.tol(REACH), "the spacing control lies within reach of the center");
        assert!(RepeaterDrag::hit(&c, center, Mods::default()).is_none(), "a press on the shown center moves the Repeater");
    }

    #[test]
    fn canceling_a_handle_drag_discards_the_preview() {
        let (d, s, _) = with_repeater();
        let p = paint();
        let at = RepeaterHandles::of(&d, &s).unwrap().spacing_at;
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), at, Mods::default()).unwrap();
        assert!(!drag.drag(at + Vec2::new(5.0, 0.0), Mods::default()).is_empty());
        assert_eq!(drag.cancel(), vec![Action::Cancel], "Escape must cancel the open preview transaction");
    }

    #[test]
    fn non_finite_drag_deltas_keep_valid_options() {
        let (d, s, _) = with_repeater();
        let h = RepeaterHandles::of(&d, &s).unwrap();
        for delta in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for (part, _) in h.parts() {
                assert_eq!(h.options(part, Vec2::new(delta, delta)), h.options(part, Vec2::ZERO));
            }
        }
        let p = paint();
        let mut drag = RepeaterDrag::hit(&cx(&d, &s, &p), h.spacing_at, Mods::default()).unwrap();
        for mods in [Mods::default(), SHIFT] {
            assert!(drag.drag(Point::new(f64::NAN, 0.0), mods).is_empty());
            assert!(drag.drag(Point::new(f64::MAX, 0.0), mods).is_empty(), "a distance past f64 leaves both spacings");
        }
        assert!(drag.finish().is_empty());
    }

    #[test]
    fn no_handles_with_a_fixed_tile_count_or_another_selection() {
        let (mut d, s, id) = with_repeater();
        assert!(RepeaterHandles::of(&d, &s).is_some());
        assert!(RepeaterHandles::of(&d, &Selection::default()).is_none());
        if let Some(NodeKind::Repeat(spec)) = d.node_mut(id).map(|n| &mut n.kind)
            && let RepeatKind::Repeater(g) = &mut spec.kind
        {
            g.fixed_tile_count = true;
        }
        assert!(RepeaterHandles::of(&d, &s).is_none());
    }

    #[test]
    fn a_click_on_a_path_makes_it_the_boundary() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let (boundary, shape) = (path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0)), path(&mut d, Rect::new(200.0, 0.0, 210.0, 10.0)));
        let (b, sh) = (boundary.id, shape.id);
        d.insert(Some(l), 0, boundary).unwrap();
        d.insert(Some(l), 1, shape).unwrap();
        let mut s = Selection::default();
        s.set([sh]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = RepeaterTool::default();
        t.set_option("prev", &json!("pen"));
        let at = Point::new(50.0, 50.0);
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(t.overlays(&c).len(), 1, "the boundary is outlined");
        t.hover_ended(&c);
        assert!(t.overlays(&c).is_empty(), "the boundary outline disappears on canvas exit");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(t.overlays(&c).len(), 1, "the boundary is outlined again on reentry");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y));
        assert_eq!(
            out,
            vec![Action::Exec("object.repeater.make".into(), json!({ "ids": [sh.0, b.0], "boundary": b.0 })), Action::SwitchTool("pen".into())]
        );
        assert!(t.overlays(&c).is_empty(), "a picking release clears the hover outline");
        // Crossing the drag threshold permanently disqualifies this press, even after returning.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y));
        assert!(t.overlays(&c).is_empty(), "a drag cannot pick a boundary and shows no outline");
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x, at.y));
        assert!(t.overlays(&c).is_empty(), "returning over the boundary during the drag cannot restore the hover outline");
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y)).is_empty());
        assert!(t.overlays(&c).is_empty(), "a non-picking release clears the last drag outline");
        // A click on the selected shape itself, or on nothing, makes nothing.
        let at = Point::new(205.0, 5.0);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y));
        assert!(matches!(out.as_slice(), [Action::Status(_)]), "{out:?}");
    }

    /// Type is outlined by its letters and an image by its frame, and a click on either makes it the boundary.
    #[test]
    fn a_click_on_type_or_an_image_makes_it_the_boundary() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let shape = path(&mut d, Rect::new(200.0, 0.0, 210.0, 10.0));
        let mut text = vectorcraft_doc::TextObject::point(Point::new(20.0, 100.0), "H", Default::default());
        text.xf = craft_geom::Affine::scale(4.0);
        text.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).bounds);
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let picture = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 100,
            height: 50,
            xf: craft_geom::Affine::translate((300.0, 20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let picture = Node::new(d.alloc_id(), NodeKind::Image(Box::new(picture)));
        let mut s = Selection::default();
        s.set([shape.id]);
        let selected = shape.id.0;
        let filled = [&text, &picture].map(|n| (n.id.0, n.geometric_bounds().unwrap(), eligible_outline(n).unwrap()));
        for n in [shape, text, picture] {
            d.insert(Some(l), 0, n).unwrap();
        }
        let p = paint();
        let c = cx(&d, &s, &p);
        for (id, bounds, area) in filled {
            let mut t = RepeaterTool::default();
            let at = bounds.center();
            t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
            assert!(matches!(t.overlays(&c).as_slice(), [Overlay::Path { path, .. }] if *path == area), "object {id}");
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, at.x, at.y));
            assert_eq!(out[0], Action::Exec("object.repeater.make".into(), json!({ "ids": [selected, id], "boundary": id })));
        }
    }

    #[test]
    fn review_picker_reuses_compound_validation_until_geometry_changes() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let member = path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
        let id = d.alloc_id();
        let mut boundary = Node::new(id, NodeKind::Compound { children: vec![Arc::new(member)], rule: craft_geom::FillRule::EvenOdd });
        boundary.appearance = Appearance::default_art().into();
        let source = path(&mut d, Rect::new(200.0, 0.0, 210.0, 10.0));
        let mut selection = Selection::default();
        selection.set([source.id]);
        d.insert(Some(layer), 0, boundary).unwrap();
        d.insert(Some(layer), 1, source).unwrap();
        let paint = paint();
        let mut tool = RepeaterTool::default();
        BOUNDARY_VALIDATIONS.with(|n| n.set(0));
        for x in [45.0, 50.0, 55.0] {
            let cx = cx(&d, &selection, &paint);
            tool.pointer(&cx, &PointerEvent::new(PointerKind::Move, x, 50.0));
            assert_eq!(tool.overlays(&cx).len(), 1);
        }
        BOUNDARY_VALIDATIONS.with(|n| assert_eq!(n.get(), 1));
        // An identical second contour cancels the first under Even-Odd.
        let NodeKind::Compound { children, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("compound") };
        children.push(children[0].clone());
        let cx = cx(&d, &selection, &paint);
        assert!(tool.overlays(&cx).is_empty());
        assert!(tool.overlays(&cx).is_empty());
        BOUNDARY_VALIDATIONS.with(|n| assert_eq!(n.get(), 2));
    }

    #[test]
    fn a_hover_outline_tracks_the_current_editable_path_without_pointer_motion() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let boundary = path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
        let shape = path(&mut d, Rect::new(200.0, 0.0, 210.0, 10.0));
        let (b, sh) = (boundary.id, shape.id);
        d.insert(Some(layer), 0, boundary).unwrap();
        d.insert(Some(layer), 1, shape).unwrap();
        let mut selection = Selection::default();
        selection.set([sh]);
        let paint = paint();
        let mut tool = RepeaterTool::default();
        tool.pointer(&cx(&d, &selection, &paint), &PointerEvent::new(PointerKind::Move, 50.0, 50.0));
        assert_eq!(tool.overlays(&cx(&d, &selection, &paint)).len(), 1);
        d.node_mut(b).unwrap().visible = false;
        assert!(tool.overlays(&cx(&d, &selection, &paint)).is_empty(), "hiding without moving the pointer clears the outline");
        d.node_mut(b).unwrap().visible = true;
        d.node_mut(b).unwrap().locked = true;
        assert!(tool.overlays(&cx(&d, &selection, &paint)).is_empty());
        d.node_mut(b).unwrap().locked = false;
        d.node_mut(b).unwrap().transform(craft_geom::Affine::translate((20.0, 0.0)), false);
        let overlays = tool.overlays(&cx(&d, &selection, &paint));
        let [Overlay::Path { path, .. }] = overlays.as_slice() else { panic!("the current outline") };
        assert_eq!(*path, eligible_outline(d.node(b).unwrap()).unwrap());
        d.node_mut(b).unwrap().kind = NodeKind::Group { children: vec![], clip: false };
        assert!(tool.overlays(&cx(&d, &selection, &paint)).is_empty());
        d.remove(b).unwrap();
        assert!(tool.overlays(&cx(&d, &selection, &paint)).is_empty());
    }

    #[test]
    fn nothing_selected_makes_nothing() {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let boundary = path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
        d.insert(Some(l), 0, boundary).unwrap();
        let s = Selection::default();
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = RepeaterTool::default();
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 50.0, 50.0));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 50.0, 50.0));
        assert!(matches!(out.as_slice(), [Action::Status(_)]));
        assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("selection".into())]);
    }
}
