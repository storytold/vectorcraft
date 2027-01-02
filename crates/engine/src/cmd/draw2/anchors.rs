use std::collections::BTreeMap;

use super::super::path::{Followed, SegmentBend, SegmentMotion, keeping_shared};
use super::common::{MAX_INPUT, path_kind, path_mut, point_entry, usize_opt, usize_req, with_anchor_path, within_input_bound};
use super::{
    Anchor, BTreeSet, Beside, Color, Document, EngineError, Node, NodeId, NodeKind, Paint, PathData, Point, Result, Selection, Session, Value, Vec2,
    add_look, bad, check_numbers, f64_or, json, number_or, object_param, ok, po, str_param, switch_or,
};
use crate::cmd::oncanvas::{holding, stored_offset};
use vectorcraft_doc::hit::drawn_transform;

// ---------- Curvature ----------

pub(super) fn curvature(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.curvature";
    let arr = p.get("points").and_then(Value::as_array).ok_or_else(|| bad(C, "missing points"))?;
    let mut pts: Vec<(Point, bool)> = arr.iter().map(|v| Ok((point_entry(v, C)?, switch_or(v, "corner", false, C)?))).collect::<Result<_>>()?;
    if pts.is_empty() {
        return Err(bad(C, "need at least one point"));
    }
    let closed = switch_or(p, "closed", false, C)?;
    let on_canvas = switch_or(p, "drawn", false, C)?;
    let corner_toggled = switch_or(p, "cornerToggled", false, C)?;
    if let Some(id) = crate::cmd::object_param(p, "id", C)? {
        if on_canvas {
            let back = drawn_transform(&s.doc()?.doc, id).inverse();
            pts.iter_mut().for_each(|(at, _)| *at = back * *at);
        }
        let sp = vectorcraft_tools::draw2::curvature_spline(&pts, closed);
        holding(s, on_canvas.then_some(id), |s| {
            let fit = s.swatch_fit(id);
            s.edit("Curvature", |d, sel| {
                *path_mut(d, id)? = PathData::single(sp);
                fit.refit(d);
                sel.set([id]);
                Ok(())
            })
        })?;
        if corner_toggled {
            // The point's kind shapes the curve through the next point, and the tool reads it back from this step.
            s.doc_mut()?.record_unchanged_step();
        }
        return Ok(json!({ "id": id.0 }));
    }
    let sp = vectorcraft_tools::draw2::curvature_spline(&pts, closed);
    let mut look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);
    let ap = &mut look.appearance;
    if ap.stroke_paint().is_none() && ap.fill_paint().is_none() {
        ap.set_stroke(Paint::solid(Color::BLACK));
    }
    add_look(s, "Curvature", path_kind(PathData::single(sp)), look, None)
}

/// An edit `path.curvatureEdit` makes.
enum CurvatureOp {
    Move(usize, Point),
    Insert(usize, f64, Option<Point>),
    Extend(Point),
    Close,
}

