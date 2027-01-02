//! Path editing commands (used by the Pen and Direct Selection tools and Object → Path).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, Anchor, AnchorKind, Anchors, CubicBez, PathData, Point, SubPath, Vec2};
use craft_pathops::addons::pathtools::COINCIDENCE;
use craft_pathops::addons::{ReshapeMode, reshape_segment};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{drawn_as_stored, drawn_transform, drawn_transforms};
use vectorcraft_doc::{AnchorRef, AreaFit, Document, Node, NodeId, NodeKind, RepeaterExtent, Scaling, SegmentRef, Selection, TextKind, TextObject};
use vectorcraft_tools::addons::box3d::CustomShape;
use vectorcraft_tools::shared::{PointIndex, backward, lies_along};

use super::create::anchor_from_json;
use super::draw2::usize_opt;
use super::object::{PlacedAnchors, placed_anchors};
use super::oncanvas::{holding, on_canvas, stored_move, stored_offset, stored_point, stored_transform};
use super::pathops::Beside;
use super::{
    CommandSpec, Result, Session, bad, check_numbers, check_switches, cmd, f64_or, f64_req, finite_numbers, has_anchors, has_doc, has_selected_path,
    has_selection, ids_param, index_opt, number_or, object_param, ok, str_param, switch_or, targets,
};
use crate::EngineError;
use crate::history::TransformAgain;

mod edges;
mod follow;
pub(in crate::cmd) use follow::{Followed, SegmentMotion, keeping_shared};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "path.editSegment",
            "Delete or Straighten Segment",
            [],
            None,
            "{id, subpath?: index (0), segment: index, operation: delete|straighten, with?: [{id, subpath?, segment, reversed?: bool}] (segments of paths edited the same way, each once; reversed makes no difference here)} delete a path's segment and keep the remaining curves, or straighten just that segment without moving either anchor or its other handle. One undo step",
            has_doc,
            edit_segment
        ),
        cmd!(
            "path.appendAnchor",
            "Add Anchor (Pen)",
            [],
            None,
            "{id, x, y, in?: [x,y], out?: [x,y], subpath?: usize (the open subpath to extend, 0 included; an invalid or closed one is an error; default: the last open subpath), drawn?: bool (false; true: as in path.moveAnchor)} append to the end of an open subpath",
            has_doc,
            |s, p| on_canvas(s, p, "path.appendAnchor", append_anchor)
        ),
        cmd!(
            "path.close",
            "Close Path",
            [],
            None,
            "{id, subpath?: usize (the open subpath to close, 0 included; default: the last open one), at?: [x,y] (move the first anchor there, its handles with it, before `in` and `out` are placed), in?: [x,y] (handle into the first anchor, placed as path.setHandle places it: a smooth first anchor keeps its outgoing handle in line at its own length, a corner keeps it where it is), out?: [x,y] (the first anchor's outgoing handle, placed after `in`; the anchor becomes a corner), independent?: bool (`in` makes the first anchor a corner and leaves its outgoing handle), drawn?: bool (false; true: as in path.moveAnchor)}",
            has_doc,
            |s, p| on_canvas(s, p, "path.close", close)
        ),
        cmd!(
            "path.moveAnchors",
            "Move Anchors",
            [],
            None,
            "{dx, dy (a move by 0, or one that the pixel-grid snap of pixel-aligned paths takes back, changes nothing and records no undo step), patterns?: bool (Transform Patterns: pattern fills and strokes transform with the objects that move whole; default: prefs transformPatternTiles), interpolate?: bool (Interpolate Control Points: the handles of each segment with one moved end are re-mapped by the turn, scale and move that take its old ends to its new ends; default: prefs interpolateControlPoints), drawn?: bool (false; true: (dx, dy) is a move on the canvas: anchors in a blend key that the blend draws turned are moved so that each is drawn (dx, dy) from where it was, also with keys turned differently, and the key keeps its turn and its other points), with?: [{id, anchors: [[subpath, anchor], ...], splits?: [[subpath, segment, x, y], ...], onEdges?: [[subpath, anchor, edgeId, edgeSubpath, segment], ...], select?: bool (true), outline?: bool (false)}, ...] (anchors of other paths that move with the selection and join it in the same undo step, as the Shared Points tool sends; an item with select: false moves without joining it, and Transform Again of that move takes what the move of the selection takes along then: with outline: true, the anchors that clipping masks hide outside Outline view too; splits: segments that get an anchor at (x, y), which moves too, in the same undo step: the point has to be on the segment, an end of the segment as near it is used instead, and a move that changes nothing adds none; onEdges: each entry names an anchor on the item path and the edge it lies on. The anchor keeps its place on that edge when the edge changes; with splits or onEdges, anchors can be left out; a locked or hidden path is refused), meshPoints?: [{id, index | points: [index…]}…] (points of gradient meshes or mesh, warp or top object envelopes, numbered as in object.mesh.movePoints: they move in the same undo step and the other points of those objects stay, as a Direct Selection drag of mesh points picked with anchors sends them; a point that is not there and a locked or hidden object are refused, and Transform Again does not repeat such a move)} move direct-selected anchors (whole paths if fully selected); with Live Corners that store a radius (rounded, or straightened by an earlier move), each selected anchor's uncut corner moves by (dx, dy) and is recut at its radius, so a grabbed arc end can move off a snap target, and a straightened corner that bends again rounds again; refused while an object of a symbol instance's art is selected",
            has_selection,
            move_anchors
        ),
        cmd!(
            "path.setHandle",
            "Move Direction Handle",
            [],
            None,
            "{id (a path, or type on a path), subpath?, anchor, which: \"in\"|\"out\", x, y, independent?: bool, symmetric?: bool, link?: bool, proportional?: bool, at?: [x,y], drawn?: bool (true: as in path.moveAnchor), with?: [{id, subpath?, anchor, which: \"in\"|\"out\"}, ...] (additional path handles to move in the same undo step. When both sides of an anchor are requested, both handles go to (x, y) and the anchor becomes a corner. When only one side is requested and both handles originally matched the primary pair, the anchor takes the primary pair and kind. A locked or hidden path is refused), follow?: [{id, anchors: [[subpath, anchor], ...], onEdges?: [[subpath, anchor, edgeId, edgeSubpath, segment], ...]}, ...] (anchors of other paths at the same place: each handle that ended where a moved or turned one did, or is on the same edge and ended near it, still does; a smooth anchor turns its other handle too, unless independent. onEdges: each entry names an anchor on the item path and the edge it lies on. The anchor keeps its place on that edge when the edge changes; with it, anchors can be left out. A locked or hidden path is refused)} move a direction handle; independent moves only that side and makes the anchor a corner; symmetric mirrors the other handle about the anchor without changing its kind (not at an open end, where no segment leaves the anchor on that side); link makes the anchor smooth with the other handle in line at its own length (a retracted one is pulled out to the moved handle's length where a segment leaves the anchor on its side); proportional keeps the handle on its line, at the point nearest (x, y), and scales the other handle along its own line by the same factor, without changing the anchor's kind (past the anchor both retract; a retracted other handle stays so; a handle with no length is refused); independent and symmetric cannot both be true, link cannot go with either, and proportional cannot go with any of the three; all default false; at moves the anchor and both handles before placing the chosen handle",
            has_doc,
            set_handles
        ),
        cmd!(
            "path.moveHandles",
            "Move Direction Handles",
            [],
            None,
            "{handles: [{id, subpath?, anchor, which: \"in\"|\"out\"}, ...], dx, dy, independent?: bool, drawn?: bool (false; true: as in path.moveAnchors), shared?: bool (false; true, as the Shared Points tool sends: listed anchors at one place whose two handles were at the same places too stay alike, also when one is smooth and another a corner), follow?: [{id, anchors: [[subpath, anchor], ...], onEdges?: [[subpath, anchor, edgeId, edgeSubpath, segment], ...]}, ...] (as in path.setHandle, for the anchors of all the listed handles)} move several direction handles by (dx, dy) as one undo step; an anchor with one handle listed moves it as path.setHandle does (a smooth anchor turns its other handle in line at its own length), and an anchor with both handles listed moves both and becomes a corner; independent (default false) makes every listed handle's anchor a corner and leaves its other handle; a handle listed twice moves once; a move by 0, 0 changes only the anchors it makes corners, so a live shape with no such anchor stays live and one with such an anchor becomes a plain path, and with none it changes nothing and records no undo step; an empty list, a missing or unknown path, subpath or anchor, or a which other than \"in\" or \"out\" is refused",
            has_doc,
            move_handles
        ),
        cmd!(
            "path.moveAnchor",
            "Move Anchor Point",
            [],
            None,
            "{id (a path, or type on a path), subpath?, anchor, x, y, drawn?: bool (false; true: the coordinates are where the canvas shows the object, which differs from where it is stored inside a blend key that the blend turns along its spine; the key keeps that turn and its other points stay where they are drawn)} move one anchor to (x, y), its handles with it; with Live Corners that store a radius (rounded, or straightened by an earlier move), the uncut corner moves by the delta from the drawn anchor to (x, y) and is recut at its radius, so the drawn anchor can finish away from (x, y), and a straightened corner that bends again rounds again",
            has_doc,
            |s, p| on_canvas(s, p, "path.moveAnchor", move_anchor)
        ),
        cmd!(
            "path.setAnchors",
            "Set Anchors",
            [],
            None,
            "{id, subpaths: [{anchors: [{x,y,in?,out?,smooth?: bool (left out: smooth when both handles are pulled out and in line)}], closed}]} replace a path's geometry; selected anchors, segments and the key anchor the new geometry does not have leave the selection, and the path is deselected when none of its selected anchors is left or it has no points; new geometry whose bounds reach past the document's coordinate limit (4000000 points from the origin on either axis, 1000000000 on an infinite canvas) is an error; with Global Edit on, the change is passed on from what is still selected after that; the geometry the path has already records no undo step, and a live shape stays live. On area type or type on a path outside perspective it replaces the type path, in document coordinates: at least one subpath and at least two anchors in each, else an error; type that is hidden or locked, or on a locked artboard, is an error; the type flows again, a new height along the frame's own axes turns Auto Size off, and the geometry it has already records no undo step",
            has_doc,
            set_anchors
        ),
        cmd!(
            "path.reverse",
            "Reverse Path Direction",
            ["Object", "Path"],
            None,
            "{ids?|id?, subpath?: usize (reverse only this subpath of each path, 0 included; default: every subpath), reversed?: bool (true: every subpath runs counter-clockwise on screen, false: clockwise, the Attributes panel's Reverse Path Direction On / Off; omitted: flip each path; with subpath, the direction is not read: that subpath is flipped)} the paths in ids or the selection (groups and compound paths: the paths inside), as one undo step; when every subpath of a path or compound path turns alike, its strokes' width profiles (sides swapped) and pen pressure, tilt, bearing and rotation turn with it, so they draw as before → {changed: paths}",
            has_selected_path,
            reverse
        ),
        cmd!(
            "path.join",
            "Join",
            ["Object", "Path"],
            Some("Cmd+J"),
            "{ids?: [path, ...] (default: the selected paths; a compound path ID expands to its open member paths), subpaths?: [usize, usize] (needs ids: which subpaths to join, two of one path or one of each of two paths; one index twice closes that subpath of one path; default: every open subpath of each path), ends?: [\"first\"|\"last\", \"first\"|\"last\"] (which end of each path to join, for exactly two open paths/subpaths; default without ids: direct-selected ends if any, else the nearest pair; default with ids: the nearest pair), drawing?: bool (default false; with two ids and subpaths, true refits current gradient swatches already fitted to the path that is kept), to?: \"corner\"|\"smooth\" (the joined anchor: corner retracts both handles, smooth pulls handles in line with the neighbours, or with its curves where both neighbours are at one point, across them where the path turns straight back)} join up to 20,000 open paths/subpaths at once into one (the first keeps its id, selected; when one of the others is the clipping path of a group or layer, or is in it, that one is kept instead; paths of different clipping paths, neither inside the other, are an error), or close a single open path; a joined path of three or more anchors whose own two ends lie on one another is closed too, with one anchor there, unless ends is given or, without ids, ends of both but not all four are direct-selected; the ends of a blend key that the blend turns along its spine are joined where the canvas shows them; without ids and ends, direct-selected anchors lying on one another along a path merge into one anchor instead",
            has_selected_path,
            join
        ),
        cmd!(
            "path.average",
            "Average…",
            ["Object", "Path"],
            Some("Cmd+Alt+J"),
            "{axis?: \"horizontal\" (level: only y changes)|\"vertical\" (only x changes)|\"both\" (default)} move the direct-selected anchors, or every anchor of the selected paths, to their average place, their handles with them, as one undo step; anchors of a blend key that the blend turns along its spine are averaged and moved where the canvas shows them, and the key keeps its turn and its other points; anchors that are there already change nothing and record no undo step",
            has_selected_path,
            average
        ),
        cmd!(
            "path.averageJoin",
            "Average & Join…",
            ["Object", "Path"],
            Some("Cmd+Alt+Shift+J"),
            "{to: \"corner\"|\"smooth\" (the joined anchor: corner retracts both handles, smooth pulls handles in line with the neighbours, or with its curves where both neighbours are at one point, across them where the path turns straight back), ids?: [path, ...] (default: the selection, whose closed paths are skipped; a compound path ID expands to its open member paths; a path without an open subpath, or one listed twice, also as a member of a listed compound path, is an error)} move two open path ends to their midpoint and join them there, as one undo step: without ids, two direct-selected anchors, which must be open path ends; with ids, or with no anchor direct-selected, the nearest ends of the two open subpaths of the paths in ids or the selection (or both ends of a single one of three or more anchors, closing it). Two paths whose other two ends lie on one another become a closed path when it has three or more anchors, unless ids is left out and the ends are direct-selected; the ends of a blend key that the blend turns along its spine are measured and joined where the canvas shows them; path.join says which path is kept → the joined path stays selected",
            has_selected_path,
            average_join
        ),
        cmd!(
            "path.convertAnchors",
            "Convert Anchor Points",
            [],
            None,
            "{to: \"corner\"|\"smooth\"} convert the direct-selected anchors (all anchors of fully selected paths, every point of a selected blend's spine; a spine from Replace Spine changes only its handles, its points and the keys' spread along it staying as they are) as one undo step: corner retracts both handles, smooth pulls handles in line with the neighbours, or with the anchor's curves where both neighbours are at one point (across them where the path turns straight back); a smooth anchor with both handles keeps them, and an anchor with no direction there, such as a single point, stays as it is. When every anchor already has the requested form, a live shape stays live and the command records no undo step",
            has_selection,
            convert_anchors
        ),
        cmd!(
            "path.deleteAnchors",
            "Delete Anchor Points",
            [],
            None,
            "{keepEmpty?: bool (keep a compound path left with no members)} delete the direct-selected anchors and their segments, opening closed paths there, and delete objects selected whole alongside them; what remains of a path stays selected, so a second Delete removes it (the Delete key, unless the deleteKeepsPathsJoined preference is on)",
            has_anchors,
            delete_anchors
        ),
        cmd!(
            "path.reshape",
            "Reshape",
            [],
            None,
            "{id, x, y, dx, dy, tol=3 (0 or more), focal?: [[subpath, anchor]…], radius?} Reshape tool: grab the path at (x, y) (adding an anchor there unless one is within tol) and drag it by (dx, dy). The grabbed anchor and the anchors in focal are focal points and move by the whole drag. Anchors that are not direct-selected stay in place (a path selected whole, or not selected, has every anchor selected), and so do an open path's two ends unless they are focal points. A selected anchor between two focal points moves whole; one between a focal point and an anchor that stays takes a share of the drag that falls smoothly from 1 at the focal point to 0 at the anchor that stays, by its distance along the path's control polygon. A closed subpath with every anchor selected moves whole; a subpath with no focal point does not move. With radius, only the grabbed point's subpath changes: anchors follow with a smooth falloff over radius, measured along the path (0 or more), whatever the selection; focal and radius cannot be used together. Without focal (or with focal null) and without radius, the earlier rule applies: the selection does not matter, an open path stretches from the grabbed point to its two ends, and on a closed path the anchors follow with the falloff over half the diagonal of the subpath's bounding box; the Reshape tool always sends focal",
            has_doc,
            reshape
        ),
        cmd!(
            "path.insertAnchor",
            "Add Anchor Point",
            [],
            None,
            "{id (a path, or type on a path), subpath?, segment, t: 0..1, selectAnchor?: bool (the path becomes the selection with only the new anchor direct-selected, also when it is selected), with?: [{id, subpath?, segment, reversed?: bool, t?: 0..1, matchCurve?: bool}] (segments of paths that get an anchor at t too, at 1 - t when reversed, or at a t of their own, which cannot go with reversed, each once; matchCurve (default false) first gives the segment the handles of the main one, from the other end when reversed, and requires the drawn ends to coincide within 0.002 pt in the requested direction; the handles can be any distance apart; changing them expands the listed path's Live Corners and returns a warning; their new anchors are direct-selected too with selectAnchor or when the path isn't selected, and otherwise each path keeps its own selection)} add an anchor at t on the segment → {anchor}; the direct-selected anchors and selected segments keep the same points (a selected segment it splits stays selected as its two halves), and a path that isn't selected becomes the selection with the new anchor direct-selected; type on a path is left selected whole, with no direct-selected anchors (with selectAnchor, or when it wasn't selected, it becomes the selection); on a path with rounded Live Corners, an anchor added on a side keeps the corners live (the selection follows its corners) unless matchCurve changes the handles; an anchor added on a corner's arc makes the path plain and answers with a warning",
            has_doc,
            insert_anchor
        ),
        cmd!(
            "path.cutAtAnchors",
            "Cut Path at Selected Anchor Points",
            [],
            None,
            "{} cut the paths at their direct-selected anchors (one undo step): a closed path opens there, an open one becomes one path per piece (a clipping path or a key of a blend stays one path, with a subpath per piece); one of each cut's two coincident anchors stays selected; the paths keep the source's fill and stroke settings except that every stroke's alignment becomes Center (in a path of several subpaths, the other subpaths' strokes too) → {ids}",
            has_anchors,
            cut_at_anchors
        ),
    ]
}

pub(super) fn path_mut(d: &mut vectorcraft_doc::Document, id: NodeId) -> Result<&mut PathData> {
    let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
    CustomShape::anchors_edited(n);
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None; // editing anchors expands a live shape
            Ok(path)
        }
        _ => Err(EngineError::Other(format!("object {id} is not a path"))),
    }
}

/// Transform `anchors` of path `id` by `xf` when the path has cut Live Corners: the anchors of its
/// uncut outline move (with `interpolate` and a move, as [`move_interpolating_handles`] moves
/// them) and the corners are cut again with the same radii, so they stay live
/// ([`vectorcraft_doc::edit_corner_anchors`]). Returns `None`, changing no outline, for a path
/// without cut corners, which is then edited through [`path_mut`].
fn transform_live_corner_anchors(
    d: &mut vectorcraft_doc::Document,
    id: NodeId,
    anchors: &BTreeSet<AnchorRef>,
    xf: craft_geom::Affine,
    interpolate: bool,
) -> Option<()> {
    let n = d.node_mut(id)?;
    CustomShape::anchors_edited(n);
    let NodeKind::Path { path, live, .. } = &mut n.kind else { return None };
    let c = xf.as_coeffs();
    vectorcraft_doc::edit_corner_anchors(path, live, anchors, |base, set| {
        if interpolate && c[..4] == [1.0, 0.0, 0.0, 1.0] {
            move_interpolating_handles(base, set, Vec2::new(c[4], c[5]));
        } else {
            for &(si, ai) in set {
                if let Some(a) = base.anchor_mut(si, ai) {
                    *a = a.transform(xf);
                }
            }
        }
    })
}

/// For each anchor of path `id` as drawn (per subpath), the anchor of its uncut outline it comes
/// from ([`vectorcraft_doc::LiveCorners::sources`]), or `None` when `id` is not a path.
fn corner_sources(d: &Document, id: NodeId) -> Option<Vec<Vec<usize>>> {
    let NodeKind::Path { path, live, .. } = &d.node(id)?.kind else { return None };
    Some(vectorcraft_doc::LiveCorners::new(path, live.as_deref())?.sources().to_vec())
}

/// After the anchors of path `id` as drawn changed from `before` to `after` (each listing the
/// corners they come from, as [`corner_sources`] gives them), point the selected anchors and the
/// key anchor of `sel` on that path at the anchors of the same corners, and drop the path's
/// selected segments. An unchanged layout leaves `sel` as it is.
fn remap_corner_anchors(sel: &mut Selection, id: NodeId, before: &[Vec<usize>], after: &[Vec<usize>]) {
    if before == after {
        return;
    }
    let source = |(si, ai): AnchorRef| before.get(si).and_then(|v| v.get(ai)).copied();
    let drawn =
        |k: usize| after.iter().enumerate().flat_map(move |(si, v)| v.iter().enumerate().filter(move |(_, s)| **s == k).map(move |(ai, _)| (si, ai)));
    if let Some(set) = sel.anchors.get_mut(&id) {
        let corners: BTreeSet<usize> = set.iter().filter_map(|r| source(*r)).collect();
        *set = corners.into_iter().flat_map(drawn).collect();
    }
    if let Some((key, r)) = sel.key_anchor
        && key == id
    {
        sel.key_anchor = source(r).and_then(|k| drawn(k).next()).map(|r| (id, r));
    }
    sel.segments.remove(&id);
}

/// Snap pixel-aligned path `id`, or the pixel-aligned compound path that holds it, to the pixel
/// grid again, with `sel` following its anchors when the snap cuts its Live Corners again with a
/// different layout ([`remap_corner_anchors`]). `masks` is for all the paths of the edit.
fn snap_keeping_selection(
    d: &mut Document,
    id: NodeId,
    sel: &mut Selection,
    before: Option<&[Vec<usize>]>,
    masks: &mut vectorcraft_doc::TransformedMasks,
) -> bool {
    let top = compound_or_self(d, id);
    let snapped = d.node_mut(top).is_some_and(|n| super::object::snap_if_aligned_with(n, masks));
    if let (Some(before), Some(after)) = (before, corner_sources(d, id)) {
        remap_corner_anchors(sel, id, before, &after);
    }
    snapped
}

/// Whether `apply` on a copy of the active document, followed by the pixel-grid snap that
/// [`Session::edit`] makes, leaves the document as it was (a nudge that the snap of a
/// pixel-aligned path takes back). Without a pixel-aligned path among `ids` (or a compound path
/// holding one) the answer is `false` without trying. An anchor edit turns a live rectangle or
/// polygon into a live path with the same outline, radii and kinds; that conversion alone counts
/// as no change, while any change to the uncut outline or the corner settings still counts.
/// `selection` is what `apply` moves.
fn snap_undoes(
    s: &Session,
    selection: &Selection,
    ids: impl IntoIterator<Item = NodeId>,
    apply: impl FnOnce(&mut Document, &mut Selection) -> Result<()>,
) -> Result<bool> {
    let st = s.doc()?;
    let ids: Vec<NodeId> = ids.into_iter().collect();
    if !ids.iter().any(|&id| st.doc.node(compound_or_self(&st.doc, id)).is_some_and(|n| n.extras().pixel_aligned)) {
        return Ok(false);
    }
    let mut doc = (*st.doc).clone();
    let mut sel = selection.clone();
    apply(&mut doc, &mut sel)?;
    super::refresh_pixel_aligned(&st.doc, &mut doc);
    for &id in &ids {
        let (Some(NodeKind::Path { path, live, .. }), Some(anchors)) = (st.doc.node(id).map(|n| &n.kind), selection.anchors.get(&id)) else {
            continue;
        };
        // Relative radii of corners the edit bent and the snap straightened again are converted
        // twice, and can come back off by rounding: an outline back where it was, with the same
        // kinds and those radii, counts as no change.
        if let Some(vectorcraft_doc::LiveShape::Path { base, radii, kinds, radii_relative: true }) = live.as_deref() {
            if let Some(NodeKind::Path { path: after_path, live: after, .. }) = doc.node_mut(id).map(|n| &mut n.kind)
                && let Some(vectorcraft_doc::LiveShape::Path { base: b, radii: r, kinds: k, radii_relative: true }) = after.as_deref()
                && b == base
                && k == kinds
                && r.len() == radii.len()
                && r.iter().zip(radii).all(|(x, y)| (x - y).abs() <= 1e-12 * x.abs().max(y.abs()).max(1.0))
            {
                after.clone_from(live);
                after_path.clone_from(path);
            }
            continue;
        }
        // A live path keeps its variant through an anchor edit, so only a rectangle or polygon
        // needs the comparison below.
        if !matches!(live.as_deref(), Some(vectorcraft_doc::LiveShape::Rectangle { .. } | vectorcraft_doc::LiveShape::Polygon { .. })) {
            continue;
        }
        // The path and live shape the same anchors, left where they are, would turn this path
        // into. The drawn path is cut from the live shape, and a recut can differ from the stored
        // path by rounding, so the live shapes are compared and both fields are restored.
        let (mut converted_path, mut converted) = (path.clone(), live.clone());
        if vectorcraft_doc::edit_corner_anchors(&mut converted_path, &mut converted, anchors, |_, _| {}).is_none() {
            continue;
        }
        if let Some(NodeKind::Path { path: after_path, live: after, .. }) = doc.node_mut(id).map(|n| &mut n.kind)
            && *after == converted
        {
            after.clone_from(live);
            after_path.clone_from(path);
        }
    }
    // A live shape put back above has its stored settings again.
    for &id in selection.anchors.keys() {
        if let (Some(was), Some(n)) = (st.doc.node(id), doc.node_mut(id)) {
            CustomShape::restore_unchanged(was, n);
        }
    }
    Ok(doc == *st.doc)
}

/// Refuses tool actions on a hidden or locked path.
fn check_drawn_path(s: &Session, id: NodeId, cmd: &str) -> Result<()> {
    if s.in_tool_actions { super::edit::check_editable(&s.doc()?.doc, &[id], cmd) } else { Ok(()) }
}

fn append_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "path.appendAnchor")?.ok_or_else(|| bad("path.appendAnchor", "missing id"))?;
    check_drawn_path(s, id, "path.appendAnchor")?;
    let a = anchor_from_json(p, "path.appendAnchor")?;
    let subpath = index_opt(p, "subpath", "path.appendAnchor")?;
    let fit = s.swatch_fit(id);
    s.edit("Pen", |d, sel| {
        let path = path_mut(d, id)?;
        let si = match subpath {
            // An explicit subpath is honoured, 0 included, or refused: never swapped for another.
            Some(si) => match path.subpaths.get_mut(si).filter(|sp| !sp.closed) {
                Some(sp) => {
                    sp.anchors.push(a);
                    si
                }
                None => return Err(bad("path.appendAnchor", format!("subpath {si} is not an open subpath"))),
            },
            None => match path.subpaths.iter_mut().enumerate().rev().find(|(_, sp)| !sp.closed) {
                Some((si, sp)) => {
                    sp.anchors.push(a);
                    si
                }
                None => {
                    path.subpaths.push(SubPath::new(vec![a], false));
                    path.subpaths.len() - 1
                }
            },
        };
        let ai = path.subpaths[si].anchors.len() - 1;
        fit.refit(d);
        let top = compound_or_self(d, id);
        sel.set([top]);
        sel.anchors.insert(id, BTreeSet::from([(si, ai)]));
        Ok(())
    })?;
    ok()
}

/// Close the active open subpath of `id`, optionally setting the handles of the first anchor. The
/// incoming handle moves as Move Direction Handle moves it: the outgoing handle turns with it only
/// on a smooth anchor, so the first segment of a path that starts at a corner keeps its shape.
/// `at` first moves the anchor, its handles with it (the Pen's closing drag with Space held).
fn close(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "path.close")?.ok_or_else(|| bad("path.close", "missing id"))?;
    check_drawn_path(s, id, "path.close")?;
    let subpath = index_opt(p, "subpath", "path.close")?;
    let handle = |key: &str| match p.get(key).filter(|h| !h.is_null()) {
        None => Ok(None),
        Some(h) => finite_numbers(h).map(|[x, y]| Some(Point::new(x, y))).ok_or_else(|| bad("path.close", format!("`{key}` must be [x, y]"))),
    };
    let at = handle("at")?;
    let h_in = handle("in")?;
    let h_out = handle("out")?;
    let independent = switch_or(p, "independent", false, "path.close")?;
    let fit = s.swatch_fit(id);
    s.edit("Close Path", |d, sel| {
        let path = path_mut(d, id)?;
        let sp = match subpath {
            Some(si) => path.subpaths.get_mut(si).filter(|s| !s.closed).ok_or_else(|| EngineError::Other("path is already closed".into()))?,
            None => path.subpaths.iter_mut().rev().find(|s| !s.closed).ok_or_else(|| EngineError::Other("path is already closed".into()))?,
        };
        sp.closed = true;
        if let Some(first) = sp.anchors.first_mut() {
            if let Some(to) = at {
                first.translate(to - first.p);
            }
            if let Some(h) = h_in {
                first.set_handle(false, h, independent);
            }
            if let Some(h) = h_out {
                first.h_out = h;
                first.kind = AnchorKind::Corner;
            }
        }
        fit.refit(d);
        let top = compound_or_self(d, id);
        sel.set([top]);
        Ok(())
    })?;
    ok()
}

/// `path.moveAnchors`: the selected anchors move, with the anchors and edges that `with` lists, in one undo step.
pub(crate) fn move_anchors(s: &mut Session, p: &Value) -> Result<Value> {
    move_with_edges(s, p, None, false, "Move")
}

/// [`move_selected`] with the edges that `with` lists ([`edges::moving_edges`]).
fn move_with_edges(s: &mut Session, p: &Value, guides: Option<Vec2>, bend: bool, label: &str) -> Result<Value> {
    edges::moving_edges(s, p, "path.moveAnchors", label, |s, p| move_selected(s, p, guides, bend, label))
}

/// Transform Again of a move of direct-selected anchors by canvas offset (`drawn`), with the
/// selected ruler guides moved by `guides` instead when given.
pub(crate) fn move_anchors_again(s: &mut Session, p: &Value, guides: Option<Vec2>) -> Result<Value> {
    move_with_edges(s, p, guides, false, "Transform Again")
}

/// The arrow keys with direct-selected anchors or segments: as `path.moveAnchors`, except that a
/// selected curved segment bends ([`SubPath::nudge_segment`]) and the selected ruler guides move
/// by `guides`.
pub(crate) fn nudge_anchors(s: &mut Session, p: &Value, guides: Vec2) -> Result<Value> {
    move_with_edges(s, p, Some(guides), true, "Move")
}

/// The paths `with` lists, each with what `read` takes from its item (`with[i]` in a message). A
/// path that is locked, hidden or outside the isolated object is refused. During a drag, which a
/// command can lock or hide one in, it is left out instead, there and in the journal, and stays.
pub(super) fn listed_with<T>(
    s: &mut Session,
    p: &Value,
    cmd: &str,
    read: impl Fn(&Value, &PathData, usize) -> Result<T>,
) -> Result<Vec<(NodeId, T)>> {
    listed_in(s, p, "with", cmd, read)
}

/// [`listed_with`] for the list `key`.
pub(super) fn listed_in<T>(
    s: &mut Session,
    p: &Value,
    key: &'static str,
    cmd: &str,
    read: impl Fn(&Value, &PathData, usize) -> Result<T>,
) -> Result<Vec<(NodeId, T)>> {
    let Listed { items, left_out } = read_listed(s, p, (key, cmd), s.previewing, read)?;
    if let Some(kept) = left_out {
        s.note_journal(key, json!(kept));
    }
    Ok(items)
}

