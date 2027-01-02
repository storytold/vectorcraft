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
//! through the points they add, until Escape, a click off the art or moving the pointer out of
//! the object ends it; clicking an existing point first starts the line from it. Delete or
//! Backspace removes the selected point.

use craft_geom::{Point, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::freeform::LineHit;
use vectorcraft_color::{Color, Freeform, FreeformMode, FreeformPoint};
use vectorcraft_doc::NodeId;
use vectorcraft_doc::hit::{HitOptions, hit_test_visible_skipping};

use crate::{Action, Cursor, Overlay, ToolContext, ToolKey};

const LINE: [u8; 3] = [0x20, 0x20, 0x20];
/// Hit radius of a point's chip and of a line, screen pixels.
const POINT_HIT: f64 = 7.0;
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
        let stroke = !cx.fill_active;
        let (n, item) = super::gradient::annotatable_gradient_source(cx.doc, cx.selection, stroke, super::gradient::paint_item(cx))?;
        let (freeform, scale) = n.proxy_freeform(stroke, item)?;
        Some(Self { id: n.id, item, freeform, scale })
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

    pub fn overlays(&self, cx: &ToolContext, lines: &Lines) -> Vec<Overlay> {
        let f = &self.freeform;
        let mut o: Vec<Overlay> =
            (0..f.lines.len()).map(|l| Overlay::Path { path: f.line_path(l), color: LINE, width: 1.0, dashed: false }).collect();
        // The line being drawn, on to the pointer.
        if let (Some(from), Some(hover)) = (self.line_open(cx, lines), lines.hover) {
            o.push(Overlay::Path { path: rubber_band(f, from, hover), color: LINE, width: 1.0, dashed: true });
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

/// The segment a click at `to` would add to the line drawn from point `from`.
fn rubber_band(f: &Freeform, from: usize, to: Point) -> craft_geom::BezPath {
    let mut f = f.clone();
    let i = f.add_point(FreeformPoint::new(to, Color::BLACK));
    let mut bp = craft_geom::BezPath::new();
    if let Some(c) = f.connect(from, i).and_then(|l| f.segments(l).into_iter().find(|c| c.p0 == to || c.p3 == to)) {
        bp.move_to(c.p0);
        bp.curve_to(c.p1, c.p2, c.p3);
    }
    bp
}

/// The Gradient tool's freeform state between gestures: the line Lines mode is drawing.
#[derive(Debug, Default)]
pub(super) struct Lines {
    /// A line is being drawn from the selected point: the next click on the art extends it.
    open: bool,
    /// Where the pointer hovers over the art (the line's rubber band runs there).
    hover: Option<Point>,
}

impl Lines {
    pub(super) fn hover_ended(&mut self) {
        self.hover = None;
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

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gesture {
    grab: Grab,
    /// The object whose gradient it edits and its point count at the press.
    id: NodeId,
    points: usize,
    item: Option<usize>,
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
    /// Has the press become a drag (an interaction is open)?
    pub fn began(&self) -> bool {
        self.began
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

/// Whether an edit of the selected point goes to each gradient the point was added to: [`on_proxy`] then names neither
/// an object nor a type path, and the edit gives no index, since the point's index can differ in each gradient.
fn edits_each(cx: &ToolContext, id: NodeId) -> bool {
    let named = on_proxy(cx, id, None, json!({}));
    cx.freeform_point_added && named.get("ids").is_none() && named.get("typePath").is_none()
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

pub(super) fn press(cx: &ToolContext, a: &Annotator, p: Point) -> (Vec<Action>, Gesture) {
    let mut out = vec![];
    let grab = if let Some(i) = a.point_at(cx, p) {
        if cx.freeform_point != Some(i) {
            let mut params = json!({"index": i});
            if cx.selection.is_type_paths() {
                params["typePath"] = json!(a.id.0);
                params["item"] = json!(a.item);
            }
            out.push(Action::Exec("paint.freeform.selectPoint".into(), params));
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
    (
        out,
        Gesture {
            added,
            grab,
            id: a.id,
            points: a.freeform.points.len(),
            item: a.item,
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
        out.push(Action::Begin("Gradient".into()));
    }
    let (cmd, index, params) = match g.grab {
        Grab::Point(index) => {
            // Out of the object the point goes (never the last one).
            g.out = g.points > 1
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
    let params = on_point(cx, g.id, g.item, index, g.added, params);
    out.push(Action::Preview(cmd.into(), params));
    out
}

pub(super) fn release(cx: &ToolContext, a: Option<&Annotator>, g: Gesture, lines: &mut Lines) -> Vec<Action> {
    let mode = a.map_or(FreeformMode::Points, |a| a.freeform.mode);
    if g.began {
        let mut out = vec![Action::Commit];
        // A point dragged out and back is selected again, since the removal its drag previewed deselected it. A point
        // added to several gradients is selected in each of them once that removal is undone, and an index here would
        // select it in one.
        if let Grab::Point(i) = g.grab
            && g.left
            && !g.out
            && !g.added
        {
            out.push(select_gesture(&g, i));
        }
        lines.open &= !g.out;
        return out;
    }
    match g.grab {
        // In Lines mode a line can start from an existing point.
        Grab::Point(_) => {
            lines.open = mode == FreeformMode::Lines;
            vec![]
        }
        Grab::Spread { .. } => vec![],
        Grab::Line(h) => {
            lines.open = false;
            let params = on_proxy(cx, g.id, g.item, json!({ "line": h.line, "segment": h.segment, "t": h.t }));
            vec![Action::Exec("paint.freeform.splitLine".into(), params)]
        }
        Grab::Add => {
            let join = a.is_some_and(|a| a.line_open(cx, lines).is_some());
            lines.open = mode == FreeformMode::Lines;
            let params = on_proxy(cx, g.id, g.item, json!({ "at": [g.at.x, g.at.y], "line": join }));
            vec![Action::Exec("paint.freeform.addPoint".into(), params)]
        }
        Grab::Clear => {
            lines.open = false;
            if cx.freeform_point.is_some() { vec![select(None)] } else { vec![] }
        }
    }
}

/// Escape during a drag: the point a drag-out deselected is selected again, also when the drag
/// came back inside the object.
pub(super) fn cancel(g: &Gesture) -> Vec<Action> {
    match g.grab {
        Grab::Point(i) if g.left && !g.added => vec![Action::Cancel, select_gesture(g, i)],
        _ => vec![Action::Cancel],
    }
}

/// Double-clicking a point opens its popover beside it.
pub(super) fn double_click(cx: &ToolContext, a: &Annotator, p: Point) -> Vec<Action> {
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
        lines.open = false;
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
        lines.open = false;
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

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    fn click(t: &mut GradientTool, cx: &ToolContext, x: f64, y: f64) -> Vec<Action> {
        let mut a = t.pointer(cx, &ev(PointerKind::Down, x, y));
        a.extend(t.pointer(cx, &ev(PointerKind::Up, x, y)));
        a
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
        assert_eq!(a, vec![Action::Exec("paint.freeform.addPoint".into(), json!({"at": [140.0, 150.0], "line": false, "stroke": false}))]);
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
        let add = |x: f64, y: f64, line: bool| Action::Exec("paint.freeform.addPoint".into(), json!({"at": [x, y], "line": line, "stroke": false}));
        for (outline, path_only) in [(true, false), (false, true), (false, false)] {
            let case = format!("outline {outline}, path only {path_only}");
            let (mut d, s) = doc(FreeformMode::Points);
            no_preview(&mut d);
            let p = paint();
            let mut cx = cx(&d, &s, &p);
            (cx.outline, cx.path_only, cx.type_path_only) = (outline, path_only, path_only);
            let mut t = GradientTool::default();
            cx.freeform_point = Some(2);
            assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false)], "{case}");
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
            assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, true)], "{case}");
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
        assert!(click(&mut t, &cx, 180.0, 120.0).is_empty());
        let a = click(&mut t, &cx, 190.0, 190.0);
        assert_eq!(a, vec![Action::Exec("paint.freeform.addPoint".into(), json!({"at": [190.0, 190.0], "line": true, "stroke": false}))]);
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 121.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[0], Action::Begin("Gradient".into()));
        assert_eq!(a[1], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [130.0, 140.0], "stroke": false})));
        assert_eq!(t.cursor(&cx, Point::new(130.0, 140.0), Default::default()), Cursor::Move);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 130.0, 140.0)), vec![Action::Commit]);
        // Delete removes the selected point.
        assert!(t.claims_key(&cx, ToolKey::Delete));
        assert_eq!(
            t.key(&cx, ToolKey::Delete, Default::default()),
            vec![Action::Exec("paint.freeform.deletePoint".into(), json!({"index": 1, "stroke": false}))]
        );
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
        let moved = |x: f64, y: f64| Action::Preview("paint.freeform.setPoint".into(), json!({"at": [x, y], "stroke": false}));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 170.0))[1..], [moved(160.0, 170.0)]);
        let removed = Action::Preview("paint.freeform.deletePoint".into(), json!({"stroke": false}));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 400.0, 400.0)), [removed]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 140.0, 150.0)), [moved(140.0, 150.0)]);
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 140.0, 150.0)), [Action::Commit]);
        let delete = Action::Exec("paint.freeform.deletePoint".into(), json!({"stroke": false}));
        assert_eq!(t.key(&cx, ToolKey::Delete, Default::default()), [delete]);

        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 120.0, 120.0)), [select(Some(0))]);
        cx.freeform_point_added = false;
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0));
        assert_eq!(a[1], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [130.0, 140.0], "stroke": false})));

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
        let add = |x: f64, y: f64, line: bool| Action::Exec("paint.freeform.addPoint".into(), json!({"at": [x, y], "line": line, "stroke": false}));
        // The first click starts a line; the engine selects each new point, which the next joins.
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false)]);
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
        assert_eq!(click(&mut t, &cx, 170.0, 160.0), vec![add(170.0, 160.0, true)]);
        // Escape ends the line: the next click starts another.
        assert!(t.key(&cx, ToolKey::Escape, Default::default()).is_empty());
        assert!(!t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(dashed(&t, &cx), 1);
        assert_eq!(click(&mut t, &cx, 130.0, 170.0), vec![add(130.0, 170.0, false)]);
        // Points mode never joins.
        let (d, s) = doc(FreeformMode::Points);
        let mut cx = crate::testutil::cx(&d, &s, &p);
        cx.freeform_point = Some(0);
        let mut t = GradientTool::default();
        click(&mut t, &cx, 120.0, 120.0);
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false)]);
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
        let add = |x: f64, y: f64, line: bool| Action::Exec("paint.freeform.addPoint".into(), json!({"at": [x, y], "line": line, "stroke": false}));
        let dashed = |t: &GradientTool, cx: &ToolContext| t.overlays(cx).iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count();
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false)]);
        cx.freeform_point = Some(2);
        // Inside the object, over the other art as well, the line stays open.
        t.pointer(&cx, &ev(PointerKind::Move, 130.0, 130.0));
        t.pointer(&cx, &ev(PointerKind::Move, 180.0, 190.0));
        assert!(t.claims_key(&cx, ToolKey::Escape));
        assert_eq!(click(&mut t, &cx, 150.0, 140.0), vec![add(150.0, 140.0, true)]);
        // Out of the object (here still over the other art) and back: the line has ended.
        t.pointer(&cx, &ev(PointerKind::Move, 210.0, 210.0));
        assert!(!t.claims_key(&cx, ToolKey::Escape), "no line is left for Escape to end");
        t.pointer(&cx, &ev(PointerKind::Move, 170.0, 130.0));
        assert_eq!(dashed(&t, &cx), 1, "only the spread ring: no rubber band");
        assert_eq!(click(&mut t, &cx, 170.0, 130.0), vec![add(170.0, 130.0, false)]);
        // The next click joins the new line.
        assert_eq!(click(&mut t, &cx, 130.0, 170.0), vec![add(130.0, 170.0, true)]);
        // Out past an edge with no other art there ends it too.
        t.pointer(&cx, &ev(PointerKind::Move, 60.0, 150.0));
        t.pointer(&cx, &ev(PointerKind::Move, 140.0, 160.0));
        assert_eq!(click(&mut t, &cx, 140.0, 160.0), vec![add(140.0, 160.0, false)]);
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
                let add = Action::Exec("paint.freeform.addPoint".into(), json!({"at": [160.0, 150.0], "line": true, "stroke": false}));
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
        let add = |x: f64, y: f64, line: bool| Action::Exec("paint.freeform.addPoint".into(), json!({"at": [x, y], "line": line, "stroke": false}));
        assert_eq!(click(&mut t, &cx, 140.0, 150.0), vec![add(140.0, 150.0, false)]);
        cx.freeform_point = Some(2);
        assert!(t.claims_key(&cx, ToolKey::Escape));
        // The engine sends the release after the drop.
        t.pointer(&cx, &ev(PointerKind::Down, 170.0, 160.0));
        assert!(t.drop_press(&cx).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 160.0)).is_empty(), "the dropped click adds no point");
        assert!(t.claims_key(&cx, ToolKey::Escape), "the line stays open");
        assert_eq!(click(&mut t, &cx, 160.0, 140.0), vec![add(160.0, 140.0, true)]);
        t.pointer(&cx, &ev(PointerKind::Down, 120.0, 121.0));
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 140.0))[0], Action::Begin("Gradient".into()));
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
        assert_eq!(a[1], Action::Preview("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false})));
        assert_eq!(t.cursor(&cx, Point::new(60.0, 60.0), Default::default()), Cursor::RemoveStop);
        // Back inside it moves again.
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 110.0, 110.0));
        assert_eq!(a[0], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [110.0, 110.0], "stroke": false})));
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
        assert_eq!(cutout[1], Action::Preview("paint.freeform.deletePoint".into(), json!({"index": 0, "stroke": false})));
        assert_eq!(tool.cursor(&cx, Point::new(150.0, 150.0), Default::default()), Cursor::RemoveStop);

        let painted = tool.pointer(&cx, &ev(PointerKind::Drag, 170.0, 150.0));
        assert_eq!(painted[0], Action::Preview("paint.freeform.setPoint".into(), json!({"index": 0, "at": [170.0, 150.0], "stroke": false})));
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
            let (_, mut g) = press(&cx, &a, Point::new(120.0, 120.0));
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
