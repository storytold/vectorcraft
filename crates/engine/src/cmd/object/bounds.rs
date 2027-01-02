use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::hit::{HeldKeys, drawn_transforms, placed_within};
use vectorcraft_doc::{AnchorRef, IdMap, RepeaterExtent, SymbolBoxes, TransformedMasks};

use super::align::choice;
use super::pixelgrid::{aligned_symbols, in_aligned_compound, keep_compound_aligned_at, snaps_in};
use super::spans::Spans;
use super::transform::{
    ExtentUse, KEY_OBJECT_EACH, TRANSFORM_SWITCHES, about, apply_bounds_transform, can_resize_repeater_extent, check_origin, extent_repeaters_in,
    rebuild_extent_outlines, repeater_extent, resize_type_area, scaling, scaling_options, transform_node, transforms_each_by, transforms_objects,
    transforms_ruler_guides, trial_scaling,
};
use super::{
    Affine, Document, EngineError, Node, NodeId, NodeKind, OrientedBox, PathData, Point, Rect, Result, Scaling, Session, Value, Vec2, bad, bool_or,
    check_numbers, check_switches, effects, f64_or, json, outermost, point_param, selected_roots_to_transform,
};
use crate::cmd::oncanvas::{is_drawn, measured_doc};
use crate::session::finish_snap_candidate;

pub(super) fn set_bounds(s: &mut Session, p: &Value) -> Result<Value> {
    let fit = selection_bounds_transform(s, p, 0.0)?;
    // Replaying a size that scales nothing here can scale objects of another size.
    if fit.sizing.is_some() {
        scaling(s, p);
        // Replay keeps the copy count choice even when this size needs no scale.
        let doc = &s.doc()?.doc;
        ExtentUse::of(doc, &doc.index_paths(fit.ids.iter().copied()), repeater_extent(s, p)).note(s);
    }
    let apply_params = bounds_apply_params(s, p, fit.sizing.as_ref());
    let warning = fit.sizing.as_ref().and_then(BoundsSize::flat_warning);
    let mut reply = apply_bounds_transform(s, fit.ids, fit.xf, &apply_params, fit.anchors, warns_on_snap(p))?;
    add_flat_warning(&mut reply, warning);
    Ok(reply)
}

/// The width or height, in points, that a size of 0 leaves art that has one. A side scaled to 0 keeps
/// no proportions to scale back from. This is the last decimal a length in points shows.
const LEAST_SIDE: f64 = 0.001;

/// A size that would leave a side shorter than this, in points, counts as 0. The pixel grid counts
/// two edges this near as one.
const COLLAPSED: f64 = 1e-6;

/// A side of the measured box this short, in points, has no length to scale.
const FLAT: f64 = 1e-9;

const SIDES: [&str; 2] = ["width", "height"];

/// A proportional size of 0 stops at this length, in points, for the shorter side.
const LEAST_LINKED_SIDE: f64 = 1e-5;

/// The scale that replaces one too small to scale back from.
#[derive(Clone, Copy)]
struct ScaleFloor {
    /// A scale of a smaller magnitude is replaced.
    below: f64,
    /// The magnitude it gets.
    least: f64,
}

impl ScaleFloor {
    /// `scale`, or this floor with its sign. A replaced 0 gives a positive scale.
    fn keep(self, scale: f64) -> f64 {
        // Adding 0 turns -0 into 0.
        if scale.abs() < self.below { self.least.copysign(scale + 0.0) } else { scale }
    }
}

/// The floors of the scales along each axis for art whose sides are `extent` long: a scale that leaves
/// a side shorter than [`COLLAPSED`] becomes the one that leaves [`LEAST_SIDE`], or 1 for a side
/// already as short. A flat side has none (0). The length of a side in `strokes` is a stroke's, which
/// scales by the square root of the two scales' product.
///
/// With `linked`, both axes take the floor of the longer side, so the art keeps its proportions. A
/// scale below it becomes one that also leaves the shorter side [`LEAST_LINKED_SIDE`].
fn scale_floors(extent: [f64; 2], strokes: [bool; 2], linked: bool) -> [ScaleFloor; 2] {
    // Art already shorter than `COLLAPSED` still scales down, until it is flat.
    let below = |side: f64| match side {
        side if side <= FLAT => 0.0,
        side if side <= COLLAPSED => FLAT / side,
        side => COLLAPSED / side,
    };
    // A side sized to its least length earlier can measure a rounding error more or less.
    const ERROR: f64 = 1e-6;
    let floor = |side: f64, length: f64| match side {
        side if side <= FLAT => 0.0,
        side if side <= length * (1.0 + ERROR) => 1.0,
        side => length / side,
    };
    if linked {
        let (longer, shorter) = (extent[0].max(extent[1]), extent[0].min(extent[1]));
        // Art that is thinner still counts as flat.
        let thin = if shorter < LEAST_LINKED_SIDE * (1.0 - ERROR) { 0.0 } else { floor(shorter, LEAST_LINKED_SIDE) };
        [ScaleFloor { below: below(longer), least: floor(longer, LEAST_SIDE).max(thin) }; 2]
    } else {
        std::array::from_fn(|axis| {
            let (below, least) = (below(extent[axis]), floor(extent[axis], LEAST_SIDE));
            if strokes[axis] { ScaleFloor { below: below * below, least: least * least } } else { ScaleFloor { below, least } }
        })
    }
}

/// `floors`, with lower ones for the sides in `lowered`, where a stroke that scales adds `margins`. The
/// stroke can supply most of a side, so a size other than 0 can need a scale that leaves little of the
/// art inside it. A side of the art itself (`geometric`) that has a length stays longer than [`FLAT`],
/// so a smaller size narrows the stroke as far as that allows. It also stays longer than the rounding
/// errors of its ends at the scales fitted to the size asked for (`sized`). A side that is only a
/// rounding error long as it is (`stored`) counts as flat.
fn floors_with_strokes(
    floors: [ScaleFloor; 2],
    geometric: [f64; 2],
    margins: [f64; 2],
    lowered: [bool; 2],
    stored: [f64; 2],
    sized: [f64; 2],
) -> [ScaleFloor; 2] {
    std::array::from_fn(|axis| {
        let ScaleFloor { below, least } = floors[axis];
        if !lowered[axis] || margins[axis] <= FLAT {
            return floors[axis];
        }
        let (flat, shortest) = (FLAT.max(2.0 * stored[axis]), (2.0 * FLAT).max(8.0 * sized[axis]));
        let thin = (COLLAPSED / margins[axis]).powi(2);
        let unflat = if geometric[axis] > flat { (shortest / geometric[axis]).min(1.0) } else { 0.0 };
        if unflat > thin { ScaleFloor { below: unflat, least: unflat } } else { ScaleFloor { below: below.min(thin), least } }
    })
}

/// The sides `p` gives a new length that cannot change, as they have nothing to scale.
fn flat_sides(p: &Value, requested: [f64; 2], current: [f64; 2], scalable: [bool; 2]) -> [bool; 2] {
    std::array::from_fn(|axis| given(p, SIDES[axis]) && !scalable[axis] && (requested[axis] - current[axis]).abs() > FLAT)
}

/// Add `warning` ([`BoundsSize::flat_warning`]) to a command's reply, after the warning it holds.
pub(crate) fn add_flat_warning(reply: &mut Value, warning: Option<&str>) {
    let Some(warning) = warning else { return };
    reply["warning"] = match reply.get("warning").and_then(Value::as_str) {
        Some(first) => json!(format!("{first} {warning}")),
        None => json!(warning),
    };
}

/// What `object.setBounds` does with its values ([`bounds_transform`]).
struct Bounds {
    ids: Vec<NodeId>,
    xf: Affine,
    anchors: bool,
    sizing: Option<BoundsSize>,
}

/// The sizes used by the fit, before pixel snapping.
struct BoundsSize {
    /// The measured box in the sizing basis used to resolve the request.
    frame: Rect,
    requested: [f64; 2],
    target: [f64; 2],
    /// Fixed visual margins that offset the Page geometry's grid of whole-point sizes.
    grid_offset: [f64; 2],
    /// The sides given a new length that stay as they are ([`flat_sides`]).
    flat: [bool; 2],
    /// The lengths of the sides without their preview margins.
    geometric: [f64; 2],
}

impl BoundsSize {
    fn unadjusted(frame: Rect, requested: [f64; 2]) -> Self {
        let geometric = [frame.width(), frame.height()];
        Self { frame, requested, target: requested, grid_offset: [0.0; 2], flat: [false; 2], geometric }
    }

    /// The warning for the sides that could not take the length given.
    fn flat_warning(&self) -> Option<&'static str> {
        match self.flat {
            [true, true] => Some("The selection has no width or height to scale, so its size stays the same."),
            [true, false] => Some("The selection has no width to scale, so its width stays the same."),
            [false, true] => Some("The selection has no height to scale, so its height stays the same."),
            [false, false] => None,
        }
    }
}

/// The command and params a previewed `object.setBounds` runs as, whether it reports pixel
/// alignment, and its [`BoundsSize::flat_warning`].
pub(crate) type BoundsRewrite = (String, Value, bool, Option<&'static str>);

/// A previewed `object.setBounds` that transforms objects runs as `object.transform` with the
/// transform [`bounds_transform`] finds for it, so the interaction commits that transform (Transform
/// Again repeats it, and the journal holds it). A bounding-box handle drag with Use Preview Bounds
/// previews `object.setBounds`. The objects are those `object.transform` transforms (a path of a
/// compound path selected on its own is one). Unless `clampPreview` is false, resizable axes use
/// a minimum scale of 1e-4, as with [`vectorcraft_tools::bbox::scale_for_drag`]. The box basis
/// applies that minimum only to nonnegative scales. `None` with anchors selected with
/// Direct Selection. An invalid fit is an error, so the preview cannot retry with a smaller
/// minimum. The rewrite keeps whether the preview should report pixel alignment and, when
/// `clampPreview` is false, the warning for a side with nothing to scale.
/// A request for a size of 0 on a measured side, after resolving proportional sizing, scales the whole
/// Repeater even though the fit clamps the scale.
pub(crate) fn bounds_rewrite(s: &Session, cmd: &str, params: &Value) -> Result<Option<BoundsRewrite>> {
    if cmd != "object.setBounds" {
        return Ok(None);
    }
    // Let Set Bounds report unknown keys, including keys the matrix command accepts.
    if !s.replaying() {
        s.check_params(cmd, params)?;
    }
    // Direct Selection applies its fitted anchors and whole objects in Set Bounds itself.
    if transforms_objects(params) && !bool_or(params, "copy", false) {
        let st = s.doc()?;
        if st.selection.anchors_box(&st.doc).is_some() {
            return Ok(None);
        }
    }
    let least = if bool_or(params, "clampPreview", true) { 1e-4 } else { 0.0 };
    let fit = selection_bounds_transform(s, params, least)?;
    if fit.anchors {
        return Ok(None);
    }
    let mut p = match bounds_apply_params(s, params, fit.sizing.as_ref()).into_owned() {
        Value::Object(p) => p,
        _ => Default::default(),
    };
    for k in ["x", "y", "width", "height", "reference", "proportional", "basis", "origin", "clampPreview"] {
        p.remove(k);
    }
    p.insert("matrix".into(), json!(fit.xf.as_coeffs()));
    // A handle drag, which clamps its preview, changes both sides without asking for a length of either.
    let warning = fit.sizing.as_ref().filter(|_| least == 0.0).and_then(BoundsSize::flat_warning);
    Ok(Some(("object.transform".into(), Value::Object(p), warns_on_snap(params), warning)))
}

impl Session {
    /// Checks whether the patched baseline needs a different resize matrix.
    pub(crate) fn resize_bounds_changed(&mut self) -> bool {
        let Some(st) = self.active_mut() else { return false };
        let Some(it) = &st.interaction else { return false };
        let (Some((cmd, request)), Some((_, preview))) = (&it.preview_request, &it.preview) else { return false };
        let (cmd, request, matrix) = (cmd.clone(), request.clone(), preview["matrix"].clone());
        let doc = std::mem::replace(&mut st.doc, it.doc.clone());
        let selection = std::mem::replace(&mut st.selection, (*it.selection).clone());
        let fit = bounds_rewrite(self, &cmd, &request);
        if let Some(st) = self.active_mut() {
            st.doc = doc;
            st.selection = selection;
        }
        !matches!(fit, Ok(Some((_, params, _, _))) if params["matrix"] == matrix)
    }
}

/// The transform that gives object `id` on its own the place and size `p` asks for, as
/// `object.setBounds` measures them (Use Preview Bounds, `strokes`, `reference`, `proportional`, `basis`),
/// whatever anchors are direct-selected. The art keeps at least 1e-4 of its width and height.
/// The fit scales Grid Repeaters whole, as the arrange commands that apply it do.
pub(crate) fn object_bounds_transform(s: &Session, p: &Value, id: NodeId) -> Result<Affine> {
    object_bounds_transform_keeping(s, p, id, 1e-4)
}

/// [`object_bounds_transform`] with the art keeping at least `least` of its width and height
/// (0: any scale the values ask for).
/// The fit scales Grid Repeaters whole, as the arrange commands that apply it do.
pub(crate) fn object_bounds_transform_keeping(s: &Session, p: &Value, id: NodeId, least: f64) -> Result<Affine> {
    let mut p = p.clone();
    if let Some(options) = p.as_object_mut() {
        options.insert("repeaterExtent".into(), json!(false));
    }
    bounds_transform(s, &p, vec![id], least, false).map(|fit| fit.xf)
}

/// How `object.setBounds` with params `p` changes the selection ([`bounds_transform`]). When each object
/// transforms about its own center ([`transforms_each_by`]), the values are the key object's, and every
/// selected object takes the transform that gives the key object those bounds.
fn selection_bounds_transform(s: &Session, p: &Value, least: f64) -> Result<Bounds> {
    let ids = selected_roots_to_transform(s)?;
    let Some(key) = transforms_each_by(s, p, &ids)? else { return bounds_transform(s, p, ids, least, true) };
    let fit = bounds_transform(s, p, vec![key], least, true)?;
    Ok(Bounds { ids, ..fit })
}

/// How `object.setBounds` with params `p` changes the objects `ids`. A scale that would leave the
/// art with a width or height below `least` of the one it has keeps `least` of it. With `anchors`,
/// direct-selected anchors are what changes.
///
/// Objects aligned to the pixel grid snap to it after the transform, each horizontal and vertical
/// edge to its nearest grid line, so a size that is not a whole number of points can come out up
/// to a point short or long. When the snapped size along a side given is more than half a point from the
/// fitted target, the objects are sized again for the nearest whole-point size and that transform is
/// kept when its snapped size is nearer. Page retries account for fixed visual margins when rounding
/// and keep the reflection.
fn bounds_transform(s: &Session, p: &Value, ids: Vec<NodeId>, least: f64, anchors: bool) -> Result<Bounds> {
    let first = bounds_transform_sized(s, p, ids, least, anchors, None)?;
    let Some(sizing) = first.sizing.as_ref() else { return Ok(first) };
    let BoundsSize { frame, requested, target, grid_offset, geometric, .. } = *sizing;
    if !transforms_objects(p) {
        return Ok(first);
    }
    let st = s.doc()?;
    // The pixel grid holds objects where they are stored, which says nothing of a size on the canvas.
    if matches!(measured_doc(st, p, &first.ids), Cow::Owned(_)) {
        return Ok(first);
    }
    let paths = st.doc.index_paths(first.ids.iter().copied());
    let (aligned, aligned_members) = pixel_aligned_art(st, &paths);
    if !aligned && aligned_members.is_empty() {
        return Ok(first);
    }
    let page = page_basis(p)?;
    let snap_params = bounds_apply_params(s, p, Some(sizing));
    let snapped = |xf, required_partners| {
        if first.anchors {
            snapped_anchor_box(s, &snap_params, xf, required_partners)
        } else {
            snapped_box(s, &snap_params, &first.ids, &paths, xf, page, required_partners)
        }
    };
    // The grid keeps straight edges apart. When it already holds the art at its least size, a size of 0,
    // or a page size inside fixed margins, is no edit.
    let least_asked = |axis: usize| {
        let (size, now) = (requested[axis], [frame.width(), frame.height()][axis]);
        !given(p, SIDES[axis]) || size == now || (0.0..=grid_offset[axis].max(0.0)).contains(&size)
    };
    let art_alone = !bool_or(p, "copy", false) && st.global_edit.is_none() && (st.selection.guides.is_empty() || !transforms_ruler_guides(p));
    let moves = given(p, "x") || given(p, "y");
    if aligned && art_alone && !moves && least_asked(0) && least_asked(1) {
        let after = if first.anchors {
            snapped_anchors(s, &snap_params, first.xf, None).and_then(|(after, selection)| {
                let b = effects::preview::checked_anchor_bounds_with(&selection, &after, s.bounds_measure()).ok().flatten()?;
                Some((after, b))
            })
        } else {
            snapped_art(s, &snap_params, &first.ids, &paths, first.xf, None).and_then(|(after, ids)| {
                let b = basis_box(&after, &ids, s.bounds_measure(), page).ok().flatten()?;
                Some((after, b.rect))
            })
        };
        // Margins that scale, such as a stroke's, can still take length off a side whose edges the grid holds.
        // Margins under 1 pt do not count, so that repeating the request is no edit, unless they are all the length
        // the side has.
        let shorter = |b: Rect| {
            (0..2).any(|axis| {
                let (now, after) = ([frame.width(), frame.height()][axis], [b.width(), b.height()][axis]);
                let margins = now - geometric[axis];
                let least = if geometric[axis] <= FLAT { COLLAPSED } else { 0.5 };
                given(p, SIDES[axis]) && now - after > least && (geometric[axis] <= FLAT || margins > 1.0 - COLLAPSED)
            })
        };
        let mut offset = None;
        let same = after.is_some_and(|(after, b)| {
            !shorter(b)
                && first.ids.iter().all(|&id| match (st.doc.node(id), after.node(id)) {
                    (Some(was), Some(now)) => same_shape(was, now, &mut offset),
                    _ => false,
                })
        });
        // Without an origin to move toward, the art stays where it is, though the snap could move it.
        if same && (point_param(p, "origin").is_none() || offset.is_none_or(|by: Vec2| by.hypot() <= COLLAPSED)) {
            return Ok(Bounds { xf: Affine::IDENTITY, ..first });
        }
    }
    let Some(b) = snapped(first.xf, (!aligned).then_some(&aligned_members)) else { return Ok(first) };
    let target = if page { target.map(f64::abs) } else { requested };
    let Some((size, counts)) = rounded_size(p, frame, b, requested, target, grid_offset, page) else { return Ok(first) };
    let size = if page { std::array::from_fn(|i| size[i].copysign(requested[i])) } else { size };
    // A rounded alternative can put an area frame out of range even when the first fit is valid.
    // It can also take a Global Edit member off the drawing area.
    let Ok(second) = bounds_transform_sized(s, p, first.ids.clone(), least, anchors, Some(size)) else { return Ok(first) };
    let miss = |b: Rect| counts[0] * (b.width() - target[0]).abs() + counts[1] * (b.height() - target[1]).abs();
    if snapped(second.xf, None).is_some_and(|nearer| miss(nearer) < miss(b)) { Ok(second) } else { Ok(first) }
}

/// The requests that fit the nearest whole-point targets and the axes used to compare them.
fn rounded_size(
    p: &Value,
    frame: Rect,
    b: Rect,
    requested: [f64; 2],
    [tw, th]: [f64; 2],
    [ow, oh]: [f64; 2],
    page: bool,
) -> Option<([f64; 2], [f64; 2])> {
    let [w, h] = if page { requested.map(f64::abs) } else { requested };
    // A side that the snap leaves within half a point of the size asked for is as near as whole sizes go.
    // A side not given is not rounded.
    let whole = |key: &str, size: f64, target: f64, got: f64, offset: f64| {
        if given(p, key) && size > 0.0 && (got - target).abs() > 0.5 + 1e-9 {
            // Round the geometry separately from its fixed margins, then convert back
            // to a positive request. A reflected fit adds its allowance again.
            let geometry = target - offset;
            let adjustment = geometry - size;
            size + (geometry.round().max(adjustment.floor() + 1.0) - geometry)
        } else {
            size
        }
    };
    let mut size = [whole("width", w, tw, b.width(), ow), whole("height", h, th, b.height(), oh)];
    // With `proportional`, the side given leads ([`wanted_size`]): the other keeps its proportion to it,
    // and only that side counts toward how near a size is. A width and height given in the
    // proportion the objects have (Replace with Top Object's proportional fit, Sort Objects by area)
    // keep that proportion too, led by the side the snap leaves further off.
    // Infer a shared scale from the signed requests so a one-axis reflection stays independent.
    let (scaled_w, scaled_h) = (requested[0] * frame.height(), requested[1] * frame.width());
    let in_proportion = given(p, "width") && given(p, "height") && (scaled_w - scaled_h).abs() <= 1e-6 * scaled_w.abs().max(scaled_h.abs());
    let lead = if bool_or(p, "proportional", false) {
        if given(p, "width") && w > 0.0 {
            Some(0)
        } else if given(p, "height") && h > 0.0 {
            Some(1)
        } else {
            None
        }
    } else if in_proportion {
        Some(if (b.width() - tw).abs() >= (b.height() - th).abs() { 0 } else { 1 })
    } else {
        None
    };
    // Only the sides given count toward how near a size is.
    let weight = |key: &str| if given(p, key) { 1.0 } else { 0.0 };
    let mut counts = [weight("width"), weight("height")];
    match lead {
        Some(0) if w > 0.0 => (size[1], counts) = (h * size[0] / w, [1.0, 0.0]),
        Some(1) if h > 0.0 => (size[0], counts) = (w * size[1] / h, [0.0, 1.0]),
        _ => {}
    }
    (size != [w, h]).then_some((size, counts))
}

/// Whether `now` has the shape of `was`, moved by the `offset` that every part compared so far moved by.
/// Art other than paths and their groups is compared by its bounds.
fn same_shape(was: &Node, now: &Node, offset: &mut Option<Vec2>) -> bool {
    if let (Some(from), Some(to)) = (was.children(), now.children()) {
        return matches!(was.kind, NodeKind::Group { .. } | NodeKind::Compound { .. })
            && from.len() == to.len()
            && from.iter().zip(to).all(|(was, now)| same_shape(was, now, offset));
    }
    let points = |n: &Node| -> Option<Vec<Point>> {
        match n.path_data() {
            Some(path) => Some(path.anchors().flat_map(|(_, _, a)| [a.p, a.h_in, a.h_out]).collect()),
            None => n.geometric_bounds().map(|b| vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)]),
        }
    };
    let (Some(from), Some(to)) = (points(was), points(now)) else { return false };
    from.len() == to.len()
        && from.into_iter().zip(to).all(|(was, now)| {
            let by = now - was;
            (by - *offset.get_or_insert(by)).hypot() <= COLLAPSED
        })
}

