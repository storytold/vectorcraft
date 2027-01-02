use std::collections::HashMap;

use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_tools::distort::start_warp_corner_axes;

use crate::cmd::DrawnGradients;
use crate::cmd::edit::{check_editable, not_editable};
use crate::cmd::oncanvas::holding;
use crate::history::Holds;

use super::{
    Affine, Arc, Document, DrawnRun, EngineError, Homography, Node, NodeId, NodeKind, PerspectiveGrid, Plane, Point, Rect, Result, Session,
    SymbolBoxes, Value, bad, bounds_in_perspective, check_numbers, check_switches, duplicate_in, finite_numbers, json, matrix_param, named_id,
    named_ids, number_or, ok, outermost, persp, point_param, points_by_member, project_node_with, refuse_symbol_part, selected_roots, str_param,
    switch_or,
};

// ---------- perspective grid ----------

/// The document's perspective grid (the default preset when none was defined); an error when the
/// document stores one that can't be read ([`PerspectiveGrid::unreadable`]).
pub(crate) fn grid_of(d: &Document) -> Result<PerspectiveGrid> {
    PerspectiveGrid::readable(d).map_err(EngineError::Other)
}

/// Write the grid into the document (`Document.unknown["perspectiveGrid"]`).
pub(crate) fn store_grid(d: &mut Document, g: &PerspectiveGrid) {
    g.store(d);
}

/// Whether `d` holds `g` (with `attached` cleared, as [`store_grid`] writes it): then storing `g`
/// changes nothing. A stored grid that leaves out a default or spells one out, as an imported one
/// may, is the same grid; one that lists attachments of its own is not.
pub(crate) fn grid_kept(d: &Document, g: &PerspectiveGrid) -> bool {
    let mut g = g.clone();
    g.attached.clear();
    let stored = d.unknown.get(persp::DOC_KEY).and_then(|v| serde_json::from_value::<PerspectiveGrid>(v.clone()).ok());
    stored.is_some_and(|stored| stored == g)
}

/// Whether `now` differs from `before` only in the view state of its perspective grid (whether it
/// shows, the active plane, the point Automatic Plane Positioning holds and the view options), the
/// changes [`silent`] makes without an undo step.
pub(crate) fn only_grid_view_changed(now: &Document, before: &Document) -> bool {
    let (a, b) = (now.unknown.get(persp::DOC_KEY), before.unknown.get(persp::DOC_KEY));
    if a == b {
        return false;
    }
    let (mut g, mut was) = (PerspectiveGrid::current(now), PerspectiveGrid::current(before));
    g.visible = was.visible;
    g.plane = was.plane;
    g.inferred = was.inferred;
    g.locked = was.locked;
    g.lock_station = was.lock_station;
    g.snap = was.snap;
    g.rulers = was.rulers;
    g.attached.clear();
    was.attached.clear();
    if serde_json::to_value(&g).ok() != serde_json::to_value(&was).ok() {
        return false;
    }
    let mut rest = now.clone();
    let mut normalized_before = before.clone();
    PerspectiveGrid::current(before).store(&mut normalized_before);
    match normalized_before.unknown.get(persp::DOC_KEY) {
        Some(v) => rest.unknown.insert(persp::DOC_KEY.to_string(), v.clone()),
        None => rest.unknown.remove(persp::DOC_KEY),
    };
    rest == normalized_before
}

/// Change view state of the grid without an undo step.
pub(crate) fn silent(s: &mut Session, f: impl FnOnce(&mut PerspectiveGrid)) -> Result<PerspectiveGrid> {
    let st = s.doc_mut()?;
    let mut g = grid_of(&st.doc)?;
    f(&mut g);
    store_grid(Arc::make_mut(&mut st.doc), &g);
    if let Some(it) = &mut st.interaction {
        // The document that a cancel goes back to keeps a grid that can't be read.
        if PerspectiveGrid::unreadable(&it.doc).is_none() {
            let before = Arc::as_ptr(&it.doc);
            store_grid(Arc::make_mut(&mut it.doc), &g);
            st.history.rebind_bookmarks(before, &it.doc);
        }
        it.revision = st.revision + 1;
    }
    st.revision += 1;
    Ok(g)
}

pub(super) fn grid_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.grid.set";
    let old = grid_of(&s.doc()?.doc)?;
    let g = old.merged(p).map_err(|e| bad(C, e))?;
    let reproject = switch_or(p, "reproject", false, C)?;
    // When the document holds this grid already, no object moves, and the document and its undo
    // history stay as they are.
    if grid_kept(&s.doc()?.doc, &g) {
        return Ok(g.definition_json());
    }
    let before = s.doc()?.doc.clone();
    let mut gradients = gradients_of_drag(s)?;
    let edited = s.edit("Define Perspective Grid", |d, _| {
        let boxes = before.node_boxes();
        if reproject {
            old.adopt_stored_attachments(d);
            let attached = persp::attached_roots(d);
            let corners = d.corner_placements(attached.iter().map(|(id, ..)| *id));
            for (id, plane, depth) in attached {
                let planes = Planes { from: old.homography_at(plane, depth), to: g.homography_at(plane, depth) };
                let h = planes.from.and_then(|h| h.inverse()).zip(planes.to);
                let m = h.and_then(|(hi, h)| h.checked_then_after(&hi));
                let m = m.ok_or_else(|| EngineError::Other("an object in perspective would leave the edited grid".into()))?;
                let symbols = boxes.of_subtree(d.node(id).ok_or(EngineError::NoNode(id))?);
                warp_checked(d, &Target { id, symbols, corners: &corners }, Some(&mut gradients), &m, planes)?;
            }
        }
        store_grid(d, &g);
        Ok(())
    });
    gradients.keep(s);
    edited?;
    Ok(g.definition_json())
}

pub(super) fn grid_show(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.grid.show";
    // A missing or null `visible` toggles the grid.
    let want = match p.get("visible") {
        None | Some(Value::Null) => None,
        Some(_) => Some(switch_or(p, "visible", false, C)?),
    };
    // A hidden grid holds no plane for Automatic Plane Positioning.
    let g = silent(s, |g| {
        g.visible = want.unwrap_or(!g.visible);
        if !g.visible {
            g.inferred = None;
        }
    })?;
    Ok(json!({ "visible": g.visible }))
}

pub(super) fn plane_set(s: &mut Session, p: &Value) -> Result<Value> {
    let plane = str_param(p, "plane").and_then(Plane::parse).ok_or_else(|| bad("perspective.plane.set", "plane must be left|right|ground|none"))?;
    // The new active plane passes through the point Automatic Plane Positioning holds, unless no
    // plane is active or that would put the plane behind the viewer.
    silent(s, |g| {
        g.plane = plane;
        if g.inferred.is_some() && (plane == Plane::None || g.validate().is_err()) {
            g.inferred = None;
        }
    })?;
    Ok(json!({ "plane": plane.id() }))
}

fn plane_param(g: &PerspectiveGrid, p: &Value, cmd: &str) -> Result<Plane> {
    fallback_plane(g, p, cmd)?.ok_or_else(|| EngineError::Other("no active perspective plane".into()))
}

/// The plane that `plane` of `p` names, or the active one, which objects outside perspective attach to.
/// `None` when that is no plane.
fn fallback_plane(g: &PerspectiveGrid, p: &Value, cmd: &str) -> Result<Option<Plane>> {
    let plane = match p.get("plane") {
        None | Some(Value::Null) => g.plane,
        Some(v) => v.as_str().and_then(Plane::parse).ok_or_else(|| bad(cmd, "plane must be left|right|ground"))?,
    };
    Ok(Some(plane).filter(|plane| *plane != Plane::None))
}

