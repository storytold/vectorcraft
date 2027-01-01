//! Type on a path's brackets: selected type on a path shows a start, a centre and an end bracket
//! with the Selection and Direct Selection tools, and so does text fitted to a path
//! ([`crate::fit_text`]) when the group that holds both is selected. Dragging the start or end bracket sets where the
//! type begins or ends along its path; dragging the centre bracket slides the type along the path
//! (its brackets with it) and, dragged across the path, flips the type to the other side
//! (Cmd/Ctrl held: it only slides). Each drag is one undo step of `type.pathOptions`. The tools
//! draw the brackets from the same geometry they hit-test. A press within [`HIT_PX`] of a bracket
//! takes the nearest one, and the bracket a press would take draws thicker under the pointer. In
//! the Selection tool, which loads text from ports, the nearer of a bracket and a text port takes a
//! press (and the highlight); Direct Selection has no ports, so a bracket within reach always takes
//! it there. With more than 10,000 type on a path objects selected, they neither draw nor hit-test
//! any bracket. With Smart Guides › Angle Ticks for Type on a Path on (off by default) and Smart
//! Guides on, dragging a bracket of type on a circle or an ellipse shows the pie widgets' angle
//! ticks around the path and snaps the bracket to a tick within Snapping Tolerance
//! ([`crate::angle_ticks`]), with its angle next to the pointer while Measurement Labels is on.

use craft_geom::kurbo::{Line, ParamCurveNearest};
use craft_geom::{Affine, ArcPath, Point, Vec2};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextKind};

use crate::angle_ticks::{Oval, TICK_DEG, reaches, turn};
use crate::{Action, Overlay, PointerEvent, ToolContext};

/// How far a bracket reaches (screen px): up from the path on the type's side, down across it,
/// and the foot of the start and end brackets along the path, into the type's span.
const UP_PX: f64 = 14.0;
const DOWN_PX: f64 = 4.0;
const FOOT_PX: f64 = 4.0;
/// How far past the path (screen px) the centre bracket goes before the type flips.
const FLIP_PX: f64 = 6.0;
/// How near (screen px) a press must be to a bracket to take it.
const HIT_PX: f64 = 8.0;
/// The stroke width (screen px) of the bracket under the pointer; the others are hairlines.
const HOT_WIDTH: f32 = 2.5;
/// The most points the tools draw for the brackets of a selection, the same number as the canvas's
/// limit on the anchor points it outlines (`OVERLAY_MAX_ANCHORS` in `crates/ui-egui/src/canvas.rs`).
/// Past it the tools neither draw nor hit-test any bracket.
const MAX_POINTS: usize = 100_000;
/// The points the tools draw for one type on a path's brackets: the two ends of each of the five
/// lines.
const POINTS_EACH: usize = 10;
/// The points along a closed path, evenly spaced by length, that the test for a circle or an
/// ellipse measures.
const OVAL_SAMPLES: usize = 720;
/// How far (a fraction of its radius toward the point) each of those points may lie from the
/// ellipse.
const OVAL_TOL: f64 = 2e-3;
/// How near (a fraction of the path's length) the other bracket a snap may not place a bracket:
/// [`TextKind::path_span`] reads a start and an end less than 1e-9 apart as a full turn.
const MIN_GAP: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bracket {
    Start,
    Centre,
    End,
}

impl Bracket {
    /// Hit-test order: the centre bracket first, then the start one (a closed path's span with
    /// no end of its own has both ends at the start).
    const ALL: [Bracket; 3] = [Bracket::Centre, Bracket::Start, Bracket::End];
}

/// The brackets of a selected type on a path.
#[derive(Clone, Debug)]
pub struct Brackets {
    pub id: NodeId,
    /// Text space → document.
    xf: Affine,
    /// The path in text space.
    arc: ArcPath,
    /// [`TextKind::path_span`].
    span: (f64, f64),
    /// [`TextKind::path_text_start`]: below 0 when the type starts before an open path's start.
    text_start: f64,
    /// The end bracket was placed (not the end of the path, or once round it).
    end_set: bool,
    /// How many contours (subpaths) the path has.
    contours: usize,
}

impl Brackets {
    /// The brackets of the selected type on a path the tools can edit (outside perspective).
    pub fn of(cx: &ToolContext) -> Vec<Self> {
        shown(cx).filter_map(|id| Self::of_node(cx, id)).collect()
    }

    fn of_node(cx: &ToolContext, id: NodeId) -> Option<Self> {
        let n = cx.doc.node(id).filter(|n| n.extras().perspective.is_none() && cx.doc.is_editable(id))?;
        let NodeKind::Text(t) = &n.kind else { return None };
        let TextKind::OnPath { path, end, .. } = &t.kind else { return None };
        let det = t.xf.determinant();
        let arc = ArcPath::new(path);
        if !det.is_finite() || det.abs() < 1e-12 || arc.is_empty() {
            return None;
        }
        let span = t.kind.path_span()?;
        let text_start = t.kind.path_text_start().unwrap_or(span.0);
        Some(Self { id, xf: t.xf, arc, span, text_start, end_set: end.is_some(), contours: path.subpaths.len() })
    }

    /// Where bracket `b` stands, as a fraction of the path's length (past 1 round a closed path).
    fn at(&self, b: Bracket) -> f64 {
        match b {
            Bracket::Start => self.span.0,
            Bracket::Centre => (self.span.0 + self.span.1) * 0.5,
            Bracket::End => self.span.1,
        }
    }

    /// The point at fraction `f` of the path, the path's direction there and the side the type
    /// stands on, in document space.
    fn frame(&self, f: f64) -> (Point, Vec2, Vec2) {
        let (p, dir) = self.arc.at(f * self.arc.len());
        let unit = |v: Vec2| {
            let w = self.xf * v.to_point() - self.xf * Point::ZERO;
            w / w.hypot().max(1e-12)
        };
        // Glyphs stand on the left of the path's direction (y down): their top faces (dir.y, -dir.x).
        (self.xf * p, unit(dir), unit(Vec2::new(dir.y, -dir.x)))
    }

    /// The lines that draw bracket `b` at `zoom` (screen px per point).
    fn lines(&self, b: Bracket, zoom: f64) -> Vec<(Point, Point)> {
        let px = 1.0 / zoom.max(1e-9);
        let (p, dir, up) = self.frame(self.at(b));
        let top = p + up * UP_PX * px;
        let stem = (p - up * DOWN_PX * px, top);
        match b {
            Bracket::Centre => vec![stem],
            Bracket::Start => vec![stem, (top, top + dir * FOOT_PX * px)],
            Bracket::End => vec![stem, (top, top - dir * FOOT_PX * px)],
        }
    }

    /// How far (document units) bracket `b` is from `p`.
    fn distance(&self, b: Bracket, p: Point, zoom: f64) -> f64 {
        self.lines(b, zoom).into_iter().map(|(a, c)| Line::new(a, c).nearest(p, 1e-9).distance_sq.sqrt()).fold(f64::INFINITY, f64::min)
    }