/// What [`read_listed`] reads.
struct Listed<T> {
    /// Each path with what was read of its item.
    items: Vec<(NodeId, T)>,
    /// The items that stay in the list, when a path was left out of it.
    left_out: Option<Vec<Value>>,
}

/// Reads the list `key` of the command `cmd` for [`listed_in`]. With `previewing`, a path that cannot be
/// edited is left out instead of refused.
fn read_listed<T>(
    s: &Session,
    p: &Value,
    (key, cmd): (&str, &str),
    previewing: bool,
    read: impl Fn(&Value, &PathData, usize) -> Result<T>,
) -> Result<Listed<T>> {
    let list = match p.get(key) {
        None | Some(Value::Null) => return Ok(Listed { items: vec![], left_out: None }),
        Some(v) => v.as_array().ok_or_else(|| bad(cmd, format!("`{key}` must be an array")))?,
    };
    let (mut items, mut kept) = (vec![], vec![]);
    let st = s.doc()?;
    let in_scope = st.editable_in_isolation();
    for (i, w) in list.iter().enumerate() {
        if !w.is_object() {
            return Err(bad(cmd, format!("{key}[{i}] must be an object")));
        }
        let id = object_param(w, "id", cmd)?.ok_or_else(|| bad(cmd, format!("{key}[{i}]: missing id")))?;
        let path = st.doc.node(id).and_then(Node::path_data).ok_or_else(|| bad(cmd, format!("{key}[{i}]: object {id} is not a path")))?;
        let item = read(w, path, i)?;
        if in_scope(id) && !super::select::locked_guide_path(&st.doc, id, s.menu.guides_locked) {
            items.push((id, item));
            kept.push(w.clone());
        } else if !previewing {
            return Err(bad(cmd, format!("{key}[{i}]: object {id} is locked, hidden or outside the isolated object")));
        }
    }
    Ok(Listed { items, left_out: (kept.len() < list.len()).then_some(kept) })
}

/// What a path listed in a `with` of [`moved_with`] takes part with.
struct Joining {
    /// These move.
    anchors: BTreeSet<AnchorRef>,
    /// These curves bend.
    segments: BTreeSet<SegmentRef>,
    /// The anchors join the selection.
    select: bool,
}

/// The anchors `path.moveAnchors`'s `with` lists, each path with its own, and the curved segments that of
/// `object.nudge` lists to bend. A path listed with segments, or for its edges ([`edges`]), needs no anchors.
fn moved_with(s: &mut Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, Joining)>> {
    listed_with(s, p, cmd, |w, path, i| {
        let segments: BTreeSet<SegmentRef> = match super::given(w, "segments") {
            None => BTreeSet::new(),
            list => super::select::checked_refs(list, cmd)
                .map_err(|_| bad(cmd, format!("with[{i}]: `segments` must be an array of [subpath, segment] pairs")))?
                .into_iter()
                .collect(),
        };
        if !segments.iter().all(|r| is_curved(path, r)) {
            return Err(bad(cmd, format!("with[{i}]: no such curved segment")));
        }
        let anchors: BTreeSet<AnchorRef> = match super::given(w, "anchors") {
            None if ["segments", "splits", "onEdges"].iter().any(|key| super::given(w, key).is_some()) => BTreeSet::new(),
            _ => listed_anchors(w, path, ("with", i), cmd)?,
        };
        // Only Transform Again reads `outline` (`repeat_neighbors`).
        check_switches(w, &["outline"], cmd)?;
        Ok(Joining { anchors, segments, select: switch_or(w, "select", true, cmd)? })
    })
}

/// Repeat a move with neighbors when it moves listed anchors outside the whole-object move, or changes what lies on the
/// listed edges, or when `options` says so already.
pub(crate) fn repeat_neighbors(doc: &Document, selection: &Selection, p: &Value, options: &mut Value) {
    let with = || p.get("with").and_then(Value::as_array).into_iter().flatten();
    let lists = |w: &Value, key: &str| w[key].as_array().is_some_and(|list| !list.is_empty());
    let mut neighbors = with()
        .filter(|w| {
            let apart = w["select"].as_bool() == Some(false) && lists(w, "anchors");
            (apart || lists(w, "splits") || lists(w, "onEdges"))
                && w["id"].as_u64().map(NodeId).is_some_and(|id| selection.partial(id).is_some() || !selection.contains_object(doc, id))
        })
        .peekable();
    if neighbors.peek().is_none() && options[crate::history::NEIGHBORS] != json!(true) {
        return;
    }
    options[crate::history::NEIGHBORS] = json!(true);
    if neighbors.any(|w| w["outline"].as_bool() == Some(true)) {
        options[crate::history::NEIGHBORS_IN_OUTLINE] = json!(true);
    }
    let listed = with().filter_map(|w| w.get("id")?.as_u64()).map(NodeId);
    if let Some(drawn) = p.get("drawn") {
        options["drawn"] = drawn.clone();
    } else if drawn_transforms(doc, listed.chain(selection.objects.iter().copied())).is_empty() {
        options["drawn"] = json!(true);
    }
}

/// The `anchors` of entry `i` of the `follow` of `cmd`. One that lists `onEdges` needs none.
fn listed_followers(w: &Value, path: &PathData, i: usize, cmd: &str) -> Result<BTreeSet<AnchorRef>> {
    if super::given(w, "anchors").is_none() && super::given(w, "onEdges").is_some() {
        return Ok(BTreeSet::new());
    }
    listed_anchors(w, path, ("follow", i), cmd)
}

/// The `anchors` of entry `i` of the list `key`, each one of `path`'s.
pub(super) fn listed_anchors(w: &Value, path: &PathData, (key, i): (&str, usize), cmd: &str) -> Result<BTreeSet<AnchorRef>> {
    let anchors: BTreeSet<AnchorRef> = super::select::checked_refs(super::given(w, "anchors"), cmd)?.into_iter().collect();
    if anchors.iter().any(|&(si, ai)| path.subpaths.get(si).is_none_or(|sp| ai >= sp.anchors.len())) {
        return Err(bad(cmd, format!("{key}[{i}]: no such anchor")));
    }
    Ok(anchors)
}

/// Move the selection by `(dx, dy)`: its direct-selected anchors with their handles, the objects
/// selected whole, and its ruler guides (by `guides` when given). The anchors `with` lists join the
/// selection first, except those of an entry with `select` false, which only move, also on a path with other anchors
/// selected. With `bend`, each selected curved segment bends instead and its anchors stay,
/// except an anchor that also ends a selected straight segment, which moves with it, and the curves
/// `with` lists bend too, without joining the selection. Of a mesh or an envelope that `meshPoints` lists,
/// the listed points move and the others stay. The undo step is `label`, or Reshape when a segment bends.
fn move_selected(s: &mut Session, p: &Value, guides: Option<Vec2>, bend: bool, label: &str) -> Result<Value> {
    const C: &str = "path.moveAnchors";
    let d = Vec2::new(number_or(p, "dx", 0.0, C)?, number_or(p, "dy", 0.0, C)?);
    check_switches(p, &["patterns", "interpolate"], C)?;
    let drawn = switch_or(p, "drawn", false, C)?;
    let with = moved_with(s, p, C)?;
    let mut points = super::live::listed_points(s, p, C)?;
    // An object selected in a symbol instance's art stays where the symbol puts it.
    super::edit::refuse_symbol_part(s)?;
    // A move by 0 changes nothing, and the document and its undo history stay as they are.
    if d == Vec2::ZERO {
        return ok();
    }
    let st = s.doc()?;
    let mut selection = st.selection.clone();
    // With `bend`, a path with a picked curved segment keeps its picked segments, so that the curve
    // bends with the others: the anchors listed for it move and don't join the selection.
    let bent = |id: NodeId| {
        let path = st.doc.node(id).and_then(Node::path_data);
        path.zip(selection.segments.get(&id)).is_some_and(|(path, refs)| refs.iter().any(|r| is_curved(path, r)))
    };
    let mut listed: BTreeMap<NodeId, BTreeSet<AnchorRef>> = BTreeMap::new();
    // The anchors that move and stay out of the selection.
    let mut apart: BTreeMap<NodeId, BTreeSet<AnchorRef>> = BTreeMap::new();
    // The curves `with` lists bend and stay out of the selection.
    let mut bent_beside: BTreeSet<(NodeId, SegmentRef)> = BTreeSet::new();
    for (id, joining) in with {
        // A path listed without anchors keeps its selection.
        if !joining.anchors.is_empty() {
            if joining.select {
                listed.entry(id).or_default().extend(joining.anchors);
            } else if selection.partial(id).is_some() || !selection.contains_object(&st.doc, id) {
                apart.entry(id).or_default().extend(joining.anchors);
            }
        }
        bent_beside.extend(joining.segments.into_iter().map(|r| (id, r)));
    }
    // An anchor that another entry adds to the selection joins it.
    apart.retain(|id, set| {
        set.retain(|r| !listed.get(id).is_some_and(|joining| joining.contains(r)));
        !set.is_empty()
    });
    let (beside, mut with): (Vec<_>, Vec<_>) = listed.into_iter().partition(|(id, _)| bend && bent(*id));
    let mut beside: BTreeMap<NodeId, BTreeSet<AnchorRef>> = beside.into_iter().collect();
    for (id, set) in apart.iter().filter(|(id, _)| bend && bent(**id)) {
        beside.entry(*id).or_default().extend(set);
    }
    // Adding an anchor to a path lets its picked segments go: their ends join as anchors.
    for (id, set) in &mut with {
        set.extend(selection.partial(*id).into_iter().flatten().copied());
    }
    super::select::select_anchor_items(&st.doc, &mut selection, with, "add", false);
    let mut sel = selection.clone();
    // A mesh listed by its points stays, and those points move.
    let by_points: BTreeSet<NodeId> = points.iter().map(|(id, _)| *id).collect();
    sel.objects.retain(|id| !by_points.contains(id));
    // The guides that move by an offset of their own; one moved along its own line stays as it is.
    let by_guides = guides.unwrap_or(d);
    let mut guides = std::mem::take(&mut sel.guides);
    guides.retain(|&id| st.doc.ruler_guide(id).is_some_and(|g| g.moved(by_guides).pos != g.pos));
    // The move as each object is stored: the same for them all unless a blend turns some of them.
    let offset = |doc: &Document, id: NodeId| if drawn { stored_offset(doc, id, d) } else { d };
    let (held, mut bends) = if bend { held_segments(&st.doc, &mut sel, |id| offset(&st.doc, id)) } else { (false, vec![]) };
    for (id, set) in beside {
        // A curved segment with both its ends listed moves with them.
        bends.retain(|&(on, si, seg, _)| {
            let count = st.doc.node(on).and_then(Node::path_data).and_then(|path| path.subpaths.get(si)).map_or(1, |sp| sp.anchors.len());
            on != id || !(set.contains(&(si, seg)) && set.contains(&(si, (seg + 1) % count)))
        });
        sel.anchors.entry(id).or_default().extend(set);
    }
    // The paths whose curved segments hold their anchors.
    let holding_anchors: Vec<NodeId> = sel.anchors.iter().filter(|(id, set)| selection.anchors.get(id) != Some(*set)).map(|(id, _)| *id).collect();
    // They change as the selected anchors do.
    let listed: BTreeSet<NodeId> = sel.objects.iter().copied().collect();
    sel.objects.extend(apart.keys().filter(|id| !listed.contains(*id)));
    for (id, set) in &apart {
        sel.anchors.entry(*id).or_default().extend(set);
    }
    let whole = sel.whole();
    // The points of a mesh in an object that moves whole go along with it.
    points.retain(|(id, set)| !set.is_empty() && !st.doc.ancestry(*id).is_some_and(|around| around.iter().any(|id| whole.contains(id))));
    let point_moves: HashMap<NodeId, Vec2> = points.iter().map(|(id, _)| (*id, offset(&st.doc, *id))).collect();
    let picked: BTreeSet<(NodeId, SegmentRef)> = bends.iter().map(|&(id, si, seg, _)| (id, (si, seg))).collect();
    for (id, (si, seg)) in bent_beside {
        let Some(sp) = st.doc.node(id).and_then(Node::path_data).and_then(|path| path.subpaths.get(si)).filter(|sp| seg < sp.segment_count()) else {
            continue;
        };
        // A curve whose path or whose both ends move goes along with them, and a picked one bends already.
        let ends = [(si, seg), (si, (seg + 1) % sp.anchors.len())];
        let moves = sel.anchors.get(&id).is_some_and(|set| ends.iter().all(|r| set.contains(r)))
            || st.doc.ancestry(id).is_some_and(|around| around.iter().any(|id| whole.contains(id)));
        let by = offset(&st.doc, id);
        if !moves && !picked.contains(&(id, (si, seg))) && !sp.segment_is_line(seg) {
            bends.push((id, si, seg, by));
        }
    }
    // Curves that meet at a smooth point turn each other's handle there, so every path bends its own in order.
    bends.sort_by_key(|&(id, si, seg, _)| (id, si, seg));
    let shared_bends = shared_nudges(&st.doc, &mut bends, &picked, drawn);
    // A path with a curved segment that bends or holds its anchors is edited anchor by anchor, so
    // the segment indices found above stay valid.
    let plain: BTreeSet<NodeId> = bends.iter().map(|b| b.0).chain(holding_anchors).collect();
    // Segments that hold their anchors and don't bend, and meshes listed without points, change nothing when
    // there is nothing else to move.
    let still = points.is_empty() && bends.is_empty() && whole.is_empty() && guides.is_empty() && sel.anchors.values().all(BTreeSet::is_empty);
    if still && (held || !by_points.is_empty()) {
        return ok();
    }
    // Objects selected whole move as objects, and their pattern tiles move with them when
    // `patterns` (default: General › Transform Pattern Tiles) is on.
    let sc = Scaling { patterns: super::object::transform_patterns(s, p, &whole)?, ..Scaling::default() };
    let interpolate = interpolates_handles(s, p, C)?;
    let moves = if drawn { by_offset(&s.doc()?.doc, &sel, d, offset) } else { vec![(d, sel.clone())] };
    let frames: HashMap<_, _> = if drawn { drawn_transforms(&s.doc()?.doc, whole.iter().copied()).into_iter().collect() } else { HashMap::new() };
    let apply = |doc: &mut Document, live: &mut Selection| -> Result<()> {
        live.clone_from(&selection);
        let bent_tops: BTreeSet<NodeId> = bends.iter().map(|&(id, _, _, _)| compound_or_self(doc, id)).collect();
        let bent_on_area = super::object::on_drawing_area(doc, &bent_tops.into_iter().collect::<Vec<_>>());
        for (by, part) in &moves {
            let motion =
                SelectionTransform { stored: Affine::translate(*by), canvas: Affine::translate(d), frames: &frames, corners: &HashMap::new() };
            transform_selected_in_frame(doc, part, live, &plain, motion, sc, interpolate)?;
        }
        for &(id, si, seg, by) in &bends {
            let motion = shared_bends.get(&(id, si, seg));
            let frame = if drawn && motion.is_some() { drawn_transform(doc, id) } else { Affine::IDENTITY };
            if let Some(sp) = path_mut(doc, id)?.subpaths.get_mut(si)
                && !motion.is_some_and(|motion| motion.apply(sp, seg, frame, true))
            {
                sp.nudge_segment(seg, by);
            }
        }
        // The check after an edit measures the selected paths; those `with` lists segments of, and those it moves
        // without selecting them, need not be selected.
        let mut bent: Vec<NodeId> = bends.iter().filter(|b| !picked.contains(&(b.0, (b.1, b.2)))).map(|b| b.0).chain(apart.keys().copied()).collect();
        bent.dedup();
        if !crate::sanity::objects_in_range(doc, &bent) {
            return Err(bad(C, "result would exceed the canvas (coordinates out of range)"));
        }
        for &guide in &guides {
            doc.edit_ruler_guide(guide, |g| *g = g.moved(by_guides));
        }
        super::object::ensure_stayed_on_drawing_area(doc, &bent_on_area)?;
        super::live::move_points(doc, &points, |id| point_moves.get(&id).copied().unwrap_or(d), C)
    };
    // Anchors and objects selected whole that the pixel-grid snap puts back where they were change
    // nothing, and record no undo step.
    let bent_paths = || bends.iter().map(|b| b.0);
    let mut moving = selection.clone();
    for (id, set) in &apart {
        moving.anchors.entry(*id).or_default().extend(set);
    }
    if guides.is_empty() && snap_undoes(s, &moving, sel.anchors.keys().copied().chain(whole.iter().copied()).chain(bent_paths()), apply)? {
        return ok();
    }
    let transform_mesh = |doc: &Document, id| {
        let ancestors = doc.ancestry(id)?;
        let moved = whole.iter().find(|id| ancestors.contains(id))?;
        let by = moves.iter().find(|(_, part)| part.objects.contains(moved)).map_or(d, |(by, _)| *by);
        Some((craft_geom::Affine::translate(by), sc))
    };
    let label = if bends.is_empty() { label } else { "Reshape" };
    let edit = |s: &mut Session| s.edit_with_mesh_effect(label, super::globaledit::MeshEffect::Transform(&transform_mesh), apply);
    if drawn {
        holding(s, sel.objects.iter().copied().chain(bent_paths()).chain(points.iter().map(|(id, _)| *id)), edit)?;
    } else {
        edit(s)?;
    }
    // Transform Again repeats a move that moved something; a drag records it when it commits. A
    // move that held segments' anchors, bent a curve or left other points of a mesh in place is not one
    // move of the selection.
    let in_batch = s.batch_stash.is_some();
    let st = s.doc_mut()?;
    if !held && bends.is_empty() && by_points.is_empty() && TransformAgain::keeps_step(st, in_batch) && (d.x != 0.0 || d.y != 0.0) {
        let mut options = json!({ "copy": false, "patterns": sc.patterns, "interpolate": interpolate });
        if drawn {
            options["drawn"] = json!(true);
        }
        for key in [crate::history::NEIGHBORS, crate::history::NEIGHBORS_IN_OUTLINE] {
            if switch_or(p, key, false, C)? {
                options[key] = json!(true);
            }
        }
        repeat_neighbors(&st.doc, &selection, p, &mut options);
        if by_guides != d {
            options[crate::history::GUIDE_STEP] = json!([by_guides.x, by_guides.y]);
        }
        let again = crate::LastTransform::Matrix(craft_geom::Affine::translate(d), options);
        TransformAgain::record_step(st, in_batch, true, Some(again), None);
    }
    ok()
}

/// Whether segment `(si, seg)` of `path` is a curve.
fn is_curved(path: &PathData, &(si, seg): &SegmentRef) -> bool {
    path.subpaths.get(si).is_some_and(|sp| seg < sp.segment_count() && !sp.segment_is_line(seg))
}

/// Take the anchors of `sel`'s selected curved segments out of its `anchors`, except those that
/// also end a selected straight segment, and list the curved segments with their object's `offset`.
/// Also whether any curved segment is selected.
fn held_segments(doc: &Document, sel: &mut Selection, offset: impl Fn(NodeId) -> Vec2) -> (bool, Vec<SegmentNudge>) {
    let (mut held, mut bends) = (false, vec![]);
    for (&id, refs) in &sel.segments {
        let (Some(path), Some(set)) = (doc.node(id).and_then(Node::path_data), sel.anchors.get_mut(&id)) else { continue };
        let ends = vectorcraft_tools::shared::held_ends(path, refs);
        set.retain(|r| !ends.contains(r));
        for &(si, seg) in refs.iter().filter(|r| is_curved(path, r)) {
            held = true;
            bends.push((id, si, seg, offset(id)));
        }
    }
    (held, bends)
}

/// Segment `.2` of subpath `.1` of a path, with the offset that bends it, as the path is stored.
type SegmentNudge = (NodeId, usize, usize, Vec2);

/// The motion that each curve of `bends` takes from the first one that nearly lies on it, a `picked` one before the
/// others. Leaves out of `bends` the curves that neither bend nor take a motion.
fn shared_nudges(
    doc: &Document,
    bends: &mut Vec<SegmentNudge>,
    picked: &BTreeSet<(NodeId, SegmentRef)>,
    drawn: bool,
) -> HashMap<AnchorAt, SegmentMotion> {
    let curve = |&(id, si, seg, by): &SegmentNudge| {
        let sp = doc.node(id)?.path_data()?.subpaths.get(si).filter(|sp| seg < sp.segment_count())?;
        let frame = if drawn { drawn_transform(doc, id) } else { Affine::IDENTITY };
        let c = sp.segment(seg);
        let motion = sp
            .nudged_handles(seg, by)
            .map(|(out, incoming)| SegmentMotion { before: frame * c, after: frame * CubicBez::new(c.p0, out, incoming, c.p3) });
        Some((frame * c, motion))
    };
    let curves: Vec<_> = bends.iter().map(curve).collect();
    let mut order: Vec<_> = bends.iter().enumerate().map(|(i, &(id, si, seg, _))| (!picked.contains(&(id, (si, seg))), i)).collect();
    order.sort_unstable();
    let candidates: HashMap<_, _> = curves.iter().flatten().flat_map(|(c, _)| [*c, backward(c)]).map(|curve| (curve_key(curve), curve.p0)).collect();
    let nearby = PointIndex::new(candidates.into_iter().map(|(key, point)| (point, key)).collect());
    let mut settled = HashMap::new();
    let mut following = vec![None; bends.len()];
    for (rank, (listed, i)) in order.into_iter().enumerate() {
        let Some((curve, own)) = curves[i] else { continue };
        let first = nudge_leader(&nearby, &settled, curve);
        following[i] = first;
        let still = (!listed).then_some(SegmentMotion { before: curve, after: curve });
        let Some(motion) = first.map(|motion| motion.on(curve)).or(own).or(still) else { continue };
        // One motion per oriented curve keeps identical stacks out of the search.
        for (reversed, motion) in [(false, motion), (true, motion.reversed())] {
            settled.entry(curve_key(motion.before)).or_insert(((rank, reversed), motion));
        }
    }

    let mut numbered = curves.into_iter().zip(following);
    let mut shared = HashMap::new();
    bends.retain(|&(id, si, seg, _)| {
        let Some((Some((curve, own)), first)) = numbered.next() else { return false };
        // A listed curve with no motion of its own can still follow a later one.
        let first = first.or_else(|| (own.is_none() && !picked.contains(&(id, (si, seg)))).then(|| nudge_leader(&nearby, &settled, curve)).flatten());
        if let Some(motion) = first {
            if motion.before == motion.after {
                return false;
            }
            shared.insert((id, si, seg), motion);
            return true;
        }
        own.is_some()
    });
    shared
}

/// The first settled motion on an edge near `curve`.
fn nudge_leader(
    nearby: &PointIndex<[u64; 8]>,
    settled: &HashMap<[u64; 8], ((usize, bool), SegmentMotion)>,
    curve: CubicBez,
) -> Option<SegmentMotion> {
    nearby
        .all_within(curve.p0, COINCIDENCE)
        .filter_map(|key| settled.get(key))
        .filter(|(_, motion)| lies_along(&curve, &motion.before))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, motion)| *motion)
}

/// The coordinates of a curve, with both signs of zero treated alike.
fn curve_key(c: CubicBez) -> [u64; 8] {
    [c.p0.x, c.p0.y, c.p1.x, c.p1.y, c.p2.x, c.p2.y, c.p3.x, c.p3.y].map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

/// The parts of `sel` that change alike by `offset` (an offset or a transform), each with its
/// offset, the guides of `sel` with the part that changes by `d`.
fn by_offset<T: Copy + PartialEq>(doc: &Document, sel: &Selection, d: T, offset: impl Fn(&Document, NodeId) -> T) -> Vec<(T, Selection)> {
    let objects = super::edit::outermost(doc, sel.objects.clone());
    let offsets: Vec<T> = objects.iter().map(|id| offset(doc, *id)).collect();
    if offsets.iter().all(|by| *by == d) {
        return vec![(d, sel.clone())];
    }
    let guides = Selection { guides: sel.guides.clone(), ..Selection::default() };
    let mut parts = vec![(d, guides)];
    for (id, by) in objects.into_iter().zip(offsets) {
        let at = parts.iter().position(|(other, _)| *other == by).unwrap_or_else(|| {
            parts.push((by, Selection::default()));
            parts.len() - 1
        });
        let Some((_, part)) = parts.get_mut(at) else { continue };
        part.objects.push(id);
        if let Some(anchors) = sel.anchors.get(&id) {
            part.anchors.insert(id, anchors.clone());
        }
    }
    parts
}

/// Interpolate Control Points: does a move of direct-selected anchors re-map the handles of the
/// segments beside them (`interpolate` param, else General › Interpolate Control Points When
/// Moving Anchors)? Noted in the journal, so a replay re-maps them alike whatever the preference
/// is then. A saved step without `interpolate` ([`Session::replay`]) was recorded before the
/// preference existed, so it moves the handles as it did then, without re-mapping them.
pub(crate) fn interpolates_handles(s: &mut Session, p: &Value, cmd: &str) -> Result<bool> {
    let default = s.prefs.interpolate_control_points && !s.replaying();
    let on = switch_or(p, "interpolate", default, cmd)?;
    s.note_journal("interpolate", json!(on));
    Ok(on)
}

/// How a segment reshape (`path.reshapeSegment`, `object.blend.spine.reshapeSegment`) moves the
/// segment's handles.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentBend {
    /// Both move alike.
    Even,
    /// The one nearer the grabbed point moves more.
    NearPointer,
    /// Both keep their directions and only change length.
    KeepAngles,
    /// Both stand at right angles to the line between the anchors (Shift).
    Perpendicular,
}

impl SegmentBend {
    /// The bend the params ask for: `perpendicular` wins over `keepAngles`, and that over
    /// `nearPointer`. The last two default to their preferences in Selection & Anchor Display. They are
    /// noted in the journal as [`interpolates_handles`] notes its param, and a saved step without
    /// one bends as it did before its preference existed.
    pub(crate) fn from_params(s: &mut Session, p: &Value, cmd: &str) -> Result<Self> {
        let live = !s.replaying();
        let perpendicular = switch_or(p, "perpendicular", false, cmd)?;
        let keep_angles = switch_or(p, "keepAngles", live && s.prefs.reshape_keeps_handle_angles, cmd)?;
        let near_pointer = switch_or(p, "nearPointer", live && s.prefs.reshape_bends_near_pointer, cmd)?;
        s.note_journal("keepAngles", json!(keep_angles));
        s.note_journal("nearPointer", json!(near_pointer));
        Ok(if perpendicular {
            Self::Perpendicular
        } else if keep_angles {
            Self::KeepAngles
        } else if near_pointer {
            Self::NearPointer
        } else {
            Self::Even
        })
    }

    /// Bend segment `seg` of `sp` so its point at `t` moves by `dv`. False when it can't.
    pub(crate) fn apply(self, sp: &mut SubPath, seg: usize, t: f64, dv: Vec2) -> bool {
        match self {
            Self::Perpendicular => sp.bend_segment_perpendicular(seg, t, dv),
            Self::KeepAngles => sp.bend_segment_keeping_angles(seg, t, dv),
            // A straight segment always bows evenly: handles pulled out of its anchors would curl its ends (#9225).
            Self::NearPointer if !sp.segment_is_line(seg) => reshape_segment(sp, seg, t, dv, ReshapeMode::Free),
            Self::NearPointer | Self::Even => sp.bend_segment(seg, t, dv),
        }
    }
}

/// [`transform_selected`] on the active document's selection, as one undo step `label`. The selected
/// ruler guides change by `guides`, in the same step. Returns the ids of the guide paths that adds
/// and whether pixel alignment changed the edited art. With `drawn`, `xf` is a transform of what
/// the canvas shows ([`stored_transform`]).
pub(crate) fn transform_anchors(
    s: &mut Session,
    label: &str,
    xf: craft_geom::Affine,
    sc: Scaling,
    interpolate: bool,
    guides: impl FnOnce(&mut Document, &mut Selection) -> Vec<NodeId>,
    drawn: bool,
) -> Result<(Vec<NodeId>, bool)> {
    let st = s.doc()?;
    let mut sel = st.selection.clone();
    sel.guides.clear();
    let parts = if drawn { by_offset(&st.doc, &sel, xf, |doc, id| stored_transform(doc, id, xf)) } else { vec![(xf, sel.clone())] };
    let whole = sel.whole();
    let frames: HashMap<_, _> = if drawn { drawn_transforms(&st.doc, whole.iter().copied()).into_iter().collect() } else { HashMap::new() };
    let transform_mesh = |doc: &Document, id| {
        let ancestors = doc.ancestry(id)?;
        let by = || parts.iter().find(|(_, part)| part.objects.iter().any(|id| ancestors.contains(id))).map_or(xf, |(by, _)| *by);
        whole.iter().any(|id| ancestors.contains(id)).then(|| (by(), sc))
    };
    let mesh_effect = super::globaledit::MeshEffect::Transform(&transform_mesh);
    let extent_check = super::object::RepeaterExtentCheck::default();
    let edit = |doc: &mut Document, live: &mut Selection| {
        let before_extent = (sc.repeater_extent != RepeaterExtent::Whole).then(|| Document::clone(doc));
        // Moving one key can change where its blend draws keys in later groups.
        let corners = if xf.with_translation(Vec2::ZERO) == Affine::IDENTITY { HashMap::new() } else { doc.corner_placements(whole.iter().copied()) };
        let mut snapped = false;
        for (by, part) in &parts {
            let motion = SelectionTransform { stored: *by, canvas: xf, frames: &frames, corners: &corners };
            snapped |= transform_selected_in_frame(doc, part, live, &BTreeSet::new(), motion, sc, interpolate)?;
        }
        if let Some(before) = before_extent {
            let mut extent_targets = super::edit::outermost(&before, sel.objects.clone());
            extent_targets.retain(|id| !sel.anchors.contains_key(id));
            extent_check.record(before, extent_targets, sc.repeater_extent);
        }
        Ok((guides(doc, live), snapped))
    };
    let held = if drawn { sel.objects.clone() } else { vec![] };
    let ((guides, snapped), refreshed) =
        holding(s, held, |s| s.edit_reporting_snap_validated(label, mesh_effect, edit, |stage| extent_check.validate(stage, label)))?;
    Ok((guides, snapped || refreshed))
}

/// Apply `xf` to the direct-selected anchors, their handles with them, and (with `sc`) to the
/// objects selected whole (those with no entry in `sel`'s `anchors`). An object inside
/// another selected object, such as a path in a selected group, moves once, with that object.
/// When `xf` is a move and `interpolate` is on, the handles of each segment with one moved end
/// are re-mapped ([`move_interpolating_handles`]). A path with rounded Live Corners keeps them
/// ([`transform_live_corner_anchors`]), and `live_sel` follows its anchors when the recut changes
/// them, except for the paths in `plain`, which are edited anchor by anchor.
pub(super) fn transform_selected(
    doc: &mut Document,
    sel: &Selection,
    live_sel: &mut Selection,
    plain: &BTreeSet<NodeId>,
    xf: craft_geom::Affine,
    sc: Scaling,
    interpolate: bool,
) -> Result<bool> {
    let corners = doc.corner_placements(sel.whole());
    let motion = SelectionTransform { stored: xf, canvas: xf, frames: &HashMap::new(), corners: &corners };
    transform_selected_in_frame(doc, sel, live_sel, plain, motion, sc, interpolate)
}