pub(super) fn curvature_edit(s: &mut Session, p: &Value) -> Result<Value> {
    use vectorcraft_tools::draw2::{
        EndCurve, curvature_close, curvature_extend, curvature_insert, curvature_insert_move, curvature_move, curvature_move_reflow,
    };
    const C: &str = "path.curvatureEdit";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    check_numbers(p, &["x", "y", "t"], C)?;
    let at = match (p.get("x").and_then(Value::as_f64), p.get("y").and_then(Value::as_f64)) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Some(Point::new(x, y)),
        (None, None) => None,
        _ => return Err(bad(C, "x and y must be finite numbers")),
    };
    let to = || at.ok_or_else(|| bad(C, "missing x, y"));
    let start = match crate::cmd::recorded_text(p, "end", C)? {
        None | Some("end") => false,
        Some("start") => true,
        Some(e) => return Err(bad(C, format!("unknown end {e:?}"))),
    };
    let how = match crate::cmd::recorded_text(p, "from", C)? {
        None => EndCurve::Keep,
        Some(f) => EndCurve::parse(f).ok_or_else(|| bad(C, format!("unknown from {f:?}")))?,
    };
    let corner = switch_or(p, "corner", false, C)?;
    let reflow = switch_or(p, "reflow", false, C)?;
    let op = match str_param(p, "op") {
        Some("move") => CurvatureOp::Move(usize_req(p, "anchor", C)?, to()?),
        Some("insert") => CurvatureOp::Insert(usize_req(p, "segment", C)?, f64_or(p, "t", 0.5), at),
        Some("extend") => CurvatureOp::Extend(to()?),
        Some("close") => CurvatureOp::Close,
        Some(o) => return Err(bad(C, format!("unknown op {o:?}"))),
        None => return Err(bad(C, "missing op")),
    };
    // The path is still being drawn.
    let fit = matches!(op, CurvatureOp::Extend(_) | CurvatureOp::Close).then(|| s.swatch_fit(id));
    let anchor = s.edit("Curvature", |d, sel| {
        let live_shape = d.node(id).is_some_and(|node| matches!(&node.kind, NodeKind::Path { live: Some(_), .. }));
        let path = path_mut(d, id)?;
        let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
        if matches!(op, CurvatureOp::Extend(_) | CurvatureOp::Close) && sp.closed {
            return Err(EngineError::Other("path is already closed".into()));
        }
        let ai = match op {
            CurvatureOp::Move(ai, q) if reflow && !live_shape => {
                curvature_move_reflow(sp, ai, q).then_some(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?
            }
            CurvatureOp::Move(ai, q) => curvature_move(sp, ai, q).then_some(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?,
            CurvatureOp::Insert(seg, t, q) => {
                if reflow && !live_shape {
                    match q {
                        Some(q) => curvature_insert_move(sp, seg, t, q).ok_or_else(|| EngineError::Other("no such segment".into()))?,
                        None => curvature_insert(sp, seg, t).ok_or_else(|| EngineError::Other("no such segment".into()))?,
                    }
                } else {
                    let ai = curvature_insert(sp, seg, t).ok_or_else(|| EngineError::Other("no such segment".into()))?;
                    if let Some(q) = q
                        && !curvature_move(sp, ai, q)
                    {
                        return Err(EngineError::Other("no such anchor".into()));
                    }
                    ai
                }
            }
            CurvatureOp::Extend(q) => {
                curvature_extend(sp, start, q, how, corner);
                if start { 0 } else { sp.anchors.len() - 1 }
            }
            CurvatureOp::Close => {
                if sp.anchors.len() < 3 {
                    return Err(EngineError::Other("closing needs three anchors".into()));
                }
                curvature_close(sp, start, how);
                if start { sp.anchors.len() - 1 } else { 0 }
            }
        };
        if let Some(fit) = &fit {
            fit.refit(d);
        }
        sel.set([id]);
        sel.anchors.insert(id, [(si, ai)].into());
        Ok(ai)
    })?;
    Ok(json!({ "anchor": anchor }))
}

// ---------- anchor tools ----------

/// `path.removeAnchor`: removes an anchor, and the ones `with` lists of other paths, as one undo step.
pub(super) fn remove_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.removeAnchor";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let ai = usize_req(p, "anchor", C)?;
    let curvature = switch_or(p, "curvature", false, C)?;
    let listed = crate::cmd::path::listed_with(s, p, C, |w, path, i| crate::cmd::path::listed_anchors(w, path, ("with", i), C))?;
    // Each path once, with all its anchors that go: removing one numbers the others anew.
    let mut anchors: BTreeMap<NodeId, BTreeSet<(usize, usize)>> = BTreeMap::from([(id, BTreeSet::from([(si, ai)]))]);
    for (id, more) in listed.into_iter().filter(|(_, more)| !more.is_empty()) {
        anchors.entry(id).or_default().extend(more);
    }
    let ids: Vec<NodeId> = anchors.keys().copied().collect();
    let remove = |d: &mut Document, sel: &mut Selection| -> Result<bool> {
        let mut gone = false;
        for (&path, refs) in &anchors {
            let removed = remove_anchors_from(d, sel, path, refs, curvature)?;
            gone |= removed && path == id;
        }
        Ok(gone)
    };
    let removed = holding(s, ids.iter().copied(), |s| {
        // The curve refitted where the anchor was can reach farther than it did.
        s.edit_with_unselected_geometry("Delete Anchor Point", remove, |_| ids.iter().copied())
    })?;
    Ok(json!({ "removedObject": removed }))
}

