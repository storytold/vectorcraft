use super::common::{
    PenRecord, SIZES, Sample, center_strokes, clipping_targets, contours_near, dist_to_polyline, fill_targets, fills_part_of, has_fill,
    has_painted_ancestor_stroke, has_painted_stroke, ids_json, keeps_pieces_in_one_path, path_mut, path_of, points_param, poly_bounds, pressure_disk,
    pressure_region, ranged, refused, replace_cut_pieces, samples_param, sibling_with, size_profile, target_paths, tip_precision, usize_opt,
};
use super::freehand::fit_freehand;
use super::tip::{Variations, tip_variations};
use super::{
    Anchor, AnchorKind, Beside, BezPath, BoolOp, Cap, Document, EngineError, FillRule, Join, NodeId, NodeKind, Paint, ParamCurve, PathData, Point,
    Rect, Result, Session, SubPath, Value, Vec2, bad, eraser_area, eraser_tip, f64_or, fill_contains, json, number_or, object_param, po, switch_or,
};
use kurbo::{CubicBez, Line, ParamCurveExtrema, PathSeg};
use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Variation};
use vectorcraft_doc::StrokeLayer;
use vectorcraft_doc::rounding::same_point;
use vectorcraft_tools::draw2::{MAX_FIT_TOLERANCE, MIN_FIT_TOLERANCE};

/// Longer sweeps keep the sampled cutter and avoid doing an additional whole-gesture fit.
const MAX_ERASER_FIT_SAMPLES: usize = 1024;

/// The budget is 65,536 points checked along each smooth path tried before rejecting that path. Each point is
/// compared with the drag's steps, up to 1,023 steps.
const MAX_ERASER_SPINE_CHECKS: u32 = 65_536;

/// Split a filled path into connected pieces (each outer contour with its holes).
pub(in super::super) fn components(pd: &PathData) -> Vec<PathData> {
    let subs: Vec<&SubPath> = pd.subpaths.iter().filter(|s| s.closed && s.anchors.len() >= 2).collect();
    if subs.len() <= 1 {
        return if pd.is_empty() { vec![] } else { vec![pd.clone()] };
    }
    let bps: Vec<BezPath> = subs
        .iter()
        .map(|s| {
            let mut b = BezPath::new();
            s.to_bezpath_into(&mut b);
            b
        })
        .collect();
    let samples: Vec<Point> = subs.iter().map(|s| s.segment(0).eval(0.5)).collect();
    let n = subs.len();
    let inside = |j: usize, i: usize| fill_contains(&bps[j], FillRule::NonZero, samples[i]);
    let depth: Vec<usize> = (0..n).map(|i| (0..n).filter(|&j| j != i && inside(j, i)).count()).collect();
    let areas: Vec<f64> = subs.iter().map(|s| s.area().abs()).collect();
    let outers: Vec<usize> = (0..n).filter(|&i| depth[i].is_multiple_of(2)).collect();
    let mut groups: Vec<Vec<SubPath>> = outers.iter().map(|&o| vec![subs[o].clone()]).collect();
    for h in (0..n).filter(|&i| !depth[i].is_multiple_of(2)) {
        let best = outers
            .iter()
            .enumerate()
            .filter(|(_, o)| depth[**o] + 1 == depth[h] && inside(**o, h))
            .min_by(|a, b| areas[*a.1].total_cmp(&areas[*b.1]));
        if let Some((k, _)) = best {
            groups[k].push(subs[h].clone());
        }
    }
    groups.into_iter().map(PathData::new).collect()
}

/// The even steps in t needed for neighboring samples to be at most `step` pt apart, clamped
/// to 24 through 4096, and whether that upper limit prevents meeting the requested spacing.
fn sample_count(c: CubicBez, step: f64) -> (usize, bool) {
    const K: usize = 24;
    const MAX_SAMPLES: usize = 4096;
    // The curve moves at most 3 times its longest control-polygon edge per unit of t, so with
    // n samples, neighboring samples are at most 3 · edge / n apart.
    let edge = (c.p1 - c.p0).hypot().max((c.p2 - c.p1).hypot()).max((c.p3 - c.p2).hypot());
    let wanted = (3.0 * edge / step).ceil();
    if wanted.is_finite() && wanted > K as f64 { ((wanted as usize).min(MAX_SAMPLES), wanted > MAX_SAMPLES as f64) } else { (K, false) }
}

