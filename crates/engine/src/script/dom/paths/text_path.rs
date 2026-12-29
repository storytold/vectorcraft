//! `TextFrame.textPath` and the `TextPath` it gives, as the help pages
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextFrameItem/> and
//! <https://ai-scripting.docsforadobe.dev/jsobjref/TextPath/> describe them.
//!
//! The path of area type or type on a path is part of the type, not an object of its own. A
//! `TextPath` holds its text frame's handle, and each read looks the frame up again. Its geometry is
//! the type path in document coordinates, which `path.setAnchors` changes, and its fill and stroke
//! are the type path's own, which the paint commands change with `typePaths: true`. The members it
//! shares with `PathItem` are the ones of [`super`].
//!
//! VectorCraft's own rules, which the help pages do not state:
//! - `textPath` throws for point type, and an error that says it is not available yet for type in
//!   perspective. A `TextPath` throws `Stale page item` once its frame is deleted or reverted or its
//!   type is point type.
//! - The type path keeps at least one subpath and at least two points in each.
//!   `setEntirePath` refuses fewer. A path left with fewer by `removeAll()` or `PathPoint.remove()`
//!   throws when its points are written, and keeps the points it had.
//! - `position`, `left`, `top`, `width` and `height` are those of the type path without its stroke.
//!   Setting one changes the path alone: the characters keep their size and flow again. `width` and
//!   `height` scale the path along the page's axes about its top-left corner.
//! - A size is at most [`MAX_SIZE`], on an infinite canvas too, and the path stays within the
//!   document's coordinate limit.
//! - A new height of area type's frame along the frame's own axes turns Auto Size off, as resizing
//!   the frame does. The height it has already leaves Auto Size on.
//! - Opening a closed path removes an end bracket before the start or within 1e-9 of the path's
//!   length after it, which leaves an open path no room for text, and moves a start at the path's
//!   end to its start.
//! - The points of a type path are selected together: `PathPoint.selected` selects or deselects the
//!   whole type path, so the last value assigned to any point is the value of all, and
//!   `selectedPathPoints` gives all its points or none. Selecting it is what a click on one of its
//!   anchors with the Direct Selection tool does. That tool keeps the corners of a frame picked one
//!   by one itself, outside the selection, so they read as the whole path.
//! - The type path fills by the nonzero rule and has no opacity or blend mode of its own, so
//!   `evenodd`, `opacity` and `blendingMode` read `false`, 100 and `BlendModes.NORMAL`. Assigning
//!   that value does nothing, and another one throws.

use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect};
use serde_json::json;
use vectorcraft_doc::{Node, TextKind};
use vectorcraft_js::{Data, HostError, HostMember, MemberInfo, host_ref};

use super::super::{
    Answer, BLEND_MODES, Coords, Described, Frame, Host, Item, Link, MAX_SIZE, STALE_ITEM, arg, boolean, class_text, command, coordinate, frame, get,
    handle_of, later, list_charge, named, node_of, num, number, on_doc, pair, point, point_get, point_method, point_property, property, returns,
    typed, with_doc,
};
use super::{edit_points_keeping, held_selected, node_arc, path_class, read_path};
use crate::{DocState, NodeId, NodeKind};

/// The fewest points a subpath of the type path has.
pub(super) const MIN_POINTS: usize = 2;

/// The error of `textPath` for point type.
pub const NO_TEXT_PATH: &str = "TextFrame.textPath is for area type and type on a path only";
/// The error of the path of type in perspective.
pub const IN_PERSPECTIVE: &str = "The path of type in perspective is not available yet";

/// The most type paths kept at a time, so a script that compares two paths point by point measures
/// each once.
const MAX_OUTLINES: usize = 4;

/// A type path the run read and the node it was measured from.
pub(in crate::script::dom) type Outline = (Arc<Node>, Rc<PathData>);

/// The type path of the type `n` in document coordinates: `None` for point type, for type in
/// perspective and for anything else.
pub(super) fn type_outline(n: &Node) -> Option<PathData> {
    match &n.kind {
        NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_outline(),
        _ => None,
    }
}

