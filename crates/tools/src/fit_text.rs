//! Fit Text to Path (`type.fitTextToPath` loads the tool): with one text object selected, the path
//! under the pointer shows the text along it, starting at the point of it nearest the pointer, with
//! its distance from the path next to the pointer. The path stays chosen while the pointer moves
//! away from it, which sets the distance, on either side of the path; the outline of another path
//! under the pointer chooses that one. A click places the text (`type.fitTextToPath` with that path,
//! point and distance) and the tool before comes back, as it does on Escape.
//!
//! The selection tools change text placed that way. With the Selection tool a drag of the text
//! itself, selected alone or with only its group, moves it nearer to or farther from its path
//! ([`DistanceDrag`], `type.pathTextDistance`); a drag of the path moves the group. With Direct
//! Selection a round handle at the end of the text's line sets the tracking of all of the text
//! ([`TrackingDrag`], `text.setStyle`). Each drag is one undo step, and Escape cancels it.

use std::collections::HashSet;
use std::sync::OnceLock;

use craft_geom::{ArcPath, BezPath, PathData, Point, SubPath, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::fitted_text::{FittedPath, contours, fitted, nearest_contour, offset_at};
use vectorcraft_doc::hit::{HitOptions, hit_test};
use vectorcraft_doc::objects_on_path::{Held, held};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextKind, TextObject};
use vectorcraft_text::{FitAt, FontDb, LIGATURE_TRACKING_LIMITS, Side, fit_to_path, layout, side_of};

use crate::builder::is_live_group;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tool's id. It is not in the toolbar.
pub const ID: &str = "fitTextToPath";

/// The highlight of the path under the pointer.
const HIGHLIGHT: [u8; 3] = [0x4f, 0x9d, 0xff];
/// How near the path (screen px) the pointer sets the text on the path itself.
const ON_PATH_PX: f64 = 4.0;
/// How far past the end of the line (screen px) the tracking handle stands.
const HANDLE_GAP_PX: f64 = 8.0;
/// How near (screen px) a press must be to the tracking handle to take it.
const HANDLE_HIT_PX: f64 = 8.0;
/// The tracking (thousandths of an em) the handle sets.
const TRACKING: (f64, f64) = (-1000.0, 10_000.0);

/// The status of a click with no path under the pointer.
pub const CLICK_PATH: &str = "Click a path to fit the text to.";
/// The status of a click where the path has no room for text at the pointer's distance, or has too
/// many anchor points for text to follow it.
pub const CANNOT_FOLLOW: &str = "Fit Text to Path: text cannot follow this path at that distance";
/// The status of a click without one text object selected that can be placed ([`text_refused`]).
pub const SELECT_TEXT: &str = "Fit Text to Path: select one unlocked text object, then click a path";

/// The text the pointer would place, and where.
struct Preview {
    text: NodeId,
    path: NodeId,
    outline: BezPath,
    letters: BezPath,
    at: Point,
    distance: f64,
}

#[derive(Default)]
pub struct FitTextTool {
    /// The tool to go back to.
    previous: Option<String>,
    /// The path the pointer last chose.
    path: Option<NodeId>,
    preview: Option<Preview>,
    pressed: bool,
}

impl FitTextTool {
    /// The option that names the tool to go back to.
    pub const PREVIOUS: &str = "previous";

    fn back(&self) -> Action {
        Action::SwitchTool(self.previous.clone().unwrap_or_else(|| "selection".into()))
    }

    fn aim(&mut self, cx: &ToolContext, p: Point) {
        self.path =
            path_at(cx, p, true).or(self.path.filter(|id| cx.doc.node(*id).is_some_and(|n| takes_text(cx, n)))).or_else(|| path_at(cx, p, false));
        self.preview = self.path.and_then(|path| preview(cx, path, p));
    }
}

/// The one text object of the selection.
fn selected_text<'a>(cx: &ToolContext<'a>) -> Option<(NodeId, &'a TextObject)> {
    let mut found = HashSet::new();
    for id in &cx.selection.objects {
        cx.doc.node(*id)?.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                found.insert(n.id);
            }
        });
    }
    let id = found.iter().copied().next().filter(|_| found.len() == 1)?;
    let NodeKind::Text(t) = &cx.doc.node(id)?.kind else { return None };
    Some((id, t))
}

/// Why no text can be placed along the object `n`, if none can.
pub fn path_refused(d: &Document, n: &Node) -> Option<&'static str> {
    if !matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        return Some("pick a path or a compound path (not a guide, a group or type)");
    }
    if !d.is_editable(n.id) {
        return Some("the path is hidden or locked");
    }
    part_refused(d, n, "the path is a clipping path", "the path is a part of a live object: expand the object first")
}

/// Why the text object `n` can't be placed along a path or taken off one, if it can't.
pub fn text_refused(d: &Document, n: &Node) -> Option<&'static str> {
    if !d.is_editable(n.id) {
        return Some("the text is hidden or locked");
    }
    part_refused(d, n, "the text is a part of a clipping path", "the text is a part of a live object: expand the object first")
}

/// `clipping` or `live` when `n` is a clipping path, or a part of an object made of its parts;
/// an error too for an object in perspective.
fn part_refused(d: &Document, n: &Node, clipping: &'static str, live: &'static str) -> Option<&'static str> {
    if n.extras().perspective.is_some() {
        return Some("release the object from the perspective grid first");
    }
    match held(d, n.id) {
        Some(Held::Clipping) => return Some(clipping),
        Some(Held::Live) => return Some(live),
        None => {}
    }
    let in_live = d.ancestry(n.id).unwrap_or_default().into_iter().any(|a| d.node(a).is_some_and(is_live_group));
    in_live.then_some(live)
}

