//! The `drawn` param of the commands that edit points and segments or transform objects: their
//! coordinates, offsets and matrices are those of the canvas, where a blend can draw a key turned
//! or away from where it is stored ([`vectorcraft_doc::hit::drawn_transform`]).

use std::borrow::Cow;
use std::collections::HashMap;

use craft_geom::{Affine, PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HeldKeys, drawn_document, drawn_transform, drawn_transforms};
use vectorcraft_doc::live::{envelope_grid, warp_grid};
use vectorcraft_doc::{Document, EnvelopeKind, GradientMesh, Node, NodeId, NodeKind, Scaling, Selection};

use super::{finite_numbers, object_param, switch_or};
use crate::{DocState, Result, Session};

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

/// The transform `xf` of what the canvas shows of `id` as a transform of where it is stored. A move
/// stays an exact move.
pub(crate) fn stored_transform(doc: &Document, id: NodeId, xf: Affine) -> Affine {
    stored_transform_in(drawn_transform(doc, id), xf)
}

pub(crate) fn stored_transform_in(m: Affine, xf: Affine) -> Affine {
    if m == Affine::IDENTITY {
        xf
    } else if xf.with_translation(Vec2::ZERO) == Affine::IDENTITY {
        Affine::translate(stored_move(m, xf.translation()))
    } else {
        m.inverse() * xf * m
    }
}

/// Whether the transform params `p` give their matrix, origin and bounds on the canvas (`drawn`,
/// which [`super::check_switches`] has checked).
pub(crate) fn is_drawn(p: &Value) -> bool {
    super::bool_or(p, "drawn", false)
}

/// Sets `drawn` in `p`, the params of a tool's preview `cmd` in the canvas's coordinates, when `cmd`
/// takes it and a blend of `doc` draws one of the objects it edits ([`edited_on_canvas`]) away from
/// where it is stored.
pub(crate) fn mark_drawn(cmd: &str, p: &mut Value, doc: &Document, selection: &Selection) {
    let edited = edited_on_canvas(cmd, p, selection);
    let Some(params) = p.as_object_mut().filter(|params| !params.contains_key("drawn")) else { return };
    if !drawn_transforms(doc, edited).is_empty() {
        params.insert("drawn".into(), Value::Bool(true));
    }
}

/// Whether a blend of `doc` places one of the objects `ids` in another way than a blend of `began` did.
/// An object that `doc` does not hold is left out.
pub(crate) fn placed_anew(mut ids: Vec<NodeId>, began: &Document, doc: &Document) -> bool {
    ids.retain(|id| doc.node(*id).is_some());
    let placements = |doc: &Document| -> HashMap<NodeId, Affine> { drawn_transforms(doc, ids.iter().copied()).into_iter().collect() };
    placements(began) != placements(doc)
}

/// Returns the objects that `cmd` edits ([`edited_objects`]). Returns an empty list for a command that does not take
/// `drawn`.
pub(crate) fn edited_on_canvas(cmd: &str, p: &Value, selection: &Selection) -> Vec<NodeId> {
    if !super::find_command(cmd).is_some_and(|spec| super::plugin_call::takes_param(spec, "drawn")) {
        return vec![];
    }
    edited_objects(cmd, p, selection)
}

/// Scalar parameters that name required objects for a drag.
pub(crate) fn drag_object_keys(cmd: &str) -> &'static [&'static str] {
    match cmd {
        "object.objectsOnPath.moveMember" => &["id", "group", "member", "target"],
        _ => &["id"],
    }
}

/// Returns the named objects and any selection the command also uses.
pub(crate) fn edited_objects(cmd: &str, p: &Value, selection: &Selection) -> Vec<NodeId> {
    let Some(params) = p.as_object() else { return vec![] };
    let ids = params.get("ids").and_then(Value::as_array).into_iter().flatten();
    let keys = drag_object_keys(cmd).iter().filter_map(|key| params.get(*key));
    let items = params.values().filter_map(Value::as_array).flatten().filter_map(|item| item.get("id"));
    let mut edited: Vec<NodeId> = keys.chain(ids).chain(items).filter_map(Value::as_u64).map(NodeId).collect();
    if edited.is_empty() || cmd == "path.moveAnchors" {
        edited.extend(selection.objects.iter().chain(selection.anchors.keys()).copied());
    }
    edited
}

/// The active document for measuring the objects `ids` of a command with the params `p`: with
/// [`is_drawn`], with those objects where the canvas shows them ([`drawn_document`]), and the
/// selection too unless `p` names its objects.
pub(crate) fn measured_doc<'a>(st: &'a DocState, p: &Value, ids: &[NodeId]) -> Cow<'a, Document> {
    if !is_drawn(p) {
        return Cow::Borrowed(&*st.doc);
    }
    let selected = st.selection.objects.iter().chain(st.selection.anchors.keys());
    let selected = selected.filter(|_| p.get("ids").is_none_or(Value::is_null));
    drawn_document(&st.doc, ids.iter().chain(selected).copied())
}

/// Offset `d` turned and scaled by `m`.
fn offset(m: Affine, d: Vec2) -> Vec2 {
    (m.with_translation(Vec2::ZERO) * d.to_point()).to_vec2()
}

