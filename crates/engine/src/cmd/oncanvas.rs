//! The `drawn` param of the commands that edit points and segments: their coordinates and offsets
//! are those of the canvas, where a blend can draw a key turned or away from where it is stored
//! ([`vectorcraft_doc::hit::drawn_transform`]).

use craft_geom::{Affine, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HeldKeys, drawn_transform};
use vectorcraft_doc::live::{envelope_grid, warp_grid};
use vectorcraft_doc::{Document, EnvelopeKind, GradientMesh, Node, NodeId, NodeKind};

use super::{finite_numbers, object_param, switch_or};
use crate::{Result, Session};

/// How close a converted point has to come to a point the object has for it to be that point: the
/// rounding of a turn and its inverse, far below what a drag can place.
const SAME: f64 = 1e-9;

/// Offset `d` on the canvas as an offset of where `id` is stored.
pub(crate) fn stored_offset(doc: &Document, id: NodeId, d: Vec2) -> Vec2 {
    let m = drawn_transform(doc, id);
    if m == Affine::IDENTITY { d } else { offset(m.inverse(), d) }
}

/// Offset `d` on the canvas as an offset of where an object is stored that `m`
/// ([`drawn_transform`]) takes to where it is drawn. One within the rounding of a turn is none.
pub(crate) fn stored_move(m: Affine, d: Vec2) -> Vec2 {
    if m == Affine::IDENTITY {
        d
    } else if d.hypot() <= SAME {
        Vec2::ZERO
    } else {
        offset(m.inverse(), d)
    }
}

/// Offset `d` turned and scaled by `m`.
fn offset(m: Affine, d: Vec2) -> Vec2 {
    (m.with_translation(Vec2::ZERO) * d.to_point()).to_vec2()
}

/// The anchor, handle end or mesh point of `n` that `q` is within rounding of, else `q`. A point
/// put where it is drawn already is then exactly where it is stored, and the edit changes nothing.
fn settled(n: &Node, q: Point) -> Point {
    let near = |at: &Point| at.distance(q) <= SAME;
    let on_path = || n.anchor_path().and_then(|path| path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out]).find(near));
    let on_grid = |m: &GradientMesh| m.points.iter().flat_map(|pt| std::iter::once(pt.p).chain(pt.handles.iter().map(|h| pt.p + *h))).find(near);
    let on_mesh = || match &n.kind {
        NodeKind::Mesh(m) => on_grid(m),
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::Mesh { rows, cols, points, handles } => envelope_grid(*rows, *cols, points, handles),
            EnvelopeKind::Warp { .. } => warp_grid(n),
            EnvelopeKind::TopObject { .. } => None,
        }
        .and_then(|m| on_grid(&m)),
        _ => None,
    };
    on_path().or_else(on_mesh).unwrap_or(q)
}

/// Run `f`, the command `cmd`, with the params `p`. With `drawn` true, its points (`x` and `y`,
/// `in`, `out`, `at`) and its offset (`dx` and `dy`) are where the canvas shows the object `id`: they
/// are given to `f` as stored coordinates, and the key that holds the object keeps its placement
/// ([`holding`]). A value `f` refuses is passed on as it is.
pub(crate) fn on_canvas(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut Session, &Value) -> Result<Value>) -> Result<Value> {
    if !switch_or(p, "drawn", false, cmd)? {
        return f(s, p);
    }
    let Some(id) = object_param(p, "id", cmd)? else { return f(s, p) };
    let doc = &s.doc()?.doc;
    let m = drawn_transform(doc, id);
    let Some(n) = doc.node(id).filter(|_| m != Affine::IDENTITY) else { return f(s, p) };
    let back = m.inverse();
    let mut q = p.clone();
    let number = |key: &str| p.get(key).and_then(Value::as_f64);
    if let (Some(x), Some(y)) = (number("x"), number("y")) {
        let at = settled(n, back * Point::new(x, y));
        (q["x"], q["y"]) = (json!(at.x), json!(at.y));
    }
    for key in ["in", "out", "at"] {
        if let Some([x, y]) = p.get(key).and_then(finite_numbers) {
            let at = settled(n, back * Point::new(x, y));
            q[key] = json!([at.x, at.y]);
        }
    }
    if let (Some(dx), Some(dy)) = (number("dx"), number("dy")) {
        let d = offset(back, Vec2::new(dx, dy));
        (q["dx"], q["dy"]) = (json!(d.x), json!(d.y));
    }
    holding(s, [id], |s| f(s, &q))
}

/// `p` with 0 for a `dx` or `dy` left out, for a command that reads them so: a turn makes it part of
/// the other one.
pub(crate) fn with_whole_offset(p: &Value) -> Value {
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        for key in ["dx", "dy"] {
            o.entry(key).or_insert(json!(0.0));
        }
    }
    q
}

/// Run `f`, the command `cmd`, with the params `p`, with the turned blend keys that hold the object
/// `id` keeping their placement ([`holding`]): for an edit that takes no coordinates.
pub(crate) fn keeping_turn(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut Session, &Value) -> Result<Value>) -> Result<Value> {
    let id = object_param(p, "id", cmd)?;
    holding(s, id, |s| f(s, p))
}

/// Run the edit `f` makes of the objects `ids` with the turned blend keys that hold them keeping
/// the placement they are drawn in ([`HeldKeys`]), in the same undo step.
pub(crate) fn holding<T>(s: &mut Session, ids: impl IntoIterator<Item = NodeId>, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let held = HeldKeys::of(&s.doc()?.doc, ids);
    if held.is_empty() {
        return f(s);
    }
    s.held_keys = Some(held);
    let result = f(s);
    s.held_keys = None;
    result
}