/// Can text follow `n`?
fn takes_text(cx: &ToolContext, n: &Node) -> bool {
    path_refused(cx.doc, n).is_none()
}

/// The path or whole compound path under `p` that text can follow: by its outline alone, or by its
/// fill too.
fn path_at(cx: &ToolContext, p: Point, outline_only: bool) -> Option<NodeId> {
    let options = cx.hit_options();
    let hit = hit_test(cx.doc, p, HitOptions { path_only: options.path_only || outline_only, ..options })?;
    let compound = hit.ancestry.iter().copied().find(|a| cx.doc.node(*a).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })));
    let id = compound.unwrap_or(hit.leaf);
    cx.doc.node(id).filter(|n| takes_text(cx, n)).map(|n| n.id)
}

/// `t`'s letters in the document.
fn letters(t: &TextObject) -> BezPath {
    let mut out = BezPath::new();
    for g in &layout(FontDb::global(), t).glyphs {
        out.extend(g.outline.iter());
    }
    out.apply_affine(t.xf);
    out
}

/// Is `p` within `tol` of the box of one of `t`'s letters in the document?
fn on_letters(t: &TextObject, p: Point, tol: f64) -> bool {
    layout(FontDb::global(), t).glyphs.iter().filter(|g| !g.outline.elements().is_empty()).any(|g| {
        let mut letter = g.outline.clone();
        letter.apply_affine(t.xf);
        craft_geom::Shape::bounding_box(&letter).inflate(tol, tol).contains(p)
    })
}

/// 1 for text whose letters rise to the left of a path that runs as its type path does, -1 for
/// reflected text.
fn side(t: &TextObject) -> f64 {
    if t.xf.determinant() < 0.0 { -1.0 } else { 1.0 }
}

/// `distance` taken as 0 within [`ON_PATH_PX`] of the path.
fn snapped(cx: &ToolContext, distance: f64) -> f64 {
    if distance.abs() < cx.tol(ON_PATH_PX) { 0.0 } else { distance }
}

fn preview(cx: &ToolContext, path: NodeId, p: Point) -> Option<Preview> {
    let (text, t) = selected_text(cx)?;
    if text_refused(cx.doc, cx.doc.node(text)?).is_some() {
        return None;
    }
    let source = cx.doc.node(path)?;
    let all = contours(source);
    let contour = nearest_contour(&all, p)?;
    let distance = snapped(cx, offset_at(all.get(contour)?, p)?.left * side(t));
    let placed = fit_to_path(FontDb::global(), t, source, contour, distance, FitAt::Point(p)).ok()?;
    let mut outline = BezPath::new();
    all.iter().for_each(|c| c.to_bezpath_into(&mut outline));
    Some(Preview { text, path, outline, letters: letters(&placed), at: p, distance })
}

impl Tool for FitTextTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.pressed
    }

    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.preview = None;
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => self.pressed = true,
            PointerKind::Move | PointerKind::Drag => {}
            PointerKind::Up if std::mem::take(&mut self.pressed) => {
                self.aim(cx, ev.pos);
                let Some(preview) = self.preview.take() else {
                    let text = selected_text(cx).and_then(|(id, _)| cx.doc.node(id));
                    let why = match self.path {
                        _ if text.is_none_or(|n| text_refused(cx.doc, n).is_some()) => SELECT_TEXT,
                        Some(_) => CANNOT_FOLLOW,
                        None => CLICK_PATH,
                    };
                    return vec![Action::Status(why.into())];
                };
                let place = json!({
                    "path": preview.path.0,
                    "id": preview.text.0,
                    "at": [preview.at.x, preview.at.y],
                    "distance": preview.distance,
                });
                let mut out = vec![Action::Exec("type.fitTextToPath".into(), place)];
                out.extend([SELECT_TEXT, CLICK_PATH, CANNOT_FOLLOW].map(|m| Action::ClearStatus(m.into())));
                out.push(self.back());
                return out;
            }
            _ => return vec![],
        }
        self.aim(cx, ev.pos);
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key != ToolKey::Escape {
            return vec![];
        }
        (self.pressed, self.preview, self.path) = (false, None, None);
        vec![self.back()]
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        key == ToolKey::Escape
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(preview) = &self.preview else { return vec![] };
        let color = cx.doc.layer_color(preview.text);
        vec![
            Overlay::Path { path: preview.outline.clone(), color: HIGHLIGHT, width: 2.0, dashed: false },
            Overlay::Path { path: preview.letters.clone(), color, width: 1.0, dashed: false },
            Overlay::Measure { p: preview.at, text: cx.len(preview.distance) },
        ]
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        if key == Self::PREVIOUS {
            self.previous = value.as_str().map(str::to_string);
        }
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        *self = Self::default();
        vec![]
    }
}

// ---------- The distance, with the Selection tool ----------

/// Dragging text that follows a path nearer to it or farther from it.
#[derive(Clone, Debug)]
pub struct DistanceDrag {
    id: NodeId,
    source: Node,
    contour: SubPath,
    text: TextObject,
    record: FittedPath,
    /// The distance the text is drawn at when the drag starts: 0 when its own distance has no room.
    base: f64,
    /// How far to the left of the contour the press was.
    from: f64,
    /// The last distance with room for the text.
    distance: f64,
    /// Whether a preview has set a distance.
    previewed: bool,
}