/// A saved edit uses the active plane for a non-string value and no fallback for an unknown plane name.
fn edit_fallback_plane(g: &PerspectiveGrid, p: &Value, cmd: &str) -> Result<Option<Plane>> {
    if crate::cmd::is_reading_saved_step() {
        let plane = match p.get("plane") {
            Some(Value::String(name)) => Plane::parse(name),
            _ => Some(g.plane),
        };
        return Ok(plane.filter(|plane| *plane != Plane::None));
    }
    fallback_plane(g, p, cmd)
}

enum TargetEdit {
    Copy,
    Release,
    Transform,
}

/// Whether the running command is a saved step, which keeps the choices it was recorded with. A command that a
/// filter plug-in calls in a replay is not: no choice of such a command is saved, so it runs as a live one.
fn plays_saved_step(s: &Session) -> bool {
    s.replaying() && s.keeps_notes()
}

/// Returns the outermost named targets in input order, or the selection's roots.
/// In-place edits check named objects and layers. Transforms also check the objects in each named layer.
fn roots(s: &Session, p: &Value, edit: TargetEdit, on_locked_artboard: bool, cmd: &str) -> Result<Vec<NodeId>> {
    let Some(v) = named_ids(p)? else { return selected_roots(s) };
    let d = &s.doc()?.doc;
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<NodeId> = v.into_iter().filter(|id| seen.insert(*id)).collect();
    if matches!(edit, TargetEdit::Copy) {
        return Ok(outermost(d, ids));
    }
    let objects = ids.iter().copied().filter(|id| d.node(*id).is_some_and(|n| !n.is_layer())).collect();
    check_perspective_editable(d, &outermost(d, objects), on_locked_artboard, cmd)?;

    if matches!(edit, TargetEdit::Release) {
        let layers: Vec<_> = ids.iter().copied().filter(|id| d.node(*id).is_some_and(|n| n.is_layer())).collect();
        check_editable(d, &layers, cmd)?;
        return Ok(outermost(d, ids));
    }

    let ids = outermost(d, ids);
    let mut layer_targets = Vec::new();
    for layer in ids.iter().filter_map(|id| d.node(*id)).filter(|n| n.is_layer()) {
        layer_targets.push(layer.id);
        layer_targets.extend(layer.layer_art(false));
    }
    if !layer_targets.is_empty() {
        check_editable(d, &layer_targets, cmd)?;
    }
    Ok(ids)
}

/// Checks named objects and their ancestors, allowing a locked artboard only when requested.
fn check_perspective_editable(d: &Document, ids: &[NodeId], on_locked_artboard: bool, cmd: &str) -> Result<()> {
    if !on_locked_artboard {
        return check_editable(d, ids, cmd);
    }
    for &id in ids {
        if d.ancestry(id).is_some_and(|a| a.iter().any(|i| d.node(*i).is_some_and(|n| !n.visible || n.locked))) {
            return Err(not_editable(cmd, id));
        }
    }
    Ok(())
}

/// The objects an edit of a selection in perspective acts on, and the ones it leaves as they are
/// ([`PerspectiveGrid::left_out`]).
type Edited = (Vec<NodeId>, Vec<NodeId>);

/// Whether an edit of the selection leaves out the objects past the horizon: `skipPastHorizon` in `p`, else
/// true. A saved step without it edits them, as steps did before they left any out.
fn skips_past_horizon(s: &Session, p: &Value, command: &str) -> Result<bool> {
    switch_or(p, "skipPastHorizon", !plays_saved_step(s), command)
}

/// Keep in the journal whether an edit of the selection skips the objects past the horizon, also when none is
/// selected: the step may be played on another selection. An edit of named objects has no such choice.
fn note_skip(s: &mut Session, p: &Value, skip: bool) -> Result<()> {
    if named_ids(p)?.is_none() {
        s.note_journal("skipPastHorizon", json!(skip));
    }
    Ok(())
}

/// The `targets` of a selection, split into the edited ones and, with `skip`, the ones left as they are.
fn split_left_out(d: &Document, mut targets: Vec<NodeId>, skip: bool) -> Result<Edited> {
    let left = if skip { grid_of(d)?.left_out(d, &targets) } else { vec![] };
    let out: std::collections::HashSet<_> = left.iter().copied().collect();
    targets.retain(|id| !out.contains(id));
    Ok((targets, left))
}

/// `ids`, which are what [`roots`] gives, split. Named objects are all edited. If a member in
/// perspective is left out, replace its promoted compound root with the surviving member targets.
/// Drop roots inside left-out targets. Keep the roots in paint order and report every target left out.
fn moved_roots(s: &Session, p: &Value, mut ids: Vec<NodeId>, skip: bool) -> Result<Edited> {
    if !skip || named_ids(p)?.is_some() {
        return Ok((ids, vec![]));
    }
    let st = s.doc()?;
    let d = &st.doc;
    let (edited, left) = split_left_out(d, grid_of(d)?.selection_targets(d, &st.selection.objects), true)?;
    if !left.is_empty() {
        let paths = d.index_paths(ids.iter().chain(&edited).chain(&left).copied());
        let roots: std::collections::HashMap<_, _> = ids.iter().filter_map(|id| Some((paths.get(id)?.as_slice(), *id))).collect();
        // The root that holds a target, or is it.
        let root_of = |id: &NodeId| paths.get(id).and_then(|path| (1..=path.len()).find_map(|n| roots.get(&path[..n]).copied()));
        let stays: std::collections::HashSet<_> = left.iter().filter_map(root_of).collect();
        let left_paths: std::collections::HashSet<_> = left.iter().filter_map(|id| paths.get(id).map(Vec::as_slice)).collect();
        ids.retain(|id| !stays.contains(id) && paths.get(id).is_none_or(|path| (1..path.len()).all(|n| !left_paths.contains(&path[..n]))));
        ids.extend(edited.into_iter().filter(|id| root_of(id).is_some_and(|root| stays.contains(&root))));
        ids.sort_unstable_by_key(|id| paths.get(id));
    }
    Ok((ids, left))
}

/// Named roots, which are `given` by [`roots`] and all edited, or the selection's perspective targets
/// in paint order, split.
fn edited_roots(s: &Session, p: &Value, given: Vec<NodeId>, skip: bool) -> Result<Edited> {
    if named_ids(p)?.is_some() {
        return Ok((given, vec![]));
    }
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    let targets = grid_of(&st.doc)?.selection_targets(&st.doc, &st.selection.objects);
    split_left_out(&st.doc, st.doc.paint_order(targets), skip)
}

/// `reply` with the objects in `out`, which the edit left as they are, in `skipped` and a `warning`,
/// which the status bar shows.
fn with_left_out(mut reply: Value, out: &[NodeId]) -> Value {
    if let Some(warning) = persp::left_out_message(out.len()) {
        reply["skipped"] = json!(out.iter().map(|id| json!({"id": id.0, "reason": "past the horizon"})).collect::<Vec<_>>());
        reply["warning"] = json!(warning);
    }
    reply
}

/// Where an object that [`warp_checked`] maps lies: the homographies of the plane it is on already, if
/// any, and of the plane it goes onto.
struct Planes {
    from: Option<Homography>,
    to: Option<Homography>,
}

/// The [`Document::corner_placements`] of the objects an edit maps.
type Corners = HashMap<NodeId, Affine>;

/// An object that an edit maps.
struct Target<'a> {
    id: NodeId,
    /// Measures the symbol instances of the object.
    symbols: &'a SymbolBoxes<'a>,
    /// The [`Corners`] of the edit's objects before it changes the first.
    corners: &'a Corners,
}

/// The gradients for an edit of objects in perspective, which the previews of a drag share
/// ([`DrawnGradients::of`]). When the grid lists attachments of its own ([`stores_attachments`]), each
/// edit puts them on new copies of the objects, so the previews share nothing.
fn gradients_of_drag(s: &mut Session) -> Result<DrawnGradients> {
    Ok(if stores_attachments(&s.doc()?.doc) { DrawnGradients::default() } else { DrawnGradients::of(s) })
}