/// [`type_outline`] of the type `id`. The last [`MAX_OUTLINES`] are kept while the type's node is the
/// same one, so a loop over the points of a path measures it once. Measuring it is charged for its
/// points.
pub(super) fn outline(h: &Host, st: &DocState, id: NodeId) -> Result<Rc<PathData>, HostError> {
    let node = node_arc(&st.doc, id).ok_or_else(|| HostError::Error(STALE_ITEM.into()))?;
    if let Some((_, path)) = h.dom.text_outlines.borrow().iter().find(|(kept, _)| Arc::ptr_eq(kept, node)) {
        return Ok(path.clone());
    }
    if let NodeKind::Text(t) = &node.kind
        && let TextKind::Area { frame: path } | TextKind::OnPath { path, .. } = &t.kind
    {
        h.charge_call(list_charge(path.anchors().count()))?;
    }
    let path = type_outline(node).ok_or_else(|| {
        let why = if node.extras().perspective.is_some() { IN_PERSPECTIVE } else { STALE_ITEM };
        HostError::Error(why.into())
    })?;
    let path = Rc::new(path);
    let mut kept = h.dom.text_outlines.borrow_mut();
    if kept.len() >= MAX_OUTLINES {
        kept.remove(0);
    }
    kept.push((node.clone(), path.clone()));
    Ok(path)
}

/// The type whose path the `TextPath` `this` is.
pub(super) fn this_text_path(h: &Host, a: &[Data]) -> Result<Item, HostError> {
    let Some(handle) = handle_of(arg(a, 0), "TextPath") else { return Err(HostError::Type("this is not a TextPath".into())) };
    let stale = || HostError::Error(STALE_ITEM.into());
    let (doc, id) = node_of(h, &handle).ok_or_else(stale)?;
    with_doc(h, doc, |_, st| if path_class(&st.doc, id) == "TextPath" { outline(h, st, id).map(|_| Item { doc, id }) } else { Err(stale()) })
}

/// Checks that the `TextPath` `this` is still there.
pub(in crate::script::dom) fn check(h: &Host, a: &[Data]) -> Result<(), HostError> {
    this_text_path(h, a).map(|_| ())
}

/// Whether the points of the type path `item` are selected, all together: its type is selected, as a
/// type path or as an object, or a group that holds it is. `None` for a `PathItem`, whose points are
/// selected one by one.
pub(super) fn points_selected(h: &Host, item: Item) -> Option<bool> {
    with_doc(h, item.doc, |_, st| {
        let sel = &st.selection;
        (path_class(&st.doc, item.id) == "TextPath").then(|| sel.contains(item.id) || held_selected(&st.doc, sel, item.id))
    })
}

/// `PathPoint.selected` of a point of the type path `item`: `on` selects the type path as a click on
/// one of its anchors with the Direct Selection tool does (`select.typePath`), next to the other
/// selected type paths, or adds the type to a selection that holds anything else (`select.add`).
/// Selected ruler guides count as something else, because `select.typePath` would deselect them.
/// Off deselects it (`select.remove`). The selection it has already runs no command. A type path
/// that cannot be selected, and taking one out of a selected group, throw an error. → whether a
/// command changed the selection.
pub(super) fn select_points(h: &Host, item: Item, on: bool) -> Result<bool, HostError> {
    if points_selected(h, item) == Some(on) {
        return Ok(false);
    }
    let (held, selectable, type_paths) = with_doc(h, item.doc, |_, st| {
        let sel = &st.selection;
        let locks = st.doc.locked_artboards();
        // `is_selectable` does not look at locked artboards while an object is isolated.
        let selectable = st.doc.is_editable_with(&locks, item.id) && crate::cmd::select::is_selectable(&st.doc, st.isolation, &locks, item.id);
        (held_selected(&st.doc, sel, item.id), selectable, sel.guides.is_empty() && (sel.is_empty() || sel.is_type_paths()))
    });
    let id = item.id.0;
    if held {
        return Err(HostError::Error(format!(
            "PathPoint.selected = PathPointSelection.NOSELECTION is not available yet on TextPath {id}: the group that holds it is selected"
        )));
    }
    if on && !selectable {
        return Err(HostError::Error(format!("Cannot select TextPath {id}")));
    }
    let (cmd, params) = match (on, type_paths) {
        (true, true) => ("select.typePath", json!({"ids": [id], "mode": "add"})),
        (true, false) => ("select.add", json!({"ids": [id]})),
        (false, _) => ("select.remove", json!({"ids": [id]})),
    };
    on_doc(h, item.doc.uid, false, |h| command(h, cmd, &params))?;
    Ok(true)
}

// ---- the members with one value ----

/// `evenodd`: `false`. The type path fills by the nonzero rule.
fn tp_evenodd(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    Ok(Data::Bool(false))
}

fn tp_set_evenodd(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    if boolean(arg(a, 1), "evenodd")? {
        return Err(HostError::Error("TextPath.evenodd can only be false: the path of type fills by the nonzero rule".into()));
    }
    Ok(Data::Undefined)
}

/// `opacity`: 100. The type path has no opacity of its own, and the text frame's changes the path
/// with its characters.
fn tp_opacity(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    Ok(num(100.0))
}