/// Measure the selected anchors and whole objects after the edit, pixel snapping and attachment placement.
fn snapped_anchor_box(s: &Session, p: &Value, xf: Affine, required_partners: Option<&HashSet<NodeId>>) -> Option<Rect> {
    let (after, selection) = snapped_anchors(s, p, xf, required_partners)?;
    effects::preview::checked_anchor_bounds_with(&selection, &after, s.bounds_measure()).ok().flatten()
}

/// The document and selection that [`snapped_anchor_box`] measures.
fn snapped_anchors(
    s: &Session,
    p: &Value,
    xf: Affine,
    required_partners: Option<&HashSet<NodeId>>,
) -> Option<(Arc<Document>, vectorcraft_doc::Selection)> {
    let st = s.doc().ok()?;
    let mut after = st.doc.clone();
    let mut selection = st.selection.clone();
    let sc = trial_scaling(s, p, xf, &st.doc, &st.doc.index_paths(selection.whole()));
    let interpolate = xf.as_coeffs()[..4] == [1.0, 0.0, 0.0, 1.0] && bool_or(p, "interpolate", s.prefs.interpolate_control_points && !s.replaying());
    if xf != Affine::IDENTITY {
        crate::cmd::path::transform_selected(Arc::make_mut(&mut after), &st.selection, &mut selection, &Default::default(), xf, sc, interpolate)
            .ok()?;
        finish_bounds_candidate(st, &mut after, &mut selection, required_partners)?;
    } else if required_partners.is_some() {
        return None;
    }
    Some((after, selection))
}

/// Whether the resized art can snap, and which Global Edit members could snap if reached by the trial.
fn pixel_aligned_art(st: &crate::DocState, paths: &IdMap<Vec<usize>>) -> (bool, HashSet<NodeId>) {
    let d = &st.doc;
    let snaps = snaps_in(d);
    if paths.values().any(|q| snaps(q)) {
        return (true, HashSet::new());
    }
    // Snapping a propagated partner can move a connector selected for the resize.
    let members = st.global_edit.as_ref().map_or_else(HashSet::new, |ge| {
        d.index_paths(ge.members.iter().map(|&(id, _)| id)).into_iter().filter_map(|(id, q)| snaps(&q).then_some(id)).collect()
    });
    (false, members)
}

impl Session {
    /// Whether the pixel grid would hold pixel-aligned art of the selection back when an arrow nudge moves it by
    /// `delta` on the canvas: the snap after the move leaves an anchor or a symbol instance no farther along than it
    /// was. The nudge is tried on a copy of the document, and only when the selection can snap.
    pub fn pixel_grid_holds_nudge(&self, delta: Vec2) -> bool {
        self.nudge_held(delta).unwrap_or(false)
    }

    fn nudge_held(&self, delta: Vec2) -> Option<bool> {
        let st = self.active()?;
        let ids = outermost(&st.doc, st.selection.objects.clone());
        let paths = st.doc.index_paths(ids.iter().copied());
        if !pixel_aligned_art(st, &paths).0 {
            return Some(false);
        }
        let mut after = st.doc.clone();
        let mut selection = st.selection.clone();
        crate::cmd::path::move_drawn(Arc::make_mut(&mut after), &mut selection, delta, self.prefs.interpolate_control_points).ok()?;
        let keys = HeldKeys::of(&st.doc, ids.iter().copied());
        finish_snap_candidate(st, &mut after, &mut selection, None, Some(&keys)).ok()?;
        let symbols = aligned_symbols(&st.doc);
        let editing = st.doc.symbol_edit.as_ref().filter(|edit| st.doc.symbol_pixel_aligned(&edit.symbol)).map(|edit| edit.layer);
        // The points are compared where the canvas draws them: a blend can draw a key turned or away from where it is stored.
        let frames = |doc: &Document| drawn_transforms(doc, ids.iter().copied()).into_iter().collect::<HashMap<_, _>>();
        let (drawn_from, drawn_to) = (frames(&st.doc), frames(&after));
        Some(ids.iter().any(|id| {
            let Some(path) = paths.get(id) else { return false };
            let (Some(was), Some(now)) = (st.doc.node_at(path), after.node_at(path)) else { return false };
            let frame = |frames: &HashMap<NodeId, Affine>| frames.get(id).copied().unwrap_or(Affine::IDENTITY);
            let in_symbol = editing.is_some_and(|layer| st.doc.layer_of(*id) == Some(layer));
            let trial = Trial { from: frame(&drawn_from), to: frame(&drawn_to), by: delta, in_symbol };
            if let Some(anchors) = st.selection.anchors.get(id) {
                let (Some(from), Some(to), Some(moved)) = (was.path_data(), now.path_data(), selection.anchors.get(id)) else { return false };
                let points = |path: &PathData, at: &BTreeSet<AnchorRef>| -> Vec<Point> {
                    at.iter().filter_map(|&(si, ai)| Some(path.subpaths.get(si)?.anchors.get(ai)?.p)).collect()
                };
                return trial.held_back(&points(from, anchors), &points(to, moved));
            }
            trial.art_held_back(was, now, in_aligned_compound(&st.doc, path), &symbols)
        }))
    }
}

/// A move by `by` on the canvas tried on an object, with what draws the object's stored points before and after it.
struct Trial {
    from: Affine,
    to: Affine,
    by: Vec2,
    /// The object is art of a pixel-aligned symbol being edited, whose paths and masks all snap.
    in_symbol: bool,
}

impl Trial {
    /// Whether the move that took `was` to `now` left pixel-aligned art in it behind ([`Trial::held_back`]): an anchor
    /// of a pixel-aligned path, or of any path when `aligned`, or an instance of one of `symbols`. The art of linked
    /// opacity masks moves with the object, so it counts too.
    fn art_held_back(&self, was: &Node, now: &Node, aligned: bool, symbols: &HashMap<String, Affine>) -> bool {
        let aligned = aligned || self.in_symbol || was.extras().pixel_aligned;
        if let (Some(from), Some(to)) = (&was.extras().mask, &now.extras().mask)
            && from.linked
            && self.art_held_back(&from.art, &to.art, false, symbols)
        {
            return true;
        }
        match (&was.kind, &now.kind) {
            (NodeKind::Path { path: from, .. }, NodeKind::Path { path: to, .. }) => {
                let points = |path: &PathData| path.anchors().map(|(_, _, a)| a.p).collect::<Vec<_>>();
                aligned && self.held_back(&points(from), &points(to))
            }
            (NodeKind::SymbolInstance { symbol, xf: from, .. }, NodeKind::SymbolInstance { xf: to, .. }) => {
                symbols.contains_key(symbol) && self.held_back(&[from.translation().to_point()], &[to.translation().to_point()])
            }
            _ => {
                let (from, to) = (was.children().map_or(&[][..], Vec::as_slice), now.children().map_or(&[][..], Vec::as_slice));
                from.len() == to.len() && from.iter().zip(to).any(|(was, now)| self.art_held_back(was, now, aligned, symbols))
            }
        }
    }

    /// Whether a point of `from` got nowhere along the move on its way to its counterpart in `to`, within a millionth of
    /// a point. The pixel grid either puts a coordinate back or takes it to a pixel.
    fn held_back(&self, from: &[Point], to: &[Point]) -> bool {
        let gone = |a: &Point, b: &Point| (self.to * *b - self.from * *a).dot(self.by);
        from.len() == to.len() && from.iter().zip(to).any(|(a, b)| gone(a, b) <= 1e-6 * self.by.hypot())
    }
}

/// A requested page reference or explicit origin is used before snapping. The actual edit
/// reports whether alignment changed the art, including art the edit re-placed on a path.
fn warns_on_snap(p: &Value) -> bool {
    transforms_objects(p) && (page_basis(p).unwrap_or(false) || point_param(p, "origin").is_some())
}

/// The box of objects `ids` after `xf`, pixel snapping and attachment placement. Measure in page
/// axes for Page sizing and in the placed objects' box axes for Box sizing. With `typeAreas`,
/// area type is measured with its frame reshaped, as [`apply_bounds_transform`] applies it ([`resize_type_area`]).
fn snapped_box(
    s: &Session,
    p: &Value,
    ids: &[NodeId],
    paths: &IdMap<Vec<usize>>,
    xf: Affine,
    page: bool,
    required_partners: Option<&HashSet<NodeId>>,
) -> Option<Rect> {
    let (after, ids) = snapped_art(s, p, ids, paths, xf, required_partners)?;
    basis_box(&after, &ids, s.bounds_measure(), page).ok().flatten().map(|b| b.rect)
}

/// The document that [`snapped_box`] measures and its objects there, which are the copies with `copy`.
fn snapped_art(
    s: &Session,
    p: &Value,
    ids: &[NodeId],
    paths: &IdMap<Vec<usize>>,
    xf: Affine,
    required_partners: Option<&HashSet<NodeId>>,
) -> Option<(Arc<Document>, Vec<NodeId>)> {
    let st = s.doc().ok()?;
    let sc = trial_scaling(s, p, xf, &st.doc, paths);
    let mut after = st.doc.clone();
    let mut selection = st.selection.clone();
    let copy = bool_or(p, "copy", false);
    let copied_ids;
    let copied_paths;
    let (ids, paths) = if copy {
        // Copies release connector bindings and can join a path at a different stop.
        copied_ids = super::duplicate_beside(Arc::make_mut(&mut after), &mut selection, ids, Affine::IDENTITY, false).ok()?;
        copied_paths = after.index_paths(copied_ids.iter().copied());
        (copied_ids.as_slice(), &copied_paths)
    } else {
        (ids, paths)
    };
    let at = || ids.iter().filter_map(|id| paths.get(id)).map(Vec::as_slice);
    if xf != Affine::IDENTITY || copy {
        let corners = after.corner_placements(ids.iter().copied());
        // test-lint: allow ignored-type the command checked it with `check_switches` and `TRANSFORM_SWITCHES`
        let areas = bool_or(p, "typeAreas", false);
        transform_and_snap(Arc::make_mut(&mut after), at(), xf, sc, areas, &corners);
        finish_bounds_candidate(st, &mut after, &mut selection, required_partners)?;
    } else if required_partners.is_some() {
        return None;
    }
    let ids = ids.to_vec();
    Some((after, ids))
}