/// Map object `target` with `h` (type and symbols in perspective keep their art and are drawn through it)
/// onto the plane `planes.to`, failing if any point would leave the plane's visible side or a
/// projection would not be finite. An object moved as a whole goes by the derivative of `h` at its
/// center, which can take a corner of its box past the horizon although `h` does not, so the points of
/// the mapped object are checked on the plane as well. A member of it that reached past the horizon of
/// `planes.from` before, as a grid change can leave it, needs no place there after the edit either.
/// `gradients` pins the gradients of the object where its effects draw them. It is `None` for an object
/// whose gradients are pinned already and for a document that is only measured.
fn warp_checked(d: &mut Document, target: &Target, gradients: Option<&mut DrawnGradients>, h: &Homography, planes: Planes) -> Result<()> {
    let Target { id, symbols, corners } = *target;
    let n = match gradients {
        Some(gradients) => gradients.node_for_warp(d, id),
        None => d.node_mut(id),
    };
    let n = n.ok_or(EngineError::NoNode(id))?;
    if let Some(placement) = corners.get(&id) {
        start_warp_corner_axes(n, *placement, Some(h));
    }
    let [from, to] = [planes.from, planes.to].map(|h| h.and_then(|h| h.inverse()));
    let before = from.map(|hi| members_in_front(n, symbols, &hi)).unwrap_or_default();
    let stays = |n: &Node, hi: &Homography| {
        let after = members_in_front(n, symbols, hi);
        after.iter().enumerate().all(|(i, in_front)| *in_front || before.get(i) == Some(&false))
    };
    let maps = members_in_front(n, symbols, h).iter().all(|in_front| *in_front);
    if maps && project_node_with(n, h, Some(symbols)) && to.is_some_and(|hi| stays(n, &hi)) {
        return Ok(());
    }
    Err(EngineError::Other("the object would cross the horizon of the perspective plane".into()))
}

/// Whether `h` maps every point of each member of `n` ([`points_by_member`]) in front of the viewer.
fn members_in_front(n: &Node, symbols: &SymbolBoxes, h: &Homography) -> Vec<bool> {
    points_by_member(n, symbols).iter().map(|points| points.iter().all(|q| h.apply(*q).is_some())).collect()
}

/// The geometric bounds of `id`, with symbol instances measured by their art from `symbols`
/// ([`bounds_in_perspective`]).
fn bounds_of(d: &Document, symbols: &SymbolBoxes, id: NodeId) -> Result<Rect> {
    let n = d.node(id).ok_or(EngineError::NoNode(id))?;
    bounds_in_perspective(n, symbols).ok_or_else(|| EngineError::Other("the object has no geometry".into()))
}

/// The ends of the line or arc `id` that `command` drew: its first two anchors, which are where the
/// command's params put them whichever way it runs. `None` for the other shapes, and for a line or
/// an arc whose ends are too close for [`PerspectiveGrid::attach_ends_homography`] to tell a direction.
fn drawn_ends(d: &Document, id: NodeId, command: &str) -> Option<[Point; 2]> {
    if !matches!(command, "shape.line" | "shape.arc") {
        return None;
    }
    let NodeKind::Path { path, .. } = &d.node(id)?.kind else { return None };
    let anchors = &path.subpaths.first()?.anchors;
    let (a, b) = (anchors.first()?.p, anchors.get(1)?.p);
    (a.distance(b) > 2e-6).then_some([a, b])
}

fn object_beyond_horizon() -> EngineError {
    EngineError::Other("the object is beyond the plane's horizon".into())
}

/// Whether `id` is an object in the document that is in perspective on `plane` already.
fn on_plane(d: &Document, g: &PerspectiveGrid, id: NodeId, plane: Plane) -> bool {
    d.node(id).is_some() && g.attachment_of(d, id).is_some_and(|(pl, _)| pl == plane)
}

/// Attach `target` to `plane`: projected by `map`, else by the map that keeps its proportions and its
/// bounds' top-left corner ([`PerspectiveGrid::keep_shape_homography`]). Without `map`, an object
/// already on `plane` stays where it is, at its own depth. `gradients` is as in [`warp_checked`].
fn attach_in(
    d: &mut Document,
    target: &Target,
    gradients: Option<&mut DrawnGradients>,
    g: &mut PerspectiveGrid,
    plane: Plane,
    map: Option<Homography>,
) -> Result<()> {
    let id = target.id;
    if map.is_none() && on_plane(d, g, id, plane) {
        g.attached.insert(id.0.to_string(), plane);
        return Ok(());
    }
    let m = match map {
        Some(m) => m,
        None => g.keep_shape_homography(plane, bounds_of(d, target.symbols, id)?).ok_or_else(object_beyond_horizon)?,
    };
    warp_checked(d, target, gradients, &m, Planes { from: None, to: g.homography(plane) })?;
    persp::set_attachment(d.node_mut(id).ok_or(EngineError::NoNode(id))?, plane, g.offset(plane));
    g.attached.insert(id.0.to_string(), plane);
    Ok(())
}

pub(super) fn attach(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.attach";
    let on_locked_artboard = switch_or(p, "onLockedArtboard", false, C)?;
    let ids = roots(s, p, TargetEdit::Transform, on_locked_artboard, C)?;
    let mut g = grid_of(&s.doc()?.doc)?;
    let plane = plane_param(&g, p, C)?;
    // With no object to attach, or only objects on that plane already, when the document holds the
    // grid already, the document and its undo history stay as they are.
    let d = &s.doc()?.doc;
    if ids.iter().all(|id| on_plane(d, &g, *id, plane)) && grid_kept(d, &g) {
        if !ids.is_empty() {
            crate::cmd::perspgrid::plane_positioning_used(s, plane)?;
        }
        return Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "plane": plane.id() }));
    }
    let before = s.doc()?.doc.clone();
    s.edit("Attach to Active Plane", |d, _| {
        let boxes = before.node_boxes();
        let corners = d.corner_placements(ids.iter().copied());
        let mut gradients = DrawnGradients::default();
        for &id in &ids {
            let symbols = boxes.of_subtree(d.node(id).ok_or(EngineError::NoNode(id))?);
            attach_in(d, &Target { id, symbols, corners: &corners }, Some(&mut gradients), &mut g, plane, None)?;
        }
        store_grid(d, &g);
        Ok(())
    })?;
    if !ids.is_empty() {
        crate::cmd::perspgrid::plane_positioning_used(s, plane)?;
    }
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "plane": plane.id() }))
}

pub(super) fn release(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = roots(s, p, TargetEdit::Release, false, "perspective.release")?;
    let mut g = grid_of(&s.doc()?.doc)?;
    // When releasing leaves every object as it is (none is in perspective) and the document holds
    // the grid already, the document and its undo history stay as they are.
    let d = &s.doc()?.doc;
    let unchanged = |id: &NodeId| {
        d.node(*id).is_none_or(|n| {
            let mut released = n.clone();
            persp::release(&mut released);
            released == *n
        })
    };
    if ids.iter().all(unchanged) && grid_kept(d, &g) {
        return ok();
    }
    s.edit("Release with Perspective", |d, _| {
        for id in &ids {
            g.attached.remove(&id.0.to_string());
            if let Some(n) = d.node_mut(*id) {
                persp::release(n);
            }
        }
        store_grid(d, &g);
        Ok(())
    })?;
    ok()
}

/// One object's share of a perspective edit: the page map for an object on `plane` at `depth`, and
/// the depth it ends at.
type PerspStep<'a> = &'a dyn Fn(&PerspectiveGrid, Plane, f64) -> Result<(Homography, f64)>;