/// Move the selection `live_sel` of `doc` by `d` on the canvas, as an arrow nudge does without segments
/// selected: its direct-selected anchors with their handles, and the objects selected whole.
/// `live_sel` follows the anchors of recut Live Corners.
pub(super) fn move_drawn(doc: &mut Document, live_sel: &mut Selection, d: Vec2, interpolate: bool) -> Result<()> {
    let sel = live_sel.clone();
    let parts = by_offset(doc, &sel, d, |doc, id| stored_offset(doc, id, d));
    let frames: HashMap<_, _> = drawn_transforms(doc, sel.whole()).into_iter().collect();
    for (by, part) in &parts {
        let motion = SelectionTransform { stored: Affine::translate(*by), canvas: Affine::translate(d), frames: &frames, corners: &HashMap::new() };
        transform_selected_in_frame(doc, part, live_sel, &BTreeSet::new(), motion, Scaling::default(), interpolate)?;
    }
    Ok(())
}

struct SelectionTransform<'a> {
    stored: Affine,
    canvas: Affine,
    frames: &'a HashMap<NodeId, Affine>,
    corners: &'a HashMap<NodeId, Affine>,
}

fn transform_selected_in_frame(
    doc: &mut Document,
    sel: &Selection,
    live_sel: &mut Selection,
    plain: &BTreeSet<NodeId>,
    motion: SelectionTransform<'_>,
    sc: Scaling,
    interpolate: bool,
) -> Result<bool> {
    let xf = motion.stored;
    let ids = super::edit::outermost(doc, sel.objects.clone());
    let da = doc.drawing_area();
    let on_area_before: BTreeSet<NodeId> = {
        let symbols = (!doc.symbols.is_empty()).then(|| doc.symbol_boxes());
        ids.iter().copied().filter(|id| doc.node(*id).is_some_and(|n| !Document::node_falls_off_rect(n, da, symbols.as_ref()))).collect()
    };
    let c = xf.as_coeffs();
    let is_translation = (c[0] - 1.0).abs() < 1e-9 && c[1].abs() < 1e-9 && c[2].abs() < 1e-9 && (c[3] - 1.0).abs() < 1e-9;
    let delta = craft_geom::Vec2::new(c[4], c[5]);
    let mut snapped = false;
    let mut masks = vectorcraft_doc::TransformedMasks::default();
    for id in &ids {
        match sel.anchors.get(id) {
            Some(set)
                if c[..4] == [1.0, 0.0, 0.0, 1.0]
                    && !plain.contains(id)
                    && let Some(before) = corner_sources(doc, *id)
                    && transform_live_corner_anchors(doc, *id, set, xf, interpolate).is_some() =>
            {
                snapped |= snap_keeping_selection(doc, *id, live_sel, Some(&before), &mut masks);
            }
            Some(set) => {
                let path = path_mut(doc, *id)?;
                // Only an exact move takes the interpolating path: a near-identity scale or
                // turn still transforms the anchors as asked.
                if interpolate && c[..4] == [1.0, 0.0, 0.0, 1.0] {
                    move_interpolating_handles(path, set, delta);
                } else {
                    for &(si, ai) in set {
                        if let Some(a) = path.anchor_mut(si, ai) {
                            *a = a.transform(xf);
                        }
                    }
                }
                // A pixel-aligned path, or the pixel-aligned compound path that holds it, snaps
                // to the pixel grid again after its anchors move.
                let top = compound_or_self(doc, *id);
                snapped |= doc.node_mut(top).is_some_and(|n| super::object::snap_if_aligned_with(n, &mut masks));
            }
            None => {
                let frame = motion.frames.get(id).copied().unwrap_or(Affine::IDENTITY);
                if let Some(n) = doc.node_mut(*id) {
                    if let Some(placement) = motion.corners.get(id) {
                        n.start_corner_axes(*placement, Some((xf, sc.repeater_extent)));
                    }
                    snapped |= super::object::transform_node_in_frame(n, xf, motion.canvas, frame, sc, true, &mut masks);
                }
                snapped |= super::object::keep_compound_aligned_drawn(doc, *id, sc, frame, &mut masks);
            }
        }
    }
    if is_translation && (delta.x != 0.0 || delta.y != 0.0) {
        for &i in &sel.guides {
            doc.edit_ruler_guide(i, |g| *g = g.moved(delta));
        }
    }
    if !on_area_before.is_empty() && !doc.canvas.is_infinite() {
        let symbols = (!doc.symbols.is_empty()).then(|| doc.symbol_boxes());
        for id in &on_area_before {
            if let Some(n) = doc.node(*id)
                && Document::node_falls_off_rect(n, da, symbols.as_ref())
            {
                return Err(crate::EngineError::Other(crate::interaction::OFF_DRAWING_AREA_ERR.into()));
            }
        }
    }
    Ok(snapped)
}

/// Move the anchors `set` of `path` by `d`, their handles with them, then re-map the two handles
/// of each segment with exactly one moved end by the map that takes the segment's old ends to its
/// new ends: a turn, a uniform scale and a move. Between two corner anchors the segment keeps its
/// shape relative to its ends. A segment with both ends moved, or with its ends at the same place
/// before or after the move, moves as it does without the preference. A smooth anchor keeps its
/// two handles in line ([`line_up_handles`]).
fn move_interpolating_handles(path: &mut PathData, set: &BTreeSet<AnchorRef>, d: Vec2) {
    // (subpath, anchor, outgoing handle?, new position)
    let mut placed: Vec<(usize, usize, bool, Point)> = Vec::new();
    if d != Vec2::ZERO {
        // Only the segments beside a moved anchor can have one moved end: (subpath, first anchor).
        let mut segments: BTreeSet<AnchorRef> = BTreeSet::new();
        for &(si, ai) in set {
            let Some(sp) = path.subpaths.get(si) else { continue };
            let n = sp.anchors.len();
            if ai >= n || n < 2 {
                continue;
            }
            if ai > 0 || sp.closed {
                segments.insert((si, (ai + n - 1) % n));
            }
            if ai + 1 < n || sp.closed {
                segments.insert((si, ai));
            }
        }
        for (si, from) in segments {
            let Some(sp) = path.subpaths.get(si) else { continue };
            let to = (from + 1) % sp.anchors.len().max(1);
            let (moved_from, moved_to) = (set.contains(&(si, from)), set.contains(&(si, to)));
            if moved_from == moved_to {
                continue;
            }
            let (Some(a), Some(b)) = (sp.anchors.get(from), sp.anchors.get(to)) else { continue };
            let old = b.p - a.p;
            let len2 = old.hypot2();
            if len2 <= 1e-12 || !len2.is_finite() {
                continue;
            }
            let start = if moved_from { a.p + d } else { a.p };
            let end = if moved_to { b.p + d } else { b.p };
            let new = end - start;
            // A move that puts the two ends at the same place would collapse both handles onto
            // them, past recovering by moving back.
            if new.hypot2() <= 1e-12 {
                continue;
            }
            // `new / old` as complex numbers: the turn and scale between the two chords.
            let (re, im) = ((new.x * old.x + new.y * old.y) / len2, (new.y * old.x - new.x * old.y) / len2);
            let map = |h: Point| {
                let v = h - a.p;
                start + Vec2::new(v.x * re - v.y * im, v.x * im + v.y * re)
            };
            // A retracted handle goes to its anchor's new place exactly: mapped, it could land a
            // rounding error away, which `line_up_handles` would read as a direction.
            let h_out = if a.h_out == a.p { start } else { map(a.h_out) };
            let h_in = if b.h_in == b.p { end } else { map(b.h_in) };
            if h_out.is_finite() && h_in.is_finite() {
                placed.push((si, from, true, h_out));
                placed.push((si, to, false, h_in));
            }
        }
    }
    for &(si, ai) in set {
        if let Some(a) = path.anchor_mut(si, ai) {
            a.translate(d);
        }
    }
    // For each anchor with a re-mapped handle: its handles as the plain move left them, and which
    // of them (outgoing, incoming) were re-mapped.
    let mut touched: BTreeMap<AnchorRef, (Point, Point, bool, bool)> = BTreeMap::new();
    for &(si, ai, out, pos) in &placed {
        if let Some(a) = path.anchor_mut(si, ai) {
            let e = touched.entry((si, ai)).or_insert((a.h_out, a.h_in, false, false));
            if out {
                a.h_out = pos;
                e.2 = true;
            } else {
                a.h_in = pos;
                e.3 = true;
            }
        }
    }
    for ((si, ai), (rigid_out, rigid_in, out, inn)) in touched {
        let Some(a) = path.anchor_mut(si, ai) else { continue };
        if a.kind == AnchorKind::Smooth && !line_up_handles(a, out, inn) {
            a.h_out = rigid_out;
            a.h_in = rigid_in;
        }
    }
}

/// Put the handles of the smooth anchor `a` back in line after [`move_interpolating_handles`]
/// re-mapped its outgoing handle (`out`), its incoming handle (`inn`) or both. A re-mapped handle
/// turns to point away from the other handle, at its own new length; when both were re-mapped,
/// both point along the mean of their directions. A retracted handle is left as it is. False when
/// both were re-mapped to point the same way, which has no mean direction: the caller then moves
/// both handles with the anchor.
fn line_up_handles(a: &mut Anchor, out: bool, inn: bool) -> bool {
    let (v_out, v_in) = (a.h_out - a.p, a.h_in - a.p);
    let (l_out, l_in) = (v_out.hypot(), v_in.hypot());
    if l_out <= 0.0 || l_in <= 0.0 || !l_out.is_finite() || !l_in.is_finite() {
        return true;
    }
    let dir = match (out, inn) {
        (true, true) => v_out / l_out - v_in / l_in,
        (true, false) => -v_in / l_in,
        (false, true) => v_out / l_out,
        (false, false) => return true,
    };
    let l = dir.hypot();
    if l <= 1e-12 || !l.is_finite() {
        return false;
    }
    let dir = dir / l;
    if out {
        a.h_out = a.p + dir * l_out;
    }
    if inn {
        a.h_in = a.p - dir * l_in;
    }
    true
}

/// Read `at`, where the anchor and its handles move before shaping.
/// Reject coordinates more than 1e9 pt from the origin along either axis.
pub(crate) fn anchor_at_param(p: &Value, cmd: &str) -> Result<Option<Point>> {
    let Some(v) = p.get("at").filter(|v| !v.is_null()) else { return Ok(None) };
    let [x, y] = finite_numbers(v).ok_or_else(|| bad(cmd, "`at` must be [x, y]"))?;
    if x.abs() <= 1e9 && y.abs() <= 1e9 { Ok(Some(Point::new(x, y))) } else { Err(out_of_range(cmd)) }
}

/// Move the anchor `a` to exactly `to`, its handles with it.
pub(crate) fn place_anchor(a: &mut Anchor, to: Point) {
    if a.p == to {
        return;
    }
    // The handles take the anchor's own offset, as a move of the anchor adds it. A retracted one stays
    // exactly on the anchor.
    let delta = to - a.p;
    let moved = |h: Point| if h == a.p { to } else { h + delta };
    (a.h_in, a.h_out) = (moved(a.h_in), moved(a.h_out));
    a.p = to;
}

/// The `proportional` param of a command that places a direction handle: scale both handles by one
/// factor ([`vectorcraft_doc::handles::scale_handles`]) that takes one of them toward `pos`. An error
/// with another param that says where the other handle goes, and for a `pos` as far off as `link`
/// refuses: one far across the handle's line would otherwise count as in place.
pub(crate) fn is_proportional(p: &Value, pos: Point, cmd: &str) -> Result<bool> {
    if !switch_or(p, "proportional", false, cmd)? {
        return Ok(false);
    }
    for key in ["independent", "symmetric", "link"] {
        if switch_or(p, key, false, cmd)? {
            return Err(bad(cmd, format!("`{key}` and `proportional` cannot both be true")));
        }
    }
    if !(pos.x.abs() < 1e9 && pos.y.abs() < 1e9) {
        return Err(bad(cmd, "x and y must be finite"));
    }
    Ok(true)
}

/// The error for a handle that `proportional` cannot scale.
pub(crate) fn no_handle_to_scale(cmd: &str) -> EngineError {
    bad(cmd, "`proportional` scales a handle that has a length")
}

/// The error for a scaled handle that takes its path past the canvas.
pub(crate) fn out_of_range(cmd: &str) -> EngineError {
    bad(cmd, format!("coordinate out of range (limit ±{} pt)", crate::coord_limit()))
}

/// `path.setHandle` with `proportional`: both handles of the anchor, moved with it to `at` when
/// given, take the factor that the dragged one takes along its line. Handles already there record
/// no undo step.
fn scale_handle_pair(s: &mut Session, p: &Value, id: NodeId, si: usize, ai: usize, out: bool, pos: Point) -> Result<Value> {
    const C: &str = "path.setHandle";
    let at = anchor_at_param(p, C)?;
    let scaled = |mut a: Anchor| {
        if let Some(to) = at {
            place_anchor(&mut a, to);
        }
        vectorcraft_doc::handles::scale_handles(a, out, pos).ok_or_else(|| no_handle_to_scale(C))
    };
    if let Some(a) = anchor_of(s, id, si, ai)?
        && scaled(a)? == a
    {
        return ok();
    }
    s.edit("Reshape", |d, _| {
        super::draw2::with_anchor_path(d, id, |path| {
            let a = path.anchor_mut(si, ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
            *a = scaled(*a)?;
            Ok(())
        })?;
        // A path that is not selected is not checked after the edit, and the other handle can go
        // much farther than the point given.
        if crate::sanity::objects_in_range(d, &[id]) { Ok(()) } else { Err(out_of_range(C)) }
    })?;
    ok()
}

/// The anchors of the handles `edited` whose other handle `symmetric` mirrors: those with a segment on its side.
fn mirrored_anchors(s: &Session, edited: &[(AnchorAt, bool)]) -> Result<BTreeSet<AnchorAt>> {
    let mut mirrored = BTreeSet::new();
    for &((id, si, ai), out) in edited {
        if has_segment(s, id, si, ai, !out)? {
            mirrored.insert((id, si, ai));
        }
    }
    Ok(mirrored)
}

/// Move a handle and the handles listed in `with` in one undo step. The anchors in `follow` keep the handles they
/// share with those that move or turn ([`keeping_shared`]).
fn set_handles(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.setHandle";
    if (p["with"].as_array().is_some_and(|list| !list.is_empty()) || !p["follow"].is_null())
        && p.get("which").is_some_and(|which| !matches!(which.as_str(), Some("in" | "out")))
    {
        return Err(bad(C, "`which` must be one of in, out"));
    }
    let out = str_param(p, "which") != Some("in");
    let listed = listed_with(s, p, C, |w, path, i| {
        let ai = index_opt(w, "anchor", C)?.ok_or_else(|| bad(C, format!("with[{i}]: missing anchor")))?;
        let si = usize_opt(w, "subpath", C)?.unwrap_or(0);
        let out = match str_param(w, "which") {
            Some("in") => false,
            Some("out") => true,
            _ => return Err(bad(C, format!("with[{i}]: `which` must be \"in\" or \"out\""))),
        };
        if path.subpaths.get(si).is_none_or(|sp| ai >= sp.anchors.len()) {
            return Err(bad(C, format!("with[{i}]: no such anchor")));
        }
        Ok((si, ai, out))
    })?;
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let moved = (id, usize_opt(p, "subpath", C)?.unwrap_or(0), index_opt(p, "anchor", C)?.ok_or_else(|| bad(C, "missing anchor"))?);
    let edited: Vec<_> = std::iter::once((moved, out)).chain(listed.iter().map(|&(id, (si, ai, out))| ((id, si, ai), out))).collect();
    let mirrored = if switch_or(p, "symmetric", false, C)? { mirrored_anchors(s, &edited)? } else { BTreeSet::new() };
    let turns = !switch_or(p, "independent", false, C)?;
    let has_with = !listed.is_empty();
    let followed = Followed { cmd: C, edited, mirrored, between_edited: has_with && turns, turns, in_steps: has_with };
    if listed.is_empty() {
        return keeping_shared(s, p, followed, |s| on_canvas(s, p, C, |s, p| set_handle(s, p, false)));
    }
    let drawn = switch_or(p, "drawn", false, C)?;
    // Group both sides of an anchor into one placement.
    let joined: BTreeSet<_> = listed.into_iter().map(|(id, (si, ai, side))| ((id, si, ai), side)).collect();
    let primary = HandleTarget { at: moved, out, both: joined.contains(&(moved, !out)) };
    let joined: Vec<_> = joined
        .iter()
        .filter(|&&(at, side)| at != moved && !(side && joined.contains(&(at, false))))
        .map(|&(at, side)| HandleTarget { at, out: side, both: !side && joined.contains(&(at, true)) })
        .collect();
    let separate = ["link", "proportional"].into_iter().any(|key| p.get(key).is_some_and(|v| !matches!(v, Value::Bool(false))))
        || p.get("at").is_some_and(|v| !v.is_null());
    let place = |s: &mut Session| {
        let before = canvas_anchor(s, moved, drawn)?;
        let mut alike = vec![];
        for &HandleTarget { at, out: side, both } in &joined {
            if !both
                && let Some((a, b)) = before.zip(canvas_anchor(s, at, drawn)?)
                && both_handles_alike(&a, &b, side != out)
            {
                alike.push((at, side != out));
            }
        }
        if !separate {
            return set_handles_together(s, p, primary, &joined, &alike, before, drawn);
        }
        let mut q =
            Value::Object(p.as_object().into_iter().flatten().filter(|(key, _)| *key != "with").map(|(k, v)| (k.clone(), v.clone())).collect());
        on_canvas(s, &q, C, |s, p| set_handle(s, p, primary.both))?;
        for &HandleTarget { at: (id, si, ai), out: side, both } in &joined {
            q["id"] = json!(id.0);
            q["subpath"] = json!(si);
            q["anchor"] = json!(ai);
            q["which"] = json!(if side { "out" } else { "in" });
            on_canvas(s, &q, C, |s, p| set_handle(s, p, both))?;
        }
        let after = canvas_anchor(s, moved, drawn)?;
        if let Some(after) = after.filter(|_| after != before) {
            let copies: Vec<_> = alike.into_iter().map(|(at, crossed)| (at, crossed, after)).collect();
            copy_handles(s, &copies, drawn)?;
        }
        ok()
    };
    keeping_shared(s, p, followed, place)
}

#[derive(Clone, Copy)]
struct HandleTarget {
    at: AnchorAt,
    out: bool,
    both: bool,
}

/// Place the handles in one edit and keep matching pairs in sync.
fn set_handles_together(
    s: &mut Session,
    p: &Value,
    primary: HandleTarget,
    joined: &[HandleTarget],
    alike: &[(AnchorAt, bool)],
    before: Option<Anchor>,
    drawn: bool,
) -> Result<Value> {
    const C: &str = "path.setHandle";
    let pos = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let (independent, symmetric) = handle_modes(p)?;
    let doc = &s.doc()?.doc;
    let mut handles = std::iter::once(primary).chain(joined.iter().copied());
    let transforms: BTreeMap<_, _> =
        if drawn { drawn_transforms(doc, handles.clone().map(|handle| handle.at.0)).into_iter().collect() } else { BTreeMap::new() };
    let transform = |id| transforms.get(&id).copied().unwrap_or(Affine::IDENTITY);
    let change = |doc: &Document, HandleTarget { at: (id, si, ai), out, both }| -> Result<Option<Anchor>> {
        let n = doc.node(id).ok_or(EngineError::NoNode(id))?;
        let path = n.anchor_path().ok_or_else(|| EngineError::Other(format!("object {id} is not a path")))?;
        let sp = path.subpaths.get(si).ok_or_else(no_such_anchor)?;
        let mut a = *sp.anchors.get(ai).ok_or_else(no_such_anchor)?;
        let pos = stored_point(n, transform(id), pos);
        if !pos.is_finite() {
            return Err(bad(C, if pos.x.is_finite() { "missing number `y`" } else { "missing number `x`" }));
        }
        let shape = HandleShape { pos, out, both, independent, symmetric: symmetric && sp.has_segment(ai, !out), at: None };
        if shape.unchanged(&a) {
            return Ok(None);
        }
        shape.apply(&mut a);
        Ok(Some(a))
    };
    // Keep live shapes and undo history intact when every handle is already in place.
    let mut first = None;
    for handle in handles.by_ref() {
        if let Some(a) = change(doc, handle)? {
            first = Some((handle.at, a));
            break;
        }
    }
    let Some((first, a)) = first else { return ok() };
    let edit = |s: &mut Session| {
        s.edit_with_unselected_geometry(
            "Reshape",
            |d, _| {
                write_handle_anchor(d, first, a)?;
                let mut changed = vec![first.0];
                for handle in handles {
                    if let Some(a) = change(d, handle)? {
                        write_handle_anchor(d, handle.at, a)?;
                        changed.push(handle.at.0);
                    }
                }
                let main = primary.at;
                if let Some(after) = anchor_in(d, main).map(|a| placed_by(transform(main.0), a)).filter(|a| Some(*a) != before) {
                    let copies: Vec<_> = alike.iter().filter_map(|&(at, crossed)| handle_copy(d, at, crossed, after, transform(at.0))).collect();
                    for (at, a) in copies {
                        write_handle_anchor(d, at, a)?;
                        changed.push(at.0);
                    }
                }
                Ok(changed)
            },
            Vec::clone,
        )
    };
    if drawn {
        holding(s, transforms.keys().copied(), edit)?;
    } else {
        edit(s)?;
    }
    ok()
}

/// Move the listed handles. With `shared`, keep matching handle pairs in sync. The anchors in `follow` keep the
/// handles they share with those that move or turn ([`keeping_shared`]).
fn move_handles(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.moveHandles";
    let still = f64_req(p, "dx", C)? == 0.0 && f64_req(p, "dy", C)? == 0.0;
    let shared = switch_or(p, "shared", false, C)? && !still;
    let listed = |(at, (inn, out)): (AnchorAt, (bool, bool))| [(at, inn, false), (at, out, true)];
    let edited = listed_sides(p).into_iter().flat_map(listed).filter(|(_, listed, _)| *listed).map(|(at, _, out)| (at, out)).collect();
    let turns = !switch_or(p, "independent", false, C)?;
    let followed = Followed { cmd: C, edited, mirrored: BTreeSet::new(), between_edited: shared && turns, turns, in_steps: shared };
    if !shared {
        return keeping_shared(s, p, followed, |s| move_each_handle(s, p));
    }
    let drawn = switch_or(p, "drawn", false, C)?;
    keeping_shared(s, p, followed, |s| {
        let alike = alike_anchors(s, p, drawn)?;
        move_each_handle(s, p)?;
        let mut copies = vec![];
        for (at, crossed, of) in alike {
            if let Some(from) = canvas_anchor(s, of, drawn)? {
                copies.push((at, crossed, from));
            }
        }
        copy_handles(s, &copies, drawn)?;
        ok()
    })
}

/// An anchor by its object, subpath and index.
type AnchorAt = (NodeId, usize, usize);

/// The anchors that the `handles` of `p` list, each with whether its incoming and its outgoing handle are listed.
fn listed_sides(p: &Value) -> BTreeMap<AnchorAt, (bool, bool)> {
    let mut sides: BTreeMap<AnchorAt, (bool, bool)> = BTreeMap::new();
    for h in p.get("handles").and_then(Value::as_array).into_iter().flatten() {
        let index = |key: &str| h.get(key).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok());
        let Some((id, ai)) = h.get("id").and_then(Value::as_u64).zip(index("anchor")) else { continue };
        let side = sides.entry((NodeId(id), index("subpath").unwrap_or(0), ai)).or_default();
        if str_param(h, "which") == Some("in") { side.0 = true } else { side.1 = true }
    }
    sides
}

/// Match anchors with one listed handle by both handle positions and record their relative direction.
fn alike_anchors(s: &Session, p: &Value, drawn: bool) -> Result<Vec<(AnchorAt, bool, AnchorAt)>> {
    let mut listed = vec![];
    for (at, side) in listed_sides(p).into_iter().filter(|(_, side)| side.0 != side.1) {
        if let Some(a) = canvas_anchor(s, at, drawn)? {
            listed.push((at, side.1, a));
        }
    }
    // Sorted by place, so that each is compared with the ones near it only.
    listed.sort_by(|a, b| a.2.p.x.total_cmp(&b.2.p.x));
    let mut firsts: Vec<(AnchorAt, bool, Anchor)> = vec![];
    let mut found = vec![];
    for (at, out, a) in listed {
        let near = firsts.iter().rev().take_while(|(.., first)| a.p.x - first.p.x <= COINCIDENCE);
        let first = near.filter(|(_, side, first)| both_handles_alike(first, &a, *side != out)).last();
        match first {
            Some(&(of, side, _)) => found.push((at, side != out, of)),
            None => firsts.push((at, out, a)),
        }
    }
    Ok(found)
}

/// Anchor `ai` of subpath `si` of `id`, with `drawn` where the canvas shows it.
fn canvas_anchor(s: &Session, (id, si, ai): (NodeId, usize, usize), drawn: bool) -> Result<Option<Anchor>> {
    let a = anchor_of(s, id, si, ai)?;
    let m = if drawn { drawn_transform(&s.doc()?.doc, id) } else { Affine::IDENTITY };
    Ok(a.map(|a| placed_by(m, a)))
}

/// The anchor `a` with its point and its handles where `m` puts them.
fn placed_by(m: Affine, mut a: Anchor) -> Anchor {
    (a.p, a.h_in, a.h_out) = (m * a.p, m * a.h_in, m * a.h_out);
    a
}

/// Whether `b` is where `a` is and both handles of `b` end where those of `a` do, or with `crossed` where the
/// other ones do, within the shared points' tolerance. A handle can be on its anchor in both.
fn both_handles_alike(a: &Anchor, b: &Anchor, crossed: bool) -> bool {
    let (h_in, h_out) = if crossed { (b.h_out, b.h_in) } else { (b.h_in, b.h_out) };
    let near = |a: Point, b: Point| a.distance(b) <= COINCIDENCE;
    near(a.p, b.p) && near(a.h_in, h_in) && near(a.h_out, h_out)
}

/// Copy the kind and handle ends of a coincident anchor where they differ.
fn handle_copy(d: &Document, at: AnchorAt, crossed: bool, from: Anchor, m: Affine) -> Option<(AnchorAt, Anchor)> {
    let mut a = anchor_in(d, at)?;
    let (h_in, h_out) = if crossed { (from.h_out, from.h_in) } else { (from.h_in, from.h_out) };
    if a.kind == from.kind && (m * a.h_in).distance(h_in) <= COINCIDENCE && (m * a.h_out).distance(h_out) <= COINCIDENCE {
        return None;
    }
    let back = m.inverse();
    (a.kind, a.h_in, a.h_out) = (from.kind, back * h_in, back * h_out);
    Some((at, a))
}

fn no_such_anchor() -> EngineError {
    EngineError::Other("no such anchor".into())
}

fn write_handle_anchor(d: &mut Document, (id, si, ai): AnchorAt, a: Anchor) -> Result<()> {
    super::draw2::with_anchor_path(d, id, |path| {
        *path.anchor_mut(si, ai).ok_or_else(no_such_anchor)? = a;
        Ok(())
    })
}

/// Keep both handles of the listed coincident anchors alike.
fn copy_handles(s: &mut Session, copies: &[(AnchorAt, bool, Anchor)], drawn: bool) -> Result<()> {
    let doc = &s.doc()?.doc;
    let changed: Vec<_> = copies
        .iter()
        .filter_map(|&(at, crossed, from)| {
            let m = if drawn { drawn_transform(doc, at.0) } else { Affine::IDENTITY };
            handle_copy(doc, at, crossed, from, m)
        })
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    let ids: BTreeSet<NodeId> = changed.iter().map(|((id, ..), _)| *id).collect();
    holding(s, ids.iter().copied(), |s| {
        s.edit_with_unselected_geometry(
            "Reshape",
            |d, _| {
                for (at, a) in changed {
                    write_handle_anchor(d, at, a)?;
                }
                Ok(())
            },
            |()| ids.iter().copied(),
        )
    })
}

fn handle_modes(p: &Value) -> Result<(bool, bool)> {
    let independent = switch_or(p, "independent", false, "path.setHandle")?;
    let symmetric = switch_or(p, "symmetric", false, "path.setHandle")?;
    if symmetric && independent {
        return Err(bad("path.setHandle", "`independent` and `symmetric` cannot both be true"));
    }
    Ok((independent, symmetric))
}

struct HandleShape {
    pos: Point,
    out: bool,
    both: bool,
    independent: bool,
    symmetric: bool,
    at: Option<Point>,
}

impl HandleShape {
    /// Skip handles already in place so a smooth opposite handle keeps its exact coordinates.
    fn unchanged(&self, a: &Anchor) -> bool {
        let Self { pos, out, both, independent, symmetric, at } = *self;
        if at.is_some_and(|to| to != a.p) {
            return false;
        }
        if both {
            return a.h_in == pos && a.h_out == pos && a.kind == AnchorKind::Corner;
        }
        (if out { a.h_out } else { a.h_in }) == pos
            && (!independent || a.kind == AnchorKind::Corner)
            && (!symmetric || (if out { a.h_in } else { a.h_out }) == a.p - (pos - a.p))
    }

    fn apply(&self, a: &mut Anchor) {
        let Self { pos, out, both, independent, symmetric, at } = *self;
        if both {
            a.p = at.unwrap_or(a.p);
            (a.h_in, a.h_out, a.kind) = (pos, pos, AnchorKind::Corner);
            return;
        }
        let old_point = a.p;
        let old_handle = if out { a.h_out } else { a.h_in };
        if let Some(to) = at {
            place_anchor(a, to);
        }
        let handle = if out { a.h_out } else { a.h_in };
        let kind_changes = independent && a.kind != AnchorKind::Corner;
        // Ordinary decimal moves can round `at - old_point` differently from the handle's
        // translation. Within that calculation's roundoff, place the selected point exactly
        // without realigning the other stored Smooth handle. Real edits still use set_handle.
        let translation_roundoff = at.is_some_and(|to| {
            let matches = |actual: f64, requested: f64, owner: f64, old: f64, new: f64| {
                let scale = owner.abs().max(old.abs()).max(new.abs()).max(requested.abs()).max(1.0);
                (actual - requested).abs() <= 4.0 * f64::EPSILON * scale
            };
            to != old_point && matches(handle.x, pos.x, old_point.x, old_handle.x, to.x) && matches(handle.y, pos.y, old_point.y, old_handle.y, to.y)
        });
        if !kind_changes && (handle == pos || translation_roundoff) {
            if out {
                a.h_out = pos;
            } else {
                a.h_in = pos;
            }
        } else {
            a.set_handle(out, pos, independent);
        }
        if symmetric {
            let opposite = a.p - (pos - a.p);
            if out { a.h_in = opposite } else { a.h_out = opposite }
        }
    }
}

/// Whether `which` names the outgoing handle, the default. A saved step that is not `proportional`
/// plays as it was recorded, when every value but "in" stood for that handle.
fn moves_outgoing(p: &Value, proportional: bool, cmd: &str) -> Result<bool> {
    let which =
        if super::is_reading_saved_step() && !proportional { str_param(p, "which") } else { super::object::choice(p, cmd, "which", &["in", "out"])? };
    Ok(which != Some("in"))
}