/// [`finish_snap_candidate`] for a trial of a resize. `None` too when it takes a member of the Global Edit completely off
/// the drawing area, since that edit would be refused.
fn finish_bounds_candidate(
    st: &crate::DocState,
    after: &mut Arc<Document>,
    selection: &mut vectorcraft_doc::Selection,
    required_partners: Option<&HashSet<NodeId>>,
) -> Option<()> {
    if !finish_snap_candidate(st, after, selection, required_partners, None).ok()? {
        return None;
    }
    if let Some(edit) = &st.global_edit {
        let members: Vec<_> = edit.members.iter().map(|&(id, _)| id).collect();
        crate::cmd::globaledit::check_members_on_drawing_area(&st.doc, after, &members).ok()?;
    }
    Some(())
}

/// Transform candidate bounds art, then re-snap any aligned compound paths enclosing it.
fn transform_and_snap<'a>(
    d: &mut Document,
    at: impl Iterator<Item = &'a [usize]> + Clone,
    xf: Affine,
    sc: Scaling,
    areas: bool,
    corners: &HashMap<NodeId, Affine>,
) {
    let mut masks = TransformedMasks::default();
    for q in at.clone() {
        if let Some(n) = d.node_mut_at(q)
            && !(areas && resize_type_area(n, xf, sc.patterns.then_some(xf)))
        {
            if let Some(&placement) = corners.get(&n.id) {
                n.start_corner_axes(placement, Some((xf, sc.repeater_extent)));
            }
            transform_node(n, xf, sc, true, &mut masks);
        }
    }
    for q in at {
        keep_compound_aligned_at(d, q, sc, &mut masks);
    }
}

/// [`bounds_transform`] for the width and height `size` in place of those `p` asks for.
fn bounds_transform_sized(s: &Session, p: &Value, ids: Vec<NodeId>, least: f64, anchors: bool, size: Option<[f64; 2]>) -> Result<Bounds> {
    check_numbers(p, &["x", "y", "width", "height", "reference"], "object.setBounds")?;
    let refi = reference_index(p)?;
    let st = s.doc()?;
    check_switches(p, &TRANSFORM_SWITCHES, "object.setBounds")?;
    check_switches(p, &["proportional", "interpolate", "clampPreview", KEY_OBJECT_EACH], "object.setBounds")?;
    let page = page_basis(p)?;
    check_origin(p, "object.setBounds")?;
    let origin = point_param(p, "origin");
    if origin.is_some() && (given(p, "x") || given(p, "y")) {
        return Err(bad("object.setBounds", "origin cannot be given with x or y"));
    }
    let how = s.bounds_measure();
    let sizing = given(p, "width") || given(p, "height");
    let shown = measured_doc(st, p, &ids);
    let d = &*shown;
    let anchor_bounds = || -> Result<_> {
        if st.selection.anchors.is_empty() {
            return Ok(None);
        }
        let drawn = is_drawn(p);
        let whole = st.selection.whole();
        let whole = if drawn { crate::cmd::outermost(&st.doc, whole) } else { whole };
        let objects = if sizing && origin.is_none() {
            effects::preview::checked_bounds_of_with(d, &whole, how).map_err(|_| symbol_geometry_limit())?
        } else {
            effects::preview::page_bounds_readout_with(d, &whole, how).map(|readout| readout.rect)
        };
        let anchors = if drawn { st.selection.drawn_anchors_box(&st.doc) } else { st.selection.anchors_box(d) };
        Ok(craft_geom::union_opt(objects, anchors).map(|bounds| (bounds, anchors, whole)))
    };
    if anchors
        && transforms_objects(p)
        && !bool_or(p, "copy", false)
        && let Some((bounds, anchors, whole)) = anchor_bounds()?
    {
        if origin.is_some() {
            return Err(bad("object.setBounds", "origin cannot be given with anchor points selected"));
        }
        let (xf, fit) = if page
            && sizing
            && !whole.is_empty()
            && let Some(anchors) = anchors
        {
            fitted_size(s, p, &whole, 0.0, page, size, Some(anchors))?
        } else {
            let requested = size.unwrap_or_else(|| wanted_size(p, bounds));
            let xf = anchor_bounds_transform(p, refi, bounds, requested);
            let current = [bounds.width(), bounds.height()];
            let flat = flat_sides(p, requested, current, current.map(|side| side > FLAT));
            (xf, BoundsSize { flat, ..BoundsSize::unadjusted(bounds, requested) })
        };
        return Ok(Bounds { ids, xf, anchors: true, sizing: sizing.then_some(fit) });
    }
    // A move places the reference point of the displayed box. Even when exact symbol
    // geometry is too expensive for a size fit, its approximate readout can be translated.
    if !sizing {
        let frame = if page {
            effects::preview::page_bounds_readout_with(d, &ids, how).map(|r| OrientedBox::aligned(r.rect))
        } else {
            effects::preview::oriented_bounds_with(d, &ids, how)
        };
        let frame = frame.ok_or_else(|| EngineError::Other("no bounds".into()))?;
        let at = frame.to_doc() * craft_geom::reference_point(frame.rect, refi);
        let target = Point::new(f64_or(p, "x", at.x), f64_or(p, "y", at.y));
        return Ok(Bounds { ids, xf: Affine::translate(target - at), anchors: false, sizing: None });
    }
    let (xf, fit) = fitted_size(s, p, &ids, least, page, size, None)?;
    Ok(Bounds { ids, xf, anchors: false, sizing: Some(fit) })
}

/// The flat registration point for a singular size transform, when the requested origin is the
/// drawn registration of one projected symbol. Arbitrary origins retain their ordinary meaning.
fn singular_registration_origin(d: &Document, ids: &[NodeId], point: Point) -> Option<Point> {
    let [id] = ids else { return None };
    let node = d.node(*id)?;
    if !matches!(node.kind, vectorcraft_doc::NodeKind::SymbolInstance { .. }) || node.projection().is_none() {
        return None;
    }
    let (flat, projected) = d.instance_registration_points(node, &d.symbol_boxes())?;
    (projected == Some(point)).then_some(flat)
}

/// How a resize with params `p` treats the Repeaters in the objects `ids` of `d`.
fn extent_of(s: &Session, p: &Value, d: &Document, ids: &[NodeId]) -> RepeaterExtent {
    match repeater_extent(s, p) {
        RepeaterExtent::Whole => RepeaterExtent::Whole,
        extent => ExtentUse::of(d, &d.index_paths(ids.iter().copied()), extent).extent,
    }
}