/// The anchor, handle end or mesh point of `n` that `q` is within rounding of, else `q`. A point
/// put where it is drawn already is then exactly where it is stored, and the edit changes nothing.
fn settled(n: &Node, q: Point) -> Point {
    let near = |at: &Point| at.distance(q) <= SAME;
    let on_anchors = |path: &PathData| path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out]).find(near);
    let on_path = || n.anchor_path().and_then(|path| on_anchors(&path));
    let on_grid = |m: &GradientMesh| m.points.iter().flat_map(|pt| std::iter::once(pt.p).chain(pt.handles.iter().map(|h| pt.p + *h))).find(near);
    let on_mesh = || match &n.kind {
        NodeKind::Mesh(m) => on_grid(m),
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::Mesh { rows, cols, points, handles } => envelope_grid(*rows, *cols, points, handles).and_then(|m| on_grid(&m)),
            EnvelopeKind::Warp { .. } => warp_grid(n).and_then(|m| on_grid(&m)),
            EnvelopeKind::TopObject { path, .. } => on_anchors(path),
        },
        _ => None,
    };
    on_path().or_else(on_mesh).unwrap_or(q)
}

/// Convert a drawn point to stored coordinates and preserve exact existing points.
pub(super) fn stored_point(n: &Node, transform: Affine, point: Point) -> Point {
    if transform == Affine::IDENTITY { point } else { settled(n, transform.inverse() * point) }
}

/// The points of `n` that the pieces of `path.quickPen`'s params `p` can end on, each where `m` draws
/// it and as it is stored: the first point of the subpath drawn on and the last one kept.
fn piece_joints(n: &Node, m: Affine, p: &Value) -> Vec<(Point, Point)> {
    let index = |key: &str| p.get(key).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok());
    let Some(sp) = n.path_data().and_then(|pd| pd.subpaths.get(index("subpath").unwrap_or(0))) else { return vec![] };
    let last = index("keep").unwrap_or(sp.anchors.len()).saturating_sub(1);
    [0, last].into_iter().filter_map(|i| sp.anchors.get(i)).map(|a| (m * a.p, a.p)).collect()
}

/// Takes the end of a piece, `{x, y, …}` or `[x, y, …]`, back by `back`, or to the stored point of
/// the one of `joints` it ends on. One without both numbers stays as it is.
fn to_stored(piece: &mut Value, back: Affine, joints: &[(Point, Point)]) {
    let stored = |x: &Value, y: &Value| {
        let q = Point::new(x.as_f64()?, y.as_f64()?);
        Some(joints.iter().find(|(drawn, _)| drawn.distance(q) <= SAME).map_or_else(|| back * q, |(_, stored)| *stored))
    };
    match piece {
        Value::Array(xy) => {
            if let [x, y, ..] = xy.as_mut_slice()
                && let Some(at) = stored(x, y)
            {
                (*x, *y) = (json!(at.x), json!(at.y));
            }
        }
        Value::Object(o) => {
            if let Some(at) = o.get("x").zip(o.get("y")).and_then(|(x, y)| stored(x, y)) {
                o.extend([("x".to_owned(), json!(at.x)), ("y".to_owned(), json!(at.y))]);
            }
        }
        _ => {}
    }
}

/// Run `f`, the command `cmd`, with the params `p`. With `drawn` true, its points (`x` and `y`,
/// `in`, `out`, `at`, and the ends of its `pieces`) and its offset (`dx` and `dy`) are where the
/// canvas shows the object `id`: they are given to `f` as stored coordinates, and the key that holds
/// the object keeps its placement ([`holding`]). A value `f` refuses is passed on as it is.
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
        let at = stored_point(n, m, Point::new(x, y));
        (q["x"], q["y"]) = (json!(at.x), json!(at.y));
    }
    for key in ["in", "out", "at"] {
        if let Some([x, y]) = p.get(key).and_then(finite_numbers) {
            let at = settled(n, back * Point::new(x, y));
            q[key] = json!([at.x, at.y]);
        }
    }
    if let Some(pieces) = q.get_mut("pieces").and_then(Value::as_array_mut) {
        let joints = piece_joints(n, m, p);
        for piece in pieces {
            to_stored(piece, back, &joints);
        }
    }
    if let (Some(dx), Some(dy)) = (number("dx"), number("dy")) {
        let d = offset(back, Vec2::new(dx, dy));
        (q["dx"], q["dy"]) = (json!(d.x), json!(d.y));
    }
    holding(s, [id], |s| f(s, &q))
}

/// Run `f`, the command `cmd`, with the params `p`, with the turned blend keys that hold the object
/// `id` keeping their placement ([`holding`]): for an edit that takes no coordinates.
pub(crate) fn keeping_turn(s: &mut Session, p: &Value, cmd: &str, f: impl FnOnce(&mut Session, &Value) -> Result<Value>) -> Result<Value> {
    let id = object_param(p, "id", cmd)?;
    holding(s, id, |s| f(s, p))
}

/// The way new art goes from where it is drawn on the canvas to where the container that takes it
/// stores its contents ([`drawing_into`]).
#[derive(Clone, Copy)]
pub(crate) struct CanvasArt(Affine);

impl CanvasArt {
    /// Takes `n`, drawn on the canvas, to where the container stores it, so that the canvas shows it
    /// where it was drawn. `d` is the document that it goes into.
    pub(crate) fn store(self, d: &Document, n: &mut Node) {
        if self.0 != Affine::IDENTITY {
            let xf = self.0.inverse();
            super::object::DrawnGradients::default().pin(d, n, xf, Scaling::default());
            n.transform(xf, false);
        }
    }
}

/// Run `f`, an edit that puts new art drawn on the canvas into `container` (`None`: the art stays at
/// the coordinates it has). `f` puts each new object through [`CanvasArt::store`] before it goes in.
/// The turned blend keys that hold the container keep their placement ([`holding`]).
pub(crate) fn drawing_into<T>(s: &mut Session, container: Option<NodeId>, f: impl FnOnce(&mut Session, CanvasArt) -> Result<T>) -> Result<T> {
    let m = match container {
        Some(id) => drawn_transform(&s.doc()?.doc, id),
        None => Affine::IDENTITY,
    };
    holding(s, container, |s| f(s, CanvasArt(m)))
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