fn set_handle(s: &mut Session, p: &Value, both: bool) -> Result<Value> {
    const C: &str = "path.setHandle";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let ai = index_opt(p, "anchor", C)?.ok_or_else(|| bad(C, "missing anchor"))?;
    let pos = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let proportional = is_proportional(p, pos, C)?;
    let out = moves_outgoing(p, proportional, C)?;
    if proportional && !both {
        return scale_handle_pair(s, p, id, si, ai, out, pos);
    }
    if switch_or(p, "link", false, C)? {
        if switch_or(p, "independent", false, C)? {
            return Err(bad(C, "`link` and `independent` cannot both be true"));
        }
        if switch_or(p, "symmetric", false, C)? {
            return Err(bad(C, "`link` and `symmetric` cannot both be true"));
        }
        if !(pos.x.abs() < 1e9 && pos.y.abs() < 1e9) {
            return Err(bad(C, "x and y must be finite"));
        }
        if !both {
            return link_handle(s, p, id, si, ai, out, pos);
        }
    }
    let (independent, symmetric) = handle_modes(p)?;
    // Mirror the opposite handle only if a segment leaves on its side.
    let symmetric = symmetric && has_segment(s, id, si, ai, !out)?;
    let at = anchor_at_param(p, C)?;
    let shape = HandleShape { pos, out, both, independent, symmetric, at };
    if anchor_of(s, id, si, ai)?.is_some_and(|a| shape.unchanged(&a)) {
        return ok();
    }
    s.edit_with_unselected_geometry(
        "Reshape",
        |d, _| {
            super::draw2::with_anchor_path(d, id, |path| {
                shape.apply(path.anchor_mut(si, ai).ok_or_else(no_such_anchor)?);
                Ok(())
            })
        },
        |_| Some(id),
    )?;
    ok()
}

/// `path.moveHandles` without `shared`: the listed direction handles move by `(dx, dy)` together, as one
/// undo step. Each anchor with one listed handle places it as `path.setHandle` does; an anchor with both
/// listed moves both and becomes a corner. A move by nothing, with no anchor to make a corner,
/// records no undo step.
fn move_each_handle(s: &mut Session, p: &Value) -> Result<Value> {
    let HandleMove { d, independent, drawn, mut anchors } = handle_move(s, p)?;
    let doc = &s.doc()?.doc;
    // A move by nothing changes only the kind of anchors that become corners: those with both
    // handles listed, or every listed one with `independent`.
    // The other anchors are left out, so a live shape that only they lie on is not expanded.
    if d == Vec2::ZERO {
        anchors.retain(|&(id, si, ai), &mut (inn, out)| {
            (independent || (inn && out))
                && doc
                    .node(id)
                    .and_then(|n| n.path_data())
                    .and_then(|pd| pd.subpaths.get(si)?.anchors.get(ai))
                    .is_some_and(|a| a.kind != AnchorKind::Corner)
        });
        if anchors.is_empty() {
            return ok();
        }
    }
    // The move as each path is stored.
    let mut offsets: BTreeMap<NodeId, Vec2> = BTreeMap::new();
    for &(id, ..) in anchors.keys() {
        offsets.entry(id).or_insert_with(|| if drawn { stored_offset(doc, id, d) } else { d });
    }
    let edit = |s: &mut Session| {
        s.edit_with_unselected_geometry(
            "Reshape",
            |doc, _| {
                for (&(id, si, ai), &(inn, out)) in &anchors {
                    let d = offsets.get(&id).copied().unwrap_or(d);
                    let a = path_mut(doc, id)?.anchor_mut(si, ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                    if inn && out {
                        a.kind = AnchorKind::Corner;
                        a.h_in += d;
                        a.h_out += d;
                    } else {
                        let h = if out { a.h_out } else { a.h_in };
                        a.set_handle(out, h + d, independent);
                    }
                }
                Ok(())
            },
            |()| offsets.keys().copied().collect::<Vec<_>>(),
        )
    };
    if drawn {
        holding(s, offsets.keys().copied(), edit)?
    } else {
        edit(s)?
    }
    ok()
}

/// The params of `path.moveHandles`, read.
struct HandleMove {
    /// How far the handles move.
    d: Vec2,
    independent: bool,
    drawn: bool,
    /// Each anchor with the sides of it listed: (incoming, outgoing).
    anchors: BTreeMap<AnchorAt, (bool, bool)>,
}

/// The errors `path.moveHandles` gives for the params `p`, without moving a handle: for a preview whose
/// handles are all on locked or hidden paths.
pub(crate) fn check_handle_move(s: &Session, p: &Value) -> Result<()> {
    const C: &str = "path.moveHandles";
    switch_or(p, "shared", false, C)?;
    edges::read_items(s, p, "follow", C, true)?;
    read_listed(s, p, ("follow", C), true, |w, path, i| listed_followers(w, path, i, C))?;
    handle_move(s, p).map(|_| ())
}

/// Reads the params of `path.moveHandles`.
fn handle_move(s: &Session, p: &Value) -> Result<HandleMove> {
    const C: &str = "path.moveHandles";
    let list = match p.get("handles") {
        None | Some(Value::Null) => return Err(bad(C, "missing handles")),
        Some(v) => v.as_array().ok_or_else(|| bad(C, "`handles` must be an array"))?,
    };
    if list.is_empty() {
        return Err(bad(C, "`handles` is empty"));
    }
    let d = Vec2::new(f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    if !(d.x.abs() < 1e9 && d.y.abs() < 1e9) {
        return Err(bad(C, "dx and dy must be finite"));
    }
    let independent = switch_or(p, "independent", false, C)?;
    let drawn = switch_or(p, "drawn", false, C)?;
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    let mut anchors: BTreeMap<AnchorAt, (bool, bool)> = BTreeMap::new();
    let doc = &s.doc()?.doc;
    for (i, h) in list.iter().enumerate() {
        if !h.is_object() {
            return Err(bad(C, format!("handles[{i}] must be an object")));
        }
        let id = object_param(h, "id", C)?.ok_or_else(|| bad(C, format!("handles[{i}]: missing id")))?;
        let si = usize_opt(h, "subpath", C)?.unwrap_or(0);
        let ai = index_opt(h, "anchor", C)?.ok_or_else(|| bad(C, format!("handles[{i}]: missing anchor")))?;
        let out = match str_param(h, "which") {
            Some("out") => true,
            Some("in") => false,
            _ => return Err(bad(C, format!("handles[{i}]: `which` must be \"in\" or \"out\""))),
        };
        let n = doc.node(id).ok_or(EngineError::NoNode(id))?;
        let NodeKind::Path { path, .. } = &n.kind else { return Err(bad(C, format!("handles[{i}]: object {id} is not a path"))) };
        if path.subpaths.get(si).and_then(|sp| sp.anchors.get(ai)).is_none() {
            return Err(bad(C, format!("handles[{i}]: object {id} has no anchor {ai} in subpath {si}")));
        }
        let e = anchors.entry((id, si, ai)).or_default();
        if out { e.1 = true } else { e.0 = true }
    }
    Ok(HandleMove { d, independent, drawn, anchors })
}

/// `path.setHandle` with `link` (the Anchor Point tool's Alt-drag on a handle): the handle goes to
/// (x, y) and the anchor becomes smooth, its other handle turned in line at its own length. A
/// retracted other handle is pulled out to the moved handle's length when a segment leaves the
/// anchor on its side, and stays retracted at an open end. `at` moves the anchor and its handles
/// before shaping. An unchanged anchor records no undo step.
fn link_handle(s: &mut Session, p: &Value, id: NodeId, si: usize, ai: usize, out: bool, pos: Point) -> Result<Value> {
    const C: &str = "path.setHandle";
    let at = anchor_at_param(p, C)?;
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    let unchanged = s.doc()?.doc.node(id).and_then(Node::anchor_path).is_some_and(|pd| {
        pd.subpaths.get(si).is_some_and(|sp| {
            sp.anchors.get(ai).filter(|a| at.is_none_or(|to| to == a.p)).is_some_and(|a| {
                let mut linked = *a;
                linked.link_handle(out, pos, sp.has_segment(ai, !out));
                linked == *a || ((if out { a.has_in() } else { a.has_out() }) && linked_already(a, out, pos))
            })
        })
    });
    if unchanged {
        return ok();
    }
    s.edit_with_unselected_geometry(
        "Reshape",
        |d, _| {
            super::draw2::with_anchor_path(d, id, |path| {
                let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                let pull_out = sp.has_segment(ai, !out);
                let a = sp.anchors.get_mut(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                if let Some(to) = at {
                    place_anchor(a, to);
                }
                a.link_handle(out, pos, pull_out);
                Ok(())
            })
        },
        |_| Some(id),
    )?;
    ok()
}

/// Whether a smooth anchor `a` already has its `out` (or incoming) handle at `pos` and its other
/// handle exactly where [`Anchor::link_handle`] puts it for that handle at some positive length.
/// Turning the other handle again from its stored end measures its length anew, which can round
/// the end differently in the last bit; a handle that passes this test only gets that rounding,
/// and any other handle is turned. `p + u * len` here is the same arithmetic as in
/// `Anchor::link_handle`, `dir / l` included.
fn linked_already(a: &Anchor, out: bool, pos: Point) -> bool {
    let (moved, other) = if out { (a.h_out, a.h_in) } else { (a.h_in, a.h_out) };
    let dir = a.p - pos;
    let l = dir.x.hypot(dir.y);
    if a.kind != AnchorKind::Smooth || moved != pos || !(l > 0.0 && l.is_finite()) {
        return false;
    }
    let u = dir / l;
    // The lengths that give each stored coordinate exactly; the smallest length both ranges hold
    // is checked against the whole end.
    let (mut lo, mut hi) = (0.0_f64, f64::INFINITY);
    for (p, o, u) in [(a.p.x, other.x, u.x), (a.p.y, other.y, u.y)] {
        if u == 0.0 {
            if o != p {
                return false;
            }
            continue;
        }
        let Some((first, last)) = lengths_onto(p, u, o) else {
            return false;
        };
        (lo, hi) = (lo.max(first), hi.min(last));
    }
    lo <= hi && lo > 0.0 && lo.is_finite() && a.p + u * lo == other
}

/// The lengths `len` for which `p + u * len` rounds to exactly `o`, as their smallest and largest,
/// for a `u` other than 0. The rounded sum moves the same way as `len`, so a range around the
/// unrounded answer is widened until it brackets `o` and then halved down to each end.
fn lengths_onto(p: f64, u: f64, o: f64) -> Option<(f64, f64)> {
    let s = u.signum();
    let below = |len: f64| s * (p + u * len) < s * o;
    let above = |len: f64| s * (p + u * len) > s * o;
    let c = (o - p) / u;
    let mut d = (o.abs() + p.abs()).max(f64::MIN_POSITIVE) * f64::EPSILON / u.abs();
    let mut bracket = None;
    for _ in 0..64 {
        if below(c - d) && above(c + d) {
            bracket = Some((c - d, c + d));
            break;
        }
        d *= 2.0;
    }
    let (lo, hi) = bracket?;
    let first = halve(lo, hi, |len| !below(len)).1;
    let last = halve(lo, hi, above).0;
    (first <= last).then_some((first, last))
}

/// Narrows `lo..hi`, where `pred` is false at `lo` and true at `hi` and changes once between
/// them, to two neighboring values with the same property.
fn halve(mut lo: f64, mut hi: f64, pred: impl Fn(f64) -> bool) -> (f64, f64) {
    for _ in 0..2200 {
        let m = lo + (hi - lo) / 2.0;
        if m <= lo || m >= hi {
            break;
        }
        if pred(m) {
            hi = m;
        } else {
            lo = m;
        }
    }
    (lo, hi)
}

/// `path.moveAnchor`: one anchor to (x, y), its handles keeping their offsets (the Anchor Point
/// tool's Shift-drag).
fn move_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "path.moveAnchor")?.ok_or_else(|| bad("path.moveAnchor", "missing id"))?;
    let si = usize_opt(p, "subpath", "path.moveAnchor")?.unwrap_or(0);
    let ai = index_opt(p, "anchor", "path.moveAnchor")?.ok_or_else(|| bad("path.moveAnchor", "missing anchor"))?;
    let pos = Point::new(f64_req(p, "x", "path.moveAnchor")?, f64_req(p, "y", "path.moveAnchor")?);
    // An anchor already at (x, y) changes nothing and records no undo step.
    if let Some(a) = anchor_of(s, id, si, ai)?
        && a.transform(craft_geom::Affine::translate(pos - a.p)) == a
    {
        return ok();
    }
    s.edit_with_unselected_geometry(
        "Move",
        |d, sel| {
            if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
                return super::draw2::with_anchor_path(d, id, |path| {
                    let a = path.anchor_mut(si, ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                    *a = a.transform(craft_geom::Affine::translate(pos - a.p));
                    Ok(())
                });
            }
            let old = d.node(id).and_then(|n| n.path_data()).and_then(|p| p.subpaths.get(si)).and_then(|sp| sp.anchors.get(ai)).map(|a| a.p);
            let before = corner_sources(d, id);
            let moved = BTreeSet::from([(si, ai)]);
            let kept = old.and_then(|p0| transform_live_corner_anchors(d, id, &moved, craft_geom::Affine::translate(pos - p0), false));
            if kept.is_none() {
                let path = path_mut(d, id)?;
                let a = path.anchor_mut(si, ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                *a = a.transform(craft_geom::Affine::translate(pos - a.p));
            }
            // A pixel-aligned path, or the pixel-aligned compound path that holds it, snaps to the
            // pixel grid again, and the selection follows a path whose corners were cut again.
            snap_keeping_selection(d, id, sel, kept.and(before.as_deref()), &mut vectorcraft_doc::TransformedMasks::default());
            Ok(())
        },
        |_| Some(id),
    )?;
    ok()
}

/// Anchor `ai` of subpath `si` of path `id` in the active document, when `id` is a path, or type
/// on a path ([`Node::anchor_path`], in document space), that has it. Busy while a script runs, as
/// [`Session::edit`] is.
fn anchor_of(s: &Session, id: NodeId, si: usize, ai: usize) -> Result<Option<Anchor>> {
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    Ok(anchor_in(&s.doc()?.doc, (id, si, ai)))
}

fn anchor_in(d: &Document, (id, si, ai): AnchorAt) -> Option<Anchor> {
    d.node(id)?.anchor_path()?.subpaths.get(si)?.anchors.get(ai).copied()
}

/// Whether anchor `ai` of subpath `si` of path `id` (or of type on a path's path) has a segment on
/// its outgoing (`out`) or incoming side; false when the path, subpath or anchor is not there.
fn has_segment(s: &Session, id: NodeId, si: usize, ai: usize, out: bool) -> Result<bool> {
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    let d = &s.doc()?.doc;
    Ok(d.node(id).and_then(Node::anchor_path).is_some_and(|path| path.subpaths.get(si).is_some_and(|sp| sp.has_segment(ai, out))))
}

fn set_anchors(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "path.setAnchors")?.ok_or_else(|| bad("path.setAnchors", "missing id"))?;
    let subs = p.get("subpaths").and_then(Value::as_array).ok_or_else(|| bad("path.setAnchors", "missing subpaths"))?;
    let data = PathData::new(
        subs.iter()
            .map(|sp| {
                let anchors = sp
                    .get("anchors")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad("path.setAnchors", "each subpath needs an anchors array"))?
                    .iter()
                    .map(|a| anchor_from_json(a, "path.setAnchors"))
                    .collect::<Result<Vec<_>>>()?;
                let closed = match sp.get("closed") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(v)) => *v,
                    Some(_) => return Err(bad("path.setAnchors", "closed must be a boolean")),
                };
                Ok(SubPath::new(anchors, closed))
            })
            .collect::<Result<Vec<_>>>()?,
    );
    if matches!(s.doc()?.doc.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        return set_type_anchors(s, id, &data);
    }
    let set = |d: &mut Document| -> Result<()> {
        *path_mut(d, id)? = data.clone();
        super::object::resnap(d, id);
        Ok(())
    };
    // A path that has this geometry already, on the pixel grid when it is aligned to it, records no undo step. A live
    // shape stays one, as after any edit that leaves its outline as it was.
    let now = &s.doc()?.doc;
    let mut then = Document::clone(now);
    set(&mut then)?;
    if let (Some(was), Some(n)) = (now.node(id), then.node_mut(id)) {
        CustomShape::restore_unchanged(was, n);
    }
    if then.layers == now.layers {
        let subs = now.node(id).and_then(Node::path_data).map(|path| path.subpaths.clone()).unwrap_or_default();
        return deselect_lost_points(s, id, &subs);
    }
    s.edit_with_trimmed_selection("Reshape", &[id], |d, sel| {
        set(d)?;
        if let Some(path) = d.node(id).and_then(Node::path_data) {
            forget_lost_points(sel, id, &path.subpaths);
        }
        Ok(())
    })?;
    ok()
}

/// The end of a `path.setAnchors` that leaves path `id` with the subpaths `subs` it has: what the
/// selection names that is not in them leaves it ([`forget_lost_points`]), with no undo step.
fn deselect_lost_points(s: &mut Session, id: NodeId, subs: &[SubPath]) -> Result<Value> {
    let selected = &s.doc()?.selection;
    let mut kept = selected.clone();
    forget_lost_points(&mut kept, id, subs);
    if kept != *selected {
        s.select(|_, sel| *sel = kept)?;
    }
    ok()
}

/// Whether `a` and `b` have the same subpaths and anchors, with every point within 1e-9 pt: a type
/// path is kept in the type's own space, so its document coordinates carry rounding.
fn same_outline(a: &PathData, b: &PathData) -> bool {
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors
                    .iter()
                    .zip(&b.anchors)
                    .all(|(a, b)| a.kind == b.kind && a.p.distance(b.p) < 1e-9 && a.h_in.distance(b.h_in) < 1e-9 && a.h_out.distance(b.h_out) < 1e-9)
        })
}

/// `path.setAnchors` on type: replaces the type path of area type or type on a path outside
/// perspective with `data`, in document space, and lays the type out again. The outline the type has
/// already records no undo step. Type that is hidden or locked, or on a locked artboard, is refused.
fn set_type_anchors(s: &mut Session, id: NodeId, data: &PathData) -> Result<Value> {
    const C: &str = "path.setAnchors";
    let refused = |why: &str| bad(C, format!("the type path of object {id} {why}"));
    let d = &s.doc()?.doc;
    let limit = d.coord_limit();
    let node = d.node(id).ok_or(EngineError::NoNode(id))?;
    if !super::select::has_selectable_type_path(node) {
        return Err(bad(C, format!("object {id} is not a path, area type or type on a path outside perspective")));
    }
    if !d.is_editable(id) {
        return Err(bad(C, format!("object {} is hidden or locked, or on a locked artboard", id.0)));
    }
    let NodeKind::Text(t) = &node.kind else { return Err(EngineError::NoNode(id)) };
    if t.type_path_outline().is_some_and(|now| same_outline(&now, data)) {
        return deselect_lost_points(s, id, &data.subpaths);
    }
    if data.subpaths.is_empty() || data.subpaths.iter().any(|sp| sp.anchors.len() < 2) {
        return Err(refused("needs at least two anchors in each subpath"));
    }
    if !data.bounds().is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= limit)) {
        return Err(refused("would reach past the canvas"));
    }
    s.edit_with_trimmed_selection("Reshape", &[id], |d, sel| {
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(EngineError::NoNode(id)) };
        let placed = if matches!(t.kind, TextKind::Area { .. }) {
            super::typecmd::reshape_area_with(t, |t| {
                let height = |t: &TextObject| match &t.kind {
                    TextKind::Area { frame } => frame.bounds().map(|b| b.height()),
                    _ => None,
                };
                let was = height(t);
                if !t.set_type_path_outline(data) {
                    return false;
                }
                // A frame that is not a rectangle keeps Auto Size waiting, so any new height ends it.
                if t.area.fit == AreaFit::AutoHeight && was.zip(height(t)).is_some_and(|(a, b)| (a - b).abs() > 1e-6) {
                    t.area.fit = AreaFit::None;
                }
                true
            })
        } else {
            super::typecmd::replace_on_path(t, data)
        };
        if !placed {
            return Err(refused("cannot take that geometry"));
        }
        forget_lost_points(sel, id, &data.subpaths);
        Ok(())
    })?;
    ok()
}

/// Takes the anchors, segments and key anchor of path `id` that its new subpaths `subs` no longer
/// have out of the selection, and deselects the path when none of its selected anchors is left or
/// it has no points.
pub(crate) fn forget_lost_points(sel: &mut Selection, id: NodeId, subs: &[SubPath]) {
    if let Some(anchors) = sel.anchors.get_mut(&id) {
        anchors.retain(|&(s, i)| subs.get(s).is_some_and(|sp| i < sp.anchors.len()));
    }
    if let Some(segments) = sel.segments.get_mut(&id) {
        segments.retain(|&(s, i)| subs.get(s).is_some_and(|sp| i < sp.segment_count()));
        if segments.is_empty() {
            sel.segments.remove(&id);
        }
    }
    if sel.key_anchor.is_some_and(|(key, (s, i))| key == id && !subs.get(s).is_some_and(|sp| i < sp.anchors.len())) {
        sel.key_anchor = None;
    }
    if (sel.contains(id) || sel.anchors.contains_key(&id) || sel.segments.contains_key(&id))
        && (sel.anchors.get(&id).is_some_and(BTreeSet::is_empty) || subs.iter().all(|sp| sp.anchors.is_empty()))
    {
        sel.remove(id);
    }
}

/// The compound path enclosing `id`, or `id` itself if it is not inside a compound path.
pub(crate) fn compound_or_self(d: &Document, id: NodeId) -> NodeId {
    d.parent_of(id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))).unwrap_or(id)
}

/// The open member paths of a compound path, or its first child if none are open.
fn open_members(n: &Node) -> Vec<NodeId> {
    let NodeKind::Compound { children, .. } = &n.kind else { return vec![] };
    let open: Vec<NodeId> =
        children.iter().filter(|c| c.path_data().is_some_and(|pd| pd.subpaths.iter().any(joinable_subpath))).map(|c| c.id).collect();
    if open.is_empty() { children.first().map(|c| vec![c.id]).unwrap_or_default() } else { open }
}

/// The selected paths to join or average, resolving compound paths to their open member paths. A member
/// selected along with its compound path is given once.
fn selected_paths(s: &Session) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let mut out = vec![];
    for &id in &st.selection.objects {
        let Some(n) = st.doc.node(id) else { continue };
        match &n.kind {
            NodeKind::Path { .. } => out.push(id),
            NodeKind::Compound { .. } => {
                let open = open_members(n);
                let with_anchors: Vec<NodeId> =
                    open.iter().filter(|id| st.selection.anchors.get(id).is_some_and(|s| !s.is_empty())).copied().collect();
                if !with_anchors.is_empty() {
                    out.extend(with_anchors);
                } else {
                    out.extend(open);
                }
            }
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|id| seen.insert(*id));
    Ok(out)
}

/// Whether the selection can use Join from a menu. Explicit command arguments have their own validation.
pub fn can_join_selection(s: &Session) -> std::result::Result<(), String> {
    has_selected_path(s)?;
    let st = s.active().ok_or("no document open")?;
    let can_merge = st.selection.anchors.iter().any(|(id, picked)| {
        let Some(path) = st.doc.node(*id).and_then(Node::path_data) else { return false };
        picked.iter().any(|&(si, ai)| {
            let Some(sp) = path.subpaths.get(si) else { return false };
            let next = if sp.closed && sp.anchors.len() > 2 && ai == sp.anchors.len() - 1 { 0 } else { ai.saturating_add(1) };
            picked.contains(&(si, next)) && sp.anchors.get(ai).zip(sp.anchors.get(next)).is_some_and(|(a, b)| coincident_join_anchors(a, b))
        })
    });
    if can_merge {
        return Ok(());
    }
    match selected_join_ends(st).as_slice() {
        [(_, _, "both")] | [_, _] => return Ok(()),
        [_, _, _, ..] => return Err("select exactly two path ends to join".into()),
        _ => {}
    }
    let paths = selected_paths(s).map_err(|error| error.to_string())?;
    let subpaths = paths.iter().filter_map(|id| st.doc.node(*id).and_then(Node::path_data)).flat_map(|path| &path.subpaths);
    match subpaths.filter(|sp| joinable_subpath(sp)).take(MAX_JOINED_SUBPATHS + 1).count() {
        0 => Err("select paths to join".into()),
        1..=MAX_JOINED_SUBPATHS => Ok(()),
        _ => Err(too_many_to_join()),
    }
}

/// Caps the number of open subpaths in the quadratic nearest-end search.
const MAX_JOINED_SUBPATHS: usize = 20_000;

fn too_many_to_join() -> String {
    format!("can join at most {MAX_JOINED_SUBPATHS} open subpaths at once")
}

fn joinable_subpath(sp: &SubPath) -> bool {
    !sp.closed && !sp.anchors.is_empty()
}

/// Open subpaths with a direct-selected end and which end was picked.
fn selected_join_ends(st: &crate::DocState) -> Vec<(NodeId, usize, &'static str)> {
    let mut ends = vec![];
    for (&id, picked) in &st.selection.anchors {
        let Some(path) = st.doc.node(id).and_then(Node::path_data) else { continue };
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| joinable_subpath(sp)) {
            let last = sp.anchors.len() - 1;
            let end = match (picked.contains(&(si, 0)), picked.contains(&(si, last))) {
                (true, true) if last > 0 => "both",
                (true, _) => "first",
                (_, true) => "last",
                _ => continue,
            };
            ends.push((id, si, end));
        }
    }
    ends
}

/// The paths in the subtrees of `ids` (in groups and compound paths too), each once.
pub(super) fn paths_in(d: &vectorcraft_doc::Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut out = BTreeSet::new();
    for n in ids.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { guide: false, .. }) {
                out.insert(c.id);
            }
        });
    }
    out.into_iter().collect()
}

/// Reverse the subpaths of path `n` that `flip` marks. The path is no live shape any more, and its
/// strokes' width profiles and pen recordings and its connector's ends turn with it.
pub(super) fn reverse_subpaths(n: &mut Node, flip: &[bool]) {
    // The records are read before the path turns.
    vectorcraft_doc::blend::reverse_stroke_records(n, flip);
    if flip.first() == Some(&true)
        && let Some(extras) = n.extras_if_any()
    {
        if let Some(connector) = &mut extras.connector {
            std::mem::swap(&mut connector.start, &mut connector.end);
            // The waypoints run from the start to the end, as the path does.
            extras.connector_waypoints.reverse();
        }
        if let Some(delta) = &mut extras.port_segment_delta {
            *delta = -*delta;
        }
    }
    CustomShape::anchors_edited(n);
    if let NodeKind::Path { path, live, .. } = &mut n.kind {
        *live = None;
        for (sp, f) in path.subpaths.iter_mut().zip(flip) {
            if *f {
                sp.reverse();
            }
        }
    }
}