/// Fit whole objects and, for a mixed Page selection, the selected anchor coordinates.
/// For a whole-copy fit, keep a larger boundary if its layout fits and both it and its double
/// draw the same oversized box. Use the original size as the limit for doubling.
fn fitted_size(
    s: &Session,
    p: &Value,
    ids: &[NodeId],
    least: f64,
    page: bool,
    size: Option<[f64; 2]>,
    anchors: Option<Rect>,
) -> Result<(Affine, BoundsSize)> {
    let st = s.doc()?;
    let shown = measured_doc(st, p, ids);
    let d = &*shown;
    let how = s.bounds_measure();
    let refi = reference_index(p)?;
    let origin = point_param(p, "origin");
    // Sizes are measured square to the bounding box, which a rotation turns with the objects, or
    // square to the page with `basis` "page": the math below runs in that frame. With Measure Type by
    // Glyph Bounds, point type is measured by its glyphs' ink, which a transform of the type moves and
    // scales with it.
    let geometric = effects::preview::Measure { preview: false, ..how };
    let with_anchors = |b| craft_geom::union_opt(anchors, b);
    let frame = basis_box(d, ids, geometric, page)?
        .map(|b| OrientedBox { rect: anchors.map_or(b.rect, |a| a.union(b.rect)), ..b })
        .or_else(|| anchors.map(OrientedBox::aligned))
        .ok_or_else(|| EngineError::Other("no bounds".into()))?;
    let g = frame.rect;
    let v = if how.preview { with_anchors(basis_box(d, ids, how, page)?.map(|b| b.rect)).unwrap_or(g) } else { g };
    let rp = craft_geom::reference_point(v, refi);
    let requested = size.unwrap_or_else(|| wanted_size(p, v));
    let [w, h] = requested;
    // x, y place the reference point on the page. With no size change, translating that point
    // gives the requested bounds without inspecting strokes or fitting rebuilt geometry.
    let at = frame.to_doc() * rp;
    let target = Point::new(f64_or(p, "x", at.x), f64_or(p, "y", at.y));
    if requested == [v.width(), v.height()] {
        let mut fit = BoundsSize::unadjusted(v, requested);
        if page && how.preview && !scaling_options(s, p).strokes {
            fit.grid_offset = [v.width() - g.width(), v.height() - g.height()];
        }
        return Ok((Affine::translate(target - at), fit));
    }
    let symbols = d.symbol_boxes().with_exact_geometry();
    let roots = || ids.iter().filter_map(|id| d.node(*id));
    let by_glyphs = how.glyphs && roots().any(|n| effects::preview::by_glyphs(&symbols, n, how));
    // With Use Preview Bounds the values measure the visual box as drawn, whose margins around the
    // geometric box (left, top, right, bottom) scale with the strokes or stay. The margins of
    // `vs`, the visual box without the strokes in symbols' art, scale; those strokes keep their
    // weight when an instance scales, so the rest of the margins stay, unless the scale scales the
    // strokes in symbol instances' art too. Type measured by its glyphs is measured as drawn after
    // each scale tried instead (below).
    let extent = if collapses_side(v, requested) { RepeaterExtent::Whole } else { extent_of(s, p, d, ids) };
    let by_count = extent != RepeaterExtent::Whole;
    let options = Scaling { repeater_extent: extent, ..scaling_options(s, p) };
    // An unclipped Grid Repeater that resizes only its boundary changes drawn size in whole-copy
    // steps. Both fits can keep a larger boundary that draws the same oversized box. Only a
    // stretch resizes the boundary alone, so each fit below also needs both signed scales positive.
    let whole_copies = by_count && roots().any(|n| holds_extent_grid(n, extent, true));
    let extent_grids = whole_copies || by_count && roots().any(|n| holds_extent_grid(n, extent, false));
    let placements: HashMap<_, _> = if by_count && matches!(shown, Cow::Owned(_)) {
        drawn_transforms(&st.doc, ids.iter().copied()).into_iter().collect()
    } else {
        HashMap::new()
    };
    // Older envelopes in keys measured where they are stored, which the edit turns from where they are
    // drawn. With `drawn` the roots are measured where they are drawn.
    let corner_placements = d.corner_placements(ids.iter().copied().filter(|_| !is_drawn(p)));
    let vs = if !s.prefs.use_preview_bounds {
        g
    } else if by_glyphs {
        v
    } else {
        with_anchors(scaling_box(d, ids, &frame, options.symbol_art_strokes)?).unwrap_or(g)
    };
    let margins = |b: Rect| [g.x0 - b.x0, g.y0 - b.y0, b.x1 - g.x1, b.y1 - g.y1];
    let (m, all) = (margins(vs), margins(v));
    let scaling_margins = [m[0] + m[2], m[1] + m[3]];
    let fixed_margins = [all[0] - m[0] + (all[2] - m[2]), all[1] - m[1] + (all[3] - m[3])];
    let to = frame.to_local(target);
    let to_local = frame.to_doc().inverse();
    // Only directly transformed area type outside perspective can reflow in apply_transform.
    // A normal transform models every other root, including groups containing area type.
    let resize_areas = anchors.is_none() && transforms_objects(p) && bool_or(p, "typeAreas", false);
    let areas = || roots().filter_map(area_text);
    let reflows_area = resize_areas && areas().next().is_some();
    // A singular affine leaves a perspective attachment's projection in place. When the
    // origin is the selected symbol's drawn registration point, keep its flat point instead.
    // The decision uses the fitted transform, since even a zero request can fit a nonzero scale.
    let singular_registration =
        origin.filter(|_| s.prefs.use_registration_point_for_symbol).and_then(|point| singular_registration_origin(d, ids, point));
    let keep_origin = |xf: Affine| {
        let origin = singular_registration.filter(|_| !craft_geom::Homography::affine_is_invertible(xf)).or(origin);
        origin.map_or(xf, |o| Affine::translate(o - xf * o) * xf)
    };
    let recuts_corners = |keep| keep && roots().any(has_live_corners) || roots().any(|n| symbols.has_legacy_corners(n));
    // A blend places its keys along its path again after a scale, which can turn them further.
    let places_keys = roots().any(|n| placed_within(n).is_some());
    let rebuilds_uniformly = |k| roots().any(|n| symbols.rebuilds_at_uniform_scale(n, k));
    let rebuilds_geometry = |sx: f64, sy: f64| {
        if sx == sy { rebuilds_uniformly(sx) } else { roots().any(|n| symbols.rebuilds_when_scaled(n)) }
    };
    // Spans keep symbols with live geometry as one part. Measure resized art so a fixed
    // stroke inside the symbol can set an edge even when the trial preserves its layout.
    let preview_rebuilds_symbol = how.preview
        && roots().any(|n| {
            use std::ops::ControlFlow::{Break, Continue};
            n.try_walk(&mut |part| {
                if matches!(part.kind, vectorcraft_doc::NodeKind::SymbolInstance { .. }) && symbols.rebuilds_when_scaled(part) {
                    Break(())
                } else {
                    Continue(())
                }
            })
            .is_break()
        });
    // Spans keep the strokes in symbol art at the weight the symbol gives them. Measure resized art
    // when this scale or an earlier one scales them: a different object of the art, or of an
    // instance nested in it, can set an edge at each scale.
    let scales_art_strokes = || {
        use std::ops::ControlFlow::{Break, Continue};
        use vectorcraft_doc::{Node, NodeKind::SymbolInstance};
        let has_instance =
            |n: &Node| n.try_walk(&mut |part| if matches!(part.kind, SymbolInstance { .. }) { Break(()) } else { Continue(()) }).is_break();
        roots().any(|n| options.symbol_art_strokes && has_instance(n) || symbols.scales_art_strokes(n))
    };
    // A scale can also tighten or open up a curve enough to change whether its stroke loses an
    // inner lobe, so such art is measured as drawn after each scale tried.
    let drawn = || {
        by_glyphs
            || preview_rebuilds_symbol
            || scales_art_strokes()
            || holds_contour(&symbols, roots(), |c| c.is_sharp() || options.strokes && c.outset() > 0.0).0
            || roots().any(|n| {
                effects::preview::draws_geometry_for_resize(&symbols, n)
                    || symbols.draws_sliced_symbols(n)
                    // Spans hold the objects of the symbol as it paints them.
                    || symbols.overrides_paint_past_art(n)
                    || n.has_slanted_stroke_corners(&symbols, to_local)
                    || page && has_lone_anchors(n)
            })
    };
    let trial_transform = |sx, sy| {
        let xf = finite_bounds_transform(keep_origin(frame.conjugate(about(rp, Affine::scale_non_uniform(sx, sy))))).ok()?;
        // A scale that keeps the area resizes a Grid Repeater's boundary alone too, as the edit does.
        let sc = if Scaling::factor(xf).is_some() { options } else { Scaling::default() };
        Some((xf, Scaling { repeater_extent: if can_resize_repeater_extent(xf) { extent } else { RepeaterExtent::Whole }, ..sc }))
    };
    let transform_root = |root: &vectorcraft_doc::Node, xf, sc: Scaling| {
        let sc = sc.for_edit();
        // Evaluate direction-dependent boundary effects in the stored frame.
        // When the resize reflows area text, measure the reflowed text because a Repeater
        // in its linked mask does not affect the measured box.
        let by_count = sc.repeater_extent != RepeaterExtent::Whole;
        if by_count
            && let Some(&placement) = placements.get(&root.id)
            && extent_repeaters_in(root, extent).next().is_some()
            && !(resize_areas && area_text(root).is_some())
        {
            let mut n = st.doc.node(root.id)?.clone();
            let stored = crate::cmd::oncanvas::stored_transform_in(placement, xf);
            n.start_corner_axes(placement, Some((stored, sc.repeater_extent)));
            n.transform(stored, Scaling { pattern_frame: sc.patterns.then_some(placement), ..sc });
            rebuild_extent_outlines(&mut n, extent);
            return Some((n, placement));
        }
        let mut n = root.clone();
        if !(resize_areas && resize_type_area(&mut n, xf, sc.patterns.then_some(xf))) {
            if origin.is_some() && resize_areas && area_text(root).is_some() {
                return None;
            }
            if let Some(&placement) = corner_placements.get(&root.id) {
                n.start_corner_axes(placement, Some((xf, sc.repeater_extent)));
            }
            n.transform(xf, sc);
        }
        if by_count {
            rebuild_extent_outlines(&mut n, extent);
        }
        Some((n, Affine::IDENTITY))
    };
    // Measure trial resizes before pixel snapping, reshaping area text as the edit does.
    // Pattern-only edits still measure the proposed art transform to find the scale for the tiles.
    let brushes = effects::preview::BrushBoxes::default();
    // A trial whose brush art passes the work limit has only an estimated box, so it gives none. The search can
    // still sample smaller scales.
    let measure_trial = |symbols: &SymbolBoxes<'_>, refused: &RefusedTrials, sx, sy| {
        if symbols.bounds_work_limit_hit() || refused.cover([sx, sy]) {
            return None;
        }
        let brushes = brushes.renew();
        #[cfg(test)]
        DRAWN_SIZE_SAMPLES.set(DRAWN_SIZE_SAMPLES.get() + 1);
        let (xf, sc) = trial_transform(sx, sy)?;
        let mut bounds = anchors.map(|b| xf.transform_rect_bbox(b));
        for root in roots() {
            let (mut n, placement) = transform_root(root, xf, sc)?;
            if placement != Affine::IDENTITY {
                n.transform(placement, false);
            }
            bounds = craft_geom::union_opt(bounds, effects::preview::shown_bounds_in_with(symbols, brushes, &n, to_local, how));
            if brushes.spent() {
                refused.add([sx, sy]);
                return None;
            }
            if symbols.bounds_work_limit_hit() {
                return None;
            }
        }
        bounds
    };
    let refused = RefusedTrials::default();
    let measure = |sx, sy| measure_trial(&symbols, &refused, sx, sy);
    // A probe past the limit only ends the search for a larger scale.
    let (probe_symbols, probe_refused) = (std::cell::OnceCell::new(), RefusedTrials::default());
    let probe = |sx, sy| measure_trial(probe_symbols.get_or_init(|| d.symbol_boxes().with_exact_geometry()), &probe_refused, sx, sy);
    let validate = |sx, sy| {
        let Some((xf, sc)) = trial_transform(sx, sy) else { return false };
        sc.repeater_extent == RepeaterExtent::Whole
            || roots().all(|root| {
                transform_root(root, xf, sc)
                    .is_some_and(|(n, _)| extent_repeaters_in(&n, extent).all(|(_, spec)| spec.repeater_fit_valid_with_doc(d)))
            })
    };
    let proportional = bool_or(p, "proportional", false);
    let keys = SIDES;
    let current = [v.width(), v.height()];
    // Leave the text frame's height scale at one for a width-only edit. The sizing axes can
    // be swapped relative to the text axes. Compare the original request even on a pixel-snap retry.
    let auto_height_axis = if reflows_area && !proportional {
        areas().find_map(|t| {
            let [a, b, c, d, ..] = (to_local * t.xf).as_coeffs();
            let axis = if b.abs() < 1e-9 * a.abs() && c.abs() < 1e-9 * d.abs() {
                0
            } else if a.abs() < 1e-9 * b.abs() && d.abs() < 1e-9 * c.abs() {
                1
            } else {
                return None;
            };
            let other = 1 - axis;
            let change = f64_or(p, keys[other], current[other]) - current[other];
            let width_only = given(p, keys[axis]) && change.abs() <= 1e-9 * current[other].max(1.0);
            (width_only && crate::cmd::typecmd::auto_height_frame(t).is_some()).then_some(axis)
        })
    } else {
        None
    };
    let strokes = options.strokes;
    let drawn_target = std::array::from_fn(|i| drawn_size(requested[i], scaling_margins[i], fixed_margins[i], strokes));
    let grid_offset = if !page {
        [0.0; 2]
    } else if strokes {
        fixed_margins
    } else {
        std::array::from_fn(|i| scaling_margins[i] + fixed_margins[i])
    };
    let geometric_size = [g.width(), g.height()];
    let stroke_axes = std::array::from_fn::<_, 2, _>(|axis| page && strokes && geometric_size[axis] <= 1e-9 && scaling_margins[axis] > 1e-9);
    let scalable_axis = |axis: usize| geometric_size[axis] > 1e-9 || stroke_axes[axis];
    let flat = flat_sides(p, requested, current, [scalable_axis(0), scalable_axis(1)]);
    // The scales that keep a side from collapsing, for a request of 0 or one inside fixed margins.
    let extent = std::array::from_fn(|axis| if stroke_axes[axis] { scaling_margins[axis] } else { geometric_size[axis] });
    let floors = scale_floors(extent, stroke_axes, proportional);
    // The pixel grid would merge edges closer than `COLLAPSED`, so art that snaps keeps its floors.
    let snaps = || {
        let with_anchors = st.selection.anchors.keys().copied().filter(|_| anchors.is_some());
        let (own, partners) = pixel_aligned_art(st, &st.doc.index_paths(ids.iter().copied().chain(with_anchors)));
        own || !partners.is_empty()
    };
    let scales_strokes = strokes && !proportional && how.preview && !snaps();
    let past_fixed = |axis: usize| requested[axis] < 0.0 || requested[axis] > fixed_margins[axis].max(0.0);
    let uniform_scale = |axis: usize| fit_uniform(requested[axis], geometric_size[axis], scaling_margins[axis], fixed_margins[axis], strokes);
    // A stroke can supply all of a line's measured width or height.
    let linked_axis = if proportional {
        let specified = |axis: usize| given(p, keys[axis]);
        let has_size = |axis: usize| current[axis] > 1e-9;
        let axis = (0..2)
            .find(|&axis| specified(axis) && has_size(axis))
            .or_else(|| (0..2).find(|&axis| specified(axis)))
            .filter(|&axis| page || preview_rebuilds_symbol || recuts_corners(options.keep_corners) || rebuilds_uniformly(uniform_scale(axis)));
        if let Some(axis) = axis
            && !scalable_axis(axis)
        {
            if !has_size(axis) {
                return Ok((Affine::translate(target - at), BoundsSize { flat, ..BoundsSize::unadjusted(v, requested) }));
            }
            return Err(bad("object.setBounds", format!("the linked {} cannot change with the current scaling options", keys[axis])));
        }
        axis
    } else {
        None
    };
    let fit_axis = linked_axis.or(auto_height_axis);
    let gp = craft_geom::reference_point(g, refi);
    let sp = craft_geom::reference_point(vs, refi);
    let spans = || Spans::measure(d, ids, &frame, strokes).map_err(|_| symbol_geometry_limit());
    let closed_fit = |sx, sy| {
        let scale = about(rp, Affine::scale_non_uniform(sx, sy));
        // The geometric reference moves with the art. The scaling margins grow by the strokes'
        // scale, and any remaining margins keep their size.
        let f = if strokes { (sx * sy).abs().sqrt() } else { 1.0 };
        (sx, sy, scale * gp + (sp - gp) * f + (rp - sp))
    };
    // Fit one requested side for linked sizing that needs a fit or an Auto Size width edit. Fixed
    // radii, preview margins and reflow can change the other side, so let it follow the artwork.
    let mut uniform_spans = None;
    let measure_art;
    let (sx, sy, new_rp) = match fit_axis {
        Some(axis) => {
            let size = requested[axis];
            let auto_height = auto_height_axis.is_some();
            let k = if auto_height {
                let mut target = current;
                target[axis] = size;
                unlinked_scales(target, g, vs, scaling_margins, fixed_margins, strokes)[axis]
            } else {
                uniform_scale(axis)
            };
            let scales = |k| {
                let mut scales = [k; 2];
                if auto_height {
                    scales[1 - axis] = 1.0;
                }
                scales
            };
            let [sx, sy] = scales(k);
            let closed = closed_fit(sx, sy);
            let preview = s.prefs.use_preview_bounds;
            measure_art = reflows_area
                || places_keys
                || k < 0.0
                || recuts_corners(options.keep_corners)
                || rebuilds_geometry(sx, sy)
                || preview && (anchors.is_some() || drawn() || !roots().all(|n| uniform_span_fits(n, strokes, to_local)));
            if preview && !measure_art {
                // Reuse the measured margins at every trial scale, including a minimum-scale clamp.
                uniform_spans = Some(spans()?);
            }
            if measure_art || uniform_spans.is_some() {
                let target = drawn_target[axis].abs();
                let sign = size.signum();
                // A size of 0 collapses the art, so it takes neither the whole-copy fit nor the retry.
                let keeps_copies = sign > 0.0 && target > 0.0;
                let step_fit = whole_copies && keeps_copies;
                let retry_empty = extent_grids && keeps_copies;
                let start = if (auto_height || step_fit) && k == 0.0 && current[axis] > 1e-9 { target / current[axis] } else { k.abs() };
                let sample_with = |magnitude, measure: BoundsMeasure<'_>| {
                    let [sx, sy] = scales(sign * magnitude);
                    uniform_spans.as_ref().map_or_else(|| measure(sx, sy), |spans| spans.visual(rp, sx, sy))
                };
                let sample = &|magnitude| sample_with(magnitude, &measure);
                refit_uniform(sample, axis, target, start, step_fit)
                    .or_else(|| {
                        if !retry_empty || start == 1.0 {
                            return None;
                        }
                        let at = |t| start + t * (1.0 - start);
                        let retry = if step_fit { 1.0 } else { at(nearest_drawn_step(&|t| sample(at(t)).is_some())?) };
                        refit_uniform(sample, axis, target, retry, step_fit)
                    })
                    .map(|(mut magnitude, mut b)| {
                        let side = |b: Rect| [b.width(), b.height()][axis];
                        let tolerance = 1e-9 * target.max(1.0);
                        if step_fit {
                            let larger = larger_scale_on_plateau(|scale| sample_with(scale, &probe), axis, target, (magnitude, b));
                            let [sx, sy] = scales(sign * larger.0);
                            if larger.0 != magnitude && validate(sx, sy) {
                                (magnitude, b) = larger;
                            }
                        } else if sign > 0.0
                            && magnitude > least
                            && side(b) - target > tolerance
                            && let Some(floor) = sample(least)
                            && side(floor) - target > tolerance
                            && side(floor) <= side(b) + tolerance
                        {
                            (magnitude, b) = (least, floor);
                        }
                        let [sx, sy] = scales(sign * magnitude);
                        (sx, sy, craft_geom::reference_point(b, refi))
                    })
                    .unwrap_or(closed)
            } else {
                closed
            }
        }
        None => {
            let [sx, sy] = unlinked_scales(requested, g, vs, scaling_margins, fixed_margins, strokes);
            let closed = closed_fit(sx, sy);
            // Different margins can require a fit per object. Measure the art after each scale
            // when the drawn geometry or the stroke margins can change.
            let preview_fit = s.prefs.use_preview_bounds;
            let mirrors = std::array::from_fn::<_, 2, _>(|axis| requested[axis] < 0.0 && scalable_axis(axis));
            // A size of 0 collapses the art, so it takes neither the whole-copy fit nor the retry.
            let keeps_copies = !mirrors.contains(&true) && (0..2).all(|axis| drawn_target[axis] != 0.0 || !scalable_axis(axis));
            let step_fit = whole_copies && keeps_copies;
            // An axis with nothing to scale has nothing to turn over.
            let size: [f64; 2] = std::array::from_fn(|axis| if mirrors[axis] { drawn_target[axis] } else { drawn_target[axis].abs() });
            let fixed_stroke_needs_measure = || {
                // Page sizing adds a drawn fit for fixed strokes whose margins can change.
                page && !strokes
                    && roots().any(|n| {
                        let mut needs_measure = false;
                        n.walk(&mut |part| needs_measure |= !fixed_stroke_span_fits(part, to_local));
                        needs_measure
                    })
            };
            // Reflection exchanges the two edges on an axis. Live layout and corners can
            // also rebuild after an unlinked resize, including inside placed symbols.
            let rebuild_fit =
                places_keys || rebuilds_geometry(sx, sy) || recuts_corners(page || options.keep_corners) || page && (w < 0.0 || h < 0.0);
            // The drawn fit can change the stroke on a zero-width or zero-height path by
            // scaling that axis. The geometric span solver leaves such an axis fixed.
            let stroke_only = stroke_axes.into_iter().any(|scales| scales);
            measure_art = reflows_area || preview_fit && (anchors.is_some() || stroke_only || drawn() || fixed_stroke_needs_measure()) || rebuild_fit;
            let fitted = if measure_art {
                let free: [bool; 2] = std::array::from_fn(scalable_axis);
                let oversized = if step_fit {
                    OversizedSide::ProbeLarger { measure: &probe, validate: &validate }
                } else {
                    OversizedSide::TryMinimum { scale: least, kept: floors.map(|floor| floor.least), retry_empty: extent_grids && keeps_copies }
                };
                // A level line has no height to scale, and the brush art of its scaled stroke changes its
                // height with its width. When only the width is given, it is fitted alone. The same goes
                // for the height of an upright line.
                let follows = (0..2).find(|&axis| strokes && !free[axis] && free[1 - axis] && !given(p, SIDES[axis]));
                let follows = follows.filter(|_| preview_fit && roots().any(|n| effects::preview::shows_brush_art(&symbols, n)));
                let sample = |sx, sy| measure(sx, sy).map(|b| follows.map_or(b, |axis| with_side(b, axis, size[axis].abs())));
                let fit = fit_drawn_size(sample, refi, size, v, free, oversized, closed);
                referenced_as_drawn(fit, follows.is_some(), &measure, refi)
            } else if preview_fit {
                spans()?.refit(rp, refi, size, closed)
            } else {
                None
            };
            match fitted {
                // Box sizing turns art that keeps its layout over about the geometric reference, as the
                // closed form places it. Art that no scale makes as small as asked keeps the closed
                // scales, so it turns over instead of collapsing.
                Some((sx, sy, at)) if !page && !reflows_area && !rebuild_fit && mirrors.contains(&true) => {
                    if mirrors[0] && sx == 0.0 || mirrors[1] && sy == 0.0 {
                        closed
                    } else {
                        let turned = closed_fit(sx, sy).2;
                        (sx, sy, Point::new(if mirrors[0] { turned.x } else { at.x }, if mirrors[1] { turned.y } else { at.y }))
                    }
                }
                Some(fit) => fit,
                None => closed,
            }
        }
    };
    // The rounding error, along each sizing axis, of the coordinates `xf` gives the art. It grows with
    // the terms that add up to a coordinate, which can be longer than the coordinate itself. In a turned
    // frame the coefficients of `xf` are such sums too, so a small one can carry the error of the largest.
    let rounding = |xf: Affine| {
        let drawn_at = frame.to_doc().transform_rect_bbox(g);
        let (x, y) = (drawn_at.x0.abs().max(drawn_at.x1.abs()), drawn_at.y0.abs().max(drawn_at.y1.abs()));
        let [a, b, c, d, e, f] = xf.as_coeffs().map(f64::abs);
        let (across, down) = if frame.angle == 0.0 {
            (f64::EPSILON * (a * x + c * y + e), f64::EPSILON * (b * x + d * y + f))
        } else {
            let either = f64::EPSILON * (a.max(b).max(c).max(d) * (x + y) + e.max(f));
            (either, either)
        };
        let [a, b, c, d, ..] = to_local.as_coeffs().map(f64::abs);
        [a * across + c * down, b * across + d * down]
    };
    let fitted = keep_origin(frame.conjugate(Affine::translate(to - new_rp) * about(rp, Affine::scale_non_uniform(sx, sy))));
    let lowered = std::array::from_fn(|axis| scales_strokes && past_fixed(axis));
    let floors = floors_with_strokes(floors, geometric_size, scaling_margins, lowered, rounding(Affine::IDENTITY), rounding(fitted));
    // Apply the minimum scales to both axes of a linked scale, even if one has no geometry.
    let keep = |s: f64, axis: usize| {
        if linked_axis.is_none() && !scalable_axis(axis) {
            return s;
        }
        let magnitude = if page { s.abs() } else { s };
        let s = if (0.0..least).contains(&magnitude) { if page { least.copysign(s) } else { least } } else { s };
        floors[axis].keep(s)
    };
    let mut kept = [keep(sx, 0), keep(sy, 1)];
    let raised = [kept[0] != sx, kept[1] != sy];
    // Scaled strokes can give the side not asked for a scale of its own, fitted to the smaller scale.
    for axis in 0..2 {
        if raised[axis] && kept[axis] == 1.0 && !given(p, SIDES[1 - axis]) {
            kept[1 - axis] = 1.0;
        }
    }
    // Art already at its least size stays as it is, so a repeated request of 0 is no edit.
    if kept == [1.0; 2] && raised.contains(&true) {
        return Ok((
            Affine::translate(target - at),
            BoundsSize { frame: v, requested, target: drawn_target, grid_offset, flat, geometric: geometric_size },
        ));
    }
    let refit = if page && (measure_art || how.preview) && fit_axis.is_none() {
        refit_above_floors(measure, drawn_target, kept, raised, [scalable_axis(0), scalable_axis(1)], floors.map(|floor| floor.below.max(least)))
    } else {
        None
    };
    let ([kx, ky], new_rp) = if let Some((scales, bounds)) = refit {
        (scales, craft_geom::reference_point(bounds, refi))
    } else {
        let measured = || {
            let [kx, ky] = kept;
            let b = uniform_spans.as_ref().map_or_else(|| measure(kx, ky), |spans| spans.visual(rp, kx, ky));
            b.map(|b| craft_geom::reference_point(b, refi))
        };
        let point = if kept == [sx, sy] {
            new_rp
        } else {
            (measure_art || page || s.prefs.use_preview_bounds).then(measured).flatten().unwrap_or_else(|| closed_fit(kept[0], kept[1]).2)
        };
        (kept, point)
    };
    let scale = about(rp, Affine::scale_non_uniform(kx, ky));
    let asked = std::array::from_fn(|axis| fit_axis.map_or_else(|| given(p, SIDES[axis]) && scalable_axis(axis), |fitted| fitted == axis));
    if symbols.bounds_work_limit_hit() || refused.leave_short(|| measure(kx, ky), drawn_target, asked) {
        return Err(symbol_geometry_limit());
    }
    let xf = frame.conjugate(Affine::translate(to - new_rp) * scale);
    // `origin` stays where it is instead of the reference point.
    let xf = finite_bounds_transform(keep_origin(xf))?;
    if origin.is_some()
        && resize_areas
        && roots().filter(|root| area_text(root).is_some()).any(|root| !resize_type_area(&mut root.clone(), xf, options.patterns.then_some(xf)))
    {
        return Err(bad("object.setBounds", "the origin would put an area type frame outside its allowed range"));
    }
    Ok((xf, BoundsSize { frame: v, requested, target: drawn_target, grid_offset, flat, geometric: geometric_size }))
}