/// Where an object is in perspective: its plane and depth.
type Attached = (Plane, f64);

fn beyond_horizon() -> EngineError {
    EngineError::Other("the pointer is beyond the plane's horizon".into())
}

/// Whether the grid stored in `d` lists attachments of its own, as grids stored before attachments
/// were kept on the objects do ([`PerspectiveGrid::adopt_stored_attachments`]).
fn stores_attachments(d: &Document) -> bool {
    !PerspectiveGrid::current(d).attached.is_empty()
}

/// Edit objects in perspective (one undo step `label`): with `copy` their duplicates (which stay
/// attached), each mapped by `step` for its own plane and depth; objects not in perspective attach
/// to `fallback` first. → the edited objects and where the first one was (plane, depth). In an
/// interaction whose document is still its snapshot, the duplicates are the copies the interaction
/// keeps ([`super::object::preview_copies`]), unless the snapshot's grid lists attachments of its
/// own ([`stores_attachments`]).
fn persp_edit(
    s: &mut Session,
    label: &str,
    ids: &[NodeId],
    fallback: Option<Plane>,
    copy: bool,
    step: PerspStep,
) -> Result<(Vec<NodeId>, Option<Attached>)> {
    if ids.is_empty() {
        return Err(EngineError::Other("select the objects to transform in perspective".into()));
    }
    let d = &s.doc()?.doc;
    for &id in ids {
        d.node(id).ok_or(EngineError::NoNode(id))?;
    }
    let mut g = grid_of(d)?;
    // An object not in perspective yet attaches to `fallback` where that plane is now.
    let attaches = fallback.filter(|_| ids.iter().any(|id| g.attachment_of(d, *id).is_none()));
    let kept = if copy && !stores_attachments(&s.doc()?.doc) { crate::cmd::object::preview_copies(s, ids, false, false)? } else { None };
    let before = s.doc()?.doc.clone();
    let mut gradients = gradients_of_drag(s)?;
    let edited = s.edit(label, |d, sel| {
        let boxes = before.node_boxes();
        g.adopt_stored_attachments(d);
        let targets = match &kept {
            // The document becomes the snapshot with the kept copies, not yet mapped, and the loop
            // below maps only the copies.
            Some(k) => {
                *d = Document::clone(&k.doc);
                sel.clone_from(&k.selection);
                k.ids.clone()
            }
            None if copy => duplicate_in(d, sel, ids, Affine::IDENTITY)?,
            None => ids.to_vec(),
        };
        let mut first = None;
        let corners = d.corner_placements(targets.iter().copied());
        for &id in &targets {
            let symbols = boxes.of_subtree(d.node(id).ok_or(EngineError::NoNode(id))?);
            let target = Target { id, symbols, corners: &corners };
            // Attaching an object pins its gradients, so the map after it has none to pin.
            let (plane, depth, to_pin) = match g.attachment_of(d, id) {
                Some((plane, depth)) => (plane, depth, Some(&mut gradients)),
                None => {
                    let pl = fallback.ok_or_else(|| EngineError::Other("the object isn't on a perspective plane".into()))?;
                    attach_in(d, &target, Some(&mut gradients), &mut g, pl, None)?;
                    (pl, g.offset(pl), None)
                }
            };
            first.get_or_insert((plane, depth));
            let from = g.homography_at(plane, depth);
            let (h, depth) = step(&g, plane, depth)?;
            warp_checked(d, &target, to_pin, &h, Planes { from, to: g.homography_at(plane, depth) })?;
            persp::set_attachment(d.node_mut(id).ok_or(EngineError::NoNode(id))?, plane, depth);
        }
        store_grid(d, &g);
        Ok((targets, first))
    });
    gradients.keep(s);
    let edited = edited?;
    if let Some(plane) = attaches {
        crate::cmd::perspgrid::plane_positioning_used(s, plane)?;
    }
    Ok(edited)
}

/// Where the first of `ids` is in perspective (its plane and depth) when `ids` is not empty, every one
/// of them is in perspective already, `still` holds for each one's plane and depth, and the document
/// holds the grid already; None otherwise.
fn unmoved(s: &Session, ids: &[NodeId], still: impl Fn(&PerspectiveGrid, Plane, f64) -> bool) -> Result<Option<Attached>> {
    let d = &s.doc()?.doc;
    let g = grid_of(d)?;
    if ids.is_empty() || !grid_kept(d, &g) {
        return Ok(None);
    }
    let at: Option<Vec<Attached>> = ids.iter().map(|id| g.attachment_of(d, *id).filter(|(pl, depth)| still(&g, *pl, *depth))).collect();
    Ok(at.and_then(|at| at.first().copied()))
}

/// Remember `again` (`perspective.transform` params) for Object › Transform › Transform Again, once
/// the drag that made it is committed. `edited`: the move changed the document, so the history
/// state it made repeats it ([`crate::history::TransformAgain::record_step`]).
fn record_again(s: &mut Session, again: Value, edited: bool) -> Result<()> {
    let in_batch = s.batch_stash.is_some();
    let st = s.doc_mut()?;
    if let Some(it) = &mut st.interaction {
        it.perspective_again = Some(again.clone());
    }
    crate::history::TransformAgain::record_step(st, in_batch, edited, None, Some(again));
    Ok(())
}

/// `d` with each of `ids` that is not in perspective attached to `fallback` as [`persp_edit`] attaches
/// it; `d` itself when every one is in perspective already, there is no `fallback`, or one of them
/// cannot attach.
fn with_fallback<'a>(d: &'a Document, ids: &[NodeId], fallback: Option<Plane>) -> Result<std::borrow::Cow<'a, Document>> {
    let mut g = grid_of(d)?;
    let loose: Vec<NodeId> = ids.iter().copied().filter(|id| g.attachment_of(d, *id).is_none()).collect();
    let Some(plane) = fallback.filter(|_| !loose.is_empty()) else { return Ok(std::borrow::Cow::Borrowed(d)) };
    let boxes = d.node_boxes();
    let mut out = d.clone();
    let corners = d.corner_placements(loose.iter().copied());
    for id in loose {
        let Some(node) = d.node(id) else { return Ok(std::borrow::Cow::Borrowed(d)) };
        let target = Target { id, symbols: boxes.of_subtree(node), corners: &corners };
        if attach_in(&mut out, &target, None, &mut g, plane, None).is_err() {
            return Ok(std::borrow::Cow::Borrowed(d));
        }
    }
    Ok(std::borrow::Cow::Owned(out))
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

/// A plane-space affine map as `perspective.transform`'s `matrix` param.
fn matrix_json(m: Affine) -> Value {
    json!(m.as_coeffs())
}