/// The parameters strictly inside `c` where it crosses `edges`, and halfway between neighboring
/// crossings (and between each end and the crossing next to it), so a stretch of `c` inside the
/// area the edges outline is sampled however long `c` is.
fn crossings(c: CubicBez, edges: &[Line]) -> Vec<f64> {
    let xs = [c.p0.x, c.p1.x, c.p2.x, c.p3.x];
    let ys = [c.p0.y, c.p1.y, c.p2.y, c.p3.y];
    let (x0, x1) = (xs.iter().copied().fold(f64::INFINITY, f64::min), xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let (y0, y1) = (ys.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    // The curve lies within its control points' bounds, so an edge outside them does not cross it.
    let mut ts: Vec<f64> = edges
        .iter()
        .filter(|e| e.p0.x.min(e.p1.x) <= x1 && e.p0.x.max(e.p1.x) >= x0 && e.p0.y.min(e.p1.y) <= y1 && e.p0.y.max(e.p1.y) >= y0)
        .flat_map(|e| PathSeg::Cubic(c).intersect_line(*e))
        .map(|x| x.segment_t)
        .filter(|t| t.is_finite() && *t > 0.0 && *t < 1.0)
        .collect();
    ts.sort_by(f64::total_cmp);
    let mids: Vec<f64> = [0.0].iter().chain(&ts).zip(ts.iter().chain(&[1.0])).map(|(a, b)| 0.5 * (a + b)).collect();
    ts.extend(mids);
    ts
}

/// How closely [`outline_edges`] follows an area's outline for a cut sampled every `step` pt: a
/// quarter of the step, from 0.0001 to 0.1 pt.
fn edge_tolerance(step: f64) -> f64 {
    (step / 4.0).clamp(1e-4, 0.1)
}

/// The straight edges of `area`'s outline, flattened to within `tolerance` pt.
fn outline_edges(area: &BezPath, tolerance: f64) -> Vec<Line> {
    let (mut edges, mut start, mut last) = (vec![], Point::ZERO, Point::ZERO);
    kurbo::flatten(area, tolerance, |el| match el {
        kurbo::PathEl::MoveTo(p) => (start, last) = (p, p),
        kurbo::PathEl::LineTo(p) => {
            edges.push(Line::new(last, p));
            last = p;
        }
        kurbo::PathEl::ClosePath => {
            edges.push(Line::new(last, start));
            last = start;
        }
        _ => {}
    });
    edges
}

/// The part of segment `i` of `sp` from `t0` to `t1`. The part of a line has its handles on its ends,
/// and it has exactly the x of an upright line and the y of a level one.
fn segment_part(sp: &SubPath, i: usize, t0: f64, t1: f64) -> CubicBez {
    if sp.segment_is_line(i) {
        let (from, to) = (sp.segment_point(i, t0), sp.segment_point(i, t1));
        CubicBez::new(from, from, to, to)
    } else {
        sp.segment(i).subsegment(t0..t1)
    }
}

/// A part of a contour: the segment, and its first and last parameter.
type Part = (usize, f64, f64);

/// Adds a part of `sp` to `run`. A part of no length is left out, because its ends would be two anchors in one place. A
/// whole segment always stays.
fn push_part(sp: &SubPath, run: &mut Vec<Part>, part: Part) {
    let (i, t0, t1) = part;
    let whole = t0 == 0.0 && t1 == 1.0;
    let c = segment_part(sp, i, t0, t1);
    if whole || ![c.p1, c.p2, c.p3].iter().all(|q| same_point(c.p0, *q)) {
        run.push(part);
    }
}

/// The parameters beside the place between `from` and `to` where `holds` changes: the last one found where it holds and
/// the first one where it does not. It holds at `from` and not at `to`.
fn change_between(from: f64, to: f64, holds: &dyn Fn(f64) -> bool) -> (f64, f64) {
    let (mut before, mut after) = (from, to);
    for _ in 0..60 {
        let m = 0.5 * (before + after);
        if m <= before || m >= after {
            break;
        }
        if holds(m) { before = m } else { after = m }
    }
    (before, after)
}

/// The contour that the consecutive `parts` of `sp` make.
fn piece_of(sp: &SubPath, parts: &[Part]) -> SubPath {
    let mut anchors: Vec<Anchor> = vec![];
    for &(i, t0, t1) in parts {
        let c = segment_part(sp, i, t0, t1);
        match anchors.last_mut() {
            Some(a) => a.h_out = c.p1,
            None => anchors.push(Anchor { h_out: c.p1, ..Anchor::corner(c.p0) }),
        }
        anchors.push(Anchor { p: c.p3, h_in: c.p2, h_out: c.p3, kind: AnchorKind::Corner });
    }
    for a in &mut anchors {
        *a = Anchor::with_handles(a.p, a.h_in, a.h_out);
    }
    SubPath::new(anchors, false)
}

/// Whether two contours have the same segments in the same order, with every point `near` the other contour's. Handles
/// that no segment uses, at the ends of an open contour, do not count.
pub(in super::super) fn same_segments(a: &SubPath, b: &SubPath, near: &dyn Fn(Point, Point) -> bool) -> bool {
    a.closed == b.closed
        && a.anchors.len() == b.anchors.len()
        && a.anchors.iter().zip(b.anchors.iter()).all(|(x, y)| near(x.p, y.p))
        && (0..a.segment_count()).all(|i| {
            let (x, y) = (a.segment(i), b.segment(i));
            near(x.p1, y.p1) && near(x.p2, y.p2)
        })
}

/// The pieces of `sp` where `remove(point)` is false. `None` when nothing is removed, or only a length that rounding
/// leaves at an end of an open contour. A piece ends at the last point found that stays, so the same cut of a piece
/// removes nothing. Each segment uses 24 through 4096 even samples, aiming for spacing no greater than `step` pt, plus
/// the parameters supplied by `extra`.
fn cut_subpath(sp: &SubPath, step: f64, remove: &dyn Fn(Point) -> bool, extra: &dyn Fn(CubicBez) -> Vec<f64>) -> Option<Vec<SubPath>> {
    let nseg = sp.segment_count();
    if nseg == 0 {
        return sp.anchors.first().filter(|a| remove(a.p)).map(|_| vec![]);
    }
    let mut runs: Vec<Vec<Part>> = vec![];
    let mut cur: Vec<Part> = vec![];
    let mut any = false;
    for i in 0..nseg {
        let c = sp.segment(i);
        let (samples, _) = sample_count(c, step);
        let mut ts: Vec<f64> = (1..=samples).map(|k| k as f64 / samples as f64).collect();
        let more = extra(c);
        if !more.is_empty() {
            ts.extend(more.into_iter().filter(|t| t.is_finite() && *t > 0.0 && *t < 1.0));
            ts.sort_by(f64::total_cmp);
            ts.dedup();
        }
        let removed_at = |t: f64| remove(sp.segment_point(i, t));
        let mut prev_t = 0.0;
        let mut prev_rm = removed_at(0.0);
        let mut start = if prev_rm { None } else { Some(0.0) };
        if prev_rm {
            any = true;
            if !cur.is_empty() {
                runs.push(std::mem::take(&mut cur));
            }
        }
        for t in ts {
            let rm = removed_at(t);
            if rm != prev_rm {
                let (before, after) = change_between(prev_t, t, &|m| removed_at(m) == prev_rm);
                if prev_rm {
                    start = Some(after);
                } else {
                    any = true;
                    if let Some(s) = start.take() {
                        push_part(sp, &mut cur, (i, s, before));
                    }
                    runs.push(std::mem::take(&mut cur));
                }
            }
            prev_t = t;
            prev_rm = rm;
        }
        if let Some(s) = start {
            push_part(sp, &mut cur, (i, s, 1.0));
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    runs.retain(|r| !r.is_empty());
    if !any {
        return None;
    }
    // A closed path's last and first runs meet at anchor 0.
    if sp.closed && runs.len() >= 2 {
        let first_starts = runs.first().and_then(|r| r.first()).is_some_and(|s| s.0 == 0 && s.1 == 0.0);
        let last_ends = runs.last().and_then(|r| r.last()).is_some_and(|s| s.0 + 1 == nseg && s.2 == 1.0);
        if first_starts && last_ends {
            let first = runs.remove(0);
            if let Some(last) = runs.last_mut() {
                last.extend(first);
            }
        }
    }
    let out: Vec<SubPath> = runs
        .iter()
        // A piece within one segment is kept when it spans more than 0.0001 of the segment's t, or
        // when its control polygon is longer than 0.001 pt (a piece of a very long segment).
        .filter(|r| {
            let (i, t0, t1) = r[0];
            let c = segment_part(sp, i, t0, t1);
            r.len() > 1 || t1 - t0 > 1e-4 || (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot() > 1e-3
        })
        .map(|r| piece_of(sp, r))
        .filter(|s| s.anchors.len() >= 2)
        .collect();
    let uncut = matches!(out.as_slice(), [whole] if same_segments(sp, whole, &same_point));
    (!uncut).then_some(out)
}

/// Erase from an outline path (open or closed) where `remove` holds, aiming to sample every `step`
/// pt with 24 through 4096 steps (`f64::INFINITY` for 24). Returns the new geometry per output
/// object (one object per piece when the path had a single subpath), or None if unchanged.
pub(in super::super) fn erase_outline(pd: &PathData, step: f64, remove: &dyn Fn(Point) -> bool) -> Option<Vec<PathData>> {
    erase_outline_at(pd, step, remove, &|_| vec![])
}

/// [`erase_outline`] for a predicate that changes at the boundary described by `edges`, whether
/// removing inside or outside it. Segments exceeding the sampling limit also use crossings and
/// their midpoints. Curved boundaries are approximated by the caller's flattened edges.
pub(in super::super) fn erase_outline_within(pd: &PathData, step: f64, remove: &dyn Fn(Point) -> bool, edges: &[Line]) -> Option<Vec<PathData>> {
    erase_outline_at(pd, step, remove, &|c| if sample_count(c, step).1 { crossings(c, edges) } else { vec![] })
}

/// [`erase_outline`], also sampling each segment at the parameters `extra` gives for it.
fn erase_outline_at(pd: &PathData, step: f64, remove: &dyn Fn(Point) -> bool, extra: &dyn Fn(CubicBez) -> Vec<f64>) -> Option<Vec<PathData>> {
    let mut changed = false;
    let mut subs = vec![];
    for sp in &pd.subpaths {
        match cut_subpath(sp, step, remove, extra) {
            Some(pieces) => {
                changed = true;
                subs.extend(pieces);
            }
            None => subs.push(sp.clone()),
        }
    }
    if !changed {
        return None;
    }
    Some(if pd.subpaths.len() == 1 {
        subs.into_iter().map(PathData::single).collect()
    } else if subs.is_empty() {
        vec![]
    } else {
        vec![PathData::new(subs)]
    })
}

// ---------- Scissors ----------

/// Normalized arc-length fraction along `sp` where a Scissors cut lands (measured before cutting).
fn cut_fraction(sp: &SubPath, anchor: Option<usize>, seg: Option<usize>, t: f64) -> Option<f64> {
    use vectorcraft_tools::distort::pathutil::fraction_at;
    match (anchor, seg) {
        (Some(a), _) if a < sp.anchors.len() => Some(fraction_at(sp, a, 0.0)),
        (None, Some(g)) if g < sp.segment_count() => {
            if t <= 1e-6 {
                Some(fraction_at(sp, g, 0.0))
            } else if t >= 1.0 - 1e-6 {
                Some(if sp.closed && g + 1 == sp.anchors.len() { 0.0 } else { fraction_at(sp, g, 1.0) })
            } else {
                Some(fraction_at(sp, g, t))
            }
        }
        _ => None,
    }
}

/// Whether `id` owns its own stroke (not a member sharing a compound path's stroke).
fn owns_stroke(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).is_none_or(|p| !matches!(d.node(p).map(|n| &n.kind), Some(NodeKind::Compound { .. })))
}

/// Rotate every variable-width stroke profile on a newly opened path so widths stay in place.
fn rotate_stroke_profiles(d: &mut Document, id: NodeId, cut_t: f64) -> Result<()> {
    use vectorcraft_doc::AppearanceItem;
    let Some(n) = d.node_mut(id) else { return Ok(()) };
    if !n.appearance.items.iter().any(|it| matches!(it, AppearanceItem::Stroke(st) if st.profile.is_some())) {
        return Ok(());
    }
    for it in &mut n.appearance.items {
        if let AppearanceItem::Stroke(st) = it
            && let Some(prof) = st.profile.as_ref()
        {
            st.profile = Some(prof.rotated_to_open(cut_t, st.profile_start_norm()).map_err(|e| EngineError::Other(e.into()))?);
            st.profile_start = 0.0;
        }
    }
    Ok(())
}

/// Split every variable-width stroke profile across the two open pieces `left_id` and `right_id`.
fn split_stroke_profiles(d: &mut Document, left_id: NodeId, right_id: NodeId, cut_t: f64) -> Result<()> {
    use vectorcraft_doc::AppearanceItem;
    let Some(left_node) = d.node(left_id) else { return Ok(()) };
    let mut splits: Vec<(usize, vectorcraft_doc::WidthProfile, vectorcraft_doc::WidthProfile)> = Vec::new();
    for (i, it) in left_node.appearance.items.iter().enumerate() {
        let AppearanceItem::Stroke(st) = it else { continue };
        let Some(prof) = st.profile.as_ref() else { continue };
        let (l, r) = prof.split_at(cut_t).map_err(|e| EngineError::Other(e.into()))?;
        splits.push((i, l, r));
    }
    if splits.is_empty() {
        return Ok(());
    }
    if let Some(n) = d.node_mut(left_id) {
        for (i, lp, _) in &splits {
            if let Some(AppearanceItem::Stroke(st)) = n.appearance.items.get_mut(*i) {
                st.profile = Some(lp.clone());
                st.profile_start = 0.0;
            }
        }
    }
    if let Some(n) = d.node_mut(right_id) {
        for (i, _, rp) in splits {
            if let Some(AppearanceItem::Stroke(st)) = n.appearance.items.get_mut(i) {
                st.profile = Some(rp);
                st.profile_start = 0.0;
            }
        }
    }
    Ok(())
}

pub(super) fn split(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.split";
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing id"))?;
    let si = usize_opt(p, "subpath", C)?.unwrap_or(0);
    let anchor = usize_opt(p, "anchor", C)?;
    let seg = usize_opt(p, "segment", C)?;
    if anchor.is_none() && seg.is_none() {
        return Err(bad(C, "need `anchor` or `segment` + `t`"));
    }
    let t = f64_or(p, "t", 0.5);
    if !t.is_finite() || p.get("t").is_some_and(|v| !v.is_f64() && !v.is_i64() && !v.is_u64()) {
        return Err(bad(C, "invalid t"));
    }
    if !(0.0..=1.0).contains(&t) {
        return Err(bad(C, "`t` must be from 0 to 1"));
    }
    let cut_vsw = switch_or(p, "cutWidthProfile", false, C)?;
    let edit_fn = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| {
        let one_path = keeps_pieces_in_one_path(d, id);
        let single_owner = owns_stroke(d, id);
        let path = path_mut(d, id)?;
        let mut sp = path.subpaths.get(si).cloned().ok_or_else(|| EngineError::Other("no such subpath".into()))?;
        let cut_t = cut_vsw.then(|| cut_fraction(&sp, anchor, seg, t)).flatten();
        let n = sp.anchors.len();
        let k = match (anchor, seg) {
            (Some(a), _) if a < n => a,
            (Some(_), _) => return Err(EngineError::Other("no such anchor".into())),
            (None, Some(g)) if g < sp.segment_count() => {
                if t <= 1e-6 {
                    g
                } else if t >= 1.0 - 1e-6 {
                    (g + 1) % n
                } else {
                    sp.insert_anchor(g, t)
                }
            }
            _ => return Err(EngineError::Other("no such segment".into())),
        };
        let mut pieces = sp.cut_at(&std::collections::BTreeSet::from([k]));
        // The cut leaves one of its two coincident end points selected, as `path.cutAtAnchors`
        // does, so a Direct Selection drag pulls the path apart there.
        let pick = |sel: &mut vectorcraft_doc::Selection, id: NodeId, si: usize| {
            sel.clear();
            sel.add(id);
            sel.anchors.entry(id).or_default().insert((si, 0));
        };
        let single_subpath = path.subpaths.len() == 1;
        // The paths a cut makes keep the source's appearance with every stroke centered.
        if sp.closed {
            path.subpaths[si] = pieces.pop().ok_or_else(|| EngineError::Other("no such anchor".into()))?;
            center_strokes(d, id);
            if single_owner
                && single_subpath
                && let Some(ct) = cut_t
            {
                rotate_stroke_profiles(d, id, ct)?;
            }
            pick(sel, id, si);
            return Ok(vec![id]);
        }
        let [left, right] = <[SubPath; 2]>::try_from(pieces).map_err(|_| EngineError::Other("cannot split an open path at its end point".into()))?;
        if single_subpath && !one_path {
            path.subpaths[0] = left;
            center_strokes(d, id);
            let node = sibling_with(d, id, PathData::single(right))?;
            let (parent, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
            let nid = d.insert(parent, idx + 1, node)?;
            if single_owner && let Some(ct) = cut_t {
                split_stroke_profiles(d, id, nid, ct)?;
            }
            pick(sel, nid, 0);
            Ok(vec![id, nid])
        } else {
            path.subpaths[si] = left;
            path.subpaths.insert(si + 1, right);
            center_strokes(d, id);
            pick(sel, id, si + 1);
            Ok(vec![id])
        }
    };
    let ids = if cut_vsw { s.edit_keeping_peer_profiles("Split Path", edit_fn)? } else { s.edit("Split Path", edit_fn)? };
    Ok(ids_json(&ids))
}

// ---------- Knife / Eraser ----------

fn cut_fidelity(p: &Value, command: &str) -> Result<Option<f64>> {
    p.get("fidelity")
        .filter(|v| !v.is_null())
        .map(|_| ranged(p, "fidelity", MIN_FIT_TOLERANCE, (MIN_FIT_TOLERANCE, MAX_FIT_TOLERANCE), command))
        .transpose()
}

pub(super) fn knife(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.knife";
    let fidelity = cut_fidelity(p, C)?;
    let pts = points_param(p, "points", C)?;
    if pts.len() < 2 {
        return Err(bad(C, "need at least two points"));
    }
    let st = s.doc()?;
    let near = poly_bounds(&pts, 1.0);
    let drag = PathData::single(SubPath::polyline(&pts, false));
    let fitted = fidelity.and_then(|tol| fit_cut_spine(&pts, tol)).filter(|spine| spine.anchor_count() < drag.anchor_count());
    let mut plan: Vec<(NodeId, Vec<PathData>)> = vec![];
    let mut failed = None;
    for (id, pd, rule) in fill_targets(st, near, false)? {
        if !pd.is_closed() {
            continue;
        }
        let cut = filled_areas(&pd, rule, keeps_pieces_in_one_path(&st.doc, id)).and_then(|areas| {
            let along = |area: &PathData, line: &PathData| {
                let mut pieces = pieces_along(area, line)?;
                if pieces.len() > 1 {
                    pieces = joined_in_sibling_holes(&st.doc, id, area, line, pieces)?;
                }
                Ok((pieces.len() > 1).then_some(pieces))
            };
            let Some(mut pieces) = knife_pieces(&areas, near, &drag, fitted.as_ref(), &along)? else { return Ok(None) };
            if keeps_compound_fill(&st.doc, id, &pd, &pieces, &plan).is_err() {
                run_as_wound(&mut pieces, &pd);
                keeps_compound_fill(&st.doc, id, &pd, &pieces, &plan)?;
            }
            Ok(Some(pieces))
        });
        match cut {
            Ok(Some(pieces)) => plan.push((id, pieces)),
            Ok(None) => {}
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    // Art that cannot be cut does not keep the rest from being cut.
    if let Some(e) = &failed
        && plan.is_empty()
    {
        return Err(bad(C, format!("the cut cannot be made on this art: {e}")));
    }
    let mut out = apply_plan(s, "Knife", plan)?;
    if let Some(e) = failed {
        out["warning"] = json!(format!("Some art was left uncut: {e}"));
    }
    Ok(out)
}

/// The pieces a cut makes, None when it splits nothing off, or why it cannot be made.
type CutPieces = std::result::Result<Option<Vec<PathData>>, String>;

/// What `areas` ([`filled_areas`]) become when `drag` cuts them, or None when the drag splits nothing off. `near` is
/// the box around the drag, and `fitted` a path with fewer anchors that is used when it makes the same pieces of every
/// area, so that a cut across the edge that two areas share has no step there. `along` gives the pieces of an area cut
/// along a path, or None where that path does not cut it.
fn knife_pieces(
    areas: &[PathData],
    near: Rect,
    drag: &PathData,
    fitted: Option<&PathData>,
    along: &dyn Fn(&PathData, &PathData) -> CutPieces,
) -> CutPieces {
    // The areas that `line` cuts, by index, with their pieces.
    let cut_along = |line: &PathData| -> std::result::Result<Vec<(usize, Vec<PathData>)>, String> {
        let mut cuts = vec![];
        for (i, area) in areas.iter().enumerate() {
            if area.bounds().is_some_and(|b| b.overlaps(near))
                && let Some(pieces) = along(area, line)?
            {
                cuts.push((i, pieces));
            }
        }
        Ok(cuts)
    };
    let mut cuts = cut_along(drag)?;
    if cuts.is_empty() {
        return Ok(None);
    }
    let counts = |cuts: &[(usize, Vec<PathData>)]| cuts.iter().map(|(i, pieces)| (*i, contour_counts(pieces))).collect::<Vec<_>>();
    let anchors = |cuts: &[(usize, Vec<PathData>)]| cuts.iter().map(|(_, pieces)| anchor_total(pieces)).sum::<usize>();
    if let Some(fit) = fitted.and_then(|spine| cut_along(spine).ok())
        && counts(&fit) == counts(&cuts)
        && anchors(&fit) < anchors(&cuts)
    {
        cuts = fit;
    }
    let mut cuts = cuts.into_iter().peekable();
    let mut out = vec![];
    for (i, area) in areas.iter().enumerate() {
        match cuts.next_if(|(cut, _)| *cut == i) {
            Some((_, pieces)) => out.extend(pieces),
            None => out.push(area.clone()),
        }
    }
    Ok(Some(out))
}

/// `pieces` ([`pieces_along`] of `area`, an area of member `id` of a compound path, and `line`), with those joined that
/// meet where `line` splits a hole that the other members make in `area`. The compound path's stroke would show the cut
/// edge in the empty hole.
fn joined_in_sibling_holes(
    doc: &Document,
    id: NodeId,
    area: &PathData,
    line: &PathData,
    mut pieces: Vec<PathData>,
) -> std::result::Result<Vec<PathData>, String> {
    if !doc.parent_of(id).and_then(|p| doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. })) {
        return Ok(pieces);
    }
    let holes = scoped_cutter(doc, id, area, po::DEFAULT_PRECISION)
        .and_then(|painted| po::try_boolean(area, FillRule::NonZero, &painted, FillRule::NonZero, BoolOp::Difference, po::DEFAULT_PRECISION))
        .map_err(|e| e.to_string())?;
    for hole in components(&holes) {
        if pieces.len() < 2 {
            break;
        }
        let parts = pieces_along(&hole, line)?;
        if parts.len() < 2 {
            continue;
        }
        let inside: Vec<Point> = parts.iter().filter_map(po::interior_point).collect();
        let (around, apart): (Vec<PathData>, Vec<PathData>) = pieces.into_iter().partition(|piece| {
            let (outline, bounds) = (piece.to_bezpath(), piece.bounds());
            inside.iter().any(|p| bounds.is_some_and(|b| b.contains(*p)) && fill_contains(&outline, FillRule::NonZero, *p))
        });
        pieces = apart;
        // An earlier hole may have joined them already.
        if around.len() < 2 {
            pieces.extend(around);
            continue;
        }
        // All pieces run one way, so together they fill one area.
        let around = PathData::new(around.into_iter().flat_map(|p| p.subpaths).collect());
        let joined = po::try_boolean(&around, FillRule::NonZero, &PathData::default(), FillRule::NonZero, BoolOp::Union, po::DEFAULT_PRECISION)
            .map_err(|e| e.to_string())?;
        if !joined.is_empty() {
            pieces.push(running_like(joined, area));
        }
    }
    Ok(pieces)
}

/// The separate areas that `pd` fills, as outlines that do not cross themselves and run the way `pd` does. With
/// `keep_apart`, areas that share an edge, as the pieces of an earlier cut in a clipping path do, stay separate.
pub(in super::super) fn filled_areas(pd: &PathData, rule: FillRule, keep_apart: bool) -> std::result::Result<Vec<PathData>, String> {
    let simple = |pd: &PathData| {
        po::try_boolean(pd, rule, &PathData::default(), FillRule::NonZero, BoolOp::Difference, po::DEFAULT_PRECISION)
            .map(|area| running_like(area, pd))
            .map_err(|e| e.to_string())
    };
    let whole = simple(pd)?;
    let nests = if keep_apart { nests(pd) } else { vec![] };
    if nests.len() > 1
        && let Ok(areas) = nests.iter().map(simple).collect::<std::result::Result<Vec<_>, _>>()
    {
        // All of them run one way, which tells a hole from a piece with the same outline at the next cut.
        let areas: Vec<PathData> = areas.into_iter().filter(|a| !a.is_empty()).map(|a| running_like(a, &whole)).collect();
        // Areas that overlap add up to more than the whole. A small overlap in large art shows in the fill only.
        let total: f64 = areas.iter().map(|a| signed_area(a).abs()).sum();
        let together = PathData::new(areas.iter().flat_map(|a| &a.subpaths).cloned().collect());
        if (total - signed_area(&whole).abs()).abs() <= 1e-4 * outline_length(&whole) && fills_alike(&together, &whole).is_ok_and(|same| same) {
            return Ok(areas);
        }
    }
    Ok(components(&whole))
}

/// Makes each of `pieces`, cut from what `pd` fills, run the way `pd` goes around a point inside that piece. The
/// contours of one path can run opposite ways, and under the non-zero rule a hole that another member of a compound
/// path makes depends on that.
fn run_as_wound(pieces: &mut [PathData], pd: &PathData) {
    let contours = pd.subpaths.iter().map(|sp| PathData::single(sp.clone()));
    let outlines: Vec<(BezPath, Option<Rect>)> = contours.map(|p| (p.to_bezpath(), p.bounds())).collect();
    for piece in pieces {
        let Some(p) = po::interior_point(piece) else { continue };
        let around = outlines.iter().filter(|(_, bounds)| bounds.is_some_and(|b| b.contains(p)));
        let winding: i32 = around.map(|(outline, _)| kurbo::Shape::winding(outline, p)).sum();
        if winding.signum() * kurbo::Shape::winding(&piece.to_bezpath(), p).signum() < 0 {
            piece.reverse();
        }
    }
}

/// An error when the compound path that `id` (geometry `pd`) is in would fill another area with `pieces` in its place.
/// Under the non-zero rule that happens where contours of `pd` overlap, or run opposite ways in one piece, and another
/// member covers that place: a piece goes around each point once, all one way. `plan` holds the members that the same
/// drag cuts, with their pieces.
fn keeps_compound_fill(
    doc: &Document,
    id: NodeId,
    pd: &PathData,
    pieces: &[PathData],
    plan: &[(NodeId, Vec<PathData>)],
) -> std::result::Result<(), String> {
    let parent = doc.parent_of(id).and_then(|p| doc.node(p));
    let Some(NodeKind::Compound { children, rule: FillRule::NonZero }) = parent.map(|p| &p.kind) else { return Ok(()) };
    let mut others: Vec<SubPath> = vec![];
    for child in children.iter().filter(|c| c.id != id) {
        if let Some((_, cut)) = plan.iter().find(|(planned, _)| *planned == child.id) {
            others.extend(cut.iter().flat_map(|p| p.subpaths.iter().cloned()));
        } else if let Some(path) = child.path_data() {
            others.extend(eraser_fill_operand(path.clone()).subpaths);
        }
    }
    // Contours away from `pd` fill the same with either.
    let Some(reach) = pd.bounds() else { return Ok(()) };
    others.retain(|sp| PathData::single(sp.clone()).bounds().is_some_and(|b| b.overlaps(reach)));
    let before = PathData::new(others.iter().chain(&pd.subpaths).cloned().collect());
    let after = PathData::new(others.iter().chain(pieces.iter().flat_map(|p| &p.subpaths)).cloned().collect());
    if !fills_alike(&before, &after)? {
        return Err("the cut would change what the compound path fills".into());
    }
    Ok(())
}

/// Whether `a` and `b` fill the same area under the non-zero rule.
fn fills_alike(a: &PathData, b: &PathData) -> std::result::Result<bool, String> {
    let changed = po::try_boolean(a, FillRule::NonZero, b, FillRule::NonZero, BoolOp::Xor, po::DEFAULT_PRECISION).map_err(|e| e.to_string())?;
    // Rounding leaves only slivers along the edges, each thinner than the precision.
    Ok(components(&changed).iter().all(|area| signed_area(area).abs() <= po::DEFAULT_PRECISION * outline_length(area)))
}

/// The contours of `pd` grouped into outer contours with the holes directly in them, for contours that do not cross.
/// Unlike [`components`], contours may share edges.
fn nests(pd: &PathData) -> Vec<PathData> {
    let subs = &pd.subpaths;
    if subs.len() < 2 {
        return vec![pd.clone()];
    }
    let paths: Vec<PathData> = subs.iter().map(|sp| PathData::single(sp.clone())).collect();
    let outlines: Vec<(BezPath, Option<Rect>)> = paths.iter().map(|p| (p.to_bezpath(), p.bounds())).collect();
    // A piece cut out of the middle and the hole it leaves have the same outline. The hole runs the other way than the
    // path and counts as a little larger, so the piece goes in the hole.
    let whole = signed_area(pd);
    let areas: Vec<f64> = subs.iter().map(|sp| sp.area()).map(|a| if a * whole < 0.0 { a.abs() * (1.0 + 1e-6) } else { a.abs() }).collect();
    let mut order: Vec<usize> = (0..subs.len()).collect();
    order.sort_by(|&a, &b| areas[b].total_cmp(&areas[a]));
    let mut groups: std::collections::BTreeMap<usize, Vec<SubPath>> = std::collections::BTreeMap::new();
    for (k, &i) in order.iter().enumerate() {
        let inside = po::interior_point(&paths[i]);
        let holds = |j: &usize| {
            let (outline, bounds) = &outlines[*j];
            inside.is_some_and(|p| bounds.is_some_and(|b| b.contains(p)) && fill_contains(outline, FillRule::NonZero, p))
        };
        // Only a larger contour can go around this one. The last of them is the closest.
        let around: Vec<usize> = order[..k].iter().copied().filter(holds).collect();
        let outer = around.last().copied().filter(|_| around.len() % 2 == 1).unwrap_or(i);
        groups.entry(outer).or_default().push(subs[i].clone());
    }
    groups.into_values().map(PathData::new).collect()
}

/// The pieces of the filled area `whole` (simple outlines) once the open path `line` cuts it. Pieces next to each
/// other share the cut edge. A stretch of `line` with the same piece on both sides leaves no edge. The pieces run the
/// way `whole` does, so a hole that another member of a compound path makes in it stays a hole.
fn pieces_along(whole: &PathData, line: &PathData) -> std::result::Result<Vec<PathData>, String> {
    let shapes = [po::Shape::new(whole.clone(), FillRule::NonZero, 0), po::Shape::new(line.clone(), FillRule::NonZero, 1)];
    let faces = po::try_pathfinder_with(po::PathfinderOp::Divide, &shapes, po::DEFAULT_PRECISION).map_err(|e| e.to_string())?;
    let mut pieces = vec![];
    for face in faces {
        // The outline of such a piece runs along that stretch and back, through both its ends twice.
        let piece = if face.path.subpaths.iter().any(meets_itself) {
            po::try_normalize(&face.path, FillRule::NonZero).map_err(|e| e.to_string())?
        } else {
            face.path
        };
        if !piece.is_empty() {
            pieces.push(running_like(piece, whole));
        }
    }
    let total: f64 = pieces.iter().map(|p| signed_area(p).abs()).sum();
    let edges: f64 = pieces.iter().map(outline_length).sum();
    if (total - signed_area(whole).abs()).abs() > po::DEFAULT_PRECISION * edges {
        return Err("the pieces do not add up to the whole shape".into());
    }
    Ok(pieces)
}

/// `path`, reversed when it runs the other way than `like`.
pub(in super::super) fn running_like(mut path: PathData, like: &PathData) -> PathData {
    if signed_area(&path) * signed_area(like) < 0.0 {
        path.reverse();
    }
    path
}

/// Whether two anchors of `sp` lie on the same spot.
fn meets_itself(sp: &SubPath) -> bool {
    const TOUCHING: f64 = 1e-6;
    // Sorted along a slanted axis, on which the points of a level or upright cut lie apart.
    let along = |p: Point| p.x + 0.7312 * p.y;
    let mut at: Vec<Point> = sp.anchors.iter().map(|a| a.p).collect();
    at.sort_by(|a, b| along(*a).total_cmp(&along(*b)));
    at.iter()
        .enumerate()
        .any(|(i, p)| at[i + 1..].iter().take_while(|q| along(**q) - along(*p) <= 2.0 * TOUCHING).any(|q| q.distance(*p) <= TOUCHING))
}

/// How many contours each of `pieces` has, sorted: the pieces of two cuts can come in a different order.
fn contour_counts(pieces: &[PathData]) -> Vec<usize> {
    let mut counts: Vec<usize> = pieces.iter().map(|pd| pd.subpaths.len()).collect();
    counts.sort_unstable();
    counts
}

fn anchor_total(pieces: &[PathData]) -> usize {
    pieces.iter().map(PathData::anchor_count).sum()
}

fn outline_length(pd: &PathData) -> f64 {
    kurbo::Shape::perimeter(&pd.to_bezpath(), 1e-3)
}

/// The areas of `pd`'s subpaths added up, those that run counterclockwise on screen counted as negative.
fn signed_area(pd: &PathData) -> f64 {
    pd.subpaths.iter().map(SubPath::area).sum()
}

pub(super) fn erase_region(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.eraseRegion";
    let fidelity = cut_fidelity(p, C)?;
    if let Some(rect) = p.get("rect").filter(|v| !v.is_null()) {
        if p.get("points").is_some_and(|v| !v.is_null()) {
            return Err(bad(C, "give `points` or `rect`, not both"));
        }
        if fidelity.is_some() {
            return Err(bad(C, "`fidelity` applies to `points`, not `rect`"));
        }
        return erase_rect(s, marquee_param(rect, C)?);
    }
    let samples = samples_param(p, "points", C)?;
    let size = ranged(p, "size", 10.0, SIZES, C)?;
    let angle = number_or(p, "angle", 0.0, C)?;
    if !(-180.0..=180.0).contains(&angle) {
        return Err(bad(C, "`angle` must be from -180 to 180 degrees"));
    }
    let roundness = number_or(p, "roundness", 100.0, C)?;
    if !(1.0..=100.0).contains(&roundness) {
        return Err(bad(C, "`roundness` must be from 1 to 100%"));
    }
    let vary = tip_variations(p, C)?;
    if varies_beyond_size_pressure(&vary) {
        return erase_varied(s, &samples, [angle, roundness, size], vary);
    }
    let pressure = size_profile(vary[2], &samples);
    let pts: Vec<Point> = samples.into_iter().map(|s| s.pt).collect();
    let r = size / 2.0;
    // The tip's short axis (its narrowest with Pressure) sets the desired open-path sample spacing.
    let narrowest = pressure.as_ref().map_or(size, |(_, v)| vectorcraft_tools::draw2::pressure_size(size, *v, 0.0));
    let short = narrowest * roundness / 100.0;
    let precision = tip_precision(short);
    let st = s.doc()?;
    // A point is under the tip when, with the tip squashed back into a circle, it is within the
    // circle's radius of the squashed drag.
    let stretch = eraser_tip(angle, roundness);
    let squash = stretch.inverse();
    let round: Vec<Point> = pts.iter().map(|q| squash * *q).collect();
    // With Size set to Pressure the tip is as wide as the pen pressed: the area is the squashed
    // drag outlined at those widths, stretched back, and a point is under it when the area holds it.
    let pressed = match (&pressure, round.len() > 1) {
        (Some((prof, v)), true) => Some(pressure_region(&PathData::single(SubPath::polyline(&round, false)), size, *v, prof)?.transformed(stretch))
            .filter(|r| !r.is_empty())
            .or_else(|| Some(pressure_disk(round[0], vectorcraft_tools::draw2::pressure_size(size, *v, prof.at(0.0))).transformed(stretch))),
        (Some((prof, v)), false) => Some(eraser_area(&pts, vectorcraft_tools::draw2::pressure_size(size, *v, prof.at(0.0)), angle, roundness)),
        (None, _) => None,
    };
    let reach = pressure.as_ref().map_or(r, |(_, v)| (size + v) / 2.0);
    let mut target_area = poly_bounds(&pts, reach);
    let sampled_region = pressed.clone().unwrap_or_else(|| eraser_area(&pts, size, angle, roundness));
    let fitted = fidelity
        .filter(|_| vary.iter().all(|(mode, _)| *mode == Variation::Fixed))
        // A drag fitted much farther off than a narrow tip is wide would erase beside the drag.
        .map(|tol| tol.min(short / 4.0))
        .and_then(|tol| fit_cut_spine(&pts, tol).map(|spine| (spine, tol)))
        .and_then(|(spine, tol)| {
            let mut cutter = po::outline_stroke(&spine.transformed(squash), size, Cap::Round, Join::Round, 4.0).transformed(stretch);
            // A tight turn can leave a pinhole in the outline; the tip passed over it, so it is erased too.
            let larger = |sp: &SubPath| sp.area().abs() > tol * tol;
            cutter.subpaths.retain(larger);
            // The fitted cutter is taken when it has fewer anchors and as many outlines larger than a pinhole, including
            // holes, as the sampled one.
            let sampled_outlines = sampled_region.subpaths.iter().filter(|sp| larger(sp)).count();
            Some(cutter).filter(|c| c.subpaths.len() == sampled_outlines && 2 * c.anchor_count() < sampled_region.anchor_count())
        });
    // A fitted path can curve outside its samples' bounds.
    if let Some(bounds) = fitted.as_ref().and_then(PathData::control_bounds) {
        target_area = target_area.union(bounds);
    }
    // Open paths end on the edge that filled areas are cut along.
    let outline = pressed.as_ref().or(fitted.as_ref()).map(PathData::to_bezpath);
    let region = fitted.unwrap_or(sampled_region);
    let under = |q: Point| match &outline {
        Some(bp) => fill_contains(bp, FillRule::NonZero, q),
        None => dist_to_polyline(&round, squash * q) <= r,
    };
    let edges = outline_edges(&outline.clone().unwrap_or_else(|| region.to_bezpath()), edge_tolerance(short / 2.0));
    let mut plan: Vec<(NodeId, Vec<PathData>)> = vec![];
    for (id, pd, rule) in fill_targets(st, target_area, true)? {
        if let Some(pieces) = erase_target(&st.doc, id, &pd, rule, &region, precision, &|pd| erase_outline_within(pd, short / 2.0, &under, &edges))? {
            plan.push((id, pieces));
        }
    }
    apply_plan(s, "Eraser", plan)
}

/// The smooth path a cutting tool follows through its drag samples, at most 1.5 times `fidelity` pt from them. Half of `fidelity`
/// goes to [`steadied`] and half to the fit. Where a curve through the points bows out farther between two of them (a
/// quick drag around a bend), the path is fitted to the straight steps instead. Returns None when that path leaves
/// the drag too or exhausts its point budget, or the drag has under 3 samples or over [`MAX_ERASER_FIT_SAMPLES`].
/// The budget is 65,536 points checked along each smooth path tried, with each point compared with the drag's steps,
/// up to 1,023 steps. The straight-step fit gets a fresh budget.
fn fit_cut_spine(pts: &[Point], fidelity: f64) -> Option<PathData> {
    if !(3..=MAX_ERASER_FIT_SAMPLES).contains(&pts.len()) {
        return None;
    }
    let half = fidelity / 2.0;
    let steady = steadied(pts, STEADY_WINDOW * fidelity, half);
    let follows = |spine: &PathData| eraser_spine_follows_drag(pts, spine, fidelity);
    let curved = PathData::single(fit_freehand(&steady, half, false));
    if follows(&curved) {
        return Some(curved);
    }
    Some(po::simplify(&PathData::single(SubPath::polyline(&steady, false)), half)).filter(follows)
}

/// Whether no point of the spine is farther than 1.5 times `fidelity` from the drag. Points between checked points are
/// within half a fidelity of a checked point that is within reach. Returns false if the point count is not finite or
/// the budget of 65,536 points checked along each smooth path tried runs out. Each point is compared with the drag's
/// steps, up to 1,023 steps. Search from two steps before the last match and wrap once through every step before
/// refusing a point, keeping the full distance check's result even where the drag doubles back. Two-point slices
/// keep zero-length steps as points, as in [`dist_to_polyline`].
fn eraser_spine_follows_drag(pts: &[Point], spine: &PathData, fidelity: f64) -> bool {
    let reach = fidelity * (1.0 + 1e-9);
    let steps = pts.len().saturating_sub(1);
    let mut last: usize = 0;
    let mut remaining = MAX_ERASER_SPINE_CHECKS;
    for sp in &spine.subpaths {
        for i in 0..sp.segment_count() {
            let c = sp.segment(i);
            let polygon_length = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
            // Three times the polygon length bounds the speed, since it bounds three times the longest side.
            let wanted = (3.0 * polygon_length / fidelity).ceil();
            if !wanted.is_finite() {
                return false;
            }
            let intervals = wanted.max(8.0);
            if intervals >= f64::from(remaining) {
                return false;
            }
            for k in 0..=intervals as u32 {
                remaining -= 1;
                let q = c.eval(f64::from(k) / intervals);
                let start = last.saturating_sub(2);
                let matched = (start..steps).chain(0..start).find(|&step| dist_to_polyline(&pts[step..step + 2], q) <= reach);
                let Some(step) = matched else {
                    return false;
                };
                last = step;
            }
        }
    }
    true
}

/// How far along an Eraser drag its samples are averaged, as the standard deviation of their weights in its fidelity.
/// The tool sends one screen pixel: 4 of them average out the steps of a pointer that reports whole pixels.
const STEADY_WINDOW: f64 = 4.0;

/// The points of a drag, each moved by at most `most` toward the mean of the drag around it, weighted by distance along
/// the drag with the standard deviation `sigma`. Both ends stay where they are. A pointer reports whole pixels, so the
/// raw points zigzag about the line the hand drew, and a path fitted through them needs an anchor for nearly each.
fn steadied(pts: &[Point], sigma: f64, most: f64) -> Vec<Point> {
    let mut along = Vec::with_capacity(pts.len());
    let mut total = 0.0;
    for (i, p) in pts.iter().enumerate() {
        total += if i == 0 { 0.0 } else { p.distance(pts[i - 1]) };
        along.push(total);
    }
    let mean_at = |i: usize| {
        // Symmetric about the point, so that the window does not pull the line in toward an end.
        let reach = (3.0 * sigma).min(along[i]).min(total - along[i]);
        let from = along.partition_point(|d| *d < along[i] - reach);
        let to = along.partition_point(|d| *d <= along[i] + reach);
        let (mut sum, mut weights) = (Vec2::ZERO, 0.0);
        for j in from..to {
            // Each sample stands for the half steps on either side of it.
            let share = along.get(j + 1).unwrap_or(&along[j]) - along[j.saturating_sub(1)];
            let weight = share * (-((along[j] - along[i]) / sigma).powi(2) / 2.0).exp();
            sum += (pts[j] - pts[i]) * weight;
            weights += weight;
        }
        if weights > 0.0 { sum / weights } else { Vec2::ZERO }
    };
    pts.iter()
        .enumerate()
        .map(|(i, p)| {
            let by = mean_at(i);
            *p + if by.hypot() > most { by * (most / by.hypot()) } else { by }
        })
        .collect()
}

/// Whether the target is erased as filled area rather than as an open outline. An error means that this
/// depends on an area that is too complex to resolve.
fn erase_as_area(doc: &Document, id: NodeId, pd: &PathData, rule: FillRule) -> std::result::Result<bool, po::PathOpsError> {
    if pd.is_closed() {
        return Ok(true);
    }
    // An open path whose fill does not draw is a line.
    if has_painted_ancestor_stroke(doc, id) || doc.hides_open_fill_of(id) {
        return Ok(false);
    }
    // A compound path's member is painted by the compound path; a painted stroke there keeps
    // the outline route.
    let compound = doc.parent_of(id).and_then(|parent| doc.node(parent)).filter(|n| matches!(n.kind, NodeKind::Compound { .. }));
    if let Some(compound) = compound {
        return Ok(has_fill(compound) && !has_painted_stroke(compound));
    }
    let Some(node) = doc.node(id).filter(|node| has_fill(node)) else { return Ok(false) };
    if !has_painted_stroke(node) {
        return Ok(true);
    }
    // A stroked open path is cut as an outline when one of its subpaths encloses no area (a
    // straight line, say), or when the combined fill cancels: area subtraction cannot cut those strokes.
    let mut unresolved = None;
    for part in pd.subpaths.iter().map(|sp| PathData::single(sp.clone())).chain([pd.clone()]) {
        match po::try_area(&eraser_fill_operand(part), rule) {
            Ok(area) if area <= 1e-6 => return Ok(false),
            Ok(_) => {}
            Err(e) => unresolved = Some(e),
        }
    }
    unresolved.map_or(Ok(true), Err)
}

/// Has path `id` a visible fill, its own or that of the compound path it is a member of?
fn paints_area(doc: &Document, id: NodeId) -> bool {
    let compound = doc.parent_of(id).and_then(|parent| doc.node(parent)).filter(|n| matches!(n.kind, NodeKind::Compound { .. }));
    compound.or_else(|| doc.node(id)).is_some_and(has_fill)
}

/// The part of the Eraser's `region` that target `id` (geometry `pd`, fill rule `rule`) can lose area
/// in ([`scoped_cutter`]). A refusal is an error when `region` reaches the fill of `pd`, and `None`
/// when it does not.
fn painted_cutter(doc: &Document, id: NodeId, pd: &PathData, rule: FillRule, region: &PathData, precision: f64) -> Result<Option<PathData>> {
    let scoped = scoped_cutter(doc, id, region, precision).or_else(|e| {
        // Contours of the compound path away from this member do not affect the fill inside it.
        let Some(bounds) = pd.bounds().map(craft_geom::shapes::rectangle) else { return Err(e) };
        let within = po::try_boolean(region, FillRule::NonZero, &bounds, FillRule::NonZero, BoolOp::Intersect, precision)?;
        scoped_cutter(doc, id, &within, precision)
    });
    match scoped {
        Ok(painted) => Ok(Some(painted)),
        Err(e) if fills_part_of(&eraser_fill_operand(pd.clone()), rule, region, precision)? => Err(refused(e)),
        Err(_) => Ok(None),
    }
}

/// [`erase_target`] of a target that is not erased as one area. A filled path whose open subpaths Don't
/// Fill Open Paths leaves unfilled loses area in its closed subpaths, and `outline` cuts the others.
/// `outline` cuts any other target whole.
fn erase_lines(
    doc: &Document,
    id: NodeId,
    pd: &PathData,
    rule: FillRule,
    region: &PathData,
    precision: f64,
    outline: &dyn Fn(&PathData) -> Option<Vec<PathData>>,
) -> Result<Option<Vec<PathData>>> {
    // Under a painted stroke of a compound path, group or layer the whole path is cut as an outline.
    let compound = doc.parent_of(id).and_then(|parent| doc.node(parent)).filter(|n| matches!(n.kind, NodeKind::Compound { .. }));
    let stroked = compound.is_some_and(has_painted_stroke) || has_painted_ancestor_stroke(doc, id);
    if !paints_area(doc, id) || !doc.hides_open_fill_of(id) || stroked {
        return Ok(outline(pd));
    }
    // A stroked closed subpath that encloses no area has only its line to cut. Those whose fills cancel each
    // other stay closed: opening one would show the fill of the others.
    let own_stroke = compound.is_none() && doc.node(id).is_some_and(has_painted_stroke);
    let mut unresolved = None;
    let mut areas = vec![];
    for sp in &pd.subpaths {
        let area = sp.closed.then(|| if own_stroke { po::try_area(&PathData::single(sp.clone()), rule) } else { Ok(f64::INFINITY) });
        areas.push(area.is_some_and(|area| match area {
            Ok(area) => area > 1e-6,
            Err(e) => {
                unresolved = unresolved.take().or_else(|| outline(&PathData::single(sp.clone())).map(|_| e));
                true
            }
        }));
    }
    if !areas.contains(&true) {
        return Ok(outline(pd));
    }
    let closed = PathData::new(pd.subpaths.iter().zip(&areas).filter(|(_, area)| **area).map(|(sp, _)| sp.clone()).collect());
    let mut left = match painted_cutter(doc, id, &closed, rule, region, precision)? {
        Some(region) => erase_filled_area(&closed, rule, &region, precision, Vec::new)?,
        None => None,
    };
    let took_area = left.is_some();
    // The region reaches only the stroke, and whether that is cut on its own depends on the unresolved area.
    if let Some(e) = unresolved.filter(|_| !took_area) {
        return Err(refused(e));
    }
    let mut changed = false;
    let mut subpaths: Vec<SubPath> = vec![];
    // The subpaths keep their order, by which a blend pairs those of its keys. What is left of the area goes
    // in the place of the first closed one.
    for (sp, area) in pd.subpaths.iter().zip(areas) {
        let pieces = if area { took_area.then(|| left.take().unwrap_or_default()) } else { outline(&PathData::single(sp.clone())) };
        changed |= pieces.is_some();
        match pieces {
            Some(pieces) => subpaths.extend(pieces.into_iter().flat_map(|piece| piece.subpaths)),
            None => subpaths.push(sp.clone()),
        }
    }
    Ok(changed.then(|| if subpaths.is_empty() { vec![] } else { vec![PathData::new(subpaths)] }))
}

/// The pieces of target `id` (geometry `pd`, fill rule `rule`) outside the Eraser's `region`,
/// or `None` when nothing is erased. An area target loses only the area painted within `region`.
/// A refusal is an error when `region` reaches the target and the cut cannot be computed.
/// If the target has a painted stroke, a piece stays open along the longest straight run of an implicit
/// closing edge unless an explicit segment overlaps that edge by more than the chord tolerance.
/// Other targets are cut by `outline`. With Don't Fill Open Paths on, a filled path of open and
/// closed subpaths loses area in the closed ones, and its open ones are cut by `outline`; it stays one
/// path. With a painted stroke, `outline` also cuts the closed ones that enclose no area.
fn erase_target(
    doc: &Document,
    id: NodeId,
    pd: &PathData,
    rule: FillRule,
    region: &PathData,
    precision: f64,
    outline: &dyn Fn(&PathData) -> Option<Vec<PathData>>,
) -> Result<Option<Vec<PathData>>> {
    let unresolved = match erase_as_area(doc, id, pd, rule) {
        Ok(true) => None,
        Ok(false) => return erase_lines(doc, id, pd, rule, region, precision, outline),
        Err(e) => Some(e),
    };
    let Some(region) = &painted_cutter(doc, id, pd, rule, region, precision)? else { return Ok(None) };
    // The pieces of an earlier Knife cut share an edge, and stay separate when they are in one path.
    if pd.is_closed()
        && keeps_pieces_in_one_path(doc, id)
        && let Ok(areas) = filled_areas(pd, rule, true)
        && areas.len() > 1
    {
        let erased = areas.iter().map(|area| erase_filled_area(area, FillRule::NonZero, region, precision, Vec::new)).collect::<Result<Vec<_>>>()?;
        // All of them keep running one way, which tells a hole from a piece with the same outline at the next cut.
        let kept = |(left, area): (Option<Vec<PathData>>, PathData)| match left {
            Some(left) => left.into_iter().map(|piece| running_like(piece, &area)).collect(),
            None => vec![area],
        };
        return Ok(erased.iter().any(Option::is_some).then(|| erased.into_iter().zip(areas).flat_map(kept).collect()));
    }
    let chords = || if doc.node(id).is_some_and(has_painted_stroke) { closing_chords(pd) } else { vec![] };
    let pieces = erase_filled_area(pd, rule, region, precision, chords)?;
    match unresolved {
        // The region reaches only the stroke, and whether that is cut on its own depends on the unresolved area.
        Some(e) if pieces.is_none() && outline(pd).is_some() => Err(refused(e)),
        _ => Ok(pieces),
    }
}

/// Defer the closing-edge scan until the cutter actually removes fill.
fn erase_filled_area(
    pd: &PathData,
    rule: FillRule,
    region: &PathData,
    precision: f64,
    chords: impl FnOnce() -> Vec<Line>,
) -> Result<Option<Vec<PathData>>> {
    let operand = eraser_fill_operand(pd.clone());
    // As on closed paths, a region that takes no fill erases nothing, even where it reaches the stroke.
    if !fills_part_of(&operand, rule, region, precision)? {
        return Ok(None);
    }
    let left = po::try_boolean(&operand, rule, region, FillRule::NonZero, BoolOp::Difference, precision).map_err(refused)?;
    let chords = chords();
    let mut pieces = components(&left);
    if !chords.is_empty() {
        for sp in pieces.iter_mut().flat_map(|piece| piece.subpaths.iter_mut()) {
            open_along_chords(sp, &chords);
        }
    }
    Ok(Some(pieces))
}

/// How far a point may lie from a closing edge and still count as on it.
fn chord_tolerance(chord: &Line) -> f64 {
    1e-4_f64.max((chord.p1 - chord.p0).hypot() * 1e-9)
}

/// Whether `point` lies within `tolerance` of `chord`, or of its whole line without `clamp_to_ends`.
fn on_chord(point: Point, chord: &Line, tolerance: f64, clamp_to_ends: bool) -> bool {
    let along = chord.p1 - chord.p0;
    let t = (point - chord.p0).dot(along) / along.hypot2();
    let t = if clamp_to_ends { t.clamp(0.0, 1.0) } else { t };
    (point - chord.p0.lerp(chord.p1, t)).hypot() <= tolerance
}

/// The straight edges that close the fill of `pd`'s open subpaths, less the parts that explicit
/// segments of `pd` overlap by more than the chord tolerance (those segments are stroked).
fn closing_chords(pd: &PathData) -> Vec<Line> {
    pd.subpaths
        .iter()
        .filter(|sp| !sp.closed)
        .filter_map(|sp| Some(Line::new(sp.anchors.last()?.p, sp.anchors.first()?.p)))
        .filter(|chord| chord.p0 != chord.p1)
        .flat_map(|chord| uncovered_parts(pd, chord))
        .collect()
}

/// The parts of `chord` that no explicit segment of `pd` overlaps, each longer than the chord tolerance.
fn uncovered_parts(pd: &PathData, chord: Line) -> Vec<Line> {
    let tolerance = chord_tolerance(&chord);
    let along = chord.p1 - chord.p0;
    let length = along.hypot();
    let project = |point: Point| Point::new((point - chord.p0).dot(along) / length, 0.0);
    let mut covered: Vec<(f64, f64)> = vec![];
    for segment in pd.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| sp.segment(i))) {
        let points = [segment.p0, segment.p1, segment.p2, segment.p3];
        if points.into_iter().all(|q| on_chord(q, &chord, tolerance, false)) {
            let [a, b, c, d] = points.map(project);
            let bounds = CubicBez::new(a, b, c, d).bounding_box();
            let (from, to) = (bounds.x0.max(0.0), bounds.x1.min(length));
            if to - from > tolerance {
                covered.push((from, to));
            }
        }
    }
    if covered.is_empty() {
        return vec![chord];
    }
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    covered.push((length, length));
    let mut parts = vec![];
    let mut end = 0.0_f64;
    for (from, to) in covered {
        if from - end > tolerance {
            parts.push(Line::new(chord.p0.lerp(chord.p1, end / length), chord.p0.lerp(chord.p1, from / length)));
        }
        end = end.max(to);
    }
    parts
}

/// Open `sp` along its longest run of segments on a single implicit closing chord in `chords`.
/// The fill closes along that run. `closing_chords` leaves out what explicit segments overlap.
fn open_along_chords(sp: &mut SubPath, chords: &[Line]) {
    let n = sp.anchors.len();
    if !sp.closed || n < 2 {
        return;
    }
    let matches_chord = |i: usize, chord: &Line, tolerance: f64| {
        let segment = sp.segment(i);
        [segment.p0, segment.p1, segment.p2, segment.p3].into_iter().all(|q| on_chord(q, chord, tolerance, true))
    };
    // The longest run of segments on one chord: a run that turns onto another chord ends there.
    let mut best = (0, 0);
    for chord in chords {
        let tolerance = chord_tolerance(chord);
        let marked: Vec<bool> = (0..n).map(|i| matches_chord(i, chord, tolerance)).collect();
        // A contour that lies wholly on one chord encloses no area.
        let Some(gap) = marked.iter().position(|&m| !m) else {
            return;
        };
        // Walking once round from a segment off the chord ends every run inside the walk.
        let mut run = (0, 0);
        for k in 1..=n {
            let i = (gap + k) % n;
            if marked[i] {
                run = if run.1 == 0 { (i, 1) } else { (run.0, run.1 + 1) };
                if run.1 > best.1 {
                    best = run;
                }
            } else {
                run = (0, 0);
            }
        }
    }
    let (start, len) = best;
    if len == 0 {
        return;
    }
    // From the anchor that ends the run, forward to the anchor that starts it.
    let mut anchors: Vec<Anchor> = (0..=n - len).map(|k| sp.anchors[(start + len + k) % n]).collect();
    if let Some(first) = anchors.first_mut() {
        first.h_in = first.p;
    }
    if let Some(last) = anchors.last_mut() {
        last.h_out = last.p;
    }
    sp.anchors = anchors.into();
    sp.closed = false;
}

/// A scoped compound member must only lose area that the whole compound paints. In particular,
/// removing area inside an even-odd hole would otherwise turn that hole back into filled art.
/// If the full compound is refused, intersect only the contours that meet the cutter's bounds,
/// using the compound's fill rule. An empty result means that the compound paints none of `cutter`.
/// An error means that the contours near the cutter were refused.
fn scoped_cutter(doc: &Document, id: NodeId, cutter: &PathData, precision: f64) -> std::result::Result<PathData, po::PathOpsError> {
    let parent = doc.parent_of(id).and_then(|p| doc.node(p));
    let Some(NodeKind::Compound { children, rule }) = parent.map(|p| &p.kind) else { return Ok(cutter.clone()) };
    let mut whole = PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.clone()).collect());
    if doc.hides_open_fill_of(id) {
        whole.subpaths.retain(|sp| sp.closed);
    }
    let whole = eraser_fill_operand(whole);
    let intersect = |pd: &PathData| po::try_boolean(pd, *rule, cutter, FillRule::NonZero, BoolOp::Intersect, precision);
    intersect(&whole).or_else(|e| contours_near(&whole, cutter).map_or(Err(e), |near| intersect(&near)))
}

/// Close only Eraser's temporary fill operand, preserving an open path's straight closing edge.
fn eraser_fill_operand(mut pd: PathData) -> PathData {
    for sp in &mut pd.subpaths {
        if !sp.closed {
            // These endpoint handles are unused by an open path. Closing it must not activate them.
            if let Some(first) = sp.anchors.first_mut() {
                first.h_in = first.p;
            }
            if let Some(last) = sp.anchors.last_mut() {
                last.h_out = last.p;
            }
            sp.closed = true;
        }
    }
    pd
}

/// `path.eraseRegion`'s `rect: [x, y, width, height]`: four finite numbers, with a width and a
/// height above 0.
fn marquee_param(v: &Value, cmd: &str) -> Result<Rect> {
    const SHAPE: &str = "rect is [x, y, width, height] in points, with a width and a height above 0";
    let n: Vec<f64> = match v.as_array() {
        Some(a) if a.len() == 4 => a.iter().map(Value::as_f64).collect::<Option<_>>().ok_or_else(|| bad(cmd, SHAPE))?,
        _ => return Err(bad(cmd, SHAPE)),
    };
    let [x, y, w, h] = [n[0], n[1], n[2], n[3]];
    if !(n.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0 && (x + w).is_finite() && (y + h).is_finite()) {
        return Err(bad(cmd, SHAPE));
    }
    Ok(Rect::new(x, y, x + w, y + h))
}

/// `path.eraseRegion` with a marquee: everything inside `r` is erased from the paths (selected, or
/// all). Closed paths and filled open paths lose the rectangle's area; other open paths are cut where they cross its edges.
fn erase_rect(s: &mut Session, r: Rect) -> Result<Value> {
    let region =
        PathData::single(SubPath::polyline(&[Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)], true));
    let inside = |q: Point| q.x >= r.x0 && q.x <= r.x1 && q.y >= r.y0 && q.y <= r.y1;
    // An open path aims for samples every half of the rectangle's shorter side, and also where
    // each segment crosses the rectangle's edges and halfway between those crossings, so a stretch
    // inside the rectangle is found however long the segment is.
    let step = r.width().min(r.height()) / 2.0;
    let corners = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
    let edges: Vec<Line> = (0..4).map(|k| Line::new(corners[k], corners[(k + 1) % 4])).collect();
    let st = s.doc()?;
    let mut plan: Vec<(NodeId, Vec<PathData>)> = vec![];
    for (id, pd, rule) in fill_targets(st, r, true)? {
        if let Some(pieces) = erase_target(&st.doc, id, &pd, rule, &region, po::DEFAULT_PRECISION, &|pd| {
            erase_outline_at(pd, step, &inside, &|c| crossings(c, &edges))
        })? {
            plan.push((id, pieces));
        }
    }
    apply_plan(s, "Eraser", plan)
}