fn finite_bounds_transform(xf: Affine) -> Result<Affine> {
    if xf.is_finite() { Ok(xf) } else { Err(bad("object.setBounds", "the size and reference point produce a nonfinite transform")) }
}

/// The area text that a direct transform can reshape.
pub(super) fn area_text(node: &vectorcraft_doc::Node) -> Option<&vectorcraft_doc::TextObject> {
    if node.extras().perspective.is_some() {
        return None;
    }
    crate::cmd::typecmd::area_text(Some(node)).filter(|text| text.can_reshape_path())
}

/// The symbols that the selected art references, each by its name and whether it is shown in
/// perspective: by type or an instance that is in perspective, or within such an instance. A symbol
/// shown both ways is listed twice.
type SymbolUses<'a> = HashSet<(&'a str, bool)>;

/// Walk the selected art and each symbol definition it references, including nested symbols and the
/// inline graphics of type. `visit` gets each object and whether it is drawn in perspective, its own
/// or that of an instance around it. Art shown both ways is visited once for each.
fn walk_contour_art<'a>(symbols: &SymbolBoxes<'a>, roots: impl Iterator<Item = &'a Node>, mut visit: impl FnMut(&Node, bool)) -> SymbolUses<'a> {
    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    let mut walk = |n: &'a Node, around: bool, pending: &mut Vec<(&'a Node, bool)>| {
        n.walk(&mut |part| {
            let in_perspective = around || part.projection().is_some();
            visit(part, in_perspective);
            let placed = if let NodeKind::SymbolInstance { symbol, .. } = &part.kind { Some(symbol.as_str()) } else { None };
            for symbol in placed.into_iter().chain(effects::inline_symbols(part)) {
                if seen.insert((symbol, in_perspective))
                    && let Some(definition) = symbols.symbol(symbol)
                {
                    pending.push((&definition.art, in_perspective));
                }
            }
        });
    };
    for root in roots {
        walk(root, false, &mut pending);
    }
    while let Some((art, in_perspective)) = pending.pop() {
        walk(art, in_perspective, &mut pending);
    }
    seen
}

/// Whether any fill or stroke in the selected art has a contour accepted by `test`, and the symbols
/// that the selection references. A contour on characters counts only in perspective, where its
/// distance does not grow with the type.
fn holds_contour<'a>(
    symbols: &SymbolBoxes<'a>,
    roots: impl Iterator<Item = &'a Node>,
    test: impl Fn(vectorcraft_color::ContourGradient) -> bool,
) -> (bool, SymbolUses<'a>) {
    let accepts = |paint: &vectorcraft_color::Paint| paint.contour().is_some_and(&test);
    let mut found = false;
    let uses = walk_contour_art(symbols, roots, |part, in_perspective| {
        let runs = match &part.kind {
            NodeKind::Text(text) if in_perspective => text.runs.as_slice(),
            _ => &[],
        };
        found = found
            || part.appearance.items.iter().any(|item| accepts(item.paint()))
            || runs.iter().any(|run| accepts(&run.style.fill) || accepts(&run.style.stroke))
            || part.extras().symbol_overrides.iter().filter(|o| o.tint.is_none()).flat_map(|o| [&o.fill, &o.stroke]).flatten().any(accepts);
    });
    (found, uses)
}

/// Replace the outward contours of `ids` and the symbols in `uses` with plain color so their boxes
/// leave out the contour distances. Type keeps the contours on its characters, also one that a symbol
/// instance gives them, because their distances grow with the type. They don't in perspective, so
/// type loses them there. What is in perspective shows copies of its symbols, so that the same
/// symbols keep these contours elsewhere.
fn without_contours(d: &Document, ids: &[NodeId], uses: &SymbolUses<'_>) -> Document {
    /// `copies` has the name of the copy that stands for each symbol in perspective.
    fn flatten(n: &mut Node, around: bool, symbols: &SymbolBoxes<'_>, copies: &HashMap<&str, String>) {
        let plain = |paint: &mut vectorcraft_color::Paint| {
            if paint.contour_outset() > 0.0 {
                *paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            }
        };
        for item in &mut n.appearance.items {
            plain(item.paint_mut());
        }
        let in_perspective = around || n.projection().is_some();
        let show_copy = |symbol: &mut String| {
            if let Some(copy) = copies.get(symbol.as_str()) {
                symbol.clone_from(copy);
            }
        };
        if let NodeKind::Text(text) = &mut n.kind
            && in_perspective
        {
            for run in &mut text.runs {
                plain(&mut run.style.fill);
                plain(&mut run.style.stroke);
                if let Some(graphic) = &mut run.inline {
                    show_copy(&mut graphic.symbol);
                }
            }
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !n.extras().symbol_overrides.is_empty()
        {
            let art = symbols.symbol(symbol).map(|symbol| &*symbol.art);
            let grows_with_type = |path: &[u32]| {
                !in_perspective
                    && art
                        .and_then(|art| vectorcraft_doc::symbol_overrides::part(art, path))
                        .is_some_and(|part| matches!(part.kind, NodeKind::Text(_)) && part.projection().is_none())
            };
            for o in n.extras_mut().symbol_overrides.iter_mut().filter(|o| o.tint.is_none() && !grows_with_type(&o.path)) {
                [&mut o.fill, &mut o.stroke].into_iter().flatten().for_each(plain);
            }
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind
            && in_perspective
        {
            show_copy(symbol);
        }
        for child in n.children_mut().into_iter().flatten() {
            flatten(Arc::make_mut(child), in_perspective, symbols, copies);
        }
    }
    let symbols = d.symbol_boxes();
    let mut flat = d.clone();
    let mut copies = HashMap::new();
    for symbol in d.symbols.iter().filter(|symbol| uses.contains(&(symbol.name.as_str(), true))) {
        // An instance shows the first symbol of its name.
        if let std::collections::hash_map::Entry::Vacant(entry) = copies.entry(symbol.name.as_str()) {
            let mut name = flat.unique_symbol_name(&symbol.name);
            // An instance of a missing symbol keeps its placeholder, so no copy takes the name it refers to.
            while [false, true].iter().any(|in_perspective| uses.contains(&(name.as_str(), *in_perspective))) {
                name = flat.unique_symbol_name(&format!("{name} copy"));
            }
            flat.copy_symbol_placement(d, &symbol.name, &name);
            flat.symbols.push(vectorcraft_doc::Symbol { name: name.clone(), ..symbol.clone() });
            entry.insert(name);
        }
    }
    for id in ids {
        if let Some(n) = flat.node_mut(*id) {
            flatten(n, false, &symbols, &copies);
        }
    }
    for (i, symbol) in flat.symbols.iter_mut().enumerate() {
        let is_copy = i >= d.symbols.len();
        if is_copy || uses.contains(&(symbol.name.as_str(), false)) {
            flatten(Arc::make_mut(&mut symbol.art), is_copy, &symbols, &copies);
        }
    }
    flat
}

/// A lone anchor can extend the geometric box without drawing anything. That difference follows
/// the path's scale even when stroke margins stay fixed.
fn has_lone_anchors(node: &vectorcraft_doc::Node) -> bool {
    matches!(&node.kind, vectorcraft_doc::NodeKind::Path { path, .. } if path.subpaths.iter().any(|sp| sp.anchors.len() == 1))
        || node.children().is_some_and(|children| children.iter().any(|child| has_lone_anchors(child)))
}

/// Whether visible art in `n` contains a Grid Repeater that resizes by its boundary alone under `extent`. A
/// graph scales its art whole.
fn holds_extent_grid(n: &vectorcraft_doc::Node, extent: RepeaterExtent, unclipped_only: bool) -> bool {
    use vectorcraft_doc::{NodeKind, RepeatKind};

    if !n.visible || n.extras().graph.is_some() {
        return false;
    }
    match &n.kind {
        NodeKind::Repeat(spec) => {
            spec.resizes_by_count(extent) && matches!(&spec.kind, RepeatKind::Repeater(grid) if !unclipped_only || !grid.clipped)
        }
        _ => n.children().is_some_and(|children| children.iter().any(|child| holds_extent_grid(child, extent, unclipped_only))),
    }
}

/// Paths with scaling strokes can reuse their margins under a uniform scale. Containers and
/// instances can change which part determines their bounds.
fn uniform_span_fits(n: &vectorcraft_doc::Node, strokes: bool, to_local: Affine) -> bool {
    matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) && (strokes || fixed_stroke_span_fits(n, to_local))
}

/// A fixed stroke on an arbitrary path can make an interior segment set the visual extent as
/// the path shrinks. A sharp, axis-aligned rectangle has a full edge at each geometric extreme.
fn fixed_stroke_span_fits(n: &vectorcraft_doc::Node, to_local: Affine) -> bool {
    let mut strokes = n.appearance.painted_strokes().peekable();
    if strokes.peek().is_none() {
        return true;
    }
    let Some(vectorcraft_doc::LiveShape::Rectangle { w, h, radii, xf, .. }) = n.live_shape() else { return false };
    let [a, b, c, d, ..] = (to_local * *xf).as_coeffs();
    *w > 0.0
        && *h > 0.0
        && radii.iter().all(|r| *r == 0.0)
        && ((b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0))
        && strokes.all(|stroke| stroke.start_arrow.is_none() && stroke.end_arrow.is_none())
}

/// The initial scale along each axis, accounting for stroke margins and margins that stay fixed.
/// A negative size gives a negative scale whose magnitude fits the size [`drawn_size`] gives.
fn unlinked_scales(size: [f64; 2], g: Rect, vs: Rect, scaling: [f64; 2], fixed: [f64; 2], strokes: bool) -> [f64; 2] {
    let geo = [g.width(), g.height()];
    let span = [vs.width(), vs.height()];
    let ratio = |size, now: f64| if now > 1e-9 { size / now } else { 1.0 };
    let drawn: [f64; 2] = std::array::from_fn(|i| drawn_size(size[i], scaling[i], fixed[i], strokes));
    // Margins reach past both ends of the geometry, whichever way round it is.
    let inside = |i: usize, margin: f64| if size[i] < 0.0 { drawn[i] + margin } else { size[i] - margin };
    let [x, y] = std::array::from_fn(|i| if geo[i] > 1e-9 { ratio(inside(i, fixed[i]), span[i]) } else { 1.0 });
    let stroke_scale = if strokes { (x * y).abs().sqrt() } else { 1.0 };
    std::array::from_fn(|i| {
        let scale = ratio(inside(i, scaling[i] * stroke_scale + fixed[i]), geo[i]);
        let stays = if strokes { fixed[i] } else { scaling[i] + fixed[i] };
        if size[i] < 0.0 && geo[i] > 1e-9 && scale >= 0.0 {
            // The margins at this stroke scale are wider than the size: scale the whole box to it.
            ratio(drawn[i], span[i])
        } else if scale < 0.0 && size[i] >= 0.0 && stays > 0.0 {
            0.0
        } else {
            scale
        }
    })
}

/// Live corners in the selected art can be cut again when a transform keeps their radius.
fn has_live_corners(node: &vectorcraft_doc::Node) -> bool {
    use vectorcraft_doc::LiveShape;
    let radii: &[f64] = match node.live_shape() {
        Some(LiveShape::Rectangle { radii, .. }) => radii,
        Some(LiveShape::Polygon { radii, .. } | LiveShape::Star { radii, .. } | LiveShape::Path { radii, .. }) => radii,
        _ => &[],
    };
    radii.iter().any(|r| *r > 0.0) || node.children().is_some_and(|children| children.iter().any(|child| has_live_corners(child)))
}

/// Keep the negative-size allowance for fixed preview margins that increase the measured size.
/// An effect that shrinks the preview leaves the target magnitude unchanged.
fn drawn_size(size: f64, scaling: f64, kept: f64, strokes: bool) -> f64 {
    if size >= 0.0 {
        size
    } else {
        let stays = if strokes { kept } else { scaling + kept };
        size - 2.0 * stays.max(0.0)
    }
}

/// Keep a side at its minimum scale (`floors`) fixed and fit the remaining dimension above its own.
/// `raised` marks the scales that the minimum replaced.
fn refit_above_floors(
    measure: impl Fn(f64, f64) -> Option<Rect>,
    size: [f64; 2],
    scales: [f64; 2],
    raised: [bool; 2],
    free: [bool; 2],
    floors: [f64; 2],
) -> Option<([f64; 2], Rect)> {
    // A side already at the least length has a floor of 1, which is also the scale of an unchanged side.
    let at_floor: [bool; 2] = std::array::from_fn(|i| free[i] && (raised[i] || floors[i] < 1.0 && scales[i].abs() == floors[i]));
    let axis = match at_floor {
        [true, false] if free[1] => 1,
        [false, true] if free[0] => 0,
        _ => return None,
    };
    let with_scale = |extra| {
        let mut scales = scales;
        scales[axis] = f64::copysign(floors[axis] + extra, scales[axis]);
        scales
    };
    let at = |extra| {
        let [sx, sy] = with_scale(extra);
        measure(sx, sy)
    };
    refit_uniform(at, axis, size[axis].abs(), scales[axis].abs() - floors[axis], false).map(|(extra, b)| (with_scale(extra), b))
}

type BoundsMeasure<'a> = &'a dyn Fn(f64, f64) -> Option<Rect>;

/// Choose how to fit a side that stays too large.
enum OversizedSide<'a> {
    /// `kept` holds the scales that replace a `scale` too small to scale back from.
    TryMinimum {
        scale: f64,
        kept: [f64; 2],
        retry_empty: bool,
    },
    ProbeLarger {
        measure: BoundsMeasure<'a>,
        validate: &'a dyn Fn(f64, f64) -> bool,
    },
}

/// Starting from an empty sample at zero, bracket the first drawing sample by doubling the
/// step from 1/256 through one, then bisect that bracket eight times.
fn nearest_drawn_step(draws: &dyn Fn(f64) -> bool) -> Option<f64> {
    let mut lower = 0.0;
    let mut upper = 1.0 / 256.0;
    while !draws(upper) {
        if upper == 1.0 {
            return None;
        }
        lower = upper;
        upper *= 2.0;
    }
    for _ in 0..8 {
        let mid = (lower + upper) / 2.0;
        if draws(mid) {
            upper = mid;
        } else {
            lower = mid;
        }
    }
    Some(upper)
}