/// Removes the anchors `refs` of `id`, a path or type on a path. True when the path went with them.
fn remove_anchors_from(d: &mut Document, sel: &mut Selection, id: NodeId, refs: &BTreeSet<(usize, usize)>, curvature: bool) -> Result<bool> {
    if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
        // Type on a path keeps its path: the anchor goes only while two or more stay.
        with_anchor_path(d, id, |path| {
            for &(si, ai) in refs.iter().rev() {
                let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
                if ai >= sp.anchors.len() {
                    return Err(EngineError::Other("no such anchor".into()));
                }
                if curvature {
                    vectorcraft_tools::draw2::curvature_remove(sp, ai);
                } else {
                    po::remove_anchors(sp, &[ai]);
                }
            }
            Ok(())
        })?;
        sel.anchors.remove(&id);
        sel.segments.remove(&id);
        return Ok(false);
    }
    let path = match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Path { path, .. }) => path,
        Some(_) => return Err(EngineError::Other(format!("object {id} is not a path"))),
        None => return Err(EngineError::NoNode(id)),
    };
    for &(si, ai) in refs {
        let sp = path.subpaths.get(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
        if ai >= sp.anchors.len() {
            return Err(EngineError::Other("no such anchor".into()));
        }
    }
    let mut emptied = Beside::replacing(d, &[id]);
    let removed = remove_anchors_of(d, sel, &mut emptied, id, refs.iter().copied().collect(), curvature)?;
    emptied.finish(d)?;
    if removed {
        sel.remove(id);
    }
    Ok(removed)
}

pub(super) fn remove_anchors(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let jobs: Vec<(NodeId, Vec<(usize, usize)>)> = st
        .selection
        .anchors
        .iter()
        .filter(|(id, set)| !set.is_empty() && st.doc.node(**id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. })))
        .map(|(id, set)| (*id, set.iter().copied().collect()))
        .collect();
    if jobs.is_empty() {
        return Err(bad("path.removeAnchors", "direct-select anchor points of a path"));
    }
    let removed = s.edit("Remove Anchor Points", |d, sel| {
        let mut gone = Vec::new();
        let mut emptied = Beside::replacing(d, &jobs.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for (id, anchors) in jobs {
            match remove_anchors_following(d, sel, &mut emptied, id, anchors, false)? {
                None => gone.push(id),
                // The next anchor along is selected, so the next Remove Anchor Points goes on from
                // there without picking it first (#2241).
                Some(next) if !next.is_empty() => {
                    sel.anchors.insert(id, next);
                }
                Some(_) => {}
            }
        }
        emptied.finish(d)?;
        sel.remove_all(gone.iter().copied());
        Ok(gone.len())
    })?;
    Ok(json!({ "removedObjects": removed }))
}

/// Where the selection goes once Remove Anchor Points takes `removed` (subpath, anchor) out of a
/// path whose subpaths have `shape` (anchor count, closed): in each subpath, the anchor after its
/// last removed one, round the end of a closed subpath, or the one before it at an open subpath's
/// end. Indexes are those after the removal, without the subpaths left with fewer than two anchors.
/// `removed` is in ascending order without repeats, as a selection holds it, and each subpath reads
/// only its own pairs.
pub(in crate::cmd) fn following_anchors(shape: &[(usize, bool)], removed: &[(usize, usize)]) -> BTreeSet<(usize, usize)> {
    let mut next = BTreeSet::new();
    let mut kept = 0;
    let mut rest = removed;
    for (si, &(n, closed)) in shape.iter().enumerate() {
        let (mine, after) = rest.split_at(rest.iter().take_while(|&&(s, _)| s == si).count());
        rest = after;
        let gone = &mine[..mine.partition_point(|&(_, a)| a < n)];
        if n - gone.len() < 2 {
            continue;
        }
        if let Some(&(_, last)) = gone.last() {
            // Anchors past `last` are all left. Below it, the first one left (round a closed
            // subpath's end) is past the removed run from 0, and the last one left is below the
            // removed run down from `last`.
            let a = if last + 1 < n {
                Some(last + 1)
            } else if closed {
                Some(gone.iter().zip(0..).take_while(|&(&(_, g), k)| g == k).count())
            } else {
                last.checked_sub(gone.iter().rev().zip((0..=last).rev()).take_while(|&(&(_, g), k)| g == k).count())
            };
            if let Some(a) = a {
                next.insert((kept, a - gone.partition_point(|&(_, g)| g < a)));
            }
        }
        kept += 1;
    }
    next
}