pub(super) fn persp_move(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.move";
    let (perp, copy) = (switch_or(p, "perpendicular", false, C)?, switch_or(p, "copy", false, C)?);
    let on_locked_artboard = switch_or(p, "onLockedArtboard", false, C)?;
    let skip = skips_past_horizon(s, p, C)?;
    let edit = if copy { TargetEdit::Copy } else { TargetEdit::Transform };
    let given = roots(s, p, edit, on_locked_artboard, C)?;
    let (ids, left) = moved_roots(s, p, given, skip)?;
    let from = point_param(p, "from").ok_or_else(|| bad(C, "missing from"))?;
    let to = point_param(p, "to").ok_or_else(|| bad(C, "missing to"))?;
    if ![from.x, from.y, to.x, to.y].iter().all(|v| v.is_finite()) {
        return Err(bad(C, "from and to must be finite"));
    }
    let fallback = edit_fallback_plane(&grid_of(&s.doc()?.doc)?, p, C)?;
    let constrain = switch_or(p, "constrain", false, C)?;
    // `snap_fix` uses Snap to Grid's setting for a `snap` that is not true or false.
    check_switches(p, &["snap"], C)?;
    // Shift and Snap to Grid read the objects as they are once those not in perspective are attached.
    let doc = if perp { std::borrow::Cow::Borrowed(&*s.doc()?.doc) } else { with_fallback(&s.doc()?.doc, &ids, fallback)? };
    // Shift: the constrained end point, read on the first object's plane and depth.
    let snap_to = if constrain && !perp {
        let doc = &*doc;
        let g = grid_of(doc)?;
        g.plane_bounds(doc, &ids)
            .and_then(|(plane, depth, _)| {
                let h = g.homography_at(plane, depth)?;
                let start = h.inverse()?.apply(from)?;
                let delta = g.plane_delta(plane, depth, from, to)?;
                h.apply(start + vectorcraft_tools::distort::perspective::constrain_move_delta(delta).1)
            })
            .unwrap_or(to)
    } else {
        to
    };
    // With Snap to Grid, every object on the first one's plane, at any depth, moves by the first
    // one's plane-space offset and its correction, so the objects keep their spacing on the plane.
    let fix = if perp {
        None
    } else {
        let g = grid_of(&doc)?;
        crate::cmd::perspgrid::snap_fix(&doc, &g, &ids, p, (from, snap_to))
            .and_then(|(plane, depth, correction)| Some((plane, g.plane_delta(plane, depth, from, to)?, correction)))
    };
    drop(doc);
    let snapped = move |pl: Plane, raw: craft_geom::Vec2| {
        let raw = fix.filter(|f| f.0 == pl).map_or(raw, |f| f.1);
        let (direction, dv) =
            if constrain { vectorcraft_tools::distort::perspective::constrain_move_delta(raw) } else { (craft_geom::Vec2::ZERO, raw) };
        dv + fix.filter(|f| f.0 == pl).map_or(craft_geom::Vec2::ZERO, |f| {
            if !constrain {
                return f.2;
            }
            if direction.x.abs() < 1e-12 {
                return craft_geom::Vec2::new(0.0, f.2.y);
            }
            if direction.y.abs() < 1e-12 {
                return craft_geom::Vec2::new(f.2.x, 0.0);
            }
            let (correction, axis) =
                if f.2.x == 0.0 || (f.2.y != 0.0 && f.2.y.abs() < f.2.x.abs()) { (f.2.y, direction.y) } else { (f.2.x, direction.x) };
            direction * (correction / axis)
        })
    };
    // In-plane: the plane-space offset under the pointer; perpendicular: the depth it reaches.
    let step = |g: &PerspectiveGrid, pl: Plane, depth: f64| -> Result<(Homography, f64)> {
        if perp {
            let to_depth = g.depth_at(pl, depth, from, to).ok_or_else(beyond_horizon)?;
            Ok((g.transform_map(pl, depth, Affine::IDENTITY, to_depth - depth).ok_or_else(beyond_horizon)?, to_depth))
        } else {
            let dv = snapped(pl, g.plane_delta(pl, depth, from, to).ok_or_else(beyond_horizon)?);
            Ok((g.transform_map(pl, depth, Affine::translate(dv), 0.0).ok_or_else(beyond_horizon)?, depth))
        }
    };
    let label = if copy { "Copy in Perspective" } else { "Move in Perspective" };
    // When no object moves more than 1e-9 pt along its plane's axes or its normal (Snap to Grid
    // included) and there is no copy, the document and its undo history stay as they are.
    let still = |g: &PerspectiveGrid, pl: Plane, depth: f64| {
        if perp {
            g.depth_at(pl, depth, from, to).is_some_and(|d| (d - depth).abs() <= 1e-9)
        } else {
            g.plane_delta(pl, depth, from, to).map(|dv| snapped(pl, dv)).is_some_and(|dv| dv.x.abs() <= 1e-9 && dv.y.abs() <= 1e-9)
        }
    };
    let first_still = if copy { None } else { unmoved(s, &ids, still)? };
    let (targets, first) = match first_still {
        Some(at) => (ids, Some(at)),
        None => persp_edit(s, label, &ids, fallback, copy, &step)?,
    };
    // Transform Again repeats the first object's move, and the identity when no object moved.
    if let Some((pl, depth)) = first {
        let g = grid_of(&s.doc()?.doc)?;
        let again = match perp {
            _ if first_still.is_some() => Some(json!({"matrix": matrix_json(Affine::IDENTITY), "copy": copy})),
            true => g.depth_at(pl, depth, from, to).map(|d| json!({"matrix": matrix_json(Affine::IDENTITY), "depth": d - depth, "copy": copy})),
            false => g.plane_delta(pl, depth, from, to).map(|dv| json!({"matrix": matrix_json(Affine::translate(snapped(pl, dv))), "copy": copy})),
        };
        if let Some(a) = again {
            record_again(s, a, first_still.is_none())?;
        }
    }
    note_skip(s, p, skip)?;
    Ok(with_left_out(ids_json(&targets), &left))
}

/// Named edit targets or selection roots on the plane of the perspective box, as determined by
/// [`PerspectiveGrid::resized_together`]. With no box, use all those targets or roots. `given` is
/// what [`roots`] gives.
fn roots_on_one_plane(s: &Session, p: &Value, given: Vec<NodeId>, skip: bool) -> Result<Edited> {
    let named = named_ids(p)?;
    let st = s.doc()?;
    let d = &st.doc;
    // The order named or selected gives the plane of the perspective box.
    let g = grid_of(d)?;
    if let Some(named) = named {
        // Preserve unknown IDs so the transform rejects them.
        if named.iter().any(|id| d.node(*id).is_none()) {
            return Ok((given, vec![]));
        }
        return Ok((g.resized_together(d, &named).unwrap_or_else(|| g.edit_targets(d, &named)), vec![]));
    }
    let (mut ids, left) = edited_roots(s, p, given, skip)?;
    let listed = g.selection_targets(d, &st.selection.objects);
    if let Some(kept) = g.resized_together(d, &listed) {
        let kept: std::collections::HashSet<_> = kept.into_iter().collect();
        ids.retain(|id| kept.contains(id));
    }
    Ok((ids, left))
}

pub(super) fn persp_transform(s: &mut Session, p: &Value) -> Result<Value> {
    apply_transform(s, p, false)
}