/// Fit magnitudes while measuring the signed transform. Try a positive seed when the starting
/// scale collapses a side with a positive target and nonzero visual size.
/// With `TryMinimum`, try the given minimum scale when a side stays too large. A path without a width
/// can lose the ends of its stroke's corners, which changes its height, so the scale that replaces
/// the minimum is measured too. If a retry is requested and the starting scales draw nothing, search
/// toward the unchanged size for a drawing sample.
/// With `ProbeLarger`, retry an empty start at the unchanged size and sample once at half the
/// current scale when a side is too large and locally flat. After the search, probe each free
/// axis for a larger scale that still draws the same oversized box when doubled, up to the
/// unchanged size. Validate the final scale pair for that axis only if the scale grew.
/// Keep the prior fit on refusal.
fn fit_drawn_size(
    measure: impl Fn(f64, f64) -> Option<Rect>,
    refi: usize,
    size: [f64; 2],
    visual: Rect,
    free: [bool; 2],
    oversized: OversizedSide<'_>,
    (sx, sy, _): (f64, f64, Point),
) -> Option<(f64, f64, Point)> {
    let signs = size.map(|side| 1.0_f64.copysign(side));
    let size = size.map(f64::abs);
    let seed = |s: f64, size: f64, now: f64| if s <= 0.0 && size > 0.0 && now > 1e-9 { size / now } else { s };
    let start = (seed(signs[0] * sx, size[0], visual.width()), seed(signs[1] * sy, size[1], visual.height()));
    let measure = |x, y| measure(signs[0] * x, signs[1] * y);
    let step_fit = matches!(oversized, OversizedSide::ProbeLarger { .. });
    let (x, y, mut b) = refit_drawn_box(&measure, size, start, free, None, step_fit).or_else(|| {
        if start == (1.0, 1.0) {
            return None;
        }
        let retry = match oversized {
            OversizedSide::ProbeLarger { .. } => (1.0, 1.0),
            OversizedSide::TryMinimum { retry_empty: true, .. } => {
                let at = |t| (start.0 + t * (1.0 - start.0), start.1 + t * (1.0 - start.1));
                at(nearest_drawn_step(&|t| {
                    let (x, y) = at(t);
                    measure(x, y).is_some()
                })?)
            }
            OversizedSide::TryMinimum { .. } => return None,
        };
        refit_drawn_box(&measure, size, retry, free, None, step_fit)
    })?;
    let mut scales = [x, y];
    if let OversizedSide::TryMinimum { scale: least, kept, .. } = oversized {
        let miss = |b: Rect| (b.width() - size[0]).abs() + (b.height() - size[1]).abs();
        let side = |b: Rect, axis: usize| [b.width(), b.height()][axis];
        for axis in 0..2 {
            let tolerance = 1e-9 * size[axis].max(1.0);
            if !free[axis] || signs[axis] < 0.0 || scales[axis] <= least || side(b, axis) - size[axis] <= tolerance {
                continue;
            }
            for drawn in [least, kept[axis].max(least)] {
                let mut minimum = scales;
                minimum[axis] = drawn;
                // A side already shorter than the length it keeps gets that length back.
                let slack = if scales[axis] < drawn { LEAST_SIDE } else { tolerance };
                if let Some(floor) = measure(minimum[0], minimum[1])
                    && side(floor, axis) - size[axis] > tolerance
                    && miss(floor) <= miss(b) + slack
                {
                    (scales[axis], b) = (least, floor);
                    break;
                }
            }
        }
    } else if let OversizedSide::ProbeLarger { measure: probe, validate } = oversized {
        for (axis, _) in free.into_iter().enumerate().filter(|&(_, free)| free) {
            let signed_scales = |scale| {
                let mut trial = scales;
                trial[axis] = scale;
                [signs[0] * trial[0], signs[1] * trial[1]]
            };
            let sample = |scale| {
                let [sx, sy] = signed_scales(scale);
                probe(sx, sy)
            };
            let larger = larger_scale_on_plateau(sample, axis, size[axis], (scales[axis], b));
            let [sx, sy] = signed_scales(larger.0);
            if larger.0 != scales[axis] && validate(sx, sy) {
                (scales[axis], b) = larger;
            }
        }
    }
    Some((signs[0] * scales[0], signs[1] * scales[1], craft_geom::reference_point(b, refi)))
}

/// The scales along x and y that give the box `measure` returns for them the size `size`, and point
/// `refi` of that box: the point that goes to the reference point's place. The search starts at
/// `start`. Each step measures how the width and the height change with each scale that `free`
/// marks true, by sampling that axis with [`size_slope`], and moves those scales by the
/// least-squares solution of that linear change, never below 0. The width can
/// change with the y scale and the height with the x scale (a geometry effect can turn the art). A
/// scale that `free` marks false stays as it is. The search stops when both sizes are within 1e-9
/// of the sizes wanted (of the largest of 1 and those sizes), when no scale moves, when `measure`
/// finds no box, or after 16 steps. It returns the scales whose box met both stopping tolerances,
/// and otherwise the scales whose box came nearest. `None` when `measure`
/// finds no box for `start`. Each stopping tolerance in `tolerances`, when given, is capped at
/// the default tolerance.
pub(crate) fn refit_drawn(
    measure: impl Fn(f64, f64) -> Option<Rect>,
    refi: usize,
    size: [f64; 2],
    start: (f64, f64),
    free: [bool; 2],
    tolerances: Option<[f64; 2]>,
) -> Option<(f64, f64, Point)> {
    refit_drawn_box(&measure, size, start, free, tolerances, false).map(|(sx, sy, b)| (sx, sy, craft_geom::reference_point(b, refi)))
}

/// The search of [`refit_drawn`], returning the box measured for the scales it picks in place of a
/// point of that box. With `probe_smaller`, a side that is too large and does not change at the
/// current scale is also sampled once at half that scale, and that sample is kept when it comes
/// nearer.
fn refit_drawn_box(
    measure: &impl Fn(f64, f64) -> Option<Rect>,
    size: [f64; 2],
    start: (f64, f64),
    free: [bool; 2],
    tolerances: Option<[f64; 2]>,
    probe_smaller: bool,
) -> Option<(f64, f64, Rect)> {
    let [w, h] = size;
    let tolerance = 1e-9 * w.max(h).max(1.0);
    let tolerances = tolerances.unwrap_or([tolerance; 2]).map(|t| t.min(tolerance));
    let miss = |b: Rect| (b.width() - w).abs() + (b.height() - h).abs();
    let met = |b: Rect| (b.width() - w).abs() <= tolerances[0] && (b.height() - h).abs() <= tolerances[1];
    let (mut sx, mut sy) = start;
    let mut b = measure(sx, sy)?;
    let mut best = (sx, sy, b);
    for _ in 0..16 {
        if met(b) {
            break;
        }
        let f = [b.width() - w, b.height() - h];
        // How the width and the height change with the x scale (`a`) and the y scale (`c`).
        let change = |axis: usize| -> Option<([f64; 2], Option<Sample>)> {
            if !free[axis] {
                return Some(([0.0, 0.0], None));
            }
            let along_axis = |k| if axis == 0 { measure(k, sy) } else { measure(sx, k) };
            size_slope(along_axis, b, axis, [sx, sy][axis], f[axis] < -tolerances[axis], probe_smaller && f[axis] > tolerances[axis])
        };
        let (x, y) = (change(0), change(1));
        // The step from a half-scale sample can land where nothing is drawn.
        let probes = [x.and_then(|(_, p)| p).map(|(k, p)| (k, sy, p)), y.and_then(|(_, p)| p).map(|(k, p)| (sx, k, p))];
        best = nearer_sample(best, probes, met, miss);
        let (Some((a, _)), Some((c, _))) = (x, y) else { break };
        if met(best.2) {
            break;
        }
        let dot = |u: [f64; 2], v: [f64; 2]| u[0] * v[0] + u[1] * v[1];
        let (aa, ac, cc, af, cf) = (dot(a, a), dot(a, c), dot(c, c), dot(a, f), dot(c, f));
        let det = aa * cc - ac * ac;
        let (dx, dy) = if det > 1e-12 * aa * cc && det > 0.0 {
            ((ac * cf - cc * af) / det, (ac * af - aa * cf) / det)
        } else if aa >= cc && aa > 0.0 {
            (-af / aa, 0.0)
        } else if cc > 0.0 {
            (0.0, -cf / cc)
        } else {
            break;
        };
        let (nx, ny) = ((sx + dx).max(0.0), (sy + dy).max(0.0));
        if !(nx.is_finite() && ny.is_finite()) || (nx == sx && ny == sy) {
            break;
        }
        let Some(next) = measure(nx, ny) else { break };
        (sx, sy, b) = (nx, ny, next);
        // A box that meets both tolerances wins over a nearer sum that misses one of them.
        if met(b) || miss(b) < miss(best.2) {
            best = (sx, sy, b);
        }
    }
    Some(best)
}

/// The scales and the reference point of `fit`. When one side `follows` the other, the fit measured
/// that side with a set length, so the point is taken from the box that `measure` gives at those scales.
fn referenced_as_drawn(fit: Option<(f64, f64, Point)>, follows: bool, measure: BoundsMeasure<'_>, refi: usize) -> Option<(f64, f64, Point)> {
    let (sx, sy, at) = fit?;
    let at = if follows { craft_geom::reference_point(measure(sx, sy)?, refi) } else { at };
    Some((sx, sy, at))
}

/// `b` with the width (`axis` 0) or the height (`axis` 1) `side`.
fn with_side(b: Rect, axis: usize, side: f64) -> Rect {
    if axis == 0 { Rect { x1: b.x0 + side, ..b } } else { Rect { y1: b.y0 + side, ..b } }
}

/// `best`, or, while `best` misses a tolerance (`met`), a sample of `probes` that meets both
/// tolerances or misses by less (`miss`).
fn nearer_sample(
    best: (f64, f64, Rect),
    probes: [Option<(f64, f64, Rect)>; 2],
    met: impl Fn(Rect) -> bool,
    miss: impl Fn(Rect) -> f64,
) -> (f64, f64, Rect) {
    probes.into_iter().flatten().fold(best, |best, probe| if !met(best.2) && (met(probe.2) || miss(probe.2) < miss(best.2)) { probe } else { best })
}

/// The `width` and `height` `object.setBounds` asks for a box now `b`: the one not given stays, or
/// with `proportional` follows the one given. A side with no length beyond rounding, such as the height
/// of a level line, gives no proportion to follow.
fn wanted_size(p: &Value, b: Rect) -> [f64; 2] {
    let mut w = f64_or(p, "width", b.width());
    let mut h = f64_or(p, "height", b.height());
    if bool_or(p, "proportional", false) {
        if given(p, "width") && b.width() > 1e-9 {
            h = b.height() * (w / b.width());
        } else if given(p, "height") && b.height() > 1e-9 {
            w = b.width() * (h / b.height());
        }
    }
    [w, h]
}

/// Whether the requested size reduces a nonzero measured side to zero.
fn collapses_side(frame: Rect, [width, height]: [f64; 2]) -> bool {
    (width == 0.0 && frame.width() != 0.0) || (height == 0.0 && frame.height() != 0.0)
}

/// Use the requested size because rounding or preview clamping can make a collapse look like a stretch.
fn bounds_apply_params<'a>(s: &Session, p: &'a Value, sizing: Option<&BoundsSize>) -> Cow<'a, Value> {
    let mut params = Cow::Borrowed(p);
    if sizing.is_some_and(|size| collapses_side(size.frame, size.requested)) && repeater_extent(s, p) != RepeaterExtent::Whole {
        params.to_mut()["repeaterExtent"] = json!(false);
    }
    params
}

/// Whether `object.setBounds` params `p` give a number for `key`. A missing key and null are omitted.
fn given(p: &Value, key: &str) -> bool {
    p.get(key).and_then(Value::as_f64).is_some()
}

/// `object.setBounds` with anchors selected with Direct Selection (#1824): the values are those of
/// `b`, the box around the anchors (and the objects selected whole) square to the page, and only
/// the anchors, their handles with them, and those objects move or scale.
fn anchor_bounds_transform(p: &Value, refi: usize, b: Rect, [w, h]: [f64; 2]) -> Affine {
    let rp = craft_geom::reference_point(b, refi);
    let floors = scale_floors([b.width(), b.height()], [false; 2], bool_or(p, "proportional", false));
    // A single anchor, or anchors in a line, have no size to scale on that side.
    let ratio = |size: f64, now: f64, floor: ScaleFloor| if now > FLAT { floor.keep(size / now) } else { 1.0 };
    let scale = about(rp, Affine::scale_non_uniform(ratio(w, b.width(), floors[0]), ratio(h, b.height(), floors[1])));
    let to = Point::new(f64_or(p, "x", rp.x), f64_or(p, "y", rp.y));
    Affine::translate(to - rp) * scale
}

/// Whether `object.setBounds` params `p` measure the box square to the page (`basis` "page") instead of
/// the bounding box, rotated with rotated objects ("box", the default).
fn page_basis(p: &Value) -> Result<bool> {
    Ok(choice(p, "object.setBounds", "basis", &["box", "page"])? == Some("page"))
}

/// The box of objects `ids` in `d` measured by `how`: square to the page with `page`, else square to
/// the objects' own shared angle.
fn basis_box(d: &Document, ids: &[NodeId], how: effects::preview::Measure, page: bool) -> Result<Option<OrientedBox>> {
    let bounds = if page {
        effects::preview::checked_bounds_of_with(d, ids, how).map(|b| b.map(OrientedBox::aligned))
    } else {
        effects::preview::checked_oriented_bounds_with(d, ids, how)
    };
    bounds.map_err(|_| symbol_geometry_limit())
}

fn symbol_geometry_limit() -> EngineError {
    bounds_work_limit("object.setBounds")
}

/// The error of command `cmd` when a size it needs can only be estimated
/// ([`effects::preview::BoundsWorkLimit`]).
pub(crate) fn bounds_work_limit(cmd: &str) -> EngineError {
    bad(cmd, "the exact bounds exceed the work limit for transformed art, preview effects or brush art")
}

/// The one scale that gives a side whose geometry is `geo` long the visual length `size`: `scaling` is the side's
/// margins that scale with the strokes when `strokes` is on (and stay otherwise), `kept` the margins that stay. A
/// size of 0 or more that is smaller than the margins that stay gives 0; a negative size gives a negative scale, which
/// turns the art over. A side with no length to scale gives 1, as the box basis's scales do.
fn fit_uniform(size: f64, geo: f64, scaling: f64, kept: f64, strokes: bool) -> f64 {
    let (span, stays) = if strokes { (geo + scaling, kept) } else { (geo, scaling + kept) };
    if span <= 1e-9 {
        return 1.0;
    }
    if size < 0.0 { (size - stays.max(0.0)) / span } else { ((size - stays) / span).max(0.0) }
}

/// The trial scales whose brush art passes the work limit.
#[derive(Default)]
struct RefusedTrials(std::cell::Cell<Option<[f64; 2]>>);

impl RefusedTrials {
    /// Whether the art at `scales` is at least as large as that of the last trial refused, and so not worth making.
    fn cover(&self, scales: [f64; 2]) -> bool {
        self.0.get().is_some_and(|least| (0..2).all(|axis| scales[axis].abs() >= least[axis]))
    }

    /// Refuses a trial at `scales`.
    fn add(&self, scales: [f64; 2]) {
        self.0.set(Some(scales.map(f64::abs)));
    }

    /// Whether the search needed a trial that was refused: the box `fitted` has no measure, or a side that was
    /// `asked` for is shorter than in `size`.
    fn leave_short(&self, fitted: impl FnOnce() -> Option<Rect>, size: [f64; 2], asked: [bool; 2]) -> bool {
        self.0.get().is_some()
            && fitted().is_none_or(|b| {
                let sides = [b.width(), b.height()];
                (0..2).any(|axis| asked[axis] && size[axis].abs() - sides[axis] > 1e-6 * size[axis].abs().max(1.0))
            })
    }
}

/// A scale along one axis and the box measured at it.
type Sample = (f64, Rect);