fn reverse(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.reverse";
    let want = p.get("reversed").map(|v| v.as_bool().ok_or_else(|| bad(C, "`reversed` must be true or false"))).transpose()?;
    let subpath = index_opt(p, "subpath", C)?;
    let ids = paths_in(&s.doc()?.doc, &targets(s, p)?);
    if ids.is_empty() {
        return Err(bad(C, "select paths"));
    }
    let flip_of = |path: &PathData| -> Vec<bool> {
        match subpath {
            Some(si) => (0..path.subpaths.len()).map(|i| i == si).collect(),
            None => path.subpaths.iter().map(|sp| want.is_none_or(|ccw| (sp.signed_area() < 0.0) != ccw)).collect(),
        }
    };
    let mut d = (*s.doc()?.doc).clone();
    // A compound path's own strokes run along its members' subpaths in order, so they turn
    // with them, read before any member turns.
    let compounds: BTreeSet<NodeId> = ids.iter().map(|id| compound_or_self(&d, *id)).filter(|c| ids.binary_search(c).is_err()).collect();
    for c in compounds {
        let Some(NodeKind::Compound { children, .. }) = d.node(c).map(|n| &n.kind) else { continue };
        let flip: Vec<bool> = children
            .iter()
            .filter_map(|m| m.path_data().map(|pd| if ids.binary_search(&m.id).is_ok() { flip_of(pd) } else { vec![false; pd.subpaths.len()] }))
            .flatten()
            .collect();
        if flip.contains(&true)
            && let Some(n) = d.node_mut(c)
        {
            vectorcraft_doc::blend::reverse_stroke_records(n, &flip);
        }
    }
    let mut turned = Vec::new();
    // An elbow that turns keeps its corners, which its waypoints would not give from the other end. They are read
    // before any path turns.
    let corners: Vec<(NodeId, Vec<Point>)> = {
        let boxes = d.symbol_boxes();
        let turns = |n: &Node| n.path_data().map(flip_of).is_some_and(|flip| flip.first() == Some(&true));
        let kept = |id: &NodeId| d.node(*id).filter(|n| turns(n)).and_then(|n| super::connector::corners_to_keep(&d, &boxes, n)).map(|c| (*id, c));
        if d.connectors { ids.iter().filter_map(kept).collect() } else { Vec::new() }
    };
    for id in &ids {
        // A path that keeps its direction keeps its live shape too.
        let Some(flip) = d.node(*id).and_then(Node::path_data).map(flip_of).filter(|f| f.contains(&true)) else { continue };
        if let Some(n) = d.node_mut(*id) {
            if let Some((_, corners)) = corners.iter().find(|(connector, _)| connector == id) {
                n.extras_mut().connector_waypoints.clone_from(corners);
            }
            reverse_subpaths(n, &flip);
        }
        turned.push((*id, flip));
    }
    // A connector's end on the outline of a path that turned keeps its place: the segments are counted the other
    // way now.
    if d.connectors && !turned.is_empty() {
        let before = &s.doc()?.doc;
        let mut ends = Vec::new();
        d.walk(|n| {
            let Some(connector) = n.extras().connector else { return };
            let kept = |end: Option<vectorcraft_doc::connector::Binding>| {
                end.map(|end| if turned.iter().any(|(id, _)| *id == end.object) { end.on_edited_outline(before, &d, true) } else { end })
            };
            let now = vectorcraft_doc::connector::Connector { start: kept(connector.start), end: kept(connector.end), ..connector };
            if now != connector {
                ends.push((n.id, now));
            }
        });
        for (id, connector) in ends {
            if let Some(n) = d.node_mut(id) {
                n.extras_mut().connector = Some(connector);
            }
        }
    }
    // A label keeps its place on a connector that now runs the other way.
    let reversed = |id: NodeId| turned.iter().any(|(turned, flip)| *turned == id && flip.first() == Some(&true));
    let mut labels = Vec::new();
    if d.connectors {
        d.walk(|n| labels.extend(n.extras().connector_label.filter(|label| reversed(label.connector)).map(|_| n.id)));
    }
    for id in labels {
        if let Some(label) = d.node_mut(id).and_then(Node::extras_if_any).and_then(|extras| extras.connector_label.as_mut()) {
            label.at = 1.0 - label.at;
        }
    }
    if !turned.is_empty() {
        s.edit("Reverse Path Direction", |doc, sel| {
            *doc = d;
            for (id, flip) in &turned {
                if let Some(path) = doc.node(*id).and_then(Node::path_data) {
                    reverse_selected_anchors(sel, *id, path, flip);
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": turned.len() }))
}

/// Point the selected anchors, selected segments and key anchor of `sel` on path `id` at the same
/// points after the subpaths of `path` marked in `flip` were reversed ([`SubPath::reverse`]). In a
/// reversed subpath of `n` anchors, anchor `i` becomes anchor `n - 1 - i` and segment `j` becomes
/// segment `n - 2 - j`; a closed subpath's closing segment (`n - 1`) stays its closing segment.
fn reverse_selected_anchors(sel: &mut Selection, id: NodeId, path: &PathData, flip: &[bool]) {
    let reversed = |si: usize| path.subpaths.get(si).filter(|_| flip.get(si) == Some(&true)).map(|sp| (sp.anchors.len(), sp.closed));
    let anchor = |(si, ai): AnchorRef| match reversed(si) {
        Some((n, _)) if ai < n => (si, n - 1 - ai),
        _ => (si, ai),
    };
    let segment = |(si, j): SegmentRef| match reversed(si) {
        Some((n, true)) if j < n => (si, (2 * n - 2 - j) % n),
        Some((n, false)) if j < n.saturating_sub(1) => (si, n - 2 - j),
        _ => (si, j),
    };
    if let Some(set) = sel.anchors.get_mut(&id) {
        *set = set.iter().map(|r| anchor(*r)).collect();
    }
    if let Some(set) = sel.segments.get_mut(&id) {
        *set = set.iter().map(|r| segment(*r)).collect();
    }
    if let Some((key, r)) = sel.key_anchor
        && key == id
    {
        sel.key_anchor = Some((id, anchor(r)));
    }
}

/// First and last anchor points of a subpath.
fn end_points(sp: &SubPath) -> Option<(Point, Point)> {
    Some((sp.anchors.first()?.p, sp.anchors.last()?.p))
}

/// Orientations (reverse first, reverse second) that bring the nearest ends together.
fn nearest_ends(sp_a: &SubPath, sp_b: &SubPath) -> Option<(bool, bool)> {
    Some(nearest_orientation(end_points(sp_a)?, end_points(sp_b)?).1)
}

/// The distance between the nearest ends of two subpaths, given as (first, last) points, and the
/// orientations (reverse first, reverse second) that bring those ends together.
fn nearest_orientation((fa, la): (Point, Point), (fb, lb): (Point, Point)) -> (f64, (bool, bool)) {
    let mut best = (la.distance(fb), (false, false));
    for (distance, reverse) in [(la.distance(lb), (false, true)), (fa.distance(fb), (true, false)), (fa.distance(lb), (true, true))] {
        if distance < best.0 {
            best = (distance, reverse);
        }
    }
    best
}

/// Corner or smooth on an anchor a join leaves behind ([`converted_point`]).
fn join_point(sp: &mut SubPath, ai: usize, smooth: bool) {
    if let Some(to) = converted_point(sp, ai, smooth)
        && let Some(a) = sp.anchors.get_mut(ai)
    {
        *a = to;
    }
}

/// Anchor `ai` of `sp` as a corner without handles or, with `smooth`, as a smooth point between its
/// neighbors ([`point_between`]). `None` when there is no such anchor.
fn converted_point(sp: &SubPath, ai: usize, smooth: bool) -> Option<Anchor> {
    Some(point_between(*sp.anchors.get(ai)?, &sp.anchors, ai, neighbors(sp, ai), smooth))
}

/// The indices of the anchors before and after anchor `ai` of `sp`, across the seam when it is closed.
fn neighbors(sp: &SubPath, ai: usize) -> (Option<usize>, Option<usize>) {
    let last = sp.anchors.len().saturating_sub(1);
    let prev = if ai > 0 { Some(ai - 1) } else { sp.closed.then_some(last) };
    let next = if ai < last { Some(ai + 1) } else { sp.closed.then_some(0) };
    (prev, next)
}

/// Anchor `a` made smooth along its two curves, for neighbors `prev` and `next` that lie on one
/// another (less than 0.000001 pt apart) and so give no direction between them. The handles run
/// along the mean of the directions in which the two curves arrive and leave, and across them where
/// the path turns straight back. Each handle is a third of the way to its neighbor long. When that
/// neighbor lies on the anchor, the handle keeps its length, or a retracted one is a third of the way
/// to the neighbor's handle long. A smooth anchor with both handles comes back as it is. `None` when
/// the neighbors are apart and when no curve has a direction.
fn smooth_along_curves(a: Anchor, prev: Option<Anchor>, next: Option<Anchor>) -> Option<Anchor> {
    const TOUCHING: f64 = 1e-6;
    let at = |n: Option<Anchor>| n.map_or(a.p, |n| n.p);
    if at(prev).distance(at(next)) >= TOUCHING {
        return None;
    }
    if a.kind == AnchorKind::Smooth && a.has_in() && a.has_out() {
        return Some(a);
    }
    // From the anchor to the first of a curve's other points that is off it.
    let toward = |points: [Point; 3]| points.into_iter().find(|q| q.distance(a.p) >= TOUCHING).map(|q| q - a.p);
    let back = prev.and_then(|n| toward([a.h_in, n.h_out, n.p]));
    let ahead = next.and_then(|n| toward([a.h_out, n.h_in, n.p]));
    let arrive = back.and_then(super::smooth::unit).map(|back| -back);
    let leave = ahead.and_then(super::smooth::unit);
    let along = match (arrive, leave) {
        (Some(arrive), Some(leave)) => super::smooth::unit(arrive + leave).unwrap_or(Vec2::new(-leave.y, leave.x)),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return None,
    };
    let length = |n: Option<Anchor>, handle: Point, side: Option<Vec2>| {
        let apart = n.map_or(0.0, |n| n.p.distance(a.p));
        let own = handle.distance(a.p);
        if apart >= TOUCHING {
            apart / 3.0
        } else if n.is_some() && own >= TOUCHING {
            own
        } else {
            side.map_or(0.0, |side| side.hypot() / 3.0)
        }
    };
    let (h_in, h_out) = (a.p - along * length(prev, a.h_in, back), a.p + along * length(next, a.h_out, ahead));
    Some(Anchor { p: a.p, h_in, h_out, kind: AnchorKind::Smooth })
}

fn coincident_join_anchors(a: &Anchor, b: &Anchor) -> bool {
    a.p.distance(b.p) < 1e-6
}

#[cfg(test)]
thread_local! {
    /// Anchors that [`merge_coincident`] moved to a lower index of their vector on this thread.
    static ANCHOR_MOVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Merge each run of `picked` neighbours of `sp` that lie on one another into one anchor, which
/// keeps the first one's incoming handle and the last one's outgoing handle. Returns how many
/// anchors went.
fn merge_coincident(sp: &mut SubPath, picked: impl Fn(usize) -> bool, join_kind: Option<bool>) -> usize {
    let before = sp.anchors.len();
    // The closing pair of a closed path first: taking the last anchor moves no other index.
    if sp.closed
        && before > 2
        && picked(0)
        && picked(before - 1)
        && let (Some(&first), Some(&last)) = (sp.anchors.first(), sp.anchors.last())
        && coincident_join_anchors(&first, &last)
    {
        if let Some(first) = sp.anchors.first_mut() {
            first.h_in = last.h_in;
        }
        sp.anchors.pop();
    }
    // The merged anchors with the handles they had: an anchor made smooth here must not turn the
    // curves its neighbors follow. Other joins read no curves, so they keep no copy.
    let mut given = if join_kind == Some(true) { sp.anchors.clone() } else { Anchors::default() };
    if sp.anchors.len() < before
        && let Some(smooth) = join_kind
    {
        join_point(sp, 0, smooth);
    }
    // Back to front, so the indices `picked` knows stay true for the anchors still to visit. A
    // merged anchor is only marked here; the marked anchors are removed in one pass at the end.
    let closed = sp.closed;
    let anchors = &mut sp.anchors;
    let len = anchors.len();
    let mut gone = vec![false; len];
    // The anchor after `i` that is still on the path, and the last one still on it.
    let mut next = None;
    let mut last = len.saturating_sub(1);
    for i in (1..len).rev() {
        if picked(i - 1)
            && picked(i)
            && let (Some(&a), Some(&b)) = (anchors.get(i - 1), anchors.get(i))
            && coincident_join_anchors(&a, &b)
        {
            if let Some(a) = anchors.get_mut(i - 1) {
                a.h_out = b.h_out;
            }
            if let Some(out) = given.get(i).map(|b| b.h_out)
                && let Some(a) = given.get_mut(i - 1)
            {
                a.h_out = out;
            }
            if let Some(slot) = gone.get_mut(i) {
                *slot = true;
            }
            if next.is_none() {
                last = i - 1;
            }
            if let Some(smooth) = join_kind {
                // The neighbors the anchor has on the path as it now stands, as `join_point` sees them.
                let prev = if i > 1 { Some(i - 2) } else { closed.then_some(last) };
                let after = next.or(closed.then_some(0));
                if let Some(a) = anchors.get_mut(i - 1) {
                    *a = point_between(*a, &given, i - 1, (prev, after), smooth);
                }
            }
        } else {
            next = Some(i);
        }
    }
    #[cfg(test)]
    if let Some(first) = gone.iter().position(|&g| g) {
        // `retain` moves each anchor it keeps after the first one it drops.
        let dropped = gone.iter().filter(|&&g| g).count();
        ANCHOR_MOVES.set(ANCHOR_MOVES.get() + (len - first - dropped));
    }
    if gone.contains(&true) {
        let mut k = 0;
        anchors.retain(|_| {
            let keep = !gone.get(k).copied().unwrap_or(false);
            k += 1;
            keep
        });
    }
    before - sp.anchors.len()
}

/// [`converted_point`] for anchor `a`, number `ai` of its path, with its two neighbors given by
/// their index in `anchors`, the path's anchors before any of them was converted. A smooth point's
/// handles are in line with its neighbors, or with the curves `anchors` has there when the neighbors
/// lie on one another ([`smooth_along_curves`]). A smooth point with both
/// handles, a path's only anchor and an anchor where the path has no direction come back as they are.
fn point_between(mut a: Anchor, anchors: &Anchors, ai: usize, (prev, next): (Option<usize>, Option<usize>), smooth: bool) -> Anchor {
    if !smooth {
        a.retract();
        return a;
    }
    // The only anchor of a closed path is not its own neighbor: the path has no segment.
    let at = |j: Option<usize>| j.filter(|&j| j != ai).and_then(|j| anchors.get(j)).copied();
    let (prev, next) = (at(prev), at(next));
    if let Some(along) = anchors.get(ai).and_then(|given| smooth_along_curves(*given, prev, next)) {
        return along;
    }
    // Where the path has no direction the anchor is unchanged, which is the answer here.
    let _ = a.smooth_between(prev.map(|n| n.p), next.map(|n| n.p));
    a
}

/// How joining paths affects the anchor where they meet.
#[derive(Clone, Copy)]
pub(super) enum JoinKind {
    /// Keeps the anchor kind.
    Keep,
    /// Makes the anchor smooth for `true` or a corner for `false` and adjusts its handles.
    Adjust(bool),
    /// Sets the anchor kind from its handles without moving them.
    FromHandles,
}

impl JoinKind {
    /// Sets the kind from the merged handles without moving them when requested.
    fn classify(self, anchor: &mut Anchor) {
        if matches!(self, Self::FromHandles) {
            *anchor = Anchor::with_handles(anchor.p, anchor.h_in, anchor.h_out);
        }
    }

    /// The kind for joins that leave the handles alone until all of them are made, and the
    /// adjustment for [`finish_joins`] to make then.
    fn adjusted_later(self) -> (Self, Option<bool>) {
        match self {
            Self::Adjust(smooth) => (Self::Keep, Some(smooth)),
            kind => (kind, None),
        }
    }
}

/// The anchors where subpaths were joined into one, for adjusting them after the last join: a
/// smooth anchor can follow its curves, which adjusting another one first would turn.
#[derive(Default)]
struct JoinPoints {
    /// How many anchors the subpath has.
    len: usize,
    /// The places of the joined anchors in it.
    at: Vec<usize>,
}

impl JoinPoints {
    /// The subpath `at`, a path and its subpath's number, before any join.
    fn new(d: &Document, at: (NodeId, usize)) -> Self {
        Self { len: Self::count(d, at), at: vec![] }
    }

    /// How many anchors subpath `si` of path `id` has.
    fn count(d: &Document, (id, si): (NodeId, usize)) -> usize {
        d.node(id).and_then(Node::path_data).and_then(|path| path.subpaths.get(si)).map_or(0, |sp| sp.anchors.len())
    }

    /// Follow the subpath reversed.
    fn turn(&mut self) {
        let last = self.len.saturating_sub(1);
        for at in &mut self.at {
            *at = last.saturating_sub(*at);
        }
    }

    /// `other` was joined to the end of this subpath, both oriented by `reverse` as [`join_two`]
    /// takes it, which made a subpath of `len` anchors.
    fn join(&mut self, mut other: Self, reverse: (bool, bool), len: usize) {
        if reverse.0 {
            self.turn();
        }
        if reverse.1 {
            other.turn();
        }
        let shift = len.saturating_sub(other.len);
        self.at.push(self.len.saturating_sub(1));
        self.at.extend(other.at.into_iter().map(|at| at + shift));
        self.len = len;
    }
}

/// Close subpath `si` of path `id`, made by joins with `kind`, when its own ends lie on one another,
/// then make its joined anchors `points` smooth (`Some(true)`) or corners. Each is worked out from
/// the path as the joins left it, so their order does not matter.
fn finish_joins(d: &mut Document, (id, si): (NodeId, usize), mut points: JoinPoints, (kind, smooth): (JoinKind, Option<bool>)) -> Result<()> {
    close_where_ends_meet(d, id, si, kind)?;
    let Some(smooth) = smooth else { return Ok(()) };
    let Some(sp) = path_mut(d, id)?.subpaths.get_mut(si) else { return Ok(()) };
    if sp.closed {
        points.at.push(0);
    }
    let before = sp.clone();
    for ai in points.at {
        if let Some(to) = converted_point(&before, ai, smooth)
            && let Some(a) = sp.anchors.get_mut(ai)
        {
            *a = to;
        }
    }
    Ok(())
}

/// Close subpath `si` of path `id`, merging coincident endpoints if present.
fn close_subpath_in_node(d: &mut Document, id: NodeId, si: usize, join_kind: JoinKind) -> Result<()> {
    let path = path_mut(d, id)?;
    let sp = path.subpaths.get_mut(si).filter(|s| !s.closed).ok_or_else(|| EngineError::Other("path is already closed".into()))?;
    if sp.anchors.len() > 2
        && end_points(sp).is_some_and(|(f, l)| f.distance(l) < 1e-6)
        && let Some(last) = sp.anchors.pop()
        && let Some(first) = sp.anchors.first_mut()
    {
        first.h_in = last.h_in;
        join_kind.classify(first);
        sp.closed = true;
        if let JoinKind::Adjust(smooth) = join_kind {
            join_point(sp, 0, smooth);
        }
    }
    sp.closed = true;
    Ok(())
}

/// Close subpath `si` of path `id`, which a join left open, when its two ends lie on one another
/// with another anchor between them. An open path whose ends are apart stays open.
fn close_where_ends_meet(d: &mut Document, id: NodeId, si: usize, join_kind: JoinKind) -> Result<()> {
    let meets = d.node(id).and_then(Node::path_data).and_then(|p| p.subpaths.get(si)).is_some_and(|sp| {
        !sp.closed
            && sp.anchors.len() > 2
            && sp.anchors.first().zip(sp.anchors.last()).is_some_and(|(first, last)| coincident_join_anchors(first, last))
    });
    if meets { close_subpath_in_node(d, id, si, join_kind) } else { Ok(()) }
}

/// Join subpaths `sa` and `sb` in the same path node `id`.
fn join_subpaths_in_node(d: &mut Document, id: NodeId, (sa, sb): (usize, usize), (rx, ry): (bool, bool), join_kind: JoinKind) -> Result<()> {
    if sa == sb {
        return close_subpath_in_node(d, id, sa, join_kind);
    }
    let path = path_mut(d, id)?;
    let mut x = path.subpaths.get(sa).cloned().ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
    let mut y = path.subpaths.get(sb).cloned().ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
    if x.closed || y.closed {
        return Err(EngineError::Other("join needs open paths".into()));
    }
    if rx {
        x.reverse();
    }
    if ry {
        y.reverse();
    }
    let junction = x.anchors.len().saturating_sub(1);
    if let (Some(xe), Some(ys)) = (x.anchors.last().map(|a| a.p), y.anchors.first().map(|a| a.p))
        && xe.distance(ys) < 1e-6
    {
        let first = y.anchors.remove(0);
        if let Some(l) = x.anchors.last_mut() {
            l.h_out = first.h_out;
            join_kind.classify(l);
        }
    }
    x.anchors.extend(y.anchors);
    if let JoinKind::Adjust(smooth) = join_kind {
        join_point(&mut x, junction, smooth);
    }
    if sa > sb {
        path.subpaths.remove(sb);
        if let Some(sub) = path.subpaths.get_mut(sa - 1) {
            *sub = x;
        }
    } else {
        if let Some(sub) = path.subpaths.get_mut(sa) {
            *sub = x;
        }
        path.subpaths.remove(sb);
    }
    Ok(())
}

/// Join open paths into a single path, or close an open path, preserving compound path structure.
pub(super) fn join(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.join";
    let drawing = switch_or(p, "drawing", false, C)?;
    let adjust_kind = match p.get("to").map(Value::as_str) {
        None => None,
        Some(Some("smooth")) => Some(true),
        Some(Some("corner")) => Some(false),
        Some(_) => return Err(bad(C, "`to` must be \"corner\" or \"smooth\"")),
    };
    let join_kind = adjust_kind.map_or(JoinKind::Keep, JoinKind::Adjust);
    let subpaths = match p.get("subpaths") {
        None => None,
        Some(v) => match v.as_array().and_then(|a| {
            let [sa, sb] = a.as_slice() else { return None };
            Some((usize::try_from(sa.as_u64()?).ok()?, usize::try_from(sb.as_u64()?).ok()?))
        }) {
            Some(pair) => Some(pair),
            None => return Err(bad(C, "`subpaths` must be two integer indices")),
        },
    };
    // The ends to join, as (reverse the first path, reverse the second): the first path's end
    // must come last, the second's first.
    let ends = match p.get("ends") {
        None => None,
        Some(e) => match e.as_array().map(|a| a.iter().map(Value::as_str).collect::<Vec<_>>()).as_deref() {
            Some([Some(a @ ("first" | "last")), Some(b @ ("first" | "last"))]) => Some((*a == "first", *b == "last")),
            _ => return Err(bad(C, "ends must be two of \"first\" and \"last\"")),
        },
    };

    let ids = ids_param(p, "ids", C)?;
    if drawing && (subpaths.is_none() || ids.as_ref().is_none_or(|ids| ids.len() != 2)) {
        return Err(bad(C, "`drawing` needs two `ids` and `subpaths`"));
    }
    if subpaths.is_some() && ids.is_none() {
        return Err(bad(C, "`subpaths` needs `ids`"));
    }
    if let Some(ids) = ids {
        if ends.is_some() && ids.len() > 2 {
            return Err(bad(C, "`ends` applies to joining exactly two paths"));
        }
        if ids.len() == 2 && ids[0] == ids[1] {
            let id = ids[0];
            let (sa, sb) = subpaths.ok_or_else(|| bad(C, "subpaths required when joining the same path"))?;
            if ends.is_some() && sa == sb {
                return Err(bad(C, "`ends` applies to joining exactly two paths"));
            }
            let st = s.doc()?;
            let p = st.doc.node(id).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(id))?;
            let spa = named_open_subpath(p, id, sa)?;
            let spb = named_open_subpath(p, id, sb)?;
            let (rx, ry) = match ends {
                Some(e) => e,
                None => nearest_ends(spa, spb).unwrap_or((false, false)),
            };
            let fit = drawing.then(|| s.swatch_fit(id));
            join_edit(s, &[id], |d, sel| {
                let joined = join_ends(d, (id, sa), (id, sb), (rx, ry), join_kind, ends.is_some())?;
                if let Some(fit) = fit {
                    fit.refit(d);
                }
                sel.set([joined]);
                Ok(())
            })?;
            return ok();
        }
        if ids.len() == 2
            && let Some((sa, sb)) = subpaths
        {
            let st = s.doc()?;
            let mut pair = [(ids[0], sa), (ids[1], sb)];
            let ends = keep_first(&st.doc, &mut pair, |sub| sub.0, C)?.of_ends(ends);
            let [(a, sa), (b, sb)] = pair;
            let pa = st.doc.node(a).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(a))?;
            let pb = st.doc.node(b).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(b))?.transformed(into_frame(&st.doc, a, b));
            let spa = named_open_subpath(pa, a, sa)?;
            let spb = named_open_subpath(&pb, b, sb)?;
            let (rx, ry) = match ends {
                Some(e) => e,
                None => nearest_ends(spa, spb).unwrap_or((false, false)),
            };
            let fit = drawing.then(|| s.swatch_fit(a));
            join_edit(s, &[a, b], |d, sel| {
                let joined = join_ends(d, (a, sa), (b, sb), (rx, ry), join_kind, ends.is_some())?;
                if let Some(fit) = fit {
                    fit.refit(d);
                }
                sel.set([joined]);
                Ok(())
            })?;
            return ok();
        }

        let st = s.doc()?;
        let mut resolved = vec![];
        for &id in &ids {
            let Some(n) = st.doc.node(id) else {
                return Err(bad(C, format!("{} isn't a path", id.0)));
            };
            match &n.kind {
                NodeKind::Path { .. } => resolved.push(id),
                NodeKind::Compound { .. } => {
                    let open = open_members(n);
                    if ids.len() > 1 && open.len() != 1 {
                        return Err(bad(C, format!("compound {} must contain exactly one open path to join", id.0)));
                    }
                    resolved.extend(open);
                }
                _ => return Err(bad(C, format!("{} isn't a path", id.0))),
            }
        }
        let open_subs = subpaths_to_join(&st.doc, &resolved, subpaths)?;
        return join_open_subpaths(s, open_subs, ends, join_kind);
    }

    // Direct-selected anchors lying on one another along a path (two corners brought together by
    // Average) become one anchor; the paths themselves are joined only when there are none or when
    // `ends` names the ends to join.
    if ends.is_none() {
        let st = s.doc()?;
        let mut merged = vec![];
        for (id, picked) in &st.selection.anchors {
            let Some(mut path) = st.doc.node(*id).and_then(|n| n.path_data()).cloned() else { continue };
            // One flag per anchor; references past the end of a subpath or to a missing one pick nothing.
            let mut masks: Vec<Vec<bool>> = path.subpaths.iter().map(|sp| vec![false; sp.anchors.len()]).collect();
            for &(si, ai) in picked {
                if let Some(flag) = masks.get_mut(si).and_then(|m| m.get_mut(ai)) {
                    *flag = true;
                }
            }
            let n: usize = path
                .subpaths
                .iter_mut()
                .zip(&masks)
                .map(|(sp, mask)| merge_coincident(sp, |ai| mask.get(ai).copied().unwrap_or(false), adjust_kind))
                .sum();
            if n > 0 {
                merged.push((*id, path));
            }
        }
        if !merged.is_empty() {
            let objects = st.selection.objects.clone();
            let ids: Vec<NodeId> = merged.iter().map(|(id, _)| *id).collect();
            holding(s, ids, |s| {
                s.edit("Join", |d, sel| {
                    for (id, path) in merged {
                        *path_mut(d, id)? = path;
                    }
                    sel.set(objects);
                    Ok(())
                })
            })?;
            return ok();
        }
    }

    // An explicit `ends` names the ends to join: the direct selection only decides when it is absent.
    let mut direct_ends = if ends.is_some() { vec![] } else { selected_join_ends(s.doc()?) };

    // More than two selected ends can't name one join: refuse it instead of joining everything.
    // A single end (left selected by the Pen) falls through to joining the selected paths.
    if direct_ends.len() > 2 {
        return Err(bad(C, "select exactly two path ends to join"));
    }
    keep_first(&s.doc()?.doc, &mut direct_ends, |end| end.0, C)?;

    if direct_ends.len() == 1 && direct_ends[0].2 == "both" {
        let (id, si, _) = direct_ends[0];
        join_edit(s, &[id], |d, sel| {
            close_subpath_in_node(d, id, si, join_kind)?;
            sel.set([compound_or_self(d, id)]);
            Ok(())
        })?;
        return ok();
    }

    if direct_ends.len() == 2 {
        let (ida, sa, ea) = direct_ends[0];
        let (idb, sb, eb) = direct_ends[1];
        let (rx, ry) = match (ea, eb) {
            ("first", "first") => (true, false),
            ("first", "last") => (true, true),
            ("last", "first") => (false, false),
            ("last", "last") => (false, true),
            _ => {
                let st = s.doc()?;
                let pa = st.doc.node(ida).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(ida))?;
                let pb = st.doc.node(idb).and_then(|n| n.path_data()).ok_or(EngineError::NoNode(idb))?.transformed(into_frame(&st.doc, ida, idb));
                let (fa, la) = pa.subpaths.get(sa).and_then(end_points).ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
                let (fb, lb) = pb.subpaths.get(sb).and_then(end_points).ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
                let mut best: Option<(bool, bool, f64)> = None;
                let cands = [
                    (la.distance(fb), false, false, (ea == "last" || ea == "both") && (eb == "first" || eb == "both")),
                    (la.distance(lb), false, true, (ea == "last" || ea == "both") && (eb == "last" || eb == "both")),
                    (fa.distance(fb), true, false, (ea == "first" || ea == "both") && (eb == "first" || eb == "both")),
                    (fa.distance(lb), true, true, (ea == "first" || ea == "both") && (eb == "last" || eb == "both")),
                ];
                for (dist, rx_c, ry_c, valid) in cands {
                    if valid && best.as_ref().is_none_or(|b| dist < b.2) {
                        best = Some((rx_c, ry_c, dist));
                    }
                }
                match best {
                    Some((rx, ry, _)) => (rx, ry),
                    None => (ea == "first", eb == "last"),
                }
            }
        };
        // With all four ends picked, no two of them are named.
        let named = direct_ends.iter().any(|(_, _, end)| *end != "both");
        join_edit(s, &[ida, idb], |d, sel| {
            sel.set([join_ends(d, (ida, sa), (idb, sb), (rx, ry), join_kind, named)?]);
            Ok(())
        })?;
        return ok();
    }

    let ids = selected_paths(s)?;
    if ids.is_empty() {
        return Err(EngineError::Other("select paths to join".into()));
    }
    let doc = &s.doc()?.doc;
    let open_subs: Vec<(NodeId, usize)> = ids.iter().flat_map(|&id| open_subpaths(doc, id)).collect();
    if open_subs.is_empty() {
        if ids.len() == 1 {
            return Err(EngineError::Other("path is already closed".into()));
        }
        return Err(EngineError::Other("select paths to join".into()));
    }
    join_open_subpaths(s, open_subs, ends, join_kind)
}

/// Every subpath of path `id` that Join can join, as `(node, subpath)` pairs.
fn open_subpaths(doc: &Document, id: NodeId) -> Vec<(NodeId, usize)> {
    let subpaths = doc.node(id).and_then(Node::path_data).map(|pd| pd.subpaths.as_slice());
    subpaths.unwrap_or_default().iter().enumerate().filter(|(_, sp)| joinable_subpath(sp)).map(|(si, _)| (id, si)).collect()
}

/// The open, nonempty subpath named by index on a path.
fn named_open_subpath(path: &PathData, id: NodeId, si: usize) -> Result<&SubPath> {
    path.subpaths
        .get(si)
        .filter(|sp| joinable_subpath(sp))
        .ok_or_else(|| EngineError::Other(format!("subpath {si} is not an open subpath of path {}", id.0)))
}

/// An error for `cmd` when one of the `paths` to join is listed twice.
fn different_paths(paths: &[NodeId], cmd: &str) -> Result<()> {
    if paths.iter().collect::<BTreeSet<_>>().len() == paths.len() { Ok(()) } else { Err(bad(cmd, "join two different paths")) }
}

/// The subpaths that `path.join {ids}` joins, `paths` being the paths the ids stand for: the two
/// that `subpaths` names (of one path, or one of each of two; the same one twice is that one alone),
/// else every open subpath. A path without an open subpath, and a named one that is not open, are errors.
fn subpaths_to_join(doc: &Document, paths: &[NodeId], subpaths: Option<(usize, usize)>) -> Result<Vec<(NodeId, usize)>> {
    const C: &str = "path.join";
    if paths.is_empty() {
        return Err(EngineError::Other("select paths to join".into()));
    }
    different_paths(paths, C)?;
    let Some((sa, sb)) = subpaths else {
        let mut open_subs = vec![];
        for &id in paths {
            let open = open_subpaths(doc, id);
            if open.is_empty() {
                let message = if paths.len() == 1 { "path is already closed" } else { "join needs open paths" };
                return Err(EngineError::Other(message.into()));
            }
            open_subs.extend(open);
        }
        return Ok(open_subs);
    };
    let named = match *paths {
        [id] if sa == sb => vec![(id, sa)],
        [id] => vec![(id, sa), (id, sb)],
        [a, b] => vec![(a, sa), (b, sb)],
        _ => return Err(bad(C, "`subpaths` applies to joining exactly two paths")),
    };
    for &(id, si) in &named {
        let path = doc.node(id).and_then(Node::path_data).ok_or(EngineError::NoNode(id))?;
        named_open_subpath(path, id, si)?;
    }
    Ok(named)
}

/// Whether [`keep_first`] left the first of the subpaths to join in its place or put another before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kept {
    First,
    Later,
}

impl Kept {
    /// The `ends` asked for of two subpaths, as [`join_two`] takes them, in the order the two have now.
    /// [`join_two`] puts the end to join last in the first subpath and first in the second one, so a
    /// subpath that changed places is reversed exactly when it was not before.
    fn of_ends(self, ends: Option<(bool, bool)>) -> Option<(bool, bool)> {
        match self {
            Self::First => ends,
            Self::Later => ends.map(|(rx, ry)| (!ry, !rx)),
        }
    }
}

/// Puts the subpath whose path the join has to keep before the others: a join keeps the first path and
/// removes the rest, and a clipping path has to stay in its group or layer
/// ([`Document::join_takes_clipping_path`]). `subs` keep their order otherwise, and `id` names the path of
/// one. Of two clipping paths, one inside the other, the path in the inner one is kept: it is in both.
/// Joining paths of two clipping paths, neither inside the other, is an error.
fn keep_first<T>(doc: &Document, subs: &mut [T], id: impl Fn(&T) -> NodeId, cmd: &str) -> Result<Kept> {
    let Some(mut kept) = subs.first().map(&id) else { return Ok(Kept::First) };
    let mut at = 0;
    for (i, sub) in subs.iter().enumerate() {
        if doc.join_takes_clipping_path(kept, id(sub)) {
            (at, kept) = (i, id(sub));
        }
    }
    if subs.iter().any(|sub| doc.join_takes_clipping_path(kept, id(sub))) {
        return Err(bad(cmd, "the paths to join are in different clipping paths"));
    }
    if let Some(moved) = subs.get_mut(..=at) {
        moved.rotate_right(1);
    }
    Ok(if at == 0 { Kept::First } else { Kept::Later })
}

/// Join the open subpaths `open_subs` as one undo step: close a single one, join two at the `ends`
/// asked for (as [`join_two`] takes them), else the nearest ends first until one is left.
fn join_open_subpaths(s: &mut Session, mut open_subs: Vec<(NodeId, usize)>, ends: Option<(bool, bool)>, join_kind: JoinKind) -> Result<Value> {
    if open_subs.len() > MAX_JOINED_SUBPATHS {
        return Err(bad("path.join", too_many_to_join()));
    }
    if ends.is_some() && open_subs.len() != 2 {
        return Err(bad("path.join", "`ends` applies to joining exactly two paths"));
    }
    if open_subs.len() == 1 {
        let (id, si) = open_subs[0];
        join_edit(s, &[id], |d, sel| {
            close_subpath_in_node(d, id, si, join_kind)?;
            sel.set([compound_or_self(d, id)]);
            Ok(())
        })?;
        return ok();
    }
    let ends = keep_first(&s.doc()?.doc, &mut open_subs, |sub| sub.0, "path.join")?.of_ends(ends);
    if let Some((rx, ry)) = ends {
        let (a, b) = (open_subs[0], open_subs[1]);
        join_edit(s, &[a.0, b.0], |d, sel| {
            sel.set([join_pair(d, a, b, (rx, ry), join_kind)?]);
            Ok(())
        })?;
        return ok();
    }

    let joined: Vec<NodeId> = open_subs.iter().map(|(id, _)| *id).collect();
    join_edit(s, &joined, |d, sel| {
        let top = join_nearest(d, open_subs, join_kind)?;
        sel.set([top]);
        Ok(())
    })?;
    ok()
}

/// Join open subpaths, always the two whose ends lie nearest each other, until one is left, and
/// close that one when its own ends lie on one another. `open_subs` lists `(node, subpath)` pairs.
/// Returns the node holding the result (or its compound).
fn join_nearest(d: &mut Document, mut open_subs: Vec<(NodeId, usize)>, join_kind: JoinKind) -> Result<NodeId> {
    let err = || EngineError::Other("join needs open paths".into());
    let ends_of = |d: &Document, (id, si): (NodeId, usize)| {
        let path = d.node(id).and_then(Node::path_data).ok_or(EngineError::NoNode(id))?;
        path.subpaths.get(si).and_then(end_points).ok_or_else(err)
    };
    let ends = open_subs.iter().map(|&at| ends_of(d, at)).collect::<Result<Vec<_>>>()?;
    let mut nearest = NearestEnds::new(ends);
    let (kind, adjust) = join_kind.adjusted_later();
    let mut points: Vec<JoinPoints> = open_subs.iter().map(|&at| JoinPoints::new(d, at)).collect();
    for _ in 1..open_subs.len() {
        let (i, pair) = nearest.pair().ok_or_else(err)?;
        let ((ida, sa), (idb, sb)) = (open_subs[i], open_subs[pair.other]);
        if ida == idb {
            join_subpaths_in_node(d, ida, (sa, sb), pair.reverse, kind)?;
        } else {
            // `join_two` removes `b` only when `sb` was its last subpath; otherwise `b` keeps its
            // other subpaths.
            join_two(d, ida, idb, (sa, sb), pair.reverse, kind)?;
        }
        // Subpath `sb` is gone and `sa` took the merged result; later subpaths shift down.
        for item in &mut open_subs {
            if item.0 == idb && item.1 > sb {
                item.1 -= 1;
            }
        }
        nearest.merge(i, pair.other, ends_of(d, open_subs[i])?);
        let other = std::mem::take(&mut points[pair.other]);
        points[i].join(other, pair.reverse, JoinPoints::count(d, open_subs[i]));
    }
    // The earlier of two subpaths takes the merged result, so the first one is left.
    let (first, si) = open_subs.first().copied().ok_or_else(err)?;
    finish_joins(d, (first, si), points.into_iter().next().unwrap_or_default(), (kind, adjust))?;
    Ok(compound_or_self(d, first))
}

/// The subpath nearest to another one, by the distance between an end of each.
#[derive(Clone, Copy)]
struct NearestPair {
    /// The place of the other subpath in the list.
    other: usize,
    /// How to orient the two, as [`join_two`] takes it.
    reverse: (bool, bool),
    distance: f64,
}

/// The ends of the open subpaths [`join_nearest`] joins, and for each the nearest one after it. A
/// merge searches again only for the merged subpath and for those whose nearest one it moved farther
/// away, so joining `n` subpaths compares about `n` squared pairs.
struct NearestEnds {
    /// First and last point of each subpath, `None` once it is merged into an earlier one.
    ends: Vec<Option<(Point, Point)>>,
    /// The nearest later subpath of each, the first of several at the same distance.
    nearest: Vec<Option<NearestPair>>,
}

impl NearestEnds {
    fn new(ends: Vec<(Point, Point)>) -> Self {
        let ends: Vec<_> = ends.into_iter().map(Some).collect();
        let nearest = (0..ends.len()).map(|i| nearest_later(&ends, i)).collect();
        Self { ends, nearest }
    }

    /// The nearest two subpaths, the first two of several at the same distance.
    fn pair(&self) -> Option<(usize, NearestPair)> {
        let pairs = self.nearest.iter().enumerate().filter_map(|(i, pair)| Some((i, (*pair)?)));
        pairs.min_by(|(_, a), (_, b)| a.distance.total_cmp(&b.distance))
    }

    /// Subpath `j` was merged into the earlier subpath `i`, which now has the ends `merged`.
    fn merge(&mut self, i: usize, j: usize, merged: (Point, Point)) {
        self.ends[i] = Some(merged);
        self.ends[j] = None;
        self.nearest[j] = None;
        for k in 0..j {
            let Some(pair) = self.nearest[k] else { continue };
            // No other subpath is nearer to `k` than `pair` is, so a merged one that is as near needs no search.
            if k < i
                && let Some(from) = self.ends[k]
            {
                let (distance, reverse) = nearest_orientation(from, merged);
                if distance < pair.distance || (distance <= pair.distance && i <= pair.other) {
                    self.nearest[k] = Some(NearestPair { other: i, reverse, distance });
                    continue;
                }
            }
            if k == i || pair.other == i || pair.other == j {
                self.nearest[k] = nearest_later(&self.ends, k);
            }
        }
    }
}

/// The subpath after `i` whose ends lie nearest those of `i`.
fn nearest_later(ends: &[Option<(Point, Point)>], i: usize) -> Option<NearestPair> {
    let from = (*ends.get(i)?)?;
    let later = ends.iter().enumerate().skip(i + 1).filter_map(|(other, to)| {
        let (distance, reverse) = nearest_orientation(from, (*to)?);
        Some(NearestPair { other, reverse, distance })
    });
    later.min_by(|a, b| a.distance.total_cmp(&b.distance))
}

/// From where path `b` is stored to where path `a` would store it for the canvas to show it at the
/// same place: the identity unless a blend turns one of them and not the other alike.
fn into_frame(doc: &Document, a: NodeId, b: NodeId) -> Affine {
    let m = if a == b { Affine::IDENTITY } else { drawn_transform(doc, a).inverse() * drawn_transform(doc, b) };
    let same = m.as_coeffs().iter().zip(Affine::IDENTITY.as_coeffs()).all(|(c, i)| (c - i).abs() < 1e-9);
    if same || !m.is_finite() { Affine::IDENTITY } else { m }
}

/// [`join_step`] of Join.
fn join_edit(s: &mut Session, ids: &[NodeId], f: impl FnOnce(&mut Document, &mut Selection) -> Result<()>) -> Result<()> {
    join_step(s, "Join", ids, f)
}

/// The undo step `label` of a join of the paths `ids`. `f` sees them all as the first one is stored,
/// so their ends meet where the canvas shows them when a blend turns some of them. A path left over
/// goes back to where it is stored, and the turned keys keep their placement ([`holding`]).
pub(super) fn join_step(s: &mut Session, label: &str, ids: &[NodeId], f: impl FnOnce(&mut Document, &mut Selection) -> Result<()>) -> Result<()> {
    let doc = &s.doc()?.doc;
    let mut seen = BTreeSet::new();
    let turned: Vec<(NodeId, Affine)> = match ids.split_first() {
        Some((first, rest)) => {
            rest.iter().filter(|id| seen.insert(**id)).map(|id| (*id, into_frame(doc, *first, *id))).filter(|(_, m)| *m != Affine::IDENTITY).collect()
        }
        None => vec![],
    };
    holding(s, ids.iter().copied(), |s| {
        s.edit(label, |d, sel| {
            for (id, m) in &turned {
                path_mut(d, *id)?.transform(*m);
            }
            f(d, sel)?;
            for (id, m) in &turned {
                if d.node(*id).is_some() {
                    path_mut(d, *id)?.transform(m.inverse());
                }
            }
            Ok(())
        })
    })
}

/// Remove path `id`, whose last subpath was joined to another path, and its compound path when `id` was
/// the only member.
pub(super) fn remove_joined(d: &mut Document, id: NodeId) -> Result<()> {
    let holder = compound_or_self(d, id);
    d.remove(id)?;
    if holder != id && d.node(holder).and_then(Node::children).is_some_and(|members| members.is_empty()) {
        d.remove(holder)?;
    }
    Ok(())
}

/// Join path `b` into path `a` along the specified subpaths and orientations.
fn join_two(d: &mut Document, a: NodeId, b: NodeId, (sa, sb): (usize, usize), (rx, ry): (bool, bool), join_kind: JoinKind) -> Result<()> {
    let pb = d.node(b).and_then(|n| n.path_data()).cloned().ok_or(EngineError::NoNode(b))?;
    let pa = path_mut(d, a)?;
    let mut x = pa.subpaths.get(sa).cloned().ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
    let mut y = pb.subpaths.get(sb).cloned().ok_or_else(|| EngineError::Other("join needs open paths".into()))?;
    if x.closed || y.closed || x.anchors.is_empty() || y.anchors.is_empty() {
        return Err(EngineError::Other("join needs open paths".into()));
    }
    if rx {
        x.reverse();
    }
    if ry {
        y.reverse();
    }
    let junction = x.anchors.len().saturating_sub(1);
    if let (Some(xe), Some(ys)) = (x.anchors.last().map(|a| a.p), y.anchors.first().map(|a| a.p))
        && xe.distance(ys) < 1e-6
    {
        let first = y.anchors.remove(0);
        if let Some(l) = x.anchors.last_mut() {
            l.h_out = first.h_out;
            join_kind.classify(l);
        }
    }
    x.anchors.extend(y.anchors);
    if let JoinKind::Adjust(smooth) = join_kind {
        join_point(&mut x, junction, smooth);
    }
    if let Some(sub) = pa.subpaths.get_mut(sa) {
        *sub = x;
    }
    if pb.subpaths.len() <= 1 {
        remove_joined(d, b)?;
    } else {
        let pb_mut = path_mut(d, b)?;
        if sb < pb_mut.subpaths.len() {
            pb_mut.subpaths.remove(sb);
        }
    }
    Ok(())
}

/// Join subpath `sa` of path `a` and subpath `sb` of path `b` oriented as [`join_two`] takes them
/// (one subpath: close it). Returns what to select: the joined path, or its compound path.
pub(super) fn join_pair(
    d: &mut Document,
    (a, sa): (NodeId, usize),
    (b, sb): (NodeId, usize),
    r: (bool, bool),
    join_kind: JoinKind,
) -> Result<NodeId> {
    if a == b {
        join_subpaths_in_node(d, a, (sa, sb), r, join_kind)?;
    } else {
        join_two(d, a, b, (sa, sb), r, join_kind)?;
    }
    Ok(compound_or_self(d, a))
}

/// [`join_pair`], which also closes the joined path when its other two ends lie on one another,
/// unless the ends to join were `named`: then only those are joined.
fn join_ends(
    d: &mut Document,
    (a, sa): (NodeId, usize),
    (b, sb): (NodeId, usize),
    r: (bool, bool),
    join_kind: JoinKind,
    named: bool,
) -> Result<NodeId> {
    // Named ends, or one subpath's own two, leave a single joined anchor.
    if named || (a, sa) == (b, sb) {
        return join_pair(d, (a, sa), (b, sb), r, join_kind);
    }
    let (kind, adjust) = join_kind.adjusted_later();
    let (mut points, other) = (JoinPoints::new(d, (a, sa)), JoinPoints::new(d, (b, sb)));
    let joined = join_pair(d, (a, sa), (b, sb), r, kind)?;
    // In one path, the subpath `sb` is gone, and a later `sa` moved down by one.
    let si = if a == b && sa > sb { sa - 1 } else { sa };
    points.join(other, r, JoinPoints::count(d, (a, si)));
    finish_joins(d, (a, si), points, (kind, adjust))?;
    Ok(joined)
}

/// An end of an open subpath of an editable path (not a guide) at `at`: the path, the subpath and
/// whether the end is the subpath's first anchor. In isolation mode (`scope`), only a path inside
/// the isolated node counts. A path that a blend draws elsewhere or turned is passed over, also where
/// its end is drawn at `at`: what is added to it would be drawn turned too. Among several, one in or
/// inside the selection `selected` comes first, then the last in paint order.
pub(super) fn open_end_at(d: &Document, scope: Option<NodeId>, selected: &[NodeId], at: Point) -> Option<(NodeId, usize, bool)> {
    let editable = d.editable();
    let mut found: Option<((NodeId, usize, bool), bool)> = None;
    d.walk(|n| {
        let NodeKind::Path { path, guide: false, .. } = &n.kind else { return };
        if !editable(n.id) {
            return;
        }
        let chain = d.ancestry(n.id).unwrap_or_default();
        if scope.is_some_and(|s| !chain.contains(&s)) {
            return;
        }
        let chosen = chain.iter().any(|id| selected.contains(id));
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed) {
            let Some((first, last)) = end_points(sp) else { continue };
            let end = if last.distance(at) < 1e-6 {
                false
            } else if first.distance(at) < 1e-6 {
                true
            } else {
                continue;
            };
            if found.is_none_or(|(_, was)| chosen || !was) && drawn_as_stored(d, n.id) {
                found = Some(((n.id, si, end), chosen));
            }
        }
    });
    found.map(|(end, _)| end)
}