fn tp_set_opacity(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    let v = number(arg(a, 1), "opacity")?;
    if !(0.0..=100.0).contains(&v) {
        return Err(HostError::Range("opacity must be from 0 to 100".into()));
    }
    if v != 100.0 {
        return Err(HostError::Error(
            "TextPath.opacity can only be 100: set the opacity of the text frame, which changes the path and the characters together".into(),
        ));
    }
    Ok(Data::Undefined)
}

/// `blendingMode`: `BlendModes.NORMAL`. The type path has no blend mode of its own, as with
/// [`tp_opacity`].
fn tp_blending_mode(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    Ok(Data::String("BlendModes.NORMAL".into()))
}

fn tp_set_blending_mode(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    let mode = match arg(a, 1) {
        Data::String(s) => s.strip_prefix("BlendModes.").filter(|m| BLEND_MODES.iter().any(|(name, _)| name == m)),
        _ => None,
    };
    match mode {
        Some("NORMAL") => Ok(Data::Undefined),
        Some(_) => Err(HostError::Error(
            "TextPath.blendingMode can only be BlendModes.NORMAL: set the blendingMode of the text frame, which changes the path and the characters \
             together"
                .into(),
        )),
        None => Err(HostError::Type("blendingMode needs a BlendModes value".into())),
    }
}

/// `TextFrame.textPath`.
fn frame_text_path(h: &Host, a: &[Data]) -> Answer {
    let item = super::super::text::this_frame(h, a)?;
    with_doc(h, item.doc, |_, st| {
        let point_type =
            st.doc.node(item.id).is_some_and(|n| matches!(&n.kind, NodeKind::Text(t) if matches!(t.kind, vectorcraft_doc::TextKind::Point)));
        if point_type {
            return Err(HostError::Error(NO_TEXT_PATH.into()));
        }
        outline(h, st, item.id)?;
        Ok(host_ref("TextPath", &super::super::node_handle(h, st, item.id)))
    })
}

/// Reads a `PageItem` member of the text frame that has the path `this`.
fn of_frame(h: &Host, a: &[Data], member: fn(&Host, &[Data]) -> Answer) -> Answer {
    let item = this_text_path(h, a)?;
    let frame = with_doc(h, item.doc, |_, st| super::super::item_ref(h, st, item.id));
    member(h, &[frame])
}

/// `parent`: the layer or group the text frame is in.
fn tp_parent(h: &Host, a: &[Data]) -> Answer {
    of_frame(h, a, super::super::item_parent)
}

fn tp_editable(h: &Host, a: &[Data]) -> Answer {
    of_frame(h, a, super::super::item_editable)
}

fn tp_typename(h: &Host, a: &[Data]) -> Answer {
    check(h, a)?;
    Ok(Data::String("TextPath".into()))
}

// ---- the box of the path ----

/// The path `this` names, the box around it without its stroke, the frame of its document's
/// coordinates and the document's coordinate limit.
fn placed(h: &Host, a: &[Data]) -> Result<(Item, Rect, Frame, f64), HostError> {
    let item = this_text_path(h, a)?;
    let (bounds, frame, limit) = read_path(h, item, |st, _, pd| (pd.bounds(), frame(st), st.doc.coord_limit()))?;
    let bounds = bounds.ok_or_else(|| HostError::Error("the path has no points".into()))?;
    Ok((item, bounds, frame?, limit))
}

/// The top-left corner of the path in script coordinates.
fn corner(h: &Host, a: &[Data]) -> Result<[f64; 2], HostError> {
    let (_, r, f, _) = placed(h, a)?;
    Ok(f.to_script(h.dom.coords.get(), Point::new(r.x0, r.y0)))
}

/// Maps the path of `item`, whose box is `r`, with `xf`. A box past `limit` throws a range error that
/// names `what`, the member the script set.
fn transform(h: &Host, item: Item, r: Rect, xf: Affine, limit: f64, what: &str) -> Answer {
    let to = [xf * Point::new(r.x0, r.y0), xf * Point::new(r.x1, r.y1)];
    if to.iter().any(|p| p.x.abs() > limit || p.y.abs() > limit) {
        return Err(HostError::Range(format!("{what} would put the path outside the canvas")));
    }
    edit_points_keeping(h, item, true, |subs| {
        for an in subs.iter_mut().flat_map(|sp| sp.anchors.iter_mut()) {
            *an = an.transform(xf);
        }
    })?;
    Ok(Data::Undefined)
}

/// Moves the path so the top-left corner of its box is at `x` and `y` in script coordinates
/// (`None`: that one stays).
fn move_to(h: &Host, a: &[Data], x: Option<f64>, y: Option<f64>, what: &str) -> Answer {
    let (item, r, f, limit) = placed(h, a)?;
    let c: Coords = h.dom.coords.get();
    let now = f.to_script(c, Point::new(r.x0, r.y0));
    let to = f.to_document(c, [x.unwrap_or(now[0]), y.unwrap_or(now[1])]);
    let by = to - Point::new(r.x0, r.y0);
    if by.x.abs() <= 1e-9 && by.y.abs() <= 1e-9 {
        return Ok(Data::Undefined);
    }
    transform(h, item, r, Affine::translate(by), limit, what)
}