/// Probe up to 16 larger scales by doubling a positive scale up to one when the side exceeds
/// its target by more than 1e-9 of the larger of one and the target. A probe matches when each
/// side differs from its original length by at most 1e-9 of the larger of one and that length.
/// Return a matching probe at one. Otherwise, stop at a missing or changed box or at the probe
/// limit and keep the sample before the last match, or the original sample if fewer than two
/// probes matched.
fn larger_scale_on_plateau(measure: impl Fn(f64) -> Option<Rect>, axis: usize, target: f64, result: Sample) -> Sample {
    let (scale, bounds) = result;
    let sides = [bounds.width(), bounds.height()];
    if !(scale > 0.0 && scale < 1.0 && sides[axis] - target > 1e-9 * target.max(1.0)) {
        return result;
    }
    let [width_tolerance, height_tolerance] = sides.map(|side| 1e-9 * side.max(1.0));
    let mut kept = result;
    let mut previous = result;
    for _ in 0..16 {
        let scale = (2.0 * previous.0).min(1.0);
        let Some(next) = measure(scale) else { break };
        if !((next.width() - sides[0]).abs() <= width_tolerance && (next.height() - sides[1]).abs() <= height_tolerance) {
            break;
        }
        if scale == 1.0 {
            return (scale, next);
        }
        kept = previous;
        previous = (scale, next);
    }
    kept
}

/// Estimate how the measured box changes with scale. When the requested side needs to grow but
/// is locally flat, sample farther out. A fixed stroke can set both edges until other art grows
/// wide enough to extend past it. With `probe_smaller`, sample once at half the current positive
/// scale on a locally flat side that needs to shrink; when that sample changes the side, it comes
/// back with the slopes. Where the slightly larger scale has no box, as past the work limit, a
/// slightly smaller one is sampled.
fn size_slope(
    measure: impl Fn(f64) -> Option<Rect>,
    b: Rect,
    axis: usize,
    scale: f64,
    needs_growth: bool,
    probe_smaller: bool,
) -> Option<([f64; 2], Option<Sample>)> {
    let slopes = |next: Rect, step: f64| [(next.width() - b.width()) / step, (next.height() - b.height()) / step];
    let sample = |step| measure(scale + step).map(|next| slopes(next, step));
    let step = (scale * 1e-4).max(1e-6);
    let local = sample(step).or_else(|| if step < scale { sample(-step) } else { None })?;
    if needs_growth && local[axis].abs() < 1e-12 {
        let mut step = scale.max(1.0);
        for _ in 0..16 {
            let Some(slope) = sample(step) else { break };
            if slope[axis] > 1e-12 {
                return Some((slope, None));
            }
            step *= 2.0;
        }
    }
    if probe_smaller
        && local[axis].abs() < 1e-12
        && scale > 0.0
        && let Some(half) = measure(scale / 2.0)
        && slopes(half, -scale / 2.0)[axis] > 1e-12
    {
        return Some((slopes(half, -scale / 2.0), Some((scale / 2.0, half))));
    }
    Some((local, None))
}

/// The scale `k`, at least 0, whose measured box has length `size` on `axis`, with that box.
/// The search returns the nearest sample when its miss is within 1e-9 of the larger of 1 and
/// `size`, the scale stops moving, a measurement fails, or 16 steps have run. Returns `None`
/// when the starting scale has no box. With `probe_smaller`, also sample once at half the current
/// scale when the measured side is too large and the local slope is flat, and keep that sample
/// when it comes nearer.
fn refit_uniform(measure: impl Fn(f64) -> Option<Rect>, axis: usize, size: f64, start: f64, probe_smaller: bool) -> Option<(f64, Rect)> {
    let tolerance = 1e-9 * size.max(1.0);
    let side = |b: Rect| [b.width(), b.height()][axis];
    let mut k = start.max(0.0);
    let mut b = measure(k)?;
    let mut best = (k, b);
    let mut best_miss = (side(b) - size).abs();
    for _ in 0..16 {
        if best_miss <= tolerance {
            break;
        }
        let got = side(b);
        let Some((slopes, probe)) = size_slope(&measure, b, axis, k, got < size, probe_smaller && got > size) else { break };
        // The step from a half-scale sample can land where nothing is drawn.
        if let Some((at, probed)) = probe
            && (side(probed) - size).abs() < best_miss
        {
            best = (at, probed);
            best_miss = (side(probed) - size).abs();
        }
        let slope = slopes[axis];
        if best_miss <= tolerance || slope.abs() < 1e-12 {
            break;
        }
        let next = (k - (got - size) / slope).max(0.0);
        if next == k {
            break;
        }
        k = next;
        let Some(measured) = measure(k) else { break };
        b = measured;
        let miss = (side(b) - size).abs();
        if miss < best_miss {
            best = (k, b);
            best_miss = miss;
        }
    }
    Some(best)
}

fn reference_index(p: &Value) -> Result<usize> {
    let reference = crate::cmd::number_or(p, "reference", 4.0, "object.setBounds")?;
    if !reference.is_finite() || reference < 0.0 || reference.fract() != 0.0 {
        return Err(crate::cmd::bad("object.setBounds", "`reference` must be a whole number"));
    }
    crate::cmd::in_range(reference, "reference", (0.0, 8.0), "object.setBounds").map(|n| n as usize)
}

/// The visual box of `ids` square to `frame`, as [`Document::oriented_bounds`] measures it: the
/// part of it that scales with the strokes. Symbol instances are measured without the strokes in
/// their art ([`vectorcraft_doc::SymbolBoxes::without_art_strokes`]) unless `art_strokes`, when
/// the scale scales those strokes too. Contour gradients add nothing, because their distances stay.
fn scaling_box(d: &Document, ids: &[NodeId], frame: &OrientedBox, art_strokes: bool) -> Result<Option<Rect>> {
    let (contours, uses) = holds_contour(&d.symbol_boxes(), ids.iter().filter_map(|id| d.node(*id)), |c| c.outset() > 0.0);
    let d = if contours { Cow::Owned(without_contours(d, ids, &uses)) } else { Cow::Borrowed(d) };
    let symbols = d.symbol_boxes().with_exact_geometry();
    let symbols = if art_strokes { symbols } else { symbols.without_art_strokes() };
    let to_local = frame.to_doc().inverse();
    ids.iter().filter_map(|id| d.node(*id)).try_fold(None, |acc, n| {
        let placed = placed_within(n);
        let b = placed.as_ref().unwrap_or(n).transform_bounds_in(&symbols, to_local, true);
        if symbols.bounds_work_limit_hit() { Err(symbol_geometry_limit()) } else { Ok(craft_geom::union_opt(acc, b)) }
    })
}