/// Whether `end`, given as [`open_end_at`] gives one, is an end that it could find at `at`: of an open
/// subpath of an editable path that is not a guide, is drawn where it is stored and, in isolation mode
/// (`scope`), is inside the isolated node.
pub(super) fn is_open_end_at(d: &Document, scope: Option<NodeId>, (id, si, at_first): (NodeId, usize, bool), at: Point) -> bool {
    let Some(NodeKind::Path { path, guide: false, .. }) = d.node(id).map(|n| &n.kind) else { return false };
    let ends = path.subpaths.get(si).filter(|sp| !sp.closed).and_then(end_points);
    ends.is_some_and(|(first, last)| if at_first { first } else { last }.distance(at) < 1e-6)
        && d.is_editable(id)
        && scope.is_none_or(|s| d.ancestry(id).unwrap_or_default().contains(&s))
        && drawn_as_stored(d, id)
}

/// `sp`, an open subpath whose end (its first anchor when `at_first`) lies on an end of `arc`
/// (its first anchor when `arc_at_start`), with `arc` added there: one subpath running the way
/// `sp` runs. The anchor where they meet is `sp`'s, with its handle on the arc's side taken from
/// the arc; it is smooth when its two handles then lie on one line, and a corner otherwise.
fn splice(sp: &SubPath, at_first: bool, arc: &SubPath, arc_at_start: bool) -> SubPath {
    let mut arc = arc.clone();
    if arc_at_start == at_first {
        arc.reverse();
    }
    let mut out = sp.clone();
    if at_first {
        let meet = arc.anchors.pop();
        if let (Some(meet), Some(first)) = (meet, out.anchors.first_mut()) {
            *first = Anchor::with_handles(first.p, meet.h_in, first.h_out);
        }
        arc.anchors.extend(out.anchors);
        out.anchors = arc.anchors;
    } else {
        if !arc.anchors.is_empty() {
            let meet = arc.anchors.remove(0);
            if let Some(last) = out.anchors.last_mut() {
                *last = Anchor::with_handles(last.p, last.h_in, meet.h_out);
            }
        }
        out.anchors.extend(arc.anchors);
    }
    out
}

/// Joins an arc to one or both open path ends. It joins at `start` first when given, keeping that
/// path's direction and appearance. Joining the other end of the same subpath closes it. Each
/// merged anchor takes its kind from its handles. Returns the joined path or its compound path.
pub(super) fn join_arc(d: &mut Document, arc: &SubPath, start: Option<(NodeId, usize, bool)>, end: Option<(NodeId, usize, bool)>) -> Result<NodeId> {
    let err = || EngineError::Other("join needs open paths".into());
    let ((id, si, at_first), arc_at_start, rest) = match (start, end) {
        (Some(s), e) => (s, true, e),
        (None, Some(e)) => (e, false, None),
        (None, None) => return Err(err()),
    };
    let path = path_mut(d, id)?;
    let sp = path.subpaths.get_mut(si).filter(|sp| !sp.closed && !sp.anchors.is_empty()).ok_or_else(err)?;
    *sp = splice(sp, at_first, arc, arc_at_start);
    match rest {
        // The arc's far end is the first anchor of the joined subpath when it was added before it.
        Some((other, osi, other_first)) => join_pair(d, (id, si), (other, osi), (at_first, !other_first), JoinKind::FromHandles),
        None => Ok(compound_or_self(d, id)),
    }
}

pub(super) type AnchorTargets = Vec<(NodeId, Vec<(usize, usize)>)>;

pub(super) fn anchor_targets(s: &Session) -> Result<AnchorTargets> {
    let st = s.doc()?;
    let mut out = vec![];
    for id in &st.selection.objects {
        let Some(pd) = st.doc.node(*id).and_then(|n| n.path_data()) else { continue };
        let v: Vec<(usize, usize)> = match st.selection.anchors.get(id) {
            Some(set) => set.iter().copied().collect(),
            None => pd.anchors().map(|(s, a, _)| (s, a)).collect(),
        };
        out.push((*id, v));
    }
    Ok(out)
}

/// Average: the selected anchors, or every anchor of the paths selected whole, move to the average
/// of the places the canvas draws them at. A turned blend key keeps its placement ([`holding`]).
fn average(s: &mut Session, p: &Value) -> Result<Value> {
    let axis = if super::is_reading_saved_step() {
        str_param(p, "axis")
    } else {
        super::object::choice(p, "path.average", "axis", &["horizontal", "vertical", "both"])?
    }
    .unwrap_or("both");
    let st = s.doc()?;
    let t: AnchorTargets = if st.selection.anchors.is_empty() {
        let editable = st.doc.editable();
        paths_in(&st.doc, &st.selection.objects)
            .into_iter()
            .filter(|id| editable(*id))
            .filter_map(|id| {
                let pd = st.doc.node(id)?.path_data()?;
                Some((id, pd.anchors().map(|(s, a, _)| (s, a)).collect()))
            })
            .collect()
    } else {
        anchor_targets(s)?
    };
    let paths = placed_anchors(&st.doc, &t);
    let points = || paths.iter().flat_map(|path| path.points.iter().map(|(_, q)| *q));
    let Some(first) = points().next() else {
        return ok();
    };
    let count = paths.iter().map(|path| path.points.len()).sum::<usize>() as f64;
    let c = Point::new(points().map(|p| p.x).sum::<f64>() / count, points().map(|p| p.y).sum::<f64>() / count);
    let offset = |q: Point| match axis {
        "horizontal" => Vec2::new(0.0, c.y - q.y),
        "vertical" => Vec2::new(c.x - q.x, 0.0),
        _ => c - q,
    };
    // Anchors that already agree along the axis change nothing. They are compared with each other,
    // since the sum that gives the average can round away from a shared coordinate.
    let same_x = points().all(|q| (q.x - first.x).abs() <= 1e-9);
    let same_y = points().all(|q| (q.y - first.y).abs() <= 1e-9);
    let agree = match axis {
        "horizontal" => same_y,
        "vertical" => same_x,
        _ => same_x && same_y,
    };
    if agree {
        return ok();
    }
    holding(s, paths.iter().map(|path| path.id), |s| {
        s.edit("Average", |d, _| {
            for PlacedAnchors { id, m, points } in &paths {
                let path = path_mut(d, *id)?;
                for &((si, ai), q) in points {
                    if let Some(a) = path.anchor_mut(si, ai) {
                        a.translate(stored_move(*m, offset(q)));
                    }
                }
            }
            Ok(())
        })
    })?;
    ok()
}

/// An open path end: (path, subpath, anchor).
type End = (NodeId, usize, usize);

/// Average & Join: the two ends Average moves to their midpoint, joined there as Join joins them.
fn average_join(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.averageJoin";
    let smooth = match str_param(p, "to") {
        Some("smooth") => true,
        Some("corner") => false,
        _ => return Err(bad(C, "`to` must be \"corner\" or \"smooth\"")),
    };
    let ends = average_join_ends(s, p, C)?;
    let (mut ends, named) = ends.ok_or_else(|| bad(C, "select two open path ends, or two open paths, to average and join"))?;
    keep_first(&s.doc()?.doc, &mut ends, |end| end.0, C)?;
    let [a, b] = ends;
    // The first end must come last in its subpath, the second first (as `ends` takes them in Join).
    let r = (a.2 == 0, b.2 != 0);
    join_step(s, "Average & Join", &[a.0, b.0], |d, sel| {
        let point = |(id, si, ai): End| d.node(id)?.path_data()?.subpaths.get(si)?.anchors.get(ai).map(|a| a.p);
        let (Some(pa), Some(pb)) = (point(a), point(b)) else { return Err(bad(C, "join needs open paths")) };
        let mid = pa.midpoint(pb);
        for (id, si, ai) in [a, b] {
            if let Some(anchor) = path_mut(d, id)?.anchor_mut(si, ai) {
                anchor.translate(mid - anchor.p);
            }
        }
        sel.set([join_ends(d, (a.0, a.1), (b.0, b.1), r, JoinKind::Adjust(smooth), named)?]);
        Ok(())
    })?;
    ok()
}

/// The paths that the `ids` of Average & Join stand for, a compound path standing for its open members.
/// As in Join, a path listed twice is an error, and so is a path without an open subpath listed with
/// others. One listed alone is left for [`average_join`] to refuse, as it refuses the selection of it.
fn average_join_paths(doc: &Document, ids: &[NodeId], c: &str) -> Result<Vec<NodeId>> {
    let mut paths = vec![];
    for &id in ids {
        let node = doc.node(id).ok_or_else(|| bad(c, format!("{} isn't a path", id.0)))?;
        match &node.kind {
            NodeKind::Path { .. } => paths.push(id),
            NodeKind::Compound { .. } => {
                let members = open_members(node);
                if members.is_empty() && ids.len() > 1 {
                    return Err(bad(c, "join needs open paths"));
                }
                paths.extend(members);
            }
            _ => return Err(bad(c, format!("{} isn't a path", id.0))),
        }
    }
    different_paths(&paths, c)?;
    let is_open = |id: NodeId| doc.node(id).and_then(Node::path_data).is_some_and(|path| path.subpaths.iter().any(joinable_subpath));
    if paths.len() > 1 && !paths.iter().all(|&id| is_open(id)) {
        return Err(bad(c, "join needs open paths"));
    }
    Ok(paths)
}

/// The two ends Average & Join brings together, and whether they were direct-selected: the two
/// direct-selected anchors when they are open path ends; else, of the paths in `ids`
/// ([`average_join_paths`]) or the selected ones, whose closed paths are skipped, the nearest ends of
/// their two open subpaths, or both ends of their one. `None` when there are no such two ends, or when
/// they are the two ends of a line, which the midpoint would collapse.
fn average_join_ends(s: &Session, p: &Value, c: &str) -> Result<Option<([End; 2], bool)>> {
    let st = s.doc()?;
    let doc = &st.doc;
    let subpath = |id: NodeId, si: usize| doc.node(id)?.path_data()?.subpaths.get(si).filter(|sp| !sp.closed && !sp.anchors.is_empty());
    let last = |sp: &SubPath| sp.anchors.len().saturating_sub(1);
    let ids = ids_param(p, "ids", c)?;
    let named = ids.is_none() && !st.selection.anchors.is_empty();
    let ends = if named {
        let picked: Vec<End> = st.selection.anchors.iter().flat_map(|(&id, set)| set.iter().map(move |&(si, ai)| (id, si, ai))).collect();
        match picked.as_slice() {
            &[a, b] if [a, b].iter().all(|&(id, si, ai)| subpath(id, si).is_some_and(|sp| ai == 0 || ai == last(sp))) => [a, b],
            _ => return Ok(None),
        }
    } else {
        let paths = match ids {
            None => selected_paths(s)?,
            Some(ids) => average_join_paths(doc, &ids, c)?,
        };
        let open: Vec<(NodeId, usize, &SubPath)> = paths
            .iter()
            .filter_map(|&id| Some((id, doc.node(id)?.path_data()?)))
            .flat_map(|(id, pd)| {
                pd.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed && !sp.anchors.is_empty()).map(move |(si, sp)| (id, si, sp))
            })
            .collect();
        match *open.as_slice() {
            [(id, si, sp)] => [(id, si, 0), (id, si, last(sp))],
            [(ia, sa, x), (ib, sb, y)] => {
                let m = into_frame(doc, ia, ib);
                // `nearest_ends` compares only the ends, so only they are taken into the frame of `x`.
                let ends_of_y = [y.anchors.first(), y.anchors.last()].into_iter().flatten().map(|a| a.transform(m)).collect();
                let y_there = SubPath { anchors: ends_of_y, closed: y.closed };
                let Some((rx, ry)) = nearest_ends(x, &y_there) else { return Ok(None) };
                [(ia, sa, if rx { 0 } else { last(x) }), (ib, sb, if ry { last(y) } else { 0 })]
            }
            _ => return Ok(None),
        }
    };
    // A subpath's two ends: it needs an anchor between them to close around.
    let [a, b] = ends;
    let line = (a.0, a.1) == (b.0, b.1) && subpath(a.0, a.1).is_none_or(|sp| sp.anchors.len() <= 2);
    Ok((!line).then_some((ends, named)))
}

fn convert_anchors(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.convertAnchors";
    let smooth = match str_param(p, "to") {
        Some("smooth") => true,
        Some("corner") => false,
        _ => return Err(bad(C, "`to` must be \"corner\" or \"smooth\"")),
    };
    let t = anchor_targets(s)?;
    // A selected blend converts every point of its spine, as a path selected whole does.
    let st = s.doc()?;
    let blends: Vec<NodeId> =
        st.selection.objects.iter().copied().filter(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }))).collect();
    if t.is_empty() && blends.is_empty() {
        return Err(bad(C, "select paths or anchor points"));
    }
    // Without its handles a path or a blend's spine can have other bounds: a turned blend key that
    // holds it keeps its placement.
    let edited: Vec<NodeId> = t.iter().map(|(id, _)| *id).chain(blends.iter().copied()).collect();
    holding(s, edited, |s| convert_points(s, &t, &blends, smooth))?;
    ok()
}

/// The undo step of [`convert_anchors`]: the anchors `targets`, and every point of the spines of
/// `blends`, become smooth points with `smooth` and corners without.
fn convert_points(s: &mut Session, targets: &AnchorTargets, blends: &[NodeId], smooth: bool) -> Result<()> {
    s.edit("Convert Anchor Points", |d, _| {
        for (id, v) in targets {
            // Every point is worked out from the path as it was, so the order does not matter.
            let changed: Vec<(usize, usize, Anchor)> = d.node(*id).and_then(Node::path_data).map_or_else(Vec::new, |path| {
                let to = |&(si, ai): &(usize, usize)| {
                    let sp = path.subpaths.get(si)?;
                    converted_point(sp, ai, smooth).filter(|to| sp.anchors.get(ai) != Some(to)).map(|to| (si, ai, to))
                };
                v.iter().filter_map(to).collect()
            });
            // A live shape whose points all stay as they are stays live.
            if changed.is_empty() {
                continue;
            }
            let path = path_mut(d, *id)?;
            for (si, ai, to) in changed {
                if let Some(a) = path.subpaths.get_mut(si).and_then(|sp| sp.anchors.get_mut(ai)) {
                    *a = to;
                }
            }
        }
        let convert = |sp: &mut SubPath| {
            let before = sp.clone();
            for (ai, a) in sp.anchors.iter_mut().enumerate() {
                if let Some(to) = converted_point(&before, ai, smooth) {
                    *a = to;
                }
            }
        };
        for id in blends {
            let Some(NodeKind::Blend { children, spec }) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            // A spine from Replace Spine keeps its points and its keys spread along it: only the
            // handles change, and the keys are not pinned to points.
            if vectorcraft_doc::live::blend_spine(children, spec).is_some_and(|(_, anchors)| anchors.is_none()) {
                if let Some(sp) = spec.spine.as_mut().and_then(|p| p.subpaths.first_mut()) {
                    convert(sp);
                }
                continue;
            }
            let Some((mut path, anchors)) = vectorcraft_doc::live::pin_spine(children, spec) else { continue };
            let pinned = path.clone();
            let Some(sp) = path.subpaths.first_mut() else { continue };
            convert(sp);
            // A spine the conversion leaves as it was stays as the blend has it.
            if path != pinned {
                spec.key_anchors = anchors.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect();
                spec.spine = Some(path);
            }
        }
        Ok(())
    })
}

/// Delete direct-selected anchors or segments and whole selected objects in one edit.
/// Leave surviving pieces selected, splitting ordinary contours into independent sibling objects.
/// `p.guides: true` also removes the selected ruler guides in that edit; otherwise guides remain.
/// Layers are retained, and an object removed with a selected ancestor is not removed twice.
/// Returns JSON `null` on success; selection is replaced by the surviving object IDs.
pub(crate) fn delete_anchors(s: &mut Session, p: &Value) -> Result<Value> {
    delete_anchors_joined(s, p, false, &[])
}

/// [`delete_anchors`], and with `keep_joined` (General › Delete Removes Anchor Points and Keeps
/// Paths Joined) a path with direct-selected anchors and no selected segment loses those anchors
/// as Remove Anchor Points takes them, without opening it, and stays selected with the next
/// anchor along (the one before at an open subpath's end), so the next Delete goes on along the
/// path. When no subpath it changed keeps two anchors, the path stays selected whole, as Remove
/// Anchor Points leaves it. Paths with a selected segment are cut there, as without `keep_joined`
/// (their selected anchors stay in the path), and objects selected whole are deleted, in the same undo step.
/// The gradient meshes and envelopes `picks` names lose those points and stay selected.
pub(crate) fn delete_anchors_joined(s: &mut Session, p: &Value, keep_joined: bool, picks: &[super::edit::PointPicks]) -> Result<Value> {
    delete_path_parts(s, p, keep_joined, &BTreeSet::new(), picks)
}