impl DistanceDrag {
    /// Starts a drag when the press at `p` is on text that follows a path, and that text or the
    /// group that holds it and its path is all that is selected.
    pub fn at(cx: &ToolContext, p: Point) -> Option<Self> {
        let &[selected] = cx.selection.objects.as_slice() else { return None };
        let id = hit_test(cx.doc, p, cx.selection_hit_options())?.leaf;
        let (text, record) = fitted(cx.doc.node(id)?)?;
        let group = cx.doc.parent_of(id)?;
        if !cx.selection.guides.is_empty() || (selected != id && selected != group) || !cx.doc.is_editable(id) {
            return None;
        }
        // Type on a path is hit anywhere in the box around its path, which the path it follows is in too.
        if !on_letters(text, p, cx.point_tol()) {
            return None;
        }
        let source = cx.doc.node(group)?.children()?.iter().find(|n| n.id == record.path)?;
        let contour = contours(source).into_iter().nth(record.contour)?;
        let from = offset_at(&contour, p)?.left;
        let base = if record.type_path(source, text.xf).is_ok() { record.distance } else { 0.0 };
        Some(Self { id, source: (**source).clone(), contour, text: text.clone(), record, base, from, distance: base, previewed: false })
    }

    /// The preview with the pointer at `p`, and the distance it sets as a label. No preview while text
    /// whose own distance has no room has not moved: it keeps that distance.
    pub fn drag(&mut self, cx: &ToolContext, p: Point) -> (Option<Action>, String) {
        let moved = offset_at(&self.contour, p).map_or(0.0, |o| (o.left - self.from) * self.record.side(self.text.xf));
        let distance = snapped(cx, self.base + moved);
        if (FittedPath { distance, ..self.record }).type_path(&self.source, self.text.xf).is_ok() {
            self.distance = distance;
        }
        self.previewed |= self.distance != self.base || self.base == self.record.distance;
        let params = json!({ "ids": [self.id.0], "distance": self.distance });
        (self.previewed.then(|| Action::Preview("type.pathTextDistance".into(), params)), cx.len(self.distance))
    }
}

// ---------- The tracking, with Direct Selection ----------

/// Dragging the round handle at the end of text that follows a path.
#[derive(Clone, Debug)]
pub struct TrackingDrag {
    id: NodeId,
    text: TextObject,
    arc: ArcPath,
    /// [`tracking_weights`] of the text, measured when a drag first needs them.
    weights: OnceLock<Weights>,
    /// Where the handle stands along the type path.
    at: f64,
    /// Where the press was along it.
    grab: f64,
    start: Point,
    began: bool,
    /// The tracking of the last preview and where the pointer was.
    shown: Option<(f64, Point)>,
}

impl TrackingDrag {
    /// The handle of the text that is all that is selected.
    fn selected(cx: &ToolContext) -> Option<Self> {
        let &[id] = cx.selection.objects.as_slice() else { return None };
        Self::of(cx, id)
    }

    /// The handle of text `id` when it follows a path and Dynamic Text does not fit it to its
    /// brackets.
    fn of(cx: &ToolContext, id: NodeId) -> Option<Self> {
        let (text, _) = cx.doc.node(id).and_then(fitted).filter(|(t, _)| !t.dynamic_text)?;
        let TextKind::OnPath { path, .. } = &text.kind else { return None };
        if !cx.doc.is_editable(id) || !text.can_reshape_path() {
            return None;
        }
        let laid = layout(FontDb::global(), text);
        let (first, (length, _)) = (laid.path_start?, laid.path_fill?);
        let arc = ArcPath::new(path);
        let (edge, sign) = if side_of(text) == Side::End { (first, -1.0) } else { (first + length, 1.0) };
        if arc.is_empty() || !edge.is_finite() {
            return None;
        }
        let at = if arc.is_closed() {
            edge + sign * cx.tol(HANDLE_GAP_PX) / text.xf.determinant().abs().sqrt()
        } else {
            let edge = edge.clamp(0.0, arc.len());
            let tangent = arc.at(edge).1;
            let scale = (text.xf.with_translation(Vec2::ZERO) * tangent.to_point()).distance(Point::ZERO);
            let gap = cx.tol(HANDLE_GAP_PX).max(cx.point_tol() + cx.tol(1.0));
            edge + sign * gap / scale
        };
        at.is_finite().then(|| Self {
            id,
            text: text.clone(),
            arc,
            weights: OnceLock::new(),
            at,
            grab: at,
            start: Point::ZERO,
            began: false,
            shown: None,
        })
    }

    fn point(&self) -> Point {
        let (p, tangent) = self.arc.at(self.at);
        let extra = if self.arc.is_closed() { 0.0 } else { self.at - self.at.clamp(0.0, self.arc.len()) };
        self.text.xf * (p + tangent * extra)
    }

    /// The handle under `p`, and how far it is.
    pub fn hit(cx: &ToolContext, p: Point) -> Option<(Self, f64)> {
        let handle = Self::selected(cx)?;
        let away = handle.point().distance(p);
        let grab = handle.along(p).filter(|_| away <= cx.tol(HANDLE_HIT_PX))?;
        Some((Self { grab, start: p, ..handle }, away))
    }

    /// Project onto the type path or its open ends extended along their tangents.
    fn along(&self, p: Point) -> Option<f64> {
        let p = self.text.xf.inverse() * p;
        let mut nearest = self.arc.nearest(p)?;
        if !self.arc.is_closed() {
            let mut distance = p.distance(self.arc.at(nearest).0);
            for (end, sign) in [(0.0, -1.0), (self.arc.len(), 1.0)] {
                let (point, tangent) = self.arc.at(end);
                let extra = ((p - point).dot(tangent) * sign).max(0.0) * sign;
                let away = p.distance(point + tangent * extra);
                if away < distance {
                    (nearest, distance) = (end + extra, away);
                }
            }
        }
        Some(nearest)
    }

