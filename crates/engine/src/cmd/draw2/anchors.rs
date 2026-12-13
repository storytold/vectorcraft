use super::common::{MAX_INPUT, path_kind, path_mut, point_entry, usize_opt, usize_req, with_anchor_path, within_input_bound};
use super::{
    Anchor, BTreeSet, Beside, Color, Document, EngineError, Node, NodeId, NodeKind, Paint, PathData, Point, Result, Selection, Session, Value, Vec2,
    add_look, bad, check_numbers, f64_or, json, number_or, object_param, ok, po, str_param, switch_or,
};

// ---------- Curvature ----------

pub(super) fn curvature(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.curvature";
    let arr = p.get("points").and_then(Value::as_array).ok_or_else(|| bad(C, "missing points"))?;
    let pts: Vec<(Point, bool)> = arr.iter().map(|v| Ok((point_entry(v, C)?, switch_or(v, "corner", false, C)?))).collect::<Result<_>>()?;
    if pts.is_empty() {
        return Err(bad(C, "need at least one point"));
    }
    let sp = vectorcraft_tools::draw2::curvature_spline(&pts, switch_or(p, "closed", false, C)?);
    if let Some(id) = crate::cmd::object_param(p, "id", C)? {
        s.edit("Curvature", |d, sel| {
            *path_mut(d, id)? = PathData::single(sp);
            sel.set([id]);
            Ok(())
        })?;
        return Ok(json!({ "id": id.0 }));
    }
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
    use vectorcraft_tools::draw2::{EndCurve, curvature_close, curvature_extend, curvature_insert, curvature_move, curvature_move_reflow};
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
    let start = match str_param(p, "end") {
        None | Some("end") => false,
        Some("start") => true,
        Some(e) => return Err(bad(C, format!("unknown end {e:?}"))),
    };
    let how = match str_param(p, "from") {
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
                let ai = curvature_insert(sp, seg, t).ok_or_else(|| EngineError::Other("no such segment".into()))?;
                if let Some(q) = q {
                    curvature_move(sp, ai, q);
                }
                ai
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
        sel.set([id]);
        sel.anchors.insert(id, [(si, ai)].into());
        Ok(ai)
    })?;
    Ok(json!({ "anchor": anchor }))
}

// ---------- anchor tools ----------