    /// The bracket nearest `p` within `tol` (document units), and how far it is.
    fn hit(&self, p: Point, zoom: f64, tol: f64) -> Option<(Bracket, f64)> {
        Bracket::ALL.into_iter().map(|b| (b, self.distance(b, p, zoom))).filter(|(_, d)| *d <= tol).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The fraction of the path's length nearest document point `p`.
    fn fraction_at(&self, p: Point) -> Option<f64> {
        self.arc.fraction_at(self.xf.inverse() * p)
    }

    /// The point at fraction `f` of a closed path's length, in document space (`f` past 1 or
    /// below 0 goes round the path).
    fn point_at(&self, f: f64) -> Point {
        self.xf * self.arc.at(f.rem_euclid(1.0) * self.arc.len()).0
    }

    /// The circle or ellipse the path draws in the document, when it is one closed contour and is
    /// one, with the path's own point at each angle tick.
    fn fit(&self) -> Option<Fit> {
        if self.contours != 1 || !self.arc.is_closed() {
            return None;
        }
        let points: Vec<Point> = (0..OVAL_SAMPLES).map(|i| self.point_at(i as f64 / OVAL_SAMPLES as f64)).collect();
        let oval = Oval::through(&points, OVAL_TOL)?;
        let angles: Vec<f64> = points.iter().map(|p| oval.angle_toward(*p)).collect();
        // The path goes once round the center, always the same way.
        let steps: Vec<f64> = (0..angles.len()).map(|i| turn(angles[i], angles[(i + 1) % angles.len()])).collect();
        let one_way = steps.iter().all(|s| *s > 0.0) || steps.iter().all(|s| *s < 0.0);
        if !one_way || (steps.iter().sum::<f64>().abs() - 360.0).abs() > 1.0 {
            return None;
        }
        let ticks = (0..360)
            .step_by(TICK_DEG as usize)
            .map(|deg| {
                let deg = f64::from(deg);
                let f = self.on_ray(&oval, deg, &angles)?;
                Some((deg, f, self.point_at(f)))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Fit { oval, ticks })
    }

    /// The fraction of the path's length where the ray from `oval`'s center at angle `deg` meets
    /// the path, found between two of `angles`, the angles of the path's points at even steps
    /// along it.
    fn on_ray(&self, oval: &Oval, deg: f64, angles: &[f64]) -> Option<f64> {
        let n = angles.len();
        let off = |a: f64| turn(deg, a);
        let i = (0..n).find(|&i| {
            let (a, b) = (off(angles[i]), off(angles[(i + 1) % n]));
            a == 0.0 || (a.signum() != b.signum() && (a - b).abs() < 90.0)
        })?;
        let step = 1.0 / n as f64;
        let (mut lo, mut hi) = (i as f64 * step, (i + 1) as f64 * step);
        let side = off(angles[i]);
        if side == 0.0 {
            return Some(lo);
        }
        for _ in 0..50 {
            let mid = 0.5 * (lo + hi);
            if off(oval.angle_toward(self.point_at(mid))).signum() == side.signum() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some((0.5 * (lo + hi)).rem_euclid(1.0))
    }
}

/// The circle or ellipse a type path draws, and for each angle tick from 0° on, its angle and the
/// path's own point there (as a fraction of the path's length and in the document).
#[derive(Clone, Debug)]
struct Fit {
    oval: Oval,
    ticks: Vec<(f64, f64, Point)>,
}

impl Fit {
    /// The tick at angle `deg`, a multiple of [`TICK_DEG`].
    fn tick(&self, deg: f64) -> Option<&(f64, f64, Point)> {
        let i = (deg.rem_euclid(360.0) / f64::from(TICK_DEG)).round() as usize % self.ticks.len().max(1);
        self.ticks.get(i)
    }
}

/// The type on a path whose brackets show: what is selected, and in each selected group the text
/// fitted to a path of that group.
fn shown<'a>(cx: &ToolContext<'a>) -> impl Iterator<Item = NodeId> + 'a {
    let (doc, selection) = (cx.doc, cx.selection);
    let selected = selection.objects.iter().filter_map(|id| doc.node(*id));
    let fitted = move |n: &&std::sync::Arc<vectorcraft_doc::Node>| vectorcraft_doc::fitted_text::fitted(n).is_some() && !selection.contains(n.id);
    selected.flat_map(move |n| {
        let own = matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, TextKind::OnPath { .. }));
        let children = if let NodeKind::Group { children, .. } = &n.kind { children.as_slice() } else { &[] };
        own.then_some(n.id).into_iter().chain(children.iter().filter(fitted).map(|n| n.id))
    })
}

/// Whether the selection shows the brackets of more than [`MAX_POINTS`] / [`POINTS_EACH`] type on
/// a path objects, in perspective or not (counting stops there).
fn too_many(cx: &ToolContext) -> bool {
    shown(cx).nth(MAX_POINTS / POINTS_EACH).is_some()
}