/// Does any of the Eraser's Angle, Roundness and Size vary with something other than Size on
/// Pressure?
fn varies_beyond_size_pressure(vary: &Variations) -> bool {
    vary.iter().enumerate().any(|(i, (mode, _))| *mode != Variation::Fixed && !(i == 2 && *mode == Variation::Pressure))
}

/// `path.eraseRegion` with its tip varying along the drag ([`tip_variations`]): the area the
/// tip covers is swept as a Calligraphic brush nib of the same angle, roundness, size, modes and
/// variations, with what the pen recorded along the drag. Random draws one value for the drag
/// and the pen modes follow the pen at each point; a drag without that recording (a mouse) takes
/// the value itself. `tip`: the angle, roundness and size.
fn erase_varied(s: &mut Session, samples: &[Sample], tip: [f64; 3], vary: Variations) -> Result<Value> {
    let [angle, roundness, size] = tip;
    let mut pts: Vec<Point> = samples.iter().map(|s| s.pt).collect();
    // A press without a drag is a dab: a sweep needs some length.
    if let [only] = pts[..] {
        pts.push(only + Vec2::new(0.01, 0.0));
    }
    // A nib's size is kept within 1296 pt and the stroke's width scales it: a larger tip is swept
    // at a fraction of its size on a stroke as many times wider.
    let [(am, av), (rm, rv), (sm, sv)] = vary;
    let scale = ((size + sv) / Calligraphic::RANGES[2].1).max(1.0);
    let nib = Calligraphic {
        angle,
        roundness: roundness.clamp(1.0, 100.0),
        size: size / scale,
        variation: [av, rv, sv / scale],
        modes: Some([am, rm, sm]),
    };
    let brush = Brush { name: "Eraser".into(), kind: BrushKind::Calligraphic(nib) };
    let mut stroke = StrokeLayer::new(Paint::None, scale);
    PenRecord::of_samples(samples).write(&mut stroke);
    let spine = SubPath::polyline(&pts, false);
    let st = s.doc()?;
    let pieces = vectorcraft_brush::stroke_pieces(&st.doc, &brush, &PathData::single(spine).to_bezpath(), &stroke);
    let areas: Vec<PathData> = pieces.iter().filter_map(|n| n.path_data().cloned()).collect();
    if areas.is_empty() {
        return Ok(json!({ "ids": [] }));
    }
    // The narrowest tip width sets the desired open-path sample spacing.
    let low = |i: usize| match vary[i] {
        (Variation::Fixed, _) => tip[i],
        (_, v) => tip[i] - v,
    };
    let short = low(2).max(Calligraphic::MIN_NIB_SIZE * scale) * low(1).clamp(1.0, 100.0) / 100.0;
    let precision = tip_precision(short);
    let region = po::try_unite_all_with(&areas.iter().map(|a| (a, FillRule::NonZero)).collect::<Vec<_>>(), precision)
        .map_err(|e| EngineError::Other(e.to_string()))?;
    let bp = region.to_bezpath();
    let edges = outline_edges(&bp, edge_tolerance(short / 2.0));
    let reach = (size + sv) / 2.0;
    let mut plan: Vec<(NodeId, Vec<PathData>)> = vec![];
    for (id, pd, rule) in fill_targets(st, poly_bounds(&pts, reach), true)? {
        let under = |q| fill_contains(&bp, FillRule::NonZero, q);
        if let Some(pieces) = erase_target(&st.doc, id, &pd, rule, &region, precision, &|pd| erase_outline_within(pd, short / 2.0, &under, &edges))? {
            plan.push((id, pieces));
        }
    }
    apply_plan(s, "Eraser", plan)
}