/// `perspective.transform`. With `repeat_edited_roots`, a transform on every plane takes [`edited_roots`]
/// instead of [`moved_roots`], as the drag or the nudge that Transform Again repeats did.
fn apply_transform(s: &mut Session, p: &Value, repeat_edited_roots: bool) -> Result<Value> {
    const C: &str = "perspective.transform";
    let m = matrix_param(p, "matrix").ok_or_else(|| bad(C, "missing matrix [a,b,c,d,e,f]"))?;
    let dz = number_or(p, "depth", 0.0, C)?;
    if !m.as_coeffs().iter().all(|v| v.is_finite()) || m.determinant().abs() < 1e-12 || !dz.is_finite() {
        return Err(bad(C, "matrix must be finite and invertible, depth finite"));
    }
    // A scale of the selection leaves out the objects on other planes. The choice is recorded in the
    // journal, and a saved step without it (recorded before scales did so) takes every object.
    let [a, b, c, d, ..] = m.as_coeffs();
    let scales_selection = named_ids(p)?.is_none() && [a, b, c, d] != [1.0, 0.0, 0.0, 1.0];
    let one_plane = switch_or(p, "onePlane", scales_selection && !plays_saved_step(s), C)?;
    let copy = switch_or(p, "copy", false, C)?;
    let skip = skips_past_horizon(s, p, C)?;
    let edit = if copy { TargetEdit::Copy } else { TargetEdit::Transform };
    let given = roots(s, p, edit, false, C)?;
    let (ids, left) = if one_plane {
        let edited = roots_on_one_plane(s, p, given, skip)?;
        s.note_journal("onePlane", json!(true));
        edited
    } else if repeat_edited_roots {
        // Kept also when the ordinary selection roots are the same objects now: the step may be played on
        // another selection.
        s.note_journal("onePlane", json!(false));
        edited_roots(s, p, given, skip)?
    } else {
        moved_roots(s, p, given, skip)?
    };
    note_skip(s, p, skip)?;
    let fallback = edit_fallback_plane(&grid_of(&s.doc()?.doc)?, p, C)?;
    let step = |g: &PerspectiveGrid, pl: Plane, depth: f64| -> Result<(Homography, f64)> {
        let to = depth + dz;
        if to.abs() > persp::MAX_DEPTH {
            return Err(EngineError::Other("the objects would leave the grid".into()));
        }
        Ok((g.transform_map(pl, depth, m, dz).ok_or_else(beyond_horizon)?, to))
    };
    // An identity without a copy moves no object that is in perspective already: then the document
    // and its undo history stay as they are, and Transform Again repeats the identity.
    let identity = !copy && m == Affine::IDENTITY && dz == 0.0;
    let still = identity && unmoved(s, &ids, |g, pl, depth| g.transform_map(pl, depth, m, dz).is_some())?.is_some();
    let targets = if still {
        ids
    } else {
        persp_edit(s, if copy { "Copy in Perspective" } else { "Transform in Perspective" }, &ids, fallback, copy, &step)?.0
    };
    record_again(s, json!({"matrix": matrix_json(m), "depth": dz, "copy": copy, "onePlane": one_plane}), !still)?;
    Ok(with_left_out(ids_json(&targets), &left))
}

/// Repeat a plane-space transform, using its `onePlane` choice unless overridden. The selected objects
/// past the horizon stay out unless `given` turns `skipPastHorizon` off.
pub(crate) fn transform_again(s: &mut Session, again: &Value, given: &Value) -> Result<Value> {
    let one_plane = switch_or(given, "onePlane", again["onePlane"] == true, "object.transformAgain")?;
    let skip = skips_past_horizon(s, given, "object.transformAgain")?;
    let mut p = again.clone();
    if let Some(o) = p.as_object_mut() {
        o.remove("ids");
        o.insert("onePlane".into(), json!(one_plane));
        o.insert("skipPastHorizon".into(), json!(skip));
    }
    // Saved repeats without a choice used ordinary selection roots on multiple planes.
    let legacy_roots = plays_saved_step(s) && given.get("onePlane").is_none_or(Value::is_null);
    apply_transform(s, &p, !legacy_roots)
}