#[cfg(test)]
thread_local! {
    /// Trial transforms measured by the bounds solver on this thread.
    static DRAWN_SIZE_SAMPLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::{
        BoundsMeasure, DRAWN_SIZE_SAMPLES, OversizedSide, Point, Rect, RefusedTrials, RepeaterExtent, Session, drawn_size, fit_drawn_size,
        fit_uniform, holds_extent_grid, json, larger_scale_on_plateau, nearer_sample, nearest_drawn_step, refit_drawn, refit_uniform,
    };

    #[test]
    fn contour_fitting_checks_only_referenced_symbols_and_visits_each_once() {
        use std::cell::Cell;
        use std::sync::Arc;

        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, Paint};
        use vectorcraft_doc::{Appearance, CharStyle, Document, InlineArt, Node, NodeId, NodeKind, Symbol, TextObject};

        let mut d = Document::new(100.0, 100.0);
        let instance = |id, name: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: super::Affine::IDENTITY });
        let square = |id| {
            let gradient = Gradient { kind: GradientKind::Contour, ..Gradient::default() };
            let mut paint = GradientPaint::new(gradient);
            paint.contour = Some(ContourGradient { direction: ContourDirection::Outward, ..ContourGradient::default() });
            let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look)
        };
        let unused = Arc::new(square(2));
        let outer = Node::group(NodeId(3), vec![Arc::new(instance(4, "Inner")), Arc::new(instance(5, "Outer"))]);
        let inline = Arc::new(square(9));
        for (name, art) in [("Unused", unused.clone()), ("Outer", Arc::new(outer)), ("Inner", Arc::new(square(6))), ("Inline", inline)] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
        }
        let mut text = TextObject::point(Point::ZERO, "A", CharStyle::default());
        text.runs[0].inline = Some(InlineArt::new("Inline"));
        let roots = [instance(7, "Outer"), instance(8, "Outer"), Node::new(NodeId(10), NodeKind::Text(Box::new(text)))];
        let visits = Cell::new(0);
        let (matched, names) = super::holds_contour(&d.symbol_boxes(), roots.iter(), |_| {
            visits.set(visits.get() + 1);
            false
        });
        assert!(!matched);
        assert_eq!(visits.get(), 2, "the art of Inner and Inline, once each");
        let flat = super::without_contours(&d, &[], &names);
        for name in ["Inner", "Inline"] {
            assert!(flat.symbol(name).unwrap().art.appearance.fill_paint().contour().is_none(), "{name}");
        }
        assert!(Arc::ptr_eq(&flat.symbol("Unused").unwrap().art, &unused));
    }

    #[test]
    fn symbols_shown_flat_and_in_perspective_lose_the_contours_of_type_only_in_perspective() {
        use std::sync::Arc;

        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, Paint};
        use vectorcraft_doc::{CharStyle, Document, InlineArt, Node, NodeKind, PerspectiveAttachment, Symbol, SymbolNineSlice, TextObject};

        let mut d = Document::new(100.0, 100.0);
        let mut paint = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Gradient::default() });
        paint.contour = Some(ContourGradient { direction: ContourDirection::Outward, ..ContourGradient::default() });
        let style = CharStyle { fill: Paint::Gradient(Box::new(paint)), ..CharStyle::default() };
        let letter = NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "A", style.clone())));
        let shows = |symbol: &str| NodeKind::SymbolInstance { symbol: symbol.into(), xf: super::Affine::IDENTITY };
        // "Type 2" has the first name that a copy of "Type" would take, and "Outer" also holds itself.
        let members = [shows("Type"), shows("Outer")].map(|kind| Arc::new(Node::new(d.alloc_id(), kind)));
        let arts = [Node::new(d.alloc_id(), letter.clone()), Node::new(d.alloc_id(), letter), Node::group(d.alloc_id(), members.to_vec())];
        for (name, art) in ["Type", "Type 2", "Outer"].into_iter().zip(arts) {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        d.set_symbol_nine_slice("Type", Some(SymbolNineSlice::default()));
        let mut text = TextObject::point(Point::ZERO, "A", style);
        text.runs[0].inline = Some(InlineArt::new("Type"));
        let kinds = [shows("Type"), shows("Outer"), NodeKind::Text(Box::new(text))];
        let layer = d.layers[0].id;
        let mut ids = vec![];
        for (kind, in_perspective) in kinds.iter().flat_map(|kind| [(kind, false), (kind, true)]) {
            let mut n = Node::new(d.alloc_id(), kind.clone());
            if in_perspective {
                let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
                n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("right", 0.0) }));
            }
            assert_eq!(n.projection().is_some(), in_perspective);
            ids.push((n.id, in_perspective));
            d.insert(Some(layer), 0, n).unwrap();
        }
        // No symbol has the next name that a copy of "Type" would take, but an instance refers to it.
        let missing = Node::new(d.alloc_id(), shows("Type 3"));
        let selected: Vec<_> = ids.iter().map(|(id, _)| *id).chain([missing.id]).collect();
        d.insert(Some(layer), 0, missing).unwrap();
        let (found, uses) = super::holds_contour(&d.symbol_boxes(), selected.iter().filter_map(|id| d.node(*id)), |c| c.outset() > 0.0);
        assert!(found, "the type in perspective has contours that count");
        let flat = super::without_contours(&d, &selected, &uses);
        assert!(flat.symbol("Type 3").is_none(), "the missing symbol stays missing");

        let has_contour = |n: &Node| matches!(&n.kind, NodeKind::Text(text) if text.runs[0].style.fill.contour().is_some());
        for (id, in_perspective) in ids {
            let root = flat.node(id).unwrap();
            let name = match &root.kind {
                NodeKind::Text(text) => {
                    assert_eq!(has_contour(root), !in_perspective, "type, in perspective {in_perspective}");
                    text.runs[0].inline.as_ref().unwrap().symbol.clone()
                }
                NodeKind::SymbolInstance { symbol, .. } => symbol.clone(),
                _ => panic!("type or an instance"),
            };
            let mut name = name;
            if let Some(members) = flat.symbol(&name).unwrap().art.children() {
                let [inner, own] = [0, 1].map(|at| match &members[at].kind {
                    NodeKind::SymbolInstance { symbol, .. } => symbol.clone(),
                    _ => panic!("the members are instances"),
                });
                assert_eq!(own, name, "the symbol still holds itself");
                name = inner;
            }
            assert_eq!(has_contour(&flat.symbol(&name).unwrap().art), !in_perspective, "{name}, in perspective {in_perspective}");
            assert_eq!(flat.symbol_nine_slice(&name), d.symbol_nine_slice("Type"), "{name} has the guides of its symbol");
        }
        assert!(Arc::ptr_eq(&flat.symbol("Type 2").unwrap().art, &d.symbol("Type 2").unwrap().art), "the selection does not show it");
    }

    #[test]
    fn retry_step_finds_the_edge_of_a_drawing_interval() {
        let draws = |t| (0.4..=0.6).contains(&t);
        let step = nearest_drawn_step(&draws).unwrap();
        assert!(draws(step));
        assert!(step - 0.4 <= (0.5 - 0.25) / 256.0, "{step}");
        assert_eq!(nearest_drawn_step(&|_| false), None);
    }

    #[test]
    fn hidden_repeater_does_not_trigger_step_fit_for_its_group() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let shape = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let boundary = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [shape, boundary]})).unwrap();
        let repeater = s.execute("object.repeater.make", &json!({"clipped": false})).unwrap()["id"].clone();
        let rect = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 20, "height": 20})).unwrap()["id"].clone();
        s.execute("object.group", &json!({"ids": [repeater, rect]})).unwrap();
        let group = s.doc().unwrap().selection.objects[0];
        assert!(holds_extent_grid(s.doc().unwrap().doc.node(group).unwrap(), RepeaterExtent::All, true));

        s.execute("object.hide", &json!({"ids": [repeater]})).unwrap();
        assert!(!holds_extent_grid(s.doc().unwrap().doc.node(group).unwrap(), RepeaterExtent::All, true));
    }

    #[test]
    fn linked_page_previews_fit_fixed_strokes_without_trial_transforms() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let outer = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 80})).unwrap()["id"].clone();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let inner = s.execute("shape.rectangle", &json!({"x": 115, "y": 130, "width": 40, "height": 30})).unwrap()["id"].clone();
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 20})).unwrap();
        s.execute("select.set", &json!({"ids": [outer, inner]})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let before = s.selection_page_bounds().unwrap();
        s.begin_interaction("Transform").unwrap();
        for (key, target) in [("width", 25.0), ("height", 24.0)] {
            DRAWN_SIZE_SAMPLES.set(0);
            s.preview("object.setBounds", &json!({key: target, "basis": "page", "reference": 0, "proportional": true, "strokes": false})).unwrap();
            let after = s.selection_page_bounds().unwrap();
            let actual = if key == "width" { after.width() } else { after.height() };
            assert!((actual - target).abs() < 1e-6, "{key}: {after:?}");
            assert!(after.origin().distance(before.origin()) < 1e-6, "{before:?} to {after:?}");
            assert_eq!(DRAWN_SIZE_SAMPLES.get(), 0, "{key}: fitting fixed strokes sampled resized art");
        }
        s.commit_interaction().unwrap();
    }

    #[test]
    fn linked_page_preview_reuses_the_first_fitting_box() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50, "radius": 20})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let before = s.selection_page_bounds().unwrap();
        let width = before.width() * 2.0;
        s.begin_interaction("Transform").unwrap();
        DRAWN_SIZE_SAMPLES.set(0);
        s.preview("object.setBounds", &json!({"width": width, "basis": "page", "reference": 8, "proportional": true, "corners": false})).unwrap();
        let after = s.selection_page_bounds().unwrap();
        assert!(
            (after.width() - width).abs() < 1e-6 && Point::new(after.x1, after.y1).distance(Point::new(before.x1, before.y1)) < 1e-6,
            "{before:?} to {after:?}"
        );
        assert_eq!(DRAWN_SIZE_SAMPLES.get(), 1, "the fitted box was measured again for placement");
    }

    #[test]
    fn position_only_page_previews_skip_drawn_size_samples() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50, "radius": 20})).unwrap();
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        for preview in [false, true] {
            s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
            let before = s.selection_page_bounds().unwrap();
            s.begin_interaction("Transform").unwrap();
            DRAWN_SIZE_SAMPLES.set(0);
            s.preview("object.setBounds", &json!({"basis": "page", "reference": 0, "x": before.x0 + 12.0})).unwrap();
            let moved = s.selection_page_bounds().unwrap();
            assert!((moved.origin() - before.origin() - craft_geom::Vec2::new(12.0, 0.0)).hypot() < 1e-6, "{before:?} to {moved:?}");
            s.preview("object.setBounds", &json!({"basis": "page", "reference": 0, "y": before.y0 + 23.0})).unwrap();
            s.commit_interaction().unwrap();
            let samples = DRAWN_SIZE_SAMPLES.get();
            assert_eq!(samples, 0, "preview {preview}: position edits sampled resized art");
            let after = s.selection_page_bounds().unwrap();
            assert!((after.origin() - before.origin() - craft_geom::Vec2::new(0.0, 23.0)).hypot() < 1e-6, "{before:?} to {after:?}");
            assert!((after.width() - before.width()).abs() < 1e-6 && (after.height() - before.height()).abs() < 1e-6, "{before:?} to {after:?}");
        }
    }

    #[test]
    fn refit_uniform_reaches_the_size_of_a_side_that_does_not_scale_in_proportion() {
        // A side whose length grows with the square of the scale: 90 needs a scale of 3.
        let Some((k, b)) = refit_uniform(|k| Some(Rect::new(0.0, 0.0, 10.0 * k * k, k)), 0, 90.0, 1.0, false) else { panic!("no box") };
        assert!((k - 3.0).abs() < 1e-9, "{k}");
        assert!((b.width() - 90.0).abs() < 1e-7 && (b.height() - k).abs() < 1e-9, "{b:?}");
        // No box for the start scale gives None.
        assert_eq!(refit_uniform(|_| None, 0, 50.0, 1.0, false), None);
    }

    /// The art starts just under the work limit and has to shrink a little. The slope sample at a slightly larger
    /// scale is refused, and the search goes on from a smaller one. Growing past the limit stays refused.
    #[test]
    fn a_fit_just_under_the_work_limit_goes_smaller() {
        let limit = 2.0;
        for (start, size, scale, short) in [(limit - 1e-6, 180.0, 1.8, false), (limit - 1e-6, 250.0, limit - 1e-6, true), (3.0, 250.0, 0.0, true)] {
            let refused = RefusedTrials::default();
            let made = std::cell::Cell::new(0);
            let measure = |x: f64, y: f64| {
                if refused.cover([x, y]) {
                    return None;
                }
                made.set(made.get() + 1);
                if x > limit {
                    refused.add([x, y]);
                    return None;
                }
                Some(Rect::new(0.0, 0.0, 100.0 * x, 10.0))
            };
            let one_axis = refit_uniform(|x| measure(x, 1.0), 0, size, start, false);
            let both = refit_drawn(measure, 0, [size, 10.0], (start, 1.0), [true, false], None);
            let fitted = one_axis.map_or(0.0, |(k, _)| k);
            assert!((fitted - scale).abs() < 1e-7, "{size}: {fitted}");
            assert!((both.map_or(0.0, |(x, ..)| x) - scale).abs() < 1e-7, "{size}: {both:?}");
            assert_eq!(refused.leave_short(|| measure(fitted, 1.0).filter(|_| fitted > 0.0), [size, 10.0], [true, false]), short, "{size}");
            assert!(refused.cover([start + 1.0, 1.0]) && !refused.cover([1.0, 1.0]), "{size}");
            assert!(made.get() <= 12, "{size}: {} trials", made.get());
        }
        assert!(!RefusedTrials::default().leave_short(|| None, [250.0, 10.0], [true, false]), "no trial was refused");
    }

    #[test]
    fn refit_uniform_limits_measurements_on_an_oversized_plateau() {
        let calls = std::cell::Cell::new(0);
        let sampled_half = std::cell::Cell::new(false);
        let copy = Rect::new(0.0, 0.0, 10.0, 10.0);
        let measure = |scale| {
            calls.set(calls.get() + 1);
            sampled_half.set(sampled_half.get() || scale == 0.5);
            Some(copy)
        };
        let start = 1.0;
        let (scale, _) = refit_uniform(measure, 0, 5.0, start, true).unwrap();
        assert_eq!(scale, start);
        assert!(sampled_half.get(), "The fit did not measure at half scale.");
        assert!(calls.get() <= 3, "the fit measured {} times", calls.get());
    }

    #[test]
    fn larger_scale_on_plateau_keeps_a_scale_confirmed_by_the_next_probe() {
        let calls = std::cell::Cell::new(0);
        let measure = |scale: f64| {
            calls.set(calls.get() + 1);
            let width = if scale < 0.3 {
                10.0
            } else if scale < 0.6 {
                40.0
            } else {
                70.0
            };
            Some(Rect::new(scale, 0.0, scale + width, 10.0))
        };
        let start = (0.001, measure(0.001).unwrap());
        let unchanged = (1.0, measure(1.0).unwrap());
        let tolerance = 1e-8;
        calls.set(0);

        let (scale, bounds) = larger_scale_on_plateau(measure, 0, 5.0, start);
        assert!((scale - 0.128).abs() < tolerance && (bounds.width() - 10.0).abs() <= tolerance, "{scale}: {bounds:?}");
        assert!(calls.get() <= 16);

        calls.set(0);
        assert_eq!(larger_scale_on_plateau(measure, 0, 5.0, unchanged), unchanged);
        assert_eq!(larger_scale_on_plateau(measure, 0, 10.0, start), start);
        assert_eq!(calls.get(), 0);

        let same_box = |_| Some(start.1);
        assert_eq!(larger_scale_on_plateau(same_box, 0, 5.0, (0.75, start.1)), (1.0, start.1));
        assert_eq!(larger_scale_on_plateau(same_box, 0, 5.0, (2.0_f64.powi(-20), start.1)).0, 2.0_f64.powi(-5));
        assert_eq!(larger_scale_on_plateau(|k| (k < 0.003).then_some(start.1), 0, 5.0, start), start);
    }

    #[test]
    fn refit_uniform_keeps_a_nearer_half_scale_sample_when_its_step_finds_no_box() {
        // 100 wide from a scale of 1, 50 wide from 0.4 and nothing below: from the half-scale
        // sample, the step toward 30 lands at 0.3.
        let measure = |k: f64| (k >= 0.4).then_some(Rect::new(0.0, 0.0, if k >= 1.0 { 100.0 } else { 50.0 }, 10.0));
        let Some((k, b)) = refit_uniform(measure, 0, 30.0, 1.0, true) else { panic!("no box") };
        assert_eq!((k, b.width()), (0.5, 50.0));
    }

    #[test]
    fn fit_uniform_clamps_a_small_size_and_keeps_a_negative_one() {
        // 100 long with 10 of margins that stay: 50 needs a scale of 0.4, 5 gives 0, -50 gives -0.6.
        assert!((fit_uniform(50.0, 100.0, 10.0, 0.0, false) - 0.4).abs() < 1e-12);
        assert_eq!(fit_uniform(5.0, 100.0, 10.0, 0.0, false), 0.0);
        assert!((fit_uniform(-50.0, 100.0, 10.0, 0.0, false) + 0.6).abs() < 1e-12);
        // With strokes that scale, the margins scale with the side: 55 over 110 is 0.5.
        assert!((fit_uniform(55.0, 100.0, 10.0, 0.0, true) - 0.5).abs() < 1e-12);
        assert_eq!(fit_uniform(50.0, 0.0, 0.0, 0.0, false), 1.0);
        // Even when the negative request equals the margin of a shrinking effect, start away from zero.
        assert!(fit_uniform(-10.0, 100.0, 0.0, -10.0, false) < 0.0);
        assert_eq!(drawn_size(-5.0, 10.0, 0.0, false), -25.0);
    }

    #[test]
    fn a_signed_drawn_fit_returns_no_result_when_the_art_has_no_bounds() {
        let rect = Rect::new(0.0, 0.0, 10.0, 20.0);
        assert_eq!(
            fit_drawn_size(
                |_, _| None,
                0,
                [-20.0, 20.0],
                rect,
                [true; 2],
                OversizedSide::TryMinimum { scale: 0.0, kept: [0.0; 2], retry_empty: false },
                (-2.0, 1.0, Point::ORIGIN),
            ),
            None
        );
    }

    #[test]
    fn unlinked_drawn_fit_returns_to_unchanged_scale_on_a_whole_copy_plateau() {
        let copy = Rect::new(0.0, 0.0, 10.0, 10.0);
        let start = (0.05, 1.0, Point::ORIGIN);
        let measure = |_, _| Some(copy);
        let (sx, _, _) = fit_drawn_size(
            measure,
            4,
            [5.0, 10.0],
            copy,
            [true, false],
            OversizedSide::ProbeLarger { measure: &measure, validate: &|_, _| true },
            start,
        )
        .unwrap();
        assert_eq!(sx, 1.0);
    }

    #[test]
    fn unlinked_drawn_fit_rejects_width_growth_beside_a_tall_box() {
        let measure = |x, _| Some(Rect::new(0.0, 0.0, if x < 0.5 { 2.0 } else { 2.05 }, 1e8));
        let start = (0.25, 1.0, Point::ORIGIN);
        let seed = measure(start.0, start.1).unwrap();
        let (sx, _, _) =
            fit_drawn_size(measure, 4, [1.0, 1e8], seed, [true; 2], OversizedSide::ProbeLarger { measure: &measure, validate: &|_, _| true }, start)
                .unwrap();
        assert_eq!(sx, start.0);
    }

    #[test]
    fn unlinked_drawn_fit_probes_larger_scales_with_a_separate_measure() {
        let draw = |x: f64, y: f64| {
            assert!(x < 0.0 && y < 0.0);
            Rect::new(0.0, 0.0, if x.abs() < 0.4 { 10.0 } else { 40.0 }, 10.0)
        };
        let start = (-0.0625, -1.0, Point::ORIGIN);
        let seed = draw(start.0, start.1);
        let calls = std::cell::Cell::new(0);
        let limit = std::cell::Cell::new(usize::MAX);
        let measure = |x, y| {
            calls.set(calls.get() + 1);
            (calls.get() <= limit.get()).then(|| draw(x, y))
        };
        let fit = |probe: BoundsMeasure<'_>| {
            fit_drawn_size(
                measure,
                4,
                [-5.0, -10.0],
                seed,
                [true, false],
                OversizedSide::ProbeLarger { measure: probe, validate: &|_, _| true },
                start,
            )
            .unwrap()
        };

        let base = fit(&|_, _| None);
        assert_eq!(base, (start.0, start.1, craft_geom::reference_point(seed, 4)));
        limit.set(calls.replace(0));

        let (sx, sy, _) = fit(&|x, y| Some(draw(x, y)));
        assert!(sx < base.0);
        assert_eq!(draw(sx, sy), seed);
        assert_eq!(calls.get(), limit.get());
    }

    #[test]
    fn unlinked_drawn_fit_keeps_the_prior_box_when_larger_scales_are_refused() {
        let measure = |x, y| Some(Rect::new(x, y, x + 10.0, y + 10.0));
        let start = (0.125, 0.25, Point::ORIGIN);
        let seed = measure(start.0, start.1).unwrap();
        let calls = std::cell::Cell::new([0, 0]);
        let validate = |x, y| {
            let mut count = calls.get();
            assert!((x > start.0 && y == start.1) || (x == start.0 && y > start.1));
            count[usize::from(y > start.1)] += 1;
            calls.set(count);
            false
        };

        for (size, expected) in [([5.0, 5.0], [1, 1]), ([5.0, 10.0], [1, 0]), ([10.0, 10.0], [0, 0])] {
            let fit = fit_drawn_size(measure, 4, size, seed, [true; 2], OversizedSide::ProbeLarger { measure: &measure, validate: &validate }, start);
            assert_eq!(fit, Some((start.0, start.1, craft_geom::reference_point(seed, 4))));
            assert_eq!(calls.replace([0, 0]), expected);
        }
    }

    #[test]
    fn unlinked_drawn_fit_shrinks_an_oversized_whole_copy_plateau() {
        let measure = |x: f64, _| Some(Rect::new(0.0, 0.0, 10.0 + 25.0 * (90.0 * x / 25.0).floor(), 10.0));
        let start = (1.16, 1.0, Point::ORIGIN);
        let seed = measure(start.0, start.1).unwrap();
        let (sx, sy, _) = fit_drawn_size(
            measure,
            4,
            [85.0, 10.0],
            seed,
            [true, false],
            OversizedSide::ProbeLarger { measure: &measure, validate: &|_, _| true },
            start,
        )
        .unwrap();
        assert_eq!(measure(sx, sy).unwrap().width(), 85.0);
    }

    #[test]
    fn a_sample_that_meets_both_tolerances_stays_ahead_of_a_nearer_sum() {
        let t = 1e-3;
        let miss = |b: Rect| (b.width() - 10.0).abs() + (b.height() - 10.0).abs();
        let met = |b: Rect| (b.width() - 10.0).abs() <= t && (b.height() - 10.0).abs() <= t;
        let start = (1.0, 1.0, Rect::new(0.0, 0.0, 20.0, 20.0));
        let meets = (0.5, 1.0, Rect::new(0.0, 0.0, 10.0 + 0.9 * t, 10.0 + 0.9 * t));
        let nearer_sum = (1.0, 0.5, Rect::new(0.0, 0.0, 10.0 + 1.1 * t, 10.0));
        assert_eq!(nearer_sample(start, [Some(meets), Some(nearer_sum)], met, miss), meets);
        assert_eq!(nearer_sample(start, [None, Some(nearer_sum)], met, miss), nearer_sum);
    }

    #[test]
    fn unlinked_drawn_fit_keeps_a_nearer_half_scale_sample_when_its_step_finds_no_box() {
        let measure = |x: f64, y: f64| (x >= 0.4).then_some(Rect::new(0.0, 0.0, if x >= 1.0 { 100.0 } else { 50.0 }, 10.0 * y));
        let start = (1.0, 1.0, Point::ORIGIN);
        let seed = measure(start.0, start.1).unwrap();
        let (sx, sy, _) = fit_drawn_size(
            measure,
            4,
            [30.0, 10.0],
            seed,
            [true, false],
            OversizedSide::ProbeLarger { measure: &measure, validate: &|_, _| true },
            start,
        )
        .unwrap();
        assert_eq!((sx, sy), (0.5, 1.0));
    }

    #[test]
    fn unlinked_drawn_fit_keeps_a_half_scale_sample_when_the_other_scale_has_no_box() {
        // No box for a y scale above 1, so the slope along y cannot be measured.
        let measure = |x: f64, y: f64| (x >= 0.4 && y <= 1.0).then_some(Rect::new(0.0, 0.0, if x >= 1.0 { 100.0 } else { 50.0 }, 10.0 * y));
        let start = (1.0, 1.0, Point::ORIGIN);
        let seed = measure(start.0, start.1).unwrap();
        let (sx, sy, _) = fit_drawn_size(
            measure,
            4,
            [30.0, 10.0],
            seed,
            [true, true],
            OversizedSide::ProbeLarger { measure: &measure, validate: &|_, _| true },
            start,
        )
        .unwrap();
        assert_eq!((sx, sy), (0.5, 1.0));
    }

    #[test]
    fn refit_drawn_prefers_the_box_that_meets_both_tolerances() {
        // The start box is 2e-6 too wide (outside the 1e-9 width tolerance). The step lands on the
        // right width with the height 3e-6 too tall (inside the 1e-4 height tolerance), a larger
        // summed miss than the start's.
        let measure = |sx: f64, _sy: f64| {
            let width = 0.05 * sx + 2e-6;
            let height = if sx < 1.0 { 100_000.000_003 } else { 100_000.0 };
            Some(Rect::new(0.0, 0.0, width, height))
        };
        let tolerances = [1e-9, 1e-4];
        let Some((sx, _, _)) = refit_drawn(measure, 0, [0.05, 100_000.0], (1.0, 1.0), [true, false], Some(tolerances)) else {
            panic!("refit_drawn found no box");
        };
        assert!(sx < 1.0, "the start scale came back: {sx}");
        let Some(b) = measure(sx, 1.0) else { panic!("no box") };
        assert!((b.width() - 0.05).abs() <= tolerances[0], "width {}", b.width());
        assert!((b.height() - 100_000.0).abs() <= tolerances[1], "height {}", b.height());
    }
}