    pub fn drag(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        let mut out = vec![];
        if !self.began {
            if p.distance(self.start) < cx.tol(3.0) {
                return out;
            }
            self.began = true;
            out.push(Action::Begin("Tracking".into()));
        }
        let Some(tracking) = self.along(p).and_then(|s| self.tracking(s)) else { return out };
        self.shown = Some((tracking, p));
        out.push(Action::Preview("text.setStyle".into(), json!({ "ids": [self.id.0], "tracking": tracking })));
        out
    }

    /// The tracking of all of the text that puts the handle as far from where it was as the pointer,
    /// now at `s` along the path, is from the press.
    fn tracking(&self, s: f64) -> Option<f64> {
        let mut moved = s - self.grab;
        if self.arc.is_closed() {
            // The short way round.
            moved -= self.arc.len() * (moved / self.arc.len()).round();
        }
        let longer = match side_of(&self.text) {
            Side::Start => moved,
            Side::Center => 2.0 * moved,
            Side::End => -moved,
        };
        let Weights { now, kept, dropped } = *self.weights.get_or_init(|| tracking_weights(&self.text));
        let to = now + longer;
        if !to.is_finite() || ![kept, dropped].iter().all(|(em, plain)| em.is_finite() && *em > 0.0 && plain.is_finite()) {
            return None;
        }
        let nearest = |(em, plain): (f64, f64)| ((to - plain) / em).round();
        let off = |tracking: f64, (em, plain): (f64, f64)| (plain + tracking * em - to).abs();
        // The nearest tracking that keeps ligatures, and the nearest that drops them.
        let (tight, loose) = LIGATURE_TRACKING_LIMITS;
        let within = nearest(kept).clamp(tight, loose);
        let past = nearest(dropped);
        let past = if past > (tight + loose) / 2.0 { past.max(loose + 1.0) } else { past.min(tight - 1.0) }.clamp(TRACKING.0, TRACKING.1);
        Some(if off(within, kept) <= off(past, dropped) { within } else { past })
    }

    /// The handle on the text as it is `now`.
    pub fn on_resized(self, now: &ToolContext) -> Self {
        let Some(handle) = Self::of(now, self.id) else { return self };
        let grab = handle.along(self.start).unwrap_or(self.grab);
        Self { grab, start: self.start, ..handle }
    }

    pub fn adjusting(&self) -> bool {
        self.began
    }

    pub fn finish(self) -> Vec<Action> {
        if self.began { vec![Action::Commit] } else { vec![] }
    }
}

/// How the length of text along its path follows its tracking, in text space.
#[derive(Clone, Copy, Debug)]
struct Weights {
    /// The length with the tracking the text has.
    now: f64,
    /// With a tracking that keeps standard ligatures: what each unit of it adds, and the length without any.
    kept: (f64, f64),
    /// The same with a tracking that drops them. A ligature is seldom as wide as its letters.
    dropped: (f64, f64),
}

/// The [`Weights`] of `text`, measured from its layout with two trackings on the same side of the limit for
/// ligatures. Tracking goes after each cluster of characters that are drawn together, such as a ligature or
/// a letter with its marks, by the size and scale they are drawn at.
fn tracking_weights(text: &TextObject) -> Weights {
    // The length of the text along a straight line, also of what does not fit on it.
    let mut full = text.clone();
    let line = SubPath::polyline(&[Point::ZERO, Point::new(1000.0, 0.0)], false);
    full.kind = TextKind::OnPath { path: PathData::single(line), start: 0.0, end: None };
    let length = |t: &TextObject| layout(FontDb::global(), t).path_fill.map_or(f64::NAN, |(length, _)| length);
    let now = length(&full);
    // The drag gives all of the text one tracking, which joins clusters that trackings of their own keep
    // apart.
    let mut tracked = |tracking: f64| {
        full.runs.iter_mut().for_each(|r| r.style.tracking = tracking);
        length(&full)
    };
    let mut between = |a: f64, b: f64| {
        let (short, long) = (tracked(a), tracked(b));
        let em = (long - short) / (b - a);
        (em, short - a * em)
    };
    let loose = LIGATURE_TRACKING_LIMITS.1;
    Weights { now, kept: between(0.0, loose), dropped: between(loose + 1.0, loose + 101.0) }
}