pub(super) fn plane_move(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.plane.move";
    check_numbers(p, &["offset", "by"], C)?;
    let old = grid_of(&s.doc()?.doc)?;
    let plane = plane_param(&old, p, C)?;
    // A plane that Automatic Plane Positioning holds moves from where it is held, and the move
    // places it there for good: the moved grid holds no plane (undoing the move holds it again).
    let held = old.inferred;
    let from = old.offset(plane);
    let to = match (p.get("offset").and_then(Value::as_f64), p.get("by").and_then(Value::as_f64)) {
        (Some(o), _) => o,
        (None, Some(b)) => from + b,
        (None, None) => return Err(bad(C, "give offset or by")),
    };
    // A saved step with a value of another type moves the plane alone, as when it was recorded.
    let objects = if crate::cmd::is_reading_saved_step() && !p["objects"].is_string() {
        "none"
    } else {
        crate::cmd::object::choice(p, C, "objects", &["none", "move", "copy"])?.unwrap_or("none")
    };
    let mut g = PerspectiveGrid { inferred: None, ..old.clone() };
    g.set_offset(plane, to);
    g.validate().map_err(|e| bad(C, e))?;
    let label = match objects {
        "copy" => "Move Plane and Copy Objects",
        "move" => "Move Plane and Objects",
        _ => "Move Plane",
    };
    // The objects on the plane where it was (not those moved off it along its normal).
    let on_plane = |d: &Document| -> Vec<NodeId> {
        let editable = d.editable();
        persp::attached_roots(d)
            .into_iter()
            .filter(|(id, pl, depth)| *pl == plane && (depth - from).abs() < 1e-6 && editable(*id))
            .map(|(id, ..)| id)
            .collect()
    };
    // A plane moved to where it is, with its objects or without them, moves nothing: when the
    // document holds the grid already, the document and its undo history stay as they are (a
    // plane held where it was placed stays held).
    if to == from && objects != "copy" && grid_kept(&s.doc()?.doc, &PerspectiveGrid { inferred: held, ..g.clone() }) {
        let ids = if objects == "move" { on_plane(&s.doc()?.doc) } else { vec![] };
        return Ok(json!({ "plane": plane.id(), "offset": to, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }));
    }
    // In an interaction whose document is still its snapshot, the copies of the objects on the
    // plane are the copies the interaction keeps (`preview_copies`), unless the snapshot's grid
    // lists attachments of its own (`stores_attachments`).
    let kept = if objects == "copy" && s.in_interaction() && !stores_attachments(&s.doc()?.doc) {
        let on = on_plane(&s.doc()?.doc);
        crate::cmd::object::preview_copies(s, &on, false, false)?
    } else {
        None
    };
    let before = s.doc()?.doc.clone();
    let mut gradients = gradients_of_drag(s)?;
    let ids = s.edit(label, |d, sel| {
        let boxes = before.node_boxes();
        old.adopt_stored_attachments(d);
        let mut ids = vec![];
        if objects != "none" {
            ids = match &kept {
                // The document becomes the snapshot with the kept copies, not yet moved, and the
                // loop below moves only the copies.
                Some(k) => {
                    *d = Document::clone(&k.doc);
                    sel.clone_from(&k.selection);
                    k.ids.clone()
                }
                None => {
                    let on = on_plane(d);
                    if objects == "copy" { duplicate_in(d, sel, &on, Affine::IDENTITY)? } else { on }
                }
            };
            let m = old.transform_map(plane, from, Affine::IDENTITY, to - from).ok_or_else(beyond_horizon)?;
            let corners = d.corner_placements(ids.iter().copied());
            for &id in &ids {
                let planes = Planes { from: old.homography_at(plane, from), to: old.homography_at(plane, to) };
                let symbols = boxes.of_subtree(d.node(id).ok_or(EngineError::NoNode(id))?);
                warp_checked(d, &Target { id, symbols, corners: &corners }, Some(&mut gradients), &m, planes)?;
                persp::set_attachment(d.node_mut(id).ok_or(EngineError::NoNode(id))?, plane, to);
            }
        }
        store_grid(d, &g);
        Ok(ids)
    });
    gradients.keep(s);
    let ids = ids?;
    Ok(json!({ "plane": plane.id(), "offset": to, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

pub(super) fn plane_match(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let id =
        named_id(p)?.or_else(|| st.selection.objects.first().copied()).ok_or_else(|| EngineError::Other("select an object in perspective".into()))?;
    let mut g = grid_of(&st.doc)?;
    let (plane, depth) = g.attachment_of(&st.doc, id).ok_or_else(|| EngineError::Other("the object isn't in perspective".into()))?;
    // The moved grid holds no plane for Automatic Plane Positioning (undoing the move holds it
    // again).
    let held = g.inferred.take();
    g.set_offset(plane, depth);
    g.plane = plane;
    g.validate().map_err(|e| bad("perspective.plane.matchObject", e))?;
    // When the plane is at the object and active already, and the document holds that grid, the
    // document and its undo history stay as they are; a plane held elsewhere goes back to that
    // place as view state.
    if grid_kept(&st.doc, &PerspectiveGrid { inferred: held, ..g.clone() }) {
        if held.is_some() {
            silent(s, |g| g.inferred = None)?;
        }
        return Ok(json!({ "plane": plane.id(), "offset": depth }));
    }
    s.edit("Move Plane to Match Object", |d, _| {
        store_grid(d, &g);
        Ok(())
    })?;
    Ok(json!({ "plane": plane.id(), "offset": depth }))
}

/// `perspective.nudge` moves the selection like the Perspective Selection tool's arrow keys.
/// Measure [`nudge_step`](crate::cmd::object::nudge_step) on the page at the center of the
/// perspective box, with snapping off. Objects on other planes move too. Objects past the horizon
/// stay where they are ([`PerspectiveGrid::left_out`]).
pub(super) fn persp_nudge(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "perspective.nudge";
    let (dx, dy) = (number_or(p, "dx", 0.0, C)?, number_or(p, "dy", 0.0, C)?);
    if !(dx.is_finite() && dy.is_finite()) || (dx == 0.0 && dy == 0.0) {
        return Err(bad(C, "dx and dy give the arrow's direction"));
    }
    let k = crate::cmd::object::nudge_step(s.keyboard_increment(), switch_or(p, "big", false, C)?, switch_or(p, "fine", false, C)?);
    let copy = switch_or(p, "copy", false, C)?;
    // A saved step without the choice was recorded when a selected member of any compound path moved the
    // whole compound path, in paint order.
    let whole = switch_or(p, "wholeCompounds", plays_saved_step(s), C)?;
    s.note_journal("wholeCompounds", json!(whole));
    refuse_symbol_part(s)?;
    let skip = skips_past_horizon(s, p, C)?;
    let roots = if whole { Some(moved_roots(s, &json!({}), selected_roots(s)?, skip)?) } else { None };
    // Measure the step on the page at the centre of the selection's perspective box. The objects
    // at the plane and depth of the box come first so Transform Again repeats the move on its plane.
    let st = s.doc()?;
    let g = grid_of(&st.doc)?;
    let (mut ids, left) = match roots {
        Some(roots) => roots,
        None => split_left_out(&st.doc, g.selection_targets(&st.doc, &st.selection.objects), skip)?,
    };
    let (plane, depth, rect) = g.plane_bounds(&st.doc, &ids).ok_or_else(|| EngineError::Other("the selection isn't in perspective".into()))?;
    if !whole {
        ids.sort_by_key(|id| g.attachment_of(&st.doc, *id) != Some((plane, depth)));
    }
    let from = g.homography_at(plane, depth).and_then(|h| h.apply(rect.center())).ok_or_else(beyond_horizon)?;
    let to = from + craft_geom::Vec2::new(dx.clamp(-1.0, 1.0), dy.clamp(-1.0, 1.0)) * k;
    // The arrow keys move by the step: Snap to Grid would pull an edge on a gridline back onto it,
    // so a nudge smaller than a quarter cell would move nothing.
    let reply = persp_move(
        s,
        &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "from": [from.x, from.y], "to": [to.x, to.y], "copy": copy, "snap": false}),
    )?;
    s.note_journal("skipPastHorizon", json!(skip));
    Ok(with_left_out(reply, &left))
}

pub(super) fn persp_draw(s: &mut Session, p: &Value) -> Result<Value> {
    let req = DrawRequest::parse(s, p)?;
    // Keep the pending text as a separate edit before taking the drawing's rollback snapshot.
    if !s.previewing && crate::cmd::typing_in_progress(s) {
        crate::cmd::settle_interaction(s)?;
    }
    let Ok(st) = s.doc_mut() else { return draw_on_plane(s, req) };
    let history = std::mem::take(&mut st.history);
    let before = st.clone();
    st.history = history;
    // Inside a script's savepoint the mark is nested, so the savepoint keeps its own hold.
    let mark = st.history.mark();
    let r = draw_on_plane(s, req);
    let st = s.doc_mut()?;
    if r.is_ok() {
        st.history.release(&mark, Holds::new(&st.doc, st.interaction.as_ref(), st.undo_group.as_ref()));
        return r;
    }
    st.history.put_back(mark, Holds::new(&before.doc, before.interaction.as_ref(), before.undo_group.as_ref()));
    // A drawing refused before it changed anything (a bad shape param) leaves the revision as it was.
    if st.revision == before.revision {
        return r;
    }
    // Past the newest revision the drawing reached, so the restored document redraws; the node ID
    // the shape took may name another object later.
    let (revision, rollbacks, replaced) = (st.revision, st.rollbacks, !Arc::ptr_eq(&st.doc, &before.doc));
    let history = std::mem::take(&mut st.history);
    *st = before;
    st.history = history;
    st.revision = st.revision.max(revision).saturating_add(1);
    st.rollbacks = st.rollbacks.max(rollbacks).saturating_add(u64::from(replaced));
    r
}

/// The checked params of a `perspective.draw`.
struct DrawRequest {
    command: String,
    params: Value,
    g: PerspectiveGrid,
    plane: Plane,
    snap: bool,
    /// The plane mapping of a click-to-size shape (`at`).
    map: Option<Homography>,
}

impl DrawRequest {
    /// Checks `p` without changing anything.
    fn parse(s: &mut Session, p: &Value) -> Result<Self> {
        const C: &str = "perspective.draw";
        let command =
            str_param(p, "command").filter(|c| c.starts_with("shape.")).ok_or_else(|| bad(C, "command must be a shape.* command"))?.to_string();
        let params = p.get("params").cloned().unwrap_or_else(|| json!({}));
        let spec = crate::cmd::find_command(&command).ok_or_else(|| crate::cmd::params::unknown_command(&command))?;
        // Projection needs a single object ID from the shape command.
        if matches!(command.as_str(), "shape.drawTrail" | "shape.editFlare") {
            return Err(EngineError::Other(format!("{command} didn't create an object")));
        }
        if !s.replaying() {
            s.check_params(&command, &params)?;
        }
        let checked = crate::schemas::check(spec, &params, s.replaying())?;
        switch_or(&params, "select", true, &command)?;
        let g = grid_of(&s.doc()?.doc)?;
        let plane = plane_param(&g, p, C)?;
        let snap = switch_or(p, "snap", g.snap, C)?;
        // A click-to-size dialog's shape keeps its sizes in plane units from the click.
        let map = match p.get("at") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let at = finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be [x, y]"))?;
                Some(g.size_homography(plane, at, snap).ok_or_else(beyond_horizon)?)
            }
        };
        // A shape the command itself refuses (a missing size) leaves pending typing as it is.
        if !s.previewing && crate::cmd::typing_in_progress(s) {
            crate::cmd::create::check_perspective_shape(s, spec, checked.as_ref().unwrap_or(&params))?;
        }
        Ok(DrawRequest { command, params, g, plane, snap, map })
    }
}