/// The selected type on a path's bracket nearest `p` within [`HIT_PX`], and how far it is.
fn bracket_at(cx: &ToolContext, p: Point) -> Option<(Brackets, Bracket, f64)> {
    Brackets::of(cx)
        .into_iter()
        .filter_map(|b| {
            let (which, d) = b.hit(p, cx.zoom, cx.tol(HIT_PX))?;
            Some((b, which, d))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
}

/// How far (document units) the bracket of the selected type on a path under `p` is from it; None
/// when no bracket is within reach.
pub fn bracket_distance(cx: &ToolContext, p: Point) -> Option<f64> {
    if too_many(cx) {
        return None;
    }
    bracket_at(cx, p).map(|(_, _, d)| d)
}

/// Is `p` within reach of a bracket of the selected type on a path, ports or not (Direct
/// Selection, which takes no clicks on ports)?
pub fn near_bracket(cx: &ToolContext, p: Point) -> bool {
    bracket_distance(cx, p).is_some()
}

/// Is `p` over a bracket of the selected type on a path, nearer than any text port (a start
/// bracket and an in port sit side by side: the nearer takes the press)? For the Selection tool,
/// which loads text from ports.
pub fn over_bracket(cx: &ToolContext, p: Point) -> bool {
    bracket_distance(cx, p).is_some_and(|d| crate::text::port_near(cx, p).is_none_or(|(_, _, port)| d <= port))
}

/// The brackets of the selected type on a path, in their layer's colour: the one under `hover`
/// thicker (the caller passes only a hover that would take the bracket), or the one `drag` moves.
pub fn overlays(cx: &ToolContext, hover: Option<Point>, drag: Option<&BracketDrag>) -> Vec<Overlay> {
    if too_many(cx) {
        return vec![];
    }
    let hot = match drag {
        Some(d) => Some((d.brackets.id, d.which)),
        None => hover.and_then(|p| bracket_at(cx, p)).map(|(b, which, _)| (b.id, which)),
    };
    let mut out = vec![];
    for b in Brackets::of(cx) {
        let color = cx.doc.layer_color(b.id);
        for which in Bracket::ALL {
            let lines = b.lines(which, cx.zoom);
            if hot == Some((b.id, which)) {
                let mut path = craft_geom::kurbo::BezPath::new();
                for (a, c) in lines {
                    path.move_to(a);
                    path.line_to(c);
                }
                out.push(Overlay::Path { path, color, width: HOT_WIDTH, dashed: false });
            } else {
                out.extend(lines.into_iter().map(|(a, b)| Overlay::Line { a, b, color, dashed: false }));
            }
        }
    }
    if let Some(d) = drag {
        out.extend(d.tick_overlays(cx));
    }
    out
}

/// Dragging a bracket of type on a path.
#[derive(Clone, Debug)]
pub struct BracketDrag {
    brackets: Brackets,
    which: Bracket,
    start: Point,
    /// How far the bracket stands from where the press found it ([`Self::on_resized`]): the drag keeps that offset.
    offset: Vec2,
    /// Where the press was along the path (a fraction of its length).
    grab: f64,
    began: bool,
    /// The circle or ellipse the path draws and its ticks on the path (None inside when it draws
    /// neither), measured at the first drag update with Angle Ticks for Type on a Path on; None
    /// before.
    fit: Option<Option<Fit>>,
    /// The dragged bracket's angle on [`Self::fit`]'s ellipse in the last preview, with Smart
    /// Guides on, and where the pointer was.
    angle: Option<(f64, Point)>,
}

impl BracketDrag {
    /// Start a drag when the press `ev` is on a bracket of the selected type on a path, nearer than
    /// any text port (the Selection tool, [`over_bracket`]).
    pub fn hit(cx: &ToolContext, ev: &PointerEvent) -> Option<Self> {
        if !over_bracket(cx, ev.pos) {
            return None;
        }
        Self::hit_any(cx, ev)
    }

    /// Start a drag when the press `ev` is within reach of a bracket, ports or not (Direct
    /// Selection, [`near_bracket`]).
    pub fn hit_any(cx: &ToolContext, ev: &PointerEvent) -> Option<Self> {
        if too_many(cx) {
            return None;
        }
        let (brackets, which, _) = bracket_at(cx, ev.pos)?;
        let grab = brackets.fraction_at(ev.pos)?;
        Some(Self { brackets, which, start: ev.pos, offset: Vec2::ZERO, grab, began: false, fit: None, angle: None })
    }

    /// The drag of the same bracket on the path as it is `now`, for a press that also resized it
    /// ([`crate::Tool::press_shown`]).
    pub fn on_resized(self, now: &ToolContext) -> Self {
        let Some(brackets) = Brackets::of_node(now, self.brackets.id) else { return self };
        let stands = |b: &Brackets| b.frame(b.at(self.which)).0;
        let offset = stands(&brackets) - stands(&self.brackets);
        let grab = brackets.fraction_at(self.start + offset).unwrap_or(self.grab);
        Self { brackets, offset, grab, ..self }
    }

    pub fn drag(&mut self, cx: &ToolContext, p: Point, cmd: bool) -> Vec<Action> {
        let mut out = vec![];
        if !self.began {
            if p.distance(self.start) < cx.tol(3.0) {
                return out;
            }
            self.began = true;
            out.push(Action::Begin("Move Type on a Path".into()));
        }
        let p = p + self.offset;
        let Some(u) = self.brackets.fraction_at(p) else { return out };
        let placed = self.snapped(cx, p, u);
        out.push(Action::Preview("type.pathOptions".into(), self.params(cx, p, u, placed, cmd)));
        out
    }

    /// The pointer's fraction `u` along the path, moved so that the dragged bracket lands on the
    /// path's point at the angle tick nearest where `u` puts it, with Smart Guides on, on type on a
    /// circle or an ellipse, when that point lies within Snapping Tolerance. The start and end
    /// brackets do not snap onto or past each other. Records the bracket's angle for the readout.
    fn snapped(&mut self, cx: &ToolContext, p: Point, u: f64) -> f64 {
        self.angle = None;
        if !cx.smart_guides || !cx.type_path_angle_ticks {
            return u;
        }
        let b = &self.brackets;
        // Measure the circle or ellipse on the first request, then borrow its ticks for every drag.
        let Some(fit) = self.fit.get_or_insert_with(|| b.fit()).as_ref() else { return u };
        let oval = fit.oval;
        let (s, e) = b.span;
        // Where the bracket goes (a fraction past 1 or below 0 goes round the closed path).
        let moved = match self.which {
            Bracket::Start | Bracket::End => u,
            Bracket::Centre => {
                let d = u - self.grab;
                b.at(Bracket::Centre) + d - d.round()
            }
        };
        let angle = |f: f64| oval.angle_toward(b.point_at(f));
        let here = angle(moved);
        // The other bracket's fraction along the path.
        let other: Option<f64> = match self.which {
            Bracket::Start if b.end_set => Some(e),
            Bracket::End => Some(s),
            _ => None,
        };
        let others = other.map(angle);
        // Whether fraction `f` lies within [`MIN_GAP`] of the path's length of the other bracket.
        let touches = |f: f64| {
            other.is_some_and(|o| {
                let gap = (f - o).rem_euclid(1.0);
                gap.min(1.0 - gap) < MIN_GAP
            })
        };
        // Of the ticks either side, the one whose point on the path lies nearer the bracket's, when
        // that is within Snapping Tolerance, neither the tick nor that point is on or past the
        // other bracket, and that point is not next to it.
        let (tol, at) = (cx.snap_tol(), b.point_at(moved));
        let below = (here / f64::from(TICK_DEG)).floor() * f64::from(TICK_DEG);
        let snap = [below, below + f64::from(TICK_DEG)]
            .into_iter()
            .filter_map(|deg| fit.tick(deg).map(|&(tick, f, q)| (tick, f, q.distance(at))))
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .filter(|&(tick, f, dist)| {
                tol > 0.0 && dist <= tol && !reaches(here, tick, others.as_slice()) && !reaches(here, angle(f), others.as_slice()) && !touches(f)
            });
        let Some((tick, f, _)) = snap else {
            self.angle = Some((here, p));
            return u;
        };
        self.angle = Some((tick, p));
        let mut delta = f - moved.rem_euclid(1.0);
        delta -= delta.round();
        match self.which {
            Bracket::Start | Bracket::End => (u + delta).rem_euclid(1.0),
            Bracket::Centre => u + delta,
        }
    }

    /// While the drag moves a bracket of type on a circle or an ellipse with Angle Ticks for Type
    /// on a Path and Smart Guides on: the angle ticks around the path, and with Measurement Labels
    /// on, the bracket's angle next to the pointer.
    fn tick_overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(fit) = self.fit.as_ref().and_then(Option::as_ref).filter(|_| self.began && cx.type_path_angle_ticks && cx.smart_guides) else {
            return vec![];
        };
        // Each tick starts outside the path's own point at its angle: the path can lie a little
        // outside the ellipse fitted to it.
        let mut out = fit.oval.ticks_outside(cx, |deg| fit.tick(deg).map_or_else(|| fit.oval.point_at(deg), |t| t.2));
        if let Some((angle, at)) = self.angle.filter(|_| cx.measurement_labels) {
            out.push(Overlay::Measure { p: at - self.offset, text: format!("{angle:.1}°") });
        }
        out
    }

    /// `type.pathOptions` params for the pointer at `p`, `pointer` along the path, with the dragged
    /// bracket placed for the pointer at `u` along it ([`Self::snapped`]).
    fn params(&self, cx: &ToolContext, p: Point, pointer: f64, u: f64, cmd: bool) -> Value {
        let b = &self.brackets;
        let closed = b.arc.is_closed();
        let (s, e) = b.span;
        let mut m = Map::new();
        m.insert("ids".into(), json!([b.id.0]));
        match self.which {
            // Open paths keep the start before the end. A bracket stays on the path, from 0 to 1.
            Bracket::Start => {
                m.insert("start".into(), json!(if closed { u } else { u.min(e) }.clamp(0.0, 1.0)));
            }
            Bracket::End => {
                m.insert("end".into(), json!(if closed { u } else { u.max(s) }.clamp(0.0, 1.0)));
            }
            Bracket::Centre => {
                let mut d = u - self.grab;
                if closed {
                    // The short way round.
                    d -= d.round();
                }
                let place = |x: f64| if closed { x.rem_euclid(1.0) } else { x.clamp(0.0, 1.0) };
                // Type that starts before an open path's start slides from there, and goes no
                // further before the path than it was: both brackets stay where they are.
                let lead = !closed && b.text_start < 0.0;
                if lead {
                    d = d.max(0.0);
                }
                let start = if lead { (b.text_start + d).min(1.0) } else { place(s + d) };
                m.insert("start".into(), json!(start));
                if b.end_set {
                    m.insert("end".into(), json!(if closed { place(e + d) } else { place(e + d).max(start) }));
                }
                // Across the path: the type flips to the other side.
                let (q, _, up) = b.frame(pointer);
                if !cmd && (p - q).dot(up) < -cx.tol(FLIP_PX) {
                    m.insert("flip".into(), json!(true));
                }
            }
        }
        Value::Object(m)
    }

    /// The drag has left the click: the bracket is moving along the path.
    pub fn adjusting(&self) -> bool {
        self.began
    }

    pub fn finish(self) -> Vec<Action> {
        if self.began { vec![Action::Commit] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use crate::{Cursor, Mods, PointerKind, Tool};
    use vectorcraft_doc::{Document, Selection};

    fn selected(id: NodeId) -> Selection {
        let mut s = Selection::default();
        s.add(id);
        s
    }

    fn preview(a: &[Action]) -> &Value {
        let Some(Action::Preview(c, v)) = a.last() else { panic!("no preview: {a:?}") };
        assert_eq!(c, "type.pathOptions");
        v
    }

    fn drag(cx: &ToolContext, from: Point, to: Point, mods: Mods) -> Vec<Action> {
        let mut d = BracketDrag::hit(cx, &PointerEvent::new(PointerKind::Down, from.x, from.y).with_mods(mods)).expect("a bracket");
        let a = d.drag(cx, to, mods.cmd);
        assert_eq!(a.first(), Some(&Action::Begin("Move Type on a Path".into())));
        assert_eq!(d.finish(), vec![Action::Commit]);
        a
    }

    #[test]
    fn brackets_stand_at_the_start_the_middle_and_the_end_of_the_span() {
        // A 300 pt path from (100, 300) with the type from 20 % on.
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let b = Brackets::of(&cx).pop().unwrap();
        let which = |p: Point| b.hit(p, 1.0, 2.0).map(|(w, _)| w);
        assert_eq!(which(Point::new(160.0, 290.0)), Some(Bracket::Start));
        assert_eq!(which(Point::new(280.0, 290.0)), Some(Bracket::Centre));
        assert_eq!(which(Point::new(400.0, 290.0)), Some(Bracket::End));
        assert_eq!(which(Point::new(220.0, 290.0)), None);
        // Drawn over the type's side of the path, with feet pointing into the span.
        let o = overlays(&cx, None, None);
        assert_eq!(o.len(), 5);
        assert!(o.contains(&Overlay::Line { a: Point::new(160.0, 286.0), b: Point::new(164.0, 286.0), color: d.layer_color(id), dashed: false }));
        // Nothing for unselected or other type.
        assert!(Brackets::of(&crate::testutil::cx(&d, &Selection::default(), &p)).is_empty());
        let (d2, area) = doc_with_area_type();
        let s2 = selected(area);
        assert!(Brackets::of(&crate::testutil::cx(&d2, &s2, &p)).is_empty());
    }

    /// 10,000 selected type on a path objects keep their brackets (100,000 points); with one more,
    /// the Selection and Direct Selection tools neither draw them nor start a drag or show the
    /// bracket cursor over them.
    #[test]
    fn more_than_ten_thousand_type_on_a_path_objects_show_no_brackets() {
        let (mut d, id) = doc_with_path_type();
        let l = d.layers[0].id;
        let kind = d.node(id).unwrap().kind.clone();
        let mut s = selected(id);
        let add = |d: &mut Document, s: &mut Selection, n: usize| {
            for _ in 0..n {
                let copy = d.alloc_id();
                d.insert(Some(l), usize::MAX, vectorcraft_doc::Node::new(copy, kind.clone())).unwrap();
                s.add(copy);
            }
        };
        add(&mut d, &mut s, 9_999);
        let p = paint();
        // On the start bracket of every copy (they all lie on the same path).
        let at = Point::new(160.0, 290.0);
        let press = PointerEvent::new(PointerKind::Down, at.x, at.y);
        let lines = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::Line { .. })).count();
        let tools = |cx: &ToolContext| -> Vec<(usize, Cursor)> {
            let select = crate::select::SelectionTool::default();
            let direct = crate::direct::DirectSelectionTool::new(false);
            let tools: [&dyn Tool; 2] = [&select, &direct];
            tools.iter().map(|t| (lines(&t.overlays(cx)), t.cursor(cx, at, Mods::default()))).collect()
        };
        {
            let cx = cx(&d, &s, &p);
            assert_eq!(overlays(&cx, None, None).len(), 50_000);
            assert!(over_bracket(&cx, at) && BracketDrag::hit(&cx, &press).is_some());
            assert_eq!(tools(&cx), vec![(50_000, Cursor::PathBracket); 2]);
        }
        add(&mut d, &mut s, 1);
        let cx = cx(&d, &s, &p);
        assert!(overlays(&cx, None, None).is_empty());
        assert!(!over_bracket(&cx, at) && BracketDrag::hit(&cx, &press).is_none());
        for (n, cursor) in tools(&cx) {
            assert_eq!(n, 0);
            assert_ne!(cursor, Cursor::PathBracket);
        }
    }

    #[test]
    fn dragging_the_centre_bracket_slides_the_type_and_across_the_path_flips_it() {
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let grab = Point::new(280.0, 295.0);
        // 60 pt along: 20 % further, the end (the end of the path) left alone.
        let v = preview(&drag(&cx, grab, Point::new(340.0, 295.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() - 0.4).abs() < 1e-6, "{v}");
        assert!(v.get("end").is_none() && v.get("flip").is_none(), "{v}");
        assert_eq!(v["ids"], json!([id.0]));
        // Below the path: flipped as well.
        let v = preview(&drag(&cx, grab, Point::new(250.0, 320.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() - 0.1).abs() < 1e-6 && v["flip"] == true, "{v}");
        // Cmd/Ctrl held: it only slides.
        let v = preview(&drag(&cx, grab, Point::new(250.0, 320.0), Mods { cmd: true, ..Mods::default() })).clone();
        assert!(v.get("flip").is_none(), "{v}");
    }

    /// Type that starts before its open path slides from where it starts, not from the path's start.
    #[test]
    fn dragging_the_center_bracket_slides_type_that_starts_before_the_path() {
        let (mut d, id) = doc_with_path_type();
        if let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind)
            && let TextKind::OnPath { start, .. } = &mut t.kind
        {
            *start = -0.25;
        }
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        // The center bracket stands in the middle of the brackets (the start bracket at the path's start).
        let v = preview(&drag(&cx, Point::new(250.0, 295.0), Point::new(280.0, 295.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() + 0.15).abs() < 1e-6, "{v}");
        // Back past where it started: it stays there, and so does a placed end bracket.
        let v = preview(&drag(&cx, Point::new(250.0, 295.0), Point::new(150.0, 295.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() + 0.25).abs() < 1e-6, "{v}");
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind)
            && let TextKind::OnPath { end, .. } = &mut t.kind
        {
            *end = Some(0.5);
        }
        let ended = crate::testutil::cx(&d, &s, &p);
        // The center bracket stands at 0.25 of the path, between the start bracket (0) and the end.
        let v = preview(&drag(&ended, Point::new(175.0, 295.0), Point::new(130.0, 295.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() + 0.25).abs() < 1e-6 && (v["end"].as_f64().unwrap() - 0.5).abs() < 1e-6, "{v}");
    }

    #[test]
    fn dragging_the_start_and_end_brackets_moves_them() {
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let v = preview(&drag(&cx, Point::new(160.0, 295.0), Point::new(130.0, 280.0), Mods::default())).clone();
        assert!((v["start"].as_f64().unwrap() - 0.1).abs() < 1e-6 && v.get("end").is_none(), "{v}");
        let v = preview(&drag(&cx, Point::new(400.0, 295.0), Point::new(340.0, 310.0), Mods::default())).clone();
        assert!((v["end"].as_f64().unwrap() - 0.8).abs() < 1e-6 && v.get("start").is_none(), "{v}");
        // The end stops at the start.
        let v = preview(&drag(&cx, Point::new(400.0, 295.0), Point::new(110.0, 300.0), Mods::default())).clone();
        assert!((v["end"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{v}");
    }

    /// A press takes a bracket within 8 screen px at any zoom, and not further.
    #[test]
    fn brackets_are_hit_within_eight_screen_pixels_at_any_zoom() {
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        for zoom in [0.25, 1.0, 8.0] {
            let mut cx = cx(&d, &s, &p);
            cx.zoom = zoom;
            let px = 1.0 / zoom;
            // The start bracket's stem stands at x 160, from 4 px below the path to 14 px above it.
            let near = |dx: f64| near_bracket(&cx, Point::new(160.0 - dx * px, 300.0 - 7.0 * px));
            assert!(near(7.5), "7.5 px beside the stem at zoom {zoom}");
            assert!(!near(9.0), "9 px beside the stem at zoom {zoom}");
        }
    }

    /// The bracket a press would take draws thicker under the pointer; elsewhere they are all
    /// hairlines.
    #[test]
    fn the_hovered_bracket_draws_thicker() {
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let hot = |o: &[Overlay]| o.iter().filter(|o| matches!(o, Overlay::Path { width, .. } if *width == HOT_WIDTH)).count();
        assert_eq!(hot(&overlays(&cx, Some(Point::new(400.0, 293.0)), None)), 1);
        assert_eq!(hot(&overlays(&cx, Some(Point::new(220.0, 250.0)), None)), 0);
        let mut t = crate::select::SelectionTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Move, 400.0, 293.0));
        assert_eq!(hot(&t.overlays(&cx)), 1);
        t.hover_ended(&cx);
        assert_eq!(hot(&t.overlays(&cx)), 0, "the highlight goes with the hover");
    }

    /// [`doc_with_path_type`]'s type on `path`, placed by `xf`, from 10 % of the path on, with its
    /// end bracket at `end`.
    fn doc_with_closed_path_type(path: craft_geom::PathData, xf: Affine, end: Option<f64>) -> (Document, NodeId) {
        let (mut d, id) = doc_with_path_type();
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.xf = xf;
            t.kind = TextKind::OnPath { path, start: 0.1, end };
        }
        (d, id)
    }

    /// Type on the circle of radius 100 about (300, 300). Its path starts at the left (180°) and
    /// runs clockwise on the page, so fraction `f` of it lies at 180° - 360° × `f`; `reversed`, it
    /// starts at the bottom (270°) and runs counterclockwise, at 270° + 360° × `f`.
    fn doc_with_circle_type(end: Option<f64>, reversed: bool) -> (Document, NodeId) {
        let mut path = craft_geom::shapes::ellipse(craft_geom::Rect::new(200.0, 200.0, 400.0, 400.0));
        if reversed {
            path.reverse();
        }
        doc_with_closed_path_type(path, Affine::IDENTITY, end)
    }

    /// The point at `deg` degrees counterclockwise from the right on the circle of radius `r` about
    /// (300, 300).
    fn on_circle(deg: f64, r: f64) -> Point {
        let t = deg.to_radians();
        Point::new(300.0 + r * t.cos(), 300.0 - r * t.sin())
    }

    /// The angle around (300, 300) of the point at fraction `f` of `cx`'s type path.
    fn circle_angle(cx: &ToolContext, f: f64) -> f64 {
        let p = Brackets::of(cx).pop().expect("type on a path").point_at(f);
        (300.0 - p.y).atan2(p.x - 300.0).to_degrees().rem_euclid(360.0)
    }

    /// A drag (with Direct Selection's reach) from `from` to `to`: the drag and its preview.
    fn drag_on(cx: &ToolContext, from: Point, to: Point) -> (BracketDrag, Value) {
        let mut d = BracketDrag::hit_any(cx, &PointerEvent::new(PointerKind::Down, from.x, from.y)).expect("a bracket");
        let a = d.drag(cx, to, false);
        assert_eq!(a.first(), Some(&Action::Begin("Move Type on a Path".into())));
        let v = preview(&a).clone();
        (d, v)
    }

    fn near_angle(got: f64, want: f64) -> bool {
        crate::angle_ticks::turn(got, want).abs() < 0.02
    }

    /// The angle ticks among `o`.
    fn ticks(o: &[Overlay], cx: &ToolContext) -> usize {
        o.iter().filter(|o| matches!(o, Overlay::Line { color, .. } if *color == cx.smart_guide_color)).count()
    }

    fn readout(o: &[Overlay]) -> Option<&str> {
        o.iter().find_map(|o| match o {
            Overlay::Measure { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    /// With Angle Ticks for Type on a Path on, each bracket of type on a circle snaps to the 5°
    /// tick nearest where it lands, within Snapping Tolerance; the start and end move alone and
    /// the center bracket moves both, by the same amount.
    #[test]
    fn brackets_on_a_circle_snap_to_angle_ticks() {
        let (d, id) = doc_with_circle_type(Some(0.3), false);
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        // The start bracket at 144°, toward 151°.
        let (_, v) = drag_on(&on, on_circle(144.0, 100.0), on_circle(151.0, 100.0));
        assert!(near_angle(circle_angle(&on, v["start"].as_f64().unwrap()), 150.0) && v.get("end").is_none(), "{v}");
        // The end bracket at 72°, toward 69.2°.
        let (_, v) = drag_on(&on, on_circle(72.0, 100.0), on_circle(69.2, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 70.0) && v.get("start").is_none(), "{v}");
        // The center bracket at 108°, pressed 2.5° past it and dragged on by 7.6°: the bracket
        // lands near 115.6° and snaps to 115°, though the pointer is nearer the tick at 120°.
        let (_, v) = drag_on(&on, on_circle(110.5, 105.0), on_circle(118.1, 100.0));
        let (start, end) = (v["start"].as_f64().unwrap(), v["end"].as_f64().unwrap());
        assert!(near_angle(circle_angle(&on, (start + end) / 2.0), 115.0), "{v}");
        assert!(((start - 0.1) - (end - 0.3)).abs() < 1e-9, "{v}");
        // Out of reach of a tick: the bracket follows the pointer.
        let (_, v) = drag_on(&on, on_circle(144.0, 100.0), on_circle(152.5, 100.0));
        assert!(near_angle(circle_angle(&on, v["start"].as_f64().unwrap()), 152.5), "{v}");
    }

    /// Off (the default), with Smart Guides off, or with no Snapping Tolerance, a bracket follows
    /// the pointer and no tick or angle shows.
    #[test]
    fn brackets_snap_only_with_the_preference_and_smart_guides_on() {
        let (d, id) = doc_with_circle_type(Some(0.3), false);
        let s = selected(id);
        let p = paint();
        let off = cx(&d, &s, &p);
        assert!(!off.type_path_angle_ticks, "off by default");
        for c in [
            off,
            ToolContext { type_path_angle_ticks: true, smart_guides: false, ..cx(&d, &s, &p) },
            ToolContext { type_path_angle_ticks: true, snapping_tolerance: 0.0, ..cx(&d, &s, &p) },
        ] {
            let (drag, v) = drag_on(&c, on_circle(144.0, 100.0), on_circle(151.0, 100.0));
            assert!(near_angle(circle_angle(&c, v["start"].as_f64().unwrap()), 151.0), "{v}");
            let o = overlays(&c, None, Some(&drag));
            if c.smart_guides && c.type_path_angle_ticks {
                assert_eq!(ticks(&o, &c), 72);
            } else {
                assert_eq!((ticks(&o, &c), readout(&o)), (0, None));
            }
        }
        // Turned on or off during a drag, the preference applies from the next update.
        let (off, on) = (cx(&d, &s, &p), ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) });
        let press = on_circle(144.0, 100.0);
        let mut drag = BracketDrag::hit_any(&off, &PointerEvent::new(PointerKind::Down, press.x, press.y)).unwrap();
        let mut start = |c: &ToolContext| circle_angle(&on, preview(&drag.drag(c, on_circle(151.0, 100.0), false))["start"].as_f64().unwrap());
        assert!(near_angle(start(&off), 151.0) && near_angle(start(&on), 150.0) && near_angle(start(&off), 151.0));
        assert_eq!(ticks(&overlays(&off, None, Some(&drag)), &off), 0);
        drag.drag(&on, on_circle(151.0, 100.0), false);
        assert_eq!(ticks(&overlays(&on, None, Some(&drag)), &on), 72);
    }

    /// A drag shows a tick every 5° around the circle and, with Measurement Labels on, the
    /// bracket's angle next to the pointer; nothing before it leaves the click.
    #[test]
    fn a_bracket_drag_on_a_circle_shows_the_ticks_and_its_angle() {
        let (d, id) = doc_with_circle_type(Some(0.3), false);
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let press = on_circle(144.0, 100.0);
        let mut drag = BracketDrag::hit_any(&on, &PointerEvent::new(PointerKind::Down, press.x, press.y)).unwrap();
        assert_eq!(ticks(&overlays(&on, None, Some(&drag)), &on), 0, "no ticks before the drag leaves the click");
        drag.drag(&on, on_circle(151.0, 100.0), false);
        let o = overlays(&on, None, Some(&drag));
        assert_eq!((ticks(&o, &on), readout(&o)), (72, Some("150.0°")));
        drag.drag(&on, on_circle(152.5, 100.0), false);
        assert_eq!(readout(&overlays(&on, None, Some(&drag))), Some("152.5°"));
        let quiet = ToolContext { measurement_labels: false, ..on };
        let o = overlays(&quiet, None, Some(&drag));
        assert_eq!((ticks(&o, &quiet), readout(&o)), (72, None));
    }

    /// The snap goes across 0°/360° and across the path's own start, and keeps the start and end
    /// brackets from landing on each other.
    #[test]
    fn bracket_snaps_wrap_and_stop_short_of_the_other_bracket() {
        let (d, id) = doc_with_circle_type(Some(0.3), false);
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let (_, v) = drag_on(&on, on_circle(72.0, 100.0), on_circle(1.5, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 0.0), "{v}");
        let (_, v) = drag_on(&on, on_circle(72.0, 100.0), on_circle(358.5, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 0.0), "{v}");
        // The path starts at 180°: either side of it, the start lands on it, as a fraction below 1.
        for deg in [178.6, 181.4] {
            let (_, v) = drag_on(&on, on_circle(144.0, 100.0), on_circle(deg, 100.0));
            let start = v["start"].as_f64().unwrap();
            assert!((0.0..1.0).contains(&start) && near_angle(circle_angle(&on, start), 180.0), "{deg}: {v}");
        }
        // The end bracket at 70°: the start does not snap onto it, nor the end onto the start.
        let (d, id) = doc_with_circle_type(Some(110.0 / 360.0), false);
        let s = selected(id);
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let (_, v) = drag_on(&on, on_circle(144.0, 100.0), on_circle(71.2, 100.0));
        assert!(near_angle(circle_angle(&on, v["start"].as_f64().unwrap()), 71.2), "{v}");
        let (_, v) = drag_on(&on, on_circle(70.0, 100.0), on_circle(142.8, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 142.8), "{v}");
        let (_, v) = drag_on(&on, on_circle(70.0, 100.0), on_circle(138.8, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 140.0), "{v}");
    }

    /// With the end bracket less than 1e-9 of the path's length past the 70° tick, the start does
    /// not snap to that tick: a start that close before the end makes the type run a full turn.
    #[test]
    fn a_snap_does_not_turn_the_span_into_a_full_turn() {
        let p = paint();
        let (d, id) = doc_with_circle_type(Some(0.3), false);
        let s = selected(id);
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let tick = Brackets::of(&on).pop().and_then(|b| b.fit()).and_then(|f| f.tick(70.0).copied()).expect("a circle");
        let end = tick.1 + 5e-10;
        let (d, id) = doc_with_circle_type(Some(end), false);
        let s = selected(id);
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let (_, v) = drag_on(&on, on_circle(144.0, 100.0), on_circle(71.2, 100.0));
        let start = v["start"].as_f64().unwrap();
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(200.0, 200.0, 400.0, 400.0));
        let (a, b) = TextKind::OnPath { path, start, end: Some(end) }.path_span().unwrap();
        assert!(b - a < 0.5, "a full turn: {v}");
        assert!(near_angle(circle_angle(&on, start), 71.2), "{v}");
    }

    /// A path that runs the other way round snaps the same, and the center bracket still flips the
    /// type across the path (Cmd/Ctrl held: it only slides).
    #[test]
    fn brackets_on_a_reversed_circle_snap_and_the_center_still_flips() {
        let (d, id) = doc_with_circle_type(Some(0.3), true);
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        // The end bracket at 18°, toward 21.2°.
        let (_, v) = drag_on(&on, on_circle(18.0, 100.0), on_circle(21.2, 100.0));
        assert!(near_angle(circle_angle(&on, v["end"].as_f64().unwrap()), 20.0), "{v}");
        // The center bracket at 342°, dragged outside the circle (the type stands inside it).
        let press = on_circle(342.0, 100.0);
        let mut drag = BracketDrag::hit_any(&on, &PointerEvent::new(PointerKind::Down, press.x, press.y)).unwrap();
        let flipped = preview(&drag.drag(&on, on_circle(346.5, 130.0), false)).clone();
        let (start, end) = (flipped["start"].as_f64().unwrap(), flipped["end"].as_f64().unwrap());
        assert!(flipped["flip"] == true && near_angle(circle_angle(&on, (start + end) / 2.0), 345.0), "{flipped}");
        assert!(preview(&drag.drag(&on, on_circle(346.5, 130.0), true)).get("flip").is_none());
        assert_eq!(drag.finish(), vec![Action::Commit], "one undo step");
    }

    /// On a turned ellipse, the ticks follow its axes: the bracket lands on a multiple of 5° in the
    /// ellipse's own angles.
    #[test]
    fn brackets_on_a_turned_ellipse_snap_to_its_own_angles() {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(-100.0, -50.0, 100.0, 50.0));
        let xf = Affine::translate((300.0, 300.0)) * Affine::rotate((-30.0f64).to_radians());
        let (d, id) = doc_with_closed_path_type(path, xf, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let at = |deg: f64| {
            let t = deg.to_radians();
            xf * Point::new(100.0 * t.cos(), -50.0 * t.sin())
        };
        let own = |f: f64| {
            let q = xf.inverse() * Brackets::of(&on).pop().unwrap().point_at(f);
            (-q.y / 50.0).atan2(q.x / 100.0).to_degrees().rem_euclid(360.0)
        };
        let b = Brackets::of(&on).pop().unwrap();
        let (drag, v) = drag_on(&on, b.point_at(b.at(Bracket::Start)), at(138.7));
        assert!(near_angle(own(v["start"].as_f64().unwrap()), 140.0), "{v}");
        assert_eq!(ticks(&overlays(&on, None, Some(&drag)), &on), 72);
    }

    /// On a circle of radius 1,000 pt at 6,400 %, where the path's curves lie up to about 0.27 pt
    /// outside a true circle, every tick still starts outside the path.
    #[test]
    fn ticks_start_outside_the_path_itself() {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(-700.0, -700.0, 1300.0, 1300.0));
        let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, zoom: 64.0, ..cx(&d, &s, &p) };
        let b = Brackets::of(&on).pop().unwrap();
        let from = b.point_at(b.at(Bracket::Start));
        let (drag, _) = drag_on(&on, from, from + Vec2::new(0.0, -2.0));
        let o = overlays(&on, None, Some(&drag));
        let c = Point::new(300.0, 300.0);
        let starts: Vec<Point> = o
            .iter()
            .filter_map(|o| match o {
                Overlay::Line { a, color, .. } if *color == on.smart_guide_color => Some(*a),
                _ => None,
            })
            .collect();
        assert_eq!(starts.len(), 72);
        for a in starts {
            let on_path = b.point_at(b.fraction_at(a).unwrap());
            assert!(a.distance(c) > on_path.distance(c) + 1e-6, "{a:?} is inside {on_path:?}");
        }
    }

    /// On an ellipse 2,000 by 40 pt at 6,400 %, a bracket snaps whenever the path's own point at a
    /// tick lies within Snapping Tolerance of where the bracket would land, and a snap never moves
    /// it farther than that.
    #[test]
    fn the_snap_tolerance_is_measured_on_the_path() {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(-700.0, 280.0, 1300.0, 320.0));
        let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, zoom: 64.0, ..cx(&d, &s, &p) };
        let tol = on.snap_tol();
        let b = Brackets::of(&on).pop().unwrap();
        let ticks: Vec<Point> = b.fit().expect("an ellipse").ticks.iter().map(|t| t.2).collect();
        let from = b.point_at(b.at(Bracket::Start));
        let mut drag = BracketDrag::hit_any(&on, &PointerEvent::new(PointerKind::Down, from.x, from.y)).unwrap();
        let (mut snaps, mut misses) = (0, 0);
        for i in 0..2000 {
            let f = 0.4 + 0.5 * f64::from(i) / 2000.0;
            let to = b.point_at(f);
            let unsnapped = b.point_at(b.fraction_at(to).unwrap());
            let landed = b.point_at(preview(&drag.drag(&on, to, false))["start"].as_f64().unwrap());
            assert!(landed.distance(unsnapped) <= tol + 1e-9, "{f}: moved {} past {tol}", landed.distance(unsnapped));
            let near = ticks.iter().map(|q| q.distance(unsnapped)).fold(f64::INFINITY, f64::min);
            if near < tol - 1e-9 {
                assert!(ticks.iter().any(|q| q.distance(landed) < 1e-9), "{f}: a tick {near} away, but no snap");
                snaps += 1;
            } else {
                misses += 1;
            }
        }
        assert!(snaps > 0 && misses > 0, "{snaps} {misses}");
    }

    /// An ellipse 200 by 100 pt stretched into a circle and turned 27° draws a circle on the page:
    /// its 0° is the page's right.
    #[test]
    fn a_stretched_and_turned_ellipse_that_draws_a_circle_measures_from_the_right() {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(-100.0, -50.0, 100.0, 50.0));
        let xf = Affine::translate((300.0, 300.0)) * Affine::rotate((-27.0f64).to_radians()) * Affine::scale_non_uniform(1.0, 2.0);
        let (d, id) = doc_with_closed_path_type(path, xf, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let fit = Brackets::of(&on).pop().unwrap().fit().expect("a circle");
        let right = fit.oval.point_at(0.0) - fit.oval.center;
        assert!(right.y.abs() < 1e-3 * right.x, "{fit:?}");
    }

    /// On long, thin ellipses, each tick marks the path where the ray from the center at its angle
    /// meets it, so the mark, the snap and the angle shown agree.
    #[test]
    fn ticks_lie_on_their_rays() {
        let mut fitted = 0;
        for h in [5.0, 10.0, 20.0, 50.0] {
            let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(-700.0, 300.0 - h, 1300.0, 300.0 + h));
            let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
            let s = selected(id);
            let p = paint();
            let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
            let Some(fit) = Brackets::of(&on).pop().unwrap().fit() else { continue };
            fitted += 1;
            for &(deg, _, q) in &fit.ticks {
                let got = fit.oval.angle_toward(q);
                assert!(crate::angle_ticks::turn(deg, got).abs() < 1e-6, "{h}: the {deg}° tick is at {got}°");
            }
        }
        assert!(fitted >= 2, "{fitted}");
    }

    /// Type on one contour that goes twice round a circle shows no ticks and does not snap.
    #[test]
    fn brackets_on_a_path_twice_round_a_circle_do_not_snap() {
        let ring =
            |r: f64| craft_geom::shapes::ellipse(craft_geom::Rect::new(300.0 - r, 300.0 - r, 300.0 + r, 300.0 + r)).subpaths[0].anchors.to_vec();
        let mut anchors = ring(100.0);
        anchors.extend(ring(100.05));
        let path = craft_geom::PathData { subpaths: vec![craft_geom::SubPath::new(anchors, true)] };
        let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let b = Brackets::of(&on).pop().unwrap();
        let to = b.point_at(0.12);
        let (drag, v) = drag_on(&on, b.point_at(b.at(Bracket::Start)), to);
        assert!((v["start"].as_f64().unwrap() - b.fraction_at(to).unwrap()).abs() < 1e-9, "{v}");
        let o = overlays(&on, None, Some(&drag));
        assert_eq!((ticks(&o, &on), readout(&o)), (0, None));
    }

    /// Type on a path of two closed contours, even two circles almost on top of each other, shows
    /// no ticks and does not snap.
    #[test]
    fn brackets_on_a_path_of_two_contours_do_not_snap() {
        let mut path = craft_geom::shapes::ellipse(craft_geom::Rect::new(200.0, 200.0, 400.0, 400.0));
        path.subpaths.extend(craft_geom::shapes::ellipse(craft_geom::Rect::new(199.95, 199.95, 400.05, 400.05)).subpaths);
        let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let b = Brackets::of(&on).pop().unwrap();
        let to = b.point_at(0.12);
        let (drag, v) = drag_on(&on, b.point_at(b.at(Bracket::Start)), to);
        assert!((v["start"].as_f64().unwrap() - b.fraction_at(to).unwrap()).abs() < 1e-9, "{v}");
        let o = overlays(&on, None, Some(&drag));
        assert_eq!((ticks(&o, &on), readout(&o)), (0, None));
    }

    /// Type on a closed path that is not a circle or an ellipse shows no ticks and does not snap.
    #[test]
    fn brackets_on_other_closed_paths_do_not_snap() {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(200.0, 200.0, 400.0, 400.0));
        let (d, id) = doc_with_closed_path_type(path, Affine::IDENTITY, Some(0.3));
        let s = selected(id);
        let p = paint();
        let on = ToolContext { type_path_angle_ticks: true, ..cx(&d, &s, &p) };
        let b = Brackets::of(&on).pop().unwrap();
        let to = b.point_at(0.12);
        let (drag, v) = drag_on(&on, b.point_at(b.at(Bracket::Start)), to);
        assert!((v["start"].as_f64().unwrap() - b.fraction_at(to).unwrap()).abs() < 1e-9, "{v}");
        let o = overlays(&on, None, Some(&drag));
        assert_eq!((ticks(&o, &on), readout(&o)), (0, None));
    }

    /// A press on a bracket takes it rather than moving the type; where the in port sits beside the
    /// start bracket, the Selection tool gives a press nearer the port to the port (no bracket drag,
    /// cursor or highlight), while Direct Selection, which has no ports, takes the bracket.
    #[test]
    fn the_nearer_of_a_bracket_and_a_port_takes_a_selection_press() {
        let (d, id) = doc_with_path_type();
        let s = selected(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = crate::select::SelectionTool::default();
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 280.0, 296.0));
        let out = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 310.0, 296.0));
        assert!(out.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "type.pathOptions")), "{out:?}");
        // A point nearer the in port with the start bracket in reach.
        let mut between = None;
        for i in 0..400 {
            for j in 0..120 {
                let q = Point::new(130.0 + i as f64 * 0.1, 282.0 + j as f64 * 0.2);
                let Some((_, crate::text::Port::In, port)) = crate::text::port_near(&cx, q) else { continue };
                if bracket_distance(&cx, q).is_some_and(|b| port < b) {
                    between = Some(q);
                }
            }
        }
        let q = between.expect("a point nearer the in port with the start bracket in reach");
        let down = PointerEvent::new(PointerKind::Down, q.x, q.y);
        let hot = |o: &[Overlay]| o.iter().any(|o| matches!(o, Overlay::Path { width, .. } if *width == HOT_WIDTH));
        assert!(!over_bracket(&cx, q) && BracketDrag::hit(&cx, &down).is_none());
        let mut select = crate::select::SelectionTool::default();
        select.pointer(&cx, &PointerEvent::new(PointerKind::Move, q.x, q.y));
        assert!(!hot(&select.overlays(&cx)));
        assert_ne!(select.cursor(&cx, q, Mods::default()), Cursor::PathBracket);
        let mut direct = crate::direct::DirectSelectionTool::new(false);
        assert_eq!(direct.cursor(&cx, q, Mods::default()), Cursor::PathBracket);
        direct.pointer(&cx, &PointerEvent::new(PointerKind::Move, q.x, q.y));
        assert!(hot(&direct.overlays(&cx)));
        direct.pointer(&cx, &down);
        let out = direct.pointer(&cx, &PointerEvent::new(PointerKind::Drag, q.x + 30.0, q.y));
        assert!(out.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "type.pathOptions")), "{out:?}");
    }
}