/// Remove `anchors` (subpath, anchor) of path `id` without opening it, refitting the curve round
/// each one, or with `curvature` re-curving it as the Curvature tool curves its points
/// ([`vectorcraft_tools::draw2::curvature_remove`]). A subpath left with one anchor is removed,
/// and a path left with no subpath is removed through `emptied`; the caller then takes it out of
/// the selection. True when the path went.
pub(in crate::cmd) fn remove_anchors_of(
    d: &mut Document,
    sel: &mut Selection,
    emptied: &mut Beside,
    id: NodeId,
    anchors: Vec<(usize, usize)>,
    curvature: bool,
) -> Result<bool> {
    Ok(remove_anchors_following(d, sel, emptied, id, anchors, curvature)?.is_none())
}

/// [`remove_anchors_of`], returning `None` when the path went, else the anchors that follow the
/// removed ones in each subpath ([`following_anchors`]), numbered as the path is after the removal.
/// A path with cut Live Corners keeps them ([`vectorcraft_doc::remove_corner_anchors`]): the anchors
/// of its uncut outline that `anchors` come from are removed, so removing either anchor of a cut
/// corner removes that corner, and the following anchors are those of the outline.
pub(in crate::cmd) fn remove_anchors_following(
    d: &mut Document,
    sel: &mut Selection,
    emptied: &mut Beside,
    id: NodeId,
    mut anchors: Vec<(usize, usize)>,
    curvature: bool,
) -> Result<Option<BTreeSet<(usize, usize)>>> {
    anchors.sort_unstable();
    anchors.dedup();
    let key = sel.key_anchor.filter(|(k, _)| *k == id).map(|(_, r)| r);
    if let Some((next, key)) = remove_live_corner_anchors(d, id, &anchors, curvature, key) {
        if d.node(id).and_then(Node::path_data).is_none_or(PathData::is_empty) {
            emptied.put(d, id, vec![])?;
            return Ok(None);
        }
        sel.anchors.remove(&id);
        sel.segments.remove(&id);
        sel.renumber_key_anchor(id, |_| key);
        return Ok(Some(next));
    }
    let shape: Vec<(usize, bool)> =
        d.node(id).and_then(Node::path_data).map(|p| p.subpaths.iter().map(|sp| (sp.anchors.len(), sp.closed)).collect()).unwrap_or_default();
    let next = following_anchors(&shape, &anchors);
    let counts: Vec<usize> = shape.iter().map(|&(n, _)| n).collect();
    sel.renumber_key_anchor(id, |r| after_removal(&counts, &anchors, r));
    // The last first, so the indexes still to come stay valid.
    anchors.reverse();
    let path = path_mut(d, id)?;
    let mut rest = &anchors[..];
    while let Some(&(si, _)) = rest.first() {
        let (mine, after) = rest.split_at(rest.iter().take_while(|&&(s, _)| s == si).count());
        rest = after;
        let Some(sp) = path.subpaths.get_mut(si) else { continue };
        if curvature {
            for &(_, ai) in mine {
                vectorcraft_tools::draw2::curvature_remove(sp, ai);
            }
        } else {
            po::remove_anchors(sp, &mine.iter().map(|&(_, ai)| ai).collect::<Vec<_>>());
        }
    }
    path.subpaths.retain(|sp| sp.anchors.len() >= 2);
    if path.is_empty() {
        emptied.put(d, id, vec![])?;
        return Ok(None);
    }
    sel.anchors.remove(&id);
    sel.segments.remove(&id);
    Ok(Some(next))
}