fn apply_plan(s: &mut Session, label: &str, plan: Vec<(NodeId, Vec<PathData>)>) -> Result<Value> {
    if plan.is_empty() {
        return Ok(json!({ "ids": [] }));
    }
    // Only replacing the isolated root can create siblings outside it. Rebuilding nested live
    // artwork may retire returned ids while its enclosing isolated container remains valid.
    let cuts_isolated_root = s.doc()?.isolation.is_some_and(|root| plan.iter().any(|(id, _)| *id == root));
    let ids = s.edit(label, |d, sel| {
        // Measure every original painting owner before any geometry or appearance changes.
        // This includes a Compound above a Path Eraser target and containers above live art.
        let owners: std::collections::BTreeSet<_> = plan.iter().flat_map(|(id, _)| d.ancestry(*id).unwrap_or_default()).collect();
        let pinned: Vec<_> = owners
            .into_iter()
            .filter_map(|id| {
                let node = d.node(id)?;
                if !node.appearance.has_unplaced_gradient() {
                    return None;
                }
                vectorcraft_render::pinned_appearance_for_geometry_edit(d, node).map(|appearance| (id, appearance))
            })
            .collect();
        for (id, appearance) in pinned {
            if let Some(node) = d.node_mut(id) {
                node.appearance = appearance.into();
            }
        }
        let clipping = clipping_targets(d, plan.iter().map(|(id, _)| *id));
        let mut all = vec![];
        let mut cut = Beside::replacing(d, &plan.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for (id, pieces) in plan {
            all.extend(replace_cut_pieces(d, &mut cut, id, pieces, clipping.contains(&id))?);
        }
        cut.finish(d)?;
        sel.set(all.iter().copied());
        Ok(all)
    })?;
    let st = s.doc()?;
    if cuts_isolated_root && ids.iter().any(|id| !vectorcraft_tools::in_isolation(&st.doc, st.isolation, *id)) {
        s.doc_mut()?.end_edit_isolation();
    }
    Ok(ids_json(&ids))
}

/// The Path Eraser's band width, in points (VectorCraft's own range).
const PATH_ERASER_WIDTHS: (f64, f64) = (0.001, 1000.0);

pub(super) fn erase_segments(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.eraseSegments";
    let pts = points_param(p, "points", C)?;
    let w = ranged(p, "width", 8.0, PATH_ERASER_WIDTHS, C)?;
    let st = s.doc()?;
    // The band's outline: the drag stroked at the band's width with round ends.
    let mut spine = pts.clone();
    if let [only] = spine[..] {
        spine.push(only + Vec2::new(0.01, 0.0));
    }
    let band = po::outline_stroke(&PathData::single(SubPath::polyline(&spine, false)), w, Cap::Round, Join::Round, 4.0);
    let edges = outline_edges(&band.to_bezpath(), edge_tolerance(w / 2.0));
    let mut plan = vec![];
    for id in target_paths(st, &st.selection, poly_bounds(&pts, w)) {
        let (pd, _) = path_of(&st.doc, id)?;
        if let Some(pieces) = erase_outline_within(&pd, w / 2.0, &|q| dist_to_polyline(&pts, q) <= w / 2.0, &edges) {
            plan.push((id, pieces));
        }
    }
    apply_plan(s, "Path Eraser", plan)
}

#[cfg(test)]
mod eraser_area_tests {
    use std::sync::Arc;

    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{Appearance, Node};

    use super::{
        Anchor, Document, FillRule, NodeKind, PathData, Point, Rect, SubPath, closing_chords, cut_subpath, erase_filled_area, erase_target, po,
    };

    /// Each piece ends at points that stay, so the same cut leaves it as it is.
    #[test]
    fn a_piece_is_not_cut_again_at_its_ends() {
        let (from, to) = (Point::new(20.0, 30.0), Point::new(180.0, 120.0));
        let curve = SubPath::new(
            vec![Anchor::with_handles(from, from, Point::new(80.0, 10.0)), Anchor::with_handles(to, Point::new(90.0, 150.0), to)],
            false,
        );
        for at in [37.3, 60.0, 101.7, 150.1] {
            let gone = |q: Point| (q.x - at).abs() < 4.0;
            let pieces = cut_subpath(&curve, 2.0, &gone, &|_| vec![]).unwrap();
            assert_eq!(pieces.len(), 2, "a gap at {at}");
            for piece in &pieces {
                assert_eq!(cut_subpath(piece, 2.0, &gone, &|_| vec![]), None, "a gap at {at}: {piece:?}");
            }
        }
    }

    /// The part of a segment between an anchor and a cut right behind it has no length, and the piece ends at the anchor.
    #[test]
    fn a_cut_at_an_anchor_adds_no_second_anchor_there() {
        let line = SubPath::polyline(&[0.0, 10.0, 20.0].map(|x| Point::new(x, 0.0)), false);
        let pieces = cut_subpath(&line, 2.0, &|q: Point| q.x > 10.0, &|_| vec![]).unwrap();
        let places: Vec<Vec<Point>> = pieces.iter().map(|piece| piece.anchors.iter().map(|a| a.p).collect()).collect();
        assert_eq!(places, [[Point::new(0.0, 0.0), Point::new(10.0, 0.0)]]);
    }

    /// The formula of a cubic misses these coordinates by a rounding error at many places on a side.
    #[test]
    fn pieces_of_upright_and_level_lines_stay_exactly_on_them() {
        let (x0, y0, x1, y1) = (100.1, 57.3, 501.3, 882.7);
        let frame = SubPath::polyline(&[Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)], true);
        for k in 2..18 {
            let share = f64::from(k) / 20.0;
            let gap = Point::new(x0 + (x1 - x0) * share, y0 + (y1 - y0) * share);
            let gone = |q: Point| (q.x - gap.x).abs() < 4.0 || (q.y - gap.y).abs() < 4.0;
            let pieces = cut_subpath(&frame, 2.0, &gone, &|_| vec![]).unwrap();
            assert_eq!(pieces.len(), 4, "a gap in each side at {gap:?}");
            for piece in &pieces {
                assert_eq!(piece.segment_count(), 2, "{piece:?}");
                for i in 0..2 {
                    let (from, to) = (piece.anchors[i].p, piece.anchors[i + 1].p);
                    let upright = from.x == to.x && (from.x == x0 || from.x == x1);
                    let level = from.y == to.y && (from.y == y0 || from.y == y1);
                    assert!(piece.segment_is_line(i) && (upright || level), "{from:?} to {to:?}");
                }
            }
        }
    }

    #[test]
    fn eraser_collects_closing_chords_only_when_fill_is_removed() {
        let rectangle = |x: f64, closed| {
            PathData::single(SubPath::polyline(
                &[Point::new(x, 100.0), Point::new(x + 100.0, 100.0), Point::new(x + 100.0, 200.0), Point::new(x, 200.0)],
                closed,
            ))
        };
        let mut pd = rectangle(100.0, false);
        pd.subpaths.extend(rectangle(300.0, false).subpaths);
        // The cutter is within the overall bounds but in the gap between contours.
        let miss =
            erase_filled_area(&pd, FillRule::NonZero, &rectangle(200.0, true), po::DEFAULT_PRECISION, || panic!("a miss must skip the chord scan"))
                .unwrap();
        assert!(miss.is_none());
        let calls = std::cell::Cell::new(0);
        let hit = erase_filled_area(&pd, FillRule::NonZero, &rectangle(150.0, true), po::DEFAULT_PRECISION, || {
            calls.set(calls.get() + 1);
            closing_chords(&pd)
        })
        .unwrap()
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert!(hit.iter().flat_map(|p| &p.subpaths).any(|sp| !sp.closed));
        let all = PathData::single(SubPath::polyline(
            &[Point::new(50.0, 50.0), Point::new(450.0, 50.0), Point::new(450.0, 250.0), Point::new(50.0, 250.0)],
            true,
        ));
        let nothing_left = erase_filled_area(&pd, FillRule::NonZero, &all, po::DEFAULT_PRECISION, Vec::new).unwrap().unwrap();
        assert!(nothing_left.is_empty(), "full coverage removes every piece");
    }

    /// An explicit segment over part of the closing edge keeps its stroke. The rest of the edge takes none, so the piece
    /// opens there.
    #[test]
    fn a_partly_covered_closing_edge_opens_along_the_rest() {
        // Along the closing edge from (0, 0) to (40, 0), then down and round to (100, 0).
        let points = [(0.0, 0.0), (40.0, 0.0), (40.0, 50.0), (100.0, 50.0), (100.0, 0.0)].map(|(x, y)| Point::new(x, y));
        let pd = PathData::single(SubPath::polyline(&points, false));
        let chords = closing_chords(&pd);
        assert_eq!(chords.len(), 1, "{chords:?}");
        for (at, want) in [(chords[0].p0, Point::new(100.0, 0.0)), (chords[0].p1, Point::new(40.0, 0.0))] {
            assert!((at - want).hypot() < 1e-9, "{chords:?}");
        }
        let cutter = rectangle(Rect::new(30.0, 40.0, 110.0, 60.0));
        let pieces = erase_filled_area(&pd, FillRule::NonZero, &cutter, po::DEFAULT_PRECISION, || chords).unwrap().unwrap();
        let [piece] = &pieces[..] else { panic!("{pieces:?}") };
        let [left] = &piece.subpaths[..] else { panic!("{piece:?}") };
        assert!(!left.closed, "the piece opens along the closing edge: {left:?}");
        let mut ends = [left.anchors.first().unwrap().p, left.anchors.last().unwrap().p];
        ends.sort_by(|a, b| a.x.total_cmp(&b.x));
        for (end, x) in ends.into_iter().zip([40.0, 100.0]) {
            assert!((end - Point::new(x, 0.0)).hypot() < 1e-3, "an end of the closing edge: {ends:?}");
        }
    }

    #[test]
    fn erasing_a_compound_member_retries_with_contours_near_the_cutter() {
        let mut doc = Document::new(800.0, 600.0);
        // The bars have 4,840,000 pairs of edges with overlapping bounds, above the 4,194,304 pair limit.
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let across = rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
            across.subpaths.into_iter().chain(rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
        };
        let bars = PathData::new((0..1100).flat_map(bar).collect());
        let square = rectangle(Rect::new(600.0, 100.0, 700.0, 200.0));
        let hole = rectangle(Rect::new(600.0, 350.0, 700.0, 450.0));
        let surround = rectangle(Rect::new(580.0, 330.0, 720.0, 470.0));
        let rule = FillRule::EvenOdd;
        // A frame around the bars, whose bounds take them in.
        let mut frame = rectangle(Rect::new(-5.0, -5.0, 556.0, 556.0));
        frame.subpaths.extend(rectangle(Rect::new(-2.0, -2.0, 553.0, 553.0)).subpaths);
        let members = [&bars, &square, &hole, &surround, &frame];
        let children: Vec<_> = members.into_iter().map(|p| Arc::new(Node::path(doc.alloc_id(), p.clone(), Appearance::default()))).collect();
        let (bars_id, square_id, hole_id, frame_id) = (children[0].id, children[1].id, children[2].id, children[4].id);
        let compound = Node::new(doc.alloc_id(), NodeKind::Compound { children, rule });
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, compound).unwrap();
        let erase = |id, path: &PathData, bounds| {
            erase_target(&doc, id, path, rule, &rectangle(bounds), po::DEFAULT_PRECISION, &|_| panic!("a closed path is cut as an area"))
        };
        let pieces = erase(square_id, &square, Rect::new(640.0, 90.0, 660.0, 210.0)).unwrap().unwrap();
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|p| (po::area(p, FillRule::NonZero) - 4000.0).abs() < 1e-6));
        assert!(erase(square_id, &square, Rect::new(565.0, 120.0, 585.0, 140.0)).unwrap().is_none());
        assert!(erase(hole_id, &hole, Rect::new(620.0, 370.0, 640.0, 390.0)).unwrap().is_none());
        // A cutter that meets all of the bars cuts a member away from them, and erases nothing in the hole.
        let over_bars = Rect::new(-1.0, -1.0, 551.0, 551.0);
        let wide = Rect::new(-1.0, -1.0, 650.0, 551.0);
        let pieces = erase(square_id, &square, wide).unwrap().unwrap();
        assert_eq!(pieces.len(), 1);
        assert!((po::area(&pieces[0], FillRule::NonZero) - 5000.0).abs() < 1e-6);
        assert!(erase(hole_id, &hole, wide).unwrap().is_none());
        assert!(erase(square_id, &square, over_bars).unwrap().is_none());
        // The bounds of the frame take in the bars: a cutter that reaches it is an error, and one inside it erases nothing.
        assert!(erase(frame_id, &frame, over_bars).unwrap().is_none());
        for (id, member, cutter) in [(bars_id, &bars, over_bars), (frame_id, &frame, Rect::new(-4.0, -4.0, 551.0, 551.0))] {
            let error = erase(id, member, cutter).unwrap_err().to_string();
            assert_eq!(error, "the shapes cross themselves and each other too often to combine", "{cutter:?}");
        }
    }
}