pub(super) fn remove_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.removeAnchor";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let ai = usize_req(p, "anchor", C)?;
    let curvature = switch_or(p, "curvature", false, C)?;
    let removed = s.edit("Delete Anchor Point", |d, sel| {
        if matches!(d.node(id).map(|n| &n.kind), Some(NodeKind::Text(_))) {
            // Remove a rounded frame anchor from its uncut outline so untouched radii stay live.
            if let Some(n) = d.node_mut(id)
                && n.extras().perspective.is_none()
                && let NodeKind::Text(t) = &mut n.kind
                && let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind
                && t.frame_corners.is_some()
            {
                let mut next = frame.clone();
                let mut live = t.frame_corners.clone();
                let anchors = [(si, ai)].into_iter().collect();
                if let Some(shape) = live.as_deref()
                    && let Some(lc) = vectorcraft_doc::LiveCorners::new(frame, Some(shape))
                    && let Some(source) = lc.sources().get(si).and_then(|subpath| subpath.get(ai))
                    && let Some((bsi, _)) = lc.base.anchors().enumerate().find_map(|(index, (bsi, _, _))| (*source == index).then_some((bsi, index)))
                    && lc.base.subpaths[bsi].anchors.len() <= 3
                {
                    return Err(EngineError::Other("An area text frame must keep at least three anchors per closed contour.".into()));
                }
                let did_remove = vectorcraft_doc::remove_corner_anchors(&mut next, &mut live, &anchors, |sp, gone| {
                    if curvature {
                        for &index in gone.iter().rev() {
                            vectorcraft_tools::draw2::curvature_remove(sp, index);
                        }
                    } else {
                        po::remove_anchors(sp, gone);
                    }
                })
                .is_some();
                if did_remove {
                    *frame = next;
                    t.frame_corners = live;
                    t.close_area_frame();
                    super::super::typecmd::refresh_bounds(t);
                    let within = t
                        .area_frame()
                        .and_then(|frame| frame.bounds())
                        .is_some_and(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= crate::MAX_COORD));
                    if !within {
                        return Err(EngineError::Other(format!("An area text frame must stay within the canvas. (object {id})")));
                    }
                    sel.anchors.remove(&id);
                    sel.segments.remove(&id);
                    return Ok(false);
                }
            }
            // Type on a path keeps its path: the anchor goes only while two or more stay.
            with_anchor_path(d, sel, id, |path| {
                let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
                if ai >= sp.anchors.len() {
                    return Err(EngineError::Other("no such anchor".into()));
                }
                if curvature {
                    vectorcraft_tools::draw2::curvature_remove(sp, ai);
                } else {
                    po::remove_anchors(sp, &[ai]);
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
        let sp = path.subpaths.get(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
        if ai >= sp.anchors.len() {
            return Err(EngineError::Other("no such anchor".into()));
        }
        let mut emptied = Beside::replacing(d, &[id]);
        let removed = remove_anchors_of(d, sel, &mut emptied, id, vec![(si, ai)], curvature)?;
        emptied.finish(d)?;
        if removed {
            sel.remove(id);
        }
        Ok(removed)
    })?;
    Ok(json!({ "removedObject": removed }))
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
    following_anchors_retaining(shape, removed, false)
}

fn following_anchors_retaining(shape: &[(usize, bool)], removed: &[(usize, usize)], untouched: bool) -> BTreeSet<(usize, usize)> {
    let mut next = BTreeSet::new();
    let mut kept = 0;
    let mut rest = removed;
    for (si, &(n, closed)) in shape.iter().enumerate() {
        let (mine, after) = rest.split_at(rest.iter().take_while(|&&(s, _)| s == si).count());
        rest = after;
        let gone = &mine[..mine.partition_point(|&(_, a)| a < n)];
        if n - gone.len() < 2 && !(untouched && gone.is_empty()) {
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
    let next = following_anchors_retaining(&shape, &outline, true);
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
    let smooth = str_param(p, "to") == Some("smooth");
    check_numbers(p, &["x", "y"], C)?;
    let target = match (p.get("x").and_then(Value::as_f64), p.get("y").and_then(Value::as_f64)) {
        (Some(x), Some(y)) => Some(Point::new(x, y)),
        (None, None) => None,
        _ => return Err(bad(C, "x and y must be given together")),
    };
    let at = p.get("at").filter(|v| !v.is_null()).map(|v| point_entry(v, C)).transpose()?;
    if at.is_some_and(|q| !within_input_bound(q)) {
        return Err(bad(C, "at must be finite"));
    }
    if target.is_some_and(|q| !within_input_bound(q)) {
        return Err(bad(C, "x and y must be finite"));
    }
    s.edit("Convert Anchor Point", |d, sel| {
        with_anchor_path(d, sel, id, |path| {
            let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
            let a = sp.anchors.get_mut(ai).ok_or_else(|| EngineError::Other("no such anchor".into()))?;
            if let Some(at) = at {
                a.translate(at - a.p);
            }
            if smooth && target.is_none() {
                // Without a handle position the anchor curves as the Curvature tool curves a point; one
                // with no direction to take stays as it is.
                vectorcraft_tools::draw2::curvature_smooth(sp, ai);
                return Ok(());
            }
            match target {
                Some(t) if smooth && t.distance(a.p) > 1e-9 => *a = Anchor::smooth(a.p, t),
                _ => a.retract(),
            }
            Ok(())
        })
    })?;
    ok()
}

pub(super) fn reshape_segment(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.reshapeSegment";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let seg = usize_req(p, "segment", C)?;
    let t = number_or(p, "t", 0.5, C)?.clamp(0.05, 0.95);
    let dv = Vec2::new(number_or(p, "dx", 0.0, C)?, number_or(p, "dy", 0.0, C)?);
    if !(dv.x.is_finite() && dv.y.is_finite() && dv.hypot() < MAX_INPUT) {
        return Err(bad(C, "invalid delta"));
    }
    let perpendicular = switch_or(p, "perpendicular", false, C)?;
    let keep_angles = crate::cmd::path::keeps_handle_angles(s, p, C)?;
    s.edit("Reshape", |d, sel| {
        with_anchor_path(d, sel, id, |path| {
            let sp = path.subpaths.get_mut(si).ok_or_else(|| EngineError::Other("no such subpath".into()))?;
            let bent = if perpendicular {
                sp.bend_segment_perpendicular(seg, t, dv)
            } else if keep_angles {
                sp.bend_segment_keeping_angles(seg, t, dv)
            } else {
                sp.bend_segment(seg, t, dv)
            };
            if !bent {
                return Err(EngineError::Other("no such segment".into()));
            }
            Ok(())
        })
    })?;
    ok()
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
    fn live_removal_successor_keeps_untouched_singleton_indices() {
        let shape = [(1, true), (4, true)];
        assert_eq!(following_anchors_retaining(&shape, &[(1, 0)], true), BTreeSet::from([(1, 0)]));
        assert_eq!(following_anchors(&shape, &[(1, 0)]), BTreeSet::from([(0, 0)]));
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