fn tp_position(h: &Host, a: &[Data]) -> Answer {
    Ok(pair(corner(h, a)?))
}

fn tp_set_position(h: &Host, a: &[Data]) -> Answer {
    let p = point(arg(a, 1), "position")?;
    move_to(h, a, Some(p[0]), Some(p[1]), "position")
}

fn tp_left(h: &Host, a: &[Data]) -> Answer {
    Ok(num(corner(h, a)?[0]))
}

fn tp_set_left(h: &Host, a: &[Data]) -> Answer {
    move_to(h, a, Some(coordinate(arg(a, 1), "left")?), None, "left")
}

fn tp_top(h: &Host, a: &[Data]) -> Answer {
    Ok(num(corner(h, a)?[1]))
}

fn tp_set_top(h: &Host, a: &[Data]) -> Answer {
    move_to(h, a, None, Some(coordinate(arg(a, 1), "top")?), "top")
}

/// Scales the path about its top-left corner to the `width` (or height) the script gives.
fn resize(h: &Host, a: &[Data], width: bool) -> Answer {
    let what = if width { "width" } else { "height" };
    let size = number(arg(a, 1), what)?;
    if size <= 0.0 || size > MAX_SIZE {
        return Err(HostError::Range(format!("{what} must be more than 0 and at most 3999856 points")));
    }
    let (item, r, _, limit) = placed(h, a)?;
    let now = if width { r.width() } else { r.height() };
    if (now - size).abs() < 1e-9 {
        return Ok(Data::Undefined);
    }
    if now <= 1e-9 {
        return Err(HostError::Error(format!("the path has no {what} to scale")));
    }
    let (sx, sy) = if width { (size / now, 1.0) } else { (1.0, size / now) };
    let at = Point::new(r.x0, r.y0).to_vec2();
    transform(h, item, r, Affine::translate(at) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-at), limit, what)
}

fn tp_width(h: &Host, a: &[Data]) -> Answer {
    Ok(num(placed(h, a)?.1.width()))
}

fn tp_set_width(h: &Host, a: &[Data]) -> Answer {
    resize(h, a, true)
}

fn tp_height(h: &Host, a: &[Data]) -> Answer {
    Ok(num(placed(h, a)?.1.height()))
}

fn tp_set_height(h: &Host, a: &[Data]) -> Answer {
    resize(h, a, false)
}

// ---- registration ----

/// `TextFrame.textPath`, for the class of text frames.
pub(in crate::script::dom) fn frame_member(l: &Link) -> (&'static str, HostMember, MemberInfo) {
    ("textPath", get(l, frame_text_path), typed("TextPath"))
}

/// The members of `TextPath`.
pub(super) fn members(l: &Link) -> Vec<Described> {
    let mut m = named(vec![
        ("typename", get(l, tp_typename), typed("string")),
        ("toString", class_text("TextPath"), returns("string", &[])),
        ("parent", get(l, tp_parent), typed("*")),
        ("editable", get(l, tp_editable), typed("boolean")),
        ("pathPoints", point_get(l, super::path_points), MemberInfo { collection: true, ..typed("PathPoints") }),
        ("closed", point_property(l, super::path_closed, super::path_set_closed), typed("boolean")),
        ("area", get(l, super::path_area), typed("number")),
        ("setEntirePath", point_method(l, super::path_set_entire), returns("undefined", &[("pathPoints", "Array")])),
        ("position", property(l, tp_position, tp_set_position), typed("Array")),
        ("left", property(l, tp_left, tp_set_left), typed("number")),
        ("top", property(l, tp_top, tp_set_top), typed("number")),
        ("width", property(l, tp_width, tp_set_width), typed("number")),
        ("height", property(l, tp_height, tp_set_height), typed("number")),
        ("selectedPathPoints", get(l, super::path_selected_points), typed("Array")),
        ("evenodd", property(l, tp_evenodd, tp_set_evenodd), typed("boolean")),
        ("opacity", property(l, tp_opacity, tp_set_opacity), MemberInfo { min: Some(0.0), max: Some(100.0), ..typed("number") }),
        ("blendingMode", property(l, tp_blending_mode, tp_set_blending_mode), typed("BlendModes")),
    ]);
    m.extend(super::paint_members(l));
    m.extend(["clipping", "guides", "note", "polarity", "resolution"].map(|n| later(l, "TextPath", n)));
    m
}