/// Where anchor `(si, ai)` of a path whose subpaths have `counts` anchors is numbered once
/// `removed` (ascending, no repeats) go and the subpaths left with fewer than two anchors are
/// dropped: `None` when it is one of `removed`, its subpath is dropped, or the path has no such
/// anchor. Pairs past the end of their subpath remove nothing, as [`po::remove_anchors`] reads them.
fn after_removal(counts: &[usize], removed: &[(usize, usize)], (si, ai): (usize, usize)) -> Option<(usize, usize)> {
    let &n = counts.get(si)?;
    if ai >= n || removed.binary_search(&(si, ai)).is_ok() {
        return None;
    }
    let mut rest = removed;
    let mut kept = 0;
    for (s, &m) in counts.iter().take(si + 1).enumerate() {
        let (mine, after) = rest.split_at(rest.iter().take_while(|&&(x, _)| x == s).count());
        rest = after;
        let gone = mine.iter().filter(|&&(_, a)| a < m).count();
        if s == si {
            return (m - gone >= 2).then(|| (kept, ai - mine.iter().filter(|&&(_, a)| a < ai).count()));
        }
        if m - gone >= 2 {
            kept += 1;
        }
    }
    None
}

/// The anchors as drawn that follow the removed ones, and where the key anchor is afterwards
/// (`None` when its corner or its drawn-anchor layout disappeared).
type AfterRemoval = (BTreeSet<(usize, usize)>, Option<(usize, usize)>);

/// Remove `anchors` (ascending, no repeats) of path `id` when it has cut Live Corners, keeping
/// them live ([`vectorcraft_doc::remove_corner_anchors`]), and return the anchors as drawn that
/// follow the removed ones, with where the anchor as drawn `key` is afterwards; `None`, changing
/// nothing, when the corners can't stay live.
fn remove_live_corner_anchors(
    d: &mut Document,
    id: NodeId,
    anchors: &[(usize, usize)],
    curvature: bool,
    key: Option<(usize, usize)>,
) -> Option<AfterRemoval> {
    let NodeKind::Path { path, live, .. } = &mut d.node_mut(id)?.kind else { return None };
    // A plain path has no corners to keep.
    live.as_ref()?;
    let set: BTreeSet<(usize, usize)> = anchors.iter().copied().collect();
    let lc = vectorcraft_doc::LiveCorners::new(path, live.as_deref())?;
    let shape: Vec<(usize, bool)> = lc.base.subpaths.iter().map(|sp| (sp.anchors.len(), sp.closed)).collect();
    let outline: Vec<(usize, usize)> = lc.outline_anchors(&set).into_iter().collect();
    // The anchor of the uncut outline that the key anchor is drawn for.
    let outline_key = key.and_then(|r| lc.outline_anchors(&BTreeSet::from([r])).pop_first());
    let before = lc.sources().to_vec();
    drop(lc);
    vectorcraft_doc::remove_corner_anchors(path, live, &set, |sp, gone| {
        if curvature {
            for &ai in gone.iter().rev() {
                vectorcraft_tools::draw2::curvature_remove(sp, ai);
            }
        } else {
            po::remove_anchors(sp, gone);
        }
    })?;
    let next = following_anchors(&shape, &outline);
    let counts: Vec<usize> = shape.iter().map(|&(n, _)| n).collect();
    let outline_key = outline_key.and_then(|r| after_removal(&counts, &outline, r));
    Some(match vectorcraft_doc::LiveCorners::new(path, live.as_deref()) {
        Some(lc) => {
            let key = key.zip(outline_key).and_then(|(r, (si, ai))| {
                let k = lc.base.subpaths.get(..si)?.iter().map(|sp| sp.anchors.len()).sum::<usize>() + ai;
                let source = *before.get(r.0)?.get(r.1)?;
                let was = before.iter().flatten().filter(|&&v| v == source).count();
                let now = lc.sources().iter().flatten().filter(|&&v| v == k).count();
                // Removal must not transfer a vanished cut end to a replacement endpoint.
                (was == now).then(|| crate::cmd::object::same_corner_anchor(&before, r, lc.sources(), k)).flatten()
            });
            (lc.drawn_anchors(&next), key)
        }
        None => {
            let key = key.zip(outline_key).and_then(|(r, to)| {
                let source = *before.get(r.0)?.get(r.1)?;
                (before.iter().flatten().filter(|&&v| v == source).count() == 1).then_some(to)
            });
            (next, key)
        }
    })
}