fn edit_segment(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.editSegment";
    let id = super::checked_id(s, p.get("id").unwrap_or(&Value::Null), C)?;
    let si = index_opt(p, "subpath", C)?.unwrap_or(0);
    let seg = index_opt(p, "segment", C)?.ok_or_else(|| bad(C, "missing segment"))?;
    if !s.doc()?.doc.is_editable(id) {
        return Err(bad(C, "the path is locked or hidden"));
    }
    let mut targets = BTreeSet::from([(id, si, seg)]);
    targets.extend(super::draw2::listed_segments(s, p, C)?.into_iter().map(|(id, si, seg, _)| (id, si, seg)));
    let doc = &s.doc()?.doc;
    let mut curved = vec![];
    for &(id, si, seg) in &targets {
        let sp = doc
            .node(id)
            .filter(|node| matches!(node.kind, NodeKind::Path { .. }))
            .and_then(|node| node.path_data())
            .and_then(|path| path.subpaths.get(si))
            .filter(|sp| seg < sp.segment_count())
            .ok_or_else(|| bad(C, "no such segment"))?;
        if !sp.segment_is_line(seg) {
            curved.push((id, si, seg, (seg + 1) % sp.anchors.len()));
        }
    }
    match str_param(p, "operation") {
        Some("delete") => delete_path_parts(s, &json!({}), false, &targets, &[]),
        Some("straighten") => {
            if curved.is_empty() {
                return ok();
            }
            let ids: BTreeSet<NodeId> = curved.iter().map(|(id, ..)| *id).collect();
            holding(s, ids, |s| {
                s.edit("Straighten Segment", |doc, _| {
                    for (id, si, seg, next) in curved {
                        let sp = &mut path_mut(doc, id)?.subpaths[si];
                        sp.anchors[seg].h_out = sp.anchors[seg].p;
                        sp.anchors[next].h_in = sp.anchors[next].p;
                    }
                    Ok(())
                })
            })?;
            ok()
        }
        _ => Err(bad(C, "operation must be delete or straighten")),
    }
}

/// [`remove_path_parts`], with the rest of a path or an envelope's outline in a turned blend key
/// left where it is drawn.
fn delete_path_parts(
    s: &mut Session,
    p: &Value,
    keep_joined: bool,
    targets: &BTreeSet<(NodeId, usize, usize)>,
    picks: &[super::edit::PointPicks],
) -> Result<Value> {
    let ids: Vec<NodeId> = if targets.is_empty() {
        s.doc()?.selection.anchors.keys().copied().chain(picks.iter().map(|(id, _)| *id)).collect()
    } else {
        targets.iter().map(|(id, ..)| *id).collect()
    };
    holding(s, ids, |s| remove_path_parts(s, p, keep_joined, targets, picks))
}

/// Deletes the segments `targets` of paths, else the selected anchors, segments and whole objects,
/// with the points `picks` names of gradient meshes and envelopes.
fn remove_path_parts(
    s: &mut Session,
    p: &Value,
    keep_joined: bool,
    targets: &BTreeSet<(NodeId, usize, usize)>,
    picks: &[super::edit::PointPicks],
) -> Result<Value> {
    // `guides: true` (Cut, #3226): the selected ruler guides go in the same undo step.
    let with_guides = switch_or(p, "guides", false, "path.deleteAnchors")?;
    let keep_empty = switch_or(p, "keepEmpty", false, "path.deleteAnchors")?;
    let st = s.doc()?;
    // Every anchor selected stores the path as an object, with no `anchors` entry. A marquee that
    // also catches part of another path must still delete those whole objects.
    let (sel, segments, whole) = if targets.is_empty() {
        (st.selection.anchors.clone(), st.selection.segments.clone(), st.selection.whole())
    } else {
        let mut segments: BTreeMap<NodeId, BTreeSet<SegmentRef>> = BTreeMap::new();
        for &(id, si, seg) in targets {
            segments.entry(id).or_default().insert((si, seg));
        }
        (segments.keys().map(|id| (*id, BTreeSet::new())).collect(), segments, Vec::new())
    };
    s.edit(if targets.is_empty() { "Clear" } else { "Delete Segment" }, |d, selection| {
        if with_guides {
            let gone = selection.guides.clone();
            d.retain_guides(selection, |g| !g.id.is_some_and(|id| gone.contains(&id)));
        }
        // The label of a smart connector that is deleted goes with it. The pieces another path is left in are
        // new objects, so the labels are not left for the edit to tell what replaced their connector.
        let mut labels = Vec::new();
        d.walk(|node| labels.extend(node.extras().connector_label.map(|label| (node.id, label.connector))));
        labels.retain(|(_, connector)| d.node(*connector).is_some());
        super::edit::remove_point_picks(d, picks)?;
        let reshaped = |id: NodeId| picks.iter().any(|(o, _)| *o == id);
        let targets: BTreeSet<NodeId> = whole.into_iter().filter(|id| !reshaped(*id) && d.node(*id).is_some_and(|n| !n.is_layer())).collect();
        let whole_ids: Vec<NodeId> = targets
            .iter()
            .copied()
            .filter(|id| !d.ancestry(*id).unwrap_or_default().iter().rev().skip(1).any(|ancestor| targets.contains(ancestor)))
            .collect();
        let clipped = super::edit::clipped_ancestors(d, whole_ids.iter().chain(sel.keys()).chain(segments.keys()).copied());
        // The compound paths that hold a deleted object; one left with no members goes too, unless `keepEmpty`.
        let compounds: BTreeSet<NodeId> = if keep_empty {
            BTreeSet::new()
        } else {
            whole_ids
                .iter()
                .chain(sel.keys())
                .filter_map(|id| d.parent_of(*id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))))
                .collect()
        };
        if !whole_ids.is_empty() {
            d.remove_many(&whole_ids)?;
        }
        let mut survivors = vec![];
        let mut following = vec![];
        let remaining: Vec<NodeId> = sel.keys().copied().filter(|id| d.node(*id).is_some()).collect();
        let mut emptied = Beside::replacing(d, &remaining);
        for (id, set) in &sel {
            // The path went with a fully selected group around it.
            if d.node(*id).is_none() {
                continue;
            }
            if keep_joined && !set.is_empty() && !segments.contains_key(id) && d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })) {
                let anchors: Vec<(usize, usize)> = set.iter().copied().collect();
                if let Some(next) = super::draw2::remove_anchors_following(d, selection, &mut emptied, *id, anchors, false)? {
                    survivors.push(*id);
                    following.push((*id, next));
                }
                continue;
            }
            let original = deletion_source(d, *id)?;
            let subpaths: Vec<SubPath> = {
                let path = path_mut(d, *id)?;
                let subpaths = std::mem::take(&mut path.subpaths);
                if let Some(refs) = segments.get(id) {
                    // A segment pick cuts its connection, keeping every neighboring cubic.
                    subpaths
                        .into_iter()
                        .enumerate()
                        .flat_map(|(si, sp)| {
                            let cuts = subpath_refs(refs, si).collect();
                            without_segments(sp, &cuts)
                        })
                        .collect()
                } else {
                    // Remove every selected anchor against the original indexes, keeping surviving
                    // stretches separate rather than joining across deleted anchors.
                    subpaths
                        .into_iter()
                        .enumerate()
                        .flat_map(|(si, sp)| {
                            let gone = subpath_refs(set, si).collect();
                            without_anchors(sp, &gone)
                        })
                        .collect()
                }
            };
            if subpaths.is_empty() {
                emptied.put(d, *id, vec![])?;
            } else {
                // Every remaining piece is selected whole, so the next Delete removes them.
                survivors.extend(replace_deleted_pieces(d, &mut emptied, original, subpaths)?);
            }
        }
        emptied.finish(d)?;
        // A compound path left empty by an inner one that went is checked again after it.
        let mut compounds = compounds;
        while let Some(p) = compounds.pop_first() {
            if d.node(p).is_some_and(|n| n.children().is_some_and(|c| c.is_empty())) {
                let up = d.parent_of(p).filter(|u| matches!(d.node(*u).map(|n| &n.kind), Some(NodeKind::Compound { .. })));
                d.remove(p)?;
                compounds.extend(up);
            }
        }
        for (label, connector) in labels {
            if d.node(connector).is_none() && d.node(label).is_some() {
                d.remove(label)?;
            }
        }
        super::edit::release_empty_clips(d, clipped);
        survivors.extend(picks.iter().map(|(id, _)| *id).filter(|id| d.node(*id).is_some()));
        selection.set(survivors);
        for (id, next) in following {
            if !next.is_empty() {
                selection.anchors.insert(id, next);
            }
        }
        Ok(())
    })?;
    ok()
}

/// The anchor or segment indexes in `refs` that belong to subpath `si`, in index order.
/// `refs` is ordered by subpath first, so this reads only that subpath's entries.
pub(super) fn subpath_refs(refs: &BTreeSet<(usize, usize)>, si: usize) -> impl Iterator<Item = usize> + '_ {
    refs.range((si, 0)..=(si, usize::MAX)).map(|&(_, i)| i)
}

/// Retain path `id` from `d` without copying its geometry before deletion takes its subpaths.
/// The shared snapshot supplies the original path classification and, only if needed, gradient
/// bounds after the working node's geometry has moved. Returns `NoNode` for a missing/non-path ID.
pub(super) fn deletion_source(d: &Document, id: NodeId) -> Result<Arc<Node>> {
    let (parent, index, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    // Verify the cached position still names this path before retaining the shared node.
    d.children(parent)
        .and_then(|children| children.get(index))
        .filter(|n| n.id == id && n.path_data().is_some())
        .cloned()
        .ok_or(EngineError::NoNode(id))
}

/// Replace the deleted path in `d` with the nonempty surviving runs in `subpaths`.
/// `original` must be retained by [`deletion_source`] before taking the working node's geometry.
/// An ordinary single-contour source becomes siblings; multi-subpath paths, compound members and
/// keys of blends retain their node. Only actual splits pin unplaced gradients to `original`'s
/// bounds; already placed gradients and connected remainders retain their placement behavior.
///
/// Returns the surviving IDs in `subpaths` order (the first keeps the source ID). The original
/// node's geometry is updated immediately. Replacements are handed to `beside`, which may defer
/// insertion; the caller must finish that [`Beside`] before using new IDs in `d`.
/// Missing/invalid paths return an error.
pub(super) fn replace_deleted_pieces(d: &mut Document, beside: &mut Beside, original: Arc<Node>, subpaths: Vec<SubPath>) -> Result<Vec<NodeId>> {
    let id = original.id;
    let single = original.path_data().is_some_and(|p| p.subpaths.len() == 1);
    if single && compound_or_self(d, id) == id {
        // Pin only actual splits: each new object's smaller bounds would otherwise refit its gradients.
        if subpaths.len() > 1
            && original.appearance.has_unplaced_gradient()
            && let Some(bounds) = original.geometric_bounds()
        {
            d.node_mut(id).ok_or(EngineError::NoNode(id))?.appearance.pin_gradients(bounds);
        }
        super::draw2::replace_with_pieces(d, beside, id, subpaths.into_iter().map(PathData::single).collect())
    } else {
        path_mut(d, id)?.subpaths = subpaths;
        Ok(vec![id])
    }
}

/// Remove anchors and their incident segments, keeping each surviving stretch as an open path.
/// Only a closed path can have a surviving stretch that wraps past the last anchor.
pub(super) fn without_anchors(sp: SubPath, removed: &BTreeSet<usize>) -> Vec<SubPath> {
    let n = sp.anchors.len();
    let gone: BTreeSet<usize> = removed.iter().copied().filter(|&i| i < n).collect();
    if gone.is_empty() {
        return vec![sp];
    }
    let mut runs: Vec<Vec<Anchor>> = vec![];
    let mut run = vec![];
    for (i, anchor) in sp.anchors.into_iter().enumerate() {
        if gone.contains(&i) {
            if !run.is_empty() {
                runs.push(std::mem::take(&mut run));
            }
        } else {
            run.push(anchor);
        }
    }
    if !sp.closed {
        runs.push(run);
        return runs.into_iter().filter_map(open_run).collect();
    }
    // The anchors before the first deletion and after the last are one closed-path stretch.
    if gone.contains(&0) {
        if !run.is_empty() {
            runs.push(run);
        }
    } else if !runs.is_empty() {
        let head = runs.remove(0);
        run.extend(head);
        runs.insert(0, run);
    } else if !run.is_empty() {
        runs.push(run);
    }
    runs.into_iter().filter_map(open_run).collect()
}

/// Remove connections, splitting open/closed contours into their surviving open runs.
pub(super) fn without_segments(sp: SubPath, removed: &BTreeSet<usize>) -> Vec<SubPath> {
    let cuts: BTreeSet<usize> = removed.iter().copied().filter(|&i| i < sp.segment_count()).collect();
    let Some(&first) = cuts.first() else { return vec![sp] };
    let n = sp.anchors.len();
    let start = if sp.closed { (first + 1) % n } else { 0 };
    let mut result = vec![];
    let mut run = vec![];
    let mut previous = None;
    for (index, anchor) in sp.anchors.iter().enumerate().cycle().skip(start).take(n) {
        if previous.is_some_and(|i| cuts.contains(&i)) {
            result.extend(open_run(std::mem::take(&mut run)));
        }
        run.push(*anchor);
        previous = Some(index);
    }
    result.extend(open_run(run));
    result
}

fn open_run(mut anchors: Vec<craft_geom::Anchor>) -> Option<SubPath> {
    if anchors.len() < 2 {
        return None;
    }
    // The cut edge's incoming/outgoing controls are no longer part of an open endpoint.
    if let Some(first) = anchors.first_mut() {
        first.h_in = first.p;
    }
    if let Some(last) = anchors.last_mut() {
        last.h_out = last.p;
    }
    Some(SubPath::new(anchors, false))
}

/// What an anchor does in a Reshape drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stretch {
    /// Not selected: it stays in place.
    Fixed,
    /// Selected: it takes a share of the drag that depends on where it lies between the anchors
    /// that stay and the focal points.
    Selected,
    /// A focal point (the grabbed anchor, or one the Reshape tool highlighted): it moves by the
    /// whole drag.
    Focal,
}

/// The share of a Reshape drag that each anchor of a subpath takes, as `[in handle, anchor, out
/// handle]`, from what each anchor does (`roles`, one per anchor). A focal point takes all of the
/// drag and an anchor that stays takes none. An open path's end anchors stay unless they are focal
/// points. A selected anchor between two focal points takes all of the drag, and one between two
/// anchors that stay takes none. For a selected anchor between an anchor that stays and a focal
/// point, `u` is its distance from the anchor that stays along the control polygon (anchor, out
/// handle, the next in handle, the next anchor) divided by the focal point's distance from it, and
/// its share is `u² (3 - 2u)`. A handle takes the share on the tangent line of that curve at its
/// anchor, so the two handles of a smooth anchor stay in line with it. That share is below 0 or
/// above 1 for a handle long enough beside the span. A closed subpath with no anchor that stays
/// moves whole when it has a focal point.
fn stretch_weights(anchors: &Anchors, closed: bool, roles: &[Stretch]) -> Vec<[f64; 3]> {
    let n = anchors.len();
    let mut shares = vec![[0.0; 3]; n];
    let role = |i: usize| match roles.get(i) {
        Some(Stretch::Selected) if !closed && (i == 0 || i + 1 == n) => Stretch::Fixed,
        Some(&r) => r,
        None => Stretch::Fixed,
    };
    // The walk along the subpath starts at an anchor that stays, or else at a focal point, and on a
    // closed subpath it comes back round to the same anchor, so every selected anchor lies between
    // two anchors that are not selected ones.
    let start = if closed { (0..n).find(|&i| role(i) == Stretch::Fixed).or_else(|| (0..n).find(|&i| role(i) == Stretch::Focal)) } else { Some(0) };
    let Some(start) = start.filter(|_| n > 0) else { return shares };
    let len = if closed { n + 1 } else { n };
    let order: Vec<usize> = (0..len).map(|k| (start + k) % n).collect();
    // Where each anchor's in handle, point and out handle lie along the control polygon. The in
    // handle of the first anchor and the out handle of the last are not part of an open path.
    let mut pos: Vec<[f64; 3]> = Vec::with_capacity(len);
    let mut run = 0.0;
    let mut before: Option<&Anchor> = None;
    for (k, a) in order.iter().filter_map(|&i| anchors.get(i)).enumerate() {
        if let Some(b) = before {
            run += b.h_out.distance(a.h_in);
        }
        let c_in = run;
        if k > 0 {
            run += a.h_in.distance(a.p);
        }
        let c = run;
        if k + 1 < len {
            run += a.p.distance(a.h_out);
        }
        pos.push([c_in, c, run]);
        before = Some(a);
    }
    // The nearest anchor before and after each place in the walk that is not a selected one.
    let bound = |k: usize| role(order.get(k).copied().unwrap_or(start)) != Stretch::Selected;
    let mut previous = vec![0; len];
    let mut last = 0;
    for (k, slot) in previous.iter_mut().enumerate() {
        if bound(k) {
            last = k;
        }
        *slot = last;
    }
    let mut next = vec![len - 1; len];
    let mut first = len - 1;
    for (k, slot) in next.iter_mut().enumerate().rev() {
        if bound(k) {
            first = k;
        }
        *slot = first;
    }
    let at = |k: usize| pos.get(k).map_or(0.0, |c| c[1]);
    // The share of the anchor at `k` in the walk, between an anchor that stays at `end` and a
    // focal point at `focal` along the walk.
    let smooth = |k: usize, end: f64, focal: f64| {
        let span = (focal - end).abs();
        let Some(&[c_in, c, c_out]) = pos.get(k).filter(|_| span > 0.0 && span.is_finite()) else { return [0.0; 3] };
        let along = |c: f64| (c - end).abs() / span;
        let u = along(c);
        let w = u * u * (3.0 - 2.0 * u);
        let slope = 6.0 * u * (1.0 - u);
        [w + slope * (along(c_in) - u), w, w + slope * (along(c_out) - u)]
    };
    for (k, &i) in order.iter().enumerate().take(n) {
        let share = match role(i) {
            Stretch::Fixed => [0.0; 3],
            Stretch::Focal => [1.0; 3],
            Stretch::Selected => {
                let (kp, kn) = (previous.get(k).copied().unwrap_or(k), next.get(k).copied().unwrap_or(k));
                match (role(order.get(kp).copied().unwrap_or(i)), role(order.get(kn).copied().unwrap_or(i))) {
                    (Stretch::Focal, Stretch::Focal) => [1.0; 3],
                    (Stretch::Fixed, Stretch::Focal) => smooth(k, at(kp), at(kn)),
                    (Stretch::Focal, Stretch::Fixed) => smooth(k, at(kn), at(kp)),
                    _ => [0.0; 3],
                }
            }
        };
        // A coordinate that isn't finite moves nothing.
        if let Some(s) = shares.get_mut(i)
            && share.iter().all(|s| s.is_finite())
        {
            *s = share;
        }
    }
    shares
}

/// After an anchor is added at `(si, added)` of path `id`, number the direct-selected anchors,
/// selected segments and key anchor after it on that subpath one higher, so the selection keeps
/// the same points.
/// A selected segment that the new anchor splits stays selected as its two halves, and the new
/// anchor joins its ends in the anchors that move with it.
/// After anchor `new` of the uncut outline of path `id` was added on its segment `split` as drawn,
/// and the path's corners were cut again, select the segments as drawn that run between the same
/// anchors of the outline as `segments` (the path's selected segments before), each listed in
/// `before` and `after` as [`corner_sources`] gives them, `before` numbered as the outline is after
/// the addition. A selected `split` gives both its halves, and the new anchor is selected with
/// them, as [`renumber_after_insert`] selects them on a plain path. A segment whose two ends were
/// in `held` (the selected anchors that end a selected segment, as drawn before) has the ends of
/// its segments as drawn selected, and no other anchor of their corners.
#[allow(clippy::too_many_arguments)]
fn remap_corner_segments(
    sel: &mut Selection,
    id: NodeId,
    segments: &BTreeSet<SegmentRef>,
    held: &BTreeSet<AnchorRef>,
    before: &[Vec<usize>],
    after: &[Vec<usize>],
    split: SegmentRef,
    new: usize,
) {
    let ends = |sources: &[Vec<usize>], (si, g): SegmentRef| {
        let v = sources.get(si)?;
        Some((*v.get(g)?, *v.get((g + 1) % v.len())?))
    };
    // Each subpath's segments as drawn by the corners at their ends, the first one for each pair.
    let index: Vec<HashMap<(usize, usize), usize>> = after
        .iter()
        .enumerate()
        .map(|(si, v)| {
            let mut m = HashMap::new();
            for g in 0..v.len() {
                if let Some(pair) = ends(after, (si, g)) {
                    m.entry(pair).or_insert(g);
                }
            }
            m
        })
        .collect();
    let drawn = |si: usize, pair: (usize, usize)| index.get(si).and_then(|m| m.get(&pair)).map(|&g| (si, g));
    let mut out = BTreeSet::new();
    let mut picked = BTreeSet::new();
    for &r in segments {
        let Some((a, b)) = ends(before, r) else { continue };
        let found: Vec<SegmentRef> = if r == split {
            [drawn(r.0, (a, new)), drawn(r.0, (new, b))].into_iter().flatten().collect()
        } else {
            drawn(r.0, (a, b)).into_iter().collect()
        };
        let len = before.get(r.0).map_or(0, Vec::len);
        if len > 0 && held.contains(&r) && held.contains(&(r.0, (r.1 + 1) % len)) {
            let n = after.get(r.0).map_or(0, Vec::len);
            picked.extend(found.iter().flat_map(|&(si, g)| [(si, g), (si, (g + 1) % n.max(1))]));
        }
        if r == split
            && let Some(ai) = after.get(r.0).and_then(|v| v.iter().position(|k| *k == new))
        {
            picked.insert((r.0, ai));
        }
        out.extend(found);
    }
    if !picked.is_empty() {
        sel.anchors.entry(id).or_default().extend(picked);
    }
    if sel.anchors.get(&id).is_some_and(BTreeSet::is_empty) {
        sel.anchors.remove(&id);
    }
    if !out.is_empty() {
        sel.segments.insert(id, out);
    }
}

/// The anchors as drawn that end the segments in `segments`, on subpaths of the lengths `sources`
/// lists ([`corner_sources`]).
fn segment_ends(segments: &BTreeSet<SegmentRef>, sources: &[Vec<usize>]) -> BTreeSet<AnchorRef> {
    let mut out = BTreeSet::new();
    for &(si, g) in segments {
        let Some(n) = sources.get(si).map(Vec::len).filter(|n| *n > 0 && g < *n) else { continue };
        out.extend([(si, g), (si, (g + 1) % n)]);
    }
    out
}

fn renumber_after_insert(sel: &mut Selection, id: NodeId, si: usize, added: usize) {
    if let Some(set) = sel.anchors.get_mut(&id) {
        // A selected anchor index can name no anchor (`select.anchors` takes any index), so the
        // renumbering saturates instead of overflowing.
        *set = set.iter().map(|&(s, a)| if s == si && a >= added { (s, a.saturating_add(1)) } else { (s, a) }).collect();
    }
    // The key anchor moves along with the anchors after the new one.
    if let Some((key, (s, a))) = sel.key_anchor
        && key == id
        && s == si
        && a >= added
    {
        sel.key_anchor = Some((id, (s, a.saturating_add(1))));
    }
    let split = added.checked_sub(1);
    if sel.segments.get(&id).is_some_and(|set| split.is_some_and(|g| set.contains(&(si, g)))) {
        sel.anchors.entry(id).or_default().insert((si, added));
    }
    if let Some(set) = sel.segments.get_mut(&id) {
        *set = set
            .iter()
            .flat_map(|&(s, g)| match (s == si, Some(g) == split) {
                (true, true) => vec![(s, g), (s, g.saturating_add(1))],
                (true, false) if g >= added => vec![(s, g.saturating_add(1))],
                _ => vec![(s, g)],
            })
            .collect();
    }
}

fn reshape(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "path.reshape")?.ok_or_else(|| bad("path.reshape", "missing id"))?;
    let at = Point::new(f64_req(p, "x", "path.reshape")?, f64_req(p, "y", "path.reshape")?);
    check_numbers(p, &["dx", "dy", "tol", "radius"], "path.reshape")?;
    let delta = Vec2::new(f64_or(p, "dx", 0.0), f64_or(p, "dy", 0.0));
    let tol = super::number_at_least(p, "tol", 3.0, 0.0, "path.reshape")?;
    let radius = p.get("radius").and_then(Value::as_f64);
    if radius.is_some_and(|r| r < 0.0) {
        return Err(bad("path.reshape", "`radius` must be 0 or more"));
    }
    // The anchor within `tol` of the grab point, if there is one.
    let near = |sp: &SubPath| match sp.anchors.iter().enumerate().map(|(i, a)| (i, a.p.distance(at))).min_by(|a, b| a.1.total_cmp(&b.1)) {
        Some((i, dist)) if dist <= tol => Some(i),
        _ => None,
    };
    // The other focal points the Reshape tool highlighted on this path.
    let mut focal: BTreeSet<(usize, usize)> = match p.get("focal") {
        None | Some(Value::Null) => BTreeSet::new(),
        Some(v) if v.is_array() => super::select::checked_refs(Some(v), "path.reshape")?.into_iter().collect(),
        Some(_) => return Err(bad("path.reshape", "`focal` must be an array of [subpath, anchor] pairs")),
    };
    // An empty `focal` chooses the focal-point rule too.
    if radius.is_some() && !matches!(p.get("focal"), None | Some(Value::Null)) {
        return Err(bad("path.reshape", "`focal` and `radius` cannot be used together"));
    }
    // A step that names neither `focal` nor `radius` (as the Reshape tool recorded one before it
    // had focal points) keeps that earlier rule: the selection does not matter, an open path
    // stretches from the grabbed point to its two ends, and a closed one follows with a falloff
    // over the default radius.
    let earlier = radius.is_none() && matches!(p.get("focal"), None | Some(Value::Null));
    {
        let st = s.doc()?;
        let node = st.doc.node(id).ok_or(EngineError::NoNode(id))?;
        let path = node.path_data().ok_or_else(|| EngineError::Other(format!("object {id} is not a path")))?;
        if let Some((si, ai)) = focal.iter().copied().find(|&(si, ai)| path.subpaths.get(si).is_none_or(|sp| ai >= sp.anchors.len())) {
            return Err(bad("path.reshape", format!("`focal` names [{si}, {ai}], which is not an anchor of the path")));
        }
        // A drag of no length on an anchor moves nothing, so it is not an edit.
        if delta == Vec2::ZERO {
            let (si, ..) = path.nearest(at).ok_or_else(|| EngineError::Other("empty path".into()))?;
            if path.subpaths.get(si).is_some_and(|sp| near(sp).is_some()) {
                return ok();
            }
        }
    }
    let stretch = |d: &mut Document, sel: &mut Selection| -> Result<()> {
        let path = path_mut(d, id)?;
        let (si, seg, t, _, _) = path.nearest(at).ok_or_else(|| EngineError::Other("empty path".into()))?;
        let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("empty path".into()))?;
        let grabbed = match near(sp) {
            Some(i) => i,
            None => {
                let added = sp.insert_anchor(seg, t);
                focal = focal.iter().map(|&(s, a)| if s == si && a >= added { (s, a.saturating_add(1)) } else { (s, a) }).collect();
                renumber_after_insert(sel, id, si, added);
                // On a partly selected path the new anchor is selected too.
                if let Some(set) = sel.anchors.get_mut(&id) {
                    set.insert((si, added));
                }
                added
            }
        };
        let earlier_closed = earlier && sp.closed;
        if radius.is_none() && !earlier_closed {
            focal.insert((si, grabbed));
            // Anchors that are not direct-selected stay; a path selected whole, or not selected,
            // has every anchor selected, and so does every path under the earlier rule.
            let selected = sel.anchors.get(&id).filter(|_| !earlier);
            for (k, sp) in path.subpaths.iter_mut().enumerate() {
                if focal.range((k, 0)..=(k, usize::MAX)).next().is_none() {
                    continue;
                }
                let roles: Vec<Stretch> = (0..sp.anchors.len())
                    .map(|i| match (focal.contains(&(k, i)), selected.is_none_or(|set| set.contains(&(k, i)))) {
                        (true, _) => Stretch::Focal,
                        (false, true) => Stretch::Selected,
                        (false, false) => Stretch::Fixed,
                    })
                    .collect();
                let weights = stretch_weights(&sp.anchors, sp.closed, &roles);
                for (a, [w_in, w, w_out]) in sp.anchors.iter_mut().zip(weights) {
                    a.p += delta * w;
                    a.h_in += delta * w_in;
                    a.h_out += delta * w_out;
                }
            }
            return Ok(());
        }
        let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("empty path".into()))?;
        let closed = sp.closed;
        // Each anchor's distance along the path from the grabbed one, the shorter way round a
        // closed path: the lengths are measured once, as a path can have many anchors.
        let pos = sp.anchor_arc_positions();
        let total = pos.last().copied().unwrap_or(0.0);
        // The default reach of the earlier rule: half the diagonal of the subpath's bounding box.
        let r = radius.unwrap_or_else(|| {
            let mut bp = craft_geom::BezPath::new();
            sp.to_bezpath_into(&mut bp);
            let b = craft_geom::Shape::bounding_box(&bp);
            (b.width().hypot(b.height()) / 2.0).max(1.0)
        });
        let from = pos.get(grabbed).copied().unwrap_or(0.0);
        for (i, a) in sp.anchors.iter_mut().enumerate() {
            let w = if i == grabbed {
                1.0
            } else {
                let d = (pos.get(i).copied().unwrap_or(f64::INFINITY) - from).abs();
                let d = if closed { d.min(total - d) } else { d };
                // A distance or radius that isn't finite gives NaN here, which `min` reads as 1: no move.
                let q = (d / r).min(1.0);
                (1.0 - q * q).powi(2)
            };
            let v = delta * w;
            a.p += v;
            a.h_in += v;
            a.h_out += v;
        }
        Ok(())
    };
    s.edit_with_unselected_geometry("Reshape", stretch, |()| Some(id))?;
    ok()
}

/// Adds an anchor at `t` on segment `seg` of subpath `si` of object `id` (a path, or type on a path)
/// and renumbers `sel` for it: the anchor's index, and whether the path's Live Corners became plain
/// anchor points.
fn insert_on_segment(d: &mut Document, sel: &mut Selection, id: NodeId, (si, seg): SegmentRef, t: f64) -> Result<(usize, bool)> {
    if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        let idx = super::draw2::with_anchor_path(d, id, |path| {
            let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
            if seg >= sp.segment_count() {
                return Err(EngineError::Other("no such segment".into()));
            }
            Ok(sp.insert_anchor(seg, t))
        })?;
        return Ok((idx, false));
    }
    let (path, live) = match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, live, .. }) => (path, live),
        Some(_) => return Err(EngineError::Other(format!("object {id} is not a path"))),
        None => return Err(EngineError::NoNode(id)),
    };
    if seg >= path.subpaths.get(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?.segment_count() {
        return Err(EngineError::Other("no such segment".into()));
    }
    // A plain path has no corners to keep, so it skips the Live Corners work.
    let (before, cut) = match live.as_deref().and_then(|l| vectorcraft_doc::LiveCorners::new(path, Some(l))) {
        Some(lc) => (Some(lc.sources().to_vec()), lc.is_cut()),
        None => (None, false),
    };
    let kept = match (&before, d.node_mut(id).map(|n| &mut n.kind)) {
        (Some(_), Some(NodeKind::Path { path, live, .. })) => vectorcraft_doc::insert_corner_anchor(path, live, si, seg, t),
        _ => None,
    };
    let after = if kept.is_some() { corner_sources(d, id) } else { None };
    let idx = match (kept, before, after) {
        // The corners stay live: the selection follows the corners its anchors come from, the
        // outline's anchors after the new one numbered one higher.
        (Some(idx), Some(before), Some(after)) => {
            let new = after.get(si).and_then(|v| v.get(idx)).copied().unwrap_or(usize::MAX);
            let before: Vec<Vec<usize>> = before.iter().map(|v| v.iter().map(|k| if *k >= new { k + 1 } else { *k }).collect()).collect();
            let segments = sel.segments.get(&id).cloned().unwrap_or_default();
            // The ends of selected segments follow the segments, not their whole corners.
            let ends = segment_ends(&segments, &before);
            let mut held = BTreeSet::new();
            if let Some(set) = sel.anchors.get_mut(&id) {
                held = set.intersection(&ends).copied().collect();
                set.retain(|r| !ends.contains(r));
            }
            remap_corner_anchors(sel, id, &before, &after);
            remap_corner_segments(sel, id, &segments, &held, &before, &after, (si, seg), new);
            idx
        }
        _ => {
            let path = path_mut(d, id)?;
            let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
            let idx = sp.insert_anchor(seg, t);
            renumber_after_insert(sel, id, si, idx);
            idx
        }
    };
    Ok((idx, cut && kept.is_none()))
}