/// The tracking handle of the selected text that follows a path, and the tracking that `drag` sets.
pub fn tracking_overlays(cx: &ToolContext, drag: Option<&TrackingDrag>) -> Vec<Overlay> {
    let handle = TrackingDrag::selected(cx).map(|h| Overlay::Handle { p: h.point(), color: cx.doc.layer_color(h.id) });
    let mut out: Vec<Overlay> = handle.into_iter().collect();
    if let Some((tracking, p)) = drag.and_then(|d| d.shown).filter(|_| cx.measurement_labels) {
        out.push(Overlay::Measure { p, text: format!("{tracking:.0}") });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use craft_geom::{PathData, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Justify, Selection, TextRun};

    /// A 200 x 200 circle from (100, 100) with a stroke, and "Round" as point type apart from it.
    fn circle_and_text() -> (Document, NodeId, NodeId) {
        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let (circle, text) = (d.alloc_id(), d.alloc_id());
        let path = shapes::ellipse(Rect::new(300.0, 300.0, 500.0, 500.0));
        d.insert(Some(layer), usize::MAX, Node::path(circle, path, Appearance::default_art())).unwrap();
        let t = TextObject::point(Point::new(40.0, 700.0), "Round", Default::default());
        d.insert(Some(layer), usize::MAX, Node::new(text, NodeKind::Text(Box::new(t)))).unwrap();
        (d, circle, text)
    }

    /// The text of [`circle_and_text`] 20 pt outside the circle, in a group with it.
    fn fitted_doc() -> (Document, NodeId, NodeId) {
        let (mut d, circle, text) = circle_and_text();
        let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
        let placed = fit_to_path(FontDb::global(), t, d.node(circle).unwrap(), 0, 20.0, FitAt::Point(Point::new(400.0, 280.0))).unwrap();
        d.node_mut(text).unwrap().kind = NodeKind::Text(Box::new(placed));
        let group = d.alloc_id();
        d.wrap(&[circle, text], |children: Vec<Arc<Node>>| Node::group(group, children)).unwrap();
        (d, group, text)
    }

    fn select(id: NodeId) -> Selection {
        let mut s = Selection::default();
        s.add(id);
        s
    }

    fn at(kind: PointerKind, p: Point) -> PointerEvent {
        PointerEvent::new(kind, p.x, p.y)
    }

    fn exec(actions: &[Action]) -> &Value {
        let Some(Action::Exec(command, params)) = actions.first() else { panic!("{actions:?}") };
        assert_eq!(command, "type.fitTextToPath");
        params
    }

    #[test]
    fn the_path_under_the_pointer_shows_the_text_and_stays_chosen_away_from_it() {
        let (d, circle, text) = circle_and_text();
        let (s, p) = (select(text), paint());
        let cx = cx(&d, &s, &p);
        let mut tool = FitTextTool::default();
        tool.set_option(FitTextTool::PREVIOUS, &json!("pen"));
        // Nothing under the pointer yet.
        tool.pointer(&cx, &at(PointerKind::Move, Point::new(400.0, 200.0)));
        assert!(tool.overlays(&cx).is_empty());
        // On the top of the circle, then 50 pt above it.
        tool.pointer(&cx, &at(PointerKind::Move, Point::new(400.0, 300.0)));
        assert!(tool.overlays(&cx).contains(&Overlay::Measure { p: Point::new(400.0, 300.0), text: cx.len(0.0) }));
        tool.pointer(&cx, &at(PointerKind::Move, Point::new(400.0, 250.0)));
        let shown = tool.overlays(&cx);
        let [_, Overlay::Path { path: letters, .. }, Overlay::Measure { text: label, .. }] = shown.as_slice() else { panic!("{shown:?}") };
        let distance = tool.preview.as_ref().unwrap().distance;
        assert!((distance - 50.0).abs() < 0.01, "{distance}");
        assert_eq!(*label, cx.len(distance));
        // The letters start above the top of the circle and run clockwise, standing outside it.
        let b = craft_geom::Shape::bounding_box(letters);
        assert!(b.x0 > 398.0 && b.y1 < 262.0, "{b:?}");
        // A click there places it, and the tool before comes back.
        tool.pointer(&cx, &at(PointerKind::Down, Point::new(400.0, 250.0)));
        let done = tool.pointer(&cx, &at(PointerKind::Up, Point::new(400.0, 250.0)));
        let params = exec(&done);
        assert_eq!((&params["path"], &params["id"], &params["at"]), (&json!(circle.0), &json!(text.0), &json!([400.0, 250.0])));
        assert!((params["distance"].as_f64().unwrap() - 50.0).abs() < 0.01);
        assert_eq!(done.last(), Some(&Action::SwitchTool("pen".into())));
    }

    #[test]
    fn a_click_elsewhere_says_what_to_click_and_escape_goes_back() {
        let (d, _, text) = circle_and_text();
        let p = paint();
        let away = Point::new(700.0, 50.0);
        let click = |s: &Selection, at_: Point| {
            let cx = cx(&d, s, &p);
            let mut tool = FitTextTool::default();
            tool.pointer(&cx, &at(PointerKind::Down, at_));
            let out = tool.pointer(&cx, &at(PointerKind::Up, at_));
            assert!(tool.claims_key(&cx, ToolKey::Escape));
            assert_eq!(tool.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("selection".into())]);
            out
        };
        assert_eq!(click(&select(text), away), vec![Action::Status(CLICK_PATH.into())]);
        assert_eq!(click(&Selection::default(), Point::new(400.0, 300.0)), vec![Action::Status(SELECT_TEXT.into())]);
        // A path with too many segments shows no text away from it, and a click there says so.
        let (mut long, circle, text) = circle_and_text();
        let points: Vec<Point> = (0..=vectorcraft_doc::fitted_text::MAX_SEGMENTS + 1).map(|i| Point::new(300.0 + i as f64 * 0.05, 300.0)).collect();
        long.node_mut(circle).unwrap().kind = Node::path(circle, PathData::single(SubPath::polyline(&points, false)), Appearance::default_art()).kind;
        let s = select(text);
        let cx = crate::testutil::cx(&long, &s, &p);
        let mut tool = FitTextTool::default();
        tool.pointer(&cx, &at(PointerKind::Move, Point::new(400.0, 300.0)));
        assert!(!tool.overlays(&cx).is_empty());
        tool.pointer(&cx, &at(PointerKind::Down, Point::new(400.0, 250.0)));
        assert!(tool.overlays(&cx).is_empty());
        assert_eq!(tool.pointer(&cx, &at(PointerKind::Up, Point::new(400.0, 250.0))), vec![Action::Status(CANNOT_FOLLOW.into())]);
        // A locked path and a part of a live object take no text, and locked text can't be placed.
        let (mut locked, circle, text) = circle_and_text();
        locked.node_mut(circle).unwrap().locked = true;
        let (mut live, circle, _) = circle_and_text();
        let group = live.alloc_id();
        live.wrap(&[circle], |children| Node::group(group, children)).unwrap();
        live.node_mut(group).unwrap().extras_mut().compound_shape = true;
        let (mut still, _, _) = circle_and_text();
        still.node_mut(text).unwrap().locked = true;
        for d in [&locked, &live, &still] {
            let s = select(text);
            let cx = crate::testutil::cx(d, &s, &p);
            let mut tool = FitTextTool::default();
            tool.pointer(&cx, &at(PointerKind::Move, Point::new(400.0, 300.0)));
            assert!(tool.overlays(&cx).is_empty());
        }
    }

    /// A drag of the text sets its distance, on either side of the path and at 0 near it, whether
    /// the text or its group is selected. A drag of the path moves the group.
    #[test]
    fn dragging_the_text_changes_its_distance() {
        let (d, group, text) = fitted_doc();
        let p = paint();
        let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
        let b = craft_geom::Shape::bounding_box(&letters(t));
        // A point of the "o", and the direction from the circle's center to it.
        let laid = layout(FontDb::global(), t);
        let o = &laid.glyphs[1];
        let on = o.outline.elements()[0].end_point().unwrap();
        assert!(b.inflate(0.1, 0.1).contains(on));
        let away = (on - Point::new(400.0, 400.0)) / (on - Point::new(400.0, 400.0)).hypot();
        for selected in [group, text] {
            let s = select(selected);
            let cx = cx(&d, &s, &p);
            let mut drag = DistanceDrag::at(&cx, on).expect("a press on the text");
            let mut to = |by: f64| {
                let (Some(Action::Preview(command, params)), label) = drag.drag(&cx, on + away * by) else { panic!() };
                assert_eq!((command.as_str(), &params["ids"]), ("type.pathTextDistance", &json!([text.0])));
                let distance = params["distance"].as_f64().unwrap();
                assert_eq!(label, cx.len(distance));
                distance
            };
            assert!((to(15.0) - 35.0).abs() < 0.01);
            assert_eq!(to(-19.0), 0.0);
            assert!((to(-50.0) + 30.0).abs() < 0.01);
        }
        let s = select(group);
        assert!(DistanceDrag::at(&cx(&d, &s, &p), Point::new(400.0, 500.0)).is_none(), "the circle's own outline");
        let mut both = select(group);
        both.add(d.layers[0].children().unwrap()[0].id);
        assert!(DistanceDrag::at(&cx(&d, &both, &p), on).is_none());
    }

    /// The brackets show for the text and for its group, once when both are selected. The type path
    /// has no anchors to edit.
    #[test]
    fn a_selected_group_shows_the_brackets_of_its_text() {
        let (d, group, text) = fitted_doc();
        let p = paint();
        let mut both = select(group);
        both.add(text);
        for s in [select(group), select(text), both] {
            let brackets = crate::pathtype::Brackets::of(&cx(&d, &s, &p));
            assert_eq!(brackets.iter().map(|b| b.id).collect::<Vec<_>>(), [text]);
        }
        let node = d.node(text).unwrap();
        assert!(!crate::select::is_path_type(node) && node.anchor_path().is_none());
    }

    #[test]
    fn the_handle_at_the_end_of_the_text_sets_its_tracking() {
        let (mut d, group, text) = fitted_doc();
        let p = paint();
        let s = select(text);
        let at_ = {
            let cx = cx(&d, &s, &p);
            let [Overlay::Handle { p: at_, .. }] = tracking_overlays(&cx, None)[..] else { panic!("one handle") };
            // Past the end of the text, on its baseline 120 pt from the center.
            assert!((at_.distance(Point::new(400.0, 400.0)) - 120.0).abs() < 0.05);
            let (mut drag, away) = TrackingDrag::hit(&cx, at_).unwrap();
            assert!(away < 1e-9 && !drag.adjusting());
            assert!(drag.drag(&cx, at_).is_empty(), "within the click tolerance");
            // 12 pt farther round the circle: 5 letters of 12 pt take 200/1000 em each.
            let turned = craft_geom::Affine::rotate_about(0.1, Point::new(400.0, 400.0)) * at_;
            let size = d_size(&d, text);
            let out = drag.drag(&cx, turned);
            assert_eq!(out[0], Action::Begin("Tracking".into()));
            let Action::Preview(command, params) = &out[1] else { panic!("{out:?}") };
            assert_eq!((command.as_str(), &params["ids"]), ("text.setStyle", &json!([text.0])));
            let expected = 12.0 / (5.0 * size) * 1000.0;
            assert!((params["tracking"].as_f64().unwrap() - expected).abs() < 1.0, "{params} {expected}");
            assert!(tracking_overlays(&cx, Some(&drag)).iter().any(|o| matches!(o, Overlay::Measure { .. })));
            assert_eq!(drag.finish(), vec![Action::Commit]);
            at_
        };
        // Not for the group, and not for text that Dynamic Text sizes.
        let g = select(group);
        assert!(tracking_overlays(&cx(&d, &g, &p), None).is_empty());
        if let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind {
            t.dynamic_text = true;
        }
        assert!(TrackingDrag::hit(&cx(&d, &s, &p), at_).is_none());
    }

    #[test]
    fn tracking_drag_uses_the_scaled_em_of_each_run() {
        let (mut d, _, text) = fitted_doc();
        let (selection, paint) = (select(text), paint());
        for (vertical, upright, expected) in [(false, false, 260.0), (true, false, 217.0), (true, true, 170.0)] {
            let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
            t.vertical = vertical;
            let mut first = t.first_style();
            first.size = 20.0;
            first.h_scale = 50.0;
            first.v_scale = 200.0;
            first.standard_vertical_roman = upright;
            first.tracking = 100.0;
            let mut second = first.clone();
            second.size = 10.0;
            second.h_scale = 150.0;
            second.standard_vertical_roman = false;
            second.tracking = 200.0;
            t.runs = vec![vectorcraft_doc::TextRun::new("AB", first), vectorcraft_doc::TextRun::new("CD", second)];
            let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
            assert_eq!(drag.tracking(drag.grab + 5.0), Some(expected));
        }
        let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
        let TextKind::OnPath { start, end, .. } = &mut t.kind else { panic!("type on a path") };
        *end = Some((*start + 0.01).rem_euclid(1.0));
        assert!(layout(FontDb::global(), t).overflow);
        let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
        assert_eq!(drag.tracking(drag.grab + 5.0), Some(170.0));
    }

    #[test]
    fn tracking_can_be_reduced_from_past_either_end_of_an_open_path() {
        for (justify, end, inward) in [(Justify::Left, 130.0, -1.0), (Justify::Right, 100.0, 1.0)] {
            let (mut d, path, text) = circle_and_text();
            let line = SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(130.0, 300.0)], false);
            d.node_mut(path).unwrap().kind = Node::path(path, PathData::single(line), Appearance::default_art()).kind;
            let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
            let mut t = (**t).clone();
            t.para.justify = justify;
            t.runs[0].style.tracking = 500.0;
            let t = fit_to_path(FontDb::global(), &t, d.node(path).unwrap(), 0, 0.0, FitAt::Fraction(0.5)).unwrap();
            assert!(layout(FontDb::global(), &t).overflow);
            d.node_mut(text).unwrap().kind = NodeKind::Text(Box::new(t));
            let (selection, paint) = (select(text), paint());
            let cx = cx(&d, &selection, &paint);
            let handle = TrackingDrag::selected(&cx).unwrap().point();
            let to = handle + Vec2::new(4.0 * inward, 0.0);
            assert!((to.x - end) * inward < 0.0, "{handle:?} {to:?}");
            let mut tool = crate::direct::DirectSelectionTool::new(false);
            tool.pointer(&cx, &at(PointerKind::Down, handle));
            let actions = tool.pointer(&cx, &at(PointerKind::Drag, to));
            let Some(Action::Preview(command, params)) = actions.last() else { panic!("{actions:?}") };
            assert_eq!(command, "text.setStyle");
            assert!(params["tracking"].as_f64().unwrap() < 500.0, "{params}");
        }
    }

    /// A letter with a combining mark takes tracking once.
    #[test]
    fn a_letter_with_a_mark_is_tracked_once() {
        let (mut d, _, text) = fitted_doc();
        let (selection, paint) = (select(text), paint());
        // At 20 pt a letter takes 0.02 pt for each unit of tracking.
        for (content, expected) in [("q", 500.0), ("q\u{301}", 500.0), ("q\u{301}q", 250.0)] {
            let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
            let style = vectorcraft_doc::CharStyle { size: 20.0, ..t.first_style() };
            t.runs = vec![TextRun::new(content, style)];
            let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
            assert_eq!(drag.tracking(drag.grab + 10.0), Some(expected), "{content:?}");
        }
        // A mark with tracking of its own is apart from its letter until the drag gives both one tracking.
        for (letter, mark) in [(100.0, 0.0), (0.0, 100.0)] {
            let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
            let style = |tracking: f64| vectorcraft_doc::CharStyle { size: 20.0, tracking, ..t.first_style() };
            t.runs = vec![TextRun::new("q", style(letter)), TextRun::new("\u{301}", style(mark))];
            let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
            assert_eq!(drag.tracking(drag.grab + 10.0), Some(600.0), "{letter} {mark}");
        }
    }

    /// A ligature is tracked once, and its letters each once the tracking drops it.
    #[test]
    fn a_ligature_is_tracked_once_until_the_tracking_drops_it() {
        let (mut d, _, text) = fitted_doc();
        let (selection, paint) = (select(text), paint());
        // At 20 pt a glyph takes 0.02 pt for each unit of tracking, and more than 55 units drop the ligature.
        for (from, longer, expected) in [(50.0, -1.0, 0.0), (50.0, 0.1, 55.0), (100.0, 2.0, 150.0)] {
            track_fi(&mut d, text, from);
            let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
            assert_eq!(drag.tracking(drag.grab + longer), Some(expected), "{from} {longer}");
        }
    }

    /// A drag that drops a ligature, or makes one, counts how much wider its letters are than its glyph, so the text
    /// becomes as much longer as the pointer moved.
    #[test]
    fn a_tracking_drag_counts_the_width_a_ligature_loses() {
        let (mut d, _, text) = fitted_doc();
        let (selection, paint) = (select(text), paint());
        // The glyphs of "fi" and the length they take.
        let measured = |d: &Document| {
            let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
            let laid = layout(FontDb::global(), &TextObject::point(Point::ZERO, "fi", t.first_style()));
            (laid.glyphs.len(), laid.glyphs.iter().map(|g| g.advance).sum::<f64>())
        };
        track_fi(&mut d, text, 55.0);
        let (one, joined) = measured(&d);
        track_fi(&mut d, text, 56.0);
        let (two, apart) = measured(&d);
        // One glyph takes 1.1 pt of tracking, and two take 2.24 pt.
        assert!((one, two) == (1, 2) && (apart - joined - 1.14).abs() > 0.2, "{joined} {apart}");
        // From 100, the letters apart are at most 1.76 pt shorter and the ligature at least 4.4 pt.
        for (from, longer, glyphs) in [(50.0, 3.1, 2), (50.0, -4.1, 2), (100.0, -4.9, 1)] {
            track_fi(&mut d, text, from);
            let before = measured(&d).1;
            let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
            let tracking = drag.tracking(drag.grab + longer).unwrap();
            track_fi(&mut d, text, tracking);
            let (count, after) = measured(&d);
            assert_eq!(count, glyphs, "{from} {longer}: {tracking}");
            // Half a unit of tracking after each glyph.
            let step = 0.01 * glyphs as f64 + 1e-6;
            assert!((after - before - longer).abs() <= step, "{from} {longer}: {tracking} gives {}", after - before);
        }
    }

    /// A superscript letter is tracked by the size it is drawn at.
    #[test]
    fn a_tracking_drag_uses_the_drawn_size_of_a_superscript() {
        let (mut d, _, text) = fitted_doc();
        let (selection, paint) = (select(text), paint());
        let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
        let position = vectorcraft_doc::CharPosition::Superscript(vectorcraft_doc::ScriptMetrics::DEFAULT);
        t.runs = vec![TextRun::new("q", vectorcraft_doc::CharStyle { size: 20.0, tracking: 500.0, position, ..t.first_style() })];
        let drag = TrackingDrag::selected(&cx(&d, &selection, &paint)).unwrap();
        // At 58.3% of 20 pt, 1 pt takes 85.8 units of tracking.
        assert_eq!(drag.tracking(drag.grab + 1.0), Some(586.0));
    }

    /// Makes `text` "fi" in a 20 pt font with that ligature, tracked by `tracking`.
    fn track_fi(d: &mut Document, text: NodeId, tracking: f64) {
        let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("text") };
        let style = vectorcraft_doc::CharStyle { font_family: "Source Serif 4".into(), size: 20.0, tracking, ..t.first_style() };
        t.runs = vec![TextRun::new("fi", style)];
    }

    /// Text whose distance has no room is drawn on its path, and a small drag starts from there.
    #[test]
    fn dragging_text_without_room_starts_on_the_path() {
        let (mut d, circle, text) = circle_and_text();
        let NodeKind::Text(t) = &d.node(text).unwrap().kind else { panic!("text") };
        let mut placed = fit_to_path(FontDb::global(), t, d.node(circle).unwrap(), 0, -50.0, FitAt::Fraction(0.0)).unwrap();
        let small = shapes::ellipse(Rect::new(370.0, 370.0, 430.0, 430.0));
        d.node_mut(circle).unwrap().kind = Node::path(circle, small, Appearance::default_art()).kind;
        assert!(placed.follow_fitted_path(d.node(circle).unwrap()));
        assert_eq!(placed.fitted.as_ref().map(|f| f.distance), Some(-50.0));
        let on = layout(FontDb::global(), &placed).glyphs[1].outline.elements()[0].end_point().unwrap();
        let on = placed.xf * on;
        d.node_mut(text).unwrap().kind = NodeKind::Text(Box::new(placed));
        let group = d.alloc_id();
        d.wrap(&[circle, text], |children: Vec<Arc<Node>>| Node::group(group, children)).unwrap();

        let center = Point::new(400.0, 400.0);
        let away = (on - center) / (on - center).hypot();
        let (s, p) = (select(group), paint());
        let cx = cx(&d, &s, &p);
        let mut drag = DistanceDrag::at(&cx, on).expect("a press on the text");
        assert_eq!(drag.drag(&cx, on + away).0, None, "the text has not moved and keeps its distance");
        for (by, expected) in [(10.0, 10.0), (-10.0, -10.0), (1.0, 0.0)] {
            let (Some(Action::Preview(_, params)), _) = drag.drag(&cx, on + away * by) else { panic!("a preview") };
            let distance = params["distance"].as_f64().unwrap();
            assert!((distance - expected).abs() < 0.05, "{by}: {distance}");
        }
    }

    fn d_size(d: &Document, id: NodeId) -> f64 {
        let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("text") };
        t.first_style().size
    }

    /// A compound path takes the text on the contour nearest the pointer.
    #[test]
    fn a_compound_path_is_followed_whole() {
        let (mut d, circle, text) = circle_and_text();
        let hole = d.alloc_id();
        let layer = d.layers[0].id;
        let inner: PathData = shapes::ellipse(Rect::new(380.0, 380.0, 420.0, 420.0));
        d.insert(Some(layer), usize::MAX, Node::path(hole, inner, Appearance::default_art())).unwrap();
        let compound = d.alloc_id();
        d.wrap(&[circle, hole], |children| Node::new(compound, NodeKind::Compound { children, rule: Default::default() })).unwrap();
        d.node_mut(compound).unwrap().appearance = Appearance::default_art().into();
        let (s, p) = (select(text), paint());
        let cx = cx(&d, &s, &p);
        let mut tool = FitTextTool::default();
        tool.pointer(&cx, &at(PointerKind::Down, Point::new(400.0, 380.0)));
        let done = tool.pointer(&cx, &at(PointerKind::Up, Point::new(400.0, 380.0)));
        let params = exec(&done);
        assert_eq!((&params["path"], &params["distance"]), (&json!(compound.0), &json!(0.0)));
    }
}