/// [`persp_draw`] before a failure is put back.
fn draw_on_plane(s: &mut Session, req: DrawRequest) -> Result<Value> {
    let DrawRequest { command, params, mut g, plane, snap, map } = req;
    let undo_before = s.doc()?.history.undo.len();
    // What the shape resolved from the preferences (`shape.arc`'s `easeEnds`) joins this step's
    // `params`, so a replay draws the shape that was drawn.
    let (r, noted) = s.execute_step(&command, &params)?;
    // Projection would move the entire joined path.
    if r["joined"].as_bool() == Some(true) {
        crate::cmd::create::refuse_perspective_join(s)?;
    }
    if noted != params {
        s.note_journal("params", noted);
    }
    let id = r.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| EngineError::Other(format!("{command} didn't create an object")))?;
    // A shape drawn with `select: false` is not in the selection the edit checks, so the edit
    // checks its projected geometry itself.
    let unselected = !s.doc()?.selection.objects.contains(&id);
    let before = s.doc()?.doc.clone();
    let symbols = before.symbol_boxes();
    // The plane lies on the canvas: a shape in a blend key that the blend turns goes on it where the
    // canvas shows it, and then back to where the key stores it. With `parent` or `memberOf` the
    // coordinates are stored ones, and the plane takes the shape there.
    let named = ["parent", "memberOf"].iter().any(|key| params.get(*key).is_some_and(|v| !v.is_null()));
    let shown = if named { Affine::IDENTITY } else { drawn_transform(&before, id) };
    // A line or an arc keeps its two ends where the plane takes it, which need not be the top-left and
    // bottom-right corners of its box, as a drag up or to the left shows.
    let map = match (map, drawn_ends(&before, id, &command)) {
        (None, Some(ends)) => {
            let run = if command == "shape.line" {
                DrawnRun::Line
            } else {
                // The turn of the axes the arc was drawn along (Constrain Angle).
                DrawnRun::Arc { rotation: params.get("rotation").and_then(Value::as_f64).unwrap_or(0.0) }
            };
            Some(g.attach_ends_homography(plane, ends.map(|p| shown * p), run, snap).ok_or_else(object_beyond_horizon)?)
        }
        (map, _) => map,
    };
    let place = |d: &mut Document, m: Affine| {
        if m != Affine::IDENTITY
            && let Some(n) = DrawnGradients::default().node(d, id, m, false.into(), true)
        {
            n.transform(m, false);
        }
    };
    let res = holding(s, (!named).then_some(id), |s| {
        s.edit_with_unselected_geometry(
            "Draw in Perspective",
            |d, _| {
                place(d, shown);
                // A dragged shape keeps the two corners it was dragged between; with `snap`, a corner
                // within a quarter cell of a gridline moves onto it, unless the other corner is as near
                // the same one: then the shape keeps its size.
                let map = match map {
                    Some(m) => m,
                    None => g.attach_homography(plane, bounds_of(d, &symbols, id)?, snap).ok_or_else(object_beyond_horizon)?,
                };
                let corners = d.corner_placements([id]);
                let target = Target { id, symbols: &symbols, corners: &corners };
                attach_in(d, &target, Some(&mut DrawnGradients::default()), &mut g, plane, Some(map))?;
                place(d, shown.inverse());
                store_grid(d, &g);
                Ok(())
            },
            |_| unselected.then_some(id),
        )
    });
    // One undo step for the whole gesture.
    let st = s.doc_mut()?;
    if st.interaction.is_none() && st.history.undo.len() > undo_before + 1 {
        crate::cmd::menucmds::squash(s, undo_before, "Draw in Perspective");
    }
    res?;
    crate::cmd::perspgrid::plane_positioning_used(s, plane)?;
    Ok(json!({ "id": id.0, "plane": plane.id() }))
}

/// Shape tool previews become `perspective.draw` while the grid is shown with an active plane.
pub(crate) fn perspective_rewrite(s: &Session, cmd: &str, params: &Value) -> Option<(String, Value)> {
    const SHAPES: &[&str] = &[
        "shape.rectangle",
        "shape.ellipse",
        "shape.polygon",
        "shape.star",
        "shape.line",
        "shape.rectangularGrid",
        "shape.arc",
        "shape.flare",
        "shape.spiral",
        "shape.polarGrid",
    ];
    if !SHAPES.contains(&cmd) {
        return None;
    }
    let g = PerspectiveGrid::current(&s.active()?.doc);
    (g.visible && g.plane != Plane::None).then(|| ("perspective.draw".to_string(), json!({"command": cmd, "params": params})))
}

/// A click-to-size shape dialog's command (`cmd` with `params`, clicked at `at`) as it runs: on the
/// active plane while the grid shows (`perspective.draw` keeping the sizes in plane units from the
/// click), else `None` (run it as it is).
pub fn perspective_click(s: &Session, cmd: &str, params: &Value, at: Point) -> Option<(String, Value)> {
    let (c, mut p) = perspective_rewrite(s, cmd, params)?;
    p["at"] = json!([at.x, at.y]);
    Some((c, p))
}

/// Object › Perspective › Edit Text: type in perspective shown flat where it is drawn, in isolation
/// mode, to be edited; exiting isolation projects it again ([`finish_edit_text`]).
pub(super) fn edit_text(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let named = named_id(p)?;
    let id = named.or_else(|| st.selection.objects.first().copied()).ok_or_else(|| EngineError::Other("select type in perspective".into()))?;
    if !st.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)) && n.projection().is_some()) {
        return Err(EngineError::Other("select type in perspective".into()));
    }
    check_editable(&st.doc, named.as_slice(), "perspective.editText")?;
    s.edit("Edit Text", |d, _| {
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        let h = n.projection().ok_or_else(|| EngineError::Other("select type in perspective".into()))?;
        let drawn = n.projected_type_box();
        let NodeKind::Text(t) = &mut n.kind else { return Err(EngineError::Other("select type in perspective".into())) };
        // Shown flat where it is drawn: the type moves there and the projection moves the other
        // way, so the picture stays.
        let Some(flat) = t.bounds() else { return Ok(()) };
        let cross = || EngineError::Other("the object would cross the horizon of the perspective plane".into());
        let drawn = drawn.ok_or_else(cross)?;
        let shift = craft_geom::Affine::translate(drawn.center() - flat.center());
        let moved = h.checked_then_after(&Homography::from_affine(shift.inverse())).ok_or_else(cross)?;
        t.transform(shift);
        if let Some(rec) = n.extras_if_any().and_then(|e| e.perspective.as_deref_mut()) {
            rec.projection = Some(moved.to_array());
            rec.editing = true;
        }
        Ok(())
    })?;
    let st = s.doc_mut()?;
    st.choose_isolation(Some(id));
    st.selection.set([id]);
    st.revision += 1;
    Ok(json!({ "id": id.0 }))
}

/// Edit Text ends (isolation mode on `id` exits): the type is projected again, in the document and
/// in every undo state (the flat view is never an undo step of its own, and never saved: a saved
/// state stays saved, [`crate::DocState::change_unsaved`]).
pub(crate) fn finish_edit_text(st: &mut crate::DocState, id: NodeId) {
    let clear = |doc: &mut Arc<Document>| {
        // Undo steps keep no lookup cache: look without building one, and drop the one an edit
        // builds (the document now keeps its own).
        if doc.node_uncached(id).and_then(|n| n.extras().perspective.as_deref()).is_some_and(|p| p.editing)
            && let Some(p) = Arc::make_mut(doc).node_mut(id).and_then(|n| n.extras_if_any().and_then(|e| e.perspective.as_deref_mut()))
        {
            p.editing = false;
        }
    };
    st.change_unsaved(clear);
    st.history.rewrites += 1;
    let mut replaced = vec![];
    for e in st.history.undo.iter_mut().chain(st.history.redo.iter_mut()) {
        let saved = Arc::ptr_eq(&e.doc, &st.saved_doc);
        let before = Arc::as_ptr(&e.doc);
        clear(&mut e.doc);
        e.doc.drop_lookup_cache();
        if saved {
            st.saved_doc = e.doc.clone();
        }
        if !std::ptr::eq(before, Arc::as_ptr(&e.doc)) {
            replaced.push((before, e.doc.clone()));
        }
    }
    // A bookmark on one of those states stays on it.
    for (before, doc) in &replaced {
        st.history.rebind_bookmarks(*before, doc);
    }
    if let Some(it) = &mut st.interaction {
        let before = Arc::as_ptr(&it.doc);
        clear(&mut it.doc);
        st.history.rebind_bookmarks(before, &it.doc);
        it.revision = st.revision + 1;
    }
    st.revision += 1;
}