pub(super) fn convert_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.convertAnchor";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let ai = usize_req(p, "anchor", C)?;
    // A saved step whose `to` is not "smooth" retracts both handles, as when it was recorded.
    let smooth = if crate::cmd::is_reading_saved_step() {
        p.get("to").is_some_and(|to| to == "smooth")
    } else {
        crate::cmd::object::choice(p, C, "to", &["corner", "smooth"])?.ok_or_else(|| bad(C, "missing `to`"))? == "smooth"
    };
    check_numbers(p, &["x", "y"], C)?;
    let target = match (p.get("x").and_then(Value::as_f64), p.get("y").and_then(Value::as_f64)) {
        (Some(x), Some(y)) => Some(Point::new(x, y)),
        (None, None) => None,
        _ => return Err(bad(C, "x and y must be given together")),
    };
    if target.is_some_and(|q| !within_input_bound(q)) {
        return Err(bad(C, "x and y must be finite"));
    }
    let at = crate::cmd::path::anchor_at_param(p, C)?;
    s.edit_with_unselected_geometry(
        "Convert Anchor Point",
        |d, _| {
            with_anchor_path(d, id, |path| {
                let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
                if let Some(to) = at {
                    let a = sp.anchors.get_mut(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                    crate::cmd::path::place_anchor(a, to);
                }
                if smooth && target.is_none() {
                    if ai >= sp.anchors.len() {
                        return Err(EngineError::Other("no such anchor".into()));
                    }
                    // Without a handle position the anchor curves as the Curvature tool curves a point; one
                    // with no direction to take stays as it is.
                    vectorcraft_tools::draw2::curvature_smooth(sp, ai);
                    return Ok(());
                }
                let a = sp.anchors.get_mut(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
                match target {
                    Some(t) if smooth && t.distance(a.p) > 1e-9 => *a = Anchor::smooth(a.p, t),
                    _ => a.retract(),
                }
                Ok(())
            })
        },
        |_| Some(id),
    )?;
    ok()
}

/// The segments the `with` of `cmd` (`path.reshapeSegment`, `path.insertAnchor`, `path.editSegment`)
/// lists: object, subpath, segment, and whether it runs the other way.
pub(in super::super) fn listed_segments(s: &mut Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, usize, usize, bool)>> {
    let listed = crate::cmd::path::listed_with(s, p, cmd, |w, _, i| {
        let segment = usize_opt(w, "segment", cmd)?.ok_or_else(|| bad(cmd, format!("with[{i}]: missing segment")))?;
        Ok((usize_opt(w, "subpath", cmd)?.unwrap_or(0), segment, switch_or(w, "reversed", false, cmd)?))
    })?;
    Ok(listed.into_iter().map(|(id, (si, seg, reversed))| (id, si, seg, reversed)).collect())
}

/// `path.reshapeSegment`: bends a segment so that its point at `t` moves by `(dx, dy)`, and the
/// segments `with` lists alike, as one undo step. Handles that ended at one place at the segments' ends still do
/// ([`keeping_shared`]), those of the anchors in `follow` too.
pub(super) fn reshape_segment(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.reshapeSegment";
    let drawn = switch_or(p, "drawn", false, C)?;
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let seg = usize_req(p, "segment", C)?;
    // A point too near an end of the segment can't bend it, so the bend is at 0.05 to 0.95.
    let t = crate::cmd::number_in(p, "t", 0.5, (0.0, 1.0), C)?.clamp(0.05, 0.95);
    let dv = Vec2::new(number_or(p, "dx", 0.0, C)?, number_or(p, "dy", 0.0, C)?);
    if !(dv.x.is_finite() && dv.y.is_finite() && dv.hypot() < MAX_INPUT) {
        return Err(bad(C, "invalid delta"));
    }
    let bend = SegmentBend::from_params(s, p, C)?;
    let mut listed = BTreeSet::from([(id, si, seg)]);
    // Each segment once, with where on it the point that moves is and the move as its path is stored.
    let mut bends = vec![(id, si, seg, false, dv)];
    for (id, si, seg, reversed) in listed_segments(s, p, C)? {
        if listed.insert((id, si, seg)) {
            bends.push((id, si, seg, reversed, dv));
        }
    }
    if drawn {
        let doc = &s.doc()?.doc;
        for (id, .., dv) in &mut bends {
            *dv = stored_offset(doc, *id, *dv);
            let within = dv.hypot() < MAX_INPUT;
            if !within {
                return Err(bad(C, "invalid delta"));
            }
        }
    }
    let doc = &s.doc()?.doc;
    let ends = |&(id, si, seg, ..): &ReshapeTarget| {
        let count = doc.node(id).and_then(|n| n.anchor_path()?.subpaths.get(si).map(|sp| sp.anchors.len()));
        count.filter(|n| seg < *n).map(|n| [((id, si, seg), true), ((id, si, (seg + 1) % n), false)])
    };
    let edited = bends.iter().filter_map(ends).flatten().collect();
    let followed = Followed { cmd: C, edited, mirrored: BTreeSet::new(), between_edited: bends.len() > 1, turns: true, in_steps: false };
    let edit = |s: &mut Session| {
        s.edit_with_unselected_geometry(
            "Reshape",
            |d, _| reshape_segments(d, &bends, bend, t, drawn),
            |()| bends.iter().map(|b| b.0).collect::<Vec<_>>(),
        )
    };
    keeping_shared(s, p, followed, |s| {
        if drawn {
            holding(s, bends.iter().map(|b| b.0), edit)?;
        } else {
            edit(s)?;
        }
        ok()
    })
}

/// Segment `.2` of subpath `.1` of a path, whether it runs the other way, and the move as its path is stored.
type ReshapeTarget = (NodeId, usize, usize, bool, Vec2);

/// Bend each of `bends`, the main segment first, so its point at `t` moves. With Keep Handle Angles, one that nearly
/// lies on the main segment takes the changes of its handles, so the two stay as near each other.
fn reshape_segments(d: &mut Document, bends: &[ReshapeTarget], bend: SegmentBend, t: f64, drawn: bool) -> Result<()> {
    let mut primary: Option<SegmentMotion> = None;
    let keep = bend == SegmentBend::KeepAngles && bends.len() > 1;
    for &(id, si, seg, reversed, dv) in bends {
        let frame = if drawn && keep { drawn_transform(d, id) } else { craft_geom::Affine::IDENTITY };
        with_anchor_path(d, id, |path| {
            let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
            if seg >= sp.segment_count() {
                return Err(EngineError::Other("no such segment".into()));
            }
            if let Some(motion) = primary {
                let motion = if reversed { motion.reversed() } else { motion };
                if motion.apply(sp, seg, frame, false) {
                    return Ok(());
                }
            }
            let before = frame * sp.segment(seg);
            if !bend.apply(sp, seg, if reversed { 1.0 - t } else { t }, dv) {
                return Err(EngineError::Other("no such segment".into()));
            }
            if keep && primary.is_none() {
                primary = Some(SegmentMotion { before, after: frame * sp.segment(seg) });
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`following_anchors`] by its definition: for each subpath, a search of the anchors after
    /// its last removed one, round a closed end, then before it.
    fn following_by_search(shape: &[(usize, bool)], removed: &[(usize, usize)]) -> BTreeSet<(usize, usize)> {
        let mut next = BTreeSet::new();
        let mut kept = 0;
        for (si, &(n, closed)) in shape.iter().enumerate() {
            let gone: BTreeSet<usize> = removed.iter().filter(|&&(s, a)| s == si && a < n).map(|&(_, a)| a).collect();
            if n - gone.len() < 2 {
                continue;
            }
            if let Some(&last) = gone.last() {
                let wrap = if closed { 0..last } else { 0..0 };
                let after = (last + 1..n).chain(wrap).find(|a| !gone.contains(a));
                if let Some(a) = after.or_else(|| (0..last).rev().find(|a| !gone.contains(a))) {
                    next.insert((kept, a - gone.range(..a).count()));
                }
            }
            kept += 1;
        }
        next
    }

    #[test]
    fn following_anchors_matches_a_search_along_each_subpath() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut rnd = |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m) as usize
        };
        for case in 0..2000 {
            let shape: Vec<(usize, bool)> = (0..rnd(5) + 1).map(|_| (rnd(9), rnd(2) == 0)).collect();
            let removed: BTreeSet<(usize, usize)> = (0..rnd(14)).map(|_| (rnd(shape.len() as u64 + 1), rnd(11))).collect();
            let removed: Vec<_> = removed.into_iter().collect();
            assert_eq!(following_anchors(&shape, &removed), following_by_search(&shape, &removed), "case {case}: {shape:?} removing {removed:?}");
        }
    }
}