/// When one of `segments` that runs between the ends of `split`, either way, is straight, puts the
/// handles of the others that do, and that lie within the shared points' tolerance of their ends, on
/// them, so that the anchors added to them are alike. A segment elsewhere keeps its shape.
fn straighten_listed<'a>(d: &mut Document, split: (NodeId, usize, usize), segments: impl Iterator<Item = &'a (NodeId, usize, usize)>) {
    let (id, si, seg) = split;
    let sp = d.node(id).and_then(Node::path_data).and_then(|p| p.subpaths.get(si)).filter(|sp| seg < sp.segment_count());
    let Some(edge) = sp.map(|sp| sp.segment(seg)) else { return };
    let mut near = vec![];
    let mut straight = false;
    for &(id, si, seg) in segments {
        let Some(sp) = d.node(id).and_then(Node::path_data).and_then(|p| p.subpaths.get(si)).filter(|sp| seg < sp.segment_count()) else { continue };
        let c = sp.segment(seg);
        let between = |a: Point, b: Point| c.p0.distance(a) <= COINCIDENCE && c.p3.distance(b) <= COINCIDENCE;
        if !between(edge.p0, edge.p3) && !between(edge.p3, edge.p0) {
            continue;
        }
        if sp.segment_is_line(seg) {
            straight = true;
        } else if c.p0.distance(c.p1) <= COINCIDENCE && c.p3.distance(c.p2) <= COINCIDENCE {
            near.push((id, si, seg, (seg + 1) % sp.anchors.len()));
        }
    }
    for (id, si, seg, next) in near.into_iter().filter(|_| straight) {
        if let Some(NodeKind::Path { path, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            let anchors = &mut path.subpaths[si].anchors;
            anchors[seg].h_out = anchors[seg].p;
            anchors[next].h_in = anchors[next].p;
        }
    }
}

/// Gives each of `segments` the handles of segment `split` as the canvas draws both, from the other end for one with
/// its value true, so that a point added to them lands at one place. Their ends stay, and a smooth anchor whose handles
/// are no longer in line becomes a corner. Returns whether the rounded corners of a path became plain anchor points.
fn match_curves(d: &mut Document, split: (NodeId, usize, usize), segments: &BTreeMap<(NodeId, usize, usize), bool>) -> Result<bool> {
    if segments.is_empty() {
        return Ok(false);
    }
    let Some(c) = drawn_segment(d, split) else { return Ok(false) };
    let mut expanded = false;
    for (&(id, si, seg), &reversed) in segments {
        let (first, last) = if reversed { ((c.p3, c.p2), (c.p0, c.p1)) } else { ((c.p0, c.p1), (c.p3, c.p2)) };
        // One that has those handles already keeps its live shape.
        if drawn_segment(d, (id, si, seg)).is_some_and(|c| c.p1.distance(first.1) <= COINCIDENCE && c.p2.distance(last.1) <= COINCIDENCE) {
            continue;
        }
        let back = drawn_transform(d, id).inverse();
        // A handle on its anchor stays on it.
        let place = |a: &Anchor, (end, handle): (Point, Point)| if handle.distance(end) <= COINCIDENCE { a.p } else { back * handle };
        if let Some(NodeKind::Path { path, live, .. }) = d.node(id).map(|n| &n.kind) {
            let corners = live.as_deref().and_then(|live| vectorcraft_doc::LiveCorners::new(path, Some(live)));
            expanded |= corners.is_some_and(|corners| corners.is_cut());
        }
        super::draw2::with_anchor_path(d, id, |path| {
            let sp = path.subpaths.get_mut(si).filter(|sp| seg < sp.segment_count());
            let anchors = &mut sp.ok_or_else(|| EngineError::Other("no such segment".into()))?.anchors;
            let next = (seg + 1) % anchors.len();
            anchors[seg].h_out = place(&anchors[seg], first);
            anchors[next].h_in = place(&anchors[next], last);
            for i in [seg, next] {
                if anchors[i].kind == AnchorKind::Smooth && !follow::in_line(&anchors[i]) {
                    anchors[i].kind = AnchorKind::Corner;
                }
            }
            Ok(())
        })?;
    }
    Ok(expanded)
}

/// The stored anchor segment in the coordinates used to match curves.
fn drawn_segment(d: &Document, (id, si, seg): (NodeId, usize, usize)) -> Option<CubicBez> {
    let path = d.node(id)?.anchor_path()?;
    let sp = path.subpaths.get(si).filter(|sp| seg < sp.segment_count())?;
    Some(drawn_transform(d, id) * sp.segment(seg))
}

/// Check that every matched segment has the same drawn ends in the requested direction.
fn check_matched_ends(d: &Document, split: (NodeId, usize, usize), segments: &BTreeMap<(NodeId, usize, usize), bool>) -> Result<()> {
    const C: &str = "path.insertAnchor";
    if segments.is_empty() {
        return Ok(());
    }
    let main = drawn_segment(d, split).ok_or_else(|| bad(C, "no such segment"))?;
    for (&at, &reversed) in segments {
        let own = drawn_segment(d, at).ok_or_else(|| bad(C, "no such listed segment"))?;
        let (start, end) = if reversed { (main.p3, main.p0) } else { (main.p0, main.p3) };
        if own.p0.distance(start) > COINCIDENCE || own.p3.distance(end) > COINCIDENCE {
            return Err(bad(C, "matchCurve requires coincident segment ends in the requested direction"));
        }
    }
    Ok(())
}

/// A segment that `with` of `path.insertAnchor` lists: the subpath, the segment, where on it the anchor goes, and with
/// `matchCurve`, whether it runs the other way.
type ListedSplit = (usize, usize, f64, Option<bool>);

/// The segments that `with` of `path.insertAnchor` lists, for an anchor at `t` on the main one.
fn listed_splits(s: &mut Session, p: &Value, t: f64) -> Result<Vec<(NodeId, ListedSplit)>> {
    const C: &str = "path.insertAnchor";
    listed_with(s, p, C, |w, _, i| {
        let segment = usize_opt(w, "segment", C)?.ok_or_else(|| bad(C, format!("with[{i}]: missing segment")))?;
        let reversed = switch_or(w, "reversed", false, C)?;
        let own = match super::given(w, "t") {
            None if reversed => 1.0 - t,
            None => t,
            Some(_) if reversed => return Err(bad(C, format!("with[{i}]: `t` and `reversed` cannot go together"))),
            Some(v) => {
                v.as_f64().filter(|t| (0.0..=1.0).contains(t)).ok_or_else(|| bad(C, format!("with[{i}]: `t` must be a number from 0 to 1")))?
            }
        };
        let matches = switch_or(w, "matchCurve", false, C)?.then_some(reversed);
        Ok((usize_opt(w, "subpath", C)?.unwrap_or(0), segment, own, matches))
    })
}

/// `path.insertAnchor`: adds an anchor at `t` on a segment, and one on each segment `with` lists, at
/// the same place or at a `t` of its own, as one undo step.
fn insert_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.insertAnchor";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let seg = index_opt(p, "segment", C)?.ok_or_else(|| bad(C, "missing segment"))?;
    let t = super::number_in(p, "t", 0.5, (0.0, 1.0), C)?;
    let select_anchor = switch_or(p, "selectAnchor", false, C)?;
    // Each segment once, with where on it the anchor goes, and those that take the curve of the first one.
    let mut at = BTreeMap::from([((id, si, seg), t)]);
    let mut matched = BTreeMap::new();
    for (id, (si, seg, t, matches)) in listed_splits(s, p, t)? {
        if let std::collections::btree_map::Entry::Vacant(new) = at.entry((id, si, seg)) {
            new.insert(t);
            matched.extend(matches.map(|reversed| ((id, si, seg), reversed)));
        }
    }
    check_matched_ends(&s.doc()?.doc, (id, si, seg), &matched)?;
    let (idx, expanded) = s.edit("Add Anchor Point", |d, sel| {
        straighten_listed(d, (id, si, seg), at.keys());
        let mut expanded = match_curves(d, (id, si, seg), &matched)?;
        let mut added: BTreeMap<(NodeId, usize, usize), usize> = BTreeMap::new();
        // A path's last segment first, so that the ones still to split keep their numbers.
        for (&(on, sub, split), &t) in at.iter().rev() {
            let (new, plain) = insert_on_segment(d, sel, on, (sub, split), t)?;
            added.insert((on, sub, split), new);
            expanded |= plain;
        }
        // Each anchor goes up by the number of those added after it on its subpath, on earlier segments.
        let (mut current, mut earlier) = (None, 0);
        for (&(on, sub, _), new) in &mut added {
            if current != Some((on, sub)) {
                (current, earlier) = (Some((on, sub)), 0);
            }
            *new += earlier;
            earlier += 1;
        }
        let is_text = |d: &Document, id: NodeId| matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_)));
        // A path that wasn't selected becomes the selection, its new anchor direct-selected, so
        // the point added shows and can be edited at once (#4237). `selectAnchor` does the same
        // for a path that is selected.
        let alone = select_anchor || !sel.contains(id);
        if alone {
            sel.clear();
            for (&(on, sub, _), &new) in added.iter().filter(|((on, ..), _)| !is_text(d, *on)) {
                sel.add(on);
                sel.anchors.entry(on).or_default().insert((sub, new));
            }
        }
        // Type on a path is selected whole and keeps no direct-selected anchors, as `path.removeAnchor`
        // leaves it: the arrow keys and `path.moveAnchors` move anchors of paths only.
        if is_text(d, id) {
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            if sel.key_anchor.is_some_and(|(k, _)| k == id) {
                sel.key_anchor = None;
            }
            sel.add(id);
        }
        Ok((added.get(&(id, si, seg)).copied().unwrap_or_default(), expanded))
    })?;
    let mut out = json!({ "anchor": idx });
    if expanded {
        out["warning"] = json!(CORNERS_EXPANDED);
    }
    Ok(out)
}

/// The status when adding an anchor point turned a path's Live Corners into plain anchor points.
/// Anchors added on a straight or curved side keep them; one added on a corner's curve does not.
const CORNERS_EXPANDED: &str = "Live Corners were expanded: the rounded corners are now plain anchor points";

fn cut_at_anchors(s: &mut Session, _: &Value) -> Result<Value> {
    const C: &str = "path.cutAtAnchors";
    let st = s.doc()?;
    // Each selected path's subpaths cut at its selected anchors, those that cut anything.
    let mut cuts: Vec<(NodeId, Vec<SubPath>, Vec<bool>)> = vec![];
    for (id, set) in &st.selection.anchors {
        let Some(pd) = st.doc.node(*id).and_then(|n| n.path_data()) else { continue };
        let (mut subs, mut starts) = (vec![], vec![]);
        for (si, sp) in pd.subpaths.iter().enumerate() {
            let at: BTreeSet<usize> = subpath_refs(set, si).collect();
            let pieces = sp.cut_at(&at);
            // The pieces that start at a cut: every piece of an opened closed subpath, all but the
            // first of an open one.
            starts.extend(pieces.iter().enumerate().map(|(k, piece)| if sp.closed { !piece.closed } else { k > 0 }));
            subs.extend(pieces);
        }
        if starts.contains(&true) {
            cuts.push((*id, subs, starts));
        }
    }
    if cuts.is_empty() {
        return Err(bad(C, "direct-select anchor points to cut at (not the end points of open paths)"));
    }
    let ids = s.edit("Cut Path", |d, sel| {
        let (mut all, mut picked) = (vec![], vec![]);
        let mut cut = Beside::replacing(d, &cuts.iter().map(|(id, ..)| *id).collect::<Vec<_>>());
        for (id, subs, starts) in cuts {
            // The paths a cut makes keep the source's appearance with every stroke centered.
            super::draw2::center_strokes(d, id);
            // A path of one subpath becomes one path per piece (the first keeps the id); the
            // pieces of a compound shape, of a clipping path and of a key of a blend stay subpaths of it.
            if !super::draw2::keeps_pieces_in_one_path(d, id) && d.node(id).and_then(|n| n.path_data()).is_some_and(|pd| pd.subpaths.len() == 1) {
                let ids = super::draw2::replace_with_pieces(d, &mut cut, id, subs.into_iter().map(PathData::single).collect())?;
                picked.extend(ids.iter().zip(&starts).filter(|(_, s)| **s).map(|(id, _)| (*id, (0, 0))));
                all.extend(ids);
            } else {
                path_mut(d, id)?.subpaths = subs;
                picked.extend(starts.iter().enumerate().filter(|(_, s)| **s).map(|(si, _)| (id, (si, 0))));
                all.push(id);
            }
        }
        cut.finish(d)?;
        // Each cut leaves one of its two coincident anchors selected, so a drag pulls the ends apart.
        select_cut_ends(sel, &picked);
        Ok(all)
    })?;
    Ok(super::draw2::ids_json(&ids))
}

/// Replaces the selection with the anchors in `picked`: each id once, in the order it first
/// appears, with every anchor listed for it. An empty `picked` clears the selection.
fn select_cut_ends(sel: &mut Selection, picked: &[(NodeId, (usize, usize))]) {
    sel.set(picked.iter().map(|(id, _)| *id));
    for (id, a) in picked {
        sel.anchors.entry(*id).or_default().insert(*a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path a join keeps comes first, and the others keep their order: a path in the inner of two nested
    /// clipping paths before one in the outer, and either before other art. Two paths of one clipping path
    /// stay as they are, and paths of two separate clipping paths are refused, also after other art.
    #[test]
    fn a_join_puts_the_path_it_keeps_first() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let path = |id: u64| {
            let sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false);
            Node::path(NodeId(id), PathData::single(sp), Default::default())
        };
        let marked = |mut n: Node| {
            n.set_clipping_path(true);
            n
        };
        let clip = |id: u64, members: Vec<Node>| {
            let mut group = Node::group(NodeId(id), members.into_iter().map(std::sync::Arc::new).collect());
            group.set_clips(true);
            group
        };
        // 201 and 202 are in the clipping group of 210, and 203 clips a clip group inside that group.
        let inner = clip(204, vec![path(205), marked(path(203))]);
        let outer = marked(Node::group(NodeId(206), [path(201), path(202), inner].map(std::sync::Arc::new).to_vec()));
        for n in [path(200), clip(210, vec![path(207), outer]), clip(211, vec![path(208), marked(path(209))])] {
            doc.insert(Some(layer), 0, n).unwrap();
        }
        for (ids, kept, want) in [
            (vec![200, 207], Kept::First, vec![200, 207]),
            (vec![201, 202], Kept::First, vec![201, 202]),
            (vec![202, 201], Kept::First, vec![202, 201]),
            (vec![203, 201], Kept::First, vec![203, 201]),
            (vec![201, 203], Kept::Later, vec![203, 201]),
            (vec![200, 207, 201, 203, 202], Kept::Later, vec![203, 200, 207, 201, 202]),
        ] {
            let mut subs = ids.clone();
            assert_eq!(keep_first(&doc, &mut subs, |id| NodeId(*id), "path.join").unwrap(), kept, "{ids:?}");
            assert_eq!(subs, want, "{ids:?}");
        }
        for mut subs in [vec![203, 209], vec![200, 201, 209], vec![200, 209, 203]] {
            assert!(keep_first(&doc, &mut subs, |id| NodeId(*id), "path.join").is_err(), "{subs:?}");
        }
    }

    #[test]
    fn repeat_neighbors_keeps_explicit_stored_coordinates() {
        let doc = Document::new(500.0, 500.0);
        let p = json!({"drawn": false, "with": [{"id": 10, "anchors": [[0, 0]], "select": false}]});
        let mut options = json!({});
        repeat_neighbors(&doc, &Selection::default(), &p, &mut options);
        assert_eq!(options[crate::history::NEIGHBORS], json!(true));
        assert_eq!(options["drawn"], json!(false));
    }

    /// `select_cut_ends` by clearing the selection and adding each id in turn, kept as the
    /// reference the one-call version must match.
    fn select_cut_ends_one_by_one(sel: &mut Selection, picked: &[(NodeId, (usize, usize))]) {
        sel.clear();
        for (id, a) in picked {
            sel.add(*id);
            sel.anchors.entry(*id).or_default().insert(*a);
        }
    }

    /// A selection with every field set, the art made since the last deselect included.
    fn busy_selection() -> Selection {
        Selection {
            objects: vec![NodeId(90), NodeId(91)],
            anchors: [(NodeId(90), [(0, 3)].into())].into(),
            direction_handles: true,
            pen_endpoint: vectorcraft_doc::selection::PenEndpoint(Some((NodeId(90), (0, 3)))),
            segments: [(NodeId(91), [(0, 1)].into())].into(),
            key: Some(NodeId(90)),
            target: Some(NodeId(91)),
            slices: vec![NodeId(92)],
            guides: vec![NodeId(93)],
            key_guide: Some(NodeId(93)),
            key_anchor: Some((NodeId(90), (0, 3))),
            symbol_part: Some(vectorcraft_doc::SymbolPart { instance: NodeId(94), path: vec![0, 2] }),
            on_path_member: Some(NodeId(95)),
            type_paths: [NodeId(96)].into(),
            new_art: Arc::new([NodeId(90), NodeId(97)].into()),
        }
    }

    /// The cut ends of open paths, of an opened closed path, of a path of several subpaths (one id
    /// with several anchors, first seen before other ids), long lists and an empty one give the
    /// same selection, every field, as clearing it and adding each id in turn.
    #[test]
    fn selecting_cut_ends_matches_adding_them_one_by_one() {
        let n = NodeId;
        let mut cases: Vec<Vec<(NodeId, (usize, usize))>> = vec![
            vec![],
            vec![(n(1), (0, 0)), (n(2), (0, 0))],
            vec![(n(5), (0, 0))],
            vec![(n(7), (0, 0)), (n(3), (1, 0)), (n(8), (0, 0)), (n(3), (2, 0)), (n(7), (0, 0)), (n(3), (0, 0))],
        ];
        let mut rng = Lcg(11);
        for len in [50, 2_000] {
            cases.push((0..len).map(|_| (n(rng.below(300) + 1), (rng.below(4) as usize, 0))).collect());
        }
        for picked in &cases {
            for start in [Selection::default(), busy_selection()] {
                let (mut ours, mut theirs) = (start.clone(), start.clone());
                select_cut_ends(&mut ours, picked);
                select_cut_ends_one_by_one(&mut theirs, picked);
                assert_eq!(ours, theirs, "{picked:?}");
                assert_eq!(ours.new_art, start.new_art);
            }
        }
        let mut sel = busy_selection();
        select_cut_ends(&mut sel, &cases[3]);
        assert_eq!(sel.objects, [n(7), n(3), n(8)]);
        assert_eq!(sel.anchors[&n(3)].iter().collect::<Vec<_>>(), [&(0, 0), &(1, 0), &(2, 0)]);
        assert_eq!((sel.anchors.len(), sel.key, sel.target, sel.symbol_part.is_some()), (3, None, None, false));
    }

    /// `merge_coincident` removing each merged anchor from the vector straight away, kept as the
    /// reference the one-pass version must match.
    fn merge_coincident_by_removal(sp: &mut SubPath, picked: impl Fn(usize) -> bool, join_kind: Option<bool>) -> usize {
        let same = |a: &Anchor, b: &Anchor| a.p.distance(b.p) < 1e-6;
        let before = sp.anchors.len();
        if sp.closed
            && before > 2
            && picked(0)
            && picked(before - 1)
            && let (Some(&first), Some(&last)) = (sp.anchors.first(), sp.anchors.last())
            && same(&first, &last)
        {
            sp.anchors[0].h_in = last.h_in;
            sp.anchors.pop();
        }
        // The path with the handles its anchors had, which the curves are read from.
        let mut given = sp.clone();
        let adjust = |sp: &mut SubPath, given: &SubPath, ai: usize| {
            if let Some(smooth) = join_kind {
                sp.anchors[ai] = point_between(sp.anchors[ai], &given.anchors, ai, neighbors(given, ai), smooth);
            }
        };
        if sp.anchors.len() < before {
            adjust(sp, &given, 0);
        }
        for i in (1..sp.anchors.len()).rev() {
            if picked(i - 1)
                && picked(i)
                && let (Some(&a), Some(&b)) = (sp.anchors.get(i - 1), sp.anchors.get(i))
                && same(&a, &b)
            {
                sp.anchors[i - 1].h_out = b.h_out;
                sp.anchors.remove(i);
                given.anchors[i - 1].h_out = given.anchors[i].h_out;
                given.anchors.remove(i);
                adjust(sp, &given, i - 1);
            }
        }
        before - sp.anchors.len()
    }

    /// Every field of every anchor, bit for bit.
    fn bits(sp: &SubPath) -> (Vec<[u64; 6]>, Vec<AnchorKind>, bool) {
        let b = |p: Point| [p.x.to_bits(), p.y.to_bits()];
        let fields = sp.anchors.iter().map(|a| [b(a.p), b(a.h_in), b(a.h_out)].concat().try_into().unwrap()).collect();
        (fields, sp.anchors.iter().map(|a| a.kind).collect(), sp.closed)
    }

    /// A small linear congruential generator, so the cases are the same on every run.
    struct Lcg(u64);
    impl Lcg {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    fn same_as_removal(sp: &SubPath, picked: &dyn Fn(usize) -> bool, join_kind: Option<bool>) {
        let (mut ours, mut theirs) = (sp.clone(), sp.clone());
        let n = merge_coincident(&mut ours, picked, join_kind);
        let m = merge_coincident_by_removal(&mut theirs, picked, join_kind);
        assert_eq!(n, m, "{sp:?} {join_kind:?}");
        assert_eq!(bits(&ours), bits(&theirs), "{sp:?} {join_kind:?}");
    }

    /// Short paths with points on, near and just past the merge distance, selections with stale
    /// indices, every anchor kind and every join kind give the same anchors, bit for bit, as
    /// removing each merged anchor straight away.
    #[test]
    fn merging_coincident_anchors_matches_removing_them_one_by_one() {
        let spots = [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (5e-7, 0.0), (0.0, 1.5e-6), (10.0, 0.0), (5.0, 5.0), (10.0, 0.0)];
        let mut rng = Lcg(7);
        for _ in 0..30_000 {
            let n = rng.below(9) as usize;
            let anchors = (0..n)
                .map(|_| {
                    let (x, y) = spots[rng.below(spots.len() as u64) as usize];
                    let p = Point::new(x, y);
                    let handle = |rng: &mut Lcg| match rng.below(3) {
                        0 => p,
                        _ => p + Vec2::new(rng.below(7) as f64 - 3.0, rng.below(7) as f64 - 3.0),
                    };
                    let (h_in, h_out) = (handle(&mut rng), handle(&mut rng));
                    let kind = if rng.below(2) == 0 { AnchorKind::Corner } else { AnchorKind::Smooth };
                    Anchor { p, h_in, h_out, kind }
                })
                .collect();
            let sp = SubPath::new(anchors, rng.below(2) == 0);
            let picks: Vec<bool> = (0..n + 2).map(|_| rng.below(4) != 0).collect();
            let join_kind = [None, Some(false), Some(true)][rng.below(3) as usize];
            same_as_removal(&sp, &|i| picks.get(i).copied().unwrap_or(false), join_kind);
        }
    }

    /// A smooth join of three anchors on one another takes the outgoing handle the middle anchor
    /// was given when it joined the right one: an already smooth left anchor keeps that handle.
    #[test]
    fn a_smooth_join_of_three_anchors_keeps_the_handle_the_middle_one_got() {
        let o = Point::ZERO;
        let left = Anchor { p: o, h_in: Point::new(-2.0, 0.0), h_out: o, kind: AnchorKind::Smooth };
        let right = Anchor { p: o, h_in: o, h_out: Point::new(0.0, 5.0), kind: AnchorKind::Corner };
        let mut sp = SubPath::new(vec![left, Anchor::corner(o), right, Anchor::corner(Point::new(10.0, 0.0))], false);
        assert_eq!(merge_coincident(&mut sp, |i| i < 3, Some(true)), 2);
        let a = sp.anchors[0];
        assert_eq!((a.h_in, a.h_out, a.kind), (Point::new(-2.0, 0.0), Point::new(10.0 / 3.0, 0.0), AnchorKind::Smooth));
        assert_eq!(sp.anchors.len(), 2);
    }

    /// Anchors merged within one closed path leave a ring of two anchors, and the smooth one follows
    /// the curves it got from the merged pair.
    #[test]
    fn a_smooth_merge_that_leaves_two_anchors_follows_the_curves() {
        let at = Point::new(90.0, 0.0);
        let arrives = Anchor { h_in: Point::new(90.0, -50.0), ..Anchor::corner(at) };
        let leaves = Anchor { h_out: Point::new(90.0, 50.0), ..Anchor::corner(at) };
        let mut sp = SubPath::new(vec![Anchor::corner(Point::ZERO), arrives, leaves], true);
        assert_eq!(merge_coincident(&mut sp, |i| i > 0, Some(true)), 1);
        let smooth = Anchor { p: at, h_in: Point::new(90.0, -30.0), h_out: Point::new(90.0, 30.0), kind: AnchorKind::Smooth };
        assert_eq!(sp.anchors.to_vec(), [Anchor::corner(Point::ZERO), smooth]);
    }

    /// Two merged pairs of one closed path leave a curve and a line between two anchors. Each anchor
    /// follows the two as they were, not as the other anchor's new handles would turn them.
    #[test]
    fn two_smooth_merges_on_one_path_follow_the_curves_as_they_were() {
        let (o, far) = (Point::ZERO, Point::new(90.0, 0.0));
        let leaves = Anchor { h_out: Point::new(0.0, 90.0), ..Anchor::corner(o) };
        let mut sp = SubPath::new(vec![Anchor::corner(o), leaves, Anchor::corner(far), Anchor::corner(far)], true);
        let ring = SubPath::new(vec![leaves, Anchor::corner(far)], true);
        assert_eq!(merge_coincident(&mut sp, |_| true, Some(true)), 2);
        let alone = [converted_point(&ring, 0, true).unwrap(), converted_point(&ring, 1, true).unwrap()];
        assert_eq!(sp.anchors.to_vec(), alone);
        assert_eq!(alone.map(|a| a.kind), [AnchorKind::Smooth; 2]);
    }

    /// A run across the seam of a closed path becomes one anchor that follows the curves the whole
    /// run had: joining its last two anchors first does not turn them.
    #[test]
    fn a_smooth_merge_across_the_seam_follows_the_curves_of_the_whole_run() {
        let (o, far) = (Point::ZERO, Point::new(90.0, 0.0));
        let leaves = Anchor { h_out: Point::new(0.0, 60.0), ..Anchor::corner(o) };
        let arrives = Anchor { h_in: Point::new(0.0, -60.0), ..Anchor::corner(o) };
        let mut sp = SubPath::new(vec![Anchor::corner(o), leaves, Anchor::corner(far), arrives], true);
        assert_eq!(merge_coincident(&mut sp, |i| i != 2, Some(true)), 2);
        let smooth = Anchor { p: o, h_in: Point::new(0.0, -30.0), h_out: Point::new(0.0, 30.0), kind: AnchorKind::Smooth };
        assert_eq!(sp.anchors.to_vec(), [smooth, Anchor::corner(far)]);
    }

    /// Both neighbors of an anchor without handles lie on it: their handles give the direction, and
    /// each new handle is a third of the way to the one on its side.
    #[test]
    fn a_smooth_anchor_on_its_neighbors_gets_handles_from_theirs() {
        let o = Point::ZERO;
        let other = Anchor { h_in: Point::new(0.0, 30.0), h_out: Point::new(0.0, -60.0), ..Anchor::corner(o) };
        let sp = SubPath::new(vec![Anchor::corner(o), other], true);
        let smooth = Anchor { p: o, h_in: Point::new(0.0, -20.0), h_out: Point::new(0.0, 10.0), kind: AnchorKind::Smooth };
        assert_eq!(converted_point(&sp, 0, true), Some(smooth));
    }

    /// An open path's end whose neighbor lies on it has one curve: that one gives the direction and
    /// its handle keeps its length, and the side without a curve has no handle.
    #[test]
    fn a_smooth_end_on_its_neighbor_follows_its_only_curve() {
        let o = Point::ZERO;
        let end = Anchor { h_in: Point::new(-9.0, 0.0), h_out: Point::new(0.0, 30.0), ..Anchor::corner(o) };
        let mut sp = SubPath::new(vec![end, Anchor::corner(o)], false);
        join_point(&mut sp, 0, true);
        assert_eq!(sp.anchors[0], Anchor { p: o, h_in: o, h_out: Point::new(0.0, 30.0), kind: AnchorKind::Smooth });
    }

    /// One long run of selected anchors on one another, open or closed, becomes one anchor.
    #[test]
    fn a_long_run_of_anchors_on_one_another_becomes_one() {
        for closed in [false, true] {
            for join_kind in [None, Some(false), Some(true)] {
                let anchors = (0..50_000).map(|i| Anchor::smooth(Point::ZERO, Point::new(1.0, i as f64))).collect();
                let sp = SubPath::new(anchors, closed);
                same_as_removal(&sp, &|_| true, join_kind);
                let mut ours = sp.clone();
                assert_eq!(merge_coincident(&mut ours, |_| true, join_kind), 49_999);
                assert_eq!((ours.anchors.len(), ours.closed), (1, closed));
            }
        }
    }

    /// A long selected run at the start of a path followed by as many anchors that stay: each
    /// anchor after the run moves once, not once per merged anchor.
    #[test]
    fn a_long_run_before_many_other_anchors_merges_in_one_pass() {
        let run = 300_000;
        let anchors = (0..run).map(|_| Anchor::corner(Point::ZERO)).chain((1..=run).map(|i| Anchor::corner(Point::new(i as f64, 1.0)))).collect();
        let mut sp = SubPath::new(anchors, false);
        ANCHOR_MOVES.set(0);
        assert_eq!(merge_coincident(&mut sp, |i| i < run, Some(false)), run - 1);
        assert_eq!(ANCHOR_MOVES.get(), run);
        assert_eq!(sp.anchors.len(), run + 1);
        assert_eq!(sp.anchors[0].p, Point::ZERO);
        assert_eq!(sp.anchors[1].p, Point::new(1.0, 1.0));
        assert_eq!(sp.anchors[run].p, Point::new(run as f64, 1.0));
    }
}
